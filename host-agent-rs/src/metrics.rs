use monolith_core::wire;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Metrics {
    pub valid: u16,
    /// Subset eligible for scene decisions, excluding held samples.
    pub fresh: u16,
    pub cpu_usage: f32,
    pub cpu_temp: f32,
    pub cpu_clock_mhz: f32,
    pub cpu_power_w: f32,
    pub gpu_usage: f32,
    pub gpu_temp: f32,
    pub gpu_clock_mhz: f32,
    pub gpu_power_w: f32,
    pub vram_used_gb: f32,
    pub vram_total_gb: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub fps: f32,
    pub fps_1p_low: f32,
}

pub const CPU_USAGE: u16 = 1 << 0;
pub const CPU_TEMP: u16 = 1 << 1;
pub const CPU_CLOCK_MHZ: u16 = 1 << 2;
pub const CPU_POWER_W: u16 = 1 << 3;
pub const GPU_USAGE: u16 = 1 << 4;
pub const GPU_TEMP: u16 = 1 << 5;
pub const GPU_CLOCK_MHZ: u16 = 1 << 6;
pub const GPU_POWER_W: u16 = 1 << 7;
pub const VRAM_USED_GB: u16 = 1 << 8;
pub const VRAM_TOTAL_GB: u16 = 1 << 9;
pub const RAM_USED_GB: u16 = 1 << 10;
pub const RAM_TOTAL_GB: u16 = 1 << 11;
pub const FPS: u16 = 1 << 12;
pub const FPS_1P_LOW: u16 = 1 << 13;

pub struct Reading(Option<f32>);

impl std::fmt::Display for Reading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(v) => std::fmt::Display::fmt(&v, f),
            None => f.write_str("--"),
        }
    }
}

impl Metrics {
    pub fn reading(&self, mask: u16, value: f32) -> Reading {
        Reading((self.valid & mask == mask && value.is_finite()).then_some(value))
    }

    pub fn total_power(&self) -> Reading {
        self.reading(
            CPU_POWER_W | GPU_POWER_W,
            self.cpu_power_w + self.gpu_power_w,
        )
    }

    pub fn to_wire(self) -> wire::Telemetry {
        wire::Telemetry {
            valid: self.valid & 0x3fff,
            cpu_usage: self.cpu_usage,
            cpu_temp: self.cpu_temp,
            cpu_clock_mhz: self.cpu_clock_mhz,
            cpu_power_w: self.cpu_power_w,
            gpu_usage: self.gpu_usage,
            gpu_temp: self.gpu_temp,
            gpu_clock_mhz: self.gpu_clock_mhz,
            gpu_power_w: self.gpu_power_w,
            vram_used_gb: self.vram_used_gb,
            vram_total_gb: self.vram_total_gb,
            ram_used_gb: self.ram_used_gb,
            ram_total_gb: self.ram_total_gb,
            fps: self.fps,
            fps_1p_low: self.fps_1p_low,
        }
    }

    /// Human-readable B5 diagnostic summary for `--dry-run` and Studio `03 MONITOR`.
    pub fn summary(&self) -> String {
        format!(
            "B5[0x{:04X}] CPU {:.1}% {:.1}°C {:.0}MHz {:.1}W | GPU {:.1}% {:.1}°C {:.0}MHz {:.1}W | VRAM {:.1}/{:.0}G | RAM {:.1}/{:.0}G | FPS {:.0}/{:.0}",
            self.valid & 0x3fff,
            self.reading(CPU_USAGE, self.cpu_usage),
            self.reading(CPU_TEMP, self.cpu_temp),
            self.reading(CPU_CLOCK_MHZ, self.cpu_clock_mhz),
            self.reading(CPU_POWER_W, self.cpu_power_w),
            self.reading(GPU_USAGE, self.gpu_usage),
            self.reading(GPU_TEMP, self.gpu_temp),
            self.reading(GPU_CLOCK_MHZ, self.gpu_clock_mhz),
            self.reading(GPU_POWER_W, self.gpu_power_w),
            self.reading(VRAM_USED_GB, self.vram_used_gb),
            self.reading(VRAM_TOTAL_GB, self.vram_total_gb),
            self.reading(RAM_USED_GB, self.ram_used_gb),
            self.reading(RAM_TOTAL_GB, self.ram_total_gb),
            self.reading(FPS, self.fps),
            self.reading(FPS_1P_LOW, self.fps_1p_low),
        )
    }

