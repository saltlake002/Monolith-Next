use super::*;

#[test]
fn desktop_turns_are_independent_of_gemini_and_writer_locks() {
    let mut turns = CodexTurns::default();
    turns.observe(50000, "inProgress", 1, None, None);
    turns.observe(50000, "interrupted", 49900, Some(49990), None);
    assert_eq!(turns.running, 0);
    assert_eq!(turns.last_result, Some(49990));
    assert_eq!(turns.outcome, TurnOutcome::Interrupted);
    assert_eq!(
        lane_state(false, turns.outcome, turns.last_result, 50000),
        (AI_STATE_STANDBY, 10)
    );
    let mut turns = CodexTurns::default();
    turns.observe(50000, "completed", 49800, Some(49980), None);
    assert_eq!(
        lane_state(false, turns.outcome, turns.last_result, 50000),
        (AI_STATE_READY, 20)
    );
    turns.observe(
        50000,
        "inProgress",
        49990,
        None,
        Some("gpt-test".to_string()),
    );
    turns.observe(50000, "inProgress", 49981, None, None);
    assert_eq!((turns.running, turns.started), (2, Some(49981)));
    assert_eq!(
        lane_state(true, TurnOutcome::None, None, 50000).0,
        AI_STATE_WORKING
    );
    assert_eq!(
        lane_state(false, TurnOutcome::Failed, Some(49999), 50000).0,
        AI_STATE_ATTN
    );
    assert_eq!(
        lane_state(false, TurnOutcome::Completed, Some(49999), 50180).0,
        AI_STATE_STANDBY
    );
    let mut cached = Source::default();
    let t = Instant::now();
    cached.record(t, Some(turns));
    cached.record(t + Duration::from_secs(2), None);
    assert_eq!(cached.value.running, 2);
    cached.record(t + SOURCE_GRACE, None);
    assert_eq!(cached.value.running, 0);
}

#[test]
fn aggregate_before_rounding_and_ignore_old_or_future_tokens() {
    let rows = ["2026-12-14", "2026-12-14", "2026-09-15", "2026-12-15"].map(|day| {
        JsonParser::parse(&format!(
            r#"{{"day":"{day}","provider":"codex","model":"A","totals":{{"outputTokens":650}}}}"#
        ))
        .unwrap()
    });
    let u = aggregate_usage(&rows, parse_ymd("2026-12-14").unwrap()).unwrap();
    assert!(u
        .periods
        .iter()
        .all(|p| p.total_tokens == 1300 && p.output_tokens == 1300));
    assert_eq!(u.models[0].1, 1300);
}

struct TempHome(PathBuf);

