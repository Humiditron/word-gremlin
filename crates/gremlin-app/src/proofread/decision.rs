/*
######################################################
||                                                  ||
||  File:       decision.rs                         ||
||  Abstract:   Tier 1.5 ONNX decision backends.    ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Pluggable Tier 1.5 ONNX decision-model backends (`safedecide-140m`, `decima-small`,
//! `bekko-17m`, `bekko-68m`, and user-uploaded custom ONNX models) with lazy loading,
//! deterministic drop/unload (`0 B` retained when closed or disabled), and async post-Pass-1
//! `MIXED`-block tie-breaking and selection-pill reranking.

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

use crate::config::resolve_onnx_runtime_dll_path;
use crate::proofread::pass2::CancelToken;
use crate::proofread::segmenter::{ParagraphBlock, ParagraphKind};
use crate::proofread::{AuthorizationTier, IssueOrigin, ProofreadIssue, ProofreadReport};

const SAFEDECIDE_TEMP_CHOICE: f32 = 1.113_461_2;
const SAFEDECIDE_TEMP_NOUL: f32 = 1.100_643_2;
const DECIMA_TEMP: f32 = 0.936;
const DECIMA_STATE_MAX_TOKENS: usize = 512;
const DECIMA_OPTION_MAX_TOKENS: usize = 128;
const DECIMA_OPTION_CACHE_CAP: usize = 256;
const CROSS_ENCODER_MAX_TOKENS: usize = 512;
const MAX_SENTENCE_SIDE_BYTES: usize = 480;
const MAX_RANKED_ALTERNATIVES: usize = 5;

/// Recoverable errors returned by Tier 1.5 ONNX decision backends.
#[derive(Debug, Error)]
pub enum DecisionError {
    /// Required ONNX model or tokenizer file does not exist on disk.
    #[error("decision model file missing: {0}")]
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
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Returned by DecisionRuntime::decide")
    )]
    #[error("decision backend is not loaded")]
    NotLoaded,
}

/// Architecture family of a Tier 1.5 ONNX decision model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionModelKind {
    /// Pairwise cross-encoder (`safedecide-140m`, exact 0% option-order flip).
    CrossEncoder,
    /// Late-interaction encoder + scorer (`decima-small`, cached option encodings).
    LateInteraction,
    /// Shared-prefix `ModernBERT` decision encoder (`bekko-17m`, `bekko-68m`).
    SharedPrefix,
    /// User-imported custom ONNX cross-encoder bundle.
    CustomCrossEncoder,
}

/// Task mode controlling temperature calibration on supported backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    /// Discrete multi-option selection (e.g., prose vs code, pill reranking).
    Choice,
    /// Binary or abstention-calibrated decision.
    Noul,
}

/// Action gate derived from calibrated confidence vs `automate_threshold`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionAction {
    /// Confidence met or exceeded the threshold; safe to apply automatically.
    Automate,
    /// Confidence fell below threshold; keep deterministic Tier 1 result.
    Escalate,
}

/// Single candidate option submitted to a [`DecisionBackend`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecisionOption {
    /// Stable caller-defined identifier for this option.
    pub id: String,
    /// Short display label or replacement string.
    pub label: String,
    /// Optional explanatory description appended during encoding.
    pub description: Option<String>,
}

/// Structured prompt submitted to a [`DecisionBackend`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionRequest {
    /// Context text (paragraph excerpt or surrounding sentence window).
    pub state: String,
    /// Decision question (e.g., `"Is this block prose or code?"`).
    pub question: String,
    /// Candidate options to score (must contain at least 2 entries).
    pub options: Vec<DecisionOption>,
    /// Calibration mode (`Choice` or `Noul`).
    pub kind: DecisionKind,
    /// Minimum calibrated probability required for [`DecisionAction::Automate`].
    pub automate_threshold: f32,
}

/// Calibrated probability distribution and gate action returned by [`DecisionBackend::decide`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionResult {
    /// Softmax probabilities aligned 1:1 with [`DecisionRequest::options`].
    pub scores: Vec<f32>,
    /// Index of the highest-scoring option in [`DecisionRequest::options`].
    pub best_index: usize,
    /// Calibrated probability of `best_index`.
    pub best_confidence: f32,
    /// Gate decision (`Automate` when `best_confidence >= automate_threshold`).
    pub action: DecisionAction,
    /// Wall-clock inference time in milliseconds.
    pub elapsed_ms: u64,
}

/// User-facing configuration for Tier 1.5 Smart Ranking.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartRankingConfig {
    /// Master switch; when `false`, zero ONNX memory is allocated.
    pub enabled: bool,
    /// Active model identifier (e.g., `"safedecide-140m"`, `"decima-small"`, `"bekko-17m"`).
    pub model_id: String,
    /// Calibrated confidence threshold for automatic re-classification/reranking.
    pub automate_threshold: f32,
    /// Whether to tie-break `MIXED` blocks (prose vs code).
    pub rank_code_vs_prose: bool,
    /// Whether to rerank Tier 1 selection pills (`<= 4` chips).
    pub rank_selection_pills: bool,
}

impl Default for SmartRankingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            model_id: "safedecide-140m".to_string(),
            automate_threshold: 0.70,
            rank_code_vs_prose: true,
            rank_selection_pills: true,
        }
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

/// Pluggable Tier 1.5 ONNX decision model contract.
pub trait DecisionBackend: Send + Sync {
    /// Returns the identifier of the loaded decision model.
    fn model_id(&self) -> &str;

    /// Scores `req.options` against `req.state` and `req.question`.
    ///
    /// # Returns
    ///
    /// A [`DecisionResult`] with calibrated softmax probabilities and gate action.
    ///
    /// # Errors
    ///
    /// Returns [`DecisionError`] if validation, tokenization, or ONNX inference fails.
    fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError>;
}

/// Cross-encoder adapter (`safedecide-140m` and custom single-file ONNX cross-encoders).
///
/// Scores every `(state, question, option)` triple independently so option ordering has
/// exact `0%` flip rate.
pub struct CrossEncoderAdapter {
    model_id: String,
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    max_tokens: usize,
}

impl CrossEncoderAdapter {
    /// Loads a cross-encoder ONNX model and `tokenizer.json` from `model_dir`.
    ///
    /// # Returns
    ///
    /// An initialized [`CrossEncoderAdapter`] configured for single-thread CPU inference.
    ///
    /// # Errors
    ///
    /// Returns [`DecisionError`] if `model.onnx` or `tokenizer.json` is missing or invalid.
    pub fn load(model_id: &str, model_dir: &Path) -> Result<Self, DecisionError> {
        let onnx_path = model_dir.join("model.onnx");
        let tok_path = model_dir.join("tokenizer.json");
        let session = build_onnx_session(&onnx_path)?;
        let tokenizer = load_tokenizer(&tok_path)?;
        Ok(Self {
            model_id: model_id.to_string(),
            session: Mutex::new(session),
            tokenizer,
            max_tokens: CROSS_ENCODER_MAX_TOKENS,
        })
    }
}

impl DecisionBackend for CrossEncoderAdapter {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError> {
        validate_request(req)?;
        let t0 = Instant::now();
        let mut logits = Vec::with_capacity(req.options.len());

        let mut session = self
            .session
            .lock()
            .map_err(|err| DecisionError::OnnxRuntime(format!("session lock poisoned: {err}")))?;

        for option in &req.options {
            let prompt = format_cross_encoder_input(req, option);
            let encoded = encode_truncated(&self.tokenizer, &prompt, self.max_tokens)?;
            let out = run_sequence_session(&mut session, encoded)?;
            let logit = extract_scalar_logit(&out)?;
            logits.push(logit);
        }

        let temp = match req.kind {
            DecisionKind::Choice => SAFEDECIDE_TEMP_CHOICE,
            DecisionKind::Noul => SAFEDECIDE_TEMP_NOUL,
        };
        finalize_decision(&logits, temp, req.automate_threshold, elapsed_ms(t0))
    }
}

#[derive(Clone)]
struct EncodedHidden {
    data: Vec<f32>,
    seq_len: usize,
    hidden_dim: usize,
    attention_mask: Vec<i64>,
}

/// Late-interaction adapter (`decima-small`) with bounded option-encoding cache (`256` entries)
/// and `512`-token state / `64`-token option limits.
pub struct LateInteractionAdapter {
    model_id: String,
    encoder: Mutex<Session>,
    scorer: Option<Mutex<Session>>,
    tokenizer: Tokenizer,
    option_cache: Mutex<HashMap<String, EncodedHidden>>,
}

impl LateInteractionAdapter {
    /// Loads `decima-small` from `model_dir` (supports either `encoder.onnx` + `scorer.onnx`
    /// or a unified `model.onnx`).
    ///
    /// # Returns
    ///
    /// An initialized [`LateInteractionAdapter`] with an empty option-encoding cache.
    ///
    /// # Errors
    ///
    /// Returns [`DecisionError`] if required ONNX or tokenizer files are missing or invalid.
    pub fn load(model_id: &str, model_dir: &Path) -> Result<Self, DecisionError> {
        let tok_path = model_dir.join("tokenizer.json");
        let tokenizer = load_tokenizer(&tok_path)?;

        let encoder_path = model_dir.join("encoder.onnx");
        let scorer_path = model_dir.join("scorer.onnx");
        if encoder_path.is_file() {
            let encoder = build_onnx_session(&encoder_path)?;
            let scorer = if scorer_path.is_file() {
                Some(Mutex::new(build_onnx_session(&scorer_path)?))
            } else {
                None
            };
            return Ok(Self {
                model_id: model_id.to_string(),
                encoder: Mutex::new(encoder),
                scorer,
                tokenizer,
                option_cache: Mutex::new(HashMap::new()),
            });
        }

        let unified_path = model_dir.join("model.onnx");
        let encoder = build_onnx_session(&unified_path)?;
        Ok(Self {
            model_id: model_id.to_string(),
            encoder: Mutex::new(encoder),
            scorer: None,
            tokenizer,
            option_cache: Mutex::new(HashMap::new()),
        })
    }

    fn encode_option_cached(&self, option_text: &str) -> Result<EncodedHidden, DecisionError> {
        if let Ok(cache) = self.option_cache.lock()
            && let Some(cached) = cache.get(option_text)
        {
            return Ok(cached.clone());
        }

        let encoded = encode_truncated(&self.tokenizer, option_text, DECIMA_OPTION_MAX_TOKENS)?;
        let hidden = {
            let mut session = self.encoder.lock().map_err(|err| {
                DecisionError::OnnxRuntime(format!("encoder lock poisoned: {err}"))
            })?;
            run_encoder_session(&mut session, encoded)?
        };

        if let Ok(mut cache) = self.option_cache.lock() {
            if cache.len() >= DECIMA_OPTION_CACHE_CAP {
                cache.clear();
            }
            cache.insert(option_text.to_string(), hidden.clone());
        }
        Ok(hidden)
    }

    fn score_options(
        &self,
        state: &EncodedHidden,
        choices: &[EncodedHidden],
    ) -> Result<Vec<f32>, DecisionError> {
        if let Some(scorer_lock) = &self.scorer {
            let mut scorer = scorer_lock.lock().map_err(|err| {
                DecisionError::OnnxRuntime(format!("scorer lock poisoned: {err}"))
            })?;
            let uses_masked_late_interaction = scorer
                .inputs()
                .iter()
                .any(|input| input.name() == "state_mask");
            if uses_masked_late_interaction {
                return run_late_interaction_scorer(&mut scorer, state, choices);
            }
            let state_pooled = mean_pool_hidden(state);
            let mut logits = Vec::with_capacity(choices.len());
            for choice in choices {
                let opt_pooled = mean_pool_hidden(choice);
                let state_tensor =
                    Tensor::from_array(([1usize, state_pooled.len()], state_pooled.clone()))
                        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
                let opt_tensor = Tensor::from_array(([1usize, opt_pooled.len()], opt_pooled))
                    .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
                let outputs = scorer
                    .run(ort::inputs![state_tensor, opt_tensor])
                    .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
                let (_, raw) = outputs[0]
                    .try_extract_tensor::<f32>()
                    .map_err(|err| DecisionError::InvalidOutput(err.to_string()))?;
                logits.push(extract_scalar_logit(raw)?);
            }
            return Ok(logits);
        }

        let state_pooled = mean_pool_hidden(state);
        Ok(choices
            .iter()
            .map(|c| cosine_similarity(&state_pooled, &mean_pool_hidden(c)))
            .collect())
    }
}

impl DecisionBackend for LateInteractionAdapter {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError> {
        validate_request(req)?;
        let t0 = Instant::now();

        let state_prompt = format!("query: {}\n{}", req.question, req.state);
        let state_enc = encode_truncated(&self.tokenizer, &state_prompt, DECIMA_STATE_MAX_TOKENS)?;
        let state_hidden = {
            let mut session = self.encoder.lock().map_err(|err| {
                DecisionError::OnnxRuntime(format!("encoder lock poisoned: {err}"))
            })?;
            run_encoder_session(&mut session, state_enc)?
        };

        let mut choice_hiddens = Vec::with_capacity(req.options.len());
        for option in &req.options {
            let opt_text = format_option_text(option);
            choice_hiddens.push(self.encode_option_cached(&opt_text)?);
        }
        let logits = self.score_options(&state_hidden, &choice_hiddens)?;

        finalize_decision(&logits, DECIMA_TEMP, req.automate_threshold, elapsed_ms(t0))
    }
}

/// Shared-prefix `ModernBERT` adapter (`bekko-17m` / `bekko-68m`).
pub struct SharedPrefixAdapter {
    model_id: String,
    session: Mutex<Session>,
    tokenizer: Tokenizer,
    max_tokens: usize,
}

impl SharedPrefixAdapter {
    /// Loads a `bekko` ONNX model and `tokenizer.json` from `model_dir`.
    ///
    /// # Returns
    ///
    /// An initialized [`SharedPrefixAdapter`].
    ///
    /// # Errors
    ///
    /// Returns [`DecisionError`] if `model.onnx` or `tokenizer.json` is missing or invalid.
    pub fn load(model_id: &str, model_dir: &Path) -> Result<Self, DecisionError> {
        let onnx_path = model_dir.join("model.onnx");
        let tok_path = model_dir.join("tokenizer.json");
        let session = build_onnx_session(&onnx_path)?;
        let tokenizer = load_tokenizer(&tok_path)?;
        Ok(Self {
            model_id: model_id.to_string(),
            session: Mutex::new(session),
            tokenizer,
            max_tokens: CROSS_ENCODER_MAX_TOKENS,
        })
    }

    fn run_shared_prefix_batch(
        &self,
        session: &mut Session,
        req: &DecisionRequest,
    ) -> Result<Vec<f32>, DecisionError> {
        let prefix_text = format!("Instruction: {}\nState: {}", req.question, req.state);
        let prefix_enc = encode_truncated(&self.tokenizer, &prefix_text, self.max_tokens)?;
        let prefix_len = prefix_enc.seq_len;
        let prefix_mask: Vec<bool> = prefix_enc.attention_mask.iter().map(|&m| m != 0).collect();

        let sep_id = self
            .tokenizer
            .token_to_id("[SEP]")
            .map_or(50282i64, i64::from);
        let pad_id = self
            .tokenizer
            .token_to_id("[PAD]")
            .map_or(50283i64, i64::from);

        let mut encoded_docs: Vec<Vec<i64>> = Vec::with_capacity(req.options.len());
        let mut max_doc_len = 1usize;
        let doc_cap = self.max_tokens.saturating_sub(1).max(1);
        for opt in &req.options {
            let doc_text = match opt.description.as_deref().map(str::trim) {
                Some(desc) if !desc.is_empty() => format!("Candidate: {}: {desc}", opt.label),
                _ => format!("Candidate: {}", opt.label),
            };
            let enc = self
                .tokenizer
                .encode(doc_text, false)
                .map_err(|err| DecisionError::TokenizerEncode(err.to_string()))?;
            let mut ids: Vec<i64> = enc
                .get_ids()
                .iter()
                .take(doc_cap)
                .map(|&id| i64::from(id))
                .collect();
            ids.push(sep_id);
            max_doc_len = max_doc_len.max(ids.len());
            encoded_docs.push(ids);
        }

        let num_candidates = encoded_docs.len();
        let mut doc_ids = Vec::with_capacity(num_candidates * max_doc_len);
        let mut doc_mask = Vec::with_capacity(num_candidates * max_doc_len);
        for ids in &encoded_docs {
            let real_len = ids.len();
            doc_ids.extend_from_slice(ids);
            doc_mask.resize(doc_mask.len() + real_len, true);
            if real_len < max_doc_len {
                let pad_count = max_doc_len - real_len;
                doc_ids.resize(doc_ids.len() + pad_count, pad_id);
                doc_mask.resize(doc_mask.len() + pad_count, false);
            }
        }
        let owners = vec![0i64; num_candidates];

        let prefix_ids_t = Tensor::from_array(([1usize, prefix_len], prefix_enc.input_ids))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
        let prefix_mask_t = Tensor::from_array(([1usize, prefix_len], prefix_mask))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
        let doc_ids_t = Tensor::from_array(([num_candidates, max_doc_len], doc_ids))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
        let doc_mask_t = Tensor::from_array(([num_candidates, max_doc_len], doc_mask))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
        let owners_t = Tensor::from_array(([num_candidates], owners))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;

        let outputs = session
            .run(ort::inputs![
                "prefix_ids" => prefix_ids_t,
                "prefix_mask" => prefix_mask_t,
                "doc_ids" => doc_ids_t,
                "doc_mask" => doc_mask_t,
                "owners" => owners_t,
            ])
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;

        let (out_shape, raw) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|err| DecisionError::InvalidOutput(err.to_string()))?;
        let stride = if out_shape.len() >= 2 {
            usize::try_from(out_shape[1]).unwrap_or(1).max(1)
        } else {
            1
        };
        let task_col = match req.kind {
            DecisionKind::Choice => 0,
            DecisionKind::Noul => 1usize.min(stride.saturating_sub(1)),
        };

        let mut logits = Vec::with_capacity(num_candidates);
        for i in 0..num_candidates {
            let idx = i * stride + task_col;
            let val = raw.get(idx).copied().ok_or_else(|| {
                DecisionError::InvalidOutput(format!(
                    "bekko logits index {idx} out of bounds for len {}",
                    raw.len()
                ))
            })?;
            logits.push(val);
        }
        Ok(logits)
    }
}

impl DecisionBackend for SharedPrefixAdapter {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError> {
        validate_request(req)?;
        let t0 = Instant::now();

        let mut session = self
            .session
            .lock()
            .map_err(|err| DecisionError::OnnxRuntime(format!("session lock poisoned: {err}")))?;

        let uses_shared_prefix = session
            .inputs()
            .iter()
            .any(|input| input.name() == "prefix_ids");

        let logits = if uses_shared_prefix {
            self.run_shared_prefix_batch(&mut session, req)?
        } else {
            let mut seq_logits = Vec::with_capacity(req.options.len());
            for option in &req.options {
                let prompt = format_cross_encoder_input(req, option);
                let encoded = encode_truncated(&self.tokenizer, &prompt, self.max_tokens)?;
                let out = run_sequence_session(&mut session, encoded)?;
                seq_logits.push(extract_scalar_logit(&out)?);
            }
            seq_logits
        };

        finalize_decision(&logits, 1.0, req.automate_threshold, elapsed_ms(t0))
    }
}

/// Lazy-load and deterministic-drop runtime manager for the active [`DecisionBackend`].
///
/// Allocates `0 B` of ONNX runtime memory until [`DecisionRuntime::load_from_dir`] is called,
/// and deterministically releases all sessions, tokenizers, and caches on
/// [`DecisionRuntime::unload`].
#[derive(Default)]
pub struct DecisionRuntime {
    backend: Option<Box<dyn DecisionBackend>>,
}

impl DecisionRuntime {
    /// Creates an unloaded runtime retaining `0 B` of ONNX memory.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Explicit runtime constructor alongside Default")
    )]
    #[must_use]
    pub fn new() -> Self {
        Self { backend: None }
    }

    /// Returns `true` when a decision backend is currently loaded in memory.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Runtime status accessor for diagnostics and tests"
        )
    )]
    #[must_use]
    pub fn is_loaded(&self) -> bool {
        self.backend.is_some()
    }

    /// Returns the identifier of the currently loaded model, if any.
    #[must_use]
    pub fn loaded_model_id(&self) -> Option<&str> {
        self.backend.as_deref().map(DecisionBackend::model_id)
    }

    /// Loads `model_id` from `model_dir` if not already loaded, dropping any prior model first.
    ///
    /// # Errors
    ///
    /// Returns [`DecisionError`] if the model bundle cannot be loaded.
    pub fn load_from_dir(
        &mut self,
        model_id: &str,
        kind: DecisionModelKind,
        model_dir: &Path,
    ) -> Result<(), DecisionError> {
        if self.loaded_model_id() == Some(model_id) {
            return Ok(());
        }
        self.unload();
        let loaded: Box<dyn DecisionBackend> = match kind {
            DecisionModelKind::CrossEncoder | DecisionModelKind::CustomCrossEncoder => {
                Box::new(CrossEncoderAdapter::load(model_id, model_dir)?)
            }
            DecisionModelKind::LateInteraction => {
                Box::new(LateInteractionAdapter::load(model_id, model_dir)?)
            }
            DecisionModelKind::SharedPrefix => {
                Box::new(SharedPrefixAdapter::load(model_id, model_dir)?)
            }
        };
        self.backend = Some(loaded);
        Ok(())
    }

    /// Deterministically drops the active ONNX session, tokenizer, and caches.
    pub fn unload(&mut self) {
        self.backend = None;
    }

    /// Executes [`DecisionBackend::decide`] on the currently loaded backend.
    ///
    /// # Returns
    ///
    /// A [`DecisionResult`] from the active backend.
    ///
    /// # Errors
    ///
    /// Returns [`DecisionError::NotLoaded`] if no backend is active, or propagates backend errors.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Direct single-decision helper on DecisionRuntime")
    )]
    pub fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError> {
        let backend = self.backend.as_deref().ok_or(DecisionError::NotLoaded)?;
        backend.decide(req)
    }

    /// Returns a shared reference to the loaded backend, if present.
    #[must_use]
    pub fn backend(&self) -> Option<&dyn DecisionBackend> {
        self.backend.as_deref()
    }
}

/// Execution context for the post-Pass-1 Smart Ranking cascade.
pub struct SmartRankContext<'a> {
    /// Active Smart Ranking configuration.
    pub config: &'a SmartRankingConfig,
    /// Cooperative cancellation token checked between items.
    pub cancel: &'a CancelToken,
    /// Optional compact dictionary glosses keyed by lowercase word (`dict.db` `short_gloss`).
    pub glosses: Option<&'a HashMap<String, String>>,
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
/// Propagates [`DecisionError`] if the backend returns an unrecoverable error.
pub fn apply_smart_ranking<F>(
    text: &str,
    report: &mut ProofreadReport,
    backend: &dyn DecisionBackend,
    ctx: &SmartRankContext<'_>,
    mut on_update: F,
) -> Result<usize, DecisionError>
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

    let total = mixed_indices.len() + pill_indices.len();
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

    // Stage 4 suppression: remove issues where the 3-tier gate chose Retain (Keep Original / low confidence).
    report
        .issues
        .retain(|issue| issue.auth_tier != AuthorizationTier::Retain);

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
    backend: &dyn DecisionBackend,
    ctx: &SmartRankContext<'_>,
    total: usize,
    completed: &mut usize,
    on_update: &mut F,
) -> Result<usize, DecisionError>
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

        let resolved = if res.action == DecisionAction::Automate {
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
    backend: &dyn DecisionBackend,
    ctx: &SmartRankContext<'_>,
    total: usize,
    completed: &mut usize,
    on_update: &mut F,
) -> Result<usize, DecisionError>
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
            if !fused.ordered_alternatives.is_empty() {
                issue.alternatives.clone_from(&fused.ordered_alternatives);
            }
            if !best_label.is_empty() && !runner_up.is_empty() {
                issue.rank_note = Some(format!(
                    "Suggested \"{best_label}\" over \"{runner_up}\" ({pct}%)"
                ));
            }
            (None, false)
        }
        AuthorizationTier::Retain => {
            issue.rank_note = Some(format!("Retained \"{}\" ({pct}%)", issue.original));
            (None, false)
        }
    }
}

struct EncodedSequence {
    input_ids: Vec<i64>,
    attention_mask: Vec<i64>,
    token_type_ids: Vec<i64>,
    seq_len: usize,
}

static ORT_ENV: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);

fn init_ort_env() -> Result<ort::environment::Environment, DecisionError> {
    let mut guard = ORT_ENV.lock().map_err(|_| {
        DecisionError::OnnxRuntime("ONNX Runtime environment lock poisoned".to_string())
    })?;
    if let Some(existing) = guard.as_ref() {
        return Ok(existing.clone());
    }

    let candidate = resolve_onnx_runtime_dll_path();

    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        if let Some(dll_path) = candidate {
            ort::init_from(&dll_path)
                .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
                .with_telemetry(false)
                .build()
                .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))
        } else {
            ort::init()
                .with_telemetry(false)
                .build()
                .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))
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
            return Err(DecisionError::OnnxRuntime(format!(
                "onnxruntime.dll unavailable or incompatible (API >= 22 required): {msg}"
            )));
        }
    };
    *guard = Some(env.clone());
    Ok(env)
}

fn build_onnx_session(model_path: &Path) -> Result<Session, DecisionError> {
    if !model_path.is_file() {
        return Err(DecisionError::ModelMissing(
            model_path.display().to_string(),
        ));
    }
    let env = init_ort_env()?;
    Session::builder(&env)
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
        .with_optimization_level(GraphOptimizationLevel::Level3)
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
        .with_intra_threads(1)
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
        .commit_from_file(model_path)
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))
}

fn load_tokenizer(path: &Path) -> Result<Tokenizer, DecisionError> {
    if !path.is_file() {
        return Err(DecisionError::ModelMissing(path.display().to_string()));
    }
    Tokenizer::from_file(path).map_err(|err| DecisionError::TokenizerLoad(err.to_string()))
}

fn encode_truncated(
    tokenizer: &Tokenizer,
    text: &str,
    max_tokens: usize,
) -> Result<EncodedSequence, DecisionError> {
    let encoding = tokenizer
        .encode(text, true)
        .map_err(|err| DecisionError::TokenizerEncode(err.to_string()))?;
    let ids = encoding.get_ids();
    let mask = encoding.get_attention_mask();
    let types = encoding.get_type_ids();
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
    let token_type_ids: Vec<i64> = if types.is_empty() {
        vec![0; seq_len]
    } else {
        types.iter().take(seq_len).map(|&t| i64::from(t)).collect()
    };

    Ok(EncodedSequence {
        input_ids,
        attention_mask,
        token_type_ids,
        seq_len,
    })
}

fn run_sequence_session(
    session: &mut Session,
    encoded: EncodedSequence,
) -> Result<Vec<f32>, DecisionError> {
    let expects_token_types = session
        .inputs()
        .iter()
        .any(|input| input.name() == "token_type_ids");

    let shape = [1usize, encoded.seq_len];
    let ids_tensor = Tensor::from_array((shape, encoded.input_ids))
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
    let mask_tensor = Tensor::from_array((shape, encoded.attention_mask))
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;

    let outputs = if expects_token_types {
        let type_tensor = Tensor::from_array((shape, encoded.token_type_ids))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
        session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
                "token_type_ids" => type_tensor,
            ])
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
    } else {
        session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
            ])
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
    };

    let (_, raw) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|err| DecisionError::InvalidOutput(err.to_string()))?;
    Ok(raw.to_vec())
}

fn run_encoder_session(
    session: &mut Session,
    encoded: EncodedSequence,
) -> Result<EncodedHidden, DecisionError> {
    let expects_token_types = session
        .inputs()
        .iter()
        .any(|input| input.name() == "token_type_ids");

    let shape = [1usize, encoded.seq_len];
    let mask_copy = encoded.attention_mask.clone();
    let ids_tensor = Tensor::from_array((shape, encoded.input_ids))
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
    let mask_tensor = Tensor::from_array((shape, encoded.attention_mask))
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;

    let outputs = if expects_token_types {
        let type_tensor = Tensor::from_array((shape, encoded.token_type_ids))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
        session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
                "token_type_ids" => type_tensor,
            ])
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
    } else {
        session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
            ])
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?
    };

    let (out_shape, raw) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|err| DecisionError::InvalidOutput(err.to_string()))?;
    let dims: Vec<usize> = out_shape
        .iter()
        .map(|&d| usize::try_from(d).unwrap_or(0))
        .collect();
    let (seq_len, hidden_dim, attention_mask) = match dims.as_slice() {
        [1, s, h] if *s > 0 && *h > 0 => (*s, *h, mask_copy),
        [1, h] if *h > 0 => (1, *h, vec![1i64]),
        _ => {
            return Err(DecisionError::InvalidOutput(format!(
                "unexpected encoder output shape: {dims:?}"
            )));
        }
    };

    Ok(EncodedHidden {
        data: raw.to_vec(),
        seq_len,
        hidden_dim,
        attention_mask,
    })
}

fn pack_padded_choices(
    choices: &[EncodedHidden],
    hidden_dim: usize,
) -> (Vec<f32>, Vec<i64>, usize) {
    let n_choices = choices.len();
    let max_seq = choices.iter().map(|c| c.seq_len).max().unwrap_or(1).max(1);
    let mut choice_h = vec![0.0f32; n_choices * max_seq * hidden_dim];
    let mut choice_mask = vec![0i64; n_choices * max_seq];

    for (idx, choice) in choices.iter().enumerate() {
        let copy_tokens = choice.seq_len.min(max_seq);
        let copy_floats = copy_tokens * hidden_dim;
        let dst_h_start = idx * max_seq * hidden_dim;
        if choice.data.len() >= copy_floats {
            choice_h[dst_h_start..dst_h_start + copy_floats]
                .copy_from_slice(&choice.data[..copy_floats]);
        }
        let dst_m_start = idx * max_seq;
        let copy_mask = choice.attention_mask.len().min(copy_tokens);
        choice_mask[dst_m_start..dst_m_start + copy_mask]
            .copy_from_slice(&choice.attention_mask[..copy_mask]);
    }

    (choice_h, choice_mask, max_seq)
}

fn run_late_interaction_scorer(
    scorer: &mut Session,
    state: &EncodedHidden,
    choices: &[EncodedHidden],
) -> Result<Vec<f32>, DecisionError> {
    let hidden_dim = state.hidden_dim;
    let n_choices = choices.len();
    let (choice_h, choice_mask, max_choice_seq) = pack_padded_choices(choices, hidden_dim);

    let state_h_tensor =
        Tensor::from_array(([1usize, state.seq_len, hidden_dim], state.data.clone()))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
    let state_mask_tensor =
        Tensor::from_array(([1usize, state.seq_len], state.attention_mask.clone()))
            .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
    let choice_h_tensor = Tensor::from_array(([n_choices, max_choice_seq, hidden_dim], choice_h))
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;
    let choice_mask_tensor = Tensor::from_array(([n_choices, max_choice_seq], choice_mask))
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;

    let outputs = scorer
        .run(ort::inputs![
            "state_h" => state_h_tensor,
            "state_mask" => state_mask_tensor,
            "choice_h" => choice_h_tensor,
            "choice_mask" => choice_mask_tensor,
        ])
        .map_err(|err| DecisionError::OnnxRuntime(err.to_string()))?;

    let (_, raw) = outputs[0]
        .try_extract_tensor::<f32>()
        .map_err(|err| DecisionError::InvalidOutput(err.to_string()))?;
    if raw.len() < n_choices {
        return Err(DecisionError::InvalidOutput(format!(
            "scorer returned {} scores for {} choices",
            raw.len(),
            n_choices
        )));
    }
    Ok(raw[..n_choices].to_vec())
}

fn mean_pool_hidden(hidden: &EncodedHidden) -> Vec<f32> {
    if hidden.seq_len <= 1 || hidden.hidden_dim == 0 {
        return hidden.data.clone();
    }
    let mut pooled = vec![0.0f32; hidden.hidden_dim];
    let mut active = 0.0f32;
    for tok in 0..hidden.seq_len {
        if hidden.attention_mask.get(tok).copied().unwrap_or(1) == 0 {
            continue;
        }
        let start = tok * hidden.hidden_dim;
        let end = start + hidden.hidden_dim;
        if end > hidden.data.len() {
            break;
        }
        for (dst, &val) in pooled.iter_mut().zip(&hidden.data[start..end]) {
            *dst += val;
        }
        active += 1.0;
    }
    if active > 0.0 {
        for v in &mut pooled {
            *v /= active;
        }
    }
    pooled
}

fn validate_request(req: &DecisionRequest) -> Result<(), DecisionError> {
    if req.options.len() < 2 {
        return Err(DecisionError::InvalidRequest(
            "at least 2 options are required".to_string(),
        ));
    }
    if !(0.0..=1.0).contains(&req.automate_threshold) {
        return Err(DecisionError::InvalidRequest(format!(
            "automate_threshold must be in [0.0, 1.0], got {}",
            req.automate_threshold
        )));
    }
    Ok(())
}

fn format_cross_encoder_input(req: &DecisionRequest, option: &DecisionOption) -> String {
    let opt = format_option_text(option);
    format!(
        "State: {}\nQuestion: {}\nOption: {}",
        req.state, req.question, opt
    )
}

fn format_option_text(option: &DecisionOption) -> String {
    match &option.description {
        Some(desc) if !desc.trim().is_empty() => format!("{} — {}", option.label, desc.trim()),
        _ => option.label.clone(),
    }
}

fn extract_scalar_logit(raw: &[f32]) -> Result<f32, DecisionError> {
    if raw.is_empty() {
        return Err(DecisionError::InvalidOutput(
            "model returned empty output tensor".to_string(),
        ));
    }
    if raw.len() == 2 {
        // Binary classification heads emit [neg_logit, pos_logit].
        return Ok(raw[1] - raw[0]);
    }
    Ok(raw[0])
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for i in 0..n {
        dot = a[i].mul_add(b[i], dot);
        norm_a = a[i].mul_add(a[i], norm_a);
        norm_b = b[i].mul_add(b[i], norm_b);
    }
    let denom = norm_a.sqrt() * norm_b.sqrt();
    if denom <= f32::EPSILON {
        0.0
    } else {
        dot / denom
    }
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
) -> Result<DecisionResult, DecisionError> {
    if logits.is_empty() {
        return Err(DecisionError::InvalidOutput(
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
        DecisionAction::Automate
    } else {
        DecisionAction::Escalate
    };
    Ok(DecisionResult {
        scores,
        best_index,
        best_confidence,
        action,
        elapsed_ms: elapsed,
    })
}

fn build_code_vs_prose_request(block_text: &str, threshold: f32) -> DecisionRequest {
    DecisionRequest {
        state: block_text.to_string(),
        question: "Should this paragraph be proofread as natural prose or skipped as source code?"
            .to_string(),
        options: vec![
            DecisionOption {
                id: "prose".to_string(),
                label: "Natural prose".to_string(),
                description: Some("Human-written sentences, notes, or documentation.".to_string()),
            },
            DecisionOption {
                id: "code".to_string(),
                label: "Source code".to_string(),
                description: Some(
                    "Programming syntax, shell commands, logs, JSON, or config.".to_string(),
                ),
            },
        ],
        kind: DecisionKind::Choice,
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
            alpha: 0.35,
            beta: 1.0,
            gamma_oov: 0.15,
            gamma_in_vocab: 0.45,
            tau_auto: 0.70,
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
    req: &DecisionRequest,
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
        let change_penalty = if is_keep { 0.0 } else { gamma };
        let s_final = params.beta.mul_add(p_ai.ln(), params.alpha * centered_stat) - change_penalty;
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
) -> DecisionRequest {
    let (sent_start, sent_end) = extract_sentence_span(text, issue.start_byte, issue.end_byte);
    let sentence = text.get(sent_start..sent_end).unwrap_or("").trim();
    let rel_start = issue.start_byte.saturating_sub(sent_start);
    let rel_end = issue.end_byte.saturating_sub(sent_start);
    let raw_slice = text.get(sent_start..sent_end).unwrap_or("");
    let mut options: Vec<DecisionOption> = issue
        .alternatives
        .iter()
        .take(MAX_RANKED_ALTERNATIVES)
        .enumerate()
        .map(|(idx, alt)| {
            let candidate_sentence = if rel_start <= rel_end
                && rel_end <= raw_slice.len()
                && raw_slice.is_char_boundary(rel_start)
                && raw_slice.is_char_boundary(rel_end)
            {
                let mut s = String::with_capacity(raw_slice.len() + alt.len());
                s.push_str(&raw_slice[..rel_start]);
                s.push_str(alt);
                s.push_str(&raw_slice[rel_end..]);
                s.trim().to_string()
            } else {
                format!("Replace '{}' with '{}'", issue.original, alt)
            };
            let description = glosses
                .and_then(|map| map.get(&alt.to_ascii_lowercase()))
                .filter(|g| !g.is_empty())
                .map_or_else(
                    || candidate_sentence.clone(),
                    |gloss| format!("{candidate_sentence} | {alt} {gloss}"),
                );
            DecisionOption {
                id: format!("alt_{idx}"),
                label: alt.clone(),
                description: Some(description),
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
            .map_or_else(
                || format!("Keep '{}' unchanged: {sentence}", issue.original),
                |gloss| {
                    format!(
                        "Keep '{}' unchanged: {sentence} | {} {gloss}",
                        issue.original, issue.original
                    )
                },
            );
        options.push(DecisionOption {
            id: KEEP_ORIGINAL_OPTION_ID.to_string(),
            label: issue.original.clone(),
            description: Some(orig_desc),
        });
    }

    DecisionRequest {
        state: sentence.to_string(),
        question: format!(
            "Select the best replacement for '{}' in this sentence, or keep the original word.",
            issue.original
        ),
        options,
        kind: DecisionKind::Choice,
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

fn elapsed_ms(t0: Instant) -> u64 {
    u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proofread::segmenter::ParagraphBlock;

    struct MockDecisionBackend {
        scores_by_label: HashMap<String, f32>,
    }

    impl MockDecisionBackend {
        fn new(entries: &[(&str, f32)]) -> Self {
            let scores_by_label = entries
                .iter()
                .map(|(k, v)| ((*k).to_string(), *v))
                .collect();
            Self { scores_by_label }
        }
    }

    impl DecisionBackend for MockDecisionBackend {
        fn model_id(&self) -> &'static str {
            "mock-decision"
        }

        fn decide(&self, req: &DecisionRequest) -> Result<DecisionResult, DecisionError> {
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
        let backend = MockDecisionBackend::new(&[("enough", 3.0), ("enuf", 0.1), ("snuff", -0.5)]);
        let req_a = DecisionRequest {
            state: "That is enuff for today.".to_string(),
            question: "Best replacement?".to_string(),
            options: vec![
                DecisionOption {
                    id: "0".to_string(),
                    label: "enough".to_string(),
                    description: None,
                },
                DecisionOption {
                    id: "1".to_string(),
                    label: "enuf".to_string(),
                    description: None,
                },
                DecisionOption {
                    id: "2".to_string(),
                    label: "snuff".to_string(),
                    description: None,
                },
            ],
            kind: DecisionKind::Choice,
            automate_threshold: 0.70,
        };
        let mut req_b = req_a.clone();
        req_b.options.reverse();

        let res_a = backend.decide(&req_a).expect("decide A");
        let res_b = backend.decide(&req_b).expect("decide B");

        assert_eq!(res_a.action, DecisionAction::Automate);
        assert_eq!(req_a.options[res_a.best_index].label, "enough");
        assert_eq!(req_b.options[res_b.best_index].label, "enough");
        assert!((res_a.best_confidence - res_b.best_confidence).abs() < 1e-6);
    }

    #[test]
    fn threshold_gates_automate_vs_escalate() {
        let backend = MockDecisionBackend::new(&[("a", 0.4), ("b", 0.2)]);
        let req = DecisionRequest {
            state: "ambiguous".to_string(),
            question: "choose".to_string(),
            options: vec![
                DecisionOption {
                    id: "0".to_string(),
                    label: "a".to_string(),
                    description: None,
                },
                DecisionOption {
                    id: "1".to_string(),
                    label: "b".to_string(),
                    description: None,
                },
            ],
            kind: DecisionKind::Choice,
            automate_threshold: 0.75,
        };
        let res = backend.decide(&req).expect("decide");
        assert_eq!(res.action, DecisionAction::Escalate);
        assert!(res.best_confidence < 0.75);
    }

    #[test]
    fn runtime_lazy_load_and_drop_lifecycle() {
        let mut runtime = DecisionRuntime::new();
        assert!(!runtime.is_loaded());
        assert!(runtime.loaded_model_id().is_none());

        let err = runtime.decide(&build_code_vs_prose_request("hello", 0.70));
        assert!(matches!(err, Err(DecisionError::NotLoaded)));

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
                },
                ParagraphBlock {
                    id: 1,
                    start_byte: 31,
                    end_byte: text.len(),
                    kind: ParagraphKind::Prose,
                    prose_score: 0.95,
                    manual_override: None,
                    masked_spans: Vec::new(),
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
        };

        let backend = MockDecisionBackend::new(&[
            ("Natural prose", -1.5),
            ("Source code", 2.5),
            ("snuff", -1.0),
            ("enough", 3.5),
            ("enuff", -3.0),
        ]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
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
        };
        let backend =
            MockDecisionBackend::new(&[("colleague", 3.5), ("collage", -1.0), ("colleage", -3.0)]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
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
        };
        let backend = MockDecisionBackend::new(&[("enough", 3.0), ("snuff", -1.0)]);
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
            "Yesterday, my colleage and I tried to accommodate an unexpected client who arrived at our separate downtown office without an appointment."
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
        };
        let backend = MockDecisionBackend::new(&[
            ("gremlincore", 3.5),
            ("gremlin", -0.5),
            ("gremlins", -1.5),
        ]);
        let cfg = SmartRankingConfig {
            enabled: true,
            ..SmartRankingConfig::default()
        };
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            glosses: None,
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
}
