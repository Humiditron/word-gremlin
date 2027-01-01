/*
######################################################
||                                                  ||
||  File:       llm.rs                              ||
||  Abstract:   LLM & model management IPC.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for LLM chat, sidecar control, and model downloads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::AppState;
use crate::commands::tts::is_active_voice_expressive;
use crate::config::{self, AppConfig, LlmConfig, OpenAiConfig, Port};
use crate::sidecar::{self, ChatReply, ModelProfileStatus, RemoteModelInfo, SidecarStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteProviderDto {
    pub base_url: String,
    pub model: String,
    pub api_key_env: String,
    pub api_key: String,
    pub temperature: f32,
    pub top_k: u32,
    pub top_p: f32,
    pub max_tokens: u32,
    pub has_env_key: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalBackendDto {
    pub name: String,
    pub server_exe: String,
    pub n_gpu_layers: u32,
    pub version: String,
    pub available: bool,
    pub installable: bool,
    pub configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmSettingsDto {
    pub provider: String,
    pub active_backend: String,
    pub backends: Vec<LocalBackendDto>,
    pub active_model_filename: String,
    pub port: u16,
    pub extra_args: String,
    pub idle_unload_enabled: bool,
    pub temperature: f32,
    pub top_k: u32,
    pub top_p: f32,
    pub max_tokens: u32,
    pub thinking_enabled: bool,
    pub reasoning_budget: u32,
    pub remotes: HashMap<String, RemoteProviderDto>,
}

fn build_remote_dto(remote: &config::OpenAiConfig) -> RemoteProviderDto {
    let env_name = remote.api_key_env.trim();
    let has_env_key =
        !env_name.is_empty() && std::env::var(env_name).is_ok_and(|v| !v.trim().is_empty());
    RemoteProviderDto {
        base_url: remote.base_url.clone(),
        model: remote.model.clone(),
        api_key_env: remote.api_key_env.clone(),
        api_key: remote.api_key.clone(),
        temperature: remote.temperature,
        top_k: remote.top_k,
        top_p: remote.top_p,
        max_tokens: remote.max_tokens,
        has_env_key,
    }
}

fn backend_version_cache() -> &'static Mutex<HashMap<PathBuf, String>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn invalidate_backend_version_cache(exe_path: &Path) {
    if let Ok(mut guard) = backend_version_cache().lock() {
        guard.remove(exe_path);
    }
}

fn resolve_backend_version(saved_version: &str, exe_path: &Path) -> String {
    let trimmed = saved_version.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(guard) = backend_version_cache().lock()
        && let Some(cached) = guard.get(exe_path)
    {
        return cached.clone();
    }
    let probed = probe_llama_server_version(exe_path).unwrap_or_default();
    if let Ok(mut guard) = backend_version_cache().lock() {
        guard.insert(exe_path.to_path_buf(), probed.clone());
    }
    probed
}

const VERSION_PROBE_TIMEOUT_MS: u64 = 3_000;
const VERSION_PROBE_POLL_MS: u64 = 20;

fn probe_llama_server_version(exe_path: &Path) -> Option<String> {
    let mut cmd = Command::new(exe_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let deadline = Instant::now() + Duration::from_millis(VERSION_PROBE_TIMEOUT_MS);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(VERSION_PROBE_POLL_MS));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    parse_llama_version_output(&combined)
}

fn parse_llama_version_output(text: &str) -> Option<String> {
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(idx) = lower.find("version:") {
            let after = line.get(idx + "version:".len()..)?.trim();
            let token = after.split_whitespace().next()?;
            let digits = token.trim_start_matches('b');
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("b{digits}"));
            }
        }
    }
    None
}

/// Builds a frontend-ready [`LlmSettingsDto`] snapshot from `cfg`, including environment-key status and available local backends.
#[must_use]
pub fn build_llm_settings_dto(cfg: &AppConfig) -> LlmSettingsDto {
    let mut remotes = HashMap::new();
    remotes.insert(
        "openrouter".to_string(),
        build_remote_dto(&cfg.llm.openrouter),
    );
    remotes.insert("agnes".to_string(), build_remote_dto(&cfg.llm.agnes));
    remotes.insert("gemini".to_string(), build_remote_dto(&cfg.llm.gemini));
    let mut backends: Vec<LocalBackendDto> = cfg
        .llm
        .backends
        .iter()
        .map(|(name, b)| {
            let resolved = config::resolve_server_exe_path(&b.server_exe);
            let available = !b.server_exe.trim().is_empty() && resolved.is_file();
            let version = if available {
                resolve_backend_version(&b.version, &resolved)
            } else {
                b.version.clone()
            };
            LocalBackendDto {
                name: name.clone(),
                server_exe: b.server_exe.clone(),
                n_gpu_layers: b.n_gpu_layers,
                version,
                available,
                installable: sidecar::BACKEND_PRESETS.iter().any(|p| p.name == name),
                configured: true,
            }
        })
        .collect();
    for preset in sidecar::BACKEND_PRESETS {
        if !cfg.llm.backends.contains_key(preset.name) {
            backends.push(LocalBackendDto {
                name: preset.name.to_string(),
                server_exe: String::new(),
                n_gpu_layers: preset.n_gpu_layers,
                version: String::new(),
                available: false,
                installable: true,
                configured: false,
            });
        }
    }
    backends.sort_by(|a, b| {
        b.available
            .cmp(&a.available)
            .then_with(|| b.configured.cmp(&a.configured))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
    });
    LlmSettingsDto {
        provider: cfg.llm.provider.clone(),
        active_backend: cfg.llm.active_backend.clone(),
        backends,
        active_model_filename: cfg.llm.model_filename.clone(),
        port: cfg.llm.port.get(),
        extra_args: cfg.llm.extra_args.clone(),
        idle_unload_enabled: cfg.llm.idle_unload_enabled,
        temperature: cfg.llm.temperature,
        top_k: cfg.llm.top_k,
        top_p: cfg.llm.top_p,
        max_tokens: cfg.llm.max_tokens,
        thinking_enabled: cfg.llm.thinking_enabled,
        reasoning_budget: cfg.llm.reasoning_budget,
        remotes,
    }
}

/// Sends a user `prompt` (with optional `system_prompt` override) through the LLM sidecar/remote chat loop.
///
/// # Errors
///
/// Returns an error if the configured provider/backend is invalid, the sidecar fails to start, or the chat completion request fails.
#[tauri::command]
pub async fn chat_send(
    state: State<'_, AppState>,
    prompt: String,
    system_prompt: Option<String>,
) -> Result<ChatReply, String> {
    let sys = system_prompt.unwrap_or_else(|| {
        "You are Pixel Word Gremlin, a crisp, helpful desktop writing co-pilot.".to_string()
    });
    let (tts_enabled, expressive_enabled) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (cfg.tts.enabled, cfg.tts.expressive_enabled)
    };
    let expressive_prosody =
        tts_enabled && expressive_enabled && is_active_voice_expressive(&state).unwrap_or(false);
    state
        .sidecar
        .chat_completion(&prompt, &sys, expressive_prosody)
        .await
        .map_err(|e| e.to_string())
}

/// Returns the current health and configuration status of the LLM sidecar.
///
/// # Errors
///
/// Currently infallible; returns `Result` to satisfy the Tauri command signature.
#[tauri::command]
pub async fn sidecar_status(state: State<'_, AppState>) -> Result<SidecarStatus, String> {
    Ok(state.sidecar.status().await)
}

/// Rewrites or fixes `text` using the active LLM provider without tool calls.
///
/// # Errors
///
/// Returns an error if the configured provider/backend fails or returns an empty/invalid response.
#[tauri::command]
pub async fn smart_fix_text(state: State<'_, AppState>, text: String) -> Result<String, String> {
    state
        .sidecar
        .smart_fix(&text)
        .await
        .map_err(|e| e.to_string())
}

/// Returns the current LLM provider, sampling parameters, and backend status.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_llm_settings(state: State<'_, AppState>) -> Result<LlmSettingsDto, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(build_llm_settings_dto(&cfg))
}

/// Request payload for [`save_llm_settings`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveLlmSettingsRequest {
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub active_backend: Option<String>,
    pub port: Option<u16>,
    pub extra_args: Option<String>,
    pub idle_unload_enabled: Option<bool>,
    pub temperature: Option<f32>,
    pub top_k: Option<u32>,
    pub top_p: Option<f32>,
    pub max_tokens: Option<u32>,
    pub thinking_enabled: Option<bool>,
    pub reasoning_budget: Option<u32>,
}

/// Validates and persists updated LLM provider, endpoint, API key, and sampling settings.
///
/// # Errors
///
/// Returns an error if `provider`, `active_backend`, `port`, or `extra_args` is invalid, the config mutex is poisoned, saving config fails, or updating the sidecar fails.
#[tauri::command]
pub async fn save_llm_settings(
    state: State<'_, AppState>,
    request: SaveLlmSettingsRequest,
) -> Result<LlmSettingsDto, String> {
    let SaveLlmSettingsRequest {
        provider,
        base_url,
        model,
        api_key,
        active_backend,
        port,
        extra_args,
        idle_unload_enabled,
        temperature,
        top_k,
        top_p,
        max_tokens,
        thinking_enabled,
        reasoning_budget,
    } = request;
    let clean_provider = provider.trim().to_ascii_lowercase();
    if !matches!(
        clean_provider.as_str(),
        "local" | "openrouter" | "agnes" | "gemini"
    ) {
        return Err(format!(
            "Invalid llm.provider '{provider}' (expected 'local', 'openrouter', 'agnes', or 'gemini')"
        ));
    }
    let validated_port = match port {
        Some(raw_port) => Some(
            Port::new(raw_port)
                .ok_or_else(|| "Invalid llama-server port (expected 1-65535)".to_string())?,
        ),
        None => None,
    };
    let validated_extra_args = match extra_args {
        Some(raw) => {
            let trimmed = raw.trim();
            sidecar::parse_extra_llama_args(trimmed).map_err(|e| e.to_string())?;
            Some(trimmed.to_string())
        }
        None => None,
    };
    let sampling = SamplingOverrides {
        temperature,
        top_k,
        top_p,
        max_tokens,
        thinking_enabled,
        reasoning_budget,
    };
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.llm.provider.clone_from(&clean_provider);
        apply_active_backend(&mut cfg, active_backend.as_deref())?;
        if let Some(enabled) = idle_unload_enabled {
            cfg.llm.idle_unload_enabled = enabled;
        }
        if let Some(remote) = cfg.llm.remote_config_mut(&clean_provider) {
            apply_remote_llm_settings(remote, &base_url, &model, &api_key, sampling);
        } else {
            apply_local_llm_settings(&mut cfg.llm, validated_port, validated_extra_args, sampling);
        }
        cfg.clone()
    };
    let cfg_for_worker = updated.clone();
    let sidecar = std::sync::Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || {
        cfg_for_worker.save().map_err(|e| e.to_string())?;
        sidecar
            .update_config(cfg_for_worker)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Save LLM settings task failed: {e}"))??;
    Ok(build_llm_settings_dto(&updated))
}

#[derive(Debug, Clone, Copy)]
struct SamplingOverrides {
    temperature: Option<f32>,
    top_k: Option<u32>,
    top_p: Option<f32>,
    max_tokens: Option<u32>,
    thinking_enabled: Option<bool>,
    reasoning_budget: Option<u32>,
}

fn apply_active_backend(cfg: &mut AppConfig, active_backend: Option<&str>) -> Result<(), String> {
    let Some(clean_backend) = active_backend.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if !cfg.llm.backends.contains_key(clean_backend) {
        let available: Vec<&str> = cfg.llm.backends.keys().map(String::as_str).collect();
        return Err(format!(
            "Invalid llm.active_backend '{clean_backend}' (available: {available:?})"
        ));
    }
    cfg.llm.active_backend = clean_backend.to_string();
    Ok(())
}

fn apply_remote_llm_settings(
    remote: &mut OpenAiConfig,
    base_url: &str,
    model: &str,
    api_key: &str,
    sampling: SamplingOverrides,
) {
    if !base_url.trim().is_empty() {
        remote.base_url = base_url.trim().to_string();
    }
    if !model.trim().is_empty() {
        remote.model = model.trim().to_string();
    }
    remote.api_key = api_key.trim().to_string();
    if let Some(temp) = sampling.temperature.filter(|v| v.is_finite()) {
        remote.temperature = temp.clamp(0.0, 2.0);
    }
    if let Some(k) = sampling.top_k {
        remote.top_k = k.clamp(1, 200);
    }
    if let Some(p) = sampling.top_p.filter(|v| v.is_finite()) {
        remote.top_p = p.clamp(0.05, 1.0);
    }
    if let Some(mt) = sampling.max_tokens {
        remote.max_tokens = mt.clamp(64, 8192);
    }
}

fn apply_local_llm_settings(
    llm: &mut LlmConfig,
    port: Option<Port>,
    extra_args: Option<String>,
    sampling: SamplingOverrides,
) {
    if let Some(p) = port {
        llm.port = p;
    }
    if let Some(args) = extra_args {
        llm.extra_args = args;
    }
    if let Some(temp) = sampling.temperature.filter(|v| v.is_finite()) {
        llm.temperature = temp.clamp(0.0, 2.0);
    }
    if let Some(k) = sampling.top_k {
        llm.top_k = k.clamp(1, 200);
    }
    if let Some(p) = sampling.top_p.filter(|v| v.is_finite()) {
        llm.top_p = p.clamp(0.05, 1.0);
    }
    if let Some(mt) = sampling.max_tokens {
        llm.max_tokens = mt.clamp(64, 8192);
    }
    if let Some(enabled) = sampling.thinking_enabled {
        llm.thinking_enabled = enabled;
    }
    if let Some(budget) = sampling.reasoning_budget {
        llm.reasoning_budget = budget.min(2048);
    }
}

/// Queries the configured remote OpenAI-compatible provider for available models.
///
/// # Errors
///
/// Returns an error if the provider is unsupported, credentials/base URL are invalid, or the HTTP request fails.
#[tauri::command]
#[expect(
    clippy::too_many_arguments,
    reason = "Tauri IPC command preserves flat JSON argument wire contract"
)]
pub async fn list_remote_models(
    state: State<'_, AppState>,
    provider: String,
    base_url: Option<String>,
    api_key: Option<String>,
    free_only: bool,
    chat_only: Option<bool>,
) -> Result<Vec<RemoteModelInfo>, String> {
    state
        .sidecar
        .list_remote_models(
            &provider,
            base_url.as_deref(),
            api_key.as_deref(),
            free_only,
            chat_only.unwrap_or(true),
        )
        .await
        .map_err(|e| e.to_string())
}

/// Lists curated local GGUF model profiles and whether each is already downloaded.
///
/// # Errors
///
/// Returns an error if inspecting the models directory fails.
#[tauri::command]
pub async fn list_model_profiles(
    state: State<'_, AppState>,
) -> Result<Vec<ModelProfileStatus>, String> {
    let sidecar = std::sync::Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || sidecar.list_model_profiles().map_err(|e| e.to_string()))
        .await
        .map_err(|e| format!("List model profiles task failed: {e}"))?
}

/// Selects or downloads a curated GGUF `profile_key`, switches the provider to `local`, and persists config.
///
/// # Errors
///
/// Returns an error if the profile is unknown, downloading/verifying the model fails, the config mutex is poisoned, saving config fails, or updating the sidecar fails.
#[tauri::command]
pub async fn select_or_download_model(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    profile_key: String,
) -> Result<LlmSettingsDto, String> {
    let filename = state
        .sidecar
        .download_model_profile(&profile_key, &app)
        .await
        .map_err(|e| e.to_string())?;
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.llm.provider = "local".to_string();
        cfg.llm.model_filename = filename;
        cfg.save().map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state
        .sidecar
        .update_config(updated.clone())
        .map_err(|e| e.to_string())?;
    Ok(build_llm_settings_dto(&updated))
}

/// Downloads and installs a `llama.cpp` backend preset, activates it, and persists config.
///
/// # Errors
///
/// Returns an error if `backend_name` is unknown, downloading/extracting the backend fails, the config mutex is poisoned, saving config fails, or updating the sidecar fails.
#[tauri::command]
pub async fn install_llama_backend(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    backend_name: String,
) -> Result<LlmSettingsDto, String> {
    let clean_name = backend_name.trim().to_string();
    let (server_exe, n_gpu_layers, tag) = state
        .sidecar
        .install_llama_backend(&clean_name, &app)
        .await
        .map_err(|e| e.to_string())?;
    invalidate_backend_version_cache(&config::resolve_server_exe_path(&server_exe));
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.llm.backends.insert(
            clean_name.clone(),
            config::ServerBackendConfig {
                server_exe,
                n_gpu_layers,
                version: tag,
            },
        );
        cfg.llm.active_backend = clean_name;
        cfg.llm.provider = "local".to_string();
        cfg.save().map_err(|e| e.to_string())?;
        cfg.clone()
    };
    state
        .sidecar
        .update_config(updated.clone())
        .map_err(|e| e.to_string())?;
    Ok(build_llm_settings_dto(&updated))
}

/// Stops the local `llama-server` sidecar process if it is currently running.
///
/// # Errors
///
/// Currently infallible; returns `Result` to satisfy the Tauri command signature.
#[tauri::command]
pub async fn sidecar_stop(state: State<'_, AppState>) -> Result<(), String> {
    let sidecar = Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || {
        sidecar.stop();
    })
    .await
    .map_err(|e| format!("Sidecar stop task failed: {e}"))?;
    Ok(())
}

/// Toggles whether multi-turn chat history is persisted in the sidecar and returns the resulting state.
#[tauri::command]
pub fn set_chat_context(state: State<'_, AppState>, enabled: bool) -> bool {
    state.sidecar.set_persist_context(enabled);
    state.sidecar.is_persist_context()
}

/// Clears all retained chat history in the LLM sidecar.
#[tauri::command]
pub fn clear_chat_history(state: State<'_, AppState>) {
    state.sidecar.clear_chat_history();
}

/// Removes a specific message matching `role` and `content` from the sidecar chat history.
#[tauri::command]
pub fn delete_chat_message(state: State<'_, AppState>, role: String, content: String) {
    state.sidecar.delete_chat_message(&role, &content);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_llm_settings_dto_populates_remotes_and_presets() {
        let cfg = AppConfig::load(None).expect("load default config");
        let dto = build_llm_settings_dto(&cfg);
        assert!(dto.remotes.contains_key("openrouter"));
        assert!(dto.remotes.contains_key("agnes"));
        assert!(dto.remotes.contains_key("gemini"));
        assert!(!dto.backends.is_empty());
    }
}
