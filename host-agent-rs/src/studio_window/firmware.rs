use super::*;

impl StudioRenderer {
    pub(super) fn draw_tab_firmware(
        &self,
        rt: &ID2D1RenderTarget,
        b: &ID2D1SolidColorBrush,
        rt_state: &StudioView<'_>,
        _st: &SharedState,
        accent: D2D1_COLOR_F,
        _accent_soft: D2D1_COLOR_F,
    ) {
        let hover = rt_state.hover;
        let busy = rt_state.maintenance_busy;

        // 01 TARGET UART PORT
        self.draw_section_header(
            rt,
            b,
            66.0,
            "01 · 选择 ESP32-P4 维护串口",
            if busy {
                "维护进行中 · 串口已锁定"
            } else {
                "ESP32-P4 · 460800 BAUD"
            },
        );

        if rt_state.com_ports.is_empty() {
            let empty_box = RectF::new(240.0, 94.0, 544.0, 34.0);
            self.fill_rect(rt, b, empty_box, COL_SURFACE);
            self.stroke_rect(rt, b, empty_box, COL_RULE_DIM, 1.0);
            self.text(
                rt,
                b,
                &self.fonts.small,
                "未发现 COM 串口 — 连接副屏数据线后点击右侧“刷新串口”",
                RectF::new(252.0, 94.0, 520.0, 34.0),
                COL_MUTED,
                Align::Left,
                true,
            );
        } else {
            for (i, (port, is_usb)) in rt_state.com_ports.iter().take(5).enumerate() {
                let r = port_pill_rect(i);
                let sel = rt_state.selected_port == Some(port.as_str());
                let hov = !busy && hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
                self.fill_rect(
                    rt,
                    b,
                    r,
                    if sel {
                        COL_SELECTED
                    } else if hov {
                        COL_HOVER
                    } else {
                        COL_SURFACE
                    },
                );
                self.stroke_rect(rt, b, r, if sel { COL_SILVER } else { COL_RULE }, 1.0);
                if sel {
                    self.fill_rect(
                        rt,
                        b,
                        RectF::new(r.x + 18.0, r.y + r.h - 2.5, r.w - 36.0, 2.5),
                        accent,
                    );
                }
                let lbl = if *is_usb {
                    format!("{port} · USB")
                } else {
                    port.clone()
                };
                self.text(
                    rt,
                    b,
                    &self.fonts.mono_sm,
                    &lbl,
                    r,
                    if busy {
                        COL_DIM
                    } else if sel || hov {
                        COL_WHITE
                    } else {
                        COL_SILVER
                    },
                    Align::Center,
                    true,
                );
            }
        }
        self.draw_button_styled(
            rt,
            b,
            BTN_REFRESH_PORTS,
            "刷新串口",
            hover
                .map(|(x, y)| BTN_REFRESH_PORTS.contains(x, y))
                .unwrap_or(false),
            !busy,
            ButtonKind::Normal,
            accent,
        );

        // 02 FACTORY FLASH BACKUP & RESTORE
        self.draw_section_header(
            rt,
            b,
            154.0,
            "02 · 原厂固件整片备份与恢复",
            "16 MB 完整镜像",
        );
        let backup_summary = match rt_state.latest_backup {
            Some((name, mb)) => shorten_middle(
                &format!(
                    "已保存 {} 份原厂备份  ·  最新: {} ({:.1} MB)",
                    rt_state.backup_count, name, mb
                ),
                74,
            ),
            None => shorten_middle(
                &format!(
                    "尚无备份文件  ·  目录: {}",
                    rt_state.project_root.join("backups").display()
                ),
                74,
            ),
        };
        self.text(
            rt,
            b,
            &self.fonts.small,
            &backup_summary,
            RectF::new(240.0, 186.0, 690.0, 20.0),
            COL_SILVER,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.small,
            "首次刷机前请先执行原厂备份；写操作执行前会自动暂停串口监控并在独立终端二次确认。",
            RectF::new(240.0, 208.0, 690.0, 20.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.draw_button_styled(
            rt,
            b,
            BTN_BACKUP_FLASH,
            "备份原厂固件（只读）",
            hover
                .map(|(x, y)| BTN_BACKUP_FLASH.contains(x, y))
                .unwrap_or(false),
            rt_state.selected_port.is_some() && !busy,
            ButtonKind::Primary,
            accent,
        );
        self.line(rt, b, 585.0, 246.0, 585.0, 276.0, COL_RULE, 1.0);
        self.draw_button_styled(
            rt,
            b,
            BTN_RESTORE_FLASH,
            "选择备份并恢复（覆写闪存）",
            hover
                .map(|(x, y)| BTN_RESTORE_FLASH.contains(x, y))
                .unwrap_or(false),
            rt_state.selected_port.is_some() && !busy,
            ButtonKind::Danger { armed: false },
            accent,
        );

        // 03 MONOLITH FIRMWARE FLASH
        self.draw_section_header(
            rt,
            b,
            304.0,
            "03 · 刷写 Monolith 副屏固件",
            "ESP-IDF 6.1 · USB / OTA",
        );
        let fw_line = match rt_state.firmware_kb {
            Some(kb) => match rt_state.firmware_tag {
                Some(tag) => format!(
                    "本地固件已就绪: case_subscreen_monitor.bin  ({:.1} KB · {})",
                    kb, tag
                ),
                None => format!(
                    "本地固件已就绪: firmware/build/case_subscreen_monitor.bin  ({:.1} KB)",
                    kb
                ),
            },
            None => "未检测到已编译固件: firmware/build/case_subscreen_monitor.bin".to_string(),
        };
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &fw_line,
            RectF::new(240.0, 336.0, 690.0, 20.0),
            if rt_state.firmware_kb.is_some() {
                COL_GREEN
            } else {
                COL_AMBER
            },
            Align::Left,
            true,
        );
        let target_lbl = if busy {
            "设备维护终端运行中 · 请在终端完成后继续".to_string()
        } else {
            match rt_state.selected_port {
                Some(p) => format!("刷写 Monolith 固件至 {p}（打开终端确认并查看进度）"),
                None => "刷写 Monolith 固件（请先连接副屏并选择上方 COM 串口）".to_string(),
            }
        };
        self.draw_button_styled(
            rt,
            b,
            BTN_FLASH_MONOLITH,
            &target_lbl,
            hover
                .map(|(x, y)| BTN_FLASH_MONOLITH.contains(x, y))
                .unwrap_or(false),
            rt_state.selected_port.is_some() && rt_state.firmware_kb.is_some() && !busy,
            ButtonKind::Danger { armed: false },
            accent,
        );

        // 04 WINDOWS AUTOSTART & DEPLOY
        self.draw_section_header(
            rt,
            b,
            462.0,
            "04 · 副屏服务自启任务与安装件维护",
            "Program Files · SHA-256",
        );
        let auto_txt = if rt_state.autostart_enabled {
            "开机任务: 已启用 (MonolithAgent · 独立高权限硬件采集)"
        } else {
            "开机任务: 未启用（由桌面按普通权限拉起副屏服务）"
        };
        self.text(
            rt,
            b,
            &self.fonts.small,
            auto_txt,
            RectF::new(240.0, 492.0, 690.0, 20.0),
            if rt_state.autostart_enabled {
                COL_GREEN
            } else {
                COL_SILVER
            },
            Align::Left,
            true,
        );
        let deploy = rt_state.install_status;
        let update_ready = deploy.update_available();
        let (deploy_txt, deploy_col) = deploy.summary_line();
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &shorten_middle(&deploy_txt, 82),
            RectF::new(240.0, 515.0, 690.0, 18.0),
            deploy_col,
            Align::Left,
            true,
        );
        let update_lbl = if update_ready {
            if deploy.installed_hash.is_none() {
                "部署到 Program Files".to_string()
            } else {
                format!(
                    "更新安装件 ({})",
                    short_hash(deploy.candidate_hash.as_deref())
                )
            }
        } else if deploy.installed_hash.is_none() || deploy.candidate_hash.is_none() {
            "暂无可用安装件".to_string()
        } else {
            "安装件已是最新".to_string()
        };
        self.draw_button_styled(
            rt,
            b,
            BTN_UPDATE_INSTALL,
            &update_lbl,
            hover
                .map(|(x, y)| BTN_UPDATE_INSTALL.contains(x, y))
                .unwrap_or(false),
            update_ready && !busy,
            ButtonKind::Primary,
            accent,
        );
        self.draw_button_styled(
            rt,
            b,
            BTN_AUTOSTART_ON,
            if rt_state.autostart_enabled {
                "已启用开机自启"
            } else {
                "启用开机自启"
            },
            hover
                .map(|(x, y)| BTN_AUTOSTART_ON.contains(x, y))
                .unwrap_or(false),
            !rt_state.autostart_enabled && !busy,
            if rt_state.autostart_enabled {
                ButtonKind::Selected
            } else {
                ButtonKind::Normal
            },
            accent,
        );
        self.line(rt, b, 699.0, 550.0, 699.0, 578.0, COL_RULE, 1.0);
        self.draw_button_styled(
            rt,
            b,
            BTN_AUTOSTART_OFF,
            "停用开机自启",
            hover
                .map(|(x, y)| BTN_AUTOSTART_OFF.contains(x, y))
                .unwrap_or(false),
            rt_state.autostart_enabled && !busy,
            ButtonKind::Danger { armed: false },
            accent,
        );

        // Status line at bottom
        self.line(rt, b, 240.0, 638.0, 930.0, 638.0, COL_RULE_DIM, 1.0);
        self.text(
            rt,
            b,
            &self.fonts.small,
            &shorten_middle(rt_state.status_msg, 78),
            RectF::new(240.0, 646.0, 690.0, 24.0),
            if busy { COL_AMBER } else { COL_SILVER },
            Align::Left,
            true,
        );
    }
}
