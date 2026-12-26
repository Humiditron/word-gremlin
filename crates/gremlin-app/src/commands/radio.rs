/*
######################################################
||                                                  ||
||  File:       radio.rs                            ||
||  Abstract:   Pandora radio & badge IPC.          ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC handlers for Pandora radio playback, credentials, and external badges.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use gremlin_protocol::creds::{load_player_hash, resolve_credentials, save_player_hash};
use gremlin_protocol::radio::{DaemonCommand, DaemonResponse, RadioPlayerState};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::AppState;
use crate::badges::{ExternalBadge, read_active_badges};
use crate::config::{AppConfig, resolve_data_dir};
use crate::job_object::assign_child_to_daemon_job;
use crate::sidecar::resolve_radio_mcp_binary;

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
    let raw = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return RadioPlayerState::default();
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "Failed to read radio_state.json");
            return RadioPlayerState::default();
        }
    };
    match serde_json::from_str::<RadioPlayerState>(&raw) {
        Ok(state) => state,
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "Failed to parse radio_state.json");
            RadioPlayerState::default()
        }
    }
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
    if let Err(err) = stream.set_read_timeout(Some(Duration::from_secs(15))) {
        tracing::warn!(error = %err, "Failed to set read timeout on radio daemon socket");
    }
    let payload = serde_json::to_string(command)
        .map_err(|e| format!("Failed serializing daemon command: {e}"))?;
    writeln!(stream, "{payload}").map_err(|e| format!("Failed sending command: {e}"))?;
    stream
        .flush()
        .map_err(|e| format!("Failed flushing daemon command: {e}"))?;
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

pub fn spawn_radio_daemon_if_ready(cfg: &AppConfig) -> Result<(), String> {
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
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start radio daemon: {e}"))?;
    assign_child_to_daemon_job(&child);

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture radio daemon readiness stdout".to_string())?;
    let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let res = match reader.read_line(&mut line) {
            Ok(0) => Err("Radio daemon exited before signaling readiness.".to_string()),
            Ok(_) => Ok(line),
            Err(e) => Err(format!("Failed reading radio daemon readiness: {e}")),
        };
        let _ = tx.send(res);
    });

    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(Ok(line)) => {
            let trimmed = line.trim();
            if trimmed.starts_with("GREMLIN_RADIO_READY:") {
                return Ok(());
            }
            if let Some(err_msg) = trimmed.strip_prefix("GREMLIN_RADIO_ERR:") {
                return Err(err_msg.trim().to_string());
            }
            if send_daemon_command(&data_dir, &DaemonCommand::Ping).is_ok() {
                return Ok(());
            }
            Err(format!("Unexpected radio daemon startup output: {trimmed}"))
        }
        Ok(Err(err)) => {
            let st = read_radio_state_file(&data_dir);
            Err(st.last_error.unwrap_or(err))
        }
        Err(_) => Err("Timed out waiting for Pandora radio daemon to start.".to_string()),
    }
}

pub fn stop_radio_daemon_if_running() {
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
#[expect(
    clippy::too_many_arguments,
    clippy::fn_params_excessive_bools,
    reason = "Tauri IPC command arguments match flat frontend invoke payload"
)]
pub async fn save_radio_settings(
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

        cfg.clone()
    };

    let cfg_for_worker = updated_cfg.clone();
    let sidecar = std::sync::Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || {
        cfg_for_worker.save().map_err(|e| e.to_string())?;
        if let Err(err) = sidecar.update_config(cfg_for_worker.clone()) {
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
        Ok(build_radio_settings(&cfg_for_worker))
    })
    .await
    .map_err(|e| format!("Save radio settings task failed: {e}"))?
}

/// Returns the latest persisted Pandora player state snapshot.
#[tauri::command]
pub fn get_radio_state() -> RadioPlayerState {
    read_radio_state_file(&resolve_data_dir())
}

/// Typed playback and station control actions accepted by [`radio_control`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RadioControlAction {
    Open,
    Play,
    Pause,
    Toggle,
    #[serde(alias = "skip")]
    Next,
    Love,
    Ban,
    Tired,
    PlayStation,
    Volume,
    #[serde(alias = "stop")]
    Quit,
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
    action: RadioControlAction,
    value: Option<String>,
) -> Result<RadioPlayerState, String> {
    let data_dir = resolve_data_dir();
    if action == RadioControlAction::Quit {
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

    let cmd = match action {
        RadioControlAction::Open => DaemonCommand::Open,
        RadioControlAction::Play => DaemonCommand::Play,
        RadioControlAction::Pause => DaemonCommand::Pause,
        RadioControlAction::Toggle => DaemonCommand::Toggle,
        RadioControlAction::Next => DaemonCommand::Next,
        RadioControlAction::Love => DaemonCommand::Love,
        RadioControlAction::Ban => DaemonCommand::Ban,
        RadioControlAction::Tired => DaemonCommand::Tired,
        RadioControlAction::PlayStation => DaemonCommand::PlayStation {
            query: value.unwrap_or_default().trim().to_string(),
        },
        RadioControlAction::Volume => {
            let v_str = value.unwrap_or_else(|| "0.85".to_string());
            let volume: f32 = v_str
                .trim()
                .parse()
                .map_err(|_| format!("Invalid volume value '{v_str}'"))?;
            DaemonCommand::SetVolume { volume }
        }
        RadioControlAction::Quit => unreachable!("Quit handled above"),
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
        Ok(build_radio_settings(&cfg))
    })
    .await
    .map_err(|e| format!("Radio stop task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radio_control_action_serde_and_aliases() {
        assert_eq!(
            serde_json::from_str::<RadioControlAction>("\"toggle\"").expect("toggle"),
            RadioControlAction::Toggle
        );
        assert_eq!(
            serde_json::from_str::<RadioControlAction>("\"skip\"").expect("skip alias"),
            RadioControlAction::Next
        );
        assert_eq!(
            serde_json::from_str::<RadioControlAction>("\"next\"").expect("next"),
            RadioControlAction::Next
        );
        assert_eq!(
            serde_json::from_str::<RadioControlAction>("\"stop\"").expect("stop alias"),
            RadioControlAction::Quit
        );
        assert!(serde_json::from_str::<RadioControlAction>("\"invalid_action\"").is_err());
    }

    #[test]
    fn read_radio_state_file_defaults_when_missing() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let state = read_radio_state_file(dir.path());
        assert!(!state.playing);
        assert_eq!(state.station_id, "");
    }
}
