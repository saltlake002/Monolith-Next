use super::*;

impl StudioRenderer {
    pub(super) fn draw_tab_firmware(
        &self,
        rt: &ID2D1HwndRenderTarget,
        b: &ID2D1SolidColorBrush,
        rt_state: &StudioView<'_>,
        _st: &SharedState,
        accent: D2D1_COLOR_F,
        accent_soft: D2D1_COLOR_F,
    ) {
        let hover = rt_state.hover;

        // 01 TARGET UART PORT
        self.draw_section_header(
            rt,
            b,
            66.0,
            "01 · TARGET UART PORT / 选择 ESP32-P4 烧录串口",
            "ESP32-P4 · 460800 BAUD",
        );

        if rt_state.com_ports.is_empty() {
            let empty_box = RectF::new(240.0, 94.0, 544.0, 34.0);
            self.fill_rect(rt, b, empty_box, COL_SURFACE);
            self.stroke_rect(rt, b, empty_box, COL_RULE_DIM, 1.0);
            self.text(
                rt,
                b,
                &self.fonts.small,
                "未发现 COM 串口 — 副屏到货后插入数据线并点击右侧 REFRESH",
                RectF::new(252.0, 94.0, 520.0, 34.0),
                COL_MUTED,
                Align::Left,
                true,
            );
        } else {
            for (i, (port, is_usb)) in rt_state.com_ports.iter().take(5).enumerate() {
                let r = port_pill_rect(i);
                let sel = rt_state.selected_port == Some(port.as_str());
                let hov = hover.map(|(x, y)| r.contains(x, y)).unwrap_or(false);
                self.fill_rect(
                    rt,
                    b,
                    r,
                    if sel {
                        accent_soft
                    } else if hov {
                        COL_HOVER
                    } else {
                        COL_SURFACE
                    },
                );
                self.stroke_rect(rt, b, r, if sel { accent } else { COL_RULE }, 1.0);
                let lbl = if *is_usb {
                    format!("{}*", port)
                } else {
                    port.clone()
                };
                self.text(
                    rt,
                    b,
                    &self.fonts.mono_sm,
                    &lbl,
                    r,
                    if sel { COL_WHITE } else { COL_SILVER },
                    Align::Center,
                    true,
                );
            }
        }
        self.draw_button(
            rt,
            b,
            BTN_REFRESH_PORTS,
            "REFRESH PORTS",
            hover
                .map(|(x, y)| BTN_REFRESH_PORTS.contains(x, y))
                .unwrap_or(false),
            true,
            None,
        );

        // 02 FACTORY FLASH BACKUP & RESTORE
        self.draw_section_header(
            rt,
            b,
            154.0,
            "02 · FACTORY FLASH BACKUP & RESTORE / 原厂固件整片备份与恢复",
            "16 MB FULL DUMP",
        );
        let backup_summary = match rt_state.latest_backup {
            Some((name, mb)) => format!(
                "已保存 {} 份原厂备份  ·  最新: {} ({:.1} MB)",
                rt_state.backup_count, name, mb
            ),
            None => format!(
                "尚无备份文件  ·  目录: {}",
                rt_state.project_root.join("backups").display()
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
            "首次刷机前请先执行「原厂整片备份」，刷入前会自动暂停串口监控防止端口占用。",
            RectF::new(240.0, 208.0, 690.0, 20.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.draw_button(
            rt,
            b,
            BTN_BACKUP_FLASH,
            "BACKUP FACTORY FLASH / 备份原厂固件",
            hover
                .map(|(x, y)| BTN_BACKUP_FLASH.contains(x, y))
                .unwrap_or(false),
            rt_state.selected_port.is_some(),
            Some(accent),
        );
        self.draw_button(
            rt,
            b,
            BTN_RESTORE_FLASH,
            "SELECT BACKUP / 选择备份恢复",
            hover
                .map(|(x, y)| BTN_RESTORE_FLASH.contains(x, y))
                .unwrap_or(false),
            rt_state.selected_port.is_some(),
            None,
        );

        // 03 MONOLITH FIRMWARE FLASH
        self.draw_section_header(
            rt,
            b,
            304.0,
            "03 · MONOLITH FIRMWARE FLASH / 一键刷入 5 页 Monolith 固件",
            "ESP-IDF 6.1 USB OTA",
        );
        let fw_line = match rt_state.firmware_kb {
            Some(kb) => match rt_state.firmware_tag {
                Some(tag) => format!(
                    "固件已就绪: case_subscreen_monitor.bin  ({:.1} KB · {})",
                    kb, tag
                ),
                None => format!(
                    "固件已就绪: firmware/build/case_subscreen_monitor.bin  ({:.1} KB · 0 ERRORS)",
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
        let target_lbl = match rt_state.selected_port {
            Some(p) => format!("FLASH MONOLITH FIRMWARE  →  {}  (打开终端显示烧录进度)", p),
            None => "FLASH MONOLITH FIRMWARE  (请先连接 ESP32-P4 并选择 COM 串口)".to_string(),
        };
        self.draw_button(
            rt,
            b,
            BTN_FLASH_MONOLITH,
            &target_lbl,
            hover
                .map(|(x, y)| BTN_FLASH_MONOLITH.contains(x, y))
                .unwrap_or(false),
            rt_state.selected_port.is_some() && rt_state.firmware_kb.is_some(),
            Some(accent),
        );

        // 04 WINDOWS AUTOSTART & DEPLOY
        self.draw_section_header(
            rt,
            b,
            462.0,
            "04 · AUTOSTART & DEPLOY / 开机自启与安装件更新",
            "PROGRAM FILES · SHA-256",
        );
        let auto_txt = if rt_state.autostart_enabled {
            "自启任务: 已启用 (CaseSubscreenAgent · 最高权限无 UAC)"
        } else {
            "自启任务: 未启用（开机不会自动启动后台监控守护）"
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
            &deploy_txt,
            RectF::new(240.0, 515.0, 690.0, 18.0),
            deploy_col,
            Align::Left,
            true,
        );
        let update_lbl = if update_ready {
            if deploy.installed_hash.is_none() {
                "INSTALL TO PROGRAM FILES".to_string()
            } else {
                format!(
                    "UPDATE & RESTART ({})",
                    short_hash(deploy.candidate_hash.as_deref())
                )
            }
        } else {
            "UP TO DATE / 已是最新".to_string()
        };
        self.draw_button(
            rt,
            b,
            BTN_UPDATE_INSTALL,
            &update_lbl,
            hover
                .map(|(x, y)| BTN_UPDATE_INSTALL.contains(x, y))
                .unwrap_or(false),
            update_ready,
            if update_ready { Some(accent) } else { None },
        );
        self.draw_button(
            rt,
            b,
            BTN_AUTOSTART_ON,
            if rt_state.autostart_enabled {
                "AUTOSTART ON / 已启用自启"
            } else {
                "ENABLE AUTOSTART / 启用自启"
            },
            hover
                .map(|(x, y)| BTN_AUTOSTART_ON.contains(x, y))
                .unwrap_or(false),
            !rt_state.autostart_enabled,
            if !rt_state.autostart_enabled && !update_ready {
                Some(accent)
            } else {
                None
            },
        );
        self.draw_button(
            rt,
            b,
            BTN_AUTOSTART_OFF,
            "DISABLE / 取消自启",
            hover
                .map(|(x, y)| BTN_AUTOSTART_OFF.contains(x, y))
                .unwrap_or(false),
            rt_state.autostart_enabled,
            None,
        );

        // Status line at bottom
        self.line(rt, b, 240.0, 638.0, 930.0, 638.0, COL_RULE_DIM, 1.0);
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &rt_state.status_msg,
            RectF::new(240.0, 648.0, 690.0, 22.0),
            accent,
            Align::Left,
            true,
        );
    }
}
