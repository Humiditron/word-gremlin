/*
######################################################
||                                                  ||
||  File:       radio.rs                            ||
||  Abstract:   Pandora radio & badge IPC.          ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

use crate::badges::{read_active_badges, ExternalBadge};
use crate::config::{resolve_data_dir, AppConfig};
use crate::sidecar::mcp::resolve_radio_mcp_binary;
use crate::AppState;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::State;

const HASH_PREFIX: &str = "WGPH1";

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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StationEntry {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RadioPlayerState {
    pub active: bool,
    pub playing: bool,
    pub paused: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub station: String,
    pub station_id: String,
    pub artwork_url: String,
    pub stream_url: String,
    pub duration_sec: u32,
    pub volume: f32,
    pub loved: bool,
    pub track_seq: u64,
    pub available_stations: Vec<StationEntry>,
    pub last_error: Option<String>,
    pub updated_at_ms: u64,
}

impl Default for RadioPlayerState {
    fn default() -> Self {
        Self {
            active: false,
            playing: false,
            paused: false,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            station: String::new(),
            station_id: String::new(),
            artwork_url: String::new(),
            stream_url: String::new(),
            duration_sec: 0,
            volume: 0.85,
            loved: false,
            track_seq: 0,
            available_stations: Vec::new(),
            last_error: None,
            updated_at_ms: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredCreds {
    username: String,
    password: String,
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn hex_decode(s: &str) -> Result<Vec<u8>, ()> {
    let bytes = s.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(());
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let sub = std::str::from_utf8(pair).map_err(|_| ())?;
        let val = u8::from_str_radix(sub, 16).map_err(|_| ())?;
        out.push(val);
    }
    Ok(out)
}

fn machine_secret() -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"word-gremlin-player-hash-v1:");
    for var in ["COMPUTERNAME", "HOSTNAME", "USERNAME", "USER"] {
        if let Ok(val) = std::env::var(var) {
            h.update(val.as_bytes());
        }
        h.update(b":");
    }
    h.finalize().to_vec()
}

fn keystream_xor(secret: &[u8], salt: &[u8], input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut counter: u32 = 0;
    let mut offset = 0usize;
    while offset < input.len() {
        let mut h = Sha256::new();
        h.update(secret);
        h.update(salt);
        h.update(counter.to_le_bytes());
        let block = h.finalize();
        let take = (input.len() - offset).min(block.len());
        for i in 0..take {
            out.push(input[offset + i] ^ block[i]);
        }
        offset += take;
        counter = counter.wrapping_add(1);
    }
    out
}

fn compute_mac(secret: &[u8], salt: &[u8], cipher: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b"mac:");
    h.update(secret);
    h.update(salt);
    h.update(cipher);
    hex_encode(&h.finalize())
}

fn save_player_hash(data_dir: &Path, username: &str, password: &str) -> Result<(), String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Failed to create {}: {e}", data_dir.display()))?;
    let path = data_dir.join("player.hash");
    let creds = StoredCreds {
        username: username.trim().to_string(),
        password: password.to_string(),
    };
    let json =
        serde_json::to_vec(&creds).map_err(|e| format!("Failed serializing credentials: {e}"))?;

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut salt_h = Sha256::new();
    salt_h.update(nanos.to_le_bytes());
    salt_h.update(std::process::id().to_le_bytes());
    let salt_full = salt_h.finalize();
    let salt = &salt_full[..16];

    let secret = machine_secret();
    let cipher = keystream_xor(&secret, salt, &json);
    let mac = compute_mac(&secret, salt, &cipher);

    let line = format!(
        "{HASH_PREFIX}:{}:{}:{}",
        hex_encode(salt),
        hex_encode(&cipher),
        mac
    );
    fs::write(&path, line).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}

fn load_player_hash(data_dir: &Path) -> StoredCreds {
    let path = data_dir.join("player.hash");
    let Ok(raw) = fs::read_to_string(&path) else {
        return StoredCreds::default();
    };
    let parts: Vec<&str> = raw.trim().split(':').collect();
    if parts.len() != 4 || parts[0] != HASH_PREFIX {
        return StoredCreds::default();
    }
    let Ok(salt) = hex_decode(parts[1]) else {
        return StoredCreds::default();
    };
    let Ok(cipher) = hex_decode(parts[2]) else {
        return StoredCreds::default();
    };
    let secret = machine_secret();
    if compute_mac(&secret, &salt, &cipher) != parts[3] {
        return StoredCreds::default();
    }
    let plain = keystream_xor(&secret, &salt, &cipher);
    serde_json::from_slice(&plain).unwrap_or_default()
}

fn resolve_radio_credentials(data_dir: &Path) -> (String, String, bool, bool) {
    let stored = load_player_hash(data_dir);
    let env_user = std::env::var("PANDORA_USER")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let env_pass = std::env::var("PANDORA_PASSWORD")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let has_env_user = env_user.is_some();
    let has_env_pass = env_pass.is_some();
    (
        env_user.unwrap_or(stored.username),
        env_pass.unwrap_or(stored.password),
        has_env_user,
        has_env_pass,
    )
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
    let (_, _, has_env_user, has_env_password) = resolve_radio_credentials(&data_dir);
    let running = send_daemon_command(&data_dir, "__PING__")
        .map(|r| r == "OK")
        .unwrap_or(false);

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

fn send_daemon_command(data_dir: &Path, command: &str) -> Result<String, String> {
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
    writeln!(stream, "{command}").map_err(|e| format!("Failed sending command: {e}"))?;
    stream.flush().ok();
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|e| format!("Failed reading daemon response: {e}"))?;
    let trimmed = resp.trim();
    if let Some(err) = trimmed.strip_prefix("ERR:") {
        Err(err.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub(crate) fn spawn_radio_daemon_if_ready(cfg: &AppConfig) -> Result<(), String> {
    let data_dir = resolve_data_dir();
    if let Ok(resp) = send_daemon_command(&data_dir, "__PING__") {
        if resp == "OK" {
            return Ok(());
        }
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
        if send_daemon_command(&data_dir, "__PING__").is_ok() {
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
    let _ = send_daemon_command(&data_dir, "QUIT");
}

#[tauri::command]
pub fn get_radio_settings(state: State<'_, AppState>) -> Result<RadioSettings, String> {
    let cfg = state
        .config
        .lock()
        .map_err(|_| "Config mutex poisoned".to_string())?;
    Ok(build_radio_settings(&cfg))
}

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

    state.sidecar.update_config(updated_cfg.clone());
    let data_dir = resolve_data_dir();
    let effective_password = if password.is_empty() {
        load_player_hash(&data_dir).password
    } else {
        password
    };
    save_player_hash(&data_dir, &username, &effective_password)?;

    if !enabled {
        stop_radio_daemon_if_running();
    }

    Ok(build_radio_settings(&updated_cfg))
}

#[tauri::command]
pub fn get_radio_state() -> RadioPlayerState {
    read_radio_state_file(&resolve_data_dir())
}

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
            let _ = send_daemon_command(&data_dir, "QUIT");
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
        "open" => "OPEN".to_string(),
        "play" => "PLAY".to_string(),
        "pause" => "PAUSE".to_string(),
        "toggle" => "TOGGLE".to_string(),
        "next" | "skip" => "NEXT".to_string(),
        "love" => "LOVE".to_string(),
        "ban" => "BAN".to_string(),
        "tired" => "TIRED".to_string(),
        "play_station" => {
            let q = value.unwrap_or_default();
            format!("PLAY_STATION:{}", q.trim())
        }
        "volume" => {
            let v = value.unwrap_or_else(|| "0.85".to_string());
            format!("VOL:{}", v.trim())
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

#[tauri::command]
pub fn get_external_badges() -> Vec<ExternalBadge> {
    let badges_dir = resolve_data_dir().join("badges");
    read_active_badges(&badges_dir)
}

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
                send_daemon_command(&data_dir, "NEXT")?;
                return Ok(());
            }
            if let Ok(resp) = send_daemon_command(&data_dir, "TOGGLE") {
                if resp == "OK" {
                    return Ok(());
                }
            }
            spawn_radio_daemon_if_ready(&cfg)
        })
        .await
        .map_err(|e| format!("Badge click task failed: {e}"))??;
    }
    Ok(())
}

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
