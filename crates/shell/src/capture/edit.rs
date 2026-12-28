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
        let canvas = window.canvas(layout.bounds.w, layout.bounds.h)?;
        let mut shade = frame.0.clone();
        for q in shade.bgra.as_chunks_mut::<4>().0 {
            for c in &mut q[..3] {
                *c = (*c >> 1) + (*c >> 3);
            }
        }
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
    pub(super) fn finish(&self) -> Option<CommittedImage> {
        if self.drag.is_some() || !self.layout.outputs.iter().any(|m| self.selection.overlap(self.layout.local(m)) > 0) {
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
            Action::Copy | Action::Pin if self.selection.valid() => return action,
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
            Input::Double(p) if self.drag.is_none() && self.tool == Tool::Select && self.selection.contains(p) && !self.toolbar().contains(p) => return Action::Copy,
            Input::Move(p) if self.drag.is_some() => self.move_to(p),
            Input::Move(p) if self.selection.valid() => {
                let hover = self.toolbar().button(p);
                if hover == self.hover {
                    return Action::None;
                }
                self.hover = hover;
            }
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
            _ => return Action::None,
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
}
