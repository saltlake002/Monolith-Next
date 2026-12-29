//! Obsidian-to-Liquid-Glass dynamic multi-island desktop:
//! - Resting top edge: single compact anchor Pill (`CPU · Clock`).
//! - On-demand split satellites: `Music` (left, click opens Mini Player), `Ai` (right, click jumps straight to Agent tool),
//!   and transient `Shot` (thumbnail capsule for drag-out and preview).
//! - Control Center (`420px` wide, adaptive height): Quick Action Dock, Hardware dual cards,
//!   AI Agent Status (direct launch) + independent AI Quota Ring, adaptive Media/Volume, and Case Display.

mod telemetry;

use super::bar;
use super::chrome::*;
use crate::{state::*, ui::*};
use smooth_compose::painter::Shared;
use smooth_compose::Shape;
use smooth_core::{
    color::Color,
    config::{Island, Number, Seat},
    date::{minutes, DAY},
    i18n::tr,
    rect,
    usage::{seats, Plan, Window},
    Rect,
};
use smooth_platform::media::Cmd;

const R_DOCK: f32 = 14.0;
const CONTROL_W: f32 = 420.0;
pub const MUSIC_SIZE: (f32, f32) = (328.0, 160.0);

struct ControlLayout {
    head: Rect,
    btns: [Rect; 3],
    dock: [Rect; 4],
    cpu: Rect,
    gpu: Rect,
    ai_status: Rect,
    ai_quota: Rect,
    media: Rect,
    display: Rect,
}

impl ControlLayout {
    fn of(st: &State, area: Rect) -> Self {
        let has_track = st.track.is_some();
        let display_connected = st.display.is_some_and(|d| d.connected);
        let mut a = area.inset(16.0, 14.0);
        let mut head = a.cut_top(30.0);
        let close = head.cut_right(34.0).center(30.0, 30.0);
        let settings = head.cut_right(36.0).center(30.0, 30.0);
        let search = head.cut_right(36.0).center(30.0, 30.0);
        a.cut_top(10.0);

        let dock_cols = a.cut_top(48.0).columns(4, 8.0);
        a.cut_top(10.0);

        let hw_cols = a.cut_top(78.0).columns(2, 10.0);
        a.cut_top(10.0);

        let mut ai_row = a.cut_top(78.0);
        let ai_quota = ai_row.cut_right(142.0);
        ai_row.cut_right(10.0);
        let ai_status = ai_row;
        a.cut_top(10.0);

        let media_h = if has_track { 104.0 } else { 46.0 };
        let media = a.cut_top(media_h);
        a.cut_top(10.0);

        let display_h = if display_connected { 54.0 } else { 42.0 };
        let display = a.cut_top(display_h);

        Self { head, btns: [close, settings, search], dock: [dock_cols[0], dock_cols[1], dock_cols[2], dock_cols[3]], cpu: hw_cols[0], gpu: hw_cols[1], ai_status, ai_quota, media, display }
    }
}

pub fn control_size(st: &State) -> (f32, f32) {
    let media_h = if st.track.is_some() { 104.0 } else { 46.0 };
    let display_h = if st.display.is_some_and(|d| d.connected) { 54.0 } else { 42.0 };
    let h = 28.0 + 30.0 + 10.0 + 48.0 + 10.0 + 78.0 + 10.0 + 78.0 + 10.0 + media_h + 10.0 + display_h;
    (CONTROL_W, h)
}

/// Inner floating glass controls inside Control Center for secondary 3D bevel refraction.
pub fn sub_lenses(st: &State, area: Rect) -> Vec<Shape> {
    let l = ControlLayout::of(st, area);
    let mut out = Vec::with_capacity(13);
    for b in l.btns {
        out.push(Shape { rect: b, radius: 15.0 });
    }
    for d in l.dock {
        out.push(Shape { rect: d, radius: R_DOCK });
    }
    for r in [l.cpu, l.gpu, l.ai_status, l.ai_quota, l.media, l.display] {
        out.push(Shape { rect: r, radius: R_PLATTER });
    }
    out
}

/// Inner secondary lenses for the Mini Music Player popover.
pub fn music_sub_lenses(area: Rect) -> Vec<Shape> {
    let mut a = area.inset(14.0, 13.0);
    let mut head = a.cut_top(48.0);
    let close = head.cut_right(30.0).center(28.0, 28.0);
    let art = head.cut_left(46.0).center(46.0, 46.0);
    a.cut_top(8.0);
    let mut mid = a.cut_top(38.0);
    let keys = mid.cut_right(112.0).center(112.0, 36.0);
    let play = rect(keys.x + 38.0, keys.y, 36.0, 36.0);
    vec![Shape { rect: art, radius: 12.0 }, Shape { rect: close, radius: 14.0 }, Shape { rect: play, radius: 18.0 }]
}

fn live(st: &State) -> bool {
    st.stats.activity.is_some_and(|a| a.active > 0) || st.ai_attention()
}

/// Whether the dedicated right-hand AI satellite island should split out.
pub fn ai_satellite_active(st: &State) -> bool {
    live(st) || (st.cfg.alerts.agents == smooth_core::config::Agents::All && st.tasks().next().is_some())
}

fn task_color(st: &State, attention: bool) -> Color {
    use smooth_core::agents::Phase;
    match st.lead_task().map(|a| a.phase) {
        Some(Phase::Failed) => smooth_core::color::rgb(0xff726a),
        Some(Phase::Question) => smooth_core::color::rgb(0x75caff),
        Some(Phase::Approval) => ink_warn(),
        _ if attention => ink_warn(),
        _ => ink_live(),
    }
}
fn agent(st: &State) -> &str {
    let mut tasks = st.tasks();
    if let Some(first) = tasks.next() {
        let Some(second) = tasks.next() else {
            return &first.provider;
        };
        if [first, second].into_iter().chain(tasks).all(|a| a.provider.starts_with("Gemini")) {
            return "Gemini";
        }
        return "AI";
    }
    match st.stats.tasks {
        Some(t) if t.codex > 0 && t.gemini > 0 => "Codex + Gemini",
        Some(t) if t.codex > 0 => "Codex",
        Some(t) if t.gemini > 0 => "Gemini",
        _ if !st.busy_agents().is_empty() || st.t3().is_some() => "T3 Code",
        _ => "AI",
    }
}

fn phase(st: &State) -> &'static str {
    if let Some(a) = st.lead_task() {
        if a.phase.waits() || a.phase == smooth_core::agents::Phase::Failed {
            return bar::doing(a.phase);
        }
    }
    bar::task_label(st).unwrap_or_else(|| match st.stats.activity {
        Some(_) if st.ai_attention() => tr("Needs attention"),
        Some(a) if a.active > 0 => tr("Running"),
        _ if !st.busy_agents().is_empty() => tr("Running"),
        None => tr("Offline"),
        _ => tr("Idle"),
    })
}

fn elapsed(st: &State) -> String {
    let mut rows = st.tasks();
    if let Some(first) = rows.next() {
        let count = 1 + rows.count();
        if count > 1 {
            return format!("×{count}");
        }
        if first.phase != smooth_core::agents::Phase::Working {
            return String::new();
        }
        if let Some(secs) = first.requested.and_then(|start| bar::utc(st).checked_sub(start)).filter(|s| *s >= 0) {
            return task_time(secs as u64);
        }
    }
    st.stats.activity.filter(|a| a.active > 0).map_or_else(String::new, |a| task_time(a.seconds as u64))
}

