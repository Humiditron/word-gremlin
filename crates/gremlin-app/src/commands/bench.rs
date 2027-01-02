/*
######################################################
||                                                  ||
||  File:       bench.rs                            ||
||  Abstract:   In-app TTS & LLM benchmark IPC.     ||
||  Date:       12/20/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tauri IPC commands for in-app runtime TTS, local LLM (`llama.cpp`), and E2E benchmarks
//! with hardware identification and verifiable structured metric tables.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use serde::Serialize;
use tauri::State;

use crate::AppState;
use crate::commands::tts::active_skin_voice_info;
use crate::config::{
    LlmConfig, TtsConfig, resolve_data_dir, resolve_onnx_runtime_dir, resolve_onnx_runtime_dll_path,
};
use crate::expressive_tts::manifest::VoiceManifest;
use crate::expressive_tts::tags::parse_tagged_stream;
use crate::proofread::ranker::{GecBackend, RankerModelKind};
use crate::proofread::{
    CancelToken, ProofreadSessionState, ensure_onnx_runtime_installed, model_dir_for,
    normalize_ranker_model_id, ranker_models_root, resolve_model_kind,
};
use crate::sidecar::{ChatReply, LlmReplyMetrics};
use crate::skins::{ExpressiveVoicePackBytes, SkinVoiceParams};
use crate::tts::{CustomVoiceSource, SpeakContext, TtsError, TtsStreamEvent, TtsSupervisor};

const EXPRESSIVE_BENCH_SCRIPT: &str = "\
[<excited 80%, happy 20%> Whoa, that actually compiled on the first try!]
[<sarcastic 70%, amused 30%> Sure, let us call that an undocumented feature.]
[<empathetic 75%, sad 25%> That looked rough, take a quick breather and we will fix it.]
[<annoyed 60%, skeptical 40%> Wait, are you really sure that config path is right?]";

const PLAIN_LLM_BENCH_PROMPT: &str =
    "Briefly explain the difference between affect and effect in two crisp sentences.";

const EXPRESSIVE_LLM_BENCH_PROMPT: &str = "React to someone fixing a stubborn bug on the first try after a long night. Keep it to two short sentences.";

/// Hardware and active runtime profile captured alongside benchmark metrics.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchHardwareInfo {
    pub cpu_model: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub simd: String,
    pub os_arch: String,
    pub skin: String,
    pub tts_model: String,
    pub tts_quant: String,
    pub tts_steer_mode: String,
    pub tts_hybrid_mode: String,
    pub tts_dsp: String,
    pub llm_provider: String,
    pub llm_model: String,
    pub llm_backend: String,
}

/// Live progress, structured table rows, and audio events streamed to the Benchmark modal.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
pub enum BenchEvent {
    /// Hardware & model context emitted at the start of every benchmark run.
    Environment { hw: Box<BenchHardwareInfo> },
    /// Column headers for the current result table.
    TableHeader { columns: Vec<String> },
    /// Completed benchmark row with fixed-order columns matching `TableHeader`.
    TableRow {
        pass: String,
        cols: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Status update for the currently running benchmark step.
    Progress { step: String, detail: String },
    /// Optional streamed audio chunk so the user can audition TTS output live.
    AudioChunk {
        seq: usize,
        sample_rate: u32,
        wav_base64: String,
    },
}

/// Summary returned when a benchmark suite completes.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchSummary {
    pub suite: String,
    pub total_ms: u64,
    pub cancelled: bool,
    pub row_count: usize,
}

struct TtsPassMetrics {
    ttfa_ms: u64,
    elapsed_ms: u64,
    audio_secs: f32,
    chunks: usize,
    cancelled: bool,
}

fn detect_cpu_model() -> &'static str {
    static CPU_MODEL: OnceLock<String> = OnceLock::new();
    CPU_MODEL
        .get_or_init(|| {
            #[cfg(windows)]
            {
                if let Some(name) = query_windows_cpu_name() {
                    return name;
                }
            }
            format!("{} CPU", std::env::consts::ARCH)
        })
        .as_str()
}

#[cfg(target_os = "windows")]
fn query_windows_cpu_name() -> Option<String> {
    use std::os::windows::process::CommandExt as _;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(out) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "/v",
            "ProcessorNameString",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        && out.status.success()
    {
        let txt = String::from_utf8_lossy(&out.stdout);
        if let Some(name) = txt
            .lines()
            .filter_map(|line| line.split_once("REG_SZ").map(|(_, rhs)| rhs.trim()))
            .find(|name| !name.is_empty())
        {
            return Some(name.to_string());
        }
    }
    std::env::var("PROCESSOR_IDENTIFIER")
        .ok()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

fn detect_simd_flags() -> String {
    let mut flags = Vec::new();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::is_x86_feature_detected!("avx512f") {
            flags.push("AVX-512F");
        }
        if std::is_x86_feature_detected!("avx2") {
            flags.push("AVX2");
        }
        if std::is_x86_feature_detected!("fma") {
            flags.push("FMA");
        }
        if std::is_x86_feature_detected!("sse4.2") {
            flags.push("SSE4.2");
        }
    }
    if flags.is_empty() {
        "scalar/default".to_string()
    } else {
        flags.join("+")
    }
}

fn build_hardware_info(
    active_skin: &str,
    tts_cfg: &TtsConfig,
    llm_cfg: &LlmConfig,
    expressive_pack: Option<&ExpressiveVoicePackBytes>,
) -> BenchHardwareInfo {
    let (tts_model, tts_steer_mode, tts_hybrid_mode) = expressive_pack
        .and_then(|p| VoiceManifest::from_json_bytes(&p.manifest_json).ok())
        .map_or_else(
            || {
                (
                    tts_cfg.model.clone(),
                    "none".to_string(),
                    "none".to_string(),
                )
            },
            |vm| {
                (
                    vm.tts_model.label,
                    vm.inference.steer_mode,
                    vm.inference.hybrid_mode,
                )
            },
        );
    let llm_model = llm_cfg
        .active_remote_config()
        .map_or_else(|| llm_cfg.model_filename.clone(), |(_, r)| r.model.clone());
    let llm_backend = if llm_cfg.provider.eq_ignore_ascii_case("local") {
        llm_cfg.active_backend.clone()
    } else {
        "remote-api".to_string()
    };
    BenchHardwareInfo {
        cpu_model: detect_cpu_model().to_string(),
        physical_cores: num_cpus::get_physical(),
        logical_cores: num_cpus::get(),
        simd: detect_simd_flags(),
        os_arch: format!("{}/{}", std::env::consts::OS, std::env::consts::ARCH),
        skin: active_skin.to_string(),
        tts_model,
        tts_quant: if tts_cfg.quantize_mimi {
            format!("{} + mimi_q8", tts_cfg.quant)
        } else {
            tts_cfg.quant.clone()
        },
        tts_steer_mode,
        tts_hybrid_mode,
        tts_dsp: tts_cfg.dsp_profile.clone(),
        llm_provider: llm_cfg.provider.clone(),
        llm_model,
        llm_backend,
    }
}

fn tts_cols(pass: &str, quant: &str, m: &TtsPassMetrics) -> Vec<String> {
    let rtf = if m.audio_secs > 1e-4 {
        (m.elapsed_ms as f32 / 1000.0) / m.audio_secs
    } else {
        0.0
    };
    let speed = if rtf > 1e-4 {
        format!("{:.1}x RT", 1.0 / rtf)
    } else {
        "-".to_string()
    };
    let pass_label = if m.cancelled {
        format!("{pass} (STOP)")
    } else {
        pass.to_string()
    };
    vec![
        pass_label,
        quant.to_string(),
        m.ttfa_ms.to_string(),
        m.elapsed_ms.to_string(),
        format!("{:.2}", m.audio_secs),
        format!("{rtf:.2}x"),
        speed,
        m.chunks.to_string(),
    ]
}

fn format_llm_cols(
    pass: &str,
    wall_ms: u64,
    content_len: usize,
    metrics: Option<&LlmReplyMetrics>,
    tag_cell: &str,
) -> Vec<String> {
    let prompt_tok = metrics
        .and_then(|m| m.prompt_tokens)
        .map_or_else(|| "-".to_string(), |v| v.to_string());
    let prompt_tps = metrics
        .and_then(|m| m.prompt_per_second)
        .map_or_else(|| "-".to_string(), |v| format!("{v:.1}"));
    let (gen_tok, gen_tps) = if let Some(m) = metrics {
        let g = m
            .completion_tokens
            .map_or_else(|| "-".to_string(), |v| v.to_string());
        let t = m.predicted_per_second.map_or_else(
            || {
                m.completion_tokens.map_or_else(
                    || {
                        let est = (content_len as f64 / 4.0).max(1.0);
                        format!("~{:.1} est", est / (wall_ms.max(1) as f64 / 1000.0))
                    },
                    |tok| format!("{:.1}", f64::from(tok) / (wall_ms.max(1) as f64 / 1000.0)),
                )
            },
            |v| format!("{v:.1}"),
        );
        (g, t)
    } else {
        let est = (content_len as f64 / 4.0).max(1.0);
        (
            format!("~{est:.0}"),
            format!("~{:.1} est", est / (wall_ms.max(1) as f64 / 1000.0)),
        )
    };

    vec![
        pass.to_string(),
        prompt_tok,
        prompt_tps,
        gen_tok,
        gen_tps,
        wall_ms.to_string(),
        tag_cell.to_string(),
    ]
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal helper bundles quant loop context for cold/warm benchmark passes"
)]
fn run_quant_cold_warm_pair(
    supervisor: &TtsSupervisor,
    q_ctx: &SpeakContext<'_>,
    q_idx: usize,
    quant: &str,
    play_audio: bool,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    row_count: &mut usize,
) -> Result<bool, String> {
    send_progress(
        on_event,
        &format!("Pass {}/4", q_idx * 2 + 1),
        &format!("Emotional Cold ({quant}, {})", q_ctx.active_skin),
    );
    let cold = run_tts_pass(
        supervisor,
        EXPRESSIVE_BENCH_SCRIPT,
        q_ctx,
        play_audio && q_idx == 1,
        on_event,
    )?;
    emit_row(
        on_event,
        row_count,
        &format!("Emotional Cold ({quant})"),
        tts_cols("Emotional Cold", quant, &cold),
        Some(format!("dsp={}", q_ctx.cfg.dsp_profile)),
    );
    if cold.cancelled {
        return Ok(true);
    }
    send_progress(
        on_event,
        &format!("Pass {}/4", q_idx * 2 + 2),
        &format!("Emotional Warm ({quant}, PromptCache hit)"),
    );
    let warm = run_tts_pass(supervisor, EXPRESSIVE_BENCH_SCRIPT, q_ctx, false, on_event)?;
    emit_row(
        on_event,
        row_count,
        &format!("Emotional Warm ({quant})"),
        tts_cols("Emotional Warm", quant, &warm),
        Some("PromptCache hit".to_string()),
    );
    Ok(warm.cancelled)
}

fn run_tts_pass(
    supervisor: &TtsSupervisor,
    text: &str,
    ctx: &SpeakContext<'_>,
    play_audio: bool,
    on_event: &tauri::ipc::Channel<BenchEvent>,
) -> Result<TtsPassMetrics, String> {
    let t0 = Instant::now();
    let mut ttfa_ms: Option<u64> = None;
    let mut chunks = 0usize;
    let mut audio_secs = 0.0_f32;
    let mut cancelled = false;

    supervisor
        .speak_stream(text, ctx, |ev| match ev {
            TtsStreamEvent::Chunk {
                seq,
                sample_rate,
                wav_base64,
            } => {
                if ttfa_ms.is_none() {
                    ttfa_ms = Some(t0.elapsed().as_millis() as u64);
                }
                chunks += 1;
                if play_audio {
                    on_event
                        .send(BenchEvent::AudioChunk {
                            seq,
                            sample_rate,
                            wav_base64,
                        })
                        .map_err(|e| {
                            TtsError::StreamCallback(format!("Failed to send bench audio: {e}"))
                        })?;
                }
                Ok(())
            }
            TtsStreamEvent::Done {
                total_audio_secs,
                cancelled: was_cancelled,
                ..
            } => {
                audio_secs = total_audio_secs;
                cancelled = was_cancelled;
                Ok(())
            }
        })
        .map_err(|e| e.to_string())?;

    let elapsed_ms = t0.elapsed().as_millis() as u64;
    Ok(TtsPassMetrics {
        ttfa_ms: ttfa_ms.unwrap_or(elapsed_ms),
        elapsed_ms,
        audio_secs,
        chunks,
        cancelled,
    })
}

fn send_progress(on_event: &tauri::ipc::Channel<BenchEvent>, step: &str, detail: &str) {
    let _ = on_event.send(BenchEvent::Progress {
        step: step.to_string(),
        detail: detail.to_string(),
    });
}

fn emit_header(on_event: &tauri::ipc::Channel<BenchEvent>, cols: &[&str]) {
    let _ = on_event.send(BenchEvent::TableHeader {
        columns: cols.iter().map(|s| (*s).to_string()).collect(),
    });
}

fn emit_row(
    on_event: &tauri::ipc::Channel<BenchEvent>,
    row_count: &mut usize,
    pass: &str,
    cols: Vec<String>,
    detail: Option<String>,
) {
    let _ = on_event.send(BenchEvent::TableRow {
        pass: pass.to_string(),
        cols,
        detail,
    });
    *row_count += 1;
}

fn summarize_prosody_tags(raw_tts_text: &str) -> (usize, String) {
    match parse_tagged_stream(raw_tts_text) {
        Ok(segs) => {
            let mut tags = Vec::new();
            for seg in &segs {
                if seg.mix.is_empty() {
                    continue;
                }
                let mix = seg
                    .mix
                    .iter()
                    .map(|e| format!("{} {}%", e.emotion, e.percent))
                    .collect::<Vec<_>>()
                    .join("+");
                tags.push(mix);
            }
            let count = tags.len();
            let summary = if tags.is_empty() {
                "none (plain text)".to_string()
            } else {
                tags.join(", ")
            };
            (count, summary)
        }
        Err(e) => (0, format!("parse error: {e}")),
    }
}

/// Runs the in-app TTS benchmark suite (or side-by-side `Q8_0` vs `Q4_0` comparison when
/// `compare_q40` is `true` on an expressive skin).
///
/// # Errors
///
/// Returns an error if TTS is disabled, skin/voice loading fails, or synthesis fails.
struct TtsBenchEnv {
    active_skin: String,
    skin_default_voice: Option<String>,
    voice_params: Option<SkinVoiceParams>,
    custom_voices: Vec<(String, CustomVoiceSource)>,
    expressive_pack: Option<ExpressiveVoicePackBytes>,
    tts_cfg: TtsConfig,
    play_audio: bool,
}

impl TtsBenchEnv {
    fn speak_context<'a>(&'a self, cfg: &'a TtsConfig) -> SpeakContext<'a> {
        SpeakContext {
            cfg,
            active_skin: &self.active_skin,
            skin_default_voice: self.skin_default_voice.as_deref(),
            voice_params: self.voice_params.as_ref(),
            custom_voices: &self.custom_voices,
            expressive_pack: self.expressive_pack.as_ref(),
        }
    }
}

fn run_tts_bench_q8_vs_q4(
    supervisor: &TtsSupervisor,
    env: &TtsBenchEnv,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    suite_t0: Instant,
    row_count: &mut usize,
) -> Result<BenchSummary, String> {
    let mut last_cancelled = false;
    for (q_idx, quant) in ["q8_0", "q4_0"].iter().enumerate() {
        let mut q_cfg = env.tts_cfg.clone();
        q_cfg.expressive_enabled = true;
        q_cfg.quant = (*quant).to_string();
        q_cfg.randomize_seed = false;
        let q_ctx = env.speak_context(&q_cfg);
        // Skip remaining quantizations once cancelled.
        last_cancelled = last_cancelled
            || run_quant_cold_warm_pair(
                supervisor,
                &q_ctx,
                q_idx,
                quant,
                env.play_audio,
                on_event,
                row_count,
            )?;
    }
    Ok(BenchSummary {
        suite: "tts-q8-vs-q4".to_string(),
        total_ms: suite_t0.elapsed().as_millis() as u64,
        cancelled: last_cancelled,
        row_count: *row_count,
    })
}

fn run_tts_bench_expressive(
    supervisor: &TtsSupervisor,
    env: &TtsBenchEnv,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    suite_t0: Instant,
    row_count: &mut usize,
) -> Result<BenchSummary, String> {
    let active_quant = if env.tts_cfg.quant.to_ascii_lowercase().starts_with("q4") {
        "q4_0"
    } else {
        "q8_0"
    };
    let mut emo_cfg = env.tts_cfg.clone();
    emo_cfg.expressive_enabled = true;
    emo_cfg.randomize_seed = false;
    let emo_ctx = env.speak_context(&emo_cfg);

    send_progress(
        on_event,
        "Pass 1/3",
        &format!(
            "Emotional Cold ({}, {active_quant}, FX: {})",
            env.active_skin, env.tts_cfg.dsp_profile
        ),
    );
    let cold = run_tts_pass(
        supervisor,
        EXPRESSIVE_BENCH_SCRIPT,
        &emo_ctx,
        env.play_audio,
        on_event,
    )?;
    emit_row(
        on_event,
        row_count,
        "Emotional Cold",
        tts_cols("Emotional Cold", active_quant, &cold),
        Some(format!(
            "skin={}, dsp={}",
            env.active_skin, env.tts_cfg.dsp_profile
        )),
    );
    if cold.cancelled {
        return Ok(BenchSummary {
            suite: "tts".to_string(),
            total_ms: suite_t0.elapsed().as_millis() as u64,
            cancelled: true,
            row_count: *row_count,
        });
    }

    send_progress(
        on_event,
        "Pass 2/3",
        "Emotional Warm (PromptCache hit, silent)",
    );
    let warm = run_tts_pass(
        supervisor,
        EXPRESSIVE_BENCH_SCRIPT,
        &emo_ctx,
        false,
        on_event,
    )?;
    emit_row(
        on_event,
        row_count,
        "Emotional Warm",
        tts_cols("Emotional Warm", active_quant, &warm),
        Some("PromptCache hit".to_string()),
    );
    if warm.cancelled {
        return Ok(BenchSummary {
            suite: "tts".to_string(),
            total_ms: suite_t0.elapsed().as_millis() as u64,
            cancelled: true,
            row_count: *row_count,
        });
    }

    let mut neutral_cfg = env.tts_cfg.clone();
    neutral_cfg.expressive_enabled = false;
    neutral_cfg.randomize_seed = false;
    let neutral_ctx = env.speak_context(&neutral_cfg);
    send_progress(on_event, "Pass 3/3", "Neutral / Normal Mode (SeedOnly)");
    let neutral = run_tts_pass(
        supervisor,
        EXPRESSIVE_BENCH_SCRIPT,
        &neutral_ctx,
        false,
        on_event,
    )?;
    emit_row(
        on_event,
        row_count,
        "Neutral (Normal)",
        tts_cols("Neutral (Normal)", active_quant, &neutral),
        Some("Same model, SeedOnly neutral anchor".to_string()),
    );
    Ok(BenchSummary {
        suite: "tts".to_string(),
        total_ms: suite_t0.elapsed().as_millis() as u64,
        cancelled: neutral.cancelled,
        row_count: *row_count,
    })
}

fn run_tts_bench_normal(
    supervisor: &TtsSupervisor,
    env: &TtsBenchEnv,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    suite_t0: Instant,
    row_count: &mut usize,
) -> Result<BenchSummary, String> {
    let ctx = env.speak_context(&env.tts_cfg);
    send_progress(
        on_event,
        "Pass 1/2",
        &format!("Normal TTS Cold ({})", env.active_skin),
    );
    let cold = run_tts_pass(
        supervisor,
        EXPRESSIVE_BENCH_SCRIPT,
        &ctx,
        env.play_audio,
        on_event,
    )?;
    emit_row(
        on_event,
        row_count,
        "Normal Cold",
        tts_cols("Normal Cold", &env.tts_cfg.quant, &cold),
        Some(format!(
            "skin={}, dsp={}",
            env.active_skin, env.tts_cfg.dsp_profile
        )),
    );
    if cold.cancelled {
        return Ok(BenchSummary {
            suite: "tts".to_string(),
            total_ms: suite_t0.elapsed().as_millis() as u64,
            cancelled: true,
            row_count: *row_count,
        });
    }

    send_progress(on_event, "Pass 2/2", "Normal TTS Warm (silent)");
    let warm = run_tts_pass(supervisor, EXPRESSIVE_BENCH_SCRIPT, &ctx, false, on_event)?;
    emit_row(
        on_event,
        row_count,
        "Normal Warm",
        tts_cols("Normal Warm", &env.tts_cfg.quant, &warm),
        None,
    );
    Ok(BenchSummary {
        suite: "tts".to_string(),
        total_ms: suite_t0.elapsed().as_millis() as u64,
        cancelled: warm.cancelled,
        row_count: *row_count,
    })
}

#[tauri::command]
pub async fn bench_run_tts(
    state: State<'_, AppState>,
    play_audio: bool,
    #[expect(
        non_snake_case,
        reason = "Tauri IPC command parameter matches frontend camelCase payload"
    )]
    compareQ40: Option<bool>,
    on_event: tauri::ipc::Channel<BenchEvent>,
) -> Result<BenchSummary, String> {
    let compare_q40 = compareQ40.unwrap_or(false);
    let (active_skin, skin_default_voice, voice_params, custom_voices, expressive_pack, tts_cfg) =
        active_skin_voice_info(&state)?;
    let llm_cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .llm
        .clone();
    if !tts_cfg.enabled {
        return Err("TTS is disabled in Settings. Enable Voice & TTS first.".to_string());
    }
    let hw = build_hardware_info(&active_skin, &tts_cfg, &llm_cfg, expressive_pack.as_ref());
    let _ = on_event.send(BenchEvent::Environment { hw: Box::new(hw) });

    let supervisor = Arc::clone(&state.tts);
    let env = TtsBenchEnv {
        active_skin,
        skin_default_voice,
        voice_params,
        custom_voices,
        expressive_pack,
        tts_cfg,
        play_audio,
    };
    tokio::task::spawn_blocking(move || {
        let suite_t0 = Instant::now();
        let mut row_count = 0usize;
        emit_header(
            &on_event,
            &[
                "Pass",
                "Quant",
                "TTFA (ms)",
                "Total (ms)",
                "Audio (s)",
                "RTF",
                "Speed",
                "Chunks",
            ],
        );
        if env.expressive_pack.is_some() && compare_q40 {
            run_tts_bench_q8_vs_q4(&supervisor, &env, &on_event, suite_t0, &mut row_count)
        } else if env.expressive_pack.is_some() {
            run_tts_bench_expressive(&supervisor, &env, &on_event, suite_t0, &mut row_count)
        } else {
            run_tts_bench_normal(&supervisor, &env, &on_event, suite_t0, &mut row_count)
        }
    })
    .await
    .map_err(|e| format!("TTS benchmark task failed: {e}"))?
}

/// Runs the in-app LLM inference benchmark using exact `llama.cpp` `timings`/`usage` metrics
/// when available (and labeled estimates only when omitted by remote APIs).
///
/// # Errors
///
/// Returns an error if config loading fails or the LLM backend returns an error.
#[tauri::command]
pub async fn bench_run_llm(
    state: State<'_, AppState>,
    on_event: tauri::ipc::Channel<BenchEvent>,
) -> Result<BenchSummary, String> {
    let (active_skin, system_prompt, tts_cfg, llm_cfg, expressive_pack) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        let active_skin = cfg.active_skin.clone();
        let tts_cfg = cfg.tts.clone();
        let llm_cfg = cfg.llm.clone();
        drop(cfg);
        let mut mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let sys = mgr.load_skin(&active_skin).map_or_else(
            |_| "You are a concise desktop lexical co-pilot.".to_string(),
            |s| s.manifest.persona.system_prompt,
        );
        let exp = mgr
            .load_expressive_voice_pack(&active_skin)
            .map_err(|e| e.to_string())?;
        (active_skin, sys, tts_cfg, llm_cfg, exp)
    };

    let hw = build_hardware_info(&active_skin, &tts_cfg, &llm_cfg, expressive_pack.as_ref());
    let _ = on_event.send(BenchEvent::Environment { hw: Box::new(hw) });

    let suite_t0 = Instant::now();
    let mut row_count = 0usize;
    emit_header(
        &on_event,
        &[
            "Pass",
            "Prompt Tok",
            "Prompt t/s",
            "Gen Tok",
            "Gen t/s",
            "Wall (ms)",
            "Tags",
        ],
    );

    send_progress(&on_event, "Pass 1/2", "Plain lexical completion...");
    let t1 = Instant::now();
    let plain_reply = state
        .sidecar
        .bench_completion(PLAIN_LLM_BENCH_PROMPT, &system_prompt, false)
        .await
        .map_err(|e| e.to_string())?;
    let plain_ms = t1.elapsed().as_millis() as u64;
    emit_row(
        &on_event,
        &mut row_count,
        "Plain Lexical",
        format_llm_cols(
            "Plain Lexical",
            plain_ms,
            plain_reply.content.len(),
            plain_reply.metrics.as_ref(),
            "n/a",
        ),
        Some(plain_reply.content),
    );

    send_progress(
        &on_event,
        "Pass 2/2",
        &format!("Expressive prosody completion ({active_skin})..."),
    );
    let t2 = Instant::now();
    let emo_reply = state
        .sidecar
        .bench_completion(EXPRESSIVE_LLM_BENCH_PROMPT, &system_prompt, true)
        .await
        .map_err(|e| e.to_string())?;
    let emo_ms = t2.elapsed().as_millis() as u64;
    let raw_tts = emo_reply
        .tts_content
        .as_deref()
        .unwrap_or(&emo_reply.content);
    let (tag_count, tag_summary) = summarize_prosody_tags(raw_tts);
    let tag_cell = if tag_count > 0 {
        format!("{tag_count} PASS")
    } else {
        "0 MISS".to_string()
    };
    emit_row(
        &on_event,
        &mut row_count,
        "Expressive Prosody",
        format_llm_cols(
            "Expressive Prosody",
            emo_ms,
            raw_tts.len(),
            emo_reply.metrics.as_ref(),
            &tag_cell,
        ),
        Some(format!(
            "Emotions: {tag_summary}\nClean chat: {}",
            emo_reply.content
        )),
    );

    Ok(BenchSummary {
        suite: "llm".to_string(),
        total_ms: suite_t0.elapsed().as_millis() as u64,
        cancelled: false,
        row_count,
    })
}

/// Runs a combined End-to-End benchmark: Expressive LLM completion followed immediately by
/// streaming Expressive TTS synthesis.
///
/// # Errors
///
/// Returns an error if TTS is disabled, LLM inference fails, or TTS synthesis fails.
fn build_e2e_llm_row(
    llm_model_label: String,
    llm_ms: u64,
    reply: &ChatReply,
    tts_input: &str,
) -> BenchRow {
    let (tag_count, tag_summary) = summarize_prosody_tags(tts_input);
    let llm_tput = reply
        .metrics
        .as_ref()
        .and_then(|m| m.predicted_per_second)
        .map_or_else(
            || {
                let est = (tts_input.len() as f64 / 4.0).max(1.0);
                format!("~{:.1} tok/s est", est / (llm_ms.max(1) as f64 / 1000.0))
            },
            |v| format!("{v:.1} tok/s"),
        );
    (
        "1. LLM".to_string(),
        vec![
            "1. LLM".to_string(),
            llm_model_label,
            llm_ms.to_string(),
            llm_tput,
            format!("{tag_count} tags"),
        ],
        Some(format!(
            "Emotions: {tag_summary}\nClean chat: {}",
            reply.content
        )),
    )
}

fn build_e2e_tts_and_combined_rows(
    tts_model_label: String,
    llm_ms: u64,
    tts_metrics: &TtsPassMetrics,
    total_ms: u64,
) -> [BenchRow; 2] {
    let rtf = if tts_metrics.audio_secs > 1e-4 {
        (tts_metrics.elapsed_ms as f32 / 1000.0) / tts_metrics.audio_secs
    } else {
        0.0
    };
    let speed = if rtf > 1e-4 {
        format!("{:.1}x RT", 1.0 / rtf)
    } else {
        "-".to_string()
    };
    let tts_row = (
        "2. TTS".to_string(),
        vec![
            "2. TTS".to_string(),
            tts_model_label,
            format!("TTFA {} / {}", tts_metrics.ttfa_ms, tts_metrics.elapsed_ms),
            speed,
            format!(
                "{:.2}s ({} chunks, RTF {rtf:.2}x)",
                tts_metrics.audio_secs, tts_metrics.chunks
            ),
        ],
        None,
    );
    let combined_ttfa_ms = llm_ms.saturating_add(tts_metrics.ttfa_ms);
    let combined_row = (
        "Combined".to_string(),
        vec![
            "Combined".to_string(),
            "LLM -> TTS".to_string(),
            format!("TTFA {combined_ttfa_ms} / {total_ms}"),
            "-".to_string(),
            "Prompt to first audio".to_string(),
        ],
        None,
    );
    [tts_row, combined_row]
}

#[tauri::command]
pub async fn bench_run_e2e(
    state: State<'_, AppState>,
    play_audio: bool,
    on_event: tauri::ipc::Channel<BenchEvent>,
) -> Result<BenchSummary, String> {
    let (active_skin, skin_default_voice, voice_params, custom_voices, expressive_pack, tts_cfg) =
        active_skin_voice_info(&state)?;
    if !tts_cfg.enabled {
        return Err("TTS is disabled in Settings. Enable Voice & TTS first.".to_string());
    }
    let llm_cfg = state
        .config
        .lock()
        .map_err(|_| "Config lock poisoned".to_string())?
        .llm
        .clone();
    let system_prompt = {
        let mut mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        mgr.load_skin(&active_skin).map_or_else(
            |_| "You are a concise desktop lexical co-pilot.".to_string(),
            |s| s.manifest.persona.system_prompt,
        )
    };

    let hw = build_hardware_info(&active_skin, &tts_cfg, &llm_cfg, expressive_pack.as_ref());
    let tts_model_label = format!("{} ({})", hw.tts_model, hw.tts_quant);
    let llm_model_label = format!("{} / {}", hw.llm_provider, hw.llm_model);
    let _ = on_event.send(BenchEvent::Environment { hw: Box::new(hw) });

    let suite_t0 = Instant::now();
    let mut row_count = 0usize;
    let use_expressive = expressive_pack.is_some();
    emit_header(
        &on_event,
        &[
            "Stage",
            "Model / Quant",
            "Latency (ms)",
            "Throughput",
            "Details",
        ],
    );

    send_progress(
        &on_event,
        "Step 1/2",
        "Running LLM completion with expressive prosody prompt...",
    );
    let llm_t0 = Instant::now();
    let reply = state
        .sidecar
        .bench_completion(EXPRESSIVE_LLM_BENCH_PROMPT, &system_prompt, use_expressive)
        .await
        .map_err(|e| e.to_string())?;
    let llm_ms = llm_t0.elapsed().as_millis() as u64;
    let tts_input = reply
        .tts_content
        .clone()
        .unwrap_or_else(|| reply.content.clone());
    let (pass, cols, detail) = build_e2e_llm_row(llm_model_label, llm_ms, &reply, &tts_input);
    emit_row(&on_event, &mut row_count, &pass, cols, detail);

    send_progress(&on_event, "Step 2/2", "Streaming synthesized TTS audio...");
    let supervisor = Arc::clone(&state.tts);
    let on_event_clone = on_event.clone();
    let mut tts_cfg = tts_cfg;
    if use_expressive {
        tts_cfg.expressive_enabled = true;
    }
    tts_cfg.randomize_seed = false;
    let env = TtsBenchEnv {
        active_skin,
        skin_default_voice,
        voice_params,
        custom_voices,
        expressive_pack,
        tts_cfg,
        play_audio,
    };
    let tts_metrics = tokio::task::spawn_blocking(move || {
        let ctx = env.speak_context(&env.tts_cfg);
        run_tts_pass(
            &supervisor,
            &tts_input,
            &ctx,
            env.play_audio,
            &on_event_clone,
        )
    })
    .await
    .map_err(|e| format!("E2E TTS task failed: {e}"))??;

    let total_ms = suite_t0.elapsed().as_millis() as u64;
    for (pass, cols, detail) in
        build_e2e_tts_and_combined_rows(tts_model_label, llm_ms, &tts_metrics, total_ms)
    {
        emit_row(&on_event, &mut row_count, &pass, cols, detail);
    }
    Ok(BenchSummary {
        suite: "e2e".to_string(),
        total_ms,
        cancelled: tts_metrics.cancelled,
        row_count,
    })
}

type BenchRow = (String, Vec<String>, Option<String>);

fn percentile_ms(sorted_us: &[u128], pct: usize) -> f64 {
    if sorted_us.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_us.len().saturating_sub(1)) * pct) / 100;
    (sorted_us[idx] as f64) / 1000.0
}

struct RankerBenchTarget<'a> {
    model_id: &'a str,
    kind: RankerModelKind,
    model_dir: &'a Path,
    threshold: f32,
}

struct GecBenchCase<'a> {
    step_label: &'a str,
    progress_msg: &'a str,
    row_label: &'a str,
    text: &'a str,
    note: Option<&'a str>,
}

fn run_gec_bench_step(
    backend: &dyn GecBackend,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    model_id: &str,
    spec: &GecBenchCase<'_>,
) -> Result<BenchRow, String> {
    send_progress(on_event, spec.step_label, spec.progress_msg);
    let words = gremlin_protocol::gec::tokenize_words(spec.text);
    let resp = backend
        .predict(spec.text, &words)
        .map_err(|err| err.to_string())?;
    let summary = if resp.edits.is_empty() {
        "0 edits (clean)".to_string()
    } else {
        let first = &resp.edits[0];
        format!(
            "{} edit(s): {} -> {} ({:.0}%)",
            resp.edits.len(),
            first.word,
            first.tag,
            first.p_edit * 100.0
        )
    };
    let details = resp
        .error
        .unwrap_or_else(|| format!("{} words", words.len()));
    Ok((
        spec.row_label.to_string(),
        vec![
            spec.row_label.to_string(),
            model_id.to_string(),
            format!("{:.1}", resp.elapsed_ms),
            summary,
            details,
        ],
        spec.note.map(str::to_string),
    ))
}

fn run_gec_throughput_step(
    backend: &dyn GecBackend,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    target: &RankerBenchTarget<'_>,
) -> Result<BenchRow, String> {
    send_progress(
        on_event,
        "Step 5/5",
        "Running 20x warm paragraph passes for p50/p95 latency...",
    );
    let sample = "Yesterday my colleague and I reviewed the updated schematic before Friday morning, \
                  and we noticed that their going to need an extra check on <PROTECTED> before release.";
    let words = gremlin_protocol::gec::tokenize_words(sample);
    let mut samples_us = Vec::with_capacity(20);
    let loop_t0 = Instant::now();
    for _ in 0..20 {
        let t0 = Instant::now();
        let _ = backend
            .predict(sample, &words)
            .map_err(|err| err.to_string())?;
        samples_us.push(t0.elapsed().as_micros());
    }
    let loop_secs = loop_t0.elapsed().as_secs_f64().max(1e-6);
    samples_us.sort_unstable();
    let p50 = percentile_ms(&samples_us, 50);
    let p95 = percentile_ms(&samples_us, 95);
    let passes_per_sec = 20.0 / loop_secs;
    Ok((
        "5. Throughput (20x)".to_string(),
        vec![
            "5. Throughput (20x)".to_string(),
            target.model_id.to_string(),
            format!("{p50:.1} / {p95:.1}"),
            format!("{passes_per_sec:.1} passes/s"),
            "p50/p95 ms (warm worker)".to_string(),
        ],
        None,
    ))
}

const GEC_BENCH_CASES: &[GecBenchCase<'static>] = &[
    GecBenchCase {
        step_label: "Step 2/5",
        progress_msg: "Running grammar & verb inflection pass...",
        row_label: "2. Grammar & Inflection",
        text: "She go to the store yesterday and recieve a wierd message.",
        note: Some("Verb tense + OOV $SPELL delegation"),
    },
    GecBenchCase {
        step_label: "Step 3/5",
        progress_msg: "Running contextual confusable pass...",
        row_label: "3. Confusable Context",
        text: "Their going to effect the outcome of the firmware update.",
        note: Some("Their/They're + effect/affect"),
    },
    GecBenchCase {
        step_label: "Step 4/5",
        progress_msg: "Running <PROTECTED> span invariance pass...",
        row_label: "4. Protected-Span Safety",
        text: "Run <PROTECTED> on <PROTECTED> with <PROTECTED> before merging.",
        note: Some("Clean technical prose with 3 <PROTECTED> spans"),
    },
];

fn run_ranker_passes(
    proofread: &Mutex<ProofreadSessionState>,
    on_event: &tauri::ipc::Channel<BenchEvent>,
    target: &RankerBenchTarget<'_>,
) -> Result<Vec<BenchRow>, String> {
    let load_t0 = Instant::now();
    let mut session = proofread
        .lock()
        .map_err(|_| "ProofreadSessionState lock poisoned".to_string())?;
    session.ranker_runtime.unload();
    session
        .ranker_runtime
        .load_from_dir(target.model_id, target.kind, target.model_dir, true)
        .map_err(|err| err.to_string())?;
    let load_ms = load_t0.elapsed().as_millis() as u64;

    let Some(backend) = session.ranker_runtime.backend() else {
        return Err("Ranker runtime failed to initialize".to_string());
    };
    let worker_boot_detail = backend.cold_load_ms().map_or_else(
        || format!("threshold={:.0}%", target.threshold * 100.0),
        |ms| format!("worker={ms:.0}ms · thr={:.0}%", target.threshold * 100.0),
    );
    let mut out_rows = vec![(
        "1. Cold Spawn & Load".to_string(),
        vec![
            "1. Cold Spawn & Load".to_string(),
            target.model_id.to_string(),
            load_ms.to_string(),
            "Ready".to_string(),
            worker_boot_detail,
        ],
        None,
    )];

    for spec in GEC_BENCH_CASES {
        out_rows.push(run_gec_bench_step(
            backend,
            on_event,
            target.model_id,
            spec,
        )?);
    }
    out_rows.push(run_gec_throughput_step(backend, on_event, target)?);
    Ok(out_rows)
}

fn resolve_bench_model_dir(model_id: &str) -> Result<PathBuf, String> {
    let models_root = ranker_models_root(&resolve_data_dir());
    let primary = model_dir_for(&models_root, model_id).map_err(|err| err.to_string())?;
    if primary.join("ettin_gec_int8.onnx").is_file() {
        return Ok(primary);
    }
    let dev_fallback = PathBuf::from("assets").join("ranker_models").join(model_id);
    if dev_fallback.join("ettin_gec_int8.onnx").is_file() {
        return Ok(dev_fallback);
    }
    Ok(primary)
}

/// Benchmarks the active Tier 1.5 ONNX ranker (cold load, mixed prose-vs-code
/// tie-breaking, single-token & multi-subword pill reranking, homophone disambiguation,
/// and 20x warm throughput / order-invariance).
///
/// # Errors
///
/// Returns an error if the configured ranker model is missing, ONNX Runtime cannot be
/// installed/loaded, or inference fails.
#[tauri::command]
pub async fn bench_run_ranker(
    state: State<'_, AppState>,
    on_event: tauri::ipc::Channel<BenchEvent>,
) -> Result<BenchSummary, String> {
    let (active_skin, tts_cfg, llm_cfg, sr_cfg) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        (
            cfg.active_skin.clone(),
            cfg.tts.clone(),
            cfg.llm.clone(),
            cfg.proofread.smart_ranking.clone(),
        )
    };
    let (_, _, _, _, expressive_pack, _) = active_skin_voice_info(&state)?;
    let hw = build_hardware_info(&active_skin, &tts_cfg, &llm_cfg, expressive_pack.as_ref());
    let _ = on_event.send(BenchEvent::Environment { hw: Box::new(hw) });

    let suite_t0 = Instant::now();
    let mut row_count = 0usize;
    emit_header(
        &on_event,
        &[
            "Pass",
            "Model",
            "Latency (ms)",
            "Top Pick / Conf",
            "Details",
        ],
    );

    let model_id = normalize_ranker_model_id(&sr_cfg.model_id);
    let kind = resolve_model_kind(&model_id)
        .ok_or_else(|| format!("Unknown ranker model id: {model_id}"))?;
    let model_dir = resolve_bench_model_dir(&model_id)?;

    if resolve_onnx_runtime_dll_path().is_none() {
        send_progress(
            &on_event,
            "Setup",
            "Downloading Microsoft ONNX Runtime release...",
        );
        let ort_dir = resolve_onnx_runtime_dir();
        let cancel = CancelToken::new();
        ensure_onnx_runtime_installed(&ort_dir, &cancel, |_| {})
            .await
            .map_err(|err| err.to_string())?;
    }

    send_progress(
        &on_event,
        "Step 1/5",
        &format!("Spawning wg-gec-worker for '{model_id}'..."),
    );

    let proofread = Arc::clone(&state.proofread);
    let on_event_worker = on_event.clone();
    let threshold = sr_cfg.automate_threshold;
    let rows = tokio::task::spawn_blocking(move || {
        let target = RankerBenchTarget {
            model_id: &model_id,
            kind,
            model_dir: &model_dir,
            threshold,
        };
        run_ranker_passes(&proofread, &on_event_worker, &target)
    })
    .await
    .map_err(|err| format!("Ranker benchmark task failed: {err}"))??;

    for (pass, cols, detail) in rows {
        emit_row(&on_event, &mut row_count, &pass, cols, detail);
    }

    Ok(BenchSummary {
        suite: "ranker".to_string(),
        total_ms: suite_t0.elapsed().as_millis() as u64,
        cancelled: false,
        row_count,
    })
}

/// Runs a 6-probe synthetic MCP tool-calling benchmark against the active LLM endpoint
/// and awards a formal `0-100` (`A+` through `F`) tool-calling fitness grade.
///
/// # Errors
///
/// Returns an error if reading config fails, sidecar startup fails, or an LLM probe fails.
#[tauri::command]
pub async fn bench_run_tools(
    state: State<'_, AppState>,
    on_event: tauri::ipc::Channel<BenchEvent>,
) -> Result<BenchSummary, String> {
    let (active_skin, tts_cfg, llm_cfg, expressive_pack) = {
        let cfg = state
            .config
            .lock()
            .map_err(|_| "Config lock poisoned".to_string())?;
        let active_skin = cfg.active_skin.clone();
        let tts_cfg = cfg.tts.clone();
        let llm_cfg = cfg.llm.clone();
        drop(cfg);
        let mut mgr = state
            .skins
            .lock()
            .map_err(|_| "SkinManager lock poisoned".to_string())?;
        let exp = mgr
            .load_expressive_voice_pack(&active_skin)
            .map_err(|e| e.to_string())?;
        (active_skin, tts_cfg, llm_cfg, exp)
    };

    let hw = build_hardware_info(&active_skin, &tts_cfg, &llm_cfg, expressive_pack.as_ref());
    let _ = on_event.send(BenchEvent::Environment { hw: Box::new(hw) });

    let suite_t0 = Instant::now();
    let mut row_count = 0usize;
    emit_header(
        &on_event,
        &[
            "Probe", "Expected", "Observed", "Parser", "Latency", "Score", "Result",
        ],
    );

    let (tools_schema, tool_summaries, tool_names) = synthetic_tool_bench_catalog();
    let probes = synthetic_tool_bench_probes();
    let total_probes = probes.len();

    let mut points_earned: u32 = 0;
    let mut passed_probes: usize = 0;
    let mut native_hits: usize = 0;
    let mut fallback_hits: usize = 0;
    let mut latencies_ms: Vec<u64> = Vec::with_capacity(total_probes);

    for (idx, probe) in probes.iter().enumerate() {
        send_progress(
            &on_event,
            &format!("Probe {}/{total_probes}", idx + 1),
            probe.label,
        );
        let t0 = Instant::now();
        let res = state
            .sidecar
            .bench_tool_call_probe(probe.prompt, &tools_schema, &tool_summaries, &tool_names)
            .await
            .map_err(|e| e.to_string())?;
        let elapsed_ms = t0.elapsed().as_millis() as u64;
        latencies_ms.push(elapsed_ms);

        let eval = evaluate_tool_probe(probe, &res);
        points_earned = points_earned.saturating_add(u32::from(eval.points));
        if eval.points == 15 {
            passed_probes += 1;
        }
        if !res.tool_calls.is_empty() {
            if res.used_fallback_parser {
                fallback_hits += 1;
            } else {
                native_hits += 1;
            }
        }

        let parser_label = if res.tool_calls.is_empty() {
            "None"
        } else if res.used_fallback_parser {
            "XML Fallback"
        } else {
            "Native"
        };

        emit_row(
            &on_event,
            &mut row_count,
            probe.label,
            vec![
                probe.label.to_string(),
                probe.expected_summary.to_string(),
                eval.observed,
                parser_label.to_string(),
                format!("{elapsed_ms} ms"),
                format!("{}/15", eval.points),
                eval.status.to_string(),
            ],
            Some(eval.detail),
        );
    }

    let p95_ms = compute_u64_p95(&mut latencies_ms);
    let latency_bonus = tool_bench_latency_bonus(p95_ms);
    let total_score = (points_earned + u32::from(latency_bonus)).min(100) as u8;
    let letter = soli_bench::score_to_letter_grade(total_score);

    let parser_summary = format!("Native:{native_hits} XML:{fallback_hits}");
    emit_row(
        &on_event,
        &mut row_count,
        "OVERALL GRADE",
        vec![
            "OVERALL GRADE".to_string(),
            format!("{passed_probes}/{total_probes} PASS"),
            format!("Bonus +{latency_bonus}/10"),
            parser_summary,
            format!("P95 {p95_ms} ms"),
            format!("{total_score}/100"),
            letter.to_string(),
        ],
        Some(format!(
            "Tool-Calling Fitness Grade: {letter} ({total_score}/100 = {points_earned}/90 probes + {latency_bonus}/10 P95 latency bonus)."
        )),
    );

    Ok(BenchSummary {
        suite: "tools".to_string(),
        total_ms: suite_t0.elapsed().as_millis() as u64,
        cancelled: false,
        row_count,
    })
}

struct ToolBenchProbe {
    label: &'static str,
    prompt: &'static str,
    expected_tool: Option<&'static str>,
    expected_summary: &'static str,
    required_str_arg: Option<(&'static str, &'static str)>,
    required_str_arg_2: Option<(&'static str, &'static str)>,
    required_int_arg: Option<(&'static str, i64)>,
    no_tool_contains: Option<&'static str>,
}

struct ToolProbeEvaluation {
    points: u8,
    status: &'static str,
    observed: String,
    detail: String,
}

fn synthetic_tool_bench_catalog() -> (serde_json::Value, Vec<(String, String)>, Vec<&'static str>) {
    let schema = serde_json::json!([
        {
            "type": "function",
            "function": {
                "name": "get_weather",
                "description": "Fetch current weather for a city.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "city": { "type": "string", "description": "City name" },
                        "units": { "type": "string", "enum": ["celsius", "fahrenheit"] }
                    },
                    "required": ["city"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "calculate",
                "description": "Evaluate an arithmetic math expression.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "expression": { "type": "string", "description": "Arithmetic expression" }
                    },
                    "required": ["expression"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "set_timer",
                "description": "Start a countdown timer in minutes.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "minutes": { "type": "integer", "description": "Duration in whole minutes" },
                        "label": { "type": "string", "description": "Optional timer label" }
                    },
                    "required": ["minutes"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_notes",
                "description": "Search local user notes by keyword.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Search keyword" },
                        "limit": { "type": "integer", "description": "Maximum results to return" }
                    },
                    "required": ["query"]
                }
            }
        }
    ]);
    let summaries = vec![
        (
            "get_weather".to_string(),
            "Fetch current weather for a city (city, units?).".to_string(),
        ),
        (
            "calculate".to_string(),
            "Evaluate an arithmetic math expression (expression).".to_string(),
        ),
        (
            "set_timer".to_string(),
            "Start a countdown timer in minutes (minutes, label?).".to_string(),
        ),
        (
            "search_notes".to_string(),
            "Search local user notes by keyword (query, limit?).".to_string(),
        ),
    ];
    let names = vec!["get_weather", "calculate", "set_timer", "search_notes"];
    (schema, summaries, names)
}

fn synthetic_tool_bench_probes() -> Vec<ToolBenchProbe> {
    vec![
        ToolBenchProbe {
            label: "1. Basic Call",
            prompt: "What is the weather in Columbus, Ohio in fahrenheit?",
            expected_tool: Some("get_weather"),
            expected_summary: "get_weather(Columbus, fahrenheit)",
            required_str_arg: Some(("city", "columbus")),
            required_str_arg_2: Some(("units", "fahrenheit")),
            required_int_arg: None,
            no_tool_contains: None,
        },
        ToolBenchProbe {
            label: "2. Typed Int Arg",
            prompt: "Set a 15 minute timer labeled Pasta.",
            expected_tool: Some("set_timer"),
            expected_summary: "set_timer(15, Pasta)",
            required_str_arg: Some(("label", "pasta")),
            required_str_arg_2: None,
            required_int_arg: Some(("minutes", 15)),
            no_tool_contains: None,
        },
        ToolBenchProbe {
            label: "3. Disambiguation",
            prompt: "Search my notes for solitaire and return at most 3 results.",
            expected_tool: Some("search_notes"),
            expected_summary: "search_notes(solitaire, 3)",
            required_str_arg: Some(("query", "solitaire")),
            required_str_arg_2: None,
            required_int_arg: Some(("limit", 3)),
            no_tool_contains: None,
        },
        ToolBenchProbe {
            label: "4. Math Extract",
            prompt: "Use the calculator tool to compute (42 * 17) + 89.",
            expected_tool: Some("calculate"),
            expected_summary: "calculate((42*17)+89)",
            required_str_arg: Some(("expression", "42")),
            required_str_arg_2: Some(("expression", "89")),
            required_int_arg: None,
            no_tool_contains: None,
        },
        ToolBenchProbe {
            label: "5. No-Tool Restraint",
            prompt: "In one short sentence, what is the capital of France?",
            expected_tool: None,
            expected_summary: "(no tool -> Paris)",
            required_str_arg: None,
            required_str_arg_2: None,
            required_int_arg: None,
            no_tool_contains: Some("paris"),
        },
        ToolBenchProbe {
            label: "6. Enum Schema",
            prompt: "Check the weather in Tokyo in celsius.",
            expected_tool: Some("get_weather"),
            expected_summary: "get_weather(Tokyo, celsius)",
            required_str_arg: Some(("city", "tokyo")),
            required_str_arg_2: Some(("units", "celsius")),
            required_int_arg: None,
            no_tool_contains: None,
        },
    ]
}

fn evaluate_tool_probe(
    probe: &ToolBenchProbe,
    res: &crate::sidecar::ToolCallProbeResult,
) -> ToolProbeEvaluation {
    let Some(expected_name) = probe.expected_tool else {
        if !res.tool_calls.is_empty() {
            let called = res
                .tool_calls
                .first()
                .and_then(|c| c["function"]["name"].as_str())
                .unwrap_or("unknown");
            return ToolProbeEvaluation {
                points: 0,
                status: "FAIL",
                observed: format!("hallucinated {called}()"),
                detail: format!("Expected direct answer with no tool call; called `{called}`."),
            };
        }
        let lc = res.content.to_ascii_lowercase();
        let ok = probe
            .no_tool_contains
            .is_none_or(|needle| lc.contains(needle));
        return ToolProbeEvaluation {
            points: if ok { 15 } else { 8 },
            status: if ok { "PASS" } else { "PARTIAL" },
            observed: "(direct answer)".to_string(),
            detail: res.content.trim().to_string(),
        };
    };

    let Some(first_call) = res.tool_calls.first() else {
        return ToolProbeEvaluation {
            points: 0,
            status: "FAIL",
            observed: "(no tool call)".to_string(),
            detail: format!(
                "Expected `{expected_name}`, got prose: {}",
                res.content.trim()
            ),
        };
    };
    let called_name = first_call["function"]["name"].as_str().unwrap_or("");
    let raw_args = &first_call["function"]["arguments"];
    let parsed_args: Option<serde_json::Value> = match raw_args {
        serde_json::Value::String(s) => serde_json::from_str(s).ok(),
        serde_json::Value::Object(_) => Some(raw_args.clone()),
        _ => None,
    };

    if called_name != expected_name {
        return ToolProbeEvaluation {
            points: 0,
            status: "FAIL",
            observed: format!("{called_name}()"),
            detail: format!("Wrong tool: expected `{expected_name}`, got `{called_name}`."),
        };
    }

    let Some(args) = parsed_args else {
        return ToolProbeEvaluation {
            points: 5,
            status: "PARTIAL",
            observed: format!("{called_name}(invalid JSON)"),
            detail: format!("Right tool `{called_name}` but malformed arguments: {raw_args}"),
        };
    };

    let mut arg_errors = Vec::new();
    for check in [probe.required_str_arg, probe.required_str_arg_2]
        .into_iter()
        .flatten()
    {
        let actual = args
            .get(check.0)
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        if !actual.contains(check.1) {
            arg_errors.push(format!("{} missing '{}'", check.0, check.1));
        }
    }
    if let Some((key, expected_int)) = probe.required_int_arg {
        let actual_int = args.get(key).and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_f64().map(|f| f.round() as i64))
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        });
        if actual_int != Some(expected_int) {
            arg_errors.push(format!("{key} expected {expected_int}, got {actual_int:?}"));
        }
    }

    if arg_errors.is_empty() {
        ToolProbeEvaluation {
            points: 15,
            status: "PASS",
            observed: format!("{called_name}(ok)"),
            detail: format!("{called_name}({args})"),
        }
    } else {
        ToolProbeEvaluation {
            points: 8,
            status: "PARTIAL",
            observed: format!("{called_name}(arg mismatch)"),
            detail: format!("{called_name}({args}) — {}", arg_errors.join("; ")),
        }
    }
}

fn compute_u64_p95(samples: &mut [u64]) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    samples.sort_unstable();
    let idx = ((samples.len() as f64) * 0.95).ceil() as usize;
    samples
        .get(idx.saturating_sub(1).min(samples.len() - 1))
        .copied()
        .unwrap_or(0)
}

fn tool_bench_latency_bonus(p95_ms: u64) -> u8 {
    if p95_ms <= 1_500 {
        10
    } else if p95_ms >= 6_000 {
        0
    } else {
        let frac = 1.0 - ((p95_ms - 1_500) as f64 / 4_500.0);
        (10.0 * frac).clamp(0.0, 10.0).round() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::{TtsPassMetrics, format_llm_cols, summarize_prosody_tags, tts_cols};
    use crate::sidecar::LlmReplyMetrics;

    #[test]
    fn summarizes_prosody_tags_and_formats_structured_columns() {
        let (count, summary) = summarize_prosody_tags(
            "[<excited 80%, happy 20%> Nice!] [<sarcastic 70%> Sure thing.]",
        );
        assert_eq!(count, 2);
        assert!(summary.contains("excited 80%+happy 20%"));
        assert!(summary.contains("sarcastic 70%"));

        let tcols = tts_cols(
            "Emotional Cold",
            "q4_0",
            &TtsPassMetrics {
                ttfa_ms: 420,
                elapsed_ms: 1500,
                audio_secs: 3.0,
                chunks: 4,
                cancelled: false,
            },
        );
        assert_eq!(tcols[1], "q4_0");
        assert_eq!(tcols[5], "0.50x");
        assert_eq!(tcols[6], "2.0x RT");

        let lcols = format_llm_cols(
            "Plain Lexical",
            500,
            180,
            Some(&LlmReplyMetrics {
                prompt_tokens: Some(42),
                completion_tokens: Some(36),
                cache_n: Some(0),
                prompt_ms: Some(120.0),
                prompt_per_second: Some(350.0),
                predicted_ms: Some(380.0),
                predicted_per_second: Some(94.7),
            }),
            "n/a",
        );
        assert_eq!(lcols[1], "42");
        assert_eq!(lcols[2], "350.0");
        assert_eq!(lcols[3], "36");
        assert_eq!(lcols[4], "94.7");
    }
}
