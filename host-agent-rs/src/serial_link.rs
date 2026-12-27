pub mod gallery;
mod session;
use crate::metrics::Metrics;
use monolith_core::{wire, Target};
mod perf;
mod preview;
pub(crate) use perf::DevicePerf;
use std::ptr;
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::Communication::{
    ClearCommError, GetCommState, PurgeComm, SetCommState, SetCommTimeouts, COMMTIMEOUTS, COMSTAT,
    DCB, PURGE_RXCLEAR, PURGE_TXCLEAR,
};
use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, OPEN_EXISTING,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumValueW, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ,
};

// Ownership is thread-affine. The kernel releases it on process death.
struct PortLease(HANDLE);
impl PortLease {
    fn acquire(port: &str) -> Result<Self, String> {
        use windows_sys::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let port = port.trim_start_matches(r"\\.\").to_ascii_uppercase();
        if !port
            .strip_prefix("COM")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err("无效串口".into());
        }
        let name: Vec<u16> = format!(r"Global\CaseSubscreen.Port.{port}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let h = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if h.is_null() {
            return Err(std::io::Error::last_os_error().to_string());
        }
        if matches!(unsafe { WaitForSingleObject(h, 0) }, 0 | 0x80) {
            Ok(Self(h))
        } else {
            unsafe { CloseHandle(h) };
            Err("串口维护中".into())
        }
    }
}
impl Drop for PortLease {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            CloseHandle(self.0);
        }
    }
}
#[derive(Default)]
struct RxLines {
    decoder: wire::Decoder,
    preview: preview::Assembler,
    partial: Vec<u8>,
    queued: std::collections::VecDeque<wire::Event>,
}

impl RxLines {
    fn feed(&mut self, bytes: &[u8]) -> Result<(), String> {
        for &byte in bytes {
            match self.decoder.feed(byte) {
                wire::Incoming::Text => (),
                wire::Incoming::Message(wire::PREVIEW_ROWS, seq, data) => {
                    self.preview.rows(seq, data);
                    continue;
                }
                wire::Incoming::Message(id, _, data) => {
                    if let Some(event) = wire::Event::decode_x5(id, data) {
                        if self.queued.len() >= 128 {
                            return Err("串口消息积压".into());
                        }
                        self.queued.push_back(event);
                    }
                    continue;
                }
                _ => {
                    self.partial.clear();
                    continue;
                }
            }
            match byte {
                b'$' => {
                    self.partial.clear();
                    self.partial.push(byte);
                }
                b'\n' => {
                    if let Ok(line) = std::str::from_utf8(&self.partial) {
                        if let Some(event) = wire::Event::parse_pong(line) {
                            if self.queued.len() >= 128 {
                                return Err("串口消息积压".into());
                            }
                            self.queued.push_back(event);
                        }
                    }
                    self.partial.clear();
                }
                b'\r' => {}
                _ if self.partial.len() < wire::MAX_PAYLOAD => self.partial.push(byte),
                _ => self.partial.clear(),
            }
        }
        Ok(())
    }

    fn take(&mut self, mut predicate: impl FnMut(&wire::Event) -> bool) -> Option<wire::Event> {
        let i = self.queued.iter().position(|ev| predicate(ev))?;
        self.queued.remove(i)
    }
}

pub struct SerialPort {
    rx: std::cell::RefCell<RxLines>,
    sequence: std::cell::Cell<u32>,
    _lease: PortLease,
    handle: HANDLE,
    pub port_name: String,
}

impl SerialPort {
    pub fn open(port_name: &str, read_timeout_ms: u32) -> Result<Self, String> {
        let lease = PortLease::acquire(port_name)?;
        let dev_path = if port_name.starts_with(r"\\.\") {
            port_name.to_string()
        } else {
            format!(r"\\.\{}", port_name)
        };
        let wide: Vec<u16> = dev_path.encode_utf16().chain(std::iter::once(0)).collect();

        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(format!("无法打开串口 {}", port_name));
        }

