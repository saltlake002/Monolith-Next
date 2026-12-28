//! Native AI Beacon & Quota/Token Monitor for Monolith OS (04 AI + 05 TKN).
//!
//! Read-only data sources (zero API keys, zero secret access):
//!   1. `%USERPROFILE%\.t3\userdata\statev2.sqlite` (via native Windows `winsqlite3.dll`, strict read-only)
//!      — authoritative T3 Code running turns, exact start/completion timestamps, active models, pending approvals/inputs
//!   2. `%USERPROFILE%\.t3\caches\*.json` — Codex (5H/7D) & Antigravity (4 windows) live quota & reset timers
//!   3. `%USERPROFILE%\.t3\userdata\usage-summary-cache-v1.json` — 90D/7D/1D tokens, cost, savings, Top 3 models, 30D curve, 98D heatmap
//!   4. Codex Desktop, CLI and T3 fallback from thread_history_1.sqlite + state_5.sqlite (turn metadata only)
//!   5. Optional localhost-only HTTP webhook `POST http://127.0.0.1:17440/ai`

use crate::serial_link::LinkSender;
use monolith_core::wire;
use std::collections::HashMap;
#[cfg(test)]
use std::ffi::{c_char, c_int, c_void, CString};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Fixed wire order: beacon, six quotas, three usage periods, three models and history.
pub const FRAME_COUNT: usize = 14;
const HEARTBEAT: Duration = Duration::from_secs(5);
const DB_IDLE_POLL: Duration = Duration::from_secs(2);
const SOURCE_GRACE: Duration = Duration::from_secs(15);
const AI_STATE_STANDBY: u8 = 0;
const AI_STATE_WORKING: u8 = 1;
const AI_STATE_READY: u8 = 2;
const AI_STATE_ATTN: u8 = 3;

const PROV_CODEX: u8 = 0;
const PROV_AGY: u8 = 1;

mod json;
use json::*;

mod dates;
use dates::*;

fn sanitize_field(s: &str, max_len: usize) -> String {
    s.chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .map(|c| match c {
            ',' | '|' | '*' | '$' | '\r' | '\n' => ' ',
            _ => c.to_ascii_uppercase(),
        })
        .take(max_len)
        .collect::<String>()
        .trim()
        .to_string()
}

fn b36_char(v: u8) -> char {
    let v = v.min(35);
    if v < 10 {
        (b'0' + v) as char
    } else {
        (b'A' + (v - 10)) as char
    }
}

// ---------------- Data Collector & State ----------------

#[derive(Clone, Default)]
struct WebhookOverride {
    state: Option<u8>,
    headline: Option<String>,
    agent: Option<String>,
    until: Option<Instant>,
}

#[derive(Default)]
struct SharedAiControl {
    monitor: Option<thread::Thread>,
    acked: bool,
    force_resync: bool,
    webhook: WebhookOverride,
}

impl SharedAiControl {
    fn resync(&mut self) {
        self.force_resync = true;
        if let Some(t) = &self.monitor {
            t.unpark();
        }
    }
}

#[derive(Clone)]
pub struct AiMonitorHandle {
    ctrl: Arc<Mutex<SharedAiControl>>,
}

fn apply_control_action(c: &mut SharedAiControl, act: &str) -> bool {
    if !is_ai_action(act) {
        return false;
    }
    c.acked = true;
    if c.webhook.state != Some(AI_STATE_WORKING) {
        c.webhook = WebhookOverride::default();
    }
    c.resync();
    true
}

impl AiMonitorHandle {
    pub fn handle_action(&self, act: &str) -> bool {
        let handled = {
            let mut c = self.ctrl.lock().unwrap_or_else(|e| e.into_inner());
            apply_control_action(&mut c, act)
        };
        if handled && act == "AI_FOCUS_T3" {
            focus_t3_window();
        }
        handled
    }

    pub fn request_resync(&self) {
        let mut c = self.ctrl.lock().unwrap_or_else(|e| e.into_inner());
        c.resync();
    }
}

pub fn is_ai_action(act: &str) -> bool {
    matches!(act, "AI_FOCUS_T3" | "AI_ACK")
}

