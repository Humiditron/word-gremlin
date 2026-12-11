use crate::config::{resolve_data_dir, TtsConfig};
use crate::pocket_tts::config::Config as PocketConfig;
use crate::pocket_tts::defaults;
use crate::pocket_tts::model::{GenerationParams, LoadOptions, TtsModel, VoiceState};
use crate::skins::SkinVoiceParams;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsVoiceOption {
    pub name: String,
    pub language: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsStatus {
    pub enabled: bool,
    pub auto_speak: bool,
    pub loaded: bool,
    pub model: String,
    pub quant: String,
    pub active_skin: String,
    pub skin_default_voice: Option<String>,
    pub voice: String,
    pub effective_voice: String,
    pub speed: f32,
    pub temperature: Option<f32>,
    pub sampler_decode_steps: Option<usize>,
    pub noise_clamp: Option<f32>,
    pub eos_threshold: Option<f32>,
    pub voices: Vec<TtsVoiceOption>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum TtsStreamEvent {
    Chunk {
        seq: usize,
        sample_rate: u32,
        wav_base64: String,
    },
    Done {
        total_chunks: usize,
        total_audio_secs: f32,
        elapsed_ms: u64,
        cancelled: bool,
    },
}

type PcmChunkHandler<'a> = &'a mut (dyn FnMut(&[f32], u32) -> Result<(), String> + Send);

enum PocketBackend {
    Q8(TtsModel<xn::quantized::Q80F32>, HashMap<String, VoiceState<xn::quantized::Q80F32>>),
    F32(
        TtsModel<xn::Unquantized<f32, xn::CpuDevice>>,
        HashMap<String, VoiceState<xn::Unquantized<f32, xn::CpuDevice>>>,
    ),
}

impl PocketBackend {
    fn sample_rate(&self) -> u32 {
        match self {
            Self::Q8(m, _) => m.sample_rate() as u32,
            Self::F32(m, _) => m.sample_rate() as u32,
        }
    }

    fn synthesize(
        &mut self,
        voice_key: &str,
        voice_source: &str,
        text: &str,
        params: &GenerationParams,
    ) -> Result<Vec<f32>, String> {
        let stop = AtomicBool::new(false);
        let mut pcm = Vec::new();
        self.synthesize_stream(
            voice_key,
            voice_source,
            text,
            params,
            &stop,
            &mut |chunk, _sr| {
                pcm.extend_from_slice(chunk);
                Ok(())
            },
        )?;
        Ok(pcm)
    }

    fn synthesize_stream(
        &mut self,
        voice_key: &str,
        voice_source: &str,
        text: &str,
        params: &GenerationParams,
        stop: &AtomicBool,
        on_chunk: PcmChunkHandler<'_>,
    ) -> Result<(), String> {
        match self {
            Self::Q8(model, cache) => {
                if !cache.contains_key(voice_key) {
                    let state = model
                        .get_state_for_audio_prompt(voice_source, false)
                        .map_err(|e| format!("Failed to load Pocket TTS voice '{voice_source}': {e:#}"))?;
                    cache.insert(voice_key.to_string(), state);
                }
                let voice_state = cache
                    .get(voice_key)
                    .ok_or_else(|| "Voice state missing after load".to_string())?;
                let sr = model.sample_rate() as u32;
                model
                    .generate_audio_stream_with_params(
                        voice_state,
                        text,
                        defaults::MAX_TOKEN_PER_CHUNK,
                        params,
                        stop,
                        &mut |chunk| on_chunk(chunk, sr).map_err(anyhow::Error::msg),
                    )
                    .map_err(|e| format!("Pocket TTS synthesis failed: {e:#}"))?;
            }
            Self::F32(model, cache) => {
                if !cache.contains_key(voice_key) {
                    let state = model
                        .get_state_for_audio_prompt(voice_source, false)
                        .map_err(|e| format!("Failed to load Pocket TTS voice '{voice_source}': {e:#}"))?;
                    cache.insert(voice_key.to_string(), state);
                }
                let voice_state = cache
                    .get(voice_key)
                    .ok_or_else(|| "Voice state missing after load".to_string())?;
                let sr = model.sample_rate() as u32;
                model
                    .generate_audio_stream_with_params(
                        voice_state,
                        text,
                        defaults::MAX_TOKEN_PER_CHUNK,
                        params,
                        stop,
                        &mut |chunk| on_chunk(chunk, sr).map_err(anyhow::Error::msg),
                    )
                    .map_err(|e| format!("Pocket TTS synthesis failed: {e:#}"))?;
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TtsCacheKey {
    model: String,
    quant: String,
    sampler_decode_steps: Option<usize>,
}

struct LoadedTts {
    cache_key: TtsCacheKey,
    backend: PocketBackend,
}

pub struct TtsSupervisor {
    state: Mutex<Option<LoadedTts>>,
    active_stop: Mutex<Option<Arc<AtomicBool>>>,
}

pub fn discover_custom_voices(extra_voices: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    let mut merged = Vec::new();
    let mut seen = HashSet::new();

    for (name, path) in extra_voices {
        let clean = name.trim();
        if !clean.is_empty() && path.is_file() && seen.insert(clean.to_ascii_lowercase()) {
            merged.push((clean.to_string(), path.clone()));
        }
    }

    let global_dir = resolve_data_dir().join("voices");
    if global_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&global_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("safetensors"))
                        .unwrap_or(false)
                {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        let clean = stem.trim();
                        if !clean.is_empty() && seen.insert(clean.to_ascii_lowercase()) {
                            merged.push((clean.to_string(), p));
                        }
                    }
                }
            }
        }
    }

    merged.sort_by_key(|a| a.0.to_ascii_lowercase());
    merged
}

fn build_voice_options(custom: &[(String, PathBuf)]) -> Vec<TtsVoiceOption> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for (name, _) in custom {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(TtsVoiceOption {
                name: name.clone(),
                language: "custom".to_string(),
                description: "Custom voice (.safetensors)".to_string(),
            });
        }
    }

    let mut builtin: Vec<&str> = defaults::predefined_voice_names();
    builtin.sort_by_key(|a| a.to_ascii_lowercase());
    for name in builtin {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(TtsVoiceOption {
                name: name.to_string(),
                language: "builtin".to_string(),
                description: "Kyutai Pocket TTS built-in voice".to_string(),
            });
        }
    }

    out
}

