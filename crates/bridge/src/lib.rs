//! Latest-value channels and bounded display controls for one session. No executable code,
//! paths, titles, credentials, raw audio or USB handles cross this boundary.
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use windows_sys::Win32::{
    Foundation::*,
    System::{Memory::*, SystemInformation::GetTickCount64},
};

mod live;
pub use live::*;
mod display;
pub use display::*;

const TELEMETRY: &str = r"Local\Monolith.v1.telemetry";
const AUDIO: &str = r"Local\Monolith.v1.audio";
const AI: &str = r"Local\Monolith.v1.ai";
const BAR: &str = r"Local\Monolith.v2.bar";

#[repr(C)]
struct Frame<const N: usize> {
    sequence: AtomicU64,
    time: AtomicU64,
    data: [AtomicU64; N],
}
impl<const N: usize> Frame<N> {
    // There is a single producer per topic, enforced by application singletons.
    // Atomic words avoid torn reads even when the writer changes the payload.
    fn publish(&self, data: [u64; N], now: u64) {
        let seq = self.sequence.load(SeqCst) | 1;
        self.sequence.store(seq, SeqCst);
        for (slot, v) in self.data.iter().zip(data) {
            slot.store(v, SeqCst);
        }
        self.time.store(now, SeqCst);
        self.sequence.store(seq.wrapping_add(1), SeqCst);
    }
    fn read(&self, now: u64, ttl: u64) -> Option<[u64; N]> {
        for _ in 0..3 {
            let seq = self.sequence.load(SeqCst);
            if seq == 0 || seq & 1 != 0 {
                continue;
            }
            let stamp = self.time.load(SeqCst);
            let data = std::array::from_fn(|i| self.data[i].load(SeqCst));
            if seq == self.sequence.load(SeqCst) {
                return (now.abs_diff(stamp) <= ttl && stamp <= now.saturating_add(16)).then_some(data);
            }
        }
        None
    }
}

struct Mapping<const N: usize> {
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    handle: HANDLE,
}
impl<const N: usize> Mapping<N> {
    fn open(name: &str, write: bool) -> Option<Self> {
        #[cfg(test)]
        let name = format!(r"{name}.test-{}", std::env::var("MONOLITH_TEST_PARENT").unwrap_or_else(|_| std::process::id().to_string()));
        let name: Vec<_> = name.encode_utf16().chain([0]).collect();
        let len = size_of::<Frame<N>>();
        unsafe {
            let handle =
                if write { CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, 0, len as u32, name.as_ptr()) } else { OpenFileMappingW(FILE_MAP_READ, 0, name.as_ptr()) };
            if handle.is_null() {
                return None;
            }
            let view = MapViewOfFile(handle, if write { FILE_MAP_WRITE } else { FILE_MAP_READ }, 0, 0, len);
            if view.Value.is_null() {
                CloseHandle(handle);
                return None;
            }
            Some(Self { view, handle })
        }
    }
    fn frame(&self) -> &Frame<N> {
        // The view is page aligned, at least size_of::<Frame<N>>() bytes, and
        // backed solely by integer atomics. Drop owns the matching unmap.
        unsafe { &*self.view.Value.cast::<Frame<N>>() }
    }
    fn write(&self, data: [u64; N]) {
        self.frame().publish(data, unsafe { GetTickCount64() });
    }
    fn latest(name: &str, ttl: u64) -> Option<[u64; N]> {
        Self::open(name, false)?.frame().read(unsafe { GetTickCount64() }, ttl)
    }
}
impl<const N: usize> Drop for Mapping<N> {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
            CloseHandle(self.handle);
        }
    }
}

pub struct BarLease {
    map: Mapping<2>,
}
impl BarLease {
    pub fn claim() -> Option<Self> {
        let lease = Self { map: Mapping::open(BAR, true)? };
        lease.publish(None);
        Some(lease)
    }
    pub fn active() -> bool {
        Mapping::<2>::open(BAR, false).is_some()
    }
    fn owner() -> Option<u32> {
        let [pid, _] = Mapping::latest(BAR, u64::MAX)?;
        pid.try_into().ok().filter(|pid| *pid != 0)
    }
    /// Only the single-session case is unambiguous. Never send player names or tracks.
    pub fn publish(&self, playing: Option<bool>) {
        self.map.write([std::process::id().into(), playing.map_or(0, |on| 1 + u64::from(on))]);
    }
    pub fn playing() -> Option<bool> {
        match Mapping::<2>::latest(BAR, 4500)?[1] {
            1 => Some(false),
            2 => Some(true),
            _ => None,
        }
    }
}

