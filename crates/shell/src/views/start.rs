//! Upper-center floating Spotlight command & search bar: minimal input at rest, crystal results while typing.
use super::chrome::*;
use crate::state::*;
use crate::ui::*;
use smooth_compose::Shape;
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};

const PAD: f32 = 16.0;
pub const ROWS: usize = 7;
const ROW: f32 = 50.0;
/// The card next to the results: its picture, names and button, and a line for everything else that can be done.
const CARD: f32 = 198.0;
const LINE: f32 = 34.0;

fn searching(st: &State) -> bool {
    !st.draft(Field::Search).trim().is_empty()
}

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    if searching(st) {
        let list = (st.results.len().min(ROWS) as f32 * ROW).max(CARD + 3.0 * LINE);
        let list = st.results.iter().take(ROWS).map(|h| CARD + h.more.len() as f32 * LINE).fold(list, f32::max);
        return (780.0f32.min(ctx.w - 24.0), PAD + 48.0 + 12.0 + list + 12.0 + 20.0 + PAD);
    }
    (560.0f32.min(ctx.w - 24.0), (PAD + 48.0 + 10.0 + 18.0 + PAD).min(ctx.h - 24.0))
}

pub fn sub_lenses(st: &State, area: Rect) -> Vec<Shape> {
    if !searching(st) || st.results.is_empty() {
        return Vec::new();
    }
    let mut a = area.inset(PAD, PAD);
    a.cut_top(48.0 + 12.0);
    a.cut_bottom(20.0 + 12.0);
    let side = a.cut_right(a.w * 0.4);
    vec![Shape { rect: side, radius: R_PLATTER }]
}

pub fn draw(ui: &mut Ui) {
    let st = ui.st;
    let mut a = ui.p.area().inset(PAD, PAD);
    let top = a.cut_top(48.0);
    ui.field(top, Field::Search, tr("Type to search apps, files, math or commands"), Some(g::SEARCH), 15.0);
    if searching(st) {
        a.cut_top(12.0);
        return results(ui, a);
    }
    a.cut_top(10.0);
    ltext(ui, tr("Type “timer 10” for a timer, a math expression to calculate, or search apps and files."), a.cut_top(18.0).inset(6.0, 0.0), 11.5, 400, ink_faint());
}

fn results(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let mut foot = a.cut_bottom(20.0);
    for (key, what) in [("Enter", tr("Open")), ("Ctrl + Enter", tr("As administrator")), ("↑ ↓", tr("Choose")), ("Esc", tr("Close"))] {
        let w = ui.p.measure(key, 11.0, 600) + 12.0;
        let k = foot.cut_left(w);
        recessed_well(ui, k, 6.0);
        lcenter(ui, key, k, 11.0, 600, ink_secondary());
        foot.cut_left(7.0);
        let w = ui.p.measure(what, 11.5, 400) + 18.0;
        ltext(ui, what, foot.cut_left(w), 11.5, 400, ink_faint());
    }
    a.cut_bottom(12.0);
    let mut side = a.cut_right(a.w * 0.4);
    a.cut_right(14.0);
    if st.results.is_empty() {
        ui.empty(a, g::SEARCH, tr("Nothing found"), st.draft(Field::Search));
        return;
    }
    for (i, h) in st.results.iter().take(ROWS).enumerate() {
        let r = a.cut_top(ROW);
        let q = r.inset(0.0, 1.5);
        if i == st.selected {
            ui.out.ring = Some((q, 13.0));
        }
        let s = ui.spot(q, &format!("{}. {}", h.title, h.kind), 13.0, Act::Result(i));
        s.role = Role::Radio(i == st.selected);
        s.alt = match (&h.icon, &h.act) {
            (IconRef::Shot(_), Act::Paste(id)) => Act::Open(What::Menu(Menu::Stash(*id))),
            (IconRef::File(p), _) => Act::Open(What::Menu(Menu::File(p.clone()))),
            _ => Act::None,
        };
        let mut r = q.inset(10.0, 0.0);
        ui.picture(&h.icon, r.cut_left(30.0).center(28.0, 28.0));
        r.cut_left(12.0);
        let w = ui.p.measure(h.kind, 11.5, 400) + 4.0;
        lright(ui, h.kind, r.cut_right(w), 11.5, 400, ink_faint());
        r.cut_right(8.0);
        if h.sub.is_empty() {
            ltext(ui, &h.title, r, 13.5, 600, INK_PRIMARY);
        } else {
            ltext(ui, &h.title, rect(r.x, r.y + 5.0, r.w, 20.0), 13.5, 600, INK_PRIMARY);
            ltext(ui, &h.sub, rect(r.x, r.y + 24.0, r.w, 17.0), 11.5, 400, ink_secondary());
        }
    }
    let Some(h) = st.results.get(st.selected) else { return };
    platter(ui, side, R_PLATTER);
    side = side.inset(14.0, 16.0);
    let file = matches!(h.icon, IconRef::File(_) | IconRef::Shot(_));
    let pic = side.cut_top(if file { 76.0 } else { 62.0 });
    match &h.icon {
        IconRef::File(p) | IconRef::Shot(p) => ui.picture(&IconRef::File(format!("preview:{p}")), pic.center(110.0, 72.0)),
        i => ui.picture(i, pic.center(58.0, 58.0)),
    }
    side.cut_top(10.0);
    lcenter(ui, &h.title, side.cut_top(24.0), 16.0, 600, INK_PRIMARY);
    lcenter(ui, if h.sub.is_empty() { h.kind } else { &h.sub }, side.cut_top(20.0), 12.0, 400, ink_secondary());
    side.cut_top(12.0);
    ui.button(side.cut_top(36.0), None, tr("Open"), Kind::Primary, Act::Result(st.selected));
    for (gl, l, act) in &h.more {
        if side.h < LINE {
            break;
        }
        side.cut_top(2.0);
        let mut r = side.cut_top(32.0);
        let bad = *gl == g::DELETE;
        ui.spot(r, l, 10.0, act.clone());
        r.cut_left(10.0);
        licon(ui, *gl, r.cut_left(18.0), 14.0, if bad { c.bad } else { ink_secondary() });
        r.cut_left(10.0);
        ltext(ui, l, r, 13.0, 400, if bad { c.bad } else { INK_PRIMARY });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_idle_is_a_compact_pure_search_bar() -> windows::core::Result<()> {
        let gfx = crate::test_gfx()?;
        let ctx = Ctx { monitor: 1, w: 1920., h: 1080. };
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let st = State::new(Default::default(), look);
        let (w, h) = size(&st, ctx);
        assert_eq!(w, 560.0);
        assert!(h <= 120.0);
        let mut spots = vec![];
        gfx.offscreen(w as u32, h.ceil() as u32, 1., |p| {
            let mut ui = Ui::new(p, &st, ctx);
            draw(&mut ui);
            spots = ui.out.spots;
        })?;
        assert!(spots.iter().any(|s| matches!(s.act, Act::Field(Field::Search))));
        assert!(!spots.iter().any(|s| matches!(s.act, Act::Focus)));
        assert!(spots.iter().all(|s| s.r.right() <= w && s.r.bottom() <= h));
        Ok(())
    }
}
