/*
######################################################
||                                                  ||
||  File:       export_calib_dataset.rs             ||
||  Abstract:   Stage 1.5 calibration shard builder.||
||  Date:       12/25/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Offline CLI binary that feeds 4-field seed records (`sentence`, `original`,
//! `gold_word`, `expected_auth_tier`) through Word Gremlin's live Stage 1
//! [`lexical::LexicalEngine`] and Stage 2 [`gate::evaluate_early_exit`] to emit
//! `SPEC-WG-CALIB-001` `train_calib.jsonl`, `val_calib.jsonl`, and `test_calib.jsonl`
//! shards, optionally caching raw INT8 `distilbert-mlm-int8` log-probs via ONNX Runtime.

use std::collections::HashMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process;

use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokenizers::Tokenizer;

use crate::gate::evaluate_early_exit;
use crate::lexical::{CandidateFeatures, LexicalEngine};

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "CLI binary reuses shared gate module without calling every helper"
    )
)]
#[path = "../proofread/gate.rs"]
mod gate;
#[expect(
    dead_code,
    reason = "CLI binary reuses shared lexical module without calling every UI helper"
)]
#[path = "../lexical.rs"]
mod lexical;
#[path = "../phonetic.rs"]
mod phonetic;

const SCHEMA_VERSION: u8 = 1;
const MAX_RANKED_ALTS: usize = 5;
const MLM_MAX_TOKENS: usize = 512;
const MASK_TOKEN: &str = "[MASK]";
const DEFAULT_MASK_TOKEN_ID: u32 = 103;
const DEFAULT_UNK_TOKEN_ID: u32 = 100;
const MAX_CANDIDATE_SUBWORDS: usize = 6;
const OOV_FALLBACK_LOG_PROB: f32 = -18.0;
const KEEP_ORIGINAL_OPTION_ID: &str = "keep_original";

struct CliArgs {
    seeds_path: PathBuf,
    assets_dir: PathBuf,
    out_dir: PathBuf,
    score_onnx_dir: Option<PathBuf>,
    ort_dll_path: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
struct SeedInput {
    sentence: String,
    original: String,
    gold_word: String,
    #[serde(default = "default_tier")]
    expected_auth_tier: String,
}

fn default_tier() -> String {
    "auto_correct".to_string()
}

#[derive(Debug, Serialize)]
struct CalibCandidate {
    word: String,
    stat_score: f64,
    edit_distance: usize,
    phonetic_distance: usize,
    qwerty_penalty: f64,
    in_core_dict: bool,
    gloss: Option<String>,
}

#[derive(Debug, Serialize)]
struct CalibRecord {
    schema_version: u8,
    id: String,
    split: &'static str,
    gate_reason: &'static str,
    difficulty: &'static str,
    category: String,
    is_oov: bool,
    sentence: String,
    start_byte: usize,
    end_byte: usize,
    original: String,
    original_gloss: Option<String>,
    candidates: Vec<CalibCandidate>,
    gold_option_id: String,
    gold_word: String,
    expected_auth_tier: String,
    provenance: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    option_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    raw_logits: Option<Vec<f32>>,
}

struct OnnxScorer {
    session: Session,
    tokenizer: Tokenizer,
    mask_token_id: u32,
    unk_token_id: u32,
}

#[derive(Default)]
struct ExportStats {
    total_seeds: usize,
    no_issue_match: usize,
    singleton_dropped: usize,
    quick_break_dropped: usize,
    stage1_recall_miss: usize,
    admitted: usize,
    by_reason: HashMap<&'static str, usize>,
}

fn parse_args() -> Result<CliArgs, String> {
    let mut seeds_path: Option<PathBuf> = None;
    let mut assets_dir = PathBuf::from("assets");
    let mut out_dir = PathBuf::from("work/calib/shards");
    let mut score_onnx_dir: Option<PathBuf> = None;
    let mut ort_dll_path: Option<PathBuf> = None;

    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seeds" => seeds_path = Some(PathBuf::from(next_arg(&mut args, "--seeds")?)),
            "--assets-dir" => assets_dir = PathBuf::from(next_arg(&mut args, "--assets-dir")?),
            "--out-dir" => out_dir = PathBuf::from(next_arg(&mut args, "--out-dir")?),
            "--score-onnx" => {
                score_onnx_dir = Some(PathBuf::from(next_arg(&mut args, "--score-onnx")?));
            }
            "--ort-dll" => ort_dll_path = Some(PathBuf::from(next_arg(&mut args, "--ort-dll")?)),
            "--help" | "-h" => {
                print_usage();
                process::exit(0);
            }
            other => return Err(format!("Unknown argument: {other}")),
        }
    }

    let seeds_path = seeds_path.ok_or_else(|| "Missing required --seeds <path>".to_string())?;
    Ok(CliArgs {
        seeds_path,
        assets_dir,
        out_dir,
        score_onnx_dir,
        ort_dll_path,
    })
}

fn next_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("Missing value after {flag}"))
}

fn print_usage() {
    eprintln!(
        "Usage: export_calib_dataset --seeds <seeds.json|jsonl> [--assets-dir assets] \
         [--out-dir calib_model_data/shards] [--score-onnx assets/ranker_models/distilbert-mlm-int8] \
         [--ort-dll <path/to/onnxruntime.dll>]"
    );
}

fn load_seeds(path: &Path) -> Result<Vec<SeedInput>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("Failed reading {}: {err}", path.display()))?;
    let trimmed = raw.trim();
    if trimmed.starts_with('[') {
        serde_json::from_str::<Vec<SeedInput>>(trimmed)
            .map_err(|err| format!("Invalid JSON array in {}: {err}", path.display()))
    } else {
        let mut out = Vec::new();
        for (idx, line) in raw.lines().enumerate() {
            let t = line.trim();
            if t.is_empty() {
                continue;
            }
            let item: SeedInput = serde_json::from_str(t)
                .map_err(|err| format!("Invalid JSONL on line {}: {err}", idx + 1))?;
            out.push(item);
        }
        Ok(out)
    }
}

fn assign_split(group_key: &str) -> &'static str {
    let digest = Sha256::digest(group_key.to_ascii_lowercase().as_bytes());
    let bucket = u16::from_be_bytes([digest[0], digest[1]]) % 100;
    if bucket < 70 {
        "train"
    } else if bucket < 85 {
        "val"
    } else {
        "test"
    }
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(b, _)| b)
}

fn build_masked_slate(rec: &CalibRecord) -> (String, Vec<(String, String)>) {
    let mut masked = String::with_capacity(rec.sentence.len() + MASK_TOKEN.len());
    masked.push_str(&rec.sentence[..rec.start_byte]);
    masked.push_str(MASK_TOKEN);
    masked.push_str(&rec.sentence[rec.end_byte..]);
    let masked_sentence = masked.trim().to_string();

    let mut options = Vec::with_capacity(rec.candidates.len() + 1);
    for (idx, cand) in rec.candidates.iter().take(MAX_RANKED_ALTS).enumerate() {
        options.push((format!("alt_{idx}"), cand.word.clone()));
    }

    let has_orig = rec
        .candidates
        .iter()
        .any(|c| c.word.eq_ignore_ascii_case(&rec.original));
    if !has_orig && !rec.original.trim().is_empty() {
        options.push((KEEP_ORIGINAL_OPTION_ID.to_string(), rec.original.clone()));
    }

    (masked_sentence, options)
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

impl OnnxScorer {
    fn load(model_dir: &Path, ort_dll: Option<&Path>) -> Result<Self, String> {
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
        let intra_threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 4));
        let session = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| e.to_string())?
            .with_intra_threads(intra_threads)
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
            return Err(format!(
                "Expected [1, seq_len, vocab] MLM output, got {dims:?}"
            ));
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

    fn score_slate(
        &mut self,
        masked_sentence: &str,
        options: &[(String, String)],
    ) -> Result<Vec<f32>, String> {
        let mut log_probs_by_k: HashMap<usize, Vec<Vec<f32>>> = HashMap::new();
        let mut logits = Vec::with_capacity(options.len());

        for (_id, word) in options {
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
                logits.push(OOV_FALLBACK_LOG_PROB);
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(entry) = log_probs_by_k.entry(k) {
                let expanded = expand_mask_slots(masked_sentence, k);
                let dist = self.score_masked_positions(&expanded, k)?;
                entry.insert(dist);
            }
            let score = log_probs_by_k
                .get(&k)
                .map_or(OOV_FALLBACK_LOG_PROB, |pos_dists| {
                    mean_subword_log_prob(pos_dists, &subwords)
                });
            logits.push(score);
        }
        Ok(logits)
    }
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

fn build_calib_candidates(
    features: Vec<CandidateFeatures>,
    original: &str,
    engine: &LexicalEngine,
) -> (Vec<CalibCandidate>, Option<String>) {
    let mut gloss_words: Vec<String> = features.iter().map(|f| f.word.clone()).collect();
    gloss_words.push(original.to_string());
    let gloss_map = engine.lookup_short_gloss_batch(&gloss_words);
    let original_gloss = gloss_map.get(&original.to_ascii_lowercase()).cloned();
    let candidates = features
        .into_iter()
        .map(|f| {
            let gloss = gloss_map.get(&f.word.to_ascii_lowercase()).cloned();
            CalibCandidate {
                word: f.word,
                stat_score: f.stat_score,
                edit_distance: f.edit_distance,
                phonetic_distance: f.phonetic_distance,
                qwerty_penalty: f.qwerty_penalty,
                in_core_dict: f.in_core_dict,
                gloss,
            }
        })
        .collect();
    (candidates, original_gloss)
}

fn process_seed(
    idx: usize,
    seed: &SeedInput,
    engine: &LexicalEngine,
    stats: &mut ExportStats,
) -> Option<CalibRecord> {
    let report = engine.inspect(&seed.sentence).ok()?;
    let target = report.issues.into_iter().find(|iss| {
        let sb = char_to_byte(&seed.sentence, iss.start);
        let eb = char_to_byte(&seed.sentence, iss.end);
        seed.sentence
            .get(sb..eb)
            .is_some_and(|s| s.eq_ignore_ascii_case(&seed.original))
    });
    let Some(issue) = target else {
        stats.no_issue_match += 1;
        return None;
    };

    let start_byte = char_to_byte(&seed.sentence, issue.start);
    let end_byte = char_to_byte(&seed.sentence, issue.end);
    let original = seed.sentence[start_byte..end_byte].to_string();
    let features: Vec<CandidateFeatures> = issue
        .candidate_features
        .into_iter()
        .take(MAX_RANKED_ALTS)
        .collect();
    if features.len() < 2 {
        stats.singleton_dropped += 1;
        return None;
    }

    let gate = evaluate_early_exit(&original, &issue.kind, issue.is_oov, &features);
    if gate.fast_exit {
        stats.quick_break_dropped += 1;
        return None;
    }

    let gold_option_id = if seed.gold_word.eq_ignore_ascii_case(&original) {
        KEEP_ORIGINAL_OPTION_ID.to_string()
    } else if let Some(pos) = features
        .iter()
        .position(|c| c.word.eq_ignore_ascii_case(&seed.gold_word))
    {
        format!("alt_{pos}")
    } else {
        stats.stage1_recall_miss += 1;
        return None;
    };

    let (candidates, original_gloss) = build_calib_candidates(features, &original, engine);
    let difficulty = if gold_option_id == "alt_0" {
        "standard"
    } else {
        "hard"
    };
    stats.admitted += 1;
    *stats.by_reason.entry(gate.reason).or_insert(0) += 1;

    Some(CalibRecord {
        schema_version: SCHEMA_VERSION,
        id: format!("calib-{idx:06}"),
        split: assign_split(&seed.gold_word),
        gate_reason: gate.reason,
        difficulty,
        category: issue.kind,
        is_oov: issue.is_oov,
        sentence: seed.sentence.clone(),
        start_byte,
        end_byte,
        original_gloss,
        original,
        candidates,
        gold_option_id,
        gold_word: seed.gold_word.clone(),
        expected_auth_tier: seed.expected_auth_tier.clone(),
        provenance: "live_stage1_export_v1",
        option_ids: None,
        raw_logits: None,
    })
}

fn write_shards(out_dir: &Path, records: &[CalibRecord]) -> Result<(), String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("Failed creating {}: {e}", out_dir.display()))?;
    for split in ["train", "val", "test"] {
        let path = out_dir.join(format!("{split}_calib.jsonl"));
        let file =
            File::create(&path).map_err(|e| format!("Failed creating {}: {e}", path.display()))?;
        let mut writer = BufWriter::new(file);
        let mut count = 0usize;
        for rec in records.iter().filter(|r| r.split == split) {
            let line = serde_json::to_string(rec).map_err(|e| e.to_string())?;
            writeln!(writer, "{line}").map_err(|e| e.to_string())?;
            count += 1;
        }
        writer.flush().map_err(|e| e.to_string())?;
        eprintln!("Wrote {count} records -> {}", path.display());
    }
    Ok(())
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let seeds = load_seeds(&args.seeds_path)?;
    let db_path = args.assets_dir.join("dict.db");
    let fst_path = args.assets_dir.join("lexicon.fst");
    let engine = LexicalEngine::new(db_path, &fst_path).map_err(|e| e.to_string())?;

    let mut stats = ExportStats {
        total_seeds: seeds.len(),
        ..ExportStats::default()
    };
    let mut admitted = Vec::new();
    for (idx, seed) in seeds.iter().enumerate() {
        if let Some(rec) = process_seed(idx + 1, seed, &engine, &mut stats) {
            admitted.push(rec);
        }
    }

    if let Some(model_dir) = &args.score_onnx_dir {
        let mut scorer = OnnxScorer::load(model_dir, args.ort_dll_path.as_deref())?;
        for rec in &mut admitted {
            let (masked_sentence, options) = build_masked_slate(rec);
            let logits = scorer.score_slate(&masked_sentence, &options)?;
            rec.option_ids = Some(options.into_iter().map(|(id, _)| id).collect());
            rec.raw_logits = Some(logits);
        }
    }

    write_shards(&args.out_dir, &admitted)?;
    eprintln!(
        "Summary: seeds={} admitted={} quick_break_dropped={} singleton_dropped={} \
         no_issue_match={} stage1_recall_miss={}",
        stats.total_seeds,
        stats.admitted,
        stats.quick_break_dropped,
        stats.singleton_dropped,
        stats.no_issue_match,
        stats.stage1_recall_miss
    );
    for (reason, count) in &stats.by_reason {
        eprintln!("  - {reason}: {count}");
    }
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("export_calib_dataset error: {err}");
        process::exit(1);
    }
}