    pub fn fields(self) -> [f32; 14] {
        [
            self.cpu_usage,
            self.cpu_temp,
            self.cpu_clock_mhz,
            self.cpu_power_w,
            self.gpu_usage,
            self.gpu_temp,
            self.gpu_clock_mhz,
            self.gpu_power_w,
            self.vram_used_gb,
            self.vram_total_gb,
            self.ram_used_gb,
            self.ram_total_gb,
            self.fps,
            self.fps_1p_low,
        ]
    }

    pub fn from_fields(v: [f32; 14]) -> Self {
        Self {
            valid: 0,
            fresh: 0,
            cpu_usage: v[0],
            cpu_temp: v[1],
            cpu_clock_mhz: v[2],
            cpu_power_w: v[3],
            gpu_usage: v[4],
            gpu_temp: v[5],
            gpu_clock_mhz: v[6],
            gpu_power_w: v[7],
            vram_used_gb: v[8],
            vram_total_gb: v[9],
            ram_used_gb: v[10],
            ram_total_gb: v[11],
            fps: v[12],
            fps_1p_low: v[13],
        }
    }

    pub fn missing() -> Self {
        Self {
            valid: 0,
            fresh: 0,
            cpu_usage: f32::NAN,
            cpu_temp: f32::NAN,
            cpu_clock_mhz: f32::NAN,
            cpu_power_w: f32::NAN,
            gpu_usage: f32::NAN,
            gpu_temp: f32::NAN,
            gpu_clock_mhz: f32::NAN,
            gpu_power_w: f32::NAN,
            vram_used_gb: f32::NAN,
            vram_total_gb: f32::NAN,
            ram_used_gb: f32::NAN,
            ram_total_gb: f32::NAN,
            fps: f32::NAN,
            fps_1p_low: f32::NAN,
        }
    }

    pub fn demo(t: f32) -> Self {
        let w1 = (t * 0.55).sin();
        let w2 = (t * 1.30).sin();
        let w3 = (t * 0.35).cos();
        let fps = (148.0 + 24.0 * w2).max(60.0);
        Self {
            valid: u16::MAX,
            fresh: u16::MAX,
            cpu_usage: (42.0 + 18.0 * w1 + 5.0 * w2).clamp(5.0, 98.0),
            cpu_temp: 56.0 + 9.0 * w1,
            cpu_clock_mhz: 4950.0 + 350.0 * w1,
            cpu_power_w: 58.0 + 26.0 * w1,
            gpu_usage: (76.0 + 14.0 * w3).clamp(10.0, 99.0),
            gpu_temp: 64.0 + 7.0 * w3,
            gpu_clock_mhz: 2560.0 + 140.0 * w3,
            gpu_power_w: 215.0 + 45.0 * w3,
            vram_used_gb: 10.4 + 1.1 * w3,
            vram_total_gb: 16.0,
            ram_used_gb: 16.8 + 0.9 * w1,
            ram_total_gb: 32.0,
            fps,
            fps_1p_low: fps * 0.82,
        }
    }
}

/// Per-field last successful sensor read.
pub struct SensorCache {
    values: Metrics,
    good: [Option<std::time::Instant>; 14],
}

impl SensorCache {
    pub fn new() -> Self {
        Self {
            values: Metrics::default(),
            good: [None; 14],
        }
    }

    #[cfg(test)]
    pub fn update(&mut self, sample: Metrics, now: std::time::Instant) -> Metrics {
        self.update_at(sample, now, now)
    }

    pub fn update_at(
        &mut self,
        sample: Metrics,
        now: std::time::Instant,
        device_at: std::time::Instant,
    ) -> Metrics {
        let mut mask = 0;
        self.values.fresh = 0;
        let fields = [
            (&mut self.values.cpu_usage, sample.cpu_usage),
            (&mut self.values.cpu_temp, sample.cpu_temp),
            (&mut self.values.cpu_clock_mhz, sample.cpu_clock_mhz),
            (&mut self.values.cpu_power_w, sample.cpu_power_w),
            (&mut self.values.gpu_usage, sample.gpu_usage),
            (&mut self.values.gpu_temp, sample.gpu_temp),
            (&mut self.values.gpu_clock_mhz, sample.gpu_clock_mhz),
            (&mut self.values.gpu_power_w, sample.gpu_power_w),
            (&mut self.values.vram_used_gb, sample.vram_used_gb),
            (&mut self.values.vram_total_gb, sample.vram_total_gb),
            (&mut self.values.ram_used_gb, sample.ram_used_gb),
            (&mut self.values.ram_total_gb, sample.ram_total_gb),
            (&mut self.values.fps, sample.fps),
            (&mut self.values.fps_1p_low, sample.fps_1p_low),
        ];
        for (i, (stored, value)) in fields.into_iter().enumerate() {
            if value.is_finite() && value >= 0.0 {
                *stored = value;
                self.good[i] = Some(if matches!(i, 0 | 10 | 11) {
                    now
                } else {
                    device_at
                });
            }
            if self.good[i].is_some_and(|t| {
                now.saturating_duration_since(t) <= std::time::Duration::from_millis(1500)
            }) {
                self.values.fresh |= 1 << i;
            }
            if self.good[i].is_some_and(|t| now.saturating_duration_since(t).as_secs_f32() <= 6.0) {
                mask |= 1 << i;
            } else {
                *stored = 0.0;
            }
        }
        self.values.valid = mask;
        self.values
    }

