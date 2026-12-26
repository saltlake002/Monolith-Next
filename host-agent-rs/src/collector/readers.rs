use super::*;
pub(super) enum GpuReader {
    Radeon(AmdAdlReader),
    #[cfg(feature = "nvidia")]
    Nvidia(NvmlReader),
}
impl GpuReader {
    fn detect() -> Option<Self> {
        let amd = AmdAdlReader::new();
        let mut first = Metrics::missing();
        amd.read(&mut first);
        let amd_ok = amd.available
            && (first.gpu_usage.is_finite()
                || first.gpu_temp.is_finite()
                || first.gpu_clock_mhz.is_finite());
        if amd_ok && amd.discrete {
            return Some(Self::Radeon(amd));
        }
        #[cfg(feature = "nvidia")]
        {
            let nv = NvmlReader::new();
            let mut first = Metrics::missing();
            nv.read(&mut first);
            if nv.available
                && (first.gpu_usage.is_finite()
                    || first.gpu_temp.is_finite()
                    || first.gpu_clock_mhz.is_finite())
            {
                return Some(Self::Nvidia(nv));
            }
        }
        if amd_ok {
            Some(Self::Radeon(amd))
        } else {
            None
        }
    }
    fn read(&self, m: &mut Metrics) {
        match self {
            Self::Radeon(a) => a.read(m),
            #[cfg(feature = "nvidia")]
            Self::Nvidia(n) => n.read(m),
        }
    }
    pub(super) fn name(&self) -> &str {
        match self {
            Self::Radeon(a) => &a.gpu_name,
            #[cfg(feature = "nvidia")]
            Self::Nvidia(n) => &n.gpu_name,
        }
    }
    fn source(&self) -> String {
        format!(
            "{} ({})",
            match self {
                Self::Radeon(_) => "AMD ADL2",
                #[cfg(feature = "nvidia")]
                Self::Nvidia(_) => "NVML",
            },
            self.name()
        )
    }
}

pub(super) struct DeviceReaders {
    pub(super) amd_cpu: AmdPawnIoReader,
    pub(super) gpu: Option<GpuReader>,
    pub(super) etw: EtwFpsMonitor,
    next_hardware: Instant,
    retry_gpu: Instant,
    pub(super) devices_changed: bool,
    last_enum: Instant,
    retry_cpu: Instant,
    pub(super) gpu_source: String,
}

impl DeviceReaders {
    pub(super) fn new(diagnostic: bool) -> Self {
        let gpu = GpuReader::detect();
        let gpu_source = gpu
            .as_ref()
            .map(GpuReader::source)
            .unwrap_or_else(|| "GPU unavailable".into());
        let now = Instant::now();
        Self {
            amd_cpu: AmdPawnIoReader::new(),
            gpu,
            gpu_source,
            etw: EtwFpsMonitor::new(diagnostic),
            devices_changed: false,
            last_enum: now,
            next_hardware: now,
            retry_gpu: now + Duration::from_secs(30),
            retry_cpu: now + Duration::from_secs(30),
        }
    }

    pub(super) fn on_power_resume(&mut self) {
        self.amd_cpu.reset_baselines();
        let now = Instant::now();
        self.next_hardware = now;
        self.devices_changed = true;
        self.last_enum = now.checked_sub(Duration::from_secs(15)).unwrap_or(now);
    }

    pub(super) fn sample(&mut self) -> Metrics {
        let now = Instant::now();
        let mut m = Metrics::missing();

        if now >= self.next_hardware {
            self.next_hardware = now + Duration::from_millis(950);
            let hw = self.amd_cpu.sample();
            (m.cpu_temp, m.cpu_power_w, m.cpu_clock_mhz) = (hw.temp_c, hw.power_w, hw.clock_mhz);
            if hw.temp_c.is_finite() || hw.power_w.is_finite() {
                self.retry_cpu = now + Duration::from_secs(30);
            } else if now >= self.retry_cpu
                && !self.amd_cpu.status.starts_with("非 AMD")
                && self.amd_cpu.status != "PawnIO 需要管理员权限"
            {
                self.amd_cpu = AmdPawnIoReader::new();
                self.retry_cpu = now + Duration::from_secs(30);
            }
            if now >= self.retry_gpu
                || (self.devices_changed
                    && now.duration_since(self.last_enum) >= Duration::from_secs(10))
            {
                self.devices_changed = false;
                self.last_enum = now;
                self.gpu = None; // Destroy the old driver context before allocating a replacement.
                self.gpu = GpuReader::detect();
                self.gpu_source = self
                    .gpu
                    .as_ref()
                    .map(GpuReader::source)
                    .unwrap_or_else(|| "GPU unavailable".into());

                self.retry_gpu = now + Duration::from_secs(30);
            }
            if let Some(g) = &self.gpu {
                g.read(&mut m);
            }
            if m.gpu_usage.is_finite() || m.gpu_temp.is_finite() || m.gpu_clock_mhz.is_finite() {
                self.retry_gpu = now + Duration::from_secs(30);
            }
        }
        (m.fps, m.fps_1p_low) = self.etw.sample_fps();
        m
    }
}
