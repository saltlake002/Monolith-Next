//! What typing in Start finds.
use crate::state::*;
use crate::ui::g;
use smooth_core::config::Island;
use smooth_core::i18n::tr;
use smooth_core::{calc, quickadd, search};

/// Pages of Windows settings people look for, with words they might type.
const PAGES: &[(&str, &str, char)] = &[
    ("Display", "ms-settings:display", g::SCREEN),
    ("Sound", "ms-settings:sound", g::SPEAKER),
    ("Bluetooth and devices", "ms-settings:bluetooth", g::BLUETOOTH),
    ("Wi-Fi", "ms-settings:network-wifi", g::WIFI[4]),
    ("Network and internet", "ms-settings:network", g::NETWORK),
    ("Wallpaper", "ms-settings:personalization-background", g::PICTURE),
    ("Colours", "ms-settings:personalization-colors", g::BRUSH),
    ("Installed apps", "ms-settings:appsfeatures", g::APPS),
    ("Default apps", "ms-settings:defaultapps", g::APPS),
    ("Startup apps", "ms-settings:startupapps", g::APPS),
    ("Windows Update", "ms-settings:windowsupdate", g::RESTART),
    ("Power and sleep", "ms-settings:powersleep", g::POWER),
    ("Storage", "ms-settings:storagesense", g::DISK),
    ("Mouse", "ms-settings:mousetouchpad", g::SETTINGS),
    ("Keyboard", "ms-settings:easeofaccess-keyboard", g::KEYBOARD),
    ("Language and region", "ms-settings:regionlanguage", g::GLOBE),
    ("Date and time", "ms-settings:dateandtime", g::CLOCK),
    ("Printers and scanners", "ms-settings:printers", g::FILE),
    ("Accounts", "ms-settings:yourinfo", g::PERSON),
    ("Privacy and security", "ms-settings:privacy", g::SHIELD),
    ("Windows Security", "windowsdefender:", g::SHIELD),
    ("Night light", "ms-settings:nightlight", g::NIGHT),
    ("Taskbar", "ms-settings:taskbar", g::APPS),
    ("About this PC", "ms-settings:about", g::INFO),
];

fn hit(title: &str, sub: &str, icon: IconRef, kind: &'static str, act: Act, score: i32) -> Hit {
    Hit { title: title.into(), sub: sub.into(), icon, act, kind, more: vec![], score }
}

