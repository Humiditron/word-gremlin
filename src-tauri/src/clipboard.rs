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

#[cfg(windows)]
fn clipboard_has_unicode_text() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn IsClipboardFormatAvailable(format: u32) -> i32;
    }
    const CF_UNICODETEXT: u32 = 13;
    // SAFETY: IsClipboardFormatAvailable queries format availability without opening the clipboard.
    unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) != 0 }
}

#[cfg(not(windows))]
fn clipboard_has_unicode_text() -> bool {
    true
}

#[cfg(windows)]
fn foreground_external_hwnd() -> isize {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    }
    // SAFETY: GetForegroundWindow and GetWindowThreadProcessId are standard Win32 user32 queries.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd == 0 {
            return 0;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == std::process::id() {
            0
        } else {
            hwnd
        }
    }
}

#[cfg(not(windows))]
fn foreground_external_hwnd() -> isize {
    0
}

struct ClipboardState {
    last_hash: u64,
    last_seq: u32,
    last_copy_at: Option<Instant>,
    last_source_hwnd: isize,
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
                last_source_hwnd: 0,
            }),
            enabled: Mutex::new(enabled),
        }
    }

    pub fn last_source_hwnd(&self) -> isize {
        self.state
            .lock()
            .map(|g| g.last_source_hwnd)
            .unwrap_or(0)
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
    /// - Double Ctrl+C (within 2.0s on same text): also emits dictionary lookup or re-summons finding.
    pub fn poll_once(&self, engine: &LexicalEngine) -> Result<Option<LexicalReport>, String> {
        let enabled = self.enabled.lock().map(|g| *g).unwrap_or(false);
        if !enabled {
            return Ok(None);
        }

        let seq = clipboard_sequence_number();
        {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| "Clipboard state lock poisoned".to_string())?;
            if seq != 0 && seq == guard.last_seq {
                return Ok(None);
            }
            if !clipboard_has_unicode_text() {
                guard.last_seq = seq;
                return Ok(None);
            }
        }

        let text = {
            let mut cb = Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
            match cb.get_text() {
                Ok(t) => t,
                Err(_) => {
                    if let Ok(mut guard) = self.state.lock() {
                        guard.last_seq = seq;
                    }
                    return Ok(None);
                }
            }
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
            let hwnd = foreground_external_hwnd();
            if hwnd != 0 {
                guard.last_source_hwnd = hwnd;
            }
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
mod win_input {
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MOUSEINPUT {
        pub dx: i32,
        pub dy: i32,
        pub mouse_data: u32,
        pub dw_flags: u32,
        pub time: u32,
        pub dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct KEYBDINPUT {
        pub w_vk: u16,
        pub w_scan: u16,
        pub dw_flags: u32,
        pub time: u32,
        pub dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub union INPUT_UNION {
        pub mi: MOUSEINPUT,
        pub ki: KEYBDINPUT,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct INPUT {
        pub r#type: u32,
        pub u: INPUT_UNION,
    }

    pub const INPUT_KEYBOARD: u32 = 1;
    pub const KEYEVENTF_KEYUP: u32 = 0x0002;
    pub const VK_CONTROL: u16 = 0x11;
    pub const VK_V: u16 = 0x56;

    #[link(name = "user32")]
    extern "system" {
        pub fn IsWindow(hwnd: isize) -> i32;
        pub fn SetForegroundWindow(hwnd: isize) -> i32;
        pub fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
    }
}

#[cfg(windows)]
pub fn synthesize_ctrl_v(target_hwnd: isize) {
    use win_input::*;
    // SAFETY: IsWindow / SetForegroundWindow / SendInput use standard Win32 structs.
    unsafe {
        if target_hwnd != 0 && IsWindow(target_hwnd) != 0 {
            let _ = SetForegroundWindow(target_hwnd);
            std::thread::sleep(Duration::from_millis(60));
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }

        let key = |vk: u16, flags: u32| INPUT {
            r#type: INPUT_KEYBOARD,
            u: INPUT_UNION {
                ki: KEYBDINPUT {
                    w_vk: vk,
                    w_scan: 0,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        };

        let inputs = [
            key(VK_CONTROL, 0),
            key(VK_V, 0),
            key(VK_V, KEYEVENTF_KEYUP),
            key(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(not(windows))]
pub fn synthesize_ctrl_v(_target_hwnd: isize) {}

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

#[cfg(all(test, windows, target_pointer_width = "64"))]
mod tests {
    use super::win_input::INPUT;

    #[test]
    fn win32_input_struct_size_is_40_bytes() {
        assert_eq!(std::mem::size_of::<INPUT>(), 40);
    }
}
