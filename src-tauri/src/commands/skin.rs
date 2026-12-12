/*
######################################################
||                                                  ||
||  File:       skin.rs                             ||
||  Abstract:   Skin & panel layout IPC.            ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for mascot skins, scaling, and panel positioning.

use crate::config::{MascotPosition, ThemeColorConfig};
use crate::skins::{LoadedSkin, SkinPreview};
use crate::AppState;
use std::collections::HashMap;
use tauri::State;

#[tauri::command]
pub fn get_startup_alert(state: State<'_, AppState>) -> Option<String> {
    state.startup_alert.clone()
}

#[tauri::command]
pub fn get_active_skin(state: State<'_, AppState>) -> Result<LoadedSkin, String> {
    let skin_id = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .active_skin
        .clone();
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    mgr.load_skin(&skin_id)
}

#[tauri::command]
pub fn list_skins(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    Ok(mgr.list_skins())
}

#[tauri::command]
pub fn get_skin_preview(
    state: State<'_, AppState>,
    skin_id: String,
) -> Result<SkinPreview, String> {
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    mgr.load_skin_preview(&skin_id)
}

#[tauri::command]
pub fn reload_skin(state: State<'_, AppState>, skin_id: String) -> Result<LoadedSkin, String> {
    let mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    let loaded = mgr.load_skin(&skin_id)?;
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.active_skin = skin_id;
    cfg.save()?;
    Ok(loaded)
}

#[tauri::command]
pub fn get_mascot_position(state: State<'_, AppState>) -> Result<Option<MascotPosition>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.mascot_position.clone())
}

#[tauri::command]
pub fn save_mascot_position(state: State<'_, AppState>, x: i32, y: i32) -> Result<(), String> {
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.mascot_position = Some(MascotPosition { x, y });
    cfg.save()
}

#[tauri::command]
pub fn get_panel_positions(
    state: State<'_, AppState>,
) -> Result<HashMap<String, MascotPosition>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.panel_positions.clone())
}

#[tauri::command]
pub fn save_panel_position(
    state: State<'_, AppState>,
    panel_id: String,
    x: i32,
    y: i32,
) -> Result<(), String> {
    if !matches!(panel_id.as_str(), "chat" | "bubble" | "config") {
        return Err(format!("Unknown panel_id '{panel_id}'"));
    }
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.panel_positions
        .insert(panel_id, MascotPosition { x, y });
    cfg.save()
}

#[tauri::command]
pub fn get_theme_color(state: State<'_, AppState>) -> Result<ThemeColorConfig, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.theme_color.clone())
}

#[tauri::command]
pub fn save_theme_color(
    state: State<'_, AppState>,
    hue_cycle: bool,
    custom_enabled: bool,
    hue: u16,
    saturation: u8,
    value: u8,
    cycle_seconds: u32,
) -> Result<ThemeColorConfig, String> {
    let next = ThemeColorConfig {
        hue_cycle,
        custom_enabled,
        hue: hue % 360,
        saturation: saturation.min(100),
        value: value.clamp(20, 100),
        cycle_seconds: cycle_seconds.clamp(10, 600),
    };
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.theme_color = next.clone();
    cfg.save()?;
    Ok(next)
}

#[tauri::command]
pub fn get_state_fps(state: State<'_, AppState>) -> Result<HashMap<String, u32>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.state_fps.clone())
}

#[tauri::command]
pub fn save_state_fps(
    state: State<'_, AppState>,
    state_name: String,
    fps: u32,
) -> Result<HashMap<String, u32>, String> {
    let clamped = fps.clamp(1, 24);
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.state_fps.insert(state_name, clamped);
    cfg.save()?;
    Ok(cfg.state_fps.clone())
}

#[tauri::command]
pub fn get_skin_scales(state: State<'_, AppState>) -> Result<HashMap<String, f64>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.skin_scales.clone())
}

#[tauri::command]
pub fn save_skin_scale(
    state: State<'_, AppState>,
    skin_id: String,
    scale: f64,
) -> Result<HashMap<String, f64>, String> {
    if !scale.is_finite() {
        return Err("Invalid skin scale".to_string());
    }
    let normalized = (scale.clamp(0.1, 3.0) * 100.0).round() / 100.0;
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.skin_scales.insert(skin_id, normalized);
    cfg.save()?;
    Ok(cfg.skin_scales.clone())
}
