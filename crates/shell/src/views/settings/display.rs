//! Device controls inside the compositor's glass surface. Keep device state
//! authoritative: the only draft is the brightness slider during a gesture.
use super::*;
use monolith_bridge::{Choice as C, DisplayState};
use smooth_core::color::{rgb, Color, Palette};

const PRESET_ACCENTS: [u32; 5] = [0x22c55e, 0x38bdf8, 0xf5f5f3, 0xf59e0b, 0xe52521];

fn status_meta(device: Option<DisplayState>, agent_present: bool, c: &Palette) -> (&'static str, &'static str, Color, Color) {
    match device {
        None if !agent_present => ("Monolith", tr("Display service stopped"), c.faint, c.dim),
        None => ("Monolith", tr("Waiting for display data"), c.warn, c.warn),
        Some(d) if d.demo => ("Monolith", tr("Demo mode"), c.warn, c.warn),
        Some(d) if !d.connected => ("ESP32-P4", tr("USB disconnected"), c.warn, c.warn),
        Some(d) if !d.applied => ("ESP32-P4", tr("Awaiting display confirmation"), c.warn, c.warn),
        Some(_) => ("ESP32-P4", tr("Connected"), c.good, c.good),
    }
}

fn overview_readings(st: &State) -> [(String, String); 4] {
    let s = &st.stats;
    let h = s.hardware.unwrap_or_default();
    let pct = |n: Option<f32>| n.map_or_else(|| "—".into(), |v| format!("{:.0}%", v.clamp(0., 100.)));
    let temp = |n: Option<f32>| n.map_or_else(|| "—".into(), |t| format!("{t:.0} °C"));
    let cpu_val = h.cpu.or_else(|| (!st.cpu.is_empty()).then_some(s.cpu * 100.));
    let memory = (s.mem_total > 0).then(|| s.mem_used as f32 / s.mem_total as f32 * 100.);
    let mem_sub = if s.mem_total > 0 { format!("{:.1} GiB", s.mem_used as f64 / 1_073_741_824.) } else { "—".into() };
    let (ai_val, ai_sub) = match s.activity {
        None => ("—".into(), "—".into()),
        Some(a) => {
            let state = if let Some(label) = crate::views::bar::task_label(st) {
                label
            } else if a.attention {
                tr("Needs attention")
            } else if a.active > 0 {
                tr("Running")
            } else {
                tr("Idle")
            };
            (a.active.to_string(), state.to_owned())
        }
    };
    [(pct(cpu_val), temp(h.cpu_temp)), (pct(h.gpu), temp(h.gpu_temp)), (pct(memory), mem_sub), (ai_val, ai_sub)]
}

