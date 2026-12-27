//! Compact desktop. All interaction is confined to the glass itself.
use super::{bar, home};
use crate::{state::*, ui::*};
use smooth_core::{
    color::{rgb, Color},
    config::Island,
    date::minutes,
    i18n::tr,
    rect, Rect,
};
use smooth_platform::media::Cmd;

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

fn temp(v: Option<f32>) -> String {
    v.map_or_else(|| "—".into(), |t| format!("{t:.0}°"))
}

pub fn size(st: &State) -> (f32, f32) {
    let width = if live(st) {
        if agent(st) == "Codex + Gemini" || phase(st).chars().count() > 9 {
            288.
        } else {
            222.
        }
    } else if st.track.as_ref().is_some_and(|t| t.playing) {
        284.
    } else {
        202.
    };
    (width, 38.)
}

fn mint(ui: &Ui) -> Color {
    if ui.c.dark {
        rgb(0x77f3da)
    } else {
        rgb(0x007866)
    }
}
fn blue(ui: &Ui) -> Color {
    if ui.c.dark {
        rgb(0x92bcff)
    } else {
        rgb(0x245fba)
    }
}

fn mark(ui: &Ui, x: f32, y: f32, col: Color) {
    for (i, h) in [6., 13., 19., 10., 5.].into_iter().enumerate() {
        let t = i as f32 / 4.;
        ui.p.fill(rect(x - 9.5 + t * 16., y - h * 0.5, 3., h), 1.5, col.mix(blue(ui), t));
    }
}

pub fn pill(ui: &mut Ui) {
    let (st, c, r) = (ui.st, ui.c, ui.p.area());
    let spot = ui.spot(r, tr("Control center"), r.h / 2., Act::Toggle(What::Control));
    spot.alt = Act::Open(What::Settings(Page::General));
    spot.glow = None;
    let mut a = r.inset(15., 0.);
    let logo = a.cut_left(22.);
    a.cut_left(10.);
    let col = if st.stats.activity.is_some_and(|b| b.attention) { c.warn } else { mint(ui) };
    if live(st) {
        mark(ui, logo.cx(), logo.cy(), col);
        let timer = elapsed(st);
        if !timer.is_empty() {
            ui.right(&timer, a.cut_right(67.), 13., 600, col);
        }
        ui.text(&format!("{}   {}", agent(st), phase(st)), a, 13., 600, c.text);
    } else {
        ui.right(&st.clock(minutes(st.now)), a.cut_right(68.), 13.5, 600, c.text);
        if let Some(t) = st.track.as_ref().filter(|t| t.playing) {
            if let Some(cover) = &st.cover {
                ui.p.image(&cover.1, logo.center(23., 23.), 7., 1.);
            } else {
                mark(ui, logo.cx(), logo.cy(), col);
            }
            ui.text(&t.title, a, 13., 600, c.text);
        } else {
            mark(ui, logo.cx(), logo.cy(), col);
            let h = st.stats.hardware.unwrap_or_default();
            let cpu = h.cpu_temp.map_or_else(|| if st.cpu.is_empty() { "—".into() } else { format!("{:.0}%", st.stats.cpu * 100.) }, |t| temp(Some(t)));
            ui.text(&format!("CPU  {cpu}"), a, 13., 600, c.text);
            ui.p.fill(rect(a.right() - 6., a.cy() - 6., 1., 12.), 0.5, c.text.alpha(0.2));
            if st.stats.tasks.is_some_and(|t| t.exhausted != 0 || t.low != 0) {
                ui.p.circle(a.right() - 20., a.cy(), 3., c.warn);
            }
        }
    }
}

fn pane(ui: &Ui, r: Rect) {
    let light = Color::WHITE;
    ui.p.fill_gradient(r, 21., &[(0., light.alpha(if ui.c.dark { 0.105 } else { 0.44 })), (1., light.alpha(if ui.c.dark { 0.035 } else { 0.2 }))], false);
    ui.p.stroke(r.inset(0.5, 0.5), 20.5, 1., light.alpha(if ui.c.dark { 0.11 } else { 0.48 }));
}

