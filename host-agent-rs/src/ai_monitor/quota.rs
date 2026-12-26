use super::*;
#[derive(Clone)]
pub(super) struct QuotaRow {
    pub(super) provider: u8,
    pub(super) rem_pct: i8,
    pub(super) pace_pct: i8,
    pub(super) reset_str: String,
    pub(super) label: String,
}

impl Default for QuotaRow {
    fn default() -> Self {
        Self {
            provider: PROV_CODEX,
            rem_pct: -1,
            pace_pct: -1,
            reset_str: "--".to_string(),
            label: "--".to_string(),
        }
    }
}

pub(super) fn scan_quotas(home: &Path, now_epoch: i64) -> [QuotaRow; 6] {
    let mut out = [
        QuotaRow {
            provider: PROV_CODEX,
            label: "SESSION 5H".into(),
            ..Default::default()
        },
        QuotaRow {
            provider: PROV_CODEX,
            label: "WEEKLY 7D".into(),
            ..Default::default()
        },
        QuotaRow {
            provider: PROV_AGY,
            label: "GEMINI 5H".into(),
            ..Default::default()
        },
        QuotaRow {
            provider: PROV_AGY,
            label: "GEMINI 7D".into(),
            ..Default::default()
        },
        QuotaRow {
            provider: PROV_AGY,
            label: "CLAUDE/GPT 5H".into(),
            ..Default::default()
        },
        QuotaRow {
            provider: PROV_AGY,
            label: "CLAUDE/GPT 7D".into(),
            ..Default::default()
        },
    ];
    let Ok(entries) = fs::read_dir(monolith_ai::t3(home).join("caches")) else {
        return out;
    };
    // Pick a whole account per device lane. Never mix one account's weekly
    // window into another account's session when a window disappears.
    let mut best = [None, None];
    for path in entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
    {
        let Some(q) = fs::read_to_string(path)
            .ok()
            .and_then(|s| monolith_ai::quota(&s))
        else {
            continue;
        };
        let lane = match q.driver.as_str() {
            "codex" => 0,
            "antigravity" => 1,
            _ => continue,
        };
        let Some(checked) = q
            .checked
            .filter(|t| (now_epoch - 3600..=now_epoch + 5).contains(t))
        else {
            continue;
        };
        if best[lane].as_ref().is_none_or(|b: &monolith_ai::Quota| {
            (checked, &q.instance) > (b.checked.unwrap_or(0), &b.instance)
        }) {
            best[lane] = Some(q);
        }
    }
    for q in best.into_iter().flatten() {
        for w in q.windows {
            let i = match (q.driver.as_str(), w.id.as_str(), w.kind.as_str()) {
                ("codex", "primary", _) | ("codex", _, "session") => 0,
                ("codex", "secondary", _) | ("codex", _, "weekly") => 1,
                ("antigravity", "gemini-5h", _) => 2,
                ("antigravity", "gemini-weekly", _) => 3,
                ("antigravity", "3p-5h", _) => 4,
                ("antigravity", "3p-weekly", _) => 5,
                _ => continue,
            };
            if w.reset.is_some_and(|t| t <= now_epoch) {
                continue;
            }
            let r = &mut out[i];
            r.rem_pct = (100. - w.used).round() as i8;
            if let Some(reset) = w.reset {
                let left = reset - now_epoch;
                r.reset_str = fmt_reset_short(left);
                if let Some(m) = w.minutes {
                    r.pace_pct = (left as f64 / (m * 60.) * 100.).round().clamp(0., 100.) as i8;
                }
            } else if r.rem_pct == 100 {
                r.reset_str = "FULL".into();
            }
        }
    }
    out
}
