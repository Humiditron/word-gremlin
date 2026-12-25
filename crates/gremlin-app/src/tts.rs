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

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde::{Deserialize, Serialize};

use crate::config::{TtsConfig, resolve_data_dir};
use crate::expressive_tts::manifest::VoiceManifest;
use crate::expressive_tts::tags::strip_spoken_markdown;
use crate::expressive_tts::{
    DEFAULT_MIX_GAIN, HybridMode, HybridRuntimeConfig, LoadedExpressiveVoice, MasterProfile,
    PromptCache, SkinFxConfig, SteerMode, apply_post_synth_fx, load_tts_only, strip_emotion_tags,
    synth_tagged_streaming,
};
use crate::pocket_tts::{
    FlowType, GenerationParams, LoadOptions, MAX_TOKEN_PER_CHUNK, POCKET_CONFIGS, PocketConfig,
    TtsModel, VoiceState, WeightQuant, get_default_voice_for_language, predefined_voice_names,
};
use crate::skins::{ExpressiveVoicePackBytes, SkinVoiceParams};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsVoiceOption {
    pub name: String,
    #[serde(default)]
    pub label: String,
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
    pub expressive_supported: bool,
    pub expressive_enabled: bool,
    pub expressive_model: Option<String>,
    pub expressive_steer_mode: Option<String>,
    pub expressive_hybrid_mode: Option<String>,
    pub dsp_profile: String,
    pub loaded: bool,
    pub loading: bool,
    pub model: String,
    pub quant: String,
    pub quantize_mimi: bool,
    pub randomize_seed: bool,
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
        if hz < 8_000 { None } else { Some(Self(hz)) }
    }

    /// Creates a [`SampleRateHz`] clamped to at least `8_000` Hz.
    #[must_use]
    pub const fn new_clamped(hz: u32) -> Self {
        if hz < 8_000 { Self(8_000) } else { Self(hz) }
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
    Q4(
        TtsModel<xn::quantized::Q40F32>,
        HashMap<String, VoiceState<xn::quantized::Q40F32>>,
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
            Self::Q4(m, _) => SampleRateHz::new_clamped(m.sample_rate() as u32),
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

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal backend dispatch forwards voice, text, params, stop flag, and chunk callback"
    )]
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
            Self::Q8(model, cache) => run_pocket_stream(
                model,
                cache,
                voice_key,
                voice_prompt,
                text,
                params,
                stop,
                on_chunk,
            ),
            Self::Q4(model, cache) => run_pocket_stream(
                model,
                cache,
                voice_key,
                voice_prompt,
                text,
                params,
                stop,
                on_chunk,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TtsCacheKey {
    model: String,
    quant: String,
    sampler_decode_steps: Option<usize>,
}

enum ExpressiveModelBackend {
    Q80 {
        model: ptts::tts_model::TTSModel<xn::quantized::Q80F32>,
        cache: PromptCache<xn::quantized::Q80F32>,
    },
    Q40 {
        model: ptts::tts_model::TTSModel<xn::quantized::Q40F32>,
        cache: PromptCache<xn::quantized::Q40F32>,
    },
}

struct LoadedExpressive {
    skin_id: String,
    model_label: String,
    quant: String,
    quantize_mimi: bool,
    voice: LoadedExpressiveVoice,
    backend: ExpressiveModelBackend,
}

enum LoadedBackend {
    Normal {
        cache_key: TtsCacheKey,
        backend: Box<PocketBackend>,
    },
    Expressive(Box<LoadedExpressive>),
}

pub struct TtsSupervisor {
    state: Mutex<Option<LoadedBackend>>,
    active_stop: Mutex<Option<Arc<AtomicBool>>>,
    is_loading: AtomicBool,
    last_loaded: AtomicBool,
    fx_utterance_counter: AtomicU64,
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
        collect_global_safetensors_voices(&global_dir, &mut seen, &mut merged);
    }

    merged.sort_by_key(|a| a.0.to_ascii_lowercase());
    merged
}