        unsafe {
            let mut dcb: DCB = std::mem::zeroed();
            dcb.DCBlength = std::mem::size_of::<DCB>() as u32;
            if GetCommState(handle, &mut dcb) == 0 {
                CloseHandle(handle);
                return Err("GetCommState 失败".to_string());
            }

            dcb.BaudRate = 115200;
            dcb.ByteSize = 8;
            dcb.Parity = 0; // NOPARITY
            dcb.StopBits = 0; // ONESTOPBIT
                              // fBinary=1 (bit 0), fDtrControl=1 DTR_CONTROL_ENABLE (bits 4..5), fRtsControl=0 (RTS off)
                              // Keeping RTS=0 prevents accidentally triggering ESP32-P4 auto-reset if UART cable is also connected.
            dcb._bitfield = (1 << 0) | (1 << 4);

            if SetCommState(handle, &dcb) == 0 {
                CloseHandle(handle);
                return Err("SetCommState 失败".to_string());
            }

            let timeouts = COMMTIMEOUTS {
                ReadIntervalTimeout: 30,
                ReadTotalTimeoutMultiplier: 0,
                ReadTotalTimeoutConstant: read_timeout_ms,
                WriteTotalTimeoutMultiplier: 0,
                WriteTotalTimeoutConstant: 500,
            };
            if SetCommTimeouts(handle, &timeouts) == 0 {
                CloseHandle(handle);
                return Err("SetCommTimeouts 失败".to_string());
            }

            PurgeComm(handle, PURGE_RXCLEAR | PURGE_TXCLEAR);
        }

        Ok(Self {
            _lease: lease,
            handle,
            rx: Default::default(),
            sequence: Default::default(),
            port_name: port_name.to_string(),
        })
    }

    pub fn send_command(&self, cmd: &wire::Command) -> Result<(), String> {
        self.write_raw(&cmd.encode_x5(self.next_sequence())?)
    }

    fn next_sequence(&self) -> u32 {
        let seq = self.sequence.get().wrapping_add(1).max(1);
        self.sequence.set(seq);
        seq
    }

    fn write_raw(&self, data: &[u8]) -> Result<(), String> {
        let mut written = 0u32;
        let ok = unsafe {
            WriteFile(
                self.handle,
                data.as_ptr(),
                data.len() as u32,
                &mut written,
                ptr::null_mut(),
            )
        };
        if ok == 0 || written as usize != data.len() {
            return Err("串口写入失败".to_string());
        }
        Ok(())
    }

    fn handshake(&mut self) -> Option<String> {
        if self.write_raw(b"$PING\n").is_err() {
            return None;
        }
        let wire::Event::Pong(line) = self
            .wait_for_event(
                |ev| matches!(ev, wire::Event::Pong(_)),
                "$PONG,",
                Duration::from_millis(250),
            )
            .ok()?
        else {
            return None;
        };
        let fw = parse_pong_firmware(&line)?;
        self.send_command(&wire::Command::Perf).ok()?;
        Some(fw)
    }

    pub fn wait_for_event(
        &self,
        mut predicate: impl FnMut(&wire::Event) -> bool,
        label: &str,
        timeout: Duration,
    ) -> Result<wire::Event, String> {
        let end = Instant::now() + timeout;
        let mut buf = [0u8; 2048];
        let mut rx = self.rx.borrow_mut();
        loop {
            if let Some(event) = rx.take(&mut predicate) {
                return Ok(event);
            }
            if Instant::now() >= end {
                return Err(format!("等待 {label} 超时"));
            }
            let mut count = 0;
            if unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut count,
                    ptr::null_mut(),
                )
            } == 0
            {
                return Err("串口读取失败".into());
            }
            rx.feed(&buf[..count as usize])?;
        }
    }

    fn drain_rx(&self, mut on_event: impl FnMut(wire::Event)) {
        let mut rx = self.rx.borrow_mut();
        while let Some(event) = rx.queued.pop_front() {
            on_event(event);
        }
        let mut stat: COMSTAT = unsafe { std::mem::zeroed() };
        let mut errs = 0u32;
        if unsafe { ClearCommError(self.handle, &mut errs, &mut stat) } == 0 || stat.cbInQue == 0 {
            return;
        }
        let mut remaining = (stat.cbInQue as usize).min(65536);
        let mut buf = [0u8; 2048];
        while remaining > 0 {
            let want = remaining.min(buf.len()) as u32;
            let mut got = 0u32;
            if unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    want,
                    &mut got,
                    ptr::null_mut(),
                )
            } == 0
                || got == 0
            {
                break;
            }
            remaining = remaining.saturating_sub(got as usize);
            if rx.feed(&buf[..got as usize]).is_err() {
                break;
            }
            while let Some(event) = rx.queued.pop_front() {
                on_event(event);
            }
        }
    }
}

