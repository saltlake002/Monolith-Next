//! Settings. One TOML file; anything missing or wrong falls back to its default.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

macro_rules! choice {
    ($(#[$m:meta])* $n:ident { $($v:ident),+ }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "kebab-case")]
        pub enum $n { #[default] $($v),+ }
        impl $n { pub const ALL: &'static [$n] = &[$($n::$v),+]; }
    };
}

choice!(
    /// When the bar leaves by itself.
    Hide { Never, Covered, Always }
);
choice!(
    /// Which limit of an account stands for all of them.
    Number { Fullest, Session, Week }
);
choice!(
    /// What the numbers and rings of the AI limits stand for.
    Count { Left, Used }
);
choice!(
    /// Which news of the agents in T3 Code the pill tells: none, only when one cannot go on alone, or also when one is done.
    Agents { Off, Needed, All }
);
/// Where an AI account is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Seat {
    #[default]
    #[serde(alias = "bar")]
    Panel,
    Hidden,
}
impl Seat {
    pub const ALL: &'static [Seat] = &[Seat::Panel, Seat::Hidden];
}
choice!(Glass { Live, Wallpaper, Solid });
choice!(MotionStyle { Springy, Calm });
choice!(MotionSpeed { Normal, Relaxed, Snappy });
choice!(Clock { Auto, H24, H12 });
choice!(Lang { Auto, En, Zh });
choice!(Size { Normal, Small, Large, Larger });
choice!(Engine { Google, DuckDuckGo, Bing, Brave });

impl Size {
    pub fn factor(self) -> f32 {
        match self {
            Size::Small => 0.88,
            Size::Normal => 1.0,
            Size::Large => 1.14,
            Size::Larger => 1.3,
        }
    }
}

impl Engine {
    pub fn url(self, q: &str) -> String {
        let base = match self {
            Engine::Google => "https://www.google.com/search?q=",
            Engine::DuckDuckGo => "https://duckduckgo.com/?q=",
            Engine::Bing => "https://www.bing.com/search?q=",
            Engine::Brave => "https://search.brave.com/search?q=",
        };
        format!("{base}{}", crate::search::encode(q))
    }
    pub fn name(self) -> &'static str {
        match self {
            Engine::Google => "Google",
            Engine::DuckDuckGo => "DuckDuckGo",
            Engine::Bing => "Bing",
            Engine::Brave => "Brave",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Island {
    Pill,
    Memory,
    Cpu,
    Disk,
    Network,
    Ai,
    Music,
    Shot,
}

impl Island {
    pub const ALL: &'static [Island] = &[Island::Pill, Island::Memory, Island::Cpu, Island::Disk, Island::Network, Island::Ai, Island::Music, Island::Shot];
    /// The pill is the bar itself; the rest can be switched off.
    pub fn fixed(self) -> bool {
        matches!(self, Island::Pill)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: General,
    pub look: Look,
    pub bar: Bar,
    pub home: Home,
    pub search: SearchCfg,
    pub alerts: Alerts,
    pub games: Games,
    pub feeds: Feeds,
    pub ai: Ai,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub language: Lang,
    pub size: Size,
    pub clock: Clock,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub glass: Glass,
    /// 0.3 (clear) – 0.95 (nearly solid).
    pub tint: f32,
    pub font: String,
    pub style: MotionStyle,
    pub speed: MotionSpeed,
    pub marquee: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bar {
    pub all_screens: bool,
    pub hide: Hide,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Home {
    pub media: bool,
    pub stash: bool,
    pub focus_minutes: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchCfg {
    pub engine: Engine,
    pub files: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alerts {
    pub do_not_disturb: bool,
    pub in_pill: bool,
    pub codes: bool,
    pub seconds: u32,
    pub agents: Agents,
    /// Screenshots wait in the pill for a moment, to be dragged somewhere.
    pub shots: bool,
    pub muted: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Games {
    pub exes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Feeds {
    pub clipboard: bool,
    pub screenshot_index: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ai {
    /// Read what T3 Code knows.
    pub t3: bool,
    pub codex: bool,
    /// Files and https addresses with numbers of one's own.
    pub sources: Vec<String>,
    pub number: Number,
    pub count: Count,
    pub warn: bool,
    /// By account. For the others see `usage::seats`.
    pub accounts: BTreeMap<String, Seat>,
}

impl Default for General {
    fn default() -> Self {
        Self { language: Lang::Auto, size: Size::Normal, clock: Clock::Auto }
    }
}
impl Default for Look {
    fn default() -> Self {
        Self { glass: Glass::Live, tint: 0.62, font: String::new(), style: MotionStyle::Springy, speed: MotionSpeed::Normal, marquee: true }
    }
}
impl Default for Bar {
    fn default() -> Self {
        Self { all_screens: true, hide: Hide::Never }
    }
}
impl Default for Home {
    fn default() -> Self {
        Self { media: true, stash: true, focus_minutes: 25 }
    }
}
impl Default for SearchCfg {
    fn default() -> Self {
        Self { engine: Engine::Google, files: true }
    }
}
impl Default for Alerts {
    fn default() -> Self {
        Self { do_not_disturb: false, in_pill: true, codes: true, seconds: 6, agents: Agents::Off, shots: true, muted: vec![] }
    }
}
impl Default for Feeds {
    fn default() -> Self {
        Self { clipboard: true, screenshot_index: true }
    }
}

impl Default for Ai {
    fn default() -> Self {
        Self { t3: true, codex: true, sources: vec![], number: Number::Fullest, count: Count::Left, warn: true, accounts: BTreeMap::new() }
    }
}
impl Ai {
    /// What to show for a limit of which this share, 0–1, is used.
    pub fn shown(&self, used: f32) -> f32 {
        match self.count {
            Count::Left => 1.0 - used,
            Count::Used => used,
        }
    }
}
impl Config {
    /// One bad value must not throw away the whole file, so each section is read on its own.
    pub fn parse(text: &str) -> Config {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let Ok(t) = text.parse::<toml::Table>() else { return Config::default() };
        fn section<T: for<'a> Deserialize<'a> + Default + Serialize>(t: &toml::Table, k: &str) -> T {
            let Some(v) = t.get(k) else { return T::default() };
            if let Ok(x) = v.clone().try_into() {
                return x;
            }
            // Drop the keys that do not parse, keep the rest.
            let mut good = toml::Table::new();
            for (key, val) in v.as_table().into_iter().flatten() {
                let mut one = toml::Table::new();
                one.insert(key.clone(), val.clone());
                if toml::Value::Table(one).try_into::<T>().is_ok() {
                    good.insert(key.clone(), val.clone());
                }
            }
            toml::Value::Table(good).try_into().unwrap_or_default()
        }
        let mut c = Config {
            general: section(&t, "general"),
            look: section(&t, "look"),
            bar: section(&t, "bar"),
            home: section(&t, "home"),
            search: section(&t, "search"),
            alerts: section(&t, "alerts"),
            games: section(&t, "games"),
            feeds: section(&t, "feeds"),
            ai: section(&t, "ai"),
        };
        c.repair();
        c
    }
    pub fn repair(&mut self) {
        self.look.tint = if self.look.tint.is_finite() { self.look.tint.clamp(0.3, 0.95) } else { 0.62 };
        self.alerts.seconds = self.alerts.seconds.clamp(2, 60);
        self.home.focus_minutes = self.home.focus_minutes.clamp(1, 240);
    }
    pub fn load(path: &Path) -> Config {
        let Some(t) = crate::store::read(path) else { return Config::default() };
        if t.parse::<toml::Table>().is_err() {
            // A slip made by hand would otherwise be lost for good with the next change.
            let _ = std::fs::copy(path, path.with_extension("broken.toml"));
        }
        Config::parse(&t)
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        // Preserve retired sections and keys if another build shares this file,
        // including UTF-8 BOM or UTF-16 files written by Windows editors.
        // Replace owned values as a whole so deleted accounts cannot reappear.
        let mut merged = match std::fs::read(path) {
            Ok(bytes) => {
                let (text, _) = crate::store::decode_text(&bytes);
                text.parse::<toml::Table>().unwrap_or_default()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
            Err(e) => return Err(e),
        };
        for (key, value) in toml::Table::try_from(self).map_err(std::io::Error::other)? {
            match (merged.get_mut(&key), value) {
                (Some(toml::Value::Table(old)), toml::Value::Table(new)) => old.extend(new),
                (_, value) => {
                    merged.insert(key, value);
                }
            }
        }
        let text = toml::to_string_pretty(&merged).map_err(std::io::Error::other)?;
        crate::store::write_atomic(path, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_keeps_retired_keys_but_replaces_account_preferences() {
        let path = std::env::temp_dir().join(format!("monolith-config-{}-{}.toml", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::write(&path, "[home]\nmedia = false\nlegacy = 7\n[old]\ncolor = 'blue'\n[ai.accounts]\nclaude = 'hidden'\n").unwrap();
        let mut cfg = Config::load(&path);
        cfg.home.focus_minutes = 45;
        cfg.ai.accounts.clear();
        cfg.save(&path).unwrap();
        let stored = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        let tree = stored.parse::<toml::Table>().unwrap();
        assert_eq!(tree["old"]["color"].as_str(), Some("blue"));
        assert_eq!(tree["home"]["legacy"].as_integer(), Some(7));
        assert!(!cfg.home.media);
        assert_eq!(Config::parse(&stored), cfg);
    }

    #[test]
    fn round_trip() {
        let mut c = Config::default();
        c.general.language = Lang::Zh;
        c.bar.hide = Hide::Covered;
        c.home.focus_minutes = 45;
        c.feeds.clipboard = false;
        c.ai.accounts.insert("claude".into(), Seat::Hidden);
        assert!(!Config::parse("[bar]\nall_screens = false").bar.all_screens);
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()), c);
    }

    #[test]
    fn one_bad_value_costs_one_value() {
        let c = Config::parse("[look]\ntint = \"lots\"\nglass = \"solid\"\n[general]\nclock = \"h24\"\nsize = \"gigantic\"\n[bar]\norder = [\"cpu\", \"cpu\"]\n");
        assert_eq!((c.look.glass, c.look.tint, c.general.clock, c.general.size), (Glass::Solid, 0.62, Clock::H24, Size::Normal));
        assert_eq!(Config::parse("not toml ["), Config::default());
    }
    #[test]
    fn retired_full_bar_keys_are_ignored() {
        let c = Config::parse("[bar]\nisland = false\norder = [\"status\"]\nmagnify = false\n[general]\nreplace_taskbar = false\n");
        assert!(c.bar.all_screens);
        assert_eq!(c, Config::default());
    }
    #[test]
    fn legacy_pruned_keys_parse_cleanly() {
        let toml = r#"
[general]
language = "zh"
name = "Ola"
clock = "h12"
week_starts_monday = false

[bar]
all_screens = false
hide = "always"
pins = ["a", "b"]
start_pins = ["c"]
[bar.icons]
app = "C:\\x.png"

[weather]
units = "fahrenheit"
[weather.town]
name = "Warsaw"
region = "PL"
lat = 52.2
lon = 21.0

[home]
media = false
timer = false
stash = false
todo = false
notifications = false
calendar = false
focus_minutes = 40

[search]
engine = "brave"
files = false
recent = false
all_apps = false

[feeds]
github = "octocat"
calendars = ["https://example.com/a.ics"]
clipboard = false

[ai.accounts]
x = "bar"
y = "hidden"
"#;
        let c = Config::parse(toml);
        assert_eq!((c.general.language, c.general.clock), (Lang::Zh, Clock::H12));
        assert_eq!((c.bar.all_screens, c.bar.hide), (false, Hide::Always));
        assert_eq!((c.home.media, c.home.stash, c.home.focus_minutes), (false, false, 40));
        assert_eq!((c.search.engine, c.search.files), (Engine::Brave, false));
        assert!(!c.feeds.clipboard);
        assert_eq!(c.ai.accounts.get("x"), Some(&Seat::Panel));
        assert_eq!(c.ai.accounts.get("y"), Some(&Seat::Hidden));
    }
    #[test]
    fn limits_count_down_unless_told_otherwise() {
        let ai = |s: &str| Config::parse(s).ai;
        assert_eq!((ai("").shown(0.25), ai("[ai]\ncount = \"used\"\n").shown(0.25)), (0.75, 0.25));
    }
    #[test]
    fn a_broken_file_is_kept() {
        let p = std::env::temp_dir().join(format!("smooth-{}.toml", std::process::id()));
        std::fs::write(&p, "[look\ntint = 0.5").unwrap();
        assert_eq!(Config::load(&p), Config::default());
        let copy = p.with_extension("broken.toml");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "[look\ntint = 0.5");
        let _ = (std::fs::remove_file(p), std::fs::remove_file(copy));
    }
    #[test]
    fn save_handles_utf8_bom_and_utf16_files_without_losing_retired_keys() {
        let path = std::env::temp_dir().join(format!("monolith-bom-{}-{}.toml", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let src = "[old]\nkeep = 42\n[home]\nfocus_minutes = 30\n";
        let mut utf16 = vec![0xffu8, 0xfe];
        utf16.extend(src.encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(&path, &utf16).unwrap();
        let mut cfg = Config::load(&path);
        assert_eq!(cfg.home.focus_minutes, 30);
        cfg.home.focus_minutes = 50;
        cfg.save(&path).unwrap();
        let stored = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let tree = stored.parse::<toml::Table>().unwrap();
        assert_eq!(tree["old"]["keep"].as_integer(), Some(42));
        assert_eq!(Config::parse(&stored).home.focus_minutes, 50);
    }

    #[test]
    fn values_are_clamped_and_retired_look_keys_are_ignored() {
        let c = Config::parse("[look]\ntint = 9.0\ntheme = \"light\"\naccent = \"#ff00aa\"\nalbum_colour = false\nsync_display = true\n[alerts]\nseconds = 0\n");
        assert_eq!((c.look.tint, c.alerts.seconds), (0.95, 2));
        assert_eq!(c.look.glass, Glass::Live);
    }
}
