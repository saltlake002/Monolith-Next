use super::*;

impl StudioRenderer {
    pub(super) fn draw_tab_appearance(
        &self,
        rt: &ID2D1HwndRenderTarget,
        b: &ID2D1SolidColorBrush,
        rt_state: &StudioView<'_>,
        st: &SharedState,
        accent: D2D1_COLOR_F,
        accent_soft: D2D1_COLOR_F,
    ) {
        let hover = rt_state.hover;

        // 01 WATCHFACE & 5-MODE DOCK
        self.draw_section_header(
            rt,
            b,
            66.0,
            "01 · MONOLITH DOCK & WATCHFACE / 模态与表盘",
            "",
        );
        let modes = monolith_core::SCENES;
        for (i, label) in modes.iter().enumerate() {
            let r = mode_pill_rect(i);
            let active = st.device_mode as usize == i;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            self.fill_rect(
                rt,
                b,
                r,
                if active {
                    accent_soft
                } else if hov {
                    COL_HOVER
                } else {
                    COL_SURFACE
                },
            );
            self.stroke_rect(rt, b, r, if active { COL_SILVER } else { COL_RULE }, 1.0);
            if active {
                self.fill_rect(rt, b, RectF::new(r.x, r.y, r.w, 2.5), accent);
            }
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                label,
                r,
                if active { COL_WHITE } else { COL_MUTED },
                Align::Center,
                true,
            );
        }
        let faces = [
            ("01", "SWISS", "瑞士印刷大数字"),
            ("02", "BRAUN", "博朗工业游标尺"),
            ("03", "MATRIX", "点阵阵列先锋"),
            ("04", "AVIONICS", "航电光轴姿态仪"),
        ];
        for (i, (num, name, desc)) in faces.iter().enumerate() {
            let r = face_rect(i);
            let active = st.active_face as usize == i;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            self.fill_rect(
                rt,
                b,
                r,
                if active {
                    accent_soft
                } else if hov {
                    COL_HOVER
                } else {
                    COL_SURFACE
                },
            );
            self.stroke_rect(rt, b, r, if active { COL_SILVER } else { COL_RULE }, 1.0);
            if active {
                self.fill_rect(rt, b, RectF::new(r.x, r.y, r.w, 2.5), accent);
            }
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                num,
                RectF::new(r.x + 12.0, r.y + 11.0, 28.0, 16.0),
                if active { accent } else { COL_MUTED },
                Align::Left,
                true,
            );
            self.text(
                rt,
                b,
                &self.fonts.body_semi,
                name,
                RectF::new(r.x + 12.0, r.y + 27.0, r.w - 24.0, 20.0),
                COL_WHITE,
                Align::Left,
                true,
            );
            self.text(
                rt,
                b,
                &self.fonts.small,
                desc,
                RectF::new(r.x + 12.0, r.y + 47.0, r.w - 24.0, 16.0),
                COL_MUTED,
                Align::Left,
                true,
            );
        }

        // 02 ACCENT PALETTE
        self.draw_section_header(
            rt,
            b,
            188.0,
            "02 · SIGNAL ACCENT / 主题信号色",
            "SAVED TO WIDGET.INI",
        );
        for (i, (rgb, name)) in ACCENT_PRESETS.iter().enumerate() {
            let r = accent_rect(i);
            let active = (st.accent_rgb & 0x00FF_FFFF) == *rgb;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            let sw_col = hex_color(*rgb, 1.0);
            self.fill_rect(
                rt,
                b,
                r,
                if active {
                    COL_ACTIVE
                } else if hov {
                    COL_HOVER
                } else {
                    COL_SURFACE
                },
            );
            self.stroke_rect(rt, b, r, if active { COL_SILVER } else { COL_RULE }, 1.0);
            self.fill_rect(
                rt,
                b,
                RectF::new(r.x + 12.0, r.y + 16.0, 12.0, 12.0),
                sw_col,
            );
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                name,
                RectF::new(r.x + 32.0, r.y, r.w - 38.0, r.h),
                if active { COL_WHITE } else { COL_SILVER },
                Align::Left,
                true,
            );
            if active {
                self.fill_rect(rt, b, RectF::new(r.x, r.y + r.h - 2.0, r.w, 2.0), sw_col);
            }
        }

        // 03 THERMAL ALERTS & BRIGHTNESS (exact same 240..576 | 594..930 grid)
        self.draw_section_header(
            rt,
            b,
            282.0,
            "03 · THERMAL & LUMINANCE / 温控预警与亮度",
            "DRAG SLIDERS",
        );
        let cpu_t = st.cpu_alert_c.clamp(60, 100);
        let gpu_t = st.gpu_alert_c.clamp(60, 100);
        let br = st.brightness.clamp(15, 100);
        self.draw_slider(
            rt,
            b,
            SLIDER_CPU_ALERT,
            "CPU 红警温度阈值",
            &format!("{}°C", cpu_t),
            (cpu_t as f32 - 60.0) / 40.0,
            COL_RED,
        );
        self.draw_slider(
            rt,
            b,
            SLIDER_GPU_ALERT,
            "GPU 红警温度阈值",
            &format!("{}°C", gpu_t),
            (gpu_t as f32 - 60.0) / 40.0,
            COL_RED,
        );
        self.draw_slider(
            rt,
            b,
            SLIDER_BRIGHTNESS,
            "机箱副屏亮度",
            &format!("{}%", br),
            (br as f32 - 15.0) / 85.0,
            accent,
        );

        self.text(
            rt,
            b,
            &self.fonts.small,
            "亮度由 USB 同步到机箱副屏，范围 15% – 100%",
            RectF::new(594.0, 372.0, 336.0, 22.0),
            COL_MUTED,
            Align::Left,
            true,
        );

        // 04 Taskbar and fullscreen HUD
        let fs_hint = if st.taskbar_hide_fullscreen {
            "FULLSCREEN: AUTO-HIDE"
        } else {
            "FULLSCREEN: GAME HUD (CLICK-THROUGH)"
        };
        self.draw_section_header(
            rt,
            b,
            438.0,
            "04 · TASKBAR & HUD / 任务栏与游戏显示",
            fs_hint,
        );

        // Left Panel: Taskbar Pixel Bar
        self.fill_rect(rt, b, CARD_TASKBAR, COL_SURFACE);
        self.fill_rect(
            rt,
            b,
            RectF::new(CARD_TASKBAR.x, CARD_TASKBAR.y, CARD_TASKBAR.w, 26.0),
            COL_RAIL,
        );
        self.line(
            rt,
            b,
            CARD_TASKBAR.x,
            CARD_TASKBAR.y + 26.0,
            CARD_TASKBAR.x + CARD_TASKBAR.w,
            CARD_TASKBAR.y + 26.0,
            COL_RULE_DIM,
            1.0,
        );
        self.fill_rect(
            rt,
            b,
            RectF::new(CARD_TASKBAR.x + 14.0, CARD_TASKBAR.y + 10.0, 5.0, 5.0),
            if st.taskbar_visible {
                COL_GREEN
            } else {
                COL_DIM
            },
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "TASKBAR PIXEL BAR · 任务栏像素条",
            RectF::new(
                CARD_TASKBAR.x + 26.0,
                CARD_TASKBAR.y,
                CARD_TASKBAR.w - 36.0,
                26.0,
            ),
            COL_SILVER,
            Align::Left,
            true,
        );

        let tb_dim = !st.taskbar_visible;
        self.draw_panel_row_toggle(
            rt,
            b,
            TOGGLE_TASKBAR,
            "任务栏像素条",
            "底部任务栏左侧常驻显示",
            st.taskbar_visible,
            hover
                .map(|(x, y)| TOGGLE_TASKBAR.contains(x, y))
                .unwrap_or(false),
            false,
            accent,
        );
        self.line(
            rt,
            b,
            CARD_TASKBAR.x + 14.0,
            540.0,
            CARD_TASKBAR.x + CARD_TASKBAR.w - 14.0,
            540.0,
            COL_RULE_DIM,
            1.0,
        );
        self.draw_panel_row_toggle(
            rt,
            b,
            TOGGLE_TASKBAR_FS,
            "全屏游戏保持显示",
            "进入全屏自动防误触鼠标穿透",
            !st.taskbar_hide_fullscreen,
            hover
                .map(|(x, y)| TOGGLE_TASKBAR_FS.contains(x, y))
                .unwrap_or(false),
            tb_dim,
            accent,
        );
        self.line(
            rt,
            b,
            CARD_TASKBAR.x + 14.0,
            584.0,
            CARD_TASKBAR.x + CARD_TASKBAR.w - 14.0,
            584.0,
            COL_RULE_DIM,
            1.0,
        );
        {
            let r = BTN_TASKBAR_STYLE;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            let style_idx = (st.taskbar_style as usize).min(2);
            if hov {
                self.fill_rect(rt, b, r, COL_HOVER);
            }
            self.text(
                rt,
                b,
                &self.fonts.body_semi,
                "像素底衬风格",
                RectF::new(r.x + 14.0, r.y + 6.0, r.w - 140.0, 17.0),
                if tb_dim {
                    if hov {
                        COL_SILVER
                    } else {
                        COL_MUTED
                    }
                } else {
                    COL_WHITE
                },
                Align::Left,
                true,
            );
            self.text(
                rt,
                b,
                &self.fonts.small,
                "点击循环切换 3 种风格",
                RectF::new(r.x + 14.0, r.y + 23.0, r.w - 140.0, 16.0),
                if tb_dim { COL_DIM } else { COL_MUTED },
                Align::Left,
                true,
            );
            let pill = RectF::new(r.x + r.w - 118.0, r.y + 10.0, 104.0, 22.0);
            self.fill_rect(rt, b, pill, if tb_dim { COL_RAIL } else { COL_ACTIVE });
            self.stroke_rect(
                rt,
                b,
                pill,
                if hov {
                    COL_SILVER
                } else if tb_dim {
                    COL_RULE_DIM
                } else {
                    COL_RULE
                },
                1.0,
            );
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                &format!("{} ›", TASKBAR_STYLE_NAMES[style_idx]),
                pill,
                if tb_dim { COL_MUTED } else { COL_WHITE },
                Align::Center,
                true,
            );
        }
        self.stroke_rect(rt, b, CARD_TASKBAR, COL_RULE, 1.0);

        self.line(rt, b, 240.0, 638.0, 930.0, 638.0, COL_RULE_DIM, 1.0);
        {
            let r = TOGGLE_AUTO_PILOT;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            self.fill_rect(rt, b, r, if hov { COL_HOVER } else { COL_SURFACE });
            self.stroke_rect(
                rt,
                b,
                r,
                if st.auto_pilot {
                    accent
                } else if hov {
                    COL_SILVER
                } else {
                    COL_RULE
                },
                1.0,
            );
            let ap_txt = if st.auto_pilot {
                format!("AI 导演 · {}", st.auto_pilot_scene)
            } else {
                "智能场景导演".to_string()
            };
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                &ap_txt,
                RectF::new(r.x + 10.0, r.y, r.w - 54.0, r.h),
                if st.auto_pilot || hov {
                    COL_WHITE
                } else {
                    COL_SILVER
                },
                Align::Left,
                true,
            );
            self.draw_rocker(
                rt,
                b,
                r.x + r.w - 42.0,
                r.y + (r.h - 18.0) * 0.5,
                st.auto_pilot,
                false,
                accent,
            );
        }
        {
            let r = TOGGLE_LIGHT_THEME;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            self.fill_rect(rt, b, r, if hov { COL_HOVER } else { COL_SURFACE });
            self.stroke_rect(rt, b, r, if hov { COL_SILVER } else { COL_RULE }, 1.0);
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                if st.light_theme {
                    "副屏白色主题"
                } else {
                    "副屏纯黑主题"
                },
                RectF::new(r.x + 10.0, r.y, r.w - 54.0, r.h),
                if st.light_theme || hov {
                    COL_WHITE
                } else {
                    COL_SILVER
                },
                Align::Left,
                true,
            );
            self.draw_rocker(
                rt,
                b,
                r.x + r.w - 42.0,
                r.y + (r.h - 18.0) * 0.5,
                st.light_theme,
                false,
                accent,
            );
        }
        {
            let r = TOGGLE_DEMO;
            let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
            self.fill_rect(rt, b, r, if hov { COL_HOVER } else { COL_SURFACE });
            self.stroke_rect(rt, b, r, if hov { COL_SILVER } else { COL_RULE }, 1.0);
            self.text(
                rt,
                b,
                &self.fonts.mono_sm,
                "DEMO 演示",
                RectF::new(r.x + 10.0, r.y, r.w - 54.0, r.h),
                if st.demo_mode || hov {
                    COL_WHITE
                } else {
                    COL_SILVER
                },
                Align::Left,
                true,
            );
            self.draw_rocker(
                rt,
                b,
                r.x + r.w - 42.0,
                r.y + (r.h - 18.0) * 0.5,
                st.demo_mode,
                false,
                accent,
            );
        }
    }
}
