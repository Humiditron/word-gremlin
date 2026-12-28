/*
######################################################
||                                                  ||
||  File:       radio.rs                            ||
||  Abstract:   Radio state and daemon IPC types.   ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Shared Pandora radio state schema and typed daemon TCP IPC commands.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Station metadata entry persisted in `radio_state.json`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StationEntry {
    /// Unique station identifier token.
    pub id: String,
    /// Human-readable station name.
    pub name: String,
}

/// Snapshot of the Pandora radio daemon state shared between `gremlin-radio-mcp` and `word-gremlin`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RadioPlayerState {
    /// Whether the radio daemon is currently active.
    pub active: bool,
    /// Whether audio playback is active.
    pub playing: bool,
    /// Whether playback is currently paused.
    pub paused: bool,
    /// Current track title.
    pub title: String,
    /// Current track artist.
    pub artist: String,
    /// Current track album name.
    pub album: String,
    /// Current station display name.
    pub station: String,
    /// Current station identifier token.
    pub station_id: String,
    /// URL to album artwork for the current track.
    pub artwork_url: String,
    /// Audio stream URL for the current track.
    pub stream_url: String,
    /// Track duration in seconds.
    pub duration_sec: u32,
    /// Playback volume in `[0.0, 1.0]`.
    pub volume: f32,
    /// Whether the current track has been marked loved.
    pub loved: bool,
    /// Monotonically increasing sequence counter for track transitions.
    pub track_seq: u64,
    /// Available stations for the authenticated account.
    pub available_stations: Vec<StationEntry>,
    /// Most recent daemon error message, if any.
    pub last_error: Option<String>,
    /// Unix epoch timestamp in milliseconds of the last state update.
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

/// Line-delimited JSON command sent to the `gremlin-radio-mcp` local TCP daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonCommand {
    /// Health-check ping.
    Ping,
    /// Shut down the radio daemon cleanly.
    Quit,
    /// Open or refresh the station list and initial track.
    Open,
    /// Resume or start playback.
    Play,
    /// Pause playback.
    Pause,
    /// Toggle play/pause state.
    Toggle,
    /// Advance to the next track.
    Next,
    /// Send positive feedback for the current track.
    Love,
    /// Ban the current track and advance.
    Ban,
    /// Temporarily snooze the current track and advance.
    Tired,
    /// Switch to a station matching `query`.
    PlayStation {
        /// Station name or ID query string.
        query: String,
    },
    /// Set playback volume.
    SetVolume {
        /// Target volume level.
        volume: f32,
    },
    /// Increase playback volume.
    VolumeUp,
    /// Decrease playback volume.
    VolumeDown,
}

/// Line-delimited JSON response returned by the `gremlin-radio-mcp` local TCP daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DaemonResponse {
    /// Command succeeded.
    Ok,
    /// Command failed with an error message.
    Err {
        /// Human-readable failure description.
        message: String,
    },
}

/// Errors returned while sending a line-delimited JSON command to the local radio daemon.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RadioIpcError {
    /// `radio_daemon.port` is missing or unreadable, indicating the daemon is not running.
    #[error("{0}")]
    NotRunning(String),
    /// `radio_daemon.port` contains a malformed port number.
    #[error("{0}")]
    InvalidPort(String),
    /// Socket connect, timeout, read, or write failure.
    #[error("{context}: {source}")]
    Io {
        /// Operation context.
        context: String,
        /// Underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// Command serialization or response deserialization failure.
    #[error("{context}: {source}")]
    Json {
        /// Operation context.
        context: String,
        /// Underlying JSON error.
        #[source]
        source: serde_json::Error,
    },
    /// The daemon returned an application-level error response.
    #[error("{0}")]
    Daemon(String),
}

/// Send a single [`DaemonCommand`] to the local radio daemon identified by
/// `<data_dir>/radio_daemon.port` and wait up to 15 seconds for its [`DaemonResponse`].
///
/// # Errors
///
/// Returns [`RadioIpcError`] if the daemon is not running, the port file is invalid,
/// socket I/O or JSON framing fails, or the daemon replies with [`DaemonResponse::Err`].
pub fn send_daemon_command(data_dir: &Path, command: &DaemonCommand) -> Result<(), RadioIpcError> {
    let port_file = data_dir.join("radio_daemon.port");
    let port_str = fs::read_to_string(&port_file)
        .map_err(|_| RadioIpcError::NotRunning("Radio daemon is not running".to_string()))?;
    let port: u16 = port_str
        .trim()
        .parse()
        .map_err(|_| RadioIpcError::InvalidPort("Invalid radio_daemon.port".to_string()))?;
    let mut stream =
        TcpStream::connect(("127.0.0.1", port)).map_err(|source| RadioIpcError::Io {
            context: "Failed to connect to radio daemon".to_string(),
            source,
        })?;
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .map_err(|source| RadioIpcError::Io {
            context: "Failed to set read timeout on radio daemon socket".to_string(),
            source,
        })?;
    let payload = serde_json::to_string(command).map_err(|source| RadioIpcError::Json {
        context: "Failed serializing daemon command".to_string(),
        source,
    })?;
    writeln!(stream, "{payload}").map_err(|source| RadioIpcError::Io {
        context: "Failed sending command".to_string(),
        source,
    })?;
    stream.flush().map_err(|source| RadioIpcError::Io {
        context: "Failed flushing daemon command".to_string(),
        source,
    })?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader
        .read_line(&mut resp)
        .map_err(|source| RadioIpcError::Io {
            context: "Failed reading daemon response".to_string(),
            source,
        })?;
    let parsed: DaemonResponse =
        serde_json::from_str(resp.trim()).map_err(|source| RadioIpcError::Json {
            context: "Invalid daemon response".to_string(),
            source,
        })?;
    match parsed {
        DaemonResponse::Ok => Ok(()),
        DaemonResponse::Err { message } => Err(RadioIpcError::Daemon(message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_command_round_trip() {
        let cmds = vec![
            DaemonCommand::Ping,
            DaemonCommand::Quit,
            DaemonCommand::PlayStation {
                query: "Synthwave Radio".to_string(),
            },
            DaemonCommand::SetVolume { volume: 0.65 },
        ];
        for cmd in cmds {
            let line = serde_json::to_string(&cmd).unwrap();
            let decoded: DaemonCommand = serde_json::from_str(&line).unwrap();
            assert_eq!(cmd, decoded);
        }
    }

    #[test]
    fn daemon_response_round_trip() {
        let ok = DaemonResponse::Ok;
        let err = DaemonResponse::Err {
            message: "No active track".to_string(),
        };
        assert_eq!(
            serde_json::from_str::<DaemonResponse>(&serde_json::to_string(&ok).unwrap()).unwrap(),
            ok
        );
        assert_eq!(
            serde_json::from_str::<DaemonResponse>(&serde_json::to_string(&err).unwrap()).unwrap(),
            err
        );
    }

    #[test]
    fn radio_player_state_defaults() {
        let st = RadioPlayerState::default();
        assert!(!st.active);
        assert!((st.volume - 0.85).abs() < f32::EPSILON);
        let with_station = RadioPlayerState {
            available_stations: vec![StationEntry {
                id: "1".to_string(),
                name: "Chill".to_string(),
            }],
            ..st
        };
        let json = serde_json::to_string(&with_station).unwrap();
        let decoded: RadioPlayerState = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.available_stations.len(), 1);
    }

    mod proptests {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn prop_daemon_command_json_round_trip(
                station in ".*",
                volume in 0.0f32..=1.0f32,
            ) {
                let cmds = vec![
                    DaemonCommand::Ping,
                    DaemonCommand::Open,
                    DaemonCommand::Play,
                    DaemonCommand::Pause,
                    DaemonCommand::Toggle,
                    DaemonCommand::Next,
                    DaemonCommand::Love,
                    DaemonCommand::Ban,
                    DaemonCommand::Tired,
                    DaemonCommand::Quit,
                    DaemonCommand::PlayStation { query: station },
                    DaemonCommand::SetVolume { volume },
                ];
                for cmd in cmds {
                    let s = serde_json::to_string(&cmd).expect("serialize cmd");
                    let back: DaemonCommand = serde_json::from_str(&s).expect("deserialize cmd");
                    prop_assert_eq!(back, cmd);
                }
            }

            #[test]
            fn prop_daemon_response_json_round_trip(msg in ".*") {
                for resp in [DaemonResponse::Ok, DaemonResponse::Err { message: msg }] {
                    let s = serde_json::to_string(&resp).expect("serialize resp");
                    let back: DaemonResponse = serde_json::from_str(&s).expect("deserialize resp");
                    prop_assert_eq!(back, resp);
                }
            }
        }
    }
}
