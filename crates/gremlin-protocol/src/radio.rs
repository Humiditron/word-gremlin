/*
######################################################
||                                                  ||
||  File:     radio.rs                              ||
||  Abstract: Radio state and daemon IPC types.     ||
||  Date:     12/11/2026                            ||
||  Author:   Humiditron and Gemini                 ||
||                                                  ||
######################################################
*/

//! Shared Pandora radio state schema and typed daemon TCP IPC commands.

use serde::{Deserialize, Serialize};

/// Station metadata entry persisted in `radio_state.json`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct StationEntry {
    pub id: String,
    pub name: String,
}

/// Snapshot of the Pandora radio daemon state shared between `gremlin-radio-mcp` and `word-gremlin`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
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

/// Line-delimited JSON command sent to the `gremlin-radio-mcp` local TCP daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum DaemonCommand {
    Ping,
    Quit,
    Open,
    Play,
    Pause,
    Toggle,
    Next,
    Love,
    Ban,
    Tired,
    PlayStation { query: String },
    SetVolume { volume: f32 },
    VolumeUp,
    VolumeDown,
}

/// Line-delimited JSON response returned by the `gremlin-radio-mcp` local TCP daemon.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DaemonResponse {
    Ok,
    Err { message: String },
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
}
