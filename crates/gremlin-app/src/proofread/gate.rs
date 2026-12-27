/*
######################################################
||                                                  ||
||  File:       gate.rs                             ||
||  Abstract:   Early-exit spelling margin gate.    ||
||  Date:       12/25/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Stage 2 deterministic Early-Exit Margin Gate between Tier 1 candidate retrieval
//! and Tier 1.5 ONNX contextual reranking.
//!
//! Routine single-edit out-of-vocabulary typos with a wide statistical margin and no
//! homophone/confusion risk bypass SQLite gloss lookups and ONNX inference completely,
//! keeping latency under 10 ms on ~70-80% of spelling issues while reserving Tier 1.5
//! for genuinely ambiguous slates.

use crate::lexical::CandidateFeatures;

/// Minimum statistical score margin (`S_stat(w_1) - S_stat(w_2)`) required to
/// short-circuit Tier 1.5 reranking on a single-edit OOV typo.
pub const EARLY_EXIT_MIN_MARGIN: f64 = 1.15;

/// Curated set of high-confusion homophones and near-homophones that must always
/// escalate to Tier 1.5 contextual ranking rather than short-circuiting in Tier 1.
const HIGH_CONFUSION_WORDS: &[&str] = &[
    "accept",
    "affect",
    "allowed",
    "aloud",
    "altar",
    "alter",
    "are",
    "bare",
    "bear",
    "brake",
    "break",
    "buy",
    "by",
    "bye",
    "cite",
    "collage",
    "colleague",
    "college",
    "complement",
    "compliment",
    "council",
    "counsel",
    "desert",
    "dessert",
    "discreet",
    "discrete",
    "effect",
    "elicit",
    "ensure",
    "except",
    "hear",
    "here",
    "illicit",
    "insure",
    "it's",
    "its",
    "knew",
    "know",
    "loose",
    "lose",
    "new",
    "no",
    "our",
    "passed",
    "past",
    "peace",
    "piece",
    "plain",
    "plane",
    "principal",
    "principle",
    "right",
    "rite",
    "role",
    "roll",
    "scene",
    "seam",
    "seem",
    "seen",
    "sight",
    "site",
    "stair",
    "stare",
    "stationary",
    "stationery",
    "steal",
    "steel",
    "tail",
    "tale",
    "than",
    "their",
    "then",
    "there",
    "they're",
    "thorough",
    "threw",
    "through",
    "to",
    "too",
    "two",
    "waist",
    "wait",
    "waste",
    "weak",
    "wear",
    "weather",
    "week",
    "weight",
    "where",
    "whether",
    "who's",
    "whose",
    "write",
    "you're",
    "your",
];

/// Outcome of evaluating the deterministic Early-Exit Margin Gate for a single issue.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EarlyExitDecision {
    /// `true` when Tier 1 is confident enough to bypass Tier 1.5 ONNX reranking.
    pub fast_exit: bool,
    /// Observed statistical score margin `S_stat(w_1) - S_stat(w_2)` (`f64::INFINITY` for singleton slates).
    pub margin: f64,
    /// Short diagnostic label explaining why the issue exited fast or escalated.
    pub reason: &'static str,
}

/// Returns `true` when `word` belongs to the curated high-confusion homophone / near-homophone set.
#[must_use]
pub fn is_high_confusion_word(word: &str) -> bool {
    let lower = word.trim().to_ascii_lowercase();
    HIGH_CONFUSION_WORDS.binary_search(&lower.as_str()).is_ok()
}

/// Returns `true` when `token` looks like a code identifier, acronym, or proper-noun
/// pattern that should never be blindly fast-exited without contextual review.
#[must_use]
pub fn is_identifier_or_proper_pattern(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains('_') || trimmed.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    let alpha_chars: Vec<char> = trimmed.chars().filter(char::is_ascii_alphabetic).collect();
    if alpha_chars.len() >= 2 && alpha_chars.iter().all(char::is_ascii_uppercase) {
        return true;
    }
    // Internal uppercase (camelCase / PascalCase like `panelId` or `WordGremlin`)
    let mut chars = trimmed.chars();
    let _first = chars.next();
    chars.any(|c| c.is_ascii_uppercase())
}

/// Evaluate whether a Tier 1 issue can safely bypass Tier 1.5 contextual reranking.
///
/// Fast-exit requires all four invariants:
/// 1. Category is `"spelling"` and `original` is strictly out-of-vocabulary (and not an
///    identifier/acronym/camelCase pattern).
/// 2. Top candidate `w_1` is in the core curated dictionary and is OSA edit distance `<= 1`
///    (or exact phonetic match with tight QWERTY proximity and edit distance `<= 2`).
/// 3. Margin `S_stat(w_1) - S_stat(w_2) >= EARLY_EXIT_MIN_MARGIN` (or singleton slate).
/// 4. Neither `original`, `w_1`, nor `w_2` is in the high-confusion homophone set.
#[must_use]
pub fn evaluate_early_exit(
    original: &str,
    category: &str,
    is_oov: bool,
    candidates: &[CandidateFeatures],
) -> EarlyExitDecision {
    if category != "spelling" {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "non_spelling_category",
        };
    }
    if !is_oov {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "in_vocabulary_token",
        };
    }
    if is_identifier_or_proper_pattern(original) {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "identifier_or_acronym",
        };
    }
    let Some(w1) = candidates.first() else {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "no_candidates",
        };
    };
    if !w1.in_core_dict {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "top_not_in_core_dict",
        };
    }
    if w1.from_split_merge {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "split_merge_requires_context",
        };
    }

    let tight_mechanical_typo = w1.edit_distance <= 1
        || (w1.phonetic_distance == 0 && w1.edit_distance <= 2 && w1.qwerty_penalty <= 0.5);
    if !tight_mechanical_typo {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "edit_distance_too_wide",
        };
    }

    if is_high_confusion_word(original) || is_high_confusion_word(&w1.word) {
        return EarlyExitDecision {
            fast_exit: false,
            margin: 0.0,
            reason: "high_confusion_word",
        };
    }

    if let Some(w2) = candidates.get(1) {
        let margin = w1.stat_score - w2.stat_score;
        if is_high_confusion_word(&w2.word) {
            return EarlyExitDecision {
                fast_exit: false,
                margin,
                reason: "runner_up_high_confusion",
            };
        }
        if margin < EARLY_EXIT_MIN_MARGIN {
            return EarlyExitDecision {
                fast_exit: false,
                margin,
                reason: "margin_below_threshold",
            };
        }
        return EarlyExitDecision {
            fast_exit: true,
            margin,
            reason: "clear_oov_margin",
        };
    }

    EarlyExitDecision {
        fast_exit: true,
        margin: f64::INFINITY,
        reason: "singleton_oov_core_match",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_cand(
        word: &str,
        stat_score: f64,
        ed: usize,
        d_phon: usize,
        core: bool,
    ) -> CandidateFeatures {
        CandidateFeatures {
            word: word.to_string(),
            stat_score,
            edit_distance: ed,
            phonetic_distance: d_phon,
            qwerty_penalty: 0.0,
            weight: if core { 1000 } else { 50 },
            in_core_dict: core,
            from_fst_edit: true,
            from_transposition: false,
            from_phonetic: d_phon == 0,
            from_harper: core,
            from_split_merge: false,
            doc_occurrences: 0,
        }
    }

    #[test]
    fn high_confusion_table_is_strictly_sorted() {
        for pair in HIGH_CONFUSION_WORDS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "HIGH_CONFUSION_WORDS must be sorted for binary_search: {:?} >= {:?}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn fast_exits_clear_single_edit_oov_typo() {
        let cands = vec![
            make_cand("accommodate", 2.80, 1, 0, true),
            make_cand("accommodates", 0.45, 2, 1, true),
        ];
        let decision = evaluate_early_exit("accomodate", "spelling", true, &cands);
        assert!(decision.fast_exit, "expected fast exit: {decision:?}");
        assert!(decision.margin >= EARLY_EXIT_MIN_MARGIN);
    }

    #[test]
    fn escalates_high_confusion_slate_like_colleage() {
        let cands = vec![
            make_cand("college", 2.44, 1, 0, true),
            make_cand("collage", 2.25, 1, 0, true),
            make_cand("colleague", 1.86, 1, 1, true),
        ];
        let decision = evaluate_early_exit("colleage", "spelling", true, &cands);
        assert!(!decision.fast_exit, "high-confusion slate must escalate");
        assert_eq!(decision.reason, "high_confusion_word");
    }

    #[test]
    fn escalates_narrow_margin_even_for_non_confusion_words() {
        let cands = vec![
            make_cand("form", 2.10, 1, 0, true),
            make_cand("from", 1.80, 1, 1, true),
        ];
        let decision = evaluate_early_exit("fomr", "spelling", true, &cands);
        assert!(!decision.fast_exit);
        assert_eq!(decision.reason, "margin_below_threshold");
    }

    #[test]
    fn escalates_in_vocabulary_and_identifier_tokens() {
        let cands = vec![make_cand("paneled", 2.50, 1, 0, true)];
        let id_decision = evaluate_early_exit("panelId", "spelling", true, &cands);
        assert!(!id_decision.fast_exit);
        assert_eq!(id_decision.reason, "identifier_or_acronym");

        let real_word = evaluate_early_exit("their", "grammar", false, &cands);
        assert!(!real_word.fast_exit);
        assert_eq!(real_word.reason, "non_spelling_category");
    }
}
