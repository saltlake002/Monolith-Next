//! Win32 resources stay on the owning UI thread. The procedure only queues input.
use super::*;
use smooth_platform::util::{hwnd, id};
use windows::{
    core::{w, Error, Result, PCWSTR},
    Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, UI::WindowsAndMessaging::*},
};

const CLASS: PCWSTR = w!("MonolithSnip");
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
unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        let p = (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32);
        let event = match m {
            WM_PAINT => {
                let _ = ValidateRect(Some(h), None);
                Input::Paint
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_LBUTTONDOWN => Input::Down(p),
            WM_LBUTTONDBLCLK => Input::Double(p),
            WM_LBUTTONUP => Input::Up(p),
            WM_MOUSEMOVE => Input::Move(p),
            WM_MOUSEWHEEL => Input::Wheel((w.0 >> 16) as i16),
            WM_KEYDOWN => Input::Key(w.0 as u16),
            WM_CAPTURECHANGED => Input::Lost,
            WM_KILLFOCUS | WM_CANCELMODE => Input::Interrupted,
            WM_CLOSE | WM_RBUTTONDOWN => Input::Cancel,
            WM_DISPLAYCHANGE => {
                win::push(win::Ev::Display);
                return LRESULT(0);
            }
            WM_DPICHANGED if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 == 0 => Input::Cancel,
            WM_SETCURSOR if GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 => {
                if let Ok(c) = LoadCursorW(None, IDC_SIZEALL) {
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
                ex |= WS_EX_NOACTIVATE;
            }
            let h = CreateWindowExW(ex, CLASS, w!(""), WS_POPUP, a.x, a.y, a.w, a.h, None, None, Some(GetModuleHandleW(None)?.into()), None)?;
            Ok(Self(id(h)))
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
    unsafe {
        let (sw, sh) = (p.w as i32, p.h as i32);
        StretchDIBits(dc, 0, 0, w, h, 0, 0, sw, sh, Some(p.bgra.as_ptr().cast()), &header(sw, sh), DIB_RGB_COLORS, SRCCOPY);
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
impl Editor {
    pub(super) fn paint(&self) {
        let Ok(dc) = Dc::get(Some(hwnd(self.window.0))) else { return };
        let (w, h) = (self.monitor.w, self.monitor.h);
        let buf = &self.canvas;
        self.draw(buf.dc);
        unsafe {
            let _ = BitBlt(dc.1, 0, 0, w, h, Some(buf.dc), 0, 0, SRCCOPY);
        }
    }
    fn draw(&self, dc: HDC) {
        let (w, h) = (self.monitor.w, self.monitor.h);
        let a = self.selection;
        paint_image(dc, &self.shade, w, h);
        unsafe {
            let brush = HBRUSH(GetStockObject(DC_BRUSH).0);
            if a.valid() {
                let saved = SaveDC(dc);
                IntersectClipRect(dc, a.x, a.y, a.x + a.w, a.y + a.h);
                paint_image(dc, &self.frame.0, w, h);
                let _ = RestoreDC(dc, saved);
                SetDCBrushColor(dc, COLORREF(0xffe268));
                FrameRect(dc, &rect(a), brush);
            }
            let bar = self.toolbar();
            SetDCBrushColor(dc, COLORREF(0x251d18));
            let old = SelectObject(dc, brush.into());
            let pen = SelectObject(dc, GetStockObject(NULL_PEN));
            let _ = RoundRect(dc, bar.x, bar.y, bar.x + bar.w, bar.y + bar.h, bar.h, bar.h);
            SelectObject(dc, old);
            SelectObject(dc, pen);
            SetBkMode(dc, TRANSPARENT);
            let font = CreateFontW(-(14. * self.monitor.scale) as i32, 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Microsoft YaHei UI"));
            let old = SelectObject(dc, font.into());
            if a.valid() {
                let label = format!("{} × {} px", a.w, a.h);
                text(dc, Area { w: bar.w * 2 / 5, ..bar }, self.error.unwrap_or(&label), 0xf2dfca);
                for (i, label) in [(2, "取消"), (3, "贴图 F3"), (4, "复制 ↵")] {
                    text(dc, bar.cell(i), label, if i == 4 { 0xffe268 } else { 0xffffff });
                }
            } else {
                text(dc, bar, "拖动框选     Ctrl + A 全屏     Esc 取消", 0xffffff);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
        }
    }
}
impl Pin {
    pub(super) fn paint(&self) {
        if let Ok(dc) = Dc::get(Some(hwnd(self.window.0))) {
            paint_image(dc.1, &self.image.0, self.rect.w, self.rect.h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_native_editor_masks_only_the_display_and_interruption_keeps_a_pin() -> Result<()> {
        // No focus changes, screen reads, clipboard writes, visible windows or files.
        let monitor = Monitor { id: 1, name: String::new(), x: -640, y: -80, w: 640, h: 360, scale: 1.15, primary: false };
        let rect = Area { x: monitor.x, y: monitor.y, w: monitor.w, h: monitor.h };
        let window = Window::new(rect, false)?;
        let canvas = window.canvas(rect.w, rect.h)?;
        let pixels = |v| Pixels { w: 640, h: 360, bgra: [v, v, v, 255].repeat(640 * 360) };
        let mut ed = Editor { window, canvas, monitor, frame: FrozenFrame(pixels(240)), shade: pixels(90), before: 0, selection: Area::default(), drag: Some(Drag::Select((310, 190))), error: None };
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

        let window = Window::new(rect, true)?;
        let h = window.0;
        let mut capture = Capture::default();
        capture.pins.push(Pin { window, image: p.clone(), rect, grab: Some((8, 12)) });
        capture.pin_event(h, Input::Interrupted);
        assert_eq!(capture.pins.len(), 1);
        assert!(capture.pins[0].grab.is_none());
        capture.pin_event(h, Input::Cancel);
        assert_eq!(Arc::strong_count(&p), 1);
        assert!(!unsafe { IsWindow(Some(hwnd(h))) }.as_bool());
        Ok(())
    }
}
