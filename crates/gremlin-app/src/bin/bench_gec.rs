/*
######################################################
||                                                  ||
||  File:       bench_gec.rs                        ||
||  Abstract:   Ettin-68M GEC worker CLI benchmark. ||
||  Date:       12/27/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Standalone CLI benchmark and dataset evaluation runner for Word Gremlin's
//! Tier 1.5 `ettin-gec-int8` out-of-process `wg-gec-worker` sidecar.
//!
//! Default mode measures cold worker spawn/load latency and steady-state
//! P50/P95/P99 latency on built-in probes. `--eval-lines <path>` runs the full
//! Stage 1–4 Rust pipeline (`apply_smart_ranking` + `LexicalEngine` `$SPELL`/
//! `$INFLECT_*` hooks) over a line-delimited corpus such as CoNLL-2014.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use gremlin_protocol::gec::{DEFAULT_INTRA_OP_THREADS, GecWorkerResponse, tokenize_words};
use word_gremlin::config::{default_smart_ranking_config, resolve_onnx_runtime_dll_path};
use word_gremlin::lexical::LexicalEngine;
use word_gremlin::proofread::gec_worker::GecWorkerClient;
use word_gremlin::proofread::ranker::{GecBackend, RankerError};
use word_gremlin::proofread::{
    AuthorizationTier, BlockOverride, CancelToken, GraderConfig, ParagraphBlock, ParagraphKind,
    ProofreadIssue, ProofreadReport, SmartRankContext, apply_smart_ranking, run_pass1,
};

struct CliArgs {
    model_dir: PathBuf,
    ort_dll: Option<PathBuf>,
    assets_dir: PathBuf,
    runs: usize,
    eval_lines: Option<PathBuf>,
    out_auto: Option<PathBuf>,
    out_all: Option<PathBuf>,
    out_pass1: Option<PathBuf>,
    out_combined: Option<PathBuf>,
}

struct ClientGecBackend {
    client: Mutex<GecWorkerClient>,
    cold_ms: f64,
}

impl GecBackend for ClientGecBackend {
    fn model_id(&self) -> &'static str {
        "ettin-gec-int8"
    }

    fn predict(&self, text: &str, words: &[String]) -> Result<GecWorkerResponse, RankerError> {
        let mut guard = self
            .client
            .lock()
            .map_err(|_| RankerError::Worker("GEC client mutex poisoned".to_string()))?;
        guard
            .predict(
                text,
                Some(words.to_vec()),
                Some(128),
                Duration::from_secs(5),
            )
            .map_err(|err| RankerError::Worker(err.to_string()))
    }

    fn cold_load_ms(&self) -> Option<f64> {
        Some(self.cold_ms)
    }
}

#[derive(Default)]
struct EvalStats {
    latencies_ms: Vec<f64>,
    pass1_latencies_ms: Vec<f64>,
    auto_edits: usize,
    all_edits: usize,
    pass1_edits: usize,
    combined_edits: usize,
    auto_lines: usize,
    all_lines: usize,
    pass1_lines: usize,
    combined_lines: usize,
}

struct EvalWriters {
    auto: Option<BufWriter<File>>,
    all: Option<BufWriter<File>>,
    pass1: Option<BufWriter<File>>,
    combined: Option<BufWriter<File>>,
}

fn percentile(sorted: &[f64], pct: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len().saturating_sub(1)) * pct) / 100;
    sorted[idx]
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = std::env::args().skip(1);
    let mut parsed = CliArgs {
        model_dir: PathBuf::from("assets/ranker_models/ettin-gec-int8"),
        ort_dll: resolve_onnx_runtime_dll_path(),
        assets_dir: PathBuf::from("assets"),
        runs: 30,
        eval_lines: None,
        out_auto: None,
        out_all: None,
        out_pass1: None,
        out_combined: None,
    };

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--model-dir" => parsed.model_dir = next_path(&mut args, parsed.model_dir),
            "--ort-dll" => parsed.ort_dll = args.next().map(PathBuf::from),
            "--assets-dir" => parsed.assets_dir = next_path(&mut args, parsed.assets_dir),
            "--runs" => {
                if let Some(val) = args.next()
                    && let Ok(n) = val.parse::<usize>()
                {
                    parsed.runs = n.max(1);
                }
            }
            "--eval-lines" => parsed.eval_lines = args.next().map(PathBuf::from),
            "--out-auto" => parsed.out_auto = args.next().map(PathBuf::from),
            "--out-all" => parsed.out_all = args.next().map(PathBuf::from),
            "--out-pass1" => parsed.out_pass1 = args.next().map(PathBuf::from),
            "--out-combined" => parsed.out_combined = args.next().map(PathBuf::from),
            other => return Err(format!("Unknown argument: {other}")),
        }
    }
    Ok(parsed)
}

fn next_path(args: &mut impl Iterator<Item = String>, default: PathBuf) -> PathBuf {
    args.next().map_or(default, PathBuf::from)
}

fn open_opt_writer(path: Option<&Path>) -> Result<Option<BufWriter<File>>, String> {
    let Some(p) = path else {
        return Ok(None);
    };
    File::create(p)
        .map(|f| Some(BufWriter::new(f)))
        .map_err(|err| format!("could not create {}: {err}", p.display()))
}

fn write_opt_line(writer: &mut Option<BufWriter<File>>, text: &str) -> Result<(), String> {
    let Some(w) = writer.as_mut() else {
        return Ok(());
    };
    writeln!(w, "{text}").map_err(|err| format!("write error: {err}"))
}

fn apply_issues_to_line(line: &str, issues: &[ProofreadIssue], auto_only: bool) -> (String, usize) {
    let mut selected: Vec<&ProofreadIssue> = issues
        .iter()
        .filter(|iss| !auto_only || iss.auth_tier == AuthorizationTier::AutoCorrect)
        .collect();
    selected.sort_by_key(|iss| (iss.start_byte, iss.end_byte));

    let mut clean: Vec<&ProofreadIssue> = Vec::with_capacity(selected.len());
    let mut last_end = 0usize;
    for iss in selected {
        if iss.start_byte < last_end || iss.end_byte > line.len() {
            continue;
        }
        last_end = iss.end_byte;
        clean.push(iss);
    }
    if clean.is_empty() {
        return (line.to_string(), 0);
    }

    let mut out = String::with_capacity(line.len() + 16);
    let mut cursor = 0usize;
    for iss in &clean {
        if let Some(prefix) = line.get(cursor..iss.start_byte) {
            out.push_str(prefix);
        }
        out.push_str(&iss.suggestion);
        cursor = iss.end_byte;
    }
    if let Some(tail) = line.get(cursor..) {
        out.push_str(tail);
    }

    let normalized = out.split_whitespace().collect::<Vec<_>>().join(" ");
    (normalized, clean.len())
}

struct EvalState {
    writers: EvalWriters,
    stats: EvalStats,
}

fn eval_single_line(
    line: &str,
    backend: &ClientGecBackend,
    ctx: &SmartRankContext<'_>,
    lexical: Option<&LexicalEngine>,
    state: &mut EvalState,
) -> Result<(), String> {
    let mut report = ProofreadReport {
        blocks: vec![ParagraphBlock {
            id: 0,
            start_byte: 0,
            end_byte: line.len(),
            prose_score: 1.0,
            kind: ParagraphKind::Prose,
            manual_override: None,
            masked_spans: Vec::new(),
            skip_reason: None,
        }],
        issues: Vec::new(),
        elapsed_ms: 0,
        prose_word_count: line.split_whitespace().count(),
        skipped_block_count: 0,
        confusable_probes_truncated: false,
    };

    let t0 = Instant::now();
    apply_smart_ranking(line, &mut report, backend, ctx, |_| {})
        .map_err(|err| format!("apply_smart_ranking failed: {err}"))?;
    state
        .stats
        .latencies_ms
        .push(t0.elapsed().as_secs_f64() * 1_000.0);

    let (auto_text, n_auto) = apply_issues_to_line(line, &report.issues, true);
    let (all_text, n_all) = apply_issues_to_line(line, &report.issues, false);
    state.stats.auto_edits += n_auto;
    state.stats.all_edits += n_all;
    state.stats.auto_lines += usize::from(n_auto > 0);
    state.stats.all_lines += usize::from(n_all > 0);
    write_opt_line(&mut state.writers.auto, &auto_text)?;
    write_opt_line(&mut state.writers.all, &all_text)?;

    let needs_pass1 = state.writers.pass1.is_some() || state.writers.combined.is_some();
    let Some(eng) = lexical.filter(|_| needs_pass1) else {
        return Ok(());
    };

    let no_overrides: HashMap<usize, BlockOverride> = HashMap::new();
    let tp1 = Instant::now();
    let mut p1_report = run_pass1(line, eng, GraderConfig::default(), &no_overrides)
        .map_err(|err| format!("run_pass1 failed: {err}"))?;
    state
        .stats
        .pass1_latencies_ms
        .push(tp1.elapsed().as_secs_f64() * 1_000.0);

    let (p1_text, n_p1) = apply_issues_to_line(line, &p1_report.issues, false);
    stats_add_pass1(&mut state.stats, n_p1);
    write_opt_line(&mut state.writers.pass1, &p1_text)?;

    if state.writers.combined.is_some() {
        apply_smart_ranking(line, &mut p1_report, backend, ctx, |_| {})
            .map_err(|err| format!("combined apply_smart_ranking failed: {err}"))?;
        let (comb_text, n_comb) = apply_issues_to_line(line, &p1_report.issues, false);
        state.stats.combined_edits += n_comb;
        state.stats.combined_lines += usize::from(n_comb > 0);
        write_opt_line(&mut state.writers.combined, &comb_text)?;
    }
    Ok(())
}

fn stats_add_pass1(stats: &mut EvalStats, n_p1: usize) {
    stats.pass1_edits += n_p1;
    stats.pass1_lines += usize::from(n_p1 > 0);
}

fn print_eval_summary(line_count: usize, total_secs: f64, stats: &mut EvalStats) {
    let mean_ms = if stats.latencies_ms.is_empty() {
        0.0
    } else {
        stats.latencies_ms.iter().sum::<f64>() / stats.latencies_ms.len() as f64
    };
    stats.latencies_ms.sort_by(f64::total_cmp);
    let sent_per_sec = if total_secs > 0.0 {
        line_count as f64 / total_secs
    } else {
        0.0
    };

    println!("Eval corpus summary:");
    println!("  lines            : {line_count}");
    println!("  wall_time        : {total_secs:.2} s ({sent_per_sec:.1} sent/s)");
    println!(
        "  ettin latency    : mean={mean_ms:.2} ms  p50={:.2} ms  p95={:.2} ms  p99={:.2} ms",
        percentile(&stats.latencies_ms, 50),
        percentile(&stats.latencies_ms, 95),
        percentile(&stats.latencies_ms, 99),
    );
    println!(
        "  auto (>= 0.85)   : {} edits across {} lines",
        stats.auto_edits, stats.auto_lines
    );
    println!(
        "  auto + suggest   : {} edits across {} lines",
        stats.all_edits, stats.all_lines
    );
    if !stats.pass1_latencies_ms.is_empty() {
        let p1_mean =
            stats.pass1_latencies_ms.iter().sum::<f64>() / stats.pass1_latencies_ms.len() as f64;
        stats.pass1_latencies_ms.sort_by(f64::total_cmp);
        println!(
            "  pass1 latency    : mean={p1_mean:.2} ms  p50={:.2} ms  p95={:.2} ms  p99={:.2} ms",
            percentile(&stats.pass1_latencies_ms, 50),
            percentile(&stats.pass1_latencies_ms, 95),
            percentile(&stats.pass1_latencies_ms, 99),
        );
        println!(
            "  pass1 (Harper)   : {} edits across {} lines",
            stats.pass1_edits, stats.pass1_lines
        );
        println!(
            "  combined (P1+EG) : {} edits across {} lines",
            stats.combined_edits, stats.combined_lines
        );
    }
}

fn run_eval_corpus(
    client: GecWorkerClient,
    cold_ms: f64,
    input_path: &Path,
    args: &CliArgs,
) -> ExitCode {
    let raw = match fs::read_to_string(input_path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("FAIL: could not read {}: {err}", input_path.display());
            return ExitCode::FAILURE;
        }
    };
    let lines: Vec<&str> = raw.lines().collect();

    let db_path = args.assets_dir.join("dict.db");
    let fst_path = args.assets_dir.join("lexicon.fst");
    let lexical = match LexicalEngine::new(db_path, &fst_path) {
        Ok(eng) => Some(eng),
        Err(err) => {
            eprintln!("WARN: LexicalEngine unavailable ({err}); $SPELL/$INFLECT hooks disabled");
            None
        }
    };

    let backend = ClientGecBackend {
        client: Mutex::new(client),
        cold_ms,
    };
    let mut sr_cfg = default_smart_ranking_config();
    sr_cfg.enabled = true;
    let cancel = CancelToken::new();

    let spell_lookup = |word: &str| -> Vec<String> {
        lexical
            .as_ref()
            .and_then(|eng| eng.inspect_prose_block(word).ok())
            .and_then(|rep| rep.issues.into_iter().next())
            .map(|iss| iss.alternatives)
            .unwrap_or_default()
    };
    let known_lookup = |word: &str| -> bool {
        lexical
            .as_ref()
            .is_some_and(|eng| eng.contains_known_word(word))
    };
    let ctx = SmartRankContext {
        config: &sr_cfg,
        cancel: &cancel,
        spell_candidates: lexical.as_ref().map(|_| &spell_lookup as _),
        is_known_word: lexical.as_ref().map(|_| &known_lookup as _),
    };

    let writers = match (
        open_opt_writer(args.out_auto.as_deref()),
        open_opt_writer(args.out_all.as_deref()),
        open_opt_writer(args.out_pass1.as_deref()),
        open_opt_writer(args.out_combined.as_deref()),
    ) {
        (Ok(auto), Ok(all), Ok(pass1), Ok(combined)) => EvalWriters {
            auto,
            all,
            pass1,
            combined,
        },
        (Err(e), ..) | (_, Err(e), ..) | (_, _, Err(e), _) | (_, _, _, Err(e)) => {
            eprintln!("FAIL: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut state = EvalState {
        writers,
        stats: EvalStats::default(),
    };
    let wall_start = Instant::now();
    for line in &lines {
        if let Err(err) = eval_single_line(line, &backend, &ctx, lexical.as_ref(), &mut state) {
            eprintln!("FAIL: {err}");
            return ExitCode::FAILURE;
        }
    }

    print_eval_summary(
        lines.len(),
        wall_start.elapsed().as_secs_f64(),
        &mut state.stats,
    );
    if let Ok(mut guard) = backend.client.lock() {
        guard.shutdown();
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}");
            return ExitCode::FAILURE;
        }
    };

    println!("Benchmarking Ettin-68M GEC sidecar");
    println!("  model_dir : {}", args.model_dir.display());
    println!("  ort_dll   : {:?}", args.ort_dll);

    let t_spawn = Instant::now();
    let mut client = match GecWorkerClient::spawn(
        &args.model_dir,
        args.ort_dll.as_deref(),
        60,
        DEFAULT_INTRA_OP_THREADS,
    ) {
        Ok(c) => c,
        Err(err) => {
            eprintln!("FAIL: could not start wg-gec-worker: {err}");
            return ExitCode::FAILURE;
        }
    };
    let host_spawn_ms = t_spawn.elapsed().as_secs_f64() * 1_000.0;
    let cold_ms = client.cold_load_ms();
    println!("Cold spawn: host={host_spawn_ms:.1} ms (worker_load={cold_ms:.1} ms)");

    if let Some(eval_path) = args.eval_lines.as_deref() {
        return run_eval_corpus(client, cold_ms, eval_path, &args);
    }

    println!("  runs      : {}", args.runs);
    let probes = [
        (
            "short (~16 tok)",
            "She go to <PROTECTED> yesterday and recieve a wierd message.",
        ),
        (
            "medium (~48 tok)",
            "Yesterday my colleague and I reviewed the updated schematic before Friday morning, \
             and we noticed that their going to effect the battery life on older boards unless we \
             patch <PROTECTED> before the next release cycle.",
        ),
    ];

    for (label, text) in probes {
        let words = tokenize_words(text);
        let mut samples = Vec::with_capacity(args.runs);
        let mut last_edits = 0usize;
        for _ in 0..args.runs {
            let t0 = Instant::now();
            match client.predict(text, Some(words.clone()), Some(128), Duration::from_secs(2)) {
                Ok(resp) => {
                    samples.push(t0.elapsed().as_secs_f64() * 1_000.0);
                    last_edits = resp.edits.len();
                }
                Err(err) => {
                    eprintln!("FAIL during '{label}': {err}");
                    client.shutdown();
                    return ExitCode::FAILURE;
                }
            }
        }
        samples.sort_by(f64::total_cmp);
        println!(
            "  {label:<18} p50={:6.2} ms  p95={:6.2} ms  p99={:6.2} ms  edits={last_edits}",
            percentile(&samples, 50),
            percentile(&samples, 95),
            percentile(&samples, 99),
        );
    }

    client.shutdown();
    ExitCode::SUCCESS
}
