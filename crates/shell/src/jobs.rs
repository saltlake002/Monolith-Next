//! Work done away from the interface: files, network, pictures. Each job sends its result back.
use smooth_core::agents::Agent;
use smooth_core::color::Color;
use smooth_core::date::{self, Date};
use smooth_core::feeds::{self, Town, Weather};
use smooth_core::i18n::tr;
use smooth_core::ics::{self, Event};
use smooth_core::removal::Remove;
use smooth_core::stash::{is_shot, Picture, StashKind};
use smooth_core::usage::{self, Plan};
use smooth_platform as os;
use smooth_platform::image::Pixels;
use smooth_platform::util::{data_dir, hwnd, thread, to_local};
use smooth_platform::Post;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Everything that arrives from other threads.
pub enum Msg {
    StartCompanion,
    Track(Option<os::media::Track>),
    Players(Vec<os::media::Player>),
    Levels([f32; os::audio::BANDS]),
    Sound(os::audio::Sound),
    Net(os::net::Net),
    Screens(Vec<os::power::Screen>),
    InUse(os::privacy::InUse),
    Notes(os::notify::Event),
    Windows(os::wins::Change),
    Stats(os::stats::Stats, Option<Vec<os::stats::Process>>),
    Copied(u32, Copied),
    Archived(std::sync::Weak<crate::capture::CommittedImage>, Copied),
    /// The pointer moves with something dragged out of the stash.
    Dragged,
    /// It has been let go; `true` when somebody took it.
    Taken(bool),
    Icon(String, Option<Pixels>),
    /// The id and the name of an app that is gone, or what went wrong.
    Uninstalled(String, String, Result<(), String>),
    Apps(Vec<os::apps::App>),
    /// Installed apps changed on this computer.
    AppsChanged,
    /// What is pinned to the Windows taskbar.
    Pins(Vec<smooth_core::tasks::Shortcut>),
    Name(String, String),
    Recent(Vec<(String, String)>),
    Files(String, Vec<os::files::Hit>),
    Weather(Option<Weather>),
    Towns(Vec<Town>),
    Events(Vec<Event>),
    Github(Vec<(Date, u8, u32)>),
    Limits(Vec<Plan>, Found),
    /// The threads of T3 Code, if they could be read.
    Agents(Option<Vec<Agent>>),
    /// A small picture of the desktop, its colour, and blurred ones for glass, by screen.
    Wallpaper(Pixels, Option<Color>, Vec<(isize, Pixels)>),
    Wallpapers(Vec<String>),
    ChosenIcon(String, String),
    /// Colour under the pointer while picking; `true` when it was clicked.
    Picked(Option<(Color, i32, i32, bool)>),
}

