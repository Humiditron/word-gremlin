/*
######################################################
||                                                  ||
||  File:       soli_bench.rs                       ||
||  Abstract:   Soli-Bench Tauri IPC bridge.        ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Thin Tauri IPC bridge for the compartmentalized `soli-bench` crate.
//!
//! Keeps all Solitaire rules, sidecar lifecycle, and replay logic inside
//! `crates/soli-bench/` so the entire feature can be removed cleanly without
//! touching `AppState` or existing benchmark commands.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use soli_bench::LOCAL_CTX_TOKENS;
use soli_bench::MOVE_TIMEOUT_MS;
use soli_bench::QualificationPolicy;
use soli_bench::agent::AgentTrack;
use soli_bench::agent::GreedyAgent;
use soli_bench::agent::OpenAiCompatAgent;
use soli_bench::agent::OpenAiCompatConfig;
use soli_bench::agent::RandomAgent;
use soli_bench::runner::DEFAULT_TURN_CAP;
use soli_bench::runner::RunConfig;
use soli_bench::runner::RunEvent;
use soli_bench::runner::RunSummary;
use soli_bench::runner::TurnSnapshot;
use soli_bench::runner::replay_trace;
use soli_bench::runner::run_bench;
use soli_bench::seeds::SeedPreset;
use soli_bench::sidecar::LlamaServerConfig;
use soli_bench::sidecar::LlamaServerGuard;
use tauri::State;

use crate::AppState;
use crate::config::resolve_data_dir;
use crate::sidecar::SidecarSupervisor;

static SOLI_BENCH_CANCEL: OnceLock<Arc<AtomicBool>> = OnceLock::new();

fn cancel_flag() -> Arc<AtomicBool> {
    Arc::clone(SOLI_BENCH_CANCEL.get_or_init(|| Arc::new(AtomicBool::new(false))))
}

/// Agent backend selectable from the Soli-Bench UI.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoliBenchAgentKind {
    /// Active local GGUF launched via a dedicated RAII `LlamaServerGuard`.
    LocalLlm,
    /// Deterministic heuristic baseline (zero LLM load).
    Greedy,
    /// Deterministic seeded random baseline (zero LLM load).
    Random,
}

/// Deal seed preset selectable from the Soli-Bench UI.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoliBenchPreset {
    /// Single deterministic seed.
    Single,
    /// Five fixed deals.
    Smoke5,
    /// Twenty fixed deals.
    Bench20,
}

/// IPC payload passed to [`soli_bench_start`].
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoliBenchRequest {
    /// Which agent plays the Solitaire deals.
    pub agent: SoliBenchAgentKind,
    /// Track A (free-form) or Track B (legal moves listed in prompt).
    pub track: AgentTrack,
    /// Deal seed preset.
    pub preset: SoliBenchPreset,
    /// Custom `SplitMix64` seed used when `preset == Single`.
    pub custom_seed: Option<u64>,
    /// Optional per-game turn cap override.
    pub turn_cap: Option<u32>,
}

fn ensure_local_provider_active(state: &AppState) -> Result<(), String> {
    let active_provider = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .llm
        .provider
        .clone();
    if !active_provider.eq_ignore_ascii_case("local") {
        return Err(format!(
            "Soli-Bench Local LLM is gated to Local (llama.cpp) models only (active provider: '{active_provider}'). Switch Provider to Local in Settings -> Models & LLM."
        ));
    }
    Ok(())
}

fn build_run_config(cfg: &SoliBenchRequest) -> RunConfig {
    let seeds = match cfg.preset {
        SoliBenchPreset::Single => {
            SeedPreset::Single(cfg.custom_seed.unwrap_or(0x5011_0001)).seeds()
        }
        SoliBenchPreset::Smoke5 => SeedPreset::Smoke5.seeds(),
        SoliBenchPreset::Bench20 => SeedPreset::Bench20.seeds(),
    };
    let run_id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let trace_path = resolve_data_dir()
        .join("qualifications")
        .join("soli-bench")
        .join(format!("run_{run_id}"))
        .join("trace.jsonl");
    let (throttle_turns_ms, player_label) = match cfg.agent {
        SoliBenchAgentKind::LocalLlm => (None, "Active Local LLM".to_string()),
        SoliBenchAgentKind::Greedy => (Some(35), "Greedy Baseline (Rust Heuristic)".to_string()),
        SoliBenchAgentKind::Random => (Some(35), "Random Baseline (Seeded)".to_string()),
    };
    RunConfig {
        player_label,
        seeds,
        track: cfg.track,
        turn_cap: cfg.turn_cap.unwrap_or(DEFAULT_TURN_CAP).clamp(10, 1_000),
        move_timeout_ms: MOVE_TIMEOUT_MS,
        policy: QualificationPolicy::default(),
        trace_path: Some(trace_path),
        throttle_turns_ms,
    }
}

/// Launches a Soli-Bench run on a background worker thread and streams [`RunEvent`]s.
///
/// # Errors
///
/// Returns an error string if preflight checks fail, `llama-server` fails to start,
/// or the run is cancelled or hits a fatal transport error.
#[tauri::command]
pub async fn soli_bench_start(
    state: State<'_, AppState>,
    cfg: SoliBenchRequest,
    on_event: tauri::ipc::Channel<RunEvent>,
) -> Result<RunSummary, String> {
    let cancel = cancel_flag();
    cancel.store(false, Ordering::SeqCst);

    if matches!(cfg.agent, SoliBenchAgentKind::LocalLlm) {
        ensure_local_provider_active(&state)?;
    }

    let sidecar_supervisor = Arc::clone(&state.sidecar);
    let mut run_cfg = build_run_config(&cfg);
    tauri::async_runtime::spawn_blocking(move || {
        execute_soli_bench_blocking(
            cfg.agent,
            &mut run_cfg,
            &sidecar_supervisor,
            &cancel,
            &on_event,
        )
    })
    .await
    .map_err(|e| format!("ERR_WORKER_JOIN: {e}"))?
}

/// Signals any active Soli-Bench run to halt cleanly and release its sidecar.
///
/// # Errors
///
/// Currently infallible; returns `Result` for uniform Tauri command handling.
#[tauri::command]
pub fn soli_bench_cancel() -> Result<(), String> {
    cancel_flag().store(true, Ordering::SeqCst);
    Ok(())
}

/// Replays a saved `trace.jsonl` archive through `soli-bench`'s Rust engine.
///
/// # Errors
///
/// Returns an error string if the trace file cannot be read or contains invalid data.
#[tauri::command]
pub fn soli_bench_replay(trace_path: String) -> Result<Vec<TurnSnapshot>, String> {
    let path = PathBuf::from(trace_path);
    replay_trace(&path).map_err(|e| e.to_string())
}

fn execute_soli_bench_blocking(
    agent_kind: SoliBenchAgentKind,
    run_cfg: &mut RunConfig,
    sidecar: &SidecarSupervisor,
    cancel: &AtomicBool,
    on_event: &tauri::ipc::Channel<RunEvent>,
) -> Result<RunSummary, String> {
    let mut emit = |ev: RunEvent| {
        let _ = on_event.send(ev);
    };

    match agent_kind {
        SoliBenchAgentKind::Greedy => {
            run_bench(&GreedyAgent, run_cfg, cancel, &mut emit).map_err(|e| e.to_string())
        }
        SoliBenchAgentKind::Random => {
            let agent = RandomAgent::new(0x5011_BEEF);
            run_bench(&agent, run_cfg, cancel, &mut emit).map_err(|e| e.to_string())
        }
        SoliBenchAgentKind::LocalLlm => {
            let preflight = sidecar.preflight_check().map_err(|e| e.to_string())?;
            // Free 4 GB VRAM by stopping the shared chat sidecar before launching isolated bench server.
            sidecar.stop();

            let mut server_cfg = LlamaServerConfig::with_defaults(
                preflight.server_exe,
                preflight.model_path.clone(),
                preflight.n_gpu_layers,
            );
            server_cfg.ctx_size = LOCAL_CTX_TOKENS;

            let guard = LlamaServerGuard::spawn(&server_cfg, cancel).map_err(|e| e.to_string())?;
            let model_id = preflight
                .model_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("local-gguf")
                .to_string();
            run_cfg.player_label = format!("{model_id} (Local LLM)");

            let agent = OpenAiCompatAgent::new(OpenAiCompatConfig {
                base_url: guard.base_url(),
                api_key: None,
                model_id,
            })
            .map_err(|e| e.to_string())?;

            let result = run_bench(&agent, run_cfg, cancel, &mut emit).map_err(|e| e.to_string());
            drop(guard);
            result
        }
    }
}
