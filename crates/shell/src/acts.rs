//! Doing what was asked for.
use crate::app::{App, Tick};
use crate::overlay::Slot;
use crate::state::*;
use crate::views::topic;
use smooth_core::edit::TextBox;
use smooth_core::i18n::tr;
use smooth_core::stash::StashKind;
use smooth_core::Rect;
use smooth_platform::{apps, audio, clipboard, media, notify, util, wins};
use std::time::{Duration, Instant};

/// Where an action was started.
#[derive(Clone, Copy)]
pub struct At {
    pub monitor: isize,
    pub slot: Slot,
    pub from: Rect,
    pub x: f32,
    pub y: f32,
}

/// A thread link navigates inside T3, but dispatching it does not ensure that
/// the existing desktop window is restored or brought to the foreground.
#[derive(Debug, PartialEq)]
struct T3Target {
    window: Option<isize>,
    thread: Option<String>,
    launcher: Option<String>,
}

impl T3Target {
    fn resolve(st: &State, explicit: Option<String>) -> Self {
        let launcher = st.t3().map(|a| a.id.clone());
        let windows: Vec<_> = st
            .wins
            .iter()
            .filter(|w| {
                if launcher.as_ref().is_some_and(|id| st.owner.get(&w.hwnd) == Some(id)) {
                    return true;
                }
                // AppsFolder can lag behind the running app, especially after a Nightly update.
                let exe = util::file_stem(&w.exe);
                exe.eq_ignore_ascii_case("T3 Code") || exe.eq_ignore_ascii_case("T3 Code (Nightly)")
            })
            .map(|w| w.hwnd)
            .collect();
        let window = smooth_core::tasks::to_show(&windows, st.active);
        let thread = explicit.or_else(|| st.lead_task().map(|a| a.id.clone()));
        Self { window, thread, launcher }
    }
}