/// A way back to the interface's thread, which it wakes up.
#[derive(Clone)]
pub struct Link {
    tx: Sender<Msg>,
    host: isize,
    woken: Arc<AtomicBool>,
}
impl Link {
    pub fn new(host: isize) -> (Link, Receiver<Msg>) {
        let (tx, rx) = channel();
        (Link { tx, host, woken: Default::default() }, rx)
    }
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.wake();
    }
    pub fn wake(&self) {
        // One wake-up is enough for any number of messages.
        if !self.woken.swap(true, SeqCst) {
            unsafe {
                let _ = PostMessageW(Some(hwnd(self.host)), crate::win::WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
    /// Call before reading the messages.
    pub fn awake(&self) {
        self.woken.store(false, SeqCst);
    }
    pub fn post<T: 'static>(&self, wrap: fn(T) -> Msg) -> Post<T> {
        let me = Mutex::new(self.clone());
        Arc::new(move |v| me.lock().unwrap().send(wrap(v)))
    }
}

/// Loads pictures on demand with at most 2 workers that exit after 10 s of idle time.
pub struct Loader {
    tx: Sender<String>,
    rx: Arc<Mutex<Receiver<String>>>,
    workers: Arc<AtomicUsize>,
    link: Link,
}
impl Loader {
    const MAX_WORKERS: usize = 2;
    const IDLE: Duration = Duration::from_secs(10);

    pub fn new(link: &Link) -> Loader {
        let (tx, rx) = channel::<String>();
        Loader { tx, rx: Arc::new(Mutex::new(rx)), workers: Arc::new(AtomicUsize::new(0)), link: link.clone() }
    }
    pub fn load(&self, key: String) {
        let _ = self.tx.send(key);
        // Spawn a worker on demand up to MAX_WORKERS; idle workers exit cleanly after IDLE.
        let mut cur = self.workers.load(SeqCst);
        let claimed = loop {
            if cur >= Self::MAX_WORKERS {
                break false;
            }
            match self.workers.compare_exchange_weak(cur, cur + 1, SeqCst, SeqCst) {
                Ok(_) => break true,
                Err(next) => cur = next,
            }
        };
        if claimed {
            let (rx, workers, link) = (self.rx.clone(), self.workers.clone(), self.link.clone());
            thread("pictures", move || {
                loop {
                    let key = rx.lock().unwrap().recv_timeout(Self::IDLE);
                    match key {
                        Ok(key) => {
                            let p = crate::icons::load(&key);
                            link.send(Msg::Icon(key, p));
                        }
                        Err(_) => break,
                    }
                }
                workers.fetch_sub(1, SeqCst);
            });
        }
    }
}

#[derive(Default)]
struct ClipQueue {
    closed: AtomicBool,
    changed: AtomicBool,
    archives: AtomicUsize,
}
pub struct Clips {
    tx: Sender<ClipRequest>,
    queue: Arc<ClipQueue>,
}
impl Drop for Clips {
    fn drop(&mut self) {
        self.queue.closed.store(true, SeqCst);
    }
}
impl Clips {
    pub fn changed(&self) {
        if !self.queue.changed.swap(true, SeqCst) {
            let _ = self.tx.send(ClipRequest::Changed);
        }
    }
    pub fn archive(&self, image: &Arc<crate::capture::CommittedImage>) -> bool {
        // A slow disk must never retain an unbounded stream of full-resolution images.
        if self.queue.archives.fetch_add(1, SeqCst) >= 2 {
            self.queue.archives.fetch_sub(1, SeqCst);
            return false;
        }
        if self.tx.send(ClipRequest::Archive(image.clone())).is_err() {
            self.queue.archives.fetch_sub(1, SeqCst);
            return false;
        }
        true
    }
}

enum ClipRequest {
    Changed,
    Archive(Arc<crate::capture::CommittedImage>),
}
/// An unpublished PNG belongs to one history session. Dropping a queued result
/// (including when history was turned off and back on) discards only its staging file.
struct PendingPng(PathBuf);
impl PendingPng {
    fn reserve(dir: &std::path::Path) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let p = dir.join(format!(".{}-{}.pending", std::process::id(), NEXT.fetch_add(1, SeqCst)));
        std::fs::File::create_new(&p).ok()?;
        Some(Self(p))
    }
}
impl Drop for PendingPng {
    fn drop(&mut self) {
        if std::fs::remove_file(&self.0).is_ok() {
            if let Some(dir) = self.0.parent() {
                let _ = std::fs::remove_dir(dir);
            }
        }
    }
}
fn existing_png(dir: &std::path::Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "png") && p.is_file())
}

pub struct Copied {
    session: std::sync::Weak<ClipQueue>,
    pending: Option<PendingPng>,
    pub kind: StashKind,
    pub picture: Option<Picture>,
    /// A small version of a screenshot, to show at once.
    pub small: Option<Pixels>,
}

impl Copied {
    /// Publication and deletion are serialized by the UI. Never reinsert a
    /// reused file which was deleted while this message was in flight.
    pub fn publish(mut self) -> Option<Self> {
        if self.session.upgrade()?.closed.load(SeqCst) {
            return None;
        }
        if let StashKind::Image(name) = &mut self.kind {
            let path = PathBuf::from(&*name);
            if let Some(staged) = self.pending.take() {
                if let Some(saved) = existing_png(path.parent()?) {
                    *name = saved.to_string_lossy().into_owned();
                } else {
                    std::fs::rename(&staged.0, &path).ok()?;
                }
            } else if !path.is_file() {
                return None;
            }
        }
        Some(self)
    }
}

