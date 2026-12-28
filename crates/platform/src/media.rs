//! What is playing, from whichever app plays it.
use crate::image::{self, Pixels};
use crate::Post;
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::Instant;
use windows::core::*;
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::*;
use windows::Storage::Streams::*;

type Session = GlobalSystemMediaTransportControlsSession;
type Manager = GlobalSystemMediaTransportControlsSessionManager;

#[derive(Clone, Debug)]
pub struct Track {
    pub app: String,
    pub title: String,
    pub artist: String,
    pub cover: Option<Arc<Pixels>>,
    pub playing: bool,
    /// Seconds at the moment `at`.
    pub position: f64,
    pub duration: f64,
    pub at: Instant,
    pub can_next: bool,
    pub can_prev: bool,
    /// How many apps offer something to play.
    pub sources: usize,
}
impl Track {
    pub fn now(&self) -> f64 {
        let p = self.position + if self.playing { self.at.elapsed().as_secs_f64() } else { 0.0 };
        if self.duration > 0.0 {
            p.min(self.duration)
        } else {
            p
        }
    }
}
impl PartialEq for Track {
    fn eq(&self, o: &Self) -> bool {
        let same_cover = match (&self.cover, &o.cover) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        same_cover
            && (&self.app, &self.title, &self.artist, self.playing, self.duration, self.can_next, self.can_prev, self.sources)
                == (&o.app, &o.title, &o.artist, o.playing, o.duration, o.can_next, o.can_prev, o.sources)
            && (self.now() - o.now()).abs() < 1.5
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// Sessions came or went; look again.
    Sessions,
    /// Something about the current one changed.
    Changed,
    /// Title or cover changed.
    Song,
    Toggle,
    Next,
    Prev,
    Stop,
}

const TICKS: f64 = 1e7;

fn cover(r: &IRandomAccessStreamReference) -> Option<Pixels> {
    let s = r.OpenReadAsync().ok()?.join().ok()?;
    let n = s.Size().ok()?;
    if n == 0 || n > 20_000_000 {
        return None;
    }
    let rd = DataReader::CreateDataReader(&s.GetInputStreamAt(0).ok()?).ok()?;
    rd.LoadAsync(n as u32).ok()?.join().ok()?;
    let mut b = vec![0u8; n as usize];
    rd.ReadBytes(&mut b).ok()?;
    image::decode(&b, 400).ok()
}

struct Watch {
    session: Session,
    tokens: [i64; 3],
}
impl Watch {
    fn new(session: Session, tx: &Sender<Cmd>) -> Result<Watch> {
        let send = |c: Cmd| {
            let tx = tx.clone();
            move || {
                let _ = tx.send(c);
                Ok(())
            }
        };
        let (a, b, c) = (send(Cmd::Song), send(Cmd::Changed), send(Cmd::Changed));
        let tokens = [
            session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| a()))?,
            session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| b()))?,
            session.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| c()))?,
        ];
        Ok(Watch { session, tokens })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.session.RemoveMediaPropertiesChanged(self.tokens[0]);
        let _ = self.session.RemovePlaybackInfoChanged(self.tokens[1]);
        let _ = self.session.RemoveTimelinePropertiesChanged(self.tokens[2]);
    }
}

/// Lightweight listener on every known SMTC session so a background player (e.g. SodaMusic / Spotify)
/// starting playback immediately triggers session re-selection even if Windows leaves `GetCurrentSession()`
/// pointing at an idle browser tab.
struct Probe {
    session: Session,
    token: i64,
}
impl Probe {
    fn new(session: Session, tx: &Sender<Cmd>) -> Result<Self> {
        let tx = tx.clone();
        let token = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Cmd::Sessions);
            Ok(())
        }))?;
        Ok(Self { session, token })
    }
}
impl Drop for Probe {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.token);
    }
}

fn is_playing(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
}

fn is_closed(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Closed)
}

