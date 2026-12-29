//! Win32 resources stay on the owning UI thread. The procedure only queues input.
use super::*;
use smooth_platform::util::{hwnd, id};
use std::cell::Cell;
use std::time::Instant;
use windows::{
    core::{w, Error, Result, PCWSTR},
    Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, System::SystemServices::MK_CONTROL, UI::Input::Ime::*, UI::WindowsAndMessaging::*},
};

const CLASS: PCWSTR = w!("MonolithSnip");

thread_local! {
    static HIGH_SURROGATE: Cell<u16> = const { Cell::new(0) };
    // 0: move (IDC_SIZEALL), 1: NWSE diagonal, 2: NESW diagonal
    static PIN_CURSOR: Cell<u8> = const { Cell::new(0) };
}

pub(super) fn set_pin_cursor(corner: Option<(i32, i32)>) {
    let mode = match corner {
        Some((-1, -1)) | Some((1, 1)) => 1,
        Some((1, -1)) | Some((-1, 1)) => 2,
        _ => 0,
    };
    if PIN_CURSOR.replace(mode) != mode {
        let id = match mode {
            1 => IDC_SIZENWSE,
            2 => IDC_SIZENESW,
            _ => IDC_SIZEALL,
        };
        unsafe {
            if let Ok(c) = LoadCursorW(None, id) {
                SetCursor(Some(c));
            }
        }
    }
}

fn register() -> Result<()> {
    unsafe {
        let wc =
            WNDCLASSW { style: CS_DBLCLKS, lpfnWndProc: Some(proc), hInstance: GetModuleHandleW(None)?.into(), lpszClassName: CLASS, hCursor: LoadCursorW(None, IDC_CROSS)?, ..Default::default() };
        if RegisterClassW(&wc) == 0 {
            return Err(Error::from_thread());
        }
    }
    Ok(())
}
unsafe fn is_pin(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 }
}

unsafe fn ime_string(c: HIMC, kind: IME_COMPOSITION_STRING) -> Option<String> {
    unsafe {
        let bytes = ImmGetCompositionStringW(c, kind, None, 0);
        if bytes < 0 {
            return None;
        }
        if bytes == 0 {
            return Some(String::new());
        }
        let mut buf = vec![0u16; bytes as usize / 2];
        let got = ImmGetCompositionStringW(c, kind, Some(buf.as_mut_ptr() as *mut _), bytes as u32);
        if got < 0 {
            return None;
        }
        buf.truncate(got as usize / 2);
        Some(String::from_utf16_lossy(&buf))
    }
}

unsafe fn ime_cursor(c: HIMC, text: &str) -> usize {
    let pos = unsafe { ImmGetCompositionStringW(c, GCS_CURSORPOS, None, 0) };
    if pos <= 0 {
        return 0;
    }
    let utf16_pos = pos as usize;
    let mut units = 0;
    for (i, ch) in text.chars().enumerate() {
        if units >= utf16_pos {
            return i;
        }
        units += ch.len_utf16();
    }
    text.chars().count()
}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let p = (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
        let event = match m {
            WM_PAINT => {
                let _ = ValidateRect(Some(h), None);
                Input::Paint
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE if is_pin(h) => return LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN => Input::Down(p),
            WM_LBUTTONDBLCLK => Input::Double(p),
            WM_MBUTTONDOWN => Input::Middle(p),
            WM_LBUTTONUP => Input::Up(p),
            WM_MOUSEMOVE => Input::Move(p),
            WM_MOUSEWHEEL => {
                let delta = (w.0 >> 16) as i16;
                let ctrl = (w.0 as u32 & MK_CONTROL.0) != 0 || win::held(VK_CONTROL);
                Input::Wheel(delta, p, ctrl)
            }
            WM_KEYDOWN => {
                let vk = w.0 as u16;
                if vk == VK_PROCESSKEY.0 || win::held(VK_MENU) {
                    return LRESULT(0);
                }
                let repeat = (l.0 & (1 << 30)) != 0;
                let allow_repeat = matches!(VIRTUAL_KEY(vk), VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_BACK | VK_DELETE);
                if repeat && !allow_repeat {
                    return LRESULT(0);
                }
                let ctrl = win::held(VK_CONTROL);
                if win::held(VK_SHIFT) {
                    Input::ShiftKey(vk, ctrl)
                } else {
                    Input::Key(vk, ctrl)
                }
            }
            WM_IME_SETCONTEXT if !is_pin(h) => {
                let flags = l.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize);
                return DefWindowProcW(h, m, w, LPARAM(flags));
            }
            WM_IME_STARTCOMPOSITION if !is_pin(h) => return LRESULT(0),
            WM_IME_COMPOSITION if !is_pin(h) => {
                let flags = l.0 as u32;
                let c = ImmGetContext(h);
                if !c.is_invalid() {
                    if flags & GCS_RESULTSTR.0 != 0 {
                        if let Some(s) = ime_string(c, GCS_RESULTSTR) {
                            win::push(win::Ev::Snip(id(h), Input::Ime(win::Ime::Commit(s))));
                        }
                    }
                    if flags & GCS_COMPSTR.0 != 0 {
                        if let Some(s) = ime_string(c, GCS_COMPSTR) {
                            let cur = ime_cursor(c, &s);
                            win::push(win::Ev::Snip(id(h), Input::Ime(win::Ime::Preedit(s, cur))));
                        }
                    } else if flags == 0 {
                        win::push(win::Ev::Snip(id(h), Input::Ime(win::Ime::Preedit(String::new(), 0))));
                    }
                    let _ = ImmReleaseContext(h, c);
                }
                return LRESULT(0);
            }
            WM_IME_ENDCOMPOSITION if !is_pin(h) => Input::Ime(win::Ime::End),
            WM_CHAR if !is_pin(h) => {
                let u = w.0 as u16;
                if (0xD800..0xDC00).contains(&u) {
                    HIGH_SURROGATE.set(u);
                    return LRESULT(0);
                }
                let pair = [HIGH_SURROGATE.take(), u];
                let slice = if (0xDC00..0xE000).contains(&u) { &pair[..] } else { &pair[1..] };
                if let Some(Ok(ch)) = char::decode_utf16(slice.iter().copied()).next() {
                    Input::Char(ch)
                } else {
                    return LRESULT(0);
                }
            }
            WM_CAPTURECHANGED => Input::Lost,
            WM_KILLFOCUS | WM_CANCELMODE => Input::Interrupted,
            WM_RBUTTONDOWN if is_pin(h) => return LRESULT(0),
            WM_RBUTTONUP if is_pin(h) && !win::held(VK_SHIFT) => {
                win::push(win::Ev::PinMenu(id(h)));
                return LRESULT(0);
            }
            WM_RBUTTONUP if is_pin(h) => Input::Cancel,
            WM_CLOSE | WM_RBUTTONDOWN => Input::Cancel,
            WM_DISPLAYCHANGE => {
                win::push(win::Ev::Display);
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                if is_pin(h) {
                    return LRESULT(0);
                }
                Input::Cancel
            }
            WM_SETCURSOR if is_pin(h) => {
                let cid = match PIN_CURSOR.get() {
                    1 => IDC_SIZENWSE,
                    2 => IDC_SIZENESW,
                    _ => IDC_SIZEALL,
                };
                if let Ok(c) = LoadCursorW(None, cid) {
                    SetCursor(Some(c));
                }
                return LRESULT(1);
            }
            _ => return DefWindowProcW(h, m, w, l),
        };
        win::push(win::Ev::Snip(id(h), event));
        LRESULT(0)
    }
}

pub(super) struct Window(pub isize);
impl Drop for Window {
    fn drop(&mut self) {
        win::destroy(self.0);
    }
}
impl Window {
    pub(super) fn new(a: Area, pin: bool) -> Result<Self> {
        // Register once, on demand. A broken capture class must not prevent shell startup.
        static CLASS_READY: std::sync::OnceLock<Result<()>> = std::sync::OnceLock::new();
        CLASS_READY.get_or_init(register).clone()?;
        unsafe {
            let mut ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            if pin {
                ex |= WS_EX_NOACTIVATE | WS_EX_LAYERED;
            }
            let h = CreateWindowExW(ex, CLASS, w!(""), WS_POPUP, a.x, a.y, a.w, a.h, None, None, Some(GetModuleHandleW(None)?.into()), None)?;
            let window = Self(id(h));
            if pin {
                SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA)?;
            } else {
                // Keep IME off by default so Chinese IME never hijacks single-letter tool shortcuts.
                let _ = ImmAssociateContextEx(h, HIMC::default(), 0);
            }
            Ok(window)
        }
    }
    pub(super) fn set_ime(&self, on: bool) {
        unsafe {
            let _ = ImmAssociateContextEx(hwnd(self.0), HIMC::default(), if on { IACE_DEFAULT } else { 0 });
        }
    }
    pub(super) fn canvas(&self, w: i32, h: i32) -> Result<Buffer> {
        let dc = Dc::get(Some(hwnd(self.0)))?;
        Buffer::new(dc.1, w, h)
    }
    pub(super) fn place(&self, r: Area) {
        unsafe {
            let _ = SetWindowPos(hwnd(self.0), None, r.x, r.y, r.w, r.h, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }
    pub(super) fn set_opacity(&self, alpha: u8) {
        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd(self.0), COLORREF(0), alpha, LWA_ALPHA);
        }
    }
    pub(super) fn show(&self, focus: bool) -> Result<()> {
        unsafe {
            let h = hwnd(self.0);
            let _ = ShowWindow(h, if focus { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if focus {
                let _ = SetForegroundWindow(h);
                if GetForegroundWindow() != h {
                    return Err(Error::empty());
                }
                let _ = SetFocus(Some(h));
                if GetFocus() != h {
                    return Err(Error::empty());
                }
            }
        }
        Ok(())
    }
}
pub(super) fn owns_mouse(h: isize) -> bool {
    unsafe { GetCapture() == hwnd(h) }
}
pub(super) fn release(h: isize) {
    if owns_mouse(h) {
        win::capture(None);
    }
}
pub(super) fn restore(h: isize) {
    unsafe {
        let _ = SetForegroundWindow(hwnd(h));
    }
}

// Selected bitmap must be removed from the DC before extraction and deletion.
pub(super) struct Buffer {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}
impl Buffer {
    fn new(src: HDC, w: i32, h: i32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(Some(src));
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let bitmap = CreateCompatibleBitmap(src, w, h);
            if bitmap.is_invalid() {
                let _ = DeleteDC(dc);
                return Err(Error::from_thread());
            }
            let old = SelectObject(dc, bitmap.into());
            if old.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                return Err(Error::from_thread());
            }
            Ok(Self { dc, bitmap, old })
        }
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
struct Dc(Option<HWND>, HDC);
impl Dc {
    fn get(h: Option<HWND>) -> Result<Self> {
        let dc = unsafe { GetDC(h) };
        if dc.is_invalid() {
            Err(Error::from_thread())
        } else {
            Ok(Self(h, dc))
        }
    }
}
impl Drop for Dc {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(self.0, self.1);
        }
    }
}

