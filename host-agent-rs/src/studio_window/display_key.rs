use super::*;

#[derive(Clone, PartialEq)]
pub(super) struct StudioDisplayKey {
    page: StudioPage,
    // Common header & rail fields
    port: Option<Arc<str>>,
    reported: Option<monolith_core::Target>,
    cpu_temp_i: Option<i32>,
    gpu_temp_i: Option<i32>,
    fps_or_pwr: (bool, Option<i32>),
    accent_rgb: u32,
    cpu_short: Arc<str>,
    gpu_short: Arc<str>,
    // Page-specific dependencies
    device_firmware: Option<Arc<str>>,
    preview_revision: u64,
    preview_supported: bool,
    gallery: Option<(u16, bool)>,
    idle_timeout: u16,
    ai: Arc<[String]>,
    cpu_full: Arc<str>,
    gpu_full: Arc<str>,
    active_face: u8,
    device_mode: u8,
    light_theme: bool,
    rot180: bool,
    cpu_alert_c: u8,
    gpu_alert_c: u8,
    brightness: u8,
    taskbar_visible: bool,
    taskbar_hide_fs: bool,
    taskbar_style: u8,
    taskbar_compact: bool,
    demo_mode: bool,
    auto_pilot: bool,
    auto_pilot_scene: Arc<str>,
    tx_packets: u64,
    tx_errors: u64,
    device_perf: Option<crate::serial_link::DevicePerf>,
    monitor_sample: u64,
    monitor_missed: u64,
    monitor_sources: Option<(Arc<str>, Arc<str>)>,
    audio: Option<crate::audio_engine::AudioTelemetry>,
}

impl StudioDisplayKey {
    pub(super) fn from_state(page: StudioPage, st: &SharedState) -> Self {
        let m = st.metrics;
        let opt_i = |mask: u16, v: f32| -> Option<i32> {
            (m.valid & mask == mask && v.is_finite()).then(|| v.round() as i32)
        };
        let fps_or_pwr = if m.fps > 0.5 {
            (true, opt_i(crate::metrics::FPS, m.fps))
        } else {
            (
                false,
                opt_i(
                    crate::metrics::CPU_POWER_W | crate::metrics::GPU_POWER_W,
                    m.cpu_power_w + m.gpu_power_w,
                ),
            )
        };
        let is_monitor = page == StudioPage::Monitor;
        let is_overview_or_monitor = matches!(page, StudioPage::Overview | StudioPage::Monitor);
        Self {
            page,
            port: st.connected_port.clone(),
            reported: st.reported,
            cpu_temp_i: opt_i(crate::metrics::CPU_TEMP, m.cpu_temp),
            gpu_temp_i: opt_i(crate::metrics::GPU_TEMP, m.gpu_temp),
            fps_or_pwr,
            accent_rgb: st.accent_rgb,
            cpu_short: st.cpu_short.clone(),
            gpu_short: st.gpu_short.clone(),
            device_firmware: if is_overview_or_monitor {
                st.device_firmware.clone()
            } else {
                None
            },
            preview_revision: if page == StudioPage::Overview {
                st.preview_revision
            } else {
                0
            },
            preview_supported: if page == StudioPage::Overview {
                st.preview_supported
            } else {
                false
            },
            gallery: if page == StudioPage::Gallery {
                st.gallery_manifest
            } else {
                None
            },
            idle_timeout: st.idle_timeout_sec,
            ai: if page == StudioPage::AiHub {
                st.ai_rows.clone()
            } else {
                Arc::default()
            },
            cpu_full: st.cpu_full.clone(),
            gpu_full: st.gpu_full.clone(),
            active_face: st.active_face,
            device_mode: st.device_mode,
            light_theme: st.light_theme,
            rot180: st.rot180,
            cpu_alert_c: st.cpu_alert_c,
            gpu_alert_c: st.gpu_alert_c,
            brightness: st.brightness,
            taskbar_visible: st.taskbar_visible,
            taskbar_hide_fs: st.taskbar_hide_fullscreen,
            taskbar_style: st.taskbar_style,
            taskbar_compact: st.taskbar_compact,
            demo_mode: st.demo_mode,
            auto_pilot: st.auto_pilot,
            auto_pilot_scene: st.auto_pilot_scene.clone(),
            tx_packets: if is_overview_or_monitor {
                st.tx_packets
            } else {
                0
            },
            tx_errors: if is_overview_or_monitor {
                st.tx_errors
            } else {
                0
            },
            device_perf: if is_monitor { st.device_perf } else { None },
            monitor_sample: if is_monitor { st.sample_count } else { 0 },
            monitor_missed: if is_monitor { st.missed_ticks } else { 0 },
            monitor_sources: is_monitor.then(|| (st.cpu_source.clone(), st.gpu_source.clone())),
            audio: (page == StudioPage::Audio).then(|| st.audio.clone()),
        }
    }
}
