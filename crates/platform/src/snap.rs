//! Smart window and UI control bounds discovery for screenshot snapping.
//!
//! Tier 1 (`snapshot_windows`) enumerates Z-ordered visible top-level windows and Win32 child
//! controls synchronously in < 2 ms before the capture overlay appears.
//! Tier 2 (`collect_uia_controls`) walks UI Automation control trees on a background thread
//! with strict depth/count/time budgets and cooperative cancellation so capture startup stays instant.
use crate::util::{file_stem, hwnd, id, process_path};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl SnapRect {
    pub fn from_rect(r: RECT) -> Option<Self> {
        let w = r.right.checked_sub(r.left)?;
        let h = r.bottom.checked_sub(r.top)?;
        (w > 1 && h > 1).then_some(Self { x: r.left, y: r.top, w, h })
    }
    pub fn contains(self, (x, y): (i32, i32)) -> bool {
        x >= self.x && y >= self.y && x < self.x.saturating_add(self.w) && y < self.y.saturating_add(self.h)
    }
    pub fn intersect(self, other: Self) -> Option<Self> {
        let l = self.x.max(other.x);
        let t = self.y.max(other.y);
        let r = self.x.saturating_add(self.w).min(other.x.saturating_add(other.w));
        let b = self.y.saturating_add(self.h).min(other.y.saturating_add(other.h));
        let (w, h) = (r - l, b - t);
        (w > 1 && h > 1).then_some(Self { x: l, y: t, w, h })
    }
    pub fn area(self) -> i64 {
        self.w.max(0) as i64 * self.h.max(0) as i64
    }
    fn nearly_equal(self, o: Self) -> bool {
        (self.x - o.x).abs() <= 2 && (self.y - o.y).abs() <= 2 && (self.w - o.w).abs() <= 4 && (self.h - o.h).abs() <= 4
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowTarget {
    pub hwnd: isize,
    pub frame: SnapRect,
    pub title: String,
    pub app: String,
    pub controls: Vec<SnapRect>,
}

fn class_name(h: HWND) -> String {
    let mut b = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

fn window_title(h: HWND) -> String {
    let mut b = [0u16; 256];
    let n = unsafe { GetWindowTextW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize]).trim().to_string()
}

fn cloaked(h: HWND) -> bool {
    let mut v = 0u32;
    unsafe {
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut v as *mut _ as _, size_of::<u32>() as u32);
    }
    v != 0
}

fn visual_rect(h: HWND) -> Option<SnapRect> {
    unsafe {
        let mut r = RECT::default();
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, size_of::<RECT>() as u32).is_err() {
            GetWindowRect(h, &mut r).ok()?;
        }
        SnapRect::from_rect(r)
    }
}

fn client_rect(h: HWND) -> Option<SnapRect> {
    unsafe {
        let mut cr = RECT::default();
        GetClientRect(h, &mut cr).ok()?;
        let mut tl = POINT { x: cr.left, y: cr.top };
        if !ClientToScreen(h, &mut tl).as_bool() {
            return None;
        }
        SnapRect::from_rect(RECT { left: tl.x, top: tl.y, right: tl.x + (cr.right - cr.left), bottom: tl.y + (cr.bottom - cr.top) })
    }
}

fn child_rects(parent: HWND, frame: SnapRect) -> Vec<SnapRect> {
    struct Ctx {
        frame: SnapRect,
        out: Vec<SnapRect>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(l.0 as *mut Ctx);
            if ctx.out.len() >= 48 {
                return false.into();
            }
            if !IsWindowVisible(h).as_bool() {
                return true.into();
            }
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r).is_ok() {
                if let Some(sr) = SnapRect::from_rect(r).and_then(|s| s.intersect(ctx.frame)) {
                    if sr.w >= 12 && sr.h >= 12 && !sr.nearly_equal(ctx.frame) {
                        ctx.out.push(sr);
                    }
                }
            }
            true.into()
        }
    }
    let mut ctx = Ctx { frame, out: Vec::new() };
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(each), LPARAM(&mut ctx as *mut _ as isize));
    }
    ctx.out
}

