//! The panels that open above the smaller islands.
use super::bar::*;
use crate::state::*;
use crate::ui::*;
use smooth_core::agents::{Agent, Phase};
use smooth_core::config::{Agents, Count, Island, Seat};
use smooth_core::date::{span, DAY};
use smooth_core::i18n::{plural, tr};
use smooth_core::usage::{seats, Plan, Window};
use smooth_core::{rect, Rect};

const PAD: f32 = 18.0;
const TOP: usize = 6;

pub fn size(st: &State, ctx: Ctx, w: &What) -> (f32, f32) {
    let max = ctx.h - 90.0;
    match w {
        What::Widget(i) => match i {
            Island::Memory | Island::Cpu => {
                let rows = if *i == Island::Cpu { hardware_height(st) } else { 0.0 };
                (340.0, (PAD * 2.0 + 30.0 + 92.0 + rows + 34.0 + TOP as f32 * 38.0).min(max))
            }
            Island::Network => (340.0, PAD * 2.0 + 30.0 + 150.0 + 66.0),
            Island::Disk => (330.0, PAD * 2.0 + 34.0 + st.stats.disks.len().max(1) as f32 * 72.0 + 40.0),
            Island::Ai => (404.0, (PAD * 2.0 + 34.0 + activity_height(st) + limits_height(st) - 10.0).min(max).min(620.0)),
            Island::Pill => (300.0, 200.0),
        },
        _ => (300.0, 200.0),
    }
}

fn title(ui: &mut Ui, a: &mut Rect, s: &str, right: &str) {
    let mut h = a.cut_top(24.0);
    a.cut_top(6.0);
    let w = ui.p.measure(right, 12.5, 400) + 4.0;
    ui.right(right, h.cut_right(w), 12.5, 400, ui.c.dim);
    ui.text(s, h, 15.0, 600, ui.c.text);
}

pub fn draw(ui: &mut Ui, w: &What) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    let What::Widget(i) = *w else { return };
    match i {
        Island::Memory => {
            let s = &st.stats;
            let v = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 } else { 0.0 };
            title(ui, &mut a, tr("Memory"), &format!("{} / {}", bytes(s.mem_used), bytes(s.mem_total)));
            big(ui, &mut a, v, tr("in use"));
            top(ui, a, true);
        }
        Island::Cpu => {
            title(ui, &mut a, tr("Processor"), "");
            let mut r = a.cut_top(80.0);
            a.cut_top(12.0);
            ui.card(r);
            r = r.inset(14.0, 12.0);
            ui.text(&percent(st.stats.cpu), r.cut_left(86.0), 26.0, 600, c.text);
            let mut h: Vec<f32> = st.cpu.iter().copied().collect();
            while h.len() < 60 {
                h.insert(0, 0.0);
            }
            ui.p.chart(r, &h, 2.0, load_color(&c, st.stats.cpu), true);
            hardware(ui, &mut a);
            top(ui, a, false);
        }
        Island::Network => {
            title(ui, &mut a, tr("Network"), "");
            let r = a.cut_top(138.0);
            a.cut_top(12.0);
            ui.card(r);
            let peak = st.traffic.iter().flat_map(|t| [t.0, t.1]).fold(64.0 * 1024.0, f32::max);
            for (k, col) in [(0, c.accent), (1, c.good)] {
                let mut h: Vec<f32> = st.traffic.iter().map(|t| if k == 0 { t.0 } else { t.1 } / peak).collect();
                while h.len() < 60 {
                    h.insert(0, 0.0);
                }
                ui.p.chart(r.inset(12.0, 16.0), &h, 2.0, col, k == 0);
            }
            ui.right(&speed(peak as f64), rect(r.x, r.y + 5.0, r.w - 10.0, 14.0), 10.5, 400, c.faint);
            for (r, (l, v, col)) in a.columns(2, 10.0).into_iter().zip([(tr("Download"), st.stats.down, c.accent), (tr("Upload"), st.stats.up, c.good)]) {
                ui.card(r);
                ui.p.circle(r.x + 17.0, r.y + 21.0, 4.0, col);
                ui.text(l, rect(r.x + 28.0, r.y + 11.0, r.w - 34.0, 18.0), 12.0, 400, c.dim);
                ui.text(&speed(v), rect(r.x + 14.0, r.y + 31.0, r.w - 20.0, 22.0), 15.0, 600, c.text);
            }
        }
        Island::Disk => {
            title(ui, &mut a, tr("Disks"), "");
            a.cut_top(4.0);
            for d in &st.stats.disks {
                let r = a.cut_top(72.0).inset(0.0, 4.0);
                ui.card(r);
                let mut q = r.inset(14.0, 11.0);
                let name = if d.label.is_empty() { format!("{} {}:", tr("Disk"), d.letter) } else { format!("{} ({}:)", d.label, d.letter) };
                let mut t = q.cut_top(20.0);
                ui.right(&format!("{} {} · {} {}", percent(d.busy), tr("active"), bytes(d.free), tr("free")), t.cut_right(180.0), 12.0, 400, c.dim);
                ui.text(&name, t, 13.0, 600, c.text);
                let b = rect(q.x, q.bottom() - 10.0, q.w, 7.0);
                let v = 1.0 - d.free as f32 / d.total.max(1) as f32;
                ui.p.fill(b, 3.5, c.track);
                ui.p.fill(rect(b.x, b.y, (b.w * v).max(7.0), b.h), 3.5, load_color(&c, v));
                ui.spot(r, &name, 16.0, Act::Url(format!("{}:\\", d.letter)));
            }
            a.cut_top(6.0);
            ui.button(a.cut_top(34.0), None, tr("Free up space"), Kind::Normal, Act::Url("ms-settings:storagesense".into()));
        }
        Island::Ai => limits(ui, a),
        Island::Pill => {}
    }
}

