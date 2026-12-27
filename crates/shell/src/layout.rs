//! Where the compact island and its floating panels go.
use crate::state::State;
use crate::ui::Ctx;
use crate::views::bar;
use crate::views::island;
use smooth_compose::painter::Shared;
use smooth_core::config::Island;
use smooth_core::{rect, Rect};

pub const MARGIN: f32 = 8.0;
/// The strip under the top edge that belongs to the island.
pub const STRIP: f32 = bar::PILL_H + MARGIN * 2.0 - 4.0;

/// The one island on a screen, in units of the interface. `grown` is its size while a panel has
/// taken over the glass.
pub fn islands(st: &State, sh: &Shared, ctx: &mut Ctx, grown: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    ctx.apps = 0;
    let (w, h) = grown.map(|(_, size)| size).unwrap_or_else(|| island::size(st, sh));
    let w = w.min((ctx.w - MARGIN * 2.).max(1.));
    vec![(Island::Pill, rect((ctx.w - w) * 0.5, 9., w, h.min((ctx.h - 72.).max(1.))))]
}

/// A panel of size `s` that floats below `from`, clamped to the screen.
pub fn above(_st: &State, ctx: Ctx, from: Rect, s: (f32, f32), gap: f32) -> Rect {
    let x = (from.cx() - s.0 / 2.0).clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN));
    let y = from.bottom().max(MARGIN + bar::PILL_H - 3.0) + gap;
    rect(x, y.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
/// A menu at a point: below the island, or beside the pointer, never off the screen.
pub fn at(st: &State, ctx: Ctx, x: f32, y: f32, s: (f32, f32)) -> Rect {
    if y < STRIP {
        return above(st, ctx, rect(x, STRIP, 0.0, 0.0), s, 4.0);
    }
    let top = if y + s.1 > ctx.h - MARGIN { y - s.1 } else { y };
    rect(x.clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN)), top.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
pub fn middle(ctx: Ctx, s: (f32, f32)) -> Rect {
    rect(((ctx.w - s.0) / 2.0).round(), ((ctx.h - s.1) / 2.0 - 12.0).max(MARGIN).round(), s.0, s.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_compose::Gfx;
    fn screen(w: f32, h: f32) -> (Ctx, State) {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En, accent: None };
        (Ctx { apps: 0, monitor: 0, w, h }, State::new(Default::default(), look))
    }
    fn shared() -> Shared {
        Gfx::fonts().unwrap()
    }
    #[test]
    fn compact_desktop_is_centred_at_the_top_and_grows_from_there() {
        let sh = shared();
        let (mut ctx, st) = screen(1920., 1080.);
        for grown in [None, Some((Island::Pill, (420., 428.)))] {
            let v = islands(&st, &sh, &mut ctx, grown);
            assert_eq!(v.len(), 1);
            let (kind, r) = v[0];
            assert_eq!(kind, Island::Pill);
            assert_eq!(r.cx(), 960.);
            assert_eq!(r.y, 9.);
            assert_eq!(r.h, if grown.is_none() { 38. } else { 428. });
        }
    }
    #[test]
    fn panels_and_menus_stay_on_the_screen() {
        let (ctx, st) = screen(1366.0, 768.0);
        for x in [0.0, 700.0, 1366.0] {
            let r = above(&st, ctx, rect(x, 45.0, 40.0, 40.0), (400.0, 600.0), 10.0);
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.y >= MARGIN && r.bottom() <= ctx.h);
            let r = at(&st, ctx, x, 20.0, (200.0, 300.0));
            assert_eq!(r.x.clamp(MARGIN, ctx.w - 200.0 - MARGIN), r.x);
            assert!(r.y > STRIP && r.bottom() <= ctx.h);
            let r = at(&st, ctx, x, 700.0, (200.0, 300.0));
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.bottom() <= ctx.h);
        }
    }
}