impl App {
    pub fn device(&mut self, choice: monolith_bridge::Choice) {
        if !choice.send() {
            self.say("Monolith", tr("Display agent unavailable"));
        }
        self.after(Tick::Device, 90);
    }
    pub fn act(&mut self, a: Act, at: At) {
        // A menu is gone once something was chosen from it.
        if at.slot == Slot::Menu {
            self.close_menu();
        }
        let origin = match at.slot {
            Slot::Bar(i) => Some(i),
            _ => None,
        };
        match a {
            Act::PinCommand(cmd) => self.pin_command(cmd, at),
            Act::None | Act::Slide(_) => {}
            Act::Open(What::Menu(m)) => {
                // A menu of the bar has nothing to do with the panel that is open next to it.
                if matches!(at.slot, Slot::Bar(i) if self.shown.panel.as_ref().is_some_and(|p| p.owner != Some(i))) {
                    self.close(false);
                }
                self.open_menu(What::Menu(m), at.monitor, at.x, at.y)
            }
            // It must not take the keyboard from whatever the screenshot is for.
            Act::Open(What::Shot) => self.open_soft(What::Shot, at.monitor, at.from),
            Act::Open(w) => self.open(w, Some(at.monitor), origin),
            Act::Toggle(w) => {
                if self.is_open(&w, at.monitor) && !self.soft {
                    self.close(true)
                } else {
                    self.open(w, Some(at.monitor), origin)
                }
            }
            Act::Back => self.go_back(Some(at.monitor)),
            Act::Close => self.close(true),
            Act::OpenAgentTool => self.open_agent_tool(at.monitor, None, origin),

            Act::Launch(id) => self.launch(id, false),
            Act::Admin(id) => self.launch(id, true),
            Act::Window(h) => {
                self.close(false);
                wins::activate(h);
            }

            Act::Media(c) => {
                if c == media::Cmd::Toggle {
                    // Do not wait for the player to answer.
                    if let Some(t) = &mut self.st.track {
                        (t.position, t.at, t.playing) = (t.now(), Instant::now(), !t.playing);
                        self.dirty |= topic::MEDIA;
                    }
                }
                if let Some(m) = &self.to.media {
                    m.send(c);
                }
            }
            Act::Timer(s) => self.timer(s, false),
            Act::Focus => self.timer(self.st.cfg.home.focus_minutes * 60, true),
            Act::TimerPause => {
                if let Some(t) = &mut self.st.timer {
                    match t.paused.take() {
                        Some(left) => t.ends = Instant::now() + left,
                        None => t.paused = Some(t.left()),
                    }
                }
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }
            Act::TimerStop => {
                self.st.timer = None;
                self.cancel(Tick::Second);
                self.dirty |= topic::TIMER;
            }

            Act::Paste(id) => self.paste(id),
            Act::Capture => self.request_capture(),
            Act::DismissCapture => self.drop_shot(),
            Act::PinCapture => self.pin_capture(),
            Act::PinLatest => self.pin_latest(),
            Act::PinStash(id) => self.pin_stash(id),
            Act::OcrCapture => self.ocr_capture(),
            Act::OcrStash(id) => self.ocr_stash(id),
            Act::OpenShots => self.open_shots(at.monitor),
            Act::StashCopy(id) => self.copy_item(id),
            Act::Sort(s) => self.sort_clips(s),
            Act::ClipSource(token) => {
                let query = smooth_core::stash::Query::parse(self.st.draft(Field::Clips));
                let mut draft = TextBox::default();
                draft.insert(&query.toggle_source(&token));
                self.st.drafts.insert(Field::Clips, draft);
                self.set_field(Some(Field::Clips));
                self.dirty |= topic::EDIT;
                self.edited(Field::Clips);
            }
            Act::Edit(p) => self.draw_on(p),
            Act::StashPin(id) => {
                if let Some(i) = self.st.stash.items.iter_mut().find(|i| i.id == id) {
                    i.pinned ^= true;
                }
                self.forget_pictures(vec![]);
            }
            Act::StashDelete(id) => {
                let gone = self.st.stash.remove(id);
                self.forget_pictures(gone);
            }
            Act::StashClear => {
                let gone = self.st.stash.clear();
                self.forget_pictures(gone);
            }
            Act::Agent(id) => {
                if self.st.toast.as_ref().is_some_and(|t| t.to == To::Thread(id.clone())) {
                    self.st.toast = None;
                    self.dirty |= topic::NOTES;
                }
                self.open_agent_tool(at.monitor, Some(id), origin);
            }
            Act::NoteOpen(id) => {
                let note = self.st.notes.iter().find(|n| n.id == id).or(self.st.toast.as_ref().map(|t| &t.note)).cloned();
                self.dismiss(id);
                match note {
                    Some(notify::Note { link: Some(l), .. }) => self.act(Act::Url(l), at),
                    Some(n) if !n.aumid.is_empty() => self.show(&self.st.sender(&n)),
                    _ => {}
                }
            }
            Act::NoteDismiss(id) => self.dismiss(id),
            Act::CopyCode => {
                if let Some(c) = self.st.code.clone() {
                    if self.copy(&c.digits) {
                        self.st.code = Some(Code { copied: true, until: Instant::now() + Duration::from_millis(1800), ..c });
                        self.dirty |= topic::PILL;
                    }
                }
            }

            Act::Field(f) => self.set_field(Some(f)),
            Act::Result(i) => {
                if let Some(h) = self.st.results.get(i).cloned() {
                    self.act(h.act, at);
                }
            }

            Act::Session(s) => {
                self.close(false);
                self.save();
                match s {
                    Session::Lock => util::session::lock(),
                    Session::Sleep => util::session::sleep(),
                    Session::SignOut => util::session::sign_out(),
                    Session::Restart => util::session::restart(),
                    Session::ShutDown => util::session::shut_down(),
                }
            }

            Act::Mute => {
                self.st.sound.muted ^= true;
                let _ = self.to.audio.send(audio::Cmd::ToggleMute);
                self.dirty |= topic::SOUND;
            }

            Act::Url(u) => {
                self.expect();
                self.close(false);
                util::thread("open", move || {
                    util::open(&u);
                });
            }
            Act::Reveal(p) => {
                self.expect();
                self.close(false);
                util::thread("open", move || util::reveal(&p));
            }
            Act::Copy(t) => {
                if self.copy(&t) {
                    self.close(true);
                    self.say(tr("Copied"), &t);
                }
            }
            Act::Set(f) => self.set(|c| f(c)),
            Act::Autostart(on) => {
                if let Err(e) = crate::install::set_autostart(on) {
                    self.say(tr("That did not work"), &e.message());
                }
                self.st.autostart = crate::install::autostart();
                self.dirty |= topic::VIEW;
            }
            Act::ClaudeSetup => {
                match crate::install::claude_setup() {
                    Ok(()) => self.say("Claude Code", tr("Connected. The limits appear after its next answer.")),
                    Err(e) => self.say(tr("That did not work"), &e),
                }
                self.st.claude_ready = crate::install::claude_ready();
                self.dirty |= topic::VIEW | topic::LIMITS;
            }
            Act::ColorPicker => {
                self.close(false);
                crate::pick::colour(&self.link);
            }
            Act::StartAgent => {
                if let Err(e) = crate::start_agent() {
                    self.say("Monolith", &e.to_string());
                }
                self.after(Tick::Device, 150);
            }
            Act::Device(c) => self.device(c),
            Act::Studio => {
                if monolith_bridge::open_studio() {
                    self.close(false);
                } else {
                    self.say("Monolith Studio", tr("Start the display agent first"));
                }
            }
            Act::Quit => self.quit(),
        }
    }

