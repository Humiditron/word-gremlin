use crate::lexical::{LexicalEngine, LexicalReport};
use arboard::Clipboard;
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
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

#[cfg(windows)]
fn clipboard_sequence_number() -> u32 {
    #[link(name = "user32")]
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }
    // SAFETY: GetClipboardSequenceNumber takes no pointers and returns a u32 counter.
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(not(windows))]
fn clipboard_sequence_number() -> u32 {
    0
}

struct ClipboardState {
    last_hash: u64,
    last_seq: u32,
    last_copy_at: Option<Instant>,
}

pub struct ClipboardSentinel {
    state: Mutex<ClipboardState>,
    enabled: Mutex<bool>,
}

impl ClipboardSentinel {
    pub fn new(enabled: bool) -> Self {
        Self {
            state: Mutex::new(ClipboardState {
                last_hash: 0,
                last_seq: clipboard_sequence_number(),
                last_copy_at: None,
            }),
            enabled: Mutex::new(enabled),
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.enabled.lock() {
            *guard = enabled;
        }
    }

    /// Write accepted fix to the system clipboard and record its hash/sequence so we don't re-trigger.
    pub fn apply_fix(&self, corrected: &str) -> Result<(), String> {
        let mut cb = Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
        cb.set_text(corrected.to_string())
            .map_err(|e| format!("Failed to write clipboard: {e}"))?;
        if let Ok(mut guard) = self.state.lock() {
            guard.last_hash = hash_text(corrected);
            guard.last_seq = clipboard_sequence_number();
            guard.last_copy_at = None;
        }
        Ok(())
    }

    /// Poll clipboard:
    /// - Single Ctrl+C: emits only when spelling/grammar issues are found (words, sentences, or paragraphs).
    /// - Double Ctrl+C (within 1.5s on same text): also emits dictionary lookup or re-summons finding.
    pub fn poll_once(&self, engine: &LexicalEngine) -> Result<Option<LexicalReport>, String> {
        let enabled = self.enabled.lock().map(|g| *g).unwrap_or(false);
        if !enabled {
            return Ok(None);
        }

        let seq = clipboard_sequence_number();
        let mut cb = Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
        let text = match cb.get_text() {
            Ok(t) => t,
            Err(_) => return Ok(None),
        };
        let h = hash_text(&text);

        let is_double_copy = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| "Clipboard state lock poisoned".to_string())?;

            let same_seq = seq != 0 && seq == guard.last_seq;
            let same_hash = h == guard.last_hash;

            if same_seq || (seq == 0 && same_hash) {
                return Ok(None);
            }

            let double_copy = same_hash
                && guard
                    .last_copy_at
                    .map(|t| t.elapsed() <= Duration::from_millis(2000))
                    .unwrap_or(false);

            guard.last_hash = h;
            guard.last_seq = seq;
            guard.last_copy_at = Some(Instant::now());
            double_copy
        };

        let report = engine.inspect(&text)?;
        if report.skipped_as_noise {
            return Ok(None);
        }

        if !report.issues.is_empty() {
            return Ok(Some(report));
        }

        if is_double_copy {
            return Ok(Some(report));
        }

        Ok(None)
    }
}

#[cfg(windows)]
pub fn synthesize_ctrl_v() {
    #[link(name = "user32")]
    extern "system" {
        fn keybd_event(b_vk: u8, b_scan: u8, dw_flags: u32, dw_extra_info: usize);
    }
    const VK_CONTROL: u8 = 0x11;
    const VK_V: u8 = 0x56;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    std::thread::sleep(Duration::from_millis(50));
    // SAFETY: keybd_event synthesizes standard Ctrl+V keystrokes.
    unsafe {
        keybd_event(VK_CONTROL, 0, 0, 0);
        keybd_event(VK_V, 0, 0, 0);
        keybd_event(VK_V, 0, KEYEVENTF_KEYUP, 0);
        keybd_event(VK_CONTROL, 0, KEYEVENTF_KEYUP, 0);
    }
}

#[cfg(not(windows))]
pub fn synthesize_ctrl_v() {}

pub fn spawn_clipboard_watcher(
    app: AppHandle,
    sentinel: Arc<ClipboardSentinel>,
    engine: Arc<Mutex<LexicalEngine>>,
) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(250));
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
