//! The program: one thread that waits, hears what happened, changes the state and repaints
//! what the change touched. Between events it sleeps.
use crate::icons::FACE;
use crate::jobs::{self, Link, Loader, Msg, StatsReq};
use crate::overlay::{in_the_middle, Overlay, Panel, Scene, Shown, Side, Slot};
use crate::state::*;
use crate::surface::Place;
use crate::views::topic;
use crate::win::{self, Call, Ev};
use monolith_session::{Desktop, Edge};
use smooth_compose::{Bitmap, Gfx};
use smooth_core::agents::{Agent, Phase};
use smooth_core::color::Palette;
use smooth_core::config::{Agents, Config, Glass, Hide, Island, Lang, MotionSpeed, MotionStyle, Seat};
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::stash::StashKind;
use smooth_core::store::{self, KeptTimer};
use smooth_core::usage::{self, Turn};
use smooth_core::{rect, Rect};
use smooth_motion::{Motion, Speed, Style};
use smooth_platform as os;
use smooth_platform::{audio, notify, taskbar, util, wins};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};
use windows::core::Result;
use windows::Win32::System::WinRT::*;
use windows::Win32::UI::WindowsAndMessaging::*;

mod profile;

/// Things that happen at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Minute,
    Second,
    Stats,
    Device,
    /// Something the pill shows has run out.
    Pill,
    Windows,
    /// Is anything covering a screen?
    Look,
    Tip,
    /// The pointer left a preview.
    Unhover,
    /// Nothing has come of what was started.
    Passing,
    /// Put what was chosen where the user was writing.
    Paste,
    /// The picture of a screenshot reaches the pill.
    Land,
    /// What is being dragged hangs straight again.
    Level,
    IslandEdge,
    /// The island has finished folding back; let it leave if it should hide.
    IslandRest,
    Apps,
    Files,
    Limits,
    Agents,
    Save,
    Restyle,
    Display,
    Trim,
    PinHud,
    AutoScroll,
}

/// After this many failures the taskbar comes back while we keep trying.
const GIVE_BACK: u32 = 3;
/// How long a login code is offered.
const CODE: Duration = Duration::from_secs(45);

/// What must be written to disk.
#[derive(Default)]
pub struct Unsaved {
    pub config: bool,
    pub stash: bool,
}

/// Something is being started. Until its window comes, the keyboard stays where it was, and that may be
/// with us. Windows lets the new window have it only sometimes: not after the next key, and that is
/// already the release of Enter; and not if a program hands the work to a copy that is running, as browsers do.
struct Passing {
    /// Who had the keyboard at the start, and who gets it back if nothing comes.
    holder: isize,
    before: isize,
    /// The windows that were open then.
    known: Vec<isize>,
}

pub struct Services {
    pub audio: Sender<audio::Cmd>,
    pub media: Option<crate::media_host::Service>,
    pub notes: Sender<notify::Cmd>,
    pub stats: Option<Sender<StatsReq>>,
    pub clips: Option<jobs::Clips>,
    pub loader: Loader,
}

/// How it was started.
#[derive(Clone, Copy, Default)]
pub struct Run {
    pub desktop_only: bool,
    pub display: bool,
    /// Beside the Windows taskbar: no keys taken, nothing hidden.
    pub trial: bool,
    /// Never take the keyboard; for automatic checks.
    pub hands_off: bool,
    /// Only on these screens: the first is bit 0. None of them means whatever the settings say.
    pub screens: u32,
}

pub struct App {
    pub(crate) perf: Option<profile::Profile>,
    bar_lease: Option<monolith_bridge::BarLease>,
    pub gfx: Rc<Gfx>,
    pub st: State,
    pub motion: Motion,
    pub run: Run,
    pub link: Link,
    rx: Receiver<Msg>,
    host: isize,
    pub to: Services,
    pub screens: Vec<Overlay>,
    pub shown: Shown,
    back: Option<What>,
    pub dirty: u32,
    timers: Vec<(Tick, Instant)>,
    pub unsaved: Unsaved,
    lister: wins::Lister,
    walls: HashMap<isize, Rc<Bitmap>>,
    /// How full each limit was at the last look: account, limit, length.
    used_up: HashMap<(String, String, i64), f32>,
    /// When T3 Code last wrote something.
    agents_at: Option<(u64, std::time::SystemTime)>,
    agents_refresh: Instant,
    agents_pending: bool,
    // The pointer and the keyboard.
    pub hover: Option<(isize, Slot, Option<Place>)>,
    /// Where it is, on which input window.
    pub pointer: Option<(isize, f32, f32)>,
    /// Where the last event had it, on the desktop.
    pub last: (i32, i32),
    /// Parts of a wheel step not used yet.
    pub turned: i32,
    pub grab: crate::input::Grab,
    pub focus: Option<(isize, Slot, Place)>,
    /// What the place with the focus is called.
    pub focus_name: String,
    /// The panel was opened by pointing, so it leaves with the pointer and never takes the keyboard.
    pub soft: bool,
    /// Whose keyboard it was before a panel took it.
    pub(crate) before: isize,
    active: bool,
    passing: Option<Passing>,
    // The world outside.
    /// Screens covered by something that is full screen, and those where a window reaches the bar.
    pub covered: Vec<isize>,
    front_full: bool,
    reached: Vec<isize>,
    /// The screen where the pointer called the bar back.
    pub revealed: Option<isize>,
    edge: Edge,
    control_requested: bool,
    pub game: bool,
    pub(crate) visible: bool,
    display_changing: bool,
    visibility: monolith_session::Visibility,
    capture_binding: win::CaptureBinding,
    listening: bool,
    /// The last notification shown, and when.
    said: (String, Instant),
    /// How many times in a row the screens could not be set up.
    failed: u32,
    // What was copied; see `clips`.
    pub pasting: Option<crate::clips::Pasting>,
    pub flight: Option<crate::clips::Flight>,
    pub capture: crate::capture::Capture,
    pub ocr: crate::ocr::Ocr,
    pub shots: smooth_core::stash::ShotOffers,
    /// The last version of a screenshot that is being drawn on.
    pub sketch: Option<u64>,
    /// What is being dragged into another program.
    pub taking: Option<crate::clips::Taking>,
    /// Bring what is selected into view after the next painting.
    pub reveal: bool,
    apps_at: Option<Instant>,
    /// How long to wait before each further look at them, the next one last.
    apps_again: Vec<u64>,
    quit: bool,
}

pub fn file(name: &str) -> PathBuf {
    util::data_dir().join(name)
}

impl App {
    pub fn new(run: Run) -> Result<App> {
        let _ = std::fs::create_dir_all(util::data_dir());
        let cfg = Config::load(&file("config.toml"));
        let look = util::system_look();
        win::register()?;
        let host = win::host()?;
        let (link, rx) = Link::new(host);
        let gfx = Gfx::new()?;
        let optics_link = link.clone();
        gfx.start_optics(move || optics_link.wake());
        gfx.shared.set_family(&cfg.look.font);
        let mut st = State::new(cfg, look);
        st.stash = store::load(&file("stash.json"));
        st.stash.repair();
        st.claude_ready = crate::install::claude_ready();
        st.autostart = crate::install::autostart();
        st.agent_present = monolith_bridge::agent_running();
        let media = st.cfg.home.media.then(|| crate::media_host::Service::start(&link));
        let clips = st.cfg.feeds.clipboard.then(|| jobs::clips(&link));
        let to = Services { audio: audio::start(link.post(Msg::Sound)), media, notes: notify::start(link.post(Msg::Notes)), stats: None, clips, loader: Loader::new(&link) };
        let mut a = App {
            bar_lease: None,
            gfx,
            st,
            motion: Motion::default(),
            run,
            link,
            rx,
            host,
            to,
            screens: vec![],
            shown: Shown::default(),
            back: None,
            dirty: topic::ALL,
            timers: vec![],
            unsaved: Unsaved::default(),
            lister: wins::Lister::default(),
            walls: HashMap::new(),
            used_up: HashMap::new(),
            agents_at: None,
            agents_refresh: Instant::now(),
            agents_pending: false,
            hover: None,
            pointer: None,
            last: (0, 0),
            turned: 0,
            grab: crate::input::Grab::None,
            focus: None,
            focus_name: String::new(),
            soft: false,
            before: 0,
            passing: None,
            active: false,
            covered: vec![],
            front_full: false,
            reached: vec![],
            revealed: None,
            edge: Edge::default(),
            control_requested: false,
            game: false,
            visible: true,
            display_changing: false,
            visibility: Default::default(),
            capture_binding: win::CaptureBinding::default(),
            listening: false,
            said: (String::new(), Instant::now()),
            failed: 0,
            pasting: None,
            flight: None,
            capture: Default::default(),
            ocr: Default::default(),
            shots: Default::default(),
            sketch: None,
            taking: None,
            reveal: false,
            apps_at: None,
            apps_again: vec![],
            quit: false,
            perf: profile::Profile::open(),
        };
        a.look();
        a.windows();
        a.build()?;
        a.take_over();
        if !a.run.trial && !a.run.hands_off && !a.run.desktop_only && !a.st.agent_present {
            let link = a.link.clone();
            util::thread("display startup", move || {
                if !case_subscreen_agent::scheduled_agent() {
                    link.send(Msg::StartCompanion);
                }
            });
        }
        // Everything else arrives while the bar is already there.
        wins::watch(a.link.post(Msg::Windows));
        os::apps::watch(a.link.post(|()| Msg::AppsChanged));
        a.refresh_apps();
        a.wallpaper();
        let now = Instant::now();
        for t in [Tick::Minute, Tick::Limits, Tick::Agents, Tick::Look] {
            a.at(t, now);
        }
        if a.st.agent_present {
            a.at(Tick::Stats, now);
        }
        a.arrived();
        if a.run.display {
            a.open(What::Settings(Page::Display), None, None);
        }
        a.after(Tick::Trim, 12_000);
        Ok(a)
    }

    // Time.

    /// Do this at `when`; an earlier appointment is kept.
    pub fn at(&mut self, t: Tick, when: Instant) {
        match self.timers.iter_mut().find(|x| x.0 == t) {
            Some(x) => x.1 = x.1.min(when),
            None => self.timers.push((t, when)),
        }
    }
    pub fn after(&mut self, t: Tick, ms: u64) {
        self.at(t, Instant::now() + Duration::from_millis(ms));
    }
    /// Do this `ms` from now, however often it was asked for before.
    pub fn later(&mut self, t: Tick, ms: u64) {
        self.cancel(t);
        self.after(t, ms);
    }
    pub fn cancel(&mut self, t: Tick) {
        self.timers.retain(|x| x.0 != t);
    }
    pub fn waiting(&self, t: Tick) -> bool {
        self.timers.iter().any(|x| x.0 == t)
    }

