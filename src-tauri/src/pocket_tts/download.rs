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

use crate::config::resolve_data_dir;
use anyhow::{bail, Context, Result};
use hf_hub::progress::{DownloadEvent, FileStatus, ProgressEvent, ProgressHandler};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, serde::Serialize)]
pub struct TtsDownloadProgress {
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub done: bool,
}

type ProgressListener = Arc<dyn Fn(TtsDownloadProgress) + Send + Sync>;
static PROGRESS_LISTENER: OnceLock<ProgressListener> = OnceLock::new();

pub fn set_progress_listener(f: impl Fn(TtsDownloadProgress) + Send + Sync + 'static) {
    let _ = PROGRESS_LISTENER.set(Arc::new(f));
}

fn emit_progress(prog: TtsDownloadProgress) {
    if let Some(listener) = PROGRESS_LISTENER.get() {
        listener(prog);
    }
}

struct HfProgressBridge {
    filename: String,
    last_emit: Mutex<Instant>,
    seen_bytes: AtomicBool,
}

impl HfProgressBridge {
    fn new(filename: String) -> Self {
        Self {
            filename,
            last_emit: Mutex::new(Instant::now() - Duration::from_secs(1)),
            seen_bytes: AtomicBool::new(false),
        }
    }
}

impl ProgressHandler for HfProgressBridge {
    fn on_progress(&self, event: &ProgressEvent) {
        let ProgressEvent::Download(dl) = event else {
            return;
        };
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
                if f.status == FileStatus::Complete {
                    if self.seen_bytes.load(Ordering::Relaxed) || f.total_bytes > 0 {
                        let total = (f.total_bytes > 0).then_some(f.total_bytes);
                        emit_progress(TtsDownloadProgress {
                            filename: self.filename.clone(),
                            downloaded_bytes: f.bytes_completed.max(f.total_bytes),
                            total_bytes: total,
                            percent: total.map(|_| 100),
                            done: true,
                        });
                    }
                    return;
                }
                if f.bytes_completed == 0 {
                    return;
                }
                self.seen_bytes.store(true, Ordering::Relaxed);
                let mut last = self.last_emit.lock().unwrap_or_else(|e| e.into_inner());
                if last.elapsed() < Duration::from_millis(80) {
                    return;
                }
                *last = Instant::now();
                let total = (f.total_bytes > 0).then_some(f.total_bytes);
                let percent = total.map(|t| ((f.bytes_completed * 100) / t).min(100) as u8);
                emit_progress(TtsDownloadProgress {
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
                let mut last = self.last_emit.lock().unwrap_or_else(|e| e.into_inner());
                if last.elapsed() < Duration::from_millis(80) {
                    return;
                }
                *last = Instant::now();
                let total = (*total_bytes > 0).then_some(*total_bytes);
                let percent = total.map(|t| ((*bytes_completed * 100) / t).min(100) as u8);
                emit_progress(TtsDownloadProgress {
                    filename: self.filename.clone(),
                    downloaded_bytes: *bytes_completed,
                    total_bytes: total,
                    percent,
                    done: false,
                });
            }
            DownloadEvent::Complete if self.seen_bytes.load(Ordering::Relaxed) => {
                emit_progress(TtsDownloadProgress {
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

pub fn download_if_necessary(file_path: &str) -> Result<PathBuf> {
    if file_path.starts_with("http://") || file_path.starts_with("https://") {
        download_url(file_path)
    } else if let Some(rest) = file_path.strip_prefix("hf://") {
        let (repo_id, filename, revision) = split_hf_path(rest)?;
        let bundled = resolve_data_dir().join("pocket_tts").join(&filename);
        if bundled.is_file() {
            return Ok(bundled);
        }
        download_hf(repo_id, &filename, revision)
            .with_context(|| format!("cannot download {file_path}"))
    } else {
        Ok(PathBuf::from(file_path))
    }
}

/// `owner/name/path/in/repo[@revision]` into its parts.
fn split_hf_path(path: &str) -> Result<(&str, String, Option<&str>)> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 3 {
        bail!("`hf://{path}` should look like hf://<owner>/<repo>/<file>[@revision]")
    }
    let repo_end = parts[0].len() + 1 + parts[1].len();
    let repo_id = &path[..repo_end];
    let filename = &path[repo_end + 1..];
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
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let cached_file = cache_directory()?.join(format!("{hex}{suffix}"));
    if !cached_file.exists() {
        let response = reqwest::blocking::get(url)
            .and_then(|r| r.error_for_status())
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
}
