mod ai_monitor;
mod amd_adl;
mod amd_pawnio;
mod application;
mod audio_engine;
mod collector;
mod d2d_loader;
mod etw_fps;
mod gallery_upload;
mod metrics;
#[cfg(feature = "nvidia")]
mod nvml;
mod preferences;
mod serial_link;
mod studio_window;
mod sys_info;
mod taskbar_pixel;
mod tray;
mod ui_threads;
mod windows_process;

use amd_adl::AmdAdlReader;
use amd_pawnio::AmdPawnIoReader;
use application::{ControlCmd, SharedState};
use etw_fps::EtwFpsMonitor;
use metrics::Metrics;
#[cfg(feature = "nvidia")]
use nvml::NvmlReader;
use preferences::{format_cpu_nameplates, format_gpu_nameplates};
use serial_link::Link;
use std::env;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use studio_window::StudioHandle;
use sys_info::SysInfoReader;
use taskbar_pixel::TaskbarHandle;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
use windows_sys::Win32::System::Console::{AllocConsole, AttachConsole, ATTACH_PARENT_PROCESS};
use windows_sys::Win32::System::Threading::CreateMutexW;

struct Config {
    port: Option<String>,
    hz: f64,
    demo: bool,
    dry_run: bool,
    once: bool,
    console: bool,
    studio: bool,
    taskbar: bool,
    relaunch: bool,
    parent: Option<u32>,
    show_help: bool,
}

fn companion() -> Option<u32> {
    let mut args = env::args();
    args.find(|a| a == "--companion")?;
    args.next()?.parse().ok()
}

fn parse_args() -> Config {
    let mut cfg = Config {
        port: None,
        hz: 1.0,
        demo: false,
        dry_run: false,
        once: false,
        console: false,
        studio: false,
        taskbar: false,
        relaunch: false,
        parent: None,
        show_help: false,
    };

    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" | "-p" if i + 1 < args.len() => {
                cfg.port = Some(args[i + 1].clone());
                i += 1;
            }
            "--hz" if i + 1 < args.len() => {
                if let Ok(v) = args[i + 1].parse::<f64>() {
                    if v.is_finite() {
                        cfg.hz = v.clamp(0.2, 10.0);
                    }
                }
                i += 1;
            }
            "--demo" => cfg.demo = true,
            "--dry-run" => cfg.dry_run = true,
            "--once" => {
                cfg.dry_run = true;
                cfg.once = true;
            }
            "--console" => cfg.console = true,
            "--studio" => cfg.studio = true,
            "--taskbar" => cfg.taskbar = true,
            "--relaunch" => cfg.relaunch = true,
            "--handoff-from" if i + 1 < args.len() => {
                cfg.parent = args[i + 1].parse().ok();
                i += 1;
            }
            "--help" | "-h" => cfg.show_help = true,
            _ => {}
        }
        i += 1;
    }
    cfg
}

fn attach_cli_console(force_alloc: bool) {
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 && force_alloc {
            AllocConsole();
        }
    }
}

fn print_help() {
    println!("  --check-ai      只读检查 AI 状态，不连接设备或启动常驻服务");
    println!("Monolith Display Agent (v{})", env!("CARGO_PKG_VERSION"));
    println!("用法: Monolith.exe --agent [选项]");
    println!("  (无参数)        后台托盘模式运行（无黑框窗口，自动探测副屏 USB 端口）");
    println!("  --port COMx     手动指定副屏串口");
    println!("  --hz <1.0>      采集推送频率 Hz（默认 1.0，范围 0.2~10）");
    println!("  --demo          发送平滑模拟监控数据");
    println!("  --dry-run       仅在终端打印采集协议帧，不连接串口");
    println!("  --once          采样 2 次（校准差值后）输出 1 帧并退出");
    println!("  --console       强制开启控制台日志窗口");
    println!("  --studio        启动后直接打开 Monolith Studio 原生控制中心");
    println!("  --taskbar       强制启用 Windows 底部任务栏像素风监控条");
}

