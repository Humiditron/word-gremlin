/*
######################################################
||                                                  ||
||  File:       skin.rs                             ||
||  Abstract:   Skin & panel layout IPC.            ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for mascot skins, scaling, and panel positioning.

use std::collections::HashMap;

use tauri::State;

use crate::AppState;
use crate::config::{
    CycleSeconds, GlowIntensityPercent, HueDegrees, MascotPosition, SaturationPercent,
    ThemeColorConfig, ValuePercent, WindowOpacityPercent,
};
use crate::skins::{LoadedSkin, SkinPreview};

/// Returns any non-fatal startup alert recorded during application initialization.
#[tauri::command]
pub fn get_startup_alert(state: State<'_, AppState>) -> Option<String> {
    state.startup_alert.clone()
}

/// Loads and returns the currently active mascot skin manifest and sprites.
///
/// # Errors
///
/// Returns an error if the config or skin-manager mutex is poisoned, or if loading/validating the active skin fails.
#[tauri::command]
pub async fn get_active_skin(state: State<'_, AppState>) -> Result<LoadedSkin, String> {
    let skin_id = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .active_skin
        .clone();
    let skins = std::sync::Arc::clone(&state.skins);
    tokio::task::spawn_blocking(move || {
        let mut mgr = skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        mgr.load_skin(&skin_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skin load task failed: {e}"))?
}

/// Lists all discovered skin identifiers across configured skin directories.
///
/// # Errors
///
/// Returns an error if the skin-manager mutex is poisoned.
#[tauri::command]
pub async fn list_skins(state: State<'_, AppState>) -> Result<Vec<String>, String> {
    let skins = std::sync::Arc::clone(&state.skins);
    tokio::task::spawn_blocking(move || {
        let mgr = skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        Ok(mgr.list_skins())
    })
    .await
    .map_err(|e| format!("List skins task failed: {e}"))?
}

/// Returns lightweight metadata and thumbnail preview data for `skin_id`.
///
/// # Errors
///
/// Returns an error if the skin-manager mutex is poisoned or loading the skin preview fails.
#[tauri::command]
pub async fn get_skin_preview(
    state: State<'_, AppState>,
    skin_id: String,
) -> Result<SkinPreview, String> {
    let skins = std::sync::Arc::clone(&state.skins);
    tokio::task::spawn_blocking(move || {
        let mut mgr = skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        mgr.load_skin_preview(&skin_id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skin preview task failed: {e}"))?
}

/// Validates and activates `skin_id`, persists it as the active skin, and returns the loaded skin.
///
/// # Errors
///
/// Returns an error if the skin-manager or config mutex is poisoned, loading the skin fails, or saving config fails.
#[tauri::command]
pub async fn reload_skin(
    state: State<'_, AppState>,
    skin_id: String,
) -> Result<LoadedSkin, String> {
    let skins = std::sync::Arc::clone(&state.skins);
    let skin_id_for_load = skin_id.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let mut mgr = skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        mgr.reload_skin(&skin_id_for_load)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Skin reload task failed: {e}"))??;

    // Canonical lock order: skins lock above is already released before acquiring config.
    let updated_cfg = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.active_skin = skin_id;
        cfg.clone()
    };
    tokio::task::spawn_blocking(move || updated_cfg.save().map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("Config save task failed: {e}"))??;
    Ok(loaded)
}

/// Returns the saved mascot screen coordinates, if any.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_mascot_position(state: State<'_, AppState>) -> Result<Option<MascotPosition>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.mascot_position.clone())
}

/// Persists the mascot's `(x, y)` screen coordinates to config.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned or saving config fails.
#[tauri::command]
pub async fn save_mascot_position(
    state: State<'_, AppState>,
    x: i32,
    y: i32,
) -> Result<(), String> {
    let snapshot = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.mascot_position = Some(MascotPosition { x, y });
        cfg.clone()
    };
    snapshot
        .save()
        .map_err(|err| format!("Failed saving mascot position: {err}"))?;
    Ok(())
}

/// Returns the saved screen positions for named overlay panels (`chat`, `bubble`, `config`).
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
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

/// Persists the `(x, y)` screen position for `panel_id` (`"chat"`, `"bubble"`, or `"config"`).
///
/// # Errors
///
/// Returns an error if `panel_id` is unrecognized, the config mutex is poisoned, or saving config fails.
#[tauri::command]
pub async fn save_panel_position(
    state: State<'_, AppState>,
    panel_id: String,
    x: i32,
    y: i32,
) -> Result<(), String> {
    if !matches!(panel_id.as_str(), "chat" | "bubble" | "config") {
        return Err(format!("Unknown panel_id '{panel_id}'"));
    }
    let snapshot = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.panel_positions
            .insert(panel_id, MascotPosition { x, y });
        cfg.clone()
    };
    snapshot
        .save()
        .map_err(|err| format!("Failed saving mascot position: {err}"))?;
    Ok(())
}

/// Returns the configured HSV theme color and hue-cycle settings.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_theme_color(state: State<'_, AppState>) -> Result<ThemeColorConfig, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.theme_color.clone())
}

/// Normalizes and persists HSV theme color, border glow, and window transparency settings.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned or saving config fails.
#[tauri::command]
pub async fn save_theme_color(
    state: State<'_, AppState>,
    settings: ThemeColorConfig,
) -> Result<ThemeColorConfig, String> {
    let next = ThemeColorConfig {
        hue_cycle: settings.hue_cycle,
        custom_enabled: settings.custom_enabled,
        hue: HueDegrees::new(settings.hue.get()),
        saturation: SaturationPercent::new(settings.saturation.get()),
        value: ValuePercent::new(settings.value.get()),
        cycle_seconds: CycleSeconds::new(settings.cycle_seconds.get()),
        border_glow_enabled: settings.border_glow_enabled,
        border_glow_custom: settings.border_glow_custom,
        sync_theme_glow: settings.sync_theme_glow,
        border_glow_hue: HueDegrees::new(settings.border_glow_hue.get()),
        border_glow_intensity: GlowIntensityPercent::new(settings.border_glow_intensity.get()),
        border_glow_cycle: settings.border_glow_cycle,
        border_glow_cycle_seconds: CycleSeconds::new(settings.border_glow_cycle_seconds.get()),
        transparency_enabled: settings.transparency_enabled,
        window_opacity: WindowOpacityPercent::new(settings.window_opacity.get()),
    };
    let snapshot = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.theme_color = next.clone();
        cfg.clone()
    };
    snapshot.save_debounced();
    Ok(next)
}

/// Returns per-animation-state FPS overrides from config.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_state_fps(state: State<'_, AppState>) -> Result<HashMap<String, u32>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.state_fps.clone())
}

/// Clamps `fps` to `1..=24`, persists the override for `state_name`, and returns the updated map.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned or saving config fails.
#[tauri::command]
pub async fn save_state_fps(
    state: State<'_, AppState>,
    state_name: String,
    fps: u32,
) -> Result<HashMap<String, u32>, String> {
    let clamped = fps.clamp(1, 24);
    let (snapshot, out_map) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.state_fps.insert(state_name, clamped);
        (cfg.clone(), cfg.state_fps.clone())
    };
    snapshot.save_debounced();
    Ok(out_map)
}

/// Returns per-skin display scale multipliers from config.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_skin_scales(state: State<'_, AppState>) -> Result<HashMap<String, f64>, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.skin_scales.clone())
}

fn normalize_skin_scale(scale: f64) -> Result<f64, String> {
    if !scale.is_finite() {
        return Err("Invalid skin scale".to_string());
    }
    Ok((scale.clamp(0.1, 3.0) * 100.0).round() / 100.0)
}

/// Validates, clamps (`0.1..=3.0`), and persists the display scale for `skin_id`.
///
/// # Errors
///
/// Returns an error if `scale` is non-finite, the config mutex is poisoned, or saving config fails.
#[tauri::command]
pub async fn save_skin_scale(
    state: State<'_, AppState>,
    skin_id: String,
    scale: f64,
) -> Result<HashMap<String, f64>, String> {
    let normalized = normalize_skin_scale(scale)?;
    let (snapshot, out_map) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.skin_scales.insert(skin_id, normalized);
        (cfg.clone(), cfg.skin_scales.clone())
    };
    snapshot.save_debounced();
    Ok(out_map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_skin_scale_clamps_rounds_and_rejects_non_finite() {
        assert!(normalize_skin_scale(f64::NAN).is_err());
        assert!(normalize_skin_scale(f64::INFINITY).is_err());
        assert!((normalize_skin_scale(0.01).expect("clamp low") - 0.1).abs() < 1e-9);
        assert!((normalize_skin_scale(9.9).expect("clamp high") - 3.0).abs() < 1e-9);
        assert!((normalize_skin_scale(1.236).expect("round") - 1.24).abs() < 1e-9);
    }
}
