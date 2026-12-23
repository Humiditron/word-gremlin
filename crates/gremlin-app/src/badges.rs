/*
######################################################
||                                                  ||
||  File:       badges.rs                           ||
||  Abstract:   Event-driven badge & radio watcher. ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Event-driven external badge and radio state file watcher.

use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const STALE_BADGE_MS: u64 = 6 * 60 * 60 * 1000;
const DEBOUNCE_WINDOW: Duration = Duration::from_millis(50);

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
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

#[derive(Default)]
struct WatcherSnapshots {
    last_badges: Option<String>,
    last_radio_meta: Option<(Option<SystemTime>, u64)>,
    last_radio_snapshot: Option<String>,
}

fn emit_if_changed(
    app: &AppHandle,
    badges_dir: &Path,
    radio_state_path: Option<&Path>,
    state: &mut WatcherSnapshots,
) {
    let badges = read_active_badges(badges_dir);
    if let Ok(serialized) = serde_json::to_string(&badges) {
        if state.last_badges.as_deref() != Some(serialized.as_str()) {
            state.last_badges = Some(serialized);
            if let Err(err) = app.emit("gremlin://badges-updated", &badges) {
                tracing::warn!(error = %err, "Failed emitting badges-updated event");
            }
        }
    }
    if let Some(rs_path) = radio_state_path {
        if let Ok(meta) = fs::metadata(rs_path) {
            let stamp = (meta.modified().ok(), meta.len());
            if state.last_radio_meta.as_ref() != Some(&stamp) {
                state.last_radio_meta = Some(stamp);
                if let Ok(raw) = fs::read_to_string(rs_path) {
                    if state.last_radio_snapshot.as_deref() != Some(raw.as_str()) {
                        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                            state.last_radio_snapshot = Some(raw);
                            if let Err(err) = app.emit("gremlin://radio-state", &val) {
                                tracing::warn!(error = %err, "Failed emitting radio-state event");
                            }
                        }
                    }
                }
            }
        }
    }
}

fn is_relevant_path(path: &Path, badges_dir: &Path, radio_state_path: Option<&Path>) -> bool {
    if let Some(rs_path) = radio_state_path {
        if path == rs_path || path.file_name() == rs_path.file_name() {
            return true;
        }
    }
    path.starts_with(badges_dir)
}

/// Spawns the event-driven badge and radio-state file watcher thread until `shutdown` is set.
pub fn spawn_badge_watcher(app: AppHandle, badges_dir: PathBuf, shutdown: Arc<AtomicBool>) {
    if let Err(err) = fs::create_dir_all(&badges_dir) {
        tracing::warn!(
            path = %badges_dir.display(),
            error = %err,
            "Failed to create badges directory"
        );
    }
    let radio_state_path = badges_dir.parent().map(|p| p.join("radio_state.json"));
    let watch_root = badges_dir
        .parent()
        .map_or_else(|| badges_dir.clone(), Path::to_path_buf);

    if let Err(err) = std::thread::Builder::new()
        .name("gremlin-badge-watcher".to_string())
        .spawn(move || {
            let mut snapshots = WatcherSnapshots::default();
            emit_if_changed(
                &app,
                &badges_dir,
                radio_state_path.as_deref(),
                &mut snapshots,
            );

            let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
            let mut watcher = match RecommendedWatcher::new(tx, Config::default()) {
                Ok(w) => w,
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        "Failed to initialize filesystem watcher; falling back to 500ms polling"
                    );
                    while !shutdown.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(500));
                        if shutdown.load(Ordering::Relaxed) {
                            break;
                        }
                        emit_if_changed(
                            &app,
                            &badges_dir,
                            radio_state_path.as_deref(),
                            &mut snapshots,
                        );
                    }
                    return;
                }
            };

            if let Err(err) = watcher.watch(&watch_root, RecursiveMode::Recursive) {
                tracing::warn!(
                    path = %watch_root.display(),
                    error = %err,
                    "Failed to watch data directory; falling back to 500ms polling"
                );
                while !shutdown.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(500));
                    if shutdown.load(Ordering::Relaxed) {
                        break;
                    }
                    emit_if_changed(
                        &app,
                        &badges_dir,
                        radio_state_path.as_deref(),
                        &mut snapshots,
                    );
                }
                return;
            }

            tracing::info!(path = %watch_root.display(), "Started event-driven badge & radio watcher");

            while !shutdown.load(Ordering::Relaxed) {
                let first_res = match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(ev) => ev,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                };
                let mut should_check = match first_res {
                    Ok(ev) => ev
                        .paths
                        .iter()
                        .any(|p| is_relevant_path(p, &badges_dir, radio_state_path.as_deref())),
                    Err(err) => {
                        tracing::warn!(error = %err, "Filesystem watcher error");
                        false
                    }
                };

                let deadline = Instant::now() + DEBOUNCE_WINDOW;
                while !shutdown.load(Ordering::Relaxed) {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        break;
                    };
                    match rx.recv_timeout(remaining) {
                        Ok(Ok(ev)) => {
                            if ev.paths.iter().any(|p| {
                                is_relevant_path(p, &badges_dir, radio_state_path.as_deref())
                            }) {
                                should_check = true;
                            }
                        }
                        Ok(Err(err)) => {
                            tracing::warn!(error = %err, "Filesystem watcher error during debounce");
                        }
                        Err(_) => break,
                    }
                }

                if should_check && !shutdown.load(Ordering::Relaxed) {
                    emit_if_changed(
                        &app,
                        &badges_dir,
                        radio_state_path.as_deref(),
                        &mut snapshots,
                    );
                }
            }
        })
    {
        tracing::error!(
            error = %err,
            "Failed to spawn gremlin-badge-watcher thread"
        );
    }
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
            details: None,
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
            details: None,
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
        assert_eq!(list_after, [] as [ExternalBadge; 0]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relevant_path_matches_badges_and_radio_state() {
        let data_dir = PathBuf::from("/tmp/wg_data");
        let badges_dir = data_dir.join("badges");
        let radio_state = data_dir.join("radio_state.json");

        assert!(is_relevant_path(
            &badges_dir.join("radio.json"),
            &badges_dir,
            Some(&radio_state)
        ));
        assert!(is_relevant_path(
            &radio_state,
            &badges_dir,
            Some(&radio_state)
        ));
        assert!(!is_relevant_path(
            &data_dir.join("logs/word-gremlin.log"),
            &badges_dir,
            Some(&radio_state)
        ));
    }
}
