//! What was copied, newest first: texts, files, pictures, codes from messages.
use crate::color::Color;
use crate::i18n::tr;
use crate::search::fold;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// The clipboard can report the same capture more than once. Use the stash's
/// content identity, never a global cooldown that would swallow different shots.
#[derive(Default)]
pub struct ShotOffers(Option<(u64, Instant)>);

impl ShotOffers {
    pub fn accept(&mut self, id: u64, now: Instant) -> bool {
        if self.0.is_some_and(|(last, at)| last == id && now.saturating_duration_since(at) < Duration::from_millis(1250)) {
            return false;
        }
        self.0 = Some((id, now));
        true
    }

    pub fn recent(&self, now: Instant) -> bool {
        self.0.is_some_and(|(_, at)| now.saturating_duration_since(at) < Duration::from_secs(5))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum StashKind {
    Text(String),
    Files(Vec<String>),
    /// A PNG in the stash folder.
    Image(String),
    Code {
        code: String,
        from: String,
    },
}

/// What is known about a picture besides its name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub bytes: u64,
    /// Taken of the screen, and not copied from somewhere.
    pub shot: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StashItem {
    pub id: u64,
    pub at: i64,
    pub pinned: bool,
    pub kind: StashKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Picture>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// A part of the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    All,
    Shots,
    Pictures,
    Texts,
    Files,
}
impl Sort {
    pub const ALL: [Sort; 5] = [Sort::All, Sort::Shots, Sort::Pictures, Sort::Texts, Sort::Files];
}

impl StashItem {
    /// The picture that stands for it: itself, or the first one among copied files.
    pub fn face(&self) -> Option<&str> {
        match &self.kind {
            StashKind::Image(p) => Some(p),
            StashKind::Files(f) => f.iter().find(|f| is_picture(f)).map(String::as_str),
            _ => None,
        }
    }
    pub fn shot(&self) -> bool {
        self.picture.is_some_and(|p| p.shot)
    }
    /// The address, when the text is nothing else.
    pub fn link(&self) -> Option<&str> {
        let StashKind::Text(t) = &self.kind else { return None };
        let t = t.trim();
        ((t.starts_with("https://") || t.starts_with("http://")) && t.len() > 10 && !t.contains(char::is_whitespace)).then_some(t)
    }
    /// The colour, when the text is `#rrggbb` and nothing else.
    pub fn color(&self) -> Option<Color> {
        let StashKind::Text(t) = &self.kind else { return None };
        let t = t.trim();
        (t.len() == 7 && t.starts_with('#')).then(|| Color::parse(t)).flatten()
    }
    /// The beginning of a text in one line.
    pub fn line(&self) -> String {
        let t = match &self.kind {
            StashKind::Text(t) => t,
            StashKind::Code { code, .. } => code,
            _ => return String::new(),
        };
        // Someone may have copied a book.
        let mut out = String::with_capacity(t.len().min(400));
        let mut space = false;
        for c in t.trim_start().chars().take(400) {
            if c.is_whitespace() {
                space = !out.is_empty();
            } else {
                if space {
                    out.push(' ');
                    space = false;
                }
                out.push(c);
            }
        }
        out
    }
    pub fn is(&self, s: Sort) -> bool {
        match s {
            Sort::All => true,
            Sort::Shots => self.shot(),
            Sort::Pictures => self.face().is_some(),
            Sort::Texts => matches!(self.kind, StashKind::Text(_) | StashKind::Code { .. }),
            Sort::Files => matches!(self.kind, StashKind::Files(_)),
        }
    }
    /// First single-line excerpt of recognized OCR text for list/card preview.
    pub fn ocr_line(&self) -> String {
        let Some(t) = self.ocr.as_deref() else { return String::new() };
        let mut out = String::with_capacity(t.len().min(160));
        let mut space = false;
        for c in t.trim_start().chars().take(160) {
            if c.is_whitespace() {
                space = !out.is_empty();
            } else {
                if space {
                    out.push(' ');
                    space = false;
                }
                out.push(c);
            }
        }
        out
    }
    /// What a search looks through.
    fn words(&self) -> String {
        const FAR: usize = 20_000;
        let mut t = match &self.kind {
            StashKind::Text(t) => t.chars().take(FAR).collect(),
            StashKind::Files(f) => f.iter().flat_map(|f| [f.as_str(), "\n"]).collect(),
            StashKind::Code { code, from } => format!("{code}\n{from}\ncode\n{}", tr("Code")),
            StashKind::Image(p) => p.rsplit(['\\', '/']).next().unwrap_or(p).to_string(),
        };
        if let Some(ocr) = &self.ocr {
            t.push('\n');
            t.extend(ocr.chars().take(FAR));
        }
        if let Some(src) = &self.source {
            t.push('\n');
            t.push_str(src);
        }
        if let Some(pic) = self.picture {
            t += &format!("\n{}x{} {}×{}", pic.w, pic.h, pic.w, pic.h);
        }
        if self.face().is_some() {
            t += &format!("\npicture\n{}", tr("Picture"));
        }
        if self.shot() {
            t += &format!("\nscreenshot\nshot\n{}", tr("Screenshot"));
        }
        if self.link().is_some() {
            t += "\nlink";
        }
        t.chars().map(fold).collect()
    }
    fn weight(&self) -> u64 {
        match &self.kind {
            StashKind::Image(_) => self.picture.map_or(0, |p| p.bytes),
            StashKind::Text(t) => t.len() as u64,
            _ => 0,
        }
    }
    fn is_image(&self) -> bool {
        matches!(self.kind, StashKind::Image(_))
    }
}

/// Is this file a picture, by its name?
pub fn is_picture(path: &str) -> bool {
    let end = path.rsplit(['\\', '/']).next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    matches!(end.as_deref(), Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "avif" | "ico"))
}

/// Did a picture on the clipboard come from a program that takes screenshots? Windows does some of it
/// through helpers; for those `keys` counts, the seconds since the keys for a screenshot were pressed.
pub fn is_shot(program: &str, keys: Option<u64>) -> bool {
    let p = program.rsplit(['\\', '/']).next().unwrap_or("").to_ascii_lowercase();
    let p = p.strip_suffix(".exe").unwrap_or(&p);
    const TAKERS: [&str; 16] = [
        "snippingtool",
        "screenclippinghost",
        "screensketch",
        "sharex",
        "greenshot",
        "lightshot",
        "flameshot",
        "picpick",
        "snagit",
        "snipaste",
        "pixpin",
        "ksnip",
        "gyazo",
        "monosnap",
        "fscapture",
        "winsnap",
    ];
    const HELPERS: [&str; 7] = ["", "explorer", "csrss", "svchost", "dllhost", "shellexperiencehost", "applicationframehost"];
    TAKERS.iter().any(|t| p.starts_with(t)) || HELPERS.contains(&p) && keys.is_some_and(|s| s <= 60)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stash {
    pub items: Vec<StashItem>,
    next: u64,
}

pub const OCR_LIMIT: usize = 12_000;

impl Stash {
    /// How many are kept, not counting pinned ones: pictures, and everything else.
    pub const PICTURES: usize = 60;
    pub const OTHERS: usize = 150;
    /// How much all of them may take.
    const PICTURE_BYTES: u64 = 400_000_000;
    const TEXT_BYTES: u64 = 1_500_000;

    /// Ensure every item has a unique non-zero ID and `next` sits strictly above all existing IDs.
    pub fn repair(&mut self) {
        let mut max_id = self.next;
        for item in &self.items {
            max_id = max_id.max(item.id);
        }
        let mut seen = std::collections::HashSet::with_capacity(self.items.len());
        for item in &mut self.items {
            if item.id == 0 || !seen.insert(item.id) {
                max_id = max_id.saturating_add(1).max(1);
                item.id = max_id;
                seen.insert(item.id);
            }
        }
        self.next = max_id;
    }

    /// The same thing copied again moves up. Returns image files that fell out.
    pub fn push(&mut self, kind: StashKind, at: i64, picture: Option<Picture>) -> Vec<String> {
        let mut new = match self.items.iter().position(|x| x.kind == kind) {
            Some(i) => self.items.remove(i),
            None => {
                self.next = self.next.saturating_add(1).max(1);
                StashItem { id: self.next, at, pinned: false, kind, picture: None, ocr: None, source: None }
            }
        };
        new.at = at;
        if let Some(p) = picture {
            new.picture = Some(Picture { shot: p.shot || new.shot(), ..p });
        }
        let image = new.is_image();
        self.items.insert(0, new);
        self.trim(image)
    }
    /// Let go of the oldest ones of a kind while there are too many. The newest always stays.
    fn trim(&mut self, image: bool) -> Vec<String> {
        let (most, bytes) = if image { (Self::PICTURES, Self::PICTURE_BYTES) } else { (Self::OTHERS, Self::TEXT_BYTES) };
        let mut gone = vec![];
        loop {
            let of: Vec<usize> = (0..self.items.len()).filter(|&i| !self.items[i].pinned && self.items[i].is_image() == image).collect();
            let sum: u64 = of.iter().fold(0u64, |acc, &i| acc.saturating_add(self.items[i].weight()));
            match of.last() {
                Some(&last) if of.len() > 1 && (of.len() > most || sum > bytes) => gone.push(self.items.remove(last)),
                _ => return images(&gone),
            }
        }
    }
    pub fn get(&self, id: u64) -> Option<&StashItem> {
        self.items.iter().find(|i| i.id == id)
    }
    pub fn set_ocr(&mut self, path: &str, text: String) -> bool {
        fn parent_key(p: &str) -> Option<&str> {
            let dir = std::path::Path::new(p).parent()?.file_name()?.to_str()?;
            (dir.len() == 16 && dir.bytes().all(|b| b.is_ascii_hexdigit())).then_some(dir)
        }
        let clean = text.trim();
        let next = (!clean.is_empty()).then(|| clean.chars().take(OCR_LIMIT).collect::<String>());
        let key = parent_key(path);
        let idx = self.items.iter().position(|i| i.face() == Some(path)).or_else(|| {
            let k = key?;
            self.items.iter().position(|i| matches!(&i.kind, StashKind::Image(p) if parent_key(p) == Some(k)))
        });
        let Some(idx) = idx else {
            return false;
        };
        let item = &mut self.items[idx];
        if item.ocr == next {
            return false;
        }
        item.ocr = next;
        true
    }
    pub fn set_source(&mut self, id: u64, source: String) -> bool {
        let Some(item) = self.items.iter_mut().find(|i| i.id == id) else { return false };
        let clean = source.trim();
        if clean.is_empty() {
            return false;
        }
        let next = Some(clean.chars().take(160).collect());
        if item.source == next {
            return false;
        }
        item.source = next;
        true
    }
    pub fn remove(&mut self, id: u64) -> Vec<String> {
        let (gone, keep) = std::mem::take(&mut self.items).into_iter().partition(|i| i.id == id);
        self.items = keep;
        images(&gone)
    }
    /// Pinned things survive.
    pub fn clear(&mut self) -> Vec<String> {
        let (keep, gone) = std::mem::take(&mut self.items).into_iter().partition(|i| i.pinned);
        self.items = keep;
        images(&gone)
    }
    /// What fits a query, pinned ones first, then the newest. Every word has to be in there somewhere.
    pub fn find(&self, query: &str, sort: Sort) -> Vec<u64> {
        let words: Vec<String> = query.split_whitespace().map(|w| w.chars().map(fold).collect()).collect();
        let mut v: Vec<&StashItem> = self.items.iter().filter(|i| i.is(sort)).collect();
        if !words.is_empty() {
            v.retain(|i| {
                let t = i.words();
                words.iter().all(|w| t.contains(w.as_str()))
            });
        }
        v.sort_by_key(|i| !i.pinned);
        v.iter().map(|i| i.id).collect()
    }
}

fn images(v: &[StashItem]) -> Vec<String> {
    v.iter()
        .filter_map(|i| match &i.kind {
            StashKind::Image(f) => Some(f.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_flight_per_capture_not_one_per_clipboard_message() {
        let mut offers = ShotOffers::default();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        assert!(!offers.recent(now));
        assert!(offers.accept(1, now));
        assert!(!offers.accept(1, at(140)));
        assert!(!offers.accept(1, at(600)));
        assert!(offers.accept(2, at(610)));
        assert!(!offers.accept(2, at(700)));
        assert!(offers.accept(2, at(1910)));
        assert!(offers.recent(at(1920)));
        assert!(!offers.recent(at(6910)));
    }

    fn text(t: &str) -> StashKind {
        StashKind::Text(t.into())
    }
    fn image(n: impl std::fmt::Display) -> StashKind {
        StashKind::Image(format!("{n}.png"))
    }
    const SHOT: Picture = Picture { w: 8, h: 6, bytes: 900, shot: true };

    #[test]
    fn moves_up_and_forgets() {
        let mut s = Stash::default();
        for i in 0..Stash::OTHERS {
            assert!(s.push(text(&format!("{i}")), 2, None).is_empty());
        }
        let id = s.items[5].id;
        let again = s.items[5].kind.clone();
        s.push(again, 3, None);
        assert_eq!((s.items.len(), s.items[0].id, s.items[0].at), (Stash::OTHERS, id, 3), "the same thing, higher up");
        s.push(text("one more"), 4, None);
        assert_eq!((s.items.len(), s.items.iter().any(|i| i.kind == text("0"))), (Stash::OTHERS, false));
        s.items[0].pinned = true;
        s.clear();
        assert_eq!(s.items.len(), 1);
    }
    #[test]
    fn texts_do_not_push_pictures_out() {
        let mut s = Stash::default();
        s.push(image("a"), 1, Some(SHOT));
        for i in 0..Stash::OTHERS + 5 {
            assert!(s.push(text(&format!("{i}")), 2, None).is_empty());
        }
        let gone: Vec<_> = (0..Stash::PICTURES).flat_map(|i| s.push(image(i), 3, Some(SHOT))).collect();
        assert_eq!(gone, ["a.png"]);
    }
    #[test]
    fn big_pictures_make_room() {
        let big = Some(Picture { bytes: Stash::PICTURE_BYTES / 2, ..SHOT });
        let mut s = Stash::default();
        assert!(s.push(image(1), 1, big).is_empty() && s.push(image(2), 2, big).is_empty());
        s.items[1].pinned = true;
        assert!(s.push(image(3), 3, big).is_empty(), "what is pinned does not count");
        assert_eq!(s.push(image(4), 4, big), ["2.png"]);
        assert_eq!(s.push(image(5), 5, Some(Picture { bytes: Stash::PICTURE_BYTES * 2, ..SHOT })), ["3.png", "4.png"], "the newest stays, whatever it weighs");
    }
    #[test]
    fn a_picture_stays_a_screenshot() {
        let mut s = Stash::default();
        s.push(image(1), 1, Some(SHOT));
        s.push(image(1), 2, Some(Picture { shot: false, ..SHOT }));
        s.push(image(1), 3, None);
        assert_eq!((s.items.len(), s.items[0].picture), (1, Some(SHOT)));
    }
    #[test]
    fn finds() {
        let mut s = Stash::default();
        s.push(text("Zażółć gęślą jaźń"), 1, None);
        s.push(image(1), 2, Some(SHOT));
        s.push(image(2), 3, Some(Picture { shot: false, ..SHOT }));
        s.push(StashKind::Files(vec![r"C:\Trip\Beach.JPG".into(), r"C:\Trip\plan.pdf".into()]), 4, None);
        s.push(text("https://example.com/plan"), 5, None);
        s.items[4].pinned = true;
        let all: Vec<u64> = s.find("", Sort::All);
        assert_eq!(all, [1, 5, 4, 3, 2], "pinned first, then the newest");
        assert_eq!(s.find("gesla ZAZ", Sort::All), [1]);
        assert_eq!(s.find("screenshot", Sort::All), [2]);
        assert_eq!(s.find("picture", Sort::All), [4, 3, 2]);
        assert_eq!(s.find("plan", Sort::All), [5, 4]);
        assert_eq!(s.find("plan", Sort::Files), [4]);
        assert_eq!(s.find("", Sort::Pictures), [4, 3, 2]);
        assert_eq!(s.find("", Sort::Texts), [1, 5]);
        assert!(s.find("plan nothing", Sort::All).is_empty());
    }
    #[test]
    fn knows_what_it_is() {
        let of = |k| StashItem { id: 1, at: 0, pinned: false, kind: k, picture: None, ocr: None, source: None };
        assert_eq!(of(text(" https://a.example/x \n")).link(), Some("https://a.example/x"));
        assert_eq!(of(text("see https://a.example/x")).link(), None);
        assert!(of(text("#7aa2f7")).color().is_some() && of(text("#7aa2f")).color().is_none() && of(text("#general")).color().is_none());
        assert_eq!(of(text("  one\r\n\ttwo  ")).line(), "one two");
        assert_eq!(of(StashKind::Files(vec!["a.txt".into(), "b.png".into()])).face(), Some("b.png"));
        assert!(is_picture(r"C:\a.b\c.PnG") && !is_picture(r"C:\a.png\c") && !is_picture("png"));
    }
    #[test]
    fn screenshots() {
        for (program, keys, is) in [
            (r"C:\Program Files\WindowsApps\Microsoft.ScreenSketch\SnippingTool\SnippingTool.exe", None, true),
            ("ShareX.exe", None, true),
            (r"C:\Windows\explorer.exe", Some(3), true),
            ("", Some(60), true),
            ("", Some(61), false),
            ("", None, false),
            // Someone pressed the keys, gave up, and copied a picture from a page.
            ("msedge.exe", Some(5), false),
        ] {
            assert_eq!(is_shot(program, keys), is, "{program}");
        }
    }
    #[test]
    fn reads_what_older_versions_wrote() {
        let s: Stash = serde_json::from_str(r#"{"items":[{"id":7,"at":5,"pinned":true,"kind":{"Image":"x.png"}}],"next":7}"#).unwrap();
        assert_eq!((s.items[0].picture, s.items[0].pinned), (None, true));
        assert!(!serde_json::to_string(&s).unwrap().contains("picture"));
    }

    fn line_item(kind: StashKind) -> StashItem {
        StashItem { id: 1, at: 0, pinned: false, kind, picture: None, ocr: None, source: None }
    }

    fn legacy_line(t: &str) -> String {
        let head: String = t.trim_start().chars().take(400).collect();
        head.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn line_collapses_whitespace_like_the_legacy_expression() {
        let cases = [
            String::new(),
            " \t\r\n\u{3000}".to_owned(),
            "  Hello\t世界 😀\r\n next  ".to_owned(),
            "a\r\nb\t\tc".to_owned(),
            "\u{3000}甲\u{00a0}\u{00a0}乙\u{2003}".to_owned(),
            "  only one line  ".to_owned(),
        ];
        for raw in cases {
            let expected = legacy_line(&raw);
            assert_eq!(line_item(StashKind::Text(raw.clone())).line(), expected, "{raw:?}");
        }
        assert_eq!(line_item(StashKind::Text("  Hello\t世界 😀\r\n next  ".into())).line(), "Hello 世界 😀 next");
        assert_eq!(line_item(StashKind::Text("a\r\nb\t\tc".into())).line(), "a b c");
        assert_eq!(line_item(StashKind::Text(" \t\r\n\u{3000}".into())).line(), "");
    }

    #[test]
    fn line_takes_400_scalars_before_collapsing_whitespace() {
        let exactly = "a".repeat(400);
        assert_eq!(line_item(StashKind::Text(exactly.clone())).line(), legacy_line(&exactly));
        assert_eq!(line_item(StashKind::Text(exactly.clone())).line().chars().count(), 400);

        let over = format!("{}b", "a".repeat(400));
        assert_eq!(line_item(StashKind::Text(over.clone())).line(), legacy_line(&over));
        assert_eq!(line_item(StashKind::Text(over)).line(), exactly);

        let emoji = "😀".repeat(401);
        assert_eq!(line_item(StashKind::Text(emoji.clone())).line(), legacy_line(&emoji));
        assert_eq!(line_item(StashKind::Text(emoji)).line().chars().count(), 400);

        let boundary = format!("{} b", "a".repeat(399));
        assert_eq!(line_item(StashKind::Text(boundary.clone())).line(), legacy_line(&boundary));
        assert_eq!(line_item(StashKind::Text(boundary)).line(), "a".repeat(399));

        let leading = format!("{}trimmed \t text  ", " \t\r\n".repeat(200));
        assert_eq!(line_item(StashKind::Text(leading.clone())).line(), legacy_line(&leading));
        assert_eq!(line_item(StashKind::Text(leading)).line(), "trimmed text");
    }

    #[test]
    fn line_uses_code_and_ignores_non_text_stashes() {
        let code = " 123\t456\r\n789 ";
        let item = line_item(StashKind::Code { code: code.into(), from: "tests".into() });
        assert_eq!(item.line(), legacy_line(code));
        assert_eq!(item.line(), "123 456 789");

        for kind in [StashKind::Files(vec!["fake.txt".into()]), StashKind::Image("fake.png".into())] {
            assert_eq!(line_item(kind).line(), "");
        }
    }

    #[test]
    fn finds_screenshots_by_ocr_text_source_window_and_shots_filter() {
        let mut s = Stash::default();
        s.push(image("shot-1"), 10, Some(SHOT));
        let id1 = s.items[0].id;
        assert!(s.set_ocr("shot-1.png", "Error 502 Bad Gateway\n订单确认".into()));
        assert!(s.set_source(id1, "Chrome · Dashboard".into()));
        s.push(image("pic-2"), 20, Some(Picture { shot: false, ..SHOT }));
        s.push(text("plain note"), 30, None);

        assert_eq!(s.find("", Sort::Shots), vec![id1]);
        assert_eq!(s.find("502 gateway", Sort::Shots), vec![id1]);
        assert_eq!(s.find("订单", Sort::All), vec![id1]);
        assert_eq!(s.find("dashboard", Sort::Shots), vec![id1]);
        assert_eq!(s.get(id1).unwrap().ocr_line(), "Error 502 Bad Gateway 订单确认");
    }

    #[test]
    fn repair_fixes_zero_and_duplicate_ids_and_ocr_matches_same_content_folder() {
        let mut s: Stash = serde_json::from_str(
            r#"{"items":[
                {"id":0,"at":1,"pinned":false,"kind":{"Image":"C:\\clips\\0123456789abcdef\\original.png"}},
                {"id":5,"at":2,"pinned":false,"kind":{"Text":"a"}},
                {"id":5,"at":3,"pinned":false,"kind":{"Text":"b"}}
            ],"next":2}"#,
        )
        .unwrap();
        s.repair();
        let ids: Vec<u64> = s.items.iter().map(|i| i.id).collect();
        assert!(ids.iter().all(|&id| id > 0));
        let unique: std::collections::HashSet<u64> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len());
        s.push(text("c"), 4, None);
        assert!(s.items[0].id > *ids.iter().max().unwrap());

        assert!(s.set_ocr(r"C:\clips\0123456789abcdef\alias.png", "matched by folder".into()));
        let img = s.items.iter().find(|i| matches!(&i.kind, StashKind::Image(_))).unwrap();
        assert_eq!(img.ocr.as_deref(), Some("matched by folder"));
    }
}
