//! What was copied: keeping it, choosing from it, putting it where the user was writing, and offering
//! a screenshot in the pill.
use crate::app::{file, App, Tick};
use crate::capture::CommittedImage;
use crate::icons::BIG;
use crate::jobs::Copied;
use crate::overlay::Slot;
use crate::state::*;
use crate::surface::Place;
use crate::take::{self, Load};
use crate::ui::Ui;
use crate::views::{clips, topic};
use crate::win;
use smooth_compose::Bitmap;
use smooth_core::config::Island;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::rect;
use smooth_core::stash::{is_shot, Picture, Sort, StashKind};
use smooth_platform::image::Pixels;
use smooth_platform::{apps, clipboard, keys, util, wins};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// On its way to where the user was writing.
pub struct Pasting {
    what: Option<StashKind>,
    to: isize,
    since: Instant,
    /// Since when that window has the keyboard.
    there: Option<Instant>,
}
/// On the pointer, on its way into another program.
pub struct Taking {
    id: u64,
    /// What hangs on the pointer, and how large.
    look: Rc<Bitmap>,
    pub size: (f32, f32),
    /// The picture itself, if it is one.
    face: Option<Rc<Bitmap>>,
    pub at: (i32, i32),
    when: Instant,
    /// How fast it goes to the right, in pixels a second, and how far it leans for that.
    speed: f32,
    lean: f32,
}
/// A picture that is about to fly into the pill, and from where.
pub struct Flight {
    pub picture: Rc<Bitmap>,
    pub at: (i32, i32),
    pub width: f32,
    /// It has not been seen yet.
    pub fresh: bool,
}
/// How long a screenshot stays after somebody looked at it, and after a drag that came to nothing.
const LINGER: Duration = Duration::from_millis(2500);
const AGAIN: Duration = Duration::from_secs(5);
/// The Snipping Tool tells about its screenshot too.
const SNIPPING: &str = "Microsoft.ScreenSketch_";
/// How many large pictures stay in memory while the list is open.
const LARGE: usize = 12;

/// Additional cards in the current transient preview. Never restore a dismissed
/// image from disk. ID zero is a distinct in-memory capture, not a stash key.
#[derive(Default)]
pub struct Deck {
    cards: std::collections::VecDeque<(u64, Option<NativePreview>)>,
    index: usize,
    wheel: i32,
}
impl Deck {
    pub fn counter(&self) -> Option<String> {
        (!self.cards.is_empty()).then(|| format!("{}/{}", self.index + 1, self.cards.len() + 1))
    }
    fn push(&mut self, id: u64, preview: Option<NativePreview>, new_bytes: usize) {
        self.cards.push_front((id, preview));
        self.cards.rotate_right(self.index);
        self.index = 0;
        self.wheel = 0;
        // One active card and at most four neighbours, subject to the pixel budget.
        self.cards.truncate(4);
        let mut bytes = new_bytes;
        self.cards.retain(|(_, p)| {
            let size = p.as_ref().map_or(0, |(image, b)| image.pixels().bgra.len() + b.bgra.len());
            if bytes + size > 128 * 1024 * 1024 {
                return false;
            }
            bytes += size;
            true
        });
    }
    fn turn(&mut self, delta: i32, id: &mut u64, preview: &mut Option<NativePreview>) -> bool {
        if self.cards.is_empty() {
            return false;
        }
        self.wheel = self.wheel.saturating_add(delta);
        if self.wheel.abs_diff(0) < 120 {
            return false;
        }
        let older = self.wheel < 0;
        self.wheel %= 120;
        let current = (*id, preview.take());
        let len = self.cards.len() + 1;
        if older {
            self.cards.push_back(current);
            (*id, *preview) = self.cards.pop_front().unwrap();
            self.index = (self.index + 1) % len;
        } else {
            self.cards.push_front(current);
            (*id, *preview) = self.cards.pop_back().unwrap();
            self.index = (self.index + len - 1) % len;
        }
        true
    }
    fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        let mut newer = self.cards.len() - self.index;
        let mut i = 0;
        self.cards.retain(|(id, _)| {
            let ok = *id == 0 || keep(*id);
            if !ok && i < newer {
                newer -= 1;
            }
            i += usize::from(ok);
            ok
        });
        self.index = self.cards.len() - newer;
    }
}

