/*
######################################################
||                                                  ||
||  File:       tts.rs                              ||
||  Abstract:   Pocket TTS playback IPC.            ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for Pocket TTS synthesis and voice management.

use serde::Deserialize;
use tauri::State;

use crate::AppState;
use crate::config::TtsConfig;
use crate::expressive_tts::MasterProfile;
use crate::expressive_tts::manifest::VoiceManifest;
use crate::skins::{ExpressiveVoicePackBytes, SkinManager, SkinVoiceParams};
use crate::tts::{
    CustomVoiceSource, SpeakContext, TtsError, TtsStatus, TtsStreamEvent, TtsVoiceOption,
};

pub type ActiveSkinVoiceInfo = (
    String,
    Option<String>,
    Option<SkinVoiceParams>,
    Vec<(String, CustomVoiceSource)>,
    Option<ExpressiveVoicePackBytes>,
    TtsConfig,
);

struct ResolvedVoiceBundle {
    active_skin: String,
    skin_default_voice: Option<String>,
    voice_params: Option<SkinVoiceParams>,
    custom_voices: Vec<(String, CustomVoiceSource)>,
    extra_voice_options: Vec<TtsVoiceOption>,
    expressive_pack: Option<ExpressiveVoicePackBytes>,
    tts_cfg: TtsConfig,
}

fn collect_skin_voice_sources(
    mgr: &mut SkinManager,
) -> (Vec<(String, CustomVoiceSource)>, Vec<TtsVoiceOption>) {
    let mut custom = Vec::new();
    let mut extra_opts = Vec::new();
    for skin_id in mgr.list_skins() {
        if let Ok(Some(pack)) = mgr.load_expressive_voice_pack(&skin_id) {
            let model_label = VoiceManifest::from_json_bytes(&pack.manifest_json)
                .map_or_else(|_| "100m-v2".to_string(), |vm| vm.tts_model.label);
            extra_opts.push(TtsVoiceOption {
                name: format!("{skin_id}:hq"),
                label: format!("★ {skin_id} (HQ)"),
                language: "expressive".to_string(),
                description: format!("{model_label} expressive voice pack (emotional prosody)"),
            });
            if let Some(lite_bytes) = pack.fallback_18m_bytes {
                let lite_id = format!("{skin_id}:lt");
                extra_opts.push(TtsVoiceOption {
                    name: lite_id.clone(),
                    label: format!("★ {skin_id} (LT)"),
                    language: "lite".to_string(),
                    description: "18m-refl lite voice clone (fast, normal mode)".to_string(),
                });
                custom.push((
                    lite_id.clone(),
                    CustomVoiceSource::WgsBytes {
                        skin_id: lite_id,
                        bytes: lite_bytes,
                    },
                ));
            }
        } else if let Ok(Some(bytes)) = mgr.load_skin_voice_bytes(&skin_id) {
            custom.push((
                skin_id.clone(),
                CustomVoiceSource::WgsBytes { skin_id, bytes },
            ));
        }
    }
    (custom, extra_opts)
}

fn find_skin_case_insensitive(mgr: &SkinManager, target: &str) -> Option<String> {
    mgr.list_skins()
        .into_iter()
        .find(|sid| sid.eq_ignore_ascii_case(target))
}

fn merge_lite_tuning(
    base: Option<SkinVoiceParams>,
    pack: &ExpressiveVoicePackBytes,
) -> Option<SkinVoiceParams> {
    let vm = VoiceManifest::from_json_bytes(&pack.manifest_json).ok()?;
    let tuning = vm.fallback_18m.and_then(|f| f.tuning)?;
    let mut merged = base.unwrap_or_default();
    if tuning.temp.is_some() {
        merged.temperature = tuning.temp;
    }
    if let Some(clamp) = tuning.noise_clamp {
        merged.noise_clamp = (clamp.is_finite() && clamp > 0.0).then_some(clamp);
    }
    if tuning.eos_threshold.is_some() {
        merged.eos_threshold = tuning.eos_threshold;
    }
    Some(merged)
}

fn voice_owner_skin_id(mgr: &SkinManager, effective_voice: &str) -> Option<String> {
    let lower = effective_voice.trim().to_ascii_lowercase();
    let candidate = lower
        .strip_suffix(":hq")
        .or_else(|| lower.strip_suffix(":lt"))
        .unwrap_or(&lower);
    if candidate.is_empty() {
        return None;
    }
    find_skin_case_insensitive(mgr, candidate)
}

fn apply_owner_skin_fx(
    base: Option<SkinVoiceParams>,
    owner_params: Option<&SkinVoiceParams>,
) -> Option<SkinVoiceParams> {
    let owner_slot = owner_params.and_then(|p| p.skin_fx_slot);
    let owner_glitch = owner_params.and_then(|p| p.skin_fx_glitch);
    let owner_seed = owner_params.and_then(|p| p.skin_fx_seed);
    let owner_pitch = owner_params.and_then(|p| p.skin_fx_pitch);

    match (base, owner_slot) {
        (Some(mut params), slot) => {
            params.skin_fx_slot = slot;
            params.skin_fx_glitch = if slot.is_some() { owner_glitch } else { None };
            params.skin_fx_seed = if slot.is_some() { owner_seed } else { None };
            params.skin_fx_pitch = if slot.is_some() { owner_pitch } else { None };
            Some(params)
        }
        (None, Some(slot)) => Some(SkinVoiceParams {
            skin_fx_slot: Some(slot),
            skin_fx_glitch: owner_glitch,
            skin_fx_seed: owner_seed,
            skin_fx_pitch: owner_pitch,
            ..SkinVoiceParams::default()
        }),
        (None, None) => None,
    }
}

fn try_merge_lite_pack(
    mgr: &mut SkinManager,
    lower_eff: &str,
    voice_params: Option<SkinVoiceParams>,
) -> Result<Option<SkinVoiceParams>, String> {
    let Some(raw_skin) = lower_eff.strip_suffix(":lt") else {
        return Ok(None);
    };
    let Some(matched_skin) = find_skin_case_insensitive(mgr, raw_skin) else {
        return Ok(None);
    };
    let Some(pack) = mgr
        .load_expressive_voice_pack(&matched_skin)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    Ok(merge_lite_tuning(voice_params, &pack))
}

fn resolve_skin_voice_bundle(
    mgr: &mut SkinManager,
    active_skin: String,
    tts_cfg: TtsConfig,
) -> Result<ResolvedVoiceBundle, String> {
    let persona = mgr.load_skin(&active_skin).ok().map(|s| s.manifest.persona);
    let active_has_expressive = mgr
        .load_expressive_voice_pack(&active_skin)
        .map_err(|e| e.to_string())?
        .is_some();
    let skin_default_voice = if active_has_expressive {
        Some(format!("{active_skin}:hq"))
    } else {
        persona.as_ref().and_then(|p| p.voice.clone())
    };
    let mut voice_params = persona.and_then(|p| p.voice_params);
    let (custom_voices, extra_voice_options) = collect_skin_voice_sources(mgr);

    let mut effective_voice = tts_cfg.resolve_voice(&active_skin, skin_default_voice.as_deref());
    // Backward compatibility: older configs may store the bare skin id for an expressive skin.
    if active_has_expressive && effective_voice.eq_ignore_ascii_case(&active_skin) {
        effective_voice = format!("{active_skin}:hq");
    }

    let owner_skin = voice_owner_skin_id(mgr, &effective_voice);
    let owner_voice_params = owner_skin
        .as_deref()
        .and_then(|sid| mgr.load_skin(sid).ok())
        .and_then(|s| s.manifest.persona.voice_params);

    let lower_eff = effective_voice.to_ascii_lowercase();
    let expressive_pack = if let Some(raw_skin) = lower_eff.strip_suffix(":hq") {
        let Some(matched_skin) = find_skin_case_insensitive(mgr, raw_skin) else {
            return Err(format!(
                "Expressive voice '{effective_voice}' not found in available skins"
            ));
        };
        mgr.load_expressive_voice_pack(&matched_skin)
            .map_err(|e| e.to_string())?
    } else {
        if let Some(merged) = try_merge_lite_pack(mgr, &lower_eff, voice_params.clone())? {
            voice_params = Some(merged);
        }
        None
    };

    // Lock character FX (e.g. Proto-VOX slot 1) to the selected voice's owning skin.
    voice_params = apply_owner_skin_fx(voice_params, owner_voice_params.as_ref());

    Ok(ResolvedVoiceBundle {
        active_skin,
        skin_default_voice,
        voice_params,
        custom_voices,
        extra_voice_options,
        expressive_pack,
        tts_cfg,
    })
}

fn active_skin_voice_bundle(state: &AppState) -> Result<ResolvedVoiceBundle, String> {
    let (active_skin, tts_cfg) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (cfg.active_skin.clone(), cfg.tts.clone())
    };
    let mut mgr = state
        .skins
        .lock()
        .map_err(|_| "SkinManager lock poisoned".to_string())?;
    resolve_skin_voice_bundle(&mut mgr, active_skin, tts_cfg)
}

/// Returns `true` when the currently selected voice resolves to an expressive voice pack.
///
/// # Errors
///
/// Returns an error if config/skin locks are poisoned or loading an expressive voice pack fails.
pub fn is_active_voice_expressive(state: &AppState) -> Result<bool, String> {
    Ok(active_skin_voice_bundle(state)?.expressive_pack.is_some())
}

/// Resolves active skin voice metadata, custom skin voice blobs, and TTS config under lock order.
///
/// # Errors
///
/// Returns an error if config/skin locks are poisoned or loading an expressive voice pack fails.
pub fn active_skin_voice_info(state: &AppState) -> Result<ActiveSkinVoiceInfo, String> {
    let bundle = active_skin_voice_bundle(state)?;
    Ok((
        bundle.active_skin,
        bundle.skin_default_voice,
        bundle.voice_params,
        bundle.custom_voices,
        bundle.expressive_pack,
        bundle.tts_cfg,
    ))
}

/// Computes and returns the current Pocket TTS status, active voice, and discovered custom voices.
///
/// # Errors
///
/// Returns an error if the config or skin-manager mutex is poisoned.
#[tauri::command]
pub async fn get_tts_status(state: State<'_, AppState>) -> Result<TtsStatus, String> {
    let (active_skin, tts_cfg) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (cfg.active_skin.clone(), cfg.tts.clone())
    };
    let skins = std::sync::Arc::clone(&state.skins);
    let supervisor = std::sync::Arc::clone(&state.tts);
    tokio::task::spawn_blocking(move || {
        let bundle = {
            let mut mgr = skins
                .lock()
                .map_err(|_| "SkinManager lock poisoned".to_string())?;
            resolve_skin_voice_bundle(&mut mgr, active_skin, tts_cfg)?
        };
        Ok(supervisor.status(
            &bundle.tts_cfg,
            &bundle.active_skin,
            bundle.skin_default_voice.as_deref(),
            bundle.voice_params.as_ref(),
            &bundle.custom_voices,
            &bundle.extra_voice_options,
            bundle.expressive_pack.as_ref(),
        ))
    })
    .await
    .map_err(|e| format!("TTS status task failed: {e}"))?
}

/// Request payload for [`save_tts_settings`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveTtsSettingsRequest {
    pub enabled: bool,
    pub auto_speak: bool,
    #[serde(default)]
    pub expressive_enabled: Option<bool>,
    #[serde(default)]
    pub dsp_profile: Option<String>,
    #[serde(default)]
    pub quant: Option<String>,
    #[serde(default)]
    pub quantize_mimi: Option<bool>,
    #[serde(default)]
    pub randomize_seed: Option<bool>,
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
) -> Result<(), String> {
    tts.enabled = request.enabled;
    tts.auto_speak = request.auto_speak;
    if let Some(exp) = request.expressive_enabled {
        tts.expressive_enabled = exp;
    }
    if let Some(raw_dsp) = request.dsp_profile {
        let profile = MasterProfile::from_name(&raw_dsp).map_err(|e| format!("{e:#}"))?;
        tts.dsp_profile = profile.as_str().to_string();
    }
    if let Some(raw_quant) = request.quant {
        let norm = match raw_quant.trim().to_ascii_lowercase().as_str() {
            "" | "q8" | "q8_0" | "int8" => "q8_0",
            "q4" | "q4_0" | "int4" => "q4_0",
            other => {
                return Err(format!(
                    "Unsupported tts.quant '{other}' (expected 'q8_0' or 'q4_0')"
                ));
            }
        };
        tts.quant = norm.to_string();
    }
    if let Some(q_mimi) = request.quantize_mimi {
        tts.quantize_mimi = q_mimi;
    }
    if let Some(rnd) = request.randomize_seed {
        tts.randomize_seed = rnd;
    }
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
    Ok(())
}

/// Validates and persists Pocket TTS playback and sampling settings, returning the updated status.
///
/// # Errors
///
/// Returns an error if the config or skin-manager mutex is poisoned, or saving config fails.
#[tauri::command]
pub async fn save_tts_settings(
    state: State<'_, AppState>,
    request: SaveTtsSettingsRequest,
) -> Result<TtsStatus, String> {
    let (active_skin, full_cfg, tts_cfg) = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        let skin = cfg.active_skin.clone();
        apply_tts_settings_request(&mut cfg.tts, &skin, request)?;
        (skin, cfg.clone(), cfg.tts.clone())
    };
    let skins = std::sync::Arc::clone(&state.skins);
    let supervisor = std::sync::Arc::clone(&state.tts);
    tokio::task::spawn_blocking(move || {
        full_cfg.save().map_err(|e| e.to_string())?;
        let bundle = {
            let mut mgr = skins
                .lock()
                .map_err(|_| "SkinManager lock poisoned".to_string())?;
            resolve_skin_voice_bundle(&mut mgr, active_skin, tts_cfg)?
        };
        Ok(supervisor.status(
            &bundle.tts_cfg,
            &bundle.active_skin,
            bundle.skin_default_voice.as_deref(),
            bundle.voice_params.as_ref(),
            &bundle.custom_voices,
            &bundle.extra_voice_options,
            bundle.expressive_pack.as_ref(),
        ))
    })
    .await
    .map_err(|e| format!("Save TTS settings task failed: {e}"))?
}

/// Preloads the active TTS model and voice weights on a blocking worker thread.
///
/// # Errors
///
/// Returns an error if reading active skin/voice config fails, the blocking task panics, or TTS warmup fails.
#[tauri::command]
pub async fn tts_warmup(state: State<'_, AppState>) -> Result<TtsStatus, String> {
    let bundle = active_skin_voice_bundle(&state)?;
    let supervisor = std::sync::Arc::clone(&state.tts);
    tokio::task::spawn_blocking(move || {
        supervisor.warmup(
            &bundle.tts_cfg,
            &bundle.active_skin,
            bundle.skin_default_voice.as_deref(),
            bundle.voice_params.as_ref(),
            &bundle.custom_voices,
            &bundle.extra_voice_options,
            bundle.expressive_pack.as_ref(),
        )
    })
    .await
    .map_err(|e| format!("TTS warmup task failed: {e}"))?
    .map_err(|e| e.to_string())
}

/// Synthesizes `text` using the active TTS engine and returns a base64-encoded WAV audio string.
///
/// # Errors
///
/// Returns an error if reading active skin/voice config fails, the blocking task panics, or synthesis/encoding fails.
#[tauri::command]
pub async fn tts_speak(state: State<'_, AppState>, text: String) -> Result<String, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, expressive_pack, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = std::sync::Arc::clone(&state.tts);
    tokio::task::spawn_blocking(move || {
        supervisor.speak_wav_base64(
            &text,
            &tts_cfg,
            &active_skin,
            skin_default_voice.as_deref(),
            voice_params.as_ref(),
            &custom_voices,
            expressive_pack.as_ref(),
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
    let (active_skin, skin_default_voice, voice_params, custom_voices, expressive_pack, tts_cfg) =
        active_skin_voice_info(&state)?;
    let supervisor = std::sync::Arc::clone(&state.tts);
    tokio::task::spawn_blocking(move || {
        let ctx = SpeakContext {
            cfg: &tts_cfg,
            active_skin: &active_skin,
            skin_default_voice: skin_default_voice.as_deref(),
            voice_params: voice_params.as_ref(),
            custom_voices: &custom_voices,
            expressive_pack: expressive_pack.as_ref(),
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

    fn apply_clear_tts_settings_case(tts: &mut TtsConfig) {
        apply_tts_settings_request(
            tts,
            "gremlin",
            SaveTtsSettingsRequest {
                enabled: false,
                auto_speak: false,
                expressive_enabled: Some(false),
                dsp_profile: Some("off".to_string()),
                quant: Some("q8_0".to_string()),
                quantize_mimi: Some(false),
                randomize_seed: Some(false),
                voice: "   ".to_string(),
                speed: None,
                temperature: None,
                sampler_decode_steps: None,
                noise_clamp: None,
                eos_threshold: None,
            },
        )
        .expect("valid settings");
        assert!(!tts.expressive_enabled);
        assert_eq!(tts.dsp_profile, "off");
        assert!(!tts.quantize_mimi);
        assert!(!tts.randomize_seed);
        assert!(!tts.skin_voices.contains_key("gremlin"));
    }

    #[test]
    fn apply_tts_settings_clamps_sampling_and_updates_skin_voice() {
        let mut tts = TtsConfig::default();
        apply_tts_settings_request(
            &mut tts,
            "gremlin",
            SaveTtsSettingsRequest {
                enabled: true,
                auto_speak: true,
                expressive_enabled: Some(true),
                dsp_profile: Some("spoken-word".to_string()),
                quant: Some("q4_0".to_string()),
                quantize_mimi: Some(true),
                randomize_seed: Some(true),
                voice: "  custom_voice  ".to_string(),
                speed: Some(9.0),
                temperature: Some(-1.0),
                sampler_decode_steps: Some(99),
                noise_clamp: Some(f32::NAN),
                eos_threshold: Some(5.0),
            },
        )
        .expect("valid settings");
        assert!(tts.enabled);
        assert!(tts.expressive_enabled);
        assert_eq!(tts.dsp_profile, "spoken-word");
        assert_eq!(tts.quant, "q4_0");
        assert!(tts.quantize_mimi);
        assert!(tts.randomize_seed);
        assert_eq!(tts.speed, Some(2.0));
        assert_eq!(tts.temperature, Some(0.0));
        assert_eq!(tts.sampler_decode_steps, Some(20));
        assert!(tts.noise_clamp.is_none());
        assert_eq!(tts.eos_threshold, Some(0.0));
        assert_eq!(
            tts.skin_voices.get("gremlin").map(String::as_str),
            Some("custom_voice")
        );

        apply_clear_tts_settings_case(&mut tts);
        assert!(
            apply_tts_settings_request(
                &mut tts,
                "gremlin",
                SaveTtsSettingsRequest {
                    enabled: false,
                    auto_speak: false,
                    expressive_enabled: None,
                    dsp_profile: Some("invalid-preset".to_string()),
                    quant: None,
                    quantize_mimi: None,
                    randomize_seed: None,
                    voice: String::new(),
                    speed: None,
                    temperature: None,
                    sampler_decode_steps: None,
                    noise_clamp: None,
                    eos_threshold: None,
                },
            )
            .is_err()
        );
    }

    #[test]
    fn merge_lite_tuning_clears_zero_noise_clamp() {
        let manifest_json = serde_json::json!({
            "schema_version": 1,
            "skin_id": "cybernetic",
            "tts_model": {
                "label": "100m-v2",
                "model_slug": "100m_v2",
                "emb_dim": 1024,
                "model_repo": "kyutai/pocket-tts",
                "model_file": "languages/english_2026-10/model.safetensors",
                "model_rev": "rev",
                "tok_repo": "kyutai/pocket-tts-without-voice-cloning",
                "tok_file": "languages/english_2026-09/tokenizer.model",
                "tok_rev": "main"
            },
            "inference": {
                "steer_mode": "bures",
                "hybrid_mode": "dual-hybrid"
            },
            "fallback_18m": {
                "mode": "single-emotion",
                "filename": "voice_18m_refl.safetensors",
                "bytes": 16,
                "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                "tts_model": {
                    "label": "18m-refl",
                    "model_slug": "18m_refl",
                    "emb_dim": 512,
                    "model_repo": "kyutai/pocket-tts",
                    "model_file": "languages/english_18m_refl_2026-10/model.safetensors",
                    "model_rev": "rev",
                    "tok_repo": "kyutai/pocket-tts-without-voice-cloning",
                    "tok_file": "languages/english_18m_refl_2026-10/tokenizer.model",
                    "tok_rev": "rev"
                },
                "tuning": {
                    "temp": 0.4,
                    "noise_clamp": 0.0,
                    "eos_threshold": -4.0
                }
            }
        });
        let pack = ExpressiveVoicePackBytes {
            skin_id: "cybernetic".to_string(),
            manifest_json: serde_json::to_vec(&manifest_json).expect("json"),
            anchor_bytes: std::sync::Arc::from(&[][..]),
            head_b_bytes: None,
            fallback_18m_bytes: None,
        };
        let base = SkinVoiceParams {
            noise_clamp: Some(1.0),
            skin_fx_slot: Some(1),
            ..SkinVoiceParams::default()
        };
        let merged = merge_lite_tuning(Some(base), &pack).expect("merged");
        assert_eq!(merged.temperature, Some(0.4));
        assert_eq!(merged.noise_clamp, None);
        assert_eq!(merged.eos_threshold, Some(-4.0));
        assert_eq!(merged.skin_fx_slot, Some(1));
    }

    #[test]
    fn apply_owner_skin_fx_locks_fx_to_voice_owner() {
        let cyber_owner = SkinVoiceParams {
            skin_fx_slot: Some(1),
            skin_fx_glitch: Some(0.15),
            skin_fx_seed: Some(99),
            ..SkinVoiceParams::default()
        };
        // Non-FX skin picking Cybernetic voice gets Cybernetic's Proto-VOX FX.
        let applied = apply_owner_skin_fx(None, Some(&cyber_owner)).expect("applied");
        assert_eq!(applied.skin_fx_slot, Some(1));
        assert_eq!(applied.skin_fx_glitch, Some(0.15));
        assert_eq!(applied.skin_fx_seed, Some(99));

        // Cybernetic skin picking a non-FX voice clears Proto-VOX FX.
        let cleared = apply_owner_skin_fx(Some(cyber_owner), None).expect("cleared");
        assert_eq!(cleared.skin_fx_slot, None);
        assert_eq!(cleared.skin_fx_glitch, None);
        assert_eq!(cleared.skin_fx_seed, None);
    }
}
