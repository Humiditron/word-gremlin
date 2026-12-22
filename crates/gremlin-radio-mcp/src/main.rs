/*
######################################################
||                                                  ||
||  File:       main.rs                             ||
||  Abstract:   Pandora radio daemon & MCP.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Pandora radio MCP server and background audio daemon.

use gremlin_protocol::creds;
use gremlin_protocol::radio::{DaemonCommand, DaemonResponse, RadioPlayerState, StationEntry};
use pandora::{PandoraClient, PandoraError, StationInfo, TrackInfo};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tracing_subscriber::EnvFilter;

mod blowfish;
mod pandora;

/// Errors returned by the Pandora radio daemon and MCP stdio bridge.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RadioDaemonError {
    /// Pandora API or login error.
    #[error(transparent)]
    Pandora(#[from] PandoraError),
    /// Filesystem or socket I/O failure.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// JSON serialization or deserialization failure.
    #[error("{context}: {source}")]
    Json {
        context: String,
        #[source]
        source: serde_json::Error,
    },
    /// Radio daemon is not currently running or unreachable.
    #[error("{0}")]
    NotRunning(String),
    /// Invalid player state or missing station/track.
    #[error("{0}")]
    InvalidState(String),
    /// Timed out waiting for the radio daemon to start.
    #[error("Timed out waiting for Pandora radio daemon to start.")]
    Timeout,
    /// Other daemon or MCP argument error.
    #[error("{0}")]
    Other(String),
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> Result<(), RadioDaemonError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| RadioDaemonError::Io {
            context: format!("Failed creating {}", parent.display()),
            source,
        })?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(val).map_err(|source| RadioDaemonError::Json {
        context: "Failed serializing JSON".to_string(),
        source,
    })?;
    fs::write(&tmp, body).map_err(|source| RadioDaemonError::Io {
        context: format!("Failed writing {}", tmp.display()),
        source,
    })?;
    fs::rename(&tmp, path)
        .or_else(|_| {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path)
        })
        .map_err(|source| RadioDaemonError::Io {
            context: format!("Failed renaming {}", path.display()),
            source,
        })
}

fn load_radio_state(state_path: &Path) -> RadioPlayerState {
    fs::read_to_string(state_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<RadioPlayerState>(&raw).ok())
        .unwrap_or_default()
}

fn default_data_dir() -> PathBuf {
    if let Ok(v) = env::var("GREMLIN_DATA_DIR") {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(".word-gremlin")))
        .unwrap_or_else(|| PathBuf::from(".word-gremlin"))
}

struct DaemonEngine {
    data_dir: PathBuf,
    state_path: PathBuf,
    client: PandoraClient,
    stations: Vec<StationInfo>,
    queue: VecDeque<TrackInfo>,
    current_track: Option<TrackInfo>,
    state: RadioPlayerState,
}

impl DaemonEngine {
    fn new(data_dir: PathBuf) -> Result<Self, RadioDaemonError> {
        let state_path = data_dir.join("radio_state.json");
        let prev = load_radio_state(&state_path);
        let mut state = RadioPlayerState {
            volume: if prev.volume > 0.0 && prev.volume <= 1.0 {
                prev.volume
            } else {
                0.85
            },
            ..RadioPlayerState::default()
        };
        state.updated_at_ms = now_ms();

        let client = PandoraClient::new()?;
        let mut engine = Self {
            data_dir,
            state_path,
            client,
            stations: Vec::new(),
            queue: VecDeque::new(),
            current_track: None,
            state,
        };
        engine.ensure_logged_in_and_stations()?;
        engine.state.active = true;
        engine.state.playing = false;
        engine.state.paused = true;
        engine.save_state();
        Ok(engine)
    }

    fn save_state(&mut self) {
        self.state.updated_at_ms = now_ms();
        if let Err(err) = write_json_atomic(&self.state_path, &self.state) {
            tracing::warn!(error = %err, "Failed saving radio_state.json");
            self.state.last_error = Some(err.to_string());
        }
    }

    fn ensure_logged_in_and_stations(&mut self) -> Result<(), RadioDaemonError> {
        if !self.client.is_logged_in() {
            let (user, pass, _, _) = creds::resolve_credentials(&self.data_dir);
            if let Err(err) = self.client.login(&user, &pass) {
                self.state.last_error = Some(err.to_string());
                self.save_state();
                return Err(err.into());
            }
        }
        if self.stations.is_empty() {
            match self.client.get_stations() {
                Ok(list) => {
                    self.state.available_stations = list
                        .iter()
                        .map(|s| StationEntry {
                            id: s.id.clone(),
                            name: s.name.clone(),
                        })
                        .collect();
                    self.stations = list;
                    self.state.last_error = None;
                }
                Err(err) => {
                    self.state.last_error = Some(err.to_string());
                    self.save_state();
                    return Err(err.into());
                }
            }
        }
        Ok(())
    }

    fn find_station(&self, query: &str) -> Option<StationInfo> {
        let q = query.trim();
        if q.is_empty() {
            return self.stations.first().cloned();
        }
        if let Some(exact_id) = self.stations.iter().find(|s| s.id == q) {
            return Some(exact_id.clone());
        }
        if let Ok(idx) = q.parse::<usize>() {
            if let Some(st) = self.stations.get(idx) {
                return Some(st.clone());
            }
        }
        let q_lower = q.to_ascii_lowercase();
        self.stations
            .iter()
            .find(|s| s.name.to_ascii_lowercase().contains(&q_lower))
            .cloned()
    }

    fn apply_track(&mut self, track: TrackInfo, station_name: &str, station_id: &str) {
        self.state.active = true;
        self.state.playing = true;
        self.state.paused = false;
        self.state.title.clone_from(&track.title);
        self.state.artist.clone_from(&track.artist);
        self.state.album.clone_from(&track.album);
        self.state.station = station_name.to_string();
        self.state.station_id = station_id.to_string();
        self.state.artwork_url.clone_from(&track.artwork_url);
        self.state.stream_url.clone_from(&track.stream_url);
        self.state.duration_sec = track.duration_sec;
        self.state.loved = track.loved;
        self.state.track_seq = self.state.track_seq.saturating_add(1);
        self.state.last_error = None;
        self.current_track = Some(track);
        self.save_state();
    }

    fn fetch_playlist_for(&mut self, station_id: &str) -> Result<(), RadioDaemonError> {
        let tracks = match self.client.get_playlist(station_id) {
            Ok(t) => t,
            Err(PandoraError::AuthExpired) => {
                // Auth token expired: re-login once
                let (user, pass, _, _) = creds::resolve_credentials(&self.data_dir);
                self.client.login(&user, &pass)?;
                self.client.get_playlist(station_id)?
            }
            Err(err) => return Err(err.into()),
        };
        if tracks.is_empty() {
            return Err(RadioDaemonError::InvalidState(
                "Pandora returned an empty playlist for this station.".to_string(),
            ));
        }
        self.queue.clear();
        self.queue.extend(tracks);
        Ok(())
    }

    fn play_station(&mut self, query: &str) -> Result<(), RadioDaemonError> {
        self.ensure_logged_in_and_stations()?;
        let station = self.find_station(query).ok_or_else(|| {
            let names: Vec<String> = self.stations.iter().map(|s| s.name.clone()).collect();
            RadioDaemonError::InvalidState(format!(
                "No Pandora station matching '{query}' (available: {names:?})"
            ))
        })?;
        self.fetch_playlist_for(&station.id)?;
        let track = self
            .queue
            .pop_front()
            .ok_or_else(|| RadioDaemonError::InvalidState("Playlist was empty".to_string()))?;
        self.apply_track(track, &station.name, &station.id);
        Ok(())
    }

    fn next_track(&mut self) -> Result<(), RadioDaemonError> {
        self.ensure_logged_in_and_stations()?;
        if self.state.station_id.is_empty() {
            let default_q = env::var("GREMLIN_RADIO_DEFAULT_STATION").unwrap_or_default();
            return self.play_station(&default_q);
        }
        let was_paused =
            self.state.active && self.state.paused && !self.state.stream_url.is_empty();
        if self.queue.is_empty() {
            let sid = self.state.station_id.clone();
            self.fetch_playlist_for(&sid)?;
        }
        let track = self
            .queue
            .pop_front()
            .ok_or_else(|| RadioDaemonError::InvalidState("No next track available".to_string()))?;
        let sname = self.state.station.clone();
        let sid = self.state.station_id.clone();
        self.apply_track(track, &sname, &sid);
        if was_paused {
            self.state.paused = true;
            self.state.playing = false;
            self.save_state();
        }
        Ok(())
    }

    fn handle_command(&mut self, cmd: DaemonCommand) -> Result<bool, RadioDaemonError> {
        match cmd {
            DaemonCommand::Ping => Ok(false),
            DaemonCommand::Quit => {
                self.state.active = false;
                self.state.playing = false;
                self.state.paused = false;
                self.state.stream_url.clear();
                self.state.last_error = None;
                self.save_state();
                Ok(true)
            }
            DaemonCommand::PlayStation { query } => {
                self.play_station(&query)?;
                Ok(false)
            }
            DaemonCommand::Next => {
                self.next_track()?;
                Ok(false)
            }
            DaemonCommand::Open => {
                self.state.active = true;
                if self.state.stream_url.is_empty() {
                    self.state.playing = false;
                    self.state.paused = true;
                }
                self.save_state();
                Ok(false)
            }
            DaemonCommand::Play => {
                if self.state.stream_url.is_empty() {
                    let default_q = env::var("GREMLIN_RADIO_DEFAULT_STATION").unwrap_or_default();
                    self.play_station(&default_q)?;
                } else {
                    self.state.active = true;
                    self.state.playing = true;
                    self.state.paused = false;
                    self.save_state();
                }
                Ok(false)
            }
            DaemonCommand::Pause => {
                if self.state.active {
                    self.state.paused = true;
                    self.state.playing = false;
                    self.save_state();
                }
                Ok(false)
            }
            DaemonCommand::Toggle => {
                if self.state.stream_url.is_empty() {
                    let default_q = env::var("GREMLIN_RADIO_DEFAULT_STATION").unwrap_or_default();
                    self.play_station(&default_q)?;
                } else {
                    self.state.active = true;
                    self.state.paused = !self.state.paused;
                    self.state.playing = !self.state.paused;
                    self.save_state();
                }
                Ok(false)
            }
            DaemonCommand::Love => {
                let track = self.current_track.clone().ok_or_else(|| {
                    RadioDaemonError::InvalidState("No active track to love".to_string())
                })?;
                self.client
                    .add_feedback(&track.station_id, &track.track_token, true)?;
                self.state.loved = true;
                self.save_state();
                Ok(false)
            }
            DaemonCommand::Ban => {
                let track = self.current_track.clone().ok_or_else(|| {
                    RadioDaemonError::InvalidState("No active track to ban".to_string())
                })?;
                self.client
                    .add_feedback(&track.station_id, &track.track_token, false)?;
                self.next_track()?;
                Ok(false)
            }
            DaemonCommand::Tired => {
                let track = self
                    .current_track
                    .clone()
                    .ok_or_else(|| RadioDaemonError::InvalidState("No active track".to_string()))?;
                self.client.sleep_song(&track.track_token)?;
                self.next_track()?;
                Ok(false)
            }
            DaemonCommand::SetVolume { volume } => {
                self.state.volume = volume.clamp(0.0, 1.0);
                self.save_state();
                Ok(false)
            }
            DaemonCommand::VolumeUp => {
                self.state.volume = (self.state.volume + 0.1).clamp(0.0, 1.0);
                self.save_state();
                Ok(false)
            }
            DaemonCommand::VolumeDown => {
                self.state.volume = (self.state.volume - 0.1).clamp(0.0, 1.0);
                self.save_state();
                Ok(false)
            }
        }
    }
}

const READY_PREFIX: &str = "GREMLIN_RADIO_READY:";
const ERR_PREFIX: &str = "GREMLIN_RADIO_ERR:";

fn emit_readiness_line(line: &str) {
    let mut stdout = io::stdout();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn run_daemon(data_dir: PathBuf) -> Result<(), RadioDaemonError> {
    let port_file = data_dir.join("radio_daemon.port");
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|source| RadioDaemonError::Io {
        context: "Failed to bind radio daemon".to_string(),
        source,
    })?;
    let port = listener
        .local_addr()
        .map_err(|source| RadioDaemonError::Io {
            context: "Failed to read daemon addr".to_string(),
            source,
        })?
        .port();
    fs::create_dir_all(&data_dir).map_err(|source| RadioDaemonError::Io {
        context: format!("Failed to create {}", data_dir.display()),
        source,
    })?;
    fs::write(&port_file, port.to_string()).map_err(|source| RadioDaemonError::Io {
        context: format!("Failed to write {}", port_file.display()),
        source,
    })?;

    let mut engine = match DaemonEngine::new(data_dir.clone()) {
        Ok(e) => e,
        Err(err) => {
            let mut st = load_radio_state(&data_dir.join("radio_state.json"));
            st.last_error = Some(err.to_string());
            st.playing = false;
            st.updated_at_ms = now_ms();
            let state_path = data_dir.join("radio_state.json");
            if let Err(write_err) = write_json_atomic(&state_path, &st) {
                tracing::warn!(
                    path = %state_path.display(),
                    error = %write_err,
                    "Failed to persist radio daemon startup error state"
                );
            }
            if let Err(rm_err) = fs::remove_file(&port_file) {
                if rm_err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(
                        path = %port_file.display(),
                        error = %rm_err,
                        "Failed to remove stale radio_daemon.port"
                    );
                }
            }
            emit_readiness_line(&format!("{ERR_PREFIX}{err}"));
            return Err(err);
        }
    };
    emit_readiness_line(&format!("{READY_PREFIX}{port}"));

    for stream in listener.incoming().flatten() {
        if let Err(err) = stream.set_read_timeout(Some(Duration::from_secs(5))) {
            tracing::warn!(error = %err, "Failed to set read timeout on radio daemon client");
        }
        if let Err(err) = stream.set_write_timeout(Some(Duration::from_secs(5))) {
            tracing::warn!(error = %err, "Failed to set write timeout on radio daemon client");
        }
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            continue;
        }
        let cmd_str = line.trim_end_matches(&['\r', '\n'][..]);
        let mut writer = &stream;
        let cmd: DaemonCommand = match serde_json::from_str(cmd_str) {
            Ok(c) => c,
            Err(err) => {
                let resp = DaemonResponse::Err {
                    message: format!("Invalid radio command: {err}"),
                };
                if let Ok(json_line) = serde_json::to_string(&resp) {
                    if let Err(io_err) =
                        writeln!(writer, "{json_line}").and_then(|()| writer.flush())
                    {
                        tracing::warn!(error = %io_err, "Failed to write error response");
                    }
                }
                continue;
            }
        };
        match engine.handle_command(cmd) {
            Ok(should_exit) => {
                if let Ok(json_line) = serde_json::to_string(&DaemonResponse::Ok) {
                    if let Err(io_err) =
                        writeln!(writer, "{json_line}").and_then(|()| writer.flush())
                    {
                        tracing::warn!(error = %io_err, "Failed to write ok response");
                    }
                }
                if should_exit {
                    break;
                }
            }
            Err(err) => {
                let msg = err.to_string();
                engine.state.last_error = Some(msg.clone());
                engine.save_state();
                let resp = DaemonResponse::Err { message: msg };
                if let Ok(json_line) = serde_json::to_string(&resp) {
                    if let Err(io_err) =
                        writeln!(writer, "{json_line}").and_then(|()| writer.flush())
                    {
                        tracing::warn!(error = %io_err, "Failed to write error response");
                    }
                }
            }
        }
    }

    let _ = fs::remove_file(&port_file);
    Ok(())
}

fn send_to_daemon(data_dir: &Path, command: &DaemonCommand) -> Result<(), RadioDaemonError> {
    let port_file = data_dir.join("radio_daemon.port");
    let port_str = fs::read_to_string(&port_file)
        .map_err(|_| RadioDaemonError::NotRunning("Radio daemon is not running".to_string()))?;
    let port: u16 = port_str
        .trim()
        .parse()
        .map_err(|_| RadioDaemonError::InvalidState("Invalid radio_daemon.port".to_string()))?;
    let mut stream =
        TcpStream::connect(("127.0.0.1", port)).map_err(|source| RadioDaemonError::Io {
            context: "Failed to connect to radio daemon".to_string(),
            source,
        })?;
    stream.set_read_timeout(Some(Duration::from_secs(15))).ok();
    let payload = serde_json::to_string(command).map_err(|source| RadioDaemonError::Json {
        context: "Failed serializing daemon command".to_string(),
        source,
    })?;
    writeln!(stream, "{payload}").map_err(|source| RadioDaemonError::Io {
        context: "Failed sending command".to_string(),
        source,
    })?;
    stream.flush().ok();
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|source| RadioDaemonError::Io {
            context: "Failed reading daemon response".to_string(),
            source,
        })?;
    let parsed: DaemonResponse =
        serde_json::from_str(resp.trim()).map_err(|source| RadioDaemonError::Json {
            context: "Invalid daemon response".to_string(),
            source,
        })?;
    match parsed {
        DaemonResponse::Ok => Ok(()),
        DaemonResponse::Err { message } => Err(RadioDaemonError::Other(message)),
    }
}

struct RadioClient {
    data_dir: PathBuf,
}

impl RadioClient {
    fn ensure_daemon(&self) -> Result<(), RadioDaemonError> {
        if send_to_daemon(&self.data_dir, &DaemonCommand::Ping).is_ok() {
            return Ok(());
        }
        let self_exe = env::current_exe().map_err(|source| RadioDaemonError::Io {
            context: "Failed to resolve gremlin-radio-mcp exe".to_string(),
            source,
        })?;
        let mut cmd = Command::new(self_exe);
        cmd.arg("--daemon")
            .arg("--data-dir")
            .arg(&self.data_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|source| RadioDaemonError::Io {
            context: "Failed to spawn radio daemon".to_string(),
            source,
        })?;

        let stdout = child.stdout.take().ok_or_else(|| {
            RadioDaemonError::Other("Failed to capture radio daemon readiness stdout".to_string())
        })?;
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let res = match reader.read_line(&mut line) {
                Ok(0) => Err("Radio daemon exited before signaling readiness.".to_string()),
                Ok(_) => Ok(line),
                Err(e) => Err(format!("Failed reading radio daemon readiness: {e}")),
            };
            let _ = tx.send(res);
        });

        let state_path = self.data_dir.join("radio_state.json");
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(line)) => {
                let trimmed = line.trim();
                if trimmed.starts_with(READY_PREFIX) {
                    return Ok(());
                }
                if let Some(err_msg) = trimmed.strip_prefix(ERR_PREFIX) {
                    return Err(RadioDaemonError::Other(err_msg.trim().to_string()));
                }
                if send_to_daemon(&self.data_dir, &DaemonCommand::Ping).is_ok() {
                    return Ok(());
                }
                Err(RadioDaemonError::Other(format!(
                    "Unexpected radio daemon startup output: {trimmed}"
                )))
            }
            Ok(Err(err)) => {
                let st = load_radio_state(&state_path);
                Err(RadioDaemonError::Other(st.last_error.unwrap_or(err)))
            }
            Err(_) => Err(RadioDaemonError::Timeout),
        }
    }

    fn send_command(&self, cmd: DaemonCommand) -> Result<(), RadioDaemonError> {
        self.ensure_daemon()?;
        send_to_daemon(&self.data_dir, &cmd)
    }

    fn quit(&self) {
        let _ = send_to_daemon(&self.data_dir, &DaemonCommand::Quit);
    }
}

fn summarize_state_for_llm(st: &RadioPlayerState) -> Value {
    let station_names: Vec<&str> = st
        .available_stations
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    json!({
        "active": st.active,
        "playing": st.playing,
        "paused": st.paused,
        "title": st.title,
        "artist": st.artist,
        "album": st.album,
        "station": st.station,
        "duration_sec": st.duration_sec,
        "volume": st.volume,
        "loved": st.loved,
        "available_stations": station_names,
        "last_error": st.last_error,
    })
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "radio_now_playing",
            "description": "Read the current Pandora radio track, station, playback status, and available stations.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "radio_play_station",
            "description": "Switch to or start playing a Pandora station matching station_query.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "station_query": { "type": "string", "description": "Station name or partial match" }
                },
                "required": ["station_query"]
            }
        },
        {
            "name": "radio_skip",
            "description": "Skip to the next song on the current Pandora station.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "radio_rate",
            "description": "Rate the currently playing Pandora track: love, ban, or tired.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rating": {
                        "type": "string",
                        "enum": ["love", "ban", "tired"]
                    }
                },
                "required": ["rating"]
            }
        },
        {
            "name": "radio_playback",
            "description": "Control Pandora playback: play, pause, toggle, stop, vol_up, or vol_down.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["play", "pause", "toggle", "stop", "vol_up", "vol_down"]
                    }
                },
                "required": ["action"]
            }
        },
        {
            "name": "radio_quit",
            "description": "Quit the Pandora radio player, stop audio playback, and close the player bar.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }
    ])
}

fn call_tool(client: &RadioClient, name: &str, args: &Value) -> Result<Value, RadioDaemonError> {
    let state_path = client.data_dir.join("radio_state.json");
    match name {
        "radio_now_playing" => {
            client.ensure_daemon()?;
            let st = load_radio_state(&state_path);
            if let Some(err) = &st.last_error {
                return Err(RadioDaemonError::Other(err.clone()));
            }
            Ok(summarize_state_for_llm(&st))
        }
        "radio_play_station" => {
            let query = args["station_query"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RadioDaemonError::Other("Missing required 'station_query'".to_string())
                })?;
            client.send_command(DaemonCommand::PlayStation {
                query: query.to_string(),
            })?;
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_skip" => {
            client.send_command(DaemonCommand::Next)?;
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_rate" => {
            let rating = args["rating"]
                .as_str()
                .map(str::trim)
                .ok_or_else(|| RadioDaemonError::Other("Missing required 'rating'".to_string()))?;
            let cmd = match rating {
                "love" => DaemonCommand::Love,
                "ban" => DaemonCommand::Ban,
                "tired" => DaemonCommand::Tired,
                other => {
                    return Err(RadioDaemonError::Other(format!(
                        "Unsupported rating '{other}'"
                    )));
                }
            };
            client.send_command(cmd)?;
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_playback" => {
            let action = args["action"]
                .as_str()
                .map(str::trim)
                .ok_or_else(|| RadioDaemonError::Other("Missing required 'action'".to_string()))?;
            match action {
                "stop" => {
                    client.quit();
                    let st = load_radio_state(&state_path);
                    return Ok(summarize_state_for_llm(&st));
                }
                "play" => client.send_command(DaemonCommand::Play)?,
                "pause" => client.send_command(DaemonCommand::Pause)?,
                "toggle" => client.send_command(DaemonCommand::Toggle)?,
                "vol_up" => client.send_command(DaemonCommand::VolumeUp)?,
                "vol_down" => client.send_command(DaemonCommand::VolumeDown)?,
                other => {
                    return Err(RadioDaemonError::Other(format!(
                        "Unsupported playback action '{other}'"
                    )));
                }
            }
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_quit" => {
            client.quit();
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        other => Err(RadioDaemonError::Other(format!(
            "Unknown radio MCP tool '{other}'"
        ))),
    }
}

fn run_stdio_mcp(data_dir: PathBuf, autostart: bool) -> Result<(), RadioDaemonError> {
    let client = RadioClient { data_dir };
    if autostart {
        let _ = client.ensure_daemon();
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");

        if method == "notifications/initialized" {
            continue;
        }

        let resp = match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "gremlin-radio-mcp", "version": env!("CARGO_PKG_VERSION") }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or(Value::Null);
                let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let tool_args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match call_tool(&client, tool_name, &tool_args) {
                    Ok(val) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }],
                            "isError": false
                        }
                    }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": err.to_string() }],
                            "isError": true
                        }
                    }),
                }
            }
            "shutdown" => json!({ "jsonrpc": "2.0", "id": id, "result": null }),
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        if id.is_some() {
            let line_out = serde_json::to_string(&resp).unwrap_or_default();
            let _ = writeln!(stdout, "{line_out}");
            let _ = stdout.flush();
        }
    }

    Ok(())
}

fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("gremlin_radio_mcp=info,warn")),
        )
        .with_target(false)
        .init();

    let args: Vec<String> = env::args().skip(1).collect();
    let mut is_daemon = false;
    let mut autostart = false;
    let mut data_dir: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--daemon" => is_daemon = true,
            "--autostart" => autostart = true,
            "--data-dir" => {
                if let Some(val) = args.get(i + 1) {
                    data_dir = Some(PathBuf::from(val));
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }

    let resolved_dir = data_dir.unwrap_or_else(default_data_dir);
    let res = if is_daemon {
        run_daemon(resolved_dir)
    } else {
        run_stdio_mcp(resolved_dir, autostart)
    };
    if let Err(err) = res {
        tracing::error!(error = %err, "gremlin-radio-mcp exited with error");
        std::process::exit(1);
    }
}
