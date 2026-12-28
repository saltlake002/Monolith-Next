//! Command and search bar: quick actions at rest, live results while typing.
use crate::state::*;
use crate::ui::*;
use smooth_core::config::Island;
use smooth_core::i18n::tr;
use smooth_core::{rect, Rect};

const PAD: f32 = 18.0;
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
        // Enough for any of them, so that it stays as it is while going through the list.
        let list = st.results.iter().take(ROWS).map(|h| CARD + h.more.len() as f32 * LINE).fold(list, f32::max);
        return (800.0f32.min(ctx.w - 24.0), PAD + 48.0 + 12.0 + list + 12.0 + 20.0 + PAD);
    }
    (560.0f32.min(ctx.w - 24.0), (PAD + 48.0 + 12.0 + 22.0 + 6.0 + 36.0 + 8.0 + 36.0 + 12.0 + 20.0 + PAD).min(ctx.h - 24.0))
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    let top = a.cut_top(48.0);
    ui.field(top, Field::Search, tr("Type to search apps, files, math or commands"), Some(g::SEARCH), 15.0);
    a.cut_top(12.0);
    if searching(st) {
        return results(ui, a);
    }
    ui.text(tr("Quick actions"), a.cut_top(22.0).inset(4.0, 0.0), 12.5, 600, c.dim);
    a.cut_top(6.0);
    let focus = match &st.timer {
        Some(t) if t.paused.is_some() => (g::PLAY, tr("Resume"), Act::TimerPause),
        Some(_) => (g::PAUSE, tr("Pause"), Act::TimerPause),
        None => (g::TIMER, tr("Focus"), Act::Focus),
    };
    let first = [(g::PICTURE, tr("Screenshot"), Act::Capture), (g::STASH, tr("Clipboard"), Act::Open(What::Clips)), (g::PICKER, tr("Colour picker"), Act::ColorPicker), focus];
    for (r, (gl, label, act)) in a.cut_top(36.0).columns(4, 8.0).into_iter().zip(first) {
        ui.button(r, Some(gl), label, Kind::Normal, act);
    }
    a.cut_top(8.0);
    let second = [
        (g::CPU, tr("Processor"), Act::Open(What::Widget(Island::Cpu))),
        (g::SCREEN, tr("Case display"), Act::Open(What::Settings(Page::Display))),
        (g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::General))),
    ];
    for (r, (gl, label, act)) in a.cut_top(36.0).columns(3, 8.0).into_iter().zip(second) {
        ui.button(r, Some(gl), label, Kind::Normal, act);
    }
    a.cut_top(12.0);
    ui.text(tr("Type “timer 10” for a timer, a math expression to calculate, or search apps and files."), a.cut_top(20.0).inset(4.0, 0.0), 11.5, 400, c.faint);
}

fn results(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let mut foot = a.cut_bottom(20.0);
    for (key, what) in [("Enter", tr("Open")), ("Ctrl + Enter", tr("As administrator")), ("↑ ↓", tr("Choose")), ("Esc", tr("Close"))] {
        let w = ui.p.measure(key, 11.0, 600) + 12.0;
        let k = foot.cut_left(w);
        ui.p.fill(k, 6.0, c.track);
        ui.center(key, k, 11.0, 600, c.dim);
        foot.cut_left(7.0);
        let w = ui.p.measure(what, 11.5, 400) + 18.0;
        ui.text(what, foot.cut_left(w), 11.5, 400, c.faint);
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
        ui.right(h.kind, r.cut_right(w), 11.5, 400, c.faint);
        r.cut_right(8.0);
        if h.sub.is_empty() {
            ui.text(&h.title, r, 13.5, 600, c.text);
        } else {
            ui.text(&h.title, rect(r.x, r.y + 5.0, r.w, 20.0), 13.5, 600, c.text);
            ui.text(&h.sub, rect(r.x, r.y + 24.0, r.w, 17.0), 11.5, 400, c.dim);
        }
    }
    let Some(h) = st.results.get(st.selected) else { return };
    ui.card(side);
    side = side.inset(14.0, 16.0);
    let file = matches!(h.icon, IconRef::File(_) | IconRef::Shot(_));
    let pic = side.cut_top(if file { 76.0 } else { 62.0 });
    match &h.icon {
        IconRef::File(p) | IconRef::Shot(p) => ui.picture(&IconRef::File(format!("preview:{p}")), pic.center(110.0, 72.0)),
        i => ui.picture(i, pic.center(58.0, 58.0)),
    }
    side.cut_top(10.0);
    ui.center(&h.title, side.cut_top(24.0), 16.0, 600, c.text);
    ui.center(if h.sub.is_empty() { h.kind } else { &h.sub }, side.cut_top(20.0), 12.0, 400, c.dim);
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
        ui.p.icon(*gl, r.cut_left(18.0), 14.0, if bad { c.bad } else { c.dim });
        r.cut_left(10.0);
        ui.text(l, r, 13.0, 400, if bad { c.bad } else { c.text });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spotlight_idle_exposes_search_field_and_monolith_quick_actions() -> windows::core::Result<()> {
        let gfx = crate::test_gfx()?;
        let ctx = Ctx { monitor: 1, w: 1920., h: 1080. };
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let st = State::new(Default::default(), look);
        let (w, h) = size(&st, ctx);
        assert_eq!(w, 560.0);
        let mut spots = vec![];
        gfx.offscreen(w as u32, h.ceil() as u32, 1., |p| {
            let mut ui = Ui::new(p, &st, ctx);
            draw(&mut ui);
            spots = ui.out.spots;
        })?;
        assert!(spots.iter().any(|s| matches!(s.act, Act::Field(Field::Search))));
        assert!(spots.iter().any(|s| matches!(s.act, Act::Capture)));
        assert!(spots.iter().any(|s| matches!(s.act, Act::Open(What::Clips))));
        assert!(spots.iter().any(|s| matches!(s.act, Act::ColorPicker)));
        assert!(spots.iter().any(|s| matches!(s.act, Act::Focus)));
        assert!(spots.iter().any(|s| matches!(s.act, Act::Open(What::Widget(Island::Cpu)))));
        assert!(spots.iter().any(|s| matches!(s.act, Act::Open(What::Settings(Page::Display)))));
        assert!(spots.iter().any(|s| matches!(s.act, Act::Open(What::Settings(Page::General)))));
        assert!(spots.iter().all(|s| s.r.right() <= w && s.r.bottom() <= h));
        Ok(())
    }
}