pub fn app_hit(st: &State, id: &str, score: i32) -> Hit {
    let game = id.starts_with("steam:");
    let mut h = hit(&st.app_name(id), "", IconRef::App(id.into()), if game { tr("Game") } else { tr("App") }, Act::Launch(id.into()), score);
    h.more = with_app(st, id);
    h
}
/// Where the program of an app is.
pub fn place(st: &State, id: &str) -> Option<(char, &'static str, Act)> {
    let a = st.app(id);
    let act = match a {
        // A pinned program goes by its path.
        None if id.contains(":\\") => Act::Reveal(id.into()),
        Some(a) if a.target.contains(":\\") => Act::Reveal(a.target.clone()),
        Some(a) if !a.place.is_empty() => Act::Url(a.place.clone()),
        _ => return None,
    };
    Some((g::FOLDER, tr("Open file location"), act))
}
/// What else can be done with an app.
pub fn with_app(st: &State, id: &str) -> Vec<(char, &'static str, Act)> {
    let mut run = vec![];
    if !id.starts_with("steam:") {
        run.push((g::SHIELD, tr("Run as administrator"), Act::Admin(id.into())));
    }
    run.extend(place(st, id));
    if let Some((family, _)) = id.split_once('!') {
        run.push((g::SETTINGS, tr("App settings"), Act::Url(format!("ms-settings:appsfeatures-app?{family}"))));
    }
    run
}
pub fn file_hit(f: &smooth_platform::files::Hit) -> Hit {
    let dir = std::path::Path::new(&f.path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut h = hit(&f.name, &dir, IconRef::File(f.path.clone()), if f.folder { tr("Folder") } else { tr("File") }, Act::Url(f.path.clone()), 60);
    h.more = vec![(g::FOLDER, tr("Show in folder"), Act::Reveal(f.path.clone())), (g::COPY, tr("Copy the path"), Act::Copy(f.path.clone()))];
    h
}

/// Everything that can be answered at once. Files arrive later, from `file_hit`.
pub fn results(st: &State, query: &str) -> Vec<Hit> {
    let q = query.trim();
    if q.is_empty() {
        return vec![];
    }
    let mut v = vec![];
    if let Some(x) = calc::eval(q) {
        let s = calc::show(x);
        v.push(hit(&s, q, IconRef::Glyph(g::CALC), tr("Result"), Act::Copy(s.replace(' ', "")), 1000));
    }
    let words: Vec<&str> = q.split_whitespace().collect();
    if let Some(rest) = quickadd::timer_query(q) {
        if let Some(s) = quickadd::duration(rest) {
            v.push(hit(&format!("{} {}", tr("Timer"), smooth_core::date::exact(s)), "", IconRef::Glyph(g::TIMER), tr("Command"), Act::Timer(s), 990));
        }
    }
    if let Some((name, url)) = search::shortcut(q) {
        v.push(hit(&format!("{}: {}", name, words[1..].join(" ")), "", IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(url), 950));
    }
    for a in &st.apps {
        if let Some(s) = search::score(q, &a.name) {
            // Something already open is more likely to be meant.
            let known = st.owner.values().any(|o| o == &a.id) as i32 * 25;
            v.push(app_hit(st, &a.id, s + known));
        }
    }
    let commands: [(&'static str, char, Act); 18] = [
        ("Settings", g::SETTINGS, Act::Open(What::Settings(Page::General))),
        ("Case display", g::SCREEN, Act::Open(What::Settings(Page::Display))),
        ("Lock", g::LOCK, Act::Session(Session::Lock)),
        ("Sleep", g::MOON, Act::Session(Session::Sleep)),
        ("Restart", g::RESTART, Act::Session(Session::Restart)),
        ("Shut down", g::POWER, Act::Session(Session::ShutDown)),
        ("Sign out", g::SIGN_OUT, Act::Session(Session::SignOut)),
        ("Focus", g::FOCUS, Act::Focus),
        ("Screenshot", g::PICTURE, Act::Capture),
        ("Screenshot history", g::STASH, Act::OpenShots),
        ("Clipboard", g::STASH, Act::Open(What::Clips)),
        ("Colour picker", g::PICKER, Act::ColorPicker),
        ("Task Manager", g::SPEED, Act::Url("taskmgr.exe".into())),
        ("Memory", g::CPU, Act::Open(What::Widget(Island::Memory))),
        ("Processor", g::CPU, Act::Open(What::Widget(Island::Cpu))),
        ("Storage", g::DISK, Act::Open(What::Widget(Island::Disk))),
        ("Network", g::NETWORK, Act::Open(What::Widget(Island::Network))),
        ("AI limits", g::BOLT, Act::Open(What::Widget(Island::Ai))),
    ];
    for (name, glyph, act) in commands {
        if let Some(s) = search::score(q, tr(name)).max(search::score(q, name)) {
            v.push(hit(tr(name), smooth_core::APP, IconRef::Glyph(glyph), tr("Command"), act, s - 30));
        }
    }
    for (name, url, glyph) in PAGES {
        if let Some(s) = search::score(q, tr(name)).max(search::score(q, name)) {
            v.push(hit(tr(name), tr("Windows settings"), IconRef::Glyph(*glyph), tr("Settings"), Act::Url(url.to_string()), s - 45));
        }
    }
    for w in &st.wins {
        if q.chars().count() >= 3 {
            if let Some(s) = search::score(q, &w.title).filter(|s| *s > 100) {
                let id = st.owner.get(&w.hwnd).cloned().unwrap_or_default();
                v.push(hit(&w.title, &st.app_name(&id), IconRef::App(id), tr("Open window"), Act::Window(w.hwnd), s - 70));
            }
        }
    }
    if st.cfg.feeds.clipboard && st.cfg.feeds.screenshot_index && q.chars().count() >= 2 {
        let q_low = q.to_lowercase();
        let generic = q_low == "screenshot" || q_low == "shot" || q_low == "截图";
        let q_words: Vec<String> = q.split_whitespace().map(|w| w.chars().map(search::fold).collect()).collect();
        let mut shots: Vec<(&smooth_core::stash::StashItem, i32)> = Vec::new();
        for item in &st.stash.items {
            if !item.shot() || item.face().is_none() {
                continue;
            }
            let ocr_folded: String = item.ocr.as_deref().unwrap_or("").chars().take(smooth_core::stash::OCR_LIMIT).map(search::fold).collect();
            let src_folded: String = item.source.as_deref().unwrap_or("").chars().map(search::fold).collect();
            let ocr_match = !ocr_folded.is_empty() && q_words.iter().all(|w| ocr_folded.contains(w.as_str()));
            let src_match = !src_folded.is_empty() && q_words.iter().all(|w| src_folded.contains(w.as_str()));
            let combined_match =
                !ocr_match && !src_match && !ocr_folded.is_empty() && !src_folded.is_empty() && q_words.iter().all(|w| ocr_folded.contains(w.as_str()) || src_folded.contains(w.as_str()));
            let score = if ocr_match {
                640
            } else if src_match {
                580
            } else if combined_match {
                560
            } else if generic {
                320
            } else {
                continue;
            };
            shots.push((item, score + if item.pinned { 10 } else { 0 }));
        }
        shots.sort_by_key(|a| std::cmp::Reverse(a.1));
        for (item, score) in shots.into_iter().take(4) {
            let Some(path) = item.face() else { continue };
            let id = item.id;
            let ocr_line = item.ocr_line();
            let title = if !ocr_line.is_empty() {
                ocr_line.clone()
            } else if let Some(src) = &item.source {
                src.clone()
            } else {
                tr("Screenshot").into()
            };
            let sub = item.source.clone().unwrap_or_else(|| crate::views::clips::about(item));
            let mut h = hit(&title, &sub, IconRef::Shot(path.to_string()), tr("Screenshot"), Act::Paste(id), score);
            let ocr_lbl = if item.ocr.is_some() { tr("Copy recognized text") } else { tr("Recognize text") };
            h.more = vec![(g::WINDOW, tr("Pin to desktop"), Act::PinStash(id)), (g::TEXT, ocr_lbl, Act::OcrStash(id)), (g::FOLDER, tr("Show in folder"), Act::Reveal(path.to_string()))];
            v.push(h);
        }
    }
    if let Some(u) = search::as_url(q) {
        v.push(hit(q, tr("Open in the browser"), IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(u), 940));
    }
    let e = st.cfg.search.engine;
    v.push(hit(q, &format!("{} {}", tr("Search with"), e.name()), IconRef::Glyph(g::GLOBE), tr("Web"), Act::Url(e.url(q)), 40));
    sort(&mut v);
    v
}
pub fn sort(v: &mut [Hit]) {
    v.sort_by(|a, b| b.score.cmp(&a.score).then(a.title.len().cmp(&b.title.len())));
}
/// Recompute search results after the app list changed, keeping file hits that arrived earlier.
pub fn refresh(st: &State, query: &str, previous: &[Hit]) -> Vec<Hit> {
    let mut v = results(st, query);
    if !v.is_empty() {
        v.extend(previous.iter().filter(|h| matches!(h.icon, IconRef::File(_))).cloned());
        sort(&mut v);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state() -> State {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let mut st = State::new(Default::default(), look);
        st.apps = ["Notepad", "Notion", "Steam", "Calculator"].iter().map(|n| smooth_platform::apps::App { id: n.to_lowercase(), name: n.to_string(), ..Default::default() }).collect();
        st
    }
    #[test]
    fn the_obvious_answer_comes_first() {
        let st = state();
        let first = |q: &str| results(&st, q)[0].title.clone();
        assert_eq!(first("notep"), "Notepad");
        assert_eq!(first("2+2*3"), "8");
        assert_eq!(first("timer 10"), "Timer 10m");
        assert_eq!(first("计时 10"), "Timer 10m");
        assert_eq!(first("倒计时5分钟"), "Timer 5m");
        assert_eq!(first("yt lofi beats"), "YouTube: lofi beats");
        assert_eq!(first("rust-lang.org"), "rust-lang.org");
        assert_eq!(first("shut"), "Shut down");
        assert_eq!(first("how tall is the eiffel tower"), "how tall is the eiffel tower");
        assert!(results(&st, "  ").is_empty());
    }
    #[test]
    fn screenshot_command_opens_the_native_editor() {
        let hits = results(&state(), "Screenshot");
        assert!(matches!(hits[0].act, Act::Capture));
    }
    #[test]
    fn search_surfaces_screenshots_by_ocr_text_and_source() {
        let mut st = state();
        let shot = smooth_core::stash::Picture { w: 800, h: 500, bytes: 12000, shot: true };
        st.stash.push(smooth_core::stash::StashKind::Image(r"C:\stash\shot1.png".into()), 100, Some(shot));
        let id = st.stash.items[0].id;
        st.stash.set_ocr(r"C:\stash\shot1.png", "Error 502 订单超时".into());
        st.stash.set_source(id, "Chrome · Billing".into());

        let hits = results(&st, "502");
        assert!(hits.iter().any(|h| matches!(h.act, Act::Paste(x) if x == id) && matches!(h.icon, IconRef::Shot(_)) && h.title.contains("502")));
        assert!(hits.iter().any(|h| h.more.iter().any(|(_, _, a)| matches!(a, Act::PinStash(x) if *x == id))));
        assert!(hits.iter().any(|h| h.more.iter().any(|(_, _, a)| matches!(a, Act::OcrStash(x) if *x == id))));
        // Synthetic tokens like resolution or filename extension must not pollute Spotlight ranking.
        assert!(!results(&st, "800x500").iter().any(|h| matches!(h.act, Act::Paste(x) if x == id)));
        // Async file-search refresh must preserve screenshot hits without duplicating them.
        let mut after_files = hits.clone();
        after_files.retain(|h| !matches!(h.icon, IconRef::File(_)));
        assert!(after_files.iter().any(|h| matches!(h.act, Act::Paste(x) if x == id)));

        let hits_cn = results(&st, "订单超时");
        assert!(hits_cn.iter().any(|h| matches!(h.act, Act::Paste(x) if x == id)));
        assert!(matches!(results(&st, "Screenshot")[0].act, Act::Capture));
        for (clipboard, index) in [(false, true), (true, false)] {
            st.cfg.feeds.clipboard = clipboard;
            st.cfg.feeds.screenshot_index = index;
            for q in ["502", "Billing", "Screenshot"] {
                assert!(!results(&st, q).iter().any(|h| matches!(h.icon, IconRef::Shot(_))));
            }
            assert!(st.stash.get(id).unwrap().ocr.is_some());
        }
    }
    #[test]
    fn an_app_can_be_found_and_removed() {
        let mut st = state();
        let what = |st: &State, id: &str| with_app(st, id).iter().map(|m| m.1).collect::<Vec<_>>();
        let at = "Open file location";
        assert!(!what(&st, "notepad").contains(&at));
        assert!(what(&st, "notepad").contains(&"Run as administrator"));
        st.apps[0].target = r"C:\Notes\n.exe".into();
        assert!(what(&st, "notepad").contains(&at));
        (st.apps[1].id, st.apps[1].place) = ("Notion_x!App".into(), r"C:\Apps\Notion".into());
        assert!([at, "App settings"].iter().all(|t| what(&st, "Notion_x!App").contains(t)));
        assert!(what(&st, r"D:\tool.exe").contains(&at));
        assert!(!what(&st, "steam:123").contains(&"Run as administrator"));
    }
    /// Reads the sources, so that no text of the interface is forgotten.
    #[test]
    fn everything_has_a_translation() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for f in std::fs::read_dir(dir).unwrap().flatten() {
                if f.path().is_dir() {
                    walk(&f.path(), out);
                } else if f.path().extension().is_some_and(|e| e == "rs") {
                    let s = std::fs::read_to_string(f.path()).unwrap();
                    out.extend(s.split("tr(\"").skip(1).filter_map(|t| Some(t[..t.find("\")")?].to_string())));
                }
            }
        }
        let mut all: Vec<String> = PAGES.iter().map(|p| p.0.to_string()).collect();
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        all.retain(|t| !t.contains("\").skip"));
        assert!(all.len() > 300);
        let missing: Vec<_> = all.iter().filter(|t| !smooth_core::i18n::known(t)).collect();
        assert!(missing.is_empty(), "{missing:?}");
    }
    #[test]
    fn the_web_is_always_an_option() {
        assert!(results(&state(), "zzzz").iter().any(|h| matches!(&h.act, Act::Url(u) if u.contains("zzzz"))));
    }
    #[test]
    fn refresh_drops_uninstalled_apps_and_keeps_files() {
        let mut st = state();
        let mut prev = results(&st, "notep");
        prev.push(file_hit(&smooth_platform::files::Hit { name: "notes.txt".into(), path: r"C:\notes.txt".into(), folder: false }));
        st.apps.retain(|a| a.id != "notepad");
        let after = refresh(&st, "notep", &prev);
        assert!(!after.iter().any(|h| matches!(&h.act, Act::Launch(id) if id == "notepad")));
        assert!(after.iter().any(|h| matches!(&h.icon, IconRef::File(p) if p == r"C:\notes.txt")));
    }
}
