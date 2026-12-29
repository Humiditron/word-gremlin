/*
######################################################
||                                                  ||
||  File:       tags.rs                             ||
||  Abstract:   Emotion tag parser & UI stripper.   ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Multi-emotion prosody tag parser (`[<sarcastic 70%, amused 30%> "Sure."]`),
//! clean UI text stripper, truncation sanitizer, clause splitter, and
//! dynamic LLM system prompt addendum.

use anyhow::{Result, bail};

use crate::expressive_tts::manifest::EMOTION_AXES;

/// Dynamically injected into the LLM system prompt ONLY when expressive TTS
/// is active for the current skin and Emotional mode is enabled.
pub const PROSODY_SYSTEM_PROMPT_ADDENDUM: &str = "\n\n## Spoken Prosody Formatting Rules (11-Axis)\n\
Wrap EVERY spoken sentence or clause in a prosody tag using one of these exact forms:\n\
    Single emotion: [<emotion XX%> \"spoken text\"]\n\
    Mixed emotion:  [<primary XX%, secondary YY%> \"spoken text\"]\n\
Allowed emotions (ONLY these 11 lowercase names): neutral, happy, amused, excited, curious, empathetic, sad, annoyed, angry, skeptical, sarcastic.\n\
Intensity XX% (integer 0 to 100): 15-35% subtle, 45-70% conversational, 75-95% peak (sparingly). Max 2 emotions per tag, dominant first. Default to [<neutral 50%> \"...\"] for factual statements.\n\
Strict constraints:\n\
1. Output ONLY [<...> \"...\"] blocks separated by spaces or newlines. Never output untagged text.\n\
2. Never nest tags inside other tags.\n\
3. Never use markdown (*italics*, **bold**, backticks), emojis, or stage directions (*laughs*, *sighs*, haha).\n\
4. Do not use double quotes inside spoken text; use single quotes if needed.\n\
5. Match punctuation to the tag (? for curious, . for neutral/sad/sarcastic/angry).\n\
6. Keep each tagged span to 1-2 natural spoken sentences.\n\
Examples:\n\
[<happy 60%> \"Hi, how are you? Everything synced up cleanly on the first run.\"]\n\
[<curious 55%> \"Wait a second, did that checksum just change on its own?\"]\n\
[<sarcastic 70%, amused 30%> \"Sure, let's call it a feature and hope nobody checks the logs.\"]\n\
[<angry 65%, skeptical 35%> \"You really expect me to believe that overwrote itself by accident?\"]\n\
[<empathetic 60%> \"Okay, take a breath. I caught a clean snapshot before anything was lost.\"]";

/// A single emotion axis and intensity percentage (`0..=100`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmotionWeight {
    pub emotion: String,
    pub percent: u8,
}

/// A parsed dialogue segment paired with one or more emotion weights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedSegment {
    pub mix: Vec<EmotionWeight>,
    pub text: String,
}

/// Type of inner-sentence punctuation boundary separating synthesized clauses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClauseBreak {
    Sentence,
    End,
}

/// A single synthesized clause inside a tagged dialogue segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClauseChunk {
    pub text: String,
    pub word_count: usize,
    pub after_break: ClauseBreak,
}

fn strip_inline_markdown(raw: &str) -> String {
    raw.trim()
        .replace(" () ", " ")
        .replace("()", "")
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
}

fn is_horizontal_rule(line: &str) -> bool {
    let mut chars = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 1usize;
    for ch in chars {
        if ch != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn is_table_separator_row(line: &str) -> bool {
    line.contains('-')
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineKind {
    Prose,
    Heading,
    ListItem,
    TableRow,
}

fn ends_with_spoken_break(text: &str) -> bool {
    let core = text.trim_end_matches(['"', '\'', '”', '’', ')', ']', '»', ' ']);
    core.ends_with(['.', '!', '?', ':', ';', '…'])
}

fn classify_and_strip_line_prefix(mut line: &str) -> (LineKind, &str) {
    let mut kind = LineKind::Prose;
    loop {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix('>') {
            line = rest;
            continue;
        }
        let hash_count = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hash_count) && trimmed[hash_count..].starts_with([' ', '\t']) {
            kind = LineKind::Heading;
            line = &trimmed[hash_count..];
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            kind = LineKind::ListItem;
            line = rest;
            continue;
        }
        return (kind, trimmed);
    }
}

/// Normalizes all 8 Unicode line-break sequences (`LF`, `VT`, `FF`, `CR`, `CR+LF`, `NEL`, `LS`,
/// `PS`) into `\n` (single line break) or `\n\n` (explicit form-feed / paragraph separator).
fn normalize_unicode_line_breaks(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\u{000B}' | '\u{0085}' | '\u{2028}' => out.push('\n'),
            '\u{000C}' | '\u{2029}' => out.push_str("\n\n"),
            other => out.push(other),
        }
    }
    out
}

/// Strips Markdown syntax while preserving natural sentence flow across soft-wrapped
/// newlines (including `CR`, `CR+LF`, `LF`, `VT`, `FF`, `NEL`, `LS`, `PS`) and inserting
/// spoken pauses only at structural boundaries (headings, table rows, list items,
/// horizontal rules, and paragraph breaks).
#[must_use]
pub fn strip_spoken_markdown(raw: &str) -> String {
    let normalized_lines = normalize_unicode_line_breaks(raw);
    let mut out = String::with_capacity(normalized_lines.len());
    let mut saw_blank_or_rule = false;
    let mut prev_ended_block = false;

    for raw_line in normalized_lines.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || is_horizontal_rule(trimmed) || is_table_separator_row(trimmed) {
            saw_blank_or_rule = true;
            continue;
        }
        let (kind, formatted) = if trimmed.starts_with('|') || trimmed.contains(" | ") {
            let row = trimmed
                .split('|')
                .map(|cell| {
                    strip_inline_markdown(cell)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .filter(|c| !c.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            (LineKind::TableRow, row)
        } else {
            let (line_kind, body) = classify_and_strip_line_prefix(trimmed);
            let clean = strip_inline_markdown(body)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            (line_kind, clean)
        };
        if formatted.is_empty() {
            saw_blank_or_rule = true;
            continue;
        }
        if !out.is_empty() {
            let starts_lowercase = formatted.chars().next().is_some_and(char::is_lowercase);
            let is_structural_boundary = prev_ended_block
                || matches!(
                    kind,
                    LineKind::Heading | LineKind::TableRow | LineKind::ListItem
                )
                || (saw_blank_or_rule && !starts_lowercase);
            if is_structural_boundary && !ends_with_spoken_break(&out) {
                out.push('.');
            }
            out.push(' ');
        }
        out.push_str(&formatted);
        saw_blank_or_rule = false;
        prev_ended_block = matches!(kind, LineKind::Heading | LineKind::TableRow);
    }
    out
}

/// Honorifics, titles, months, and pre-nominal abbreviations that precede a name or noun
/// and never terminate a sentence (matched case-insensitively).
const ALWAYS_NON_TERMINAL_ABBREVS: &[&str] = &[
    "dr.", "mr.", "mrs.", "ms.", "mx.", "prof.", "rev.", "fr.", "st.", "mt.", "hon.", "pres.",
    "gov.", "sen.", "rep.", "gen.", "col.", "maj.", "capt.", "lt.", "sgt.", "cpl.", "pvt.", "adm.",
    "cmdr.", "supt.", "dept.", "univ.", "assoc.", "est.", "fig.", "no.", "nos.", "vol.", "ch.",
    "sec.", "pg.", "pp.", "ed.", "vs.", "e.g.", "i.e.", "cf.", "ca.", "al.", "approx.", "u.s.",
    "u.s.a.", "u.k.", "ph.d.", "jan.", "feb.", "mar.", "apr.", "jun.", "jul.", "aug.", "sep.",
    "sept.", "oct.", "nov.", "dec.",
];

/// Post-nominal credentials, suffixes, and general abbreviations that do not end a
/// sentence when followed by a continuation (lowercase word or comma/conjunction).
const CONTINUATION_ABBREVS: &[&str] = &[
    "m.d.", "md.", "d.d.s.", "dds.", "phd.", "d.o.", "r.n.", "rn.", "b.s.", "m.s.", "b.a.", "m.a.",
    "j.d.", "jd.", "ll.b.", "ll.m.", "esq.", "c.p.a.", "cpa.", "jr.", "sr.", "inc.", "ltd.",
    "llc.", "corp.", "co.", "etc.", "a.m.", "p.m.",
];

/// Returns `true` when `left` ends with an abbreviation or single-letter initial that
/// should not trigger an inter-sentence TTS pause before `right`.
fn ends_with_non_terminal_abbreviation(left: &str, right: &str) -> bool {
    let Some(raw_last) = left.split_whitespace().last() else {
        return false;
    };
    let token = raw_last
        .trim_start_matches(['"', '\'', '(', '[', '«', '“', '‘'])
        .to_ascii_lowercase();
    if !token.ends_with('.') {
        return false;
    }

    // Single-letter initial like "J." in "J. R. R. Tolkien" or "Dr. A. Smith".
    let stem = &token[..token.len() - 1];
    if stem.len() == 1 && stem.as_bytes()[0].is_ascii_alphabetic() {
        return true;
    }

    if ALWAYS_NON_TERMINAL_ABBREVS.contains(&token.as_str()) {
        return true;
    }

    if CONTINUATION_ABBREVS.contains(&token.as_str()) {
        let next_char = right
            .trim_start_matches(['"', '\'', '(', '[', '«', '“', '‘'])
            .chars()
            .next();
        return next_char.is_some_and(|ch| ch.is_lowercase() || matches!(ch, ',' | ';' | ':'));
    }

    false
}

/// Splits a segment's spoken text into sentences (preserving commas and semicolons
/// intact so Flow LM KV cache and Mimi state never reset mid-sentence).
#[must_use]
pub fn split_inner_clauses(raw: &str) -> Vec<ClauseChunk> {
    let normalized = strip_spoken_markdown(raw)
        .replace(['’', '‘'], "'")
        .replace(['“', '”'], "\"");
    let collapsed = normalized.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return Vec::new();
    }

    let bytes = collapsed.as_bytes();
    let mut chunks = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;

    while i + 1 < bytes.len() {
        let ch = bytes[i] as char;
        let next = bytes[i + 1] as char;
        let is_sentence_end = matches!(ch, '.' | '!' | '?') && next == ' ';
        let inside_ellipsis = ch == '.'
            && ((i > 0 && bytes[i - 1] == b'.') || (i + 2 < bytes.len() && bytes[i + 2] == b'.'));

        if is_sentence_end && !inside_ellipsis {
            let left = collapsed[start..=i].trim();
            let right = collapsed[i + 2..].trim();
            if ch == '.' && ends_with_non_terminal_abbreviation(left, right) {
                i += 1;
                continue;
            }
            let left_words = left.split_whitespace().count();
            let right_words = right.split_whitespace().count();

            if left_words >= 2 && right_words >= 2 {
                chunks.push(ClauseChunk {
                    text: left.to_string(),
                    word_count: left_words,
                    after_break: ClauseBreak::Sentence,
                });
                start = i + 2;
                i = start;
                continue;
            }
        }
        i += 1;
    }

    let tail = collapsed[start..].trim();
    if !tail.is_empty() {
        chunks.push(ClauseChunk {
            text: tail.to_string(),
            word_count: tail.split_whitespace().count(),
            after_break: ClauseBreak::End,
        });
    }
    chunks
}

/// Normalizes text through upstream `ptts::preprocess::Normalize` (English) and
/// `ptts::tts_model::prepare_text_prompt`, returning `(prepared_text, frames_after_eos)`.
///
/// Omits the legacy 8-space short-text prefix that degrades newer Pocket TTS checkpoints.
///
/// # Errors
///
/// Returns an error if the normalized text is empty.
pub fn prepare_text_for_tts(raw: &str) -> Result<(String, usize)> {
    let cleaned = strip_spoken_markdown(raw)
        .replace(['–', '—'], ", ")
        .replace(['’', '‘'], "'")
        .replace(['“', '”'], "\"");
    let normalized =
        ptts::preprocess::Normalize::for_lang(ptts::preprocess::Lang::En).apply(&cleaned);
    let (prepared, frames_after_eos) = ptts::tts_model::prepare_text_prompt(&normalized);
    if prepared.is_empty() {
        bail!("Text prompt cannot be empty");
    }
    Ok((prepared, frames_after_eos))
}

/// Parses a comma-separated tag header such as `sarcastic 70%, amused 30%`.
///
/// # Errors
///
/// Always returns `Ok` with at least one canonical weight on recoverable slips.
pub fn parse_tag_header(header: &str) -> Result<Vec<EmotionWeight>> {
    let mut mix = Vec::new();
    for part in header.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut tokens = trimmed.split_whitespace();
        let emotion = tokens.next().unwrap_or("neutral").to_ascii_lowercase();
        let percent = match tokens.next() {
            Some(tok) => {
                let digits = tok.trim_end_matches('%');
                digits
                    .parse::<f32>()
                    .map_or(60, |v| v.round().clamp(0.0, 100.0) as u8)
            }
            None => 60,
        };
        mix.push(EmotionWeight { emotion, percent });
    }
    if mix.iter().any(|e| e.percent > 0) {
        mix.retain(|e| e.percent > 0);
    } else if let Some(first) = mix.first_mut() {
        first.percent = 50;
    }
    if mix.is_empty() {
        mix.push(EmotionWeight {
            emotion: "neutral".to_string(),
            percent: 50,
        });
    }
    Ok(mix)
}

/// Parses a tagged LLM dialogue stream into ordered [`TaggedSegment`] entries.
///
/// # Errors
///
/// Returns an error only when no speakable text is present after recovery.
pub fn parse_tagged_stream(input: &str) -> Result<Vec<TaggedSegment>> {
    let mut segments = Vec::new();
    let mut rest = input;

    while let Some(open_idx) = rest.find("[<") {
        let before = rest[..open_idx].trim().trim_matches([']', '"']).trim();
        if !before.is_empty() {
            segments.push(TaggedSegment {
                mix: vec![EmotionWeight {
                    emotion: "neutral".to_string(),
                    percent: 50,
                }],
                text: before.to_string(),
            });
        }

        let after_open = &rest[open_idx + 2..];
        let next_open_in_header = after_open.find("[<").unwrap_or(after_open.len());
        let gt_pos = after_open[..next_open_in_header].find('>');
        let quote_pos = after_open[..next_open_in_header].find('"');

        let (header, after_tag) = if let Some(tag_end) = gt_pos {
            (&after_open[..tag_end], &after_open[tag_end + 1..])
        } else if let Some(q_idx) = quote_pos {
            (&after_open[..q_idx], &after_open[q_idx..])
        } else {
            rest = &after_open[next_open_in_header..];
            continue;
        };

        let next_close = after_tag.find(']');
        let next_open = after_tag.find("[<");
        let (raw_body, advance_to) = match (next_close, next_open) {
            (Some(c), Some(o)) if o < c => (after_tag[..o].trim(), o),
            (Some(c), _) => (after_tag[..c].trim(), c + 1),
            (None, Some(o)) => (after_tag[..o].trim(), o),
            (None, None) => (after_tag.trim(), after_tag.len()),
        };

        let stripped_lead = raw_body.strip_prefix('"').unwrap_or(raw_body);
        let text = stripped_lead
            .strip_suffix('"')
            .unwrap_or(stripped_lead)
            .trim();

        let mix = parse_tag_header(header.trim())?;
        if !text.is_empty() {
            segments.push(TaggedSegment {
                mix,
                text: text.to_string(),
            });
        }
        rest = &after_tag[advance_to..];
    }

    let trailing = rest.trim().trim_matches([']', '"']).trim();
    if !trailing.is_empty() {
        segments.push(TaggedSegment {
            mix: vec![EmotionWeight {
                emotion: "neutral".to_string(),
                percent: 50,
            }],
            text: trailing.to_string(),
        });
    }
    if segments.is_empty() {
        bail!("No speakable text found in tagged stream");
    }
    Ok(segments)
}

/// Strips an empty trailing `[<...` stub while allowing complete/partial spoken text through.
#[must_use]
pub fn sanitize_truncated_reply(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(last_open) = trimmed.rfind("[<") {
        let tail = &trimmed[last_open..];
        if !tail.contains(']') && !tail.contains('"') {
            let has_text_after_gt = tail
                .find('>')
                .is_some_and(|gt| !tail[gt + 1..].trim().is_empty());
            if !has_text_after_gt {
                return trimmed[..last_open].trim().to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Removes all `[<emotion XX%> "..."]` markup so chat UI renders clean prose only.
#[must_use]
pub fn strip_emotion_tags(raw: &str) -> String {
    let sanitized = sanitize_truncated_reply(raw);
    if !sanitized.contains("[<") {
        return sanitized;
    }
    match parse_tagged_stream(&sanitized) {
        Ok(segs) => segs
            .into_iter()
            .map(|s| s.text)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
        Err(_) => sanitized,
    }
}

/// Maps an emotion name or alias (`sarcasm`, `snark`, `snarky`, `mean`) to a canonical axis name.
#[must_use]
pub fn canonical_emotion(raw: &str) -> &'static str {
    let clean = raw.trim().to_ascii_lowercase();
    match clean.as_str() {
        "sarcasm" | "snark" | "snarky" | "mean" => "sarcastic",
        other => EMOTION_AXES
            .iter()
            .copied()
            .find(|&axis| axis == other)
            .unwrap_or("neutral"),
    }
}

/// Converts a percentage (`0..=100`) to its anchor tier (`"low"`, `"mid"`, or `"high"`).
#[must_use]
pub const fn percent_to_tier(percent: u8) -> &'static str {
    if percent < 40 {
        "low"
    } else if percent < 75 {
        "mid"
    } else {
        "high"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_strips_mixed_tags_cleanly() {
        let raw = r#"[<snarky 70%, amused 30%> "Sure, call it a feature."] [<happy 80%> "Nice!"]"#;
        let segs = parse_tagged_stream(raw).expect("valid tagged stream");
        assert_eq!(segs.len(), 2);
        assert_eq!(canonical_emotion(&segs[0].mix[0].emotion), "sarcastic");
        assert_eq!(percent_to_tier(segs[1].mix[0].percent), "high");
        assert_eq!(strip_emotion_tags(raw), "Sure, call it a feature. Nice!");
    }

    #[test]
    fn sanitizes_trailing_empty_tag_stub() {
        let raw = r#"[<happy 60%> "All good."] [<curious 40%"#;
        assert_eq!(strip_emotion_tags(raw), "All good.");
    }

    #[test]
    fn prepares_short_text_without_legacy_padding_and_preserves_commas() {
        let (out, tail_frames) = prepare_text_for_tts("all checks passed").expect("non-empty");
        assert_eq!(out, "All checks passed.");
        assert_eq!(tail_frames, 3);
        let chunks = split_inner_clauses("Wait, did you check the log; it looked clean.");
        assert_eq!(chunks.len(), 1);
        assert_eq!(
            chunks[0].text,
            "Wait, did you check the log; it looked clean."
        );
    }

    #[test]
    fn strips_markdown_and_curly_quotes_in_spoken_text() {
        let (out, _) =
            prepare_text_for_tts("Check **this** `flag` and “quote” () now").expect("non-empty");
        assert!(!out.contains("**"));
        assert!(!out.contains('`'));
        assert!(!out.contains('“'));
        assert!(!out.contains('”'));
        assert!(out.contains("\"quote\""));

        let clauses = split_inner_clauses("First **clause**, and then `second` clause here.");
        assert_eq!(clauses.len(), 1);
        assert_eq!(
            clauses[0].text,
            "First clause, and then second clause here."
        );
    }

    #[test]
    fn adds_spoken_pauses_for_markdown_headers_tables_and_lists() {
        let header_doc = "# Wikipedia — Fire\nFire is the rapid oxidation of a fuel";
        let header_chunks = split_inner_clauses(header_doc);
        assert_eq!(header_chunks.len(), 2);
        assert_eq!(header_chunks[0].text, "Wikipedia — Fire.");
        assert_eq!(header_chunks[0].after_break, ClauseBreak::Sentence);
        assert_eq!(
            header_chunks[1].text,
            "Fire is the rapid oxidation of a fuel"
        );
        assert_eq!(header_chunks[1].after_break, ClauseBreak::End);

        let table_doc = "| Term | Meaning |\n| --- | --- |\n| Fire | Rapid oxidation |";
        assert_eq!(
            strip_spoken_markdown(table_doc),
            "Term, Meaning. Fire, Rapid oxidation"
        );

        let list_doc = "> Quote line\n- First bullet\n* Second bullet\n---";
        assert_eq!(
            strip_spoken_markdown(list_doc),
            "Quote line. First bullet. Second bullet"
        );
    }

    #[test]
    fn preserves_abbreviations_and_initials_without_sentence_pause() {
        let chunks = split_inner_clauses(
            "The laboratory doors slammed wide open as Dr. Spark and Jane Smith, MD. and John Doe, DDS. ran inside! Next sentence here.",
        );
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks[0].text,
            "The laboratory doors slammed wide open as Dr. Spark and Jane Smith, MD. and John Doe, DDS. ran inside!"
        );
        assert_eq!(chunks[0].after_break, ClauseBreak::Sentence);
        assert_eq!(chunks[1].text, "Next sentence here.");

        let initials = split_inner_clauses("Prof. J. R. R. Tolkien wrote many books.");
        assert_eq!(initials.len(), 1);
    }

    #[test]
    fn unwraps_mid_sentence_newlines_into_full_sentences() {
        let wrapped = "The quick brown fox jumped over\nthe lazy dog and ran away. Then\nit hid behind the old barn.";
        assert_eq!(
            strip_spoken_markdown(wrapped),
            "The quick brown fox jumped over the lazy dog and ran away. Then it hid behind the old barn."
        );

        let clauses = split_inner_clauses(wrapped);
        assert_eq!(clauses.len(), 2);
        assert_eq!(
            clauses[0].text,
            "The quick brown fox jumped over the lazy dog and ran away."
        );
        assert_eq!(clauses[0].after_break, ClauseBreak::Sentence);
        assert_eq!(clauses[1].text, "Then it hid behind the old barn.");
        assert_eq!(clauses[1].after_break, ClauseBreak::End);

        // Proper noun at start of a wrapped line still stays in the same sentence.
        let proper_noun_wrap = "Yesterday I talked to\nAlice about the layout.";
        assert_eq!(
            strip_spoken_markdown(proper_noun_wrap),
            "Yesterday I talked to Alice about the layout."
        );

        // Wrapped list item stays one sentence until the next bullet starts.
        let wrapped_list = "- First bullet that wraps\n  onto the next line\n- Second bullet";
        assert_eq!(
            strip_spoken_markdown(wrapped_list),
            "First bullet that wraps onto the next line. Second bullet"
        );

        // Blank line before a new capitalized paragraph inserts a spoken pause,
        // while a blank line before a lowercase continuation keeps the sentence flowing.
        assert_eq!(
            strip_spoken_markdown("Chapter One\n\nThe gremlin lived in the attic."),
            "Chapter One. The gremlin lived in the attic."
        );
        assert_eq!(
            strip_spoken_markdown("The quick brown fox jumped over\n\nthe lazy dog."),
            "The quick brown fox jumped over the lazy dog."
        );

        // Closing quote after terminal punctuation does not get a duplicate period.
        assert_eq!(
            strip_spoken_markdown("She said \"Wait here.\"\n\nThen she left."),
            "She said \"Wait here.\" Then she left."
        );
    }

    #[test]
    fn normalizes_all_unicode_line_break_sequences() {
        // LF, CR+LF, CR, VT, NEL, LS all unwrap cleanly mid-sentence.
        let mid_sentence = "One\ntwo\r\nthree\rfour\u{000B}five\u{0085}six\u{2028}seven.";
        assert_eq!(
            strip_spoken_markdown(mid_sentence),
            "One two three four five six seven."
        );

        // FF and PS act as paragraph breaks before capitalized sentences,
        // and unwrap cleanly before lowercase continuations.
        assert_eq!(
            strip_spoken_markdown("Page One\u{000C}Second section\u{2029}Third paragraph."),
            "Page One. Second section. Third paragraph."
        );
        assert_eq!(
            strip_spoken_markdown("Split across\u{000C}page break\u{2029}mid sentence."),
            "Split across page break mid sentence."
        );
    }
}
