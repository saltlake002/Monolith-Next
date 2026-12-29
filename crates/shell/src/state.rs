//! Everything the interface can show, and everything it can ask for.
use smooth_compose::Bitmap;
use smooth_core::agents::{Agent, Phase};
use smooth_core::color::Palette;
use smooth_core::config::{Agents, Config, Island};
use smooth_core::edit::TextBox;
use smooth_core::stash::{Sort, Stash};
use smooth_core::usage::Plan;
use smooth_platform as os;
use smooth_platform::image::Pixels;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Something that can be shown in a piece of glass.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Island(Island),
    Control,
    Music,
    Start,
    Code,
    /// What was copied, to choose from.
    Clips,
    /// The screenshot that was just taken.
    Shot,
    AiActivity,
    Widget(Island),
    Menu(Menu),
    Tip(String),
    Settings(Page),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Menu {
    File(String),
    Bar,
    Pins(Vec<crate::capture::manager::PinInfo>),
    Pin(crate::capture::manager::PinInfo),
    Stash(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    General,
    Display,
    Look,
    Bar,
    Search,
    Alerts,
    Ai,
    Privacy,
    About,
}
impl Page {
    pub const ALL: [Page; 9] = [Page::General, Page::Display, Page::Look, Page::Bar, Page::Search, Page::Alerts, Page::Ai, Page::Privacy, Page::About];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Field {
    Search,
    /// A file or address with limits.
    Limits,
    Font,
    /// The search in what was copied.
    Clips,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Slide {
    Volume,
    PanelLight,
    Tint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Lock,
    Sleep,
    SignOut,
    Restart,
    ShutDown,
}

/// A change to the settings.
pub type Change = Rc<dyn Fn(&mut Config)>;

/// What happens when something is clicked.
#[derive(Clone)]
pub enum Act {
    PinCommand(crate::capture::manager::Command),
    None,
    Open(What),
    Toggle(What),
    Back,
    Close,
    OpenAgentTool,
    Launch(String),
    Admin(String),
    Window(isize),
    Media(os::media::Cmd),
    Timer(i64),
    Focus,
    TimerPause,
    TimerStop,
    /// Copy it and put it where the user was writing.
    Paste(u64),
    Capture,
    PinCapture,
    PinLatest,
    PinStash(u64),
    OcrCapture,
    OcrStash(u64),
    OpenShots,
    DismissCapture,
    StashCopy(u64),
    StashPin(u64),
    StashDelete(u64),
    StashClear,
    Sort(Sort),
    ClipSource(String),
    /// Draw on a picture.
    Edit(String),
    NoteOpen(u32),
    /// Show a thread of T3 Code.
    Agent(String),
    NoteDismiss(u32),
    CopyCode,
    Field(Field),
    Slide(Slide),
    Result(usize),
    Session(Session),
    Mute,
    Url(String),
    Reveal(String),
    Copy(String),
    Set(Change),
    Studio,
    StartAgent,
    Device(monolith_bridge::Choice),
    Autostart(bool),
    ClaudeSetup,
    ColorPicker,
    Quit,
}

#[derive(Clone, Debug, PartialEq)]
pub enum IconRef {
    Glyph(char),
    App(String),
    File(String),
    Shot(String),
}

#[derive(Clone)]
pub struct Hit {
    pub title: String,
    pub sub: String,
    pub icon: IconRef,
    pub act: Act,
    pub kind: &'static str,
    /// Further things to do: glyph, name, action.
    pub more: Vec<(char, &'static str, Act)>,
    pub score: i32,
}

#[derive(Clone, Debug)]
pub struct Timer {
    pub total: i64,
    pub ends: Instant,
    pub paused: Option<Duration>,
    pub focus: bool,
}
impl Timer {
    pub fn left(&self) -> Duration {
        self.paused.unwrap_or_else(|| self.ends.saturating_duration_since(Instant::now()))
    }
}

/// Something the pill says for a few seconds.
#[derive(Clone, Debug)]
pub struct Toast {
    pub note: os::notify::Note,
    pub until: Instant,
    /// Where a click leads.
    pub to: To,
}
#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// Whoever sent it.
    Sender,
    /// A thread of T3 Code.
    Thread(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Code {
    pub digits: String,
    pub from: String,
    pub copied: bool,
    pub until: Instant,
}

/// A screenshot the pill has on offer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub id: u64,
    pub until: Instant,
    /// Its picture is still on the way there.
    pub away: bool,
}

/// What the pill is showing while closed; the first that applies.
#[derive(Clone, Debug, PartialEq)]
pub enum Pill {
    /// Agents that wait or work, when there is nothing else to tell.
    Agents,
    Volume,
    Toast,
    Shot,
    Code,
    Timer,
    Media,
    Idle,
}

pub type NativePreview = (Arc<crate::capture::CommittedImage>, Rc<Bitmap>);
pub struct State {
    pub cfg: Config,
    pub look: os::util::SystemLook,
    pub pal: Palette,
    /// Local time in seconds.
    pub now: i64,
    pub control_key: bool,
    pub capture_key: Option<&'static str>,

    pub apps: Vec<os::apps::App>,
    pub wins: Vec<os::wins::Win>,
    /// Window → app id.
    pub owner: HashMap<isize, String>,
    pub names: HashMap<String, String>,
    pub active: isize,
    pub icons: RefCell<HashMap<String, Option<Rc<Bitmap>>>>,
    pub wanted: RefCell<HashSet<String>>,

    pub track: Option<os::media::Track>,
    pub cover: Option<(Arc<Pixels>, Rc<Bitmap>)>,
    pub levels: [f32; os::audio::BANDS],
    pub sound: os::audio::Sound,

    pub display: Option<monolith_bridge::DisplayState>,
    pub scene: Option<monolith_bridge::SceneInfo>,
    pub panel_light: Option<u8>,
    pub agent_present: bool,
    pub stats: os::stats::Stats,
    pub cpu: VecDeque<f32>,
    pub gpu: VecDeque<f32>,
    pub traffic: VecDeque<(f32, f32)>,
    pub top: Vec<os::stats::Process>,

    pub notes: Vec<os::notify::Note>,
    pub notes_denied: bool,
    pub toast: Option<Toast>,
    pending_toasts: VecDeque<Toast>,
    /// The threads of T3 Code, once they are known.
    pub agents: Option<Vec<Agent>>,
    pub code: Option<Code>,
    pub shot: Option<Shot>,
    /// ID zero belongs to this RAM-only preview until the optional archive completes.
    pub native: Option<NativePreview>,
    pub deck: crate::clips::Deck,
    pub volume_until: Option<Instant>,
    /// Short ambient peeks when the bar is hidden (track change, AI start/attention/finish).
    pub music_peek_until: Option<Instant>,
    pub ai_peek_until: Option<Instant>,
    /// Brief anti-flicker hysteresis holds across track switches or between AI turns.
    pub music_hold_until: Option<Instant>,
    pub ai_hold_until: Option<Instant>,
    pub hovered_island: Option<Island>,

    pub stash: Stash,
    pub accounts: Vec<Plan>,
    pub found: crate::jobs::Found,
    pub timer: Option<Timer>,

    // The interface itself.
    pub drafts: BTreeMap<Field, TextBox>,
    pub field: Option<Field>,
    pub results: Vec<Hit>,
    /// What the list of copied things shows, and which part of them.
    pub clips: Vec<u64>,
    pub sort: Sort,
    /// Which of them, in search and in that list.
    pub selected: usize,
    pub monitor: isize,
    pub can_back: bool,
    pub claude_ready: bool,
    pub autostart: bool,
}

impl State {
    pub fn has_latest_shot(&self) -> bool {
        self.native.is_some() || self.stash.items.iter().any(|i| i.face().is_some())
    }
    pub fn single_player(&self) -> Option<bool> {
        self.track.as_ref().filter(|t| self.cfg.home.media && t.sources == 1).map(|t| t.playing)
    }

    pub fn new(cfg: Config, look: os::util::SystemLook) -> State {
        let now = os::util::local_now();
        State {
            pal: Palette::new(cfg.look.tint),
            cfg,
            look,
            now,
            control_key: false,
            capture_key: None,
            apps: vec![],
            wins: vec![],
            owner: Default::default(),
            names: Default::default(),
            active: 0,
            agents: None,
            icons: Default::default(),
            wanted: Default::default(),
            track: None,
            cover: None,
            levels: Default::default(),
            sound: Default::default(),
            display: None,
            scene: None,
            panel_light: None,
            agent_present: false,
            stats: Default::default(),
            cpu: Default::default(),
            gpu: Default::default(),
            traffic: Default::default(),
            top: vec![],
            notes: vec![],
            notes_denied: false,
            toast: None,
            pending_toasts: VecDeque::new(),
            code: None,
            shot: None,
            native: None,
            deck: Default::default(),
            volume_until: None,
            music_peek_until: None,
            ai_peek_until: None,
            music_hold_until: None,
            ai_hold_until: None,
            hovered_island: None,
            stash: Default::default(),
            accounts: vec![],
            found: Default::default(),
            timer: None,
            drafts: Default::default(),
            field: None,
            results: vec![],
            clips: vec![],
            sort: Sort::All,
            selected: 0,
            monitor: 0,
            can_back: false,
            claude_ready: false,
            autostart: false,
        }
    }
    pub fn h24(&self) -> bool {
        use smooth_core::config::Clock;
        match self.cfg.general.clock {
            Clock::Auto => self.look.h24,
            Clock::H24 => true,
            Clock::H12 => false,
        }
    }
    pub fn clock(&self, minutes: i64) -> String {
        smooth_core::date::clock(minutes, self.h24())
    }
    pub fn draft(&self, f: Field) -> &str {
        self.drafts.get(&f).map_or("", |t| t.text.as_str())
    }
    /// Which of the listed clips to begin with: the one copied last. Those kept for good stand above
    /// it. In a search the best is always the first.
    pub fn newest(&self) -> usize {
        let kept = |id: &u64| self.stash.get(*id).is_some_and(|i| i.pinned);
        self.clips.iter().position(|id| !kept(id)).filter(|_| self.draft(Field::Clips).trim().is_empty()).unwrap_or(0)
    }
    /// The picture for an app or file, or nothing yet; a missing one is asked for.
    pub fn icon(&self, key: &str) -> Option<Rc<Bitmap>> {
        let icons = self.icons.borrow();
        match icons.get(key) {
            Some(i) => i.clone(),
            None => {
                self.wanted.borrow_mut().insert(key.to_string());
                None
            }
        }
    }
    /// The app behind a notification. Some programs send theirs under a name of their own.
    pub fn sender(&self, n: &os::notify::Note) -> String {
        let (id, name) = (&n.aumid, &n.app);
        let under = |a: &str| id.strip_prefix(a).is_some_and(|r| r.starts_with('.'));
        let app = self.apps.iter().find(|a| a.id == *id).or_else(|| self.apps.iter().filter(|a| under(&a.id)).max_by_key(|a| a.id.len()));
        app.or_else(|| self.apps.iter().find(|a| !name.is_empty() && a.name == *name)).map_or(id, |a| &a.id).clone()
    }
    pub fn app_name(&self, id: &str) -> String {
        if let Some(a) = self.app(id) {
            return a.name.clone();
        }
        self.names.get(id).cloned().unwrap_or_else(|| os::util::file_stem(id))
    }
    pub fn app(&self, id: &str) -> Option<&os::apps::App> {
        self.apps.iter().find(|a| a.id == id)
    }
    // Keep notifications actionable during a screenshot or volume gesture.
    // Coalesce repeat updates by source, bound retention and never replay after lock.
    pub fn notify_pill(&mut self, next: Toast) {
        let same = |t: &Toast| match (&t.to, &next.to) {
            (To::Thread(a), To::Thread(b)) => a == b,
            (To::Sender, To::Sender) => t.note.id == next.note.id,
            _ => false,
        };
        self.pending_toasts.retain(|t| !same(t));
        if self.toast.as_ref().is_none_or(|t| same(t) || t.until <= Instant::now()) {
            self.toast = Some(next);
        } else {
            if self.pending_toasts.len() >= 3 {
                self.pending_toasts.pop_front();
            }
            self.pending_toasts.push_back(next);
        }
    }
    pub fn clear_notifications(&mut self) {
        self.pending_toasts.clear();
        self.toast = None;
        self.volume_until = None;
        self.code = None;
        self.music_peek_until = None;
        self.ai_peek_until = None;
        self.music_hold_until = None;
        self.ai_hold_until = None;
    }

    /// Whether a specific top island has active ambient news worth peeking out while the bar is hidden.
    pub fn island_news(&self, i: Island, now: Instant, full: bool) -> bool {
        const CODE_TTL: Duration = Duration::from_secs(45);
        let secs = Duration::from_secs(self.cfg.alerts.seconds as u64);
        match i {
            Island::Pill => {
                let code = self.code.as_ref().is_some_and(|c| c.until > now && (c.copied || c.until - now + secs > CODE_TTL));
                self.volume_until.is_some_and(|t| t > now) || !full && (self.toast.as_ref().is_some_and(|t| t.until > now) || code)
            }
            Island::Shot => !full && self.shot.is_some_and(|s| s.until > now),
            Island::Music => !full && self.music_peek_until.is_some_and(|t| t > now),
            Island::Ai => !full && self.ai_peek_until.is_some_and(|t| t > now),
            _ => false,
        }
    }

    pub fn any_news(&self, now: Instant, full: bool) -> bool {
        [Island::Pill, Island::Shot, Island::Music, Island::Ai].into_iter().any(|i| self.island_news(i, now, full))
    }

    pub fn music_island_visible(&self, now: Instant) -> bool {
        self.track.as_ref().is_some_and(|t| t.playing) || self.music_hold_until.is_some_and(|t| t > now) || self.music_peek_until.is_some_and(|t| t > now)
    }

    pub fn ai_island_held(&self, now: Instant) -> bool {
        self.ai_hold_until.is_some_and(|t| t > now) || self.ai_peek_until.is_some_and(|t| t > now)
    }
    pub fn discard_note(&mut self, id: u32) {
        self.pending_toasts.retain(|t| t.note.id != id);
    }
    pub fn schedule_pill(&mut self, now: Instant) {
        // End timestamps are lifetimes, not priority. Keep the screenshot
        // through its landing, then allow a displaced notification to finish.
        let floor = Duration::from_millis(1500);
        if let Some(v) = self.volume_until.filter(|&t| t > now) {
            if let Some(s) = self.shot.as_mut().filter(|s| s.until > now) {
                s.until = s.until.max(v + floor);
            }
        }
        if self.toast.as_ref().is_some_and(|t| t.until <= now) {
            self.toast = None;
        }
        if self.toast.is_none() {
            while let Some(mut t) = self.pending_toasts.pop_front() {
                if t.until + Duration::from_secs(12) > now {
                    t.until = now + Duration::from_secs(self.cfg.alerts.seconds as u64);
                    self.toast = Some(t);
                    break;
                }
            }
        }
        if let Some(t) = &mut self.toast {
            if let Some(end) = [self.volume_until, self.shot.map(|s| s.until)].into_iter().flatten().filter(|end| *end > now).max() {
                t.until = t.until.max(end + floor);
            }
        }
    }

    pub fn pill(&self) -> Pill {
        let now = Instant::now();
        let toast = self.toast.as_ref().map(|t| t.until).filter(|t| *t > now);
        let shot = self.shot.map(|s| s.until).filter(|t| *t > now);
        if self.volume_until.is_some_and(|t| t > now) {
            Pill::Volume
        } else if shot.is_some() {
            Pill::Shot
        } else if toast.is_some() {
            Pill::Toast
        } else if self.code.as_ref().is_some_and(|c| c.until > now) {
            Pill::Code
        } else if self.timer.is_some() {
            Pill::Timer
        } else if self.track.as_ref().is_some_and(|t| t.playing) {
            Pill::Media
        } else if !self.busy_agents().is_empty() {
            Pill::Agents
        } else if self.track.is_some() {
            Pill::Media
        } else {
            Pill::Idle
        }
    }
    /// T3 Code, if it is installed.
    pub fn t3(&self) -> Option<&os::apps::App> {
        self.apps.iter().find(|a| a.name.starts_with("T3 Code"))
    }
    pub fn tasks(&self) -> impl Iterator<Item = &Agent> {
        self.agents.iter().filter(|_| self.cfg.alerts.agents != Agents::Off).flatten().filter(|a| !a.id.is_empty() && (a.phase.waits() || matches!(a.phase, Phase::Working | Phase::Failed)))
    }
    fn priority(a: &Agent) -> u8 {
        if a.phase.waits() {
            0
        } else if a.phase == Phase::Failed {
            1
        } else {
            2
        }
    }
    /// The compact label, click destination and expanded list agree even when
    /// a new background task starts while another one is asking for approval.
    pub fn lead_task(&self) -> Option<&Agent> {
        self.tasks().min_by_key(|a| Self::priority(a))
    }
    pub fn task_rows(&self) -> Vec<&Agent> {
        let mut rows: Vec<_> = self.tasks().collect();
        rows.sort_by_key(|a| Self::priority(a));
        rows
    }
    /// The agents that wait for the user, or else those at work, if that is of interest.
    pub fn busy_agents(&self) -> Vec<&Agent> {
        let all = || self.tasks();
        let waiting: Vec<_> = all().filter(|a| a.phase.waits()).collect();
        if waiting.is_empty() && self.cfg.alerts.agents == Agents::All {
            all().filter(|a| a.phase == Phase::Working).collect()
        } else {
            waiting
        }
    }
    /// Whether AI genuinely needs attention (approval, user input, failure, active alert/quota
    /// notice, or a waiting agent thread). Passive low-quota-only flags published by older
    /// background agents while `TaskPhase::Idle` are suppressed so idle sessions stay calm.
    pub fn ai_attention(&self) -> bool {
        if self.tasks().any(|a| a.phase.waits() || a.phase == Phase::Failed) {
            return true;
        }
        let Some(a) = self.stats.activity else {
            return false;
        };
        if !a.attention {
            return false;
        }
        if let Some(t) = self.stats.tasks {
            if t.phase == monolith_bridge::TaskPhase::Idle && t.exhausted == 0 && t.low != 0 {
                return false;
            }
        }
        true
    }
}
