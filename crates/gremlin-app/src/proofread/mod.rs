/*
######################################################
||                                                  ||
||  File:       mod.rs                              ||
||  Abstract:   Proofread Review subsystem facade.  ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Offline-first Proofread Review backend: paragraph-gated segmentation, format-agnostic
//! prose-vs-code grading, Pass 1 lexical/phonetic inspection, Pass 2 LLM chunking, and
//! `.wgb` crash-recovery backup lifecycle.

use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::lexical::{CandidateFeatures, LexicalEngine, LexicalError, MAX_STAGE1_CANDIDATES};

pub mod gate;
pub mod gec_text;
pub mod gec_worker;
pub mod pass2;
pub mod ranker;
pub mod ranker_installer;
pub mod segmenter;
pub mod wgb;

pub use self::gate::evaluate_early_exit;
pub use self::pass2::{
    CancelToken, Pass2AnchoredIssue, build_pass2_user_prompt, filter_pass2_against_locked_pass1,
    pack_chunks, parse_and_anchor_issues,
};
pub use self::ranker::{
    GecBackend, RankerRuntime, SmartRankContext, SmartRankingConfig, apply_smart_ranking,
};
pub use self::ranker_installer::{
    RankerModelStatus, download_ranker_model, ensure_onnx_runtime_installed, list_ranker_models,
    model_dir_for, normalize_ranker_model_id, ranker_models_root, resolve_model_kind,
    validate_onnx_bundle,
};
pub use self::segmenter::{
    BlockOverride, GraderConfig, ParagraphBlock, ParagraphKind, TextSpan, segment_document,
};
pub use self::wgb::{
    BytePatch, MAX_RECENT_DOC_DIRS, OrphanResolution, WgbOrphan, WgbSession, apply_patches_to_file,
    cleanup_wgb_session, parse_wgb_file, poll_orphans_on_startup, resolve_orphan, sha256_hex,
    stage_wgb_backup,
};

/// Origin tier that produced or ranked a [`ProofreadIssue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueOrigin {
    /// Deterministic Tier 1+ (`harper-core` + `lexicon.fst` + `phonetic.fst`).
    Tier1,
    /// Tier 1+ issue reranked by a Tier 1.5 ONNX ranker model.
    SmartRanked,
    /// User-triggered Pass 2 local LLM issue.
    Pass2Llm,
}

/// Stage 4 3-tier authorization level governing auto-apply vs manual suggestion vs suppression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthorizationTier {
    /// High-confidence fix eligible for one-click / Magic Fix auto-application.
    AutoCorrect,
    /// Moderate-confidence suggestion shown for manual confirmation.
    #[default]
    Suggest,
    /// Low-confidence or "Keep Original" winner — suppressed to protect clean prose.
    Retain,
}

/// Single document-level proofreading issue anchored by exact UTF-8 byte offsets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofreadIssue {
    /// Unique stable issue index within the current report.
    pub id: usize,
    /// Parent [`ParagraphBlock::id`].
    pub block_id: usize,
    /// Inclusive UTF-8 start byte offset in the source document.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte offset in the source document.
    pub end_byte: usize,
    /// Verbatim original text slice.
    pub original: String,
    /// Top-ranked replacement suggestion.
    pub suggestion: String,
    /// Ordered candidate chips (up to [`MAX_STAGE1_CANDIDATES`]; UI renders top 4).
    pub alternatives: Vec<String>,
    /// Issue category (`spelling`, `grammar`, `style`, `punctuation`, `capitalization`).
    pub category: String,
    /// Human-readable explanation.
    pub message: String,
    /// Engine tier that produced or ranked this issue.
    pub origin: IssueOrigin,
    /// Optional Tier 1.5 ranker summary (e.g., `Picked "X" over "Y" (87%)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_note: Option<String>,
    /// `true` when Stage 2 Early-Exit Margin Gate resolved this issue without Tier 1.5.
    #[serde(default)]
    pub fast_resolved: bool,
    /// Stage 4 authorization level (`auto_correct`, `suggest`, or `retain`).
    #[serde(default)]
    pub auth_tier: AuthorizationTier,
    /// Stage 1 candidate scoring features for Tier 1.5 log-space fusion and diagnostics.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidate_features: Vec<CandidateFeatures>,
}

/// Deterministic Pass 1 proofreading report returned to the Proofread Review UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofreadReport {
    /// Segmented and classified paragraph blocks.
    pub blocks: Vec<ParagraphBlock>,
    /// Document-wide issues with exact UTF-8 byte offsets.
    pub issues: Vec<ProofreadIssue>,
    /// Elapsed wall-clock time in milliseconds.
    pub elapsed_ms: u64,
    /// Total word count across all non-`Code` blocks.
    pub prose_word_count: usize,
    /// Number of paragraph blocks skipped as code/non-prose during Stage 1.
    #[serde(default)]
    pub skipped_block_count: usize,
}

/// Runtime state for the active Proofread Review session (managed in `AppState` in Phase 3).
#[derive(Default)]
pub struct ProofreadSessionState {
    /// Active `.wgb` session handle when editing a file on disk.
    pub active_wgb: Option<WgbSession>,
    /// Cooperative cancellation token for any in-flight Pass 2 LLM run.
    pub pass2_cancel: Option<CancelToken>,
    /// Lazy-loaded Tier 1.5 ONNX ranker runtime (`0 B` retained when closed or disabled).
    pub ranker_runtime: RankerRuntime,
}

fn char_to_byte_offset(slice: &str, char_idx: usize) -> usize {
    slice
        .char_indices()
        .nth(char_idx)
        .map_or(slice.len(), |(byte_idx, _)| byte_idx)
}

fn overlaps_any(start: usize, end: usize, spans: &[TextSpan]) -> bool {
    spans
        .iter()
        .any(|span| start < span.end_byte && end > span.start_byte)
}

/// Trim leading/trailing whitespace from `slice[start..end]` and push its byte span when non-empty.
pub(crate) fn push_trimmed_span(
    slice: &str,
    start: usize,
    end: usize,
    out: &mut Vec<(usize, usize)>,
) {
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

/// Execute Stage 2 (paragraph segmentation + prose-vs-code grading) and Stage 3 (Pass 1
/// orthographic + phonetic + Harper inspection) across `text`.
///
/// # Returns
///
/// A [`ProofreadReport`] containing every classified [`ParagraphBlock`] and every verified
/// [`ProofreadIssue`] anchored by exact UTF-8 byte offsets.
///
/// # Errors
///
/// Propagates [`LexicalError`] if the underlying lexical engine fails.
pub fn run_pass1<S: std::hash::BuildHasher>(
    text: &str,
    engine: &LexicalEngine,
    cfg: GraderConfig,
    overrides: &HashMap<usize, BlockOverride, S>,
) -> Result<ProofreadReport, LexicalError> {
    let t0 = Instant::now();
    let blocks = segment_document(text, &|w| engine.contains_known_word(w), cfg, overrides);

    let mut issues = Vec::new();
    let mut prose_word_count = 0usize;
    let mut skipped_block_count = 0usize;

    for block in &blocks {
        if block.kind == ParagraphKind::Code {
            skipped_block_count += 1;
            continue;
        }
        let slice = &text[block.start_byte..block.end_byte];
        prose_word_count += slice.split_whitespace().count();

        let lex_report = engine.inspect_prose_block(slice)?;
        for lex_issue in lex_report.issues {
            let local_start = char_to_byte_offset(slice, lex_issue.start);
            let local_end = char_to_byte_offset(slice, lex_issue.end);
            if local_start >= local_end || overlaps_any(local_start, local_end, &block.masked_spans)
            {
                continue;
            }
            let mut alternatives = lex_issue.alternatives;
            alternatives.truncate(MAX_STAGE1_CANDIDATES);
            let original = slice[local_start..local_end].to_string();
            let gate = evaluate_early_exit(
                &original,
                &lex_issue.kind,
                lex_issue.is_oov,
                &lex_issue.candidate_features,
            );
            issues.push(ProofreadIssue {
                id: issues.len(),
                block_id: block.id,
                start_byte: block.start_byte + local_start,
                end_byte: block.start_byte + local_end,
                original,
                suggestion: lex_issue.suggestion,
                alternatives,
                category: lex_issue.kind,
                message: lex_issue.message,
                origin: IssueOrigin::Tier1,
                rank_note: None,
                fast_resolved: gate.fast_exit,
                auth_tier: if gate.fast_exit {
                    AuthorizationTier::AutoCorrect
                } else {
                    AuthorizationTier::Suggest
                },
                candidate_features: lex_issue.candidate_features,
            });
        }
    }

    Ok(ProofreadReport {
        blocks,
        issues,
        elapsed_ms: t0.elapsed().as_millis() as u64,
        prose_word_count,
        skipped_block_count,
    })
}
