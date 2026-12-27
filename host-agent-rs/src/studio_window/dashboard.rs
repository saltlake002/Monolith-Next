use super::*;
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
};

const GALLERY_CLOCK_U8: u8 = monolith_core::wire::GALLERY_CLOCK_SLOT as u8;
const GALLERY_CLIP_U8: u8 = monolith_core::wire::GALLERY_CLIP_SLOT as u8;
const PICK_SOURCE: RectF = RectF::new(814., 135., 116., 34.);
pub(super) const GALLERY_LIVE_RECT: RectF = RectF::new(854., 376., 76., 106.);

pub(super) fn gallery_poster_rect(i: usize) -> RectF {
    RectF::new(240. + 61. * i as f32, 376., 54., 106.)
}

// Shared Overview action geometry: 5 mode tabs on left, physical gap before Rescan on right
pub(super) fn overview_action_rect(i: usize) -> RectF {
    if i < 5 {
        RectF::new(240. + 106. * i as f32, 576., 98., 44.)
    } else {
        RectF::new(804., 576., 126., 44.)
    }
}

// Shared Gallery action geometry: safe workflow actions on left, 40px safety gap + isolated destructive actions on right
pub(super) fn gallery_action_rect(i: usize) -> RectF {
    match i {
        0 => RectF::new(240., 576., 154., 44.), // 上传素材
        1 => RectF::new(404., 576., 112., 44.), // 刷新清单
        2 => RectF::new(526., 576., 112., 44.), // 画廊时钟
        3 => RectF::new(680., 576., 118., 44.), // 删除选中 / 确认删除?
        _ => RectF::new(808., 576., 122., 44.), // 清空画廊 / 确认清空?
    }
}

pub(super) fn uniform_action_rect(i: usize, n: usize) -> RectF {
    let width = 700. / n as f32;
    RectF::new(240. + width * i as f32, 576., width - 10., 44.)
}

pub(super) fn page_action_rect(page: StudioPage, i: usize, n: usize) -> RectF {
    match page {
        StudioPage::Overview => overview_action_rect(i),
        StudioPage::Gallery => gallery_action_rect(i),
        _ => uniform_action_rect(i, n),
    }
}

fn actions(page: StudioPage, st: &SharedState) -> &'static [&'static str] {
    match page {
        StudioPage::Overview => &["监控", "音乐", "画廊", "AI", "用量", "重新扫描"],
        StudioPage::Audio => &[
            "上一曲",
            "播放 / 暂停",
            "下一曲",
            "音量 −",
            "音量 +",
            "静音切换",
        ],
        StudioPage::Gallery => &["上传素材", "刷新清单", "画廊时钟", "删除选中", "清空画廊"],
        StudioPage::AiHub => &["刷新数据", "打开 T3", "清除提醒", "切到 AI", "切到用量"],
        StudioPage::Taskbar | StudioPage::Automation if st.glass_active => &["打开桌面副屏设置  ↗"],
        StudioPage::Automation if st.auto_pilot => &["自动场景：开启", "− 30 秒", "+ 30 秒"],
        StudioPage::Automation => &["自动场景：关闭", "− 30 秒", "+ 30 秒"],
        StudioPage::Taskbar => &["显示像素条", "全屏避让", "玻璃", "黑曜石", "矩阵"],
        _ => &[],
    }
}

fn gallery_enabled(
    st: &SharedState,
    action: usize,
    has_source: bool,
    slot: Option<u8>,
    busy: bool,
) -> bool {
    if busy || st.connected_port.is_none() {
        return false;
    }
    match action {
        0 => has_source && st.gallery_manifest.is_some(),
        1 | 2 => true,
        3 => slot.is_some_and(|slot| st.gallery_manifest.is_some_and(|m| occupied(m, slot))),
        4 => st
            .gallery_manifest
            .is_some_and(|(mask, live)| mask != 0 || live),
        _ => false,
    }
}

