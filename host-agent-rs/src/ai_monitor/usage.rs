use super::*;
#[derive(Default, Clone)]
pub(super) struct PeriodAgg {
    pub(super) total_tokens: u64,
    pub(super) agy_tokens: u64,
    pub(super) codex_tokens: u64,
    pub(super) input_tokens: u64,
    pub(super) cache_tokens: u64,
    pub(super) output_tokens: u64,
    pub(super) sessions: u32,
    pub(super) cost_cents: u32,
    pub(super) saved_cents: u32,
}

#[derive(Default, Clone)]
pub(super) struct UsageDigest {
    pub(super) expires_at: i64,
    pub(super) periods: [PeriodAgg; 3],
    pub(super) models: Vec<(u8, u64, u32, u8, String)>, // (prov, tokens, cost_cents, pct, name)
    pub(super) curve_agy: String,
    pub(super) curve_cdx: String,
    pub(super) heat_98: String,
    pub(super) months: [String; 4],
    pub(super) latest_agy_model: String,
    pub(super) latest_cdx_model: String,
}

pub(super) fn scan_usage_summary(home: &Path) -> Option<UsageDigest> {
    scan_usage_summary_at(home, local_today_days(), today_epoch())
}

pub(super) fn scan_usage_summary_at(home: &Path, today: i64, now: i64) -> Option<UsageDigest> {
    let path = monolith_ai::t3(home)
        .join("userdata")
        .join("usage-summary-cache-v1.json");
    let raw = fs::read_to_string(&path).ok()?;
    let root = JsonParser::parse(&raw)?;
    let entries = root.get("entries")?.as_arr()?;

    // Pick the newest valid, non-expired summary entry by parsed readAt timestamp.
    // Malformed or out-of-window entries are skipped so valid entries still display.
    let mut best_buckets: Option<&[Json]> = None;
    let mut best_read_at: Option<i64> = None;
    for e in entries {
        let Some(s) = e.get("summary") else {
            continue;
        };
        let Some(ra) = s.get("readAt").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(read_at) = parse_iso8601_utc(ra) else {
            continue;
        };
        if !(now - 86_400..=now + 5).contains(&read_at) {
            continue;
        }
        let Some(buckets) = s.get("buckets").and_then(|v| v.as_arr()) else {
            continue;
        };
        if best_read_at.map_or(true, |cur| read_at >= cur) {
            best_buckets = Some(buckets);
            best_read_at = Some(read_at);
        }
    }
    let buckets = best_buckets?;
    let read_at = best_read_at?;

    let mut usage = aggregate_usage(buckets, today)?;
    usage.expires_at = read_at + 86_400;
    Some(usage)
}

