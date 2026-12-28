//! Where the dynamic top island cluster and floating panels go.
use crate::state::State;
use crate::ui::Ctx;
use crate::views::bar;
use crate::views::island;
use smooth_compose::painter::Shared;
use smooth_core::config::Island;
use smooth_core::{rect, Rect};
use std::time::Instant;

pub const MARGIN: f32 = 8.0;
/// Space between neighboring satellite islands at the top edge.
pub const GAP: f32 = 8.0;
/// The strip under the top edge that belongs to the island.
pub const STRIP: f32 = bar::PILL_H + MARGIN * 2.0 - 4.0;

/// Up to 3 top islands (1 central anchor `Pill` + up to 2 on-demand satellites).
/// Music stays left, AI stays right, Shot claims the free slot (or temporarily displaces Music unless Music is open).
pub fn active_islands(st: &State, grown_owner: Option<Island>) -> Vec<Island> {
    let now = Instant::now();
    let shot = st.shot.is_some_and(|s| s.until > now) || grown_owner == Some(Island::Shot);
    let ai = island::ai_satellite_active(st) || st.ai_island_held(now) || grown_owner == Some(Island::Ai);
    let music = st.music_island_visible(now) || grown_owner == Some(Island::Music);

    let mut left = None;
    let mut right = None;
    if ai {
        right = Some(Island::Ai);
    }
    if music {
        left = Some(Island::Music);
    }
    if shot {
        if right.is_none() {
            right = Some(Island::Shot);
        } else if left.is_none() {
            left = Some(Island::Shot);
        } else if grown_owner == Some(Island::Music) {
            right = Some(Island::Shot);
        } else {
            left = Some(Island::Shot);
        }
    }
    [left, Some(Island::Pill), right].into_iter().flatten().collect()
}