/// Field order matches the device B5 telemetry vector. Only fresh readings count.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hardware {
    pub cpu: Option<f32>,
    pub cpu_temp: Option<f32>,
    pub cpu_watts: Option<f32>,
    pub gpu: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub gpu_watts: Option<f32>,
    pub vram: Option<(f32, f32)>,
    pub ram: Option<(f32, f32)>,
    pub fps: Option<f32>,
    pub low: Option<f32>,
}
pub struct HardwareFeed(Mapping<15>);
impl HardwareFeed {
    pub fn start() -> Option<Self> {
        Mapping::open(TELEMETRY, true).map(Self)
    }
    pub fn publish(&self, fresh: u16, fields: [f32; 14]) {
        let mut data = [0; 15];
        data[0] = fresh.into();
        for (slot, v) in data[1..].iter_mut().zip(fields) {
            *slot = v.to_bits().into();
        }
        self.0.write(data);
    }
}
impl Hardware {
    pub fn latest() -> Option<Self> {
        Self::decode(Mapping::latest(TELEMETRY, 3500)?)
    }
    fn decode(data: [u64; 15]) -> Option<Self> {
        let valid = data[0];
        if valid == 0 {
            return None;
        }
        let get = |i: usize, max: f32| {
            let v = f32::from_bits(data[i + 1] as u32);
            (valid & (1 << i) != 0 && (0.0..=max).contains(&v)).then_some(v)
        };
        let pair = |i: usize| {
            let (used, total) = (get(i, 65536.)?, get(i + 1, 65536.)?);
            (total > 0. && used <= total).then_some((used, total))
        };
        Some(Self {
            cpu: get(0, 100.),
            cpu_temp: get(1, 160.),
            cpu_watts: get(3, 3000.),
            gpu: get(4, 100.),
            gpu_temp: get(5, 160.),
            gpu_watts: get(7, 3000.),
            vram: pair(8),
            ram: pair(10),
            fps: get(12, 10000.),
            low: get(13, 10000.),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub active: u8,
    pub seconds: u32,
    pub attention: bool,
    pub tokens: Option<u64>,
}
pub struct ActivityFeed(Mapping<4>);
impl ActivityFeed {
    pub fn start() -> Option<Self> {
        Mapping::open(AI, true).map(Self)
    }
    pub fn publish(&self, a: Activity) {
        self.0.write([a.active.into(), a.seconds.into(), a.attention.into(), a.tokens.unwrap_or(u64::MAX)]);
    }
}
impl Activity {
    pub fn latest() -> Option<Self> {
        let [active, seconds, attention, tokens] = Mapping::latest(AI, 4000)?;
        Some(Self { active: active.try_into().ok()?, seconds: seconds.try_into().ok()?, attention: attention == 1, tokens: (tokens != u64::MAX).then_some(tokens) })
    }
}

pub struct Spectrum(Mapping<1>);
impl Spectrum {
    pub fn start() -> Option<Self> {
        Mapping::open(AUDIO, true).map(Self)
    }
    pub fn publish(&self, bands: &[u8; 32]) {
        let mut peaks = [0u8; 8];
        for (i, b) in bands.iter().enumerate() {
            let slot = &mut peaks[i * 5 / 32];
            *slot = (*slot).max((*b).min(35));
        }
        self.0.write([u64::from_le_bytes(peaks)]);
    }
    pub fn connect() -> Option<Self> {
        Mapping::open(AUDIO, false).map(Self)
    }
    pub fn levels(&self) -> Option<[f32; 5]> {
        let [packed] = self.0.frame().read(unsafe { GetTickCount64() }, 200)?;
        Some(std::array::from_fn(|i| packed.to_le_bytes()[i].min(35) as f32 / 35.))
    }
}

/// Reuse the Agent's existing Studio activation message. No process launch,
/// command parameters, elevation or device operation is involved.
pub const TRAY_CLASS: &str = "CaseSubscreenTrayWnd";
fn tray_class() -> Vec<u16> {
    #[cfg(test)]
    let class = format!("MonolithTrayTest-{}", std::env::var("MONOLITH_TEST_PARENT").unwrap_or_else(|_| std::process::id().to_string()));
    #[cfg(not(test))]
    let class = TRAY_CLASS;
    class.encode_utf16().chain([0]).collect()
}

pub fn studio_message() -> u32 {
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(windows_sys::w!("CaseSubscreenOpenStudio")) }
}
pub fn agent_running() -> bool {
    let class = tray_class();
    unsafe { !windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW(class.as_ptr(), std::ptr::null()).is_null() }
}
pub fn open_studio() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let class = tray_class();
    unsafe {
        let window = FindWindowW(class.as_ptr(), std::ptr::null());
        let mut pid = 0;
        if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 || pid == 0 {
            return false;
        }
        let msg = studio_message();
        if msg == 0 {
            return false;
        }
        AllowSetForegroundWindow(pid);
        PostMessageW(window, msg, 0, 0) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_future_unpublished_and_partial_frames_are_rejected() {
        let f = Frame::<1> { sequence: 0.into(), time: 0.into(), data: [0.into()] };
        assert!(f.read(0, 50).is_none());
        f.publish([17], 200);
        assert_eq!(f.read(250, 50), Some([17]));
        assert_eq!(f.read(251, 50), None);
        assert_eq!(f.read(100, 500), None);
        f.sequence.store(3, SeqCst);
        assert_eq!(f.read(201, 50), None);
    }

    #[test]
    fn validates_each_reading_independently() {
        let mut data = [0; 15];
        data[0] = 0x3fff;
        for (i, v) in [65., f32::NAN, 0., 45., 101., -3., 0., 80., 4., 3., 8., 32., 120., 60.].into_iter().enumerate() {
            data[i + 1] = v.to_bits().into();
        }
        data[0] &= !(1 << 13);
        let h = Hardware::decode(data).unwrap();
        assert_eq!((h.cpu, h.cpu_temp, h.gpu, h.gpu_temp, h.vram), (Some(65.), None, None, None, None));
        assert_eq!((h.ram, h.fps, h.low), (Some((8., 32.)), Some(120.), None));
        assert_eq!(Hardware::decode([0; 15]), None);
    }

    #[test]
    fn two_processes_share_only_live_readings() {
        let activity = Activity { active: 2, seconds: 123, attention: true, tokens: Some(123456789) };
        if std::env::var_os("MONOLITH_TEST_PARENT").is_some() {
            assert_eq!(Hardware::latest().unwrap().cpu, Some(42.));
            assert_eq!(Activity::latest(), Some(activity));
            assert!(BarLease::active());
            assert_eq!(BarLease::playing(), Some(true));
            assert_eq!(BarLease::owner(), std::env::var("MONOLITH_TEST_PARENT").unwrap().parse().ok());
            return;
        }
        assert!(!BarLease::active());
        {
            let lease = BarLease::claim().unwrap();
            assert_eq!(BarLease::playing(), None);
            lease.publish(Some(false));
            assert_eq!(BarLease::playing(), Some(false));
            lease.publish(Some(true));
            let hw = HardwareFeed::start().unwrap();
            hw.publish(1, [42.; 14]);
            let ai = ActivityFeed::start().unwrap();
            ai.publish(activity);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::two_processes_share_only_live_readings"])
                .env("MONOLITH_TEST_PARENT", std::process::id().to_string())
                .status()
                .unwrap();
            assert!(status.success());
            hw.publish(0, [42.; 14]);
            assert_eq!(Hardware::latest(), None);
        }
        assert_eq!(Hardware::latest(), None);
        assert_eq!(Activity::latest(), None);
        assert!(!BarLease::active());
    }

    #[test]
    fn fft_handoff_expires_even_with_a_reader_still_connected() {
        let feed = Spectrum::start().unwrap();
        let reader = Spectrum::connect().unwrap();
        let mut b = [0; 32];
        b[31] = 35;
        feed.publish(&b);
        assert_eq!(reader.levels(), Some([0., 0., 0., 0., 1.]));
        drop(feed);
        std::thread::sleep(std::time::Duration::from_millis(240));
        assert_eq!(reader.levels(), None);
        let feed = Spectrum::start().unwrap();
        feed.publish(&[35; 32]);
        assert_eq!(reader.levels(), Some([1.; 5]));
    }
}
