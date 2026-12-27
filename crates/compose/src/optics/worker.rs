//! One renderer for the desktop. Only immutable geometry, BGRA buffers and handles
//! to composition swap chains cross threads. The queue lock never covers GDI, rendering, uploads or wakeups.
use super::{Recipe, Renderer, View};
use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    thread,
    time::Instant,
};

pub(super) enum Frame {
    Software(Arc<Vec<u8>>),
    Hardware(windows::Win32::Graphics::Dxgi::IDXGISwapChain1),
}

type Output = Result<Frame, ()>;
const MAX_BYTES: usize = 192 * 1024 * 1024;

#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    pub submitted: u64,
    pub replaced: u64,
    pub unchanged: u64,
    pub discarded: u64,
    pub rendered: u64,
    pub gpu_frames: u64,
    pub gpu_enabled: bool,
    pub failed: u64,
    pub worker_micros: u64,
    pub reserved_bytes: usize,
}

#[derive(Default)]
struct Signals {
    ready: AtomicBool,
    quiet: AtomicBool,
}

#[derive(Default)]
struct Slot {
    repeats: u8,
    bound: bool,
    ready: Option<Output>,
    signal: Arc<Signals>,
    view: Option<View>,
    revision: u64,
    bytes: usize,
}

struct Job {
    id: u64,
    revision: u64,
    recipe: Arc<Recipe>,
    view: View,
}

#[derive(Default)]
struct Queue {
    slots: HashMap<u64, Slot>,
    pending: VecDeque<Job>,
    last_id: u64,
    prune: bool,
    stop: bool,
    stats: Stats,
}

impl Queue {
    fn submit(&mut self, id: u64, recipe: Arc<Recipe>, view: View) {
        let Some(slot) = self.slots.get_mut(&id) else { return };
        if slot.view != Some(view) {
            slot.view = Some(view);
            slot.repeats = 0;
            slot.bound = false;
            slot.signal.quiet.store(false, Ordering::Release);
            slot.revision += 1;
            slot.ready = None;
            slot.signal.ready.store(false, Ordering::Release);
        }
        let job = Job { id, recipe, view, revision: slot.revision };
        self.stats.submitted += 1;
        // Keep the original place in line, even if this surface changes faster than the others.
        if let Some(old) = self.pending.iter_mut().find(|j| j.id == id) {
            *old = job;
            self.stats.replaced += 1;
        } else {
            self.pending.push_back(job);
        }
    }

    fn current(&self, job: &Job) -> bool {
        !self.stop && self.slots.get(&job.id).is_some_and(|s| s.revision == job.revision)
    }

    fn finish(&mut self, job: &Job, output: Option<Output>) -> bool {
        if !self.current(job) {
            self.stats.discarded += 1;
            return false;
        }
        let slot = self.slots.get_mut(&job.id).unwrap();
        slot.repeats = if output.is_none() { slot.repeats.saturating_add(1) } else { 0 };
        slot.signal.quiet.store(slot.repeats >= 5, Ordering::Release);
        let Some(output) = output else {
            self.stats.unchanged += 1;
            return false;
        };
        if output.is_ok() {
            self.stats.rendered += 1;
        } else {
            self.stats.failed += 1;
        }
        if matches!(output, Ok(Frame::Hardware(_))) {
            self.stats.gpu_frames += 1;
            // Composition consumes subsequent presents directly, without a UI wake per frame.
            if slot.bound {
                return false;
            }
        }
        // A newer pending request for this same view must not starve the current result.
        let wake = slot.ready.replace(output).is_none();
        slot.signal.ready.store(true, Ordering::Release);
        wake
    }
}

#[derive(Default)]
struct Bus {
    gpu: Arc<AtomicBool>,
    queue: Mutex<Queue>,
    changed: Condvar,
}

pub(crate) struct Worker(Arc<Bus>);

impl Worker {
    pub(crate) fn start(wake: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let requested = std::env::var_os("MONOLITH_GPU_GLASS").is_some_and(|s| s == "1");
        Self::configured(wake, requested)
    }