impl TtsSupervisor {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(None),
            active_stop: Mutex::new(None),
        }
    }

    pub fn stop_active(&self) {
        if let Ok(guard) = self.active_stop.lock() {
            if let Some(flag) = guard.as_ref() {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn status(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, PathBuf)],
    ) -> TtsStatus {
        let override_voice = cfg
            .skin_voices
            .get(active_skin)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let effective_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let skin_default = skin_default_voice
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let custom = discover_custom_voices(custom_voices);
        let voices = build_voice_options(&custom);

        let Ok(guard) = self.state.lock() else {
            return TtsStatus {
                enabled: cfg.enabled,
                auto_speak: cfg.auto_speak,
                loaded: false,
                model: cfg.model.clone(),
                quant: cfg.quant.clone(),
                active_skin: active_skin.to_string(),
                skin_default_voice: skin_default,
                voice: override_voice,
                effective_voice,
                speed: cfg.speed.clamp(0.5, 2.0),
                temperature: cfg.temperature.or_else(|| voice_params.and_then(|p| p.temperature)),
                sampler_decode_steps: cfg.sampler_decode_steps.or_else(|| voice_params.and_then(|p| p.sampler_decode_steps)),
                noise_clamp: cfg.noise_clamp.or_else(|| voice_params.and_then(|p| p.noise_clamp)),
                eos_threshold: cfg.eos_threshold.or_else(|| voice_params.and_then(|p| p.eos_threshold)),
                voices,
                error: Some("TTS state lock poisoned".to_string()),
            };
        };
        let loaded = guard
            .as_ref()
            .map(|l| l.cache_key == cache_key_for(cfg, voice_params))
            .unwrap_or(false);
        TtsStatus {
            enabled: cfg.enabled,
            auto_speak: cfg.auto_speak,
            loaded,
            model: cfg.model.clone(),
            quant: cfg.quant.clone(),
            active_skin: active_skin.to_string(),
            skin_default_voice: skin_default,
            voice: override_voice,
            effective_voice,
            speed: cfg.speed.clamp(0.5, 2.0),
            temperature: cfg.temperature.or_else(|| voice_params.and_then(|p| p.temperature)),
            sampler_decode_steps: cfg.sampler_decode_steps.or_else(|| voice_params.and_then(|p| p.sampler_decode_steps)),
            noise_clamp: cfg.noise_clamp.or_else(|| voice_params.and_then(|p| p.noise_clamp)),
            eos_threshold: cfg.eos_threshold.or_else(|| voice_params.and_then(|p| p.eos_threshold)),
            voices,
            error: None,
        }
    }

    pub fn warmup(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, PathBuf)],
    ) -> Result<TtsStatus, String> {
        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "TTS state lock poisoned".to_string())?;
        ensure_loaded(&mut guard, cfg, voice_params)?;
        let voices = build_voice_options(&custom);
        let override_voice = cfg
            .skin_voices
            .get(active_skin)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let effective_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let skin_default = skin_default_voice
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(TtsStatus {
            enabled: cfg.enabled,
            auto_speak: cfg.auto_speak,
            loaded: true,
            model: cfg.model.clone(),
            quant: cfg.quant.clone(),
            active_skin: active_skin.to_string(),
            skin_default_voice: skin_default,
            voice: override_voice,
            effective_voice,
            speed: cfg.speed.clamp(0.5, 2.0),
            temperature: cfg.temperature.or_else(|| voice_params.and_then(|p| p.temperature)),
            sampler_decode_steps: cfg.sampler_decode_steps.or_else(|| voice_params.and_then(|p| p.sampler_decode_steps)),
            noise_clamp: cfg.noise_clamp.or_else(|| voice_params.and_then(|p| p.noise_clamp)),
            eos_threshold: cfg.eos_threshold.or_else(|| voice_params.and_then(|p| p.eos_threshold)),
            voices,
            error: None,
        })
    }

    pub fn speak_wav_base64(
        &self,
        text: &str,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, PathBuf)],
    ) -> Result<String, String> {
        if !cfg.enabled {
            return Err("TTS is disabled in Settings -> Voice & TTS".to_string());
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err("Nothing to speak".to_string());
        }

        let normalized = normalize_tts_text(clean);
        if normalized.is_empty() {
            return Err("Nothing to speak".to_string());
        }

        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "TTS state lock poisoned".to_string())?;
        ensure_loaded(&mut guard, cfg, voice_params)?;

        let loaded = guard
            .as_mut()
            .ok_or_else(|| "TTS engine failed to remain loaded".to_string())?;

        let target_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let (voice_key, voice_source) = if !target_voice.is_empty() {
            if let Some((_custom_name, custom_path)) = custom
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&target_voice))
            {
                (
                    format!("custom:{}", custom_path.display()),
                    custom_path.to_string_lossy().into_owned(),
                )
            } else {
                (format!("voice:{target_voice}"), target_voice)
            }
        } else {
            let def = defaults::get_default_voice_for_language(Some(cfg.model.trim()), false);
            (format!("voice:{def}"), def)
        };

        let gen_params = generation_params_for(cfg, voice_params);
        let t0 = std::time::Instant::now();
        let raw_pcm = loaded
            .backend
            .synthesize(&voice_key, &voice_source, &normalized, &gen_params)?;
        let pcm = apply_speed_stretch(&raw_pcm, cfg.speed)?;
        let sample_rate = loaded.backend.sample_rate();
        let audio_secs = pcm.len() as f32 / sample_rate.max(1) as f32;
        eprintln!(
            "[TTS] synthesized {:.2}s audio in {}ms (voice={})",
            audio_secs,
            t0.elapsed().as_millis(),
            voice_key
        );
        let wav = encode_pcm_f32_to_wav(&pcm, sample_rate)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(wav))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn speak_stream(
        &self,
        text: &str,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, PathBuf)],
        mut on_event: impl FnMut(TtsStreamEvent) -> Result<(), String> + Send,
    ) -> Result<(), String> {
        if !cfg.enabled {
            return Err("TTS is disabled in Settings -> Voice & TTS".to_string());
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err("Nothing to speak".to_string());
        }

        let normalized = normalize_tts_text(clean);
        if normalized.is_empty() {
            return Err("Nothing to speak".to_string());
        }

        self.stop_active();
        let stop = Arc::new(AtomicBool::new(false));
        if let Ok(mut active) = self.active_stop.lock() {
            *active = Some(stop.clone());
        }

        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "TTS state lock poisoned".to_string())?;
        ensure_loaded(&mut guard, cfg, voice_params)?;

        let loaded = guard
            .as_mut()
            .ok_or_else(|| "TTS engine failed to remain loaded".to_string())?;

        let target_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let (voice_key, voice_source) = if !target_voice.is_empty() {
            if let Some((_custom_name, custom_path)) = custom
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&target_voice))
            {
                (
                    format!("custom:{}", custom_path.display()),
                    custom_path.to_string_lossy().into_owned(),
                )
            } else {
                (format!("voice:{target_voice}"), target_voice)
            }
        } else {
            let def = defaults::get_default_voice_for_language(Some(cfg.model.trim()), false);
            (format!("voice:{def}"), def)
        };

        let gen_params = generation_params_for(cfg, voice_params);
        let t0 = std::time::Instant::now();
        let mut seq = 0usize;
        let mut total_samples = 0usize;
        let mut first_chunk_ms: Option<u128> = None;

        let synth_res = loaded.backend.synthesize_stream(
            &voice_key,
            &voice_source,
            &normalized,
            &gen_params,
            &stop,
            &mut |chunk_pcm, sample_rate| {
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if first_chunk_ms.is_none() {
                    first_chunk_ms = Some(t0.elapsed().as_millis());
                }
                let stretched = apply_speed_stretch(chunk_pcm, cfg.speed)?;
                total_samples += stretched.len();
                let wav = encode_pcm_f32_to_wav(&stretched, sample_rate)?;
                let wav_base64 = base64::engine::general_purpose::STANDARD.encode(wav);
                on_event(TtsStreamEvent::Chunk {
                    seq,
                    sample_rate,
                    wav_base64,
                })?;
                seq += 1;
                Ok(())
            },
        );

        let cancelled = stop.load(Ordering::Relaxed);
        if let Ok(mut active) = self.active_stop.lock() {
            if active.as_ref().is_some_and(|a| Arc::ptr_eq(a, &stop)) {
                *active = None;
            }
        }

        synth_res?;

        let sample_rate = loaded.backend.sample_rate().max(1);
        let total_audio_secs = total_samples as f32 / sample_rate as f32;
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        eprintln!(
            "[TTS] streamed {:.2}s audio across {} chunk(s) in {}ms (ttfa={}ms, cancelled={}, voice={})",
            total_audio_secs,
            seq,
            elapsed_ms,
            first_chunk_ms.unwrap_or(elapsed_ms as u128),
            cancelled,
            voice_key
        );

        on_event(TtsStreamEvent::Done {
            total_chunks: seq,
            total_audio_secs,
            elapsed_ms,
            cancelled,
        })
    }
}