/// Pure priority selector: active playing session beats paused/idle ones, preferring the OS current
/// session on ties so an idle browser tab never masks a live music player.
fn choose_index(current: Option<usize>, states: &[(bool, bool)]) -> Option<usize> {
    if let Some(i) = current.filter(|&i| states.get(i).is_some_and(|&(playing, _)| playing)) {
        return Some(i);
    }
    if let Some(i) = states.iter().position(|&(playing, _)| playing) {
        return Some(i);
    }
    if let Some(i) = current.filter(|&i| states.get(i).is_some_and(|&(_, closed)| !closed)) {
        return Some(i);
    }
    states.iter().position(|&(_, closed)| !closed).or(current)
}

fn pick_session(m: &Manager, all: &[Session]) -> Option<Session> {
    let cur = m.GetCurrentSession().ok();
    if all.is_empty() {
        return cur;
    }
    let cur_idx = cur.as_ref().and_then(|c| all.iter().position(|s| s == c));
    let states: Vec<(bool, bool)> = all.iter().map(|s| (is_playing(s), is_closed(s))).collect();
    choose_index(cur_idx, &states).and_then(|i| all.get(i).cloned()).or(cur)
}

fn friendly_app(app: &str) -> String {
    let leaf = app.rsplit(['\\', '/', '!']).next().unwrap_or(app);
    let trimmed = leaf.strip_suffix(".exe").or_else(|| leaf.strip_suffix(".EXE")).unwrap_or(leaf).trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        trimmed.to_string()
    }
}

struct ManagerGuard {
    manager: Manager,
    tokens: [Option<i64>; 2],
}
impl Drop for ManagerGuard {
    fn drop(&mut self) {
        if let Some(t) = self.tokens[0] {
            let _ = self.manager.RemoveCurrentSessionChanged(t);
        }
        if let Some(t) = self.tokens[1] {
            let _ = self.manager.RemoveSessionsChanged(t);
        }
    }
}