#[test]
fn gallery_requires_a_known_target_and_available_device() {
    let mut st = SharedState::default();
    st.connected_port = Some(Arc::from("COM6"));
    assert!(gallery_enabled(&st, 1, false, None, false));
    for i in [0, 3, 4] {
        assert!(!gallery_enabled(&st, i, true, Some(0), false));
    }
    st.gallery_manifest = Some((1, false));
    assert!(gallery_enabled(&st, 0, true, Some(1), false));
    assert!(!gallery_enabled(&st, 0, false, Some(1), false));
    assert!(gallery_enabled(&st, 3, false, Some(0), false));
    assert!(!gallery_enabled(&st, 3, false, Some(1), false));
    assert!(gallery_enabled(&st, 4, false, None, false));
    for i in 0..5 {
        assert!(!gallery_enabled(&st, i, true, Some(0), true));
    }
    st.connected_port = None;
    for i in 0..5 {
        assert!(!gallery_enabled(&st, i, true, Some(0), false));
    }
}

fn on(v: bool) -> &'static str {
    if v {
        "已开启"
    } else {
        "已关闭"
    }
}

fn face_name(face: u8) -> &'static str {
    ["Swiss", "Braun", "Matrix", "Avionics"]
        .get(face as usize)
        .copied()
        .unwrap_or("Swiss")
}

impl StudioRuntime {
    pub(super) fn dashboard_click(&mut self, st: &SharedState, x: f32, y: f32) -> bool {
        if self.page == StudioPage::Gallery {
            if self.gallery_busy.load(Ordering::Acquire) || MAINTENANCE_BUSY.load(Ordering::Acquire)
            {
                return false;
            }
            if PICK_SOURCE.contains(x, y) {
                self.confirm_danger = None;
                if let Some(path) = crate::gallery_upload::pick_image_file(self.hwnd) {
                    self.select_source(path);
                }
                return true;
            }
            let selected = (0..10)
                .find(|&i| gallery_poster_rect(i).contains(x, y))
                .map(|i| i as u8)
                .or_else(|| GALLERY_LIVE_RECT.contains(x, y).then_some(GALLERY_CLIP_U8));
            if let Some(slot) = selected {
                self.confirm_danger = None;
                let Some(manifest) = st.gallery_manifest.filter(|_| st.connected_port.is_some())
                else {
                    return false;
                };
                if self.gallery_slot == Some(slot) {
                    self.gallery_slot = None;
                    self.status_msg = "已取消选中，静态海报将自动分配空槽".into();
                } else {
                    self.gallery_slot = Some(slot);
                    let label = if slot == GALLERY_CLIP_U8 {
                        "LIVE".into()
                    } else {
                        format!("#{:02}", slot + 1)
                    };
                    self.status_msg = if !occupied(manifest, slot) {
                        format!("已选择空槽 {label}")
                    } else if self.action_show_gallery_slot(slot) {
                        format!("已请求切换到 {label}，上传替换前需要确认")
                    } else {
                        format!("无法发送切换请求，已选中 {label}")
                    };
                }
                return true;
            }
        }
        let a = actions(self.page, st);
        let Some(i) =
            (0..a.len()).find(|&i| page_action_rect(self.page, i, a.len()).contains(x, y))
        else {
            if self.confirm_danger.take().is_some() {
                return true;
            }
            return false;
        };
        if self.page == StudioPage::Gallery
            && !gallery_enabled(
                st,
                i,
                self.gallery_source.is_some(),
                self.gallery_slot,
                false,
            )
        {
            return false;
        }
        if self.page != StudioPage::Gallery || matches!(i, 1 | 2) {
            self.confirm_danger = None;
        }
        if st.glass_active && matches!(self.page, StudioPage::Automation | StudioPage::Taskbar) {
            return self.open_glass_settings();
        }
        match (self.page, i) {
            (StudioPage::Overview, 5) => self.action_rescan_usb(),
            (StudioPage::Overview, _) => self.action_set_mode(i as u8),
            (StudioPage::Audio, _) => self.action_device(match i {
                0 => "MEDIA_PREV".into(),
                1 => "MEDIA_PLAY_PAUSE".into(),
                2 => "MEDIA_NEXT".into(),
                3 => "VOL_DOWN".into(),
                4 => "VOL_UP".into(),
                _ => "VOL_MUTE".into(),
            }),
            (StudioPage::Gallery, 0) => {
                self.start_poster_upload(st);
                true
            }
            (StudioPage::Gallery, 1) => {
                self.status_msg = if self.action_refresh_gallery_manifest(true) {
                    "正在向副屏请求最新槽位清单..."
                } else {
                    "无法发送清单请求"
                }
                .into();
                true
            }
            (StudioPage::Gallery, 2) => {
                self.status_msg = if self.action_show_gallery_slot(GALLERY_CLOCK_U8) {
                    "已请求切换到画廊时钟"
                } else {
                    "无法发送画廊时钟请求"
                }
                .into();
                true
            }
            (StudioPage::Gallery, 3) => self.action_delete_selected_gallery(st),
            (StudioPage::Gallery, _) => self.action_clear_gallery_confirmed(st),
            (StudioPage::AiHub, 0) => self.action_refresh_ai(),
            (StudioPage::AiHub, 1) => self.action_device("AI_FOCUS_T3".into()),
            (StudioPage::AiHub, 2) => self.action_device("AI_ACK".into()),
            (StudioPage::AiHub, _) => self.action_set_mode(i as u8),
            (StudioPage::Automation, 0) => self.action_set_auto_pilot(!st.auto_pilot),
            (StudioPage::Automation, 1) => {
                self.action_set_idle(st.idle_timeout_sec.saturating_sub(30).max(30))
            }
            (StudioPage::Automation, _) => {
                self.action_set_idle((st.idle_timeout_sec + 30).min(3600))
            }
            (StudioPage::Taskbar, 0) => self.action_toggle_taskbar(),
            (StudioPage::Taskbar, 1) => {
                self.action_set_taskbar_hide_fs(!st.taskbar_hide_fullscreen)
            }
            (StudioPage::Taskbar, _) => self.action_set_taskbar_style((i - 2) as u8),
            _ => false,
        }
    }
}

