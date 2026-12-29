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
/// Tighter inter-island gap on narrower screens (< 960 DIP) while preserving close fluid grouping.
const COMPACT_GAP: f32 = 6.0;
/// Top edge Y coordinate for top-bar islands.
const TOP_Y: f32 = 9.0;
/// Minimum readable width for trimmed compact satellites (`Music`, `Ai`).
const MIN_SATELLITE_W: f32 = 136.0;
/// Lateral safe inset on roomy monitors so top islands stay clear of maximized window title-bar controls (~138 DIP).
const TITLEBAR_SAFE_INSET: f32 = 156.0;
/// Minimum central corridor preserved before relaxing lateral safe inset on narrower screens.
const SAFE_CORRIDOR_MIN_W: f32 = 512.0;
/// The strip under the top edge that belongs to the island.
pub const STRIP: f32 = bar::PILL_H + MARGIN * 2.0 - 4.0;

fn cluster_gap(w: f32) -> f32 {
    if w < 960.0 {
        COMPACT_GAP
    } else {
        GAP
    }
}

fn safe_inset(w: f32) -> f32 {
    ((w - SAFE_CORRIDOR_MIN_W) * 0.5).clamp(MARGIN, TITLEBAR_SAFE_INSET).floor()
}

fn can_trim(which: Island, grown_owner: Option<Island>) -> bool {
    grown_owner != Some(which) && matches!(which, Island::Music | Island::Ai)
}

/// Priority order: expanded owner > active hover interaction > screenshot transient > AI attention > active AI > passive music/holds.
fn satellite_priority(st: &State, which: Island, grown_owner: Option<Island>, now: Instant) -> u8 {
    if grown_owner == Some(which) {
        return 70;
    }
    if st.hovered_island == Some(which) {
        return 60;
    }
    match which {
        Island::Shot => 50,
        Island::Ai => {
            if st.ai_attention() {
                40
            } else if island::ai_satellite_active(st) {
                30
            } else if st.ai_peek_until.is_some_and(|t| t > now) {
                26
            } else {
                12
            }
        }
        Island::Music => {
            if st.track.as_ref().is_some_and(|t| t.playing) {
                24
            } else if st.music_peek_until.is_some_and(|t| t > now) {
                22
            } else {
                10
            }
        }
        _ => 5,
    }
}

fn active_slots(st: &State, grown_owner: Option<Island>, now: Instant) -> (Option<Island>, Option<Island>) {
    let shot = st.shot.is_some_and(|s| s.until > now) || grown_owner == Some(Island::Shot) || (st.hovered_island == Some(Island::Shot) && st.shot.is_some());
    let ai = island::ai_satellite_active(st)
        || st.ai_island_held(now)
        || grown_owner == Some(Island::Ai)
        || (st.hovered_island == Some(Island::Ai) && (st.stats.activity.is_some() || st.stats.tasks.is_some() || st.agents.is_some()));
    let music = st.music_island_visible(now) || grown_owner == Some(Island::Music) || (st.hovered_island == Some(Island::Music) && st.track.is_some());

    // Keep home sides stable: Music stays left, AI stays right.
    let mut left = music.then_some(Island::Music);
    let mut right = ai.then_some(Island::Ai);

    // Shot prefers the left slot when free (matching its slot alongside AI so AI transitions don't flip Shot across Pill),
    // takes the right slot when Music occupies the left, or displaces the lower-priority satellite when both are occupied.
    if shot {
        if left.is_none() {
            left = Some(Island::Shot);
        } else if right.is_none() {
            right = Some(Island::Shot);
        } else {
            let shot_p = satellite_priority(st, Island::Shot, grown_owner, now);
            let left_p = satellite_priority(st, Island::Music, grown_owner, now);
            let right_p = satellite_priority(st, Island::Ai, grown_owner, now);
            if left_p <= right_p && shot_p > left_p {
                left = Some(Island::Shot);
            } else if right_p < left_p && shot_p > right_p {
                right = Some(Island::Shot);
            }
        }
    }

    // Guarantee any non-standard expanded panel owner is never lost.
    if let Some(owner) = grown_owner.filter(|i| !matches!(i, Island::Pill | Island::Music | Island::Ai | Island::Shot)) {
        if right.is_none() {
            right = Some(owner);
        } else if left.is_none() {
            left = Some(owner);
        } else {
            let left_p = left.map_or(0, |i| satellite_priority(st, i, grown_owner, now));
            let right_p = right.map_or(0, |i| satellite_priority(st, i, grown_owner, now));
            if left_p <= right_p {
                left = Some(owner);
            } else {
                right = Some(owner);
            }
        }
    }

    (left, right)
}

