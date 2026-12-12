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

mod blowfish;
mod creds;
mod pandora;

use pandora::{PandoraClient, StationInfo, TrackInfo};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StationEntry {
    id: String,
    name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct RadioState {
    active: bool,
    playing: bool,
    paused: bool,
    title: String,
    artist: String,
    album: String,
    station: String,
    station_id: String,
    artwork_url: String,
    stream_url: String,
    duration_sec: u32,
    volume: f32,
    loved: bool,
    track_seq: u64,
    available_stations: Vec<StationEntry>,
    last_error: Option<String>,
    updated_at_ms: u64,
}

impl Default for RadioState {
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

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn write_json_atomic<T: Serialize>(path: &Path, val: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body =
        serde_json::to_string_pretty(val).map_err(|e| format!("Failed serializing JSON: {e}"))?;
    fs::write(&tmp, body).map_err(|e| format!("Failed writing {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path)
        .or_else(|_| {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path)
        })
        .map_err(|e| format!("Failed renaming {}: {e}", path.display()))
}

fn load_radio_state(state_path: &Path) -> RadioState {
    fs::read_to_string(state_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<RadioState>(&raw).ok())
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
    state: RadioState,
}

impl DaemonEngine {
    fn new(data_dir: PathBuf) -> Result<Self, String> {
        let state_path = data_dir.join("radio_state.json");
        let prev = load_radio_state(&state_path);
        let mut state = RadioState {
            volume: if prev.volume > 0.0 && prev.volume <= 1.0 {
                prev.volume
            } else {
                0.85
            },
            ..RadioState::default()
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
        let _ = write_json_atomic(&self.state_path, &self.state);
    }

    fn ensure_logged_in_and_stations(&mut self) -> Result<(), String> {
        if !self.client.is_logged_in() {
            let (user, pass, _, _) = creds::resolve_credentials(&self.data_dir);
            if let Err(err) = self.client.login(&user, &pass) {
                self.state.last_error = Some(err.clone());
                self.save_state();
                return Err(err);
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
                    self.state.last_error = Some(err.clone());
                    self.save_state();
                    return Err(err);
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
        self.state.title = track.title.clone();
        self.state.artist = track.artist.clone();
        self.state.album = track.album.clone();
        self.state.station = station_name.to_string();
        self.state.station_id = station_id.to_string();
        self.state.artwork_url = track.artwork_url.clone();
        self.state.stream_url = track.stream_url.clone();
        self.state.duration_sec = track.duration_sec;
        self.state.loved = track.loved;
        self.state.track_seq = self.state.track_seq.saturating_add(1);
        self.state.last_error = None;
        self.current_track = Some(track);
        self.save_state();
    }

    fn fetch_playlist_for(&mut self, station_id: &str) -> Result<(), String> {
        let tracks = match self.client.get_playlist(station_id) {
            Ok(t) => t,
            Err(err) if err.contains("(1001)") => {
                // Auth token expired: re-login once
                let (user, pass, _, _) = creds::resolve_credentials(&self.data_dir);
                self.client.login(&user, &pass)?;
                self.client.get_playlist(station_id)?
            }
            Err(err) => return Err(err),
        };
        if tracks.is_empty() {
            return Err("Pandora returned an empty playlist for this station.".to_string());
        }
        self.queue.clear();
        self.queue.extend(tracks);
        Ok(())
    }

    fn play_station(&mut self, query: &str) -> Result<(), String> {
        self.ensure_logged_in_and_stations()?;
        let station = self.find_station(query).ok_or_else(|| {
            let names: Vec<String> = self.stations.iter().map(|s| s.name.clone()).collect();
            format!("No Pandora station matching '{query}' (available: {names:?})")
        })?;
        self.fetch_playlist_for(&station.id)?;
        let track = self
            .queue
            .pop_front()
            .ok_or_else(|| "Playlist was empty".to_string())?;
        self.apply_track(track, &station.name, &station.id);
        Ok(())
    }

    fn next_track(&mut self) -> Result<(), String> {
        self.ensure_logged_in_and_stations()?;
        if self.state.station_id.is_empty() {
            let default_q = env::var("GREMLIN_RADIO_DEFAULT_STATION").unwrap_or_default();
            return self.play_station(&default_q);
        }
        if self.queue.is_empty() {
            let sid = self.state.station_id.clone();
            self.fetch_playlist_for(&sid)?;
        }
        let track = self
            .queue
            .pop_front()
            .ok_or_else(|| "No next track available".to_string())?;
        let sname = self.state.station.clone();
        let sid = self.state.station_id.clone();
        self.apply_track(track, &sname, &sid);
        Ok(())
    }

    fn handle_command(&mut self, cmd: &str) -> Result<bool, String> {
        if cmd == "__PING__" {
            return Ok(false);
        }
        if cmd == "__STOP__" || cmd == "QUIT" {
            self.state.active = false;
            self.state.playing = false;
            self.state.paused = false;
            self.state.stream_url.clear();
            self.state.last_error = None;
            self.save_state();
            return Ok(true);
        }
        if let Some(query) = cmd.strip_prefix("PLAY_STATION:") {
            self.play_station(query)?;
            return Ok(false);
        }
        if cmd == "NEXT" {
            self.next_track()?;
            return Ok(false);
        }
        if cmd == "OPEN" {
            self.state.active = true;
            if self.state.stream_url.is_empty() {
                self.state.playing = false;
                self.state.paused = true;
            }
            self.save_state();
            return Ok(false);
        }
        if cmd == "PLAY" {
            if self.state.stream_url.is_empty() {
                let default_q = env::var("GREMLIN_RADIO_DEFAULT_STATION").unwrap_or_default();
                self.play_station(&default_q)?;
            } else {
                self.state.active = true;
                self.state.playing = true;
                self.state.paused = false;
                self.save_state();
            }
            return Ok(false);
        }
        if cmd == "PAUSE" {
            if self.state.active {
                self.state.paused = true;
                self.state.playing = false;
                self.save_state();
            }
            return Ok(false);
        }
        if cmd == "TOGGLE" {
            if self.state.stream_url.is_empty() {
                let default_q = env::var("GREMLIN_RADIO_DEFAULT_STATION").unwrap_or_default();
                self.play_station(&default_q)?;
            } else {
                self.state.active = true;
                self.state.paused = !self.state.paused;
                self.state.playing = !self.state.paused;
                self.save_state();
            }
            return Ok(false);
        }
        if cmd == "LOVE" {
            let track = self
                .current_track
                .clone()
                .ok_or_else(|| "No active track to love".to_string())?;
            self.client
                .add_feedback(&track.station_id, &track.track_token, true)?;
            self.state.loved = true;
            self.save_state();
            return Ok(false);
        }
        if cmd == "BAN" {
            let track = self
                .current_track
                .clone()
                .ok_or_else(|| "No active track to ban".to_string())?;
            self.client
                .add_feedback(&track.station_id, &track.track_token, false)?;
            self.next_track()?;
            return Ok(false);
        }
        if cmd == "TIRED" {
            let track = self
                .current_track
                .clone()
                .ok_or_else(|| "No active track".to_string())?;
            self.client.sleep_song(&track.track_token)?;
            self.next_track()?;
            return Ok(false);
        }
        if let Some(v_str) = cmd.strip_prefix("VOL:") {
            let v: f32 = v_str
                .trim()
                .parse()
                .map_err(|_| "Invalid volume value".to_string())?;
            self.state.volume = v.clamp(0.0, 1.0);
            self.save_state();
            return Ok(false);
        }
        if cmd == "VOL_UP" {
            self.state.volume = (self.state.volume + 0.1).clamp(0.0, 1.0);
            self.save_state();
            return Ok(false);
        }
        if cmd == "VOL_DOWN" {
            self.state.volume = (self.state.volume - 0.1).clamp(0.0, 1.0);
            self.save_state();
            return Ok(false);
        }
        Err(format!("Unknown radio command '{cmd}'"))
    }
}

fn run_daemon(data_dir: PathBuf) -> Result<(), String> {
    let port_file = data_dir.join("radio_daemon.port");
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Failed to bind radio daemon: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("Failed to read daemon addr: {e}"))?
        .port();
    fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Failed to create {}: {e}", data_dir.display()))?;
    fs::write(&port_file, port.to_string())
        .map_err(|e| format!("Failed to write {}: {e}", port_file.display()))?;

    let mut engine = match DaemonEngine::new(data_dir.clone()) {
        Ok(e) => e,
        Err(err) => {
            let mut st = load_radio_state(&data_dir.join("radio_state.json"));
            st.last_error = Some(err.clone());
            st.playing = false;
            st.updated_at_ms = now_ms();
            let _ = write_json_atomic(&data_dir.join("radio_state.json"), &st);
            let _ = fs::remove_file(&port_file);
            return Err(err);
        }
    };

    for stream in listener.incoming().flatten() {
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            continue;
        }
        let cmd_str = line.trim_end_matches(&['\r', '\n'][..]);
        let mut writer = &stream;
        match engine.handle_command(cmd_str) {
            Ok(should_exit) => {
                let _ = writeln!(writer, "OK");
                let _ = writer.flush();
                if should_exit {
                    break;
                }
            }
            Err(err) => {
                engine.state.last_error = Some(err.clone());
                engine.save_state();
                let _ = writeln!(writer, "ERR:{err}");
                let _ = writer.flush();
            }
        }
    }

    let _ = fs::remove_file(&port_file);
    Ok(())
}

fn send_to_daemon(data_dir: &Path, command: &str) -> Result<String, String> {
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

struct RadioClient {
    data_dir: PathBuf,
}

impl RadioClient {
    fn ensure_daemon(&self) -> Result<(), String> {
        if let Ok(resp) = send_to_daemon(&self.data_dir, "__PING__") {
            if resp == "OK" {
                return Ok(());
            }
        }
        let self_exe = env::current_exe()
            .map_err(|e| format!("Failed to resolve gremlin-radio-mcp exe: {e}"))?;
        let mut cmd = Command::new(self_exe);
        cmd.arg("--daemon")
            .arg("--data-dir")
            .arg(&self.data_dir)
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
            .map_err(|e| format!("Failed to spawn radio daemon: {e}"))?;

        let state_path = self.data_dir.join("radio_state.json");
        for _ in 0..40 {
            thread::sleep(Duration::from_millis(120));
            if send_to_daemon(&self.data_dir, "__PING__").is_ok() {
                return Ok(());
            }
            let st = load_radio_state(&state_path);
            if let Some(err) = st.last_error {
                return Err(err);
            }
        }
        Err("Timed out waiting for Pandora radio daemon to start.".to_string())
    }

    fn send_command(&self, cmd: &str) -> Result<(), String> {
        self.ensure_daemon()?;
        send_to_daemon(&self.data_dir, cmd)?;
        Ok(())
    }

    fn quit(&self) {
        let _ = send_to_daemon(&self.data_dir, "QUIT");
    }
}

fn summarize_state_for_llm(st: &RadioState) -> Value {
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

fn call_tool(client: &RadioClient, name: &str, args: &Value) -> Result<Value, String> {
    let state_path = client.data_dir.join("radio_state.json");
    match name {
        "radio_now_playing" => {
            client.ensure_daemon()?;
            let st = load_radio_state(&state_path);
            if let Some(err) = &st.last_error {
                return Err(err.clone());
            }
            Ok(summarize_state_for_llm(&st))
        }
        "radio_play_station" => {
            let query = args["station_query"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "Missing required 'station_query'".to_string())?;
            client.send_command(&format!("PLAY_STATION:{query}"))?;
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_skip" => {
            client.send_command("NEXT")?;
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_rate" => {
            let rating = args["rating"]
                .as_str()
                .map(str::trim)
                .ok_or_else(|| "Missing required 'rating'".to_string())?;
            let cmd = match rating {
                "love" => "LOVE",
                "ban" => "BAN",
                "tired" => "TIRED",
                other => return Err(format!("Unsupported rating '{other}'")),
            };
            client.send_command(cmd)?;
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_playback" => {
            let action = args["action"]
                .as_str()
                .map(str::trim)
                .ok_or_else(|| "Missing required 'action'".to_string())?;
            match action {
                "stop" => {
                    client.quit();
                    let st = load_radio_state(&state_path);
                    return Ok(summarize_state_for_llm(&st));
                }
                "play" => client.send_command("PLAY")?,
                "pause" => client.send_command("PAUSE")?,
                "toggle" => client.send_command("TOGGLE")?,
                "vol_up" => client.send_command("VOL_UP")?,
                "vol_down" => client.send_command("VOL_DOWN")?,
                other => return Err(format!("Unsupported playback action '{other}'")),
            }
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        "radio_quit" => {
            client.quit();
            let st = load_radio_state(&state_path);
            Ok(summarize_state_for_llm(&st))
        }
        other => Err(format!("Unknown radio MCP tool '{other}'")),
    }
}

fn run_stdio_mcp(data_dir: PathBuf, autostart: bool) -> Result<(), String> {
    let client = RadioClient { data_dir };
    if autostart {
        let _ = client.ensure_daemon();
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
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
                            "content": [{ "type": "text", "text": err }],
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

use std::io;

fn main() {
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
        eprintln!("[gremlin-radio-mcp] {err}");
        std::process::exit(1);
    }
}
