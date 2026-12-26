use super::*;
// ---------------- Native Windows winsqlite3.dll Read-Only T3 State Reader ----------------

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_URI: c_int = 0x0000_0040;
const SQLITE_OPEN_NOMUTEX: c_int = 0x0000_8000;

struct WinSqliteApi {
    open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
    close_v2: unsafe extern "C" fn(*mut c_void) -> c_int,
    busy_timeout: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    prepare_v2: unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        c_int,
        *mut *mut c_void,
        *mut *const c_char,
    ) -> c_int,
    step: unsafe extern "C" fn(*mut c_void) -> c_int,
    column_text: unsafe extern "C" fn(*mut c_void, c_int) -> *const u8,
    column_bytes: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
}

static WIN_SQLITE: OnceLock<Option<WinSqliteApi>> = OnceLock::new();

fn sqlite_api() -> Option<&'static WinSqliteApi> {
    WIN_SQLITE
        .get_or_init(|| unsafe {
            use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
            let wide: Vec<u16> = "winsqlite3.dll\0".encode_utf16().collect();
            let hmod = LoadLibraryW(wide.as_ptr());
            if hmod.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal) => {{
                    let p = GetProcAddress(hmod, concat!($name, "\0").as_ptr());
                    if p.is_none() {
                        return None;
                    }
                    std::mem::transmute(p.unwrap())
                }};
            }
            Some(WinSqliteApi {
                open_v2: sym!("sqlite3_open_v2"),
                close_v2: sym!("sqlite3_close_v2"),
                busy_timeout: sym!("sqlite3_busy_timeout"),
                prepare_v2: sym!("sqlite3_prepare_v2"),
                step: sym!("sqlite3_step"),
                column_text: sym!("sqlite3_column_text"),
                column_bytes: sym!("sqlite3_column_bytes"),
                finalize: sym!("sqlite3_finalize"),
            })
        })
        .as_ref()
}

