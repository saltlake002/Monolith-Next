//! The panels that open from the top island (Hardware & AI detail views).
use super::bar::*;
use super::chrome::*;
use crate::state::*;
use crate::ui::*;
use smooth_core::agents::{Agent, Phase};
use smooth_core::config::{Agents, Count, Island, Seat};
use smooth_core::date::{clock, minutes, span, Date, DAY};
use smooth_core::i18n::{chinese, plural, tr};
use smooth_core::usage::{seats, Plan, Window};
use smooth_core::{rect, Rect};
use std::cmp::Reverse;
use std::collections::HashSet;

const PAD: f32 = 16.0;
const TOP: usize = 6;
const HW_TABS: f32 = 38.0;

pub fn size(st: &State, ctx: Ctx, w: &What) -> (f32, f32) {
    let max = (ctx.h - 90.0).max(160.0);
    let max_w = (ctx.w - 16.0).max(240.0);
    match w {
        What::AiActivity => {
            let rows = live_threads(st).len().clamp(1, 5);
            let limits = summary_limits(st, utc(st)).count();
            (356.0_f32.min(max_w), (2. * PAD + 34. + TASK_H * rows as f32 + quota_height(limits) + 38.).min(max))
        }
        What::Widget(i) => match i {
            Island::Memory | Island::Cpu => {
                let rows = if *i == Island::Cpu { hardware_height(st) } else { 0.0 };
                (380.0, (PAD * 2.0 + 34.0 + HW_TABS + 92.0 + rows + 34.0 + TOP as f32 * 38.0).min(max))
            }
            Island::Network => (380.0, PAD * 2.0 + 34.0 + HW_TABS + 150.0 + 66.0),
            Island::Disk => (380.0, (PAD * 2.0 + 34.0 + HW_TABS + st.stats.disks.len().max(1) as f32 * 72.0 + 44.0).min(max)),
            Island::Ai => (416.0_f32.min(max_w), (PAD * 2.0 + 38.0 + activity_height(st) + limits_height(st)).min(max).min(620.0)),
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
    if b.active > 0 {
        let right = format!("×{}    {:02}:{:02}:{:02}", b.active, b.seconds / 3600, b.seconds / 60 % 60, b.seconds % 60);
        let rw = (ui.p.measure(&right, 13.0, 600) + 4.0).min(head.w * 0.56);
        ui.right(&right, head.cut_right(rw), 13.0, 600, ui.c.text);
        head.cut_right(6.0);
    }
    ui.text(task_label(ui.st).unwrap_or(label), head, 13.0, 600, color);
    let mut detail = r.cut_top(20.0);
    let sources = ui.st.stats.tasks.filter(|t| t.codex > 0 || t.gemini > 0).map_or_else(
        || "Monolith".to_owned(),
        |t| [("Codex", t.codex), ("Gemini", t.gemini)].into_iter().filter(|(_, count)| *count > 0).map(|(n, count)| format!("{n} ×{count}")).collect::<Vec<_>>().join("  "),
    );
    if let Some(n) = b.tokens {
        let right = format!("{}  {n} tokens", tr("Today"));
        let rw = (ui.p.measure(&right, 12.0, 400) + 4.0).min(detail.w * 0.58);
        ui.right(&right, detail.cut_right(rw), 12.0, 400, ui.c.dim);
        detail.cut_right(6.0);
    }
    ui.text(&sources, detail, 12.0, 400, ui.c.dim);
    if let Some(t) = ui.st.stats.tasks.filter(|t| t.exhausted | t.low != 0) {
        let warning = quota_warning(t);
        ui.text(&warning, r, 12.0, 600, ui.c.warn);
        ui.spot(r, &warning, 4., Act::None).tip = Some(warning.clone());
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
const PLAN_GAP: f32 = 10.0;
const EMPTY_PLANS_H: f32 = 210.0;
const RECENT_LIMIT: usize = 4;
const RECENT_HEAD: f32 = 24.0;
const RECENT_H: f32 = 46.0;
const RECENT_GAP: f32 = 6.0;

/// The worst that is about to happen to an account.
fn trouble(p: &Plan, now: i64) -> Option<String> {
    let soon = p.windows.iter().filter(|w| w.used < 99.5).filter_map(|w| Some((w.runs_out(now)?, w)));
    soon.min_by_key(|s| s.0).map(|(s, w)| format!("{}: {} {}", window_name(w), tr("at this pace runs out in"), span(s)))
}
fn plan_card_height(p: &Plan, now: i64) -> f32 {
    let lines = trouble(p, now).is_some() as u8 + (p.spare > 0) as u8;
    26.0 + HEAD + p.windows.len() as f32 * LIMIT + lines as f32 * LINE
}
fn plans_height(st: &State, now: i64) -> f32 {
    let mut count = 0usize;
    let mut h = 0.0;
    for p in plans(st) {
        if count > 0 {
            h += PLAN_GAP;
        }
        h += plan_card_height(p, now);
        count += 1;
    }
    if count == 0 {
        EMPTY_PLANS_H
    } else {
        h
    }
}
const TASK_H: f32 = 50.;
fn live_threads(st: &State) -> Vec<&Agent> {
    st.task_rows()
}
fn recent_threads(st: &State) -> Vec<&Agent> {
    if st.cfg.alerts.agents == Agents::Off {
        return vec![];
    }
    let mut candidates: Vec<&Agent> = st.agents.iter().flatten().filter(|a| !a.helper && a.phase == Phase::Done && !a.id.trim().is_empty()).collect();
    // SQLite already orders newest first when `requested` is absent; stable sort by `Reverse(requested)`
    // orders explicit timestamps newest-first while preserving upstream order for ties and `None`.
    candidates.sort_by_key(|a| Reverse(a.requested));
    let mut seen: HashSet<&str> = st.tasks().map(|a| a.id.trim()).collect();
    let mut out = Vec::with_capacity(RECENT_LIMIT);
    for a in candidates {
        if seen.insert(a.id.trim()) {
            out.push(a);
            if out.len() == RECENT_LIMIT {
                break;
            }
        }
    }
    out
}
fn recent_section_height(count: usize) -> f32 {
    if count == 0 {
        0.0
    } else {
        RECENT_HEAD + count as f32 * RECENT_H + RECENT_GAP
    }
}
fn live_tail_gap(live: usize, recent: usize) -> f32 {
    if live > 0 && recent == 0 {
        RECENT_GAP
    } else {
        0.0
    }
}

fn has_token_ci(text: &str, token: &str) -> bool {
    !token.is_empty() && text.split(|c: char| !c.is_alphanumeric()).any(|part| part.eq_ignore_ascii_case(token))
}
fn short_source(src: &str) -> &str {
    if src.starts_with("https://") || src.starts_with("http://") {
        return src.split_once("://").map_or("", |(_, s)| s.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or(""));
    }
    let file = src.rsplit(['\\', '/']).next().unwrap_or(src);
    file.rsplit_once('.').map_or(file, |(stem, _)| if stem.is_empty() { file } else { stem })
}
fn account_suffix(p: &Plan) -> Option<String> {
    let id = p.id.trim();
    if id.is_empty() {
        return None;
    }
    if let Some((src, tail)) = id.split_once('#') {
        let tail = tail.trim();
        if !tail.is_empty() && !tail.eq_ignore_ascii_case(p.name.trim()) && !tail.eq_ignore_ascii_case(p.maker.trim()) {
            return Some(tail.to_owned());
        }
        let short = short_source(src.trim()).trim();
        return (!short.is_empty()).then(|| short.to_owned());
    }
    let maker = p.maker.trim();
    let mut prefixes: Vec<&str> = Vec::new();
    if !maker.is_empty() {
        prefixes.push(maker);
        if maker.eq_ignore_ascii_case("Claude") {
            prefixes.push("claudeAgent");
        }
    }
    for prefix in prefixes {
        if id.len() > prefix.len() && id.is_char_boundary(prefix.len()) && id[..prefix.len()].eq_ignore_ascii_case(prefix) {
            let rest = &id[prefix.len()..];
            if rest.chars().next().is_some_and(|c| matches!(c, '_' | '-' | ':' | '/' | '.' | ' ')) {
                let rest = rest.trim_start_matches(['_', '-', ':', '/', '.', ' ']).trim();
                if !rest.is_empty() {
                    return Some(rest.to_owned());
                }
            }
        }
    }
    None
}
fn base_plan_identity(p: &Plan) -> (String, Option<String>) {
    let name = p.name.trim();
    let maker = p.maker.trim();
    let id = p.id.trim();
    let primary = if !name.is_empty() {
        name.to_owned()
    } else if !maker.is_empty() {
        maker.to_owned()
    } else if !id.is_empty() && !id.contains(['/', '\\', '#', '?', '@']) {
        id.to_owned()
    } else {
        tr("Limit").to_owned()
    };
    let mut parts: Vec<String> = Vec::new();
    if !maker.is_empty() && !maker.eq_ignore_ascii_case(&primary) && !has_token_ci(&primary, maker) {
        parts.push(maker.to_owned());
    }
    if let Some(tag) = account_suffix(p) {
        if !id.contains('#') && !has_token_ci(&primary, &tag) && !parts.iter().any(|x| has_token_ci(x, &tag)) {
            parts.push(tag);
        }
    }
    let secondary = (!parts.is_empty()).then(|| parts.join(" · "));
    (primary, secondary)
}
fn plan_identity(p: &Plan, all: &[&Plan]) -> (String, Option<String>) {
    let (primary, mut secondary) = base_plan_identity(p);
    let duplicate = all
        .iter()
        .filter(|other| {
            let (op, os) = base_plan_identity(other);
            op.eq_ignore_ascii_case(&primary) && os.as_deref().map(str::to_ascii_lowercase) == secondary.as_deref().map(str::to_ascii_lowercase)
        })
        .count()
        > 1;
    if duplicate {
        let disambig = account_suffix(p).or_else(|| {
            let id = p.id.trim();
            (!id.is_empty() && !id.contains(['/', '\\', '#', '?', '@']) && !id.eq_ignore_ascii_case(&primary)).then(|| id.to_owned())
        });
        if let Some(tag) = disambig {
            let already = has_token_ci(&primary, &tag) || secondary.as_deref().is_some_and(|s| has_token_ci(s, &tag));
            if !already {
                secondary = Some(match secondary {
                    Some(sec) => format!("{sec} · {tag}"),
                    None => tag,
                });
            }
        }
    }
    (primary, secondary)
}
fn compact_plan_label(p: &Plan, all: &[&Plan]) -> String {
    let (primary, secondary) = plan_identity(p, all);
    match secondary {
        Some(sec) => format!("{primary} ({sec})"),
        None => primary,
    }
}

struct ResetText {
    full: String,
    compact: String,
    short: String,
}
fn month_abbr(m: u8) -> &'static str {
    match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}
fn format_reset_moment(local_reset: i64, now_local: i64, h24: bool, zh: bool) -> String {
    let time = clock(minutes(local_reset), h24);
    let today = Date::of(now_local);
    let day = Date::of(local_reset);
    match day.days() - today.days() {
        0 => time,
        1 => format!("{} {time}", tr("Tomorrow")),
        -1 => format!("{} {time}", tr("Yesterday")),
        _ if zh => format!("{}月{}日 {time}", day.m, day.d),
        _ => format!("{} {} {time}", month_abbr(day.m), day.d),
    }
}
fn reset_text(resets_at: i64, now_utc: i64, now_local: i64, h24: bool) -> ResetText {
    // Convert the reset instant with its own UTC offset (including DST).
    reset_at(resets_at, now_utc, now_local, h24, smooth_platform::util::to_local(resets_at))
}
fn reset_at(resets_at: i64, now_utc: i64, now_local: i64, h24: bool, local: Option<i64>) -> ResetText {
    if resets_at <= 0 {
        return ResetText { full: String::new(), compact: String::new(), short: String::new() };
    }
    let at = local.map(|local| format_reset_moment(local, now_local, h24, chinese()));
    let left = resets_at.saturating_sub(now_utc);
    if left > 0 {
        let rel = span(left);
        match at {
            Some(at) => ResetText { full: format!("{} {rel} · {at}", tr("resets in")), compact: format!("{rel} · {at}"), short: rel },
            None => ResetText { full: format!("{} {rel}", tr("resets in")), compact: rel.clone(), short: rel },
        }
    } else if now_utc.saturating_sub(resets_at) < 3600 {
        let label = tr("just reset").to_owned();
        match at {
            Some(at) => ResetText { full: format!("{label} · {at}"), compact: label.clone(), short: label },
            None => ResetText { full: label.clone(), compact: label.clone(), short: label },
        }
    } else {
        let label = tr("Reset").to_owned();
        match at {
            Some(at) => ResetText { full: format!("{label} · {at}"), compact: at, short: label },
            None => ResetText { full: label.clone(), compact: label.clone(), short: label },
        }
    }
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
    let now = utc(st);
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
    let head_w = (ui.p.measure(title, 15., 600) + 12.).min(header.w);
    ltext(ui, title, header.cut_left(head_w), 15., 600, INK_PRIMARY);
    if count > 0 && header.w >= 32. {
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

    let visible: Vec<&Plan> = plans(st).collect();
    let mut limits: Vec<_> = summary_limits(st, now).collect();
    while !limits.is_empty() && quota_height(limits.len()) + TASK_H > a.h {
        limits.pop();
    }
    if !limits.is_empty() {
        let mut quota = a.cut_bottom(quota_height(limits.len())).inset(6., 6.);
        for (plan, w) in limits {
            let mut row = quota.cut_top(23.);
            let tag = super::island::window_tag(&w);
            let name = compact_plan_label(plan, &visible);
            let v = (w.used / 100.).clamp(0., 1.);
            let shown = st.cfg.ai.shown(v).clamp(0., 1.);
            let color = if v >= 0.9 { ink_warn() } else { ink_live() };
            let pct = percent(shown);
            let reset = reset_text(w.resets_at, now, st.now, st.h24());
            let spot = ui.spot(row, &format!("{name} · {tag}"), 8., Act::Open(What::Widget(Island::Ai)));
            spot.tip = Some(if reset.full.is_empty() { format!("{name} · {tag} · {pct}") } else { format!("{name} · {tag} · {pct} · {}", reset.full) });
            let pct_w = (ui.p.measure(&pct, 12., 600) + 6.).clamp(38., 48.).min(row.w);
            lright(ui, &pct, row.cut_right(pct_w), 12., 600, INK_PRIMARY);
            let label = row.cut_left((row.w * 0.58).min(160.));
            ltext(ui, &format!("{name} · {tag}"), label, 11.5, 500, ink_secondary());
            row.cut_left(8.);
            if row.w >= 12. {
                let track = row.center(row.w, 4.);
                ui.p.fill(track, 2., INK_PRIMARY.alpha(0.14));
                if shown > 0. {
                    ui.p.fill(rect(track.x, track.y, (track.w * shown).min(track.w), track.h), 2., color);
                }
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
            let right = format!("×{}   {:02}:{:02}", b.active, b.seconds / 60, b.seconds % 60);
            let rw = (ui.p.measure(&right, 12., 600) + 8.).min(row.w * 0.5);
            lright(ui, &right, row.cut_right(rw), 12., 600, ink_live());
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
    let now = utc(st);
    let live = live_threads(st).len();
    let recent = recent_threads(st).len();
    live as f32 * TASK_H + live_tail_gap(live, recent) + recent_section_height(recent) + plans_height(st, now)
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
    if head.w >= 36.0 {
        ltext(ui, what, head, 12.0, 400, ink_faint());
    }
    activity(ui, &mut a);
    ui.out.body = Some((a, limits_height(st)));
}
fn plan(ui: &mut Ui, r: Rect, p: &Plan, all: &[&Plan]) {
    let (st, c, now) = (ui.st, ui.c, utc(ui.st));
    platter(ui, r, 16.0);
    let mut q = r.inset(15.0, 13.0);
    let mut h = q.cut_top(HEAD).inset(0.0, 1.0);
    h.h = 22.0;
    let (primary, secondary) = plan_identity(p, all);
    // The program of that service lends its icon, if it is here.
    let app = (!p.maker.is_empty()).then(|| st.apps.iter().find(|a| a.name.eq_ignore_ascii_case(&p.maker)).or_else(|| st.apps.iter().find(|a| a.name.starts_with(&p.maker)))).flatten();
    let icon = h.cut_left(22.0);
    match app {
        Some(a) => ui.picture(&IconRef::App(a.id.clone()), icon),
        None => letter(ui.p, &c, if p.maker.is_empty() { &primary } else { &p.maker }, icon),
    }
    h.cut_left(9.0);
    if p.seen > 0 && now - p.seen > 1800 {
        let old = format!("{} {}", tr("Last seen"), span(now - p.seen));
        let old_w = (ui.p.measure(&old, 11.5, 400) + 4.0).min(h.w * 0.42);
        if h.w - old_w >= 72.0 {
            ui.right(&old, h.cut_right(old_w), 11.5, 400, c.faint);
            h.cut_right(6.0);
        }
    }
    if let Some(sec) = secondary {
        let badge_w = (ui.p.measure(&sec, 11.0, 500) + 12.0).min(h.w * 0.46);
        if badge_w >= 24.0 && h.w - badge_w >= 54.0 {
            let name_w = (ui.p.measure(&primary, 14.0, 600) + 2.0).min(h.w - badge_w - 8.0);
            ui.text(&primary, h.cut_left(name_w), 14.0, 600, c.text);
            h.cut_left(6.0);
            let bw = badge_w.min(h.w);
            let badge = h.cut_left(bw).center(bw, 18.0);
            ui.p.fill(badge, 6.0, c.track);
            ui.center(&sec, badge.inset(4.0, 0.0), 11.0, 500, c.dim);
        } else {
            ui.text(&primary, h, 14.0, 600, c.text);
        }
    } else {
        ui.text(&primary, h, 14.0, 600, c.text);
    }
    for w in &p.windows {
        let mut l = q.cut_top(LIMIT);
        let w = w.current(now);
        let v = w.used / 100.0;
        let shown = st.cfg.ai.shown(v);
        let mut t = l.cut_top(20.0);
        let pct = percent(shown);
        let pct_w = (ui.p.measure(&pct, 13.0, 600) + 4.0).clamp(38.0, 52.0).min(t.w);
        ui.right(&pct, t.cut_right(pct_w), 13.0, 600, if v > 0.8 { load_color(&c, v) } else { c.text });
        let name = window_name(&w);
        let reset = reset_text(w.resets_at, now, st.now, st.h24());
        if !reset.full.is_empty() && t.w > 40.0 {
            let min_name = ui.p.measure(&name, 13.0, 400).min(t.w * 0.44);
            let avail = (t.w - min_name - 8.0).max(0.0);
            let chosen = [reset.full.as_str(), reset.compact.as_str(), reset.short.as_str()].into_iter().find(|s| ui.p.measure(s, 11.5, 400) + 4.0 <= avail).unwrap_or(reset.short.as_str());
            let long = (ui.p.measure(chosen, 11.5, 400) + 6.0).min(avail);
            if long >= 24.0 {
                ui.right(chosen, t.cut_right(long), 11.5, 400, c.faint);
                t.cut_right(4.0);
            }
        }
        ui.text(&name, t, 13.0, 400, c.dim);
        let bar = rect(l.x, l.y + 5.0, l.w, 7.0);
        ui.p.fill(bar, 3.5, load_track(&c, v));
        if shown > 0.0 && bar.w > 0.0 {
            ui.p.fill(rect(bar.x, bar.y, (bar.w * shown.min(1.0)).max(7.0).min(bar.w), 7.0), 3.5, load_color(&c, v));
        }
        // Where an even pace would be by now — contrast against both the filled white bar and dark track.
        if let Some(g) = w.gone(now).filter(|_| bar.w > 6.0) {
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
    let now = utc(st);
    let mut a = ui.p.area();
    let live = live_threads(st);
    for thread in &live {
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
            let right = elapsed(thread, now).unwrap_or_else(|| status.into());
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
        let mut top = row.cut_top(21.);
        let width = (ui.p.measure(status, 12., 600) + 6.).min(top.w * 0.48);
        if width >= 24. && top.w - width >= 48. {
            ui.right(status, top.cut_right(width), 12., 600, color);
            top.cut_right(6.);
        }
        ui.text(title, top, 13., 600, ui.c.text);
        let detail = if thread.project.is_empty() { thread.provider.clone() } else { format!("{} · {}", thread.provider, thread.project) };
        ui.text(&detail, row, 11.5, 400, ui.c.dim);
        ui.spot(line, title, 14., Act::Agent(thread.id.clone())).detail = format!("{detail} · {status}");
    }
    if *w == What::AiActivity {
        return;
    }
    let recent = recent_threads(st);
    let tail = live_tail_gap(live.len(), recent.len());
    if tail > 0.0 {
        a.cut_top(tail);
    }
    if !recent.is_empty() {
        let head = a.cut_top(RECENT_HEAD).inset(4.0, 0.0);
        ui.text(tr("Recently completed"), head, 12.0, 600, ui.c.dim);
        for thread in &recent {
            let line = a.cut_top(RECENT_H).inset(0.0, 2.5);
            platter(ui, line, 12.0);
            let mut row = line.inset(12.0, 3.0);
            let title = if thread.title.is_empty() { "T3 Code" } else { &thread.title };
            let status = doing(thread.phase);
            let chevron = row.cut_right(14.0);
            ui.p.icon(g::RIGHT, chevron, 10.0, ui.c.faint);
            row.cut_right(6.0);
            let mut top = row.cut_top(19.0);
            let badge_w = (ui.p.measure(status, 11.5, 500) + 6.0).min(top.w * 0.42);
            if badge_w >= 24.0 && top.w - badge_w >= 48.0 {
                ui.right(status, top.cut_right(badge_w), 11.5, 500, ui.c.faint);
                top.cut_right(6.0);
            }
            ui.text(title, top, 12.5, 600, ui.c.text);
            let detail = if thread.project.is_empty() { thread.provider.clone() } else { format!("{} · {}", thread.provider, thread.project) };
            ui.text(&detail, row, 11.5, 400, ui.c.dim);
            ui.spot(line, title, 12.0, Act::Agent(thread.id.clone())).detail = format!("{detail} · {status}");
        }
        a.cut_top(RECENT_GAP);
    }
    let all: Vec<&Plan> = plans(st).collect();
    if all.is_empty() {
        let mut empty = a.cut_top(EMPTY_PLANS_H);
        let foot = empty.cut_bottom(36.);
        ui.empty(empty, g::BOLT, tr("No numbers yet"), tr("Choose where they should come from"));
        ui.button(foot, None, tr("Choose sources"), Kind::Normal, Act::Open(What::Settings(Page::Ai)));
        return;
    }
    for (idx, p) in all.iter().enumerate() {
        let r = a.cut_top(plan_card_height(p, now));
        plan(ui, r, p, &all);
        if idx + 1 < all.len() {
            a.cut_top(PLAN_GAP);
        }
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

    fn make_agent(id: &str, phase: Phase, requested: Option<i64>, helper: bool) -> Agent {
        Agent { helper, provider: "Codex".into(), id: id.into(), title: format!("Session {id}"), project: "Monolith".into(), run: "r".into(), requested, phase }
    }

    #[test]
    fn recent_finished_orders_newest_deduplicates_caps_and_honors_privacy() {
        let mut st = example();
        st.cfg.alerts.agents = Agents::Needed;
        st.agents = Some(vec![
            make_agent("live", Phase::Working, Some(500), false),
            make_agent("live", Phase::Done, Some(490), false),
            make_agent("helper-done", Phase::Done, Some(480), true),
            make_agent("idle-one", Phase::Idle, Some(470), false),
            make_agent("   ", Phase::Done, Some(460), false),
            make_agent("old", Phase::Done, Some(100), false),
            make_agent("mid", Phase::Done, Some(200), false),
            make_agent("mid", Phase::Done, Some(350), false),
            make_agent("newest", Phase::Done, Some(400), false),
            make_agent("sql-first", Phase::Done, None, false),
            make_agent("sql-second", Phase::Done, None, false),
        ]);
        // Explicit timestamps sort newest-first, duplicates keep newest, active/helper/idle/blank are excluded, capped at RECENT_LIMIT.
        let ids: Vec<&str> = recent_threads(&st).into_iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["newest", "mid", "old", "sql-first"]);
        assert_eq!(recent_threads(&st).len(), RECENT_LIMIT);
        assert_eq!(recent_threads(&st)[1].requested, Some(350));

        // When timestamps are absent (SQLite upstream order), preserve newest-to-oldest order and deduplicate.
        st.agents =
            Some(vec![make_agent("a", Phase::Done, None, false), make_agent("b", Phase::Done, None, false), make_agent("a", Phase::Done, None, false), make_agent("c", Phase::Done, None, false)]);
        assert_eq!(recent_threads(&st).into_iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);

        // Privacy switch off hides recent finished sessions too.
        st.cfg.alerts.agents = Agents::Off;
        assert!(recent_threads(&st).is_empty());
    }

    #[test]
    fn quota_account_identity_and_reset_time_disambiguation() {
        let p_claude = Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), ..Default::default() };
        let p_work = Plan { id: "cursor_work".into(), name: "Work".into(), maker: "Cursor".into(), ..Default::default() };
        let p_ag_default = Plan { id: "antigravity".into(), name: "Antigravity".into(), maker: "Antigravity".into(), ..Default::default() };
        let p_ag_lys = Plan { id: "antigravity_lys".into(), name: "Antigravity".into(), maker: "Antigravity".into(), ..Default::default() };
        let p_empty_name = Plan { id: "codex_alt".into(), name: String::new(), maker: "Codex".into(), ..Default::default() };
        let p_file_a = Plan { id: r"C:\Users\me\personal.json#Budget".into(), name: "Budget".into(), maker: "Budget".into(), ..Default::default() };
        let p_file_b = Plan { id: r"C:\Users\me\team.json#Budget".into(), name: "Budget".into(), maker: "Budget".into(), ..Default::default() };
        let all = [&p_claude, &p_work, &p_ag_default, &p_ag_lys, &p_empty_name, &p_file_a, &p_file_b];

        assert_eq!(plan_identity(&p_claude, &all), ("Claude".into(), None));
        assert_eq!(plan_identity(&p_work, &all), ("Work".into(), Some("Cursor".into())));
        assert_eq!(plan_identity(&p_ag_default, &all), ("Antigravity".into(), None));
        assert_eq!(plan_identity(&p_ag_lys, &all), ("Antigravity".into(), Some("lys".into())));
        assert_eq!(plan_identity(&p_empty_name, &all), ("Codex".into(), Some("alt".into())));
        assert_eq!(plan_identity(&p_file_a, &all), ("Budget".into(), Some("personal".into())));
        assert_eq!(plan_identity(&p_file_b, &all), ("Budget".into(), Some("team".into())));
        assert_eq!(compact_plan_label(&p_ag_lys, &all), "Antigravity (lys)");

        // Local reset time formatting across same-day, tomorrow, multi-day, recent past, stale past and unknown offset.
        let now_utc = Date::new(2026, 12, 29).days() * DAY + 10 * 3600; // 10:00 UTC -> 18:00 UTC+8
        let now_local = now_utc + 8 * 3600;
        let reset_text = |utc, now, local, h24| reset_at(utc, now, local, h24, Some(utc + 8 * 3600));
        let unknown = reset_text(0, now_utc, now_local, true);
        assert!(unknown.full.is_empty() && unknown.compact.is_empty() && unknown.short.is_empty());

        let same_day = reset_text(now_utc + 2 * 3600, now_utc, now_local, true);
        assert!(same_day.full.contains("20:00") && same_day.compact.contains("20:00"));
        assert!(!same_day.short.contains("20:00"));

        let tomorrow = reset_text(now_utc + 15 * 3600, now_utc, now_local, true); // next day 09:00 UTC+8
        assert!(tomorrow.full.contains("9:00") && (tomorrow.full.contains("Tomorrow") || tomorrow.full.contains("明天")));

        assert_eq!(format_reset_moment(now_local + 3 * DAY - 9 * 3600, now_local, true, false), "Jan 1 9:00");
        assert_eq!(format_reset_moment(now_local + 3 * DAY - 9 * 3600, now_local, true, true), "1月1日 9:00");

        let just = reset_text(now_utc - 600, now_utc, now_local, true);
        assert!(just.full.contains("17:50"));

        let stale = reset_text(now_utc - 7200, now_utc, now_local, true);
        assert!(stale.full.contains("16:00"));
        assert_ne!(stale.short, just.short);

        let no_tz = reset_at(now_utc + 2 * 3600, now_utc, now_local, true, None);
        assert!(!no_tz.full.contains("20:00") && !no_tz.short.is_empty());
    }

    #[test]
    fn full_ai_panel_layout_scroll_hitboxes_and_narrow_sizes() -> windows::core::Result<()> {
        let gfx = crate::test_gfx()?;
        let mut st = example();
        st.can_back = true;
        st.cfg.alerts.agents = Agents::All;
        let now = utc(&st);
        st.stats.activity = Some(monolith_bridge::Activity { active: 1, attention: false, seconds: 125, tokens: Some(42_500) });
        st.agents = Some(vec![
            make_agent("active-1", Phase::Working, Some(now - 90), false),
            make_agent("active-1", Phase::Done, Some(now - 120), false),
            make_agent("done-1", Phase::Done, Some(now - 200), false),
            make_agent("done-2", Phase::Done, Some(now - 400), false),
            make_agent("done-3", Phase::Done, Some(now - 600), false),
            make_agent("done-4", Phase::Done, Some(now - 800), false),
            make_agent("done-5", Phase::Done, Some(now - 1000), false),
        ]);
        st.accounts = vec![
            Plan {
                id: "antigravity".into(),
                name: "Antigravity".into(),
                maker: "Antigravity".into(),
                windows: vec![
                    Window { label: String::new(), used: 35.0, resets_at: now + 7200, length: 5 * 3600 },
                    Window { label: String::new(), used: 62.0, resets_at: now + 3 * DAY, length: 7 * DAY },
                ],
                seen: now - 3600,
                spare: 1,
            },
            Plan {
                id: "antigravity_lys".into(),
                name: "Antigravity".into(),
                maker: "Antigravity".into(),
                windows: vec![Window { label: "Other Models".into(), used: 88.0, resets_at: now + 18 * 3600, length: 7 * DAY }],
                seen: now,
                spare: 0,
            },
            Plan {
                id: "cursor_work".into(),
                name: "Work".into(),
                maker: "Cursor".into(),
                windows: vec![Window { label: String::new(), used: 12.0, resets_at: now - 7200, length: 5 * 3600 }],
                seen: now,
                spare: 0,
            },
        ];

        let overlaps = |a: Rect, b: Rect| a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y;
        let full_what = What::Widget(Island::Ai);

        for (cw, ch) in [(1920.0_f32, 1080.0_f32), (300.0, 480.0), (260.0, 340.0)] {
            let ctx = Ctx { monitor: 1, w: cw, h: ch };
            let (w, h) = size(&st, ctx, &full_what);
            assert!(w <= cw - 16.0 + 0.01 && h <= ch - 90.0 + 0.01, "oversized {w}x{h} on {cw}x{ch}");
            let mut body_bounds = None;
            gfx.offscreen(w.ceil() as u32, h.ceil() as u32, 1.0, |p| {
                let mut ui = Ui::new(p, &st, ctx);
                draw(&mut ui, &full_what);
                body_bounds = ui.out.body;
                let (area, total) = body_bounds.unwrap();
                assert!(area.w > 0.0 && area.h > 0.0);
                assert!(total > area.h, "expected scrollable body on {cw}x{ch}, got total={total} area.h={}", area.h);
                for s in &ui.out.spots {
                    assert!(s.r.x >= 0.0 && s.r.y >= 0.0 && s.r.right() <= w + 0.01 && s.r.bottom() <= h + 0.01);
                    assert!(!overlaps(s.r, area), "chrome spot {} overlaps body", s.label);
                }
            })?;
            let (area, total) = body_bounds.unwrap();
            gfx.offscreen(area.w.ceil() as u32, total.ceil() as u32, 1.0, |p| {
                let mut ui = Ui::new(p, &st, ctx);
                body(&mut ui, &full_what);
                let agent_ids: Vec<&str> = ui
                    .out
                    .spots
                    .iter()
                    .filter_map(|s| match &s.act {
                        Act::Agent(id) => Some(id.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(agent_ids, ["active-1", "done-1", "done-2", "done-3", "done-4"]);
                for (i, s) in ui.out.spots.iter().enumerate() {
                    assert!(s.r.x >= 0.0 && s.r.y >= 0.0 && s.r.right() <= area.w + 0.01 && s.r.bottom() <= total + 0.01);
                    assert!(s.r.h >= 36.0 && s.r.w >= 100.0);
                    let hit = ui.out.spots.iter().rposition(|cand| cand.r.contains(s.r.cx(), s.r.cy()));
                    assert_eq!(hit, Some(i));
                    for other in &ui.out.spots[i + 1..] {
                        assert!(!overlaps(s.r, other.r), "body spots overlap: {:?} vs {:?}", s.r, other.r);
                    }
                }
            })?;
        }

        // Compact hover panel (`What::AiActivity`) keeps only live threads and fits narrow screens cleanly.
        let narrow = Ctx { monitor: 1, w: 300.0, h: 480.0 };
        let hover_what = What::AiActivity;
        let (hw, hh) = size(&st, narrow, &hover_what);
        assert!(hw <= narrow.w - 16.0 + 0.01 && hh <= narrow.h - 90.0 + 0.01);
        let mut hover_body = None;
        gfx.offscreen(hw.ceil() as u32, hh.ceil() as u32, 1.0, |p| {
            let mut ui = Ui::new(p, &st, narrow);
            draw(&mut ui, &hover_what);
            hover_body = ui.out.body;
        })?;
        let (harea, htotal) = hover_body.unwrap();
        gfx.offscreen(harea.w.ceil() as u32, htotal.ceil() as u32, 1.0, |p| {
            let mut ui = Ui::new(p, &st, narrow);
            body(&mut ui, &hover_what);
            let ids: Vec<&str> = ui
                .out
                .spots
                .iter()
                .filter_map(|s| match &s.act {
                    Act::Agent(id) => Some(id.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(ids, ["active-1"]);
        })?;

        // When content fits without clamping, body total matches viewport height exactly (no spurious scroll).
        st.stats.activity = None;
        st.agents = Some(vec![make_agent("done-1", Phase::Done, Some(now - 60), false)]);
        st.accounts.truncate(1);
        let roomy = Ctx { monitor: 1, w: 1920.0, h: 1080.0 };
        let (fw, fh) = size(&st, roomy, &full_what);
        gfx.offscreen(fw.ceil() as u32, fh.ceil() as u32, 1.0, |p| {
            let mut ui = Ui::new(p, &st, roomy);
            draw(&mut ui, &full_what);
            let (area, total) = ui.out.body.unwrap();
            assert!((total - area.h).abs() < 0.01, "expected exact fit without scroll: area.h={}, total={total}", area.h);
        })?;
        Ok(())
    }
}