fn build_voice_options(
    extra_options: &[TtsVoiceOption],
    custom: &[(String, CustomVoiceSource)],
) -> Vec<TtsVoiceOption> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for opt in extra_options {
        if seen.insert(opt.name.to_ascii_lowercase()) {
            out.push(opt.clone());
        }
    }

    for (name, _) in custom {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(TtsVoiceOption {
                name: name.clone(),
                label: String::new(),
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
                label: String::new(),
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
    pub expressive_pack: Option<&'a ExpressiveVoicePackBytes>,
}

#[derive(Debug, Clone, Default)]
pub struct ExpressiveStatusMeta {
    pub supported: bool,
    pub model: Option<String>,
    pub steer_mode: Option<String>,
    pub hybrid_mode: Option<String>,
}

impl ExpressiveStatusMeta {
    /// Extracts lightweight status metadata from an optional bundled expressive voice pack.
    #[must_use]
    pub fn from_pack(pack: Option<&ExpressiveVoicePackBytes>) -> Self {
        let Some(p) = pack else {
            return Self::default();
        };
        if let Ok(vm) = VoiceManifest::from_json_bytes(&p.manifest_json) {
            Self {
                supported: true,
                model: Some(vm.tts_model.label),
                steer_mode: Some(vm.inference.steer_mode),
                hybrid_mode: Some(vm.inference.hybrid_mode),
            }
        } else {
            Self {
                supported: true,
                model: None,
                steer_mode: None,
                hybrid_mode: None,
            }
        }
    }
}

impl TtsSupervisor {
    /// Creates an unloaded [`TtsSupervisor`] with no active synthesis cancellation flag.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(None),
            active_stop: Mutex::new(None),
            is_loading: AtomicBool::new(false),
            last_loaded: AtomicBool::new(false),
            fx_utterance_counter: AtomicU64::new(0),
        }
    }

    /// Signals any in-flight streaming TTS synthesis to stop.
    pub fn stop_active(&self) {
        if let Ok(guard) = self.active_stop.lock()
            && let Some(flag) = guard.as_ref()
        {
            flag.store(true, Ordering::Relaxed);
        }
    }

    /// Returns the current Pocket TTS readiness, active voice, and available voice options.
    #[expect(
        clippy::too_many_arguments,
        reason = "aggregates config, skin defaults, discovered voices, and expressive metadata"
    )]
    #[must_use]
    pub fn status(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, CustomVoiceSource)],
        extra_voice_options: &[TtsVoiceOption],
        expressive_pack: Option<&ExpressiveVoicePackBytes>,
    ) -> TtsStatus {
        let custom = discover_custom_voices(custom_voices);
        let voices = build_voice_options(extra_voice_options, &custom);
        let exp_meta = ExpressiveStatusMeta::from_pack(expressive_pack);
        let has_expressive_pack = exp_meta.supported;

        let loading = self.is_loading.load(Ordering::Acquire);
        let loaded = match self.state.try_lock() {
            Ok(guard) => {
                let is_loaded = match guard.as_ref() {
                    Some(LoadedBackend::Expressive(exp)) if has_expressive_pack => expressive_pack
                        .is_some_and(|p| {
                            exp.skin_id == p.skin_id
                                && exp.quant == normalize_expressive_quant(&cfg.quant)
                                && exp.quantize_mimi == cfg.quantize_mimi
                        }),
                    Some(LoadedBackend::Normal { cache_key, .. }) if !has_expressive_pack => {
                        *cache_key == cache_key_for(cfg, voice_params)
                    }
                    _ => false,
                };
                self.last_loaded.store(is_loaded, Ordering::Release);
                is_loaded
            }
            // Never block UI settings IPC (`save_tts_settings` / `get_tts_status`) while
            // background `warmup()` or synthesis holds the heavy TTS model mutex.
            // Preserve the last known loaded snapshot instead of reporting `false`.
            Err(std::sync::TryLockError::WouldBlock) => self.last_loaded.load(Ordering::Acquire),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return build_status(
                    cfg,
                    active_skin,
                    skin_default_voice,
                    voice_params,
                    voices,
                    exp_meta,
                    false,
                    loading,
                    Some("TTS state lock poisoned".to_string()),
                );
            }
        };
        build_status(
            cfg,
            active_skin,
            skin_default_voice,
            voice_params,
            voices,
            exp_meta,
            loaded,
            loading,
            None,
        )
    }

    /// Ensures the active backend (Normal Pocket TTS or Expressive voice pack) is loaded.
    ///
    /// # Errors
    ///
    /// Returns an error if the TTS state mutex is poisoned or loading the backend fails.
    #[expect(
        clippy::too_many_arguments,
        reason = "aggregates config, skin defaults, discovered voices, and expressive metadata"
    )]
    pub fn warmup(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, CustomVoiceSource)],
        extra_voice_options: &[TtsVoiceOption],
        expressive_pack: Option<&ExpressiveVoicePackBytes>,
    ) -> Result<TtsStatus, TtsError> {
        struct LoadingGuard<'a>(&'a AtomicBool);
        impl Drop for LoadingGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        // Single-flight guard: if another warmup is already in progress, return current loading status immediately.
        if self
            .is_loading
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Ok(self.status(
                cfg,
                active_skin,
                skin_default_voice,
                voice_params,
                custom_voices,
                extra_voice_options,
                expressive_pack,
            ));
        }
        let _loading_guard = LoadingGuard(&self.is_loading);

        let custom = discover_custom_voices(custom_voices);
        let exp_meta = ExpressiveStatusMeta::from_pack(expressive_pack);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| TtsError::LockPoisoned("TTS state lock poisoned".to_string()))?;
        if let Some(pack) = expressive_pack {
            ensure_expressive_loaded(&mut guard, pack, &cfg.quant, cfg.quantize_mimi)?;
        } else {
            ensure_loaded(&mut guard, cfg, voice_params)?;
        }
        let voices = build_voice_options(extra_voice_options, &custom);
        Ok(build_status(
            cfg,
            active_skin,
            skin_default_voice,
            voice_params,
            voices,
            exp_meta,
            true,
            false,
            None,
        ))
    }

    /// Synthesizes `text` to PCM audio, applies Audio FX DSP + speed stretching, and returns base64 WAV.
    ///
    /// # Errors
    ///
    /// Returns an error if TTS is disabled, `text` is empty, the mutex is poisoned,
    /// loading or synthesis fails, or WAV encoding fails.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors active skin voice context without extra wrapper allocation"
    )]
    pub fn speak_wav_base64(
        &self,
        text: &str,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        voice_params: Option<&SkinVoiceParams>,
        custom_voices: &[(String, CustomVoiceSource)],
        expressive_pack: Option<&ExpressiveVoicePackBytes>,
    ) -> Result<String, TtsError> {
        if !cfg.enabled {
            return Err(TtsError::Disabled);
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err(TtsError::EmptyInput);
        }

        let master_profile = MasterProfile::from_name(&cfg.dsp_profile)
            .map_err(|e| TtsError::Config(format!("{e:#}")))?;
        let skin_fx = voice_params.and_then(SkinVoiceParams::skin_fx_config);
        let utterance_turn = self.fx_utterance_counter.fetch_add(1, Ordering::Relaxed);
        let speed = effective_speed(cfg, voice_params);

        let mut guard = self
            .state
            .lock()
            .map_err(|_| TtsError::LockPoisoned("TTS state lock poisoned".to_string()))?;

        if let Some(pack) = expressive_pack {
            ensure_expressive_loaded(&mut guard, pack, &cfg.quant, cfg.quantize_mimi)?;
            let Some(LoadedBackend::Expressive(exp)) = guard.as_mut() else {
                return Err(TtsError::Backend(
                    "Expressive TTS engine failed to remain loaded".to_string(),
                ));
            };
            let stop = AtomicBool::new(false);
            let sr = SampleRateHz::new_clamped(24_000);
            let mut pcm = Vec::new();
            let mut collect_seg = |seg_pcm: Vec<f32>, pause_ms: usize| {
                push_pcm_with_pause(&mut pcm, &seg_pcm, pause_ms, sr);
                Ok(())
            };
            if cfg.expressive_enabled {
                synth_expressive_into(
                    exp,
                    clean,
                    master_profile,
                    skin_fx,
                    utterance_turn,
                    cfg.temperature,
                    cfg.randomize_seed,
                    &stop,
                    &mut collect_seg,
                )?;
            } else {
                synth_expressive_neutral_into(
                    exp,
                    clean,
                    master_profile,
                    skin_fx,
                    utterance_turn,
                    cfg.temperature,
                    cfg.randomize_seed,
                    &stop,
                    &mut collect_seg,
                )?;
            }
            let stretched = apply_speed_stretch(&pcm, speed, sr)?;
            let wav = encode_pcm_f32_to_wav(&stretched, sr)?;
            return Ok(base64::engine::general_purpose::STANDARD.encode(wav));
        }

        let stripped = strip_emotion_tags(clean);
        let normalized = normalize_tts_text(&stripped);
        if normalized.is_empty() {
            return Err(TtsError::EmptyInput);
        }

        let custom = discover_custom_voices(custom_voices);
        ensure_loaded(&mut guard, cfg, voice_params)?;

        let Some(LoadedBackend::Normal { backend, .. }) = guard.as_mut() else {
            return Err(TtsError::Backend(
                "TTS engine failed to remain loaded".to_string(),
            ));
        };

        let (voice_key, voice_prompt) =
            resolve_voice_prompt(cfg, active_skin, skin_default_voice, &custom);

        let gen_params = generation_params_for(cfg, voice_params);
        let t0 = std::time::Instant::now();
        let raw_pcm = backend.synthesize(&voice_key, &voice_prompt, &normalized, &gen_params)?;
        let sample_rate = backend.sample_rate();
        let mastered = apply_post_synth_fx(
            &raw_pcm,
            sample_rate.get(),
            master_profile,
            skin_fx,
            utterance_turn,
        )
        .map_err(|e| TtsError::Backend(format!("Audio FX DSP failed: {e:#}")))?;
        let pcm = apply_speed_stretch(&mastered, speed, sample_rate)?;
        let audio_secs = pcm.len() as f32 / sample_rate.get() as f32;
        tracing::info!(
            audio_secs = format_args!("{audio_secs:.2}"),
            elapsed_ms = t0.elapsed().as_millis(),
            voice = %voice_key,
            dsp = %master_profile.as_str(),
            "Synthesized TTS audio"
        );
        let wav = encode_pcm_f32_to_wav(&pcm, sample_rate)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(wav))
    }

    /// Streams synthesized audio chunks for `text` to `on_event`.
    ///
    /// # Errors
    ///
    /// Returns an error if TTS is disabled, `text` is empty, the state mutex is poisoned,
    /// loading or synthesis fails, or `on_event` returns an error.
    pub fn speak_stream(
        &self,
        text: &str,
        ctx: &SpeakContext<'_>,
        mut on_event: impl FnMut(TtsStreamEvent) -> Result<(), TtsError> + Send,
    ) -> Result<(), TtsError> {
        if !ctx.cfg.enabled {
            return Err(TtsError::Disabled);
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err(TtsError::EmptyInput);
        }

        let master_profile = MasterProfile::from_name(&ctx.cfg.dsp_profile)
            .map_err(|e| TtsError::Config(format!("{e:#}")))?;
        let skin_fx = ctx.voice_params.and_then(SkinVoiceParams::skin_fx_config);
        let utterance_turn = self.fx_utterance_counter.fetch_add(1, Ordering::Relaxed);
        let speed = effective_speed(ctx.cfg, ctx.voice_params);

        self.stop_active();
        let stop = Arc::new(AtomicBool::new(false));
        if let Ok(mut active) = self.active_stop.lock() {
            *active = Some(Arc::clone(&stop));
        }

        let mut guard = self
            .state
            .lock()
            .map_err(|_| TtsError::LockPoisoned("TTS state lock poisoned".to_string()))?;

        let stream_cfg = StreamRunParams {
            clean,
            master_profile,
            skin_fx,
            utterance_turn,
            speed,
            stop: &stop,
            active_stop: &self.active_stop,
        };

        if let Some(pack) = ctx.expressive_pack {
            return speak_stream_expressive(&mut guard, pack, ctx, &stream_cfg, &mut on_event);
        }
        speak_stream_normal(&mut guard, ctx, &stream_cfg, &mut on_event)
    }
}