impl Drop for SerialPort {
    fn drop(&mut self) {
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Lists active Windows COM ports from `HKLM\HARDWARE\DEVICEMAP\SERIALCOMM`,
/// prioritizing USB CDC ACM devices (`USBSER*`) before motherboard legacy COM ports.
pub fn list_com_ports() -> Vec<(String, bool)> {
    let subkey: Vec<u16> = r"HARDWARE\DEVICEMAP\SERIALCOMM"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut key: HKEY = ptr::null_mut();
    let mut ports = Vec::new();

    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return ports;
        }
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let mut data_buf = [0u16; 64];
            let mut data_bytes = (data_buf.len() * 2) as u32;
            let mut val_type = 0u32;

            let rc = RegEnumValueW(
                key,
                idx,
                name_buf.as_mut_ptr(),
                &mut name_len,
                ptr::null_mut(),
                &mut val_type,
                data_buf.as_mut_ptr() as *mut u8,
                &mut data_bytes,
            );
            if rc != 0 {
                break;
            }
            idx += 1;

            if val_type == REG_SZ && data_bytes >= 2 {
                let dev_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                let wlen = (data_bytes as usize) / 2;
                let port = String::from_utf16_lossy(&data_buf[..wlen])
                    .trim_end_matches('\0')
                    .trim()
                    .to_string();
                if port
                    .strip_prefix("COM")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                {
                    let up = dev_name.to_ascii_uppercase();
                    // Skip Windows Bluetooth SPP virtual ports (opening them blocks kernel for 5~15s)
                    if up.contains("BTHMODEM") {
                        continue;
                    }
                    let is_usb = up.contains("USBSER")
                        || up.contains("SILABSER")
                        || up.contains("CH341")
                        || up.contains("VCP")
                        || up.contains("FTDI");
                    ports.push((port, is_usb));
                }
            }
        }
        RegCloseKey(key);
    }

    ports.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ports
}

use crate::application::{ControlCmd, SharedState};
use crate::metrics::{local_time_cmd, parse_pong_firmware};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

pub type LeaseRequest = mpsc::Sender<mpsc::Sender<()>>;

#[derive(Default)]
struct Outbox {
    sample: Option<(Instant, Metrics)>,
    preferred: u8,
    dim: bool,
    audio_cmd: Option<wire::Command>,
    media_cmd: Option<wire::Command>,
    ai_cmds: [Option<wire::Command>; crate::ai_monitor::FRAME_COUNT],
    art_payload: Option<Option<Arc<[u8]>>>,
    np_bmp_payload: Option<Option<(u16, u16, Arc<[u8]>)>>,
    page: Option<u8>,
    mode: Option<u8>,
    brightness: Option<u8>,
    theme: Option<(u32, u8, u8)>,
    light_theme: Option<bool>,
    rot180: Option<bool>,
    sleep: Option<bool>,
    rescan: bool,
    hotplug: bool,
    gallery_show: Option<u8>,
    gallery: Option<gallery::Request>,
    lease: Option<LeaseRequest>,
}

#[derive(Clone)]
pub struct LinkSender {
    outbox: Arc<Mutex<Outbox>>,
    wake: mpsc::SyncSender<()>,
}

impl LinkSender {
    fn update(&self, f: impl FnOnce(&mut Outbox)) {
        f(&mut self.outbox.lock().unwrap_or_else(|e| e.into_inner()));
        let _ = self.wake.try_send(());
    }
    pub fn publish_audio(&self, cmd: wire::Command) {
        self.update(|o| o.audio_cmd = Some(cmd));
    }
    pub fn publish_media(
        &self,
        cmd: wire::Command,
        assets: Option<(Option<Arc<[u8]>>, Option<(u16, u16, Arc<[u8]>)>)>,
    ) {
        self.update(|o| {
            o.media_cmd = Some(cmd);
            if let Some((art, bmp)) = assets {
                o.art_payload = Some(art);
                o.np_bmp_payload = Some(bmp);
            }
        });
    }
    pub fn publish_ai(&self, cmds: Vec<(usize, wire::Command)>) {
        self.update(|o| {
            for (slot, cmd) in cmds {
                o.ai_cmds[slot] = Some(cmd);
            }
        });
    }
}