    fn open_agent_tool(&mut self, monitor: isize, explicit: Option<String>, origin: Option<smooth_core::config::Island>) {
        let T3Target { window, thread, launcher } = T3Target::resolve(&self.st, explicit);
        let window = window.filter(|&h| wins::exists(h));
        let link = thread.and_then(|id| smooth_platform::agents::root().and_then(|r| smooth_platform::agents::link(&r, &id)));
        if window.is_some() || link.is_some() || launcher.is_some() {
            if window.is_none() {
                self.expect();
            }
            self.close(false);
            // Keep activation on the input thread, inside the original click.
            if let Some(h) = window {
                wins::activate(h);
            }
            if link.is_some() || window.is_none() {
                util::thread("open-agent", move || {
                    if link.as_deref().is_some_and(util::open) {
                        return;
                    }
                    if let Some(id) = launcher.filter(|_| window.is_none()) {
                        apps::launch(&id, false);
                    }
                });
            }
            return;
        }
        const AGENT_TOOLS: [&str; 6] = ["t3 code", "antigravity", "claude", "codex", "cursor", "windsurf"];
        if let Some(w) = self.st.wins.iter().find(|w| {
            let exe = w.exe.to_lowercase();
            let title = w.title.to_lowercase();
            AGENT_TOOLS.iter().any(|k| exe.contains(k) || title.contains(k))
        }) {
            let hwnd = w.hwnd;
            self.close(false);
            wins::activate(hwnd);
            return;
        }
        self.open(What::Widget(smooth_core::config::Island::Ai), Some(monitor), origin);
    }

    /// Pin the newest available screenshot (live RAM capture first, then latest screenshot/image in stash).
    fn pin_latest(&mut self) {
        if self.st.native.is_some() {
            self.pin_capture();
            self.close(false);
            return;
        }
        let id = self.st.stash.items.iter().find(|i| i.shot() && i.face().is_some()).or_else(|| self.st.stash.items.iter().find(|i| i.face().is_some())).map(|i| i.id);
        match id {
            Some(id) => self.pin_stash(id),
            None => self.say(tr("No recent screenshot"), tr("Take a screenshot first")),
        }
    }

    /// A click on something an app said: bring it forward. Unlike a click on its icon, this never puts it away.
    fn show(&mut self, id: &str) {
        // On whatever screen it is.
        let all: Vec<isize> = self.st.wins.iter().filter(|w| self.st.owner.get(&w.hwnd).is_some_and(|o| o == id)).map(|w| w.hwnd).collect();
        let Some(w) = smooth_core::tasks::to_show(&all, self.st.active) else {
            return self.launch(id.to_string(), false);
        };
        self.close(false);
        wins::activate(w);
    }
    fn launch(&mut self, id: String, admin: bool) {
        self.expect();
        self.close(false);
        util::thread("launch", move || {
            apps::launch(&id, admin);
        });
    }
    fn timer(&mut self, secs: i64, focus: bool) {
        self.st.timer = Some(Timer { total: secs, ends: Instant::now() + Duration::from_secs(secs.max(1) as u64), paused: None, focus });
        self.cancel(Tick::Second);
        self.dirty |= topic::TIMER;
        if self.panel() == Some(&What::Start) {
            self.close(true);
        }
    }
    fn dismiss(&mut self, id: u32) {
        if id != 0 {
            let _ = self.to.notes.send(notify::Cmd::Remove(id));
            self.st.notes.retain(|n| n.id != id);
            self.st.discard_note(id);
        }
        if self.st.toast.as_ref().is_some_and(|t| t.note.id == id) {
            self.st.toast = None;
        }
        self.dirty |= topic::NOTES;
    }
    pub fn copy(&self, t: &str) -> bool {
        // Automatic checks leave the user's clipboard alone.
        if self.run.hands_off {
            return true;
        }
        clipboard::write(self.link_host(), &clipboard::Clip::Text(t.into()))
    }