pub(super) fn draw(l: &mut List) {
    let st = l.ui.st;
    let d = st.display;
    summary(l, d);
    let Some(d) = d else {
        if st.agent_present {
            l.button("Monolith Studio", tr("Older or starting agents can be managed in Studio"), tr("Open"), Act::Studio);
        } else {
            l.button(tr("Display agent"), tr("Start hardware monitoring and USB"), tr("Launch"), Act::StartAgent);
        }
        return;
    };

    let modes = [tr("Monitor"), tr("Music"), tr("Gallery"), "AI", tr("Usage")];
    let modes_row = l.a.cut_top(54.).inset(0., 5.);
    if !l.dry {
        let from = l.ui.out.spots.len();
        let buttons: Vec<_> = modes.into_iter().enumerate().map(|(i, v)| (v.into(), d.mode == i as u8, Act::Device(C::Mode(i as u8)))).collect();
        l.ui.segments(modes_row, &buttons);
        let status = status_meta(Some(d), st.agent_present, &l.ui.c).1;
        for s in &mut l.ui.out.spots[from..] {
            s.detail = status.into();
        }
    }

    let b = st.panel_light.unwrap_or(d.brightness).clamp(15, 100);
    if let Some(mut q) = l.row(tr("Brightness"), "", 316.) {
        let val = q.cut_right(54.);
        l.ui.right(&format!("{b}%"), val, 13., 600, l.ui.c.text);
        let r = q.cut_right(254.).center(254., 30.);
        l.ui.slider(r, (b as f32 - 15.) / 85., Some(g::SUN), tr("Brightness"), Slide::PanelLight);
        if let Some(spot) = l.ui.out.spots.last_mut() {
            spot.detail = format!("{b}%");
        }
    }

    let hint = match st.scene {
        Some(s) if d.auto && s.remaining > 0 => format!("{} · {:02}:{:02}", if s.pinned { tr("Pinned") } else { tr("Manual hold") }, s.remaining / 60, s.remaining % 60),
        Some(_) if !d.auto => tr("Stay on the selected page").to_owned(),
        Some(s) => format!("{} · {} s", tr("Manual hold"), s.hold),
        None => tr("Manual choices hold for 8 seconds").to_owned(),
    };
    l.switch(tr("Auto scene"), &hint, d.auto, Act::Device(C::Auto(!d.auto)));

    mode_options(l, d);

    if !d.connected {
        l.button(tr("USB disconnected"), tr("Preferences apply on reconnect; rescan after plugging in USB"), tr("Rescan"), Act::Device(C::Rescan));
    }
    if d.demo {
        l.note(tr("Demo mode is active; manage or exit in Studio"));
    }

    if let Some(s) = st.scene {
        l.section(tr("Scenes"));
        if d.auto {
            choices(l, tr("Priority"), &["AI", tr("Gaming"), tr("Music")].map(str::to_owned), s.profile.into(), |i| C::Profile(i as u8));
            let holds = [8, 30, 120, 600];
            choices(l, tr("Manual hold"), &["8s", "30s", "2m", "10m"].map(str::to_owned), holds.iter().position(|&v| v == s.hold).unwrap_or(0), |i| C::Hold(holds[i]));
            if s.pinned {
                l.button(tr("Pinned"), &format!("{:02}:{:02}", s.remaining / 60, s.remaining % 60), tr("Unpin"), Act::Device(C::Pin(0)));
            } else {
                choices(l, tr("Pin this page"), &["5m", "15m", "60m"].map(str::to_owned), usize::MAX, |i| C::Pin([5, 15, 60][i]));
            }
        }
        let night = if s.dim { tr("Brightness capped at 35%") } else { tr("23:00–07:00 · up to 35%") };
        l.switch(tr("Night dimming"), night, s.night, Act::Device(C::Night(!s.night)));
    }
    if d.auto {
        let delays = [30, 60, 120, 300, 600];
        choices(l, &format!("{} · {} s", tr("Idle delay"), d.idle), &delays.map(|s| format!("{s}s")), delays.iter().position(|v| *v == d.idle).unwrap_or(usize::MAX), |i| C::Idle(delays[i]));
    }

    l.section(tr("Appearance"));
    choices(l, tr("Theme"), &[tr("Dark").into(), tr("Light").into()], d.light as usize, |i| C::Light(i == 1));
    colour(l, d);
    l.button(tr("Use desktop"), tr("Apply desktop theme and accent once"), tr("Apply"), Act::Device(st.display_appearance()));
    if st.allow_display_sync {
        l.toggle(tr("Follow desktop appearance"), tr("Sync theme and accent when the desktop changes"), st.cfg.look.sync_display, |c| c.look.sync_display ^= true);
    }
    l.switch(tr("Rotate 180°"), "", d.rotated, Act::Device(C::Rotate(!d.rotated)));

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

    if let Some(s) = st.scene {
        l.section(tr("Pixel bar"));
        l.switch(tr("Show pixel bar"), tr("Hidden while the glass bar is active"), s.pixel, Act::Device(C::PixelToggle));
        if s.pixel {
            l.switch(tr("Hide in full screen"), "", s.hide, Act::Device(C::PixelHide(!s.hide)));
            choices(l, tr("Style"), &[tr("Glass"), tr("Obsidian"), "Matrix"].map(str::to_owned), s.style.into(), |i| C::PixelStyle(i as u8));
        }
    }
    l.section(tr("Device"));
    if d.connected {
        l.button("USB", tr("Look for the display again"), tr("Rescan"), Act::Device(C::Rescan));
    }
    l.button("Monolith Studio", tr("Gallery uploads, diagnostics and firmware"), tr("Open"), Act::Studio);
}