fn toggle_playback(s: &Session) {
    let Ok(info) = s.GetPlaybackInfo() else {
        let _ = s.TryTogglePlayPauseAsync().and_then(|a| a.join());
        return;
    };
    let playing = info.PlaybackStatus().is_ok_and(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
    let controls = info.Controls().ok();
    let can_toggle = controls.as_ref().and_then(|c| c.IsPlayPauseToggleEnabled().ok()).unwrap_or(true);
    let can_pause = controls.as_ref().and_then(|c| c.IsPauseEnabled().ok()).unwrap_or(false);
    let can_play = controls.as_ref().and_then(|c| c.IsPlayEnabled().ok()).unwrap_or(false);
    let _ = if playing && can_pause && !can_toggle {
        s.TryPauseAsync().and_then(|a| a.join())
    } else if !playing && can_play && !can_toggle {
        s.TryPlayAsync().and_then(|a| a.join())
    } else {
        s.TryTogglePlayPauseAsync().and_then(|a| a.join())
    };
}

fn read(s: &Session, song: &(String, String, Option<Arc<Pixels>>), sources: usize) -> Result<Track> {
    let i = s.GetPlaybackInfo()?;
    let playing = i.PlaybackStatus()? == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
    let c = i.Controls().ok();
    let can_next = c.as_ref().and_then(|c| c.IsNextEnabled().ok()).unwrap_or(false);
    let can_prev = c.as_ref().and_then(|c| c.IsPreviousEnabled().ok()).unwrap_or(false);
    let (position, duration) = s
        .GetTimelineProperties()
        .ok()
        .map(|t| {
            let start = t.StartTime().map_or(0.0, |v| v.Duration as f64 / TICKS);
            let end = t.EndTime().map_or(0.0, |v| v.Duration as f64 / TICKS) - start;
            let pos = t.Position().map_or(0.0, |v| v.Duration as f64 / TICKS);
            // The position is as old as its timestamp says.
            let stamp = t.LastUpdatedTime().map_or(0.0, |v| v.UniversalTime as f64 / TICKS - 11_644_473_600.0);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
            let age = if playing && stamp > 1e9 { (now - stamp).clamp(0.0, 6.0 * 3600.0) } else { 0.0 };
            ((pos + age).max(0.0), end.max(0.0))
        })
        .unwrap_or((0.0, 0.0));
    let app = s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default();
    let title = if !song.0.is_empty() {
        song.0.clone()
    } else if playing {
        friendly_app(&app)
    } else {
        String::new()
    };
    Ok(Track { app, title, artist: song.1.clone(), cover: song.2.clone(), playing, position, duration, at: Instant::now(), can_next, can_prev, sources })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Batch {
    stop: bool,
    actions: Vec<Cmd>,
    refresh: Option<Cmd>,
}

fn push_cmd(batch: &mut Batch, cmd: Cmd) {
    match cmd {
        Cmd::Stop => batch.stop = true,
        Cmd::Toggle | Cmd::Next | Cmd::Prev => {
            if batch.actions.len() < 4 {
                batch.actions.push(cmd);
            }
        }
        Cmd::Sessions => batch.refresh = Some(Cmd::Sessions),
        Cmd::Song => {
            if batch.refresh != Some(Cmd::Sessions) {
                batch.refresh = Some(Cmd::Song);
            }
        }
        Cmd::Changed => {
            if batch.refresh.is_none() {
                batch.refresh = Some(Cmd::Changed);
            }
        }
    }
}

fn drain_batch(first: Cmd, rx: &std::sync::mpsc::Receiver<Cmd>) -> Batch {
    let mut batch = Batch::default();
    push_cmd(&mut batch, first);
    while !batch.stop {
        match rx.try_recv() {
            Ok(next) => push_cmd(&mut batch, next),
            Err(_) => break,
        }
    }
    batch
}

pub fn start(post: Post<Option<Track>>) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let own = tx.clone();
    crate::util::thread("media", move || {
        let Ok(manager) = Manager::RequestAsync().and_then(|a| a.join()) else { return };
        let send = own.clone();
        let cur_tok = manager
            .CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                let _ = send.send(Cmd::Sessions);
                Ok(())
            }))
            .ok();
        let send = own.clone();
        let sess_tok = manager
            .SessionsChanged(&TypedEventHandler::new(move |_, _| {
                let _ = send.send(Cmd::Sessions);
                Ok(())
            }))
            .ok();
        let guard = ManagerGuard { manager, tokens: [cur_tok, sess_tok] };
        let m = &guard.manager;
        let mut watch: Option<Watch> = None;
        let mut probes: Vec<Probe> = Vec::new();
        let mut song = (String::new(), String::new(), None);
        let mut last: Option<Track> = None;
        let mut batch = Batch { stop: false, actions: Vec::new(), refresh: Some(Cmd::Sessions) };
        let mut sources = 0;
        let mut boot_retries = 0u8;
        let mut meta_retries = 0u8;
        loop {
            if batch.stop {
                break;
            }
            let mut refresh = batch.refresh;
            if refresh == Some(Cmd::Sessions) || watch.is_none() || (refresh == Some(Cmd::Changed) && sources > 1 && watch.as_ref().is_some_and(|w| !is_playing(&w.session))) {
                let all: Vec<Session> = m.GetSessions().map(|v| v.into_iter().collect()).unwrap_or_default();
                sources = all.len();
                let chosen = pick_session(m, &all);
                let same = matches!((&watch, &chosen), (Some(w), Some(c)) if w.session == *c);
                if !same {
                    watch = chosen.and_then(|c| Watch::new(c, &own).ok());
                    song = Default::default();
                    meta_retries = 0;
                    refresh = Some(Cmd::Song);
                }
                if watch.is_some() {
                    boot_retries = 0;
                }
                // Only probe *other* sessions so routine play/pause on the active session
                // never tears down and re-registers WinRT event listeners.
                probes = all.iter().filter(|s| !watch.as_ref().is_some_and(|w| w.session == **s)).filter_map(|s| Probe::new(s.clone(), &own).ok()).collect();
            }
            if let Some(w) = &watch {
                let s = &w.session;
                for act in batch.actions.drain(..) {
                    match act {
                        Cmd::Toggle => toggle_playback(s),
                        Cmd::Next => {
                            let _ = s.TrySkipNextAsync().and_then(|a| a.join());
                        }
                        Cmd::Prev => {
                            let _ = s.TrySkipPreviousAsync().and_then(|a| a.join());
                        }
                        _ => {}
                    }
                }
                // Re-query properties when explicitly notified OR while a freshly registered
                // Electron/web player is still populating title/artist/cover (bounded retries).
                if refresh == Some(Cmd::Song) || (song.0.is_empty() && meta_retries < 5) {
                    if let Ok(p) = s.TryGetMediaPropertiesAsync().and_then(|a| a.join()) {
                        let title = p.Title().map(|t| t.to_string().trim().to_string()).unwrap_or_default();
                        let artist = p.Artist().map(|t| t.to_string().trim().to_string()).unwrap_or_default();
                        let new = p.Thumbnail().ok().and_then(|t| cover(&t));
                        // Keep the same picture object when nothing changed, so nothing is redrawn.
                        let keep = song.0 == title && song.1 == artist && song.2.as_deref() == new.as_ref();
                        if !keep {
                            song = (title, artist, new.map(Arc::new));
                        }
                    }
                    if !song.0.is_empty() {
                        meta_retries = 0;
                    }
                }
            } else {
                song = Default::default();
                meta_retries = 0;
            }
            let now = watch.as_ref().and_then(|w| read(&w.session, &song, sources).ok()).filter(|t| !t.title.is_empty());
            if now != last {
                last = now.clone();
                post(now);
            }
            let _keep = &probes;
            // Bounded self-heal for missed startup SessionsChanged or late Electron metadata,
            // then sleep 100% idle in rx.recv() with zero periodic wakeups.
            let retry_kind = if watch.is_none() && boot_retries < 2 {
                Some(Cmd::Sessions)
            } else if watch.is_some() && song.0.is_empty() && meta_retries < 5 {
                Some(Cmd::Song)
            } else {
                None
            };
            let next = match retry_kind {
                Some(kind) => match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                    Ok(c) => {
                        if matches!(c, Cmd::Song | Cmd::Sessions) {
                            meta_retries = 0;
                        }
                        Ok(c)
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        if kind == Cmd::Sessions {
                            boot_retries += 1;
                        } else {
                            meta_retries += 1;
                        }
                        Ok(kind)
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Err(()),
                },
                None => rx.recv().map_err(|_| ()),
            };
            batch = match next {
                Ok(c) => drain_batch(c, &rx),
                Err(()) => break,
            };
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_session_beats_paused_current_session() {
        // Current session 0 is paused; session 1 is actively playing -> session 1 wins.
        assert_eq!(choose_index(Some(0), &[(false, false), (true, false)]), Some(1));
        // Current session 0 is playing and session 1 is also playing -> keep current session 0.
        assert_eq!(choose_index(Some(0), &[(true, false), (true, false)]), Some(0));
        // Current session 0 is closed; session 1 is paused -> pick open session 1.
        assert_eq!(choose_index(Some(0), &[(false, true), (false, false)]), Some(1));
        // Neither playing, current session 0 is paused -> keep current session 0.
        assert_eq!(choose_index(Some(0), &[(false, false), (false, false)]), Some(0));
    }

    #[test]
    fn drain_batch_keeps_transport_actions_and_highest_refresh_and_stop() {
        let (tx, rx) = channel();
        tx.send(Cmd::Song).unwrap();
        tx.send(Cmd::Changed).unwrap();
        let b = drain_batch(Cmd::Changed, &rx);
        assert_eq!(b, Batch { stop: false, actions: vec![], refresh: Some(Cmd::Song) });

        tx.send(Cmd::Sessions).unwrap();
        tx.send(Cmd::Song).unwrap();
        tx.send(Cmd::Changed).unwrap();
        let b = drain_batch(Cmd::Toggle, &rx);
        assert_eq!(b, Batch { stop: false, actions: vec![Cmd::Toggle], refresh: Some(Cmd::Sessions) });

        tx.send(Cmd::Changed).unwrap();
        tx.send(Cmd::Stop).unwrap();
        assert!(drain_batch(Cmd::Sessions, &rx).stop);
    }

    #[test]
    fn friendly_app_strips_path_and_exe_suffix() {
        assert_eq!(friendly_app("汽水音乐"), "汽水音乐");
        assert_eq!(friendly_app(r"C:\Program Files\SodaMusic\SodaMusic.exe"), "SodaMusic");
        assert_eq!(friendly_app("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"), "Spotify");
    }
}
