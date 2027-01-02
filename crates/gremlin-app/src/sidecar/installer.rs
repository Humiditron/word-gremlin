/*
######################################################
||                                                  ||
||  File:       installer.rs                        ||
||  Abstract:   GGUF & llama.cpp installer.         ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! GGUF model and `llama.cpp` sidecar binary installer.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use crate::config::{resolve_data_dir, resolve_repo_root};
use crate::part_file::PartFileGuard;
use crate::sidecar::{SidecarError, SidecarSupervisor, validate_gguf_file};

const MAX_RELEASES_JSON_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProfile {
    pub num: u8,
    pub key: &'static str,
    pub label: &'static str,
    pub backend: &'static str,
    pub n_gpu_layers: u32,
    pub ctx_size: u32,
    pub filename: &'static str,
    pub size_hint: &'static str,
    pub url: &'static str,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelProfileStatus {
    pub key: String,
    pub label: String,
    pub backend: String,
    pub n_gpu_layers: u32,
    pub ctx_size: u32,
    pub filename: String,
    pub size_hint: String,
    pub downloaded: bool,
    pub active: bool,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CatalogModelProfile {
    key: String,
    label: String,
    n_gpu_layers: u32,
    ctx_size: u32,
    filename: String,
    size_hint: String,
    url: String,
    source: String,
}

#[derive(Debug, Deserialize)]
struct ModelCatalogFile {
    models: Vec<CatalogModelEntry>,
}

#[derive(Debug, Deserialize)]
struct CatalogModelEntry {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    label: Option<String>,
    filename: String,
    #[serde(default)]
    size_hint: Option<String>,
    #[serde(default)]
    ctx_size: Option<u32>,
    #[serde(default)]
    n_gpu_layers: Option<u32>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BackendPreset {
    pub name: &'static str,
    pub n_gpu_layers: u32,
    pub asset_prefix: &'static str,
    pub asset_contains: &'static str,
    pub asset_suffix: &'static str,
    pub cudart_asset: Option<&'static str>,
}

impl BackendPreset {
    /// Returns whether a GitHub release asset `name` matches this backend preset on the current OS.
    #[must_use]
    pub fn matches_asset(&self, name: &str) -> bool {
        if name.starts_with(self.asset_prefix)
            && name.contains(self.asset_contains)
            && name.ends_with(self.asset_suffix)
        {
            return true;
        }
        // Cross-platform fallback for non-Windows hosts
        #[cfg(target_os = "linux")]
        {
            if self.name == "vulkan" && name.contains("-bin-ubuntu-vulkan-x64") {
                return true;
            }
            if self.name == "cpu" && name.contains("-bin-ubuntu-x64") {
                return true;
            }
        }
        #[cfg(target_os = "macos")]
        {
            if (self.name == "vulkan" || self.name == "cpu") && name.contains("-bin-macos-arm64") {
                return true;
            }
        }
        false
    }
}

pub const BACKEND_PRESETS: &[BackendPreset] = &[
    BackendPreset {
        name: "vulkan",
        n_gpu_layers: 99,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-vulkan-",
        asset_suffix: "-x64.zip",
        cudart_asset: None,
    },
    BackendPreset {
        name: "cpu",
        n_gpu_layers: 0,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-cpu-",
        asset_suffix: "-x64.zip",
        cudart_asset: None,
    },
    BackendPreset {
        name: "cuda-12.4",
        n_gpu_layers: 99,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-cuda-12.4-",
        asset_suffix: "-x64.zip",
        cudart_asset: Some("cudart-llama-bin-win-cuda-12.4-x64.zip"),
    },
    BackendPreset {
        name: "cuda-13.5",
        n_gpu_layers: 99,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-cuda-13.5-",
        asset_suffix: "-x64.zip",
        cudart_asset: Some("cudart-llama-bin-win-cuda-13.5-x64.zip"),
    },
    BackendPreset {
        name: "rocm",
        n_gpu_layers: 99,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-rocm-",
        asset_suffix: "-x64.zip",
        cudart_asset: None,
    },
    BackendPreset {
        name: "sycl",
        n_gpu_layers: 99,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-sycl-",
        asset_suffix: "-x64.zip",
        cudart_asset: None,
    },
    BackendPreset {
        name: "openvino",
        n_gpu_layers: 99,
        asset_prefix: "llama-",
        asset_contains: "-bin-win-openvino-",
        asset_suffix: "-x64.zip",
        cudart_asset: None,
    },
];

#[derive(Debug, Clone, Serialize)]
pub struct ModelDownloadProgress {
    pub key: String,
    pub filename: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
    pub done: bool,
}

pub const MODEL_PROFILES: &[ModelProfile] = &[
    ModelProfile {
        num: 1,
        key: "Qwen3.5-4B-Q3_K_M.gguf",
        label: "Qwen3.5 4B (Q3_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "Qwen3.5-4B-Q3_K_M.gguf",
        size_hint: "~2.1 GB",
        url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/Qwen3.5-4B-Q3_K_M.gguf",
    },
    ModelProfile {
        num: 2,
        key: "gemma-4-E2B-it-Q4_K_M.gguf",
        label: "Gemma4 E2B IT (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "gemma-4-E2B-it-Q4_K_M.gguf",
        size_hint: "~2.9 GB",
        url: "https://huggingface.co/unsloth/gemma-4-E2B-it-GGUF/resolve/main/gemma-4-E2B-it-Q4_K_M.gguf",
    },
    ModelProfile {
        num: 3,
        key: "Phi-4-mini-instruct-Q4_K_M.gguf",
        label: "Phi-4 Mini Instruct (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "Phi-4-mini-instruct-Q4_K_M.gguf",
        size_hint: "~2.5 GB",
        url: "https://huggingface.co/unsloth/Phi-4-mini-instruct-GGUF/resolve/main/Phi-4-mini-instruct-Q4_K_M.gguf",
    },
    ModelProfile {
        num: 4,
        key: "Spark-X2.6-4B-Q4_K_M.gguf",
        label: "Spark-X2.6 4B (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "Spark-X2.6-4B-Q4_K_M.gguf",
        size_hint: "~3.5 GB",
        url: "https://huggingface.co/XHToken/Spark-X2.6-4B-GGUF/resolve/main/Spark-X2.6-4B-Q4_K_M.gguf",
    },
    ModelProfile {
        num: 5,
        key: "Qwen3.5-2B-Q4_K_M.gguf",
        label: "Qwen3.5 2B (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "Qwen3.5-2B-Q4_K_M.gguf",
        size_hint: "~1.2 GB",
        url: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/main/Qwen3.5-2B-Q4_K_M.gguf",
    },
    ModelProfile {
        num: 6,
        key: "LFM3-1.7B-QAD-Q4_0.gguf",
        label: "LFM3 1.7B QAD (Q4_0)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "LFM3-1.7B-QAD-Q4_0.gguf",
        size_hint: "~1.0 GB",
        url: "https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/resolve/main/LFM3-1.7B-QAD-Q4_0.gguf",
    },
    ModelProfile {
        num: 7,
        key: "Qwen3.5-0.8B-Q6_K.gguf",
        label: "Qwen3.5 0.8B (Q6_K)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 8192,
        filename: "Qwen3.5-0.8B-Q6_K.gguf",
        size_hint: "~0.6 GB",
        url: "https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/main/Qwen3.5-0.8B-Q6_K.gguf",
    },
];

const DEFAULT_MODELS_CATALOG_FILE: &str = "models.default.json";
const USER_MODELS_CATALOG_FILE: &str = "models.user.json";
const DEFAULT_CATALOG_CTX_SIZE: u32 = 8192;

fn has_unsafe_path_chars(value: &str) -> bool {
    value.is_empty() || value.contains('/') || value.contains('\\') || value.contains("..")
}

fn parse_catalog_file(
    path: &Path,
    source_label: &str,
) -> Result<Vec<CatalogModelProfile>, SidecarError> {
    let raw = fs::read_to_string(path).map_err(|source| SidecarError::Io {
        context: format!("Failed to read model catalog {}", path.display()),
        source,
    })?;
    let parsed: ModelCatalogFile = serde_json::from_str(&raw).map_err(|e| {
        SidecarError::Json(format!(
            "Invalid model catalog JSON {}: {e}",
            path.display()
        ))
    })?;
    let mut out = Vec::with_capacity(parsed.models.len());
    for entry in parsed.models {
        let filename = entry.filename.trim().to_string();
        let is_gguf = Path::new(&filename)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"));
        if has_unsafe_path_chars(&filename) || !is_gguf {
            return Err(SidecarError::InvalidInput(format!(
                "Invalid GGUF filename '{}' in {}",
                entry.filename,
                path.display()
            )));
        }
        let key = entry
            .key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&filename)
            .to_string();
        if has_unsafe_path_chars(&key) {
            return Err(SidecarError::InvalidInput(format!(
                "Invalid model key '{}' in {}",
                key,
                path.display()
            )));
        }
        let url = entry.url.unwrap_or_default().trim().to_string();
        if !url.is_empty() && !url.starts_with("https://") {
            return Err(SidecarError::InvalidInput(format!(
                "Model '{}' in {} must use an https:// URL (got '{}')",
                key,
                path.display(),
                url
            )));
        }
        let label = entry
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&filename)
            .to_string();
        let size_hint = entry
            .size_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("custom")
            .to_string();
        out.push(CatalogModelProfile {
            key,
            label,
            n_gpu_layers: entry.n_gpu_layers.unwrap_or(0),
            ctx_size: entry.ctx_size.unwrap_or(DEFAULT_CATALOG_CTX_SIZE),
            filename,
            size_hint,
            url,
            source: source_label.to_string(),
        });
    }
    Ok(out)
}

fn load_model_catalog_from_paths(
    default_path: &Path,
    user_path: &Path,
) -> Result<Vec<CatalogModelProfile>, SidecarError> {
    let mut catalog = if default_path.is_file() {
        parse_catalog_file(default_path, "baked_in")?
    } else {
        MODEL_PROFILES
            .iter()
            .map(|p| CatalogModelProfile {
                key: p.key.to_string(),
                label: p.label.to_string(),
                n_gpu_layers: p.n_gpu_layers,
                ctx_size: p.ctx_size,
                filename: p.filename.to_string(),
                size_hint: p.size_hint.to_string(),
                url: p.url.to_string(),
                source: "baked_in".to_string(),
            })
            .collect()
    };

    if user_path.is_file() {
        for user_entry in parse_catalog_file(user_path, "user_catalog")? {
            if let Some(existing) = catalog.iter_mut().find(|existing| {
                existing.key.eq_ignore_ascii_case(&user_entry.key)
                    || existing.filename.eq_ignore_ascii_case(&user_entry.filename)
            }) {
                *existing = user_entry;
            } else {
                catalog.push(user_entry);
            }
        }
    }

    Ok(catalog)
}

fn load_model_catalog() -> Result<Vec<CatalogModelProfile>, SidecarError> {
    let default_path = resolve_repo_root().join(DEFAULT_MODELS_CATALOG_FILE);
    let user_path = resolve_data_dir().join(USER_MODELS_CATALOG_FILE);
    load_model_catalog_from_paths(&default_path, &user_path)
}

pub fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<(), SidecarError> {
    let file = File::open(zip_path).map_err(|source| SidecarError::Io {
        context: format!("Failed to open archive {}", zip_path.display()),
        source,
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        SidecarError::Zip(format!("Invalid zip archive {}: {e}", zip_path.display()))
    })?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| SidecarError::Zip(format!("Failed reading zip entry {i}: {e}")))?;
        let Some(rel_path) = entry.enclosed_name() else {
            return Err(SidecarError::Zip(format!(
                "Unsafe path traversal entry '{}' in {}",
                entry.name(),
                zip_path.display()
            )));
        };
        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|source| SidecarError::Io {
                context: format!("Failed to create dir {}", out_path.display()),
                source,
            })?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|source| SidecarError::Io {
                    context: format!("Failed to create dir {}", parent.display()),
                    source,
                })?;
            }
            let mut out_file = File::create(&out_path).map_err(|source| SidecarError::Io {
                context: format!("Failed to create {}", out_path.display()),
                source,
            })?;
            std::io::copy(&mut entry, &mut out_file).map_err(|source| SidecarError::Io {
                context: format!("Failed extracting {}", out_path.display()),
                source,
            })?;
        }
    }
    Ok(())
}

fn find_llama_server_exe(dest_dir: &Path) -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "llama-server.exe"
    } else {
        "llama-server"
    };
    let direct = dest_dir.join(exe_name);
    if direct.is_file() {
        return Some(direct);
    }
    if let Ok(entries) = fs::read_dir(dest_dir) {
        for entry in entries.flatten() {
            let candidate = entry.path().join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn collect_disk_gguf_models(
    models_dir: &Path,
    catalog: &[CatalogModelProfile],
) -> Vec<(String, u64)> {
    let Ok(entries) = fs::read_dir(models_dir) else {
        return Vec::new();
    };
    let mut disk_entries: Vec<(String, u64)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let filename = name_os.to_string_lossy().to_string();
        let is_gguf = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("gguf"));
        if !is_gguf
            || catalog
                .iter()
                .any(|p| p.filename.eq_ignore_ascii_case(&filename))
        {
            continue;
        }
        if validate_gguf_file(&path).is_ok() {
            let size_bytes = fs::metadata(&path).map_or(0, |m| m.len());
            disk_entries.push((filename, size_bytes));
        }
    }
    disk_entries.sort_by_key(|a| a.0.to_ascii_lowercase());
    disk_entries
}

fn format_model_size_hint(size_bytes: u64) -> String {
    if size_bytes >= 1_073_741_824 {
        format!("{:.1} GB", size_bytes as f64 / 1_073_741_824.0)
    } else {
        format!("{} MB", (size_bytes / (1024 * 1024)).max(1))
    }
}

fn find_release_asset(
    assets: &[Value],
    matcher: impl Fn(&str) -> bool,
) -> Option<(String, String)> {
    assets.iter().find_map(|a| {
        let name = a.get("name").and_then(Value::as_str)?;
        let url = a.get("browser_download_url").and_then(Value::as_str)?;
        matcher(name).then(|| (name.to_string(), url.to_string()))
    })
}

fn select_backend_release(
    releases_json: &[Value],
    preset: &BackendPreset,
) -> Result<(String, Vec<(String, String)>), SidecarError> {
    let mut checked_tags: Vec<String> = Vec::new();
    for rel in releases_json {
        if rel.get("draft").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let tag = rel
            .get("tag_name")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string();
        checked_tags.push(tag.clone());
        let Some(assets) = rel.get("assets").and_then(Value::as_array) else {
            continue;
        };
        let Some(main_asset) = find_release_asset(assets, |n| preset.matches_asset(n)) else {
            continue;
        };
        let mut downloads = vec![main_asset];
        let cudart_needed = cfg!(windows).then_some(preset.cudart_asset).flatten();
        if let Some(cudart_name) = cudart_needed {
            let Some(cudart) = find_release_asset(assets, |n| n == cudart_name) else {
                continue;
            };
            downloads.push(cudart);
        }
        return Ok((tag, downloads));
    }
    Err(SidecarError::NotFound(format!(
        "No matching asset found for backend '{}' in recent llama.cpp releases ({})",
        preset.name,
        checked_tags.join(", ")
    )))
}

#[expect(
    clippy::too_many_arguments,
    reason = "Download progress helper updates debounce timer and emits Tauri progress payload"
)]
fn emit_backend_progress_if_due(
    app: &AppHandle,
    preset_name: &str,
    asset_name: &str,
    downloaded: u64,
    total_bytes: Option<u64>,
    last_emit: &mut Instant,
) {
    if last_emit.elapsed() < Duration::from_millis(250) {
        return;
    }
    *last_emit = Instant::now();
    let percent = total_bytes
        .filter(|&t| t > 0)
        .map(|t| ((downloaded.saturating_mul(100)) / t).min(99) as u8);
    let _ = app.emit(
        "gremlin://model-download-progress",
        ModelDownloadProgress {
            key: preset_name.to_string(),
            filename: asset_name.to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            percent,
            done: false,
        },
    );
}

impl SidecarSupervisor {
    /// Lists all curated local GGUF model profiles along with download and active status.
    ///
    /// # Errors
    ///
    /// Returns an error if reading the sidecar configuration fails.
    pub fn list_model_profiles(&self) -> Result<Vec<ModelProfileStatus>, SidecarError> {
        let cfg = self.config_snapshot()?;
        let catalog = load_model_catalog()?;
        let models_dir = cfg.llm.resolved_models_dir();
        let active_backend = cfg.llm.active_backend.clone();
        let mut list: Vec<ModelProfileStatus> = catalog
            .iter()
            .map(|p| {
                let path = models_dir.join(&p.filename);
                let downloaded = validate_gguf_file(&path).is_ok();
                let active = cfg.llm.model_filename == p.filename;
                ModelProfileStatus {
                    key: p.key.clone(),
                    label: p.label.clone(),
                    backend: active_backend.clone(),
                    n_gpu_layers: p.n_gpu_layers,
                    ctx_size: p.ctx_size,
                    filename: p.filename.clone(),
                    size_hint: p.size_hint.clone(),
                    downloaded,
                    active,
                    source: p.source.clone(),
                }
            })
            .collect();

        if models_dir.is_dir() {
            for (filename, size_bytes) in collect_disk_gguf_models(&models_dir, &catalog) {
                let size_hint = format_model_size_hint(size_bytes);
                let active = cfg.llm.model_filename == filename;
                list.push(ModelProfileStatus {
                    key: filename.clone(),
                    label: filename.clone(),
                    backend: active_backend.clone(),
                    n_gpu_layers: 0,
                    ctx_size: cfg.llm.ctx_size,
                    filename,
                    size_hint,
                    downloaded: true,
                    active,
                    source: "disk".to_string(),
                });
            }
        }

        let configured = cfg.llm.model_filename.trim();
        if !configured.is_empty() && !list.iter().any(|m| m.filename == configured) {
            list.push(ModelProfileStatus {
                key: configured.to_string(),
                label: configured.to_string(),
                backend: active_backend,
                n_gpu_layers: 0,
                ctx_size: cfg.llm.ctx_size,
                filename: configured.to_string(),
                size_hint: "config".to_string(),
                downloaded: false,
                active: true,
                source: "config".to_string(),
            });
        }

        Ok(list)
    }

    /// Downloads (if missing) and verifies a curated GGUF model profile, emitting progress events to `app`.
    ///
    /// # Errors
    ///
    /// Returns an error if `model_key` contains invalid path characters or is unknown, creating the models directory fails,
    /// the HTTP download or stream fails, or GGUF header verification fails.
    pub async fn download_model_profile(
        &self,
        model_key: &str,
        app: &AppHandle,
    ) -> Result<String, SidecarError> {
        let clean_key = model_key.trim();
        if has_unsafe_path_chars(clean_key) {
            return Err(SidecarError::InvalidInput(format!(
                "Invalid model identifier '{model_key}'"
            )));
        }

        let cfg = self.config_snapshot()?;
        let catalog = load_model_catalog()?;
        let models_dir = cfg.llm.resolved_models_dir();
        let profile_opt = catalog
            .iter()
            .find(|p| p.key == clean_key || p.filename == clean_key);

        let Some(profile) = profile_opt else {
            let disk_path = models_dir.join(clean_key);
            let check_path = disk_path.clone();
            let valid = tokio::task::spawn_blocking(move || validate_gguf_file(&check_path))
                .await
                .map_err(|err| {
                    SidecarError::Process(format!("GGUF validation task failed: {err}"))
                })?;
            if valid.is_ok() {
                let bytes = tokio::fs::metadata(&disk_path).await.map_or(0, |m| m.len());
                emit_model_download_done(app, clean_key, clean_key, bytes, None);
                return Ok(clean_key.to_string());
            }
            return Err(SidecarError::NotFound(format!(
                "Model '{clean_key}' is not in models.default.json / models.user.json and was not found in {}",
                models_dir.display()
            )));
        };

        tokio::fs::create_dir_all(&models_dir)
            .await
            .map_err(|source| SidecarError::Io {
                context: format!("Failed to create models dir {}", models_dir.display()),
                source,
            })?;

        let dest = models_dir.join(&profile.filename);
        let dest_check = dest.clone();
        let already_valid =
            tokio::task::spawn_blocking(move || validate_gguf_file(&dest_check).is_ok())
                .await
                .unwrap_or(false);
        if already_valid {
            let bytes = tokio::fs::metadata(&dest).await.map_or(0, |m| m.len());
            emit_model_download_done(app, &profile.key, &profile.filename, bytes, None);
            return Ok(profile.filename.clone());
        }

        if profile.url.is_empty() {
            return Err(SidecarError::NotFound(format!(
                "Model '{}' has no download URL and was not found in {}",
                profile.filename,
                models_dir.display()
            )));
        }

        let part = dest.with_extension("gguf.part");
        let mut part_guard = PartFileGuard::new(part.clone());
        let (downloaded, total_bytes) = stream_gguf_to_part(profile, &part, app).await?;
        verify_and_finalize_gguf(&part, &dest).await?;
        part_guard.defuse();

        emit_model_download_done(
            app,
            &profile.key,
            &profile.filename,
            downloaded,
            total_bytes,
        );
        Ok(profile.filename.clone())
    }

    async fn download_and_extract_backend_asset(
        api_client: &reqwest::Client,
        app: &AppHandle,
        preset_name: &str,
        dest_dir: &Path,
        asset: (&str, &str),
    ) -> Result<(), SidecarError> {
        let (asset_name, asset_url) = asset;
        let part = dest_dir.join(format!("{asset_name}.part"));
        let _part_guard = PartFileGuard::new(part.clone());
        let mut resp = api_client
            .get(asset_url)
            .header("User-Agent", "word-gremlin/0.1")
            .send()
            .await
            .map_err(|e| SidecarError::Http(format!("Failed to download {asset_name}: {e}")))?;
        if !resp.status().is_success() {
            return Err(SidecarError::Http(format!(
                "Backend download failed with HTTP {} for {asset_url}",
                resp.status()
            )));
        }
        let total_bytes = resp.content_length();
        let mut out = tokio::fs::File::create(&part)
            .await
            .map_err(|source| SidecarError::Io {
                context: format!("Failed to create {}", part.display()),
                source,
            })?;
        let mut downloaded: u64 = 0;
        let mut last_emit = Instant::now();
        while let Some(chunk) = resp.chunk().await.map_err(|e| {
            SidecarError::Http(format!("Stream error downloading {asset_name}: {e}"))
        })? {
            out.write_all(&chunk)
                .await
                .map_err(|source| SidecarError::Io {
                    context: format!("Disk write error on {}", part.display()),
                    source,
                })?;
            downloaded += chunk.len() as u64;
            emit_backend_progress_if_due(
                app,
                preset_name,
                asset_name,
                downloaded,
                total_bytes,
                &mut last_emit,
            );
        }
        out.flush().await.map_err(|source| SidecarError::Io {
            context: format!("Failed to flush {}", part.display()),
            source,
        })?;
        drop(out);

        if !Path::new(asset_name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            return Err(SidecarError::Zip(format!(
                "Unsupported archive format for {asset_name} (expected .zip)"
            )));
        }
        let zip_part = part.clone();
        let zip_dest = dest_dir.to_path_buf();
        tokio::task::spawn_blocking(move || extract_zip_safely(&zip_part, &zip_dest))
            .await
            .map_err(|e| SidecarError::Zip(format!("ZIP extraction task failed: {e}")))??;
        let _ = tokio::fs::remove_file(&part).await;
        Ok(())
    }

    /// Downloads and extracts a `llama.cpp` release archive for `backend_name` and returns `(server_exe, n_gpu_layers, tag)`.
    ///
    /// # Errors
    ///
    async fn fetch_llama_releases(
        api_client: &reqwest::Client,
    ) -> Result<Vec<Value>, SidecarError> {
        let mut req = api_client
            .get("https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15")
            .timeout(Duration::from_secs(30))
            .header(
                "User-Agent",
                concat!("word-gremlin/", env!("CARGO_PKG_VERSION")),
            )
            .header("Accept", "application/vnd.github+json");
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                req = req.bearer_auth(trimmed);
            }
        }

        let mut release_resp = req
            .send()
            .await
            .map_err(|e| SidecarError::Http(format!("Failed to query llama.cpp releases: {e}")))?;
        if !release_resp.status().is_success() {
            return Err(SidecarError::Http(format!(
                "GitHub releases API returned HTTP {}",
                release_resp.status()
            )));
        }

        let mut release_bytes = Vec::new();
        while let Some(chunk) = release_resp
            .chunk()
            .await
            .map_err(|e| SidecarError::Http(format!("Failed reading GitHub releases body: {e}")))?
        {
            if release_bytes.len().saturating_add(chunk.len()) > MAX_RELEASES_JSON_BYTES {
                return Err(SidecarError::Http(format!(
                    "GitHub releases response exceeded {MAX_RELEASES_JSON_BYTES} bytes"
                )));
            }
            release_bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&release_bytes)
            .map_err(|e| SidecarError::Json(format!("Failed to parse GitHub releases JSON: {e}")))
    }

    /// Returns an error if `backend_name` is unknown, querying GitHub releases or downloading the archive fails,
    /// ZIP extraction fails, or `llama-server` is missing from the extracted archive.
    pub async fn install_llama_backend(
        &self,
        backend_name: &str,
        app: &AppHandle,
    ) -> Result<(String, u32, String), SidecarError> {
        let clean_name = backend_name.trim();
        let preset = BACKEND_PRESETS
            .iter()
            .find(|p| p.name == clean_name)
            .ok_or_else(|| {
                SidecarError::InvalidInput(format!("Unknown installable backend '{backend_name}'"))
            })?;

        let api_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| SidecarError::Http(format!("Failed to create HTTP client: {e}")))?;

        let releases_json = Self::fetch_llama_releases(&api_client).await?;
        let (tag_name, downloads) = select_backend_release(&releases_json, preset)?;

        let dest_dir = resolve_data_dir().join("backends").join(preset.name);
        tokio::fs::create_dir_all(&dest_dir)
            .await
            .map_err(|source| SidecarError::Io {
                context: format!("Failed to create backend dir {}", dest_dir.display()),
                source,
            })?;

        for (asset_name, asset_url) in downloads {
            Self::download_and_extract_backend_asset(
                &api_client,
                app,
                preset.name,
                &dest_dir,
                (&asset_name, &asset_url),
            )
            .await?;
        }

        let server_exe = find_llama_server_exe(&dest_dir).ok_or_else(|| {
            SidecarError::NotFound(format!(
                "Extracted backend '{}' into {} but llama-server was not found",
                preset.name,
                dest_dir.display()
            ))
        })?;

        let repo_root = resolve_repo_root();
        let server_exe_str = match server_exe.strip_prefix(&repo_root) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => server_exe.to_string_lossy().to_string(),
        };

        emit_model_download_done(
            app,
            preset.name,
            &format!("{} ({})", preset.name, tag_name),
            0,
            None,
        );
        Ok((server_exe_str, preset.n_gpu_layers, tag_name))
    }
}

fn emit_model_download_done(
    app: &AppHandle,
    key: &str,
    filename: &str,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
) {
    let _ = app.emit(
        "gremlin://model-download-progress",
        ModelDownloadProgress {
            key: key.to_string(),
            filename: filename.to_string(),
            downloaded_bytes,
            total_bytes,
            percent: Some(100),
            done: true,
        },
    );
}

async fn stream_gguf_to_part(
    profile: &CatalogModelProfile,
    part: &Path,
    app: &AppHandle,
) -> Result<(u64, Option<u64>), SidecarError> {
    let dl_client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| SidecarError::Http(format!("Failed to create download client: {e}")))?;
    let mut resp = dl_client
        .get(&profile.url)
        .header("User-Agent", "word-gremlin/0.1")
        .send()
        .await
        .map_err(|e| SidecarError::Http(format!("Failed to download {}: {e}", profile.filename)))?;

    if !resp.status().is_success() {
        return Err(SidecarError::Http(format!(
            "Model download failed with HTTP {} for {}",
            resp.status(),
            profile.url
        )));
    }

    let total_bytes = resp.content_length();
    let mut out = tokio::fs::File::create(part)
        .await
        .map_err(|source| SidecarError::Io {
            context: format!("Failed to create {}", part.display()),
            source,
        })?;
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();

    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        SidecarError::Http(format!(
            "Stream error downloading {}: {e}",
            profile.filename
        ))
    })? {
        out.write_all(&chunk)
            .await
            .map_err(|source| SidecarError::Io {
                context: format!("Disk write error on {}", part.display()),
                source,
            })?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(250) {
            last_emit = Instant::now();
            let percent = total_bytes
                .filter(|&t| t > 0)
                .map(|t| ((downloaded.saturating_mul(100)) / t).min(99) as u8);
            let _ = app.emit(
                "gremlin://model-download-progress",
                ModelDownloadProgress {
                    key: profile.key.clone(),
                    filename: profile.filename.clone(),
                    downloaded_bytes: downloaded,
                    total_bytes,
                    percent,
                    done: false,
                },
            );
        }
    }
    out.flush().await.map_err(|source| SidecarError::Io {
        context: format!("Failed to flush {}", part.display()),
        source,
    })?;
    Ok((downloaded, total_bytes))
}

async fn verify_and_finalize_gguf(part: &Path, dest: &Path) -> Result<(), SidecarError> {
    let part_verify = part.to_path_buf();
    let verify_res = tokio::task::spawn_blocking(move || validate_gguf_file(&part_verify))
        .await
        .map_err(|e| SidecarError::InvalidInput(format!("GGUF verification task failed: {e}")))?;
    if let Err(e) = verify_res {
        return Err(SidecarError::InvalidInput(format!(
            "Downloaded file failed GGUF verification: {e}"
        )));
    }
    tokio::fs::rename(part, dest)
        .await
        .map_err(|source| SidecarError::Io {
            context: format!(
                "Failed to finalize model {} -> {}",
                part.display(),
                dest.display()
            ),
            source,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = fs::File::create(path).expect("create zip");
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, opts).expect("start_file");
            zip.write_all(data).expect("write_all");
        }
        zip.finish().expect("finish zip");
    }

    #[test]
    fn backend_presets_non_empty_and_extract_zip_safely_works() {
        assert!(!BACKEND_PRESETS.is_empty());

        let dir = TempDir::new().expect("tempdir");
        let zip_path = dir.path().join("ok.zip");
        let out_dir = dir.path().join("out");
        write_zip(&zip_path, &[("bin/hello.txt", b"world")]);

        extract_zip_safely(&zip_path, &out_dir).expect("safe zip should extract");
        assert_eq!(
            fs::read_to_string(out_dir.join("bin/hello.txt")).expect("read extracted"),
            "world"
        );
    }

    #[test]
    fn extract_zip_safely_rejects_traversal_and_corrupt_archive() {
        let dir = TempDir::new().expect("tempdir");
        let bad_zip = dir.path().join("traversal.zip");
        let out_dir = dir.path().join("out");
        write_zip(&bad_zip, &[("../evil.txt", b"nope")]);
        assert!(matches!(
            extract_zip_safely(&bad_zip, &out_dir),
            Err(SidecarError::Zip(_))
        ));

        let corrupt = dir.path().join("corrupt.zip");
        fs::write(&corrupt, b"not a zip archive").expect("write corrupt");
        assert!(matches!(
            extract_zip_safely(&corrupt, &out_dir),
            Err(SidecarError::Zip(_))
        ));
    }

    #[test]
    fn part_file_guard_deletes_part_file_on_drop() {
        let dir = TempDir::new().expect("tempdir");
        let part = dir.path().join("model.gguf.part");
        fs::write(&part, b"partial-download").expect("write part");

        {
            let _guard = PartFileGuard::new(part.clone());
            assert!(part.is_file());
        }

        assert!(
            !part.exists(),
            "dropping armed PartFileGuard should delete .part file"
        );
    }

    #[test]
    fn part_file_guard_preserves_part_file_when_defused() {
        let dir = TempDir::new().expect("tempdir");
        let part = dir.path().join("model.gguf.part");
        fs::write(&part, b"completed-download").expect("write part");

        {
            let mut guard = PartFileGuard::new(part.clone());
            guard.defuse();
        }

        assert!(
            part.is_file(),
            "dropping defused PartFileGuard should preserve .part file"
        );
    }

    #[test]
    fn model_profiles_includes_phi4_and_spark_x26() {
        let phi4 = MODEL_PROFILES
            .iter()
            .find(|p| p.filename == "Phi-4-mini-instruct-Q4_K_M.gguf")
            .expect("Phi-4-mini-instruct-Q4_K_M.gguf should be in MODEL_PROFILES");
        assert_eq!(
            phi4.url,
            "https://huggingface.co/unsloth/Phi-4-mini-instruct-GGUF/resolve/main/Phi-4-mini-instruct-Q4_K_M.gguf"
        );
        let spark = MODEL_PROFILES
            .iter()
            .find(|p| p.filename == "Spark-X2.6-4B-Q4_K_M.gguf")
            .expect("Spark-X2.6-4B-Q4_K_M.gguf should be in MODEL_PROFILES");
        assert_eq!(
            spark.url,
            "https://huggingface.co/XHToken/Spark-X2.6-4B-GGUF/resolve/main/Spark-X2.6-4B-Q4_K_M.gguf"
        );
    }

    #[test]
    fn load_model_catalog_merges_default_and_user_overrides() {
        let dir = TempDir::new().expect("tempdir");
        let default_path = dir.path().join("models.default.json");
        let user_path = dir.path().join("models.user.json");
        let base_url = MODEL_PROFILES[0].url;
        let ext_url = MODEL_PROFILES[1].url;
        let default_json = serde_json::json!({
            "models": [
                {
                    "filename": "Base-1B.gguf",
                    "label": "Base 1B",
                    "size_hint": "~0.8 GB",
                    "url": base_url
                }
            ]
        });
        let user_json = serde_json::json!({
            "models": [
                {
                    "filename": "Base-1B.gguf",
                    "label": "Base 1B Custom",
                    "url": base_url
                },
                {
                    "filename": "External-7B-Q4_K_M.gguf",
                    "label": "External 7B (Q4_K_M)",
                    "size_hint": "~4.4 GB",
                    "url": ext_url
                }
            ]
        });
        fs::write(&default_path, default_json.to_string()).expect("write default catalog");
        fs::write(&user_path, user_json.to_string()).expect("write user catalog");

        let merged =
            load_model_catalog_from_paths(&default_path, &user_path).expect("merge catalog");
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].label, "Base 1B Custom");
        assert_eq!(merged[0].source, "user_catalog");
        assert_eq!(merged[1].filename, "External-7B-Q4_K_M.gguf");
        assert_eq!(merged[1].ctx_size, DEFAULT_CATALOG_CTX_SIZE);
        assert_eq!(merged[1].source, "user_catalog");
    }

    #[test]
    fn load_model_catalog_rejects_unsafe_entries_and_bad_json() {
        let dir = TempDir::new().expect("tempdir");
        let missing_default = dir.path().join("missing.json");
        let bad_filename = dir.path().join("bad_name.json");
        fs::write(
            &bad_filename,
            r#"{"models": [{"filename": "../evil.gguf"}]}"#,
        )
        .expect("write bad_name");
        assert!(matches!(
            load_model_catalog_from_paths(&missing_default, &bad_filename),
            Err(SidecarError::InvalidInput(_))
        ));

        let insecure_url = MODEL_PROFILES[0].url.replacen("https://", "http://", 1);
        let bad_url = dir.path().join("bad_url.json");
        let bad_url_json = serde_json::json!({
            "models": [{"filename": "ok.gguf", "url": insecure_url}]
        });
        fs::write(&bad_url, bad_url_json.to_string()).expect("write bad_url");
        assert!(matches!(
            load_model_catalog_from_paths(&missing_default, &bad_url),
            Err(SidecarError::InvalidInput(_))
        ));

        let bad_json = dir.path().join("bad.json");
        fs::write(&bad_json, "{not valid json").expect("write bad json");
        assert!(matches!(
            load_model_catalog_from_paths(&missing_default, &bad_json),
            Err(SidecarError::Json(_))
        ));
    }
}