fn total_slots_w(left: Option<(Island, (f32, f32))>, pill_w: f32, right: Option<(Island, (f32, f32))>, gap: f32) -> f32 {
    left.map_or(0.0, |(_, (w, _))| w + gap) + pill_w + right.map_or(0.0, |(_, (w, _))| gap + w)
}

fn fit_satellite_in_room(which: Island, natural_w: f32, room: f32, grown_owner: Option<Island>) -> Option<f32> {
    if natural_w <= room {
        Some(natural_w)
    } else if can_trim(which, grown_owner) && room >= MIN_SATELLITE_W {
        Some(room.floor())
    } else {
        None
    }
}

fn trim_to_budget(left: &mut Option<(Island, (f32, f32))>, pill_w: f32, right: &mut Option<(Island, (f32, f32))>, gap: f32, budget: f32, grown_owner: Option<Island>) {
    for _ in 0..3 {
        let overflow = total_slots_w(*left, pill_w, *right, gap) - budget;
        if overflow <= 0.0 {
            break;
        }
        let l_slack = (*left).filter(|(i, (w, _))| can_trim(*i, grown_owner) && *w > MIN_SATELLITE_W).map(|(_, (w, _))| w - MIN_SATELLITE_W);
        let r_slack = (*right).filter(|(i, (w, _))| can_trim(*i, grown_owner) && *w > MIN_SATELLITE_W).map(|(_, (w, _))| w - MIN_SATELLITE_W);
        match (l_slack, r_slack) {
            (Some(ls), Some(rs)) => {
                let need = overflow.ceil();
                let half = (need * 0.5).floor();
                let (mut dl, mut dr) = if ls >= rs { (need - half, half) } else { (half, need - half) };
                if dl > ls {
                    dl = ls;
                    dr = (need - dl).min(rs);
                } else if dr > rs {
                    dr = rs;
                    dl = (need - dr).min(ls);
                }
                if let Some((_, (w, _))) = left {
                    *w -= dl;
                }
                if let Some((_, (w, _))) = right {
                    *w -= dr;
                }
            }
            (Some(ls), None) => {
                if let Some((_, (w, _))) = left {
                    *w -= overflow.ceil().min(ls);
                }
            }
            (None, Some(rs)) => {
                if let Some((_, (w, _))) = right {
                    *w -= overflow.ceil().min(rs);
                }
            }
            (None, None) => break,
        }
    }
}

fn place_anchored(ctx_w: f32, bound_l: f32, bound_r: f32, gap: f32, left: Option<(Island, (f32, f32))>, pill: (Island, (f32, f32)), right: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    let (_, (pw, ph)) = pill;
    let left_ext = left.map_or(0.0, |(_, (w, _))| w + gap);
    let right_ext = right.map_or(0.0, |(_, (w, _))| gap + w);
    let min_px = bound_l + left_ext;
    let max_px = (bound_r - pw - right_ext).max(min_px);
    let ideal_px = ((ctx_w - pw) * 0.5).round();
    let px = ideal_px.clamp(min_px, max_px);

    let mut out = Vec::with_capacity(3);
    if let Some((li, (lw, lh))) = left {
        out.push((li, rect(px - gap - lw, TOP_Y, lw, lh)));
    }
    out.push((Island::Pill, rect(px, TOP_Y, pw, ph)));
    if let Some((ri, (rw, rh))) = right {
        out.push((ri, rect(px + pw + gap, TOP_Y, rw, rh)));
    }
    out
}

