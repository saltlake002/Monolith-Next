//! Device controls inside the compositor's glass surface. Keep device state
//! authoritative: the only draft is the brightness slider during a gesture.
use super::*;
use monolith_bridge::{Choice as C, DisplayState};
use smooth_core::color::rgb;

pub(super) fn draw(l: &mut List) {
    let st = l.ui.st;
    let d = st.display;
    summary(l, d);
    let Some(d) = d else {
        if st.agent_present {
            l.note(tr("Waiting for display data. Older agents only support Studio."));
            l.button("Monolith Studio", tr("Open the current agent"), tr("Open"), Act::Studio);
        } else {
            l.button(tr("Display agent"), tr("Start hardware monitoring and USB"), tr("Start"), Act::StartAgent);
        }
        return;
    };
    let modes = [tr("Monitor"), tr("Music"), tr("Gallery"), "AI", tr("Usage")];
    let modes_row = l.a.cut_top(54.).inset(0., 5.);
    if !l.dry {
        let buttons: Vec<_> = modes.into_iter().enumerate().map(|(i, v)| (v.into(), d.mode == i as u8, Act::Device(C::Mode(i as u8)))).collect();
        l.ui.segments(modes_row, &buttons);
    }
    let b = st.panel_light.unwrap_or(d.brightness);
    if let Some(mut q) = l.row(tr("Brightness"), "", 314.) {
        let val = q.cut_right(52.);
        l.ui.right(&format!("{b}%"), val, 13., 600, l.ui.c.text);
        let r = q.cut_right(255.).center(255., 30.);
        l.ui.slider(r, (b as f32 - 15.) / 85., Some(g::SUN), tr("Brightness"), Slide::PanelLight);
    }
    l.switch(tr("Auto scene"), tr("Manual choices hold for 8 seconds"), d.auto, Act::Device(C::Auto(!d.auto)));
    if d.mode == 0 {
        let labels = ["Swiss", "Braun", "Matrix", "Avionics"];
        choices(l, tr("Watch face"), &labels.map(str::to_string), d.face.into(), |i| C::Face(i as u8));
    }
    if d.mode == 2 && d.connected {
        gallery(l, d);
    }
    if d.mode == 3 || d.mode == 4 {
        if let Some(ai) = st.stats.activity {
            let today = ai.tokens.map_or_else(|| "—".into(), |n| format!("{n} tokens"));
            let sub = format!("{}  ·  {today}", tr("Today"));
            if ai.attention {
                l.button(tr("Needs attention"), &sub, tr("Dismiss alert"), Act::Device(C::Ack));
            } else {
                l.button(tr("AI limits"), &sub, tr("Open"), Act::Open(What::Widget(Island::Ai)));
            }
        }
    }
    l.section(tr("Appearance"));
    choices(l, tr("Theme"), &[tr("Dark").into(), tr("Light").into()], d.light as usize, |i| C::Light(i == 1));
    colour(l, d);
    if st.allow_display_sync {
        l.toggle(tr("Follow desktop appearance"), tr("Sync theme and accent when the desktop changes"), st.cfg.look.sync_display, |c| c.look.sync_display ^= true);
    }
    l.switch(tr("Rotate 180°"), "", d.rotated, Act::Device(C::Rotate(!d.rotated)));
    if d.auto {
        let delays = [30, 60, 120, 300, 600];
        choices(l, &format!("{} · {} s", tr("Idle delay"), d.idle), &delays.map(|s| format!("{s}s")), delays.iter().position(|v| *v == d.idle).unwrap_or(usize::MAX), |i| C::Idle(delays[i]));
    }
    l.section(tr("Temperature alerts"));
    for (label, n, cpu) in [("CPU", d.cpu_limit, true), ("GPU", d.gpu_limit, false)] {
        if let Some(mut q) = l.row(label, "", 160.) {
            let plus = q.cut_right(34.).center(32., 32.);
            let value = q.cut_right(76.);
            let minus = q.cut_right(34.).center(32., 32.);
            l.ui.center(&format!("{n} °C"), value, 14., 600, l.ui.c.text);
            for (button, text, next) in [(minus, "−", n.saturating_sub(1)), (plus, "+", n.saturating_add(1))] {
                if (60..=100).contains(&next) {
                    let action = if cpu { C::CpuLimit(next) } else { C::GpuLimit(next) };
                    l.ui.button(button, None, text, Kind::Normal, Act::Device(action)).detail = format!("{label} {next} °C");
                }
            }
        }
    }
    l.section(tr("Device"));
    l.button("USB", tr("Look for the display again"), tr("Rescan"), Act::Device(C::Rescan));
    l.button("Monolith Studio", tr("Gallery uploads, diagnostics and firmware"), tr("Open"), Act::Studio);
}

