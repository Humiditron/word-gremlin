/*
######################################################
||                                                  ||
||  File:       weather.rs                          ||
||  Abstract:   Weather settings, geocode &         ||
||              refresh.                            ||
||  Date:       12/20/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Tauri IPC handlers for weather location settings, OpenStreetMap Nominatim geocoding,
//! and background MET Norway (`api.met.no`) badge refreshes.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State};
use tokio::sync::Notify;

use crate::AppState;
#[cfg(test)]
use crate::config::AppPaths;
use crate::config::{AppConfig, resolve_data_dir};

const NOMINATIM_ENDPOINT: &str = "https://nominatim.openstreetmap.org/search";
const MET_FORECAST_ENDPOINT: &str = "https://api.met.no/weatherapi/locationforecast/2.0/compact";
const WEATHER_USER_AGENT: &str = concat!(
    "WordGremlin/",
    env!("CARGO_PKG_VERSION"),
    " (Humiditron/word-gremlin)"
);
const ATTRIBUTION_TEXT: &str = "Weather data from MET Norway";
const ATTRIBUTION_URL: &str = "https://api.met.no/";
const ATTRIBUTION_LICENSE: &str = "CC BY 4.0";
const HTTP_CONNECT_TIMEOUT_MS: u64 = 2000;
const HTTP_TIMEOUT_MS: u64 = 5000;
const MAX_GEOCODE_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_FORECAST_RESPONSE_BYTES: usize = 512 * 1024;
const WEATHER_REFRESH_INTERVAL_SECS: u64 = 900;
const QUERY_MIN_B: usize = 2;
const QUERY_MAX_B: usize = 120;

/// Weather configuration snapshot returned to the frontend Settings drawer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeatherSettings {
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub place_label: String,
    pub unit: String,
    pub allow_web: bool,
}

/// Single geocoding candidate returned by [`lookup_weather_location`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeocodeCandidate {
    pub name: String,
    pub admin1: String,
    pub country_code: String,
    pub latitude: f64,
    pub longitude: f64,
    pub timezone: String,
    pub label: String,
}

fn build_weather_settings(cfg: &AppConfig) -> WeatherSettings {
    WeatherSettings {
        latitude: cfg.weather.latitude,
        longitude: cfg.weather.longitude,
        place_label: cfg.weather.place_label.clone(),
        unit: cfg.weather.unit.clone(),
        allow_web: cfg.mcp.allow_web,
    }
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push_str("%20");
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn extract_place_name_from_address(addr: &Value) -> Option<&str> {
    addr.get("city")
        .or_else(|| addr.get("town"))
        .or_else(|| addr.get("village"))
        .or_else(|| addr.get("hamlet"))
        .and_then(Value::as_str)
}

fn format_candidate_label(name: &str, admin1: &str, country_code: &str, query: &str) -> String {
    let mut parts = Vec::new();
    if !name.is_empty() {
        parts.push(name);
    }
    if !admin1.is_empty() && !admin1.eq_ignore_ascii_case(name) {
        parts.push(admin1);
    }
    if !country_code.is_empty() {
        parts.push(country_code);
    }
    let base = parts.join(", ");
    let is_zip = query.len() == 5 && query.bytes().all(|b| b.is_ascii_digit());
    if is_zip && !base.is_empty() {
        format!("{base} ({query})")
    } else {
        base
    }
}

fn format_met_coord(coord: f64) -> String {
    let truncated = (coord * 10_000.0).trunc() / 10_000.0;
    format!("{truncated:.4}")
}

fn strip_symbol_suffix(symbol_code: &str) -> &str {
    symbol_code
        .strip_suffix("_day")
        .or_else(|| symbol_code.strip_suffix("_night"))
        .or_else(|| symbol_code.strip_suffix("_polartwilight"))
        .unwrap_or(symbol_code)
}

fn met_symbol_label(symbol_code: &str) -> &'static str {
    let base = strip_symbol_suffix(symbol_code);
    if base.contains("thunder") {
        return "Thunderstorm";
    }
    match base {
        "clearsky" => "Clear",
        "fair" => "Fair",
        "partlycloudy" => "Partly Cloudy",
        "cloudy" => "Cloudy",
        "fog" => "Fog",
        "lightrain" => "Light Rain",
        "rain" => "Rain",
        "heavyrain" => "Heavy Rain",
        "lightrainshowers" | "rainshowers" | "heavyrainshowers" => "Rain Showers",
        "lightsleet" | "sleet" | "heavysleet" | "lightsleetshowers" | "sleetshowers"
        | "heavysleetshowers" => "Sleet",
        "lightsnow" => "Light Snow",
        "snow" => "Snow",
        "heavysnow" => "Heavy Snow",
        "lightsnowshowers" | "snowshowers" | "heavysnowshowers" => "Snow Showers",
        _ => "Unknown",
    }
}

fn met_symbol_icon(symbol_code: &str) -> &'static str {
    let base = strip_symbol_suffix(symbol_code);
    if base.contains("thunder") {
        return "thunder";
    }
    match base {
        "clearsky" => "sun",
        "fair" | "partlycloudy" => "cloud-sun",
        "cloudy" => "cloud",
        "fog" => "fog",
        s if s.contains("snow") => "snow",
        s if s.contains("sleet") => "sleet",
        s if s.contains("rain") => "rain",
        _ => "thermometer",
    }
}

fn extract_symbol_code(data: &Value) -> &str {
    for window in ["next_1_hours", "next_6_hours", "next_12_hours"] {
        if let Some(code) = data
            .get(window)
            .and_then(|w| w.get("summary"))
            .and_then(|s| s.get("symbol_code"))
            .and_then(Value::as_str)
        {
            return code;
        }
    }
    ""
}

fn convert_temp_c(celsius: f64, is_celsius: bool) -> f64 {
    if is_celsius {
        celsius
    } else {
        celsius.mul_add(9.0 / 5.0, 32.0)
    }
}

fn write_atomic_json(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create badge dir failed: {e}"))?;
    }
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    fs::write(&tmp, body).map_err(|e| format!("write temp badge failed: {e}"))?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path).map_err(|e| format!("rename badge failed: {e}"))
}

struct DayAcc {
    hi: f64,
    lo: f64,
    precip_mm: f64,
    has_precip: bool,
    symbol_code: String,
    symbol_is_midday: bool,
}

/// Returns `true` when weather reporting is enabled via MCP, `allow_web`, `gremlin_tools`,
/// `get_current_weather`, and configured coordinates.
#[must_use]
pub fn is_weather_reporting_enabled(cfg: &AppConfig) -> bool {
    cfg.mcp.enabled
        && cfg.mcp.allow_web
        && cfg.mcp.is_server_enabled("gremlin_tools")
        && cfg.mcp.is_tool_enabled("get_current_weather")
        && cfg.weather.latitude.is_some()
        && cfg.weather.longitude.is_some()
}

/// Removes `.word-gremlin/badges/weather.json` if present so the header pill clears immediately.
pub fn clear_weather_badge() {
    let badge_path = resolve_data_dir().join("badges").join("weather.json");
    if badge_path.exists() {
        let _ = fs::remove_file(badge_path);
        tracing::info!("Cleared weather badge");
    }
}

/// Fetches current conditions + 3-day outlook from MET Norway and atomically refreshes
/// `.word-gremlin/badges/weather.json` when weather reporting is enabled.
///
/// # Errors
///
/// Returns an error if the HTTP request fails, returns non-2xx, exceeds `512 KiB`, or cannot be parsed.
pub async fn refresh_weather_badge_from_config(cfg: &AppConfig) -> Result<(), String> {
    if !is_weather_reporting_enabled(cfg) {
        clear_weather_badge();
        return Ok(());
    }
    let (Some(lat), Some(lon)) = (cfg.weather.latitude, cfg.weather.longitude) else {
        return Ok(());
    };
    if !lat.is_finite()
        || !lon.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
    {
        return Err(format!(
            "Invalid configured weather coordinates ({lat}, {lon})"
        ));
    }

    let is_celsius = cfg.weather.unit.trim().eq_ignore_ascii_case("celsius");
    let unit_str = if is_celsius { "celsius" } else { "fahrenheit" };
    let unit_sym = if is_celsius { "°C" } else { "°F" };
    let place = if cfg.weather.place_label.trim().is_empty() {
        format!("{lat:.2}, {lon:.2}")
    } else {
        cfg.weather.place_label.trim().to_string()
    };

    let client = reqwest::Client::builder()
        .user_agent(WEATHER_USER_AGENT)
        .connect_timeout(Duration::from_millis(HTTP_CONNECT_TIMEOUT_MS))
        .timeout(Duration::from_millis(HTTP_TIMEOUT_MS))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let url = format!(
        "{MET_FORECAST_ENDPOINT}?lat={}&lon={}",
        format_met_coord(lat),
        format_met_coord(lon)
    );

    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("MET Norway request failed: {e}"))?;

    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed reading MET Norway response: {e}"))?;

    if bytes.len() > MAX_FORECAST_RESPONSE_BYTES {
        return Err(format!(
            "MET Norway response ({} B) exceeds {MAX_FORECAST_RESPONSE_BYTES} B limit",
            bytes.len()
        ));
    }

    if !status.is_success() {
        let preview: String = String::from_utf8_lossy(&bytes).chars().take(240).collect();
        if status == reqwest::StatusCode::NOT_FOUND {
            tracing::warn!(
                endpoint = MET_FORECAST_ENDPOINT,
                status = %status,
                body_preview = %preview,
                "MET Norway weather endpoint returned HTTP 404 Not Found (server/endpoint issue)"
            );
        } else {
            tracing::warn!(
                endpoint = MET_FORECAST_ENDPOINT,
                status = %status,
                body_preview = %preview,
                "MET Norway weather endpoint returned non-2xx HTTP status"
            );
        }
        return Err(format!("MET Norway returned HTTP {status}"));
    }

    let root: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid MET Norway JSON payload: {e}"))?;
    let timeseries = root
        .get("properties")
        .and_then(|p| p.get("timeseries"))
        .and_then(Value::as_array)
        .ok_or_else(|| "Missing 'properties.timeseries' in MET Norway response".to_string())?;
    let first = timeseries
        .first()
        .ok_or_else(|| "Empty 'properties.timeseries' in MET Norway response".to_string())?;
    let data = first
        .get("data")
        .ok_or_else(|| "Missing 'data' in MET Norway timeseries entry".to_string())?;
    let temp_c = data
        .get("instant")
        .and_then(|i| i.get("details"))
        .and_then(|d| d.get("air_temperature"))
        .and_then(Value::as_f64)
        .ok_or_else(|| "Missing 'air_temperature' in MET Norway response".to_string())?;

    let temp_rounded = convert_temp_c(temp_c, is_celsius).round() as i64;
    let symbol_code = extract_symbol_code(data);
    let cond = met_symbol_label(symbol_code);
    let icon = met_symbol_icon(symbol_code);

    let mut days: BTreeMap<String, DayAcc> = BTreeMap::new();
    for entry in timeseries {
        let Some(ts) = entry.get("time").and_then(Value::as_str) else {
            continue;
        };
        if ts.len() < 10 {
            continue;
        }
        let Some(entry_data) = entry.get("data") else {
            continue;
        };
        let Some(tc) = entry_data
            .get("instant")
            .and_then(|i| i.get("details"))
            .and_then(|d| d.get("air_temperature"))
            .and_then(Value::as_f64)
        else {
            continue;
        };
        let t = convert_temp_c(tc, is_celsius);
        let sym = extract_symbol_code(entry_data);
        let is_midday = ts.contains("T12:") || ts.contains("T13:") || ts.contains("T14:");
        let p1h = entry_data
            .get("next_1_hours")
            .and_then(|w| w.get("details"))
            .and_then(|d| d.get("precipitation_amount"))
            .and_then(Value::as_f64);
        let acc = days.entry(ts[..10].to_string()).or_insert_with(|| DayAcc {
            hi: t,
            lo: t,
            precip_mm: 0.0,
            has_precip: false,
            symbol_code: sym.to_string(),
            symbol_is_midday: is_midday && !sym.is_empty(),
        });
        if t > acc.hi {
            acc.hi = t;
        }
        if t < acc.lo {
            acc.lo = t;
        }
        if let Some(p) = p1h {
            acc.precip_mm += p;
            acc.has_precip = true;
        }
        if !sym.is_empty() && (acc.symbol_code.is_empty() || (is_midday && !acc.symbol_is_midday)) {
            acc.symbol_code = sym.to_string();
            acc.symbol_is_midday = is_midday;
        }
    }

    let forecast_3day: Vec<Value> = days
        .into_iter()
        .take(3)
        .map(|(date, acc)| {
            let mut obj = json!({
                "date": date,
                "symbol_code": acc.symbol_code,
                "label": met_symbol_label(&acc.symbol_code),
                "hi": acc.hi.round() as i64,
                "lo": acc.lo.round() as i64,
            });
            if acc.has_precip {
                obj["precip_mm"] = json!((acc.precip_mm * 10.0).round() / 10.0);
            }
            obj
        })
        .collect();

    let now_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let chip_label = format!("{temp_rounded}{unit_sym} · {cond}");
    let badge = json!({
        "id": "weather",
        "icon": icon,
        "text": chip_label,
        "tooltip": format!("{place} — {chip_label}"),
        "active": true,
        "updated_at_ms": now_s.saturating_mul(1000),
        "click_action": "weather:toggle_popover",
        "actions": [],
        "details": {
            "schema_version": 1,
            "place": place,
            "stale": false,
            "fetched_at_unix_s": now_s,
            "symbol_code": symbol_code,
            "unit": unit_str,
            "forecast_3day": forecast_3day,
            "attribution": ATTRIBUTION_TEXT,
            "attribution_url": ATTRIBUTION_URL,
            "license": ATTRIBUTION_LICENSE,
        }
    });

    let badge_path = resolve_data_dir().join("badges").join("weather.json");
    write_atomic_json(&badge_path, &badge)?;
    tracing::info!(place = %place, temp = temp_rounded, unit = unit_str, "Refreshed weather badge from MET Norway");
    Ok(())
}

async fn refresh_weather_if_configured(app_handle: &AppHandle) {
    let Some(cfg) = app_handle
        .try_state::<AppState>()
        .and_then(|st| st.config.lock().ok().map(|g| g.clone()))
        .filter(|c| {
            c.mcp.allow_web && c.weather.latitude.is_some() && c.weather.longitude.is_some()
        })
    else {
        return;
    };
    if let Err(err) = refresh_weather_badge_from_config(&cfg).await {
        tracing::warn!(error = %err, "Background weather refresh failed");
    }
}

/// Spawns a background async task that refreshes the weather badge shortly after startup
/// and every 15 minutes thereafter while `mcp.allow_web` and coordinates are configured.
pub fn spawn_weather_refresh_loop(
    app_handle: AppHandle,
    shutdown: Arc<AtomicBool>,
    shutdown_notify: Arc<Notify>,
) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        // Brief startup delay so the overlay window paints before background network I/O.
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(2)) => {}
            () = shutdown_notify.notified() => return,
        }

        loop {
            if shutdown.load(Ordering::Relaxed) {
                break;
            }
            refresh_weather_if_configured(&app_handle).await;
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(WEATHER_REFRESH_INTERVAL_SECS)) => {}
                () = shutdown_notify.notified() => break,
            }
        }
    })
}

/// Returns the persisted weather settings snapshot.
///
/// # Errors
///
/// Returns an error if the application config mutex is poisoned.
#[tauri::command]
pub fn get_weather_settings(state: State<'_, AppState>) -> Result<WeatherSettings, String> {
    let cfg = state.config.lock().map_err(|e| e.to_string())?;
    Ok(build_weather_settings(&cfg))
}

/// Persists manual weather coordinates, place label, and unit (`fahrenheit` or `celsius`),
/// and triggers an immediate background weather badge refresh when `mcp.allow_web` is enabled.
///
/// # Errors
///
/// Returns an error if coordinates are half-specified, non-finite, out of WGS84 bounds,
/// `unit` is unrecognized, or saving `config.user.json` fails.
#[tauri::command]
pub async fn save_weather_settings(
    state: State<'_, AppState>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    place_label: String,
    unit: String,
) -> Result<WeatherSettings, String> {
    let (lat_opt, lon_opt) = match (latitude, longitude) {
        (Some(lat), Some(lon)) => {
            if !lat.is_finite()
                || !lon.is_finite()
                || !(-90.0..=90.0).contains(&lat)
                || !(-180.0..=180.0).contains(&lon)
            {
                return Err(format!(
                    "Invalid coordinates ({lat}, {lon}): latitude must be -90..=90 and longitude -180..=180"
                ));
            }
            (Some(lat), Some(lon))
        }
        (None, None) => (None, None),
        _ => {
            return Err(
                "Both latitude and longitude must be provided together (or leave both blank to clear)"
                    .to_string(),
            );
        }
    };

    let normalized_unit = match unit.trim().to_ascii_lowercase().as_str() {
        "fahrenheit" | "f" => "fahrenheit".to_string(),
        "celsius" | "c" => "celsius".to_string(),
        other => {
            return Err(format!(
                "Invalid weather unit '{other}': expected 'fahrenheit' or 'celsius'"
            ));
        }
    };

    let updated_cfg = {
        let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
        cfg.weather.latitude = lat_opt;
        cfg.weather.longitude = lon_opt;
        cfg.weather.place_label = place_label.trim().to_string();
        cfg.weather.unit = normalized_unit;
        cfg.clone()
    };

    let cfg_for_worker = updated_cfg.clone();
    let sidecar = std::sync::Arc::clone(&state.sidecar);
    tokio::task::spawn_blocking(move || {
        cfg_for_worker.save().map_err(|e| e.to_string())?;
        if let Err(err) = sidecar.update_config(cfg_for_worker) {
            tracing::warn!("Failed to sync weather config to sidecar: {err}");
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| format!("Save weather settings task failed: {e}"))??;

    if is_weather_reporting_enabled(&updated_cfg) {
        let refresh_cfg = updated_cfg.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = refresh_weather_badge_from_config(&refresh_cfg).await {
                tracing::warn!(error = %err, "Weather badge refresh after settings save failed");
            }
        });
    } else {
        clear_weather_badge();
    }

    Ok(build_weather_settings(&updated_cfg))
}

/// Resolves a postal/ZIP code or city name via OpenStreetMap Nominatim.
///
/// # Errors
///
/// Returns an error if the query fails validation, the request times out or fails,
/// the response exceeds `256 KiB`, or JSON decoding fails.
#[tauri::command]
pub async fn lookup_weather_location(query: String) -> Result<Vec<GeocodeCandidate>, String> {
    let trimmed = query.trim();
    if !(QUERY_MIN_B..=QUERY_MAX_B).contains(&trimmed.len())
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7F)
    {
        return Err(format!(
            "Location query must be {QUERY_MIN_B}..={QUERY_MAX_B} bytes with no control characters"
        ));
    }

    let client = reqwest::Client::builder()
        .user_agent(WEATHER_USER_AGENT)
        .connect_timeout(Duration::from_millis(HTTP_CONNECT_TIMEOUT_MS))
        .timeout(Duration::from_millis(HTTP_TIMEOUT_MS))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let encoded = percent_encode_query(trimmed);
    let is_us_zip = trimmed.len() == 5 && trimmed.bytes().all(|b| b.is_ascii_digit());
    let url = if is_us_zip {
        format!(
            "{NOMINATIM_ENDPOINT}?postalcode={encoded}&countrycodes=us&format=jsonv2&addressdetails=1&limit=5"
        )
    } else {
        format!("{NOMINATIM_ENDPOINT}?q={encoded}&format=jsonv2&addressdetails=1&limit=5")
    };

    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("Nominatim geocoding request failed: {e}"))?;

    let status = resp.status();
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed reading geocoding response: {e}"))?;

    if bytes.len() > MAX_GEOCODE_RESPONSE_BYTES {
        return Err(format!(
            "Geocoding response ({} B) exceeds {MAX_GEOCODE_RESPONSE_BYTES} B limit",
            bytes.len()
        ));
    }

    if !status.is_success() {
        let preview: String = String::from_utf8_lossy(&bytes).chars().take(240).collect();
        if status == reqwest::StatusCode::NOT_FOUND {
            tracing::warn!(
                endpoint = NOMINATIM_ENDPOINT,
                status = %status,
                body_preview = %preview,
                "Weather geocoding endpoint returned HTTP 404 Not Found (server/endpoint issue)"
            );
        } else {
            tracing::warn!(
                endpoint = NOMINATIM_ENDPOINT,
                status = %status,
                body_preview = %preview,
                "Weather geocoding endpoint returned non-2xx HTTP status"
            );
        }
        return Err(format!("Nominatim geocoding returned HTTP {status}"));
    }

    let root: Value = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid Nominatim geocoding JSON: {e}"))?;

    let mut out = Vec::new();
    if let Some(items) = root.as_array() {
        for item in items.iter().take(5) {
            let Some(latitude) = item
                .get("lat")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<f64>().ok())
            else {
                continue;
            };
            let Some(longitude) = item
                .get("lon")
                .and_then(Value::as_str)
                .and_then(|s| s.parse::<f64>().ok())
            else {
                continue;
            };
            let addr = item.get("address");
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| addr.and_then(extract_place_name_from_address))
                .unwrap_or("")
                .to_string();
            let admin1 = addr
                .and_then(|a| a.get("state").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let country_code = addr
                .and_then(|a| a.get("country_code").and_then(Value::as_str))
                .map(str::to_ascii_uppercase)
                .unwrap_or_default();
            let label = format_candidate_label(&name, &admin1, &country_code, trimmed);
            let fallback_label = if label.is_empty() {
                item.get("display_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            } else {
                label
            };
            out.push(GeocodeCandidate {
                name,
                admin1,
                country_code,
                latitude,
                longitude,
                timezone: String::new(),
                label: fallback_label,
            });
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encodes_spaces_and_punctuation() {
        assert_eq!(percent_encode_query("Tokyo, Japan"), "Tokyo%2C%20Japan");
        assert_eq!(percent_encode_query("10001"), "10001");
    }

    #[test]
    fn formats_zip_and_city_labels_cleanly() {
        assert_eq!(
            format_candidate_label("New York", "New York", "US", "10001"),
            "New York, US (10001)"
        );
        assert_eq!(
            format_candidate_label("Tokyo", "Tokyo", "JP", "Tokyo"),
            "Tokyo, JP"
        );
    }

    #[test]
    fn truncates_met_coords_to_four_decimals() {
        assert_eq!(format_met_coord(40.003_123_4), "40.0031");
        assert_eq!(format_met_coord(-82.676_987_6), "-82.6769");
    }

    #[test]
    fn weather_reporting_respects_mcp_and_tool_enablement() {
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut paths = AppPaths::from_root(repo_root);
        paths.user_config = std::env::temp_dir().join("wg_nonexistent_user_cfg.json");
        let mut cfg = AppConfig::load_from_paths(&paths).expect("default config");
        cfg.weather.latitude = Some(35.6762);
        cfg.weather.longitude = Some(139.6503);
        cfg.mcp.enabled = true;
        cfg.mcp.allow_web = true;
        assert!(is_weather_reporting_enabled(&cfg));

        cfg.mcp.allow_web = false;
        assert!(!is_weather_reporting_enabled(&cfg));
        cfg.mcp.allow_web = true;

        cfg.mcp.enabled = false;
        assert!(!is_weather_reporting_enabled(&cfg));
        cfg.mcp.enabled = true;

        cfg.mcp.disabled_servers = vec!["gremlin_tools".to_string()];
        assert!(!is_weather_reporting_enabled(&cfg));
        cfg.mcp.disabled_servers.clear();

        cfg.mcp.disabled_tools = vec!["gremlin_tools::get_current_weather".to_string()];
        assert!(!is_weather_reporting_enabled(&cfg));
        cfg.mcp.disabled_tools = vec!["get_current_weather".to_string()];
        assert!(!is_weather_reporting_enabled(&cfg));
    }
}