fn run_dry_run(cfg: &Config) {
    attach_cli_console(cfg.console);
    let start = Instant::now();
    let mut engine =
        (!cfg.demo).then(|| collector::Client::new(true, Duration::from_secs_f64(1.0 / cfg.hz)));
    let mut sample = || {
        engine
            .as_mut()
            .map(|e| e.sample())
            .unwrap_or_else(|| Metrics::demo(start.elapsed().as_secs_f32()))
    };
    println!(
        "[Monolith] 权限: {}",
        if sys_info::is_elevated() {
            "管理员"
        } else {
            "普通用户"
        }
    );

    let interval = Duration::from_secs_f64(1.0 / cfg.hz);
    // Warm up delta counters (CPU usage, RAPL energy, APERF/MPERF)
    let _ = sample();
    thread::sleep(Duration::from_millis(if cfg.demo { 0 } else { 1200 }));

    let count = if cfg.once { 1 } else { usize::MAX };
    for _ in 0..count {
        let m = sample();
        println!(
            "CPU {:4.1}% | {:4.1}C | {:4.0}MHz | {:5.1}W || GPU {:4.1}% | {:4.1}C | {:4.0}MHz | {:5.1}W | VRAM {:.2}/{:.0}G || RAM {:.1}/{:.0}G || FPS {:.0}/{:.0}",
m.reading(metrics::CPU_USAGE,m.cpu_usage),
            m.reading(metrics::CPU_TEMP,m.cpu_temp),
            m.reading(metrics::CPU_CLOCK_MHZ,m.cpu_clock_mhz),
            m.reading(metrics::CPU_POWER_W,m.cpu_power_w),
            m.reading(metrics::GPU_USAGE,m.gpu_usage),
            m.reading(metrics::GPU_TEMP,m.gpu_temp),
            m.reading(metrics::GPU_CLOCK_MHZ,m.gpu_clock_mhz),
            m.reading(metrics::GPU_POWER_W,m.gpu_power_w),
            m.reading(metrics::VRAM_USED_GB,m.vram_used_gb),
            m.reading(metrics::VRAM_TOTAL_GB,m.vram_total_gb),
            m.reading(metrics::RAM_USED_GB,m.ram_used_gb),
            m.reading(metrics::RAM_TOTAL_GB,m.ram_total_gb),
            m.reading(metrics::FPS,m.fps),
            m.reading(metrics::FPS_1P_LOW,m.fps_1p_low)
        );
        println!("FRAME: {}", m.summary());
        if cfg.once {
            break;
        }
        thread::sleep(interval);
    }
}

