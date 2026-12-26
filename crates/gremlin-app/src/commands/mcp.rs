/*
######################################################
||                                                  ||
||  File:       mcp.rs                              ||
||  Abstract:   MCP server & tool config IPC.       ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for MCP server configuration and tool call logs.

use tauri::State;

use crate::AppState;
use crate::commands::weather::{
    clear_weather_badge, is_weather_reporting_enabled, refresh_weather_badge_from_config,
};
use crate::config::resolve_data_dir;
use crate::logging::read_tail_lines;
use crate::sidecar::{McpOverview, ToolCallRecord, add_user_mcp_server, remove_user_mcp_server};

/// Returns whether web-backed MCP tools (`web_dict_lookup`, `wiki_lookup`) are allowed.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_allow_web(state: State<'_, AppState>) -> Result<bool, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?;
    Ok(cfg.mcp.allow_web)
}

/// Enables or disables web-backed MCP tools, persists config, and notifies the sidecar.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned, saving config fails, or updating the sidecar fails.
#[tauri::command]
pub async fn set_allow_web(state: State<'_, AppState>, allow: bool) -> Result<bool, String> {
    let updated = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        cfg.mcp.allow_web = allow;
        cfg.clone()
    };
    let cfg_to_save = updated.clone();
    let sidecar = std::sync::Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || {
        cfg_to_save.save().map_err(|e| e.to_string())?;
        sidecar.set_allow_web(allow).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| format!("Update allow_web task failed: {e}"))??;
    if is_weather_reporting_enabled(&updated) {
        tauri::async_runtime::spawn(async move {
            if let Err(err) = refresh_weather_badge_from_config(&updated).await {
                tracing::warn!(error = %err, "Failed refreshing weather badge after enabling web");
            }
        });
    } else {
        clear_weather_badge();
    }
    Ok(allow)
}

/// Inspects all configured MCP servers and returns their status and discovered tools.
///
/// # Errors
///
/// Returns an error if querying the sidecar MCP pool fails.
#[tauri::command]
pub async fn get_mcp_overview(state: State<'_, AppState>) -> Result<McpOverview, String> {
    state
        .sidecar
        .inspect_mcp_overview()
        .await
        .map_err(|e| e.to_string())
}

/// Updates MCP enablement, web-access flag, and disabled server/tool lists, then refreshes the overview.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned, saving config fails, updating the sidecar fails, or inspecting the updated overview fails.
#[tauri::command]
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "Tauri IPC command arguments match flat frontend invoke payload"
)]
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
        cfg.save().map_err(|e| e.to_string())?;
        cfg.clone()
    };
    let weather_sync_cfg = updated.clone();
    state
        .sidecar
        .update_config(updated)
        .map_err(|e| e.to_string())?;
    if is_weather_reporting_enabled(&weather_sync_cfg) {
        tauri::async_runtime::spawn(async move {
            if let Err(err) = refresh_weather_badge_from_config(&weather_sync_cfg).await {
                tracing::warn!(error = %err, "Failed refreshing weather badge after MCP save");
            }
        });
    } else {
        clear_weather_badge();
    }
    state
        .sidecar
        .inspect_mcp_overview()
        .await
        .map_err(|e| e.to_string())
}

/// Adds a user-configured stdio MCP server to `mcp_servers.json` and returns the refreshed overview.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned, writing the user MCP config fails, or inspecting the overview fails.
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
    add_user_mcp_server(&cfg_snapshot, &name, &command, args).map_err(|e| e.to_string())?;
    state
        .sidecar
        .inspect_mcp_overview()
        .await
        .map_err(|e| e.to_string())
}

/// Removes a user-configured MCP server, prunes its disabled entries from config, and refreshes the overview.
///
/// # Errors
///
/// Returns an error if the config mutex is poisoned, saving config fails, removing the server entry fails, updating the sidecar fails, or inspecting the overview fails.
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
        cfg.save().map_err(|e| e.to_string())?;
        cfg.clone()
    };
    remove_user_mcp_server(&updated, &name).map_err(|e| e.to_string())?;
    let weather_sync_cfg = updated.clone();
    state
        .sidecar
        .update_config(updated)
        .map_err(|e| e.to_string())?;
    if is_weather_reporting_enabled(&weather_sync_cfg) {
        tauri::async_runtime::spawn(async move {
            if let Err(err) = refresh_weather_badge_from_config(&weather_sync_cfg).await {
                tracing::warn!(error = %err, "Failed refreshing weather badge after MCP save");
            }
        });
    } else {
        clear_weather_badge();
    }
    state
        .sidecar
        .inspect_mcp_overview()
        .await
        .map_err(|e| e.to_string())
}

/// Reads up to `limit` (default `20`) recent MCP tool call records from `mcp_tool_calls.log`.
///
/// # Errors
///
/// Returns an error if reading the log file fails due to an I/O error.
#[tauri::command]
pub async fn get_tool_call_logs(limit: Option<usize>) -> Result<Vec<ToolCallRecord>, String> {
    tokio::task::spawn_blocking(move || {
        let log_path = resolve_data_dir().join("mcp_tool_calls.log");
        if !log_path.is_file() {
            return Ok(Vec::new());
        }
        let max_items = limit.unwrap_or(20);
        let tail_lines =
            read_tail_lines(&log_path, max_items.saturating_mul(4).max(32), 256 * 1024)
                .map_err(|e| format!("Failed to read {}: {e}", log_path.display()))?;
        let mut records: Vec<ToolCallRecord> = Vec::new();
        let mut malformed_lines: usize = 0;
        for line in &tail_lines {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<ToolCallRecord>(line) {
                Ok(rec) => records.push(rec),
                Err(_) => malformed_lines += 1,
            }
        }
        if malformed_lines > 0 {
            tracing::warn!(
                path = %log_path.display(),
                malformed_lines,
                "Skipped malformed JSONL lines in MCP tool call log"
            );
        }
        if records.len() > max_items {
            records = records.split_off(records.len() - max_items);
        }
        Ok(records)
    })
    .await
    .map_err(|e| format!("Tool call log task failed: {e}"))?
}

/// Reads up to `limit` (default `150`) recent log lines from `logs/word-gremlin.log`.
///
/// # Errors
///
/// Returns an error if reading the system log file fails due to an I/O error.
#[tauri::command]
pub async fn get_system_logs(limit: Option<usize>) -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(move || {
        let log_path = resolve_data_dir().join("logs").join("word-gremlin.log");
        if !log_path.is_file() {
            return Ok(Vec::new());
        }
        let max_lines = limit.unwrap_or(150).clamp(1, 500);
        read_tail_lines(&log_path, max_lines, 512 * 1024)
            .map_err(|e| format!("Failed to read {}: {e}", log_path.display()))
    })
    .await
    .map_err(|e| format!("System log task failed: {e}"))?
}