fn big(ui: &mut Ui, a: &mut Rect, v: f32, what: &str) {
    let c = ui.c;
    let r = a.cut_top(80.0);
    a.cut_top(12.0);
    ui.card(r);
    let mut q = r.inset(16.0, 0.0);
    let ring = q.cut_left(56.0);
    ui.p.ring(ring.cx(), ring.cy(), 24.0, 6.0, v, load_color(&c, v), c.track);
    q.cut_left(16.0);
    ui.text(&percent(v), rect(q.x, q.cy() - 25.0, q.w, 32.0), 26.0, 600, c.text);
    ui.text(what, rect(q.x, q.cy() + 7.0, q.w, 18.0), 12.5, 400, c.dim);
}

/// Small loads with a digit after the point, or everything would be 0%.
fn share(v: f32) -> String {
    let p = v * 100.0;
    if p < 9.95 {
        format!("{p:.1}%")
    } else {
        format!("{p:.0}%")
    }
}
fn hardware_height(st: &State) -> f32 {
    if st.stats.hardware.is_some() {
        102.0
    } else {
        0.0
    }
}

fn hardware(ui: &mut Ui, a: &mut Rect) {
    let Some(h) = ui.st.stats.hardware else { return };
    let card = a.cut_top(92.0);
    a.cut_top(10.0);
    ui.card(card);
    let mut rows = card.inset(14.0, 7.0);
    let val = |n: Option<f32>, unit: &str| n.map_or_else(|| "—".into(), |v| format!("{v:.0}{unit}"));
    let cpu = format!("{}    {}", val(h.cpu_temp, "°C"), val(h.cpu_watts, " W"));
    let gpu = format!("{}    {}    {}", val(h.gpu, "%"), val(h.gpu_temp, "°C"), val(h.gpu_watts, " W"));
    let game = format!("{}    1% Low  {}", val(h.fps, ""), val(h.low, ""));
    let mem = h.vram.map_or_else(|| "—".into(), |(used, total)| format!("{used:.1} / {total:.1} GiB"));
    let last = if h.fps.is_some() { ("FPS", game) } else { ("VRAM", mem) };
    for (label, value) in [("CPU", cpu), ("GPU", gpu), last] {
        let mut row = rows.cut_top(26.0);
        ui.text(label, row.cut_left(55.0), 12.0, 600, ui.c.dim);
        ui.right(&value, row, 13.0, 600, ui.c.text);
    }
}

