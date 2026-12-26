//! One in-flight scene request, one replaceable asset. Never block on a reply.
use crate::metrics::Metrics;
use monolith_core::{wire, Target};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

struct Transfer {
    id: u32,
    width: u16,
    height: u16,
    bytes: Arc<[u8]>,
    offset: usize,
    deadline: Instant,
    retry: u8,
}

#[derive(Default)]
pub(super) struct Session {
    seq: u32,
    pending: Option<(Target, u32, Instant, u8)>,
    applied: Option<Target>,
    heartbeat: Option<Instant>,
    transfer: Option<Transfer>,
    // Separate slots so a missing cover ACK cannot starve the title (or vice versa).
    deferred: [Option<Transfer>; 2],
}

impl Session {
    fn next(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1).max(1);
        self.seq
    }
    pub fn reset(&mut self) {
        *self = Self {
            seq: self.seq,
            ..Default::default()
        };
    }
    pub fn touch(&mut self) {
        self.pending = None;
        self.applied = None;
    }
    pub fn reply(&mut self, event: &wire::Event) -> Option<Target> {
        match event {
            wire::Event::AssetOk { seq } => {
                if let Some(t) = &self.transfer {
                    if t.offset == t.bytes.len() && *seq == t.id {
                        self.transfer = None;
                    }
                }
                None
            }
            wire::Event::Applied { seq, target } => {
                let (expected_target, id, _, _) = self.pending?;
                if *seq != id || *target != expected_target {
                    return None;
                }
                self.pending = None;
                self.applied = Some(expected_target);
                Some(expected_target)
            }
            _ => None,
        }
    }
    pub fn scene(&mut self, t: Target, now: Instant) -> Result<Option<Vec<u8>>, String> {
        let (id, retries) = match self.pending {
            Some((old, id, due, count)) if t == old => {
                if now < due {
                    return Ok(None);
                }
                if count >= 3 {
                    return Err("设备场景确认超时".into());
                }
                (id, count + 1)
            }
            None if Some(t) == self.applied => return Ok(None),
            _ => (self.next(), 0),
        };
        self.pending = Some((t, id, now + Duration::from_secs(2), retries));
        Ok(Some(
            wire::Scene {
                preferred: t.preferred,
                mode: t.mode,
                face: t.face,
                dim: t.dim as u8,
            }
            .encode(id),
        ))
    }
    pub fn heartbeat(&mut self, now: Instant) -> Option<Vec<u8>> {
        if self.heartbeat.is_some_and(|due| now < due) {
            return None;
        }
        self.heartbeat = Some(now + Duration::from_secs(5));
        Some(wire::Heartbeat {}.encode(self.next()))
    }
    pub fn telemetry(&mut self, m: Metrics) -> Vec<u8> {
        m.to_wire().encode(self.next())
    }
    pub fn cancel(&mut self) {
        self.transfer = None;
        self.deferred = [None, None];
    }
    pub fn defer(&mut self, now: Instant) {
        let Some(mut t) = self.transfer.take() else {
            return;
        };
        t.offset = 0;
        t.retry = 2; // after the initial burst, at most one attempt per interval
        t.deadline = now + Duration::from_secs(10);
        let slot = usize::from(t.width != 0);
        self.deferred[slot] = Some(t);
    }
    pub fn resume_due(&mut self, now: Instant) {
        if self.busy() {
            return;
        }
        if let Some(i) = self
            .deferred
            .iter()
            .position(|t| t.as_ref().is_some_and(|t| now >= t.deadline))
        {
            let mut t = self.deferred[i].take().unwrap();
            t.id = self.next();
            self.transfer = Some(t);
        }
    }
    pub fn busy(&self) -> bool {
        self.transfer.is_some()
    }
    pub fn sending(&self) -> bool {
        self.transfer
            .as_ref()
            .is_some_and(|t| t.offset < t.bytes.len())
    }
    pub fn start(&mut self, width: u16, height: u16, bytes: Arc<[u8]>) {
        self.transfer = Some(Transfer {
            id: self.next(),
            width,
            height,
            bytes,
            offset: 0,
            deadline: Instant::now(),
            retry: 0,
        });
    }
    pub fn chunk(&mut self, now: Instant) -> Option<Vec<u8>> {
        let t = self.transfer.as_mut()?;
        if t.offset == t.bytes.len() {
            if now < t.deadline {
                return None;
            }
            if t.retry >= 2 {
                self.defer(now);
                return None;
            }
            t.retry += 1;
            t.offset = 0;
        }
        let end = (t.offset + 1024).min(t.bytes.len());
        let pkt = wire::Artwork {
            total: t.bytes.len() as u32,
            offset: t.offset as u32,
            width: t.width,
            height: t.height,
            data: &t.bytes[t.offset..end],
        }
        .encode(t.id);
        t.offset = end;
        t.deadline = now + Duration::from_secs(1);
        Some(pkt)
    }
}

#[test]
fn stale_replies_cannot_confirm_replacement() {
    let mut s = Session::default();
    let now = Instant::now();
    let mut t = Target::default();
    let first = s.scene(t, now).unwrap().unwrap();
    assert!(s.scene(t, now).unwrap().is_none());
    assert_eq!(
        s.scene(t, now + Duration::from_secs(2)).unwrap().unwrap(),
        first
    );
    t.mode = 2;
    s.scene(t, now).unwrap();
    assert_eq!(
        s.reply(&wire::Event::Applied {
            seq: 1,
            target: Target::default(),
        }),
        None
    );
    assert_eq!(
        s.reply(&wire::Event::Applied { seq: 2, target: t }),
        Some(t)
    );
    assert!(s.scene(t, now).unwrap().is_none());
    s.reset();
    assert!(s.scene(t, now).unwrap().is_some());
}

#[test]
fn track_replacement_and_bounded_retry() {
    let mut s = Session::default();
    let now = Instant::now();
    s.start(0, 0, vec![1; 8192].into());
    assert!(s.chunk(now).unwrap().len() < 1100);
    s.start(0, 0, vec![2; 128].into());
    s.chunk(now).unwrap();
    s.reply(&wire::Event::AssetOk { seq: 1 });
    assert!(s.busy());
    for i in 1..=3 {
        s.chunk(now + Duration::from_secs(i));
    }
    assert!(!s.busy());
    s.start(216, 72, vec![3; 128].into());
    s.chunk(now + Duration::from_secs(4)).unwrap();
    s.reply(&wire::Event::AssetOk { seq: 3 });
    s.resume_due(now + Duration::from_secs(12));
    assert!(!s.busy());
    s.resume_due(now + Duration::from_secs(13));
    assert!(s.chunk(now + Duration::from_secs(13)).is_some());
    s.reply(&wire::Event::AssetOk { seq: 2 });
    assert!(s.busy());
    s.reply(&wire::Event::AssetOk { seq: 4 });
    assert!(!s.busy());
}

#[test]
fn track_change_discards_both_deferred_assets() {
    let mut s = Session::default();
    let now = Instant::now();
    for (w, h) in [(0, 0), (216, 72)] {
        s.start(w, h, vec![1; 128].into());
        s.defer(now);
    }
    s.cancel();
    s.resume_due(now + Duration::from_secs(60));
    assert!(!s.busy());
}
