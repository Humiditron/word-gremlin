/*
######################################################
||                                                  ||
||  File:       segmenter.rs                        ||
||  Abstract:   Paragraph splitter & prose grader.  ||
||  Date:       12/24/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Paragraph-gated document segmentation and format-agnostic prose-vs-code confidence grading.
//!
//! Splits text strictly on blank lines (`\r?\n[ \t]*\r?\n+`) or `<br>` tags with exact UTF-8
//! byte offsets, then grades each block into `Prose`, `Mixed`, or `Code` using five
//! deterministic surface features without format-specific fence regexes.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::lexical::SkipReason;

/// Classification assigned to a paragraph block by the prose-vs-code grader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParagraphKind {
    /// Natural-language prose; inspected in full by Tier 1 and Pass 2.
    Prose,
    /// Prose containing inline code tokens; inspected with token-level masking.
    Mixed,
    /// Source code, markup, or structured data; skipped unless manually overridden.
    Code,
}

/// Optional user override forcing a paragraph block to be checked or skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockOverride {
    /// Force inspection even when the grader classified the block as `Code`.
    ForceProse,
    /// Force skipping even when the grader classified the block as `Prose` or `Mixed`.
    ForceCode,
}

/// Exact UTF-8 byte span `[start_byte, end_byte)` within a buffer or paragraph slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextSpan {
    /// Inclusive UTF-8 start byte offset.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte offset.
    pub end_byte: usize,
}

/// A segmented paragraph block with its confidence score, classification, and masked spans.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ParagraphBlock {
    /// Zero-based sequential block index within the document.
    pub id: usize,
    /// Inclusive UTF-8 start byte offset in the source document.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte offset in the source document.
    pub end_byte: usize,
    /// Deterministic prose confidence score in `[0.0, 1.0]`.
    pub prose_score: f32,
    /// Effective classification after applying any [`BlockOverride`].
    pub kind: ParagraphKind,
    /// Active manual override, if any.
    pub manual_override: Option<BlockOverride>,
    /// Block-relative UTF-8 byte spans masked as inline code inside `Mixed` blocks.
    pub masked_spans: Vec<TextSpan>,
    /// Explicit reason when this block was skipped by Stage 1 inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<SkipReason>,
}

/// Hysteresis thresholds for the format-agnostic prose-vs-code confidence grader.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GraderConfig {
    /// Blocks with `prose_score <= code_threshold` classify as [`ParagraphKind::Code`].
    pub code_threshold: f32,
    /// Blocks with `prose_score >= prose_threshold` classify as [`ParagraphKind::Prose`].
    pub prose_threshold: f32,
}

impl Default for GraderConfig {
    fn default() -> Self {
        Self {
            code_threshold: 0.35,
            prose_threshold: 0.60,
        }
    }
}

const ENGLISH_STOPWORDS: &[&str] = &[
    "a", "about", "after", "all", "also", "an", "and", "any", "are", "as", "at", "back", "be",
    "because", "been", "but", "by", "can", "come", "could", "day", "did", "do", "does", "even",
    "first", "for", "from", "get", "give", "go", "had", "has", "have", "he", "her", "him", "his",
    "how", "i", "if", "in", "into", "is", "it", "its", "just", "know", "like", "look", "make",
    "may", "me", "might", "most", "must", "my", "new", "no", "not", "now", "of", "on", "one",
    "only", "or", "other", "our", "out", "over", "say", "see", "she", "should", "so", "some",
    "take", "than", "that", "the", "their", "them", "then", "there", "these", "they", "think",
    "this", "time", "to", "two", "up", "us", "use", "want", "was", "way", "we", "well", "were",
    "what", "when", "which", "who", "will", "with", "work", "would", "you", "your",
];

fn is_stopword(lower: &str) -> bool {
    ENGLISH_STOPWORDS.binary_search(&lower).is_ok()
}

/// Match a blank-line separator (`\r?\n[ \t]*\r?\n+`) starting at `bytes[pos]`.
fn match_blank_line_sep(bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos;
    if i < len && bytes[i] == b'\r' {
        i += 1;
    }
    if i >= len || bytes[i] != b'\n' {
        return None;
    }
    i += 1;

    let mut seen_second_nl = false;
    loop {
        let line_start = i;
        while i < len && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        if i < len && bytes[i] == b'\r' {
            i += 1;
        }
        if i < len && bytes[i] == b'\n' {
            i += 1;
            seen_second_nl = true;
            continue;
        }
        i = line_start;
        break;
    }
    seen_second_nl.then_some(i)
}

/// Match one or more case-insensitive `<br>`, `<br/>`, or `<br />` tags starting at `bytes[pos]`.
fn match_br_sep(bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos;
    let mut matched_any = false;
    while i + 3 < len && bytes[i] == b'<' {
        let b1 = bytes[i + 1].to_ascii_lowercase();
        let b2 = bytes[i + 2].to_ascii_lowercase();
        if b1 != b'b' || b2 != b'r' {
            break;
        }
        let mut j = i + 3;
        while j < len && matches!(bytes[j], b' ' | b'\t') {
            j += 1;
        }
        if j < len && bytes[j] == b'/' {
            j += 1;
        }
        if j < len && bytes[j] == b'>' {
            i = j + 1;
            while i < len && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
            matched_any = true;
        } else {
            break;
        }
    }
    matched_any.then_some(i)
}

fn line_end_offset(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

fn detect_fence_opener(line: &str) -> Option<(u8, usize)> {
    let trimmed_end = line.trim_end_matches('\r');
    let leading_spaces = trimmed_end.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let rest = &trimmed_end.as_bytes()[leading_spaces..];
    let first = *rest.first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let fence_len = rest.iter().take_while(|&&b| b == first).count();
    if fence_len < 3 {
        return None;
    }
    // CommonMark: backtick fence info strings cannot contain backticks.
    if first == b'`' && rest[fence_len..].contains(&b'`') {
        return None;
    }
    Some((first, fence_len))
}

fn is_fence_closer(line: &str, fence_char: u8, fence_len: usize) -> bool {
    let trimmed_end = line.trim_end_matches('\r');
    let leading_spaces = trimmed_end.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return false;
    }
    let rest = &trimmed_end.as_bytes()[leading_spaces..];
    let run = rest.iter().take_while(|&&b| b == fence_char).count();
    run >= fence_len && rest[run..].iter().all(|&b| matches!(b, b' ' | b'\t'))
}

fn is_fenced_code_block(slice: &str) -> bool {
    slice
        .lines()
        .next()
        .is_some_and(|line| detect_fence_opener(line).is_some())
}

/// Split `text` into non-empty paragraph spans delimited by blank lines, `<br>` tags,
/// or atomic Markdown code fences (`` ``` `` / `~~~`, including unclosed fences to EOF).
///
/// # Returns
///
/// Ordered `(start_byte, end_byte)` pairs indexing directly into `text`.
#[must_use]
pub fn split_paragraphs(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut spans = Vec::new();
    let mut block_start = 0usize;
    let mut i = 0usize;
    let mut at_line_start = true;
    let mut active_fence: Option<(u8, usize)> = None;

    while i < len {
        if let Some((fch, flen)) = active_fence {
            let eol = line_end_offset(bytes, i);
            let next_line = (eol + 1).min(len);
            if is_fence_closer(&text[i..eol], fch, flen) {
                push_trimmed_span(text, block_start, eol, &mut spans);
                block_start = next_line;
                active_fence = None;
            }
            i = next_line;
            at_line_start = true;
            continue;
        }

        if at_line_start {
            let eol = line_end_offset(bytes, i);
            if let Some(fence) = detect_fence_opener(&text[i..eol]) {
                push_trimmed_span(text, block_start, i, &mut spans);
                block_start = i;
                active_fence = Some(fence);
                i = (eol + 1).min(len);
                at_line_start = true;
                continue;
            }
        }

        let sep_end = match bytes[i] {
            b'\r' | b'\n' => match_blank_line_sep(bytes, i),
            b'<' => match_br_sep(bytes, i),
            _ => None,
        };
        if let Some(next_start) = sep_end {
            push_trimmed_span(text, block_start, i, &mut spans);
            block_start = next_start;
            i = next_start;
            at_line_start = next_start == 0 || bytes[next_start - 1] == b'\n';
        } else {
            at_line_start = bytes[i] == b'\n';
            i += 1;
        }
    }
    push_trimmed_span(text, block_start, len, &mut spans);
    spans
}

fn push_trimmed_span(text: &str, start: usize, end: usize, out: &mut Vec<(usize, usize)>) {
    if start >= end {
        return;
    }
    let slice = &text[start..end];
    let trimmed_start = start + (slice.len() - slice.trim_start().len());
    let trimmed_end = start + slice.trim_end().len();
    if trimmed_start < trimmed_end {
        out.push((trimmed_start, trimmed_end));
    }
}

const fn is_code_symbol(ch: char) -> bool {
    matches!(
        ch,
        '{' | '}'
            | '['
            | ']'
            | '('
            | ')'
            | ';'
            | '='
            | '<'
            | '>'
            | '|'
            | '\\'
            | '/'
            | '$'
            | '@'
            | '#'
            | '^'
            | '~'
            | '*'
    )
}

fn is_code_identifier_token(tok: &str) -> bool {
    if tok.starts_with("http://")
        || tok.starts_with("https://")
        || tok.starts_with("0x")
        || (tok.starts_with("--") && tok.len() >= 3 && tok.as_bytes()[2].is_ascii_alphabetic())
        || tok.contains("::")
        || tok.contains("->")
        || tok.contains("=>")
        || tok.contains('/')
        || tok.contains('\\')
    {
        return true;
    }
    let trimmed = tok.trim_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '(' | ')' | '"'));
    if trimmed.len() < 3 {
        return false;
    }
    if trimmed.contains('_') && trimmed.chars().any(char::is_alphabetic) {
        return true;
    }
    // Technical tokens mixing letters and digits (e.g., `aarch64`, `worker01`, `sha256`).
    if trimmed.chars().any(|c| c.is_ascii_alphabetic())
        && trimmed.chars().any(|c| c.is_ascii_digit())
        && !trimmed.ends_with("th")
        && !trimmed.ends_with("st")
        && !trimmed.ends_with("nd")
        && !trimmed.ends_with("rd")
    {
        return true;
    }
    trimmed.chars().skip(1).any(|c| c.is_ascii_uppercase())
        && trimmed.chars().any(|c| c.is_ascii_lowercase())
}

fn collect_masked_code_spans(slice: &str) -> Vec<TextSpan> {
    let mut spans = Vec::new();
    let bytes = slice.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            if let Some(rel_end) = slice[i + 1..].find('`') {
                let end = i + 1 + rel_end + 1;
                spans.push(TextSpan {
                    start_byte: i,
                    end_byte: end,
                });
                i = end;
            } else {
                i += 1;
            }
            continue;
        }
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'`' {
            i += 1;
        }
        let token = &slice[start..i];
        if is_code_identifier_token(token) {
            spans.push(TextSpan {
                start_byte: start,
                end_byte: i,
            });
        }
    }
    spans
}

fn symbol_density(slice: &str) -> f32 {
    let mut non_ws = 0usize;
    let mut sym_count = 0usize;
    for ch in slice.chars() {
        if !ch.is_whitespace() {
            non_ws += 1;
            if is_code_symbol(ch) {
                sym_count += 1;
            }
        }
    }
    if non_ws == 0 {
        0.0
    } else {
        sym_count as f32 / non_ws as f32
    }
}

fn token_ratios(slice: &str, is_known_word: &dyn Fn(&str) -> bool) -> (f32, f32, f32) {
    let mut total_tokens = 0usize;
    let mut alpha_words = 0usize;
    let mut known_words = 0usize;
    let mut stop_words = 0usize;
    let mut ident_tokens = 0usize;

    for raw in slice.split_whitespace() {
        total_tokens += 1;
        if is_code_identifier_token(raw) {
            ident_tokens += 1;
            continue;
        }
        let clean = raw.trim_matches(|c: char| !c.is_ascii_alphabetic() && c != '\'');
        if clean.len() < 2 || !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '\'') {
            continue;
        }
        alpha_words += 1;
        let lower = clean.to_ascii_lowercase();
        if is_stopword(&lower) {
            stop_words += 1;
            known_words += 1;
        } else if is_known_word(&lower) {
            known_words += 1;
        }
    }

    let r_dict = if alpha_words == 0 {
        0.0
    } else {
        known_words as f32 / alpha_words as f32
    };
    let r_stop = if total_tokens == 0 {
        0.0
    } else {
        stop_words as f32 / total_tokens as f32
    };
    let r_ident = if total_tokens == 0 {
        0.0
    } else {
        ident_tokens as f32 / total_tokens as f32
    };
    (r_dict, r_stop, r_ident)
}

fn indent_ratio(slice: &str) -> f32 {
    let mut line_count = 0usize;
    let mut indented_lines = 0usize;
    for line in slice.lines() {
        if line.trim().is_empty() {
            continue;
        }
        line_count += 1;
        let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
        if leading_spaces >= 4 || line.starts_with('\t') {
            indented_lines += 1;
        }
    }
    if line_count == 0 {
        0.0
    } else {
        indented_lines as f32 / line_count as f32
    }
}

fn compute_prose_features(slice: &str, is_known_word: &dyn Fn(&str) -> bool) -> f32 {
    let d_sym = symbol_density(slice);
    let (r_dict, r_stop, r_ident) = token_ratios(slice, is_known_word);
    let r_indent = indent_ratio(slice);

    let sym_term = (1.0 - (d_sym * 4.0).min(1.0)).max(0.0);
    let stop_term = (r_stop * 3.0).min(1.0);
    let pos = 0.25f32.mul_add(sym_term, 0.30f32.mul_add(stop_term, 0.45 * r_dict));
    let raw = 0.15f32.mul_add(-r_indent, 0.35f32.mul_add(-r_ident, pos));
    raw.clamp(0.0, 1.0)
}

/// Grade a single paragraph slice into `(prose_score, kind, masked_spans)`.
///
/// # Returns
///
/// Tuple containing the deterministic `prose_score` in `[0.0, 1.0]`, the hysteresis
/// [`ParagraphKind`], and block-relative code-token masks (populated for `Mixed` blocks).
#[must_use]
pub fn grade_block(
    slice: &str,
    is_known_word: &dyn Fn(&str) -> bool,
    cfg: GraderConfig,
) -> (f32, ParagraphKind, Vec<TextSpan>) {
    if is_fenced_code_block(slice) {
        return (0.0, ParagraphKind::Code, Vec::new());
    }
    let score = compute_prose_features(slice, is_known_word);
    if score <= cfg.code_threshold {
        return (score, ParagraphKind::Code, Vec::new());
    }
    let masked = collect_masked_code_spans(slice);
    let kind = if score >= cfg.prose_threshold && masked.is_empty() {
        ParagraphKind::Prose
    } else {
        ParagraphKind::Mixed
    };
    (score, kind, masked)
}

/// Segment and classify an entire UTF-8 document into paragraph blocks.
///
/// # Returns
///
/// Ordered [`ParagraphBlock`] entries covering every non-empty paragraph in `text`.
#[must_use]
pub fn segment_document<S: std::hash::BuildHasher>(
    text: &str,
    is_known_word: &dyn Fn(&str) -> bool,
    cfg: GraderConfig,
    overrides: &HashMap<usize, BlockOverride, S>,
) -> Vec<ParagraphBlock> {
    let spans = split_paragraphs(text);
    let mut blocks = Vec::with_capacity(spans.len());

    for (id, (start_byte, end_byte)) in spans.into_iter().enumerate() {
        let slice = &text[start_byte..end_byte];
        let (prose_score, base_kind, mut masked_spans) = grade_block(slice, is_known_word, cfg);
        let manual_override = overrides.get(&id).copied();
        let kind = match manual_override {
            Some(BlockOverride::ForceProse) => {
                if base_kind == ParagraphKind::Code {
                    masked_spans = collect_masked_code_spans(slice);
                }
                ParagraphKind::Prose
            }
            Some(BlockOverride::ForceCode) => {
                masked_spans.clear();
                ParagraphKind::Code
            }
            None => base_kind,
        };
        let skip_reason = (kind == ParagraphKind::Code).then_some(SkipReason::CodeBlock);
        blocks.push(ParagraphBlock {
            id,
            start_byte,
            end_byte,
            prose_score,
            kind,
            manual_override,
            masked_spans,
            skip_reason,
        });
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_dict(word: &str) -> bool {
        matches!(
            word,
            "brown"
                | "call"
                | "document"
                | "dog"
                | "enough"
                | "example"
                | "fix"
                | "fox"
                | "function"
                | "jumps"
                | "lazy"
                | "paragraph"
                | "quick"
                | "review"
                | "second"
                | "sentence"
                | "spelling"
                | "update"
                | "writing"
        )
    }

    #[test]
    fn splits_blank_lines_and_br_tags_with_exact_utf8_offsets() {
        let doc =
            "First paragraph — café.\r\n\r\nSecond paragraph.<br/>Third paragraph.<BR />Fourth.";
        let spans = split_paragraphs(doc);
        assert_eq!(spans.len(), 4);
        assert_eq!(&doc[spans[0].0..spans[0].1], "First paragraph — café.");
        assert_eq!(&doc[spans[1].0..spans[1].1], "Second paragraph.");
        assert_eq!(&doc[spans[2].0..spans[2].1], "Third paragraph.");
        assert_eq!(&doc[spans[3].0..spans[3].1], "Fourth.");
    }

    #[test]
    fn classifies_prose_code_and_mixed_blocks() {
        let prose = "The quick brown fox jumps over the lazy dog in this example paragraph.";
        let code = "    fn main() {\n        let x_val = foo::bar(1, 2);\n        return x_val + 1;\n    }";
        let mixed =
            "Call `proofread_pass1` in crates/gremlin-app/src/main.rs; then update foo_bar() = 1.";
        let doc = format!("{prose}\n\n{code}\n\n{mixed}");

        let blocks = segment_document(&doc, &mock_dict, GraderConfig::default(), &HashMap::new());
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0].kind, ParagraphKind::Prose);
        assert!(
            blocks[0].prose_score >= 0.60,
            "score={}",
            blocks[0].prose_score
        );

        assert_eq!(blocks[1].kind, ParagraphKind::Code);
        assert!(
            blocks[1].prose_score <= 0.35,
            "score={}",
            blocks[1].prose_score
        );

        assert!(
            matches!(blocks[2].kind, ParagraphKind::Mixed | ParagraphKind::Code),
            "mixed block score={}",
            blocks[2].prose_score
        );
    }

    #[test]
    fn manual_override_forces_code_block_to_prose() {
        let code = "    let cfg_val = parse_cfg(x) -> Result<(), Err>;";
        let mut overrides = HashMap::new();
        overrides.insert(0, BlockOverride::ForceProse);

        let blocks = segment_document(code, &mock_dict, GraderConfig::default(), &overrides);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].kind, ParagraphKind::Prose);
        assert_eq!(blocks[0].manual_override, Some(BlockOverride::ForceProse));
    }

    #[test]
    fn unmatched_backtick_terminates_without_infinite_loop() {
        let text = "The quick brown fox `jumps over the lazy dog and `foo_bar` plus ```";
        let blocks = segment_document(text, &mock_dict, GraderConfig::default(), &HashMap::new());
        assert_eq!(blocks.len(), 1);
    }

    #[test]
    fn fenced_code_blocks_preserve_blank_lines_and_mark_skip_reason() {
        let doc = concat!(
            "The quick brown fox jumps over the lazy dog.\n\n",
            "```rust\nfn main() {\n\n    println!(\"hello\");\n}\n```\n\n",
            "~~~python\ndef greet():\n\n    return \"hi\"\n~~~\n\n",
            "Second example paragraph for review."
        );
        let blocks = segment_document(doc, &mock_dict, GraderConfig::default(), &HashMap::new());
        assert_eq!(blocks.len(), 4, "blocks={blocks:?}");
        assert_eq!(blocks[0].kind, ParagraphKind::Prose);
        assert_eq!(blocks[0].skip_reason, None);

        assert_eq!(blocks[1].kind, ParagraphKind::Code);
        assert_eq!(blocks[1].skip_reason, Some(SkipReason::CodeBlock));
        assert!(doc[blocks[1].start_byte..blocks[1].end_byte].contains("println!"));

        assert_eq!(blocks[2].kind, ParagraphKind::Code);
        assert_eq!(blocks[2].skip_reason, Some(SkipReason::CodeBlock));
        assert!(doc[blocks[2].start_byte..blocks[2].end_byte].contains("def greet():"));

        assert_eq!(blocks[3].kind, ParagraphKind::Prose);
        assert_eq!(blocks[3].skip_reason, None);
    }

    #[test]
    fn unclosed_fences_terminate_safely_at_eof_as_code_blocks() {
        for fence in ["```rust", "~~~bash"] {
            let doc = format!(
                "The quick brown fox jumps over the lazy dog.\n\n{fence}\nlet x = 1;\n\nlet y = 2;"
            );
            let blocks =
                segment_document(&doc, &mock_dict, GraderConfig::default(), &HashMap::new());
            assert_eq!(blocks.len(), 2, "fence={fence}, blocks={blocks:?}");
            assert_eq!(blocks[0].kind, ParagraphKind::Prose);
            assert_eq!(blocks[1].kind, ParagraphKind::Code);
            assert_eq!(blocks[1].skip_reason, Some(SkipReason::CodeBlock));
            assert_eq!(blocks[1].end_byte, doc.len());
        }
    }
}