/// Reads what was copied, when told that something was. Programs may take their time to hand it over,
/// and a big picture takes a while to save.
pub fn clips(link: &Link) -> Clips {
    let (tx, rx) = channel::<ClipRequest>();
    let queue = Arc::new(ClipQueue::default());
    let service = Clips { tx, queue: queue.clone() };
    let link = link.clone();
    thread("clipboard", move || {
        let mut sequence = 0;
        while let Ok(req) = rx.recv() {
            if queue.closed.load(SeqCst) {
                break;
            }
            if let ClipRequest::Archive(image) = req {
                if let Some(c) = keep_picture(image.pixels(), None, true, false, &queue) {
                    if !queue.closed.load(SeqCst) {
                        link.send(Msg::Archived(Arc::downgrade(&image), c));
                    }
                }
                queue.archives.fetch_sub(1, SeqCst);
                continue;
            }
            queue.changed.store(false, SeqCst);
            // What we copied ourselves is already where it belongs.
            if os::clipboard::owner() == link.host {
                continue;
            }
            // Asked first: the program may be gone once its picture has been read.
            let from = os::clipboard::owner_program().unwrap_or_default();
            let shot = is_shot(&from, os::keys::since_snip());
            let plain = |kind| Some(Copied { session: Arc::downgrade(&queue), pending: None, kind, picture: None, small: None });
            let c = os::clipboard::read_except(0, &mut sequence, link.host).and_then(|c| match c {
                os::clipboard::Clip::Text(t) => plain(StashKind::Text(t)),
                os::clipboard::Clip::Files(f) => plain(StashKind::Files(f)),
                os::clipboard::Clip::Image(p) => keep_picture(&p, None, shot, true, &queue),
                os::clipboard::Clip::Png(b) => keep_picture(&os::image::decode(&b, 0).ok()?, Some(&b), shot, true, &queue),
            });
            if let Some(c) = c {
                if !queue.closed.load(SeqCst) {
                    link.send(Msg::Copied(sequence, c));
                }
            }
        }
    });
    service
}

#[test]
fn clipboard_queue_coalesces_updates_but_bounds_explicit_images() {
    let (tx, rx) = channel();
    let queue = Arc::new(ClipQueue::default());
    let clips = Clips { tx, queue: queue.clone() };
    for _ in 0..1000 {
        clips.changed();
    }
    let image = crate::capture::synthetic(Pixels { w: 2, h: 2, bgra: vec![0; 16] });
    assert!(clips.archive(&image));
    assert!(clips.archive(&image));
    assert!(!clips.archive(&image));
    assert_eq!(rx.try_iter().count(), 3);
    drop(clips);
    assert!(queue.closed.load(SeqCst));
}

/// The longer side of a picture that is looked at closely.
pub const BIG: u32 = 720;
fn picture_key(p: &Pixels) -> u64 {
    let (pairs, tail) = p.bgra.as_chunks::<8>();
    let mix = |h: u64, c: u64| (h.rotate_left(5) ^ c).wrapping_mul(0x517c_c1b7_2722_0a95);
    let sum = pairs.iter().fold(p.w as u64 * 31 + p.h as u64, |h, c| mix(h, u64::from_le_bytes(*c)));
    // An odd-sized crop has a final unpaired BGRA pixel. Include it as well.
    if tail.is_empty() {
        sum
    } else {
        let mut last = [0; 8];
        last[..tail.len()].copy_from_slice(tail);
        mix(sum, u64::from_le_bytes(last))
    }
}

#[test]
fn odd_sized_screenshots_do_not_lose_the_last_pixel() {
    let mut p = Pixels { w: 3, h: 3, bgra: vec![255; 36] };
    let before = picture_key(&p);
    p.bgra[32] = 0;
    assert_ne!(before, picture_key(&p));
}

/// Save a picture that was copied. It gets a name that says something wherever it is dragged to, in a
/// folder of its own.
fn keep_picture(p: &Pixels, png: Option<&[u8]>, shot: bool, preview: bool, queue: &Arc<ClipQueue>) -> Option<Copied> {
    let dir = data_dir().join("stash");
    // The same picture gets the same name, so copying it twice keeps it once.
    let sum = picture_key(p);
    let own = dir.join(format!("{sum:016x}"));
    // Versions before 0.4 had no folders.
    let old = own.with_extension("png");
    let mut pending = None;
    let path = match Some(old).filter(|o| o.is_file()).or_else(|| existing_png(&own)) {
        Some(p) => p,
        None => {
            std::fs::create_dir_all(&own).ok()?;
            let what = if shot { tr("Screenshot") } else { tr("Picture") };
            let path = own.join(format!("{what} {}.png", date::stamp(os::util::local_now())));
            let tmp = PendingPng::reserve(&own)?;
            match png {
                Some(b) => std::fs::write(&tmp.0, b).ok()?,
                None => os::image::save_png(&tmp.0, p).ok()?,
            }
            pending = Some(tmp);
            path
        }
    };
    let k = (BIG as f32 / p.w.max(p.h) as f32).min(1.0);
    let bytes = pending.as_ref().map_or(&path, |p| &p.0).metadata().ok()?.len();
    Some(Copied {
        pending,
        session: Arc::downgrade(queue),
        picture: Some(Picture { w: p.w, h: p.h, bytes, shot }),
        small: (shot && preview).then(|| p.shrink((p.w as f32 * k) as u32, (p.h as f32 * k) as u32)),
        kind: StashKind::Image(path.to_string_lossy().into_owned()),
    })
}

