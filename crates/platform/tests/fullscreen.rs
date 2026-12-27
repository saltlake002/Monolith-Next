//! Exercise the real window styles on a private desktop. Never switch the
//! user's input desktop. A separate process is needed for the own-PID guard.
use smooth_platform::wins::fullscreen;
use std::{
    process::Command,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{System::StationsAndDesktops::*, UI::WindowsAndMessaging::*};

#[test]
fn fullscreen_on_private_desktop() {
    let remote = std::env::var("MONOLITH_WINDOW_TEST").ok();
    let label = remote.clone().unwrap_or_else(|| format!("MonolithWindowTest-{}", std::process::id()));
    let wide: Vec<u16> = label.encode_utf16().chain([0]).collect();
    let rights = DESKTOP_CREATEWINDOW | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS;
    unsafe {
        let desktop = if remote.is_some() { OpenDesktopW(wide.as_ptr(), 0, 0, rights) } else { CreateDesktopW(wide.as_ptr(), null(), null(), 0, rights, null()) };
        assert!(!desktop.is_null(), "{}", std::io::Error::last_os_error());
        let handle = desktop as usize;
        let result = std::thread::spawn(move || {
            assert_ne!(SetThreadDesktop(handle as HDESK), 0);
            let names = [windows_sys::w!("Game"), windows_sys::w!("Windowed"), windows_sys::w!("Overlay")];
            let class = windows_sys::w!("STATIC");
            if remote.is_some() {
                for (n, name) in names.into_iter().enumerate() {
                    let h = FindWindowW(class, name);
                    assert!(!h.is_null());
                    assert_eq!(fullscreen(h as isize).is_some(), n == 0, "fixture {n}");
                }
                return;
            }
            let w = GetSystemMetrics(SM_CXSCREEN);
            let h = GetSystemMetrics(SM_CYSCREEN);
            assert!(w > 0 && h > 0);
            for (n, name) in names.into_iter().enumerate() {
                let ex = if n == 2 { WS_EX_NOACTIVATE } else { 0 };
                let width = if n == 1 { w / 2 } else { w };
                let window = CreateWindowExW(ex, class, name, WS_POPUP | WS_VISIBLE, 0, 0, width, h, null_mut(), null_mut(), null_mut(), null());
                assert!(!window.is_null());
                assert!(fullscreen(window as isize).is_none());
            }
            let child = Command::new(std::env::current_exe().unwrap()).env("MONOLITH_WINDOW_TEST", label).args(["--exact", "fullscreen_on_private_desktop"]).status().unwrap();
            assert!(child.success());
        })
        .join();
        CloseDesktop(desktop);
        result.unwrap();
    }
}
