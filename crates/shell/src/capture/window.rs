//! Win32 resources stay on the owning UI thread. The procedure only queues input.
use super::*;
use smooth_platform::util::{hwnd, id};
use windows::{
    core::{w, Error, Result, PCWSTR},
    Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, System::SystemServices::MK_CONTROL, UI::WindowsAndMessaging::*},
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
unsafe fn is_pin(h: HWND) -> bool {
    unsafe { GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE.0 != 0 }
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
            WM_LBUTTONUP => Input::Up(p),
            WM_MOUSEMOVE => Input::Move(p),
            WM_MOUSEWHEEL => {
                let delta = (w.0 >> 16) as i16;
                let ctrl = (w.0 as u32 & MK_CONTROL.0) != 0 || win::held(VK_CONTROL);
                Input::Wheel(delta, p, ctrl)
            }
            WM_KEYDOWN if !win::held(VK_MENU) && !win::held(VK_SHIFT) && (l.0 & (1 << 30) == 0 || matches!(VIRTUAL_KEY(w.0 as u16), VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN)) => {
                Input::Key(w.0 as u16, win::held(VK_CONTROL))
            }
            WM_KEYDOWN => return LRESULT(0),
            WM_CAPTURECHANGED => Input::Lost,
            WM_KILLFOCUS | WM_CANCELMODE => Input::Interrupted,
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
                ex |= WS_EX_NOACTIVATE | WS_EX_LAYERED;
            }
            let h = CreateWindowExW(ex, CLASS, w!(""), WS_POPUP, a.x, a.y, a.w, a.h, None, None, Some(GetModuleHandleW(None)?.into()), None)?;
            let window = Self(id(h));
            if pin {
                SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA)?;
            }
            Ok(window)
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
    region: Area,
    pixels: Pixels,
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