impl App {
    fn stack_shot(&mut self, bytes: usize) {
        if let Some(s) = self.st.shot {
            self.st.deck.push(s.id, self.st.native.take(), bytes);
        }
    }
    pub fn turn_shot(&mut self, delta: i32) {
        if self.taking.is_some() || !matches!(self.grab, crate::input::Grab::None) {
            return;
        }
        let st = &mut self.st;
        let Some(shot) = st.shot.as_mut() else { return };
        if st.deck.turn(delta, &mut shot.id, &mut st.native) {
            shot.away = false;
            shot.until = Instant::now() + AGAIN;
            self.stop_flight();
            self.dirty |= topic::PILL | topic::VIEW | topic::LISTS;
        }
    }
    /// Something was copied somewhere.
    pub fn copied(&mut self, c: Copied) {
        // A code that was just offered is already there.
        if let (StashKind::Text(t), Some(code)) = (&c.kind, &self.st.code) {
            if *t == code.digits {
                return;
            }
        }
        if !self.st.cfg.feeds.clipboard {
            return;
        }
        let shot = c.picture.is_some_and(|p| p.shot);
        // Its editor copies after every stroke. Only the last version is worth keeping.
        let front = wins::foreground();
        let editing = shot && self.st.wins.iter().any(|w| w.hwnd == front && is_shot(&w.exe, None));
        if let Some(old) = self.sketch.take().filter(|_| editing) {
            if self.st.stash.items.first().is_some_and(|i| i.id == old && !i.pinned && i.kind != c.kind) {
                let gone = self.st.stash.remove(old);
                self.forget_pictures(gone);
            }
        }
        let source = c.source.clone();
        self.keep_as(c.kind, c.picture);
        let Some(id) = self.st.stash.items.first().map(|i| i.id) else { return };
        if shot {
            self.index_shot(id, source);
        }
        if editing {
            self.sketch = Some(id);
        } else if let Some(p) = c.small.filter(|_| shot) {
            self.offer(id, p);
        }
    }
    pub fn keep(&mut self, k: StashKind) {
        self.keep_as(k, None);
    }
    fn keep_as(&mut self, k: StashKind, p: Option<Picture>) {
        let gone = self.st.stash.push(k, util::now(), p);
        self.forget_pictures(gone);
    }
    /// The list has changed, and these pictures are no longer in it.
    pub fn forget_pictures(&mut self, gone: Vec<String>) {
        let ours = file("stash");
        for p in gone {
            let path = std::path::Path::new(&p);
            if path.starts_with(&ours) {
                let mut icons = self.st.icons.borrow_mut();
                icons.remove(&format!("preview:{p}"));
                icons.remove(&format!("{BIG}{p}"));
                let _ = std::fs::remove_file(path);
                // Its folder goes with it; one that is not empty stays by itself.
                if let Some(dir) = path.parent().filter(|d| *d != ours) {
                    let _ = std::fs::remove_dir(dir);
                }
            }
        }
        let st = &mut self.st;
        st.deck.retain(|id| st.stash.get(id).is_some());
        if self.st.shot.is_some_and(|s| s.id != 0 && self.st.stash.get(s.id).is_none()) {
            self.drop_shot();
        }
        if self.panel() == Some(&What::Clips) {
            self.list_clips();
        }
        self.unsaved.stash = true;
        self.after(Tick::Save, 500);
        self.dirty |= topic::LISTS;
    }
    /// Large pictures come in one by one while somebody goes through the list.
    pub fn thin_out(&mut self) {
        let shot = self.st.shot.and_then(|s| Some(format!("{BIG}{}", self.st.stash.get(s.id)?.face()?)));
        let open = matches!(self.panel(), Some(What::Clips | What::Shot));
        let mut icons = self.st.icons.borrow_mut();
        let n = icons.keys().filter(|k| k.starts_with(BIG)).count();
        if !open && n > 0 || n > LARGE {
            icons.retain(|k, _| !k.starts_with(BIG) || shot.as_ref() == Some(k));
        }
    }

    // The list.

