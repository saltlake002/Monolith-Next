//! iOS 27 / macOS 27 "Obsidian-to-Liquid-Glass" compact desktop:
//! Top-anchored deep OLED black smoothly melting downward into progressive optical blur
//! and crystal-clear refractive Liquid Glass with floating frosted-crystal controls.

mod telemetry;

use super::bar;
use crate::{state::*, ui::*};
use smooth_compose::painter::Shared;
use smooth_compose::Shape;
use smooth_core::{
    color::{rgb, Color},
    config::Island,
    date::minutes,
    i18n::tr,
    rect, Rect,
};
use smooth_platform::media::Cmd;

/// Concentric geometry: outer sheet R = 36.0, outer inset = 16.0 -> inner platter R = 20.0.
const R_PLATTER: f32 = 20.0;

/// Luminous iOS 27 ink palette: because the material anchors from deep OLED black at the top
/// into smoked-to-clear Liquid Glass at the bottom (identical in both Dark and Light OS themes,
/// just like Apple's iOS 27 / macOS 27 Siri AI floating sheets), foreground ink is always crisp luminous white.
const INK_PRIMARY: Color = Color::WHITE;

#[inline]
fn ink_secondary() -> Color {
    Color::WHITE.alpha(0.68)
}

#[inline]
fn ink_live() -> Color {
    rgb(0x34d399)
}

#[inline]
fn ink_warn() -> Color {
    rgb(0xfbbf24)
}

struct ControlLayout {
    head: Rect,
    btns: [Rect; 3],
    cpu: Rect,
    gpu: Rect,
    ai: Rect,
    media: Rect,
    display: Rect,
}

impl ControlLayout {
    fn of(area: Rect) -> Self {
        let mut a = area.inset(16.0, 16.0);
        let mut head = a.cut_top(32.0);
        let close = head.cut_right(38.0).center(32.0, 32.0);
        let settings = head.cut_right(38.0).center(32.0, 32.0);
        let search = head.cut_right(38.0).center(32.0, 32.0);
        a.cut_top(12.0);
        let sensors = a.cut_top(88.0);
        let cols = sensors.columns(2, 10.0);
        a.cut_top(10.0);
        let ai = a.cut_top(64.0);
        a.cut_top(10.0);
        let media = a.cut_top(110.0);
        a.cut_top(10.0);
        let display = a.cut_top(60.0);
        Self { head, btns: [close, settings, search], cpu: cols[0], gpu: cols[1], ai, media, display }
    }
}

/// Inner floating glass controls inside Control Center for secondary 3D bevel refraction & frosted cushions.
pub fn sub_lenses(area: Rect) -> Vec<Shape> {
    let l = ControlLayout::of(area);
    let mut out = Vec::with_capacity(8);
    for b in l.btns {
        out.push(Shape { rect: b, radius: 16.0 });
    }
    for r in [l.cpu, l.gpu, l.ai, l.media, l.display] {
        out.push(Shape { rect: r, radius: R_PLATTER });
    }
    out
}

fn live(st: &State) -> bool {
    st.stats.activity.is_some_and(|a| a.active > 0 || a.attention)
}

fn agent(st: &State) -> &'static str {
    match st.stats.tasks {
        Some(t) if t.codex > 0 && t.gemini > 0 => "Codex + Gemini",
        Some(t) if t.codex > 0 => "Codex",
        Some(t) if t.gemini > 0 => "Gemini",
        _ => "AI",
    }
}

fn phase(st: &State) -> &'static str {
    bar::task_label(st).unwrap_or_else(|| match st.stats.activity {
        None => tr("Offline"),
        Some(a) if a.attention => tr("Needs attention"),
        Some(a) if a.active > 0 => tr("Running"),
        _ => tr("Idle"),
    })
}