/// Read the same sources as the monitor, without starting any services or logging thread contents.
pub fn diagnose() -> bool {
    let Some(home) = user_home() else {
        return false;
    };
    let now = today_epoch();
    let t3 = read_t3_db_snapshot(&home, now);
    let native = read_native_codex(&home, now);
    let readable = native.is_some() || t3.codex.is_some() || t3.valid;
    let count =
        |v: Option<&CodexTurns>| v.map_or_else(|| "unavailable".into(), |r| r.running.to_string());
    println!(
        "native={} mirror={} t3_codex={} t3_gemini={} t3_auxiliary_ok={}",
        count(native.as_ref().map(|n| &n.standalone)),
        count(native.as_ref().map(|n| &n.t3_fallback)),
        count(t3.codex.as_ref()),
        t3.agy_running_cnt,
        t3.valid
    );
    let combined = effective_codex(&native.unwrap_or_default(), &t3);
    let rows = scan_quotas(&home, now);
    let (empty, low) = quota_masks(&rows);
    for (idx, row) in rows.iter().enumerate().filter(|(_, row)| row.rem_pct == 0) {
        println!("exhausted={} resets_in={}", QUOTA_NAMES[idx], row.reset_str);
    }
    println!(
        "work_item={:?} exhausted_windows={} low_windows={}",
        t3.work,
        empty.count_ones(),
        low.count_ones()
    );
    println!(
        "codex_active={} pending={} quota_windows={} tokens_available={}",
        combined.running,
        t3.pending_req_kind.is_some(),
        rows.iter().filter(|q| q.rem_pct >= 0).count(),
        scan_usage_summary(&home).is_some()
    );
    readable
}

fn effective_codex(native: &NativeCodex, t3: &T3Snapshot) -> CodexTurns {
    native
        .standalone
        .combined(t3.codex.as_ref().unwrap_or(&native.t3_fallback))
}

fn user_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

mod quota;
use quota::*;

mod usage;
use usage::*;

mod activity;
use activity::*;

#[derive(Default)]
struct Source<T> {
    value: T,
    success: Option<Instant>,
}

impl<T: Default> Source<T> {
    fn record(&mut self, now: Instant, value: Option<T>) {
        if let Some(value) = value {
            self.value = value;
            self.success = Some(now);
        } else if self
            .success
            .is_some_and(|t| now.duration_since(t) >= SOURCE_GRACE)
        {
            self.value = T::default();
            self.success = None;
        }
    }
}

fn resolve_beacon_display(
    cached_db: &T3Snapshot,
    cdx: &CodexTurns,
    lanes: (u8, u8),
    acked: bool,
    hook: &WebhookOverride,
    native_ok: bool,
) -> (u8, u8, u8, bool, String) {
    let (mut agy_st, mut cdx_st) = lanes;
    let t3_ok = cached_db.valid;
    let hook_st = hook.state;
    if let Some(hs) = hook_st {
        match hook.agent.as_deref() {
            Some("codex") if cdx.running == 0 => cdx_st = hs,
            Some("antigravity" | "gemini") if cached_db.agy_running_cnt == 0 => agy_st = hs,
            _ => {}
        }
    }

    let agy_working = agy_st == AI_STATE_WORKING;
    let cdx_working = cdx_st == AI_STATE_WORKING;
    let any_working = agy_working || cdx_working || hook_st == Some(AI_STATE_WORKING);

    let has_pending_req = cached_db.pending_req_kind.is_some();
    let beacon_state = if has_pending_req && !acked {
        AI_STATE_ATTN
    } else if let Some(hs) = hook_st {
        hs
    } else if any_working {
        AI_STATE_WORKING
    } else if !acked && (agy_st == AI_STATE_ATTN || cdx_st == AI_STATE_ATTN) {
        AI_STATE_ATTN
    } else if !acked && (agy_st == AI_STATE_READY || cdx_st == AI_STATE_READY) {
        AI_STATE_READY
    } else {
        AI_STATE_STANDBY
    };

    if acked {
        if agy_st == AI_STATE_READY || agy_st == AI_STATE_ATTN {
            agy_st = AI_STATE_STANDBY;
        }
        if cdx_st == AI_STATE_READY || cdx_st == AI_STATE_ATTN {
            cdx_st = AI_STATE_STANDBY;
        }
    }

    let headline = hook.headline.clone().unwrap_or_else(|| match beacon_state {
        AI_STATE_WORKING => {
            if agy_working && cdx_working {
                "AGY + CODEX RUNNING".into()
            } else if agy_working {
                if cached_db.agy_running_cnt > 1 {
                    format!("ANTIGRAVITY x{} RUNNING", cached_db.agy_running_cnt)
                } else {
                    "ANTIGRAVITY RUNNING".into()
                }
            } else if cdx.running > 1 {
                format!("CODEX x{} RUNNING", cdx.running)
            } else if cdx_working {
                "CODEX RUNNING".into()
            } else {
                "AI RUNNING".into()
            }
        }
        AI_STATE_READY => "TASK READY • TAP TO FOCUS".into(),
        AI_STATE_ATTN => {
            if let Some(ref kind) = cached_db.pending_req_kind {
                if !kind.contains("input") {
                    "APPROVAL REQUIRED • T3".into()
                } else {
                    "WAITING FOR YOUR INPUT".into()
                }
            } else if hook_st == Some(AI_STATE_ATTN) {
                "ATTENTION REQUIRED".into()
            } else if agy_st == AI_STATE_ATTN || cdx_st == AI_STATE_ATTN {
                "RUN FAILED • CHECK APP".into()
            } else {
                "ATTENTION REQUIRED".into()
            }
        }
        _ if !native_ok && !t3_ok => "SOURCES OFFLINE".into(),
        _ if !native_ok && cached_db.codex.is_none() => "CODEX DATA UNAVAILABLE".into(),
        _ if !t3_ok => "T3 DATA UNAVAILABLE".into(),
        _ => "AI STANDBY".into(),
    });

    (beacon_state, agy_st, cdx_st, any_working, headline)
}