struct StreamRunParams<'a> {
    clean: &'a str,
    master_profile: MasterProfile,
    skin_fx: Option<SkinFxConfig>,
    utterance_turn: u64,
    speed: f32,
    stop: &'a Arc<AtomicBool>,
    active_stop: &'a Mutex<Option<Arc<AtomicBool>>>,
}

fn speak_stream_expressive(
    guard: &mut Option<LoadedBackend>,
    pack: &ExpressiveVoicePackBytes,
    ctx: &SpeakContext<'_>,
    params: &StreamRunParams<'_>,
    on_event: &mut (impl FnMut(TtsStreamEvent) -> Result<(), TtsError> + Send),
) -> Result<(), TtsError> {
    ensure_expressive_loaded(guard, pack, &ctx.cfg.quant, ctx.cfg.quantize_mimi)?;
    let Some(LoadedBackend::Expressive(exp)) = guard.as_mut() else {
        return Err(TtsError::Backend(
            "Expressive TTS engine failed to remain loaded".to_string(),
        ));
    };

    let t0 = std::time::Instant::now();
    let sr = SampleRateHz::new_clamped(24_000);
    let mut seq = 0usize;
    let mut total_samples = 0usize;
    let mut first_chunk_ms: Option<u128> = None;

    let mut emit = |seg_pcm: Vec<f32>, pause_ms: usize| -> Result<(), TtsError> {
        emit_expressive_chunk(
            seg_pcm,
            pause_ms,
            sr,
            params.speed,
            params.stop,
            t0,
            &mut first_chunk_ms,
            &mut total_samples,
            &mut seq,
            on_event,
        )
    };
    let synth_res = if ctx.cfg.expressive_enabled {
        synth_expressive_into(
            exp,
            params.clean,
            params.master_profile,
            params.skin_fx,
            params.utterance_turn,
            ctx.cfg.temperature,
            ctx.cfg.randomize_seed,
            params.stop,
            &mut emit,
        )
    } else {
        synth_expressive_neutral_into(
            exp,
            params.clean,
            params.master_profile,
            params.skin_fx,
            params.utterance_turn,
            ctx.cfg.temperature,
            ctx.cfg.randomize_seed,
            params.stop,
            &mut emit,
        )
    };
    let cancelled = params.stop.load(Ordering::Relaxed);
    clear_active_stop_if_matches(params.active_stop, params.stop);
    synth_res?;

    let total_audio_secs = total_samples as f32 / sr.get() as f32;
    let elapsed_ms = t0.elapsed().as_millis() as u64;
    tracing::info!(
        audio_secs = format_args!("{total_audio_secs:.2}"),
        chunks = seq,
        elapsed_ms,
        ttfa_ms = first_chunk_ms.unwrap_or_else(|| u128::from(elapsed_ms)),
        cancelled,
        mode = if ctx.cfg.expressive_enabled {
            "emotional"
        } else {
            "normal"
        },
        skin = %ctx.active_skin,
        dsp = %params.master_profile.as_str(),
        "Streamed expressive TTS audio"
    );
    on_event(TtsStreamEvent::Done {
        total_chunks: seq,
        total_audio_secs,
        elapsed_ms,
        cancelled,
    })
}

