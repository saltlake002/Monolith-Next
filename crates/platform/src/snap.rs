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
        self.w > 0 && self.h > 0 && x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn intersect(self, other: Self) -> Option<Self> {
        self.intersect_raw(other).filter(|r| r.w > 1 && r.h > 1)
    }
    pub fn area(self) -> i64 {
        self.w.max(0) as i64 * self.h.max(0) as i64
    }
    fn right(self) -> i32 {
        self.x.saturating_add(self.w)
    }
    fn bottom(self) -> i32 {
        self.y.saturating_add(self.h)
    }
    fn intersect_raw(self, other: Self) -> Option<Self> {
        if self.w <= 0 || self.h <= 0 || other.w <= 0 || other.h <= 0 {
            return None;
        }
        let l = self.x.max(other.x);
        let t = self.y.max(other.y);
        let r = self.right().min(other.right());
        let b = self.bottom().min(other.bottom());
        if r <= l || b <= t {
            return None;
        }
        let w = r.saturating_sub(l);
        let h = b.saturating_sub(t);
        (w > 0 && h > 0).then_some(Self { x: l, y: t, w, h })
    }
    fn nearly_equal(self, o: Self) -> bool {
        self.x.abs_diff(o.x) <= 2 && self.y.abs_diff(o.y) <= 2 && self.w.abs_diff(o.w) <= 4 && self.h.abs_diff(o.h) <= 4
    }
    /// Tolerates high-DPI border/padding wrappers (up to 8 px per edge, IoU >= 90%)
    /// while preserving distinct structural insets like 32 px titlebars or 40 px taskbars.
    fn near_duplicate(self, o: Self) -> bool {
        if self.nearly_equal(o) {
            return true;
        }
        let dl = self.x.abs_diff(o.x);
        let dt = self.y.abs_diff(o.y);
        let dr = self.right().abs_diff(o.right());
        let db = self.bottom().abs_diff(o.bottom());
        if dl.max(dt).max(dr).max(db) > 8 {
            return false;
        }
        let min_w = self.w.min(o.w).max(0) as u32;
        let min_h = self.h.min(o.h).max(0) as u32;
        if dl.max(dr).saturating_mul(12) > min_w || dt.max(db).saturating_mul(12) > min_h {
            return false;
        }
        let Some(inter) = self.intersect_raw(o) else {
            return false;
        };
        let inter_area = inter.area() as i128;
        let union_area = self.area() as i128 + o.area() as i128 - inter_area;
        union_area > 0 && inter_area * 100 >= union_area * 90
    }
}

/// Splits `r` into up to 4 non-overlapping axis-aligned remainders outside `cut`.
fn subtract_rect(r: SnapRect, cut: SnapRect, out: &mut Vec<SnapRect>) {
    let Some(inter) = r.intersect_raw(cut) else {
        out.push(r);
        return;
    };
    let r_right = r.right();
    let r_bottom = r.bottom();
    let i_right = inter.right();
    let i_bottom = inter.bottom();
    if inter.y > r.y {
        let h = inter.y.saturating_sub(r.y);
        if h > 0 {
            out.push(SnapRect { x: r.x, y: r.y, w: r.w, h });
        }
    }
    if i_bottom < r_bottom {
        let h = r_bottom.saturating_sub(i_bottom);
        if h > 0 {
            out.push(SnapRect { x: r.x, y: i_bottom, w: r.w, h });
        }
    }
    if inter.x > r.x {
        let w = inter.x.saturating_sub(r.x);
        if w > 0 {
            out.push(SnapRect { x: r.x, y: inter.y, w, h: inter.h });
        }
    }
    if i_right < r_right {
        let w = r_right.saturating_sub(i_right);
        if w > 0 {
            out.push(SnapRect { x: i_right, y: inter.y, w, h: inter.h });
        }
    }
}

/// Exact uncovered pixel area of `rect` after subtracting Z-front `occluders`.
fn visible_area(rect: SnapRect, occluders: &[SnapRect]) -> i64 {
    let total = rect.area();
    if total <= 0 {
        return 0;
    }
    if !occluders.iter().any(|&o| rect.intersect_raw(o).is_some()) {
        return total;
    }
    let mut pieces = vec![rect];
    let mut next = Vec::new();
    for &occ in occluders {
        if rect.intersect_raw(occ).is_none() {
            continue;
        }
        next.clear();
        for p in pieces.drain(..) {
            if next.len() >= 64 {
                if !p.intersect_raw(occ).is_some_and(|i| i == p) {
                    next.push(p);
                }
                continue;
            }
            subtract_rect(p, occ, &mut next);
        }
        std::mem::swap(&mut pieces, &mut next);
        if pieces.is_empty() {
            return 0;
        }
    }
    pieces.iter().map(|p| p.area()).sum()
}

