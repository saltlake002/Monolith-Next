//! The panels that open from the top island (Hardware & AI detail views).
use super::bar::*;
use super::chrome::*;
use crate::state::*;
use crate::ui::*;
use smooth_core::agents::{Agent, Phase};
use smooth_core::config::{Count, Island, Seat};
use smooth_core::date::{span, DAY};
use smooth_core::i18n::{plural, tr};
use smooth_core::usage::{seats, Plan, Window};
use smooth_core::{rect, Rect};

const PAD: f32 = 16.0;
const TOP: usize = 6;
const HW_TABS: f32 = 38.0;

pub fn size(st: &State, ctx: Ctx, w: &What) -> (f32, f32) {
    let max = ctx.h - 90.0;
    match w {
        What::AiActivity => {
            let rows = live_threads(st).len().clamp(1, 5);
            let limits = summary_limits(st, utc(st)).count();
            (356., (2. * PAD + 34. + TASK_H * rows as f32 + quota_height(limits) + 38.).min(max))
        }
        What::Widget(i) => match i {
            Island::Memory | Island::Cpu => {
                let rows = if *i == Island::Cpu { hardware_height(st) } else { 0.0 };
                (380.0, (PAD * 2.0 + 34.0 + HW_TABS + 92.0 + rows + 34.0 + TOP as f32 * 38.0).min(max))
            }
            Island::Network => (380.0, PAD * 2.0 + 34.0 + HW_TABS + 150.0 + 66.0),
            Island::Disk => (380.0, (PAD * 2.0 + 34.0 + HW_TABS + st.stats.disks.len().max(1) as f32 * 72.0 + 44.0).min(max)),
            Island::Ai => (416.0, (PAD * 2.0 + 38.0 + activity_height(st) + limits_height(st) - 10.0).min(max).min(620.0)),
            Island::Pill | Island::Music | Island::Shot => (300.0, 200.0),
        },
        _ => (300.0, 200.0),
    }
}

fn title(ui: &mut Ui, a: &mut Rect, s: &str, right: &str) {
    let mut h = a.cut_top(28.0);
    a.cut_top(6.0);
    if ui.st.can_back {
        let back = h.cut_left(28.0).center(28.0, 28.0);
        glass_circle_btn(ui, back, g::BACK, 12.0, tr("Back"), false, Act::Back);
        h.cut_left(8.0);
    }
    if !right.is_empty() {
        let w = ui.p.measure(right, 12.0, 500) + 4.0;
        lright(ui, right, h.cut_right(w), 12.0, 500, ink_secondary());
        h.cut_right(6.0);
    }
    ltext(ui, s, h, 15.0, 600, INK_PRIMARY);
}

fn hw_tabs(ui: &mut Ui, a: &mut Rect, current: Island) {
    let row = a.cut_top(28.0);
    a.cut_top(10.0);
    let items = [(Island::Cpu, "CPU"), (Island::Memory, tr("Memory")), (Island::Disk, tr("Disks")), (Island::Network, tr("Network"))];
    for (r, (isl, label)) in row.columns(4, 6.0).into_iter().zip(items) {
        glass_chip(ui, r, label, isl == current, None, Act::Open(What::Widget(isl)));
    }
}