fn activity_height(st: &State) -> f32 {
    if st.stats.activity.is_some() {
        64.0 + if st.stats.tasks.is_some_and(|t| t.exhausted | t.low != 0) { 22.0 } else { 0.0 }
    } else {
        0.0
    }
}

fn activity(ui: &mut Ui, a: &mut Rect) {
    let Some(b) = ui.st.stats.activity else { return };
    let card = a.cut_top(activity_height(ui.st) - 10.0);
    a.cut_top(10.0);
    ui.card(card);
    let mut r = card.inset(13.0, 6.0);
    let mut head = r.cut_top(22.0);
    let (label, color) = if b.attention {
        (tr("Needs attention"), ui.c.warn)
    } else if b.active > 0 {
        (tr("Running"), ui.c.good)
    } else {
        (tr("Idle"), ui.c.dim)
    };
    ui.text(task_label(ui.st).unwrap_or(label), head.cut_left(150.0), 13.0, 600, color);
    if b.active > 0 {
        ui.right(&format!("×{}    {:02}:{:02}:{:02}", b.active, b.seconds / 3600, b.seconds / 60 % 60, b.seconds % 60), head, 13.0, 600, ui.c.text);
    }
    let mut detail = r.cut_top(20.0);
    let sources = ui.st.stats.tasks.filter(|t| t.codex > 0 || t.gemini > 0).map_or_else(
        || "Monolith".to_owned(),
        |t| [("Codex", t.codex), ("Gemini", t.gemini)].into_iter().filter(|(_, count)| *count > 0).map(|(n, count)| format!("{n} ×{count}")).collect::<Vec<_>>().join("  "),
    );
    ui.text(&sources, detail.cut_left(160.0), 12.0, 400, ui.c.dim);
    if let Some(t) = ui.st.stats.tasks.filter(|t| t.exhausted | t.low != 0) {
        let warning = quota_warning(t);
        ui.text(&warning, r, 12.0, 600, ui.c.warn);
        ui.spot(r, &warning, 4., Act::None).tip = Some(warning.clone());
    }
    if let Some(n) = b.tokens {
        ui.right(&format!("{}  {n} tokens", tr("Today")), detail, 12.0, 400, ui.c.dim);
    }
}

fn top(ui: &mut Ui, mut a: Rect, memory: bool) {
    let (st, c) = (ui.st, ui.c);
    ui.text(if memory { tr("Takes the most memory") } else { tr("Works the hardest") }, a.cut_top(28.0), 12.5, 600, c.dim);
    a.cut_top(6.0);
    for p in st.top.iter().take(TOP) {
        if a.h < 37.0 {
            break;
        }
        let mut r = a.cut_top(38.0);
        ui.picture(&IconRef::App(p.exe.clone()), r.cut_left(26.0).center(24.0, 24.0));
        r.cut_left(10.0);
        ui.right(&if memory { bytes(p.memory) } else { share(p.cpu) }, r.cut_right(74.0), 12.5, 600, c.text);
        ui.text(&st.app_name(&p.exe), r, 13.0, 400, c.text);
    }
}

