mod appearance;
mod dashboard;
mod device;
mod firmware;
use crate::d2d_loader::{create_d2d_factory_single_threaded, create_dwrite_factory_shared};
use crate::serial_link::list_com_ports;

use crate::application::{ControlCmd, SharedState};
use crate::preferences::ACCENT_PRESETS;
use crate::taskbar_pixel::TASKBAR_STYLE_NAMES;
use crate::tray::{relaunch_elevated_async, run_autostart_script, run_deploy_update_script};
use std::cell::RefCell;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use windows::core::{w, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_IMMEDIATELY,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_LIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics, IsIconic, IsWindow,
    LoadCursorW, LoadImageW, PostMessageW, PostQuitMessage, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TranslateMessage, ASFW_ANY, HICON,
    HTCAPTION, ICON_BIG, ICON_SMALL, IDC_ARROW, IMAGE_ICON, LR_DEFAULTSIZE, LR_SHARED, MSG,
    SM_CXICON, SM_CXSCREEN, SM_CXSMICON, SM_CYICON, SM_CYSCREEN, SM_CYSMICON, SWP_NOACTIVATE,
    SWP_NOZORDER, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_APP, WM_CAPTURECHANGED, WM_CLOSE,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_PAINT, WM_SETICON, WM_SIZE, WM_TIMER, WNDCLASSEXW,
    WS_MINIMIZEBOX, WS_POPUP,
};

const WM_MOUSELEAVE: u32 = 0x02A3;

const STUDIO_W: f32 = 960.0;
const STUDIO_H: f32 = 688.0;
const TOP_H: f32 = 48.0;
const RAIL_W: f32 = 212.0;

const TIMER_REFRESH_ID: usize = 3001;
const WM_S_QUIT: u32 = WM_APP + 40;
const WM_S_REFRESH: u32 = WM_APP + 43;
const WM_S_FOCUS: u32 = WM_APP + 41;
const WM_S_INVENTORY_READY: u32 = WM_APP + 42;
const WM_S_STATUS: u32 = WM_APP + 44;
const WM_S_STATE_SYNC: u32 = WM_APP + 45;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// Monolith palette tokens
#[inline]
const fn hex_color(rgb: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a,
    }
}

const COL_BG: D2D1_COLOR_F = hex_color(0x060607, 1.0);
const COL_RAIL: D2D1_COLOR_F = hex_color(0x0B0B0D, 1.0);
const COL_SURFACE: D2D1_COLOR_F = hex_color(0x0E0E11, 1.0);
const COL_HOVER: D2D1_COLOR_F = hex_color(0x15161B, 1.0);
const COL_ACTIVE: D2D1_COLOR_F = hex_color(0x131317, 1.0);
const COL_SELECTED: D2D1_COLOR_F = hex_color(0x1D1F26, 1.0);
const COL_RULE: D2D1_COLOR_F = hex_color(0x23242A, 1.0);
const COL_RULE_DIM: D2D1_COLOR_F = hex_color(0x18181C, 1.0);
const COL_TRACK: D2D1_COLOR_F = hex_color(0x1D1D22, 1.0);
const COL_WHITE: D2D1_COLOR_F = hex_color(0xF5F5F3, 1.0);
const COL_SILVER: D2D1_COLOR_F = hex_color(0xA6A6A4, 1.0);
const COL_MUTED: D2D1_COLOR_F = hex_color(0x6D6E74, 1.0);
const COL_DIM: D2D1_COLOR_F = hex_color(0x46474D, 1.0);
const COL_RED: D2D1_COLOR_F = hex_color(0xE52521, 1.0);
const COL_DANGER_TEXT: D2D1_COLOR_F = hex_color(0xF87171, 1.0);
const COL_DANGER_BORDER: D2D1_COLOR_F = hex_color(0x5F2121, 1.0);
const COL_DANGER_BG: D2D1_COLOR_F = hex_color(0x2A1112, 1.0);
const COL_GREEN: D2D1_COLOR_F = hex_color(0x22C55E, 1.0);
const COL_AMBER: D2D1_COLOR_F = hex_color(0xF59E0B, 1.0);

