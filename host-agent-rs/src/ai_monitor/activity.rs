use super::*;
use monolith_ai::sqlite::Db;
#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct FileSig {
    len: u64,
    mtime_ms: u128,
}

pub(super) fn file_sig(path: &Path) -> FileSig {
    fs::File::open(path)
        .and_then(|f| f.metadata())
        .or_else(|_| fs::metadata(path))
        .ok()
        .map(|md| {
            let mtime_ms = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            FileSig {
                len: md.len(),
                mtime_ms,
            }
        })
        .unwrap_or_default()
}

pub(super) fn t3_db_signature(home: &Path) -> (FileSig, FileSig) {
    let ud = monolith_ai::t3(home).join("userdata");
    (
        file_sig(&ud.join("statev2.sqlite")),
        file_sig(&ud.join("statev2.sqlite-wal")),
    )
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TurnOutcome {
    #[default]
    None,
    Completed,
    Failed,
    Interrupted,
}

#[derive(Default, Clone)]
pub(super) struct T3Snapshot {
    pub(super) work: Option<monolith_bridge::TaskPhase>,
    pub(super) valid: bool,
    // None means unavailable. A successful empty query means T3 is idle.
    pub(super) codex: Option<CodexTurns>,
    pub(super) agy_running_cnt: u8,
    pub(super) agy_started_epoch: Option<i64>,
    pub(super) agy_last_done_epoch: Option<i64>,
    pub(super) agy_last_outcome: TurnOutcome,
    pub(super) agy_live_model: Option<String>,
    pub(super) pending_req_kind: Option<String>,
    pub(super) pending_req_epoch: Option<i64>,
}

fn extract_run_model(payload_json: &str) -> Option<String> {
    let root = JsonParser::parse(payload_json)?;
    let model = root
        .get("modelSelection")
        .and_then(|m| m.get("model"))
        .and_then(|v| v.as_str())?;
    let clean = sanitize_field(model, 20);
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn extract_run_started_epoch(payload_json: &str, fallback_iso: &str) -> Option<i64> {
    if let Some(root) = JsonParser::parse(payload_json) {
        if let Some(s) = root.get("startedAt").and_then(|v| v.as_str()) {
            if let Some(ep) = parse_iso8601_utc(s) {
                return Some(ep);
            }
        }
    }
    parse_iso8601_utc(fallback_iso)
}

/// Reuse SQLite's page cache on this thread only. No open statement or
/// transaction survives a sample. Periodically release Windows file handles.
#[derive(Default)]
pub(super) struct Readers {
    t3: Option<(Instant, Db)>,
    native: Option<(Instant, Db)>,
}
fn connection(slot: &mut Option<(Instant, Db)>, open: impl FnOnce() -> Option<Db>) -> Option<&Db> {
    if slot
        .as_ref()
        .is_some_and(|(since, _)| since.elapsed() >= Duration::from_secs(30))
    {
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some((Instant::now(), open()?));
    }
    slot.as_ref().map(|(_, db)| db)
}
impl Readers {
    pub(super) fn t3(&mut self, home: &Path, now: i64) -> T3Snapshot {
        let path = monolith_ai::t3(home).join("userdata/statev2.sqlite");
        if !path.is_file() {
            self.t3 = None;
            return T3Snapshot::default();
        }
        let Some(db) = connection(&mut self.t3, || Db::monitor(&path, 250)) else {
            return T3Snapshot::default();
        };
        let snapshot = scan_t3(db, now);
        if !snapshot.valid || snapshot.codex.is_none() {
            self.t3 = None;
        }
        snapshot
    }
    pub(super) fn native(&mut self, home: &Path, now: i64) -> Option<NativeCodex> {
        let dir = monolith_ai::codex(home);
        let history = dir.join("thread_history_1.sqlite");
        let state = dir.join("state_5.sqlite");
        if !history.is_file() || !state.is_file() {
            self.native = None;
            return None;
        }
        let db = connection(&mut self.native, || {
            let db = Db::monitor(&history, 100)?;
            db.attach_desktop(&state)?;
            Some(db)
        })?;
        let snapshot = scan_native(db, now);
        if snapshot.is_none() {
            self.native = None;
        }
        snapshot
    }
}
pub(super) fn read_t3_db_snapshot(home: &Path, now: i64) -> T3Snapshot {
    Readers::default().t3(home, now)
}
fn scan_t3(db: &Db, now_epoch: i64) -> T3Snapshot {
    let mut snap = T3Snapshot::default();
    // Q1: Authoritative active running Antigravity/Gemini runs.
    // Never cap with ASC LIMIT before freshness filtering, or stale zombie rows
    // can crowd out live runs. Exclude archived/deleted threads and runs
    // superseded by a later finished ordinal in the same thread.
    let mut newest_agy_running: Option<i64> = None;
    let q1_ok = db.query(
            "SELECT r.provider, r.requested_at, r.payload_json \
             FROM orchestration_v2_projection_runs r \
             LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id = r.thread_id \
             WHERE (r.provider LIKE 'antigravity%' OR r.provider LIKE 'gemini%') \
               AND r.status IN ('starting', 'preparing', 'running', 'waiting', 'inProgress') \
               AND (t.thread_id IS NULL OR (t.archived_at IS NULL AND t.deleted_at IS NULL)) \
               AND NOT EXISTS ( \
                   SELECT 1 FROM orchestration_v2_projection_runs n \
                   WHERE n.thread_id = r.thread_id AND n.ordinal > r.ordinal \
                     AND (n.completed_at IS NOT NULL OR n.status IN ('completed', 'failed', 'cancelled', 'interrupted')) \
               )",
            |stmt| {
                let req_s = stmt.text(1).unwrap_or_default();
                let payload_s = stmt.text(2).unwrap_or_default();
                let Some(start_ep) = extract_run_started_epoch(&payload_s, &req_s) else {
                    return;
                };
                // Guard against stale zombie rows older than 12 hours
                if now_epoch - start_ep > 12 * 3600 || start_ep > now_epoch + 120 {
                    return;
                }
                let model = extract_run_model(&payload_s);
                snap.agy_running_cnt = snap.agy_running_cnt.saturating_add(1);
                if snap.agy_started_epoch.map_or(true, |cur| start_ep < cur) {
                    snap.agy_started_epoch = Some(start_ep);
                }
                if model.is_some()
                    && (snap.agy_live_model.is_none()
                        || newest_agy_running.map_or(true, |cur| start_ep > cur))
                {
                    snap.agy_live_model = model;
                    newest_agy_running = Some(start_ep);
                }
            },
        );

    // Timestamp strings can include offsets or be malformed. Stream candidates
    // without a text sort or LIMIT. Retain only the winner and decode its model once.
    let mut latest_done = None;
    let mut latest_payload = None;
    let q2_ok = db.query(
        "SELECT r.completed_at, r.status, r.payload_json
             FROM orchestration_v2_projection_runs r
             LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id = r.thread_id
             WHERE (r.provider LIKE 'antigravity%' OR r.provider LIKE 'gemini%')
               AND r.status IN ('completed','failed','interrupted')
               AND r.completed_at IS NOT NULL
               AND t.archived_at IS NULL AND t.deleted_at IS NULL",
        |stmt| {
            let Some(done) = stmt.text(0).and_then(|s| parse_utc_instant(&s)) else {
                return;
            };
            if done.0 > now_epoch + 120 || latest_done.is_some_and(|cur| done <= cur) {
                return;
            }
            latest_done = Some(done);
            snap.agy_last_done_epoch = Some(done.0);
            snap.agy_last_outcome = match stmt.text(1).as_deref() {
                Some("completed") => TurnOutcome::Completed,
                Some("failed") => TurnOutcome::Failed,
                Some("interrupted") => TurnOutcome::Interrupted,
                _ => TurnOutcome::None,
            };
            if snap.agy_running_cnt == 0 {
                latest_payload = stmt.text(2);
            }
        },
    );
    if snap.agy_running_cnt == 0 {
        snap.agy_live_model = latest_payload.as_deref().and_then(extract_run_model);
    }

    let mut latest_request = None;
    let mut request = |stmt: &monolith_ai::sqlite::Row| {
        let Some(created) = stmt.text(1).and_then(|s| parse_utc_instant(&s)) else {
            return;
        };
        if created.0 > now_epoch + 120
            || now_epoch - created.0 > 12 * 3600
            || latest_request.is_some_and(|cur| created <= cur)
        {
            return;
        }
        latest_request = Some(created);
        snap.pending_req_kind = stmt.text(0);
        snap.pending_req_epoch = Some(created.0);
    };
    let q3_ok = db.query(
        "SELECT q.kind,q.created_at FROM orchestration_v2_projection_runtime_requests q
         JOIN orchestration_v2_projection_threads t ON t.thread_id=q.thread_id
         WHERE q.status='pending' AND q.resolved_at IS NULL AND q.kind <> 'auth_refresh'
           AND t.archived_at IS NULL AND t.deleted_at IS NULL",
        &mut request,
    ) || db.query(
        "SELECT kind, created_at FROM orchestration_v2_projection_runtime_requests
             WHERE resolved_at IS NULL AND kind <> 'auth_refresh'",
        request,
    );

    // T3 owns the lifecycle of these runs, including failures before a
    // provider turn is created. Only the latest run in each thread counts.
    let mut codex = CodexTurns::default();
    let codex_ok = db.query(
            "SELECT r.status, r.requested_at, r.completed_at,
                    json_extract(r.payload_json, '$.startedAt'),
                    json_extract(r.payload_json, '$.modelSelection.model')
             FROM orchestration_v2_projection_threads t
             JOIN orchestration_v2_projection_runs r ON r.thread_id = t.thread_id
              AND r.ordinal = (SELECT MAX(n.ordinal) FROM orchestration_v2_projection_runs n
                               WHERE n.thread_id = t.thread_id AND n.status <> 'queued')
             WHERE t.archived_at IS NULL AND t.deleted_at IS NULL
               AND r.provider LIKE 'codex%'
               AND r.status IN ('starting', 'preparing', 'running', 'waiting', 'inProgress', 'completed', 'failed', 'interrupted')
               AND json_extract(r.payload_json, '$.delegatedTaskId') IS NULL
             ORDER BY r.requested_at DESC",
            |stmt| {
                let Some(status) = stmt.text(0) else {
                    return;
                };
                let epoch =
                    |col| stmt.text(col).and_then(|s| parse_iso8601_utc(&s));
                let Some(start) = epoch(3).or_else(|| epoch(1)) else {
                    return;
                };
                codex.observe(
                    now_epoch,
                    &status,
                    start,
                    epoch(2),
                    stmt.text(4),
                );
            },
        );
    // This table is optional on older T3 installations. Never read item contents.
    if snap.agy_running_cnt > 0 || codex.running > 0 {
        db.query("SELECT (SELECT i.type FROM orchestration_v2_projection_turn_items i
                   WHERE i.thread_id=r.thread_id AND i.run_id=r.run_id
                     AND i.status IN ('pending','running','waiting') AND i.status='running'
                     AND i.type IN ('reasoning','command_execution','dynamic_tool','file_change','web_search','mcp_tool_call')
                   ORDER BY i.ordinal DESC LIMIT 1), r.requested_at
                  FROM orchestration_v2_projection_runs r
                  JOIN orchestration_v2_projection_threads t ON r.thread_id=t.thread_id
                  WHERE t.archived_at IS NULL AND t.deleted_at IS NULL AND r.completed_at IS NULL
                    AND (r.provider LIKE 'codex%' OR r.provider LIKE 'gemini%' OR r.provider LIKE 'antigravity%')
                    AND r.status IN ('running','inProgress','waiting')
                    AND json_extract(r.payload_json,'$.delegatedTaskId') IS NULL
                    AND r.ordinal=(SELECT MAX(n.ordinal) FROM orchestration_v2_projection_runs n
                                   WHERE n.thread_id=r.thread_id AND n.status <> 'queued')",
                  |s| {
                    use monolith_bridge::TaskPhase::*;
                    if !s.text(1).and_then(|v| parse_iso8601_utc(&v)).is_some_and(|at| (now_epoch-43200..=now_epoch+5).contains(&at)) {return;}
                    match s.text(0).as_deref() {
                        Some("reasoning") if snap.work.is_none() => snap.work=Some(Thinking),
                        Some("command_execution" | "dynamic_tool" | "file_change" | "web_search" | "mcp_tool_call") => snap.work=Some(Executing),
                        _=>{}
                    }
                  });
    }
    snap.codex = codex_ok.then_some(codex);
    snap.valid = q1_ok && q2_ok && q3_ok;
    snap
}

#[derive(Default, Debug, Clone)]
pub(super) struct CodexTurns {
    pub(super) running: u8,
    pub(super) started: Option<i64>,
    pub(super) last_result: Option<i64>,
    pub(super) outcome: TurnOutcome,
    pub(super) model: Option<String>,
    newest_running: Option<i64>,
}

#[derive(Default)]
pub(super) struct NativeCodex {
    pub(super) standalone: CodexTurns,
    pub(super) t3_fallback: CodexTurns,
}

// Legacy top-level turns can lack thread_source. Explicitly exclude spawned
// agents even when their originator is inherited from a user session.
const NATIVE_TURNS: &str = "
SELECT t.status, t.started_at, t.completed_at, s.model, s.originator
FROM desktop.threads AS s
JOIN main.thread_turns AS t ON t.thread_id = s.id
WHERE (s.originator IN ('Codex Desktop', 'T3 Code')
       OR s.originator COLLATE NOCASE IN ('codex_cli_rs', 'Codex CLI', 'codex_cli', 'codex_exec')
       OR s.source IN ('cli', 'exec'))
  AND (s.thread_source = 'user' OR s.thread_source IS NULL)
  AND COALESCE(s.source, '') NOT LIKE '%subagent%'
  AND s.archived = 0
  AND t.rollout_ordinal = (SELECT MAX(r.rollout_ordinal)
      FROM main.thread_turns AS r WHERE r.thread_id = s.id)
ORDER BY COALESCE(t.completed_at, t.started_at) DESC";

impl CodexTurns {
    // Combine disjoint sources. Keep elapsed time from the oldest active run,
    // the model from the newest active run, and the last finished run's result.
    pub(super) fn combined(&self, other: &Self) -> Self {
        let newest_running = self.newest_running.max(other.newest_running);
        let result = if other.last_result > self.last_result {
            other
        } else {
            self
        };
        let live = if other.newest_running > self.newest_running {
            other
        } else {
            self
        };
        Self {
            running: self.running.saturating_add(other.running),
            started: self.started.into_iter().chain(other.started).min(),
            last_result: result.last_result,
            outcome: result.outcome,
            model: if newest_running.is_some() {
                live
            } else {
                result
            }
            .model
            .clone(),
            newest_running,
        }
    }

    pub(super) fn observe(
        &mut self,
        now: i64,
        state: &str,
        start: i64,
        end: Option<i64>,
        model: Option<String>,
    ) {
        let model = model
            .map(|s| sanitize_field(&s, 20))
            .filter(|s| !s.is_empty());
        match state {
            state
                if monolith_ai::working(state)
                    && end.is_none()
                    && (now - 43200..=now + 5).contains(&start) =>
            {
                if Some(start) > self.newest_running {
                    self.model = model;
                    self.newest_running = Some(start);
                }
                self.running = self.running.saturating_add(1);
                self.started = Some(self.started.map_or(start, |v| v.min(start)));
            }
            "completed" | "failed" | "interrupted" => {
                if let Some(ep) =
                    end.filter(|&v| v >= start && v <= now + 5 && v > self.last_result.unwrap_or(0))
                {
                    self.last_result = Some(ep);
                    self.outcome = match state {
                        "completed" => TurnOutcome::Completed,
                        "failed" => TurnOutcome::Failed,
                        "interrupted" => TurnOutcome::Interrupted,
                        _ => TurnOutcome::None,
                    };
                    if self.running == 0 {
                        self.model = model;
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn read_native_codex(home: &Path, now: i64) -> Option<NativeCodex> {
    Readers::default().native(home, now)
}
fn scan_native(db: &Db, now: i64) -> Option<NativeCodex> {
    let mut result = NativeCodex::default();
    let ok = db.query(NATIVE_TURNS, |row| {
        let Some(status) = row.text(0) else {
            return;
        };
        let Some(start) = row.text(1).and_then(|v| v.parse().ok()) else {
            return;
        };
        let end = row.text(2).and_then(|v| v.parse().ok());
        let source = if row.text(4).as_deref() == Some("T3 Code") {
            &mut result.t3_fallback
        } else {
            &mut result.standalone
        };
        source.observe(now, &status, start, end, row.text(3));
    });
    ok.then_some(result)
}