fn generation_params_for(cfg: &TtsConfig, voice_params: Option<&SkinVoiceParams>) -> GenerationParams {
    GenerationParams {
        temperature: cfg.temperature.or_else(|| voice_params.and_then(|p| p.temperature)),
        noise_clamp: cfg.noise_clamp.or_else(|| voice_params.and_then(|p| p.noise_clamp)),
        eos_threshold: cfg.eos_threshold.or_else(|| voice_params.and_then(|p| p.eos_threshold)),
        frames_after_eos: voice_params.and_then(|p| p.frames_after_eos),
    }
}

fn cache_key_for(cfg: &TtsConfig, voice_params: Option<&SkinVoiceParams>) -> TtsCacheKey {
    TtsCacheKey {
        model: cfg.model.trim().to_string(),
        quant: cfg.quant.trim().to_ascii_lowercase(),
        sampler_decode_steps: cfg
            .sampler_decode_steps
            .or_else(|| voice_params.and_then(|p| p.sampler_decode_steps)),
    }
}

fn use_q8_quant(raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "q8" | "q8_0" | "int8" => Ok(true),
        "f32" | "float32" => Ok(false),
        other => Err(format!(
            "Unsupported tts.quant '{other}' for Pocket TTS v4.0 (expected 'q8_0' or 'f32')"
        )),
    }
}

