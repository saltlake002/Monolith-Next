//! Dragging something from the stash into another program. Windows runs such a drag in a loop of its
//! own until the button is let go. That happens on another thread, so that ours goes on living and
//! can move the picture: Windows itself draws one only over programs that ask for it.
use crate::capture::CommittedImage;
use crate::jobs::{Link, Msg};
use smooth_core::{date, i18n::tr};
use smooth_platform::clipboard;
use smooth_platform::image::Pixels;
use smooth_platform::util::{cursor, local_now, thread};
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

/// What is being dragged.
pub enum Load {
    Files(Vec<String>),
    Text(String),
    Image(Arc<CommittedImage>),
}

/// One of ours is under way, so our own windows do not want it.
pub static OURS: AtomicBool = AtomicBool::new(false);

const PNG: PCWSTR = w!("PNG");

struct OleGuard(bool);
impl OleGuard {
    fn init() -> Result<Self> {
        unsafe { OleInitialize(None) }.map(|()| Self(true))
    }
}
impl Drop for OleGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { OleUninitialize() };
        }
    }
}

#[implement(IDropSource)]
struct Source;
impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, esc: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        // With the buttons swapped, these are swapped too.
        if esc.as_bool() || keys.contains(MK_RBUTTON) || keys.contains(MK_MBUTTON) {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Begin, while the button is down. The answer is `Msg::Taken`; `false` if there will be none.
pub fn start(link: &Link, load: Load) -> bool {
    let link = link.clone();
    let ui = unsafe { GetCurrentThreadId() };
    OURS.store(true, Relaxed);
    let eyes = link.clone();
    let run = move || unsafe {
        let _ole = OleGuard::init();
        let done = if _ole.is_ok() {
            let me = GetCurrentThreadId();
            // The button went down in one of our windows. Sharing the state of the input with that
            // thread lets this one take over the pointer.
            let shared = AttachThreadInput(me, ui, true).as_bool();
            let done = drag(&load);
            if shared {
                let _ = AttachThreadInput(me, ui, false);
            }
            done.unwrap_or(false)
        } else {
            false
        };
        OURS.store(false, Relaxed);
        link.send(Msg::Taken(done));
    };
    let ok = std::thread::Builder::new().name("drag".into()).spawn(run).is_ok();
    if ok {
        thread("pointer", move || watch(&eyes));
    } else {
        OURS.store(false, Relaxed);
    }
    ok
}

/// Tell about the pointer once in every picture on the screen, for as long as something is dragged.
/// The loop of Windows speaks up only over programs that take such things.
fn watch(link: &Link) {
    let mut was = None;
    while OURS.load(Relaxed) {
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        let at = Some(cursor());
        if at != was {
            was = at;
            link.send(Msg::Dragged);
        }
    }
}

unsafe fn data_object(load: &Load) -> Result<IDataObject> {
    unsafe {
        match load {
            Load::Files(f) => files(f),
            Load::Text(t) => text(t),
            Load::Image(img) => image(img),
        }
    }
}

unsafe fn drag(load: &Load) -> Result<bool> {
    unsafe {
        let data = data_object(load)?;
        let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };
        if GetAsyncKeyState(button.0 as i32) >= 0 {
            return Ok(false);
        }
        let source: IDropSource = Source.into();
        let mut effect = DROPEFFECT_NONE;
        // Only ever a copy: the picture belongs to the stash, and what was copied stays where it is.
        let r = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        Ok(r == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE)
    }
}

/// The same object Explorer would drag, so that every program knows what to do with it.
unsafe fn files(f: &[String]) -> Result<IDataObject> {
    unsafe {
        // The shell takes no path with slashes the other way round.
        let id = |p: &String| ILCreateFromPathW(&HSTRING::from(p.replace('/', "\\"))) as *const Common::ITEMIDLIST;
        let ids: Vec<_> = f.iter().map(id).filter(|p| !p.is_null()).collect();
        if ids.is_empty() {
            return Err(E_FAIL.into());
        }
        let all = SHCreateShellItemArrayFromIDLists(&ids);
        ids.iter().for_each(|p| ILFree(Some(*p)));
        all?.BindToHandler(None, &BHID_DataObject)
    }
}