pub fn draw(ui: &mut Ui, w: &What) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    if *w == What::AiActivity {
        return overview(ui, a);
    }
    let What::Widget(i) = *w else { return };
    match i {
        Island::Memory => {
            let s = &st.stats;
            let v = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 } else { 0.0 };
            title(ui, &mut a, tr("Memory"), &format!("{} / {}", bytes(s.mem_used), bytes(s.mem_total)));
            hw_tabs(ui, &mut a, Island::Memory);
            big(ui, &mut a, v, tr("in use"));
            top(ui, a, true);
        }
        Island::Cpu => {
            title(ui, &mut a, tr("Processor"), "");
            hw_tabs(ui, &mut a, Island::Cpu);
            let mut r = a.cut_top(80.0);
            a.cut_top(12.0);
            platter(ui, r, 16.0);
            r = r.inset(14.0, 12.0);
            ltext(ui, &percent(st.stats.cpu), r.cut_left(86.0), 26.0, 600, INK_PRIMARY);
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
            hw_tabs(ui, &mut a, Island::Network);
            let r = a.cut_top(138.0);
            a.cut_top(12.0);
            platter(ui, r, 16.0);
            let peak = st.traffic.iter().flat_map(|t| [t.0, t.1]).fold(64.0 * 1024.0, f32::max);
            for (k, col) in [(0, c.accent), (1, c.good)] {
                let mut h: Vec<f32> = st.traffic.iter().map(|t| if k == 0 { t.0 } else { t.1 } / peak).collect();
                while h.len() < 60 {
                    h.insert(0, 0.0);
                }
                ui.p.chart(r.inset(12.0, 16.0), &h, 2.0, col, k == 0);
            }
            lright(ui, &speed(peak as f64), rect(r.x, r.y + 5.0, r.w - 10.0, 14.0), 10.5, 400, ink_faint());
            for (r, (l, v, col)) in a.columns(2, 10.0).into_iter().zip([(tr("Download"), st.stats.down, c.accent), (tr("Upload"), st.stats.up, c.good)]) {
                platter(ui, r, 16.0);
                ui.p.circle(r.x + 17.0, r.y + 21.0, 4.0, col);
                ltext(ui, l, rect(r.x + 28.0, r.y + 11.0, r.w - 34.0, 18.0), 12.0, 400, ink_secondary());
                ltext(ui, &speed(v), rect(r.x + 14.0, r.y + 31.0, r.w - 20.0, 22.0), 15.0, 600, INK_PRIMARY);
            }
        }
        Island::Disk => {
            title(ui, &mut a, tr("Disks"), "");
            hw_tabs(ui, &mut a, Island::Disk);
            a.cut_top(2.0);
            for d in &st.stats.disks {
                let r = a.cut_top(72.0).inset(0.0, 4.0);
                platter(ui, r, 16.0);
                let mut q = r.inset(14.0, 11.0);
                let name = if d.label.is_empty() { format!("{} {}:", tr("Disk"), d.letter) } else { format!("{} ({}:)", d.label, d.letter) };
                let mut t = q.cut_top(20.0);
                lright(ui, &format!("{} {} · {} {}", percent(d.busy), tr("active"), bytes(d.free), tr("free")), t.cut_right(190.0), 12.0, 400, ink_secondary());
                ltext(ui, &name, t, 13.0, 600, INK_PRIMARY);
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
        Island::Pill | Island::Music | Island::Shot => {}
    }
}

