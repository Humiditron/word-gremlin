/*
######################################################
||                                                  ||
||  File:       mcp.rs                              ||
||  Abstract:   Stdio MCP discovery & client.       ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

use super::{silent_command, SidecarSupervisor};
use crate::config::{resolve_data_dir, resolve_repo_root, AppConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub requires_web: bool,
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
    pub builtin_servers: Vec<McpServerInfo>,
    pub user_servers: Vec<McpServerInfo>,
}

pub fn resolve_binary_by_name(bin_stem: &str) -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        format!("{bin_stem}.exe")
    } else {
        bin_stem.to_string()
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling = parent.join(&bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    let repo_root = resolve_repo_root();
    let candidates = [
        repo_root.join("target").join("release").join(&bin_name),
        repo_root.join("target").join("debug").join(&bin_name),
    ];
    candidates.into_iter().find(|c| c.is_file())
}

pub fn resolve_radio_mcp_binary() -> Option<PathBuf> {
    resolve_binary_by_name("gremlin-radio-mcp")
}

pub fn resolve_mcp_tools_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "gremlin-mcp-tools.exe"
    } else {
        "gremlin-mcp-tools"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling = parent.join(bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    let repo_root = resolve_repo_root();
    let candidates = [
        repo_root.join("target").join("release").join(bin_name),
        repo_root.join("target").join("debug").join(bin_name),
    ];
    candidates.into_iter().find(|c| c.is_file())
}

pub fn user_mcp_config_path() -> PathBuf {
    resolve_data_dir().join("mcp_servers.user.json")
}

fn load_merged_mcp_config(template_path: &Path) -> Result<Value, String> {
    let raw = fs::read_to_string(template_path)
        .map_err(|e| format!("Failed to read MCP config {}: {e}", template_path.display()))?;
    let mut cfg: Value = serde_json::from_str(&raw).map_err(|e| {
        format!(
            "Failed to parse MCP config {}: {e}",
            template_path.display()
        )
    })?;

    let user_path = user_mcp_config_path();
    if user_path.is_file() {
        let user_raw = fs::read_to_string(&user_path)
            .map_err(|e| format!("Failed to read {}: {e}", user_path.display()))?;
        let user_val: Value = serde_json::from_str(&user_raw)
            .map_err(|e| format!("Failed to parse {}: {e}", user_path.display()))?;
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
pub fn materialize_mcp_config_filtered(
    template_path: &Path,
    data_dir: &Path,
    out_path: &Path,
    allow_web: bool,
    disabled_servers: &[String],
) -> Result<PathBuf, String> {
    let mut cfg = load_merged_mcp_config(template_path)?;

    let mcp_bin = resolve_mcp_tools_binary().ok_or_else(|| {
        "gremlin-mcp-tools binary not found in target/{release,debug} or alongside executable. Run: cargo build -p gremlin-mcp-tools".to_string()
    })?;
    let mcp_bin_str = mcp_bin
        .to_str()
        .ok_or_else(|| "MCP binary path is not valid UTF-8".to_string())?;
    let data_dir_str = data_dir
        .to_str()
        .ok_or_else(|| "Data dir path is not valid UTF-8".to_string())?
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
            } else if srv_name == "radio" {
                if let Some(radio_bin) =
                    resolve_radio_mcp_binary().and_then(|p| p.to_str().map(String::from))
                {
                    srv_obj.insert("command".to_string(), json!(radio_bin));
                }
            }
        }
    }

    if let Some(parent) = out_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let rendered = serde_json::to_string_pretty(&cfg)
        .map_err(|e| format!("Failed to serialize runtime MCP config: {e}"))?;
    fs::write(out_path, rendered)
        .map_err(|e| format!("Failed to write {}: {e}", out_path.display()))?;
    Ok(out_path.to_path_buf())
}

impl SidecarSupervisor {
    pub(crate) fn materialize_mcp_if_enabled(
        &self,
        cfg: &AppConfig,
    ) -> Result<Option<PathBuf>, String> {
        if !cfg.mcp.enabled {
            return Ok(None);
        }
        let template = resolve_repo_root().join(&cfg.mcp.config_path);
        if !template.is_file() {
            return Err(format!(
                "MCP enabled in config, but template not found at {}",
                template.display()
            ));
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

    pub async fn inspect_mcp_overview(&self) -> Result<McpOverview, String> {
        let cfg = self.config_snapshot()?;
        let template_path = resolve_repo_root().join(&cfg.mcp.config_path);
        if !template_path.is_file() {
            return Err(format!(
                "MCP template config not found at {}",
                template_path.display()
            ));
        }
        let val = load_merged_mcp_config(&template_path)?;
        let servers = val["mcpServers"]
            .as_object()
            .ok_or_else(|| format!("Missing 'mcpServers' object in {}", template_path.display()))?
            .clone();

        let data_dir_str = resolve_data_dir().to_string_lossy().to_string();
        let mcp_bin = resolve_mcp_tools_binary().map(|p| p.to_string_lossy().to_string());
        let radio_bin = resolve_radio_mcp_binary().map(|p| p.to_string_lossy().to_string());
        let allow_web = self.is_allow_web();
        let mcp_cfg = cfg.mcp.clone();
        let radio_enabled = cfg.radio.enabled;

        tokio::task::spawn_blocking(move || {
            let mut builtin_servers = Vec::new();
            let mut user_servers = Vec::new();

            for (name, srv) in servers {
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
                        *item = data_dir_str.clone();
                    }
                }
                let resolved_cmd = if name == "gremlin_tools" {
                    // Always pass --allow-web during inspection so web tools appear in Section A with their toggle state
                    if !args.iter().any(|a| a == "--allow-web") {
                        args.push("--allow-web".to_string());
                    }
                    mcp_bin.clone().unwrap_or(raw_cmd.clone())
                } else if name == "radio" {
                    radio_bin.clone().unwrap_or(raw_cmd.clone())
                } else {
                    raw_cmd.clone()
                };

                let server_enabled = if name == "radio" {
                    radio_enabled && mcp_cfg.is_server_enabled(&name)
                } else {
                    mcp_cfg.is_server_enabled(&name)
                };
                let (tools, error) = match list_mcp_server_tools(&resolved_cmd, &args) {
                    Ok(raw_tools) => {
                        let mapped = raw_tools
                            .into_iter()
                            .filter_map(|t| {
                                let tname = t["name"].as_str()?.to_string();
                                let desc = t["description"].as_str().unwrap_or("").to_string();
                                let requires_web =
                                    matches!(tname.as_str(), "web_dict_lookup" | "wiki_lookup");
                                let tool_enabled = mcp_cfg.is_tool_enabled(&tname);
                                Some(McpToolInfo {
                                    name: tname,
                                    description: desc,
                                    enabled: tool_enabled,
                                    requires_web,
                                })
                            })
                            .collect();
                        (mapped, None)
                    }
                    Err(e) => (Vec::new(), Some(e)),
                };

                let info = McpServerInfo {
                    name,
                    builtin: is_builtin,
                    enabled: server_enabled,
                    command: raw_cmd,
                    args,
                    tools,
                    error,
                };
                if is_builtin {
                    builtin_servers.push(info);
                } else {
                    user_servers.push(info);
                }
            }

            user_servers.sort_by_key(|s| s.name.to_ascii_lowercase());
            Ok(McpOverview {
                enabled: mcp_cfg.enabled,
                allow_web,
                builtin_servers,
                user_servers,
            })
        })
        .await
        .map_err(|e| format!("MCP inspection task failed: {e}"))?
    }
}

pub fn add_user_mcp_server(
    _cfg: &AppConfig,
    name: &str,
    command: &str,
    args: Vec<String>,
) -> Result<(), String> {
    let clean_name = name.trim();
    if clean_name.is_empty()
        || (clean_name.eq_ignore_ascii_case("gremlin_tools")
            || clean_name.eq_ignore_ascii_case("radio"))
        || !clean_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "Invalid server name '{name}': use alphanumeric, '_' or '-', and not 'gremlin_tools'"
        ));
    }
    let clean_cmd = command.trim();
    if clean_cmd.is_empty() {
        return Err("MCP server command cannot be empty".to_string());
    }

    let user_path = user_mcp_config_path();
    let mut val: Value = if user_path.is_file() {
        let raw = fs::read_to_string(&user_path)
            .map_err(|e| format!("Failed to read {}: {e}", user_path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("Failed to parse {}: {e}", user_path.display()))?
    } else {
        json!({ "mcpServers": {} })
    };
    let servers = val
        .get_mut("mcpServers")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| format!("Missing 'mcpServers' object in {}", user_path.display()))?;
    servers.insert(
        clean_name.to_string(),
        json!({
            "command": clean_cmd,
            "args": args
        }),
    );
    if let Some(parent) = user_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    let rendered = serde_json::to_string_pretty(&val)
        .map_err(|e| format!("Failed to serialize MCP config: {e}"))?;
    fs::write(&user_path, format!("{rendered}\n"))
        .map_err(|e| format!("Failed to write {}: {e}", user_path.display()))
}

pub fn remove_user_mcp_server(_cfg: &AppConfig, name: &str) -> Result<(), String> {
    let clean_name = name.trim();
    if clean_name.eq_ignore_ascii_case("gremlin_tools") || clean_name.eq_ignore_ascii_case("radio")
    {
        return Err(format!("Built-in '{clean_name}' server cannot be removed"));
    }
    let user_path = user_mcp_config_path();
    if !user_path.is_file() {
        return Err(format!("MCP server '{clean_name}' not found"));
    }
    let raw = fs::read_to_string(&user_path)
        .map_err(|e| format!("Failed to read {}: {e}", user_path.display()))?;
    let mut val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse {}: {e}", user_path.display()))?;
    let servers = val
        .get_mut("mcpServers")
        .and_then(|v| v.as_object_mut())
        .ok_or_else(|| format!("Missing 'mcpServers' object in {}", user_path.display()))?;
    if servers.remove(clean_name).is_none() {
        return Err(format!("MCP server '{clean_name}' not found"));
    }
    let rendered = serde_json::to_string_pretty(&val)
        .map_err(|e| format!("Failed to serialize MCP config: {e}"))?;
    fs::write(&user_path, format!("{rendered}\n"))
        .map_err(|e| format!("Failed to write {}: {e}", user_path.display()))
}

pub type McpToolRoutes = HashMap<String, (String, Vec<String>)>;
pub type DiscoveredMcpTools = (Value, McpToolRoutes, Vec<(String, String)>);

/// Discover enabled tools across all enabled stdio MCP servers in `mcp_servers.runtime.json`.
/// Returns `(openai_tools_array, tool_routes, tool_prompt_summaries)`.
pub async fn discover_all_mcp_tools(cfg: &AppConfig) -> Result<DiscoveredMcpTools, String> {
    let cfg_clone = cfg.clone();
    tokio::task::spawn_blocking(move || discover_all_mcp_tools_sync(&cfg_clone))
        .await
        .map_err(|e| format!("MCP tool discovery task failed: {e}"))?
}

fn discover_all_mcp_tools_sync(cfg: &AppConfig) -> Result<DiscoveredMcpTools, String> {
    let data_dir = resolve_data_dir();
    let runtime_cfg = data_dir.join("mcp_servers.runtime.json");
    if !runtime_cfg.is_file() {
        return Err(format!(
            "Required runtime MCP config not found at {}",
            runtime_cfg.display()
        ));
    }

    let raw = fs::read_to_string(&runtime_cfg)
        .map_err(|e| format!("Failed to read {}: {e}", runtime_cfg.display()))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse {}: {e}", runtime_cfg.display()))?;
    let servers = val["mcpServers"]
        .as_object()
        .ok_or_else(|| format!("Missing 'mcpServers' object in {}", runtime_cfg.display()))?;

    let mut routes = HashMap::new();
    let mut openai_tools = Vec::new();
    let mut summaries = Vec::new();

    for (name, srv) in servers {
        if !cfg.mcp.is_server_enabled(name) {
            continue;
        }
        let cmd = srv["command"]
            .as_str()
            .ok_or_else(|| format!("MCP server '{name}' missing 'command' string"))?;
        let args: Vec<String> = srv["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let tools = list_mcp_server_tools(cmd, &args)?;
        for t in tools {
            if let Some(tname) = t["name"].as_str() {
                if !cfg.mcp.is_tool_enabled(tname) {
                    continue;
                }
                let desc = t["description"].as_str().unwrap_or("").to_string();
                routes.insert(tname.to_string(), (cmd.to_string(), args.clone()));
                summaries.push((tname.to_string(), desc.clone()));
                openai_tools.push(json!({
                    "type": "function",
                    "function": {
                        "name": tname,
                        "description": desc,
                        "parameters": t["inputSchema"].clone()
                    }
                }));
            }
        }
    }

    Ok((Value::Array(openai_tools), routes, summaries))
}

fn read_json_rpc_response_by_id(
    stdout: std::process::ChildStdout,
    expected_id: u64,
) -> Result<Value, String> {
    let reader = BufReader::new(stdout);
    for line_res in reader.lines() {
        let line = line_res.map_err(|e| e.to_string())?;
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
    Err(format!(
        "MCP server closed stdout before returning JSON-RPC response id={expected_id}"
    ))
}

pub fn list_mcp_server_tools(cmd: &str, args: &[String]) -> Result<Vec<Value>, String> {
    let mut child = silent_command(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn MCP server {cmd}: {e}"))?;

    let mut stdin = child.stdin.take().ok_or("Failed to open MCP stdin")?;
    let stdout = child.stdout.take().ok_or("Failed to open MCP stdout")?;

    let init_req = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let list_req = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    writeln!(stdin, "{init_req}").map_err(|e| e.to_string())?;
    writeln!(stdin, "{list_req}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    drop(stdin);

    let resp = read_json_rpc_response_by_id(stdout, 2);
    let _ = child.wait();
    let resp = resp?;
    Ok(resp["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

pub async fn invoke_mcp_server_stdio_async(
    cmd: String,
    args: Vec<String>,
    tool_name: String,
    tool_args: Value,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        invoke_mcp_server_stdio(&cmd, &args, &tool_name, &tool_args)
    })
    .await
    .map_err(|e| format!("MCP tool task failed: {e}"))?
}

pub fn invoke_mcp_server_stdio(
    cmd: &str,
    args: &[String],
    tool_name: &str,
    tool_args: &Value,
) -> Result<String, String> {
    let mut child = silent_command(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn MCP server {cmd}: {e}"))?;

    let mut stdin = child.stdin.take().ok_or("Failed to open MCP stdin")?;
    let stdout = child.stdout.take().ok_or("Failed to open MCP stdout")?;

    let init_req = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let call_req = json!({
        "jsonrpc":"2.0",
        "id":2,
        "method":"tools/call",
        "params":{"name":tool_name,"arguments":tool_args}
    });

    writeln!(stdin, "{init_req}").map_err(|e| e.to_string())?;
    writeln!(stdin, "{call_req}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    drop(stdin);

    let resp = read_json_rpc_response_by_id(stdout, 2);
    let _ = child.wait();
    let resp = resp?;
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if resp["result"]["isError"].as_bool() == Some(true) {
        return Err(if text.is_empty() {
            format!("MCP tool '{tool_name}' failed")
        } else {
            text
        });
    }
    Ok(text)
}

pub fn invoke_mcp_tool_stdio(
    tool_name: &str,
    args: &Value,
    allow_web: bool,
) -> Result<String, String> {
    let bin = resolve_mcp_tools_binary()
        .ok_or_else(|| "gremlin-mcp-tools binary not found".to_string())?;
    let bin_str = bin
        .to_str()
        .ok_or_else(|| "gremlin-mcp-tools path is not valid UTF-8".to_string())?;
    let data_dir = resolve_data_dir();
    let mut cli_args = vec![
        "--data-dir".to_string(),
        data_dir.to_string_lossy().to_string(),
    ];
    if allow_web {
        cli_args.push("--allow-web".to_string());
    }
    invoke_mcp_server_stdio(bin_str, &cli_args, tool_name, args)
}
