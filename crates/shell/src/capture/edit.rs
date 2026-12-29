use super::*;
use smooth_core::edit::{Move as TextMove, TextBox};
use smooth_platform::{clipboard, snap};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Pick(Tool),
    Color,
    Undo,
    Redo,
    All,
    Ocr,
    Scroll,
    Close(bool),
    Pin,
    Copy,
}

pub(super) const BUTTONS: [(Action, &str, i32); 17] = [
    (Action::Pick(Tool::Select), "选区 (V)", 30),
    (Action::Pick(Tool::Rect), "矩形 (R)", 30),
    (Action::Pick(Tool::Arrow), "箭头 (A)", 30),
    (Action::Pick(Tool::Brush), "画笔 (P)", 30),
    (Action::Pick(Tool::Highlight), "荧光笔 (H)", 30),
    (Action::Pick(Tool::Number), "编号 (N)", 30),
    (Action::Pick(Tool::Text), "文字 (T)", 30),
    (Action::Pick(Tool::Mosaic), "马赛克 (M)", 30),
    (Action::Pick(Tool::Redact), "遮盖 (D)", 30),
    (Action::Color, "颜色 (C)", 30),
    (Action::Undo, "撤销 (Ctrl+Z)", 30),
    (Action::Redo, "重做 (Ctrl+Y)", 30),
    (Action::Scroll, "长截图", 54),
    (Action::Ocr, "OCR", 52),
    (Action::Pin, "贴图", 54),
    (Action::Close(true), "取消 (Esc)", 30),
    (Action::Copy, "复制", 62),
];
const PAD: i32 = 5;
pub(super) fn width() -> i32 {
    BUTTONS.iter().map(|b| b.2).sum::<i32>() + 2 * PAD
}

