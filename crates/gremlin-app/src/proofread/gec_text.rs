/*
######################################################
||                                                  ||
||  File:       gec_text.rs                         ||
||  Abstract:   Ettin GEC normalization & tags.     ||
||  Date:       12/27/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Stage 1 text normalization, `<PROTECTED>` span masking/bijection, word-to-byte
//! anchoring, `GECToR` edit-tag & morphology decoding, and Stage 4 edit-ratio
//! guardrails (`SPEC-WG-GEC-IMPL-001`).

use gremlin_protocol::gec::{MAX_PROTECTED_SPANS, PROTECTED_TOKEN};
use thiserror::Error;
use unicode_normalization::UnicodeNormalization;

use crate::phonetic::preserve_query_casing;

/// Callback returning ordered Stage 2 spelling candidates for a word (`$SPELL` delegation).
pub type SpellLookupFn<'a> = &'a dyn Fn(&str) -> Vec<String>;
/// Callback returning whether a lowercase candidate exists in the lexicon.
pub type KnownWordFn<'a> = &'a dyn Fn(&str) -> bool;

/// Errors emitted by Stage 1 masking or Stage 4 placeholder bijection verification.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum GecTextError {
    /// Input paragraph contained more than [`MAX_PROTECTED_SPANS`] (`128`) protected spans.
    #[error("ERR_SPAN_OVERFLOW: paragraph exceeded {MAX_PROTECTED_SPANS} protected spans")]
    SpanOverflow,
    /// Unmasked output placeholder count did not match the recorded span table.
    #[error("ERR_PLACEHOLDER_CORRUPT: protected span bijection failed")]
    PlaceholderCorrupt,
}

/// Single original protected span recorded during Stage 1 masking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedSpan {
    /// Verbatim substring replaced by `<PROTECTED>`.
    pub original: String,
    /// Inclusive UTF-8 start byte in the source block.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte in the source block.
    pub end_byte: usize,
}

/// Result of Stage 1 `<PROTECTED>` masking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskedText {
    /// Masked text with protected spans replaced by `<PROTECTED>`.
    pub masked_text: String,
    /// Ordered table of original protected spans for bijection verification.
    pub spans: Vec<ProtectedSpan>,
}

/// Word token anchored to exact UTF-8 byte offsets in its parent source block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchoredWord {
    /// Word text sent to `wg-gec-worker` (`"<PROTECTED>"` for masked spans).
    pub text: String,
    /// Inclusive UTF-8 start byte in the source block.
    pub start_byte: usize,
    /// Exclusive UTF-8 end byte in the source block.
    pub end_byte: usize,
    /// `true` when this token represents a `<PROTECTED>` span.
    pub is_protected: bool,
}

/// Decoded edit operation ready to merge into `ProofreadIssue`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedEdit {
    /// Concrete replacement string (empty for `$DELETE`).
    pub replacement: String,
    /// Issue category (`spelling`, `grammar`, `punctuation`, `capitalization`).
    pub category: &'static str,
    /// Human-readable explanation.
    pub message: String,
    /// `true` when the edit removes the token (`$DELETE`).
    pub is_delete: bool,
    /// `true` when `$APPEND_<tok>` inserts before the first word (`$START`).
    pub is_prepend_start: bool,
}

/// Applies Unicode NFC recomposition and ASCII typographic punctuation folding
/// matching `SPEC-WG-GEC-IMPL-001` Section 4.2.
#[must_use]
pub fn normalize_text(input: &str) -> String {
    let mut folded = String::with_capacity(input.len());
    for ch in input.nfc() {
        match ch {
            '\u{2018}'..='\u{201B}' => folded.push('\''),
            '\u{201C}'..='\u{201F}' => folded.push('"'),
            '\u{2010}'..='\u{2015}' | '\u{2212}' => folded.push('-'),
            '\u{2026}' => folded.push_str("..."),
            '\u{00A0}' | '\u{2009}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => folded.push(' '),
            '\u{200B}'..='\u{200D}' | '\u{FEFF}' | '\u{00AD}' => {}
            other => folded.push(other),
        }
    }

    let mut collapsed = String::with_capacity(folded.len());
    let mut prev_space = false;
    for ch in folded.chars() {
        if ch.is_whitespace() {
            if !prev_space && !collapsed.is_empty() {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    if collapsed.ends_with(' ') {
        collapsed.pop();
    }
    collapsed
}

/// Scans `text` left-to-right and replaces inline code, URLs, Windows/POSIX paths,
/// `snake_case`, `camelCase`, and `ALL_CAPS_CONST` spans with `<PROTECTED>`.
///
/// # Errors
///
/// Returns [`GecTextError::SpanOverflow`] if more than `128` protected spans are found.
pub fn mask_protected_spans(text: &str) -> Result<MaskedText, GecTextError> {
    let mut out = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        // 1. Inline backtick code spans (`...`)
        if bytes[i] == b'`'
            && let Some(rel_end) = text[i + 1..].find('`')
        {
            let end = i + 1 + rel_end + 1;
            push_protected(&mut out, &mut spans, text, i, end)?;
            i = end;
            continue;
        }

        // 2. Non-whitespace token inspection for URLs, paths, and code identifiers
        if !text[i..].starts_with(char::is_whitespace) {
            let tok_end = text[i..]
                .find(char::is_whitespace)
                .map_or(text.len(), |rel| i + rel);
            let raw_tok = &text[i..tok_end];
            if let Some((lead, core, trail)) = split_protected_token(raw_tok) {
                out.push_str(lead);
                let core_start = i + lead.len();
                let core_end = core_start + core.len();
                push_protected(&mut out, &mut spans, text, core_start, core_end)?;
                out.push_str(trail);
                i = tok_end;
                continue;
            }
            out.push_str(raw_tok);
            i = tok_end;
            continue;
        }

        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }

    Ok(MaskedText {
        masked_text: out,
        spans,
    })
}

fn push_protected(
    out: &mut String,
    spans: &mut Vec<ProtectedSpan>,
    source: &str,
    start: usize,
    end: usize,
) -> Result<(), GecTextError> {
    if spans.len() >= MAX_PROTECTED_SPANS {
        return Err(GecTextError::SpanOverflow);
    }
    spans.push(ProtectedSpan {
        original: source[start..end].to_string(),
        start_byte: start,
        end_byte: end,
    });
    out.push_str(PROTECTED_TOKEN);
    Ok(())
}

fn split_protected_token(tok: &str) -> Option<(&str, &str, &str)> {
    let lead_len = tok
        .char_indices()
        .take_while(|&(_, c)| matches!(c, '(' | '[' | '{' | '"' | '\'' | '<'))
        .map(|(idx, c)| idx + c.len_utf8())
        .last()
        .unwrap_or(0);
    let after_lead = &tok[lead_len..];
    let trail_len = after_lead
        .char_indices()
        .rev()
        .take_while(|&(_, c)| {
            matches!(
                c,
                ')' | ']' | '}' | '"' | '\'' | ',' | '.' | ';' | ':' | '!' | '?' | '>'
            )
        })
        .map(|(_, c)| c.len_utf8())
        .sum::<usize>();
    let core_len = after_lead.len().saturating_sub(trail_len);
    if core_len == 0 {
        return None;
    }
    let lead = &tok[..lead_len];
    let core = &after_lead[..core_len];
    let trail = &after_lead[core_len..];

    if is_protected_core(core) {
        Some((lead, core, trail))
    } else {
        None
    }
}

fn is_protected_core(core: &str) -> bool {
    if core.starts_with("http://") || core.starts_with("https://") || core.starts_with("ftp://") {
        return true;
    }
    // Windows drive path (e.g. C:\Users\...) or UNC path (\\server\share)
    let bytes = core.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if core.starts_with("\\\\") || core.starts_with("./") || core.starts_with("../") {
        return true;
    }
    // POSIX path with at least two segments (/usr/bin)
    if core.starts_with('/') && core.len() >= 3 && core[1..].contains('/') {
        return true;
    }
    // CLI flags (--verbose, -O2)
    if core.starts_with("--") && core.len() >= 3 {
        return true;
    }
    // snake_case or ALL_CAPS_CONST containing underscore
    if core.contains('_') && core.chars().any(char::is_alphanumeric) {
        return true;
    }
    // Rust/C++ scoped path (std::io::Error)
    if core.contains("::") && core.chars().any(char::is_alphanumeric) {
        return true;
    }
    // camelCase / PascalCase with internal uppercase after lowercase (e.g. camelCase, FooBar)
    let mut saw_lower = false;
    for ch in core.chars() {
        if ch.is_ascii_lowercase() {
            saw_lower = true;
        } else if ch.is_ascii_uppercase() && saw_lower {
            return true;
        }
    }
    // ALL_CAPS token of length >= 3 with digits (e.g. UTF8, AVX2, SPEC01)
    let has_digit = core.chars().any(|c| c.is_ascii_digit());
    let has_alpha = core.chars().any(|c| c.is_ascii_alphabetic());
    has_digit && has_alpha && !is_english_ordinal(core)
}

fn is_english_ordinal(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    for suffix in ["st", "nd", "rd", "th"] {
        if let Some(stem) = lower.strip_suffix(suffix)
            && !stem.is_empty()
            && stem.chars().all(|c| c.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

/// Restores `<PROTECTED>` placeholders from `spans`, enforcing exact count bijection.
///
/// # Errors
///
/// Returns [`GecTextError::PlaceholderCorrupt`] if the placeholder count differs from `spans.len()`.
pub fn unmask_protected_spans(
    masked: &str,
    spans: &[ProtectedSpan],
) -> Result<String, GecTextError> {
    let count = masked.matches(PROTECTED_TOKEN).count();
    if count != spans.len() {
        return Err(GecTextError::PlaceholderCorrupt);
    }
    let mut out = String::with_capacity(masked.len());
    let mut rest = masked;
    for span in spans {
        let Some(pos) = rest.find(PROTECTED_TOKEN) else {
            return Err(GecTextError::PlaceholderCorrupt);
        };
        out.push_str(&rest[..pos]);
        out.push_str(&span.original);
        rest = &rest[pos + PROTECTED_TOKEN.len()..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Tokenizes a raw prose block into [`AnchoredWord`] entries with exact UTF-8 byte
/// offsets in `block_text`, substituting protected spans with `<PROTECTED>`.
///
/// # Errors
///
/// Returns [`GecTextError::SpanOverflow`] if protected spans exceed `128`.
pub fn tokenize_block_anchored(
    block_text: &str,
) -> Result<(Vec<AnchoredWord>, Vec<ProtectedSpan>), GecTextError> {
    let mut words = Vec::new();
    let mut spans = Vec::new();
    let bytes = block_text.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        // Skip whitespace
        if block_text[i..].starts_with(char::is_whitespace) {
            if let Some(ch) = block_text[i..].chars().next() {
                i += ch.len_utf8();
            } else {
                break;
            }
            continue;
        }

        // Inline backtick span -> single protected token
        if bytes[i] == b'`'
            && let Some(rel_end) = block_text[i + 1..].find('`')
        {
            let end = i + 1 + rel_end + 1;
            if spans.len() >= MAX_PROTECTED_SPANS {
                return Err(GecTextError::SpanOverflow);
            }
            spans.push(ProtectedSpan {
                original: block_text[i..end].to_string(),
                start_byte: i,
                end_byte: end,
            });
            words.push(AnchoredWord {
                text: PROTECTED_TOKEN.to_string(),
                start_byte: i,
                end_byte: end,
                is_protected: true,
            });
            i = end;
            continue;
        }

        let tok_end = block_text[i..]
            .find(char::is_whitespace)
            .map_or(block_text.len(), |rel| i + rel);
        let raw_tok = &block_text[i..tok_end];

        if let Some((lead, core, trail)) = split_protected_token(raw_tok) {
            push_anchored_punct(lead, i, &mut words);
            let core_start = i + lead.len();
            let core_end = core_start + core.len();
            if spans.len() >= MAX_PROTECTED_SPANS {
                return Err(GecTextError::SpanOverflow);
            }
            spans.push(ProtectedSpan {
                original: block_text[core_start..core_end].to_string(),
                start_byte: core_start,
                end_byte: core_end,
            });
            words.push(AnchoredWord {
                text: PROTECTED_TOKEN.to_string(),
                start_byte: core_start,
                end_byte: core_end,
                is_protected: true,
            });
            push_anchored_punct(trail, core_end, &mut words);
            i = tok_end;
            continue;
        }

        push_anchored_word_parts(raw_tok, i, &mut words);
        i = tok_end;
    }

    Ok((words, spans))
}

fn push_anchored_punct(slice: &str, base_byte: usize, out: &mut Vec<AnchoredWord>) {
    for (rel, ch) in slice.char_indices() {
        let end = rel + ch.len_utf8();
        out.push(AnchoredWord {
            text: normalize_word_surface(&slice[rel..end]),
            start_byte: base_byte + rel,
            end_byte: base_byte + end,
            is_protected: false,
        });
    }
}

fn push_anchored_word_parts(raw_tok: &str, base_byte: usize, out: &mut Vec<AnchoredWord>) {
    let chars: Vec<(usize, char)> = raw_tok.char_indices().collect();
    let mut start = 0usize;
    while let Some(&(rel, ch)) = chars.get(start) {
        if ch.is_alphanumeric() {
            break;
        }
        let end = rel + ch.len_utf8();
        out.push(AnchoredWord {
            text: normalize_word_surface(&raw_tok[rel..end]),
            start_byte: base_byte + rel,
            end_byte: base_byte + end,
            is_protected: false,
        });
        start += 1;
    }

    let mut end = chars.len();
    let mut trailing = Vec::new();
    while end > start {
        if let Some(&(rel, ch)) = chars.get(end - 1) {
            if ch.is_alphanumeric() {
                break;
            }
            let end_b = rel + ch.len_utf8();
            trailing.push(AnchoredWord {
                text: normalize_word_surface(&raw_tok[rel..end_b]),
                start_byte: base_byte + rel,
                end_byte: base_byte + end_b,
                is_protected: false,
            });
            end -= 1;
        } else {
            break;
        }
    }

    if start < end
        && let Some(&(sb, _)) = chars.get(start)
        && let Some(&(lb, lch)) = chars.get(end - 1)
    {
        let eb = lb + lch.len_utf8();
        out.push(AnchoredWord {
            text: normalize_word_surface(&raw_tok[sb..eb]),
            start_byte: base_byte + sb,
            end_byte: base_byte + eb,
            is_protected: false,
        });
    }

    for piece in trailing.into_iter().rev() {
        out.push(piece);
    }
}

fn normalize_word_surface(s: &str) -> String {
    normalize_text(s)
}

/// Decodes a `GECToR` tag emitted by `wg-gec-worker` into a concrete replacement edit.
///
/// Returns `None` for `$KEEP`, unresolved `$SPELL` (no FST candidates), or no-op edits.
#[must_use]
pub fn decode_gec_tag(
    word: &str,
    tag: &str,
    word_idx: i32,
    spell_candidates: Option<SpellLookupFn<'_>>,
    is_known_word: Option<KnownWordFn<'_>>,
) -> Option<DecodedEdit> {
    if tag == "$KEEP" || word == PROTECTED_TOKEN {
        return None;
    }
    if tag == "$DELETE" {
        return Some(DecodedEdit {
            replacement: String::new(),
            category: "grammar",
            message: format!("Remove redundant word \"{word}\""),
            is_delete: true,
            is_prepend_start: false,
        });
    }
    if tag == "$SPELL" {
        let top = spell_candidates.and_then(|lookup| lookup(word).into_iter().next())?;
        if top == word {
            return None;
        }
        return Some(DecodedEdit {
            replacement: preserve_query_casing(word, &top),
            category: "spelling",
            message: format!("Possible spelling error (Ettin GEC): \"{word}\" -> \"{top}\""),
            is_delete: false,
            is_prepend_start: false,
        });
    }
    if let Some(cased) = decode_case_tag(word, tag) {
        if cased == word {
            return None;
        }
        return Some(DecodedEdit {
            replacement: cased,
            category: "capitalization",
            message: format!("Capitalization adjustment for \"{word}\""),
            is_delete: false,
            is_prepend_start: false,
        });
    }
    if let Some(pos_tag) = tag.strip_prefix("$INFLECT_") {
        let inflected = inflect_word(word, pos_tag, is_known_word)?;
        if inflected == word {
            return None;
        }
        let cased = preserve_query_casing(word, &inflected);
        return Some(DecodedEdit {
            replacement: cased.clone(),
            category: "grammar",
            message: format!("Inflection adjustment ({pos_tag}): \"{word}\" -> \"{cased}\""),
            is_delete: false,
            is_prepend_start: false,
        });
    }
    if let Some(target) = tag.strip_prefix("$REPLACE_") {
        return decode_replace_tag(word, target);
    }
    if let Some(suffix) = tag.strip_prefix("$APPEND_") {
        return decode_append_tag(word, suffix, word_idx);
    }
    None
}

fn decode_replace_tag(word: &str, target: &str) -> Option<DecodedEdit> {
    if target.is_empty() {
        return None;
    }
    let is_all_lowercase =
        target.chars().any(char::is_alphabetic) && !target.chars().any(char::is_uppercase);
    let replacement = if is_all_lowercase {
        preserve_query_casing(word, target)
    } else {
        target.to_string()
    };
    if replacement == word {
        return None;
    }
    let category = if target.chars().all(|c| !c.is_alphanumeric()) {
        "punctuation"
    } else {
        "grammar"
    };
    Some(DecodedEdit {
        replacement: replacement.clone(),
        category,
        message: format!("Replace \"{word}\" with \"{replacement}\""),
        is_delete: false,
        is_prepend_start: false,
    })
}

fn decode_append_tag(word: &str, suffix: &str, word_idx: i32) -> Option<DecodedEdit> {
    if suffix.is_empty() {
        return None;
    }
    let is_punct = suffix
        .chars()
        .all(|c| matches!(c, ',' | '.' | ';' | ':' | '?' | '!' | ')' | ']'));
    let category = if is_punct { "punctuation" } else { "grammar" };
    if word_idx == -1 {
        return Some(DecodedEdit {
            replacement: format!("{suffix} "),
            category,
            message: format!("Insert \"{suffix}\" at start of clause"),
            is_delete: false,
            is_prepend_start: true,
        });
    }
    let replacement = if is_punct {
        format!("{word}{suffix}")
    } else {
        format!("{word} {suffix}")
    };
    Some(DecodedEdit {
        replacement,
        category,
        message: format!("Insert \"{suffix}\" after \"{word}\""),
        is_delete: false,
        is_prepend_start: false,
    })
}

fn decode_case_tag(word: &str, tag: &str) -> Option<String> {
    match tag {
        "$TRANSFORM_CASE_CAPITAL" => {
            let mut chars = word.chars();
            let first = chars.next()?;
            let mut out = String::with_capacity(word.len());
            for up in first.to_uppercase() {
                out.push(up);
            }
            out.push_str(&chars.as_str().to_lowercase());
            Some(out)
        }
        "$TRANSFORM_CASE_LOWER" => Some(word.to_lowercase()),
        "$TRANSFORM_CASE_UPPER" => Some(word.to_uppercase()),
        _ => None,
    }
}

/// Deterministic English inflection resolver for `$INFLECT_{NN,NNS,VB,VBD,VBG,VBN,VBP,VBZ,JJ,JJR,JJS}`.
fn inflect_word(
    word: &str,
    pos_tag: &str,
    is_known_word: Option<KnownWordFn<'_>>,
) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    if let Some(irregular) = lookup_irregular_inflection(&lower, pos_tag) {
        return Some(irregular.to_string());
    }
    let candidates = regular_inflection_candidates(&lower, pos_tag);
    if let Some(known) = is_known_word {
        return candidates.into_iter().find(|cand| known(cand));
    }
    candidates.into_iter().next()
}

// (base/vb, vbz, vbd, vbn, vbg)
const IRREGULAR_VERBS: &[(&str, &str, &str, &str, &str)] = &[
    ("be", "is", "was", "been", "being"),
    ("am", "is", "was", "been", "being"),
    ("is", "is", "was", "been", "being"),
    ("are", "is", "were", "been", "being"),
    ("was", "is", "was", "been", "being"),
    ("were", "is", "were", "been", "being"),
    ("have", "has", "had", "had", "having"),
    ("has", "has", "had", "had", "having"),
    ("had", "has", "had", "had", "having"),
    ("do", "does", "did", "done", "doing"),
    ("does", "does", "did", "done", "doing"),
    ("did", "does", "did", "done", "doing"),
    ("go", "goes", "went", "gone", "going"),
    ("goes", "goes", "went", "gone", "going"),
    ("went", "goes", "went", "gone", "going"),
    ("gone", "goes", "went", "gone", "going"),
    ("see", "sees", "saw", "seen", "seeing"),
    ("saw", "sees", "saw", "seen", "seeing"),
    ("take", "takes", "took", "taken", "taking"),
    ("took", "takes", "took", "taken", "taking"),
    ("make", "makes", "made", "made", "making"),
    ("come", "comes", "came", "come", "coming"),
    ("give", "gives", "gave", "given", "giving"),
    ("get", "gets", "got", "gotten", "getting"),
    ("know", "knows", "knew", "known", "knowing"),
    ("think", "thinks", "thought", "thought", "thinking"),
    ("write", "writes", "wrote", "written", "writing"),
    ("wrote", "writes", "wrote", "written", "writing"),
    ("run", "runs", "ran", "run", "running"),
    ("ran", "runs", "ran", "run", "running"),
    ("eat", "eats", "ate", "eaten", "eating"),
    ("ate", "eats", "ate", "eaten", "eating"),
    ("drive", "drives", "drove", "driven", "driving"),
    ("drove", "drives", "drove", "driven", "driving"),
    ("speak", "speaks", "spoke", "spoken", "speaking"),
    ("break", "breaks", "broke", "broken", "breaking"),
    ("choose", "chooses", "chose", "chosen", "choosing"),
    ("begin", "begins", "began", "begun", "beginning"),
    ("buy", "buys", "bought", "bought", "buying"),
    ("bring", "brings", "brought", "brought", "bringing"),
    ("catch", "catches", "caught", "caught", "catching"),
    ("feel", "feels", "felt", "felt", "feeling"),
    ("find", "finds", "found", "found", "finding"),
    ("keep", "keeps", "kept", "kept", "keeping"),
    ("leave", "leaves", "left", "left", "leaving"),
    ("say", "says", "said", "said", "saying"),
    ("send", "sends", "sent", "sent", "sending"),
    ("tell", "tells", "told", "told", "telling"),
];

const IRREGULAR_NOUNS: &[(&str, &str)] = &[
    ("child", "children"),
    ("person", "people"),
    ("man", "men"),
    ("woman", "women"),
    ("mouse", "mice"),
    ("foot", "feet"),
    ("tooth", "teeth"),
    ("goose", "geese"),
    ("datum", "data"),
    ("criterion", "criteria"),
    ("analysis", "analyses"),
];

const IRREGULAR_ADJ: &[(&str, &str, &str)] = &[
    ("good", "better", "best"),
    ("bad", "worse", "worst"),
    ("far", "farther", "farthest"),
    ("little", "less", "least"),
    ("much", "more", "most"),
    ("many", "more", "most"),
];

fn lookup_irregular_inflection(lower: &str, pos_tag: &str) -> Option<&'static str> {
    if let Some(verb) = lookup_irregular_verb(lower, pos_tag) {
        return Some(verb);
    }
    for &(sg, pl) in IRREGULAR_NOUNS {
        if pos_tag == "NNS" && lower == sg {
            return Some(pl);
        }
        if pos_tag == "NN" && lower == pl {
            return Some(sg);
        }
    }
    for &(jj, jjr, jjs) in IRREGULAR_ADJ {
        if lower == jj || lower == jjr || lower == jjs {
            return match pos_tag {
                "JJ" => Some(jj),
                "JJR" => Some(jjr),
                "JJS" => Some(jjs),
                _ => None,
            };
        }
    }
    None
}

fn lookup_irregular_verb(lower: &str, pos_tag: &str) -> Option<&'static str> {
    let &(base, vbz, vbd, vbn, vbg) = IRREGULAR_VERBS.iter().find(|&&(b, ..)| b == lower)?;
    let is_be_form = matches!(base, "be" | "am" | "is" | "are" | "was" | "were");
    match pos_tag {
        "VB" => Some(if is_be_form { "be" } else { base }),
        "VBP" => Some(if is_be_form { "are" } else { base }),
        "VBZ" => Some(vbz),
        "VBD" => Some(vbd),
        "VBN" => Some(vbn),
        "VBG" => Some(vbg),
        _ => None,
    }
}

fn ends_with_consonant_y(word: &str) -> bool {
    let bytes = word.as_bytes();
    bytes.len() >= 2
        && bytes[bytes.len() - 1] == b'y'
        && !matches!(bytes[bytes.len() - 2], b'a' | b'e' | b'i' | b'o' | b'u')
}

fn regular_inflection_candidates(lower: &str, pos_tag: &str) -> Vec<String> {
    match pos_tag {
        "NNS" | "VBZ" => inflect_plural_or_vbz(lower),
        "NN" | "VB" | "VBP" => inflect_base_form(lower),
        "VBD" | "VBN" => inflect_past(lower),
        "VBG" => inflect_participle(lower),
        "JJ" | "JJR" | "JJS" => inflect_adjective(lower, pos_tag),
        _ => Vec::new(),
    }
}

fn inflect_plural_or_vbz(lower: &str) -> Vec<String> {
    if lower.ends_with("ies") {
        return Vec::new();
    }
    let mut cands = Vec::new();
    if ends_with_consonant_y(lower) {
        cands.push(format!("{}ies", &lower[..lower.len() - 1]));
    } else if lower.ends_with("ch")
        || lower.ends_with("sh")
        || lower.ends_with("ss")
        || lower.ends_with('x')
        || lower.ends_with('z')
        || lower.ends_with('o')
    {
        cands.push(format!("{lower}es"));
    } else if lower.ends_with('s') {
        return Vec::new();
    }
    cands.push(format!("{lower}s"));
    cands
}

fn inflect_base_form(lower: &str) -> Vec<String> {
    let mut cands = Vec::new();
    if let Some(stem) = lower.strip_suffix("ies") {
        cands.push(format!("{stem}y"));
    }
    if let Some(stem) = lower.strip_suffix("es") {
        cands.push(stem.to_string());
        cands.push(format!("{stem}e"));
    }
    if let Some(stem) = lower.strip_suffix('s')
        && !lower.ends_with("ss")
    {
        cands.push(stem.to_string());
    }
    if let Some(stem) = lower.strip_suffix("ed") {
        cands.push(stem.to_string());
        cands.push(format!("{stem}e"));
    }
    if let Some(stem) = lower.strip_suffix("ing") {
        cands.push(stem.to_string());
        cands.push(format!("{stem}e"));
    }
    cands
}

fn inflect_past(lower: &str) -> Vec<String> {
    let mut cands = Vec::new();
    if ends_with_consonant_y(lower) {
        cands.push(format!("{}ied", &lower[..lower.len() - 1]));
    } else if lower.ends_with('e') {
        cands.push(format!("{lower}d"));
    } else {
        cands.push(format!("{lower}ed"));
        if let Some(last) = lower.chars().last()
            && last.is_ascii_alphabetic()
        {
            cands.push(format!("{lower}{last}ed"));
        }
    }
    cands
}

fn inflect_participle(lower: &str) -> Vec<String> {
    let mut cands = Vec::new();
    if let Some(stem) = lower.strip_suffix("ie") {
        cands.push(format!("{stem}ying"));
    } else if let Some(stem) = lower.strip_suffix('e')
        && !lower.ends_with("ee")
    {
        cands.push(format!("{stem}ing"));
    }
    cands.push(format!("{lower}ing"));
    if let Some(last) = lower.chars().last()
        && last.is_ascii_alphabetic()
    {
        cands.push(format!("{lower}{last}ing"));
    }
    cands
}

fn inflect_adjective(lower: &str, pos_tag: &str) -> Vec<String> {
    let mut cands = Vec::new();
    match pos_tag {
        "JJR" => {
            if ends_with_consonant_y(lower) {
                cands.push(format!("{}ier", &lower[..lower.len() - 1]));
            } else if lower.ends_with('e') {
                cands.push(format!("{lower}r"));
            } else {
                cands.push(format!("{lower}er"));
            }
        }
        "JJS" => {
            if ends_with_consonant_y(lower) {
                cands.push(format!("{}iest", &lower[..lower.len() - 1]));
            } else if lower.ends_with('e') {
                cands.push(format!("{lower}st"));
            } else {
                cands.push(format!("{lower}est"));
            }
        }
        "JJ" => {
            if let Some(stem) = lower.strip_suffix("ier") {
                cands.push(format!("{stem}y"));
            } else if let Some(stem) = lower.strip_suffix("iest") {
                cands.push(format!("{stem}y"));
            } else if let Some(stem) = lower.strip_suffix("er") {
                cands.push(stem.to_string());
                cands.push(format!("{stem}e"));
            } else if let Some(stem) = lower.strip_suffix("est") {
                cands.push(stem.to_string());
                cands.push(format!("{stem}e"));
            }
        }
        _ => {}
    }
    cands
}

/// Computes the normalized character Levenshtein edit ratio in `[0.0, 1.0]`.
#[must_use]
pub fn char_edit_ratio(raw: &str, proposed: &str) -> f64 {
    let a: Vec<char> = raw.chars().collect();
    let b: Vec<char> = proposed.chars().collect();
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 0.0;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()] as f64 / max_len as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_folds_typographic_punctuation_and_spaces() {
        let input = "“Don’t”—she\u{00A0}said\u{2026}\u{200B}  ok";
        assert_eq!(normalize_text(input), "\"Don't\"-she said... ok");
    }

    #[test]
    fn mask_and_unmask_preserves_protected_spans_bijectively() {
        let src = "Run `cargo test` on https://example.com/a and C:\\dev\\app with my_var and camelCase on 1st try.";
        let masked = mask_protected_spans(src).expect("mask spans");
        assert_eq!(masked.spans.len(), 5);
        assert!(masked.masked_text.contains("<PROTECTED>"));
        assert!(masked.masked_text.contains("1st"));
        let restored = unmask_protected_spans(&masked.masked_text, &masked.spans).expect("unmask");
        assert_eq!(restored, src);
    }

    #[test]
    fn unmask_rejects_corrupted_placeholder_count() {
        let masked = mask_protected_spans("Use `foo` and `bar`.").expect("mask");
        assert_eq!(
            unmask_protected_spans("Use <PROTECTED> only.", &masked.spans),
            Err(GecTextError::PlaceholderCorrupt)
        );
    }

    #[test]
    fn decode_gec_tags_handles_all_families() {
        let del = decode_gec_tag("the", "$DELETE", 2, None, None).expect("delete");
        assert!(del.is_delete);
        assert_eq!(del.replacement, "");

        let spell_fn = |w: &str| {
            if w == "wierd" {
                vec!["weird".to_string()]
            } else {
                Vec::new()
            }
        };
        let sp = decode_gec_tag("wierd", "$SPELL", 1, Some(&spell_fn), None).expect("spell");
        assert_eq!(sp.replacement, "weird");
        assert_eq!(sp.category, "spelling");

        let cap = decode_gec_tag("monday", "$TRANSFORM_CASE_CAPITAL", 0, None, None).expect("cap");
        assert_eq!(cap.replacement, "Monday");

        let inf = decode_gec_tag("go", "$INFLECT_VBD", 1, None, None).expect("inflect");
        assert_eq!(inf.replacement, "went");

        let rep = decode_gec_tag("their", "$REPLACE_they're", 0, None, None).expect("replace");
        assert_eq!(rep.replacement, "they're");

        let rep_cap =
            decode_gec_tag("Their", "$REPLACE_there", 0, None, None).expect("replace cap");
        assert_eq!(rep_cap.replacement, "There");

        let rep_proper =
            decode_gec_tag("monday", "$REPLACE_Monday", 0, None, None).expect("replace proper");
        assert_eq!(rep_proper.replacement, "Monday");

        assert!(decode_gec_tag("There", "$REPLACE_there", 0, None, None).is_none());

        let app_comma = decode_gec_tag("However", "$APPEND_,", 0, None, None).expect("comma");
        assert_eq!(app_comma.replacement, "However,");

        let app_start = decode_gec_tag("$START", "$APPEND_The", -1, None, None).expect("start");
        assert!(app_start.is_prepend_start);
        assert_eq!(app_start.replacement, "The ");
    }

    #[test]
    fn char_edit_ratio_bounds_changes() {
        assert!((char_edit_ratio("hello world", "hello world") - 0.0).abs() < 1e-6);
        assert!(char_edit_ratio("She go to school.", "She went to school.") <= 0.25);
        assert!(char_edit_ratio("short text", "completely different sentence") > 0.25);
    }

    #[test]
    fn decode_inflect_rejects_already_plural_and_unknown_candidates() {
        let known_fn = |w: &str| matches!(w, "diseases" | "families");
        assert!(decode_gec_tag("families", "$INFLECT_NNS", 0, None, Some(&known_fn)).is_none());
        assert!(decode_gec_tag("families", "$INFLECT_NNS", 0, None, None).is_none());
        assert!(decode_gec_tag("box", "$INFLECT_NNS", 0, None, Some(&known_fn)).is_none());
        let ok = decode_gec_tag("disease", "$INFLECT_NNS", 0, None, Some(&known_fn))
            .expect("known plural");
        assert_eq!(ok.replacement, "diseases");
    }
}
