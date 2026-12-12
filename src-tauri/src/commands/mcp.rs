/*
######################################################
||                                                  ||
||  File:       mcp.rs                              ||
||  Abstract:   MCP server & tool config IPC.       ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for MCP server configuration and tool call logs.

use crate::config::resolve_data_dir;
use crate::sidecar::{add_user_mcp_server, remove_user_mcp_server, McpOverview, ToolCallRecord};
use crate::AppState;
use tauri::State;

#[tauri::command]
pub fn get_allow_web(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.mcp.allow_web)
}

#[tauri::command]
pub fn set_allow_web(state: State<'_, AppState>, allow: bool) -> Result<bool, String> {
    let mut cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    cfg.mcp.allow_web = allow;
    cfg.save()?;
    state
        .sidecar
        .set_allow_web(allow)
        .map_err(|e| e.to_string())?;
    Ok(allow)
}

#[tauri::command]
pub async fn get_mcp_overview(state: State<'_, AppState>) -> Result<McpOverview, String> {
    state.sidecar.inspect_mcp_overview().await
}

#[tauri::command]
pub async fn save_mcp_settings(
    state: State<'_, AppState>,
    enabled: bool,
    allow_web: bool,
    disabled_servers: Vec<String>,
    disabled_tools: Vec<String>,
) -> Result<McpOverview, String> {
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.mcp.enabled = enabled;
        cfg.mcp.allow_web = allow_web;
        cfg.mcp.disabled_servers = disabled_servers;
        cfg.mcp.disabled_tools = disabled_tools;
        cfg.save()?;
        cfg.clone()
    };
    state
        .sidecar
        .update_config(updated)
        .map_err(|e| e.to_string())?;
    state.sidecar.inspect_mcp_overview().await
}

#[tauri::command]
pub async fn add_mcp_server(
    state: State<'_, AppState>,
    name: String,
    command: String,
    args: Vec<String>,
) -> Result<McpOverview, String> {
    let cfg_snapshot = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.clone()
    };
    add_user_mcp_server(&cfg_snapshot, &name, &command, args)?;
    state.sidecar.inspect_mcp_overview().await
}

#[tauri::command]
pub async fn remove_mcp_server(
    state: State<'_, AppState>,
    name: String,
) -> Result<McpOverview, String> {
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.mcp
            .disabled_servers
            .retain(|s| !s.eq_ignore_ascii_case(&name));
        let prefix = format!("{name}::");
        cfg.mcp.disabled_tools.retain(|t| !t.starts_with(&prefix));
        cfg.save()?;
        cfg.clone()
    };
    remove_user_mcp_server(&updated, &name)?;
    state
        .sidecar
        .update_config(updated)
        .map_err(|e| e.to_string())?;
    state.sidecar.inspect_mcp_overview().await
}

#[tauri::command]
pub fn get_tool_call_logs(limit: Option<usize>) -> Result<Vec<ToolCallRecord>, String> {
    let log_path = resolve_data_dir().join("mcp_tool_calls.log");
    if !log_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&log_path)
        .map_err(|e| format!("Failed to read {}: {e}", log_path.display()))?;
    let max_items = limit.unwrap_or(20);
    let mut records: Vec<ToolCallRecord> = raw
        .lines()
        .filter_map(|line| serde_json::from_str::<ToolCallRecord>(line).ok())
        .collect();
    if records.len() > max_items {
        records = records.split_off(records.len() - max_items);
    }
    Ok(records)
}