unsafe fn hglobal(bytes: &[u8]) -> Result<HGLOBAL> {
    if bytes.is_empty() {
        return Err(E_INVALIDARG.into());
    }
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(g));
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(g);
        Ok(g)
    }
}

unsafe fn hglobal_medium(bytes: &[u8]) -> Result<STGMEDIUM> {
    let g = unsafe { hglobal(bytes)? };
    Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: g }, pUnkForRelease: ManuallyDrop::new(None) })
}

unsafe fn set_hglobal(data: &IDataObject, format: FORMATETC, bytes: &[u8]) -> Result<()> {
    unsafe {
        let g = hglobal(bytes)?;
        let medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: g }, pUnkForRelease: ManuallyDrop::new(None) };
        // Ownership transfers only when SetData succeeds with fRelease = true.
        if let Err(e) = data.SetData(&format, &medium, true) {
            let _ = GlobalFree(Some(g));
            return Err(e);
        }
        Ok(())
    }
}

fn format_etc(cf: u16, lindex: i32, tymed: u32) -> FORMATETC {
    FORMATETC { cfFormat: cf, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex, tymed }
}

fn hglobal_format(cf: u16) -> FORMATETC {
    format_etc(cf, -1, TYMED_HGLOBAL.0 as u32)
}

fn register_format(name: PCWSTR) -> Option<u16> {
    let id = unsafe { RegisterClipboardFormatW(name) };
    u16::try_from(id).ok().filter(|&v| v != 0)
}

unsafe fn text(t: &str) -> Result<IDataObject> {
    unsafe {
        let data: IDataObject = SHCreateDataObject(None, None, None)?;
        let b: Vec<u16> = t.encode_utf16().chain([0]).collect();
        let len = b.len().checked_mul(2).ok_or(Error::from(E_OUTOFMEMORY))?;
        let bytes = std::slice::from_raw_parts(b.as_ptr() as *const u8, len);
        set_hglobal(&data, hglobal_format(CF_UNICODETEXT.0), bytes)?;
        Ok(data)
    }
}

fn valid_pixels(p: &Pixels) -> Result<usize> {
    let stride = (p.w as usize).checked_mul(4).filter(|&s| s > 0 && u32::try_from(s).is_ok()).ok_or(Error::from(E_INVALIDARG))?;
    let bytes = stride.checked_mul(p.h as usize).filter(|&b| b > 0 && u32::try_from(b).is_ok()).ok_or(Error::from(E_INVALIDARG))?;
    if i32::try_from(p.w).is_err() || i32::try_from(p.h).is_err() || p.bgra.len() != bytes {
        return Err(Error::from(E_INVALIDARG));
    }
    Ok(stride)
}

/// Encode premultiplied BGRA pixels to PNG purely in memory via WIC.
unsafe fn encode_png(p: &Pixels) -> Result<Vec<u8>> {
    let stride = valid_pixels(p)?;
    let bytes = stride * p.h as usize;
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bmp = f.CreateBitmapFromMemory(p.w, p.h, &GUID_WICPixelFormat32bppPBGRA, stride as u32, &p.bgra[..bytes])?;
        let c = f.CreateFormatConverter()?;
        c.Initialize(&bmp, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let stream = CreateStreamOnHGlobal(HGLOBAL(std::ptr::null_mut()), true)?;
        let e = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        e.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut fr = None;
        e.CreateNewFrame(&mut fr, std::ptr::null_mut())?;
        let fr = fr.ok_or(Error::from(E_FAIL))?;
        fr.Initialize(None)?;
        fr.SetSize(p.w, p.h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        fr.SetPixelFormat(&mut fmt)?;
        fr.WriteSource(&c, std::ptr::null())?;
        fr.Commit()?;
        e.Commit()?;
        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME)?;
        let len = usize::try_from(stat.cbSize).map_err(|_| Error::from(E_FAIL))?;
        if len == 0 {
            return Err(E_FAIL.into());
        }
        let g = GetHGlobalFromStream(&stream)?;
        let ptr = GlobalLock(g) as *const u8;
        if ptr.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        let actual = GlobalSize(g);
        let out = if actual >= len { Ok(std::slice::from_raw_parts(ptr, len).to_vec()) } else { Err(Error::from(E_FAIL)) };
        let _ = GlobalUnlock(g);
        out
    }
}

