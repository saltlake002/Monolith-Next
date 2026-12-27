//! The Agent owns device settings. The glass panel reads its latest state and
//! posts only fixed, range-checked choices to the interactive tray window.
use super::Mapping;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
const LINK: &str = r"Local\Monolith.v2.display";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayState {
    pub gallery: Option<u16>,
    pub connected: bool,
    pub auto: bool,
    pub light: bool,
    pub rotated: bool,
    pub mode: u8,
    pub face: u8,
    pub brightness: u8,
    pub cpu_limit: u8,
    pub gpu_limit: u8,
    pub accent: u32,
    pub idle: u16,
    pub applied: bool,
    pub demo: bool,
}
pub struct DisplayFeed(Mapping<10>);
impl DisplayFeed {
    pub fn start() -> Option<Self> {
        Mapping::open(LINK, true).map(Self)
    }
    pub fn publish(&self, s: DisplayState) {
        let flags = [s.connected, s.auto, s.light, s.rotated, s.applied, s.demo].into_iter().enumerate().fold(0, |bits, (i, on)| bits | ((on as u64) << i));
        self.0.write([
            flags,
            s.mode.into(),
            s.face.into(),
            s.brightness.into(),
            s.cpu_limit.into(),
            s.gpu_limit.into(),
            s.accent.into(),
            s.idle.into(),
            s.gallery.unwrap_or(u16::MAX).into(),
            std::process::id().into(),
        ]);
    }
}
impl DisplayState {
    pub fn with_publisher() -> Option<(Self, u32)> {
        let [flags, m, f, b, c, g, a, i, mask, pid] = Mapping::latest(LINK, 3500)?;
        if flags > 63 || m > 4 || f > 3 || !(15..=100).contains(&b) || !(60..=100).contains(&c) || !(60..=100).contains(&g) || a > 0xffffff || !(30..=3600).contains(&i) {
            return None;
        }
        Some((
            Self {
                gallery: (mask < 1024).then_some(mask as u16),
                connected: flags & 1 != 0,
                auto: flags & 2 != 0,
                light: flags & 4 != 0,
                rotated: flags & 8 != 0,
                applied: flags & 16 != 0,
                demo: flags & 32 != 0,
                mode: m as u8,
                face: f as u8,
                brightness: b as u8,
                cpu_limit: c as u8,
                gpu_limit: g as u8,
                accent: a as u32,
                idle: i as u16,
            },
            pid.try_into().ok()?,
        ))
    }
    pub fn latest() -> Option<Self> {
        Self::with_publisher().map(|(s, _)| s)
    }
}
pub fn display_message() -> u32 {
    use std::sync::OnceLock;
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::w!("Monolith.v2.DisplayChoice")) })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Mode(u8),
    Face(u8),
    Brightness(u8),
    Auto(bool),
    Light(bool),
    Rotate(bool),
    Accent(u32),
    CpuLimit(u8),
    GpuLimit(u8),
    Idle(u16),
    Rescan,
    Gallery(u8),
    Ack,
    ReadGallery,
    Profile(u8),
    Hold(u16),
    Pin(u16),
    Night(bool),
    PixelToggle,
    PixelStyle(u8),
    PixelHide(bool),
    RefreshAi,
    Appearance { light: bool, accent: u32 },
}
impl Choice {
    fn words(self) -> (usize, isize) {
        match self {
            Self::Mode(n) => (1, n as _),
            Self::Face(n) => (2, n as _),
            Self::Brightness(n) => (3, n as _),
            Self::Auto(n) => (4, n as _),
            Self::Light(n) => (5, n as _),
            Self::Rotate(n) => (6, n as _),
            Self::Accent(n) => (7, n as _),
            Self::CpuLimit(n) => (8, n as _),
            Self::GpuLimit(n) => (9, n as _),
            Self::Idle(n) => (10, n as _),
            Self::Rescan => (11, 0),
            Self::Gallery(n) => (12, n as _),
            Self::Ack => (13, 0),
            Self::ReadGallery => (14, 0),
            Self::Profile(v) => (16, v as _),
            Self::Hold(v) => (17, v as _),
            Self::Pin(v) => (18, v as _),
            Self::Night(v) => (19, v as _),
            Self::PixelToggle => (20, 0),
            Self::PixelStyle(v) => (21, v as _),
            Self::PixelHide(v) => (22, v as _),
            Self::RefreshAi => (23, 0),
            Self::Appearance { light, accent } => (15, (accent as isize) | ((light as isize) << 24)),
        }
    }
    pub fn decode(key: usize, n: isize) -> Option<Self> {
        Some(match (key, n) {
            (1, 0..=4) => Self::Mode(n as _),
            (2, 0..=3) => Self::Face(n as _),
            (3, 15..=100) => Self::Brightness(n as _),
            (4, 0..=1) => Self::Auto(n == 1),
            (5, 0..=1) => Self::Light(n == 1),
            (6, 0..=1) => Self::Rotate(n == 1),
            (7, 0..=0xffffff) => Self::Accent(n as _),
            (8, 60..=100) => Self::CpuLimit(n as _),
            (9, 60..=100) => Self::GpuLimit(n as _),
            (10, 30..=3600) => Self::Idle(n as _),
            (11, 0) => Self::Rescan,
            (12, 0..=9) => Self::Gallery(n as _),
            (13, 0) => Self::Ack,
            (14, 0) => Self::ReadGallery,
            (16, 0..=2) => Self::Profile(n as _),
            (17, 8 | 30 | 120 | 600) => Self::Hold(n as _),
            (18, 0 | 5 | 15 | 60) => Self::Pin(n as _),
            (19, 0..=1) => Self::Night(n == 1),
            (20, 0) => Self::PixelToggle,
            (21, 0..=2) => Self::PixelStyle(n as _),
            (22, 0..=1) => Self::PixelHide(n == 1),
            (23, 0) => Self::RefreshAi,
            (15, 0..=0x1ffffff) => Self::Appearance { light: n >> 24 != 0, accent: n as u32 & 0xffffff },
            _ => return None,
        })
    }
    pub fn send(self) -> bool {
        let (key, value) = self.words();
        if Self::decode(key, value) != Some(self) {
            return false;
        }
        let Some((_, expected)) = DisplayState::with_publisher() else { return false };
        let class = super::tray_class();
        unsafe {
            let h = FindWindowW(class.as_ptr(), std::ptr::null());
            let mut pid = 0;
            let msg = display_message();
            !h.is_null() && msg != 0 && GetWindowThreadProcessId(h, &mut pid) != 0 && pid == expected && PostMessageW(h, msg, key, value) != 0
        }
    }
}

