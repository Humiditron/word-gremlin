/*
######################################################
||                                                  ||
||  File:       lexical.rs                          ||
||  Abstract:   Lexical & dictionary IPC.           ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for spellcheck, auto-fix, and user dictionary.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tauri::{State, WebviewWindow};

use crate::clipboard;
use crate::lexical::LexicalReport;
use crate::{AppState, HitRect, notify_hittest_update, track_worker_handle};

/// Runs Tier 1 + Tier 2 lexical inspection on `text` and returns a spellcheck/grammar report.
///
/// # Errors
///
/// Returns an error if the lexical engine mutex is poisoned or inspection fails.
#[tauri::command]
pub async fn inspect_text(
    state: State<'_, AppState>,
    text: String,
) -> Result<LexicalReport, String> {
    let lexical = Arc::clone(&state.lexical);
    tokio::task::spawn_blocking(move || {
        let engine = lexical
            .lock()
            .map_err(|_| "Lexical lock poisoned".to_string())?;
        engine.inspect(&text).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Lexical inspect task failed: {e}"))?
}

/// Applies `corrected` text to the system clipboard and optionally triggers an auto-paste.
///
/// # Errors
///
/// Returns an error if writing the corrected text to the clipboard fails.
#[tauri::command]
pub async fn accept_fix(
    window: WebviewWindow,
    state: State<'_, AppState>,
    corrected: String,
) -> Result<(), String> {
    let clipboard = Arc::clone(&state.clipboard);
    let auto_paste = state.config.lock().is_ok_and(|c| c.auto_paste_on_accept);
    let target_hwnd = tokio::task::spawn_blocking(move || {
        let hwnd = clipboard.last_source_hwnd();
        clipboard.apply_fix(&corrected).map_err(|e| e.to_string())?;
        Ok::<_, String>(hwnd)
    })
    .await
    .map_err(|e| format!("Clipboard apply task failed: {e}"))??;

    if target_hwnd.is_valid() {
        let main_win = window.clone();
        let _ = window.run_on_main_thread(move || {
            let _ = main_win.set_ignore_cursor_events(true);
            let _ = clipboard::restore_foreground_window(target_hwnd);
        });
    }
    if auto_paste {
        let shutdown = Arc::clone(&state.shutdown);
        if let Ok(handle) = std::thread::Builder::new()
            .name("gremlin-autopaste".to_string())
            .spawn(move || {
                if !shutdown.load(Ordering::Relaxed) {
                    clipboard::synthesize_ctrl_v(target_hwnd);
                }
            })
        {
            track_worker_handle(&state.worker_handles, handle);
        }
    }
    Ok(())
}

/// Returns whether background clipboard watching is currently enabled in configuration.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_clipboard_watch(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.clipboard_watch)
}

/// Enables or disables background clipboard watching and persists the setting.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned or saving config fails.
#[tauri::command]
pub async fn set_clipboard_watch(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<bool, String> {
    state.clipboard.set_enabled(enabled);
    let snapshot = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.clipboard_watch = enabled;
        cfg.clone()
    };
    snapshot.save_debounced();
    state.sync_tray_clipboard_watch(enabled);
    Ok(enabled)
}

/// Returns whether auto-paste on accepting a lexical fix is enabled in configuration.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_auto_paste(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.auto_paste_on_accept)
}

/// Enables or disables auto-paste on accepting a lexical fix and persists the setting.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned or saving config fails.
#[tauri::command]
pub async fn set_auto_paste(state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    let snapshot = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.auto_paste_on_accept = enabled;
        cfg.clone()
    };
    snapshot.save_debounced();
    state.sync_tray_auto_paste(enabled);
    Ok(enabled)
}

/// Returns the configured speech-bubble auto-hide timeout in seconds (clamped to `0..=60`).
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_bubble_auto_hide(state: State<'_, AppState>) -> Result<u32, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.bubble_auto_hide_seconds.min(60))
}

/// Clamps `seconds` to `0..=60`, updates the bubble auto-hide timeout, and persists config.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned or saving config fails.
#[tauri::command]
pub async fn save_bubble_auto_hide(
    state: State<'_, AppState>,
    seconds: u32,
) -> Result<u32, String> {
    let clamped = seconds.min(60);
    let snapshot = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.bubble_auto_hide_seconds = clamped;
        cfg.clone()
    };
    snapshot.save_debounced();
    state.sync_tray_auto_hide(clamped);
    Ok(clamped)
}

/// Adds a user-approved `word` to the persistent SQLite user dictionary.
///
/// # Errors
///
/// Returns an error if the lexical engine mutex is poisoned or updating the dictionary fails.
#[tauri::command]
pub async fn add_user_word(state: State<'_, AppState>, word: String) -> Result<(), String> {
    let lexical = Arc::clone(&state.lexical);
    tokio::task::spawn_blocking(move || {
        let mut engine = lexical
            .lock()
            .map_err(|_| "Lexical lock poisoned".to_string())?;
        engine
            .add_user_word(&word, "custom", "User-approved word")
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Add user word task failed: {e}"))?
}

/// Toggles OS cursor click-through on the overlay `window`.
///
/// # Errors
///
/// Returns an error if Tauri fails to update `set_ignore_cursor_events` on the window.
#[tauri::command]
pub fn set_click_through(window: WebviewWindow, ignore: bool) -> Result<(), String> {
    window
        .set_ignore_cursor_events(ignore)
        .map_err(|e| format!("Failed to toggle cursor click-through: {e}"))
}

/// Updates the interactive hit-test rectangles and drag state used by the overlay cursor loop.
///
/// # Errors
///
/// Currently infallible; returns `Result` to satisfy the Tauri command signature.
#[tauri::command]
pub fn update_hit_region(
    state: State<'_, AppState>,
    rects: Vec<HitRect>,
    dragging: bool,
) -> Result<(), String> {
    if let Ok(mut guard) = state.hit_rects.lock() {
        *guard = rects;
    }
    if let Ok(mut drag_guard) = state.is_dragging.lock() {
        *drag_guard = dragging;
    }
    notify_hittest_update();
    Ok(())
}

/// Updates the interactive hit-test rectangles for the layered `panels` overlay window.
#[tauri::command]
pub fn update_panels_hit_region(
    state: State<'_, AppState>,
    rects: Vec<HitRect>,
    dragging: bool,
) -> Result<(), String> {
    if let Ok(mut guard) = state.panels_hit_rects.lock() {
        *guard = rects;
    }
    if let Ok(mut drag_guard) = state.panels_is_dragging.lock() {
        *drag_guard = dragging;
    }
    notify_hittest_update();
    Ok(())
}
