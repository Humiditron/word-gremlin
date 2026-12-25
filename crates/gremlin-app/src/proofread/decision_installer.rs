/*
######################################################
||                                                  ||
||  File:       decision_installer.rs               ||
||  Abstract:   Decision model asset manager.       ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Downloadable and uploadable Tier 1.5 ONNX decision-model asset manager.
//!
//! Fetches pre-packaged `decision-<model_id>.zip` bundles exclusively from the GitHub
//! `assets-v1` release (no Hugging Face fallback), pulls Microsoft's upstream ONNX Runtime
//! release ZIP directly from `microsoft/onnxruntime` GitHub Releases into
//! `<data_dir>/backends/onnxruntime/` (mirroring `llama.cpp`), and supports validated local
//! `.onnx` + `tokenizer.json` upload/import into `.word-gremlin/models/decision/custom/`.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokenizers::Tokenizer;
use zip::ZipArchive;

use crate::proofread::decision::DecisionModelKind;
use crate::proofread::pass2::CancelToken;

/// Reserved model ID for user-imported local ONNX bundles.
pub const CUSTOM_MODEL_ID: &str = "custom";
/// Zero-compression chunk archive containing all `decision-*.zip` bundles on `assets-v1`.
pub const DECISION_MODELS_BUNDLE_ASSET: &str = "decision_models.zip";
const DEFAULT_DECISION_RELEASE_HOST: &str = "github.com";
const DEFAULT_DECISION_RELEASE_REPO: &str = "Humiditron/word-gremlin";
const DEFAULT_DECISION_RELEASE_TAG: &str = "assets-v1";
const DECISION_ASSETS_URL_ENV: &str = "WORD_GREMLIN_DECISION_ASSETS_URL";
const GITHUB_API_HOST: &str = "api.github.com";
const ORT_RELEASE_REPO: &str = "microsoft/onnxruntime";
const MAX_RELEASES_JSON_BYTES: usize = 4 * 1024 * 1024;
const ORT_WIN_X64_PREFIX: &str = "onnxruntime-win-x64-";
const ORT_REQUIRED_DLL: &str = "onnxruntime.dll";
const ORT_DLL_NAMES: &[&str] = &[ORT_REQUIRED_DLL, "onnxruntime_providers_shared.dll"];
const MIN_ONNX_FILE_BYTES: u64 = 64;
const PROGRESS_THROTTLE_MS: u64 = 100;
const ALLOWED_BUNDLE_ENTRIES: &[&str] = &[
    "model.onnx",
    "encoder.onnx",
    "scorer.onnx",
    "tokenizer.json",
    "config.json",
];

/// Recoverable errors during decision-model download, verification, or local import.
#[derive(Debug, Error)]
pub enum DecisionInstallError {
    /// Requested model ID is not in [`DECISION_MODEL_CATALOG`].
    #[error("unknown decision model id: {0}")]
    UnknownModel(String),
    /// HTTP transport or non-success response status.
    #[error("http download error: {0}")]
    Http(String),
    /// Filesystem read, write, or rename error.
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    /// Model directory is missing required files or failed ONNX/tokenizer validation.
    #[error("invalid decision model bundle: {0}")]
    InvalidBundle(String),
    /// Caller cancelled an in-flight download via [`CancelToken`].
    #[error("decision model download cancelled")]
    Cancelled,
}

/// Static catalog entry for an auto-fetchable Tier 1.5 decision model.
#[derive(Debug, Clone, Copy)]
pub struct DecisionModelSpec {
    /// Stable model identifier stored in config.
    pub id: &'static str,
    /// Human-readable display label.
    pub label: &'static str,
    /// Adapter architecture family.
    pub kind: DecisionModelKind,
    /// Human-readable download size hint.
    pub size_hint: &'static str,
    /// Recommended default `automate_threshold`.
    #[expect(
        dead_code,
        reason = "Catalog metadata used when resetting model defaults in Settings"
    )]
    pub default_automate_threshold: f32,
}

/// Status row returned to Settings / Proofread UI for each cataloged or custom model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionModelStatus {
    /// Model identifier (`"safedecide-140m"`, `"custom"`, etc.).
    pub id: String,
    /// Display label.
    pub label: String,
    /// Architecture family.
    pub kind: DecisionModelKind,
    /// Human-readable size hint.
    pub size_hint: String,
    /// Whether a validated bundle is present on disk.
    pub downloaded: bool,
    /// Whether this entry matches the active configured `model_id`.
    pub active: bool,
    /// `true` for user-uploaded local models under `custom/`.
    pub custom: bool,
    /// Local directory path for this model bundle.
    pub local_dir: PathBuf,
}

/// Streaming download progress payload emitted on `proofread:model-download-progress`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionDownloadProgress {
    /// Model identifier currently downloading.
    pub model_id: String,
    /// Active file name being transferred.
    pub file_name: String,
    /// Bytes written so far for the active file.
    pub downloaded_bytes: u64,
    /// Total bytes reported by `Content-Length`, or `0` if unknown.
    pub total_bytes: u64,
    /// Percentage `[0.0, 100.0]` when `total_bytes > 0`, else `0.0`.
    pub percent: f32,
    /// Transfer stage (`"downloading"`, `"verifying"`, `"complete"`).
    pub stage: String,
}

/// Built-in catalog of downloadable Tier 1.5 ONNX decision models.
pub const DECISION_MODEL_CATALOG: &[DecisionModelSpec] = &[
    DecisionModelSpec {
        id: "safedecide-140m",
        label: "SafeDecide 140M (INT8, Default)",
        kind: DecisionModelKind::CrossEncoder,
        size_hint: "142 MB",
        default_automate_threshold: 0.70,
    },
    DecisionModelSpec {
        id: "decima-small",
        label: "Decima Small (INT8, Late-Interaction)",
        kind: DecisionModelKind::LateInteraction,
        size_hint: "144 MB",
        default_automate_threshold: 0.70,
    },
    DecisionModelSpec {
        id: "bekko-17m",
        label: "Bekko 17M (Ultra-Light)",
        kind: DecisionModelKind::SharedPrefix,
        size_hint: "29 MB",
        default_automate_threshold: 0.70,
    },
    DecisionModelSpec {
        id: "bekko-68m",
        label: "Bekko 68M (Shared-Prefix)",
        kind: DecisionModelKind::SharedPrefix,
        size_hint: "196 MB",
        default_automate_threshold: 0.70,
    },
];

/// RAII cleanup guard that removes a `.part` staging file if dropped before [`PartFileGuard::defuse`].
struct PartFileGuard {
    path: PathBuf,
    armed: bool,
}

impl PartFileGuard {
    const fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    const fn defuse(&mut self) {
        self.armed = false;
    }
}

impl Drop for PartFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Returns the root directory for decision-model assets (`<data_dir>/models/decision`).
#[must_use]
pub fn decision_models_root(data_dir: &Path) -> PathBuf {
    data_dir.join("models").join("decision")
}

/// Looks up a catalog entry by `model_id`.
#[must_use]
pub fn find_catalog_model(model_id: &str) -> Option<&'static DecisionModelSpec> {
    DECISION_MODEL_CATALOG
        .iter()
        .find(|spec| spec.id == model_id)
}

/// Resolves the [`DecisionModelKind`] for a cataloged or custom `model_id`.
#[must_use]
pub fn resolve_model_kind(model_id: &str) -> Option<DecisionModelKind> {
    if model_id == CUSTOM_MODEL_ID {
        return Some(DecisionModelKind::CustomCrossEncoder);
    }
    find_catalog_model(model_id).map(|spec| spec.kind)
}

/// Resolves the safe subdirectory `<models_root>/<sanitized_model_id>`.
///
/// # Returns
///
/// A [`PathBuf`] strictly contained within `models_root`.
///
/// # Errors
///
/// Returns [`DecisionInstallError::UnknownModel`] if `model_id` is empty or contains path separators.
pub fn model_dir_for(models_root: &Path, model_id: &str) -> Result<PathBuf, DecisionInstallError> {
    let valid = !model_id.is_empty()
        && model_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !valid {
        return Err(DecisionInstallError::UnknownModel(model_id.to_string()));
    }
    Ok(models_root.join(model_id))
}

/// Validates that `dir` contains a non-empty ONNX model file (`model.onnx` or `encoder.onnx`)
/// and a parseable Hugging Face `tokenizer.json`.
///
/// # Errors
///
/// Returns [`DecisionInstallError::InvalidBundle`] if any required artifact is missing,
/// truncated, HTML-corrupted, or unparseable.
pub fn validate_onnx_bundle(dir: &Path) -> Result<(), DecisionInstallError> {
    let model_onnx = dir.join("model.onnx");
    let encoder_onnx = dir.join("encoder.onnx");
    let primary_onnx = if model_onnx.is_file() {
        model_onnx
    } else if encoder_onnx.is_file() {
        encoder_onnx
    } else {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "missing model.onnx or encoder.onnx in {}",
            dir.display()
        )));
    };

    validate_onnx_file(&primary_onnx)?;

    let tokenizer_path = dir.join("tokenizer.json");
    if !tokenizer_path.is_file() {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "missing tokenizer.json in {}",
            dir.display()
        )));
    }
    Tokenizer::from_file(&tokenizer_path).map_err(|err| {
        DecisionInstallError::InvalidBundle(format!("invalid tokenizer.json: {err}"))
    })?;

    Ok(())
}

/// Lists all cataloged decision models plus any imported `custom` model with local status.
#[must_use]
pub fn list_decision_models(models_root: &Path, active_model_id: &str) -> Vec<DecisionModelStatus> {
    let mut rows: Vec<DecisionModelStatus> = DECISION_MODEL_CATALOG
        .iter()
        .map(|spec| {
            let local_dir = models_root.join(spec.id);
            let downloaded = validate_onnx_bundle(&local_dir).is_ok();
            DecisionModelStatus {
                id: spec.id.to_string(),
                label: spec.label.to_string(),
                kind: spec.kind,
                size_hint: spec.size_hint.to_string(),
                downloaded,
                active: active_model_id == spec.id,
                custom: false,
                local_dir,
            }
        })
        .collect();

    let custom_dir = models_root.join(CUSTOM_MODEL_ID);
    let custom_valid = validate_onnx_bundle(&custom_dir).is_ok();
    if custom_valid || active_model_id == CUSTOM_MODEL_ID {
        rows.push(DecisionModelStatus {
            id: CUSTOM_MODEL_ID.to_string(),
            label: "Custom Local ONNX Model".to_string(),
            kind: DecisionModelKind::CustomCrossEncoder,
            size_hint: "Local".to_string(),
            downloaded: custom_valid,
            active: active_model_id == CUSTOM_MODEL_ID,
            custom: true,
            local_dir: custom_dir,
        });
    }

    rows
}

/// Resolves the base URL for `assets-v1` decision-model downloads, honoring
/// `WORD_GREMLIN_DECISION_ASSETS_URL` when set.
#[must_use]
pub fn decision_assets_base_url() -> String {
    if let Ok(raw) = std::env::var(DECISION_ASSETS_URL_ENV) {
        let trimmed = raw.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!(
        "https://{DEFAULT_DECISION_RELEASE_HOST}/{DEFAULT_DECISION_RELEASE_REPO}/releases/download/{DEFAULT_DECISION_RELEASE_TAG}"
    )
}

/// Returns the canonical inner ZIP archive filename for `model_id` inside `decision_models.zip`.
#[must_use]
pub fn decision_bundle_asset_name(model_id: &str) -> String {
    format!("decision-{model_id}.zip")
}

/// Returns the `assets-v1` download URL for the consolidated `decision_models.zip` chunk.
#[must_use]
pub fn decision_models_bundle_release_url() -> String {
    format!(
        "{}/{}",
        decision_assets_base_url(),
        DECISION_MODELS_BUNDLE_ASSET
    )
}

/// Returns the `assets-v1` download URL for `model_id`'s pre-packaged ZIP bundle.
#[must_use]
pub fn decision_bundle_release_url(model_id: &str) -> String {
    format!(
        "{}/{}",
        decision_assets_base_url(),
        decision_bundle_asset_name(model_id)
    )
}

/// Downloads and validates a cataloged decision model into `<models_root>/<model_id>/`
/// by pulling the consolidated `decision_models.zip` chunk from the GitHub `assets-v1`
/// release and extracting all bundled decision models into `models_root`, streaming
/// throttled progress updates via `on_progress`.
///
/// # Returns
///
/// The validated local model directory [`PathBuf`].
///
/// # Errors
///
/// Returns [`DecisionInstallError`] on unknown model ID, cancellation, HTTP/IO error,
/// or bundle validation failure.
pub async fn download_decision_model<F>(
    models_root: &Path,
    model_id: &str,
    cancel: &CancelToken,
    mut on_progress: F,
) -> Result<PathBuf, DecisionInstallError>
where
    F: FnMut(DecisionDownloadProgress),
{
    let spec = find_catalog_model(model_id)
        .ok_or_else(|| DecisionInstallError::UnknownModel(model_id.to_string()))?;
    let target_dir = model_dir_for(models_root, spec.id)?;
    fs::create_dir_all(&target_dir)?;

    let client = Client::builder()
        .user_agent("word-gremlin/0.1.6")
        .build()
        .map_err(|err| DecisionInstallError::Http(err.to_string()))?;

    download_release_bundle(&client, spec.id, models_root, cancel, &mut on_progress).await?;

    on_progress(DecisionDownloadProgress {
        model_id: spec.id.to_string(),
        file_name: String::new(),
        downloaded_bytes: 0,
        total_bytes: 0,
        percent: 100.0,
        stage: "verifying".to_string(),
    });
    validate_onnx_bundle(&target_dir)?;

    on_progress(DecisionDownloadProgress {
        model_id: spec.id.to_string(),
        file_name: String::new(),
        downloaded_bytes: 0,
        total_bytes: 0,
        percent: 100.0,
        stage: "complete".to_string(),
    });
    Ok(target_dir)
}

async fn download_release_bundle<F>(
    client: &Client,
    model_id: &str,
    models_root: &Path,
    cancel: &CancelToken,
    on_progress: &mut F,
) -> Result<(), DecisionInstallError>
where
    F: FnMut(DecisionDownloadProgress),
{
    if cancel.is_cancelled() {
        return Err(DecisionInstallError::Cancelled);
    }
    fs::create_dir_all(models_root)?;
    let url = decision_models_bundle_release_url();
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|err| DecisionInstallError::Http(err.to_string()))?;

    if !resp.status().is_success() {
        return Err(DecisionInstallError::Http(format!(
            "GET {url} returned HTTP {}",
            resp.status()
        )));
    }

    let zip_part = models_root.join(".decision_models.zip.part");
    let mut guard = PartFileGuard::new(zip_part.clone());
    let meta = StreamMeta {
        dest: &zip_part,
        model_id,
        file_name: DECISION_MODELS_BUNDLE_ASSET,
    };
    stream_response_to_file(resp, &meta, cancel, on_progress).await?;
    extract_decision_models_chunk_zip(&zip_part, models_root)?;
    let _ = fs::remove_file(&zip_part);
    guard.defuse();
    Ok(())
}

fn extract_decision_models_chunk_zip(
    chunk_zip_path: &Path,
    models_root: &Path,
) -> Result<Vec<String>, DecisionInstallError> {
    let file = File::open(chunk_zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|err| {
        DecisionInstallError::InvalidBundle(format!("invalid decision_models.zip chunk: {err}"))
    })?;

    let mut extracted_ids = Vec::new();
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(|err| {
            DecisionInstallError::InvalidBundle(format!("zip entry error: {err}"))
        })?;
        if entry.is_dir() {
            continue;
        }
        let enclosed = entry.enclosed_name().ok_or_else(|| {
            DecisionInstallError::InvalidBundle(format!(
                "unsafe path in decision_models.zip: {}",
                entry.name()
            ))
        })?;
        let mut components = enclosed.components();
        let Some(Component::Normal(file_name)) = components.next() else {
            return Err(DecisionInstallError::InvalidBundle(format!(
                "unexpected path in decision_models.zip: {}",
                entry.name()
            )));
        };
        if components.next().is_some() {
            return Err(DecisionInstallError::InvalidBundle(format!(
                "nested path not allowed in decision_models.zip: {}",
                entry.name()
            )));
        }
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        let Some(model_id) = name_str
            .strip_prefix("decision-")
            .and_then(|rest| rest.strip_suffix(".zip"))
        else {
            continue;
        };
        let model_dir = model_dir_for(models_root, model_id)?;
        fs::create_dir_all(&model_dir)?;
        let nested_part = model_dir.join(".bundle.zip.part");
        let mut guard = PartFileGuard::new(nested_part.clone());
        let mut out = File::create(&nested_part)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
        drop(out);
        extract_decision_bundle_zip(&nested_part, &model_dir)?;
        let _ = fs::remove_file(&nested_part);
        guard.defuse();
        extracted_ids.push(model_id.to_string());
    }

    if extracted_ids.is_empty() {
        return Err(DecisionInstallError::InvalidBundle(
            "decision_models.zip contained no decision-<id>.zip bundles".to_string(),
        ));
    }
    Ok(extracted_ids)
}

fn extract_decision_bundle_zip(
    zip_path: &Path,
    target_dir: &Path,
) -> Result<(), DecisionInstallError> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|err| {
        DecisionInstallError::InvalidBundle(format!("invalid decision bundle zip: {err}"))
    })?;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(|err| {
            DecisionInstallError::InvalidBundle(format!("zip entry error: {err}"))
        })?;
        if entry.is_dir() {
            continue;
        }
        let enclosed = entry.enclosed_name().ok_or_else(|| {
            DecisionInstallError::InvalidBundle(format!(
                "unsafe path in decision bundle zip: {}",
                entry.name()
            ))
        })?;
        let mut components = enclosed.components();
        let Some(Component::Normal(file_name)) = components.next() else {
            return Err(DecisionInstallError::InvalidBundle(format!(
                "unexpected path in decision bundle zip: {}",
                entry.name()
            )));
        };
        if components.next().is_some() {
            return Err(DecisionInstallError::InvalidBundle(format!(
                "nested path not allowed in decision bundle zip: {}",
                entry.name()
            )));
        }
        let Some(name_str) = file_name.to_str() else {
            return Err(DecisionInstallError::InvalidBundle(
                "non-UTF-8 entry name in decision bundle zip".to_string(),
            ));
        };
        if !ALLOWED_BUNDLE_ENTRIES.contains(&name_str) {
            continue;
        }

        let dest = target_dir.join(name_str);
        let part = dest.with_extension("part");
        let mut guard = PartFileGuard::new(part.clone());
        let mut out = File::create(&part)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
        drop(out);
        replace_file(&part, &dest)?;
        guard.defuse();
    }
    Ok(())
}

/// Ensures Microsoft's Windows `onnxruntime.dll` (and `onnxruntime_providers_shared.dll`) are
/// installed in `dest_dir` by querying `microsoft/onnxruntime` GitHub Releases, downloading the
/// latest matching `onnxruntime-win-x64-<ver>.zip`, and extracting `lib/*.dll`.
///
/// # Returns
///
/// The resolved [`PathBuf`] to `onnxruntime.dll`.
///
/// # Errors
///
/// Returns [`DecisionInstallError`] on cancellation, GitHub API/HTTP error, or ZIP extraction
/// failure.
pub async fn ensure_onnx_runtime_installed<F>(
    dest_dir: &Path,
    cancel: &CancelToken,
    mut on_progress: F,
) -> Result<PathBuf, DecisionInstallError>
where
    F: FnMut(DecisionDownloadProgress),
{
    if let Some(existing) = crate::config::resolve_onnx_runtime_dll_path() {
        return Ok(existing);
    }
    if cancel.is_cancelled() {
        return Err(DecisionInstallError::Cancelled);
    }
    fs::create_dir_all(dest_dir)?;

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .user_agent("word-gremlin/0.1.6")
        .build()
        .map_err(|err| DecisionInstallError::Http(err.to_string()))?;

    let releases_url =
        format!("https://{GITHUB_API_HOST}/repos/{ORT_RELEASE_REPO}/releases?per_page=10");
    let mut req = client
        .get(&releases_url)
        .timeout(Duration::from_secs(30))
        .header("Accept", "application/vnd.github+json");
    if let Ok(token) = std::env::var("GITHUB_TOKEN") {
        let trimmed = token.trim();
        if !trimmed.is_empty() {
            req = req.bearer_auth(trimmed);
        }
    }

    let mut release_resp = req.send().await.map_err(|err| {
        DecisionInstallError::Http(format!("Failed to query ONNX Runtime releases: {err}"))
    })?;
    if !release_resp.status().is_success() {
        return Err(DecisionInstallError::Http(format!(
            "GET {releases_url} returned HTTP {}",
            release_resp.status()
        )));
    }

    let mut release_bytes = Vec::new();
    while let Some(chunk) = release_resp.chunk().await.map_err(|err| {
        DecisionInstallError::Http(format!("Failed reading ONNX Runtime releases: {err}"))
    })? {
        if release_bytes.len().saturating_add(chunk.len()) > MAX_RELEASES_JSON_BYTES {
            return Err(DecisionInstallError::Http(format!(
                "ONNX Runtime releases JSON exceeded {MAX_RELEASES_JSON_BYTES} bytes"
            )));
        }
        release_bytes.extend_from_slice(&chunk);
    }

    let releases: Vec<serde_json::Value> =
        serde_json::from_slice(&release_bytes).map_err(|err| {
            DecisionInstallError::Http(format!("Failed to parse ONNX Runtime releases JSON: {err}"))
        })?;
    let (_tag, asset_name, asset_url) = select_ort_win_x64_asset(&releases)?;

    let resp = client.get(&asset_url).send().await.map_err(|err| {
        DecisionInstallError::Http(format!("Failed to download {asset_name}: {err}"))
    })?;
    if !resp.status().is_success() {
        return Err(DecisionInstallError::Http(format!(
            "GET {asset_url} returned HTTP {}",
            resp.status()
        )));
    }

    let zip_part = dest_dir.join(".onnxruntime.zip.part");
    let mut guard = PartFileGuard::new(zip_part.clone());
    let meta = StreamMeta {
        dest: &zip_part,
        model_id: "onnxruntime",
        file_name: &asset_name,
    };
    stream_response_to_file(resp, &meta, cancel, &mut on_progress).await?;

    let zip_for_extract = zip_part.clone();
    let dest_for_extract = dest_dir.to_path_buf();
    let dll_path = tokio::task::spawn_blocking(move || {
        extract_ort_dlls_from_zip(&zip_for_extract, &dest_for_extract)
    })
    .await
    .map_err(|err| {
        DecisionInstallError::InvalidBundle(format!("ONNX Runtime unzip task failed: {err}"))
    })??;

    let _ = fs::remove_file(&zip_part);
    guard.defuse();
    Ok(dll_path)
}

fn matches_ort_win_x64_zip(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(ORT_WIN_X64_PREFIX) else {
        return false;
    };
    Path::new(rest)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        && rest.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

fn select_ort_win_x64_asset(
    releases: &[serde_json::Value],
) -> Result<(String, String, String), DecisionInstallError> {
    for release in releases {
        if release.get("draft").and_then(serde_json::Value::as_bool) == Some(true)
            || release
                .get("prerelease")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        {
            continue;
        }
        let tag = release
            .get("tag_name")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown");
        let Some(assets) = release.get("assets").and_then(serde_json::Value::as_array) else {
            continue;
        };
        for asset in assets {
            let Some(name) = asset.get("name").and_then(serde_json::Value::as_str) else {
                continue;
            };
            if !matches_ort_win_x64_zip(name) {
                continue;
            }
            let Some(url) = asset
                .get("browser_download_url")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            return Ok((tag.to_string(), name.to_string(), url.to_string()));
        }
    }
    Err(DecisionInstallError::Http(
        "No matching onnxruntime-win-x64-*.zip asset found in microsoft/onnxruntime releases"
            .to_string(),
    ))
}

fn extract_ort_dlls_from_zip(
    zip_path: &Path,
    dest_dir: &Path,
) -> Result<PathBuf, DecisionInstallError> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file).map_err(|err| {
        DecisionInstallError::InvalidBundle(format!("invalid ONNX Runtime zip: {err}"))
    })?;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(|err| {
            DecisionInstallError::InvalidBundle(format!("ONNX Runtime zip entry error: {err}"))
        })?;
        if entry.is_dir() {
            continue;
        }
        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };
        let Some(file_name) = enclosed.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let parent_is_lib = enclosed
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|dir| dir.eq_ignore_ascii_case("lib"));
        if !parent_is_lib {
            continue;
        }
        let Some(&canonical_name) = ORT_DLL_NAMES
            .iter()
            .find(|&&wanted| file_name.eq_ignore_ascii_case(wanted))
        else {
            continue;
        };

        let dest = dest_dir.join(canonical_name);
        let part = dest.with_extension("dll.part");
        let mut guard = PartFileGuard::new(part.clone());
        let mut out = File::create(&part)?;
        std::io::copy(&mut entry, &mut out)?;
        out.flush()?;
        drop(out);
        replace_file(&part, &dest)?;
        guard.defuse();
    }

    let required = dest_dir.join(ORT_REQUIRED_DLL);
    let valid = fs::metadata(&required).is_ok_and(|meta| meta.len() >= MIN_ONNX_FILE_BYTES);
    if !valid {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "ONNX Runtime archive did not contain a valid lib/{ORT_REQUIRED_DLL}"
        )));
    }
    Ok(required)
}

/// Imports a user-supplied local `.onnx` model and `tokenizer.json` into
/// `<models_root>/custom/` using atomic `.part -> rename` staging.
///
/// # Returns
///
/// The validated `custom` model directory [`PathBuf`].
///
/// # Errors
///
/// Returns [`DecisionInstallError::InvalidBundle`] if either source file fails validation,
/// or [`DecisionInstallError::Io`] on filesystem failure.
pub fn import_custom_decision_model(
    models_root: &Path,
    onnx_src: &Path,
    tokenizer_src: &Path,
) -> Result<PathBuf, DecisionInstallError> {
    validate_onnx_file(onnx_src)?;
    if !tokenizer_src.is_file() {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "tokenizer file does not exist: {}",
            tokenizer_src.display()
        )));
    }
    Tokenizer::from_file(tokenizer_src).map_err(|err| {
        DecisionInstallError::InvalidBundle(format!("invalid tokenizer.json: {err}"))
    })?;

    let dest_dir = model_dir_for(models_root, CUSTOM_MODEL_ID)?;
    fs::create_dir_all(&dest_dir)?;

    copy_file_atomic(onnx_src, &dest_dir.join("model.onnx"))?;
    copy_file_atomic(tokenizer_src, &dest_dir.join("tokenizer.json"))?;
    validate_onnx_bundle(&dest_dir)?;
    Ok(dest_dir)
}

fn validate_onnx_file(path: &Path) -> Result<(), DecisionInstallError> {
    if !path.is_file() {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "onnx file does not exist: {}",
            path.display()
        )));
    }
    let meta = fs::metadata(path)?;
    if meta.len() < MIN_ONNX_FILE_BYTES {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "onnx file too small ({} bytes): {}",
            meta.len(),
            path.display()
        )));
    }
    let prefix = read_header_prefix(path)?;
    let lower = String::from_utf8_lossy(&prefix).to_ascii_lowercase();
    if lower.trim_start().starts_with("<!doctype") || lower.trim_start().starts_with("<html") {
        return Err(DecisionInstallError::InvalidBundle(format!(
            "onnx file appears to be an HTML error page: {}",
            path.display()
        )));
    }
    Ok(())
}

fn read_header_prefix(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    use std::io::Read;
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 64];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn copy_file_atomic(src: &Path, dest: &Path) -> Result<(), DecisionInstallError> {
    let part = dest.with_extension("part");
    let mut guard = PartFileGuard::new(part.clone());
    fs::copy(src, &part)?;
    replace_file(&part, dest)?;
    guard.defuse();
    Ok(())
}

struct StreamMeta<'a> {
    dest: &'a Path,
    model_id: &'a str,
    file_name: &'a str,
}

async fn stream_response_to_file<F>(
    mut resp: reqwest::Response,
    meta: &StreamMeta<'_>,
    cancel: &CancelToken,
    on_progress: &mut F,
) -> Result<(), DecisionInstallError>
where
    F: FnMut(DecisionDownloadProgress),
{
    let total_bytes = resp.content_length().unwrap_or(0);
    let mut file = File::create(meta.dest)?;
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|err| DecisionInstallError::Http(err.to_string()))?
    {
        if cancel.is_cancelled() {
            return Err(DecisionInstallError::Cancelled);
        }
        file.write_all(&chunk)?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(PROGRESS_THROTTLE_MS) {
            emit_download_progress(
                on_progress,
                meta.model_id,
                meta.file_name,
                downloaded,
                total_bytes,
            );
            last_emit = Instant::now();
        }
    }
    file.flush()?;
    drop(file);

    emit_download_progress(
        on_progress,
        meta.model_id,
        meta.file_name,
        downloaded,
        total_bytes,
    );
    Ok(())
}

fn emit_download_progress<F>(
    on_progress: &mut F,
    model_id: &str,
    file_name: &str,
    downloaded: u64,
    total: u64,
) where
    F: FnMut(DecisionDownloadProgress),
{
    let percent = if total > 0 {
        ((downloaded as f64 / total as f64) * 100.0).min(100.0) as f32
    } else {
        0.0
    };
    on_progress(DecisionDownloadProgress {
        model_id: model_id.to_string(),
        file_name: file_name.to_string(),
        downloaded_bytes: downloaded,
        total_bytes: total,
        percent,
        stage: "downloading".to_string(),
    });
}

fn replace_file(part: &Path, dest: &Path) -> Result<(), std::io::Error> {
    if dest.exists() {
        fs::remove_file(dest)?;
    }
    fs::rename(part, dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn write_valid_tokenizer(path: &Path) {
        let minimal = r#"{
            "version": "1.0",
            "truncation": null,
            "padding": null,
            "added_tokens": [],
            "normalizer": null,
            "pre_tokenizer": { "type": "Whitespace" },
            "post_processor": null,
            "decoder": null,
            "model": {
                "type": "WordLevel",
                "vocab": { "[UNK]": 0, "hello": 1 },
                "unk_token": "[UNK]"
            }
        }"#;
        fs::write(path, minimal).expect("write minimal tokenizer.json");
    }

    #[test]
    fn part_file_guard_cleans_up_on_drop_unless_defused() {
        let tmp = TempDir::new().expect("tempdir");
        let p1 = tmp.path().join("aborted.part");
        fs::write(&p1, b"partial").expect("write p1");
        {
            let _guard = PartFileGuard::new(p1.clone());
        }
        assert!(!p1.exists());

        let p2 = tmp.path().join("committed.part");
        fs::write(&p2, b"done").expect("write p2");
        {
            let mut guard = PartFileGuard::new(p2.clone());
            guard.defuse();
        }
        assert!(p2.exists());
    }

    #[test]
    fn validate_bundle_rejects_missing_small_and_html_onnx() {
        let tmp = TempDir::new().expect("tempdir");
        let dir = tmp.path().join("bad");
        fs::create_dir_all(&dir).expect("mkdir");
        assert!(validate_onnx_bundle(&dir).is_err());

        fs::write(dir.join("model.onnx"), b"tiny").expect("write tiny");
        write_valid_tokenizer(&dir.join("tokenizer.json"));
        assert!(validate_onnx_bundle(&dir).is_err());

        fs::write(
            dir.join("model.onnx"),
            b"<!DOCTYPE html><html><body>404 Not Found</body></html>                ",
        )
        .expect("write html");
        assert!(validate_onnx_bundle(&dir).is_err());
    }

    #[test]
    fn import_custom_model_round_trip_and_catalog_listing() {
        let tmp = TempDir::new().expect("tempdir");
        let models_root = decision_models_root(tmp.path());

        let src_onnx = tmp.path().join("my_ranker.onnx");
        let src_tok = tmp.path().join("my_tok.json");
        fs::write(&src_onnx, [0x08u8; 256]).expect("write fake onnx");
        write_valid_tokenizer(&src_tok);

        let dest =
            import_custom_decision_model(&models_root, &src_onnx, &src_tok).expect("import custom");
        assert!(dest.join("model.onnx").is_file());
        assert!(dest.join("tokenizer.json").is_file());

        let listed = list_decision_models(&models_root, CUSTOM_MODEL_ID);
        assert_eq!(listed.len(), DECISION_MODEL_CATALOG.len() + 1);
        let custom_row = listed
            .iter()
            .find(|r| r.id == CUSTOM_MODEL_ID)
            .expect("custom row");
        assert!(custom_row.downloaded);
        assert!(custom_row.active);
        assert!(custom_row.custom);
    }

    #[test]
    fn model_dir_for_rejects_traversal() {
        let tmp = TempDir::new().expect("tempdir");
        assert!(model_dir_for(tmp.path(), "../escape").is_err());
        assert!(model_dir_for(tmp.path(), "a/b").is_err());
        assert!(model_dir_for(tmp.path(), "").is_err());
        assert!(model_dir_for(tmp.path(), "safedecide-140m").is_ok());
    }

    #[test]
    fn release_asset_names_and_urls_format_cleanly() {
        assert_eq!(
            decision_bundle_asset_name("safedecide-140m"),
            "decision-safedecide-140m.zip"
        );
        assert!(decision_models_bundle_release_url().ends_with("/decision_models.zip"));
        assert!(decision_bundle_release_url("bekko-68m").ends_with("/decision-bekko-68m.zip"));
        assert!(
            decision_bundle_release_url("decima-small").ends_with("/decision-decima-small.zip")
        );
    }

    #[test]
    fn extract_decision_bundle_zip_unpacks_valid_and_rejects_traversal() {
        use zip::CompressionMethod;
        use zip::write::SimpleFileOptions;

        let tmp = TempDir::new().expect("tempdir");
        let valid_zip = tmp.path().join("valid.zip");
        {
            let file = File::create(&valid_zip).expect("create valid zip");
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            writer.start_file("model.onnx", opts).expect("start model");
            writer.write_all(&[0x08u8; 128]).expect("write model");
            writer
                .start_file("tokenizer.json", opts)
                .expect("start tok");
            let tok_tmp = tmp.path().join("tok_src.json");
            write_valid_tokenizer(&tok_tmp);
            writer
                .write_all(&fs::read(&tok_tmp).expect("read tok"))
                .expect("write tok");
            writer.start_file("README.md", opts).expect("start ignored");
            writer.write_all(b"ignored").expect("write ignored");
            writer.finish().expect("finish valid zip");
        }

        let out_dir = tmp.path().join("out");
        fs::create_dir_all(&out_dir).expect("mkdir out");
        extract_decision_bundle_zip(&valid_zip, &out_dir).expect("extract valid");
        assert!(validate_onnx_bundle(&out_dir).is_ok());
        assert!(!out_dir.join("README.md").exists());

        // Pack into a zero-compression outer decision_models.zip chunk and verify full unpack.
        let chunk_zip = tmp.path().join("decision_models.zip");
        {
            let file = File::create(&chunk_zip).expect("create chunk zip");
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer
                .start_file("decision-safedecide-140m.zip", opts)
                .expect("start inner");
            writer
                .write_all(&fs::read(&valid_zip).expect("read valid zip"))
                .expect("write inner");
            writer.finish().expect("finish chunk zip");
        }
        let models_root = tmp.path().join("models_root");
        let ids = extract_decision_models_chunk_zip(&chunk_zip, &models_root)
            .expect("extract chunk");
        assert_eq!(ids, vec!["safedecide-140m".to_string()]);
        assert!(validate_onnx_bundle(&models_root.join("safedecide-140m")).is_ok());

        let bad_zip = tmp.path().join("bad.zip");
        {
            let file = File::create(&bad_zip).expect("create bad zip");
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            writer.start_file("../evil.onnx", opts).expect("start evil");
            writer.write_all(b"nope").expect("write evil");
            writer.finish().expect("finish bad zip");
        }
        assert!(extract_decision_bundle_zip(&bad_zip, &out_dir).is_err());
    }

    #[test]
    fn select_ort_release_picks_cpu_win_x64_zip_and_skips_gpu_and_prereleases() {
        let payload: Vec<serde_json::Value> = serde_json::from_str(
            r#"[
                {
                    "tag_name": "v1.33.0-rc1",
                    "draft": false,
                    "prerelease": true,
                    "assets": [{
                        "name": "onnxruntime-win-x64-1.33.0.zip",
                        "browser_download_url": "https://example.invalid/rc.zip"
                    }]
                },
                {
                    "tag_name": "v1.32.0",
                    "draft": false,
                    "prerelease": false,
                    "assets": [
                        {
                            "name": "onnxruntime-win-x64-gpu-1.32.0.zip",
                            "browser_download_url": "https://example.invalid/gpu.zip"
                        },
                        {
                            "name": "onnxruntime-win-x64-1.32.0.zip",
                            "browser_download_url": "https://example.invalid/cpu.zip"
                        }
                    ]
                }
            ]"#,
        )
        .expect("parse releases json");

        let (tag, name, url) = select_ort_win_x64_asset(&payload).expect("select win-x64 zip");
        assert_eq!(tag, "v1.32.0");
        assert_eq!(name, "onnxruntime-win-x64-1.32.0.zip");
        assert_eq!(url, "https://example.invalid/cpu.zip");
    }

    #[test]
    fn extract_ort_dlls_from_zip_extracts_lib_dlls_and_skips_headers_and_pdbs() {
        use zip::write::SimpleFileOptions;

        let tmp = TempDir::new().expect("tempdir");
        let ort_zip = tmp.path().join("onnxruntime-win-x64-1.32.0.zip");
        {
            let file = File::create(&ort_zip).expect("create ort zip");
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            writer
                .start_file("onnxruntime-win-x64-1.32.0/lib/onnxruntime.dll", opts)
                .expect("start main dll");
            writer.write_all(&[0x4du8; 128]).expect("write main dll");
            writer
                .start_file(
                    "onnxruntime-win-x64-1.32.0/lib/onnxruntime_providers_shared.dll",
                    opts,
                )
                .expect("start shared dll");
            writer.write_all(&[0x5au8; 128]).expect("write shared dll");
            writer
                .start_file("onnxruntime-win-x64-1.32.0/lib/onnxruntime.pdb", opts)
                .expect("start pdb");
            writer.write_all(b"pdb-ignored").expect("write pdb");
            writer
                .start_file(
                    "onnxruntime-win-x64-1.32.0/include/onnxruntime_c_api.h",
                    opts,
                )
                .expect("start header");
            writer.write_all(b"header-ignored").expect("write header");
            writer.finish().expect("finish ort zip");
        }

        let out_dir = tmp.path().join("ort_out");
        fs::create_dir_all(&out_dir).expect("mkdir ort_out");
        let dll = extract_ort_dlls_from_zip(&ort_zip, &out_dir).expect("extract ort dlls");
        assert_eq!(dll, out_dir.join("onnxruntime.dll"));
        assert!(out_dir.join("onnxruntime.dll").is_file());
        assert!(out_dir.join("onnxruntime_providers_shared.dll").is_file());
        assert!(!out_dir.join("onnxruntime.pdb").exists());
        assert!(!out_dir.join("onnxruntime_c_api.h").exists());
    }
}