fn big(ui: &mut Ui, a: &mut Rect, v: f32, what: &str) {
    let c = ui.c;
    let r = a.cut_top(80.0);
    a.cut_top(12.0);
    platter(ui, r, 16.0);
    let mut q = r.inset(16.0, 0.0);
    let ring = q.cut_left(56.0);
    ui.p.ring(ring.cx(), ring.cy(), 24.0, 6.0, v, load_color(&c, v), c.track);
    q.cut_left(16.0);
    ltext(ui, &percent(v), rect(q.x, q.cy() - 25.0, q.w, 32.0), 26.0, 600, INK_PRIMARY);
    ltext(ui, what, rect(q.x, q.cy() + 7.0, q.w, 18.0), 12.5, 400, ink_secondary());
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
    platter(ui, card, 16.0);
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
    platter(ui, card, 16.0);
    let mut r = card.inset(13.0, 6.0);
    let mut head = r.cut_top(22.0);
    let (label, color) = if ui.st.ai_attention() {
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
    st.task_rows()
}
// Use the same account visibility, reset rules and time window as Control Center.
fn summary_limits(st: &State, now: i64) -> impl Iterator<Item = (&Plan, Window)> {
    plans(st).filter_map(move |p| super::island::quota_window(st, p, now).map(|w| (p, w.current(now)))).take(3)
}
fn quota_height(count: usize) -> f32 {
    if count == 0 {
        0.
    } else {
        count as f32 * 23. + 12.
    }
}

fn overview(ui: &mut Ui, mut a: Rect) {
    let st = ui.st;
    let count = live_threads(st).len();
    let mut header = a.cut_top(30.);
    a.cut_top(4.);
    let jump = header.cut_right(30.);
    let title = tr("AI activity");
    // Cover the former capsule, including the space above the text.
    let title_area = rect(0., 0., jump.x, a.y);
    ui.spot(title_area, title, 16., Act::OpenAgentTool).glow = None;
    glass_circle_btn(ui, jump, g::WINDOW, 12., tr("Open AI tool"), false, Act::OpenAgentTool);
    header.cut_right(10.);
    let head_w = ui.p.measure(title, 15., 600) + 12.;
    ltext(ui, title, header.cut_left(head_w), 15., 600, INK_PRIMARY);
    if count > 0 {
        ltext(ui, &plural(count as u64, "task", "tasks", " 个任务"), header, 12., 500, ink_secondary());
    }

    let mut foot = a.cut_bottom(32.);
    a.cut_bottom(6.);
    let open = foot;
    platter(ui, open, 16.);
    foot = foot.inset(12., 0.);
    licon(ui, g::RIGHT, foot.cut_right(12.), 10., ink_secondary());
    ltext(ui, tr("View full limits"), foot, 12.5, 600, INK_PRIMARY);
    ui.spot(open, tr("View full limits"), 16., Act::Open(What::Widget(Island::Ai)));

    let mut limits: Vec<_> = summary_limits(st, utc(st)).collect();
    while !limits.is_empty() && quota_height(limits.len()) + TASK_H > a.h {
        limits.pop();
    }
    if !limits.is_empty() {
        let mut quota = a.cut_bottom(quota_height(limits.len())).inset(6., 6.);
        for (plan, w) in limits {
            let mut row = quota.cut_top(23.);
            let tag = super::island::window_tag(&w);
            ui.spot(row, &format!("{} · {tag}", plan.name), 8., Act::Open(What::Widget(Island::Ai)));
            let name = if plan.name.is_empty() { &plan.maker } else { &plan.name };
            let v = (w.used / 100.).clamp(0., 1.);
            let shown = st.cfg.ai.shown(v).clamp(0., 1.);
            let color = if v >= 0.9 { ink_warn() } else { ink_live() };
            lright(ui, &percent(shown), row.cut_right(45.), 12., 600, INK_PRIMARY);
            let label = row.cut_left((row.w * 0.55).min(150.));
            ltext(ui, &format!("{name} · {tag}"), label, 11.5, 500, ink_secondary());
            row.cut_left(8.);
            let track = row.center(row.w, 4.);
            ui.p.fill(track, 2., INK_PRIMARY.alpha(0.14));
            if shown > 0. {
                ui.p.fill(rect(track.x, track.y, track.w * shown, track.h), 2., color);
            }
        }
        let mode = if st.cfg.ai.count == Count::Left { tr("what is left") } else { tr("what is used") };
        if ui.p.measure(tr("View full limits"), 12.5, 600) + ui.p.measure(mode, 11.5, 400) + 12. <= foot.w {
            foot.cut_right(6.);
            lright(ui, mode, foot, 11.5, 400, ink_secondary());
        }
    }

    if count > 0 {
        ui.out.body = Some((a, TASK_H * count as f32));
    } else {
        // Aggregate-only publishers have no navigable thread or per-task title.
        platter(ui, a, 14.);
        let mut row = a.inset(12., 0.);
        let active = st.stats.activity.filter(|b| b.active > 0);
        let label = task_label(st).unwrap_or_else(|| if active.is_some() { tr("Running") } else { tr("Idle") });
        if let Some(b) = active {
            lright(ui, &format!("×{}   {:02}:{:02}", b.active, b.seconds / 60, b.seconds % 60), row.cut_right(106.), 12., 600, ink_live());
        }
        ltext(ui, label, row, 13., 500, ink_secondary());
        ui.spot(a, label, 14., Act::OpenAgentTool);
    }
    for spot in &mut ui.out.spots {
        spot.alt = Act::Open(What::Widget(Island::Ai));
    }
}

fn elapsed(thread: &Agent, now: i64) -> Option<String> {
    let seconds = now.checked_sub(thread.requested?)?;
    if thread.phase != Phase::Working || seconds < 0 {
        return None;
    }
    Some(if seconds < 3600 { format!("{:02}:{:02}", seconds / 60, seconds % 60) } else { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) })
}

fn limits_height(st: &State) -> f32 {
    let plans_h: f32 = plans(st).map(|p| plan_height(p, utc(st))).sum();
    live_threads(st).len() as f32 * TASK_H + if plans_h == 0.0 { 220.0 } else { plans_h }
}