    pub fn main_loop(&mut self) {
        while !self.quit {
            let start = self.perf.as_ref().map(|_| Instant::now());
            let next = self.settle();
            if let (Some(perf), Some(start)) = (&mut self.perf, start) {
                perf.settled(start, &self.gfx, self.game, !self.visible);
            }
            // The compositor sends what was changed from inside `GetMessageW`. Waiting in any
            // other way, however similar, leaves its changes lying around until something else happens.
            unsafe {
                let mut m = MSG::default();
                let due = next.is_some_and(|t| t <= Instant::now());
                if !due {
                    let ms = next.map_or(60_000, |t| t.saturating_duration_since(Instant::now()).as_millis().min(60_000) as u32 + 1);
                    SetTimer(Some(util::hwnd(self.host)), 1, ms, None);
                    if GetMessageW(&mut m, None, 0, 0).0 <= 0 {
                        self.quit = true;
                    }
                    // Without this the key that wakes us up types nothing.
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    if m.message == WM_QUIT {
                        self.quit = true;
                    }
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
            while let Some(e) = win::next() {
                self.event(e);
            }
            self.link.awake();
            while let Ok(m) = self.rx.try_recv() {
                self.message(m);
            }
            let now = Instant::now();
            let due: Vec<Tick> = self.timers.iter().filter(|t| t.1 <= now).map(|t| t.0).collect();
            for t in due {
                self.cancel(t);
                if let Some(perf) = &mut self.perf {
                    perf.timer(t);
                }
                self.tick(t);
            }
        }
        self.leave();
    }

    pub(crate) fn desktop(&self) -> Desktop<'_> {
        Desktop { active: self.visible && !self.display_changing && !self.game && !self.run.hands_off, covered: &self.covered }
    }

    pub fn request_capture(&mut self) {
        let (x, y) = util::cursor();
        let id = util::monitor_at(x, y);
        let top = self.st.wins.iter().find(|w| w.monitor == id && !w.minimized);
        if self.desktop().available(id)
            && (self.run.screens == 0 || self.screen(id).is_some())
            && wins::fullscreen(wins::foreground()) != Some(id)
            && !top.is_some_and(|w| wins::fullscreen(w.hwnd) == Some(id))
        {
            if let Some(m) = self.screen(id).map(|s| s.m.clone()).or_else(|| util::monitors().into_iter().find(|m| m.id == id)) {
                self.start_capture(m);
            }
        }
    }
    fn control_target(&self) -> Option<isize> {
        let (x, y) = util::cursor();
        let pointer = self.screen(util::monitor_at(x, y)).map(|s| s.m.id);
        let foreground = if pointer.is_none() {
            let front = wins::foreground();
            self.st.wins.iter().find(|w| w.hwnd == front).and_then(|w| self.screen(w.monitor)).map(|s| s.m.id)
        } else {
            None
        };
        self.desktop().control_target(pointer, foreground)
    }

    fn sync_input(&mut self) {
        let available = self.screens.iter().any(|s| self.desktop().available(s.m.id));
        // RegisterHotKey is global. A video on another output must not disable this one.
        let requested = available && !self.run.trial;
        if self.control_requested != requested {
            self.control_requested = requested;
            self.st.control_key = win::control_hotkey(self.host, requested);
            self.dirty |= topic::VIEW;
        }
        // Do not consume the screenshot shortcut while a foreground fullscreen
        // application owns the keyboard, even with a free secondary monitor.
        let capture = self.desktop().active && !self.run.trial && !self.capture.editing() && !self.front_full;
        let key = self.capture_binding.sync(self.host, capture);
        if self.st.capture_key != key {
            self.st.capture_key = key;
            self.dirty |= topic::VIEW;
        }
        if !self.capture.scrolling() || !self.desktop().active {
            self.cancel(Tick::AutoScroll);
        }
        if available && !self.capture.editing() {
            let cadence = if self.panel().is_some() || self.shown.menu.is_some() || self.edge.is_dwelling() { 33 } else { 65 };
            self.after(Tick::IslandEdge, cadence);
        } else {
            self.reset_edge(false);
            self.cancel(Tick::IslandEdge);
        }
    }

    /// Repaint what changed and find out when something happens next.
    fn settle(&mut self) -> Option<Instant> {
        for s in &mut self.screens {
            s.capture_hidden(self.capture.editing() || !self.visible, self.game);
        }
        self.sync_input();
        if self.dirty != 0 {
            self.st.schedule_pill(Instant::now());
            self.aside();
            let dirty = std::mem::take(&mut self.dirty);
            self.refresh(dirty);
        }
        let now = Instant::now();
        let mut next = None::<Instant>;
        for s in &mut self.screens {
            let active = self.visible && !self.display_changing && !self.game && !self.capture.editing() && !self.covered.contains(&s.m.id);
            let expanded = [&self.shown.panel, &self.shown.menu].into_iter().flatten().any(|p| p.monitor == s.m.id);
            if let Some(t) = s.tick(now, active, expanded) {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        }
        self.timers.iter().map(|t| t.1).chain(next).min()
    }

    fn refresh(&mut self, dirty: u32) {
        let mut failed = false;
        for s in &mut self.screens {
            if s.defer_refresh(!self.visible || self.game || self.capture.editing(), dirty) {
                continue;
            }
            if let Some(perf) = &mut self.perf {
                perf.refreshes += 1;
            }
            failed |= s.refresh(&self.st, self.motion, &self.shown, dirty).is_err();
        }
        // The graphics device can be taken away at any time: a driver update, a crash, sleep.
        if failed && self.gfx.recover() {
            self.restyle();
            for s in &mut self.screens {
                let _ = s.refresh(&self.st, self.motion, &self.shown, topic::ALL);
            }
        }
        let wanted: Vec<String> = self.st.wanted.borrow_mut().drain().collect();
        self.take_off();
        if std::mem::take(&mut self.reveal) {
            if let Some((n, slot)) = self.front() {
                let _ = self.screens[n].with(&self.st, self.motion, slot, |cx, s| {
                    let what = s.what.clone();
                    s.page.reveal(cx, &what)
                });
            }
        }
        if !wanted.is_empty() {
            self.thin_out();
        }
        for k in wanted {
            // Remember that it is on its way, or it would be asked for with every repaint.
            if self.st.icons.borrow_mut().insert(k.clone(), None).is_none() {
                self.to.loader.load(k);
            }
        }
        self.check_focus();
        self.demand();
    }

    /// Start and stop whatever costs something, depending on what is on show.
    fn demand(&mut self) {
        let bar = self.visible && !self.game && self.screens.iter().any(|s| s.side.shows_pill());
        let widget = match self.shown.panel.as_ref().map(|p| &p.what) {
            Some(What::AiActivity) => Some(Island::Ai),
            Some(What::Widget(i)) => Some(*i),
            _ => None,
        };
        let measured = |i: &Island| matches!(i, Island::Ai | Island::Memory | Island::Cpu | Island::Disk | Island::Network);
        let awake = self.visible && !self.game;
        let control = awake && matches!(self.panel(), Some(What::Settings(Page::Display) | What::Control));
        if control && !self.waiting(Tick::Device) {
            self.after(Tick::Device, 0);
        }
        let stats = self.visible && !self.game && !self.capture.editing() && (control || widget.is_some_and(|i| measured(&i)) || bar);
        let ai_watch = self.visible && !self.game && !self.capture.editing() && !stats && (self.st.agent_present || self.st.stats.activity.is_some());
        if (stats || ai_watch) && !self.waiting(Tick::Stats) {
            // Real numbers as soon as possible: the processor's load needs two looks.
            self.after(
                Tick::Stats,
                if ai_watch {
                    1000
                } else if self.st.cpu.len() < 2 {
                    250
                } else if widget.is_some() || control || self.st.stats.activity.is_some_and(|a| a.active > 0) {
                    1000
                } else {
                    2000
                },
            );
        } else if !stats && !ai_watch {
            self.cancel(Tick::Stats);
        }
        // The second hand: a running timer, or a song that is being looked at.
        let music_open = matches!(self.panel(), Some(What::Control | What::Music));
        let playing = self.st.track.as_ref().is_some_and(|t| t.playing);
        let running = self.st.timer.as_ref().filter(|t| t.paused.is_none()).map(|t| t.left());
        if let Some(left) = running {
            let ms = left.subsec_millis() as u64 + 2;
            self.after(
                Tick::Second,
                if !awake {
                    left.as_millis() as u64 + 1
                } else if ms > 990 || left.is_zero() {
                    1
                } else {
                    ms
                },
            );
        } else if awake && music_open && playing {
            self.after(Tick::Second, 1000);
        }
        // When does what the pill shows run out?
        let now = Instant::now();
        let ends = [
            self.st.volume_until,
            self.st.toast.as_ref().map(|t| t.until),
            self.st.code.as_ref().map(|c| c.until),
            self.st.shot.map(|s| s.until),
            self.st.music_peek_until,
            self.st.ai_peek_until,
            self.st.music_hold_until,
            self.st.ai_hold_until,
        ];
        if let Some(t) = ends.into_iter().flatten().filter(|t| *t > now).min() {
            self.cancel(Tick::Pill);
            self.at(Tick::Pill, t);
        }
        let dance = self.visible && !self.game && !self.capture.editing() && playing && !self.motion.reduced && self.screens.iter().any(|s| s.has_wave());
        if dance != self.listening {
            self.listening = dance;
            if dance {
                audio::listen(self.link.post(Msg::Levels));
            } else {
                audio::stop_listening();
                for s in &self.screens {
                    s.levels(&[0.0; 5], Duration::from_millis(250));
                }
            }
        }
    }

    fn tick(&mut self, t: Tick) {
        match t {
            Tick::Minute => {
                self.st.now = util::local_now();
                self.dirty |= topic::CLOCK;
                self.after(Tick::Minute, (60 - self.st.now.rem_euclid(60)) as u64 * 1000 + 20);
            }
            Tick::Second => {
                if self.st.timer.as_ref().is_some_and(|t| t.paused.is_none() && t.left().is_zero()) {
                    self.timer_done();
                }
                self.dirty |= topic::TIMER | if self.panel() == Some(&What::Control) { topic::MEDIA } else { 0 };
            }
            Tick::Windows | Tick::Look if !self.visible => {}
            Tick::Device | Tick::Agents | Tick::Limits | Tick::Tip if !self.visible || self.game => {}
            Tick::Device => {
                if matches!(self.panel(), Some(What::Settings(Page::Display) | What::Control)) {
                    let pair = monolith_bridge::DisplayState::with_publisher();
                    let next = pair.map(|(device, _)| device);
                    let scene = pair.and_then(|(_, pid)| monolith_bridge::SceneInfo::latest(pid));
                    let present = next.is_some() || monolith_bridge::agent_running();
                    if next != self.st.display || scene != self.st.scene || present != self.st.agent_present {
                        if next.is_none() || (self.st.display.is_some_and(|d| d.connected) && next.is_some_and(|d| !d.connected)) {
                            self.st.panel_light = None;
                            if matches!(self.grab, crate::input::Grab::Slide(Slide::PanelLight, ..)) {
                                self.grab = crate::input::Grab::None;
                                win::capture(None);
                            }
                        } else if self.panel() != Some(&What::Control) && next.is_some_and(|s| s.connected) && self.st.display.is_none_or(|s| !s.connected) {
                            monolith_bridge::Choice::ReadGallery.send();
                        }
                        self.st.agent_present = present;
                        self.st.display = next;
                        self.st.scene = scene;
                        self.dirty |= topic::VIEW;
                    }
                    self.after(Tick::Device, 500);
                }
            }
            Tick::Stats if !self.visible || self.game || self.capture.editing() => {}
            Tick::Stats => {
                let bar = self.visible && !self.game && self.screens.iter().any(|s| s.side.shows_pill());
                let widget = match self.shown.panel.as_ref().map(|p| &p.what) {
                    Some(What::AiActivity) => Some(Island::Ai),
                    Some(What::Widget(i)) => Some(*i),
                    _ => None,
                };
                let control = matches!(self.panel(), Some(What::Settings(Page::Display) | What::Control));
                let ai_watch = !bar && !control && widget.is_none() && (self.st.agent_present || self.st.stats.activity.is_some());
                let want =
                    |i: Island| widget == Some(i) || bar && matches!(i, Island::Cpu | Island::Ai) || control && matches!(i, Island::Ai | Island::Cpu | Island::Memory) || ai_watch && i == Island::Ai;
                let mask = os::stats::SampleMask { ai: want(Island::Ai), cpu: want(Island::Cpu), mem: want(Island::Memory), disks: want(Island::Disk), net: want(Island::Network) };
                if mask != os::stats::SampleMask::default() {
                    let top = match widget {
                        Some(Island::Memory) => Some(true),
                        Some(Island::Cpu) => Some(false),
                        _ => None,
                    };
                    let tx = self.to.stats.get_or_insert_with(|| jobs::stats(&self.link));
                    let _ = tx.send(StatsReq { mask, top });
                }
            }
            Tick::Pill => {
                let now = Instant::now();
                if self.st.toast.as_ref().is_some_and(|t| t.until <= now) {
                    self.st.toast = None;
                }
                if self.st.code.as_ref().is_some_and(|c| c.until <= now) {
                    self.st.code = None;
                    if self.soft && self.panel() == Some(&What::Code) {
                        self.close(false);
                    }
                }
                if self.st.music_peek_until.is_some_and(|t| t <= now) {
                    if self.st.hovered_island == Some(Island::Music) || self.panel() == Some(&What::Music) {
                        self.st.music_peek_until = Some(now + Duration::from_secs(2));
                    } else {
                        self.st.music_peek_until = None;
                    }
                }
                if self.st.ai_peek_until.is_some_and(|t| t <= now) {
                    if self.st.hovered_island == Some(Island::Ai) {
                        self.st.ai_peek_until = Some(now + Duration::from_secs(2));
                    } else {
                        self.st.ai_peek_until = None;
                    }
                }
                if self.st.music_hold_until.is_some_and(|t| t <= now) {
                    self.st.music_hold_until = None;
                }
                if self.st.ai_hold_until.is_some_and(|t| t <= now) {
                    self.st.ai_hold_until = None;
                }
                self.shot_expires();
                self.dirty |= topic::PILL | topic::NOTES;
            }
            Tick::Paste => self.go_on_pasting(),
            Tick::Land => self.land(),
            Tick::Level => self.level(),
            Tick::Windows => {
                self.windows();
                self.look_around();
            }
            Tick::Passing => {
                if let Some(p) = self.passing.take() {
                    let ours = self.screens.iter().any(|s| s.input == p.holder);
                    if ours && wins::foreground() == p.holder && self.shown.panel.is_none() && wins::exists(p.before) {
                        wins::activate(p.before);
                    }
                }
            }
            Tick::Look => {
                if let Some(bar) = &self.bar_lease {
                    bar.publish(self.st.single_player());
                }
                let present = monolith_bridge::agent_running();
                if present != self.st.agent_present {
                    self.st.agent_present = present;
                    if present && self.visible && !self.game && !self.capture.editing() {
                        self.after(Tick::Stats, 0);
                    }
                }
                if self.visible {
                    self.look_around();
                    self.after(Tick::Look, 2000);
                }
            }
            Tick::Tip => self.show_tip(),
            Tick::Unhover => {
                if self.soft {
                    self.close(false);
                }
            }
            Tick::AutoScroll => {
                if self.capture.scrolling() {
                    if let Some(ms) = self.auto_scroll_tick() {
                        self.after(Tick::AutoScroll, ms);
                    } else if !self.capture.editing() {
                        self.dirty |= topic::VIEW;
                        self.after(Tick::Look, 0);
                    }
                }
            }
            Tick::IslandEdge => self.island_edge(),
            Tick::IslandRest => self.aside(),
            Tick::Apps => {
                self.apps_at = None;
                self.refresh_apps();
                if let Some(ms) = self.apps_again.pop() {
                    self.after(Tick::Apps, ms);
                }
            }
            Tick::Files => {
                let q = self.st.draft(Field::Search).trim().to_string();
                if self.st.cfg.search.files && q.chars().count() >= 2 {
                    jobs::files(&self.link, q);
                }
            }
            Tick::Limits => {
                jobs::limits(&self.link, &self.st.cfg.ai);
                self.after(Tick::Limits, 60_000);
            }
            Tick::Agents if self.st.cfg.alerts.agents != Agents::Off => {
                if self.visible {
                    let now = smooth_platform::agents::root().and_then(|r| smooth_platform::agents::stamp(&r));
                    // A writer can keep the WAL open without updating its timestamp.
                    // Coalesce reads and bound the delay even if the file size is stable.
                    if !self.agents_pending
                        && (now != self.agents_at || now.is_some() && (Instant::now() >= self.agents_refresh || matches!(self.panel(), Some(What::AiActivity | What::Widget(Island::Ai)))))
                    {
                        self.agents_at = now;
                        self.agents_refresh = Instant::now() + Duration::from_secs(5);
                        self.agents_pending = true;
                        jobs::agents(&self.link);
                    }
                    self.after(Tick::Agents, 2000);
                }
            }
            Tick::Agents => {
                (self.agents_at, self.st.agents) = (None, None);
                self.dirty |= topic::APPS | topic::PILL;
            }
            Tick::Save => self.save(),
            Tick::Restyle => self.restyle(),
            Tick::Display if !self.visible => self.display_changing = true,
            Tick::Display => {
                self.display_changing = false;
                self.rebuild();
            }
            Tick::Trim => {
                if !self.visible || self.game || self.shown.panel.is_none() {
                    self.thin_out();
                    self.gfx.trim();
                    util::give_back();
                }
            }
            Tick::PinHud => {
                if let Some(next) = self.capture.tick_pin_hud(Instant::now()) {
                    self.at(Tick::PinHud, next);
                }
            }
        }
    }

    // What the system says.

    fn event(&mut self, e: Ev) {
        match e {
            Ev::Active(h, on) => {
                if !self.screens.iter().any(|s| s.input == h) {
                    return;
                }
                if !on {
                    let front = wins::foreground();
                    if self.screens.iter().any(|s| s.input == front) {
                        return;
                    }
                }
                self.active = on;
                // Clicking anywhere else closes what is open.
                if !on && !self.soft && self.shown.panel.is_some() {
                    self.close(false);
                } else if !on {
                    self.close_menu();
                }
            }
            Ev::Shell(code, h) => self.shell(code, h),
            Ev::Clipboard => {
                if self.st.cfg.feeds.clipboard {
                    let tx = self.to.clips.get_or_insert_with(|| jobs::clips(&self.link));
                    tx.changed();
                }
            }
            Ev::Settings(what) => {
                // SPI_SETDESKWALLPAPER
                if what == 0x14 {
                    self.wallpaper();
                }
                let look = util::system_look();
                if look != self.st.look {
                    self.st.look = look;
                    self.look();
                    self.restyle();
                    self.wallpaper();
                }
                if !self.display_changing {
                    self.after(Tick::Display, 400);
                }
            }
            Ev::Display => {
                self.capture.clamp_pins();
                self.sync_pins_visible();
                self.display_changing = true;
                self.later(Tick::Display, 400);
            }
            Ev::Capture(id) if self.capture_binding.accepts(id) => self.request_capture(),
            Ev::Capture(_) => {}
            Ev::PinMenu(h) => self.open_pin_menu(h),
            Ev::Snip(h, e) => {
                let was = self.capture.editing();
                self.capture_event(h, e);
                if was && !self.capture.editing() {
                    self.dirty |= topic::VIEW;
                    self.after(Tick::Look, 0);
                }
            }
            Ev::Control if self.capture.editing() => {}
            Ev::Resumed => {
                self.display_changing = true;
                self.later(Tick::Display, 800);
                self.after(Tick::Minute, 0);
            }
            Ev::Visibility(e) => {
                let on = self.visibility.update(e);
                if self.visible == on {
                    return;
                }
                self.visible = on;
                self.ocr.set_active(on);
                if on {
                    if self.display_changing {
                        self.after(Tick::Display, 0);
                    }
                    self.after(Tick::Windows, 0);
                    self.after(Tick::Look, 2000);
                } else {
                    self.capture.cancel(false);
                    self.close(false);
                    self.drop_shot();
                    self.st.clear_notifications();
                    self.cancel(Tick::Windows);
                    self.cancel(Tick::Look);
                }
                self.sync_background();
            }
            Ev::Power => {}
            Ev::Control => {
                if let Some(monitor) = self.control_target().filter(|_| self.st.control_key) {
                    if self.is_open(&What::Control, monitor) {
                        self.close(true);
                    } else {
                        self.open(What::Control, Some(monitor), None);
                    }
                }
            }
            Ev::Ending => {
                self.capture.reset();
                self.save();
            }
            Ev::Call(Call::Display) => self.open(What::Settings(Page::Display), None, None),
            Ev::Call(Call::Quit) => self.quit(),
            Ev::Call(Call::Show) => self.open(What::Settings(Page::General), None, None),
            Ev::Drop(h, files, text) => self.dropped(h, files, text),
            Ev::Drag(h, at) => self.dragged(h, at),
            e => self.input(e),
        }
    }

    fn shell(&mut self, code: u32, h: isize) {
        const ACTIVATED: [u32; 2] = [4, 0x8004];
        const FLASH: u32 = 0x8006;
        if !self.visible {
            return;
        }
        if code == FLASH {
            self.pass_to(h);
            return;
        }
        if ACTIVATED.contains(&code) {
            self.activated();
            if self.capture.editing() || self.game || wins::fullscreen(wins::foreground()).is_some() {
                self.after(Tick::Windows, 0);
                return;
            }
            for s in &self.screens {
                s.raise();
            }
        }
        self.after(Tick::Windows, 40);
    }
    /// Something is about to be started: its window is to have the keyboard.
    pub fn expect(&mut self) {
        let known = self.st.wins.iter().filter(|w| !w.minimized).map(|w| w.hwnd).collect();
        let holder = wins::foreground();
        self.passing = Some(Passing { holder, before: self.before, known });
        // Started from the bar, the keyboard is with another program, where somebody may go on typing.
        let ours = self.screens.iter().any(|s| s.input == holder);
        self.later(Tick::Passing, if ours { 15_000 } else { 5000 });
        wins::let_forward();
    }
    /// This is the window that was started, or one that wants to come forward and may not.
    fn pass_to(&mut self, h: isize) -> bool {
        let Some(p) = self.passing.take() else { return false };
        self.cancel(Tick::Passing);
        // Somebody else has the keyboard by now, most likely the right one.
        let still = wins::foreground() == p.holder && h != p.holder;
        if still {
            wins::activate(h);
        }
        still
    }
    /// Another window came to the front.
    fn activated(&mut self) {
        let h = wins::root_owner(wins::foreground());
        if self.screens.iter().any(|s| s.input == h) || h == 0 {
            return;
        }
        if self.st.active != h {
            self.st.active = h;
            self.dirty |= topic::APPS;
        }
    }

    pub fn message(&mut self, m: Msg) {
        let st = &mut self.st;
        match m {
            Msg::StartCompanion => {
                if let Err(e) = crate::start_agent() {
                    self.say("Monolith", &e.to_string());
                }
            }
            Msg::Track(id, t) => {
                if self.to.media.as_ref().is_none_or(|m| m.id != id) {
                    return;
                }
                let was_playing = st.track.as_ref().is_some_and(|x| x.playing);
                let old_key = st.track.as_ref().map(|x| (x.app.clone(), x.title.clone(), x.artist.clone()));
                let new = t.as_ref().and_then(|t| t.cover.clone());
                match new {
                    Some(p) => {
                        if !st.cover.as_ref().is_some_and(|c| std::sync::Arc::ptr_eq(&c.0, &p)) {
                            st.cover = Some((p.clone(), Bitmap::new(p.w, p.h, p.bgra.clone())));
                        }
                    }
                    None => st.cover = None,
                }
                st.track = t;
                let now = Instant::now();
                let now_playing = st.track.as_ref().is_some_and(|x| x.playing);
                let new_key = st.track.as_ref().map(|x| (x.app.clone(), x.title.clone(), x.artist.clone()));
                if now_playing {
                    st.music_hold_until = None;
                    if (!was_playing || old_key != new_key) && self.visible && !self.game && st.cfg.home.media && !self.quiet() {
                        self.st.music_peek_until = Some(now + Duration::from_secs(4));
                        self.dirty |= topic::PILL;
                    }
                } else if was_playing && self.visible && !self.game && st.cfg.home.media {
                    self.st.music_hold_until = Some(now + Duration::from_millis(2200));
                    self.dirty |= topic::PILL;
                }
                if let Some(bar) = &self.bar_lease {
                    bar.publish(self.st.single_player());
                }
                self.dirty |= topic::MEDIA;
            }
            Msg::Levels(v) => {
                st.levels = v;
                for s in self.screens.iter().filter(|s| s.has_wave()) {
                    s.levels(&v, Duration::from_millis(60));
                }
            }
            Msg::Sound(s) => {
                // While a slider is being dragged it knows better.
                let mine = matches!(&self.grab, crate::input::Grab::Slide(Slide::Volume, ..));
                if !mine && st.sound != s {
                    st.sound = s;
                    self.dirty |= topic::SOUND;
                }
            }
            Msg::Notes(e) => self.notes(e),
            Msg::Windows(_) if !self.visible => {}
            Msg::Windows(wins::Change::Moved) if self.game => {}
            Msg::Windows(wins::Change::List) => self.after(Tick::Windows, 40),
            Msg::Windows(change @ (wins::Change::Foreground | wins::Change::Moved)) => {
                self.after(Tick::Look, if matches!(change, wins::Change::Moved) { 60 } else { 0 });
                let now = Instant::now();
                for screen in &mut self.screens {
                    screen.background_changed(now);
                }
            }
            Msg::Stats(s, top) => {
                let was_active = st.stats.activity.is_some_and(|a| a.active > 0);
                let was_attn = st.ai_attention();
                st.cpu.push_back(s.cpu);
                if let Some(v) = s.hardware.and_then(|h| h.gpu) {
                    st.gpu.push_back((v / 100.).clamp(0., 1.));
                    if st.gpu.len() > 60 {
                        st.gpu.pop_front();
                    }
                } else {
                    st.gpu.clear();
                }
                st.traffic.push_back((s.down as f32, s.up as f32));
                while st.cpu.len() > 60 {
                    st.cpu.pop_front();
                }
                while st.traffic.len() > 60 {
                    st.traffic.pop_front();
                }
                if st.stats.activity != s.activity || st.stats.tasks != s.tasks {
                    self.dirty |= topic::LIMITS;
                }
                st.stats = s;
                if let Some(t) = top {
                    st.top = t;
                }
                let now_active = st.stats.activity.is_some_and(|a| a.active > 0);
                let now_attn = st.ai_attention();
                let now = Instant::now();
                if now_active || now_attn {
                    st.ai_hold_until = None;
                }
                if (was_active != now_active || was_attn != now_attn) && self.st.cfg.alerts.agents != Agents::Off {
                    self.agents_refresh = now;
                    self.after(Tick::Agents, 0);
                }
                if self.visible && !self.game && !self.quiet() {
                    if !was_attn && now_attn {
                        self.st.ai_peek_until = Some(now + Duration::from_secs(8));
                        self.dirty |= topic::PILL;
                    } else if !was_active && now_active {
                        self.st.ai_peek_until = Some(now + Duration::from_secs(4));
                        self.dirty |= topic::PILL;
                    } else if was_active && !now_active {
                        self.st.ai_hold_until = Some(now + Duration::from_millis(2500));
                        if self.st.stats.tasks.is_some_and(|t| t.phase == monolith_bridge::TaskPhase::Finished) {
                            self.st.ai_peek_until = Some(now + Duration::from_secs(4));
                        }
                        self.dirty |= topic::PILL;
                    }
                }
                self.dirty |= topic::STATS;
            }
            Msg::Copied(sequence, c) => {
                let Some(mut c) = c.publish() else { return };
                // A late external thumbnail must not cover a newer native capture.
                if sequence != os::clipboard::sequence() || !self.visible {
                    c.small = None;
                }
                self.copied(c)
            }
            Msg::Archived(image, c) => {
                if let Some(c) = c.publish() {
                    self.archived(image, c);
                }
            }
            Msg::Dragged => self.drag_on(),
            Msg::Taken(yes) => self.taken(yes),
            Msg::PinSaved(result) => self.pin_saved(result),
            Msg::Icon(k, p) => {
                // Whatever is still in use will be asked for again.
                if st.icons.borrow().len() > 500 {
                    st.icons.borrow_mut().clear();
                }
                st.icons.borrow_mut().insert(k, p.map(|p| Bitmap::new(p.w, p.h, p.bgra)));
                self.dirty |= topic::ICONS;
            }
            Msg::Apps(v) => {
                if st.apps == v {
                    return;
                }
                let gone: Vec<String> = st.apps.iter().map(|a| a.id.clone()).filter(|id| !v.iter().any(|a| a.id == *id)).collect();
                if !gone.is_empty() {
                    let mut icons = st.icons.borrow_mut();
                    for id in &gone {
                        icons.remove(id);
                    }
                    self.dirty |= topic::ICONS;
                }
                st.apps = v;
                self.windows();
                self.refresh_search();
                self.dirty |= topic::APPS | topic::SEARCH;
            }
            Msg::AppsChanged => {
                self.apps_changed(1200);
            }
            Msg::Name(exe, name) => {
                st.names.insert(exe, name);
                self.dirty |= topic::APPS | topic::STATS;
            }
            Msg::Files(q, v) => {
                if st.draft(Field::Search).trim() == q {
                    st.results.retain(|h| !matches!(h.icon, IconRef::File(_)));
                    st.results.extend(v.iter().map(crate::search::file_hit));
                    crate::search::sort(&mut st.results);
                    st.selected = st.selected.min(st.results.len().saturating_sub(1));
                    self.dirty |= topic::SEARCH;
                }
            }
            Msg::Limits(accounts, found) => {
                if st.accounts != accounts || st.found != found {
                    (st.accounts, st.found) = (accounts, found);
                    self.dirty |= topic::LIMITS;
                }
                self.limits();
            }
            Msg::Agents(now) => {
                self.agents_pending = false;
                if st.cfg.alerts.agents == Agents::Off {
                    return;
                }
                if now.is_none() && self.agents_at.is_some() {
                    self.agents_refresh = Instant::now() + Duration::from_secs(4);
                }
                if now != st.agents {
                    self.agents(now);
                }
            }
            Msg::Wallpaper(blurred) => {
                self.walls = blurred.into_iter().map(|(id, p)| (id, Bitmap::new(p.w, p.h, p.bgra))).collect();
                if !self.walls.is_empty() {
                    self.restyle();
                }
            }
            Msg::Picked(p) => self.picked(p),
            Msg::SnapControls(gen, extra) => self.capture.merge_uia(gen, extra),
            Msg::Words(id, words) => self.words_ready(id, words),
            Msg::OcrResult(text) => self.ocr_result(text),
        }
    }

    // The desktop around.

    /// Everything about how it looks: language, monochrome palette, motion.
    pub fn look(&mut self) {
        let (cfg, sys) = (&self.st.cfg, self.st.look);
        smooth_core::i18n::set_locale(match cfg.general.language {
            Lang::Auto => sys.locale,
            Lang::En => smooth_core::i18n::Locale::En,
            Lang::Zh => smooth_core::i18n::Locale::Zh,
        });
        self.motion = Motion {
            style: if cfg.look.style == MotionStyle::Calm { Style::Calm } else { Style::Springy },
            speed: match cfg.look.speed {
                MotionSpeed::Relaxed => Speed::Relaxed,
                MotionSpeed::Normal => Speed::Normal,
                MotionSpeed::Snappy => Speed::Snappy,
            },
            reduced: !sys.animations,
        };
        self.st.pal = Palette::new(cfg.look.tint);
    }
    /// Without transparency in Windows there is nothing to blur.
    fn solid(&self) -> bool {
        !self.st.look.transparency || self.st.cfg.look.glass == Glass::Solid
    }
    fn wallpaper_glass(&self) -> bool {
        self.st.cfg.look.glass == Glass::Wallpaper || (self.st.cfg.look.glass == Glass::Live && !util::win11())
    }
    pub fn restyle(&mut self) {
        let solid = self.solid();
        let use_wall = self.wallpaper_glass();
        for s in &mut self.screens {
            let wall = self.walls.get(&s.m.id).filter(|_| use_wall);
            let _ = s.restyle(&self.st, self.motion, solid, wall);
        }
        self.dirty = topic::ALL;
    }
    pub fn wallpaper(&self) {
        if !self.wallpaper_glass() {
            return;
        }
        let v = self.screens.iter().map(|s| (s.m.id, s.m.x, s.m.y, s.m.w, s.m.h)).collect();
        jobs::wallpaper(&self.link, v);
    }

    fn monitors(&self) -> Vec<util::Monitor> {
        let all = util::monitors();
        match self.run.screens {
            0 if self.st.cfg.bar.all_screens => all,
            0 => all.into_iter().take(1).collect(),
            bits => all.into_iter().enumerate().filter(|(n, _)| bits >> n & 1 == 1).map(|m| m.1).collect(),
        }
    }
    fn build(&mut self) -> Result<()> {
        self.edge.reset();
        self.screens.clear();
        for m in self.monitors() {
            self.screens.push(Overlay::new(&self.gfx, &self.st, &m, !self.visible || self.game)?);
        }
        for s in &self.screens {
            crate::drop::accept(s.input);
        }
        self.st.monitor = self.screens.first().map_or(0, |s| s.m.id);
        let px = if self.screens.iter().any(|s| s.scale > 1.55) { 96 } else { 64 };
        if crate::icons::SIZE.swap(px, Relaxed) != px {
            self.st.icons.borrow_mut().clear();
        }
        self.restyle();
        self.reserve();
        Ok(())
    }
    /// Screens came, went or changed size.
    fn rebuild(&mut self) {
        let same = {
            let now = self.monitors();
            now.len() == self.screens.len() && now.iter().zip(&self.screens).all(|(a, b)| *a == b.m)
        };
        if same {
            for screen in &mut self.screens {
                screen.refresh_hz = util::refresh_hz(&screen.m.name);
            }
            if self.gfx.recover() {
                self.restyle();
            }
            self.look_around();
            return;
        }
        self.start_over();
    }
    pub fn start_over(&mut self) {
        self.cancel_capture(false);
        (self.shown, self.hover, self.pointer, self.focus) = (Shown::default(), None, None, None);
        self.st.hovered_island = None;
        self.grab = crate::input::Grab::None;
        self.gfx.recover();
        if self.build().is_ok() {
            if self.failed >= GIVE_BACK {
                self.take_over();
            }
            self.failed = 0;
        } else {
            self.after(Tick::Display, 2000);
            self.failed += 1;
            if self.failed == GIVE_BACK && !self.run.trial {
                // Nothing to show, so nobody should have to do without the real one.
                self.bar_lease = None;
                taskbar::give_back(Duration::ZERO);
            }
        }
        self.wallpaper();
        self.look_around();
    }

    /// Keep the compact desktop above other windows and claim the display lease.
    pub fn take_over(&mut self) {
        if !self.run.trial {
            // Explorer keeps its taskbar. Pixel still yields to the compact desktop.
            self.bar_lease = self.bar_lease.take().or_else(monolith_bridge::BarLease::claim);
            taskbar::give_back(Duration::ZERO);
        }
        self.reserve();
    }
    /// Let the overlay follow windows that reach the top edge.
    fn reserve(&mut self) {
        wins::follow_moves(self.visible && !self.game && self.st.cfg.bar.hide == Hide::Covered);
    }
    // Keep the display lease heartbeat in games. demand() schedules a running
    // countdown at its deadline even with no UI.
    fn sync_background(&mut self) {
        self.reserve();
        self.sync_pins_visible();
        self.cancel(Tick::Second);
        if self.visible && !self.game {
            self.after(Tick::Agents, 0);
            self.after(Tick::Limits, 0);
            self.after(Tick::Stats, 0);
        } else {
            self.reset_edge(false);
            self.hover = None;
            self.st.hovered_island = None;
            self.revealed = None;
            for t in [Tick::Device, Tick::Agents, Tick::Stats, Tick::Limits, Tick::IslandRest, Tick::Tip] {
                self.cancel(t);
            }
            self.later(Tick::Trim, 200);
        }
        for s in &mut self.screens {
            s.capture_hidden(!self.visible || self.capture.editing(), self.game);
        }
        self.dirty |= topic::ALL;
    }

    pub fn refresh_apps(&mut self) {
        if self.apps_at.is_none_or(|t| t.elapsed().as_secs() > 600) {
            self.apps_at = Some(Instant::now());
            jobs::apps(&self.link);
        }
    }
    /// Look at the apps again in `ms`, and twice more: Windows takes some seconds to put a new shortcut into its own
    /// list, or to drop one, and does not say when it has.
    fn apps_changed(&mut self, ms: u64) {
        self.apps_at = None;
        self.apps_again = vec![10_000, 4000];
        self.later(Tick::Apps, ms);
    }
    pub(crate) fn refresh_search(&mut self) {
        if self.panel() != Some(&What::Start) {
            return;
        }
        let q = self.st.draft(Field::Search).to_string();
        if q.trim().is_empty() {
            return;
        }
        self.st.results = crate::search::refresh(&self.st, &q, &self.st.results);
        self.st.selected = self.st.selected.min(self.st.results.len().saturating_sub(1));
    }

    /// Read the list of windows and match them with apps.
    pub fn windows(&mut self) {
        let list = self.lister.list();
        let st = &mut self.st;
        let apps: Vec<(&str, &str)> = st.apps.iter().map(|a| (a.id.as_str(), a.target.as_str())).collect();
        let mut owner = HashMap::new();
        for w in &list {
            let id = smooth_core::tasks::match_app(&w.aumid, &w.exe, &apps).map(|i| st.apps[i].id.clone()).unwrap_or_else(|| if !w.exe.is_empty() { w.exe.clone() } else { w.aumid.clone() });
            owner.insert(w.hwnd, id);
        }
        for id in owner.values() {
            if id.contains(":\\") && !st.apps.iter().any(|a| a.id == *id) && !st.names.contains_key(id) {
                st.names.insert(id.clone(), util::file_stem(id));
                jobs::describe(&self.link, id.clone());
            }
        }
        if list != st.wins {
            self.dirty |= topic::APPS;
        }
        (st.wins, st.owner) = (list, owner);
        self.activated();
        if let Some(p) = &self.passing {
            if let Some(h) = self.st.wins.iter().find(|w| !w.minimized && !p.known.contains(&w.hwnd)).map(|w| w.hwnd) {
                self.pass_to(h);
            }
        }
    }

    /// Step aside on screens where something covers everything.
    pub fn look_around(&mut self) {
        if !self.visible {
            return;
        }
        let front = wins::foreground();
        let front_screen = wins::fullscreen(front);
        self.front_full = front_screen.is_some();
        let mut covered: Vec<isize> = vec![];
        self.reached.clear();
        for s in &self.screens {
            let reaches = |w: &wins::Win| !w.minimized && wins::reaches(w.hwnd, s.m.id, s.area(&self.st));
            if self.st.cfg.bar.hide == Hide::Covered && self.st.wins.iter().any(reaches) {
                self.reached.push(s.m.id);
            }
            // What is in front on that screen decides, not only what has the keyboard.
            let top = self.st.wins.iter().find(|w| w.monitor == s.m.id && !w.minimized).map(|w| w.hwnd);
            if front_screen == Some(s.m.id) || top.is_some_and(|h| h != front && wins::fullscreen(h) == Some(s.m.id)) {
                covered.push(s.m.id);
            }
        }
        let busy = self.shown.panel.is_some() && !self.soft || self.shown.menu.is_some();
        let ours = self.screens.iter().any(|s| s.input == front);
        let game = (front_screen.is_some() || !covered.is_empty()) && !busy && !ours && {
            let exe = self.st.wins.iter().find(|w| w.hwnd == front).map(|w| w.exe.to_lowercase()).unwrap_or_default();
            let known = || case_subscreen_agent::tracked_game(&exe) || self.st.cfg.games.exes.iter().any(|e| !e.is_empty() && exe.ends_with(&e.to_lowercase())) || wins::listed_game(&exe);
            front_screen.is_some() && !exe.is_empty() && known() || wins::game_running()
        };
        if game != self.game {
            self.game = game;
            if game {
                self.capture.cancel(false);
                self.close(false);
                self.drop_shot();
                self.st.clear_notifications();
            } else {
                self.take_over();
            }
            self.sync_background();
        }
        if let Some(m) = self.revealed {
            // Shown by the pointer at the edge; hidden again once the pointer is elsewhere.
            let near = !covered.contains(&m) && self.screens.iter().any(|s| s.m.id == m && self.near(s));
            let busy = self.shown.panel.is_some() || self.shown.menu.is_some() || !matches!(self.grab, crate::input::Grab::None);
            if !near && !busy {
                self.revealed = None;
                self.edge.clear_grace();
            } else {
                self.after(Tick::Look, 400);
            }
        }
        if self.soft && self.panel() == Some(&What::Control) && covered.contains(&self.st.monitor) {
            self.close(false);
        }
        if self.covered != covered {
            self.reset_edge(false);
        }
        self.covered = covered;
        self.aside();
    }
    /// Show as much of the bar on each screen as is wanted there.
    pub fn aside(&mut self) {
        if !self.visible || self.capture.editing() {
            self.cancel(Tick::IslandRest);
            return;
        }
        let now = Instant::now();
        for n in 0..self.screens.len() {
            let id = self.screens[n].m.id;
            let full = self.game || self.covered.contains(&id);
            self.screens[n].keep_off(&self.st, full);
            let s = &self.screens[n];
            let away = full || self.st.cfg.bar.hide == Hide::Always || self.reached.contains(&id);
            // It does not leave from under the pointer, except for something that is full screen.
            if away && !full && s.side == Side::Here && self.revealed.is_none() && self.near(s) {
                self.revealed = Some(id);
                self.after(Tick::Look, 400);
            }
            let s = &self.screens[n];
            let panel = self.shown.panel.as_ref().filter(|p| p.monitor == id).map(|p| in_the_middle(&p.what));
            let taking = self.taking.as_ref().is_some_and(|t| s.touches(t.size, t.at));
            let menu = self.shown.menu.as_ref().is_some_and(|p| p.monitor == id);
            // Nor does the pill, while it is pointed at.
            let pointed = s.side == Side::Pill && matches!(self.hover, Some((w, Slot::Bar(_), _)) if w == s.input);
            let side = if full {
                Side::Gone
            } else {
                Side::of(Scene {
                    away,
                    revealed: self.revealed == Some(id),
                    used: panel == Some(false) || panel.is_none() && menu,
                    middle: panel == Some(true) || taking || self.shown.picker.as_ref().is_some_and(|p| p.monitor == id),
                    news: pointed || self.news(full),
                })
            };
            if s.side != side {
                // Closing the control centre folds the same glass back into the pill. Let that
                // spring finish before the carrier starts fading it out; otherwise the retreat
                // is cut off halfway and the island never visibly returns to its compact shape.
                // A full-screen takeover still leaves at once.
                let folding = side.waits_for_retreat(full, self.game, self.screens[n].island_at_rest(now));
                if folding {
                    if !self.waiting(Tick::IslandRest) {
                        self.after(Tick::IslandRest, 16);
                    }
                } else {
                    let was_shown = self.screens[n].side.shows_pill();
                    let from = self.along(&self.screens[n]);
                    self.screens[n].step_aside(&self.st, self.motion, side, from);
                    if !was_shown && side.shows_pill() && self.visible && !self.game && !self.capture.editing() {
                        self.after(Tick::Stats, 0);
                    }
                    self.dirty |= topic::CLOCK;
                }
            }
            if pointed && !full {
                self.after(Tick::Look, 400);
            }
        }
    }
    /// Has any top island something worth peeking out for while hidden? Over a video only volume peeks.
    fn news(&self, full: bool) -> bool {
        self.st.any_news(Instant::now(), full)
    }
    /// Where the pointer is on the desktop. Automatic checks only pretend to have one.
    pub fn pointer(&self) -> (i32, i32) {
        if self.run.hands_off {
            self.last
        } else {
            util::cursor()
        }
    }
    /// How far the pointer is from the edge the bar is at, if it is on that screen.
    pub fn depth(&self, s: &Overlay) -> Option<i32> {
        let (x, y) = self.pointer();
        (util::monitor_at(x, y) == s.m.id).then_some(y - s.m.y)
    }
    /// Where along the bar the pointer is, if it is on that screen.
    fn along(&self, s: &Overlay) -> Option<f32> {
        let (x, y) = self.pointer();
        (util::monitor_at(x, y) == s.m.id).then(|| s.point(x - s.m.x, 0).0)
    }
    pub(crate) fn reset_edge(&mut self, gentle: bool) {
        self.edge.reset();
        for s in &mut self.screens {
            s.edge_dwell_end(self.motion, gentle);
            s.approach(None, self.motion);
        }
    }
    // Observe the pointer instead of covering the title bar with an input window.
    // Crossing the top calls back a hidden pill with a one-shot liquid shimmer. A deliberate
    // dwell over its centre gathers a subtle edge cue and previews controls without taking focus.
    fn island_edge(&mut self) {
        if self.capture.editing() {
            self.reset_edge(false);
            return;
        }
        if !self.desktop().active || !matches!(self.grab, crate::input::Grab::None) || self.shown.menu.is_some() || win::pointer_busy() {
            self.reset_edge(false);
            return;
        }
        let (x, y) = self.pointer();
        let monitor = util::monitor_at(x, y);
        let target = self
            .screens
            .iter()
            .enumerate()
            .find(|(_, s)| s.m.id == monitor && !self.covered.contains(&monitor))
            .and_then(|(idx, s)| Some((idx, s.m.id, s.side, s.point(x - s.m.x, y - s.m.y), s.island(Island::Pill)?)));
        if self.panel().is_some() {
            self.reset_edge(true);
            if let Some(owner) = self.shown.panel.as_ref().filter(|_| self.soft).and_then(|p| p.owner) {
                let near = self.screens.iter().find(|s| s.m.id == monitor && !self.covered.contains(&monitor)).is_some_and(|s| {
                    let (px, py) = s.point(x - s.m.x, y - s.m.y);
                    let on_panel =
                        self.shown.panel.as_ref().is_some_and(|p| p.monitor == s.m.id) && s.island(owner).is_some_and(|r| px >= r.x - 8. && px <= r.right() + 8. && py >= 0. && py <= r.bottom() + 10.);
                    let on_neighbor = s
                        .bar
                        .iter()
                        .any(|(i, surf)| *i != owner && matches!(i, Island::Pill | Island::Music | Island::Shot | Island::Ai) && s.shows_island(&self.st, *i) && surf.rect.contains(px, py));
                    on_panel || on_neighbor
                });
                if near {
                    self.cancel(Tick::Unhover);
                } else {
                    self.after(Tick::Unhover, 240);
                }
            }
            return;
        }
        let Some((idx, id, side, (x, y), r)) = target else {
            self.reset_edge(true);
            return;
        };
        let now = Instant::now();
        for (n, screen) in self.screens.iter().enumerate() {
            screen.approach((n == idx).then_some((x, y)), self.motion);
        }
        let was_hidden = !side.shows_pill();
        let pill_visible = self.screens[idx].shows_island(&self.st, Island::Pill);
        let in_reveal = (0.0..=6.0).contains(&y);
        // Two-stage feel: touching the top edge first wakes a hidden cluster cleanly;
        // once the anchor Pill is visible, resting steadily on the Pill body (or top-center above it) previews Control Center.
        let on_pill_body = pill_visible && x >= r.x - 4.0 && x <= r.right() + 4.0 && y >= 0.0 && y <= r.bottom() + 2.0;
        let in_top_center = pill_visible && in_reveal && y <= 5.0 && (x - r.cx()).abs() - r.w / 2.0 <= 12.0;
        let in_preview = (on_pill_body || in_top_center) && self.st.hovered_island.is_none_or(|i| i == Island::Pill);
        let intent = self.edge.track_zone(now, id, x, y, in_reveal, in_preview);
        if intent.reveal && side != Side::Here {
            self.revealed = Some(id);
            if was_hidden {
                self.edge.arm_grace(now);
            }
            self.look_around();
        }
        if intent.dwelling {
            for (i, s) in self.screens.iter_mut().enumerate() {
                if i != idx {
                    s.edge_dwell_end(self.motion, true);
                }
            }
            if !self.screens[idx].edge_dwelling() {
                let contact = r.cx() + (x - r.cx()).clamp(-100., 100.) * 0.14;
                self.screens[idx].edge_dwell(self.motion, contact, r.w, self.edge.dwell_remaining(now));
            }
        } else if intent.preview && self.desktop().available(id) {
            for (i, s) in self.screens.iter_mut().enumerate() {
                if i == idx {
                    s.edge_dwell_release(self.motion);
                } else {
                    s.edge_dwell_end(self.motion, true);
                }
            }
            self.open_soft(What::Control, id, r);
        } else {
            self.screens[idx].drift(self.edge.drift());
            for s in &mut self.screens {
                s.edge_dwell_end(self.motion, true);
            }
            if intent.reveal && was_hidden && self.screens[idx].side.shows_pill() {
                self.screens[idx].edge_wake(self.motion, x, self.edge.impact());
            }
        }
    }
    pub fn at_edge(&self, s: &Overlay) -> bool {
        self.depth(s).is_some_and(|d| (d as f32) <= (6.0 * s.scale).max(4.0))
    }
    fn near(&self, s: &Overlay) -> bool {
        self.depth(s).is_some_and(|d| (d as f32) < 80.0 * s.scale)
    }

    // Panels.

    pub fn panel(&self) -> Option<&What> {
        self.shown.panel.as_ref().map(|p| &p.what)
    }
    /// The screen to open something on when nobody said which.
    pub fn here(&self) -> isize {
        let (x, y) = util::cursor();
        let m = util::monitor_at(x, y);
        if self.screens.iter().any(|s| s.m.id == m) {
            m
        } else {
            self.st.monitor
        }
    }
    pub fn screen(&self, id: isize) -> Option<&Overlay> {
        self.screens.iter().find(|s| s.m.id == id)
    }

    /// Bring the input windows back before focusing a panel opened over a full-screen game.
    fn wake_from_game(&mut self) {
        if self.game {
            self.game = false;
            self.take_over();
            self.sync_background();
            for s in &self.screens {
                s.raise();
            }
            self.dirty |= topic::CLOCK;
        }
    }

    /// Open a panel. `from`: what it belongs to; found out when not given.
    pub fn open(&mut self, what: What, monitor: Option<isize>, origin: Option<Island>) {
        self.wake_from_game();
        self.reset_edge(true);
        self.close_menu();
        self.cancel(Tick::Unhover);
        // A screen that has just lost its bar cannot show anything.
        let monitor = monitor.filter(|m| self.screen(*m).is_some()).unwrap_or_else(|| match &self.shown.panel {
            Some(p) => p.monitor,
            None => self.here(),
        });
        let owner = crate::overlay::panel_owner(&what, origin);
        let from = self.screen(monitor).and_then(|s| owner.and_then(|i| s.island(i)).or_else(|| s.island(Island::Pill))).unwrap_or_default();
        let prev = self.shown.panel.as_ref().map(|p| p.what.clone());
        let fresh = prev.as_ref() != Some(&what);
        let was = std::mem::take(&mut self.soft);
        if fresh {
            match (&prev, &what) {
                (Some(What::Control), What::Widget(_) | What::Settings(_)) => self.back = Some(What::Control),
                (Some(What::Widget(_)), What::Widget(_)) | (Some(What::Settings(_)), What::Settings(_)) => {}
                _ => self.back = None,
            }
            self.st.can_back = self.back.is_some();
        }
        self.shown.panel = Some(Panel { what: what.clone(), monitor, from, owner });
        self.passing = None;
        self.shown.tip = None;
        self.st.monitor = monitor;
        self.focus = None;
        self.set_field(None);
        if fresh || was {
            self.prepare(&what);
        }
        self.dirty |= topic::VIEW;
        if !self.run.hands_off {
            if let Some(h) = self.screen(monitor).map(|s| s.input) {
                let front = wins::foreground();
                if front != h {
                    if !self.screens.iter().any(|s| s.input == front) {
                        self.before = front;
                    }
                    win::focus(h);
                }
            }
        }
    }
    /// Return to the previous panel in the back stack, or close if at the root.
    pub fn go_back(&mut self, monitor: Option<isize>) {
        if let Some(prev) = self.back.take() {
            self.st.can_back = false;
            self.open(prev, monitor, None);
        } else {
            self.close(true);
        }
    }
    /// Open by pointing: no keyboard, and it leaves with the pointer.
    pub fn open_soft(&mut self, what: What, monitor: isize, from: Rect) {
        self.back = None;
        self.st.can_back = false;
        self.cancel(Tick::Unhover);
        let owner = crate::overlay::panel_owner(&what, None);
        self.shown.panel = Some(Panel { what, monitor, from, owner });
        self.shown.tip = None;
        self.st.monitor = monitor;
        self.soft = true;
        self.dirty |= topic::VIEW;
    }
    /// Have ready what a panel is going to show.
    fn prepare(&mut self, w: &What) {
        self.st.panel_light = None;
        match w {
            What::Start => {
                self.st.drafts.insert(Field::Search, TextBox::default());
                (self.st.results, self.st.selected) = (vec![], 0);
                self.set_field(Some(Field::Search));
                self.refresh_apps();
            }
            What::Clips => self.open_clips(),
            What::Widget(Island::Ai) => {
                if self.st.cfg.alerts.agents != Agents::Off {
                    self.agents_refresh = Instant::now();
                    self.after(Tick::Agents, 0);
                }
                self.after(Tick::Limits, 0);
                self.later(Tick::Stats, 0);
            }
            What::Widget(Island::Memory | Island::Cpu | Island::Disk | Island::Network) => {
                self.st.top.clear();
                self.later(Tick::Stats, 0);
            }
            What::Settings(page) => {
                if page == &Page::Display {
                    let pair = monolith_bridge::DisplayState::with_publisher();
                    self.st.display = pair.map(|(device, _)| device);
                    self.st.scene = pair.and_then(|(_, pid)| monolith_bridge::SceneInfo::latest(pid));
                    self.st.agent_present = self.st.display.is_some() || monolith_bridge::agent_running();
                    if self.st.display.is_some_and(|d| d.connected) {
                        monolith_bridge::Choice::ReadGallery.send();
                    }
                    self.after(Tick::Stats, 0);
                    self.after(Tick::Device, 0);
                }
                self.st.drafts.insert(Field::Font, TextBox::new(&self.st.cfg.look.font));
                self.st.autostart = crate::install::autostart();
                self.st.claude_ready = crate::install::claude_ready();
            }
            _ => {}
        }
    }
    /// Close what is open. `back`: return the keyboard to whoever had it.
    pub fn close(&mut self, back: bool) {
        self.close_menu();
        self.shown.tip = None;
        self.back = None;
        self.st.can_back = false;
        let Some(_p) = self.shown.panel.take() else { return };
        self.st.panel_light = None;
        self.commit_field();
        self.set_field(None);
        self.focus = None;
        self.soft = false;
        if matches!(self.grab, crate::input::Grab::Slide(..) | crate::input::Grab::Text(..) | crate::input::Grab::Press { slot: Slot::Sheet | Slot::Pop, .. }) {
            self.grab = crate::input::Grab::None;
            win::capture(None);
        }
        self.dirty |= topic::VIEW;
        self.later(Tick::Trim, 5000);
        let mine = wins::foreground();
        if back && self.before != 0 && self.screens.iter().any(|s| s.input == mine) && wins::exists(self.before) {
            wins::activate(self.before);
        }
        self.before = 0;
    }
    pub fn close_menu(&mut self) {
        if self.shown.menu.take().is_some() {
            self.focus = None;
            self.dirty |= topic::VIEW;
        }
    }
    pub fn open_menu(&mut self, what: What, monitor: isize, x: f32, y: f32) {
        self.wake_from_game();
        self.reset_edge(true);
        self.shown.tip = None;
        self.cancel(Tick::Tip);
        self.cancel(Tick::Unhover);
        self.focus = None;
        self.shown.menu = Some(Panel { what, monitor, owner: None, from: rect(x, y, 0.0, 0.0) });
        self.dirty |= topic::VIEW;
        if !self.run.hands_off {
            if let Some(h) = self.screen(monitor).map(|s| s.input) {
                let front = wins::foreground();
                if front != h {
                    if !self.screens.iter().any(|s| s.input == front) {
                        self.before = front;
                    }
                    win::focus(h);
                }
            }
        }
    }
    /// Whether this is already open, in any of its variants.
    pub fn is_open(&self, w: &What, monitor: isize) -> bool {
        self.shown.panel.as_ref().is_some_and(|p| p.monitor == monitor && p.what == *w)
    }

    // Things that happen to the user.

    fn notes(&mut self, e: notify::Event) {
        match e {
            notify::Event::Denied => self.st.notes_denied = true,
            notify::Event::All(v, new) => {
                self.st.notes_denied = false;
                self.st.notes = v;
                // Pictures of people go when their messages do.
                let notes = &self.st.notes;
                self.st.icons.borrow_mut().retain(|k, _| k.strip_prefix(FACE).is_none_or(|p| notes.iter().any(|n| n.face.as_ref().is_some_and(|f| f.path == p))));
                let fresh: Vec<_> = self.st.notes.iter().filter(|n| new.contains(&n.id) && !self.st.cfg.alerts.muted.contains(&n.aumid)).cloned().collect();
                for n in fresh.into_iter().rev() {
                    self.toast(n);
                }
            }
        }
        self.dirty |= topic::NOTES;
    }
    pub fn quiet(&self) -> bool {
        self.st.cfg.alerts.do_not_disturb || self.st.timer.as_ref().is_some_and(|t| t.focus && t.paused.is_none())
    }
    /// Let the pill say something.
    pub fn toast(&mut self, n: notify::Note) {
        // The same thing said twice: by a program and by the phone, or as a balloon that Windows
        // turns into a notification.
        let text = format!("{}\n{}", n.title, n.body);
        let again = self.said.0 == text && self.said.1.elapsed() < Duration::from_secs(4);
        self.said = (text, Instant::now());
        if again || self.told_by_shot(&n.aumid) {
            return;
        }
        // The agents of T3 Code are told about by `agents`, which knows the thread.
        if self.st.cfg.alerts.agents != Agents::Off && self.st.t3().is_some_and(|a| a.id == self.st.sender(&n)) {
            return;
        }
        let secs = Duration::from_secs(self.st.cfg.alerts.seconds as u64);
        if self.st.cfg.alerts.codes {
            if let Some(d) = smooth_core::codes::find(&format!("{}\n{}", n.title, n.body)) {
                let from = if n.title.is_empty() { n.app.clone() } else { n.title.clone() };
                self.keep(StashKind::Code { code: d.clone(), from: from.clone() });
                self.st.code = Some(Code { digits: d, from, copied: false, until: Instant::now() + CODE });
                self.dirty |= topic::PILL;
                return;
            }
        }
        if self.st.cfg.alerts.in_pill && !self.quiet() {
            self.st.notify_pill(Toast { note: n, until: Instant::now() + secs, to: To::Sender });
            self.dirty |= topic::NOTES;
        }
    }
    /// A message of our own.
    pub fn say(&mut self, title: &str, body: &str) {
        let n = notify::Note { id: 0, app: smooth_core::APP.into(), aumid: String::new(), title: title.into(), body: body.into(), at: util::now(), face: None, link: None };
        self.st.notify_pill(Toast { note: n, until: Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds as u64), to: To::Sender });
        self.dirty |= topic::NOTES;
    }
    /// Say when a limit is nearly used up, and when it is back.
    fn limits(&mut self) {
        let now = util::now();
        let seats = usage::seats(&self.st.cfg.ai, &self.st.accounts);
        let mut news = vec![];
        for (p, seat) in self.st.accounts.iter().zip(seats) {
            for w in &p.windows {
                let is = w.current(now);
                let was = self.used_up.insert((p.id.clone(), w.label.clone(), w.length), is.used);
                if let Some(t) = was.and_then(|was| usage::turn(was, is.used)).filter(|_| seat != Seat::Hidden) {
                    news.push((p.name.clone(), t, is));
                }
            }
        }
        if self.st.cfg.ai.warn && !self.quiet() {
            for (name, t, w) in news {
                let what = crate::views::widgets::window_name(&w);
                let limit = |used| crate::views::bar::limit(&self.st.cfg.ai, used);
                match t {
                    Turn::NearlyOut if w.resets_at > now => {
                        self.say(&format!("{name}: {}", tr("limit nearly used up")), &format!("{what}: {}, {} {}", limit(w.used), tr("resets in"), smooth_core::date::span(w.resets_at - now)))
                    }
                    Turn::NearlyOut => self.say(&format!("{name}: {}", tr("limit nearly used up")), &format!("{what}: {}", limit(w.used))),
                    Turn::Fresh => self.say(&format!("{name}: {}", tr("limit is back")), &what),
                }
            }
        }
    }
    /// Agents have moved on. What matters most is told, unless the user is looking at T3 Code anyway.
    fn agents(&mut self, now: Option<Vec<Agent>>) {
        let had_busy = !self.st.busy_agents().is_empty();
        let was = std::mem::replace(&mut self.st.agents, now);
        let has_busy = !self.st.busy_agents().is_empty();
        let t_now = Instant::now();
        if has_busy {
            self.st.ai_hold_until = None;
        } else if had_busy && self.visible && !self.game {
            self.st.ai_hold_until = Some(t_now + Duration::from_millis(2500));
        }
        if matches!(self.panel(), Some(What::AiActivity | What::Widget(Island::Ai))) {
            self.dirty |= topic::LIMITS;
        }
        self.dirty |= topic::APPS | topic::PILL;
        if !self.visible || self.game {
            return;
        }
        let (Some(was), Some(now)) = (was, &self.st.agents) else { return };
        let mut news = smooth_core::agents::news(&was, now);
        news.retain(|a| a.phase.wanted(self.st.cfg.alerts.agents));
        let Some(a) = news.into_iter().max_by_key(|a| (a.phase.waits(), a.phase == Phase::Failed)).cloned() else { return };
        let app = self.st.t3().map_or(String::new(), |a| a.id.clone());
        let looking = !app.is_empty() && self.st.owner.get(&self.st.active) == Some(&app);
        if looking || self.quiet() {
            return;
        }
        if self.visible && !self.game {
            self.st.ai_peek_until = Some(t_now + Duration::from_secs(if a.phase.waits() || a.phase == Phase::Failed { 8 } else { 4 }));
        }
        let body = [crate::views::bar::doing(a.phase), a.project.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" · ");
        let note = notify::Note { id: 0, app: "T3 Code".into(), aumid: app, title: a.title, body, at: util::now(), face: None, link: None };
        self.st.notify_pill(Toast { note, until: Instant::now() + Duration::from_secs(self.st.cfg.alerts.seconds as u64), to: To::Thread(a.id) });
        self.dirty |= topic::NOTES;
    }
    // New versions.

    /// Restore any timer persisted across restarts.
    fn arrived(&mut self) {
        let kept = file("timer.json");
        if kept.exists() {
            let t: KeptTimer = store::load(&kept);
            let _ = std::fs::remove_file(kept);
            if let Some(ms) = t.now(util::now()) {
                let left = Duration::from_millis(ms as u64);
                self.st.timer = Some(Timer { total: t.total, ends: Instant::now() + left, paused: t.paused.then_some(left), focus: t.focus });
            }
        }
    }
    fn timer_done(&mut self) {
        let Some(t) = self.st.timer.take() else { return };
        unsafe {
            let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(MB_ICONASTERISK);
        }
        let len = smooth_core::date::exact(t.total);
        self.say(if t.focus { tr("Focus is over") } else { tr("Time is up") }, &len);
        self.dirty |= topic::TIMER;
    }

    // Settings and files.

    /// Change the settings and do whatever follows from the change.
    pub fn set(&mut self, f: impl FnOnce(&mut Config)) {
        let was = self.st.cfg.clone();
        f(&mut self.st.cfg);
        self.st.cfg.repair();
        let now = self.st.cfg.clone();
        if was == now {
            return;
        }
        self.unsaved.config = true;
        self.after(Tick::Save, 400);
        if was.look != now.look || was.general.language != now.general.language {
            if was.look.font != now.look.font {
                self.gfx.shared.set_family(&now.look.font);
            }
            self.look();
            if was.look.glass != now.look.glass {
                self.wallpaper();
            }
            self.after(Tick::Restyle, 25);
        }
        if was.general.size != now.general.size || was.bar.all_screens != now.bar.all_screens {
            let open = self.shown.panel.clone();
            self.start_over();
            // Stay in the settings while trying things out.
            if let Some(p) = open {
                self.open(p.what, Some(p.monitor), p.owner);
            }
        }
        if was.bar.hide != now.bar.hide {
            self.reserve();
            self.look_around();
        }
        if !now.alerts.shots || was.feeds.clipboard && !now.feeds.clipboard {
            self.drop_shot();
        }
        if was.alerts.agents != now.alerts.agents {
            self.after(Tick::Agents, 0);
        }
        if was.ai != now.ai {
            self.after(Tick::Limits, 0);
        }
        if was.home.media != now.home.media {
            if now.home.media {
                self.to.media.get_or_insert_with(|| crate::media_host::Service::start(&self.link));
            } else {
                self.to.media = None;
                (self.st.track, self.st.cover) = (None, None);
                if let Some(bar) = &self.bar_lease {
                    bar.publish(None);
                }
            }
        }
        if was.feeds != now.feeds {
            self.ocr.cancel();
        }
        if was.feeds.clipboard != now.feeds.clipboard {
            if now.feeds.clipboard {
                self.to.clips.get_or_insert_with(|| jobs::clips(&self.link));
            } else {
                self.to.clips = None;
            }
        }
        self.dirty = topic::ALL;
    }

    pub fn save(&mut self) {
        let u = std::mem::take(&mut self.unsaved);
        let st = &self.st;
        let mut ok = true;
        if u.config {
            ok &= st.cfg.save(&file("config.toml")).is_ok();
        }
        if u.stash {
            ok &= store::save(&file("stash.json"), &st.stash).is_ok();
        }
        if !ok {
            // The disk may be full or busy; what is not written yet is not forgotten.
            self.unsaved = u;
            self.later(Tick::Save, 30_000);
        }
    }

    pub fn quit(&mut self) {
        self.quit = true;
    }
    fn leave(&mut self) {
        self.capture.reset();
        self.capture_binding.sync(self.host, false);
        self.save();
        self.to.media = None;
        audio::stop_listening();
        self.screens.clear();
        if !self.run.trial {
            taskbar::give_back(Duration::from_secs(2));
        }
    }

    // For the parts of the program that live in other files.

    pub fn link_host(&self) -> isize {
        self.host
    }
    /// Whose keyboard it was before a panel took it, or 0.
    pub fn before(&self) -> isize {
        self.before
    }
}

/// Start the interface and stay in it until the end.
pub fn start(run: Run) -> Result<()> {
    struct RoGuard;
    impl Drop for RoGuard {
        fn drop(&mut self) {
            unsafe { RoUninitialize() };
        }
    }
    struct OleGuard;
    impl Drop for OleGuard {
        fn drop(&mut self) {
            unsafe { windows::Win32::System::Ole::OleUninitialize() };
        }
    }
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
    let _ro = RoGuard;
    // Animations need it for as long as the thread runs.
    let _queue =
        unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
    // For dragging things onto the bar.
    unsafe { windows::Win32::System::Ole::OleInitialize(None)? };
    let _ole = OleGuard;
    App::new(run)?.main_loop();
    Ok(())
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn screenshot_and_volume_do_not_lose_or_retarget_agent_notices() {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let mut st = State::new(Default::default(), look);
        let now = Instant::now();
        let until = now + Duration::from_secs(2);
        st.shot = Some(Shot { id: 1, until, away: true });
        st.volume_until = Some(until);
        for id in ["a", "b", "b"] {
            let note = notify::Note { id: 0, app: "T3 Code".into(), aumid: String::new(), title: id.into(), body: String::new(), at: 0, face: None, link: None };
            st.notify_pill(Toast { note, until, to: To::Thread(id.into()) });
        }
        st.schedule_pill(now);
        assert_eq!(st.pill(), Pill::Volume);
        st.volume_until = None;
        assert_eq!(st.pill(), Pill::Shot);
        assert!(st.toast.as_ref().unwrap().until > st.shot.unwrap().until);
        st.shot = None;
        assert_eq!(st.pill(), Pill::Toast);
        assert_eq!(st.toast.take().unwrap().to, To::Thread("a".into()));
        st.schedule_pill(now);
        assert_eq!(st.toast.take().unwrap().to, To::Thread("b".into()));
        st.schedule_pill(now);
        assert!(st.toast.is_none());
    }

    #[test]
    fn island_finishes_folding_before_it_leaves() {
        assert!(Side::Gone.waits_for_retreat(false, false, false));
        assert!(!Side::Gone.waits_for_retreat(false, false, true));
        assert!(!Side::Pill.waits_for_retreat(false, false, false));
        assert!(!Side::Gone.waits_for_retreat(true, false, false));
        assert!(!Side::Gone.waits_for_retreat(false, true, false));
    }

    #[test]
    fn ambient_event_peeks_isolate_their_own_satellite_and_respect_fullscreen() {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let mut st = State::new(Default::default(), look);
        let now = Instant::now();
        let soon = now + Duration::from_secs(4);

        // Music change only peeks the Music satellite.
        st.music_peek_until = Some(soon);
        assert!(st.island_news(Island::Music, now, false));
        assert!(!st.island_news(Island::Pill, now, false));
        assert!(!st.island_news(Island::Ai, now, false));
        assert!(!st.island_news(Island::Music, now, true), "fullscreen suppresses music peek");

        // AI attention only peeks the AI satellite; clear_notifications wipes both on lock/game.
        st.music_peek_until = None;
        st.ai_peek_until = Some(soon);
        assert!(st.island_news(Island::Ai, now, false));
        assert!(!st.island_news(Island::Pill, now, false));
        assert!(!st.island_news(Island::Ai, now, true));

        // Volume still peeks on Pill even over fullscreen video.
        st.volume_until = Some(soon);
        assert!(st.island_news(Island::Pill, now, true));

        st.clear_notifications();
        assert!(!st.any_news(now, false));
    }

    #[test]
    fn low_quota_idle_does_not_trigger_ai_attention() {
        use monolith_bridge::{Activity, TaskPhase, Tasks};
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let mut st = State::new(Default::default(), look);

        // Passive low-quota-only attention published by older background agents must stay calm.
        st.stats.activity = Some(Activity { active: 0, seconds: 0, attention: true, tokens: None });
        st.stats.tasks = Some(Tasks { phase: TaskPhase::Idle, codex: 0, gemini: 0, exhausted: 0, low: 1 });
        assert!(!st.ai_attention());

        // Real attention states (approval, input, failed, active quota exhaustion, or waiting thread) still alert.
        for phase in [TaskPhase::Approval, TaskPhase::Input, TaskPhase::Failed, TaskPhase::Quota, TaskPhase::Alert] {
            st.stats.tasks = Some(Tasks { phase, codex: 0, gemini: 0, exhausted: 0, low: 1 });
            assert!(st.ai_attention(), "phase {phase:?} must require attention");
        }
        st.stats.tasks = Some(Tasks { phase: TaskPhase::Idle, codex: 0, gemini: 0, exhausted: 1, low: 1 });
        assert!(st.ai_attention());

        st.stats.activity = Some(Activity { active: 0, seconds: 0, attention: false, tokens: None });
        st.stats.tasks = Some(Tasks { phase: TaskPhase::Idle, codex: 0, gemini: 0, exhausted: 0, low: 0 });
        assert!(!st.ai_attention());
        st.agents = Some(vec![smooth_core::agents::Agent {
            requested: None,
            provider: "T3 Code".into(),
            helper: false,
            id: "t1".into(),
            title: "Waiting".into(),
            project: "Monolith".into(),
            run: "r1".into(),
            phase: smooth_core::agents::Phase::Approval,
        }]);
        assert!(!st.ai_attention(), "disabled thread alerts must ignore stale rows");
        st.cfg.alerts.agents = smooth_core::config::Agents::Needed;
        assert!(st.ai_attention());
    }
}