static MAINTENANCE_BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ButtonKind {
    Normal,
    Primary,
    Selected,
    Danger { armed: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DangerConfirm {
    ReplaceSlot(u8),
    DeleteSlot(u8),
    ClearGallery,
}

#[derive(Clone, Copy)]
struct PendingGalleryAction {
    action: DangerConfirm,
    connection: u64,
    manifest: (u16, bool),
    since: Instant,
}

impl PendingGalleryAction {
    fn matches(&self, st: &SharedState) -> bool {
        self.since.elapsed() <= DANGER_CONFIRM_TTL
            && st.connected_port.is_some()
            && self.connection == st.connection
            && Some(self.manifest) == st.gallery_manifest
    }
}

fn occupied(manifest: (u16, bool), slot: u8) -> bool {
    if slot == monolith_core::wire::GALLERY_CLIP_SLOT as u8 {
        manifest.1
    } else {
        slot < 10 && manifest.0 & (1 << slot) != 0
    }
}

const DANGER_CONFIRM_TTL: Duration = Duration::from_secs(4);

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSlider {
    None,
    CpuAlert,
    GpuAlert,
    Brightness,
}

#[derive(Clone, Copy)]
struct RectF {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl RectF {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

// Layout hitboxes
const BTN_MINIMIZE: RectF = RectF::new(864.0, 0.0, 48.0, TOP_H);
const BTN_CLOSE: RectF = RectF::new(912.0, 0.0, 48.0, TOP_H);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub(super) enum StudioPage {
    Overview = 0,
    Display = 1,
    Monitor = 2,
    Audio = 3,
    Gallery = 4,
    AiHub = 5,
    Automation = 6,
    Taskbar = 7,
    Maintenance = 8,
}

pub(super) struct PageMeta {
    pub(super) page: StudioPage,
    pub(super) num: &'static str,
    pub(super) title: &'static str,
    pub(super) en_code: &'static str,
    pub(super) subtitle: &'static str,
    pub(super) vk: u32,
    pub(super) needs_inventory: bool,
    pub(super) needs_preview: bool,
    pub(super) needs_gallery: bool,
}

impl StudioPage {
    const ALL: [PageMeta; 9] = [
        PageMeta {
            page: StudioPage::Overview,
            num: "01",
            title: "概览",
            en_code: "OVERVIEW",
            subtitle: "设备连接与实机画面",
            vk: 0x31,
            needs_inventory: false,
            needs_preview: true,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Display,
            num: "02",
            title: "显示",
            en_code: "DISPLAY",
            subtitle: "表盘 · 主题 · 亮度与预警",
            vk: 0x32,
            needs_inventory: false,
            needs_preview: false,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Monitor,
            num: "03",
            title: "监控",
            en_code: "MONITOR",
            subtitle: "传感器 · 串口与性能诊断",
            vk: 0x33,
            needs_inventory: true,
            needs_preview: false,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Audio,
            num: "04",
            title: "音乐",
            en_code: "AUDIO",
            subtitle: "播放状态 · 频谱与音量",
            vk: 0x34,
            needs_inventory: false,
            needs_preview: false,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Gallery,
            num: "05",
            title: "画廊",
            en_code: "GALLERY",
            subtitle: "选素材 · 选槽位 · 上传与清理",
            vk: 0x35,
            needs_inventory: false,
            needs_preview: false,
            needs_gallery: true,
        },
        PageMeta {
            page: StudioPage::AiHub,
            num: "06",
            title: "AI",
            en_code: "AI HUB",
            subtitle: "活动会话 · 配额与用量",
            vk: 0x36,
            needs_inventory: false,
            needs_preview: false,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Automation,
            num: "07",
            title: "自动场景",
            en_code: "AUTOMATION",
            subtitle: "场景调度与空闲延时",
            vk: 0x37,
            needs_inventory: false,
            needs_preview: false,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Taskbar,
            num: "08",
            title: "任务栏",
            en_code: "TASKBAR",
            subtitle: "桌面像素条与全屏策略",
            vk: 0x38,
            needs_inventory: false,
            needs_preview: false,
            needs_gallery: false,
        },
        PageMeta {
            page: StudioPage::Maintenance,
            num: "09",
            title: "维护",
            en_code: "MAINTENANCE",
            subtitle: "固件备份 · 刷写与开机任务",
            vk: 0x39,
            needs_inventory: true,
            needs_preview: false,
            needs_gallery: false,
        },
    ];

    pub(super) const fn meta(self) -> &'static PageMeta {
        &Self::ALL[self as usize]
    }

    pub(super) fn from_vk(vk: u32) -> Option<Self> {
        Self::ALL.iter().find(|m| m.vk == vk).map(|m| m.page)
    }

    const fn rail_rect(self) -> RectF {
        RectF::new(0.0, 56.0 + (self as usize as f32) * 52.0, RAIL_W, 52.0)
    }
}

// Tab 0 (APPEARANCE) geometry — strict Swiss grid: 240..576 | 18px gutter | 594..930 (total 690px)
fn mode_pill_rect(i: usize) -> RectF {
    RectF::new(594.0 + (i as f32) * 68.0, 60.0, 64.0, 26.0)
}
fn face_rect(i: usize) -> RectF {
    RectF::new(240.0 + (i as f32) * 175.5, 98.0, 163.5, 72.0)
}
fn accent_rect(i: usize) -> RectF {
    RectF::new(240.0 + (i as f32) * 140.0, 220.0, 130.0, 44.0)
}
const SLIDER_CPU_ALERT: RectF = RectF::new(240.0, 334.0, 336.0, 24.0);
const SLIDER_GPU_ALERT: RectF = RectF::new(240.0, 392.0, 336.0, 24.0);
const SLIDER_BRIGHTNESS: RectF = RectF::new(594.0, 334.0, 336.0, 24.0);
// Taskbar and HUD settings (y = 470..628)
const CARD_TASKBAR: RectF = RectF::new(240.0, 470.0, 690.0, 158.0);
const TOGGLE_TASKBAR: RectF = RectF::new(241.0, 496.0, 688.0, 44.0);
const TOGGLE_TASKBAR_FS: RectF = RectF::new(241.0, 540.0, 688.0, 44.0);
const BTN_TASKBAR_STYLE: RectF = RectF::new(241.0, 584.0, 688.0, 43.0);
const TOGGLE_AUTO_PILOT: RectF = RectF::new(240.0, 646.0, 360.0, 28.0);
const TOGGLE_LIGHT_THEME: RectF = RectF::new(608.0, 646.0, 164.0, 28.0);
const TOGGLE_DEMO: RectF = RectF::new(780.0, 646.0, 150.0, 28.0);

// Tab 1 (DEVICE & LINK) geometry
const BTN_RESCAN_USB: RectF = RectF::new(636.0, 356.0, 294.0, 38.0);
const BTN_ELEVATE_ADMIN: RectF = RectF::new(636.0, 404.0, 294.0, 38.0);

// Tab 2 (FIRMWARE LAB) geometry — separated safe vs destructive zones
const BTN_REFRESH_PORTS: RectF = RectF::new(798.0, 94.0, 132.0, 34.0);
fn port_pill_rect(i: usize) -> RectF {
    RectF::new(240.0 + (i as f32) * 110.0, 94.0, 102.0, 34.0)
}
const BTN_BACKUP_FLASH: RectF = RectF::new(240.0, 240.0, 324.0, 42.0);
const BTN_RESTORE_FLASH: RectF = RectF::new(606.0, 240.0, 324.0, 42.0);
const BTN_FLASH_MONOLITH: RectF = RectF::new(240.0, 384.0, 690.0, 44.0);
const BTN_UPDATE_INSTALL: RectF = RectF::new(240.0, 544.0, 224.0, 40.0);
const BTN_AUTOSTART_ON: RectF = RectF::new(476.0, 544.0, 204.0, 40.0);
const BTN_AUTOSTART_OFF: RectF = RectF::new(718.0, 544.0, 212.0, 40.0);

pub(super) fn mode_cn(mode: u8) -> &'static str {
    match mode {
        0 => "监控 (MON)",
        1 => "音乐 (AUD)",
        2 => "画廊 (GAL)",
        3 => "AI",
        4 => "用量 (TKN)",
        _ => "—",
    }
}

pub(super) fn shorten_middle(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars || max_chars < 12 {
        return s.to_string();
    }
    let head = (max_chars - 3) / 2;
    let tail = max_chars - 3 - head;
    let prefix: String = s.chars().take(head).collect();
    let suffix: String = s.chars().skip(count - tail).collect();
    format!("{prefix}...{suffix}")
}

#[derive(Clone)]
pub struct StudioHandle {
    hwnd_raw: Arc<AtomicIsize>,
    spawning: Arc<AtomicBool>,
    state: Arc<Mutex<SharedState>>,
    tx: mpsc::Sender<ControlCmd>,
}

impl StudioHandle {
    pub fn new(state: Arc<Mutex<SharedState>>, tx: mpsc::Sender<ControlCmd>) -> Self {
        Self {
            hwnd_raw: Arc::new(AtomicIsize::new(0)),
            spawning: Arc::new(AtomicBool::new(false)),
            state,
            tx,
        }
    }

    /// On-demand launch: posts async focus message to existing Studio window (never blocks caller thread)
    /// or spawns a fresh native Direct2D thread.
    pub fn open_or_focus(&self) {
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
        }
        let raw = self.hwnd_raw.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut _);
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let _ = PostMessageW(hwnd, WM_S_FOCUS, WPARAM(0), LPARAM(0));
                    return;
                }
            }
            let _ = self
                .hwnd_raw
                .compare_exchange(raw, 0, Ordering::AcqRel, Ordering::Acquire);
        }

        if self
            .spawning
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        let hwnd_slot = Arc::clone(&self.hwnd_raw);
        let spawning_slot = Arc::clone(&self.spawning);
        let state = Arc::clone(&self.state);
        let tx = self.tx.clone();

        crate::ui_threads::spawn(move || {
            run_studio_thread(hwnd_slot, spawning_slot, state, tx);
        });
    }

    pub fn refresh_inventory(&self) {
        let raw = self.hwnd_raw.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as _), WM_S_REFRESH, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn notify_state_changed(&self) {
        let raw = self.hwnd_raw.load(Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = PostMessageW(HWND(raw as _), WM_S_STATE_SYNC, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub fn quit(&self) {
        let raw = self.hwnd_raw.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut _);
            unsafe {
                let _ = PostMessageW(hwnd, WM_S_QUIT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct StudioFonts {
    title: IDWriteTextFormat,
    section: IDWriteTextFormat,
    body_semi: IDWriteTextFormat,
    small: IDWriteTextFormat,
    metric_lg: IDWriteTextFormat,
    mono: IDWriteTextFormat,
    mono_sm: IDWriteTextFormat,
}

struct StudioRenderer {
    text_buffer: std::cell::RefCell<crate::d2d_loader::TextBuffer>,
    d2d: ID2D1Factory,
    #[allow(dead_code)]
    dw: IDWriteFactory,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    fonts: StudioFonts,
}

impl StudioRenderer {
    fn new() -> Result<Self, String> {
        unsafe {
            let d2d: ID2D1Factory = create_d2d_factory_single_threaded()
                .map_err(|e| format!("D2D1CreateFactory: {:?}", e))?;
            let dw: IDWriteFactory = create_dwrite_factory_shared()
                .map_err(|e| format!("DWriteCreateFactory: {:?}", e))?;

            let mk = |family: PCWSTR,
                      size: f32,
                      weight: DWRITE_FONT_WEIGHT|
             -> Result<IDWriteTextFormat, String> {
                dw.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )
                .map_err(|e| format!("CreateTextFormat: {:?}", e))
            };

            let fonts = StudioFonts {
                title: mk(w!("Segoe UI"), 15.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                section: mk(w!("Segoe UI"), 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                body_semi: mk(w!("Segoe UI"), 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                small: mk(w!("Segoe UI"), 11.5, DWRITE_FONT_WEIGHT_NORMAL)?,
                metric_lg: mk(w!("Bahnschrift"), 34.0, DWRITE_FONT_WEIGHT_LIGHT)?,
                mono: mk(w!("Consolas"), 12.5, DWRITE_FONT_WEIGHT_NORMAL)?,
                mono_sm: mk(w!("Consolas"), 11.0, DWRITE_FONT_WEIGHT_BOLD)?,
            };

            Ok(Self {
                text_buffer: Default::default(),
                d2d,
                dw,
                rt: None,
                brush: None,
                fonts,
            })
        }
    }

    fn ensure_target(&mut self, hwnd: HWND, w: u32, h: u32) -> bool {
        let w = w.max(1);
        let h = h.max(1);
        let dpi = unsafe { GetDpiForWindow(hwnd).max(96) } as f32;
        if let Some(rt) = &self.rt {
            let cur = unsafe { rt.GetPixelSize() };
            if cur.width != w || cur.height != h {
                if unsafe {
                    rt.Resize(&D2D_SIZE_U {
                        width: w,
                        height: h,
                    })
                }
                .is_err()
                {
                    self.discard_target();
                    return false;
                }
            }
            let (mut dx, mut dy) = (0.0, 0.0);
            unsafe {
                rt.GetDpi(&mut dx, &mut dy);
                if (dx - dpi).abs() > 0.5 || (dy - dpi).abs() > 0.5 {
                    rt.SetDpi(dpi, dpi);
                }
            }
            return true;
        }
        unsafe {
            // Pure Direct2D SOFTWARE (WARP) + IMMEDIATE present: 0 VRAM, 0 GPU driver interaction,
            // immune to AMD/NVIDIA GPU TDR even when opened alongside fullscreen games or layered widgets.
            let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_IMMEDIATELY,
            };
            match self.d2d.CreateHwndRenderTarget(&rt_props, &hwnd_props) {
                Ok(rt) => {
                    rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                    let Ok(brush) = rt.CreateSolidColorBrush(&COL_WHITE, None) else {
                        return false;
                    };
                    self.rt = Some(rt);
                    self.brush = Some(brush);
                    true
                }
                Err(_) => false,
            }
        }
    }

    fn discard_target(&mut self) {
        self.brush = None;
        self.rt = None;
    }

    fn fill_rect(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        r: RectF,
        c: D2D1_COLOR_F,
    ) {
        unsafe {
            b.SetColor(&c);
            rt.FillRectangle(&r.d2d(), b);
        }
    }

    fn stroke_rect(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        r: RectF,
        c: D2D1_COLOR_F,
        w: f32,
    ) {
        unsafe {
            b.SetColor(&c);
            rt.DrawRectangle(&r.d2d(), b, w, None);
        }
    }

    fn line(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        c: D2D1_COLOR_F,
        w: f32,
    ) {
        unsafe {
            b.SetColor(&c);
            rt.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                b,
                w,
                None,
            );
        }
    }

    fn text(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        fmt: &IDWriteTextFormat,
        s: &str,
        r: RectF,
        c: D2D1_COLOR_F,
        align: Align,
        v_center: bool,
    ) {
        let mut buffer = self.text_buffer.borrow_mut();
        let wide = buffer.encode(s);
        unsafe {
            let _ = fmt.SetTextAlignment(match align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = fmt.SetParagraphAlignment(if v_center {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            b.SetColor(&c);
            rt.DrawText(
                wide,
                fmt,
                &r.d2d(),
                b,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn draw_view(
        &mut self,
        hwnd: HWND,
        w: u32,
        h: u32,
        rt_state: &StudioView<'_>,
        st: &SharedState,
    ) {
        if !self.ensure_target(hwnd, w, h) {
            return;
        }
        let Some(rt) = self.rt.clone() else { return };
        let Some(b) = self.brush.clone() else { return };

        unsafe {
            rt.BeginDraw();
            let dip = rt.GetSize();
            let sx = dip.width / STUDIO_W;
            let sy = dip.height / STUDIO_H;
            rt.SetTransform(&Matrix3x2 {
                M11: sx,
                M12: 0.0,
                M21: 0.0,
                M22: sy,
                M31: 0.0,
                M32: 0.0,
            });
            rt.Clear(Some(&COL_BG));
        }

        self.paint_target(&rt, &b, rt_state, st);

        unsafe {
            if rt.EndDraw(None, None).is_err() {
                self.discard_target();
            }
        }
    }

    fn paint_target(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        rt_state: &StudioView<'_>,
        st: &SharedState,
    ) {
        let accent = hex_color(st.accent_rgb, 1.0);
        let accent_soft = hex_color(st.accent_rgb, 0.09);
        let hover = rt_state.hover;

        // Left rail + top bar background
        self.fill_rect(rt, b, RectF::new(0.0, 0.0, RAIL_W, STUDIO_H), COL_RAIL);
        self.fill_rect(
            rt,
            b,
            RectF::new(RAIL_W, 0.0, STUDIO_W - RAIL_W, TOP_H),
            COL_BG,
        );

        // Structural hairlines
        self.line(&rt, &b, 0.0, TOP_H, STUDIO_W, TOP_H, COL_RULE, 1.0);
        self.line(&rt, &b, RAIL_W, 0.0, RAIL_W, STUDIO_H, COL_RULE, 1.0);
        self.stroke_rect(
            &rt,
            &b,
            RectF::new(0.5, 0.5, STUDIO_W - 1.0, STUDIO_H - 1.0),
            COL_RULE,
            1.0,
        );

        // Top-left brand mark
        self.fill_rect(&rt, &b, RectF::new(20.0, 21.0, 7.0, 7.0), accent);
        self.text(
            &rt,
            &b,
            &self.fonts.title,
            "MONOLITH",
            RectF::new(36.0, 0.0, 100.0, TOP_H),
            COL_WHITE,
            Align::Left,
            true,
        );
        self.text(
            &rt,
            &b,
            &self.fonts.section,
            "STUDIO",
            RectF::new(124.0, 1.0, 74.0, TOP_H),
            COL_MUTED,
            Align::Left,
            true,
        );

        // Top status readout in draggable titlebar
        let applied = st.display().applied;
        let (dot_col, link_txt) = match (&st.connected_port, st.reported) {
            _ if st.demo_mode && st.connected_port.is_none() => {
                (COL_AMBER, "演示模式 · USB 未连接".to_string())
            }
            (Some(p), _) if st.demo_mode => (COL_AMBER, format!("演示模式 · {p}")),
            (Some(p), Some(actual)) if applied => (
                COL_GREEN,
                format!(
                    "已连接 · {p} · {}{}",
                    mode_cn(actual.mode),
                    if actual.dim { " · 降暗" } else { "" }
                ),
            ),
            (Some(p), _) => (COL_AMBER, format!("等待副屏确认 · {p}")),
            (None, _) => (COL_AMBER, "USB 未连接 · 可编辑主机偏好".to_string()),
        };
        self.fill_rect(rt, b, RectF::new(240.0, 21.0, 6.0, 6.0), dot_col);
        self.text(
            rt,
            b,
            &self.fonts.small,
            &link_txt,
            RectF::new(254.0, 0.0, 286.0, TOP_H),
            if dot_col.g > 0.7 { COL_SILVER } else { dot_col },
            Align::Left,
            true,
        );

        let m = st.metrics;
        let quick = if m.fps > 0.5 {
            format!(
                "CPU {:.0}°C  ·  GPU {:.0}°C  ·  {:.0} FPS",
                m.reading(crate::metrics::CPU_TEMP, m.cpu_temp),
                m.reading(crate::metrics::GPU_TEMP, m.gpu_temp),
                m.reading(crate::metrics::FPS, m.fps)
            )
        } else {
            format!(
                "CPU {:.0}°C  ·  GPU {:.0}°C  ·  {:.0}W",
                m.reading(crate::metrics::CPU_TEMP, m.cpu_temp),
                m.reading(crate::metrics::GPU_TEMP, m.gpu_temp),
                m.total_power()
            )
        };
        self.text(
            &rt,
            &b,
            &self.fonts.mono_sm,
            &quick,
            RectF::new(540.0, 0.0, 304.0, TOP_H),
            COL_MUTED,
            Align::Right,
            true,
        );

        // Titlebar Minimize & Close buttons
        self.line(
            &rt,
            &b,
            BTN_MINIMIZE.x,
            0.0,
            BTN_MINIMIZE.x,
            TOP_H,
            COL_RULE_DIM,
            1.0,
        );
        if hover
            .map(|(x, y)| BTN_MINIMIZE.contains(x, y))
            .unwrap_or(false)
        {
            self.fill_rect(&rt, &b, BTN_MINIMIZE, COL_HOVER);
        }
        self.line(&rt, &b, 882.0, 25.0, 894.0, 25.0, COL_SILVER, 1.4);

        let close_hov = hover
            .map(|(x, y)| BTN_CLOSE.contains(x, y))
            .unwrap_or(false);
        if close_hov {
            self.fill_rect(&rt, &b, BTN_CLOSE, COL_RED);
        }
        let xc = if close_hov { COL_WHITE } else { COL_SILVER };
        self.line(&rt, &b, 930.0, 18.0, 942.0, 30.0, xc, 1.5);
        self.line(&rt, &b, 942.0, 18.0, 930.0, 30.0, xc, 1.5);

        // Left navigation rail tabs — Chinese task name primary, number & English code secondary
        for meta in &StudioPage::ALL {
            let r = meta.page.rail_rect();
            let card = RectF::new(8.0, r.y + 3.0, RAIL_W - 16.0, r.h - 6.0);
            let active = rt_state.page == meta.page;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            if active {
                self.fill_rect(rt, b, card, COL_SELECTED);
                self.stroke_rect(rt, b, card, COL_RULE, 1.0);
                self.fill_rect(rt, b, RectF::new(10.0, r.y + 15.0, 2.5, r.h - 30.0), accent);
            } else if hov {
                self.fill_rect(rt, b, card, COL_HOVER);
            }
            self.text(
                rt,
                b,
                &self.fonts.body_semi,
                meta.title,
                RectF::new(22.0, r.y + 6.0, 174.0, 20.0),
                if active {
                    COL_WHITE
                } else if hov {
                    COL_WHITE
                } else {
                    COL_SILVER
                },
                Align::Left,
                true,
            );
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                &format!("{} · {}", meta.num, meta.en_code),
                RectF::new(22.0, r.y + 27.0, 174.0, 16.0),
                if active { COL_SILVER } else { COL_MUTED },
                Align::Left,
                true,
            );
            self.line(
                rt,
                b,
                16.0,
                r.y + r.h,
                RAIL_W - 16.0,
                r.y + r.h,
                COL_RULE_DIM,
                1.0,
            );
        }

        // Left rail bottom hardware plate
        self.line(&rt, &b, 16.0, 534.0, RAIL_W - 16.0, 534.0, COL_RULE, 1.0);
        self.text(
            &rt,
            &b,
            &self.fonts.section,
            "HARDWARE",
            RectF::new(20.0, 544.0, 170.0, 18.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        let cpu_s = if st.cpu_short.is_empty() {
            "CPU"
        } else {
            &st.cpu_short
        };
        let gpu_s = if st.gpu_short.is_empty() {
            "GPU"
        } else {
            &st.gpu_short
        };
        let priv_txt = if rt_state.is_admin {
            "ADMIN"
        } else {
            "STANDARD"
        };
        let priv_col = if rt_state.is_admin {
            COL_GREEN
        } else {
            COL_AMBER
        };
        let rows = [
            ("CPU", cpu_s, COL_WHITE),
            ("GPU", gpu_s, COL_WHITE),
            ("HW", priv_txt, priv_col),
            ("CORE", "NATIVE D2D", COL_MUTED),
        ];
        for (idx, (k, v, vc)) in rows.iter().enumerate() {
            let y = 570.0 + (idx as f32) * 24.0;
            self.text(
                &rt,
                &b,
                &self.fonts.mono_sm,
                k,
                RectF::new(20.0, y, 48.0, 20.0),
                COL_MUTED,
                Align::Left,
                true,
            );
            self.text(
                &rt,
                &b,
                &self.fonts.mono_sm,
                v,
                RectF::new(68.0, y, 128.0, 20.0),
                *vc,
                Align::Right,
                true,
            );
        }

        // Main page content
        match rt_state.page {
            StudioPage::Display => {
                self.draw_tab_appearance(rt, b, rt_state, st, accent, accent_soft)
            }
            StudioPage::Monitor => self.draw_tab_device(rt, b, rt_state, st, accent, accent_soft),
            StudioPage::Maintenance => {
                self.draw_tab_firmware(rt, b, rt_state, st, accent, accent_soft)
            }
            _ => self.draw_dashboard(rt, b, rt_state, st, accent),
        }
    }

    fn draw_section_header(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        y: f32,
        label: &str,
        right_hint: &str,
    ) {
        self.text(
            rt,
            b,
            &self.fonts.section,
            label,
            RectF::new(240.0, y, 420.0, 18.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        if !right_hint.is_empty() {
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                right_hint,
                RectF::new(640.0, y, 290.0, 18.0),
                COL_DIM,
                Align::Right,
                true,
            );
        }
        self.line(rt, b, 240.0, y + 22.0, 930.0, y + 22.0, COL_RULE_DIM, 1.0);
    }

    fn draw_slider(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        rect: RectF,
        title: &str,
        val_txt: &str,
        frac: f32,
        accent: D2D1_COLOR_F,
    ) {
        self.text(
            rt,
            b,
            &self.fonts.small,
            title,
            RectF::new(rect.x, rect.y - 20.0, rect.w - 70.0, 18.0),
            COL_SILVER,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono,
            val_txt,
            RectF::new(rect.x + rect.w - 72.0, rect.y - 21.0, 72.0, 18.0),
            COL_WHITE,
            Align::Right,
            true,
        );

        let cy = rect.y + rect.h * 0.5;
        let fill_w = (rect.w * frac.clamp(0.0, 1.0)).max(2.0);
        self.fill_rect(rt, b, RectF::new(rect.x, cy - 1.5, rect.w, 3.0), COL_TRACK);
        self.fill_rect(rt, b, RectF::new(rect.x, cy - 1.5, fill_w, 3.0), accent);

        // Sleek machined Braun slider cap
        let tx = (rect.x + fill_w - 3.5).clamp(rect.x, rect.x + rect.w - 7.0);
        self.fill_rect(rt, b, RectF::new(tx, cy - 8.0, 7.0, 16.0), COL_WHITE);
        self.stroke_rect(rt, b, RectF::new(tx, cy - 8.0, 7.0, 16.0), COL_BG, 1.0);
    }

    fn draw_rocker(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        x: f32,
        y: f32,
        on: bool,
        dimmed: bool,
        accent: D2D1_COLOR_F,
    ) {
        let track = RectF::new(x, y, 36.0, 18.0);
        let on_col = if dimmed {
            D2D1_COLOR_F {
                r: accent.r,
                g: accent.g,
                b: accent.b,
                a: 0.34,
            }
        } else {
            accent
        };
        self.fill_rect(rt, b, track, if on { on_col } else { COL_TRACK });
        if !on {
            self.stroke_rect(
                rt,
                b,
                track,
                if dimmed { COL_RULE_DIM } else { COL_RULE },
                1.0,
            );
        }
        let thumb_x = if on { x + 21.0 } else { x + 3.0 };
        let thumb_col = if on {
            if dimmed {
                COL_SILVER
            } else {
                COL_WHITE
            }
        } else if dimmed {
            COL_DIM
        } else {
            COL_MUTED
        };
        self.fill_rect(rt, b, RectF::new(thumb_x, y + 3.0, 12.0, 12.0), thumb_col);
    }

    fn draw_panel_row_toggle(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        r: RectF,
        title: &str,
        sub: &str,
        on: bool,
        hov: bool,
        dimmed: bool,
        accent: D2D1_COLOR_F,
    ) {
        if hov {
            self.fill_rect(rt, b, r, COL_HOVER);
        }
        let title_col = if dimmed {
            if hov {
                COL_SILVER
            } else {
                COL_MUTED
            }
        } else if on || hov {
            COL_WHITE
        } else {
            COL_SILVER
        };
        let sub_col = if dimmed { COL_DIM } else { COL_MUTED };
        self.text(
            rt,
            b,
            &self.fonts.body_semi,
            title,
            RectF::new(r.x + 14.0, r.y + 6.0, r.w - 72.0, 17.0),
            title_col,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.small,
            sub,
            RectF::new(r.x + 14.0, r.y + 23.0, r.w - 72.0, 16.0),
            sub_col,
            Align::Left,
            true,
        );
        self.draw_rocker(
            rt,
            b,
            r.x + r.w - 50.0,
            r.y + (r.h - 18.0) * 0.5,
            on,
            dimmed,
            accent,
        );
    }

    fn draw_button_styled(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        r: RectF,
        label: &str,
        hov: bool,
        enabled: bool,
        kind: ButtonKind,
        accent: D2D1_COLOR_F,
    ) {
        let (bg, border, fg, stroke_w) = if !enabled {
            (COL_RAIL, COL_RULE_DIM, COL_DIM, 1.0)
        } else {
            match kind {
                ButtonKind::Normal => (
                    if hov { COL_HOVER } else { COL_SURFACE },
                    if hov { COL_SILVER } else { COL_RULE },
                    if hov { COL_WHITE } else { COL_SILVER },
                    1.0,
                ),
                ButtonKind::Primary => (
                    if hov { COL_SELECTED } else { COL_ACTIVE },
                    accent,
                    COL_WHITE,
                    1.0,
                ),
                ButtonKind::Selected => (
                    COL_SELECTED,
                    if hov { COL_WHITE } else { COL_SILVER },
                    COL_WHITE,
                    1.0,
                ),
                ButtonKind::Danger { armed: false } => (
                    if hov { COL_DANGER_BG } else { COL_SURFACE },
                    if hov { COL_RED } else { COL_DANGER_BORDER },
                    if hov { COL_WHITE } else { COL_DANGER_TEXT },
                    1.0,
                ),
                ButtonKind::Danger { armed: true } => (COL_DANGER_BG, COL_RED, COL_WHITE, 1.5),
            }
        };

        self.fill_rect(rt, b, r, bg);
        self.stroke_rect(rt, b, r, border, stroke_w);
        if enabled {
            match kind {
                ButtonKind::Selected => {
                    let bar_w = (r.w - 24.0).clamp(12.0, 40.0);
                    self.fill_rect(
                        rt,
                        b,
                        RectF::new(r.x + (r.w - bar_w) * 0.5, r.y + r.h - 2.5, bar_w, 2.5),
                        accent,
                    );
                }
                ButtonKind::Primary => {
                    self.fill_rect(rt, b, RectF::new(r.x, r.y + 8.0, 2.5, r.h - 16.0), accent);
                }
                ButtonKind::Normal | ButtonKind::Danger { .. } => {}
            }
        }
        self.text(
            rt,
            b,
            &self.fonts.body_semi,
            label,
            r,
            fg,
            Align::Center,
            true,
        );
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
struct InstallStatus {
    running_in_install_dir: bool,
    running_hash: Option<String>,
    installed_hash: Option<String>,
    candidate_path: Option<PathBuf>,
    candidate_hash: Option<String>,
}

fn short_hash(h: Option<&str>) -> &str {
    match h {
        Some(s) if s.len() >= 8 => &s[..8],
        Some(s) => s,
        None => "--------",
    }
}

impl InstallStatus {
    fn from_paths(
        running_path: Option<PathBuf>,
        installed_path: Option<PathBuf>,
        dev_release_path: Option<PathBuf>,
        hash_fn: impl Fn(&Path) -> Option<String>,
    ) -> Self {
        let running_hash = running_path.as_deref().and_then(&hash_fn);
        let installed_hash = installed_path.as_deref().and_then(&hash_fn);
        let running_in_install_dir = match (&running_path, &installed_path) {
            (Some(r), Some(i)) => r
                .to_string_lossy()
                .eq_ignore_ascii_case(&i.to_string_lossy()),
            _ => false,
        };
        let (candidate_path, candidate_hash) = if !running_in_install_dir {
            (running_path, running_hash.clone())
        } else if let Some(dev) = dev_release_path {
            let h = hash_fn(&dev);
            if h.is_some() {
                (Some(dev), h)
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        Self {
            running_in_install_dir,
            running_hash,
            installed_hash,
            candidate_path,
            candidate_hash,
        }
    }

    fn update_available(&self) -> bool {
        self.candidate_path.is_some()
            && self.candidate_hash.is_some()
            && self.candidate_hash != self.installed_hash
    }

    fn summary_line(&self) -> (String, D2D1_COLOR_F) {
        let cur = short_hash(self.running_hash.as_deref());
        let inst = short_hash(self.installed_hash.as_deref());
        let cand = short_hash(self.candidate_hash.as_deref());
        if self.update_available() {
            if self.installed_hash.is_none() {
                (
                    format!(
                        "安装目录尚无副本 · 可部署当前/新构建 ({cand}) 到 Program Files 并热重启"
                    ),
                    COL_AMBER,
                )
            } else if self.running_in_install_dir {
                (
                    format!("发现本地新构建 {cand}（当前安装件 {inst}）· 点击左侧原子替换并热重启"),
                    COL_AMBER,
                )
            } else {
                (
                    format!("当前正从开发目录运行 ({cur})，与安装件 ({inst}) 不同 · 点击左侧更新"),
                    COL_AMBER,
                )
            }
        } else if self.installed_hash.is_some() {
            let loc = if self.running_in_install_dir {
                "Program Files"
            } else {
                "开发目录（已同步）"
            };
            (
                format!("安装件已是最新 · SHA256: {inst} · 运行位置: {loc}"),
                COL_MUTED,
            )
        } else {
            (
                format!("尚未部署到 Program Files · 当前运行 SHA256: {cur}"),
                COL_MUTED,
            )
        }
    }
}

#[derive(Clone, Default)]
struct InventorySnapshot {
    com_ports: Vec<(String, bool)>,
    backup_count: usize,
    latest_backup: Option<(String, f64)>,
    latest_backup_path: Option<PathBuf>,
    firmware_kb: Option<f64>,
    firmware_tag: Option<String>,
    autostart_enabled: bool,
    install_status: InstallStatus,
}

mod display_key;
use display_key::StudioDisplayKey;

struct StudioRuntime {
    hwnd: HWND,
    hwnd_slot: Arc<AtomicIsize>,
    state: Arc<Mutex<SharedState>>,
    tx: mpsc::Sender<ControlCmd>,
    renderer: StudioRenderer,
    page: StudioPage,
    hover: Option<(f32, f32)>,
    tracking_leave: bool,
    last_hover_inv: Instant,
    dragging: DragSlider,
    is_admin: bool,
    com_ports: Vec<(String, bool)>,
    selected_port: Option<String>,
    project_root: PathBuf,
    backup_count: usize,
    latest_backup: Option<(String, f64)>,
    latest_backup_path: Option<PathBuf>,
    firmware_kb: Option<f64>,
    firmware_tag: Option<String>,
    autostart_enabled: bool,
    install_status: InstallStatus,
    inv_box: Arc<Mutex<InventorySnapshot>>,
    inv_busy: Arc<AtomicBool>,
    gallery_busy: Arc<AtomicBool>,
    gallery_source: Option<PathBuf>,
    gallery_animated: bool,
    confirm_danger: Option<PendingGalleryAction>,
    pending_status: Arc<Mutex<Option<String>>>,
    status_msg: String,
    gallery_slot: Option<u8>,
    last_display_key: Option<StudioDisplayKey>,
}

#[derive(Default)]
struct StudioWinAction {
    minimize: bool,
    close: bool,
    invalidate: bool,
    start_drag: bool,
    capture: Option<bool>,
}

fn detect_project_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            if anc.join("firmware").is_dir() && anc.join("tools").is_dir() {
                return anc.to_path_buf();
            }
        }
    }
    if let Some(root) = std::env::var_os("CASE_SUBSCREEN_PROJECT_DIR") {
        return PathBuf::from(root);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned()
}

pub fn check_autostart_enabled() -> bool {
    let Some((ps, cmd)) = crate::tray::autostart_command("Check") else {
        return false;
    };
    Command::new(ps)
        .args(["-NoProfile", "-Command", &cmd])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "enabled")
}

fn format_file_mtime_local(meta: &fs::Metadata) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    use windows_sys::Win32::System::Time::FileTimeToSystemTime;
    let ft_u64 = meta.last_write_time();
    let utc = FILETIME {
        dwLowDateTime: (ft_u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ft_u64 >> 32) as u32,
    };
    let mut local = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut st = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    unsafe {
        if FileTimeToLocalFileTime(&utc, &mut local) == 0
            || FileTimeToSystemTime(&local, &mut st) == 0
        {
            return None;
        }
    }
    Some(format!(
        "{:02}-{:02} {:02}:{:02}",
        st.wMonth, st.wDay, st.wHour, st.wMinute
    ))
}

fn collect_inventory_blocking(project_root: &Path) -> InventorySnapshot {
    let com_ports = list_com_ports();

    let backups_dir = project_root.join("backups");
    let mut bins: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&backups_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case("bin"))
                .unwrap_or(false)
            {
                if !p.with_extension("bin.sha256").is_file()
                    || !p.with_extension("bin.txt").is_file()
                {
                    continue;
                }
                if let Ok(meta) = entry.metadata() {
                    let mt = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    bins.push((p, mt, meta.len()));
                }
            }
        }
    }
    bins.sort_by(|a, b| b.1.cmp(&a.1));
    let backup_count = bins.len();
    let (latest_backup, latest_backup_path) = if let Some((path, _, len)) = bins.first() {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("backup.bin")
            .to_string();
        (
            Some((name, (*len as f64) / (1024.0 * 1024.0))),
            Some(path.clone()),
        )
    } else {
        (None, None)
    };

    let fw_bin = project_root
        .join("firmware")
        .join("build")
        .join("case_subscreen_monitor.bin");
    let (firmware_kb, firmware_tag) = match fs::metadata(&fw_bin) {
        Ok(meta) => {
            let kb = (meta.len() as f64) / 1024.0;
            let sha8 = crate::windows_process::sha256_file_hex(&fw_bin)
                .map(|h| h.chars().take(8).collect::<String>());
            let mtime_str = format_file_mtime_local(&meta);
            let tag = match (sha8, mtime_str) {
                (Some(s), Some(t)) => Some(format!("SHA {s} · {t}")),
                (Some(s), None) => Some(format!("SHA {s}")),
                (None, Some(t)) => Some(t),
                (None, None) => None,
            };
            (Some(kb), tag)
        }
        Err(_) => (None, None),
    };
    let autostart_enabled = check_autostart_enabled();
    let installed_exe = crate::program_files().map(|p| p.join("Monolith").join("Monolith.exe"));
    let dev_release = project_root
        .join("target")
        .join("release")
        .join("Monolith.exe");
    let install_status = InstallStatus::from_paths(
        std::env::current_exe().ok(),
        installed_exe,
        Some(dev_release),
        crate::windows_process::sha256_file_hex,
    );

    InventorySnapshot {
        com_ports,
        backup_count,
        latest_backup,
        latest_backup_path,
        firmware_kb,
        firmware_tag,
        autostart_enabled,
        install_status,
    }
}

impl StudioRuntime {
    fn active_danger(&self, st: &SharedState) -> Option<DangerConfirm> {
        self.confirm_danger
            .filter(|d| d.matches(st))
            .map(|d| d.action)
    }

    fn arm_or_confirm_danger(
        &mut self,
        st: &SharedState,
        target: DangerConfirm,
        prompt: &str,
    ) -> bool {
        if self.active_danger(st) == Some(target) {
            self.confirm_danger = None;
            return true;
        }
        self.confirm_danger = st.gallery_manifest.map(|manifest| PendingGalleryAction {
            action: target,
            connection: st.connection,
            manifest,
            since: Instant::now(),
        });
        self.status_msg = prompt.to_string();
        false
    }

    fn launch_maintenance(&self, command: &str, directory: &Path) -> Result<(), String> {
        if MAINTENANCE_BUSY.swap(true, Ordering::AcqRel) {
            return Err("已有设备维护操作正在进行，请等待当前任务完成".into());
        }
        let (ack, ready) = mpsc::channel();
        if self.tx.send(ControlCmd::LeaseUsb(ack)).is_err() {
            MAINTENANCE_BUSY.store(false, Ordering::Release);
            return Err("采集线程不可用".into());
        }
        let command = command.to_owned();
        let directory = directory.to_path_buf();
        let tx = self.tx.clone();
        let hwnd_raw = self.hwnd.0 as isize;
        let pending = Arc::clone(&self.pending_status);
        thread::spawn(move || {
            let result = ready
                .recv_timeout(std::time::Duration::from_secs(10))
                .map_err(|_| "等候串口释放超时".to_string())
                .and_then(|lease| {
                    let result = crate::windows_process::maintenance(&command, &directory);
                    drop(lease);
                    result
                });
            MAINTENANCE_BUSY.store(false, Ordering::Release);
            let _ = tx.send(ControlCmd::RefreshInventory);
            let msg = match &result {
                Ok(()) => "设备维护终端已结束，正在重新扫描串口...".to_string(),
                Err(reason) => format!("设备维护未完成: {reason}"),
            };
            *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
            let hwnd = HWND(hwnd_raw as *mut _);
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let _ = PostMessageW(hwnd, WM_S_STATUS, WPARAM(0), LPARAM(0));
                }
            }
            if let Err(reason) = result {
                crate::windows_process::notice(&reason);
            }
        });
        Ok(())
    }

    /// Non-blocking inventory refresh: executes COM scan, backup folder scan, and `schtasks /Query`
    /// on a background thread so Studio's Win32 UI thread NEVER blocks (`AppHangB1`-proof).
    fn request_async_inventory(&self) {
        if self
            .inv_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let root = self.project_root.clone();
        let inv_box = Arc::clone(&self.inv_box);
        let inv_busy = Arc::clone(&self.inv_busy);
        let hwnd_raw = self.hwnd.0 as isize;
        thread::spawn(move || {
            let snap = collect_inventory_blocking(&root);
            *inv_box.lock().unwrap_or_else(|e| e.into_inner()) = snap;
            inv_busy.store(false, Ordering::Release);
            let hwnd = HWND(hwnd_raw as *mut _);
            unsafe {
                if IsWindow(hwnd).as_bool() {
                    let _ = PostMessageW(hwnd, WM_S_INVENTORY_READY, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    fn apply_inventory_snapshot(&mut self) {
        let snap = self
            .inv_box
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.com_ports = snap.com_ports;
        self.backup_count = snap.backup_count;
        self.latest_backup = snap.latest_backup;
        self.latest_backup_path = snap.latest_backup_path;
        self.firmware_kb = snap.firmware_kb;
        self.firmware_tag = snap.firmware_tag;
        self.autostart_enabled = snap.autostart_enabled;
        self.install_status = snap.install_status;

        if let Some(ref sel) = self.selected_port {
            if !self.com_ports.iter().any(|(p, _)| p == sel) {
                self.selected_port = None;
            }
        }
        if self.selected_port.is_none() {
            let linked = self
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .connected_port
                .clone();
            if let Some(ref lp) = linked {
                if self.com_ports.iter().any(|(p, _)| p == lp.as_ref()) {
                    self.selected_port = Some(lp.to_string());
                }
            }
            if self.selected_port.is_none() {
                let usb_ports: Vec<&String> = self
                    .com_ports
                    .iter()
                    .filter(|(_, is_usb)| *is_usb)
                    .map(|(p, _)| p)
                    .collect();
                if usb_ports.len() == 1 {
                    self.selected_port = Some(usb_ports[0].clone());
                } else if self.com_ports.len() == 1 {
                    self.selected_port = Some(self.com_ports[0].0.clone());
                }
            }
        }
        if self.status_msg.starts_with("正在后台刷新")
            || self.status_msg.starts_with("已触发后台 USB")
        {
            self.status_msg = if self.com_ports.is_empty() {
                "刷新完成 · 暂未检测到可用 COM 串口".to_string()
            } else {
                format!("刷新完成 · 检测到 {} 个可用 COM 串口", self.com_ports.len())
            };
        }
    }

    fn client_to_logical(&self, mx: i32, my: i32) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let cw = (rc.right - rc.left).max(1) as f32;
        let ch = (rc.bottom - rc.top).max(1) as f32;
        ((mx as f32) * STUDIO_W / cw, (my as f32) * STUDIO_H / ch)
    }

    fn select_source(&mut self, path: PathBuf) {
        if self.gallery_busy.load(Ordering::Acquire) || MAINTENANCE_BUSY.load(Ordering::Acquire) {
            return;
        }
        self.select_page(StudioPage::Gallery);
        self.confirm_danger = None;
        self.gallery_animated = crate::gallery_upload::is_animated_gif(&path);
        self.gallery_source = Some(path);
        let live = monolith_core::wire::GALLERY_CLIP_SLOT as u8;
        if self.gallery_animated {
            self.gallery_slot = Some(live);
        } else if self.gallery_slot == Some(live) {
            self.gallery_slot = None;
        }
        self.status_msg = "已选择素材，请核对目标后点击上传".into();
    }

    fn start_poster_upload(&mut self, st: &SharedState) {
        let Some(img_path) = self.gallery_source.clone() else {
            return;
        };
        let Some(manifest) = st.gallery_manifest else {
            return;
        };
        if st.connected_port.is_none()
            || self.gallery_busy.load(Ordering::Acquire)
            || MAINTENANCE_BUSY.load(Ordering::Acquire)
        {
            return;
        }
        let connection = st.connection;
        let is_gif = self.gallery_animated;
        let live = monolith_core::wire::GALLERY_CLIP_SLOT as u8;
        if is_gif != (self.gallery_slot == Some(live)) {
            self.status_msg = if is_gif {
                "动态 GIF 请选择 LIVE 槽位"
            } else {
                "静态图片请选择 01–10 或自动分配"
            }
            .into();
            return;
        }
        if let Some(slot) = self.gallery_slot {
            if occupied(manifest, slot) {
                let name = if slot == live {
                    "LIVE".into()
                } else {
                    format!("#{:02}", slot + 1)
                };
                if !self.arm_or_confirm_danger(
                    st,
                    DangerConfirm::ReplaceSlot(slot),
                    &format!("将覆盖槽位 {name}，请在 4 秒内再次点击确认覆盖"),
                ) {
                    return;
                }
            }
        } else if manifest.0 & 0x3ff == 0x3ff {
            self.status_msg = "没有空闲海报槽，请选择要替换的槽位".into();
            return;
        }
        self.confirm_danger = None;
        if self
            .gallery_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.status_msg = "画廊正忙，请等待当前传输完成".to_string();
            return;
        }
        let target_slot = if is_gif {
            None
        } else {
            self.gallery_slot.filter(|&s| s < 10)
        };
        let fname = shorten_middle(
            &img_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "image".into()),
            36,
        );
        self.status_msg = if is_gif {
            format!("正在处理动态壁纸 [{fname}]（准备完成后开始传输）...")
        } else if let Some(s) = target_slot {
            format!("正在处理静态海报 [{fname}] -> 目标槽位 #{:02}...", s + 1)
        } else {
            format!("正在处理静态海报 [{fname}] -> 自动分配空槽...")
        };

        let tx = self.tx.clone();
        let pending = Arc::clone(&self.pending_status);
        let busy = Arc::clone(&self.gallery_busy);
        let hwnd_raw = self.hwnd.0 as isize;
        thread::spawn(move || {
            let finish = {
                let pending = Arc::clone(&pending);
                let busy = Arc::clone(&busy);
                move |msg: String| {
                    busy.store(false, Ordering::Release);
                    *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                    let hwnd = HWND(hwnd_raw as *mut _);
                    unsafe {
                        if IsWindow(hwnd).as_bool() {
                            let _ = PostMessageW(hwnd, WM_S_STATUS, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            };
            use crate::serial_link::gallery::{submit_with_progress, Payload};
            let payload = if is_gif {
                match crate::gallery_upload::convert_gif_to_mclp_clip(&img_path) {
                    Ok((bin, frames, fps)) => Payload::Clip(bin, frames, fps),
                    Err(e) => {
                        finish(format!("GIF 动态壁纸转换失败: {e}"));
                        return;
                    }
                }
            } else {
                match crate::gallery_upload::convert_image_to_poster_jpeg(&img_path) {
                    Ok(bytes) => Payload::Static {
                        bytes,
                        slot: target_slot,
                    },
                    Err(e) => {
                        finish(format!("海报转换失败: {e}"));
                        return;
                    }
                }
            };
            let progress_report = {
                let pending = Arc::clone(&pending);
                Box::new(move |slot: u8, pct: u8| {
                    let msg = if slot == monolith_core::wire::GALLERY_CLIP_SLOT as u8 {
                        format!("正在上传 LIVE 动态壁纸... {pct}%")
                    } else {
                        format!("正在上传海报至槽位 #{:02}... {pct}%", slot + 1)
                    };
                    *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                    let hwnd = HWND(hwnd_raw as *mut _);
                    unsafe {
                        if IsWindow(hwnd).as_bool() {
                            let _ = PostMessageW(hwnd, WM_S_STATUS, WPARAM(0), LPARAM(0));
                        }
                    }
                })
            };
            let res = submit_with_progress(&tx, connection, payload, progress_report);
            match res {
                Ok(ok_msg) => finish(ok_msg),
                Err(err) => finish(format!("画廊上传失败: {err}")),
            }
        });
    }

    fn start_clear_gallery(&mut self, connection: u64, port: Arc<str>) {
        if self
            .gallery_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.status_msg = "画廊正忙，请等待当前操作完成".to_string();
            return;
        }
        self.status_msg = "正在清空副屏画廊...".to_string();
        let tx = self.tx.clone();
        let pending = Arc::clone(&self.pending_status);
        let busy = Arc::clone(&self.gallery_busy);
        let hwnd_raw = self.hwnd.0 as isize;
        thread::spawn(move || {
            let finish = |msg: String| {
                busy.store(false, Ordering::Release);
                *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                let hwnd = HWND(hwnd_raw as *mut _);
                unsafe {
                    if IsWindow(hwnd).as_bool() {
                        let _ = PostMessageW(hwnd, WM_S_STATUS, WPARAM(0), LPARAM(0));
                    }
                }
            };
            use crate::serial_link::gallery::{submit, Payload};
            match submit(&tx, connection, Payload::Clear(port)) {
                Ok(msg) => finish(msg),
                Err(e) => finish(format!("清空失败: {e}")),
            }
        });
    }

    fn apply_slider(&mut self, which: DragSlider, lx: f32) {
        match which {
            DragSlider::CpuAlert => {
                let frac = ((lx - SLIDER_CPU_ALERT.x) / SLIDER_CPU_ALERT.w).clamp(0.0, 1.0);
                let next_cpu = (60.0 + frac * 40.0).round() as u8;
                let _ = self.tx.send(ControlCmd::SetCpuAlert(next_cpu));
            }
            DragSlider::GpuAlert => {
                let frac = ((lx - SLIDER_GPU_ALERT.x) / SLIDER_GPU_ALERT.w).clamp(0.0, 1.0);
                let next_gpu = (60.0 + frac * 40.0).round() as u8;
                let _ = self.tx.send(ControlCmd::SetGpuAlert(next_gpu));
            }
            DragSlider::Brightness => {
                let frac = ((lx - SLIDER_BRIGHTNESS.x) / SLIDER_BRIGHTNESS.w).clamp(0.0, 1.0);
                let next_b = (15.0 + frac * 85.0).round() as u8;
                let _ = self.tx.send(ControlCmd::SetBrightness(next_b));
            }
            DragSlider::None => {}
        }
    }

    fn sync_subscriptions(&self, window_active: bool) {
        let meta = self.page.meta();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let want_preview = window_active && meta.needs_preview;
        st.audio_visible = window_active && self.page == StudioPage::Audio;
        st.perf_wanted = window_active && self.page == StudioPage::Monitor;
        if !st.perf_wanted {
            st.device_perf = None;
        }
        st.preview_wanted = want_preview;
        if !want_preview && st.preview.is_some() {
            st.preview = None;
            st.preview_revision = st.preview_revision.wrapping_add(1);
        }
        let want_gallery = window_active && meta.needs_gallery;
        if want_gallery && !st.gallery_visible {
            st.gallery_refresh = true;
        }
        st.gallery_visible = want_gallery;
    }

    fn select_page(&mut self, page: StudioPage) -> bool {
        if self.page == page {
            return false;
        }
        self.page = page;
        self.dragging = DragSlider::None;
        self.confirm_danger = None;
        let active = unsafe { !self.hwnd.0.is_null() && !IsIconic(self.hwnd).as_bool() };
        self.sync_subscriptions(active);
        if page.meta().needs_inventory && !self.hwnd.0.is_null() {
            self.request_async_inventory();
        }
        true
    }

    pub(super) fn action_set_mode(&self, mode: u8) -> bool {
        self.tx.send(ControlCmd::SetMode(mode.min(4))).is_ok()
    }

    pub(super) fn action_show_gallery_slot(&self, slot: u8) -> bool {
        self.tx.send(ControlCmd::ShowGallerySlot(slot)).is_ok()
    }

    pub(super) fn action_set_face(&self, face: u8) -> bool {
        self.tx.send(ControlCmd::SetPage(face.min(3))).is_ok()
    }

    pub(super) fn action_set_accent(&self, rgb: u32) -> bool {
        self.tx.send(ControlCmd::SetAccent(rgb)).is_ok()
    }

    pub(super) fn action_set_auto_pilot(&self, enabled: bool) -> bool {
        self.tx.send(ControlCmd::SetAutoPilot(enabled)).is_ok()
    }

    pub(super) fn action_set_idle(&self, seconds: u16) -> bool {
        self.tx.send(ControlCmd::SetIdle(seconds)).is_ok()
    }

    pub(super) fn action_set_light_theme(&self, light: bool) -> bool {
        self.tx.send(ControlCmd::SetLightTheme(light)).is_ok()
    }

    pub(super) fn action_set_rot180(&mut self, rot180: bool) -> bool {
        self.status_msg = if rot180 {
            "已切换副屏为 180° 倒装（PPA 硬件零开销）".to_string()
        } else {
            "已恢复副屏为 0° 正装方向".to_string()
        };
        self.tx.send(ControlCmd::SetRot180(rot180)).is_ok()
    }

    pub(super) fn action_set_demo(&self, demo: bool) -> bool {
        self.tx.send(ControlCmd::SetDemo(demo)).is_ok()
    }

    pub(super) fn action_rescan_usb(&mut self) -> bool {
        let ok = self.tx.send(ControlCmd::RescanUsb).is_ok();
        self.request_async_inventory();
        self.status_msg = "已触发后台 USB 串口重扫...".to_string();
        ok
    }

    pub(super) fn action_toggle_taskbar(&self) -> bool {
        self.tx.send(ControlCmd::ToggleTaskbar).is_ok()
    }

    pub(super) fn action_set_taskbar_hide_fs(&self, hide: bool) -> bool {
        self.tx
            .send(ControlCmd::SetTaskbarHideFullscreen(hide))
            .is_ok()
    }

    pub(super) fn action_set_taskbar_style(&self, style: u8) -> bool {
        self.tx.send(ControlCmd::SetTaskbarStyle(style % 3)).is_ok()
    }

    pub(super) fn action_delete_selected_gallery(&mut self, st: &SharedState) -> bool {
        if self.gallery_busy.load(Ordering::Acquire) {
            self.status_msg = "画廊正忙，请等待当前操作完成".to_string();
            return true;
        }
        let Some(port) = &st.connected_port else {
            self.confirm_danger = None;
            self.status_msg = "副屏未连接，无法删除画廊素材".to_string();
            return true;
        };
        let Some(slot) = self.gallery_slot else {
            self.confirm_danger = None;
            self.status_msg = "请先点击上方要删除的海报槽位 (01–10) 或 LIVE 动图槽".to_string();
            return true;
        };
        let is_clip = slot == monolith_core::wire::GALLERY_CLIP_SLOT as u8;
        if !st.gallery_manifest.is_some_and(|m| occupied(m, slot)) {
            self.confirm_danger = None;
            self.status_msg = if is_clip {
                "LIVE 动态壁纸槽当前为空，无需删除".to_string()
            } else {
                format!("海报槽位 #{:02} 当前为空，无需删除", slot + 1)
            };
            return true;
        }
        let prompt = if is_clip {
            "再次点击“确认删除?”将移除 LIVE 动态壁纸（4 秒内有效，切页自动取消）".to_string()
        } else {
            format!(
                "再次点击“确认删除?”将移除槽位 #{:02} 海报（4 秒内有效，切页自动取消）",
                slot + 1
            )
        };
        if !self.arm_or_confirm_danger(st, DangerConfirm::DeleteSlot(slot), &prompt) {
            return true;
        }
        if self
            .gallery_busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.status_msg = "画廊正忙，请等待当前操作完成".to_string();
            return true;
        }
        self.status_msg = if is_clip {
            "正在删除 LIVE 动态壁纸...".to_string()
        } else {
            format!("正在删除槽位 #{:02} 的海报...", slot + 1)
        };
        let connection = st.connection;
        let port = port.clone();
        let tx = self.tx.clone();
        let pending = Arc::clone(&self.pending_status);
        let busy = Arc::clone(&self.gallery_busy);
        let hwnd_raw = self.hwnd.0 as isize;
        thread::spawn(move || {
            let finish = |msg: String| {
                busy.store(false, Ordering::Release);
                *pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
                let hwnd = HWND(hwnd_raw as *mut _);
                unsafe {
                    if IsWindow(hwnd).as_bool() {
                        let _ = PostMessageW(hwnd, WM_S_STATUS, WPARAM(0), LPARAM(0));
                    }
                }
            };
            use crate::serial_link::gallery::{submit, Payload};
            match submit(&tx, connection, Payload::Delete { slot, port }) {
                Ok(msg) => finish(msg),
                Err(e) => finish(format!("删除失败: {e}")),
            }
        });
        true
    }

    pub(super) fn action_clear_gallery_confirmed(&mut self, st: &SharedState) -> bool {
        if self.gallery_busy.load(Ordering::Acquire) {
            self.status_msg = "画廊正忙，请等待当前操作完成".to_string();
            return true;
        }
        let Some(port) = &st.connected_port else {
            self.confirm_danger = None;
            self.status_msg = "副屏未连接，无法清空画廊".to_string();
            return true;
        };
        if !st
            .gallery_manifest
            .is_some_and(|(mask, clip)| mask != 0 || clip)
        {
            self.confirm_danger = None;
            self.status_msg = "画廊当前已为空，无需清空".to_string();
            return true;
        }
        if !self.arm_or_confirm_danger(
            st,
            DangerConfirm::ClearGallery,
            "再次点击“确认清空?”将移除副屏全部静态海报与动态壁纸（4 秒内有效）",
        ) {
            return true;
        }
        // Use the snapshot from the click. The serial worker validates this generation again.
        self.start_clear_gallery(st.connection, port.clone());
        true
    }

    pub(super) fn action_refresh_gallery_manifest(&self, connected: bool) -> bool {
        if !connected {
            return false;
        }
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .gallery_refresh = true;
        true
    }

    pub(super) fn action_device(&self, act: String) -> bool {
        self.tx.send(ControlCmd::DeviceAction(act)).is_ok()
    }

    pub(super) fn action_refresh_ai(&self) -> bool {
        self.tx.send(ControlCmd::RefreshAi).is_ok()
    }

    fn handle_left_down(&mut self, mx: i32, my: i32) -> StudioWinAction {
        let (lx, ly) = self.client_to_logical(mx, my);
        let mut act = StudioWinAction::default();

        // Top bar buttons
        if BTN_MINIMIZE.contains(lx, ly) {
            act.minimize = true;
            return act;
        }
        if BTN_CLOSE.contains(lx, ly) {
            act.close = true;
            return act;
        }
        if ly <= TOP_H {
            act.start_drag = true;
            return act;
        }

        // Left rail tab switching (unified page entry point)
        for meta in &StudioPage::ALL {
            if meta.page.rail_rect().contains(lx, ly) {
                act.invalidate = self.select_page(meta.page);
                return act;
            }
        }

        let st = self.state.lock().unwrap_or_else(|e| e.into_inner()).clone();

        match self.page {
            StudioPage::Display => {
                // 5-Mode Dock pills (MON / AUD / GAL / AI / TKN)
                for i in 0..5 {
                    if mode_pill_rect(i).contains(lx, ly) {
                        act.invalidate = self.action_set_mode(i as u8);
                        return act;
                    }
                }
                // Watchfaces (inside MON)
                for i in 0..4 {
                    if face_rect(i).contains(lx, ly) {
                        act.invalidate = self.action_set_face(i as u8);
                        return act;
                    }
                }
                // Accent swatches
                for (i, (rgb, _)) in ACCENT_PRESETS.iter().enumerate() {
                    if accent_rect(i).contains(lx, ly) {
                        act.invalidate = self.action_set_accent(*rgb);
                        return act;
                    }
                }
                // Sliders
                if SLIDER_CPU_ALERT.contains(lx, ly) {
                    self.dragging = DragSlider::CpuAlert;
                    self.apply_slider(DragSlider::CpuAlert, lx);
                    act.capture = Some(true);
                    act.invalidate = true;
                    return act;
                }
                if SLIDER_GPU_ALERT.contains(lx, ly) {
                    self.dragging = DragSlider::GpuAlert;
                    self.apply_slider(DragSlider::GpuAlert, lx);
                    act.capture = Some(true);
                    act.invalidate = true;
                    return act;
                }
                if SLIDER_BRIGHTNESS.contains(lx, ly) {
                    self.dragging = DragSlider::Brightness;
                    self.apply_slider(DragSlider::Brightness, lx);
                    act.capture = Some(true);
                    act.invalidate = true;
                    return act;
                }
                // Taskbar Pixel Bar controls (unified command path, reflected by actual state)
                if TOGGLE_TASKBAR.contains(lx, ly) {
                    act.invalidate = self.action_toggle_taskbar();
                    return act;
                }
                if TOGGLE_TASKBAR_FS.contains(lx, ly) {
                    act.invalidate = self.action_set_taskbar_hide_fs(!st.taskbar_hide_fullscreen);
                    return act;
                }
                if BTN_TASKBAR_STYLE.contains(lx, ly) {
                    act.invalidate = self.action_set_taskbar_style((st.taskbar_style + 1) % 3);
                    return act;
                }
                // Toggles
                if TOGGLE_AUTO_PILOT.contains(lx, ly) {
                    act.invalidate = self.action_set_auto_pilot(!st.auto_pilot);
                    return act;
                }
                if TOGGLE_LIGHT_THEME.contains(lx, ly) {
                    act.invalidate = self.action_set_light_theme(!st.light_theme);
                    return act;
                }
                if TOGGLE_DEMO.contains(lx, ly) {
                    act.invalidate = self.action_set_demo(!st.demo_mode);
                    return act;
                }
            }
            StudioPage::Monitor => {
                if BTN_RESCAN_USB.contains(lx, ly) {
                    act.invalidate = self.action_rescan_usb();
                    return act;
                }
                if BTN_ELEVATE_ADMIN.contains(lx, ly) {
                    if !self.is_admin {
                        relaunch_elevated_async(self.tx.clone(), true);
                        self.status_msg =
                            "已弹出 UAC 提权确认（同意后仅提升硬件采集权限）".to_string();
                        act.invalidate = true;
                    } else {
                        act.invalidate = self.action_set_rot180(!st.rot180);
                    }
                    return act;
                }
            }
            StudioPage::Maintenance => {
                if MAINTENANCE_BUSY.load(Ordering::Acquire)
                    || self.gallery_busy.load(Ordering::Acquire)
                {
                    return act;
                }
                if BTN_REFRESH_PORTS.contains(lx, ly) {
                    self.request_async_inventory();
                    self.status_msg = "正在后台刷新串口与备份清单...".to_string();
                    act.invalidate = true;
                    return act;
                }
                for (i, (port, _)) in self.com_ports.iter().take(5).enumerate() {
                    if port_pill_rect(i).contains(lx, ly) {
                        self.selected_port = Some(port.clone());
                        self.status_msg = format!("已选中目标串口: {}", port);
                        act.invalidate = true;
                        return act;
                    }
                }
                if BTN_BACKUP_FLASH.contains(lx, ly) {
                    if let Some(port) = self.selected_port.clone() {
                        let script = self
                            .project_root
                            .join("tools")
                            .join("backup_factory_flash.ps1");
                        if script.exists() {
                            let cmd = format!(
                                "& '{}' -Port '{}'; Write-Host ''; Read-Host '备份完成，按回车键关闭窗口' | Out-Null",
                                script.display().to_string().replace('\'', "''"),
                                port
                            );
                            match self.launch_maintenance(&cmd, &self.project_root) {
                                Ok(()) => {
                                    self.status_msg = format!(
                                        "正在交接串口并启动原厂备份 ({}) — 请在弹出的终端中查看进度",
                                        port
                                    );
                                }
                                Err(e) => self.status_msg = e,
                            }
                        } else {
                            self.status_msg = format!("未找到备份脚本: {}", script.display());
                        }
                    } else {
                        self.status_msg = "请先连接 ESP32-P4 并选择一个 COM 串口".to_string();
                    }
                    act.invalidate = true;
                    return act;
                }
                if BTN_RESTORE_FLASH.contains(lx, ly) {
                    if let Some(port) = self.selected_port.clone() {
                        let script = self
                            .project_root
                            .join("tools")
                            .join("restore_factory_flash.ps1");
                        if script.exists() {
                            let backups_dir = self
                                .project_root
                                .join("backups")
                                .display()
                                .to_string()
                                .replace('\'', "''");
                            let cmd = format!(
                                "Add-Type -AssemblyName System.Windows.Forms; $picker=New-Object Windows.Forms.OpenFileDialog; \
                                 $picker.Filter='Flash backup (*.bin)|*.bin'; \
                                 if (Test-Path -LiteralPath '{backups_dir}') {{ $picker.InitialDirectory='{backups_dir}' }}; \
                                 if ($picker.ShowDialog() -eq 'OK') {{ & '{}' -Port '{}' -BackupFile $picker.FileName; Write-Host ''; Read-Host '恢复流程结束，按回车键关闭窗口' | Out-Null }}",
                                script.display().to_string().replace('\'', "''"),
                                port
                            );
                            match self.launch_maintenance(&cmd, &self.project_root) {
                                Ok(()) => {
                                    self.status_msg = format!(
                                        "正在交接串口并准备恢复 ({}) — 请在终端中确认",
                                        port
                                    );
                                }
                                Err(e) => self.status_msg = e,
                            }
                        } else {
                            self.status_msg = format!("未找到恢复脚本: {}", script.display());
                        }
                    } else {
                        self.status_msg = "请先连接 ESP32-P4 并选择一个 COM 串口".to_string();
                    }
                    act.invalidate = true;
                    return act;
                }
                if BTN_FLASH_MONOLITH.contains(lx, ly) && self.firmware_kb.is_some() {
                    if let Some(port) = self.selected_port.clone() {
                        let flash_script =
                            self.project_root.join("tools").join("flash_monolith.ps1");
                        if flash_script.is_file() {
                            let cmd = format!(
                                "& '{}' -Port '{}' -Interactive; Write-Host ''; Read-Host '按回车键关闭窗口' | Out-Null",
                                flash_script.display().to_string().replace('\'', "''"),
                                port
                            );
                            match self.launch_maintenance(&cmd, &self.project_root) {
                                Ok(()) => {
                                    self.status_msg = format!(
                                        "正在交接串口并启动 Monolith 刷机/OTA ({}) — 请在终端查看进度",
                                        port
                                    );
                                }
                                Err(e) => self.status_msg = e,
                            }
                        } else {
                            self.status_msg =
                                format!("未找到安全刷写脚本 {}", flash_script.display());
                        }
                    } else {
                        self.status_msg = "请先连接 ESP32-P4 并选择一个 COM 串口".to_string();
                    }
                    act.invalidate = true;
                    return act;
                }
                if BTN_UPDATE_INSTALL.contains(lx, ly) && self.install_status.update_available() {
                    if let (Some(src), Some(hash)) = (
                        self.install_status.candidate_path.clone(),
                        self.install_status.candidate_hash.clone(),
                    ) {
                        let old_short =
                            short_hash(self.install_status.installed_hash.as_deref()).to_string();
                        let new_short = short_hash(Some(&hash)).to_string();
                        let enable_auto = self.autostart_enabled;
                        let pending = Arc::clone(&self.pending_status);
                        let hwnd_raw = self.hwnd.0 as isize;
                        thread::spawn(move || {
                            let prompt = format!(
                                "确认将新构建原子部署到 Program Files 并热重启？\n\n源文件: {}\n目标: C:\\Program Files\\Monolith\\Monolith.exe\n版本变更: {} -> {}\nSHA-256: {}",
                                src.display(),
                                old_short,
                                new_short,
                                hash
                            );
                            if crate::windows_process::confirm(&prompt) {
                                run_deploy_update_script(src, hash, enable_auto, true);
                            } else {
                                *pending.lock().unwrap_or_else(|e| e.into_inner()) =
                                    Some("已取消安装件更新".to_string());
                                let hwnd = HWND(hwnd_raw as *mut _);
                                unsafe {
                                    if IsWindow(hwnd).as_bool() {
                                        let _ =
                                            PostMessageW(hwnd, WM_S_STATUS, WPARAM(0), LPARAM(0));
                                    }
                                }
                            }
                        });
                        self.status_msg = format!(
                            "等待确认更新安装件 ({} -> {})，确认后将校验哈希并无缝热重启",
                            short_hash(self.install_status.installed_hash.as_deref()),
                            short_hash(self.install_status.candidate_hash.as_deref())
                        );
                    }
                    act.invalidate = true;
                    return act;
                }
                if BTN_AUTOSTART_ON.contains(lx, ly) && !self.autostart_enabled {
                    run_autostart_script(true);
                    self.status_msg =
                        "已请求注册开机静默自启任务（若弹出 UAC 请允许，约 2 秒后自动刷新）"
                            .to_string();
                    act.invalidate = true;
                    return act;
                }
                if BTN_AUTOSTART_OFF.contains(lx, ly) && self.autostart_enabled {
                    run_autostart_script(false);
                    self.status_msg = "已请求移除开机自启任务（约 2 秒后自动刷新状态）".to_string();
                    act.invalidate = true;
                    return act;
                }
            }
            _ => {
                act.invalidate = self.dashboard_click(&st, lx, ly);
            }
        }

        act
    }
}

thread_local! {
    static STUDIO_RT: RefCell<Option<StudioRuntime>> = const { RefCell::new(None) };
}

// Clean read-only view for rendering without overlapping &mut renderer / &StudioRuntime borrows
struct StudioView<'a> {
    page: StudioPage,
    hover: Option<(f32, f32)>,
    is_admin: bool,
    com_ports: &'a [(String, bool)],
    selected_port: Option<&'a str>,
    project_root: &'a Path,
    backup_count: usize,
    latest_backup: Option<(&'a str, f64)>,
    firmware_kb: Option<f64>,
    firmware_tag: Option<&'a str>,
    autostart_enabled: bool,
    install_status: &'a InstallStatus,
    status_msg: &'a str,
    gallery_slot: Option<u8>,
    gallery_busy: bool,
    gallery_source: Option<&'a str>,
    danger_confirm: Option<DangerConfirm>,
    maintenance_busy: bool,
}

unsafe fn apply_studio_action(hwnd: HWND, act: StudioWinAction) {
    if let Some(cap) = act.capture {
        if cap {
            let _ = SetCapture(hwnd);
        } else {
            let _ = ReleaseCapture();
        }
    }
    if act.start_drag {
        let _ = ReleaseCapture();
        SendMessageW(
            hwnd,
            WM_NCLBUTTONDOWN,
            WPARAM(HTCAPTION as usize),
            LPARAM(0),
        );
    }
    if act.minimize {
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
    }
    if act.close {
        let _ = DestroyWindow(hwnd);
        return;
    }
    if act.invalidate {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

unsafe extern "system" fn studio_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            // ALWAYS BeginPaint + EndPaint unconditionally so Win32 never enters an infinite WM_PAINT loop.
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            STUDIO_RT.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_mut() {
                        let mut rc = RECT::default();
                        let _ = GetClientRect(rt.hwnd, &mut rc);
                        let w = (rc.right - rc.left).max(1) as u32;
                        let h = (rc.bottom - rc.top).max(1) as u32;
                        let st = rt.state.lock().unwrap_or_else(|e| e.into_inner()).clone();
                        rt.last_display_key = Some(StudioDisplayKey::from_state(rt.page, &st));
                        let view = StudioView {
                            page: rt.page,
                            hover: rt.hover,
                            is_admin: rt.is_admin,
                            com_ports: &rt.com_ports,
                            selected_port: rt.selected_port.as_deref(),
                            project_root: &rt.project_root,
                            backup_count: rt.backup_count,
                            latest_backup: rt.latest_backup.as_ref().map(|(n, m)| (n.as_str(), *m)),
                            firmware_kb: rt.firmware_kb,
                            firmware_tag: rt.firmware_tag.as_deref(),
                            autostart_enabled: rt.autostart_enabled,
                            install_status: &rt.install_status,
                            status_msg: &rt.status_msg,
                            gallery_slot: rt.gallery_slot,
                            gallery_busy: rt.gallery_busy.load(Ordering::Acquire)
                                || MAINTENANCE_BUSY.load(Ordering::Acquire),
                            gallery_source: rt.gallery_source.as_deref().and_then(Path::to_str),
                            danger_confirm: rt.active_danger(&st),
                            maintenance_busy: MAINTENANCE_BUSY.load(Ordering::Acquire)
                                || rt.gallery_busy.load(Ordering::Acquire),
                        };
                        rt.renderer.draw_view(rt.hwnd, w, h, &view, &st);
                    }
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if lparam.0 != 0 {
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    (suggested.right - suggested.left).max(1),
                    (suggested.bottom - suggested.top).max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_SIZE => {
            let minimized = wparam.0 == 1 || IsIconic(hwnd).as_bool();
            STUDIO_RT.with(|c| {
                if let Ok(g) = c.try_borrow() {
                    if let Some(rt) = g.as_ref() {
                        rt.sync_subscriptions(!minimized);
                    }
                }
            });
            if minimized {
                let _ = windows::Win32::UI::WindowsAndMessaging::KillTimer(hwnd, TIMER_REFRESH_ID);
            } else {
                SetTimer(hwnd, TIMER_REFRESH_ID, 500, None);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_REFRESH_ID && !IsIconic(hwnd).as_bool() {
                let need_inv = STUDIO_RT.with(|cell| {
                    cell.try_borrow_mut()
                        .ok()
                        .and_then(|mut g| {
                            let rt = g.as_mut()?;
                            let expired_confirm = rt.confirm_danger.is_some_and(|d| {
                                !d.matches(&rt.state.lock().unwrap_or_else(|e| e.into_inner()))
                            });
                            if expired_confirm {
                                rt.confirm_danger = None;
                                rt.status_msg = "确认已失效，请重新核对目标".into();
                            }
                            let key = {
                                let st = rt.state.lock().unwrap_or_else(|e| e.into_inner());
                                StudioDisplayKey::from_state(rt.page, &st)
                            };
                            if expired_confirm || rt.last_display_key.as_ref() != Some(&key) {
                                rt.last_display_key = Some(key);
                                Some(true)
                            } else {
                                Some(false)
                            }
                        })
                        .unwrap_or(false)
                });
                if need_inv {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_S_STATE_SYNC => {
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_S_REFRESH => {
            STUDIO_RT.with(|cell| {
                if let Ok(g) = cell.try_borrow() {
                    if let Some(rt) = g.as_ref() {
                        rt.request_async_inventory();
                    }
                }
            });
            LRESULT(0)
        }
        WM_S_INVENTORY_READY => {
            STUDIO_RT.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(rt) = g.as_mut() {
                        rt.apply_inventory_snapshot();
                    }
                }
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_S_STATUS => {
            STUDIO_RT.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(rt) = g.as_mut() {
                        if let Some(msg) = rt
                            .pending_status
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .take()
                        {
                            rt.status_msg = msg;
                        }
                    }
                }
            });
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_S_FOCUS => {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            STUDIO_RT.with(|cell| {
                if let Ok(g) = cell.try_borrow() {
                    if let Some(rt) = g.as_ref() {
                        rt.sync_subscriptions(true);
                    }
                }
            });
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mx = (lparam.0 & 0xFFFF) as i16 as i32;
            let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let act = STUDIO_RT.with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| g.as_mut().map(|rt| rt.handle_left_down(mx, my)))
                    .unwrap_or_default()
            });
            apply_studio_action(hwnd, act);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mx = (lparam.0 & 0xFFFF) as i16 as i32;
            let my = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (need_track, act) = STUDIO_RT.with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        let rt = g.as_mut()?;
                        let need_track = !rt.tracking_leave;
                        rt.tracking_leave = true;
                        let (lx, ly) = rt.client_to_logical(mx, my);
                        rt.hover = Some((lx, ly));
                        let is_drag = rt.dragging != DragSlider::None;
                        if is_drag {
                            let which = rt.dragging;
                            rt.apply_slider(which, lx);
                        }
                        // Throttle non-drag hover repaints to <=60Hz (safe for 1000Hz-8000Hz gaming mice)
                        let should_inv =
                            is_drag || rt.last_hover_inv.elapsed() >= Duration::from_millis(16);
                        if should_inv {
                            rt.last_hover_inv = Instant::now();
                        }
                        Some((
                            need_track,
                            StudioWinAction {
                                invalidate: should_inv,
                                ..Default::default()
                            },
                        ))
                    })
                    .unwrap_or((false, StudioWinAction::default()))
            });
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            apply_studio_action(hwnd, act);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let had_hover = STUDIO_RT.with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        let rt = g.as_mut()?;
                        rt.tracking_leave = false;
                        Some(rt.hover.take().is_some())
                    })
                    .unwrap_or(false)
            });
            if had_hover {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let act = STUDIO_RT.with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        let rt = g.as_mut()?;
                        if rt.dragging != DragSlider::None {
                            rt.dragging = DragSlider::None;
                            Some(StudioWinAction {
                                capture: Some(false),
                                invalidate: true,
                                ..Default::default()
                            })
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default()
            });
            apply_studio_action(hwnd, act);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            STUDIO_RT.with(|cell| {
                if let Ok(mut g) = cell.try_borrow_mut() {
                    if let Some(rt) = g.as_mut() {
                        rt.dragging = DragSlider::None;
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            let act = STUDIO_RT.with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut g| {
                        let rt = g.as_mut()?;
                        let mut a = StudioWinAction::default();
                        if let Some(page) = StudioPage::from_vk(vk) {
                            a.invalidate = rt.select_page(page);
                        } else if vk == 0x1B {
                            a.close = true;
                        }
                        Some(a)
                    })
                    .unwrap_or_default()
            });
            apply_studio_action(hwnd, act);
            LRESULT(0)
        }
        0x0233 => {
            // WM_DROPFILES: drag & drop any JPG/PNG/BMP/WEBP straight onto Monolith Studio!
            use windows::Win32::UI::Shell::{DragFinish, DragQueryFileW, HDROP};
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            let mut dropped_path: Option<PathBuf> = None;
            if count > 0 {
                let mut buf = vec![0u16; 1024];
                let len = DragQueryFileW(hdrop, 0, Some(&mut buf)) as usize;
                if len > 0 {
                    dropped_path = Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
                }
            }
            DragFinish(hdrop);
            if let Some(path) = dropped_path {
                STUDIO_RT.with(|cell| {
                    if let Ok(mut g) = cell.try_borrow_mut() {
                        if let Some(rt) = g.as_mut() {
                            rt.select_source(path);
                        }
                    }
                });
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_CLOSE | WM_S_QUIT => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            STUDIO_RT.with(|cell| {
                if let Ok(mut guard) = cell.try_borrow_mut() {
                    if let Some(rt) = guard.as_ref() {
                        rt.sync_subscriptions(false);
                        rt.hwnd_slot.store(0, Ordering::Release);
                    }
                    *guard = None;
                }
            });
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn run_studio_thread(
    hwnd_slot: Arc<AtomicIsize>,
    spawning_slot: Arc<AtomicBool>,
    state: Arc<Mutex<SharedState>>,
    tx: mpsc::Sender<ControlCmd>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let renderer = match StudioRenderer::new() {
        Ok(r) => r,
        Err(_) => {
            spawning_slot.store(false, Ordering::Release);
            unsafe { CoUninitialize() };
            return;
        }
    };

    let dpi = unsafe { GetDpiForSystem().max(96) };
    let win_w = ((STUDIO_W * (dpi as f32)) / 96.0).round() as i32;
    let win_h = ((STUDIO_H * (dpi as f32)) / 96.0).round() as i32;

    let hwnd = unsafe {
        let hinst_raw =
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let hinst = HINSTANCE(hinst_raw as *mut _);
        let icon_big = LoadImageW(
            hinst,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
            LR_SHARED | LR_DEFAULTSIZE,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or_default();
        let icon_sm = LoadImageW(
            hinst,
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        )
        .ok()
        .map(|h| HICON(h.0))
        .unwrap_or(icon_big);

        let cls_name = w!("CaseSubscreenMonolithStudio");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(studio_wnd_proc),
            hInstance: hinst,
            hIcon: icon_big,
            hIconSm: icon_sm,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: cls_name,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);

        let scr_w = GetSystemMetrics(SM_CXSCREEN).max(1024);
        let scr_h = GetSystemMetrics(SM_CYSCREEN).max(700);
        let x = ((scr_w - win_w) / 2).max(20);
        let y = ((scr_h - win_h) / 2).max(20);

        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            cls_name,
            w!("MONOLITH STUDIO"),
            WS_POPUP | WS_MINIMIZEBOX,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            hinst,
            None,
        ) else {
            spawning_slot.store(false, Ordering::Release);
            CoUninitialize();
            return;
        };

        if !icon_big.0.is_null() {
            SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(icon_big.0 as isize),
            );
        }
        if !icon_sm.0.is_null() {
            SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(icon_sm.0 as isize),
            );
        }

        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
        windows::Win32::UI::Shell::DragAcceptFiles(hwnd, true);
        hwnd
    };

    let rt = StudioRuntime {
        hwnd,
        hwnd_slot: Arc::clone(&hwnd_slot),
        state,
        tx,
        renderer,
        page: StudioPage::Overview,
        hover: None,
        tracking_leave: false,
        last_hover_inv: Instant::now(),
        dragging: DragSlider::None,
        is_admin: crate::collector::broker::parent().is_some(),
        com_ports: Vec::new(),
        selected_port: None,
        project_root: detect_project_root(),
        backup_count: 0,
        latest_backup: None,
        latest_backup_path: None,
        firmware_kb: None,
        firmware_tag: None,
        autostart_enabled: false,
        install_status: InstallStatus::default(),
        inv_box: Arc::new(Mutex::new(InventorySnapshot::default())),
        inv_busy: Arc::new(AtomicBool::new(false)),
        gallery_busy: Arc::new(AtomicBool::new(false)),
        gallery_source: None,
        gallery_animated: false,
        confirm_danger: None,
        pending_status: Arc::new(Mutex::new(None)),
        status_msg: "已就绪 · 可拖入图片或 GIF，核对后点击上传".to_string(),
        gallery_slot: None,
        last_display_key: None,
    };
    rt.sync_subscriptions(true);
    rt.request_async_inventory();

    STUDIO_RT.with(|cell| {
        *cell.borrow_mut() = Some(rt);
    });

    hwnd_slot.store(hwnd.0 as isize, Ordering::Release);
    spawning_slot.store(false, Ordering::Release);

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
        let _ = SetTimer(hwnd, TIMER_REFRESH_ID, 500, None);

        let mut msg = MSG::default();
        if crate::ui_threads::closing() {
            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Complete resource release on window close
    let _ = hwnd_slot.compare_exchange(hwnd.0 as isize, 0, Ordering::AcqRel, Ordering::Acquire);
    STUDIO_RT.with(|cell| {
        if let Ok(mut g) = cell.try_borrow_mut() {
            *g = None;
        }
    });
    unsafe { CoUninitialize() };
}

#[cfg(test)]
mod deploy_tests {
    use super::*;

    #[test]
    fn install_status_detects_dev_and_installed_updates() {
        let pf = PathBuf::from(r"C:\Program Files\Monolith\Monolith.exe");
        let dev = PathBuf::from(r"D:\Project\Monolith\target\release\Monolith.exe");

        // 1. Running from Program Files, newer dev build exists
        let st =
            InstallStatus::from_paths(Some(pf.clone()), Some(pf.clone()), Some(dev.clone()), |p| {
                if p == pf {
                    Some("AAAA1111".into())
                } else {
                    Some("BBBB2222".into())
                }
            });
        assert!(st.running_in_install_dir);
        assert!(st.update_available());
        assert_eq!(st.candidate_path.as_deref(), Some(dev.as_path()));

        // 2. Running from Program Files, already matches dev build
        let st = InstallStatus::from_paths(
            Some(pf.clone()),
            Some(pf.clone()),
            Some(dev.clone()),
            |_| Some("BBBB2222".into()),
        );
        assert!(st.running_in_install_dir);
        assert!(!st.update_available());

        // 3. Running directly from dev build, Program Files has older build
        let st = InstallStatus::from_paths(
            Some(dev.clone()),
            Some(pf.clone()),
            Some(dev.clone()),
            |p| {
                if p == pf {
                    Some("AAAA1111".into())
                } else {
                    Some("CCCC3333".into())
                }
            },
        );
        assert!(!st.running_in_install_dir);
        assert!(st.update_available());
        assert_eq!(st.candidate_path.as_deref(), Some(dev.as_path()));

        // 4. Program Files not installed yet
        let st = InstallStatus::from_paths(
            Some(dev.clone()),
            Some(pf.clone()),
            Some(dev.clone()),
            |p| {
                if p == pf {
                    None
                } else {
                    Some("CCCC3333".into())
                }
            },
        );
        assert!(st.update_available());
    }

    #[test]
    fn gallery_confirmation_expires_on_reconnect_or_inventory_change() {
        let mut st = SharedState::default();
        st.connected_port = Some(Arc::from("COM6"));
        st.connection = 12;
        st.gallery_manifest = Some((1, false));
        let mut pending = PendingGalleryAction {
            action: DangerConfirm::DeleteSlot(0),
            connection: 12,
            manifest: (1, false),
            since: Instant::now(),
        };
        assert!(pending.matches(&st));
        assert!(occupied((1, false), 0));
        assert!(!occupied((1, false), 1));
        assert!(occupied(
            (0, true),
            monolith_core::wire::GALLERY_CLIP_SLOT as u8
        ));
        st.connection += 1;
        assert!(!pending.matches(&st));
        st.connection -= 1;
        st.connected_port = None;
        assert!(!pending.matches(&st));
        st.connected_port = Some(Arc::from("COM6"));
        st.gallery_manifest = None;
        assert!(!pending.matches(&st));
        st.gallery_manifest = Some((3, false));
        assert!(!pending.matches(&st));
        st.gallery_manifest = Some(pending.manifest);
        pending.since -= DANGER_CONFIRM_TTL + Duration::from_secs(1);
        assert!(!pending.matches(&st));
    }

    #[test]
    fn studio_keys_and_action_regions_are_unambiguous() {
        for (idx, meta) in StudioPage::ALL.iter().enumerate() {
            assert_eq!(StudioPage::from_vk(0x31 + idx as u32), Some(meta.page));
            let r = meta.page.rail_rect();
            assert!(r.y >= TOP_H && r.y + r.h <= STUDIO_H);
            if idx > 0 {
                let prev = StudioPage::ALL[idx - 1].page.rail_rect();
                assert!(prev.y + prev.h <= r.y);
            }
        }
        for (page, n) in [(StudioPage::Gallery, 5), (StudioPage::Overview, 6)] {
            let mut right = RAIL_W;
            for i in 0..n {
                let r = dashboard::page_action_rect(page, i, n);
                assert!(r.x >= right && r.x + r.w <= STUDIO_W && r.y + r.h <= STUDIO_H);
                right = r.x + r.w;
            }
        }
    }

    #[test]
    fn studio_offscreen_render_and_optional_export() -> windows::core::Result<()> {
        use windows::Win32::Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppPBGRA,
            IWICBitmapEncoder, IWICImagingFactory, WICBitmapCacheOnLoad, WICBitmapEncoderNoCache,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::System::Com::{STGM_CREATE, STGM_READWRITE, STGM_SHARE_EXCLUSIVE};
        use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let renderer = StudioRenderer::new().expect("StudioRenderer");
        let wic: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };

        let mut st = SharedState::default();
        st.connected_port = Some(Arc::from("COM6"));
        st.device_firmware = Some(Arc::from("v3.0-esp32p4"));
        st.preview_supported = true;
        st.reported = Some(monolith_core::Target {
            preferred: 0,
            mode: 0,
            face: 0,
            dim: false,
        });
        st.gallery_manifest = Some((0b00_0010_0101, true));
        st.cpu_short = Arc::from("9850X3D");
        st.gpu_short = Arc::from("RX 7800 XT");
        st.cpu_full = Arc::from("AMD Ryzen 7 9850X3D");
        st.gpu_full = Arc::from("AMD Radeon RX 7800 XT");
        st.cpu_source = Arc::from("PawnIO");
        st.gpu_source = Arc::from("ADL");
        st.metrics.valid = crate::metrics::CPU_USAGE
            | crate::metrics::CPU_TEMP
            | crate::metrics::CPU_CLOCK_MHZ
            | crate::metrics::CPU_POWER_W
            | crate::metrics::GPU_USAGE
            | crate::metrics::GPU_TEMP
            | crate::metrics::GPU_CLOCK_MHZ
            | crate::metrics::GPU_POWER_W
            | crate::metrics::RAM_USED_GB
            | crate::metrics::RAM_TOTAL_GB
            | crate::metrics::VRAM_USED_GB
            | crate::metrics::VRAM_TOTAL_GB;
        st.metrics.cpu_usage = 24.0;
        st.metrics.cpu_temp = 53.0;
        st.metrics.cpu_clock_mhz = 5150.0;
        st.metrics.cpu_power_w = 58.0;
        st.metrics.gpu_usage = 18.0;
        st.metrics.gpu_temp = 45.0;
        st.metrics.gpu_clock_mhz = 2420.0;
        st.metrics.gpu_power_w = 72.0;
        st.metrics.ram_used_gb = 16.4;
        st.metrics.ram_total_gb = 32.0;
        st.metrics.vram_used_gb = 4.2;
        st.metrics.vram_total_gb = 16.0;
        st.tx_packets = 1280;
        st.sample_count = 1280;
        st.brightness = 75;
        st.accent_rgb = 0x38BDF8;

        let ports = vec![("COM6".to_string(), true)];
        let install = InstallStatus::default();
        let export_dir = std::env::var_os("MONOLITH_EXPORT_STUDIO").map(PathBuf::from);

        let regular = StudioPage::ALL.iter().map(|m| (m.page, ""));
        for (page, variant) in regular.chain([
            (StudioPage::Gallery, "upload"),
            (StudioPage::Gallery, "failure"),
            (StudioPage::Gallery, "confirm"),
            (StudioPage::Maintenance, "busy"),
            (StudioPage::Overview, "offline"),
            (StudioPage::Gallery, "offline"),
        ]) {
            let mut st = st.clone();
            if variant == "offline" {
                st.connected_port = None;
                st.gallery_manifest = None;
                st.reported = None;
                st.device_firmware = None;
            }
            let bmp = unsafe {
                wic.CreateBitmap(
                    STUDIO_W as u32,
                    STUDIO_H as u32,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapCacheOnLoad,
                )?
            };
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let rt = unsafe { renderer.d2d.CreateWicBitmapRenderTarget(&bmp, &props)? };
            let brush = unsafe { rt.CreateSolidColorBrush(&COL_WHITE, None)? };
            unsafe {
                rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                rt.BeginDraw();
                rt.Clear(Some(&COL_BG));
            }
            let view = StudioView {
                page,
                hover: None,
                is_admin: true,
                com_ports: &ports,
                selected_port: Some("COM6"),
                project_root: Path::new(r"D:\Project\Monolith"),
                backup_count: 1,
                latest_backup: Some(("factory_16mb.bin", 16.0)),
                firmware_kb: Some(1340.5),
                firmware_tag: Some("SHA 4e0922a0"),
                autostart_enabled: true,
                install_status: &install,
                status_msg: match variant {
                    "upload" => "正在上传海报至槽位 #01... 42%",
                    "failure" => "画廊上传失败，设备已断开",
                    "confirm" => "将覆盖槽位 #01，请在 4 秒内再次点击确认覆盖",
                    "busy" => "正在等待维护任务结束",
                    "offline" => "USB 未连接",
                    _ => "已就绪 · 模拟离线审查状态",
                },
                gallery_slot: Some(0),
                gallery_busy: variant == "upload",
                gallery_source: Some(if variant == "upload" {
                    r"D:\Gallery\wallpapers\long-folder-name-for-layout-coverage\midnight.png"
                } else {
                    "midnight.png"
                }),
                danger_confirm: (variant == "confirm").then_some(DangerConfirm::ReplaceSlot(0)),
                maintenance_busy: variant == "busy",
            };
            renderer.paint_target(&rt, &brush, &view, &st);
            unsafe {
                rt.EndDraw(None, None)?;
            }

            if let Some(ref dir) = export_dir {
                fs::create_dir_all(dir).expect("create Studio preview directory");
                let name = match page {
                    StudioPage::Overview => "studio-overview.png",
                    StudioPage::Gallery => "studio-gallery.png",
                    StudioPage::Monitor => "studio-monitor.png",
                    StudioPage::Maintenance => "studio-maintenance.png",
                    StudioPage::Audio => "studio-audio.png",
                    StudioPage::Display => "studio-display.png",
                    StudioPage::AiHub => "studio-ai.png",
                    StudioPage::Automation => "studio-automation.png",
                    StudioPage::Taskbar => "studio-taskbar.png",
                };
                let out_path = if variant.is_empty() {
                    dir.join(name)
                } else {
                    dir.join(name.replace(".png", &format!("-{variant}.png")))
                };
                let wide: Vec<u16> = out_path
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                unsafe {
                    let stream = SHCreateStreamOnFileEx(
                        PCWSTR(wide.as_ptr()),
                        (STGM_CREATE | STGM_READWRITE | STGM_SHARE_EXCLUSIVE).0,
                        0x80,
                        true,
                        None,
                    )?;
                    let enc: IWICBitmapEncoder =
                        wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
                    enc.Initialize(&stream, WICBitmapEncoderNoCache)?;
                    let mut frame = None;
                    enc.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
                    let frame = frame.unwrap();
                    frame.Initialize(None)?;
                    frame.SetSize(STUDIO_W as u32, STUDIO_H as u32)?;
                    let mut fmt = GUID_WICPixelFormat32bppPBGRA;
                    frame.SetPixelFormat(&mut fmt)?;
                    frame.WriteSource(&bmp, std::ptr::null())?;
                    frame.Commit()?;
                    enc.Commit()?;
                }
            }
        }
        Ok(())
    }
}