unsafe fn sqlite_col_str(api: &WinSqliteApi, stmt: *mut c_void, col: c_int) -> Option<String> {
    let ptr = (api.column_text)(stmt, col);
    if ptr.is_null() {
        return None;
    }
    let len = (api.column_bytes)(stmt, col).max(0) as usize;
    let slice = std::slice::from_raw_parts(ptr, len);
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn sqlite_uri_for_path(path: &Path) -> Option<CString> {
    let raw = path.to_str()?;
    let mut uri = String::from("file:///");
    for ch in raw.chars() {
        match ch {
            '\\' => uri.push('/'),
            '%' => uri.push_str("%25"),
            '?' => uri.push_str("%3F"),
            '#' => uri.push_str("%23"),
            ' ' => uri.push_str("%20"),
            _ => uri.push(ch),
        }
    }
    uri.push_str("?mode=ro");
    CString::new(uri).ok()
}

#[derive(Default, Clone, PartialEq, Eq)]
pub(super) struct FileSig {
    len: u64,
    mtime_ms: u128,
}

pub(super) fn file_sig(path: &Path) -> FileSig {
    fs::metadata(path)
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

#[derive(Default, Clone)]
pub(super) struct T3Snapshot {
    pub(super) valid: bool,
    // None means unavailable. A successful empty query means T3 is idle.
    pub(super) codex: Option<CodexTurns>,
    pub(super) agy_running_cnt: u8,
    pub(super) agy_started_epoch: Option<i64>,
    pub(super) agy_last_done_epoch: Option<i64>,
    pub(super) agy_last_failed: bool,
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

unsafe fn sqlite_query<F: FnMut(*mut c_void)>(
    api: &WinSqliteApi,
    db: *mut c_void,
    sql: &str,
    mut on_row: F,
) -> bool {
    let Ok(c_sql) = CString::new(sql) else {
        return false;
    };
    let mut stmt: *mut c_void = std::ptr::null_mut();
    let prc = (api.prepare_v2)(db, c_sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut());
    if prc != SQLITE_OK || stmt.is_null() {
        return false;
    }
    let ok = loop {
        let src = (api.step)(stmt);
        if src == SQLITE_ROW {
            on_row(stmt);
        } else {
            break src == 101; // SQLITE_DONE, never treat BUSY or IOERR as empty results
        }
    };
    (api.finalize)(stmt);
    ok
}

pub(super) fn read_t3_db_snapshot(home: &Path, now_epoch: i64) -> T3Snapshot {
    let mut snap = T3Snapshot::default();
    let db_path = monolith_ai::t3(home)
        .join("userdata")
        .join("statev2.sqlite");
    if !db_path.is_file() {
        return snap;
    }
    let Some(api) = sqlite_api() else {
        return snap;
    };
    let Some(uri) = sqlite_uri_for_path(&db_path) else {
        return snap;
    };

    unsafe {
        let mut db: *mut c_void = std::ptr::null_mut();
        let rc = (api.open_v2)(
            uri.as_ptr(),
            &mut db,
            SQLITE_OPEN_READONLY | SQLITE_OPEN_URI | SQLITE_OPEN_NOMUTEX,
            std::ptr::null(),
        );
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                (api.close_v2)(db);
            }
            return snap;
        }

        (api.busy_timeout)(db, 250);

        // Q1: Authoritative active running Antigravity/Gemini runs.
        // Never cap with ASC LIMIT before freshness filtering, or stale zombie rows
        // can crowd out live runs. Exclude archived/deleted threads and runs
        // superseded by a later finished ordinal in the same thread.
        let mut newest_agy_running: Option<i64> = None;
        let q1_ok = sqlite_query(
            api,
            db,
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
                let req_s = sqlite_col_str(api, stmt, 1).unwrap_or_default();
                let payload_s = sqlite_col_str(api, stmt, 2).unwrap_or_default();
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
        let q2_ok = sqlite_query(
            api,
            db,
            "SELECT r.completed_at, r.status, r.payload_json
             FROM orchestration_v2_projection_runs r
             LEFT JOIN orchestration_v2_projection_threads t ON t.thread_id = r.thread_id
             WHERE (r.provider LIKE 'antigravity%' OR r.provider LIKE 'gemini%')
               AND r.status NOT IN ('running', 'inProgress')
               AND r.completed_at IS NOT NULL
               AND t.archived_at IS NULL AND t.deleted_at IS NULL",
            |stmt| {
                let Some(done) = sqlite_col_str(api, stmt, 0).and_then(|s| parse_utc_instant(&s))
                else {
                    return;
                };
                if done.0 > now_epoch + 120 || latest_done.is_some_and(|cur| done <= cur) {
                    return;
                }
                latest_done = Some(done);
                snap.agy_last_done_epoch = Some(done.0);
                snap.agy_last_failed = sqlite_col_str(api, stmt, 1).as_deref() == Some("failed");
                if snap.agy_running_cnt == 0 {
                    latest_payload = sqlite_col_str(api, stmt, 2);
                }
            },
        );
        if snap.agy_running_cnt == 0 {
            snap.agy_live_model = latest_payload.as_deref().and_then(extract_run_model);
        }

        let mut latest_request = None;
        let q3_ok = sqlite_query(
            api,
            db,
            "SELECT kind, created_at
             FROM orchestration_v2_projection_runtime_requests
             WHERE resolved_at IS NULL AND kind IS NOT NULL",
            |stmt| {
                let Some(created) =
                    sqlite_col_str(api, stmt, 1).and_then(|s| parse_utc_instant(&s))
                else {
                    return;
                };
                if created.0 > now_epoch + 120
                    || now_epoch - created.0 > 12 * 3600
                    || latest_request.is_some_and(|cur| created <= cur)
                {
                    return;
                }
                latest_request = Some(created);
                snap.pending_req_kind = sqlite_col_str(api, stmt, 0);
                snap.pending_req_epoch = Some(created.0);
            },
        );

        // T3 owns the lifecycle of these runs, including failures before a
        // provider turn is created. Only the latest run in each thread counts.
        let mut codex = CodexTurns::default();
        let codex_ok = sqlite_query(
            api,
            db,
            "SELECT r.status, r.requested_at, r.completed_at,
                    json_extract(r.payload_json, '$.startedAt'),
                    json_extract(r.payload_json, '$.modelSelection.model')
             FROM orchestration_v2_projection_threads t
             JOIN orchestration_v2_projection_runs r ON r.thread_id = t.thread_id
              AND r.ordinal = (SELECT MAX(n.ordinal) FROM orchestration_v2_projection_runs n
                               WHERE n.thread_id = t.thread_id AND n.status <> 'queued')
             WHERE t.archived_at IS NULL AND t.deleted_at IS NULL
               AND r.provider LIKE 'codex%'
               AND r.status IN ('starting', 'preparing', 'running', 'waiting', 'inProgress', 'completed', 'failed')
               AND json_extract(r.payload_json, '$.delegatedTaskId') IS NULL
             ORDER BY r.requested_at DESC",
            |stmt| {
                let Some(status) = sqlite_col_str(api, stmt, 0) else {
                    return;
                };
                let epoch =
                    |col| sqlite_col_str(api, stmt, col).and_then(|s| parse_iso8601_utc(&s));
                let Some(start) = epoch(3).or_else(|| epoch(1)) else {
                    return;
                };
                codex.observe(
                    now_epoch,
                    &status,
                    start,
                    epoch(2),
                    sqlite_col_str(api, stmt, 4),
                );
            },
        );
        snap.codex = codex_ok.then_some(codex);
        (api.close_v2)(db);
        snap.valid = q1_ok && q2_ok && q3_ok;
    }

    snap
}

#[derive(Default, Debug, Clone)]
pub(super) struct CodexTurns {
    pub(super) running: u8,
    pub(super) started: Option<i64>,
    pub(super) last_result: Option<i64>,
    pub(super) failed: bool,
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
            failed: result.failed,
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
            "completed" | "failed" => {
                if let Some(ep) =
                    end.filter(|&v| v >= start && v <= now + 5 && v > self.last_result.unwrap_or(0))
                {
                    self.last_result = Some(ep);
                    self.failed = state == "failed";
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
    let dir = monolith_ai::codex(home);
    let history = sqlite_uri_for_path(&dir.join("thread_history_1.sqlite"))?;
    let state = sqlite_uri_for_path(&dir.join("state_5.sqlite"))?;
    let attach = format!(
        "ATTACH DATABASE '{}' AS desktop",
        state.to_str().ok()?.replace('\'', "''")
    );
    let api = sqlite_api()?;
    let mut result = NativeCodex::default();
    unsafe {
        let mut db = std::ptr::null_mut();
        let rc = (api.open_v2)(
            history.as_ptr(),
            &mut db,
            SQLITE_OPEN_READONLY | SQLITE_OPEN_URI | SQLITE_OPEN_NOMUTEX,
            std::ptr::null(),
        );
        if db.is_null() {
            return None;
        }
        (api.busy_timeout)(db, 100);
        let ok = rc == SQLITE_OK
            && sqlite_query(api, db, &attach, |_| {})
            && sqlite_query(api, db, NATIVE_TURNS, |row| {
                let Some(status) = sqlite_col_str(api, row, 0) else {
                    return;
                };
                let Some(start) = sqlite_col_str(api, row, 1).and_then(|v| v.parse().ok()) else {
                    return;
                };
                let end = sqlite_col_str(api, row, 2).and_then(|v| v.parse().ok());
                let source = if sqlite_col_str(api, row, 4).as_deref() == Some("T3 Code") {
                    &mut result.t3_fallback
                } else {
                    &mut result.standalone
                };
                source.observe(now, &status, start, end, sqlite_col_str(api, row, 3));
            });
        (api.close_v2)(db);
        ok.then_some(result)
    }
}
