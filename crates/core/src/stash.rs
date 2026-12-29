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

/// Parsed clipboard and screenshot history query supporting `@source` filters
/// (including quoted names with spaces like `@"Visual Studio Code"`) and text/OCR keywords.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    pub sources: Vec<String>,
    pub terms: Vec<String>,
    /// True when the query contains a bare `@` (or empty `@""`) awaiting a source name.
    pub pending_source: bool,
}

impl Query {
    pub fn parse(input: &str) -> Self {
        let chars: Vec<char> = input.chars().collect();
        let mut out = Self::default();
        let mut i = 0;
        while i < chars.len() {
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i >= chars.len() {
                break;
            }
            if is_at(chars[i]) {
                i += 1;
                if i >= chars.len() || chars[i].is_whitespace() {
                    out.pending_source = true;
                    continue;
                }
                if let Some(close) = closing_quote(chars[i]) {
                    let open = chars[i];
                    i += 1;
                    let start = i;
                    while i < chars.len() && !is_closing_quote(open, close, chars[i]) {
                        i += 1;
                    }
                    let raw: String = chars[start..i].iter().collect();
                    if i < chars.len() {
                        i += 1;
                    }
                    let clean = collapse_spaces(&raw);
                    if clean.is_empty() {
                        out.pending_source = true;
                    } else {
                        out.sources.push(clean);
                    }
                } else {
                    let start = i;
                    while i < chars.len() && !chars[i].is_whitespace() {
                        i += 1;
                    }
                    let raw: String = chars[start..i].iter().collect();
                    let clean = collapse_spaces(&raw);
                    if clean.is_empty() {
                        out.pending_source = true;
                    } else {
                        out.sources.push(clean);
                    }
                }
                continue;
            }
            if let Some(close) = closing_quote(chars[i]) {
                let open = chars[i];
                if let Some(rel_end) = chars[i + 1..].iter().position(|&c| is_closing_quote(open, close, c)) {
                    let end = i + 1 + rel_end;
                    if end + 1 == chars.len() || chars[end + 1].is_whitespace() {
                        let raw: String = chars[i + 1..end].iter().collect();
                        let clean = collapse_spaces(&raw);
                        if !clean.is_empty() {
                            out.terms.push(clean);
                            i = end + 1;
                            continue;
                        }
                    }
                }
            }
            let start = i;
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            if !raw.is_empty() {
                out.terms.push(raw);
            }
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.terms.is_empty()
    }

    pub fn has_source(&self) -> bool {
        !self.sources.is_empty()
    }

    /// Clicking an application toggles just that filter. Retain quoted phrases
    /// and literal mentions so a keyword never turns into a second source.
    pub fn toggle_source(&self, token: &str) -> String {
        let mut parts: Vec<_> = self.sources.iter().map(|s| Self::format_source(s)).collect();
        if parts.iter().any(|p| p == token) {
            parts.retain(|p| p != token);
        } else {
            parts.push(token.to_owned());
        }
        for term in &self.terms {
            parts.push(if term.contains(char::is_whitespace) || term.starts_with(is_at) {
                if term.contains('"') {
                    format!("'{term}'")
                } else {
                    format!("\"{term}\"")
                }
            } else {
                term.clone()
            });
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("{} ", parts.join(" "))
        }
    }

    /// Formats a source app name as a search token (`@Chrome` or `@"Visual Studio Code"`).
    pub fn format_source(source: &str) -> String {
        let clean = collapse_spaces(source);
        if clean.is_empty() {
            return String::new();
        }
        if clean.contains(char::is_whitespace) || clean.contains(['"', '\'', '“', '”', '‘', '’']) {
            if !clean.contains('"') {
                format!("@\"{clean}\"")
            } else if !clean.contains('\'') {
                format!("@'{clean}'")
            } else {
                let safe = clean.replace('"', "");
                format!("@\"{safe}\"")
            }
        } else {
            format!("@{clean}")
        }
    }
}

#[test]
fn clicking_a_source_preserves_ocr_phrases_and_mentions() {
    let q = Query::parse("＠ \"foo bar\" \"@alice\" user@example.com");
    let token = Query::format_source("Visual Studio Code");
    let with = Query::parse(&q.toggle_source(&token));
    assert_eq!(with.sources, ["Visual Studio Code"]);
    assert!(!with.pending_source);
    assert_eq!(with.terms, q.terms);
    let without = Query::parse(&with.toggle_source(&token));
    assert!(without.sources.is_empty());
    assert_eq!(without.terms, q.terms);
}

fn is_at(c: char) -> bool {
    matches!(c, '@' | '＠')
}

fn closing_quote(open: char) -> Option<char> {
    match open {
        '"' => Some('"'),
        '\'' => Some('\''),
        '“' => Some('”'),
        '‘' => Some('’'),
        _ => None,
    }
}

fn is_closing_quote(open: char, close: char, c: char) -> bool {
    c == close || (open == '“' && c == '"') || (open == '‘' && c == '\'')
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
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

fn fold_clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            space = !out.is_empty();
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(fold(c));
        }
    }
    out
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
    /// Single-line OCR excerpt focused around the earliest matching query term when present.
    pub fn ocr_excerpt(&self, terms: &[String]) -> String {
        const MAX: usize = 160;
        let Some(raw) = self.ocr.as_deref() else { return String::new() };
        if terms.is_empty() {
            return self.ocr_line();
        }
        let mut clean: Vec<char> = Vec::with_capacity(raw.len().min(OCR_LIMIT));
        let mut space = false;
        for c in raw.trim_start().chars().take(OCR_LIMIT) {
            if c.is_whitespace() {
                space = !clean.is_empty();
            } else {
                if space {
                    clean.push(' ');
                    space = false;
                }
                clean.push(c);
            }
        }
        if clean.is_empty() {
            return String::new();
        }
        let folded: Vec<char> = clean.iter().map(|&c| fold(c)).collect();
        let hit = terms
            .iter()
            .filter_map(|t| {
                let needle: Vec<char> = fold_clean(t).chars().collect();
                if needle.is_empty() || needle.len() > folded.len() {
                    return None;
                }
                folded.windows(needle.len()).position(|w| w == needle.as_slice())
            })
            .min();
        let Some(pos) = hit else {
            return clean.into_iter().take(MAX).collect();
        };
        if pos < MAX / 2 || clean.len() <= MAX {
            return clean.into_iter().take(MAX).collect();
        }
        let mut start = pos.saturating_sub(32);
        if start > 0 && clean[start - 1] != ' ' {
            if let Some(off) = clean[start..pos].iter().position(|&c| c == ' ') {
                if off <= 16 {
                    start += off + 1;
                }
            }
        }
        let end = (start + MAX - 1).min(clean.len());
        let mut out = String::with_capacity(MAX + 4);
        out.push('…');
        out.extend(clean[start..end].iter());
        out
    }
    /// Concise source application name extracted from `source` (e.g. `"Chrome"` from
    /// `"Chrome · Dashboard"` or `"PR #42 - Chrome"`).
    pub fn source_app(&self) -> Option<&str> {
        let src = self.source.as_deref()?.trim();
        if src.is_empty() {
            return None;
        }
        if let Some((app, _)) = src.split_once(" · ") {
            let app = app.trim();
            if !app.is_empty() {
                return Some(app);
            }
        }
        for sep in [" - ", " — ", " – "] {
            if let Some((_, tail)) = src.rsplit_once(sep) {
                let tail = tail.trim();
                if !tail.is_empty() {
                    return Some(tail);
                }
            }
        }
        Some(src)
    }
    /// Whether this item's recorded source app/window matches `filter`.
    pub fn matches_source(&self, filter: &str) -> bool {
        let want = fold_clean(filter);
        if want.is_empty() {
            return false;
        }
        self.source.as_deref().is_some_and(|s| fold_clean(s).contains(want.as_str()))
    }
    /// What a search looks through.
    fn words(&self) -> String {
        const FAR: usize = 20_000;
        let mut out = String::new();
        let mut push = |s: &str| {
            let clean = fold_clean(s);
            if !clean.is_empty() {
                if !out.is_empty() {
                    out.push('\0');
                }
                out.push_str(&clean);
            }
        };
        match &self.kind {
            StashKind::Text(t) => {
                let head: String = t.chars().take(FAR).collect();
                push(&head);
            }
            StashKind::Files(f) => {
                for file in f {
                    push(file);
                }
            }
            StashKind::Code { code, from } => {
                push(code);
                push(from);
                push("code");
                push(tr("Code"));
            }
            StashKind::Image(p) => {
                push(p.rsplit(['\\', '/']).next().unwrap_or(p));
            }
        }
        if let Some(ocr) = &self.ocr {
            let head: String = ocr.chars().take(FAR).collect();
            push(&head);
        }
        if let Some(src) = &self.source {
            push(src);
        }
        if let Some(pic) = self.picture {
            push(&format!("{}x{} {}×{}", pic.w, pic.h, pic.w, pic.h));
        }
        if self.face().is_some() {
            push("picture");
            push(tr("Picture"));
        }
        if self.shot() {
            push("screenshot");
            push("shot");
            push(tr("Screenshot"));
        }
        if self.link().is_some() {
            push("link");
        }
        out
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
    /// Distinct source app names present in `sort`, newest first (case/diacritic deduplicated).
    pub fn sources(&self, sort: Sort) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in &self.items {
            if !item.is(sort) {
                continue;
            }
            let Some(app) = item.source_app() else { continue };
            let key = fold_clean(app);
            if !key.is_empty() && seen.insert(key) {
                out.push(app.to_string());
            }
        }
        out
    }
    /// What fits a query, pinned ones first, then the newest. Supports `@source` filters
    /// (including `@"App Name"` with spaces) combined with OCR/text keywords.
    pub fn find(&self, query: &str, sort: Sort) -> Vec<u64> {
        let parsed = Query::parse(query);
        let sources: Vec<String> = parsed.sources.iter().map(|s| fold_clean(s)).filter(|s| !s.is_empty()).collect();
        let terms: Vec<String> = parsed.terms.iter().map(|w| fold_clean(w)).filter(|w| !w.is_empty()).collect();
        let mut v: Vec<&StashItem> = self.items.iter().filter(|i| i.is(sort)).collect();
        if !sources.is_empty() || !terms.is_empty() {
            v.retain(|i| {
                if !sources.is_empty() {
                    let Some(src) = i.source.as_deref().map(fold_clean) else {
                        return false;
                    };
                    if !sources.iter().all(|s| src.contains(s.as_str())) {
                        return false;
                    }
                }
                if !terms.is_empty() {
                    let t = i.words();
                    if !terms.iter().all(|w| t.contains(w.as_str())) {
                        return false;
                    }
                }
                true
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

    #[test]
    fn parses_source_filters_spaced_app_names_and_plain_queries() {
        assert_eq!(Query::parse(""), Query::default());
        assert_eq!(Query::parse("   "), Query::default());

        let single = Query::parse("@Chrome 502 gateway");
        assert_eq!(single.sources, ["Chrome"]);
        assert_eq!(single.terms, ["502", "gateway"]);
        assert!(!single.pending_source);

        let reordered = Query::parse("502 @Chrome");
        assert_eq!(reordered.sources, ["Chrome"]);
        assert_eq!(reordered.terms, ["502"]);

        let spaced = Query::parse("@\"Visual Studio Code\" 502 \"bad gateway\"");
        assert_eq!(spaced.sources, ["Visual Studio Code"]);
        assert_eq!(spaced.terms, ["502", "bad gateway"]);

        let single_quoted = Query::parse("@'Google Chrome' 订单 确认");
        assert_eq!(single_quoted.sources, ["Google Chrome"]);
        assert_eq!(single_quoted.terms, ["订单", "确认"]);

        let cn_quotes = Query::parse("＠“Microsoft Edge” 发票");
        assert_eq!(cn_quotes.sources, ["Microsoft Edge"]);
        assert_eq!(cn_quotes.terms, ["发票"]);

        let unclosed = Query::parse("@\"Visual Studio");
        assert_eq!(unclosed.sources, ["Visual Studio"]);
        assert!(unclosed.terms.is_empty());

        let bare = Query::parse("@ 502");
        assert!(bare.sources.is_empty());
        assert_eq!(bare.terms, ["502"]);
        assert!(bare.pending_source);

        let empty_quotes = Query::parse("@\"\" 502");
        assert!(empty_quotes.sources.is_empty());
        assert_eq!(empty_quotes.terms, ["502"]);
        assert!(empty_quotes.pending_source);

        // Ordinary text with mid-word `@`, escaped `"@..."`, or JSON quotes remains plain search.
        let email = Query::parse("user@example.com 502");
        assert!(email.sources.is_empty());
        assert_eq!(email.terms, ["user@example.com", "502"]);

        let escaped = Query::parse("\"@alice\" hi");
        assert!(escaped.sources.is_empty());
        assert_eq!(escaped.terms, ["@alice", "hi"]);

        let json = Query::parse("\"id\": 5");
        assert!(json.sources.is_empty());
        assert_eq!(json.terms, ["\"id\":", "5"]);

        // Formatting round-trips cleanly.
        assert_eq!(Query::format_source("Chrome"), "@Chrome");
        assert_eq!(Query::format_source("Visual Studio Code"), "@\"Visual Studio Code\"");
        assert_eq!(Query::parse(&Query::format_source("Visual Studio Code")).sources, ["Visual Studio Code"]);
    }

    #[test]
    fn filters_shots_and_pictures_by_source_app_and_full_ocr_without_breaking_order() {
        let mut s = Stash::default();
        s.push(image("chrome-old"), 10, Some(SHOT));
        let id_chrome_old = s.items[0].id;
        assert!(s.set_source(id_chrome_old, "Chrome · Billing".into()));
        let long_ocr = format!("{} Error 502\nBad Gateway 订单确认", "header ".repeat(300));
        assert!(s.set_ocr("chrome-old.png", long_ocr));

        s.push(image("vscode-shot"), 20, Some(SHOT));
        let id_vscode_shot = s.items[0].id;
        assert!(s.set_source(id_vscode_shot, "Visual Studio Code · stash.rs".into()));
        assert!(s.set_ocr("vscode-shot.png", "fn find() Error 502".into()));

        s.push(image("vscode-pic"), 30, Some(Picture { shot: false, ..SHOT }));
        let id_vscode_pic = s.items[0].id;
        assert!(s.set_source(id_vscode_pic, "stash.rs - Visual Studio Code".into()));
        assert!(s.set_ocr("vscode-pic.png", "Error 502 diagram".into()));

        s.push(image("edge-mentions-chrome"), 40, Some(SHOT));
        let id_edge = s.items[0].id;
        assert!(s.set_source(id_edge, "PR #42 - Microsoft Edge".into()));
        assert!(s.set_ocr("edge-mentions-chrome.png", "Chrome Error 502".into()));

        s.push(text("Chrome Error 502 note"), 50, None);
        let id_text = s.items[0].id;

        s.push(image("chrome-new"), 60, Some(SHOT));
        let id_chrome_new = s.items[0].id;
        assert!(s.set_source(id_chrome_new, "chrome · Settings".into()));
        assert!(s.set_ocr("chrome-new.png", "Error 502 retry".into()));

        // Pin the older Chrome shot to verify pinned-first + newest-first ordering survives.
        s.items.iter_mut().find(|i| i.id == id_chrome_old).unwrap().pinned = true;

        // `@source` + full OCR (including text far past 160 chars & across line breaks) excludes
        // plain texts and other apps whose OCR merely mentions "Chrome".
        assert_eq!(s.find("@chrome 502", Sort::All), vec![id_chrome_old, id_chrome_new]);
        assert_eq!(s.find("@chrome \"bad gateway\" 订单确认", Sort::Shots), vec![id_chrome_old]);
        assert_eq!(s.find("502 @chrome", Sort::Pictures), vec![id_chrome_old, id_chrome_new]);

        // App names containing spaces work via quotes across Shots and Pictures.
        assert_eq!(s.find("@\"Visual Studio Code\" 502", Sort::Pictures), vec![id_vscode_pic, id_vscode_shot]);
        assert_eq!(s.find("@\"Visual Studio Code\" 502", Sort::Shots), vec![id_vscode_shot]);
        assert_eq!(s.find("@\"Microsoft Edge\" 502", Sort::Shots), vec![id_edge]);

        // Plain search still finds plain text + OCR + source without regressions.
        assert_eq!(s.find("chrome 502", Sort::All), vec![id_chrome_old, id_chrome_new, id_text, id_edge]);
        assert_eq!(s.find("@", Sort::Shots), vec![id_chrome_old, id_chrome_new, id_edge, id_vscode_shot]);

        // Source app extraction and deduplicated recency list.
        assert_eq!(s.get(id_chrome_old).unwrap().source_app(), Some("Chrome"));
        assert_eq!(s.get(id_vscode_shot).unwrap().source_app(), Some("Visual Studio Code"));
        assert_eq!(s.get(id_vscode_pic).unwrap().source_app(), Some("Visual Studio Code"));
        assert_eq!(s.get(id_edge).unwrap().source_app(), Some("Microsoft Edge"));
        assert_eq!(s.get(id_text).unwrap().source_app(), None);
        assert!(s.get(id_vscode_shot).unwrap().matches_source("visual studio code"));
        assert!(!s.get(id_edge).unwrap().matches_source("chrome"));

        assert_eq!(s.sources(Sort::Shots), vec!["chrome", "Microsoft Edge", "Visual Studio Code"]);
        assert_eq!(s.sources(Sort::Pictures), vec!["chrome", "Microsoft Edge", "Visual Studio Code"]);
        assert!(s.sources(Sort::Texts).is_empty());
    }

    #[test]
    fn ocr_excerpt_focuses_on_matching_term_in_long_text() {
        let mut item = line_item(image("long"));
        item.ocr = Some(format!("{} alpha beta Error 502 Bad Gateway tail", "prefix words ".repeat(25)));
        let plain = item.ocr_excerpt(&[]);
        assert_eq!(plain, item.ocr_line());
        assert!(!plain.contains("502"));

        let focused = item.ocr_excerpt(&["502".into()]);
        assert!(focused.starts_with('…'));
        assert!(focused.contains("Error 502 Bad Gateway"));
        assert!(focused.chars().count() <= 160);

        // Case & diacritic folding works inside ocr_excerpt too.
        item.ocr = Some(format!("{} Zażółć gęślą jaźń", "padding text ".repeat(25)));
        let folded = item.ocr_excerpt(&["GESLA".into()]);
        assert!(folded.starts_with('…'));
        assert!(folded.contains("gęślą"));
    }
}
