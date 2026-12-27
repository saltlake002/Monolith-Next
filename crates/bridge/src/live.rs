//! Additive channels. Older desktop and agent pairs still share display and AI v1 data.
use super::Mapping;

const SCENE: &str = r"Local\Monolith.v1.scene";
const TASKS: &str = r"Local\Monolith.v1.tasks";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct SceneInfo {
    pub profile: u8,
    pub hold: u16,
    pub night: bool,
    pub dim: bool,
    pub remaining: u16,
    pub pinned: bool,
    pub pixel: bool,
    pub style: u8,
    pub hide: bool,
}
pub struct SceneFeed(Mapping<6>);
impl SceneFeed {
    pub fn start() -> Option<Self> {
        Mapping::open(SCENE, true).map(Self)
    }
    pub fn publish(&self, s: SceneInfo) {
        let flags = u64::from(s.night) | u64::from(s.dim) << 1 | u64::from(s.pinned) << 2 | u64::from(s.pixel) << 3 | u64::from(s.hide) << 4;
        self.0.write([std::process::id().into(), s.profile.into(), s.hold.into(), flags, s.remaining.into(), s.style.into()]);
    }
}
impl SceneInfo {
    pub fn latest(pid: u32) -> Option<Self> {
        let [owner, profile, hold, f, remaining, style] = Mapping::latest(SCENE, 3500)?;
        if owner != u64::from(pid) || profile > 2 || !matches!(hold, 8 | 30 | 120 | 600) || f > 31 || remaining > 3600 || style > 2 {
            return None;
        }
        Some(Self {
            profile: profile as _,
            hold: hold as _,
            night: f & 1 != 0,
            dim: f & 2 != 0,
            pinned: f & 4 != 0,
            pixel: f & 8 != 0,
            hide: f & 16 != 0,
            remaining: remaining as _,
            style: style as _,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TaskPhase {
    #[default]
    Idle,
    Running,
    Thinking,
    Executing,
    Approval,
    Input,
    Finished,
    Failed,
    Alert,
    Offline,
    Quota,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Tasks {
    pub phase: TaskPhase,
    pub codex: u8,
    pub gemini: u8,
    /// Fixed order: Codex, Gemini, third-party. Each has a short and weekly window.
    pub exhausted: u8,
    pub low: u8,
}
pub struct TaskFeed(Mapping<5>);
impl TaskFeed {
    pub fn start() -> Option<Self> {
        Mapping::open(TASKS, true).map(Self)
    }
    pub fn publish(&self, t: Tasks) {
        self.0.write([t.phase as u64, t.codex.into(), t.gemini.into(), t.exhausted.into(), t.low.into()]);
    }
}
impl Tasks {
    pub fn latest() -> Option<Self> {
        use TaskPhase::*;
        let [phase, codex, gemini, exhausted, low] = Mapping::latest(TASKS, 4000)?;
        if exhausted > 63 || low > 63 {
            return None;
        }
        let phase = *[Idle, Running, Thinking, Executing, Approval, Input, Finished, Failed, Alert, Offline, Quota].get(usize::try_from(phase).ok()?)?;
        Some(Self { phase, codex: codex.try_into().ok()?, gemini: gemini.try_into().ok()?, exhausted: exhausted as _, low: low as _ })
    }
}
#[test]
fn scoped_scene_and_task_feeds() {
    let s = SceneInfo { profile: 2, hold: 30, night: true, dim: true, pinned: true, remaining: 75, style: 2, ..Default::default() };
    let f = SceneFeed::start().unwrap();
    f.publish(s);
    assert_eq!(SceneInfo::latest(std::process::id()), Some(s));
    assert_eq!(SceneInfo::latest(0), None);
    let f = TaskFeed::start().unwrap();
    let t = Tasks { phase: TaskPhase::Approval, codex: 1, gemini: 2, exhausted: 4, low: 1 };
    f.publish(t);
    assert_eq!(Tasks::latest(), Some(t));
}
