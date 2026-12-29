//! Freeze only the requested outputs. Only a validated, flattened crop may leave the editor.
mod desktop;
mod edit;
mod ink;
mod pin;
mod repin;
mod scroll;
mod stitch;
use desktop::Layout;
use edit::{Action, Mark, TextDraft};
use ink::Tool;
use pin::{PinGrab, PinState};
pub(crate) mod manager;
mod window;
mod words;
use crate::{app::App, jobs, win};
use smooth_compose::Gfx;
use smooth_core::i18n::tr;
use smooth_platform::{
    clipboard,
    image::Pixels,
    snap,
    util::{self, Monitor},
    wins,
};
use std::{
    rc::Rc,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::Instant,
};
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
        Self { x: (self.x + dx).clamp(0, (w - self.w).max(0)), y: (self.y + dy).clamp(0, (h - self.h).max(0)), ..self }
    }
}

struct FrozenFrame(Pixels);
pub struct CommittedImage(Pixels);
impl CommittedImage {
    pub fn from_pixels(p: Pixels) -> Self {
        Self(p)
    }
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

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Paint,
    Down(Point),
    Double(Point),
    Middle(Point),
    Move(Point),
    Up(Point),
    Lost,
    Interrupted,
    Cancel,
    Key(u16, bool),
    ShiftKey(u16, bool),
    Char(char),
    Ime(crate::win::Ime),
    Wheel(i16, Point, bool),
}

enum Drag {
    SnapOrSelect(Point, Area),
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
    words: Option<words::Reading>,
    ink_color: usize,
    highlight_width: f32,
    brush_width: f32,
    mosaic_block: i32,
    text_size: f32,
    hint: Option<String>,
    typing: Option<TextDraft>,
    snap_targets: Vec<snap::WindowTarget>,
    snap_gen: u64,
    snap_cancel: Arc<AtomicBool>,
    snap_cursor: Option<Point>,
    snap_depth: usize,
    snap_hover: Option<Area>,
    snap_levels: usize,
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.snap_cancel.store(true, Relaxed);
    }
}

struct Pin {
    window: Window,
    image: Arc<CommittedImage>,
    state: PinState,
    info: manager::PinInfo,
}
impl Pin {
    fn new(window: Window, image: Arc<CommittedImage>, rect: Area) -> Self {
        let state = PinState::new(rect, image.0.w, image.0.h);
        let info = manager::PinInfo::new(image.pixels());
        Self { window, image, state, info }
    }
}
impl Drop for Pin {
    fn drop(&mut self) {
        self.state.end_drag();
        window::release(self.window.0);
    }
}

const MAX_BYTES: usize = 128 * 1024 * 1024;
static SNAP_GEN: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub struct Capture {
    editor: Option<Editor>,
    scroll: Option<scroll::Session>,
    pins: Vec<Pin>,
    reading: Option<u64>,
}
// Fit the window to the monitor, never the backing image. The decoder
// enforces the same 128 MiB budget as the editor even at original size.
fn load_pin(path: &str) -> windows::core::Result<CommittedImage> {
    smooth_platform::image::load(path, 0).map(CommittedImage::from_pixels)
}