fn should_poll_t3_db(
    last_db_sig: Option<&(FileSig, FileSig)>,
    sig: &(FileSig, FileSig),
    native_t3_running: u8,
    t3: &T3Snapshot,
    elapsed_since_poll: Duration,
) -> bool {
    last_db_sig != Some(sig)
        || native_t3_running > 0
        || t3.codex.as_ref().is_some_and(|c| c.running > 0)
        || t3.agy_running_cnt > 0
        || t3.pending_req_kind.is_some()
        || elapsed_since_poll >= DB_IDLE_POLL
}

fn lane_state(running: bool, outcome: TurnOutcome, done: Option<i64>, now: i64) -> (u8, u32) {
    if running {
        return (AI_STATE_WORKING, 0);
    }
    let age = done
        .map(|ep| (now - ep).clamp(0, 604800) as u32)
        .unwrap_or(604800);
    let state = if age > 180 {
        AI_STATE_STANDBY
    } else {
        match outcome {
            TurnOutcome::Failed => AI_STATE_ATTN,
            TurnOutcome::Completed => AI_STATE_READY,
            TurnOutcome::Interrupted | TurnOutcome::None => AI_STATE_STANDBY,
        }
    };
    (state, age)
}

fn focus_t3_window() {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
        SW_RESTORE, SW_SHOW,
    };

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        let mut buf = [0u16; 256];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if len > 0 {
            let title = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
            if title.contains("t3 code") || title.contains("antigravity") {
                let target = lparam as *mut HWND;
                *target = hwnd;
                return 0; // stop
            }
        }
        1
    }

    unsafe {
        let mut found: HWND = std::ptr::null_mut();
        EnumWindows(Some(enum_cb), (&mut found as *mut HWND) as LPARAM);
        if !found.is_null() {
            if IsIconic(found) != 0 {
                ShowWindow(found, SW_RESTORE);
            } else {
                ShowWindow(found, SW_SHOW);
            }
            SetForegroundWindow(found);
        }
    }
}

mod webhook;
use webhook::*;

pub fn start(
    sender: LinkSender,
    stop: Arc<AtomicBool>,
    view: Arc<Mutex<crate::application::SharedState>>,
) -> AiMonitorHandle {
    let ctrl = Arc::new(Mutex::new(SharedAiControl {
        monitor: None,
        acked: false,
        force_resync: true,
        webhook: WebhookOverride::default(),
    }));
    let handle = AiMonitorHandle {
        ctrl: Arc::clone(&ctrl),
    };
    spawn_webhook_server(Arc::clone(&ctrl), Arc::clone(&stop));

    thread::spawn(move || {
        if let Some(home) = user_home() {
            run_monitor(&home, &stop, &ctrl, &view, |batch| sender.publish_ai(batch));
        }
    });
    handle
}

use monolith_bridge::TaskPhase;