/// What a limit is on, in words.
pub fn window_name(w: &Window) -> String {
    match w.length / DAY {
        _ if !w.label.is_empty() => &w.label,
        _ if w.length == 0 => tr("Limit"),
        0 | 1 => tr("Session"),
        2..=10 => tr("Week"),
        _ => tr("Month"),
    }
    .to_string()
}
/// The accounts of the panel.
fn plans(st: &State) -> impl Iterator<Item = &Plan> {
    st.accounts.iter().zip(seats(&st.cfg.ai, &st.accounts)).filter(|x| x.1 != Seat::Hidden).map(|x| x.0)
}
const HEAD: f32 = 30.0;
const LIMIT: f32 = 44.0;
const LINE: f32 = 20.0;
/// The worst that is about to happen to an account.
fn trouble(p: &Plan, now: i64) -> Option<String> {
    let soon = p.windows.iter().filter(|w| w.used < 99.5).filter_map(|w| Some((w.runs_out(now)?, w)));
    soon.min_by_key(|s| s.0).map(|(s, w)| format!("{}: {} {}", window_name(w), tr("at this pace runs out in"), span(s)))
}
fn plan_height(p: &Plan, now: i64) -> f32 {
    let lines = trouble(p, now).is_some() as u8 + (p.spare > 0) as u8;
    26.0 + HEAD + p.windows.len() as f32 * LIMIT + lines as f32 * LINE + 10.0
}
const TASK_H: f32 = 50.;
fn live_threads(st: &State) -> Vec<&Agent> {
    if st.cfg.alerts.agents == Agents::Off {
        return Vec::new();
    }
    let mut rows: Vec<_> = st.agents.iter().flatten().filter(|a| !a.id.is_empty() && (a.phase.waits() || a.phase == Phase::Working)).collect();
    rows.sort_by_key(|a| !a.phase.waits());
    rows
}
fn limits_height(st: &State) -> f32 {
    let plans_h: f32 = plans(st).map(|p| plan_height(p, utc(st))).sum();
    live_threads(st).len() as f32 * TASK_H + if plans_h == 0.0 { 220.0 } else { plans_h }
}

fn limits(ui: &mut Ui, mut a: Rect) {
    let st = ui.st;
    let gear = rect(a.right() - 26.0, a.y - 3.0, 30.0, 30.0);
    let what = if st.cfg.ai.count == Count::Left { tr("what is left") } else { tr("what is used") };
    let w = ui.p.measure(tr("AI limits"), 15.0, 600) + 9.0;
    ui.text(what, rect(a.x + w, a.y + 1.0, a.w - w - 30.0, 24.0), 12.5, 400, ui.c.faint);
    title(ui, &mut a, tr("AI limits"), "");
    ui.icon_button(gear, g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::Ai)));
    a.cut_top(4.0);
    activity(ui, &mut a);
    ui.out.body = Some((a, limits_height(st)));
}
fn plan(ui: &mut Ui, r: Rect, p: &Plan) {
    let (st, c, now) = (ui.st, ui.c, utc(ui.st));
    ui.card(r);
    let mut q = r.inset(15.0, 13.0);
    let mut h = q.cut_top(HEAD).inset(0.0, 1.0);
    h.h = 22.0;
    // The program of that service lends its icon, if it is here.
    let app = st.apps.iter().find(|a| a.name.eq_ignore_ascii_case(&p.maker)).or_else(|| st.apps.iter().find(|a| a.name.starts_with(&p.maker)));
    let icon = h.cut_left(22.0);
    match app {
        Some(a) => ui.picture(&IconRef::App(a.id.clone()), icon),
        None => letter(ui.p, &c, &p.maker, icon),
    }
    h.cut_left(9.0);
    if now - p.seen > 1800 {
        let old = format!("{} {}", tr("Last seen"), span(now - p.seen));
        let w = ui.p.measure(&old, 11.5, 400) + 4.0;
        ui.right(&old, h.cut_right(w), 11.5, 400, c.faint);
    }
    let w = ui.p.measure(&p.name, 14.0, 600).min(h.w) + 7.0;
    ui.text(&p.name, h.cut_left(w), 14.0, 600, c.text);
    if p.name != p.maker {
        ui.text(&p.maker, h, 12.0, 400, c.faint);
    }
    for w in &p.windows {
        let mut l = q.cut_top(LIMIT);
        let w = w.current(now);
        let v = w.used / 100.0;
        let shown = st.cfg.ai.shown(v);
        let mut t = l.cut_top(20.0);
        ui.right(&percent(shown), t.cut_right(42.0), 13.0, 600, if v > 0.8 { load_color(&c, v) } else { c.text });
        let left = w.resets_at - now;
        let when = match left {
            _ if w.resets_at == 0 => String::new(),
            1.. => format!("{} {}", tr("resets in"), span(left)),
            _ => tr("just reset").into(),
        };
        let long = ui.p.measure(&when, 12.0, 400) + 6.0;
        ui.right(&when, t.cut_right(long), 12.0, 400, c.faint);
        ui.text(&window_name(&w), t, 13.0, 400, c.dim);
        let bar = rect(l.x, l.y + 5.0, l.w, 7.0);
        ui.p.fill(bar, 3.5, load_track(&c, v));
        if shown > 0.0 {
            ui.p.fill(rect(bar.x, bar.y, (bar.w * shown.min(1.0)).max(7.0), 7.0), 3.5, load_color(&c, v));
        }
        // Where an even pace would be by now — contrast against both the filled white bar and dark track.
        if let Some(g) = w.gone(now) {
            let pace = st.cfg.ai.shown(g);
            let x = (bar.x + bar.w * pace).clamp(bar.x + 1.0, bar.right() - 3.0);
            let on_fill = pace <= shown && v <= 0.8;
            if on_fill {
                ui.p.fill(rect(x, bar.y - 2.0, 2.0, 11.0), 1.0, c.on_accent.alpha(0.88));
            } else {
                ui.p.fill(rect(x, bar.y - 2.0, 2.0, 11.0), 1.0, c.text.alpha(0.85));
            }
        }
    }
    if let Some(t) = trouble(p, now) {
        ui.text(&t, q.cut_top(LINE), 12.0, 400, c.warn);
    }
    if p.spare > 0 {
        ui.text(&plural(p.spare as u64, "reset left to use", "resets left to use", "次可用重置"), q.cut_top(LINE), 12.0, 400, c.dim);
    }
}

