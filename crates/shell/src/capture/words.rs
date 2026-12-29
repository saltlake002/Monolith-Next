//! The editor owns the selection. Only explicit confirmation writes text.
use super::*;
use smooth_platform::ocr::{self, Word};
use std::ops::Range;

pub(super) struct Reading {
    id: u64,
    pub words: Vec<Word>,
    pub chosen: Range<usize>,
    anchor: Option<usize>,
    pub(super) opposite: bool,
    pub busy: bool,
}

impl Reading {
    pub(super) fn new(id: u64) -> Self {
        Self { id, words: Vec::new(), chosen: 0..0, anchor: None, opposite: false, busy: false }
    }
    pub(super) fn accept(&mut self, id: u64, words: Vec<Word>) -> bool {
        if self.id != id || !self.words.is_empty() {
            return false;
        }
        self.chosen = 0..words.len();
        self.words = words;
        true
    }
    pub fn bar(&self, ed: &Editor) -> Area {
        let (screen, k) = ed.layout.screen(ed.selection);
        let base = ed.toolbar();
        let width = base.w.min((410. * k).round() as i32);
        let y = if self.opposite { screen.y + screen.h - (base.y - screen.y) - base.h } else { base.y };
        let x = (ed.selection.x + (ed.selection.w - width) / 2).clamp(screen.x, screen.x + screen.w - width);
        Area { x, y, w: width, h: base.h }
    }

    // Drawing and hit testing use the very same rounded physical pixel boundaries.
    pub fn buttons(bar: Area) -> [(Action, &'static str, Area); 3] {
        let k = (bar.h as f32 / 46.).min(bar.w as f32 / 266.);
        let left = |dip: f32| bar.x + (dip * k).round() as i32;
        let right = |dip: f32| bar.x + bar.w - (dip * k).round() as i32;
        let cell = |x, end| Area { x, w: end - x, ..bar };
        [(Action::Close(false), "返回", cell(left(5.), left(43.))), (Action::All, "全选", cell(right(127.), right(75.))), (Action::Copy, "复制", cell(right(75.), right(5.)))]
    }

    fn hit(&self, bar: Area, p: Point) -> Option<Action> {
        Self::buttons(bar).into_iter().find(|(act, _, r)| r.contains(p) && (*act == Action::Close(false) || !self.words.is_empty())).map(|(act, _, _)| act)
    }
    // Joining adjacent boxes avoids stripes and double-tinted seams between CJK glyphs.
    // Never join across unselected words, column gaps, or separate OCR lines.
    pub(super) fn runs(&self) -> impl Iterator<Item = (Area, bool)> + '_ {
        let mut iter = self.words.iter().enumerate().filter(|(_, w)| w.w > 0 && w.h > 0).peekable();
        std::iter::from_fn(move || {
            let (i, w) = iter.next()?;
            let chosen = self.chosen.contains(&i);
            let mut a = Area { x: w.x, y: w.y, w: w.w, h: w.h };
            while let Some(&(j, v)) = iter.peek() {
                let x = a.x.min(v.x);
                let right = (a.x + a.w).max(v.x + v.w);
                let y = a.y.min(v.y);
                let bottom = (a.y + a.h).max(v.y + v.h);
                if v.line != w.line || self.chosen.contains(&j) != chosen || right - x > a.w + v.w + a.h.min(v.h) || bottom - y >= a.h + v.h {
                    break;
                }
                a = Area { x, y, w: right - x, h: bottom - y };
                iter.next();
            }
            Some((a, chosen))
        })
    }

    fn select(&mut self, p: Point, whole_line: bool, begin: bool) -> bool {
        let dist = |w: &Word| {
            let dx = p.0 - p.0.clamp(w.x, w.x + w.w);
            let dy = p.1 - p.1.clamp(w.y, w.y + w.h);
            i64::from(dx).pow(2) + 4 * i64::from(dy).pow(2)
        };
        let Some((i, w)) = self.words.iter().enumerate().min_by_key(|(_, w)| dist(w)) else { return false };
        if begin && dist(w) > i64::from(w.h.max(12)).pow(2) {
            return false;
        }
        self.busy = false;
        if whole_line {
            let start = self.words.partition_point(|v| v.line < w.line);
            let end = self.words.partition_point(|v| v.line <= w.line);
            self.chosen = start..end;
            self.anchor = None;
            return true;
        }
        if begin {
            self.anchor = Some(i);
        }
        let Some(a) = self.anchor else { return false };
        let next = a.min(i)..a.max(i) + 1;
        let changed = next != self.chosen;
        self.chosen = next;
        changed || begin
    }
}

