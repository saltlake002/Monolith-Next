//! Opt-in aggregate timings. Never log window titles, content, coordinates or input.
use super::{file, Tick};
use smooth_compose::Gfx;
use std::{
    fs::File,
    io::Write,
    time::{Duration, Instant},
};

pub(crate) struct Profile {
    out: File,
    start: Instant,
    last: Instant,
    turns: u64,
    timers: u64,
    edges: u64,
    pub(super) refreshes: u64,
    settle_us: u128,
    pub(crate) capture_us: u128,
}
impl Profile {
    pub(super) fn open() -> Option<Self> {
        if std::env::var_os("MONOLITH_PROFILE")?.as_os_str() != "1" {
            return None;
        }
        let mut out = File::create(file("desktop-performance.csv")).ok()?;
        writeln!(
            out,
            "elapsed_ms,loop_turns,timers,edge_checks,view_refreshes,settle_us,glass_requests,unchanged,rendered,gpu_frames,glass_worker_us,reserved_bytes,failures,last_capture_us,game,invisible"
        )
        .ok()?;
        let now = Instant::now();
        Some(Self { out, start: now, last: now, turns: 0, timers: 0, edges: 0, refreshes: 0, settle_us: 0, capture_us: 0 })
    }
    pub(super) fn timer(&mut self, t: Tick) {
        self.timers += 1;
        self.edges += u64::from(t == Tick::IslandEdge);
    }
    pub(super) fn settled(&mut self, start: Instant, gfx: &Gfx, game: bool, hidden: bool) {
        self.turns += 1;
        self.settle_us += start.elapsed().as_micros();
        if self.last.elapsed() < Duration::from_secs(1) || self.start.elapsed() > Duration::from_secs(600) {
            return;
        }
        self.last = Instant::now();
        let s = gfx.optics_stats().unwrap_or_default();
        let _ = writeln!(
            self.out,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            self.start.elapsed().as_millis(),
            self.turns,
            self.timers,
            self.edges,
            self.refreshes,
            self.settle_us,
            s.submitted,
            s.unchanged,
            s.rendered,
            s.gpu_frames,
            s.worker_micros,
            s.reserved_bytes,
            s.failed,
            self.capture_us,
            game,
            hidden
        );
    }
}
