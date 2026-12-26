/*
######################################################
||                                                  ||
||  File:       pass2.rs                            ||
||  Abstract:   Paragraph chunker & LLM anchoring.  ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Paragraph-gated chunk packer, strict JSON issue anchor resolver, Pass 1/Pass 2 span
//! deduplicator, and cooperative cancellation token for user-triggered LLM Deep Pass.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::proofread::segmenter::{ParagraphBlock, ParagraphKind};

/// Default maximum prose characters packed into a single Pass 2 LLM chunk.
pub const CHUNK_MAX_CHARS: usize = 1200;

/// Trailing context characters copied from the preceding prose block for coherence.
pub const CHUNK_CONTEXT_CHARS: usize = 120;

/// Maximum single-paragraph length before falling back to sentence-boundary splitting.
pub const PARA_HARD_CHARS: usize = 2400;

/// Errors returned while parsing or executing Pass 2 LLM chunks.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Pass2Error {
    /// Pass 2 execution was cancelled by the user or by closing the dialog.
    #[expect(
        dead_code,
        reason = "Error variant for callers preferring Result-based Pass 2 cancellation"
    )]
    #[error("Deep Pass was cancelled")]
    Cancelled,
    /// LLM returned non-JSON or schema-incompatible output.
    #[error("Malformed Pass 2 JSON payload: {0}")]
    MalformedJson(String),
}

/// Cooperative cancellation token shared between IPC cancel handlers and the Pass 2 worker.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    /// Create a fresh, uncancelled token.
    #[must_use]
    pub fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Signal cancellation to any worker polling this token.
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
    }

    /// Check whether cancellation has been requested.
    ///
    /// # Returns
    ///
    /// `true` if [`CancelToken::cancel`] has been called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

/// A single paragraph-gated chunk dispatched to the Pass 2 LLM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass2Chunk {
    /// Zero-based sequential chunk index.
    pub index: usize,
    /// Inclusive UTF-8 start byte offset of `body` in the source document.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte offset of `body` in the source document.
    pub end_byte: usize,
    /// Read-only trailing context from the preceding prose chunk (`<= 120` chars).
    pub context_prefix: String,
    /// Exact prose slice to proofread.
    pub body: String,
}

/// Raw JSON issue emitted by the Pass 2 LLM before exact-substring anchoring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass2RawIssue {
    /// Exact verbatim substring from the chunk body.
    pub original: String,
    /// Proposed replacement text.
    pub suggestion: String,
    /// Issue category (`grammar`, `style`, `punctuation`, `spelling`).
    #[serde(default = "default_category")]
    pub category: String,
    /// Brief explanation shown in the Triage Deck.
    #[serde(default)]
    pub message: String,
}

fn default_category() -> String {
    "style".to_string()
}

/// Verified Pass 2 issue anchored to exact document UTF-8 byte offsets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass2AnchoredIssue {
    /// Inclusive UTF-8 start byte offset in the source document.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte offset in the source document.
    pub end_byte: usize,
    /// Exact original substring verified against the chunk body.
    pub original: String,
    /// Proposed replacement text.
    pub suggestion: String,
    /// Issue category.
    pub category: String,
    /// Brief explanation.
    pub message: String,
}

fn trailing_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    let skip = total - max_chars;
    text.chars().skip(skip).collect()
}

fn split_oversized_paragraph(
    text: &str,
    start_byte: usize,
    end_byte: usize,
) -> Vec<(usize, usize)> {
    let slice = &text[start_byte..end_byte];
    if slice.chars().count() <= PARA_HARD_CHARS {
        return vec![(start_byte, end_byte)];
    }

    let mut pieces = Vec::new();
    let mut cur_start = start_byte;
    while cur_start < end_byte {
        let rem = &text[cur_start..end_byte];
        if rem.chars().count() <= CHUNK_MAX_CHARS {
            pieces.push((cur_start, end_byte));
            break;
        }
        let cut_rel = find_sentence_or_word_cut(rem, CHUNK_MAX_CHARS);
        let cut_abs = cur_start + cut_rel;
        if cut_abs <= cur_start {
            pieces.push((cur_start, end_byte));
            break;
        }
        pieces.push((cur_start, cut_abs));
        cur_start = cut_abs;
        while cur_start < end_byte && text.as_bytes()[cur_start].is_ascii_whitespace() {
            cur_start += 1;
        }
    }
    pieces
}

fn find_sentence_or_word_cut(slice: &str, target_chars: usize) -> usize {
    let mut limit_byte = slice.len();
    for (count, (byte_idx, _)) in slice.char_indices().enumerate() {
        if count == target_chars {
            limit_byte = byte_idx;
            break;
        }
    }
    let window = &slice[..limit_byte];
    let bytes = window.as_bytes();
    for idx in (1..bytes.len()).rev() {
        if matches!(bytes[idx - 1], b'.' | b'!' | b'?') && bytes[idx].is_ascii_whitespace() {
            return idx;
        }
    }
    if let Some(ws) = window.rfind(char::is_whitespace)
        && ws > 0
    {
        return ws;
    }
    limit_byte
}

/// Pack non-`Code` paragraph blocks into bounded [`Pass2Chunk`]s.
///
/// `Code` blocks act as hard chunk boundaries and are never included in Pass 2 chunks.
/// Oversized paragraphs exceeding [`PARA_HARD_CHARS`] split cleanly at sentence boundaries.
///
/// # Returns
///
/// Ordered vector of [`Pass2Chunk`]s ready for sequential LLM execution.
#[must_use]
pub fn pack_chunks(text: &str, blocks: &[ParagraphBlock], max_chars: usize) -> Vec<Pass2Chunk> {
    let limit = max_chars.max(200);
    let mut chunks: Vec<Pass2Chunk> = Vec::new();
    let mut active_span: Option<(usize, usize)> = None;
    let mut prev_prose_tail = String::new();

    let flush_chunk =
        |span: Option<(usize, usize)>, chunks: &mut Vec<Pass2Chunk>, prev_tail: &mut String| {
            let Some((s, e)) = span else {
                return;
            };
            let body = text[s..e].to_string();
            let index = chunks.len();
            chunks.push(Pass2Chunk {
                index,
                start_byte: s,
                end_byte: e,
                context_prefix: prev_tail.clone(),
                body: body.clone(),
            });
            *prev_tail = trailing_chars(&body, CHUNK_CONTEXT_CHARS);
        };

    for block in blocks {
        if block.kind == ParagraphKind::Code {
            flush_chunk(active_span.take(), &mut chunks, &mut prev_prose_tail);
            prev_prose_tail.clear();
            continue;
        }

        let pieces = split_oversized_paragraph(text, block.start_byte, block.end_byte);
        for (p_start, p_end) in pieces {
            if let Some((cur_start, _cur_end)) = active_span
                && text[cur_start..p_end].chars().count() <= limit
            {
                active_span = Some((cur_start, p_end));
                continue;
            }
            flush_chunk(active_span.take(), &mut chunks, &mut prev_prose_tail);
            active_span = Some((p_start, p_end));
        }
    }
    flush_chunk(active_span.take(), &mut chunks, &mut prev_prose_tail);
    chunks
}

/// Build the Pass 2 user prompt for a single chunk, interpolating read-only preceding context
/// when [`Pass2Chunk::context_prefix`] is non-empty.
#[must_use]
pub fn build_pass2_user_prompt(chunk: &Pass2Chunk) -> String {
    let prefix = chunk.context_prefix.trim();
    if prefix.is_empty() {
        format!(
            "Proofread the following excerpt and return JSON issues only:\n\n{}",
            chunk.body
        )
    } else {
        format!(
            "Read-only preceding context (do NOT edit or report issues from this section):\n{prefix}\n\n\
             Proofread ONLY the following excerpt and return JSON issues only:\n\n{}",
            chunk.body
        )
    }
}

#[derive(Deserialize)]
struct Pass2IssuesWrapper {
    issues: Vec<Pass2RawIssue>,
}

fn strip_json_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest)
            .trim_start_matches(['\r', '\n']);
        if let Some(stripped) = body.strip_suffix("```") {
            return stripped.trim();
        }
    }
    trimmed
}

fn extract_outer_json_array(raw: &str) -> Option<&str> {
    let start = raw.find('[')?;
    let end = raw.rfind(']')?;
    (start < end).then_some(&raw[start..=end])
}

fn parse_raw_issue_list(raw_json: &str) -> Result<Vec<Pass2RawIssue>, Pass2Error> {
    let clean = strip_json_fence(raw_json);
    if let Ok(items) = serde_json::from_str::<Vec<Pass2RawIssue>>(clean) {
        return Ok(items);
    }
    if let Ok(wrapped) = serde_json::from_str::<Pass2IssuesWrapper>(clean) {
        return Ok(wrapped.issues);
    }
    if let Some(array_slice) = extract_outer_json_array(clean)
        && let Ok(items) = serde_json::from_str::<Vec<Pass2RawIssue>>(array_slice)
    {
        return Ok(items);
    }
    let err = serde_json::from_str::<Vec<Pass2RawIssue>>(clean)
        .err()
        .map_or_else(
            || "expected JSON array of issues".to_string(),
            |e| e.to_string(),
        );
    Err(Pass2Error::MalformedJson(err))
}

/// Parse LLM JSON output and verify every issue against an exact substring inside `chunk.body`.
///
/// Accepts a raw JSON array, a fenced JSON block, a `{"issues": [...]}` wrapper, or an array
/// surrounded by brief prose. Issues whose `original` does not appear verbatim in `chunk.body`,
/// or whose `suggestion` equals `original`, are discarded rather than guessed.
///
/// # Returns
///
/// Anchored issues with document-global UTF-8 byte offsets.
///
/// # Errors
///
/// Returns [`Pass2Error::MalformedJson`] if `raw_json` does not contain a valid JSON issue array.
pub fn parse_and_anchor_issues(
    raw_json: &str,
    chunk: &Pass2Chunk,
) -> Result<Vec<Pass2AnchoredIssue>, Pass2Error> {
    let parsed = parse_raw_issue_list(raw_json)?;

    let mut anchored = Vec::new();
    let mut search_from = 0usize;
    for raw in parsed {
        if raw.original.is_empty() || raw.original == raw.suggestion {
            continue;
        }
        let rel_pos = chunk.body[search_from..]
            .find(&raw.original)
            .map(|offset| search_from + offset)
            .or_else(|| chunk.body.find(&raw.original));
        let Some(rel_start) = rel_pos else {
            continue;
        };
        let rel_end = rel_start + raw.original.len();
        search_from = rel_end;

        anchored.push(Pass2AnchoredIssue {
            start_byte: chunk.start_byte + rel_start,
            end_byte: chunk.start_byte + rel_end,
            original: raw.original,
            suggestion: raw.suggestion,
            category: raw.category,
            message: raw.message,
        });
    }
    Ok(anchored)
}

/// Remove any Pass 2 issue whose UTF-8 byte span overlaps a locked high-confidence Pass 1 span.
///
/// Pass 1 spans that did **not** exit with `AuthorizationTier::AutoCorrect` (e.g., ambiguous
/// `Suggest` slates like `colleage` -> `college` vs `colleague`) are excluded from
/// `locked_pass1_spans` so Pass 2 can override or refine them.
///
/// # Returns
///
/// Filtered Pass 2 issues sorted ascending by `start_byte`.
#[must_use]
pub fn filter_pass2_against_locked_pass1(
    locked_pass1_spans: &[(usize, usize)],
    mut pass2_issues: Vec<Pass2AnchoredIssue>,
) -> Vec<Pass2AnchoredIssue> {
    pass2_issues.retain(|issue| {
        !locked_pass1_spans
            .iter()
            .any(|&(p_start, p_end)| issue.start_byte < p_end && issue.end_byte > p_start)
    });
    pass2_issues.sort_by_key(|i| (i.start_byte, i.end_byte));
    pass2_issues
}

/// Alias for [`filter_pass2_against_locked_pass1`] retained for direct span-exclusion callers.
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Public span-exclusion alias covered by unit tests"
    )
)]
#[must_use]
pub fn deduplicate_pass2_against_pass1(
    pass1_spans: &[(usize, usize)],
    pass2_issues: Vec<Pass2AnchoredIssue>,
) -> Vec<Pass2AnchoredIssue> {
    filter_pass2_against_locked_pass1(pass1_spans, pass2_issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_block(id: usize, start: usize, end: usize, kind: ParagraphKind) -> ParagraphBlock {
        ParagraphBlock {
            id,
            start_byte: start,
            end_byte: end,
            prose_score: if kind == ParagraphKind::Code {
                0.1
            } else {
                0.9
            },
            kind,
            manual_override: None,
            masked_spans: Vec::new(),
        }
    }

    #[test]
    fn code_blocks_create_hard_chunk_boundaries() {
        let p0 = "First prose paragraph.";
        let p1 = "fn code() { return 1; }";
        let p2 = "Second prose paragraph.";
        let doc = format!("{p0}\n\n{p1}\n\n{p2}");
        let b0_end = p0.len();
        let b1_start = b0_end + 2;
        let b1_end = b1_start + p1.len();
        let b2_start = b1_end + 2;
        let b2_end = doc.len();

        let blocks = vec![
            mk_block(0, 0, b0_end, ParagraphKind::Prose),
            mk_block(1, b1_start, b1_end, ParagraphKind::Code),
            mk_block(2, b2_start, b2_end, ParagraphKind::Prose),
        ];

        let chunks = pack_chunks(&doc, &blocks, CHUNK_MAX_CHARS);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].body, p0);
        assert_eq!(chunks[1].body, p2);
        assert_eq!(chunks[1].context_prefix, "");
    }

    #[test]
    fn anchors_valid_json_and_drops_hallucinated_and_overlapping_spans() {
        let chunk = Pass2Chunk {
            index: 0,
            start_byte: 100,
            end_byte: 138,
            context_prefix: String::new(),
            body: "The cat sat on the mat very quickly.".to_string(),
        };
        let raw = r#"```json
        [
          {"original": "sat on", "suggestion": "rested on", "category": "style", "message": "More vivid verb"},
          {"original": "hallucinated phrase", "suggestion": "x", "category": "style", "message": "Bogus"},
          {"original": "very quickly", "suggestion": "swiftly", "category": "style", "message": "Tighten adverb"}
        ]
        ```"#;

        let anchored = parse_and_anchor_issues(raw, &chunk).expect("parse issues");
        assert_eq!(anchored.len(), 2);
        assert_eq!(anchored[0].start_byte, 108);
        assert_eq!(anchored[0].end_byte, 114);
        assert_eq!(anchored[1].start_byte, 123);
        assert_eq!(anchored[1].end_byte, 135);

        let deduped = deduplicate_pass2_against_pass1(&[(105, 110)], anchored);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].original, "very quickly");
    }

    #[test]
    fn prompt_interpolates_context_prefix_only_when_present() {
        let no_ctx = Pass2Chunk {
            index: 0,
            start_byte: 0,
            end_byte: 11,
            context_prefix: String::new(),
            body: "Hello world".to_string(),
        };
        assert!(!build_pass2_user_prompt(&no_ctx).contains("Read-only preceding context"));

        let with_ctx = Pass2Chunk {
            index: 1,
            start_byte: 12,
            end_byte: 25,
            context_prefix: "Prior sentence.".to_string(),
            body: "Their schedule.".to_string(),
        };
        let prompt = build_pass2_user_prompt(&with_ctx);
        assert!(prompt.contains("Read-only preceding context"));
        assert!(prompt.contains("Prior sentence."));
        assert!(prompt.contains("Their schedule."));
    }

    #[test]
    fn parses_wrapper_and_prose_json_and_errors_on_malformed() {
        let chunk = Pass2Chunk {
            index: 0,
            start_byte: 0,
            end_byte: 20,
            context_prefix: String::new(),
            body: "My colleage arrived.".to_string(),
        };
        let wrapped = r#"{"issues": [{"original": "colleage", "suggestion": "colleague", "category": "spelling", "message": "Fix typo"}]}"#;
        let issues = parse_and_anchor_issues(wrapped, &chunk).expect("parse wrapper");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].suggestion, "colleague");

        let prose = "Here are the edits:\n[{\"original\": \"colleage\", \"suggestion\": \"colleague\"}]\nDone.";
        let issues2 = parse_and_anchor_issues(prose, &chunk).expect("parse prose-wrapped array");
        assert_eq!(issues2.len(), 1);

        let broken = "Sorry, I cannot comply with that request.";
        assert!(matches!(
            parse_and_anchor_issues(broken, &chunk),
            Err(Pass2Error::MalformedJson(_))
        ));
    }

    #[test]
    fn cancel_token_toggles_cleanly() {
        let token = CancelToken::new();
        assert!(!token.is_cancelled());
        token.cancel();
        assert!(token.is_cancelled());
    }
}