impl Capture {
    pub fn scrolling(&self) -> bool {
        self.scroll.is_some()
    }
    pub fn editing(&self) -> bool {
        self.editor.is_some() || self.scroll.is_some()
    }
    pub fn set_pins_visible(&self, on: bool) {
        for p in &self.pins {
            win::visible(p.window.0, on && !p.info.hidden);
        }
    }
    pub fn merge_uia(&mut self, gen: u64, extra: Vec<(isize, Vec<snap::SnapRect>)>) {
        if let Some(ed) = self.editor.as_mut() {
            ed.merge_uia(gen, extra);
        }
    }
    pub fn clamp_pins(&mut self) {
        self.cancel(false);
        let monitors = util::monitors();
        for p in &mut self.pins {
            if p.state.clamp_to_monitors(&monitors) {
                p.window.place(p.state.rect);
                p.paint();
            }
        }
    }
    pub fn tick_pin_hud(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        for p in &mut self.pins {
            if p.state.clear_expired_hud(now) {
                p.paint();
            } else if let Some((_, until)) = &p.state.hud {
                next = Some(next.map_or(*until, |n| n.min(*until)));
            }
        }
        next
    }
    pub fn cancel(&mut self, restore: bool) {
        if let Some(scroll) = self.scroll.take() {
            scroll.close(restore);
        }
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
    fn start(&mut self, monitor: Monitor, before: isize, gfx: Rc<Gfx>, snap_targets: Vec<snap::WindowTarget>, link: &jobs::Link) -> windows::core::Result<()> {
        let layout = Layout::new(vec![monitor]).ok_or_else(windows::core::Error::empty)?;
        let frame = window::freeze(&layout.outputs[0])?;
        self.open(layout, frame, before, gfx, snap_targets, link)
    }
    fn open(&mut self, layout: Layout, frame: FrozenFrame, before: isize, gfx: Rc<Gfx>, snap_targets: Vec<snap::WindowTarget>, link: &jobs::Link) -> windows::core::Result<()> {
        let fallback_focus = self.editor.as_ref().map(|ed| ed.window.0).unwrap_or(before);
        let bounds = layout.bounds;
        let window = Window::new(bounds, false)?;
        let mut editor = Editor::new(window, layout, frame, before, gfx)?;
        let gen = SNAP_GEN.fetch_add(1, Relaxed);
        editor.snap_gen = gen;
        // Filter UIA seed targets to windows intersecting the captured virtual desktop bounds.
        let uia_seed: Vec<(isize, snap::SnapRect)> = snap_targets
            .iter()
            .filter(|t| {
                let a = Area { x: t.frame.x, y: t.frame.y, w: t.frame.w, h: t.frame.h };
                a.overlap(bounds) > 0
            })
            .map(|t| (t.hwnd, t.frame))
            .collect();
        editor.snap_targets = snap_targets;
        let (cx, cy) = util::cursor();
        let local_cur = (cx - editor.layout.bounds.x, cy - editor.layout.bounds.y);
        if editor.layout.bounds.w > 0 && local_cur.0 >= 0 && local_cur.1 >= 0 && local_cur.0 < editor.layout.bounds.w && local_cur.1 < editor.layout.bounds.h {
            editor.snap_cursor = Some(local_cur);
            editor.update_snap(local_cur);
        }
        if let Err(err) = editor.window.show(true) {
            if wins::foreground() == editor.window.0 && wins::exists(fallback_focus) {
                window::restore(fallback_focus);
            }
            return Err(err);
        }
        editor.first_frame();
        if !uia_seed.is_empty() {
            jobs::snap_uia(link, gen, uia_seed, editor.snap_cancel.clone());
        }
        self.editor = Some(editor);
        Ok(())
    }
    fn pin_rect(&mut self, image: Arc<CommittedImage>, rect: Area) -> bool {
        if image.0.w == 0 || image.0.h == 0 || image.0.bgra.is_empty() {
            return false;
        }
        let size = self.pins.iter().fold(0usize, |acc, p| acc.saturating_add(p.image.0.bgra.len())).saturating_add(image.0.bgra.len());
        if self.pins.len() >= 8 || size > MAX_BYTES {
            return false;
        }
        let Ok(window) = Window::new(rect, true) else { return false };
        if window.show(false).is_err() {
            return false;
        }
        let mut pin = Pin::new(window, image, rect);
        // Start in a visible group, even when the default group is hidden.
        if let Some(group) = (0..3).find(|&g| !self.pins.iter().any(|p| p.info.group == g && p.info.hidden)) {
            pin.info.group = group;
        }
        pin.paint();
        self.pins.push(pin);
        true
    }
    fn pin(&mut self, image: Arc<CommittedImage>, at: Point) -> bool {
        let rect = Area { x: at.0, y: at.1, w: image.0.w as i32, h: image.0.h as i32 };
        self.pin_rect(image, rect)
    }
    pub fn pin_centered(&mut self, image: Arc<CommittedImage>) -> bool {
        let (x, y) = util::cursor();
        let rect =
            util::monitors().into_iter().find(|m| m.id == util::monitor_at(x, y)).map_or(Area { x, y, w: image.0.w as i32, h: image.0.h as i32 }, |m| pin::fit_on_monitor(image.0.w, image.0.h, &m));
        self.pin_rect(image, rect)
    }
    fn pin_event(&mut self, h: isize, e: Input) -> PinEffect {
        let Some(i) = self.pins.iter().position(|p| p.window.0 == h) else { return PinEffect::None };
        let info = self.pins[i].info;
        if !info.allows(&e) {
            return PinEffect::None;
        }
        let peers = if matches!(e, Input::Down(_)) { self.pins.iter().filter(|p| p.window.0 != h && !p.info.hidden).map(|p| p.state.rect).collect() } else { Vec::new() };
        let pin = &mut self.pins[i];
        match e {
            Input::Cancel => {
                self.pins.remove(i);
                PinEffect::None
            }
            Input::Middle(_) => PinEffect::Copy(pin.image.clone()),
            Input::Double(p) => {
                if pin.state.end_drag() {
                    window::release(h);
                }
                if pin.state.reset_zoom(p) {
                    pin.window.place(pin.state.rect);
                    pin.paint();
                    return PinEffect::Hud;
                }
                PinEffect::None
            }
            Input::Down(p) => {
                pin.state.begin_drag_with_peers(p, util::monitors(), peers);
                win::capture(Some(h));
                PinEffect::None
            }
            Input::Lost => {
                let was_resize = matches!(pin.state.grab, Some(PinGrab::Resize { .. }));
                if pin.state.end_drag() && pin.state.clamp_to_monitors(&util::monitors()) {
                    pin.window.place(pin.state.rect);
                    pin.paint();
                }
                if was_resize || pin.state.hud.is_some() {
                    PinEffect::Hud
                } else {
                    PinEffect::None
                }
            }
            Input::Interrupted => {
                let was_resize = matches!(pin.state.grab, Some(PinGrab::Resize { .. }));
                if pin.state.end_drag() {
                    window::release(h);
                    if pin.state.clamp_to_monitors(&util::monitors()) {
                        pin.window.place(pin.state.rect);
                        pin.paint();
                    }
                } else {
                    window::release(h);
                }
                if was_resize || pin.state.hud.is_some() {
                    PinEffect::Hud
                } else {
                    PinEffect::None
                }
            }
            Input::Up(_) => {
                let was_resize = matches!(pin.state.grab, Some(PinGrab::Resize { .. }));
                if pin.state.end_drag() {
                    window::release(h);
                    if pin.state.clamp_to_monitors(&util::monitors()) {
                        pin.window.place(pin.state.rect);
                        pin.paint();
                    }
                }
                if was_resize {
                    PinEffect::Hud
                } else {
                    PinEffect::None
                }
            }
            Input::Move(_) if pin.state.grab.is_some() => {
                let resizing = matches!(pin.state.grab, Some(PinGrab::Resize { .. }));
                if pin.state.drag_to(util::cursor()) {
                    pin.window.place(pin.state.rect);
                    if resizing {
                        pin.paint();
                        return PinEffect::Hud;
                    }
                }
                PinEffect::None
            }
            Input::Move(p) => {
                window::set_pin_cursor(pin.state.corner_at(p));
                PinEffect::None
            }
            Input::Wheel(d, _, true) => {
                if let Some(alpha) = pin.state.adjust_opacity(d) {
                    pin.window.set_opacity(alpha);
                    pin.paint();
                    return PinEffect::Hud;
                }
                PinEffect::None
            }
            Input::Wheel(d, at, false) => {
                if pin.state.zoom(d, at) {
                    pin.window.place(pin.state.rect);
                    pin.paint();
                    return PinEffect::Hud;
                }
                PinEffect::None
            }
            Input::Paint => {
                pin.paint();
                PinEffect::None
            }
            Input::Key(_, _) | Input::ShiftKey(_, _) | Input::Char(_) | Input::Ime(_) => PinEffect::None,
        }
    }
}

enum PinEffect {
    None,
    Hud,
    Copy(Arc<CommittedImage>),
}

impl App {
    pub fn sync_pins_visible(&self) {
        self.capture.set_pins_visible(self.visible && !self.game && !self.capture.editing());
    }
    pub fn cancel_capture(&mut self, restore: bool) {
        self.capture.cancel(restore);
        self.sync_pins_visible();
    }
    pub fn pin_capture(&mut self) {
        let Some((p, _)) = &self.st.native else { return };
        if self.capture.pin_centered(p.clone()) {
            self.sync_pins_visible();
            self.drop_shot()
        } else {
            self.say("贴图未创建", "请先关闭部分贴图");
        }
    }
    pub fn pin_stash(&mut self, id: u64) {
        let Some(path) = self.st.stash.get(id).and_then(|i| i.face()).map(str::to_string) else { return };
        let Ok(original) = load_pin(&path) else {
            self.say(tr("It is no longer there"), tr("The file was moved or deleted"));
            return;
        };
        let image = Arc::new(original);
        if self.capture.pin_centered(image) {
            self.sync_pins_visible();
            self.close(false);
        } else {
            self.say("贴图未创建", "请先关闭部分贴图");
        }
    }
    pub fn ocr_capture(&mut self) {
        let Some((p, _)) = &self.st.native else { return };
        let img = p.clone();
        self.drop_shot();
        self.ocr.copy_image(&self.link, img);
    }
    pub fn ocr_stash(&mut self, id: u64) {
        let Some(item) = self.st.stash.get(id) else { return };
        // Search metadata may be truncated. Never copy an incomplete index as the full result.
        let existing = item.ocr.clone().filter(|t| !t.trim().is_empty() && t.chars().count() < smooth_core::stash::OCR_LIMIT);
        let excerpt = item.ocr_line();
        let path = item.face().map(str::to_string);
        if let Some(text) = existing {
            self.ocr.cancel_copy();
            if self.copy(&text) {
                self.close(true);
                self.say(tr("Text copied"), &excerpt);
            }
            return;
        }
        let Some(path) = path else { return };
        self.close(true);
        self.ocr.copy_file(&self.link, id, path);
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
        // Tier 1 (< 2 ms): snapshot visible Z-ordered window + Win32 child rects before showing capture overlay.
        let snap_targets = snap::snapshot_windows();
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
        if self.capture.start(monitor, wins::foreground(), self.gfx.clone(), snap_targets, &self.link).is_err() {
            for s in &mut self.screens {
                s.capture_hidden(false, self.game);
            }
            self.sync_pins_visible();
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
        if let Some(session) = self.capture.scroll.as_ref() {
            if session.window.0 == h {
                self.scroll_input(e);
            }
            return;
        }
        if self.capture.editor.as_ref().is_none_or(|ed| ed.window.0 != h) {
            if !matches!(e, Input::Paint | Input::Lost | Input::Interrupted | Input::Cancel)
                && (self.capture.editing() || !self.desktop().active || !self.capture.pins.iter().any(|p| p.window.0 == h && p.info.allows(&e)))
            {
                return;
            }
            match e {
                Input::Down(_) if win::held(VK_CONTROL) => return self.edit_pin(h),
                Input::Middle(_) if win::held(VK_SHIFT) => return self.save_pin(h),
                _ => {}
            }
            match self.capture.pin_event(h, e) {
                PinEffect::None => {}
                PinEffect::Hud => self.later(crate::app::Tick::PinHud, 780),
                PinEffect::Copy(img) => {
                    if !self.run.hands_off && clipboard::write_image(self.link_host(), img.pixels()) {
                        self.say(tr("Pinned image copied"), "");
                    }
                }
            }
            return;
        }
        if self.capture.editor.as_ref().is_some_and(|ed| ed.words.is_some()) {
            return self.word_input(e);
        }
        if e == Input::Key(VK_TAB.0, false) && self.capture.editor.as_ref().is_some_and(|ed| ed.typing.is_none() && ed.snap_gen != 0) {
            self.extend_capture();
            return;
        }
        let ed = self.capture.editor.as_mut().unwrap();
        let action = ed.input(e);
        match action {
            Action::None => return,
            Action::Pick(_) | Action::Color | Action::Undo | Action::Redo | Action::All => unreachable!(),
            Action::Close(restore) => return self.cancel_capture(restore),
            Action::Copy | Action::Pin | Action::Ocr | Action::Scroll => {}
        }
        if ed.drag.is_some() || !ed.selection.valid() {
            return;
        }
        if wins::foreground() != h || !ed.layout.matches(&util::monitors()) {
            return self.cancel_capture(false);
        }
        let source = (self.st.cfg.feeds.clipboard && self.st.cfg.feeds.screenshot_index).then(|| ed.source_label()).flatten();
        if action == Action::Scroll {
            self.begin_scroll(source);
            if self.capture.scrolling() {
                self.later(crate::app::Tick::AutoScroll, 120);
            }
            return;
        }
        let Some(image) = ed.finish().map(Arc::new) else { return };
        let at = (ed.layout.bounds.x + ed.selection.x, ed.layout.bounds.y + ed.selection.y);
        match action {
            Action::Ocr => self.read_words(image),
            Action::Pin => {
                if !self.capture.pin(image, at) {
                    if let Some(ed) = self.capture.editor.as_mut() {
                        ed.error = Some("贴图已达上限或不可用");
                        ed.paint();
                    }
                    return;
                }
                self.cancel_capture(true);
            }
            Action::Copy => {
                if !clipboard::write_image(self.link_host(), image.pixels()) {
                    if let Some(ed) = self.capture.editor.as_mut() {
                        ed.error = Some("剪贴板繁忙，请重试");
                        ed.paint();
                    }
                    return;
                }
                self.cancel_capture(true);
                self.native_shot(image, source);
            }
            _ => {}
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
    fn history_pin_retains_every_pixel_beyond_4096() {
        let (tx, rx) = std::sync::mpsc::channel();
        assert!(util::thread("pin-test", move || {
            let path = std::env::temp_dir().join(format!("monolith-pin-test-{}-{}.png", std::process::id(), util::now()));
            let frame = Pixels { w: 5120, h: 2, bgra: (0..10240u32).flat_map(|n| [n as u8, (n >> 8) as u8, 91, 255]).collect() };
            smooth_platform::image::save_png(&path, &frame).unwrap();
            let pin = load_pin(path.to_str().unwrap());
            std::fs::remove_file(path).unwrap();
            let pin = pin.unwrap();
            assert_eq!((pin.0.w, pin.0.h), (frame.w, frame.h));
            assert_eq!(pin.0.bgra, frame.bgra);
            tx.send(()).unwrap();
        }));
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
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
