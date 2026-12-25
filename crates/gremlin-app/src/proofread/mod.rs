/*
######################################################
||                                                  ||
||  File:     mod.rs                                ||
||  Abstract: Proofread Review subsystem facade.    ||
||  Date:     12/24/2026                            ||
||  Author:   Humiditron and Gemini                 ||
||                                                  ||
######################################################
*/

//! Offline-first Proofread Review backend: paragraph-gated segmentation, format-agnostic
//! prose-vs-code grading, Pass 1 lexical/phonetic inspection, Pass 2 LLM chunking, and
//! `.wgb` crash-recovery backup lifecycle.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::lexical::{LexicalEngine, LexicalError};

pub mod decision;
pub mod decision_installer;
pub mod pass2;
pub mod segmenter;
pub mod wgb;

#[expect(
    unused_imports,
    reason = "Proofread facade re-exports are consumed by Tauri IPC commands in Phase 3"
)]
pub use self::decision::{
    CrossEncoderAdapter, DecisionAction, DecisionBackend, DecisionError, DecisionKind,
    DecisionModelKind, DecisionOption, DecisionRequest, DecisionResult, DecisionRuntime,
    LateInteractionAdapter, SharedPrefixAdapter, SmartRankContext, SmartRankUpdate,
    SmartRankingConfig, apply_smart_ranking,
};
#[expect(
    unused_imports,
    reason = "Proofread facade re-exports are consumed by Tauri IPC commands in Phase 3"
)]
pub use self::decision_installer::{
    CUSTOM_MODEL_ID, DECISION_MODEL_CATALOG, DecisionDownloadProgress, DecisionInstallError,
    DecisionModelSpec, DecisionModelStatus, decision_models_root, download_decision_model,
    ensure_onnx_runtime_installed, find_catalog_model, import_custom_decision_model,
    list_decision_models, model_dir_for, resolve_model_kind, validate_onnx_bundle,
};
#[expect(
    unused_imports,
    reason = "Proofread facade re-exports are consumed by Tauri IPC commands in Phase 3"
)]
pub use self::pass2::{
    CHUNK_CONTEXT_CHARS, CHUNK_MAX_CHARS, CancelToken, PARA_HARD_CHARS, Pass2AnchoredIssue,
    Pass2Chunk, Pass2Error, Pass2RawIssue, deduplicate_pass2_against_pass1, pack_chunks,
    parse_and_anchor_issues,
};
#[expect(
    unused_imports,
    reason = "Proofread facade re-exports are consumed by Tauri IPC commands in Phase 3"
)]
pub use self::segmenter::{
    BlockOverride, GraderConfig, ParagraphBlock, ParagraphKind, TextSpan, grade_block,
    segment_document, split_paragraphs,
};
#[expect(
    unused_imports,
    reason = "Proofread facade re-exports are consumed by Tauri IPC commands in Phase 3"
)]
pub use self::wgb::{
    BytePatch, MAX_PROOFREAD_FILE_BYTES, MAX_RECENT_DOC_DIRS, OrphanResolution, WgbError, WgbMeta,
    WgbOrphan, WgbSession, WgbSessionGuard, apply_byte_patches, apply_patches_to_file,
    cleanup_wgb_session, parse_wgb_file, poll_orphans_on_startup, resolve_orphan, sha256_hex,
    stage_wgb_backup, wgb_path_for,
};

/// Provenance of the text currently open in the Proofread Review dialog.
#[expect(
    dead_code,
    reason = "Typed source enum retained for structured session provenance"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProofreadSource {
    /// Auto-escalated from clipboard (`> 250 chars`).
    Clipboard,
    /// Opened from a local UTF-8 file via drag-and-drop or File Picker.
    File(PathBuf),
    /// Pasted directly into the dialog (`Ctrl+V` / Paste button).
    RawPaste,
    /// Opened from an orphaned `.wgb` crash recovery record.
    CrashRecovery(PathBuf),
}

/// Origin tier that produced or ranked a [`ProofreadIssue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueOrigin {
    /// Deterministic Tier 1+ (`harper-core` + `lexicon.fst` + `phonetic.fst`).
    Tier1,
    /// Tier 1+ issue reranked by a Tier 1.5 ONNX decision model.
    SmartRanked,
    /// User-triggered Pass 2 local LLM issue.
    Pass2Llm,
}

/// Single document-level proofreading issue anchored by exact UTF-8 byte offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Ordered candidate chips (`<= 4`).
    pub alternatives: Vec<String>,
    /// Issue category (`spelling`, `grammar`, `style`, `punctuation`, `capitalization`).
    pub category: String,
    /// Human-readable explanation.
    pub message: String,
    /// Engine tier that produced or ranked this issue.
    pub origin: IssueOrigin,
    /// Optional Tier 1.5 decision ranker summary (e.g., `Picked "X" over "Y" (87%)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank_note: Option<String>,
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
}

/// Runtime state for the active Proofread Review session (managed in `AppState` in Phase 3).
#[derive(Default)]
pub struct ProofreadSessionState {
    /// Active `.wgb` session handle when editing a file on disk.
    pub active_wgb: Option<WgbSession>,
    /// Cooperative cancellation token for any in-flight Pass 2 LLM run.
    pub pass2_cancel: Option<CancelToken>,
    /// Lazy-loaded Tier 1.5 ONNX decision runtime (`0 B` retained when closed or disabled).
    pub decision_runtime: DecisionRuntime,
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
pub fn run_pass1(
    text: &str,
    engine: &LexicalEngine,
    cfg: GraderConfig,
    overrides: &HashMap<usize, BlockOverride>,
) -> Result<ProofreadReport, LexicalError> {
    let t0 = Instant::now();
    let blocks = segment_document(text, &|w| engine.contains_known_word(w), cfg, overrides);

    let mut issues = Vec::new();
    let mut prose_word_count = 0usize;

    for block in &blocks {
        if block.kind == ParagraphKind::Code {
            continue;
        }
        let slice = &text[block.start_byte..block.end_byte];
        prose_word_count += slice.split_whitespace().count();

        let lex_report = engine.inspect(slice)?;
        for lex_issue in lex_report.issues {
            let local_start = char_to_byte_offset(slice, lex_issue.start);
            let local_end = char_to_byte_offset(slice, lex_issue.end);
            if local_start >= local_end || overlaps_any(local_start, local_end, &block.masked_spans)
            {
                continue;
            }
            let mut alternatives = lex_issue.alternatives;
            alternatives.truncate(4);
            issues.push(ProofreadIssue {
                id: issues.len(),
                block_id: block.id,
                start_byte: block.start_byte + local_start,
                end_byte: block.start_byte + local_end,
                original: slice[local_start..local_end].to_string(),
                suggestion: lex_issue.suggestion,
                alternatives,
                category: lex_issue.kind,
                message: lex_issue.message,
                origin: IssueOrigin::Tier1,
                rank_note: None,
            });
        }
    }

    Ok(ProofreadReport {
        blocks,
        issues,
        elapsed_ms: t0.elapsed().as_millis() as u64,
        prose_word_count,
    })
}
