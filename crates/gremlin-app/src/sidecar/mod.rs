/*
######################################################
||                                                  ||
||  File:       mod.rs                              ||
||  Abstract:   Sidecar supervisor & logger.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Sidecar LLM supervisor, MCP tool-call logging, and idle reaper.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::future::Future;
use std::io::Write;
use std::path::PathBuf;
use std::pin::Pin;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tracing::Instrument;

use crate::config::{AppConfig, ConfigError, IdleSeconds, resolve_data_dir};
use crate::logging::MAX_LOG_BYTES;

mod chat;
mod installer;
mod mcp;
mod process;

pub use self::chat::ToolCallProbeResult;
pub use self::installer::{BACKEND_PRESETS, ModelProfileStatus};
pub use self::mcp::{
    McpOverview, McpSessionPool, add_user_mcp_server, remove_user_mcp_server,
    resolve_radio_mcp_binary,
};
pub use self::process::{parse_extra_llama_args, validate_gguf_file};

/// Errors returned by [`SidecarSupervisor`] configuration, process, MCP, and LLM operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SidecarError {
    /// Sidecar mutex was poisoned.
    #[error("sidecar lock poisoned: {0}")]
    LockPoisoned(&'static str),
    /// Configuration error propagated from `config.rs`.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// Feature is disabled in configuration.
    #[error("{0}")]
    Disabled(String),
    /// Invalid user or model argument.
    #[error("{0}")]
    InvalidInput(String),
    /// Required binary, model, or configuration file was not found.
    #[error("{0}")]
    NotFound(String),
    /// Filesystem I/O failure.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// JSON parsing or serialization failure.
    #[error("{0}")]
    Json(String),
    /// HTTP client or upstream API failure.
    #[error("{0}")]
    Http(String),
    /// Local `llama-server` process or health-check failure.
    #[error("{0}")]
    Process(String),
    /// MCP stdio session or tool execution failure.
    #[error("{0}")]
    Mcp(String),
    /// ZIP archive extraction failure.
    #[error("{0}")]
    Zip(String),
    /// Tokio blocking task join failure.
    #[error("{0}")]
    TaskJoin(String),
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

/// Empirical token and throughput metrics reported by `llama-server` (`timings`/`usage`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlmReplyMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_n: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_per_second: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicted_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predicted_per_second: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatReply {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts_content: Option<String>,
    pub used_mcp_tools: bool,
    pub tool_calls: Vec<ToolCallRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<LlmReplyMetrics>,
}

pub struct RunningSidecar {
    pub child: Child,
    pub last_active: Instant,
    pub model_name: String,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub struct LlmHttpResponse {
    pub status: reqwest::StatusCode,
    pub retry_after: Option<String>,
    pub content_type: String,
    pub body: String,
}

pub trait LlmTransport: Send + Sync {
    fn post_json<'a>(
        &'a self,
        url: &'a str,
        bearer: Option<&'a str>,
        extra_headers: &'a HashMap<String, String>,
        body: &'a Value,
    ) -> BoxFuture<'a, Result<LlmHttpResponse, SidecarError>>;

    fn get_json<'a>(
        &'a self,
        url: &'a str,
        bearer: Option<&'a str>,
        extra_headers: &'a HashMap<String, String>,
    ) -> BoxFuture<'a, Result<LlmHttpResponse, SidecarError>>;
}

pub struct RoutedToolCall {
    pub cmd: String,
    pub cmd_args: Vec<String>,
    pub tool_name: String,
    pub tool_args: Value,
    pub turn: usize,
}

pub trait McpExecutor: Send + Sync {
    fn discover_tools<'a>(
        &'a self,
        cfg: &'a AppConfig,
    ) -> BoxFuture<'a, Result<mcp::DiscoveredMcpTools, SidecarError>>;

    fn invoke_direct<'a>(
        &'a self,
        tool_name: &'a str,
        args: &'a Value,
        allow_web: bool,
    ) -> BoxFuture<'a, Result<String, SidecarError>>;

    fn invoke_routed(&self, call: RoutedToolCall) -> BoxFuture<'_, Result<String, SidecarError>>;
}

struct ReqwestLlmTransport {
    http: reqwest::Client,
}

fn llm_post_timeout(url: &str) -> Duration {
    let is_loopback = reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
    if is_loopback {
        Duration::from_secs(180)
    } else {
        Duration::from_secs(60)
    }
}

impl ReqwestLlmTransport {
    async fn send_request(
        mut req: reqwest::RequestBuilder,
        bearer: Option<&str>,
        extra_headers: &HashMap<String, String>,
        timeout: Duration,
        err_prefix: &str,
    ) -> Result<LlmHttpResponse, SidecarError> {
        const MAX_LLM_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
        if let Some(key) = bearer {
            req = req.bearer_auth(key);
        }
        for (hdr_name, hdr_val) in extra_headers {
            if !hdr_name.trim().is_empty() && !hdr_val.trim().is_empty() {
                req = req.header(hdr_name.trim(), hdr_val.trim());
            }
        }
        let mut resp = req
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| SidecarError::Http(format!("{err_prefix}: {e}")))?;
        let status = resp.status();
        let retry_after = resp
            .headers()
            .get("retry-after")
            .or_else(|| resp.headers().get("x-ratelimit-reset-requests"))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("unknown")
            .to_string();
        let mut raw_body = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|e| {
            SidecarError::Http(format!(
                "Failed reading LLM response body (HTTP {status}, content-type={content_type}): {e}"
            ))
        })? {
            if raw_body.len().saturating_add(chunk.len()) > MAX_LLM_RESPONSE_BYTES {
                return Err(SidecarError::Http(format!(
                    "LLM response body exceeded {MAX_LLM_RESPONSE_BYTES} bytes (HTTP {status}, content-type={content_type})"
                )));
            }
            raw_body.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&raw_body).into_owned();
        Ok(LlmHttpResponse {
            status,
            retry_after,
            content_type,
            body,
        })
    }
}

impl LlmTransport for ReqwestLlmTransport {
    fn post_json<'a>(
        &'a self,
        url: &'a str,
        bearer: Option<&'a str>,
        extra_headers: &'a HashMap<String, String>,
        body: &'a Value,
    ) -> BoxFuture<'a, Result<LlmHttpResponse, SidecarError>> {
        Box::pin(async move {
            let req = self.http.post(url).json(body);
            Self::send_request(
                req,
                bearer,
                extra_headers,
                llm_post_timeout(url),
                "LLM chat request failed",
            )
            .await
        })
    }

    fn get_json<'a>(
        &'a self,
        url: &'a str,
        bearer: Option<&'a str>,
        extra_headers: &'a HashMap<String, String>,
    ) -> BoxFuture<'a, Result<LlmHttpResponse, SidecarError>> {
        Box::pin(async move {
            let req = self.http.get(url);
            Self::send_request(
                req,
                bearer,
                extra_headers,
                Duration::from_secs(60),
                &format!("Failed to fetch models from {url}"),
            )
            .await
        })
    }
}

struct PoolMcpExecutor {
    pool: Arc<McpSessionPool>,
}

impl McpExecutor for PoolMcpExecutor {
    fn discover_tools<'a>(
        &'a self,
        cfg: &'a AppConfig,
    ) -> BoxFuture<'a, Result<mcp::DiscoveredMcpTools, SidecarError>> {
        Box::pin(mcp::discover_all_mcp_tools_with_pool(cfg, &self.pool))
    }

    fn invoke_direct<'a>(
        &'a self,
        tool_name: &'a str,
        args: &'a Value,
        allow_web: bool,
    ) -> BoxFuture<'a, Result<String, SidecarError>> {
        let pool = Arc::clone(&self.pool);
        let tname = tool_name.to_string();
        let targs = args.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                mcp::invoke_mcp_tool_with_pool(&pool, &tname, &targs, allow_web)
            })
            .await
            .map_err(|e| SidecarError::TaskJoin(format!("Direct tool task failed: {e}")))?
        })
    }

    fn invoke_routed(&self, call: RoutedToolCall) -> BoxFuture<'_, Result<String, SidecarError>> {
        Box::pin(async move {
            let tool_span =
                tracing::info_span!("mcp_tool_call", turn = call.turn, tool = %call.tool_name);
            self.pool
                .invoke_tool_async(call.cmd, call.cmd_args, call.tool_name, call.tool_args)
                .instrument(tool_span)
                .await
        })
    }
}

pub struct SidecarSupervisor {
    pub(crate) config: Mutex<AppConfig>,
    pub(crate) allow_web: AtomicBool,
    pub(crate) persist_context: AtomicBool,
    pub(crate) chat_history: Mutex<Vec<(String, String)>>,
    pub(crate) state: Mutex<Option<RunningSidecar>>,
    pub(crate) cached_preflight: Mutex<Option<Result<(), String>>>,
    pub(crate) mcp_pool: Arc<McpSessionPool>,
    pub(crate) http: reqwest::Client,
    pub(crate) llm_transport: Arc<dyn LlmTransport>,
    pub(crate) mcp_executor: Arc<dyn McpExecutor>,
}

impl SidecarSupervisor {
    #[must_use]
    pub fn new(config: AppConfig) -> Self {
        let allow_web = AtomicBool::new(config.mcp.allow_web);
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|err| {
                tracing::error!("Failed to build timed reqwest client ({err}); falling back to default client with per-request timeout");
                reqwest::Client::new()
            });
        let mcp_pool = Arc::new(McpSessionPool::new());
        let llm_transport: Arc<dyn LlmTransport> =
            Arc::new(ReqwestLlmTransport { http: http.clone() });
        let mcp_executor: Arc<dyn McpExecutor> = Arc::new(PoolMcpExecutor {
            pool: Arc::clone(&mcp_pool),
        });
        Self {
            config: Mutex::new(config),
            allow_web,
            persist_context: AtomicBool::new(true),
            chat_history: Mutex::new(Vec::new()),
            state: Mutex::new(None),
            cached_preflight: Mutex::new(None),
            mcp_pool,
            http,
            llm_transport,
            mcp_executor,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_transports(
        config: AppConfig,
        llm_transport: Arc<dyn LlmTransport>,
        mcp_executor: Arc<dyn McpExecutor>,
    ) -> Self {
        let allow_web = AtomicBool::new(config.mcp.allow_web);
        Self {
            config: Mutex::new(config),
            allow_web,
            persist_context: AtomicBool::new(true),
            chat_history: Mutex::new(Vec::new()),
            state: Mutex::new(None),
            cached_preflight: Mutex::new(None),
            mcp_pool: Arc::new(McpSessionPool::new()),
            http: reqwest::Client::new(),
            llm_transport,
            mcp_executor,
        }
    }

    pub(crate) fn config_snapshot(&self) -> Result<AppConfig, SidecarError> {
        self.config
            .lock()
            .map(|g| g.clone())
            .map_err(|_| SidecarError::LockPoisoned("config"))
    }

    /// Applies updated configuration, stops the sidecar if runtime settings changed,
    /// and synchronizes `mcp_servers.runtime.json`.
    ///
    /// # Errors
    ///
    /// Returns [`SidecarError`] if the sidecar config mutex is poisoned or MCP runtime
    /// materialization fails.
    pub(crate) fn invalidate_preflight_cache(&self) {
        if let Ok(mut cache) = self.cached_preflight.lock() {
            *cache = None;
        }
    }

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
                || guard.llm.thinking_enabled != next.llm.thinking_enabled
                || guard.llm.reasoning_budget != next.llm.reasoning_budget
                || guard.llm.host != next.llm.host
                || guard.llm.port != next.llm.port
                || guard.llm.extra_args != next.llm.extra_args
                || guard.llm.enabled != next.llm.enabled;
            *guard = next.clone();
            (changed, mcp_changed, next)
        };
        if should_stop {
            self.stop();
        } else if mcp_changed {
            self.mcp_pool.close_all();
        }
        // Only invalidate preflight & rewrite mcp_servers.runtime.json when
        // LLM or MCP runtime settings actually changed (`WG-PAT-007`).
        if should_stop || mcp_changed {
            self.invalidate_preflight_cache();
            self.materialize_mcp_if_enabled(&snapshot)?;
        }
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
        self.invalidate_preflight_cache();
        self.materialize_mcp_if_enabled(&snapshot)?;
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
        if let Ok(mut h) = self.chat_history.lock()
            && let Some(pos) = h.iter().rposition(|(u, a)| match role {
                "user" => u == content,
                _ => a == content,
            })
        {
            h.remove(pos);
        }
    }

    pub fn endpoint_base(&self) -> String {
        let Ok(cfg) = self.config_snapshot() else {
            return "http://127.0.0.1:8088".to_string();
        };
        if let Some((_, remote)) = cfg.llm.active_remote_config() {
            remote.base_url.trim_end_matches('/').to_string()
        } else {
            format!("http://{}:{}", cfg.llm.host, cfg.llm.port)
        }
    }
}

pub fn silent_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub fn log_tool_call(record: &ToolCallRecord) {
    tracing::info!(
        source = %record.source,
        tool = %record.tool_name,
        ok = record.ok,
        elapsed_ms = record.elapsed_ms,
        args = %record.arguments,
        preview = %record.output_preview,
        "MCP tool call"
    );
    let Ok(line) = serde_json::to_string(record) else {
        return;
    };
    let log_path = resolve_data_dir().join("mcp_tool_calls.log");
    rotate_mcp_log_if_needed(&log_path, line.len() as u64 + 1);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path)
        && let Err(err) = writeln!(f, "{line}")
    {
        tracing::warn!(error = %err, "Failed to write MCP tool call log");
    }
}

fn rotate_mcp_log_if_needed(log_path: &std::path::Path, next_bytes: u64) {
    let Ok(meta) = std::fs::metadata(log_path) else {
        return;
    };
    if meta.len().saturating_add(next_bytes) <= MAX_LOG_BYTES {
        return;
    }
    let backup = resolve_data_dir().join("mcp_tool_calls.log.1");
    if backup.exists() {
        let _ = std::fs::remove_file(&backup);
    }
    let _ = std::fs::rename(log_path, &backup);
}

pub fn truncate_logically(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let byte_limit = trimmed
        .char_indices()
        .nth(max_chars)
        .map_or(trimmed.len(), |(idx, _)| idx);
    let prefix = &trimmed[..byte_limit];

    let mut last_sentence_end = None;
    let bytes = prefix.as_bytes();
    for (i, ch) in prefix.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next_idx = i + ch.len_utf8();
            if next_idx == prefix.len() || bytes.get(next_idx).is_some_and(u8::is_ascii_whitespace)
            {
                last_sentence_end = Some(next_idx);
            }
        }
    }

    if let Some(end_idx) = last_sentence_end
        && end_idx >= (prefix.len() * 2) / 5
    {
        return prefix[..end_idx].trim_end().to_string();
    }

    if let Some(ws_idx) = prefix.rfind(char::is_whitespace) {
        let head = prefix[..ws_idx].trim_end();
        if !head.is_empty() {
            return format!("{head}…");
        }
    }
    format!("{prefix}…")
}

pub fn make_tool_record<E: std::fmt::Display>(
    source: &str,
    tool_name: &str,
    arguments: &Value,
    elapsed_ms: u128,
    res: &Result<String, E>,
) -> ToolCallRecord {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let (ok, raw_preview) = match res {
        Ok(out) => (true, out.clone()),
        Err(err) => (false, err.to_string()),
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

pub async fn run_idle_reaper(
    supervisor: Arc<SidecarSupervisor>,
    ttl_seconds: IdleSeconds,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<tokio::sync::Notify>,
) {
    let ttl = IdleSeconds::new(ttl_seconds.get()).as_duration();
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    while !shutdown.load(Ordering::Relaxed) {
        tokio::select! {
            _ = interval.tick() => {
                if shutdown.load(Ordering::Relaxed) {
                    break;
                }
                let sup = Arc::clone(&supervisor);
                let _ = tokio::task::spawn_blocking(move || sup.reap_if_idle(ttl)).await;
            }
            () = shutdown_notify.notified() => {
                break;
            }
        }
    }
}