fn virtual_name() -> String {
    format!("{} {}.png", tr("Screenshot"), date::stamp(local_now()))
}

fn file_group_descriptor(name: &str, size: u64, now: FILETIME) -> Vec<u8> {
    let mut c_file_name = [0u16; 260];
    for (dst, src) in c_file_name.iter_mut().take(259).zip(name.encode_utf16()) {
        *dst = src;
    }
    let desc = FILEDESCRIPTORW {
        dwFlags: (FD_ATTRIBUTES.0 | FD_FILESIZE.0 | FD_CREATETIME.0 | FD_WRITESTIME.0 | FD_UNICODE.0) as u32,
        dwFileAttributes: FILE_ATTRIBUTE_NORMAL.0,
        ftCreationTime: now,
        ftLastWriteTime: now,
        nFileSizeHigh: (size >> 32) as u32,
        nFileSizeLow: size as u32,
        cFileName: c_file_name,
        ..Default::default()
    };
    let group = FILEGROUPDESCRIPTORW { cItems: 1, fgd: [desc] };
    unsafe { std::slice::from_raw_parts(&group as *const FILEGROUPDESCRIPTORW as *const u8, size_of::<FILEGROUPDESCRIPTORW>()).to_vec() }
}

#[derive(Clone, Copy)]
enum ImageSlot {
    Dib,
    Png,
    Descriptor,
    Contents,
}

#[implement(IDataObject)]
struct ImageData {
    dib: Vec<u8>,
    png: Option<Vec<u8>>,
    descriptor: Option<Vec<u8>>,
    cf_png: Option<u16>,
    cf_descriptor: Option<u16>,
    cf_contents: Option<u16>,
}

impl ImageData {
    fn new(dib: Vec<u8>, png: Option<Vec<u8>>) -> Self {
        let png = png.filter(|b| !b.is_empty() && u32::try_from(b.len()).is_ok());
        let cf_png = png.as_ref().and_then(|_| register_format(PNG));
        let (cf_descriptor, cf_contents, descriptor) = match png.as_ref() {
            Some(bytes) => match (register_format(CFSTR_FILEDESCRIPTORW), register_format(CFSTR_FILECONTENTS)) {
                (Some(desc_cf), Some(cont_cf)) => {
                    let now = unsafe { GetSystemTimeAsFileTime() };
                    (Some(desc_cf), Some(cont_cf), Some(file_group_descriptor(&virtual_name(), bytes.len() as u64, now)))
                }
                _ => (None, None, None),
            },
            None => (None, None, None),
        };
        Self { dib, png, descriptor, cf_png, cf_descriptor, cf_contents }
    }

    fn formats(&self) -> Vec<FORMATETC> {
        let mut out = Vec::with_capacity(4);
        if let (Some(desc), Some(contents)) = (self.cf_descriptor, self.cf_contents) {
            out.push(hglobal_format(desc));
            out.push(format_etc(contents, -1, TYMED_ISTREAM.0 as u32 | TYMED_HGLOBAL.0 as u32));
        }
        if let Some(png) = self.cf_png {
            out.push(hglobal_format(png));
        }
        out.push(hglobal_format(CF_DIB.0));
        out
    }

