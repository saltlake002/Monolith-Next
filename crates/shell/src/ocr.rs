//! One WinRT operation in flight. Explicit copy takes precedence over search indexing.
//! The UI owns the queue so cancellation also invalidates a result already in the message pump.
use crate::{
    capture::CommittedImage,
    jobs::{Link, Msg},
};
use smooth_platform::{clipboard, image, ocr, util};
use std::{
    collections::VecDeque,
    sync::{
        mpsc::{sync_channel, SyncSender},
        Arc,
    },
};

enum Input {
    Image(Arc<CommittedImage>),
    File(String),
}
#[derive(Debug, PartialEq)]
pub struct Ticket {
    pub file: Option<(u64, String)>,
    pub copy: Option<u32>,
}

#[derive(Default)]
pub struct Ocr {
    worker: Option<SyncSender<Input>>,
    running: Option<Ticket>,
    stale: bool,
    suspended: bool,
    pending: Option<(Ticket, Input)>,
    index: VecDeque<(u64, String)>,
}

impl Ocr {
    pub fn set_active(&mut self, on: bool) {
        self.suspended = !on;
        if !on {
            self.cancel();
        }
    }
    pub fn cancel(&mut self) {
        self.pending = None;
        self.index.clear();
        self.stale = true;
    }
    pub fn cancel_copy(&mut self) {
        self.pending = None;
        if self.running.as_ref().is_some_and(|t| t.copy.is_some()) {
            self.stale = true;
        }
    }
    pub fn copy_image(&mut self, link: &Link, image: Arc<CommittedImage>) {
        self.enqueue_copy(None, Input::Image(image), clipboard::sequence());
        self.dispatch(link);
    }
    pub fn copy_file(&mut self, link: &Link, id: u64, path: String) {
        self.enqueue_copy(Some((id, path.clone())), Input::File(path), clipboard::sequence());
        self.dispatch(link);
    }
    fn enqueue_copy(&mut self, file: Option<(u64, String)>, input: Input, sequence: u32) {
        if self.suspended {
            return;
        }
        self.cancel_copy();
        self.pending = Some((Ticket { file, copy: Some(sequence) }, input));
    }
    pub fn index(&mut self, link: &Link, id: u64, path: String) {
        self.enqueue_index(id, path);
        self.dispatch(link);
    }
    fn enqueue_index(&mut self, id: u64, path: String) {
        if self.suspended {
            return;
        }
        // Store only published paths, never a backlog of full virtual-desktop images.
        self.index.retain(|(i, _)| *i != id);
        if self.index.len() == 4 {
            self.index.pop_front();
        }
        self.index.push_back((id, path));
    }
    fn begin(&mut self) -> Option<Input> {
        if self.running.is_some() || self.suspended {
            return None;
        }
        let (ticket, input) = self.pending.take().or_else(|| {
            let (id, path) = self.index.pop_front()?;
            Some((Ticket { file: Some((id, path.clone())), copy: None }, Input::File(path)))
        })?;
        self.running = Some(ticket);
        self.stale = false;
        Some(input)
    }
    fn dispatch(&mut self, link: &Link) {
        let Some(input) = self.begin() else { return };
        let tx = self.worker.get_or_insert_with(|| {
            let (tx, rx) = sync_channel(1);
            let link = link.clone();
            util::thread("ocr", move || {
                while let Ok(input) = rx.recv() {
                    let text = match input {
                        Input::Image(img) => ocr::recognize(img.pixels()),
                        Input::File(path) => image::load(&path, 0).ok().and_then(|p| ocr::recognize(&p)),
                    };
                    link.send(Msg::OcrResult(text));
                }
            });
            tx
        });
        if tx.try_send(input).is_err() {
            self.worker = None;
            link.send(Msg::OcrResult(None));
        }
    }
    fn finish(&mut self) -> Option<Ticket> {
        self.running.take().filter(|_| !self.stale)
    }
    pub fn complete(&mut self, link: &Link) -> Option<Ticket> {
        let done = self.finish();
        self.dispatch(link);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newest_copy_wins_even_when_clipboard_sequence_is_unchanged() {
        let mut q = Ocr::default();
        q.enqueue_copy(None, Input::File("old".into()), 7);
        assert!(q.begin().is_some());
        for id in 1..=10 {
            q.enqueue_index(id, id.to_string());
            q.enqueue_copy(None, Input::File(id.to_string()), 7);
        }
        assert!(q.begin().is_none());
        assert_eq!(q.index.len(), 4);
        assert_eq!(q.finish(), None);
        assert!(matches!(q.begin(),Some(Input::File(p)) if p=="10"));
        assert_eq!(q.finish().unwrap().copy, Some(7));
        assert!(matches!(q.begin(),Some(Input::File(p)) if p=="7"));
        assert_eq!(q.finish().unwrap().copy, None);
    }
    #[test]
    fn lock_or_privacy_change_invalidates_queued_and_in_flight_results() {
        let mut q = Ocr::default();
        q.enqueue_index(3, "old".into());
        assert!(q.begin().is_some());
        q.enqueue_copy(None, Input::File("pending".into()), 9);
        q.set_active(false);
        q.enqueue_index(5, "locked".into());
        q.set_active(true);
        assert!(q.finish().is_none());
        assert!(q.begin().is_none());
        q.enqueue_copy(None, Input::File("next".into()), 10);
        assert!(q.begin().is_some());
        q.cancel();
        assert!(q.finish().is_none());
    }
}
