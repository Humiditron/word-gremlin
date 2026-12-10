use crate::config::{resolve_data_dir, resolve_repo_root, AppConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};

const GGUF_MAGIC: &[u8; 4] = b"GGUF";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarPreflight {
    pub server_exe: PathBuf,
    pub n_gpu_layers: u32,
    pub model_path: PathBuf,
    pub mcp_config_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidecarStatus {
    pub running: bool,
    pub healthy: bool,
    pub model_name: String,
    pub endpoint: String,
    pub idle_seconds: Option<u64>,
    pub preflight_ok: bool,
    pub preflight_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub timestamp_ms: u128,
    pub source: String,
    pub tool_name: String,
    pub arguments: Value,
    pub elapsed_ms: u128,
    pub ok: bool,
    pub output_preview: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteModelInfo {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatReply {
    pub content: String,
    pub used_mcp_tools: bool,
    pub tool_calls: Vec<ToolCallRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
}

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
    pub fn matches_asset(&self, name: &str) -> bool {
        name.starts_with(self.asset_prefix)
            && name.contains(self.asset_contains)
            && name.ends_with(self.asset_suffix)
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
        key: "gemma-4-E2B-it-Q4_K_M.gguf",
        label: "Gemma 4 E2B IT (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 4096,
        filename: "gemma-4-E2B-it-Q4_K_M.gguf",
        size_hint: "~2.9 GB",
        url: "https://huggingface.co/unsloth/gemma-4-E2B-it-GGUF/resolve/main/gemma-4-E2B-it-Q4_K_M.gguf",
    },
    ModelProfile {
        num: 2,
        key: "granite-4.2-3b-Q4_K_M.gguf",
        label: "Granite 4.2 3B (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 4096,
        filename: "granite-4.2-3b-Q4_K_M.gguf",
        size_hint: "~2.1 GB",
        url: "https://huggingface.co/ibm-granite/granite-4.2-3b-GGUF/resolve/main/granite-4.2-3b-Q4_K_M.gguf",
    },
    ModelProfile {
        num: 3,
        key: "LFM3-1.7B-QAD-Q4_0.gguf",
        label: "LFM3 1.7B QAD (Q4_0)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 4096,
        filename: "LFM3-1.7B-QAD-Q4_0.gguf",
        size_hint: "~1.0 GB",
        url: "https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/resolve/main/LFM3-1.7B-QAD-Q4_0.gguf",
    },
    ModelProfile {
        num: 4,
        key: "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
        label: "Qwen2.5 1.5B Instruct (Q4_K_M)",
        backend: "",
        n_gpu_layers: 0,
        ctx_size: 2048,
        filename: "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
        size_hint: "~1.0 GB",
        url: "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
    },
];

fn extract_zip_safely(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let file = File::open(zip_path)
        .map_err(|e| format!("Failed to open archive {}: {e}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Invalid zip archive {}: {e}", zip_path.display()))?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Failed reading zip entry {i}: {e}"))?;
        let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
            return Err(format!(
                "Unsafe path traversal entry '{}' in {}",
                entry.name(),
                zip_path.display()
            ));
        };
        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Failed to create dir {}: {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create dir {}: {e}", parent.display()))?;
            }
            let mut out_file = File::create(&out_path)
                .map_err(|e| format!("Failed to create {}: {e}", out_path.display()))?;
            std::io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("Failed extracting {}: {e}", out_path.display()))?;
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
            let sub = entry.path();
            if sub.is_dir() {
                let candidate = sub.join(exe_name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn log_tool_call(record: &ToolCallRecord) {
    eprintln!(
        "[MCP TOOL CALL] source={} tool={} ok={} elapsed={}ms args={} -> {}",
        record.source,
        record.tool_name,
        record.ok,
        record.elapsed_ms,
        record.arguments,
        record.output_preview
    );
    let log_path = resolve_data_dir().join("mcp_tool_calls.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&log_path) {
        if let Ok(line) = serde_json::to_string(record) {
            let _ = writeln!(f, "{line}");
        }
    }
}

fn truncate_logically(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let byte_limit = trimmed
        .char_indices()
        .nth(max_chars)
        .map(|(idx, _)| idx)
        .unwrap_or(trimmed.len());
    let prefix = &trimmed[..byte_limit];

    let mut last_sentence_end = None;
    let bytes = prefix.as_bytes();
    for (i, ch) in prefix.char_indices() {
        if matches!(ch, '.' | '!' | '?') {
            let next_idx = i + ch.len_utf8();
            if next_idx == prefix.len()
                || bytes
                    .get(next_idx)
                    .map(|b| b.is_ascii_whitespace())
                    .unwrap_or(false)
            {
                last_sentence_end = Some(next_idx);
            }
        }
    }

    if let Some(end_idx) = last_sentence_end {
        if end_idx >= (prefix.len() * 2) / 5 {
            return prefix[..end_idx].trim_end().to_string();
        }
    }

    if let Some(ws_idx) = prefix.rfind(char::is_whitespace) {
        let head = prefix[..ws_idx].trim_end();
        if !head.is_empty() {
            return format!("{head}…");
        }
    }
    format!("{prefix}…")
}

fn make_tool_record(
    source: &str,
    tool_name: &str,
    arguments: &Value,
    elapsed_ms: u128,
    res: &Result<String, String>,
) -> ToolCallRecord {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let (ok, raw_preview) = match res {
        Ok(out) => (true, out.clone()),
        Err(err) => (false, err.clone()),
    };
    let single_line: String = raw_preview
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let output_preview = truncate_logically(&single_line, 180);
    ToolCallRecord {
        timestamp_ms,
        source: source.to_string(),
        tool_name: tool_name.to_string(),
        arguments: arguments.clone(),
        elapsed_ms,
        ok,
        output_preview,
    }
}

/// Validate that a file exists, is at least 1 MB, and begins with GGUF magic bytes.
pub fn validate_gguf_file(path: &Path) -> Result<(), String> {
    let meta = fs::metadata(path)
        .map_err(|e| format!("Model file {} not accessible: {e}", path.display()))?;
    if meta.len() < 1_000_000 {
        return Err(format!(
            "Model file {} is too small ({} bytes) to be a valid GGUF",
            path.display(),
            meta.len()
        ));
    }
    let mut f = File::open(path)
        .map_err(|e| format!("Failed to open model {}: {e}", path.display()))?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)
        .map_err(|e| format!("Failed to read GGUF header from {}: {e}", path.display()))?;
    if &magic != GGUF_MAGIC {
        return Err(format!(
            "Invalid GGUF magic bytes in {}: expected GGUF",
            path.display()
        ));
    }
    Ok(())
}

/// Resolve `server_exe`, `n_gpu_layers`, and `models_dir` strictly from `AppConfig.llm` (or env override).
pub fn resolve_server_from_app_config(cfg: &AppConfig) -> Result<(PathBuf, u32, PathBuf), String> {
    let (server_exe, n_gpu_layers) = cfg.llm.resolved_server_exe()?;
    if !server_exe.is_file() {
        return Err(format!(
            "Configured llama-server for backend '{}' not found at: {}",
            cfg.llm.active_backend,
            server_exe.display()
        ));
    }
    let models_dir = cfg.llm.resolved_models_dir();
    if !models_dir.is_dir() {
        return Err(format!(
            "Configured llm.models_dir not found at: {}",
            models_dir.display()
        ));
    }
    Ok((server_exe, n_gpu_layers, models_dir))
}

/// Resolve the exact configured `.gguf` model in `models_dir` without falling back to other models.
pub fn resolve_exact_model_path(models_dir: &Path, configured_filename: &str) -> Result<PathBuf, String> {
    let model_path = models_dir.join(configured_filename);
    if !model_path.is_file() {
        return Err(format!(
            "Configured model '{}' missing at {}. Download or select a model in Settings -> LLM & Models.",
            configured_filename,
            model_path.display()
        ));
    }
    validate_gguf_file(&model_path)?;
    Ok(model_path)
}

/// Materialize `mcp_servers.runtime.json` with resolved `gremlin-mcp-tools` binary, `${USER_DATA_DIR}`, and `--allow-web` if enabled.
pub fn materialize_mcp_config(
    template_path: &Path,
    data_dir: &Path,
    out_path: &Path,
    allow_web: bool,
) -> Result<PathBuf, String> {
    let raw = fs::read_to_string(template_path)
        .map_err(|e| format!("Failed to read MCP config {}: {e}", template_path.display()))?;
    let mut cfg: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse MCP config {}: {e}", template_path.display()))?;

    let mcp_bin = resolve_mcp_tools_binary().ok_or_else(|| {
        "gremlin-mcp-tools binary not found in target/{release,debug} or alongside executable. Run: cargo build -p gremlin-mcp-tools".to_string()
    })?;
    let mcp_bin_str = mcp_bin
        .to_str()
        .ok_or_else(|| "MCP binary path is not valid UTF-8".to_string())?;
    let data_dir_str = data_dir
        .to_str()
        .ok_or_else(|| "Data dir path is not valid UTF-8".to_string())?
        .to_string();

    if let Some(servers) = cfg.get_mut("mcpServers").and_then(|v| v.as_object_mut()) {
        if let Some(gremlin_tools) = servers.get_mut("gremlin_tools").and_then(|v| v.as_object_mut()) {
            gremlin_tools.insert("command".to_string(), json!(mcp_bin_str));
            if let Some(args) = gremlin_tools.get_mut("args").and_then(|v| v.as_array_mut()) {
                for item in args.iter_mut() {
                    if item.as_str() == Some("${USER_DATA_DIR}") {
                        *item = json!(data_dir_str);
                    }
                }
                if allow_web && !args.iter().any(|a| a.as_str() == Some("--allow-web")) {
                    args.push(json!("--allow-web"));
                }
            }
        }
    }

    let rendered = serde_json::to_string_pretty(&cfg)
        .map_err(|e| format!("Failed to serialize runtime MCP config: {e}"))?;
    fs::write(out_path, rendered)
        .map_err(|e| format!("Failed to write {}: {e}", out_path.display()))?;
    Ok(out_path.to_path_buf())
}

fn resolve_mcp_tools_binary() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) {
        "gremlin-mcp-tools.exe"
    } else {
        "gremlin-mcp-tools"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling = parent.join(bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    let repo_root = resolve_repo_root();
    let candidates = [
        repo_root.join("target").join("release").join(bin_name),
        repo_root.join("target").join("debug").join(bin_name),
    ];
    candidates.into_iter().find(|c| c.is_file())
}

fn silent_command<S: AsRef<std::ffi::OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

struct RunningSidecar {
    child: Child,
    last_active: Instant,
    model_name: String,
}

pub struct SidecarSupervisor {
    config: Mutex<AppConfig>,
    allow_web: AtomicBool,
    state: Mutex<Option<RunningSidecar>>,
    http: reqwest::Client,
}

impl SidecarSupervisor {
    pub fn new(config: AppConfig) -> Self {
        let allow_web = AtomicBool::new(config.mcp.allow_web);
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config: Mutex::new(config),
            allow_web,
            state: Mutex::new(None),
            http,
        }
    }

    fn config_snapshot(&self) -> Result<AppConfig, String> {
        self.config
            .lock()
            .map(|g| g.clone())
            .map_err(|_| "Sidecar config lock poisoned".to_string())
    }

    pub fn update_config(&self, next: AppConfig) {
        let should_stop = if let Ok(mut guard) = self.config.lock() {
            let changed = guard.llm.provider != next.llm.provider
                || guard.llm.model_filename != next.llm.model_filename
                || guard.llm.active_backend != next.llm.active_backend
                || guard.llm.ctx_size != next.llm.ctx_size;
            *guard = next;
            changed
        } else {
            false
        };
        if should_stop {
            self.stop();
        }
    }

    pub fn set_allow_web(&self, allow: bool) {
        self.allow_web.store(allow, Ordering::Relaxed);
    }

    pub fn is_allow_web(&self) -> bool {
        self.allow_web.load(Ordering::Relaxed)
    }

    pub fn endpoint_base(&self) -> String {
        let cfg = match self.config_snapshot() {
            Ok(c) => c,
            Err(_) => return "http://127.0.0.1:8088".to_string(),
        };
        if let Some((_, remote)) = cfg.llm.active_remote_config() {
            remote.base_url.trim_end_matches('/').to_string()
        } else {
            format!("http://{}:{}", cfg.llm.host, cfg.llm.port)
        }
    }

    fn materialize_mcp_if_enabled(&self, cfg: &AppConfig) -> Result<Option<PathBuf>, String> {
        if !cfg.mcp.enabled {
            return Ok(None);
        }
        let template = resolve_repo_root().join(&cfg.mcp.config_path);
        if !template.is_file() {
            return Err(format!(
                "MCP enabled in config, but template not found at {}",
                template.display()
            ));
        }
        let data_dir = resolve_data_dir();
        let runtime_out = data_dir.join("mcp_servers.runtime.json");
        Ok(Some(materialize_mcp_config(
            &template,
            &data_dir,
            &runtime_out,
            self.is_allow_web(),
        )?))
    }

    pub fn preflight_check(&self) -> Result<SidecarPreflight, String> {
        let cfg = self.config_snapshot()?;
        let mcp_config_path = self.materialize_mcp_if_enabled(&cfg)?;

        if let Some((prov_name, remote)) = cfg.llm.active_remote_config() {
            let _ = remote.resolve_api_key()?;
            let base = remote.base_url.trim();
            if !(base.starts_with("http://") || base.starts_with("https://")) {
                return Err(format!(
                    "Invalid llm.{prov_name}.base_url '{base}': must start with http:// or https://"
                ));
            }
            if remote.model.trim().is_empty() {
                return Err(format!("llm.{prov_name}.model must not be empty"));
            }
            return Ok(SidecarPreflight {
                server_exe: PathBuf::new(),
                n_gpu_layers: 0,
                model_path: PathBuf::from(&remote.model),
                mcp_config_path,
            });
        }

        if cfg.llm.provider.trim().eq_ignore_ascii_case("local") {
            let (server_exe, n_gpu_layers, models_dir) = resolve_server_from_app_config(&cfg)?;
            let model_path = resolve_exact_model_path(&models_dir, &cfg.llm.model_filename)?;
            return Ok(SidecarPreflight {
                server_exe,
                n_gpu_layers,
                model_path,
                mcp_config_path,
            });
        }

        Err(format!(
            "Unknown llm.provider '{}' (expected 'local', 'openrouter', 'agnes', or 'openai')",
            cfg.llm.provider.trim().to_ascii_lowercase()
        ))
    }

    pub fn list_model_profiles(&self) -> Result<Vec<ModelProfileStatus>, String> {
        let cfg = self.config_snapshot()?;
        let models_dir = cfg.llm.resolved_models_dir();
        let active_backend = cfg.llm.active_backend.clone();
        let mut list: Vec<ModelProfileStatus> = MODEL_PROFILES
            .iter()
            .map(|p| {
                let path = models_dir.join(p.filename);
                let downloaded = validate_gguf_file(&path).is_ok();
                let active = cfg.llm.model_filename == p.filename;
                ModelProfileStatus {
                    key: p.key.to_string(),
                    label: p.label.to_string(),
                    backend: active_backend.clone(),
                    n_gpu_layers: p.n_gpu_layers,
                    ctx_size: p.ctx_size,
                    filename: p.filename.to_string(),
                    size_hint: p.size_hint.to_string(),
                    downloaded,
                    active,
                    source: "baked_in".to_string(),
                }
            })
            .collect();

        if models_dir.is_dir() {
            let mut disk_entries: Vec<(String, u64)> = Vec::new();
            if let Ok(entries) = fs::read_dir(&models_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let Some(name_os) = path.file_name() else {
                        continue;
                    };
                    let filename = name_os.to_string_lossy().to_string();
                    let lower = filename.to_ascii_lowercase();
                    if !lower.ends_with(".gguf") || lower.ends_with(".gguf.part") {
                        continue;
                    }
                    if MODEL_PROFILES
                        .iter()
                        .any(|p| p.filename.eq_ignore_ascii_case(&filename))
                    {
                        continue;
                    }
                    if validate_gguf_file(&path).is_ok() {
                        let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                        disk_entries.push((filename, size_bytes));
                    }
                }
            }
            disk_entries.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
            for (filename, size_bytes) in disk_entries {
                let size_hint = if size_bytes >= 1_073_741_824 {
                    format!("{:.1} GB", size_bytes as f64 / 1_073_741_824.0)
                } else {
                    format!("{} MB", (size_bytes / (1024 * 1024)).max(1))
                };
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

    pub async fn download_model_profile(
        &self,
        model_key: &str,
        app: &AppHandle,
    ) -> Result<String, String> {
        let clean_key = model_key.trim();
        if clean_key.is_empty()
            || clean_key.contains('/')
            || clean_key.contains('\\')
            || clean_key.contains("..")
        {
            return Err(format!("Invalid model identifier '{model_key}'"));
        }

        let cfg = self.config_snapshot()?;
        let models_dir = cfg.llm.resolved_models_dir();

        let profile_opt = MODEL_PROFILES
            .iter()
            .find(|p| p.key == clean_key || p.filename == clean_key);

        let Some(profile) = profile_opt else {
            let disk_path = models_dir.join(clean_key);
            if validate_gguf_file(&disk_path).is_ok() {
                let _ = app.emit(
                    "gremlin://model-download-progress",
                    ModelDownloadProgress {
                        key: clean_key.to_string(),
                        filename: clean_key.to_string(),
                        downloaded_bytes: fs::metadata(&disk_path).map(|m| m.len()).unwrap_or(0),
                        total_bytes: None,
                        percent: Some(100),
                        done: true,
                    },
                );
                return Ok(clean_key.to_string());
            }
            return Err(format!(
                "Model '{clean_key}' is not a baked-in model and was not found in {}",
                models_dir.display()
            ));
        };

        fs::create_dir_all(&models_dir)
            .map_err(|e| format!("Failed to create models dir {}: {e}", models_dir.display()))?;

        let dest = models_dir.join(profile.filename);
        if validate_gguf_file(&dest).is_ok() {
            let _ = app.emit(
                "gremlin://model-download-progress",
                ModelDownloadProgress {
                    key: profile.key.to_string(),
                    filename: profile.filename.to_string(),
                    downloaded_bytes: fs::metadata(&dest).map(|m| m.len()).unwrap_or(0),
                    total_bytes: None,
                    percent: Some(100),
                    done: true,
                },
            );
            return Ok(profile.filename.to_string());
        }

        let dl_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to create download client: {e}"))?;
        let mut resp = dl_client
            .get(profile.url)
            .header("User-Agent", "word-gremlin/0.1")
            .send()
            .await
            .map_err(|e| format!("Failed to download {}: {e}", profile.filename))?;

        if !resp.status().is_success() {
            return Err(format!(
                "Model download failed with HTTP {} for {}",
                resp.status(),
                profile.url
            ));
        }

        let total_bytes = resp.content_length();
        let part = dest.with_extension("gguf.part");
        let mut out = File::create(&part)
            .map_err(|e| format!("Failed to create {}: {e}", part.display()))?;
        let mut downloaded: u64 = 0;
        let mut last_emit = Instant::now();

        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Stream error downloading {}: {e}", profile.filename))?
        {
            out.write_all(&chunk)
                .map_err(|e| format!("Disk write error on {}: {e}", part.display()))?;
            downloaded += chunk.len() as u64;
            if last_emit.elapsed() >= Duration::from_millis(250) {
                last_emit = Instant::now();
                let percent = total_bytes
                    .filter(|&t| t > 0)
                    .map(|t| ((downloaded.saturating_mul(100)) / t).min(99) as u8);
                let _ = app.emit(
                    "gremlin://model-download-progress",
                    ModelDownloadProgress {
                        key: profile.key.to_string(),
                        filename: profile.filename.to_string(),
                        downloaded_bytes: downloaded,
                        total_bytes,
                        percent,
                        done: false,
                    },
                );
            }
        }
        out.flush()
            .map_err(|e| format!("Failed to flush {}: {e}", part.display()))?;
        drop(out);

        if let Err(e) = validate_gguf_file(&part) {
            let _ = fs::remove_file(&part);
            return Err(format!("Downloaded file failed GGUF verification: {e}"));
        }
        fs::rename(&part, &dest).map_err(|e| {
            format!(
                "Failed to finalize model {} -> {}: {e}",
                part.display(),
                dest.display()
            )
        })?;

        let _ = app.emit(
            "gremlin://model-download-progress",
            ModelDownloadProgress {
                key: profile.key.to_string(),
                filename: profile.filename.to_string(),
                downloaded_bytes: downloaded,
                total_bytes,
                percent: Some(100),
                done: true,
            },
        );
        Ok(profile.filename.to_string())
    }

    pub async fn install_llama_backend(
        &self,
        backend_name: &str,
        app: &AppHandle,
    ) -> Result<(String, u32, String), String> {
        let clean_name = backend_name.trim();
        let preset = BACKEND_PRESETS
            .iter()
            .find(|p| p.name == clean_name)
            .ok_or_else(|| format!("Unknown installable backend '{backend_name}'"))?;

        let api_client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("Failed to create HTTP client: {e}"))?;

        let mut req = api_client
            .get("https://api.github.com/repos/ggml-org/llama.cpp/releases/latest")
            .header("User-Agent", "word-gremlin/0.1")
            .header("Accept", "application/vnd.github+json");
        if let Ok(token) = std::env::var("GITHUB_TOKEN") {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                req = req.bearer_auth(trimmed);
            }
        }

        let release_resp = req
            .send()
            .await
            .map_err(|e| format!("Failed to query llama.cpp latest release: {e}"))?;
        if !release_resp.status().is_success() {
            return Err(format!(
                "GitHub releases API returned HTTP {}",
                release_resp.status()
            ));
        }

        let release_json: Value = release_resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse GitHub release JSON: {e}"))?;
        let tag_name = release_json
            .get("tag_name")
            .and_then(Value::as_str)
            .unwrap_or("latest")
            .to_string();
        let assets = release_json
            .get("assets")
            .and_then(Value::as_array)
            .ok_or_else(|| "GitHub release JSON missing assets array".to_string())?;

        let find_asset = |matcher: &dyn Fn(&str) -> bool| -> Option<(String, String)> {
            assets.iter().find_map(|a| {
                let name = a.get("name").and_then(Value::as_str)?;
                let url = a.get("browser_download_url").and_then(Value::as_str)?;
                if matcher(name) {
                    Some((name.to_string(), url.to_string()))
                } else {
                    None
                }
            })
        };

        let main_asset = find_asset(&|n| preset.matches_asset(n)).ok_or_else(|| {
            format!(
                "No matching Windows x64 asset found for backend '{}' in llama.cpp release '{}'",
                preset.name, tag_name
            )
        })?;

        let mut downloads = vec![main_asset];
        if let Some(cudart_name) = preset.cudart_asset {
            let cudart = find_asset(&|n| n == cudart_name).ok_or_else(|| {
                format!(
                    "Missing required runtime asset '{}' for backend '{}' in release '{}'",
                    cudart_name, preset.name, tag_name
                )
            })?;
            downloads.push(cudart);
        }

        let dest_dir = resolve_data_dir().join("backends").join(preset.name);
        fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("Failed to create backend dir {}: {e}", dest_dir.display()))?;

        for (asset_name, asset_url) in downloads {
            let part = dest_dir.join(format!("{asset_name}.part"));
            let mut resp = api_client
                .get(&asset_url)
                .header("User-Agent", "word-gremlin/0.1")
                .send()
                .await
                .map_err(|e| format!("Failed to download {asset_name}: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!(
                    "Backend download failed with HTTP {} for {asset_url}",
                    resp.status()
                ));
            }
            let total_bytes = resp.content_length();
            let mut out = File::create(&part)
                .map_err(|e| format!("Failed to create {}: {e}", part.display()))?;
            let mut downloaded: u64 = 0;
            let mut last_emit = Instant::now();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| format!("Stream error downloading {asset_name}: {e}"))?
            {
                out.write_all(&chunk)
                    .map_err(|e| format!("Disk write error on {}: {e}", part.display()))?;
                downloaded += chunk.len() as u64;
                if last_emit.elapsed() >= Duration::from_millis(250) {
                    last_emit = Instant::now();
                    let percent = total_bytes
                        .filter(|&t| t > 0)
                        .map(|t| ((downloaded.saturating_mul(100)) / t).min(99) as u8);
                    let _ = app.emit(
                        "gremlin://model-download-progress",
                        ModelDownloadProgress {
                            key: preset.name.to_string(),
                            filename: asset_name.clone(),
                            downloaded_bytes: downloaded,
                            total_bytes,
                            percent,
                            done: false,
                        },
                    );
                }
            }
            out.flush()
                .map_err(|e| format!("Failed to flush {}: {e}", part.display()))?;
            drop(out);

            extract_zip_safely(&part, &dest_dir)?;
            let _ = fs::remove_file(&part);
        }

        let server_exe = find_llama_server_exe(&dest_dir).ok_or_else(|| {
            format!(
                "Extracted backend '{}' into {} but llama-server.exe was not found",
                preset.name,
                dest_dir.display()
            )
        })?;

        let repo_root = resolve_repo_root();
        let server_exe_str = match server_exe.strip_prefix(&repo_root) {
            Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
            Err(_) => server_exe.to_string_lossy().to_string(),
        };

        let _ = app.emit(
            "gremlin://model-download-progress",
            ModelDownloadProgress {
                key: preset.name.to_string(),
                filename: format!("{} ({})", preset.name, tag_name),
                downloaded_bytes: 0,
                total_bytes: None,
                percent: Some(100),
                done: true,
            },
        );
        Ok((server_exe_str, preset.n_gpu_layers, tag_name))
    }

    pub fn touch_activity(&self) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(running) = guard.as_mut() {
                running.last_active = Instant::now();
            }
        }
    }

    pub async fn check_health(&self) -> bool {
        let url = format!("{}/health", self.endpoint_base());
        match self.http.get(&url).timeout(Duration::from_secs(2)).send().await {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }

    pub async fn status(&self) -> SidecarStatus {
        let cfg = match self.config_snapshot() {
            Ok(c) => c,
            Err(e) => {
                return SidecarStatus {
                    running: false,
                    healthy: false,
                    model_name: String::new(),
                    endpoint: String::new(),
                    idle_seconds: None,
                    preflight_ok: false,
                    preflight_error: Some(e),
                }
            }
        };
        let preflight = self.preflight_check();
        if let Some((prov_name, remote)) = cfg.llm.active_remote_config() {
            let ok = preflight.is_ok();
            return SidecarStatus {
                running: ok,
                healthy: ok,
                model_name: format!("{prov_name}:{}", remote.model),
                endpoint: remote.base_url.trim_end_matches('/').to_string(),
                idle_seconds: None,
                preflight_ok: ok,
                preflight_error: preflight.err(),
            };
        }

        let (running, model_name, idle_seconds) = {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => {
                    return SidecarStatus {
                        running: false,
                        healthy: false,
                        model_name: cfg.llm.model_filename.clone(),
                        endpoint: self.endpoint_base(),
                        idle_seconds: None,
                        preflight_ok: preflight.is_ok(),
                        preflight_error: preflight.err(),
                    };
                }
            };
            if let Some(ref mut proc_state) = *guard {
                match proc_state.child.try_wait() {
                    Ok(Some(_)) => {
                        *guard = None;
                        (false, cfg.llm.model_filename.clone(), None)
                    }
                    _ => (
                        true,
                        proc_state.model_name.clone(),
                        Some(proc_state.last_active.elapsed().as_secs()),
                    ),
                }
            } else {
                (false, cfg.llm.model_filename.clone(), None)
            }
        };

        let healthy = if running {
            self.check_health().await
        } else {
            false
        };

        SidecarStatus {
            running,
            healthy,
            model_name,
            endpoint: self.endpoint_base(),
            idle_seconds,
            preflight_ok: preflight.is_ok(),
            preflight_error: preflight.err(),
        }
    }

    pub async fn ensure_started(&self) -> Result<(), String> {
        let cfg = self.config_snapshot()?;
        if !cfg.llm.enabled {
            return Err("LLM inference is disabled in config".to_string());
        }
        if cfg.llm.active_remote_config().is_some() {
            let _ = self.preflight_check()?;
            return Ok(());
        }
        if self.check_health().await {
            self.touch_activity();
            return Ok(());
        }

        let preflight = self.preflight_check()?;
        let model_name = preflight
            .model_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&cfg.llm.model_filename)
            .to_string();

        let log_path = resolve_data_dir().join("llama-server.log");
        let log_file = File::create(&log_path)
            .map_err(|e| format!("Failed to create {}: {e}", log_path.display()))?;
        let err_file = log_file
            .try_clone()
            .map_err(|e| format!("Failed to clone log handle: {e}"))?;

        let mut cmd = silent_command(&preflight.server_exe);
        cmd.arg("--host")
            .arg(&cfg.llm.host)
            .arg("--port")
            .arg(cfg.llm.port.to_string())
            .arg("-m")
            .arg(&preflight.model_path)
            .arg("-c")
            .arg(cfg.llm.ctx_size.to_string())
            .arg("--n-gpu-layers")
            .arg(preflight.n_gpu_layers.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(err_file));

        if let Some(ref mcp_cfg) = preflight.mcp_config_path {
            cmd.arg("--mcp-servers-config").arg(mcp_cfg);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn llama-server: {e}"))?;

        {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| "Sidecar state lock poisoned".to_string())?;
            *guard = Some(RunningSidecar {
                child,
                last_active: Instant::now(),
                model_name,
            });
        }

        for _ in 0..60 {
            if let Ok(mut guard) = self.state.lock() {
                if let Some(ref mut running) = *guard {
                    if let Ok(Some(status)) = running.child.try_wait() {
                        *guard = None;
                        let tail = fs::read_to_string(&log_path)
                            .unwrap_or_default()
                            .lines()
                            .rev()
                            .take(6)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .collect::<Vec<_>>()
                            .join(" | ");
                        return Err(format!(
                            "llama-server exited ({status}) on port {}: {tail}",
                            cfg.llm.port
                        ));
                    }
                }
            }
            if self.check_health().await {
                self.touch_activity();
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        self.stop();
        Err(format!(
            "llama-server did not become healthy within 30 seconds (see {})",
            log_path.display()
        ))
    }

    pub fn stop(&self) {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(mut running) = guard.take() {
                let _ = running.child.kill();
                let _ = running.child.wait();
            }
        }
    }

    pub fn reap_if_idle(&self, ttl: Duration) -> bool {
        if let Ok(mut guard) = self.state.lock() {
            if let Some(running) = guard.as_ref() {
                if running.last_active.elapsed() >= ttl {
                    if let Some(mut victim) = guard.take() {
                        let _ = victim.child.kill();
                        let _ = victim.child.wait();
                        return true;
                    }
                }
            }
        }
        false
    }

    pub async fn smart_fix(&self, text: &str) -> Result<String, String> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("Nothing to fix".to_string());
        }
        let sys = "Correct spelling, phonetic typos, and grammar in the user's text. Preserve original intent, tone, and formatting. Reply with ONLY the corrected text, with no explanation or surrounding quotes.";
        let reply = self.complete_messages(trimmed, sys, false).await?;
        let cleaned = reply
            .content
            .trim()
            .trim_matches('"')
            .trim()
            .to_string();
        if cleaned.is_empty() {
            return Err("LLM returned an empty correction".to_string());
        }
        Ok(cleaned)
    }

    pub async fn chat_completion(
        &self,
        prompt: &str,
        system_prompt: &str,
    ) -> Result<ChatReply, String> {
        self.complete_messages(prompt, system_prompt, true).await
    }

    async fn complete_messages(
        &self,
        prompt: &str,
        system_prompt: &str,
        allow_tools: bool,
    ) -> Result<ChatReply, String> {
        let cfg = self.config_snapshot()?;
        if allow_tools && cfg.mcp.enabled {
            if let Some((tool_name, args)) = parse_direct_tool_intent(prompt) {
                let t0 = Instant::now();
                let res = invoke_mcp_tool_stdio(&tool_name, &args, self.is_allow_web());
                let rec = make_tool_record(
                    "direct_router",
                    &tool_name,
                    &args,
                    t0.elapsed().as_millis(),
                    &res,
                );
                log_tool_call(&rec);
                let out = res?;
                return Ok(ChatReply {
                    content: out,
                    used_mcp_tools: true,
                    tool_calls: vec![rec],
                    resolved_model: None,
                });
            }
        }

        self.ensure_started().await?;
        self.touch_activity();

        let remote_cfg = cfg.llm.active_remote_config();
        let remote_auth = match remote_cfg {
            Some((_, remote)) => Some(remote.resolve_api_key()?.0),
            None => None,
        };
        let url = match remote_cfg {
            Some((_, remote)) => format!(
                "{}/chat/completions",
                remote.base_url.trim_end_matches('/')
            ),
            None => format!("{}/v1/chat/completions", self.endpoint_base()),
        };
        let max_tokens = match remote_cfg {
            Some((_, remote)) => remote.max_tokens.clamp(128, 8192),
            None => 384,
        };

        let mut messages = vec![
            json!({ "role": "system", "content": system_prompt }),
            json!({ "role": "user", "content": prompt }),
        ];
        let mut tool_routes = std::collections::HashMap::<String, (String, Vec<String>)>::new();
        let tools_schema = if allow_tools && cfg.mcp.enabled && prompt_wants_tools(prompt) {
            Some(discover_all_mcp_tools(&mut tool_routes)?)
        } else {
            None
        };

        let mut used_mcp_tools = false;
        let mut recorded_calls: Vec<ToolCallRecord> = Vec::new();

        // Turn 0 may invoke tools; Turn 1 synthesizes the final response without re-passing tools
        for turn in 0..2 {
            let mut body = json!({
                "messages": messages
            });
            if let Some((prov_name, remote)) = remote_cfg {
                body["model"] = json!(remote.model);
                if uses_max_completion_tokens(prov_name, &remote.model) {
                    body["max_completion_tokens"] = json!(max_tokens);
                } else {
                    body["max_tokens"] = json!(max_tokens);
                }
                if !is_reasoning_no_temp(prov_name, &remote.model) {
                    body["temperature"] = json!(if allow_tools { 0.3 } else { 0.1 });
                }
            } else {
                body["temperature"] = json!(if allow_tools { 0.3 } else { 0.1 });
                body["max_tokens"] = json!(max_tokens);
            }
            if turn == 0 {
                if let Some(ref tools) = tools_schema {
                    if !tools.as_array().map(|a| a.is_empty()).unwrap_or(true) {
                        body["tools"] = tools.clone();
                        body["tool_choice"] = json!("auto");
                    }
                }
            }

            let mut req = self.http.post(&url).json(&body);
            if let Some(ref key) = remote_auth {
                req = req.bearer_auth(key);
            }
            if let Some((_, remote)) = remote_cfg {
                for (hdr_name, hdr_val) in &remote.extra_headers {
                    if !hdr_name.trim().is_empty() && !hdr_val.trim().is_empty() {
                        req = req.header(hdr_name.trim(), hdr_val.trim());
                    }
                }
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("LLM chat request failed: {e}"))?;

            if !resp.status().is_success() {
                let status = resp.status();
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .or_else(|| resp.headers().get("x-ratelimit-reset-requests"))
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let txt = resp.text().await.unwrap_or_default();
                if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                    let wait_hint = retry_after
                        .map(|r| format!(" (retry after: {r})"))
                        .unwrap_or_default();
                    return Err(format!(
                        "Rate limit reached (HTTP 429){wait_hint}: {txt}"
                    ));
                }
                if status == reqwest::StatusCode::NOT_FOUND
                    && remote_cfg.map(|(p, _)| p == "openrouter").unwrap_or(false)
                    && txt.to_ascii_lowercase().contains("data policy")
                    && !txt.to_ascii_lowercase().contains("guardrail")
                {
                    return Err(format!(
                        "OpenRouter 404 data-policy error: {txt}. Enable free-model prompt policy at https://openrouter.ai/settings/privacy"
                    ));
                }
                return Err(format!("LLM endpoint returned {status}: {txt}"));
            }

            let status = resp.status();
            let content_type = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("unknown")
                .to_string();
            let raw_body = resp.text().await.map_err(|e| {
                format!("Failed reading LLM response body (HTTP {status}, content-type={content_type}): {e}")
            })?;
            if raw_body.trim().is_empty() {
                return Err(format!(
                    "LLM endpoint returned empty response body (HTTP {status}, content-type={content_type})"
                ));
            }
            let val: Value = serde_json::from_str(&raw_body).map_err(|e| {
                let preview: String = raw_body.trim().chars().take(240).collect();
                format!(
                    "Invalid JSON from LLM endpoint (HTTP {status}, content-type={content_type}, {} bytes): {e}. Preview: {preview}",
                    raw_body.len()
                )
            })?;
            self.touch_activity();

            let resolved_model = val["model"].as_str().map(String::from);
            let msg = &val["choices"][0]["message"];
            let tool_calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();

            if tool_calls.is_empty() {
                let content = extract_message_content(msg);
                if content.is_empty()
                    && val["choices"][0]["finish_reason"].as_str() == Some("length")
                {
                    return Err(format!(
                        "Model exhausted max_tokens ({max_tokens}) before producing visible output (likely during reasoning). Increase max_tokens in config.default.json."
                    ));
                }
                return Ok(ChatReply {
                    content,
                    used_mcp_tools,
                    tool_calls: recorded_calls,
                    resolved_model,
                });
            }

            used_mcp_tools = true;
            messages.push(msg.clone());

            for tc in tool_calls {
                let call_id = tc["id"].as_str().unwrap_or("call_1").to_string();
                let fn_name = tc["function"]["name"].as_str().unwrap_or("");
                let parsed_args: Value = match &tc["function"]["arguments"] {
                    Value::String(raw_args) => {
                        let trimmed = raw_args.trim();
                        if trimmed.is_empty() {
                            json!({})
                        } else {
                            serde_json::from_str(trimmed).map_err(|e| {
                                format!("LLM emitted invalid JSON arguments for tool '{fn_name}': {e}")
                            })?
                        }
                    }
                    Value::Object(_) => tc["function"]["arguments"].clone(),
                    Value::Null => json!({}),
                    other => {
                        return Err(format!(
                            "LLM emitted unexpected arguments type for tool '{fn_name}': {other}"
                        ));
                    }
                };
                validate_tool_call_args(fn_name, &parsed_args)?;

                let (cmd, args) = tool_routes.get(fn_name).ok_or_else(|| {
                    format!("LLM requested unknown or unregistered MCP tool '{fn_name}'")
                })?;
                let t0 = Instant::now();
                let res = invoke_mcp_server_stdio(cmd, args, fn_name, &parsed_args);
                let rec = make_tool_record(
                    "llm_tool_call",
                    fn_name,
                    &parsed_args,
                    t0.elapsed().as_millis(),
                    &res,
                );
                log_tool_call(&rec);
                recorded_calls.push(rec);
                let tool_output = res?;
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": tool_output
                }));
            }
        }

        Err("Exceeded maximum MCP tool call turns".to_string())
    }

    pub async fn list_remote_models(
        &self,
        provider: &str,
        base_url: Option<&str>,
        api_key: Option<&str>,
        free_only: bool,
        chat_only: bool,
    ) -> Result<Vec<RemoteModelInfo>, String> {
        let cfg = self.config_snapshot()?;
        let clean_provider = provider.trim().to_ascii_lowercase();
        let remote = match clean_provider.as_str() {
            "openrouter" => &cfg.llm.openrouter,
            "agnes" => &cfg.llm.agnes,
            "openai" => &cfg.llm.openai,
            other => {
                return Err(format!(
                    "Cannot list remote models for provider '{other}' (expected 'openrouter', 'agnes', or 'openai')"
                ));
            }
        };

        let base = base_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| remote.base_url.trim())
            .trim_end_matches('/');
        if !(base.starts_with("http://") || base.starts_with("https://")) {
            return Err(format!(
                "Invalid base_url '{base}': must start with http:// or https://"
            ));
        }

        let auth_key = api_key
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| remote.resolve_api_key().ok().map(|(k, _)| k));

        let url = format!("{base}/models");
        let mut req = self.http.get(&url);
        if let Some(ref key) = auth_key {
            req = req.bearer_auth(key);
        }
        for (hdr_name, hdr_val) in &remote.extra_headers {
            if !hdr_name.trim().is_empty() && !hdr_val.trim().is_empty() {
                req = req.header(hdr_name.trim(), hdr_val.trim());
            }
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("Failed to fetch models from {url}: {e}"))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            return Err(format!("Model list endpoint returned {status}: {txt}"));
        }

        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid JSON from {url}: {e}"))?;
        parse_remote_models_json(&val, &clean_provider, free_only, chat_only)
    }
}

