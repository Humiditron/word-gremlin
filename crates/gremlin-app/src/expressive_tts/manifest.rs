/*
######################################################
||                                                  ||
||  File:       manifest.rs                         ||
||  Abstract:   Voice pack manifest & model loader. ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Expressive voice pack manifest schema (`voice_manifest.json`), pinned
//! Pocket TTS model specifications, per-emotion tuning helpers, SentencePiece
//! tokenizer adapter, and `TTSModel<Q80F32>` Hugging Face loader.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use ptts::tts_model::{TTSConfig, TTSModel};
use serde::{Deserialize, Serialize};
use xn::BackendQ;

use crate::config::{resolve_data_dir, resolve_repo_root};
use crate::expressive_tts::rng::{RngBackend, RngConfig};

pub const IN_DIM: usize = 11;
pub const SAMPLE_RATE: usize = 24_000;
pub const DEFAULT_MIX_GAIN: f32 = 0.55;
pub const DEFAULT_VAR_GAIN: f32 = 0.35;
pub const PAUSE_FLOOR_MS: f32 = 100.0;

pub const MODEL_REPO: &str = "kyutai/pocket-tts";
pub const TOK_REPO: &str = "kyutai/pocket-tts-without-voice-cloning";

pub const EMOTION_AXES: [&str; IN_DIM] = [
    "neutral",
    "happy",
    "amused",
    "excited",
    "curious",
    "empathetic",
    "sad",
    "annoyed",
    "angry",
    "skeptical",
    "sarcastic",
];

/// Supported Pocket TTS model variants pinned by expressive voice packs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelKind {
    Full100M,
    V2100M,
    Rl100M,
    Base18M,
    Refl18M,
}

/// Asset coordinates and embedding dimensionality for a pinned Pocket TTS model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSpec {
    pub kind: ModelKind,
    pub label: &'static str,
    pub model_slug: &'static str,
    pub emb_dim: usize,
    pub model_repo: &'static str,
    pub model_file: &'static str,
    pub model_rev: &'static str,
    pub tok_repo: &'static str,
    pub tok_file: &'static str,
    pub tok_rev: &'static str,
}

impl ModelSpec {
    /// Resolves a model label (`100m`, `100m-v2`, `100m-rl`, `18m-base`, `18m-refl`).
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` does not match a supported model identifier.
    pub fn from_label(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "100m" | "full" | "english" => Ok(Self {
                kind: ModelKind::Full100M,
                label: "100m",
                model_slug: "100m",
                emb_dim: 1024,
                model_repo: MODEL_REPO,
                model_file: "tts_b6369a24.safetensors",
                model_rev: "427e3d61b276ed69fdd03de0d185fa8a8d97fc5b",
                tok_repo: TOK_REPO,
                tok_file: "tokenizer.model",
                tok_rev: "main",
            }),
            "100m-v2" | "100m_v2" | "2026-10" | "english_2026-10" => Ok(Self {
                kind: ModelKind::V2100M,
                label: "100m-v2",
                model_slug: "100m_v2",
                emb_dim: 1024,
                model_repo: MODEL_REPO,
                model_file: "languages/english_2026-10/model.safetensors",
                model_rev: "db04f0e653473e5c7333c69686ac92b7460b0c1d",
                tok_repo: TOK_REPO,
                tok_file: "languages/english_2026-09/tokenizer.model",
                tok_rev: "main",
            }),
            "100m-rl" | "100m_rl" | "wer-rl" | "english_2026-10_wer_rl" => Ok(Self {
                kind: ModelKind::Rl100M,
                label: "100m-rl",
                model_slug: "100m_rl",
                emb_dim: 1024,
                model_repo: MODEL_REPO,
                model_file: "languages/english_2026-10_wer_rl/model.safetensors",
                model_rev: "64d365c78d353ddeadadf12dd2a2baaeeb7ae602",
                tok_repo: TOK_REPO,
                tok_file: "languages/english_2026-09/tokenizer.model",
                tok_rev: "main",
            }),
            "18m-base" | "18m_base" | "18m" | "base" => Ok(Self {
                kind: ModelKind::Base18M,
                label: "18m-base",
                model_slug: "18m_base",
                emb_dim: 512,
                model_repo: MODEL_REPO,
                model_file: "languages/english_18m_2026-10/model.safetensors",
                model_rev: "main",
                tok_repo: TOK_REPO,
                tok_file: "languages/english_18m_2026-10/tokenizer.model",
                tok_rev: "08ffc58775e62aad9409511b9591c9af626270f3",
            }),
            "18m-refl" | "18m_refl" | "refl" => Ok(Self {
                kind: ModelKind::Refl18M,
                label: "18m-refl",
                model_slug: "18m_refl",
                emb_dim: 512,
                model_repo: MODEL_REPO,
                model_file: "languages/english_18m_refl_2026-10/model.safetensors",
                model_rev: "db04f0e653473e5c7333c69686ac92b7460b0c1d",
                tok_repo: TOK_REPO,
                tok_file: "languages/english_18m_refl_2026-10/tokenizer.model",
                tok_rev: "08ffc58775e62aad9409511b9591c9af626270f3",
            }),
            other => bail!(
                "Unsupported expressive TTS model '{other}'. Expected one of: 100m, 100m-v2, 100m-rl, 18m-base, 18m-refl"
            ),
        }
    }

    /// Returns the pre-projection Mimi speaker latent width for this model variant.
    #[must_use]
    pub const fn latent_dim(&self) -> usize {
        match self.kind {
            ModelKind::Full100M => 512,
            ModelKind::V2100M | ModelKind::Rl100M | ModelKind::Base18M | ModelKind::Refl18M => 32,
        }
    }

    /// Returns `true` when `flow_lm.speaker_proj_weight` embeds a lower-rank Mimi
    /// latent space into a higher-dimensional Flow LM prompt space.
    #[must_use]
    pub const fn has_low_rank_speaker_proj(&self) -> bool {
        self.latent_dim() < self.emb_dim
    }

    /// Builds the `ptts` architecture configuration for this model variant.
    ///
    /// # Errors
    ///
    /// Returns an error if JSON deserialization into `TTSConfig` fails.
    pub fn build_config(&self) -> Result<TTSConfig> {
        match self.kind {
            ModelKind::Full100M => tts_config_100m(false),
            ModelKind::V2100M | ModelKind::Rl100M => tts_config_100m(true),
            ModelKind::Base18M | ModelKind::Refl18M => tts_config_18m(),
        }
    }
}

/// Per-emotion tuning override inside `voice_manifest.json`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct AxisTuning {
    pub intensity_scale: Option<f32>,
    pub hybrid_alpha_scale: Option<f32>,
    #[serde(default)]
    pub bures_mix: Option<f32>,
    pub temp: Option<f32>,
    pub pause_ms: Option<usize>,
}

/// RNG defaults serialized inside `voice_manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestRngConfig {
    #[serde(rename = "type", default = "default_rng_type")]
    pub rng_type: String,
    #[serde(default = "default_rng_seed")]
    pub seed: u64,
    #[serde(default)]
    pub noise_clamp: f32,
    #[serde(default = "default_rng_norm_cap")]
    pub rng_norm_cap: f32,
}

fn default_rng_type() -> String {
    "pcg32".to_string()
}

const fn default_rng_seed() -> u64 {
    42
}

const fn default_rng_norm_cap() -> f32 {
    7.2
}

impl Default for ManifestRngConfig {
    fn default() -> Self {
        Self {
            rng_type: default_rng_type(),
            seed: default_rng_seed(),
            noise_clamp: 0.0,
            rng_norm_cap: default_rng_norm_cap(),
        }
    }
}

impl ManifestRngConfig {
    /// Converts manifest RNG defaults to a runtime [`RngConfig`].
    ///
    /// # Errors
    ///
    /// Returns an error if `rng_type` is invalid.
    pub fn to_rng_config(&self) -> Result<RngConfig> {
        Ok(RngConfig {
            backend: RngBackend::from_name(&self.rng_type)?,
            seed: self.seed,
            noise_clamp: self.noise_clamp,
            spherical_max_norm: self.rng_norm_cap,
        })
    }
}

/// Model pin metadata inside `voice_manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestTtsModel {
    pub label: String,
    pub model_slug: String,
    pub emb_dim: usize,
    pub model_repo: String,
    pub model_file: String,
    pub model_rev: String,
    pub tok_repo: String,
    pub tok_file: String,
    pub tok_rev: String,
}

/// Inference defaults inside `voice_manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestInferenceConfig {
    #[serde(default = "default_steer_mode")]
    pub steer_mode: String,
    #[serde(default = "default_hybrid_mode")]
    pub hybrid_mode: String,
    #[serde(default = "default_hybrid_alpha")]
    pub hybrid_alpha: f32,
    #[serde(default = "default_bures_mix")]
    pub bures_mix: f32,
    pub hook_layer: Option<usize>,
    #[serde(default)]
    pub rng: ManifestRngConfig,
}

fn default_steer_mode() -> String {
    "bures".to_string()
}

fn default_hybrid_mode() -> String {
    "dual-hybrid".to_string()
}

const fn default_hybrid_alpha() -> f32 {
    0.45
}

const fn default_bures_mix() -> f32 {
    1.0
}

/// Optional tuning overrides for a bundled `fallback_18m` single-emotion clone.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Fallback18mTuning {
    #[serde(default)]
    pub temp: Option<f32>,
    #[serde(default)]
    pub noise_clamp: Option<f32>,
    #[serde(default)]
    pub rng_norm_cap: Option<f32>,
    #[serde(default)]
    pub eos_threshold: Option<f32>,
    #[serde(default)]
    pub master_profile: Option<String>,
}

/// Optional bundled `18m-refl` lite voice clone metadata inside `voice_manifest.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fallback18mManifest {
    #[serde(default)]
    pub mode: String,
    pub filename: String,
    pub bytes: u64,
    pub sha256: String,
    pub tts_model: ManifestTtsModel,
    #[serde(default)]
    pub tuning: Option<Fallback18mTuning>,
}

/// Complete deserialized `voice/voice_manifest.json` bundled inside an expressive `.wgs` skin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceManifest {
    pub schema_version: u32,
    pub skin_id: String,
    #[serde(default)]
    pub source_profile: String,
    #[serde(default)]
    pub pace_master: String,
    pub tts_model: ManifestTtsModel,
    pub inference: ManifestInferenceConfig,
    #[serde(default)]
    pub emotion_axes: Vec<String>,
    #[serde(default)]
    pub emotion_tuning: HashMap<String, AxisTuning>,
    #[serde(default)]
    pub fallback_18m: Option<Fallback18mManifest>,
}

impl VoiceManifest {
    /// Parses and validates `voice_manifest.json` bytes.
    ///
    /// # Errors
    ///
    /// Returns an error if JSON is invalid, `schema_version != 1`, or the pinned model is unsupported.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self> {
        let parsed: Self =
            serde_json::from_slice(bytes).context("Failed to parse voice_manifest.json")?;
        if parsed.schema_version != 1 {
            bail!(
                "Unsupported voice_manifest schema_version {} (expected 1)",
                parsed.schema_version
            );
        }
        let spec = ModelSpec::from_label(&parsed.tts_model.label)?;
        if parsed.tts_model.emb_dim != spec.emb_dim {
            bail!(
                "voice_manifest.json emb_dim {} does not match model '{}' ({})",
                parsed.tts_model.emb_dim,
                spec.label,
                spec.emb_dim
            );
        }
        Ok(parsed)
    }

    /// Resolves the pinned [`ModelSpec`] for this voice pack.
    ///
    /// # Errors
    ///
    /// Returns an error if `tts_model.label` is unknown.
    pub fn model_spec(&self) -> Result<ModelSpec> {
        ModelSpec::from_label(&self.tts_model.label)
    }

    /// Returns the default synthesis temperature for `axis`.
    #[must_use]
    pub fn emotion_default_temp(&self, axis: &str) -> f32 {
        self.emotion_tuning
            .get(axis)
            .and_then(|v| v.temp)
            .filter(|v| v.is_finite() && (0.10..=1.20).contains(v))
            .unwrap_or(0.60)
    }

    /// Returns the intensity multiplier for `axis`.
    #[must_use]
    pub fn emotion_intensity_scale(&self, axis: &str) -> f32 {
        self.emotion_tuning
            .get(axis)
            .and_then(|v| v.intensity_scale)
            .filter(|v| v.is_finite() && (0.0..=2.0).contains(v))
            .unwrap_or(1.00)
    }

    /// Returns the Head B hybrid alpha multiplier for `axis`.
    #[must_use]
    pub fn emotion_hybrid_alpha_scale(&self, axis: &str) -> f32 {
        self.emotion_tuning
            .get(axis)
            .and_then(|v| v.hybrid_alpha_scale)
            .filter(|v| v.is_finite() && (0.0..=2.0).contains(v))
            .unwrap_or(1.00)
    }

    /// Returns the Bures anchor mix factor (0.0..=1.0) for axis, falling back to inference.bures_mix.
    #[must_use]
    pub fn emotion_bures_mix(&self, axis: &str) -> f32 {
        self.emotion_tuning
            .get(axis)
            .and_then(|v| v.bures_mix)
            .filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
            .unwrap_or_else(|| self.inference.bures_mix.clamp(0.0, 1.0))
    }

    /// Computes a weighted Bures anchor mix factor across active axes.
    #[must_use]
    pub fn blend_bures_mix(&self, weights: &[(&str, f32)]) -> f32 {
        let mut num = 0.0_f32;
        let mut den = 0.0_f32;
        for &(axis, w) in weights {
            if w > 0.0 {
                num += self.emotion_bures_mix(axis) * w;
                den += w;
            }
        }
        if den <= 1e-6 {
            self.inference.bures_mix.clamp(0.0, 1.0)
        } else {
            num / den
        }
    }

    /// Computes a weighted Head B hybrid alpha multiplier across active axes.
    #[must_use]
    pub fn blend_hybrid_alpha_scale(&self, weights: &[(&str, f32)]) -> f32 {
        let mut num = 0.0_f32;
        let mut den = 0.0_f32;
        for &(axis, w) in weights {
            if w > 0.0 {
                num += self.emotion_hybrid_alpha_scale(axis) * w;
                den += w;
            }
        }
        if den <= 1e-6 {
            1.0
        } else {
            num / den
        }
    }

    /// Returns the inter-segment silence duration in milliseconds for `axis`.
    #[must_use]
    pub fn mood_pause_ms(&self, axis: &str) -> usize {
        if let Some(p) = self
            .emotion_tuning
            .get(axis)
            .and_then(|v| v.pause_ms)
            .filter(|&p| p <= 2000)
        {
            return p;
        }
        (PAUSE_FLOOR_MS + mood_pause_tau_ms(axis)).round() as usize
    }

    /// Computes a weighted inter-segment pause duration across active axes.
    #[must_use]
    pub fn blend_mood_pause_ms(&self, weights: &[(&str, f32)]) -> usize {
        let mut num = 0.0_f32;
        let mut den = 0.0_f32;
        for &(axis, w) in weights {
            if w > 0.0 {
                num += self.mood_pause_ms(axis) as f32 * w;
                den += w;
            }
        }
        if den <= 1e-6 {
            (PAUSE_FLOOR_MS + 161.0) as usize
        } else {
            (num / den).round() as usize
        }
    }
}

/// Returns the shifted-exponential pause time constant `tau` (in ms) for an emotion axis.
#[must_use]
pub fn mood_pause_tau_ms(axis: &str) -> f32 {
    match axis {
        "sad" => 212.0,
        "empathetic" => 197.0,
        "happy" => 196.0,
        "skeptical" => 182.0,
        "curious" => 178.0,
        "amused" => 171.0,
        "sarcastic" => 144.0,
        "excited" => 109.0,
        "neutral" => 99.0,
        "angry" => 95.0,
        "annoyed" => 57.0,
        _ => 161.0,
    }
}

/// Wrapper implementing `ptts::Tokenizer` over `sentencepiece::SentencePieceProcessor`.
pub struct SpTokenizer(sentencepiece::SentencePieceProcessor);

impl SpTokenizer {
    /// Opens a SentencePiece model file from disk.
    ///
    /// # Errors
    ///
    /// Returns an error if the model file cannot be opened or parsed.
    pub fn open(path: &Path) -> Result<Self> {
        let proc = sentencepiece::SentencePieceProcessor::open(path).with_context(|| {
            format!("Failed to open SentencePiece tokenizer {}", path.display())
        })?;
        Ok(Self(proc))
    }
}

impl ptts::Tokenizer for SpTokenizer {
    fn encode(&self, text: &str) -> xn::Result<Vec<u32>> {
        self.0
            .encode(text)
            .map(|pieces| pieces.into_iter().map(|p| p.id).collect())
            .map_err(|e| xn::Error::msg(format!("{e}")))
    }

    fn decode(&self, tokens: &[u32]) -> xn::Result<String> {
        self.0
            .decode_piece_ids(tokens)
            .map_err(|e| xn::Error::msg(format!("{e}")))
    }
}

fn resolve_bundled_pocket_tts_asset(rel_path: &str) -> Option<PathBuf> {
    let data_candidate = resolve_data_dir().join("pocket_tts").join(rel_path);
    if data_candidate.is_file() {
        return Some(data_candidate);
    }
    let repo_candidate = resolve_repo_root()
        .join("assets")
        .join("pocket_tts")
        .join(rel_path);
    if repo_candidate.is_file() {
        return Some(repo_candidate);
    }
    None
}

/// Resolves bundled Pocket TTS weights/tokenizer from `.word-gremlin/pocket_tts` or
/// `assets/pocket_tts`, falling back to Hugging Face cache/download if absent.
///
/// # Errors
///
/// Returns an error if Hugging Face authentication or file retrieval fails.
pub fn fetch_cached_assets(spec: &ModelSpec) -> Result<(PathBuf, PathBuf)> {
    let bundled_model = resolve_bundled_pocket_tts_asset(spec.model_file);
    let bundled_tok = resolve_bundled_pocket_tts_asset(spec.tok_file);
    if let (Some(model_path), Some(tok_path)) = (bundled_model.as_ref(), bundled_tok.as_ref()) {
        return Ok((model_path.clone(), tok_path.clone()));
    }

    let client = hf_hub::HFClientSync::new()?;
    let model_path = if let Some(path) = bundled_model {
        path
    } else {
        let (owner, name) = hf_hub::split_id(spec.model_repo);
        client
            .model(owner, name)
            .download_file()
            .filename(spec.model_file)
            .revision(spec.model_rev.to_string())
            .send()
            .with_context(|| {
                format!(
                    "Could not download {} for {} (ensure HF_TOKEN is configured for gated {} if required)",
                    spec.model_file, spec.label, spec.model_repo
                )
            })?
    };

    let tok_path = if let Some(path) = bundled_tok {
        path
    } else {
        let (t_owner, t_name) = hf_hub::split_id(spec.tok_repo);
        client
            .model(t_owner, t_name)
            .download_file()
            .filename(spec.tok_file)
            .revision(spec.tok_rev.to_string())
            .send()
            .with_context(|| format!("Could not download {}", spec.tok_file))?
    };

    Ok((model_path, tok_path))
}

/// Loads safetensor weights onto the CPU device with Pocket TTS key remapping.
///
/// # Errors
///
/// Returns an error if the weights file cannot be opened or mapped.
pub fn load_vb(weights_path: &Path) -> Result<xn::nn::Path<xn::CpuDevice>> {
    let vb = xn::nn::VB::load_with_key_map(&[weights_path.to_path_buf()], xn::CPU, |name| {
        let mapped = ptts::loader::remap_key(name)?;
        if mapped == "flow_lm.bos_before_voice" {
            Some("flow_lm.condition_provider.conditioners.speaker_wavs.sink".to_string())
        } else {
            Some(mapped)
        }
    })?;
    Ok(vb.root())
}

/// Loads `TTSModel<Q>` for `spec`, skipping `MimiEnc` and opening the tokenizer once.
///
/// # Errors
///
/// Returns an error if asset retrieval, weight loading, or tokenizer loading fails.
pub fn load_tts_only<Q: BackendQ<T = f32, B = xn::CpuDevice>>(
    spec: &ModelSpec,
) -> Result<TTSModel<Q>> {
    let (weights_path, tok_path) = fetch_cached_assets(spec)?;
    let vb = load_vb(&weights_path)?;
    let cfg = spec.build_config()?;
    let sp_model = SpTokenizer::open(&tok_path)?;
    let model = TTSModel::<Q>::load(&vb, Box::new(sp_model), &cfg, &HashMap::new())?;
    Ok(model)
}

fn tts_config_100m(insert_bos_before_voice: bool) -> Result<TTSConfig> {
    let mimi = serde_json::json!({
        "channels": 1,
        "sample_rate": 24000,
        "frame_rate": 12.5,
        "dimension": 512,
        "quantizer_dimension": 32,
        "quantizer_output_dimension": 512,
        "n_filters": 64,
        "n_residual_layers": 1,
        "ratios": [6, 5, 4],
        "kernel_size": 7,
        "last_kernel_size": 3,
        "residual_kernel_size": 3,
        "dilation_base": 2,
        "compress": 2,
        "transformer_d_model": 512,
        "transformer_num_heads": 8,
        "transformer_num_layers": 2,
        "transformer_layer_scale": 0.01,
        "transformer_context": 250,
        "transformer_max_period": 10000.0,
        "transformer_dim_feedforward": 2048,
        "downsample_channel_wise": false,
        "inner_dim": if insert_bos_before_voice { 32 } else { 512 }
    });
    let prefix_sinks = if insert_bos_before_voice {
        serde_json::json!({ "speaker_wavs": {} })
    } else {
        serde_json::json!({})
    };
    let cfg = serde_json::json!({
        "flow_lm": {
            "d_model": 1024,
            "num_heads": 16,
            "num_layers": 6,
            "dim_feedforward": 4096,
            "max_period": 10000.0,
            "n_bins": 4000,
            "lut_dim": 1024,
            "flow_dim": 512,
            "flow_depth": 6,
            "ldim": 32,
            "attn_dim": null,
            "num_kv_heads": null,
            "lut_rank": null
        },
        "mimi": mimi,
        "speaker_mimi": null,
        "prefix_sinks": prefix_sinks,
        "cfg_null_audio_empty": insert_bos_before_voice,
        "lsd_decode_steps": 1,
        "eos_threshold": -4.0,
        "model_id": null
    });
    Ok(serde_json::from_value(cfg)?)
}

fn tts_config_18m() -> Result<TTSConfig> {
    let mimi = serde_json::json!({
        "channels": 1,
        "sample_rate": 24000,
        "frame_rate": 12.5,
        "dimension": 512,
        "quantizer_dimension": 32,
        "quantizer_output_dimension": 128,
        "n_filters": 64,
        "n_residual_layers": 1,
        "ratios": [6, 5, 4],
        "kernel_size": 7,
        "last_kernel_size": 3,
        "residual_kernel_size": 3,
        "dilation_base": 2,
        "compress": 2,
        "transformer_d_model": 512,
        "transformer_num_heads": 8,
        "transformer_num_layers": 2,
        "transformer_layer_scale": 0.01,
        "transformer_context": 249,
        "transformer_max_period": 10000.0,
        "transformer_dim_feedforward": 2048,
        "downsample_channel_wise": false,
        "inner_dim": 32
    });
    let decoder_mimi = serde_json::json!({
        "channels": 1,
        "sample_rate": 24000,
        "frame_rate": 12.5,
        "dimension": 128,
        "quantizer_dimension": 32,
        "quantizer_output_dimension": 128,
        "n_filters": 32,
        "n_residual_layers": 1,
        "ratios": [6, 5, 4],
        "kernel_size": 3,
        "last_kernel_size": 3,
        "residual_kernel_size": 3,
        "dilation_base": 2,
        "compress": 2,
        "transformer_d_model": 128,
        "transformer_num_heads": 4,
        "transformer_num_layers": 12,
        "transformer_layer_scale": 0.01,
        "transformer_context": 49,
        "transformer_max_period": 10000.0,
        "transformer_dim_feedforward": 384,
        "downsample_channel_wise": false,
        "inner_dim": 32
    });
    let cfg = serde_json::json!({
        "flow_lm": {
            "d_model": 512,
            "num_heads": 8,
            "num_layers": 8,
            "dim_feedforward": 512,
            "max_period": 10000.0,
            "n_bins": 4000,
            "lut_dim": 512,
            "flow_dim": 192,
            "flow_depth": 4,
            "ldim": 32,
            "flow_type": "drifting",
            "z_dim": 64,
            "attn_dim": null,
            "num_kv_heads": null,
            "lut_rank": null
        },
        "mimi": decoder_mimi,
        "speaker_mimi": {
            "prefix": "mimi",
            "mimi": mimi
        },
        "prefix_sinks": { "speaker_wavs": {} },
        "cfg_null_audio_empty": true,
        "lsd_decode_steps": 1,
        "eos_threshold": -1.0,
        "model_id": null
    });
    Ok(serde_json::from_value(cfg)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_specs_and_configs_build_cleanly() {
        let sc = ModelSpec::from_label("100m").expect("100m");
        assert_eq!(sc.build_config().expect("cfg").mimi.inner_dim, Some(512));
        let v2 = ModelSpec::from_label("100m-v2").expect("100m-v2");
        assert_eq!(v2.build_config().expect("cfg").mimi.inner_dim, Some(32));
        let rl = ModelSpec::from_label("100m-rl").expect("100m-rl");
        assert_eq!(rl.build_config().expect("cfg").mimi.inner_dim, Some(32));
        let base18 = ModelSpec::from_label("18m-base").expect("18m-base");
        assert_eq!(base18.emb_dim, 512);
        let refl18 = ModelSpec::from_label("18m-refl").expect("18m-refl");
        assert_eq!(refl18.emb_dim, 512);
        assert!(ModelSpec::from_label("unknown").is_err());
    }
}