fn sensors(ui: &mut Ui, r: Rect) {
    let (st, c) = (ui.st, ui.c);
    let h = st.stats.hardware.unwrap_or_default();
    let cpu = h.cpu.or_else(|| (!st.cpu.is_empty()).then_some(st.stats.cpu * 100.));
    let data = [("CPU", cpu, h.cpu_temp, h.cpu_watts, mint(ui), &st.cpu), ("GPU", h.gpu, h.gpu_temp, h.gpu_watts, blue(ui), &st.gpu)];
    for (cell, (name, load, deg, power, col, history)) in r.columns(2, 10.).into_iter().zip(data) {
        pane(ui, cell);
        ui.p.fill_gradient(cell, 21., &[(0., col.alpha(0.015)), (1., col.alpha(if c.dark { 0.075 } else { 0.045 }))], true);
        let mut a = cell.inset(15., 10.);
        let head = a.cut_top(22.);
        ui.text(name, head, 13., 600, c.dim);
        let label = power.map_or_else(|| temp(deg), |w| format!("{}   {w:.0} W", temp(deg)));
        ui.right(&label, head, 12., 500, c.dim);
        let value = load.map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
        ui.text(&value, a.cut_left(76.), 25., 600, c.text);
        let mut v: Vec<_> = history.iter().skip(history.len().saturating_sub(24)).copied().collect();
        if v.len() > 1 {
            // Give small fluctuations a readable scale, leaving headroom above the peak.
            let peak = v.iter().copied().fold(0.12_f32, f32::max) * 1.15;
            for x in &mut v {
                *x /= peak;
            }
            let chart = a.inset(1., 7.);
            ui.p.chart(chart, &v, 1.7, col, true);
            ui.p.circle(chart.right(), chart.bottom() - chart.h * v[v.len() - 1], 2.3, col);
        }
        ui.spot(cell, name, 21., Act::Open(What::Widget(Island::Cpu)));
    }
}

fn activity(ui: &mut Ui, r: Rect) {
    let (st, c) = (ui.st, ui.c);
    let warn = st.stats.tasks.map(bar::quota_warning).unwrap_or_default();
    let hot = st.stats.activity.is_some_and(|a| a.attention);
    let col = if hot {
        c.warn
    } else if live(st) {
        mint(ui)
    } else {
        c.dim
    };
    pane(ui, r);
    let mut a = r.inset(15., 10.);
    let dot = a.cut_left(32.);
    ui.p.circle(dot.cx(), dot.cy(), 16., col.alpha(0.12));
    ui.p.icon(g::CODE, dot, 16., col);
    a.cut_left(12.);
    ui.p.icon(g::RIGHT, a.cut_right(14.), 11., c.dim);
    a.cut_right(9.);
    let mut top = a.cut_top(23.);
    ui.right(&elapsed(st), top.cut_right(76.), 13., 600, col);
    ui.text(&format!("{}   {}", agent(st), phase(st)), top, 14., 600, c.text);
    if warn.is_empty() {
        let line = st.stats.activity.and_then(|a| a.tokens).map_or_else(
            || tr("AI activity").to_owned(),
            |n| {
                let value = if n >= 1_000_000 {
                    format!("{:.2}M", n as f64 / 1_000_000.)
                } else if n >= 10_000 {
                    format!("{:.1}K", n as f64 / 1000.)
                } else {
                    n.to_string()
                };
                format!("{}   {value} tokens", tr("Today"))
            },
        );
        ui.text(&line, a, 12., 400, c.dim);
    } else {
        ui.text(&warn, a, 12., 500, c.warn);
    }
    ui.spot(r, tr("AI activity"), 21., Act::Open(What::Widget(Island::Ai)));
}