    pub(super) fn configured(wake: impl Fn() + Send + 'static, gpu: bool) -> std::io::Result<Self> {
        let worker = Self::spawn(wake, Renderer::open)?;
        worker.0.gpu.store(gpu, Ordering::Release);
        Ok(worker)
    }

    fn spawn<R: Backend>(wake: impl Fn() + Send + 'static, open: impl Fn(&Recipe, &Arc<AtomicBool>) -> Result<R, ()> + Send + 'static) -> std::io::Result<Self> {
        let bus = Arc::<Bus>::default();
        let thread_bus = bus.clone();
        thread::Builder::new().name("glass optics".into()).spawn(move || run(&thread_bus, wake, |r| open(r, &thread_bus.gpu)))?;
        Ok(Self(bus))
    }

    pub(crate) fn stats(&self) -> Stats {
        Stats { gpu_enabled: self.0.gpu.load(Ordering::Acquire), ..self.0.queue.lock().unwrap().stats }
    }

    pub(super) fn attach(&self, recipe: Recipe) -> Option<Ticket> {
        let bytes = recipe.bytes(self.0.gpu.load(Ordering::Acquire));
        let mut q = self.0.queue.lock().unwrap();
        if q.stop || bytes > MAX_BYTES - q.stats.reserved_bytes {
            return None;
        }
        q.stats.reserved_bytes += bytes;
        q.last_id += 1;
        let id = q.last_id;
        let slot = Slot { bytes, ..Slot::default() };
        let signal = slot.signal.clone();
        q.slots.insert(id, slot);
        Some(Ticket { id, bus: self.0.clone(), recipe: Arc::new(recipe), signal })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.queue.lock().unwrap().stop = true;
        self.0.changed.notify_one();
    }
}

/// Each attachment has a unique lifetime. Detaching also invalidates in-flight work.
pub(super) struct Ticket {
    id: u64,
    bus: Arc<Bus>,
    recipe: Arc<Recipe>,
    signal: Arc<Signals>,
}

impl Ticket {
    pub(super) fn request(&self, view: View) {
        self.bus.queue.lock().unwrap().submit(self.id, self.recipe.clone(), view);
        self.bus.changed.notify_one();
    }

    pub(super) fn quiet(&self) -> bool {
        self.signal.quiet.load(Ordering::Acquire)
    }

    pub(super) fn take(&self) -> Option<Output> {
        if !self.signal.ready.load(Ordering::Acquire) {
            return None;
        }
        let mut q = self.bus.queue.lock().unwrap();
        self.signal.ready.store(false, Ordering::Release);
        let slot = q.slots.get_mut(&self.id)?;
        let result = slot.ready.take();
        slot.bound = matches!(result, Some(Ok(Frame::Hardware(_))));
        result
    }

    pub(super) fn disable_gpu(&self) {
        self.bus.gpu.store(false, Ordering::Release);
    }

    pub(super) fn cancel(&self) {
        let mut q = self.bus.queue.lock().unwrap();
        let Some(slot) = q.slots.remove(&self.id) else { return };
        q.stats.reserved_bytes -= slot.bytes;
        q.pending.retain(|j| j.id != self.id);
        q.prune = true;
        drop(q);
        self.bus.changed.notify_one();
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        self.cancel();
    }
}

// A backend is constructed, used and dropped on this thread. It need not be Send.
pub(super) trait Backend: Sized {
    fn render(&mut self, view: View, revision: u64, current: &dyn Fn() -> bool) -> Result<Option<Frame>, ()>;
}

