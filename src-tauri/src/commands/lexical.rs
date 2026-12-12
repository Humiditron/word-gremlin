/*
######################################################
||                                                  ||
||  File:       lexical.rs                          ||
||  Abstract:   Lexical & dictionary IPC.           ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for spellcheck, auto-fix, and user dictionary.

use crate::clipboard;
use crate::lexical::LexicalReport;
use crate::{AppState, HitRect};
use tauri::{State, WebviewWindow};

#[tauri::command]
pub fn inspect_text(state: State<'_, AppState>, text: String) -> Result<LexicalReport, String> {
    let engine = state
        .lexical
        .lock()
        .map_err(|_| "Lexical lock poisoned".to_string())?;
    engine.inspect(&text)
}

#[tauri::command]
pub fn accept_fix(state: State<'_, AppState>, corrected: String) -> Result<(), String> {
    let target_hwnd = state.clipboard.last_source_hwnd();
    state.clipboard.apply_fix(&corrected)?;
    let auto_paste = state
        .config
        .lock()
        .map(|c| c.auto_paste_on_accept)
        .unwrap_or(false);
    if auto_paste {
        std::thread::spawn(move || {
            clipboard::synthesize_ctrl_v(target_hwnd);
        });
    }
    Ok(())
}

#[tauri::command]
pub fn get_clipboard_watch(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.clipboard_watch)
}

#[tauri::command]
pub fn set_clipboard_watch(state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    state.clipboard.set_enabled(enabled);
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.clipboard_watch = enabled;
    cfg.save()?;
    Ok(enabled)
}

#[tauri::command]
pub fn get_auto_paste(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.auto_paste_on_accept)
}

#[tauri::command]
pub fn set_auto_paste(state: State<'_, AppState>, enabled: bool) -> Result<bool, String> {
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.auto_paste_on_accept = enabled;
    cfg.save()?;
    Ok(enabled)
}

#[tauri::command]
pub fn get_bubble_auto_hide(state: State<'_, AppState>) -> Result<u32, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.bubble_auto_hide_seconds.min(60))
}

#[tauri::command]
pub fn save_bubble_auto_hide(state: State<'_, AppState>, seconds: u32) -> Result<u32, String> {
    let clamped = seconds.min(60);
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.bubble_auto_hide_seconds = clamped;
    cfg.save()?;
    Ok(clamped)
}

#[tauri::command]
pub fn add_user_word(state: State<'_, AppState>, word: String) -> Result<(), String> {
    let mut engine = state
        .lexical
        .lock()
        .map_err(|_| "Lexical lock poisoned".to_string())?;
    engine.add_user_word(&word, "custom", "User-approved word")
}

#[tauri::command]
pub fn set_click_through(window: WebviewWindow, ignore: bool) -> Result<(), String> {
    window
        .set_ignore_cursor_events(ignore)
        .map_err(|e| format!("Failed to toggle cursor click-through: {e}"))
}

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
    Ok(())
}
