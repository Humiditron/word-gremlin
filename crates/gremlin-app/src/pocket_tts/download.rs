/*
######################################################
||                                                  ||
||  File:       download.rs                         ||
||  Abstract:   Pocket TTS asset downloader.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Port of `download_if_necessary` from `pocket_tts/utils/utils.py`: `hf://` paths go through the
//! Hugging Face cache, shared with the Python package, and `http(s)://` URLs through
//! `~/.cache/pocket_tts`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use hf_hub::progress::{DownloadEvent, FileStatus, ProgressEvent, ProgressHandler};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::config::{resolve_data_dir, resolve_repo_root};

/// Zero-compression chunk archive containing `pocket_tts.zip` and all `pocket_tts-*.gguf` weights.
pub const POCKET_TTS_BUNDLE_ASSET: &str = "pocket_tts_bundle.zip";
const DEFAULT_GGUF_RELEASE_HOST: &str = "github.com";
const DEFAULT_GGUF_RELEASE_REPO: &str = "Humiditron/word-gremlin";
const DEFAULT_GGUF_RELEASE_TAG: &str = "assets-v1";
const GGUF_ASSETS_URL_ENV: &str = "WORD_GREMLIN_TTS_ASSETS_URL";
const GGUF_MAGIC: &[u8; 4] = b"GGUF";
const ZIP_MAGIC: &[u8; 4] = b"PK\x03\x04";

#[derive(Debug, Clone, serde::Serialize)]
pub struct TtsDownloadProgress {
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub done: bool,
}

pub trait ProgressSink: Send + Sync {
    fn emit(&self, progress: TtsDownloadProgress);
}

struct GlobalProgressSink;

impl ProgressSink for GlobalProgressSink {
    fn emit(&self, progress: TtsDownloadProgress) {
        if let Some(listener) = PROGRESS_LISTENER.get() {
            listener(progress);
        }
    }
}

type ProgressListener = Arc<dyn Fn(TtsDownloadProgress) + Send + Sync>;
static PROGRESS_LISTENER: OnceLock<ProgressListener> = OnceLock::new();

pub fn set_progress_listener(f: impl Fn(TtsDownloadProgress) + Send + Sync + 'static) {
    let _ = PROGRESS_LISTENER.set(Arc::new(f));
}

struct HfProgressBridge {
    filename: String,
    last_emit: Mutex<Option<Instant>>,
    seen_bytes: AtomicBool,
    sink: Arc<dyn ProgressSink>,
}

impl HfProgressBridge {
    fn new(filename: String) -> Self {
        Self::with_sink(filename, Arc::new(GlobalProgressSink))
    }

    fn with_sink(filename: String, sink: Arc<dyn ProgressSink>) -> Self {
        Self {
            filename,
            last_emit: Mutex::new(None),
            seen_bytes: AtomicBool::new(false),
            sink,
        }
    }
}

impl ProgressHandler for HfProgressBridge {
    fn on_progress(&self, event: &ProgressEvent) {
        let ProgressEvent::Download(dl) = event else {
            return;
        };
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "Only Progress, AggregateProgress, and Complete events drive download progress UI"
        )]
        match dl {
            DownloadEvent::Progress { files } => {
                let target = files
                    .iter()
                    .rev()
                    .find(|f| f.filename.ends_with(&self.filename))
                    .or_else(|| files.last());
                let Some(f) = target else {
                    return;
                };
                let emit_complete = f.status == FileStatus::Complete
                    && (self.seen_bytes.load(Ordering::Relaxed) || f.total_bytes > 0);
                if emit_complete {
                    let total = (f.total_bytes > 0).then_some(f.total_bytes);
                    self.sink.emit(TtsDownloadProgress {
                        filename: self.filename.clone(),
                        downloaded_bytes: f.bytes_completed.max(f.total_bytes),
                        total_bytes: total,
                        percent: total.map(|_| 100),
                        done: true,
                    });
                    return;
                }
                if f.status == FileStatus::Complete {
                    return;
                }
                if f.bytes_completed == 0 {
                    return;
                }
                self.seen_bytes.store(true, Ordering::Relaxed);
                let mut last = self
                    .last_emit
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if last.is_some_and(|prev| prev.elapsed() < Duration::from_millis(80)) {
                    return;
                }
                *last = Some(Instant::now());
                let total = (f.total_bytes > 0).then_some(f.total_bytes);
                let percent = total.map(|t| ((f.bytes_completed * 100) / t).min(100) as u8);
                self.sink.emit(TtsDownloadProgress {
                    filename: self.filename.clone(),
                    downloaded_bytes: f.bytes_completed,
                    total_bytes: total,
                    percent,
                    done: false,
                });
            }
            DownloadEvent::AggregateProgress {
                bytes_completed,
                total_bytes,
                ..
            } => {
                if *bytes_completed == 0 {
                    return;
                }
                self.seen_bytes.store(true, Ordering::Relaxed);
                let mut last = self
                    .last_emit
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if last.is_some_and(|prev| prev.elapsed() < Duration::from_millis(80)) {
                    return;
                }
                *last = Some(Instant::now());
                let total = (*total_bytes > 0).then_some(*total_bytes);
                let percent = total.map(|t| ((*bytes_completed * 100) / t).min(100) as u8);
                self.sink.emit(TtsDownloadProgress {
                    filename: self.filename.clone(),
                    downloaded_bytes: *bytes_completed,
                    total_bytes: total,
                    percent,
                    done: false,
                });
            }
            DownloadEvent::Complete if self.seen_bytes.load(Ordering::Relaxed) => {
                self.sink.emit(TtsDownloadProgress {
                    filename: self.filename.clone(),
                    downloaded_bytes: 0,
                    total_bytes: None,
                    percent: Some(100),
                    done: true,
                });
            }
            _ => {}
        }
    }
}

/// Target quantization format used when resolving bundled Pocket TTS GGUF weights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeightQuant {
    Q80,
    Q40,
}

impl WeightQuant {
    /// Infers the matching [`WeightQuant`] from an `xn` backend type `Q`.
    #[must_use]
    pub fn for_backend<Q: 'static>() -> Self {
        let name = std::any::type_name::<Q>();
        if name.contains("Q40") {
            Self::Q40
        } else {
            Self::Q80
        }
    }

    /// Returns the GGUF model filename for this quantization level.
    #[must_use]
    pub const fn gguf_filename(self) -> &'static str {
        match self {
            Self::Q80 => "model.q8.gguf",
            Self::Q40 => "model.q4.gguf",
        }
    }

    /// Returns the short quantization label used in standalone release GGUF asset names.
    #[must_use]
    pub const fn release_quant_label(self) -> &'static str {
        match self {
            Self::Q80 => "q8",
            Self::Q40 => "q4",
        }
    }
}

fn is_model_checkpoint_rel(rel_path: &str) -> bool {
    if let Some(prefix) = rel_path.strip_suffix("model.safetensors") {
        return prefix.is_empty() || prefix.ends_with('/');
    }
    Path::new(rel_path)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
}

/// Returns local relative candidate paths for a bundled Pocket TTS asset.
///
/// Model checkpoints (`.../model.safetensors`) are rewritten strictly to the
/// GGUF matching `quant` (`model.q8.gguf` or `model.q4.gguf`); raw
/// `model.safetensors` checkpoints are never loaded at runtime.
pub fn bundled_asset_candidates_for_quant(rel_path: &str, quant: WeightQuant) -> Vec<String> {
    if let Some(prefix) = rel_path.strip_suffix("model.safetensors")
        && (prefix.is_empty() || prefix.ends_with('/'))
    {
        return vec![format!("{prefix}{}", quant.gguf_filename())];
    }
    vec![rel_path.to_string()]
}

/// Resolves `rel_path` inside `root` for `quant` (GGUF-only for model checkpoints).
pub fn resolve_bundled_in_root_for_quant(
    root: &Path,
    rel_path: &str,
    quant: WeightQuant,
) -> Option<PathBuf> {
    for candidate in bundled_asset_candidates_for_quant(rel_path, quant) {
        let path = root.join(&candidate);
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// Resolves a bundled Pocket TTS asset from `.word-gremlin/pocket_tts` or
/// `assets/pocket_tts` (GGUF-only for model checkpoints).
pub fn resolve_bundled_pocket_tts_asset_for_quant(
    rel_path: &str,
    quant: WeightQuant,
) -> Option<PathBuf> {
    if let Some(path) =
        resolve_bundled_in_root_for_quant(&resolve_data_dir().join("pocket_tts"), rel_path, quant)
    {
        return Some(path);
    }
    resolve_bundled_in_root_for_quant(
        &resolve_repo_root().join("assets").join("pocket_tts"),
        rel_path,
        quant,
    )
}

/// Resolves a bundled Pocket TTS asset using the default `q8_0` preference.
pub fn resolve_bundled_pocket_tts_asset(rel_path: &str) -> Option<PathBuf> {
    resolve_bundled_pocket_tts_asset_for_quant(rel_path, WeightQuant::Q80)
}

/// Maps a relative Pocket TTS checkpoint path (e.g.
/// `languages/english_18m_refl_2026-10/model.safetensors`) to its standalone
/// GitHub Release asset filename (e.g.
/// `pocket_tts-english_18m_refl_2026-10-q8.gguf`).
///
/// # Errors
///
/// Returns an error if `rel_path` does not match `languages/<checkpoint>/<model>`.
pub fn release_gguf_asset_name(rel_path: &str, quant: WeightQuant) -> Result<String> {
    let normalized = rel_path.trim_start_matches('/');
    let mut parts = normalized.split('/');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("languages"), Some(ckpt), Some(file), None)
            if !ckpt.is_empty()
                && (file == "model.safetensors"
                    || Path::new(file)
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))) =>
        {
            Ok(format!(
                "pocket_tts-{ckpt}-{}.gguf",
                quant.release_quant_label()
            ))
        }
        _ => anyhow::bail!(
            "Cannot derive release GGUF asset name from Pocket TTS checkpoint path '{rel_path}'"
        ),
    }
}

fn gguf_release_url(asset_name: &str) -> String {
    if let Ok(base) = std::env::var(GGUF_ASSETS_URL_ENV) {
        let trimmed = base.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return format!("{trimmed}/{asset_name}");
        }
    }
    format!(
        "https://{DEFAULT_GGUF_RELEASE_HOST}/{DEFAULT_GGUF_RELEASE_REPO}/releases/download/{DEFAULT_GGUF_RELEASE_TAG}/{asset_name}"
    )
}

/// Parses a `pocket_tts-<checkpoint>-<q4|q8>.gguf` archive entry name into its
/// relative path under `.word-gremlin/pocket_tts/` (`languages/<checkpoint>/model.<q>.gguf`).
#[must_use]
pub fn parse_release_gguf_entry_rel_path(entry_name: &str) -> Option<String> {
    let rest = entry_name.strip_prefix("pocket_tts-")?;
    let (ckpt, gguf_name) = if let Some(ckpt) = rest.strip_suffix("-q8.gguf") {
        (ckpt, WeightQuant::Q80.gguf_filename())
    } else if let Some(ckpt) = rest.strip_suffix("-q4.gguf") {
        (ckpt, WeightQuant::Q40.gguf_filename())
    } else {
        return None;
    };
    if ckpt.is_empty()
        || ckpt.contains('/')
        || ckpt.contains('\\')
        || ckpt.contains("..")
    {
        return None;
    }
    Some(format!("languages/{ckpt}/{gguf_name}"))
}

fn stream_zip_chunk_to_file(
    mut response: reqwest::blocking::Response,
    part_path: &Path,
    display_name: &str,
) -> Result<()> {
    let total_bytes = response.content_length();
    let mut file = std::fs::File::create(part_path)
        .with_context(|| format!("cannot create {}", part_path.display()))?;
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    let mut header = [0u8; 4];
    let mut header_len = 0usize;
    let mut downloaded: u64 = 0;
    let mut last_emit: Option<Instant> = None;
    let sink = GlobalProgressSink;

    loop {
        let n = response
            .read(&mut buf)
            .with_context(|| format!("failed reading response body for {display_name}"))?;
        if n == 0 {
            break;
        }
        if header_len < ZIP_MAGIC.len() {
            let take = (ZIP_MAGIC.len() - header_len).min(n);
            header[header_len..header_len + take].copy_from_slice(&buf[..take]);
            header_len += take;
            if header_len == ZIP_MAGIC.len() && &header != ZIP_MAGIC {
                anyhow::bail!(
                    "Downloaded file '{display_name}' is not a valid ZIP archive (bad magic header)"
                );
            }
        }
        file.write_all(&buf[..n])
            .with_context(|| format!("failed writing {}", part_path.display()))?;
        downloaded += n as u64;

        if last_emit.is_none_or(|prev| prev.elapsed() >= Duration::from_millis(80)) {
            last_emit = Some(Instant::now());
            let percent = total_bytes
                .filter(|&t| t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(100) as u8);
            sink.emit(TtsDownloadProgress {
                filename: display_name.to_string(),
                downloaded_bytes: downloaded,
                total_bytes,
                percent,
                done: false,
            });
        }
    }

    if header_len < ZIP_MAGIC.len() {
        anyhow::bail!("Downloaded file '{display_name}' is truncated ({downloaded} bytes)");
    }
    file.flush()
        .with_context(|| format!("failed flushing {}", part_path.display()))?;
    sink.emit(TtsDownloadProgress {
        filename: display_name.to_string(),
        downloaded_bytes: downloaded,
        total_bytes: total_bytes.or(Some(downloaded)),
        percent: Some(100),
        done: true,
    });
    Ok(())
}

fn extract_ggufs_from_bundle_zip(zip_path: &Path, pocket_tts_root: &Path) -> Result<usize> {
    let file = std::fs::File::open(zip_path)
        .with_context(|| format!("cannot open {}", zip_path.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("invalid Pocket TTS bundle zip: {}", zip_path.display()))?;

    let mut extracted = 0usize;
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .with_context(|| format!("zip entry error at index {idx}"))?;
        if entry.is_dir() {
            continue;
        }
        let Some(rel_path) = parse_release_gguf_entry_rel_path(entry.name()) else {
            continue;
        };
        let dest = pocket_tts_root.join(&rel_path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let part_path = dest.with_extension("gguf.part");
        let _ = std::fs::remove_file(&part_path);
        let extract_result = (|| -> Result<()> {
            let mut out = std::fs::File::create(&part_path)
                .with_context(|| format!("cannot create {}", part_path.display()))?;
            let mut header = [0u8; 4];
            let mut header_len = 0usize;
            loop {
                let n = entry.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if header_len < GGUF_MAGIC.len() {
                    let take = (GGUF_MAGIC.len() - header_len).min(n);
                    header[header_len..header_len + take].copy_from_slice(&buf[..take]);
                    header_len += take;
                    if header_len == GGUF_MAGIC.len() && &header != GGUF_MAGIC {
                        anyhow::bail!(
                            "Bundle entry '{}' is not a valid GGUF binary (bad magic header)",
                            entry.name()
                        );
                    }
                }
                out.write_all(&buf[..n])?;
            }
            if header_len < GGUF_MAGIC.len() {
                anyhow::bail!("Bundle entry '{}' is truncated", entry.name());
            }
            out.flush()?;
            Ok(())
        })();
        if let Err(err) = extract_result {
            let _ = std::fs::remove_file(&part_path);
            return Err(err);
        }
        if dest.exists() {
            let _ = std::fs::remove_file(&dest);
        }
        std::fs::rename(&part_path, &dest).with_context(|| {
            format!(
                "failed moving {} to {}",
                part_path.display(),
                dest.display()
            )
        })?;
        extracted += 1;
    }

    Ok(extracted)
}

fn download_tts_bundle_and_extract(url: &str, pocket_tts_root: &Path) -> Result<usize> {
    std::fs::create_dir_all(pocket_tts_root)
        .with_context(|| format!("cannot create {}", pocket_tts_root.display()))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .build()
        .context("cannot initialize HTTP client for Pocket TTS bundle download")?;
    let response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .with_context(|| format!("cannot download Pocket TTS bundle from {url}"))?;

    let part_path = pocket_tts_root.join(".pocket_tts_bundle.zip.part");
    let _ = std::fs::remove_file(&part_path);
    let result = (|| -> Result<usize> {
        stream_zip_chunk_to_file(response, &part_path, POCKET_TTS_BUNDLE_ASSET)?;
        extract_ggufs_from_bundle_zip(&part_path, pocket_tts_root)
    })();
    let _ = std::fs::remove_file(&part_path);
    result
}

/// Resolves the local Pocket TTS GGUF checkpoint matching `quant`, or downloads
/// the full `pocket_tts_bundle.zip` chunk on demand and extracts all GGUF
/// checkpoints into `.word-gremlin/pocket_tts/`.
///
/// # Errors
///
/// Returns an error if the checkpoint path is unsupported or the chunk download
/// fails validation or network transfer.
pub fn ensure_gguf_model_downloaded(rel_path: &str, quant: WeightQuant) -> Result<PathBuf> {
    if let Some(existing) = resolve_bundled_pocket_tts_asset_for_quant(rel_path, quant) {
        return Ok(existing);
    }
    let gguf_rel = bundled_asset_candidates_for_quant(rel_path, quant)
        .into_iter()
        .next()
        .unwrap_or_else(|| rel_path.to_string());
    let asset_name = release_gguf_asset_name(rel_path, quant)?;
    let pocket_tts_root = resolve_data_dir().join("pocket_tts");
    let dest = pocket_tts_root.join(&gguf_rel);
    let url = gguf_release_url(POCKET_TTS_BUNDLE_ASSET);
    tracing::info!(
        bundle = POCKET_TTS_BUNDLE_ASSET,
        %asset_name,
        dest = %dest.display(),
        "Downloading Pocket TTS GGUF chunk bundle on demand"
    );
    let extracted = download_tts_bundle_and_extract(&url, &pocket_tts_root).with_context(|| {
        format!(
            "Failed to fetch Pocket TTS chunk '{POCKET_TTS_BUNDLE_ASSET}' (set {GGUF_ASSETS_URL_ENV} to override the release base URL, or place '{gguf_rel}' under .word-gremlin/pocket_tts/)"
        )
    })?;
    if !dest.is_file() {
        anyhow::bail!(
            "Downloaded '{POCKET_TTS_BUNDLE_ASSET}' ({extracted} GGUF files extracted) but requested checkpoint '{asset_name}' was not present"
        );
    }
    Ok(dest)
}

pub fn download_if_necessary_for_quant(file_path: &str, quant: WeightQuant) -> Result<PathBuf> {
    if file_path.starts_with("http://") || file_path.starts_with("https://") {
        download_url(file_path)
    } else if let Some(rest) = file_path.strip_prefix("hf://") {
        let (repo_id, filename, revision) = split_hf_path(rest)?;
        if is_model_checkpoint_rel(&filename) {
            return ensure_gguf_model_downloaded(&filename, quant);
        }
        if let Some(bundled) = resolve_bundled_pocket_tts_asset_for_quant(&filename, quant) {
            return Ok(bundled);
        }
        download_hf(repo_id, &filename, revision)
            .with_context(|| format!("cannot download {file_path}"))
    } else {
        Ok(PathBuf::from(file_path))
    }
}

pub fn download_if_necessary(file_path: &str) -> Result<PathBuf> {
    download_if_necessary_for_quant(file_path, WeightQuant::Q80)
}

/// `owner/name/path/in/repo[@revision]` into its parts.
fn split_hf_path(path: &str) -> Result<(&str, String, Option<&str>)> {
    let (owner, rest) = path.split_once('/').ok_or_else(|| {
        anyhow::anyhow!("`hf://{path}` should look like hf://<owner>/<repo>/<file>[@revision]")
    })?;
    let (repo, filename) = rest.split_once('/').ok_or_else(|| {
        anyhow::anyhow!("`hf://{path}` should look like hf://<owner>/<repo>/<file>[@revision]")
    })?;
    let repo_end = owner.len() + 1 + repo.len();
    let repo_id = path
        .get(..repo_end)
        .ok_or_else(|| anyhow::anyhow!("`hf://{path}` has invalid UTF-8 repo boundary"))?;
    match filename.split_once('@') {
        Some((filename, revision)) => Ok((repo_id, filename.to_string(), Some(revision))),
        None => Ok((repo_id, filename.to_string(), None)),
    }
}

/// The client reads `HF_TOKEN`, `HF_ENDPOINT`, `HF_HOME` and the token `hf auth login` stores.
fn download_hf(repo_id: &str, filename: &str, revision: Option<&str>) -> Result<PathBuf> {
    let client = hf_hub::HFClientSync::new()?;
    let (owner, name) = hf_hub::split_id(repo_id);
    let short_name = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(filename)
        .to_string();
    let path = client
        .model(owner, name)
        .download_file()
        .filename(filename)
        .maybe_revision(revision.map(str::to_string))
        .progress(HfProgressBridge::new(short_name))
        .send()?;
    Ok(path)
}

pub fn cache_directory() -> Result<PathBuf> {
    let home = std::env::home_dir().context("cannot locate the home directory")?;
    let dir = home.join(".cache").join("pocket_tts");
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

fn download_url(url: &str) -> Result<PathBuf> {
    let url_path = url.split(['?', '#']).next().unwrap_or(url);
    let url_path = url_path.splitn(4, '/').nth(3).unwrap_or("");
    let suffix = Path::new(url_path)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default();
    let digest = Sha256::digest(url.as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in &digest {
        let _ = std::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
    }
    let cached_file = cache_directory()?.join(format!("{hex}{suffix}"));
    if !cached_file.exists() {
        let response = reqwest::blocking::get(url)
            .and_then(reqwest::blocking::Response::error_for_status)
            .with_context(|| format!("cannot download {url}"))?;
        let bytes = response
            .bytes()
            .with_context(|| format!("cannot download {url}"))?;
        let partial = cached_file.with_extension("partial");
        std::fs::write(&partial, &bytes)?;
        std::fs::rename(&partial, &cached_file)?;
    }
    Ok(cached_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hf_paths_split_like_python() {
        assert_eq!(
            split_hf_path("kyutai/pocket-tts/languages/english/model.safetensors@abc").unwrap(),
            (
                "kyutai/pocket-tts",
                "languages/english/model.safetensors".to_string(),
                Some("abc")
            )
        );
        assert_eq!(
            split_hf_path("user/repo/config.yaml").unwrap(),
            ("user/repo", "config.yaml".to_string(), None)
        );
        assert!(split_hf_path("user/repo").is_err());
    }

    struct RecordingSink {
        events: Mutex<Vec<TtsDownloadProgress>>,
    }

    impl RecordingSink {
        fn new() -> Self {
            Self {
                events: Mutex::new(Vec::new()),
            }
        }
    }

    impl ProgressSink for RecordingSink {
        fn emit(&self, progress: TtsDownloadProgress) {
            self.events.lock().expect("lock events").push(progress);
        }
    }

    #[test]
    fn progress_bridge_throttles_and_emits_completion() {
        use hf_hub::progress::FileProgress;

        let sink = Arc::new(RecordingSink::new());
        let bridge = HfProgressBridge::with_sink(
            "model.safetensors".to_string(),
            Arc::clone(&sink) as Arc<dyn ProgressSink>,
        );

        // Zero-byte progress event is ignored
        bridge.on_progress(&ProgressEvent::Download(DownloadEvent::Progress {
            files: vec![FileProgress {
                filename: "model.safetensors".to_string(),
                bytes_completed: 0,
                total_bytes: 1000,
                status: FileStatus::InProgress,
            }],
        }));
        assert!(sink.events.lock().expect("lock").is_empty());

        // First non-zero progress emits immediately; immediate follow-up is throttled
        bridge.on_progress(&ProgressEvent::Download(DownloadEvent::Progress {
            files: vec![FileProgress {
                filename: "model.safetensors".to_string(),
                bytes_completed: 250,
                total_bytes: 1000,
                status: FileStatus::InProgress,
            }],
        }));
        bridge.on_progress(&ProgressEvent::Download(DownloadEvent::Progress {
            files: vec![FileProgress {
                filename: "model.safetensors".to_string(),
                bytes_completed: 500,
                total_bytes: 1000,
                status: FileStatus::InProgress,
            }],
        }));
        assert_eq!(sink.events.lock().expect("lock").len(), 1);
        assert_eq!(sink.events.lock().expect("lock")[0].percent, Some(25));
        assert!(!sink.events.lock().expect("lock")[0].done);

        // Complete event emits done=true and percent=100
        bridge.on_progress(&ProgressEvent::Download(DownloadEvent::Progress {
            files: vec![FileProgress {
                filename: "model.safetensors".to_string(),
                bytes_completed: 1000,
                total_bytes: 1000,
                status: FileStatus::Complete,
            }],
        }));
        let events = sink.events.lock().expect("lock");
        assert_eq!(events.len(), 2);
        assert!(events[1].done);
        assert_eq!(events[1].percent, Some(100));
    }

    #[test]
    fn bundled_asset_resolution_enforces_gguf_only_for_models() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let lang_dir = dir
            .path()
            .join("languages")
            .join("english_18m_refl_2026-10");
        std::fs::create_dir_all(&lang_dir).expect("mkdir");
        let st_path = lang_dir.join("model.safetensors");
        let q8_path = lang_dir.join("model.q8.gguf");
        let q4_path = lang_dir.join("model.q4.gguf");
        let rel = "languages/english_18m_refl_2026-10/model.safetensors";

        // Only model.safetensors present -> ignored (runtime is GGUF-only)
        std::fs::write(&st_path, b"st").expect("write st");
        assert_eq!(
            resolve_bundled_in_root_for_quant(dir.path(), rel, WeightQuant::Q80),
            None
        );
        assert_eq!(
            resolve_bundled_in_root_for_quant(dir.path(), rel, WeightQuant::Q40),
            None
        );

        // Both q8 and q4 GGUFs present -> each quant mode selects its matching file
        std::fs::write(&q8_path, b"q8").expect("write q8");
        std::fs::write(&q4_path, b"q4").expect("write q4");
        assert_eq!(
            resolve_bundled_in_root_for_quant(dir.path(), rel, WeightQuant::Q80),
            Some(q8_path)
        );
        assert_eq!(
            resolve_bundled_in_root_for_quant(dir.path(), rel, WeightQuant::Q40),
            Some(q4_path)
        );

        // Voice embeddings (.safetensors) are not rewritten
        assert_eq!(
            bundled_asset_candidates_for_quant(
                "languages/english_18m_refl_2026-10/embeddings/alba.safetensors",
                WeightQuant::Q40,
            ),
            vec!["languages/english_18m_refl_2026-10/embeddings/alba.safetensors".to_string()]
        );
    }

    #[test]
    fn release_gguf_asset_name_maps_supported_checkpoints() {
        assert_eq!(
            release_gguf_asset_name(
                "languages/english_18m_refl_2026-10/model.safetensors",
                WeightQuant::Q80,
            )
            .expect("q8 18m"),
            "pocket_tts-english_18m_refl_2026-10-q8.gguf"
        );
        assert_eq!(
            release_gguf_asset_name(
                "languages/english_18m_refl_2026-10/model.safetensors",
                WeightQuant::Q40,
            )
            .expect("q4 18m"),
            "pocket_tts-english_18m_refl_2026-10-q4.gguf"
        );
        assert_eq!(
            release_gguf_asset_name(
                "languages/english_2026-10/model.safetensors",
                WeightQuant::Q80,
            )
            .expect("q8 100m"),
            "pocket_tts-english_2026-10-q8.gguf"
        );
        assert_eq!(
            release_gguf_asset_name("languages/english_2026-10/model.q4.gguf", WeightQuant::Q40,)
                .expect("q4 100m"),
            "pocket_tts-english_2026-10-q4.gguf"
        );
        assert!(release_gguf_asset_name("embeddings/alba.safetensors", WeightQuant::Q80).is_err());
    }

    #[test]
    fn parse_release_gguf_entry_maps_and_rejects_traversal() {
        assert_eq!(
            parse_release_gguf_entry_rel_path("pocket_tts-english_18m_refl_2026-10-q8.gguf"),
            Some("languages/english_18m_refl_2026-10/model.q8.gguf".to_string())
        );
        assert_eq!(
            parse_release_gguf_entry_rel_path("pocket_tts-english_2026-10-q4.gguf"),
            Some("languages/english_2026-10/model.q4.gguf".to_string())
        );
        assert_eq!(parse_release_gguf_entry_rel_path("pocket_tts.zip"), None);
        assert_eq!(
            parse_release_gguf_entry_rel_path("pocket_tts-../evil-q8.gguf"),
            None
        );
    }

    #[test]
    fn extract_ggufs_from_bundle_zip_unpacks_valid_and_rejects_bad_magic() {
        use zip::CompressionMethod;
        use zip::write::SimpleFileOptions;

        let tmp = tempfile::TempDir::new().expect("tempdir");
        let bundle_zip = tmp.path().join("pocket_tts_bundle.zip");
        {
            let file = std::fs::File::create(&bundle_zip).expect("create bundle");
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer.start_file("pocket_tts.zip", opts).expect("start inner");
            writer.write_all(b"PK\x03\x04inner").expect("write inner");
            writer
                .start_file("pocket_tts-english_18m_refl_2026-10-q8.gguf", opts)
                .expect("start q8");
            writer.write_all(b"GGUF\x03\x00\x00\x00payload").expect("write q8");
            writer.finish().expect("finish bundle");
        }

        let out_root = tmp.path().join("pocket_tts");
        let count = extract_ggufs_from_bundle_zip(&bundle_zip, &out_root).expect("extract bundle");
        assert_eq!(count, 1);
        assert_eq!(
            std::fs::read(
                out_root
                    .join("languages")
                    .join("english_18m_refl_2026-10")
                    .join("model.q8.gguf")
            )
            .expect("read extracted"),
            b"GGUF\x03\x00\x00\x00payload"
        );

        let bad_zip = tmp.path().join("bad_bundle.zip");
        {
            let file = std::fs::File::create(&bad_zip).expect("create bad");
            let mut writer = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer
                .start_file("pocket_tts-english_2026-10-q4.gguf", opts)
                .expect("start bad gguf");
            writer.write_all(b"NOT_A_GGUF").expect("write bad");
            writer.finish().expect("finish bad");
        }
        assert!(extract_ggufs_from_bundle_zip(&bad_zip, &out_root).is_err());
    }
}
