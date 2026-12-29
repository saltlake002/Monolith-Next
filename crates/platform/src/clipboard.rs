//! Reading and writing the clipboard. Anything a password manager marks as secret is ignored.
use crate::image::Pixels;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Text(String),
    Files(Vec<String>),
    Image(Pixels),
    /// A picture as a PNG file has it, with whatever is transparent in it.
    Png(Vec<u8>),
}

struct Open;
impl Open {
    fn new(owner: isize) -> Option<Open> {
        // Another program may be holding it for a moment.
        for _ in 0..8 {
            if unsafe { OpenClipboard(Some(crate::util::hwnd(owner))) }.is_ok() {
                return Some(Open);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// The window that last put something in.
pub fn owner() -> isize {
    unsafe { GetClipboardOwner() }.map_or(0, crate::util::id)
}
/// Ask to be told, through `WM_CLIPBOARDUPDATE`, when the clipboard changes.
pub fn watch(h: isize) {
    unsafe {
        let _ = AddClipboardFormatListener(crate::util::hwnd(h));
    }
}

/// More than this is not something to keep a note of.
const LONGEST: usize = 200_000;
/// The name under which programs leave a picture as a PNG file.
const PNG: PCWSTR = w!("PNG");

/// Text in a block of memory that another program filled, with or without a zero at its end.
/// # Safety
/// `g` must be a live handle.
pub unsafe fn text_in(g: HGLOBAL) -> Option<String> {
    let b = unsafe { copy(g) }?;
    let t = crate::util::text(&b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>());
    (!t.trim().is_empty() && t.len() < LONGEST).then_some(t)
}
fn bytes(format: u32) -> Option<Vec<u8>> {
    unsafe { copy(HGLOBAL(GetClipboardData(format).ok()?.0)) }
}
unsafe fn copy(g: HGLOBAL) -> Option<Vec<u8>> {
    unsafe {
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
        let _ = GlobalUnlock(g);
        Some(v)
    }
}

pub fn read(owner: isize) -> Option<Clip> {
    read_changed(owner, &mut 0)
}
pub fn read_text() -> Option<String> {
    match read(0) {
        Some(Clip::Text(t)) => Some(t),
        _ => None,
    }
}

/// Several notifications may refer to the same clipboard contents. Check while
/// open, before copying or decoding a potentially large bitmap. Zero is unknown.
pub fn read_changed(owner: isize, last: &mut u32) -> Option<Clip> {
    read_except(owner, last, 0)
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn read_except(reader: isize, last: &mut u32, ignore: isize) -> Option<Clip> {
    read_with_source(reader, last, ignore).map(|(clip, _)| clip)
}

/// Sample the owner and its data under the same clipboard lock. Resolving an
/// image owner's executable and decoding PNGs can wait until the lock is gone.
pub fn read_with_source(reader: isize, last: &mut u32, ignore: isize) -> Option<(Clip, Option<u32>)> {
    let _open = Open::new(reader)?;
    let source = owner();
    read_once(last, source, ignore, sequence, || {
        let pid = (source != 0).then(|| crate::wins::pid(crate::util::hwnd(source)));
        read_open().map(|clip| (clip, pid))
    })
}

fn read_once<T>(last: &mut u32, source: isize, ignore: isize, sequence: impl Fn() -> u32, read: impl FnOnce() -> Option<T>) -> Option<T> {
    let current = sequence();
    if (ignore != 0 && source == ignore) || (current != 0 && current == *last) {
        return None;
    }
    let value = read();
    // Delayed rendering can advance the sequence. Remember excluded formats
    // too, so a burst of identical notifications doesn't keep reading them.
    *last = sequence();
    value
}

fn allows_history(flag: Option<&[u8]>) -> bool {
    flag.and_then(|b| b.first()) == Some(&1)
}

fn read_open() -> Option<Clip> {
    unsafe {
        let has = |f: u32| IsClipboardFormatAvailable(f).is_ok();
        for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            if has(RegisterClipboardFormatW(name)) {
                return None;
            }
        }
        let history = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if has(history) && !allows_history(bytes(history).as_deref()) {
            return None;
        }
        if has(CF_HDROP.0 as u32) {
            let d = HDROP(GetClipboardData(CF_HDROP.0 as u32).ok()?.0);
            return Some(Clip::Files(dropped(d))).filter(|c| *c != Clip::Files(vec![]));
        }
        if has(CF_UNICODETEXT.0 as u32) {
            return text_in(HGLOBAL(GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?.0)).map(Clip::Text);
        }
        // The usual bitmap knows nothing of transparency.
        let png = RegisterClipboardFormatW(PNG);
        if let Some(b) = has(png).then(|| bytes(png)).flatten().filter(|b| b.starts_with(b"\x89PNG\r\n\x1a\n")) {
            return Some(Clip::Png(b));
        }
        if has(CF_DIB.0 as u32) {
            return dib(&bytes(CF_DIB.0 as u32)?).map(Clip::Image);
        }
        None
    }
}

/// Paths carried by a drag or a file copy.
pub fn dropped(d: HDROP) -> Vec<String> {
    unsafe {
        (0..DragQueryFileW(d, u32::MAX, None).min(500))
            .map(|i| {
                let mut b = vec![0u16; DragQueryFileW(d, i, None) as usize + 1];
                DragQueryFileW(d, i, Some(&mut b));
                crate::util::text(&b)
            })
            .collect()
    }
}

/// A device-independent bitmap. GDI converts every variant for us.
fn dib(b: &[u8]) -> Option<Pixels> {
    unsafe {
        if b.len() < size_of::<BITMAPINFOHEADER>() {
            return None;
        }
        let h = std::ptr::read_unaligned(b.as_ptr() as *const BITMAPINFOHEADER);
        let (w, rows) = (h.biWidth, h.biHeight.unsigned_abs());
        if !matches!(h.biSize, 40 | 52 | 56 | 108 | 124)
            || (h.biCompression != BI_RGB.0 && h.biCompression != BI_BITFIELDS.0)
            || h.biClrUsed > 256
            || w <= 0
            || rows == 0
            || w > 16_384
            || rows > 16_384
            || (w as u64).checked_mul(rows as u64).and_then(|n| n.checked_mul(4))? > 128 * 1024 * 1024
            || !matches!(h.biBitCount, 8 | 16 | 24 | 32)
        {
            return None;
        }
        let colors = if h.biBitCount <= 8 {
            if h.biClrUsed > 0 {
                h.biClrUsed
            } else {
                1 << h.biBitCount
            }
        } else {
            h.biClrUsed
        };
        let masks = if h.biCompression == BI_BITFIELDS.0 && h.biSize == 40 { 12 } else { 0 };
        let start = (h.biSize as usize).checked_add(masks)?.checked_add(colors as usize * 4)?;
        let stride = (w as usize).checked_mul(h.biBitCount as usize)?.div_ceil(32).checked_mul(4)?;
        let need = start.checked_add(stride.checked_mul(rows as usize)?)?;
        if b.len() < need {
            return None;
        }
        // Pass the full validated header buffer (`b.as_ptr()`) rather than a 40-byte stack copy so
        // BITMAPV4HEADER / BITMAPV5HEADER never cause GDI to over-read the stack.
        let dc = GetDC(None);
        let bmp = CreateDIBitmap(dc, Some(b.as_ptr() as *const BITMAPINFOHEADER), CBM_INIT as u32, Some(b.as_ptr().add(start) as _), Some(b.as_ptr() as *const BITMAPINFO), DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if bmp.is_invalid() {
            return None;
        }
        let mut p = crate::image::from_hbitmap(bmp);
        let _ = DeleteObject(bmp.into());
        let p = p.as_mut()?;
        p.bgra.as_chunks_mut::<4>().0.iter_mut().for_each(|q| q[3] = 255);
        Some(p.clone())
    }
}

/// The picture on white paper, from the bottom row up.
pub fn as_dib(p: &Pixels) -> Vec<u8> {
    let h = BITMAPINFOHEADER { biSize: 40, biWidth: p.w as i32, biHeight: p.h as i32, biPlanes: 1, biBitCount: 32, ..Default::default() };
    let mut b = Vec::with_capacity(40 + p.bgra.len());
    b.extend_from_slice(unsafe { std::slice::from_raw_parts(&h as *const _ as *const u8, 40) });
    for row in p.bgra.chunks_exact(p.w as usize * 4).rev() {
        b.extend(row.as_chunks::<4>().0.iter().flat_map(|q| {
            let rest = 255 - q[3];
            [q[0].saturating_add(rest), q[1].saturating_add(rest), q[2].saturating_add(rest), 255]
        }));
    }
    b
}
/// Prepare the entire crop before opening or clearing the system clipboard.
pub fn write_image(owner: isize, p: &Pixels) -> bool {
    if p.w == 0 || p.h == 0 || (p.w as usize).checked_mul(p.h as usize).and_then(|n| n.checked_mul(4)) != Some(p.bgra.len()) {
        return false;
    }
    let data = as_dib(p);
    unsafe {
        let Some(g) = prepare(&data) else { return false };
        if let Some(_open) = Open::new(owner) {
            if EmptyClipboard().is_ok() && SetClipboardData(CF_DIB.0 as u32, Some(HANDLE(g.0))).is_ok() {
                return true;
            }
        }
        let _ = GlobalFree(Some(g));
        false
    }
}
fn prepare(data: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, data.len()).ok()?;
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(g));
            return None;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        let _ = GlobalUnlock(g);
        Some(g)
    }
}
fn put(format: u32, data: &[u8]) -> bool {
    unsafe {
        let Some(g) = prepare(data) else { return false };
        if SetClipboardData(format, Some(HANDLE(g.0))).is_ok() {
            return true;
        }
        let _ = GlobalFree(Some(g));
        false
    }
}
pub fn write(owner: isize, c: &Clip) -> bool {
    write_if_unchanged(owner, c, None)
}

pub fn write_if_unchanged(owner: isize, c: &Clip, expected: Option<u32>) -> bool {
    // Decode/encode before acquiring or emptying the system clipboard so corrupt payloads never
    // stall other apps or destroy previous clipboard contents.
    let prepared_dib = match c {
        Clip::Image(p) => Some(as_dib(p)),
        Clip::Png(b) => crate::image::decode(b, 0).ok().map(|p| as_dib(&p)),
        _ => None,
    };
    unsafe {
        let Some(_open) = Open::new(owner) else { return false };
        // Check after OpenClipboard, including any retries, before destroying the old data.
        if expected.is_some_and(|n| n != sequence()) {
            return false;
        }
        if EmptyClipboard().is_err() {
            return false;
        }
        match c {
            Clip::Text(t) => put(CF_UNICODETEXT.0 as u32, &t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect::<Vec<_>>()),
            Clip::Files(f) => {
                // DROPFILES: offset 20, unicode names, a double zero at the end.
                let mut b = vec![0u8; 20];
                b[0] = 20;
                b[16] = 1;
                b.extend(f.iter().flat_map(|f| f.encode_utf16().chain([0])).chain([0]).flat_map(u16::to_le_bytes));
                put(CF_HDROP.0 as u32, &b)
            }
            Clip::Image(_) => prepared_dib.as_deref().is_some_and(|d| put(CF_DIB.0 as u32, d)),
            // Both, because half of all programs know only one of them.
            Clip::Png(b) => {
                let plain = prepared_dib.as_deref().is_some_and(|d| put(CF_DIB.0 as u32, d));
                put(RegisterClipboardFormatW(PNG), b) || plain
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_flag_fails_closed_when_missing_or_unreadable() {
        for flag in [None, Some(&[][..]), Some(&[0, 0, 0, 0]), Some(&[2])] {
            assert!(!allows_history(flag));
        }
        assert!(allows_history(Some(&[1, 0, 0, 0])));
    }
    #[test]
    fn self_writes_and_duplicate_exclusions_never_read_the_payload() {
        let mut last = 0;
        let seq = std::cell::Cell::new(7);
        let current = || seq.get();
        let unexpected = || -> Option<()> { panic!("unexpected clipboard access") };
        assert_eq!(read_once(&mut last, 42, 42, current, unexpected), None);
        assert_eq!(read_once(&mut last, 11, 42, current, || None::<()>), None);
        assert_eq!(last, 7);
        assert_eq!(read_once(&mut last, 11, 42, current, unexpected), None);
        seq.set(8);
        let item = read_once(&mut last, 11, 42, current, || {
            seq.set(9);
            Some("delayed")
        });
        assert_eq!((item, last), (Some("delayed"), 9));
        assert_eq!(read_once(&mut last, 11, 42, current, unexpected), None);
        assert_eq!(read_once(&mut last, 0, 0, || 0, || Some(1)), Some(1));
    }
    #[test]
    fn opaque_snip_round_trips_without_opening_the_clipboard() {
        let p = Pixels { w: 3, h: 3, bgra: (0..9).flat_map(|i| [i * 12, 41, 255 - i, 255]).collect() };
        let bytes = as_dib(&p);
        assert_eq!(&bytes[40..52], &p.bgra[24..]);
        assert_eq!(dib(&bytes), Some(p));
    }
    #[test]
    fn transparent_pictures_lie_on_white() {
        // Clear, half red (premultiplied), solid blue, above a row of black.
        let top = [[0, 0, 0, 0], [0, 0, 128, 128], [255, 0, 0, 255]];
        let p = Pixels { w: 3, h: 2, bgra: top.into_iter().chain([[0, 0, 0, 255]; 3]).flatten().collect() };
        let back = dib(&as_dib(&p)).unwrap();
        let want = [[255, 255, 255, 255], [127, 127, 255, 255], [255, 0, 0, 255]];
        assert_eq!((back.w, back.h), (3, 2));
        assert_eq!(back.bgra, want.into_iter().chain([[0, 0, 0, 255]; 3]).flatten().collect::<Vec<u8>>());
    }
}
