/*
######################################################
||                                                  ||
||  File:       config.rs                           ||
||  Abstract:   Persistent app config schema.       ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Persistent application configuration and path resolution.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MascotPosition {
    pub x: i32,
    pub y: i32,
}

fn default_theme_hue() -> u16 {
    199
}

fn default_theme_saturation() -> u8 {
    78
}

fn default_theme_value() -> u8 {
    90
}

fn default_theme_cycle_seconds() -> u32 {
    20
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeColorConfig {
    #[serde(default)]
    pub hue_cycle: bool,
    #[serde(default)]
    pub custom_enabled: bool,
    #[serde(default = "default_theme_hue")]
    pub hue: u16,
    #[serde(default = "default_theme_saturation")]
    pub saturation: u8,
    #[serde(default = "default_theme_value")]
    pub value: u8,
    #[serde(default = "default_theme_cycle_seconds")]
    pub cycle_seconds: u32,
}

impl Default for ThemeColorConfig {
    fn default() -> Self {
        Self {
            hue_cycle: false,
            custom_enabled: false,
            hue: default_theme_hue(),
            saturation: default_theme_saturation(),
            value: default_theme_value(),
            cycle_seconds: default_theme_cycle_seconds(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerBackendConfig {
    pub server_exe: String,
    pub n_gpu_layers: u32,
}

fn default_llm_provider() -> String {
    "local".to_string()
}

fn default_llm_temperature() -> f32 {
    0.3
}

fn default_llm_top_k() -> u32 {
    40
}

fn default_llm_top_p() -> f32 {
    0.9
}

fn default_llm_local_max_tokens() -> u32 {
    512
}

fn default_openai_base_url() -> String {
    "https://generativelanguage.googleapis.com/v1beta/openai".to_string()
}

fn default_openai_model() -> String {
    "gemini-3.5-flash-lite".to_string()
}

fn default_openai_api_key_env() -> String {
    "GEMINI_API_KEY".to_string()
}

fn default_remote_max_tokens() -> u32 {
    1024
}

fn default_accept_hotkey() -> String {
    "CommandOrControl+Shift+A".to_string()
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
        Self {
            base_url: default_openai_base_url(),
            model: default_openai_model(),
            api_key_env: default_openai_api_key_env(),
            api_key: String::new(),
            temperature: 1.0,
            top_k: 40,
            top_p: 0.95,
            max_tokens: default_remote_max_tokens(),
            extra_headers: HashMap::new(),
        }
    }
}

pub fn default_openrouter_config() -> OpenAiConfig {
    let mut extra_headers = HashMap::new();
    extra_headers.insert("X-Title".to_string(), "Word Gremlin".to_string());
    OpenAiConfig {
        base_url: "https://openrouter.ai/api/v1".to_string(),
        model: "openrouter/free".to_string(),
        api_key_env: "OPENROUTER_API_KEY".to_string(),
        api_key: String::new(),
        temperature: 0.4,
        top_k: 40,
        top_p: 0.95,
        max_tokens: 2048,
        extra_headers,
    }
}

pub fn default_agnes_config() -> OpenAiConfig {
    OpenAiConfig {
        base_url: "https://apihub.agnes-ai.com/v1".to_string(),
        model: "agnes-3.0-flash".to_string(),
        api_key_env: "AGNES_API_KEY".to_string(),
        api_key: String::new(),
        temperature: 0.3,
        top_k: 40,
        top_p: 0.9,
        max_tokens: 2048,
        extra_headers: HashMap::new(),
    }
}

impl OpenAiConfig {
    pub fn resolve_api_key(&self) -> Result<(String, String), String> {
        let env_name = self.api_key_env.trim();
        if !env_name.is_empty() {
            if let Ok(val) = std::env::var(env_name) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok((trimmed.to_string(), format!("env:{env_name}")));
                }
            }
        }
        let inline = self.api_key.trim();
        if !inline.is_empty() {
            return Ok((inline.to_string(), "config".to_string()));
        }
        Err(format!(
            "API key missing: set environment variable '{}' or enter it in Settings -> LLM & Models",
            if env_name.is_empty() { "API_KEY" } else { env_name }
        ))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmConfig {
    pub enabled: bool,
    #[serde(default = "default_llm_provider")]
    pub provider: String,
    pub host: String,
    pub port: u16,
    pub ctx_size: u32,
    pub idle_unload_seconds: u64,
    #[serde(default = "default_llm_temperature")]
    pub temperature: f32,
    #[serde(default = "default_llm_top_k")]
    pub top_k: u32,
    #[serde(default = "default_llm_top_p")]
    pub top_p: f32,
    #[serde(default = "default_llm_local_max_tokens")]
    pub max_tokens: u32,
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
    pub fn active_backend_config(&self) -> Result<&ServerBackendConfig, String> {
        self.backends.get(&self.active_backend).ok_or_else(|| {
            let keys: Vec<&str> = self.backends.keys().map(String::as_str).collect();
            format!(
                "llm.active_backend '{}' not found in config.default.json (available: {:?})",
                self.active_backend, keys
            )
        })
    }

    pub fn resolved_models_dir(&self) -> PathBuf {
        if let Ok(env_dir) = std::env::var("WORD_GREMLIN_MODELS_DIR") {
            let trimmed = env_dir.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                return if p.is_absolute() {
                    p
                } else {
                    resolve_repo_root().join(p)
                };
            }
        }
        let p = Path::new(&self.models_dir);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            resolve_repo_root().join(p)
        }
    }

    pub fn resolved_server_exe(&self) -> Result<(PathBuf, u32), String> {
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

    pub fn active_remote_config(&self) -> Option<(&'static str, &OpenAiConfig)> {
        match self.provider.trim().to_ascii_lowercase().as_str() {
            "openrouter" => Some(("openrouter", &self.openrouter)),
            "agnes" => Some(("agnes", &self.agnes)),
            "gemini" => Some(("gemini", &self.gemini)),
            _ => None,
        }
    }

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
    pub fn is_server_enabled(&self, server_name: &str) -> bool {
        !self
            .disabled_servers
            .iter()
            .any(|s| s.eq_ignore_ascii_case(server_name))
    }

    pub fn is_tool_enabled(&self, tool_name: &str) -> bool {
        if !self.enabled {
            return false;
        }
        if !self.allow_web && matches!(tool_name, "web_dict_lookup" | "wiki_lookup") {
            return false;
        }
        !self
            .disabled_tools
            .iter()
            .any(|t| t.eq_ignore_ascii_case(tool_name))
    }
}

fn default_tts_model() -> String {
    "english_18m_refl_2026-10".to_string()
}

fn default_tts_quant() -> String {
    "q8_0".to_string()
}

fn default_tts_lang() -> String {
    "en".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub auto_speak: bool,
    #[serde(default = "default_tts_model")]
    pub model: String,
    #[serde(default = "default_tts_quant")]
    pub quant: String,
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
        Self {
            enabled: false,
            auto_speak: false,
            model: default_tts_model(),
            quant: default_tts_quant(),
            skin_voices: HashMap::new(),
            lang: default_tts_lang(),
            speed: None,
            temperature: None,
            sampler_decode_steps: None,
            noise_clamp: None,
            eos_threshold: None,
        }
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

fn default_true() -> bool {
    true
}

fn default_radio_provider() -> String {
    "pandora".to_string()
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
        Self {
            enabled: false,
            provider: default_radio_provider(),
            default_station: String::new(),
            autostart: false,
            squelch_on_speak: true,
        }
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
}

fn current_utc_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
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
    let year = y + if m <= 2 { 1 } else { 0 };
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
        _ => val.clone(),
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
            if let (Some(fa), Some(fb)) = (a.as_f64(), b.as_f64()) {
                if (fa - fb).abs() < 1e-6 {
                    return None;
                }
            }
            Some(clean_json_float(current_val))
        }
        (serde_json::Value::Object(def_map), serde_json::Value::Object(cur_map)) => {
            let mut out = serde_json::Map::new();
            for (k, cur_v) in cur_map {
                match def_map.get(k) {
                    Some(def_v) => {
                        if let Some(diff_v) = diff_json_values(def_v, cur_v) {
                            out.insert(k.clone(), diff_v);
                        }
                    }
                    None => {
                        out.insert(k.clone(), clean_json_float(cur_v));
                    }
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
    pub fn config_file_path() -> PathBuf {
        resolve_repo_root().join("config.default.json")
    }

    pub fn user_config_file_path() -> PathBuf {
        resolve_data_dir().join("config.user.json")
    }

    /// Load configuration from `config.default.json` overlaid with `.word-gremlin/config.user.json`,
    /// or strictly from an explicit path when provided.
    pub fn load(path: Option<&Path>) -> Result<Self, String> {
        if let Some(explicit) = path {
            if !explicit.is_file() {
                return Err(format!(
                    "Required configuration file not found at {}",
                    explicit.display()
                ));
            }
            let raw = fs::read_to_string(explicit)
                .map_err(|e| format!("Failed to read config {}: {e}", explicit.display()))?;
            return serde_json::from_str(&raw)
                .map_err(|e| format!("Failed to parse config {}: {e}", explicit.display()));
        }

        let default_path = Self::config_file_path();
        let user_path = Self::user_config_file_path();
        Self::load_with_user_overlay(&default_path, &user_path)
    }

    fn load_with_user_overlay(default_path: &Path, user_path: &Path) -> Result<Self, String> {
        if !default_path.is_file() {
            return Err(format!(
                "Required configuration file not found at {}",
                default_path.display()
            ));
        }
        let raw_default = fs::read_to_string(default_path)
            .map_err(|e| format!("Failed to read config {}: {e}", default_path.display()))?;
        let mut merged: serde_json::Value = serde_json::from_str(&raw_default)
            .map_err(|e| format!("Failed to parse config {}: {e}", default_path.display()))?;

        if user_path.is_file() {
            let raw_user = fs::read_to_string(user_path)
                .map_err(|e| format!("Failed to read user config {}: {e}", user_path.display()))?;
            let user_val: serde_json::Value = serde_json::from_str(&raw_user)
                .map_err(|e| format!("Failed to parse user config {}: {e}", user_path.display()))?;
            merge_json_values(&mut merged, &user_val);
        }

        serde_json::from_value(merged)
            .map_err(|e| format!("Failed to deserialize merged config: {e}"))
    }

    /// Persist user overrides (settings differing from `config.default.json`) to
    /// `.word-gremlin/config.user.json` with a `saved_at` UTC timestamp, leaving `config.default.json`
    /// untouched.
    pub fn save(&self) -> Result<(), String> {
        let default_path = Self::config_file_path();
        let user_path = Self::user_config_file_path();
        self.save_to_user_path(&default_path, &user_path)
    }

    fn save_to_user_path(&self, default_path: &Path, user_path: &Path) -> Result<(), String> {
        let current_val =
            serde_json::to_value(self).map_err(|e| format!("Failed to serialize config: {e}"))?;

        let diff_val = if default_path.is_file() {
            let raw_default = fs::read_to_string(default_path)
                .map_err(|e| format!("Failed to read config {}: {e}", default_path.display()))?;
            let default_val: serde_json::Value = serde_json::from_str(&raw_default)
                .map_err(|e| format!("Failed to parse config {}: {e}", default_path.display()))?;
            diff_json_values(&default_val, &current_val)
                .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()))
        } else {
            current_val
        };

        let mut out_map = match diff_val {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        out_map.insert(
            "saved_at".to_string(),
            serde_json::Value::String(current_utc_iso8601()),
        );

        if let Some(parent) = user_path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Failed to create config directory {}: {e}",
                    parent.display()
                )
            })?;
        }
        let json = serde_json::to_string_pretty(&serde_json::Value::Object(out_map))
            .map_err(|e| format!("Failed to serialize user config: {e}"))?;
        let tmp_path = user_path.with_extension("json.tmp");
        fs::write(&tmp_path, format!("{json}\n"))
            .map_err(|e| format!("Failed to write {}: {e}", tmp_path.display()))?;
        fs::rename(&tmp_path, user_path)
            .map_err(|e| format!("Failed to finalize {}: {e}", user_path.display()))
    }
}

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
/// then walking up from current_dir or current_exe.
pub fn resolve_repo_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            if exe_dir.join("config.default.json").is_file() && exe_dir.join("skins").is_dir() {
                return exe_dir.to_path_buf();
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for ancestor in cwd.ancestors() {
            if ancestor.join("config.default.json").is_file() || ancestor.join("skins").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            if ancestor.join("config.default.json").is_file() || ancestor.join("skins").is_dir() {
                return ancestor.to_path_buf();
            }
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Resolve the `.word-gremlin` data directory.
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

pub fn resolve_dict_db_path() -> PathBuf {
    resolve_data_dir().join("dict.db")
}

pub fn resolve_lexicon_fst_path() -> PathBuf {
    resolve_data_dir().join("lexicon.fst")
}

pub fn resolve_skins_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![resolve_repo_root().join("skins")];
    let user_skins = resolve_data_dir().join("skins");
    if user_skins != dirs[0] {
        dirs.push(user_skins);
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_unified_config() {
        let cfg = AppConfig::load(None).expect("config.default.json should load");
        assert_eq!(cfg.llm.host, "127.0.0.1");
        assert_eq!(cfg.llm.port, 8088);
        assert!(cfg.llm.active_backend_config().is_ok());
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
                .map(|d| d.as_nanos())
                .unwrap_or(0)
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
}
