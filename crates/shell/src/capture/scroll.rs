//! Long vertical scroll capture: cheap sparse probing detects natural downward
//! scrolling and stitches automatically once the viewport settles, without
//! injecting scroll events, installing hooks, or continuously grabbing full
//! frames while stationary. Space manual stitch, Ctrl+Z undo, Esc/cancel and
//! Enter/Ctrl+C copy remain available throughout.
use super::stitch::{self, Stitch};
use super::*;

const PROBE_W: usize = 32;
const PROBE_H: usize = 24;
const PROBE_IDLE_MS: u64 = 160;
const PROBE_SLOW_IDLE_MS: u64 = 240;
const PROBE_MOVING_MS: u64 = 90;
const PROBE_OCCLUDED_MS: u64 = 240;
const IDLE_BACKOFF_TICKS: u16 = 15;
const SETTLE_HITS_REQUIRED: u8 = 2;

const CELL_DIFF_TOL: u16 = 24;
const MOVE_RATIO: f32 = 0.045;
const MOVE_MEAN_L1: f32 = 3.5;
const MOVE_MIN_CELLS: usize = 8;
const SETTLE_RATIO: f32 = 0.025;
const SETTLE_MEAN_L1: f32 = 2.2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScrollTone {
    Ready,
    Busy,
    Error,
}

pub(super) struct ScrollHud<'a> {
    pub(super) bar: Area,
    pub(super) glass: &'a Pixels,
    pub(super) thumb: Option<&'a Pixels>,
    pub(super) headline: &'a str,
    pub(super) status: &'a str,
    pub(super) height: u32,
    pub(super) base_height: u32,
    pub(super) tone: ScrollTone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ProbeSig {
    w: usize,
    h: usize,
    rgb: Vec<[u8; 3]>,
}

#[derive(Clone, Copy, Debug)]
struct ProbeDiff {
    changed_cells: usize,
    changed_ratio: f32,
    mean_l1: f32,
}

impl ProbeDiff {
    fn is_moved(self) -> bool {
        self.changed_cells >= MOVE_MIN_CELLS && (self.changed_ratio >= MOVE_RATIO || self.mean_l1 >= MOVE_MEAN_L1)
    }
    fn is_settled(self) -> bool {
        self.changed_ratio <= SETTLE_RATIO && self.mean_l1 <= SETTLE_MEAN_L1
    }
}

impl ProbeSig {
    fn from_bgra(w: usize, h: usize, bgra: &[u8]) -> Option<Self> {
        let n = w.checked_mul(h)?;
        if n == 0 || bgra.len() < n.checked_mul(4)? {
            return None;
        }
        let mut rgb = Vec::with_capacity(n);
        for px in bgra[..n * 4].as_chunks::<4>().0 {
            rgb.push([px[0], px[1], px[2]]);
        }
        Some(Self { w, h, rgb })
    }

