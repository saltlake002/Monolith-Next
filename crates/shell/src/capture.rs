//! Explicit, one-monitor screen snips. Only a validated crop can leave the editor.
mod window;
use crate::{app::App, win};
use smooth_platform::{
    clipboard,
    image::Pixels,
    util::{self, Monitor},
    wins,
};
use std::sync::Arc;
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
    fn cell(self, i: i32) -> Self {
        let x = self.x + self.w * i / 5;
        Self { x, w: self.x + self.w * (i + 1) / 5 - x, ..self }
    }
    fn button(self, p: Point) -> Option<i32> {
        (2..5).find(|&i| self.cell(i).contains(p))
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
    fn crop(&self, a: Area) -> Option<CommittedImage> {
        let p = &self.0;
        if !a.valid() || a.x < 0 || a.y < 0 || a.x.checked_add(a.w)? > p.w as i32 || a.y.checked_add(a.h)? > p.h as i32 {
            return None;
        }
        let stride = p.w as usize * 4;
        let start = a.x as usize * 4;
        let mut bgra = Vec::with_capacity((a.w * a.h * 4) as usize);
        for row in p.bgra.chunks_exact(stride).skip(a.y as usize).take(a.h as usize) {
            bgra.extend_from_slice(&row[start..start + a.w as usize * 4]);
        }
        Some(CommittedImage(Pixels { w: a.w as u32, h: a.h as u32, bgra }))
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
    Key(u16),
    Wheel(i16),
}
#[derive(Clone, Copy)]
enum Drag {
    Select(Point),
    Move(Point, Area),
}
struct Editor {
    window: Window,
    canvas: window::Buffer,
    before: isize,
    monitor: Monitor,
    frame: FrozenFrame,
    shade: Pixels,
    selection: Area,
    drag: Option<Drag>,
    error: Option<&'static str>,
}
impl Editor {
    fn move_to(&mut self, p: Point) {
        let (w, h) = (self.monitor.w, self.monitor.h);
        self.selection = match self.drag {
            Some(Drag::Select(a)) => Area::between(a, p, w, h),
            Some(Drag::Move(a, r)) => r.shifted(p.0 - a.0, p.1 - a.1, w, h),
            None => return,
        };
    }
    fn toolbar(&self) -> Area {
        let m = &self.monitor;
        let w = ((420. * m.scale) as i32).min(m.w);
        let h = ((42. * m.scale) as i32).min(m.h);
        let r = self.selection;
        let (x, y) = if r.valid() {
            let below = r.y + r.h + 10;
            (
                r.x + r.w - w,
                if below + h <= m.h {
                    below
                } else if r.y > h + 10 {
                    r.y - h - 10
                } else {
                    m.h - h - 12
                },
            )
        } else {
            ((m.w - w) / 2, 24)
        };
        Area { x: x.clamp(0, m.w - w), y: y.clamp(0, m.h - h), w, h }
    }
}

struct Pin {
    window: Window,
    image: Arc<CommittedImage>,
    rect: Area,
    grab: Option<Point>,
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
    pub fn cancel(&mut self, restore: bool) {
        let Some(editor) = self.editor.take() else { return };
        window::release(editor.window.0);
        if restore && wins::foreground() == editor.window.0 && wins::exists(editor.before) {
            window::restore(editor.before);
        }
        drop(editor);
    }
    pub fn reset(&mut self) {
        self.cancel(false);
        self.pins.clear();
    }
    fn start(&mut self, monitor: Monitor, before: isize) -> windows::core::Result<()> {
        let frame = window::freeze(&monitor)?;
        let mut shade = frame.0.clone();
        for pixel in shade.bgra.as_chunks_mut::<4>().0 {
            for c in &mut pixel[..3] {
                *c = (*c >> 1) + (*c >> 3);
            }
        }
        let window = Window::new(Area { x: monitor.x, y: monitor.y, w: monitor.w, h: monitor.h }, false)?;
        let canvas = window.canvas(monitor.w, monitor.h)?;
        let editor = Editor { window, canvas, monitor, frame, shade, before, selection: Area::default(), drag: None, error: None };
        if let Err(err) = editor.window.show(true) {
            if wins::foreground() == editor.window.0 && wins::exists(before) {
                window::restore(before);
            }
            return Err(err);
        }
        editor.paint();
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
        let pin = Pin { window, image, rect, grab: None };
        pin.paint();
        self.pins.push(pin);
        true
    }
    fn pin_event(&mut self, h: isize, e: Input) {
        let Some(i) = self.pins.iter().position(|p| p.window.0 == h) else { return };
        let pin = &mut self.pins[i];
        match e {
            Input::Cancel | Input::Double(_) => {
                self.pins.remove(i);
            }
            Input::Down(p) => {
                pin.grab = Some(p);
                win::capture(Some(h));
            }
            Input::Lost => pin.grab = None,
            Input::Interrupted => {
                pin.grab = None;
                window::release(h);
            }
            Input::Up(_) => {
                if pin.grab.take().is_some() {
                    window::release(h);
                }
            }
            Input::Move(_) if pin.grab.is_some() => {
                let (x, y) = util::cursor();
                let (a, b) = pin.grab.unwrap();
                pin.rect.x = x - a;
                pin.rect.y = y - b;
                pin.window.place(pin.rect);
            }
            Input::Wheel(d) => {
                let (x, y) = util::cursor();
                let r = &mut pin.rect;
                let p = &pin.image.0;
                let scale = (r.w as f32 / p.w as f32 * if d > 0 { 1.12 } else { 1. / 1.12 }).clamp(0.15, 3.);
                let w = ((p.w as f32 * scale).round() as i32).max(2);
                let h = ((p.h as f32 * scale).round() as i32).max(2);
                if w <= 16384 && h <= 16384 && w as i64 * h as i64 <= 32_000_000 {
                    *r = Area { x: x - (x - r.x) * w / r.w, y: y - (y - r.y) * h / r.h, w, h };
                    pin.window.place(*r);
                    pin.paint();
                }
            }
            Input::Paint => pin.paint(),
            _ => {}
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
        self.close(true);
        self.cancel(crate::app::Tick::Tip);
        self.hover = None;
        self.pointer = None;
        for s in &mut self.screens {
            s.capture_hidden(true, self.game);
        }
        // Solid and wallpaper overlays are normally visible to GDI. Wait for their
        // removal before reading the desktop, including when invoked from settings.
        unsafe {
            let _ = windows::Win32::Graphics::Dwm::DwmFlush();
        }
        if self.capture.start(monitor, wins::foreground()).is_err() {
            self.say("截图未启动", "无法冻结当前屏幕或取得焦点");
        }
    }
    pub fn capture_event(&mut self, h: isize, e: Input) {
        // Releasing capture synchronously queues WM_CAPTURECHANGED. A later drag
        // may already own the pointer again by the time that message is consumed.
        if e == Input::Lost && window::owns_mouse(h) {
            return;
        }
        let Some(ed) = self.capture.editor.as_mut().filter(|s| s.window.0 == h) else { return self.capture.pin_event(h, e) };
        let mut commit = None;
        match e {
            Input::Paint => ed.paint(),
            Input::Interrupted => return self.capture.cancel(false),
            Input::Cancel => return self.capture.cancel(true),
            Input::Lost if ed.drag.is_some() => return self.capture.cancel(true),
            Input::Down(p) => {
                ed.error = None;
                let bar = ed.toolbar();
                if ed.selection.valid() && bar.contains(p) {
                    match bar.button(p) {
                        Some(2) => return self.capture.cancel(true),
                        Some(3) => commit = Some(true),
                        Some(4) => commit = Some(false),
                        _ => return,
                    }
                } else {
                    ed.drag = Some(if ed.selection.contains(p) { Drag::Move(p, ed.selection) } else { Drag::Select(p) });
                    win::capture(Some(h));
                    ed.move_to(p);
                    ed.paint();
                }
            }
            Input::Double(p) if ed.selection.contains(p) && !ed.toolbar().contains(p) => commit = Some(false),
            Input::Move(p) if ed.drag.is_some() => {
                ed.move_to(p);
                ed.paint();
            }
            Input::Up(p) if ed.drag.is_some() => {
                ed.move_to(p);
                ed.drag = None;
                window::release(h);
                ed.paint();
            }
            Input::Key(k) => match VIRTUAL_KEY(k) {
                VK_ESCAPE => return self.capture.cancel(true),
                VK_RETURN => commit = Some(false),
                VK_C if win::held(VK_CONTROL) => commit = Some(false),
                VK_F3 => commit = Some(true),
                VK_A if win::held(VK_CONTROL) => {
                    ed.selection = Area { x: 0, y: 0, w: ed.monitor.w, h: ed.monitor.h };
                    ed.paint();
                }
                _ => {}
            },
            _ => {}
        }
        let Some(pin) = commit else { return };
        if ed.drag.is_some() || !ed.selection.valid() {
            return;
        }
        if wins::foreground() != h || !util::monitors().contains(&ed.monitor) {
            return self.capture.cancel(false);
        }
        let Some(image) = ed.frame.crop(ed.selection).map(Arc::new) else { return };
        let at = (ed.monitor.x + ed.selection.x, ed.monitor.y + ed.selection.y);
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
    fn toolbar_hit_regions_match_painted_boundaries() {
        for w in [317, 420, 483, 525, 631] {
            let bar = Area { x: 135, y: 40, w, h: 48 };
            for i in 0..5 {
                for x in bar.x + w * i / 5..bar.x + w * (i + 1) / 5 {
                    assert_eq!(bar.button((x, 40)), (i >= 2).then_some(i));
                    assert_eq!(bar.button((x, 88)), None);
                }
            }
        }
    }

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
