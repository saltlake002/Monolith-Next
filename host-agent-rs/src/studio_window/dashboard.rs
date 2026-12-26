use super::*;
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
};

const GALLERY_CLOCK_U8: u8 = monolith_core::wire::GALLERY_CLOCK_SLOT as u8;
const GALLERY_CLIP_U8: u8 = monolith_core::wire::GALLERY_CLIP_SLOT as u8;
const GALLERY_LIVE_RECT: RectF = RectF::new(854., 377., 76., 106.);

fn gallery_poster_rect(i: usize) -> RectF {
    RectF::new(240. + 61. * i as f32, 377., 54., 106.)
}

fn actions(page: StudioPage, st: &SharedState) -> &'static [&'static str] {
    match page {
        StudioPage::Overview => &["监控", "音乐", "画廊", "AI", "用量", "重连"],
        StudioPage::Audio => &[
            "上一曲",
            "播放 / 暂停",
            "下一曲",
            "音量 −",
            "音量 +",
            "静音切换",
        ],
        StudioPage::Gallery => &[
            "上传海报/动图",
            "删除选中",
            "刷新清单",
            "画廊时钟",
            "清空画廊",
        ],
        StudioPage::AiHub => &["刷新数据", "打开 T3", "确认提醒", "显示 AI", "显示用量"],
        StudioPage::Automation if st.auto_pilot => &["关闭自动场景", "− 30 秒", "+ 30 秒"],
        StudioPage::Automation => &["开启自动场景", "− 30 秒", "+ 30 秒"],
        StudioPage::Taskbar => &["显示 / 隐藏", "全屏避让", "玻璃", "黑曜石", "矩阵"],
        _ => &[],
    }
}

fn button(i: usize, n: usize) -> RectF {
    let width = 700. / n as f32;
    RectF::new(240. + width * i as f32, 576., width - 10., 44.)
}

fn on(v: bool) -> &'static str {
    if v {
        "已开启"
    } else {
        "已关闭"
    }
}

fn scene(mode: u8) -> &'static str {
    ["MON", "AUD", "GAL", "AI", "TKN"]
        .get(mode as usize)
        .copied()
        .unwrap_or("--")
}