    fn diff(&self, other: &Self) -> ProbeDiff {
        if self.w != other.w || self.h != other.h || self.rgb.is_empty() {
            return ProbeDiff { changed_cells: usize::MAX, changed_ratio: 1.0, mean_l1: 96.0 };
        }
        let n = self.rgb.len();
        let mut changed = 0usize;
        let mut clamped_sum = 0u64;
        for (&a, &b) in self.rgb.iter().zip(&other.rgb) {
            let d = (a[0].abs_diff(b[0]) as u16) + (a[1].abs_diff(b[1]) as u16) + (a[2].abs_diff(b[2]) as u16);
            if d > CELL_DIFF_TOL {
                changed += 1;
            }
            clamped_sum += d.min(96) as u64;
        }
        ProbeDiff { changed_cells: changed, changed_ratio: changed as f32 / n as f32, mean_l1: clamped_sum as f32 / n as f32 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AutoPhase {
    Idle,
    Moving { stable_hits: u8 },
    Occluded,
    Stopped,
}

enum ProbeEvent {
    Occluded,
    Sample(ProbeSig),
    ProbeFailed,
}

#[derive(Debug, PartialEq, Eq)]
enum AutoAction {
    Wait { next_ms: u64, ui_changed: bool },
    Capture { next_ms: u64 },
    Stop,
}

struct AutoScroll {
    phase: AutoPhase,
    baseline: Option<ProbeSig>,
    last_probe: Option<ProbeSig>,
    idle_ticks: u16,
}

impl AutoScroll {
    fn new(baseline: Option<ProbeSig>) -> Self {
        Self { phase: AutoPhase::Idle, baseline, last_probe: None, idle_ticks: 0 }
    }

    fn stopped() -> Self {
        Self { phase: AutoPhase::Stopped, baseline: None, last_probe: None, idle_ticks: 0 }
    }

    fn stop(&mut self) {
        self.phase = AutoPhase::Stopped;
        self.last_probe = None;
        self.idle_ticks = 0;
    }

    fn reset_baseline(&mut self, sig: Option<ProbeSig>, resume: bool) {
        if resume && self.phase == AutoPhase::Stopped {
            self.phase = AutoPhase::Idle;
        }
        if self.phase != AutoPhase::Stopped {
            self.phase = AutoPhase::Idle;
            self.baseline = sig;
            self.last_probe = None;
            self.idle_ticks = 0;
        }
    }

    fn step(&mut self, event: ProbeEvent) -> AutoAction {
        if self.phase == AutoPhase::Stopped {
            return AutoAction::Stop;
        }
        match event {
            ProbeEvent::Occluded => {
                let ui_changed = self.phase != AutoPhase::Occluded;
                self.phase = AutoPhase::Occluded;
                self.last_probe = None;
                self.idle_ticks = 0;
                AutoAction::Wait { next_ms: PROBE_OCCLUDED_MS, ui_changed }
            }
            ProbeEvent::ProbeFailed => {
                if matches!(self.phase, AutoPhase::Moving { .. }) {
                    self.phase = AutoPhase::Idle;
                    self.last_probe = None;
                }
                AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: false }
            }
            ProbeEvent::Sample(sig) => {
                let Some(base) = self.baseline.as_ref() else {
                    let ui_changed = self.phase != AutoPhase::Idle;
                    self.baseline = Some(sig);
                    self.phase = AutoPhase::Idle;
                    self.last_probe = None;
                    self.idle_ticks = 0;
                    return AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed };
                };
                match self.phase {
                    AutoPhase::Occluded => {
                        self.idle_ticks = 0;
                        if sig.diff(base).is_moved() {
                            self.phase = AutoPhase::Moving { stable_hits: 0 };
                            self.last_probe = Some(sig);
                            AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: true }
                        } else {
                            self.phase = AutoPhase::Idle;
                            self.last_probe = None;
                            AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: true }
                        }
                    }
                    AutoPhase::Idle => {
                        if sig.diff(base).is_moved() {
                            self.phase = AutoPhase::Moving { stable_hits: 0 };
                            self.last_probe = Some(sig);
                            self.idle_ticks = 0;
                            AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: true }
                        } else {
                            self.idle_ticks = self.idle_ticks.saturating_add(1);
                            let next_ms = if self.idle_ticks >= IDLE_BACKOFF_TICKS { PROBE_SLOW_IDLE_MS } else { PROBE_IDLE_MS };
                            AutoAction::Wait { next_ms, ui_changed: false }
                        }
                    }
                    AutoPhase::Moving { stable_hits } => {
                        let prev = self.last_probe.as_ref().unwrap_or(base);
                        if sig.diff(prev).is_settled() {
                            let hits = stable_hits.saturating_add(1);
                            if hits >= SETTLE_HITS_REQUIRED {
                                let moved_from_base = sig.diff(base).is_moved();
                                self.last_probe = None;
                                self.phase = AutoPhase::Idle;
                                self.idle_ticks = 0;
                                if moved_from_base {
                                    self.baseline = Some(sig);
                                    AutoAction::Capture { next_ms: PROBE_IDLE_MS }
                                } else {
                                    AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: true }
                                }
                            } else {
                                self.phase = AutoPhase::Moving { stable_hits: hits };
                                self.last_probe = Some(sig);
                                AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: false }
                            }
                        } else {
                            self.phase = AutoPhase::Moving { stable_hits: 0 };
                            self.last_probe = Some(sig);
                            AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: false }
                        }
                    }
                    AutoPhase::Stopped => AutoAction::Stop,
                }
            }
        }
    }
}

struct ScreenDc(windows::Win32::Graphics::Gdi::HDC);
impl ScreenDc {
    fn acquire() -> Option<Self> {
        let dc = unsafe { windows::Win32::Graphics::Gdi::GetDC(None) };
        (!dc.is_invalid()).then_some(Self(dc))
    }
}
impl Drop for ScreenDc {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::Graphics::Gdi::ReleaseDC(None, self.0);
        }
    }
}

