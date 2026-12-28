/*
######################################################
||                                                  ||
||  File:       clipboard.rs                        ||
||  Abstract:   Clipboard monitor & paste.          ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Clipboard polling watcher and OS paste automation.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
#[cfg(windows)]
use std::sync::atomic::AtomicIsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use arboard::Clipboard;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;
use crate::commands::proofread::{
    ProofreadLaunchPayload, open_proofread_window_internal, rerank_hotfix_report,
};
use crate::lexical::{LexicalEngine, LexicalError, LexicalReport};
use crate::proofread::{GraderConfig, ParagraphKind, segment_document};
#[cfg(windows)]
use crate::win32_ffi::GetClipboardSequenceNumber;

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

#[derive(Debug, Clone, Serialize)]
pub struct ClipboardFindingEvent {
    pub report: LexicalReport,
}

/// Result of inspecting a newly copied clipboard text payload.
#[derive(Debug, Clone)]
pub enum ClipboardPollOutcome {
    /// Short text (`<= auto_escalate_words`) with Tier 1 issues or `DoubleCopy` handled by Quick-Fix bubble.
    Bubble(Box<LexicalReport>),
    /// Multi-word prose with 0 Tier 1 issues queued for Tier 1.5 Ettin-68M GEC Hot-Fix inspection.
    BubbleCandidate(Box<LexicalReport>),
    /// Long prose/mixed text (`> auto_escalate_words`) escalated to the Proofread Review dialog.
    EscalateProofread(String),
}

fn hash_text(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

#[cfg(windows)]
fn clipboard_sequence_number() -> u32 {
    // SAFETY: GetClipboardSequenceNumber takes no pointers and returns a u32 counter.
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(not(windows))]
const fn clipboard_sequence_number() -> u32 {
    0
}

#[cfg(windows)]
fn clipboard_has_unicode_text() -> bool {
    use crate::win32_ffi::{CF_UNICODETEXT, IsClipboardFormatAvailable};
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
    use crate::win32_ffi::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: GetForegroundWindow takes no pointers and returns the active HWND or 0.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd == 0 {
        return WindowHandle::NONE;
    }
    let mut pid: u32 = 0;
    // SAFETY: `pid` is a valid aligned stack u32 pointer for GetWindowThreadProcessId.
    unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
    if pid == std::process::id() {
        WindowHandle::NONE
    } else {
        WindowHandle::new(hwnd)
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

    if same_hash && let Some(prev) = state.last_copy_at {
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
    pub fn poll_once_with_escalation(
        &self,
        engine: &LexicalEngine,
        policy: ClipboardEscalationPolicy,
    ) -> Result<Option<ClipboardPollOutcome>, ClipboardError> {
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

        let over_word_limit =
            policy.word_limit > 0 && text.split_whitespace().count() > policy.word_limit;
        if over_word_limit && policy.auto_promote {
            let empty_overrides = HashMap::new();
            let blocks = segment_document(
                &text,
                &|w| engine.contains_known_word(w),
                policy.grader_cfg,
                &empty_overrides,
            );
            let has_prose = blocks.iter().any(|b| b.kind != ParagraphKind::Code);
            if has_prose {
                return Ok(Some(ClipboardPollOutcome::EscalateProofread(text)));
            }
            return Ok(None);
        }

        let inspect_text = if over_word_limit {
            truncate_to_word_limit(&text, policy.word_limit)
        } else {
            text.as_str()
        };
        let report = engine.inspect(inspect_text)?;
        if report.skipped_as_noise && action != CopyAction::DoubleCopy {
            return Ok(None);
        }

        if !report.issues.is_empty() || action == CopyAction::DoubleCopy {
            return Ok(Some(ClipboardPollOutcome::Bubble(Box::new(report))));
        }
        if report.tier_used == 2 && policy.rank_hotfix {
            return Ok(Some(ClipboardPollOutcome::BubbleCandidate(Box::new(
                report,
            ))));
        }

        Ok(None)
    }
}

/// Policy governing clipboard word-limit handling (Proofread auto-promotion vs. hot-fix truncation).
#[derive(Debug, Clone, Copy)]
pub struct ClipboardEscalationPolicy {
    /// Promote long prose to Proofread Studio when `true`; truncate hot-fix inspection when `false`.
    pub auto_promote: bool,
    /// Word-count threshold applied to both auto-promotion and hot-fix truncation (`0` = unlimited).
    pub word_limit: usize,
    /// Prose-vs-code grader thresholds used before auto-promoting.
    pub grader_cfg: GraderConfig,
    /// Run Tier 1.5 Ettin-68M GEC on multi-word Hot-Fix clips even when Tier 1 finds 0 issues.
    pub rank_hotfix: bool,
}

/// Returns the prefix of `text` containing at most `max_words` whitespace-delimited words.
fn truncate_to_word_limit(text: &str, max_words: usize) -> &str {
    if max_words == 0 {
        return text;
    }
    let mut words = 0usize;
    let mut in_word = false;
    for (idx, ch) in text.char_indices() {
        if !ch.is_whitespace() {
            in_word = true;
            continue;
        }
        if !in_word {
            continue;
        }
        words += 1;
        in_word = false;
        if words == max_words {
            return &text[..idx];
        }
    }
    text
}

fn read_proofread_escalation_settings(app: &AppHandle) -> ClipboardEscalationPolicy {
    if let Some(state) = app.try_state::<AppState>()
        && let Ok(cfg) = state.config.lock()
    {
        return ClipboardEscalationPolicy {
            auto_promote: cfg.proofread.enabled && cfg.proofread.auto_escalate_enabled,
            word_limit: cfg.proofread.auto_escalate_words,
            grader_cfg: GraderConfig {
                code_threshold: cfg.proofread.code_threshold,
                prose_threshold: cfg.proofread.prose_threshold,
            },
            rank_hotfix: cfg.proofread.smart_ranking.enabled
                && cfg.proofread.smart_ranking.rank_hotfix,
        };
    }
    ClipboardEscalationPolicy {
        auto_promote: true,
        word_limit: 100,
        grader_cfg: GraderConfig::default(),
        rank_hotfix: false,
    }
}

fn dispatch_clipboard_outcome(app: &AppHandle, outcome: ClipboardPollOutcome) {
    match outcome {
        ClipboardPollOutcome::Bubble(mut report) => {
            rerank_hotfix_report(app, &mut report);
            if let Err(err) = app.emit(
                "gremlin://lexical-finding",
                ClipboardFindingEvent { report: *report },
            ) {
                tracing::warn!(error = %err, "Failed emitting lexical-finding event");
            }
        }
        ClipboardPollOutcome::BubbleCandidate(mut report) => {
            rerank_hotfix_report(app, &mut report);
            if !report.issues.is_empty()
                && let Err(err) = app.emit(
                    "gremlin://lexical-finding",
                    ClipboardFindingEvent { report: *report },
                )
            {
                tracing::warn!(error = %err, "Failed emitting lexical-finding event");
            }
        }
        ClipboardPollOutcome::EscalateProofread(text) => {
            let payload = ProofreadLaunchPayload {
                source: "clipboard".to_string(),
                text: Some(text),
                file_path: None,
                orphans: Vec::new(),
            };
            if let Err(err) = open_proofread_window_internal(app, Some(payload)) {
                tracing::warn!(error = %err, "Failed escalating clipboard text to Proofread dialog");
            }
        }
    }
}

/// Attempts to restore foreground focus to `target_hwnd` on Windows.
///
/// Returns `true` if `target_hwnd` is the foreground window after the attempt.
#[cfg(windows)]
pub fn restore_foreground_window(target_hwnd: WindowHandle) -> bool {
    use crate::win32_ffi::{
        ASFW_ANY, AllowSetForegroundWindow, AttachThreadInput, BringWindowToTop,
        GetCurrentThreadId, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow, MSG,
        PM_NOREMOVE, PeekMessageW, SW_RESTORE, SetForegroundWindow, ShowWindow, SwitchToThisWindow,
    };
    let raw_hwnd = target_hwnd.as_raw();
    if !target_hwnd.is_valid() {
        return false;
    }
    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "Sequential Win32 focus-restoration FFI calls sharing thread-input attachment state"
    )]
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
    use crate::win32_ffi::{
        GetAsyncKeyState, GetForegroundWindow, INPUT, INPUT_KEYBOARD, INPUT_UNION, IsWindow,
        KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MENU,
        VK_RBUTTON, VK_RWIN, VK_SHIFT, VK_V,
    };
    let raw_hwnd = target_hwnd.as_raw();
    #[expect(
        clippy::multiple_unsafe_ops_per_block,
        reason = "Sequential Win32 key-state polling and SendInput Ctrl+V synthesis"
    )]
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
    use crate::win32_ffi::{PostMessageW, WM_CLOSE};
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use tauri::AppHandle;

    use crate::clipboard::{
        CLIPBOARD_LISTENER_HWND, ClipboardSentinel, dispatch_clipboard_outcome,
        read_proofread_escalation_settings, signal_clipboard_shutdown,
    };
    use crate::lexical::LexicalEngine;
    use crate::win32_ffi::{
        AddClipboardFormatListener, CreateWindowExW, DefWindowProcW, DestroyWindow,
        DispatchMessageW, GWLP_USERDATA, GetMessageW, GetModuleHandleW, GetWindowLongPtrW,
        HWND_MESSAGE, MSG, PostQuitMessage, RegisterClassExW, RemoveClipboardFormatListener,
        SetWindowLongPtrW, TranslateMessage, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_DESTROY,
        WM_NCDESTROY, WNDCLASSEXW,
    };

    struct ClipboardWndCtx {
        app: AppHandle,
        sentinel: Arc<ClipboardSentinel>,
        engine: Arc<Mutex<LexicalEngine>>,
        shutdown: Arc<AtomicBool>,
    }

    fn handle_clipboard_update(ctx: &ClipboardWndCtx) {
        if ctx.shutdown.load(Ordering::Relaxed) {
            return;
        }
        let policy = read_proofread_escalation_settings(&ctx.app);
        let Ok(eng) = ctx.engine.lock() else {
            return;
        };
        let outcome = match ctx.sentinel.poll_once_with_escalation(&eng, policy) {
            Ok(Some(outcome)) => outcome,
            Ok(None) => return,
            Err(err) => {
                tracing::debug!(error = %err, "Clipboard inspection skipped");
                return;
            }
        };
        drop(eng);
        dispatch_clipboard_outcome(&ctx.app, outcome);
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
                    // SAFETY: `ptr` is non-null, properly aligned, and points to the live
                    // `Box<ClipboardWndCtx>` stored in `GWLP_USERDATA` until `WM_NCDESTROY`.
                    let ctx = unsafe { &*ptr };
                    handle_clipboard_update(ctx);
                }
                0
            }
            WM_CLOSE => {
                // SAFETY: hwnd is our registered message-only clipboard listener window.
                let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
                // SAFETY: hwnd is owned by this thread and ready for destruction.
                let _ = unsafe { DestroyWindow(hwnd) };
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
                    // SAFETY: `SetWindowLongPtrW` cleared `GWLP_USERDATA` to `0` above, so this
                    // thread holds sole ownership to reclaim the leaked `Box<ClipboardWndCtx>`.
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
        #[expect(
            clippy::multiple_unsafe_ops_per_block,
            reason = "Sequential Win32 message-only window registration and GetMessageW loop"
        )]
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

#[cfg(not(windows))]
fn run_polling_clipboard_loop(
    app: &AppHandle,
    sentinel: &ClipboardSentinel,
    engine: &Mutex<LexicalEngine>,
    shutdown: &AtomicBool,
) {
    while !shutdown.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        let policy = read_proofread_escalation_settings(app);
        let Ok(eng) = engine.lock() else {
            continue;
        };
        let outcome_opt = match sentinel.poll_once_with_escalation(&eng, policy) {
            Ok(opt) => opt,
            Err(err) => {
                tracing::debug!(error = %err, "Clipboard poll skipped");
                None
            }
        };
        drop(eng);
        if let Some(outcome) = outcome_opt {
            dispatch_clipboard_outcome(app, outcome);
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
            win_listener::run(app, sentinel, engine, shutdown);
            #[cfg(not(windows))]
            run_polling_clipboard_loop(&app, &sentinel, &engine, &shutdown);
        })
    {
        tracing::warn!(error = %err, "Failed to spawn clipboard watcher thread");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClipboardState, CopyAction, WindowHandle, classify_clipboard_update, truncate_to_word_limit,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn truncate_to_word_limit_caps_at_exact_word_boundary() {
        assert_eq!(truncate_to_word_limit("one two three four", 2), "one two");
        assert_eq!(
            truncate_to_word_limit("  lead café   naïve extra", 3),
            "  lead café   naïve"
        );
        assert_eq!(truncate_to_word_limit("short text", 5), "short text");
        assert_eq!(
            truncate_to_word_limit("unlimited text", 0),
            "unlimited text"
        );
    }

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn win32_input_struct_size_is_40_bytes() {
        use crate::win32_ffi::INPUT;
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
