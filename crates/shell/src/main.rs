#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod acts;
mod app;
mod capture;
mod clips;
mod drop;
mod guard;
mod icons;
mod input;
mod install;
mod jobs;
mod layout;
mod media_host;
mod ocr;
mod overlay;
mod pick;
mod search;
mod state;
mod surface;
mod take;
mod ui;
mod views;
mod win;

use smooth_platform::{taskbar, util};
use std::time::{Duration, Instant};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::UI::HiDpi::*;

const HELP: &str = "Monolith [option]
  --display     open the glass display controls
  --agent       run the independent display agent
  --check-ai    read local AI activity without starting the desktop or the agent
  --desktop     run the desktop alone
  (nothing)     start, or open the settings of the running copy
  --try         start beside the Windows taskbar: nothing is hidden, no keys are taken
  --quit        end the running copy (add --try for the isolated trial)
  --restore     bring the Windows taskbar back
  --install     copy to your programs, with a shortcut
  --uninstall   remove that copy
  --version";

/// How long to wait for Explorer where there is nothing else to do.
const PATIENCE: Duration = Duration::from_secs(2);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map_or("", |s| s.as_str());
    let first = arg(0);
    if first == "--media-worker" {
        media_host::run();
        return;
    }
    // Elevated collection, USB and the desktop are different process roles even in one file.
    if matches!(first, "--agent" | "--check-ai" | "--collector-worker" | "--autostart" | "--collector-parent" | "--studio" | "--relaunch" | "--handoff-from")
        || std::env::current_exe().ok().and_then(|p| p.file_stem().map(|s| s.eq_ignore_ascii_case("case-subscreen-agent"))).unwrap_or(false)
    {
        case_subscreen_agent::run();
        return;
    }
    let has = |flag: &str| args.iter().any(|s| s == flag);
    let trial = has("--try");
    if trial && std::env::var_os("SMOOTH_HOME").is_none() {
        let root = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        // Before any UI, service or helper threads start.
        std::env::set_var("SMOOTH_HOME", root.join("Monolith").join("Trial"));
    }
    if matches!(first, "--help" | "-h" | "/?" | "--version") {
        // A program without a console can still write to the one it was started from.
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    let end = |r: windows::core::Result<()>| {
        if let Err(e) = r {
            install::failed(&e);
            std::process::exit(1);
        }
    };
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    smooth_core::i18n::set_locale(util::system_look().locale);
    match first {
        "" | "--try" | "--desktop" | "--display" | "--quit" => {
            if has("--quit") {
                if let Some(pid) = win::call(win::Call::Quit) {
                    guard::ended(pid, Duration::from_secs(10));
                }
            } else {
                run(trial, has("--desktop"), has("--display"));
            }
        }
        "--guard" => guard::detach(arg(1).parse().unwrap_or(0)),
        "--watch" => guard::watch(arg(1).parse().unwrap_or(0)),
        "--restore" => taskbar::restore(),
        "--install" => end(install::install()),
        "--uninstall" => end(install::uninstall()),
        "--claude-statusline" => install::claude_line(),
        "--version" => println!("{} {}", smooth_core::APP, env!("CARGO_PKG_VERSION")),
        "--help" | "-h" | "/?" => println!("{HELP}"),
        other => {
            eprintln!("unknown option: {other}\n{HELP}");
            std::process::exit(2);
        }
    }
}

pub fn start_agent() -> std::io::Result<()> {
    if monolith_bridge::agent_running() {
        return Ok(());
    }
    std::process::Command::new(std::env::current_exe()?).args(["--agent", "--companion", &std::process::id().to_string()]).spawn().map(|_| ())
}

fn run(trial: bool, desktop_only: bool, display: bool) {
    if case_subscreen_agent::elevated() {
        install::failed(&windows::core::Error::new(windows::Win32::Foundation::E_ACCESSDENIED, smooth_core::i18n::tr("Start Monolith without administrator privileges.")));
        std::process::exit(1);
    }
    let since = Instant::now();
    while !guard::alone() {
        if win::legacy_running() {
            install::legacy_notice();
            return;
        }
        // The other copy may be about to end. Then this one takes its place.
        match win::call(if display { win::Call::Display } else { win::Call::Show }) {
            Some(pid) if !guard::ended(pid, Duration::from_millis(1500)) => return,
            _ if since.elapsed() > Duration::from_secs(5) => return,
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let var = |k: &str| std::env::var(k).ok();
    let screens = var("SMOOTH_SCREEN").map_or(0, |s| s.split(',').filter_map(|n| n.trim().parse::<u32>().ok()).filter(|n| *n < 32).fold(0, |bits, n| bits | 1 << n));
    let how = app::Run { trial, desktop_only, display, hands_off: var("SMOOTH_TEST").is_some(), screens };
    if !trial {
        // A copy that did not end properly may have left the taskbar hidden.
        taskbar::give_back(PATIENCE);
        guard::start();
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let text = format!("{} {}\n{p}\n{}\n", smooth_core::APP, env!("CARGO_PKG_VERSION"), std::backtrace::Backtrace::force_capture());
        let _ = std::fs::write(util::data_dir().join("crash.txt"), text);
        before(p);
    }));
    match std::panic::catch_unwind(|| app::start(how)) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => {
            if !trial {
                taskbar::give_back(PATIENCE);
            }
            install::failed(&e);
            std::process::exit(1);
        }
        Err(_) => {
            if !trial {
                taskbar::give_back(PATIENCE);
            }
            std::process::exit(guard::PANIC as i32);
        }
    }
}

/// Each offscreen test runs on a thread that needs its own dispatcher queue.
#[cfg(test)]
fn test_gfx() -> windows::core::Result<std::rc::Rc<smooth_compose::Gfx>> {
    use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
    thread_local! {
        static QUEUE: std::cell::OnceCell<()> = const { std::cell::OnceCell::new() };
    }
    QUEUE.with(|queue| {
        queue.get_or_init(|| unsafe {
            let opts = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
            if let Ok(c) = CreateDispatcherQueueController(opts) {
                let _ = std::mem::ManuallyDrop::new(c);
            }
        });
    });
    smooth_compose::Gfx::new()
}