/// An Agent tray click goes to the desktop when the replacement bar owns this session.
pub fn show_display_message() -> u32 {
    use std::sync::OnceLock;
    static MSG: OnceLock<u32> = OnceLock::new();
    *MSG.get_or_init(|| unsafe { RegisterWindowMessageW(windows_sys::w!("Monolith.v2.ShowDisplay")) })
}
pub fn show_display() -> bool {
    let Some(owner) = super::BarLease::owner() else { return false };
    let msg = show_display_message();
    if msg == 0 {
        return false;
    }
    unsafe {
        let mut h = std::ptr::null_mut();
        loop {
            h = FindWindowExW(std::ptr::null_mut(), h, windows_sys::w!("MonolithShellHost"), std::ptr::null());
            if h.is_null() {
                return false;
            }
            let mut pid = 0;
            if GetWindowThreadProcessId(h, &mut pid) != 0 && pid == owner {
                AllowSetForegroundWindow(pid);
                return PostMessageW(h, msg, 0, 0) != 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_malformed_messages_before_narrowing() {
        for (k, min, max) in [
            (1, 0, 4),
            (2, 0, 3),
            (3, 15, 100),
            (4, 0, 1),
            (5, 0, 1),
            (6, 0, 1),
            (7, 0, 0xffffff),
            (8, 60, 100),
            (9, 60, 100),
            (10, 30, 3600),
            (11, 0, 0),
            (12, 0, 9),
            (13, 0, 0),
            (14, 0, 0),
            (15, 0, 0x1ffffff),
            (16, 0, 2),
            (17, 8, 600),
            (18, 0, 60),
            (19, 0, 1),
            (20, 0, 0),
            (21, 0, 2),
            (22, 0, 1),
            (23, 0, 0),
        ] {
            for n in [min, max] {
                assert_eq!(Choice::decode(k, n).unwrap().words(), (k, n));
            }
            for n in [min - 1, max + 1, isize::MAX] {
                assert!(Choice::decode(k, n).is_none());
            }
        }
        assert!(Choice::decode(24, 0).is_none());
        assert!(Choice::decode(17, 10).is_none());
        assert!(Choice::decode(18, 30).is_none());
    }
    #[test]
    fn mirror_drops_invalid_or_disconnected_publishers() {
        let choice = Choice::Appearance { light: true, accent: 0x38bdf8 };
        if std::env::var_os("MONOLITH_TEST_PARENT").is_some() {
            assert!(!Choice::Brightness(0).send());
            assert!(choice.send());
            return;
        }
        let feed = DisplayFeed::start().unwrap();
        let mut d = DisplayState {
            gallery: Some(5),
            connected: true,
            auto: true,
            light: false,
            rotated: false,
            mode: 4,
            face: 3,
            brightness: 65,
            cpu_limit: 72,
            gpu_limit: 80,
            accent: 0xff1234,
            idle: 300,
            applied: true,
            demo: false,
        };
        feed.publish(d);
        assert_eq!(DisplayState::latest(), Some(d));
        assert!(!choice.send());
        // A private, invisible receiver verifies the real cross-process Windows
        // message path without targeting an installed Agent or opening a port.
        unsafe {
            let class = super::super::tray_class();
            let instance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.hInstance = instance;
            wc.lpszClassName = class.as_ptr();
            wc.lpfnWndProc = Some(DefWindowProcW);
            assert_ne!(RegisterClassW(&wc), 0);
            let h = CreateWindowExW(0, class.as_ptr(), std::ptr::null(), WS_POPUP, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
            assert!(!h.is_null());
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "display::tests::mirror_drops_invalid_or_disconnected_publishers"])
                .env("MONOLITH_TEST_PARENT", std::process::id().to_string())
                .status()
                .unwrap();
            assert!(status.success());
            let mut m: MSG = std::mem::zeroed();
            let id = display_message();
            assert_ne!(PeekMessageW(&mut m, h, id, id, PM_REMOVE), 0);
            assert_eq!(Choice::decode(m.wParam, m.lParam), Some(choice));
            assert_eq!(PeekMessageW(&mut m, h, id, id, PM_REMOVE), 0);
            DestroyWindow(h);
            UnregisterClassW(class.as_ptr(), instance);
        }
        d.brightness = 0;
        feed.publish(d);
        assert_eq!(DisplayState::latest(), None);
        drop(feed);
        assert!(DisplayState::latest().is_none());
    }
}
