/*
######################################################
||                                                  ||
||  File:       gec_worker.rs                       ||
||  Abstract:   Out-of-process GEC worker client.   ||
||  Date:       12/27/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Host-side supervisor and framed-stdio IPC client for the out-of-process
//! `wg-gec-worker` Ettin-68M GEC sidecar (`SPEC-WG-GEC-IMPL-001`).
//!
//! Binds the child process to the Windows Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`),
//! enforces the `250 ms` per-request inference deadline, transparently respawns after
//! `300 s` idle auto-exit, and tears down cleanly so host idle RSS stays `<= 65 MiB`.

use std::io::{BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use gremlin_protocol::gec::{
    DEFAULT_IDLE_UNLOAD_SEC, DEFAULT_INFERENCE_TIMEOUT_MS, DEFAULT_INTRA_OP_THREADS,
    GecWorkerRequest, GecWorkerResponse, read_frame, write_frame,
};
use thiserror::Error;

use crate::job_object::assign_child_to_daemon_job;

const WORKER_BIN_STEM: &str = "wg-gec-worker";
const WORKER_EXE_ENV: &str = "WORD_GREMLIN_GEC_WORKER_EXE";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const CRASH_COOLDOWN: Duration = Duration::from_secs(10);

/// Recoverable errors returned while spawning or querying `wg-gec-worker`.
#[derive(Debug, Error)]
pub enum GecWorkerError {
    /// `wg-gec-worker` executable could not be located next to the host binary.
    #[error("ERR_RUNTIME_UNAVAILABLE: wg-gec-worker binary not found")]
    BinaryMissing,
    /// Failed to spawn or initialize `wg-gec-worker`.
    #[error("ERR_RUNTIME_UNAVAILABLE: failed to start wg-gec-worker: {0}")]
    SpawnFailed(String),
    /// Worker exceeded the hard per-request inference deadline (`250 ms`).
    #[error("ERR_INFERENCE_TIMEOUT: wg-gec-worker exceeded {0} ms deadline")]
    Timeout(u64),
    /// Worker exited unexpectedly or closed its stdout pipe.
    #[error("ERR_WORKER_CRASH: wg-gec-worker terminated unexpectedly: {0}")]
    Crashed(String),
    /// Worker is in post-crash backoff cooldown.
    #[error("ERR_WORKER_CRASH: wg-gec-worker in crash backoff cooldown")]
    InCooldown,
    /// Framed IPC read/write failure.
    #[error("wg-gec-worker IPC error: {0}")]
    Protocol(String),
}

/// Locates the `wg-gec-worker` executable next to the current host binary (or via
/// `WORD_GREMLIN_GEC_WORKER_EXE` override).
#[must_use]
pub fn resolve_worker_exe() -> Option<PathBuf> {
    if let Ok(raw) = std::env::var(WORKER_EXE_ENV) {
        let candidate = PathBuf::from(raw.trim());
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let bin_name = format!("{WORKER_BIN_STEM}{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(&bin_name);
        if sibling.is_file() {
            return Some(sibling);
        }
        // Support `cargo test` binaries located inside `target/<profile>/deps/`.
        if dir.file_name().and_then(|n| n.to_str()) == Some("deps")
            && let Some(parent) = dir.parent()
        {
            let target_bin = parent.join(&bin_name);
            if target_bin.is_file() {
                return Some(target_bin);
            }
        }
    }

    None
}

/// Active handle to a running `wg-gec-worker` child process.
pub struct GecWorkerClient {
    child: Child,
    stdin: Option<BufWriter<ChildStdin>>,
    rx: Receiver<Result<Option<GecWorkerResponse>, String>>,
    next_id: u64,
    cold_load_ms: f64,
}

impl GecWorkerClient {
    /// Spawns `wg-gec-worker` for `model_dir` and waits for its startup readiness frame.
    ///
    /// # Errors
    ///
    /// Returns [`GecWorkerError`] if the binary is missing, fails to spawn, or fails
    /// bundle checksum/ONNX initialization before emitting the readiness frame.
    pub fn spawn(
        model_dir: &Path,
        ort_dll: Option<&Path>,
        idle_timeout_sec: u64,
        intra_threads: usize,
    ) -> Result<Self, GecWorkerError> {
        let exe = resolve_worker_exe().ok_or(GecWorkerError::BinaryMissing)?;
        let mut cmd = Command::new(&exe);
        cmd.arg("--model-dir")
            .arg(model_dir)
            .arg("--idle-timeout-sec")
            .arg(idle_timeout_sec.to_string())
            .arg("--intra-threads")
            .arg(intra_threads.to_string())
            .env("OMP_NUM_THREADS", intra_threads.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());

        if let Some(dll) = ort_dll {
            cmd.arg("--ort-dll").arg(dll);
        }

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .map_err(|err| GecWorkerError::SpawnFailed(err.to_string()))?;
        assign_child_to_daemon_job(&child);

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| GecWorkerError::SpawnFailed("stdin pipe unavailable".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GecWorkerError::SpawnFailed("stdout pipe unavailable".to_string()))?;

        let (tx, rx) = mpsc::channel::<Result<Option<GecWorkerResponse>, String>>();
        thread::spawn(move || stdout_reader_loop(stdout, &tx));

        let ready = wait_for_readiness_frame(&mut child, &rx)?;

        Ok(Self {
            child,
            stdin: Some(BufWriter::new(stdin)),
            rx,
            next_id: 1,
            cold_load_ms: ready.elapsed_ms,
        })
    }

    /// Returns the measured cold-load duration reported by the worker at startup.
    #[must_use]
    pub const fn cold_load_ms(&self) -> f64 {
        self.cold_load_ms
    }

    /// Returns `true` if the underlying child process has already exited.
    pub fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    /// Sends one inference request and waits up to `timeout` for the matching response.
    ///
    /// # Errors
    ///
    /// Returns [`GecWorkerError::Timeout`] if the worker does not respond before `timeout`,
    /// or [`GecWorkerError::Crashed`] / [`GecWorkerError::Protocol`] on pipe failure.
    pub fn predict(
        &mut self,
        text: &str,
        words: Option<Vec<String>>,
        max_tokens: Option<usize>,
        timeout: Duration,
    ) -> Result<GecWorkerResponse, GecWorkerError> {
        let req_id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);

        let req = GecWorkerRequest {
            id: req_id,
            text: text.to_string(),
            words,
            max_passes: 1,
            max_tokens,
            shutdown: false,
            set_idle_timeout_sec: None,
        };

        let Some(writer) = self.stdin.as_mut() else {
            return Err(GecWorkerError::Crashed("worker stdin closed".to_string()));
        };
        if let Err(err) = write_frame(writer, &req) {
            return Err(GecWorkerError::Crashed(err.to_string()));
        }

        match self.rx.recv_timeout(timeout) {
            Ok(Ok(Some(resp))) if resp.id == req_id => Ok(resp),
            Ok(Ok(Some(resp))) => Err(GecWorkerError::Protocol(format!(
                "response id mismatch: expected {req_id}, got {}",
                resp.id
            ))),
            Ok(Ok(None)) => Err(GecWorkerError::Crashed(
                "worker closed stdout before replying".to_string(),
            )),
            Ok(Err(err)) => Err(GecWorkerError::Protocol(err)),
            Err(RecvTimeoutError::Timeout) => {
                Err(GecWorkerError::Timeout(timeout.as_millis() as u64))
            }
            Err(RecvTimeoutError::Disconnected) => Err(GecWorkerError::Crashed(
                "worker stdout disconnected".to_string(),
            )),
        }
    }

    /// Updates the worker's idle auto-exit timeout in-place without reloading the model.
    pub fn set_idle_timeout_sec(&mut self, idle_timeout_sec: u64) {
        let req_id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let Some(writer) = self.stdin.as_mut() else {
            return;
        };
        let req = GecWorkerRequest {
            id: req_id,
            text: String::new(),
            words: None,
            max_passes: 1,
            max_tokens: None,
            shutdown: false,
            set_idle_timeout_sec: Some(idle_timeout_sec),
        };
        if write_frame(writer, &req).is_ok() {
            let _ = self.rx.recv_timeout(Duration::from_millis(250));
        }
    }

    /// Requests a graceful shutdown and reaps the child process cleanly.
    pub fn shutdown(&mut self) {
        if let Some(mut writer) = self.stdin.take() {
            let req = GecWorkerRequest {
                id: self.next_id,
                text: String::new(),
                words: None,
                max_passes: 1,
                max_tokens: None,
                shutdown: true,
                set_idle_timeout_sec: None,
            };
            let _ = write_frame(&mut writer, &req);
            drop(writer);
        }
        let _ = self.rx.recv_timeout(Duration::from_millis(250));
        if !self.has_exited() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

impl Drop for GecWorkerClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Options for a single supervised [`GecWorkerSupervisor::predict`] call.
pub struct GecPredictOptions<'a> {
    /// Directory containing the validated `ettin-gec-int8` bundle.
    pub model_dir: &'a Path,
    /// Optional explicit path to `onnxruntime.dll`.
    pub ort_dll: Option<&'a Path>,
    /// Optional pre-tokenized word sequence.
    pub words: Option<Vec<String>>,
    /// Optional subword truncation limit (`128` nominal, `256` max).
    pub max_tokens: Option<usize>,
    /// Optional override for the `250 ms` per-request inference deadline.
    pub timeout: Option<Duration>,
}

/// Lazy-spawning, crash-resilient host supervisor for `wg-gec-worker`.
///
/// Retains `0 B` of ONNX memory while unloaded or after the worker exits on idle timeout.
pub struct GecWorkerSupervisor {
    client: Option<GecWorkerClient>,
    model_dir: Option<PathBuf>,
    ort_dll: Option<PathBuf>,
    idle_timeout_sec: u64,
    cooldown_until: Option<Instant>,
}

impl Default for GecWorkerSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl GecWorkerSupervisor {
    /// Creates an unloaded supervisor retaining `0 B` of worker memory.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            client: None,
            model_dir: None,
            ort_dll: None,
            idle_timeout_sec: DEFAULT_IDLE_UNLOAD_SEC,
            cooldown_until: None,
        }
    }

    /// Returns `true` if a live `wg-gec-worker` child process is currently running.
    pub fn is_running(&mut self) -> bool {
        if let Some(client) = self.client.as_mut() {
            if client.has_exited() {
                self.client = None;
                return false;
            }
            return true;
        }
        false
    }

    /// Returns the measured cold-load time of the active worker, if running.
    #[must_use]
    pub fn cold_load_ms(&self) -> Option<f64> {
        self.client.as_ref().map(GecWorkerClient::cold_load_ms)
    }

    /// Ensures `wg-gec-worker` is running for `model_dir` with `idle_timeout_sec` (`0` disables idle unload).
    ///
    /// # Errors
    ///
    /// Returns [`GecWorkerError`] if in crash cooldown or if spawning fails.
    pub fn ensure_started(
        &mut self,
        model_dir: &Path,
        ort_dll: Option<&Path>,
        idle_timeout_sec: u64,
    ) -> Result<(), GecWorkerError> {
        if let Some(until) = self.cooldown_until {
            if Instant::now() < until {
                return Err(GecWorkerError::InCooldown);
            }
            self.cooldown_until = None;
        }

        let same_dir = self.model_dir.as_deref() == Some(model_dir);
        let same_idle = self.idle_timeout_sec == idle_timeout_sec;
        if same_dir && same_idle && self.is_running() {
            return Ok(());
        }

        self.unload();
        let client = GecWorkerClient::spawn(
            model_dir,
            ort_dll,
            idle_timeout_sec,
            DEFAULT_INTRA_OP_THREADS,
        )?;
        self.model_dir = Some(model_dir.to_path_buf());
        self.ort_dll = ort_dll.map(Path::to_path_buf);
        self.idle_timeout_sec = idle_timeout_sec;
        self.client = Some(client);
        Ok(())
    }

    /// Queries `wg-gec-worker` with a hard `250 ms` deadline (or custom `timeout`).
    ///
    /// Automatically respawns once if the worker previously exited cleanly after idle timeout.
    /// On timeout or crash, kills the worker and enters a brief cooldown backoff.
    ///
    /// # Errors
    ///
    /// Returns [`GecWorkerError`] so the caller can safely fall back to unmodified passthrough.
    pub fn predict(
        &mut self,
        text: &str,
        opts: GecPredictOptions<'_>,
    ) -> Result<GecWorkerResponse, GecWorkerError> {
        self.ensure_started(opts.model_dir, opts.ort_dll, self.idle_timeout_sec)?;
        let deadline = opts
            .timeout
            .unwrap_or(Duration::from_millis(DEFAULT_INFERENCE_TIMEOUT_MS));
        let Some(client) = self.client.as_mut() else {
            return Err(GecWorkerError::Crashed(
                "worker handle missing after spawn".to_string(),
            ));
        };
        match client.predict(text, opts.words, opts.max_tokens, deadline) {
            Ok(resp) => Ok(resp),
            Err(err) => {
                self.unload();
                if matches!(err, GecWorkerError::Crashed(_) | GecWorkerError::Timeout(_)) {
                    self.cooldown_until = Some(Instant::now() + CRASH_COOLDOWN);
                }
                Err(err)
            }
        }
    }

    /// Updates the idle timeout for future spawns and any currently running worker without reloading.
    pub fn set_idle_timeout_sec(&mut self, idle_timeout_sec: u64) {
        self.idle_timeout_sec = idle_timeout_sec;
        if self.is_running()
            && let Some(client) = self.client.as_mut()
        {
            client.set_idle_timeout_sec(idle_timeout_sec);
        }
    }

    /// Terminates the worker process cleanly so the OS immediately reclaims 100% of its RAM.
    pub fn unload(&mut self) {
        if let Some(mut client) = self.client.take() {
            client.shutdown();
        }
        self.model_dir = None;
        self.ort_dll = None;
    }
}

fn wait_for_readiness_frame(
    child: &mut Child,
    rx: &Receiver<Result<Option<GecWorkerResponse>, String>>,
) -> Result<GecWorkerResponse, GecWorkerError> {
    let err_msg = match rx.recv_timeout(STARTUP_TIMEOUT) {
        Ok(Ok(Some(resp))) if resp.id == 0 && resp.error.is_none() => return Ok(resp),
        Ok(Ok(Some(resp))) => resp
            .error
            .unwrap_or_else(|| format!("unexpected startup frame id={}", resp.id)),
        Ok(Ok(None)) => format!("worker exited during startup ({:?})", child.wait().ok()),
        Ok(Err(err)) => err,
        Err(RecvTimeoutError::Timeout) => {
            "timed out waiting for worker readiness frame".to_string()
        }
        Err(RecvTimeoutError::Disconnected) => {
            "worker stdout reader disconnected during startup".to_string()
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(GecWorkerError::SpawnFailed(err_msg))
}

fn stdout_reader_loop(
    stdout: ChildStdout,
    tx: &mpsc::Sender<Result<Option<GecWorkerResponse>, String>>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_frame::<_, GecWorkerResponse>(&mut reader) {
            Ok(Some(resp)) => {
                if tx.send(Ok(Some(resp))).is_err() {
                    break;
                }
            }
            Ok(None) => {
                let _ = tx.send(Ok(None));
                break;
            }
            Err(err) => {
                let _ = tx.send(Err(err.to_string()));
                break;
            }
        }
    }
}