fn is_ignored_window_class(cls: &str) -> bool {
    matches!(
        cls,
        "Progman"
            | "WorkerW"
            | "EdgeUiInputTopWndClass"
            | "DummyDWMListenerWindow"
            | "Windows.UI.Core.CoreWindow"
            | "Shell_InputSwitchTopLevelWindow"
            | "ForegroundStaging"
            | "ApplicationManager_DesktopShellWindow"
            | "MultitaskingViewFrame"
            | "Windows.UI.Input.InputSite.WindowClass"
            | "IME"
            | "MSCTFIME UI"
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct UiaTransform {
    src_x: i32,
    src_y: i32,
    dst_x: i32,
    dst_y: i32,
    sx: f64,
    sy: f64,
    identity: bool,
}

impl UiaTransform {
    fn identity() -> Self {
        Self { src_x: 0, src_y: 0, dst_x: 0, dst_y: 0, sx: 1.0, sy: 1.0, identity: true }
    }

    /// Detects mixed-DPI scale or virtual-origin drift between a UIA root rect and the
    /// physical DWM `frame`, while leaving normal DWM shadow borders and client-only roots untouched.
    fn from_root(root_rect: SnapRect, frame: SnapRect) -> Self {
        if root_rect.w < 16 || root_rect.h < 16 || frame.w < 16 || frame.h < 16 {
            return Self::identity();
        }
        let dl = root_rect.x.abs_diff(frame.x);
        let dt = root_rect.y.abs_diff(frame.y);
        let dr = root_rect.right().abs_diff(frame.right());
        let db = root_rect.bottom().abs_diff(frame.bottom());
        let max_edge = dl.max(dt).max(dr).max(db);
        let sx = frame.w as f64 / root_rect.w as f64;
        let sy = frame.h as f64 / root_rect.h as f64;

        // Normal window or DWM invisible resize border (up to 300% DPI).
        if max_edge <= 24 && (sx - 1.0).abs() <= 0.12 && (sy - 1.0).abs() <= 0.12 {
            return Self::identity();
        }
        let dwm_enclosing_border =
            root_rect.x <= frame.x && root_rect.y <= frame.y && root_rect.right() >= frame.right() && root_rect.bottom() >= frame.bottom() && max_edge <= 24 && dl.abs_diff(dr) <= 4;
        if dwm_enclosing_border {
            return Self::identity();
        }

        // Client-only UIA root inset below a titlebar/ribbon.
        if dl <= 16 && dr <= 16 && db <= 16 && root_rect.y >= frame.y && dt <= 80 && (sx - 1.0).abs() <= 0.08 {
            return Self::identity();
        }

        // Uniform mixed-DPI scale mismatch (e.g. 125% / 150% / 200% or inverse 0.5x / 0.67x).
        if (0.35..=3.5).contains(&sx) && (0.35..=3.5).contains(&sy) && (sx / sy - 1.0).abs() <= 0.08 {
            let scale = 0.5 * (sx + sy);
            if (scale - 1.0).abs() >= 0.12 {
                return Self { src_x: root_rect.x, src_y: root_rect.y, dst_x: frame.x, dst_y: frame.y, sx, sy, identity: false };
            }
        }

        // Pure virtual-origin translation mismatch across negative/mixed-DPI monitor boundaries.
        let same_size = (sx - 1.0).abs() <= 0.08 && (sy - 1.0).abs() <= 0.08;
        let shifted_x = dl > 32 && dr > 32 && (root_rect.x < frame.x) == (root_rect.right() < frame.right());
        let shifted_y = dt > 32 && db > 32 && (root_rect.y < frame.y) == (root_rect.bottom() < frame.bottom());
        if same_size && (shifted_x || shifted_y) {
            return Self { src_x: root_rect.x, src_y: root_rect.y, dst_x: frame.x, dst_y: frame.y, sx: 1.0, sy: 1.0, identity: false };
        }

        Self::identity()
    }

    fn apply(self, r: RECT) -> Option<SnapRect> {
        if self.identity {
            return SnapRect::from_rect(r);
        }
        if r.right <= r.left || r.bottom <= r.top {
            return None;
        }
        let l = (self.dst_x as f64 + (r.left as f64 - self.src_x as f64) * self.sx).round();
        let t = (self.dst_y as f64 + (r.top as f64 - self.src_y as f64) * self.sy).round();
        let ri = (self.dst_x as f64 + (r.right as f64 - self.src_x as f64) * self.sx).round();
        let b = (self.dst_y as f64 + (r.bottom as f64 - self.src_y as f64) * self.sy).round();
        if !l.is_finite() || !t.is_finite() || !ri.is_finite() || !b.is_finite() {
            return None;
        }
        let clamp = |v: f64| v.clamp(i32::MIN as f64, i32::MAX as f64) as i32;
        SnapRect::from_rect(RECT { left: clamp(l), top: clamp(t), right: clamp(ri), bottom: clamp(b) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiaDecision {
    Skip,
    RecordLeaf,
    RecordAndDescend,
    PassThrough,
}

fn is_uia_non_container_type(ct: i32) -> bool {
    ct == UIA_SeparatorControlTypeId.0
        || ct == UIA_ThumbControlTypeId.0
        || ct == UIA_TextControlTypeId.0
        || ct == UIA_ImageControlTypeId.0
        || ct == UIA_CheckBoxControlTypeId.0
        || ct == UIA_RadioButtonControlTypeId.0
        || ct == UIA_SliderControlTypeId.0
        || ct == UIA_ProgressBarControlTypeId.0
        || ct == UIA_SpinnerControlTypeId.0
        || ct == UIA_ScrollBarControlTypeId.0
}

fn is_uia_clipping_container(ct: i32) -> bool {
    ct == UIA_DocumentControlTypeId.0
        || ct == UIA_ListControlTypeId.0
        || ct == UIA_TableControlTypeId.0
        || ct == UIA_DataGridControlTypeId.0
        || ct == UIA_TreeControlTypeId.0
        || ct == UIA_WindowControlTypeId.0
}

fn classify_uia_node(ct: i32, sr: SnapRect, parent_rect: SnapRect, frame: SnapRect) -> UiaDecision {
    if ct == UIA_SeparatorControlTypeId.0 || ct == UIA_ThumbControlTypeId.0 {
        return UiaDecision::Skip;
    }
    if ct == UIA_TextControlTypeId.0 {
        if sr.w < 24 || sr.h < 16 || sr.area() < 600 || sr.near_duplicate(frame) {
            return UiaDecision::Skip;
        }
        return UiaDecision::RecordLeaf;
    }
    if ct == UIA_ImageControlTypeId.0
        || ct == UIA_CheckBoxControlTypeId.0
        || ct == UIA_RadioButtonControlTypeId.0
        || ct == UIA_SliderControlTypeId.0
        || ct == UIA_ProgressBarControlTypeId.0
        || ct == UIA_SpinnerControlTypeId.0
        || ct == UIA_ScrollBarControlTypeId.0
    {
        return if sr.near_duplicate(frame) { UiaDecision::Skip } else { UiaDecision::RecordLeaf };
    }
    if ct == UIA_ButtonControlTypeId.0 || ct == UIA_SplitButtonControlTypeId.0 || ct == UIA_HyperlinkControlTypeId.0 || ct == UIA_TabItemControlTypeId.0 || ct == UIA_MenuItemControlTypeId.0 {
        // Compact controls stay atomic so inner text/glyph runs never steal snap from the control;
        // card-sized buttons/links (e.g. thumbnail cards) still descend to expose nested images.
        if sr.w < 140 || sr.h < 80 {
            return if sr.near_duplicate(frame) { UiaDecision::Skip } else { UiaDecision::RecordLeaf };
        }
        return if sr.near_duplicate(parent_rect) || sr.near_duplicate(frame) { UiaDecision::PassThrough } else { UiaDecision::RecordAndDescend };
    }
    if ct == UIA_ListItemControlTypeId.0 || ct == UIA_TreeItemControlTypeId.0 || ct == UIA_DataItemControlTypeId.0 {
        if sr.h < 48 {
            return if sr.near_duplicate(frame) { UiaDecision::Skip } else { UiaDecision::RecordLeaf };
        }
        return if sr.near_duplicate(parent_rect) || sr.near_duplicate(frame) { UiaDecision::PassThrough } else { UiaDecision::RecordAndDescend };
    }
    if sr.near_duplicate(parent_rect) || sr.near_duplicate(frame) {
        UiaDecision::PassThrough
    } else {
        UiaDecision::RecordAndDescend
    }
}

/// Filters Z-ordered UIA seeds to at most `limit` windows that are not completely occluded.
fn select_uia_targets(targets: &[(isize, SnapRect)], limit: usize) -> Vec<(isize, SnapRect)> {
    let mut selected = Vec::with_capacity(limit.min(targets.len()));
    let mut occluders: Vec<SnapRect> = Vec::new();
    for &(h, frame) in targets {
        if frame.w < 16 || frame.h < 16 {
            continue;
        }
        if visible_area(frame, &occluders) == 0 {
            continue;
        }
        occluders.push(frame);
        selected.push((h, frame));
        if selected.len() >= limit {
            break;
        }
    }
    selected
}

fn center_dist_sq(r: SnapRect, (px, py): (i32, i32)) -> i128 {
    let dx = (r.x as i128 * 2 + r.w as i128) - (px as i128 * 2);
    let dy = (r.y as i128 * 2 + r.h as i128) - (py as i128 * 2);
    dx * dx + dy * dy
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
        let mut br = POINT { x: cr.right, y: cr.bottom };
        if !ClientToScreen(h, &mut tl).as_bool() || !ClientToScreen(h, &mut br).as_bool() {
            return None;
        }
        SnapRect::from_rect(RECT { left: tl.x.min(br.x), top: tl.y.min(br.y), right: tl.x.max(br.x), bottom: tl.y.max(br.y) })
    }
}

fn clip_to_ancestors(h: HWND, parent: HWND, mut sr: SnapRect) -> Option<SnapRect> {
    unsafe {
        let mut anc = GetAncestor(h, GA_PARENT);
        for _ in 0..16 {
            if anc.is_invalid() || anc == parent {
                break;
            }
            let mut ar = RECT::default();
            if GetWindowRect(anc, &mut ar).is_ok() {
                let ar = SnapRect::from_rect(ar)?;
                sr = sr.intersect(ar)?;
            }
            anc = GetAncestor(anc, GA_PARENT);
        }
    }
    Some(sr)
}

fn child_rects(parent: HWND, frame: SnapRect) -> Vec<SnapRect> {
    struct Ctx {
        parent: HWND,
        frame: SnapRect,
        visited: usize,
        out: Vec<SnapRect>,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let ctx = &mut *(l.0 as *mut Ctx);
            ctx.visited += 1;
            if ctx.out.len() >= 48 || ctx.visited > 256 {
                return false.into();
            }
            if !IsWindowVisible(h).as_bool() {
                return true.into();
            }
            let ex = WINDOW_EX_STYLE(GetWindowLongW(h, GWL_EXSTYLE) as u32);
            if ex.contains(WS_EX_TRANSPARENT | WS_EX_LAYERED) {
                return true.into();
            }
            if ex.contains(WS_EX_LAYERED) {
                let (mut alpha, mut flags) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                if GetLayeredWindowAttributes(h, None, Some(&mut alpha), Some(&mut flags)).is_ok() && (flags & LWA_ALPHA) != LAYERED_WINDOW_ATTRIBUTES_FLAGS(0) && alpha == 0 {
                    return true.into();
                }
            }
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r).is_ok() {
                if let Some(sr) = SnapRect::from_rect(r).and_then(|s| s.intersect(ctx.frame)).and_then(|s| clip_to_ancestors(h, ctx.parent, s)) {
                    if sr.w >= 12 && sr.h >= 12 && !sr.near_duplicate(ctx.frame) && !ctx.out.iter().any(|e| e.near_duplicate(sr)) {
                        ctx.out.push(sr);
                    }
                }
            }
            true.into()
        }
    }
    let mut ctx = Ctx { parent, frame, visited: 0, out: Vec::new() };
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
    let vscreen = unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        (vw > 0 && vh > 0).then_some(SnapRect { x: vx, y: vy, w: vw, h: vh })
    };
    let mut opaque_occluders: Vec<SnapRect> = Vec::new();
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
            let mut opaque = !ex.contains(WS_EX_LAYERED);
            if ex.contains(WS_EX_LAYERED) {
                let (mut alpha, mut flags) = (255u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
                if GetLayeredWindowAttributes(h, None, Some(&mut alpha), Some(&mut flags)).is_ok() {
                    let has_alpha = (flags & LWA_ALPHA) != LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                    let has_colorkey = (flags & LWA_COLORKEY) != LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                    if has_alpha && alpha == 0 {
                        continue;
                    }
                    opaque = (!has_alpha || alpha == 255) && !has_colorkey;
                }
            }
            let cls = class_name(h);
            if is_ignored_window_class(&cls) {
                continue;
            }
            let Some(frame) = visual_rect(h) else { continue };
            if frame.w < 16 || frame.h < 16 {
                continue;
            }
            let vis_frame = match vscreen {
                Some(vs) => match frame.intersect(vs) {
                    Some(v) if v.w >= 16 && v.h >= 16 => v,
                    _ => continue,
                },
                None => frame,
            };
            if visible_area(vis_frame, &opaque_occluders) == 0 {
                continue;
            }
            let mut controls = Vec::new();
            if let Some(client) = client_rect(h).and_then(|c| c.intersect(frame)) {
                if !client.near_duplicate(frame) {
                    controls.push(client);
                }
            }
            for c in child_rects(h, frame) {
                if !controls.iter().any(|e| e.near_duplicate(c)) {
                    controls.push(c);
                }
            }
            let title = window_title(h);
            let app = process_path(pid).map(|p| file_stem(&p)).unwrap_or_default();
            out.push(WindowTarget { hwnd: id(h), frame, title, app, controls });
            if opaque {
                opaque_occluders.push(vis_frame);
            }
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
    const MAX_CONTENT_DEPTH: u8 = 6;
    const MAX_RAW_DEPTH: u8 = 12;
    const MAX_PER_WIN: usize = 160;
    const MAX_VISITED: usize = 360;
    const MAX_SIBLINGS: usize = 80;
    const BUDGET: Duration = Duration::from_millis(180);

    let visible_targets = select_uia_targets(targets, MAX_WINDOWS);
    if visible_targets.is_empty() || cancel.load(Relaxed) {
        return Vec::new();
    }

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
        if cache.AddProperty(UIA_BoundingRectanglePropertyId).is_err() || cache.AddProperty(UIA_IsOffscreenPropertyId).is_err() || cache.AddProperty(UIA_ControlTypePropertyId).is_err() {
            return Vec::new();
        }
    }

    let mut out = Vec::new();
    for (idx, &(h, frame)) in visible_targets.iter().enumerate() {
        let rem_total = BUDGET.saturating_sub(started.elapsed());
        if cancel.load(Relaxed) || rem_total.is_zero() {
            break;
        }
        let rem_wins = (visible_targets.len() - idx) as u32;
        let win_budget = (rem_total / rem_wins).max(Duration::from_millis(30)).min(rem_total);
        let win_started = Instant::now();

        let Ok(root) = (unsafe { uia.ElementFromHandleBuildCache(hwnd(h), &cache) }) else {
            continue;
        };
        let xform = unsafe { root.CachedBoundingRectangle() }.ok().and_then(SnapRect::from_rect).map_or_else(UiaTransform::identity, |rr| UiaTransform::from_root(rr, frame));

        let mut rects = Vec::new();
        let mut visited = 0usize;
        let mut queue = VecDeque::new();
        queue.push_back((root, frame, frame, 0u8, 0u8));
        while let Some((el, clip, parent_rect, content_depth, raw_depth)) = queue.pop_front() {
            if cancel.load(Relaxed) || started.elapsed() >= BUDGET || win_started.elapsed() >= win_budget || rects.len() >= MAX_PER_WIN || visited >= MAX_VISITED {
                break;
            }
            if content_depth >= MAX_CONTENT_DEPTH || raw_depth >= MAX_RAW_DEPTH {
                continue;
            }
            let mut child = unsafe { walker.GetFirstChildElementBuildCache(&el, &cache) }.ok();
            let mut siblings = 0usize;
            while let Some(cur) = child {
                siblings += 1;
                visited += 1;
                if cancel.load(Relaxed) || started.elapsed() >= BUDGET || win_started.elapsed() >= win_budget || rects.len() >= MAX_PER_WIN || visited > MAX_VISITED || siblings > MAX_SIBLINGS {
                    break;
                }
                let offscreen = unsafe { cur.CachedIsOffscreen() }.map(|b| b.as_bool()).unwrap_or(false);
                if !offscreen {
                    let ct = unsafe { cur.CachedControlType() }.map(|c| c.0).unwrap_or(0);
                    if let Ok(r) = unsafe { cur.CachedBoundingRectangle() } {
                        if r.left == r.right && r.top == r.bottom {
                            // Zero-rect layout wrappers (e.g. Electron/WPF/WinUI Pane/Group) often contain visible controls.
                            if !is_uia_non_container_type(ct) && raw_depth + 1 < MAX_RAW_DEPTH {
                                queue.push_back((cur.clone(), clip, parent_rect, content_depth, raw_depth + 1));
                            }
                        } else if let Some(sr) = xform.apply(r).and_then(|s| s.intersect(clip)) {
                            if sr.w >= 12 && sr.h >= 12 {
                                let decision = classify_uia_node(ct, sr, parent_rect, frame);
                                match decision {
                                    UiaDecision::Skip => {}
                                    UiaDecision::RecordLeaf => {
                                        if !rects.iter().any(|e: &SnapRect| e.near_duplicate(sr)) {
                                            rects.push(sr);
                                        }
                                    }
                                    UiaDecision::RecordAndDescend => {
                                        if !rects.iter().any(|e: &SnapRect| e.near_duplicate(sr)) {
                                            rects.push(sr);
                                        }
                                        if content_depth + 1 < MAX_CONTENT_DEPTH && raw_depth + 1 < MAX_RAW_DEPTH {
                                            let next_clip = if is_uia_clipping_container(ct) { sr } else { clip };
                                            queue.push_back((cur.clone(), next_clip, sr, content_depth + 1, raw_depth + 1));
                                        }
                                    }
                                    UiaDecision::PassThrough => {
                                        if raw_depth + 1 < MAX_RAW_DEPTH {
                                            let next_clip = if is_uia_clipping_container(ct) { sr } else { clip };
                                            queue.push_back((cur.clone(), next_clip, sr, content_depth, raw_depth + 1));
                                        }
                                    }
                                }
                            }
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
    let mut controls: Vec<SnapRect> = Vec::new();
    let mut win_vis: Option<SnapRect> = None;
    if let Some((win_idx, win)) = targets.iter().enumerate().find(|(_, w)| w.frame.intersect(monitor).is_some_and(|r| r.contains(point))) {
        let wv = win.frame.intersect(monitor).unwrap();
        let occluders: Vec<SnapRect> = targets[..win_idx].iter().filter_map(|t| t.frame.intersect(monitor)?.intersect_raw(wv)).collect();
        for &c in &win.controls {
            let Some(vis) = c.intersect(wv).filter(|r| r.contains(point) && r.w >= 10 && r.h >= 10 && !r.near_duplicate(wv) && !r.nearly_equal(monitor)) else {
                continue;
            };
            if !occluders.is_empty() {
                let total = vis.area();
                let unoccluded = visible_area(vis, &occluders);
                if total > 0 && (total - unoccluded) * 10 >= total {
                    continue;
                }
            }
            controls.push(vis);
        }
        win_vis = Some(wv);
    }

    controls.sort_by_key(|&r| (r.area(), center_dist_sq(r, point), r.x, r.y, r.w, r.h));
    let mut dedup: Vec<SnapRect> = Vec::with_capacity(controls.len() + 2);
    for r in controls {
        if !dedup.iter().any(|existing| existing.near_duplicate(r)) {
            dedup.push(r);
        }
    }
    if let Some(wv) = win_vis {
        if !wv.nearly_equal(monitor) {
            dedup.push(wv);
        }
    }
    dedup.push(monitor);
    dedup
}

/// Identifies the most relevant source window label (`App · Title` or `App`) for a captured screen region.
pub fn source_for_area(targets: &[WindowTarget], area: SnapRect) -> Option<String> {
    if area.w <= 0 || area.h <= 0 {
        return None;
    }
    let center = (area.x.saturating_add(area.w / 2), area.y.saturating_add(area.h / 2));
    let hit = targets.iter().find(|w| w.frame.contains(center)).or_else(|| {
        let mut prior: Vec<SnapRect> = Vec::new();
        let mut best: Option<(i64, &WindowTarget)> = None;
        for w in targets {
            if let Some(inter) = w.frame.intersect(area) {
                let vis = visible_area(inter, &prior);
                if vis > 0 && best.is_none_or(|(best_area, _)| vis > best_area) {
                    best = Some((vis, w));
                }
                prior.push(inter);
            }
        }
        best.map(|(_, w)| w)
    })?;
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

    #[test]
    fn hit_stack_drops_occluded_background_controls_but_keeps_exposed_and_grazed_ones() {
        let mon = r(0, 0, 1920, 1080);
        let front_a = WindowTarget { hwnd: 1, frame: r(100, 100, 800, 600), title: "FrontA".into(), app: "A".into(), controls: vec![] };
        let front_b = WindowTarget { hwnd: 2, frame: r(960, 320, 300, 300), title: "FrontB".into(), app: "B".into(), controls: vec![] };
        let back = WindowTarget {
            hwnd: 3,
            frame: r(0, 0, 1400, 900),
            title: "Back".into(),
            app: "Browser".into(),
            controls: vec![
                r(50, 150, 1050, 400), // heavily occluded by front_a -> must drop
                r(850, 180, 180, 40),  // 28% occluded by front_a at (1000, 200) -> must drop
                r(898, 170, 200, 100), // 2px border graze (1% occluded) -> keep
                r(950, 180, 120, 40),  // fully exposed -> keep
                r(820, 300, 420, 200), // jointly occluded by front_a + front_b -> must drop
            ],
        };
        let targets = [front_a, front_b, back];

        let stack = hit_stack(&targets, (1000, 200), mon);
        assert_eq!(stack, vec![r(950, 180, 120, 40), r(898, 170, 200, 100), r(0, 0, 1400, 900), mon]);

        let stack_joint = hit_stack(&targets, (930, 400), mon);
        assert_eq!(stack_joint, vec![r(0, 0, 1400, 900), mon]);
    }

    #[test]
    fn select_uia_targets_skips_fully_occluded_windows_including_combined_cover() {
        let seeds = [
            (1, r(0, 0, 960, 1080)),      // left half of primary
            (2, r(960, 0, 960, 1080)),    // right half of primary
            (3, r(0, 0, 1920, 1080)),     // 100% covered by 1 + 2 -> skip
            (4, r(100, 100, 400, 300)),   // 100% covered by 1 -> skip
            (5, r(-1920, 0, 1920, 1080)), // visible on negative-X monitor -> keep
        ];
        let picked = select_uia_targets(&seeds, 3);
        assert_eq!(picked, vec![(1, r(0, 0, 960, 1080)), (2, r(960, 0, 960, 1080)), (5, r(-1920, 0, 1920, 1080))]);
    }

    #[test]
    fn near_duplicate_deduplicates_high_dpi_wrappers_without_merging_titlebar_or_taskbar() {
        let mon = r(0, 0, 1920, 1080);
        let win = WindowTarget {
            hwnd: 10,
            frame: r(0, 0, 1920, 1040), // maximized above 40px taskbar
            title: "Browser".into(),
            app: "Edge".into(),
            controls: vec![
                r(6, 6, 1908, 1028),   // 6px high-DPI wrapper around window -> dedup with win_vis
                r(0, 32, 1920, 1008),  // client area below 32px titlebar -> keep distinct
                r(100, 100, 400, 300), // actual image
                r(96, 96, 408, 308),   // 4px padded wrapper -> dedup with image
                r(94, 94, 412, 312),   // 6px padded wrapper -> dedup with image
                r(84, 84, 432, 332),   // distinct outer card (16px inset) -> keep
                r(80, 80, 440, 340),   // 4px wrapper around outer card -> dedup with outer card
            ],
        };
        let stack = hit_stack(&[win], (250, 200), mon);
        assert_eq!(stack, vec![r(100, 100, 400, 300), r(84, 84, 432, 332), r(0, 32, 1920, 1008), r(0, 0, 1920, 1040), mon,]);

        // Fullscreen window within 2px of monitor collapses cleanly to exact monitor bounds.
        let fs = WindowTarget { hwnd: 11, frame: r(1, 1, 1918, 1078), title: "Player".into(), app: "mpv".into(), controls: vec![r(200, 200, 640, 360)] };
        assert_eq!(hit_stack(&[fs], (400, 300), mon), vec![r(200, 200, 640, 360), mon]);
    }

    #[test]
    fn hit_stack_breaks_equal_area_ties_deterministically_toward_pointer() {
        let mon = r(0, 0, 1920, 1080);
        let centered = r(150, 150, 100, 100); // center (200, 200), area 10_000
        let strip = r(100, 195, 1000, 10); // center (600, 200), area 10_000
        let w1 = WindowTarget { hwnd: 1, frame: r(50, 50, 1200, 800), title: "A".into(), app: "A".into(), controls: vec![strip, centered] };
        let w2 = WindowTarget { hwnd: 1, frame: r(50, 50, 1200, 800), title: "A".into(), app: "A".into(), controls: vec![centered, strip] };
        let s1 = hit_stack(&[w1], (200, 200), mon);
        let s2 = hit_stack(&[w2], (200, 200), mon);
        assert_eq!(s1, s2);
        assert_eq!(s1[0], centered);
    }

    #[test]
    fn uia_transform_remaps_mixed_dpi_and_negative_origin_without_distorting_normal_windows() {
        // 150% DPI negative-X monitor, DPI-unaware app reporting 100% logical coords.
        let frame_neg = r(-2500, 150, 1200, 900);
        let logical_root = r(-1667, 100, 800, 600);
        let xf = UiaTransform::from_root(logical_root, frame_neg);
        assert!(!xf.identity);
        let mapped = xf.apply(RECT { left: -1567, top: 150, right: -1367, bottom: 190 });
        assert_eq!(mapped, Some(r(-2350, 225, 300, 60)));

        // 100% secondary monitor to the right of 200% primary (inverse 0.5x scaling).
        let frame_right = r(2560, 100, 800, 600);
        let scaled_root = r(5120, 200, 1600, 1200);
        let xf_down = UiaTransform::from_root(scaled_root, frame_right);
        assert!(!xf_down.identity);
        assert_eq!(xf_down.apply(RECT { left: 5320, top: 300, right: 5720, bottom: 380 }), Some(r(2660, 150, 200, 40)));

        // Pure negative-origin translation shift (same size, shifted X/Y origin).
        let frame_shift = r(-1920, -1080, 1200, 800);
        let root_shift = r(-1280, -720, 1200, 800);
        let xf_shift = UiaTransform::from_root(root_shift, frame_shift);
        assert!(!xf_shift.identity);
        assert_eq!(xf_shift.apply(RECT { left: -1180, top: -670, right: -980, bottom: -620 }), Some(r(-1820, -1030, 200, 50)));

        // Normal window with symmetric DWM invisible shadow borders (100% 7px and 250% 20px) stays identity.
        assert!(UiaTransform::from_root(r(93, 100, 814, 607), r(100, 100, 800, 600)).identity);
        assert!(UiaTransform::from_root(r(80, 100, 1640, 1020), r(100, 100, 1600, 1000)).identity);

        // Client-only UIA root below a 36px titlebar stays identity (never stretched over titlebar).
        assert!(UiaTransform::from_root(r(100, 136, 1200, 764), r(100, 100, 1200, 800)).identity);
    }

    #[test]
    fn classify_uia_node_preserves_images_cards_and_blocks_while_filtering_noise() {
        let frame = r(0, 0, 1920, 1040);
        let parent = r(200, 88, 1400, 952);

        assert_eq!(classify_uia_node(UIA_ImageControlTypeId.0, r(240, 120, 400, 300), parent, frame), UiaDecision::RecordLeaf);
        assert_eq!(classify_uia_node(UIA_ButtonControlTypeId.0, r(240, 120, 96, 32), parent, frame), UiaDecision::RecordLeaf);
        assert_eq!(classify_uia_node(UIA_TabItemControlTypeId.0, r(10, 8, 180, 34), parent, frame), UiaDecision::RecordLeaf);
        assert_eq!(classify_uia_node(UIA_HyperlinkControlTypeId.0, r(240, 120, 320, 220), parent, frame), UiaDecision::RecordAndDescend);
        assert_eq!(classify_uia_node(UIA_ListItemControlTypeId.0, r(220, 120, 500, 32), parent, frame), UiaDecision::RecordLeaf);
        assert_eq!(classify_uia_node(UIA_ListItemControlTypeId.0, r(220, 120, 500, 120), parent, frame), UiaDecision::RecordAndDescend);
        assert_eq!(classify_uia_node(UIA_SeparatorControlTypeId.0, r(220, 120, 500, 14), parent, frame), UiaDecision::Skip);
        assert_eq!(classify_uia_node(UIA_ThumbControlTypeId.0, r(1900, 120, 16, 80), parent, frame), UiaDecision::Skip);
        assert_eq!(classify_uia_node(UIA_TextControlTypeId.0, r(240, 120, 20, 14), parent, frame), UiaDecision::Skip);
        assert_eq!(classify_uia_node(UIA_TextControlTypeId.0, r(240, 120, 320, 48), parent, frame), UiaDecision::RecordLeaf);
        assert_eq!(classify_uia_node(UIA_PaneControlTypeId.0, r(202, 90, 1396, 948), parent, frame), UiaDecision::PassThrough);
    }

    #[test]
    fn negative_and_extreme_coords_never_overflow_and_source_respects_occlusion() {
        let extreme_left = r(i32::MIN, i32::MIN, 100, 100);
        let extreme_right = r(i32::MAX - 100, i32::MAX - 100, 100, 100);
        assert_eq!(extreme_left.intersect(extreme_right), None);
        assert!(!extreme_left.near_duplicate(extreme_right));

        // Center lands on bare desktop (negative coordinates); front covers most of back inside area.
        let targets = [
            WindowTarget { hwnd: 1, frame: r(-800, 0, 300, 400), title: "Front".into(), app: "AppA".into(), controls: vec![] },
            WindowTarget { hwnd: 2, frame: r(-800, 0, 360, 400), title: "Back".into(), app: "AppB".into(), controls: vec![] },
        ];
        // Area spans x=[-800, 0], center=(-400, 200) is on bare desktop outside both windows.
        // Front visible overlap = 300*400 = 120_000; Back visible overlap = 60*400 = 24_000 (even though raw is 144_000).
        assert_eq!(source_for_area(&targets, r(-800, 0, 800, 400)).as_deref(), Some("AppA · Front"));
    }
}