impl Editor {
    fn glass_background(&self, bar: Area) -> Glass {
        let scale = self.scale();
        let pad = (32. * scale).ceil() as i32;
        let bounds = self.layout.bounds;
        let x = (bar.x - pad).max(0);
        let y = (bar.y - pad).max(0);
        let region = Area { x, y, w: (bar.x + bar.w + pad).min(bounds.w) - x, h: (bar.y + bar.h + pad).min(bounds.h) - y };
        let mut bgra = Vec::with_capacity((region.w * region.h * 4) as usize);
        let a = self.selection;
        for row in y..y + region.h {
            for col in x..x + region.w {
                let (src, x, y) = if a.contains((col, row)) {
                    if let Some(p) = &self.flat {
                        (p, col - a.x, row - a.y)
                    } else {
                        (&self.frame.0, col, row)
                    }
                } else {
                    (&self.shade, col, row)
                };
                let i = ((y * src.w as i32 + x) * 4) as usize;
                bgra.extend_from_slice(&src.bgra[i..i + 4]);
            }
        }
        // A thin neutral glaze keeps white lettering legible on white documents.
        let shape = smooth_compose::Shape { rect: smooth_core::rect((bar.x - x) as f32, (bar.y - y) as f32, bar.w as f32, bar.h as f32), radius: bar.h as f32 / 2. };
        let mut ink = Vec::with_capacity((bar.w * bar.h * 4) as usize);
        for row in 0..bar.h {
            let alpha = (48 + 68 * row / bar.h) as u8;
            for _ in 0..bar.w {
                ink.extend_from_slice(&[12, 8, 5, alpha]);
            }
        }
        smooth_compose::optics::composite_preview(&mut bgra, region.w, region.h, shape, &[], scale, true, 0.5, &ink);
        Glass { region, pixels: Pixels { w: region.w as u32, h: region.h as u32, bgra } }
    }
    fn controls(&self, bar: Area) -> Result<Vec<u8>> {
        use crate::ui::g;
        use smooth_compose::{Align, TextStyle};
        use smooth_core::{
            color::{rgb, Color},
            rect,
        };
        let k = self.scale().min(bar.w as f32 / edit::width() as f32);
        let white = Color::WHITE;
        let blue = rgb(0x9aedff);
        self.gfx.offscreen(bar.w as u32, bar.h as u32, k, |p| {
            let area = p.area();
            let style = |size, color| TextStyle { size, weight: 480, align: Align::Center, color, wrap: false };
            p.stroke_gradient(area, area.h / 2., 1. / k, &[(0., white.alpha(0.60)), (0.38, white.alpha(0.11)), (1., blue.alpha(0.45))], false);
            if !self.selection.valid() {
                let help =
                    if self.layout.outputs.len() == 1 { "拖动框选       Tab 跨屏       Ctrl + A 全屏       Esc 取消" } else { "跨屏框选       Ctrl + A 当前屏       Esc 取消" };
                p.text(self.error.unwrap_or(help), area, style(13., white));
                return;
            }
            for (act, label, r) in bar.buttons() {
                let selected = act == Action::Pick(self.tool);
                let hover = self.hover == Some(act);
                let off = (act == Action::Undo && self.marks.is_empty()) || (act == Action::Redo && self.redo.is_empty());
                let primary = act == Action::Copy;
                let cell = rect((r.x - bar.x) as f32 / k, 0., r.w as f32 / k, area.h);
                let inner = cell.inset(1.5, 5.);
                if matches!(act, Action::Undo | Action::Close(_)) {
                    p.fill(rect(cell.x, area.cy() - 8., 1. / k, 16.), 0.5, white.alpha(0.24));
                }
                if primary || selected || (hover && !off) {
                    let (top, base) = if primary {
                        (rgb(0xd2f8ff), if hover { rgb(0x91ecff) } else { rgb(0x68d6ff) })
                    } else if selected {
                        (blue.alpha(0.32), blue.alpha(0.12))
                    } else {
                        (white.alpha(0.22), white.alpha(0.08))
                    };
                    let radius = inner.h / 2.;
                    p.fill_gradient(inner, radius, &[(0., top), (1., base)], false);
                    p.stroke_gradient(inner, radius, 1. / k, &[(0., white.alpha(0.7)), (0.5, white.alpha(0.08)), (1., blue.alpha(0.38))], false);
                }
                let color = if off {
                    white.alpha(0.42)
                } else if selected {
                    blue
                } else {
                    white
                };
                match act {
                    Action::Undo => p.icon('\u{e7a7}', cell, 15., color),
                    Action::Redo => p.icon('\u{e7a6}', cell, 15., color),
                    Action::Close(_) => p.icon(g::CLOSE, cell, 13., color),
                    Action::Copy => {
                        let dark = rgb(0x052235);
                        p.icon(g::COPY, rect(cell.cx() - 23., 0., 16., area.h), 13., dark);
                        p.text(label, rect(cell.cx() - 5., 0., 31., area.h), style(13., dark));
                    }
                    Action::Pin => {
                        p.text("贴图", rect(cell.x + 6., 0., 30., area.h), style(13., white));
                        let key = rect(cell.x + 40., area.cy() - 10., 46., 20.);
                        p.fill(key, 6., white.alpha(0.11));
                        p.stroke(key, 6., 1. / k, white.alpha(0.24));
                        p.text("Ctrl+X", key, style(11., white.alpha(0.96)));
                    }
                    _ => p.text(label, cell, style(13., color)),
                }
            }
        })
    }
    fn draw_bar(&self, dc: HDC) {
        let bar = self.toolbar();
        let mut cache = self.glass.borrow_mut();
        let glass = cache.get_or_insert_with(|| self.glass_background(bar));
        if let Ok(labels) = self.controls(bar) {
            // The Win32 editor owns a CPU canvas. Only the small toolbar is read
            // from Direct2D; its optical background remains cached on hover.
            let mut display = glass.pixels.clone();
            for (dy, row) in labels.chunks_exact(bar.w as usize * 4).enumerate() {
                let i = (((bar.y - glass.region.y) as usize + dy) * display.w as usize + (bar.x - glass.region.x) as usize) * 4;
                for (src, dst) in row.as_chunks::<4>().0.iter().zip(display.bgra[i..i + row.len()].as_chunks_mut::<4>().0) {
                    for c in 0..3 {
                        dst[c] = src[c].saturating_add(((dst[c] as u16 * (255 - src[3] as u16) + 127) / 255) as u8);
                    }
                }
            }
            paint_at(dc, &display, glass.region);
        } else {
            paint_at(dc, &glass.pixels, glass.region);
            if self.selection.valid() {
                for (act, label, r) in bar.buttons() {
                    text(dc, r, label, if act == Action::Pick(self.tool) { 0xffe268 } else { 0xffffff });
                }
            } else {
                text(dc, bar, self.error.unwrap_or("拖动框选     Tab 跨屏     Esc 取消"), 0xffffff);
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
        unsafe {
            SetDCBrushColor(dc, COLORREF(0xffe268));
            FrameRect(dc, &rect(a), HBRUSH(GetStockObject(DC_BRUSH).0));
        }
        if self.tool == Tool::Select && self.marks.is_empty() && self.drag.is_none() {
            let d = (10. * k).round() as i32;
            for (_, _, (x, y)) in a.handles() {
                pill(dc, Area { x: x - d / 2, y: y - d / 2, w: d, h: d }, 0xfefefe);
                let r = d / 3;
                pill(dc, Area { x: x - r, y: y - r, w: 2 * r, h: 2 * r }, 0xbe842c);
            }
        }
        if matches!(self.drag, Some(Drag::Stroke(_))) {
            return;
        }
        let (screen, _) = self.layout.screen(a);
        let h = (28. * k) as i32;
        let w = (((if self.error.is_some() { 240. } else { 146. }) * k) as i32).min(screen.w);
        let x = a.x.clamp(screen.x, screen.x + screen.w - w);
        let y = (a.y - h - 9).clamp(screen.y, (screen.y + screen.h - h).max(screen.y));
        let mut badge = Area { x, y, w, h };
        if self.drag.is_none() {
            let bar = self.toolbar();
            if bar.overlap(badge) != 0 {
                if self.error.is_none() {
                    return;
                }
                // If the toolbar sits above the selection, put the error on its free side.
                badge.y = if bar.y - screen.y >= h { bar.y - h } else { bar.y + bar.h };
            }
        }
        pill(dc, badge, 0x231c16);
        text(dc, badge, self.error.unwrap_or(&format!("{} × {} px", a.w, a.h)), 0xffffff);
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
                // Keep controls above the selection, even for a full-screen crop.
                let saved = SaveDC(dc);
                if self.drag.is_none() {
                    let a = self.toolbar();
                    ExcludeClipRect(dc, a.x, a.y, a.x + a.w, a.y + a.h);
                }
                self.draw_selection(dc);
                let _ = RestoreDC(dc, saved);
            }
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
        }
    }
}
impl Pin {
    pub(super) fn paint(&self) {
        if let Ok(dc) = Dc::get(Some(hwnd(self.window.0))) {
            paint_image(dc.1, &self.image.0, self.state.rect.w, self.state.rect.h);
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
        for (tool, a, b) in [(Tool::Rect, (95, 59), (407, 201)), (Tool::Arrow, (562, 35), (430, 103)), (Tool::Redact, (135, 109), (363, 149))] {
            let mark = Mark { tool, a, b, scale: ed.scale() };
            ed.drag = Some(Drag::Stroke(mark));
            assert!(ed.finish().is_none());
            let (r, tile) = ed.preview().unwrap();
            ed.drag = None;
            ed.append(mark);
            let flat = ed.finish().unwrap();
            assert_eq!(FrozenFrame::region(flat.pixels(), Area { x: r.x - ed.selection.x, y: r.y - ed.selection.y, ..r }), Some(tile));
        }
        ed.tool = Tool::Redact;
        ed.draw(ed.canvas.dc);
        let out = ed.finish().unwrap();
        let offset = (109 * 870 + 135) * 4;
        assert_eq!(&out.0.bgra[offset..offset + 4], &[18, 13, 11, 255]);
        assert_eq!(ed.input(Input::Key(VK_X.0, true)), Action::Pin);
        assert_eq!(ed.input(Input::Key(VK_C.0, true)), Action::Copy);
        assert_eq!(ed.input(Input::Key(VK_ESCAPE.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Select);
        assert_eq!(ed.input(Input::Key(VK_ESCAPE.0, false)), Action::Close(true));
        if let Some(path) = std::env::var_os("MONOLITH_EXPORT_CAPTURE") {
            // Only this synthetic canvas may be exported by the test.
            let dir = std::path::PathBuf::from(path);
            std::fs::create_dir_all(&dir).unwrap();
            ed.tool = Tool::Redact;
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
        let stroke = Mark { tool: Tool::Redact, a: (0, 0), b: (16, 12), scale: 1. };
        ed.append(stroke);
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
}
