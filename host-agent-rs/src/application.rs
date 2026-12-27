//! Commands enter the worker here. Views consume the resulting display snapshot.
use crate::{
    metrics::{self, Metrics},
    preferences::AgentPrefs,
    serial_link::Link,
};
use monolith_core::{Context, Director, Event, Target};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

pub enum ControlCmd {
    SetPage(u8),
    SetMode(u8),
    ShowGallerySlot(u8),
    ReadGallery,
    SetBrightness(u8),
    SetAccent(u32),
    SetAppearance {
        light: bool,
        accent: u32,
    },
    SetCpuAlert(u8),
    SetGpuAlert(u8),
    Applied(Option<Target>),
    SetLightTheme(bool),
    SetRot180(bool),
    DeviceStateSync {
        face: u8,
        mode: Option<u8>,
        brightness: u8,
        light_theme: bool,
        rot180: bool,
    },
    DeviceAction(String),
    SetAutoPilot(bool),
    SetIdle(u16),
    Profile(u8),
    Hold(u16),
    Pin(u16),
    Night(bool),
    SetDemo(bool),
    ToggleTaskbar,
    SetTaskbarHideFullscreen(bool),
    SetTaskbarStyle(u8),
    TaskbarStateChanged,
    RescanUsb,
    UsbDeviceChanged,
    DisplayChanged,
    PowerResume(bool),
    RefreshAi,
    SessionLocked(bool),
    DeviceReady,
    RefreshInventory,
    Gallery(crate::serial_link::gallery::Request),
    LeaseUsb(crate::serial_link::LeaseRequest),
    OpenStudio,
    Quit,
}

impl From<monolith_bridge::Choice> for ControlCmd {
    fn from(c: monolith_bridge::Choice) -> Self {
        use monolith_bridge::Choice::*;
        match c {
            Mode(v) => Self::SetMode(v),
            Face(v) => Self::SetPage(v),
            Brightness(v) => Self::SetBrightness(v),
            Auto(v) => Self::SetAutoPilot(v),
            Light(v) => Self::SetLightTheme(v),
            Rotate(v) => Self::SetRot180(v),
            Accent(v) => Self::SetAccent(v),
            Appearance { light, accent } => Self::SetAppearance { light, accent },
            CpuLimit(v) => Self::SetCpuAlert(v),
            GpuLimit(v) => Self::SetGpuAlert(v),
            Idle(v) => Self::SetIdle(v),
            Rescan => Self::RescanUsb,
            Gallery(v) => Self::ShowGallerySlot(v),
            ReadGallery => Self::ReadGallery,
            Profile(n) => Self::Profile(n),
            Hold(n) => Self::Hold(n),
            Pin(n) => Self::Pin(n),
            Night(n) => Self::Night(n),
            PixelToggle => Self::ToggleTaskbar,
            PixelStyle(n) => Self::SetTaskbarStyle(n),
            PixelHide(v) => Self::SetTaskbarHideFullscreen(v),
            RefreshAi => Self::RefreshAi,
            Ack => Self::DeviceAction("AI_ACK".into()),
        }
    }
}
impl SharedState {
    pub fn display(&self) -> monolith_bridge::DisplayState {
        monolith_bridge::DisplayState {
            gallery: self.gallery_manifest.map(|m| m.0 & 1023),
            connected: self.connected_port.is_some(),
            applied: self
                .reported
                .is_some_and(|r| r.mode == self.device_mode && r.face == self.active_face),
            auto: self.auto_pilot,
            light: self.light_theme,
            rotated: self.rot180,
            mode: self.device_mode,
            face: self.active_face,
            brightness: self.brightness,
            cpu_limit: self.cpu_alert_c,
            gpu_limit: self.gpu_alert_c,
            accent: self.accent_rgb,
            idle: self.idle_timeout_sec,
            demo: self.demo_mode,
        }
    }
}

