/*
######################################################
||                                                  ||
||  File:       process.rs                          ||
||  Abstract:   llama-server process runner.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Local `llama-server` process lifecycle and GGUF validation.

use crate::config::{resolve_data_dir, AppConfig};
use crate::sidecar::{
    silent_command, RunningSidecar, SidecarPreflight, SidecarStatus, SidecarSupervisor,
};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

const GGUF_MAGIC: &[u8; 4] = b"GGUF";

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
    let mut f =
        File::open(path).map_err(|e| format!("Failed to open model {}: {e}", path.display()))?;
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
pub fn resolve_exact_model_path(
    models_dir: &Path,
    configured_filename: &str,
) -> Result<PathBuf, String> {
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

impl SidecarSupervisor {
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
            "Unknown llm.provider '{}' (expected 'local', 'openrouter', 'agnes', or 'gemini')",
            cfg.llm.provider.trim().to_ascii_lowercase()
        ))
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
        match self
            .http
            .get(&url)
            .timeout(Duration::from_secs(2))
            .send()
            .await
        {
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
        self.mcp_pool.close_all();
    }

    pub fn reap_if_idle(&self, ttl: Duration) -> bool {
        let mut reaped_sidecar = false;
        if let Ok(mut guard) = self.state.lock() {
            if let Some(running) = guard.as_ref() {
                if running.last_active.elapsed() >= ttl {
                    if let Some(mut victim) = guard.take() {
                        let _ = victim.child.kill();
                        let _ = victim.child.wait();
                        tracing::info!("Reaped idle llama-server sidecar");
                        reaped_sidecar = true;
                    }
                }
            }
        }
        let reaped_mcp = self.mcp_pool.reap_idle(ttl) > 0;
        reaped_sidecar || reaped_mcp
    }
}