fn mode_options(l: &mut List, d: DisplayState) {
    let st = l.ui.st;
    match d.mode {
        0 => {
            let labels = ["Swiss", "Braun", "Matrix", "Avionics"];
            choices(l, tr("Watch face"), &labels.map(str::to_string), d.face.into(), |i| C::Face(i as u8));
        }
        1 => {
            if let Some(t) = &st.track {
                let title = if t.title.is_empty() { tr("Music") } else { &t.title };
                let artist = if t.artist.is_empty() { tr("Unknown artist") } else { &t.artist };
                let action = if t.playing { tr("Pause") } else { tr("Play") };
                l.button(title, artist, action, Act::Media(smooth_platform::media::Cmd::Toggle));
            } else {
                l.button(tr("Music"), tr("Nothing is playing"), tr("Control center"), Act::Open(What::Control));
            }
        }
        2 => gallery(l, d),
        3 => {
            let Some(ai) = st.stats.activity else {
                l.button("AI", "—", tr("AI details"), Act::Open(What::Widget(Island::Ai)));
                return;
            };
            let mins = ai.seconds / 60;
            let secs = ai.seconds % 60;
            let sub = if ai.active > 0 {
                format!("{} {}  ·  {mins:02}:{secs:02}", tr("Active tasks"), ai.active)
            } else if let Some(t) = st.stats.tasks.filter(|t| t.exhausted | t.low != 0) {
                crate::views::bar::quota_warning(t)
            } else if ai.attention {
                tr("AI activity").to_owned()
            } else {
                tr("Idle").to_owned()
            };
            let state = crate::views::bar::task_label(st).unwrap_or(if ai.attention { tr("Needs attention") } else { tr("AI activity") });
            let open = (tr("AI details"), Act::Open(What::Widget(Island::Ai)));
            if ai.attention {
                dual_buttons(l, state, &sub, (tr("Dismiss alert"), Act::Device(C::Ack)), open);
            } else if st.scene.is_some() {
                dual_buttons(l, state, &sub, (tr("Refresh"), Act::Device(C::RefreshAi)), open);
            } else {
                l.button("AI", &sub, tr("AI details"), Act::Open(What::Widget(Island::Ai)));
            }
        }
        4 => {
            let today = st.stats.activity.and_then(|a| a.tokens).map_or_else(|| "—".into(), |n| format!("{n} tokens"));
            if st.stats.activity.is_some_and(|a| a.attention) {
                dual_buttons(l, tr("Today's usage"), &today, (tr("Dismiss alert"), Act::Device(C::Ack)), (tr("AI limits"), Act::Open(What::Widget(Island::Ai))));
            } else {
                l.button(tr("Today's usage"), &today, tr("AI limits"), Act::Open(What::Widget(Island::Ai)));
            }
        }
        _ => {}
    }
}

fn dual_buttons(l: &mut List, title: &str, sub: &str, first: (&str, Act), second: (&str, Act)) {
    let w1 = l.ui.p.measure(first.0, 13., 600) + 28.;
    let w2 = l.ui.p.measure(second.0, 13., 600) + 28.;
    let total = w1 + 8. + w2;
    if let Some(q) = l.row(title, sub, total) {
        let r2 = rect(q.right() - w2, q.cy() - 16., w2, 32.);
        let r1 = rect(r2.x - 8. - w1, q.cy() - 16., w1, 32.);
        let detail = [title, sub].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ");
        l.ui.button(r1, None, first.0, Kind::Normal, first.1).detail.clone_from(&detail);
        l.ui.button(r2, None, second.0, Kind::Normal, second.1).detail = detail;
    }
}

fn summary(l: &mut List, device: Option<DisplayState>) {
    let r = l.a.cut_top(144.).inset(0., 3.);
    if l.dry {
        return;
    }
    let readings = overview_readings(l.ui.st);
    let agent_present = l.ui.st.agent_present;
    let ui = &mut l.ui;
    let c = ui.c;
    ui.p.fill(r, 19., c.card);
    ui.p.fill_gradient(r, 19., &[(0., c.accent.alpha(0.08)), (0.6, c.glow.alpha(c.glow.a * 0.5)), (1., c.card.alpha(0.0))], true);
    ui.p.stroke(r.inset(0.5, 0.5), 19., 1., c.line);

    let mut inside = r.inset(16., 11.);
    let mut head = inside.cut_top(26.);
    let (name, status, dot_col, status_col) = status_meta(device, agent_present, &c);
    ui.text(name, head.cut_left(160.), 14., 600, c.text);
    let status_w = ui.p.measure(status, 12.5, 600);
    let dot_x = (head.right() - status_w - 14.).max(head.x + 6.);
    ui.p.circle(dot_x, head.cy(), 4., dot_col);
    ui.right(status, head, 12.5, 600, status_col);

    inside.cut_top(8.);
    let ai_attn = ui.st.stats.activity.is_some_and(|a| a.attention);
    let ai_missing = ui.st.stats.activity.is_none();
    let specs = [("CPU", Island::Cpu), ("GPU", Island::Cpu), (tr("Memory"), Island::Memory), ("AI", Island::Ai)];
    for (i, ((cell, (label, island)), (value, sub))) in inside.columns(4, 8.).into_iter().zip(specs).zip(readings).enumerate() {
        if i != 0 {
            ui.p.fill(rect(cell.x - 4., cell.y + 4., 1., cell.h - 8.), 0., c.line);
        }
        ui.spot(cell, label, 12., Act::Open(What::Widget(island))).detail = format!("{value}, {sub}");
        let mut a = cell.inset(10., 0.);
        ui.text(label, a.cut_top(19.), 12., 600, c.dim);
        ui.text(&value, a.cut_top(34.), 24., 600, if value == "—" { c.faint } else { c.text });
        let sub_col = if i == 3 && ai_attn {
            c.warn
        } else if sub == "—" || (i == 3 && ai_missing) {
            c.faint
        } else {
            c.dim
        };
        ui.text(&sub, a, 12., if i == 3 && ai_attn { 600 } else { 400 }, sub_col);
    }
}