/// Tier 1 (synchronous, < 2 ms): captures visible Z-ordered top-level windows and Win32 child rects.
pub fn snapshot_windows() -> Vec<WindowTarget> {
    unsafe extern "system" fn add(h: HWND, l: LPARAM) -> BOOL {
        unsafe { (*(l.0 as *mut Vec<HWND>)).push(h) };
        true.into()
    }
    let mut raw: Vec<HWND> = Vec::with_capacity(128);
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&mut raw as *mut _ as isize));
    }
    let me = unsafe { GetCurrentProcessId() };
    let mut out = Vec::new();
    for h in raw {
        unsafe {
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || cloaked(h) {
                continue;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == me || pid == 0 {
                continue;
            }
            let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
            if ex.contains(WS_EX_TRANSPARENT | WS_EX_LAYERED) {
                continue;
            }
            if ex.contains(WS_EX_LAYERED) {
                let (mut alpha, mut flags) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                if GetLayeredWindowAttributes(h, None, Some(&mut alpha), Some(&mut flags)).is_ok() && (flags & LWA_ALPHA) != LAYERED_WINDOW_ATTRIBUTES_FLAGS(0) && alpha == 0 {
                    continue;
                }
            }
            let cls = class_name(h);
            if matches!(cls.as_str(), "Progman" | "WorkerW" | "EdgeUiInputTopWndClass" | "DummyDWMListenerWindow" | "Windows.UI.Core.CoreWindow") {
                continue;
            }
            let Some(frame) = visual_rect(h) else { continue };
            if frame.w < 16 || frame.h < 16 {
                continue;
            }
            let mut controls = Vec::new();
            if let Some(client) = client_rect(h).and_then(|c| c.intersect(frame)) {
                if !client.nearly_equal(frame) {
                    controls.push(client);
                }
            }
            controls.extend(child_rects(h, frame));
            let title = window_title(h);
            let app = process_path(pid).map(|p| file_stem(&p)).unwrap_or_default();
            out.push(WindowTarget { hwnd: id(h), frame, title, app, controls });
            if out.len() >= 40 {
                break;
            }
        }
    }
    out
}

/// Tier 2 (asynchronous background worker): enriches top visible windows with UI Automation control bounds.
pub fn collect_uia_controls(targets: &[(isize, SnapRect)], cancel: &AtomicBool) -> Vec<(isize, Vec<SnapRect>)> {
    if targets.is_empty() || cancel.load(Relaxed) {
        return Vec::new();
    }
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let res = collect_uia_inner(targets, cancel);
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    res
}

fn collect_uia_inner(targets: &[(isize, SnapRect)], cancel: &AtomicBool) -> Vec<(isize, Vec<SnapRect>)> {
    const MAX_WINDOWS: usize = 6;
    const MAX_DEPTH: u8 = 5;
    const MAX_PER_WIN: usize = 160;
    const BUDGET: Duration = Duration::from_millis(180);

    let started = Instant::now();
    let uia: IUIAutomation = match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
        Ok(u) => u,
        Err(_) => return Vec::new(),
    };
    let walker = match unsafe { uia.ControlViewWalker() } {
        Ok(w) => w,
        Err(_) => return Vec::new(),
    };
    let cache = match unsafe { uia.CreateCacheRequest() } {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };
    unsafe {
        if cache.AddProperty(UIA_BoundingRectanglePropertyId).is_err() || cache.AddProperty(UIA_IsOffscreenPropertyId).is_err() {
            return Vec::new();
        }
    }

    let mut out = Vec::new();
    for &(h, frame) in targets.iter().take(MAX_WINDOWS) {
        if cancel.load(Relaxed) || started.elapsed() >= BUDGET {
            break;
        }
        let Ok(root) = (unsafe { uia.ElementFromHandleBuildCache(hwnd(h), &cache) }) else {
            continue;
        };
        let mut rects = Vec::new();
        let mut queue = VecDeque::new();
        queue.push_back((root, 0u8));
        while let Some((el, depth)) = queue.pop_front() {
            if cancel.load(Relaxed) || started.elapsed() >= BUDGET || rects.len() >= MAX_PER_WIN {
                break;
            }
            if depth >= MAX_DEPTH {
                continue;
            }
            let mut child = unsafe { walker.GetFirstChildElementBuildCache(&el, &cache) }.ok();
            let mut siblings = 0usize;
            while let Some(cur) = child {
                siblings += 1;
                if cancel.load(Relaxed) || started.elapsed() >= BUDGET || rects.len() >= MAX_PER_WIN || siblings > 80 {
                    break;
                }
                let offscreen = unsafe { cur.CachedIsOffscreen() }.map(|b| b.as_bool()).unwrap_or(false);
                if !offscreen {
                    if let Ok(r) = unsafe { cur.CachedBoundingRectangle() } {
                        if let Some(sr) = SnapRect::from_rect(r).and_then(|s| s.intersect(frame)) {
                            if sr.w >= 12 && sr.h >= 12 {
                                if !sr.nearly_equal(frame) && !rects.iter().any(|e: &SnapRect| e.nearly_equal(sr)) {
                                    rects.push(sr);
                                }
                                if depth + 1 < MAX_DEPTH {
                                    queue.push_back((cur.clone(), depth + 1));
                                }
                            }
                        } else if r.left == r.right && r.top == r.bottom && depth + 1 < MAX_DEPTH {
                            // Zero-rect layout wrappers (e.g. Electron/WPF/WinUI Pane/Group) often contain visible controls.
                            queue.push_back((cur.clone(), depth + 1));
                        }
                    }
                }
                child = unsafe { walker.GetNextSiblingElementBuildCache(&cur, &cache) }.ok();
            }
        }
        if !rects.is_empty() {
            out.push((h, rects));
        }
    }
    out
}

