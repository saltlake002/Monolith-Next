//! Desktop policy. Callers supply observations and monotonic time. No OS handles are dereferenced.
#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisibilityEvent {
    Display(bool),
    Locked(bool),
    Connected(bool),
}

#[derive(Default)]
pub struct Visibility {
    dark: bool,
    locked: bool,
    disconnected: bool,
}
impl Visibility {
    pub fn update(&mut self, e: VisibilityEvent) -> bool {
        match e {
            VisibilityEvent::Display(on) => self.dark = !on,
            VisibilityEvent::Locked(on) => self.locked = on,
            VisibilityEvent::Connected(on) => self.disconnected = !on,
        }
        !self.dark && !self.locked && !self.disconnected
    }
}

/// How much of the bar a screen shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Here,
    /// Only the pill, because it has something to say.
    Pill,
    /// Nothing of it, but there is a panel in the middle of the screen.
    Panel,
    /// Nothing at all, and the window is gone too.
    Gone,
}

/// What decides about that.
#[derive(Clone, Copy, Debug, Default)]
pub struct Scene {
    /// The bar is not wanted right now.
    pub away: bool,
    /// The pointer called it back.
    pub revealed: bool,
    /// Something belonging to the bar is open.
    pub used: bool,
    pub middle: bool,
    pub news: bool,
}
impl Side {
    pub fn of(s: Scene) -> Side {
        match s {
            _ if !s.away || s.revealed || s.used => Side::Here,
            _ if s.news => Side::Pill,
            _ if s.middle => Side::Panel,
            _ => Side::Gone,
        }
    }

    pub fn shows_pill(self) -> bool {
        matches!(self, Self::Here | Self::Pill)
    }

    pub fn waits_for_retreat(self, full: bool, game: bool, at_rest: bool) -> bool {
        self == Self::Gone && !full && !game && !at_rest
    }
}

/// System-wide registration and local routing must use the same availability rules.
#[derive(Clone, Copy)]
pub struct Desktop<'a> {
    pub active: bool,
    pub covered: &'a [isize],
}

impl Desktop<'_> {
    pub fn available(self, monitor: isize) -> bool {
        self.active && !self.covered.contains(&monitor)
    }

    pub fn control_target(self, pointer: Option<isize>, foreground: Option<isize>) -> Option<isize> {
        // A known fullscreen output is an explicit veto, even if another screen is free.
        pointer.or(foreground).filter(|&m| self.available(m))
    }
}

const TRAIL_CAP: usize = 8;

#[derive(Clone, Copy)]
struct Point {
    at: Instant,
    x: f32,
    y: f32,
}

#[derive(Clone, Copy)]
struct Dwell {
    monitor: isize,
    elapsed: Duration,
    updated: Instant,
    anchor_x: f32,
    anchor_y: f32,
    impact: f32,
    relaxing: Option<(Instant, Duration)>,
}

impl Dwell {
    fn new(monitor: isize, now: Instant, x: f32, y: f32, impact: f32) -> Self {
        Self { monitor, elapsed: Duration::ZERO, updated: now, anchor_x: x, anchor_y: y, impact, relaxing: None }
    }
}