/// The active top islands on a screen, in DIPs. `grown` overrides the size of its owning island.
pub fn islands(st: &State, sh: &Shared, ctx: Ctx, grown: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    let max_w = (ctx.w - MARGIN * 2.0).max(1.0);
    let max_h = (ctx.h - 72.0).max(1.0);
    let order = active_islands(st, grown.map(|(i, _)| i));
    let mut measured: Vec<(Island, (f32, f32))> = order
        .into_iter()
        .map(|i| {
            let (w, h) = match grown {
                Some((owner, size)) if owner == i => size,
                _ => island::island_size(st, sh, i),
            };
            (i, (w.min(max_w), h.min(max_h)))
        })
        .collect();

    // When Control Center or a Widget expands from the main Pill, keep Pill dead-center and part satellites cleanly.
    if let Some((Island::Pill, _)) = grown {
        let Some(pi) = measured.iter().position(|(i, _)| *i == Island::Pill) else {
            return vec![];
        };
        let (pw, ph) = measured[pi].1;
        let px = ((ctx.w - pw) * 0.5).round().clamp(MARGIN, (ctx.w - pw - MARGIN).max(MARGIN));
        let mut out = Vec::with_capacity(measured.len());
        if pi > 0 {
            let (li, (lw, lh)) = measured[pi - 1];
            let lx = px - GAP - lw;
            if lx >= MARGIN {
                out.push((li, rect(lx, 9.0, lw, lh)));
            }
        }
        out.push((Island::Pill, rect(px, 9.0, pw, ph)));
        if pi + 1 < measured.len() {
            let (ri, (rw, rh)) = measured[pi + 1];
            let rx = px + pw + GAP;
            if rx + rw <= ctx.w - MARGIN {
                out.push((ri, rect(rx, 9.0, rw, rh)));
            }
        }
        return out;
    }

    // On narrower/high-DPI displays, keep a multi-island cluster compact so it does not sprawl across browser tabs.
    let total_of = |items: &[(Island, (f32, f32))]| items.iter().map(|(_, (w, _))| *w).sum::<f32>() + GAP * items.len().saturating_sub(1) as f32;
    if grown.is_none() && measured.len() >= 2 {
        let budget = (ctx.w * 0.44).clamp(380.0, 620.0);
        let overflow = total_of(&measured) - budget;
        if overflow > 0.0 {
            let trimmable: Vec<usize> = measured.iter().enumerate().filter(|(_, (i, _))| matches!(i, Island::Music | Island::Ai)).map(|(idx, _)| idx).collect();
            if !trimmable.is_empty() {
                let each = (overflow / trimmable.len() as f32).ceil();
                for idx in trimmable {
                    measured[idx].1 .0 = (measured[idx].1 .0 - each).max(136.0);
                }
            }
        }
    }
    if let Some((owner, _)) = grown {
        while total_of(&measured) > max_w && measured.len() > 1 {
            if let Some(drop_idx) = measured.iter().position(|(i, _)| *i != owner && *i != Island::Pill).or_else(|| measured.iter().position(|(i, _)| *i != owner)) {
                measured.remove(drop_idx);
            } else {
                break;
            }
        }
    }
    let total = total_of(&measured);
    let mut x = ((ctx.w - total) * 0.5).round().max(MARGIN);
    let mut out = Vec::with_capacity(measured.len());
    for (i, (w, h)) in measured {
        out.push((i, rect(x, 9.0, w, h)));
        x += w + GAP;
    }
    out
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
/// Upper-center floating sheet for Spotlight search and Clipboard history.
pub fn spotlight(ctx: Ctx, s: (f32, f32)) -> Rect {
    let x = ((ctx.w - s.0) * 0.5).round().max(MARGIN);
    let y = (ctx.h * 0.16).clamp(72.0, 196.0).min((ctx.h - s.1 - MARGIN).max(MARGIN)).round();
    rect(x, y, s.0, s.1)
}
pub fn middle(ctx: Ctx, s: (f32, f32)) -> Rect {
    rect(((ctx.w - s.0) / 2.0).round(), ((ctx.h - s.1) / 2.0 - 12.0).max(MARGIN).round(), s.0, s.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_compose::Gfx;
    use std::time::Duration;
    fn screen(w: f32, h: f32) -> (Ctx, State) {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        (Ctx { monitor: 0, w, h }, State::new(Default::default(), look))
    }
    fn shared() -> Shared {
        Gfx::fonts().unwrap()
    }
    #[test]
    fn compact_desktop_is_centred_at_the_top_and_grows_from_there() {
        let sh = shared();
        let (ctx, st) = screen(1920., 1080.);
        for grown in [None, Some((Island::Pill, (420., 394.)))] {
            let v = islands(&st, &sh, ctx, grown);
            assert_eq!(v.len(), 1);
            let (kind, r) = v[0];
            assert_eq!(kind, Island::Pill);
            assert_eq!(r.cx(), 960.);
            assert_eq!(r.y, 9.);
            assert_eq!(r.h, if grown.is_none() { 38. } else { 394. });
        }
    }
    #[test]
    fn dynamic_satellites_split_and_cap_at_three_centered_islands() {
        let sh = shared();
        let (ctx, mut st) = screen(1920., 1080.);
        st.track = Some(smooth_platform::media::Track {
            app: "Spotify".into(),
            title: "Midnight City".into(),
            artist: "M83".into(),
            cover: None,
            playing: true,
            position: 0.0,
            duration: 180.0,
            at: Instant::now(),
            can_next: true,
            can_prev: true,
            sources: 1,
        });
        st.stats.activity = Some(monolith_bridge::Activity { active: 1, attention: false, seconds: 42, tokens: Some(1200) });
        let both = islands(&st, &sh, ctx, None);
        assert_eq!(both.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [Island::Music, Island::Pill, Island::Ai]);
        assert!(both[0].1.right() + GAP <= both[1].1.x + 0.5);
        assert!(both[1].1.right() + GAP <= both[2].1.x + 0.5);

        // Screenshot temporarily claims the left slot so total islands never exceed 3.
        st.shot = Some(crate::state::Shot { id: 1, until: Instant::now() + Duration::from_secs(5), away: false });
        let with_shot = islands(&st, &sh, ctx, None);
        assert_eq!(with_shot.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [Island::Shot, Island::Pill, Island::Ai]);

        // While Music mini-player is open, Shot moves right so the open Music panel stays alive.
        let music_open = islands(&st, &sh, ctx, Some((Island::Music, (324., 138.))));
        assert_eq!(music_open.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [Island::Music, Island::Pill, Island::Shot]);

        // Narrow/high-DPI displays keep a 3-island cluster compact within ~44% of screen width.
        st.shot = None;
        let narrow = Ctx { monitor: 0, w: 1280., h: 720. };
        let compact = islands(&st, &sh, narrow, None);
        assert_eq!(compact.len(), 3);
        let span = compact.last().unwrap().1.right() - compact[0].1.x;
        assert!(span <= 566.0, "3-island cluster on 1280 DIP should stay compact, got {span}");

        // Hysteresis hold keeps Music/AI alive across brief pauses/turn gaps without flickering.
        st.track.as_mut().unwrap().playing = false;
        st.music_hold_until = Some(Instant::now() + Duration::from_secs(2));
        st.stats.activity = None;
        st.ai_hold_until = Some(Instant::now() + Duration::from_secs(2));
        let held = islands(&st, &sh, ctx, None);
        assert_eq!(held.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [Island::Music, Island::Pill, Island::Ai]);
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
        let s = spotlight(ctx, (560.0, 94.0));
        assert!(s.x >= MARGIN && s.y >= 72.0 && s.right() <= ctx.w - MARGIN && s.bottom() <= ctx.h - MARGIN);
    }
}
