//! Pin geometry, cursor-anchored zoom, aspect-locked corner resize, 1:1 reset, opacity,
//! soft multi-monitor + peer-pin edge snapping, and gap-escape clamping.
use super::*;
use std::time::{Duration, Instant};

const MIN_SCALE: f32 = 0.15;
const MAX_SCALE: f32 = 4.0;
const ZOOM_STEP: f32 = 1.12;
const MIN_OPACITY: f32 = 0.20;
const OPACITY_STEP: f32 = 0.10;
const SNAP_LOCK: f32 = 8.0;
const SNAP_RANGE: f32 = 20.0;
const MIN_DIM: i32 = 2;
const MAX_DIM: i32 = 16384;
const MAX_PIXELS: i64 = 32_000_000;
const WHEEL_UNIT: f32 = 120.0;
const CORNER_HIT: i32 = 12;
const HUD_TTL: Duration = Duration::from_millis(750);

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PinGrab {
    Move { offset: Point, monitors: Vec<Monitor>, peers: Vec<Area> },
    Resize { corner: (i32, i32), anchor: Point, offset: Point },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PinState {
    pub(super) rect: Area,
    pub(super) orig: (i32, i32),
    pub(super) scale: f32,
    pub(super) opacity: f32,
    pub(super) grab: Option<PinGrab>,
    pub(super) hud: Option<(String, Instant)>,
}

impl PinState {
    pub(super) fn new(rect: Area, orig_w: u32, orig_h: u32) -> Self {
        let orig = (orig_w.max(MIN_DIM as u32) as i32, orig_h.max(MIN_DIM as u32) as i32);
        let scale = (rect.w as f32 / orig.0 as f32).clamp(MIN_SCALE, max_scale_for(orig.0, orig.1));
        Self { rect, orig, scale, opacity: 1.0, grab: None, hud: None }
    }

    pub(super) fn alpha(&self) -> u8 {
        (self.opacity * 255.0).round().clamp(1.0, 255.0) as u8
    }

    /// Detects whether a client-relative point lies in one of the 4 aspect-locked corner resize handles.
    pub(super) fn corner_at(&self, client_pt: Point) -> Option<(i32, i32)> {
        let hit_x = CORNER_HIT.min(self.rect.w / 4);
        let hit_y = CORNER_HIT.min(self.rect.h / 4);
        if hit_x < 4 || hit_y < 4 {
            return None;
        }
        let cx = if client_pt.0 <= hit_x {
            -1
        } else if client_pt.0 >= self.rect.w - hit_x {
            1
        } else {
            return None;
        };
        let cy = if client_pt.1 <= hit_y {
            -1
        } else if client_pt.1 >= self.rect.h - hit_y {
            1
        } else {
            return None;
        };
        Some((cx, cy))
    }

    #[cfg(test)]
    pub(super) fn begin_drag(&mut self, client_pt: Point, monitors: Vec<Monitor>) {
        self.grab = Some(PinGrab::Move { offset: client_pt, monitors, peers: vec![] });
    }

    pub(super) fn begin_drag_with_peers(&mut self, client_pt: Point, monitors: Vec<Monitor>, peers: Vec<Area>) {
        if let Some((cx, cy)) = self.corner_at(client_pt) {
            let anchor = (if cx > 0 { self.rect.x } else { self.rect.x + self.rect.w }, if cy > 0 { self.rect.y } else { self.rect.y + self.rect.h });
            // Preserve click offset from the true corner edge so resizing begins with zero jump.
            let offset = (if cx > 0 { self.rect.w - client_pt.0 } else { -client_pt.0 }, if cy > 0 { self.rect.h - client_pt.1 } else { -client_pt.1 });
            self.grab = Some(PinGrab::Resize { corner: (cx, cy), anchor, offset });
        } else {
            self.grab = Some(PinGrab::Move { offset: client_pt, monitors, peers });
        }
    }

    pub(super) fn end_drag(&mut self) -> bool {
        self.grab.take().is_some()
    }

    pub(super) fn drag_to(&mut self, cursor: Point) -> bool {
        let Some(grab) = self.grab.clone() else { return false };
        match grab {
            PinGrab::Move { offset, monitors, peers } => {
                let raw = Area { x: cursor.0 - offset.0, y: cursor.1 - offset.1, w: self.rect.w, h: self.rect.h };
                let next = snap_rect_with_peers(raw, &monitors, &peers);
                if next == self.rect {
                    return false;
                }
                self.rect = next;
                true
            }
            PinGrab::Resize { corner: (cx, cy), anchor, offset } => {
                let edge_x = cursor.0 + offset.0;
                let edge_y = cursor.1 + offset.1;
                let dx = ((edge_x - anchor.0) * cx).max(MIN_DIM) as f64;
                let dy = ((edge_y - anchor.1) * cy).max(MIN_DIM) as f64;
                let sx = dx / self.orig.0 as f64;
                let sy = dy / self.orig.1 as f64;
                let max_scale = max_scale_for(self.orig.0, self.orig.1);
                let next_scale = (sx.max(sy) as f32).clamp(MIN_SCALE, max_scale);
                let (mut w, mut h) =
                    (((self.orig.0 as f64 * next_scale as f64).round() as i32).clamp(MIN_DIM, MAX_DIM), ((self.orig.1 as f64 * next_scale as f64).round() as i32).clamp(MIN_DIM, MAX_DIM));
                if w as i64 * h as i64 > MAX_PIXELS {
                    w = ((self.orig.0 as f64 * next_scale as f64).floor() as i32).clamp(MIN_DIM, MAX_DIM);
                    h = ((self.orig.1 as f64 * next_scale as f64).floor() as i32).clamp(MIN_DIM, MAX_DIM);
                }
                if w as i64 * h as i64 > MAX_PIXELS {
                    return false;
                }
                let x = if cx > 0 { anchor.0 } else { anchor.0 - w };
                let y = if cy > 0 { anchor.1 } else { anchor.1 - h };
                let next_rect = Area { x, y, w, h };
                if next_rect == self.rect {
                    return false;
                }
                self.scale = next_scale;
                self.rect = next_rect;
                self.show_hud(format!("{}%", (next_scale * 100.0).round() as i32));
                true
            }
        }
    }

    pub(super) fn zoom(&mut self, delta: i16, at: Point) -> bool {
        if delta == 0 || self.rect.w <= 0 || self.rect.h <= 0 {
            return false;
        }
        let steps = (delta as f32 / WHEEL_UNIT).clamp(-64.0, 64.0);
        let max_scale = max_scale_for(self.orig.0, self.orig.1);
        let next_scale = (self.scale * ZOOM_STEP.powf(steps)).clamp(MIN_SCALE, max_scale);
        let (mut w, mut h) = (((self.orig.0 as f64 * next_scale as f64).round() as i32).clamp(MIN_DIM, MAX_DIM), ((self.orig.1 as f64 * next_scale as f64).round() as i32).clamp(MIN_DIM, MAX_DIM));
        if w as i64 * h as i64 > MAX_PIXELS {
            w = ((self.orig.0 as f64 * next_scale as f64).floor() as i32).clamp(MIN_DIM, MAX_DIM);
            h = ((self.orig.1 as f64 * next_scale as f64).floor() as i32).clamp(MIN_DIM, MAX_DIM);
        }
        if w as i64 * h as i64 > MAX_PIXELS {
            return false;
        }
        let next_rect = anchor_rect(self.rect, w, h, at);
        if next_rect == self.rect {
            return false;
        }
        self.scale = next_scale;
        self.rect = next_rect;
        self.show_hud(format!("{}%", (next_scale * 100.0).round() as i32));
        if let Some(PinGrab::Move { offset, .. }) = &mut self.grab {
            *offset = (at.0 - next_rect.x, at.1 - next_rect.y);
        }
        true
    }

    pub(super) fn reset_zoom(&mut self, client_pt: Point) -> bool {
        let (w, h) = self.orig;
        let at = (self.rect.x + client_pt.0, self.rect.y + client_pt.1);
        let next_rect = anchor_rect(self.rect, w, h, at);
        let changed = next_rect != self.rect;
        self.scale = 1.0;
        self.rect = next_rect;
        if changed {
            self.show_hud("100%".into());
        }
        changed
    }

    pub(super) fn adjust_opacity(&mut self, delta: i16) -> Option<u8> {
        if delta == 0 {
            return None;
        }
        let old = self.alpha();
        let steps = (delta as f32 / WHEEL_UNIT).clamp(-64.0, 64.0);
        self.opacity = (self.opacity + steps * OPACITY_STEP).clamp(MIN_OPACITY, 1.0);
        let next = self.alpha();
        if next != old {
            self.show_hud(format!("α {}%", (self.opacity * 100.0).round() as i32));
            Some(next)
        } else {
            None
        }
    }

    /// Ensures the pin retains a grabbable overlap with at least one monitor (never lost in a staggered gap or unplugged monitor).
    pub(super) fn clamp_to_monitors(&mut self, monitors: &[Monitor]) -> bool {
        if monitors.is_empty() {
            return false;
        }
        let min_vis_w = self.rect.w.min(48);
        let min_vis_h = self.rect.h.min(48);
        let visible = monitors.iter().any(|m| {
            let ox = (self.rect.x + self.rect.w).min(m.x + m.w) - self.rect.x.max(m.x);
            let oy = (self.rect.y + self.rect.h).min(m.y + m.h) - self.rect.y.max(m.y);
            ox >= min_vis_w && oy >= min_vis_h
        });
        if visible {
            return false;
        }
        let cx = self.rect.x as i64 + self.rect.w as i64 / 2;
        let cy = self.rect.y as i64 + self.rect.h as i64 / 2;
        let target = monitors
            .iter()
            .min_by_key(|m| {
                let nx = cx.clamp(m.x as i64, (m.x + m.w) as i64);
                let ny = cy.clamp(m.y as i64, (m.y + m.h) as i64);
                (cx - nx).pow(2) + (cy - ny).pow(2)
            })
            .unwrap();
        let max_x = target.x + target.w - min_vis_w;
        let min_x = target.x - self.rect.w + min_vis_w;
        let max_y = target.y + target.h - min_vis_h;
        let min_y = target.y - self.rect.h + min_vis_h;
        let next = Area { x: self.rect.x.clamp(min_x.min(max_x), max_x), y: self.rect.y.clamp(min_y.min(max_y), max_y), ..self.rect };
        if next == self.rect {
            return false;
        }
        self.rect = next;
        true
    }

    pub(super) fn show_hud(&mut self, label: String) {
        self.hud = Some((label, Instant::now() + HUD_TTL));
    }

    pub(super) fn hud_label(&self, now: Instant) -> Option<&str> {
        self.hud.as_ref().filter(|(_, until)| *until > now).map(|(s, _)| s.as_str())
    }

    pub(super) fn clear_expired_hud(&mut self, now: Instant) -> bool {
        if self.hud.as_ref().is_some_and(|(_, until)| *until <= now) {
            self.hud = None;
            true
        } else {
            false
        }
    }
}

/// Centers a newly pinned image on `m`, auto-fitting to 85% of the monitor if oversized.
pub(super) fn fit_on_monitor(orig_w: u32, orig_h: u32, m: &Monitor) -> Area {
    let (ow, oh) = (orig_w.max(MIN_DIM as u32) as f64, orig_h.max(MIN_DIM as u32) as f64);
    let max_w = (m.w as f64 * 0.85).max(MIN_DIM as f64);
    let max_h = (m.h as f64 * 0.85).max(MIN_DIM as f64);
    let k = (max_w / ow).min(max_h / oh).min(1.0);
    let w = (ow * k).round().max(MIN_DIM as f64) as i32;
    let h = (oh * k).round().max(MIN_DIM as f64) as i32;
    Area { x: m.x + (m.w - w) / 2, y: m.y + (m.h - h) / 2, w, h }
}

fn max_scale_for(orig_w: i32, orig_h: i32) -> f32 {
    let (w, h) = (orig_w.max(1) as f64, orig_h.max(1) as f64);
    let by_w = MAX_DIM as f64 / w;
    let by_h = MAX_DIM as f64 / h;
    let by_area = (MAX_PIXELS as f64 / (w * h)).sqrt();
    (by_w.min(by_h).min(by_area) as f32).clamp(MIN_SCALE, MAX_SCALE)
}

fn anchor_rect(rect: Area, w: i32, h: i32, at: Point) -> Area {
    let rx = ((at.0 - rect.x) as f64 / rect.w.max(1) as f64).clamp(0.0, 1.0);
    let ry = ((at.1 - rect.y) as f64 / rect.h.max(1) as f64).clamp(0.0, 1.0);
    let x = (at.0 as f64 - rx * w as f64).round() as i32;
    let y = (at.1 as f64 - ry * h as f64).round() as i32;
    Area { x, y, w, h }
}

// Inner lock snaps flush to the edge; outer band eases smoothly via cubic smoothstep so there is no sudden jump.
fn soft_offset(dist: i64, lock: i64, range: i64) -> i64 {
    let ad = dist.abs();
    if ad <= lock {
        0
    } else if ad >= range {
        dist
    } else {
        let t = (ad - lock) as f64 / (range - lock) as f64;
        let smooth = t * t * (3.0 - 2.0 * t);
        let mag = (ad as f64 * smooth).round() as i64;
        if dist < 0 {
            -mag
        } else {
            mag
        }
    }
}

#[cfg(test)]
pub(super) fn snap_rect(raw: Area, monitors: &[Monitor]) -> Area {
    snap_rect_with_peers(raw, monitors, &[])
}

pub(super) fn snap_rect_with_peers(raw: Area, monitors: &[Monitor], peers: &[Area]) -> Area {
    let (rx0, ry0) = (raw.x as i64, raw.y as i64);
    let (rx1, ry1) = (rx0 + raw.w as i64, ry0 + raw.h as i64);
    let mut best_x: Option<(i64, i64, i64, i64)> = None;
    let mut best_y: Option<(i64, i64, i64, i64)> = None;
    let consider = |best: &mut Option<(i64, i64, i64, i64)>, dist: i64, lock: i64, range: i64| {
        let ad = dist.abs();
        if ad < range && best.is_none_or(|(best_ad, ..)| ad < best_ad) {
            *best = Some((ad, dist, lock, range));
        }
    };
    let mut peer_scale = 1.0_f32;
    for m in monitors {
        if m.w <= 0 || m.h <= 0 {
            continue;
        }
        let s = if m.scale.is_finite() { m.scale.clamp(0.5, 4.0) } else { 1.0 };
        let lock = (SNAP_LOCK * s).round().max(1.0) as i64;
        let range = ((SNAP_RANGE * s).round() as i64).max(lock + 1);
        let (mx0, my0) = (m.x as i64, m.y as i64);
        let (mx1, my1) = (mx0 + m.w as i64, my0 + m.h as i64);
        if rx0 + raw.w as i64 / 2 >= mx0 && rx0 + raw.w as i64 / 2 < mx1 && ry0 + raw.h as i64 / 2 >= my0 && ry0 + raw.h as i64 / 2 < my1 {
            peer_scale = s;
        }
        if ry0 < my1 + range && ry1 > my0 - range {
            consider(&mut best_x, rx0 - mx0, lock, range);
            consider(&mut best_x, rx1 - mx1, lock, range);
        }
        if rx0 < mx1 + range && rx1 > mx0 - range {
            consider(&mut best_y, ry0 - my0, lock, range);
            consider(&mut best_y, ry1 - my1, lock, range);
        }
    }
    let p_lock = (SNAP_LOCK * 0.75 * peer_scale).round().max(1.0) as i64;
    let p_range = ((SNAP_RANGE * 0.75 * peer_scale).round() as i64).max(p_lock + 1);
    for peer in peers {
        let (px0, py0) = (peer.x as i64, peer.y as i64);
        let (px1, py1) = (px0 + peer.w as i64, py0 + peer.h as i64);
        if ry0 < py1 + p_range && ry1 > py0 - p_range {
            consider(&mut best_x, rx0 - px1, p_lock, p_range);
            consider(&mut best_x, rx1 - px0, p_lock, p_range);
            consider(&mut best_x, rx0 - px0, p_lock, p_range);
            consider(&mut best_x, rx1 - px1, p_lock, p_range);
        }
        if rx0 < px1 + p_range && rx1 > px0 - p_range {
            consider(&mut best_y, ry0 - py1, p_lock, p_range);
            consider(&mut best_y, ry1 - py0, p_lock, p_range);
            consider(&mut best_y, ry0 - py0, p_lock, p_range);
            consider(&mut best_y, ry1 - py1, p_lock, p_range);
        }
    }
    let x = match best_x {
        Some((_, dist, lock, range)) => (rx0 - dist + soft_offset(dist, lock, range)) as i32,
        None => raw.x,
    };
    let y = match best_y {
        Some((_, dist, lock, range)) => (ry0 - dist + soft_offset(dist, lock, range)) as i32,
        None => raw.y,
    };
    Area { x, y, ..raw }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dual_monitors() -> Vec<Monitor> {
        vec![
            Monitor { id: 1, name: "main".into(), x: 0, y: 0, w: 1920, h: 1080, scale: 1.5, primary: true },
            Monitor { id: 2, name: "left".into(), x: -1920, y: -200, w: 1920, h: 1080, scale: 1.0, primary: false },
        ]
    }

    #[test]
    fn wheel_zoom_anchors_cursor_across_negative_coords_and_roundtrips() {
        let orig = Area { x: -1200, y: -400, w: 400, h: 200 };
        let mut pin = PinState::new(orig, 400, 200);

        // Zero delta is a no-op.
        assert!(!pin.zoom(0, (-1000, -300)));
        assert_eq!(pin.rect, orig);

        // Zoom in around center on a negative-origin monitor.
        let center = (-1000, -300);
        assert!(pin.zoom(120, center));
        assert_eq!((pin.rect.w, pin.rect.h), (448, 224));
        assert_eq!((pin.rect.x + pin.rect.w / 2, pin.rect.y + pin.rect.h / 2), center);

        // Zooming back out 1 notch returns to exact original geometry.
        assert!(pin.zoom(-120, center));
        assert_eq!(pin.rect, orig);

        // Fractional high-resolution touchpad ticks sum smoothly to one full notch.
        for _ in 0..4 {
            pin.zoom(30, (-1200, -400));
        }
        assert_eq!(pin.rect, Area { x: -1200, y: -400, w: 448, h: 224 });

        // Top-left anchor stays pinned at (-1200, -400); bottom-right anchor stays pinned.
        let br = (pin.rect.x + pin.rect.w, pin.rect.y + pin.rect.h);
        assert!(pin.zoom(120, br));
        assert_eq!((pin.rect.x + pin.rect.w, pin.rect.y + pin.rect.h), br);
    }

    #[test]
    fn wheel_zoom_respects_bounds_small_images_and_active_drag() {
        // Small images must never get stuck at minimum 2px when zooming out then back in.
        let mut small = PinState::new(Area { x: 100, y: 100, w: 10, h: 4 }, 10, 4);
        for _ in 0..30 {
            small.zoom(-120, (105, 102));
        }
        assert!(small.rect.w >= MIN_DIM && small.rect.h >= MIN_DIM);
        for _ in 0..30 {
            small.zoom(120, (105, 102));
        }
        assert!(small.rect.w > 10 && small.rect.h > 4);

        // Huge 4K image caps cleanly at MAX_PIXELS without exceeding pixel or dimension limits.
        let mut huge = PinState::new(Area { x: 0, y: 0, w: 3840, h: 2160 }, 3840, 2160);
        for _ in 0..30 {
            huge.zoom(120, (1920, 1080));
        }
        assert!(huge.rect.w <= MAX_DIM && huge.rect.h <= MAX_DIM);
        assert!(huge.rect.w as i64 * huge.rect.h as i64 <= MAX_PIXELS);
        assert!(huge.rect.w > 3840);

        // Zooming while dragging updates grab offset so the next move has zero jump.
        let mut dragged = PinState::new(Area { x: 200, y: 200, w: 200, h: 100 }, 200, 100);
        dragged.begin_drag((50, 25), vec![]);
        assert!(dragged.zoom(240, (250, 225)));
        let after_zoom = dragged.rect;
        assert!(!dragged.drag_to((250, 225)));
        assert_eq!(dragged.rect, after_zoom);
        assert!(dragged.drag_to((260, 235)));
        assert_eq!((dragged.rect.x, dragged.rect.y), (after_zoom.x + 10, after_zoom.y + 10));
    }

    #[test]
    fn double_click_resets_to_exact_one_to_one_around_pointer_and_keeps_opacity() {
        let mut pin = PinState::new(Area { x: -800, y: -300, w: 300, h: 200 }, 300, 200);
        // Already 1:1 is a no-op.
        assert!(!pin.reset_zoom((150, 100)));
        assert_eq!(pin.rect, Area { x: -800, y: -300, w: 300, h: 200 });

        // Change opacity and zoom in.
        assert_eq!(pin.adjust_opacity(-240), Some(204));
        assert!(pin.zoom(600, (-650, -200)));
        assert_ne!((pin.rect.w, pin.rect.h), (300, 200));

        // Double-clicking center restores exact 1:1 size centered on the click and keeps opacity.
        let click = (pin.rect.w / 2, pin.rect.h / 2);
        let screen_anchor = (pin.rect.x + click.0, pin.rect.y + click.1);
        assert!(pin.reset_zoom(click));
        assert_eq!(pin.scale, 1.0);
        assert_eq!((pin.rect.w, pin.rect.h), (300, 200));
        assert_eq!((pin.rect.x + 150, pin.rect.y + 100), screen_anchor);
        assert_eq!(pin.alpha(), 204);

        // Zooming out then double-clicking top-left anchors top-left cleanly.
        assert!(pin.zoom(-480, (pin.rect.x, pin.rect.y)));
        let top_left = (pin.rect.x, pin.rect.y);
        assert!(pin.reset_zoom((0, 0)));
        assert_eq!(pin.rect, Area { x: top_left.0, y: top_left.1, w: 300, h: 200 });
    }

    #[test]
    fn ctrl_wheel_opacity_steps_clamps_and_never_vanishes() {
        let mut pin = PinState::new(Area { x: 0, y: 0, w: 100, h: 100 }, 100, 100);
        assert_eq!(pin.alpha(), 255);
        assert_eq!(pin.adjust_opacity(0), None);
        assert_eq!(pin.adjust_opacity(120), None);

        let mut last = pin.alpha();
        for _ in 0..8 {
            let next = pin.adjust_opacity(-120).unwrap();
            assert!(next < last);
            last = next;
        }
        assert_eq!(last, 51);
        // Further downward scrolls clamp cleanly with no redundant update.
        assert_eq!(pin.adjust_opacity(-120), None);
        assert_eq!(pin.alpha(), 51);

        // Fractional scroll up increases smoothly and caps at 255.
        let mid = pin.adjust_opacity(60).unwrap();
        assert!(mid > 51 && mid < 255);
        for _ in 0..20 {
            pin.adjust_opacity(120);
        }
        assert_eq!(pin.alpha(), 255);
        assert_eq!(pin.adjust_opacity(120), None);
    }

    #[test]
    fn soft_edge_snap_is_continuous_monotonic_and_handles_negative_multi_monitor() {
        let monitors = dual_monitors();

        // Empty monitors slice leaves rect unchanged.
        let raw = Area { x: -1915, y: -195, w: 200, h: 100 };
        assert_eq!(snap_rect(raw, &[]), raw);

        // Negative-origin monitor corner lock: within 8px snaps flush to (-1920, -200).
        assert_eq!(snap_rect(raw, &monitors), Area { x: -1920, y: -200, w: 200, h: 100 });

        // Bottom-right edge of left monitor (x = 0, y = 880) locks flush.
        assert_eq!(snap_rect(Area { x: -205, y: 774, w: 200, h: 100 }, &monitors), Area { x: -200, y: 780, w: 200, h: 100 });

        // HiDPI (1.5x) right monitor has scaled lock=12, range=30.
        assert_eq!(snap_rect(Area { x: 11, y: 12, w: 200, h: 100 }, &monitors), Area { x: 0, y: 0, w: 200, h: 100 });
        assert_eq!(snap_rect(Area { x: 30, y: 30, w: 200, h: 100 }, &monitors), Area { x: 30, y: 30, w: 200, h: 100 });

        // Soft band (0..=24px from left monitor edge) must be monotonic, pulled gently, with small per-pixel steps.
        let mut prev_x = -1920;
        for d in 0..=24 {
            let r = snap_rect(Area { x: -1920 + d, y: 200, w: 200, h: 100 }, &monitors);
            assert!(r.x >= prev_x, "non-monotonic snap at d={d}: {} < {prev_x}", r.x);
            assert!(r.x - prev_x <= 3, "abrupt jump at d={d}: {} -> {}", prev_x, r.x);
            if d <= 8 {
                assert_eq!(r.x, -1920);
            } else if d < 20 {
                assert!(r.x >= -1920 && r.x <= -1920 + d, "expected soft pull at d={d}, got {}", r.x);
            } else {
                assert_eq!(r.x, -1920 + d);
            }
            prev_x = r.x;
        }
        assert_eq!(snap_rect(Area { x: -1920 + 14, y: 200, w: 200, h: 100 }, &monitors).x, -1920 + 7);

        // Dragging across the seam from left monitor to right monitor releases smoothly with zero grab drift.
        let mut pin = PinState::new(Area { x: -400, y: 200, w: 200, h: 100 }, 200, 100);
        pin.begin_drag((50, 20), monitors);
        // Near left monitor right edge (raw.x = -205, right = -5 -> flush to -200).
        assert!(pin.drag_to((-155, 220)));
        assert_eq!(pin.rect.x, -200);
        // Pull past seam onto right monitor (raw.x = 40 -> completely free at x = 40).
        assert!(pin.drag_to((90, 220)));
        assert_eq!(pin.rect.x, 40);
    }

    #[test]
    fn corner_resize_preserves_aspect_ratio_and_peer_snap_and_gap_clamp() {
        let monitors = dual_monitors();
        let mut pin = PinState::new(Area { x: 100, y: 100, w: 200, h: 100 }, 200, 100);
        assert_eq!(pin.corner_at((4, 4)), Some((-1, -1)));
        assert_eq!(pin.corner_at((196, 96)), Some((1, 1)));
        assert_eq!(pin.corner_at((100, 50)), None);

        // Dragging bottom-right corner scales 2:1 while pinning top-left at (100, 100), with zero initial jump.
        pin.begin_drag_with_peers((196, 96), monitors.clone(), vec![]);
        assert!(!pin.drag_to((296, 196)), "initial press position must not jump the corner");
        assert!(pin.drag_to((396, 196)));
        assert_eq!(pin.rect, Area { x: 100, y: 100, w: 300, h: 150 });
        assert_eq!(pin.hud_label(Instant::now()), Some("150%"));
        pin.end_drag();

        // Peer snapping aligns cleanly edge-to-edge with another pin.
        let peer = Area { x: 400, y: 200, w: 200, h: 100 };
        let snapped = snap_rect_with_peers(Area { x: 604, y: 202, w: 180, h: 90 }, &monitors, &[peer]);
        assert_eq!((snapped.x, snapped.y), (600, 200));

        // Stranded off-screen pin clamps back onto nearest monitor cleanly.
        let mut stranded = PinState::new(Area { x: -4000, y: 3000, w: 200, h: 100 }, 200, 100);
        assert!(stranded.clamp_to_monitors(&monitors));
        assert!(stranded.rect.x + stranded.rect.w > -1920 && stranded.rect.y < 880);
    }
}