impl StudioRuntime {
    pub(super) fn dashboard_click(&mut self, st: &SharedState, x: f32, y: f32) -> bool {
        if self.page == StudioPage::Gallery {
            if let Some(i) = (0..10).find(|&i| gallery_poster_rect(i).contains(x, y)) {
                let slot = i as u8;
                if self.gallery_slot == Some(slot) {
                    self.gallery_slot = None;
                    self.status_msg = "已取消槽位锁定 · 上传静态海报将自动填入首个空槽".to_string();
                } else {
                    self.gallery_slot = Some(slot);
                    let occupied = st
                        .gallery_manifest
                        .is_some_and(|(mask, _)| mask & (1 << slot) != 0);
                    if st.connected_port.is_some() && occupied {
                        let _ = self.action_show_gallery_slot(slot);
                        self.status_msg = format!(
                            "副屏已固定显示槽位 #{:02} 海报（上传将覆盖该槽，或点击“删除选中”）",
                            i + 1
                        );
                    } else {
                        self.status_msg = format!(
                            "已选中空槽 #{:02} · 上传静态图片将直接写入并固定显示此槽",
                            i + 1
                        );
                    }
                }
                return true;
            }
            if GALLERY_LIVE_RECT.contains(x, y) {
                if self.gallery_slot == Some(GALLERY_CLIP_U8) {
                    self.gallery_slot = None;
                    self.status_msg = "已取消槽位锁定 · 上传静态海报将自动填入首个空槽".to_string();
                } else {
                    self.gallery_slot = Some(GALLERY_CLIP_U8);
                    let occupied = st.gallery_manifest.is_some_and(|(_, clip)| clip);
                    if st.connected_port.is_some() && occupied {
                        let _ = self.action_show_gallery_slot(GALLERY_CLIP_U8);
                        self.status_msg =
                            "副屏已固定显示 LIVE 动态壁纸（拖入/上传 GIF 替换，或点击“删除选中”）"
                                .to_string();
                    } else {
                        self.status_msg =
                            "已选中 LIVE 动态壁纸槽 · 拖入或上传 GIF 动图写入".to_string();
                    }
                }
                return true;
            }
        }
        let a = actions(self.page, st);
        let Some(i) = (0..a.len()).find(|&i| button(i, a.len()).contains(x, y)) else {
            return false;
        };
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
                self.action_upload_poster_dialog(st.connected_port.is_some())
            }
            (StudioPage::Gallery, 1) => self.action_delete_selected_gallery(st),
            (StudioPage::Gallery, 2) => {
                self.action_refresh_gallery_manifest(st.connected_port.is_some())
            }
            (StudioPage::Gallery, 3) => {
                if st.connected_port.is_some() {
                    self.status_msg = "副屏已切换至 03 GAL 瑞士时钟总览".to_string();
                    self.action_show_gallery_slot(GALLERY_CLOCK_U8)
                } else {
                    self.action_set_mode(2)
                }
            }
            (StudioPage::Gallery, _) => self.action_clear_gallery_confirmed(st),
            (StudioPage::AiHub, 0) => self.action_refresh_ai(),
            (StudioPage::AiHub, 1) => self.action_device("AI_FOCUS_T3".into()),
            (StudioPage::AiHub, 2) => self.action_device("AI_ACK".into()),
            (StudioPage::AiHub, _) => self.action_set_mode(i as u8),
            (StudioPage::Automation, 0) => self.action_set_auto_pilot(!st.auto_pilot),
            (StudioPage::Automation, 1) => {
                self.action_set_idle(st.idle_timeout_sec.saturating_sub(30))
            }
            (StudioPage::Automation, _) => self.action_set_idle(st.idle_timeout_sec + 30),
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
        rt: &ID2D1HwndRenderTarget,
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
        text(&f.title, meta.title, 240., 67., 340., 42., COL_WHITE);
        text(&f.body_semi, meta.subtitle, 600., 70., 330., 36., accent);
        let width = if v.page == StudioPage::Overview {
            515.
        } else {
            690.
        };
        let row = |index: usize, key: &str, val: &str| {
            let y = 134. + index as f32 * 66.;
            self.line(rt, b, 240., y, 240. + width, y, COL_RULE, 1.);
            text(&f.small, key, 242., y + 9., 132., 46., COL_SILVER);
            text(
                &f.body_semi,
                if val.is_empty() { "—" } else { val },
                380.,
                y + 9.,
                width - 145.,
                46.,
                COL_WHITE,
            );
        };
        match v.page {
            StudioPage::Overview => {
                row(0, "USB", st.connected_port.as_deref().unwrap_or("等待连接"));
                row(1, "固件", st.device_firmware.as_deref().unwrap_or("—"));
                row(
                    2,
                    "设备确认",
                    st.reported
                        .as_ref()
                        .map(|t| scene(t.mode))
                        .unwrap_or("等待回报"),
                );
                row(3, "自动场景", &st.auto_pilot_scene);
                row(4, "亮度", &format!("{} %", st.brightness));
                row(
                    5,
                    "链路",
                    &format!("{} 帧    /    {} 次错误", st.tx_packets, st.tx_errors),
                );
                self.fill_rect(rt, b, RectF::new(784., 134., 146., 412.), COL_SURFACE);
                if let Some(px) = st.preview.as_ref() {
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
                                Some(&RectF::new(813., 148., 88., 384.).d2d()),
                                1.,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                    }
                } else {
                    let msg = if st.connected_port.is_none() {
                        "设备离线"
                    } else if st.preview_supported {
                        "等待副屏画面"
                    } else {
                        "固件不支持预览"
                    };
                    text(&f.small, msg, 807., 314., 121., 44., COL_SILVER);
                }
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
                        if a.muted { "静音" } else { "" }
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
                let (mask, clip) = st.gallery_manifest.unwrap_or_default();
                row(
                    0,
                    "已用槽位",
                    &st.gallery_manifest
                        .map(|_| format!("{} / 10", mask.count_ones()))
                        .unwrap_or_else(|| "等待设备清单".into()),
                );
                row(
                    1,
                    "动态壁纸",
                    if st.gallery_manifest.is_none() {
                        "—"
                    } else if clip {
                        "已载入"
                    } else {
                        "空"
                    },
                );
                let target_desc = match v.gallery_slot {
                    Some(GALLERY_CLIP_U8) => {
                        if clip {
                            "LIVE 动态壁纸槽（已载入 · 可上传 GIF 替换或点击“删除选中”）"
                                .to_string()
                        } else {
                            "LIVE 动态壁纸槽（空 · 拖入或上传 GIF 动图写入）".to_string()
                        }
                    }
                    Some(s) if s < 10 => {
                        if mask & (1 << s) != 0 {
                            format!(
                                "海报槽位 #{:02}（已占用 · 上传静态图将覆盖，或点击“删除选中”）",
                                s + 1
                            )
                        } else {
                            format!(
                                "海报槽位 #{:02}（空槽 · 上传静态图片将直接写入此槽）",
                                s + 1
                            )
                        }
                    }
                    _ => "点击已有槽位即刻固定上屏 · 点击空槽可指定上传位置".to_string(),
                };
                row(2, "目标槽位", &target_desc);
                let draw_slot = |rect: RectF, used: bool, sel: bool, label: &str| {
                    let hov = v.hover.is_some_and(|(hx, hy)| rect.contains(hx, hy));
                    self.fill_rect(
                        rt,
                        b,
                        rect,
                        if used {
                            accent
                        } else if hov {
                            COL_HOVER
                        } else {
                            COL_ACTIVE
                        },
                    );
                    if sel {
                        self.stroke_rect(
                            rt,
                            b,
                            RectF::new(rect.x - 2., rect.y - 2., rect.w + 4., rect.h + 4.),
                            COL_WHITE,
                            2.,
                        );
                    } else if hov {
                        self.stroke_rect(rt, b, rect, COL_SILVER, 1.);
                    }
                    self.text(
                        rt,
                        b,
                        &f.mono,
                        label,
                        rect,
                        if used { COL_BG } else { COL_SILVER },
                        Align::Center,
                        true,
                    );
                };
                for i in 0..10 {
                    let slot = i as u8;
                    draw_slot(
                        gallery_poster_rect(i),
                        mask & (1 << i) != 0,
                        v.gallery_slot == Some(slot),
                        &format!("{:02}", i + 1),
                    );
                }
                draw_slot(
                    GALLERY_LIVE_RECT,
                    clip,
                    v.gallery_slot == Some(GALLERY_CLIP_U8),
                    "LIVE",
                );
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
                row(1, "当前状态", &st.auto_pilot_scene);
                row(2, "空闲阈值", &format!("{} 秒", st.idle_timeout_sec));
                row(3, "当前目标", scene(st.device_mode));
                row(
                    4,
                    "温控阈值",
                    &format!(
                        "CPU {} °C    /    GPU {} °C",
                        st.cpu_alert_c, st.gpu_alert_c
                    ),
                );
                row(
                    5,
                    "场景优先级",
                    &format!(
                        "手动停留 {} 秒，随后 AI 04 > 游戏 01 > 其他，空闲保持亮度",
                        monolith_core::MANUAL_HOLD_SECS
                    ),
                );
            }
            StudioPage::Taskbar => {
                row(0, "像素条", on(st.taskbar_visible));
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
        for (i, label) in a.iter().enumerate() {
            let r = button(i, a.len());
            let selected = match v.page {
                StudioPage::Overview => i == st.device_mode as usize,
                StudioPage::Taskbar => match i {
                    0 => st.taskbar_visible,
                    1 => st.taskbar_hide_fullscreen,
                    _ => i == st.taskbar_style as usize + 2,
                },
                _ => i == 0,
            };
            let enabled = match (v.page, i) {
                (StudioPage::Gallery, 1) => {
                    st.connected_port.is_some()
                        && v.gallery_slot.is_some_and(|s| {
                            st.gallery_manifest.is_none_or(|(mask, clip)| {
                                if s == GALLERY_CLIP_U8 {
                                    clip
                                } else {
                                    mask & (1 << s) != 0
                                }
                            })
                        })
                }
                (StudioPage::Gallery, 3) => true,
                (StudioPage::Gallery, _) => st.connected_port.is_some(),
                _ => true,
            };
            self.draw_button(
                rt,
                b,
                r,
                label,
                v.hover.is_some_and(|(x, y)| r.contains(x, y)),
                enabled,
                selected.then_some(accent),
            );
        }
        text(&f.small, v.status_msg, 240., 643., 690., 28., COL_SILVER);
    }
}
