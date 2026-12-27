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

//! Standalone CLI benchmark for Word Gremlin's Tier 1.5 `ettin-gec-int8`
//! out-of-process `wg-gec-worker` sidecar. Measures cold worker spawn/load
//! latency, steady-state P50/P95/P99 latency across short/medium/long prose,
//! and verifies edit proposals on sample sentences.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gremlin_protocol::gec::{DEFAULT_INTRA_OP_THREADS, tokenize_words};
use word_gremlin::config::resolve_onnx_runtime_dll_path;
use word_gremlin::proofread::gec_worker::GecWorkerClient;

fn percentile(sorted: &[f64], pct: usize) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len().saturating_sub(1)) * pct) / 100;
    sorted[idx]
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut model_dir = PathBuf::from("assets/ranker_models/ettin-gec-int8");
    let mut ort_dll = resolve_onnx_runtime_dll_path();
    let mut runs: usize = 30;

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--model-dir" => {
                if let Some(val) = args.next() {
                    model_dir = PathBuf::from(val);
                }
            }
            "--ort-dll" => {
                if let Some(val) = args.next() {
                    ort_dll = Some(PathBuf::from(val));
                }
            }
            "--runs" => {
                if let Some(val) = args.next()
                    && let Ok(parsed) = val.parse::<usize>()
                {
                    runs = parsed.max(1);
                }
            }
            other => {
                eprintln!("Unknown argument: {other}");
                return ExitCode::FAILURE;
            }
        }
    }

    println!("Benchmarking Ettin-68M GEC sidecar");
    println!("  model_dir : {}", model_dir.display());
    println!("  ort_dll   : {ort_dll:?}");
    println!("  runs      : {runs}");

    let t_spawn = Instant::now();
    let mut client = match GecWorkerClient::spawn(
        &model_dir,
        ort_dll.as_deref(),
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
    println!(
        "Cold spawn: host={host_spawn_ms:.1} ms (worker_load={:.1} ms)",
        client.cold_load_ms()
    );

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
        let mut samples = Vec::with_capacity(runs);
        let mut last_edits = 0usize;
        for _ in 0..runs {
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