fn ensure_loaded(
    slot: &mut Option<LoadedTts>,
    cfg: &TtsConfig,
    voice_params: Option<&SkinVoiceParams>,
) -> Result<(), String> {
    let key = cache_key_for(cfg, voice_params);
    if slot.as_ref().map(|l| l.cache_key == key).unwrap_or(false) {
        return Ok(());
    }

    let model = key.model.as_str();
    if model.is_empty() {
        return Err("tts.model must not be empty".to_string());
    }
    if model.starts_with("hf://gradium/phonon") {
        return Err(format!(
            "Legacy Phonon model '{model}' is no longer supported; set tts.model to 'english_18m_refl_2026-10' in config.default.json"
        ));
    }
    let quantize = use_q8_quant(&key.quant)?;

    let (config, origin) = PocketConfig::load(Some(model), None)
        .map_err(|e| format!("Failed to load Pocket TTS config '{model}': {e:#}"))?;
    let mut opts = LoadOptions::default();
    if let Some(steps) = key.sampler_decode_steps {
        opts.sampler_decode_steps = steps;
    }

    let backend = if quantize {
        let m = TtsModel::<xn::quantized::Q80F32>::load(config, origin, &opts)
            .map_err(|e| format!("Failed to load Pocket TTS model '{model}' (q8_0): {e:#}"))?;
        PocketBackend::Q8(m, HashMap::new())
    } else {
        let m = TtsModel::<xn::Unquantized<f32, xn::CpuDevice>>::load(config, origin, &opts)
            .map_err(|e| format!("Failed to load Pocket TTS model '{model}' (f32): {e:#}"))?;
        PocketBackend::F32(m, HashMap::new())
    };

    *slot = Some(LoadedTts {
        cache_key: key,
        backend,
    });
    Ok(())
}