fn acquire_single_instance_mutex(
    wait_for_handoff: bool,
) -> Option<windows_sys::Win32::Foundation::HANDLE> {
    let name: Vec<u16> = "Local\\CaseSubscreenAgentRustSingleton\0"
        .encode_utf16()
        .collect();
    let max_tries = if wait_for_handoff { 100 } else { 1 };
    for attempt in 0..max_tries {
        unsafe {
            let h = CreateMutexW(ptr::null(), 0, name.as_ptr());
            if h.is_null() {
                return None;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(h);
                if attempt + 1 < max_tries {
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                return None;
            }
            return Some(h);
        }
    }
    None
}

fn install_panic_logger() {
    std::panic::set_hook(Box::new(|info| {
        let Some(base) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let mut dir = std::path::PathBuf::from(base);
        dir.push("CaseSubscreen");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("crash.log");
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!("[unix={}] PANIC at {}: {}\n", ts, loc, msg);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = std::fs::write(&path, line.as_bytes());
        } else {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
    }));
}

/// The desktop cannot race the scheduled broker for the Agent singleton.
/// Only query Task Scheduler when the protected install is present.
pub fn scheduled_agent() -> bool {
    program_files().is_some_and(|p| p.join("Monolith").join("Monolith.exe").is_file())
        && studio_window::check_autostart_enabled()
}

/// Share the sampler's game directories and launcher exclusions with the
/// desktop. Only the desktop applies Windows Game Bar and user overrides.
pub fn tracked_game(path: &str) -> bool {
    etw_fps::is_tracked_game_exe_path(path, &preferences::AgentPrefs::load().game_dirs)
}

pub fn elevated() -> bool {
    sys_info::is_elevated()
}

pub fn run() {
    install_panic_logger();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    if std::env::args().nth(1).as_deref() == Some("--collector-worker") {
        collector::serve();
        return;
    }
    if std::env::args().skip(1).any(|a| a == "--check-ai") {
        attach_cli_console(false);
        if !ai_monitor::diagnose() {
            std::process::exit(1);
        }
        return;
    }
    let cfg = parse_args();
    if cfg.show_help {
        attach_cli_console(false);
        print_help();
        return;
    }

    if cfg.dry_run {
        run_dry_run(&cfg);
        return;
    }

    if cfg.console {
        attach_cli_console(true);
    }

    if let Some(parent) = cfg.parent {
        if !windows_process::wait_for_parent(parent) {
            return;
        }
    }
    if sys_info::is_elevated() {
        if let Err(e) = collector::broker::run() {
            // A modal dialog would block Task Scheduler's restart-on-failure policy.
            if env::args().nth(1).as_deref() != Some("--autostart") {
                windows_process::notice(&format!("无法启动普通权限桌面进程。{e}"));
            }
            std::process::exit(1);
        }
        return;
    }
    let Some(singleton_mutex) = acquire_single_instance_mutex(cfg.relaunch) else {
        if !cfg.relaunch && companion().is_none() {
            tray::notify_existing_open_studio();
        }
        return;
    };

    let init_prefs = preferences::AgentPrefs::load();
    let init_auto_pilot = init_prefs.auto_pilot;
    let init_idle_sec = init_prefs.idle_timeout_sec;
    let init_brightness = init_prefs.brightness;
    let state = Arc::new(Mutex::new(SharedState {
        demo_mode: cfg.demo,
        sample_hz: cfg.hz,
        device_mode: init_prefs.mode.min(4),
        active_face: init_prefs.active_face.min(3),
        brightness: init_brightness,
        accent_rgb: init_prefs.accent_rgb,
        cpu_alert_c: init_prefs.cpu_alert_c,
        gpu_alert_c: init_prefs.gpu_alert_c,
        light_theme: init_prefs.light_theme,
        rot180: init_prefs.rot180,
        idle_timeout_sec: init_idle_sec,
        auto_pilot: init_auto_pilot,
        auto_pilot_scene: Arc::from(if init_auto_pilot { "ARMED" } else { "MANUAL" }),
        ..Default::default()
    }));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<ControlCmd>();

    // Native Win32 per-pixel transparent pixel-art Windows 11 taskbar strip
    let taskbar = TaskbarHandle::spawn(
        Arc::clone(&state),
        tx.clone(),
        Arc::clone(&stop_flag),
        cfg.taskbar,
    );

    // On-demand native Direct2D Monolith Studio control center (0 resources when closed)
    let studio = StudioHandle::new(Arc::clone(&state), tx.clone());
    if cfg.studio {
        studio.open_or_focus();
    }

    let worker_state = Arc::clone(&state);
    let worker_stop = Arc::clone(&stop_flag);
    let worker_studio = studio.clone();
    let worker_taskbar = taskbar.clone();
    let worker_tx = tx.clone();
    let explicit_port = cfg.port.clone();
    let sample_interval = Duration::from_secs_f64(1.0 / cfg.hz);
    let worker = thread::spawn(move || {
        // A panic in this worker must not leave a live tray with a dead Agent.
        struct CloseOnPanic(Arc<AtomicBool>);
        impl Drop for CloseOnPanic {
            fn drop(&mut self) {
                if thread::panicking() {
                    self.0.store(true, Ordering::Release);
                    tray::request_tray_quit();
                }
            }
        }
        let _guard = CloseOnPanic(worker_stop.clone());
        // An auto-started companion follows its own desktop, never an existing standalone Agent.
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        let owner = companion().map(|pid| {
            windows_process::Handle(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })
        });
        let link = Link::start(
            explicit_port,
            worker_state.clone(),
            worker_stop.clone(),
            Some(worker_tx.clone()),
        );
        let audio_engine = audio_engine::AudioEngine::start(
            worker_state.clone(),
            link.sender(),
            worker_stop.clone(),
        );
        let ai_monitor =
            ai_monitor::start(link.sender(), worker_stop.clone(), worker_state.clone());
        let mut idle_sec = init_idle_sec;
        let mut director =
            monolith_core::Director::new(init_prefs.mode, init_prefs.active_face, init_auto_pilot);
        director.profile = init_prefs.scene_profile;
        director.hold = init_prefs.manual_hold.into();
        director.night_enabled = init_prefs.night_dim;
        let scene_feed = monolith_bridge::SceneFeed::start();
        use monolith_core::Event;

        let mut demo = cfg.demo;
        let mut session_locked = false;
        let start = Instant::now();
        let mut next = start;
        let mut check_desktop = start;
        let display = monolith_bridge::DisplayFeed::start();
        let feed = monolith_bridge::HardwareFeed::start();
        let mut engine: Option<collector::AsyncClient> = None;
        while !worker_stop.load(Ordering::Acquire) {
            if owner.as_ref().is_some_and(|h| {
                h.0.is_null()
                    || unsafe { WaitForSingleObject(h.0, 0) }
                        != windows_sys::Win32::Foundation::WAIT_TIMEOUT
            }) {
                worker_stop.store(true, Ordering::Release);
                tray::request_tray_quit();
                break;
            }
            let active_interval = if session_locked {
                sample_interval.max(Duration::from_secs(5))
            } else {
                sample_interval
            };
            if Instant::now() >= next {
                let sampled_at = Instant::now();
                let m = if demo {
                    Metrics::demo(start.elapsed().as_secs_f32())
                } else {
                    let e = engine.get_or_insert_with(|| {
                        collector::AsyncClient::new(sample_interval, Some(worker_tx.clone()))
                    });
                    e.sample()
                };
                let taskbar_enabled = {
                    let mut st = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                    st.metrics = m;
                    if let Some(prev) = st.sampled_at {
                        st.actual_period_ms = (sampled_at - prev).as_secs_f64() * 1000.0;
                    }
                    st.sampled_at = Some(sampled_at);
                    st.timings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .collection
                        .push(sampled_at.elapsed());
                    st.sample_count = st.sample_count.wrapping_add(1);
                    if let Some(e) = &engine {
                        e.publish_sources(&mut st);
                    } else if st.fps_source.as_ref() != "DEMO" {
                        st.fps_source = Arc::from("DEMO");
                        st.gpu_source = Arc::from("DEMO");
                        st.cpu_source = Arc::from("DEMO");
                    }
                    st.taskbar_visible
                };
                if !session_locked {
                    if taskbar_enabled {
                        worker_taskbar.notify_sample();
                    }
                }
                if let Some(feed) = &feed {
                    // Never present demo or held sensor values as live readings.
                    let fresh = if demo || session_locked {
                        0
                    } else {
                        m.fresh & m.valid
                    };
                    feed.publish(fresh, m.fields());
                }
                link.publish(sampled_at, m);

                if !session_locked {
                    let idle = query_idle_seconds() >= u32::from(idle_sec);
                    let ctx = application::context(&worker_state, m, idle);
                    application::dispatch(&mut director, Event::Sample(ctx), &worker_state, &link);
                }

                next += active_interval;
                let now = Instant::now();
                if next <= now {
                    let skipped = ((now - next).as_nanos() / active_interval.as_nanos() + 1)
                        .min(u32::MAX as u128) as u32;
                    next += active_interval * skipped;
                    let mut st = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                    st.missed_ticks = st.missed_ticks.saturating_add(skipped as u64);
                }
            }
            {
                let desktop = (Instant::now() >= check_desktop).then(|| {
                    check_desktop = Instant::now() + Duration::from_secs(1);
                    monolith_bridge::BarLease::active()
                });
                let mut st = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                let info = monolith_bridge::SceneInfo {
                    profile: director.profile,
                    hold: director.hold as u16,
                    night: director.night_enabled,
                    dim: director.desired.dim,
                    remaining: director.remaining(Instant::now()),
                    pinned: director.label == "PIN",
                    pixel: st.taskbar_visible,
                    style: st.taskbar_style,
                    hide: st.taskbar_hide_fullscreen,
                };
                st.scene = info;
                if let Some(active) = desktop {
                    st.glass_active = active;
                }
                drop(st);
                if let Some(feed) = &scene_feed {
                    feed.publish(info);
                }
            }
            if let Some(feed) = &display {
                let snapshot = worker_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .display();
                feed.publish(snapshot);
            }
            match rx.recv_timeout(
                next.saturating_duration_since(Instant::now())
                    .min(Duration::from_secs(1)),
            ) {
                Ok(ControlCmd::SetPage(f)) => {
                    application::dispatch(&mut director, Event::Face(f), &worker_state, &link)
                }
                Ok(ControlCmd::SetMode(m)) => {
                    application::dispatch(&mut director, Event::Select(m), &worker_state, &link)
                }
                Ok(ControlCmd::ReadGallery) => {
                    let mut st = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                    if st.connected_port.is_some() {
                        st.desktop_gallery_refresh = true;
                    }
                }
                Ok(ControlCmd::ShowGallerySlot(slot)) => {
                    application::dispatch(&mut director, Event::Select(2), &worker_state, &link);
                    link.show_gallery_slot(slot);
                }
                Ok(ControlCmd::Applied(t)) => application::dispatch(
                    &mut director,
                    t.map_or(Event::Disconnect, Event::Applied),
                    &worker_state,
                    &link,
                ),
                Ok(ControlCmd::DeviceStateSync {
                    face,
                    mode,
                    brightness,
                    light_theme,
                    rot180,
                }) => {
                    preferences::AgentPrefs::save_device_sync(
                        face,
                        mode,
                        brightness,
                        light_theme,
                        rot180,
                    );
                    {
                        let mut st = worker_state.lock().unwrap_or_else(|e| e.into_inner());
                        st.brightness = brightness;
                        st.light_theme = light_theme;
                        st.rot180 = rot180;
                    }
                    application::dispatch(
                        &mut director,
                        Event::Touch { mode, face },
                        &worker_state,
                        &link,
                    );
                }
                Ok(
                    cmd @ (ControlCmd::SetBrightness(_)
                    | ControlCmd::SetCpuAlert(_)
                    | ControlCmd::SetGpuAlert(_)
                    | ControlCmd::SetAccent(_)
                    | ControlCmd::SetAppearance { .. }
                    | ControlCmd::SetLightTheme(_)
                    | ControlCmd::SetRot180(_)),
                ) => {
                    application::configure(cmd, &worker_state, &link);
                    worker_taskbar.refresh();
                }
                Ok(ControlCmd::DeviceAction(act)) => {
                    if ai_monitor::is_ai_action(&act) {
                        ai_monitor.handle_action(&act);
                    } else {
                        audio_engine.send_action(act);
                    }
                }
                Ok(ControlCmd::Pin(minutes)) => {
                    application::dispatch(&mut director, Event::Pin(minutes), &worker_state, &link);
                    next = Instant::now();
                }
                Ok(cmd @ (ControlCmd::Profile(_) | ControlCmd::Hold(_) | ControlCmd::Night(_))) => {
                    let p = preferences::AgentPrefs::update(|p| match cmd {
                        ControlCmd::Profile(n) => p.scene_profile = n,
                        ControlCmd::Hold(n) => p.manual_hold = n,
                        ControlCmd::Night(on) => p.night_dim = on,
                        _ => unreachable!(),
                    });
                    director.profile = p.scene_profile;
                    director.hold = p.manual_hold.into();
                    director.night_enabled = p.night_dim;
                    next = Instant::now();
                }
                Ok(ControlCmd::SetIdle(seconds)) => {
                    idle_sec = seconds.clamp(30, 3600);
                    preferences::AgentPrefs::update(|p| p.idle_timeout_sec = idle_sec);
                    worker_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .idle_timeout_sec = idle_sec;
                    next = Instant::now();
                }
                Ok(ControlCmd::SetAutoPilot(en)) => {
                    preferences::AgentPrefs::save_auto_pilot(en);
                    application::dispatch(&mut director, Event::Enable(en), &worker_state, &link);
                    next = Instant::now();
                }
                Ok(ControlCmd::SetDemo(d)) => {
                    demo = d;
                    if demo {
                        engine = None;
                    }
                    worker_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .demo_mode = d;
                    next = Instant::now();
                }
                Ok(ControlCmd::ToggleTaskbar) => worker_taskbar.toggle_visible(),
                Ok(ControlCmd::SetTaskbarHideFullscreen(hide)) => {
                    worker_taskbar.set_hide_fullscreen(hide)
                }
                Ok(ControlCmd::SetTaskbarStyle(style)) => worker_taskbar.set_style(style),
                Ok(ControlCmd::TaskbarStateChanged) => worker_studio.notify_state_changed(),
                Ok(ControlCmd::RescanUsb) => link.rescan(true),
                Ok(ControlCmd::UsbDeviceChanged) => {
                    link.rescan(false);
                    // GPU recovery is driven by display changes or failed telemetry.
                }
                Ok(ControlCmd::RefreshInventory) => worker_studio.refresh_inventory(),
                Ok(ControlCmd::DisplayChanged) => {
                    if let Some(e) = engine.as_mut() {
                        e.display_changed();
                    }
                }
                Ok(ControlCmd::PowerResume(locked)) => {
                    session_locked = locked;
                    if !locked {
                        application::dispatch(&mut director, Event::Resume, &worker_state, &link);
                    }
                    audio_engine.set_session_locked(locked);
                    if let Some(e) = engine.as_mut() {
                        e.power_resume(locked);
                    }
                    link.set_sleep(locked);
                    // A pre-suspend serial handle can look open but no longer
                    // receive data. Re-handshake and republish after resume.
                    link.rescan(true);
                    ai_monitor.request_resync();
                    next = Instant::now();
                }
                Ok(ControlCmd::SessionLocked(locked)) => {
                    session_locked = locked;
                    if !locked {
                        application::dispatch(&mut director, Event::Resume, &worker_state, &link);
                    }
                    audio_engine.set_session_locked(locked);
                    if let Some(e) = engine.as_mut() {
                        e.set_session_locked(locked);
                    }
                    link.set_sleep(locked);
                    if !locked {
                        next = Instant::now();
                    }
                }
                Ok(ControlCmd::RefreshAi) => {
                    ai_monitor.request_resync();
                }
                Ok(ControlCmd::DeviceReady) => {
                    if !demo {
                        next = Instant::now();
                    }
                }
                Ok(ControlCmd::Gallery(req)) => link.gallery(req),
                Ok(ControlCmd::LeaseUsb(req)) => link.lease(req),
                Ok(ControlCmd::OpenStudio) => worker_studio.open_or_focus(),
                Ok(ControlCmd::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    worker_stop.store(true, Ordering::Release);
                    tray::request_tray_quit();
                    break;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    });

    tray::run_tray_loop(
        state,
        tx,
        stop_flag.clone(),
        studio.clone(),
        taskbar.clone(),
    );
    stop_flag.store(true, Ordering::Release);
    ui_threads::begin_shutdown();
    studio.quit();
    taskbar.quit();
    let failed = worker.join().is_err();
    ui_threads::join();
    preferences::flush_on_exit();

    unsafe {
        CloseHandle(singleton_mutex);
    }
    if failed {
        std::process::exit(101);
    }
}

fn query_idle_seconds() -> u32 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut lii = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        if GetLastInputInfo(&mut lii).as_bool() {
            let now = windows_sys::Win32::System::SystemInformation::GetTickCount();
            return now.wrapping_sub(lii.dwTime) / 1000;
        }
    }
    0
}

fn program_files() -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{SHGetFolderPathW, CSIDL_PROGRAM_FILES};
    let mut buffer = [0u16; 260];
    let hr = unsafe {
        SHGetFolderPathW(
            ptr::null_mut(),
            CSIDL_PROGRAM_FILES as i32,
            ptr::null_mut(),
            0,
            buffer.as_mut_ptr(),
        )
    };
    let end = buffer.iter().position(|c| *c == 0)?;
    (hr >= 0 && end > 0).then(|| std::ffi::OsString::from_wide(&buffer[..end]).into())
}

#[cfg(test)]
mod baseline;