fn player(ui: &mut Ui, mut r: Rect) {
    let (st, c) = (ui.st, ui.c);
    let art = r.cut_left(42.).center(42., 42.);
    let track = st.track.as_ref();
    if let Some(k) = st.cover.as_ref().filter(|_| track.is_some()) {
        ui.p.image(&k.1, art, 12., 1.);
    } else {
        ui.p.fill(art, 13., c.track);
        ui.p.icon(g::HEADPHONES, art, 19., c.text);
    }
    r.cut_left(12.);
    if let Some(t) = track {
        home::transport_keys(ui, r.cut_right(128.), t.playing, t.can_prev.then_some(Cmd::Prev), Some(Cmd::Toggle), t.can_next.then_some(Cmd::Next));
        r.cut_right(8.);
        ui.text(&t.title, r.cut_top(24.), 14., 600, c.text);
        ui.text(&t.artist, r, 12., 400, c.dim);
    } else {
        ui.icon_button(r.cut_right(34.).center(34., 34.), g::HOME, tr("Home"), Act::Open(What::Home));
        ui.text(tr("Nothing is playing"), r, 13.5, 500, c.dim);
    }
    ui.spot(art, tr("Home"), 12., Act::Open(What::Home));
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(18., 16.);
    let mut head = a.cut_top(36.).inset(4., 0.);
    for (glyph, label, act) in [(g::CLOSE, tr("Close"), Act::Close), (g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::General))), (g::SEARCH, tr("Search"), Act::Open(What::Start))] {
        let b = head.cut_right(40.).center(34., 34.);
        ui.p.circle(b.cx(), b.cy(), 17., c.card);
        ui.icon_button(b, glyph, label, act);
    }
    mark(ui, head.x + 13., head.cy(), mint(ui));
    head.cut_left(34.);
    ui.text("Monolith", head, 19., 600, c.text);
    a.cut_top(14.);
    sensors(ui, a.cut_top(86.));
    a.cut_top(10.);
    activity(ui, a.cut_top(65.));
    a.cut_top(16.);
    player(ui, a.cut_top(46.).inset(6., 0.));
    a.cut_top(14.);
    let mut vol = a.cut_top(34.).inset(4., 0.);
    ui.icon_button(vol.cut_left(32.), bar::volume_glyph(st), tr("Mute"), Act::Mute);
    vol.cut_left(8.);
    let v = if st.sound.muted { 0. } else { st.sound.volume };
    ui.right(&format!("{:.0}%", v * 100.), vol.cut_right(51.), 13., 600, c.text);
    let track = vol.inset(0., 6.);
    ui.p.fill(track, 11., c.track);
    let level = rect(track.x, track.y, track.h + (track.w - track.h) * v.clamp(0., 1.), track.h);
    let ink = if c.dark { rgb(0xeaf9ff) } else { rgb(0x25334a) };
    ui.p.fill_gradient(level, 11., &[(0., ink.alpha(0.98)), (1., ink.alpha(0.78))], false);
    ui.p.stroke(track, 11., 1., Color::WHITE.alpha(0.14));
    let slider = ui.spot(track, tr("Volume"), 11., Act::Slide(Slide::Volume));
    slider.role = Role::Slider;
    slider.glow = None;
    slider.value = v;
    a.cut_top(15.);
    ui.p.fill(a.cut_top(1.).inset(6., 0.), 0., c.line);
    a.cut_top(9.);
    let mut foot = a.inset(5., 0.);
    let d = st.display.filter(|d| d.connected);
    if let Some(d) = d {
        let toggle = foot.cut_right(110.).center(104., 34.);
        let col = if d.auto { mint(ui) } else { c.dim };
        ui.p.fill(toggle, 17., col.alpha(0.13));
        ui.center(tr("Auto scene"), toggle, 13., 600, col);
        ui.spot(toggle, tr("Auto scene"), 17., Act::Device(monolith_bridge::Choice::Auto(!d.auto))).role = Role::Toggle(d.auto);
    }
    ui.spot(foot, tr("Case display"), 14., Act::Open(What::Settings(Page::Display)));
    ui.p.icon(g::SCREEN, foot.cut_left(32.), 19., c.text);
    foot.cut_left(8.);
    ui.text(tr("Case display"), foot.cut_top(24.), 14., 600, c.text);
    let status = d.map_or_else(
        || tr("Offline").to_string(),
        |d| {
            let pages = [tr("Monitor"), tr("Music"), tr("Gallery"), "AI", tr("Usage")];
            let page = pages.get(d.mode as usize).copied().unwrap_or_else(|| tr("Connected"));
            format!("{}   ·   {}   ·   {}%", tr("Connected"), page, d.brightness)
        },
    );
    ui.text(&status, foot, 12., 400, c.dim);
}