const QUOTA_NAMES: [&str; 6] = [
    "CODEX 5H",
    "CODEX 7D",
    "GEMINI 5H",
    "GEMINI 7D",
    "3P 5H",
    "3P 7D",
];

fn quota_masks(rows: &[QuotaRow]) -> (u8, u8) {
    let (mut empty, mut low) = (0, 0);
    for (i, q) in rows.iter().enumerate().take(6) {
        match q.rem_pct {
            0 => empty |= 1 << i,
            1..=15 => low |= 1 << i,
            _ => {}
        }
    }
    (empty, low)
}

#[derive(Default)]
struct Notices {
    last: Option<(TaskPhase, Instant)>,
    exhausted: u8,
    quota_slot: usize,
    hook: Option<Instant>,
}
impl Notices {
    fn on_work_started(&mut self) {
        if matches!(
            self.last,
            Some((TaskPhase::Finished | TaskPhase::Failed, _))
        ) {
            self.last = None;
        }
    }

    fn update(
        &mut self,
        now: Instant,
        exhausted: u8,
        result: Option<TaskPhase>,
        hook: &WebhookOverride,
        acked: bool,
    ) -> Option<TaskPhase> {
        let newly_empty = exhausted & !self.exhausted;
        if newly_empty != 0 {
            self.quota_slot = newly_empty.trailing_zeros() as usize;
        }
        self.exhausted = exhausted;
        let fresh = hook.until.is_some() && self.hook != hook.until;
        self.hook = hook.until;
        let notice = match (fresh, hook.state) {
            (true, Some(AI_STATE_READY)) => Some(TaskPhase::Finished),
            (true, Some(AI_STATE_ATTN)) => Some(TaskPhase::Alert),
            (true, Some(AI_STATE_WORKING)) => {
                self.last = None;
                None
            }
            _ if result == Some(TaskPhase::Failed) => result,
            _ if newly_empty != 0 => Some(TaskPhase::Quota),
            _ => result,
        };
        if let Some(p) = notice {
            self.last = Some((p, now));
        }
        self.last = self.last.filter(|(p, t)| {
            !acked
                && (*p != TaskPhase::Quota || exhausted & (1 << self.quota_slot) != 0)
                && now.saturating_duration_since(*t).as_secs()
                    < if *p == TaskPhase::Finished { 6 } else { 12 }
        });
        self.last.map(|(p, _)| p)
    }
}

