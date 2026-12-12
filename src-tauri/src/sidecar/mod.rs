/*
######################################################
||                                                  ||
||  File:       mod.rs                              ||
||  Abstract:   Sidecar supervisor & logger.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Sidecar LLM supervisor, MCP tool-call logging, and idle reaper.

use crate::config::{resolve_data_dir, AppConfig};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use thiserror::Error;

pub mod chat;
pub mod installer;
pub mod mcp;
pub mod process;

pub use self::installer::{ModelProfileStatus, BACKEND_PRESETS};
pub use self::mcp::{add_user_mcp_server, remove_user_mcp_server, McpOverview, McpSessionPool};
pub use self::process::validate_gguf_file;

/// Errors returned by [`SidecarSupervisor`] configuration and lifecycle operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SidecarError {
    #[error("sidecar lock poisoned: {0}")]
    LockPoisoned(&'static str),
    #[error("failed to materialize MCP runtime config: {0}")]
    McpMaterialize(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarPreflight {
    pub server_exe: PathBuf,
    pub n_gpu_layers: u32,
    pub model_path: PathBuf,
    pub mcp_config_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarStatus {
    pub running: bool,
    pub healthy: bool,
    pub model_name: String,
    pub endpoint: String,
    pub idle_seconds: Option<u64>,
    pub preflight_ok: bool,
    pub preflight_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub timestamp_ms: u128,
    pub source: String,
    pub tool_name: String,
    pub arguments: Value,
    pub elapsed_ms: u128,
    pub ok: bool,
    pub output_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteModelInfo {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_parameters: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_top_p: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_top_k: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_completion_tokens: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatReply {
    pub content: String,
    pub used_mcp_tools: bool,
    pub tool_calls: Vec<ToolCallRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
}

pub(crate) struct RunningSidecar {
    pub child: Child,
    pub last_active: Instant,
    pub model_name: String,
}

pub struct SidecarSupervisor {
    pub(crate) config: Mutex<AppConfig>,
    pub(crate) allow_web: AtomicBool,
    pub(crate) persist_context: AtomicBool,
    pub(crate) chat_history: Mutex<Vec<(String, String)>>,
    pub(crate) state: Mutex<Option<RunningSidecar>>,
    pub(crate) mcp_pool: Arc<McpSessionPool>,
    pub(crate) http: reqwest::Client,
}

impl SidecarSupervisor {
    #[must_use]
    pub fn new(config: AppConfig) -> Self {
        let allow_web = AtomicBool::new(config.mcp.allow_web);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config: Mutex::new(config),
            allow_web,
            persist_context: AtomicBool::new(true),
            chat_history: Mutex::new(Vec::new()),
            state: Mutex::new(None),
            mcp_pool: Arc::new(McpSessionPool::new()),
            http,
        }
    }

    pub(crate) fn config_snapshot(&self) -> Result<AppConfig, String> {
        self.config
            .lock()
            .map(|g| g.clone())
            .map_err(|_| "Sidecar config lock poisoned".to_string())
    }

    /// Applies updated configuration, stops the sidecar if runtime settings changed,
    /// and synchronizes `mcp_servers.runtime.json`.
    ///
    /// # Errors
    ///
    /// Returns [`SidecarError`] if the sidecar config mutex is poisoned or MCP runtime
    /// materialization fails.
    pub fn update_config(&self, next: AppConfig) -> Result<(), SidecarError> {
        self.allow_web.store(next.mcp.allow_web, Ordering::Relaxed);
        let (should_stop, mcp_changed, snapshot) = {
            let mut guard = self
                .config
                .lock()
                .map_err(|_| SidecarError::LockPoisoned("config"))?;
            let mcp_changed = guard.mcp.enabled != next.mcp.enabled
                || guard.mcp.allow_web != next.mcp.allow_web
                || guard.mcp.disabled_servers != next.mcp.disabled_servers
                || guard.radio.enabled != next.radio.enabled;
            let changed = mcp_changed
                || guard.llm.provider != next.llm.provider
                || guard.llm.model_filename != next.llm.model_filename
                || guard.llm.active_backend != next.llm.active_backend
                || guard.llm.ctx_size != next.llm.ctx_size
                || guard.llm.host != next.llm.host
                || guard.llm.port != next.llm.port
                || guard.llm.enabled != next.llm.enabled;
            *guard = next.clone();
            (changed, mcp_changed, next)
        };
        if should_stop {
            self.stop();
        } else if mcp_changed {
            self.mcp_pool.close_all();
        }
        self.materialize_mcp_if_enabled(&snapshot)
            .map_err(SidecarError::McpMaterialize)?;
        Ok(())
    }

    /// Updates `mcp.allow_web` and refreshes `mcp_servers.runtime.json`.
    ///
    /// # Errors
    ///
    /// Returns [`SidecarError`] if the sidecar config mutex is poisoned or MCP runtime
    /// materialization fails.
    pub fn set_allow_web(&self, allow: bool) -> Result<(), SidecarError> {
        self.allow_web.store(allow, Ordering::Relaxed);
        let snapshot = {
            let mut guard = self
                .config
                .lock()
                .map_err(|_| SidecarError::LockPoisoned("config"))?;
            guard.mcp.allow_web = allow;
            guard.clone()
        };
        self.mcp_pool.close_all();
        self.materialize_mcp_if_enabled(&snapshot)
            .map_err(SidecarError::McpMaterialize)?;
        Ok(())
    }

    pub fn is_allow_web(&self) -> bool {
        self.allow_web.load(Ordering::Relaxed)
    }

    pub fn set_persist_context(&self, enabled: bool) {
        self.persist_context.store(enabled, Ordering::Relaxed);
        if !enabled {
            self.clear_chat_history();
        }
    }

    pub fn is_persist_context(&self) -> bool {
        self.persist_context.load(Ordering::Relaxed)
    }

    pub fn clear_chat_history(&self) {
        if let Ok(mut h) = self.chat_history.lock() {
            h.clear();
        }
    }

    pub fn delete_chat_message(&self, role: &str, content: &str) {
        if let Ok(mut h) = self.chat_history.lock() {
            if let Some(pos) = h.iter().rposition(|(u, a)| match role {
                "user" => u == content,
                _ => a == content,
            }) {
                h.remove(pos);
            }
        }
    }

    pub fn endpoint_base(&self) -> String {
        let cfg = match self.config_snapshot() {
            Ok(c) => c,
            Err(_) => return "http://127.0.0.1:8088".to_string(),
        };
        if let Some((_, remote)) = cfg.llm.active_remote_config() {
            remote.base_url.trim_end_matches('/').to_string()
        } else {
            format!("http://{}:{}", cfg.llm.host, cfg.llm.port)
        }
    }
}

pub(crate) fn silent_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub(crate) fn log_tool_call(record: &ToolCallRecord) {
    tracing::info!(
        source = %record.source,
        tool = %record.tool_name,
        ok = record.ok,
        elapsed_ms = record.elapsed_ms,
        args = %record.arguments,
        preview = %record.output_preview,
        "MCP tool call"
    );
    let log_path = resolve_data_dir().join("mcp_tool_calls.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        if let Ok(line) = serde_json::to_string(record) {
            if let Err(err) = writeln!(f, "{line}") {
                tracing::warn!(error = %err, "Failed to write MCP tool call log");
            }
        }
    }
}

pub(crate) fn truncate_logically(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let byte_limit = trimmed
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    let prefix = &trimmed[..byte_limit];

    let mut last_sentence_end = None;
    let bytes = prefix.as_bytes();
    for (i, ch) in prefix.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next_idx = i + ch.len_utf8();
            if next_idx == prefix.len()
                || bytes
                    .get(next_idx)
                    .map(|b| b.is_ascii_whitespace())
                    .unwrap_or(false)
            {
                last_sentence_end = Some(next_idx);
            }
        }
    }

    if let Some(end_idx) = last_sentence_end {
        if end_idx >= (prefix.len() * 2) / 5 {
            return prefix[..end_idx].trim_end().to_string();
        }
    }

    if let Some(ws_idx) = prefix.rfind(char::is_whitespace) {
        let head = prefix[..ws_idx].trim_end();
        if !head.is_empty() {
            return format!("{head}…");
        }
    }
    format!("{prefix}…")
}

pub(crate) fn make_tool_record(
    source: &str,
    tool_name: &str,
    arguments: &Value,
    elapsed_ms: u128,
    res: &Result<String, String>,
) -> ToolCallRecord {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let (ok, raw_preview) = match res {
        Ok(out) => (true, out.clone()),
        Err(err) => (false, err.clone()),
    };
    let single_line: String = raw_preview.split_whitespace().collect::<Vec<_>>().join(" ");
    let output_preview = truncate_logically(&single_line, 180);
    ToolCallRecord {
        timestamp_ms,
        source: source.to_string(),
        tool_name: tool_name.to_string(),
        arguments: arguments.clone(),
        elapsed_ms,
        ok,
        output_preview,
    }
}

pub fn spawn_idle_reaper(
    supervisor: Arc<SidecarSupervisor>,
    ttl_seconds: u64,
    shutdown: Arc<AtomicBool>,
) {
    let ttl = Duration::from_secs(ttl_seconds.max(10));
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        while !shutdown.load(Ordering::Relaxed) {
            interval.tick().await;
            if shutdown.load(Ordering::Relaxed) {
                break;
            }
            supervisor.reap_if_idle(ttl);
        }
    });
}
