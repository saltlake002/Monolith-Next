//! Pin geometry, cursor-anchored zoom, 1:1 reset, opacity, and soft multi-monitor edge snapping.
use super::*;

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

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PinGrab {
    pub(super) offset: Point,
    pub(super) monitors: Vec<Monitor>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PinState {
    pub(super) rect: Area,
    pub(super) orig: (i32, i32),
    pub(super) scale: f32,
    pub(super) opacity: f32,
    pub(super) grab: Option<PinGrab>,
}

impl PinState {
    pub(super) fn new(rect: Area, orig_w: u32, orig_h: u32) -> Self {
        Self { rect, orig: (orig_w.max(MIN_DIM as u32) as i32, orig_h.max(MIN_DIM as u32) as i32), scale: 1.0, opacity: 1.0, grab: None }
    }

    pub(super) fn alpha(&self) -> u8 {
        (self.opacity * 255.0).round().clamp(1.0, 255.0) as u8
    }

    pub(super) fn begin_drag(&mut self, client_pt: Point, monitors: Vec<Monitor>) {
        self.grab = Some(PinGrab { offset: client_pt, monitors });
    }

    pub(super) fn end_drag(&mut self) -> bool {
        self.grab.take().is_some()
    }

    pub(super) fn drag_to(&mut self, cursor: Point) -> bool {
        let Some(grab) = &self.grab else { return false };
        let raw = Area { x: cursor.0 - grab.offset.0, y: cursor.1 - grab.offset.1, w: self.rect.w, h: self.rect.h };
        let next = snap_rect(raw, &grab.monitors);
        if next == self.rect {
            return false;
        }
        self.rect = next;
        true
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
        self.scale = next_scale;
        if next_rect == self.rect {
            return false;
        }
        self.rect = next_rect;
        if let Some(grab) = &mut self.grab {
            grab.offset = (at.0 - next_rect.x, at.1 - next_rect.y);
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
        (next != old).then_some(next)
    }
}

fn max_scale_for(orig_w: i32, orig_h: i32) -> f32 {
    let (w, h) = (orig_w.max(1) as f64, orig_h.max(1) as f64);
    let by_w = MAX_DIM as f64 / w;
    let by_h = MAX_DIM as f64 / h;
    let by_area = (MAX_PIXELS as f64 / (w * h)).sqrt();
    (by_w.min(by_h).min(by_area) as f32).clamp(1.0, MAX_SCALE)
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

pub(super) fn snap_rect(raw: Area, monitors: &[Monitor]) -> Area {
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
    for m in monitors {
        if m.w <= 0 || m.h <= 0 {
            continue;
        }
        let s = if m.scale.is_finite() { m.scale.clamp(0.5, 4.0) } else { 1.0 };
        let lock = (SNAP_LOCK * s).round().max(1.0) as i64;
        let range = ((SNAP_RANGE * s).round() as i64).max(lock + 1);
        let (mx0, my0) = (m.x as i64, m.y as i64);
        let (mx1, my1) = (mx0 + m.w as i64, my0 + m.h as i64);
        if ry0 < my1 + range && ry1 > my0 - range {
            consider(&mut best_x, rx0 - mx0, lock, range);
            consider(&mut best_x, rx1 - mx1, lock, range);
        }
        if rx0 < mx1 + range && rx1 > mx0 - range {
            consider(&mut best_y, ry0 - my0, lock, range);
            consider(&mut best_y, ry1 - my1, lock, range);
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
}
