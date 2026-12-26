use super::*;

impl StudioRenderer {
    pub(super) fn draw_tab_device(
        &self,
        rt: &ID2D1HwndRenderTarget,
        b: &ID2D1SolidColorBrush,
        rt_state: &StudioView<'_>,
        st: &SharedState,
        accent: D2D1_COLOR_F,
        _accent_soft: D2D1_COLOR_F,
    ) {
        let hover = rt_state.hover;
        let m = st.metrics;

        // 01 LIVE TELEMETRY MATRIX
        self.draw_section_header(
            rt,
            b,
            66.0,
            "01 · LIVE TELEMETRY MATRIX / 实时硬件传感器",
            &format!(
                "#{} · {:.1} Hz · {:.0} ms · age {:.0} ms",
                st.sample_count,
                st.sample_hz,
                st.actual_period_ms,
                st.sampled_at
                    .map_or(0.0, |t| t.elapsed().as_secs_f64() * 1000.0)
            ),
        );

        let cols = [240.0, 415.0, 590.0, 765.0];
        let col_w = 165.0;
        for &cx in &cols[1..] {
            self.line(rt, b, cx - 6.0, 98.0, cx - 6.0, 206.0, COL_RULE_DIM, 1.0);
        }

        // Col 0: CPU
        let cpu_hot = m.cpu_temp >= st.cpu_alert_c as f32;
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "CPU TEMP",
            RectF::new(cols[0], 98.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.metric_lg,
            &if m.valid & crate::metrics::CPU_TEMP != 0 {
                format!("{:.1}°", m.cpu_temp)
            } else {
                "--".into()
            },
            RectF::new(cols[0], 116.0, col_w, 40.0),
            if cpu_hot { COL_RED } else { COL_WHITE },
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "LOAD  {:.0}%",
                m.reading(crate::metrics::CPU_USAGE, m.cpu_usage)
            ),
            RectF::new(cols[0], 162.0, col_w, 16.0),
            COL_SILVER,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "{:.0} MHz · {:.1} W",
                m.reading(crate::metrics::CPU_CLOCK_MHZ, m.cpu_clock_mhz),
                m.reading(crate::metrics::CPU_POWER_W, m.cpu_power_w)
            ),
            RectF::new(cols[0], 182.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );

