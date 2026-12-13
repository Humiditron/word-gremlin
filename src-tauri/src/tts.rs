/*
######################################################
||                                                  ||
||  File:       tts.rs                              ||
||  Abstract:   TTS supervisor & WSOLA stretch.     ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Local Pocket TTS runtime manager and streaming WAV chunker.

use crate::config::{resolve_data_dir, TtsConfig};
use crate::pocket_tts::{
    get_default_voice_for_language, predefined_voice_names, FlowType, GenerationParams,
    LoadOptions, PocketConfig, TtsModel, VoiceState, MAX_TOKEN_PER_CHUNK,
};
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TtsParamOverrides {
    pub speed: bool,
    pub temperature: bool,
    pub sampler_decode_steps: bool,
    pub noise_clamp: bool,
    pub eos_threshold: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsStatus {
    pub enabled: bool,
    pub auto_speak: bool,
    pub loaded: bool,
    pub model: String,
    pub quant: String,
    pub flow_type: String,
    pub supports_decode_steps: bool,
    pub default_temperature: f32,
    pub default_eos_threshold: f32,
    pub active_skin: String,
    pub skin_default_voice: Option<String>,
    pub voice: String,
    pub effective_voice: String,
    pub speed: f32,
    pub temperature: Option<f32>,
    pub sampler_decode_steps: Option<usize>,
    pub noise_clamp: Option<f32>,
    pub eos_threshold: Option<f32>,
    pub overrides: TtsParamOverrides,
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

/// Errors returned by Pocket TTS loading, voice resolution, synthesis, and streaming.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TtsError {
    /// TTS is disabled in configuration.
    #[error("TTS is disabled in Settings -> Voice & TTS")]
    Disabled,
    /// Input text was empty after trimming/normalization.
    #[error("Nothing to speak")]
    EmptyInput,
    /// Internal TTS state mutex was poisoned.
    #[error("{0}")]
    LockPoisoned(String),
    /// Invalid or unsupported TTS configuration.
    #[error("{0}")]
    Config(String),
    /// Model loading, voice loading, or audio synthesis failure.
    #[error("{0}")]
    Backend(String),
    /// Streaming event callback failure.
    #[error("{0}")]
    StreamCallback(String),
}

/// Validated audio sample rate in Hz (`>= 8000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SampleRateHz(u32);

impl SampleRateHz {
    /// Creates a [`SampleRateHz`] if `hz` is at least `8_000`.
    #[expect(
        dead_code,
        reason = "Checked constructor for validated audio sample rates"
    )]
    #[must_use]
    pub const fn new(hz: u32) -> Option<Self> {
        if hz < 8_000 {
            None
        } else {
            Some(Self(hz))
        }
    }

    /// Creates a [`SampleRateHz`] clamped to at least `8_000` Hz.
    #[must_use]
    pub const fn new_clamped(hz: u32) -> Self {
        if hz < 8_000 {
            Self(8_000)
        } else {
            Self(hz)
        }
    }

    /// Returns the underlying sample rate in Hz.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

type PcmChunkHandler<'a> = &'a mut (dyn FnMut(&[f32], SampleRateHz) -> Result<(), TtsError> + Send);

enum PocketBackend {
    Q8(
        TtsModel<xn::quantized::Q80F32>,
        HashMap<String, VoiceState<xn::quantized::Q80F32>>,
    ),
    F32(
        TtsModel<xn::Unquantized<f32, xn::CpuDevice>>,
        HashMap<String, VoiceState<xn::Unquantized<f32, xn::CpuDevice>>>,
    ),
}

#[derive(Debug, Clone)]
pub enum CustomVoiceSource {
    File(PathBuf),
    WgsBytes { skin_id: String, bytes: Arc<[u8]> },
}

#[derive(Debug, Clone)]
enum VoicePrompt {
    AudioOrName(String),
    SafetensorsBytes { label: String, bytes: Arc<[u8]> },
}

impl PocketBackend {
    const fn sample_rate(&self) -> SampleRateHz {
        match self {
            Self::Q8(m, _) => SampleRateHz::new_clamped(m.sample_rate() as u32),
            Self::F32(m, _) => SampleRateHz::new_clamped(m.sample_rate() as u32),
        }
    }

    fn synthesize(
        &mut self,
        voice_key: &str,
        voice_prompt: &VoicePrompt,
        text: &str,
        params: &GenerationParams,
    ) -> Result<Vec<f32>, TtsError> {
        let stop = AtomicBool::new(false);
        let mut pcm = Vec::new();
        self.synthesize_stream(
            voice_key,
            voice_prompt,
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
        voice_prompt: &VoicePrompt,
        text: &str,
        params: &GenerationParams,
        stop: &AtomicBool,
        on_chunk: PcmChunkHandler<'_>,
    ) -> Result<(), TtsError> {
        match self {
            Self::Q8(model, cache) => {
                if !cache.contains_key(voice_key) {
                    let state = match voice_prompt {
                        VoicePrompt::AudioOrName(src) => {
                            model.get_state_for_audio_prompt(src, false)
                        }
                        VoicePrompt::SafetensorsBytes { label, bytes } => {
                            model.import_state_from_bytes(label, Arc::clone(bytes))
                        }
                    }
                    .map_err(|e| {
                        TtsError::Backend(format!(
                            "Failed to load Pocket TTS voice '{voice_key}': {e:#}"
                        ))
                    })?;
                    cache.insert(voice_key.to_string(), state);
                }
                let voice_state = cache.get(voice_key).ok_or_else(|| {
                    TtsError::Backend("Voice state missing after load".to_string())
                })?;
                let sr = SampleRateHz::new_clamped(model.sample_rate() as u32);
                model
                    .generate_audio_stream_with_params(
                        voice_state,
                        text,
                        MAX_TOKEN_PER_CHUNK,
                        params,
                        stop,
                        &mut |chunk| on_chunk(chunk, sr).map_err(anyhow::Error::msg),
                    )
                    .map_err(|e| {
                        TtsError::Backend(format!("Pocket TTS synthesis failed: {e:#}"))
                    })?;
            }
            Self::F32(model, cache) => {
                if !cache.contains_key(voice_key) {
                    let state = match voice_prompt {
                        VoicePrompt::AudioOrName(src) => {
                            model.get_state_for_audio_prompt(src, false)
                        }
                        VoicePrompt::SafetensorsBytes { label, bytes } => {
                            model.import_state_from_bytes(label, Arc::clone(bytes))
                        }
                    }
                    .map_err(|e| {
                        TtsError::Backend(format!(
                            "Failed to load Pocket TTS voice '{voice_key}': {e:#}"
                        ))
                    })?;
                    cache.insert(voice_key.to_string(), state);
                }
                let voice_state = cache.get(voice_key).ok_or_else(|| {
                    TtsError::Backend("Voice state missing after load".to_string())
                })?;
                let sr = SampleRateHz::new_clamped(model.sample_rate() as u32);
                model
                    .generate_audio_stream_with_params(
                        voice_state,
                        text,
                        MAX_TOKEN_PER_CHUNK,
                        params,
                        stop,
                        &mut |chunk| on_chunk(chunk, sr).map_err(anyhow::Error::msg),
                    )
                    .map_err(|e| {
                        TtsError::Backend(format!("Pocket TTS synthesis failed: {e:#}"))
                    })?;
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

/// Merges skin-bundled `extra_voices` with global `.word-gremlin/voices/*.safetensors` files.
#[must_use]
pub fn discover_custom_voices(
    extra_voices: &[(String, CustomVoiceSource)],
) -> Vec<(String, CustomVoiceSource)> {
    let mut merged = Vec::new();
    let mut seen = HashSet::new();

    for (name, src) in extra_voices {
        let clean = name.trim();
        let valid = match src {
            CustomVoiceSource::File(p) => p.is_file(),
            CustomVoiceSource::WgsBytes { .. } => true,
        };
        if !clean.is_empty() && valid && seen.insert(clean.to_ascii_lowercase()) {
            merged.push((clean.to_string(), CustomVoiceSource::clone(src)));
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
                        .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"))
                {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        let clean = stem.trim();
                        if !clean.is_empty() && seen.insert(clean.to_ascii_lowercase()) {
                            merged.push((clean.to_string(), CustomVoiceSource::File(p)));
                        }
                    }
                }
            }
        }
    }

    merged.sort_by_key(|a| a.0.to_ascii_lowercase());
    merged
}

fn build_voice_options(custom: &[(String, CustomVoiceSource)]) -> Vec<TtsVoiceOption> {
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

    let mut builtin: Vec<&str> = predefined_voice_names();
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

fn resolve_voice_prompt(
    cfg: &TtsConfig,
    active_skin: &str,
    skin_default_voice: Option<&str>,
    custom: &[(String, CustomVoiceSource)],
) -> (String, VoicePrompt) {
    let target_voice = cfg.resolve_voice(active_skin, skin_default_voice);
    if target_voice.is_empty() {
        let def = get_default_voice_for_language(Some(cfg.model.trim()), false);
        (format!("voice:{def}"), VoicePrompt::AudioOrName(def))
    } else if let Some((_custom_name, src)) = custom
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(&target_voice))
    {
        match src {
            CustomVoiceSource::File(path) => (
                format!("custom:{}", path.display()),
                VoicePrompt::AudioOrName(path.to_string_lossy().into_owned()),
            ),
            CustomVoiceSource::WgsBytes { skin_id, bytes } => (
                format!("wgs:{skin_id}"),
                VoicePrompt::SafetensorsBytes {
                    label: format!("{skin_id}.wgs:voice.safetensors"),
                    bytes: Arc::clone(bytes),
                },
            ),
        }
    } else {
        (
            format!("voice:{target_voice}"),
            VoicePrompt::AudioOrName(target_voice),
        )
    }
}

/// Voice and skin synthesis parameters for [`TtsSupervisor::speak_stream`].
pub struct SpeakContext<'a> {
    pub cfg: &'a TtsConfig,
    pub active_skin: &'a str,
    pub skin_default_voice: Option<&'a str>,
    pub voice_params: Option<&'a SkinVoiceParams>,
    pub custom_voices: &'a [(String, CustomVoiceSource)],
}

impl TtsSupervisor {
    /// Creates an unloaded [`TtsSupervisor`] with no active synthesis cancellation flag.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            active_stop: Mutex::new(None),
        }
    }

    /// Signals any in-flight streaming TTS synthesis to stop.
    pub fn stop_active(&self) {
        if let Ok(guard) = self.active_stop.lock() {
            if let Some(flag) = guard.as_ref() {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Returns the current Pocket TTS readiness, active voice, and available voice options.
    #[must_use]
    pub fn status(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, CustomVoiceSource)],
    ) -> TtsStatus {
        let custom = discover_custom_voices(custom_voices);
        let voices = build_voice_options(&custom);

        let Ok(guard) = self.state.lock() else {
            return build_status(
                cfg,
                active_skin,
                skin_default_voice,
                voice_params,
                voices,
                false,
                Some("TTS state lock poisoned".to_string()),
            );
        };
        let loaded = guard
            .as_ref()
            .is_some_and(|l| l.cache_key == cache_key_for(cfg, voice_params));
        build_status(
            cfg,
            active_skin,
            skin_default_voice,
            voice_params,
            voices,
            loaded,
            None,
        )
    }

    /// Ensures the Pocket TTS model and voice embeddings are loaded for `cfg` and returns updated status.
    ///
    /// # Errors
    ///
    /// Returns an error if the TTS state mutex is poisoned or loading/initializing the Pocket TTS backend fails.
    pub fn warmup(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, CustomVoiceSource)],
    ) -> Result<TtsStatus, TtsError> {
        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| TtsError::LockPoisoned("TTS state lock poisoned".to_string()))?;
        ensure_loaded(&mut guard, cfg, voice_params)?;
        let voices = build_voice_options(&custom);
        Ok(build_status(
            cfg,
            active_skin,
            skin_default_voice,
            voice_params,
            voices,
            true,
            None,
        ))
    }

    /// Synthesizes `text` to PCM audio, applies speed stretching, and returns a base64-encoded WAV string.
    ///
    /// # Errors
    ///
    /// Returns an error if TTS is disabled, `text` is empty after normalization, the state mutex is poisoned,
    /// loading the backend fails, synthesis fails, or WAV encoding fails.
    pub fn speak_wav_base64(
        &self,
        text: &str,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, CustomVoiceSource)],
    ) -> Result<String, TtsError> {
        if !cfg.enabled {
            return Err(TtsError::Disabled);
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err(TtsError::EmptyInput);
        }

        let normalized = normalize_tts_text(clean);
        if normalized.is_empty() {
            return Err(TtsError::EmptyInput);
        }

        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| TtsError::LockPoisoned("TTS state lock poisoned".to_string()))?;
        ensure_loaded(&mut guard, cfg, voice_params)?;

        let loaded = guard
            .as_mut()
            .ok_or_else(|| TtsError::Backend("TTS engine failed to remain loaded".to_string()))?;

        let (voice_key, voice_prompt) =
            resolve_voice_prompt(cfg, active_skin, skin_default_voice, &custom);

        let gen_params = generation_params_for(cfg, voice_params);
        let t0 = std::time::Instant::now();
        let raw_pcm =
            loaded
                .backend
                .synthesize(&voice_key, &voice_prompt, &normalized, &gen_params)?;
        let sample_rate = loaded.backend.sample_rate();
        let speed = effective_speed(cfg, voice_params);
        let pcm = apply_speed_stretch(&raw_pcm, speed, sample_rate)?;
        let audio_secs = pcm.len() as f32 / sample_rate.get() as f32;
        tracing::info!(
            audio_secs = format_args!("{audio_secs:.2}"),
            elapsed_ms = t0.elapsed().as_millis(),
            voice = %voice_key,
            "Synthesized TTS audio"
        );
        let wav = encode_pcm_f32_to_wav(&pcm, sample_rate)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(wav))
    }

    /// Streams synthesized Pocket TTS audio chunks for `text` to `on_event`.
    ///
    /// # Errors
    ///
    /// Returns an error if TTS is disabled, `text` is empty after normalization, the state mutex is poisoned,
    /// loading or synthesis fails, or `on_event` returns an error.
    pub fn speak_stream(
        &self,
        text: &str,
        ctx: &SpeakContext<'_>,
        mut on_event: impl FnMut(TtsStreamEvent) -> Result<(), TtsError> + Send,
    ) -> Result<(), TtsError> {
        let SpeakContext {
            cfg,
            active_skin,
            skin_default_voice,
            voice_params,
            custom_voices,
        } = *ctx;
        if !cfg.enabled {
            return Err(TtsError::Disabled);
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err(TtsError::EmptyInput);
        }

        let normalized = normalize_tts_text(clean);
        if normalized.is_empty() {
            return Err(TtsError::EmptyInput);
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
            .map_err(|_| TtsError::LockPoisoned("TTS state lock poisoned".to_string()))?;
        ensure_loaded(&mut guard, cfg, voice_params)?;

        let loaded = guard
            .as_mut()
            .ok_or_else(|| TtsError::Backend("TTS engine failed to remain loaded".to_string()))?;

        let (voice_key, voice_prompt) =
            resolve_voice_prompt(cfg, active_skin, skin_default_voice, &custom);

        let gen_params = generation_params_for(cfg, voice_params);
        let speed = effective_speed(cfg, voice_params);
        let t0 = std::time::Instant::now();
        let mut seq = 0usize;
        let mut total_samples = 0usize;
        let mut first_chunk_ms: Option<u128> = None;

        let synth_res = loaded.backend.synthesize_stream(
            &voice_key,
            &voice_prompt,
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
                let stretched = apply_speed_stretch(chunk_pcm, speed, sample_rate)?;
                total_samples += stretched.len();
                let wav = encode_pcm_f32_to_wav(&stretched, sample_rate)?;
                let wav_base64 = base64::engine::general_purpose::STANDARD.encode(wav);
                on_event(TtsStreamEvent::Chunk {
                    seq,
                    sample_rate: sample_rate.get(),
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

        let sample_rate = loaded.backend.sample_rate();
        let total_audio_secs = total_samples as f32 / sample_rate.get() as f32;
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        tracing::info!(
            audio_secs = format_args!("{total_audio_secs:.2}"),
            chunks = seq,
            elapsed_ms,
            ttfa_ms = first_chunk_ms.unwrap_or_else(|| u128::from(elapsed_ms)),
            cancelled,
            voice = %voice_key,
            "Streamed TTS audio"
        );

        on_event(TtsStreamEvent::Done {
            total_chunks: seq,
            total_audio_secs,
            elapsed_ms,
            cancelled,
        })
    }
}

fn active_model_metadata(model: &str) -> (&'static str, bool, f32, f32) {
    if let Ok((cfg, _)) = PocketConfig::load(Some(model.trim()), None) {
        let (flow_name, supports_steps) = match cfg.flow_type() {
            FlowType::Drifting => ("drifting", false),
            FlowType::Pointwise => ("pointwise", false),
            FlowType::Lsd => ("lsd", true),
            FlowType::FlowMatching => ("flow_matching", true),
        };
        return (
            flow_name,
            supports_steps,
            cfg.default_temperature,
            cfg.default_eos_threshold,
        );
    }
    ("drifting", false, 0.3, -1.0)
}

fn effective_speed(cfg: &TtsConfig, voice_params: Option<&SkinVoiceParams>) -> f32 {
    let raw = cfg
        .speed
        .or_else(|| voice_params.and_then(|p| p.speed))
        .unwrap_or(1.0);
    if raw.is_finite() {
        raw.clamp(0.5, 2.0)
    } else {
        1.0
    }
}

fn build_status(
    cfg: &TtsConfig,
    active_skin: &str,
    skin_default_voice: Option<&str>,
    voice_params: Option<&SkinVoiceParams>,
    voices: Vec<TtsVoiceOption>,
    loaded: bool,
    error: Option<String>,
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
    let (flow_type, supports_decode_steps, default_temperature, default_eos_threshold) =
        active_model_metadata(&cfg.model);
    let overrides = TtsParamOverrides {
        speed: cfg.speed.is_some(),
        temperature: cfg.temperature.is_some(),
        sampler_decode_steps: cfg.sampler_decode_steps.is_some(),
        noise_clamp: cfg.noise_clamp.is_some(),
        eos_threshold: cfg.eos_threshold.is_some(),
    };
    TtsStatus {
        enabled: cfg.enabled,
        auto_speak: cfg.auto_speak,
        loaded,
        model: cfg.model.clone(),
        quant: cfg.quant.clone(),
        flow_type: flow_type.to_string(),
        supports_decode_steps,
        default_temperature,
        default_eos_threshold,
        active_skin: active_skin.to_string(),
        skin_default_voice: skin_default,
        voice: override_voice,
        effective_voice,
        speed: effective_speed(cfg, voice_params),
        temperature: cfg
            .temperature
            .or_else(|| voice_params.and_then(|p| p.temperature)),
        sampler_decode_steps: cfg
            .sampler_decode_steps
            .or_else(|| voice_params.and_then(|p| p.sampler_decode_steps)),
        noise_clamp: cfg
            .noise_clamp
            .or_else(|| voice_params.and_then(|p| p.noise_clamp)),
        eos_threshold: cfg
            .eos_threshold
            .or_else(|| voice_params.and_then(|p| p.eos_threshold)),
        overrides,
        voices,
        error,
    }
}

fn generation_params_for(
    cfg: &TtsConfig,
    voice_params: Option<&SkinVoiceParams>,
) -> GenerationParams {
    GenerationParams {
        temperature: cfg
            .temperature
            .or_else(|| voice_params.and_then(|p| p.temperature)),
        noise_clamp: cfg
            .noise_clamp
            .or_else(|| voice_params.and_then(|p| p.noise_clamp)),
        eos_threshold: cfg
            .eos_threshold
            .or_else(|| voice_params.and_then(|p| p.eos_threshold)),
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

fn use_q8_quant(raw: &str) -> Result<bool, TtsError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "q8" | "q8_0" | "int8" => Ok(true),
        "f32" | "float32" => Ok(false),
        other => Err(TtsError::Config(format!(
            "Unsupported tts.quant '{other}' for Pocket TTS v4.0 (expected 'q8_0' or 'f32')"
        ))),
    }
}

fn ensure_loaded(
    slot: &mut Option<LoadedTts>,
    cfg: &TtsConfig,
    voice_params: Option<&SkinVoiceParams>,
) -> Result<(), TtsError> {
    let key = cache_key_for(cfg, voice_params);
    if slot.as_ref().is_some_and(|l| l.cache_key == key) {
        return Ok(());
    }

    let model = key.model.as_str();
    if model.is_empty() {
        return Err(TtsError::Config("tts.model must not be empty".to_string()));
    }
    if model.starts_with("hf://gradium/phonon") {
        return Err(TtsError::Config(format!(
            "Legacy Phonon model '{model}' is no longer supported; set tts.model to 'english_18m_refl_2026-10' in config.default.json"
        )));
    }
    let quantize = use_q8_quant(&key.quant)?;

    let (config, origin) = PocketConfig::load(Some(model), None).map_err(|e| {
        TtsError::Backend(format!("Failed to load Pocket TTS config '{model}': {e:#}"))
    })?;
    let mut opts = LoadOptions::default();
    if let Some(steps) = key.sampler_decode_steps {
        opts.sampler_decode_steps = steps;
    }

    let backend = if quantize {
        let m = TtsModel::<xn::quantized::Q80F32>::load(config, origin, &opts).map_err(|e| {
            TtsError::Backend(format!(
                "Failed to load Pocket TTS model '{model}' (q8_0): {e:#}"
            ))
        })?;
        PocketBackend::Q8(m, HashMap::new())
    } else {
        let m = TtsModel::<xn::Unquantized<f32, xn::CpuDevice>>::load(config, origin, &opts)
            .map_err(|e| {
                TtsError::Backend(format!(
                    "Failed to load Pocket TTS model '{model}' (f32): {e:#}"
                ))
            })?;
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

/// Speech-optimized WSOLA (Waveform Similarity Overlap-Add) time-stretching.
/// Preserves pitch without STFT phase-vocoder hollowness or echo artifacts.
fn apply_speed_stretch(
    pcm: &[f32],
    speed: f32,
    sample_rate: SampleRateHz,
) -> Result<Vec<f32>, TtsError> {
    let rate = if speed.is_finite() {
        f64::from(speed.clamp(0.5, 2.0))
    } else {
        1.0
    };
    let sr = sample_rate.get() as usize;
    // ~24ms frame (even for exact 50% overlap), ~12ms output hop, +/-6ms search tolerance
    let mut frame_len = (sr * 24 / 1000).max(256);
    if !frame_len.is_multiple_of(2) {
        frame_len += 1;
    }
    let hop_out = frame_len / 2;
    let tolerance = (sr * 6 / 1000).max(48);

    if (rate - 1.0).abs() < 0.01 || pcm.len() < frame_len * 2 {
        return Ok(pcm.to_vec());
    }

    // Periodic Hann window for exact 50% overlap-add unity gain
    let window: Vec<f32> = (0..frame_len)
        .map(|i| {
            let phase = 2.0 * std::f32::consts::PI * (i as f32) / (frame_len as f32);
            0.5 * (1.0 - phase.cos())
        })
        .collect();

    let expected_len = ((pcm.len() as f64) / rate).round() as usize + frame_len;
    let mut out = vec![0.0f32; expected_len];
    let mut norm = vec![0.0f32; expected_len];

    // Seed first frame directly at input offset 0
    for i in 0..frame_len {
        out[i] = pcm[i].mul_add(window[i], out[i]);
        norm[i] += window[i];
    }

    let mut out_pos = hop_out;
    let mut in_pos_f = (hop_out as f64) * rate;
    let max_in_start = pcm.len() - frame_len;

    while out_pos + frame_len <= expected_len {
        let nominal_in = in_pos_f.round() as isize;
        if nominal_in as usize >= max_in_start {
            break;
        }

        let search_lo = (nominal_in - tolerance as isize).max(0) as usize;
        let search_hi = ((nominal_in + tolerance as isize) as usize).min(max_in_start);

        // Find input offset whose first `hop_out` samples best correlate with
        // the already-synthesized overlap region `out[out_pos .. out_pos + hop_out]`.
        let mut best_in = (nominal_in.max(0) as usize).min(max_in_start);
        let mut best_score = f32::NEG_INFINITY;
        for cand in search_lo..=search_hi {
            let mut dot = 0.0f32;
            let mut energy_in = 1e-9f32;
            let mut i = 0;
            // Stride 2 for fast O(tolerance * hop_out / 2) search
            while i < hop_out {
                let target = out[out_pos + i];
                let sample = pcm[cand + i];
                dot = target.mul_add(sample, dot);
                energy_in = sample.mul_add(sample, energy_in);
                i += 2;
            }
            let score = dot / energy_in.sqrt();
            if score > best_score {
                best_score = score;
                best_in = cand;
            }
        }

        for i in 0..frame_len {
            out[out_pos + i] = pcm[best_in + i].mul_add(window[i], out[out_pos + i]);
            norm[out_pos + i] += window[i];
        }

        out_pos += hop_out;
        in_pos_f = (hop_out as f64).mul_add(rate, in_pos_f);
    }

    let final_len = out_pos.min(out.len());
    let result = out[..final_len]
        .iter()
        .zip(&norm[..final_len])
        .map(|(&s, &w)| {
            if w > 1e-4 {
                (s / w).clamp(-1.0, 1.0)
            } else {
                s.clamp(-1.0, 1.0)
            }
        })
        .collect();
    Ok(result)
}

/// Encodes mono `f32` PCM samples at `sample_rate` Hz into a 16-bit PCM WAV byte buffer.
///
/// # Errors
///
/// Currently infallible; returns `Result` for symmetry with the audio encoding pipeline.
pub fn encode_pcm_f32_to_wav(
    samples: &[f32],
    sample_rate: SampleRateHz,
) -> Result<Vec<u8>, TtsError> {
    let sr = sample_rate.get();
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
    wav.extend_from_slice(&sr.to_le_bytes());
    wav.extend_from_slice(&(sr * 2).to_le_bytes());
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
    fn wsola_speed_stretch_preserves_bounds_and_scales_duration() {
        let sr = SampleRateHz::new_clamped(24_000);
        // 0.5s of 220 Hz sine wave
        let pcm: Vec<f32> = (0..12_000)
            .map(|i| {
                (2.0 * std::f32::consts::PI * 220.0 * (i as f32) / (sr.get() as f32)).sin() * 0.5
            })
            .collect();
        let unity = apply_speed_stretch(&pcm, 1.0, sr).unwrap();
        assert_eq!(unity.len(), pcm.len());

        let fast = apply_speed_stretch(&pcm, 1.5, sr).unwrap();
        assert!(fast.len() < pcm.len());
        assert!(fast
            .iter()
            .all(|v| v.is_finite() && *v >= -1.0 && *v <= 1.0));

        let slow = apply_speed_stretch(&pcm, 0.75, sr).unwrap();
        assert!(slow.len() > pcm.len());
        assert!(slow
            .iter()
            .all(|v| v.is_finite() && *v >= -1.0 && *v <= 1.0));
    }

    #[test]
    fn encode_pcm_f32_to_wav_produces_valid_header() {
        let samples = vec![0.0f32, 0.5, -0.5, 1.0, -1.0];
        let wav = encode_pcm_f32_to_wav(&samples, SampleRateHz::new_clamped(24_000))
            .expect("wav encode should succeed");
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            24_000
        );
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 10);
    }

    #[test]
    fn tts_disabled_fails_loudly() {
        let sup = TtsSupervisor::new();
        let cfg = TtsConfig::default();
        let err = sup
            .speak_wav_base64("Hello world", &cfg, "cybernetic", None, None, &[])
            .expect_err("disabled TTS must fail loudly");
        assert!(err.to_string().contains("disabled"));
    }

    #[test]
    fn cache_key_tracks_voice_params() {
        let mut cfg = TtsConfig::default();
        let k_none = cache_key_for(&cfg, None);
        let params = SkinVoiceParams {
            speed: Some(1.1),
            temperature: Some(0.25),
            sampler_decode_steps: Some(4),
            noise_clamp: Some(1.0),
            eos_threshold: Some(-5.5),
            frames_after_eos: Some(6),
        };
        let k_set = cache_key_for(&cfg, Some(&params));

        let mut params_diff_skin = params;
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
        let mut cfg = TtsConfig::default();
        assert_eq!(
            cfg.resolve_voice("cybernetic", Some("SkinVoice")),
            "SkinVoice"
        );
        assert_eq!(cfg.resolve_voice("cybernetic", None), "");

        cfg.skin_voices
            .insert("cybernetic".to_string(), "OverrideVoice".to_string());
        assert_eq!(
            cfg.resolve_voice("cybernetic", Some("SkinVoice")),
            "OverrideVoice"
        );
        assert_eq!(cfg.resolve_voice("kitty", Some("KittyVoice")), "KittyVoice");
    }

    #[test]
    fn model_metadata_and_speed_override_precedence() {
        let (flow, supports_steps, def_temp, def_eos) =
            active_model_metadata("english_18m_refl_2026-10");
        assert_eq!(flow, "drifting");
        assert!(!supports_steps);
        assert!((def_temp - 0.3).abs() < 1e-6);
        assert!((def_eos - (-1.0)).abs() < 1e-6);

        let (flow_lsd, supports_lsd, _, _) = active_model_metadata("english");
        assert_eq!(flow_lsd, "lsd");
        assert!(supports_lsd);

        let mut cfg = TtsConfig::default();
        let skin_params = SkinVoiceParams {
            speed: Some(1.15),
            ..Default::default()
        };
        assert!((effective_speed(&cfg, None) - 1.0).abs() < 1e-6);
        assert!((effective_speed(&cfg, Some(&skin_params)) - 1.15).abs() < 1e-6);

        cfg.speed = Some(0.85);
        assert!((effective_speed(&cfg, Some(&skin_params)) - 0.85).abs() < 1e-6);
    }
}