    fn resolve(&self, req: &FORMATETC) -> std::result::Result<ImageSlot, HRESULT> {
        if req.dwAspect != DVASPECT_CONTENT.0 {
            return Err(DV_E_DVASPECT);
        }
        let hglobal = TYMED_HGLOBAL.0 as u32;
        let stream = TYMED_ISTREAM.0 as u32;
        if req.cfFormat == CF_DIB.0 {
            if req.lindex != -1 {
                return Err(DV_E_LINDEX);
            }
            if req.tymed & hglobal == 0 {
                return Err(DV_E_TYMED);
            }
            return Ok(ImageSlot::Dib);
        }
        if self.cf_png == Some(req.cfFormat) && self.png.is_some() {
            if req.lindex != -1 {
                return Err(DV_E_LINDEX);
            }
            if req.tymed & hglobal == 0 {
                return Err(DV_E_TYMED);
            }
            return Ok(ImageSlot::Png);
        }
        if self.cf_descriptor == Some(req.cfFormat) && self.descriptor.is_some() {
            if req.lindex != -1 {
                return Err(DV_E_LINDEX);
            }
            if req.tymed & hglobal == 0 {
                return Err(DV_E_TYMED);
            }
            return Ok(ImageSlot::Descriptor);
        }
        if self.cf_contents == Some(req.cfFormat) && self.descriptor.is_some() && self.png.is_some() {
            if req.lindex != 0 && req.lindex != -1 {
                return Err(DV_E_LINDEX);
            }
            if req.tymed & (stream | hglobal) == 0 {
                return Err(DV_E_TYMED);
            }
            return Ok(ImageSlot::Contents);
        }
        Err(DV_E_FORMATETC)
    }
}

