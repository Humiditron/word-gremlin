/*
######################################################
||                                                  ||
||  File:     radio.rs                              ||
||  Abstract: Pandora radio & badge IPC.            ||
||  Date:     12/11/2026                            ||
||  Author:   Humiditron and Gemini                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC handlers for Pandora radio playback, credentials, and external badges.

use crate::badges::{read_active_badges, ExternalBadge};
use crate::config::{resolve_data_dir, AppConfig};
use crate::sidecar::mcp::resolve_radio_mcp_binary;
use crate::AppState;
use gremlin_protocol::creds::{load_player_hash, resolve_credentials, save_player_hash};
use gremlin_protocol::radio::{DaemonCommand, DaemonResponse, RadioPlayerState};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;
use tauri::State;

/// Radio settings snapshot returned to the frontend Settings drawer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RadioSettings {
    pub enabled: bool,
    pub provider: String,
    pub username: String,
    pub password: String,
    pub has_password: bool,
    pub has_env_user: bool,
    pub has_env_password: bool,
    pub default_station: String,
    pub autostart: bool,
    pub squelch_on_speak: bool,
    pub running: bool,
    pub hash_path: String,
}

fn read_radio_state_file(data_dir: &Path) -> RadioPlayerState {
    let path = data_dir.join("radio_state.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<RadioPlayerState>(&raw).ok())
        .unwrap_or_default()
}

fn build_radio_settings(cfg: &AppConfig) -> RadioSettings {
    let data_dir = resolve_data_dir();
    let stored = load_player_hash(&data_dir);
    let (_, _, has_env_user, has_env_password) = resolve_credentials(&data_dir);
    let running = send_daemon_command(&data_dir, &DaemonCommand::Ping).is_ok();

    RadioSettings {
        enabled: cfg.radio.enabled,
        provider: cfg.radio.provider.clone(),
        username: stored.username,
        password: String::new(),
        has_password: !stored.password.is_empty(),
        has_env_user,
        has_env_password,
        default_station: cfg.radio.default_station.clone(),
        autostart: cfg.radio.autostart,
        squelch_on_speak: cfg.radio.squelch_on_speak,
        running,
        hash_path: data_dir.join("player.hash").to_string_lossy().to_string(),
    }
}

fn send_daemon_command(data_dir: &Path, command: &DaemonCommand) -> Result<(), String> {
    let port_file = data_dir.join("radio_daemon.port");
    let port_str =
        fs::read_to_string(&port_file).map_err(|_| "Radio daemon is not running".to_string())?;
    let port: u16 = port_str
        .trim()
        .parse()
        .map_err(|_| "Invalid radio_daemon.port".to_string())?;
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|e| format!("Failed to connect to radio daemon: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
    let payload = serde_json::to_string(command)
        .map_err(|e| format!("Failed serializing daemon command: {e}"))?;
    writeln!(stream, "{payload}").map_err(|e| format!("Failed sending command: {e}"))?;
    stream.flush().ok();
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|e| format!("Failed reading daemon response: {e}"))?;
    let parsed: DaemonResponse =
        serde_json::from_str(resp.trim()).map_err(|e| format!("Invalid daemon response: {e}"))?;
    match parsed {
        DaemonResponse::Ok => Ok(()),
        DaemonResponse::Err { message } => Err(message),
    }
}

pub(crate) fn spawn_radio_daemon_if_ready(cfg: &AppConfig) -> Result<(), String> {
    let data_dir = resolve_data_dir();
    if send_daemon_command(&data_dir, &DaemonCommand::Ping).is_ok() {
        return Ok(());
    }
    let radio_mcp = resolve_radio_mcp_binary().ok_or_else(|| {
        "gremlin-radio-mcp binary not found in target/{release,debug} or alongside executable."
            .to_string()
    })?;
    let mut cmd = Command::new(radio_mcp);
    cmd.arg("--daemon")
        .arg("--data-dir")
        .arg(&data_dir)
        .env("GREMLIN_DATA_DIR", &data_dir)
        .env("GREMLIN_RADIO_DEFAULT_STATION", &cfg.radio.default_station)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to start radio daemon: {e}"))?;

    for _ in 0..40 {
        std::thread::sleep(Duration::from_millis(120));
        if send_daemon_command(&data_dir, &DaemonCommand::Ping).is_ok() {
            return Ok(());
        }
        let st = read_radio_state_file(&data_dir);
        if let Some(err) = st.last_error {
            return Err(err);
        }
    }
    Err("Timed out waiting for Pandora radio daemon to start.".to_string())
}

pub(crate) fn stop_radio_daemon_if_running() {
    let data_dir = resolve_data_dir();
    let _ = send_daemon_command(&data_dir, &DaemonCommand::Quit);
}

/// Returns the current radio configuration and daemon status.
///
/// # Errors
///
/// Returns an error if the configuration mutex is poisoned.
#[tauri::command]
pub fn get_radio_settings(state: State<'_, AppState>) -> Result<RadioSettings, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config mutex poisoned".to_string())?;
    Ok(build_radio_settings(&cfg))
}

/// Saves radio preferences and encrypted Pandora credentials.
///
/// # Errors
///
/// Returns an error if the configuration mutex is poisoned, config persistence fails,
/// or writing `player.hash` fails.
#[tauri::command]
pub fn save_radio_settings(
    state: State<'_, AppState>,
    enabled: bool,
    username: String,
    password: String,
    default_station: String,
    autostart: bool,
    squelch_on_speak: Option<bool>,
) -> Result<RadioSettings, String> {
    let updated_cfg = {
        let mut cfg = state
            .config
            .lock()
            .map_err(|_| "Config mutex poisoned".to_string())?;
        cfg.radio.enabled = enabled;
        cfg.radio.default_station = default_station.trim().to_string();
        cfg.radio.autostart = autostart;
        if let Some(sq) = squelch_on_speak {
            cfg.radio.squelch_on_speak = sq;
        }

        if enabled {
            cfg.mcp
                .disabled_servers
                .retain(|s| !s.eq_ignore_ascii_case("radio"));
            cfg.mcp.disabled_tools.retain(|t| {
                let lower = t.to_ascii_lowercase();
                !lower.starts_with("radio::") && !lower.starts_with("radio_")
            });
        }

        cfg.save()?;
        cfg.clone()
    };

    if let Err(err) = state.sidecar.update_config(updated_cfg.clone()) {
        tracing::warn!("Failed to sync MCP runtime config: {err}");
    }
    let data_dir = resolve_data_dir();
    let effective_password = if password.is_empty() {
        load_player_hash(&data_dir).password
    } else {
        password
    };
    save_player_hash(&data_dir, &username, &effective_password).map_err(|e| e.to_string())?;

    if !enabled {
        stop_radio_daemon_if_running();
    }

    Ok(build_radio_settings(&updated_cfg))
}

/// Returns the latest persisted Pandora player state snapshot.
#[tauri::command]
pub fn get_radio_state() -> RadioPlayerState {
    read_radio_state_file(&resolve_data_dir())
}

/// Dispatches a playback or station action to the Pandora radio daemon.
///
/// # Errors
///
/// Returns an error if the action is unsupported, the daemon fails to start,
/// or the daemon rejects the command.
#[tauri::command]
pub async fn radio_control(
    state: State<'_, AppState>,
    action: String,
    value: Option<String>,
) -> Result<RadioPlayerState, String> {
    let data_dir = resolve_data_dir();
    let act = action.trim().to_ascii_lowercase();
    if act == "quit" || act == "stop" {
        return tokio::task::spawn_blocking(move || {
            let _ = send_daemon_command(&data_dir, &DaemonCommand::Quit);
            Ok(read_radio_state_file(&data_dir))
        })
        .await
        .map_err(|e| format!("Radio control task failed: {e}"))?;
    }

    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config mutex poisoned".to_string())?
        .clone();

    let cmd = match act.as_str() {
        "open" => DaemonCommand::Open,
        "play" => DaemonCommand::Play,
        "pause" => DaemonCommand::Pause,
        "toggle" => DaemonCommand::Toggle,
        "next" | "skip" => DaemonCommand::Next,
        "love" => DaemonCommand::Love,
        "ban" => DaemonCommand::Ban,
        "tired" => DaemonCommand::Tired,
        "play_station" => DaemonCommand::PlayStation {
            query: value.unwrap_or_default().trim().to_string(),
        },
        "volume" => {
            let v_str = value.unwrap_or_else(|| "0.85".to_string());
            let volume: f32 = v_str
                .trim()
                .parse()
                .map_err(|_| format!("Invalid volume value '{v_str}'"))?;
            DaemonCommand::SetVolume { volume }
        }
        other => return Err(format!("Unsupported radio action '{other}'")),
    };

    tokio::task::spawn_blocking(move || {
        spawn_radio_daemon_if_ready(&cfg)?;
        send_daemon_command(&data_dir, &cmd)?;
        Ok(read_radio_state_file(&data_dir))
    })
    .await
    .map_err(|e| format!("Radio control task failed: {e}"))?
}

/// Returns active external header badges from `.word-gremlin/badges/`.
#[tauri::command]
pub fn get_external_badges() -> Vec<ExternalBadge> {
    let badges_dir = resolve_data_dir().join("badges");
    read_active_badges(&badges_dir)
}

/// Handles clicks on header badges such as the radio mini-controller.
///
/// # Errors
///
/// Returns an error if the configuration mutex is poisoned or the daemon command fails.
#[tauri::command]
pub async fn badge_click(
    state: State<'_, AppState>,
    id: String,
    action: Option<String>,
) -> Result<(), String> {
    if id.trim() == "radio" {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config mutex poisoned".to_string())?
            .clone();
        tokio::task::spawn_blocking(move || {
            let data_dir = resolve_data_dir();
            if action.as_deref() == Some("skip") {
                send_daemon_command(&data_dir, &DaemonCommand::Next)?;
                return Ok(());
            }
            if send_daemon_command(&data_dir, &DaemonCommand::Toggle).is_ok() {
                return Ok(());
            }
            spawn_radio_daemon_if_ready(&cfg)
        })
        .await
        .map_err(|e| format!("Badge click task failed: {e}"))??;
    }
    Ok(())
}

/// Restarts the Pandora radio daemon and returns updated settings.
///
/// # Errors
///
/// Returns an error if the configuration mutex is poisoned or the daemon fails to restart.
#[tauri::command]
pub async fn relaunch_radio_daemon(state: State<'_, AppState>) -> Result<RadioSettings, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config mutex poisoned".to_string())?
        .clone();
    tokio::task::spawn_blocking(move || {
        stop_radio_daemon_if_running();
        std::thread::sleep(Duration::from_millis(200));
        spawn_radio_daemon_if_ready(&cfg)?;
        Ok(build_radio_settings(&cfg))
    })
    .await
    .map_err(|e| format!("Radio relaunch task failed: {e}"))?
}

/// Stops the Pandora radio daemon if running and returns updated settings.
///
/// # Errors
///
/// Returns an error if the configuration mutex is poisoned or the background task fails.
#[tauri::command]
pub async fn stop_radio_daemon(state: State<'_, AppState>) -> Result<RadioSettings, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config mutex poisoned".to_string())?
        .clone();
    tokio::task::spawn_blocking(move || {
        stop_radio_daemon_if_running();
        std::thread::sleep(Duration::from_millis(120));
        Ok(build_radio_settings(&cfg))
    })
    .await
    .map_err(|e| format!("Radio stop task failed: {e}"))?
}