    /// Look up what the list shows, and stay with what was selected.
    pub fn list_clips(&mut self) {
        let st = &mut self.st;
        let on = st.clips.get(st.selected).copied();
        st.clips = st.stash.find(st.draft(Field::Clips), st.sort);
        let at = on.and_then(|o| st.clips.iter().position(|c| *c == o));
        st.selected = at.unwrap_or(st.selected.min(st.clips.len().saturating_sub(1)));
        self.dirty |= topic::LISTS;
    }
    pub fn open_clips(&mut self) {
        self.st.drafts.insert(Field::Clips, TextBox::default());
        self.st.now = util::local_now();
        self.sort_clips(Sort::All);
        self.set_field(Some(Field::Clips));
    }
    pub fn open_shots(&mut self, monitor: isize) {
        self.open(What::Clips, Some(monitor), None);
        self.sort_clips(Sort::Shots);
        self.set_field(Some(Field::Clips));
    }
    fn index_shot(&mut self, id: u64, source: Option<String>) {
        if !self.st.cfg.feeds.screenshot_index || !self.st.cfg.feeds.clipboard {
            return;
        }
        if let Some(src) = source {
            self.st.stash.set_source(id, src);
        }
        // Only decode after publication, using the final filename (including deduplication).
        if let Some(path) = self.st.stash.get(id).filter(|i| i.ocr.is_none()).and_then(|i| i.face()) {
            self.ocr.index(&self.link, id, path.to_owned());
        }
    }
    pub fn ocr_result(&mut self, text: Option<String>) {
        let Some(ticket) = self.ocr.complete(&self.link) else { return };
        if let Some((id, p)) = ticket.file {
            if self.st.stash.get(id).and_then(|i| i.face()) != Some(p.as_str()) {
                return;
            }
            if self.st.cfg.feeds.clipboard && self.st.cfg.feeds.screenshot_index && text.as_ref().is_some_and(|t| self.st.stash.set_ocr(&p, t.clone())) {
                self.unsaved.stash = true;
                self.after(crate::app::Tick::Save, 500);
                if self.panel() == Some(&What::Clips) {
                    self.list_clips();
                } else if self.panel() == Some(&What::Start) {
                    self.refresh_search();
                }
                self.dirty |= topic::LISTS | topic::VIEW;
            }
        }
        let Some(sequence) = ticket.copy else { return };
        if self.run.hands_off || sequence != clipboard::sequence() {
            return;
        }
        match text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            Some(t) => {
                if clipboard::write_if_unchanged(self.link_host(), &clipboard::Clip::Text(t.clone()), Some(sequence)) {
                    if self.st.cfg.feeds.clipboard {
                        self.keep(StashKind::Text(t.clone()));
                    }
                    let line = t.lines().next().unwrap_or(&t).trim();
                    let preview: String = line.chars().take(60).collect();
                    self.say(tr("Text copied"), &preview);
                }
            }
            None => self.say("OCR", tr("No text recognized")),
        }
    }
    pub fn sort_clips(&mut self, s: Sort) {
        self.st.sort = s;
        self.first_clip();
    }
    /// Another list: begin at its top.
    pub fn first_clip(&mut self) {
        self.st.clips.clear();
        self.list_clips();
        self.st.selected = self.st.newest();
        self.reveal = true;
        self.dirty |= topic::VIEW;
    }
    /// The pointer has moved: what it is on is selected.
    pub fn point_clip(&mut self) {
        if self.panel() != Some(&What::Clips) || self.shown.menu.is_some() {
            return;
        }
        let Some((h, slot, Some(place @ Place::Body(_)))) = self.hover else { return };
        let Some(Act::Paste(id)) = self.screens.iter().find(|s| s.input == h).and_then(|s| s.spot(slot, place)).map(|(s, _)| s.act.clone()) else { return };
        if let Some(i) = self.st.clips.iter().position(|c| *c == id).filter(|i| *i != self.st.selected) {
            self.st.selected = i;
            self.dirty |= topic::VIEW;
        }
    }
    /// The keyboard in the list; `false` when the key means nothing there.
    pub fn clips_key(&mut self, k: VIRTUAL_KEY, ctrl: bool) -> bool {
        if self.panel() != Some(&What::Clips) || self.focus.is_some() || self.shown.menu.is_some() {
            return false;
        }
        let (n, at) = (self.st.clips.len(), self.st.selected);
        let grid = matches!(self.st.sort, Sort::Pictures | Sort::Shots);
        let row = if grid { clips::COLS } else { 1 };
        let last = n.saturating_sub(1);
        let on = self.st.clips.get(at).copied();
        let to = match k {
            VK_UP if at >= row => at - row,
            // The last row may be a short one.
            VK_DOWN if at / row < last / row => (at + row).min(last),
            VK_UP | VK_DOWN => at,
            VK_LEFT if grid => at.saturating_sub(1),
            VK_RIGHT if grid => (at + 1).min(last),
            VK_PRIOR => at.saturating_sub(row * clips::PAGE),
            VK_NEXT => (at + row * clips::PAGE).min(last),
            VK_HOME if ctrl => 0,
            VK_END if ctrl => last,
            VK_TAB if ctrl => {
                let i = Sort::ALL.iter().position(|s| *s == self.st.sort).unwrap_or(0);
                self.sort_clips(Sort::ALL[(i + 1) % Sort::ALL.len()]);
                return true;
            }
            _ => {
                let Some(id) = on else { return false };
                let text = self.st.drafts.get(&Field::Clips);
                let act = match k {
                    VK_RETURN if ctrl => Act::StashCopy(id),
                    VK_RETURN => Act::Paste(id),
                    VK_P if ctrl => Act::StashPin(id),
                    // These belong to the text of the search as long as they can do something there.
                    VK_C if ctrl && text.is_none_or(|t| t.selected().is_empty()) => Act::StashCopy(id),
                    VK_DELETE if text.is_none_or(|t| t.selected().is_empty() && t.caret == t.len()) => Act::StashDelete(id),
                    _ => return false,
                };
                self.act(act, self.keyboard());
                return true;
            }
        };
        self.st.selected = to;
        self.reveal = true;
        self.dirty |= topic::VIEW;
        true
    }

    // Using it.

    /// Put it on the clipboard, if it is still there.
    fn put(&mut self, k: &StashKind) -> bool {
        // Automatic checks leave the user's clipboard alone.
        if self.run.hands_off {
            return true;
        }
        let clip = match k {
            StashKind::Text(t) | StashKind::Code { code: t, .. } => Some(clipboard::Clip::Text(t.clone())),
            StashKind::Files(f) => Some(f.iter().filter(|f| std::path::Path::new(f).exists()).cloned().collect::<Vec<_>>()).filter(|f| !f.is_empty()).map(clipboard::Clip::Files),
            StashKind::Image(p) => std::fs::read(p).ok().map(clipboard::Clip::Png),
        };
        match clip {
            Some(c) => clipboard::write(self.link_host(), &c),
            None => {
                self.say(tr("It is no longer there"), tr("The file was moved or deleted"));
                false
            }
        }
    }
    pub fn copy_item(&mut self, id: u64) {
        let Some(k) = self.st.stash.get(id).map(|i| i.kind.clone()) else { return };
        if self.put(&k) {
            self.keep(k);
            self.close(true);
            self.say(tr("Copied"), "");
        }
    }
    /// Copy it, go back to the window the user was in, and press Ctrl+V there.
    pub fn paste(&mut self, id: u64) {
        let Some(k) = self.st.stash.get(id).map(|i| i.kind.clone()) else { return };
        let to = self.before();
        // Windows does not pass keys on to a program that may do more than we may.
        let blocked = to == 0 || !wins::exists(to) || wins::is_shell(wins::pid(util::hwnd(to))) || wins::elevated(wins::pid(util::hwnd(to))) && !wins::elevated(std::process::id());
        if blocked || self.run.hands_off {
            return self.copy_item(id);
        }
        // Moving up is for when nobody is looking any more.
        self.close(false);
        self.keep(k.clone());
        self.pasting = Some(Pasting { what: Some(k), to, since: Instant::now(), there: None });
        self.later(Tick::Paste, 0);
    }
    /// The next step on the way. It waits for the keys that chose it to be released: an Enter that is
    /// still down would repeat in the other window, and in a chat that sends the message.
    pub fn go_on_pasting(&mut self) {
        let Some(mut p) = self.pasting.take() else { return };
        if let Some(k) = p.what.take() {
            if !self.put(&k) {
                return;
            }
            wins::activate(p.to);
        }
        if p.since.elapsed() > Duration::from_secs(3) || !wins::exists(p.to) {
            return self.say(tr("Copied"), tr("Ctrl+V puts it where you want it"));
        }
        if wins::foreground() != p.to {
            p.there = None;
        } else if !keys::busy() {
            // The window needs a moment to give the keyboard to the field that had it.
            if p.there.get_or_insert_with(Instant::now).elapsed() >= Duration::from_millis(30) {
                return keys::paste();
            }
        }
        self.pasting = Some(p);
        self.after(Tick::Paste, 12);
    }

    // A screenshot on offer.

    pub fn native_shot(&mut self, image: Arc<CommittedImage>, source: Option<String>) {
        if self.st.cfg.feeds.clipboard {
            let tx = self.to.clips.get_or_insert_with(|| crate::jobs::clips(&self.link));
            if !tx.archive(&image, source) {
                self.say("截图已复制", "历史队列繁忙，此次未保存");
            }
        }
        if !self.st.cfg.alerts.shots || self.game || !self.visible {
            return;
        }
        let p = image.pixels();
        let k = (crate::jobs::BIG as f32 / p.w.max(p.h) as f32).min(1.);
        let p = p.shrink((p.w as f32 * k) as u32, (p.h as f32 * k) as u32);
        let b = Bitmap::new(p.w, p.h, p.bgra);
        self.stack_shot(image.pixels().bgra.len() + b.bgra.len());
        self.st.native = Some((image, b.clone()));
        self.show_shot(0, b, Instant::now());
    }
    pub fn archived(&mut self, image: std::sync::Weak<CommittedImage>, c: Copied) {
        if !self.st.cfg.feeds.clipboard {
            return;
        }
        let source = c.source.clone();
        self.keep_as(c.kind, c.picture);
        if let Some(id) = self.st.stash.items.first().map(|i| i.id) {
            self.index_shot(id, source);
        }
        if let Some(item) = self.st.stash.items.first() {
            for (id, card) in &mut self.st.deck.cards {
                if *id == 0 && card.as_ref().is_some_and(|(img, _)| image.ptr_eq(&Arc::downgrade(img))) {
                    *id = item.id;
                    return;
                }
            }
        }
        let Some((current, b)) = &self.st.native else { return };
        if !image.ptr_eq(&Arc::downgrade(current)) {
            return;
        }
        let Some(item) = self.st.stash.items.first() else { return };
        let Some(path) = item.face() else { return };
        if let Some(s) = self.st.shot.as_mut().filter(|s| s.id == 0) {
            self.st.icons.borrow_mut().insert(format!("{BIG}{path}"), Some(b.clone()));
            s.id = item.id;
            if let Some(t) = self.taking.as_mut().filter(|t| t.id == 0 && t.face.as_ref().is_some_and(|p| Rc::ptr_eq(p, b))) {
                t.id = item.id;
            }
            self.dirty |= topic::PILL | topic::LISTS;
        }
    }
    fn offer(&mut self, id: u64, p: Pixels) {
        if !self.st.cfg.alerts.shots || self.game || !self.visible {
            return;
        }
        let Some(path) = self.st.stash.get(id).and_then(|i| i.face()).map(str::to_string) else { return };
        let now = Instant::now();
        if !self.shots.accept(id, now) {
            return;
        }
        self.stack_shot(0);
        self.st.native = None;
        let b = Bitmap::new(p.w, p.h, p.bgra);
        self.st.icons.borrow_mut().insert(format!("{BIG}{path}"), Some(b.clone()));
        self.show_shot(id, b, now);
    }
    fn show_shot(&mut self, id: u64, b: Rc<Bitmap>, now: Instant) {
        self.stop_flight();
        if self.st.toast.as_ref().is_some_and(|t| t.note.aumid.starts_with(SNIPPING)) {
            self.st.toast = None;
        }
        // The old one makes room.
        if self.panel() == Some(&What::Shot) {
            self.close(false);
        }
        let away = !self.motion.flight().is_zero();
        let until = now + Duration::from_secs(self.st.cfg.alerts.seconds as u64) + self.motion.flight();
        self.st.shot = Some(Shot { id, until, away });
        self.flight = away.then(|| Flight { picture: b, at: self.pointer(), width: 230.0, fresh: true });
        self.dirty |= topic::PILL | topic::NOTES;
    }
    /// The pill knows where the picture goes, so off it flies.
    pub fn take_off(&mut self) {
        let Some(f) = self.flight.take() else { return };
        let m = util::monitor_at(f.at.0, f.at.1);
        let (st, motion) = (&self.st, self.motion);
        let time = self.screens.iter_mut().find(|s| s.m.id == m).and_then(|s| s.fly(st, motion, &f));
        // Switch from the moving picture to the thumbnail in the same compositor update.
        self.at(Tick::Land, Instant::now() + time.unwrap_or_default());
    }
    pub fn land(&mut self) {
        let Some(s) = self.st.shot.as_mut().filter(|s| s.away) else { return };
        s.away = false;
        self.dirty |= topic::PILL;
        for screen in &mut self.screens {
            if screen.end_flight() {
                let target = if screen.island(Island::Shot).is_some() { Island::Shot } else { Island::Pill };
                screen.land(target, self.motion);
            }
        }
    }

    fn stop_flight(&mut self) {
        self.cancel(Tick::Land);
        self.flight = None;
        for screen in &mut self.screens {
            screen.end_flight();
        }
    }

    /// Its time is up, unless somebody is busy with it.
    pub fn shot_expires(&mut self) {
        let now = Instant::now();
        let Some(s) = self.st.shot.filter(|s| s.until <= now) else { return };
        let looking = self.capture.editing() || self.panel() == Some(&What::Shot) || self.taking.is_some() || matches!(self.hover, Some((_, Slot::Bar(Island::Shot | Island::Pill), _)));
        if looking {
            self.st.shot = Some(Shot { until: now + LINGER, ..s });
        } else {
            self.drop_shot();
        }
    }
    pub fn drop_shot(&mut self) {
        self.st.deck = Deck::default();
        self.st.native = None;
        if self.st.shot.take().is_some() {
            self.stop_flight();
            if self.panel() == Some(&What::Shot) {
                self.close(false);
            }
            self.dirty |= topic::PILL | topic::NOTES;
            self.thin_out();
        }
    }
    /// Is this the Snipping Tool telling what the pill already shows?
    pub fn told_by_shot(&self, aumid: &str) -> bool {
        aumid.starts_with(SNIPPING) && self.shots.recent(Instant::now())
    }
    pub fn draw_on(&mut self, path: String) {
        self.expect();
        self.close(false);
        self.drop_shot();
        util::thread("edit", move || {
            apps::draw_on(&path);
        });
    }

    // Dragging it into another program.

    pub fn take_out(&mut self, id: u64, scale: f32) {
        let item = self.st.stash.get(id).cloned();
        let (load, face) = if id == 0 {
            let Some((image, b)) = &self.st.native else {
                win::capture(None);
                return;
            };
            (Load::Image(image.clone()), Some(b.clone()))
        } else {
            let Some(item) = &item else {
                win::capture(None);
                return;
            };
            let load = match &item.kind {
                StashKind::Text(t) | StashKind::Code { code: t, .. } => Load::Text(t.clone()),
                StashKind::Files(f) => Load::Files(f.clone()),
                StashKind::Image(p) => Load::Files(vec![p.clone()]),
            };
            // What hangs on the pointer: the picture, or a scrap with the text or the name on it.
            let face = item.face().and_then(|p| [BIG, "preview:"].iter().find_map(|k| self.st.icons.borrow().get(&format!("{k}{p}")).cloned().flatten()));
            (load, face)
        };
        let (w, h) = match &face {
            Some(b) => {
                let k = (200.0 / b.w as f32).min(150.0 / b.h as f32).min(1.0);
                ((b.w as f32 * k).max(24.0), (b.h as f32 * k).max(24.0))
            }
            None => ((self.gfx.shared.measure(&clips::title(item.as_ref().unwrap()), 13.0, 400, None).0 + 62.0).clamp(90.0, 280.0), 44.0),
        };
        let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
        let (st, monitor) = (&self.st, self.st.monitor);
        let drawn = self.gfx.offscreen(pw, ph, scale, |p| {
            let a = p.area();
            match &face {
                Some(b) => {
                    p.image(b, a, 12.0, 1.0);
                    p.stroke(a, 12.0, 1.0, st.pal.line);
                }
                None => {
                    let Some(item) = item.as_ref() else { return };
                    let mut ui = Ui::new(p, st, crate::ui::Ctx { monitor, w, h });
                    let c = ui.c;
                    ui.p.fill(a, 13.0, smooth_core::color::rgb(0x26262b));
                    let mut r = a.inset(7.0, 7.0);
                    clips::tile(&ui, item, r.cut_left(30.0), 9.0);
                    r.cut_left(9.0);
                    ui.text(&clips::title(item), rect(r.x, r.y, r.w, r.h), 13.0, 400, c.text);
                    ui.out = Default::default();
                }
            }
        });
        let Ok(bgra) = drawn else { return };
        win::capture(None);
        // Back to the program the user came from, which is often where it goes.
        self.close(true);
        // It is on the pointer now, and no longer in the pill.
        if let Some(s) = self.st.shot.as_mut().filter(|s| s.id == id) {
            s.away = true;
            self.stop_flight();
            self.dirty |= topic::PILL;
        }
        self.taking = Some(Taking { id, look: Bitmap::new(pw, ph, bgra), size: (w, h), face, at: self.pointer(), when: Instant::now(), speed: 0.0, lean: 0.0 });
        self.aside();
        self.hang();
        if self.run.hands_off || !take::start(&self.link, load) {
            self.taken(false);
        }
    }
    /// The pointer goes somewhere with it.
    pub fn drag_on(&mut self) {
        let (at, calm) = (self.pointer(), self.motion.flight().is_zero());
        let Some(t) = self.taking.as_mut().filter(|t| t.at != at) else { return };
        let secs = t.when.elapsed().as_secs_f32().max(0.001);
        // Smoothed over some 50 ms, because single steps of a mouse say little.
        t.speed += ((at.0 - t.at.0) as f32 / secs - t.speed) * (secs / 0.05).min(1.0);
        let lean = if calm { 0.0 } else { (t.speed * -0.006).clamp(-10.0, 10.0) };
        // Small differences are not worth a new start of the spring.
        if (lean - t.lean).abs() > 1.0 {
            t.lean = lean;
        }
        let other = util::monitor_at(at.0, at.1) != util::monitor_at(t.at.0, t.at.1);
        (t.at, t.when) = (at, Instant::now());
        self.later(Tick::Level, 70);
        if other {
            self.aside();
        }
        self.hang();
    }
    /// The pointer has stopped.
    pub fn level(&mut self) {
        if let Some(t) = &mut self.taking {
            (t.speed, t.lean) = (0.0, 0.0);
            self.hang();
        }
    }
    fn hang(&mut self) {
        let Some(t) = &self.taking else { return };
        for s in &mut self.screens {
            let _ = s.hold(self.motion, &t.look, t.size, t.at, t.lean);
        }
    }
    /// It was let go of, over a program that took it or not.
    pub fn taken(&mut self, yes: bool) {
        let Some(t) = self.taking.take() else { return };
        self.cancel(Tick::Level);
        let shot = self.st.shot.filter(|s| s.id == t.id && (s.id != 0 || self.st.native.as_ref().is_some_and(|(_, b)| t.face.as_ref().is_some_and(|v| Rc::ptr_eq(v, b)))));
        // A screenshot nobody wanted returns to the pill.
        let back = t.face.filter(|_| shot.is_some() && !yes && !self.motion.flight().is_zero());
        for s in &mut self.screens {
            s.let_go(self.motion, back.is_none());
        }
        if let Some(s) = shot {
            if yes {
                self.drop_shot();
            } else {
                self.st.shot = Some(Shot { until: Instant::now() + AGAIN, away: back.is_some(), ..s });
                self.flight = back.map(|picture| Flight { picture, at: self.pointer(), width: t.size.0, fresh: false });
                self.dirty |= topic::PILL | topic::NOTES;
            }
        }
        self.aside();
    }
}

#[test]
fn shot_deck_resets_order_after_browsing_and_prunes_deleted_cards() {
    let mut d = Deck::default();
    for i in 1..=6 {
        d.push(i, None, 0);
    }
    let mut id = 7;
    let mut p = None;
    assert_eq!(d.counter().as_deref(), Some("1/5"));
    assert!(!d.turn(-60, &mut id, &mut p));
    assert!(d.turn(-60, &mut id, &mut p));
    assert_eq!(id, 6);
    assert!(d.turn(-120, &mut id, &mut p));
    d.retain(|n| n != 7 && n != 3);
    assert_eq!(d.counter().as_deref(), Some("2/3"));
    d.push(id, p.take(), 0);
    id = 8;
    for expected in [6, 5, 4, 8] {
        assert!(d.turn(-120, &mut id, &mut p));
        assert_eq!(id, expected);
    }
    assert!(d.turn(120, &mut id, &mut p));
    assert_eq!(id, 4);
}
