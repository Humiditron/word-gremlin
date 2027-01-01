/*
######################################################
||                                                  ||
||  File:       main.rs                             ||
||  Abstract:   Ettin-68M GEC ONNX sidecar worker.  ||
||  Date:       12/27/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Out-of-process Ettin-68M Selective-INT8 `GECToR` worker (`wg-gec-worker`).
//!
//! Executes Stage 3 ONNX inference strictly on `CPUExecutionProvider` with
//! length-prefixed (`u32 LE` + UTF-8 JSON) stdio IPC and exits cleanly after
//! `SESSION_IDLE_UNLOAD_SEC` (`300 s`) of inactivity so the OS immediately
//! reclaims 100% of ONNX Runtime working-set memory (`SPEC-WG-GEC-IMPL-001`).

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufWriter};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use gremlin_protocol::gec::{
    CalibrationLock, DEFAULT_IDLE_UNLOAD_SEC, DEFAULT_INTRA_OP_THREADS, GecEditProposal,
    GecEditTier, GecWorkerRequest, GecWorkerResponse, MAX_INPUT_BYTES, MAX_STAGE3_TOKENS,
    MAX_STAGE3_TOKENS_HARD, PROTECTED_TOKEN, TAG_KEEP_ID, TAG_VOCAB_SIZE, read_frame,
    tokenize_words, verify_bundle_checksums, write_frame,
};
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use thiserror::Error;
use tokenizers::{EncodeInput, InputSequence, Tokenizer};

#[derive(Debug, Error)]
enum WorkerError {
    #[error("CLI argument error: {0}")]
    Args(String),
    #[error("ERR_MODEL_CORRUPT: {0}")]
    ModelCorrupt(String),
    #[error("ERR_RUNTIME_UNAVAILABLE: {0}")]
    RuntimeUnavailable(String),
    #[error("inference error: {0}")]
    Inference(String),
}

struct CliArgs {
    model_dir: PathBuf,
    ort_dll: Option<PathBuf>,
    idle_timeout_sec: u64,
    intra_threads: usize,
}

fn parse_args() -> Result<CliArgs, WorkerError> {
    let mut args = std::env::args().skip(1);
    let mut model_dir: Option<PathBuf> = None;
    let mut ort_dll: Option<PathBuf> = None;
    let mut idle_timeout_sec = DEFAULT_IDLE_UNLOAD_SEC;
    let mut intra_threads = DEFAULT_INTRA_OP_THREADS;

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--model-dir" => {
                let val = args
                    .next()
                    .ok_or_else(|| WorkerError::Args("--model-dir requires a path".to_string()))?;
                model_dir = Some(PathBuf::from(val));
            }
            "--ort-dll" => {
                let val = args
                    .next()
                    .ok_or_else(|| WorkerError::Args("--ort-dll requires a path".to_string()))?;
                ort_dll = Some(PathBuf::from(val));
            }
            "--idle-timeout-sec" => {
                let val = args.next().ok_or_else(|| {
                    WorkerError::Args("--idle-timeout-sec requires an integer".to_string())
                })?;
                idle_timeout_sec = val.parse::<u64>().map_err(|err| {
                    WorkerError::Args(format!("invalid --idle-timeout-sec: {err}"))
                })?;
            }
            "--intra-threads" => {
                let val = args.next().ok_or_else(|| {
                    WorkerError::Args("--intra-threads requires an integer".to_string())
                })?;
                intra_threads = val
                    .parse::<usize>()
                    .map_err(|err| WorkerError::Args(format!("invalid --intra-threads: {err}")))?
                    .clamp(1, 16);
            }
            other => {
                return Err(WorkerError::Args(format!("unknown argument: {other}")));
            }
        }
    }

    let model_dir =
        model_dir.ok_or_else(|| WorkerError::Args("missing required --model-dir".to_string()))?;
    Ok(CliArgs {
        model_dir,
        ort_dll,
        idle_timeout_sec,
        intra_threads,
    })
}

fn init_ort_env(dll_path: Option<&Path>) -> Result<ort::environment::Environment, WorkerError> {
    let owned = dll_path.map(Path::to_path_buf);
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        if let Some(path) = owned {
            ort::init_from(&path)
                .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
                .with_telemetry(false)
                .build()
                .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))
        } else {
            ort::init()
                .with_telemetry(false)
                .build()
                .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))
        }
    }));

    match res {
        Ok(inner) => inner,
        Err(panic_payload) => {
            let msg = panic_payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| {
                    panic_payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                })
                .unwrap_or_else(|| "ONNX Runtime dynamic library failed to load".to_string());
            Err(WorkerError::RuntimeUnavailable(msg))
        }
    }
}

fn load_tag_vocab(path: &Path) -> Result<Vec<String>, WorkerError> {
    let raw = fs::read_to_string(path)
        .map_err(|err| WorkerError::ModelCorrupt(format!("tag_vocab.json read failed: {err}")))?;
    let map: HashMap<String, usize> = serde_json::from_str(&raw)
        .map_err(|err| WorkerError::ModelCorrupt(format!("tag_vocab.json parse failed: {err}")))?;
    if map.len() != TAG_VOCAB_SIZE {
        return Err(WorkerError::ModelCorrupt(format!(
            "tag_vocab.json has {} entries, expected {TAG_VOCAB_SIZE}",
            map.len()
        )));
    }
    let mut id_to_tag = vec![String::new(); TAG_VOCAB_SIZE];
    for (tag, id) in map {
        let Some(slot) = id_to_tag.get_mut(id) else {
            return Err(WorkerError::ModelCorrupt(format!(
                "tag_vocab.json contains out-of-range id {id} for '{tag}'"
            )));
        };
        *slot = tag;
    }
    if id_to_tag.first().map(String::as_str) != Some("$KEEP") {
        return Err(WorkerError::ModelCorrupt(
            "tag_vocab.json id 0 must be '$KEEP'".to_string(),
        ));
    }
    Ok(id_to_tag)
}

fn load_calibration_lock(path: &Path) -> Result<CalibrationLock, WorkerError> {
    let raw = fs::read_to_string(path).map_err(|err| {
        WorkerError::ModelCorrupt(format!("calibration_lock.json read failed: {err}"))
    })?;
    let cal: CalibrationLock = serde_json::from_str(&raw).map_err(|err| {
        WorkerError::ModelCorrupt(format!("calibration_lock.json parse failed: {err}"))
    })?;
    if !cal.calibration_temp.is_finite() || cal.calibration_temp <= 0.0 {
        return Err(WorkerError::ModelCorrupt(format!(
            "invalid calibration_temp: {}",
            cal.calibration_temp
        )));
    }
    Ok(cal)
}

struct EttinGecEngine {
    session: Session,
    tokenizer: Tokenizer,
    id_to_tag: Vec<String>,
    cal: CalibrationLock,
}

impl EttinGecEngine {
    fn load(args: &CliArgs) -> Result<Self, WorkerError> {
        verify_bundle_checksums(&args.model_dir)
            .map_err(|err| WorkerError::ModelCorrupt(err.to_string()))?;

        let cal = load_calibration_lock(&args.model_dir.join("calibration_lock.json"))?;
        let id_to_tag = load_tag_vocab(&args.model_dir.join("tag_vocab.json"))?;
        let tokenizer =
            Tokenizer::from_file(args.model_dir.join("tokenizer.json")).map_err(|err| {
                WorkerError::ModelCorrupt(format!("tokenizer.json load failed: {err}"))
            })?;

        let env = init_ort_env(args.ort_dll.as_deref())?;
        let onnx_path = args.model_dir.join("ettin_gec_int8.onnx");
        let session = Session::builder(&env)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
            .with_optimization_level(GraphOptimizationLevel::Level2)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
            .with_parallel_execution(false)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
            .with_inter_threads(1)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
            .with_intra_threads(args.intra_threads)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
            .with_memory_pattern(false)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?
            .commit_from_file(&onnx_path)
            .map_err(|err| WorkerError::RuntimeUnavailable(err.to_string()))?;

        Ok(Self {
            session,
            tokenizer,
            id_to_tag,
            cal,
        })
    }

    fn handle_request(&mut self, req: &GecWorkerRequest) -> GecWorkerResponse {
        let t0 = Instant::now();
        if req.words.is_none() && req.text.trim().is_empty() {
            return GecWorkerResponse {
                id: req.id,
                elapsed_ms: elapsed_ms_f64(t0),
                edits: Vec::new(),
                error: Some("ERR_INPUT_EMPTY".to_string()),
            };
        }
        if req.text.len() > MAX_INPUT_BYTES {
            return GecWorkerResponse {
                id: req.id,
                elapsed_ms: elapsed_ms_f64(t0),
                edits: Vec::new(),
                error: Some("ERR_INPUT_TOO_LARGE".to_string()),
            };
        }

        let words: Vec<String> = match &req.words {
            Some(pre) => pre.clone(),
            None => tokenize_words(&req.text),
        };
        if words.is_empty() {
            return GecWorkerResponse {
                id: req.id,
                elapsed_ms: elapsed_ms_f64(t0),
                edits: Vec::new(),
                error: Some("ERR_INPUT_EMPTY".to_string()),
            };
        }

        let max_tokens = req
            .max_tokens
            .unwrap_or(MAX_STAGE3_TOKENS)
            .clamp(16, MAX_STAGE3_TOKENS_HARD);

        match self.predict_words(&words, max_tokens) {
            Ok(edits) => GecWorkerResponse {
                id: req.id,
                elapsed_ms: elapsed_ms_f64(t0),
                edits,
                error: None,
            },
            Err(err) => GecWorkerResponse {
                id: req.id,
                elapsed_ms: elapsed_ms_f64(t0),
                edits: Vec::new(),
                error: Some(err.to_string()),
            },
        }
    }

    fn predict_words(
        &mut self,
        words: &[String],
        max_tokens: usize,
    ) -> Result<Vec<GecEditProposal>, WorkerError> {
        let word_refs: Vec<&str> = words.iter().map(String::as_str).collect();
        let encoding = self
            .tokenizer
            .encode(
                EncodeInput::Single(InputSequence::PreTokenized(word_refs.into())),
                true,
            )
            .map_err(|err| WorkerError::Inference(format!("tokenization failed: {err}")))?;

        let raw_ids = encoding.get_ids();
        let raw_mask = encoding.get_attention_mask();
        let raw_word_ids = encoding.get_word_ids();
        let seq_len = raw_ids.len().min(max_tokens);
        if seq_len < 2 {
            return Ok(Vec::new());
        }

        let input_ids: Vec<i64> = raw_ids
            .iter()
            .take(seq_len)
            .map(|&id| i64::from(id))
            .collect();
        let attention_mask: Vec<i64> = raw_mask
            .iter()
            .take(seq_len)
            .map(|&m| i64::from(m))
            .collect();

        let ids_tensor = Tensor::from_array(([1usize, seq_len], input_ids))
            .map_err(|err| WorkerError::Inference(err.to_string()))?;
        let mask_tensor = Tensor::from_array(([1usize, seq_len], attention_mask))
            .map_err(|err| WorkerError::Inference(err.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
            ])
            .map_err(|err| WorkerError::Inference(err.to_string()))?;

        let (tag_raw, det_raw, out_seq_len) = extract_output_slices(&outputs, seq_len)?;
        Ok(collect_proposals_inner(&ProposalInputs {
            id_to_tag: &self.id_to_tag,
            cal: self.cal,
            words,
            raw_word_ids,
            out_seq_len,
            tag_raw,
            det_raw,
        }))
    }
}

fn extract_output_slices<'a>(
    outputs: &'a ort::session::SessionOutputs<'_>,
    seq_len: usize,
) -> Result<(&'a [f32], &'a [f32], usize), WorkerError> {
    let tag_val = outputs
        .get("tag_logits")
        .ok_or_else(|| WorkerError::Inference("missing tag_logits output".to_string()))?;
    let det_val = outputs
        .get("detect_logits")
        .ok_or_else(|| WorkerError::Inference("missing detect_logits output".to_string()))?;
    let (tag_shape, tag_raw) = tag_val
        .try_extract_tensor::<f32>()
        .map_err(|err| WorkerError::Inference(format!("tag_logits extract failed: {err}")))?;
    let (det_shape, det_raw) = det_val
        .try_extract_tensor::<f32>()
        .map_err(|err| WorkerError::Inference(format!("detect_logits extract failed: {err}")))?;

    let tag_dims: &[i64] = tag_shape;
    let det_dims: &[i64] = det_shape;
    let valid_shapes = matches!(
        (tag_dims, det_dims),
        ([1, _, t_vocab], [1, _, 2]) if *t_vocab == TAG_VOCAB_SIZE as i64
    );
    if !valid_shapes {
        return Err(WorkerError::Inference(format!(
            "unexpected ONNX output shapes: tag={tag_dims:?}, detect={det_dims:?}"
        )));
    }

    let tag_seq = tag_dims.get(1).copied().unwrap_or(0);
    let det_seq = det_dims.get(1).copied().unwrap_or(0);
    let out_seq_len = usize::try_from(tag_seq)
        .unwrap_or(0)
        .min(usize::try_from(det_seq).unwrap_or(0))
        .min(seq_len);
    Ok((tag_raw, det_raw, out_seq_len))
}

struct ProposalInputs<'a> {
    id_to_tag: &'a [String],
    cal: CalibrationLock,
    words: &'a [String],
    raw_word_ids: &'a [Option<u32>],
    out_seq_len: usize,
    tag_raw: &'a [f32],
    det_raw: &'a [f32],
}

fn collect_proposals_inner(inp: &ProposalInputs<'_>) -> Vec<GecEditProposal> {
    let mut proposals = Vec::new();
    let start_target = PositionTarget {
        pos: 0,
        word_idx: -1,
        word: "$START",
        start_only_append: true,
    };
    if let Some(start_prop) = evaluate_position(
        inp.id_to_tag,
        inp.cal,
        &start_target,
        inp.tag_raw,
        inp.det_raw,
    ) {
        proposals.push(start_prop);
    }

    let mut seen_words = HashSet::with_capacity(inp.words.len());
    for (pos, word_id_opt) in inp.raw_word_ids.iter().take(inp.out_seq_len).enumerate() {
        let Some(wid_u32) = *word_id_opt else {
            continue;
        };
        let wid = wid_u32 as usize;
        if !seen_words.insert(wid) {
            continue;
        }
        let Some(word) = inp.words.get(wid) else {
            continue;
        };
        if word == PROTECTED_TOKEN {
            continue;
        }
        let Ok(word_idx) = i32::try_from(wid) else {
            continue;
        };
        let target = PositionTarget {
            pos,
            word_idx,
            word,
            start_only_append: false,
        };
        if let Some(prop) =
            evaluate_position(inp.id_to_tag, inp.cal, &target, inp.tag_raw, inp.det_raw)
        {
            proposals.push(prop);
        }
    }
    proposals
}

struct PositionTarget<'a> {
    pos: usize,
    word_idx: i32,
    word: &'a str,
    start_only_append: bool,
}

fn evaluate_position(
    id_to_tag: &[String],
    cal: CalibrationLock,
    target: &PositionTarget<'_>,
    tag_raw: &[f32],
    det_raw: &[f32],
) -> Option<GecEditProposal> {
    let det_base = target.pos.checked_mul(2)?;
    let z_keep = f64::from(*det_raw.get(det_base)?);
    let z_edit = f64::from(*det_raw.get(det_base + 1)?);
    let p_edit = calibrated_edit_prob(z_keep, z_edit, cal.calibration_temp);
    if p_edit < cal.min_error_probability || p_edit < cal.tau_suggest {
        return None;
    }

    let tag_base = target.pos.checked_mul(TAG_VOCAB_SIZE)?;
    let tag_slice = tag_raw.get(tag_base..tag_base.checked_add(TAG_VOCAB_SIZE)?)?;
    let best_tag_id = argmax_with_keep_bias(tag_slice, cal.keep_bias);
    if best_tag_id == TAG_KEEP_ID {
        return None;
    }

    let tag = id_to_tag.get(best_tag_id)?;
    if target.start_only_append && !tag.starts_with("$APPEND_") {
        return None;
    }

    let tier = if p_edit >= cal.tau_auto {
        GecEditTier::AutoCorrect
    } else {
        GecEditTier::Suggest
    };

    Some(GecEditProposal {
        word_idx: target.word_idx,
        word: target.word.to_string(),
        tag: tag.clone(),
        p_edit: (p_edit * 10_000.0).round() as f32 / 10_000.0,
        tier,
    })
}

fn calibrated_edit_prob(z_keep: f64, z_edit: f64, t_cal: f64) -> f64 {
    let s_keep = z_keep / t_cal;
    let s_edit = z_edit / t_cal;
    let max_val = s_keep.max(s_edit);
    let e_keep = (s_keep - max_val).exp();
    let e_edit = (s_edit - max_val).exp();
    let sum = e_keep + e_edit;
    if sum <= f64::EPSILON || !sum.is_finite() {
        0.0
    } else {
        e_edit / sum
    }
}

fn argmax_with_keep_bias(logits: &[f32], keep_bias: f64) -> usize {
    let mut best_idx = TAG_KEEP_ID;
    let mut best_val = f64::NEG_INFINITY;
    for (idx, &raw) in logits.iter().enumerate() {
        let val = if idx == TAG_KEEP_ID {
            f64::from(raw) + keep_bias
        } else {
            f64::from(raw)
        };
        if val > best_val {
            best_val = val;
            best_idx = idx;
        }
    }
    best_idx
}

fn elapsed_ms_f64(t0: Instant) -> f64 {
    (t0.elapsed().as_secs_f64() * 1_000.0 * 100.0).round() / 100.0
}

fn run_worker() -> Result<(), WorkerError> {
    let args = parse_args()?;
    let t_boot = Instant::now();
    let mut engine = EttinGecEngine::load(&args)?;

    let stdout = io::stdout();
    let mut writer = BufWriter::new(stdout.lock());

    // Emit startup readiness frame (id = 0) with measured cold-load duration.
    let ready = GecWorkerResponse {
        id: 0,
        elapsed_ms: elapsed_ms_f64(t_boot),
        edits: Vec::new(),
        error: None,
    };
    write_frame(&mut writer, &ready)
        .map_err(|err| WorkerError::Inference(format!("failed to emit readiness frame: {err}")))?;

    let (tx, rx) = mpsc::channel::<Result<Option<GecWorkerRequest>, String>>();
    thread::spawn(move || stdin_reader_loop(&tx));

    let mut idle_timeout =
        (args.idle_timeout_sec > 0).then(|| Duration::from_secs(args.idle_timeout_sec));
    loop {
        let next_frame = match idle_timeout {
            Some(timeout) => rx.recv_timeout(timeout),
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match next_frame {
            Ok(Ok(Some(req))) => {
                if req.shutdown {
                    let ack = GecWorkerResponse {
                        id: req.id,
                        elapsed_ms: 0.0,
                        edits: Vec::new(),
                        error: None,
                    };
                    let _ = write_frame(&mut writer, &ack);
                    return Ok(());
                }
                let resp = if let Some(new_sec) = req.set_idle_timeout_sec {
                    idle_timeout = (new_sec > 0).then(|| Duration::from_secs(new_sec));
                    GecWorkerResponse {
                        id: req.id,
                        elapsed_ms: 0.0,
                        edits: Vec::new(),
                        error: None,
                    }
                } else {
                    engine.handle_request(&req)
                };
                if write_frame(&mut writer, &resp).is_err() {
                    return Ok(());
                }
            }
            Ok(Ok(None)) | Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                return Ok(());
            }
            Ok(Err(err)) => {
                eprintln!("wg-gec-worker frame error: {err}");
                return Err(WorkerError::Inference(err));
            }
        }
    }
}

fn stdin_reader_loop(tx: &mpsc::Sender<Result<Option<GecWorkerRequest>, String>>) {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    loop {
        match read_frame::<_, GecWorkerRequest>(&mut reader) {
            Ok(Some(req)) => {
                if tx.send(Ok(Some(req))).is_err() {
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

fn main() -> ExitCode {
    match run_worker() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("wg-gec-worker error: {err}");
            ExitCode::FAILURE
        }
    }
}
