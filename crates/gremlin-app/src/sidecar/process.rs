/*
######################################################
||                                                  ||
||  File:       process.rs                          ||
||  Abstract:   llama-server process runner.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Local `llama-server` process lifecycle and GGUF validation.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::{AppConfig, resolve_data_dir};
use crate::job_object::assign_child_to_daemon_job;
use crate::logging::read_tail_lines;
use crate::sidecar::{
    RunningSidecar, SidecarError, SidecarPreflight, SidecarStatus, SidecarSupervisor,
    silent_command,
};

const GGUF_MAGIC: &[u8; 4] = b"GGUF";

/// Flags managed exclusively by Word Gremlin's sidecar supervisor.
const MANAGED_LLAMA_FLAGS: &[&str] = &[
    "--host",
    "--port",
    "-m",
    "--model",
    "--api-key",
    "--api-key-file",
    "--ssl-key-file",
    "--ssl-cert-file",
];

/// Parses a user-supplied `llama-server` extra-arguments string into CLI tokens
/// using quote-aware splitting (without invoking a shell) and rejects flags managed
/// by Word Gremlin.
///
/// # Errors
///
/// Returns [`SidecarError::InvalidInput`] if quotes are unclosed or a managed flag is specified.
pub fn parse_extra_llama_args(raw: &str) -> Result<Vec<String>, SidecarError> {
    let tokens = tokenize_extra_args(raw)?;
    for token in &tokens {
        validate_extra_llama_flag(token)?;
    }
    Ok(tokens)
}

fn tokenize_extra_args(raw: &str) -> Result<Vec<String>, SidecarError> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('"') if ch == '\\' && matches!(chars.peek(), Some('"' | '\\')) => {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            }
            Some(_) => current.push(ch),
            None if ch.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut current));
                    in_token = false;
                }
            }
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                in_token = true;
            }
            None => {
                current.push(ch);
                in_token = true;
            }
        }
    }

    if quote.is_some() {
        return Err(SidecarError::InvalidInput(
            "Unclosed quote in extra llama-server args".to_string(),
        ));
    }
    if in_token {
        tokens.push(current);
    }
    Ok(tokens)
}

fn validate_extra_llama_flag(token: &str) -> Result<(), SidecarError> {
    let flag = token.split('=').next().unwrap_or(token);
    if MANAGED_LLAMA_FLAGS.contains(&flag) {
        return Err(SidecarError::InvalidInput(format!(
            "Flag '{flag}' is managed by Word Gremlin and cannot be set in Extra Args"
        )));
    }
    Ok(())
}

/// Validate that a file exists, is at least 1 MB, and begins with GGUF magic bytes.
///
/// # Errors
///
/// Returns an error if `path` cannot be opened/read, is smaller than 1 MB, or lacks the `GGUF` header.
pub fn validate_gguf_file(path: &Path) -> Result<(), SidecarError> {
    let meta = fs::metadata(path).map_err(|source| SidecarError::Io {
        context: format!("Model file {} not accessible", path.display()),
        source,
    })?;
    if meta.len() < 1_000_000 {
        return Err(SidecarError::InvalidInput(format!(
            "Model file {} is too small ({} bytes) to be a valid GGUF",
            path.display(),
            meta.len()
        )));
    }
    let mut f = File::open(path).map_err(|source| SidecarError::Io {
        context: format!("Failed to open model {}", path.display()),
        source,
    })?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)
        .map_err(|source| SidecarError::Io {
            context: format!("Failed to read GGUF header from {}", path.display()),
            source,
        })?;
    if &magic != GGUF_MAGIC {
        return Err(SidecarError::InvalidInput(format!(
            "Invalid GGUF magic bytes in {}: expected GGUF",
            path.display()
        )));
    }
    Ok(())
}

/// Resolve `server_exe`, `n_gpu_layers`, and `models_dir` strictly from `AppConfig.llm` (or env override).
///
/// # Errors
///
/// Returns an error if `active_backend` is missing or the resolved `llama-server` executable or `models_dir` does not exist.
pub fn resolve_server_from_app_config(
    cfg: &AppConfig,
) -> Result<(PathBuf, u32, PathBuf), SidecarError> {
    let (server_exe, n_gpu_layers) = cfg.llm.resolved_server_exe()?;
    if !server_exe.is_file() {
        return Err(SidecarError::NotFound(format!(
            "Configured llama-server for backend '{}' not found at: {}",
            cfg.llm.active_backend,
            server_exe.display()
        )));
    }
    let models_dir = cfg.llm.resolved_models_dir();
    if !models_dir.is_dir() {
        return Err(SidecarError::NotFound(format!(
            "Configured llm.models_dir not found at: {}",
            models_dir.display()
        )));
    }
    Ok((server_exe, n_gpu_layers, models_dir))
}

/// Resolve the exact configured `.gguf` model in `models_dir` without falling back to other models.
///
/// # Errors
///
/// Returns an error if the model file is missing or fails [`validate_gguf_file`].
pub fn resolve_exact_model_path(
    models_dir: &Path,
    configured_filename: &str,
) -> Result<PathBuf, SidecarError> {
    let model_path = models_dir.join(configured_filename);
    if !model_path.is_file() {
        return Err(SidecarError::NotFound(format!(
            "Configured model '{}' missing at {}. Download or select a model in Settings -> LLM & Models.",
            configured_filename,
            model_path.display()
        )));
    }
    validate_gguf_file(&model_path)?;
    Ok(model_path)
}

impl SidecarSupervisor {
    /// Validates the active LLM provider configuration and materializes runtime MCP config if enabled.
    ///
    /// # Errors
    ///
    /// Returns an error if reading config fails, remote credentials/URL/model are invalid,
    /// local backend/model paths are missing or invalid, or `llm.provider` is unknown.
    pub fn preflight_check(&self) -> Result<SidecarPreflight, SidecarError> {
        let cfg = self.config_snapshot()?;
        let mcp_config_path = self.materialize_mcp_if_enabled(&cfg)?;

        if let Some((prov_name, remote)) = cfg.llm.active_remote_config() {
            let _ = remote.resolve_api_key()?;
            let base = remote.base_url.trim();
            if !(base.starts_with("http://") || base.starts_with("https://")) {
                return Err(SidecarError::InvalidInput(format!(
                    "Invalid llm.{prov_name}.base_url '{base}': must start with http:// or https://"
                )));
            }
            if remote.model.trim().is_empty() {
                return Err(SidecarError::InvalidInput(format!(
                    "llm.{prov_name}.model must not be empty"
                )));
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

        Err(SidecarError::InvalidInput(format!(
            "Unknown llm.provider '{}' (expected 'local', 'openrouter', 'agnes', or 'gemini')",
            cfg.llm.provider.trim().to_ascii_lowercase()
        )))
    }

    /// Updates the `last_active` timestamp on the running `llama-server` child, if any.
    pub fn touch_activity(&self) {
        if let Ok(mut guard) = self.state.lock()
            && let Some(running) = guard.as_mut()
        {
            running.last_active = Instant::now();
        }
    }

    /// Probes the local `llama-server` `/health` endpoint and returns `true` when it responds with 2xx.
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

    /// Returns the cached preflight outcome, computing it once until invalidated by config changes (`WG-PAT-008`).
    pub(crate) fn cached_preflight_summary(&self) -> Result<(), String> {
        if let Ok(guard) = self.cached_preflight.lock()
            && let Some(cached) = guard.as_ref()
        {
            return cached.clone();
        }
        let result = self
            .preflight_check()
            .map(|_| ())
            .map_err(|e| e.to_string());
        if let Ok(mut guard) = self.cached_preflight.lock() {
            *guard = Some(result.clone());
        }
        result
    }

    /// Returns the current [`SidecarStatus`], including process liveness, health, and cached preflight state.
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
                    preflight_error: Some(e.to_string()),
                };
            }
        };
        let preflight = self.cached_preflight_summary();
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
            let Ok(mut guard) = self.state.lock() else {
                return SidecarStatus {
                    running: false,
                    healthy: false,
                    model_name: cfg.llm.model_filename.clone(),
                    endpoint: self.endpoint_base(),
                    idle_seconds: None,
                    preflight_ok: preflight.is_ok(),
                    preflight_error: preflight.err(),
                };
            };
            inspect_running_sidecar(&mut guard, &cfg.llm.model_filename)
        };

        let healthy = running && self.check_health().await;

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

    /// Ensures the active LLM provider is ready, lazily spawning `llama-server` and waiting for `/health` if local.
    ///
    /// # Errors
    ///
    fn build_llama_server_command(
        preflight: &SidecarPreflight,
        cfg: &AppConfig,
        extra_args: &[String],
        log_file: File,
        err_file: File,
    ) -> Command {
        let is_cpu_only = preflight.n_gpu_layers == 0;
        let ubatch_size = if is_cpu_only { "256" } else { "512" };
        let reasoning_mode = if cfg.llm.thinking_enabled && cfg.llm.reasoning_budget > 0 {
            "auto"
        } else {
            "off"
        };
        let reasoning_budget = if cfg.llm.thinking_enabled {
            cfg.llm.reasoning_budget.to_string()
        } else {
            "0".to_string()
        };

        let mut cmd = silent_command(&preflight.server_exe);
        cmd.args([
            "--host",
            &cfg.llm.host,
            "--port",
            &cfg.llm.port.to_string(),
            "-c",
            &cfg.llm.ctx_size.max(8192).to_string(),
            "-np",
            "1",
            "-b",
            "2048",
            "-ub",
            ubatch_size,
            "-fa",
            "on",
            "--jinja",
            "--reasoning",
            reasoning_mode,
            "--reasoning-budget",
            &reasoning_budget,
            "--n-gpu-layers",
            &preflight.n_gpu_layers.to_string(),
        ])
        .arg("-m")
        .arg(&preflight.model_path)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(err_file));

        if is_cpu_only {
            let phys_cores = num_cpus::get_physical().max(1);
            cmd.arg("-t").arg(phys_cores.to_string());
        }
        if let Some(ref mcp_cfg) = preflight.mcp_config_path {
            cmd.arg("--mcp-servers-config").arg(mcp_cfg);
        }
        if !extra_args.is_empty() {
            cmd.args(extra_args);
        }
        cmd
    }

    /// Returns an error if LLM inference is disabled, preflight fails, spawning `llama-server` fails,
    /// the child exits prematurely, or `/health` does not succeed within 60 seconds.
    pub async fn ensure_started(&self) -> Result<(), SidecarError> {
        let cfg = self.config_snapshot()?;
        if !cfg.llm.enabled {
            return Err(SidecarError::Disabled(
                "LLM inference is disabled in config".to_string(),
            ));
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
        let extra_args = parse_extra_llama_args(&cfg.llm.extra_args)?;
        let model_name = preflight
            .model_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&cfg.llm.model_filename)
            .to_string();

        let log_path = resolve_data_dir().join("llama-server.log");
        let log_file = File::create(&log_path).map_err(|source| SidecarError::Io {
            context: format!("Failed to create {}", log_path.display()),
            source,
        })?;
        let err_file = log_file.try_clone().map_err(|source| SidecarError::Io {
            context: "Failed to clone log handle".to_string(),
            source,
        })?;

        let mut cmd =
            Self::build_llama_server_command(&preflight, &cfg, &extra_args, log_file, err_file);
        let child = cmd.spawn().map_err(|source| SidecarError::Io {
            context: "Failed to spawn llama-server".to_string(),
            source,
        })?;
        assign_child_to_daemon_job(&child);

        {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| SidecarError::LockPoisoned("state"))?;
            *guard = Some(RunningSidecar {
                child,
                last_active: Instant::now(),
                model_name,
            });
        }

        for _ in 0..120 {
            self.check_child_alive(&log_path, cfg.llm.port.get())?;
            if self.check_health().await {
                self.touch_activity();
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }

        self.stop();
        Err(SidecarError::Process(format!(
            "llama-server did not become healthy within 60 seconds (see {})",
            log_path.display()
        )))
    }

    /// Terminates any running `llama-server` child process and closes all pooled MCP stdio sessions.
    pub fn stop(&self) {
        let victim = self.state.lock().ok().and_then(|mut guard| guard.take());
        if let Some(running) = victim {
            terminate_sidecar_child(running, "stop");
        }
        self.mcp_pool.close_all();
    }

    /// Terminates the `llama-server` child and idle MCP sessions if they have been idle for at least `ttl`.
    pub fn reap_if_idle(&self, ttl: Duration) -> bool {
        let idle_unload_enabled = self
            .config
            .lock()
            .is_ok_and(|cfg| cfg.llm.idle_unload_enabled);
        if !idle_unload_enabled {
            return false;
        }
        let victim = self.state.lock().ok().and_then(|mut guard| {
            let is_idle = guard
                .as_ref()
                .is_some_and(|running| running.last_active.elapsed() >= ttl);
            if is_idle { guard.take() } else { None }
        });
        let reaped_sidecar = if let Some(running) = victim {
            terminate_sidecar_child(running, "idle reap");
            tracing::info!("Reaped idle llama-server sidecar");
            true
        } else {
            false
        };
        let reaped_mcp = self.mcp_pool.reap_idle(ttl) > 0;
        reaped_sidecar || reaped_mcp
    }
}

fn inspect_running_sidecar(
    guard: &mut Option<RunningSidecar>,
    default_model: &str,
) -> (bool, String, Option<u64>) {
    let Some(proc_state) = guard.as_mut() else {
        return (false, default_model.to_string(), None);
    };
    if matches!(proc_state.child.try_wait(), Ok(Some(_))) {
        *guard = None;
        return (false, default_model.to_string(), None);
    }
    (
        true,
        proc_state.model_name.clone(),
        Some(proc_state.last_active.elapsed().as_secs()),
    )
}

fn terminate_sidecar_child(mut running: RunningSidecar, context: &str) {
    if let Err(err) = running.child.kill()
        && err.kind() != std::io::ErrorKind::InvalidInput
    {
        tracing::warn!(error = %err, "Failed to kill llama-server during {context}");
    }
    if let Err(err) = running.child.wait() {
        tracing::warn!(error = %err, "Failed to wait on llama-server during {context}");
    }
}

impl SidecarSupervisor {
    fn check_child_alive(&self, log_path: &Path, port: u16) -> Result<(), SidecarError> {
        let Ok(mut guard) = self.state.lock() else {
            return Ok(());
        };
        let Some(running) = guard.as_mut() else {
            return Ok(());
        };
        let Ok(Some(status)) = running.child.try_wait() else {
            return Ok(());
        };
        *guard = None;
        let tail = read_tail_lines(log_path, 6, 64 * 1024)
            .unwrap_or_default()
            .join(" | ");
        Err(SidecarError::Process(format!(
            "llama-server exited ({status}) on port {port}: {tail}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use tempfile::TempDir;

    #[test]
    fn validate_gguf_file_checks_magic_and_size() {
        let dir = TempDir::new().expect("tempdir");

        let missing = dir.path().join("missing.gguf");
        assert!(matches!(
            validate_gguf_file(&missing),
            Err(SidecarError::Io { .. })
        ));

        let truncated = dir.path().join("tiny.gguf");
        fs::write(&truncated, b"GG").expect("write tiny");
        assert!(matches!(
            validate_gguf_file(&truncated),
            Err(SidecarError::InvalidInput(_))
        ));

        let bad_magic = dir.path().join("bad.gguf");
        let mut bad_bytes = b"NOT_".to_vec();
        bad_bytes.resize(1_000_000, 0);
        fs::write(&bad_magic, bad_bytes).expect("write bad");
        assert!(matches!(
            validate_gguf_file(&bad_magic),
            Err(SidecarError::InvalidInput(_))
        ));

        let valid = dir.path().join("ok.gguf");
        let mut bytes = b"GGUF".to_vec();
        bytes.resize(1_000_000, 0);
        fs::write(&valid, bytes).expect("write valid");
        validate_gguf_file(&valid).expect("valid gguf header should pass");
    }

    #[tokio::test]
    async fn preflight_and_ensure_started_fail_when_disabled_or_unknown_provider() {
        let mut cfg = AppConfig::load(None).expect("load default config");
        cfg.llm.enabled = false;
        let sup = SidecarSupervisor::new(cfg.clone());
        assert!(matches!(
            sup.ensure_started().await,
            Err(SidecarError::Disabled(_))
        ));

        cfg.llm.enabled = true;
        cfg.llm.provider = "unknown_provider".to_string();
        let sup2 = SidecarSupervisor::new(cfg);
        assert!(matches!(
            sup2.preflight_check(),
            Err(SidecarError::InvalidInput(_))
        ));
    }

    #[test]
    fn parse_extra_llama_args_handles_quotes_windows_paths_and_blocks_managed_flags() {
        assert_eq!(
            parse_extra_llama_args("   ").expect("empty"),
            Vec::<String>::new()
        );

        let sample = "-ctk q8_0 -ctv q8_0 --chat-template-kwargs '{\"enable_thinking\":false}' --lora \"C:\\My Models\\adapter.gguf\"";
        let parsed = parse_extra_llama_args(sample).expect("valid extra args");
        assert_eq!(
            parsed,
            vec![
                "-ctk",
                "q8_0",
                "-ctv",
                "q8_0",
                "--chat-template-kwargs",
                "{\"enable_thinking\":false}",
                "--lora",
                "C:\\My Models\\adapter.gguf",
            ]
        );

        assert!(matches!(
            parse_extra_llama_args("--lora \"unclosed"),
            Err(SidecarError::InvalidInput(_))
        ));
        for blocked in [
            "--port 9000",
            "--port=9000",
            "--host 0.0.0.0",
            "-m other.gguf",
            "--model=other.gguf",
            "--api-key secret",
            "--ssl-cert-file cert.pem",
        ] {
            assert!(
                matches!(
                    parse_extra_llama_args(blocked),
                    Err(SidecarError::InvalidInput(_))
                ),
                "expected '{blocked}' to be rejected"
            );
        }
    }
}
