/*
######################################################
||                                                  ||
||  File:       bench_mlm.rs                        ||
||  Abstract:   DistilBERT MLM INT8 CLI benchmark.  ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Standalone CLI benchmark for Word Gremlin's Tier 1.5 `distilbert-mlm-int8`
//! Fill-Mask ONNX ranker. Measures cold load, single-token 1-pass latency,
//! multi-subword `k-[MASK]` latency, reversed-order invariance, and full
//! held-out shard throughput + calibrated fusion accuracy.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process;
use std::time::Instant;

use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde::Deserialize;
use tokenizers::Tokenizer;

const MLM_MAX_TOKENS: usize = 512;
const MASK_TOKEN: &str = "[MASK]";
const DEFAULT_MASK_TOKEN_ID: u32 = 103;
const DEFAULT_UNK_TOKEN_ID: u32 = 100;
const MAX_CANDIDATE_SUBWORDS: usize = 6;
const OOV_FALLBACK_LOG_PROB: f32 = -18.0;
const KEEP_ORIGINAL_OPTION_ID: &str = "keep_original";
const KEEP_ORIG_OOV_STAT: f64 = -1.25;

// Locked DistilBERT MLM calibration constants (matching ranker.rs).
const MLM_TEMP_CHOICE: f32 = 1.544_927_6;
const ALPHA: f64 = 0.40;
const BETA: f64 = 1.0;
const GAMMA_OOV: f64 = 2.25;
const GAMMA_IN_VOCAB: f64 = 0.85;
const TAU_AUTO: f32 = 0.85;

struct CliArgs {
    model_dir: PathBuf,
    ort_dll: Option<PathBuf>,
    shard_path: Option<PathBuf>,
    iters: usize,
    threads: usize,
}

#[derive(Debug, Deserialize)]
struct ShardCandidate {
    word: String,
    stat_score: f64,
}

#[derive(Debug, Deserialize)]
struct ShardRecord {
    category: String,
    is_oov: bool,
    sentence: String,
    start_byte: usize,
    end_byte: usize,
    original: String,
    candidates: Vec<ShardCandidate>,
    gold_option_id: String,
}

struct MlmBenchRunner {
    session: Session,
    tokenizer: Tokenizer,
    mask_token_id: u32,
    unk_token_id: u32,
}

impl MlmBenchRunner {
    fn load(model_dir: &Path, ort_dll: Option<&Path>, threads: usize) -> Result<Self, String> {
        let env = match ort_dll {
            Some(dll) => ort::init_from(dll)
                .map_err(|e| format!("ort::init_from failed: {e}"))?
                .with_telemetry(false)
                .build()
                .map_err(|e| format!("ort env build failed: {e}"))?,
            None => ort::init()
                .with_telemetry(false)
                .build()
                .map_err(|e| format!("ort env build failed: {e}"))?,
        };
        let session = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| e.to_string())?
            .with_intra_threads(threads)
            .map_err(|e| e.to_string())?
            .commit_from_file(model_dir.join("model.onnx"))
            .map_err(|e| format!("Failed loading model.onnx: {e}"))?;
        let tokenizer = Tokenizer::from_file(model_dir.join("tokenizer.json"))
            .map_err(|e| format!("Failed loading tokenizer.json: {e}"))?;
        let mask_token_id = tokenizer
            .token_to_id(MASK_TOKEN)
            .unwrap_or(DEFAULT_MASK_TOKEN_ID);
        let unk_token_id = tokenizer
            .token_to_id("[UNK]")
            .unwrap_or(DEFAULT_UNK_TOKEN_ID);
        Ok(Self {
            session,
            tokenizer,
            mask_token_id,
            unk_token_id,
        })
    }

    fn score_masked_positions(&mut self, text: &str, k: usize) -> Result<Vec<Vec<f32>>, String> {
        let enc = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| e.to_string())?;
        let len = enc.get_ids().len().clamp(1, MLM_MAX_TOKENS);
        let mask_positions: Vec<usize> = enc
            .get_ids()
            .iter()
            .take(len)
            .enumerate()
            .filter_map(|(idx, &id)| (id == self.mask_token_id).then_some(idx))
            .collect();
        if mask_positions.len() < k {
            return Ok(Vec::new());
        }
        let ids: Vec<i64> = enc
            .get_ids()
            .iter()
            .take(len)
            .map(|&x| i64::from(x))
            .collect();
        let mask: Vec<i64> = enc
            .get_attention_mask()
            .iter()
            .take(len)
            .map(|&x| i64::from(x))
            .collect();
        let shape = [1usize, len];
        let ids_t = Tensor::from_array((shape, ids)).map_err(|e| e.to_string())?;
        let mask_t = Tensor::from_array((shape, mask)).map_err(|e| e.to_string())?;

        let outputs = self
            .session
            .run(ort::inputs!["input_ids" => ids_t, "attention_mask" => mask_t])
            .map_err(|e| e.to_string())?;
        let (out_shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| e.to_string())?;
        let dims: &[i64] = out_shape;
        if dims.len() != 3 || dims[1] <= 0 || dims[2] <= 0 {
            return Err(format!("Unexpected MLM shape {dims:?}"));
        }
        let vocab_size = usize::try_from(dims[2]).map_err(|_| "invalid vocab_size".to_string())?;
        let mut dists = Vec::with_capacity(k);
        for &pos in mask_positions.iter().take(k) {
            let start = pos.saturating_mul(vocab_size);
            let end = start.saturating_add(vocab_size);
            let slice = raw
                .get(start..end)
                .ok_or_else(|| format!("mask pos {pos} out of bounds"))?;
            dists.push(log_softmax_slice(slice));
        }
        Ok(dists)
    }

    fn score_options(&mut self, masked_sentence: &str, words: &[&str]) -> Result<Vec<f32>, String> {
        let mut by_k: HashMap<usize, Vec<Vec<f32>>> = HashMap::new();
        let mut scores = Vec::with_capacity(words.len());
        for &word in words {
            let cleaned = word.trim().to_ascii_lowercase();
            let subwords = if cleaned.is_empty() {
                Vec::new()
            } else {
                self.tokenizer
                    .encode(cleaned.as_str(), false)
                    .map_err(|e| e.to_string())?
                    .get_ids()
                    .to_vec()
            };
            let k = subwords.len();
            if k == 0 || k > MAX_CANDIDATE_SUBWORDS || subwords.contains(&self.unk_token_id) {
                scores.push(OOV_FALLBACK_LOG_PROB);
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = by_k.entry(k) {
                let expanded = expand_mask_slots(masked_sentence, k);
                let dist = self.score_masked_positions(&expanded, k)?;
                entry.insert(dist);
            }
            let score = by_k.get(&k).map_or(OOV_FALLBACK_LOG_PROB, |pos_dists| {
                mean_subword_log_prob(pos_dists, &subwords)
            });
            scores.push(score);
        }
        Ok(scores)
    }
}

fn expand_mask_slots(masked_sentence: &str, k: usize) -> String {
    if k <= 1 {
        return masked_sentence.to_string();
    }
    let repeated = vec![MASK_TOKEN; k].join(" ");
    if masked_sentence.contains(MASK_TOKEN) {
        masked_sentence.replacen(MASK_TOKEN, &repeated, 1)
    } else {
        format!("{masked_sentence} {repeated}")
    }
}

fn log_softmax_slice(logits: &[f32]) -> Vec<f32> {
    let max_val = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum_exp: f64 = logits.iter().map(|&x| f64::from(x - max_val).exp()).sum();
    let log_z = max_val + (sum_exp.max(1e-30).ln() as f32);
    logits.iter().map(|&x| x - log_z).collect()
}

fn mean_subword_log_prob(pos_dists: &[Vec<f32>], subwords: &[u32]) -> f32 {
    if pos_dists.len() < subwords.len() || subwords.is_empty() {
        return OOV_FALLBACK_LOG_PROB;
    }
    let sum: f32 = pos_dists
        .iter()
        .zip(subwords.iter())
        .map(|(d, &tid)| {
            d.get(tid as usize)
                .copied()
                .unwrap_or(OOV_FALLBACK_LOG_PROB)
        })
        .sum();
    sum / (subwords.len() as f32)
}

fn softmax_temp(logits: &[f32], temp: f32) -> Vec<f64> {
    let scaled: Vec<f64> = logits.iter().map(|&x| f64::from(x / temp)).collect();
    let max_v = scaled.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = scaled.iter().map(|&x| (x - max_v).exp()).collect();
    let sum: f64 = exps.iter().sum::<f64>().max(1e-12);
    exps.into_iter().map(|e| e / sum).collect()
}

fn percentile_ms(sorted_us: &[u128], pct: usize) -> f64 {
    if sorted_us.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_us.len().saturating_sub(1)) * pct) / 100;
    (sorted_us[idx] as f64) / 1000.0
}

fn mean_ms(samples_us: &[u128]) -> f64 {
    if samples_us.is_empty() {
        return 0.0;
    }
    let sum: u128 = samples_us.iter().sum();
    (sum as f64) / (samples_us.len() as f64) / 1000.0
}

fn discover_ort_dll() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("calib_model_data/onnxruntime.dll"),
        PathBuf::from(".word-gremlin/backends/onnxruntime/onnxruntime.dll"),
        PathBuf::from("target/release/onnxruntime.dll"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn parse_args() -> Result<CliArgs, String> {
    let mut model_dir = PathBuf::from("assets/ranker_models/distilbert-mlm-int8");
    let mut ort_dll = discover_ort_dll();
    let mut shard_path =
        Some(PathBuf::from("calib_model_data/shards/test_calib.jsonl")).filter(|p| p.is_file());
    let mut iters = 50usize;
    let mut threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 4));

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--model-dir" => model_dir = PathBuf::from(next_arg(&mut args, "--model-dir")?),
            "--ort-dll" => ort_dll = Some(PathBuf::from(next_arg(&mut args, "--ort-dll")?)),
            "--shards" => shard_path = Some(PathBuf::from(next_arg(&mut args, "--shards")?)),
            "--iters" => {
                iters = next_arg(&mut args, "--iters")?
                    .parse::<usize>()
                    .map_err(|e| format!("Invalid --iters: {e}"))?
                    .max(5);
            }
            "--threads" => {
                threads = next_arg(&mut args, "--threads")?
                    .parse::<usize>()
                    .map_err(|e| format!("Invalid --threads: {e}"))?
                    .max(1);
            }
            "--help" | "-h" => {
                eprintln!(
                    "Usage: bench_mlm [--model-dir assets/ranker_models/distilbert-mlm-int8] \
                     [--ort-dll calib_model_data/onnxruntime.dll] \
                     [--shards calib_model_data/shards/test_calib.jsonl] [--iters 50] [--threads 4]"
                );
                process::exit(0);
            }
            other => return Err(format!("Unknown argument: {other}")),
        }
    }
    Ok(CliArgs {
        model_dir,
        ort_dll,
        shard_path,
        iters,
        threads,
    })
}

fn next_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("Missing value after {flag}"))
}

fn run_micro_bench(
    runner: &mut MlmBenchRunner,
    label: &str,
    masked_sentence: &str,
    words: &[&str],
    iters: usize,
) -> Result<(String, f64), String> {
    // 3 warmup passes
    for _ in 0..3 {
        let _ = runner.score_options(masked_sentence, words)?;
    }
    let mut times_us = Vec::with_capacity(iters);
    let mut last_probs = Vec::new();
    let t_total = Instant::now();
    for _ in 0..iters {
        let t0 = Instant::now();
        let logits = runner.score_options(masked_sentence, words)?;
        times_us.push(t0.elapsed().as_micros());
        last_probs = softmax_temp(&logits, MLM_TEMP_CHOICE);
    }
    let wall_s = t_total.elapsed().as_secs_f64().max(1e-6);
    times_us.sort_unstable();
    let (best_idx, best_p) = last_probs
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 0.0));
    println!(
        "{label:<26} | p50={:5.2}ms  p95={:5.2}ms  min={:5.2}ms  ({:5.1} slates/s) | pick={} ({:.1}%)",
        percentile_ms(&times_us, 50),
        percentile_ms(&times_us, 95),
        percentile_ms(&times_us, 0),
        (iters as f64) / wall_s,
        words[best_idx],
        best_p * 100.0
    );
    Ok((words[best_idx].to_string(), best_p))
}

#[derive(Default)]
struct ShardEvalStats {
    times_us: Vec<u128>,
    raw_hits: usize,
    fused_hits: usize,
    auto_total: usize,
    auto_hits: usize,
    keep_total: usize,
    keep_false_auto: usize,
}

fn fuse_shard_probs(rec: &ShardRecord, opt_ids: &[String], probs_ai: &[f64]) -> Vec<f32> {
    let is_oov_spell = rec.category == "spelling" && rec.is_oov;
    let gamma = if is_oov_spell {
        GAMMA_OOV
    } else {
        GAMMA_IN_VOCAB
    };
    let keep_stat = if is_oov_spell {
        KEEP_ORIG_OOV_STAT
    } else {
        0.0
    };
    let best_stat = rec.candidates.first().map_or(0.0, |c| c.stat_score);
    let fused_raw: Vec<f64> = opt_ids
        .iter()
        .enumerate()
        .map(|(i, oid)| {
            let is_keep = oid == KEEP_ORIGINAL_OPTION_ID;
            let centered = if is_keep {
                keep_stat
            } else {
                rec.candidates
                    .get(i)
                    .map_or(0.0, |c| c.stat_score - best_stat)
            };
            let penalty = if is_keep { 0.0 } else { gamma };
            BETA.mul_add(probs_ai[i].clamp(1e-6, 1.0).ln(), ALPHA * centered) - penalty
        })
        .collect();
    let max_f = fused_raw.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = fused_raw.iter().map(|&v| (v - max_f).exp()).collect();
    let sum_e: f64 = exps.iter().sum::<f64>().max(1e-12);
    exps.iter().map(|&e| (e / sum_e) as f32).collect()
}

fn evaluate_shard_record(
    runner: &mut MlmBenchRunner,
    rec: &ShardRecord,
    stats: &mut ShardEvalStats,
) -> Result<(), String> {
    let mut masked = String::with_capacity(rec.sentence.len() + MASK_TOKEN.len());
    masked.push_str(&rec.sentence[..rec.start_byte]);
    masked.push_str(MASK_TOKEN);
    masked.push_str(&rec.sentence[rec.end_byte..]);

    let mut opt_ids: Vec<String> = Vec::with_capacity(rec.candidates.len() + 1);
    let mut words: Vec<&str> = Vec::with_capacity(rec.candidates.len() + 1);
    for (idx, c) in rec.candidates.iter().take(5).enumerate() {
        opt_ids.push(format!("alt_{idx}"));
        words.push(c.word.as_str());
    }
    let has_orig = rec
        .candidates
        .iter()
        .any(|c| c.word.eq_ignore_ascii_case(&rec.original));
    if !has_orig && !rec.original.trim().is_empty() {
        opt_ids.push(KEEP_ORIGINAL_OPTION_ID.to_string());
        words.push(rec.original.as_str());
    }
    let Some(gold_idx) = opt_ids.iter().position(|id| id == &rec.gold_option_id) else {
        return Ok(());
    };

    let t0 = Instant::now();
    let logits = runner.score_options(masked.trim(), &words)?;
    stats.times_us.push(t0.elapsed().as_micros());

    let raw_pred = logits
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(0, |(i, _)| i);
    if raw_pred == gold_idx {
        stats.raw_hits += 1;
    }

    let probs_ai = softmax_temp(&logits, MLM_TEMP_CHOICE);
    let fused_probs = fuse_shard_probs(rec, &opt_ids, &probs_ai);
    let (pred, pred_p) = fused_probs
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 0.0));
    let pred_is_keep = opt_ids[pred] == KEEP_ORIGINAL_OPTION_ID;
    let gold_is_keep = rec.gold_option_id == KEEP_ORIGINAL_OPTION_ID;

    if pred == gold_idx {
        stats.fused_hits += 1;
    }
    if gold_is_keep {
        stats.keep_total += 1;
        if !pred_is_keep && pred_p >= TAU_AUTO {
            stats.keep_false_auto += 1;
        }
    }
    if !pred_is_keep && pred_p >= TAU_AUTO {
        stats.auto_total += 1;
        if pred == gold_idx {
            stats.auto_hits += 1;
        }
    }
    Ok(())
}

fn print_shard_summary(shard_path: &Path, stats: &mut ShardEvalStats, wall_s: f64) {
    let n = stats.times_us.len();
    stats.times_us.sort_unstable();
    println!("\n=== Held-Out Shard Benchmark ({n} slates) ===");
    println!("Shard:      {}", shard_path.display());
    println!(
        "Latency:    mean={:.2}ms  p50={:.2}ms  p95={:.2}ms  max={:.2}ms  ({:.1} slates/s)",
        mean_ms(&stats.times_us),
        percentile_ms(&stats.times_us, 50),
        percentile_ms(&stats.times_us, 95),
        percentile_ms(&stats.times_us, 100),
        (n as f64) / wall_s
    );
    let auto_prec = if stats.auto_total > 0 {
        (stats.auto_hits as f64) / (stats.auto_total as f64)
    } else {
        1.0
    };
    let keep_fpr = if stats.keep_total > 0 {
        (stats.keep_false_auto as f64) / (stats.keep_total as f64)
    } else {
        0.0
    };
    println!(
        "Quality:    RawMLM={:.1}%  FusedTop1={:.1}%  AutoPrec={:.1}%  AutoCov={:.1}%  KeepFPR={:.4}",
        100.0 * (stats.raw_hits as f64) / (n as f64),
        100.0 * (stats.fused_hits as f64) / (n as f64),
        100.0 * auto_prec,
        100.0 * (stats.auto_total as f64) / (n as f64),
        keep_fpr
    );
}

fn run_shard_bench(runner: &mut MlmBenchRunner, shard_path: &Path) -> Result<(), String> {
    let raw = fs::read_to_string(shard_path)
        .map_err(|e| format!("Failed reading {}: {e}", shard_path.display()))?;
    let records: Vec<ShardRecord> = raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<ShardRecord>(l).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    if records.is_empty() {
        return Ok(());
    }

    let mut stats = ShardEvalStats {
        times_us: Vec::with_capacity(records.len()),
        ..ShardEvalStats::default()
    };
    let t_all = Instant::now();
    for rec in &records {
        evaluate_shard_record(runner, rec, &mut stats)?;
    }
    let wall_s = t_all.elapsed().as_secs_f64().max(1e-6);
    print_shard_summary(shard_path, &mut stats, wall_s);
    Ok(())
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let onnx_bytes = fs::metadata(args.model_dir.join("model.onnx"))
        .map_err(|e| format!("model.onnx missing: {e}"))?
        .len();
    println!("=== DistilBERT MLM INT8 Benchmark ===");
    println!(
        "Model:      {} ({:.1} MB) | intra_threads={}",
        args.model_dir.display(),
        (onnx_bytes as f64) / (1024.0 * 1024.0),
        args.threads
    );
    if let Some(dll) = &args.ort_dll {
        println!("ORT DLL:    {}", dll.display());
    }

    let t_load = Instant::now();
    let mut runner = MlmBenchRunner::load(&args.model_dir, args.ort_dll.as_deref(), args.threads)?;
    println!(
        "Cold Load:  {:.1} ms\n",
        (t_load.elapsed().as_micros() as f64) / 1000.0
    );

    let (pick_fwd, _) = run_micro_bench(
        &mut runner,
        "1. Single-Token Pill (4)",
        "Please [MASK] the updated schematic before Friday morning.",
        &["receive", "relieve", "deceive", "achieve"],
        args.iters,
    )?;
    let (pick_rev, _) = run_micro_bench(
        &mut runner,
        "2. Reversed Order (4)",
        "Please [MASK] the updated schematic before Friday morning.",
        &["achieve", "deceive", "relieve", "receive"],
        args.iters,
    )?;
    let _ = run_micro_bench(
        &mut runner,
        "3. Multi-Subword k-[MASK]",
        "Yesterday, my [MASK] and I reviewed the updated schematic.",
        &["collage", "colleague", "college", "colleage"],
        args.iters,
    )?;
    let _ = run_micro_bench(
        &mut runner,
        "4. Homophone Context",
        "The firmware update will [MASK] battery life on older boards.",
        &["effect", "affect"],
        args.iters,
    )?;
    let _ = run_micro_bench(
        &mut runner,
        "5. Code vs Prose (MIXED)",
        "This snippet is [MASK]: Call `proofread_pass1` in crates/gremlin-app/src/main.rs, then review the spelling suggestions.",
        &["prose", "code"],
        args.iters,
    )?;
    println!(
        "Order Invariance: {}",
        if pick_fwd == pick_rev {
            "PASS (0.0% flip)"
        } else {
            "FAIL (order flip detected)"
        }
    );

    if let Some(shard) = &args.shard_path {
        run_shard_bench(&mut runner, shard)?;
    }
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("bench_mlm error: {err}");
        process::exit(1);
    }
}
