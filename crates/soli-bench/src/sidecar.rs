/*
######################################################
||                                                  ||
||  File:       sidecar.rs                          ||
||  Abstract:   RAII llama-server sidecar guard.    ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Process-isolated `llama-server` sidecar lifecycle with deterministic RAII cleanup.
//!
//! [`LlamaServerGuard`] behaves like a C++ `std::unique_ptr` with a custom process
//! deleter: any early error return, cancellation, or drop terminates the child
//! `llama-server` process so VRAM is never leaked across runs.

use std::net::Ipv4Addr;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Child;
use std::process::Command;
use std::process::Stdio;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;
use std::time::Instant;

use crate::BenchError;
use crate::LOCAL_CTX_TOKENS;
use crate::SIDECAR_POLL_INTERVAL_MS;
use crate::SIDECAR_STARTUP_TIMEOUT_MS;

/// Launch configuration for a dedicated Soli-Bench `llama-server` process.
#[derive(Debug, Clone)]
pub struct LlamaServerConfig {
    /// Absolute path to the `llama-server` executable.
    pub server_exe: PathBuf,
    /// Absolute path to the local `.gguf` model file.
    pub model_path: PathBuf,
    /// Number of layers offloaded to GPU (`--n-gpu-layers`).
    pub n_gpu_layers: u32,
    /// Context window in tokens (`--ctx-size`, defaults to [`LOCAL_CTX_TOKENS`]).
    pub ctx_size: u32,
    /// Deterministic RNG seed passed to `--seed`.
    pub seed: u64,
    /// Startup `/health` timeout in milliseconds.
    pub startup_timeout_ms: u64,
}

impl LlamaServerConfig {
    /// Creates a config with standard `SPEC-WG-SOL-001` defaults.
    #[must_use]
    pub const fn with_defaults(
        server_exe: PathBuf,
        model_path: PathBuf,
        n_gpu_layers: u32,
    ) -> Self {
        Self {
            server_exe,
            model_path,
            n_gpu_layers,
            ctx_size: LOCAL_CTX_TOKENS,
            seed: 42,
            startup_timeout_ms: SIDECAR_STARTUP_TIMEOUT_MS,
        }
    }
}

/// RAII owner of a spawned `llama-server` process bound to an ephemeral loopback port.
#[must_use = "dropping LlamaServerGuard immediately terminates the llama-server process"]
pub struct LlamaServerGuard {
    child: Child,
    port: u16,
}

impl LlamaServerGuard {
    /// Spawns `llama-server` on an ephemeral IPv4 loopback port and polls `GET /health`
    /// until HTTP `200`, cancellation, or `startup_timeout_ms`.
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::SidecarStart`] if the executable or GGUF is missing or fails
    /// to spawn, [`BenchError::RunCancelled`] if `cancel` is set during startup, or
    /// [`BenchError::SidecarStartTimeout`] if `/health` never becomes ready.
    pub fn spawn(cfg: &LlamaServerConfig, cancel: &AtomicBool) -> Result<Self, BenchError> {
        if !cfg.server_exe.is_file() {
            return Err(BenchError::SidecarStart(format!(
                "llama-server executable not found at {}",
                cfg.server_exe.display()
            )));
        }
        if !cfg.model_path.is_file() {
            return Err(BenchError::SidecarStart(format!(
                "GGUF model not found at {}",
                cfg.model_path.display()
            )));
        }

        let port = reserve_loopback_port()?;
        let loopback = Ipv4Addr::LOCALHOST.to_string();
        let mut cmd = Command::new(&cfg.server_exe);
        cmd.arg("--model")
            .arg(&cfg.model_path)
            .arg("--host")
            .arg(&loopback)
            .arg("--port")
            .arg(port.to_string())
            .arg("--n-gpu-layers")
            .arg(cfg.n_gpu_layers.to_string())
            .arg("--ctx-size")
            .arg(cfg.ctx_size.to_string())
            .arg("--seed")
            .arg(cfg.seed.to_string())
            .arg("--jinja")
            .arg("--reasoning")
            .arg("off")
            .arg("--reasoning-budget")
            .arg("0")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd
            .spawn()
            .map_err(|e| BenchError::SidecarStart(format!("failed to spawn llama-server: {e}")))?;

        let mut guard = Self { child, port };
        guard.wait_until_healthy(cfg.startup_timeout_ms, cancel)?;
        Ok(guard)
    }

    /// Returns the loopback base URL for this sidecar instance.
    #[must_use]
    pub fn base_url(&self) -> String {
        let host = Ipv4Addr::LOCALHOST;
        format!("{}://{host}:{}", "http", self.port)
    }

    /// Returns the OS process ID of the managed `llama-server` child.
    #[must_use]
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    fn wait_until_healthy(
        &mut self,
        startup_timeout_ms: u64,
        cancel: &AtomicBool,
    ) -> Result<(), BenchError> {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_millis(500))
            .build()
            .map_err(|e| BenchError::SidecarStart(format!("health client init failed: {e}")))?;

        let health_url = format!("{}/health", self.base_url());
        let deadline = Instant::now() + Duration::from_millis(startup_timeout_ms);

        while Instant::now() < deadline {
            if cancel.load(Ordering::Relaxed) {
                return Err(BenchError::RunCancelled("sidecar_startup".to_string()));
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                return Err(BenchError::SidecarStart(format!(
                    "llama-server exited prematurely with status {status}"
                )));
            }
            if let Ok(resp) = client.get(&health_url).send()
                && resp.status().is_success()
            {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(SIDECAR_POLL_INTERVAL_MS));
        }

        Err(BenchError::SidecarStartTimeout(startup_timeout_ms))
    }
}

impl Drop for LlamaServerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn reserve_loopback_port() -> Result<u16, BenchError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .map_err(|e| BenchError::SidecarStart(format!("failed to bind ephemeral port: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| BenchError::SidecarStart(format!("failed to read bound port: {e}")))?
        .port();
    drop(listener);
    Ok(port)
}
