use crate::lexical::{LexicalEngine, LexicalReport};
use arboard::Clipboard;
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize)]
pub struct ClipboardFindingEvent {
    pub report: LexicalReport,
}

fn hash_text(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

pub struct ClipboardSentinel {
    last_hash: Mutex<u64>,
    enabled: Mutex<bool>,
}

impl ClipboardSentinel {
    pub fn new(enabled: bool) -> Self {
        Self {
            last_hash: Mutex::new(0),
            enabled: Mutex::new(enabled),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.enabled.lock() {
            *guard = enabled;
        }
    }

    /// Write accepted fix to the system clipboard and record its hash so we don't re-trigger.
    pub fn apply_fix(&self, corrected: &str) -> Result<(), String> {
        let mut cb = Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
        cb.set_text(corrected.to_string())
            .map_err(|e| format!("Failed to write clipboard: {e}"))?;
        if let Ok(mut guard) = self.last_hash.lock() {
            *guard = hash_text(corrected);
        }
        Ok(())
    }

    /// Read current clipboard text once without triggering duplicate hashes.
    pub fn poll_once(&self, engine: &LexicalEngine) -> Result<Option<LexicalReport>, String> {
        let enabled = self.enabled.lock().map(|g| *g).unwrap_or(false);
        if !enabled {
            return Ok(None);
        }
        let mut cb = Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
        let text = match cb.get_text() {
            Ok(t) => t,
            Err(_) => return Ok(None),
        };
        let h = hash_text(&text);
        {
            let mut guard = self
                .last_hash
                .lock()
                .map_err(|_| "Clipboard hash lock poisoned".to_string())?;
            if *guard == h {
                return Ok(None);
            }
            *guard = h;
        }
        let report = engine.inspect(&text)?;
        if report.skipped_as_noise || (report.issues.is_empty() && report.dict_entry.is_none()) {
            return Ok(None);
        }
        Ok(Some(report))
    }
}

pub fn spawn_clipboard_watcher(
    app: AppHandle,
    sentinel: Arc<ClipboardSentinel>,
    engine: Arc<Mutex<LexicalEngine>>,
) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(300));
        loop {
            interval.tick().await;
            let report_opt = {
                let Ok(eng) = engine.lock() else {
                    continue;
                };
                sentinel.poll_once(&eng).ok().flatten()
            };
            if let Some(report) = report_opt {
                let _ = app.emit("gremlin://lexical-finding", ClipboardFindingEvent { report });
            }
        }
    });
}