fn run<R: Backend>(bus: &Bus, wake: impl Fn(), open: impl Fn(&Recipe) -> Result<R, ()>) {
    let mut cache = HashMap::<u64, R>::new();
    loop {
        let mut q = bus.changed.wait_while(bus.queue.lock().unwrap(), |q| !q.stop && !q.prune && q.pending.is_empty()).unwrap();
        if q.stop {
            return;
        }
        if std::mem::take(&mut q.prune) {
            let active: Vec<_> = q.slots.keys().copied().collect();
            drop(q);
            cache.retain(|id, _| active.contains(id));
            continue;
        }
        let job = q.pending.pop_front().unwrap();
        drop(q);

        let started = Instant::now();
        let result = (|| {
            let renderer = match cache.entry(job.id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(open(&job.recipe)?),
            };
            // A large mapping table can take longer than a click. Check again before capture.
            if !bus.queue.lock().unwrap().current(&job) {
                return Ok(None);
            }
            renderer.render(job.view, job.revision, &|| bus.queue.lock().unwrap().current(&job))
        })();
        if result.is_err() {
            cache.remove(&job.id);
        }
        let micros = started.elapsed().as_micros() as u64;
        let notify = {
            let mut q = bus.queue.lock().unwrap();
            q.stats.worker_micros += micros;
            q.finish(&job, result.transpose())
        };
        if notify {
            wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::optics::{FullFrame, OutputBounds, Tone};
    use std::{sync::mpsc, time::Duration};

    fn pixel(n: u8) -> Frame {
        Frame::Software(Arc::new(vec![n]))
    }

    fn read_pixel(ticket: &Ticket) -> u8 {
        let Frame::Software(bytes) = ticket.take().unwrap().unwrap() else { panic!("expected software sample") };
        bytes[0]
    }

    fn recipe() -> Recipe {
        Recipe { frame: FullFrame { w: 32, h: 16, pad: 16 }, radius: 8., subs: vec![], scale: 1., tone: Tone::new(true, 0.5) }
    }
    fn view(x: i32) -> View {
        View { output: OutputBounds { left: 0, top: 0, width: 1920, height: 1080 }, x, y: 20 }
    }
    fn queue_only() -> Worker {
        Worker(Arc::default())
    }
    fn next(worker: &Worker) -> Job {
        worker.0.queue.lock().unwrap().pending.pop_front().unwrap()
    }
    fn finish(worker: &Worker, job: &Job, value: Option<u8>) -> bool {
        worker.0.queue.lock().unwrap().finish(job, value.map(|n| Ok(pixel(n))))
    }

    #[test]
    fn coalescing_preserves_fairness_and_latest_result_without_starvation() {
        let worker = queue_only();
        let a = worker.attach(recipe()).unwrap();
        let b = worker.attach(recipe()).unwrap();
        a.request(view(2));
        let first = next(&worker);
        a.request(view(2));
        b.request(view(3));
        for _ in 0..10000 {
            a.request(view(2));
        }
        assert_eq!(worker.0.queue.lock().unwrap().pending.len(), 2);
        assert_eq!(worker.stats().replaced, 10000);
        assert!(finish(&worker, &first, Some(1)));
        let second = next(&worker);
        assert_eq!(second.id, a.id);
        assert!(!finish(&worker, &second, Some(2)));
        assert_eq!(read_pixel(&a), 2);
        assert!(a.take().is_none());
        assert_eq!(next(&worker).id, b.id);
    }

    #[test]
    fn position_round_trip_and_detach_reject_late_results() {
        let worker = queue_only();
        let a = worker.attach(recipe()).unwrap();
        a.request(view(2));
        let first = next(&worker);
        a.request(view(3));
        a.request(view(2));
        assert!(!finish(&worker, &first, Some(1)));
        assert!(a.take().is_none());
        let last = next(&worker);
        assert!(finish(&worker, &last, Some(2)));
        a.request(view(4));
        assert!(a.take().is_none());
        drop(a);
        let b = worker.attach(recipe()).unwrap();
        b.request(view(2));
        assert!(!finish(&worker, &last, Some(9)));
        assert!(b.take().is_none());
        assert_eq!(next(&worker).id, b.id);
        drop(b);
        assert_eq!(worker.stats().reserved_bytes, 0);
    }

    #[test]
    fn repeated_frames_throttle_and_a_new_frame_wakes_once() {
        let worker = queue_only();
        let a = worker.attach(recipe()).unwrap();
        for i in 0..5 {
            a.request(view(2));
            assert!(!finish(&worker, &next(&worker), None));
            assert_eq!(a.quiet(), i == 4);
        }
        a.request(view(2));
        assert!(finish(&worker, &next(&worker), Some(1)));
        assert!(!a.quiet());
    }

    #[test]
    fn reservations_are_bounded_and_returned() {
        let worker = queue_only();
        let mut large = recipe();
        large.frame = FullFrame { w: 1900, h: 1100, pad: 64 };
        let first = worker.attach(large).unwrap();
        let mut second = recipe();
        second.frame = first.recipe.frame;
        assert!(worker.attach(second).is_none());
        drop(first);
        assert_eq!(worker.stats().reserved_bytes, 0);
    }

    #[test]
    fn failure_wakes_the_ui_and_a_replacement_can_render() {
        let (tx, rx) = mpsc::channel();
        let failed = AtomicBool::new(false);
        let worker = Worker::spawn(
            move || tx.send(()).unwrap(),
            move |_, _| {
                if !failed.swap(true, Ordering::Relaxed) {
                    return Err(());
                }
                struct Solid;
                impl Backend for Solid {
                    fn render(&mut self, _: View, _: u64, _: &dyn Fn() -> bool) -> Result<Option<Frame>, ()> {
                        Ok(Some(pixel(7)))
                    }
                }
                Ok(Solid)
            },
        )
        .unwrap();
        let a = worker.attach(recipe()).unwrap();
        a.request(view(0));
        rx.recv_timeout(LIMIT).unwrap();
        assert!(a.take().unwrap().is_err());
        a.cancel();
        assert_eq!(worker.stats().reserved_bytes, 0);
        let b = worker.attach(recipe()).unwrap();
        b.request(view(0));
        rx.recv_timeout(LIMIT).unwrap();
        assert_eq!(read_pixel(&b), 7);
        assert_eq!(worker.stats().failed, 1);
    }

    const LIMIT: Duration = Duration::from_secs(5);
    struct Blocked {
        entered: mpsc::Sender<(i32, mpsc::Sender<()>)>,
        dropped: mpsc::Sender<()>,
    }
    impl Drop for Blocked {
        fn drop(&mut self) {
            let _ = self.dropped.send(());
        }
    }
    impl Backend for Blocked {
        fn render(&mut self, view: View, _: u64, _: &dyn Fn() -> bool) -> Result<Option<Frame>, ()> {
            let (tx, rx) = mpsc::channel();
            self.entered.send((view.x, tx)).unwrap();
            rx.recv_timeout(LIMIT).unwrap();
            Ok(Some(pixel(view.x as u8)))
        }
    }

    #[test]
    fn blocked_renderer_does_not_hold_queue_and_releases_cache_when_idle() {
        let (tx, rx) = mpsc::channel();
        let (wake, woken) = mpsc::channel();
        let (drop_tx, drop_rx) = mpsc::channel();
        let worker = Worker::spawn(move || wake.send(()).unwrap(), move |_, _| Ok(Blocked { entered: tx.clone(), dropped: drop_tx.clone() })).unwrap();
        let old = worker.attach(recipe()).unwrap();
        old.request(view(1));
        let (_, resume) = rx.recv_timeout(LIMIT).unwrap();
        for _ in 0..10000 {
            old.request(view(2));
        }
        drop(old);
        let active = worker.attach(recipe()).unwrap();
        active.request(view(3));
        resume.send(()).unwrap();
        drop_rx.recv_timeout(LIMIT).unwrap();
        let (x, resume) = rx.recv_timeout(LIMIT).unwrap();
        assert_eq!(x, 3);
        assert!(woken.try_recv().is_err());
        resume.send(()).unwrap();
        woken.recv_timeout(LIMIT).unwrap();
        assert_eq!(read_pixel(&active), 3);
        drop(active);
        drop_rx.recv_timeout(LIMIT).unwrap();
        let stats = worker.stats();
        assert_eq!((stats.replaced, stats.rendered, stats.discarded, stats.reserved_bytes), (9999, 1, 1, 0));
    }
}
