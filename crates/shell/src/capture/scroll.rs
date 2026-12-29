//! Manual vertical capture: Space is the only operation that reads another
//! frame. No global keyboard hooks, injected scrolling or idle screen polling.
use super::stitch::Stitch;
use super::*;

enum Pages {
    Collecting(Stitch),
    Ready(Pixels),
}

pub(super) struct Session {
    pub(super) window: Window,
    before: isize,
    target: Monitor,
    bar: Area,
    glass: Pixels,
    excluded: bool,
    source: Option<String>,
    result: Pages,
    status: String,
    error: bool,
}

fn placement(area: Area, screen: Area, k: f32) -> Area {
    let w = ((558. * k) as i32).min(screen.w);
    let h = ((44. * k) as i32).min(screen.h);
    let x = (area.x + (area.w - w) / 2).clamp(screen.x, screen.x + screen.w - w);
    let y = if area.y + area.h + 8 + h <= screen.y + screen.h {
        area.y + area.h + 8
    } else if area.y >= screen.y + h + 8 {
        area.y - h - 8
    } else {
        screen.y + screen.h - h
    };
    Area { x, y, w, h }
}

impl Session {
    pub(super) fn close(self, restore: bool) {
        if restore && wins::foreground() == self.window.0 && wins::exists(self.before) {
            window::restore(self.before);
        }
    }
    fn paint(&self, changed: bool) {
        let height = match &self.result {
            Pages::Collecting(s) => s.height(),
            Pages::Ready(p) => p.h,
        };
        if changed {
            // The status is painted into a bitmap. Expose it to screen readers too.
            let title = windows::core::HSTRING::from(format!("长截图 · {height} px · {}", self.status));
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(util::hwnd(self.window.0), &title);
            }
        }
        self.window.scroll_bar(self.bar, &self.glass, &self.status, height, self.error);
    }
    fn append(&mut self) {
        let Pages::Collecting(stitch) = &mut self.result else { return };
        let area = Area { x: self.target.x, y: self.target.y, w: self.target.w, h: self.target.h };
        let mask = !self.excluded && self.bar.overlap(area) > 0;
        let ready = !mask || self.window.scroll_region(self.bar, true);
        let synced = ready && unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_ok();
        let frame = if synced && wins::foreground() == self.window.0 { window::freeze(&self.target).ok() } else { None };
        if mask && ready {
            self.window.scroll_region(self.bar, false);
        }
        let result = frame.ok_or("无法读取选区").and_then(|frame| stitch.push(frame.0));
        self.error = result.is_err();
        self.status = match result {
            Ok(0) => "画面未变 · 下滚后按空格".into(),
            Ok(n) => format!("已拼接 +{n} px · 下滚后按空格继续"),
            Err("无法读取选区") => "暂时无法读取选区 · 请按空格重试".into(),
            Err("output exceeds max dimension" | "output exceeds 128 MiB limit" | "out of memory") => "已达拼接上限 · 按 Enter 复制已有内容".into(),
            Err(_) => "未拼接 · 请回滚一些，保留重叠后按空格".into(),
        };
        self.paint(true);
    }
}

impl App {
    pub(super) fn begin_scroll(&mut self, source: Option<String>) {
        let Some(ed) = self.capture.editor.as_mut() else { return };
        let a = ed.selection;
        let (screen, k) = ed.layout.screen(a);
        let fail = |ed: &mut Editor, s| {
            ed.error = Some(s);
            ed.paint();
        };
        if ed.snap_gen == 0 {
            return fail(ed, "贴图编辑不支持长截图");
        }
        if !ed.marks.is_empty() {
            return fail(ed, "请在原始选区上启动长截图，勿带标注");
        }
        if screen.overlap(a) != a.w * a.h || a.w < 80 || a.h < 96 {
            return fail(ed, "请在同一屏幕选择至少 80 × 96 的滚动区域");
        }
        let Some(m) = ed.layout.outputs.iter().find(|m| ed.layout.local(m) == screen) else { return };
        let target = Monitor { x: ed.layout.bounds.x + a.x, y: ed.layout.bounds.y + a.y, w: a.w, h: a.h, ..m.clone() };
        let local = placement(a, screen, k);
        let bar = Area { x: local.x + ed.layout.bounds.x, y: local.y + ed.layout.bounds.y, ..local };
        let Some(image) = ed.finish() else { return };
        let Ok(window) = Window::new(bar, false) else { return fail(ed, "无法创建长截图工具栏") };
        let (region, lens) = ed.liquid_capsule(local);
        let Some(glass) = FrozenFrame::region(&lens, Area { x: local.x - region.x, y: local.y - region.y, ..local }) else {
            return fail(ed, "无法初始化长截图工具栏");
        };
        window.scroll_region(bar, false);
        let excluded = local.overlap(a) > 0 && win::exclude_from_capture(window.0, true);
        if window.show(true).is_err() {
            return self.cancel_capture(true);
        }
        let session =
            Session {
                window, glass, excluded, before: ed.before, target, bar, source, result: Pages::Collecting(Stitch::new(image.0)), status: "向下滚动半页，每次按空格拼接".into(), error: false
            };
        self.capture.editor = None;
        session.paint(true);
        self.capture.scroll = Some(session);
    }
    pub(super) fn scroll_input(&mut self, e: Input) {
        let active = self.desktop().active;
        let Some(s) = self.capture.scroll.as_mut() else { return };
        if matches!(e, Input::Interrupted) || wins::foreground() != s.window.0 || !active {
            return self.cancel_capture(false);
        }
        let unit = s.bar.w / 6;
        match e {
            Input::Cancel | Input::Key(27, _) => return self.cancel_capture(true),
            Input::Down((x, _)) if x >= s.bar.w - unit => return self.cancel_capture(true),
            Input::Key(32, false) => return s.append(),
            Input::Paint => return s.paint(false),
            Input::Down((x, _)) if x >= s.bar.w - 2 * unit => {}
            Input::Key(13, false) | Input::Key(67, true) => {}
            _ => return,
        }
        let Some(mut s) = self.capture.scroll.take() else { return };
        let pixels = match s.result {
            Pages::Collecting(stitch) => stitch.finish(),
            Pages::Ready(p) => p,
        };
        if clipboard::write_image(self.link_host(), &pixels) {
            if wins::foreground() == s.window.0 && wins::exists(s.before) {
                window::restore(s.before);
            }
            let source = s.source.take();
            drop(s.window);
            self.sync_pins_visible();
            self.native_shot(Arc::new(CommittedImage(pixels)), source);
        } else {
            s.result = Pages::Ready(pixels);
            s.status = "剪贴板繁忙 · 请按 Enter 重试".into();
            s.error = true;
            s.paint(true);
            self.capture.scroll = Some(s);
        }
    }
}
#[test]
fn controls_stay_outside_short_crops_and_clamp_to_negative_outputs() {
    let screen = Area { x: -1200, y: -100, w: 1000, h: 600 };
    for y in [-100, 210] {
        let a = Area { x: -398, y, w: 190, h: 266 };
        let bar = placement(a, screen, 1.5);
        assert_eq!(bar.overlap(a), 0);
        assert_eq!(bar.overlap(screen), bar.w * bar.h);
    }
}
