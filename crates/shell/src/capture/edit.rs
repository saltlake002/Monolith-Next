use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    None,
    Pick(Tool),
    Undo,
    Redo,
    All,
    Close(bool),
    Pin,
    Copy,
}

pub(super) const BUTTONS: [(Action, &str, i32); 9] = [
    (Action::Pick(Tool::Select), "选区", 50),
    (Action::Pick(Tool::Rect), "矩形", 50),
    (Action::Pick(Tool::Arrow), "箭头", 50),
    (Action::Pick(Tool::Redact), "遮盖", 50),
    (Action::Undo, "撤销", 50),
    (Action::Redo, "重做", 50),
    (Action::Close(true), "取消", 50),
    (Action::Pin, "贴图  Ctrl+X", 94),
    (Action::Copy, "复制", 72),
];
const PAD: i32 = 7;
pub(super) fn width() -> i32 {
    BUTTONS.iter().map(|b| b.2).sum::<i32>() + 2 * PAD
}

impl Action {
    fn key(k: u16, ctrl: bool) -> Self {
        match (VIRTUAL_KEY(k), ctrl) {
            (VK_X, true) | (VK_F3, false) => Self::Pin,
            (VK_C, true) | (VK_RETURN, false) => Self::Copy,
            (VK_ESCAPE, _) => Self::Close(true),
            (VK_A, true) => Self::All,
            (VK_Z, true) => Self::Undo,
            (VK_Y, true) => Self::Redo,
            (VK_R, false) => Self::Pick(Tool::Rect),
            (VK_A, false) => Self::Pick(Tool::Arrow),
            (VK_D, false) => Self::Pick(Tool::Redact),
            (VK_V, false) => Self::Pick(Tool::Select),
            _ => Self::None,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub(super) tool: Tool,
    pub(super) a: Point,
    pub(super) b: Point,
    pub(super) scale: f32,
}
impl Mark {
    fn draw(self, p: &mut Pixels) {
        ink::draw(p, self.tool, self.a, self.b, self.scale);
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
        ((p.0 - self.x).clamp(0, self.w - 1), (p.1 - self.y).clamp(0, self.h - 1))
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
        })
    }
    pub(super) fn scale(&self) -> f32 {
        self.layout.screen(self.selection).1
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
    fn change_area(&mut self, a: Area) {
        if self.selection != a {
            self.redo.clear();
            self.flat = None;
            self.selection = a;
            self.error = None;
            self.glass.take();
        }
    }
    pub(super) fn move_to(&mut self, p: Point) {
        let b = self.layout.bounds;
        let a = match self.drag {
            Some(Drag::Select(from)) => Area::between(from, p, b.w, b.h),
            Some(Drag::Move(from, a)) => a.shifted(p.0 - from.0, p.1 - from.1, b.w, b.h),
            Some(Drag::Resize(a, i, j)) => a.resize(p, i, j, b),
            Some(Drag::Stroke(mut mark)) => {
                mark.b = self.selection.relative(p);
                self.drag = Some(Drag::Stroke(mark));
                return;
            }
            None => return,
        };
        self.change_area(a);
    }
    fn begin(&mut self, p: Point) {
        self.error = None;
        let a = self.selection;
        let k = self.scale();
        let drag = if a.valid() && self.tool != Tool::Select {
            if !a.contains(p) {
                return;
            }
            if self.marks.len() >= 64 {
                self.error = Some("已达 64 条标注上限");
                return;
            }
            let q = a.relative(p);
            Drag::Stroke(Mark { tool: self.tool, a: q, b: q, scale: k })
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
            mark.draw(p);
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
    // every mouse move. The guard band includes the arrow head and its halo.
    pub(super) fn preview(&self) -> Option<(Area, Pixels)> {
        let Some(Drag::Stroke(mark)) = self.drag else { return None };
        let pad = (40. * mark.scale).ceil() as i32;
        let a = self.selection;
        let r = Area::between((mark.a.0.min(mark.b.0) - pad, mark.a.1.min(mark.b.1) - pad), (mark.a.0.max(mark.b.0) + pad + 1, mark.a.1.max(mark.b.1) + pad + 1), a.w, a.h);
        let target = Area { x: r.x + a.x, y: r.y + a.y, ..r };
        let mut p = if let Some(base) = &self.flat { FrozenFrame::region(base, r)? } else { FrozenFrame::region(&self.frame.0, target)? };
        ink::draw(&mut p, mark.tool, r.relative(mark.a), r.relative(mark.b), mark.scale);
        Some((target, p))
    }
    fn action(&mut self, action: Action) -> Action {
        self.error = None;
        match action {
            Action::Close(true) if self.tool != Tool::Select => self.tool = Tool::Select,
            Action::Close(_) => return action,
            Action::All if self.marks.is_empty() => self.change_area(self.layout.under_pointer(util::cursor())),
            Action::Undo => self.undo(),
            Action::Redo => {
                if let Some(mark) = self.redo.pop() {
                    self.append(mark)
                }
            }
            Action::Pick(t) if self.selection.valid() => self.tool = t,
            Action::Copy | Action::Pin if self.selection.valid() => {
                if self.overlaps_screen() {
                    return action;
                }
                self.error = Some("请将选区移到屏幕内");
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
            Input::Cancel => return Action::Close(true),
            Input::Lost if self.drag.is_some() => return Action::Close(true),
            Input::Lost => return Action::None,
            Input::Down(p) if self.drag.is_none() => {
                let bar = self.toolbar();
                if self.selection.valid() && bar.contains(p) {
                    if let Some(action) = bar.button(p) {
                        if matches!(action, Action::Close(_)) {
                            return action;
                        }
                        result = self.action(action);
                    }
                } else {
                    self.begin(p)
                }
            }
            Input::Down(_) => return Action::None,
            Input::Double(p) if self.drag.is_none() && self.tool == Tool::Select && self.selection.contains(p) && !self.toolbar().contains(p) => result = self.action(Action::Copy),
            Input::Double(_) => return Action::None,
            Input::Move(p) if self.drag.is_some() => self.move_to(p),
            Input::Move(p) if self.selection.valid() => {
                let hover = self.toolbar().button(p);
                if hover == self.hover {
                    return Action::None;
                }
                self.hover = hover;
            }
            Input::Move(_) => return Action::None,
            Input::Up(p) if self.drag.is_some() => {
                self.move_to(p);
                if let Some(Drag::Stroke(mark)) = self.drag.take() {
                    if mark.a != mark.b || mark.tool == Tool::Redact {
                        self.redo.clear();
                        self.append(mark);
                    }
                }
                window::release(self.window.0);
            }
            Input::Up(_) => return Action::None,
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
            Input::Key(_, _) | Input::Wheel(_, _, _) => return Action::None,
        }
        if result == Action::None {
            self.paint()
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_do_not_steal_plain_x_or_confuse_copy_and_pin() {
        for (key, ctrl, expect) in
            [(VK_X, true, Action::Pin), (VK_X, false, Action::None), (VK_C, true, Action::Copy), (VK_F3, false, Action::Pin), (VK_A, true, Action::All), (VK_A, false, Action::Pick(Tool::Arrow))]
        {
            assert_eq!(Action::key(key.0, ctrl), expect);
        }
    }
    #[test]
    fn toolbar_uses_the_same_fractional_edges_for_paint_and_hit_testing() {
        for w in [317, 420, 483, 525, 631, 850] {
            let bar = Area { x: 135, y: 40, w, h: 48 };
            for (act, _, r) in bar.buttons() {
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
            Input::Down(button_center(bar, Action::Copy)),
            Input::Down(button_center(bar, Action::Pin)),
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
        ed.append(Mark { tool: Tool::Redact, a: (0, 0), b: (10, 10), scale: 1. });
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
        let drags = [Drag::Select((10, 10)), Drag::Move((20, 20), ed.selection), Drag::Resize(ed.selection, 1, 1), Drag::Stroke(Mark { tool: Tool::Redact, a: (2, 2), b: (8, 8), scale: 1.5 })];
        for drag in drags {
            ed.drag = Some(drag);
            assert!(ed.finish().is_none());
            for (k, ctrl) in [(VK_C, true), (VK_RETURN, false), (VK_X, true), (VK_F3, false)] {
                assert_eq!(ed.input(Input::Key(k.0, ctrl)), Action::None);
            }
            assert_eq!(ed.input(Input::Lost), Action::Close(true));
        }
        ed.tool = Tool::Redact;
        ed.drag = Some(Drag::Stroke(Mark { tool: Tool::Redact, a: (2, 2), b: (8, 8), scale: 1.5 }));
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

        single.append(Mark { tool: Tool::Redact, a: (2, 2), b: (6, 6), scale: 1. });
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
            single.append(Mark { tool: Tool::Redact, a: (i % 50, 10), b: (i % 50, 10), scale: 1. });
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
        for tool in [Tool::Rect, Tool::Arrow, Tool::Redact] {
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
        let m0 = Monitor { id: 1, name: "m0".into(), x: 0, y: 0, w: 560, h: 260, scale: 1., primary: true };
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
}