fn limits(ui: &mut Ui, mut a: Rect) {
    let st = ui.st;
    let mut head = a.cut_top(30.0);
    a.cut_top(8.0);
    if st.can_back {
        let back = head.cut_left(28.0).center(28.0, 28.0);
        glass_circle_btn(ui, back, g::BACK, 12.0, tr("Back"), false, Act::Back);
        head.cut_left(8.0);
    }
    let gear = head.cut_right(30.0).center(28.0, 28.0);
    glass_circle_btn(ui, gear, g::SETTINGS, 13.0, tr("Settings"), false, Act::Open(What::Settings(Page::Ai)));
    head.cut_right(6.0);
    let jump = head.cut_right(30.0).center(28.0, 28.0);
    glass_circle_btn(ui, jump, g::WINDOW, 12.5, tr("Open AI tool"), false, Act::OpenAgentTool);
    head.cut_right(8.0);
    let w = ui.p.measure(tr("AI limits"), 15.0, 600) + 8.0;
    ltext(ui, tr("AI limits"), head.cut_left(w.min(head.w)), 15.0, 600, INK_PRIMARY);
    let what = if st.cfg.ai.count == Count::Left { tr("what is left") } else { tr("what is used") };
    ltext(ui, what, head, 12.0, 400, ink_faint());
    activity(ui, &mut a);
    ui.out.body = Some((a, limits_height(st)));
}
fn plan(ui: &mut Ui, r: Rect, p: &Plan) {
    let (st, c, now) = (ui.st, ui.c, utc(ui.st));
    platter(ui, r, 16.0);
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
    if !matches!(w, What::AiActivity | What::Widget(Island::Ai)) {
        return;
    }
    let st = ui.st;
    let mut a = ui.p.area();
    for thread in live_threads(st) {
        let line = a.cut_top(TASK_H).inset(0., 3.);
        platter(ui, line, 14.0);
        let mut row = line.inset(13., 2.);
        let title = if thread.title.is_empty() { "T3 Code" } else { &thread.title };
        let status = doing(thread.phase);
        let color = match thread.phase {
            Phase::Failed => ui.c.bad,
            Phase::Approval => ui.c.warn,
            Phase::Question => ui.c.accent,
            _ => ui.c.good,
        };
        if *w == What::AiActivity {
            let dot = row.cut_left(17.);
            orb(ui, dot.x + 4., dot.cy(), color, true);
            let mut top = row.cut_top(20.);
            let right = elapsed(thread, utc(st)).unwrap_or_else(|| status.into());
            let width = (ui.p.measure(&right, 12., 600) + 6.).min(top.w * 0.58);
            lright(ui, &right, top.cut_right(width), 12., 600, color);
            ltext(ui, &thread.provider, top, 12.5, 600, INK_PRIMARY);
            let detail = if thread.project.is_empty() { title.to_owned() } else { format!("{} · {title}", thread.project) };
            ltext(ui, &detail, row, 11.5, 400, ink_secondary());
            let spot = ui.spot(line, title, 14., Act::Agent(thread.id.clone()));
            spot.detail = format!("{} · {status} · {detail}", thread.provider);
            spot.alt = Act::Open(What::Widget(Island::Ai));
            continue;
        }
        let width = ui.p.measure(status, 12., 600).min(row.w * 0.50) + 8.;
        ui.right(status, row.cut_right(width), 12., 600, color);
        ui.text(title, row.cut_top(22.), 13., 600, ui.c.text);
        let detail = if thread.project.is_empty() { thread.provider.clone() } else { format!("{} · {}", thread.provider, thread.project) };
        ui.text(&detail, row, 11.5, 400, ui.c.dim);
        ui.spot(line, title, 12., Act::Agent(thread.id.clone())).detail = format!("{detail} · {status}");
    }
    if *w == What::AiActivity {
        return;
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
    fn task_timer_only_counts_a_known_running_request() {
        let mut thread =
            Agent { requested: Some(100), helper: false, provider: "Codex".into(), id: "live".into(), title: String::new(), project: String::new(), run: "r".into(), phase: Phase::Working };
        assert_eq!(elapsed(&thread, 223).as_deref(), Some("02:03"));
        assert_eq!(elapsed(&thread, 3761).as_deref(), Some("1:01:01"));
        assert_eq!(elapsed(&thread, 99), None);
        thread.phase = Phase::Approval;
        assert_eq!(elapsed(&thread, 223), None);
        thread.phase = Phase::Working;
        thread.requested = None;
        assert_eq!(elapsed(&thread, 223), None);
    }

    #[test]
    fn task_list_prioritizes_requests_and_honors_privacy() {
        let mut st = example();
        use smooth_core::config::Agents;
        st.cfg.alerts.agents = Agents::All;
        st.agents = Some(
            [Phase::Working, Phase::Idle, Phase::Done, Phase::Approval, Phase::Question]
                .into_iter()
                .enumerate()
                .map(|(i, phase)| Agent { requested: None, helper: false, provider: "T3 Code".into(), id: i.to_string(), title: String::new(), project: String::new(), run: String::new(), phase })
                .collect(),
        );
        assert_eq!(live_threads(&st).iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["3", "4", "0"]);
        st.cfg.alerts.agents = Agents::Off;
        assert!(live_threads(&st).is_empty());
        assert!(quota_warning(monolith_bridge::Tasks { exhausted: 8, ..Default::default() }).contains("Gemini 7d"));
    }
}
