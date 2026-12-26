/*
######################################################
||                                                  ||
||  File:       export_calib_dataset.rs             ||
||  Abstract:   Stage 1.5 calibration shard builder.||
||  Date:       12/25/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Offline CLI binary that feeds 4-field seed records (`sentence`, `original`,
//! `gold_word`, `expected_auth_tier`) through Word Gremlin's live Stage 1
//! [`lexical::LexicalEngine`] and Stage 2 [`gate::evaluate_early_exit`] to emit
//! `SPEC-WG-CALIB-001` `train_calib.jsonl`, `val_calib.jsonl`, and `test_calib.jsonl`
//! shards, optionally caching raw INT8 `safedecide-140m` logits via ONNX Runtime.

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

use crate::gate::evaluate_early_exit;
use crate::lexical::{CandidateFeatures, LexicalEngine};

const SCHEMA_VERSION: u8 = 1;
const MAX_RANKED_ALTS: usize = 5;
const CROSS_ENCODER_MAX_TOKENS: usize = 512;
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
         [--out-dir work/calib/shards] [--score-onnx assets/decision_models/safedecide-140m] \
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

fn build_prompts(rec: &CalibRecord) -> Vec<(String, String, String)> {
    let raw = rec.sentence.as_bytes();
    let trimmed = rec.sentence.trim();
    let question = format!(
        "Select the best replacement for '{}' in this sentence, or keep the original word.",
        rec.original
    );
    let mut prompts = Vec::with_capacity(rec.candidates.len() + 1);

    for (idx, cand) in rec.candidates.iter().take(MAX_RANKED_ALTS).enumerate() {
        let mut cand_sent = String::with_capacity(rec.sentence.len() + cand.word.len());
        cand_sent.push_str(&rec.sentence[..rec.start_byte]);
        cand_sent.push_str(&cand.word);
        cand_sent.push_str(&rec.sentence[rec.end_byte..]);
        let cs = cand_sent.trim();
        let desc = match cand.gloss.as_deref().map(str::trim) {
            Some(g) if !g.is_empty() => format!("{cs} | {} {g}", cand.word),
            _ => cs.to_string(),
        };
        let text_a = format!("[choice] option: {} — {desc} || question: {question}", cand.word);
        prompts.push((format!("alt_{idx}"), text_a, trimmed.to_string()));
    }

    let has_orig = rec
        .candidates
        .iter()
        .any(|c| c.word.eq_ignore_ascii_case(&rec.original));
    if !has_orig && !raw.is_empty() {
        let desc = match rec.original_gloss.as_deref().map(str::trim) {
            Some(g) if !g.is_empty() => {
                format!(
                    "Keep '{}' unchanged: {trimmed} | {} {g}",
                    rec.original, rec.original
                )
            }
            _ => format!("Keep '{}' unchanged: {trimmed}", rec.original),
        };
        let text_a = format!("[choice] option: {} — {desc} || question: {question}", rec.original);
        prompts.push((KEEP_ORIGINAL_OPTION_ID.to_string(), text_a, trimmed.to_string()));
    }

    prompts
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
        let session = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|e| e.to_string())?
            .with_intra_threads(1)
            .map_err(|e| e.to_string())?
            .commit_from_file(model_dir.join("model.onnx"))
            .map_err(|e| format!("Failed loading model.onnx: {e}"))?;
        let tokenizer = Tokenizer::from_file(model_dir.join("tokenizer.json"))
            .map_err(|e| format!("Failed loading tokenizer.json: {e}"))?;
        Ok(Self { session, tokenizer })
    }

    fn score_prompts(&mut self, prompts: &[(String, String, String)]) -> Result<Vec<f32>, String> {
        let expects_types = self
            .session
            .inputs()
            .iter()
            .any(|i| i.name() == "token_type_ids");
        let mut logits = Vec::with_capacity(prompts.len());

        for (_id, text_a, text_b) in prompts {
            let enc = self
                .tokenizer
                .encode((text_a.as_str(), text_b.as_str()), true)
                .map_err(|e| e.to_string())?;
            let len = enc.get_ids().len().clamp(1, CROSS_ENCODER_MAX_TOKENS);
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

            let outputs = if expects_types {
                let types: Vec<i64> = enc
                    .get_type_ids()
                    .iter()
                    .take(len)
                    .map(|&x| i64::from(x))
                    .collect();
                let types_t = Tensor::from_array((shape, types)).map_err(|e| e.to_string())?;
                self.session
                    .run(ort::inputs![
                        "input_ids" => ids_t,
                        "attention_mask" => mask_t,
                        "token_type_ids" => types_t,
                    ])
                    .map_err(|e| e.to_string())?
            } else {
                self.session
                    .run(ort::inputs!["input_ids" => ids_t, "attention_mask" => mask_t])
                    .map_err(|e| e.to_string())?
            };

            let (_, raw) = outputs[0]
                .try_extract_tensor::<f32>()
                .map_err(|e| e.to_string())?;
            let logit = if raw.len() == 2 {
                raw[1] - raw[0]
            } else {
                raw.first().copied().unwrap_or(0.0)
            };
            logits.push(logit);
        }
        Ok(logits)
    }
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

    let is_keep = seed.gold_word.eq_ignore_ascii_case(&original);
    let gold_option_id = if is_keep {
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

    let mut gloss_words: Vec<String> = features.iter().map(|f| f.word.clone()).collect();
    gloss_words.push(original.clone());
    let gloss_map = engine.lookup_short_gloss_batch(&gloss_words);

    let candidates: Vec<CalibCandidate> = features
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
        original_gloss: gloss_map.get(&original.to_ascii_lowercase()).cloned(),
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
            let prompts = build_prompts(rec);
            let logits = scorer.score_prompts(&prompts)?;
            rec.option_ids = Some(prompts.into_iter().map(|(id, _, _)| id).collect());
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