/// Returns the deduplicated hierarchy of candidate snap rects at `point` inside `monitor`,
/// ordered from tightest UI control up to the containing window and finally the full monitor.
/// Respects top-level window Z-order so occluded background windows never bleed through.
pub fn hit_stack(targets: &[WindowTarget], point: (i32, i32), monitor: SnapRect) -> Vec<SnapRect> {
    if !monitor.contains(point) {
        return Vec::new();
    }
    let mut stack: Vec<SnapRect> = Vec::new();
    if let Some(win) = targets.iter().find(|w| w.frame.intersect(monitor).is_some_and(|r| r.contains(point))) {
        let win_vis = win.frame.intersect(monitor).unwrap();
        for &c in &win.controls {
            if let Some(vis) = c.intersect(win_vis).filter(|r| r.contains(point) && r.w >= 10 && r.h >= 10 && !r.nearly_equal(win_vis) && !r.nearly_equal(monitor)) {
                stack.push(vis);
            }
        }
        stack.push(win_vis);
    }
    stack.push(monitor);
    stack.sort_by_key(|r| r.area());
    let mut dedup: Vec<SnapRect> = Vec::with_capacity(stack.len());
    for r in stack {
        if !dedup.iter().any(|existing| existing.nearly_equal(r)) {
            dedup.push(r);
        }
    }
    dedup
}

/// Identifies the most relevant source window label (`App · Title` or `App`) for a captured screen region.
pub fn source_for_area(targets: &[WindowTarget], area: SnapRect) -> Option<String> {
    let center = (area.x + area.w / 2, area.y + area.h / 2);
    let hit = targets.iter().find(|w| w.frame.contains(center)).or_else(|| targets.iter().filter_map(|w| Some((w.frame.intersect(area)?.area(), w))).max_by_key(|(a, _)| *a).map(|(_, w)| w))?;
    let label = match (hit.app.trim(), hit.title.trim()) {
        ("", "") => return None,
        (a, "") => a.to_string(),
        ("", t) => t.to_string(),
        (a, t) if t.to_lowercase().contains(&a.to_lowercase()) => t.to_string(),
        (a, t) => format!("{a} · {t}"),
    };
    Some(label.chars().take(120).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> SnapRect {
        SnapRect { x, y, w, h }
    }

    #[test]
    fn hit_stack_respects_z_order_and_orders_controls_smallest_to_monitor() {
        let mon = r(0, 0, 1920, 1080);
        let front = WindowTarget {
            hwnd: 1,
            frame: r(100, 100, 800, 600),
            title: "Monolith - VS Code".into(),
            app: "Code".into(),
            controls: vec![r(120, 140, 200, 500), r(130, 160, 160, 32), r(101, 101, 798, 598)],
        };
        let back = WindowTarget { hwnd: 2, frame: r(0, 0, 1200, 900), title: "Background".into(), app: "Edge".into(), controls: vec![r(125, 155, 50, 50)] };
        let targets = [front, back];

        // Inside front window's nested button: back window's control at (140, 170) must NOT bleed through.
        let stack = hit_stack(&targets, (140, 170), mon);
        assert_eq!(stack, vec![r(130, 160, 160, 32), r(120, 140, 200, 500), r(100, 100, 800, 600), mon]);

        // Outside front window, inside background window: snaps to background window.
        let stack_back = hit_stack(&targets, (1000, 200), mon);
        assert_eq!(stack_back, vec![r(0, 0, 1200, 900), mon]);

        // Bare desktop: snaps to monitor.
        let stack_desk = hit_stack(&targets, (1800, 900), mon);
        assert_eq!(stack_desk, vec![mon]);
    }

    #[test]
    fn hit_stack_clips_cross_monitor_windows_and_handles_negative_origins() {
        let left_mon = r(-1920, 0, 1920, 1080);
        let spanning = WindowTarget { hwnd: 5, frame: r(-300, 50, 600, 400), title: "Span".into(), app: "App".into(), controls: vec![r(-280, 70, 560, 100)] };
        let stack = hit_stack(&[spanning], (-100, 100), left_mon);
        assert_eq!(stack, vec![r(-280, 70, 280, 100), r(-300, 50, 300, 400), left_mon]);
    }

    #[test]
    fn source_for_area_picks_frontmost_window_label() {
        let targets = [
            WindowTarget { hwnd: 1, frame: r(100, 100, 500, 400), title: "PR #42 - Chrome".into(), app: "chrome".into(), controls: vec![] },
            WindowTarget { hwnd: 2, frame: r(0, 0, 1920, 1080), title: "Terminal".into(), app: "wt".into(), controls: vec![] },
        ];
        assert_eq!(source_for_area(&targets, r(150, 150, 200, 100)).as_deref(), Some("PR #42 - Chrome"));
        assert_eq!(source_for_area(&targets, r(900, 600, 200, 100)).as_deref(), Some("wt · Terminal"));
    }
}
