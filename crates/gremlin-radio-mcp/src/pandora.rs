/*
######################################################
||                                                  ||
||  File:       pandora.rs                          ||
||  Abstract:   Pure-Rust Pandora JSON client.      ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Pure-Rust Pandora JSON API client ported from `libpiano` (`pianobar`: <https://codeberg.org/purplesym/pianobar>).

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

use crate::blowfish::Blowfish;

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

/// HTTP RPC transport abstraction for [`PandoraClient`], enabling deterministic mock testing.
pub trait PandoraTransport: Send + Sync {
    /// Sends a raw POST RPC request to `url` with `body` and returns `(status_code, response_text)`.
    ///
    /// # Errors
    ///
    /// Returns [`PandoraError::Network`] or [`PandoraError::Other`] if the HTTP call fails.
    fn post_rpc(
        &self,
        url: &str,
        body: &str,
    ) -> Result<(reqwest::StatusCode, String), PandoraError>;
}

struct ReqwestPandoraTransport(Client);

impl PandoraTransport for ReqwestPandoraTransport {
    fn post_rpc(
        &self,
        url: &str,
        body: &str,
    ) -> Result<(reqwest::StatusCode, String), PandoraError> {
        let resp = self
            .0
            .post(url)
            .header("Content-Type", "text/plain")
            .body(body.to_string())
            .send()?;
        let status = resp.status();
        let text = resp.text()?;
        Ok((status, text))
    }
}

pub struct PandoraClient {
    transport: Arc<dyn PandoraTransport>,
    bf_in: Blowfish,
    bf_out: Blowfish,
    partner_id: i64,
    partner_auth_token: String,
    user_id: String,
    user_auth_token: String,
    time_offset: i64,
}

impl PandoraClient {
    /// Creates a new unauthenticated [`PandoraClient`] with configured HTTP timeouts.
    ///
    /// # Errors
    ///
    /// Returns an error if building the underlying `reqwest::blocking::Client` fails.
    pub fn new() -> Result<Self, PandoraError> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(20))
            .user_agent("word-gremlin-radio/0.1")
            .build()
            .map_err(|e| {
                PandoraError::Other(format!("Failed to build Pandora HTTP client: {e}"))
            })?;
        Ok(Self::with_transport(Arc::new(ReqwestPandoraTransport(
            http,
        ))))
    }

    /// Creates a new unauthenticated [`PandoraClient`] backed by a custom [`PandoraTransport`].
    #[must_use]
    pub fn with_transport(transport: Arc<dyn PandoraTransport>) -> Self {
        Self {
            transport,
            bf_in: Blowfish::new(IN_KEY),
            bf_out: Blowfish::new(OUT_KEY),
            partner_id: 0,
            partner_auth_token: String::new(),
            user_id: String::new(),
            user_auth_token: String::new(),
            time_offset: 0,
        }
    }

    fn now_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    }

    fn sync_time(&self) -> i64 {
        Self::now_secs() - self.time_offset
    }

    /// Returns `true` if both `user_auth_token` and `user_id` are populated from a prior login.
    #[must_use]
    pub const fn is_logged_in(&self) -> bool {
        !self.user_auth_token.is_empty() && !self.user_id.is_empty()
    }

    fn post_rpc(&self, query: &str, body: &str) -> Result<Value, PandoraError> {
        let url = format!("{RPC_BASE}?{query}");
        let (status, text) = self.transport.post_rpc(&url, body)?;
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

    /// Authenticates partner and user sessions against Pandora's JSON RPC API and stores session tokens.
    ///
    /// # Errors
    ///
    /// Returns an error if `username` or `password` is empty, partner/user decryption fails,
    /// HTTP transport fails, or Pandora returns a non-`ok` status.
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
        let Some(ts_slice) = dec.get(4..) else {
            return Err(PandoraError::Other("Invalid syncTime payload".to_string()));
        };
        let ts_digits: String = ts_slice
            .iter()
            .map(|&b| b as char)
            .take_while(char::is_ascii_digit)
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

    /// Fetches the authenticated user's Pandora station list.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is expired, HTTP transport fails, or Pandora returns an API error.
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

    /// Fetches the next batch of playable tracks for `station_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is expired, HTTP transport fails, or Pandora returns an API error.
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

    /// Submits positive (thumb-up) or negative (thumb-down) feedback for `track_token` on `station_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is expired, HTTP transport fails, or Pandora returns an API error.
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

    /// Marks `track_token` as tired/snoozed so Pandora skips it for 30 days.
    ///
    /// # Errors
    ///
    /// Returns an error if the session is expired, HTTP transport fails, or Pandora returns an API error.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct MockTransport {
        responses: Mutex<VecDeque<(reqwest::StatusCode, String)>>,
        recorded: Mutex<Vec<(String, String)>>,
    }

    impl MockTransport {
        fn new(responses: Vec<(reqwest::StatusCode, String)>) -> Self {
            Self {
                responses: Mutex::new(VecDeque::from(responses)),
                recorded: Mutex::new(Vec::new()),
            }
        }
    }

    impl PandoraTransport for MockTransport {
        fn post_rpc(
            &self,
            url: &str,
            body: &str,
        ) -> Result<(reqwest::StatusCode, String), PandoraError> {
            self.recorded
                .lock()
                .map_err(|_| PandoraError::Other("recorded mutex poisoned".to_string()))?
                .push((url.to_string(), body.to_string()));
            self.responses
                .lock()
                .map_err(|_| PandoraError::Other("responses mutex poisoned".to_string()))?
                .pop_front()
                .ok_or_else(|| PandoraError::Other("No mock response queued".to_string()))
        }
    }

    fn encrypted_sync_time() -> String {
        let bf_in = Blowfish::new(IN_KEY);
        bf_in.encrypt_ecb_hex("00001700000000")
    }

    fn partner_ok_json() -> String {
        json!({
            "stat": "ok",
            "result": {
                "partnerAuthToken": "P_TOKEN",
                "partnerId": "42",
                "syncTime": encrypted_sync_time(),
            }
        })
        .to_string()
    }

    fn user_ok_json() -> String {
        json!({
            "stat": "ok",
            "result": {
                "userId": "U_123",
                "userAuthToken": "U_TOKEN",
            }
        })
        .to_string()
    }

    #[test]
    fn login_stations_playlist_and_feedback_succeed() {
        let transport = Arc::new(MockTransport::new(vec![
            (reqwest::StatusCode::OK, partner_ok_json()),
            (reqwest::StatusCode::OK, user_ok_json()),
            (
                reqwest::StatusCode::OK,
                json!({
                    "stat": "ok",
                    "result": {
                        "stations": [
                            {"stationToken": "ST1", "stationName": "Synthwave", "isQuickMix": false},
                            {"stationToken": "ST2", "stationName": "QuickMix", "isQuickMix": true},
                            {"stationToken": "", "stationName": "Invalid", "isQuickMix": false},
                        ]
                    }
                })
                .to_string(),
            ),
            (
                reqwest::StatusCode::OK,
                json!({
                    "stat": "ok",
                    "result": {
                        "items": [
                            {
                                "artistName": "The Midnight",
                                "songName": "Sunset",
                                "albumName": "Endless Summer",
                                "trackToken": "TT1",
                                "stationId": "ST1",
                                "albumArtUrl": "https://img.example/1.jpg",
                                "trackLength": 240,
                                "songRating": 1,
                                "audioUrlMap": {
                                    "highQuality": {"audioUrl": "https://audio.example/1.mp4"}
                                }
                            },
                            {
                                "adToken": "AD_SKIP_ME"
                            }
                        ]
                    }
                })
                .to_string(),
            ),
            (reqwest::StatusCode::OK, json!({"stat": "ok", "result": {}}).to_string()),
            (reqwest::StatusCode::OK, json!({"stat": "ok", "result": {}}).to_string()),
        ]));

        let mut client =
            PandoraClient::with_transport(Arc::clone(&transport) as Arc<dyn PandoraTransport>);
        assert!(!client.is_logged_in());
        client
            .login("listener@example.com", "secret")
            .expect("login should succeed");
        assert!(client.is_logged_in());

        let stations = client.get_stations().expect("stations should parse");
        assert_eq!(stations.len(), 2);
        assert_eq!(stations[0].id, "ST1");
        assert!(stations[1].is_quickmix);

        let tracks = client.get_playlist("ST1").expect("playlist should parse");
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Sunset");
        assert_eq!(tracks[0].artist, "The Midnight");
        assert!(tracks[0].loved);
        assert_eq!(tracks[0].duration_sec, 240);

        client
            .add_feedback("ST1", "TT1", true)
            .expect("feedback should succeed");
        client.sleep_song("TT1").expect("sleep_song should succeed");

        let recorded = transport.recorded.lock().expect("lock recorded");
        assert_eq!(recorded.len(), 6);
        assert!(recorded[0].0.contains("method=auth.partnerLogin"));
        assert!(recorded[1].0.contains("method=auth.userLogin"));
    }

    #[test]
    fn login_rejects_empty_credentials() {
        let transport = Arc::new(MockTransport::new(Vec::new()));
        let mut client = PandoraClient::with_transport(transport);
        assert!(client.login("  ", "pw").is_err());
        assert!(client.login("user", "").is_err());
    }

    #[test]
    fn maps_auth_expired_api_error_and_http_error() {
        let transport = Arc::new(MockTransport::new(vec![
            (
                reqwest::StatusCode::OK,
                json!({"stat": "fail", "code": 1001, "message": "Invalid auth token"}).to_string(),
            ),
            (
                reqwest::StatusCode::OK,
                json!({"stat": "fail", "code": 1002, "message": "Invalid partner"}).to_string(),
            ),
            (reqwest::StatusCode::BAD_GATEWAY, "Bad Gateway".to_string()),
        ]));

        let client = PandoraClient::with_transport(transport);
        assert!(matches!(
            client.get_stations(),
            Err(PandoraError::AuthExpired)
        ));
        assert!(matches!(
            client.get_stations(),
            Err(PandoraError::Api { code: 1002, .. })
        ));
        assert!(matches!(
            client.get_stations(),
            Err(PandoraError::Http {
                status: reqwest::StatusCode::BAD_GATEWAY,
                ..
            })
        ));
    }
}
