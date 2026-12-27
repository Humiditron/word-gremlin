/*
######################################################
||                                                  ||
||  File:       ranker.rs                           ||
||  Abstract:   Tier 1.5 ONNX ranker backends.      ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tier 1.5 ONNX ranker-model backend (`distilbert-mlm-int8` and user-uploaded custom
//! ONNX masked language models) with lazy loading, deterministic drop/unload (`0 B` retained
//! when closed or disabled), and async post-Pass-1 `MIXED`-block tie-breaking and
//! selection-pill reranking.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokenizers::Tokenizer;

use crate::config::{default_smart_ranking_config, resolve_onnx_runtime_dll_path};
use crate::phonetic::preserve_query_casing;
use crate::proofread::pass2::CancelToken;
use crate::proofread::segmenter::{ParagraphBlock, ParagraphKind};
use crate::proofread::{AuthorizationTier, IssueOrigin, ProofreadIssue, ProofreadReport};

const MLM_TEMP_CHOICE: f32 = 1.544_927_6;
const MLM_TEMP_NOUL: f32 = 1.544_927_6;
const MLM_MAX_TOKENS: usize = 512;
const MASK_TOKEN: &str = "[MASK]";
const DEFAULT_MASK_TOKEN_ID: u32 = 103;
const DEFAULT_UNK_TOKEN_ID: u32 = 100;
const MAX_CANDIDATE_SUBWORDS: usize = 6;
const OOV_FALLBACK_LOG_PROB: f32 = -18.0;
const MAX_SENTENCE_SIDE_BYTES: usize = 480;
const MAX_RANKED_ALTERNATIVES: usize = 5;

/// Recoverable errors returned by Tier 1.5 ONNX decision backends.
#[derive(Debug, Error)]
pub enum RankerError {
    /// Required ONNX model or tokenizer file does not exist on disk.
    #[error("ranker model file missing: {0}")]
    ModelMissing(String),
    /// Tokenizer file could not be loaded or parsed.
    #[error("failed to load tokenizer: {0}")]
    TokenizerLoad(String),
    /// Tokenization failed on an input string.
    #[error("tokenization failed: {0}")]
    TokenizerEncode(String),
    /// ONNX Runtime session creation or inference error.
    #[error("onnx runtime error: {0}")]
    OnnxRuntime(String),
    /// Request failed basic input validation (e.g., fewer than 2 options).
    #[error("invalid decision request: {0}")]
    InvalidRequest(String),
    /// Model produced an unexpected or empty output tensor shape.
    #[error("invalid model output: {0}")]
    InvalidOutput(String),
    /// Backend was invoked while no model was loaded.
    #[error("decision backend is not loaded")]
    NotLoaded,
}

/// Architecture family of a Tier 1.5 ONNX ranker model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RankerModelKind {
    /// Single-pass Fill-Mask MLM (`distilbert-mlm-int8`, exact 0% option-order flip).
    MaskedLm,
    /// User-imported custom ONNX Fill-Mask MLM bundle.
    CustomMaskedLm,
}

/// Task mode controlling temperature calibration and multi-subword PLL normalization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RankerKind {
    /// Discrete multi-option selection (Stage 3b spelling pills, prose vs code; `pll_alpha = 0.00`).
    Choice,
    /// Contextual confusable-word probe (Stage 3c homophones/contractions; `pll_alpha = 0.65`).
    Confusable,
    /// Binary or abstention-calibrated decision.
    Noul,
}

/// Action gate derived from calibrated confidence vs `automate_threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RankerAction {
    /// Confidence met or exceeded the threshold; safe to apply automatically.
    Automate,
    /// Confidence fell below threshold; keep deterministic Tier 1 result.
    Escalate,
}

/// Single candidate option submitted to a [`RankerBackend`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankerOption {
    /// Stable caller-defined identifier for this option.
    pub id: String,
    /// Short display label or replacement string.
    pub label: String,
    /// Optional explanatory description appended during encoding.
    pub description: Option<String>,
}

/// Structured prompt submitted to a [`RankerBackend`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankerRequest {
    /// Context text (paragraph excerpt or surrounding sentence window).
    pub state: String,
    /// Decision question (e.g., `"Is this block prose or code?"`).
    pub question: String,
    /// Candidate options to score (must contain at least 2 entries).
    pub options: Vec<RankerOption>,
    /// Calibration mode (`Choice` or `Noul`).
    pub kind: RankerKind,
    /// Minimum calibrated probability required for [`RankerAction::Automate`].
    pub automate_threshold: f32,
}

/// Calibrated probability distribution and gate action returned by [`RankerBackend::decide`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankerResult {
    /// Softmax probabilities aligned 1:1 with [`RankerRequest::options`].
    pub scores: Vec<f32>,
    /// Index of the highest-scoring option in [`RankerRequest::options`].
    pub best_index: usize,
    /// Calibrated probability of `best_index`.
    pub best_confidence: f32,
    /// Gate decision (`Automate` when `best_confidence >= automate_threshold`).
    pub action: RankerAction,
    /// Wall-clock inference time in milliseconds.
    pub elapsed_ms: u64,
}

const fn default_rank_hotfix() -> bool {
    true
}

/// User-facing configuration for Tier 1.5 Smart Ranking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartRankingConfig {
    /// Master switch; when `false`, zero ONNX memory is allocated.
    pub enabled: bool,
    /// Active model identifier (`"distilbert-mlm-int8"` or `"custom"`).
    pub model_id: String,
    /// Calibrated confidence threshold for automatic re-classification/reranking.
    pub automate_threshold: f32,
    /// Whether to tie-break `MIXED` blocks (prose vs code).
    pub rank_code_vs_prose: bool,
    /// Whether to rerank Tier 1 selection pills (`<= 4` chips).
    pub rank_selection_pills: bool,
    /// Whether to automatically run Stage 1.5 Smart Ranking on multi-word Hot-Fix clips.
    #[serde(default = "default_rank_hotfix")]
    pub rank_hotfix: bool,
}

impl Default for SmartRankingConfig {
    fn default() -> Self {
        default_smart_ranking_config()
    }
}

/// Incremental progress payload emitted on `proofread:smart-rank-update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartRankUpdate {
    /// Active cascade stage (`"code_vs_prose"` or `"selection_pills"`).
    pub stage: String,
    /// Number of Smart Ranking items completed so far.
    pub completed: usize,
    /// Total Smart Ranking items scheduled for this pass.
    pub total: usize,
    /// Updated block ID when `stage == "code_vs_prose"`.
    pub block_id: Option<usize>,
    /// Newly resolved block classification when automated.
    pub resolved_kind: Option<ParagraphKind>,
    /// Updated issue ID when `stage == "selection_pills"`.
    pub issue_id: Option<usize>,
    /// Newly ordered candidate alternatives when automated.
    pub reranked_alternatives: Option<Vec<String>>,
    /// Calibrated confidence of the winning option.
    pub confidence: Option<f32>,
}

/// Pluggable Tier 1.5 ONNX ranker model contract.
pub trait RankerBackend: Send + Sync {
    /// Returns the identifier of the loaded ranker model.
    fn model_id(&self) -> &str;

    /// Scores `req.options` against `req.state` and `req.question`.
    ///
    /// # Returns
    ///
    /// A [`RankerResult`] with calibrated softmax probabilities and gate action.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError`] if validation, tokenization, or ONNX inference fails.
    fn decide(&self, req: &RankerRequest) -> Result<RankerResult, RankerError>;
}

/// Single-pass Fill-Mask MLM adapter (`distilbert-mlm-int8` and custom ONNX MLMs).
///
/// Evaluates `req.state` containing `[MASK]` in a single forward pass for all
/// single-subword candidates (`O(1)` vocabulary lookup), and caches one pass per
/// distinct subword length `k` for multi-subword candidates (mean log-probability).
const PLL_ALPHA_STAGE3B: f32 = 0.00;
const PLL_ALPHA_STAGE3C: f32 = 0.65;

pub struct MaskedLmAdapter {
    model_id: String,
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    max_tokens: usize,
    mask_token_id: u32,
    unk_token_id: u32,
}

impl MaskedLmAdapter {
    /// Loads a Fill-Mask MLM ONNX model and `tokenizer.json` from `model_dir`.
    ///
    /// # Returns
    ///
    /// An initialized [`MaskedLmAdapter`] configured for single-thread CPU inference.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError`] if `model.onnx` or `tokenizer.json` is missing or invalid.
    pub fn load(model_id: &str, model_dir: &Path) -> Result<Self, RankerError> {
        let onnx_path = model_dir.join("model.onnx");
        let tok_path = model_dir.join("tokenizer.json");
        let session = build_onnx_session(&onnx_path)?;
        let tokenizer = load_tokenizer(&tok_path)?;
        let mask_token_id = tokenizer
            .token_to_id(MASK_TOKEN)
            .unwrap_or(DEFAULT_MASK_TOKEN_ID);
        let unk_token_id = tokenizer
            .token_to_id("[UNK]")
            .unwrap_or(DEFAULT_UNK_TOKEN_ID);
        Ok(Self {
            model_id: model_id.to_string(),
            session: Mutex::new(session),
            tokenizer,
            max_tokens: MLM_MAX_TOKENS,
            mask_token_id,
            unk_token_id,
        })
    }
}

impl RankerBackend for MaskedLmAdapter {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn decide(&self, req: &RankerRequest) -> Result<RankerResult, RankerError> {
        validate_request(req)?;
        let t0 = Instant::now();
        let mut session = self
            .session
            .lock()
            .map_err(|err| RankerError::OnnxRuntime(format!("session lock poisoned: {err}")))?;

        let pll_alpha = match req.kind {
            RankerKind::Confusable => PLL_ALPHA_STAGE3C,
            RankerKind::Choice | RankerKind::Noul => PLL_ALPHA_STAGE3B,
        };
        let mut single_mask_dist: Option<Vec<f32>> = None;
        let mut logits = Vec::with_capacity(req.options.len());

        for option in &req.options {
            let subwords = tokenize_candidate(&self.tokenizer, &option.label)?;
            let k = subwords.len();
            if k == 0 || k > MAX_CANDIDATE_SUBWORDS || subwords.contains(&self.unk_token_id) {
                logits.push(OOV_FALLBACK_LOG_PROB);
                continue;
            }
            if k != 1 {
                logits.push(self.score_pll_l2r(&mut session, &req.state, &subwords, pll_alpha)?);
                continue;
            }
            if single_mask_dist.is_none() {
                single_mask_dist = Some(self.score_single_mask_position(&mut session, &req.state)?);
            }
            let score = single_mask_dist
                .as_deref()
                .and_then(|dist| dist.get(subwords[0] as usize).copied())
                .unwrap_or(OOV_FALLBACK_LOG_PROB);
            logits.push(score);
        }

        let temp = match req.kind {
            RankerKind::Choice | RankerKind::Confusable => MLM_TEMP_CHOICE,
            RankerKind::Noul => MLM_TEMP_NOUL,
        };
        finalize_decision(&logits, temp, req.automate_threshold, elapsed_ms(t0))
    }
}

/// Lazy-load and deterministic-drop runtime manager for the active [`RankerBackend`].
///
/// Allocates `0 B` of ONNX runtime memory until [`RankerRuntime::load_from_dir`] is called,
/// and deterministically releases all sessions, tokenizers, and caches on
/// [`RankerRuntime::unload`].
#[derive(Default)]
pub struct RankerRuntime {
    backend: Option<Box<dyn RankerBackend>>,
}

impl RankerRuntime {
    /// Creates an unloaded runtime retaining `0 B` of ONNX memory.
    #[must_use]
    pub fn new() -> Self {
        Self { backend: None }
    }

    /// Returns `true` when a decision backend is currently loaded in memory.
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.backend.is_some()
    }

    /// Returns the identifier of the currently loaded model, if any.
    #[must_use]
    pub fn loaded_model_id(&self) -> Option<&str> {
        self.backend.as_deref().map(RankerBackend::model_id)
    }

    /// Loads `model_id` from `model_dir` if not already loaded, dropping any prior model first.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError`] if the model bundle cannot be loaded.
    pub fn load_from_dir(
        &mut self,
        model_id: &str,
        kind: RankerModelKind,
        model_dir: &Path,
    ) -> Result<(), RankerError> {
        if self.loaded_model_id() == Some(model_id) {
            return Ok(());
        }
        self.unload();
        let loaded: Box<dyn RankerBackend> = match kind {
            RankerModelKind::MaskedLm | RankerModelKind::CustomMaskedLm => {
                Box::new(MaskedLmAdapter::load(model_id, model_dir)?)
            }
        };
        self.backend = Some(loaded);
        Ok(())
    }

    /// Deterministically drops the active ONNX session, tokenizer, and caches.
    pub fn unload(&mut self) {
        self.backend = None;
    }

    /// Executes [`RankerBackend::decide`] on the currently loaded backend.
    ///
    /// # Returns
    ///
    /// A [`RankerResult`] from the active backend.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError::NotLoaded`] if no backend is active, or propagates backend errors.
    pub fn decide(&self, req: &RankerRequest) -> Result<RankerResult, RankerError> {
        let backend = self.backend.as_deref().ok_or(RankerError::NotLoaded)?;
        backend.decide(req)
    }

    /// Returns a shared reference to the loaded backend, if present.
    #[must_use]
    pub fn backend(&self) -> Option<&dyn RankerBackend> {
        self.backend.as_deref()
    }
}

/// Callback type that returns confusable partner words for a lowercase token (backed by `confusables.fst`).
pub type ConfusableLookup<'a> = &'a dyn Fn(&str) -> Vec<String>;

/// Execution context for the post-Pass-1 Smart Ranking cascade.
pub struct SmartRankContext<'a> {
    /// Active Smart Ranking configuration.
    pub config: &'a SmartRankingConfig,
    /// Cooperative cancellation token checked between items.
    pub cancel: &'a CancelToken,
    /// Optional compact dictionary glosses keyed by lowercase word (`dict.db` `short_gloss`).
    pub glosses: Option<&'a HashMap<String, String>>,
    /// Optional data-driven confusable-word lookup backed by `confusables.fst`.
    pub confusables: Option<ConfusableLookup<'a>>,
}

/// Runs the post-Pass-1 Tier 1.5 cascade over `report`:
/// 1. Tie-breaks `MIXED` blocks (prose vs code) when `ctx.config.rank_code_vs_prose` is true.
/// 2. Reranks selection pills (`<= 4` chips) when `ctx.config.rank_selection_pills` is true.
///
/// Emits incremental [`SmartRankUpdate`] progress payloads via `on_update`.
///
/// # Returns
///
/// The number of automated updates applied (`MIXED` blocks resolved + issues reranked).
///
/// # Errors
///
/// Propagates [`RankerError`] if the backend returns an unrecoverable error.
pub fn apply_smart_ranking<F>(
    text: &str,
    report: &mut ProofreadReport,
    backend: &dyn RankerBackend,
    ctx: &SmartRankContext<'_>,
    mut on_update: F,
) -> Result<usize, RankerError>
where
    F: FnMut(SmartRankUpdate),
{
    if !ctx.config.enabled {
        return Ok(0);
    }

    let mixed_indices: Vec<usize> = if ctx.config.rank_code_vs_prose {
        report
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.kind == ParagraphKind::Mixed && b.manual_override.is_none())
            .map(|(idx, _)| idx)
            .collect()
    } else {
        Vec::new()
    };

    let pill_indices: Vec<usize> = if ctx.config.rank_selection_pills {
        report
            .issues
            .iter()
            .enumerate()
            .filter(|(_, issue)| issue.alternatives.len() > 1 && !issue.fast_resolved)
            .map(|(idx, _)| idx)
            .collect()
    } else {
        Vec::new()
    };

    let (confusable_probes, probes_truncated) = if ctx.config.rank_selection_pills
        && let Some(lookup) = ctx.confusables
    {
        collect_confusable_probes(text, &report.blocks, &report.issues, lookup)
    } else {
        (Vec::new(), false)
    };
    report.confusable_probes_truncated = probes_truncated;

    let total = mixed_indices.len() + pill_indices.len() + confusable_probes.len();
    if total == 0 {
        return Ok(0);
    }

    let mut completed = 0usize;
    let mut applied = tie_break_mixed_blocks(
        text,
        &mut report.blocks,
        &mixed_indices,
        backend,
        ctx,
        total,
        &mut completed,
        &mut on_update,
    )?;
    if ctx.cancel.is_cancelled() {
        return Ok(applied);
    }

    applied += rerank_spelling_pills(
        text,
        &mut report.issues,
        &pill_indices,
        backend,
        ctx,
        total,
        &mut completed,
        &mut on_update,
    )?;
    if ctx.cancel.is_cancelled() {
        return Ok(applied);
    }

    let new_confusable_issues = probe_confusable_words(
        text,
        &confusable_probes,
        backend,
        ctx,
        total,
        &mut completed,
        &mut on_update,
    )?;
    let added_confusables = !new_confusable_issues.is_empty();
    applied += new_confusable_issues.len();

    // Stage 4 suppression: remove issues where the 3-tier gate chose Retain (Keep Original / low confidence).
    report
        .issues
        .retain(|issue| issue.auth_tier != AuthorizationTier::Retain);

    if added_confusables {
        report.issues.extend(new_confusable_issues);
        report
            .issues
            .sort_by_key(|issue| (issue.start_byte, issue.end_byte));
        for (idx, issue) in report.issues.iter_mut().enumerate() {
            issue.id = idx;
        }
    }

    Ok(applied)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal smart-ranking sub-stage threads shared progress counters and callback"
)]
fn tie_break_mixed_blocks<F>(
    text: &str,
    blocks: &mut [ParagraphBlock],
    mixed_indices: &[usize],
    backend: &dyn RankerBackend,
    ctx: &SmartRankContext<'_>,
    total: usize,
    completed: &mut usize,
    on_update: &mut F,
) -> Result<usize, RankerError>
where
    F: FnMut(SmartRankUpdate),
{
    let mut applied = 0usize;
    for &block_idx in mixed_indices {
        if ctx.cancel.is_cancelled() {
            return Ok(applied);
        }
        let block = &mut blocks[block_idx];
        let slice = text.get(block.start_byte..block.end_byte).unwrap_or("");
        let req = build_code_vs_prose_request(slice, ctx.config.automate_threshold);
        let res = backend.decide(&req)?;
        *completed += 1;

        let resolved = if res.action == RankerAction::Automate {
            let new_kind = if res.best_index == 0 {
                ParagraphKind::Prose
            } else {
                ParagraphKind::Code
            };
            block.kind = new_kind;
            applied += 1;
            Some(new_kind)
        } else {
            None
        };

        on_update(SmartRankUpdate {
            stage: "code_vs_prose".to_string(),
            completed: *completed,
            total,
            block_id: Some(block.id),
            resolved_kind: resolved,
            issue_id: None,
            reranked_alternatives: None,
            confidence: Some(res.best_confidence),
        });
    }
    Ok(applied)
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal smart-ranking sub-stage threads shared progress counters and callback"
)]
fn rerank_spelling_pills<F>(
    text: &str,
    issues: &mut [ProofreadIssue],
    pill_indices: &[usize],
    backend: &dyn RankerBackend,
    ctx: &SmartRankContext<'_>,
    total: usize,
    completed: &mut usize,
    on_update: &mut F,
) -> Result<usize, RankerError>
where
    F: FnMut(SmartRankUpdate),
{
    let fusion_params = FusionParams {
        tau_auto: ctx.config.automate_threshold,
        ..FusionParams::default()
    };
    let mut applied = 0usize;

    for &issue_idx in pill_indices {
        if ctx.cancel.is_cancelled() {
            return Ok(applied);
        }
        let issue = &mut issues[issue_idx];
        let req =
            build_pill_rerank_request(text, issue, ctx.config.automate_threshold, ctx.glosses);
        let res = backend.decide(&req)?;
        *completed += 1;

        let fused = fuse_candidate_scores(issue, &req, &res.scores, &fusion_params);
        let fused_prob = fused.top_probability;
        let (reranked, auto_applied) = apply_fused_tier_to_issue(issue, fused);
        if auto_applied {
            applied += 1;
        }

        on_update(SmartRankUpdate {
            stage: "selection_pills".to_string(),
            completed: *completed,
            total,
            block_id: None,
            resolved_kind: None,
            issue_id: Some(issue.id),
            reranked_alternatives: reranked,
            confidence: Some(fused_prob),
        });
    }
    Ok(applied)
}

fn apply_fused_tier_to_issue(
    issue: &mut ProofreadIssue,
    fused: FusedDecision,
) -> (Option<Vec<String>>, bool) {
    issue.auth_tier = fused.auth_tier;
    let pct = (fused.top_probability * 100.0).round() as u32;
    let best_label = fused
        .ordered_alternatives
        .first()
        .map_or("", String::as_str);
    let runner_up = fused.ordered_alternatives.get(1).map_or("", String::as_str);

    match fused.auth_tier {
        AuthorizationTier::AutoCorrect => {
            if let Some(best) = fused.ordered_alternatives.first() {
                issue.suggestion.clone_from(best);
            }
            issue.rank_note = Some(if runner_up.is_empty() {
                format!("Auto-picked \"{best_label}\" ({pct}%)")
            } else {
                format!("Auto-picked \"{best_label}\" over \"{runner_up}\" ({pct}%)")
            });
            issue.alternatives.clone_from(&fused.ordered_alternatives);
            issue.origin = IssueOrigin::SmartRanked;
            (Some(fused.ordered_alternatives), true)
        }
        AuthorizationTier::Suggest => {
            if let Some(best) = fused.ordered_alternatives.first() {
                issue.suggestion.clone_from(best);
            }
            if !fused.ordered_alternatives.is_empty() {
                issue.alternatives.clone_from(&fused.ordered_alternatives);
            }
            if !best_label.is_empty() && !runner_up.is_empty() {
                issue.rank_note = Some(format!(
                    "Suggested \"{best_label}\" over \"{runner_up}\" ({pct}%)"
                ));
            }
            let reranked = if fused.ordered_alternatives.is_empty() {
                None
            } else {
                Some(fused.ordered_alternatives)
            };
            (reranked, false)
        }
        AuthorizationTier::Retain => {
            issue.rank_note = Some(format!("Retained \"{}\" ({pct}%)", issue.original));
            (None, false)
        }
    }
}

struct EncodedMlmSequence {
    input_ids: Vec<i64>,
    attention_mask: Vec<i64>,
    mask_positions: Vec<usize>,
    seq_len: usize,
}

static ORT_ENV: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);

fn init_ort_env() -> Result<ort::environment::Environment, RankerError> {
    let mut guard = ORT_ENV.lock().map_err(|_| {
        RankerError::OnnxRuntime("ONNX Runtime environment lock poisoned".to_string())
    })?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.clone());
    }

    let candidate = resolve_onnx_runtime_dll_path();

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        if let Some(dll_path) = candidate {
            ort::init_from(&dll_path)
                .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?
                .with_telemetry(false)
                .build()
                .map_err(|err| RankerError::OnnxRuntime(err.to_string()))
        } else {
            ort::init()
                .with_telemetry(false)
                .build()
                .map_err(|err| RankerError::OnnxRuntime(err.to_string()))
        }
    }));
    let env = match res {
        Ok(inner) => inner?,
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
            return Err(RankerError::OnnxRuntime(format!(
                "onnxruntime.dll unavailable or incompatible (API >= 22 required): {msg}"
            )));
        }
    };
    *guard = Some(env.clone());
    Ok(env)
}

fn default_intra_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().clamp(1, 4))
}

fn build_onnx_session(model_path: &Path) -> Result<Session, RankerError> {
    if !model_path.is_file() {
        return Err(RankerError::ModelMissing(model_path.display().to_string()));
    }
    let env = init_ort_env()?;
    Session::builder(&env)
        .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?
        .with_intra_threads(default_intra_threads())
        .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?
        .commit_from_file(model_path)
        .map_err(|err| RankerError::OnnxRuntime(err.to_string()))
}

fn load_tokenizer(path: &Path) -> Result<Tokenizer, RankerError> {
    if !path.is_file() {
        return Err(RankerError::ModelMissing(path.display().to_string()));
    }
    Tokenizer::from_file(path).map_err(|err| RankerError::TokenizerLoad(err.to_string()))
}

fn tokenize_candidate(tokenizer: &Tokenizer, label: &str) -> Result<Vec<u32>, RankerError> {
    let cleaned = label.trim().to_ascii_lowercase();
    if cleaned.is_empty() {
        return Ok(Vec::new());
    }
    let encoding = tokenizer
        .encode(cleaned.as_str(), false)
        .map_err(|err| RankerError::TokenizerEncode(err.to_string()))?;
    Ok(encoding.get_ids().to_vec())
}

fn expand_mask_slots(state: &str, k: usize) -> String {
    if k <= 1 {
        return state.to_string();
    }
    let repeated = vec![MASK_TOKEN; k].join(" ");
    if state.contains(MASK_TOKEN) {
        state.replacen(MASK_TOKEN, &repeated, 1)
    } else {
        format!("{state} {repeated}")
    }
}

fn encode_mlm_truncated(
    tokenizer: &Tokenizer,
    text: &str,
    mask_token_id: u32,
    max_tokens: usize,
) -> Result<EncodedMlmSequence, RankerError> {
    let encoding = tokenizer
        .encode(text, true)
        .map_err(|err| RankerError::TokenizerEncode(err.to_string()))?;
    let ids = encoding.get_ids();
    let mask = encoding.get_attention_mask();
    let seq_len = ids.len().min(max_tokens).max(1);

    let input_ids: Vec<i64> = if ids.is_empty() {
        vec![0]
    } else {
        ids.iter().take(seq_len).map(|&id| i64::from(id)).collect()
    };
    let attention_mask: Vec<i64> = if mask.is_empty() {
        vec![1]
    } else {
        mask.iter().take(seq_len).map(|&m| i64::from(m)).collect()
    };
    let mask_positions: Vec<usize> = ids
        .iter()
        .take(seq_len)
        .enumerate()
        .filter_map(|(idx, &id)| (id == mask_token_id).then_some(idx))
        .collect();

    Ok(EncodedMlmSequence {
        input_ids,
        attention_mask,
        mask_positions,
        seq_len,
    })
}

impl MaskedLmAdapter {
    fn score_single_mask_position(
        &self,
        session: &mut Session,
        masked_text: &str,
    ) -> Result<Vec<f32>, RankerError> {
        let encoded = encode_mlm_truncated(
            &self.tokenizer,
            masked_text,
            self.mask_token_id,
            self.max_tokens,
        )?;
        let Some(&pos) = encoded.mask_positions.first() else {
            return Ok(Vec::new());
        };

        let shape = [1usize, encoded.seq_len];
        let ids_tensor = Tensor::from_array((shape, encoded.input_ids))
            .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?;
        let mask_tensor = Tensor::from_array((shape, encoded.attention_mask))
            .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?;

        let outputs = session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
            ])
            .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?;

        let (out_shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|err| RankerError::InvalidOutput(err.to_string()))?;
        let dims: &[i64] = out_shape;
        if dims.len() != 3 || dims[1] <= 0 || dims[2] <= 0 {
            return Err(RankerError::InvalidOutput(format!(
                "expected [1, seq_len, vocab_size] MLM logits, got shape {dims:?}"
            )));
        }
        let vocab_size = usize::try_from(dims[2]).map_err(|_| {
            RankerError::InvalidOutput(format!("invalid vocab_size dimension: {}", dims[2]))
        })?;
        let start = pos.saturating_mul(vocab_size);
        let end = start.saturating_add(vocab_size);
        let slice = raw.get(start..end).ok_or_else(|| {
            RankerError::InvalidOutput(format!(
                "mask position {pos} out of bounds for MLM output len {}",
                raw.len()
            ))
        })?;
        Ok(log_softmax_slice(slice))
    }

    /// Left-to-right chain-rule pseudo-log-likelihood (`PLL-word-l2r`) for multi-subword
    /// candidates `[t_1, ..., t_k]`, batched into a single `[k, seq_len]` ONNX forward pass.
    ///
    /// Row `i` exposes `t_1 .. t_{i-1}` and keeps `t_i .. t_k` masked so the summed step
    /// log-probabilities sit on the same joint log-probability scale as `k = 1` tokens.
    fn score_pll_l2r(
        &self,
        session: &mut Session,
        state: &str,
        subwords: &[u32],
        length_alpha: f32,
    ) -> Result<f32, RankerError> {
        let k = subwords.len();
        if k == 0 {
            return Ok(OOV_FALLBACK_LOG_PROB);
        }
        let masked_text = expand_mask_slots(state, k);
        let encoded = encode_mlm_truncated(
            &self.tokenizer,
            &masked_text,
            self.mask_token_id,
            self.max_tokens,
        )?;
        if encoded.mask_positions.len() < k {
            return Ok(OOV_FALLBACK_LOG_PROB);
        }

        let seq_len = encoded.seq_len;
        let mut batch_ids = Vec::with_capacity(k * seq_len);
        let mut batch_mask = Vec::with_capacity(k * seq_len);
        for step in 0..k {
            let row_start = batch_ids.len();
            batch_ids.extend_from_slice(&encoded.input_ids);
            batch_mask.extend_from_slice(&encoded.attention_mask);
            for prev in 0..step {
                let pos = encoded.mask_positions[prev];
                batch_ids[row_start + pos] = i64::from(subwords[prev]);
            }
        }

        let shape = [k, seq_len];
        let ids_tensor = Tensor::from_array((shape, batch_ids))
            .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?;
        let mask_tensor = Tensor::from_array((shape, batch_mask))
            .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?;

        let outputs = session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
            ])
            .map_err(|err| RankerError::OnnxRuntime(err.to_string()))?;

        let (out_shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|err| RankerError::InvalidOutput(err.to_string()))?;
        let dims: &[i64] = out_shape;
        if dims.len() != 3 || dims[0] != k as i64 || dims[1] <= 0 || dims[2] <= 0 {
            return Err(RankerError::InvalidOutput(format!(
                "expected [{k}, seq_len, vocab_size] MLM logits, got shape {dims:?}"
            )));
        }
        let out_seq_len = usize::try_from(dims[1]).map_err(|_| {
            RankerError::InvalidOutput(format!("invalid seq_len dimension: {}", dims[1]))
        })?;
        let vocab_size = usize::try_from(dims[2]).map_err(|_| {
            RankerError::InvalidOutput(format!("invalid vocab_size dimension: {}", dims[2]))
        })?;
        let row_stride = out_seq_len.saturating_mul(vocab_size);

        let mut joint_log_prob = 0.0f32;
        for (step, &tok_id) in subwords.iter().enumerate() {
            let pos = encoded.mask_positions[step];
            let start = step
                .saturating_mul(row_stride)
                .saturating_add(pos.saturating_mul(vocab_size));
            let end = start.saturating_add(vocab_size);
            let slice = raw.get(start..end).ok_or_else(|| {
                RankerError::InvalidOutput(format!(
                    "PLL step {step} pos {pos} out of bounds for MLM output len {}",
                    raw.len()
                ))
            })?;
            joint_log_prob += log_softmax_at(slice, tok_id as usize);
        }
        let norm = (k as f32).powf(length_alpha);
        Ok(joint_log_prob / norm)
    }
}

fn log_softmax_slice(logits: &[f32]) -> Vec<f32> {
    let max_val = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum_exp: f64 = logits.iter().map(|&x| f64::from(x - max_val).exp()).sum();
    let log_z = max_val + (sum_exp.max(1e-30).ln() as f32);
    logits.iter().map(|&x| x - log_z).collect()
}

fn log_softmax_at(logits: &[f32], target_idx: usize) -> f32 {
    let Some(&target_val) = logits.get(target_idx) else {
        return OOV_FALLBACK_LOG_PROB;
    };
    let max_val = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum_exp: f64 = logits.iter().map(|&x| f64::from(x - max_val).exp()).sum();
    let log_z = max_val + (sum_exp.max(1e-30).ln() as f32);
    target_val - log_z
}

fn validate_request(req: &RankerRequest) -> Result<(), RankerError> {
    if req.options.len() < 2 {
        return Err(RankerError::InvalidRequest(
            "at least 2 options are required".to_string(),
        ));
    }
    if !(0.0..=1.0).contains(&req.automate_threshold) {
        return Err(RankerError::InvalidRequest(format!(
            "automate_threshold must be in [0.0, 1.0], got {}",
            req.automate_threshold
        )));
    }
    Ok(())
}

fn softmax_with_temperature(logits: &[f32], temperature: f32) -> Vec<f32> {
    if logits.is_empty() {
        return Vec::new();
    }
    let temp = if temperature > f32::EPSILON {
        temperature
    } else {
        1.0
    };
    let scaled: Vec<f32> = logits.iter().map(|&x| x / temp).collect();
    let max_val = scaled.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let exps: Vec<f32> = scaled.iter().map(|&x| (x - max_val).exp()).collect();
    let sum: f32 = exps.iter().sum();
    if sum <= f32::EPSILON || !sum.is_finite() {
        let uniform = 1.0 / (logits.len() as f32);
        return vec![uniform; logits.len()];
    }
    exps.into_iter().map(|e| e / sum).collect()
}

fn finalize_decision(
    logits: &[f32],
    temperature: f32,
    threshold: f32,
    elapsed: u64,
) -> Result<RankerResult, RankerError> {
    if logits.is_empty() {
        return Err(RankerError::InvalidOutput(
            "no logits produced for decision options".to_string(),
        ));
    }
    let scores = softmax_with_temperature(logits, temperature);
    let mut best_index = 0usize;
    let mut best_confidence = f32::NEG_INFINITY;
    for (idx, &score) in scores.iter().enumerate() {
        if score > best_confidence {
            best_confidence = score;
            best_index = idx;
        }
    }
    let action = if best_confidence >= threshold {
        RankerAction::Automate
    } else {
        RankerAction::Escalate
    };
    Ok(RankerResult {
        scores,
        best_index,
        best_confidence,
        action,
        elapsed_ms: elapsed,
    })
}

fn build_code_vs_prose_request(block_text: &str, threshold: f32) -> RankerRequest {
    let excerpt: String = block_text.trim().chars().take(320).collect();
    RankerRequest {
        state: format!("This snippet is {MASK_TOKEN}: {excerpt}"),
        question: "Should this paragraph be proofread as natural prose or skipped as source code?"
            .to_string(),
        options: vec![
            RankerOption {
                id: "prose".to_string(),
                label: "prose".to_string(),
                description: Some("Human-written sentences, notes, or documentation.".to_string()),
            },
            RankerOption {
                id: "code".to_string(),
                label: "code".to_string(),
                description: Some(
                    "Programming syntax, shell commands, logs, JSON, or config.".to_string(),
                ),
            },
        ],
        kind: RankerKind::Choice,
        automate_threshold: threshold,
    }
}

const KEEP_ORIGINAL_OPTION_ID: &str = "keep_original";

/// Tunable hyperparameters for Stage 4 log-space score fusion and 3-tier authorization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusionParams {
    /// Weight on centered Stage 1 statistical score (`S_stat(w) - S_stat(w_1)`).
    pub alpha: f64,
    /// Weight on Stage 3 calibrated log-probability (`ln(P_AI)`).
    pub beta: f64,
    /// Conservatism penalty against changing an out-of-vocabulary token.
    pub gamma_oov: f64,
    /// Stronger conservatism penalty against altering an in-vocabulary token.
    pub gamma_in_vocab: f64,
    /// Minimum fused probability for `AuthorizationTier::AutoCorrect`.
    pub tau_auto: f32,
    /// Minimum fused probability for `AuthorizationTier::Suggest`.
    pub tau_suggest: f32,
}

impl Default for FusionParams {
    fn default() -> Self {
        Self {
            alpha: 0.40,
            beta: 1.0,
            gamma_oov: 0.80,
            gamma_in_vocab: 1.00,
            tau_auto: 0.85,
            tau_suggest: 0.35,
        }
    }
}

/// Outcome of Stage 4 log-space score fusion for a single proofreading issue.
#[derive(Debug, Clone, PartialEq)]
pub struct FusedDecision {
    /// `true` when the `"Keep Original"` option achieved the highest fused score.
    pub winner_is_keep_original: bool,
    /// Replacement candidates ordered by descending fused posterior probability.
    pub ordered_alternatives: Vec<String>,
    /// Posterior probability of the winning option (replacement or keep-original).
    pub top_probability: f32,
    /// Final 3-tier authorization gate decision.
    pub auth_tier: AuthorizationTier,
}

/// Combine Stage 1 statistical scores and Stage 3 calibrated probabilities in log-space:
/// `S_final(w | x, ctx) = alpha * S_stat_centered(w | x) + beta * ln(P_AI(w | ctx, gloss)) - gamma * I[w != x]`.
#[must_use]
pub fn fuse_candidate_scores(
    issue: &ProofreadIssue,
    req: &RankerRequest,
    ai_scores: &[f32],
    params: &FusionParams,
) -> FusedDecision {
    let best_t1_stat = issue
        .candidate_features
        .first()
        .map_or(0.0, |f| f.stat_score);
    let stat_by_word: HashMap<String, f64> = issue
        .candidate_features
        .iter()
        .map(|f| (f.word.to_ascii_lowercase(), f.stat_score))
        .collect();

    let is_oov_spelling = issue.category == "spelling" && !issue.candidate_features.is_empty();
    let orig_suffix = is_oov_spelling
        .then(|| inflection_suffix(&issue.original))
        .flatten();
    let has_tight_same_suffix_match = orig_suffix.is_some_and(|sfx| {
        issue.candidate_features.iter().any(|feat| {
            feat.in_core_dict
                && feat.edit_distance <= 1
                && inflection_suffix(&feat.word) == Some(sfx)
        })
    });
    let gamma = if is_oov_spelling {
        params.gamma_oov
    } else {
        params.gamma_in_vocab
    };

    let mut raw_fused: Vec<f64> = Vec::with_capacity(req.options.len());
    for (idx, opt) in req.options.iter().enumerate() {
        let p_ai = f64::from(ai_scores.get(idx).copied().unwrap_or(1e-6)).clamp(1e-6, 1.0);
        let is_keep = opt.id == KEEP_ORIGINAL_OPTION_ID;
        let centered_stat = if is_keep {
            if is_oov_spelling { -1.25 } else { 0.0 }
        } else if let Some(&s) = stat_by_word.get(&opt.label.to_ascii_lowercase()) {
            s - best_t1_stat
        } else {
            0.0
        };
        let inflection_penalty = if !is_keep && has_tight_same_suffix_match {
            if inflection_suffix(&opt.label) == orig_suffix {
                0.0
            } else {
                INFLECTION_MISMATCH_PENALTY
            }
        } else {
            0.0
        };
        let change_penalty = if is_keep { 0.0 } else { gamma };
        let s_final = params.beta.mul_add(p_ai.ln(), params.alpha * centered_stat)
            - change_penalty
            - inflection_penalty;
        raw_fused.push(s_final);
    }

    let max_val = raw_fused.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let exps: Vec<f64> = raw_fused.iter().map(|&v| (v - max_val).exp()).collect();
    let sum_exp: f64 = exps.iter().sum::<f64>().max(1e-12);
    let probs: Vec<f32> = exps.iter().map(|&e| (e / sum_exp) as f32).collect();

    let (best_idx, best_prob) = probs
        .iter()
        .copied()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0, 0.0));
    let winner_is_keep_original = req
        .options
        .get(best_idx)
        .is_some_and(|opt| opt.id == KEEP_ORIGINAL_OPTION_ID);

    let mut alt_pairs: Vec<(usize, f32)> = req
        .options
        .iter()
        .enumerate()
        .filter(|(_, opt)| opt.id != KEEP_ORIGINAL_OPTION_ID)
        .map(|(idx, _)| (idx, probs.get(idx).copied().unwrap_or(0.0)))
        .collect();
    alt_pairs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let ordered_alternatives: Vec<String> = alt_pairs
        .into_iter()
        .map(|(idx, _)| req.options[idx].label.clone())
        .collect();

    let tau_auto = params.tau_auto.clamp(0.1, 0.99);
    let tau_suggest = params.tau_suggest.min((tau_auto - 0.05).max(0.05));

    let auth_tier = if winner_is_keep_original {
        AuthorizationTier::Retain
    } else if best_prob >= tau_auto {
        AuthorizationTier::AutoCorrect
    } else if best_prob >= tau_suggest || is_oov_spelling {
        AuthorizationTier::Suggest
    } else {
        AuthorizationTier::Retain
    };

    FusedDecision {
        winner_is_keep_original,
        ordered_alternatives,
        top_probability: best_prob,
        auth_tier,
    }
}

fn build_pill_rerank_request(
    text: &str,
    issue: &ProofreadIssue,
    threshold: f32,
    glosses: Option<&HashMap<String, String>>,
) -> RankerRequest {
    let (sent_start, sent_end) = extract_sentence_span(text, issue.start_byte, issue.end_byte);
    let sentence = text.get(sent_start..sent_end).unwrap_or("").trim();
    let rel_start = issue.start_byte.saturating_sub(sent_start);
    let rel_end = issue.end_byte.saturating_sub(sent_start);
    let raw_slice = text.get(sent_start..sent_end).unwrap_or("");
    let masked_sentence = if rel_start <= rel_end
        && rel_end <= raw_slice.len()
        && raw_slice.is_char_boundary(rel_start)
        && raw_slice.is_char_boundary(rel_end)
    {
        let mut s = String::with_capacity(raw_slice.len() + MASK_TOKEN.len());
        s.push_str(&raw_slice[..rel_start]);
        s.push_str(MASK_TOKEN);
        s.push_str(&raw_slice[rel_end..]);
        s.trim().to_string()
    } else {
        format!("{sentence} {MASK_TOKEN}")
    };

    let mut options: Vec<RankerOption> = issue
        .alternatives
        .iter()
        .take(MAX_RANKED_ALTERNATIVES)
        .enumerate()
        .map(|(idx, alt)| {
            let description = glosses
                .and_then(|map| map.get(&alt.to_ascii_lowercase()))
                .filter(|g| !g.is_empty())
                .cloned();
            RankerOption {
                id: format!("alt_{idx}"),
                label: alt.clone(),
                description,
            }
        })
        .collect();

    let has_original_option = options
        .iter()
        .any(|opt| opt.label.eq_ignore_ascii_case(&issue.original));
    if !has_original_option && !issue.original.trim().is_empty() {
        let orig_desc = glosses
            .and_then(|map| map.get(&issue.original.to_ascii_lowercase()))
            .filter(|g| !g.is_empty())
            .cloned();
        options.push(RankerOption {
            id: KEEP_ORIGINAL_OPTION_ID.to_string(),
            label: issue.original.clone(),
            description: orig_desc,
        });
    }

    RankerRequest {
        state: masked_sentence,
        question: format!(
            "Select the best replacement for '{}' in this sentence, or keep the original word.",
            issue.original
        ),
        options,
        kind: RankerKind::Choice,
        automate_threshold: threshold,
    }
}

fn extract_sentence_span(text: &str, start_byte: usize, end_byte: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let clamped_start = start_byte.min(len);
    let clamped_end = end_byte.min(len);

    let min_start = clamped_start.saturating_sub(MAX_SENTENCE_SIDE_BYTES);
    let mut sent_start = min_start;
    let mut idx = clamped_start;
    while idx > min_start {
        idx -= 1;
        if bytes[idx] == b'\n' && idx > 0 && bytes[idx - 1] == b'\n' {
            sent_start = idx + 1;
            break;
        }
        if matches!(bytes[idx], b'.' | b'!' | b'?')
            && bytes.get(idx + 1).is_some_and(u8::is_ascii_whitespace)
        {
            sent_start = idx + 1;
            break;
        }
    }
    while sent_start < clamped_start && !text.is_char_boundary(sent_start) {
        sent_start += 1;
    }
    while sent_start < clamped_start && bytes[sent_start].is_ascii_whitespace() {
        sent_start += 1;
    }

    let max_end = (clamped_end + MAX_SENTENCE_SIDE_BYTES).min(len);
    let mut sent_end = max_end;
    let mut fwd = clamped_end;
    while fwd < max_end {
        if bytes[fwd] == b'\n' && bytes.get(fwd + 1) == Some(&b'\n') {
            sent_end = fwd;
            break;
        }
        if matches!(bytes[fwd], b'.' | b'!' | b'?')
            && (fwd + 1 == len || bytes.get(fwd + 1).is_some_and(u8::is_ascii_whitespace))
        {
            sent_end = fwd + 1;
            break;
        }
        fwd += 1;
    }
    while sent_end > clamped_end && !text.is_char_boundary(sent_end) {
        sent_end -= 1;
    }

    (sent_start, sent_end)
}

const INFLECTION_MISMATCH_PENALTY: f64 = 3.0;
const GAMMA_CONFUSABLE: f64 = 1.65;
const MAX_CONFUSABLE_PROBES: usize = 32;

fn inflection_suffix(word: &str) -> Option<&'static str> {
    let lower = word.trim().to_ascii_lowercase();
    let len = lower.len();
    if len >= 6 && lower.ends_with("ing") {
        return Some("ing");
    }
    if len >= 5 && lower.ends_with("ed") {
        return Some("ed");
    }
    if len >= 5 && lower.ends_with("ly") {
        return Some("ly");
    }
    if len >= 5 && lower.ends_with("es") {
        return Some("es");
    }
    if len >= 4
        && lower.ends_with('s')
        && !lower.ends_with("ss")
        && !lower.ends_with("us")
        && !lower.ends_with("is")
    {
        return Some("s");
    }
    None
}

#[derive(Debug)]
struct ConfusableProbe {
    block_id: usize,
    start_byte: usize,
    end_byte: usize,
    original: String,
    alternatives: Vec<String>,
}

fn scan_word_end(slice: &str, start: usize) -> usize {
    let mut end = start;
    for ch in slice[start..].chars() {
        if ch.is_ascii_alphabetic() || matches!(ch, '\'' | '\u{2019}') {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn collect_confusable_probes(
    text: &str,
    blocks: &[ParagraphBlock],
    existing_issues: &[ProofreadIssue],
    lookup: &dyn Fn(&str) -> Vec<String>,
) -> (Vec<ConfusableProbe>, bool) {
    let mut candidates: Vec<(u8, ConfusableProbe)> = Vec::new();
    for block in blocks {
        if block.kind == ParagraphKind::Code {
            continue;
        }
        let Some(slice) = text.get(block.start_byte..block.end_byte) else {
            continue;
        };
        let mut idx = 0usize;
        while idx < slice.len() {
            let Some(ch) = slice[idx..].chars().next() else {
                break;
            };
            if !ch.is_ascii_alphabetic() {
                idx += ch.len_utf8();
                continue;
            }
            let tok_start = idx;
            let tok_end = scan_word_end(slice, tok_start);
            idx = tok_end;
            let trimmed_tok = slice[tok_start..tok_end].trim_matches(['\'', '\u{2019}']);
            if trimmed_tok.is_empty() {
                continue;
            }
            let rel_trim_start = tok_start
                + (trimmed_tok.as_ptr() as usize - slice[tok_start..tok_end].as_ptr() as usize);
            let rel_trim_end = rel_trim_start + trimmed_tok.len();
            let abs_start = block.start_byte + rel_trim_start;
            let abs_end = block.start_byte + rel_trim_end;

            let in_masked = block
                .masked_spans
                .iter()
                .any(|sp| rel_trim_start < sp.end_byte && rel_trim_end > sp.start_byte);
            if in_masked {
                continue;
            }
            let overlaps_issue = existing_issues
                .iter()
                .any(|iss| abs_start < iss.end_byte && abs_end > iss.start_byte);
            if overlaps_issue {
                continue;
            }

            let normalized = trimmed_tok.replace('\u{2019}', "'").to_ascii_lowercase();
            let raw_alts = lookup(&normalized);
            if raw_alts.is_empty() {
                continue;
            }
            let is_high_priority = crate::proofread::gate::is_high_confusion_word(&normalized)
                || raw_alts
                    .iter()
                    .any(|alt| crate::proofread::gate::is_high_confusion_word(alt));
            let priority = u8::from(!is_high_priority);
            let alternatives: Vec<String> = raw_alts
                .into_iter()
                .map(|alt| preserve_query_casing(trimmed_tok, &alt))
                .collect();
            candidates.push((
                priority,
                ConfusableProbe {
                    block_id: block.id,
                    start_byte: abs_start,
                    end_byte: abs_end,
                    original: trimmed_tok.to_string(),
                    alternatives,
                },
            ));
        }
    }
    let truncated = candidates.len() > MAX_CONFUSABLE_PROBES;
    candidates.sort_by_key(|(prio, probe)| (*prio, probe.start_byte));
    candidates.truncate(MAX_CONFUSABLE_PROBES);
    candidates.sort_by_key(|(_, probe)| probe.start_byte);
    (
        candidates.into_iter().map(|(_, probe)| probe).collect(),
        truncated,
    )
}

const CONFUSABLE_SUGGEST_FLOOR: f32 = 0.50;

fn classify_confusable_tier(best_prob: f32, tau_auto: f32) -> (AuthorizationTier, &'static str) {
    if best_prob >= tau_auto {
        (AuthorizationTier::AutoCorrect, "Auto-picked")
    } else {
        (AuthorizationTier::Suggest, "Suggested")
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Internal smart-ranking sub-stage threads shared progress counters and callback"
)]
fn probe_confusable_words<F>(
    text: &str,
    probes: &[ConfusableProbe],
    backend: &dyn RankerBackend,
    ctx: &SmartRankContext<'_>,
    total: usize,
    completed: &mut usize,
    on_update: &mut F,
) -> Result<Vec<ProofreadIssue>, RankerError>
where
    F: FnMut(SmartRankUpdate),
{
    let mut found = Vec::new();
    let tau_auto = ctx.config.automate_threshold.clamp(0.1, 0.99);
    for probe in probes {
        if ctx.cancel.is_cancelled() {
            return Ok(found);
        }
        let temp_issue = ProofreadIssue {
            id: 0,
            block_id: probe.block_id,
            start_byte: probe.start_byte,
            end_byte: probe.end_byte,
            original: probe.original.clone(),
            suggestion: probe.alternatives[0].clone(),
            alternatives: probe.alternatives.clone(),
            category: "wordchoice".to_string(),
            message: String::new(),
            origin: IssueOrigin::SmartRanked,
            rank_note: None,
            fast_resolved: false,
            auth_tier: AuthorizationTier::Suggest,
            candidate_features: Vec::new(),
        };
        let mut req = build_pill_rerank_request(
            text,
            &temp_issue,
            ctx.config.automate_threshold,
            ctx.glosses,
        );
        req.kind = RankerKind::Confusable;
        let res = backend.decide(&req)?;
        *completed += 1;

        let mut raw_fused: Vec<f64> = Vec::with_capacity(req.options.len());
        for (idx, opt) in req.options.iter().enumerate() {
            let p_ai = f64::from(res.scores.get(idx).copied().unwrap_or(1e-6)).clamp(1e-6, 1.0);
            let penalty = if opt.id == KEEP_ORIGINAL_OPTION_ID {
                0.0
            } else {
                GAMMA_CONFUSABLE
            };
            raw_fused.push(p_ai.ln() - penalty);
        }
        let max_val = raw_fused.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let exps: Vec<f64> = raw_fused.iter().map(|&v| (v - max_val).exp()).collect();
        let sum_exp: f64 = exps.iter().sum::<f64>().max(1e-12);
        let probs: Vec<f32> = exps.iter().map(|&e| (e / sum_exp) as f32).collect();
        let (best_idx, best_prob) = probs
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap_or((0, 0.0));
        let keep_won = req
            .options
            .get(best_idx)
            .is_some_and(|opt| opt.id == KEEP_ORIGINAL_OPTION_ID);

        let mut reranked_out = None;
        if !keep_won && best_prob >= CONFUSABLE_SUGGEST_FLOOR {
            let mut alt_pairs: Vec<(usize, f32)> = req
                .options
                .iter()
                .enumerate()
                .filter(|(_, opt)| opt.id != KEEP_ORIGINAL_OPTION_ID)
                .map(|(idx, _)| (idx, probs.get(idx).copied().unwrap_or(0.0)))
                .collect();
            alt_pairs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let ordered_alts: Vec<String> = alt_pairs
                .into_iter()
                .map(|(idx, _)| req.options[idx].label.clone())
                .collect();
            if let Some(best_word) = ordered_alts.first().cloned() {
                let pct = (best_prob * 100.0).round() as u32;
                let orig = &probe.original;
                let (auth_tier, verb) = classify_confusable_tier(best_prob, tau_auto);
                found.push(ProofreadIssue {
                    id: 0,
                    block_id: probe.block_id,
                    start_byte: probe.start_byte,
                    end_byte: probe.end_byte,
                    original: orig.clone(),
                    suggestion: best_word.clone(),
                    alternatives: ordered_alts.clone(),
                    category: "wordchoice".to_string(),
                    message: format!(
                        "Contextual homophone: did you mean '{best_word}' instead of '{orig}'?"
                    ),
                    origin: IssueOrigin::SmartRanked,
                    rank_note: Some(format!("{verb} \"{best_word}\" over \"{orig}\" ({pct}%)")),
                    fast_resolved: false,
                    auth_tier,
                    candidate_features: Vec::new(),
                });
                reranked_out = Some(ordered_alts);
            }
        }

        on_update(SmartRankUpdate {
            stage: "confusable_words".to_string(),
            completed: *completed,
            total,
            block_id: Some(probe.block_id),
            resolved_kind: None,
            issue_id: None,
            reranked_alternatives: reranked_out,
            confidence: Some(best_prob),
        });
    }
    Ok(found)
}

fn elapsed_ms(t0: Instant) -> u64 {
    u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proofread::segmenter::ParagraphBlock;

    struct MockRankerBackend {
        scores_by_label: HashMap<String, f32>,
    }

    impl MockRankerBackend {
        fn new(entries: &[(&str, f32)]) -> Self {
            let scores_by_label = entries
                .iter()
                .map(|(k, v)| ((*k).to_string(), *v))
                .collect();
            Self { scores_by_label }
        }
    }

    impl RankerBackend for MockRankerBackend {
        fn model_id(&self) -> &'static str {
            "mock-decision"
        }

        fn decide(&self, req: &RankerRequest) -> Result<RankerResult, RankerError> {
            validate_request(req)?;
            let logits: Vec<f32> = req
                .options
                .iter()
                .map(|opt| self.scores_by_label.get(&opt.label).copied().unwrap_or(0.0))
                .collect();
            finalize_decision(&logits, 1.0, req.automate_threshold, 1)
        }
    }

    #[test]
    fn softmax_and_order_permutation_invariance() {
        let backend = MockRankerBackend::new(&[("enough", 3.0), ("enuf", 0.1), ("snuff", -0.5)]);
        let req_a = RankerRequest {
            state: "That is enuff for today.".to_string(),
            question: "Best replacement?".to_string(),
            options: vec![
                RankerOption {
                    id: "0".to_string(),
                    label: "enough".to_string(),
                    description: None,
                },
                RankerOption {
                    id: "1".to_string(),
                    label: "enuf".to_string(),
                    description: None,
                },
                RankerOption {
                    id: "2".to_string(),
                    label: "snuff".to_string(),
                    description: None,
                },
            ],
            kind: RankerKind::Choice,
            automate_threshold: 0.70,
        };
        let mut req_b = req_a.clone();
        req_b.options.reverse();

        let res_a = backend.decide(&req_a).expect("decide A");
        let res_b = backend.decide(&req_b).expect("decide B");

        assert_eq!(res_a.action, RankerAction::Automate);
        assert_eq!(req_a.options[res_a.best_index].label, "enough");
        assert_eq!(req_b.options[res_b.best_index].label, "enough");
        assert!((res_a.best_confidence - res_b.best_confidence).abs() < 1e-6);
    }

    #[test]
    fn threshold_gates_automate_vs_escalate() {
        let backend = MockRankerBackend::new(&[("a", 0.4), ("b", 0.2)]);
        let req = RankerRequest {
            state: "ambiguous".to_string(),
            question: "choose".to_string(),
            options: vec![
                RankerOption {
                    id: "0".to_string(),
                    label: "a".to_string(),
                    description: None,
                },
                RankerOption {
                    id: "1".to_string(),
                    label: "b".to_string(),
                    description: None,
                },
            ],
            kind: RankerKind::Choice,
            automate_threshold: 0.75,
        };
        let res = backend.decide(&req).expect("decide");
        assert_eq!(res.action, RankerAction::Escalate);
        assert!(res.best_confidence < 0.75);
    }

    #[test]
    fn runtime_lazy_load_and_drop_lifecycle() {
        let mut runtime = RankerRuntime::new();
        assert!(!runtime.is_loaded());
        assert!(runtime.loaded_model_id().is_none());

        let err = runtime.decide(&build_code_vs_prose_request("hello", 0.70));
        assert!(matches!(err, Err(RankerError::NotLoaded)));

        runtime.unload();
        assert!(!runtime.is_loaded());
    }

    #[test]
    fn cascade_tie_breaks_mixed_block_and_reranks_pills() {
        let text = "fn main() { println!(\"hi\"); }\n\nThat is enuff for today.";
        let mut report = ProofreadReport {
            blocks: vec![
                ParagraphBlock {
                    id: 0,
                    start_byte: 0,
                    end_byte: 29,
                    kind: ParagraphKind::Mixed,
                    prose_score: 0.45,
                    manual_override: None,
                    masked_spans: Vec::new(),
                    skip_reason: None,
                },
                ParagraphBlock {
                    id: 1,
                    start_byte: 31,
                    end_byte: text.len(),
                    kind: ParagraphKind::Prose,
                    prose_score: 0.95,
                    manual_override: None,
                    masked_spans: Vec::new(),
                    skip_reason: None,
                },
            ],
            issues: vec![ProofreadIssue {
                id: 0,
                block_id: 1,
                start_byte: 39,
                end_byte: 44,
                original: "enuff".to_string(),
                suggestion: "snuff".to_string(),
                alternatives: vec!["snuff".to_string(), "enough".to_string()],
                category: "spelling".to_string(),
                message: "Unknown word".to_string(),
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: false,
                auth_tier: AuthorizationTier::Suggest,
                candidate_features: Vec::new(),
            }],
            elapsed_ms: 2,
            prose_word_count: 5,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };

        let backend = MockRankerBackend::new(&[
            ("prose", -1.5),
            ("code", 2.5),
            ("snuff", -1.0),
            ("enough", 3.5),
            ("enuff", -3.0),
        ]);
        let cfg = SmartRankingConfig {
            enabled: true,
            rank_code_vs_prose: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
            confusables: None,
        };

        let mut updates = Vec::new();
        let applied = apply_smart_ranking(text, &mut report, &backend, &ctx, |u| updates.push(u))
            .expect("smart rank");

        assert_eq!(applied, 2);
        assert_eq!(report.blocks[0].kind, ParagraphKind::Code);
        assert_eq!(report.issues[0].suggestion, "enough");
        assert_eq!(report.issues[0].alternatives, vec!["enough", "snuff"]);
        assert_eq!(report.issues[0].origin, IssueOrigin::SmartRanked);
        assert_eq!(report.issues[0].auth_tier, AuthorizationTier::AutoCorrect);
        assert!(
            report.issues[0]
                .rank_note
                .as_deref()
                .is_some_and(|n| n.contains("enough") && n.contains("snuff"))
        );
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].completed, 1);
        assert_eq!(updates[1].completed, 2);
        assert_eq!(updates[1].total, 2);
    }

    #[test]
    fn cascade_skips_fast_resolved_issues() {
        let text = "We tried to accomodate our colleage.";
        let mut report = ProofreadReport {
            blocks: Vec::new(),
            issues: vec![
                ProofreadIssue {
                    id: 0,
                    block_id: 0,
                    start_byte: 12,
                    end_byte: 22,
                    original: "accomodate".to_string(),
                    suggestion: "accommodate".to_string(),
                    alternatives: vec!["accommodate".to_string(), "accommodates".to_string()],
                    category: "spelling".to_string(),
                    message: "Unknown word".to_string(),
                    origin: IssueOrigin::Tier1,
                    rank_note: None,
                    fast_resolved: true,
                    auth_tier: AuthorizationTier::AutoCorrect,
                    candidate_features: Vec::new(),
                },
                ProofreadIssue {
                    id: 1,
                    block_id: 0,
                    start_byte: 27,
                    end_byte: 35,
                    original: "colleage".to_string(),
                    suggestion: "collage".to_string(),
                    alternatives: vec!["collage".to_string(), "colleague".to_string()],
                    category: "spelling".to_string(),
                    message: "Unknown word".to_string(),
                    origin: IssueOrigin::Tier1,
                    rank_note: None,
                    fast_resolved: false,
                    auth_tier: AuthorizationTier::Suggest,
                    candidate_features: Vec::new(),
                },
            ],
            elapsed_ms: 1,
            prose_word_count: 6,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };
        let backend =
            MockRankerBackend::new(&[("colleague", 3.5), ("collage", -1.0), ("colleage", -3.0)]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
            confusables: None,
        };

        let mut updates = Vec::new();
        let applied = apply_smart_ranking(text, &mut report, &backend, &ctx, |u| updates.push(u))
            .expect("smart rank");
        assert_eq!(applied, 1);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].issue_id, Some(1));
        assert_eq!(report.issues[0].origin, IssueOrigin::Tier1);
        assert_eq!(report.issues[1].suggestion, "colleague");
        assert_eq!(report.issues[1].origin, IssueOrigin::SmartRanked);
    }

    #[test]
    fn cascade_respects_cancel_token() {
        let text = "That is enuff for today.";
        let mut report = ProofreadReport {
            blocks: Vec::new(),
            issues: vec![ProofreadIssue {
                id: 0,
                block_id: 0,
                start_byte: 8,
                end_byte: 13,
                original: "enuff".to_string(),
                suggestion: "snuff".to_string(),
                alternatives: vec!["snuff".to_string(), "enough".to_string()],
                category: "spelling".to_string(),
                message: "Unknown word".to_string(),
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: false,
                auth_tier: AuthorizationTier::Suggest,
                candidate_features: Vec::new(),
            }],
            elapsed_ms: 1,
            prose_word_count: 5,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };
        let backend = MockRankerBackend::new(&[("enough", 3.0), ("snuff", -1.0)]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        cancel.cancel();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
            confusables: None,
        };

        let applied =
            apply_smart_ranking(text, &mut report, &backend, &ctx, |_| {}).expect("cancelled");
        assert_eq!(applied, 0);
        assert_eq!(report.issues[0].origin, IssueOrigin::Tier1);
    }

    #[test]
    fn pill_rerank_request_uses_full_sentence_glosses_and_keep_original() {
        let text = "Intro sentence here. Yesterday, my colleage and I tried to accommodate an unexpected client who arrived at our separate downtown office without an appointment. Next sentence follows.";
        let target = "colleage";
        let start = text.find(target).expect("target offset");
        let end = start + target.len();
        let issue = ProofreadIssue {
            id: 0,
            block_id: 0,
            start_byte: start,
            end_byte: end,
            original: target.to_string(),
            suggestion: "collage".to_string(),
            alternatives: vec!["collage".to_string(), "colleague".to_string()],
            category: "spelling".to_string(),
            message: "Unknown word".to_string(),
            origin: IssueOrigin::Tier1,
            rank_note: None,
            fast_resolved: false,
            auth_tier: AuthorizationTier::Suggest,
            candidate_features: Vec::new(),
        };
        let mut glosses = HashMap::new();
        glosses.insert(
            "colleague".to_string(),
            "(noun) A fellow member of a profession or staff".to_string(),
        );

        let req = build_pill_rerank_request(text, &issue, 0.70, Some(&glosses));
        assert_eq!(
            req.state,
            "Yesterday, my [MASK] and I tried to accommodate an unexpected client who arrived at our separate downtown office without an appointment."
        );
        assert_eq!(req.options.len(), 3);
        assert_eq!(req.options[2].id, KEEP_ORIGINAL_OPTION_ID);
        assert_eq!(req.options[2].label, "colleage");
        assert!(
            req.options[1]
                .description
                .as_deref()
                .is_some_and(|d| d.contains("fellow member of a profession"))
        );
    }

    #[test]
    fn three_tier_gate_suppresses_retained_clean_word_issue() {
        let text = "We deployed gremlincore to production.";
        let mut report = ProofreadReport {
            blocks: Vec::new(),
            issues: vec![ProofreadIssue {
                id: 0,
                block_id: 0,
                start_byte: 12,
                end_byte: 23,
                original: "gremlincore".to_string(),
                suggestion: "gremlin".to_string(),
                alternatives: vec!["gremlin".to_string(), "gremlins".to_string()],
                category: "spelling".to_string(),
                message: "Unknown word".to_string(),
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: false,
                auth_tier: AuthorizationTier::Suggest,
                candidate_features: Vec::new(),
            }],
            elapsed_ms: 1,
            prose_word_count: 5,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };
        let backend =
            MockRankerBackend::new(&[("gremlincore", 3.5), ("gremlin", -0.5), ("gremlins", -1.5)]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
            confusables: None,
        };

        let applied =
            apply_smart_ranking(text, &mut report, &backend, &ctx, |_| {}).expect("smart rank");
        assert_eq!(applied, 0);
        assert!(
            report.issues.is_empty(),
            "Expected retained clean-word issue to be suppressed, got {:?}",
            report.issues
        );
    }

    #[test]
    fn log_space_fusion_applies_conservatism_penalty_against_marginal_swaps() {
        let issue = ProofreadIssue {
            id: 0,
            block_id: 0,
            start_byte: 0,
            end_byte: 4,
            original: "form".to_string(),
            suggestion: "from".to_string(),
            alternatives: vec!["from".to_string(), "firm".to_string()],
            category: "grammar".to_string(),
            message: "Possible confusion".to_string(),
            origin: IssueOrigin::Tier1,
            rank_note: None,
            fast_resolved: false,
            auth_tier: AuthorizationTier::Suggest,
            candidate_features: Vec::new(),
        };
        let req = build_pill_rerank_request("Fill out the form.", &issue, 0.70, None);
        let ai_probs = vec![0.50, 0.05, 0.45];
        let fused = fuse_candidate_scores(&issue, &req, &ai_probs, &FusionParams::default());
        assert!(
            fused.winner_is_keep_original,
            "Conservatism penalty should prefer keeping original on near-tie: {fused:?}"
        );
        assert_eq!(fused.auth_tier, AuthorizationTier::Retain);
    }

    #[test]
    fn inflection_guard_keeps_referred_over_refers_on_oov_ed_typo() {
        let text = "The committee refered the zoning proposal to counsel for review.";
        let start = text.find("refered").expect("offset");
        let end = start + "refered".len();
        let issue = ProofreadIssue {
            id: 0,
            block_id: 0,
            start_byte: start,
            end_byte: end,
            original: "refered".to_string(),
            suggestion: "referred".to_string(),
            alternatives: vec!["referred".to_string(), "refers".to_string()],
            category: "spelling".to_string(),
            message: "Possible typo".to_string(),
            origin: IssueOrigin::Tier1,
            rank_note: None,
            fast_resolved: false,
            auth_tier: AuthorizationTier::Suggest,
            candidate_features: vec![
                crate::lexical::CandidateFeatures {
                    word: "referred".to_string(),
                    stat_score: -0.4,
                    edit_distance: 1,
                    phonetic_distance: 0,
                    qwerty_penalty: 0.0,
                    weight: 4_000,
                    in_core_dict: true,
                    from_fst_edit: true,
                    from_transposition: false,
                    from_phonetic: true,
                    from_harper: true,
                    from_split_merge: false,
                    doc_occurrences: 0,
                },
                crate::lexical::CandidateFeatures {
                    word: "refers".to_string(),
                    stat_score: -1.4,
                    edit_distance: 2,
                    phonetic_distance: 1,
                    qwerty_penalty: 0.5,
                    weight: 6_000,
                    in_core_dict: true,
                    from_fst_edit: true,
                    from_transposition: false,
                    from_phonetic: false,
                    from_harper: false,
                    from_split_merge: false,
                    doc_occurrences: 0,
                },
            ],
        };
        let req = build_pill_rerank_request(text, &issue, 0.85, None);
        // Simulate MLM strongly favoring present-tense "refers" (85%) over past-tense "referred" (14%).
        let ai_probs = vec![0.14, 0.85, 0.01];
        let fused = fuse_candidate_scores(&issue, &req, &ai_probs, &FusionParams::default());
        assert_eq!(
            fused.ordered_alternatives.first().map(String::as_str),
            Some("referred"),
            "Inflection guard must keep past-tense 'referred' over 'refers': {fused:?}"
        );
    }

    #[test]
    fn confusable_probe_flags_contextual_homophones_and_preserves_valid_usage() {
        let text = "The oak trim will compliment the cedar panels, and builders must submit they're invoices.";
        let mut report = ProofreadReport {
            blocks: vec![ParagraphBlock {
                id: 0,
                start_byte: 0,
                end_byte: text.len(),
                prose_score: 0.95,
                kind: ParagraphKind::Prose,
                manual_override: None,
                masked_spans: Vec::new(),
                skip_reason: None,
            }],
            issues: Vec::new(),
            elapsed_ms: 1,
            prose_word_count: 15,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };
        let backend = MockRankerBackend::new(&[
            ("complement", 6.0),
            ("compliment", -2.0),
            ("their", 6.0),
            ("there", -1.0),
            ("they're", -2.5),
        ]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let mock_confusables = |word: &str| -> Vec<String> {
            match word {
                "compliment" => vec!["complement".to_string()],
                "they're" => vec!["their".to_string(), "there".to_string()],
                _ => Vec::new(),
            }
        };
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
            confusables: Some(&mock_confusables),
        };

        let applied =
            apply_smart_ranking(text, &mut report, &backend, &ctx, |_| {}).expect("smart rank");
        assert_eq!(applied, 2);
        assert_eq!(report.issues.len(), 2);
        assert_eq!(report.issues[0].original, "compliment");
        assert_eq!(report.issues[0].suggestion, "complement");
        assert_eq!(report.issues[0].origin, IssueOrigin::SmartRanked);
        assert_eq!(report.issues[1].original, "they're");
        assert_eq!(report.issues[1].suggestion, "their");
        assert_eq!(report.issues[1].origin, IssueOrigin::SmartRanked);
    }

    #[test]
    fn extract_sentence_span_handles_multibyte_utf8_straddling_480_byte_limit() {
        // Each em-dash '—' is 3 UTF-8 bytes; repeat enough so clamping at
        // MAX_SENTENCE_SIDE_BYTES (480) lands inside a multi-byte char on both sides.
        let left_pad = format!("{}a", "—".repeat(170));
        let target = "occured";
        let right_pad = format!("b{}", "“café”—".repeat(80));
        let doc = format!("{left_pad} {target} {right_pad}");
        let start = doc.find(target).expect("target start");
        let end = start + target.len();

        assert!(start > MAX_SENTENCE_SIDE_BYTES);
        assert!(doc.len() - end > MAX_SENTENCE_SIDE_BYTES);
        // Verify the raw +/- 480 byte offsets actually land mid-character.
        assert!(!doc.is_char_boundary(start - MAX_SENTENCE_SIDE_BYTES));
        assert!(!doc.is_char_boundary(end + MAX_SENTENCE_SIDE_BYTES));

        let (sent_start, sent_end) = extract_sentence_span(&doc, start, end);
        assert!(doc.is_char_boundary(sent_start));
        assert!(doc.is_char_boundary(sent_end));
        assert!(sent_start <= start && end <= sent_end);
        let slice = &doc[sent_start..sent_end];
        assert!(slice.contains(target));
    }

    #[test]
    fn confusable_probe_scans_unicode_curly_apostrophe_as_single_token() {
        let text =
            "The museum restored it\u{2019}s dome, and visitors shared they\u{2019}re photos.";
        let blocks = vec![ParagraphBlock {
            id: 0,
            start_byte: 0,
            end_byte: text.len(),
            prose_score: 0.95,
            kind: ParagraphKind::Prose,
            manual_override: None,
            masked_spans: Vec::new(),
            skip_reason: None,
        }];
        let queried = std::cell::RefCell::new(Vec::new());
        let lookup = |normalized: &str| -> Vec<String> {
            if normalized.contains('\'') {
                queried.borrow_mut().push(normalized.to_string());
            }
            match normalized {
                "it's" => vec!["its".to_string()],
                "they're" => vec!["their".to_string(), "there".to_string()],
                _ => Vec::new(),
            }
        };
        let (probes, truncated) = collect_confusable_probes(text, &blocks, &[], &lookup);
        assert!(!truncated);
        assert_eq!(probes.len(), 2, "probes={probes:?}");
        assert_eq!(probes[0].original, "it\u{2019}s");
        assert_eq!(
            &text[probes[0].start_byte..probes[0].end_byte],
            "it\u{2019}s"
        );
        assert_eq!(probes[0].alternatives, vec!["its"]);
        assert_eq!(probes[1].original, "they\u{2019}re");
        assert_eq!(
            &text[probes[1].start_byte..probes[1].end_byte],
            "they\u{2019}re"
        );
        assert_eq!(probes[1].alternatives, vec!["their", "there"]);
        assert_eq!(*queried.borrow(), vec!["it's", "they're"]);
    }

    #[test]
    fn confusable_probe_sets_truncated_flag_when_candidates_exceed_cap() {
        let text = vec!["principal"; MAX_CONFUSABLE_PROBES + 5].join(" ");
        let mut report = ProofreadReport {
            blocks: vec![ParagraphBlock {
                id: 0,
                start_byte: 0,
                end_byte: text.len(),
                prose_score: 0.95,
                kind: ParagraphKind::Prose,
                manual_override: None,
                masked_spans: Vec::new(),
                skip_reason: None,
            }],
            issues: Vec::new(),
            elapsed_ms: 1,
            prose_word_count: MAX_CONFUSABLE_PROBES + 5,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };
        let backend = MockRankerBackend::new(&[("principal", 3.0), ("principle", -2.0)]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let lookup = |w: &str| {
            if w == "principal" {
                vec!["principle".to_string()]
            } else {
                Vec::new()
            }
        };
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
            confusables: Some(&lookup),
        };
        let _ = apply_smart_ranking(&text, &mut report, &backend, &ctx, |_| {}).expect("rank");
        assert!(
            report.confusable_probes_truncated,
            "Expected confusable_probes_truncated=true when candidates exceed MAX_CONFUSABLE_PROBES"
        );
    }
}
