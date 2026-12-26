/*
######################################################
||                                                  ||
||  File:       config.rs                           ||
||  Abstract:   Persistent app config schema.       ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Persistent application configuration and path resolution.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::proofread::SmartRankingConfig;

/// Coalesce window for [`AppConfig::save_debounced`] background writes.
pub const CONFIG_SAVE_DEBOUNCE_MS: u64 = 150;

const EMBEDDED_DEFAULT_CONFIG_JSON: &str = include_str!("../../../config.default.json");

fn embedded_default_json() -> &'static serde_json::Value {
    static PARSED: OnceLock<serde_json::Value> = OnceLock::new();
    PARSED.get_or_init(|| {
        #[expect(
            clippy::expect_used,
            reason = "config.default.json is embedded at compile time and validated by unit tests"
        )]
        serde_json::from_str(EMBEDDED_DEFAULT_CONFIG_JSON)
            .expect("embedded config.default.json must be valid JSON")
    })
}

fn default_section<T: serde::de::DeserializeOwned>(pointer: &str) -> T {
    #[expect(
        clippy::expect_used,
        reason = "config.default.json sections are embedded at compile time and validated by unit tests"
    )]
    let section = embedded_default_json()
        .pointer(pointer)
        .expect("embedded config.default.json must contain default section");
    #[expect(
        clippy::expect_used,
        reason = "config.default.json sections are embedded at compile time and validated by unit tests"
    )]
    serde_json::from_value(section.clone())
        .expect("embedded config.default.json default section must match schema")
}

/// Returns the canonical [`SmartRankingConfig`] default from `config.default.json`.
#[must_use]
pub fn default_smart_ranking_config() -> SmartRankingConfig {
    default_section("/proofread/smart_ranking")
}

#[derive(Default)]
struct PendingConfigWrite {
    snapshot: Option<AppConfig>,
    flush_at: Option<Instant>,
}

fn config_writer() -> &'static Arc<(Mutex<PendingConfigWrite>, Condvar)> {
    static WRITER: OnceLock<Arc<(Mutex<PendingConfigWrite>, Condvar)>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let pair = Arc::new((Mutex::new(PendingConfigWrite::default()), Condvar::new()));
        let thread_pair = Arc::clone(&pair);
        // Spawn a single daemon thread to coalesce rapid saves in order.
        if let Err(err) = thread::Builder::new()
            .name("wg-config-writer".to_string())
            .spawn(move || run_config_writer_loop(&thread_pair))
        {
            tracing::error!(
                error = %err,
                "Failed to spawn wg-config-writer thread; debounced config saves disabled"
            );
        }
        pair
    })
}

fn wait_for_pending_config(lock: &Mutex<PendingConfigWrite>, cvar: &Condvar) -> Option<AppConfig> {
    let mut pending = lock.lock().ok()?;
    loop {
        let Some(deadline) = pending.flush_at else {
            pending = cvar.wait(pending).ok()?;
            continue;
        };
        let now = Instant::now();
        if now >= deadline {
            pending.flush_at = None;
            return pending.snapshot.take();
        }
        let wait = deadline.saturating_duration_since(now);
        let (next, _) = cvar.wait_timeout(pending, wait).ok()?;
        pending = next;
    }
}

fn run_config_writer_loop(pair: &Arc<(Mutex<PendingConfigWrite>, Condvar)>) {
    let (lock, cvar) = &**pair;
    while let Some(cfg) = wait_for_pending_config(lock, cvar) {
        if let Err(err) = cfg.save() {
            tracing::warn!(error = %err, "Debounced config save failed");
        }
    }
}

/// Validated non-zero TCP port number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Port(u16);

impl Port {
    /// Creates a [`Port`] if `port` is non-zero.
    #[must_use]
    pub const fn new(port: u16) -> Option<Self> {
        if port == 0 { None } else { Some(Self(port)) }
    }

    /// Returns the underlying `u16` port number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Validated idle unload timeout in seconds (clamped to `>= 10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct IdleSeconds(u64);

impl IdleSeconds {
    /// Creates an [`IdleSeconds`] value clamped to at least 10 seconds.
    #[must_use]
    pub const fn new(secs: u64) -> Self {
        if secs < 10 { Self(10) } else { Self(secs) }
    }

    /// Returns the underlying seconds value.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Converts this timeout to a [`Duration`].
    #[must_use]
    pub const fn as_duration(self) -> Duration {
        Duration::from_secs(self.get())
    }
}

/// Validated HSV hue in degrees (`0..360`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HueDegrees(u16);

impl HueDegrees {
    /// Wraps `hue` into `0..360`.
    #[must_use]
    pub const fn new(hue: u16) -> Self {
        Self(hue % 360)
    }

    /// Returns the underlying degree value.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// Validated HSV saturation percentage (`0..=100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SaturationPercent(u8);

impl SaturationPercent {
    /// Clamps `saturation` to `0..=100`.
    #[must_use]
    pub const fn new(saturation: u8) -> Self {
        if saturation > 100 {
            Self(100)
        } else {
            Self(saturation)
        }
    }

    /// Returns the underlying percentage.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Validated HSV brightness/value percentage (`20..=100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ValuePercent(u8);

impl ValuePercent {
    /// Clamps `value` to `20..=100`.
    #[must_use]
    pub const fn new(value: u8) -> Self {
        if value < 20 {
            Self(20)
        } else if value > 100 {
            Self(100)
        } else {
            Self(value)
        }
    }

    /// Returns the underlying percentage.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Validated border glow intensity percentage (`10..=200`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GlowIntensityPercent(u8);

impl GlowIntensityPercent {
    /// Clamps `intensity` to `10..=200`.
    #[must_use]
    pub const fn new(intensity: u8) -> Self {
        if intensity < 10 {
            Self(10)
        } else if intensity > 200 {
            Self(200)
        } else {
            Self(intensity)
        }
    }

    /// Returns the underlying glow intensity percentage.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Validated window opacity percentage (`35..=100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowOpacityPercent(u8);

impl WindowOpacityPercent {
    /// Clamps `opacity` to `35..=100` so the window remains readable.
    #[must_use]
    pub const fn new(opacity: u8) -> Self {
        if opacity < 35 {
            Self(35)
        } else if opacity > 100 {
            Self(100)
        } else {
            Self(opacity)
        }
    }

    /// Returns the underlying opacity percentage.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Validated theme hue-cycle period in seconds (`10..=600`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CycleSeconds(u32);

impl CycleSeconds {
    /// Clamps `seconds` to `10..=600`.
    #[must_use]
    pub const fn new(seconds: u32) -> Self {
        if seconds < 10 {
            Self(10)
        } else if seconds > 600 {
            Self(600)
        } else {
            Self(seconds)
        }
    }

    /// Returns the underlying seconds value.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Errors produced when loading, validating, or persisting application configuration.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    /// Required configuration file was not found at the expected path.
    #[error("Required configuration file not found at {path}")]
    NotFound { path: PathBuf },
    /// Filesystem I/O failure while reading or writing configuration.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// JSON parsing or schema deserialization failure.
    #[error("{context}: {source}")]
    Parse {
        context: String,
        #[source]
        source: serde_json::Error,
    },
    /// JSON serialization failure.
    #[error("{context}: {source}")]
    Serialize {
        context: String,
        #[source]
        source: serde_json::Error,
    },
    /// Remote provider API key is missing from both environment and config.
    #[error(
        "API key missing: set environment variable '{env_name}' or enter it in Settings -> LLM & Models"
    )]
    MissingApiKey { env_name: String },
    /// Configured `llm.active_backend` does not exist in `llm.backends`.
    #[error(
        "llm.active_backend '{backend}' not found in config.default.json (available: {available:?})"
    )]
    UnknownBackend {
        backend: String,
        available: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MascotPosition {
    pub x: i32,
    pub y: i32,
}

fn default_theme_hue() -> HueDegrees {
    default_section("/theme_color/hue")
}

fn default_theme_saturation() -> SaturationPercent {
    default_section("/theme_color/saturation")
}

fn default_theme_value() -> ValuePercent {
    default_section("/theme_color/value")
}

fn default_theme_cycle_seconds() -> CycleSeconds {
    default_section("/theme_color/cycle_seconds")
}

fn default_window_opacity() -> WindowOpacityPercent {
    default_section("/theme_color/window_opacity")
}

fn default_glow_intensity() -> GlowIntensityPercent {
    default_section("/theme_color/border_glow_intensity")
}

fn default_sync_theme_glow() -> bool {
    default_section("/theme_color/sync_theme_glow")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeColorConfig {
    #[serde(default)]
    pub hue_cycle: bool,
    #[serde(default)]
    pub custom_enabled: bool,
    #[serde(default = "default_theme_hue")]
    pub hue: HueDegrees,
    #[serde(default = "default_theme_saturation")]
    pub saturation: SaturationPercent,
    #[serde(default = "default_theme_value")]
    pub value: ValuePercent,
    #[serde(default = "default_theme_cycle_seconds")]
    pub cycle_seconds: CycleSeconds,
    #[serde(default)]
    pub border_glow_enabled: bool,
    #[serde(default)]
    pub border_glow_custom: bool,
    #[serde(default = "default_sync_theme_glow")]
    pub sync_theme_glow: bool,
    #[serde(default = "default_theme_hue")]
    pub border_glow_hue: HueDegrees,
    #[serde(default = "default_glow_intensity")]
    pub border_glow_intensity: GlowIntensityPercent,
    #[serde(default)]
    pub border_glow_cycle: bool,
    #[serde(default = "default_theme_cycle_seconds")]
    pub border_glow_cycle_seconds: CycleSeconds,
    #[serde(default)]
    pub transparency_enabled: bool,
    #[serde(default = "default_window_opacity")]
    pub window_opacity: WindowOpacityPercent,
}

impl Default for ThemeColorConfig {
    fn default() -> Self {
        default_section("/theme_color")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBackendConfig {
    pub server_exe: String,
    pub n_gpu_layers: u32,
}

fn default_llm_provider() -> String {
    default_section("/llm/provider")
}

fn default_llm_temperature() -> f32 {
    default_section("/llm/temperature")
}

fn default_llm_top_k() -> u32 {
    default_section("/llm/top_k")
}

fn default_llm_top_p() -> f32 {
    default_section("/llm/top_p")
}

fn default_llm_local_max_tokens() -> u32 {
    default_section("/llm/max_tokens")
}

fn default_llm_reasoning_budget() -> u32 {
    default_section("/llm/reasoning_budget")
}

fn default_llm_thinking_enabled() -> bool {
    default_section("/llm/thinking_enabled")
}

fn default_openai_base_url() -> String {
    default_section("/llm/gemini/base_url")
}

fn default_openai_model() -> String {
    default_section("/llm/gemini/model")
}

fn default_openai_api_key_env() -> String {
    default_section("/llm/gemini/api_key_env")
}

fn default_remote_max_tokens() -> u32 {
    default_section("/llm/gemini/max_tokens")
}

fn default_accept_hotkey() -> String {
    default_section("/accept_hotkey")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenAiConfig {
    #[serde(default = "default_openai_base_url")]
    pub base_url: String,
    #[serde(default = "default_openai_model")]
    pub model: String,
    #[serde(default = "default_openai_api_key_env")]
    pub api_key_env: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_llm_temperature")]
    pub temperature: f32,
    #[serde(default = "default_llm_top_k")]
    pub top_k: u32,
    #[serde(default = "default_llm_top_p")]
    pub top_p: f32,
    #[serde(default = "default_remote_max_tokens")]
    pub max_tokens: u32,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
}

impl Default for OpenAiConfig {
    fn default() -> Self {
        default_section("/llm/gemini")
    }
}

/// Returns the default `OpenRouter` [`OpenAiConfig`] preset from `config.default.json`.
#[must_use]
pub fn default_openrouter_config() -> OpenAiConfig {
    default_section("/llm/openrouter")
}

/// Returns the default Agnes AI [`OpenAiConfig`] preset from `config.default.json`.
#[must_use]
pub fn default_agnes_config() -> OpenAiConfig {
    default_section("/llm/agnes")
}

impl OpenAiConfig {
    /// Resolves the API key from the configured environment variable first, then the inline config field.
    ///
    /// # Errors
    ///
    /// Returns an error if both the environment variable and inline `api_key` are empty.
    pub fn resolve_api_key(&self) -> Result<(String, String), ConfigError> {
        let env_name = self.api_key_env.trim();
        let env_val = (!env_name.is_empty())
            .then(|| std::env::var(env_name).ok())
            .flatten();
        if let Some(trimmed) = env_val.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Ok((trimmed.to_string(), format!("env:{env_name}")));
        }
        let inline = self.api_key.trim();
        if !inline.is_empty() {
            return Ok((inline.to_string(), "config".to_string()));
        }
        Err(ConfigError::MissingApiKey {
            env_name: if env_name.is_empty() {
                "API_KEY".to_string()
            } else {
                env_name.to_string()
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmConfig {
    pub enabled: bool,
    #[serde(default = "default_llm_provider")]
    pub provider: String,
    pub host: String,
    pub port: Port,
    #[serde(default)]
    pub extra_args: String,
    pub ctx_size: u32,
    pub idle_unload_seconds: IdleSeconds,
    #[serde(default = "default_llm_temperature")]
    pub temperature: f32,
    #[serde(default = "default_llm_top_k")]
    pub top_k: u32,
    #[serde(default = "default_llm_top_p")]
    pub top_p: f32,
    #[serde(default = "default_llm_local_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_llm_thinking_enabled")]
    pub thinking_enabled: bool,
    #[serde(default = "default_llm_reasoning_budget")]
    pub reasoning_budget: u32,
    pub model_filename: String,
    pub models_dir: String,
    pub active_backend: String,
    pub backends: HashMap<String, ServerBackendConfig>,
    #[serde(default = "default_openrouter_config")]
    pub openrouter: OpenAiConfig,
    #[serde(default = "default_agnes_config")]
    pub agnes: OpenAiConfig,
    #[serde(default)]
    pub gemini: OpenAiConfig,
}

impl LlmConfig {
    /// Returns the [`ServerBackendConfig`] matching `self.active_backend`.
    ///
    /// # Errors
    ///
    /// Returns an error if `active_backend` is not present in `self.backends`.
    pub fn active_backend_config(&self) -> Result<&ServerBackendConfig, ConfigError> {
        self.backends.get(&self.active_backend).ok_or_else(|| {
            let available: Vec<String> = self.backends.keys().cloned().collect();
            ConfigError::UnknownBackend {
                backend: self.active_backend.clone(),
                available,
            }
        })
    }

    /// Resolves the directory where local `.gguf` models are stored, honoring `WORD_GREMLIN_MODELS_DIR`.
    #[must_use]
    pub fn resolved_models_dir(&self) -> PathBuf {
        let env_dir = std::env::var("WORD_GREMLIN_MODELS_DIR").ok();
        let raw = env_dir
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.models_dir);
        let p = Path::new(raw);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            resolve_repo_root().join(p)
        }
    }

    /// Resolves the active `llama-server` executable path and GPU layer count, honoring `WORD_GREMLIN_LLAMA_SERVER`.
    ///
    /// # Errors
    ///
    /// Returns an error if `active_backend` is missing from `self.backends`.
    pub fn resolved_server_exe(&self) -> Result<(PathBuf, u32), ConfigError> {
        let backend = self.active_backend_config()?;
        if let Ok(env_exe) = std::env::var("WORD_GREMLIN_LLAMA_SERVER") {
            let trimmed = env_exe.trim();
            if !trimmed.is_empty() {
                return Ok((PathBuf::from(trimmed), backend.n_gpu_layers));
            }
        }
        Ok((
            resolve_server_exe_path(&backend.server_exe),
            backend.n_gpu_layers,
        ))
    }

    /// Returns the provider name and [`OpenAiConfig`] when `self.provider` is a remote provider.
    #[must_use]
    pub fn active_remote_config(&self) -> Option<(&'static str, &OpenAiConfig)> {
        match self.provider.trim().to_ascii_lowercase().as_str() {
            "openrouter" => Some(("openrouter", &self.openrouter)),
            "agnes" => Some(("agnes", &self.agnes)),
            "gemini" => Some(("gemini", &self.gemini)),
            _ => None,
        }
    }

    /// Returns a mutable reference to the [`OpenAiConfig`] for `provider`, if recognized.
    pub fn remote_config_mut(&mut self, provider: &str) -> Option<&mut OpenAiConfig> {
        match provider.trim().to_ascii_lowercase().as_str() {
            "openrouter" => Some(&mut self.openrouter),
            "agnes" => Some(&mut self.agnes),
            "gemini" => Some(&mut self.gemini),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpConfig {
    pub enabled: bool,
    #[serde(default)]
    pub allow_web: bool,
    pub config_path: String,
    #[serde(default)]
    pub disabled_servers: Vec<String>,
    #[serde(default)]
    pub disabled_tools: Vec<String>,
}

impl McpConfig {
    /// Returns whether `server_name` is enabled (not listed in `disabled_servers`).
    #[must_use]
    pub fn is_server_enabled(&self, server_name: &str) -> bool {
        !self
            .disabled_servers
            .iter()
            .any(|s| s.eq_ignore_ascii_case(server_name))
    }

    /// Returns whether `tool_name` is opted-in (not listed in `disabled_tools`),
    /// independent of global MCP, `allow_web`, or Weather configuration gates.
    #[must_use]
    pub fn is_tool_opted_in(&self, tool_name: &str) -> bool {
        !self.disabled_tools.iter().any(|t| {
            let bare = t.rsplit_once("::").map_or(t.as_str(), |(_, name)| name);
            t.eq_ignore_ascii_case(tool_name) || bare.eq_ignore_ascii_case(tool_name)
        })
    }

    /// Returns whether `tool_name` is enabled under global MCP, `allow_web`, and per-tool settings.
    #[must_use]
    pub fn is_tool_enabled(&self, tool_name: &str) -> bool {
        if !self.enabled {
            return false;
        }
        if !self.allow_web
            && matches!(
                tool_name,
                "web_dict_lookup"
                    | "wiki_lookup"
                    | "geocode_place"
                    | "get_current_weather"
                    | "get_forecast"
            )
        {
            return false;
        }
        self.is_tool_opted_in(tool_name)
    }
}

fn default_tts_model() -> String {
    default_section("/tts/model")
}

fn default_tts_quant() -> String {
    default_section("/tts/quant")
}

fn default_tts_lang() -> String {
    default_section("/tts/lang")
}

fn default_tts_dsp_profile() -> String {
    default_section("/tts/dsp_profile")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_speak: bool,
    #[serde(default = "default_true")]
    pub expressive_enabled: bool,
    #[serde(default = "default_tts_dsp_profile")]
    pub dsp_profile: String,
    #[serde(default = "default_tts_model")]
    pub model: String,
    #[serde(default = "default_tts_quant")]
    pub quant: String,
    #[serde(default)]
    pub quantize_mimi: bool,
    #[serde(default)]
    pub randomize_seed: bool,
    #[serde(default)]
    pub skin_voices: HashMap<String, String>,
    #[serde(default = "default_tts_lang")]
    pub lang: String,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub sampler_decode_steps: Option<usize>,
    #[serde(default)]
    pub noise_clamp: Option<f32>,
    #[serde(default)]
    pub eos_threshold: Option<f32>,
}

impl Default for TtsConfig {
    fn default() -> Self {
        default_section("/tts")
    }
}

impl TtsConfig {
    /// Precedence: per-skin user override (`skin_voices[active_skin]`) ->
    /// skin manifest default (`persona.voice`) -> model default (`""`).
    pub fn resolve_voice(&self, active_skin: &str, skin_default_voice: Option<&str>) -> String {
        if let Some(override_v) = self.skin_voices.get(active_skin) {
            let trimmed = override_v.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Some(skin_v) = skin_default_voice {
            let trimmed = skin_v.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        String::new()
    }
}

const fn default_true() -> bool {
    true
}

fn default_radio_provider() -> String {
    default_section("/radio/provider")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_radio_provider")]
    pub provider: String,
    #[serde(default)]
    pub default_station: String,
    #[serde(default)]
    pub autostart: bool,
    #[serde(default = "default_true")]
    pub squelch_on_speak: bool,
}

impl Default for RadioConfig {
    fn default() -> Self {
        default_section("/radio")
    }
}

fn default_weather_unit() -> String {
    default_section("/weather/unit")
}

/// Manual city-level weather configuration consumed by `gremlin-mcp-tools`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherConfig {
    #[serde(default)]
    pub latitude: Option<f64>,
    #[serde(default)]
    pub longitude: Option<f64>,
    #[serde(default)]
    pub place_label: String,
    #[serde(default = "default_weather_unit")]
    pub unit: String,
}

impl Default for WeatherConfig {
    fn default() -> Self {
        default_section("/weather")
    }
}

fn default_auto_escalate_words() -> usize {
    default_section("/proofread/auto_escalate_words")
}

fn default_proofread_hotkey() -> String {
    default_section("/proofread/hotkey")
}

fn default_prose_threshold() -> f32 {
    default_section("/proofread/prose_threshold")
}

fn default_code_threshold() -> f32 {
    default_section("/proofread/code_threshold")
}

fn default_chunk_max_chars() -> usize {
    default_section("/proofread/chunk_max_chars")
}

/// Persistent configuration for the Proofread Review dialog and Tier 1.5 Smart Ranking.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProofreadConfig {
    /// Master feature toggle for Proofread Studio (tab, global hotkey, and clipboard auto-escalation).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Automatically promote clipboard prose exceeding `auto_escalate_words` to Proofread Studio.
    /// When false, clipboard hot-fix inspection truncates at `auto_escalate_words` instead.
    #[serde(default = "default_true")]
    pub auto_escalate_enabled: bool,
    /// Word-count threshold for Proofread auto-promotion (and hot-fix truncation when off).
    #[serde(default = "default_auto_escalate_words")]
    pub auto_escalate_words: usize,
    /// Global shortcut that opens the Proofread Review dialog.
    #[serde(default = "default_proofread_hotkey")]
    pub hotkey: String,
    /// Grader threshold above which a paragraph block classifies as `Prose`.
    #[serde(default = "default_prose_threshold")]
    pub prose_threshold: f32,
    /// Grader threshold at or below which a paragraph block classifies as `Code`.
    #[serde(default = "default_code_threshold")]
    pub code_threshold: f32,
    /// Enables Hooked-on-Phonics Double Metaphone candidate lookup during Pass 1.
    #[serde(default = "default_true")]
    pub phonetic_enabled: bool,
    /// Soft character budget for Pass 2 LLM paragraph-gated chunks.
    #[serde(default = "default_chunk_max_chars")]
    pub chunk_max_chars: usize,
    /// Synthesize `Ctrl+V` after applying clipboard/raw-paste fixes.
    #[serde(default)]
    pub auto_paste_on_apply: bool,
    /// Poll recent document directories for orphaned `.wgb` crash backups on startup.
    #[serde(default = "default_true")]
    pub poll_wgb_on_startup: bool,
    /// Most-recent directories where `.wgb` backups were staged (capped at 16).
    #[serde(default)]
    pub recent_doc_dirs: Vec<String>,
    /// Optional Tier 1.5 ONNX Smart Ranking configuration.
    #[serde(default)]
    pub smart_ranking: SmartRankingConfig,
}

impl Default for ProofreadConfig {
    fn default() -> Self {
        default_section("/proofread")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Deserialized from config.user.json metadata and verified in unit tests."
        )
    )]
    #[serde(default, skip_serializing)]
    pub saved_at: Option<String>,
    pub active_skin: String,
    pub mascot_position: Option<MascotPosition>,
    #[serde(default)]
    pub panel_positions: HashMap<String, MascotPosition>,
    #[serde(default)]
    pub theme_color: ThemeColorConfig,
    #[serde(default)]
    pub state_fps: HashMap<String, u32>,
    #[serde(default)]
    pub skin_scales: HashMap<String, f64>,
    pub hotkey: String,
    #[serde(default = "default_accept_hotkey")]
    pub accept_hotkey: String,
    #[serde(default = "default_true")]
    pub hotkeys_enabled: bool,
    pub clipboard_watch: bool,
    pub auto_paste_on_accept: bool,
    #[serde(default)]
    pub bubble_auto_hide_seconds: u32,
    pub llm: LlmConfig,
    pub mcp: McpConfig,
    #[serde(default)]
    pub tts: TtsConfig,
    #[serde(default)]
    pub radio: RadioConfig,
    #[serde(default)]
    pub weather: WeatherConfig,
    #[serde(default)]
    pub proofread: ProofreadConfig,
}

fn current_utc_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    // Howard Hinnant civil-from-days algorithm (UTC).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn merge_json_values(base: &mut serde_json::Value, overlay: &serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(over_map)) => {
            for (k, v) in over_map {
                match base_map.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => {
                        merge_json_values(existing, v);
                    }
                    _ => {
                        base_map.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (base_slot, over_val) => {
            *base_slot = over_val.clone();
        }
    }
}

fn clean_json_float(val: &serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Number(n) if n.is_f64() => {
            if let Some(f) = n.as_f64() {
                let rounded = (f * 1_000_000.0).round() / 1_000_000.0;
                if let Some(clean_num) = serde_json::Number::from_f64(rounded) {
                    return serde_json::Value::Number(clean_num);
                }
            }
            val.clone()
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(clean_json_float).collect())
        }
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), clean_json_float(v));
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Null
        | serde_json::Value::Bool(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_) => val.clone(),
    }
}

fn diff_json_values(
    default_val: &serde_json::Value,
    current_val: &serde_json::Value,
) -> Option<serde_json::Value> {
    if default_val == current_val {
        return None;
    }
    match (default_val, current_val) {
        (serde_json::Value::Number(a), serde_json::Value::Number(b)) => {
            if let (Some(fa), Some(fb)) = (a.as_f64(), b.as_f64())
                && (fa - fb).abs() < 1e-6
            {
                return None;
            }
            Some(clean_json_float(current_val))
        }
        (serde_json::Value::Object(def_map), serde_json::Value::Object(cur_map)) => {
            let mut out = serde_json::Map::new();
            for (k, cur_v) in cur_map {
                let diff_entry = def_map.get(k).map_or_else(
                    || Some(clean_json_float(cur_v)),
                    |def_v| diff_json_values(def_v, cur_v),
                );
                if let Some(v) = diff_entry {
                    out.insert(k.clone(), v);
                }
            }
            if out.is_empty() {
                None
            } else {
                Some(serde_json::Value::Object(out))
            }
        }
        _ => Some(clean_json_float(current_val)),
    }
}

impl AppConfig {
    /// Returns the path to the repository/portable `config.default.json`.
    #[must_use]
    pub fn config_file_path() -> PathBuf {
        resolve_repo_root().join("config.default.json")
    }

    /// Returns the path to `.word-gremlin/config.user.json`.
    #[must_use]
    pub fn user_config_file_path() -> PathBuf {
        resolve_data_dir().join("config.user.json")
    }

    /// Load configuration from `config.default.json` overlaid with `.word-gremlin/config.user.json`,
    /// or strictly from an explicit path when provided.
    ///
    /// # Errors
    ///
    /// Returns an error if the config file is missing, unreadable, or contains invalid JSON.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        if let Some(explicit) = path {
            if !explicit.is_file() {
                return Err(ConfigError::NotFound {
                    path: explicit.to_path_buf(),
                });
            }
            let raw = fs::read_to_string(explicit).map_err(|source| ConfigError::Io {
                context: format!("Failed to read config {}", explicit.display()),
                source,
            })?;
            return serde_json::from_str(&raw).map_err(|source| ConfigError::Parse {
                context: format!("Failed to parse config {}", explicit.display()),
                source,
            });
        }

        let default_path = Self::config_file_path();
        let user_path = Self::user_config_file_path();
        Self::load_with_user_overlay(&default_path, &user_path)
    }

    fn load_with_user_overlay(default_path: &Path, user_path: &Path) -> Result<Self, ConfigError> {
        if !default_path.is_file() {
            return Err(ConfigError::NotFound {
                path: default_path.to_path_buf(),
            });
        }
        let raw_default = fs::read_to_string(default_path).map_err(|source| ConfigError::Io {
            context: format!("Failed to read config {}", default_path.display()),
            source,
        })?;
        let mut merged: serde_json::Value =
            serde_json::from_str(&raw_default).map_err(|source| ConfigError::Parse {
                context: format!("Failed to parse config {}", default_path.display()),
                source,
            })?;

        if user_path.is_file() {
            let raw_user = fs::read_to_string(user_path).map_err(|source| ConfigError::Io {
                context: format!("Failed to read user config {}", user_path.display()),
                source,
            })?;
            let user_val: serde_json::Value =
                serde_json::from_str(&raw_user).map_err(|source| ConfigError::Parse {
                    context: format!("Failed to parse user config {}", user_path.display()),
                    source,
                })?;
            merge_json_values(&mut merged, &user_val);
        }

        let mut cfg: Self =
            serde_json::from_value(merged).map_err(|source| ConfigError::Parse {
                context: "Failed to deserialize merged config".to_string(),
                source,
            })?;

        if let Some(data_dir) = user_path.parent() {
            let stored = gremlin_protocol::creds::load_api_keys_hash(data_dir);
            if !stored.gemini.trim().is_empty() {
                cfg.llm.gemini.api_key = stored.gemini.trim().to_string();
            }
            if !stored.openrouter.trim().is_empty() {
                cfg.llm.openrouter.api_key = stored.openrouter.trim().to_string();
            }
            if !stored.agnes.trim().is_empty() {
                cfg.llm.agnes.api_key = stored.agnes.trim().to_string();
            }
        }

        Ok(cfg)
    }

    /// Persist user overrides (settings differing from `config.default.json`) to
    /// `.word-gremlin/config.user.json` with a `saved_at` UTC timestamp, leaving `config.default.json`
    /// untouched.
    ///
    /// # Errors
    ///
    /// Returns an error if reading `config.default.json`, serializing overrides, creating the data directory, or writing/renaming the user config file fails.
    pub fn save(&self) -> Result<(), ConfigError> {
        let default_path = Self::config_file_path();
        let user_path = Self::user_config_file_path();
        self.save_to_user_path(&default_path, &user_path)
    }

    /// Coalesces rapid config writes onto a single background writer thread (`WG-PAT-006`)
    /// so slider/drag/toggle bursts flush once after [`CONFIG_SAVE_DEBOUNCE_MS`] of quiet.
    pub fn save_debounced(&self) {
        let (lock, cvar) = &**config_writer();
        if let Ok(mut pending) = lock.lock() {
            pending.snapshot = Some(self.clone());
            pending.flush_at =
                Some(Instant::now() + Duration::from_millis(CONFIG_SAVE_DEBOUNCE_MS));
            cvar.notify_one();
        }
    }

    /// Synchronously writes any pending debounced config snapshot to disk (call on quit).
    pub fn flush_pending_saves() {
        let snapshot = {
            let (lock, _) = &**config_writer();
            lock.lock().ok().and_then(|mut pending| {
                pending.flush_at = None;
                pending.snapshot.take()
            })
        };
        if let Some(cfg) = snapshot
            && let Err(err) = cfg.save()
        {
            tracing::warn!(error = %err, "Failed to flush pending config save on shutdown");
        }
    }

    fn save_to_user_path(&self, default_path: &Path, user_path: &Path) -> Result<(), ConfigError> {
        let mut sanitized = self.clone();
        let keys = gremlin_protocol::creds::StoredApiKeys {
            gemini: sanitized.llm.gemini.api_key.trim().to_string(),
            openrouter: sanitized.llm.openrouter.api_key.trim().to_string(),
            agnes: sanitized.llm.agnes.api_key.trim().to_string(),
        };
        sanitized.llm.gemini.api_key.clear();
        sanitized.llm.openrouter.api_key.clear();
        sanitized.llm.agnes.api_key.clear();

        let current_val =
            serde_json::to_value(&sanitized).map_err(|source| ConfigError::Serialize {
                context: "Failed to serialize config".to_string(),
                source,
            })?;

        let diff_val = if default_path.is_file() {
            let raw_default =
                fs::read_to_string(default_path).map_err(|source| ConfigError::Io {
                    context: format!("Failed to read config {}", default_path.display()),
                    source,
                })?;
            let default_val: serde_json::Value =
                serde_json::from_str(&raw_default).map_err(|source| ConfigError::Parse {
                    context: format!("Failed to parse config {}", default_path.display()),
                    source,
                })?;
            diff_json_values(&default_val, &current_val)
                .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()))
        } else {
            current_val
        };

        let mut out_map = if let serde_json::Value::Object(map) = diff_val {
            map
        } else {
            serde_json::Map::new()
        };
        out_map.insert(
            "saved_at".to_string(),
            serde_json::Value::String(current_utc_iso8601()),
        );

        if let Some(parent) = user_path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
                context: format!("Failed to create config directory {}", parent.display()),
                source,
            })?;
            gremlin_protocol::creds::save_api_keys_hash(parent, &keys).map_err(|err| {
                ConfigError::Io {
                    context: format!("Failed to write encrypted api_keys.hash: {err}"),
                    source: std::io::Error::other(err),
                }
            })?;
        }
        let json = serde_json::to_string_pretty(&serde_json::Value::Object(out_map)).map_err(
            |source| ConfigError::Serialize {
                context: "Failed to serialize user config".to_string(),
                source,
            },
        )?;
        let tmp_path = user_path.with_extension("json.tmp");
        fs::write(&tmp_path, format!("{json}\n")).map_err(|source| ConfigError::Io {
            context: format!("Failed to write {}", tmp_path.display()),
            source,
        })?;
        fs::rename(&tmp_path, user_path).map_err(|source| ConfigError::Io {
            context: format!("Failed to finalize {}", user_path.display()),
            source,
        })
    }
}

/// Resolved filesystem paths for Word Gremlin configuration, data, and skins.
///
/// Injectable into [`AppConfig::load_from_paths`] and [`AppConfig::save_to_paths`] for
/// deterministic testing without relying on global environment variables or repository CWD.
#[expect(
    dead_code,
    reason = "Injectable AppPaths DI surface for isolated config tests"
)]
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub repo_root: PathBuf,
    pub default_config: PathBuf,
    pub user_config: PathBuf,
    pub data_dir: PathBuf,
    pub skins_dirs: Vec<PathBuf>,
}

impl AppPaths {
    /// Constructs isolated paths rooted at `repo_root` (useful for tests and portable bundles).
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Injectable AppPaths constructor for isolated tests"
        )
    )]
    #[must_use]
    pub fn from_root(repo_root: PathBuf) -> Self {
        let data_dir = repo_root.join(".word-gremlin");
        Self {
            default_config: repo_root.join("config.default.json"),
            user_config: data_dir.join("config.user.json"),
            skins_dirs: vec![
                repo_root.join("skins"),
                repo_root.join("assets").join("skins"),
                data_dir.join("skins"),
            ],
            repo_root,
            data_dir,
        }
    }
}

impl AppConfig {
    /// Loads configuration using the provided [`AppPaths`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if reading or parsing `paths.default_config` or `paths.user_config` fails.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Injectable AppConfig loader for isolated AppPaths tests"
        )
    )]
    pub fn load_from_paths(paths: &AppPaths) -> Result<Self, ConfigError> {
        Self::load_with_user_overlay(&paths.default_config, &paths.user_config)
    }

    /// Saves sparse user overrides using the provided [`AppPaths`].
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] if diffing or writing `paths.user_config` fails.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Injectable AppConfig saver for isolated AppPaths tests"
        )
    )]
    pub fn save_to_paths(&self, paths: &AppPaths) -> Result<(), ConfigError> {
        self.save_to_user_path(&paths.default_config, &paths.user_config)
    }
}

/// Resolves a relative or absolute `llama-server` executable path against the repository root.
#[must_use]
pub fn resolve_server_exe_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let p = Path::new(trimmed);
    if trimmed.is_empty() || p.is_absolute() {
        PathBuf::from(trimmed)
    } else {
        resolve_repo_root().join(p)
    }
}

/// Locate the repository/portable root by checking the executable's own folder first,
/// then walking up from `current_dir` or `current_exe`.
#[must_use]
pub fn resolve_repo_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        let has_skins =
            exe_dir.join("skins").is_dir() || exe_dir.join("assets").join("skins").is_dir();
        if exe_dir.join("config.default.json").is_file() && has_skins {
            return exe_dir.to_path_buf();
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            if ancestor.join("config.default.json").is_file()
                || ancestor.join("skins").is_dir()
                || ancestor.join("assets").join("skins").is_dir()
            {
                return ancestor.to_path_buf();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("config.default.json").is_file()
                || ancestor.join("skins").is_dir()
                || ancestor.join("assets").join("skins").is_dir()
            {
                return ancestor.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Resolve the `.word-gremlin` data directory.
#[must_use]
pub fn resolve_data_dir() -> PathBuf {
    let repo_data = resolve_repo_root().join(".word-gremlin");
    if repo_data.is_dir() {
        return repo_data;
    }
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(home).join(".word-gremlin");
    }
    repo_data
}

/// Returns the path to `dict.db` (preferring `.word-gremlin/dict.db` or `.zst`,
/// falling back to `<repo_root>/assets/dict.db` for local dev).
#[must_use]
pub fn resolve_dict_db_path() -> PathBuf {
    let data_dir = resolve_data_dir();
    let runtime_db = data_dir.join("dict.db");
    if runtime_db.is_file() || data_dir.join("dict.db.zst").is_file() {
        return runtime_db;
    }
    let assets_db = resolve_repo_root().join("assets").join("dict.db");
    if assets_db.is_file() {
        return assets_db;
    }
    runtime_db
}

/// Returns the path to `lexicon.fst` (preferring `.word-gremlin/lexicon.fst`,
/// falling back to `<repo_root>/assets/lexicon.fst` for local dev).
#[must_use]
pub fn resolve_lexicon_fst_path() -> PathBuf {
    let runtime_fst = resolve_data_dir().join("lexicon.fst");
    if runtime_fst.is_file() {
        return runtime_fst;
    }
    let assets_fst = resolve_repo_root().join("assets").join("lexicon.fst");
    if assets_fst.is_file() {
        return assets_fst;
    }
    runtime_fst
}

/// Returns the ordered list of skin search directories (portable `skins/`, repo `assets/skins/`, then user `.word-gremlin/skins/`).
#[must_use]
pub fn resolve_skins_dirs() -> Vec<PathBuf> {
    let repo_root = resolve_repo_root();
    let mut dirs = vec![
        repo_root.join("skins"),
        repo_root.join("assets").join("skins"),
    ];
    let user_skins = resolve_data_dir().join("skins");
    if !dirs.contains(&user_skins) {
        dirs.push(user_skins);
    }
    dirs
}

/// Returns the runtime directory for the downloaded ONNX Runtime backend
/// (`<data_dir>/backends/onnxruntime`), mirroring `llama.cpp` sidecar binaries.
#[must_use]
pub fn resolve_onnx_runtime_dir() -> PathBuf {
    resolve_data_dir().join("backends").join("onnxruntime")
}

/// Resolves the Windows `onnxruntime.dll` binary from `<data_dir>/backends/onnxruntime/`
/// or alongside the executable (never stored in the repository).
#[must_use]
pub fn resolve_onnx_runtime_dll_path() -> Option<PathBuf> {
    let mut candidates = vec![resolve_onnx_runtime_dir().join("onnxruntime.dll")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        candidates.push(exe_dir.join("onnxruntime.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_unified_config() {
        let cfg = AppConfig::load(None).expect("config.default.json should load");
        assert_eq!(cfg.llm.host, "127.0.0.1");
        assert_eq!(cfg.llm.port.get(), 8088);
        assert!(cfg.llm.active_backend_config().is_ok());
    }

    #[test]
    fn config_default_json_has_zero_drift_from_schema_defaults() {
        let default_path = AppConfig::config_file_path();
        let raw_default: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(&default_path).expect("config.default.json readable"),
        )
        .expect("config.default.json valid JSON");
        let cfg = AppConfig::load(Some(&default_path)).expect("config.default.json should load");
        let serialized = serde_json::to_value(&cfg).expect("AppConfig serializes");
        assert_eq!(
            diff_json_values(&raw_default, &serialized),
            None,
            "config.default.json must cover every AppConfig field with zero drift"
        );

        // Every section Default impl must match config.default.json verbatim.
        assert_eq!(
            serde_json::to_value(ThemeColorConfig::default()).expect("theme default"),
            serde_json::to_value(&cfg.theme_color).expect("theme loaded"),
        );
        assert_eq!(
            serde_json::to_value(TtsConfig::default()).expect("tts default"),
            serde_json::to_value(&cfg.tts).expect("tts loaded"),
        );
        assert_eq!(
            serde_json::to_value(RadioConfig::default()).expect("radio default"),
            serde_json::to_value(&cfg.radio).expect("radio loaded"),
        );
        assert_eq!(
            serde_json::to_value(WeatherConfig::default()).expect("weather default"),
            serde_json::to_value(&cfg.weather).expect("weather loaded"),
        );
        assert_eq!(
            serde_json::to_value(ProofreadConfig::default()).expect("proofread default"),
            serde_json::to_value(&cfg.proofread).expect("proofread loaded"),
        );
        assert_eq!(
            serde_json::to_value(SmartRankingConfig::default()).expect("smart_ranking default"),
            serde_json::to_value(&cfg.proofread.smart_ranking).expect("smart_ranking loaded"),
        );
        assert_eq!(
            serde_json::to_value(OpenAiConfig::default()).expect("gemini default"),
            serde_json::to_value(&cfg.llm.gemini).expect("gemini loaded"),
        );
        assert_eq!(
            serde_json::to_value(default_openrouter_config()).expect("openrouter default"),
            serde_json::to_value(&cfg.llm.openrouter).expect("openrouter loaded"),
        );
        assert_eq!(
            serde_json::to_value(default_agnes_config()).expect("agnes default"),
            serde_json::to_value(&cfg.llm.agnes).expect("agnes loaded"),
        );
    }

    #[test]
    fn missing_config_fails_loudly() {
        let res = AppConfig::load(Some(Path::new("nonexistent_config_xyz.json")));
        assert!(res.is_err());
    }

    #[test]
    fn user_json_saves_sparse_overrides_with_timestamp() {
        let default_path = AppConfig::config_file_path();
        let raw_before = fs::read_to_string(&default_path).expect("default config readable");

        let dir = std::env::temp_dir().join(format!(
            "wg_user_cfg_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let user_path = dir.join("config.user.json");

        let mut cfg = AppConfig::load_with_user_overlay(&default_path, &user_path)
            .expect("default config should load");
        cfg.active_skin = "cybernetic".to_string();
        cfg.tts.enabled = true;
        cfg.save_to_user_path(&default_path, &user_path)
            .expect("config.user.json save should succeed");

        let raw_after = fs::read_to_string(&default_path).expect("default config readable");
        assert_eq!(
            raw_before, raw_after,
            "config.default.json must stay immutable"
        );

        let user_raw = fs::read_to_string(&user_path).expect("config.user.json should exist");
        let user_json: serde_json::Value =
            serde_json::from_str(&user_raw).expect("config.user.json should be valid JSON");
        assert!(user_json.get("saved_at").and_then(|v| v.as_str()).is_some());
        assert_eq!(user_json["active_skin"], "cybernetic");
        assert_eq!(user_json["tts"]["enabled"], true);
        assert!(user_json.get("hotkey").is_none(), "unchanged keys omitted");
        assert!(
            user_json["llm"].get("top_p").is_none(),
            "unchanged f32 defaults must not leak into config.user.json"
        );
        assert!(
            user_json.get("radio").is_none(),
            "legacy pianobar keys must not leak into config.user.json"
        );

        let reloaded = AppConfig::load_with_user_overlay(&default_path, &user_path)
            .expect("merged config should load");
        assert_eq!(reloaded.active_skin, "cybernetic");
        assert!(reloaded.tts.enabled);
        assert!(reloaded.saved_at.is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_paths_from_root_round_trips_config() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let paths = AppPaths::from_root(dir.path().to_path_buf());
        let default_raw = fs::read_to_string(AppConfig::config_file_path()).expect("read default");
        fs::write(&paths.default_config, default_raw).expect("write default");

        let mut cfg = AppConfig::load_from_paths(&paths).expect("load_from_paths");
        cfg.active_skin = "kitty".to_string();
        cfg.save_to_paths(&paths).expect("save_to_paths");

        let reloaded = AppConfig::load_from_paths(&paths).expect("reload");
        assert_eq!(reloaded.active_skin, "kitty");
    }

    #[test]
    fn validated_newtypes_enforce_bounds_and_voice_precedence() {
        assert!(Port::new(0).is_none());
        assert_eq!(Port::new(8088).expect("valid port").get(), 8088);
        assert_eq!(HueDegrees::new(361).get(), 1);
        assert_eq!(SaturationPercent::new(201).get(), 100);
        assert_eq!(ValuePercent::new(10).get(), 20);
        assert_eq!(ValuePercent::new(201).get(), 100);
        assert_eq!(IdleSeconds::new(0).get(), 10);
        assert_eq!(CycleSeconds::new(5).get(), 10);
        assert_eq!(CycleSeconds::new(700).get(), 600);
    }

    #[test]
    fn voice_and_mcp_tool_precedence() {
        let mut tts = TtsConfig::default();
        assert_eq!(
            tts.resolve_voice("gremlin", Some("skin_voice")),
            "skin_voice"
        );
        tts.skin_voices
            .insert("gremlin".to_string(), "custom_voice".to_string());
        assert_eq!(
            tts.resolve_voice("gremlin", Some("skin_voice")),
            "custom_voice"
        );

        let mut mcp = McpConfig {
            enabled: true,
            allow_web: false,
            config_path: String::new(),
            disabled_tools: vec!["notes_append".to_string()],
            disabled_servers: Vec::new(),
        };
        assert!(mcp.is_tool_enabled("dict_lookup"));
        assert!(!mcp.is_tool_enabled("web_dict_lookup"));
        assert!(!mcp.is_tool_enabled("notes_append"));
        mcp.disabled_tools
            .push("gremlin_tools::get_current_weather".to_string());
        assert!(!mcp.is_tool_enabled("get_current_weather"));
        mcp.allow_web = true;
        assert!(mcp.is_tool_enabled("web_dict_lookup"));
        assert!(!mcp.is_tool_enabled("get_current_weather"));
    }

    #[test]
    fn api_keys_persist_encrypted_in_hash_not_user_json() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let default_path = AppConfig::config_file_path();
        let user_path = dir.path().join("config.user.json");
        let hash_path = dir.path().join("api_keys.hash");

        let mut cfg = AppConfig::load_with_user_overlay(&default_path, &user_path)
            .expect("load default config");
        cfg.llm.gemini.api_key = "AIza-encrypted-secret".to_string();
        cfg.llm.openrouter.api_key = "sk-or-encrypted".to_string();
        cfg.llm.agnes.api_key = "agnes-encrypted".to_string();
        cfg.save_to_user_path(&default_path, &user_path)
            .expect("save config with encrypted keys");

        let user_raw = fs::read_to_string(&user_path).expect("read config.user.json");
        assert!(!user_raw.contains("AIza-encrypted-secret"));
        assert!(!user_raw.contains("sk-or-encrypted"));
        assert!(!user_raw.contains("agnes-encrypted"));

        let hash_raw = fs::read_to_string(&hash_path).expect("read api_keys.hash");
        assert!(hash_raw.starts_with("WGPH1:"));
        assert!(!hash_raw.contains("AIza-encrypted-secret"));
        assert!(!hash_raw.contains("sk-or-encrypted"));
        assert!(!hash_raw.contains("agnes-encrypted"));

        let reloaded = AppConfig::load_with_user_overlay(&default_path, &user_path)
            .expect("reload encrypted keys");
        assert_eq!(reloaded.llm.gemini.api_key, "AIza-encrypted-secret");
        assert_eq!(reloaded.llm.openrouter.api_key, "sk-or-encrypted");
        assert_eq!(reloaded.llm.agnes.api_key, "agnes-encrypted");
    }
}