    pub fn invalidate_gpu(&mut self) {
        self.good[4..10].fill(None);
    }
}

pub fn local_time_cmd() -> wire::Command {
    unsafe {
        let mut st: windows_sys::Win32::Foundation::SYSTEMTIME = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        wire::Command::Time {
            year: st.wYear,
            mon: st.wMonth as u8,
            day: st.wDay as u8,
            hour: st.wHour as u8,
            min: st.wMinute as u8,
            sec: st.wSecond as u8,
            wday: (st.wDayOfWeek % 7) as u8,
        }
    }
}

/// Parses `$PONG,case-subscreen,440x1920,v5.1-XXXXXX,ota_1,B5,X5` into `"v5.1-XXXXXX · ota_1"`.
pub fn parse_pong_firmware(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("$PONG,case-subscreen,")?;
    let mut parts = rest.split(',');
    let _res = parts.next();
    let ver = parts.next().map(str::trim).filter(|s| !s.is_empty())?;
    let slot = parts.next().map(str::trim).filter(|s| !s.is_empty());
    let caps: Vec<&str> = parts.map(str::trim).collect();
    if !caps.contains(&"B5") || !caps.contains(&"X5") {
        return None;
    }
    match slot {
        Some(s) => Some(format!("{ver} · {s}")),
        None => Some(ver.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_and_genuine_zero_are_distinct() {
        let now = std::time::Instant::now();
        let mut cache = SensorCache::new();
        let mut reading = Metrics::missing();
        reading.gpu_temp = 0.0;
        assert_ne!(cache.update(reading, now).valid & GPU_TEMP, 0);
        assert_ne!(
            cache
                .update(Metrics::missing(), now + std::time::Duration::from_secs(2))
                .valid
                & GPU_TEMP,
            0
        );
        assert_eq!(
            cache
                .update(Metrics::missing(), now + std::time::Duration::from_secs(7))
                .valid
                & GPU_TEMP,
            0
        );
    }

    #[test]
    fn pong_requires_b5_and_x5_capabilities() {
        assert_eq!(
            parse_pong_firmware("$PONG,case-subscreen,440x1920,v5.1-7A3F1C,ota_0,B5,X5").as_deref(),
            Some("v5.1-7A3F1C · ota_0")
        );
        assert_eq!(
            parse_pong_firmware("$PONG,case-subscreen,440x1920,v4.0,ota_1,M2"),
            None
        );
        assert_eq!(
            parse_pong_firmware("$PONG,other,440x1920,v5.1,ota_0,B5,X5"),
            None
        );
    }
}

/// Short bounded window; sorting is paid only by the diagnostics view.
#[derive(Clone)]
pub struct Latency {
    us: [u32; 64],
    count: usize,
    next: usize,
}

impl Default for Latency {
    fn default() -> Self {
        Self {
            us: [0; 64],
            count: 0,
            next: 0,
        }
    }
}

impl Latency {
    pub fn push(&mut self, elapsed: std::time::Duration) {
        self.us[self.next] = elapsed.as_micros().min(u32::MAX as u128) as u32;
        self.next = (self.next + 1) % self.us.len();
        self.count = (self.count + 1).min(self.us.len());
    }

    pub fn summary(&self) -> String {
        if self.count == 0 {
            return "-- (0)".into();
        }
        let [a, b, c] = self.percentiles();
        format!("{a:.1}/{b:.1}/{c:.1} ({})", self.count)
    }

    pub fn percentiles(&self) -> [f32; 3] {
        if self.count == 0 {
            return [0.0; 3];
        }
        let mut sorted = self.us;
        sorted[..self.count].sort_unstable();
        [50, 95, 99].map(|p| sorted[(self.count * p).div_ceil(100) - 1] as f32 / 1000.0)
    }
}

#[derive(Default)]
pub struct Timings {
    pub collection: Latency,
    pub painted: Latency,
    pub sent: Latency,
}
