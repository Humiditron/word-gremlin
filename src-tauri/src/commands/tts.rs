/*
######################################################
||                                                  ||
||  File:       tts.rs                              ||
||  Abstract:   Pocket TTS playback IPC.            ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for Pocket TTS synthesis and voice management.

use crate::config::TtsConfig;
use crate::skins::SkinVoiceParams;
use crate::tts::{CustomVoiceSource, SpeakContext, TtsError, TtsStatus, TtsStreamEvent};
use crate::AppState;
use serde::Deserialize;
use tauri::State;

type ActiveSkinVoiceInfo = (
    String,
    Option<String>,
    Option<SkinVoiceParams>,
    Vec<(String, CustomVoiceSource)>,
    TtsConfig,
);

fn collect_skin_voice_sources(
    mgr: &mut crate::skins::SkinManager,
) -> Vec<(String, CustomVoiceSource)> {
    let mut out = Vec::new();
    for skin_id in mgr.discover_all_skin_voices() {
        if let Ok(Some(bytes)) = mgr.load_skin_voice_bytes(&skin_id) {
            out.push((
                skin_id.clone(),
                CustomVoiceSource::WgsBytes { skin_id, bytes },
            ));
        }
    }
    out
}

fn active_skin_voice_info(state: &AppState) -> Result<ActiveSkinVoiceInfo, String> {
    let (active_skin, tts_cfg) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (cfg.active_skin.clone(), cfg.tts.clone())
    };
    let (skin_default_voice, voice_params, custom_voices) = {
        let mut mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
        let def = persona.as_ref().and_then(|p| p.voice.clone());
        let params = persona.and_then(|p| p.voice_params);
        let custom = collect_skin_voice_sources(&mut mgr);
        (def, params, custom)
    };
    Ok((
        active_skin,
        skin_default_voice,
        voice_params,
        custom_voices,
        tts_cfg,
    ))
}

/// Computes and returns the current Pocket TTS status, active voice, and discovered custom voices.
///
/// # Errors
///
/// Returns an error if the config or skin-manager mutex is poisoned.
#[tauri::command]
pub fn get_tts_status(state: State<'_, AppState>) -> Result<TtsStatus, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    Ok(state.tts.status(
        &tts_cfg,
        &active_skin,
        skin_default_voice.as_deref(),
        voice_params.as_ref(),
        &custom_voices,
    ))
}

/// Request payload for [`save_tts_settings`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveTtsSettingsRequest {
    pub enabled: bool,
    pub auto_speak: bool,
    pub voice: String,
    pub speed: Option<f32>,
    pub temperature: Option<f32>,
    pub sampler_decode_steps: Option<usize>,
    pub noise_clamp: Option<f32>,
    pub eos_threshold: Option<f32>,
}

fn apply_tts_settings_request(
    tts: &mut TtsConfig,
    active_skin: &str,
    request: SaveTtsSettingsRequest,
) {
    tts.enabled = request.enabled;
    tts.auto_speak = request.auto_speak;
    tts.speed = request
        .speed
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.5, 2.0));
    tts.temperature = request
        .temperature
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(0.0, 1.5));
    tts.sampler_decode_steps = request.sampler_decode_steps.map(|v| v.clamp(1, 20));
    tts.noise_clamp = request
        .noise_clamp
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| v.clamp(0.0, 5.0));
    tts.eos_threshold = request
        .eos_threshold
        .filter(|v| v.is_finite())
        .map(|v| v.clamp(-10.0, 0.0));
    let clean_voice = request.voice.trim();
    if clean_voice.is_empty() {
        tts.skin_voices.remove(active_skin);
    } else {
        tts.skin_voices
            .insert(active_skin.to_string(), clean_voice.to_string());
    }
}

/// Validates and persists Pocket TTS playback and sampling settings, returning the updated status.
///
/// # Errors
///
/// Returns an error if the config or skin-manager mutex is poisoned, or saving config fails.
#[tauri::command]
pub fn save_tts_settings(
    state: State<'_, AppState>,
    request: SaveTtsSettingsRequest,
) -> Result<TtsStatus, String> {
    let (active_skin, tts_cfg) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        let skin = cfg.active_skin.clone();
        apply_tts_settings_request(&mut cfg.tts, &skin, request);
        cfg.save().map_err(|e| e.to_string())?;
        (skin, cfg.tts.clone())
    };
    let (skin_default_voice, voice_params, custom_voices) = {
        let mut mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
        let def = persona.as_ref().and_then(|p| p.voice.clone());
        let params = persona.and_then(|p| p.voice_params);
        let custom = collect_skin_voice_sources(&mut mgr);
        (def, params, custom)
    };
    Ok(state.tts.status(
        &tts_cfg,
        &active_skin,
        skin_default_voice.as_deref(),
        voice_params.as_ref(),
        &custom_voices,
    ))
}

/// Preloads the Pocket TTS model and active voice weights on a blocking worker thread.
///
/// # Errors
///
/// Returns an error if reading active skin/voice config fails, the blocking task panics, or TTS warmup fails.
#[tauri::command]
pub async fn tts_warmup(state: State<'_, AppState>) -> Result<TtsStatus, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = state.tts.clone();
    tokio::task::spawn_blocking(move || {
        supervisor.warmup(
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
        )
    })
    .await
    .map_err(|e| format!("TTS warmup task failed: {e}"))?
    .map_err(|e| e.to_string())
}

/// Synthesizes `text` using Pocket TTS and returns a base64-encoded WAV audio string.
///
/// # Errors
///
/// Returns an error if reading active skin/voice config fails, the blocking task panics, or synthesis/encoding fails.
#[tauri::command]
pub async fn tts_speak(state: State<'_, AppState>, text: String) -> Result<String, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = state.tts.clone();
    tokio::task::spawn_blocking(move || {
        supervisor.speak_wav_base64(
            &text,
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
        )
    })
    .await
    .map_err(|e| format!("TTS synthesis task failed: {e}"))?
    .map_err(|e| e.to_string())
}

/// Signals any active Pocket TTS synthesis or streaming task to stop.
///
/// # Errors
///
/// Currently infallible; returns `Result` to satisfy the Tauri command signature.
#[tauri::command]
pub fn tts_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.tts.stop_active();
    Ok(())
}

/// Streams synthesized Pocket TTS audio chunks to the frontend via `on_event`.
///
/// # Errors
///
/// Returns an error if reading active skin/voice config fails, the blocking task panics, synthesis fails, or sending an IPC stream event fails.
#[tauri::command]
pub async fn tts_speak_stream(
    state: State<'_, AppState>,
    text: String,
    on_event: tauri::ipc::Channel<TtsStreamEvent>,
) -> Result<(), String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = state.tts.clone();
    tokio::task::spawn_blocking(move || {
        let ctx = SpeakContext {
            cfg: &tts_cfg,
            active_skin: &active_skin,
            skin_default_voice: skin_default_voice.as_deref(),
            voice_params: voice_params.as_ref(),
            custom_voices: &custom_voices,
        };
        supervisor.speak_stream(&text, &ctx, move |ev| {
            on_event.send(ev).map_err(|e| {
                TtsError::StreamCallback(format!("Failed to send TTS stream event: {e}"))
            })
        })
    })
    .await
    .map_err(|e| format!("TTS streaming task failed: {e}"))?
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_tts_settings_clamps_sampling_and_updates_skin_voice() {
        let mut tts = TtsConfig::default();
        apply_tts_settings_request(
            &mut tts,
            "gremlin",
            SaveTtsSettingsRequest {
                enabled: true,
                auto_speak: true,
                voice: "  custom_voice  ".to_string(),
                speed: Some(9.0),
                temperature: Some(-1.0),
                sampler_decode_steps: Some(99),
                noise_clamp: Some(f32::NAN),
                eos_threshold: Some(5.0),
            },
        );
        assert!(tts.enabled);
        assert_eq!(tts.speed, Some(2.0));
        assert_eq!(tts.temperature, Some(0.0));
        assert_eq!(tts.sampler_decode_steps, Some(20));
        assert!(tts.noise_clamp.is_none());
        assert_eq!(tts.eos_threshold, Some(0.0));
        assert_eq!(
            tts.skin_voices.get("gremlin").map(String::as_str),
            Some("custom_voice")
        );

        apply_tts_settings_request(
            &mut tts,
            "gremlin",
            SaveTtsSettingsRequest {
                enabled: false,
                auto_speak: false,
                voice: "   ".to_string(),
                speed: None,
                temperature: None,
                sampler_decode_steps: None,
                noise_clamp: None,
                eos_threshold: None,
            },
        );
        assert!(!tts.skin_voices.contains_key("gremlin"));
    }
}