fn task_time(s: u64) -> String {
    if s < 3600 {
        format!("{:02}:{:02}", s / 60, s % 60)
    } else {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

fn format_mmss(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 3600 {
        format!("{}:{:02}", s / 60, s % 60)
    } else {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

/// Short-lived transient states owned by the central `Island::Pill`.
/// Media, AI, and Screenshot now live in their own split satellite islands.
fn legacy_state(st: &State) -> Option<Pill> {
    match st.pill() {
        p @ (Pill::Volume | Pill::Toast | Pill::Code | Pill::Timer) => Some(p),
        _ => None,
    }
}

/// Measured size for any active top island (`Pill`, `Music`, `Ai`, `Shot`).
pub fn island_size(st: &State, sh: &Shared, which: Island) -> (f32, f32) {
    match which {
        Island::Pill => {
            if legacy_state(st).is_some() {
                return bar::legacy_size(st, sh);
            }
            (176.0, 38.0)
        }
        Island::Music => {
            let title = st.track.as_ref().map_or(tr("Now playing"), |t| t.title.as_str());
            let tw = sh.measure(title, 12.5, 600, None).0.ceil();
            ((10.0 + 24.0 + 9.0 + tw + 10.0 + 18.0 + 12.0).clamp(168.0, 224.0), 38.0)
        }
        Island::Ai => {
            let who = agent(st);
            let timer = elapsed(st);
            let sub = if !timer.is_empty() { timer.as_str() } else { phase(st) };
            let w_who = sh.measure(who, 12.5, 600, None).0.ceil();
            let w_sub = sh.measure(sub, 12.0, 600, None).0.ceil();
            ((12.0 + 16.0 + 8.0 + w_who + 8.0 + w_sub + 8.0 + 14.0 + 12.0).clamp(158.0, 232.0), 38.0)
        }
        Island::Shot => bar::shot_pill_size(st, sh),
        _ => (176.0, 38.0),
    }
}

/// Draw a specific top island (`Pill`, `Music`, `Ai`, `Shot`).
pub fn pill_for(ui: &mut Ui, which: Island) {
    match which {
        Island::Pill => draw_anchor_pill(ui),
        Island::Music => draw_music_island(ui),
        Island::Ai => draw_ai_island(ui),
        Island::Shot => draw_shot_island(ui),
        _ => draw_anchor_pill(ui),
    }
}

fn draw_anchor_pill(ui: &mut Ui) {
    let (st, r) = (ui.st, ui.p.area());
    if let Some(p) = legacy_state(st) {
        if let Some((label, act)) = bar::legacy_whole(st, &p) {
            let s = ui.spot(r, &label, r.h / 2.0, act);
            s.alt = Act::Open(What::Menu(Menu::Bar));
            s.glow = None;
        }
        bar::legacy_pill(ui);
        return;
    }

    let spot = ui.spot(r, tr("Control center"), r.h / 2.0, Act::Toggle(What::Control));
    spot.alt = Act::Open(What::Menu(Menu::Bar));
    spot.glow = None;

    let mut a = r.inset(14.0, 0.0);
    let quota_alert = st.stats.tasks.is_some_and(|t| t.exhausted != 0 || t.low != 0);
    let dim_txt = ink_secondary();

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

fn draw_music_island(ui: &mut Ui) {
    let (st, r) = (ui.st, ui.p.area());
    let title = st.track.as_ref().map_or(tr("Now playing"), |t| t.title.as_str());
    let spot = ui.spot(r, title, r.h / 2.0, Act::Toggle(What::Music));
    spot.alt = Act::Media(Cmd::Toggle);
    spot.glow = None;

    let mut a = r.inset(10.0, 0.0);
    let art = a.cut_left(24.0).center(24.0, 24.0);
    if let Some(cover) = &st.cover {
        ui.p.image(&cover.1, art, 7.5, 1.0);
        ui.p.stroke(art, 7.5, 0.9, Color::WHITE.alpha(0.28));
    } else {
        recessed_well(ui, art, 7.5);
        licon(ui, g::MUSIC, art, 11.5, ink_live());
    }
    a.cut_left(9.0);
    let badge = a.cut_right(18.0);
    let playing = st.track.as_ref().is_some_and(|t| t.playing);
    licon(ui, if playing { g::MUSIC } else { g::PAUSE }, badge, 11.5, if playing { ink_live() } else { ink_secondary() });
    a.cut_right(6.0);
    ltext(ui, title, a, 12.5, 600, INK_PRIMARY);
}

fn draw_ai_island(ui: &mut Ui) {
    let (st, r) = (ui.st, ui.p.area());
    let who = agent(st);
    let mut tip_parts: Vec<String> = Vec::new();
    if let Some(thread) = st.lead_task().filter(|t| !t.title.is_empty()) {
        tip_parts.push(thread.title.clone());
    } else {
        tip_parts.push(format!("{who} · {}", phase(st)));
    }
    if let Some(q) = pick_quota(st) {
        tip_parts.push(format!("{} {} ({})", tr("Quota"), bar::percent(q.shown_frac), q.tag));
    }
    tip_parts.push(tr("Click to jump").into());
    let spot = ui.spot(r, &format!("{who} · {}", tr("Open AI tool")), r.h / 2.0, Act::OpenAgentTool);
    spot.alt = Act::Open(What::Widget(Island::Ai));
    spot.tip = Some(tip_parts.join(" · "));
    spot.glow = None;

    let attention = st.ai_attention();
    let col = task_color(st, attention);
    let mut a = r.inset(12.0, 0.0);
    let lead = a.cut_left(16.0);
    orb(ui, lead.cx(), lead.cy(), col, true);
    a.cut_left(8.0);
    let jump = a.cut_right(14.0);
    licon(ui, g::WINDOW, jump, 10.5, ink_secondary());
    a.cut_right(6.0);
    let timer = elapsed(st);
    if !timer.is_empty() {
        let tw = (ui.p.measure(&timer, 12.0, 600) + 4.0).min(54.0);
        lright(ui, &timer, a.cut_right(tw), 12.0, 600, col);
        a.cut_right(6.0);
        ltext(ui, who, a, 12.5, 600, INK_PRIMARY);
    } else {
        let what = phase(st);
        let w_who = (ui.p.measure(who, 12.5, 600) + 4.0).min(a.w * 0.52);
        ltext(ui, who, a.cut_left(w_who), 12.5, 600, INK_PRIMARY);
        a.cut_left(5.0);
        ltext(ui, what, a, 11.5, 500, if attention { ink_warn() } else { ink_secondary() });
    }
}

fn draw_shot_island(ui: &mut Ui) {
    let (st, r) = (ui.st, ui.p.area());
    let s = ui.spot(r, tr("Screenshot"), r.h / 2.0, Act::Open(What::Shot));
    let id = st.shot.map(|s| s.id).filter(|&id| id != 0);
    s.take = id.or_else(|| st.native.as_ref().map(|_| 0));
    s.alt = id.map_or(Act::Open(What::Menu(Menu::Bar)), |id| Act::Open(What::Menu(Menu::Stash(id))));
    s.glow = None;
    bar::draw_shot_pill(ui);
}

/// Compact Mini Music Player popover that blooms directly out of `Island::Music`.
pub fn draw_music(ui: &mut Ui) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    let mut a = ui.p.area().inset(14.0, 13.0);

    let mut head = a.cut_top(48.0);
    let close = head.cut_right(30.0).center(28.0, 28.0);
    glass_circle_btn(ui, close, g::CLOSE, 12.0, tr("Close"), false, Act::Close);
    head.cut_right(8.0);

    let art = head.cut_left(46.0).center(46.0, 46.0);
    let track = st.track.as_ref();
    if let Some(k) = st.cover.as_ref().filter(|_| track.is_some()) {
        ui.p.image(&k.1, art, 12.0, 1.0);
        ui.p.stroke(art, 12.0, 0.9, Color::WHITE.alpha(0.32));
    } else {
        recessed_well(ui, art, 12.0);
        licon(ui, g::MUSIC, art, 18.0, dim_txt);
    }
    head.cut_left(12.0);

    if let Some(t) = track {
        ltext(ui, &t.title, head.cut_top(23.0), 14.0, 600, INK_PRIMARY);
        let sub = if t.artist.is_empty() { t.app.as_str() } else { t.artist.as_str() };
        ltext(ui, sub, head, 12.0, 500, dim_txt);
    } else {
        ltext(ui, tr("Nothing is playing"), head, 13.5, 500, dim_txt);
    }

    a.cut_top(8.0);
    let mut mid = a.cut_top(38.0);
    if let Some(t) = track {
        let keys = mid.cut_right(112.0).center(112.0, 36.0);
        let [p, k, n] = [0.0, 38.0, 76.0].map(|dx| rect(keys.x + dx, keys.y + if dx == 38.0 { 0.0 } else { 2.0 }, if dx == 38.0 { 36.0 } else { 32.0 }, if dx == 38.0 { 36.0 } else { 32.0 }));
        if t.can_prev {
            licon(ui, g::PREV, p, 14.5, INK_PRIMARY.alpha(0.88));
            ui.spot(p, tr("Previous"), 16.0, Act::Media(Cmd::Prev));
        }
        glass_circle_btn(ui, k, if t.playing { g::PAUSE } else { g::PLAY }, 14.0, if t.playing { tr("Pause") } else { tr("Play") }, true, Act::Media(Cmd::Toggle));
        if t.can_next {
            licon(ui, g::NEXT, n, 14.5, INK_PRIMARY.alpha(0.88));
            ui.spot(n, tr("Next"), 16.0, Act::Media(Cmd::Next));
        }
        mid.cut_right(10.0);
        if t.duration > 1.0 {
            let now = t.now().clamp(0.0, t.duration);
            let frac = (now / t.duration) as f32;
            ltext(ui, &format!("{} / {}", format_mmss(now), format_mmss(t.duration)), mid.cut_top(20.0), 11.5, 600, dim_txt);
            let bar = rect(mid.x, mid.cy() - 2.0, mid.w, 4.0);
            ui.p.fill(bar, 2.0, Color::WHITE.alpha(0.14));
            if frac > 0.01 {
                ui.p.fill(rect(bar.x, bar.y, (bar.w * frac).max(4.0), bar.h), 2.0, INK_PRIMARY.alpha(0.88));
            }
        } else {
            ltext(ui, if t.playing { tr("Now playing") } else { tr("Paused") }, mid, 12.0, 500, dim_txt);
        }
    }

    a.cut_top(7.0);
    divider(ui, a.cut_top(1.0));
    a.cut_top(7.0);
    draw_volume_row(ui, a);
}

fn draw_volume_row(ui: &mut Ui, mut vol: Rect) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    let mute_r = vol.cut_left(28.0);
    licon(ui, bar::volume_glyph(st), mute_r, 14.5, dim_txt);
    ui.spot(mute_r, tr("Mute"), 14.0, Act::Mute);
    vol.cut_left(8.0);
    let v = if st.sound.muted { 0.0 } else { st.sound.volume.clamp(0.0, 1.0) };
    lright(ui, &format!("{:.0}%", v * 100.0), vol.cut_right(40.0), 12.0, 600, dim_txt);
    vol.cut_right(6.0);
    let track_r = vol.center(vol.w, 16.0);
    recessed_well(ui, track_r, 8.0);
    if v > 0.005 {
        let fill_w = (track_r.h + (track_r.w - track_r.h) * v).min(track_r.w);
        let level = rect(track_r.x, track_r.y, fill_w, track_r.h).inset(1.0, 1.0);
        let w = Color::WHITE;
        ui.p.fill_gradient(level, 7.0, &[(0.0, w.alpha(0.97)), (1.0, w.alpha(0.82))], false);
    }
    let slider = ui.spot(track_r, tr("Volume"), 8.0, Act::Slide(Slide::Volume));
    slider.role = Role::Slider;
    slider.glow = None;
    slider.value = v;
}

fn sensors(ui: &mut Ui, cpu_cell: Rect, gpu_cell: Rect) {
    let st = ui.st;
    let h = st.stats.hardware.unwrap_or_default();
    let line_col = Color::WHITE.alpha(0.90);
    let dim_txt = ink_secondary();
    let data = [(cpu_cell, "CPU", h.cpu, (!st.cpu.is_empty()).then_some(st.stats.cpu), h.cpu_temp, h.cpu_watts, &st.cpu), (gpu_cell, "GPU", h.gpu, None, h.gpu_temp, h.gpu_watts, &st.gpu)];
    for (cell, name, load, fallback, deg, power, history) in data {
        platter(ui, cell, R_PLATTER);
        let mut a = cell.inset(13.0, 9.0);
        let head = a.cut_top(18.0);
        ltext(ui, name, head, 12.0, 600, dim_txt);
        let label = telemetry::label(deg, power);
        lright(ui, &label, head, 11.5, 600, dim_txt);
        let value = telemetry::load_label(load, fallback);
        ltext(ui, &value, a.cut_left(68.0), 23.0, 600, INK_PRIMARY);
        let mut samples = [0.0_f32; 24];
        let v = telemetry::sparkline(history, &mut samples);
        if v.len() > 1 {
            let chart = a.inset(2.0, 7.0);
            ui.p.chart(chart, v, 1.7, line_col, true);
            ui.p.circle(chart.right(), chart.bottom() - chart.h * v[v.len() - 1], 2.2, line_col);
        }
        ui.spot(cell, name, R_PLATTER, Act::Open(What::Widget(Island::Cpu)));
    }
}

/// Choose the most constrained visible AI quota window for the standalone Control Center ring.
struct QuotaSnapshot {
    used_frac: f32,
    shown_frac: f32,
    tag: String,
    maker: String,
}

pub(super) fn window_tag(w: &Window) -> String {
    if !w.label.is_empty() {
        return w.label.clone();
    }
    match w.length / DAY {
        0 if w.length > 0 => format!("{}h", (w.length / 3600).max(1)),
        1 => "24h".into(),
        2..=10 => format!("{}d", w.length / DAY),
        _ if w.length > 0 => tr("Month").into(),
        _ => tr("Limit").into(),
    }
}

pub(super) fn quota_window<'a>(st: &State, p: &'a Plan, now: i64) -> Option<&'a Window> {
    match st.cfg.ai.number {
        Number::Session => p.windows.iter().find(|w| w.length > 0 && w.length <= DAY).or_else(|| p.windows.first()),
        Number::Week => p.windows.iter().find(|w| w.length > DAY && w.length <= 10 * DAY).or_else(|| p.windows.last()),
        Number::Fullest => p.windows.iter().max_by(|a, b| a.current(now).used.total_cmp(&b.current(now).used)),
    }
}
fn pick_quota(st: &State) -> Option<QuotaSnapshot> {
    let now = bar::utc(st);
    let mut best: Option<(&Plan, Window)> = None;
    for (p, seat) in st.accounts.iter().zip(seats(&st.cfg.ai, &st.accounts)) {
        if seat == Seat::Hidden || p.windows.is_empty() {
            continue;
        }
        let chosen = quota_window(st, p, now);
        if let Some(w) = chosen {
            let cur = w.current(now);
            if best.as_ref().is_none_or(|(_, bw)| cur.used > bw.used) {
                best = Some((p, cur));
            }
        }
    }
    let (plan, w) = best?;
    let used_frac = (w.used / 100.0).clamp(0.0, 1.0);
    let shown_frac = st.cfg.ai.shown(used_frac).clamp(0.0, 1.0);
    Some(QuotaSnapshot { used_frac, shown_frac, tag: window_tag(&w), maker: plan.maker.clone() })
}

fn ai_cards(ui: &mut Ui, status_r: Rect, quota_r: Rect) {
    let st = ui.st;
    let dim_txt = ink_secondary();

    // Left card: AI Agent Status -> clicking jumps directly to Agent tool (T3 Code / active thread).
    platter(ui, status_r, R_PLATTER);
    let hot = st.ai_attention();
    let active = ai_satellite_active(st);
    let col = if hot || active { task_color(st, hot) } else { INK_PRIMARY.alpha(0.75) };
    let mut a = status_r.inset(13.0, 10.0);
    let mut top = a.cut_top(20.0);
    let dot_r = top.cut_left(14.0);
    orb(ui, dot_r.cx(), dot_r.cy(), col, active || hot);
    top.cut_left(6.0);
    licon(ui, g::WINDOW, top.cut_right(14.0), 11.0, dim_txt);
    top.cut_right(4.0);
    let timer = elapsed(st);
    if !timer.is_empty() {
        let tw = (ui.p.measure(&timer, 11.5, 600) + 4.0).min(52.0);
        lright(ui, &timer, top.cut_right(tw), 11.5, 600, col);
        top.cut_right(6.0);
    }
    ltext(ui, agent(st), top, 13.0, 600, INK_PRIMARY);

    a.cut_top(2.0);
    let mid = a.cut_top(18.0);
    ltext(ui, phase(st), mid, 12.0, 500, if hot { ink_warn() } else { dim_txt });

    let bottom_text = if let Some(thread) = st.lead_task().filter(|t| !t.title.is_empty()) {
        thread.title.clone()
    } else if let Some(n) = st.stats.activity.and_then(|act| act.tokens) {
        let value = if n >= 1_000_000 {
            format!("{:.2}M", n as f64 / 1_000_000.0)
        } else if n >= 10_000 {
            format!("{:.1}K", n as f64 / 1000.0)
        } else {
            n.to_string()
        };
        format!("{} · {value} tok", tr("Today"))
    } else {
        tr("Click to jump").into()
    };
    ltext(ui, &bottom_text, a, 11.5, 400, ink_faint());
    ui.spot(status_r, tr("Open AI tool"), R_PLATTER, Act::OpenAgentTool);

    // Right card: Standalone AI Quota Ring -> clicking opens detailed AI limits & threads.
    platter(ui, quota_r, R_PLATTER);
    let mut qa = quota_r.inset(11.0, 9.0);
    let ring_box = qa.cut_left(52.0);
    let (cx, cy) = (ring_box.cx(), ring_box.cy());
    qa.cut_left(8.0);
    if let Some(q) = pick_quota(st) {
        let ring_col = if q.used_frac > 0.92 {
            ink_bad()
        } else if q.used_frac > 0.80 {
            ink_warn()
        } else {
            INK_PRIMARY
        };
        let track = if q.used_frac > 0.80 { ring_col.alpha(0.24) } else { Color::WHITE.alpha(0.15) };
        ui.p.ring(cx, cy, 22.0, 4.2, q.shown_frac, ring_col, track);
        lcenter(ui, &bar::percent(q.shown_frac), ring_box, 11.5, 700, if q.used_frac > 0.80 { ring_col } else { INK_PRIMARY });

        let mut head = qa.cut_top(18.0);
        licon(ui, g::RIGHT, head.cut_right(10.0), 9.5, dim_txt);
        ltext(ui, tr("Quota"), head, 11.5, 600, dim_txt);
        qa.cut_top(2.0);
        ltext(ui, &q.tag, qa.cut_top(20.0), 13.0, 600, INK_PRIMARY);
        ltext(ui, &q.maker, qa, 11.0, 400, ink_faint());
    } else {
        let warn = st.stats.tasks.is_some_and(|t| t.exhausted != 0 || t.low != 0);
        let ring_col = if warn { ink_warn() } else { Color::WHITE.alpha(0.28) };
        ui.p.ring(cx, cy, 22.0, 4.0, if warn { 0.12 } else { 0.0 }, ring_col, Color::WHITE.alpha(0.14));
        lcenter(ui, if warn { "!" } else { "—" }, ring_box, 12.5, 600, if warn { ink_warn() } else { dim_txt });
        let mut head = qa.cut_top(18.0);
        licon(ui, g::RIGHT, head.cut_right(10.0), 9.5, dim_txt);
        ltext(ui, tr("Quota"), head, 11.5, 600, dim_txt);
        qa.cut_top(2.0);
        ltext(ui, tr("AI limits"), qa.cut_top(20.0), 12.0, 600, INK_PRIMARY);
        ltext(ui, tr("Open details"), qa, 11.0, 400, ink_faint());
    }
    ui.spot(quota_r, tr("AI limits"), R_PLATTER, Act::Open(What::Widget(Island::Ai)));
}

fn media_and_sound(ui: &mut Ui, r: Rect) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    platter(ui, r, R_PLATTER);

    let Some(t) = st.track.as_ref() else {
        draw_volume_row(ui, r.inset(14.0, 8.0));
        return;
    };

    let mut inner = r;
    let mut top = inner.cut_top(57.0).inset(14.0, 9.0);
    let art = top.cut_left(38.0).center(38.0, 38.0);
    if let Some(k) = &st.cover {
        ui.p.image(&k.1, art, 10.0, 1.0);
        ui.p.stroke(art, 10.0, 0.9, Color::WHITE.alpha(0.30));
    } else {
        recessed_well(ui, art, 10.0);
        licon(ui, g::HEADPHONES, art, 16.5, dim_txt);
    }
    ui.spot(art, tr("Play"), 10.0, Act::Media(Cmd::Toggle));
    top.cut_left(12.0);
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
    ltext(ui, &t.title, top.cut_top(20.0), 13.5, 600, INK_PRIMARY);
    ltext(ui, &t.artist, top, 12.0, 500, dim_txt);

    divider(ui, inner.cut_top(1.0).inset(14.0, 0.0));
    draw_volume_row(ui, inner.inset(14.0, 8.0));
}