fn elapsed(st: &State) -> String {
    let Some(a) = st.stats.activity.filter(|a| a.active > 0) else { return String::new() };
    let s = a.seconds;
    if s < 3600 {
        format!("{:02}:{:02}", s / 60, s % 60)
    } else {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

/// Optical floating white typography: crisp micro-elevation shadow ensures effortless legibility
/// across both the top OLED black zone and the clear refractive bottom Liquid Glass zone.
fn ltext(ui: &Ui, s: &str, r: Rect, size: f32, weight: u16, col: Color) {
    let back = Color::BLACK.alpha(0.42 * col.a);
    ui.text(s, r.offset(0.0, 0.75), size, weight, back);
    ui.text(s, r, size, weight, col);
}

fn lright(ui: &Ui, s: &str, r: Rect, size: f32, weight: u16, col: Color) {
    let back = Color::BLACK.alpha(0.42 * col.a);
    ui.right(s, r.offset(0.0, 0.75), size, weight, back);
    ui.right(s, r, size, weight, col);
}

fn lcenter(ui: &Ui, s: &str, r: Rect, size: f32, weight: u16, col: Color) {
    let back = Color::BLACK.alpha(0.42 * col.a);
    ui.center(s, r.offset(0.0, 0.75), size, weight, back);
    ui.center(s, r, size, weight, col);
}

fn licon(ui: &Ui, glyph: char, r: Rect, size: f32, col: Color) {
    let back = Color::BLACK.alpha(0.38 * col.a);
    ui.p.icon(glyph, r.offset(0.0, 0.7), size, back);
    ui.p.icon(glyph, r, size, col);
}

/// Short-lived states keep their detailed pill layouts from the wide bar. Active AI, playing
/// music and the resting clock use the new island capsule below.
fn legacy_state(st: &State) -> Option<Pill> {
    match st.pill() {
        p @ (Pill::Volume | Pill::Toast | Pill::Shot | Pill::Code | Pill::Timer) => Some(p),
        p @ (Pill::Next(_) | Pill::Agents) if !live(st) => Some(p),
        _ => None,
    }
}

pub fn size(st: &State, sh: &Shared) -> (f32, f32) {
    if legacy_state(st).is_some() {
        return bar::legacy_size(st, sh);
    }
    let width = if live(st) {
        if agent(st) == "Codex + Gemini" || phase(st).chars().count() > 8 {
            288.0
        } else {
            224.0
        }
    } else if st.track.as_ref().is_some_and(|t| t.playing) {
        282.0
    } else {
        178.0
    };
    (width, 38.0)
}

/// Luminous liquid jewel indicator orb.
fn orb(ui: &Ui, cx: f32, cy: f32, col: Color, active: bool) {
    if active {
        ui.p.circle(cx, cy, 7.5, col.alpha(0.24));
        ui.p.circle(cx, cy, 3.8, col);
        ui.p.circle(cx - 1.0, cy - 1.0, 1.0, Color::WHITE.alpha(0.80));
    } else {
        ui.p.circle(cx, cy, 6.0, col.alpha(0.16));
        ui.p.circle(cx, cy, 3.0, col.alpha(0.90));
    }
}

/// Depth-adaptive iOS 27 inner platter:
/// - In the upper obsidian zone (`vy` small): sleek, quiet dark-charcoal pill (`rgba(255,255,255,0.08)`, subtle 0.11 rim),
///   matching the `(✕)` / `(↗)` and chat pills in Apple's iOS 27 Siri sheet without harsh white boxes.
/// - In the lower clear Liquid Glass zone (`vy` large): floating frosted-crystal capsule (`rgba(16,18,24,0.22)` contrast floor
///   + `rgba(255,255,255,0.14)` frost + `0.26` crisp crystal rim), matching `[+] [Ask Siri] [🎙️]` floating over clear glass!
fn platter(ui: &Ui, r: Rect, radius: f32) {
    let area_h = ui.p.area().h.max(1.0);
    let vy = (r.cy() / area_h).clamp(0.0, 1.0);
    let lower = ((vy - 0.25) / 0.65).clamp(0.0, 1.0);
    let w = Color::WHITE;
    let b = rgb(0x0a0c10);

    // Soft downward contact shadow only as the background becomes translucent toward the bottom
    if lower > 0.05 {
        ui.p.stroke_gradient(r.inset(-0.5, -0.5), radius + 0.5, 1.1, &[(0.0, b.alpha(0.0)), (0.45, b.alpha(0.04 * lower)), (1.0, b.alpha(0.24 * lower))], false);
    }
    // Subtle dark optical contrast floor in the clear lower glass zone so white text stays effortless over #FFFFFF pages
    if lower > 0.10 {
        ui.p.fill(r, radius, b.alpha(0.08 * lower));
    }
    let hi = 0.070 + 0.050 * lower;
    let lo = 0.035 + 0.040 * lower;
    ui.p.fill_gradient(r, radius, &[(0.0, w.alpha(hi)), (1.0, w.alpha(lo))], false);

    let rim_top = 0.09 + 0.075 * lower;
    let rim_mid = 0.025 + 0.030 * lower;
    let rim_bot = 0.05 + 0.075 * lower;
    ui.p.stroke_gradient(r, radius, 0.8, &[(0.0, w.alpha(rim_top)), (0.32, w.alpha(rim_top * 0.45)), (0.55, w.alpha(rim_mid)), (0.84, w.alpha(rim_bot * 0.65)), (1.0, w.alpha(rim_bot))], true);
}

/// Tactile circular pill button (1:1 match to `(✕)` / `(↗)` in the top black zone & `(🎙️)` in the bottom glass zone).
fn glass_circle_btn(ui: &mut Ui, r: Rect, glyph: char, size: f32, label: &str, prominent: bool, act: Act) {
    let area_h = ui.p.area().h.max(1.0);
    let lower = ((r.cy() / area_h - 0.20) / 0.70).clamp(0.0, 1.0);
    let rad = r.h * 0.5;
    let w = Color::WHITE;
    let b = rgb(0x0a0c10);

    if lower > 0.1 {
        ui.p.fill(r, rad, b.alpha(0.18 * lower));
    }
    let (hi, lo) = if prominent { (0.20 + 0.06 * lower, 0.10 + 0.05 * lower) } else { (0.115 + 0.045 * lower, 0.075 + 0.035 * lower) };
    ui.p.fill_gradient(r, rad, &[(0.0, w.alpha(hi)), (1.0, w.alpha(lo))], false);
    let rim_hi = if prominent { 0.34 } else { 0.11 + 0.16 * lower };
    let rim_lo = if prominent { 0.18 } else { 0.06 + 0.12 * lower };
    ui.p.stroke_gradient(r, rad, 0.9, &[(0.0, w.alpha(rim_hi)), (0.52, w.alpha(0.04)), (1.0, w.alpha(rim_lo))], true);

    let fg = if prominent { INK_PRIMARY } else { INK_PRIMARY.alpha(0.88) };
    licon(ui, glyph, r, size, fg);
    ui.spot(r, label, rad, act);
}

/// Recessed smoked-glass groove for sliders and icon badges.
fn recessed_well(ui: &Ui, r: Rect, radius: f32) {
    let w = Color::WHITE;
    let b = Color::BLACK;
    ui.p.fill(r, radius, b.alpha(0.28));
    ui.p.stroke_gradient(r, radius, 0.9, &[(0.0, b.alpha(0.22)), (0.5, w.alpha(0.05)), (1.0, w.alpha(0.16))], false);
}

pub fn pill(ui: &mut Ui) {
    let (st, r) = (ui.st, ui.p.area());
    let legacy = legacy_state(st);

    if let Some(p) = &legacy {
        if let Some((label, act)) = bar::legacy_whole(st, p) {
            let s = ui.spot(r, &label, r.h / 2.0, act);
            s.alt = Act::Open(What::Menu(Menu::Bar));
            // The wide bar's detail was empty for Island::Pill and its tip was only for
            // Island::Ai, so neither is lost here. A screenshot pill is dragged out, though:
            // the pickup belongs to the whole-pill spot that the pointer actually hits.
            s.take = st.shot.map(|s| s.id).filter(|id| *id != 0 && matches!(p, Pill::Shot));
        }
        bar::legacy_pill(ui);
        return;
    }

    let spot = ui.spot(r, tr("Control center"), r.h / 2.0, Act::Toggle(What::Control));
    spot.alt = Act::Open(What::Settings(Page::General));
    spot.glow = None;

    let mut a = r.inset(15.0, 0.0);
    let attention = st.stats.activity.is_some_and(|b| b.attention);
    let quota_alert = st.stats.tasks.is_some_and(|t| t.exhausted != 0 || t.low != 0);
    let dim_txt = ink_secondary();

    if live(st) {
        let col = if attention { ink_warn() } else { ink_live() };
        let lead = a.cut_left(18.0);
        orb(ui, lead.cx(), lead.cy(), col, true);
        a.cut_left(8.0);
        let timer = elapsed(st);
        if !timer.is_empty() {
            lright(ui, &timer, a.cut_right(54.0), 13.0, 600, col);
            a.cut_right(6.0);
        }
        let who = agent(st);
        let what = phase(st);
        let w_who = (ui.p.measure(who, 13.0, 600) + 2.0).min(a.w * 0.56);
        ltext(ui, who, a.cut_left(w_who), 13.0, 600, INK_PRIMARY);
        a.cut_left(6.0);
        ltext(ui, what, a, 12.5, 500, if attention { ink_warn() } else { dim_txt });
    } else if let Some(t) = st.track.as_ref().filter(|t| t.playing) {
        let art = a.cut_left(24.0).center(24.0, 24.0);
        if let Some(cover) = &st.cover {
            ui.p.image(&cover.1, art, 7.5, 1.0);
            ui.p.stroke(art, 7.5, 0.9, Color::WHITE.alpha(0.28));
        } else {
            orb(ui, art.cx(), art.cy(), ink_live(), true);
        }
        a.cut_left(9.0);
        let clock_r = a.cut_right(52.0);
        lright(ui, &st.clock(minutes(st.now)), clock_r, 13.0, 600, dim_txt);
        let sep = a.cut_right(12.0);
        ui.p.fill(rect(sep.cx(), sep.cy() - 5.5, 1.0, 11.0), 0.5, Color::WHITE.alpha(0.20));
        ltext(ui, &t.title, a, 13.0, 600, INK_PRIMARY);
    } else {
        let lead = a.cut_left(16.0);
        if quota_alert {
            orb(ui, lead.cx(), lead.cy(), ink_warn(), true);
        } else {
            licon(ui, g::CPU, lead, 13.0, dim_txt);
        }
        a.cut_left(6.0);
        let clock_r = a.cut_right(46.0);
        lright(ui, &st.clock(minutes(st.now)), clock_r, 13.5, 600, INK_PRIMARY);
        let sep = a.cut_right(14.0);
        ui.p.fill(rect(sep.cx(), sep.cy() - 5.5, 1.0, 11.0), 0.5, Color::WHITE.alpha(0.20));
        let h = st.stats.hardware.unwrap_or_default();
        let cpu = telemetry::compact(h.cpu_temp, h.cpu, (!st.cpu.is_empty()).then_some(st.stats.cpu));
        ltext(ui, "CPU", a.cut_left(30.0), 12.0, 600, dim_txt);
        ltext(ui, &cpu, a, 13.5, 600, INK_PRIMARY);
    }
}

fn sensors(ui: &mut Ui, cpu_cell: Rect, gpu_cell: Rect) {
    let st = ui.st;
    let h = st.stats.hardware.unwrap_or_default();
    let line_col = Color::WHITE.alpha(0.90);
    let dim_txt = ink_secondary();
    let data = [(cpu_cell, "CPU", h.cpu, (!st.cpu.is_empty()).then_some(st.stats.cpu), h.cpu_temp, h.cpu_watts, &st.cpu), (gpu_cell, "GPU", h.gpu, None, h.gpu_temp, h.gpu_watts, &st.gpu)];
    for (cell, name, load, fallback, deg, power, history) in data {
        platter(ui, cell, R_PLATTER);
        let mut a = cell.inset(14.0, 11.0);
        let head = a.cut_top(20.0);
        ltext(ui, name, head, 12.5, 600, dim_txt);
        let label = telemetry::label(deg, power);
        lright(ui, &label, head, 12.0, 600, dim_txt);
        let value = telemetry::load_label(load, fallback);
        ltext(ui, &value, a.cut_left(72.0), 25.0, 600, INK_PRIMARY);
        let mut samples = [0.0_f32; 24];
        let v = telemetry::sparkline(history, &mut samples);
        if v.len() > 1 {
            let chart = a.inset(2.0, 8.0);
            ui.p.chart(chart, v, 1.7, line_col, true);
            ui.p.circle(chart.right(), chart.bottom() - chart.h * v[v.len() - 1], 2.3, line_col);
        }
        ui.spot(cell, name, R_PLATTER, Act::Open(What::Widget(Island::Cpu)));
    }
}

fn activity(ui: &mut Ui, r: Rect) {
    let st = ui.st;
    let warn = st.stats.tasks.map(bar::quota_warning).unwrap_or_default();
    let hot = st.stats.activity.is_some_and(|a| a.attention);
    let active = live(st);
    let dim_txt = ink_secondary();
    let col = if hot {
        ink_warn()
    } else if active {
        ink_live()
    } else {
        INK_PRIMARY.alpha(0.82)
    };
    platter(ui, r, R_PLATTER);
    let mut a = r.inset(14.0, 10.0);
    let badge = a.cut_left(36.0).center(36.0, 36.0);
    if hot || active {
        ui.p.fill(badge, 11.5, col.alpha(0.18));
        ui.p.stroke_gradient(badge, 11.5, 0.9, &[(0.0, Color::WHITE.alpha(0.30)), (1.0, col.alpha(0.16))], true);
    } else {
        recessed_well(ui, badge, 11.5);
    }
    licon(ui, g::CODE, badge, 15.5, col);
    a.cut_left(12.0);
    licon(ui, g::RIGHT, a.cut_right(14.0), 10.5, dim_txt);
    a.cut_right(6.0);
    let timer = elapsed(st);
    if !timer.is_empty() {
        lright(ui, &timer, a.cut_right(58.0), 12.5, 600, col);
        a.cut_right(8.0);
    }
    let top = a.cut_top(22.0);
    ltext(ui, &format!("{}  ·  {}", agent(st), phase(st)), top, 13.5, 600, INK_PRIMARY);
    if warn.is_empty() {
        let line = st.stats.activity.and_then(|a| a.tokens).map_or_else(
            || tr("AI activity").to_owned(),
            |n| {
                let value = if n >= 1_000_000 {
                    format!("{:.2}M", n as f64 / 1_000_000.0)
                } else if n >= 10_000 {
                    format!("{:.1}K", n as f64 / 1000.0)
                } else {
                    n.to_string()
                };
                format!("{} · {value} tokens", tr("Today"))
            },
        );
        ltext(ui, &line, a, 12.0, 500, dim_txt);
    } else {
        ltext(ui, &warn, a, 12.0, 600, ink_warn());
    }
    ui.spot(r, tr("AI activity"), R_PLATTER, Act::Open(What::Widget(Island::Ai)));
}

fn media_and_sound(ui: &mut Ui, r: Rect) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    platter(ui, r, R_PLATTER);
    let mut inner = r;

    let mut top = inner.cut_top(59.0).inset(14.0, 9.0);
    let art = top.cut_left(40.0).center(40.0, 40.0);
    let track = st.track.as_ref();
    if let Some(k) = st.cover.as_ref().filter(|_| track.is_some()) {
        ui.p.image(&k.1, art, 10.5, 1.0);
        ui.p.stroke(art, 10.5, 0.9, Color::WHITE.alpha(0.30));
    } else {
        recessed_well(ui, art, 10.5);
        licon(ui, g::HEADPHONES, art, 17.5, dim_txt);
    }
    ui.spot(art, tr("Home"), 10.5, Act::Open(What::Home));
    top.cut_left(12.0);
    if let Some(t) = track {
        let keys = top.cut_right(112.0).center(112.0, 34.0);
        let [p, k, n] = [0.0, 39.0, 78.0].map(|dx| rect(keys.x + dx, keys.y, 34.0, 34.0));
        if t.can_prev {
            licon(ui, g::PREV, p, 14.5, INK_PRIMARY.alpha(0.86));
            ui.spot(p, tr("Previous"), 17.0, Act::Media(Cmd::Prev));
        }
        glass_circle_btn(ui, k, if t.playing { g::PAUSE } else { g::PLAY }, 13.5, if t.playing { tr("Pause") } else { tr("Play") }, true, Act::Media(Cmd::Toggle));
        if t.can_next {
            licon(ui, g::NEXT, n, 14.5, INK_PRIMARY.alpha(0.86));
            ui.spot(n, tr("Next"), 17.0, Act::Media(Cmd::Next));
        }
        top.cut_right(8.0);
        ltext(ui, &t.title, top.cut_top(21.0), 13.5, 600, INK_PRIMARY);
        ltext(ui, &t.artist, top, 12.0, 500, dim_txt);
    } else {
        let btn = top.cut_right(32.0).center(32.0, 32.0);
        glass_circle_btn(ui, btn, g::HOME, 14.0, tr("Home"), false, Act::Open(What::Home));
        top.cut_right(8.0);
        ltext(ui, tr("Nothing is playing"), top, 13.0, 500, dim_txt);
    }

    let div = inner.cut_top(1.0).inset(14.0, 0.0);
    ui.p.fill(div, 0.0, Color::WHITE.alpha(0.11));

    let mut vol = inner.inset(14.0, 8.0);
    let mute_r = vol.cut_left(30.0);
    licon(ui, bar::volume_glyph(st), mute_r, 15.0, dim_txt);
    ui.spot(mute_r, tr("Mute"), 15.0, Act::Mute);
    vol.cut_left(8.0);
    let v = if st.sound.muted { 0.0 } else { st.sound.volume.clamp(0.0, 1.0) };
    lright(ui, &format!("{:.0}%", v * 100.0), vol.cut_right(44.0), 12.5, 600, dim_txt);
    vol.cut_right(6.0);
    let track_r = vol.center(vol.w, 18.0);
    recessed_well(ui, track_r, 9.0);
    if v > 0.005 {
        let fill_w = (track_r.h + (track_r.w - track_r.h) * v).min(track_r.w);
        let level = rect(track_r.x, track_r.y, fill_w, track_r.h).inset(1.0, 1.0);
        let w = Color::WHITE;
        ui.p.fill_gradient(level, 8.0, &[(0.0, w.alpha(0.97)), (1.0, w.alpha(0.82))], false);
    }
    let slider = ui.spot(track_r, tr("Volume"), 9.0, Act::Slide(Slide::Volume));
    slider.role = Role::Slider;
    slider.glow = None;
    slider.value = v;
}

fn display_platter(ui: &mut Ui, r: Rect) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    platter(ui, r, R_PLATTER);
    let mut foot = r.inset(14.0, 11.0);
    let connected = st.display.filter(|d| d.connected);
    let mut toggle_reserve = 0.0_f32;
    if let Some(d) = connected {
        let auto_lbl = tr("Auto scene");
        let pill_w = (ui.p.measure(auto_lbl, 12.0, 600) + if d.auto { 36.0 } else { 24.0 }).clamp(96.0, 136.0).ceil();
        toggle_reserve = pill_w + 16.0;
        let toggle = foot.cut_right(pill_w).center(pill_w, 32.0);
        let w = Color::WHITE;
        if d.auto {
            ui.p.fill_gradient(toggle, 16.0, &[(0.0, w.alpha(0.20)), (1.0, w.alpha(0.09))], false);
            ui.p.stroke_gradient(toggle, 16.0, 0.9, &[(0.0, w.alpha(0.38)), (1.0, w.alpha(0.16))], true);
            let mut inner_t = toggle.inset(11.0, 0.0);
            let dot = inner_t.cut_left(12.0);
            ui.p.circle(dot.cx(), dot.cy(), 4.8, ink_live().alpha(0.24));
            ui.p.circle(dot.cx(), dot.cy(), 3.1, ink_live());
            lcenter(ui, auto_lbl, inner_t, 12.0, 600, INK_PRIMARY);
        } else {
            recessed_well(ui, toggle, 16.0);
            lcenter(ui, auto_lbl, toggle, 12.0, 500, dim_txt);
        }
        ui.spot(toggle, auto_lbl, 16.0, Act::Device(monolith_bridge::Choice::Auto(!d.auto))).role = Role::Toggle(d.auto);
        foot.cut_right(10.0);
    }

    let badge = foot.cut_left(36.0).center(36.0, 36.0);
    recessed_well(ui, badge, 11.5);
    licon(ui, g::SCREEN, badge, 16.0, INK_PRIMARY.alpha(0.92));
    foot.cut_left(12.0);

    let hit_r = if toggle_reserve > 0.0 { rect(r.x, r.y, (r.w - toggle_reserve - 10.0).max(120.0), r.h) } else { r };
    ui.spot(hit_r, tr("Case display"), R_PLATTER, Act::Open(What::Settings(Page::Display)));

    ltext(ui, tr("Case display"), foot.cut_top(20.0), 13.5, 600, INK_PRIMARY);
    let status = match st.display {
        Some(d) if d.demo && !d.connected => tr("Demo mode").to_string(),
        Some(d) if d.connected => {
            let pages = [tr("Monitor"), tr("Music"), tr("Gallery"), "AI", tr("Usage")];
            let page = pages.get(d.mode as usize).copied().unwrap_or_else(|| tr("Connected"));
            let state = if d.applied { tr("Connected") } else { tr("Awaiting display confirmation") };
            format!("{state} · {page} · {}%", d.brightness)
        }
        Some(_) => tr("USB disconnected").to_string(),
        None if st.agent_present => tr("Waiting for display data").to_string(),
        None => tr("Offline").to_string(),
    };
    ltext(ui, &status, foot, 12.0, 500, dim_txt);
}