        // Col 1: GPU
        let gpu_hot = m.gpu_temp >= st.gpu_alert_c as f32;
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "GPU TEMP",
            RectF::new(cols[1], 98.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.metric_lg,
            &if m.valid & crate::metrics::GPU_TEMP != 0 {
                format!("{:.1}°", m.gpu_temp)
            } else {
                "--".into()
            },
            RectF::new(cols[1], 116.0, col_w, 40.0),
            if gpu_hot { COL_RED } else { COL_WHITE },
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "LOAD  {:.0}%",
                m.reading(crate::metrics::GPU_USAGE, m.gpu_usage)
            ),
            RectF::new(cols[1], 162.0, col_w, 16.0),
            COL_SILVER,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "{:.0} MHz · {:.1} W",
                m.reading(crate::metrics::GPU_CLOCK_MHZ, m.gpu_clock_mhz),
                m.reading(crate::metrics::GPU_POWER_W, m.gpu_power_w)
            ),
            RectF::new(cols[1], 182.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );

        // Col 2: MEM & FPS
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "FRAME RATE (ETW)",
            RectF::new(cols[2], 98.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        let fps_txt = if m.fps > 0.5 {
            format!("{:.0}", m.reading(crate::metrics::FPS, m.fps))
        } else {
            "--".to_string()
        };
        self.text(
            rt,
            b,
            &self.fonts.metric_lg,
            &fps_txt,
            RectF::new(cols[2], 116.0, col_w, 40.0),
            if m.fps > 0.5 { accent } else { COL_DIM },
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "RAM   {:.1}/{:.0} GB",
                m.reading(crate::metrics::RAM_USED_GB, m.ram_used_gb),
                m.reading(crate::metrics::RAM_TOTAL_GB, m.ram_total_gb)
            ),
            RectF::new(cols[2], 162.0, col_w, 16.0),
            COL_SILVER,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "VRAM  {:.1}/{:.0} GB",
                m.reading(crate::metrics::VRAM_USED_GB, m.vram_used_gb),
                m.reading(crate::metrics::VRAM_TOTAL_GB, m.vram_total_gb)
            ),
            RectF::new(cols[2], 182.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );

        // Col 3: POWER & TX
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "TOTAL DRAW",
            RectF::new(cols[3], 98.0, col_w, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.metric_lg,
            &format!("{:.0}W", m.total_power()),
            RectF::new(cols[3], 116.0, col_w, 40.0),
            COL_WHITE,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!("TX OK   {}", st.tx_packets),
            RectF::new(cols[3], 162.0, col_w, 16.0),
            COL_SILVER,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!("TX ERR  {}", st.tx_errors),
            RectF::new(cols[3], 182.0, col_w, 16.0),
            if st.tx_errors > 0 {
                COL_AMBER
            } else {
                COL_MUTED
            },
            Align::Left,
            true,
        );

        // Sensor source line
        self.line(rt, b, 240.0, 214.0, 930.0, 214.0, COL_RULE_DIM, 1.0);
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &format!(
                "CPU SRC: {}    |    GPU SRC: {}",
                st.cpu_source, st.gpu_source
            ),
            RectF::new(240.0, 222.0, 690.0, 18.0),
            COL_MUTED,
            Align::Left,
            true,
        );

        // 02 SERIAL PORTS & LINK DIAGNOSTICS
        self.draw_section_header(
            rt,
            b,
            258.0,
            "02 · SERIAL PORTS & LINK DIAGNOSTICS / 串口与链路诊断",
            "AUTO-PROBE 10S · RTS=0 SAFE",
        );

        // Left port list box
        let port_box = RectF::new(240.0, 290.0, 376.0, 152.0);
        self.fill_rect(rt, b, port_box, COL_SURFACE);
        self.stroke_rect(rt, b, port_box, COL_RULE, 1.0);
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "DETECTED WINDOWS COM PORTS",
            RectF::new(252.0, 298.0, 350.0, 16.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.line(rt, b, 252.0, 318.0, 604.0, 318.0, COL_RULE_DIM, 1.0);

        if rt_state.com_ports.is_empty() {
            self.text(
                rt,
                b,
                &self.fonts.small,
                "未检测到可用 COM 串口（插入 ESP32-P4 USB 线后自动识别）",
                RectF::new(252.0, 336.0, 352.0, 44.0),
                COL_MUTED,
                Align::Left,
                false,
            );
        } else {
            for (idx, (port, is_usb)) in rt_state.com_ports.iter().take(4).enumerate() {
                let y = 326.0 + (idx as f32) * 28.0;
                let linked = st.connected_port.as_deref() == Some(port.as_str());
                self.fill_rect(
                    rt,
                    b,
                    RectF::new(254.0, y + 7.0, 6.0, 6.0),
                    if linked {
                        COL_GREEN
                    } else if *is_usb {
                        accent
                    } else {
                        COL_DIM
                    },
                );
                self.text(
                    rt,
                    b,
                    &self.fonts.mono,
                    port,
                    RectF::new(268.0, y, 88.0, 20.0),
                    COL_WHITE,
                    Align::Left,
                    true,
                );
                self.text(
                    rt,
                    b,
                    &self.fonts.mono_sm,
                    if *is_usb {
                        "USB CDC (USBSER)"
                    } else {
                        "LEGACY UART"
                    },
                    RectF::new(360.0, y, 148.0, 20.0),
                    COL_MUTED,
                    Align::Left,
                    true,
                );
                self.text(
                    rt,
                    b,
                    &self.fonts.mono_sm,
                    if linked { "LINKED" } else { "IDLE" },
                    RectF::new(512.0, y, 90.0, 20.0),
                    if linked { COL_GREEN } else { COL_DIM },
                    Align::Right,
                    true,
                );
            }
        }

        // Right diagnostic status + buttons
        let link_str = match (&st.connected_port, &st.device_firmware) {
            (Some(p), Some(fw)) => format!("{}  ·  {}", p, fw),
            (Some(p), None) => format!("CONNECTED ({})", p),
            _ => "STANDBY · POLLING".to_string(),
        };
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "USB / FW",
            RectF::new(636.0, 294.0, 82.0, 18.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &link_str,
            RectF::new(718.0, 294.0, 212.0, 18.0),
            if st.connected_port.is_some() {
                COL_GREEN
            } else {
                COL_WHITE
            },
            Align::Right,
            true,
        );

        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            "PRIVILEGE",
            RectF::new(636.0, 322.0, 90.0, 18.0),
            COL_MUTED,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            if rt_state.is_admin {
                "ADMIN COLLECTOR"
            } else {
                "STANDARD COLLECTOR"
            },
            RectF::new(726.0, 322.0, 204.0, 18.0),
            if rt_state.is_admin {
                COL_GREEN
            } else {
                COL_AMBER
            },
            Align::Right,
            true,
        );

        self.draw_button(
            rt,
            b,
            BTN_RESCAN_USB,
            "RE-SCAN USB PORTS / 立即重扫串口",
            hover
                .map(|(x, y)| BTN_RESCAN_USB.contains(x, y))
                .unwrap_or(false),
            true,
            Some(accent),
        );
        if rt_state.is_admin {
            self.draw_button(
                rt,
                b,
                BTN_ELEVATE_ADMIN,
                if st.rot180 {
                    "FLIP 180° (PPA) · 当前: 180° 倒装"
                } else {
                    "FLIP 180° (PPA) · 当前: 0° 正装"
                },
                hover
                    .map(|(x, y)| BTN_ELEVATE_ADMIN.contains(x, y))
                    .unwrap_or(false),
                true,
                if st.rot180 { Some(accent) } else { None },
            );
        } else {
            self.draw_button(
                rt,
                b,
                BTN_ELEVATE_ADMIN,
                "启用管理员硬件采集",
                hover
                    .map(|(x, y)| BTN_ELEVATE_ADMIN.contains(x, y))
                    .unwrap_or(false),
                true,
                Some(COL_AMBER),
            );
        }

        // 03 LIVE PROTOCOL FRAME + GALLERY POSTER UPLOADER (drag & drop supported!)
        self.draw_section_header(
            rt,
            b,
            474.0,
            "03 · TELEMETRY & 7MB GALLERY / 协议与画廊传图",
            "",
        );
        self.draw_button(
            rt,
            b,
            BTN_UPLOAD_POSTER,
            "POSTER / GIF 传图",
            hover
                .map(|(x, y)| BTN_UPLOAD_POSTER.contains(x, y))
                .unwrap_or(false),
            st.connected_port.is_some(),
            Some(accent),
        );
        self.draw_button(
            rt,
            b,
            BTN_CLEAR_GALLERY,
            "CLEAR / 清空",
            hover
                .map(|(x, y)| BTN_CLEAR_GALLERY.contains(x, y))
                .unwrap_or(false),
            st.connected_port.is_some(),
            None,
        );
        let frame_box = RectF::new(240.0, 508.0, 690.0, 123.0);
        self.fill_rect(rt, b, frame_box, COL_RAIL);
        self.stroke_rect(rt, b, frame_box, COL_RULE, 1.0);
        let mut latency = {
            let t = st.timings.lock().unwrap_or_else(|e| e.into_inner());
            format!(
                "ms P50/95/99 (n)  SAMPLE {}  USB {}  UI {}  SKIP {}",
                t.collection.summary(),
                t.sent.summary(),
                t.painted.summary(),
                st.missed_ticks
            )
        };
        if crate::preferences::SAVE_FAILED.load(Ordering::Acquire) {
            latency.push_str(" · 配置保存失败");
        }
        let frame_txt = if st.sample_count == 0 {
            "Waiting for first telemetry sample...".to_string()
        } else {
            m.summary()
        };
        self.text(
            rt,
            b,
            &self.fonts.mono,
            &frame_txt,
            RectF::new(254.0, 514.0, 662.0, 44.0),
            COL_WHITE,
            Align::Left,
            true,
        );
        self.line(rt, b, 254.0, 566.0, 916.0, 566.0, COL_RULE_DIM, 1.0);
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &latency,
            RectF::new(254.0, 574.0, 662.0, 18.0),
            COL_SILVER,
            Align::Left,
            true,
        );

        let (frame, memory) = if let Some(p) = st.device_perf {
            let ms = |us: u32| us as f64 / 1000.0;
            let mib = |bytes: u32| bytes as f64 / 1048576.0;
            let frames = if p.frames == 0 {
                "—".to_owned()
            } else {
                let [mid, high, peak] = p.frame_us.map(ms);
                format!("{mid:.1}/{high:.1}/{peak:.1} ms")
            };
            let touch = if p.touches == 0 {
                "等待触摸".to_owned()
            } else {
                format!("{:.1}/{:.1} ms", ms(p.input_us), ms(p.touch_us))
            };
            (
                format!("副屏帧 P50/95/MAX  {frames}     触摸 P95 接收/提交  {touch}"),
                format!(
                    "PSRAM 已用/空闲/最大块  {:.1}/{:.1}/{:.1} MiB     USB 写失败/丢弃  {}/{}",
                    mib(p.used),
                    mib(p.free),
                    mib(p.largest),
                    p.tx_failures,
                    p.tx_dropped
                ),
            )
        } else {
            let status = if st.connected_port.is_some() {
                "等待副屏性能数据，需支持扩展 PERF 的固件"
            } else {
                "副屏未连接"
            };
            (status.to_owned(), String::new())
        };
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &frame,
            RectF::new(254.0, 592.0, 662.0, 18.0),
            COL_WHITE,
            Align::Left,
            true,
        );
        self.text(
            rt,
            b,
            &self.fonts.mono_sm,
            &memory,
            RectF::new(254.0, 610.0, 662.0, 18.0),
            COL_SILVER,
            Align::Left,
            true,
        );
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