fn uses_max_completion_tokens(provider: &str, model: &str) -> bool {
    if !provider.eq_ignore_ascii_case("openai") {
        return false;
    }
    let m = model.trim().to_ascii_lowercase();
    m.starts_with("gpt-5")
        || m.starts_with("gpt-6")
        || m.starts_with("o1")
        || m.starts_with("o3")
        || m.starts_with("o4")
}

fn is_reasoning_no_temp(provider: &str, model: &str) -> bool {
    if !provider.eq_ignore_ascii_case("openai") {
        return false;
    }
    let m = model.trim().to_ascii_lowercase();
    m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4")
}

fn is_chat_compatible_model(id: &str) -> bool {
    let lower = id.trim().to_ascii_lowercase();
    if lower == "openrouter/free" {
        return true;
    }
    const NON_CHAT_MARKERS: &[&str] = &[
        "embedding",
        "whisper",
        "transcribe",
        "tts-",
        "dall-e",
        "gpt-image",
        "agnes-image",
        "agnes-video",
        "moderation",
        "realtime",
        "gpt-live",
        "gpt-audio",
        "sora",
        "babbage",
        "davinci",
    ];
    !NON_CHAT_MARKERS.iter().any(|m| lower.contains(m))
}

fn parse_remote_models_json(
    val: &Value,
    provider: &str,
    free_only: bool,
    chat_only: bool,
) -> Result<Vec<RemoteModelInfo>, String> {
    let data = val["data"]
        .as_array()
        .ok_or_else(|| "Model list JSON missing 'data' array".to_string())?;

    let mut models: Vec<RemoteModelInfo> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in data {
        let Some(id) = item["id"].as_str().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        if chat_only && !is_chat_compatible_model(id) {
            continue;
        }
        if free_only && !id.ends_with(":free") && id != "openrouter/free" {
            continue;
        }
        if !seen.insert(id.to_string()) {
            continue;
        }
        let name = item["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        models.push(RemoteModelInfo {
            id: id.to_string(),
            name,
        });
    }

    models.sort_by_key(|a| a.id.to_ascii_lowercase());

    if provider.eq_ignore_ascii_case("openrouter") {
        models.retain(|m| m.id != "openrouter/free");
        models.insert(
            0,
            RemoteModelInfo {
                id: "openrouter/free".to_string(),
                name: "openrouter/free (Auto Router)".to_string(),
            },
        );
    }

    Ok(models)
}

