//! Shared interpretation of AI provider data. No UI or device protocol here.
pub mod dates;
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

pub struct Quota {
    pub driver: String,
    pub instance: String,
    pub name: String,
    pub checked: Option<i64>,
    pub spare: u32,
    pub windows: Vec<Window>,
}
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skips_invalid_windows_and_handles_offsets() {
        let q = quota(r#"{"driver":"codex","usageLimits":{"checkedAt":"2026-12-15T08:00:00+08:00","windows":[{"usedPercent":"NaN"},{"usedPercent":7.5,"resetsAt":"2026-12-15T01:00:00Z"}]}}"#).unwrap();
        assert_eq!(q.windows.len(), 1);
        assert_eq!(q.windows[0].reset.unwrap() - q.checked.unwrap(), 3600);
        assert!(quota(r#"{"enabled":false,"usageLimits":{"windows":[{"usedPercent":5}]}}"#).is_none());
    }
}