impl IDataObject_Impl for ImageData_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> Result<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(E_POINTER.into());
        }
        let req = unsafe { *pformatetcin };
        let slot = self.resolve(&req).map_err(Error::from)?;
        unsafe {
            match slot {
                ImageSlot::Dib => hglobal_medium(&self.dib),
                ImageSlot::Png => hglobal_medium(self.png.as_deref().ok_or(Error::from(DV_E_FORMATETC))?),
                ImageSlot::Descriptor => hglobal_medium(self.descriptor.as_deref().ok_or(Error::from(DV_E_FORMATETC))?),
                ImageSlot::Contents => {
                    let png = self.png.as_deref().ok_or(Error::from(DV_E_FORMATETC))?;
                    if req.tymed & TYMED_ISTREAM.0 as u32 != 0 {
                        let stream = SHCreateMemStream(Some(png)).ok_or(Error::from(E_OUTOFMEMORY))?;
                        Ok(STGMEDIUM { tymed: TYMED_ISTREAM.0 as u32, u: STGMEDIUM_0 { pstm: ManuallyDrop::new(Some(stream)) }, pUnkForRelease: ManuallyDrop::new(None) })
                    } else {
                        hglobal_medium(png)
                    }
                }
            }
        }
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return E_POINTER;
        }
        let req = unsafe { *pformatetc };
        match self.resolve(&req) {
            Ok(_) => S_OK,
            Err(hr) => hr,
        }
    }

    fn GetCanonicalFormatEtc(&self, pformatectin: *const FORMATETC, pformatetcout: *mut FORMATETC) -> HRESULT {
        if pformatetcout.is_null() {
            return E_POINTER;
        }
        unsafe {
            *pformatetcout = if pformatectin.is_null() { FORMATETC::default() } else { FORMATETC { ptd: std::ptr::null_mut(), ..*pformatectin } };
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        let formats = self.formats();
        unsafe { SHCreateStdEnumFmtEtc(&formats) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Pure in-memory OLE data object for an unarchived screenshot: always CF_DIB, plus PNG and a
/// virtual PNG file (`FileGroupDescriptorW` + `FileContents`) when WIC encoding succeeds.
unsafe fn image(img: &CommittedImage) -> Result<IDataObject> {
    let p = img.pixels();
    valid_pixels(p)?;
    let dib = clipboard::as_dib(p);
    let png = unsafe { encode_png(p).ok() };
    Ok(ImageData::new(dib, png).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;

    fn with_ole(f: impl FnOnce() + Send + 'static) {
        std::thread::spawn(move || {
            let _ole = OleGuard::init().expect("OleInitialize failed");
            f();
        })
        .join()
        .unwrap();
    }

    unsafe fn read_hglobal(data: &IDataObject, fmt: &FORMATETC) -> Vec<u8> {
        unsafe {
            let mut m = data.GetData(fmt).expect("GetData(HGLOBAL) failed");
            assert_eq!(m.tymed, TYMED_HGLOBAL.0 as u32);
            let g = m.u.hGlobal;
            let ptr = GlobalLock(g) as *const u8;
            assert!(!ptr.is_null());
            let bytes = std::slice::from_raw_parts(ptr, GlobalSize(g)).to_vec();
            let _ = GlobalUnlock(g);
            ReleaseStgMedium(&mut m);
            bytes
        }
    }

    unsafe fn read_stream(data: &IDataObject, fmt: &FORMATETC) -> Vec<u8> {
        unsafe {
            let mut m = data.GetData(fmt).expect("GetData(IStream) failed");
            assert_eq!(m.tymed, TYMED_ISTREAM.0 as u32);
            let stream = (*m.u.pstm).as_ref().expect("missing IStream");
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME).expect("IStream::Stat failed");
            let mut out = Vec::with_capacity(stat.cbSize as usize);
            let mut buf = [0u8; 4096];
            loop {
                let mut got = 0u32;
                let hr = stream.Read(buf.as_mut_ptr() as _, buf.len() as u32, Some(&mut got));
                assert!(hr.is_ok(), "IStream::Read failed: {hr:?}");
                if got == 0 {
                    break;
                }
                out.extend_from_slice(&buf[..got as usize]);
            }
            assert_eq!(out.len() as u64, stat.cbSize);
            ReleaseStgMedium(&mut m);
            out
        }
    }

    unsafe fn enum_formats(data: &IDataObject) -> Vec<FORMATETC> {
        unsafe {
            let en = data.EnumFormatEtc(DATADIR_GET.0 as u32).expect("EnumFormatEtc failed");
            let mut out = Vec::new();
            let mut item = [FORMATETC::default(); 1];
            loop {
                let mut fetched = 0u32;
                let hr = en.Next(&mut item, Some(&mut fetched));
                if hr.is_err() || fetched == 0 {
                    break;
                }
                out.push(item[0]);
            }
            out
        }
    }

    #[test]
    fn image_data_object_exposes_dib_png_and_virtual_png_file() {
        with_ole(|| unsafe {
            let seq_before = clipboard::sequence();
            // Clear, half red (premultiplied), solid blue, above an opaque second row.
            let top = [[0, 0, 0, 0], [0, 0, 128, 128], [255, 0, 0, 255]];
            let bottom = [[12, 34, 56, 255], [90, 180, 240, 255], [0, 0, 0, 255]];
            let pixels = Pixels { w: 3, h: 2, bgra: top.into_iter().chain(bottom).flatten().collect() };
            let want_dib = clipboard::as_dib(&pixels);
            let img = crate::capture::synthetic(pixels.clone());
            let data = data_object(&Load::Image(img)).expect("Load::Image data object failed");

            let cf_png = register_format(PNG).expect("PNG format registration failed");
            let cf_desc = register_format(CFSTR_FILEDESCRIPTORW).expect("FileGroupDescriptorW registration failed");
            let cf_contents = register_format(CFSTR_FILECONTENTS).expect("FileContents registration failed");

            let listed = enum_formats(&data);
            assert!(listed.iter().any(|f| f.cfFormat == CF_DIB.0 && f.tymed == TYMED_HGLOBAL.0 as u32));
            assert!(listed.iter().any(|f| f.cfFormat == cf_png && f.tymed == TYMED_HGLOBAL.0 as u32));
            assert!(listed.iter().any(|f| f.cfFormat == cf_desc && f.tymed == TYMED_HGLOBAL.0 as u32));
            assert!(listed.iter().any(|f| f.cfFormat == cf_contents && f.tymed == (TYMED_ISTREAM.0 as u32 | TYMED_HGLOBAL.0 as u32)));

            // CF_DIB
            let dib_fmt = hglobal_format(CF_DIB.0);
            assert_eq!(data.QueryGetData(&dib_fmt), S_OK);
            let dib_raw = read_hglobal(&data, &dib_fmt);
            assert!(dib_raw.len() >= want_dib.len());
            assert_eq!(&dib_raw[..want_dib.len()], want_dib.as_slice());
            let hdr = std::ptr::read_unaligned(dib_raw.as_ptr() as *const BITMAPINFOHEADER);
            assert_eq!((hdr.biSize, hdr.biWidth, hdr.biHeight, hdr.biBitCount), (40, 3, 2, 32));

            // Virtual file descriptor + FileContents (IStream twice for fresh seek, and HGLOBAL)
            let desc_fmt = hglobal_format(cf_desc);
            assert_eq!(data.QueryGetData(&desc_fmt), S_OK);
            let desc_raw = read_hglobal(&data, &desc_fmt);
            assert!(desc_raw.len() >= size_of::<FILEGROUPDESCRIPTORW>());
            let group = std::ptr::read_unaligned(desc_raw.as_ptr() as *const FILEGROUPDESCRIPTORW);
            let count = group.cItems;
            let entry = group.fgd[0];
            let flags = entry.dwFlags;
            let attrs = entry.dwFileAttributes;
            let file_size = ((entry.nFileSizeHigh as u64) << 32) | entry.nFileSizeLow as u64;
            let raw_name = entry.cFileName;
            let nul = raw_name.iter().position(|&c| c == 0).unwrap_or(raw_name.len());
            let file_name = String::from_utf16(&raw_name[..nul]).unwrap();
            assert_eq!(count, 1);
            assert_eq!(attrs, FILE_ATTRIBUTE_NORMAL.0);
            assert_ne!(flags & FD_FILESIZE.0 as u32, 0);
            assert_ne!(flags & FD_ATTRIBUTES.0 as u32, 0);
            assert!(file_name.ends_with(".png"), "unexpected virtual file name: {file_name}");

            let stream_fmt = format_etc(cf_contents, 0, TYMED_ISTREAM.0 as u32);
            let probe_fmt = format_etc(cf_contents, -1, TYMED_ISTREAM.0 as u32 | TYMED_HGLOBAL.0 as u32);
            let hglobal_contents_fmt = format_etc(cf_contents, 0, TYMED_HGLOBAL.0 as u32);
            assert_eq!(data.QueryGetData(&stream_fmt), S_OK);
            assert_eq!(data.QueryGetData(&probe_fmt), S_OK);
            assert_eq!(data.QueryGetData(&hglobal_contents_fmt), S_OK);

            let png_stream_1 = read_stream(&data, &stream_fmt);
            let png_stream_2 = read_stream(&data, &stream_fmt);
            assert_eq!(png_stream_1, png_stream_2);
            assert!(png_stream_1.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert_eq!(png_stream_1.len() as u64, file_size);

            let png_hglobal = read_hglobal(&data, &hglobal_contents_fmt);
            assert!(png_hglobal.len() >= png_stream_1.len());
            assert_eq!(&png_hglobal[..png_stream_1.len()], png_stream_1.as_slice());

            // PNG clipboard format matches the virtual PNG bytes and round-trips losslessly.
            let png_fmt = hglobal_format(cf_png);
            let png_direct = read_hglobal(&data, &png_fmt);
            assert!(png_direct.len() >= png_stream_1.len());
            assert_eq!(&png_direct[..png_stream_1.len()], png_stream_1.as_slice());
            let decoded = smooth_platform::image::decode(&png_stream_1, 0).expect("PNG decode failed");
            assert_eq!(decoded, pixels);

            // Reject invalid lindex / aspect / tymed / unknown formats cleanly.
            assert_eq!(data.QueryGetData(&format_etc(cf_contents, 1, TYMED_ISTREAM.0 as u32)), DV_E_LINDEX);
            assert_eq!(data.QueryGetData(&FORMATETC { dwAspect: DVASPECT_THUMBNAIL.0, ..dib_fmt }), DV_E_DVASPECT);
            assert_eq!(data.QueryGetData(&format_etc(CF_DIB.0, -1, TYMED_GDI.0 as u32)), DV_E_TYMED);
            assert_eq!(data.QueryGetData(&hglobal_format(CF_UNICODETEXT.0)), DV_E_FORMATETC);

            assert_eq!(clipboard::sequence(), seq_before);
        });
    }

    #[test]
    fn image_data_falls_back_to_dib_only_when_png_unavailable() {
        with_ole(|| unsafe {
            let p = Pixels { w: 2, h: 2, bgra: vec![20, 40, 60, 255, 80, 100, 120, 255, 140, 160, 180, 255, 200, 220, 240, 255] };
            let want_dib = clipboard::as_dib(&p);
            let data: IDataObject = ImageData::new(want_dib.clone(), None).into();

            let listed = enum_formats(&data);
            assert_eq!(listed.len(), 1);
            assert_eq!(listed[0].cfFormat, CF_DIB.0);

            let dib_fmt = hglobal_format(CF_DIB.0);
            assert_eq!(data.QueryGetData(&dib_fmt), S_OK);
            let got = read_hglobal(&data, &dib_fmt);
            assert!(got.len() >= want_dib.len());
            assert_eq!(&got[..want_dib.len()], want_dib.as_slice());

            if let Some(cf_png) = register_format(PNG) {
                assert_eq!(data.QueryGetData(&hglobal_format(cf_png)), DV_E_FORMATETC);
            }
            if let Some(cf_desc) = register_format(CFSTR_FILEDESCRIPTORW) {
                assert_eq!(data.QueryGetData(&hglobal_format(cf_desc)), DV_E_FORMATETC);
            }
            if let Some(cf_contents) = register_format(CFSTR_FILECONTENTS) {
                assert_eq!(data.QueryGetData(&format_etc(cf_contents, 0, TYMED_ISTREAM.0 as u32)), DV_E_FORMATETC);
            }
        });
    }

    #[test]
    fn invalid_image_and_com_edge_cases_fail_cleanly() {
        with_ole(|| unsafe {
            let empty = crate::capture::synthetic(Pixels { w: 0, h: 0, bgra: vec![] });
            assert_eq!(data_object(&Load::Image(empty)).unwrap_err().code(), E_INVALIDARG);

            let truncated = crate::capture::synthetic(Pixels { w: 4, h: 4, bgra: vec![0; 12] });
            assert_eq!(data_object(&Load::Image(truncated)).unwrap_err().code(), E_INVALIDARG);

            let p = Pixels { w: 1, h: 1, bgra: vec![10, 20, 30, 255] };
            let data: IDataObject = ImageData::new(clipboard::as_dib(&p), None).into();
            assert_eq!(data.QueryGetData(std::ptr::null()), E_POINTER);
            assert_eq!(data.GetData(std::ptr::null()).err().unwrap().code(), E_POINTER);
            assert_eq!(data.GetCanonicalFormatEtc(std::ptr::null(), std::ptr::null_mut()), E_POINTER);
            assert_eq!(data.EnumFormatEtc(DATADIR_SET.0 as u32).unwrap_err().code(), E_NOTIMPL);
            assert_eq!(data.EnumDAdvise().unwrap_err().code(), OLE_E_ADVISENOTSUPPORTED);
        });
    }

    #[test]
    fn text_and_files_loads_are_preserved() {
        with_ole(|| unsafe {
            let data = data_object(&Load::Text("hello 截图".into())).expect("Load::Text failed");
            let fmt = hglobal_format(CF_UNICODETEXT.0);
            assert_eq!(data.QueryGetData(&fmt), S_OK);
            let mut m = data.GetData(&fmt).expect("GetData(CF_UNICODETEXT) failed");
            assert_eq!(m.tymed, TYMED_HGLOBAL.0 as u32);
            assert_eq!(clipboard::text_in(m.u.hGlobal).as_deref(), Some("hello 截图"));
            ReleaseStgMedium(&mut m);

            assert!(data_object(&Load::Files(vec![])).is_err());
        });
    }
}