impl Action {
    fn key(k: u16, ctrl: bool) -> Self {
        match (VIRTUAL_KEY(k), ctrl) {
            (VK_X, true) | (VK_F3, false) => Self::Pin,
            (VK_C, true) | (VK_RETURN, false) => Self::Copy,
            (VK_C, false) => Self::Color,
            (VK_ESCAPE, _) => Self::Close(true),
            (VK_A, true) => Self::All,
            (VK_Z, true) => Self::Undo,
            (VK_Y, true) => Self::Redo,
            (VK_R, false) => Self::Pick(Tool::Rect),
            (VK_A, false) => Self::Pick(Tool::Arrow),
            (VK_P, false) | (VK_B, false) => Self::Pick(Tool::Brush),
            (VK_H, false) => Self::Pick(Tool::Highlight),
            (VK_N, false) => Self::Pick(Tool::Number),
            (VK_T, false) => Self::Pick(Tool::Text),
            (VK_M, false) => Self::Pick(Tool::Mosaic),
            (VK_D, false) => Self::Pick(Tool::Redact),
            (VK_V, false) => Self::Pick(Tool::Select),
            (VK_O, false) => Self::Ocr,
            (VK_L, false) => Self::Scroll,
            _ => Self::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Mark {
    Rect { a: Point, b: Point, scale: f32, width: f32, color: usize },
    Arrow { a: Point, b: Point, scale: f32, width: f32, color: usize },
    Redact { a: Point, b: Point },
    Brush { points: Vec<Point>, scale: f32, width: f32, color: usize },
    Highlight { points: Vec<Point>, scale: f32, width: f32, color: usize },
    Number { at: Point, num: u32, scale: f32, size: f32, color: usize },
    Mosaic { points: Vec<Point>, scale: f32, block: i32, radius: f32 },
    Text { at: Point, text: String, scale: f32, size: f32, color: usize },
}

impl Mark {
    pub(super) fn draw(&self, gfx: &Gfx, p: &mut Pixels, tile_origin: Point) {
        let rel = |pt: Point| (pt.0 - tile_origin.0, pt.1 - tile_origin.1);
        match self {
            Mark::Rect { a, b, scale, width, color } => ink::draw_rect_styled(p, rel(*a), rel(*b), *scale, *width, *color),
            Mark::Arrow { a, b, scale, width, color } => ink::draw_arrow_styled(p, rel(*a), rel(*b), *scale, *width, *color),
            Mark::Redact { a, b } => ink::draw(p, Tool::Redact, rel(*a), rel(*b), 1.0),
            Mark::Brush { points, scale, width, color } => {
                let pts: Vec<Point> = points.iter().map(|&pt| rel(pt)).collect();
                ink::draw_brush_colored(p, &pts, *scale, *width, *color);
            }
            Mark::Highlight { points, scale, width, color } => {
                let pts: Vec<Point> = points.iter().map(|&pt| rel(pt)).collect();
                ink::draw_highlight(p, &pts, *scale, *width, *color);
            }
            Mark::Number { at, num, scale, size, color } => ink::draw_number(gfx, p, tile_origin, *at, *num, *size, *scale, *color),
            Mark::Mosaic { points, scale, block, radius } => {
                let pts: Vec<Point> = points.iter().map(|&pt| rel(pt)).collect();
                ink::draw_mosaic(p, &pts, tile_origin, *scale, *block, *radius);
            }
            Mark::Text { at, text, scale, size, color } => ink::draw_text_colored(gfx, p, tile_origin, *at, text, *size, *scale, *color),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct TextDraft {
    pub(super) at: Point,
    pub(super) lines: Vec<TextBox>,
    pub(super) row: usize,
    pub(super) size: f32,
    pub(super) scale: f32,
    pub(super) color: usize,
}

impl TextDraft {
    pub(super) fn new(at: Point, size: f32, scale: f32, color: usize) -> Self {
        Self { at, lines: vec![TextBox::default()], row: 0, size, scale, color }
    }
    pub(super) fn active(&mut self) -> &mut TextBox {
        let idx = self.row.min(self.lines.len().saturating_sub(1));
        &mut self.lines[idx]
    }
    pub(super) fn text(&self) -> String {
        self.lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n")
    }
    pub(super) fn display_text(&self) -> String {
        self.lines.iter().map(|l| l.display_text()).collect::<Vec<_>>().join("\n")
    }
    pub(super) fn has_content(&self) -> bool {
        self.lines.iter().any(|l| !l.text.trim().is_empty())
    }
    fn newline(&mut self) {
        if self.lines.len() >= 12 {
            return;
        }
        let cur = self.active();
        cur.end_preedit();
        let (a, b) = cur.selection();
        if a != b {
            cur.delete(TextMove::Left);
        }
        let caret = cur.caret;
        let head: String = cur.text.chars().take(caret).collect();
        let tail: String = cur.text.chars().skip(caret).collect();
        *cur = TextBox::new(&head);
        let mut next = TextBox::new(&tail);
        next.place(0, false);
        self.row += 1;
        self.lines.insert(self.row, next);
    }
    fn backspace(&mut self, ctrl: bool) {
        let idx = self.row.min(self.lines.len().saturating_sub(1));
        if self.lines[idx].caret == 0 && self.lines[idx].anchor == 0 && self.row > 0 {
            let tail = self.lines.remove(self.row).text;
            self.row -= 1;
            let prev = self.active();
            let join_at = prev.len();
            prev.text.push_str(&tail);
            prev.place(join_at, false);
        } else {
            self.active().delete(if ctrl { TextMove::WordLeft } else { TextMove::Left });
        }
    }
    fn delete_fwd(&mut self, ctrl: bool) {
        let idx = self.row.min(self.lines.len().saturating_sub(1));
        let end = self.lines[idx].len();
        if self.lines[idx].caret == end && self.lines[idx].anchor == end && self.row + 1 < self.lines.len() {
            let next = self.lines.remove(self.row + 1).text;
            let prev = self.active();
            let at = prev.caret;
            prev.text.push_str(&next);
            prev.place(at, false);
        } else {
            self.active().delete(if ctrl { TextMove::WordRight } else { TextMove::Right });
        }
    }
}

impl Area {
    pub(super) fn buttons(self) -> impl Iterator<Item = (Action, &'static str, Area)> {
        let total = width();
        let mut pos = PAD;
        BUTTONS.into_iter().map(move |(act, label, n)| {
            let left = self.x + self.w * pos / total;
            pos += n;
            (act, label, Area { x: left, w: self.x + self.w * pos / total - left, ..self })
        })
    }
    fn button(self, p: Point) -> Option<Action> {
        self.buttons().find(|(_, _, r)| r.contains(p)).map(|b| b.0)
    }
    fn relative(self, p: Point) -> Point {
        ((p.0 - self.x).clamp(0, (self.w - 1).max(0)), (p.1 - self.y).clamp(0, (self.h - 1).max(0)))
    }
    pub(super) fn handles(self) -> impl Iterator<Item = (i32, i32, Point)> {
        [(-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0)].into_iter().map(move |(i, j)| (i, j, (self.x + (i + 1) * self.w / 2, self.y + (j + 1) * self.h / 2)))
    }
    fn resize(self, (x, y): Point, i: i32, j: i32, bounds: Area) -> Self {
        let (mut l, mut t, mut r, mut b) = (self.x, self.y, self.x + self.w, self.y + self.h);
        if i < 0 {
            l = x.clamp(0, r - 2)
        } else if i > 0 {
            r = x.clamp(l + 2, bounds.w)
        }
        if j < 0 {
            t = y.clamp(0, b - 2)
        } else if j > 0 {
            b = y.clamp(t + 2, bounds.h)
        }
        Self { x: l, y: t, w: r - l, h: b - t }
    }
}

impl Editor {
    pub(super) fn new(window: Window, layout: Layout, frame: FrozenFrame, before: isize, gfx: Rc<Gfx>) -> windows::core::Result<Self> {
        if !frame.fits(layout.bounds.w, layout.bounds.h) {
            return Err(windows::core::Error::empty());
        }
        let canvas = window.canvas(layout.bounds.w, layout.bounds.h)?;
        // Build the dimmed image in one pass instead of copying a whole
        // monitor and then walking it again. Alpha stays fully opaque.
        let mut bytes = Vec::with_capacity(frame.0.bgra.len());
        for &pixel in frame.0.bgra.as_chunks::<4>().0 {
            let word = u32::from_le_bytes(pixel);
            let dim = ((word >> 1) & 0x007f7f7f) + ((word >> 3) & 0x001f1f1f);
            bytes.extend_from_slice(&(0xff000000 | dim).to_le_bytes());
        }
        let shade = Pixels { w: frame.0.w, h: frame.0.h, bgra: bytes };
        Ok(Self {
            gfx,
            window,
            canvas,
            before,
            layout,
            frame,
            shade,
            selection: Area::default(),
            drag: None,
            tool: Tool::Select,
            marks: vec![],
            redo: vec![],
            flat: None,
            hover: None,
            glass: Default::default(),
            error: None,
            brush_width: 3.5,
            highlight_width: 18.0,
            ink_color: 0,
            mosaic_block: 12,
            text_size: 20.0,
            hint: None,
            typing: None,
            snap_targets: Vec::new(),
            snap_gen: 0,
            snap_cancel: Arc::new(AtomicBool::new(false)),
            snap_cursor: None,
            words: None,
            snap_depth: 0,
            snap_hover: None,
            snap_levels: 0,
        })
    }
    pub(super) fn scale(&self) -> f32 {
        let a = if self.selection.valid() { self.selection } else { self.snap_hover.unwrap_or_default() };
        self.layout.screen(a).1
    }
    pub(super) fn toolbar(&self) -> Area {
        let a = self.selection;
        let (screen, k) = self.layout.screen(a);
        let w = ((width() as f32 * k).round() as i32).min(screen.w);
        let h = ((46. * k).round() as i32).min(screen.h);
        let gap = (14. * k) as i32;
        let end = screen.y + screen.h;
        let (x, y) = if a.valid() {
            let below = a.y + a.h + gap;
            (
                a.x + a.w - w,
                if below + h <= end {
                    below
                } else if a.y >= screen.y + gap + h {
                    a.y - gap - h
                } else {
                    end - gap - h
                },
            )
        } else {
            (screen.x + (screen.w - w) / 2, screen.y + gap)
        };
        Area { x: x.clamp(screen.x, screen.x + screen.w - w), y: y.clamp(screen.y, end - h), w, h }
    }
    pub(super) fn update_snap(&mut self, p: Point) -> bool {
        if self.selection.valid() || self.drag.is_some() || self.snap_targets.is_empty() {
            let had = self.snap_hover.take().is_some();
            self.snap_levels = 0;
            return had;
        }
        let sp = (p.0 + self.layout.bounds.x, p.1 + self.layout.bounds.y);
        let mon_local = self.layout.under_pointer(sp);
        let mon_screen = snap::SnapRect { x: mon_local.x + self.layout.bounds.x, y: mon_local.y + self.layout.bounds.y, w: mon_local.w, h: mon_local.h };
        let stack = snap::hit_stack(&self.snap_targets, sp, mon_screen);
        self.snap_levels = stack.len();
        if stack.is_empty() {
            return self.snap_hover.take().is_some();
        }
        let idx = self.snap_depth.min(stack.len() - 1);
        self.snap_depth = idx;
        let chosen = stack[idx];
        let local = Area { x: chosen.x - self.layout.bounds.x, y: chosen.y - self.layout.bounds.y, w: chosen.w, h: chosen.h };
        let next = local.valid().then_some(local);
        if self.snap_hover != next {
            self.snap_hover = next;
            self.glass.take();
            true
        } else {
            false
        }
    }
    pub(super) fn merge_uia(&mut self, gen: u64, extra: Vec<(isize, Vec<snap::SnapRect>)>) {
        if gen != self.snap_gen {
            return;
        }
        for (h, rects) in extra {
            if let Some(target) = self.snap_targets.iter_mut().find(|t| t.hwnd == h) {
                target.controls.extend(rects);
            }
        }
        if let Some(p) = self.snap_cursor {
            if self.update_snap(p) {
                self.paint();
            }
        }
    }
    pub(super) fn source_label(&self) -> Option<String> {
        if !self.selection.valid() || self.snap_targets.is_empty() {
            return None;
        }
        let area = snap::SnapRect { x: self.selection.x + self.layout.bounds.x, y: self.selection.y + self.layout.bounds.y, w: self.selection.w, h: self.selection.h };
        snap::source_for_area(&self.snap_targets, area)
    }
    pub(super) fn next_number(&self) -> u32 {
        self.marks
            .iter()
            .filter_map(|m| match m {
                Mark::Number { num, .. } => Some(*num),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }
    fn tool_hint(&self) -> Option<String> {
        let col = ink::swatch(self.ink_color).name;
        match self.tool {
            Tool::Rect => Some(format!("矩形 · {}px · {col} · 滚轮调粗 / C换色", self.brush_width.round() as i32)),
            Tool::Arrow => Some(format!("箭头 · {}px · {col} · 滚轮调粗 / C换色", self.brush_width.round() as i32)),
            Tool::Brush => Some(format!("画笔 · {}px · {col} · 滚轮调粗 / C换色", self.brush_width.round() as i32)),
            Tool::Highlight => Some(format!("荧光笔 · {}px · {col} · 滚轮调粗 / C换色", self.highlight_width.round() as i32)),
            Tool::Number => Some(format!("编号 #{} · {col} · 滚轮调大小 / C换色", self.next_number())),
            Tool::Text => Some(format!("文字 · {}pt · {col} · Shift+Enter换行 / C换色", self.text_size.round() as i32)),
            Tool::Mosaic => Some(format!("马赛克 · {}px · 滚轮调粒度", self.mosaic_block)),
            Tool::Redact => Some("遮盖 · 永久涂黑脱敏".into()),
            Tool::Select => None,
        }
    }
    pub(super) fn commit_typing(&mut self) -> bool {
        let Some(draft) = self.typing.take() else { return false };
        win::cancel_ime(self.window.0);
        self.window.set_ime(false);
        if !draft.has_content() {
            return true;
        }
        if self.marks.len() >= 64 {
            self.error = Some("已达 64 条标注上限");
            return true;
        }
        let text = draft.text();
        self.redo.clear();
        self.append(Mark::Text { at: draft.at, text, scale: draft.scale, size: draft.size, color: draft.color });
        true
    }
    fn cancel_typing(&mut self) -> bool {
        if self.typing.take().is_some() {
            win::cancel_ime(self.window.0);
            self.window.set_ime(false);
            true
        } else {
            false
        }
    }
    fn change_area(&mut self, a: Area) {
        if self.selection != a {
            self.redo.clear();
            self.flat = None;
            self.selection = a;
            self.snap_hover = None;
            self.snap_levels = 0;
            self.error = None;
            self.hint = None;
            self.glass.take();
        }
    }
    pub(super) fn move_to(&mut self, p: Point) {
        let b = self.layout.bounds;
        let a = match &mut self.drag {
            Some(Drag::SnapOrSelect(from, _)) => {
                if (p.0 - from.0).abs().max((p.1 - from.1).abs()) > 4 {
                    let origin = *from;
                    self.drag = Some(Drag::Select(origin));
                    Area::between(origin, p, b.w, b.h)
                } else {
                    return;
                }
            }
            Some(Drag::Select(from)) => Area::between(*from, p, b.w, b.h),
            Some(Drag::Move(from, a)) => a.shifted(p.0 - from.0, p.1 - from.1, b.w, b.h),
            Some(Drag::Resize(a, i, j)) => a.resize(p, *i, *j, b),
            Some(Drag::Stroke(mark)) => {
                let q = self.selection.relative(p);
                match mark {
                    Mark::Rect { b, .. } | Mark::Arrow { b, .. } | Mark::Redact { b, .. } => *b = q,
                    Mark::Brush { points, .. } | Mark::Highlight { points, .. } | Mark::Mosaic { points, .. } => {
                        if points.len() < 2048 && points.last().is_none_or(|&(lx, ly)| (lx - q.0).abs().max((ly - q.1).abs()) >= 2) {
                            points.push(q);
                        }
                    }
                    Mark::Number { at, .. } => *at = q,
                    Mark::Text { .. } => {}
                }
                return;
            }
            None => return,
        };
        self.change_area(a);
    }
    fn begin(&mut self, p: Point) {
        self.error = None;
        self.hint = None;
        let a = self.selection;
        let k = self.scale();
        if a.valid() && self.tool == Tool::Text {
            self.commit_typing();
            if !a.contains(p) {
                return;
            }
            if self.marks.len() >= 64 {
                self.error = Some("已达 64 条标注上限");
                return;
            }
            let q = a.relative(p);
            self.typing = Some(TextDraft::new(q, self.text_size, k, self.ink_color));
            self.window.set_ime(true);
            return;
        }
        let drag = if a.valid() && self.tool != Tool::Select {
            if !a.contains(p) {
                return;
            }
            if self.marks.len() >= 64 {
                self.error = Some("已达 64 条标注上限");
                return;
            }
            let q = a.relative(p);
            let mark = match self.tool {
                Tool::Rect => Mark::Rect { a: q, b: q, scale: k, width: self.brush_width, color: self.ink_color },
                Tool::Arrow => Mark::Arrow { a: q, b: q, scale: k, width: self.brush_width, color: self.ink_color },
                Tool::Redact => Mark::Redact { a: q, b: q },
                Tool::Brush => Mark::Brush { points: vec![q], scale: k, width: self.brush_width, color: self.ink_color },
                Tool::Highlight => Mark::Highlight { points: vec![q], scale: k, width: self.highlight_width, color: self.ink_color },
                Tool::Number => Mark::Number { at: q, num: self.next_number(), scale: k, size: self.text_size, color: self.ink_color },
                Tool::Mosaic => Mark::Mosaic { points: vec![q], scale: k, block: self.mosaic_block, radius: (self.mosaic_block as f32 * 1.45).max(14.0) },
                Tool::Select | Tool::Text => return,
            };
            Drag::Stroke(mark)
        } else if !self.marks.is_empty() {
            self.error = Some("请先撤销标注再调整选区");
            return;
        } else {
            let hit = (10. * k).round() as i32;
            let grip = a.handles().filter(|(_, _, (x, y))| a.valid() && (x - p.0).abs() <= hit && (y - p.1).abs() <= hit).min_by_key(|(_, _, (x, y))| (x - p.0).abs() + (y - p.1).abs());
            if let Some((i, j, _)) = grip {
                Drag::Resize(a, i, j)
            } else if a.valid() && a.contains(p) {
                Drag::Move(p, a)
            } else if !a.valid() {
                if let Some(snap) = self.snap_hover {
                    Drag::SnapOrSelect(p, snap)
                } else {
                    Drag::Select(p)
                }
            } else {
                Drag::Select(p)
            }
        };
        self.hover = None;
        self.drag = Some(drag);
        win::capture(Some(self.window.0));
        self.move_to(p);
    }
    pub(super) fn append(&mut self, mark: Mark) {
        if self.flat.is_none() {
            self.flat = self.frame.crop(self.selection).map(|p| p.0);
        }
        if let Some(p) = self.flat.as_mut() {
            mark.draw(&self.gfx, p, (0, 0));
            self.marks.push(mark);
            self.glass.take();
        }
    }
    pub(super) fn undo(&mut self) {
        if let Some(m) = self.marks.pop() {
            self.redo.push(m);
            self.flat = None;
            let remaining = std::mem::take(&mut self.marks);
            for mark in remaining {
                self.append(mark)
            }
            self.glass.take();
        }
    }
    fn overlaps_screen(&self) -> bool {
        self.layout.outputs.iter().any(|m| self.selection.overlap(self.layout.local(m)) > 0)
    }
    pub(super) fn finish(&self) -> Option<CommittedImage> {
        if self.drag.is_some() || !self.selection.valid() || !self.overlaps_screen() {
            return None;
        }
        if self.marks.is_empty() {
            self.frame.crop(self.selection)
        } else {
            self.flat.clone().map(CommittedImage)
        }
    }
    // An unfinished stroke needs only a tile. Avoid cloning a full 4K crop for
    // every mouse move. Mosaic tiles align to exact block boundaries so live
    // preview matches the committed buffer bit-for-bit.
    pub(super) fn preview(&self) -> Option<(Area, Pixels)> {
        let Some(Drag::Stroke(mark)) = &self.drag else { return None };
        let a = self.selection;
        let r = match mark {
            Mark::Rect { a: p0, b: p1, scale, width, .. } | Mark::Arrow { a: p0, b: p1, scale, width, .. } => {
                let pad = ((40.0 + *width * 2.5) * *scale).ceil() as i32;
                Area::between((p0.0.min(p1.0) - pad, p0.1.min(p1.1) - pad), (p0.0.max(p1.0) + pad + 1, p0.1.max(p1.1) + pad + 1), a.w, a.h)
            }
            Mark::Redact { a: p0, b: p1 } => Area::between((p0.0.min(p1.0), p0.1.min(p1.1)), (p0.0.max(p1.0) + 1, p0.1.max(p1.1) + 1), a.w, a.h),
            Mark::Brush { points, scale, width, .. } => {
                let (min_x, max_x, min_y, max_y) = polyline_bounds(points)?;
                let pad = ((*width * 0.5 + 4.0) * *scale + 2.0).ceil() as i32;
                Area::between((min_x - pad, min_y - pad), (max_x + pad + 1, max_y + pad + 1), a.w, a.h)
            }
            Mark::Highlight { points, scale, width, .. } => {
                let (min_x, max_x, min_y, max_y) = polyline_bounds(points)?;
                let pad = ((*width * 0.5) * *scale + 3.0).ceil() as i32;
                Area::between((min_x - pad, min_y - pad), (max_x + pad + 1, max_y + pad + 1), a.w, a.h)
            }
            Mark::Number { at, size, scale, .. } => {
                let b = ink::number_bounds(*at, *size, *scale);
                Area::between((b.x, b.y), (b.x + b.w, b.y + b.h), a.w, a.h)
            }
            Mark::Mosaic { points, scale, block, radius } => {
                let (min_x, max_x, min_y, max_y) = polyline_bounds(points)?;
                let bpx = ink::mosaic_block_px(*block, *scale);
                let pad = (*radius * *scale).ceil() as i32 + bpx;
                let x0 = ((min_x - pad).max(0) / bpx) * bpx;
                let y0 = ((min_y - pad).max(0) / bpx) * bpx;
                let x1 = (((max_x + pad + bpx) / bpx) * bpx).min(a.w);
                let y1 = (((max_y + pad + bpx) / bpx) * bpx).min(a.h);
                Area { x: x0, y: y0, w: (x1 - x0).max(0), h: (y1 - y0).max(0) }
            }
            Mark::Text { .. } => return None,
        };
        if !r.valid() {
            return None;
        }
        let target = Area { x: r.x + a.x, y: r.y + a.y, ..r };
        let mut p = if let Some(base) = &self.flat { FrozenFrame::region(base, r)? } else { FrozenFrame::region(&self.frame.0, target)? };
        mark.draw(&self.gfx, &mut p, (r.x, r.y));
        Some((target, p))
    }
    fn action(&mut self, action: Action) -> Action {
        self.error = None;
        if !matches!(action, Action::None | Action::Close(_) | Action::Color) {
            self.commit_typing();
        }
        match action {
            Action::Close(true) if self.typing.is_some() => {
                self.cancel_typing();
            }
            Action::Close(true) if self.tool != Tool::Select => {
                self.tool = Tool::Select;
                self.hint = None;
            }
            Action::Close(_) => return action,
            Action::All if self.marks.is_empty() => self.change_area(self.layout.under_pointer(util::cursor())),
            Action::Undo => {
                self.undo();
                if self.tool == Tool::Number {
                    self.hint = self.tool_hint();
                }
            }
            Action::Redo => {
                if let Some(mark) = self.redo.pop() {
                    self.append(mark);
                    if self.tool == Tool::Number {
                        self.hint = self.tool_hint();
                    }
                }
            }
            Action::Color if self.selection.valid() => {
                self.ink_color = (self.ink_color + 1) % ink::PALETTE.len();
                if let Some(d) = &mut self.typing {
                    d.color = self.ink_color;
                }
                self.hint = if self.tool.uses_color() { self.tool_hint() } else { Some(format!("标注颜色 · {} (C 切换)", ink::swatch(self.ink_color).name)) };
            }
            Action::Pick(t) if self.selection.valid() => {
                self.tool = t;
                self.hint = self.tool_hint();
            }
            Action::Copy | Action::Pin | Action::Ocr | Action::Scroll if self.selection.valid() => {
                if self.overlaps_screen() {
                    return action;
                }
                self.error = Some("请将选区移到屏幕内");
            }
            _ => {}
        }
        Action::None
    }
    fn typing_key(&mut self, k: u16, ctrl: bool, shift: bool) -> Action {
        if self.typing.as_mut().is_some_and(|d| d.active().composing()) && VIRTUAL_KEY(k) != VK_ESCAPE {
            return Action::None;
        }
        match (VIRTUAL_KEY(k), ctrl, shift) {
            (VK_ESCAPE, _, _) => {
                self.cancel_typing();
                return Action::None;
            }
            (VK_RETURN, false, false) => {
                self.commit_typing();
                return Action::None;
            }
            (VK_RETURN, true, _) => {
                self.commit_typing();
                return Action::None;
            }
            (VK_RETURN, false, true) => {
                if let Some(d) = &mut self.typing {
                    d.newline();
                }
            }
            (VK_BACK, ctrl, _) => {
                if let Some(d) = &mut self.typing {
                    d.backspace(ctrl);
                }
            }
            (VK_DELETE, ctrl, _) => {
                if let Some(d) = &mut self.typing {
                    d.delete_fwd(ctrl);
                }
            }
            (VK_LEFT, ctrl, shift) => {
                if let Some(d) = &mut self.typing {
                    d.active().go(if ctrl { TextMove::WordLeft } else { TextMove::Left }, shift);
                }
            }
            (VK_RIGHT, ctrl, shift) => {
                if let Some(d) = &mut self.typing {
                    d.active().go(if ctrl { TextMove::WordRight } else { TextMove::Right }, shift);
                }
            }
            (VK_HOME, _, shift) => {
                if let Some(d) = &mut self.typing {
                    d.active().go(TextMove::Start, shift);
                }
            }
            (VK_END, _, shift) => {
                if let Some(d) = &mut self.typing {
                    d.active().go(TextMove::End, shift);
                }
            }
            (VK_UP, false, false) => {
                if let Some(d) = &mut self.typing {
                    if d.row > 0 {
                        let col = d.active().caret;
                        d.row -= 1;
                        d.active().place(col, false);
                    }
                }
            }
            (VK_DOWN, false, false) => {
                if let Some(d) = &mut self.typing {
                    if d.row + 1 < d.lines.len() {
                        let col = d.active().caret;
                        d.row += 1;
                        d.active().place(col, false);
                    }
                }
            }
            (VK_A, true, false) => {
                if let Some(d) = &mut self.typing {
                    d.active().select_all();
                }
            }
            (VK_C | VK_X, true, false) => {
                if let Some(d) = &mut self.typing {
                    let selected = d.active().selected();
                    if !selected.is_empty() {
                        clipboard::write(self.window.0, &clipboard::Clip::Text(selected));
                        if VIRTUAL_KEY(k) == VK_X {
                            d.active().insert("");
                        }
                    }
                }
            }
            (VK_V, true, false) => {
                if let Some(text) = clipboard::read_text() {
                    if let Some(d) = &mut self.typing {
                        for (idx, part) in text.split('\n').enumerate() {
                            if idx > 0 {
                                d.newline();
                            }
                            d.active().insert(part.trim_end_matches('\r'));
                        }
                    }
                }
            }
            _ => {}
        }
        Action::None
    }

    pub(super) fn input(&mut self, e: Input) -> Action {
        let mut result = Action::None;
        match e {
            Input::Paint => {}
            Input::Interrupted => return Action::Close(false),
            Input::Cancel => {
                if self.typing.is_some() {
                    self.cancel_typing();
                } else {
                    return Action::Close(true);
                }
            }
            Input::Lost if self.drag.is_some() => return Action::Close(true),
            Input::Lost => return Action::None,
            Input::Down(p) if self.drag.is_none() => {
                let bar = self.toolbar();
                if self.selection.valid() && bar.contains(p) {
                    if let Some(action) = bar.button(p) {
                        if matches!(action, Action::Close(_)) {
                            self.cancel_typing();
                            return action;
                        }
                        result = self.action(action);
                    }
                } else {
                    self.begin(p)
                }
            }
            Input::Down(_) | Input::Middle(_) => return Action::None,
            Input::Double(p) if self.drag.is_none() && self.typing.is_none() && self.tool == Tool::Select && self.selection.contains(p) && !self.toolbar().contains(p) => {
                result = self.action(Action::Copy)
            }
            Input::Double(_) => return Action::None,
            Input::Move(p) if self.drag.is_some() => self.move_to(p),
            Input::Move(p) if self.selection.valid() => {
                let hover = self.toolbar().button(p);
                if hover == self.hover {
                    return Action::None;
                }
                self.hover = hover;
            }
            Input::Move(p) => {
                let prev = self.snap_cursor;
                self.snap_cursor = Some(p);
                if prev.is_some_and(|o| (o.0 - p.0).abs().max((o.1 - p.1).abs()) > 8) {
                    self.snap_depth = 0;
                }
                if !self.update_snap(p) {
                    return Action::None;
                }
            }
            Input::Up(p) if self.drag.is_some() => {
                self.move_to(p);
                match self.drag.take() {
                    Some(Drag::SnapOrSelect(_, snap)) => {
                        self.change_area(snap);
                    }
                    Some(Drag::Stroke(mark)) => {
                        let commit = match &mark {
                            Mark::Rect { a, b, .. } | Mark::Arrow { a, b, .. } => a != b,
                            Mark::Redact { .. } | Mark::Number { .. } => true,
                            Mark::Brush { points, .. } | Mark::Highlight { points, .. } | Mark::Mosaic { points, .. } => !points.is_empty(),
                            Mark::Text { text, .. } => !text.trim().is_empty(),
                        };
                        if commit {
                            self.redo.clear();
                            self.append(mark);
                            if self.tool == Tool::Number {
                                self.hint = self.tool_hint();
                            }
                        }
                    }
                    _ => {}
                }
                window::release(self.window.0);
            }
            Input::Up(_) => return Action::None,
            Input::Char(c) if self.typing.is_some() => {
                if !c.is_control() {
                    if let Some(d) = &mut self.typing {
                        let mut buf = [0u8; 4];
                        d.active().insert(c.encode_utf8(&mut buf));
                    }
                } else {
                    return Action::None;
                }
            }
            Input::Char(_) => return Action::None,
            Input::Ime(ime) if self.typing.is_some() => {
                if let Some(d) = &mut self.typing {
                    match ime {
                        crate::win::Ime::Preedit(s, cur) => d.active().set_preedit(&s, cur),
                        crate::win::Ime::Commit(s) => d.active().commit_preedit(&s),
                        crate::win::Ime::End => d.active().end_preedit(),
                    }
                }
            }
            Input::Ime(_) => return Action::None,
            Input::Key(k, ctrl) if self.typing.is_some() => result = self.typing_key(k, ctrl, false),
            Input::ShiftKey(k, ctrl) if self.typing.is_some() => result = self.typing_key(k, ctrl, true),
            Input::ShiftKey(_, _) => return Action::None,
            Input::Key(k, false) if self.drag.is_none() && self.selection.valid() && self.marks.is_empty() && matches!(VIRTUAL_KEY(k), VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) => {
                let (dx, dy) = match VIRTUAL_KEY(k) {
                    VK_LEFT => (-1, 0),
                    VK_RIGHT => (1, 0),
                    VK_UP => (0, -1),
                    _ => (0, 1),
                };
                let b = self.layout.bounds;
                self.change_area(self.selection.shifted(dx, dy, b.w, b.h));
            }
            Input::Key(k, ctrl) if self.drag.is_none() => result = self.action(Action::key(k, ctrl)),
            Input::Key(k, _) if k == VK_ESCAPE.0 => return Action::Close(true),
            Input::Wheel(delta, _, _) if self.drag.is_none() && !self.selection.valid() && self.snap_levels > 1 => {
                if delta > 0 {
                    self.snap_depth = (self.snap_depth + 1).min(self.snap_levels - 1);
                } else if delta < 0 {
                    self.snap_depth = self.snap_depth.saturating_sub(1);
                }
                if let Some(p) = self.snap_cursor {
                    if !self.update_snap(p) {
                        return Action::None;
                    }
                }
            }
            Input::Wheel(delta, _, _) if self.drag.is_none() && self.selection.valid() && delta != 0 => {
                let step = if delta > 0 { 1 } else { -1 };
                match self.tool {
                    Tool::Rect | Tool::Arrow | Tool::Brush => {
                        self.brush_width = (self.brush_width + step as f32).clamp(2.0, 16.0);
                        self.hint = self.tool_hint();
                    }
                    Tool::Highlight => {
                        self.highlight_width = (self.highlight_width + step as f32 * 2.0).clamp(8.0, 48.0);
                        self.hint = self.tool_hint();
                    }
                    Tool::Number => {
                        self.text_size = (self.text_size + step as f32 * 2.0).clamp(12.0, 48.0);
                        self.hint = self.tool_hint();
                    }
                    Tool::Mosaic => {
                        self.mosaic_block = (self.mosaic_block + step * 2).clamp(6, 28);
                        self.hint = self.tool_hint();
                    }
                    Tool::Text => {
                        self.text_size = (self.text_size + step as f32 * 2.0).clamp(12.0, 48.0);
                        if let Some(d) = &mut self.typing {
                            d.size = self.text_size;
                        }
                        self.hint = self.tool_hint();
                    }
                    Tool::Select | Tool::Redact => return Action::None,
                }
            }
            Input::Key(_, _) | Input::Wheel(_, _, _) => return Action::None,
        }
        if result == Action::None {
            self.paint()
        }
        result
    }
}

fn polyline_bounds(points: &[Point]) -> Option<(i32, i32, i32, i32)> {
    let first = *points.first()?;
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (first.0, first.0, first.1, first.1);
    for &(x, y) in &points[1..] {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    Some((min_x, max_x, min_y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_do_not_steal_plain_x_or_confuse_copy_and_pin() {
        for (key, ctrl, expect) in [
            (VK_L, false, Action::Scroll),
            (VK_X, true, Action::Pin),
            (VK_X, false, Action::None),
            (VK_C, true, Action::Copy),
            (VK_C, false, Action::Color),
            (VK_F3, false, Action::Pin),
            (VK_A, true, Action::All),
            (VK_A, false, Action::Pick(Tool::Arrow)),
            (VK_P, false, Action::Pick(Tool::Brush)),
            (VK_H, false, Action::Pick(Tool::Highlight)),
            (VK_N, false, Action::Pick(Tool::Number)),
            (VK_T, false, Action::Pick(Tool::Text)),
            (VK_M, false, Action::Pick(Tool::Mosaic)),
            (VK_O, false, Action::Ocr),
        ] {
            assert_eq!(Action::key(key.0, ctrl), expect);
        }
    }
    #[test]
    fn toolbar_uses_the_same_fractional_edges_for_paint_and_hit_testing() {
        assert!(width() <= 640);
        for w in [260, 317, 420, 483, 538, 622, 631, 850] {
            let bar = Area { x: 135, y: 40, w, h: 48 };
            for (act, _, r) in bar.buttons() {
                assert!(r.w > 0, "button {act:?} collapsed at width {w}");
                for x in r.x..r.x + r.w {
                    assert_eq!(bar.button((x, 40)), Some(act));
                    assert_eq!(bar.button((x, 88)), None);
                }
            }
        }
    }
    #[test]
    fn all_handles_keep_the_opposite_edge_and_stay_on_screen() {
        let a = Area { x: 15, y: 12, w: 100, h: 90 };
        let b = Area { x: -1600, y: 0, w: 1920, h: 1080 };
        for (i, j, _) in a.handles() {
            for p in [(-500, -500), (5000, 5000)] {
                let r = a.resize(p, i, j, b);
                assert!(r.valid() && r.x >= 0 && r.y >= 0 && r.x + r.w <= b.w && r.y + r.h <= b.h);
                if i >= 0 {
                    assert_eq!(r.x, a.x)
                }
                if j >= 0 {
                    assert_eq!(r.y, a.y)
                }
                if i <= 0 {
                    assert_eq!(r.x + r.w, a.x + a.w)
                }
                if j <= 0 {
                    assert_eq!(r.y + r.h, a.y + a.h)
                }
            }
        }
    }

    const REDACT: [u8; 4] = [0x12, 0x0d, 0x0b, 0xff];

    fn editor(outputs: Vec<Monitor>) -> windows::core::Result<Editor> {
        let layout = Layout::new(outputs).unwrap();
        let (w, h) = (layout.bounds.w as usize, layout.bounds.h as usize);
        let mut bgra = [0, 0, 0, 255].repeat(w * h);
        for (idx, m) in layout.outputs.iter().enumerate() {
            let r = layout.local(m);
            for y in 0..r.h {
                for x in 0..r.w {
                    let i = (((r.y + y) as usize) * w + (r.x + x) as usize) * 4;
                    // Keep monitor channels in 40..240 so black gaps, redaction, coral ink, and white borders never collide.
                    bgra[i..i + 4].copy_from_slice(&[
                        (40 + (idx as u32 * 53 + x as u32 * 7 + y as u32 * 3) % 200) as u8,
                        (40 + (x as u32 * 5 + y as u32 * 11) % 200) as u8,
                        (40 + (idx as u32 * 29 + y as u32 * 13) % 200) as u8,
                        255,
                    ]);
                }
            }
        }
        let window = Window::new(layout.bounds, false)?;
        Editor::new(window, layout, FrozenFrame(Pixels { w: w as u32, h: h as u32, bgra }), 0, crate::test_gfx()?)
    }

    fn pixel(p: &Pixels, x: i32, y: i32) -> [u8; 4] {
        let i = ((y as usize) * (p.w as usize) + (x as usize)) * 4;
        p.bgra[i..i + 4].try_into().unwrap()
    }

    fn button_center(bar: Area, target: Action) -> Point {
        let (_, _, r) = bar.buttons().find(|(act, _, _)| *act == target).unwrap();
        (r.x + r.w / 2, r.y + r.h / 2)
    }

    fn contained_in(inner: Area, outer: Area) -> bool {
        inner.x >= outer.x && inner.y >= outer.y && inner.x + inner.w <= outer.x + outer.w && inner.y + inner.h <= outer.y + outer.h
    }

    fn gapped_pair() -> Vec<Monitor> {
        vec![
            Monitor { id: 1, name: "right".into(), x: 0, y: 0, w: 120, h: 90, scale: 1., primary: true },
            Monitor { id: 2, name: "left".into(), x: -140, y: -20, w: 120, h: 90, scale: 1.5, primary: false },
        ]
    }

    fn single_screen() -> Vec<Monitor> {
        vec![Monitor { id: 1, name: "main".into(), x: 0, y: 0, w: 640, h: 360, scale: 1., primary: true }]
    }

    #[test]
    fn undo_redo_redaction_restores_exact_pixels_and_clears_stale_redo() -> windows::core::Result<()> {
        let mut ed = editor(gapped_pair())?;
        // Crosses left monitor (cols 0..20), 20px gap (cols 20..40), and right monitor (cols 40..60).
        ed.selection = Area { x: 100, y: 20, w: 60, h: 40 };
        let orig = ed.finish().unwrap().0;
        assert_eq!(pixel(&orig, 30, 10), [0, 0, 0, 255]);
        assert_ne!(pixel(&orig, 5, 10), [0, 0, 0, 255]);
        assert_ne!(pixel(&orig, 45, 10), [0, 0, 0, 255]);

        // Redact #1: reverse drag extending past the top-left of the selection must clamp to (0, 0)..=(25, 15).
        assert_eq!(ed.input(Input::Key(VK_D.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Redact);
        assert_eq!(ed.input(Input::Down((125, 35))), Action::None);
        assert_eq!(ed.input(Input::Move((80, 10))), Action::None);
        assert_eq!(ed.input(Input::Up((80, 10))), Action::None);
        let after_redact1 = ed.finish().unwrap().0;
        for y in 0..40 {
            for x in 0..60 {
                let expect = if x <= 25 && y <= 15 { REDACT } else { pixel(&orig, x, y) };
                assert_eq!(pixel(&after_redact1, x, y), expect, "redact1 mismatch at ({x}, {y})");
            }
        }

        // Rect #2 overlapping Redact #1, gap, and right monitor.
        assert_eq!(ed.input(Input::Key(VK_R.0, false)), Action::None);
        assert_eq!(ed.input(Input::Down((110, 25))), Action::None);
        assert_eq!(ed.input(Input::Move((148, 45))), Action::None);
        assert_eq!(ed.input(Input::Up((148, 45))), Action::None);
        let after_rect2 = ed.finish().unwrap().0;
        assert_ne!(after_rect2.bgra, after_redact1.bgra);

        // Redact #3 overwriting part of Rect #2 must leave zero coral/white bleed inside its box.
        assert_eq!(ed.input(Input::Key(VK_D.0, false)), Action::None);
        assert_eq!(ed.input(Input::Down((130, 28))), Action::None);
        assert_eq!(ed.input(Input::Move((152, 42))), Action::None);
        assert_eq!(ed.input(Input::Up((152, 42))), Action::None);
        let after_redact3 = ed.finish().unwrap().0;
        for y in 8..=22 {
            for x in 30..=52 {
                assert_eq!(pixel(&after_redact3, x, y), REDACT, "redact3 leaked at ({x}, {y})");
            }
        }

        // Step-by-step Undo must rebuild exact snapshots with no halo residue.
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(ed.finish().unwrap().0.bgra, after_rect2.bgra);
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(ed.finish().unwrap().0.bgra, after_redact1.bgra);
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert!(ed.marks.is_empty() && ed.flat.is_none());
        assert_eq!(ed.finish().unwrap().0.bgra, orig.bgra);

        // Redo restores Redact #1 exactly.
        assert_eq!(ed.input(Input::Key(VK_Y.0, true)), Action::None);
        assert_eq!(ed.finish().unwrap().0.bgra, after_redact1.bgra);
        assert_eq!(ed.redo.len(), 2);

        // Single-pixel click without drag is a no-op for Rect and Arrow (must keep redo stack intact),
        // but commits a 1x1 redaction and clears redo for Redact.
        for key in [VK_R, VK_A] {
            assert_eq!(ed.input(Input::Key(key.0, false)), Action::None);
            assert_eq!(ed.input(Input::Down((145, 35))), Action::None);
            assert_eq!(ed.input(Input::Up((145, 35))), Action::None);
            assert_eq!((ed.marks.len(), ed.redo.len()), (1, 2));
        }
        assert_eq!(ed.input(Input::Key(VK_D.0, false)), Action::None);
        assert_eq!(ed.input(Input::Down((145, 35))), Action::None);
        assert_eq!(ed.input(Input::Up((145, 35))), Action::None);
        assert_eq!((ed.marks.len(), ed.redo.len()), (2, 0));
        let with_dot = ed.finish().unwrap().0;
        assert_eq!(pixel(&with_dot, 45, 15), REDACT);
        assert_eq!(pixel(&with_dot, 44, 15), pixel(&orig, 44, 15));
        assert_eq!(pixel(&with_dot, 46, 15), pixel(&orig, 46, 15));
        assert_eq!(ed.input(Input::Key(VK_Y.0, true)), Action::None);
        assert_eq!(ed.finish().unwrap().0.bgra, with_dot.bgra);

        // After undoing all marks, shifting the selection must invalidate stale redo entries.
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert!(ed.marks.is_empty() && ed.redo.len() == 2);
        assert_eq!(ed.input(Input::Key(VK_RIGHT.0, false)), Action::None);
        assert_eq!(ed.selection, Area { x: 101, y: 20, w: 60, h: 40 });
        assert!(ed.redo.is_empty());
        assert_eq!(ed.input(Input::Key(VK_Y.0, true)), Action::None);
        assert!(ed.marks.is_empty());
        assert_eq!(ed.finish().unwrap().0.bgra, ed.frame.crop(ed.selection).unwrap().0.bgra);
        Ok(())
    }

    #[test]
    fn smart_snap_click_selects_control_wheel_cycles_levels_and_drag_overrides() -> windows::core::Result<()> {
        let mut ed = editor(single_screen())?;
        ed.snap_targets = vec![snap::WindowTarget {
            hwnd: 7,
            frame: snap::SnapRect { x: 40, y: 40, w: 400, h: 260 },
            title: "Editor".into(),
            app: "Code".into(),
            controls: vec![snap::SnapRect { x: 60, y: 80, w: 140, h: 48 }],
        }];

        // Hover over button snaps to tightest control first.
        assert_eq!(ed.input(Input::Move((100, 100))), Action::None);
        assert_eq!(ed.snap_hover, Some(Area { x: 60, y: 80, w: 140, h: 48 }));

        // Wheel up steps to parent window frame; wheel down returns to button.
        assert_eq!(ed.input(Input::Wheel(120, (100, 100), false)), Action::None);
        assert_eq!(ed.snap_hover, Some(Area { x: 40, y: 40, w: 400, h: 260 }));
        assert_eq!(ed.input(Input::Wheel(-120, (100, 100), false)), Action::None);
        assert_eq!(ed.snap_hover, Some(Area { x: 60, y: 80, w: 140, h: 48 }));

        // Single click locks the snapped region immediately.
        assert_eq!(ed.input(Input::Down((100, 100))), Action::None);
        assert_eq!(ed.input(Input::Up((101, 101))), Action::None);
        assert_eq!(ed.selection, Area { x: 60, y: 80, w: 140, h: 48 });
        assert_eq!(ed.source_label().as_deref(), Some("Code · Editor"));

        // Dragging past threshold overrides snap with freeform selection.
        let mut ed2 = editor(single_screen())?;
        ed2.snap_targets = ed.snap_targets.clone();
        assert_eq!(ed2.input(Input::Move((100, 100))), Action::None);
        assert_eq!(ed2.input(Input::Down((100, 100))), Action::None);
        assert_eq!(ed2.input(Input::Move((220, 180))), Action::None);
        assert_eq!(ed2.input(Input::Up((220, 180))), Action::None);
        assert_eq!(ed2.selection, Area { x: 100, y: 100, w: 120, h: 80 });
        Ok(())
    }

    #[test]
    fn brush_mosaic_and_text_annotations_commit_undo_and_trigger_ocr() -> windows::core::Result<()> {
        let mut ed = editor(single_screen())?;
        ed.selection = Area { x: 40, y: 40, w: 220, h: 140 };
        let orig = ed.finish().unwrap().0;

        // Brush stroke
        assert_eq!(ed.input(Input::Key(VK_P.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Brush);
        assert_eq!(ed.input(Input::Down((60, 60))), Action::None);
        assert_eq!(ed.input(Input::Move((120, 90))), Action::None);
        assert!(ed.preview().is_some());
        assert_eq!(ed.input(Input::Up((120, 90))), Action::None);
        assert_eq!(ed.marks.len(), 1);

        // Mosaic stroke
        assert_eq!(ed.input(Input::Key(VK_M.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Mosaic);
        assert_eq!(ed.input(Input::Down((150, 70))), Action::None);
        assert_eq!(ed.input(Input::Move((190, 100))), Action::None);
        assert!(ed.preview().is_some());
        assert_eq!(ed.input(Input::Up((190, 100))), Action::None);
        assert_eq!(ed.marks.len(), 2);

        // Text annotation with IME + Enter commit (must not hijack 'r'/'o' shortcuts while typing)
        assert_eq!(ed.input(Input::Key(VK_T.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Text);
        assert_eq!(ed.input(Input::Down((60, 110))), Action::None);
        assert!(ed.typing.is_some());
        assert_eq!(ed.input(Input::Char('O')), Action::None);
        assert_eq!(ed.input(Input::Ime(crate::win::Ime::Commit("笔记".into()))), Action::None);
        assert_eq!(ed.input(Input::Key(VK_O.0, false)), Action::None); // ignored as shortcut while typing
        assert_eq!(ed.input(Input::Key(VK_RETURN.0, false)), Action::None);
        assert!(ed.typing.is_none());
        assert_eq!(ed.marks.len(), 3);
        let painted = ed.finish().unwrap().0;
        assert_ne!(painted.bgra, orig.bgra);

        // OCR shortcut works after typing finishes
        assert_eq!(ed.input(Input::Key(VK_O.0, false)), Action::Ocr);

        // Undoing all 3 restores exact pixels
        for _ in 0..3 {
            assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        }
        assert_eq!(ed.finish().unwrap().0.bgra, orig.bgra);
        Ok(())
    }

    #[test]
    fn gap_only_selection_explains_rejection_and_recovers_after_moving() -> windows::core::Result<()> {
        let mut ed = editor(gapped_pair())?;
        ed.selection = Area { x: 124, y: 20, w: 16, h: 30 };
        let bar = ed.toolbar();
        for e in [
            Input::Double((130, 30)),
            Input::Key(VK_RETURN.0, false),
            Input::Key(VK_C.0, true),
            Input::Key(VK_X.0, true),
            Input::Key(VK_F3.0, false),
            Input::Key(VK_O.0, false),
            Input::Down(button_center(bar, Action::Copy)),
            Input::Down(button_center(bar, Action::Pin)),
            Input::Down(button_center(bar, Action::Ocr)),
        ] {
            ed.error = None;
            assert_eq!(ed.input(e), Action::None);
            assert!(ed.error.is_some());
            assert!(ed.finish().is_none());
        }
        assert_eq!(ed.input(Input::Key(VK_RIGHT.0, false)), Action::None);
        assert!(ed.error.is_none());
        assert_eq!(ed.input(Input::Key(VK_RETURN.0, false)), Action::Copy);
        assert_eq!(ed.input(Input::Key(VK_X.0, true)), Action::Pin);
        assert_eq!(ed.input(Input::Key(VK_O.0, false)), Action::Ocr);
        assert!(ed.finish().is_some());
        Ok(())
    }

    #[test]
    fn export_boundaries_block_pure_gap_active_drag_and_invalid_selections() -> windows::core::Result<()> {
        let mut ed = editor(gapped_pair())?;

        // A selection lying purely in the gap between outputs must never export, even after adding a mark.
        ed.selection = Area { x: 122, y: 20, w: 16, h: 30 };
        assert!(ed.selection.valid());
        assert!(ed.finish().is_none());
        ed.append(Mark::Redact { a: (0, 0), b: (10, 10) });
        assert_eq!(ed.marks.len(), 1);
        assert!(ed.finish().is_none());
        ed.undo();

        // Overlapping a real output by even 1 column exports exact gap black + monitor pixels.
        ed.change_area(Area { x: 130, y: 20, w: 11, h: 10 });
        let edge_crop = ed.finish().unwrap().0;
        assert_eq!((edge_crop.w, edge_crop.h), (11, 10));
        for y in 0..10 {
            for x in 0..10 {
                assert_eq!(pixel(&edge_crop, x, y), [0, 0, 0, 255]);
            }
            assert_eq!(pixel(&edge_crop, 10, y), pixel(&ed.frame.0, 140, 20 + y));
            assert_ne!(pixel(&edge_crop, 10, y), [0, 0, 0, 255]);
        }

        // Empty and 1px-thin selections cannot export.
        for bad in [Area::default(), Area { x: 10, y: 10, w: 1, h: 20 }, Area { x: 10, y: 10, w: 20, h: 1 }] {
            ed.change_area(bad);
            assert!(ed.finish().is_none());
        }

        // Active drags of every kind block export and commit shortcuts; Lost closes only while dragging.
        ed.change_area(Area { x: 10, y: 10, w: 60, h: 50 });
        let drags = [Drag::Select((10, 10)), Drag::Move((20, 20), ed.selection), Drag::Resize(ed.selection, 1, 1), Drag::Stroke(Mark::Redact { a: (2, 2), b: (8, 8) })];
        for drag in drags {
            ed.drag = Some(drag);
            assert!(ed.finish().is_none());
            for (k, ctrl) in [(VK_C, true), (VK_RETURN, false), (VK_X, true), (VK_F3, false)] {
                assert_eq!(ed.input(Input::Key(k.0, ctrl)), Action::None);
            }
            assert_eq!(ed.input(Input::Lost), Action::Close(true));
        }
        ed.tool = Tool::Redact;
        ed.drag = Some(Drag::Stroke(Mark::Redact { a: (2, 2), b: (8, 8) }));
        assert_eq!(ed.input(Input::Key(VK_ESCAPE.0, false)), Action::Close(true));
        ed.drag = None;
        assert_eq!(ed.input(Input::Lost), Action::None);
        assert_eq!(ed.input(Input::Interrupted), Action::Close(false));

        // Selection movement/resizing is locked while annotations exist, and annotations cap at 64.
        let mut single = editor(single_screen())?;
        single.selection = Area { x: 40, y: 40, w: 120, h: 80 };
        single.tool = Tool::Redact;
        assert_eq!(single.input(Input::Down((300, 80))), Action::None);
        assert!(single.drag.is_none() && single.marks.is_empty());

        single.append(Mark::Redact { a: (2, 2), b: (6, 6) });
        single.tool = Tool::Select;
        for pt in [(80, 80), (40, 40)] {
            assert_eq!(single.input(Input::Down(pt)), Action::None);
            assert!(single.drag.is_none());
            assert_eq!(single.error, Some("请先撤销标注再调整选区"));
            assert_eq!(single.selection, Area { x: 40, y: 40, w: 120, h: 80 });
        }
        assert_eq!(single.input(Input::Key(VK_RIGHT.0, false)), Action::None);
        assert_eq!(single.input(Input::Key(VK_A.0, true)), Action::None);
        assert_eq!(single.selection, Area { x: 40, y: 40, w: 120, h: 80 });

        single.tool = Tool::Redact;
        for i in 1..64 {
            single.append(Mark::Redact { a: (i % 50, 10), b: (i % 50, 10) });
        }
        assert_eq!(single.marks.len(), 64);
        assert_eq!(single.input(Input::Down((80, 80))), Action::None);
        assert!(single.drag.is_none());
        assert_eq!(single.error, Some("已达 64 条标注上限"));
        assert_eq!(single.marks.len(), 64);
        Ok(())
    }

    #[test]
    fn toolbar_cannot_accidentally_commit_via_padding_double_click_drag_release_or_invalid_selection() -> windows::core::Result<()> {
        let mut ed = editor(single_screen())?;

        // Before a valid selection exists, clicking where the top hint/toolbar sits must not commit.
        let hint = ed.toolbar();
        let hint_right = (hint.x + hint.w - 30, hint.y + 20);
        assert_eq!(ed.input(Input::Down(hint_right)), Action::None);
        assert_eq!(ed.input(Input::Up(hint_right)), Action::None);
        assert!(!ed.selection.valid());
        for (k, ctrl) in [(VK_RETURN, false), (VK_C, true), (VK_X, true), (VK_F3, false)] {
            assert_eq!(ed.input(Input::Key(k.0, ctrl)), Action::None);
        }

        // Full-screen selection forces the toolbar inside the selection bounds.
        let full = Area { x: 0, y: 0, w: 640, h: 360 };
        ed.change_area(full);
        let bar = ed.toolbar();
        assert!(contained_in(bar, full));

        // Clicking or double-clicking toolbar padding must not start a drag, move selection, or commit.
        for pad_pt in [(bar.x + 1, bar.y + 20), (bar.x + bar.w - 1, bar.y + 20)] {
            assert!(bar.contains(pad_pt) && bar.button(pad_pt).is_none());
            assert_eq!(ed.input(Input::Down(pad_pt)), Action::None);
            assert!(ed.drag.is_none() && ed.selection == full);
            assert_eq!(ed.input(Input::Double(pad_pt)), Action::None);
        }

        // Double-clicking any toolbar button (even while overlapping the selection) must never trigger double-click Copy.
        for (act, _, _) in bar.buttons() {
            assert_eq!(ed.input(Input::Double(button_center(bar, act))), Action::None);
        }

        // Clicking disabled Undo/Redo buttons is a safe no-op.
        for act in [Action::Undo, Action::Redo] {
            assert_eq!(ed.input(Input::Down(button_center(bar, act))), Action::None);
            assert!(ed.drag.is_none());
        }

        // Switching to annotation tools via toolbar must not commit, and double-clicking inside the selection
        // while an annotation tool is active must not commit either.
        for tool in [Tool::Rect, Tool::Arrow, Tool::Brush, Tool::Highlight, Tool::Number, Tool::Text, Tool::Mosaic, Tool::Redact] {
            assert_eq!(ed.input(Input::Down(button_center(bar, Action::Pick(tool)))), Action::None);
            assert_eq!(ed.tool, tool);
            assert_eq!(ed.input(Input::Double((50, 50))), Action::None);
        }

        // Toolbar Cancel closes immediately even when an annotation tool is active.
        assert_eq!(ed.input(Input::Down(button_center(bar, Action::Close(true)))), Action::Close(true));

        // Back in Select tool, double-clicking inside the selection outside the toolbar commits Copy.
        assert_eq!(ed.input(Input::Down(button_center(bar, Action::Pick(Tool::Select)))), Action::None);
        assert_eq!(ed.input(Input::Double((50, 50))), Action::Copy);

        // Releasing a selection drag directly over Copy, Pin, or Close buttons must finish the drag without clicking the button.
        for act in [Action::Copy, Action::Pin, Action::Close(true)] {
            ed.change_area(Area { x: 40, y: 40, w: 200, h: 120 });
            let target = button_center(ed.toolbar(), act);
            assert_eq!(ed.input(Input::Down((10, 10))), Action::None);
            assert!(ed.drag.is_some());
            assert_eq!(ed.input(Input::Move(target)), Action::None);
            assert_eq!(ed.input(Input::Up(target)), Action::None);
            assert!(ed.drag.is_none());
        }

        // Releasing an annotation stroke directly over the Copy button inside a full-screen selection commits only the stroke.
        ed.change_area(full);
        ed.tool = Tool::Rect;
        let copy_pt = button_center(ed.toolbar(), Action::Copy);
        assert_eq!(ed.input(Input::Down((40, 40))), Action::None);
        assert_eq!(ed.input(Input::Up(copy_pt)), Action::None);
        assert!(ed.drag.is_none());
        assert_eq!(ed.marks.len(), 1);
        Ok(())
    }

    #[test]
    fn toolbar_stays_inside_dominant_output_across_mixed_dpi_and_gap() -> windows::core::Result<()> {
        let m0 = Monitor { id: 1, name: "m0".into(), x: 0, y: 0, w: 640, h: 260, scale: 1., primary: true };
        let m1 = Monitor { id: 2, name: "m1".into(), x: -460, y: -40, w: 420, h: 220, scale: 1.5, primary: false };
        let mut ed = editor(vec![m0.clone(), m1.clone()])?;
        let (r0, r1) = (ed.layout.local(&m0), ed.layout.local(&m1));
        let gap = Area { x: 420, y: 0, w: 40, h: 300 };

        // No selection: centered at top of the primary output.
        let idle = ed.toolbar();
        assert!(contained_in(idle, r0));
        assert_eq!(idle.w, width());

        // Below selection when room exists beneath it.
        ed.selection = Area { x: 500, y: 60, w: 120, h: 80 };
        let below = ed.toolbar();
        assert!(contained_in(below, r0));
        assert!(below.y >= ed.selection.y + ed.selection.h);

        // Above selection when room below is exhausted.
        ed.selection = Area { x: 500, y: 200, w: 120, h: 90 };
        let above = ed.toolbar();
        assert!(contained_in(above, r0));
        assert!(above.y + above.h <= ed.selection.y);

        // Inside bottom of screen when full-screen selection leaves room neither below nor above.
        ed.selection = r0;
        let inside = ed.toolbar();
        assert!(contained_in(inside, r0));
        assert_eq!(inside.y, r0.y + r0.h - 14 - 46);

        // Cross-screen selection dominated by the narrower HiDPI left monitor clamps to m1 and never straddles the gap.
        ed.selection = Area { x: 300, y: 50, w: 200, h: 100 };
        assert_eq!(ed.scale(), 1.5);
        let left_bar = ed.toolbar();
        assert!(contained_in(left_bar, r1));
        assert_eq!(left_bar.w, r1.w);
        assert_eq!(left_bar.overlap(gap), 0);
        assert_eq!(left_bar.overlap(r0), 0);

        // Pure-gap selection falls back to the initial output.
        ed.selection = Area { x: 425, y: 60, w: 30, h: 40 };
        assert!(contained_in(ed.toolbar(), r0));
        Ok(())
    }

    #[test]
    fn double_click_on_one_pixel_invalid_selection_must_not_commit() -> windows::core::Result<()> {
        let mut ed = editor(single_screen())?;
        assert_eq!(ed.input(Input::Down((20, 120))), Action::None);
        assert_eq!(ed.input(Input::Move((21, 180))), Action::None);
        assert_eq!(ed.input(Input::Up((21, 180))), Action::None);
        assert_eq!(ed.selection, Area { x: 20, y: 120, w: 1, h: 60 });
        assert!(!ed.selection.valid());
        assert!(ed.finish().is_none());
        assert_eq!(ed.input(Input::Key(VK_RETURN.0, false)), Action::None);
        assert_eq!(ed.input(Input::Key(VK_C.0, true)), Action::None);
        assert_eq!(ed.input(Input::Key(VK_X.0, true)), Action::None);
        assert_eq!(ed.input(Input::Double((20, 150))), Action::None);
        Ok(())
    }

    #[test]
    fn numbered_dots_keep_exact_sequence_across_undo_redo_and_match_preview() -> windows::core::Result<()> {
        let mut ed = editor(single_screen())?;
        ed.selection = Area { x: 40, y: 40, w: 260, h: 160 };
        let orig = ed.finish().unwrap().0;

        assert_eq!(ed.input(Input::Key(VK_N.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Number);
        assert_eq!(ed.next_number(), 1);

        // Stamp #1 with drag fine-tuning and verify live preview matches committed buffer bit-for-bit.
        assert_eq!(ed.input(Input::Down((80, 80))), Action::None);
        assert_eq!(ed.input(Input::Move((90, 90))), Action::None);
        let (r1, tile1) = ed.preview().unwrap();
        assert_eq!(ed.input(Input::Up((90, 90))), Action::None);
        let after1 = ed.finish().unwrap().0;
        assert_eq!(FrozenFrame::region(&after1, Area { x: r1.x - ed.selection.x, y: r1.y - ed.selection.y, ..r1 }), Some(tile1));
        assert_eq!(ed.next_number(), 2);

        // Stamp #2 and #3.
        for pt in [(150, 90), (210, 90)] {
            assert_eq!(ed.input(Input::Down(pt)), Action::None);
            assert_eq!(ed.input(Input::Up(pt)), Action::None);
        }
        let nums = |e: &Editor| -> Vec<u32> {
            e.marks
                .iter()
                .filter_map(|m| match m {
                    Mark::Number { num, .. } => Some(*num),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(nums(&ed), vec![1, 2, 3]);
        assert_eq!(ed.next_number(), 4);

        // Undo #3 -> next must be 3; Undo #2 -> next must be 2; Redo -> #2 restored and next is 3.
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(nums(&ed), vec![1, 2]);
        assert_eq!(ed.next_number(), 3);
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(nums(&ed), vec![1]);
        assert_eq!(ed.next_number(), 2);
        assert_eq!(ed.input(Input::Key(VK_Y.0, true)), Action::None);
        assert_eq!(nums(&ed), vec![1, 2]);
        assert_eq!(ed.next_number(), 3);

        // Undo #2 then stamp a fresh dot -> must receive #2 and clear stale redo (#3).
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(ed.input(Input::Down((170, 120))), Action::None);
        assert_eq!(ed.input(Input::Up((170, 120))), Action::None);
        assert_eq!(nums(&ed), vec![1, 2]);
        assert!(ed.redo.is_empty());

        // Undoing everything restores #1 as next and exact original pixels.
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(ed.input(Input::Key(VK_Z.0, true)), Action::None);
        assert_eq!(ed.next_number(), 1);
        assert_eq!(ed.finish().unwrap().0.bgra, orig.bgra);
        Ok(())
    }

    #[test]
    fn color_cycling_wheel_thickness_and_highlighter_keep_old_marks_independent_and_preserve_redaction() -> windows::core::Result<()> {
        let mut ed = editor(single_screen())?;
        ed.selection = Area { x: 40, y: 40, w: 260, h: 160 };

        // Color cycling via C and toolbar button wraps cleanly across all palette entries.
        assert_eq!(ed.ink_color, 0);
        let bar = ed.toolbar();
        for expected in 1..ink::PALETTE.len() {
            assert_eq!(ed.input(Input::Key(VK_C.0, false)), Action::None);
            assert_eq!(ed.ink_color, expected);
        }
        assert_eq!(ed.input(Input::Down(button_center(bar, Action::Color))), Action::None);
        assert_eq!(ed.ink_color, 0);

        // Draw Rect #1 in color 0, default width; then switch to color 2 and thicker width for Rect #2.
        assert_eq!(ed.input(Input::Key(VK_R.0, false)), Action::None);
        let w0 = ed.brush_width;
        assert_eq!(ed.input(Input::Down((60, 60))), Action::None);
        assert_eq!(ed.input(Input::Move((110, 100))), Action::None);
        assert_eq!(ed.input(Input::Up((110, 100))), Action::None);

        assert_eq!(ed.input(Input::Key(VK_C.0, false)), Action::None);
        assert_eq!(ed.input(Input::Key(VK_C.0, false)), Action::None);
        assert_eq!(ed.ink_color, 2);
        assert_eq!(ed.input(Input::Wheel(360, (120, 100), false)), Action::None);
        assert_eq!(ed.input(Input::Wheel(360, (120, 100), false)), Action::None);
        assert!(ed.brush_width > w0);
        assert_eq!(ed.input(Input::Down((130, 60))), Action::None);
        assert_eq!(ed.input(Input::Move((180, 100))), Action::None);
        assert_eq!(ed.input(Input::Up((180, 100))), Action::None);

        // Old mark retains its own color (0) and width (w0), independent of new mark (color 2, wider).
        assert_eq!(ed.marks[0], Mark::Rect { a: (20, 20), b: (70, 60), scale: 1.0, width: w0, color: 0 });
        assert_eq!(ed.marks[1], Mark::Rect { a: (90, 20), b: (140, 60), scale: 1.0, width: ed.brush_width, color: 2 });
        let img = ed.finish().unwrap().0;
        assert_eq!(pixel(&img, 45, 20), ink::swatch(0).bgra);
        assert_eq!(pixel(&img, 115, 20), ink::swatch(2).bgra);

        // Switch to Highlighter (H), adjust width by wheel, verify preview == committed,
        // and verify redaction over highlighter / highlighter over redaction never restores original pixels.
        assert_eq!(ed.input(Input::Key(VK_H.0, false)), Action::None);
        assert_eq!(ed.tool, Tool::Highlight);
        let hw0 = ed.highlight_width;
        assert_eq!(ed.input(Input::Wheel(120, (100, 100), false)), Action::None);
        assert!(ed.highlight_width > hw0);
        assert_eq!(ed.input(Input::Down((60, 130))), Action::None);
        assert_eq!(ed.input(Input::Move((220, 130))), Action::None);
        assert_eq!(ed.input(Input::Move((120, 130))), Action::None);
        let (hr, htile) = ed.preview().unwrap();
        assert_eq!(ed.input(Input::Up((120, 130))), Action::None);
        let after_hl = ed.finish().unwrap().0;
        assert_eq!(FrozenFrame::region(&after_hl, Area { x: hr.x - ed.selection.x, y: hr.y - ed.selection.y, ..hr }), Some(htile));

        // Redact over part of the highlight must be solid REDACT with zero leak.
        assert_eq!(ed.input(Input::Key(VK_D.0, false)), Action::None);
        assert_eq!(ed.input(Input::Down((90, 120))), Action::None);
        assert_eq!(ed.input(Input::Move((150, 145))), Action::None);
        assert_eq!(ed.input(Input::Up((150, 145))), Action::None);
        let after_redact = ed.finish().unwrap().0;
        for y in 80..=105 {
            for x in 50..=110 {
                assert_eq!(pixel(&after_redact, x, y), REDACT);
            }
        }

        // Plain 'c' while typing text must insert 'c', never cycle color; Ctrl+C outside typing still copies.
        let saved_color = ed.ink_color;
        assert_eq!(ed.input(Input::Key(VK_T.0, false)), Action::None);
        assert_eq!(ed.input(Input::Down((60, 150))), Action::None);
        assert!(ed.typing.is_some());
        assert_eq!(ed.input(Input::Char('c')), Action::None);
        assert_eq!(ed.input(Input::Key(VK_C.0, false)), Action::None);
        assert_eq!(ed.ink_color, saved_color);
        assert_eq!(ed.typing.as_ref().unwrap().text(), "c");
        assert_eq!(ed.input(Input::Key(VK_RETURN.0, false)), Action::None);
        assert!(ed.typing.is_none());
        assert_eq!(ed.input(Input::Key(VK_C.0, true)), Action::Copy);
        Ok(())
    }
}
