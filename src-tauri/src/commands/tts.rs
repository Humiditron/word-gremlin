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

use crate::config::TtsConfig;
use crate::skins::SkinVoiceParams;
use crate::tts::{TtsStatus, TtsStreamEvent};
use crate::AppState;
use std::path::PathBuf;
use tauri::State;

type ActiveSkinVoiceInfo = (
    String,
    Option<String>,
    Option<SkinVoiceParams>,
    Vec<(String, PathBuf)>,
    TtsConfig,
);

fn active_skin_voice_info(state: &AppState) -> Result<ActiveSkinVoiceInfo, String> {
    let (active_skin, tts_cfg) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (cfg.active_skin.clone(), cfg.tts.clone())
    };
    let (skin_default_voice, voice_params, custom_voices) = {
        let mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
        let def = persona.as_ref().and_then(|p| p.voice.clone());
        let params = persona.and_then(|p| p.voice_params);
        let custom = mgr.discover_all_skin_voices();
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

#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri IPC command parameters map directly to TTS settings controls."
)]
pub fn save_tts_settings(
    state: State<'_, AppState>,
    enabled: bool,
    auto_speak: bool,
    voice: String,
    speed: Option<f32>,
    temperature: Option<f32>,
    sampler_decode_steps: Option<usize>,
    noise_clamp: Option<f32>,
    eos_threshold: Option<f32>,
) -> Result<TtsStatus, String> {
    let (active_skin, tts_cfg) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.tts.enabled = enabled;
        cfg.tts.auto_speak = auto_speak;
        cfg.tts.speed = speed.filter(|v| v.is_finite()).map(|v| v.clamp(0.5, 2.0));
        cfg.tts.temperature = temperature
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.5));
        cfg.tts.sampler_decode_steps = sampler_decode_steps.map(|v| v.clamp(1, 20));
        cfg.tts.noise_clamp = noise_clamp
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(0.0, 5.0));
        cfg.tts.eos_threshold = eos_threshold
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(-10.0, 0.0));

        let active_skin = cfg.active_skin.clone();
        let trimmed_voice = voice.trim().to_string();
        if trimmed_voice.is_empty() {
            cfg.tts.skin_voices.remove(&active_skin);
        } else {
            cfg.tts
                .skin_voices
                .insert(active_skin.clone(), trimmed_voice);
        }
        cfg.save()?;
        (active_skin, cfg.tts.clone())
    };
    let (skin_default_voice, voice_params, custom_voices) = {
        let mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
        let def = persona.as_ref().and_then(|p| p.voice.clone());
        let params = persona.and_then(|p| p.voice_params);
        let custom = mgr.discover_all_skin_voices();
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
}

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
}

#[tauri::command]
pub fn tts_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.tts.stop_active();
    Ok(())
}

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
        supervisor.speak_stream(
            &text,
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
            move |ev| {
                on_event
                    .send(ev)
                    .map_err(|e| format!("Failed to send TTS stream event: {e}"))
            },
        )
    })
    .await
    .map_err(|e| format!("TTS streaming task failed: {e}"))?
}
