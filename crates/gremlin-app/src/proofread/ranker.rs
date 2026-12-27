/*
######################################################
||                                                  ||
||  File:       ranker.rs                           ||
||  Abstract:   Ettin-68M GEC Tier 1.5 engine.      ||
||  Date:       12/27/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Tier 1.5 Ettin-68M `GECToR` proofreading backend (`ettin-gec-int8`) backed by the
//! out-of-process `wg-gec-worker` sidecar (`SPEC-WG-GEC-001` / `SPEC-WG-GEC-IMPL-001`).
//!
//! Guarantees `0 B` of ONNX memory retained in the host process when disabled or idle,
//! single-pass paragraph-level edit tagging with `<PROTECTED>` span bijection, and
//! calibrated Stage 4 `AutoCorrect` / `Suggest` / `Retain` authorization.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use gremlin_protocol::gec::{
    GecEditTier, GecWorkerResponse, MAX_EDIT_RATIO, MAX_INPUT_BYTES, MAX_STAGE3_TOKENS,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::config::{default_smart_ranking_config, resolve_onnx_runtime_dll_path};
use crate::proofread::gec_text::{
    AnchoredWord, KnownWordFn, SpellLookupFn, char_edit_ratio, decode_gec_tag,
    mask_protected_spans, normalize_text, tokenize_block_anchored, unmask_protected_spans,
};
use crate::proofread::gec_worker::{GecPredictOptions, GecWorkerSupervisor};
use crate::proofread::pass2::CancelToken;
use crate::proofread::segmenter::{ParagraphBlock, ParagraphKind, TextSpan};
use crate::proofread::{AuthorizationTier, IssueOrigin, ProofreadIssue, ProofreadReport};

/// Recoverable errors returned by the Tier 1.5 Ettin GEC backend.
#[derive(Debug, Error)]
pub enum RankerError {
    /// Required model bundle file does not exist or failed SHA-256 verification.
    #[error("ranker model file missing or corrupt: {0}")]
    ModelMissing(String),
    /// Out-of-process `wg-gec-worker` failed to start, timed out, or crashed.
    #[error("GEC worker error: {0}")]
    Worker(String),
    /// Backend was invoked while no model was loaded.
    #[error("GEC backend is not loaded")]
    NotLoaded,
}

/// Architecture family of a Tier 1.5 ONNX proofreading model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RankerModelKind {
    /// Single-pass `Ettin-68M` Selective-INT8 `GECToR` edit-tagger (`ettin-gec-int8`).
    #[serde(alias = "masked_lm", alias = "custom_masked_lm")]
    EttinGec,
}

const fn default_rank_hotfix() -> bool {
    true
}

const fn default_rank_selection_pills() -> bool {
    true
}

/// User-facing configuration for Tier 1.5 Smart Ranking (`Ettin-68M` GEC).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartRankingConfig {
    /// Master switch; when `false`, `wg-gec-worker` is not spawned (`0 B` RAM).
    pub enabled: bool,
    /// Active model identifier (`"ettin-gec-int8"`).
    pub model_id: String,
    /// Calibrated confidence threshold override for `auto_correct` (nominal `0.85`).
    pub automate_threshold: f32,
    /// Deprecated legacy `DistilBERT` field kept for backward config deserialization.
    #[serde(default)]
    pub rank_code_vs_prose: bool,
    /// Deprecated legacy `DistilBERT` field kept for backward config deserialization.
    #[serde(default = "default_rank_selection_pills")]
    pub rank_selection_pills: bool,
    /// Whether to automatically run Stage 1.5 Ettin GEC on multi-word Hot-Fix clips.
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
    /// Active cascade stage (`"gec_pass"`).
    pub stage: String,
    /// Number of prose blocks completed so far.
    pub completed: usize,
    /// Total prose blocks scheduled for this pass.
    pub total: usize,
    /// Updated block ID.
    pub block_id: Option<usize>,
    /// Newly resolved block classification when applicable.
    pub resolved_kind: Option<ParagraphKind>,
    /// Updated issue ID when an existing issue was refined.
    pub issue_id: Option<usize>,
    /// Newly ordered candidate alternatives when refined.
    pub reranked_alternatives: Option<Vec<String>>,
    /// Calibrated confidence of the winning edit.
    pub confidence: Option<f32>,
}

/// Pluggable Tier 1.5 Ettin GEC inference contract (production sidecar or test mock).
pub trait GecBackend: Send + Sync {
    /// Returns the identifier of the active GEC model.
    fn model_id(&self) -> &str;

    /// Evaluates a single normalized, `<PROTECTED>`-masked paragraph word sequence.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError`] on worker timeout, crash, or IPC failure.
    fn predict(&self, text: &str, words: &[String]) -> Result<GecWorkerResponse, RankerError>;

    /// Returns measured cold-load duration in milliseconds if known.
    fn cold_load_ms(&self) -> Option<f64> {
        None
    }
}

/// Out-of-process `wg-gec-worker` implementation of [`GecBackend`].
pub struct WorkerGecBackend {
    model_id: String,
    model_dir: PathBuf,
    ort_dll: Option<PathBuf>,
    supervisor: Mutex<GecWorkerSupervisor>,
}

impl WorkerGecBackend {
    /// Validates `model_dir` checksums and eagerly spawns `wg-gec-worker`.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError`] if bundle checksums fail or `wg-gec-worker` fails to start.
    pub fn load(model_id: &str, model_dir: &Path) -> Result<Self, RankerError> {
        gremlin_protocol::gec::verify_bundle_checksums(model_dir)
            .map_err(|err| RankerError::ModelMissing(err.to_string()))?;

        let ort_dll = resolve_onnx_runtime_dll_path();
        let mut supervisor = GecWorkerSupervisor::new();
        supervisor
            .ensure_started(model_dir, ort_dll.as_deref())
            .map_err(|err| RankerError::Worker(err.to_string()))?;

        Ok(Self {
            model_id: model_id.to_string(),
            model_dir: model_dir.to_path_buf(),
            ort_dll,
            supervisor: Mutex::new(supervisor),
        })
    }

    /// Terminates the underlying `wg-gec-worker` child process cleanly.
    pub fn shutdown(&self) {
        if let Ok(mut sup) = self.supervisor.lock() {
            sup.unload();
        }
    }
}

impl GecBackend for WorkerGecBackend {
    fn model_id(&self) -> &str {
        &self.model_id
    }

    fn predict(&self, text: &str, words: &[String]) -> Result<GecWorkerResponse, RankerError> {
        let mut sup = self
            .supervisor
            .lock()
            .map_err(|_| RankerError::Worker("GEC supervisor lock poisoned".to_string()))?;
        let opts = GecPredictOptions {
            model_dir: &self.model_dir,
            ort_dll: self.ort_dll.as_deref(),
            words: Some(words.to_vec()),
            max_tokens: Some(MAX_STAGE3_TOKENS),
            timeout: None,
        };
        sup.predict(text, opts)
            .map_err(|err| RankerError::Worker(err.to_string()))
    }

    fn cold_load_ms(&self) -> Option<f64> {
        self.supervisor.lock().ok().and_then(|s| s.cold_load_ms())
    }
}

/// Lazy-load and deterministic-drop runtime manager for the active [`GecBackend`].
///
/// Allocates `0 B` of ONNX runtime memory until [`RankerRuntime::load_from_dir`] is called,
/// and terminates `wg-gec-worker` on [`RankerRuntime::unload`].
#[derive(Default)]
pub struct RankerRuntime {
    backend: Option<WorkerGecBackend>,
}

impl RankerRuntime {
    /// Creates an unloaded runtime retaining `0 B` of worker memory.
    #[must_use]
    pub const fn new() -> Self {
        Self { backend: None }
    }

    /// Returns `true` when the GEC worker backend is currently active.
    #[must_use]
    pub const fn is_loaded(&self) -> bool {
        self.backend.is_some()
    }

    /// Returns the identifier of the currently loaded model, if any.
    #[must_use]
    pub fn loaded_model_id(&self) -> Option<&str> {
        self.backend.as_ref().map(GecBackend::model_id)
    }

    /// Loads `model_id` from `model_dir` if not already loaded, stopping any prior worker first.
    ///
    /// # Errors
    ///
    /// Returns [`RankerError`] if bundle verification or worker startup fails.
    pub fn load_from_dir(
        &mut self,
        model_id: &str,
        _kind: RankerModelKind,
        model_dir: &Path,
    ) -> Result<(), RankerError> {
        if self.loaded_model_id() == Some(model_id) {
            return Ok(());
        }
        self.unload();
        let loaded = WorkerGecBackend::load(model_id, model_dir)?;
        self.backend = Some(loaded);
        Ok(())
    }

    /// Returns a reference to the loaded [`GecBackend`], if any.
    #[must_use]
    pub fn backend(&self) -> Option<&dyn GecBackend> {
        self.backend.as_ref().map(|b| b as &dyn GecBackend)
    }

    /// Terminates `wg-gec-worker` and drops the backend handle (`0 B` retained).
    pub fn unload(&mut self) {
        if let Some(backend) = self.backend.take() {
            backend.shutdown();
        }
    }
}

/// Optional deterministic lexical hooks supplied to [`apply_smart_ranking`] for `$SPELL`
/// delegation and `$INFLECT_*` lexicon validation.
pub struct SmartRankContext<'a> {
    /// Active Smart Ranking configuration.
    pub config: &'a SmartRankingConfig,
    /// Cooperative cancellation token.
    pub cancel: &'a CancelToken,
    /// Stage 2 FST/phonetic spelling candidate lookup for `$SPELL` tags.
    pub spell_candidates: Option<SpellLookupFn<'a>>,
    /// Lexicon membership check for `$INFLECT_*` morphology disambiguation.
    pub is_known_word: Option<KnownWordFn<'a>>,
}

/// Executes Stage 3 Ettin-68M GEC tagging and Stage 4 guardrailed merge over every
/// non-`Code` block in `report`.
///
/// Honors the unmodified passthrough invariant: any block that exceeds `4096 B`,
/// overflows `128` protected spans, fails placeholder bijection, violates `R_edit <= 0.25`,
/// or encounters a worker timeout/error leaves its deterministic Tier 1 issues intact.
///
/// # Returns
///
/// Number of issues created or refined by Ettin-68M GEC.
///
/// # Errors
///
/// Never returns hard errors on per-block inference faults (passthrough invariant);
/// returns `Ok(0)` immediately if disabled or cancelled.
pub fn apply_smart_ranking<F>(
    text: &str,
    report: &mut ProofreadReport,
    backend: &dyn GecBackend,
    ctx: &SmartRankContext<'_>,
    mut on_update: F,
) -> Result<usize, RankerError>
where
    F: FnMut(SmartRankUpdate),
{
    if !ctx.config.enabled || ctx.cancel.is_cancelled() {
        return Ok(0);
    }

    let prose_indices: Vec<usize> = report
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, b)| b.kind != ParagraphKind::Code)
        .map(|(idx, _)| idx)
        .collect();

    let total = prose_indices.len();
    let mut applied = 0usize;

    for (step, &block_idx) in prose_indices.iter().enumerate() {
        if ctx.cancel.is_cancelled() {
            break;
        }
        let block = &report.blocks[block_idx];
        let Some(slice) = text.get(block.start_byte..block.end_byte) else {
            continue;
        };
        if slice.trim().is_empty() || slice.len() > MAX_INPUT_BYTES {
            continue;
        }

        let block_id = block.id;
        applied += process_prose_block(slice, block, &mut report.issues, backend, ctx);

        on_update(SmartRankUpdate {
            stage: "gec_pass".to_string(),
            completed: step + 1,
            total,
            block_id: Some(block_id),
            resolved_kind: None,
            issue_id: None,
            reranked_alternatives: None,
            confidence: None,
        });
    }

    report
        .issues
        .sort_by_key(|issue| (issue.start_byte, issue.end_byte));
    for (idx, issue) in report.issues.iter_mut().enumerate() {
        issue.id = idx;
    }
    report.confusable_probes_truncated = false;
    Ok(applied)
}

struct StagedEdit {
    local_start: usize,
    local_end: usize,
    original: String,
    suggestion: String,
    category: &'static str,
    message: String,
    auth_tier: AuthorizationTier,
    p_edit: f32,
    tag: String,
}

const MAX_CHUNK_WORDS: usize = 64;

fn process_prose_block(
    slice: &str,
    block: &ParagraphBlock,
    issues: &mut Vec<ProofreadIssue>,
    backend: &dyn GecBackend,
    ctx: &SmartRankContext<'_>,
) -> usize {
    let mut total_applied = 0usize;
    for (chunk_start, chunk_end) in split_sentence_spans(slice) {
        let Some(chunk_slice) = slice.get(chunk_start..chunk_end) else {
            continue;
        };
        total_applied +=
            process_sentence_chunk((chunk_slice, chunk_start), block, issues, backend, ctx);
    }
    total_applied
}

fn process_sentence_chunk(
    chunk: (&str, usize),
    block: &ParagraphBlock,
    issues: &mut Vec<ProofreadIssue>,
    backend: &dyn GecBackend,
    ctx: &SmartRankContext<'_>,
) -> usize {
    let (chunk_slice, chunk_start) = chunk;
    let chunk_end = chunk_start + chunk_slice.len();
    let block_id = block.id;
    let normalized = normalize_text(chunk_slice);
    let Ok(masked_check) = mask_protected_spans(&normalized) else {
        return 0;
    };
    if unmask_protected_spans(&masked_check.masked_text, &masked_check.spans).is_err() {
        tracing::warn!(
            block_id,
            "Stage 1 protected-span bijection check failed; passthrough"
        );
        return 0;
    }
    let Ok((anchored_words, _spans)) = tokenize_block_anchored(chunk_slice) else {
        return 0;
    };
    if anchored_words.is_empty() {
        return 0;
    }

    let word_strings: Vec<String> = anchored_words.iter().map(|w| w.text.clone()).collect();
    let resp = match backend.predict(&masked_check.masked_text, &word_strings) {
        Ok(resp) => resp,
        Err(err) => {
            tracing::warn!(block_id, error = %err, "Ettin GEC worker fault; passthrough");
            return 0;
        }
    };
    if let Some(err_code) = resp.error {
        tracing::warn!(block_id, error_code = %err_code, "Ettin GEC returned error; passthrough");
        return 0;
    }

    let chunk_masked_spans: Vec<TextSpan> = block
        .masked_spans
        .iter()
        .filter_map(|span| {
            if span.end_byte <= chunk_start || span.start_byte >= chunk_end {
                return None;
            }
            Some(TextSpan {
                start_byte: span.start_byte.saturating_sub(chunk_start),
                end_byte: span.end_byte.min(chunk_end) - chunk_start,
            })
        })
        .collect();

    let mut staged = stage_block_edits(
        chunk_slice,
        &anchored_words,
        &chunk_masked_spans,
        &resp.edits,
        ctx,
    );
    if !passes_auto_edit_ratio(chunk_slice, &staged) {
        for edit in &mut staged {
            if edit.auth_tier == AuthorizationTier::AutoCorrect {
                edit.auth_tier = AuthorizationTier::Suggest;
            }
        }
    }
    for edit in &mut staged {
        edit.local_start += chunk_start;
        edit.local_end += chunk_start;
    }
    let abs_range = (block.start_byte + chunk_start, block.start_byte + chunk_end);
    suppress_uncorroborated_tier1_grammar(block_id, abs_range, block.start_byte, &staged, issues);
    if staged.is_empty() {
        return 0;
    }
    merge_staged_edits(block_id, block.start_byte, staged, issues)
}

/// Splits a prose paragraph into sentence-aligned byte spans capped at `MAX_CHUNK_WORDS`
/// so every chunk fits well within `MAX_STAGE3_TOKENS` (128 BPE tokens) and matches
/// `Ettin-68M`'s single-sentence training distribution.
fn split_sentence_spans(slice: &str) -> Vec<(usize, usize)> {
    let mut raw_spans: Vec<(usize, usize)> = Vec::new();
    let bytes = slice.as_bytes();
    let mut seg_start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if matches!(b, b'.' | b'!' | b'?') {
            let mut end = i + 1;
            while end < bytes.len() && matches!(bytes[end], b'"' | b'\'' | b')' | b']') {
                end += 1;
            }
            let next_is_ws_or_eof =
                end == bytes.len() || slice[end..].starts_with(char::is_whitespace);
            let is_decimal = b == b'.'
                && i > 0
                && bytes[i - 1].is_ascii_digit()
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
            let is_abbrev = b == b'.' && ends_with_abbreviation(&slice[seg_start..=i]);
            if next_is_ws_or_eof && !is_decimal && !is_abbrev {
                push_trimmed_span(slice, seg_start, end, &mut raw_spans);
                seg_start = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    if seg_start < slice.len() {
        push_trimmed_span(slice, seg_start, slice.len(), &mut raw_spans);
    }

    let mut out = Vec::with_capacity(raw_spans.len());
    for (s, e) in raw_spans {
        split_span_by_word_cap(slice, (s, e), MAX_CHUNK_WORDS, &mut out);
    }
    out
}

fn ends_with_abbreviation(prefix: &str) -> bool {
    const ABBREVS: &[&str] = &[
        "mr.", "mrs.", "ms.", "dr.", "prof.", "sr.", "jr.", "st.", "vs.", "etc.", "e.g.", "i.e.",
        "fig.", "no.", "inc.", "ltd.",
    ];
    let last_word = prefix
        .split_whitespace()
        .next_back()
        .unwrap_or("")
        .trim_start_matches(['(', '[', '"', '\''])
        .to_ascii_lowercase();
    ABBREVS.contains(&last_word.as_str())
}

fn push_trimmed_span(slice: &str, start: usize, end: usize, out: &mut Vec<(usize, usize)>) {
    let Some(sub) = slice.get(start..end) else {
        return;
    };
    let lead = sub.len() - sub.trim_start().len();
    let trimmed = sub.trim();
    if !trimmed.is_empty() {
        let s = start + lead;
        out.push((s, s + trimmed.len()));
    }
}

fn split_span_by_word_cap(
    slice: &str,
    range: (usize, usize),
    max_words: usize,
    out: &mut Vec<(usize, usize)>,
) {
    let (start, end) = range;
    let Some(sub) = slice.get(start..end) else {
        return;
    };
    let mut word_count = 0usize;
    let mut cur_start = start;
    let mut in_word = false;
    for (rel, ch) in sub.char_indices() {
        if !ch.is_whitespace() {
            if !in_word {
                in_word = true;
                word_count += 1;
            }
            continue;
        }
        if !in_word {
            continue;
        }
        in_word = false;
        if word_count >= max_words {
            push_trimmed_span(slice, cur_start, start + rel, out);
            cur_start = start + rel;
            word_count = 0;
        }
    }
    if cur_start < end {
        push_trimmed_span(slice, cur_start, end, out);
    }
}

/// Drops low-confidence Tier 1 heuristic grammar/style lints inside `abs_range`
/// when Ettin-68M GEC succeeded on that chunk and voted `$KEEP` across their span.
/// Preserves deterministic spelling/typo/boundary, punctuation, capitalization,
/// fast-resolved hits, and any lint corroborated by Ettin-68M GEC.
fn suppress_uncorroborated_tier1_grammar(
    block_id: usize,
    abs_range: (usize, usize),
    block_start: usize,
    staged: &[StagedEdit],
    issues: &mut Vec<ProofreadIssue>,
) {
    let (chunk_abs_start, chunk_abs_end) = abs_range;
    issues.retain(|iss| {
        if iss.block_id != block_id || iss.origin != IssueOrigin::Tier1 || iss.fast_resolved {
            return true;
        }
        if iss.end_byte <= chunk_abs_start || iss.start_byte >= chunk_abs_end {
            return true;
        }
        let is_heuristic_grammar_or_style = matches!(
            iss.category.as_str(),
            "grammar"
                | "style"
                | "wordchoice"
                | "redundancy"
                | "enhancement"
                | "readability"
                | "miscellaneous"
                | "usage"
                | "agreement"
        );
        if !is_heuristic_grammar_or_style {
            return true;
        }
        staged.iter().any(|edit| {
            let abs_start = block_start + edit.local_start;
            let abs_end = block_start + edit.local_end;
            iss.start_byte < abs_end && iss.end_byte > abs_start
        })
    });
}

fn stage_block_edits(
    slice: &str,
    anchored_words: &[AnchoredWord],
    masked_spans: &[TextSpan],
    proposals: &[gremlin_protocol::gec::GecEditProposal],
    ctx: &SmartRankContext<'_>,
) -> Vec<StagedEdit> {
    let tau_auto = ctx.config.automate_threshold.clamp(0.50, 0.99);
    let mut staged = Vec::new();
    for prop in proposals {
        let Some((local_start, local_end, orig_word)) =
            resolve_proposal_span(anchored_words, masked_spans, prop.word_idx)
        else {
            continue;
        };
        let Some(decoded) = decode_gec_tag(
            orig_word,
            &prop.tag,
            prop.word_idx,
            ctx.spell_candidates,
            ctx.is_known_word,
        ) else {
            continue;
        };
        let (adj_start, adj_end) = if decoded.is_delete {
            expand_delete_span(slice, local_start, local_end)
        } else {
            (local_start, local_end)
        };
        let Some(orig_slice) = slice.get(adj_start..adj_end) else {
            continue;
        };
        if orig_slice == decoded.replacement {
            continue;
        }
        let auth_tier = if prop.tier == GecEditTier::AutoCorrect && prop.p_edit >= tau_auto {
            AuthorizationTier::AutoCorrect
        } else {
            AuthorizationTier::Suggest
        };
        staged.push(StagedEdit {
            local_start: adj_start,
            local_end: adj_end,
            original: orig_slice.to_string(),
            suggestion: decoded.replacement,
            category: decoded.category,
            message: decoded.message,
            auth_tier,
            p_edit: prop.p_edit,
            tag: prop.tag.clone(),
        });
    }
    staged
}

fn resolve_proposal_span<'a>(
    anchored_words: &'a [AnchoredWord],
    masked_spans: &[TextSpan],
    word_idx: i32,
) -> Option<(usize, usize, &'a str)> {
    if word_idx == -1 {
        let first = anchored_words.first()?;
        return Some((first.start_byte, first.start_byte, "$START"));
    }
    let idx = usize::try_from(word_idx).ok()?;
    let aw = anchored_words.get(idx)?;
    if aw.is_protected || overlaps_any(aw.start_byte, aw.end_byte, masked_spans) {
        return None;
    }
    Some((aw.start_byte, aw.end_byte, aw.text.as_str()))
}

fn merge_staged_edits(
    block_id: usize,
    block_start: usize,
    staged: Vec<StagedEdit>,
    issues: &mut Vec<ProofreadIssue>,
) -> usize {
    let mut applied = 0usize;
    for edit in staged {
        let abs_start = block_start + edit.local_start;
        let abs_end = block_start + edit.local_end;
        let pct = (edit.p_edit * 100.0).round() as u32;
        let note = format!("Ettin GEC {} ({pct}%)", edit.tag);

        if let Some(existing) = issues
            .iter_mut()
            .find(|i| i.start_byte == abs_start && i.end_byte == abs_end)
        {
            existing.origin = IssueOrigin::SmartRanked;
            existing.auth_tier = edit.auth_tier;
            existing.rank_note = Some(note);
            if existing.suggestion != edit.suggestion && !edit.suggestion.is_empty() {
                existing.suggestion.clone_from(&edit.suggestion);
                existing.alternatives.retain(|a| a != &edit.suggestion);
                existing.alternatives.insert(0, edit.suggestion);
            }
            applied += 1;
            continue;
        }
        if issues
            .iter()
            .any(|i| abs_start < i.end_byte && abs_end > i.start_byte)
        {
            continue;
        }
        let alternatives = vec![edit.suggestion.clone()];
        issues.push(ProofreadIssue {
            id: issues.len(),
            block_id,
            start_byte: abs_start,
            end_byte: abs_end,
            original: edit.original,
            suggestion: edit.suggestion,
            alternatives,
            category: edit.category.to_string(),
            message: edit.message,
            origin: IssueOrigin::SmartRanked,
            rank_note: Some(note),
            fast_resolved: false,
            auth_tier: edit.auth_tier,
            candidate_features: Vec::new(),
        });
        applied += 1;
    }
    applied
}

fn passes_auto_edit_ratio(slice: &str, edits: &[StagedEdit]) -> bool {
    let mut auto_patches: Vec<(usize, usize, &str)> = edits
        .iter()
        .filter(|e| e.auth_tier == AuthorizationTier::AutoCorrect)
        .map(|e| (e.local_start, e.local_end, e.suggestion.as_str()))
        .collect();
    if auto_patches.is_empty() {
        return true;
    }
    auto_patches.sort_by_key(|p| (p.0, p.1));

    let mut proposed = String::with_capacity(slice.len());
    let mut cursor = 0usize;
    for (start, end, repl) in auto_patches {
        let Some(prefix) = slice.get(cursor..start) else {
            return false;
        };
        if end > slice.len() {
            return false;
        }
        proposed.push_str(prefix);
        proposed.push_str(repl);
        cursor = end;
    }
    let Some(tail) = slice.get(cursor..) else {
        return false;
    };
    proposed.push_str(tail);
    char_edit_ratio(slice, &proposed) <= MAX_EDIT_RATIO
}

fn expand_delete_span(slice: &str, start: usize, end: usize) -> (usize, usize) {
    let bytes = slice.as_bytes();
    let left_is_boundary = start == 0 || bytes.get(start - 1) == Some(&b' ');
    let right_is_space = bytes.get(end) == Some(&b' ');
    let right_is_punct_or_end = end == slice.len()
        || matches!(
            bytes.get(end),
            Some(b'.' | b',' | b';' | b':' | b'?' | b'!' | b')' | b']')
        );

    if left_is_boundary && right_is_space {
        (start, end + 1)
    } else if start > 0 && bytes.get(start - 1) == Some(&b' ') && right_is_punct_or_end {
        (start - 1, end)
    } else {
        (start, end)
    }
}

fn overlaps_any(start: usize, end: usize, spans: &[TextSpan]) -> bool {
    spans
        .iter()
        .any(|span| start < span.end_byte && end > span.start_byte)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proofread::segmenter::{BlockOverride, GraderConfig, segment_document};
    use gremlin_protocol::gec::GecEditProposal;
    use std::collections::HashMap;

    struct MockGecBackend {
        edits: Vec<GecEditProposal>,
    }

    impl GecBackend for MockGecBackend {
        fn model_id(&self) -> &'static str {
            "ettin-gec-int8-mock"
        }

        fn predict(
            &self,
            _text: &str,
            _words: &[String],
        ) -> Result<GecWorkerResponse, RankerError> {
            Ok(GecWorkerResponse {
                id: 1,
                elapsed_ms: 4.2,
                edits: self.edits.clone(),
                error: None,
            })
        }
    }

    fn test_config() -> SmartRankingConfig {
        SmartRankingConfig {
            enabled: true,
            model_id: "ettin-gec-int8".to_string(),
            automate_threshold: 0.85,
            rank_code_vs_prose: false,
            rank_selection_pills: true,
            rank_hotfix: true,
        }
    }

    #[test]
    fn runtime_starts_unloaded_with_zero_memory() {
        let mut rt = RankerRuntime::new();
        assert!(!rt.is_loaded());
        assert_eq!(rt.loaded_model_id(), None);
        rt.unload();
        assert!(!rt.is_loaded());
    }

    #[test]
    fn apply_smart_ranking_merges_gec_edits_and_preserves_protected_spans() {
        let text = "She go to `cargo_test` yesterday.";
        let blocks = segment_document(
            text,
            &|_| true,
            GraderConfig::default(),
            &HashMap::<usize, BlockOverride>::new(),
        );
        let mut report = ProofreadReport {
            blocks,
            issues: Vec::new(),
            elapsed_ms: 0,
            prose_word_count: 5,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };

        let backend = MockGecBackend {
            edits: vec![
                GecEditProposal {
                    word_idx: 1,
                    word: "go".to_string(),
                    tag: "$INFLECT_VBD".to_string(),
                    p_edit: 0.92,
                    tier: GecEditTier::AutoCorrect,
                },
                // Attempt to edit protected backtick span -> must be ignored!
                GecEditProposal {
                    word_idx: 3,
                    word: "<PROTECTED>".to_string(),
                    tag: "$DELETE".to_string(),
                    p_edit: 0.99,
                    tier: GecEditTier::AutoCorrect,
                },
            ],
        };
        let cfg = test_config();
        let cancel = CancelToken::new();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            spell_candidates: None,
            is_known_word: None,
        };
        let mut updates = Vec::new();
        let applied = apply_smart_ranking(text, &mut report, &backend, &ctx, |u| updates.push(u))
            .expect("apply smart ranking");

        assert_eq!(applied, 1);
        assert_eq!(updates.len(), 1);
        assert_eq!(report.issues.len(), 1);
        let issue = &report.issues[0];
        assert_eq!(issue.original, "go");
        assert_eq!(issue.suggestion, "went");
        assert_eq!(issue.origin, IssueOrigin::SmartRanked);
        assert_eq!(issue.auth_tier, AuthorizationTier::AutoCorrect);
    }

    #[test]
    fn apply_smart_ranking_honors_cancel_token() {
        let text = "She go to school.";
        let blocks = segment_document(
            text,
            &|_| true,
            GraderConfig::default(),
            &HashMap::<usize, BlockOverride>::new(),
        );
        let mut report = ProofreadReport {
            blocks,
            issues: Vec::new(),
            elapsed_ms: 0,
            prose_word_count: 4,
            skipped_block_count: 0,
            confusable_probes_truncated: false,
        };
        let backend = MockGecBackend {
            edits: vec![GecEditProposal {
                word_idx: 1,
                word: "go".to_string(),
                tag: "$INFLECT_VBD".to_string(),
                p_edit: 0.95,
                tier: GecEditTier::AutoCorrect,
            }],
        };
        let cfg = test_config();
        let cancel = CancelToken::new();
        cancel.cancel();
        let ctx = SmartRankContext {
            config: &cfg,
            cancel: &cancel,
            spell_candidates: None,
            is_known_word: None,
        };
        let applied =
            apply_smart_ranking(text, &mut report, &backend, &ctx, |_| {}).expect("cancelled");
        assert_eq!(applied, 0);
        assert_eq!(report.issues.len(), 0);
    }

    #[test]
    fn expand_delete_span_preserves_word_separation_on_split_contraction() {
        let s = "Huntington 's disease";
        // Deleting "'" (11..12) and "s" (12..13) must not eat both flanking spaces.
        assert_eq!(expand_delete_span(s, 11, 12), (11, 12));
        assert_eq!(expand_delete_span(s, 12, 13), (12, 13));
        // Deleting a standalone word eats exactly one flanking space.
        let s2 = "in the box";
        assert_eq!(expand_delete_span(s2, 3, 6), (3, 7));
        // Deleting a word before punctuation eats the leading space.
        let s3 = "diagnosed out.";
        assert_eq!(expand_delete_span(s3, 10, 13), (9, 13));
    }

    #[test]
    fn suppress_uncorroborated_tier1_grammar_keeps_spelling_and_corroborated_hits() {
        let mut issues = vec![
            ProofreadIssue {
                id: 0,
                block_id: 0,
                start_byte: 0,
                end_byte: 4,
                original: "wierd".to_string(),
                suggestion: "weird".to_string(),
                alternatives: vec!["weird".to_string()],
                category: "spelling".to_string(),
                message: "typo".to_string(),
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: false,
                auth_tier: AuthorizationTier::Suggest,
                candidate_features: Vec::new(),
            },
            ProofreadIssue {
                id: 1,
                block_id: 0,
                start_byte: 10,
                end_byte: 14,
                original: "that".to_string(),
                suggestion: "which".to_string(),
                alternatives: vec!["which".to_string()],
                category: "style".to_string(),
                message: "style nit".to_string(),
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: false,
                auth_tier: AuthorizationTier::Suggest,
                candidate_features: Vec::new(),
            },
        ];
        suppress_uncorroborated_tier1_grammar(0, (0, 100), 0, &[], &mut issues);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].category, "spelling");
    }

    #[test]
    fn split_sentence_spans_handles_abbrevs_decimals_and_long_paragraphs() {
        let para = "Dr. Smith tested kernel 6.8 today. Their going to ship it! Will it work?";
        let spans = split_sentence_spans(para);
        assert_eq!(spans.len(), 3);
        assert_eq!(
            &para[spans[0].0..spans[0].1],
            "Dr. Smith tested kernel 6.8 today."
        );
        assert_eq!(&para[spans[1].0..spans[1].1], "Their going to ship it!");
        assert_eq!(&para[spans[2].0..spans[2].1], "Will it work?");
    }
}
