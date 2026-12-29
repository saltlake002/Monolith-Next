//! One screen: its two windows, the islands and whatever is open above them.
use crate::clips::Flight;
use crate::layout;
use crate::state::*;
use crate::surface::{px, Cx, Place, Surface};
use crate::ui::{Ctx, Spot};
use crate::views;
use crate::win;
use smooth_compose::optics::ripple::{RippleStage, Screen as RippleScreen};
use smooth_compose::play::{Away, Carrier, Held};
use smooth_compose::{Backdrop, Bitmap, Gfx, GlassStyle, Layer};
use smooth_core::config::Island;
use smooth_core::{rect, Rect};
use smooth_motion::Motion;
use smooth_platform::util::Monitor;
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::*;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::*;

/// Something open on a screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Panel {
    pub what: What,
    /// Resolved once at navigation time, shared by layout, hover and keyboard input.
    pub owner: Option<Island>,
    pub monitor: isize,
    /// What it belongs to: an island, a button, the point of a click.
    pub from: Rect,
}

/// A destination can be reached from more than one island. A change in
/// live data should never move an open panel to a different island.
pub fn panel_owner(w: &What, origin: Option<Island>) -> Option<Island> {
    match w {
        What::AiActivity => Some(Island::Ai),
        What::Widget(Island::Ai) if origin == Some(Island::Ai) => Some(Island::Ai),
        What::Control | What::Code | What::Widget(Island::Cpu | Island::Memory | Island::Disk | Island::Network | Island::Ai) => Some(Island::Pill),
        What::Music => Some(Island::Music),
        What::Shot => Some(Island::Shot),
        _ => None,
    }
}
pub fn in_the_middle(w: &What) -> bool {
    matches!(w, What::Settings(_) | What::Start | What::Clips)
}

pub use monolith_session::{Scene, Side};

#[derive(Default, Clone)]
pub struct Shown {
    pub panel: Option<Panel>,
    pub menu: Option<Panel>,
    pub tip: Option<Panel>,
    /// The colour preview outlives hover and the bar itself.
    pub picker: Option<Panel>,
}

/// The layers of a screen, from the top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Menu,
    Sheet,
    Pop,
    Bar(Island),
}

struct Leaving {
    island: Option<Island>,
    surface: Surface,
    carrier: Option<Carrier>,
}

struct Bridge {
    pair: (Island, Island),
    visual: ContainerVisual,
    until: Instant,
}

pub struct Overlay {
    pub m: Monitor,
    pub scale: f32,
    pub ctx: Ctx,
    pub show: isize,
    pub input: isize,
    gfx: Rc<Gfx>,
    _target: DesktopWindowTarget,
    /// The islands, and what opens above them.
    bars: ContainerVisual,
    panels: ContainerVisual,
    ripples: RippleStage,
    pub refresh_hz: u32,
    style: GlassStyle,
    optics: monolith_session::OpticalClock,
    live: bool,
    capture_hidden: bool,
    deferred: u32,
    optical_shapes: [Option<smooth_compose::Shape>; 7],
    wall: Option<Layer>,
    pub bar: Vec<(Island, Surface)>,
    /// What takes each of them over the edge and back.
    carriers: Vec<(Island, Carrier)>,
    /// Which top islands are currently carried on screen (keeps Side::Pill surgical per-event).
    visible_bar: Vec<Island>,
    pop: Option<Surface>,
    sheet: Option<Surface>,
    menu: Option<Surface>,
    tip: Option<Surface>,
    leaving: Vec<Leaving>,
    /// Drag previews fading out after a drop, and when to remove them.
    fading_drags: Vec<(ContainerVisual, Instant)>,
    bridges: Vec<Bridge>,
    /// Only one screenshot can own the pill. Fading clipboard drags are independent.
    shot_flight: Option<ContainerVisual>,
    /// What is being dragged out of the stash.
    held: Option<Held>,
    region: Vec<(i32, i32, i32, i32, i32)>,
    pub side: Side,
    /// Something is full screen here, and the edge belongs to it.
    kept_off: bool,
    hide_at: Option<Instant>,
}

fn samples_slot(side: Side, visible: &[Island], slot: Slot) -> bool {
    match slot {
        Slot::Bar(i) => side.shows_pill() && visible.contains(&i),
        _ => side != Side::Gone,
    }
}

fn same_bridge_seam(a: (Island, Island), b: (Island, Island)) -> bool {
    a.0 == b.0 || a.1 == b.1
}

fn island_pop_out_time(visible: bool, capture_hidden: bool, side: Side, motion: Motion) -> Duration {
    if visible && !capture_hidden && side != Side::Gone {
        motion.popover()
    } else {
        Duration::ZERO
    }
}

#[test]
fn ambient_peek_only_samples_the_visible_island() {
    for i in [Island::Music, Island::Ai, Island::Shot, Island::Pill] {
        assert_eq!(samples_slot(Side::Pill, &[Island::Music], Slot::Bar(i)), i == Island::Music);
        assert!(!samples_slot(Side::Gone, &[i], Slot::Bar(i)));
        assert!(!samples_slot(Side::Panel, &[i], Slot::Bar(i)));
        assert!(samples_slot(Side::Here, &[i], Slot::Bar(i)));
    }
    assert!(samples_slot(Side::Panel, &[], Slot::Sheet));
}