pub struct Link {
    outbox: Arc<Mutex<Outbox>>,
    wake: mpsc::SyncSender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Link {
    pub fn start(
        port: Option<String>,
        state: Arc<Mutex<SharedState>>,
        stop: Arc<AtomicBool>,
        cmd_tx: Option<mpsc::Sender<ControlCmd>>,
    ) -> Self {
        let prefs = crate::preferences::AgentPrefs::load();
        let outbox = Arc::new(Mutex::new(Outbox {
            page: Some(prefs.active_face.min(3)),
            mode: Some(prefs.mode.min(4)),
            preferred: prefs.mode.min(4),
            brightness: Some(prefs.brightness),
            theme: Some((prefs.accent_rgb, prefs.cpu_alert_c, prefs.gpu_alert_c)),
            light_theme: Some(prefs.light_theme),
            rot180: Some(prefs.rot180),
            ..Default::default()
        }));
        let (wake, rx) = mpsc::sync_channel(1);
        let shared = outbox.clone();
        let stopping = stop.clone();
        let worker =
            std::thread::spawn(move || run_link(port, state, shared, rx, stopping, cmd_tx));
        Self {
            outbox,
            wake,
            worker: Some(worker),
            stop,
        }
    }

    pub fn sender(&self) -> LinkSender {
        LinkSender {
            outbox: Arc::clone(&self.outbox),
            wake: self.wake.clone(),
        }
    }

    fn update(&self, f: impl FnOnce(&mut Outbox)) {
        f(&mut self.outbox.lock().unwrap_or_else(|e| e.into_inner()));
        let _ = self.wake.try_send(());
    }
    pub fn publish(&self, sampled_at: Instant, sample: Metrics) {
        self.update(|o| o.sample = Some((sampled_at, sample)));
    }
    pub fn set_target(&self, t: monolith_core::Target) {
        self.update(|o| {
            o.mode = Some(t.mode);
            o.page = Some(t.face);
            o.preferred = t.preferred;
            o.dim = t.dim;
        });
    }
    pub fn set_brightness(&self, b: u8) {
        self.update(|o| o.brightness = Some(b));
    }
    pub fn set_theme(&self, rgb: u32, cpu_alert_c: u8, gpu_alert_c: u8) {
        self.update(|o| {
            o.theme = Some((
                rgb & 0x00FF_FFFF,
                cpu_alert_c.clamp(60, 100),
                gpu_alert_c.clamp(60, 100),
            ))
        });
    }
    pub fn set_light_theme(&self, light: bool) {
        self.update(|o| o.light_theme = Some(light));
    }
    pub fn set_rot180(&self, rot180: bool) {
        self.update(|o| o.rot180 = Some(rot180));
    }
    pub fn set_sleep(&self, sleep: bool) {
        self.update(|o| o.sleep = Some(sleep));
    }
    pub fn rescan(&self, force: bool) {
        self.update(|o| {
            o.hotplug = true;
            o.rescan |= force;
        });
    }
    pub fn gallery(&self, req: gallery::Request) {
        self.update(|out| {
            if out.gallery.is_some() || out.lease.is_some() {
                req.reject();
            } else {
                out.gallery = Some(req);
            }
        });
    }
    pub fn show_gallery_slot(&self, slot: u8) {
        self.update(|out| out.gallery_show = Some(slot));
    }
    pub fn lease(&self, req: LeaseRequest) {
        self.update(|o| {
            if o.lease.is_none() {
                o.lease = Some(req);
            }
        });
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(thread) = self.worker.take() {
            let until = Instant::now() + Duration::from_secs(1);
            while !thread.is_finished() && Instant::now() < until {
                unsafe {
                    windows_sys::Win32::System::IO::CancelSynchronousIo(thread.as_raw_handle());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

fn disconnected(
    state: &Mutex<SharedState>,
    commands: &Option<mpsc::Sender<ControlCmd>>,
    session: &mut session::Session,
    failed: bool,
) {
    // Drop even deferred assets immediately. A later port may be a different display.
    session.reset();
    {
        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        st.connected_port = None;
        st.reported = None;
        st.device_perf = None;
        if st.preview.take().is_some() {
            st.preview_revision = st.preview_revision.wrapping_add(1);
        }
        st.gallery_manifest = None;
        st.preview_supported = false;
        st.device_firmware = None;
        if failed {
            st.tx_errors = st.tx_errors.wrapping_add(1);
        }
    }
    if let Some(tx) = commands {
        let _ = tx.send(ControlCmd::Applied(None));
    }
}

fn run_link(
    explicit: Option<String>,
    state: Arc<Mutex<SharedState>>,
    shared: Arc<Mutex<Outbox>>,
    wake: mpsc::Receiver<()>,
    stop: Arc<AtomicBool>,
    cmd_tx: Option<mpsc::Sender<ControlCmd>>,
) {
    let mut port: Option<SerialPort> = None;
    let mut connection = 0u64;
    let mut session = session::Session::default();
    let mut next_preview = Instant::now();
    let mut last_preview = Instant::now();
    let mut fast_poll = Instant::now();
    let mut candidates = Vec::new().into_iter();
    let mut next_probe = Instant::now();
    let mut sent_brightness: Option<u8> = None;
    let mut sent_theme: Option<(u32, u8, u8)> = None;
    let mut sent_names: Option<(Arc<str>, Arc<str>, Arc<str>, Arc<str>)> = None;
    let mut sent_light: Option<bool> = None;
    let mut sent_rot180: Option<bool> = None;
    let mut sent_sleep: Option<bool> = None;
    let mut next_time_sync = Instant::now();
    let mut next_perf = Instant::now();
    let mut last_perf = None::<Instant>;
    let mut latest = None;
    let mut latest_audio: Option<wire::Command> = None;
    let mut latest_media: Option<wire::Command> = None;
    let mut pending_art: Option<Option<Arc<[u8]>>> = None;
    let mut pending_np: Option<Option<(u16, u16, Arc<[u8]>)>> = None;
    while !stop.load(Ordering::Acquire) {
        let (
            mut page,
            mut mode,
            mut brightness,
            theme,
            mut light_theme,
            mut rot180,
            sleep,
            dim,
            mut preferred,
            pending_ai,
            gallery_show,
            gallery,
            lease,
            hotplug,
            reset,
        ) = {
            let mut out = shared.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(sample) = out.sample.take() {
                latest = Some(sample);
            }
            if let Some(af) = out.audio_cmd.take() {
                latest_audio = Some(af);
            }
            if let Some(mf) = out.media_cmd.take() {
                latest_media = Some(mf);
            }
            let ai = if port.is_some()
                && !out.rescan
                && out.lease.is_none()
                && out.sleep != Some(true)
            {
                std::mem::take(&mut out.ai_cmds)
            } else {
                Default::default()
            };
            if let Some(ap) = out.art_payload.take() {
                session.cancel();
                pending_art = Some(ap);
            }
            if let Some(np) = out.np_bmp_payload.take() {
                pending_np = Some(np);
            }
            (
                out.page,
                out.mode,
                out.brightness,
                out.theme,
                out.light_theme,
                out.rot180,
                out.sleep,
                out.dim,
                out.preferred,
                ai,
                out.gallery_show.take(),
                out.gallery.take(),
                out.lease.take(),
                std::mem::take(&mut out.hotplug),
                std::mem::take(&mut out.rescan),
            )
        };
        if reset || lease.is_some() {
            candidates = Vec::new().into_iter();
            next_probe = Instant::now();
            port = None;
            latest = None;
            disconnected(&state, &cmd_tx, &mut session, false);
        }
        if let Some(req) = lease {
            let (release, done) = mpsc::channel();
            if req.send(release).is_ok() {
                while !stop.load(Ordering::Acquire)
                    && matches!(
                        done.recv_timeout(Duration::from_millis(200)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    )
                {}
            }
            candidates = Vec::new().into_iter();
            next_probe = Instant::now();
            continue;
        }
        if hotplug && port.is_none() {
            next_probe = Instant::now();
        }
        if port.is_none() {
            if candidates.len() == 0 && Instant::now() >= next_probe {
                candidates = if let Some(p) = &explicit {
                    vec![p.clone()]
                } else {
                    list_com_ports()
                        .into_iter()
                        .filter(|(_, usb)| *usb)
                        .map(|(p, _)| p)
                        .collect()
                }
                .into_iter();
                next_probe = Instant::now() + Duration::from_secs(10);
            }
            if let Some(p) = candidates.next() {
                if let Ok(mut sp) = SerialPort::open(&p, 40) {
                    if let Some(fw) = sp.handshake() {
                        {
                            let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                            connection = connection.wrapping_add(1);
                            st.connection = connection;
                            st.preview_supported = true;
                            st.gallery_refresh = true;
                            st.connected_port = Some(Arc::from(sp.port_name.as_str()));
                            st.device_firmware = Some(Arc::from(fw.as_str()));
                        }
                        next_perf = Instant::now();
                        last_perf = None;
                        session.reset();
                        // Do not replay an interrupted asset on a different connection.
                        pending_art = None;
                        pending_np = None;
                        latest_media = None;
                        latest_audio = None;
                        port = Some(sp);
                        sent_brightness = None;
                        sent_theme = None;
                        sent_names = None;
                        sent_light = None;
                        sent_rot180 = None;
                        sent_sleep = None;
                        if let Some(tx) = &cmd_tx {
                            let _ = tx.send(ControlCmd::RefreshAi);
                        }
                        next_time_sync = Instant::now();
                    }
                }
                continue;
            }
        }
        if let Some(sp) = &port {
            // Drain any asynchronous STATE / ACT / APPLIED / ASSET_OK updates before writing.
            sp.drain_rx(|event| {
                if let Some(t) = session.reply(&event) {
                    if let Some(tx) = &cmd_tx {
                        let _ = tx.send(ControlCmd::Applied(Some(t)));
                    }
                    return;
                }
                match event {
                    wire::Event::State {
                        face: dp,
                        brightness: dbl,
                        light_theme: dlight,
                        rot180: drot,
                        mode: dmode,
                    } => {
                        session.touch();
                        {
                            let mut out = shared.lock().unwrap_or_else(|e| e.into_inner());
                            out.page = Some(dp.min(3));
                            if let Some(m) = dmode {
                                out.mode = Some(m);
                                preferred = m;
                                out.preferred = m;
                            }
                            out.brightness = Some(dbl);
                            out.light_theme = Some(dlight);
                            out.rot180 = Some(drot);
                        }
                        page = Some(dp.min(3));
                        if let Some(m) = dmode {
                            mode = Some(m);
                        }
                        brightness = Some(dbl);
                        light_theme = Some(dlight);
                        rot180 = Some(drot);
                        sent_brightness = Some(dbl);
                        sent_light = Some(dlight);
                        sent_rot180 = Some(drot);
                        if let Some(tx) = &cmd_tx {
                            let _ = tx.send(ControlCmd::DeviceStateSync {
                                face: dp.min(3),
                                mode: dmode,
                                brightness: dbl,
                                light_theme: dlight,
                                rot180: drot,
                            });
                        }
                    }
                    wire::Event::Perf(fields) => {
                        let sample = DevicePerf::parse(&fields);
                        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                        if st.perf_wanted && sleep != Some(true) {
                            st.device_perf = sample;
                            last_perf = Some(Instant::now());
                        }
                    }
                    wire::Event::Action(act) => {
                        if let Some(tx) = &cmd_tx {
                            let _ = tx.send(ControlCmd::DeviceAction(act));
                        }
                    }
                    _ => {}
                }
            });

            let cur_names = {
                let st = state.lock().unwrap_or_else(|e| e.into_inner());
                (
                    st.cpu_short.clone(),
                    st.cpu_full.clone(),
                    st.gpu_short.clone(),
                    st.gpu_full.clone(),
                )
            };
            let result = (|| {
                let (want, refresh, poll_perf) = {
                    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(pixels) = sp.rx.borrow_mut().preview.take() {
                        if st.preview_wanted {
                            st.preview = Some(pixels);
                            st.preview_revision = st.preview_revision.wrapping_add(1);
                            last_preview = Instant::now();
                        }
                        fast_poll = Instant::now();
                    }
                    if st.preview.is_some()
                        && (sleep == Some(true)
                            || !st.preview_wanted
                            || last_preview.elapsed() > Duration::from_secs(3))
                    {
                        st.preview = None;
                        st.preview_revision = st.preview_revision.wrapping_add(1);
                    }
                    let poll_perf = st.perf_wanted && sleep != Some(true);
                    if !poll_perf || last_perf.is_some_and(|t| t.elapsed() > Duration::from_secs(5))
                    {
                        st.device_perf = None;
                    }
                    if !poll_perf {
                        next_perf = Instant::now();
                    }
                    (
                        st.preview_wanted,
                        sleep != Some(true)
                            && (st.desktop_gallery_refresh
                                || st.gallery_refresh && st.gallery_visible),
                        poll_perf,
                    )
                };
                if let Some(slot) = gallery_show {
                    if sleep != Some(true) {
                        sp.send_command(&wire::Command::GalShow(slot))?;
                    }
                }
                if let Some(req) = gallery {
                    if sleep == Some(true) {
                        req.reject();
                    } else {
                        req.execute(sp, connection, &stop)?;
                        state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .gallery_refresh = true;
                    }
                } else if refresh {
                    let result = gallery::manifest(sp);
                    let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                    st.gallery_manifest = result.ok();
                    st.gallery_refresh = false;
                    st.desktop_gallery_refresh = false;
                } else if poll_perf && !session.sending() && Instant::now() >= next_perf {
                    sp.send_command(&wire::Command::Perf)?;
                    next_perf = Instant::now() + Duration::from_secs(2);
                } else if want
                    && sleep != Some(true)
                    && !session.sending()
                    && Instant::now() >= next_preview
                {
                    let seq = sp.next_sequence();
                    sp.rx.borrow_mut().preview.start(seq);
                    sp.write_raw(&wire::packet(wire::PREVIEW_REQUEST, seq, &[]))?;
                    next_preview = Instant::now() + Duration::from_millis(650);
                    fast_poll = Instant::now() + Duration::from_millis(300);
                }
                let t = Target {
                    mode: mode.unwrap_or_default(),
                    face: page.unwrap_or_default(),
                    preferred,
                    dim,
                };
                let now = Instant::now();
                if let Some(frame) = session.heartbeat(now) {
                    sp.write_raw(&frame)?;
                }
                if let Some(frame) = session.scene(t, now)? {
                    sp.write_raw(&frame)?;
                }
                if brightness != sent_brightness {
                    if let Some(b) = brightness {
                        sp.send_command(&wire::Command::Brightness(b))?;
                    }
                    sent_brightness = brightness;
                }
                if theme != sent_theme {
                    if let Some((rgb, ca, ga)) = theme {
                        sp.send_command(&wire::Command::Theme {
                            accent_rgb: rgb,
                            cpu_alert_c: ca,
                            gpu_alert_c: ga,
                        })?;
                    }
                    sent_theme = theme;
                }
                if sent_names.as_ref() != Some(&cur_names) {
                    sp.send_command(&wire::Command::Nameplates {
                        cpu_short: cur_names.0.to_string(),
                        cpu_full: cur_names.1.to_string(),
                        gpu_short: cur_names.2.to_string(),
                        gpu_full: cur_names.3.to_string(),
                    })?;
                    sent_names = Some(cur_names);
                }
                if light_theme != sent_light {
                    if let Some(l) = light_theme {
                        sp.send_command(&wire::Command::LightTheme(l))?;
                    }
                    sent_light = light_theme;
                }
                if rot180 != sent_rot180 {
                    if let Some(r) = rot180 {
                        sp.send_command(&wire::Command::Rot180(r))?;
                    }
                    sent_rot180 = rot180;
                }
                if sleep != sent_sleep {
                    if sent_sleep == Some(true) && sleep == Some(false) {
                        if let Some(tx) = &cmd_tx {
                            let _ = tx.send(ControlCmd::RefreshAi);
                        }
                    }
                    if let Some(s) = sleep {
                        sp.send_command(&wire::Command::Sleep(s))?;
                    }
                    sent_sleep = sleep;
                }
                if sleep == Some(true) {
                    latest = None;
                    latest_audio = None;
                    latest_media = None;
                    session.cancel();
                    pending_art = None;
                    pending_np = None;
                } else {
                    if Instant::now() >= next_time_sync {
                        sp.send_command(&local_time_cmd())?;
                        next_time_sync = Instant::now() + Duration::from_secs(60);
                    }
                    if let Some((sampled_at, sample)) = latest.take() {
                        sp.write_raw(&session.telemetry(sample))?;
                        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                        st.timings
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .sent
                            .push(sampled_at.elapsed());
                        st.tx_packets = st.tx_packets.wrapping_add(1);
                    }
                    if let Some(mf) = latest_media.take() {
                        sp.send_command(&mf)?;
                    }
                    for cmd in pending_ai.into_iter().flatten() {
                        sp.send_command(&cmd)?;
                    }
                    if let Some(art) = pending_art.take() {
                        if let Some(bytes) = art.filter(|b| (128..=32768).contains(&b.len())) {
                            session.start(0, 0, bytes);
                        } else {
                            sp.send_command(&wire::Command::ArtClear)?;
                        }
                    }
                    if !session.busy() || matches!(pending_np, Some(None)) {
                        if let Some(title) = pending_np.take() {
                            if let Some((w, h, bytes)) =
                                title.filter(|(_, _, b)| (1..=8192).contains(&b.len()))
                            {
                                session.start(w, h, bytes);
                            } else {
                                sp.send_command(&wire::Command::NpClear)?;
                            }
                        }
                    }
                    // Leaving AUD suspends background resends. Re-entry publishes the current track.
                    if mode == Some(1) {
                        session.resume_due(Instant::now());
                    }
                    if let Some(af) = latest_audio.take() {
                        sp.send_command(&af)?;
                    }
                    let active = session.busy();
                    if let Some(chunk) = session.chunk(Instant::now()) {
                        sp.write_raw(&chunk)?;
                    }
                    if active && !session.busy() {
                        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
                        st.tx_errors = st.tx_errors.wrapping_add(1);
                    }
                }
                Ok::<(), String>(())
            })();
            if result.is_err() {
                // Discard stale COM candidates. Re-enumerate after the device
                // settles, then return to the ordinary offline backoff.
                candidates = Vec::new().into_iter();
                next_probe = Instant::now() + Duration::from_millis(750);
                port = None;
                latest = None;
                disconnected(&state, &cmd_tx, &mut session, true);
            }
        }
        // Re-check input and higher priority messages between asset chunks.
        let wait = if port.is_some() && session.sending() {
            Duration::ZERO
        } else if port.is_some() && fast_poll > Instant::now() {
            Duration::from_millis(3)
        } else if port.is_some() {
            Duration::from_millis(40)
        } else {
            next_probe.saturating_duration_since(Instant::now())
        };
        if matches!(
            wake.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_ai_queue_keeps_latest_per_slot() {
        let sender = LinkSender {
            outbox: Arc::new(Mutex::new(Outbox::default())),
            wake: mpsc::sync_channel(1).0,
        };
        let q = wire::Command::AiQuota {
            slot: 0,
            provider: 0,
            rem_pct: 50,
            pace_pct: 40,
            reset_str: "1H".into(),
            label: "5H".into(),
        };
        sender.publish_ai(vec![(1, q.clone())]);
        for n in 0..1000u32 {
            sender.publish_ai(vec![
                (0, wire::Command::Brightness((n % 101) as u8)),
                (13, wire::Command::AiHist(None)),
            ]);
        }
        let queue = sender.outbox.lock().unwrap();
        assert_eq!(queue.ai_cmds.iter().flatten().count(), 3);
        assert_eq!(
            queue.ai_cmds[0],
            Some(wire::Command::Brightness((999u32 % 101) as u8))
        );
        assert_eq!(queue.ai_cmds[1], Some(q));
        assert_eq!(queue.ai_cmds[13], Some(wire::Command::AiHist(None)));
    }

    #[test]
    fn reconnect_requires_new_ack_and_drops_pending_assets() {
        let target = Target::default();
        let state = Mutex::new(SharedState {
            connected_port: Some("COM42".into()),
            reported: Some(target),
            gallery_manifest: Some((5, true)),
            preview_supported: true,
            ..Default::default()
        });
        let (tx, rx) = mpsc::channel();
        let mut session = session::Session::default();
        let now = Instant::now();
        session.scene(target, now).unwrap();
        session.start(0, 0, vec![2; 1024].into());
        disconnected(&state, &Some(tx), &mut session, true);
        assert!(matches!(rx.try_recv(), Ok(ControlCmd::Applied(None))));
        let s = state.lock().unwrap();
        assert_eq!(s.tx_errors, 1);
        assert!(s.connected_port.is_none() && s.reported.is_none() && s.gallery_manifest.is_none());
        assert!(!session.busy());
        assert!(session.scene(target, now).unwrap().is_some());
        assert!(session
            .reply(&wire::Event::Applied { seq: 1, target })
            .is_none());
    }

    #[test]
    fn offline_link_acks_maintenance_and_stops() {
        let state = Arc::new(Mutex::new(SharedState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let link = Link::start(Some("COM999999".into()), state.clone(), stop, None);
        for p in 0..100 {
            link.set_brightness(p);
            link.publish(Instant::now(), Metrics::default());
        }
        let (req, reply) = mpsc::channel();
        link.lease(req);
        let lease = reply.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(state.lock().unwrap().connected_port.is_none());
        link.rescan(true);
        drop(lease);
        let t = Instant::now();
        drop(link);
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}

#[test]
fn rx_preserves_split_replies_and_touch_events() {
    let mut wire = Vec::new();
    wire.extend_from_slice(&wire::packet(
        wire::EVT_GAL_ACK,
        1,
        &[255, 0x00, 0x10, 0x00, 0x00],
    ));
    wire.extend_from_slice(&wire::packet(wire::EVT_ACT, 2, b"\x04TEST"));
    wire.extend_from_slice(b"$PONG,case-subscreen,440x1920,v5.1-7A3F1C,ota_0,B5,X5\r\n");
    wire.extend_from_slice(&wire::packet(
        wire::EVT_GAL_OK,
        3,
        &[255, 1, 0, 0, 0, 255, 3, 0, 0, 0],
    ));
    wire.extend_from_slice(&wire::packet(
        wire::EVT_STATE,
        4,
        &[
            255, 0, 0, 0, 0, 255, 80, 0, 0, 0, 255, 1, 0, 0, 0, 255, 0, 0, 0, 0, 255, 2, 0, 0, 0,
        ],
    ));
    for n in 1..=wire.len() {
        let mut rx = RxLines::default();
        for chunk in wire.chunks(n) {
            rx.feed(chunk).unwrap();
        }
        assert_eq!(
            rx.take(|e| matches!(e, wire::Event::Pong(_))),
            Some(wire::Event::Pong(
                "$PONG,case-subscreen,440x1920,v5.1-7A3F1C,ota_0,B5,X5".into()
            ))
        );
        assert_eq!(
            rx.take(|e| matches!(e, wire::Event::GalAck { .. })),
            Some(wire::Event::GalAck { offset: 4096 })
        );
        assert_eq!(
            rx.take(|e| matches!(e, wire::Event::GalOk { .. })),
            Some(wire::Event::GalOk { slot: 1, count: 3 })
        );
        assert_eq!(rx.take(|_| true), Some(wire::Event::Action("TEST".into())));
        assert_eq!(
            rx.take(|_| true),
            Some(wire::Event::State {
                face: 0,
                brightness: 80,
                light_theme: true,
                rot180: false,
                mode: Some(2),
            })
        );
    }
}