/// Reusable tiny offscreen surface (<= 32x24) for cheap sparse probing without per-tick allocations.
struct ProbeSurface {
    dc: windows::Win32::Graphics::Gdi::HDC,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
    w: i32,
    h: i32,
    raw: Vec<u8>,
}

impl ProbeSurface {
    fn new(w: i32, h: i32) -> Option<Self> {
        use windows::Win32::Graphics::Gdi::*;
        if w < 2 || h < 2 {
            return None;
        }
        let screen = ScreenDc::acquire()?;
        unsafe {
            let dc = CreateCompatibleDC(Some(screen.0));
            if dc.is_invalid() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(screen.0, w, h);
            if bitmap.is_invalid() {
                let _ = DeleteDC(dc);
                return None;
            }
            let _ = SetStretchBltMode(dc, COLORONCOLOR);
            Some(Self { dc, bitmap, w, h, raw: vec![0u8; w as usize * h as usize * 4] })
        }
    }

    fn sample(&mut self, area: Area) -> Option<ProbeSig> {
        use windows::Win32::Graphics::Gdi::*;
        if !area.valid() {
            return None;
        }
        let screen = ScreenDc::acquire()?;
        unsafe {
            let prev = SelectObject(self.dc, self.bitmap.into());
            if prev.is_invalid() {
                return None;
            }
            let ok = StretchBlt(self.dc, 0, 0, self.w, self.h, Some(screen.0), area.x, area.y, area.w, area.h, SRCCOPY | CAPTUREBLT).as_bool();
            let _ = SelectObject(self.dc, prev);
            if !ok {
                return None;
            }
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: self.w, biHeight: -self.h, biPlanes: 1, biBitCount: 32, ..Default::default() },
                ..Default::default()
            };
            if GetDIBits(screen.0, self.bitmap, 0, self.h as u32, Some(self.raw.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS) != self.h {
                return None;
            }
        }
        ProbeSig::from_bgra(self.w as usize, self.h as usize, &self.raw)
    }
}

impl Drop for ProbeSurface {
    fn drop(&mut self) {
        use windows::Win32::Graphics::Gdi::*;
        unsafe {
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

/// Active sub-region for sparse probing: trims window edge/scrollbar and avoids the
/// toolbar when `WDA_EXCLUDEFROMCAPTURE` is unavailable so background probes never flicker.
fn compute_probe_area(target: Area, bar: Area, excluded: bool) -> Option<Area> {
    let left_pad = if target.w >= 80 { (target.w / 32).min(4) } else { 0 };
    let right_pad = if target.w >= 80 { (target.w / 8).min(32) } else { 0 };
    let mut p = Area { x: target.x + left_pad, y: target.y, w: target.w - left_pad - right_pad, h: target.h };
    if !excluded && bar.overlap(p) > 0 {
        let top_h = (bar.y - p.y).clamp(0, p.h);
        let bot_y = (bar.y + bar.h).clamp(p.y, p.y + p.h);
        let bot_h = (p.y + p.h) - bot_y;
        p = if top_h >= bot_h { Area { x: p.x, y: p.y, w: p.w, h: top_h } } else { Area { x: p.x, y: bot_y, w: p.w, h: bot_h } };
    }
    (p.w >= 24 && p.h >= 32).then_some(p)
}

fn anchor_points(a: Area) -> [(i32, i32); 5] {
    let x1 = a.x + a.w / 4;
    let x2 = a.x + a.w / 2;
    let x3 = a.x + (a.w * 3) / 4;
    let y1 = a.y + a.h / 4;
    let y2 = a.y + a.h / 2;
    let y3 = a.y + (a.h * 3) / 4;
    [(x2, y2), (x1, y1), (x3, y1), (x1, y3), (x3, y3)]
}

/// 5-point Z-order top-level window signature over the capture area (ignoring our own
/// process, click-through overlays and tooltips) so foreign popups or window switches
/// pause auto-stitching before any frame is captured.
fn sample_target_windows(area: Area) -> [isize; 5] {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::*;

    struct Ctx {
        pts: [(i32, i32); 5],
        hits: [isize; 5],
        remaining: u8,
        my_pid: u32,
    }

    unsafe extern "system" fn visit(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(l.0 as *mut Ctx);
            if ctx.remaining == 0 {
                return false.into();
            }
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return true.into();
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, size_of::<u32>() as u32);
            if cloaked != 0 {
                return true.into();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == 0 || pid == ctx.my_pid {
                return true.into();
            }
            let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
            if ex.contains(WS_EX_TRANSPARENT | WS_EX_LAYERED) {
                return true.into();
            }
            let mut r = RECT::default();
            if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, size_of::<RECT>() as u32).is_err() && GetWindowRect(h, &mut r).is_err() {
                return true.into();
            }
            if r.right <= r.left || r.bottom <= r.top {
                return true.into();
            }
            let mut cls_buf = [0u16; 32];
            let cls_len = GetClassNameW(h, &mut cls_buf);
            if cls_len > 0 && String::from_utf16_lossy(&cls_buf[..cls_len as usize]) == "tooltips_class32" {
                return true.into();
            }
            let wid = util::id(h);
            for i in 0..5 {
                if ctx.hits[i] == 0 {
                    let (px, py) = ctx.pts[i];
                    if px >= r.left && px < r.right && py >= r.top && py < r.bottom {
                        ctx.hits[i] = wid;
                        ctx.remaining -= 1;
                    }
                }
            }
            (ctx.remaining > 0).into()
        }
    }

    let mut ctx = Ctx { pts: anchor_points(area), hits: [0; 5], remaining: 5, my_pid: unsafe { GetCurrentProcessId() } };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.hits
}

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
    thumb: Pixels,
    thumb_box: (u32, u32),
    base_height: u32,
    excluded: bool,
    source: Option<String>,
    result: Pages,
    tag: &'static str,
    status: String,
    tone: ScrollTone,
    probe_area: Option<Area>,
    probe: Option<ProbeSurface>,
    anchor_wins: [isize; 5],
    auto: AutoScroll,
}