fn speak_stream_normal(
    guard: &mut Option<LoadedBackend>,
    ctx: &SpeakContext<'_>,
    params: &StreamRunParams<'_>,
    on_event: &mut (impl FnMut(TtsStreamEvent) -> Result<(), TtsError> + Send),
) -> Result<(), TtsError> {
    let stripped = strip_emotion_tags(params.clean);
    let normalized = normalize_tts_text(&stripped);
    if normalized.is_empty() {
        return Err(TtsError::EmptyInput);
    }

    let custom = discover_custom_voices(ctx.custom_voices);
    ensure_loaded(guard, ctx.cfg, ctx.voice_params)?;
    let Some(LoadedBackend::Normal { backend, .. }) = guard.as_mut() else {
        return Err(TtsError::Backend(
            "TTS engine failed to remain loaded".to_string(),
        ));
    };

    let (voice_key, voice_prompt) =
        resolve_voice_prompt(ctx.cfg, ctx.active_skin, ctx.skin_default_voice, &custom);
    let gen_params = generation_params_for(ctx.cfg, ctx.voice_params);

    let t0 = std::time::Instant::now();
    let mut seq = 0usize;
    let mut total_samples = 0usize;
    let mut first_chunk_ms: Option<u128> = None;

    let synth_res = backend.synthesize_stream(
        &voice_key,
        &voice_prompt,
        &normalized,
        &gen_params,
        params.stop,
        &mut |chunk_pcm, sample_rate| {
            if params.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if first_chunk_ms.is_none() {
                first_chunk_ms = Some(t0.elapsed().as_millis());
            }
            let mastered = apply_post_synth_fx(
                chunk_pcm,
                sample_rate.get(),
                params.master_profile,
                params.skin_fx,
                params.utterance_turn.wrapping_add(seq as u64),
            )
            .map_err(|e| TtsError::Backend(format!("Audio FX DSP failed: {e:#}")))?;
            let stretched = apply_speed_stretch(&mastered, params.speed, sample_rate)?;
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

    let cancelled = params.stop.load(Ordering::Relaxed);
    clear_active_stop_if_matches(params.active_stop, params.stop);
    synth_res?;

    let sample_rate = backend.sample_rate();
    let total_audio_secs = total_samples as f32 / sample_rate.get() as f32;
    let elapsed_ms = t0.elapsed().as_millis() as u64;
    tracing::info!(
        audio_secs = format_args!("{total_audio_secs:.2}"),
        chunks = seq,
        elapsed_ms,
        ttfa_ms = first_chunk_ms.unwrap_or_else(|| u128::from(elapsed_ms)),
        cancelled,
        voice = %voice_key,
        dsp = %params.master_profile.as_str(),
        "Streamed TTS audio"
    );

    on_event(TtsStreamEvent::Done {
        total_chunks: seq,
        total_audio_secs,
        elapsed_ms,
        cancelled,
    })
}

fn active_model_metadata(model: &str) -> (&'static str, bool, f32, f32) {
    let trimmed = model.trim();
    let parsed = POCKET_CONFIGS
        .iter()
        .find(|&&(name, _)| name == trimmed)
        .and_then(|&(_, yaml)| PocketConfig::parse(yaml).ok())
        .or_else(|| PocketConfig::load(Some(trimmed), None).ok().map(|(c, _)| c));
    if let Some(cfg) = parsed {
        let (flow_name, supports_steps) = match cfg.flow_type() {
            FlowType::Drifting => ("drifting", false),
            FlowType::Pointwise => ("pointwise", false),
            FlowType::Lsd => ("lsd", true),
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

#[expect(
    clippy::too_many_arguments,
    reason = "Shared Pocket TTS Q8/F32 streaming helper forwards voice, params, stop flag, and callback"
)]
fn run_pocket_stream<Q: xn::BackendQ<B = xn::CpuDevice>>(
    model: &TtsModel<Q>,
    cache: &mut HashMap<String, VoiceState<Q>>,
    voice_key: &str,
    voice_prompt: &VoicePrompt,
    text: &str,
    params: &GenerationParams,
    stop: &AtomicBool,
    on_chunk: PcmChunkHandler<'_>,
) -> Result<(), TtsError> {
    if !cache.contains_key(voice_key) {
        let state = match voice_prompt {
            VoicePrompt::AudioOrName(src) => model.get_state_for_audio_prompt(src, false),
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
    let voice_state = cache
        .get(voice_key)
        .ok_or_else(|| TtsError::Backend("Voice state missing after load".to_string()))?;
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
        .map_err(|e| TtsError::Backend(format!("Pocket TTS synthesis failed: {e:#}")))
}

fn collect_global_safetensors_voices(
    global_dir: &Path,
    seen: &mut HashSet<String>,
    merged: &mut Vec<(String, CustomVoiceSource)>,
) {
    let Ok(entries) = fs::read_dir(global_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let is_st = p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"));
        if !is_st {
            continue;
        }
        let Some(clean) = p.file_stem().and_then(|s| s.to_str()).map(str::trim) else {
            continue;
        };
        if !clean.is_empty() && seen.insert(clean.to_ascii_lowercase()) {
            merged.push((clean.to_string(), CustomVoiceSource::File(p)));
        }
    }
}

fn push_pcm_with_pause(pcm: &mut Vec<f32>, seg_pcm: &[f32], pause_ms: usize, sr: SampleRateHz) {
    pcm.extend_from_slice(seg_pcm);
    if pause_ms > 0 {
        let pad = (sr.get() as usize * pause_ms) / 1000;
        pcm.extend(std::iter::repeat_n(0.0f32, pad));
    }
}

fn clear_active_stop_if_matches(slot: &Mutex<Option<Arc<AtomicBool>>>, stop: &Arc<AtomicBool>) {
    let Ok(mut active) = slot.lock() else {
        return;
    };
    if active.as_ref().is_some_and(|a| Arc::ptr_eq(a, stop)) {
        *active = None;
    }
}

fn pad_segment_pause(seg_pcm: &mut Vec<f32>, pause_ms: usize, sr: SampleRateHz) {
    if pause_ms > 0 {
        let pad = (sr.get() as usize * pause_ms) / 1000;
        seg_pcm.extend(std::iter::repeat_n(0.0f32, pad));
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Expressive chunk emitter updates streaming counters and invokes event callback"
)]
fn emit_expressive_chunk(
    mut seg_pcm: Vec<f32>,
    pause_ms: usize,
    sr: SampleRateHz,
    speed: f32,
    stop: &AtomicBool,
    t0: std::time::Instant,
    first_chunk_ms: &mut Option<u128>,
    total_samples: &mut usize,
    seq: &mut usize,
    on_event: &mut (dyn FnMut(TtsStreamEvent) -> Result<(), TtsError> + '_),
) -> Result<(), TtsError> {
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    first_chunk_ms.get_or_insert_with(|| t0.elapsed().as_millis());
    pad_segment_pause(&mut seg_pcm, pause_ms, sr);
    let stretched = apply_speed_stretch(&seg_pcm, speed, sr)?;
    *total_samples += stretched.len();
    let wav = encode_pcm_f32_to_wav(&stretched, sr)?;
    let wav_base64 = base64::engine::general_purpose::STANDARD.encode(wav);
    on_event(TtsStreamEvent::Chunk {
        seq: *seq,
        sample_rate: sr.get(),
        wav_base64,
    })?;
    *seq += 1;
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    reason = "status builder aggregates validated config, skin, and expressive metadata"
)]
fn build_status(
    cfg: &TtsConfig,
    active_skin: &str,
    skin_default_voice: Option<&str>,
    voice_params: Option<&SkinVoiceParams>,
    voices: Vec<TtsVoiceOption>,
    expressive_meta: ExpressiveStatusMeta,
    loaded: bool,
    loading: bool,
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
    let active_model = if expressive_meta.supported {
        expressive_meta
            .model
            .clone()
            .unwrap_or_else(|| cfg.model.clone())
    } else {
        cfg.model.clone()
    };
    TtsStatus {
        enabled: cfg.enabled,
        auto_speak: cfg.auto_speak,
        expressive_supported: expressive_meta.supported,
        expressive_enabled: cfg.expressive_enabled,
        expressive_model: expressive_meta.model,
        expressive_steer_mode: expressive_meta.steer_mode,
        expressive_hybrid_mode: expressive_meta.hybrid_mode,
        dsp_profile: cfg.dsp_profile.clone(),
        loaded,
        loading,
        model: active_model,
        quant: cfg.quant.clone(),
        quantize_mimi: cfg.quantize_mimi,
        randomize_seed: cfg.randomize_seed,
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

fn parse_normal_quant(raw: &str) -> Result<WeightQuant, TtsError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "q8" | "q8_0" | "int8" => Ok(WeightQuant::Q80),
        "q4" | "q4_0" | "int4" => Ok(WeightQuant::Q40),
        other => Err(TtsError::Config(format!(
            "Unsupported tts.quant '{other}' for Pocket TTS v4.0 (expected 'q8_0' or 'q4_0' GGUF)"
        ))),
    }
}

fn normalize_expressive_quant(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "q4" | "q4_0" | "int4" => "q4_0",
        _ => "q8_0",
    }
}

fn ensure_loaded(
    slot: &mut Option<LoadedBackend>,
    cfg: &TtsConfig,
    voice_params: Option<&SkinVoiceParams>,
) -> Result<(), TtsError> {
    let key = cache_key_for(cfg, voice_params);
    if matches!(slot.as_ref(), Some(LoadedBackend::Normal { cache_key, .. }) if *cache_key == key) {
        return Ok(());
    }
    // Unload any inactive backend (e.g. expressive 100M) before allocating the normal model.
    *slot = None;

    let model = key.model.as_str();
    if model.is_empty() {
        return Err(TtsError::Config("tts.model must not be empty".to_string()));
    }
    if model.starts_with("hf://gradium/phonon") {
        return Err(TtsError::Config(format!(
            "Legacy Phonon model '{model}' is no longer supported; set tts.model to 'english_18m_refl_2026-10' in config.default.json"
        )));
    }
    let quant = parse_normal_quant(&key.quant)?;

    let (config, origin) = PocketConfig::load(Some(model), None).map_err(|e| {
        TtsError::Backend(format!("Failed to load Pocket TTS config '{model}': {e:#}"))
    })?;
    let mut opts = LoadOptions::default();
    if let Some(steps) = key.sampler_decode_steps {
        opts.sampler_decode_steps = steps;
    }

    let backend = match quant {
        WeightQuant::Q80 => {
            let m =
                TtsModel::<xn::quantized::Q80F32>::load(config, origin, &opts).map_err(|e| {
                    TtsError::Backend(format!(
                        "Failed to load Pocket TTS model '{model}' (q8_0): {e:#}"
                    ))
                })?;
            PocketBackend::Q8(m, HashMap::new())
        }
        WeightQuant::Q40 => {
            let m =
                TtsModel::<xn::quantized::Q40F32>::load(config, origin, &opts).map_err(|e| {
                    TtsError::Backend(format!(
                        "Failed to load Pocket TTS model '{model}' (q4_0): {e:#}"
                    ))
                })?;
            PocketBackend::Q4(m, HashMap::new())
        }
    };

    *slot = Some(LoadedBackend::Normal {
        cache_key: key,
        backend: Box::new(backend),
    });
    Ok(())
}

fn prewarm_neutral_prompt(exp: &mut LoadedExpressive) -> Result<(), TtsError> {
    let t0 = std::time::Instant::now();
    let res = match &mut exp.backend {
        ExpressiveModelBackend::Q80 { model, cache } => cache
            .get_or_build(&exp.voice, model, (&[], 0.0, SteerMode::Bures))
            .map(|_| ()),
        ExpressiveModelBackend::Q40 { model, cache } => cache
            .get_or_build(&exp.voice, model, (&[], 0.0, SteerMode::Bures))
            .map(|_| ()),
    };
    res.map_err(|e| {
        TtsError::Backend(format!(
            "Failed to pre-warm neutral_mid KV state for '{}.wgs': {e:#}",
            exp.skin_id
        ))
    })?;
    tracing::info!(
        skin = %exp.skin_id,
        model = %exp.model_label,
        quant = %exp.quant,
        quantize_mimi = exp.quantize_mimi,
        elapsed_ms = t0.elapsed().as_millis(),
        "Pre-warmed expressive neutral_mid KV prompt"
    );
    Ok(())
}

fn ensure_expressive_loaded(
    slot: &mut Option<LoadedBackend>,
    pack: &ExpressiveVoicePackBytes,
    raw_quant: &str,
    quantize_mimi: bool,
) -> Result<(), TtsError> {
    let target_quant = normalize_expressive_quant(raw_quant);
    if let Some(LoadedBackend::Expressive(existing)) = slot.as_ref()
        && existing.skin_id == pack.skin_id
        && existing.quant == target_quant
        && existing.quantize_mimi == quantize_mimi
    {
        return Ok(());
    }

    let voice = LoadedExpressiveVoice::from_pack_bytes(pack).map_err(|e| {
        TtsError::Backend(format!(
            "Failed to load expressive voice pack '{}.wgs': {e:#}",
            pack.skin_id
        ))
    })?;
    let spec = voice
        .manifest
        .model_spec()
        .map_err(|e| TtsError::Config(format!("{e:#}")))?;

    if let Some(LoadedBackend::Expressive(existing)) = slot.as_mut()
        && existing.model_label == spec.label
        && existing.quant == target_quant
        && existing.quantize_mimi == quantize_mimi
    {
        existing.skin_id.clone_from(&pack.skin_id);
        existing.voice = voice;
        match &mut existing.backend {
            ExpressiveModelBackend::Q80 { cache, .. } => *cache = PromptCache::new(),
            ExpressiveModelBackend::Q40 { cache, .. } => *cache = PromptCache::new(),
        }
        prewarm_neutral_prompt(existing)?;
        return Ok(());
    }

    // Unload inactive normal/other model before allocating the pinned expressive model.
    *slot = None;
    let backend = if target_quant == "q4_0" {
        let mut model = load_tts_only::<xn::quantized::Q40F32>(&spec).map_err(|e| {
            TtsError::Backend(format!(
                "Failed to load expressive TTS model '{}' (q4_0) for '{}.wgs': {e:#}",
                spec.label, pack.skin_id
            ))
        })?;
        if quantize_mimi {
            model.quantize_mimi().map_err(|e| {
                TtsError::Backend(format!("Failed to quantize Mimi decoder to q8_0: {e:#}"))
            })?;
        }
        ExpressiveModelBackend::Q40 {
            model,
            cache: PromptCache::new(),
        }
    } else {
        let mut model = load_tts_only::<xn::quantized::Q80F32>(&spec).map_err(|e| {
            TtsError::Backend(format!(
                "Failed to load expressive TTS model '{}' (q8_0) for '{}.wgs': {e:#}",
                spec.label, pack.skin_id
            ))
        })?;
        if quantize_mimi {
            model.quantize_mimi().map_err(|e| {
                TtsError::Backend(format!("Failed to quantize Mimi decoder to q8_0: {e:#}"))
            })?;
        }
        ExpressiveModelBackend::Q80 {
            model,
            cache: PromptCache::new(),
        }
    };
    let mut loaded = Box::new(LoadedExpressive {
        skin_id: pack.skin_id.clone(),
        model_label: spec.label.to_string(),
        quant: target_quant.to_string(),
        quantize_mimi,
        voice,
        backend,
    });
    prewarm_neutral_prompt(&mut loaded)?;
    *slot = Some(LoadedBackend::Expressive(loaded));
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "explicit synthesis parameters avoid wrapper indirection"
)]
fn synth_expressive_neutral_into<F>(
    exp: &mut LoadedExpressive,
    raw_text: &str,
    master_profile: MasterProfile,
    skin_fx: Option<SkinFxConfig>,
    utterance_turn: u64,
    temp_override: Option<f32>,
    randomize_seed: bool,
    stop: &AtomicBool,
    mut on_segment: F,
) -> Result<(), TtsError>
where
    F: FnMut(Vec<f32>, usize) -> Result<(), TtsError> + Send,
{
    let plain = strip_emotion_tags(raw_text);
    let trimmed = plain.trim();
    if trimmed.is_empty() {
        return Err(TtsError::EmptyInput);
    }
    let inf = &exp.voice.manifest.inference;
    // Stay on the already-loaded skin model using the neutral anchor only
    // (no Head A steering, no Head B hidden-state hook).
    let hybrid_cfg = HybridRuntimeConfig::build(
        &exp.voice.model_profile,
        HybridMode::SeedOnly,
        0.0,
        inf.hook_layer,
    )
    .map_err(|e| TtsError::Config(format!("{e:#}")))?;
    let mut rng_cfg = inf
        .rng
        .to_rng_config()
        .map_err(|e| TtsError::Config(format!("{e:#}")))?;
    if randomize_seed {
        rng_cfg.seed = rand::random::<u64>();
    }

    let res = match &mut exp.backend {
        ExpressiveModelBackend::Q80 { model, cache } => synth_tagged_streaming(
            model,
            &exp.voice,
            cache,
            trimmed,
            0.0,
            SteerMode::Bures,
            hybrid_cfg,
            master_profile,
            skin_fx,
            utterance_turn,
            temp_override,
            rng_cfg,
            stop,
            |pcm, pause_ms| on_segment(pcm, pause_ms).map_err(anyhow::Error::msg),
        ),
        ExpressiveModelBackend::Q40 { model, cache } => synth_tagged_streaming(
            model,
            &exp.voice,
            cache,
            trimmed,
            0.0,
            SteerMode::Bures,
            hybrid_cfg,
            master_profile,
            skin_fx,
            utterance_turn,
            temp_override,
            rng_cfg,
            stop,
            |pcm, pause_ms| on_segment(pcm, pause_ms).map_err(anyhow::Error::msg),
        ),
    };
    res.map(|_| ())
        .map_err(|e| TtsError::Backend(format!("Normal TTS synthesis failed: {e:#}")))
}

#[expect(
    clippy::too_many_arguments,
    reason = "explicit synthesis parameters avoid wrapper indirection"
)]
fn synth_expressive_into<F>(
    exp: &mut LoadedExpressive,
    tagged_text: &str,
    master_profile: MasterProfile,
    skin_fx: Option<SkinFxConfig>,
    utterance_turn: u64,
    temp_override: Option<f32>,
    randomize_seed: bool,
    stop: &AtomicBool,
    mut on_segment: F,
) -> Result<(), TtsError>
where
    F: FnMut(Vec<f32>, usize) -> Result<(), TtsError> + Send,
{
    let inf = &exp.voice.manifest.inference;
    let steer_mode =
        SteerMode::from_name(&inf.steer_mode).map_err(|e| TtsError::Config(format!("{e:#}")))?;
    let hybrid_mode =
        HybridMode::from_name(&inf.hybrid_mode).map_err(|e| TtsError::Config(format!("{e:#}")))?;
    let hybrid_cfg = HybridRuntimeConfig::build(
        &exp.voice.model_profile,
        hybrid_mode,
        inf.hybrid_alpha,
        inf.hook_layer,
    )
    .map_err(|e| TtsError::Config(format!("{e:#}")))?;
    exp.voice
        .ensure_modes_ready(steer_mode, &hybrid_cfg)
        .map_err(|e| TtsError::Backend(format!("{e:#}")))?;
    let mut rng_cfg = inf
        .rng
        .to_rng_config()
        .map_err(|e| TtsError::Config(format!("{e:#}")))?;
    if randomize_seed {
        rng_cfg.seed = rand::random::<u64>();
    }

    let res = match &mut exp.backend {
        ExpressiveModelBackend::Q80 { model, cache } => synth_tagged_streaming(
            model,
            &exp.voice,
            cache,
            tagged_text,
            DEFAULT_MIX_GAIN,
            steer_mode,
            hybrid_cfg,
            master_profile,
            skin_fx,
            utterance_turn,
            temp_override,
            rng_cfg,
            stop,
            |pcm, pause_ms| on_segment(pcm, pause_ms).map_err(anyhow::Error::msg),
        ),
        ExpressiveModelBackend::Q40 { model, cache } => synth_tagged_streaming(
            model,
            &exp.voice,
            cache,
            tagged_text,
            DEFAULT_MIX_GAIN,
            steer_mode,
            hybrid_cfg,
            master_profile,
            skin_fx,
            utterance_turn,
            temp_override,
            rng_cfg,
            stop,
            |pcm, pause_ms| on_segment(pcm, pause_ms).map_err(anyhow::Error::msg),
        ),
    };
    res.map(|_| ())
        .map_err(|e| TtsError::Backend(format!("Expressive TTS synthesis failed: {e:#}")))
}

fn normalize_tts_text(raw: &str) -> String {
    strip_spoken_markdown(raw)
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
        let target_win = &out[out_pos..out_pos + hop_out];
        for cand in search_lo..=search_hi {
            let cand_win = &pcm[cand..cand + hop_out];
            // Stride 2 for fast O(tolerance * hop_out / 2) search, 4-lane unrolled.
            let mut d_acc = [0.0f32; 4];
            let mut e_acc = [0.0f32; 4];
            let mut i = 0;
            while i + 6 < hop_out {
                let t0 = target_win[i];
                let s0 = cand_win[i];
                let t1 = target_win[i + 2];
                let s1 = cand_win[i + 2];
                let t2 = target_win[i + 4];
                let s2 = cand_win[i + 4];
                let t3 = target_win[i + 6];
                let s3 = cand_win[i + 6];
                d_acc[0] = t0.mul_add(s0, d_acc[0]);
                e_acc[0] = s0.mul_add(s0, e_acc[0]);
                d_acc[1] = t1.mul_add(s1, d_acc[1]);
                e_acc[1] = s1.mul_add(s1, e_acc[1]);
                d_acc[2] = t2.mul_add(s2, d_acc[2]);
                e_acc[2] = s2.mul_add(s2, e_acc[2]);
                d_acc[3] = t3.mul_add(s3, d_acc[3]);
                e_acc[3] = s3.mul_add(s3, e_acc[3]);
                i += 8;
            }
            let mut dot = (d_acc[0] + d_acc[1]) + (d_acc[2] + d_acc[3]);
            let mut energy_in = 1e-9f32 + (e_acc[0] + e_acc[1]) + (e_acc[2] + e_acc[3]);
            while i < hop_out {
                let t = target_win[i];
                let s = cand_win[i];
                dot = t.mul_add(s, dot);
                energy_in = s.mul_add(s, energy_in);
                i += 2;
            }
            let score = dot / energy_in.sqrt();
            if score > best_score {
                best_score = score;
                best_in = cand;
            }
        }

        let cand_frame = &pcm[best_in..best_in + frame_len];
        let out_frame = &mut out[out_pos..out_pos + frame_len];
        let norm_frame = &mut norm[out_pos..out_pos + frame_len];
        for i in 0..frame_len {
            let w = window[i];
            out_frame[i] = cand_frame[i].mul_add(w, out_frame[i]);
            norm_frame[i] += w;
        }

        out_pos += hop_out;
        in_pos_f = (hop_out as f64).mul_add(rate, in_pos_f);
    }

    let final_len = out_pos.min(out.len());
    for (s, &w) in out[..final_len].iter_mut().zip(&norm[..final_len]) {
        *s = if w > 1e-4 {
            (*s / w).clamp(-1.0, 1.0)
        } else {
            s.clamp(-1.0, 1.0)
        };
    }
    out.truncate(final_len);
    Ok(out)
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
    let data_bytes = samples.len() * 2;
    let data_len = data_bytes as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let mut wav = vec![0u8; 44 + data_bytes];

    wav[0..4].copy_from_slice(b"RIFF");
    wav[4..8].copy_from_slice(&riff_len.to_le_bytes());
    wav[8..12].copy_from_slice(b"WAVE");
    wav[12..16].copy_from_slice(b"fmt ");
    wav[16..20].copy_from_slice(&16u32.to_le_bytes());
    wav[20..22].copy_from_slice(&1u16.to_le_bytes());
    wav[22..24].copy_from_slice(&1u16.to_le_bytes());
    wav[24..28].copy_from_slice(&sr.to_le_bytes());
    wav[28..32].copy_from_slice(&(sr * 2).to_le_bytes());
    wav[32..34].copy_from_slice(&2u16.to_le_bytes());
    wav[34..36].copy_from_slice(&16u16.to_le_bytes());
    wav[36..40].copy_from_slice(b"data");
    wav[40..44].copy_from_slice(&data_len.to_le_bytes());

    for (dst, &s) in wav[44..].as_chunks_mut::<2>().0.iter_mut().zip(samples) {
        let i16_sample = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        let bytes = i16_sample.to_le_bytes();
        dst[0] = bytes[0];
        dst[1] = bytes[1];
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
        assert!(
            fast.iter()
                .all(|v| v.is_finite() && *v >= -1.0 && *v <= 1.0)
        );

        let slow = apply_speed_stretch(&pcm, 0.75, sr).unwrap();
        assert!(slow.len() > pcm.len());
        assert!(
            slow.iter()
                .all(|v| v.is_finite() && *v >= -1.0 && *v <= 1.0)
        );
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
            .speak_wav_base64("Hello world", &cfg, "cybernetic", None, None, &[], None)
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
            ..SkinVoiceParams::default()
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