fn display_platter(ui: &mut Ui, r: Rect) {
    let st = ui.st;
    let dim_txt = ink_secondary();
    platter(ui, r, R_PLATTER);
    let connected = st.display.filter(|d| d.connected);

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

    let Some(d) = connected else {
        let mut foot = r.inset(13.0, 8.0);
        let badge = foot.cut_left(26.0).center(26.0, 26.0);
        recessed_well(ui, badge, 8.5);
        licon(ui, g::SCREEN, badge, 13.0, dim_txt);
        foot.cut_left(10.0);
        licon(ui, g::RIGHT, foot.cut_right(12.0), 10.0, ink_faint());
        foot.cut_right(6.0);
        let sw = (ui.p.measure(&status, 11.5, 500) + 6.0).min(foot.w * 0.52);
        lright(ui, &status, foot.cut_right(sw), 11.5, 500, ink_faint());
        ltext(ui, tr("Case display"), foot, 12.5, 600, dim_txt);
        ui.spot(r, tr("Case display"), R_PLATTER, Act::Open(What::Settings(Page::Display)));
        return;
    };

    let mut foot = r.inset(14.0, 9.0);
    let auto_lbl = tr("Auto scene");
    let pill_w = (ui.p.measure(auto_lbl, 12.0, 600) + if d.auto { 36.0 } else { 24.0 }).clamp(94.0, 134.0).ceil();
    let toggle_reserve = pill_w + 16.0;
    let toggle = foot.cut_right(pill_w).center(pill_w, 30.0);
    glass_chip(ui, toggle, auto_lbl, d.auto, Some(ink_live()), Act::Device(monolith_bridge::Choice::Auto(!d.auto)));
    foot.cut_right(10.0);

    let badge = foot.cut_left(34.0).center(34.0, 34.0);
    recessed_well(ui, badge, 10.5);
    licon(ui, g::SCREEN, badge, 15.0, INK_PRIMARY.alpha(0.92));
    foot.cut_left(11.0);

    let hit_r = rect(r.x, r.y, (r.w - toggle_reserve - 10.0).max(120.0), r.h);
    ui.spot(hit_r, tr("Case display"), R_PLATTER, Act::Open(What::Settings(Page::Display)));

    ltext(ui, tr("Case display"), foot.cut_top(19.0), 13.0, 600, INK_PRIMARY);
    ltext(ui, &status, foot, 11.5, 500, dim_txt);
}