impl App {
    pub(super) fn read_words(&mut self, image: Arc<CommittedImage>) {
        let Some(ed) = self.capture.editor.as_mut() else { return };
        if self.capture.reading.is_some() {
            ed.error = Some("上一次识别尚未结束，请稍后再试");
            ed.paint();
            return;
        }
        let id = SNAP_GEN.fetch_add(1, Relaxed);
        self.ocr.cancel_copy();
        ed.error = None;
        ed.hover = None;
        ed.words = Some(Reading::new(id));
        self.capture.reading = Some(id);
        ed.paint();
        let link = self.link.clone();
        if !util::thread("capture-ocr", move || {
            let words = ocr::recognize_words(image.pixels());
            link.send(jobs::Msg::Words(id, words));
        }) {
            self.words_ready(id, None);
        }
    }
    pub(crate) fn words_ready(&mut self, id: u64, words: Option<Vec<Word>>) {
        if self.capture.reading != Some(id) {
            return;
        }
        self.capture.reading = None;
        if !self.desktop().active {
            return;
        }
        let Some(ed) = self.capture.editor.as_mut() else { return };
        let Some(read) = ed.words.as_mut() else { return };
        if !read.accept(id, words.unwrap_or_default()) {
            return;
        }
        if read.words.is_empty() {
            ed.words = None;
            ed.hover = None;
            ed.error = Some("未识别到文字，请调整选区或检查系统 OCR 语言包");
        }
        ed.paint();
    }
    pub(super) fn word_input(&mut self, event: Input) {
        let Some(ed) = self.capture.editor.as_mut() else { return };
        let h = ed.window.0;
        let a = ed.selection;
        let local = |p: Point| (p.0 - a.x, p.1 - a.y);
        let bar = ed.words.as_ref().unwrap().bar(ed);
        let read = ed.words.as_mut().unwrap();
        let action = match event {
            Input::Down(p) => read.hit(bar, p),
            Input::Key(k, false) if matches!(VIRTUAL_KEY(k), VK_ESCAPE | VK_O) => Some(Action::Close(false)),
            Input::Key(k, true) if k == VK_A.0 => Some(Action::All),
            _ => None,
        };
        match event {
            Input::Interrupted => return self.cancel_capture(false),
            Input::Cancel => return self.cancel_capture(true),
            _ if action == Some(Action::Close(false)) => {
                window::release(h);
                ed.hover = None;
                ed.words = None;
            }
            _ if action == Some(Action::All) => {
                window::release(h);
                read.anchor = None;
                read.busy = false;
                read.chosen = 0..read.words.len();
            }
            _ if action == Some(Action::Copy) => return self.copy_words(),
            Input::Key(k, false) if k == VK_TAB.0 => {
                ed.hover = None;
                read.opposite = !read.opposite;
            }
            Input::Key(k, ctrl) if (k, ctrl) == (VK_RETURN.0, false) || (k, ctrl) == (VK_C.0, true) => return self.copy_words(),
            Input::Down(p) | Input::Double(p) if a.contains(p) && !bar.contains(p) => {
                ed.hover = None;
                let line = matches!(event, Input::Double(_));
                if !read.select(local(p), line, true) {
                    return;
                }
                if !line {
                    win::capture(Some(h));
                }
            }
            Input::Move(p) | Input::Up(p) if read.anchor.is_some() => {
                let changed = read.select(local(p), false, false);
                if matches!(event, Input::Up(_)) {
                    read.anchor = None;
                    window::release(h);
                }
                if !changed {
                    return;
                }
            }
            Input::Move(p) => {
                let hover = read.hit(bar, p);
                if ed.hover == hover {
                    return;
                }
                ed.hover = hover;
                ed.paint_toolbar();
                return;
            }
            Input::Lost => read.anchor = None,
            Input::Paint => {}
            _ => return,
        }
        ed.paint();
    }
    fn copy_words(&mut self) {
        let Some(ed) = self.capture.editor.as_ref() else { return };
        let Some(r) = ed.words.as_ref() else { return };
        if r.chosen.is_empty() || r.anchor.is_some() {
            return;
        }
        if !self.desktop().active || wins::foreground() != ed.window.0 || !ed.layout.matches(&util::monitors()) {
            return self.cancel_capture(false);
        }
        let text = ocr::words_to_text(&r.words[r.chosen.clone()]);
        if self.copy(&text) {
            self.cancel_capture(true);
        } else if let Some(ed) = self.capture.editor.as_mut() {
            ed.words.as_mut().unwrap().busy = true;
            ed.paint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_results_and_reverse_selection_preserve_reading_order() {
        let mut r = Reading::new(3);
        assert!(!r.accept(2, vec![]));
        let words = ["Hello", "world", "你", "好"]
            .into_iter()
            .enumerate()
            .map(|(i, t)| Word { text: t.into(), line: i / 2, x: (i % 2) as i32 * 40, y: (i / 2) as i32 * 40, w: 25, h: 16, space_before: i == 1 })
            .collect();
        assert!(r.accept(3, words));
        assert!(!r.accept(3, vec![]));
        assert_eq!(r.runs().count(), 2);
        let bar = Area { x: 20, y: 10, w: 410, h: 46 };
        for (action, _, cell) in Reading::buttons(bar) {
            assert_eq!(r.hit(bar, (cell.x, cell.y)), Some(action));
            assert_eq!(r.hit(bar, (cell.x + cell.w - 1, cell.y + cell.h - 1)), Some(action));
        }
        assert_eq!(r.hit(bar, (bar.x + 70, bar.y + 15)), None);
        assert_eq!(ocr::words_to_text(&r.words[r.chosen.clone()]), "Hello world\n你好");
        assert!(!r.select((200, 200), false, true));
        assert!(r.select((45, 45), false, true));
        assert!(r.select((45, 5), false, false));
        assert_eq!(ocr::words_to_text(&r.words[r.chosen.clone()]), "world\n你好");
        assert_eq!(r.runs().map(|(_, chosen)| chosen).collect::<Vec<_>>(), [false, true, true]);
        assert!(r.select((45, 5), true, true));
        assert_eq!(r.chosen, 0..2);
        assert!(r.anchor.is_none());
    }
}