fn placement(area: Area, screen: Area, k: f32) -> Area {
    let w = ((580. * k) as i32).min(screen.w);
    let h = ((48. * k) as i32).min(screen.h);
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

fn thumb_box_for(bar: Area) -> (u32, u32) {
    let pad_y = (bar.h / 7).max(4);
    let h = (bar.h - pad_y * 2).max(8);
    let w = (h * 4 / 3).min(bar.w / 8).max(18);
    (w as u32, h as u32)
}

impl Session {
    pub(super) fn close(self, restore: bool) {
        if restore && wins::foreground() == self.window.0 && wins::exists(self.before) {
            window::restore(self.before);
        }
    }

    fn target_area(&self) -> Area {
        Area { x: self.target.x, y: self.target.y, w: self.target.w, h: self.target.h }
    }

    fn sample_probe(&mut self) -> Option<ProbeSig> {
        let area = self.probe_area?;
        self.probe.as_mut()?.sample(area)
    }

    fn capture_frame(&self) -> Option<FrozenFrame> {
        let area = self.target_area();
        let mask = !self.excluded && self.bar.overlap(area) > 0;
        let ready = !mask || self.window.scroll_region(self.bar, true);
        let synced = ready && unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_ok();
        // Check after composition has settled, including on manual retry.
        let frame = if synced && wins::foreground() == self.window.0 && sample_target_windows(area) == self.anchor_wins { window::freeze(&self.target).ok() } else { None };
        if mask && ready {
            self.window.scroll_region(self.bar, false);
        }
        frame
    }

    fn paint(&self, changed: bool) {
        let height = match &self.result {
            Pages::Collecting(s) => s.height(),
            Pages::Ready(p) => p.h,
        };
        let headline = format!("{} · {height} px", self.tag);
        if changed {
            // The status is painted into a bitmap. Expose it to screen readers too.
            let title = windows::core::HSTRING::from(format!("长截图 · {headline} · {}", self.status));
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(util::hwnd(self.window.0), &title);
            }
        }
        let thumb = (self.thumb.w > 0 && self.thumb.h > 0).then_some(&self.thumb);
        let hud = ScrollHud { bar: self.bar, glass: &self.glass, thumb, headline: &headline, status: &self.status, height, base_height: self.base_height, tone: self.tone };
        self.window.scroll_bar(&hud);
    }

    fn append_frame(&mut self, auto: bool) -> bool {
        if !matches!(self.result, Pages::Collecting(_)) {
            return false;
        }
        if !auto && sample_target_windows(self.target_area()) != self.anchor_wins {
            self.tag = "选区被遮挡";
            self.tone = ScrollTone::Busy;
            self.status = "移开遮挡窗口后重试".into();
            self.paint(true);
            return true;
        }
        let frame = self.capture_frame();
        let Pages::Collecting(stitch) = &mut self.result else { return false };
        let result = frame.ok_or("无法读取选区").and_then(|frame| if auto { stitch.push_auto(frame.0) } else { stitch.push(frame.0) });
        let mut keep_going = true;
        match result {
            Ok(0) => {
                self.tag = "自动拼接";
                self.tone = ScrollTone::Ready;
                self.status = if auto { "画面未变 · 继续下滚或 Enter 复制".into() } else { "画面未变 · 下滚自动拼接或按空格".into() };
            }
            Ok(n) => {
                self.thumb = stitch.thumbnail(self.thumb_box.0, self.thumb_box.1);
                self.tag = "自动拼接";
                self.tone = ScrollTone::Ready;
                self.status = if auto { format!("已拼接 +{n} px · Ctrl+Z 撤销") } else { format!("手动拼接 +{n} px · Ctrl+Z 撤销") };
            }
            Err("无法读取选区") => {
                self.tag = "读取失败";
                self.tone = ScrollTone::Error;
                self.status = "暂时无法读取选区 · 请按空格重试".into();
            }
            Err("output exceeds max dimension" | "output exceeds 128 MiB limit" | "out of memory") => {
                self.tag = "已达上限";
                self.tone = ScrollTone::Error;
                self.status = "已达拼接上限 · 按 Enter 复制已有内容".into();
                self.auto.stop();
                keep_going = false;
            }
            Err("scrolled upward") => {
                self.tag = "向上回滚";
                self.tone = ScrollTone::Busy;
                self.status = "检测到向上滚动 · 下滚至新内容后继续".into();
            }
            Err(_) => {
                self.tag = "未匹配重叠";
                self.tone = ScrollTone::Error;
                self.status = "未拼接 · 请回滚留出重叠，或按空格手动".into();
            }
        }
        if !auto {
            // Re-sync sparse baseline after manual Space so auto-scroll does not re-capture the same frame.
            let sig = self.sample_probe();
            self.auto.reset_baseline(sig, false);
        }
        self.paint(true);
        keep_going
    }

    fn undo_last(&mut self) -> bool {
        let was_stopped = self.auto.phase == AutoPhase::Stopped;
        let Pages::Collecting(stitch) = &mut self.result else { return false };
        let resumed = if let Some(removed) = stitch.undo() {
            self.thumb = stitch.thumbnail(self.thumb_box.0, self.thumb_box.1);
            self.tag = "已撤销";
            self.tone = ScrollTone::Ready;
            self.status = format!("已回退 -{removed} px · 继续下滚或按空格");
            let sig = self.sample_probe();
            let can_auto = self.probe.is_some();
            self.auto.reset_baseline(sig, can_auto);
            was_stopped && can_auto
        } else {
            self.tag = "自动拼接";
            self.tone = ScrollTone::Busy;
            self.status = "没有更多可撤销的拼接".into();
            false
        };
        self.paint(true);
        resumed
    }

    fn auto_tick(&mut self) -> Option<u64> {
        if !matches!(self.result, Pages::Collecting(_)) {
            return None;
        }
        let area = self.target_area();
        let event = if sample_target_windows(area) != self.anchor_wins {
            ProbeEvent::Occluded
        } else {
            match self.sample_probe() {
                Some(sig) => ProbeEvent::Sample(sig),
                None => ProbeEvent::ProbeFailed,
            }
        };
        let was_occluded = self.auto.phase == AutoPhase::Occluded;
        match self.auto.step(event) {
            AutoAction::Stop => None,
            AutoAction::Wait { next_ms, ui_changed } => {
                if ui_changed {
                    match self.auto.phase {
                        AutoPhase::Occluded => {
                            self.tag = "选区被遮挡";
                            self.status = "暂停自动拼接 · 遮挡移开后恢复".into();
                            self.tone = ScrollTone::Busy;
                        }
                        AutoPhase::Moving { .. } => {
                            self.tag = "检测滚动";
                            self.status = "等待画面停稳后自动拼接…".into();
                            self.tone = ScrollTone::Busy;
                        }
                        AutoPhase::Idle if was_occluded => {
                            self.tag = "自动拼接";
                            self.status = "已恢复 · 向下滚动自动拼接".into();
                            self.tone = ScrollTone::Ready;
                        }
                        AutoPhase::Idle => {
                            self.tag = "自动拼接";
                            self.status = "画面未变 · 继续下滚或 Enter 复制".into();
                            self.tone = ScrollTone::Ready;
                        }
                        AutoPhase::Stopped => {}
                    }
                    self.paint(true);
                }
                Some(next_ms)
            }
            AutoAction::Capture { next_ms } => {
                if self.append_frame(true) {
                    Some(next_ms)
                } else {
                    None
                }
            }
        }
    }
}