fn normalize_tts_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let cleaned = line
            .replace(" () ", " ")
            .replace("()", "")
            .replace("**", "")
            .replace("__", "")
            .replace('`', "");
        let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            if !out.ends_with(['.', '!', '?', ':', ';']) {
                out.push('.');
            }
            out.push(' ');
        }
        out.push_str(&collapsed);
    }
    out
}

fn apply_speed_stretch(pcm: &[f32], speed: f32) -> Result<Vec<f32>, String> {
    let rate = if speed.is_finite() {
        speed.clamp(0.5, 2.0) as f64
    } else {
        1.0
    };
    if (rate - 1.0).abs() < 0.01 || pcm.len() < 2048 {
        return Ok(pcm.to_vec());
    }
    let arr = ndarray::Array1::from_iter(pcm.iter().map(|&s| s as f64));
    let stretched = librosa::effects::time_stretch(
        arr.view(),
        rate,
        &librosa::StftParams::default(),
    )
    .map_err(|e| format!("TTS time_stretch failed: {e}"))?;
    Ok(stretched
        .into_iter()
        .map(|v| (v as f32).clamp(-1.0, 1.0))
        .collect())
}

pub fn encode_pcm_f32_to_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, String> {
    let data_len = (samples.len() * 2) as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);

    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());

    for &s in samples {
        let i16_sample = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        wav.extend_from_slice(&i16_sample.to_le_bytes());
    }
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_pcm_f32_to_wav_produces_valid_header() {
        let samples = vec![0.0f32, 0.5, -0.5, 1.0, -1.0];
        let wav = encode_pcm_f32_to_wav(&samples, 24_000).expect("wav encode should succeed");
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]), 24_000);
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 10);
    }

    #[test]
    fn tts_disabled_fails_loudly() {
        let sup = TtsSupervisor::new();
        let cfg = TtsConfig::default();
        let err = sup
            .speak_wav_base64("Hello world", &cfg, "cybernetic", None, None, &[])
            .expect_err("disabled TTS must fail loudly");
        assert!(err.contains("disabled"));
    }

    #[test]
    fn cache_key_tracks_voice_params() {
        let mut cfg = TtsConfig::default();
        let k_none = cache_key_for(&cfg, None);
        let params = SkinVoiceParams {
            temperature: Some(0.25),
            sampler_decode_steps: Some(4),
            noise_clamp: Some(1.0),
            eos_threshold: Some(-5.5),
            frames_after_eos: Some(6),
        };
        let k_set = cache_key_for(&cfg, Some(&params));

        let mut params_diff_skin = params.clone();
        params_diff_skin.temperature = Some(0.45);
        params_diff_skin.noise_clamp = Some(0.8);
        params_diff_skin.eos_threshold = None;
        params_diff_skin.frames_after_eos = None;
        assert_eq!(k_set, cache_key_for(&cfg, Some(&params_diff_skin)));

        cfg.quant = "f32".to_string();
        assert_ne!(k_none, cache_key_for(&cfg, None));
    }

    #[test]
    fn normalize_tts_text_strips_empty_parens_and_breaks_lines_cleanly() {
        let raw = "Wikipedia — Potato:\nThe potato () is a **starchy** vegetable\nNext line.";
        let norm = normalize_tts_text(raw);
        assert_eq!(
            norm,
            "Wikipedia — Potato: The potato is a starchy vegetable. Next line."
        );
    }

    #[test]
    fn tts_voice_resolution_prefers_skin_override_then_skin_default() {
        let mut cfg = TtsConfig {
            voice: "GlobalVoice".to_string(),
            ..Default::default()
        };
        assert_eq!(
            cfg.resolve_voice("cybernetic", Some("SkinVoice")),
            "SkinVoice"
        );
        assert_eq!(cfg.resolve_voice("cybernetic", None), "GlobalVoice");

        cfg.skin_voices
            .insert("cybernetic".to_string(), "OverrideVoice".to_string());
        assert_eq!(
            cfg.resolve_voice("cybernetic", Some("SkinVoice")),
            "OverrideVoice"
        );
        assert_eq!(
            cfg.resolve_voice("kitty", Some("KittyVoice")),
            "KittyVoice"
        );
    }
}
