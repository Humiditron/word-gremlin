/*
######################################################
||                                                  ||
||  File:       pandora.rs                          ||
||  Abstract:   Pure-Rust Pandora JSON client.      ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Pure-Rust Pandora JSON API client ported from `libpiano` (`pianobar`: https://codeberg.org/purplesym/pianobar).

use crate::blowfish::Blowfish;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;

const RPC_BASE: &str = "https://tuner.pandora.com/services/json/";
const PARTNER_USER: &str = "android";
const PARTNER_PASSWORD: &str = "AC7IBG09A3DTSYM4R41UJWL07VLN8JI7";
const DEVICE_MODEL: &str = "android-generic";
const IN_KEY: &[u8] = b"R=U!LH$O2B#";
const OUT_KEY: &[u8] = b"6#26FRL$ZWD";

/// Errors returned by [`PandoraClient`] operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum PandoraError {
    #[error("Pandora auth token expired (code 1001)")]
    AuthExpired,
    #[error("Pandora API error ({code}): {message}")]
    Api { code: i64, message: String },
    #[error("Pandora HTTP {status}: {body}")]
    Http {
        status: reqwest::StatusCode,
        body: String,
    },
    #[error("Pandora network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("Invalid Pandora JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

impl From<&str> for PandoraError {
    fn from(s: &str) -> Self {
        Self::Other(s.to_string())
    }
}

impl From<String> for PandoraError {
    fn from(s: String) -> Self {
        Self::Other(s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationInfo {
    pub id: String,
    pub name: String,
    pub is_quickmix: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub station_id: String,
    pub track_token: String,
    pub artwork_url: String,
    pub stream_url: String,
    pub duration_sec: u32,
    pub loved: bool,
}

pub struct PandoraClient {
    http: Client,
    bf_in: Blowfish,
    bf_out: Blowfish,
    partner_id: i64,
    partner_auth_token: String,
    user_id: String,
    user_auth_token: String,
    time_offset: i64,
}

impl PandoraClient {
    pub fn new() -> Result<Self, PandoraError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(20))
            .user_agent("word-gremlin-radio/0.1")
            .build()
            .map_err(|e| {
                PandoraError::Other(format!("Failed to build Pandora HTTP client: {e}"))
            })?;
        Ok(Self {
            http,
            bf_in: Blowfish::new(IN_KEY),
            bf_out: Blowfish::new(OUT_KEY),
            partner_id: 0,
            partner_auth_token: String::new(),
            user_id: String::new(),
            user_auth_token: String::new(),
            time_offset: 0,
        })
    }

    fn now_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn sync_time(&self) -> i64 {
        Self::now_secs() - self.time_offset
    }

    pub fn is_logged_in(&self) -> bool {
        !self.user_auth_token.is_empty() && !self.user_id.is_empty()
    }

    fn post_rpc(&self, query: &str, body: &str) -> Result<Value, PandoraError> {
        let url = format!("{RPC_BASE}?{query}");
        let resp = self
            .http
            .post(&url)
            .header("Content-Type", "text/plain")
            .body(body.to_string())
            .send()?;

        let status = resp.status();
        let text = resp.text()?;
        if !status.is_success() {
            return Err(PandoraError::Http { status, body: text });
        }

        let v: Value = serde_json::from_str(&text)?;
        let stat = v.get("stat").and_then(Value::as_str).unwrap_or("");
        if stat != "ok" {
            let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
            let msg = v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Unknown Pandora API error");
            if code == 1001 {
                return Err(PandoraError::AuthExpired);
            }
            return Err(PandoraError::Api {
                code,
                message: msg.to_string(),
            });
        }
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    }

    pub fn login(&mut self, username: &str, password: &str) -> Result<(), PandoraError> {
        if username.trim().is_empty() || password.is_empty() {
            return Err(PandoraError::Other("Pandora username or password is empty. Save credentials in Settings -> Radio & Music.".to_string()));
        }

        // Step 0: auth.partnerLogin (unencrypted over HTTPS)
        let partner_body = json!({
            "username": PARTNER_USER,
            "password": PARTNER_PASSWORD,
            "deviceModel": DEVICE_MODEL,
            "version": "5",
            "includeUrls": true,
        });
        let partner_res = self.post_rpc("method=auth.partnerLogin", &partner_body.to_string())?;
        let partner_token = partner_res
            .get("partnerAuthToken")
            .and_then(Value::as_str)
            .ok_or("Missing partnerAuthToken")?
            .to_string();
        let partner_id = partner_res
            .get("partnerId")
            .and_then(|v| {
                v.as_i64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
            })
            .ok_or_else(|| format!("Missing partnerId in response: {partner_res}"))?;
        let sync_enc = partner_res
            .get("syncTime")
            .and_then(Value::as_str)
            .ok_or("Missing syncTime")?;
        let dec = self.bf_in.decrypt_ecb_hex(sync_enc)?;
        if dec.len() <= 4 {
            return Err(PandoraError::Other("Invalid syncTime payload".to_string()));
        }
        let ts_digits: String = dec[4..]
            .iter()
            .map(|&b| b as char)
            .take_while(|c| c.is_ascii_digit())
            .collect();
        let server_ts: i64 = ts_digits
            .parse()
            .map_err(|_| PandoraError::Other(format!("Invalid server syncTime '{ts_digits}'")))?;
        self.time_offset = Self::now_secs() - server_ts;
        self.partner_id = partner_id;
        self.partner_auth_token = partner_token;

        // Step 1: auth.userLogin (Blowfish-ECB encrypted)
        let user_body = json!({
            "loginType": "user",
            "username": username.trim(),
            "password": password,
            "partnerAuthToken": self.partner_auth_token,
            "syncTime": self.sync_time(),
        });
        let enc_body = self.bf_out.encrypt_ecb_hex(&user_body.to_string());
        let query = format!(
            "method=auth.userLogin&auth_token={}&partner_id={}",
            urlencoding::encode(&self.partner_auth_token),
            self.partner_id
        );
        let user_res = self.post_rpc(&query, &enc_body)?;
        self.user_id = user_res
            .get("userId")
            .and_then(Value::as_str)
            .ok_or("Missing userId in userLogin")?
            .to_string();
        self.user_auth_token = user_res
            .get("userAuthToken")
            .and_then(Value::as_str)
            .ok_or("Missing userAuthToken in userLogin")?
            .to_string();

        Ok(())
    }

    fn post_authed(&self, method: &str, mut payload: Value) -> Result<Value, PandoraError> {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("userAuthToken".to_string(), json!(self.user_auth_token));
            obj.insert("syncTime".to_string(), json!(self.sync_time()));
        }
        let enc = self.bf_out.encrypt_ecb_hex(&payload.to_string());
        let query = format!(
            "method={}&auth_token={}&partner_id={}&user_id={}",
            method,
            urlencoding::encode(&self.user_auth_token),
            self.partner_id,
            urlencoding::encode(&self.user_id)
        );
        self.post_rpc(&query, &enc)
    }

    pub fn get_stations(&self) -> Result<Vec<StationInfo>, PandoraError> {
        let res = self.post_authed("user.getStationList", json!({ "returnAllStations": true }))?;
        let Some(arr) = res.get("stations").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        let mut out = Vec::with_capacity(arr.len());
        for s in arr {
            let id = s
                .get("stationToken")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let name = s
                .get("stationName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let is_quickmix = s
                .get("isQuickMix")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if !id.is_empty() && !name.is_empty() {
                out.push(StationInfo {
                    id,
                    name,
                    is_quickmix,
                });
            }
        }
        Ok(out)
    }

    pub fn get_playlist(&self, station_id: &str) -> Result<Vec<TrackInfo>, PandoraError> {
        let res = self.post_authed(
            "station.getPlaylist",
            json!({
                "stationToken": station_id,
                "includeTrackLength": true,
            }),
        )?;
        let Some(items) = res.get("items").and_then(Value::as_array) else {
            return Ok(Vec::new());
        };
        let mut tracks = Vec::new();
        for item in items {
            let Some(artist) = item.get("artistName").and_then(Value::as_str) else {
                continue;
            };
            let title = item
                .get("songName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let album = item
                .get("albumName")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let track_token = item
                .get("trackToken")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let item_station_id = item
                .get("stationId")
                .and_then(Value::as_str)
                .unwrap_or(station_id)
                .to_string();
            let artwork_url = item
                .get("albumArtUrl")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let duration_sec = item
                .get("trackLength")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
                })
                .unwrap_or(0) as u32;
            let loved = item
                .get("songRating")
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                })
                .unwrap_or(0)
                == 1;

            let stream_url = ["highQuality", "mediumQuality", "lowQuality"]
                .iter()
                .find_map(|q| {
                    item.get("audioUrlMap")
                        .and_then(|m| m.get(*q))
                        .and_then(|qobj| qobj.get("audioUrl"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("")
                .to_string();

            if !stream_url.is_empty() && !title.is_empty() {
                tracks.push(TrackInfo {
                    title,
                    artist: artist.to_string(),
                    album,
                    station_id: item_station_id,
                    track_token,
                    artwork_url,
                    stream_url,
                    duration_sec,
                    loved,
                });
            }
        }
        Ok(tracks)
    }

    pub fn add_feedback(
        &self,
        station_id: &str,
        track_token: &str,
        is_positive: bool,
    ) -> Result<(), PandoraError> {
        let _ = self.post_authed(
            "station.addFeedback",
            json!({
                "stationToken": station_id,
                "trackToken": track_token,
                "isPositive": is_positive,
            }),
        )?;
        Ok(())
    }

    pub fn sleep_song(&self, track_token: &str) -> Result<(), PandoraError> {
        let _ = self.post_authed(
            "user.sleepSong",
            json!({
                "trackToken": track_token,
            }),
        )?;
        Ok(())
    }
}