#[test]
fn pending_history_cannot_outlive_its_session_or_revive_a_deleted_image() {
    let root = std::env::temp_dir().join(format!("monolith-stage-{}-{}", std::process::id(), os::util::now()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("shot.png");
    let queue = Arc::new(ClipQueue::default());
    let item = |pending| Copied { session: Arc::downgrade(&queue), pending, kind: StashKind::Image(path.to_string_lossy().into_owned()), small: None, picture: None };
    let first = PendingPng::reserve(&root).unwrap();
    let second = PendingPng::reserve(&root).unwrap();
    let com = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
    let pixels = Pixels { w: 5, h: 3, bgra: (0..15).flat_map(|i| [i * 10, 34, 222 - i, 255]).collect() };
    os::image::save_png(&first.0, &pixels).unwrap();
    item(Some(first)).publish().unwrap();
    item(Some(second)).publish().unwrap();
    assert_eq!(os::image::load(path.to_str().unwrap(), 0).unwrap(), pixels);
    if com.is_ok() {
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
    }
    let stale = item(None);
    std::fs::remove_file(&path).unwrap();
    assert!(stale.publish().is_none());
    let tmp = PendingPng::reserve(&root).unwrap();
    queue.closed.store(true, SeqCst);
    assert!(item(Some(tmp)).publish().is_none());
    assert!(!root.exists());
}

/// What to sample on a stats tick.
#[derive(Clone, Copy, Debug)]
pub struct StatsReq {
    pub mask: os::stats::SampleMask,
    /// `Some(true)` lists top memory consumers, `Some(false)` top CPU consumers.
    pub top: Option<bool>,
}

/// Measures only the requested hardware metrics when asked.
pub fn stats(link: &Link) -> Sender<StatsReq> {
    let (tx, rx) = channel::<StatsReq>();
    let link = link.clone();
    thread("stats", move || {
        let mut s = os::stats::Sampler::default();
        while let Ok(mut req) = rx.recv() {
            while let Ok(r) = rx.try_recv() {
                req = r;
            }
            let now = s.sample(req.mask);
            link.send(Msg::Stats(now, req.top.map(|m| s.top(6, m))));
        }
    });
    tx
}

static APPS: AtomicU64 = AtomicU64::new(0);
pub fn apps(link: &Link) {
    let link = link.clone();
    let turn = APPS.fetch_add(1, SeqCst) + 1;
    thread("apps", move || {
        // Quick to read, so the bar does not wait for the list of apps to have its pins.
        link.send(Msg::Pins(os::apps::taskbar_pins()));
        let mut v = os::apps::installed();
        for g in os::apps::steam() {
            // Steam puts shortcuts of its own into the Start menu.
            if !v.iter().any(|a| a.name == g.name) {
                v.push(g);
            }
        }
        v.sort_by_key(|a| a.name.chars().flat_map(|c| smooth_core::search::fold(c).to_lowercase()).collect::<String>());
        // A newer scan has started in the meantime.
        if APPS.load(SeqCst) == turn {
            link.send(Msg::Apps(v));
        }
    });
}
/// Remove an app, and tell when it is gone. An uninstaller asks questions and starts others to do the
/// work, so what counts is the list of Windows. After ten minutes nobody waits any more.
pub fn uninstall(link: &Link, a: os::apps::App) {
    let link = link.clone();
    thread("uninstall", move || {
        let there = || match &a.remove {
            Remove::Entry(e) => os::apps::listed(e),
            Remove::Steam(_) => os::apps::steam().iter().any(|g| g.id == a.id),
            _ => false,
        };
        let done = match os::apps::uninstall(&a.remove) {
            Ok(false) => return,
            Ok(true) => {
                let mut turns = 0;
                while there() {
                    turns += 1;
                    if turns > 300 {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                Ok(())
            }
            Err(e) => Err(e),
        };
        link.send(Msg::Uninstalled(a.id, a.name, done));
    });
}
pub fn describe(link: &Link, exe: String) {
    let link = link.clone();
    thread("name", move || {
        let name = os::wins::describe(&exe);
        link.send(Msg::Name(exe, name));
    });
}
pub fn recent(link: &Link) {
    let link = link.clone();
    thread("recent", move || link.send(Msg::Recent(os::apps::recent(6))));
}
pub fn wallpapers(link: &Link) {
    let link = link.clone();
    thread("wallpapers", move || link.send(Msg::Wallpapers(os::wallpaper::choices(60))));
}

static QUERY: AtomicU64 = AtomicU64::new(0);
pub fn files(link: &Link, query: String) {
    let link = link.clone();
    let turn = QUERY.fetch_add(1, SeqCst) + 1;
    thread("files", move || {
        const MAX: usize = 8;
        // Something else may be typed in the meantime.
        let current = || QUERY.load(SeqCst) == turn;
        let mut hits = os::files::search(&query, MAX).unwrap_or_default();
        if current() {
            link.send(Msg::Files(query.clone(), hits.clone()));
        }
        if hits.len() < MAX && current() {
            let more = os::files::elsewhere(&query, MAX - hits.len());
            if !more.is_empty() && current() {
                hits.extend(more);
                link.send(Msg::Files(query, hits));
            }
        }
    });
}

pub fn weather(link: &Link, t: &Town) {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.3}&longitude={:.3}&current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day&hourly=temperature_2m,weather_code,precipitation_probability&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=7",
        t.lat, t.lon
    );
    let link = link.clone();
    thread("weather", move || link.send(Msg::Weather(os::web::get(&url).ok().and_then(|j| feeds::weather(&j)))));
}
pub fn towns(link: &Link, name: &str) {
    let lang = match smooth_core::i18n::locale() {
        smooth_core::i18n::Locale::En => "en",
        smooth_core::i18n::Locale::Zh => "zh",
    };
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?count=6&language={lang}&name={}", smooth_core::search::encode(name));
    let link = link.clone();
    thread("towns", move || link.send(Msg::Towns(os::web::get(&url).map(|j| feeds::towns(&j)).unwrap_or_default())));
}
/// Calendars from last year to next year; a calendar that cannot be fetched keeps its last copy.
pub fn calendars(link: &Link, urls: Vec<String>) {
    let link = link.clone();
    thread("calendars", move || {
        let today = Date::of(os::util::local_now());
        let dir = data_dir().join("calendars");
        let _ = std::fs::create_dir_all(&dir);
        let mut all = vec![];
        for u in &urls {
            let copy = dir.join(format!("{:016x}.ics", hash(u)));
            let text = match os::web::get(u) {
                Ok(t) if t.contains("BEGIN:VCALENDAR") => {
                    let _ = smooth_core::store::write_atomic(&copy, t.as_bytes());
                    t
                }
                _ => std::fs::read_to_string(&copy).unwrap_or_default(),
            };
            all.extend(ics::events(&text, today.add(-60), today.add(370), &to_local));
        }
        all.sort_by_key(|e| e.start);
        link.send(Msg::Events(all));
    });
}
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}
pub fn github(link: &Link, user: &str) {
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    let url = format!("https://github.com/users/{user}/contributions");
    let link = link.clone();
    thread("github", move || {
        if let Ok(t) = os::web::get(&url) {
            link.send(Msg::Github(feeds::contributions(&t)));
        }
    });
}

/// Where the status line command leaves what Claude Code told it.
pub fn claude_file() -> PathBuf {
    data_dir().join("claude.json")
}
fn age(p: &std::path::Path) -> Option<i64> {
    Some(p.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}
/// What the search for limits came upon.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// Accounts T3 Code knows; `None` when it is not on this PC.
    pub t3: Option<usize>,
    /// Accounts in each source of one's own.
    pub own: Vec<usize>,
}

pub fn agents(link: &Link) {
    let link = link.clone();
    thread("agents", move || {
        let rows = os::agents::root().and_then(|r| os::agents::read(&r));
        link.send(Msg::Agents(rows.map(|r| smooth_core::agents::agents(&r))));
    });
}
/// Reads the limits the tools left on this computer, and whatever else the settings name.
pub fn limits(link: &Link, cfg: &smooth_core::config::Ai) {
    let (link, cfg) = (link.clone(), cfg.clone());
    thread("limits", move || {
        let f = claude_file();
        let mut all: Vec<Plan> = std::fs::read_to_string(&f).ok().and_then(|t| usage::claude(&t, age(&f)?)).into_iter().collect();
        if cfg.codex {
            all.extend(codex());
        }
        let accounts = os::agents::root().and_then(|root| monolith_ai::quotas(&root));
        let available = accounts.is_some();
        let mut t3: Vec<Plan> = accounts.into_iter().flatten().filter_map(usage::from_quota).collect();
        // It reads all accounts together, so one that stayed behind was removed there.
        let newest = t3.iter().map(|p| p.seen).max().unwrap_or(0);
        t3.retain(|p| p.seen > newest - 86400);
        let mut found = Found { t3: available.then_some(t3.len()), own: vec![] };
        if cfg.t3 {
            all.extend(t3);
        }
        for s in &cfg.sources {
            let own = match s.starts_with("https://") {
                true => usage::own(&fetched(s), s, os::util::now()),
                false => std::fs::read_to_string(s).map(|t| usage::own(&t, s, age(s.as_ref()).unwrap_or(0))).unwrap_or_default(),
            };
            found.own.push(own.len());
            all.extend(own);
        }
        all = usage::merge(all);
        // Claude and Codex first, accounts of one service together.
        let maker: Vec<String> = all.iter().map(|p| p.maker.clone()).collect();
        all.sort_by_key(|p| match p.id.as_str() {
            "claude" => 0,
            "codex" => 1,
            _ => 2 + maker.iter().position(|m| *m == p.maker).unwrap_or(0),
        });
        link.send(Msg::Limits(all, found));
    });
}
/// A page, asked for at most every five minutes.
fn fetched(url: &str) -> String {
    static KEPT: Mutex<Vec<(String, Instant, String)>> = Mutex::new(vec![]);
    let mut kept = KEPT.lock().unwrap();
    if let Some(k) = kept.iter().find(|k| k.0 == url && k.1.elapsed().as_secs() < 290) {
        return k.2.clone();
    }
    let text = os::web::get(url).unwrap_or_default();
    kept.retain(|k| k.0 != url);
    kept.push((url.into(), Instant::now(), text.clone()));
    text
}
fn codex() -> Option<Plan> {
    use std::io::{Read, Seek, SeekFrom};
    let root = monolith_ai::codex(&PathBuf::from(std::env::var_os("USERPROFILE")?)).join("sessions");
    // Year, month, day: the newest folders are the last ones by name.
    let newest = |p: &PathBuf| {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        v.sort();
        v.reverse();
        v
    };
    let days = newest(&root).into_iter().take(2).flat_map(|y| newest(&y).into_iter().take(2)).flat_map(|m| newest(&m).into_iter().take(4));
    let mut files: Vec<_> = days.take(6).flat_map(|d| newest(&d)).filter_map(|f| Some((age(&f)?, f))).collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.iter().take(5).find_map(|(at, f)| {
        // The limits are repeated all the time, so the end of the file is enough.
        let mut f = std::fs::File::open(f).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(512 << 10))).ok()?;
        let mut b = vec![];
        f.read_to_end(&mut b).ok()?;
        usage::codex(&String::from_utf8_lossy(&b), *at)
    })
}

/// `screens`: the ones that need a blurred picture, as id, x, y, width, height.
pub fn wallpaper(link: &Link, main: (i32, i32), screens: Vec<(isize, i32, i32, i32, i32)>) {
    let link = link.clone();
    thread("wallpaper", move || {
        let small = os::wallpaper::pixels(&os::wallpaper::current(main.0, main.1), 320, 180);
        let accent = smooth_core::color::accent(&small.rgba());
        let blurred = screens
            .into_iter()
            .map(|(id, x, y, w, h)| {
                let mut p = os::wallpaper::pixels(&os::wallpaper::current(x + w / 2, y + h / 2), (w / 8).max(1) as u32, (h / 8).max(1) as u32);
                p.blur(9);
                (id, p)
            })
            .collect();
        link.send(Msg::Wallpaper(small, accent, blurred));
    });
}

/// Let the user choose a picture for an app.
pub fn choose_icon(link: &Link, id: String) {
    let link = link.clone();
    thread("icon", move || {
        if let Some(p) = crate::pick::file() {
            link.send(Msg::ChosenIcon(id, p));
        }
    });
}