pub fn draw(ui: &mut Ui) {
    let st = ui.st;
    let l = ControlLayout::of(st, ui.p.area());

    for (b, (glyph, label, act)) in
        l.btns.into_iter().zip([(g::CLOSE, tr("Close"), Act::Close), (g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::General))), (g::SEARCH, tr("Search"), Act::Open(What::Start))])
    {
        glass_circle_btn(ui, b, glyph, 13.5, label, false, act);
    }

    let mut head = l.head;
    head.cut_left(2.0);
    let dot_r = head.cut_left(14.0);
    let dot_col = if st.ai_attention() {
        ink_warn()
    } else if ai_satellite_active(st) {
        ink_live()
    } else {
        INK_PRIMARY.alpha(0.75)
    };
    orb(ui, dot_r.cx(), dot_r.cy(), dot_col, ai_satellite_active(st));
    head.cut_left(7.0);
    let clock = st.clock(minutes(st.now));
    let clock_w = ui.p.measure(&clock, 15.5, 600) + 10.0;
    ltext(ui, &clock, head.cut_left(clock_w), 15.5, 600, INK_PRIMARY);
    ltext(ui, smooth_core::APP, rect(head.x, head.y + 1.0, head.w, head.h - 1.0), 12.5, 500, ink_faint());

    let dock_items = [
        (g::PICTURE, tr("Screenshot"), true, Act::Capture),
        (g::STASH, tr("Clipboard"), true, Act::Open(What::Clips)),
        (g::PICKER, tr("Colour picker"), true, Act::ColorPicker),
        (g::PIN, tr("Pin latest"), st.has_latest_shot(), Act::PinLatest),
    ];
    for (r, (gl, label, enabled, act)) in l.dock.into_iter().zip(dock_items) {
        glass_action_tile(ui, r, gl, label, enabled, act);
    }

    sensors(ui, l.cpu, l.gpu);
    ai_cards(ui, l.ai_status, l.ai_quota);
    media_and_sound(ui, l.media);
    display_platter(ui, l.display);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_gfx;
    use smooth_compose::Gfx;
    use smooth_core::agents::{Agent, Phase};
    use smooth_core::color::rgb;
    use smooth_core::i18n::{set_locale, Locale};
    use smooth_core::stash::{Picture, StashKind};
    use std::time::{Duration, Instant};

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
            sources: 1,
        }
    }

    fn mock_plan(now: i64) -> Plan {
        Plan {
            id: "codex-1".into(),
            name: "Codex".into(),
            maker: "OpenAI".into(),
            windows: vec![Window { label: "5h".into(), used: 26.0, resets_at: now + 7200, length: 5 * 3600 }, Window { label: "7d".into(), used: 41.0, resets_at: now + 3 * DAY, length: 7 * DAY }],
            spare: 0,
            seen: now,
        }
    }

    fn base_state() -> State {
        let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: Locale::En };
        let mut st = State::new(Default::default(), look);
        st.now = 15 * 3600;
        st
    }

    fn note(id: u32) -> smooth_platform::notify::Note {
        smooth_platform::notify::Note { id, app: "Tests".into(), aumid: String::new(), title: "Build finished".into(), body: "Release notes are ready".into(), at: 0, face: None, link: None }
    }

    fn render_island(gfx: &Gfx, ctx: Ctx, st: &State, which: Island, expected_h: f32) -> windows::core::Result<Vec<Spot>> {
        let (w, h) = island_size(st, &gfx.shared, which);
        assert_eq!(h, expected_h);
        assert!(w > 0.0 && w.fract() == 0.0);
        let mut spots = Vec::new();
        let pixels = gfx.offscreen(w as u32, h as u32, 1.0, |p| {
            assert_eq!((p.area().w, p.area().h), (w, h));
            let mut ui = Ui::new(p, st, ctx);
            pill_for(&mut ui, which);
            for s in &ui.out.spots {
                assert!(s.r.x >= 0.0 && s.r.y >= 0.0 && s.r.right() <= w && s.r.bottom() <= h, "spot {} lies outside {w}x{h}: {:?}", s.label, s.r);
            }
            spots = ui.out.spots;
        })?;
        assert!(pixels.chunks(4).any(|px| px[3] != 0), "island {which:?} painted nothing");
        Ok(spots)
    }

    fn top_at(spots: &[Spot], x: f32, y: f32) -> Option<&Spot> {
        spots.iter().rev().find(|s| s.r.contains(x, y))
    }

    #[test]
    fn legacy_pills_use_their_flow_size_and_paint_without_clipping() -> windows::core::Result<()> {
        let gfx = test_gfx()?;
        let ctx = Ctx { monitor: 0, w: 1920.0, h: 1080.0 };

        let mut volume = base_state();
        volume.sound.volume = 0.42;
        volume.volume_until = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(volume.pill(), Pill::Volume);
        let spots = render_island(&gfx, ctx, &volume, Island::Pill, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert_eq!(spots[0].glow, None);
        assert!(matches!(&spots[0].act, Act::Toggle(What::Control)));

        let mut timer = base_state();
        timer.timer = Some(Timer { total: 300, ends: Instant::now() + Duration::from_secs(125), paused: None, focus: false });
        assert_eq!(timer.pill(), Pill::Timer);
        let spots = render_island(&gfx, ctx, &timer, Island::Pill, bar::PILL_H)?;
        assert_eq!(spots.len(), 3);
        let pause = spots.iter().find(|s| matches!(&s.act, Act::TimerPause)).unwrap();
        let stop = spots.iter().find(|s| matches!(&s.act, Act::TimerStop)).unwrap();
        assert!(top_at(&spots, pause.r.cx(), pause.r.cy()).is_some_and(|s| matches!(&s.act, Act::TimerPause)));
        assert!(top_at(&spots, stop.r.cx(), stop.r.cy()).is_some_and(|s| matches!(&s.act, Act::TimerStop)));

        let mut toast = base_state();
        toast.toast = Some(Toast { note: note(7), until: Instant::now() + Duration::from_secs(60), to: To::Sender });
        let spots = render_island(&gfx, ctx, &toast, Island::Pill, 62.0)?;
        assert_eq!(spots.len(), 2);
        let dismiss = spots.iter().find(|s| matches!(&s.act, Act::NoteDismiss(7))).unwrap();
        assert!(top_at(&spots, dismiss.r.cx(), dismiss.r.cy()).is_some_and(|s| matches!(&s.act, Act::NoteDismiss(7))));
        assert!(top_at(&spots, 4.0, 31.0).is_some_and(|s| matches!(&s.act, Act::NoteOpen(7))));

        let mut code = base_state();
        code.code = Some(Code { digits: "482913".into(), from: "Tests".into(), copied: false, until: Instant::now() + Duration::from_secs(60) });
        let spots = render_island(&gfx, ctx, &code, Island::Pill, bar::PILL_H)?;
        assert_eq!(spots.len(), 1);
        assert!(matches!(&spots[0].act, Act::CopyCode));

        // Dedicated satellites: AI (jumps straight to tool), Music (opens mini player), Shot (drags & previews).
        let mut sat = base_state();
        sat.agents = Some(vec![Agent {
            requested: None,
            helper: false,
            provider: "T3 Code".into(),
            id: "thread-1".into(),
            title: "Fix layout".into(),
            project: "Monolith".into(),
            run: "run-1".into(),
            phase: Phase::Question,
        }]);
        sat.track = Some(mock_track());
        sat.stash.push(StashKind::Image("C:\\shot.png".into()), 0, Some(Picture { w: 160, h: 90, bytes: 1, shot: true }));
        let id = sat.stash.items[0].id;
        sat.shot = Some(Shot { id, until: Instant::now() + Duration::from_secs(60), away: false });

        let ai_spots = render_island(&gfx, ctx, &sat, Island::Ai, 38.0)?;
        assert!(matches!(ai_spots[0].act, Act::OpenAgentTool));
        assert!(matches!(ai_spots[0].alt, Act::Open(What::Widget(Island::Ai))));

        let music_spots = render_island(&gfx, ctx, &sat, Island::Music, 38.0)?;
        assert!(matches!(music_spots[0].act, Act::Toggle(What::Music)));
        assert!(matches!(music_spots[0].alt, Act::Media(Cmd::Toggle)));

        let shot_spots = render_island(&gfx, ctx, &sat, Island::Shot, bar::PILL_H)?;
        assert!(matches!(shot_spots[0].act, Act::Open(What::Shot)));
        assert_eq!(shot_spots[0].take, Some(id));

        // Mini Music Player popover fits cleanly and exposes transport + volume.
        let (mw, mh) = MUSIC_SIZE;
        let _ = gfx.offscreen(mw as u32, mh as u32, 1.0, |p| {
            let mut ui = Ui::new(p, &sat, ctx);
            draw_music(&mut ui);
            assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::Media(Cmd::Toggle))));
            assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::Media(Cmd::Next))));
            assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::Slide(Slide::Volume))));
            assert!(ui.out.spots.iter().all(|s| s.r.x >= 0.0 && s.r.y >= 0.0 && s.r.right() <= mw && s.r.bottom() <= mh));
        })?;
        Ok(())
    }

    #[test]
    fn ai_preview_grows_in_place_and_keeps_each_thread_clickable() -> windows::core::Result<()> {
        use crate::{layout, views};
        let gfx = test_gfx()?;
        let ctx = Ctx { monitor: 1, w: 1920., h: 1080. };
        let mut st = base_state();
        st.cfg.alerts.agents = smooth_core::config::Agents::All;
        st.track = Some(mock_track());
        st.accounts = vec![mock_plan(bar::utc(&st))];
        let what = What::AiActivity;
        let mut single_height = 0.;
        for count in [1, 2, 7, 1, 0] {
            st.agents = Some(
                (0..count)
                    .map(|i| Agent {
                        id: format!("session-{i}"),
                        run: "run".into(),
                        requested: Some(bar::utc(&st) - 43),
                        title: format!("Task {i}"),
                        project: "Monolith".into(),
                        helper: i > 0,
                        provider: if i == 0 { "Codex".into() } else { "Gemini · lys".into() },
                        phase: Phase::Working,
                    })
                    .collect(),
            );
            let compact = layout::islands(&st, &gfx.shared, ctx, None);
            let (w, h) = views::size(&st, &gfx.shared, ctx, &what);
            let expanded = layout::islands(&st, &gfx.shared, ctx, Some((Island::Ai, (w, h))));
            let find = |slots: &[(Island, Rect)], id| slots.iter().find(|(i, _)| *i == id).unwrap().1;
            for id in [Island::Pill, Island::Music] {
                assert_eq!(find(&expanded, id), find(&compact, id));
            }
            if count > 0 {
                assert_eq!(find(&expanded, Island::Ai).x, find(&compact, Island::Ai).x);
            }
            match count {
                1 if single_height == 0. => single_height = h,
                0 | 1 => assert_eq!(h, single_height),
                _ => assert!(h > single_height),
            }
            let mut list = None;
            gfx.offscreen(w as u32, h as u32, 1., |p| {
                let mut ui = Ui::new(p, &st, ctx);
                views::draw(&mut ui, &what);
                let jump = top_at(&ui.out.spots, 70., 12.).unwrap();
                assert!(matches!(jump.act, Act::OpenAgentTool));
                assert!(matches!(jump.alt, Act::Open(What::Widget(Island::Ai))));
                let foot = top_at(&ui.out.spots, w / 2., h - 30.).unwrap();
                assert!(matches!(foot.act, Act::Open(What::Widget(Island::Ai))));
                list = ui.out.body;
            })?;
            if count == 0 {
                assert!(list.is_none());
                continue;
            }
            let (area, total) = list.unwrap();
            assert_eq!(total > area.h, count > 5);
            gfx.offscreen(area.w as u32, total as u32, 1., |p| {
                let mut ui = Ui::new(p, &st, ctx);
                views::body(&mut ui, &what);
                assert_eq!(ui.out.spots.len(), count);
                for (i, s) in ui.out.spots.iter().enumerate() {
                    assert!(matches!(&s.act, Act::Agent(id) if id==&format!("session-{i}")));
                    assert!(s.r.bottom() <= total);
                }
            })?;
        }
        Ok(())
    }

    #[test]
    fn ai_priorities_and_timer_follow_the_same_thread_as_the_click() {
        let mut st = base_state();
        st.cfg.alerts.agents = smooth_core::config::Agents::All;
        let make = |id: &str, phase| Agent {
            requested: Some(bar::utc(&st) - 70),
            helper: false,
            provider: "Codex".into(),
            id: id.into(),
            title: "Task".into(),
            project: "Test".into(),
            run: id.into(),
            phase,
        };
        let mut rows = vec![make("running", Phase::Working), make("failed", Phase::Failed), make("ask", Phase::Question)];
        st.agents = Some(rows.clone());
        assert_eq!(st.lead_task(), st.task_rows().first().copied());
        assert_eq!(st.lead_task().unwrap().id, "ask");
        assert_eq!(elapsed(&st), "×3");
        rows.pop();
        st.agents = Some(rows.clone());
        assert!(st.ai_attention());
        assert_eq!(st.lead_task().unwrap().id, "failed");
        assert_eq!(phase(&st), bar::doing(Phase::Failed));
        rows.pop();
        st.agents = Some(rows);
        assert!(!st.ai_attention());
        assert!(elapsed(&st).starts_with("01:"));
        assert_eq!(task_time(3601), "1:00:01");
        st.cfg.alerts.agents = smooth_core::config::Agents::Off;
        assert!(st.lead_task().is_none() && st.busy_agents().is_empty());
        assert!(elapsed(&st).is_empty());
    }

    #[test]
    fn running_agent_is_clickable_on_both_island_and_control_card() -> windows::core::Result<()> {
        let gfx = test_gfx()?;
        let ctx = Ctx { monitor: 0, w: 1920.0, h: 1080.0 };
        let mut st = base_state();
        st.cfg.alerts.agents = smooth_core::config::Agents::All;
        st.agents = Some(vec![Agent {
            requested: None,
            helper: false,
            provider: "T3 Code".into(),
            id: "live".into(),
            title: "Running task".into(),
            project: "Test".into(),
            run: "run".into(),
            phase: Phase::Working,
        }]);
        st.stats.tasks = Some(monolith_bridge::Tasks { phase: monolith_bridge::TaskPhase::Thinking, codex: 1, ..Default::default() });
        let spots = render_island(&gfx, ctx, &st, Island::Ai, 38.0)?;
        let (w, h) = island_size(&st, &gfx.shared, Island::Ai);
        assert!(matches!(top_at(&spots, w / 2., h / 2.).map(|s| &s.act), Some(Act::OpenAgentTool)));
        let (w, h) = control_size(&st);
        gfx.offscreen(w as u32, h as u32, 1.0, |p| {
            let card = ControlLayout::of(&st, p.area()).ai_status;
            let mut ui = Ui::new(p, &st, ctx);
            draw(&mut ui);
            assert!(matches!(top_at(&ui.out.spots, card.cx(), card.cy()).map(|s| &s.act), Some(Act::OpenAgentTool)));
        })?;
        Ok(())
    }

    #[test]
    fn ai_and_media_split_out_without_hijacking_the_anchor_pill() {
        let mut st = base_state();
        st.cfg.alerts.agents = smooth_core::config::Agents::Needed;
        st.agents = Some(vec![Agent {
            requested: None,
            helper: false,
            provider: "T3 Code".into(),
            id: "thread-1".into(),
            title: "Fix".into(),
            project: "Monolith".into(),
            run: "run-1".into(),
            phase: Phase::Question,
        }]);
        assert!(ai_satellite_active(&st));
        assert_eq!(legacy_state(&st), None, "AI uses its own satellite island instead of hijacking the anchor pill");

        st.timer = Some(Timer { total: 300, ends: Instant::now() + Duration::from_secs(125), paused: None, focus: false });
        assert_eq!(legacy_state(&st), Some(Pill::Timer));

        st.volume_until = Some(Instant::now() + Duration::from_secs(60));
        assert_eq!(legacy_state(&st), Some(Pill::Volume));
    }

    #[test]
    fn liquid_glass_capsule_and_control_center_fit_concentric_bounds() -> windows::core::Result<()> {
        // WIC export needs its own apartment even when this test runs alone.
        use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
        struct Apartment;
        impl Drop for Apartment {
            fn drop(&mut self) {
                unsafe { RoUninitialize() };
            }
        }
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let _apartment = Apartment;
        let gfx = test_gfx()?;
        let ctx = Ctx { monitor: 0, w: 1920.0, h: 1080.0 };
        let fixed_now = 1_760_000_000_i64;

        for locale in [Locale::Zh, Locale::En] {
            set_locale(locale);
            for scale in [1.0_f32, 1.5, 2.0] {
                let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale };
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
                st.accounts = vec![mock_plan(fixed_now)];
                st.sound.volume = 0.68;
                st.track = Some(mock_track());
                st.display = Some(mock_display());

                for which in [Island::Pill, Island::Music, Island::Ai] {
                    let (pw, ph) = island_size(&st, &gfx.shared, which);
                    assert_eq!(ph, 38.0);
                    let _ = gfx.offscreen((pw * scale) as u32, (ph * scale) as u32, scale, |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        pill_for(&mut ui, which);
                        assert_eq!(ui.out.spots.len(), 1);
                    })?;
                }

                let (cw, ch) = control_size(&st);
                assert_eq!(sub_lenses(&st, rect(0.0, 0.0, cw, ch)).len(), 13);
                let _ = gfx.offscreen((cw * scale) as u32, (ch * scale) as u32, scale, |p| {
                    let mut ui = Ui::new(p, &st, ctx);
                    draw(&mut ui);
                    assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::Capture)));
                    assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::Open(What::Clips))));
                    assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::ColorPicker)));
                    assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::PinLatest)));
                    assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::OpenAgentTool)));
                    assert!(ui.out.spots.iter().any(|s| matches!(s.act, Act::Open(What::Widget(Island::Ai)))));
                    for s in &ui.out.spots {
                        assert!(s.r.x >= 15.5 && s.r.y >= 13.5 && s.r.right() <= cw - 15.5 && s.r.bottom() <= ch - 13.5, "spot {} {:?} violates inset", s.label, s.r);
                    }
                })?;

                // Adaptive compact height when nothing is playing and display is offline.
                st.track = None;
                st.display = None;
                let (_, compact_h) = control_size(&st);
                assert!(compact_h < ch - 60.0);
            }
        }

        if let Some(dir) = std::env::var_os("MONOLITH_EXPORT_ISLAND").map(std::path::PathBuf::from) {
            std::fs::create_dir_all(&dir).unwrap();
            set_locale(Locale::Zh);
            let k = 1.5_f32;
            let (bg_w, bg_h) = (780.0_f32, 640.0_f32);
            let (px_w, px_h) = ((bg_w * k) as u32, (bg_h * k) as u32);

            for (fname, mode) in [("ios27-reference-match.png", 0_u8), ("dark-liquid-glass.png", 1_u8), ("light-liquid-glass.png", 2_u8)] {
                let dark = mode == 1;
                let look = smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: Locale::Zh };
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
                st.stats.activity = Some(monolith_bridge::Activity { active: 1, seconds: 206, attention: false, tokens: Some(128_400) });
                st.stats.tasks = Some(monolith_bridge::Tasks { phase: monolith_bridge::TaskPhase::Thinking, codex: 1, ..Default::default() });
                st.accounts = vec![Plan {
                    id: "codex-1".into(),
                    name: "Codex".into(),
                    maker: "OpenAI".into(),
                    windows: vec![Window { label: "5h".into(), used: 26.0, resets_at: 0, length: 5 * 3600 }],
                    spare: 0,
                    seen: 0,
                }];
                st.sound.volume = 0.72;
                st.display = Some(mock_display());
                let mut cover_px = Vec::with_capacity(48 * 48 * 4);
                for y in 0..48 {
                    for x in 0..48 {
                        cover_px.extend_from_slice(&[(140 + y * 2).min(255) as u8, (60 + x * 2).min(255) as u8, (210 - y).max(40) as u8, 255]);
                    }
                }
                let raw_cover = std::sync::Arc::new(smooth_platform::image::Pixels { w: 48, h: 48, bgra: cover_px.clone() });
                st.cover = Some((raw_cover, smooth_compose::Bitmap::new(48, 48, cover_px)));
                st.track = Some(mock_track());

                let mut canvas = gfx.offscreen(px_w, px_h, k, |p| {
                    let area = p.area();
                    if mode == 0 {
                        p.fill_gradient(area, 0.0, &[(0.0, rgb(0xcfc5b9)), (0.48, rgb(0xa89f96)), (1.0, rgb(0x697482))], true);
                        p.fill(rect(470.0, -30.0, 340.0, 470.0), 150.0, rgb(0xe7dfd5));
                        p.stroke(rect(470.0, -30.0, 340.0, 470.0), 150.0, 3.0, Color::WHITE.alpha(0.75));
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
                        p.fill(rect(240.0, 18.0, 215.0, 125.0), 16.0, rgb(0x0084e8));
                        p.text(
                            "LOTUS OPTICS!",
                            rect(256.0, 74.0, 190.0, 32.0),
                            smooth_compose::TextStyle { size: 22.0, weight: 700, align: smooth_compose::Align::Left, color: rgb(0xfacc15), wrap: false },
                        );
                        let pdf = rect(238.0, 160.0, 360.0, 435.0);
                        p.fill_gradient(pdf, 18.0, &[(0.0, rgb(0x1b3b1a)), (1.0, rgb(0x0f2612))], false);
                        p.stroke(pdf, 18.0, 2.0, Color::WHITE.alpha(0.50));
                        p.circle(365.0, 465.0, 112.0, rgb(0xb91c1c));
                        p.circle(365.0, 465.0, 108.0, rgb(0xdc2626));
                        for s in -4..=4 {
                            p.fill(rect(275.0 + (s * 20) as f32, 456.0 - (s * 5) as f32, 12.0, 4.0), 2.0, rgb(0xfef2f2));
                            p.fill(rect(275.0 + (s * 20) as f32, 468.0 - (s * 5) as f32, 12.0, 4.0), 2.0, rgb(0xfef2f2));
                        }
                        for gx in [468.0, 514.0, 558.0] {
                            p.fill_gradient(rect(gx, 370.0, 24.0, 195.0), 10.0, &[(0.0, rgb(0xfde68a)), (1.0, rgb(0xd97706))], false);
                            p.stroke(rect(gx, 370.0, 24.0, 195.0), 10.0, 1.5, Color::WHITE.alpha(0.75));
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
                        let browser = rect(372.0, 18.0, 382.0, 604.0);
                        p.fill(browser, 14.0, rgb(0xffffff));
                        p.stroke(browser, 14.0, 2.0, rgb(0x9ca3af));
                        p.fill(rect(browser.x, browser.y, browser.w, 36.0), 14.0, rgb(0xe5e7eb));
                        p.fill(rect(browser.x + 16.0, browser.y + 48.0, browser.w - 32.0, 6.0), 3.0, rgb(0x2563eb));
                        let mut ty = browser.y + 68.0;
                        for i in 0..20 {
                            if i % 5 == 4 {
                                p.fill(rect(browser.x + 16.0, ty + 8.0, browser.w - 32.0, 3.0), 1.5, rgb(0x6366f1));
                            } else {
                                let line = if i % 3 == 0 {
                                    "Obsidian-to-Liquid-Glass Dynamic Multi-Island"
                                } else if i % 3 == 1 {
                                    "Progressive Multi-Scale Optical Blur & Snell Lensing"
                                } else {
                                    "Independent AI Quota Ring & Direct Agent Jump"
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

                // Top Row: 3 Split Dynamic Islands (Music + Anchor Pill + AI)
                let cluster = [Island::Music, Island::Pill, Island::Ai];
                let sizes: Vec<(Island, (f32, f32))> = cluster.into_iter().map(|i| (i, island_size(&st, &gfx.shared, i))).collect();
                let total_w: f32 = sizes.iter().map(|(_, (w, _))| *w).sum::<f32>() + 16.0;
                let mut ix = ((bg_w - total_w) * 0.5).round();
                for (which, (pw, ph)) in sizes {
                    let px = gfx.offscreen((pw * k) as u32, (ph * k) as u32, k, |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        pill_for(&mut ui, which);
                    })?;
                    smooth_compose::optics::composite_preview(
                        &mut canvas,
                        px_w as i32,
                        px_h as i32,
                        Shape { rect: rect(ix * k, 28.0 * k, pw * k, ph * k), radius: 19.0 * k },
                        &[],
                        k,
                        dark,
                        st.cfg.look.tint,
                        &px,
                    );
                    ix += pw + 8.0;
                }

                // Center: Expanded Control Center with Quick Action Dock & AI Quota Ring
                let (cw, ch) = control_size(&st);
                let subs_scaled: Vec<Shape> =
                    sub_lenses(&st, rect(0.0, 0.0, cw, ch)).into_iter().map(|s| Shape { rect: rect(s.rect.x * k, s.rect.y * k, s.rect.w * k, s.rect.h * k), radius: s.radius * k }).collect();
                let cc_px = gfx.offscreen((cw * k) as u32, (ch * k) as u32, k, |p| {
                    let mut ui = Ui::new(p, &st, ctx);
                    draw(&mut ui);
                })?;
                smooth_compose::optics::composite_preview(
                    &mut canvas,
                    px_w as i32,
                    px_h as i32,
                    Shape { rect: rect(((bg_w - cw) * 0.5) * k, 102.0 * k, cw * k, ch * k), radius: 34.0 * k },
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
