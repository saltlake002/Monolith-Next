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

#[derive(Default)]
pub struct Edge {
    entered: Option<(isize, Instant)>,
    last: Option<(isize, Instant, f32, f32)>,
    anchor: Option<f32>,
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

    pub fn reset(&mut self) {
        self.entered = None;
        self.anchor = None;
        self.last = None;
        self.exit_drift = 0.;
        self.impact = 0.;
    }

    pub fn clear_grace(&mut self) {
        self.grace_until = None;
    }

    pub fn arm_grace(&mut self, now: Instant) {
        self.grace_until = Some(now + Self::REVEAL_GRACE);
        self.entered = None;
        self.anchor = None;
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
        let mut dx = 0.;
        let mut impact = 0.;
        let mut sweeping = false;
        if let Some((_, at, px, py)) = self.last.filter(|(id, at, ..)| *id == monitor && now.saturating_duration_since(*at) < Duration::from_millis(180)) {
            let dt = now.saturating_duration_since(at).as_secs_f32().max(0.008);
            dx = x - px;
            impact = ((py - y) / dt / 1400.).clamp(0., 1.);
            sweeping = dx.abs() > 9. && dx.abs() / dt > 330. && dx.abs() > (py - y).abs() * 1.3;
        }
        if sweeping || self.anchor.is_some_and(|a| (a - x).abs() > 15.) {
            self.reset();
        }
        let intent = if sweeping {
            Intent::default()
        } else {
            let reveal = in_reveal;
            if !in_preview || self.in_grace(now) {
                self.entered = None;
                self.anchor = None;
                Intent { reveal, preview: false, dwelling: false }
            } else {
                let preview = match self.entered {
                    Some((id, start)) if id == monitor => now.duration_since(start) >= Self::DWELL,
                    _ => {
                        self.entered = Some((monitor, now));
                        false
                    }
                };
                if preview {
                    self.entered = None;
                    self.anchor = None;
                }
                Intent { reveal, preview, dwelling: !preview }
            }
        };
        if intent.dwelling {
            if self.anchor.is_none() {
                self.impact = impact;
            }
            self.anchor.get_or_insert(x);
        } else {
            self.anchor = None;
            self.impact = impact;
        }
        self.exit_drift = dx.clamp(-18., 18.);
        self.last = Some((monitor, now, x, y));
        intent
    }
    pub fn drift(&self) -> f32 {
        self.exit_drift
    }
    pub fn impact(&self) -> f32 {
        self.impact
    }

    pub fn is_dwelling(&self) -> bool {
        self.entered.is_some()
    }

    /// Distances in logical pixels. A negative overhang means the pointer is inside the pill width.
    pub fn sample(&mut self, now: Instant, monitor: isize, depth: f32, overhang: f32) -> Intent {
        let reveal = (0.0..=6.0).contains(&depth);
        if !reveal || depth > 5.0 || overhang > 12.0 {
            self.reset();
            return Intent { reveal, preview: false, dwelling: false };
        }
        let preview = match self.entered {
            Some((id, start)) if id == monitor => now.duration_since(start) >= Self::DWELL,
            _ => {
                self.entered = Some((monitor, now));
                false
            }
        };
        if preview {
            self.reset();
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
