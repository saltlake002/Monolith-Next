//! Windows media sessions run in a disposable process. Native heap failures cannot
//! unwind through Rust. The desktop owns both anonymous pipes and the child lifetime.
use crate::jobs::{Link, Msg};
use smooth_platform::{
    image::Pixels,
    media::{self, Cmd, Track},
    util,
};
use std::{
    io::{self, BufReader, BufWriter, Read, Write},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{channel, Receiver, RecvTimeoutError, Sender},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

const MAX_HEADER: usize = 64 * 1024;
type Cover = Option<Arc<Pixels>>;
type Metadata = (String, String, String, bool, f64, f64, bool, bool, usize, Option<(u32, u32)>);

// Header length zero means silence. A 0x0 cover reuses the previous bitmap;
// position updates and play/pause never transfer a second copy of the artwork.
fn publish(out: &mut impl Write, track: Option<Track>, prev: &mut Cover) -> io::Result<()> {
    let Some(t) = track else {
        *prev = None;
        out.write_all(&0u32.to_le_bytes())?;
        return out.flush();
    };
    let dims = t.cover.as_ref().map(|p| if prev.as_ref().is_some_and(|old| Arc::ptr_eq(old, p)) { (0, 0) } else { (p.w, p.h) });
    let header = serde_json::to_vec(&(&t.app, &t.title, &t.artist, t.playing, t.now(), t.duration, t.can_next, t.can_prev, t.sources, dims))?;
    if header.len() > MAX_HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    out.write_all(&(header.len() as u32).to_le_bytes())?;
    out.write_all(&header)?;
    if let Some(p) = &t.cover {
        if dims != Some((0, 0)) {
            out.write_all(&p.bgra)?;
        }
    }
    *prev = t.cover;
    out.flush()
}

fn receive(input: &mut impl Read, prev: &mut Cover) -> io::Result<Option<Track>> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let size = u32::from_le_bytes(len) as usize;
    if size == 0 {
        *prev = None;
        return Ok(None);
    }
    if size > MAX_HEADER {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut header = vec![0; size];
    input.read_exact(&mut header)?;
    let (app, title, artist, playing, position, duration, can_next, can_prev, sources, dims): Metadata = serde_json::from_slice(&header)?;
    match dims {
        None => *prev = None,
        Some((0, 0)) if prev.is_some() => {}
        Some((w @ 1..=400, h @ 1..=400)) => {
            let mut bgra = vec![0; (w * h * 4) as usize];
            input.read_exact(&mut bgra)?;
            *prev = Some(Arc::new(Pixels { w, h, bgra }));
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    }
    Ok(Some(Track { app, title, artist, playing, position, duration, can_next, can_prev, sources, at: Instant::now(), cover: prev.clone() }))
}

pub fn run() {
    let (tx, rx) = channel();
    let control = tx.clone();
    // EOF also covers an abrupt exit of the desktop. Bound shutdown even
    // when an out-of-process media provider never completes a WinRT call.
    std::thread::spawn(move || {
        let mut code = [0u8];
        while io::stdin().read_exact(&mut code).is_ok() {
            let cmd = match code[0] {
                1 => Cmd::Toggle,
                2 => Cmd::Next,
                3 => Cmd::Prev,
                _ => break,
            };
            if control.send(cmd).is_err() {
                return;
            }
        }
        let _ = control.send(Cmd::Stop);
        std::thread::sleep(Duration::from_secs(2));
        std::process::exit(0);
    });
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return;
    }
    let mut out = BufWriter::new(io::stdout().lock());
    let mut cover = None;
    media::watch(tx, rx, |track| publish(&mut out, track, &mut cover).is_ok());
    unsafe { RoUninitialize() };
}

enum Event {
    Action(u8),
    Stop,
    Closed,
}
pub struct Service {
    pub id: u64,
    tx: Sender<Event>,
}
impl Service {
    pub fn start(link: &Link) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = channel();
        let done = tx.clone();
        let link = link.clone();
        util::thread("media-host", move || {
            let mut failures = 0;
            loop {
                let start = Instant::now();
                if session(&link, id, &rx, &done).unwrap_or(false) {
                    break;
                }
                link.send(Msg::Track(id, None));
                if start.elapsed() >= Duration::from_secs(60) {
                    failures = 0;
                }
                let wait = Duration::from_secs((1u64 << failures).min(60));
                failures = (failures + 1).min(6);
                // Never replay a command against a newly selected player.
                let deadline = Instant::now() + wait;
                loop {
                    match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                        Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                        Err(RecvTimeoutError::Timeout) => break,
                        _ => {}
                    }
                }
            }
        });
        Self { id, tx }
    }
    pub fn send(&self, cmd: Cmd) {
        let code = match cmd {
            Cmd::Toggle => 1,
            Cmd::Next => 2,
            Cmd::Prev => 3,
            _ => return,
        };
        let _ = self.tx.send(Event::Action(code));
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.tx.send(Event::Stop);
    }
}

fn session(link: &Link, id: u64, rx: &Receiver<Event>, done: &Sender<Event>) -> io::Result<bool> {
    let mut child = Command::new(std::env::current_exe()?)
        .arg("--media-worker")
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut control = child.stdin.take().unwrap();
    let mut input = BufReader::new(child.stdout.take().unwrap());
    let (link, done) = (link.clone(), done.clone());
    if !util::thread("media-stream", move || {
        let mut prev = None;
        while let Ok(track) = receive(&mut input, &mut prev) {
            link.send(Msg::Track(id, track));
        }
        let _ = done.send(Event::Closed);
    }) {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(false);
    }
    let stop = loop {
        match rx.recv() {
            Ok(Event::Action(code)) => {
                let _ = control.write_all(&[code]);
            }
            Ok(Event::Closed) => break false,
            _ => break true,
        }
    };
    drop(control);
    if !stop {
        let _ = child.kill();
    }
    let _ = child.wait();
    Ok(stop)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn artwork_is_sent_once_then_cleared_on_disconnect() {
        let track = Track {
            app: "Test".into(),
            title: "夜".into(),
            artist: String::new(),
            cover: Some(Arc::new(Pixels { w: 32, h: 32, bgra: vec![255; 4096] })),
            playing: false,
            position: 2.,
            duration: 5.,
            at: Instant::now(),
            can_next: true,
            can_prev: false,
            sources: 1,
        };
        let mut data = vec![];
        let mut prev = None;
        publish(&mut data, Some(track.clone()), &mut prev).unwrap();
        let first = data.len();
        publish(&mut data, Some(track), &mut prev).unwrap();
        assert!(data.len() - first < 512);
        publish(&mut data, None, &mut prev).unwrap();
        let mut stream = &data[..];
        let a = receive(&mut stream, &mut prev).unwrap().unwrap();
        let b = receive(&mut stream, &mut prev).unwrap().unwrap();
        assert_eq!(a, b);
        assert!(receive(&mut stream, &mut prev).unwrap().is_none() && prev.is_none());
    }
    #[test]
    fn reject_oversized_and_truncated_media_frames() {
        for mut bad in [&u32::MAX.to_le_bytes()[..], &[2, 0, 0, 0, 1][..]] {
            assert!(receive(&mut bad, &mut None).is_err());
        }
    }
}