pub fn body(ui: &mut Ui, w: &What) {
    if *w != What::Widget(Island::Ai) {
        return;
    }
    let st = ui.st;
    let mut a = ui.p.area();
    for thread in live_threads(st) {
        let line = a.cut_top(TASK_H).inset(0., 3.);
        ui.card(line);
        let mut row = line.inset(13., 2.);
        let title = if thread.title.is_empty() { "T3 Code" } else { &thread.title };
        let status = doing(thread.phase);
        let color = if thread.phase.waits() { ui.c.warn } else { ui.c.good };
        let width = ui.p.measure(status, 12., 600).min(row.w * 0.50) + 8.;
        ui.right(status, row.cut_right(width), 12., 600, color);
        ui.text(title, row.cut_top(22.), 13., 600, ui.c.text);
        ui.text(&thread.project, row, 11.5, 400, ui.c.dim);
        ui.spot(line, title, 12., Act::Agent(thread.id.clone())).detail = format!("{} · {status}", thread.project);
    }
    if plans(st).next().is_none() {
        let mut empty = a.cut_top(210.);
        let foot = empty.cut_bottom(36.);
        ui.empty(empty, g::BOLT, tr("No numbers yet"), tr("Choose where they should come from"));
        ui.button(foot, None, tr("Choose sources"), Kind::Normal, Act::Open(What::Settings(Page::Ai)));
    }
    let all: Vec<_> = plans(st).cloned().collect();
    for p in &all {
        let r = a.cut_top(plan_height(p, utc(st)));
        plan(ui, rect(r.x, r.y, r.w, r.h - 10.0), p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> State {
        State::new(Default::default(), smooth_platform::util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En })
    }

    #[test]
    fn task_list_prioritizes_requests_and_honors_privacy() {
        let mut st = example();
        st.cfg.alerts.agents = Agents::All;
        st.agents = Some(
            [Phase::Working, Phase::Idle, Phase::Done, Phase::Approval, Phase::Question]
                .into_iter()
                .enumerate()
                .map(|(i, phase)| Agent { id: i.to_string(), title: String::new(), project: String::new(), run: String::new(), phase })
                .collect(),
        );
        assert_eq!(live_threads(&st).iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["3", "4", "0"]);
        st.cfg.alerts.agents = Agents::Off;
        assert!(live_threads(&st).is_empty());
        assert!(quota_warning(monolith_bridge::Tasks { exhausted: 8, ..Default::default() }).contains("Gemini 7d"));
    }
}
