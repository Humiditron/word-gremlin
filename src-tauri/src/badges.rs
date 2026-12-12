/*
######################################################
||                                                  ||
||  File:       badges.rs                           ||
||  Abstract:   Badge & radio state watcher.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const STALE_BADGE_MS: u64 = 6 * 60 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BadgeAction {
    pub id: String,
    pub label: String,
    pub tooltip: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExternalBadge {
    pub id: String,
    pub icon: String,
    pub text: String,
    pub tooltip: String,
    pub active: bool,
    #[serde(default)]
    pub updated_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click_action: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<BadgeAction>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn read_active_badges(badges_dir: &Path) -> Vec<ExternalBadge> {
    if !badges_dir.is_dir() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(badges_dir) else {
        return Vec::new();
    };
    let current_ms = now_ms();
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !ext.eq_ignore_ascii_case("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(badge) = serde_json::from_str::<ExternalBadge>(&raw) else {
            continue;
        };
        if !badge.active {
            continue;
        }
        if current_ms.saturating_sub(badge.updated_at_ms) > STALE_BADGE_MS {
            continue;
        }
        out.push(badge);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn spawn_badge_watcher(app: AppHandle, badges_dir: PathBuf) {
    let _ = fs::create_dir_all(&badges_dir);
    let radio_state_path = badges_dir.parent().map(|p| p.join("radio_state.json"));
    let _ = std::thread::Builder::new()
        .name("gremlin-badge-watcher".to_string())
        .spawn(move || {
            let mut last_snapshot: Option<String> = None;
            let mut last_radio_meta: Option<(Option<SystemTime>, u64)> = None;
            let mut last_radio_snapshot: Option<String> = None;
            loop {
                let badges = read_active_badges(&badges_dir);
                if let Ok(serialized) = serde_json::to_string(&badges) {
                    if last_snapshot.as_deref() != Some(serialized.as_str()) {
                        last_snapshot = Some(serialized);
                        let _ = app.emit("gremlin://badges-updated", &badges);
                    }
                }
                if let Some(ref rs_path) = radio_state_path {
                    if let Ok(meta) = fs::metadata(rs_path) {
                        let stamp = (meta.modified().ok(), meta.len());
                        if last_radio_meta.as_ref() != Some(&stamp) {
                            last_radio_meta = Some(stamp);
                            if let Ok(raw) = fs::read_to_string(rs_path) {
                                if last_radio_snapshot.as_deref() != Some(raw.as_str()) {
                                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                                    {
                                        last_radio_snapshot = Some(raw);
                                        let _ = app.emit("gremlin://radio-state", &val);
                                    }
                                }
                            }
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(400));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_active_and_filters_inactive_and_stale() {
        let dir = std::env::temp_dir().join(format!("gremlin_badges_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let fresh_ms = now_ms();
        let active_badge = ExternalBadge {
            id: "radio".to_string(),
            icon: "🎵".to_string(),
            text: "Song • Artist".to_string(),
            tooltip: "Station: 90s Alt".to_string(),
            active: true,
            updated_at_ms: fresh_ms,
            click_action: Some("radio_toggle".to_string()),
            actions: Vec::new(),
        };
        let badge_path = dir.join("radio.json");
        fs::write(&badge_path, serde_json::to_string(&active_badge).unwrap()).unwrap();

        let stale_badge = ExternalBadge {
            id: "stale".to_string(),
            icon: "⏰".to_string(),
            text: "Old".to_string(),
            tooltip: "Old".to_string(),
            active: true,
            updated_at_ms: fresh_ms.saturating_sub(STALE_BADGE_MS + 10_000),
            click_action: None,
            actions: Vec::new(),
        };
        fs::write(
            dir.join("stale.json"),
            serde_json::to_string(&stale_badge).unwrap(),
        )
        .unwrap();

        let list = read_active_badges(&dir);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "radio");
        assert_eq!(list[0].text, "Song • Artist");

        let mut inactive = active_badge;
        inactive.active = false;
        fs::write(&badge_path, serde_json::to_string(&inactive).unwrap()).unwrap();

        let list_after = read_active_badges(&dir);
        assert!(list_after.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