fn summary(l: &mut List, device: Option<DisplayState>) {
    let r = l.a.cut_top(145.).inset(0., 3.);
    if l.dry {
        return;
    }
    let ui = &mut l.ui;
    let c = ui.c;
    let s = &ui.st.stats;
    let h = s.hardware.unwrap_or_default();
    let accent = device.map(|d| rgb(d.accent)).unwrap_or(c.accent);
    ui.p.fill(r, 19., c.card);
    ui.p.fill_gradient(r, 19., &[(0., accent.alpha(0.16)), (0.65, c.accent.alpha(0.05)), (1., c.glow)], true);
    ui.p.stroke(r.inset(0.5, 0.5), 19., 1., c.line);
    let mut inside = r.inset(16., 12.);
    let mut head = inside.cut_top(28.);
    let (name, status, col) = match device {
        None => ("Monolith Desktop", tr("Display agent unavailable"), c.dim),
        Some(d) if d.demo => ("Monolith", tr("Demo mode"), c.warn),
        Some(d) if !d.connected => ("ESP32-P4", tr("USB disconnected"), c.warn),
        Some(d) if !d.applied => ("ESP32-P4", tr("Awaiting page confirmation"), c.warn),
        _ => ("ESP32-P4", tr("Connected"), c.good),
    };
    ui.p.circle(head.x + 5., head.cy(), 4., col);
    head.cut_left(17.);
    ui.text(name, head.cut_left(146.), 14., 600, c.text);
    ui.right(status, head, 12.5, 500, c.dim);
    inside.cut_top(9.);
    let pct = |n: Option<f32>| n.map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
    let temp = |n: Option<f32>| n.map_or_else(|| "—".into(), |t| format!("{t:.0} °C"));
    let memory = if s.mem_total > 0 { Some(s.mem_used as f32 / s.mem_total as f32 * 100.) } else { None };
    let active = s.activity.map_or_else(|| "—".into(), |a| a.active.to_string());
    let ai = if s.activity.is_some_and(|a| a.attention) {
        tr("Needs attention")
    } else if s.activity.is_some_and(|a| a.active > 0) {
        tr("Running")
    } else {
        tr("AI limits")
    };
    let cells = [
        ("CPU", pct((!ui.st.cpu.is_empty()).then_some(s.cpu * 100.)), temp(h.cpu_temp), Island::Cpu),
        ("GPU", pct(h.gpu), temp(h.gpu_temp), Island::Cpu),
        (tr("Memory"), pct(memory), memory.map_or_else(|| "—".into(), |_| format!("{:.1} GiB", s.mem_used as f64 / 1073741824.)), Island::Memory),
        ("AI", active, ai.to_owned(), Island::Ai),
    ];
    for (i, (cell, (label, value, sub, island))) in inside.columns(4, 8.).into_iter().zip(cells).enumerate() {
        if i != 0 {
            ui.p.fill(rect(cell.x - 4., cell.y + 4., 1., cell.h - 8.), 0., c.line);
        }
        ui.spot(cell, label, 12., Act::Open(What::Widget(island))).detail = value.clone();
        let mut a = cell.inset(10., 0.);
        ui.text(label, a.cut_top(19.), 11.5, 600, c.dim);
        ui.text(&value, a.cut_top(34.), 23., 600, c.text);
        ui.text(&sub, a, 12., 400, c.dim);
    }
}
fn choices(l: &mut List, label: &str, names: &[String], index: usize, choice: impl Fn(usize) -> C) {
    let w = (l.a.w * 0.61).min(360.);
    let Some(mut q) = l.row(label, "", w) else { return };
    let items: Vec<_> = names.iter().enumerate().map(|(i, n)| (n.clone(), index == i, Act::Device(choice(i)))).collect();
    l.ui.segments(q.cut_right(w).center(w, 34.), &items);
}
fn colour(l: &mut List, d: DisplayState) {
    let Some(mut q) = l.row(tr("Accent"), "", 270.) else { return };
    let c = l.ui.c;
    let button = q.cut_right(104.).center(104., 30.);
    l.ui.button(button, None, tr("Use desktop"), Kind::Normal, Act::Device(l.ui.st.display_appearance()));
    q.cut_right(10.);
    for v in [0x22c55e, 0x38bdf8, 0xf5f5f3, 0xf59e0b, 0xe52521] {
        let a = q.cut_right(31.).center(28., 28.);
        l.ui.p.circle(a.cx(), a.cy(), 10., rgb(v));
        if d.accent == v {
            l.ui.p.ring(a.cx(), a.cy(), 12.8, 1.6, 1., c.text, c.text);
        }
        l.ui.spot(a, &rgb(v).hex(), 14., Act::Device(C::Accent(v))).role = Role::Radio(d.accent == v);
    }
}
fn gallery(l: &mut List, d: DisplayState) {
    l.button(tr("Gallery"), tr("Select an occupied slot"), tr("Refresh slots"), Act::Device(C::ReadGallery));
    let Some(mask) = d.gallery else { return };
    let row = l.a.cut_top(48.).inset(2., 5.);
    if l.dry {
        return;
    }
    for (i, r) in row.columns(10, 5.).into_iter().enumerate() {
        let label = format!("{:02}", i + 1);
        if mask & (1 << i) != 0 {
            l.ui.button(r, None, &label, Kind::Normal, Act::Device(C::Gallery(i as u8)));
        } else {
            l.ui.center(&label, r, 12., 400, l.ui.c.faint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::WinRT::*;

    #[test]
    fn display_controls_fit_measured_glass_page() -> windows::core::Result<()> {
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let _queue =
            unsafe { CreateDispatcherQueueController(DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA })? };
        let gfx = smooth_compose::Gfx::new()?;
        let ctx = || Ctx { apps: 8, monitor: 1, w: 1920., h: 1080. };
        for dark in [true, false] {
            let look = smooth_platform::util::SystemLook { dark, transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::Zh, accent: None };
            let mut st = State::new(Default::default(), look);
            assert_eq!(st.pal.dark, dark);
            for mode in 0..=7 {
                st.agent_present = mode != 7;
                st.display = (mode < 6).then_some(DisplayState {
                    gallery: Some(0b1000000001),
                    connected: mode != 5,
                    auto: true,
                    light: !dark,
                    rotated: false,
                    mode: mode % 5,
                    face: 0,
                    brightness: 75,
                    cpu_limit: 80,
                    gpu_limit: 85,
                    accent: 0x38bdf8,
                    idle: 60,
                    applied: true,
                    demo: false,
                });
                let mut size = (0, 0);
                gfx.offscreen(W as _, H as _, 1., |p| {
                    let mut ui = Ui::new(p, &st, ctx());
                    super::super::draw(&mut ui, Page::Display);
                    let (r, h) = ui.out.body.unwrap();
                    size = (r.w as u32, h as u32);
                })?;
                let pixels = gfx.offscreen(size.0, size.1, 1., |p| {
                    let mut ui = Ui::new(p, &st, ctx());
                    super::super::body(&mut ui, Page::Display);
                    let spots = &ui.out.spots;
                    for spot in spots {
                        let r = spot.r;
                        assert!(r.x >= 0. && r.y >= 0. && r.x + r.w <= size.0 as f32 && r.y + r.h <= size.1 as f32, "{} outside page", spot.label);
                    }
                    assert_eq!(spots.iter().filter(|s| matches!(s.act, Act::Device(C::Mode(_)))).count(), if mode < 6 { 5 } else { 0 });
                    assert_eq!(spots.iter().any(|s| matches!(s.act, Act::Slide(Slide::PanelLight))), mode < 6);
                    assert_eq!(spots.iter().any(|s| matches!(s.act, Act::StartAgent)), mode == 7);
                    assert_eq!(spots.iter().any(|s| matches!(s.act, Act::Studio)), mode != 7);
                    let slots: Vec<_> = spots.iter().filter_map(|s| if let Act::Device(C::Gallery(i)) = s.act { Some(i) } else { None }).collect();
                    assert_eq!(slots, if mode == 2 { vec![0, 9] } else { vec![] });
                })?;
                assert!(pixels.as_chunks::<4>().0.iter().any(|px| px[3] > 0 && px[3] < 255));
            }
        }
        Ok(())
    }
}