fn choices(l: &mut List, label: &str, names: &[String], index: usize, choice: impl Fn(usize) -> C) {
    let w = (l.a.w * 0.61).min(360.);
    let Some(mut q) = l.row(label, "", w) else { return };
    let items: Vec<_> = names.iter().enumerate().map(|(i, n)| (n.clone(), index == i, Act::Device(choice(i)))).collect();
    let from = l.ui.out.spots.len();
    l.ui.segments(q.cut_right(w).center(w, 34.), &items);
    for s in &mut l.ui.out.spots[from..] {
        s.detail = label.into();
    }
}

fn colour(l: &mut List, d: DisplayState) {
    let custom = !PRESET_ACCENTS.contains(&d.accent);
    let count = PRESET_ACCENTS.len() + usize::from(custom);
    let ctl_w = count as f32 * 32. + 8.;
    let Some(mut q) = l.row(tr("Accent"), "", ctl_w) else { return };
    let c = l.ui.c;
    if custom {
        let a = q.cut_right(32.).center(28., 28.);
        l.ui.p.circle(a.cx(), a.cy(), 10., rgb(d.accent));
        l.ui.p.stroke(a.center(20., 20.), 10., 1., c.line);
        l.ui.p.ring(a.cx(), a.cy(), 12.8, 1.6, 1., c.text, c.text);
        let label = format!("{}: {}", tr("Custom"), rgb(d.accent).hex());
        let s = l.ui.spot(a, &label, 14., Act::Device(C::Accent(d.accent)));
        s.role = Role::Radio(true);
        s.detail = tr("Accent").into();
    }
    for v in PRESET_ACCENTS {
        let a = q.cut_right(32.).center(28., 28.);
        l.ui.p.circle(a.cx(), a.cy(), 10., rgb(v));
        l.ui.p.stroke(a.center(20., 20.), 10., 1., c.line);
        if d.accent == v {
            l.ui.p.ring(a.cx(), a.cy(), 12.8, 1.6, 1., c.text, c.text);
        }
        let s = l.ui.spot(a, &rgb(v).hex(), 14., Act::Device(C::Accent(v)));
        s.role = Role::Radio(d.accent == v);
        s.detail = tr("Accent").into();
    }
}

