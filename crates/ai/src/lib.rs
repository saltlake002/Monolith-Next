//! Shared interpretation of AI provider data. No UI or device protocol here.
pub mod dates;
#[cfg(windows)]
pub mod sqlite;
use serde_json::Value;
use std::path::{Path, PathBuf};

fn source(home: &Path, name: &str, fallback: &str) -> PathBuf {
    // Explicit fixture homes must never redirect to a user's live database.
    if std::env::var_os("USERPROFILE").as_deref() == Some(home.as_os_str()) {
        if let Some(path) = std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute()) {
            return path;
        }
    }
    home.join(fallback)
}
pub fn t3(home: &Path) -> PathBuf {
    source(home, "T3CODE_HOME", ".t3")
}
pub fn codex(home: &Path) -> PathBuf {
    source(home, "CODEX_HOME", ".codex")
}

pub fn working(status: &str) -> bool {
    matches!(status, "starting" | "preparing" | "running" | "waiting" | "inProgress")
}

#[derive(Clone)]
pub struct Quota {
    pub driver: String,
    pub instance: String,
    pub name: String,
    pub checked: Option<i64>,
    pub spare: u32,
    pub windows: Vec<Window>,
}
#[derive(Clone)]
pub struct Window {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub used: f64,
    pub minutes: Option<f64>,
    pub reset: Option<i64>,
}
fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().into()
}
fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|x| x.is_finite())
}
fn time(v: &Value) -> Option<i64> {
    if let Some(s) = v.as_str() {
        return dates::parse_iso8601_utc(s);
    }
    let n = v.as_f64()?;
    let seconds = if n > 1e11 { n / 1000. } else { n };
    (0.0..=1e11).contains(&seconds).then_some(seconds as i64)
}
pub fn quota(raw: &str) -> Option<Quota> {
    let v: Value = serde_json::from_str(raw).ok()?;
    if v.get("enabled").is_some_and(|x| x.as_bool() != Some(true)) {
        return None;
    }
    let limits = v.get("usageLimits")?;
    let windows: Vec<_> = limits["windows"]
        .as_array()?
        .iter()
        .filter_map(|w| {
            Some(Window {
                id: text(w, "id"),
                kind: text(w, "kind"),
                label: text(w, "label"),
                used: number(&w["usedPercent"])?.clamp(0., 100.),
                minutes: number(&w["windowDurationMins"]).filter(|n| *n > 0.),
                reset: time(&w["resetsAt"]),
            })
        })
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(Quota {
        driver: text(&v, "driver"),
        instance: text(&v, "instanceId"),
        name: text(&v, "displayName"),
        checked: time(&limits["checkedAt"]),
        spare: limits["resetCredits"]["availableCount"].as_u64().and_then(|v| v.try_into().ok()).unwrap_or_default(),
        windows,
    })
}

/// Both clients read the same sorted provider list. Cache only parsed quota
/// fields, never entire JSON files. A failed read is retried on the next scan.
pub fn quotas(root: &Path) -> Option<Vec<Quota>> {
    use std::{
        collections::BTreeMap,
        fs,
        sync::{Mutex, OnceLock},
        time::SystemTime,
    };
    type Cache = BTreeMap<PathBuf, (SystemTime, u64, Quota)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let dir = fs::read_dir(root.join("caches")).ok()?;
    let mut prev = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let mut next = Cache::new();
    for entry in dir.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let Ok(time) = meta.modified() else { continue };
        if let Some(item) = prev.remove(&path).filter(|(at, len, _)| *at == time && *len == meta.len()) {
            next.insert(path, item);
        } else if let Some(q) = fs::read_to_string(&path).ok().and_then(|raw| quota(&raw)) {
            next.insert(path, (time, meta.len(), q));
        }
    }
    *prev = next;
    Some(prev.values().map(|(_, _, q)| q.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quota_list_recovers_from_torn_files_and_evicts_removed_accounts() {
        let root = std::env::temp_dir().join(format!("monolith-quota-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let dir = root.join("caches");
        assert!(quotas(&root).is_none());
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("account.json");
        std::fs::write(&f, "{").unwrap();
        assert!(quotas(&root).unwrap().is_empty());
        let sample = r#"{"usageLimits":{"windows":[{"usedPercent":8}]}}"#;
        std::fs::write(&f, sample).unwrap();
        for _ in 0..2 {
            assert_eq!(quotas(&root).unwrap()[0].windows[0].used, 8.);
        }
        std::fs::write(&f, sample.replace('8', "23")).unwrap();
        assert_eq!(quotas(&root).unwrap()[0].windows[0].used, 23.);
        std::fs::remove_file(f).unwrap();
        assert!(quotas(&root).unwrap().is_empty());
        std::fs::remove_dir(dir).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn skips_invalid_windows_and_handles_offsets() {
        let q = quota(r#"{"driver":"codex","usageLimits":{"checkedAt":"2026-12-15T08:00:00+08:00","windows":[{"usedPercent":"NaN"},{"usedPercent":7.5,"resetsAt":"2026-12-15T01:00:00Z"}]}}"#).unwrap();
        assert_eq!(q.windows.len(), 1);
        assert_eq!(q.windows[0].reset.unwrap() - q.checked.unwrap(), 3600);
        assert!(quota(r#"{"enabled":false,"usageLimits":{"windows":[{"usedPercent":5}]}}"#).is_none());
    }
}