pub(super) fn freeze(m: &Monitor) -> Result<FrozenFrame> {
    if m.w < 2 || m.h < 2 || m.w > 16384 || m.h > 16384 || m.w as usize * m.h as usize > MAX_BYTES / 4 {
        return Err(Error::empty());
    }
    let src = Dc::get(None)?;
    let buf = Buffer::new(src.1, m.w, m.h)?;
    let mut bgra = vec![0; m.w as usize * m.h as usize * 4];
    unsafe {
        BitBlt(buf.dc, 0, 0, m.w, m.h, Some(src.1), m.x, m.y, SRCCOPY | CAPTUREBLT)?;
        if SelectObject(buf.dc, buf.old).is_invalid() {
            return Err(Error::from_thread());
        }
        let mut info = header(m.w, m.h);
        if GetDIBits(src.1, buf.bitmap, 0, m.h as u32, Some(bgra.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS) != m.h {
            return Err(Error::from_thread());
        }
    }
    for p in bgra.as_chunks_mut::<4>().0 {
        p[3] = 255;
    }
    Ok(FrozenFrame(Pixels { w: m.w as u32, h: m.h as u32, bgra }))
}

fn header(w: i32, h: i32) -> BITMAPINFO {
    BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() }
}
fn paint_image(dc: HDC, p: &Pixels, w: i32, h: i32) {
    paint_at(dc, p, Area { x: 0, y: 0, w, h })
}
fn paint_at(dc: HDC, p: &Pixels, a: Area) {
    unsafe {
        let (sw, sh) = (p.w as i32, p.h as i32);
        if a.w != sw || a.h != sh {
            let _ = SetStretchBltMode(dc, HALFTONE);
            let _ = SetBrushOrgEx(dc, 0, 0, None);
        }
        StretchDIBits(dc, a.x, a.y, a.w, a.h, 0, 0, sw, sh, Some(p.bgra.as_ptr().cast()), &header(sw, sh), DIB_RGB_COLORS, SRCCOPY);
    }
}
fn rect(a: Area) -> RECT {
    RECT { left: a.x, top: a.y, right: a.x + a.w, bottom: a.y + a.h }
}
fn text(dc: HDC, a: Area, s: &str, c: u32) {
    unsafe {
        SetTextColor(dc, COLORREF(c));
        DrawTextW(dc, &mut s.encode_utf16().collect::<Vec<_>>(), &mut rect(a), DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
}
// Cache only the optical background; hover and tool changes paint over it.
pub(super) struct Glass {
    bar: Area,
    region: Area,
    pixels: Pixels,
    badge: Option<(Area, Area, Pixels)>,
}

fn pill(dc: HDC, a: Area, c: u32) {
    unsafe {
        SetDCBrushColor(dc, COLORREF(c));
        let brush = SelectObject(dc, GetStockObject(DC_BRUSH));
        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
        let _ = RoundRect(dc, a.x, a.y, a.x + a.w, a.y + a.h, a.h, a.h);
        SelectObject(dc, brush);
        SelectObject(dc, pen);
    }
}

fn blend_over(dst: &mut Pixels, dst_origin: (i32, i32), src_area: Area, src_pm: &[u8]) {
    if src_area.w <= 0 || src_area.h <= 0 || dst.w == 0 || dst.h == 0 {
        return;
    }
    let sw = src_area.w as usize;
    let dw = dst.w as i32;
    let dh = dst.h as i32;
    let dst_stride = dst.w as usize * 4;
    for (sy, row) in src_pm.chunks_exact(sw * 4).take(src_area.h as usize).enumerate() {
        let dy = src_area.y - dst_origin.1 + sy as i32;
        if dy < 0 || dy >= dh {
            continue;
        }
        let drow = &mut dst.bgra[dy as usize * dst_stride..(dy as usize + 1) * dst_stride];
        for (sx, src) in row.as_chunks::<4>().0.iter().enumerate() {
            let dx = src_area.x - dst_origin.0 + sx as i32;
            if dx < 0 || dx >= dw {
                continue;
            }
            let inv = 255 - src[3] as u16;
            let dst_px = &mut drow[dx as usize * 4..dx as usize * 4 + 4];
            for c in 0..3 {
                dst_px[c] = src[c].saturating_add(((dst_px[c] as u16 * inv + 127) / 255) as u8);
            }
            dst_px[3] = 255;
        }
    }
}

/// Optical floating text & icon helpers aligned 1:1 with `views::island` (micro-elevation shadow for crisp readability
/// across both the top OLED obsidian crown and clear lower Liquid Glass).
fn gtext(p: &smooth_compose::Painter, s: &str, r: smooth_core::Rect, size: f32, weight: u16, align: smooth_compose::Align, col: smooth_core::color::Color) {
    use smooth_compose::TextStyle;
    let back = smooth_core::color::Color::BLACK.alpha(0.42 * col.a);
    p.text(s, r.offset(0.0, 0.75), TextStyle { size, weight, align, color: back, wrap: false });
    p.text(s, r, TextStyle { size, weight, align, color: col, wrap: false });
}

fn gicon(p: &smooth_compose::Painter, glyph: char, r: smooth_core::Rect, size: f32, col: smooth_core::color::Color) {
    let back = smooth_core::color::Color::BLACK.alpha(0.38 * col.a);
    p.icon(glyph, r.offset(0.0, 0.7), size, back);
    p.icon(glyph, r, size, col);
}

fn draw_tool_glyph(p: &smooth_compose::Painter, tool: Tool, box_r: smooth_core::Rect, col: smooth_core::color::Color, next_num: u32) {
    use crate::ui::g;
    use smooth_compose::Align;
    use smooth_core::{color::Color, rect};
    let cx = box_r.cx();
    let cy = box_r.cy();
    let shadow = Color::BLACK.alpha(0.38 * col.a);
    match tool {
        Tool::Select => {
            let draw = |oy: f32, c: Color| {
                let (l, t, r, b) = (cx - 5.5, cy - 4.8 + oy, cx + 5.5, cy + 4.8 + oy);
                let (arm, th) = (3.8, 1.45);
                p.fill(rect(l, t, arm, th), 0.6, c);
                p.fill(rect(l, t, th, arm), 0.6, c);
                p.fill(rect(r - arm, t, arm, th), 0.6, c);
                p.fill(rect(r - th, t, th, arm), 0.6, c);
                p.fill(rect(l, b - th, arm, th), 0.6, c);
                p.fill(rect(l, b - arm, th, arm), 0.6, c);
                p.fill(rect(r - arm, b - th, arm, th), 0.6, c);
                p.fill(rect(r - th, b - arm, th, arm), 0.6, c);
            };
            draw(0.7, shadow);
            draw(0.0, col);
        }
        Tool::Rect => {
            let r = rect(cx - 5.5, cy - 4.2, 11.0, 8.4);
            p.stroke(r.offset(0.0, 0.7), 2.1, 1.45, shadow);
            p.stroke(r, 2.1, 1.45, col);
        }
        Tool::Arrow => {
            gicon(p, '\u{E8AD}', box_r, 12.5, col);
        }
        Tool::Brush => {
            gicon(p, g::EDIT, box_r, 13.0, col);
        }
        Tool::Highlight => {
            gicon(p, '\u{E7E6}', box_r, 12.5, col);
        }
        Tool::Number => {
            let r = 6.0;
            p.arc(cx, cy + 0.7, r, 1.35, 0.0, 1.0, shadow);
            p.arc(cx, cy, r, 1.35, 0.0, 1.0, col);
            let label = next_num.min(99).to_string();
            let fs = if next_num >= 10 { 7.8 } else { 9.2 };
            gtext(p, &label, rect(cx - r, cy - r - 0.3, r * 2.0, r * 2.0), fs, 700, Align::Center, col);
        }
        Tool::Text => {
            gtext(p, "T", box_r.offset(0.0, -0.5), 14.0, 700, Align::Center, col);
        }
        Tool::Mosaic => {
            // Crisp 3x2 mosaic pixelation grid
            let draw = |oy: f32, hi: Color, lo: Color| {
                let (x0, y0, cell, gap) = (cx - 5.4, cy - 3.6 + oy, 3.1, 0.75);
                for row in 0..2 {
                    for col_i in 0..3 {
                        let c = if (row + col_i) % 2 == 0 { hi } else { lo };
                        p.fill(rect(x0 + col_i as f32 * (cell + gap), y0 + row as f32 * (cell + gap), cell, cell), 0.7, c);
                    }
                }
            };
            draw(0.7, shadow, shadow.alpha(0.5));
            draw(0.0, col, col.alpha(0.36));
        }
        Tool::Redact => {
            // Solid opaque privacy mask bar (visually distinct from checkerboard Mosaic)
            let r = rect(cx - 6.0, cy - 3.8, 12.0, 7.6);
            p.fill(r.offset(0.0, 0.7), 2.4, shadow);
            p.fill(r, 2.4, col);
            let bar = rect(cx - 3.4, cy - 0.7, 6.8, 1.4);
            p.fill(bar, 0.7, Color::BLACK.alpha(0.65));
        }
    }
}

impl Editor {
    fn sample_backdrop(&self, region: Area) -> Vec<u8> {
        let rw = region.w.max(0) as usize;
        let rh = region.h.max(0) as usize;
        let mut bgra = Vec::with_capacity(rw * rh * 4);
        let a = if self.selection.valid() { self.selection } else { self.snap_hover.unwrap_or_default() };
        for row in region.y..region.y + region.h {
            for col in region.x..region.x + region.w {
                let (src, x, y) = if a.valid() && a.contains((col, row)) {
                    if self.selection.valid() {
                        if let Some(p) = &self.flat {
                            (p, col - a.x, row - a.y)
                        } else {
                            (&self.frame.0, col, row)
                        }
                    } else {
                        (&self.frame.0, col, row)
                    }
                } else {
                    (&self.shade, col, row)
                };
                if src.w == 0 || src.h == 0 {
                    bgra.extend_from_slice(&[0, 0, 0, 255]);
                    continue;
                }
                let cx = x.clamp(0, src.w as i32 - 1) as usize;
                let cy = y.clamp(0, src.h as i32 - 1) as usize;
                let i = (cy * src.w as usize + cx) * 4;
                if let Some(px) = src.bgra.get(i..i + 4) {
                    bgra.extend_from_slice(px);
                } else {
                    bgra.extend_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
        bgra
    }

    pub(super) fn liquid_capsule(&self, target: Area) -> (Area, Pixels) {
        let scale = self.scale();
        let pad = (32. * scale).ceil() as i32;
        let bounds = self.layout.bounds;
        let x = (target.x - pad).max(0);
        let y = (target.y - pad).max(0);
        let region = Area { x, y, w: (target.x + target.w + pad).min(bounds.w) - x, h: (target.y + target.h + pad).min(bounds.h) - y };
        let mut bgra = self.sample_backdrop(region);
        // Align 1:1 with Monolith's Top-Obsidian-to-Liquid-Glass Dynamic Island (`dark = true`, `density = 0.62`, zero muddy glaze).
        let shape = smooth_compose::Shape { rect: smooth_core::rect((target.x - x) as f32, (target.y - y) as f32, target.w as f32, target.h as f32), radius: target.h as f32 * 0.5 };
        let empty = vec![0u8; (target.w * target.h * 4) as usize];
        smooth_compose::optics::composite_preview(&mut bgra, region.w, region.h, shape, &[], scale, true, 0.62, &empty);
        (region, Pixels { w: region.w as u32, h: region.h as u32, bgra })
    }

    fn glass_background(&self, bar: Area) -> Glass {
        let (region, pixels) = self.liquid_capsule(bar);
        Glass { bar, region, pixels, badge: None }
    }

    fn active_bar(&self) -> Area {
        self.words.as_ref().map_or_else(|| self.toolbar(), |read| read.bar(self))
    }

    fn word_status(&self, p: &smooth_compose::Painter, read: &words::Reading, slot: smooth_core::Rect) {
        use smooth_compose::Align;
        use smooth_core::{
            color::{rgb, Color},
            rect,
        };
        let white = Color::WHITE;
        let cy = slot.cy();
        p.fill(rect(slot.x, cy - 8., 1., 16.), 0.5, white.alpha(0.15));
        let text_area = slot.inset(12., 0.);
        if read.busy || read.words.is_empty() {
            let (msg, col) = if read.busy { ("剪贴板繁忙，请重试", rgb(0xfbbf24)) } else { ("正在识别文字…", white) };
            p.circle(text_area.x + 3., cy, 3., col.alpha(0.88));
            gtext(p, msg, rect(text_area.x + 13., 0., (text_area.w - 13.).max(1.), slot.h), 12., 500, Align::Left, col);
            return;
        }
        let count = format!("{} / {}", read.chosen.len(), read.words.len());
        let w = (p.measure(&count, 11.5, 600).ceil() + 18.).min(text_area.w);
        let cap = rect(text_area.x + text_area.w - w, cy - 11., w, 22.);
        p.fill(cap, 11., white.alpha(0.10));
        p.stroke_gradient(cap, 11., 0.8, &[(0., white.alpha(0.24)), (1., white.alpha(0.07))], false);
        gtext(p, &count, cap, 11.5, 600, Align::Center, white.alpha(0.94));
        let room = cap.x - text_area.x - 8.;
        if let Some(label) = ["拖选文字 · 双击选行", "拖选文字", "已选"].into_iter().find(|s| p.measure(s, 12., 500) <= room) {
            gtext(p, label, rect(text_area.x, 0., room, slot.h), 12., 500, Align::Left, white.alpha(0.88));
        }
    }

    fn controls(&self, bar: Area) -> Result<Vec<u8>> {
        use crate::ui::g;
        use smooth_compose::{Align, TextStyle};
        use smooth_core::{
            color::{rgb, Color},
            rect,
        };
        let k = if self.words.is_some() { (bar.h as f32 / 46.).min(bar.w as f32 / 266.) } else { self.scale().min(bar.w as f32 / edit::width() as f32) };
        let white = Color::WHITE;
        let obsidian = rgb(0x090b10);
        let amber = rgb(0xfbbf24);
        self.gfx.offscreen(bar.w as u32, bar.h as u32, k, |p| {
            let area = p.area();
            // Whisper-fine achromatic crystal specular rim aligned with `views::island` (zero cyan tint).
            p.stroke_gradient(area.inset(0.4, 0.4), area.h * 0.5 - 0.4, 0.85, &[(0.0, white.alpha(0.24)), (0.36, white.alpha(0.06)), (0.72, white.alpha(0.04)), (1.0, white.alpha(0.14))], false);
            if !self.selection.valid() {
                if let Some(err) = self.error {
                    let tw = p.measure(err, 12.5, 600);
                    let total = 14.0 + tw;
                    let x0 = area.cx() - total * 0.5;
                    p.circle(x0 + 4.0, area.cy(), 3.5, amber);
                    gtext(p, err, rect(x0 + 14.0, 0.0, tw + 4.0, area.h), 12.5, 600, Align::Left, white);
                    return;
                }
                let items: &[(&str, &str)] = if self.snap_gen == 0 {
                    &[("", "拖动框选原图"), ("Esc", "取消")]
                } else if self.layout.outputs.len() == 1 {
                    if self.snap_levels > 1 {
                        &[("", "单击吸附"), ("滚轮", "切层级"), ("Tab", "跨屏"), ("Esc", "取消")]
                    } else {
                        &[("", "单击吸附 / 拖动框选"), ("Tab", "跨屏"), ("Ctrl+A", "全屏"), ("Esc", "取消")]
                    }
                } else {
                    &[("", "单击吸附 / 跨屏框选"), ("Ctrl+A", "当前屏"), ("Esc", "取消")]
                };
                let mut total = 0.0_f32;
                let mut widths = Vec::with_capacity(items.len());
                for (idx, (key, text_s)) in items.iter().enumerate() {
                    if idx > 0 {
                        total += 16.0;
                    }
                    let kw = if key.is_empty() { 0.0 } else { (p.measure(key, 11.0, 600) + 12.0).ceil() };
                    let tw = p.measure(text_s, 12.0, 500).ceil();
                    let w = if kw > 0.0 { kw + 6.0 + tw } else { tw };
                    widths.push((kw, tw));
                    total += w;
                }
                let mut x = area.cx() - total * 0.5;
                for (idx, ((key, text_s), (kw, tw))) in items.iter().zip(widths).enumerate() {
                    if idx > 0 {
                        p.circle(x + 8.0, area.cy(), 1.3, white.alpha(0.32));
                        x += 16.0;
                    }
                    if kw > 0.0 {
                        let cap = rect(x, area.cy() - 10.5, kw, 21.0);
                        p.fill(cap, 6.5, white.alpha(0.11));
                        p.stroke_gradient(cap, 6.5, 0.8, &[(0.0, white.alpha(0.28)), (1.0, white.alpha(0.10))], false);
                        gtext(p, key, cap, 11.0, 600, Align::Center, white.alpha(0.92));
                        x += kw + 6.0;
                    }
                    gtext(p, text_s, rect(x, 0.0, tw + 2.0, area.h), 12.0, 500, Align::Left, white.alpha(0.86));
                    x += tw;
                }
                return;
            }
            let next_num = self.next_number();
            let pill_h = (area.h - 10.0).clamp(16.0, 36.0);
            let inset_y = ((area.h - pill_h) * 0.5).max(2.0);
            let draw_button = |act: Action, label: &str, r: Area| {
                let selected = act == Action::Pick(self.tool);
                let hover = self.hover == Some(act);
                let off = (self.words.as_ref().is_some_and(|r| r.words.is_empty()) && matches!(act, Action::Copy | Action::All))
                    || (act == Action::Scroll && (self.snap_gen == 0 || !self.marks.is_empty()))
                    || (act == Action::Undo && self.marks.is_empty())
                    || (act == Action::Redo && self.redo.is_empty());
                let primary = act == Action::Copy && !off;
                let cell = rect((r.x - bar.x) as f32 / k, 0., r.w as f32 / k, area.h);
                let has_div = matches!(act, Action::Undo | Action::Scroll);
                if has_div {
                    p.fill(rect(cell.x + 0.5, area.cy() - 8.5, 1.0, 17.0), 0.5, white.alpha(0.15));
                }

                // Concentric inner pill geometry (`outer R = 23`, `inset = 5` -> `inner R = 18`).
                let inner = match act {
                    Action::Pick(_) | Action::Color | Action::Undo | Action::Redo | Action::Close(_) => {
                        let d = pill_h.min(cell.w - if has_div { 4.0 } else { 2.0 }).max(18.0);
                        let cx = cell.cx() + if has_div { 1.0 } else { 0.0 };
                        rect(cx - d * 0.5, area.cy() - d * 0.5, d, d)
                    }
                    Action::Copy => cell.inset(1.0, inset_y),
                    _ => cell.inset(2.0, inset_y),
                };
                let radius = inner.h * 0.5;

                if primary {
                    let (top, bot) = if hover { (white, white.alpha(0.92)) } else { (white.alpha(0.96), white.alpha(0.84)) };
                    p.fill_gradient(inner, radius, &[(0.0, top), (1.0, bot)], false);
                    p.stroke_gradient(inner, radius, 0.9, &[(0.0, white.alpha(0.85)), (0.5, white.alpha(0.25)), (1.0, white.alpha(0.45))], false);
                } else if selected {
                    p.fill(inner, radius, obsidian.alpha(0.18));
                    p.fill_gradient(inner, radius, &[(0.0, white.alpha(0.24)), (1.0, white.alpha(0.11))], false);
                    p.stroke_gradient(inner, radius, 0.9, &[(0.0, white.alpha(0.46)), (0.48, white.alpha(0.08)), (1.0, white.alpha(0.24))], true);
                } else if hover && !off {
                    p.fill_gradient(inner, radius, &[(0.0, white.alpha(0.15)), (1.0, white.alpha(0.07))], false);
                    p.stroke_gradient(inner, radius, 0.85, &[(0.0, white.alpha(0.26)), (0.5, white.alpha(0.06)), (1.0, white.alpha(0.14))], true);
                }

                let fg = if off {
                    white.alpha(0.32)
                } else if selected || hover {
                    white
                } else {
                    white.alpha(0.86)
                };

                match act {
                    Action::Pick(tool) => draw_tool_glyph(p, tool, inner, fg, next_num),
                    Action::Color => {
                        let sw = ink::swatch(self.ink_color);
                        let dot = rgb(sw.rgb);
                        let cx = inner.cx();
                        let cy = inner.cy();
                        p.circle(cx, cy + 0.7, 6.6, Color::BLACK.alpha(0.38));
                        p.circle(cx, cy, 6.4, white.alpha(if hover { 0.98 } else { 0.86 }));
                        p.circle(cx, cy, 4.9, dot);
                    }
                    Action::Undo => gicon(p, '\u{E7A7}', inner, 13.5, fg),
                    Action::Redo => gicon(p, '\u{E7A6}', inner, 13.5, fg),
                    Action::Close(false) => gicon(p, g::BACK, inner, 14., fg),
                    Action::Close(true) => gicon(p, g::CLOSE, inner, 11.5, fg),
                    Action::Ocr => {
                        let tw = p.measure("OCR", 11.5, 600);
                        let total = 12.0 + 3.0 + tw;
                        let x0 = inner.cx() - total * 0.5;
                        gicon(p, g::TEXT, rect(x0, inner.y, 12.0, inner.h), 11.5, fg);
                        gtext(p, "OCR", rect(x0 + 15.0, inner.y, tw + 2.0, inner.h), 11.5, 600, Align::Left, fg);
                    }
                    Action::Pin => {
                        let tw = p.measure(label, 11.5, 500);
                        let total = 12.0 + 3.0 + tw;
                        let x0 = inner.cx() - total * 0.5;
                        gicon(p, g::PIN, rect(x0, inner.y, 12.0, inner.h), 11.5, fg);
                        gtext(p, label, rect(x0 + 15.0, inner.y, tw + 2.0, inner.h), 11.5, 500, Align::Left, fg);
                    }
                    Action::Copy if !off => {
                        let tw = p.measure(label, 12.0, 600);
                        let total = 12.5 + 3.5 + tw;
                        let x0 = inner.cx() - total * 0.5;
                        p.icon(g::COPY, rect(x0, inner.y, 12.5, inner.h), 12.0, obsidian);
                        p.text(label, rect(x0 + 16.0, inner.y, tw + 2.0, inner.h), TextStyle { size: 12.0, weight: 600, align: Align::Left, color: obsidian, wrap: false });
                    }
                    _ => gtext(p, label, inner, 11.5, 500, Align::Center, fg),
                }
            };
            if let Some(read) = &self.words {
                let buttons = words::Reading::buttons(bar);
                let back = buttons[0].2;
                self.word_status(p, read, rect((back.x + back.w - bar.x) as f32 / k, 0., (buttons[1].2.x - back.x - back.w) as f32 / k, area.h));
                for (act, label, r) in buttons {
                    draw_button(act, label, r);
                }
            } else {
                for (act, label, r) in bar.buttons() {
                    draw_button(act, label, r);
                }
            }
        })
    }

    // Hovering a control never changes the frozen frame or OCR selection.
    pub(super) fn paint_toolbar(&self) {
        let Ok(dc) = Dc::get(Some(hwnd(self.window.0))) else { return };
        let bar = self.active_bar();
        self.draw_bar(self.canvas.dc);
        unsafe {
            let _ = BitBlt(dc.1, bar.x, bar.y, bar.w, bar.h, Some(self.canvas.dc), bar.x, bar.y, SRCCOPY);
        }
    }

    fn draw_bar(&self, dc: HDC) {
        let bar = self.active_bar();
        let mut cache = self.glass.borrow_mut();
        if cache.as_ref().is_some_and(|cached| cached.bar != bar) {
            *cache = None;
        }
        let glass = cache.get_or_insert_with(|| self.glass_background(bar));
        if let Ok(labels) = self.controls(bar) {
            let mut display = glass.pixels.clone();
            blend_over(&mut display, (glass.region.x, glass.region.y), bar, &labels);
            paint_at(dc, &display, glass.region);
        } else {
            paint_at(dc, &glass.pixels, glass.region);
            if let Some(read) = &self.words {
                let [(.., back), (.., all), (.., copy)] = words::Reading::buttons(bar);
                text(dc, back, "返回", 0xffffff);
                let status = if read.busy {
                    "剪贴板繁忙".into()
                } else if read.words.is_empty() {
                    "识别中…".into()
                } else {
                    format!("已选 {}/{}", read.chosen.len(), read.words.len())
                };
                text(dc, Area { x: back.x + back.w, w: all.x - back.x - back.w, ..bar }, &status, 0xffffff);
                if !read.words.is_empty() {
                    text(dc, all, "全选", 0xffffff);
                    text(dc, copy, "复制", 0xffffff);
                }
            } else if self.selection.valid() {
                for (act, label, r) in bar.buttons() {
                    text(dc, r, label, if act == Action::Pick(self.tool) { 0xffffff } else { 0xd4d4d8 });
                }
            } else {
                text(dc, bar, self.error.unwrap_or("单击吸附 / 拖动框选     Tab 跨屏     Esc 取消"), 0xffffff);
            }
        }
    }

    fn draw_badge(&self, dc: HDC, badge: Area, label: &str, dot: Option<smooth_core::color::Color>) {
        use smooth_compose::Align;
        use smooth_core::color::{rgb, Color};
        let k = self.scale();
        let white = Color::WHITE;
        let settled = self.drag.is_none() && self.selection.valid();

        let overlay = self.gfx.offscreen(badge.w as u32, badge.h as u32, k, |p| {
            let area = p.area();
            let rad = area.h * 0.5;
            if !settled {
                // Fast zero-optics obsidian glass pill while dragging or hovering snap targets so motion stays 120Hz+
                p.fill_gradient(area, rad, &[(0.0, rgb(0x0b0d13).alpha(0.86)), (1.0, rgb(0x141822).alpha(0.76))], false);
            }
            p.stroke_gradient(area.inset(0.4, 0.4), rad - 0.4, 0.85, &[(0.0, white.alpha(0.28)), (0.5, white.alpha(0.06)), (1.0, white.alpha(0.16))], false);
            if let Some(dot_col) = dot {
                let tw = p.measure(label, 12.0, 600);
                let x0 = (area.cx() - (tw + 14.0) * 0.5).max(8.0);
                p.circle(x0 + 4.0, area.cy(), 4.1, white.alpha(0.55));
                p.circle(x0 + 4.0, area.cy(), 3.2, dot_col);
                gtext(p, label, smooth_core::rect(x0 + 12.0, 0.0, (area.w - x0 - 16.0).max(1.0), area.h), 12.0, 600, Align::Left, white);
            } else {
                gtext(p, label, area, 12.0, 600, Align::Center, white.alpha(0.94));
            }
        });

        let Ok(fg) = overlay else {
            pill(dc, badge, 0x161412);
            text(dc, badge, label, 0xffffff);
            return;
        };

        if settled {
            let mut cache = self.glass.borrow_mut();
            let glass = cache.get_or_insert_with(|| self.glass_background(self.toolbar()));
            if !glass.badge.as_ref().is_some_and(|(b, _, _)| *b == badge) {
                let (region, pixels) = self.liquid_capsule(badge);
                glass.badge = Some((badge, region, pixels));
            }
            let (_, region, pixels) = glass.badge.as_ref().unwrap();
            let mut display = pixels.clone();
            blend_over(&mut display, (region.x, region.y), badge, &fg);
            paint_at(dc, &display, *region);
        } else {
            let mut display = Pixels { w: badge.w as u32, h: badge.h as u32, bgra: self.sample_backdrop(badge) };
            blend_over(&mut display, (badge.x, badge.y), badge, &fg);
            paint_at(dc, &display, badge);
        }
    }

    fn draw_typing(&self, dc: HDC, draft: &TextDraft) {
        use smooth_core::color::{rgb, Color};
        let a = self.selection;
        let display = draft.display_text();
        let bounds = ink::text_bounds(&self.gfx, draft.at, &display, draft.size, draft.scale);
        let box_x = (a.x + bounds.x).clamp(a.x, (a.x + a.w - 8).max(a.x));
        let box_y = (a.y + bounds.y).clamp(a.y, (a.y + a.h - 8).max(a.y));
        let box_w = bounds.w.min((a.x + a.w - box_x).max(8)).max(8);
        let box_h = bounds.h.min((a.y + a.h - box_y).max(8)).max(8);
        let box_area = Area { x: box_x, y: box_y, w: box_w, h: box_h };
        let rel_origin = (box_x - a.x, box_y - a.y);

        // Layer 1: backdrop + dark translucent plate BEHIND text so glyphs stay vivid.
        let k = draft.scale;
        let mut tile = Pixels { w: box_w as u32, h: box_h as u32, bgra: self.sample_backdrop(box_area) };
        if let Ok(plate) = self.gfx.offscreen(box_w as u32, box_h as u32, k, |p| {
            p.fill(p.area(), 6.0, rgb(0x090b10).alpha(0.32));
        }) {
            blend_over(&mut tile, (box_x, box_y), box_area, &plate);
        }

        // Layer 2: live rasterized text over the translucent plate.
        if !display.is_empty() {
            ink::draw_text_colored(&self.gfx, &mut tile, rel_origin, draft.at, &display, draft.size, draft.scale, draft.color);
        }

        // Layer 3: crisp editing frame, selection, IME preedit underline, and caret ON TOP.
        let sz = draft.size.clamp(12.0, 56.0);
        let line_h = (sz * 1.32).ceil();
        let origin_x = (draft.at.0 - rel_origin.0) as f32 / k;
        let origin_y = (draft.at.1 - rel_origin.1) as f32 / k;
        let cur_line = &draft.lines[draft.row.min(draft.lines.len().saturating_sub(1))];
        let disp_line = cur_line.display_text();
        let caret_chars = cur_line.display_caret();
        let before_caret: String = disp_line.chars().take(caret_chars).collect();
        let caret_dx = self.gfx.shared.measure(&before_caret, sz, 700, None).0;
        let caret_dy = draft.row as f32 * line_h;

        if let Ok(overlay) = self.gfx.offscreen(box_w as u32, box_h as u32, k, |p| {
            let area = p.area();
            p.stroke(area.inset(0.5, 0.5), 6.0, 1.0, Color::WHITE.alpha(0.68));
            if let Some((sa, sb)) = cur_line.preedit_range() {
                let s0: String = disp_line.chars().take(sa).collect();
                let s1: String = disp_line.chars().take(sb).collect();
                let x0 = origin_x + self.gfx.shared.measure(&s0, sz, 700, None).0;
                let x1 = origin_x + self.gfx.shared.measure(&s1, sz, 700, None).0;
                p.fill(smooth_core::rect(x0, origin_y + caret_dy + line_h - 2.5, (x1 - x0).max(2.0), 1.8), 0.9, Color::WHITE.alpha(0.9));
            } else {
                let (sa, sb) = cur_line.selection();
                if sa != sb {
                    let s0 = cur_line.before(sa);
                    let s1 = cur_line.before(sb);
                    let x0 = origin_x + self.gfx.shared.measure(&s0, sz, 700, None).0;
                    let x1 = origin_x + self.gfx.shared.measure(&s1, sz, 700, None).0;
                    p.fill(smooth_core::rect(x0, origin_y + caret_dy, (x1 - x0).max(2.0), line_h), 3.0, Color::WHITE.alpha(0.28));
                }
            }
            p.fill(smooth_core::rect(origin_x + caret_dx, origin_y + caret_dy + 1.5, 1.8, (line_h - 3.0).max(8.0)), 0.9, Color::WHITE);
        }) {
            blend_over(&mut tile, (box_x, box_y), box_area, &overlay);
        }
        paint_at(dc, &tile, box_area);

        // Position the Windows IME candidate popup right beside our caret.
        let ime_x = box_x + ((origin_x + caret_dx) * k).round() as i32;
        let ime_y = box_y + ((origin_y + caret_dy) * k).round() as i32;
        win::caret(self.window.0, ime_x, ime_y, (line_h * k).round() as i32);
    }

    fn draw_snap_preview(&self, dc: HDC, snap: Area) {
        let k = self.scale();
        unsafe {
            let saved = SaveDC(dc);
            IntersectClipRect(dc, snap.x, snap.y, snap.x + snap.w, snap.y + snap.h);
            paint_image(dc, &self.frame.0, self.layout.bounds.w, self.layout.bounds.h);
            let _ = RestoreDC(dc, saved);
        }
        let dim = format!("{} × {}", snap.w, snap.h);
        let (screen, _) = self.layout.screen(snap);
        let h = ((28. * k).round() as i32).min(screen.h).max(2);
        let w = ((((self.gfx.shared.measure(&dim, 12.0, 600, None).0 + 24.0).max(96.0)) * k).round() as i32).min(screen.w).max(2);
        let x = snap.x.clamp(screen.x, (screen.x + screen.w - w).max(screen.x));
        let y = (snap.y - h - 10).clamp(screen.y, (screen.y + screen.h - h).max(screen.y));
        let badge = Area { x, y, w, h };
        let bar = self.toolbar();
        if bar.overlap(badge) == 0 && badge.overlap(snap) == 0 {
            self.draw_badge(dc, badge, &dim, None);
        }
        unsafe {
            let outer = Area {
                x: (snap.x - 1).max(0),
                y: (snap.y - 1).max(0),
                w: (snap.w + 2).min(self.layout.bounds.w - (snap.x - 1).max(0)),
                h: (snap.h + 2).min(self.layout.bounds.h - (snap.y - 1).max(0)),
            };
            SetDCBrushColor(dc, COLORREF(0x201c1a));
            FrameRect(dc, &rect(outer), HBRUSH(GetStockObject(DC_BRUSH).0));
            SetDCBrushColor(dc, COLORREF(0xffffff));
            FrameRect(dc, &rect(snap), HBRUSH(GetStockObject(DC_BRUSH).0));
        }
        if bar.overlap(badge) == 0 && badge.overlap(snap) != 0 {
            self.draw_badge(dc, badge, &dim, None);
        }
    }

    fn badge_text(&self, dim: &str) -> String {
        if let Some(err) = self.error {
            return err.to_string();
        }
        if let Some(act) = self.hover {
            if let Some((_, label, _)) = edit::BUTTONS.iter().find(|(a, _, _)| *a == act) {
                return match act {
                    Action::Color => format!("颜色：{} (C 切换)", ink::swatch(self.ink_color).name),
                    Action::Pick(Tool::Highlight) => "荧光笔 (H) · 滚轮调粗 · C换色".into(),
                    Action::Pick(Tool::Number) => format!("编号 #{} (N) · 滚轮调大小 · C换色", self.next_number()),
                    Action::Pick(Tool::Rect) => "矩形 (R) · 滚轮调粗 · C换色".into(),
                    Action::Pick(Tool::Arrow) => "箭头 (A) · 滚轮调粗 · C换色".into(),
                    Action::Pick(Tool::Brush) => "画笔 (P) · 滚轮调粗 · C换色".into(),
                    Action::Pick(Tool::Text) => "文字 (T) · 滚轮调字号 · C换色".into(),
                    Action::Ocr => "OCR 识别文字 (O)".into(),
                    Action::Scroll if self.snap_gen == 0 => "贴图编辑不支持长截图".into(),
                    Action::Scroll => "长截图 (L) · 下滚停稳后自动拼接".into(),
                    Action::Pin => "贴到桌面 (F3 / Ctrl+X)".into(),
                    Action::Copy => "复制到剪贴板 (Enter)".into(),
                    _ => (*label).to_string(),
                };
            }
        }
        if let Some(hint) = &self.hint {
            return hint.clone();
        }
        dim.to_string()
    }

    fn draw_words(&self, dc: HDC, read: &words::Reading) {
        let a = self.selection;
        let k = self.scale();
        unsafe {
            let tint = Buffer::new(dc, 1, 1).ok();
            if let Some(src) = &tint {
                let _ = SetPixelV(src.dc, 0, 0, COLORREF(0xff9933));
            }
            let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
            for (run, chosen) in read.runs() {
                let (x, y) = (a.x + run.x, a.y + run.y);
                if let Some(src) = tint.as_ref().filter(|_| chosen) {
                    let _ = AlphaBlend(dc, x, y, run.w, run.h, src.dc, 0, 0, 1, 1, BLENDFUNCTION { SourceConstantAlpha: 64, ..Default::default() });
                }
                SetDCBrushColor(dc, COLORREF(if chosen { 0xff9933 } else { 0xad9d91 }));
                let h = if chosen { (k * 1.5).round() as i32 } else { 1 }.clamp(1, run.h);
                FillRect(dc, &rect(Area { x, y: y + run.h - h, w: run.w, h }), brush);
            }
        }
    }
    fn draw_selection(&self, dc: HDC) {
        let a = self.selection;
        let k = self.scale();
        if let Some(p) = self.flat.as_ref() {
            paint_at(dc, p, a);
        } else {
            unsafe {
                let saved = SaveDC(dc);
                IntersectClipRect(dc, a.x, a.y, a.x + a.w, a.y + a.h);
                paint_image(dc, &self.frame.0, self.layout.bounds.w, self.layout.bounds.h);
                let _ = RestoreDC(dc, saved);
            }
        }
        if let Some((r, p)) = self.preview() {
            paint_at(dc, &p, r)
        }
        if let Some(draft) = &self.typing {
            self.draw_typing(dc, draft);
        }
        if let Some(read) = &self.words {
            self.draw_words(dc, read);
            return;
        }
        let dim = format!("{} × {}", a.w, a.h);
        let badge_label = self.badge_text(&dim);
        let is_error = self.error.is_some();
        let badge_dot = if is_error {
            Some(smooth_core::color::rgb(0xfbbf24))
        } else if self.hover == Some(Action::Color) || (self.hover.is_none() && self.hint.is_some() && (self.tool.uses_color() || self.tool == Tool::Select)) {
            Some(smooth_core::color::rgb(ink::swatch(self.ink_color).rgb))
        } else {
            None
        };
        let badge = if matches!(self.drag, Some(Drag::Stroke(_))) {
            None
        } else {
            let (screen, _) = self.layout.screen(a);
            let h = ((28. * k).round() as i32).min(screen.h).max(2);
            let text_w = self.gfx.shared.measure(&badge_label, 12.0, 600, None).0 + if badge_dot.is_some() { 38.0 } else { 26.0 };
            let w = ((text_w.max(108.0) * k).round() as i32).min(screen.w).max(2);
            let x = a.x.clamp(screen.x, (screen.x + screen.w - w).max(screen.x));
            let y = (a.y - h - 10).clamp(screen.y, (screen.y + screen.h - h).max(screen.y));
            let mut b = Area { x, y, w, h };
            let mut show = true;
            if self.drag.is_none() {
                let bar = self.toolbar();
                if bar.overlap(b) != 0 {
                    if !is_error && self.hover.is_none() && self.hint.is_none() {
                        show = false;
                    } else {
                        b.y = if bar.y - screen.y >= h { bar.y - h } else { bar.y + bar.h };
                    }
                }
            }
            show.then_some(b)
        };
        // When the badge sits outside the selection, draw its optical shadow first so the selection
        // border and corner handles stay crisp and unbroken along the top edge.
        if let Some(b) = badge.filter(|b| b.overlap(a) == 0) {
            self.draw_badge(dc, b, &badge_label, badge_dot);
        }
        unsafe {
            let outer = Area { x: (a.x - 1).max(0), y: (a.y - 1).max(0), w: (a.w + 2).min(self.layout.bounds.w - (a.x - 1).max(0)), h: (a.h + 2).min(self.layout.bounds.h - (a.y - 1).max(0)) };
            SetDCBrushColor(dc, COLORREF(0x201c1a));
            FrameRect(dc, &rect(outer), HBRUSH(GetStockObject(DC_BRUSH).0));
            SetDCBrushColor(dc, COLORREF(0xffffff));
            FrameRect(dc, &rect(a), HBRUSH(GetStockObject(DC_BRUSH).0));
        }
        if self.tool == Tool::Select && self.marks.is_empty() && self.drag.is_none() {
            let d = (9. * k).round() as i32;
            let inner = (d - 2).max(4);
            for (_, _, (x, y)) in a.handles() {
                pill(dc, Area { x: x - d / 2, y: y - d / 2, w: d, h: d }, 0x262220);
                pill(dc, Area { x: x - inner / 2, y: y - inner / 2, w: inner, h: inner }, 0xffffff);
            }
        }
        if let Some(b) = badge.filter(|b| b.overlap(a) != 0) {
            self.draw_badge(dc, b, &badge_label, badge_dot);
        }
    }
    /// Make the frozen desktop interactive before doing any toolbar optics.
    /// WM_PAINT draws the controls from the latest state (possibly a drag).
    pub(super) fn first_frame(&self) {
        let h = hwnd(self.window.0);
        if let Ok(dc) = Dc::get(Some(h)) {
            let b = self.layout.bounds;
            paint_image(dc.1, &self.shade, b.w, b.h);
        }
        unsafe {
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
    pub(super) fn paint(&self) {
        let Ok(dc) = Dc::get(Some(hwnd(self.window.0))) else { return };
        let b = self.layout.bounds;
        self.draw(self.canvas.dc);
        unsafe {
            let _ = BitBlt(dc.1, 0, 0, b.w, b.h, Some(self.canvas.dc), 0, 0, SRCCOPY);
        }
    }
    fn draw(&self, dc: HDC) {
        let b = self.layout.bounds;
        paint_image(dc, &self.shade, b.w, b.h);
        unsafe {
            SetBkMode(dc, TRANSPARENT);
            let font = CreateFontW(-(14. * self.scale()) as i32, 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI"));
            let old = SelectObject(dc, font.into());
            if self.drag.is_none() {
                self.draw_bar(dc);
            }
            if self.selection.valid() {
                let saved = SaveDC(dc);
                if self.drag.is_none() {
                    let a = self.active_bar();
                    ExcludeClipRect(dc, a.x, a.y, a.x + a.w, a.y + a.h);
                }
                self.draw_selection(dc);
                let _ = RestoreDC(dc, saved);
            } else if let Some(snap) = self.snap_hover.filter(|_| self.drag.is_none()) {
                let saved = SaveDC(dc);
                let a = self.toolbar();
                ExcludeClipRect(dc, a.x, a.y, a.x + a.w, a.y + a.h);
                self.draw_snap_preview(dc, snap);
                let _ = RestoreDC(dc, saved);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
        }
    }
}

impl Pin {
    pub(super) fn paint(&self) {
        let (w, h) = (self.state.rect.w, self.state.rect.h);
        if w <= 0 || h <= 0 {
            return;
        }
        let Ok(dc) = Dc::get(Some(hwnd(self.window.0))) else { return };
        let Ok(buf) = Buffer::new(dc.1, w, h) else {
            paint_image(dc.1, &self.image.0, w, h);
            return;
        };
        paint_image(buf.dc, &self.image.0, w, h);
        unsafe {
            // Subtle 1px obsidian edge so light pins stay clearly separated on white windows.
            SetDCBrushColor(buf.dc, COLORREF(0x2c2826));
            FrameRect(buf.dc, &RECT { left: 0, top: 0, right: w, bottom: h }, HBRUSH(GetStockObject(DC_BRUSH).0));
            if let Some(label) = self.state.hud_label(Instant::now()) {
                if w >= 64 && h >= 32 {
                    let badge = Area { x: 8, y: 8, w: (label.len() as i32 * 8 + 20).min(w - 16).max(48), h: 22 };
                    pill(buf.dc, badge, 0x161412);
                    SetBkMode(buf.dc, TRANSPARENT);
                    let font = CreateFontW(-12, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
                    let old = SelectObject(buf.dc, font.into());
                    text(buf.dc, badge, label, 0xf5f5f7);
                    SelectObject(buf.dc, old);
                    let _ = DeleteObject(font.into());
                }
            }
            let _ = BitBlt(dc.1, 0, 0, w, h, Some(buf.dc), 0, 0, SRCCOPY);
        }
    }
}

impl Window {
    // Clip rather than move a focused toolbar: a move to another DPI can
    // synchronously enqueue WM_DPICHANGED and cancel the capture.
    pub(super) fn scroll_region(&self, bar: Area, hidden: bool) -> bool {
        unsafe {
            let region = if hidden { CreateRectRgn(0, 0, 0, 0) } else { CreateRoundRectRgn(0, 0, bar.w + 1, bar.h + 1, bar.h, bar.h) };
            if region.is_invalid() {
                return false;
            }
            if SetWindowRgn(hwnd(self.0), Some(region), true) == 0 {
                let _ = DeleteObject(region.into());
                return false;
            }
            true
        }
    }
    pub(super) fn scroll_bar(&self, hud: &scroll::ScrollHud<'_>) {
        let bar = hud.bar;
        let Ok(dc) = Dc::get(Some(hwnd(self.0))) else { return };
        let Ok(buf) = Buffer::new(dc.1, bar.w, bar.h) else { return };
        unsafe {
            let dc0 = buf.dc;
            paint_image(dc0, hud.glass, bar.w, bar.h);
            SetBkMode(dc0, TRANSPARENT);
            let unit = bar.w / 6;
            let pad_y = (bar.h / 7).max(4);
            let has_thumb = bar.w >= 260 && bar.h >= 24;
            let thumb_x = (bar.h * 3 / 10).max(8);
            let thumb_h = (bar.h - pad_y * 2).max(8);
            let thumb_w = (thumb_h * 4 / 3).min(bar.w / 8).max(18);
            if has_thumb {
                let box_r = Area { x: thumb_x, y: pad_y, w: thumb_w, h: thumb_h };
                SetDCBrushColor(dc0, COLORREF(0x181615));
                FillRect(dc0, &rect(box_r), HBRUSH(GetStockObject(DC_BRUSH).0));
                let track_w = if thumb_w >= 22 { 3 } else { 0 };
                let img_w = (box_r.w - 2 - track_w).max(4);
                let img_h = (box_r.h - 2).max(4);
                if let Some(t) = hud.thumb.filter(|t| t.w > 0 && t.h > 0) {
                    let s = (img_w as f32 / t.w as f32).min(img_h as f32 / t.h as f32);
                    let dw = ((t.w as f32 * s).round() as i32).clamp(1, img_w);
                    let dh = ((t.h as f32 * s).round() as i32).clamp(1, img_h);
                    let dx = box_r.x + 1 + (img_w - dw) / 2;
                    let dy = box_r.y + 1 + (img_h - dh);
                    paint_at(dc0, t, Area { x: dx, y: dy, w: dw, h: dh });
                }
                if track_w > 0 {
                    let tx = box_r.x + box_r.w - 1 - track_w;
                    let ty = box_r.y + 1;
                    SetDCBrushColor(dc0, COLORREF(0x2a2826));
                    FillRect(dc0, &rect(Area { x: tx, y: ty, w: track_w, h: img_h }), HBRUSH(GetStockObject(DC_BRUSH).0));
                    let total_h = hud.height.max(hud.base_height).max(1) as u64;
                    let base_h = hud.base_height.max(1).min(total_h as u32) as u64;
                    let ind_h = (((img_h as u64 * base_h) / total_h) as i32).clamp(4_i32.min(img_h), img_h);
                    let ind_y = ty + img_h - ind_h;
                    SetDCBrushColor(dc0, COLORREF(0xb2eb71));
                    FillRect(dc0, &rect(Area { x: tx, y: ind_y, w: track_w, h: ind_h }), HBRUSH(GetStockObject(DC_BRUSH).0));
                }
                SetDCBrushColor(dc0, COLORREF(0x52504e));
                FrameRect(dc0, &rect(box_r), HBRUSH(GetStockObject(DC_BRUSH).0));
            }
            let info_x = if has_thumb { thumb_x + thumb_w + (bar.h / 5).max(8) } else { (bar.h * 3 / 10).max(10) };
            let info_w = (bar.w - 2 * unit - info_x - 4).max(0);
            let font_main = CreateFontW(-((bar.h * 13 / 48).max(12)), 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI"));
            let font_sub = CreateFontW(-((bar.h * 11 / 48).max(11)), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI"));
            let old = SelectObject(dc0, font_main.into());
            let draw_left = |a: Area, s: &str, c: u32| {
                if a.w <= 0 || a.h <= 0 {
                    return;
                }
                SetTextColor(dc0, COLORREF(c));
                DrawTextW(dc0, &mut s.encode_utf16().collect::<Vec<_>>(), &mut rect(a), DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
            };
            let dot_col = match hud.tone {
                scroll::ScrollTone::Ready => 0x90e87e,
                scroll::ScrollTone::Busy => 0x40c4ff,
                scroll::ScrollTone::Error => 0x8e9eff,
            };
            let top_y = (pad_y - 1).max(2);
            let top_h = ((bar.h - pad_y * 2) / 2).max(12);
            let dot_d = (bar.h / 7).clamp(5, 8);
            if info_w > dot_d + 8 {
                pill(dc0, Area { x: info_x, y: top_y + (top_h - dot_d) / 2, w: dot_d, h: dot_d }, dot_col);
                draw_left(Area { x: info_x + dot_d + 6, y: top_y, w: info_w - dot_d - 6, h: top_h }, hud.headline, 0xfafafa);
                let sub_y = top_y + top_h;
                let sub_h = (bar.h - pad_y - sub_y + 2).max(12);
                SelectObject(dc0, font_sub.into());
                let sub_col = if hud.tone == scroll::ScrollTone::Error { 0x8e9eff } else { 0xd0d0d6 };
                draw_left(Area { x: info_x, y: sub_y, w: info_w, h: sub_h }, hud.status, sub_col);
                SelectObject(dc0, font_main.into());
            }
            for (i, label) in [(2, "完成 ↵"), (1, "取消 Esc")] {
                let pad = (bar.h / 8).max(1);
                let b = Area { x: bar.w - i * unit + pad, y: pad, w: unit - pad * 2, h: bar.h - pad * 2 };
                pill(dc0, b, if i == 2 { 0xf0eee9 } else { 0x38332f });
                text(dc0, b, label, if i == 2 { 0x181414 } else { 0xffffff });
            }
            SelectObject(dc0, old);
            let _ = DeleteObject(font_main.into());
            let _ = DeleteObject(font_sub.into());
            let _ = BitBlt(dc.1, 0, 0, bar.w, bar.h, Some(dc0), 0, 0, SRCCOPY);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "release-only hidden editor benchmark with synthetic pixels"]
    fn profile_editor_open() -> Result<()> {
        let gfx = crate::test_gfx()?;
        for (w, h) in [(2560, 1440), (3840, 2160)] {
            let mut first = Vec::new();
            let mut samples = Vec::new();
            for _ in 0..9 {
                let monitor = Monitor { id: 1, name: String::new(), x: 0, y: 0, w, h, scale: 1.5, primary: true };
                let layout = Layout::new(vec![monitor]).unwrap();
                let frame = FrozenFrame(Pixels { w: w as u32, h: h as u32, bgra: vec![180; (w * h * 4) as usize] });
                let start = std::time::Instant::now();
                let window = Window::new(layout.bounds, false)?;
                let ed = Editor::new(window, layout, frame, 0, gfx.clone())?;
                ed.first_frame();
                unsafe {
                    GdiFlush().ok()?;
                }
                first.push(start.elapsed());
                ed.paint();
                unsafe {
                    GdiFlush().ok()?;
                }
                samples.push(start.elapsed());
            }
            first.sort();
            eprintln!("frozen desktop {w}x{h} median {:?} worst {:?}", first[4], first[8]);
            samples.sort();
            eprintln!("hidden editor {w}x{h} median {:?} worst {:?}", samples[4], samples[8]);
        }
        Ok(())
    }

    #[test]
    fn crossing_a_dpi_boundary_keeps_buttons_on_one_output_and_exports_only_flattened_ink() -> Result<()> {
        let left = Monitor { id: 10, name: "left".into(), x: -400, y: 0, w: 400, h: 500, scale: 1., primary: false };
        let right = Monitor { id: 11, name: "right".into(), x: 0, y: 0, w: 880, h: 500, scale: 1.5, primary: true };
        let layout = Layout::new(vec![left, right]).unwrap();
        let (w, h) = (1280, 500);
        let mut bgra = vec![0; w * h * 4];
        for (i, p) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (i % w) as f32 / w as f32;
            let y = (i / w) as f32 / h as f32;
            let t = (0.53 + 0.33 * (x * 6. + y * 3.).sin() - y) * 1.9;
            let edge = (-t.abs() * 9.).exp();
            p.copy_from_slice(&[(165. + 75. * x + 35. * edge) as u8, (129. + 95. * t + 90. * edge) as u8, (151. + 80. * x + 80. * t) as u8, 255]);
        }
        let window = Window::new(layout.bounds, false)?;
        let mut ed = Editor::new(window, layout, FrozenFrame(Pixels { w: w as u32, h: h as u32, bgra }), 0, crate::test_gfx()?)?;
        assert_eq!(ed.input(Input::Key(VK_X.0, true)), Action::None);
        ed.selection = Area { x: 219, y: 78, w: 870, h: 265 };
        assert_eq!(ed.scale(), 1.5);
        assert!(ed.toolbar().x >= 400);
        assert!(ed.controls(ed.toolbar()).is_ok());
        for mark in [
            Mark::Rect { a: (95, 59), b: (407, 201), scale: ed.scale(), width: 3.5, color: 0 },
            Mark::Arrow { a: (562, 35), b: (430, 103), scale: ed.scale(), width: 4.5, color: 3 },
            Mark::Brush { points: vec![(620, 48), (680, 92), (740, 62)], scale: ed.scale(), width: 4.0, color: 2 },
            Mark::Highlight { points: vec![(120, 210), (340, 210), (220, 210)], scale: ed.scale(), width: 20.0, color: 1 },
            Mark::Number { at: (780, 120), num: 1, scale: ed.scale(), size: 22.0, color: 4 },
            Mark::Mosaic { points: vec![(460, 150), (580, 175)], scale: ed.scale(), block: 12, radius: 18.0 },
            Mark::Redact { a: (135, 109), b: (363, 149) },
        ] {
            ed.drag = Some(Drag::Stroke(mark.clone()));
            assert!(ed.finish().is_none());
            let (r, tile) = ed.preview().unwrap();
            ed.drag = None;
            ed.append(mark);
            let flat = ed.finish().unwrap();
            assert_eq!(FrozenFrame::region(flat.pixels(), Area { x: r.x - ed.selection.x, y: r.y - ed.selection.y, ..r }), Some(tile));
        }
        ed.append(Mark::Text { at: (600, 195), text: "Monolith 文字标注".into(), scale: ed.scale(), size: 18.0, color: 1 });
        ed.tool = Tool::Mosaic;
        ed.draw(ed.canvas.dc);
        let out = ed.finish().unwrap();
        let offset = (109 * 870 + 135) * 4;
        assert_eq!(&out.0.bgra[offset..offset + 4], &[18, 13, 11, 255]);
        assert_eq!(ed.input(Input::Key(VK_X.0, true)), Action::Pin);
        assert_eq!(ed.input(Input::Key(VK_C.0, true)), Action::Copy);
        assert_eq!(ed.input(Input::Key(VK_O.0, false)), Action::Ocr);
        assert_eq!(ed.input(Input::Key(VK_ESCAPE.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Select);
        assert_eq!(ed.input(Input::Key(VK_ESCAPE.0, false)), Action::Close(true));
        if let Some(path) = std::env::var_os("MONOLITH_EXPORT_CAPTURE") {
            // Only this synthetic canvas may be exported by the test.
            let dir = std::path::PathBuf::from(path);
            std::fs::create_dir_all(&dir).unwrap();
            ed.tool = Tool::Mosaic;
            ed.draw(ed.canvas.dc);
            unsafe {
                let _ = SelectObject(ed.canvas.dc, ed.canvas.old);
                let mut pixels = smooth_platform::image::from_hbitmap(ed.canvas.bitmap).unwrap();
                for p in pixels.bgra.as_chunks_mut::<4>().0 {
                    p[3] = 255;
                }
                use windows::Win32::System::Com::*;
                let com = CoInitializeEx(None, COINIT_MULTITHREADED);
                let result = smooth_platform::image::save_png(&dir.join("editor.png"), &pixels).and_then(|_| smooth_platform::image::save_png(&dir.join("crop.png"), out.pixels()));
                if com.is_ok() {
                    CoUninitialize();
                }
                result?;
            }
        }
        Ok(())
    }

    #[test]
    fn hidden_native_editor_masks_only_the_display_and_interruption_keeps_a_pin() -> Result<()> {
        // No focus changes, screen reads, clipboard writes, visible windows or files.
        let monitor = Monitor { id: 1, name: String::new(), x: -640, y: -80, w: 640, h: 360, scale: 1.15, primary: false };
        let rect = Area { x: monitor.x, y: monitor.y, w: monitor.w, h: monitor.h };
        let window = Window::new(rect, false)?;
        let pixels = |v| Pixels { w: 640, h: 360, bgra: [v, v, v, 255].repeat(640 * 360) };
        let mut ed = Editor::new(window, Layout::new(vec![monitor]).unwrap(), FrozenFrame(pixels(240)), 0, crate::test_gfx()?)?;
        ed.shade = pixels(90);
        ed.drag = Some(Drag::Select((310, 190)));
        ed.move_to((20, 16));
        ed.draw(ed.canvas.dc);
        unsafe {
            assert_eq!(GetPixel(ed.canvas.dc, 30, 50), COLORREF(0xf0f0f0));
            assert_eq!(GetPixel(ed.canvas.dc, 450, 20), COLORREF(0x5a5a5a));
            assert_ne!(GetPixel(ed.canvas.dc, 20, 16), COLORREF(0xf0f0f0));
        }
        let p = Arc::new(ed.frame.crop(ed.selection).unwrap());
        assert_eq!(p.0.bgra, [240, 240, 240, 255].repeat(290 * 174));
        ed.drag = Some(Drag::Move((21, 20), ed.selection));
        ed.move_to((900, 500));
        assert_eq!(ed.selection, Area { x: 350, y: 186, w: 290, h: 174 });
        assert!(ed.toolbar().y < ed.selection.y);
        ed.drag = None;
        ed.draw(ed.canvas.dc);
        assert!(ed.glass.borrow().is_some());
        let a = ed.selection;
        ed.append(Mark::Redact { a: (0, 0), b: (16, 12) });
        assert_eq!(&ed.finish().unwrap().0.bgra[..4], &[18, 13, 11, 255]);
        assert_eq!(ed.selection, a);
        ed.undo();
        assert_eq!(&ed.finish().unwrap().0.bgra[..4], &[240, 240, 240, 255]);
        ed.input(Input::Key(VK_Y.0, true));
        assert_eq!(&ed.finish().unwrap().0.bgra[..4], &[18, 13, 11, 255]);

        let window = Window::new(rect, true)?;
        let h = window.0;
        let mut capture = Capture::default();
        let mut pin = Pin::new(window, p.clone(), rect);
        pin.state.begin_drag((8, 12), vec![]);
        capture.pins.push(pin);
        capture.pin_event(h, Input::Interrupted);
        assert_eq!(capture.pins.len(), 1);
        assert!(capture.pins[0].state.grab.is_none());
        capture.pin_event(h, Input::Cancel);
        assert_eq!(Arc::strong_count(&p), 1);
        assert!(!unsafe { IsWindow(Some(hwnd(h))) }.as_bool());
        Ok(())
    }

    #[test]
    fn pin_native_interactions_preserve_noactivate_opacity_scale_pixels_and_cleanup() -> Result<()> {
        let orig_pixels = Pixels { w: 200, h: 100, bgra: (0..200 * 100 * 4).map(|i| ((i * 37 + 11) % 251) as u8).collect() };
        let snapshot = orig_pixels.clone();
        let image = Arc::new(CommittedImage(orig_pixels));
        let rect = Area { x: -960, y: -240, w: 200, h: 100 };
        let window = Window::new(rect, true)?;
        let h = window.0;
        let hw = hwnd(h);

        // Pin must stay non-activating, topmost, tool-window, and layered at full opacity.
        let ex = unsafe { GetWindowLongW(hw, GWL_EXSTYLE) as u32 };
        assert_ne!(ex & WS_EX_NOACTIVATE.0, 0);
        assert_ne!(ex & WS_EX_LAYERED.0, 0);
        assert_ne!(ex & WS_EX_TOPMOST.0, 0);
        assert_ne!(ex & WS_EX_TOOLWINDOW.0, 0);
        assert_eq!(unsafe { SendMessageW(hw, WM_MOUSEACTIVATE, None, None) }, LRESULT(MA_NOACTIVATE as isize));
        assert_eq!(unsafe { SendMessageW(hw, WM_DPICHANGED, None, None) }, LRESULT(0));

        let read_alpha = || -> Result<u8> {
            let mut alpha = 0u8;
            unsafe { GetLayeredWindowAttributes(hw, None, Some(&mut alpha), None)? };
            Ok(alpha)
        };
        let read_rect = || -> Result<Area> {
            let mut r = RECT::default();
            unsafe { GetWindowRect(hw, &mut r)? };
            Ok(Area { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
        };
        assert_eq!(read_alpha()?, 255);
        assert_eq!(read_rect()?, rect);

        let mut capture = Capture::default();
        capture.pins.push(Pin::new(window, image.clone(), rect));

        // Ctrl + wheel adjusts layered opacity without resizing or touching backing pixels.
        let anchor = (-860, -190);
        capture.pin_event(h, Input::Wheel(-240, anchor, true));
        assert_eq!(read_alpha()?, 204);
        assert_eq!(read_rect()?, rect);

        // Plain wheel zooms around cursor in negative screen coordinates without mutating backing pixels.
        capture.pin_event(h, Input::Wheel(120, anchor, false));
        let zoomed = read_rect()?;
        assert_eq!(zoomed, Area { x: -972, y: -246, w: 224, h: 112 });
        assert_eq!((zoomed.x + zoomed.w / 2, zoomed.y + zoomed.h / 2), anchor);
        assert_eq!(capture.pins[0].image.pixels(), &snapshot);

        // Double-click restores exact 1:1 size while keeping the pin open and opacity intact.
        capture.pin_event(h, Input::Double((zoomed.w / 2, zoomed.h / 2)));
        assert_eq!(capture.pins.len(), 1);
        assert_eq!(read_rect()?, rect);
        assert_eq!(read_alpha()?, 204);
        assert_eq!(capture.pins[0].image.pixels(), &snapshot);

        // Right-click (Cancel) closes the pin, destroys the HWND, and leaves exported pixels untouched.
        capture.pin_event(h, Input::Cancel);
        assert!(capture.pins.is_empty());
        assert!(!unsafe { IsWindow(Some(hw)) }.as_bool());
        assert_eq!(Arc::strong_count(&image), 1);
        assert_eq!(image.pixels(), &snapshot);
        Ok(())
    }

    #[test]
    fn ocr_reuses_glass_across_hover_and_rebuilds_it_on_move_and_return() -> Result<()> {
        for (width, k) in [(860, 1.5), (400, 1.75)] {
            let monitor = Monitor { id: 1, name: "ocr".into(), x: 0, y: 0, w: width, h: 560, scale: k, primary: true };
            let layout = Layout::new(vec![monitor]).unwrap();
            let frame = FrozenFrame(Pixels { w: width as u32, h: 560, bgra: [210, 155, 68, 255].repeat(width as usize * 560) });
            let mut ed = Editor::new(Window::new(layout.bounds, false)?, layout, frame, 0, crate::test_gfx()?)?;
            ed.selection = Area { x: 30, y: 95, w: width - 60, h: 300 };
            let original = ed.finish().unwrap();
            ed.draw(ed.canvas.dc);
            let normal = ed.active_bar();
            ed.words = Some(words::Reading::new(1));
            let bar = ed.active_bar();
            let pending = ed.controls(bar)?;
            ed.draw(ed.canvas.dc);
            let cache = || ed.glass.borrow().as_ref().unwrap().pixels.bgra.as_ptr();
            let ptr = cache();
            let sample = |i| smooth_platform::ocr::Word { text: "Word".into(), x: i * 72, y: 70, w: 65, h: 27, line: 0, space_before: i > 0 };
            ed.words.as_mut().unwrap().accept(1, (0..4).map(sample).collect());
            let ready = ed.controls(bar)?;
            assert_ne!(pending, ready);
            ed.hover = Some(Action::All);
            assert_ne!(ready, ed.controls(bar)?);
            ed.draw(ed.canvas.dc);
            assert_eq!(ptr, cache());
            assert_eq!(ed.glass.borrow().as_ref().unwrap().bar, bar);
            if let Some(path) = std::env::var_os("MONOLITH_EXPORT_CAPTURE") {
                let dir = std::path::PathBuf::from(path);
                std::fs::create_dir_all(&dir).unwrap();
                let cached = ed.glass.borrow();
                let glass = cached.as_ref().unwrap();
                let mut pixels = glass.pixels.clone();
                blend_over(&mut pixels, (glass.region.x, glass.region.y), bar, &ready);
                smooth_platform::image::save_png(&dir.join(format!("ocr-{width}.png")), &pixels)?;
            }
            ed.words.as_mut().unwrap().opposite = true;
            ed.draw(ed.canvas.dc);
            assert_ne!(ed.active_bar(), bar);
            assert_eq!(ed.glass.borrow().as_ref().unwrap().bar, ed.active_bar());
            ed.words = None;
            ed.hover = None;
            ed.draw(ed.canvas.dc);
            assert_eq!(ed.glass.borrow().as_ref().unwrap().bar, normal);
            assert_eq!(ed.finish().unwrap().pixels(), original.pixels());
        }
        Ok(())
    }

    #[test]
    fn narrow_toolbar_renders_color_swatch_and_hints_cleanly() -> Result<()> {
        let monitor = Monitor { id: 1, name: "narrow".into(), x: 0, y: 0, w: 400, h: 300, scale: 1.5, primary: true };
        let layout = Layout::new(vec![monitor]).unwrap();
        let frame = FrozenFrame(Pixels { w: 400, h: 300, bgra: [140, 150, 160, 255].repeat(400 * 300) });
        let window = Window::new(layout.bounds, false)?;
        let mut ed = Editor::new(window, layout, frame, 0, crate::test_gfx()?)?;
        ed.selection = Area { x: 20, y: 20, w: 340, h: 200 };

        let bar = ed.toolbar();
        assert_eq!(bar.w, 400);
        let first = ed.controls(bar)?;

        // Switching color updates the rendered toolbar color dot and badge hint text.
        assert_eq!(ed.input(Input::Key(VK_C.0, false)), Action::None);
        assert_eq!(ed.ink_color, 1);
        let second = ed.controls(bar)?;
        assert_ne!(first, second);

        ed.hover = Some(Action::Color);
        assert!(ed.badge_text("340 × 200").contains(ink::swatch(1).name));
        ed.hover = Some(Action::Pick(Tool::Highlight));
        assert!(ed.badge_text("340 × 200").contains("荧光笔"));
        ed.hover = Some(Action::Pick(Tool::Number));
        assert!(ed.badge_text("340 × 200").contains("#1"));
        ed.hover = None;

        // Live typing preview renders cleanly with non-default color.
        ed.tool = Tool::Text;
        ed.typing = Some(TextDraft::new((24, 24), 20.0, ed.scale(), ed.ink_color));
        ed.typing.as_mut().unwrap().active().insert("Color");
        ed.draw(ed.canvas.dc);
        Ok(())
    }
}
