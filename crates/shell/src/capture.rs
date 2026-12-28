//! Freeze only the requested outputs. Only a validated, flattened crop may leave the editor.
mod desktop;
mod edit;
mod ink;
mod pin;
use desktop::Layout;
use edit::{Action, Mark};
use ink::Tool;
use pin::PinState;
mod window;
use crate::{app::App, win};
use smooth_compose::Gfx;
use smooth_platform::{
    clipboard,
    image::Pixels,
    util::{self, Monitor},
    wins,
};
use std::{rc::Rc, sync::Arc};
use window::Window;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

type Point = (i32, i32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Area {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Area {
    fn between(a: Point, b: Point, w: i32, h: i32) -> Self {
        let x = a.0.min(b.0).clamp(0, w);
        let y = a.1.min(b.1).clamp(0, h);
        Self { x, y, w: a.0.max(b.0).clamp(0, w) - x, h: a.1.max(b.1).clamp(0, h) - y }
    }
    fn contains(self, (x, y): Point) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    fn valid(self) -> bool {
        self.w > 1 && self.h > 1
    }
    fn shifted(self, dx: i32, dy: i32, w: i32, h: i32) -> Self {
        Self { x: (self.x + dx).clamp(0, w - self.w), y: (self.y + dy).clamp(0, h - self.h), ..self }
    }
}

struct FrozenFrame(Pixels);
pub struct CommittedImage(Pixels);
impl CommittedImage {
    pub fn pixels(&self) -> &Pixels {
        &self.0
    }
}
impl FrozenFrame {
    // The layout bounds are already checked against the physical pixel budget.
    fn fits(&self, w: i32, h: i32) -> bool {
        self.0.w == w as u32 && self.0.h == h as u32 && self.0.bgra.len() == w as usize * h as usize * 4
    }
    fn crop(&self, a: Area) -> Option<CommittedImage> {
        Self::region(&self.0, a).map(CommittedImage)
    }
    fn region(p: &Pixels, a: Area) -> Option<Pixels> {
        if !a.valid() || a.x < 0 || a.y < 0 || a.x.checked_add(a.w)? > p.w as i32 || a.y.checked_add(a.h)? > p.h as i32 {
            return None;
        }
        let stride = p.w as usize * 4;
        let start = a.x as usize * 4;
        let mut bgra = Vec::with_capacity((a.w * a.h * 4) as usize);
        for row in p.bgra.chunks_exact(stride).skip(a.y as usize).take(a.h as usize) {
            bgra.extend_from_slice(&row[start..start + a.w as usize * 4]);
        }
        Some(Pixels { w: a.w as u32, h: a.h as u32, bgra })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Paint,
    Down(Point),
    Double(Point),
    Move(Point),
    Up(Point),
    Lost,
    Interrupted,
    Cancel,
    Key(u16, bool),
    Wheel(i16, Point, bool),
}
#[derive(Clone, Copy)]
enum Drag {
    Select(Point),
    Move(Point, Area),
    Resize(Area, i32, i32),
    Stroke(Mark),
}
struct Editor {
    gfx: Rc<Gfx>,
    window: Window,
    canvas: window::Buffer,
    before: isize,
    layout: Layout,
    frame: FrozenFrame,
    shade: Pixels,
    selection: Area,
    drag: Option<Drag>,
    tool: Tool,
    marks: Vec<Mark>,
    redo: Vec<Mark>,
    flat: Option<Pixels>,
    hover: Option<Action>,
    glass: std::cell::RefCell<Option<window::Glass>>,
    error: Option<&'static str>,
}

struct Pin {
    window: Window,
    image: Arc<CommittedImage>,
    state: PinState,
}
impl Pin {
    fn new(window: Window, image: Arc<CommittedImage>, rect: Area) -> Self {
        let state = PinState::new(rect, image.0.w, image.0.h);
        Self { window, image, state }
    }
}
impl Drop for Pin {
    fn drop(&mut self) {
        self.state.end_drag();
        window::release(self.window.0);
    }
}
const MAX_BYTES: usize = 128 * 1024 * 1024;
#[derive(Default)]
pub struct Capture {
    editor: Option<Editor>,
    pins: Vec<Pin>,
}
impl Capture {
    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }
    fn set_pins_visible(&self, on: bool) {
        for p in &self.pins {
            win::visible(p.window.0, on);
        }
    }
    pub fn cancel(&mut self, restore: bool) {
        let Some(editor) = self.editor.take() else { return };
        window::release(editor.window.0);
        if restore && wins::foreground() == editor.window.0 && wins::exists(editor.before) {
            window::restore(editor.before);
        }
        drop(editor);
        self.set_pins_visible(true);
    }
    pub fn reset(&mut self) {
        self.cancel(false);
        self.pins.clear();
    }
    fn start(&mut self, monitor: Monitor, before: isize, gfx: Rc<Gfx>) -> windows::core::Result<()> {
        let layout = Layout::new(vec![monitor]).ok_or_else(windows::core::Error::empty)?;
        let frame = window::freeze(&layout.outputs[0])?;
        self.open(layout, frame, before, gfx)
    }
    fn open(&mut self, layout: Layout, frame: FrozenFrame, before: isize, gfx: Rc<Gfx>) -> windows::core::Result<()> {
        let window = Window::new(layout.bounds, false)?;
        let editor = Editor::new(window, layout, frame, before, gfx)?;
        if let Err(err) = editor.window.show(true) {
            if wins::foreground() == editor.window.0 && wins::exists(before) {
                window::restore(before);
            }
            return Err(err);
        }
        editor.first_frame();
        self.editor = Some(editor);
        Ok(())
    }
    fn pin(&mut self, image: Arc<CommittedImage>, at: Point) -> bool {
        let size = self.pins.iter().map(|p| p.image.0.bgra.len()).sum::<usize>() + image.0.bgra.len();
        if self.pins.len() >= 8 || size > MAX_BYTES {
            return false;
        }
        let rect = Area { x: at.0, y: at.1, w: image.0.w as i32, h: image.0.h as i32 };
        let Ok(window) = Window::new(rect, true) else { return false };
        if window.show(false).is_err() {
            return false;
        }
        let pin = Pin::new(window, image, rect);
        pin.paint();
        self.pins.push(pin);
        true
    }
    fn pin_event(&mut self, h: isize, e: Input) {
        let Some(i) = self.pins.iter().position(|p| p.window.0 == h) else { return };
        let pin = &mut self.pins[i];
        match e {
            Input::Cancel => {
                self.pins.remove(i);
            }
            Input::Double(p) => {
                if pin.state.end_drag() {
                    window::release(h);
                }
                if pin.state.reset_zoom(p) {
                    pin.window.place(pin.state.rect);
                    pin.paint();
                }
            }
            Input::Down(p) => {
                pin.state.begin_drag(p, util::monitors());
                win::capture(Some(h));
            }
            Input::Lost => {
                pin.state.end_drag();
            }
            Input::Interrupted => {
                pin.state.end_drag();
                window::release(h);
            }
            Input::Up(_) => {
                if pin.state.end_drag() {
                    window::release(h);
                }
            }
            Input::Move(_) if pin.state.grab.is_some() => {
                if pin.state.drag_to(util::cursor()) {
                    pin.window.place(pin.state.rect);
                }
            }
            Input::Move(_) => {}
            Input::Wheel(d, _, true) => {
                if let Some(alpha) = pin.state.adjust_opacity(d) {
                    pin.window.set_opacity(alpha);
                }
            }
            Input::Wheel(d, at, false) => {
                if pin.state.zoom(d, at) {
                    pin.window.place(pin.state.rect);
                    pin.paint();
                }
            }
            Input::Paint => pin.paint(),
            Input::Key(_, _) => {}
        }
    }
}

impl App {
    pub fn pin_capture(&mut self) {
        let Some((p, _)) = &self.st.native else { return };
        let (x, y) = util::cursor();
        let at = util::monitors().into_iter().find(|m| m.id == util::monitor_at(x, y)).map_or((x, y), |m| (m.x + (m.w - p.0.w as i32) / 2, m.y + (m.h - p.0.h as i32) / 2));
        if self.capture.pin(p.clone(), at) {
            self.drop_shot()
        } else {
            self.say("贴图未创建", "请先关闭部分贴图");
        }
    }
    pub fn start_capture(&mut self, monitor: Monitor) {
        if self.capture.editing() || win::captured() || self.taking.is_some() {
            return;
        }
        let began = std::time::Instant::now();
        self.close(true);
        self.reset_edge(false);
        self.cancel(crate::app::Tick::Tip);
        self.hover = None;
        self.pointer = None;
        for s in &mut self.screens {
            s.capture_hidden(true, self.game);
        }
        self.capture.set_pins_visible(false);
        // Solid and wallpaper overlays are normally visible to GDI. Wait for their
        // removal before reading the desktop, including when invoked from settings.
        if !self.capture.pins.is_empty() || self.screens.iter().any(|s| !s.excluded_from_capture()) {
            unsafe {
                let _ = windows::Win32::Graphics::Dwm::DwmFlush();
            }
        }
        if self.capture.start(monitor, wins::foreground(), self.gfx.clone()).is_err() {
            self.capture.set_pins_visible(true);
            self.say("截图未启动", "无法冻结当前屏幕或取得焦点");
        } else if let Some(perf) = &mut self.perf {
            perf.capture_us = began.elapsed().as_micros();
        }
    }
    pub fn capture_event(&mut self, h: isize, e: Input) {
        // Releasing capture synchronously queues WM_CAPTURECHANGED. A later drag
        // may already own the pointer again by the time that message is consumed.
        if e == Input::Lost && window::owns_mouse(h) {
            return;
        }
        if self.capture.editor.as_ref().is_none_or(|ed| ed.window.0 != h) {
            return self.capture.pin_event(h, e);
        }
        if e == Input::Key(VK_TAB.0, false) {
            self.extend_capture();
            return;
        }
        let ed = self.capture.editor.as_mut().unwrap();
        let action = ed.input(e);
        let pin = match action {
            Action::None => return,
            Action::Pick(_) | Action::Undo | Action::Redo | Action::All => unreachable!(),
            Action::Close(restore) => return self.capture.cancel(restore),
            Action::Copy => false,
            Action::Pin => true,
        };
        if ed.drag.is_some() || !ed.selection.valid() {
            return;
        }
        if wins::foreground() != h || !ed.layout.matches(&util::monitors()) {
            return self.capture.cancel(false);
        }
        let Some(image) = ed.finish().map(Arc::new) else { return };
        let at = (ed.layout.bounds.x + ed.selection.x, ed.layout.bounds.y + ed.selection.y);
        let ok = if pin { self.capture.pin(image.clone(), at) } else { clipboard::write_image(self.link_host(), image.pixels()) };
        if !ok {
            if let Some(ed) = self.capture.editor.as_mut() {
                ed.error = Some(if pin { "贴图已达上限或不可用" } else { "剪贴板繁忙，请重试" });
                ed.paint();
            }
            return;
        }
        self.capture.cancel(true);
        if !pin {
            self.native_shot(image);
        }
    }
}

#[cfg(test)]
pub fn synthetic(p: Pixels) -> Arc<CommittedImage> {
    Arc::new(CommittedImage(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reverse_clipped_selection_exports_only_original_pixels() {
        let p = FrozenFrame(Pixels { w: 5, h: 4, bgra: (0..80).collect() });
        let a = Area::between((4, 12), (-3, 2), 5, 4);
        assert_eq!(a, Area { x: 0, y: 2, w: 4, h: 2 });
        let image = p.crop(a).unwrap();
        assert_eq!(image.0.bgra, (40..56).chain(60..76).collect::<Vec<_>>());
        assert_eq!(a.shifted(100, -30, 5, 4), Area { x: 1, y: 0, w: 4, h: 2 });
        assert!(p.crop(Area { w: 1, ..a }).is_none());
        assert!(p.crop(Area { x: -1, ..a }).is_none());
        assert!(p.crop(Area { x: 2, ..a }).is_none());
        assert!(p.crop(Area::default()).is_none());
    }
}
