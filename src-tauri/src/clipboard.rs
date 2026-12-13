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

use crate::lexical::{LexicalEngine, LexicalError, LexicalReport};
use arboard::Clipboard;

/// Errors produced by clipboard monitoring and paste-fix operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ClipboardError {
    /// Failed to open the system clipboard.
    #[error("Clipboard unavailable: {0}")]
    Unavailable(#[source] arboard::Error),
    /// Failed to write corrected text to the system clipboard.
    #[error("Failed to write clipboard: {0}")]
    WriteFailed(#[source] arboard::Error),
    /// Clipboard state mutex was poisoned.
    #[error("{0}")]
    LockPoisoned(String),
    /// Lexical inspection of clipboard text failed.
    #[error(transparent)]
    Lexical(#[from] LexicalError),
}
use serde::Serialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
#[cfg(windows)]
use std::sync::atomic::AtomicIsize;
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
const fn clipboard_sequence_number() -> u32 {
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
const fn clipboard_has_unicode_text() -> bool {
    true
}

/// Opaque native window handle (`HWND` on Windows; `0` when absent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct WindowHandle(isize);

impl WindowHandle {
    /// Sentinel representing no window handle (`0`).
    pub const NONE: Self = Self(0);

    /// Wraps a raw OS window handle value.
    #[cfg_attr(not(windows), allow(dead_code))]
    #[must_use]
    pub const fn new(raw: isize) -> Self {
        Self(raw)
    }

    /// Returns `true` if this handle is non-zero.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }

    /// Returns the underlying raw `isize` handle.
    #[cfg_attr(not(windows), allow(dead_code))]
    #[must_use]
    pub const fn as_raw(self) -> isize {
        self.0
    }
}

#[cfg(windows)]
fn foreground_external_hwnd() -> WindowHandle {
    #[link(name = "user32")]
    extern "system" {
        fn GetForegroundWindow() -> isize;
        fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    }
    // SAFETY: GetForegroundWindow and GetWindowThreadProcessId are standard Win32 user32 queries.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd == 0 {
            return WindowHandle::NONE;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &raw mut pid);
        if pid == std::process::id() {
            WindowHandle::NONE
        } else {
            WindowHandle::new(hwnd)
        }
    }
}

#[cfg(not(windows))]
const fn foreground_external_hwnd() -> WindowHandle {
    WindowHandle::NONE
}

const MIN_DOUBLE_COPY_MS: u64 = 120;
const MAX_DOUBLE_COPY_MS: u64 = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopyAction {
    Ignore,
    SingleCopy,
    DoubleCopy,
}

struct ClipboardState {
    last_hash: u64,
    last_seq: u32,
    last_copy_at: Option<Instant>,
    last_source_hwnd: WindowHandle,
}

fn classify_clipboard_update(
    state: &mut ClipboardState,
    seq: u32,
    hash: u64,
    now: Instant,
) -> CopyAction {
    let same_seq = seq != 0 && seq == state.last_seq;
    let same_hash = hash == state.last_hash;

    if same_seq || (seq == 0 && same_hash) {
        return CopyAction::Ignore;
    }

    if same_hash {
        if let Some(prev) = state.last_copy_at {
            let elapsed = now.saturating_duration_since(prev);
            if elapsed < Duration::from_millis(MIN_DOUBLE_COPY_MS) {
                // Coalesce multi-format WM_CLIPBOARDUPDATE bursts from a single Ctrl+C
                // without resetting last_copy_at, so an intentional fast 2nd Ctrl+C still works.
                state.last_seq = seq;
                return CopyAction::Ignore;
            }
            if elapsed <= Duration::from_millis(MAX_DOUBLE_COPY_MS) {
                state.last_hash = hash;
                state.last_seq = seq;
                state.last_copy_at = None;
                return CopyAction::DoubleCopy;
            }
        }
    }

    state.last_hash = hash;
    state.last_seq = seq;
    state.last_copy_at = Some(now);
    CopyAction::SingleCopy
}

fn read_clipboard_text_with_retry() -> Result<Option<String>, ClipboardError> {
    const MAX_ATTEMPTS: usize = 3;
    const RETRY_DELAY_MS: u64 = 15;

    for attempt in 0..MAX_ATTEMPTS {
        match Clipboard::new() {
            Ok(mut cb) => match cb.get_text() {
                Ok(text) => return Ok(Some(text)),
                Err(_) if attempt + 1 < MAX_ATTEMPTS => {
                    std::thread::sleep(Duration::from_millis(RETRY_DELAY_MS));
                }
                Err(_) => return Ok(None),
            },
            Err(_) if attempt + 1 < MAX_ATTEMPTS => {
                std::thread::sleep(Duration::from_millis(RETRY_DELAY_MS));
            }
            Err(err) => return Err(ClipboardError::Unavailable(err)),
        }
    }
    Ok(None)
}

pub struct ClipboardSentinel {
    state: Mutex<ClipboardState>,
    enabled: Mutex<bool>,
}

impl ClipboardSentinel {
    /// Creates a new [`ClipboardSentinel`] initialized with the current OS clipboard sequence number.
    #[cfg_attr(not(windows), allow(clippy::missing_const_for_fn))]
    #[must_use]
    pub fn new(enabled: bool) -> Self {
        Self {
            state: Mutex::new(ClipboardState {
                last_hash: 0,
                last_seq: clipboard_sequence_number(),
                last_copy_at: None,
                last_source_hwnd: WindowHandle::NONE,
            }),
            enabled: Mutex::new(enabled),
        }
    }

    /// Returns the native window handle (`HWND`) that held focus when the last clipboard copy was observed.
    #[must_use]
    pub fn last_source_hwnd(&self) -> WindowHandle {
        self.state
            .lock()
            .map_or(WindowHandle::NONE, |g| g.last_source_hwnd)
    }

    /// Enables or disables passive clipboard monitoring.
    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.enabled.lock() {
            *guard = enabled;
        }
    }

    /// Write accepted fix to the system clipboard and record its hash/sequence so we don't re-trigger.
    ///
    /// # Errors
    ///
    /// Returns an error if the system clipboard cannot be opened or written.
    pub fn apply_fix(&self, corrected: &str) -> Result<(), ClipboardError> {
        let mut cb = Clipboard::new().map_err(ClipboardError::Unavailable)?;
        cb.set_text(corrected.to_string())
            .map_err(ClipboardError::WriteFailed)?;
        if let Ok(mut guard) = self.state.lock() {
            guard.last_hash = hash_text(corrected);
            guard.last_seq = clipboard_sequence_number();
            guard.last_copy_at = None;
        }
        Ok(())
    }

    /// Poll clipboard:
    /// - Single `Ctrl+C`: emits only when spelling/grammar issues are found (words, sentences, or paragraphs).
    /// - Double `Ctrl+C` (within 2.0s on same text): also emits dictionary lookup or re-summons finding.
    ///
    /// # Errors
    ///
    /// Returns an error if the clipboard state mutex is poisoned or reading clipboard text fails.
    pub fn poll_once(
        &self,
        engine: &LexicalEngine,
    ) -> Result<Option<LexicalReport>, ClipboardError> {
        let enabled = self.enabled.lock().is_ok_and(|g| *g);
        if !enabled {
            return Ok(None);
        }

        let seq = clipboard_sequence_number();
        {
            let mut guard = self.state.lock().map_err(|_| {
                ClipboardError::LockPoisoned("Clipboard state lock poisoned".to_string())
            })?;
            if seq != 0 && seq == guard.last_seq {
                return Ok(None);
            }
            if !clipboard_has_unicode_text() {
                guard.last_seq = seq;
                return Ok(None);
            }
        }

        let Some(text) = read_clipboard_text_with_retry()? else {
            return Ok(None);
        };
        let h = hash_text(&text);

        let action = {
            let mut guard = self.state.lock().map_err(|_| {
                ClipboardError::LockPoisoned("Clipboard state lock poisoned".to_string())
            })?;

            let action = classify_clipboard_update(&mut guard, seq, h, Instant::now());
            if action == CopyAction::Ignore {
                return Ok(None);
            }
            let hwnd = foreground_external_hwnd();
            if hwnd.is_valid() {
                guard.last_source_hwnd = hwnd;
            }
            action
        };

        let report = engine.inspect(&text)?;
        if report.skipped_as_noise {
            return Ok(None);
        }

        if !report.issues.is_empty() {
            return Ok(Some(report));
        }

        if action == CopyAction::DoubleCopy {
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
    pub const VK_LBUTTON: i32 = 0x01;
    pub const VK_RBUTTON: i32 = 0x02;
    pub const VK_CONTROL: u16 = 0x11;
    pub const VK_SHIFT: i32 = 0x10;
    pub const VK_MENU: i32 = 0x12;
    pub const VK_LWIN: i32 = 0x5B;
    pub const VK_RWIN: i32 = 0x5C;
    pub const VK_V: u16 = 0x56;
    pub const SW_RESTORE: i32 = 9;
    pub const ASFW_ANY: u32 = u32::MAX;
    pub const PM_NOREMOVE: u32 = 0x0000;

    #[repr(C)]
    #[derive(Default)]
    pub struct POINT {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct MSG {
        pub hwnd: isize,
        pub message: u32,
        pub w_param: usize,
        pub l_param: isize,
        pub time: u32,
        pub pt: POINT,
    }

    #[link(name = "user32")]
    extern "system" {
        pub fn IsWindow(hwnd: isize) -> i32;
        pub fn IsIconic(hwnd: isize) -> i32;
        pub fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
        pub fn GetForegroundWindow() -> isize;
        pub fn SetForegroundWindow(hwnd: isize) -> i32;
        pub fn BringWindowToTop(hwnd: isize) -> i32;
        pub fn SwitchToThisWindow(hwnd: isize, f_alt_tab: i32);
        pub fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
        pub fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
        pub fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: i32) -> i32;
        pub fn PeekMessageW(
            lp_msg: *mut MSG,
            hwnd: isize,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
            w_remove_msg: u32,
        ) -> i32;
        pub fn GetAsyncKeyState(v_key: i32) -> i16;
        pub fn SendInput(c_inputs: u32, p_inputs: *const INPUT, cb_size: i32) -> u32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetCurrentThreadId() -> u32;
    }
}

/// Attempts to restore foreground focus to `target_hwnd` on Windows.
///
/// Returns `true` if `target_hwnd` is the foreground window after the attempt.
#[cfg(windows)]
pub fn restore_foreground_window(target_hwnd: WindowHandle) -> bool {
    use win_input::{
        AllowSetForegroundWindow, AttachThreadInput, BringWindowToTop, GetCurrentThreadId,
        GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, PeekMessageW,
        SetForegroundWindow, ShowWindow, SwitchToThisWindow, ASFW_ANY, MSG, PM_NOREMOVE,
        SW_RESTORE,
    };
    let raw_hwnd = target_hwnd.as_raw();
    if !target_hwnd.is_valid() {
        return false;
    }
    // SAFETY: Standard Win32 window focus queries and thread-input attachment with valid pointers.
    unsafe {
        if IsWindow(raw_hwnd) == 0 {
            return false;
        }
        if GetForegroundWindow() == raw_hwnd {
            return true;
        }

        // Ensure the calling thread has a Win32 message queue before calling AttachThreadInput.
        let mut msg = MSG::default();
        let _ = PeekMessageW(&raw mut msg, 0, 0, 0, PM_NOREMOVE);

        if IsIconic(raw_hwnd) != 0 {
            let _ = ShowWindow(raw_hwnd, SW_RESTORE);
        }

        let mut target_pid: u32 = 0;
        let target_tid = GetWindowThreadProcessId(raw_hwnd, &raw mut target_pid);
        let _ = AllowSetForegroundWindow(if target_pid != 0 {
            target_pid
        } else {
            ASFW_ANY
        });

        let cur_tid = GetCurrentThreadId();
        let fg_hwnd = GetForegroundWindow();
        let fg_tid = if fg_hwnd != 0 {
            GetWindowThreadProcessId(fg_hwnd, std::ptr::null_mut())
        } else {
            0
        };

        let attached_fg =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        let attached_target = target_tid != 0
            && target_tid != cur_tid
            && target_tid != fg_tid
            && AttachThreadInput(cur_tid, target_tid, 1) != 0;

        let _ = BringWindowToTop(raw_hwnd);
        let _ = SetForegroundWindow(raw_hwnd);

        if attached_target {
            let _ = AttachThreadInput(cur_tid, target_tid, 0);
        }
        if attached_fg {
            let _ = AttachThreadInput(cur_tid, fg_tid, 0);
        }

        let mut focused = GetForegroundWindow() == raw_hwnd;
        if !focused {
            SwitchToThisWindow(raw_hwnd, 1);
            focused = GetForegroundWindow() == raw_hwnd;
        }
        tracing::debug!(
            target_hwnd = format_args!("{raw_hwnd:#x}"),
            focused,
            "restore_foreground_window completed"
        );
        focused
    }
}

/// No-op stub for `restore_foreground_window` on non-Windows targets.
#[cfg(not(windows))]
pub const fn restore_foreground_window(_target_hwnd: WindowHandle) -> bool {
    false
}

/// Restores focus to `target_hwnd` (if valid) and synthesizes a `Ctrl+V` paste keystroke on Windows.
#[cfg(windows)]
pub fn synthesize_ctrl_v(target_hwnd: WindowHandle) {
    use win_input::{
        GetAsyncKeyState, GetForegroundWindow, IsWindow, SendInput, INPUT, INPUT_KEYBOARD,
        INPUT_UNION, KEYBDINPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU,
        VK_RBUTTON, VK_RWIN, VK_SHIFT, VK_V,
    };
    let raw_hwnd = target_hwnd.as_raw();
    // SAFETY: Win32 window focus, key state, and SendInput calls with valid structs.
    unsafe {
        // Wait up to ~200ms for mouse buttons (e.g. from clicking Accept) to release before switching focus.
        for _ in 0..14 {
            let mouse_down = [VK_LBUTTON, VK_RBUTTON]
                .iter()
                .any(|&vk| (GetAsyncKeyState(vk) as u16 & 0x8000) != 0);
            if !mouse_down {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        if target_hwnd.is_valid() && IsWindow(raw_hwnd) != 0 {
            let mut focused = restore_foreground_window(target_hwnd);
            if !focused {
                for attempt in 0..30 {
                    if GetForegroundWindow() == raw_hwnd {
                        focused = true;
                        break;
                    }
                    if matches!(attempt, 1 | 3 | 6) && restore_foreground_window(target_hwnd) {
                        focused = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
            if !focused {
                tracing::warn!(
                    "Auto-paste skipped: could not restore focus to target HWND {raw_hwnd:#x}"
                );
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
            SendInput(1, &raw const inp, std::mem::size_of::<INPUT>() as i32);
        };

        send_key(VK_CONTROL, 0);
        std::thread::sleep(Duration::from_millis(15));
        send_key(VK_V, 0);
        std::thread::sleep(Duration::from_millis(15));
        send_key(VK_V, KEYEVENTF_KEYUP);
        send_key(VK_CONTROL, KEYEVENTF_KEYUP);
    }
}

/// No-op stub for `synthesize_ctrl_v` on non-Windows targets.
#[cfg(not(windows))]
pub const fn synthesize_ctrl_v(_target_hwnd: WindowHandle) {}

#[cfg(windows)]
static CLIPBOARD_LISTENER_HWND: AtomicIsize = AtomicIsize::new(0);

/// Signals the background clipboard listener window to close and exit its message loop.
#[cfg(windows)]
pub fn signal_clipboard_shutdown() {
    #[link(name = "user32")]
    extern "system" {
        fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    }
    const WM_CLOSE: u32 = 0x0010;
    let hwnd = CLIPBOARD_LISTENER_HWND.swap(0, Ordering::AcqRel);
    if hwnd != 0 {
        // SAFETY: Posting WM_CLOSE to a valid message-only window handle on shutdown.
        unsafe {
            let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

/// No-op shutdown signal for non-Windows targets.
#[cfg(not(windows))]
pub const fn signal_clipboard_shutdown() {}

#[cfg(windows)]
mod win_listener {
    use super::{
        signal_clipboard_shutdown, AppHandle, Arc, AtomicBool, ClipboardFindingEvent,
        ClipboardSentinel, Emitter, LexicalEngine, Mutex, Ordering, CLIPBOARD_LISTENER_HWND,
    };
    use std::ffi::c_void;

    const WM_DESTROY: u32 = 0x0002;
    const WM_CLOSE: u32 = 0x0010;
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_CLIPBOARDUPDATE: u32 = 0x031D;
    const HWND_MESSAGE: isize = -3;
    const GWLP_USERDATA: i32 = -21;

    #[repr(C)]
    struct WNDCLASSEXW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: isize,
    }

    #[repr(C)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct MSG {
        hwnd: isize,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: POINT,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: isize,
            h_menu: isize,
            h_instance: isize,
            lp_param: *const c_void,
        ) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(
            lp_msg: *mut MSG,
            hwnd: isize,
            w_msg_filter_min: u32,
            w_msg_filter_max: u32,
        ) -> i32;
        fn TranslateMessage(lp_msg: *const MSG) -> i32;
        fn DispatchMessageW(lp_msg: *const MSG) -> isize;
        fn PostQuitMessage(n_exit_code: i32);
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
        fn AddClipboardFormatListener(hwnd: isize) -> i32;
        fn RemoveClipboardFormatListener(hwnd: isize) -> i32;
    }

    struct ClipboardWndCtx {
        app: AppHandle,
        sentinel: Arc<ClipboardSentinel>,
        engine: Arc<Mutex<LexicalEngine>>,
        shutdown: Arc<AtomicBool>,
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        match msg {
            WM_CLIPBOARDUPDATE => {
                // SAFETY: GWLP_USERDATA holds a valid Box<ClipboardWndCtx> pointer until WM_NCDESTROY.
                let ptr =
                    unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ClipboardWndCtx;
                if !ptr.is_null() {
                    let ctx = unsafe { &*ptr };
                    if !ctx.shutdown.load(Ordering::Relaxed) {
                        let report_opt = {
                            if let Ok(eng) = ctx.engine.lock() {
                                match ctx.sentinel.poll_once(&eng) {
                                    Ok(opt) => opt,
                                    Err(err) => {
                                        tracing::debug!(error = %err, "Clipboard inspection skipped");
                                        None
                                    }
                                }
                            } else {
                                None
                            }
                        };
                        if let Some(report) = report_opt {
                            if let Err(err) = ctx.app.emit(
                                "gremlin://lexical-finding",
                                ClipboardFindingEvent { report },
                            ) {
                                tracing::warn!(error = %err, "Failed emitting lexical-finding event");
                            }
                        }
                    }
                }
                0
            }
            WM_CLOSE => {
                // SAFETY: hwnd is our message-only clipboard listener window.
                unsafe {
                    let _ = RemoveClipboardFormatListener(hwnd);
                    let _ = DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                // SAFETY: Exits the GetMessageW loop on this thread.
                unsafe {
                    PostQuitMessage(0);
                }
                0
            }
            WM_NCDESTROY => {
                // SAFETY: Reclaims the Box<ClipboardWndCtx> allocated when the window was created.
                let ptr =
                    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut ClipboardWndCtx;
                if !ptr.is_null() {
                    unsafe {
                        drop(Box::from_raw(ptr));
                    }
                }
                // SAFETY: Forward final cleanup to DefWindowProcW.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            _ => {
                // SAFETY: Default Win32 message processing.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
    }

    pub fn run(
        app: AppHandle,
        sentinel: Arc<ClipboardSentinel>,
        engine: Arc<Mutex<LexicalEngine>>,
        shutdown: Arc<AtomicBool>,
    ) {
        let class_name: Vec<u16> = "WordGremlinClipboardListener\0".encode_utf16().collect();
        // SAFETY: Registers a message-only window class and runs a dedicated Win32 GetMessageW loop.
        unsafe {
            let h_instance = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSEXW {
                cb_size: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfn_wnd_proc: Some(wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance,
                h_icon: 0,
                h_cursor: 0,
                hbr_background: 0,
                lpsz_menu_name: std::ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: 0,
            };
            let _ = RegisterClassExW(&raw const wc);

            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                0,
                h_instance,
                std::ptr::null(),
            );
            if hwnd == 0 {
                tracing::warn!("Failed to create Win32 message-only clipboard listener window");
                return;
            }

            let ctx = Box::new(ClipboardWndCtx {
                app,
                sentinel,
                engine,
                shutdown: Arc::clone(&shutdown),
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

            if AddClipboardFormatListener(hwnd) == 0 {
                tracing::warn!("AddClipboardFormatListener failed; clipboard watcher inactive");
                let _ = DestroyWindow(hwnd);
                return;
            }

            CLIPBOARD_LISTENER_HWND.store(hwnd, Ordering::Release);
            if shutdown.load(Ordering::Relaxed) {
                signal_clipboard_shutdown();
            }

            let mut msg = std::mem::zeroed::<MSG>();
            while GetMessageW(&raw mut msg, 0, 0, 0) > 0 {
                let _ = TranslateMessage(&raw const msg);
                let _ = DispatchMessageW(&raw const msg);
            }
            CLIPBOARD_LISTENER_HWND.store(0, Ordering::Release);
        }
    }
}

/// Spawns the background clipboard watcher thread that emits `lexical-finding` events until `shutdown` is set.
pub fn spawn_clipboard_watcher(
    app: AppHandle,
    sentinel: Arc<ClipboardSentinel>,
    engine: Arc<Mutex<LexicalEngine>>,
    shutdown: Arc<AtomicBool>,
) {
    if let Err(err) = std::thread::Builder::new()
        .name("gremlin-clipboard".to_string())
        .spawn(move || {
            #[cfg(windows)]
            {
                win_listener::run(app, sentinel, engine, shutdown);
            }
            #[cfg(not(windows))]
            {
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
            }
        })
    {
        tracing::warn!(error = %err, "Failed to spawn clipboard watcher thread");
    }
}

#[cfg(test)]
mod tests {
    use super::{classify_clipboard_update, ClipboardState, CopyAction, WindowHandle};
    use std::time::{Duration, Instant};

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn win32_input_struct_size_is_40_bytes() {
        use crate::clipboard::win_input::INPUT;
        assert_eq!(std::mem::size_of::<INPUT>(), 40);
    }

    #[test]
    fn single_copy_multi_format_burst_is_coalesced() {
        let t0 = Instant::now();
        let mut state = ClipboardState {
            last_hash: 0,
            last_seq: 10,
            last_copy_at: None,
            last_source_hwnd: WindowHandle::NONE,
        };

        assert_eq!(
            classify_clipboard_update(&mut state, 11, 0xABCD, t0),
            CopyAction::SingleCopy
        );
        // Same-hash multi-format burst 20ms later must be ignored, not treated as double Ctrl+C.
        assert_eq!(
            classify_clipboard_update(&mut state, 12, 0xABCD, t0 + Duration::from_millis(20)),
            CopyAction::Ignore
        );
    }

    #[test]
    fn real_double_copy_triggers_after_debounce_and_resets() {
        let t0 = Instant::now();
        let mut state = ClipboardState {
            last_hash: 0,
            last_seq: 10,
            last_copy_at: None,
            last_source_hwnd: WindowHandle::NONE,
        };

        assert_eq!(
            classify_clipboard_update(&mut state, 11, 0xABCD, t0),
            CopyAction::SingleCopy
        );
        assert_eq!(
            classify_clipboard_update(&mut state, 12, 0xABCD, t0 + Duration::from_millis(20)),
            CopyAction::Ignore
        );
        assert_eq!(
            classify_clipboard_update(&mut state, 13, 0xABCD, t0 + Duration::from_millis(220)),
            CopyAction::DoubleCopy
        );
        // Follow-up burst after double copy resets back to SingleCopy instead of re-triggering.
        assert_eq!(
            classify_clipboard_update(&mut state, 14, 0xABCD, t0 + Duration::from_millis(240)),
            CopyAction::SingleCopy
        );
    }
}