impl App {
    pub(crate) fn auto_scroll_tick(&mut self) -> Option<u64> {
        let active = self.desktop().active;
        let s = self.capture.scroll.as_mut()?;
        if !active || wins::foreground() != s.window.0 {
            self.cancel_capture(false);
            return None;
        }
        s.auto_tick()
    }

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
        let before = ed.before;
        window.scroll_region(bar, false);
        let excluded = local.overlap(a) > 0 && win::exclude_from_capture(window.0, true);
        if window.show(true).is_err() {
            return self.cancel_capture(true);
        }
        let target_area = Area { x: target.x, y: target.y, w: target.w, h: target.h };
        let thumb_box = thumb_box_for(bar);
        let base_height = image.0.h;
        let stitch = Stitch::new(image.0);
        let thumb = stitch.thumbnail(thumb_box.0, thumb_box.1);
        let probe_area = compute_probe_area(target_area, bar, excluded);
        let mut probe = probe_area.and_then(|pa| ProbeSurface::new(pa.w.min(PROBE_W as i32), pa.h.min(PROBE_H as i32)));

        // Close the frozen editor overlay first so Z-order and the live sparse baseline reflect the real target.
        self.capture.editor = None;
        let anchor_wins = sample_target_windows(target_area);
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
        let baseline = match (probe_area, probe.as_mut()) {
            (Some(pa), Some(ps)) => ps.sample(pa),
            _ => None,
        };
        let auto = if probe.is_some() { AutoScroll::new(baseline) } else { AutoScroll::stopped() };
        let status = if probe.is_some() { "向下滚动自动拼接 · Space 手动" } else { "向下滚动半页，每次按空格拼接" };
        let session = Session {
            window,
            glass,
            thumb,
            thumb_box,
            base_height,
            excluded,
            before,
            target,
            bar,
            source,
            result: Pages::Collecting(stitch),
            tag: "自动拼接",
            status: status.into(),
            tone: ScrollTone::Ready,
            probe_area,
            probe,
            anchor_wins,
            auto,
        };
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
            Input::Key(32, false) => {
                s.append_frame(false);
                return;
            }
            Input::Key(90, true) => {
                if s.undo_last() {
                    self.later(crate::app::Tick::AutoScroll, PROBE_IDLE_MS);
                }
                return;
            }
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
            s.thumb = stitch::thumbnail(&pixels, s.thumb_box.0, s.thumb_box.1);
            s.result = Pages::Ready(pixels);
            s.tag = "等待复制";
            s.status = "剪贴板繁忙 · 请按 Enter 重试".into();
            s.tone = ScrollTone::Error;
            s.auto.stop();
            s.paint(true);
            self.capture.scroll = Some(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_sig(seed: u8) -> ProbeSig {
        let mut rgb = Vec::with_capacity(PROBE_W * PROBE_H);
        for y in 0..PROBE_H {
            for x in 0..PROBE_W {
                let v = seed.wrapping_add((x as u8).wrapping_mul(7)).wrapping_add((y as u8).wrapping_mul(13));
                rgb.push([v, v.wrapping_mul(3), v.wrapping_add(55)]);
            }
        }
        ProbeSig { w: PROBE_W, h: PROBE_H, rgb }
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

    #[test]
    fn auto_scroll_waits_for_settle_captures_once_and_backs_off_when_stationary() {
        let s0 = make_sig(10);
        let s_mid = make_sig(70);
        let s1 = make_sig(140);
        let mut auto = AutoScroll::new(Some(s0.clone()));

        // Stationary ticks never capture and eventually relax cadence.
        for i in 0..IDLE_BACKOFF_TICKS {
            let expected_ms = if i + 1 >= IDLE_BACKOFF_TICKS { PROBE_SLOW_IDLE_MS } else { PROBE_IDLE_MS };
            assert_eq!(auto.step(ProbeEvent::Sample(s0.clone())), AutoAction::Wait { next_ms: expected_ms, ui_changed: false });
        }

        // Scroll starts -> enters Moving at fast cadence without capturing yet.
        assert_eq!(auto.step(ProbeEvent::Sample(s_mid)), AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: true });
        // Still scrolling -> resets settle counter, still no capture.
        assert_eq!(auto.step(ProbeEvent::Sample(s1.clone())), AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: false });
        // First stable hit -> wait one more tick to confirm inertia settled.
        assert_eq!(auto.step(ProbeEvent::Sample(s1.clone())), AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: false });
        // Second stable hit -> triggers exactly ONE full-frame capture.
        assert_eq!(auto.step(ProbeEvent::Sample(s1.clone())), AutoAction::Capture { next_ms: PROBE_IDLE_MS });