fn smooth(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn vertical_impact(dx: f32, up: f32, dt: f32, min_up: f32) -> f32 {
    if !up.is_finite() || up < min_up || !dx.is_finite() {
        return 0.0;
    }
    let align = ((0.75 - dx.abs() / up) / 0.40).clamp(0.0, 1.0);
    let v_up = up / dt.max(0.008);
    let speed = ((v_up - 220.0) / 1180.0).clamp(0.0, 1.0);
    speed * align
}

#[derive(Default)]
pub struct Edge {
    monitor: Option<isize>,
    dwell: Option<Dwell>,
    trail: [Option<Point>; TRAIL_CAP],
    trail_len: usize,
    grace_until: Option<Instant>,
    exit_drift: f32,
    impact: f32,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Intent {
    pub reveal: bool,
    pub preview: bool,
    /// Pointer is actively dwelling in the top-center preview zone before `preview` triggers.
    pub dwelling: bool,
}

impl Edge {
    pub const DWELL: Duration = Duration::from_millis(190);
    /// Calm pause after waking a hidden island cluster so touching the edge reveals pills without blasting Control Center open.
    pub const REVEAL_GRACE: Duration = Duration::from_millis(280);
    /// Relax window matching the meniscus settle curve so brief leave-and-return stays continuous.
    const RELAX: Duration = Duration::from_millis(140);
    const MOTION_WINDOW: Duration = Duration::from_millis(160);
    const SAMPLE_GAP: Duration = Duration::from_millis(180);
    const ANCHOR_RADIUS_X: f32 = 16.0;
    const ANCHOR_RADIUS_Y: f32 = 26.0;
    const LEAVE_RADIUS_X: f32 = 24.0;
    const LEAVE_RADIUS_Y: f32 = 32.0;

    fn dwell_for(impact: f32) -> Duration {
        let clamped = if impact.is_finite() { impact.clamp(0.0, 1.0) } else { 0.0 };
        if clamped <= 0.0 {
            Self::DWELL
        } else {
            Self::DWELL.mul_f32(1.0 - 0.35 * clamped)
        }
    }

    fn clear_motion(&mut self) {
        self.dwell = None;
        self.trail = [None; TRAIL_CAP];
        self.trail_len = 0;
        self.exit_drift = 0.;
        self.impact = 0.;
    }

    fn push_point(&mut self, now: Instant, x: f32, y: f32) {
        let p = Point { at: now, x, y };
        if self.trail_len > 0 && self.trail[self.trail_len - 1].is_some_and(|last| last.at == now) {
            self.trail[self.trail_len - 1] = Some(p);
            return;
        }
        if self.trail_len < TRAIL_CAP {
            self.trail[self.trail_len] = Some(p);
            self.trail_len += 1;
        } else {
            self.trail.copy_within(1.., 0);
            self.trail[TRAIL_CAP - 1] = Some(p);
        }
    }

    pub fn reset(&mut self) {
        self.monitor = None;
        self.grace_until = None;
        self.clear_motion();
    }

    pub fn clear_grace(&mut self) {
        self.grace_until = None;
    }

    pub fn arm_grace(&mut self, now: Instant) {
        self.grace_until = Some(now + Self::REVEAL_GRACE);
        self.dwell = None;
    }

    pub fn in_grace(&self, now: Instant) -> bool {
        self.grace_until.is_some_and(|t| now < t)
    }

    /// Track lateral motion in screen-local DIPs. A quick pass along a
    /// tab strip should not open the panel or start a preview timer.
    pub fn track(&mut self, now: Instant, monitor: isize, x: f32, depth: f32, overhang: f32) -> Intent {
        let in_reveal = (0.0..=6.0).contains(&depth);
        let in_preview = in_reveal && depth <= 5.0 && overhang <= 12.0;
        self.track_zone(now, monitor, x, depth, in_reveal, in_preview)
    }

    /// Track motion with decoupled top-edge reveal and island-body hover-to-preview zones.
    pub fn track_zone(&mut self, now: Instant, monitor: isize, x: f32, y: f32, in_reveal: bool, in_preview: bool) -> Intent {
        if self.monitor.is_some_and(|m| m != monitor) {
            self.reset();
        }
        self.monitor = Some(monitor);

        let mut dx = 0.0_f32;
        let mut vx = 0.0_f32;
        let mut sweeping = false;
        let mut impact = 0.0_f32;
        let mut escaping_down = false;

        let fresh_last = if self.trail_len > 0 { self.trail[self.trail_len - 1].filter(|p| now.saturating_duration_since(p.at) < Self::SAMPLE_GAP) } else { None };

        if let Some(last) = fresh_last {
            let dt = now.saturating_duration_since(last.at).as_secs_f32().max(0.008);
            dx = x - last.x;
            let up = last.y - y;
            vx = dx.abs() / dt;
            escaping_down = -up > 16.0 && (-up) / dt > 280.0;

            let fast_sweep = dx.abs() > 8.0 && vx > 300.0 && dx.abs() >= up.max(0.0) * 0.75;
            let sustained_sweep = if !fast_sweep && dx.abs() > 1.5 && vx > 80.0 {
                let mut start = last;
                let mut cur = last;
                for i in (0..self.trail_len.saturating_sub(1)).rev() {
                    let Some(prev) = self.trail[i] else { break };
                    if now.saturating_duration_since(prev.at) > Self::MOTION_WINDOW {
                        break;
                    }
                    let step_dt = cur.at.saturating_duration_since(prev.at).as_secs_f32().max(0.008);
                    let step_dx = cur.x - prev.x;
                    if step_dx * dx <= 0.0 || step_dx.abs() / step_dt <= 70.0 {
                        break;
                    }
                    start = prev;
                    cur = prev;
                }
                let w_dt = now.saturating_duration_since(start.at).as_secs_f32().max(0.008);
                let w_dx = x - start.x;
                let w_up = start.y - y;
                let w_vx = w_dx.abs() / w_dt;
                w_dx.abs() > 14.0 && w_vx > 110.0 && w_dx.abs() >= w_up.max(0.0) * 0.75
            } else {
                false
            };

            sweeping = fast_sweep || sustained_sweep;

            if !sweeping {
                let step_impact = vertical_impact(dx, up, dt, 6.0);
                let win_impact = if up >= -2.0 {
                    let mut start = last;
                    let mut cur = last;
                    for i in (0..self.trail_len.saturating_sub(1)).rev() {
                        let Some(prev) = self.trail[i] else { break };
                        if now.saturating_duration_since(prev.at) > Self::MOTION_WINDOW {
                            break;
                        }
                        let step_dx = cur.x - prev.x;
                        let step_up = prev.y - cur.y;
                        if step_up <= 1.0 || step_dx.abs() > step_up * 0.75 + 4.0 {
                            break;
                        }
                        start = prev;
                        cur = prev;
                    }
                    let w_dt = now.saturating_duration_since(start.at).as_secs_f32().max(0.008);
                    vertical_impact(x - start.x, start.y - y, w_dt, 18.0)
                } else {
                    0.0
                };
                impact = step_impact.max(win_impact);
            }
        } else if self.trail_len > 0 {
            self.trail = [None; TRAIL_CAP];
            self.trail_len = 0;
        }

        let intent = if sweeping {
            self.dwell = None;
            self.impact = 0.0;
            Intent::default()
        } else if self.in_grace(now) {
            self.dwell = None;
            self.impact = impact;
            Intent { reveal: in_reveal, preview: false, dwelling: false }
        } else if !in_preview {
            if let Some(mut d) = self.dwell {
                self.dwell = if d.monitor != monitor || escaping_down || (x - d.anchor_x).abs() > Self::LEAVE_RADIUS_X || (y - d.anchor_y).abs() > Self::LEAVE_RADIUS_Y {
                    None
                } else if let Some((left_at, peak)) = d.relaxing {
                    let away = now.saturating_duration_since(left_at);
                    if away >= Self::RELAX || peak.is_zero() {
                        None
                    } else {
                        let factor = (1.0 - smooth(away.as_secs_f32() / Self::RELAX.as_secs_f32())).clamp(0.0, 1.0);
                        d.elapsed = peak.mul_f32(factor);
                        d.updated = now;
                        Some(d)
                    }
                } else if d.elapsed.is_zero() {
                    None
                } else {
                    d.relaxing = Some((now, d.elapsed));
                    d.updated = now;
                    Some(d)
                };
            }
            self.impact = impact;
            Intent { reveal: in_reveal, preview: false, dwelling: false }
        } else {
            let mut preview = false;
            self.dwell = match self.dwell {
                Some(mut d) if d.monitor == monitor => {
                    if let Some((left_at, peak)) = d.relaxing {
                        let away = now.saturating_duration_since(left_at);
                        let factor = (1.0 - smooth(away.as_secs_f32() / Self::RELAX.as_secs_f32())).clamp(0.0, 1.0);
                        let remaining = peak.mul_f32(factor);
                        let near = (x - d.anchor_x).abs() <= Self::LEAVE_RADIUS_X && (y - d.anchor_y).abs() <= Self::LEAVE_RADIUS_Y;
                        let target = Self::dwell_for(d.impact);
                        if near && away < Self::RELAX && remaining.as_secs_f32() > target.as_secs_f32() * 0.02 {
                            d.elapsed = remaining;
                            d.relaxing = None;
                            d.updated = now;
                            d.anchor_x = d.anchor_x * 0.65 + x * 0.35;
                            d.anchor_y = d.anchor_y * 0.65 + y * 0.35;
                            Some(d)
                        } else {
                            Some(Dwell::new(monitor, now, x, y, impact))
                        }
                    } else if (x - d.anchor_x).abs() > Self::ANCHOR_RADIUS_X || (y - d.anchor_y).abs() > Self::ANCHOR_RADIUS_Y {
                        if vx > 60.0 {
                            None
                        } else {
                            Some(Dwell::new(monitor, now, x, y, impact))
                        }
                    } else {
                        d.elapsed = d.elapsed.saturating_add(now.saturating_duration_since(d.updated));
                        d.updated = now;
                        if d.elapsed >= Self::dwell_for(d.impact) {
                            preview = true;
                            None
                        } else {
                            Some(d)
                        }
                    }
                }
                _ => Some(Dwell::new(monitor, now, x, y, impact)),
            };
            let dwelling = !preview && self.dwell.is_some();
            self.impact = if dwelling { self.dwell.map_or(impact, |d| d.impact) } else { 0.0 };
            Intent { reveal: in_reveal, preview, dwelling }
        };

        self.exit_drift = dx.clamp(-18., 18.);
        self.push_point(now, x, y);
        intent
    }

    pub fn drift(&self) -> f32 {
        self.exit_drift
    }

    pub fn impact(&self) -> f32 {
        self.impact
    }

    pub fn is_dwelling(&self) -> bool {
        self.dwell.is_some_and(|d| d.relaxing.is_none())
    }

    /// Time left before the preview, including any preserved progress after a brief exit.
    pub fn dwell_remaining(&self, now: Instant) -> Duration {
        self.dwell.map_or(Self::DWELL, |d| Self::dwell_for(d.impact).mul_f32(1. - self.dwell_progress(now)))
    }

    /// Normalized dwell progress in `0.0..=1.0`, smoothly decaying during a brief leave.
    pub fn dwell_progress(&self, now: Instant) -> f32 {
        let Some(d) = self.dwell else { return 0.0 };
        let target = Self::dwell_for(d.impact).as_secs_f32().max(0.001);
        let elapsed = match d.relaxing {
            Some((left_at, peak)) => {
                let away = now.saturating_duration_since(left_at).as_secs_f32();
                let factor = (1.0 - smooth(away / Self::RELAX.as_secs_f32())).clamp(0.0, 1.0);
                peak.mul_f32(factor)
            }
            None => d.elapsed.saturating_add(now.saturating_duration_since(d.updated)),
        };
        (elapsed.as_secs_f32() / target).clamp(0.0, 1.0)
    }

    /// Distances in logical pixels. A negative overhang means the pointer is inside the pill width.
    pub fn sample(&mut self, now: Instant, monitor: isize, depth: f32, overhang: f32) -> Intent {
        let reveal = (0.0..=6.0).contains(&depth);
        if self.monitor.is_some_and(|m| m != monitor) {
            self.reset();
        }
        if !reveal || depth > 5.0 || overhang > 12.0 {
            self.clear_motion();
            return Intent { reveal, preview: false, dwelling: false };
        }
        self.monitor = Some(monitor);
        let preview = match &mut self.dwell {
            Some(d) if d.monitor == monitor && d.relaxing.is_none() => {
                d.elapsed = d.elapsed.saturating_add(now.saturating_duration_since(d.updated));
                d.updated = now;
                d.elapsed >= Self::DWELL
            }
            _ => {
                self.dwell = Some(Dwell::new(monitor, now, overhang, depth, 0.0));
                false
            }
        };
        if preview {
            self.clear_motion();
        }
        Intent { reveal, preview, dwelling: !preview }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Demand {
    Suspended,
    Hidden,
    Compact,
    Quiet,
    ExpandedQuiet,
    Expanded,
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpticalPass {
    Idle,
    Clear,
    Visible,
}

/// One deadline per output. Normal fades may keep their last frame. A fullscreen
/// takeover cancels even that sample, including a takeover halfway through a fade.
#[derive(Default)]
pub struct OpticalClock {
    next: Option<Instant>,
    sampled: bool,
    quiet_since: Option<Instant>,
}

impl OpticalClock {
    pub fn schedule(&mut self, now: Instant, demand: Demand, changed: bool) -> OpticalPass {
        use OpticalPass::*;
        if demand != Demand::ExpandedQuiet || changed {
            self.quiet_since = None;
        }
        let interval = match demand {
            Demand::Suspended | Demand::Hidden => {
                self.next = None;
                if demand == Demand::Suspended && std::mem::take(&mut self.sampled) {
                    return Clear;
                }
                return Idle;
            }
            Demand::Quiet => Duration::from_millis(500),
            Demand::Compact => Duration::from_millis(65),
            Demand::ExpandedQuiet => {
                if now.duration_since(*self.quiet_since.get_or_insert(now)) >= Duration::from_secs(3) {
                    Duration::from_millis(333)
                } else {
                    Duration::from_millis(125)
                }
            }
            Demand::Expanded => Duration::from_millis(33),
        };
        if !changed && self.next.is_some_and(|t| t > now) {
            self.next = self.next.map(|t| t.min(now + interval));
            return Idle;
        }
        self.next = Some(now + interval);
        self.sampled = true;
        Visible
    }

    /// A foreground change can uncover new content between low-frequency probes.
    pub fn invalidate_quiet(&mut self, now: Instant) {
        self.quiet_since = None;
        if self.next.is_some_and(|t| t > now + Duration::from_millis(65)) {
            self.next = Some(now);
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waking_a_display_cannot_unlock_or_reconnect_a_session() {
        use VisibilityEvent::*;
        let mut v = Visibility::default();
        for e in [Locked(true), Display(false), Display(true), Connected(false), Locked(false), Display(true)] {
            assert!(!v.update(e));
        }
        assert!(v.update(Connected(true)));
        assert!(!v.update(Display(false)));
        assert!(!v.update(Locked(false)));
        assert!(v.update(Display(true)));
    }

    #[test]
    fn still_panel_backs_off_and_wakes_immediately() {
        let mut c = OpticalClock::default();
        let t = Instant::now();
        c.schedule(t, Demand::ExpandedQuiet, false);
        let later = t + Duration::from_secs(4);
        assert_eq!(c.schedule(later, Demand::ExpandedQuiet, false), OpticalPass::Visible);
        assert_eq!(c.schedule(later + Duration::from_millis(130), Demand::ExpandedQuiet, false), OpticalPass::Idle);
        let wake = later + Duration::from_millis(150);
        c.invalidate_quiet(wake);
        assert_eq!(c.schedule(wake, Demand::ExpandedQuiet, false), OpticalPass::Visible);
        assert_eq!(c.schedule(wake + Duration::from_millis(125), Demand::ExpandedQuiet, false), OpticalPass::Visible);
    }
    #[test]
    fn static_panel_probes_at_eight_hz_and_wakes_on_change() {
        let mut clock = OpticalClock::default();
        let now = Instant::now();
        for ms in 0..1000 {
            let pass = clock.schedule(now + Duration::from_millis(ms), Demand::ExpandedQuiet, false);
            assert_eq!(pass == OpticalPass::Visible, ms % 125 == 0);
        }
        let t = now + Duration::from_millis(1000);
        clock.schedule(t, Demand::ExpandedQuiet, false);
        clock.invalidate_quiet(t + Duration::from_millis(5));
        assert_eq!(clock.schedule(t + Duration::from_millis(5), Demand::ExpandedQuiet, false), OpticalPass::Visible);
        assert_eq!(clock.schedule(t + Duration::from_millis(6), Demand::Expanded, true), OpticalPass::Visible);
        assert_eq!(clock.deadline(), Some(t + Duration::from_millis(39)));
    }

    #[test]
    fn routing_respects_the_pointed_screen() {
        let d = Desktop { active: true, covered: &[2] };
        assert!([1, 2].into_iter().any(|m| d.available(m)));
        assert_eq!(d.control_target(Some(1), Some(2)), Some(1));
        assert_eq!(d.control_target(Some(2), Some(1)), None);
        assert_eq!(d.control_target(None, Some(1)), Some(1));
        assert_eq!(d.control_target(None, None), None);
        assert!(!Desktop { active: false, covered: &[] }.available(1));
        assert!(![2].into_iter().any(|m| d.available(m)));
    }

    #[test]
    fn edge_reveals_immediately_but_only_previews_after_continuous_dwell() {
        let mut edge = Edge::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        assert_eq!(edge.sample(t, 1, 6., 200.), Intent { reveal: true, preview: false, dwelling: false });
        assert!(!edge.is_dwelling());
        assert_eq!(edge.sample(t, 1, 5., 12.), Intent { reveal: true, preview: false, dwelling: true });
        assert!(edge.is_dwelling());
        assert_eq!(edge.sample(at(189), 1, 0., -50.), Intent { reveal: true, preview: false, dwelling: true });
        assert_eq!(edge.sample(at(190), 1, 5., 12.), Intent { reveal: true, preview: true, dwelling: false });
        assert!(!edge.is_dwelling());
        assert_eq!(edge.sample(at(191), 1, 6.1, 0.), Intent::default());
        assert!(Side::Here.shows_pill() && Side::Pill.shows_pill());
        assert!(!Side::Panel.shows_pill() && !Side::Gone.shows_pill());
    }

    #[test]
    fn a_tab_sweep_needs_a_fresh_dwell_but_a_direct_approach_has_momentum() {
        let mut e = Edge::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        e.track(t, 1, 100., 110., -30.);
        assert!(e.track(at(65), 1, 104., 0., -30.).dwelling);
        assert!(e.impact() > 0.9);
        for i in 1..8 {
            let x = 104. + 24. * i as f32;
            assert_eq!(e.track(at(65 + 33 * i), 1, x, 1., -10.), Intent::default());
        }
        assert!(e.track(at(340), 1, 272., 1., -10.).dwelling);
        assert!(!e.track(at(529), 1, 273., 0., -10.).preview);
        assert!(e.track(at(530), 1, 273., 0., -10.).preview);
    }

    #[test]
    fn reveal_grace_separates_edge_wake_from_control_center_preview() {
        let mut e = Edge::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);

        // Waking a hidden bar arms the grace window so Control Center does not immediately blast open.
        e.arm_grace(t);
        assert_eq!(e.track_zone(at(100), 1, 500., 2., true, true), Intent { reveal: true, preview: false, dwelling: false });
        assert_eq!(e.track_zone(at(270), 1, 500., 20., false, true), Intent { reveal: false, preview: false, dwelling: false });
        // Once grace expires, resting steadily on the visible pill body (y=24) dwells and opens preview.
        assert_eq!(e.track_zone(at(290), 1, 500., 24., false, true), Intent { reveal: false, preview: false, dwelling: true });
        assert_eq!(e.track_zone(at(479), 1, 502., 24., false, true), Intent { reveal: false, preview: false, dwelling: true });
        assert_eq!(e.track_zone(at(480), 1, 502., 24., false, true), Intent { reveal: false, preview: true, dwelling: false });
    }

    #[test]
    fn switching_displays_leaving_or_dragging_cancels_dwell() {
        let mut edge = Edge::default();
        let t = Instant::now();
        for (ms, m, x) in [(0, 1, 0.), (200, 2, 0.), (230, 2, 13.), (450, 2, 0.)] {
            assert!(!edge.sample(t + Duration::from_millis(ms), m, 1., x).preview);
        }
        edge.reset();
        assert!(!edge.sample(t + Duration::from_secs(1), 2, 1., 0.).preview);
    }

    #[test]
    fn moderate_tab_sweep_and_diagonal_graze_do_not_false_trigger() {
        let mut e = Edge::default();
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);

        // Sustained moderate horizontal sweep along a tab strip (~180 DIP/s at 33ms cadence).
        for i in 0..10 {
            let intent = e.track_zone(at(33 * i), 1, 400. + 6. * i as f32, 2., true, true);
            assert!(!intent.preview);
            if i >= 3 {
                assert_eq!(intent, Intent::default());
            }
        }

        // Fast 45-degree diagonal graze across the top edge should neither wake nor dwell.
        e.reset();
        assert_eq!(e.track_zone(at(1000), 1, 320., 90., false, false), Intent::default());
        assert_eq!(e.track_zone(at(1065), 1, 410., 0., true, true), Intent::default());
        assert_eq!(e.impact(), 0.0);
        assert_eq!(e.track_zone(at(1098), 1, 460., 2., true, true), Intent::default());
        assert_eq!(e.track_zone(at(1131), 1, 510., 14., false, false), Intent::default());

        // Moderate multi-step diagonal graze approaching and skimming y=0.
        e.reset();
        for i in 0..8 {
            let y = (42. - 7. * i as f32).max(0.);
            let in_top = y <= 5.0;
            let intent = e.track_zone(at(2000 + 33 * i), 1, 400. + 7. * i as f32, y, in_top, in_top);
            assert!(!intent.preview);
            if in_top {
                assert_eq!(intent, Intent::default());
            }
        }
    }

    #[test]
    fn vertical_push_responds_faster_than_calm_stop_and_slow_settle_opens() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);

        // Clear multi-step vertical push to top edge gains full impact and opens well before 190ms.
        let mut push = Edge::default();
        assert_eq!(push.track_zone(at(0), 1, 500., 150., false, false), Intent::default());
        assert_eq!(push.track_zone(at(33), 1, 502., 12., false, false), Intent::default());
        assert_eq!(push.track_zone(at(66), 1, 503., 0., true, true), Intent { reveal: true, preview: false, dwelling: true });
        assert!(push.impact() > 0.9);
        assert_eq!(push.track_zone(at(186), 1, 503., 0., true, true), Intent { reveal: true, preview: false, dwelling: true });
        assert_eq!(push.track_zone(at(191), 1, 503., 0., true, true), Intent { reveal: true, preview: true, dwelling: false });

        // Oblique approach that slows to a calm stop still opens after a full calm dwell.
        let mut calm = Edge::default();
        assert_eq!(calm.track_zone(at(0), 1, 360., 80., false, false), Intent::default());
        assert_eq!(calm.track_zone(at(65), 1, 440., 0., true, true), Intent::default());
        assert_eq!(calm.track_zone(at(130), 1, 442., 2., true, true), Intent { reveal: true, preview: false, dwelling: true });
        assert_eq!(calm.track_zone(at(319), 1, 442., 2., true, true), Intent { reveal: true, preview: false, dwelling: true });
        assert_eq!(calm.track_zone(at(320), 1, 442., 2., true, true), Intent { reveal: true, preview: true, dwelling: false });

        // Slow upward creep onto the pill body opens cleanly without push momentum.
        let mut slow = Edge::default();
        assert_eq!(slow.track_zone(at(0), 1, 500., 50., false, false), Intent::default());
        assert_eq!(slow.track_zone(at(65), 1, 500., 38., false, false), Intent::default());
        assert_eq!(slow.track_zone(at(130), 1, 500., 26., false, true), Intent { reveal: false, preview: false, dwelling: true });
        assert_eq!(slow.impact(), 0.0);
        assert_eq!(slow.track_zone(at(319), 1, 501., 24., false, true), Intent { reveal: false, preview: false, dwelling: true });
        assert_eq!(slow.track_zone(at(320), 1, 501., 24., false, true), Intent { reveal: false, preview: true, dwelling: false });
    }

    #[test]
    fn jitter_and_brief_leave_keep_dwell_progress_smooth_and_continuous() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);

        // Hand tremor inside the preview zone never drops dwell or resets progress.
        let mut jitter = Edge::default();
        assert!(jitter.track_zone(at(0), 1, 500., 20., false, true).dwelling);
        let mut prev_p = jitter.dwell_progress(at(0));
        for (ms, x, y) in [(33, 505., 18.), (66, 496., 22.), (99, 504., 19.), (132, 497., 21.), (165, 503., 20.)] {
            let intent = jitter.track_zone(at(ms), 1, x, y, false, true);
            assert!(intent.dwelling && !intent.preview);
            let p = jitter.dwell_progress(at(ms));
            assert!(p > prev_p);
            prev_p = p;
        }
        assert!(jitter.track_zone(at(190), 1, 501., 20., false, true).preview);

        // Brief leave decays progress smoothly and resumes continuously on return.
        let mut brief = Edge::default();
        assert!(brief.track_zone(at(0), 1, 500., 20., false, true).dwelling);
        assert!(brief.track_zone(at(120), 1, 501., 20., false, true).dwelling);
        let peak_p = brief.dwell_progress(at(120));
        assert!(peak_p > 0.6);
        assert_eq!(brief.track_zone(at(130), 1, 502., 28., false, false), Intent::default());
        assert!(!brief.is_dwelling());
        assert!((brief.dwell_progress(at(130)) - peak_p).abs() < 0.01);
        assert!(brief.track_zone(at(170), 1, 501., 20., false, true).dwelling);
        let resumed_p = brief.dwell_progress(at(170));
        assert!(resumed_p > 0.45 && resumed_p < peak_p);
        assert!(brief.track_zone(at(265), 1, 501., 20., false, true).preview);

        // Leaving longer than the relax window fully resets dwell.
        let mut long_leave = Edge::default();
        assert!(long_leave.track_zone(at(0), 1, 500., 20., false, true).dwelling);
        assert!(long_leave.track_zone(at(120), 1, 500., 20., false, true).dwelling);
        assert_eq!(long_leave.track_zone(at(130), 1, 500., 28., false, false), Intent::default());
        assert!(long_leave.track_zone(at(280), 1, 500., 20., false, true).dwelling);
        assert_eq!(long_leave.dwell_progress(at(280)), 0.0);
        assert!(!long_leave.track_zone(at(469), 1, 500., 20., false, true).preview);
        assert!(long_leave.track_zone(at(470), 1, 500., 20., false, true).preview);
    }

    #[test]
    fn cross_screen_and_lock_reset_clear_dwell_relax_and_grace() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);

        // Switching displays while relaxing discards prior dwell progress and momentum.
        let mut e = Edge::default();
        e.track_zone(at(0), 1, 500., 120., false, false);
        assert!(e.track_zone(at(65), 1, 502., 0., true, true).dwelling);
        assert!(e.track_zone(at(115), 1, 502., 0., true, true).dwelling);
        assert_eq!(e.track_zone(at(125), 1, 502., 8., false, false), Intent::default());
        assert!(e.dwell_progress(at(125)) > 0.3);
        assert!(e.track_zone(at(145), 2, 502., 0., true, true).dwelling);
        assert_eq!(e.dwell_progress(at(145)), 0.0);
        assert_eq!(e.impact(), 0.0);
        assert!(!e.track_zone(at(334), 2, 502., 0., true, true).preview);
        assert!(e.track_zone(at(335), 2, 502., 0., true, true).preview);

        // Switching displays also clears reveal grace armed on the previous screen.
        let mut cross_grace = Edge::default();
        assert_eq!(cross_grace.track_zone(at(0), 1, 500., 2., true, false), Intent { reveal: true, preview: false, dwelling: false });
        cross_grace.arm_grace(at(0));
        assert!(cross_grace.in_grace(at(50)));
        assert!(cross_grace.track_zone(at(50), 2, 500., 20., false, true).dwelling);
        assert!(!cross_grace.in_grace(at(50)));

        // External lock/session reset wipes dwell, momentum, drift, and grace.
        let mut locked = Edge::default();
        locked.track_zone(at(0), 1, 500., 120., false, false);
        assert!(locked.track_zone(at(65), 1, 502., 0., true, true).dwelling);
        assert!(locked.track_zone(at(125), 1, 502., 0., true, true).dwelling);
        locked.reset();
        assert!(!locked.is_dwelling());
        assert_eq!(locked.dwell_progress(at(125)), 0.0);
        assert_eq!(locked.impact(), 0.0);
        assert_eq!(locked.drift(), 0.0);
        locked.arm_grace(at(125));
        assert!(locked.in_grace(at(200)));
        locked.reset();
        assert!(!locked.in_grace(at(200)));
        assert!(locked.track_zone(at(200), 1, 502., 0., true, true).dwelling);
        assert!(!locked.track_zone(at(389), 1, 502., 0., true, true).preview);
        assert!(locked.track_zone(at(390), 1, 502., 0., true, true).preview);
    }

    #[test]
    fn scheduling_is_local_and_idle_has_no_deadline() {
        let (mut a, mut b) = (OpticalClock::default(), OpticalClock::default());
        let t = Instant::now();
        use Demand::*;
        use OpticalPass::*;
        assert_eq!(a.schedule(t, Compact, false), Visible);
        assert_eq!(b.schedule(t, Expanded, false), Visible);
        assert_eq!(a.deadline(), Some(t + Duration::from_millis(65)));
        assert_eq!(b.deadline(), Some(t + Duration::from_millis(33)));
        let soon = t + Duration::from_millis(1);
        assert_eq!(a.schedule(soon, Compact, false), Idle);
        assert_eq!(b.schedule(soon, Suspended, true), Clear);
        assert_eq!(b.deadline(), None);
        assert_eq!(a.schedule(soon, Expanded, true), Visible);
        assert_eq!(b.schedule(soon, Compact, false), Visible);
    }

    #[test]
    fn static_probe_is_cancelled_by_a_desktop_change_or_suspension() {
        use Demand::*;
        use OpticalPass::*;
        let mut clock = OpticalClock::default();
        let t = Instant::now();
        assert_eq!(clock.schedule(t, Quiet, false), Visible);
        assert_eq!(clock.deadline(), Some(t + Duration::from_millis(500)));
        let soon = t + Duration::from_millis(10);
        assert_eq!(clock.schedule(soon, Quiet, false), Idle);
        clock.invalidate_quiet(soon);
        assert_eq!(clock.schedule(soon, Quiet, false), Visible);
        assert_eq!(clock.schedule(soon, Suspended, false), Clear);
        clock.invalidate_quiet(soon);
        assert_eq!(clock.deadline(), None);
    }

    #[test]
    fn a_fade_never_resamples_and_fullscreen_clears_it_once() {
        use Demand::*;
        use OpticalPass::*;
        let mut clock = OpticalClock::default();
        let t = Instant::now();
        for (demand, pass) in [(Compact, Visible), (Hidden, Idle), (Hidden, Idle), (Suspended, Clear), (Suspended, Idle)] {
            assert_eq!(clock.schedule(t, demand, true), pass);
            assert_eq!(clock.deadline().is_some(), demand == Compact);
        }
    }
}