fn run_monitor(
    home: &Path,
    stop: &AtomicBool,
    ctrl: &Mutex<SharedAiControl>,
    view: &Mutex<crate::application::SharedState>,
    mut publish: impl FnMut(Vec<(usize, wire::Command)>),
) {
    ctrl.lock().unwrap_or_else(|e| e.into_inner()).monitor = Some(thread::current());
    let mut last_frames: Vec<wire::Command> = Vec::new();
    // Fixture tests must never replace an interactive desktop's feed.
    let feed = (!cfg!(test))
        .then(monolith_bridge::ActivityFeed::start)
        .flatten();
    let task_feed = (!cfg!(test))
        .then(monolith_bridge::TaskFeed::start)
        .flatten();
    let mut notices = Notices::default();
    let mut last_heavy_scan = Instant::now() - Duration::from_secs(60);
    let mut cached_quotas = [
        QuotaRow::default(),
        QuotaRow::default(),
        QuotaRow::default(),
        QuotaRow::default(),
        QuotaRow::default(),
        QuotaRow::default(),
    ];
    let mut cached_usage = UsageDigest::default();
    let mut readers = Readers::default();
    let mut native = Source::<NativeCodex>::default();
    let mut t3 = Source::<T3Snapshot>::default();
    let mut last_db_sig = None;
    let mut last_db_poll = Instant::now() - HEARTBEAT;
    let mut last_heartbeat = last_db_poll;
    let mut last_full = Instant::now() - Duration::from_secs(60);
    let mut usage_sig = None;
    let mut fallback_work_since: Option<Instant> = None;
    let mut prev_working = false;
    let mut last_seen_done_ep: i64 = 0;
    let mut last_seen_req_ep: i64 = 0;

    while !stop.load(Ordering::Acquire) {
        let now_inst = Instant::now();
        let now_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let requested = ctrl.lock().unwrap_or_else(|e| e.into_inner()).force_resync;
        let need_heavy =
            requested || now_inst.duration_since(last_heavy_scan) >= Duration::from_secs(5);
        if need_heavy {
            last_heavy_scan = now_inst;
            cached_quotas = scan_quotas(home, now_epoch);
            let key = (
                file_sig(&monolith_ai::t3(home).join("userdata/usage-summary-cache-v1.json")),
                local_today_days(),
            );
            if usage_sig.as_ref() != Some(&key) {
                cached_usage = scan_usage_summary(home).unwrap_or_default();
                usage_sig = Some(key);
            } else if cached_usage.expires_at != 0 && now_epoch > cached_usage.expires_at {
                cached_usage = UsageDigest::default();
            }
        }

        // WAL timestamps can be delayed on Windows while the writer keeps
        // a handle open. Poll actual turn state independently of file dates.
        native.record(now_inst, readers.native(home, now_epoch));
        let sig = t3_db_signature(home);
        if requested
            || should_poll_t3_db(
                last_db_sig.as_ref(),
                &sig,
                native.value.t3_fallback.running,
                &t3.value,
                now_inst.duration_since(last_db_poll),
            )
        {
            let snapshot = readers.t3(home, now_epoch);
            // A schema change in Gemini or approvals must not suppress a valid Codex projection.
            let valid = snapshot.valid || snapshot.codex.is_some();
            t3.record(now_inst, valid.then_some(snapshot));
            if valid {
                last_db_sig = Some(sig);
            }
            last_db_poll = now_inst;
        }
        let cached_db = &t3.value;
        // T3 writes the same run to both databases. Never add its
        // native mirror to a successful T3 projection.
        let cdx = effective_codex(&native.value, cached_db);
        let agy_working = cached_db.agy_running_cnt > 0;
        let cdx_working = cdx.running > 0;
        let db_start_ep = cached_db
            .agy_started_epoch
            .into_iter()
            .chain(cdx.started)
            .min();
        let (agy_st, agy_age) = lane_state(
            agy_working,
            cached_db.agy_last_outcome,
            cached_db.agy_last_done_epoch,
            now_epoch,
        );
        let (cdx_st, cdx_age) = lane_state(cdx_working, cdx.outcome, cdx.last_result, now_epoch);

        let (exhausted, low) = quota_masks(&cached_quotas);

        let latest_done_ep = cached_db
            .agy_last_done_epoch
            .unwrap_or(0)
            .max(cdx.last_result.unwrap_or(0));
        let cur_req_ep = cached_db.pending_req_epoch.unwrap_or(0);
        let any_working_raw = agy_working || cdx_working;
        let started_working = any_working_raw && !prev_working;
        let result = (latest_done_ep > last_seen_done_ep
            && (0..=5).contains(&(now_epoch - latest_done_ep)))
        .then(|| {
            let outcome = if cdx.last_result == Some(latest_done_ep) {
                cdx.outcome
            } else {
                cached_db.agy_last_outcome
            };
            match outcome {
                TurnOutcome::Failed => Some(TaskPhase::Failed),
                TurnOutcome::Completed => Some(TaskPhase::Finished),
                TurnOutcome::Interrupted | TurnOutcome::None => None,
            }
        })
        .flatten();
        if started_working {
            notices.on_work_started();
        }
        let new_event = exhausted & !notices.exhausted != 0
            || started_working
            || (latest_done_ep > last_seen_done_ep && result.is_some())
            || (cur_req_ep > last_seen_req_ep && cur_req_ep > 0);
        if latest_done_ep > last_seen_done_ep {
            last_seen_done_ep = latest_done_ep;
        }
        if cur_req_ep > last_seen_req_ep {
            last_seen_req_ep = cur_req_ep;
        }

        let (acked, force, hook) = {
            let mut c = ctrl.lock().unwrap_or_else(|e| e.into_inner());
            if c.webhook.until.map_or(false, |u| now_inst > u) {
                c.webhook = WebhookOverride::default();
            }
            let f = std::mem::take(&mut c.force_resync);
            if new_event {
                c.acked = false;
            }
            (c.acked, f, c.webhook.clone())
        };

        let (mut beacon_state, agy_st, cdx_st, any_working, mut headline) = resolve_beacon_display(
            cached_db,
            &cdx,
            (agy_st, cdx_st),
            acked,
            &hook,
            native.success.is_some(),
        );
        // A webhook can be the only signal for a lane. Never count a T3 mirror twice.
        let notice = notices.update(now_inst, exhausted, result, &hook, acked);
        let codex = cdx.running.max(u8::from(cdx_st == AI_STATE_WORKING));
        let gemini = cached_db
            .agy_running_cnt
            .max(u8::from(agy_st == AI_STATE_WORKING));
        let active_cnt = codex.saturating_add(gemini).max(u8::from(any_working));
        let phase = if let Some(req) = cached_db.pending_req_kind.as_deref().filter(|_| !acked) {
            if req.contains("input") {
                headline = "WAITING FOR YOUR INPUT".into();
                TaskPhase::Input
            } else {
                headline = "APPROVAL REQUIRED • T3".into();
                TaskPhase::Approval
            }
        } else if let Some(p) =
            notice.filter(|p| !any_working || matches!(p, TaskPhase::Alert | TaskPhase::Quota))
        {
            if p == TaskPhase::Quota {
                beacon_state = AI_STATE_ATTN;
                let idx = notices.quota_slot;
                let name = QUOTA_NAMES[idx];
                headline = format!("{name} EMPTY {}", cached_quotas[idx].reset_str);
            } else if p == TaskPhase::Failed {
                beacon_state = AI_STATE_ATTN;
                headline = "FAILED / INTERRUPTED".into();
            }
            p
        } else if any_working {
            let work = cached_db.work.unwrap_or(TaskPhase::Running);
            if hook.headline.is_none() && beacon_state == AI_STATE_WORKING {
                if active_cnt > 1
                    && (work != TaskPhase::Running || (codex > 0 && gemini > 0 && active_cnt > 2))
                {
                    headline = format!("CDX x{codex} + AGY x{gemini}");
                } else if matches!(work, TaskPhase::Thinking | TaskPhase::Executing) {
                    headline = format!(
                        "{} {}",
                        if codex > 0 { "CODEX" } else { "GEMINI" },
                        if work == TaskPhase::Thinking {
                            "THINKING"
                        } else {
                            "EXECUTING"
                        }
                    );
                }
            }
            work
        } else if !cached_db.valid && native.success.is_none() && hook.state.is_none() {
            TaskPhase::Offline
        } else {
            TaskPhase::Idle
        };
        if let Some(f) = &task_feed {
            f.publish(monolith_bridge::Tasks {
                phase,
                codex,
                gemini,
                exhausted,
                low,
            });
        }
        if any_working {
            if !prev_working {
                fallback_work_since = Some(now_inst);
            }
        } else {
            fallback_work_since = None;
        }
        prev_working = any_working;
        let run_sec = if any_working {
            if let Some(ep) = db_start_ep {
                (now_epoch - ep).max(0).min(86_400) as u32
            } else {
                fallback_work_since
                    .map(|s| s.elapsed().as_secs() as u32)
                    .unwrap_or(0)
            }
        } else {
            0
        };

        let agy_model_name = cached_db
            .agy_live_model
            .as_deref()
            .unwrap_or(&cached_usage.latest_agy_model);
        let cdx_model_name = cdx
            .model
            .as_deref()
            .unwrap_or(&cached_usage.latest_cdx_model);

        let agy_model_name = if agy_model_name.is_empty() {
            "--"
        } else {
            agy_model_name
        };
        let cdx_model_name = if cdx_model_name.is_empty() {
            "--"
        } else {
            cdx_model_name
        };
        let mut frames = Vec::with_capacity(FRAME_COUNT);
        let today_p = &cached_usage.periods[2];
        let usage = if cached_usage.expires_at == 0 {
            "暂无用量数据".into()
        } else {
            format!(
                "{} tokens    /    {} 次会话    /    USD {:.2}",
                today_p.total_tokens,
                today_p.sessions,
                today_p.cost_cents as f64 / 100.
            )
        };
        if let Some(feed) = &feed {
            feed.publish(monolith_bridge::Activity {
                active: active_cnt,
                seconds: run_sec,
                attention: beacon_state == AI_STATE_ATTN,
                tokens: (cached_usage.expires_at > now_epoch).then_some(today_p.total_tokens),
            });
        }
        let rows: Arc<[String]> = vec![
            headline.to_string(),
            format!("{}    /    {} s", active_cnt, run_sec),
            agy_model_name.to_string(),
            cdx_model_name.to_string(),
            usage,
            cached_quotas
                .iter()
                .map(|q| {
                    if q.rem_pct < 0 {
                        format!("{} —", q.label)
                    } else {
                        format!("{} {}% {}", q.label, q.rem_pct, q.reset_str)
                    }
                })
                .collect::<Vec<_>>()
                .join("    "),
        ]
        .into();
        {
            let mut st = view.lock().unwrap_or_else(|e| e.into_inner());
            st.ai_running = any_working;
            st.ai_seen = Some(now_inst);
            st.ai_phase = phase;
            st.ai_rows = rows;
        }
        frames.push(wire::Command::AiBeacon {
            state: beacon_state,
            active: active_cnt,
            run_sec,
            agy_state: agy_st,
            agy_age: if hook
                .agent
                .as_deref()
                .is_some_and(|a| matches!(a, "gemini" | "antigravity"))
            {
                0
            } else {
                agy_age
            },
            cdx_state: cdx_st,
            cdx_age: if hook.agent.as_deref() == Some("codex") {
                0
            } else {
                cdx_age
            },
            today_k: today_p.total_tokens / 1000,
            cost_cents: today_p.cost_cents,
            agy_model: agy_model_name.to_string(),
            cdx_model: cdx_model_name.to_string(),
            headline: headline.clone(),
        });

        for (idx, q) in cached_quotas.iter().enumerate() {
            frames.push(wire::Command::AiQuota {
                slot: idx as u8,
                provider: q.provider,
                rem_pct: q.rem_pct,
                pace_pct: q.pace_pct,
                reset_str: q.reset_str.clone(),
                label: q.label.clone(),
            });
        }

        for (pi, p) in cached_usage.periods.iter().enumerate() {
            let data = (cached_usage.expires_at != 0).then(|| wire::AiUsageData {
                total_k: p.total_tokens / 1000,
                agy_k: p.agy_tokens / 1000,
                cdx_k: p.codex_tokens / 1000,
                in_k: p.input_tokens / 1000,
                cache_k: p.cache_tokens / 1000,
                out_k: p.output_tokens / 1000,
                sessions: p.sessions,
                cost_cents: p.cost_cents,
                saved_cents: p.saved_cents,
            });
            frames.push(wire::Command::AiUsage {
                period: pi as u8,
                data,
            });
        }

        for idx in 0..3 {
            if let Some((prov, tk, cost, pct, name)) = cached_usage.models.get(idx) {
                frames.push(wire::Command::AiModel {
                    idx: idx as u8,
                    provider: *prov,
                    tok_k: tk / 1000,
                    cost_cents: *cost,
                    pct: *pct,
                    name: name.clone(),
                });
            } else {
                frames.push(wire::Command::AiModel {
                    idx: idx as u8,
                    provider: 0,
                    tok_k: 0,
                    cost_cents: 0,
                    pct: 0,
                    name: "--".into(),
                });
            }
        }

        if cached_usage.curve_agy.len() == 30 && cached_usage.heat_98.len() == 98 {
            frames.push(wire::Command::AiHist(Some(wire::AiHistData {
                curve_agy: cached_usage.curve_agy.clone(),
                curve_cdx: cached_usage.curve_cdx.clone(),
                heat_98: cached_usage.heat_98.clone(),
                months: cached_usage.months.clone(),
            })));
        } else {
            frames.push(wire::Command::AiHist(None));
        }

        debug_assert_eq!(frames.len(), FRAME_COUNT);
        let full = force || now_inst.duration_since(last_full) >= Duration::from_secs(60);
        let beat = now_inst.duration_since(last_heartbeat) >= HEARTBEAT;
        let batch: Vec<_> = frames
            .iter()
            .enumerate()
            .filter(|(i, s)| full || (*i == 0 && beat) || last_frames.get(*i) != Some(*s))
            .map(|(i, s)| (i, s.clone()))
            .collect();
        if !batch.is_empty() {
            publish(batch);
        }
        if full {
            last_full = now_inst;
        }
        if beat || full {
            last_heartbeat = now_inst;
        }
        last_frames = frames;

        // Keep the one-second sampling cadence without ten timer wakes.
        // Explicit resync, USB reconnect and webhook notifications unpark us.
        let deadline = now_inst + Duration::from_secs(1);
        while !stop.load(Ordering::Acquire)
            && !ctrl.lock().unwrap_or_else(|e| e.into_inner()).force_resync
        {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                break;
            }
            thread::park_timeout(wait);
        }
    }
}

#[cfg(test)]
mod tests;