/// Up to 3 top islands (1 central anchor `Pill` + up to 2 on-demand satellites).
/// Music stays left, AI stays right, Shot claims a free slot (preferring left for stability alongside AI)
/// or displaces the lower-priority satellite while protecting expanded panels and active hover interactions.
#[cfg(test)]
fn active_islands(st: &State, grown_owner: Option<Island>) -> Vec<Island> {
    let (left, right) = active_slots(st, grown_owner, Instant::now());
    [left, Some(Island::Pill), right].into_iter().flatten().collect()
}

/// The active top islands on a screen, in DIPs. `grown` overrides the size of its owning island.
pub fn islands(st: &State, sh: &Shared, ctx: Ctx, grown: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    let now = Instant::now();
    let max_w = (ctx.w - MARGIN * 2.0).max(1.0);
    let max_h = (ctx.h - 72.0).max(1.0);
    let gap = cluster_gap(ctx.w);
    let inset = safe_inset(ctx.w);
    let (hard_l, hard_r) = (MARGIN, MARGIN + max_w);
    let (safe_l, safe_r) = if ctx.w - inset * 2.0 >= 1.0 { (inset, ctx.w - inset) } else { (hard_l, hard_r) };
    let safe_span = (safe_r - safe_l).max(1.0);

    let grown_owner = grown.map(|(i, _)| i);
    let (left_id, right_id) = active_slots(st, grown_owner, now);
    let measure = |i: Island| -> (f32, f32) {
        let (w, h) = match grown {
            Some((owner, size)) if owner == i => size,
            _ => island::island_size(st, sh, i),
        };
        (w.min(max_w).max(1.0), h.min(max_h).max(1.0))
    };

    // When Control Center or a Widget expands from the main Pill, keep Pill dead-center and part satellites cleanly
    // while respecting lateral title-bar safe insets.
    if grown_owner == Some(Island::Pill) {
        let (pw, ph) = measure(Island::Pill);
        let px = ((ctx.w - pw) * 0.5).round().clamp(hard_l, (hard_r - pw).max(hard_l));
        let left_room = (px - gap - safe_l).floor();
        let right_room = (safe_r - (px + pw + gap)).floor();

        let mut out = Vec::with_capacity(3);
        if let Some(li) = left_id {
            let (lw, lh) = measure(li);
            if let Some(w) = fit_satellite_in_room(li, lw, left_room, grown_owner) {
                out.push((li, rect(px - gap - w, TOP_Y, w, lh)));
            }
        }
        out.push((Island::Pill, rect(px, TOP_Y, pw, ph)));
        if let Some(ri) = right_id {
            let (rw, rh) = measure(ri);
            if let Some(w) = fit_satellite_in_room(ri, rw, right_room, grown_owner) {
                out.push((ri, rect(px + pw + gap, TOP_Y, w, rh)));
            }
        }
        return out;
    }

    // When a satellite owns an expanded panel, protect the owner unconditionally, keep Pill centered when room exists,
    // and gracefully drop non-owner satellites (and Pill only on ultra-narrow screens) if needed.
    if let Some(owner) = grown_owner {
        let pill_nat = (Island::Pill, measure(Island::Pill));
        let left_nat = left_id.map(|i| (i, measure(i)));
        let right_nat = right_id.map(|i| (i, measure(i)));

        let pw = pill_nat.1 .0;
        let ideal_px = ((ctx.w - pw) * 0.5).round();
        let left_room = (ideal_px - gap - safe_l).floor();
        let right_room = (safe_r - (ideal_px + pw + gap)).floor();

        let fit_slot = |slot: Option<(Island, (f32, f32))>, room: f32| -> Option<Option<(Island, (f32, f32))>> {
            match slot {
                None => Some(None),
                Some((i, (w, h))) => fit_satellite_in_room(i, w, room, grown_owner).map(|fw| Some((i, (fw, h)))),
            }
        };

        if let (Some(l), Some(r)) = (fit_slot(left_nat, left_room), fit_slot(right_nat, right_room)) {
            return place_anchored(ctx.w, safe_l, safe_r, gap, l, pill_nat, r);
        }

        let mut l_try = left_nat;
        let mut r_try = right_nat;
        trim_to_budget(&mut l_try, pw, &mut r_try, gap, safe_span, grown_owner);
        if total_slots_w(l_try, pw, r_try, gap) <= safe_span {
            return place_anchored(ctx.w, safe_l, safe_r, gap, l_try, pill_nat, r_try);
        }

        let l_owner = left_nat.filter(|(i, _)| *i == owner);
        let r_owner = right_nat.filter(|(i, _)| *i == owner);
        let pair_w = total_slots_w(l_owner, pw, r_owner, gap);
        if pair_w <= safe_span {
            return place_anchored(ctx.w, safe_l, safe_r, gap, l_owner, pill_nat, r_owner);
        }
        if pair_w <= max_w {
            return place_anchored(ctx.w, hard_l, hard_r, gap, l_owner, pill_nat, r_owner);
        }

        let (ow, oh) = l_owner.or(r_owner).map_or_else(|| measure(owner), |(_, s)| s);
        let ox = ((ctx.w - ow) * 0.5).round().clamp(hard_l, (hard_r - ow).max(hard_l));
        return vec![(owner, rect(ox, TOP_Y, ow, oh))];
    }

    // Compact multi-island cluster: keep Pill centered when room exists, respect compact budget and real width,
    // reserve lateral safe insets on roomy monitors, and drop lower-priority satellites gracefully if needed.
    let pill_nat = (Island::Pill, measure(Island::Pill));
    let pw = pill_nat.1 .0;
    let mut left_keep = left_id;
    let mut right_keep = right_id;
    let budget = (ctx.w * 0.44).clamp(380.0, 620.0).min(safe_span);
    let ideal_px = ((ctx.w - pw) * 0.5).round();
    let left_room = (ideal_px - gap - safe_l).floor();
    let right_room = (safe_r - (ideal_px + pw + gap)).floor();

    loop {
        let mut l_slot = left_keep.map(|i| (i, measure(i)));
        let mut r_slot = right_keep.map(|i| (i, measure(i)));

        if let Some((i, (w, _))) = l_slot.as_mut() {
            if can_trim(*i, None) && left_room >= MIN_SATELLITE_W && *w > left_room {
                *w = left_room;
            }
        }
        if let Some((i, (w, _))) = r_slot.as_mut() {
            if can_trim(*i, None) && right_room >= MIN_SATELLITE_W && *w > right_room {
                *w = right_room;
            }
        }

        if left_keep.is_some() || right_keep.is_some() {
            trim_to_budget(&mut l_slot, pw, &mut r_slot, gap, budget, None);
            let total = total_slots_w(l_slot, pw, r_slot, gap);
            if total <= budget && total <= safe_span {
                return place_anchored(ctx.w, safe_l, safe_r, gap, l_slot, pill_nat, r_slot);
            }
            match (left_keep, right_keep) {
                (Some(li), Some(ri)) => {
                    if satellite_priority(st, li, None, now) < satellite_priority(st, ri, None, now) {
                        left_keep = None;
                    } else {
                        right_keep = None;
                    }
                }
                (Some(_), None) => left_keep = None,
                (None, Some(_)) => right_keep = None,
                (None, None) => unreachable!(),
            }
        } else {
            let px = ideal_px.clamp(hard_l, (hard_r - pw).max(hard_l));
            return vec![(Island::Pill, rect(px, TOP_Y, pw, pill_nat.1 .1))];
        }
    }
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

    fn track(title: &str, playing: bool) -> smooth_platform::media::Track {
        smooth_platform::media::Track {
            app: "Spotify".into(),
            title: title.into(),
            artist: "M83".into(),
            cover: None,
            playing,
            position: 0.0,
            duration: 180.0,
            at: Instant::now(),
            can_next: true,
            can_prev: true,
            sources: 1,
        }
    }
    fn activity(active: u8, attention: bool) -> monolith_bridge::Activity {
        monolith_bridge::Activity { active, attention, seconds: 42, tokens: Some(1200) }
    }
    fn shot() -> crate::state::Shot {
        crate::state::Shot { id: 1, until: Instant::now() + Duration::from_secs(5), away: false }
    }
    fn kinds(items: &[(Island, Rect)]) -> Vec<Island> {
        items.iter().map(|(i, _)| *i).collect()
    }
    fn find(items: &[(Island, Rect)], which: Island) -> Rect {
        items.iter().find(|(i, _)| *i == which).unwrap_or_else(|| panic!("missing {which:?} in {items:?}")).1
    }

    #[test]
    fn anchor_stays_centered_and_satellites_do_not_jump_sides_across_transitions() {
        let sh = shared();
        for (w, h) in [(1920., 1080.), (1280., 720.)] {
            let (ctx, mut st) = screen(w, h);
            let idle = islands(&st, &sh, ctx, None);
            let pill_idle = find(&idle, Island::Pill);
            assert_eq!(pill_idle.cx(), w * 0.5);

            // Adding Music on the left must not push the central Pill.
            st.track = Some(track("Midnight City", true));
            let music_only = islands(&st, &sh, ctx, None);
            assert_eq!(kinds(&music_only), [Island::Music, Island::Pill]);
            assert_eq!(find(&music_only, Island::Pill), pill_idle);
            let m1 = find(&music_only, Island::Music);
            assert!((pill_idle.x - m1.right() - GAP).abs() < 0.01);

            // Adding AI on the right keeps Pill centered and Music stationary on the left.
            st.stats.activity = Some(activity(1, false));
            let both = islands(&st, &sh, ctx, None);
            assert_eq!(kinds(&both), [Island::Music, Island::Pill, Island::Ai]);
            assert_eq!(find(&both, Island::Pill), pill_idle);
            let a1 = find(&both, Island::Ai);
            assert!((a1.x - pill_idle.right() - GAP).abs() < 0.01);

            // Removing Music leaves Pill centered and AI anchored on the right (never jumping left).
            st.track = None;
            let ai_only = islands(&st, &sh, ctx, None);
            assert_eq!(kinds(&ai_only), [Island::Pill, Island::Ai]);
            assert_eq!(find(&ai_only, Island::Pill), pill_idle);
            assert_eq!(find(&ai_only, Island::Ai).x, a1.x);

            // Screenshot stays on the left across AI stopping and restarting instead of flipping sides.
            st.shot = Some(shot());
            let shot_and_ai = islands(&st, &sh, ctx, None);
            assert_eq!(kinds(&shot_and_ai), [Island::Shot, Island::Pill, Island::Ai]);
            assert_eq!(find(&shot_and_ai, Island::Pill), pill_idle);
            let s1 = find(&shot_and_ai, Island::Shot);
            assert!(s1.right() < pill_idle.x);

            st.stats.activity = None;
            let shot_alone = islands(&st, &sh, ctx, None);
            assert_eq!(kinds(&shot_alone), [Island::Shot, Island::Pill]);
            assert_eq!(find(&shot_alone, Island::Pill), pill_idle);
            assert_eq!(find(&shot_alone, Island::Shot), s1);

            st.stats.activity = Some(activity(1, false));
            let shot_and_ai_again = islands(&st, &sh, ctx, None);
            assert_eq!(kinds(&shot_and_ai_again), [Island::Shot, Island::Pill, Island::Ai]);
            assert_eq!(find(&shot_and_ai_again, Island::Shot), s1);

            // Expanding Music Mini Player on a roomy display grows outward without pushing Pill.
            st.shot = None;
            st.track = Some(track("Midnight City", true));
            let expanded_music = islands(&st, &sh, ctx, Some((Island::Music, (328., 160.))));
            assert_eq!(kinds(&expanded_music), [Island::Music, Island::Pill, Island::Ai]);
            assert_eq!(find(&expanded_music, Island::Pill), pill_idle);
            assert!(find(&expanded_music, Island::Music).x >= TITLEBAR_SAFE_INSET);
            assert!(find(&expanded_music, Island::Ai).right() <= ctx.w - TITLEBAR_SAFE_INSET);
        }
    }

    #[test]
    fn priority_protects_expanded_owner_and_hover_interactions_over_transients_and_passive_status() {
        let sh = shared();
        let (_ctx, mut st) = screen(1920., 1080.);
        st.track = Some(track("Midnight City", true));
        st.stats.activity = Some(activity(1, false));
        st.shot = Some(shot());

        assert_eq!(active_islands(&st, None), [Island::Shot, Island::Pill, Island::Ai]);

        // Active hover interaction on Music protects it even against AI attention when Shot arrives.
        st.stats.activity = Some(activity(1, true));
        st.hovered_island = Some(Island::Music);
        assert_eq!(active_islands(&st, None), [Island::Music, Island::Pill, Island::Shot]);

        // Expanded owner + active hover interaction protect both satellites ahead of a new Shot.
        st.hovered_island = Some(Island::Ai);
        assert_eq!(active_islands(&st, Some(Island::Music)), [Island::Music, Island::Pill, Island::Ai]);

        // Actively playing Music outranks an expiring passive AI hold when Shot arrives.
        st.hovered_island = None;
        st.stats.activity = None;
        st.ai_hold_until = Some(Instant::now() + Duration::from_secs(2));
        assert_eq!(active_islands(&st, None), [Island::Music, Island::Pill, Island::Shot]);

        // When compact budget on a 960 DIP screen allows only one satellite, priority decides the survivor.
        let narrow = Ctx { monitor: 0, w: 960., h: 540. };
        st.shot = None;
        st.ai_hold_until = None;
        st.stats.activity = Some(activity(1, true));
        assert_eq!(kinds(&islands(&st, &sh, narrow, None)), [Island::Pill, Island::Ai]);

        st.hovered_island = Some(Island::Music);
        assert_eq!(kinds(&islands(&st, &sh, narrow, None)), [Island::Music, Island::Pill]);

        st.hovered_island = None;
        st.shot = Some(shot());
        assert_eq!(kinds(&islands(&st, &sh, narrow, None)), [Island::Shot, Island::Pill]);

        // Any expanded panel owner, even outside the three satellite slots, is never dropped.
        let cpu_owned = islands(&st, &sh, narrow, Some((Island::Cpu, (380., 300.))));
        assert!(cpu_owned.iter().any(|(i, _)| *i == Island::Cpu));
    }

    #[test]
    fn roomy_monitors_reserve_lateral_safe_inset_and_keep_main_control_centered() {
        let sh = shared();
        for w in [1920., 1366., 1280., 1024., 960.] {
            let (ctx, mut st) = screen(w, 720.);
            st.track = Some(track("A Very Long Track Title That Would Otherwise Sprawl Across Tabs", true));
            st.stats.activity = Some(activity(1, true));
            for grown in [None, Some((Island::Pill, (420., 394.)))] {
                let out = islands(&st, &sh, ctx, grown);
                let pill = find(&out, Island::Pill);
                assert!((pill.cx() - ctx.w * 0.5).abs() <= 0.5, "Pill should stay centered on {w} DIP (grown={grown:?}), got cx={}", pill.cx());
                for (_, r) in &out {
                    assert!(r.x >= TITLEBAR_SAFE_INSET - 0.01 && r.right() <= ctx.w - TITLEBAR_SAFE_INSET + 0.01, "island {r:?} intruded on title-bar safe inset on {w} DIP (grown={grown:?})");
                }
                for pair in out.windows(2) {
                    let g = pair[1].1.x - pair[0].1.right();
                    assert!((COMPACT_GAP - 0.01..=GAP + 0.01).contains(&g), "unexpected gap {g} on {w} DIP");
                }
            }
        }

        // On 960 DIP, expanded Control Center drops satellites rather than pushing them into window caption buttons.
        let (ctx960, mut st) = screen(960., 720.);
        st.track = Some(track("Midnight City", true));
        st.stats.activity = Some(activity(1, false));
        let cc960 = islands(&st, &sh, ctx960, Some((Island::Pill, (420., 394.))));
        assert_eq!(kinds(&cc960), [Island::Pill]);
        assert_eq!(cc960[0].1.cx(), 480.);

        // On 1280 DIP, all three islands remain visible inside the safe inset around centered Control Center.
        let ctx1280 = Ctx { monitor: 0, w: 1280., h: 720. };
        let cc1280 = islands(&st, &sh, ctx1280, Some((Island::Pill, (420., 394.))));
        assert_eq!(kinds(&cc1280), [Island::Music, Island::Pill, Island::Ai]);
        assert_eq!(find(&cc1280, Island::Pill).cx(), 640.);
    }

    #[test]
    fn narrow_and_very_narrow_desktops_stay_in_bounds_without_overlap_or_losing_owner() {
        let sh = shared();
        let widths = [1097.14_f32, 800., 640., 500., 360., 300., 220.];
        type Case = (&'static str, bool, bool, bool, Option<(Island, (f32, f32))>);
        let cases: &[Case] = &[
            ("compact-music-ai", true, true, false, None),
            ("compact-shot-ai", false, true, true, None),
            ("grown-control", true, true, false, Some((Island::Pill, (420., 394.)))),
            ("grown-music", true, true, false, Some((Island::Music, (328., 160.)))),
            ("grown-shot", true, true, true, Some((Island::Shot, (380., 320.)))),
            ("grown-ai", true, true, false, Some((Island::Ai, (320., 260.)))),
        ];

        for &w in &widths {
            for &(label, has_music, has_ai, has_shot, grown) in cases {
                let (ctx, mut st) = screen(w, 600.);
                if has_music {
                    st.track = Some(track("A Very Long Song Title For Narrow Desktop Testing", true));
                }
                if has_ai {
                    st.stats.activity = Some(activity(1, true));
                }
                if has_shot {
                    st.shot = Some(shot());
                }
                let out = islands(&st, &sh, ctx, grown);
                assert!(!out.is_empty(), "empty layout on {w} DIP ({label})");
                if let Some((owner, _)) = grown {
                    assert!(out.iter().any(|(i, _)| *i == owner), "lost panel owner {owner:?} on {w} DIP ({label})");
                } else {
                    assert!(out.iter().any(|(i, _)| *i == Island::Pill), "lost Pill on {w} DIP ({label})");
                }
                for (_, r) in &out {
                    assert!(r.x >= MARGIN - 0.01 && r.right() <= ctx.w - MARGIN + 0.01, "out of bounds {r:?} on {w} DIP ({label})");
                    assert!(r.w >= 1.0 && r.h >= 1.0 && r.y == TOP_Y, "bad rect {r:?} on {w} DIP ({label})");
                }
                for pair in out.windows(2) {
                    let g = pair[1].1.x - pair[0].1.right();
                    assert!((COMPACT_GAP - 0.01..=GAP + 0.01).contains(&g), "overlap or loose gap {g} on {w} DIP ({label})");
                }
                if grown.is_none() && out.len() >= 2 {
                    let span = out.last().unwrap().1.right() - out[0].1.x;
                    let budget = (ctx.w * 0.44).clamp(380.0, 620.0).min(ctx.w - MARGIN * 2.0);
                    assert!(span <= budget + 0.5, "span {span} exceeded budget {budget} on {w} DIP ({label})");
                }
                if out.iter().any(|(i, _)| *i == Island::Music) && out.iter().any(|(i, _)| *i == Island::Pill) {
                    assert!(find(&out, Island::Music).right() < find(&out, Island::Pill).x, "Music jumped right of Pill on {w} DIP ({label})");
                }
                if out.iter().any(|(i, _)| *i == Island::Ai) && out.iter().any(|(i, _)| *i == Island::Pill) {
                    assert!(find(&out, Island::Ai).x > find(&out, Island::Pill).right(), "Ai jumped left of Pill on {w} DIP ({label})");
                }
            }
        }

        // Ultra-narrow screen drops Pill if needed so an expanded satellite owner remains intact and in bounds.
        let (ctx300, mut st) = screen(300., 600.);
        st.track = Some(track("Midnight City", true));
        let narrow_music = islands(&st, &sh, ctx300, Some((Island::Music, (328., 160.))));
        assert_eq!(kinds(&narrow_music), [Island::Music]);
        assert!(narrow_music[0].1.x >= MARGIN && narrow_music[0].1.right() <= 300.0 - MARGIN);
    }
}