    /// Enter in a field, or the button next to it.
    pub fn submit(&mut self, f: Field) {
        let text = self.st.draft(f).trim().to_string();
        let clear = |a: &mut App| {
            a.st.drafts.insert(f, TextBox::default());
            a.dirty |= topic::EDIT;
        };
        match f {
            Field::Search | Field::Clips => {}
            Field::Limits => {
                // Explorer copies paths in quotes.
                let from = text.trim().trim_matches('"').to_string();
                if from.starts_with("http://") {
                    self.say(tr("Only addresses that start with https:// work"), "");
                } else if from.starts_with("https://") || std::path::Path::new(&from).is_file() {
                    clear(self);
                    self.set_field(None);
                    self.set(|c| {
                        if !c.ai.sources.contains(&from) {
                            c.ai.sources.push(from)
                        }
                    });
                } else if !from.is_empty() {
                    self.say(tr("There is no such file"), &from);
                }
            }
            Field::Font => self.set_field(None),
        }
    }
    /// Fields that hold a setting take effect when they are left.
    pub fn commit_field(&mut self) {
        let Some(f) = self.st.field else { return };
        let t = self.st.draft(f).trim().to_string();
        if f == Field::Font {
            self.set(|c| c.look.font = t);
        }
    }

    /// The colour under the pointer, and the click that takes it.
    pub fn picked(&mut self, p: Option<(smooth_core::color::Color, i32, i32, bool)>) {
        self.shown.picker = None;
        self.dirty |= topic::VIEW;
        let Some((c, x, y, taken)) = p else { return };
        let hex = c.hex();
        if taken {
            self.copy(&hex);
            self.keep(StashKind::Text(hex.clone()));
            self.say(tr("Copied"), &hex);
        } else {
            self.cursor_tip(hex, x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_core::agents::{Agent, Phase};
    use smooth_core::config::Agents;
    fn state() -> State {
        let look = util::SystemLook { transparency: true, animations: true, h24: true, locale: smooth_core::i18n::Locale::En };
        let mut st = State::new(Default::default(), look);
        st.cfg.alerts.agents = Agents::All;
        st.agents =
            Some(vec![Agent { requested: None, helper: false, provider: "T3 Code".into(), id: "live".into(), title: "Test".into(), project: String::new(), run: "run".into(), phase: Phase::Working }]);
        st
    }
    fn window(hwnd: isize, exe: &str) -> wins::Win {
        wins::Win { hwnd, title: "T3 Code".into(), exe: exe.into(), aumid: String::new(), pid: 0, minimized: true, monitor: 1 }
    }

    #[test]
    fn running_and_finished_jump_to_the_same_minimized_window() {
        let mut st = state();
        st.wins = vec![window(1, "browser.exe"), window(2, r"C:\Programs\T3 Code (Nightly).exe")];
        for phase in [Phase::Working, Phase::Approval, Phase::Question, Phase::Done] {
            st.agents.as_mut().unwrap()[0].phase = phase;
            let target = T3Target::resolve(&st, None);
            assert_eq!(target.window, Some(2));
            assert_eq!(target.thread.as_deref(), (phase != Phase::Done).then_some("live"));
        }
    }

    #[test]
    fn explicit_thread_overrides_busy_and_app_owner_survives_renames() {
        let mut st = state();
        st.apps.push(apps::App { id: "t3".into(), name: "T3 Code".into(), target: String::new(), place: String::new() });
        st.wins = vec![window(1, "T3 Code.exe"), window(2, "custom.exe")];
        st.active = 2;
        st.owner.insert(2, "t3".into());
        let target = T3Target::resolve(&st, Some("chosen".into()));
        assert_eq!(target.window, Some(2));
        assert_eq!(target.thread.as_deref(), Some("chosen"));
        st.wins.clear();
        let cold = T3Target::resolve(&st, None);
        assert_eq!(cold.window, None);
        assert_eq!(cold.launcher.as_deref(), Some("t3"));
        assert_eq!(cold.thread.as_deref(), Some("live"));
    }
}