pub fn draw(ui: &mut Ui) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    let l = ControlLayout::of(ui.p.area());

    for (b, (glyph, label, act)) in
        l.btns.into_iter().zip([(g::CLOSE, tr("Close"), Act::Close), (g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::General))), (g::SEARCH, tr("Search"), Act::Open(What::Start))])
    {
        glass_circle_btn(ui, b, glyph, 14.0, label, false, act);
    }
    let mut head = l.head;
    head.cut_left(4.0);
    let title_w = ui.p.measure("Monolith", 18.0, 600) + 10.0;
    ltext(ui, "Monolith", head.cut_left(title_w), 18.0, 600, INK_PRIMARY);
    ltext(ui, &st.clock(minutes(st.now)), rect(head.x, head.y + 1.5, head.w, head.h - 1.5), 13.0, 600, dim_txt);

    sensors(ui, l.cpu, l.gpu);
    activity(ui, l.ai);
    media_and_sound(ui, l.media);
    display_platter(ui, l.display);
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_compose::Gfx;
    use smooth_core::agents::{Agent, Phase};
    use smooth_core::i18n::{set_locale, Locale};
    use smooth_core::ics::Event;
    use smooth_core::stash::{Picture, StashKind};
    use std::time::{Duration, Instant};
    use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};

    fn test_gfx() -> windows::core::Result<std::rc::Rc<Gfx>> {
        thread_local! {
            static DQ: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
        }
        DQ.with(|cell| {
            cell.get_or_init(|| unsafe {
                let opts = DispatcherQueueOptions { dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
                if let Ok(c) = CreateDispatcherQueueController(opts) {
                    let _ = std::mem::ManuallyDrop::new(c);
                }
            });
        });
        Gfx::new()
    }

    fn mock_display() -> monolith_bridge::DisplayState {
        monolith_bridge::DisplayState {
            gallery: Some(0b101),
            connected: true,
            auto: true,
            light: false,
            rotated: false,
            mode: 0,
            face: 0,
            brightness: 78,
            cpu_limit: 85,
            gpu_limit: 85,
            accent: 0x38bdf8,
            idle: 180,
            applied: true,
            demo: false,
        }
    }

    fn mock_track() -> smooth_platform::media::Track {
        smooth_platform::media::Track {
            app: "Spotify".into(),
            title: "Midnight City".into(),
            artist: "M83 · Hurry Up, We're Dreaming".into(),
            cover: None,
            playing: true,
            position: 84.0,
            duration: 243.0,
            at: std::time::Instant::now(),
            can_next: true,
            can_prev: true,
            can_seek: true,
            sources: 1,
        }
    }

    fn base_state() -> State {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, locale: Locale::En, accent: None };
        let mut st = State::new(Default::default(), look);
        st.now = 15 * 3600;
        st
    }

    fn note(id: u32) -> smooth_platform::notify::Note {
        smooth_platform::notify::Note { id, app: "Tests".into(), aumid: String::new(), title: "Build finished".into(), body: "Release notes are ready".into(), at: 0, face: None, link: None }
    }

    /// Lay a legacy pill out at `island::size`, paint it offscreen, and check that its measured
    /// width and height match what the display actually gives the painter. The last two pixel
    /// columns/rows must stay clear: ink there would mean the flow was clipped.
    fn render_legacy(gfx: &Gfx, ctx: Ctx, st: &State, expected_h: f32) -> windows::core::Result<Vec<Spot>> {
        let measured = bar::legacy_size(st, &gfx.shared);
        assert_eq!(size(st, &gfx.shared), measured, "island::size must use the legacy flow's width and height");
        let (w, h) = measured;
        assert_eq!(h, expected_h);
        assert!(w > 0.0 && w.fract() == 0.0, "legacy pill has no usable width");
        let mut spots = Vec::new();
        let pixels = gfx.offscreen(w as u32, h as u32, 1.0, |p| {
            assert_eq!((p.area().w, p.area().h), (w, h));
            let mut ui = Ui::new(p, st, ctx);
            pill(&mut ui);
            for s in &ui.out.spots {
                assert!(s.r.x >= 0.0 && s.r.y >= 0.0 && s.r.right() <= w && s.r.bottom() <= h, "spot {} lies outside the {w}x{h} layout: {:?}", s.label, s.r);
            }
            spots = ui.out.spots;
        })?;
        assert!(pixels.chunks(4).any(|px| px[3] != 0), "the legacy pill painted nothing");
        let alpha = |x: usize, y: usize| pixels[(y * w as usize + x) * 4 + 3];
        for y in 0..h as usize {
            for x in [w as usize - 1, w as usize - 2] {
                assert_eq!(alpha(x, y), 0, "ink at x={x} is clipped by the measured width {w}");
            }
        }
        for x in 0..w as usize {
            for y in [h as usize - 1, h as usize - 2] {
                assert_eq!(alpha(x, y), 0, "ink at y={y} is clipped by the measured height {h}");
            }
        }
        Ok(spots)
    }

    /// The same rule as `Surface::hit`: of overlapping spots, the later one is on top.
    fn top_at(spots: &[Spot], x: f32, y: f32) -> Option<&Spot> {
        spots.iter().rev().find(|s| s.r.contains(x, y))
    }

    #[test]
    fn legacy_pills_use_their_flow_size_and_paint_without_clipping() -> windows::core::Result<()> {
        let gfx = test_gfx()?;
        let ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };

        let mut volume = base_state();
        volume.sound.volume = 0.42;
        volume.volume_until = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(volume.pill(), Pill::Volume);
        let spots = render_legacy(&gfx, ctx, &volume, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(&spots[0].act, Act::Toggle(What::Home)));
        assert!(matches!(&spots[0].alt, Act::Open(What::Menu(Menu::Bar))));

        let mut timer = base_state();
        timer.timer = Some(Timer { total: 300, ends: Instant::now() + Duration::from_secs(125), paused: None, focus: false });
        // A running timer must stay visible even while live AI is on.
        timer.stats.activity = Some(monolith_bridge::Activity { active: 1, seconds: 206, attention: false, tokens: Some(128_400) });
        timer.stats.tasks = Some(monolith_bridge::Tasks { phase: monolith_bridge::TaskPhase::Thinking, codex: 1, ..Default::default() });
        assert_eq!(timer.pill(), Pill::Timer);
        let spots = render_legacy(&gfx, ctx, &timer, bar::PILL_H)?;
        assert_eq!(spots.len(), 2);
        let pause = spots.iter().find(|s| matches!(&s.act, Act::TimerPause)).expect("timer pause action missing");
        assert!(top_at(&spots, pause.r.cx(), pause.r.cy()).is_some_and(|s| matches!(&s.act, Act::TimerPause)), "the pause button must sit above the whole-pill spot");
        assert!(top_at(&spots, 4.0, 24.0).is_some_and(|s| matches!(&s.act, Act::Toggle(What::Home))), "the rest of the timer opens Home as before");

        let mut toast = base_state();
        toast.toast = Some(Toast { note: note(7), until: Instant::now() + Duration::from_secs(60), to: To::Sender });
        assert_eq!(toast.pill(), Pill::Toast);
        let spots = render_legacy(&gfx, ctx, &toast, 62.0)?;
        assert_eq!(spots.len(), 2);
        let dismiss = spots.iter().find(|s| matches!(&s.act, Act::NoteDismiss(7))).expect("toast dismiss action missing");
        assert!(top_at(&spots, dismiss.r.cx(), dismiss.r.cy()).is_some_and(|s| matches!(&s.act, Act::NoteDismiss(7))), "the dismiss button must sit above the whole-pill spot");
        assert!(top_at(&spots, 4.0, 31.0).is_some_and(|s| matches!(&s.act, Act::NoteOpen(7))), "clicking the toast itself must still open its notification");

        let mut next = base_state();
        next.events = vec![Event { title: "Design review".into(), place: "Room 2".into(), start: next.now + 1200, end: next.now + 3600, all_day: false }];
        assert_eq!(next.pill(), Pill::Next(0));
        let spots = render_legacy(&gfx, ctx, &next, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(&spots[0].act, Act::Toggle(What::Home)));

        let mut code = base_state();
        code.code = Some(Code { digits: "482913".into(), from: "Tests".into(), copied: false, until: Instant::now() + Duration::from_secs(60) });
        assert_eq!(code.pill(), Pill::Code);
        let spots = render_legacy(&gfx, ctx, &code, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(&spots[0].act, Act::CopyCode), "clicking the code must still copy it");
        assert!(matches!(&spots[0].alt, Act::Open(What::Menu(Menu::Bar))));

        let mut agents = base_state();
        agents.agents = Some(vec![Agent { id: "thread-1".into(), title: "Fix island migration".into(), project: "Monolith".into(), run: "run-1".into(), phase: Phase::Question }]);
        assert_eq!(agents.pill(), Pill::Agents);
        let spots = render_legacy(&gfx, ctx, &agents, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(&spots[0].act, Act::Agent(id) if id == "thread-1"), "clicking the agent pill must still open its thread");

        let mut memory = base_state();
        memory.cfg.feeds.clipboard = false;
        let pixels = smooth_platform::image::Pixels { w: 32, h: 18, bgra: vec![255; 32 * 18 * 4] };
        let preview = smooth_compose::Bitmap::new(pixels.w, pixels.h, pixels.bgra.clone());
        memory.native = Some((crate::capture::synthetic(pixels), preview));
        memory.shot = Some(Shot { id: 0, until: Instant::now() + Duration::from_secs(30), away: false });
        assert!(memory.stash.items.is_empty());
        assert_eq!(memory.pill(), Pill::Shot);
        let spots = render_legacy(&gfx, ctx, &memory, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(spots[0].act, Act::Open(What::Shot)));
        assert_eq!(spots[0].take, None);

        let mut shot = base_state();
        shot.stash.push(StashKind::Image("C:\\shot.png".into()), 0, Some(Picture { w: 160, h: 90, bytes: 1, shot: true }));
        let id = shot.stash.items[0].id;
        shot.shot = Some(Shot { id, until: Instant::now() + Duration::from_secs(60), away: false });
        assert_eq!(shot.pill(), Pill::Shot);
        let spots = render_legacy(&gfx, ctx, &shot, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(&spots[0].act, Act::Open(What::Shot)), "clicking the screenshot pill must still open the screenshot panel");
        assert_eq!(spots[0].take, Some(id), "dragging the screenshot pill must still hand its picture to the pointer");

        Ok(())
    }

    #[test]
    fn live_ai_only_outranks_the_passive_legacy_pills() {
        let mut st = base_state();
        st.events = vec![Event { title: "Design review".into(), place: "Room 2".into(), start: st.now + 600, end: st.now + 3600, all_day: false }];
        assert_eq!(st.pill(), Pill::Next(0));
        assert_eq!(legacy_state(&st), Some(Pill::Next(0)));

        st.stats.activity = Some(monolith_bridge::Activity { active: 1, seconds: 206, attention: false, tokens: Some(128_400) });
        assert_eq!(st.pill(), Pill::Next(0));
        assert_eq!(legacy_state(&st), None, "live AI replaces the passive next-event and agent pills");

        st.timer = Some(Timer { total: 300, ends: Instant::now() + Duration::from_secs(125), paused: None, focus: false });
        assert_eq!(st.pill(), Pill::Timer);
        assert_eq!(legacy_state(&st), Some(Pill::Timer), "an explicit timer is not hidden by live AI");

        st.volume_until = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(st.pill(), Pill::Volume);
        assert_eq!(legacy_state(&st), Some(Pill::Volume));
    }

    #[test]
    fn liquid_glass_capsule_and_control_center_fit_concentric_bounds() -> windows::core::Result<()> {
        let gfx = test_gfx()?;
        let ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };

        for locale in [Locale::Zh, Locale::En] {
            set_locale(locale);
            for dark in [true, false] {
                for scale in [1.0_f32, 1.5, 2.0] {
                    let look = smooth_platform::util::SystemLook { dark, transparency: true, animations: true, h24: true, locale, accent: None };
                    let mut st = State::new(Default::default(), look);
                    st.now = 19 * 3600 + 55 * 60;
                    for i in 0..24 {
                        let t = i as f32 / 23.0;
                        st.cpu.push_back(0.18 + 0.28 * (t * 4.2).sin().abs());
                        st.gpu.push_back(0.14 + 0.34 * (t * 3.1 + 0.7).cos().abs());
                    }
                    st.stats.cpu = 0.28;
                    st.stats.hardware = Some(monolith_bridge::Hardware {
                        cpu: Some(28.0),
                        cpu_temp: Some(48.0),
                        cpu_watts: Some(54.0),
                        gpu: Some(36.0),
                        gpu_temp: Some(51.0),
                        gpu_watts: Some(92.0),
                        ..Default::default()
                    });
                    st.stats.activity = Some(monolith_bridge::Activity { active: 1, seconds: 206, attention: false, tokens: Some(48_200) });
                    st.stats.tasks = Some(monolith_bridge::Tasks { phase: monolith_bridge::TaskPhase::Thinking, codex: 1, ..Default::default() });
                    st.sound.volume = 0.68;
                    st.track = Some(mock_track());
                    st.display = Some(mock_display());

                    let (pw, ph) = size(&st, &gfx.shared);
                    assert_eq!(ph, 38.0);
                    let _ = gfx.offscreen((pw * scale) as u32, (ph * scale) as u32, scale, |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        pill(&mut ui);
                        assert_eq!(ui.out.spots.len(), 1);
                    })?;

                    let (cw, ch) = (420.0_f32, 428.0_f32);
                    assert_eq!(sub_lenses(rect(0.0, 0.0, cw, ch)).len(), 8);
                    let _ = gfx.offscreen((cw * scale) as u32, (ch * scale) as u32, scale, |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        draw(&mut ui);
                        for s in &ui.out.spots {
                            assert!(s.r.x >= 15.5 && s.r.y >= 15.5 && s.r.right() <= cw - 15.5 && s.r.bottom() <= ch - 15.5, "spot {} {:?} violates concentric 16px inset", s.label, s.r);
                        }
                    })?;
                }
            }
        }

        if let Some(dir) = std::env::var_os("MONOLITH_EXPORT_ISLAND").map(std::path::PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            set_locale(Locale::Zh);
            let k = 1.5_f32;
            let (bg_w, bg_h) = (780.0_f32, 620.0_f32);
            let (px_w, px_h) = ((bg_w * k) as u32, (bg_h * k) as u32);

            for (fname, mode) in [("ios27-reference-match.png", 0_u8), ("dark-liquid-glass.png", 1_u8), ("light-liquid-glass.png", 2_u8)] {
                let dark = mode == 1;
                let look = smooth_platform::util::SystemLook { dark, transparency: true, animations: true, h24: true, locale: Locale::Zh, accent: None };
                let mut st = State::new(Default::default(), look);
                st.now = 19 * 3600 + 55 * 60;
                for i in 0..24 {
                    let t = i as f32 / 23.0;
                    st.cpu.push_back(0.22 + 0.36 * (t * 3.8).sin().abs());
                    st.gpu.push_back(0.16 + 0.42 * (t * 2.7 + 0.9).cos().abs());
                }
                st.stats.cpu = 0.28;
                st.stats.hardware = Some(monolith_bridge::Hardware {
                    cpu: Some(28.0),
                    cpu_temp: Some(48.0),
                    cpu_watts: Some(56.0),
                    gpu: Some(34.0),
                    gpu_temp: Some(52.0),
                    gpu_watts: Some(108.0),
                    ..Default::default()
                });
                st.sound.volume = 0.72;
                st.display = Some(mock_display());

                let mut canvas = gfx.offscreen(px_w, px_h, k, |p| {
                    let area = p.area();
                    if mode == 0 {
                        // Recreate Apple's exact iOS 27 / macOS 27 reference desktop scene (Images 1, 2, 5, 6):
                        // Warm architectural champagne/taupe wallpaper + cream notes document on left +
                        // electric blue & deep lotus-green / crimson photography cards & golden geometric pillars underneath!
                        p.fill_gradient(area, 0.0, &[(0.0, rgb(0xcfc5b9)), (0.48, rgb(0xa89f96)), (1.0, rgb(0x697482))], true);
                        // Architectural cream/champagne curved light ribbon across right & bottom (like macOS 27 wallpaper)
                        p.fill(rect(470.0, -30.0, 340.0, 470.0), 150.0, rgb(0xe7dfd5));
                        p.stroke(rect(470.0, -30.0, 340.0, 470.0), 150.0, 3.0, Color::WHITE.alpha(0.75));

                        // Left: Warm cream Notes / Document window with white toolbar & sharp black prose (Image 6 left!)
                        let doc = rect(26.0, 22.0, 255.0, 520.0);
                        p.fill(doc, 16.0, rgb(0xfce8bd));
                        p.fill(rect(doc.x, doc.y, doc.w, 40.0), 16.0, rgb(0xffffff));
                        p.stroke(doc, 16.0, 1.5, rgb(0xd1c4a8));
                        let mut ty = doc.y + 58.0;
                        for i in 0..17 {
                            let line = match i % 4 {
                                0 => "Keep the grass short around the field",
                                1 => "Sustainability and education review",
                                2 => "Observe nature's superhydrophobic leaf",
                                _ => "Free of charge for art & design classes",
                            };
                            p.text(
                                line,
                                rect(doc.x + 14.0, ty, doc.w - 28.0, 18.0),
                                smooth_compose::TextStyle { size: 12.5, weight: 400, align: smooth_compose::Align::Left, color: rgb(0x27231c), wrap: false },
                            );
                            ty += 25.0;
                        }

                        // Top-Center: Electric blue poster header ("TLES!" from Image 6) to prove top OLED black blocks 100% glare!
                        p.fill(rect(240.0, 18.0, 215.0, 125.0), 16.0, rgb(0x0084e8));
                        p.text(
                            "LOTUS OPTICS!",
                            rect(256.0, 74.0, 190.0, 32.0),
                            smooth_compose::TextStyle { size: 22.0, weight: 700, align: smooth_compose::Align::Left, color: rgb(0xfacc15), wrap: false },
                        );

                        // Center-Lower: Deep emerald Lotus PDF + vibrant crimson cricket-leather sphere & golden `9:41` bars
                        // crossing right under the melting middle-to-bottom Liquid Glass (Images 1, 2, 5)!
                        let pdf = rect(238.0, 160.0, 360.0, 415.0);
                        p.fill_gradient(pdf, 18.0, &[(0.0, rgb(0x1b3b1a)), (1.0, rgb(0x0f2612))], false);
                        p.stroke(pdf, 18.0, 2.0, Color::WHITE.alpha(0.50));
                        // Crimson stitched sphere (Image 2)
                        p.circle(365.0, 455.0, 112.0, rgb(0xb91c1c));
                        p.circle(365.0, 455.0, 108.0, rgb(0xdc2626));
                        for s in -4..=4 {
                            p.fill(rect(275.0 + (s * 20) as f32, 446.0 - (s * 5) as f32, 12.0, 4.0), 2.0, rgb(0xfef2f2));
                            p.fill(rect(275.0 + (s * 20) as f32, 458.0 - (s * 5) as f32, 12.0, 4.0), 2.0, rgb(0xfef2f2));
                        }
                        // Golden Lock-Screen `9:41` luminous pillars crossing the bottom U-lip (Image 1)
                        for gx in [468.0, 514.0, 558.0] {
                            p.fill_gradient(rect(gx, 360.0, 24.0, 195.0), 10.0, &[(0.0, rgb(0xfde68a)), (1.0, rgb(0xd97706))], false);
                            p.stroke(rect(gx, 360.0, 24.0, 195.0), 10.0, 1.5, Color::WHITE.alpha(0.75));
                        }
                        p.text(
                            "An Elegant Resilience",
                            rect(256.0, 326.0, 310.0, 36.0),
                            smooth_compose::TextStyle { size: 26.0, weight: 600, align: smooth_compose::Align::Left, color: Color::WHITE, wrap: false },
                        );
                    } else {
                        if dark {
                            p.fill_gradient(area, 0.0, &[(0.0, rgb(0x0b132b)), (0.5, rgb(0x1c2541)), (1.0, rgb(0x090d16))], false);
                        } else {
                            p.fill_gradient(area, 0.0, &[(0.0, rgb(0xdbeafe)), (0.5, rgb(0xe0e7ff)), (1.0, rgb(0xfef3c7))], false);
                        }
                        for (bx, by, bw, bh, col) in [
                            (56.0, 20.0, 145.0, 82.0, rgb(0xf43f5e)),
                            (218.0, 18.0, 132.0, 84.0, rgb(0x3b82f6)),
                            (88.0, 136.0, 260.0, 96.0, rgb(0x8b5cf6)),
                            (68.0, 260.0, 280.0, 96.0, rgb(0x06b6d4)),
                            (88.0, 384.0, 260.0, 102.0, rgb(0x10b981)),
                            (70.0, 504.0, 270.0, 84.0, rgb(0xf59e0b)),
                        ] {
                            p.fill(rect(bx, by, bw, bh), 22.0, col.alpha(if dark { 0.84 } else { 0.80 }));
                            p.stroke(rect(bx, by, bw, bh), 22.0, 2.0, Color::WHITE.alpha(0.55));
                            for s in 1..4 {
                                let ly = by + (bh / 4.0) * s as f32;
                                p.fill(rect(bx + 14.0, ly, bw - 28.0, 2.0), 1.0, Color::WHITE.alpha(0.40));
                            }
                        }

                        let browser = rect(372.0, 18.0, 382.0, 584.0);
                        p.fill(browser, 14.0, rgb(0xffffff));
                        p.stroke(browser, 14.0, 2.0, rgb(0x9ca3af));
                        p.fill(rect(browser.x, browser.y, browser.w, 36.0), 14.0, rgb(0xe5e7eb));
                        p.fill(rect(browser.x + 16.0, browser.y + 48.0, browser.w - 32.0, 6.0), 3.0, rgb(0x2563eb));
                        let mut ty = browser.y + 68.0;
                        for i in 0..19 {
                            if i % 5 == 4 {
                                p.fill(rect(browser.x + 16.0, ty + 8.0, browser.w - 32.0, 3.0), 1.5, rgb(0x6366f1));
                            } else {
                                let line = if i % 3 == 0 {
                                    "iOS 27 Top-Obsidian to Liquid Glass Gradient"
                                } else if i % 3 == 1 {
                                    "Progressive Multi-Scale Optical Blur & Snell Lensing"
                                } else {
                                    "Bottom U-shaped crystal meniscus bends underlying shapes"
                                };
                                p.text(
                                    line,
                                    rect(browser.x + 16.0, ty, browser.w - 32.0, 20.0),
                                    smooth_compose::TextStyle { size: 13.0, weight: if i % 3 == 0 { 700 } else { 400 }, align: smooth_compose::Align::Left, color: rgb(0x0f172a), wrap: false },
                                );
                            }
                            ty += 26.0;
                        }
                    }
                })?;

                // Top Row: 2 Dynamic Capsules (Idle + AI Active)
                {
                    let (pw, ph) = size(&st, &gfx.shared);
                    let pill_idle = gfx.offscreen((pw * k) as u32, (ph * k) as u32, k, |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        pill(&mut ui);
                    })?;
                    smooth_compose::optics::composite_preview(
                        &mut canvas,
                        px_w as i32,
                        px_h as i32,
                        Shape { rect: rect(116.0 * k, 32.0 * k, pw * k, ph * k), radius: 19.0 * k },
                        &[],
                        k,
                        dark,
                        st.cfg.look.tint,
                        &pill_idle,
                    );
                }

                st.stats.activity = Some(monolith_bridge::Activity { active: 1, seconds: 206, attention: false, tokens: Some(128_400) });
                st.stats.tasks = Some(monolith_bridge::Tasks { phase: monolith_bridge::TaskPhase::Thinking, codex: 1, ..Default::default() });
                let mut cover_px = Vec::with_capacity(48 * 48 * 4);
                for y in 0..48 {
                    for x in 0..48 {
                        cover_px.extend_from_slice(&[(140 + y * 2).min(255) as u8, (60 + x * 2).min(255) as u8, (210 - y).max(40) as u8, 255]);
                    }
                }
                let raw_cover = std::sync::Arc::new(smooth_platform::image::Pixels { w: 48, h: 48, bgra: cover_px.clone() });
                st.cover = Some((raw_cover, smooth_compose::Bitmap::new(48, 48, cover_px), Some(rgb(0x8b5cf6))));
                st.track = Some(mock_track());

                {
                    let (pw, ph) = size(&st, &gfx.shared);
                    let pill_ai = gfx.offscreen((pw * k) as u32, (ph * k) as u32, k, |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        pill(&mut ui);
                    })?;
                    smooth_compose::optics::composite_preview(
                        &mut canvas,
                        px_w as i32,
                        px_h as i32,
                        Shape { rect: rect(350.0 * k, 32.0 * k, pw * k, ph * k), radius: 19.0 * k },
                        &[],
                        k,
                        dark,
                        st.cfg.look.tint,
                        &pill_ai,
                    );
                }

                // Center: Expanded 420 x 428 iOS 27 Top-Obsidian-to-Liquid-Glass Control Center
                let (cw, ch) = (420.0_f32, 428.0_f32);
                let subs_scaled: Vec<Shape> =
                    sub_lenses(rect(0.0, 0.0, cw, ch)).into_iter().map(|s| Shape { rect: rect(s.rect.x * k, s.rect.y * k, s.rect.w * k, s.rect.h * k), radius: s.radius * k }).collect();
                let cc_px = gfx.offscreen((cw * k) as u32, (ch * k) as u32, k, |p| {
                    let mut ui = Ui::new(p, &st, ctx);
                    draw(&mut ui);
                })?;
                smooth_compose::optics::composite_preview(
                    &mut canvas,
                    px_w as i32,
                    px_h as i32,
                    Shape { rect: rect(175.0 * k, 112.0 * k, cw * k, ch * k), radius: 36.0 * k },
                    &subs_scaled,
                    k,
                    dark,
                    st.cfg.look.tint,
                    &cc_px,
                );

                smooth_platform::image::save_png(&dir.join(fname), &smooth_platform::image::Pixels { w: px_w, h: px_h, bgra: canvas }).unwrap();
            }
        }
        Ok(())
    }
}