        // Remaining stationary at s1 must NOT trigger any further captures.
        for _ in 0..5 {
            assert_eq!(auto.step(ProbeEvent::Sample(s1.clone())), AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: false });
        }
    }

    #[test]
    fn auto_scroll_ignores_tiny_caret_blink_and_return_to_baseline() {
        let s0 = make_sig(20);
        let mut s0_caret = s0.clone();
        // Blinking caret changes 3 cells out of 768 (< MOVE_MIN_CELLS).
        for idx in [10, 42, 74] {
            s0_caret.rgb[idx] = [255, 255, 255];
        }
        let mut auto = AutoScroll::new(Some(s0.clone()));
        assert_eq!(auto.step(ProbeEvent::Sample(s0_caret)), AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: false });

        // User scrolls away, then immediately scrolls back to baseline before settling -> no full capture!
        let s_away = make_sig(180);
        assert_eq!(auto.step(ProbeEvent::Sample(s_away)), AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: true });
        assert_eq!(auto.step(ProbeEvent::Sample(s0.clone())), AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: false });
        assert_eq!(auto.step(ProbeEvent::Sample(s0.clone())), AutoAction::Wait { next_ms: PROBE_MOVING_MS, ui_changed: false });
        assert_eq!(auto.step(ProbeEvent::Sample(s0)), AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: true });
    }

    #[test]
    fn auto_scroll_pauses_on_occlusion_and_stops_cleanly() {
        let s0 = make_sig(5);
        let s1 = make_sig(125);
        let mut auto = AutoScroll::new(Some(s0.clone()));

        assert_eq!(auto.step(ProbeEvent::Occluded), AutoAction::Wait { next_ms: PROBE_OCCLUDED_MS, ui_changed: true });
        assert_eq!(auto.step(ProbeEvent::Occluded), AutoAction::Wait { next_ms: PROBE_OCCLUDED_MS, ui_changed: false });
        // Recovering to unchanged baseline returns cleanly to Idle.
        assert_eq!(auto.step(ProbeEvent::Sample(s0)), AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: true });

        // Manual baseline reset deduplicates an already-stitched frame.
        auto.reset_baseline(Some(s1.clone()), false);
        assert_eq!(auto.step(ProbeEvent::Sample(s1)), AutoAction::Wait { next_ms: PROBE_IDLE_MS, ui_changed: false });

        // Stopping disables further polling permanently unless resumed.
        auto.stop();
        assert_eq!(auto.step(ProbeEvent::Sample(make_sig(200))), AutoAction::Stop);
    }

    #[test]
    fn probe_area_avoids_overlapping_toolbar_when_not_excluded() {
        let target = Area { x: 100, y: 100, w: 600, h: 400 };
        let bar_bottom = Area { x: 120, y: 440, w: 560, h: 48 };
        let p_excl = compute_probe_area(target, bar_bottom, true).unwrap();
        assert_eq!(p_excl.h, 400);

        let p_mask = compute_probe_area(target, bar_bottom, false).unwrap();
        assert_eq!(p_mask.overlap(bar_bottom), 0);
        assert_eq!(p_mask.y, 100);
        assert_eq!(p_mask.h, 340);

        // If an un-excluded toolbar completely covers a tiny target, probing disables safely.
        let tiny = Area { x: 120, y: 440, w: 100, h: 48 };
        assert_eq!(compute_probe_area(tiny, bar_bottom, false), None);
    }
}
