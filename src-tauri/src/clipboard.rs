/*
######################################################
||                                                  ||
||  File:       clipboard.rs                        ||
||  Abstract:   Clipboard monitor & paste.          ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Clipboard polling watcher and OS paste automation.

use crate::lexical::{LexicalEngine, LexicalReport};
use arboard::Clipboard;
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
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
        self.state.lock().map(|g| g.last_source_hwnd).unwrap_or(0)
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
#[expect(
    clippy::upper_case_acronyms,
    reason = "Win32 FFI structs match Microsoft SDK names."
)]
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
    pub const VK_SHIFT: i32 = 0x10;
    pub const VK_MENU: i32 = 0x12;
    pub const VK_LWIN: i32 = 0x5B;
    pub const VK_RWIN: i32 = 0x5C;
    pub const VK_V: u16 = 0x56;
    pub const SW_RESTORE: i32 = 9;

    #[link(name = "user32")]
    extern "system" {
        pub fn IsWindow(hwnd: isize) -> i32;
        pub fn IsIconic(hwnd: isize) -> i32;
        pub fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        pub fn GetForegroundWindow() -> isize;
        pub fn SetForegroundWindow(hwnd: isize) -> i32;
        pub fn BringWindowToTop(hwnd: isize) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        pub fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        pub fn GetAsyncKeyState(v_key: i32) -> i16;
        pub fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetCurrentThreadId() -> u32;
    }
}

#[cfg(windows)]
pub fn synthesize_ctrl_v(target_hwnd: isize) {
    use win_input::{
        AttachThreadInput, BringWindowToTop, GetAsyncKeyState, GetCurrentThreadId,
        GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, SendInput,
        SetForegroundWindow, ShowWindow, INPUT, INPUT_KEYBOARD, INPUT_UNION, KEYBDINPUT,
        KEYEVENTF_KEYUP, SW_RESTORE, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
    };
    // SAFETY: Win32 window focus, key state, and SendInput calls with valid structs.
    unsafe {
        if target_hwnd != 0 && IsWindow(target_hwnd) != 0 {
            if IsIconic(target_hwnd) != 0 {
                let _ = ShowWindow(target_hwnd, SW_RESTORE);
            }

            let cur_tid = GetCurrentThreadId();
            let fg_hwnd = GetForegroundWindow();
            let fg_tid = if fg_hwnd != 0 {
                GetWindowThreadProcessId(fg_hwnd, std::ptr::null_mut())
            } else {
                0
            };
            let target_tid = GetWindowThreadProcessId(target_hwnd, std::ptr::null_mut());

            let attached_fg =
                fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
            let attached_target = target_tid != 0
                && target_tid != cur_tid
                && target_tid != fg_tid
                && AttachThreadInput(cur_tid, target_tid, 1) != 0;

            let _ = BringWindowToTop(target_hwnd);
            let _ = SetForegroundWindow(target_hwnd);

            if attached_target {
                let _ = AttachThreadInput(cur_tid, target_tid, 0);
            }
            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, 0);
            }

            let mut focused = false;
            for _ in 0..27 {
                if GetForegroundWindow() == target_hwnd {
                    focused = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            if !focused {
                return;
            }
        } else {
            std::thread::sleep(Duration::from_millis(50));
        }

        // Wait up to 250ms for physical Shift/Alt/Win modifiers (e.g. from Ctrl+Shift+A) to release
        for _ in 0..17 {
            let down = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
                .iter()
                .any(|&vk| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0);
            if !down {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        std::thread::sleep(Duration::from_millis(40));

        let send_key = |vk: u16, flags: u32| {
            let inp = INPUT {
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
            SendInput(1, &inp, std::mem::size_of::<INPUT>() as i32);
        };

        send_key(VK_CONTROL, 0);
        std::thread::sleep(Duration::from_millis(15));
        send_key(VK_V, 0);
        std::thread::sleep(Duration::from_millis(15));
        send_key(VK_V, KEYEVENTF_KEYUP);
        send_key(VK_CONTROL, KEYEVENTF_KEYUP);
    }
}

#[cfg(not(windows))]
pub fn synthesize_ctrl_v(_target_hwnd: isize) {}

pub fn spawn_clipboard_watcher(
    app: AppHandle,
    sentinel: Arc<ClipboardSentinel>,
    engine: Arc<Mutex<LexicalEngine>>,
    shutdown: Arc<AtomicBool>,
) {
    if let Err(err) = std::thread::Builder::new()
        .name("gremlin-clipboard".to_string())
        .spawn(move || {
            while !shutdown.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(250));
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
            let report_opt = {
                let Ok(eng) = engine.lock() else {
                    continue;
                };
                match sentinel.poll_once(&eng) {
                    Ok(opt) => opt,
                    Err(err) => {
                        tracing::debug!(error = %err, "Clipboard poll skipped");
                        None
                    }
                }
            };
            if let Some(report) = report_opt {
                if let Err(err) = app.emit(
                    "gremlin://lexical-finding",
                    ClipboardFindingEvent { report },
                ) {
                    tracing::warn!(error = %err, "Failed emitting lexical-finding event");
                }
            }
        }
        })
    {
        tracing::warn!(error = %err, "Failed to spawn clipboard watcher thread");
    }
}

#[cfg(all(test, windows, target_pointer_width = "64"))]
mod tests {
    use crate::clipboard::win_input::INPUT;

    #[test]
    fn win32_input_struct_size_is_40_bytes() {
        assert_eq!(std::mem::size_of::<INPUT>(), 40);
    }
}