impl TempHome {
    fn new(tag: &str) -> Self {
        use std::sync::atomic::AtomicU64;
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "case_subscreen_test_{}_{}_{}",
            tag,
            std::process::id(),
            id
        ));
        fs::create_dir(&dir).unwrap();
        fs::create_dir_all(dir.join(".t3").join("userdata")).unwrap();
        fs::create_dir_all(dir.join(".t3").join("caches")).unwrap();
        Self(dir)
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_mock_t3_db(home: &Path, sql_script: &str) {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    const SQLITE_OPEN_READWRITE: c_int = 0x0000_0002;
    const SQLITE_OPEN_CREATE: c_int = 0x0000_0004;

    let db_path = home.join(".t3").join("userdata").join("statev2.sqlite");
    let wide: Vec<u16> = "winsqlite3.dll\0".encode_utf16().collect();
    unsafe {
        let hmod = LoadLibraryW(wide.as_ptr());
        assert!(!hmod.is_null(), "winsqlite3.dll should load");
        let open_v2: unsafe extern "C" fn(
            *const c_char,
            *mut *mut c_void,
            c_int,
            *const c_char,
        ) -> c_int =
            std::mem::transmute(GetProcAddress(hmod, b"sqlite3_open_v2\0".as_ptr()).unwrap());
        let exec: unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            *const c_void,
            *mut c_void,
            *mut *mut c_char,
        ) -> c_int = std::mem::transmute(GetProcAddress(hmod, b"sqlite3_exec\0".as_ptr()).unwrap());
        let close_v2: unsafe extern "C" fn(*mut c_void) -> c_int =
            std::mem::transmute(GetProcAddress(hmod, b"sqlite3_close_v2\0".as_ptr()).unwrap());

        let c_path = CString::new(db_path.to_str().unwrap()).unwrap();
        let mut db: *mut c_void = std::ptr::null_mut();
        let rc = open_v2(
            c_path.as_ptr(),
            &mut db,
            SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE,
            std::ptr::null(),
        );
        assert_eq!(rc, 0, "sqlite3_open_v2 failed");

        let schema = "
            CREATE TABLE IF NOT EXISTS orchestration_v2_projection_threads (
                thread_id TEXT PRIMARY KEY,
                archived_at TEXT,
                deleted_at TEXT
            );
            CREATE TABLE IF NOT EXISTS orchestration_v2_projection_runs (
                thread_id TEXT,
                ordinal INTEGER,
                provider TEXT,
                status TEXT,
                requested_at TEXT,
                completed_at TEXT,
                payload_json TEXT
            );
            CREATE TABLE IF NOT EXISTS orchestration_v2_projection_runtime_requests (
                kind TEXT,
                created_at TEXT,
                resolved_at TEXT
            );
        ";
        let c_schema = CString::new(schema).unwrap();
        assert_eq!(
            exec(
                db,
                c_schema.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        let c_script = CString::new(sql_script).unwrap();
        assert_eq!(
            exec(
                db,
                c_script.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        close_v2(db);
    }
}

#[test]
fn gemini_running_is_not_hidden_by_stale_zombies_or_queued_followups() {
    let tmp = TempHome::new("gemini_running");
    let now = parse_iso8601_utc("2026-12-15T08:00:00Z").unwrap();

    let mut sql = String::new();
    // 20 stale zombie rows older than 12 hours (would fill ASC LIMIT 16 completely).
    for i in 1..=20 {
        sql.push_str(&format!(
            "INSERT INTO orchestration_v2_projection_threads VALUES ('zombie-{i}', NULL, NULL);\
             INSERT INTO orchestration_v2_projection_runs VALUES (\
                 'zombie-{i}', 1, 'antigravity', 'running', '2026-12-13T0{}:00:00Z', NULL, \
                 '{{\"startedAt\":\"2026-12-13T0{}:00:00Z\",\"modelSelection\":{{\"model\":\"old-gemini\"}}}}'\
             );",
            i % 9,
            i % 9
        ));
    }
    // Archived thread with recent running row: must be ignored.
    sql.push_str(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('arch-1', '2026-12-15T07:59:00Z', NULL);\
         INSERT INTO orchestration_v2_projection_runs VALUES (\
             'arch-1', 1, 'antigravity', 'running', '2026-12-15T07:58:00Z', NULL, '{}'\
         );",
    );
    // Superseded stuck running ordinal=1 followed by completed ordinal=2: must be ignored.
    sql.push_str(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('sup-1', NULL, NULL);\
         INSERT INTO orchestration_v2_projection_runs VALUES (\
             'sup-1', 1, 'antigravity', 'running', '2026-12-15T07:40:00Z', NULL, '{}'\
         );\
         INSERT INTO orchestration_v2_projection_runs VALUES (\
             'sup-1', 2, 'antigravity', 'completed', '2026-12-15T07:45:00Z', '2026-12-15T07:46:00Z', '{}'\
         );",
    );
    // Live Gemini run #1: timezone offset +08:00 (07:59:30Z), with queued follow-up ordinal=2.
    sql.push_str(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('live-1', NULL, NULL);\
         INSERT INTO orchestration_v2_projection_runs VALUES (\
             'live-1', 1, 'antigravity-acp', 'running', '2026-12-15T15:59:30+08:00', NULL, \
             '{\"startedAt\":\"2026-12-15T15:59:30+08:00\",\"modelSelection\":{\"model\":\"gemini-4-neon\"}}'\
         );\
         INSERT INTO orchestration_v2_projection_runs VALUES (\
             'live-1', 2, 'antigravity-acp', 'queued', '2026-12-15T07:59:45Z', NULL, '{}'\
         );",
    );
    // Live Gemini run #2: NULL requested_at, startedAt in payload_json (07:56:40Z).
    sql.push_str(
        "INSERT INTO orchestration_v2_projection_threads VALUES ('live-2', NULL, NULL);\
         INSERT INTO orchestration_v2_projection_runs VALUES (\
             'live-2', 1, 'gemini', 'running', NULL, NULL, \
             '{\"startedAt\":\"2026-12-15T07:56:40Z\",\"modelSelection\":{\"model\":\"gemini-3-pro\"}}'\
         );",
    );

    create_mock_t3_db(&tmp.0, &sql);
    let snap = read_t3_db_snapshot(&tmp.0, now);
    assert!(snap.valid);
    assert_eq!(snap.agy_running_cnt, 2);
    assert_eq!(snap.agy_started_epoch, Some(now - 200));
    assert_eq!(snap.agy_live_model.as_deref(), Some("GEMINI-4-NEON"));

    // Active Gemini run must also force WAL-independent DB polling.
    let sig = (FileSig::default(), FileSig::default());
    assert!(should_poll_t3_db(
        Some(&sig),
        &sig,
        0,
        &snap,
        Duration::from_secs(1)
    ));

    let (beacon_state, agy_st, _, any_working, headline) = resolve_beacon_display(
        &snap,
        &CodexTurns::default(),
        (AI_STATE_WORKING, AI_STATE_STANDBY),
        false,
        &WebhookOverride::default(),
        true,
    );
    assert_eq!(beacon_state, AI_STATE_WORKING);
    assert_eq!(agy_st, AI_STATE_WORKING);
    assert!(any_working);
    assert_eq!(headline, "ANTIGRAVITY x2 RUNNING");
}

#[test]
fn webhook_handles_split_packets_100_continue_chunked_and_rejects_bad_requests() {
    use std::net::TcpStream;

    let ctrl = Arc::new(Mutex::new(SharedAiControl::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let addr = spawn_webhook_server_on("127.0.0.1:0", Arc::clone(&ctrl), Arc::clone(&stop))
        .expect("ephemeral webhook listener should bind");

    let read_resp = |s: &mut TcpStream| -> String {
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut resp = String::new();
        let _ = s.read_to_string(&mut resp);
        resp
    };

    // 1) Split TCP packets: headers first, delay, then body.
    {
        let body = r#"{"state":"attn","headline":"构建 Build Failed!","agent":"codex"}"#;
        let mut s = TcpStream::connect(addr).unwrap();
        let headers = format!(
            "POST /ai HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        s.write_all(headers.as_bytes()).unwrap();
        s.flush().unwrap();
        thread::sleep(Duration::from_millis(40));
        let split = body.find('构').unwrap() + 1;
        s.write_all(&body.as_bytes()[..split]).unwrap();
        thread::sleep(Duration::from_millis(30));
        s.write_all(&body.as_bytes()[split..]).unwrap();
        s.flush().unwrap();
        let resp = read_resp(&mut s);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        let c = ctrl.lock().unwrap();
        assert_eq!(c.webhook.state, Some(AI_STATE_ATTN));
        assert_eq!(c.webhook.headline.as_deref(), Some("BUILD FAILED!"));
        assert_eq!(c.webhook.agent.as_deref(), Some("codex"));
        assert!(!c.acked);
        assert!(c.force_resync);
    }

    // 2) Subsequent webhook without headline/agent must replace previous fields cleanly.
    {
        let body = r#"{"state":"working"}"#;
        let mut s = TcpStream::connect(addr).unwrap();
        let req = format!(
            "POST /ai HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        s.write_all(req.as_bytes()).unwrap();
        s.flush().unwrap();
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        let mut cont = [0u8; 64];
        let n = s.read(&mut cont).unwrap();
        assert!(
            std::str::from_utf8(&cont[..n])
                .unwrap_or("")
                .starts_with("HTTP/1.1 100 Continue"),
            "expected 100 Continue"
        );
        s.write_all(body.as_bytes()).unwrap();
        s.flush().unwrap();
        let resp = read_resp(&mut s);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        let c = ctrl.lock().unwrap();
        assert_eq!(c.webhook.state, Some(AI_STATE_WORKING));
        assert_eq!(c.webhook.headline, None);
        assert_eq!(c.webhook.agent, None);
    }

    // 3) Chunked transfer encoding.
    {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(
            b"POST /ai HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\n\r\n\
              10\r\n{\"state\":\"ready\"\r\n15\r\n,\"headline\":\"ALL OK\"}\r\n0\r\n\r\n",
        )
        .unwrap();
        s.flush().unwrap();
        let resp = read_resp(&mut s);
        assert!(resp.starts_with("HTTP/1.1 200 OK"), "resp={resp}");
        let c = ctrl.lock().unwrap();
        assert_eq!(c.webhook.state, Some(AI_STATE_READY));
        assert_eq!(c.webhook.headline.as_deref(), Some("ALL OK"));
    }

    // 4) Bad JSON / empty object / wrong method must NOT return 200 OK or clobber state.
    for (raw, expect_prefix) in [
        (
            "POST /ai HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 9\r\n\r\n{bad json",
            "HTTP/1.1 400",
        ),
        (
            "POST /ai HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\n{}",
            "HTTP/1.1 400",
        ),
        (
            "GET /ai HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n",
            "HTTP/1.1 405",
        ),
    ] {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        s.flush().unwrap();
        let resp = read_resp(&mut s);
        assert!(
            resp.starts_with(expect_prefix),
            "expected {expect_prefix}, got {resp}"
        );
    }
    {
        let c = ctrl.lock().unwrap();
        assert_eq!(c.webhook.state, Some(AI_STATE_READY));
        assert_eq!(c.webhook.headline.as_deref(), Some("ALL OK"));
    }

    stop.store(true, Ordering::Release);
}

#[test]
fn active_codex_and_gemini_share_a_beacon_without_counting_stale_runs() {
    let home = TempHome::new("parallel");
    create_mock_t3_db(
        &home.0,
        r#"
        INSERT INTO orchestration_v2_projection_threads VALUES
            ('cdx', NULL, NULL), ('agy', NULL, NULL), ('stale', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES
            ('cdx', 1, 'codex', 'running', datetime('now','-12 seconds'), NULL, '{"modelSelection":{"model":"c1"}}'),
            ('agy', 1, 'gemini', 'running', datetime('now','-20 seconds'), NULL, '{"modelSelection":{"model":"g1"}}'),
            ('stale', 1, 'gemini', 'running', datetime('now','-13 hours'), NULL, '{}');
    "#,
    );
    let view = Mutex::new(crate::application::SharedState::default());
    let ctrl = Mutex::new(SharedAiControl::default());
    let stop = AtomicBool::new(false);
    run_monitor(&home.0, &stop, &ctrl, &view, |batch| {
        let (
            0,
            wire::Command::AiBeacon {
                state,
                active,
                agy_state,
                cdx_state,
                headline,
                agy_model,
                cdx_model,
                run_sec,
                ..
            },
        ) = &batch[0]
        else {
            panic!("missing beacon");
        };
        assert_eq!(
            (*state, *active, *agy_state, *cdx_state),
            (AI_STATE_WORKING, 2, AI_STATE_WORKING, AI_STATE_WORKING)
        );
        assert_eq!(headline, "AGY + CODEX RUNNING");
        assert_eq!((agy_model.as_str(), cdx_model.as_str()), ("G1", "C1"));
        assert!(*run_sec >= 20 && *run_sec < 3600);
        assert!(view.lock().unwrap().ai_running);
        stop.store(true, Ordering::Release);
    });
}

#[test]
fn notifications_drive_actual_beacon_frames_and_auto_scene() {
    let home = TempHome::new("beacon");
    create_mock_t3_db(&home.0, "");
    let view = Mutex::new(crate::application::SharedState::default());
    let ctrl = Arc::new(Mutex::new(SharedAiControl::default()));
    let stop = AtomicBool::new(false);
    let notify = |body: &str| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        write!(
            client,
            "POST /ai HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        handle_webhook_stream(&mut server, &ctrl);
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"));
    };
    let action = |act| assert!(apply_control_action(&mut ctrl.lock().unwrap(), act));
    let mut step = 0;
    notify(r#"{"state":"running","agent":"gemini","headline":"处理中"}"#);
    run_monitor(&home.0, &stop, &ctrl, &view, |batch| {
        let (
            0,
            wire::Command::AiBeacon {
                state,
                active,
                agy_state,
                cdx_state,
                headline,
                ..
            },
        ) = &batch[0]
        else {
            panic!("missing beacon");
        };
        let expected = match step {
            0..=2 | 7 => (
                AI_STATE_WORKING,
                1,
                AI_STATE_WORKING,
                0,
                "ANTIGRAVITY RUNNING",
            ),
            3 => (AI_STATE_READY, 0, AI_STATE_READY, 0, "DONE"),
            4 | 6 | 9 => (AI_STATE_STANDBY, 0, 0, 0, "AI STANDBY"),
            5 => (AI_STATE_ATTN, 0, 0, AI_STATE_ATTN, "RETRY"),
            8 => (AI_STATE_WORKING, 1, 0, AI_STATE_WORKING, "CODEX RUNNING"),
            _ => unreachable!(),
        };
        assert_eq!(
            (*state, *active, *agy_state, *cdx_state, headline.as_str()),
            expected,
            "step {step}"
        );
        assert_eq!(view.lock().unwrap().ai_running, *active > 0);
        match step {
            0 | 5 => action("AI_FOCUS_T3"),
            1 | 3 => action("AI_ACK"),
            2 => notify(r#"{"state":"done","agent":"gemini","headline":"done"}"#),
            4 => notify(r#"{"state":"error","agent":"codex","headline":"retry"}"#),
            6 => notify(r#"{"state":"running","agent":"antigravity"}"#),
            7 => notify(r#"{"state":"running","agent":"codex"}"#),
            8 => notify(r#"{"state":"clear"}"#),
            _ => stop.store(true, Ordering::Release),
        }
        step += 1;
    });
    assert_eq!(step, 10);
}

#[test]
fn date_and_time_parsing_is_panic_free_and_handles_offsets() {
    // Valid UTC, fractional seconds, space separator, and timezone offsets.
    let base = parse_iso8601_utc("2026-12-15T07:54:28Z").unwrap();
    assert_eq!(parse_iso8601_utc("2026-12-15T07:54:28.123456Z"), Some(base));
    assert_eq!(parse_iso8601_utc("2026-12-15 07:54:28"), Some(base));
    assert_eq!(parse_iso8601_utc("2026-12-15T15:54:28+08:00"), Some(base));
    assert_eq!(parse_iso8601_utc("2026-12-15T15:54:28+0800"), Some(base));
    assert_eq!(parse_iso8601_utc("2026-12-15T02:24:28-05:30"), Some(base));
    assert!(parse_ymd("2024-02-29").is_some());
    assert!(parse_ymd("2026-02-29").is_none());

    // Adversarial / malformed dates must return None without panicking.
    for bad in [
        "",
        "not-a-date",
        "2026年12月15日12时00分00秒",
        "无效时间格式测试数据超过十九字节",
        "2026-03-00",
        "2026-00-10",
        "2026-13-01",
        "2026-02-30",
        "2026-04-31",
        "2026-12-15-extra",
        "2026-+1-+2",
        "2026-03-00T00:00:00Z",
        "2026-12-15T24:00:00Z",
        "2026-12-15T12:60:00Z",
        "2026-12-15T12:00:60Z",
        "2026-12-15T+1:+2:+3Z",
        "2026-12-15T12:00:00.Z",
        "2026-12-15T12:00:00+25:00",
        "2026-12-15T12:00:00-14:01",
        "2026-12-15T12:00:00+0860",
        "2026-12-15T12:00:00GARBAGE",
        "2026-12-15X12:00:00Z",
    ] {
        assert_eq!(parse_ymd(bad), None, "parse_ymd should reject {bad:?}");
        assert_eq!(
            parse_iso8601_utc(bad),
            None,
            "parse_iso8601_utc should reject {bad:?}"
        );
    }
}

#[test]
fn malformed_timestamps_in_one_record_do_not_hide_valid_data_across_sources() {
    let tmp = TempHome::new("bad_dates");
    let now = parse_iso8601_utc("2026-12-15T08:00:00Z").unwrap();
    let today = parse_ymd("2026-12-15").unwrap();

    // 1) Usage cache: bad readAt entry ("zzz-中文坏时间") + valid entry with mixed bad & good bucket days.
    let usage_json = r#"{
        "entries": [
            {
                "summary": {
                    "readAt": "zzz-中文坏时间格式超过十九字节",
                    "buckets": []
                }
            },
            {
                "summary": {
                    "readAt": "2026-12-15T15:55:00+08:00",
                    "buckets": [
                        {"day": "2026-03-00", "provider": "codex", "model": "bad-zero", "totals": {"outputTokens": 9999}},
                        {"day": "2026-02-30", "provider": "codex", "model": "bad-feb", "totals": {"outputTokens": 9999}},
                        {"day": "2026年12月15日", "provider": "antigravity", "model": "bad-utf8", "totals": {"outputTokens": 9999}},
                        {"day": "2026-12-15", "provider": "antigravity", "model": "gemini-4-neon", "totals": {"outputTokens": 4200}}
                    ]
                }
            }
        ]
    }"#;
    fs::write(
        tmp.0
            .join(".t3")
            .join("userdata")
            .join("usage-summary-cache-v1.json"),
        usage_json,
    )
    .unwrap();
    let usage = scan_usage_summary_at(&tmp.0, today, now)
        .expect("valid usage summary should survive malformed sibling entries and buckets");
    assert_eq!(usage.periods[2].total_tokens, 4200);
    assert_eq!(usage.periods[2].agy_tokens, 4200);
    assert_eq!(usage.latest_agy_model, "GEMINI-4-NEON");

    // 2) Quota caches: one malformed file, one older +08:00 file, one newer UTC file with one bad resetsAt window.
    fs::write(
        tmp.0.join(".t3").join("caches").join("a_bad.json"),
        r#"{"enabled":true,"driver":"codex","usageLimits":{"checkedAt":"2026年12月15日坏时间格式","windows":[{"id":"primary","usedPercent":99}]}}"#,
    )
    .unwrap();
    fs::write(
        tmp.0.join(".t3").join("caches").join("b_older_offset.json"),
        r#"{"enabled":true,"driver":"codex","usageLimits":{"checkedAt":"2026-12-15T15:50:00+08:00","windows":[{"id":"primary","usedPercent":80,"resetsAt":"2026-12-15T10:00:00Z"}]}}"#,
    )
    .unwrap();
    fs::write(
        tmp.0.join(".t3").join("caches").join("c_newer_utc.json"),
        r#"{"enabled":true,"driver":"codex","usageLimits":{"checkedAt":"2026-12-15T07:55:00Z","windows":[{"id":"primary","usedPercent":25,"resetsAt":"坏重置时间格式超过十九字节"},{"id":"secondary","usedPercent":40,"windowDurationMins":10080,"resetsAt":"2026-12-16T08:00:00Z"}]}}"#,
    )
    .unwrap();
    let quotas = scan_quotas(&tmp.0, now);
    // Newer UTC file (75% remaining) must beat lexicographically larger older +08:00 file (20%).
    assert_eq!(quotas[0].rem_pct, 75);
    assert_eq!(quotas[0].reset_str, "--");
    assert_eq!(quotas[1].rem_pct, 60);
    assert_eq!(quotas[1].reset_str, "1d");

    // 3) T3 SQLite: bad timestamp rows in Q1, Q2, Q3, and Codex must not hide valid rows.
    let sql = "
        INSERT INTO orchestration_v2_projection_threads VALUES ('t-bad-agy', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('t-bad-agy', 1, 'antigravity', 'running', 'zzz-中文坏时间格式超过十九字节', NULL, '{\"startedAt\":\"2026-03-00T00:00:00Z\"}');
        INSERT INTO orchestration_v2_projection_threads VALUES ('t-good-agy', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('t-good-agy', 1, 'antigravity', 'running', '2026-12-15T07:59:00Z', NULL, '{\"modelSelection\":{\"model\":\"gemini-4-neon\"}}');
        INSERT INTO orchestration_v2_projection_threads VALUES ('t-done-bad', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('t-done-bad', 1, 'antigravity', 'completed', '2026-12-15T07:50:00Z', 'zzz-坏完成时间格式超过十九字节', '{}');
        INSERT INTO orchestration_v2_projection_threads VALUES ('t-done-good', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('t-done-good', 1, 'antigravity', 'completed', '2026-12-15T07:50:00Z', '2026-12-15T07:58:00Z', '{}');
        INSERT INTO orchestration_v2_projection_runtime_requests VALUES ('bad_req', 'zzz-坏请求时间格式超过十九字节', NULL);
        INSERT INTO orchestration_v2_projection_runtime_requests VALUES ('command_approval', '2026-12-15T07:59:30Z', NULL);
        INSERT INTO orchestration_v2_projection_threads VALUES ('t-cdx-bad', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('t-cdx-bad', 1, 'codex', 'running', 'zzz-坏时间格式超过十九字节', NULL, '{}');
        INSERT INTO orchestration_v2_projection_threads VALUES ('t-cdx-good', NULL, NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('t-cdx-good', 1, 'codex', 'running', '2026-12-15T07:59:10Z', NULL, '{\"modelSelection\":{\"model\":\"gpt-5\"}}');
    ";
    create_mock_t3_db(&tmp.0, sql);
    let snap = read_t3_db_snapshot(&tmp.0, now);
    assert!(snap.valid);
    assert_eq!(snap.agy_running_cnt, 1);
    assert_eq!(snap.agy_last_done_epoch, Some(now - 120));
    assert_eq!(snap.pending_req_kind.as_deref(), Some("command_approval"));
    assert_eq!(snap.pending_req_epoch, Some(now - 30));
    let cdx = snap.codex.expect("codex query should succeed");
    assert_eq!(cdx.running, 1);
    assert_eq!(cdx.model.as_deref(), Some("GPT-5"));
}

#[test]
fn latest_results_survive_bad_dates_offsets_and_large_history() {
    let tmp = TempHome::new("many_dates");
    let now = parse_iso8601_utc("2026-12-15T08:00:00Z").unwrap();
    create_mock_t3_db(
        &tmp.0,
        r#"
        CREATE INDEX runs_ordinal ON orchestration_v2_projection_runs(thread_id, ordinal);
        INSERT INTO orchestration_v2_projection_threads VALUES ('history', NULL, NULL);
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<10000)
        INSERT INTO orchestration_v2_projection_runs
        SELECT 'history', i, 'gemini', 'completed', NULL, strftime('%Y-%m-%dT%H:%M:%SZ', 1700000000+i, 'unixepoch'), '{}' FROM n;
        WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<45)
        INSERT INTO orchestration_v2_projection_runtime_requests SELECT 'bad', 'zzz' || i, NULL FROM n;
        INSERT INTO orchestration_v2_projection_runs
        SELECT created_at, 1, 'gemini', 'completed', NULL, created_at, '{}' FROM orchestration_v2_projection_runtime_requests;
        INSERT INTO orchestration_v2_projection_runtime_requests VALUES
          ('older','2026-12-15T15:59:20.100+08:00',NULL),
          ('approval','2026-12-15T07:59:20.29Z',NULL),
          ('future','2026-12-15T08:03:00Z',NULL),
          ('resolved','2026-12-15T08:00:00Z','2026-12-15T08:00:00Z');
        INSERT INTO orchestration_v2_projection_runs VALUES
          ('old',1,'gemini','completed',NULL,'2026-12-15T15:59:30.20+08:00','{}'),
          ('new',1,'gemini','failed',NULL,'2026-12-15T07:59:30.99Z','{"modelSelection":{"model":"new-model"}}'),
          ('future',1,'gemini','completed',NULL,'2026-12-15T08:03:00Z','{}');
    "#,
    );
    let started = Instant::now();
    let snap = read_t3_db_snapshot(&tmp.0, now);
    eprintln!("10k synthetic T3 history snapshot: {:?}", started.elapsed());
    assert!(snap.valid && snap.agy_last_outcome == TurnOutcome::Failed);
    assert_eq!(snap.agy_last_done_epoch, Some(now - 30));
    assert_eq!(snap.agy_live_model.as_deref(), Some("NEW-MODEL"));
    assert_eq!(snap.pending_req_epoch, Some(now - 40));
    assert_eq!(snap.pending_req_kind.as_deref(), Some("approval"));
}

#[test]
fn desktop_database_if_present() {
    let Some(home) = user_home() else { return };
    if home.join(".codex/thread_history_1.sqlite").is_file()
        && home.join(".codex/state_5.sqlite").is_file()
    {
        let now = today_epoch();
        let d = read_native_codex(&home, now)
            .expect("native read-only Codex turn query")
            .standalone;
        eprintln!(
            "Desktop/CLI running={} latest_result_age_s={:?}",
            d.running,
            d.last_result.map(|v| now - v)
        );
    }
}

#[test]
fn parses_real_local_caches_if_present() {
    if let Some(home) = user_home() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let q = scan_quotas(&home, now);
        assert_eq!(q[0].label, "SESSION 5H");
        assert_eq!(q[1].label, "WEEKLY 7D");
        if let Some(u) = scan_usage_summary(&home) {
            assert_eq!(u.curve_agy.len(), 30);
            assert_eq!(u.curve_cdx.len(), 30);
            assert_eq!(u.heat_98.len(), 98);
        }
        if home
            .join(".t3")
            .join("userdata")
            .join("statev2.sqlite")
            .is_file()
        {
            let db = read_t3_db_snapshot(&home, now);
            assert!(
                db.valid,
                "winsqlite3.dll should read T3 statev2.sqlite cleanly"
            );
            assert!(
                db.codex.is_some(),
                "Codex projection query should succeed even with no history"
            );
        }
    }
}

#[test]
fn codex_queue_cannot_mask_a_started_turn_or_double_count_its_mirror() {
    let home = TempHome::new("queue");
    create_mock_t3_db(
        &home.0,
        r#"
    INSERT INTO orchestration_v2_projection_threads VALUES
        ('active',NULL,NULL), ('archived','2026-01-01',NULL), ('done',NULL,NULL), ('child',NULL,NULL);
    INSERT INTO orchestration_v2_projection_runs VALUES
        ('active',1,'codex','waiting',datetime('now','-20 seconds'),NULL,'{}'),
        ('active',2,'codex','queued',datetime('now'),NULL,'{}'),
        ('archived',1,'codex','running',datetime('now'),NULL,'{}'),
        ('child',1,'codex','running',datetime('now'),NULL,'{"delegatedTaskId":"child"}'),
        ('done',1,'codex','running',datetime('now','-5 seconds'),NULL,'{}'),
        ('done',2,'codex','cancelled',datetime('now'),NULL,'{}');
    "#,
    );
    let now = today_epoch();
    let mut t3 = read_t3_db_snapshot(&home.0, now);
    assert_eq!(t3.codex.as_ref().unwrap().running, 1);
    let mut native = NativeCodex::default();
    native
        .t3_fallback
        .observe(now, "inProgress", now - 20, None, None);
    native
        .standalone
        .observe(now, "inProgress", now - 10, None, None);
    assert_eq!(effective_codex(&native, &t3).running, 2);
    t3.codex = Some(Default::default());
    assert_eq!(effective_codex(&native, &t3).running, 1);
    t3.codex = None;
    assert_eq!(effective_codex(&native, &t3).running, 2);
}

#[test]
fn a_newer_account_cannot_inherit_another_accounts_weekly_limit() {
    let home = TempHome::new("accounts");
    let base = home.0.join(".t3/caches");
    std::fs::write(base.join("a.json"),r#"{"enabled":true,"driver":"codex","usageLimits":{"checkedAt":"2026-12-15T07:59:00Z","windows":[{"id":"secondary","usedPercent":99}]}}"#).unwrap();
    std::fs::write(base.join("b.json"),r#"{"enabled":true,"driver":"codex","usageLimits":{"checkedAt":"2026-12-15T08:00:00Z","windows":[{"id":"primary","usedPercent":25}]}}"#).unwrap();
    let q = scan_quotas(&home.0, parse_iso8601_utc("2026-12-15T08:00:05Z").unwrap());
    assert_eq!((q[0].rem_pct, q[1].rem_pct), (75, -1));
}

#[test]
fn cached_reader_sees_updates_and_releases_each_statement() {
    let tmp = TempHome::new("reader #1%");
    let now = parse_iso8601_utc("2026-12-15T08:00:00Z").unwrap();
    let mut reader = Readers::default();
    assert!(!reader.t3(&tmp.0, now).valid);
    create_mock_t3_db(&tmp.0,"PRAGMA journal_mode=WAL;
        INSERT INTO orchestration_v2_projection_threads VALUES ('one',NULL,NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('one',1,'codex','running','2026-12-15T07:59:50Z',NULL,'{}');");
    assert_eq!(reader.t3(&tmp.0, now).codex.unwrap().running, 1);
    create_mock_t3_db(&tmp.0,"UPDATE orchestration_v2_projection_runs SET status='completed', completed_at='2026-12-15T08:00:00Z';");
    let next = reader.t3(&tmp.0, now).codex.unwrap();
    assert_eq!(next.running, 0);
    assert_eq!(next.last_result, Some(now));
    let file = tmp.0.join(".t3/userdata/statev2.sqlite");
    let db = monolith_ai::sqlite::Db::monitor(&file, 100).unwrap();
    assert!(!db.query("DELETE FROM orchestration_v2_projection_runs", |_| {}));
    let missing = tmp.0.join("missing.sqlite");
    assert!(db.attach_desktop(&missing).is_none());
    assert!(!missing.exists());
}

#[test]
fn only_live_work_items_set_detailed_phase() {
    let home = TempHome::new("work_item");
    create_mock_t3_db(
        &home.0,
        r#"
      INSERT INTO orchestration_v2_projection_threads VALUES ('active',NULL,NULL);
      INSERT INTO orchestration_v2_projection_runs VALUES ('active',1,'codex','running',datetime('now','-20 seconds'),NULL,'{}');
      ALTER TABLE orchestration_v2_projection_runs ADD COLUMN run_id TEXT DEFAULT 'current';
      CREATE TABLE orchestration_v2_projection_turn_items (thread_id TEXT,run_id TEXT,ordinal INTEGER,type TEXT,status TEXT);
      INSERT INTO orchestration_v2_projection_turn_items VALUES
        ('active','previous',9,'dynamic_tool','running'),
        ('active','current',1,'reasoning','running'),
        ('active','current',2,'command_execution','completed'),
        ('active','current',3,'todo_list','running');
      INSERT INTO orchestration_v2_projection_runtime_requests VALUES ('auth_refresh',datetime('now'),NULL);
    "#,
    );
    let snap = read_t3_db_snapshot(&home.0, today_epoch());
    assert_eq!(snap.pending_req_kind, None);
    assert_eq!(snap.work, Some(TaskPhase::Thinking));
    create_mock_t3_db(
        &home.0,
        "UPDATE orchestration_v2_projection_turn_items SET status='running' WHERE ordinal=2;",
    );
    assert_eq!(
        read_t3_db_snapshot(&home.0, today_epoch()).work,
        Some(TaskPhase::Executing)
    );
}

#[test]
fn notices_expire_without_retriggering_and_ack_silences_them() {
    use TaskPhase::*;
    let mut n = Notices::default();
    let hook = WebhookOverride::default();
    let start = Instant::now();
    let t = |s| start + Duration::from_secs(s);
    assert_eq!(
        n.update(t(0), 0, Some(Finished), &hook, false),
        Some(Finished)
    );
    assert_eq!(n.update(t(6), 0, None, &hook, false), None);
    assert_eq!(n.update(t(8), 4, None, &hook, false), Some(Quota));
    assert_eq!(n.update(t(20), 4, None, &hook, false), None);
    assert_eq!(n.update(t(21), 12, None, &hook, false), Some(Quota));
    assert_eq!(n.quota_slot, 3);
    assert_eq!(n.update(t(22), 12, None, &hook, true), None);
    assert_eq!(n.update(t(23), 12, None, &hook, false), None);
    assert_eq!(
        n.update(t(24), 12, Some(Failed), &hook, false),
        Some(Failed)
    );
    assert_eq!(n.update(t(36), 12, None, &hook, false), None);
    assert_eq!(
        n.update(t(37), 12, Some(Failed), &hook, false),
        Some(Failed)
    );
    n.on_work_started();
    assert_eq!(n.update(t(38), 12, None, &hook, false), None);
}

#[test]
fn low_quota_and_interrupted_runs_stay_standby_without_false_attention() {
    let home = TempHome::new("low_quota_standby");
    // Use current timestamp for checkedAt so scan_quotas accepts it.
    let now = today_epoch();
    let (y, m, d) = civil_from_days(now / 86_400);
    let checked = format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        (now % 86_400) / 3600,
        (now % 3600) / 60,
        now % 60
    );
    let reset_ep = now + 3600;
    let (ry, rm, rd) = civil_from_days(reset_ep / 86_400);
    let reset = format!(
        "{ry:04}-{rm:02}-{rd:02}T{:02}:{:02}:{:02}Z",
        (reset_ep % 86_400) / 3600,
        (reset_ep % 3600) / 60,
        reset_ep % 60
    );
    std::fs::write(
        home.0.join(".t3/caches/codex.json"),
        format!(
            r#"{{"enabled":true,"driver":"codex","usageLimits":{{"checkedAt":"{checked}","windows":[{{"id":"primary","usedPercent":99,"windowDurationMins":300,"resetsAt":"{reset}"}}]}}}}"#
        ),
    )
    .unwrap();
    create_mock_t3_db(
        &home.0,
        "INSERT INTO orchestration_v2_projection_threads VALUES ('t1', NULL, NULL);
         INSERT INTO orchestration_v2_projection_runs VALUES ('t1', 1, 'antigravity_lys', 'interrupted', datetime('now','-20 seconds'), datetime('now','-2 seconds'), '{}');",
    );
    let view = Mutex::new(crate::application::SharedState::default());
    let ctrl = Mutex::new(SharedAiControl::default());
    let stop = AtomicBool::new(false);
    run_monitor(&home.0, &stop, &ctrl, &view, |batch| {
        let (
            0,
            wire::Command::AiBeacon {
                state,
                active,
                agy_state,
                cdx_state,
                headline,
                ..
            },
        ) = &batch[0]
        else {
            panic!("missing beacon");
        };
        assert_eq!(
            (*state, *active, *agy_state, *cdx_state),
            (AI_STATE_STANDBY, 0, AI_STATE_STANDBY, AI_STATE_STANDBY)
        );
        assert_eq!(headline, "AI STANDBY");
        assert_eq!(view.lock().unwrap().ai_phase, TaskPhase::Idle);
        stop.store(true, Ordering::Release);
    });
}

#[test]
fn gemini_weekly_exhaustion_is_distinct_from_rounding_and_unknown() {
    let home = TempHome::new("gemini_limits");
    std::fs::write(home.0.join(".t3/caches/agy.json"),r#"{"enabled":true,"driver":"antigravity","usageLimits":{"checkedAt":"2026-12-15T08:00:00Z","windows":[{"id":"gemini-5h","usedPercent":99.9},{"id":"gemini-weekly","usedPercent":100},{"id":"3p-5h","usedPercent":100,"resetsAt":"2026-12-15T07:00:00Z"}]}}"#).unwrap();
    let now = parse_iso8601_utc("2026-12-15T08:00:01Z").unwrap();
    let rows = scan_quotas(&home.0, now);
    assert_eq!((rows[2].rem_pct, rows[3].rem_pct), (1, 0));
    assert_eq!(quota_masks(&rows), (8, 4));
    assert_eq!(quota_masks(&scan_quotas(&home.0, now + 3600)), (0, 0));
}

#[test]
fn live_requests_override_execution_and_skip_archived_threads() {
    for (kind, phase) in [
        ("command", TaskPhase::Approval),
        ("file_change", TaskPhase::Approval),
        ("user_input", TaskPhase::Input),
    ] {
        let home = TempHome::new(kind);
        create_mock_t3_db(&home.0,&format!("
        ALTER TABLE orchestration_v2_projection_runtime_requests ADD COLUMN thread_id TEXT;
        ALTER TABLE orchestration_v2_projection_runtime_requests ADD COLUMN status TEXT;
        INSERT INTO orchestration_v2_projection_threads VALUES ('active',NULL,NULL),('old',datetime('now'),NULL);
        INSERT INTO orchestration_v2_projection_runs VALUES ('active',1,'codex','running',datetime('now','-20 seconds'),NULL,'{{}}');
        INSERT INTO orchestration_v2_projection_runtime_requests VALUES
        ('{kind}',datetime('now','-2 seconds'),NULL,'active','pending'),
        ('auth_refresh',datetime('now'),NULL,'active','pending'),
        ('user_input',datetime('now'),NULL,'old','pending'),
        ('command',datetime('now'),NULL,'active','resolved');"));
        let view = Mutex::new(crate::application::SharedState::default());
        let ctrl = Mutex::new(SharedAiControl::default());
        let stop = AtomicBool::new(false);
        run_monitor(&home.0, &stop, &ctrl, &view, |batch| {
            let st = view.lock().unwrap();
            assert_eq!(st.ai_phase, phase);
            assert!(st.ai_running && st.ai_seen.is_some());
            assert!(matches!(
                &batch[0].1,
                wire::Command::AiBeacon {
                    state: AI_STATE_ATTN,
                    active: 1,
                    ..
                }
            ));
            stop.store(true, Ordering::Release);
        });
    }
}