fn gallery(l: &mut List, d: DisplayState) {
    if !d.connected {
        l.button(tr("Gallery"), tr("Connect USB to switch slots, or manage in Studio"), tr("Open"), Act::Studio);
        return;
    }
    match d.gallery {
        None => {
            dual_buttons(l, tr("Gallery"), tr("Slot list not loaded yet"), (tr("Refresh slots"), Act::Device(C::ReadGallery)), ("Studio", Act::Studio));
        }
        Some(0) => {
            dual_buttons(l, tr("Gallery"), tr("No poster slots; upload or manage live art in Studio"), (tr("Refresh slots"), Act::Device(C::ReadGallery)), ("Studio", Act::Studio));
        }
        Some(mask) => {
            dual_buttons(l, tr("Gallery"), tr("Select an occupied slot, or upload in Studio"), (tr("Refresh slots"), Act::Device(C::ReadGallery)), ("Studio", Act::Studio));
            let row = l.a.cut_top(48.).inset(2., 5.);
            if l.dry {
                return;
            }
            for (i, r) in row.columns(10, 5.).into_iter().enumerate() {
                let label = format!("{:02}", i + 1);
                if mask & (1 << i) != 0 {
                    let s = l.ui.button(r, None, &label, Kind::Normal, Act::Device(C::Gallery(i as u8)));
                    s.detail = format!("{} {label}", tr("Gallery"));
                } else {
                    l.ui.p.fill(r, 9., l.ui.c.well);
                    l.ui.center(&label, r, 12., 400, l.ui.c.faint);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::config::Glass;
    use smooth_core::i18n::{set_locale, Locale};
    use windows::Win32::System::WinRT::*;

    fn init_gfx() -> windows::core::Result<std::rc::Rc<smooth_compose::Gfx>> {
        static INIT: std::sync::Once = std::sync::Once::new();
        INIT.call_once(|| unsafe {
            let _ = RoInitialize(RO_INIT_SINGLETHREADED);
            let _ = std::mem::ManuallyDrop::new(CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            }));
        });
        smooth_compose::Gfx::new()
    }

    fn sample_display() -> DisplayState {
        DisplayState {
            gallery: Some(0b10_0000_0001),
            connected: true,
            auto: true,
            light: false,
            rotated: false,
            mode: 0,
            face: 0,
            brightness: 75,
            cpu_limit: 80,
            gpu_limit: 85,
            accent: 0x38bdf8,
            idle: 60,
            applied: true,
            demo: false,
        }
    }

    struct Measured {
        area: Rect,
        total: f32,
        spots: Vec<Spot>,
        pixels: Vec<u8>,
    }

    fn measure_and_paint(gfx: &smooth_compose::Gfx, st: &State, scale: f32) -> windows::core::Result<Measured> {
        let ctx = Ctx { apps: 8, monitor: 1, w: 1920., h: 1080. };
        let mut body_meta = (Rect::default(), 0.);
        gfx.offscreen((W * scale).ceil() as u32, (H * scale).ceil() as u32, scale, |p| {
            let mut ui = Ui::new(p, st, ctx);
            super::super::draw(&mut ui, Page::Display);
            body_meta = ui.out.body.unwrap();
        })?;
        let (area, total) = body_meta;
        let mut spots = Vec::new();
        let pixels = gfx.offscreen((area.w * scale).ceil() as u32, (total * scale).ceil() as u32, scale, |p| {
            if !st.look.transparency || st.cfg.look.glass == Glass::Solid {
                p.fill(p.area(), 0., st.pal.solid);
            }
            let mut ui = Ui::new(p, st, ctx);
            super::super::body(&mut ui, Page::Display);
            spots = ui.out.spots;
        })?;
        Ok(Measured { area, total, spots, pixels })
    }

    #[test]
    fn display_controls_fit_measured_glass_page() -> windows::core::Result<()> {
        let gfx = init_gfx()?;

        // 1. Rendering matrix: Zh/En x Dark/Light x Transparency On/Off x 100%/150%/200% scale
        for locale in [Locale::Zh, Locale::En] {
            set_locale(locale);
            for dark in [true, false] {
                for transparency in [true, false] {
                    for scale in [1.0f32, 1.5, 2.0] {
                        let look = smooth_platform::util::SystemLook { dark, transparency, animations: true, h24: true, locale, accent: None };
                        let mut cfg = Config::default();
                        cfg.general.language = if locale == Locale::Zh { Lang::Zh } else { Lang::En };
                        if !transparency {
                            cfg.look.glass = Glass::Solid;
                        }
                        let mut st = State::new(cfg, look);
                        st.allow_display_sync = true;
                        st.agent_present = true;
                        st.cpu.push_back(0.32);
                        st.stats.cpu = 0.32;
                        st.stats.mem_used = 16 * 1024 * 1024 * 1024;
                        st.stats.mem_total = 32 * 1024 * 1024 * 1024;
                        st.stats.activity = Some(monolith_bridge::Activity { active: 1, seconds: 42, attention: false, tokens: Some(12_800) });

                        st.scene = Some(monolith_bridge::SceneInfo { hold: 30, profile: 1, night: true, pixel: true, ..Default::default() });
                        let mut first_four_anchor: Option<Vec<Rect>> = None;
                        for mode in 0..=4 {
                            st.display = Some(DisplayState { mode, light: !dark, ..sample_display() });
                            let Measured { area, total, spots, pixels } = measure_and_paint(&gfx, &st, scale)?;
                            for spot in &spots {
                                let r = spot.r;
                                assert!(
                                    r.x >= 0. && r.y >= 0. && r.right() <= area.w + 0.5 && r.bottom() <= total + 0.5,
                                    "{} outside measured body ({locale:?}, dark={dark}, scale={scale})",
                                    spot.label
                                );
                            }
                            // First-screen budget: overview (4 cells) + 5 mode tabs + brightness slider + auto-scene toggle + current-page primary control all fit inside area.h (~538 DIP)
                            let top_spots: Vec<Rect> = spots.iter().take(11).map(|s| s.r).collect();
                            assert_eq!(top_spots.len(), 11);
                            for r in &top_spots {
                                assert!(r.bottom() <= area.h, "first-screen control overflowed {} > {}", r.bottom(), area.h);
                            }
                            // Current-page controls also stay visible on the first screen
                            let page_spots: Vec<&Spot> = spots.iter().skip(11).take_while(|s| s.r.y < 430.).collect();
                            assert!(!page_spots.is_empty());
                            for s in page_spots {
                                assert!(s.r.bottom() <= area.h, "mode {mode} control {} overflowed first screen ({} > {})", s.label, s.r.bottom(), area.h);
                            }
                            // Switching modes must never shift the first 4 blocks
                            if let Some(ref prev) = first_four_anchor {
                                assert_eq!(&top_spots, prev, "top 4 blocks shifted on mode {mode}");
                            } else {
                                first_four_anchor = Some(top_spots);
                            }
                            if transparency {
                                assert!(pixels.as_chunks::<4>().0.iter().any(|px| px[3] > 0 && px[3] < 255));
                            } else {
                                assert!(pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 255));
                            }
                        }
                    }
                }
            }
        }

        // 2. Service & connection 7-state exclusivity + expiry/recovery + short-page scroll bound
        set_locale(Locale::Zh);
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, locale: Locale::Zh, accent: None };
        let mut st = State::new(Default::default(), look);
        st.cpu.push_back(0.41);
        st.stats.cpu = 0.41;
        st.stats.mem_used = 12 * 1024 * 1024 * 1024;
        st.stats.mem_total = 32 * 1024 * 1024 * 1024;

        // State A: Stopped
        st.agent_present = false;
        st.display = None;
        assert_eq!(status_meta(st.display, st.agent_present, &st.pal).1, "副屏服务未启动");
        let Measured { area, total, spots, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        assert!(total <= area.h, "short stopped page must not scroll ({total} > {})", area.h);
        assert!(spots.iter().any(|s| matches!(s.act, Act::StartAgent)));
        assert!(!spots.iter().any(|s| matches!(s.act, Act::Studio | Act::Device(_))));

        // State B: Service present, waiting for data
        st.agent_present = true;
        st.display = None;
        assert_eq!(status_meta(st.display, st.agent_present, &st.pal).1, "等待副屏数据");
        let Measured { area, total, spots, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        assert!(total <= area.h, "short waiting page must not scroll");
        assert!(spots.iter().any(|s| matches!(s.act, Act::Studio)));
        assert!(!spots.iter().any(|s| matches!(s.act, Act::StartAgent | Act::Device(_))));

        // State C: Demo mode (disconnected vs connected)
        st.display = Some(DisplayState { demo: true, connected: false, mode: 2, ..sample_display() });
        assert_eq!(status_meta(st.display, st.agent_present, &st.pal).1, "演示模式");
        let Measured { spots, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        assert_eq!(spots.iter().filter(|s| matches!(s.act, Act::Device(C::Rescan))).count(), 1);
        assert_eq!(spots.iter().filter(|s| matches!(s.act, Act::Device(C::Gallery(_)))).count(), 0);

        // State D: USB disconnected (preferences editable, single nearby Rescan, no physical gallery slots)
        st.display = Some(DisplayState { connected: false, applied: false, mode: 2, ..sample_display() });
        assert_eq!(status_meta(st.display, st.agent_present, &st.pal).1, "USB 未连接");
        let Measured { spots, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        assert_eq!(spots.iter().filter(|s| matches!(s.act, Act::Device(C::Mode(_)))).count(), 5);
        assert_eq!(spots.iter().filter(|s| matches!(s.act, Act::Device(C::Rescan))).count(), 1);
        assert_eq!(spots.iter().filter(|s| matches!(s.act, Act::Device(C::Gallery(_)))).count(), 0);

        // State E & F: Awaiting confirmation -> Confirmed -> Expired -> Recovered
        st.display = Some(DisplayState { connected: true, applied: false, mode: 3, ..sample_display() });
        assert_eq!(status_meta(st.display, st.agent_present, &st.pal).1, "等待副屏确认");
        st.display = Some(DisplayState { connected: true, applied: true, mode: 3, ..sample_display() });
        assert_eq!(status_meta(st.display, st.agent_present, &st.pal).1, "已连接");
        let Measured { spots: spots_live, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        assert_eq!(spots_live.iter().filter(|s| matches!(s.act, Act::Device(C::Rescan))).count(), 1);
        // Expiry preserves local CPU & RAM readings
        st.display = None;
        st.stats.hardware = None;
        let readings = overview_readings(&st);
        assert_eq!(readings[0], ("41%".into(), "—".into()));
        assert_eq!(readings[2], ("38%".into(), "12.0 GiB".into()));

        // 3. Control bounds: brightness 15%..100% track stability, temperature 60..100 °C, auto-scene toggle, gallery 3 states
        st.display = Some(DisplayState { brightness: 15, cpu_limit: 60, gpu_limit: 100, auto: false, mode: 2, gallery: None, ..sample_display() });
        let Measured { spots: spots_low, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        let slider_15 = spots_low.iter().find(|s| matches!(s.act, Act::Slide(Slide::PanelLight))).unwrap().r;
        assert!(!spots_low.iter().any(|s| matches!(s.act, Act::Device(C::Idle(_)))));
        assert!(!spots_low.iter().any(|s| matches!(s.act, Act::Device(C::CpuLimit(59)) | Act::Device(C::GpuLimit(101)))));
        assert!(spots_low.iter().any(|s| matches!(s.act, Act::Device(C::CpuLimit(61)))));
        assert!(spots_low.iter().any(|s| matches!(s.act, Act::Device(C::GpuLimit(99)))));
        assert_eq!(spots_low.iter().filter(|s| matches!(s.act, Act::Device(C::Gallery(_)))).count(), 0);

        st.display = Some(DisplayState { brightness: 100, cpu_limit: 80, gpu_limit: 85, auto: true, mode: 2, gallery: Some(0), ..sample_display() });
        let Measured { spots: spots_empty_gal, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        let slider_100 = spots_empty_gal.iter().find(|s| matches!(s.act, Act::Slide(Slide::PanelLight))).unwrap().r;
        assert_eq!(slider_15, slider_100, "100% brightness label must not shift slider track");
        assert_eq!(spots_empty_gal.iter().filter(|s| matches!(s.act, Act::Device(C::Idle(_)))).count(), 5);
        assert_eq!(spots_empty_gal.iter().filter(|s| matches!(s.act, Act::Device(C::Gallery(_)))).count(), 0);

        st.display = Some(DisplayState { mode: 2, gallery: Some(0b10_0000_0001), ..sample_display() });
        let Measured { spots: spots_gal, .. } = measure_and_paint(&gfx, &st, 1.0)?;
        let slots: Vec<_> = spots_gal.iter().filter_map(|s| if let Act::Device(C::Gallery(i)) = s.act { Some(i) } else { None }).collect();
        assert_eq!(slots, vec![0, 9]);

        // 4. Data edge cases: CPU load without temp, GPU missing, valid zeros vs None, AI priority (attention > running > idle > missing)
        st.cpu.clear();
        st.stats.mem_used = 0;
        st.stats.mem_total = 32 * 1024 * 1024 * 1024;
        st.stats.hardware = Some(monolith_bridge::Hardware { cpu: Some(0.0), cpu_temp: Some(0.0), gpu: None, gpu_temp: None, ..Default::default() });
        st.stats.activity = None;
        assert_eq!(overview_readings(&st), [("0%".into(), "0 °C".into()), ("—".into(), "—".into()), ("0%".into(), "0.0 GiB".into()), ("—".into(), "—".into())]);

        st.stats.activity = Some(monolith_bridge::Activity { active: 0, seconds: 0, attention: false, tokens: Some(0) });
        assert_eq!(overview_readings(&st)[3], ("0".into(), "空闲".into()));
        st.stats.activity = Some(monolith_bridge::Activity { active: 2, seconds: 30, attention: false, tokens: Some(0) });
        assert_eq!(overview_readings(&st)[3], ("2".into(), "运行中".into()));
        st.stats.activity = Some(monolith_bridge::Activity { active: 2, seconds: 30, attention: true, tokens: Some(0) });
        assert_eq!(overview_readings(&st)[3], ("2".into(), "需要处理".into()));

        st.scene = Some(monolith_bridge::SceneInfo { profile: 1, hold: 30, remaining: 65, pinned: true, pixel: true, ..Default::default() });
        let panel = measure_and_paint(&gfx, &st, 1.0)?;
        for action in [C::Pin(0), C::Night(true), C::Profile(2), C::Hold(600), C::PixelStyle(2)] {
            assert!(panel.spots.iter().any(|s| matches!(s.act,Act::Device(a) if a==action)), "missing {action:?}");
        }
        if let Ok(dir) = std::env::var("MONOLITH_EXPORT_DISPLAY") {
            export_display_previews(std::path::Path::new(&dir), &gfx)?;
        }
        Ok(())
    }

    fn export_display_previews(dir: &std::path::Path, gfx: &smooth_compose::Gfx) -> windows::core::Result<()> {
        std::fs::create_dir_all(dir).expect("create display preview directory");
        let ctx = Ctx { apps: 8, monitor: 1, w: 1920., h: 1080. };
        let base_display = DisplayState {
            gallery: Some(0b10_0000_0101),
            connected: true,
            auto: true,
            light: false,
            rotated: false,
            mode: 0,
            face: 0,
            brightness: 75,
            cpu_limit: 82,
            gpu_limit: 85,
            accent: 0x38bdf8,
            idle: 60,
            applied: true,
            demo: false,
        };
        let cases = [
            ("dark-connected.png", Locale::Zh, true, true, Some(base_display)),
            ("dark-scenes.png", Locale::Zh, true, true, Some(base_display)),
            ("dark-tasks.png", Locale::Zh, true, true, Some(DisplayState { mode: 3, ..base_display })),
            ("light-awaiting.png", Locale::Zh, false, true, Some(DisplayState { light: true, mode: 3, applied: false, ..base_display })),
            ("usb-disconnected.png", Locale::Zh, true, true, Some(DisplayState { connected: false, applied: false, gallery: None, ..base_display })),
            ("no-service.png", Locale::Zh, true, false, None),
            ("dark-gallery.png", Locale::Zh, true, true, Some(DisplayState { mode: 2, ..base_display })),
            ("en-dark-connected.png", Locale::En, true, true, Some(base_display)),
        ];
        for (name, locale, dark, agent_present, disp) in cases {
            let look = smooth_platform::util::SystemLook { dark, transparency: true, animations: true, h24: true, locale, accent: None };
            let mut st = State::new(Default::default(), look);
            smooth_core::i18n::set_locale(locale);
            st.agent_present = agent_present;
            st.allow_display_sync = true;
            st.display = disp;
            st.scene = disp.map(|_| monolith_bridge::SceneInfo { hold: 30, profile: 1, night: true, pixel: true, ..Default::default() });
            st.cpu.push_back(0.28);
            st.stats.cpu = 0.28;
            st.stats.mem_used = 17_609_365_914;
            st.stats.mem_total = 34_359_738_368;
            st.stats.hardware = Some(monolith_bridge::Hardware { cpu: Some(28.0), cpu_temp: Some(54.0), gpu: Some(19.0), gpu_temp: Some(46.0), ..Default::default() });
            st.stats.activity = agent_present.then_some(monolith_bridge::Activity {
                active: if disp.is_some_and(|d| d.mode == 3) { 1 } else { 0 },
                seconds: 85,
                attention: disp.is_some_and(|d| d.mode == 3 && !d.applied),
                tokens: Some(142_000),
            });
            if disp.is_some_and(|d| d.mode == 3) {
                st.stats.tasks = Some(monolith_bridge::Tasks { phase: monolith_bridge::TaskPhase::Approval, codex: 1, ..Default::default() });
            }
            if name == "dark-tasks.png" {
                use crate::views::widgets;
                use smooth_core::{
                    agents::{Agent, Phase},
                    config::{Agents, Count},
                    usage::{Plan, Window},
                };
                st.cfg.alerts.agents = Agents::All;
                st.cfg.ai.count = Count::Left;
                st.stats.activity.as_mut().unwrap().active = 2;
                st.stats.activity.as_mut().unwrap().attention = true;
                st.stats.tasks.as_mut().unwrap().gemini = 1;
                st.stats.tasks.as_mut().unwrap().exhausted = 8;
                st.agents = Some(
                    [(Phase::Working, "检查硬件采样"), (Phase::Approval, "运行发布测试")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, (phase, title))| Agent { id: i.to_string(), title: title.into(), project: "Monolith".into(), run: String::new(), phase })
                        .collect(),
                );
                let now = crate::views::bar::utc(&st);
                st.accounts = ["Codex", "Gemini"]
                    .into_iter()
                    .enumerate()
                    .map(|(i, n)| Plan {
                        maker: n.into(),
                        name: n.into(),
                        id: n.into(),
                        seen: now,
                        windows: vec![Window { label: String::new(), used: if i == 1 { 100. } else { 32. }, length: if i == 1 { 604800 } else { 18000 }, resets_at: now + 3800 }],
                        ..Default::default()
                    })
                    .collect();
                let what = What::Widget(Island::Ai);
                let (w, h) = widgets::size(&st, ctx, &what);
                let px = gfx.offscreen(w as u32, h as u32, 1., |p| {
                    p.fill(p.area(), 22., st.pal.solid);
                    let mut ui = Ui::new(p, &st, ctx);
                    widgets::draw(&mut ui, &what);
                    let (area, total) = ui.out.body.unwrap();
                    p.clip(area);
                    p.inner(rect(area.x, area.y, area.w, total), |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        widgets::body(&mut ui, &what);
                        assert!(matches!(&ui.out.spots[0].act,Act::Agent(id) if id=="1"));
                    });
                    p.unclip();
                })?;
                smooth_platform::image::save_png(&dir.join(name), &smooth_platform::image::Pixels { w: w as u32, h: h as u32, bgra: px })?;
                continue;
            }
            let px = gfx.offscreen(W as u32, H as u32, 1.0, |p| {
                let whole = p.area();
                p.fill(whole, 22.0, st.pal.solid);
                p.fill_gradient(whole, 22.0, &[(0.0, st.pal.tint.0), (1.0, st.pal.tint.1)], false);
                p.stroke(whole, 22.0, 1.0, st.pal.rim);
                let mut ui = Ui::new(p, &st, ctx);
                super::super::draw(&mut ui, Page::Display);
                let body = ui.out.body;
                if let Some((area, total)) = body {
                    p.clip(area);
                    p.inner(rect(area.x, area.y - if name == "dark-scenes.png" { 350. } else { 0. }, area.w, total.max(area.h)), |p| {
                        let mut ui = Ui::new(p, &st, ctx);
                        super::super::body(&mut ui, Page::Display);
                    });
                    p.unclip();
                }
            })?;
            smooth_platform::image::save_png(&dir.join(name), &smooth_platform::image::Pixels { w: W as u32, h: H as u32, bgra: px })?;
        }
        Ok(())
    }
}
