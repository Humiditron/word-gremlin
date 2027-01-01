/*
######################################################
||                                                  ||
||  File:       mcp.rs                              ||
||  Abstract:   Persistent stdio MCP client & pool. ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Persistent stdio MCP session pool, tool discovery, and invocation.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::{AppConfig, McpConfig, resolve_data_dir, resolve_repo_root};
use crate::sidecar::{SidecarError, SidecarSupervisor, silent_command};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub requires_web: bool,
    #[serde(default)]
    pub requires_weather: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerInfo {
    pub name: String,
    pub builtin: bool,
    pub enabled: bool,
    pub command: String,
    pub args: Vec<String>,
    pub tools: Vec<McpToolInfo>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpOverview {
    pub enabled: bool,
    pub allow_web: bool,
    #[serde(default)]
    pub weather_configured: bool,
    pub builtin_servers: Vec<McpServerInfo>,
    pub user_servers: Vec<McpServerInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SessionKey {
    cmd: String,
    args: Vec<String>,
}

struct ChildSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
    last_used: Instant,
}

impl ChildSession {
    fn spawn_and_initialize(cmd: &str, args: &[String]) -> Result<Self, SidecarError> {
        let mut child = silent_command(cmd)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|source| SidecarError::Io {
                context: format!("Failed to spawn MCP server {cmd}"),
                source,
            })?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| SidecarError::Mcp("Failed to open MCP stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| SidecarError::Mcp("Failed to open MCP stdout".to_string()))?;

        let mut session = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            next_id: 2,
            last_used: Instant::now(),
        };

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {
                    "name": "word-gremlin",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        });
        if let Err(err) = session.write_json_line(&init_req) {
            session.terminate();
            return Err(err);
        }
        if let Err(err) = read_json_rpc_response_by_id(&mut session.stdout, 1) {
            session.terminate();
            return Err(err);
        }

        let initialized_note = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        if let Err(err) = session.write_json_line(&initialized_note) {
            session.terminate();
            return Err(err);
        }

        session.last_used = Instant::now();
        tracing::debug!(command = %cmd, "Initialized persistent MCP stdio session");
        Ok(session)
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn write_json_line(&mut self, msg: &Value) -> Result<(), SidecarError> {
        writeln!(self.stdin, "{msg}").map_err(|source| SidecarError::Io {
            context: "Failed to write MCP JSON-RPC line".to_string(),
            source,
        })?;
        self.stdin.flush().map_err(|source| SidecarError::Io {
            context: "Failed to flush MCP stdin".to_string(),
            source,
        })
    }

    fn request(&mut self, method: &str, params: Option<Value>) -> Result<Value, SidecarError> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut req = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method
        });
        if let Some(p) = params {
            req["params"] = p;
        }
        self.write_json_line(&req)?;
        let resp = read_json_rpc_response_by_id(&mut self.stdout, id)?;
        self.last_used = Instant::now();
        Ok(resp)
    }

    fn terminate(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for ChildSession {
    fn drop(&mut self) {
        self.terminate();
    }
}

/// Pool of persistent stdio MCP child processes keyed by `(command, args)`.
#[derive(Default)]
pub struct McpSessionPool {
    sessions: Mutex<HashMap<SessionKey, Arc<Mutex<Option<ChildSession>>>>>,
}

impl McpSessionPool {
    /// Creates an empty [`McpSessionPool`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn slot_for(
        &self,
        cmd: &str,
        args: &[String],
    ) -> Result<Arc<Mutex<Option<ChildSession>>>, SidecarError> {
        let key = SessionKey {
            cmd: cmd.to_string(),
            args: args.to_vec(),
        };
        let mut map = self
            .sessions
            .lock()
            .map_err(|_| SidecarError::LockPoisoned("mcp_session_pool"))?;
        Ok(Arc::clone(
            map.entry(key).or_insert_with(|| Arc::new(Mutex::new(None))),
        ))
    }

    /// Sends a JSON-RPC request to a warm MCP child session, lazily spawning and
    /// transparently respawning once if an existing child crashed or closed stdout.
    ///
    /// # Errors
    ///
    /// Returns an error if the session pool mutex is poisoned, spawning or initializing the child process fails,
    /// or the JSON-RPC exchange fails on both attempts.
    pub fn request(
        &self,
        cmd: &str,
        args: &[String],
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, SidecarError> {
        let slot = self.slot_for(cmd, args)?;
        let mut guard = slot
            .lock()
            .map_err(|_| SidecarError::LockPoisoned("mcp_server_session"))?;

        if let Some(sess) = guard.as_mut()
            && !sess.is_alive()
        {
            tracing::debug!(command = %cmd, "MCP child exited before request; respawning");
            *guard = None;
        }

        if guard.is_none() {
            *guard = Some(ChildSession::spawn_and_initialize(cmd, args)?);
        }

        if let Some(sess) = guard.as_mut() {
            match sess.request(method, params.clone()) {
                Ok(resp) => return Ok(resp),
                Err(first_err) => {
                    tracing::warn!(
                        command = %cmd,
                        method = %method,
                        error = %first_err,
                        "MCP session failed; respawning once"
                    );
                    *guard = None;
                }
            }
        }

        let mut fresh = ChildSession::spawn_and_initialize(cmd, args)?;
        let resp = fresh.request(method, params)?;
        *guard = Some(fresh);
        Ok(resp)
    }

    /// Lists tools exposed by the MCP server using its pooled stdio session.
    ///
    /// # Errors
    ///
    /// Returns an error if sending the `tools/list` JSON-RPC request fails.
    pub fn list_tools(&self, cmd: &str, args: &[String]) -> Result<Vec<Value>, SidecarError> {
        let resp = self.request(cmd, args, "tools/list", None)?;
        Ok(resp["result"]["tools"]
            .as_array()
            .cloned()
            .unwrap_or_default())
    }

    /// Invokes a tool on the MCP server using its pooled stdio session.
    ///
    /// # Errors
    ///
    /// Returns an error if the `tools/call` JSON-RPC request fails or the server reports an error result.
    pub fn invoke_tool(
        &self,
        cmd: &str,
        args: &[String],
        tool_name: &str,
        tool_args: &Value,
    ) -> Result<String, SidecarError> {
        let resp = self.request(
            cmd,
            args,
            "tools/call",
            Some(json!({ "name": tool_name, "arguments": tool_args })),
        )?;
        extract_tool_call_result(&resp, tool_name)
    }

    /// Async wrapper around [`McpSessionPool::invoke_tool`] running on `spawn_blocking`.
    ///
    /// # Errors
    ///
    /// Returns an error if the blocking task panics or [`McpSessionPool::invoke_tool`] fails.
    pub async fn invoke_tool_async(
        self: &Arc<Self>,
        cmd: String,
        args: Vec<String>,
        tool_name: String,
        tool_args: Value,
    ) -> Result<String, SidecarError> {
        let pool = Arc::clone(self);
        tokio::task::spawn_blocking(move || pool.invoke_tool(&cmd, &args, &tool_name, &tool_args))
            .await
            .map_err(|e| SidecarError::TaskJoin(format!("MCP tool task failed: {e}")))?
    }

    /// Terminates all active MCP child sessions and clears the pool.
    pub fn close_all(&self) {
        let slots: Vec<Arc<Mutex<Option<ChildSession>>>> = match self.sessions.lock() {
            Ok(mut map) => map.drain().map(|(_, slot)| slot).collect(),
            Err(_) => return,
        };
        for slot in slots {
            if slot.lock().ok().and_then(|mut g| g.take()).is_some() {
                tracing::debug!("Closed persistent MCP stdio session");
            }
        }
    }

    /// Terminates any MCP child sessions that have been idle for at least `ttl`.
    pub fn reap_idle(&self, ttl: Duration) -> usize {
        let entries: Vec<(SessionKey, Arc<Mutex<Option<ChildSession>>>)> =
            match self.sessions.lock() {
                Ok(map) => map
                    .iter()
                    .map(|(k, v)| (k.clone(), Arc::clone(v)))
                    .collect(),
                Err(_) => return 0,
            };
        let mut reaped = 0;
        for (key, slot) in entries {
            let Ok(mut guard) = slot.try_lock() else {
                continue;
            };
            let should_reap = guard
                .as_ref()
                .is_some_and(|sess| sess.last_used.elapsed() >= ttl);
            if should_reap && guard.take().is_some() {
                tracing::debug!(command = %key.cmd, "Reaped idle MCP stdio session");
                reaped += 1;
            }
        }
        reaped
    }
}

/// Resolves a helper binary by `bin_stem` next to the current executable or in `target/{release,debug}`.
#[must_use]
pub fn resolve_binary_by_name(bin_stem: &str) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        format!("{bin_stem}.exe")
    } else {
        bin_stem.to_string()
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        let sibling = parent.join(&bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
    }
    let repo_root = resolve_repo_root();
    let candidates = [
        repo_root.join("target").join("release").join(&bin_name),
        repo_root.join("target").join("debug").join(&bin_name),
    ];
    candidates.into_iter().find(|c| c.is_file())
}

/// Resolves the `gremlin-radio-mcp` executable path, if present.
#[must_use]
pub fn resolve_radio_mcp_binary() -> Option<PathBuf> {
    resolve_binary_by_name("gremlin-radio-mcp")
}

/// Resolves the `gremlin-mcp-tools` executable path, if present.
#[must_use]
pub fn resolve_mcp_tools_binary() -> Option<PathBuf> {
    resolve_binary_by_name("gremlin-mcp-tools")
}

/// Returns the path to `.word-gremlin/mcp_servers.user.json`.
#[must_use]
pub fn user_mcp_config_path() -> PathBuf {
    resolve_data_dir().join("mcp_servers.user.json")
}

fn load_merged_mcp_config(template_path: &Path) -> Result<Value, SidecarError> {
    let raw = fs::read_to_string(template_path).map_err(|source| SidecarError::Io {
        context: format!("Failed to read MCP config {}", template_path.display()),
        source,
    })?;
    let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| {
        SidecarError::Json(format!(
            "Failed to parse MCP config {}: {e}",
            template_path.display()
        ))
    })?;

    let user_path = user_mcp_config_path();
    if user_path.is_file() {
        let user_raw = fs::read_to_string(&user_path).map_err(|source| SidecarError::Io {
            context: format!("Failed to read {}", user_path.display()),
            source,
        })?;
        let user_val: Value = serde_json::from_str(&user_raw).map_err(|e| {
            SidecarError::Json(format!("Failed to parse {}: {e}", user_path.display()))
        })?;
        if let (Some(base_servers), Some(user_servers)) = (
            cfg.get_mut("mcpServers").and_then(|v| v.as_object_mut()),
            user_val.get("mcpServers").and_then(|v| v.as_object()),
        ) {
            for (name, spec) in user_servers {
                base_servers.insert(name.clone(), spec.clone());
            }
        }
    }
    Ok(cfg)
}

/// Materialize `mcp_servers.runtime.json` with resolved `gremlin-mcp-tools` binary, `${USER_DATA_DIR}`,
/// `--allow-web` if enabled, and filtering out disabled servers.
///
/// # Errors
///
/// Returns an error if reading/parsing templates, resolving built-in binaries, or writing the runtime config fails.
pub fn materialize_mcp_config_filtered(
    template_path: &Path,
    data_dir: &Path,
    out_path: &Path,
    allow_web: bool,
    disabled_servers: &[String],
) -> Result<PathBuf, SidecarError> {
    let mut cfg = load_merged_mcp_config(template_path)?;

    let mcp_bin = resolve_mcp_tools_binary().ok_or_else(|| {
        SidecarError::NotFound(
            "gremlin-mcp-tools binary not found in target/{release,debug} or alongside executable. Run: cargo build -p gremlin-mcp-tools".to_string(),
        )
    })?;
    let mcp_bin_str = mcp_bin.to_str().ok_or_else(|| {
        SidecarError::InvalidInput("MCP binary path is not valid UTF-8".to_string())
    })?;
    let data_dir_str = data_dir
        .to_str()
        .ok_or_else(|| SidecarError::InvalidInput("Data dir path is not valid UTF-8".to_string()))?
        .to_string();

    if let Some(servers) = cfg.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
        servers.retain(|name, _| {
            !disabled_servers
                .iter()
                .any(|d| d.eq_ignore_ascii_case(name))
        });

        for (srv_name, srv_val) in servers.iter_mut() {
            let Some(srv_obj) = srv_val.as_object_mut() else {
                continue;
            };
            patch_mcp_server_entry(srv_name, srv_obj, &data_dir_str, mcp_bin_str, allow_web);
        }
    }

    if let Some(parent) = out_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let rendered = serde_json::to_string_pretty(&cfg)
        .map_err(|e| SidecarError::Json(format!("Failed to serialize runtime MCP config: {e}")))?;
    fs::write(out_path, rendered).map_err(|source| SidecarError::Io {
        context: format!("Failed to write {}", out_path.display()),
        source,
    })?;
    Ok(out_path.to_path_buf())
}

fn patch_mcp_server_entry(
    srv_name: &str,
    srv_obj: &mut serde_json::Map<String, Value>,
    data_dir_str: &str,
    mcp_bin_str: &str,
    allow_web: bool,
) {
    if let Some(args) = srv_obj.get_mut("args").and_then(|v| v.as_array_mut()) {
        for item in args.iter_mut() {
            if item.as_str() == Some("${USER_DATA_DIR}") {
                *item = json!(data_dir_str);
            }
        }
        if srv_name == "gremlin_tools"
            && allow_web
            && !args.iter().any(|a| a.as_str() == Some("--allow-web"))
        {
            args.push(json!("--allow-web"));
        }
    }
    if srv_name == "gremlin_tools" {
        srv_obj.insert("command".to_string(), json!(mcp_bin_str));
    } else if srv_name == "radio"
        && let Some(radio_bin) =
            resolve_radio_mcp_binary().and_then(|p| p.to_str().map(String::from))
    {
        srv_obj.insert("command".to_string(), json!(radio_bin));
    }
}

fn map_mcp_tool_info(t: Value, mcp_cfg: &McpConfig) -> Option<McpToolInfo> {
    let tname = t["name"].as_str()?.to_string();
    let desc = t["description"].as_str().unwrap_or("").to_string();
    let requires_weather = matches!(
        tname.as_str(),
        "geocode_place" | "get_current_weather" | "get_forecast"
    );
    let requires_web =
        requires_weather || matches!(tname.as_str(), "web_dict_lookup" | "wiki_lookup");
    // Reflect explicit per-tool opt-in (default true) so grayed-out web/weather tools
    // stay checked and unlock automatically once Allow Web / Weather location are enabled.
    let enabled = mcp_cfg.is_tool_opted_in(&tname);
    Some(McpToolInfo {
        name: tname,
        description: desc,
        enabled,
        requires_web,
        requires_weather,
    })
}

struct McpInspectCtx<'a> {
    pool: &'a McpSessionPool,
    data_dir_str: &'a str,
    mcp_bin: Option<&'a str>,
    radio_bin: Option<&'a str>,
    mcp_cfg: &'a McpConfig,
    radio_enabled: bool,
}

fn inspect_single_mcp_server(
    ctx: &McpInspectCtx<'_>,
    name: String,
    srv: &Value,
) -> (bool, McpServerInfo) {
    let is_builtin = name == "gremlin_tools" || name == "radio";
    let raw_cmd = srv["command"].as_str().unwrap_or("").to_string();
    let mut args: Vec<String> = srv["args"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    for item in &mut args {
        if item == "${USER_DATA_DIR}" {
            item.clone_from(&ctx.data_dir_str.to_string());
        }
    }
    let resolved_cmd = if name == "gremlin_tools" {
        // Always pass --allow-web during inspection so web tools appear in Section A with their toggle state
        if !args.iter().any(|a| a == "--allow-web") {
            args.push("--allow-web".to_string());
        }
        ctx.mcp_bin.unwrap_or(&raw_cmd).to_string()
    } else if name == "radio" {
        ctx.radio_bin.unwrap_or(&raw_cmd).to_string()
    } else {
        raw_cmd.clone()
    };
    let server_enabled = if name == "radio" {
        ctx.radio_enabled && ctx.mcp_cfg.is_server_enabled(&name)
    } else {
        ctx.mcp_cfg.is_server_enabled(&name)
    };
    let (tools, error) = match ctx.pool.list_tools(&resolved_cmd, &args) {
        Ok(raw_tools) => (
            raw_tools
                .into_iter()
                .filter_map(|t| map_mcp_tool_info(t, ctx.mcp_cfg))
                .collect(),
            None,
        ),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    (
        is_builtin,
        McpServerInfo {
            name,
            builtin: is_builtin,
            enabled: server_enabled,
            command: raw_cmd,
            args,
            tools,
            error,
        },
    )
}

impl SidecarSupervisor {
    pub(crate) fn materialize_mcp_if_enabled(
        &self,
        cfg: &AppConfig,
    ) -> Result<Option<PathBuf>, SidecarError> {
        if !cfg.mcp.enabled {
            return Ok(None);
        }
        let template = resolve_repo_root().join(&cfg.mcp.config_path);
        if !template.is_file() {
            return Err(SidecarError::NotFound(format!(
                "MCP enabled in config, but template not found at {}",
                template.display()
            )));
        }
        let data_dir = resolve_data_dir();
        let runtime_out = data_dir.join("mcp_servers.runtime.json");
        let mut effective_disabled = cfg.mcp.disabled_servers.clone();
        if !cfg.radio.enabled
            && !effective_disabled
                .iter()
                .any(|s| s.eq_ignore_ascii_case("radio"))
        {
            effective_disabled.push("radio".to_string());
        }
        Ok(Some(materialize_mcp_config_filtered(
            &template,
            &data_dir,
            &runtime_out,
            self.is_allow_web(),
            &effective_disabled,
        )?))
    }

    /// Inspects built-in and user-configured MCP servers and discovers their available tools.
    ///
    /// # Errors
    ///
    /// Returns an error if reading config fails, the MCP template config is missing or malformed,
    /// or the blocking inspection task panics.
    pub async fn inspect_mcp_overview(&self) -> Result<McpOverview, SidecarError> {
        let cfg = self.config_snapshot()?;
        let template_path = resolve_repo_root().join(&cfg.mcp.config_path);
        if !template_path.is_file() {
            return Err(SidecarError::NotFound(format!(
                "MCP template config not found at {}",
                template_path.display()
            )));
        }
        let val = load_merged_mcp_config(&template_path)?;
        let servers = val["mcpServers"]
            .as_object()
            .ok_or_else(|| {
                SidecarError::Json(format!(
                    "Missing 'mcpServers' object in {}",
                    template_path.display()
                ))
            })?
            .clone();

        let data_dir_str = resolve_data_dir().to_string_lossy().to_string();
        let mcp_bin = resolve_mcp_tools_binary().map(|p| p.to_string_lossy().to_string());
        let radio_bin = resolve_radio_mcp_binary().map(|p| p.to_string_lossy().to_string());
        let allow_web = self.is_allow_web();
        let mcp_cfg = cfg.mcp.clone();
        let radio_enabled = cfg.radio.enabled;
        let weather_configured = cfg.weather.latitude.is_some() && cfg.weather.longitude.is_some();
        let pool = Arc::clone(&self.mcp_pool);

        tokio::task::spawn_blocking(move || {
            let inspect_ctx = McpInspectCtx {
                pool: &pool,
                data_dir_str: &data_dir_str,
                mcp_bin: mcp_bin.as_deref(),
                radio_bin: radio_bin.as_deref(),
                mcp_cfg: &mcp_cfg,
                radio_enabled,
            };
            let (builtins, users): (Vec<_>, Vec<_>) = servers
                .into_iter()
                .map(|(name, srv)| inspect_single_mcp_server(&inspect_ctx, name, &srv))
                .partition(|(is_builtin, _)| *is_builtin);
            let builtin_servers = builtins.into_iter().map(|(_, info)| info).collect();
            let mut user_servers: Vec<_> = users.into_iter().map(|(_, info)| info).collect();

            user_servers.sort_by_key(|s| s.name.to_ascii_lowercase());
            Ok(McpOverview {
                enabled: mcp_cfg.enabled,
                allow_web,
                weather_configured,
                builtin_servers,
                user_servers,
            })
        })
        .await
        .map_err(|e| SidecarError::TaskJoin(format!("MCP inspection task failed: {e}")))?
    }
}

/// Adds or updates a user-configured stdio MCP server entry in `mcp_servers.user.json`.
///
/// # Errors
///
/// Returns an error if `name` is invalid or reserved, `command` is empty, or reading/writing `mcp_servers.user.json` fails.
pub fn add_user_mcp_server(
    _cfg: &AppConfig,
    name: &str,
    command: &str,
    args: Vec<String>,
) -> Result<(), SidecarError> {
    let clean_name = name.trim();
    if clean_name.is_empty()
        || (clean_name.eq_ignore_ascii_case("gremlin_tools")
            || clean_name.eq_ignore_ascii_case("radio"))
        || !clean_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(SidecarError::InvalidInput(format!(
            "Invalid server name '{name}': use alphanumeric, '_' or '-', and not 'gremlin_tools'"
        )));
    }
    let clean_cmd = command.trim();
    if clean_cmd.is_empty() {
        return Err(SidecarError::InvalidInput(
            "MCP server command cannot be empty".to_string(),
        ));
    }

    let user_path = user_mcp_config_path();
    let mut val: Value = if user_path.is_file() {
        let raw = fs::read_to_string(&user_path).map_err(|source| SidecarError::Io {
            context: format!("Failed to read {}", user_path.display()),
            source,
        })?;
        serde_json::from_str(&raw).map_err(|e| {
            SidecarError::Json(format!("Failed to parse {}: {e}", user_path.display()))
        })?
    } else {
        json!({ "mcpServers": {} })
    };
    let servers = val
        .get_mut("mcpServers")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| {
            SidecarError::Json(format!(
                "Missing 'mcpServers' object in {}",
                user_path.display()
            ))
        })?;
    servers.insert(
        clean_name.to_string(),
        json!({
            "command": clean_cmd,
            "args": args
        }),
    );
    if let Some(parent) = user_path.parent() {
        fs::create_dir_all(parent).map_err(|source| SidecarError::Io {
            context: format!("Failed to create {}", parent.display()),
            source,
        })?;
    }
    let rendered = serde_json::to_string_pretty(&val)
        .map_err(|e| SidecarError::Json(format!("Failed to serialize MCP config: {e}")))?;
    fs::write(&user_path, format!("{rendered}\n")).map_err(|source| SidecarError::Io {
        context: format!("Failed to write {}", user_path.display()),
        source,
    })
}

/// Removes a user-configured MCP server entry from `mcp_servers.user.json`.
///
/// # Errors
///
/// Returns an error if `name` is a built-in server, `mcp_servers.user.json` does not exist or lacks `name`,
/// or reading/writing the file fails.
pub fn remove_user_mcp_server(_cfg: &AppConfig, name: &str) -> Result<(), SidecarError> {
    let clean_name = name.trim();
    if clean_name.eq_ignore_ascii_case("gremlin_tools") || clean_name.eq_ignore_ascii_case("radio")
    {
        return Err(SidecarError::InvalidInput(format!(
            "Built-in '{clean_name}' server cannot be removed"
        )));
    }
    let user_path = user_mcp_config_path();
    if !user_path.is_file() {
        return Err(SidecarError::NotFound(format!(
            "MCP server '{clean_name}' not found"
        )));
    }
    let raw = fs::read_to_string(&user_path).map_err(|source| SidecarError::Io {
        context: format!("Failed to read {}", user_path.display()),
        source,
    })?;
    let mut val: Value = serde_json::from_str(&raw)
        .map_err(|e| SidecarError::Json(format!("Failed to parse {}: {e}", user_path.display())))?;
    let servers = val
        .get_mut("mcpServers")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| {
            SidecarError::Json(format!(
                "Missing 'mcpServers' object in {}",
                user_path.display()
            ))
        })?;
    if servers.remove(clean_name).is_none() {
        return Err(SidecarError::NotFound(format!(
            "MCP server '{clean_name}' not found"
        )));
    }
    let rendered = serde_json::to_string_pretty(&val)
        .map_err(|e| SidecarError::Json(format!("Failed to serialize MCP config: {e}")))?;
    fs::write(&user_path, format!("{rendered}\n")).map_err(|source| SidecarError::Io {
        context: format!("Failed to write {}", user_path.display()),
        source,
    })
}

pub type McpToolRoutes = HashMap<String, (String, Vec<String>)>;
pub type DiscoveredMcpTools = (Value, McpToolRoutes, Vec<(String, String)>);

/// Discover enabled tools across all enabled stdio MCP servers in `mcp_servers.runtime.json`
/// using the persistent [`McpSessionPool`].
///
/// # Errors
///
/// Returns an error if the blocking task panics, `mcp_servers.runtime.json` is missing or malformed,
/// or querying `tools/list` on any enabled server fails.
pub async fn discover_all_mcp_tools_with_pool(
    cfg: &AppConfig,
    pool: &Arc<McpSessionPool>,
) -> Result<DiscoveredMcpTools, SidecarError> {
    let cfg_clone = cfg.clone();
    let pool_clone = Arc::clone(pool);
    tokio::task::spawn_blocking(move || discover_all_mcp_tools_sync(&cfg_clone, &pool_clone))
        .await
        .map_err(|e| SidecarError::TaskJoin(format!("MCP tool discovery task failed: {e}")))?
}

fn discover_all_mcp_tools_sync(
    cfg: &AppConfig,
    pool: &McpSessionPool,
) -> Result<DiscoveredMcpTools, SidecarError> {
    let data_dir = resolve_data_dir();
    let runtime_cfg = data_dir.join("mcp_servers.runtime.json");
    if !runtime_cfg.is_file() {
        return Err(SidecarError::NotFound(format!(
            "Required runtime MCP config not found at {}",
            runtime_cfg.display()
        )));
    }

    let raw = fs::read_to_string(&runtime_cfg).map_err(|source| SidecarError::Io {
        context: format!("Failed to read {}", runtime_cfg.display()),
        source,
    })?;
    let val: Value = serde_json::from_str(&raw).map_err(|e| {
        SidecarError::Json(format!("Failed to parse {}: {e}", runtime_cfg.display()))
    })?;
    let servers = val["mcpServers"].as_object().ok_or_else(|| {
        SidecarError::Json(format!(
            "Missing 'mcpServers' object in {}",
            runtime_cfg.display()
        ))
    })?;

    let mut routes = HashMap::new();
    let mut openai_tools = Vec::new();
    let mut summaries = Vec::new();

    for (name, srv) in servers {
        if !cfg.mcp.is_server_enabled(name) {
            continue;
        }
        let cmd = srv["command"].as_str().ok_or_else(|| {
            SidecarError::Json(format!("MCP server '{name}' missing 'command' string"))
        })?;
        let args: Vec<String> = srv["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let tools = pool.list_tools(cmd, &args)?;
        for t in tools {
            let Some(tname) = t["name"].as_str() else {
                continue;
            };
            if !cfg.mcp.is_tool_enabled(tname) {
                continue;
            }
            let desc = t["description"].as_str().unwrap_or("").to_string();
            routes.insert(tname.to_string(), (cmd.to_string(), args.clone()));
            summaries.push((tname.to_string(), desc.clone()));
            let parameters = if t["inputSchema"].is_object() {
                t["inputSchema"].clone()
            } else {
                json!({ "type": "object", "properties": {} })
            };
            openai_tools.push(json!({
                "type": "function",
                "function": {
                    "name": tname,
                    "description": desc,
                    "parameters": parameters
                }
            }));
        }
    }

    Ok((Value::Array(openai_tools), routes, summaries))
}

fn read_json_rpc_response_by_id<R: BufRead>(
    reader: &mut R,
    expected_id: u64,
) -> Result<Value, SidecarError> {
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .map_err(|source| SidecarError::Io {
                context: "Failed reading MCP stdout".to_string(),
                source,
            })?;
        if bytes == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if val.get("id").and_then(Value::as_u64) == Some(expected_id) {
            return Ok(val);
        }
    }
    Err(SidecarError::Mcp(format!(
        "MCP server closed stdout before returning JSON-RPC response id={expected_id}"
    )))
}

fn extract_tool_call_result(resp: &Value, tool_name: &str) -> Result<String, SidecarError> {
    if let Some(err_obj) = resp.get("error").filter(|v| !v.is_null()) {
        let msg = err_obj["message"]
            .as_str()
            .unwrap_or("JSON-RPC error")
            .to_string();
        return Err(SidecarError::Mcp(msg));
    }
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if resp["result"]["isError"].as_bool() == Some(true) {
        return Err(SidecarError::Mcp(if text.is_empty() {
            format!("MCP tool '{tool_name}' failed")
        } else {
            text
        }));
    }
    Ok(text)
}

/// Invokes a built-in `gremlin-mcp-tools` tool using the persistent [`McpSessionPool`].
///
/// # Errors
///
/// Returns an error if `gremlin-mcp-tools` cannot be located or its path is non-UTF-8, or if the tool invocation fails.
pub fn invoke_mcp_tool_with_pool(
    pool: &McpSessionPool,
    tool_name: &str,
    args: &Value,
    allow_web: bool,
) -> Result<String, SidecarError> {
    let bin = resolve_mcp_tools_binary()
        .ok_or_else(|| SidecarError::NotFound("gremlin-mcp-tools binary not found".to_string()))?;
    let bin_str = bin.to_str().ok_or_else(|| {
        SidecarError::InvalidInput("gremlin-mcp-tools path is not valid UTF-8".to_string())
    })?;
    let data_dir = resolve_data_dir();
    let mut cli_args = vec![
        "--data-dir".to_string(),
        data_dir.to_string_lossy().to_string(),
    ];
    if allow_web {
        cli_args.push("--allow-web".to_string());
    }
    pool.invoke_tool(bin_str, &cli_args, tool_name, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn read_json_rpc_response_skips_notifications_and_matches_id() {
        let stream = concat!(
            "\n",
            "not json\n",
            r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"dict_lookup"}]}}"#,
            "\n"
        );
        let mut reader = Cursor::new(stream.as_bytes());
        let resp = read_json_rpc_response_by_id(&mut reader, 2).expect("id 2");
        assert_eq!(resp["result"]["tools"][0]["name"], "dict_lookup");
    }

    #[test]
    fn extract_tool_call_result_handles_ok_and_is_error() {
        let ok = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "result": {
                "content": [{ "type": "text", "text": "hello" }],
                "isError": false
            }
        });
        assert_eq!(extract_tool_call_result(&ok, "demo").unwrap(), "hello");

        let err = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "result": {
                "content": [{ "type": "text", "text": "bad input" }],
                "isError": true
            }
        });
        assert_eq!(
            extract_tool_call_result(&err, "demo")
                .unwrap_err()
                .to_string(),
            "bad input"
        );
    }

    #[test]
    fn empty_pool_reap_and_close_are_noop() {
        let pool = McpSessionPool::new();
        assert_eq!(pool.reap_idle(Duration::from_secs(60)), 0);
        pool.close_all();
    }
}
