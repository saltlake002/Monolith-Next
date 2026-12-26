//! Deterministic scene decisions. No Win32, threads, persistence or serial I/O.
pub mod wire;
use std::time::{Duration, Instant};

pub const SCENES: [&str; 5] = ["MON", "AUD", "GAL", "AI", "TKN"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub preferred: u8,
    pub mode: u8,
    pub face: u8,
    pub dim: bool,
}

#[derive(Default)]
pub struct Context {
    pub ai_running: bool,
    pub hot: bool,
    pub playing: bool,
    pub gaming: bool,
    pub idle: bool,
}

pub enum Event {
    Select(u8),
    Face(u8),
    Touch { mode: Option<u8>, face: u8 },
    Enable(bool),
    Sample(Context),
    Disconnect,
    Applied(Target),
    Resume,
}

pub const MANUAL_HOLD_SECS: u64 = 8;

pub struct Director {
    pub desired: Target,
    pub reported: Option<Target>,
    pub label: &'static str,
    enabled: bool,
    manual: Option<Instant>,
    music: Option<Instant>,
    game: Option<Instant>,
    heat: Option<Instant>,
}

impl Director {
    pub fn new(mode: u8, face: u8, enabled: bool) -> Self {
        let mode = mode.min(4);
        Self {
            desired: Target {
                preferred: mode,
                mode,
                face: face.min(3),
                dim: false,
            },
            reported: None,
            label: if enabled { "ARMED" } else { "MANUAL" },
            enabled,
            manual: None,
            music: None,
            game: None,
            heat: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn reduce(&mut self, event: Event, now: Instant) {
        let t = &mut self.desired;
        let recent = |stamp: Option<Instant>, secs| {
            stamp.is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(secs))
        };
        match event {
            Event::Disconnect => self.reported = None,
            Event::Applied(actual) => self.reported = Some(actual),
            Event::Select(mode) => {
                t.preferred = mode.min(4);
                self.manual = self.enabled.then_some(now);
                t.mode = t.preferred;
                self.label = if self.enabled { "OVERRIDE" } else { "MANUAL" };
                t.dim = false;
            }
            Event::Face(face) => {
                t.face = face.min(3);
                self.reduce(Event::Select(0), now);
            }
            Event::Touch { mode, face } => {
                t.face = face.min(3);
                if let Some(mode) = mode {
                    self.reduce(Event::Select(mode), now);
                }
            }
            Event::Enable(enabled) => {
                self.enabled = enabled;
                self.manual = None;
                self.label = if enabled { "ARMED" } else { "MANUAL" };
                self.reduce(Event::Resume, now);
            }
            Event::Resume => {
                self.heat = None;
                self.music = None;
                self.game = None;
                t.mode = t.preferred;
                t.dim = false;
            }
            Event::Sample(c) if self.enabled => {
                if c.hot {
                    self.heat = Some(now);
                }
                if c.playing {
                    self.music = Some(now);
                }
                if c.gaming {
                    self.game = Some(now);
                }
                t.dim = false;
                // Keep sampling during a manual visit so expiry follows the current scene.
                (t.mode, self.label) = if recent(self.manual, MANUAL_HOLD_SECS) {
                    (t.preferred, "OVERRIDE")
                } else if c.ai_running {
                    (3, "AI · 04")
                } else if recent(self.game, 3) {
                    (0, "GAMING · MON")
                } else if recent(self.heat, 3) {
                    (0, "THERMAL ALERT")
                } else if recent(self.music, 6) {
                    (1, "MUSIC · AUD")
                } else if c.idle {
                    (2, "IDLE · CLOCK")
                } else {
                    (t.preferred, "DESKTOP")
                };
            }
            Event::Sample(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn touch_survives_thermal_and_reconnect() {
        let mut d = Director::new(0, 0, true);
        let start = Instant::now();
        let at = |s| start + Duration::from_secs(s);
        d.reduce(
            Event::Touch {
                mode: Some(3),
                face: 1,
            },
            start,
        );
        d.reduce(
            Event::Sample(Context {
                hot: true,
                ..Default::default()
            }),
            at(1),
        );
        assert_eq!(d.desired.mode, 3);
        d.reduce(Event::Applied(d.desired), at(2));
        assert_eq!(d.reported.unwrap().preferred, 3);
        d.reduce(Event::Disconnect, at(3));
        assert_eq!(d.reported, None);
        let idle = || {
            Event::Sample(Context {
                idle: true,
                ..Default::default()
            })
        };
        d.reduce(idle(), at(4));
        assert_eq!((d.desired.mode, d.desired.dim), (3, false));
        d.reduce(idle(), at(8));
        assert_eq!((d.desired.mode, d.desired.dim), (2, false));
        d.reduce(Event::Enable(false), at(9));
        assert_eq!((d.desired.mode, d.desired.dim), (3, false));
    }
    #[test]
    fn ai_then_game_override_every_other_scene_without_dimming() {
        let now = Instant::now();
        for mask in 0..32 {
            let mut d = Director::new(4, 0, true);
            let ai_running = mask & 1 != 0;
            let gaming = mask & 2 != 0;
            let hot = mask & 4 != 0;
            let playing = mask & 8 != 0;
            let idle = mask & 16 != 0;
            d.reduce(
                Event::Sample(Context {
                    ai_running,
                    gaming,
                    hot,
                    playing,
                    idle,
                }),
                now,
            );
            let mode = if ai_running {
                3
            } else if gaming || hot {
                0
            } else if playing {
                1
            } else if idle {
                2
            } else {
                4
            };
            assert_eq!(
                (d.desired.mode, d.desired.dim),
                (mode, false),
                "mask={mask}"
            );
        }
    }

    #[test]
    fn touch_and_studio_restart_the_same_manual_window() {
        let mut d = Director::new(1, 0, true);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let both = || {
            Event::Sample(Context {
                ai_running: true,
                gaming: true,
                ..Default::default()
            })
        };
        d.reduce(both(), start);
        assert_eq!(d.desired.mode, 3);
        d.reduce(Event::Select(4), start);
        d.reduce(both(), at(6000));
        assert_eq!(d.desired.mode, 4);
        d.reduce(
            Event::Touch {
                mode: Some(2),
                face: 0,
            },
            at(6500),
        );
        d.reduce(Event::Applied(d.desired), at(7000));
        d.reduce(both(), at(14499));
        assert_eq!((d.desired.mode, d.label), (2, "OVERRIDE"));
        d.reduce(both(), at(14500));
        assert_eq!((d.desired.mode, d.desired.preferred), (3, 2));
        d.reduce(Event::Enable(false), at(15000));
        d.reduce(both(), at(16000));
        assert_eq!(d.desired.mode, 2);
    }

    #[test]
    fn manual_expiry_uses_latest_activity_instead_of_previous_scene() {
        let mut d = Director::new(1, 0, true);
        let start = Instant::now();
        d.reduce(
            Event::Sample(Context {
                ai_running: true,
                ..Default::default()
            }),
            start,
        );
        d.reduce(Event::Select(2), start);
        d.reduce(
            Event::Sample(Context {
                gaming: true,
                ..Default::default()
            }),
            start + Duration::from_secs(7),
        );
        assert_eq!(d.desired.mode, 2);
        d.reduce(
            Event::Sample(Context::default()),
            start + Duration::from_secs(8),
        );
        assert_eq!(d.desired.mode, 0);
    }

    #[test]
    fn game_music_and_desktop_have_separate_deadlines() {
        let mut d = Director::new(4, 3, true);
        let now = Instant::now();
        d.reduce(
            Event::Sample(Context {
                gaming: true,
                playing: true,
                ..Default::default()
            }),
            now,
        );
        for (s, expected) in [(2, 0), (3, 1), (6, 4)] {
            d.reduce(
                Event::Sample(Context::default()),
                now + Duration::from_secs(s),
            );
            assert_eq!(d.desired.mode, expected);
        }
        d.reduce(Event::Face(2), now);
        assert_eq!((d.desired.preferred, d.desired.face), (0, 2));
    }
}
