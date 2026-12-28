/*
######################################################
||                                                  ||
||  File:       weather.rs                          ||
||  Abstract:   MET Norway weather MCP tool.        ||
||  Date:       12/20/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! MET Norway (`api.met.no`) weather, forecast, and OpenStreetMap Nominatim geocoding MCP tools.
//!
//! Built directly on the workspace's existing `reqwest 0.13` (`rustls`) transport with zero
//! extra Cargo dependencies, 4-decimal coordinate truncation (per MET Norway `ToS`), identifying
//! `User-Agent`, offline-first disk caching, explicit error propagation (no silent fallback),
//! and atomic `.word-gremlin/badges/weather.json` updates.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use thiserror::Error;

/// TCP/TLS connect timeout for weather & geocoding HTTP requests.
pub const HTTP_CONNECT_TIMEOUT_MS: u64 = 2000;
/// Total request timeout for weather & geocoding HTTP requests.
pub const HTTP_TIMEOUT_MS: u64 = 5000;
/// Automatic retry count per tool call (`0` = fast fail on offline workstations).
pub const HTTP_MAX_RETRIES: u8 = 0;
/// Maximum accepted HTTP response payload size in bytes (`512 KiB` for MET Norway compact JSON).
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;

/// Cache TTL for current weather readings (`15 min`).
pub const CACHE_TTL_CURRENT_S: u64 = 900;
/// Cache TTL for hourly/daily forecasts (`1 h`).
pub const CACHE_TTL_FORECAST_S: u64 = 3600;
/// Cache TTL for geocoding lookups (`7 d`).
pub const CACHE_TTL_GEOCODE_S: u64 = 604_800;

/// Minimum daily forecast horizon in days.
pub const MIN_FORECAST_DAYS: u8 = 3;
/// Maximum daily forecast horizon in days.
pub const MAX_FORECAST_DAYS: u8 = 7;
/// Minimum hourly forecast horizon in hours.
pub const MIN_FORECAST_HOURS: u8 = 1;
/// Maximum hourly forecast horizon in hours.
pub const MAX_FORECAST_HOURS: u8 = 24;

/// Minimum valid WGS84 latitude in degrees.
pub const LAT_MIN_DEG: f64 = -90.0;
/// Maximum valid WGS84 latitude in degrees.
pub const LAT_MAX_DEG: f64 = 90.0;
/// Minimum valid WGS84 longitude in degrees.
pub const LON_MIN_DEG: f64 = -180.0;
/// Maximum valid WGS84 longitude in degrees.
pub const LON_MAX_DEG: f64 = 180.0;

/// Minimum UTF-8 byte length for a geocoding query.
pub const GEOCODE_QUERY_MIN_B: usize = 2;
/// Maximum UTF-8 byte length for a geocoding query.
pub const GEOCODE_QUERY_MAX_B: usize = 120;

/// Identifying `User-Agent` required by MET Norway and OpenStreetMap Nominatim.
pub const WEATHER_USER_AGENT: &str = concat!(
    "WordGremlin/",
    env!("CARGO_PKG_VERSION"),
    " (Humiditron/word-gremlin)"
);

/// Attribution text for MET Norway data (CC BY 4.0, commercial use permitted).
pub const ATTRIBUTION_TEXT: &str = "Weather data from MET Norway";
/// Canonical MET Norway API URL.
pub const ATTRIBUTION_URL: &str = "https://api.met.no/";
/// License identifier for MET Norway data.
pub const ATTRIBUTION_LICENSE: &str = "CC BY 4.0";

/// Explicit error type for weather retrieval, validation, cache, and badge writes.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum WeatherError {
    /// Web-backed tools are disabled in `config.default.json` (`mcp.allow_web = false`).
    #[error("Weather lookup is disabled (mcp.allow_web = false)")]
    WebDisabled,
    /// Manual latitude/longitude are unset in config and omitted from tool arguments.
    #[error(
        "Manual weather location is not configured (set weather.latitude and weather.longitude or pass coordinates)"
    )]
    LocationNotConfigured,
    /// Coordinate is non-finite or outside WGS84 bounds.
    #[error("Invalid coordinate: ({lat}, {lon})")]
    InvalidCoordinate {
        /// Rejected latitude.
        lat: f64,
        /// Rejected longitude.
        lon: f64,
    },
    /// Numeric parameter is outside its allowed range (no silent clamping).
    #[error("Parameter '{field}' out of range: {value}")]
    InvalidRange {
        /// Parameter name.
        field: &'static str,
        /// Rejected value.
        value: u8,
    },
    /// Geocoding search string failed length or control-character validation.
    #[error(
        "Geocode query must be {GEOCODE_QUERY_MIN_B}..={GEOCODE_QUERY_MAX_B} bytes with no control characters"
    )]
    InvalidQuery,
    /// Unsupported unit or forecast mode argument.
    #[error("{0}")]
    InvalidInput(String),
    /// Upstream response exceeded `MAX_RESPONSE_BYTES`.
    #[error("Response payload ({0} B) exceeds limit ({MAX_RESPONSE_BYTES} B)")]
    ResponseTooLarge(usize),
    /// System clock predates `UNIX_EPOCH`.
    #[error("System clock predates UNIX_EPOCH")]
    ClockError,
    /// Transport, DNS, TLS, or timeout failure from `reqwest`.
    #[error("HTTP transport error: {0}")]
    HttpTransport(String),
    /// Non-2xx upstream API status or JSON schema decode failure.
    #[error("Weather API/decode error: {0}")]
    ApiDecode(String),
    /// Disk cache or badge file I/O failure.
    #[error("Filesystem error ({context}): {source}")]
    Io {
        /// Operation description.
        context: String,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
}

/// Configurable base URLs for MET Norway forecast and OpenStreetMap Nominatim geocoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// MET Norway Locationforecast 2.0 compact endpoint.
    pub forecast: String,
    /// OpenStreetMap Nominatim search endpoint.
    pub geocoding: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            forecast: "https://api.met.no/weatherapi/locationforecast/2.0/compact".to_string(),
            geocoding: "https://nominatim.openstreetmap.org/search".to_string(),
        }
    }
}

/// Temperature and wind display unit system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TemperatureUnit {
    /// Degrees Fahrenheit (`°F`) and miles per hour (`mph`).
    Fahrenheit,
    /// Degrees Celsius (`°C`) and kilometers per hour (`km/h`).
    Celsius,
}

impl TemperatureUnit {
    /// Parses `"fahrenheit"` or `"celsius"` (case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`WeatherError::InvalidInput`] for any other string.
    pub fn parse(raw: &str) -> Result<Self, WeatherError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fahrenheit" | "f" => Ok(Self::Fahrenheit),
            "celsius" | "c" => Ok(Self::Celsius),
            other => Err(WeatherError::InvalidInput(format!(
                "Invalid unit '{other}': expected 'fahrenheit' or 'celsius'"
            ))),
        }
    }

    /// Returns the canonical unit string (`"fahrenheit"` or `"celsius"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fahrenheit => "fahrenheit",
            Self::Celsius => "celsius",
        }
    }

    /// Returns the compact temperature suffix (`°F` or `°C`).
    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Fahrenheit => "°F",
            Self::Celsius => "°C",
        }
    }

    /// Returns the wind-speed label (`mph` or `km/h`).
    #[must_use]
    pub const fn wind_label(self) -> &'static str {
        match self {
            Self::Fahrenheit => "mph",
            Self::Celsius => "km/h",
        }
    }

    /// Converts Celsius from MET Norway into this display unit.
    #[must_use]
    pub fn convert_temp_c(self, celsius: f64) -> f64 {
        match self {
            Self::Celsius => celsius,
            Self::Fahrenheit => celsius.mul_add(9.0 / 5.0, 32.0),
        }
    }

    /// Converts wind speed in meters per second (`m/s`) from MET Norway into `mph` or `km/h`.
    #[must_use]
    pub fn convert_wind_ms(self, meters_per_sec: f64) -> f64 {
        match self {
            Self::Celsius => meters_per_sec * 3.6,
            Self::Fahrenheit => meters_per_sec * 2.236_936_292_054_4,
        }
    }
}

/// Cache entry metadata and payload persisted in `<data_dir>/weather_cache.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheRecord<T> {
    /// UTC epoch seconds when the entry was fetched.
    pub fetched_at_unix_s: u64,
    /// Cached payload value.
    pub payload: T,
}

/// Freshness state computed from `now_s.saturating_sub(fetched_at_unix_s)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheFreshness {
    /// Entry age is strictly less than `ttl_s`.
    Fresh,
    /// Entry age is greater than or equal to `ttl_s`.
    Stale {
        /// Age in seconds.
        age_s: u64,
    },
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct WeatherDiskCache {
    entries: BTreeMap<String, CacheRecord<Value>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct LocalWeatherConfig {
    latitude: Option<f64>,
    longitude: Option<f64>,
    #[serde(default)]
    place_label: String,
    #[serde(default)]
    unit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ForecastDayBadge {
    date: String,
    symbol_code: String,
    label: String,
    hi: i64,
    lo: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    precip_mm: Option<f64>,
}

/// Validates finite WGS84 coordinates within `[-90, 90]` and `[-180, 180]`.
///
/// # Errors
///
/// Returns [`WeatherError::InvalidCoordinate`] if either value is `NaN`, infinite, or out of range.
pub fn validate_coords(lat: f64, lon: f64) -> Result<(f64, f64), WeatherError> {
    if !lat.is_finite()
        || !lon.is_finite()
        || !(LAT_MIN_DEG..=LAT_MAX_DEG).contains(&lat)
        || !(LON_MIN_DEG..=LON_MAX_DEG).contains(&lon)
    {
        return Err(WeatherError::InvalidCoordinate { lat, lon });
    }
    Ok((lat, lon))
}

/// Truncates a coordinate to at most 4 decimal places as required by MET Norway `ToS`
/// (5+ decimal places return HTTP `403 Forbidden`).
#[must_use]
pub fn format_met_coord(coord: f64) -> String {
    let truncated = (coord * 10_000.0).trunc() / 10_000.0;
    format!("{truncated:.4}")
}

/// Validates a daily forecast horizon (`3..=7` days) without silent clamping.
///
/// # Errors
///
/// Returns [`WeatherError::InvalidRange`] if `days` is outside `3..=7`.
pub const fn validate_forecast_days(days: u8) -> Result<u8, WeatherError> {
    if days < MIN_FORECAST_DAYS || days > MAX_FORECAST_DAYS {
        return Err(WeatherError::InvalidRange {
            field: "days",
            value: days,
        });
    }
    Ok(days)
}

/// Validates an hourly forecast horizon (`1..=24` hours) without silent clamping.
///
/// # Errors
///
/// Returns [`WeatherError::InvalidRange`] if `hours` is outside `1..=24`.
pub const fn validate_forecast_hours(hours: u8) -> Result<u8, WeatherError> {
    if hours < MIN_FORECAST_HOURS || hours > MAX_FORECAST_HOURS {
        return Err(WeatherError::InvalidRange {
            field: "hours",
            value: hours,
        });
    }
    Ok(hours)
}

/// Sanitizes a geocoding query string (`2..=120` UTF-8 bytes, no ASCII control characters).
///
/// # Errors
///
/// Returns [`WeatherError::InvalidQuery`] if trimmed length is out of bounds or control bytes appear.
pub fn validate_geocode_query(raw: &str) -> Result<&str, WeatherError> {
    let trimmed = raw.trim();
    let len = trimmed.len();
    if !(GEOCODE_QUERY_MIN_B..=GEOCODE_QUERY_MAX_B).contains(&len) {
        return Err(WeatherError::InvalidQuery);
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(WeatherError::InvalidQuery);
    }
    Ok(trimmed)
}

/// Returns current UTC Unix timestamp in seconds.
///
/// # Errors
///
/// Returns [`WeatherError::ClockError`] if the system clock predates `UNIX_EPOCH`.
pub fn unix_now_s() -> Result<u64, WeatherError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| WeatherError::ClockError)
}

/// Evaluates whether a cached record is fresh (`age_s < ttl_s`) using clock-rollback-safe math.
#[must_use]
pub const fn check_freshness<T>(record: &CacheRecord<T>, now_s: u64, ttl_s: u64) -> CacheFreshness {
    let age_s = now_s.saturating_sub(record.fetched_at_unix_s);
    if age_s < ttl_s {
        CacheFreshness::Fresh
    } else {
        CacheFreshness::Stale { age_s }
    }
}

/// Returns the `(connect_timeout, total_timeout)` pair.
#[must_use]
pub const fn http_timeouts() -> (Duration, Duration) {
    (
        Duration::from_millis(HTTP_CONNECT_TIMEOUT_MS),
        Duration::from_millis(HTTP_TIMEOUT_MS),
    )
}

fn strip_symbol_time_suffix(symbol_code: &str) -> &str {
    symbol_code
        .strip_suffix("_day")
        .or_else(|| symbol_code.strip_suffix("_night"))
        .or_else(|| symbol_code.strip_suffix("_polartwilight"))
        .unwrap_or(symbol_code)
}

/// Maps a MET Norway `symbol_code` (e.g. `partlycloudy_day`, `heavyrainandthunder`) to a label.
#[must_use]
pub fn met_symbol_label(symbol_code: &str) -> &'static str {
    let base = strip_symbol_time_suffix(symbol_code);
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

/// Maps a MET Norway `symbol_code` to a semantic SVG icon key rendered by `src/icons.ts`.
#[must_use]
pub fn met_symbol_icon(symbol_code: &str) -> &'static str {
    let base = strip_symbol_time_suffix(symbol_code);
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

fn round_1dp(val: f64) -> f64 {
    (val * 10.0).round() / 10.0
}

fn round_temp_i64(val: f64) -> i64 {
    if !val.is_finite() {
        return 0;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Meteorological temperatures are bounded well within i64"
    )]
    {
        val.round() as i64
    }
}

/// Rounds coordinates onto a `0.01 deg` grid (`~1.1 km`) for deterministic cache keys.
fn grid_key(lat: f64, lon: f64) -> String {
    let lat_r = (lat * 100.0).round() / 100.0;
    let lon_r = (lon * 100.0).round() / 100.0;
    format!("{lat_r:.2},{lon_r:.2}")
}

fn cache_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("weather_cache.json")
}

fn badge_file_path(data_dir: &Path) -> PathBuf {
    data_dir.join("badges").join("weather.json")
}

fn read_disk_cache(data_dir: &Path) -> WeatherDiskCache {
    let path = cache_file_path(data_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return WeatherDiskCache::default();
    };
    serde_json::from_str::<WeatherDiskCache>(&raw).unwrap_or_default()
}

fn write_atomic_json(path: &Path, value: &Value) -> Result<(), WeatherError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| WeatherError::Io {
            context: format!("create directory {}", parent.display()),
            source,
        })?;
    }
    let tmp_path = path.with_extension("json.tmp");
    let serialized = serde_json::to_string_pretty(value)
        .map_err(|e| WeatherError::ApiDecode(format!("Failed serializing JSON: {e}")))?;
    fs::write(&tmp_path, serialized).map_err(|source| WeatherError::Io {
        context: format!("write temp file {}", tmp_path.display()),
        source,
    })?;
    // On Windows, `fs::rename` fails if the destination already exists on some filesystems;
    // remove only after the temp file is durably written, then rename into place.
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp_path, path).map_err(|source| WeatherError::Io {
        context: format!("rename {} -> {}", tmp_path.display(), path.display()),
        source,
    })
}

fn save_disk_cache(data_dir: &Path, cache: &WeatherDiskCache) -> Result<(), WeatherError> {
    let path = cache_file_path(data_dir);
    let value = serde_json::to_value(cache)
        .map_err(|e| WeatherError::ApiDecode(format!("Failed serializing cache: {e}")))?;
    write_atomic_json(&path, &value)
}

fn load_local_weather_config(data_dir: &Path) -> LocalWeatherConfig {
    let mut merged = LocalWeatherConfig::default();
    let mut candidates = Vec::with_capacity(4);
    if let Some(parent) = data_dir.parent() {
        candidates.push(parent.join("config.default.json"));
    }
    candidates.push(data_dir.join("config.default.json"));
    candidates.push(data_dir.join("config.json"));
    candidates.push(data_dir.join("config.user.json"));

    for candidate in candidates {
        let Ok(raw) = fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(root) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let Some(wx) = root.get("weather") else {
            continue;
        };
        let Ok(parsed) = serde_json::from_value::<LocalWeatherConfig>(wx.clone()) else {
            continue;
        };
        if parsed.latitude.is_some() {
            merged.latitude = parsed.latitude;
        }
        if parsed.longitude.is_some() {
            merged.longitude = parsed.longitude;
        }
        if !parsed.place_label.trim().is_empty() {
            merged.place_label = parsed.place_label;
        }
        if parsed.unit.is_some() {
            merged.unit = parsed.unit;
        }
    }
    merged
}

fn parse_optional_u8_param(
    args: &Value,
    field: &'static str,
    default: u8,
) -> Result<u8, WeatherError> {
    let Some(val) = args.get(field) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(raw) = val.as_u64() else {
        return Err(WeatherError::InvalidInput(format!(
            "Parameter '{field}' must be a non-negative integer"
        )));
    };
    u8::try_from(raw).map_err(|_| WeatherError::InvalidRange {
        field,
        value: u8::MAX,
    })
}

fn resolve_location_and_unit(
    data_dir: &Path,
    args: &Value,
) -> Result<(f64, f64, String, TemperatureUnit), WeatherError> {
    let cfg = load_local_weather_config(data_dir);
    let lat_arg = args.get("latitude").and_then(Value::as_f64);
    let lon_arg = args.get("longitude").and_then(Value::as_f64);

    let (lat, lon) = match (lat_arg, lon_arg) {
        (Some(lat), Some(lon)) => validate_coords(lat, lon)?,
        (None, None) => match (cfg.latitude, cfg.longitude) {
            (Some(lat), Some(lon)) => validate_coords(lat, lon)?,
            _ => return Err(WeatherError::LocationNotConfigured),
        },
        _ => {
            return Err(WeatherError::InvalidInput(
                "Both 'latitude' and 'longitude' must be provided together".to_string(),
            ));
        }
    };

    let unit = if let Some(unit_raw) = args.get("unit").and_then(Value::as_str) {
        TemperatureUnit::parse(unit_raw)?
    } else if let Some(cfg_unit) = cfg.unit.as_deref() {
        TemperatureUnit::parse(cfg_unit)?
    } else {
        TemperatureUnit::Fahrenheit
    };

    let place = if lat_arg.is_none() && !cfg.place_label.trim().is_empty() {
        cfg.place_label.trim().to_string()
    } else {
        format!("{lat:.2}, {lon:.2}")
    };

    Ok((lat, lon, place, unit))
}

fn build_http_client() -> Result<reqwest::Client, WeatherError> {
    let (connect_timeout, total_timeout) = http_timeouts();
    let _ = HTTP_MAX_RETRIES;
    reqwest::Client::builder()
        .user_agent(WEATHER_USER_AGENT)
        .connect_timeout(connect_timeout)
        .timeout(total_timeout)
        .build()
        .map_err(|e| WeatherError::HttpTransport(e.to_string()))
}

async fn fetch_bounded_json(
    client: &reqwest::Client,
    url: &str,
    query: &[(&str, String)],
) -> Result<Value, WeatherError> {
    let mut resp = client
        .get(url)
        .query(query)
        .send()
        .await
        .map_err(|e| WeatherError::HttpTransport(e.to_string()))?;

    let status = resp.status();
    if let Some(len) = resp.content_length()
        && len > MAX_RESPONSE_BYTES as u64
    {
        return Err(WeatherError::ResponseTooLarge(
            usize::try_from(len).unwrap_or(usize::MAX),
        ));
    }

    let mut bytes = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| WeatherError::HttpTransport(e.to_string()))?
    {
        let next_len = bytes.len().saturating_add(chunk.len());
        if next_len > MAX_RESPONSE_BYTES {
            return Err(WeatherError::ResponseTooLarge(next_len));
        }
        bytes.extend_from_slice(&chunk);
    }

    if !status.is_success() {
        let preview: String = String::from_utf8_lossy(&bytes).chars().take(240).collect();
        return Err(WeatherError::ApiDecode(format!(
            "HTTP {status} from {url}: {preview}"
        )));
    }

    serde_json::from_slice::<Value>(&bytes)
        .map_err(|e| WeatherError::ApiDecode(format!("Invalid JSON payload: {e}")))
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

fn extract_precip_mm(data: &Value) -> Option<f64> {
    data.get("next_1_hours")
        .and_then(|w| w.get("details"))
        .and_then(|d| d.get("precipitation_amount"))
        .and_then(Value::as_f64)
        .or_else(|| {
            data.get("next_6_hours")
                .and_then(|w| w.get("details"))
                .and_then(|d| d.get("precipitation_amount"))
                .and_then(Value::as_f64)
        })
}

fn aggregate_daily_rows(
    timeseries: &[Value],
    unit: TemperatureUnit,
    max_days: usize,
) -> Vec<ForecastDayBadge> {
    struct DayAcc {
        hi: f64,
        lo: f64,
        precip_mm: f64,
        has_precip: bool,
        symbol_code: String,
        symbol_is_midday: bool,
    }

    let mut days: BTreeMap<String, DayAcc> = BTreeMap::new();
    for entry in timeseries {
        let Some(ts) = entry.get("time").and_then(Value::as_str) else {
            continue;
        };
        if ts.len() < 10 {
            continue;
        }
        let date_key = &ts[..10];
        let Some(data) = entry.get("data") else {
            continue;
        };
        let Some(temp_c) = data
            .get("instant")
            .and_then(|i| i.get("details"))
            .and_then(|d| d.get("air_temperature"))
            .and_then(Value::as_f64)
        else {
            continue;
        };
        let temp = unit.convert_temp_c(temp_c);
        let sym = extract_symbol_code(data);
        let is_midday = ts.contains("T12:") || ts.contains("T13:") || ts.contains("T14:");
        let precip_1h = data
            .get("next_1_hours")
            .and_then(|w| w.get("details"))
            .and_then(|d| d.get("precipitation_amount"))
            .and_then(Value::as_f64);

        let acc = days.entry(date_key.to_string()).or_insert_with(|| DayAcc {
            hi: temp,
            lo: temp,
            precip_mm: 0.0,
            has_precip: false,
            symbol_code: sym.to_string(),
            symbol_is_midday: is_midday && !sym.is_empty(),
        });

        if temp > acc.hi {
            acc.hi = temp;
        }
        if temp < acc.lo {
            acc.lo = temp;
        }
        if let Some(p) = precip_1h {
            acc.precip_mm += p;
            acc.has_precip = true;
        }
        if !sym.is_empty() && (acc.symbol_code.is_empty() || (is_midday && !acc.symbol_is_midday)) {
            acc.symbol_code = sym.to_string();
            acc.symbol_is_midday = is_midday;
        }
    }

    days.into_iter()
        .take(max_days)
        .map(|(date, acc)| {
            let label = met_symbol_label(&acc.symbol_code).to_string();
            let precip_mm = if acc.has_precip {
                Some(round_1dp(acc.precip_mm))
            } else {
                None
            };
            ForecastDayBadge {
                date,
                symbol_code: acc.symbol_code,
                label,
                hi: round_temp_i64(acc.hi),
                lo: round_temp_i64(acc.lo),
                precip_mm,
            }
        })
        .collect()
}

/// Input parameters for constructing the weather external badge JSON document.
pub struct WeatherBadgeInput<'a> {
    pub place: &'a str,
    pub temp_rounded: i64,
    pub symbol_code: &'a str,
    pub unit: TemperatureUnit,
    pub fetched_at_unix_s: u64,
    pub stale: bool,
    pub forecast_3day: &'a [Value],
}

/// Builds the `.word-gremlin/badges/weather.json` document conforming to `ExternalBadge`.
#[must_use]
pub fn build_weather_badge_json(input: &WeatherBadgeInput<'_>) -> Value {
    let cond = met_symbol_label(input.symbol_code);
    let icon = met_symbol_icon(input.symbol_code);
    let chip_label = format!("{}{} · {cond}", input.temp_rounded, input.unit.symbol());
    let tooltip = if input.stale {
        format!("{} — {chip_label} (stale)", input.place)
    } else {
        format!("{} — {chip_label}", input.place)
    };
    let updated_at_ms = input.fetched_at_unix_s.saturating_mul(1000);

    json!({
        "id": "weather",
        "icon": icon,
        "text": chip_label,
        "tooltip": tooltip,
        "active": true,
        "updated_at_ms": updated_at_ms,
        "click_action": "weather:toggle_popover",
        "actions": [],
        "details": {
            "schema_version": 1,
            "place": input.place,
            "stale": input.stale,
            "fetched_at_unix_s": input.fetched_at_unix_s,
            "symbol_code": input.symbol_code,
            "unit": input.unit.as_str(),
            "forecast_3day": input.forecast_3day,
            "attribution": ATTRIBUTION_TEXT,
            "attribution_url": ATTRIBUTION_URL,
            "license": ATTRIBUTION_LICENSE,
        }
    })
}

fn write_cached_badge(
    data_dir: &Path,
    place: &str,
    unit: TemperatureUnit,
    rec: &CacheRecord<Value>,
    stale: bool,
) {
    let (Some(temp), Some(sym)) = (
        rec.payload.get("temp").and_then(Value::as_f64),
        rec.payload.get("symbol_code").and_then(Value::as_str),
    ) else {
        return;
    };
    let forecast_arr = rec
        .payload
        .get("forecast_3day")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let badge = build_weather_badge_json(&WeatherBadgeInput {
        place,
        temp_rounded: round_temp_i64(temp),
        symbol_code: sym,
        unit,
        fetched_at_unix_s: rec.fetched_at_unix_s,
        stale,
        forecast_3day: &forecast_arr,
    });
    if let Err(err) = write_atomic_json(&badge_file_path(data_dir), &badge) {
        let label = if stale { "stale" } else { "fresh" };
        eprintln!("[weather-mcp] failed to write {label} weather badge: {err}");
    }
}

fn format_stale_error_payload(
    err: &WeatherError,
    stale_record: Option<&CacheRecord<Value>>,
) -> String {
    let mut obj = json!({
        "error": err.to_string(),
        "attribution": ATTRIBUTION_TEXT,
    });
    if let Some(rec) = stale_record
        && let Some(map) = obj.as_object_mut()
    {
        map.insert(
            "last_known_stale".to_string(),
            json!({
                "stale": true,
                "fetched_at_unix_s": rec.fetched_at_unix_s,
                "payload": rec.payload,
            }),
        );
    }
    serde_json::to_string_pretty(&obj).unwrap_or_else(|_| err.to_string())
}

fn parse_nominatim_results(raw: &Value, limit: usize) -> Vec<Value> {
    let mut results = Vec::new();
    let Some(items) = raw.as_array() else {
        return results;
    };
    for item in items.iter().take(limit) {
        let Some(lat) = item
            .get("lat")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<f64>().ok())
        else {
            continue;
        };
        let Some(lon) = item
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
            .or_else(|| {
                addr.and_then(|a| {
                    a.get("city")
                        .or_else(|| a.get("town"))
                        .or_else(|| a.get("village"))
                        .or_else(|| a.get("hamlet"))
                        .and_then(Value::as_str)
                })
            })
            .unwrap_or("");
        let admin1 = addr
            .and_then(|a| a.get("state").and_then(Value::as_str))
            .unwrap_or("");
        let country_code = addr
            .and_then(|a| a.get("country_code").and_then(Value::as_str))
            .map(str::to_ascii_uppercase)
            .unwrap_or_default();
        let display_name = item
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or("");
        results.push(json!({
            "name": name,
            "admin1": admin1,
            "country_code": country_code,
            "display_name": display_name,
            "latitude": lat,
            "longitude": lon,
        }));
    }
    results
}

/// Executes the `geocode_place` MCP tool via OpenStreetMap Nominatim.
///
/// # Errors
///
/// Returns [`WeatherError`] on disabled web access, invalid query, invalid limit, or API failure.
pub async fn tool_geocode_place(
    data_dir: &Path,
    allow_web: bool,
    args: &Value,
) -> Result<String, WeatherError> {
    if !allow_web {
        return Err(WeatherError::WebDisabled);
    }
    let raw_query = args.get("query").and_then(Value::as_str).ok_or_else(|| {
        WeatherError::InvalidInput("Missing required string parameter 'query'".to_string())
    })?;
    let query_str = validate_geocode_query(raw_query)?;

    let limit = parse_optional_u8_param(args, "limit", 3)?;
    if !(1..=5).contains(&limit) {
        return Err(WeatherError::InvalidRange {
            field: "limit",
            value: limit,
        });
    }

    let cache_key = format!("geocode:{}:{limit}", query_str.to_ascii_lowercase());
    let now_s = unix_now_s()?;
    let mut cache = read_disk_cache(data_dir);
    let existing = cache.entries.get(&cache_key).cloned();
    if let Some(rec) = &existing
        && check_freshness(rec, now_s, CACHE_TTL_GEOCODE_S) == CacheFreshness::Fresh
    {
        let mut out = rec.payload.clone();
        if let Some(map) = out.as_object_mut() {
            map.insert("stale".to_string(), Value::Bool(false));
            map.insert(
                "fetched_at_unix_s".to_string(),
                json!(rec.fetched_at_unix_s),
            );
        }
        return serde_json::to_string_pretty(&out)
            .map_err(|e| WeatherError::ApiDecode(e.to_string()));
    }

    let client = build_http_client()?;
    let endpoints = Endpoints::default();
    let is_us_zip = query_str.len() == 5 && query_str.bytes().all(|b| b.is_ascii_digit());
    let mut params = vec![
        ("format", "jsonv2".to_string()),
        ("addressdetails", "1".to_string()),
        ("limit", limit.to_string()),
    ];
    if is_us_zip {
        params.push(("postalcode", query_str.to_string()));
        params.push(("countrycodes", "us".to_string()));
    } else {
        params.push(("q", query_str.to_string()));
    }

    let raw = match fetch_bounded_json(&client, &endpoints.geocoding, &params).await {
        Ok(val) => val,
        Err(err) => {
            return Err(WeatherError::HttpTransport(format_stale_error_payload(
                &err,
                existing.as_ref(),
            )));
        }
    };

    let results = parse_nominatim_results(&raw, usize::from(limit));

    let payload = json!({
        "query": query_str,
        "results": results,
        "fetched_at_unix_s": now_s,
        "stale": false,
        "attribution": "Geocoding data © OpenStreetMap contributors (ODbL)",
    });

    cache.entries.insert(
        cache_key,
        CacheRecord {
            fetched_at_unix_s: now_s,
            payload: payload.clone(),
        },
    );
    if let Err(err) = save_disk_cache(data_dir, &cache) {
        eprintln!("[weather-mcp] failed to save geocode disk cache: {err}");
    }

    serde_json::to_string_pretty(&payload).map_err(|e| WeatherError::ApiDecode(e.to_string()))
}

struct ParsedCurrentWeather<'a> {
    payload: Value,
    temp_rounded: i64,
    symbol_code: &'a str,
    forecast_3day_json: Vec<Value>,
}

fn parse_current_weather_payload<'a>(
    raw: &'a Value,
    coords: (f64, f64),
    place: &str,
    unit: TemperatureUnit,
    now_s: u64,
) -> Result<ParsedCurrentWeather<'a>, WeatherError> {
    let (lat, lon) = coords;
    let timeseries = raw
        .get("properties")
        .and_then(|p| p.get("timeseries"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            WeatherError::ApiDecode(
                "Missing 'properties.timeseries' in MET Norway response".to_string(),
            )
        })?;
    let first = timeseries.first().ok_or_else(|| {
        WeatherError::ApiDecode("Empty 'properties.timeseries' in MET Norway response".to_string())
    })?;
    let data = first.get("data").ok_or_else(|| {
        WeatherError::ApiDecode("Missing 'data' in MET Norway timeseries entry".to_string())
    })?;
    let instant_details = data
        .get("instant")
        .and_then(|i| i.get("details"))
        .ok_or_else(|| {
            WeatherError::ApiDecode("Missing 'instant.details' in MET Norway response".to_string())
        })?;
    let temp_c = instant_details
        .get("air_temperature")
        .and_then(Value::as_f64)
        .ok_or_else(|| {
            WeatherError::ApiDecode("Missing 'air_temperature' in MET Norway response".to_string())
        })?;

    let temp = round_1dp(unit.convert_temp_c(temp_c));
    let humidity_pct = instant_details
        .get("relative_humidity")
        .and_then(Value::as_f64)
        .map(round_1dp);
    let wind_speed = instant_details
        .get("wind_speed")
        .and_then(Value::as_f64)
        .map(|w| round_1dp(unit.convert_wind_ms(w)));
    let precip_mm = extract_precip_mm(data).map(round_1dp);
    let symbol_code = extract_symbol_code(data);
    let observed_at = first.get("time").and_then(Value::as_str).unwrap_or("");

    let forecast_3day_rows = aggregate_daily_rows(timeseries, unit, usize::from(MIN_FORECAST_DAYS));
    let forecast_3day_json: Vec<Value> = forecast_3day_rows
        .iter()
        .filter_map(|row| serde_json::to_value(row).ok())
        .collect();

    let payload = json!({
        "place": place,
        "latitude": lat,
        "longitude": lon,
        "observed_at": observed_at,
        "fetched_at_unix_s": now_s,
        "stale": false,
        "unit": unit.as_str(),
        "temp": temp,
        "humidity_pct": humidity_pct,
        "precip_mm": precip_mm,
        "wind_speed": wind_speed,
        "wind_unit": unit.wind_label(),
        "symbol_code": symbol_code,
        "condition_label": met_symbol_label(symbol_code),
        "forecast_3day": forecast_3day_json,
        "attribution": ATTRIBUTION_TEXT,
    });
    Ok(ParsedCurrentWeather {
        payload,
        temp_rounded: round_temp_i64(temp),
        symbol_code,
        forecast_3day_json,
    })
}

/// Executes the `get_current_weather` MCP tool via MET Norway and refreshes
/// `.word-gremlin/badges/weather.json`.
///
/// # Errors
///
/// Returns [`WeatherError`] on disabled web access, missing/invalid coordinates, or API failure.
pub async fn tool_get_current_weather(
    data_dir: &Path,
    allow_web: bool,
    args: &Value,
) -> Result<String, WeatherError> {
    if !allow_web {
        return Err(WeatherError::WebDisabled);
    }
    let (lat, lon, place, unit) = resolve_location_and_unit(data_dir, args)?;

    let cache_key = format!("current:{}:{}", grid_key(lat, lon), unit.as_str());
    let now_s = unix_now_s()?;
    let mut cache = read_disk_cache(data_dir);
    let existing = cache.entries.get(&cache_key).cloned();
    if let Some(rec) = &existing
        && check_freshness(rec, now_s, CACHE_TTL_CURRENT_S) == CacheFreshness::Fresh
    {
        write_cached_badge(data_dir, &place, unit, rec, false);
        let mut out = rec.payload.clone();
        if let Some(map) = out.as_object_mut() {
            map.insert("stale".to_string(), Value::Bool(false));
            map.insert(
                "fetched_at_unix_s".to_string(),
                json!(rec.fetched_at_unix_s),
            );
        }
        return serde_json::to_string_pretty(&out)
            .map_err(|e| WeatherError::ApiDecode(e.to_string()));
    }

    let client = build_http_client()?;
    let endpoints = Endpoints::default();
    let params = vec![
        ("lat", format_met_coord(lat)),
        ("lon", format_met_coord(lon)),
    ];

    let raw = match fetch_bounded_json(&client, &endpoints.forecast, &params).await {
        Ok(val) => val,
        Err(err) => {
            if let Some(rec) = &existing {
                write_cached_badge(data_dir, &place, unit, rec, true);
            }
            return Err(WeatherError::HttpTransport(format_stale_error_payload(
                &err,
                existing.as_ref(),
            )));
        }
    };

    let parsed = parse_current_weather_payload(&raw, (lat, lon), &place, unit, now_s)?;
    cache.entries.insert(
        cache_key,
        CacheRecord {
            fetched_at_unix_s: now_s,
            payload: parsed.payload.clone(),
        },
    );
    let _ = save_disk_cache(data_dir, &cache);

    let badge = build_weather_badge_json(&WeatherBadgeInput {
        place: &place,
        temp_rounded: parsed.temp_rounded,
        symbol_code: parsed.symbol_code,
        unit,
        fetched_at_unix_s: now_s,
        stale: false,
        forecast_3day: &parsed.forecast_3day_json,
    });
    let _ = write_atomic_json(&badge_file_path(data_dir), &badge);

    serde_json::to_string_pretty(&parsed.payload)
        .map_err(|e| WeatherError::ApiDecode(e.to_string()))
}

/// Executes the `get_forecast` MCP tool (`mode: "hourly" | "daily"`) via MET Norway.
///
/// # Errors
///
/// Returns [`WeatherError`] on disabled web access, invalid mode/range, or API failure.
pub async fn tool_get_forecast(
    data_dir: &Path,
    allow_web: bool,
    args: &Value,
) -> Result<String, WeatherError> {
    if !allow_web {
        return Err(WeatherError::WebDisabled);
    }
    let (lat, lon, place, unit) = resolve_location_and_unit(data_dir, args)?;
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .map(str::trim)
        .ok_or_else(|| {
            WeatherError::InvalidInput(
                "Missing required parameter 'mode' ('hourly' or 'daily')".to_string(),
            )
        })?;

    let horizon = match mode {
        "daily" => {
            let days_raw = parse_optional_u8_param(args, "days", MIN_FORECAST_DAYS)?;
            validate_forecast_days(days_raw)?
        }
        "hourly" => {
            let hours_raw = parse_optional_u8_param(args, "hours", MAX_FORECAST_HOURS)?;
            validate_forecast_hours(hours_raw)?
        }
        other => {
            return Err(WeatherError::InvalidInput(format!(
                "Invalid forecast mode '{other}': expected 'hourly' or 'daily'"
            )));
        }
    };

    let cache_key = format!(
        "forecast:{mode}:{horizon}:{}:{}",
        grid_key(lat, lon),
        unit.as_str()
    );
    let now_s = unix_now_s()?;
    let mut cache = read_disk_cache(data_dir);
    let existing = cache.entries.get(&cache_key).cloned();
    if let Some(rec) = &existing
        && check_freshness(rec, now_s, CACHE_TTL_FORECAST_S) == CacheFreshness::Fresh
    {
        let mut out = rec.payload.clone();
        if let Some(map) = out.as_object_mut() {
            map.insert("stale".to_string(), Value::Bool(false));
            map.insert(
                "fetched_at_unix_s".to_string(),
                json!(rec.fetched_at_unix_s),
            );
        }
        return serde_json::to_string_pretty(&out)
            .map_err(|e| WeatherError::ApiDecode(e.to_string()));
    }

    let client = build_http_client()?;
    let endpoints = Endpoints::default();
    let params = vec![
        ("lat", format_met_coord(lat)),
        ("lon", format_met_coord(lon)),
    ];

    let raw = match fetch_bounded_json(&client, &endpoints.forecast, &params).await {
        Ok(val) => val,
        Err(err) => {
            return Err(WeatherError::HttpTransport(format_stale_error_payload(
                &err,
                existing.as_ref(),
            )));
        }
    };

    let timeseries = raw
        .get("properties")
        .and_then(|p| p.get("timeseries"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            WeatherError::ApiDecode(
                "Missing 'properties.timeseries' in MET Norway response".to_string(),
            )
        })?;

    let records = build_forecast_records(timeseries, mode, unit, usize::from(horizon));

    let payload = json!({
        "place": place,
        "latitude": lat,
        "longitude": lon,
        "mode": mode,
        "unit": unit.as_str(),
        "wind_unit": unit.wind_label(),
        "fetched_at_unix_s": now_s,
        "stale": false,
        "records": records,
        "attribution": ATTRIBUTION_TEXT,
    });

    cache.entries.insert(
        cache_key,
        CacheRecord {
            fetched_at_unix_s: now_s,
            payload: payload.clone(),
        },
    );
    let _ = save_disk_cache(data_dir, &cache);

    serde_json::to_string_pretty(&payload).map_err(|e| WeatherError::ApiDecode(e.to_string()))
}

fn build_forecast_records(
    timeseries: &[Value],
    mode: &str,
    unit: TemperatureUnit,
    count: usize,
) -> Vec<Value> {
    if mode == "daily" {
        return aggregate_daily_rows(timeseries, unit, count)
            .into_iter()
            .map(|row| {
                json!({
                    "date": row.date,
                    "symbol_code": row.symbol_code,
                    "condition_label": row.label,
                    "temp_max": row.hi,
                    "temp_min": row.lo,
                    "precip_mm": row.precip_mm,
                })
            })
            .collect();
    }

    let mut records = Vec::new();
    for entry in timeseries.iter().take(count) {
        let Some(ts) = entry.get("time").and_then(Value::as_str) else {
            continue;
        };
        let Some(data) = entry.get("data") else {
            continue;
        };
        let details = data.get("instant").and_then(|i| i.get("details"));
        let temp = details
            .and_then(|d| d.get("air_temperature"))
            .and_then(Value::as_f64)
            .map(|c| round_1dp(unit.convert_temp_c(c)));
        let humidity_pct = details
            .and_then(|d| d.get("relative_humidity"))
            .and_then(Value::as_f64)
            .map(round_1dp);
        let wind_speed = details
            .and_then(|d| d.get("wind_speed"))
            .and_then(Value::as_f64)
            .map(|w| round_1dp(unit.convert_wind_ms(w)));
        let precip_mm = extract_precip_mm(data).map(round_1dp);
        let sym = extract_symbol_code(data);
        records.push(json!({
            "time": ts,
            "symbol_code": sym,
            "condition_label": met_symbol_label(sym),
            "temp": temp,
            "humidity_pct": humidity_pct,
            "precip_mm": precip_mm,
            "wind_speed": wind_speed,
        }));
    }
    records
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coords_reject_non_finite_and_out_of_bounds() {
        assert!(validate_coords(40.0, -83.0).is_ok());
        assert!(validate_coords(-90.0, 180.0).is_ok());
        assert!(matches!(
            validate_coords(90.1, 0.0),
            Err(WeatherError::InvalidCoordinate { .. })
        ));
        assert!(matches!(
            validate_coords(0.0, -180.1),
            Err(WeatherError::InvalidCoordinate { .. })
        ));
        assert!(matches!(
            validate_coords(f64::NAN, 0.0),
            Err(WeatherError::InvalidCoordinate { .. })
        ));
        assert!(matches!(
            validate_coords(f64::INFINITY, 0.0),
            Err(WeatherError::InvalidCoordinate { .. })
        ));
    }

    #[test]
    fn met_coord_truncates_to_four_decimals() {
        assert_eq!(format_met_coord(35.676_219_5), "35.6762");
        assert_eq!(format_met_coord(-33.868_819_7), "-33.8688");
    }

    #[test]
    fn unit_conversions_match_expected_values() {
        assert!((TemperatureUnit::Fahrenheit.convert_temp_c(0.0) - 32.0).abs() < 1e-6);
        assert!((TemperatureUnit::Fahrenheit.convert_temp_c(100.0) - 212.0).abs() < 1e-6);
        assert!((TemperatureUnit::Celsius.convert_wind_ms(10.0) - 36.0).abs() < 1e-6);
        assert!((TemperatureUnit::Fahrenheit.convert_wind_ms(10.0) - 22.369_36).abs() < 1e-3);
    }

    #[test]
    fn met_symbol_labels_and_icons_handle_suffixes_and_thunder() {
        assert_eq!(met_symbol_label("clearsky_day"), "Clear");
        assert_eq!(met_symbol_icon("clearsky_night"), "sun");
        assert_eq!(met_symbol_label("partlycloudy_day"), "Partly Cloudy");
        assert_eq!(met_symbol_icon("partlycloudy_day"), "cloud-sun");
        assert_eq!(met_symbol_label("heavyrainandthunder"), "Thunderstorm");
        assert_eq!(met_symbol_icon("heavyrainandthunder"), "thunder");
    }

    #[test]
    fn forecast_bounds_reject_without_clamping() {
        assert_eq!(validate_forecast_days(3).ok(), Some(3));
        assert_eq!(validate_forecast_days(7).ok(), Some(7));
        assert!(matches!(
            validate_forecast_days(2),
            Err(WeatherError::InvalidRange {
                field: "days",
                value: 2
            })
        ));
        assert!(matches!(
            validate_forecast_days(14),
            Err(WeatherError::InvalidRange {
                field: "days",
                value: 14
            })
        ));
        assert_eq!(validate_forecast_hours(1).ok(), Some(1));
        assert_eq!(validate_forecast_hours(24).ok(), Some(24));
        assert!(matches!(
            validate_forecast_hours(0),
            Err(WeatherError::InvalidRange {
                field: "hours",
                value: 0
            })
        ));
        assert!(matches!(
            validate_forecast_hours(25),
            Err(WeatherError::InvalidRange {
                field: "hours",
                value: 25
            })
        ));
    }

    #[test]
    fn geocode_query_rejects_short_long_and_control_bytes() {
        assert_eq!(
            validate_geocode_query("  Tokyo, Japan  ").ok(),
            Some("Tokyo, Japan")
        );
        assert!(matches!(
            validate_geocode_query("A"),
            Err(WeatherError::InvalidQuery)
        ));
        assert!(matches!(
            validate_geocode_query("Tokyo\nJapan"),
            Err(WeatherError::InvalidQuery)
        ));
        let too_long = "x".repeat(GEOCODE_QUERY_MAX_B + 1);
        assert!(matches!(
            validate_geocode_query(&too_long),
            Err(WeatherError::InvalidQuery)
        ));
    }

    #[test]
    fn cache_freshness_handles_expiry_and_clock_rollback() {
        let rec = CacheRecord {
            fetched_at_unix_s: 1_000,
            payload: (),
        };
        assert_eq!(
            check_freshness(&rec, 1_899, CACHE_TTL_CURRENT_S),
            CacheFreshness::Fresh
        );
        assert_eq!(
            check_freshness(&rec, 1_900, CACHE_TTL_CURRENT_S),
            CacheFreshness::Stale { age_s: 900 }
        );
        assert_eq!(
            check_freshness(&rec, 500, CACHE_TTL_CURRENT_S),
            CacheFreshness::Fresh
        );
    }

    #[test]
    fn badge_json_conforms_to_external_badge_contract() {
        let badge = build_weather_badge_json(&WeatherBadgeInput {
            place: "Tokyo, Japan",
            temp_rounded: 42,
            symbol_code: "cloudy",
            unit: TemperatureUnit::Fahrenheit,
            fetched_at_unix_s: 1_797_807_870,
            stale: false,
            forecast_3day: &[],
        });
        assert_eq!(badge["id"], "weather");
        assert_eq!(badge["text"], "42°F · Cloudy");
        assert_eq!(badge["active"], true);
        assert_eq!(badge["updated_at_ms"], 1_797_807_870_000u64);
        assert_eq!(badge["details"]["symbol_code"], "cloudy");
        assert_eq!(badge["details"]["attribution"], ATTRIBUTION_TEXT);
        assert_eq!(badge["details"]["license"], ATTRIBUTION_LICENSE);
    }

    #[tokio::test]
    async fn weather_tools_require_allow_web_and_location() {
        let dir = std::env::temp_dir().join(format!("wg_weather_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");

        let err = tool_get_current_weather(&dir, false, &json!({})).await;
        assert!(matches!(err, Err(WeatherError::WebDisabled)));

        let err = tool_get_current_weather(&dir, true, &json!({})).await;
        assert!(matches!(err, Err(WeatherError::LocationNotConfigured)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_local_weather_config_merges_parent_default_and_user_overlay() {
        let root = std::env::temp_dir().join(format!("wg_weather_cfg_test_{}", std::process::id()));
        let data_dir = root.join(".word-gremlin");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&data_dir).expect("data dir");

        fs::write(
            root.join("config.default.json"),
            serde_json::to_string(&json!({
                "weather": {
                    "latitude": 35.6762,
                    "longitude": 139.6503,
                    "place_label": "Tokyo, Japan",
                    "unit": "fahrenheit"
                }
            }))
            .expect("default json"),
        )
        .expect("write default");

        fs::write(
            data_dir.join("config.user.json"),
            serde_json::to_string(&json!({
                "weather": {
                    "unit": "celsius"
                }
            }))
            .expect("user json"),
        )
        .expect("write user");

        let merged = load_local_weather_config(&data_dir);
        assert_eq!(merged.latitude, Some(35.6762));
        assert_eq!(merged.longitude, Some(139.6503));
        assert_eq!(merged.place_label, "Tokyo, Japan");
        assert_eq!(merged.unit.as_deref(), Some("celsius"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_optional_u8_param_rejects_invalid_and_overflow_values() {
        assert_eq!(parse_optional_u8_param(&json!({}), "days", 3).ok(), Some(3));
        assert_eq!(
            parse_optional_u8_param(&json!({ "days": null }), "days", 3).ok(),
            Some(3)
        );
        assert_eq!(
            parse_optional_u8_param(&json!({ "days": 5 }), "days", 3).ok(),
            Some(5)
        );
        assert!(matches!(
            parse_optional_u8_param(&json!({ "days": -1 }), "days", 3),
            Err(WeatherError::InvalidInput(_))
        ));
        assert!(matches!(
            parse_optional_u8_param(&json!({ "days": "5" }), "days", 3),
            Err(WeatherError::InvalidInput(_))
        ));
        assert!(matches!(
            parse_optional_u8_param(&json!({ "days": 2.5 }), "days", 3),
            Err(WeatherError::InvalidInput(_))
        ));
        assert!(matches!(
            parse_optional_u8_param(&json!({ "days": 999 }), "days", 3),
            Err(WeatherError::InvalidRange {
                field: "days",
                value: 255
            })
        ));
    }
}