pub(super) fn today_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub(super) fn aggregate_usage(buckets: &[Json], today: i64) -> Option<UsageDigest> {
    let mut periods = [
        PeriodAgg::default(),
        PeriodAgg::default(),
        PeriodAgg::default(),
    ];
    let mut model_map: HashMap<(u8, String), (u64, f64)> = HashMap::new();
    let mut day_agy: HashMap<i64, u64> = HashMap::new();
    let mut day_cdx: HashMap<i64, u64> = HashMap::new();
    let mut day_tot: HashMap<i64, u64> = HashMap::new();
    let mut latest_agy_day: i64 = -1;
    let mut latest_cdx_day: i64 = -1;
    let mut latest_agy_model = String::from("--");
    let mut latest_cdx_model = String::from("--");

    for b in buckets {
        let Some(day_str) = b.get("day").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(day_num) = parse_ymd(day_str) else {
            continue;
        };
        if day_num > today || day_num < today - 97 {
            continue;
        }
        let prov_str = b.get("provider").and_then(|v| v.as_str()).unwrap_or("");
        let prov = if prov_str == "antigravity" {
            PROV_AGY
        } else {
            PROV_CODEX
        };
        let model = b.get("model").and_then(|v| v.as_str()).unwrap_or("UNKNOWN");
        let Some(tot) = b.get("totals") else {
            continue;
        };

        let uncached = tot
            .get("uncachedInputTokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cached = tot
            .get("cachedInputTokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let cache_w = tot
            .get("cacheCreationTokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let out_t = tot
            .get("outputTokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let sum_tok = uncached + cached + cache_w + out_t;
        let cost = b.get("costUsd").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let saved = b
            .get("cacheSavingsUsd")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let sess = b.get("sessions").and_then(|v| v.as_u64()).unwrap_or(0) as u32;

        if prov == PROV_AGY && day_num >= latest_agy_day && sum_tok > 0 {
            latest_agy_day = day_num;
            latest_agy_model = sanitize_field(model, 20);
        } else if prov == PROV_CODEX && day_num >= latest_cdx_day && sum_tok > 0 {
            latest_cdx_day = day_num;
            latest_cdx_model = sanitize_field(model, 20);
        }

        *day_agy.entry(day_num).or_default() += if prov == PROV_AGY { sum_tok } else { 0 };
        *day_cdx.entry(day_num).or_default() += if prov == PROV_CODEX { sum_tok } else { 0 };
        *day_tot.entry(day_num).or_default() += sum_tok;
        if day_num < today - 89 {
            continue;
        }
        let add_to = |p: &mut PeriodAgg| {
            p.total_tokens = p.total_tokens.saturating_add(sum_tok);
            if prov == PROV_AGY {
                p.agy_tokens = p.agy_tokens.saturating_add(sum_tok);
            } else {
                p.codex_tokens = p.codex_tokens.saturating_add(sum_tok);
            }
            p.input_tokens = p.input_tokens.saturating_add(uncached + cache_w);
            p.cache_tokens = p.cache_tokens.saturating_add(cached);
            p.output_tokens = p.output_tokens.saturating_add(out_t);
            p.sessions = p.sessions.saturating_add(sess);
            p.cost_cents = p
                .cost_cents
                .saturating_add((cost * 100.0).round().max(0.0) as u32);
            p.saved_cents = p
                .saved_cents
                .saturating_add((saved * 100.0).round().max(0.0) as u32);
        };

        add_to(&mut periods[0]); // 90D
        if day_num >= today - 6 && day_num <= today {
            add_to(&mut periods[1]); // 7D
        }
        if day_num == today {
            add_to(&mut periods[2]); // TODAY
        }

        let entry = model_map
            .entry((prov, sanitize_field(model, 22)))
            .or_insert((0, 0.0));
        entry.0 = entry.0.saturating_add(sum_tok);
        entry.1 += cost;
    }

    // Top 3 models by token count
    let mut mvec: Vec<(u8, String, u64, f64)> = model_map
        .into_iter()
        .map(|((prov, name), (tk, c))| (prov, name, tk, c))
        .collect();
    mvec.sort_by(|a, b| b.2.cmp(&a.2));
    let tot_90_k = periods[0].total_tokens.max(1);
    let models = mvec
        .into_iter()
        .take(3)
        .map(|(prov, name, tk, c)| {
            let pct = ((tk * 100) / tot_90_k).min(100) as u8;
            (prov, tk, (c * 100.0).round().max(0.0) as u32, pct, name)
        })
        .collect();

    // 30-day dual-series curve (base36: 0..Z)
    let mut max_30 = 1u64;
    for d in (today - 29)..=today {
        max_30 = max_30
            .max(*day_agy.get(&d).unwrap_or(&0))
            .max(*day_cdx.get(&d).unwrap_or(&0));
    }
    let mut curve_agy = String::with_capacity(30);
    let mut curve_cdx = String::with_capacity(30);
    for d in (today - 29)..=today {
        let va = *day_agy.get(&d).unwrap_or(&0);
        let vc = *day_cdx.get(&d).unwrap_or(&0);
        let ba = if va == 0 {
            0
        } else {
            (((va as f64 / max_30 as f64) * 35.0).ceil() as u8).clamp(1, 35)
        };
        let bc = if vc == 0 {
            0
        } else {
            (((vc as f64 / max_30 as f64) * 35.0).ceil() as u8).clamp(1, 35)
        };
        curve_agy.push(b36_char(ba));
        curve_cdx.push(b36_char(bc));
    }

    // 98-day (14 weeks x 7 days) heatmap, log-scaled to levels 0..4
    // Align end of column 13 to Saturday of current week (1970-01-01 was Thursday=4)
    let today_dow = ((today + 4).rem_euclid(7)) as i64; // 0=Sun..6=Sat
    let end_sat = today + (6 - today_dow);
    let start_sun = end_sat - 97;

    let mut max_98 = 1u64;
    for d in start_sun..=end_sat {
        max_98 = max_98.max(*day_tot.get(&d).unwrap_or(&0));
    }
    let log_max = (max_98 as f64).ln_1p().max(1.0);
    let mut heat_98 = String::with_capacity(98);
    for col in 0..14i64 {
        for row in 0..7i64 {
            let d = start_sun + col * 7 + row;
            let v = if d > today {
                0
            } else {
                *day_tot.get(&d).unwrap_or(&0)
            };
            let lvl = if v == 0 {
                0u8
            } else {
                let r = (v as f64).ln_1p() / log_max;
                if r < 0.45 {
                    1
                } else if r < 0.68 {
                    2
                } else if r < 0.86 {
                    3
                } else {
                    4
                }
            };
            heat_98.push((b'0' + lvl) as char);
        }
    }

    let months = [
        month_abbr(civil_from_days(start_sun + 7).1).to_string(),
        month_abbr(civil_from_days(start_sun + 35).1).to_string(),
        month_abbr(civil_from_days(start_sun + 63).1).to_string(),
        month_abbr(civil_from_days(today).1).to_string(),
    ];

    Some(UsageDigest {
        expires_at: 0,
        periods,
        models,
        curve_agy,
        curve_cdx,
        heat_98,
        months,
        latest_agy_model,
        latest_cdx_model,
    })
}
