use crate::config::{resolve_data_dir, resolve_repo_root, AppConfig, ServerConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
pub struct ChatReply {
    pub content: String,
    pub used_mcp_tools: bool,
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

/// Resolve `server_exe`, `n_gpu_layers`, and `models_dir` strictly from `server_config.json`.
pub fn resolve_server_from_config(server_config_path: &Path) -> Result<(PathBuf, u32, PathBuf), String> {
    let sc = ServerConfig::load(server_config_path)?;
    let backend = sc.active_backend_config()?;
    let server_exe = PathBuf::from(&backend.server_exe);
    if !server_exe.is_file() {
        return Err(format!(
            "Configured llama-server for backend '{}' not found at: {}",
            sc.active_backend,
            server_exe.display()
        ));
    }
    let models_dir = PathBuf::from(&sc.models_dir);
    if !models_dir.is_dir() {
        return Err(format!(
            "Configured models_dir not found at: {}",
            models_dir.display()
        ));
    }
    Ok((server_exe, backend.n_gpu_layers, models_dir))
}

/// Resolve the exact configured `.gguf` model in `models_dir` without falling back to other models.
pub fn resolve_exact_model_path(models_dir: &Path, configured_filename: &str) -> Result<PathBuf, String> {
    let model_path = models_dir.join(configured_filename);
    if !model_path.is_file() {
        return Err(format!(
            "Configured model '{}' missing at {}. Run: python scripts/fetch_models.py",
            configured_filename,
            model_path.display()
        ));
    }
    validate_gguf_file(&model_path)?;
    Ok(model_path)
}

/// Materialize `mcp_servers.runtime.json` with resolved `gremlin-mcp-tools` binary and `${USER_DATA_DIR}`.
pub fn materialize_mcp_config(
    template_path: &Path,
    data_dir: &Path,
    out_path: &Path,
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
    let repo_root = resolve_repo_root();
    let candidates = [
        repo_root.join("target").join("release").join(bin_name),
        repo_root.join("target").join("debug").join(bin_name),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let sibling = parent.join(bin_name);
            if sibling.is_file() {
                return Some(sibling);
            }
        }
    }
    None
}

struct RunningSidecar {
    child: Child,
    last_active: Instant,
    model_name: String,
}

pub struct SidecarSupervisor {
    config: AppConfig,
    state: Mutex<Option<RunningSidecar>>,
    http: reqwest::Client,
}

impl SidecarSupervisor {
    pub fn new(config: AppConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            config,
            state: Mutex::new(None),
            http,
        }
    }

    pub fn endpoint_base(&self) -> String {
        format!("http://{}:{}", self.config.llm.host, self.config.llm.port)
    }

    pub fn preflight_check(&self) -> Result<SidecarPreflight, String> {
        let sc_path = Path::new(&self.config.llm.server_config_path);
        let resolved_sc = if sc_path.is_absolute() {
            sc_path.to_path_buf()
        } else {
            resolve_repo_root().join(sc_path)
        };

        let (server_exe, n_gpu_layers, models_dir) = resolve_server_from_config(&resolved_sc)?;
        let model_path = resolve_exact_model_path(&models_dir, &self.config.llm.model_filename)?;

        let mcp_config_path = if self.config.mcp.enabled {
            let template = resolve_repo_root().join(&self.config.mcp.config_path);
            if !template.is_file() {
                return Err(format!(
                    "MCP enabled in config, but template not found at {}",
                    template.display()
                ));
            }
            let data_dir = resolve_data_dir();
            let runtime_out = data_dir.join("mcp_servers.runtime.json");
            Some(materialize_mcp_config(&template, &data_dir, &runtime_out)?)
        } else {
            None
        };

        Ok(SidecarPreflight {
            server_exe,
            n_gpu_layers,
            model_path,
            mcp_config_path,
        })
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
        let preflight = self.preflight_check();
        let (running, model_name, idle_seconds) = {
            let mut guard = match self.state.lock() {
                Ok(g) => g,
                Err(_) => {
                    return SidecarStatus {
                        running: false,
                        healthy: false,
                        model_name: self.config.llm.model_filename.clone(),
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
                        (false, self.config.llm.model_filename.clone(), None)
                    }
                    _ => (
                        true,
                        proc_state.model_name.clone(),
                        Some(proc_state.last_active.elapsed().as_secs()),
                    ),
                }
            } else {
                (false, self.config.llm.model_filename.clone(), None)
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
        if !self.config.llm.enabled {
            return Err("Local LLM sidecar is disabled in config".to_string());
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
            .unwrap_or(&self.config.llm.model_filename)
            .to_string();

        let mut cmd = Command::new(&preflight.server_exe);
        cmd.arg("--host")
            .arg(&self.config.llm.host)
            .arg("--port")
            .arg(self.config.llm.port.to_string())
            .arg("-m")
            .arg(&preflight.model_path)
            .arg("-c")
            .arg(self.config.llm.ctx_size.to_string())
            .arg("--n-gpu-layers")
            .arg(preflight.n_gpu_layers.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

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
            if self.check_health().await {
                self.touch_activity();
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        self.stop();
        Err("llama-server did not become healthy within 30 seconds".to_string())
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

    pub async fn chat_completion(
        &self,
        prompt: &str,
        system_prompt: &str,
    ) -> Result<ChatReply, String> {
        self.ensure_started().await?;
        self.touch_activity();

        let url = format!("{}/v1/chat/completions", self.endpoint_base());
        let body = json!({
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": prompt }
            ],
            "temperature": 0.3,
            "max_tokens": 384
        });

        let resp = self
            .http
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("llama-server chat request failed: {e}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            return Err(format!("llama-server returned {status}: {txt}"));
        }

        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("Invalid JSON from llama-server: {e}"))?;
        self.touch_activity();

        let content = val["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_string();
        let used_mcp_tools = val["choices"][0]["message"]["tool_calls"]
            .as_array()
            .map(|a| !a.is_empty())
            .unwrap_or(false);

        Ok(ChatReply {
            content,
            used_mcp_tools,
        })
    }
}

pub fn spawn_idle_reaper(supervisor: Arc<SidecarSupervisor>, ttl_seconds: u64) {
    let ttl = Duration::from_secs(ttl_seconds.max(10));
    tokio::spawn(async move {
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
        let cfg = AppConfig::load(None).expect("default config should load");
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
        cfg.llm.model_filename = "NonExistent-Model-Q4_K_M.gguf".to_string();
        let sup = SidecarSupervisor::new(cfg);
        let res = sup.preflight_check();
        assert!(res.is_err());
        let err = res.expect_err("should fail loudly");
        assert!(err.contains("NonExistent-Model-Q4_K_M.gguf"));
    }

    #[test]
    fn missing_server_config_fails_loudly() {
        let mut cfg = AppConfig::load(None).expect("default config should load");
        cfg.llm.server_config_path = ".word-gremlin/models/does_not_exist.json".to_string();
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
}