#[derive(Clone)]
pub struct SharedState {
    pub preview: Option<Arc<[u8]>>,
    pub preview_wanted: bool,
    pub perf_wanted: bool,
    pub device_perf: Option<crate::serial_link::DevicePerf>,
    pub preview_revision: u64,
    pub preview_supported: bool,
    pub gallery_manifest: Option<(u16, bool)>,
    pub gallery_refresh: bool,
    pub desktop_gallery_refresh: bool,
    pub gallery_visible: bool,
    pub connection: u64,
    pub connected_port: Option<Arc<str>>,
    pub device_firmware: Option<Arc<str>>,
    pub cpu_source: Arc<str>,
    pub gpu_source: Arc<str>,
    pub fps_source: Arc<str>,
    pub cpu_short: Arc<str>,
    pub cpu_full: Arc<str>,
    pub gpu_short: Arc<str>,
    pub gpu_full: Arc<str>,
    pub demo_mode: bool,
    pub metrics: Metrics,
    pub actual_period_ms: f64,
    pub sample_hz: f64,
    pub sample_count: u64,
    pub sampled_at: Option<std::time::Instant>,
    pub timings: Arc<Mutex<crate::metrics::Timings>>,
    pub missed_ticks: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
    pub active_face: u8,
    pub device_mode: u8,
    pub reported: Option<Target>,
    pub audio: crate::audio_engine::AudioTelemetry,
    pub brightness: u8,
    pub accent_rgb: u32,
    pub light_theme: bool,
    pub rot180: bool,
    pub cpu_alert_c: u8,
    pub gpu_alert_c: u8,
    pub taskbar_visible: bool,
    pub taskbar_style: u8,
    pub taskbar_compact: bool,
    pub taskbar_hide_fullscreen: bool,
    pub idle_timeout_sec: u16,
    pub ai_running: bool,
    pub ai_phase: monolith_bridge::TaskPhase,
    pub ai_seen: Option<Instant>,
    pub glass_active: bool,
    pub scene: monolith_bridge::SceneInfo,
    pub audio_visible: bool,
    pub ai_rows: Arc<[String]>,
    pub auto_pilot: bool,
    pub auto_pilot_scene: Arc<str>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            preview: None,
            preview_wanted: false,
            perf_wanted: false,
            device_perf: None,
            preview_revision: 0,
            preview_supported: false,
            gallery_manifest: None,
            gallery_refresh: false,
            desktop_gallery_refresh: false,
            gallery_visible: false,
            connection: 0,
            connected_port: None,
            device_firmware: None,
            cpu_source: Arc::from(""),
            gpu_source: Arc::from(""),
            fps_source: Arc::from("Initializing"),
            cpu_short: Arc::from("CPU"),
            cpu_full: Arc::from("CPU"),
            gpu_short: Arc::from("GPU"),
            gpu_full: Arc::from("GPU"),
            demo_mode: false,
            metrics: Metrics::default(),
            sample_count: 0,
            sample_hz: 1.0,
            actual_period_ms: 0.0,
            sampled_at: None,
            timings: Default::default(),
            missed_ticks: 0,
            tx_packets: 0,
            tx_errors: 0,
            active_face: 0,
            device_mode: 0,
            reported: None,
            audio: crate::audio_engine::AudioTelemetry::default(),
            brightness: 100,
            accent_rgb: 0xE52521,
            light_theme: false,
            rot180: false,
            cpu_alert_c: 82,
            gpu_alert_c: 82,
            taskbar_visible: true,
            taskbar_style: 0,
            taskbar_compact: false,
            taskbar_hide_fullscreen: true,
            idle_timeout_sec: 180,
            ai_running: false,
            ai_phase: Default::default(),
            ai_seen: None,
            glass_active: false,
            scene: monolith_bridge::SceneInfo {
                profile: 1,
                hold: 8,
                ..Default::default()
            },
            audio_visible: false,
            ai_rows: Default::default(),
            auto_pilot: false,
            auto_pilot_scene: Arc::from("MANUAL"),
        }
    }
}

type Shared = Arc<Mutex<SharedState>>;

pub fn context(state: &Shared, m: Metrics, idle: bool) -> Context {
    let s = state.lock().unwrap_or_else(|e| e.into_inner());
    use monolith_bridge::TaskPhase::*;
    let live = s.ai_seen.is_some_and(|at| at.elapsed().as_secs() < 4);
    let mut time: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe {
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut time);
    }
    Context {
        night: !(7..23).contains(&time.wHour),
        ai_running: live && s.ai_running,
        needs_input: live && matches!(s.ai_phase, Approval | Input | Alert),
        finished: live && s.ai_phase == Finished,
        quota: live && s.ai_phase == Quota,
        failed: live && s.ai_phase == Failed,
        playing: s.audio.playing,
        hot: (m.fresh & metrics::CPU_TEMP != 0 && m.cpu_temp >= s.cpu_alert_c as f32)
            || (m.fresh & metrics::GPU_TEMP != 0 && m.gpu_temp >= s.gpu_alert_c as f32),
        gaming: m.fresh & metrics::FPS != 0 && m.fps >= 15.0,
        idle,
    }
}

pub fn dispatch(d: &mut Director, event: Event, state: &Shared, link: &Link) {
    let persist = matches!(event, Event::Select(_) | Event::Face(_));
    let force = persist || matches!(event, Event::Touch { .. });
    let before = d.desired;
    d.reduce(event, Instant::now());
    let t = d.desired;
    if persist {
        AgentPrefs::update(|p| {
            p.mode = t.preferred;
            p.active_face = t.face;
        });
    }
    if force || before != t {
        link.set_target(t);
    }
    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
    st.device_mode = t.mode;
    st.active_face = t.face;
    st.reported = d.reported;
    st.auto_pilot = d.enabled();
    if st.auto_pilot_scene.as_ref() != d.label {
        st.auto_pilot_scene = Arc::from(d.label);
    }
}

pub fn configure(cmd: ControlCmd, state: &Shared, link: &Link) {
    let p = AgentPrefs::update(|p| match cmd {
        ControlCmd::SetBrightness(b) => p.brightness = b.clamp(15, 100),
        ControlCmd::SetLightTheme(b) => p.light_theme = b,
        ControlCmd::SetRot180(b) => p.rot180 = b,
        ControlCmd::SetCpuAlert(v) => p.cpu_alert_c = v.clamp(60, 100),
        ControlCmd::SetGpuAlert(v) => p.gpu_alert_c = v.clamp(60, 100),
        ControlCmd::SetAccent(v) => p.accent_rgb = v & 0xffffff,
        ControlCmd::SetAppearance { light, accent } => {
            p.light_theme = light;
            p.accent_rgb = accent & 0xffffff;
        }
        _ => unreachable!(),
    });
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    s.brightness = p.brightness;
    s.light_theme = p.light_theme;
    s.rot180 = p.rot180;
    s.cpu_alert_c = p.cpu_alert_c;
    s.gpu_alert_c = p.gpu_alert_c;
    s.accent_rgb = p.accent_rgb;
    drop(s);
    match cmd {
        ControlCmd::SetBrightness(_) => link.set_brightness(p.brightness),
        ControlCmd::SetLightTheme(_) => link.set_light_theme(p.light_theme),
        ControlCmd::SetRot180(_) => link.set_rot180(p.rot180),
        ControlCmd::SetAppearance { .. } => {
            link.set_light_theme(p.light_theme);
            link.set_theme(p.accent_rgb, p.cpu_alert_c, p.gpu_alert_c);
        }
        _ => link.set_theme(p.accent_rgb, p.cpu_alert_c, p.gpu_alert_c),
    }
}