fn extract_message_content(msg: &Value) -> String {
    match &msg["content"] {
        Value::String(s) => s.trim().to_string(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("")
            .trim()
            .to_string(),
        _ => String::new(),
    }
}

fn parse_direct_tool_intent(prompt: &str) -> Option<(String, Value)> {
    let trimmed = prompt.trim();
    let lower = trimmed.to_ascii_lowercase();

    for prefix in ["wiki lookup ", "wiki search ", "wikipedia ", "wiki "] {
        if lower.starts_with(prefix) {
            let q = trimmed[prefix.len()..].trim();
            if !q.is_empty() {
                return Some(("wiki_lookup".to_string(), json!({ "query": q })));
            }
        }
    }

    for prefix in ["web dict lookup ", "web dict ", "online dict ", "web_dict_lookup "] {
        if lower.starts_with(prefix) {
            let w = trimmed[prefix.len()..].trim();
            if !w.is_empty() {
                return Some(("web_dict_lookup".to_string(), json!({ "word": w })));
            }
        }
    }

    for prefix in ["dict lookup ", "dict ", "define ", "definition of ", "lookup "] {
        if lower.starts_with(prefix) {
            let w = trimmed[prefix.len()..].trim().trim_end_matches(['?', '.', '!']);
            if !w.is_empty() && !w.contains(' ') {
                return Some(("dict_lookup".to_string(), json!({ "word": w })));
            }
        }
    }

    for prefix in ["add word ", "add to dict ", "user_dict_add "] {
        if lower.starts_with(prefix) {
            let w = trimmed[prefix.len()..].trim();
            if !w.is_empty() {
                return Some(("user_dict_add".to_string(), json!({ "word": w })));
            }
        }
    }

    for prefix in ["note:", "save note ", "notes_append "] {
        if lower.starts_with(prefix) {
            let c = trimmed[prefix.len()..].trim();
            if !c.is_empty() {
                return Some(("notes_append".to_string(), json!({ "content": c })));
            }
        }
    }

    for prefix in ["search notes ", "notes_search "] {
        if lower.starts_with(prefix) {
            let q = trimmed[prefix.len()..].trim();
            if !q.is_empty() {
                return Some(("notes_search".to_string(), json!({ "query": q })));
            }
        }
    }

    None
}

fn validate_tool_call_args(fn_name: &str, args: &Value) -> Result<(), String> {
    if matches!(fn_name, "dict_lookup" | "web_dict_lookup" | "user_dict_add") {
        let cur = args.get("word").and_then(|v| v.as_str()).unwrap_or("").trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("word") {
            return Err(format!(
                "LLM emitted invalid or placeholder 'word' argument ('{cur}') for '{fn_name}'"
            ));
        }
    } else if fn_name == "wiki_lookup" {
        let cur = args.get("query").and_then(|v| v.as_str()).unwrap_or("").trim();
        if cur.is_empty() || cur.eq_ignore_ascii_case("query") {
            return Err(format!(
                "LLM emitted invalid or placeholder 'query' argument ('{cur}') for '{fn_name}'"
            ));
        }
    }
    Ok(())
}

fn prompt_wants_tools(prompt: &str) -> bool {
    let lower = prompt.to_ascii_lowercase();
    let triggers = [
        "define ",
        "definition",
        "meaning of",
        "look up",
        "lookup",
        "dictionary",
        "synonym",
        "wiki",
        "wikipedia",
        "who is ",
        "what is ",
        "add word",
        "add to dict",
        "note",
        "scratchpad",
        "remember ",
        "save ",
        "search ",
    ];
    triggers.iter().any(|t| lower.contains(t))
}

/// Discover tools strictly from all stdio MCP servers configured in `mcp_servers.runtime.json`.
/// Fails loudly if `mcp_servers.runtime.json` is missing, malformed, or any server fails `tools/list`.
fn discover_all_mcp_tools(
    routes: &mut std::collections::HashMap<String, (String, Vec<String>)>,
) -> Result<Value, String> {
    let data_dir = resolve_data_dir();
    let runtime_cfg = data_dir.join("mcp_servers.runtime.json");
    if !runtime_cfg.is_file() {
        return Err(format!(
            "Required runtime MCP config not found at {}",
            runtime_cfg.display()
        ));
    }

    let raw = fs::read_to_string(&runtime_cfg)
        .map_err(|e| format!("Failed to read {}: {e}", runtime_cfg.display()))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Failed to parse {}: {e}", runtime_cfg.display()))?;
    let servers = val["mcpServers"]
        .as_object()
        .ok_or_else(|| format!("Missing 'mcpServers' object in {}", runtime_cfg.display()))?;

    let mut openai_tools = Vec::new();
    for (name, srv) in servers {
        let cmd = srv["command"]
            .as_str()
            .ok_or_else(|| format!("MCP server '{name}' missing 'command' string"))?;
        let args: Vec<String> = srv["args"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let tools = list_mcp_server_tools(cmd, &args)?;
        for t in tools {
            if let Some(tname) = t["name"].as_str() {
                routes.insert(tname.to_string(), (cmd.to_string(), args.clone()));
                openai_tools.push(json!({
                    "type": "function",
                    "function": {
                        "name": tname,
                        "description": t["description"].as_str().unwrap_or(""),
                        "parameters": t["inputSchema"].clone()
                    }
                }));
            }
        }
    }

    if openai_tools.is_empty() {
        return Err("No MCP tools discovered from configured mcpServers".to_string());
    }
    Ok(Value::Array(openai_tools))
}

fn list_mcp_server_tools(cmd: &str, args: &[String]) -> Result<Vec<Value>, String> {
    let mut child = silent_command(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn MCP server {cmd}: {e}"))?;

    let mut stdin = child.stdin.take().ok_or("Failed to open MCP stdin")?;
    let stdout = child.stdout.take().ok_or("Failed to open MCP stdout")?;
    let mut reader = BufReader::new(stdout);

    let init_req = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let list_req = json!({"jsonrpc":"2.0","id":2,"method":"tools/list"});
    writeln!(stdin, "{init_req}").map_err(|e| e.to_string())?;
    writeln!(stdin, "{list_req}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    drop(stdin);

    let mut line = String::new();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    line.clear();
    reader.read_line(&mut line).map_err(|e| e.to_string())?;
    let _ = child.wait();

    let resp: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    Ok(resp["result"]["tools"]
        .as_array()
        .cloned()
        .unwrap_or_default())
}

fn invoke_mcp_server_stdio(
    cmd: &str,
    args: &[String],
    tool_name: &str,
    tool_args: &Value,
) -> Result<String, String> {
    let mut child = silent_command(cmd)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn MCP server {cmd}: {e}"))?;

    let mut stdin = child.stdin.take().ok_or("Failed to open MCP stdin")?;
    let stdout = child.stdout.take().ok_or("Failed to open MCP stdout")?;
    let mut reader = BufReader::new(stdout);

    let init_req = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    let call_req = json!({
        "jsonrpc":"2.0",
        "id":2,
        "method":"tools/call",
        "params":{"name":tool_name,"arguments":tool_args}
    });

    writeln!(stdin, "{init_req}").map_err(|e| e.to_string())?;
    writeln!(stdin, "{call_req}").map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    drop(stdin);

    let mut resp_line = String::new();
    reader.read_line(&mut resp_line).map_err(|e| e.to_string())?;
    resp_line.clear();
    reader.read_line(&mut resp_line).map_err(|e| e.to_string())?;
    let _ = child.wait();

    let resp: Value = serde_json::from_str(&resp_line)
        .map_err(|e| format!("Invalid MCP tool response JSON: {e}"))?;
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if resp["result"]["isError"].as_bool() == Some(true) {
        return Err(if text.is_empty() {
            format!("MCP tool '{tool_name}' failed")
        } else {
            text
        });
    }
    Ok(text)
}

fn invoke_mcp_tool_stdio(tool_name: &str, args: &Value, allow_web: bool) -> Result<String, String> {
    let bin = resolve_mcp_tools_binary()
        .ok_or_else(|| "gremlin-mcp-tools binary not found".to_string())?;
    let bin_str = bin
        .to_str()
        .ok_or_else(|| "gremlin-mcp-tools path is not valid UTF-8".to_string())?;
    let data_dir = resolve_data_dir();
    let mut cli_args = vec![
        "--data-dir".to_string(),
        data_dir.to_string_lossy().to_string(),
    ];
    if allow_web {
        cli_args.push("--allow-web".to_string());
    }
    invoke_mcp_server_stdio(bin_str, &cli_args, tool_name, args)
}

pub fn spawn_idle_reaper(supervisor: Arc<SidecarSupervisor>, ttl_seconds: u64) {
    let ttl = Duration::from_secs(ttl_seconds.max(10));
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        loop {
            interval.tick().await;
            supervisor.reap_if_idle(ttl);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn gguf_magic_validation_works() {
        let dir = std::env::temp_dir().join(format!("wg_gguf_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");

        let bad_file = dir.join("bad.gguf");
        fs::write(&bad_file, vec![0u8; 1_100_000]).expect("write bad");
        assert!(validate_gguf_file(&bad_file).is_err());

        let good_file = dir.join("good.gguf");
        let mut bytes = b"GGUF".to_vec();
        bytes.resize(1_100_000, 0);
        fs::write(&good_file, bytes).expect("write good");
        assert!(validate_gguf_file(&good_file).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn preflight_resolves_server_config_and_exact_model() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "local".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let preflight = sup
            .preflight_check()
            .expect("preflight should pass with server_config.json and Qwen2.5-1.5B");
        assert!(preflight.server_exe.is_file());
        assert!(preflight.model_path.is_file());
        assert_eq!(
            preflight.model_path.file_name().and_then(|s| s.to_str()),
            Some("Qwen2.5-1.5B-Instruct-Q4_K_M.gguf")
        );
        if let Some(mcp_cfg) = preflight.mcp_config_path {
            let content = fs::read_to_string(mcp_cfg).expect("read runtime mcp config");
            assert!(!content.contains("${USER_DATA_DIR}"));
        }
    }

    #[test]
    fn missing_configured_model_fails_loudly_without_fallback() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "local".to_string();
        cfg.llm.model_filename = "NonExistent-Model-Q4_K_M.gguf".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let res = sup.preflight_check();
        assert!(res.is_err());
        let err = res.expect_err("should fail loudly");
        assert!(err.contains("NonExistent-Model-Q4_K_M.gguf"));
    }

    #[test]
    fn missing_backend_fails_loudly() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "local".to_string();
        cfg.llm.active_backend = "nonexistent_backend".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let res = sup.preflight_check();
        assert!(res.is_err());
    }

    #[test]
    fn idle_reaper_terminates_expired_child() {
        let cfg = AppConfig::load(None).expect("default config should load");
        let sup = SidecarSupervisor::new(cfg);

        #[cfg(windows)]
        let child = Command::new("cmd")
            .args(["/C", "ping -n 30 127.0.0.1 > nul"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dummy child");

        #[cfg(not(windows))]
        let child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn dummy child");

        {
            let mut guard = sup.state.lock().expect("lock");
            *guard = Some(RunningSidecar {
                child,
                last_active: Instant::now() - Duration::from_secs(10),
                model_name: "test.gguf".to_string(),
            });
        }

        assert!(sup.reap_if_idle(Duration::from_secs(5)));
        assert!(sup.state.lock().expect("lock").is_none());
    }

    #[test]
    fn sidecar_invokes_gremlin_mcp_dict_lookup() {
        let out = invoke_mcp_tool_stdio("dict_lookup", &json!({ "word": "ubiquitous" }), false)
            .expect("dict_lookup via gremlin-mcp-tools should succeed");
        assert!(out.contains("everywhere"), "Unexpected output: {out}");
    }

    #[test]
    fn direct_tool_intent_and_strict_validation_work() {
        let (name, args) =
            parse_direct_tool_intent("wiki lookup potatos").expect("should parse wiki lookup");
        assert_eq!(name, "wiki_lookup");
        assert_eq!(args["query"], "potatos");

        let (dname, dargs) =
            parse_direct_tool_intent("web dict lookup giving").expect("should parse web dict");
        assert_eq!(dname, "web_dict_lookup");
        assert_eq!(dargs["word"], "giving");

        assert!(validate_tool_call_args("web_dict_lookup", &json!({ "word": "word" })).is_err());
        assert!(validate_tool_call_args("wiki_lookup", &json!({ "query": "" })).is_err());
        assert!(validate_tool_call_args("web_dict_lookup", &json!({ "word": "giving" })).is_ok());
    }

    #[test]
    fn truncate_logically_respects_sentence_and_word_boundaries() {
        let sample = "Wikipedia — Potato: The potato is a starchy tuberous vegetable native to the Americas that is consumed as a staple food in many parts of the world. Potatoes are underground stem tubers of Solanum tuberosum.";
        let clipped = truncate_logically(sample, 180);
        assert!(clipped.ends_with("world."));

        let single_sentence = "Word Gremlin inspects clipboard text deterministically without breaking words in the middle of a long explanation";
        let word_clipped = truncate_logically(single_sentence, 65);
        assert!(word_clipped.ends_with('…'));
        assert!(!word_clipped.contains("determ…"));
    }

    #[test]
    fn openai_provider_missing_key_fails_loudly() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "openai".to_string();
        cfg.llm.openai.model = "gpt-4o-mini".to_string();
        cfg.llm.openai.api_key_env = "WORD_GREMLIN_NONEXISTENT_TEST_KEY".to_string();
        cfg.llm.openai.api_key = String::new();
        let sup = SidecarSupervisor::new(cfg);
        let err = sup.preflight_check().expect_err("missing key must fail");
        assert!(err.contains("WORD_GREMLIN_NONEXISTENT_TEST_KEY"));
    }

    #[test]
    fn openai_provider_with_key_passes_preflight() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "openai".to_string();
        cfg.llm.openai.model = "gpt-4o-mini".to_string();
        cfg.llm.openai.api_key_env = "WORD_GREMLIN_NONEXISTENT_TEST_KEY".to_string();
        cfg.llm.openai.api_key = "sk-test-12345".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let pf = sup.preflight_check().expect("inline key should pass");
        assert_eq!(pf.model_path, PathBuf::from("gpt-4o-mini"));
    }

    #[test]
    fn unknown_provider_fails_loudly() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "magic_cloud".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let err = sup.preflight_check().expect_err("unknown provider must fail");
        assert!(err.contains("Unknown llm.provider"));
    }

    #[test]
    fn baked_in_local_models_has_four_defaults() {
        assert_eq!(MODEL_PROFILES.len(), 4);
        assert_eq!(MODEL_PROFILES[0].filename, "gemma-4-E2B-it-Q4_K_M.gguf");
        assert_eq!(MODEL_PROFILES[1].filename, "granite-4.2-3b-Q4_K_M.gguf");
        assert_eq!(MODEL_PROFILES[2].filename, "LFM3-1.7B-QAD-Q4_0.gguf");
        assert_eq!(MODEL_PROFILES[3].filename, "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf");
    }

    #[test]
    fn backend_presets_match_release_assets() {
        let samples = [
            ("vulkan", "llama-b13132-bin-win-vulkan-x64.zip"),
            ("cpu", "llama-b13132-bin-win-cpu-x64.zip"),
            ("cuda-12.4", "llama-b13132-bin-win-cuda-12.4-x64.zip"),
            ("cuda-13.5", "llama-b13132-bin-win-cuda-13.5-x64.zip"),
            ("rocm", "llama-b13132-bin-win-rocm-10.0-x64.zip"),
            ("sycl", "llama-b13132-bin-win-sycl-x64.zip"),
            ("openvino", "llama-b13132-bin-win-openvino-2026.5-x64.zip"),
        ];
        assert_eq!(BACKEND_PRESETS.len(), samples.len());
        for (name, asset) in samples {
            let preset = BACKEND_PRESETS
                .iter()
                .find(|p| p.name == name)
                .expect("preset should exist");
            assert!(
                preset.matches_asset(asset),
                "preset '{name}' should match '{asset}'"
            );
        }
    }

    #[test]
    fn openrouter_provider_missing_key_fails_loudly() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "openrouter".to_string();
        cfg.llm.openrouter.model = "openrouter/free".to_string();
        cfg.llm.openrouter.api_key_env = "WORD_GREMLIN_NONEXISTENT_OR_KEY".to_string();
        cfg.llm.openrouter.api_key = String::new();
        let sup = SidecarSupervisor::new(cfg);
        let err = sup.preflight_check().expect_err("missing key must fail");
        assert!(err.contains("WORD_GREMLIN_NONEXISTENT_OR_KEY"));
    }

    #[test]
    fn openrouter_provider_with_key_passes_preflight() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "openrouter".to_string();
        cfg.llm.openrouter.model = "openrouter/free".to_string();
        cfg.llm.openrouter.api_key_env = "WORD_GREMLIN_NONEXISTENT_OR_KEY".to_string();
        cfg.llm.openrouter.api_key = "sk-or-test-123".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let pf = sup.preflight_check().expect("inline key should pass");
        assert_eq!(pf.model_path, PathBuf::from("openrouter/free"));
        assert_eq!(sup.endpoint_base(), "https://openrouter.ai/api/v1");
    }

    #[test]
    fn agnes_provider_missing_key_fails_loudly() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "agnes".to_string();
        cfg.llm.agnes.model = "agnes-3.0-flash".to_string();
        cfg.llm.agnes.api_key_env = "WORD_GREMLIN_NONEXISTENT_AGNES_KEY".to_string();
        cfg.llm.agnes.api_key = String::new();
        let sup = SidecarSupervisor::new(cfg);
        let err = sup.preflight_check().expect_err("missing key must fail");
        assert!(err.contains("WORD_GREMLIN_NONEXISTENT_AGNES_KEY"));
    }

    #[test]
    fn agnes_provider_with_key_passes_preflight() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.provider = "agnes".to_string();
        cfg.llm.agnes.model = "agnes-3.0-flash".to_string();
        cfg.llm.agnes.api_key_env = "WORD_GREMLIN_NONEXISTENT_AGNES_KEY".to_string();
        cfg.llm.agnes.api_key = "agnes-test-123".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let pf = sup.preflight_check().expect("inline key should pass");
        assert_eq!(pf.model_path, PathBuf::from("agnes-3.0-flash"));
        assert_eq!(sup.endpoint_base(), "https://apihub.agnes-ai.com/v1");
    }

    #[test]
    fn parse_remote_models_filters_free_variant() {
        let sample = json!({
            "data": [
                { "id": "openai/gpt-4o", "name": "GPT-4o" },
                { "id": "nvidia/nemotron-3-ultra-550b-a55b:free", "name": "Nemotron 3 Ultra (free)" },
                { "id": "google/gemma-4-31b-it:free" },
                { "id": "openrouter/free", "name": "Free Models Router" }
            ]
        });

        let free = parse_remote_models_json(&sample, "openrouter", true, true)
            .expect("free filter should succeed");
        let ids: Vec<&str> = free.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "openrouter/free",
                "google/gemma-4-31b-it:free",
                "nvidia/nemotron-3-ultra-550b-a55b:free",
            ]
        );

        let all = parse_remote_models_json(&sample, "openrouter", false, true)
            .expect("unfiltered list should succeed");
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].id, "openrouter/free");
        assert!(all.iter().any(|m| m.id == "openai/gpt-4o"));
    }

    #[test]
    fn parse_remote_models_filters_non_chat_models() {
        let openai_sample = json!({
            "data": [
                { "id": "gpt-5.4-mini" },
                { "id": "gpt-5.5" },
                { "id": "tts-1" },
                { "id": "whisper-1" },
                { "id": "text-embedding-3-small" },
                { "id": "gpt-image-2" },
                { "id": "gpt-realtime" },
                { "id": "omni-moderation-latest" }
            ]
        });
        let chat = parse_remote_models_json(&openai_sample, "openai", false, true)
            .expect("chat filter should succeed");
        let chat_ids: Vec<&str> = chat.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(chat_ids, vec!["gpt-5.4-mini", "gpt-5.5"]);

        let all = parse_remote_models_json(&openai_sample, "openai", false, false)
            .expect("unfiltered should keep all");
        assert_eq!(all.len(), 8);

        let agnes_sample = json!({
            "data": [
                { "id": "agnes-3.0-flash" },
                { "id": "agnes-image-2.5-flash" },
                { "id": "agnes-video-v2.0" }
            ]
        });
        let agnes_chat = parse_remote_models_json(&agnes_sample, "agnes", false, true)
            .expect("agnes chat filter should succeed");
        let agnes_ids: Vec<&str> = agnes_chat.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(agnes_ids, vec!["agnes-3.0-flash"]);
    }

    #[test]
    fn openai_gpt5_and_o3_use_max_completion_tokens() {
        assert!(uses_max_completion_tokens("openai", "gpt-5.4-mini"));
        assert!(uses_max_completion_tokens("openai", "gpt-6.2-sol"));
        assert!(uses_max_completion_tokens("openai", "o3"));
        assert!(!uses_max_completion_tokens("openai", "gpt-4o-mini"));
        assert!(!uses_max_completion_tokens("openrouter", "openai/gpt-5.4-mini"));

        assert!(is_reasoning_no_temp("openai", "o3"));
        assert!(is_reasoning_no_temp("openai", "o1-mini"));
        assert!(!is_reasoning_no_temp("openai", "gpt-5.4-mini"));
    }
}