impl StudioRenderer {
    pub(super) fn draw_dashboard(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        v: &StudioView,
        st: &SharedState,
        accent: D2D1_COLOR_F,
    ) {
        let text = |font: &IDWriteTextFormat, s: &str, x, y, w, h, c| {
            self.text(rt, b, font, s, RectF::new(x, y, w, h), c, Align::Left, true)
        };
        let f = &self.fonts;
        let meta = v.page.meta();
        text(&f.title, meta.title, 240., 64., 220., 28., COL_WHITE);
        text(
            &f.mono_sm,
            &format!("{} · {}", meta.num, meta.en_code),
            240.,
            92.,
            220.,
            16.,
            COL_MUTED,
        );
        self.text(
            rt,
            b,
            &f.small,
            meta.subtitle,
            RectF::new(560., 70., 370., 28.),
            COL_SILVER,
            Align::Right,
            true,
        );

        let width = if v.page == StudioPage::Overview {
            515.
        } else {
            690.
        };
        let row_colored = |index: usize, step: f32, key: &str, val: &str, vc: D2D1_COLOR_F| {
            let y = 124. + index as f32 * step;
            self.line(rt, b, 240., y, 240. + width, y, COL_RULE, 1.);
            text(&f.small, key, 242., y + 6., 126., step - 12., COL_SILVER);
            text(
                &f.body_semi,
                if val.is_empty() { "—" } else { val },
                376.,
                y + 6.,
                if v.page == StudioPage::Gallery && index == 0 {
                    424.
                } else {
                    width - 140.
                },
                step - 12.,
                vc,
            );
        };
        let row = |index: usize, key: &str, val: &str| {
            row_colored(index, 68., key, val, COL_WHITE);
        };

        match v.page {
            StudioPage::Overview => {
                let applied = st.display().applied;
                let (conn_txt, conn_col) = match &st.connected_port {
                    _ if st.demo_mode && st.connected_port.is_none() => {
                        ("演示模式（未连接物理副屏）".to_string(), COL_AMBER)
                    }
                    Some(p) if st.demo_mode => (format!("演示模式 · {p}"), COL_AMBER),
                    Some(p) if applied => (format!("{p} · 已连接"), COL_GREEN),
                    Some(p) => (format!("{p} · 等待副屏确认"), COL_AMBER),
                    None => ("USB 未连接".to_string(), COL_AMBER),
                };
                let confirm_txt = match (&st.connected_port, st.reported) {
                    (Some(_), Some(rep)) if applied => {
                        if rep.mode == 0 {
                            format!(
                                "{} · 表盘 {}（已确认）",
                                mode_cn(rep.mode),
                                face_name(rep.face)
                            )
                        } else {
                            format!("{}（设备已确认）", mode_cn(rep.mode))
                        }
                    }
                    (Some(_), Some(rep)) => format!(
                        "主机已选 {} · 设备当前为 {}",
                        mode_cn(st.device_mode),
                        mode_cn(rep.mode)
                    ),
                    (Some(_), None) => {
                        format!("主机已选 {} · 正在等待握手回报", mode_cn(st.device_mode))
                    }
                    (None, _) => format!("主机偏好 {} · 重连后自动应用", mode_cn(st.device_mode)),
                };
                row_colored(0, 68., "连接状态", &conn_txt, conn_col);
                row_colored(
                    1,
                    68.,
                    "页面与确认",
                    &confirm_txt,
                    if applied { COL_WHITE } else { COL_SILVER },
                );
                row(2, "固件版本", st.device_firmware.as_deref().unwrap_or("—"));
                row(
                    3,
                    "自动场景",
                    &if st.auto_pilot {
                        format!(
                            "已开启 · {}（空闲 {} 秒）",
                            st.auto_pilot_scene, st.idle_timeout_sec
                        )
                    } else {
                        "已关闭 · 手动固定页面".to_string()
                    },
                );
                row(
                    4,
                    "显示参数",
                    &format!(
                        "亮度 {}%  ·  {}  ·  {}",
                        st.brightness,
                        if st.light_theme {
                            "浅色主题"
                        } else {
                            "纯黑主题"
                        },
                        if st.rot180 {
                            "180° 倒装"
                        } else {
                            "0° 正装"
                        }
                    ),
                );
                row(
                    5,
                    "链路统计",
                    &format!(
                        "已发送 {} 帧    /    {} 次错误",
                        st.tx_packets, st.tx_errors
                    ),
                );

                let card = RectF::new(776., 124., 154., 428.);
                self.fill_rect(rt, b, card, COL_SURFACE);
                self.stroke_rect(rt, b, card, COL_RULE, 1.);
                self.text(
                    rt,
                    b,
                    &f.mono_sm,
                    "实机画面 · 440×1920",
                    RectF::new(card.x, card.y + 6., card.w, 18.),
                    COL_MUTED,
                    Align::Center,
                    true,
                );
                self.line(
                    rt,
                    b,
                    card.x + 12.,
                    card.y + 28.,
                    card.x + card.w - 12.,
                    card.y + 28.,
                    COL_RULE_DIM,
                    1.,
                );
                if let Some(px) = st.preview.as_ref().filter(|_| st.connected_port.is_some()) {
                    let props = D2D1_BITMAP_PROPERTIES {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                    };
                    unsafe {
                        if let Ok(bmp) = rt.CreateBitmap(
                            D2D_SIZE_U {
                                width: 88,
                                height: 384,
                            },
                            Some(px.as_ptr().cast()),
                            352,
                            &props,
                        ) {
                            rt.DrawBitmap(
                                &bmp,
                                Some(&RectF::new(809., 160., 88., 384.).d2d()),
                                1.,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                    }
                } else {
                    let (headline, hint, col) = if st.connected_port.is_none() {
                        ("USB 未连接", "连接后按需回传画面", COL_AMBER)
                    } else if st.preview_supported {
                        ("等待实机画面", "正在同步当前帧...", COL_SILVER)
                    } else {
                        ("无预览画面", "当前固件未开启预览", COL_MUTED)
                    };
                    self.text(
                        rt,
                        b,
                        &f.body_semi,
                        headline,
                        RectF::new(card.x + 10., 308., card.w - 20., 22.),
                        col,
                        Align::Center,
                        true,
                    );
                    self.text(
                        rt,
                        b,
                        &f.small,
                        hint,
                        RectF::new(card.x + 10., 334., card.w - 20., 20.),
                        COL_MUTED,
                        Align::Center,
                        true,
                    );
                }
                self.line(rt, b, 790., 582., 790., 614., COL_RULE_DIM, 1.);
            }
            StudioPage::Audio => {
                let a = &st.audio;
                row(0, "曲目", &a.title);
                row(1, "艺人", &a.artist);
                row(2, "播放器", &a.source);
                row(
                    3,
                    "播放进度",
                    &format!(
                        "{}:{:02}  /  {}:{:02}      音量 {}%    {}",
                        a.pos_sec / 60,
                        a.pos_sec % 60,
                        a.dur_sec / 60,
                        a.dur_sec % 60,
                        a.volume_pct,
                        if a.muted { "已静音" } else { "" }
                    ),
                );
                let w = 690. / a.bands.len() as f32;
                for (i, &level) in a.bands.iter().enumerate() {
                    let height = 2. + level as f32 * 3.6;
                    self.fill_rect(
                        rt,
                        b,
                        RectF::new(240. + w * i as f32, 539. - height, w - 3., height),
                        accent,
                    );
                }
            }
            StudioPage::Gallery => {
                let connected = st.connected_port.is_some();
                let (mask, clip) = st.gallery_manifest.unwrap_or_default();
                let src_desc = v
                    .gallery_source
                    .map(|p| shorten_middle(p, 30))
                    .unwrap_or_else(|| "选择图片或拖入 JPG、PNG、WEBP、GIF".to_string());
                self.draw_button_styled(
                    rt,
                    b,
                    PICK_SOURCE,
                    "选择文件",
                    v.hover.is_some_and(|(x, y)| PICK_SOURCE.contains(x, y)),
                    !v.gallery_busy,
                    ButtonKind::Normal,
                    accent,
                );
                let target_desc = match v.gallery_slot {
                    _ if !connected || st.gallery_manifest.is_none() => {
                        "等待连接并读取槽位清单".to_string()
                    }
                    Some(GALLERY_CLIP_U8) => {
                        if clip {
                            "LIVE 动态壁纸槽（已占用 · 上传 GIF 将替换，或用右侧“删除选中”移除）"
                                .to_string()
                        } else {
                            "LIVE 动态壁纸槽（空闲 · 选择或拖入 GIF 动图写入）".to_string()
                        }
                    }
                    Some(s) if s < 10 => {
                        if mask & (1 << s) != 0 {
                            format!("静态海报槽 #{:02}（已占用 · 确认后可替换）", s + 1)
                        } else {
                            format!("静态海报槽 #{:02}（空槽 · 可上传静态图）", s + 1)
                        }
                    }
                    _ => "自动分配首个空闲海报槽（点击下方 01–10 或 LIVE 可指定目标槽位）"
                        .to_string(),
                };
                let (inv_txt, inv_col) = if !connected {
                    (
                        "USB 未连接 · 连接副屏后可读取槽位清单、上传或清理素材".to_string(),
                        COL_AMBER,
                    )
                } else if st.gallery_manifest.is_none() {
                    ("等待设备返回槽位清单...".to_string(), COL_AMBER)
                } else if mask == 0 && !clip {
                    (
                        "画廊为空（0 / 10 静态海报 · 动态壁纸空）".to_string(),
                        COL_SILVER,
                    )
                } else {
                    (
                        format!(
                            "静态海报 {} / 10 已占用    ·    LIVE 动态壁纸：{}",
                            mask.count_ones(),
                            if clip { "已载入" } else { "空" }
                        ),
                        COL_WHITE,
                    )
                };
                let result_txt = shorten_middle(v.status_msg, 62);
                let result_col = if v.gallery_busy || v.danger_confirm.is_some() {
                    COL_AMBER
                } else if v.status_msg.contains("失败") || v.status_msg.contains("无法") {
                    COL_RED
                } else if v.status_msg.contains("已写入")
                    || v.status_msg.contains("完成")
                    || v.status_msg.contains("已删除")
                    || v.status_msg.contains("已清空")
                {
                    COL_GREEN
                } else {
                    COL_SILVER
                };

                row_colored(0, 56., "1 · 素材来源", &src_desc, COL_WHITE);
                row_colored(1, 56., "2 · 目标槽位", &target_desc, COL_WHITE);
                row_colored(2, 56., "3 · 设备清单", &inv_txt, inv_col);
                row_colored(3, 56., "4 · 状态结果", &result_txt, result_col);

                let draw_slot = |rect: RectF, used: bool, sel: bool, label: &str| {
                    let hov = !v.gallery_busy
                        && connected
                        && st.gallery_manifest.is_some()
                        && v.hover.is_some_and(|(hx, hy)| rect.contains(hx, hy));
                    let sel = sel && connected && st.gallery_manifest.is_some();
                    let fill = if sel {
                        COL_SELECTED
                    } else if hov {
                        COL_HOVER
                    } else if used {
                        COL_ACTIVE
                    } else {
                        COL_SURFACE
                    };
                    self.fill_rect(rt, b, rect, fill);
                    if used {
                        self.fill_rect(rt, b, RectF::new(rect.x, rect.y, rect.w, 3.), accent);
                    }
                    if sel {
                        self.stroke_rect(
                            rt,
                            b,
                            RectF::new(rect.x - 1.5, rect.y - 1.5, rect.w + 3., rect.h + 3.),
                            COL_WHITE,
                            1.8,
                        );
                    } else if hov {
                        self.stroke_rect(rt, b, rect, COL_SILVER, 1.);
                    } else {
                        self.stroke_rect(
                            rt,
                            b,
                            rect,
                            if used { COL_RULE } else { COL_RULE_DIM },
                            1.,
                        );
                    }
                    self.text(
                        rt,
                        b,
                        &f.mono,
                        label,
                        RectF::new(rect.x, rect.y + 22., rect.w, 24.),
                        if used || sel { COL_WHITE } else { COL_MUTED },
                        Align::Center,
                        true,
                    );
                    self.text(
                        rt,
                        b,
                        &f.small,
                        if !connected || st.gallery_manifest.is_none() {
                            "—"
                        } else if used {
                            "已用"
                        } else {
                            "空"
                        },
                        RectF::new(rect.x, rect.y + 56., rect.w, 20.),
                        if used && connected {
                            COL_SILVER
                        } else {
                            COL_DIM
                        },
                        Align::Center,
                        true,
                    );
                };
                for i in 0..10 {
                    let slot = i as u8;
                    draw_slot(
                        gallery_poster_rect(i),
                        connected && (mask & (1 << i) != 0),
                        v.gallery_slot == Some(slot),
                        &format!("{:02}", i + 1),
                    );
                }
                draw_slot(
                    GALLERY_LIVE_RECT,
                    connected && clip,
                    v.gallery_slot == Some(GALLERY_CLIP_U8),
                    "LIVE",
                );
                // Visual separator between workflow actions (left) and destructive actions (right)
                self.line(rt, b, 659., 580., 659., 616., COL_RULE, 1.);
            }
            StudioPage::AiHub => {
                for (i, key) in [
                    "当前会话",
                    "活跃数 / 时长",
                    "Antigravity",
                    "Codex",
                    "今日用量",
                    "剩余额度",
                ]
                .iter()
                .enumerate()
                {
                    row(i, key, st.ai_rows.get(i).map(String::as_str).unwrap_or("—"));
                }
            }
            StudioPage::Automation => {
                row(0, "自动场景", on(st.auto_pilot));
                let scene = st.scene;
                let reason = match st.auto_pilot_scene.as_ref() {
                    "MANUAL" => "手动模式",
                    "PIN" => "临时锁页",
                    "OVERRIDE" => "手动停留",
                    "INPUT" => "等待处理",
                    "QUOTA" => "额度已用尽",
                    "DONE" => "任务完成",
                    "FAILED" => "任务失败或中断",
                    "THERMAL ALERT" => "温度预警",
                    "GAMING · MON" => "游戏监控",
                    "MUSIC · AUD" => "音乐播放",
                    "AI · 04" => "AI 运行中",
                    "IDLE · CLOCK" => "空闲时钟",
                    "DESKTOP" => "默认页面",
                    "ARMED" => "自动待命",
                    other => other,
                };
                row(
                    1,
                    "当前调度",
                    &if scene.remaining > 0 {
                        format!(
                            "{reason}    {:02}:{:02}",
                            scene.remaining / 60,
                            scene.remaining % 60
                        )
                    } else {
                        reason.to_owned()
                    },
                );
                row(2, "空闲延时", &format!("{} 秒", st.idle_timeout_sec));
                row(3, "当前目标页", mode_cn(st.device_mode));
                row(
                    4,
                    "高温阈值",
                    &format!(
                        "CPU {} °C    /    GPU {} °C",
                        st.cpu_alert_c, st.gpu_alert_c
                    ),
                );
                row(
                    5,
                    "切换规则",
                    &format!(
                        "{}优先    /    手动停留 {} 秒    /    夜间降亮{}",
                        ["AI", "游戏", "音乐"][scene.profile.min(2) as usize],
                        scene.hold,
                        if scene.dim { "中" } else { on(scene.night) }
                    ),
                );
            }
            StudioPage::Taskbar => {
                row(
                    0,
                    "像素条",
                    if st.glass_active {
                        "桌面任务栏运行中，像素条暂时隐藏"
                    } else {
                        on(st.taskbar_visible)
                    },
                );
                row(1, "全屏自动隐藏", on(st.taskbar_hide_fullscreen));
                row(
                    2,
                    "样式",
                    TASKBAR_STYLE_NAMES[st.taskbar_style.min(2) as usize],
                );
                row(3, "紧凑布局", on(st.taskbar_compact));
                row(4, "CPU", &st.cpu_full);
                row(5, "GPU", &st.gpu_full);
            }
            _ => (),
        }

        let a = actions(v.page, st);
        for (i, base_label) in a.iter().enumerate() {
            let r = page_action_rect(v.page, i, a.len());
            let (label, kind, enabled) = match (v.page, i) {
                (StudioPage::Taskbar | StudioPage::Automation, _) if st.glass_active => {
                    (*base_label, ButtonKind::Primary, true)
                }
                (StudioPage::Overview, 5) => (*base_label, ButtonKind::Normal, true),
                (StudioPage::Overview, _) => (
                    *base_label,
                    if i == st.device_mode as usize {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                (StudioPage::Audio, 1) => (*base_label, ButtonKind::Primary, true),
                (StudioPage::Audio, 5) => (
                    *base_label,
                    if st.audio.muted {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                (StudioPage::Audio, _) => (*base_label, ButtonKind::Normal, true),
                (StudioPage::Gallery, _) => {
                    let enabled = gallery_enabled(
                        st,
                        i,
                        v.gallery_source.is_some(),
                        v.gallery_slot,
                        v.gallery_busy,
                    );
                    let (label, kind) = match (i, v.danger_confirm) {
                        (0, _) if v.gallery_busy => ("设备忙", ButtonKind::Normal),
                        (0, Some(DangerConfirm::ReplaceSlot(_))) => {
                            ("确认覆盖?", ButtonKind::Danger { armed: true })
                        }
                        (0, _) => (*base_label, ButtonKind::Primary),
                        (3, Some(DangerConfirm::DeleteSlot(_))) => {
                            ("确认删除?", ButtonKind::Danger { armed: true })
                        }
                        (4, Some(DangerConfirm::ClearGallery)) => {
                            ("确认清空?", ButtonKind::Danger { armed: true })
                        }
                        (3 | 4, _) => (*base_label, ButtonKind::Danger { armed: false }),
                        _ => (*base_label, ButtonKind::Normal),
                    };
                    (label, kind, enabled)
                }
                (StudioPage::AiHub, 0) => (*base_label, ButtonKind::Primary, true),
                (StudioPage::AiHub, 3 | 4) => (
                    *base_label,
                    if st.device_mode as usize == i {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                (StudioPage::AiHub, _) => (*base_label, ButtonKind::Normal, true),
                (StudioPage::Automation, 0) => (
                    *base_label,
                    if st.auto_pilot {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                (StudioPage::Automation, 1) => {
                    (*base_label, ButtonKind::Normal, st.idle_timeout_sec > 30)
                }
                (StudioPage::Automation, _) => {
                    (*base_label, ButtonKind::Normal, st.idle_timeout_sec < 3600)
                }
                (StudioPage::Taskbar, 0) => (
                    *base_label,
                    if st.taskbar_visible {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                (StudioPage::Taskbar, 1) => (
                    *base_label,
                    if st.taskbar_hide_fullscreen {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                (StudioPage::Taskbar, _) => (
                    *base_label,
                    if i == st.taskbar_style as usize + 2 {
                        ButtonKind::Selected
                    } else {
                        ButtonKind::Normal
                    },
                    true,
                ),
                _ => (*base_label, ButtonKind::Normal, true),
            };
            self.draw_button_styled(
                rt,
                b,
                r,
                label,
                v.hover.is_some_and(|(x, y)| r.contains(x, y)),
                enabled,
                kind,
                accent,
            );
        }
        let status_txt = shorten_middle(v.status_msg, 78);
        let status_col = if v.gallery_busy || v.danger_confirm.is_some() {
            COL_AMBER
        } else if v.status_msg.contains("失败") || v.status_msg.contains("无法") {
            COL_RED
        } else {
            COL_SILVER
        };
        text(&f.small, &status_txt, 240., 643., 690., 28., status_col);
    }
}