impl Overlay {
    pub fn new(gfx: &Rc<Gfx>, st: &State, m: &Monitor, suspended: bool) -> Result<Overlay> {
        let (show, input) = win::pair(m.x, m.y, m.w, m.h)?;
        Self::inside(gfx, st, m, show, input, suspended).inspect_err(|_| {
            win::destroy(input);
            win::destroy(show);
        })
    }
    fn inside(gfx: &Rc<Gfx>, st: &State, m: &Monitor, show: isize, input: isize, suspended: bool) -> Result<Overlay> {
        let scale = m.scale * st.cfg.general.size.factor();
        let c = &gfx.compositor;
        // Not the topmost layer: live pictures of windows go above it.
        let target = unsafe { c.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(smooth_platform::util::hwnd(show), false)? };
        let root = c.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        let (ripples_host, bars, panels) = (c.CreateContainerVisual()?, c.CreateContainerVisual()?, c.CreateContainerVisual()?);
        let ripples = RippleStage::new(gfx, &ripples_host)?;
        root.Children()?.InsertAtTop(&ripples_host)?;
        root.Children()?.InsertAtTop(&bars)?;
        root.Children()?.InsertAtTop(&panels)?;
        let o = Overlay {
            ctx: Ctx { monitor: m.id, w: m.w as f32 / scale, h: m.h as f32 / scale },
            m: m.clone(),
            scale,
            show,
            input,
            gfx: gfx.clone(),
            _target: target,
            bars,
            panels,
            ripples,
            refresh_hz: smooth_platform::util::refresh_hz(&m.name),
            optics: Default::default(),
            live: false,
            capture_hidden: suspended,
            deferred: 0,
            optical_shapes: [None; 7],
            style: GlassStyle::new(gfx, Backdrop::Solid, scale, 0.85)?,
            wall: None,
            bar: vec![],
            carriers: vec![],
            visible_bar: vec![],
            pop: None,
            sheet: None,
            menu: None,
            tip: None,
            leaving: vec![],
            fading_drags: vec![],
            bridges: vec![],
            shot_flight: None,
            held: None,
            region: vec![],
            side: Side::Here,
            kept_off: false,
            hide_at: None,
        };
        if !suspended {
            win::visible(show, true);
            win::visible(input, true);
        }
        Ok(o)
    }
    fn pal(&self, st: &State) -> smooth_core::color::Palette {
        if matches!(self.style.backdrop, Backdrop::Solid) {
            st.pal
        } else {
            st.pal.on_glass()
        }
    }
    /// Pixels of the window as units of the interface.
    pub fn point(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scale, y as f32 / self.scale)
    }

    /// Glass made of a blurred picture of the wallpaper; `None` for live blur or a plain colour.
    pub fn restyle(&mut self, st: &State, motion: Motion, solid: bool, wall: Option<&Rc<Bitmap>>) -> Result<()> {
        // A live lens must never capture its own window. Stay solid on affinity failure.
        self.ripples.clear();
        self.clear_bridges();
        self.clear_leaving();
        self.optical_shapes = [None; 7];
        self.live = false;
        let requested = !solid && wall.is_none();
        let excluded = win::exclude_from_capture(self.show, requested);
        let backdrop = match wall {
            _ if solid || (requested && !excluded) => Backdrop::Solid,
            Some(b) => {
                let l = self.gfx.layer()?;
                l.paint(b.w as f32, b.h as f32, 1.0, |p| p.image(b, p.area(), 0.0, 1.0))?;
                l.stretch()?;
                let brush = l.brush().cast()?;
                self.wall = Some(l);
                Backdrop::Wallpaper(brush)
            }
            None => Backdrop::Live,
        };
        self.style = GlassStyle::new(&self.gfx, backdrop, self.scale, 0.85)?;
        let cx = Cx { gfx: &self.gfx, st, pal: self.pal(st), motion, ctx: self.ctx, scale: self.scale };
        for s in self.bar.iter_mut().map(|b| &mut b.1).chain([&mut self.pop, &mut self.sheet, &mut self.menu, &mut self.tip].into_iter().flatten()) {
            s.redo(&cx, &self.style)?;
        }
        self.live = requested && excluded;
        Ok(())
    }

    /// The part of the top edge the active island cluster needs.
    pub fn area(&self, _st: &State) -> (i32, i32, i32, i32) {
        let (m, h) = (&self.m, ((layout::STRIP + 4.0 - layout::MARGIN) * self.scale).round() as i32);
        if let (Some(l), Some(r)) = (self.bar.iter().map(|(_, s)| s.rect.x).reduce(f32::min), self.bar.iter().map(|(_, s)| s.rect.right()).reduce(f32::max)) {
            return (m.x + (l * self.scale).floor() as i32, m.y, m.x + (r * self.scale).ceil() as i32, m.y + h);
        }
        let center = m.x + m.w / 2;
        let half = (144. * self.scale) as i32;
        (center - half, m.y, center + half, m.y + h)
    }

    pub fn excluded_from_capture(&self) -> bool {
        self.live
    }

    /// Keep the last layout for hit testing. Repaint once on reveal, merging
    /// all topics that changed while this output was asleep.
    pub fn defer_refresh(&mut self, suspended: bool, dirty: u32) -> bool {
        if suspended || (!self.bar.is_empty() && (self.side == Side::Gone && self.hide_at.is_none() && self.pop.is_none() && self.menu.is_none() && self.sheet.is_none() && self.tip.is_none())) {
            self.deferred |= dirty;
            return true;
        }
        false
    }

    /// Whether island `i` should currently be carried on screen under `self.side`.
    pub fn shows_island(&self, st: &State, i: Island) -> bool {
        match self.side {
            Side::Here => true,
            Side::Pill => {
                let now = Instant::now();
                st.hovered_island == Some(i) || st.island_news(i, now, self.kept_off) || (i == Island::Pill && !st.any_news(now, self.kept_off))
            }
            Side::Panel | Side::Gone => false,
        }
    }

    /// The visual halo is outside our input region. Never synthesize a hover or
    /// change hit testing: clicks on title bars and tabs still reach the app.
    pub fn approach(&self, at: Option<(f32, f32)>, motion: Motion) {
        let at = at.filter(|_| !motion.reduced && self.side == Side::Here && !self.capture_hidden);
        for (i, s) in &self.bar {
            let r = s.rect;
            let local = at.filter(|_| self.visible_bar.contains(i) && matches!(s.what, What::Island(_))).map(|(x, y)| (x - r.x, y - r.y, r.w, r.h));
            let _ = s.glass.approach(local, motion.follow());
        }
    }

    fn sync_bar_visibility(&mut self, st: &State, motion: Motion, from: Option<f32>) -> Duration {
        let mut next = Vec::with_capacity(self.bar.len());
        for (i, _) in &self.bar {
            if self.shows_island(st, *i) {
                next.push(*i);
            }
        }
        let was = std::mem::replace(&mut self.visible_bar, next);
        self.carry(st, motion, from, |i| {
            let now_on = self.visible_bar.contains(&i);
            let was_on = was.contains(&i);
            (now_on != was_on).then_some(now_on)
        })
    }

    fn clear_leaving(&mut self) {
        let bars = &self.bars;
        let panels = &self.panels;
        for entry in self.leaving.drain(..) {
            let _ = entry.surface.glass.hide();
            let _ = match &entry.carrier {
                Some(c) => bars.Children().and_then(|k| k.Remove(&c.visual)),
                None => panels.Children().and_then(|k| k.Remove(&entry.surface.glass.root)),
            };
        }
    }

    fn retire_leaving_island(&mut self, i: Island) {
        let bars = &self.bars;
        let panels = &self.panels;
        self.leaving.retain(|entry| {
            if entry.island == Some(i) {
                let _ = entry.surface.glass.hide();
                let _ = match &entry.carrier {
                    Some(c) => bars.Children().and_then(|k| k.Remove(&c.visual)),
                    None => panels.Children().and_then(|k| k.Remove(&entry.surface.glass.root)),
                };
                false
            } else {
                true
            }
        });
    }

    fn prune_leaving(&mut self, now: Instant) {
        let bars = &self.bars;
        let panels = &self.panels;
        self.leaving.retain_mut(|entry| {
            let _ = entry.surface.tick(now);
            let keep = entry.surface.glass.leaving();
            if !keep {
                let _ = match &entry.carrier {
                    Some(c) => bars.Children().and_then(|k| k.Remove(&c.visual)),
                    None => panels.Children().and_then(|k| k.Remove(&entry.surface.glass.root)),
                };
            }
            keep
        });
    }

    fn take_leaving_island(&mut self, i: Island) -> Option<(Surface, Carrier)> {
        let k = self.leaving.iter().rposition(|entry| entry.island == Some(i) && entry.carrier.is_some())?;
        let entry = self.leaving.remove(k);
        self.retire_leaving_island(i);
        Some((entry.surface, entry.carrier?))
    }

    fn clear_bridges(&mut self) {
        let bars = &self.bars;
        for b in self.bridges.drain(..) {
            let _ = bars.Children().and_then(|c| c.Remove(&b.visual));
        }
    }

    fn remove_bridges_on(&mut self, pair: (Island, Island)) {
        let bars = &self.bars;
        self.bridges.retain(|b| {
            if same_bridge_seam(b.pair, pair) {
                let _ = bars.Children().and_then(|c| c.Remove(&b.visual));
                false
            } else {
                true
            }
        });
    }

    fn prune_bridges(&mut self, now: Instant, keep: bool) {
        if !keep {
            self.clear_bridges();
            return;
        }
        let bars = &self.bars;
        self.bridges.retain(|b| {
            if now < b.until {
                true
            } else {
                let _ = bars.Children().and_then(|c| c.Remove(&b.visual));
                false
            }
        });
    }

    /// Bring everything on this screen in line with the state.
    pub fn refresh(&mut self, st: &State, motion: Motion, shown: &Shown, dirty: u32) -> Result<()> {
        let now = Instant::now();
        self.prune_leaving(now);
        let dirty = dirty | std::mem::take(&mut self.deferred);
        let sh = self.gfx.shared.clone();
        let mine = |p: &Option<Panel>| p.clone().filter(|p| p.monitor == self.m.id);
        let (panel, menu, tip) = (mine(&shown.panel), mine(&shown.menu), mine(&shown.picker).or_else(|| mine(&shown.tip)));
        let grown = panel.as_ref().and_then(|p| Some((p.owner?, views::size(st, &sh, self.ctx, &p.what))));
        let places = layout::islands(st, &sh, self.ctx, grown);
        let edge = (0.5, 0.0);
        let pal = self.pal(st);
        let size = (self.m.w as f32, self.m.h as f32);
        let first = self.bar.is_empty();

        let mut old = std::mem::take(&mut self.bar);
        let fluid = !first && self.side == Side::Here && !motion.reduced && !self.capture_hidden && grown.is_none() && old.iter().all(|(_, s)| matches!(s.what, What::Island(_)));
        self.prune_bridges(now, fluid);
        let anchor = places.iter().find(|(i, _)| *i == Island::Pill).map(|(_, r)| *r);
        // A different source can take the same side of the pill. Keep its glass,
        // carrier and springs in flight; Surface::update cross-fades the content.
        // Leave genuine moves (e.g. Shot crossing the pill) with their own carrier.
        if let Some(pill) = anchor.filter(|_| fluid) {
            let old_center = old.iter().find(|(i, _)| *i == Island::Pill).map(|(_, s)| s.rect.cx());
            for &(into, r) in &places {
                if into == Island::Pill || old.iter().any(|(i, _)| *i == into) {
                    continue;
                }
                let Some((from, surface)) = old
                    .iter_mut()
                    .find(|(i, s)| *i != Island::Pill && self.visible_bar.contains(i) && !places.iter().any(|(j, _)| j == i) && old_center.is_some_and(|x| (s.rect.cx() < x) == (r.cx() < pill.cx())))
                else {
                    continue;
                };
                self.retire_leaving_island(into);
                self.remove_bridges_on(if r.cx() < pill.cx() { (into, Island::Pill) } else { (Island::Pill, into) });
                surface.glass.reflect(None, false, motion.follow())?;
                surface.glass.press(false, motion.feedback())?;
                for key in self.visible_bar.iter_mut().chain(self.carriers.iter_mut().map(|(k, _)| k)) {
                    if *key == *from {
                        *key = into;
                    }
                }
                *from = into;
            }
        }
        if fluid && (places.len() != old.len() || places.iter().zip(&old).any(|(a, b)| a.0 != b.0)) {
            let before: Vec<_> = old.iter().map(|(i, s)| (*i, s.rect)).collect();
            for (from, to, arriving) in [(&places, &before, true), (&before, &places, false)] {
                for pair in from.windows(2) {
                    let [(i, left), (j, right)] = pair else { continue };
                    let gap = right.x - left.right();
                    if !(0.0..=10.).contains(&gap) || (left.cy() - right.cy()).abs() > 3. || to.windows(2).any(|p| p[0].0 == *i && p[1].0 == *j) {
                        continue;
                    }
                    // A replacement in the same slot only needs one bridge.
                    if !arriving && to.windows(2).any(|p| p[0].0 == *i || p[1].0 == *j) {
                        continue;
                    }
                    let time = motion.popover().mul_f32(if arriving { 1.55 } else { 1.12 });
                    if !time.is_zero() {
                        self.remove_bridges_on((*i, *j));
                        let v = smooth_compose::play::join(&self.gfx, px(*left, self.scale), px(*right, self.scale), arriving, time)?;
                        self.bars.Children()?.InsertAtBottom(&v)?;
                        self.bridges.push(Bridge { pair: (*i, *j), visual: v, until: Instant::now() + time });
                    }
                }
            }
        }
        for (i, r) in &places {
            let what = panel.as_ref().map(|p| &p.what).filter(|_| grown.is_some_and(|(owner, _)| owner == *i)).cloned().unwrap_or(What::Island(*i));
            match old.iter().position(|b| b.0 == *i) {
                Some(k) => {
                    let (_, mut s) = old.remove(k);
                    let opens = matches!(s.what, What::Island(_)) && !matches!(what, What::Island(_));
                    // Growing swings a little, going back or docking compact islands does not overshoot.
                    let spring = if matches!(what, What::Island(_)) && r.w <= s.rect.w && r.h <= s.rect.h { motion.retreat() } else { motion.panel() };
                    let cx = Cx { gfx: &self.gfx, st, pal, motion, ctx: self.ctx, scale: self.scale };
                    s.update(&cx, &what, *r, dirty, spring)?;
                    if opens {
                        // Panels lie above the other islands.
                        if let Some((_, c)) = self.carriers.iter().find(|c| c.0 == *i) {
                            self.bars.Children()?.Remove(&c.visual)?;
                            self.bars.Children()?.InsertAtTop(&c.visual)?;
                        }
                    }
                    self.bar.push((*i, s));
                }
                None => {
                    if let Some((mut s, c)) = self.take_leaving_island(*i) {
                        if !matches!(what, What::Island(_)) {
                            self.bars.Children()?.Remove(&c.visual)?;
                            self.bars.Children()?.InsertAtTop(&c.visual)?;
                        }
                        if first || !self.shows_island(st, *i) {
                            let cx = Cx { gfx: &self.gfx, st, pal, motion, ctx: self.ctx, scale: self.scale };
                            s.update(&cx, &what, *r, views::topic::ALL, None)?;
                            c.stow()?;
                            s.glass.show()?;
                            self.visible_bar.retain(|x| *x != *i);
                        } else {
                            let update_spring = if !matches!(what, What::Island(_)) {
                                motion.panel()
                            } else if r.w <= s.rect.w && r.h <= s.rect.h {
                                motion.retreat()
                            } else {
                                motion.follow()
                            };
                            let cx = Cx { gfx: &self.gfx, st, pal, motion, ctx: self.ctx, scale: self.scale };
                            s.update(&cx, &what, *r, views::topic::ALL, update_spring)?;
                            let mut origin = px(*r, self.scale).center_point();
                            let (away, dock_spring) = if let Some(pill) = anchor.filter(|_| fluid && *i != Island::Pill) {
                                let direction = (pill.cx() - r.cx()).signum();
                                origin.0 += direction * r.w * 0.5 * self.scale;
                                (Away { x: direction * 12. * self.scale, y: 0., scale: 1. }, motion.follow())
                            } else {
                                (Away { x: 0., y: 0., scale: 1. }, motion.retreat())
                            };
                            c.enter(away, dock_spring, Duration::ZERO, motion.popover())?;
                            s.glass.pop_in(origin, motion.popover())?;
                            if !self.visible_bar.contains(i) {
                                self.visible_bar.push(*i);
                            }
                        }
                        self.carriers.push((*i, c));
                        self.bar.push((*i, s));
                    } else {
                        let cx = Cx { gfx: &self.gfx, st, pal, motion, ctx: self.ctx, scale: self.scale };
                        let s = Surface::new(&cx, &self.style, size, &what, *r, edge)?;
                        let c = Carrier::new(&self.gfx, &s.glass)?;
                        self.bars.Children()?.InsertAtTop(&c.visual)?;
                        if first || !self.shows_island(st, *i) {
                            c.stow()?;
                            s.glass.show()?;
                        } else {
                            let mut origin = px(*r, self.scale).center_point();
                            if let Some(pill) = anchor.filter(|_| fluid && *i != Island::Pill) {
                                let direction = (pill.cx() - r.cx()).signum();
                                origin.0 += direction * r.w * 0.5 * self.scale;
                                c.stow()?;
                                c.enter(Away { x: direction * 12. * self.scale, y: 0., scale: 1. }, motion.follow(), Duration::ZERO, motion.popover())?;
                            }
                            s.glass.pop_in(origin, motion.popover())?;
                            if !self.visible_bar.contains(i) {
                                self.visible_bar.push(*i);
                            }
                        }
                        self.carriers.push((*i, c));
                        self.bar.push((*i, s));
                    }
                }
            }
        }
        for (i, s) in old {
            let _ = s.glass.reflect(None, false, None);
            let was_visible = self.visible_bar.contains(&i);
            self.visible_bar.retain(|x| *x != i);
            let c = self.carriers.iter().position(|c| c.0 == i).map(|k| self.carriers.remove(k).1);
            let pop_time = island_pop_out_time(was_visible, self.capture_hidden, self.side, motion);
            s.glass.pop_out(pop_time)?;
            if s.glass.leaving() {
                if let (Some(pill), Some(carrier)) = (anchor.filter(|_| fluid && i != Island::Pill), c.as_ref()) {
                    carrier.leave(Away { x: (pill.cx() - s.rect.cx()).signum() * 12. * self.scale, y: 0., scale: 1. }, motion.retreat(), Duration::ZERO, pop_time)?;
                }
                self.retire_leaving_island(i);
                self.leaving.push(Leaving { island: Some(i), surface: s, carrier: c });
            } else if let Some(c) = c {
                let _ = self.bars.Children().and_then(|k| k.Remove(&c.visual));
            }
        }

        self.sync_bar_visibility(st, motion, None);
        let capture_hidden = self.capture_hidden;
        let cx = Cx { gfx: &self.gfx, st, pal, motion, ctx: self.ctx, scale: self.scale };

        // What floats: at most one popover, one sheet, one menu, one tooltip.
        let floating = |p: &Option<Panel>, sheet: bool| p.clone().filter(|p| grown.is_none() && in_the_middle(&p.what) == sheet);
        let rect_of = |p: &Panel| {
            let s = views::size(st, &sh, cx.ctx, &p.what);
            match &p.what {
                What::Start | What::Clips => layout::spotlight(cx.ctx, s),
                w if in_the_middle(w) => layout::middle(cx.ctx, s),
                What::Menu(_) => layout::at(st, cx.ctx, p.from.x, p.from.y, s),
                What::Tip(_) => layout::above(st, cx.ctx, p.from, s, 9.0),
                _ => layout::above(st, cx.ctx, p.from, s, 10.0),
            }
        };
        let slots = [(&mut self.pop, floating(&panel, false), edge), (&mut self.sheet, floating(&panel, true), (0.5, 0.5)), (&mut self.menu, menu, (0.0, 0.0)), (&mut self.tip, tip, edge)];
        for (slot, want, anchor) in slots {
            match (slot.as_mut(), want) {
                (Some(s), Some(p)) => {
                    let r = rect_of(&p);
                    let jump = matches!(p.what, What::Menu(_)) && s.what != p.what;
                    s.update(&cx, &p.what, r, dirty, if jump { None } else { motion.follow().filter(|_| s.what == p.what).or(motion.panel()) })?;
                }
                (None, Some(p)) => {
                    let r = rect_of(&p);
                    let s = Surface::new(&cx, &self.style, size, &p.what, r, anchor)?;
                    self.panels.Children()?.InsertAtTop(&s.glass.root)?;
                    let at = match &p.what {
                        What::Menu(_) => (p.from.x, p.from.y),
                        _ if anchor == (0.5, 0.5) => (r.cx(), r.cy()),
                        _ => (p.from.cx(), r.y),
                    };
                    s.glass.pop_in((at.0 * self.scale, at.1 * self.scale), motion.popover())?;
                    *slot = Some(s);
                }
                (Some(_), None) => {
                    let s = slot.take().unwrap();
                    let pop_time = if capture_hidden { Duration::ZERO } else { motion.popover().mul_f32(0.8) };
                    s.glass.pop_out(pop_time)?;
                    if s.glass.leaving() {
                        self.leaving.push(Leaving { island: None, surface: s, carrier: None });
                    } else {
                        let _ = self.panels.Children().and_then(|k| k.Remove(&s.glass.root));
                    }
                }
                (None, None) => {}
            }
        }
        self.mask(st);
        Ok(())
    }

    /// Take clicks exactly where there is glass.
    fn mask(&mut self, _st: &State) {
        let k = self.scale;
        let mut v: Vec<_> = vec![];
        for s in self.bar.iter().filter(|b| self.visible_bar.contains(&b.0)).map(|b| &b.1).chain([&self.pop, &self.sheet, &self.menu].into_iter().flatten()) {
            let r = px(s.rect, k);
            v.push((r.x as i32, r.y as i32, r.right() as i32, r.bottom() as i32, (views::radius(&s.what, s.rect.h) * k) as i32));
        }
        if v != self.region {
            win::region(self.input, &v);
            self.region = v;
        }
    }

    /// The places whose list changed under its chrome since anyone asked.
    pub fn swapped(&mut self) -> Vec<Slot> {
        let mut out = vec![];
        for (i, s) in &mut self.bar {
            if std::mem::take(&mut s.swapped) {
                out.push(Slot::Bar(*i));
            }
        }
        for (slot, s) in [(Slot::Pop, &mut self.pop), (Slot::Sheet, &mut self.sheet), (Slot::Menu, &mut self.menu)] {
            if let Some(s) = s {
                if std::mem::take(&mut s.swapped) {
                    out.push(slot);
                }
            }
        }
        if let Some(s) = &mut self.tip {
            s.swapped = false;
        }
        out
    }
    pub fn surface(&self, s: Slot) -> Option<&Surface> {
        match s {
            Slot::Menu => self.menu.as_ref(),
            Slot::Sheet => self.sheet.as_ref(),
            Slot::Pop => self.pop.as_ref(),
            Slot::Bar(i) => self.bar.iter().find(|b| b.0 == i).map(|b| &b.1),
        }
    }
    /// Do something to a surface that may paint.
    pub fn with<R>(&mut self, st: &State, motion: Motion, s: Slot, f: impl FnOnce(&Cx, &mut Surface) -> R) -> Option<R> {
        let cx = Cx { gfx: &self.gfx, st, pal: self.pal(st), motion, ctx: self.ctx, scale: self.scale };
        let surface = match s {
            Slot::Menu => self.menu.as_mut(),
            Slot::Sheet => self.sheet.as_mut(),
            Slot::Pop => self.pop.as_mut(),
            Slot::Bar(i) => self.bar.iter_mut().find(|b| b.0 == i).map(|b| &mut b.1),
        }?;
        Some(f(&cx, surface))
    }
    /// What is at a point, from the top layer down.
    pub fn hit(&self, _st: &State, x: f32, y: f32) -> Option<(Slot, Option<Place>)> {
        // Keep expanded islands above neighbours without allocating on each move.
        let slots = |open: bool| self.bar.iter().filter(move |(i, s)| self.visible_bar.contains(i) && matches!(s.what, What::Island(_)) != open).map(|(i, _)| Slot::Bar(*i));
        [Slot::Menu, Slot::Sheet, Slot::Pop].into_iter().chain(slots(true)).chain(slots(false)).find_map(|s| {
            let f = self.surface(s)?;
            let (lx, ly) = f.local(x, y)?;
            Some((s, f.page.hit(lx, ly)))
        })
    }
    pub fn spot(&self, s: Slot, p: Place) -> Option<(&Spot, Rect)> {
        let f = self.surface(s)?;
        Some((f.page.spot(p)?, f.page.place(p)?.offset(f.rect.x, f.rect.y)))
    }
    pub fn island(&self, i: Island) -> Option<Rect> {
        self.bar.iter().find(|b| b.0 == i).map(|b| b.1.rect)
    }
    /// Whether the island-mode glass has finished folding back into the compact pill. A sheet
    /// grows and shrinks by morphing the same glass, so it must not leave halfway through that
    /// retreat.
    pub fn island_at_rest(&self, now: Instant) -> bool {
        self.bar.iter().all(|(_, s)| matches!(s.what, What::Island(_)) && s.glass.settled(now))
    }

    pub fn levels(&self, v: &[f32; 5], time: Duration) {
        for (_, s) in &self.bar {
            s.page.levels(v, time);
        }
    }
    pub fn has_wave(&self) -> bool {
        self.bar.iter().any(|b| self.visible_bar.contains(&b.0) && b.1.page.has_wave())
    }

    /// Send islands over the edge (`false`) or bring them back (`true`), in a wave that starts at
    /// `from`, a place along the bar, or ends there. Returns how long the last one is on its way.
    fn carry(&self, _st: &State, motion: Motion, from: Option<f32>, which: impl Fn(Island) -> Option<bool>) -> Duration {
        let x = from.unwrap_or(self.ctx.w / 2.0);
        let dy = -76.0 * self.scale;
        let alone = self.side == Side::Pill;
        // A transient pill comes straight down from above itself.
        let far = |r: Rect| if alone { 0.0 } else { (r.x - x).max(x - r.right()).max(0.0) };
        let list: Vec<_> = self.bar.iter().filter_map(|(i, s)| Some((*i, s, &self.carriers.iter().find(|c| c.0 == *i)?.1, which(*i)?))).collect();
        let (first, last) = list.iter().map(|l| far(l.1.rect)).fold((f32::MAX, 0.0f32), |a, f| (a.0.min(f), a.1.max(f)));
        let mut longest = Duration::ZERO;
        for (_, s, c, on) in list {
            let f = far(s.rect);
            // Gathered under the pointer, from where they spread out.
            let pull = if alone { 0.0 } else { ((x - s.rect.cx()) * 0.24).clamp(-150.0, 150.0) * self.scale };
            let _ = if on {
                let after = motion.wave(f - first);
                // What grows from less swings further, so the place of the pointer stands out.
                let near = (1.0 - f / 600.0).max(0.0);
                c.enter(Away { x: pull, y: dy, scale: 0.66 - 0.36 * near }, motion.emerge(near), after, motion.content_out())
            } else {
                // The furthest go first, the last one is where the pointer was.
                let after = motion.wave((last - f) * 0.4);
                longest = longest.max(after);
                c.leave(Away { x: pull * 0.6, y: dy, scale: 0.72 }, motion.sink(), after, motion.popover())
            };
        }
        longest + motion.popover()
    }

    /// Step aside, or come back. `from`: where along the bar the pointer is, if it is on this screen.
    pub fn step_aside(&mut self, st: &State, motion: Motion, side: Side, from: Option<f32>) {
        let was = std::mem::replace(&mut self.side, side);
        if was == side {
            return;
        }
        let now = Instant::now();
        let was_visible = self.visible_bar.clone();
        let time = self.sync_bar_visibility(st, motion, from);
        if side != Side::Here {
            self.clear_bridges();
        }
        if side == Side::Gone {
            if self.kept_off {
                self.clear_leaving();
            }
            for (_, s) in &self.bar {
                let _ = s.glass.reflect(None, false, None);
            }
            self.ripples.clear();
            for slot in [Slot::Bar(Island::Pill), Slot::Bar(Island::Music), Slot::Bar(Island::Ai), Slot::Bar(Island::Shot), Slot::Pop, Slot::Sheet, Slot::Menu] {
                if let Some(s) = self.surface(slot) {
                    if let Slot::Bar(i) = slot {
                        if was_visible.contains(&i) && !motion.reduced && s.glass.settled(now) {
                            s.glass.freeze_refraction();
                        } else {
                            s.glass.clear_refraction();
                        }
                    } else {
                        s.glass.clear_refraction();
                    }
                }
            }
            // Gone from the screen altogether, so the system can hand it to the video or the game.
            self.hide_at = Some(now + time + Duration::from_millis(60));
            if !self.kept_off {
                win::raise(self.input);
            }
        } else if was == Side::Gone {
            for (_, s) in &self.bar {
                s.glass.clear_refraction();
            }
            self.wake();
        }
        self.mask(st);
    }
    pub fn capture_hidden(&mut self, hidden: bool, game: bool) {
        let hidden = hidden || game;
        if std::mem::replace(&mut self.capture_hidden, hidden) == hidden {
            return;
        }
        if hidden {
            for (_, s) in &self.bar {
                let _ = s.glass.reflect(None, false, None);
            }
            self.ripples.clear();
            self.clear_bridges();
            self.clear_leaving();
        }
        win::visible(self.show, !hidden && self.side != Side::Gone);
        win::visible(self.input, !hidden);
    }
    fn wake(&mut self) {
        if self.capture_hidden {
            return;
        }
        self.hide_at = None;
        win::visible(self.show, true);
        win::raise(self.show);
        win::raise(self.input);
    }
    /// Leave the edge to what is full screen: neither the pointer nor clicks end up with us there.
    pub fn keep_off(&mut self, st: &State, on: bool) {
        if std::mem::replace(&mut self.kept_off, on) != on {
            self.mask(st);
        }
    }
    fn output_bounds(&self) -> smooth_compose::optics::OutputBounds {
        smooth_compose::optics::OutputBounds { left: self.m.x, top: self.m.y, width: self.m.w, height: self.m.h }
    }
    fn ripple_screen(&self) -> RippleScreen {
        RippleScreen { hz: self.refresh_hz, output: self.output_bounds(), size_dip: (self.ctx.w, self.ctx.h), scale: self.scale, capture: self.live }
    }
    /// One-shot refracting Siri prism ripple along the top edge when waking a hidden island.
    pub fn drift(&mut self, dx: f32) {
        self.ripples.edge.drift(dx);
    }
    pub fn edge_wake(&mut self, motion: Motion, x: f32, impact: f32) {
        let time = motion.bloom().mul_f32(1.30 - impact * 0.23);
        let screen = self.ripple_screen();
        self.ripples.edge.edge_wake(screen, x, time);
    }
    /// Gather a live refracting Siri iridescent meniscus at top center while dwelling for preview.
    pub fn edge_dwell(&mut self, motion: Motion, x: f32, width: f32, time: Duration) {
        if !motion.reduced {
            let screen = self.ripple_screen();
            self.ripples.edge.edge_dwell(screen, x, width, time);
        }
    }
    /// Break surface tension into an outward dispersive refraction ripple as Control Center blooms open.
    pub fn edge_dwell_release(&mut self, motion: Motion) {
        let time = motion.bloom().mul_f32(0.92);
        self.ripples.edge.edge_dwell_release(time);
    }
    /// Smoothly relax an active dwell cue without disturbing a one-shot wake or burst ripple.
    pub fn edge_dwell_end(&mut self, motion: Motion, gentle: bool) {
        let time = if gentle { motion.popover() } else { Duration::ZERO };
        self.ripples.edge.edge_dwell_cancel(time);
    }
    pub fn edge_dwelling(&self) -> bool {
        self.ripples.edge.dwelling()
    }
    /// Would something of this size show here, with the pointer there on the desktop?
    pub fn touches(&self, (w, h): (f32, f32), at: (i32, i32)) -> bool {
        // As it leans, it takes a little more.
        let (x, y, r) = (at.0 - self.m.x, at.1 - self.m.y, (w.max(h) * self.scale) as i32 + 40);
        x > -r && x < self.m.w + r && y > -r && y < self.m.h + r
    }
    /// Something of the stash hangs on the pointer. Screens next to each other show their part of it.
    pub fn hold(&mut self, motion: Motion, b: &Bitmap, size: (f32, f32), at: (i32, i32), lean: f32) -> Result<()> {
        let k = self.scale;
        if self.held.is_none() {
            if !self.touches(size, at) {
                return Ok(());
            }
            let (w, h) = ((size.0 * k).round(), (size.1 * k).round());
            // By its lower part, so that the place it goes to can be seen.
            let v = Held::new(&self.gfx, b, (w, h), (w / 2.0, h * 0.86), k, motion.follow())?;
            self.panels.Children()?.InsertAtTop(&v.root)?;
            self.held = Some(v);
            // Over windows that stay on top as well.
            self.raise();
        }
        let v = self.held.as_ref().unwrap();
        v.at((at.0 - self.m.x) as f32, (at.1 - self.m.y) as f32)?;
        v.lean(lean, motion.swing())
    }
    /// The button is up. What was held goes into the program below, or is gone at once.
    pub fn let_go(&mut self, motion: Motion, gently: bool) {
        let Some(v) = self.held.take() else { return };
        let time = if gently { motion.popover() } else { Duration::ZERO };
        if !time.is_zero() {
            let _ = v.leave(motion.retreat(), time);
        }
        self.fading_drags.push((v.root, Instant::now() + time));
    }
    pub fn end_flight(&mut self) -> bool {
        let Some(v) = self.shot_flight.take() else { return false };
        let _ = self.panels.Children().and_then(|c| c.Remove(&v));
        true
    }
    /// The picture of a screenshot flies from the pointer into the pill. Says when it is there; `None`
    /// if it cannot go.
    pub fn fly(&mut self, st: &State, motion: Motion, f: &Flight) -> Option<Duration> {
        st.shot?;
        let (b, at) = (&f.picture, f.at);
        let time = motion.flight();
        let k = self.scale;
        let target =
            [Island::Shot, Island::Pill].into_iter().find_map(|i| self.surface(Slot::Bar(i)).filter(|s| !time.is_zero() && self.visible_bar.contains(&i) && matches!(s.what, What::Island(_))))?;
        let pill = target.rect;
        let to = px(views::bar::shot_place(st)?.offset(pill.x, pill.y), k);
        // As large as the pointer can hold, and all of it on the screen.
        let w = (f.width * k).min(self.m.w as f32 / 3.0);
        let h = w * to.h / to.w;
        let on = |at: i32, size: f32, all: i32| (at as f32 - size / 2.0).clamp(12.0 * k, (all as f32 - size - 12.0 * k).max(12.0 * k));
        let from = rect(on(at.0 - self.m.x, w, self.m.w), on(at.1 - self.m.y, h, self.m.h), w, h);
        let v = smooth_compose::play::fly(&self.gfx, b, k, from, to, views::bar::SHOT_ROUND * k, f.fresh, time).ok()?;
        self.panels.Children().and_then(|c| c.InsertAtTop(&v)).ok()?;
        self.shot_flight = Some(v);
        Some(time)
    }
    /// Something has landed in an island: it gives way and sends a refracting chromatic ripple around its rim.
    pub fn land(&mut self, i: Island, motion: Motion) {
        let Some((r, radius)) = self.surface(Slot::Bar(i)).filter(|_| !motion.reduced && !self.capture_hidden && !self.kept_off && self.visible_bar.contains(&i)).map(|s| {
            let _ = s.glass.press(true, None).and_then(|_| s.glass.press(false, motion.bounce()));
            (s.rect, views::radius(&s.what, s.rect.h))
        }) else {
            return;
        };
        let time = motion.bloom().mul_f32(1.15);
        let screen = self.ripple_screen();
        self.ripples.land.pill_land(screen, r, radius, time);
    }
    pub fn background_changed(&mut self, now: Instant) {
        self.optics.invalidate_quiet(now);
    }

    /// The only live sampling pass, after input and layout have settled for this turn.
    fn update_optics(&mut self, now: Instant, active: bool, expanded: bool) {
        use monolith_session::{Demand, OpticalPass};
        // Only local geometry changes may bypass this monitor's sampling interval.
        let slots = [Slot::Bar(Island::Pill), Slot::Bar(Island::Music), Slot::Bar(Island::Ai), Slot::Bar(Island::Shot), Slot::Pop, Slot::Sheet, Slot::Menu];
        // Carrier opacity is independent of Glass::visible(). Only sample the
        // islands actually on screen during a transient ambient peek.
        let live = |slot| samples_slot(self.side, &self.visible_bar, slot);
        let shapes = slots.map(|slot| self.surface(slot).filter(|_| live(slot)).map(|s| s.glass.target()));
        let changed = std::mem::replace(&mut self.optical_shapes, shapes) != shapes;
        let demand = match self.side {
            _ if !active || !self.live => Demand::Suspended,
            Side::Gone => Demand::Hidden,
            _ if expanded => {
                let mut active = slots.into_iter().filter(|slot| live(*slot)).filter_map(|slot| self.surface(slot)).filter(|s| s.glass.has_refraction()).peekable();
                if active.peek().is_some() && active.all(|s| s.glass.quiet_refraction()) {
                    Demand::ExpandedQuiet
                } else {
                    Demand::Expanded
                }
            }
            _ if !self.visible_bar.is_empty() && self.bar.iter().filter(|(i, _)| self.visible_bar.contains(i)).all(|(_, s)| s.glass.quiet_refraction()) => Demand::Quiet,
            _ => Demand::Compact,
        };
        let pass = self.optics.schedule(now, demand, changed);
        if demand == Demand::Suspended {
            for entry in &self.leaving {
                if entry.surface.glass.has_refraction() {
                    entry.surface.glass.clear_refraction();
                }
            }
        }
        if pass == OpticalPass::Idle && (demand == Demand::Suspended || demand == Demand::Hidden) {
            return;
        }
        let output = self.output_bounds();
        for slot in slots {
            let Some(s) = self.surface(slot) else { continue };
            if pass == OpticalPass::Clear || !live(slot) {
                if s.glass.has_refraction() {
                    s.glass.clear_refraction();
                }
                continue;
            }
            // A completion wakes the message loop, but never schedules another capture.
            let request = pass != OpticalPass::Idle;
            if request || s.glass.has_refraction() {
                let _ = s.glass.refract(now, output, request);
            }
        }
    }

    /// Finish what was scheduled. Returns when to look again.
    pub fn tick(&mut self, now: Instant, active: bool, expanded: bool) -> Option<Instant> {
        self.update_optics(now, active, expanded);
        let mut next = self.optics.deadline();
        let mut soon = |t: Option<Instant>| {
            if let Some(t) = t {
                next = Some(next.map_or(t, |n| n.min(t)));
            }
        };
        if active && !self.capture_hidden && !self.kept_off {
            soon(self.ripples.tick(now));
        } else {
            self.ripples.clear();
        }
        for s in self.bar.iter_mut().map(|b| &mut b.1).chain([&mut self.pop, &mut self.sheet, &mut self.menu, &mut self.tip].into_iter().flatten()) {
            soon(s.tick(now));
        }
        let bars = &self.bars;
        let panels = &self.panels;
        self.leaving.retain_mut(|entry| {
            let t = entry.surface.tick(now);
            soon(t);
            // A surface on its way out lives until its glass is hidden.
            let keep = entry.surface.glass.leaving();
            if !keep {
                let _ = match &entry.carrier {
                    Some(c) => bars.Children().and_then(|k| k.Remove(&c.visual)),
                    None => panels.Children().and_then(|k| k.Remove(&entry.surface.glass.root)),
                };
            }
            keep
        });
        let side = self.side;
        let capture_hidden = self.capture_hidden;
        self.bridges.retain(|b| {
            if active && side == Side::Here && !expanded && !capture_hidden && now < b.until {
                soon(Some(b.until));
                true
            } else {
                let _ = bars.Children().and_then(|c| c.Remove(&b.visual));
                false
            }
        });
        self.fading_drags.retain(|(v, t)| {
            if now >= *t {
                let _ = panels.Children().and_then(|c| c.Remove(v));
            }
            now < *t
        });
        soon(self.fading_drags.iter().map(|f| f.1).min());
        if self.hide_at.is_some_and(|t| now >= t) {
            self.hide_at = None;
            self.ripples.clear();
            self.clear_bridges();
            self.clear_leaving();
            win::visible(self.show, false);
            for (_, s) in &self.bar {
                s.glass.clear_refraction();
            }
        }
        soon(self.hide_at);
        next
    }
    pub fn raise(&self) {
        if self.side != Side::Gone {
            win::raise(self.show);
            win::raise(self.input);
        } else if !self.kept_off {
            win::raise(self.input);
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        crate::drop::refuse(self.input);
        win::destroy(self.input);
        win::destroy(self.show);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ripple_completion_survives_quick_release_and_clear() -> Result<()> {
        let gfx = crate::test_gfx()?;
        let (tx, rx) = std::sync::mpsc::channel();
        gfx.start_optics(move || {
            let _ = tx.send(());
        });
        let parent = gfx.compositor.CreateContainerVisual()?;
        let mut stage = RippleStage::new(&gfx, &parent)?;
        let screen = RippleScreen { hz: 144, output: smooth_compose::optics::OutputBounds { left: 0, top: 0, width: 800, height: 600 }, size_dip: (800., 600.), scale: 1., capture: false };
        let duration = Duration::from_secs(3);
        stage.edge.edge_dwell(screen, 400., 240., duration);
        assert!(stage.tick(Instant::now()).is_some());
        stage.edge.edge_dwell_release(duration);
        assert!(!stage.edge.dwelling());
        rx.recv_timeout(duration).unwrap();
        // Discard the completed dwell, then upload the release through the real composition layer.
        assert!(stage.tick(Instant::now()).is_some());
        rx.recv_timeout(duration).unwrap();
        assert!(stage.tick(Instant::now()).is_some());
        assert!(stage.edge.active());
        stage.clear();
        assert!(stage.tick(Instant::now()).is_none());
        Ok(())
    }

    #[test]
    fn panel_ownership_follows_the_entry_point() {
        let limits = What::Widget(Island::Ai);
        assert_eq!(panel_owner(&What::AiActivity, None), Some(Island::Ai));
        assert_eq!(panel_owner(&limits, Some(Island::Ai)), Some(Island::Ai));
        assert_eq!(panel_owner(&limits, Some(Island::Pill)), Some(Island::Pill));
        for what in [What::Control, What::Code, What::Widget(Island::Cpu), What::Widget(Island::Memory), What::Widget(Island::Disk), What::Widget(Island::Network), What::Widget(Island::Ai)] {
            assert_eq!(panel_owner(&what, None), Some(Island::Pill));
        }
        assert_eq!(panel_owner(&What::Music, None), Some(Island::Music));
        assert_eq!(panel_owner(&What::Shot, None), Some(Island::Shot));
        assert_eq!(panel_owner(&What::Start, None), None);
        assert_eq!(panel_owner(&What::Clips, None), None);
        assert_eq!(panel_owner(&What::Settings(Page::General), None), None);
        assert!(in_the_middle(&What::Start) && in_the_middle(&What::Clips) && in_the_middle(&What::Settings(Page::General)));
    }
    #[test]
    fn the_bar_leaves_only_when_nobody_needs_it() {
        let away = Scene { away: true, ..Default::default() };
        assert_eq!(Side::of(Scene { news: true, middle: true, ..Default::default() }), Side::Here);
        assert_eq!(Side::of(away), Side::Gone);
        assert_eq!(Side::of(Scene { revealed: true, ..away }), Side::Here);
        assert_eq!(Side::of(Scene { used: true, news: true, ..away }), Side::Here);
        assert_eq!(Side::of(Scene { news: true, middle: true, ..away }), Side::Pill);
        assert_eq!(Side::of(Scene { middle: true, ..away }), Side::Panel);
        assert!(Side::Pill.shows_pill() && !Side::Panel.shows_pill());
    }

    #[test]
    fn bridge_seams_dedupe_same_side_without_colliding_across_pill() {
        assert!(same_bridge_seam((Island::Music, Island::Pill), (Island::Music, Island::Pill)));
        assert!(same_bridge_seam((Island::Music, Island::Pill), (Island::Shot, Island::Pill)));
        assert!(same_bridge_seam((Island::Pill, Island::Ai), (Island::Pill, Island::Shot)));
        assert!(!same_bridge_seam((Island::Music, Island::Pill), (Island::Pill, Island::Ai)));
        assert!(!same_bridge_seam((Island::Shot, Island::Pill), (Island::Pill, Island::Ai)));
        assert!(!same_bridge_seam((Island::Music, Island::Pill), (Island::Pill, Island::Shot)));
    }

    #[test]
    fn hidden_or_reduced_departures_do_not_schedule_fade_out() {
        let normal = Motion::default();
        let reduced = Motion { reduced: true, ..Default::default() };
        assert_eq!(island_pop_out_time(true, false, Side::Here, normal), normal.popover());
        assert_eq!(island_pop_out_time(true, false, Side::Pill, normal), normal.popover());
        assert!(island_pop_out_time(false, false, Side::Pill, normal).is_zero());
        assert!(island_pop_out_time(true, true, Side::Here, normal).is_zero());
        assert!(island_pop_out_time(true, false, Side::Gone, normal).is_zero());
        assert!(island_pop_out_time(true, false, Side::Here, reduced).is_zero());
    }

    #[test]
    fn glass_and_carrier_reverse_cleanly_on_rapid_reappear_and_sleep_when_settled() -> Result<()> {
        let gfx = crate::test_gfx()?;
        let glass = smooth_compose::Glass::new(&gfx, (800., 600.))?;
        let carrier = Carrier::new(&gfx, &glass)?;
        let motion = Motion::default();
        let time = motion.popover();
        glass.pop_in((400., 28.), time)?;
        assert!(glass.visible() && !glass.leaving());

        // Start leaving, then reverse mid-flight: same glass & carrier come back without lingering fade deadline.
        glass.pop_out(time)?;
        carrier.leave(Away { x: 12., y: 0., scale: 1. }, motion.retreat(), Duration::ZERO, time)?;
        assert!(!glass.visible() && glass.leaving());
        carrier.enter(Away { x: 12., y: 0., scale: 1. }, motion.follow(), Duration::ZERO, time)?;
        glass.pop_in((400., 28.), time)?;
        assert!(glass.visible() && !glass.leaving());
        assert!(glass.tick(Instant::now())?.is_none());

        // Reduced motion hides immediately with no pending tick deadline.
        let reduced = Motion { reduced: true, ..Default::default() };
        glass.pop_out(reduced.popover())?;
        assert!(!glass.visible() && !glass.leaving());
        assert!(glass.tick(Instant::now())?.is_none());

        // Synchronous land press followed immediately by bounce release completes cleanly.
        glass.show()?;
        glass.press(true, None)?;
        glass.press(false, motion.bounce())?;
        Ok(())
    }
}

#[cfg(test)]
mod swap_tests {
    use super::*;

    fn ensure_window_class() {
        static REGISTER: std::sync::Once = std::sync::Once::new();
        REGISTER.call_once(|| {
            let _ = win::register();
        });
    }

    fn fixture_state() -> State {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        State::new(Default::default(), look)
    }

    fn playing_track(title: &str) -> smooth_platform::media::Track {
        smooth_platform::media::Track {
            app: "Spotify".into(),
            title: title.into(),
            artist: "M83".into(),
            cover: None,
            playing: true,
            position: 0.0,
            duration: 180.0,
            at: Instant::now(),
            can_next: true,
            can_prev: true,
            sources: 1,
        }
    }

    fn active_ai() -> monolith_bridge::Activity {
        monolith_bridge::Activity { active: 1, attention: false, seconds: 42, tokens: Some(1200) }
    }

    fn active_shot(id: u64) -> Shot {
        Shot { id, until: Instant::now() + Duration::from_secs(10), away: false }
    }

    fn test_overlay(st: &State) -> Result<Overlay> {
        ensure_window_class();
        let gfx = crate::test_gfx()?;
        let monitor = Monitor { id: 1, name: String::new(), x: -4000, y: -4000, w: 1920, h: 1080, scale: 1.0, primary: true };
        Overlay::new(&gfx, st, &monitor, false)
    }

    fn bar_islands(o: &Overlay) -> Vec<Island> {
        o.bar.iter().map(|(i, _)| *i).collect()
    }

    fn com_id(v: &ContainerVisual) -> usize {
        v.cast::<IUnknown>().expect("COM IUnknown identity").as_raw() as usize
    }

    /// Holds strong COM references so neither carrier nor glass can be freed and reallocated
    /// at the same address across refreshes.
    struct SlotCom {
        carrier: ContainerVisual,
        glass: ContainerVisual,
    }

    impl SlotCom {
        fn of(o: &Overlay, island: Island) -> Self {
            let carrier = o.carriers.iter().find(|(i, _)| *i == island).unwrap_or_else(|| panic!("missing carrier for {island:?}")).1.visual.clone();
            let glass = o.bar.iter().find(|(i, _)| *i == island).unwrap_or_else(|| panic!("missing surface for {island:?}")).1.glass.root.clone();
            Self { carrier, glass }
        }

        fn carrier_id(&self) -> usize {
            com_id(&self.carrier)
        }

        fn glass_id(&self) -> usize {
            com_id(&self.glass)
        }

        fn assert_same(&self, other: &Self, label: &str) {
            assert_eq!(self.carrier_id(), other.carrier_id(), "{label}: Carrier COM identity changed");
            assert_eq!(self.glass_id(), other.glass_id(), "{label}: Glass COM identity changed");
        }
    }

    fn assert_left_input_targets(o: &Overlay, st: &State, expected: Island) {
        let rect = o.island(expected).unwrap_or_else(|| panic!("missing rect for {expected:?}"));
        let (slot, place) = o.hit(st, rect.cx(), rect.cy()).expect("left island should hit");
        assert_eq!(slot, Slot::Bar(expected));
        let (spot, _) = o.spot(slot, place.expect("island should have clickable spot")).expect("missing spot");
        match expected {
            Island::Music => assert!(matches!(spot.act, Act::Toggle(What::Music))),
            Island::Shot => assert!(matches!(spot.act, Act::Open(What::Shot))),
            other => panic!("unexpected left island {other:?}"),
        }
    }

    #[test]
    fn same_side_fluid_swap_reuses_carrier_and_glass_in_place() -> Result<()> {
        let mut st = fixture_state();
        st.track = Some(playing_track("Midnight City"));
        st.stats.activity = Some(active_ai());
        let motion = Motion::default();
        let shown = Shown::default();
        let mut o = test_overlay(&st)?;

        // Initial 3-island bar: [Music, Pill, Ai].
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);
        let left_com = SlotCom::of(&o, Island::Music);
        let pill_com = SlotCom::of(&o, Island::Pill);
        let right_com = SlotCom::of(&o, Island::Ai);

        // Left-side compact swap: [Music, Pill, Ai] -> [Shot, Pill, Ai] reuses left Carrier & Glass.
        st.shot = Some(active_shot(1));
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Shot, Island::Pill, Island::Ai]);
        SlotCom::of(&o, Island::Shot).assert_same(&left_com, "left swap Music -> Shot");
        SlotCom::of(&o, Island::Pill).assert_same(&pill_com, "Pill during left swap");
        SlotCom::of(&o, Island::Ai).assert_same(&right_com, "Ai during left swap");
        assert!(o.leaving.is_empty());
        assert!(o.bridges.is_empty());
        assert_eq!(o.carriers.len(), 3);
        assert_eq!(o.visible_bar.len(), 3);
        assert!(o.visible_bar.contains(&Island::Shot) && !o.visible_bar.contains(&Island::Music));
        assert_eq!(o.region.len(), 3);
        assert_eq!(o.bars.Children()?.Count()?, 3);
        assert_eq!(o.surface(Slot::Bar(Island::Shot)).unwrap().what, What::Island(Island::Shot));
        assert_left_input_targets(&o, &st, Island::Shot);

        // Right-side compact swap: lower AI priority to a hold so Shot claims right slot [Music, Pill, Shot].
        st.shot = None;
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);
        SlotCom::of(&o, Island::Music).assert_same(&left_com, "left swap Shot -> Music");

        st.stats.activity = None;
        st.ai_hold_until = Some(Instant::now() + Duration::from_secs(10));
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);

        st.shot = Some(active_shot(2));
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Shot]);
        SlotCom::of(&o, Island::Shot).assert_same(&right_com, "right swap Ai -> Shot");
        SlotCom::of(&o, Island::Music).assert_same(&left_com, "Music during right swap");
        SlotCom::of(&o, Island::Pill).assert_same(&pill_com, "Pill during right swap");
        assert!(o.leaving.is_empty());
        assert!(o.bridges.is_empty());
        assert_eq!(o.bars.Children()?.Count()?, 3);

        // Opposite-side replacement ([Music, Pill] -> [Pill, Ai]) must NOT steal the other side's Carrier/Glass.
        st.shot = None;
        st.ai_hold_until = None;
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill]);
        let settled = Instant::now() + Duration::from_secs(2);
        assert_eq!(o.tick(settled, true, false), None);

        let music_only_com = SlotCom::of(&o, Island::Music);
        st.track = None;
        st.stats.activity = Some(active_ai());
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Pill, Island::Ai]);
        let new_ai_com = SlotCom::of(&o, Island::Ai);
        assert_ne!(new_ai_com.carrier_id(), music_only_com.carrier_id(), "opposite-side island must not reuse left Carrier");
        assert_ne!(new_ai_com.glass_id(), music_only_com.glass_id(), "opposite-side island must not reuse left Glass");
        Ok(())
    }

    #[test]
    fn repeated_reverse_swaps_avoid_stale_input_leaving_or_bridges_and_settle_idle() -> Result<()> {
        let mut st = fixture_state();
        st.stats.activity = Some(active_ai());
        let motion = Motion::default();
        let shown = Shown::default();
        let mut o = test_overlay(&st)?;

        // Seed a departing Shot in `leaving` and a live left-seam bridge before the first swap.
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Pill, Island::Ai]);

        st.shot = Some(active_shot(1));
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Shot, Island::Pill, Island::Ai]);

        st.shot = None;
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Pill, Island::Ai]);
        assert!(o.leaving.iter().any(|entry| entry.island == Some(Island::Shot)));

        st.track = Some(playing_track("Midnight City"));
        o.refresh(&st, motion, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);
        assert!(!o.bridges.is_empty(), "expected active left-seam bridge before swap");
        assert!(o.leaving.iter().any(|entry| entry.island == Some(Island::Shot)), "expected in-flight leaving Shot before swap");

        let left_com = SlotCom::of(&o, Island::Music);
        let pill_com = SlotCom::of(&o, Island::Pill);
        let right_com = SlotCom::of(&o, Island::Ai);

        // Continuously reverse the left slot 6 times mid-flight, with hover/press input primed beforehand.
        for step in 0..6 {
            let current_left = bar_islands(&o)[0];
            if let Some(surface) = o.surface(Slot::Bar(current_left)) {
                let pt = px(surface.rect, o.scale).center_point();
                surface.glass.reflect(Some(pt), true, motion.follow())?;
                surface.glass.press(true, None)?;
            }

            let want_shot = step % 2 == 0;
            st.shot = want_shot.then(|| active_shot(10 + step as u64));
            o.refresh(&st, motion, &shown, views::topic::ALL)?;

            let expected_left = if want_shot { Island::Shot } else { Island::Music };
            assert_eq!(bar_islands(&o), [expected_left, Island::Pill, Island::Ai]);
            SlotCom::of(&o, expected_left).assert_same(&left_com, "left slot across reverse swaps");
            SlotCom::of(&o, Island::Pill).assert_same(&pill_com, "Pill across reverse swaps");
            SlotCom::of(&o, Island::Ai).assert_same(&right_com, "Ai across reverse swaps");

            assert!(o.leaving.is_empty(), "stale leaving entries must not accumulate at step {step}");
            assert!(o.bridges.is_empty(), "stale bridges must not accumulate at step {step}");
            assert_eq!(o.carriers.len(), 3);
            assert_eq!(o.visible_bar.len(), 3);
            assert_eq!(o.region.len(), 3);
            assert_eq!(o.bars.Children()?.Count()?, 3);
            let s = o.surface(Slot::Bar(expected_left)).unwrap();
            assert_eq!(s.what, What::Island(expected_left));
            assert!(s.glass.visible() && !s.glass.leaving());
            assert_left_input_targets(&o, &st, expected_left);
        }

        // After settling, all cross-fade pages and springs complete and `tick` returns None (idle).
        let settled = Instant::now() + Duration::from_secs(2);
        assert_eq!(o.tick(settled, true, false), None);
        assert!(o.island_at_rest(settled));
        assert!(o.leaving.is_empty());
        assert!(o.bridges.is_empty());
        assert_eq!(o.bars.Children()?.Count()?, 3);
        for (_, s) in &o.bar {
            assert!(s.glass.visible() && !s.glass.leaving() && s.glass.settled(settled));
            assert_eq!(s.glass.content.Children()?.Count()?, 1);
            assert_eq!(s.glass.above.Children()?.Count()?, 1);
        }
        assert_eq!(o.tick(settled + Duration::from_secs(1), true, false), None);
        Ok(())
    }

    #[test]
    fn reduced_motion_swaps_leave_no_residual_motion_or_timers() -> Result<()> {
        let mut st = fixture_state();
        st.track = Some(playing_track("Midnight City"));
        st.stats.activity = Some(active_ai());
        let normal = Motion::default();
        let reduced = Motion { reduced: true, ..Default::default() };
        let shown = Shown::default();
        let mut o = test_overlay(&st)?;

        // Pure reduced-motion swaps settle immediately with zero leaving, bridges, or tick deadlines.
        o.refresh(&st, reduced, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);

        for want_shot in [true, false] {
            st.shot = want_shot.then(|| active_shot(20));
            o.refresh(&st, reduced, &shown, views::topic::ALL)?;
            let expected_left = if want_shot { Island::Shot } else { Island::Music };
            assert_eq!(bar_islands(&o), [expected_left, Island::Pill, Island::Ai]);

            let now = Instant::now();
            assert!(o.leaving.is_empty());
            assert!(o.bridges.is_empty());
            assert_eq!(o.bars.Children()?.Count()?, 3);
            assert!(o.island_at_rest(now));
            assert_eq!(o.tick(now, true, false), None);
            for (_, s) in &o.bar {
                assert!(s.glass.visible() && !s.glass.leaving() && s.glass.settled(now));
                assert_eq!(s.glass.content.Children()?.Count()?, 1);
                assert_eq!(s.glass.above.Children()?.Count()?, 1);
            }
            assert_left_input_targets(&o, &st, expected_left);
        }

        // Switching from active fluid motion (bridge + in-flight swap) into reduced motion clears all residual motion immediately.
        st.track = None;
        st.shot = None;
        o.refresh(&st, reduced, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Pill, Island::Ai]);

        st.track = Some(playing_track("Midnight City"));
        o.refresh(&st, normal, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);
        assert!(!o.bridges.is_empty());

        st.shot = Some(active_shot(21));
        o.refresh(&st, reduced, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Shot, Island::Pill, Island::Ai]);
        let now = Instant::now();
        assert!(o.leaving.is_empty());
        assert!(o.bridges.is_empty());
        assert_eq!(o.bars.Children()?.Count()?, 3);
        assert!(o.island_at_rest(now));
        assert_eq!(o.tick(now, true, false), None);

        // Also verify mid-flight fluid swap (active spring + cross-fade) followed immediately by reduced-motion swap.
        st.shot = None;
        o.refresh(&st, normal, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Music, Island::Pill, Island::Ai]);

        st.shot = Some(active_shot(22));
        o.refresh(&st, reduced, &shown, views::topic::ALL)?;
        assert_eq!(bar_islands(&o), [Island::Shot, Island::Pill, Island::Ai]);
        let now = Instant::now();
        assert!(o.leaving.is_empty());
        assert!(o.bridges.is_empty());
        assert_eq!(o.bars.Children()?.Count()?, 3);
        assert!(o.island_at_rest(now));
        assert_eq!(o.tick(now, true, false), None);
        for (_, s) in &o.bar {
            assert!(s.glass.visible() && !s.glass.leaving() && s.glass.settled(now));
            assert_eq!(s.glass.content.Children()?.Count()?, 1);
            assert_eq!(s.glass.above.Children()?.Count()?, 1);
        }
        Ok(())
    }
}
