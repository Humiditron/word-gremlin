# SafeDecide-140M Stage 1.5 Calibration Dataset Formal Specification

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-CALIB-001` |
| Version | `0.1.0` |
| Status | `DRAFT` |
| Effective Date | `2026-12-25` |
| Audience | Designers & Synthetic Data-Generation Agents |

## Preface

This specification defines the exact data contract, Stage 2 exclusion rules, prompt serialization format, stratification quotas, and validation invariants for synthesizing calibration datasets targeting **SafeDecide-140M (`safedecide-140m`)** at **Stage 1.5 Smart Rank** inside Word Gremlin (`v1.0.0`). Every constant, predicate, and prompt template is derived directly from live Rust sources (`crates/gremlin-app/src/proofread/gate.rs`, `decision.rs`, and `lexical.rs`) so calibration data matches production inference bit-for-bit.

## Revision History

| Rev | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| 0.1.0 | 2026-12-25 | Humiditron & Gemini | Initial formal specification for Stage 1.5 synthetic calibration data (SafeDecide-140M exclusive) |

---

## 1. Plain-Language Summary & Scope

Word Gremlin's proofreading pipeline resolves routine, unambiguous single-character typos deterministically in Stage 1 and Stage 2 (`< 10 ms`) without invoking a neural model. Only genuinely ambiguous slates — homophones, tight statistical ties, wide phonetic typos, real-word errors, technical identifiers, and non-core dictionary collisions — survive the Stage 2 Early-Exit Margin Gate and reach Stage 1.5 (`safedecide-140m`).

This specification defines the JSONL schema, admission predicates, and class quotas required to synthesize a realistic calibration corpus strictly representing **Stage 1.5-admitted items**. Calibrating temperature (`T_choice`) and Stage 4 log-space fusion hyperparameters (`alpha`, `beta`, `gamma_oov`, `gamma_in_vocab`, `tau_auto`, `tau_suggest`) on this filtered distribution prevents overconfidence caused by easy fast-exit typos that `safedecide-140m` never sees at runtime.

**Operational Boundary:**
- **In Scope:** Stage 1.5 selection-pill reranking (`DecisionKind::Choice`) for spelling and multi-alternative `harper-core` issues across both Proofread Review and clipboard Hot-Fix, including `"keep_original"` negative/abstention examples.
- **Out of Scope:** Stage 2 fast-exit typos, single-candidate slates (`len(alternatives) <= 1`), `MIXED` paragraph code-vs-prose tie-breaking, and Pass 2 LLM deep-pass JSON generation.

---

## 2. Principles, Assumptions & Non-Goals

- **Core Constraints:**
  - **Strict Stage 2 Mirroring:** Every synthetic record `MUST` fail the Stage 2 Early-Exit Margin Gate (`fast_exit == False`) and carry `2 <= len(alternatives) <= 5` distinct replacement candidates. Any record that would trigger `clear_oov_margin` or `singleton_oov_core_match` `MUST` be rejected prior to writing.
  - **Exact Production Prompt Parity:** Option text, `"keep_original"` synthesis, sentence windowing (`<= 480 B` per side), and `short_gloss` formatting `MUST` match `crates/gremlin-app/src/proofread/decision.rs` (`build_pill_rerank_request` and `format_cross_encoder_input`) verbatim.
  - **Permutation Invariance:** Because `safedecide-140m` scores each `(state, question, option)` triple independently (`0%` option-order flip), candidate ordering in `alternatives` `MUST` reflect realistic Stage 1 descending `stat_score` order (`w_1` highest statistical score, not necessarily the gold answer).
  - **Conservatism Grounding:** At least `22%` of the corpus `MUST` have `"keep_original"` as the gold target (`gold_option_id == "keep_original"`) so calibration of `gamma_oov` and `gamma_in_vocab` penalizes lateral synonym swaps and protects valid jargon, proper nouns, and technical identifiers.
- **Assumptions:**
  - Target model is `safedecide-140m` (INT8 ONNX cross-encoder, `model.onnx` + `tokenizer.json`, `CROSS_ENCODER_MAX_TOKENS = 512`).
  - Input text is valid UTF-8 English prose (or prose containing inline technical identifiers/code tokens) with exact byte offsets `[start_byte, end_byte)` slicing `sentence[start_byte:end_byte] == original`.
  - Statistical candidate features (`stat_score`, `edit_distance`, `phonetic_distance`, `qwerty_penalty`, `in_core_dict`) are either produced directly by Word Gremlin's Stage 1 `LexicalEngine` or synthesized using the exact Stage 1 cost formula in Section 4.1.
- **OUT-OF-SCOPE:**
  - **Retired Models (`decima-small`, `bekko-17m`, `bekko-68m`):** Removed from the repository; late-interaction and shared-prefix prompt templates are excluded.
  - **Stage 2 Quick-Break Data:** Routine single-edit OOV typos (`ed <= 1`, `in_core_dict == True`, margin `>= 1.15`, non-confusion words, non-identifiers) such as `teh -> the`, `recieve -> receive`, or `accomodate -> accommodate` with wide runner-up margins are strictly excluded because Stage 1.5 never receives them.
  - **Paragraph Code-vs-Prose Classification:** Calibrated separately from spelling pill reranking.
  - **Multilingual / Non-English Corpora:** Word Gremlin's `lexicon.fst` and `dict.db` are English-only (`v1.0.0`).

---

## 3. System / Data-Flow Architecture

```text
+-----------------------------------------------------------------------------+
|  1. SYNTHETIC GENERATOR AGENT (LLM / Rule Engine / Corpus Perturber)        |
|     Produces raw (sentence, span, original, category, is_oov, candidates,   |
|     gold_label, stratum) records across 8 Stage-1.5 escalation strata       |
+--------------------------------------+--------------------------------------+
                                       |
                                       v
+-----------------------------------------------------------------------------+
|  2. STAGE 1 FEATURE & GLOSS ENRICHMENT                                      |
|     - Compute/verify Stage 1 stat_score (or run Word Gremlin LexicalEngine) |
|     - Sort alternatives descending by stat_score (cap MAX_RANKED_ALTS = 5)  |
|     - Attach dict.db short_gloss per candidate and original (optional)      |
+--------------------------------------+--------------------------------------+
                                       |
                                       v
+-----------------------------------------------------------------------------+
|  3. STAGE 2 EARLY-EXIT EXCLUSION GATE (mirror of gate.rs)                   |
|     Reject if: len(alternatives) < 2                                        |
|                OR evaluate_early_exit(...) == (fast_exit=True)              |
|     Accept iff: !fast_exit AND 2 <= len(alternatives) <= 5                  |
+-------------------+--------------------------------------+------------------+
                    | REJECT (Quick-Break / Singleton)     | ADMIT (Stage 1.5)
                    v                                      v
           [Drop / Log Counter]         +-------------------------------------+
                                        | 4. PROMPT & SLATE MATERIALIZATION   |
                                        |   - Extract sentence window <=480 B |
                                        |   - Build alt_0..alt_{k-1} +        |
                                        |     keep_original option            |
                                        |   - Verify token count <= 512       |
                                        +------------------+------------------+
                                                           |
                                                           v
                                        +-------------------------------------+
                                        | 5. CALIBRATION JSONL SHARDS         |
                                        |   - train_calib.jsonl (70%)         |
                                        |   - val_calib.jsonl   (15%)         |
                                        |   - test_calib.jsonl  (15%)         |
                                        |   -> Fits T_choice + FusionParams   |
                                        +-------------------------------------+
```

---

## 4. Stage-by-Stage Component Specifications

### Stage 4.1: Stage 1 Statistical Score & Candidate Feature Model

To keep synthetic `stat_score` margins faithful to `crates/gremlin-app/src/lexical.rs`, each candidate `w` in `candidates` carries `CandidateFeatures` and is ranked by descending `S_stat(w) = -cost(w)`:

```text
cost(w) = 1.65 * qwerty_osa(x, w)
        + 0.45 * min(d_phon(x, w), 4)
        + B_phon(w)
        + B_core(w)
        + B_pos(w)
        + B_harper(w)
        + B_ipa(w)
        + B_prefix(x, w)
        - 0.25 * ln(1 + min(doc_occ(w), 4))
        - 0.32 * ln(max(weight(w), 1))
```

Where:
- `B_phon(w) = -0.75` if `len(x) >= 4` and `d_phon == 0`; `-0.30` if `d_phon == 1`; else `0.0`.
- `B_core(w) = -0.95` if `in_core_dict == True`; else `+1.15` (plus `+0.80` if `weight <= 1`).
- `B_pos(w) = -0.20` if POS bitmask (`0x00F0`) is non-zero; else `0.0`.
- `B_harper(w) = -0.35` if `harper-core` nominated `w` as top suggestion; else `0.0`.
- `B_ipa(w) = -0.10` if IPA pronunciation exists in `dict.db`; else `0.0`.
- `B_prefix(x, w) = -0.15` if `edit_distance >= 1` and first ASCII byte matches; else `0.0`.

**Stage Invariant:** `candidates` `SHALL` be sorted in strictly non-increasing order of `stat_score` (`S_stat(w_1) >= S_stat(w_2) >= ... >= S_stat(w_k)`), with `2 <= k <= 5` and unique case-insensitive `word` values.

### Stage 4.2: Stage 2 Early-Exit Exclusion Gate (Admission Rule Set)

A candidate record is **EXCLUDED** (quick-break) if `len(candidates) < 2` OR if **ALL SEVEN** of the following hold simultaneously:

1. `category == "spelling"`
2. `is_oov == True`
3. `is_identifier_or_proper_pattern(original) == False`, where `is_identifier_or_proper_pattern(s)` is `True` iff:
   - `s` contains `'_'` or any ASCII digit `0-9`, OR
   - `s` has `>= 2` ASCII alphabetic characters and all of them are uppercase (`API`, `JSON`, `HTML`), OR
   - `s` contains an uppercase ASCII letter after index `0` (`camelCase`, `PascalCase`, `WordGremlin`, `iPhone`).
4. `candidates[0].in_core_dict == True`
5. `tight_mechanical_typo == True`, defined as:
   `w1.edit_distance <= 1 OR (w1.phonetic_distance == 0 AND w1.edit_distance <= 2 AND w1.qwerty_penalty <= 0.5)`
6. `is_high_confusion_word(original) == False AND is_high_confusion_word(w1.word) == False` (against the exact 94-word sorted table in Appendix 8.1).
7. `is_high_confusion_word(w2.word) == False AND (w1.stat_score - w2.stat_score) >= EARLY_EXIT_MIN_MARGIN` (`1.15`).

**Stage Invariant:** Every admitted calibration record `MUST` map to one of the **8 valid Stage 1.5 gate reasons** (`gate_reason`):

| `gate_reason` | Trigger Condition | Example (`original` -> slate) |
| :--- | :--- | :--- |
| `margin_below_threshold` | OOV, core `w_1`, tight typo, non-confusion, but `S_stat(w_1) - S_stat(w_2) < 1.15` | `form` / `fron` -> `["from", "front"]` (`margin = 0.42`) |
| `high_confusion_word` | `original` or `w_1` in 94-word `HIGH_CONFUSION_WORDS` | `colleage` -> `["collage", "colleague", "college"]` |
| `runner_up_high_confusion` | `w_2` in `HIGH_CONFUSION_WORDS` | `piese` -> `["pies", "piece", "peace"]` |
| `in_vocabulary_token` | `category == "spelling"` and `is_oov == False` (real-word confusion or clean negative) | `there` -> `["their", "they're"]` |
| `identifier_or_acronym` | `is_identifier_or_proper_pattern(original) == True` | `panelId` -> `["paneled", "panel"]` (gold: `keep_original`) |
| `edit_distance_too_wide` | OOV, core `w_1`, `w_1.edit_distance >= 2` without `(d_phon == 0 && qwerty <= 0.5)` | `enuff` -> `["snuff", "enough", "bluff"]` |
| `top_not_in_core_dict` | OOV where `w_1.in_core_dict == False` (rare/archaic top hit or valid neologism) | `grokking` -> `["groking", "docking"]` (gold: `keep_original`) |
| `non_spelling_category` | `category in {"grammar", "style", "punctuation", "capitalization"}` with `>= 2` alts | `a apple` -> `["an apple", "the apple"]` |

### Stage 4.3: Prompt & Option Slate Construction (`SafeDecide-140M` Exact Wire Format)

For each admitted record, the Stage 1.5 cross-encoder (`CrossEncoderAdapter::decide`) constructs one input string per option `o_i` in `options`:

```text
State: {sentence}
Question: Select the best replacement for '{original}' in this sentence, or keep the original word.
Option: {option_label} — {option_description}
```

Where:
- `{sentence}` is the enclosing sentence slice bounded by at most `MAX_SENTENCE_SIDE_BYTES = 480 B` on each side of `[start_byte, end_byte)`.
- For each replacement candidate `alt` (`idx = 0..k-1`, `k <= 5`):
  - `id = f"alt_{idx}"`, `label = alt`.
  - `candidate_sentence = sentence[:start_byte] + alt + sentence[end_byte:]` (UTF-8 byte-sliced, trimmed).
  - If `glosses[alt.lower()]` is non-empty: `description = f"{candidate_sentence} | {alt} {gloss}"`.
  - Else: `description = candidate_sentence`.
- If `original` is not case-insensitively present in `alternatives`:
  - Append `id = "keep_original"`, `label = original`.
  - If `glosses[original.lower()]` is non-empty: `description = f"Keep '{original}' unchanged: {sentence} | {original} {gloss}"`.
  - Else: `description = f"Keep '{original}' unchanged: {sentence}"`.
- **Tokenization Bound:** Every `(State, Question, Option)` sequence `SHOULD` tokenize to `<= 512 tokens` under `safedecide-140m/tokenizer.json` (hard truncation occurs at `512` tokens in `encode_truncated`).

### Stage 4.4: JSONL Calibration Record Schema (`schema_version = 1`)

Each line of a calibration `.jsonl` shard `MUST` be a single UTF-8 JSON object conforming to the schema below:

```json
{
  "schema_version": 1,
  "id": "calib-000142",
  "split": "train",
  "gate_reason": "high_confusion_word",
  "difficulty": "hard",
  "category": "spelling",
  "is_oov": true,
  "sentence": "Please review the draft with your colleage before Friday.",
  "start_byte": 34,
  "end_byte": 42,
  "original": "colleage",
  "original_gloss": null,
  "candidates": [
    {
      "word": "collage",
      "stat_score": -1.42,
      "edit_distance": 1,
      "phonetic_distance": 1,
      "qwerty_penalty": 0.35,
      "in_core_dict": true,
      "gloss": "(n) an artistic composition made of various materials"
    },
    {
      "word": "colleague",
      "stat_score": -1.58,
      "edit_distance": 1,
      "phonetic_distance": 0,
      "qwerty_penalty": 0.10,
      "in_core_dict": true,
      "gloss": "(n) a person with whom one works in a profession"
    },
    {
      "word": "college",
      "stat_score": -1.79,
      "edit_distance": 2,
      "phonetic_distance": 1,
      "qwerty_penalty": 0.45,
      "in_core_dict": true,
      "gloss": "(n) an educational institution or establishment"
    }
  ],
  "gold_option_id": "alt_1",
  "gold_word": "colleague",
  "expected_auth_tier": "auto_correct",
  "provenance": "synthetic_homophone_oov_v1"
}
```

**Field Constraints:**
- `schema_version`: Integer literal `1`.
- `id`: Globally unique ASCII slug (`[a-zA-Z0-9_-]{4,64}`).
- `split`: One of `"train"`, `"val"`, `"test"`. All sentences sharing a root template or target lemma family `MUST` reside in the same split to prevent calibration leakage.
- `gate_reason`: Exact string from the 8 Stage 4.2 labels; `MUST` match the deterministic output of `evaluate_early_exit()`.
- `difficulty`: `"standard"` (clear contextual winner) or `"hard"` (subtle semantic cue, noisy gloss, or plausible distractor).
- `sentence`, `start_byte`, `end_byte`, `original`: `sentence.encode("utf-8")[start_byte:end_byte].decode("utf-8") == original`; `len(sentence.encode("utf-8")) <= 960 B`.
- `candidates`: Array of `2` to `5` objects sorted by descending `stat_score`. Each `gloss` is `null` or `<= 120 chars` matching `dict.db` `short_gloss` style (`(pos) concise definition`).
- `gold_option_id`: Either `"alt_0"`..`"alt_{k-1}"` or `"keep_original"`.
- `gold_word`: Exact string matching `candidates[idx].word` (when `gold_option_id == "alt_{idx}"`) or `original` (when `gold_option_id == "keep_original"`).
- `expected_auth_tier`: `"auto_correct"` (unambiguous contextual fix), `"suggest"` (genuinely ambiguous even in context — should not auto-apply), or `"retain"` (gold is `"keep_original"` — should be suppressed).

### Stage 4.5: Stratification Quotas & Calibration Objective

Recommended initial corpus size is `N = 6,000` admitted records (`4,200` train / `900` val / `900` test), stratified as follows:

| Stratum (`gate_reason`) | Target Share | Count (`N=6000`) | Target `keep_original` Share | Primary Hyperparameters Calibrated |
| :--- | :---: | :---: | :---: | :--- |
| `high_confusion_word` + `runner_up_high_confusion` | `24%` | `1,440` | `15%` | `T_choice`, `beta`, `tau_auto` |
| `margin_below_threshold` | `22%` | `1,320` | `10%` | `alpha`, `beta`, `tau_auto`, `tau_suggest` |
| `in_vocabulary_token` | `18%` | `1,080` | `40%` | `gamma_in_vocab`, `tau_auto`, `tau_suggest` |
| `edit_distance_too_wide` | `14%` | `840` | `10%` | `T_choice`, `alpha`, `gamma_oov` |
| `identifier_or_acronym` | `10%` | `600` | `85%` | `gamma_oov`, `Retain` suppression |
| `top_not_in_core_dict` | `6%` | `360` | `50%` | `gamma_oov`, `alpha` |
| `non_spelling_category` | `6%` | `360` | `20%` | `gamma_in_vocab`, `tau_auto` |
| **Total** | **`100%`** | **`6,000`** | **`~27%` overall** | Joint NLL + ECE + FPR calibration |

**Calibration Optimization Target:**
1. **Stage 3 Temperature (`T_choice`):** Fit scalar `T_choice > 0` minimizing Negative Log-Likelihood (NLL) of `softmax(logits / T_choice)` on `train`, verified by Expected Calibration Error (`ECE <= 0.03`) on `val`.
2. **Stage 4 Fusion (`alpha`, `beta`, `gamma_oov`, `gamma_in_vocab`, `tau_auto`, `tau_suggest`):** Optimize over fused scores:
   `S_final(w) = alpha * S_stat_centered(w) + beta * ln(P_AI(w)) - gamma * I[w != x]`
   subject to:
   - False-positive overwrite rate on `keep_original` records `<= 1.5%` at `tau_auto`.
   - Top-1 accuracy on non-`keep_original` records `>= 90%` (`TBD` exact ceiling pending first `safedecide-140m` INT8 run).
   - Zero regression on held-out `test` shard.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

| Parameter (Symbol) | Nominal | Min-Max (Unit) | Risk if Exceeded |
| :--- | :--- | :--- | :--- |
| Early-Exit Margin (`EARLY_EXIT_MIN_MARGIN`) | `1.15` | `1.15` (score units, exact) | Mismatch with `gate.rs`; leaks quick-break data into Stage 1.5 |
| Max Ranked Alternatives (`MAX_RANKED_ALTS`) | `5` | `2 to 5` (candidates) | Truncated candidates or dropped singleton slates |
| Total Option Slate Size (`K_options`) | `4` | `2 to 6` (options incl. Keep) | Latency blowup (`O(K)` ONNX passes) or invalid `< 2` request |
| Sentence Context Half-Window (`MAX_SENTENCE_SIDE_BYTES`) | `480` | `1 to 480 B` per side | Byte-window truncation divergence from `decision.rs` |
| Cross-Encoder Sequence Cap (`CROSS_ENCODER_MAX_TOKENS`) | `512` | `16 to 512 tokens` | Silent right-truncation of `Option:` glosses |
| Short Gloss Length (`L_gloss`) | `64` | `0 to 120 chars` | Pushes `Option:` payload past `512`-token cap |
| Initial Temperature (`SAFEDECIDE_TEMP_CHOICE`) | `1.1134612` | `0.50 to 2.50` (dimensionless) | Overconfident (`T` too low) or flat (`T` too high) posteriors |
| Fusion Stat Weight (`alpha`) | `0.35` | `0.00 to 1.00` (dimensionless) | Over-reliance on Stage 1 frequency; ignores sentence context |
| Fusion AI Weight (`beta`) | `1.00` | `0.25 to 2.00` (dimensionless) | Overwhelms or starves neural log-probability |
| OOV Conservatism Penalty (`gamma_oov`) | `0.15` | `0.00 to 0.50` (nats) | Overwrites valid neologisms/acronyms or blocks real typos |
| In-Vocab Conservatism Penalty (`gamma_in_vocab`) | `0.45` | `0.15 to 1.50` (nats) | Performs lateral synonym swaps on clean prose |
| Keep-Original OOV Stat Prior (`KEEP_ORIG_OOV_STAT`) | `-1.25` | `-1.25` (exact in `decision.rs`) | Diverges from live `fuse_candidate_scores` math |
| Auto-Correct Threshold (`tau_auto`) | `0.70` | `0.55 to 0.95` (probability) | Unwanted auto-edits on ambiguous slates |
| Suggest Threshold (`tau_suggest`) | `0.35` | `0.15 to 0.65` (probability) | Suppresses helpful suggestions or spams weak ones |
| Calibration Corpus Size (`N_total`) | `6,000` | `2,000 to 25,000 records` | Underfitting `gamma`/`tau` (< 2k) or diminishing returns |
| Keep-Original Corpus Floor (`R_keep`) | `0.27` | `0.22 to 0.35` (fraction) | Uncalibrated false-positive rate on clean text |
| Gloss Missing Rate (`R_no_gloss`) | `0.15` | `0.10 to 0.25` (fraction) | Overfits to always-present glosses; degrades on OOV/jargon |

---

## 6. Annotated Reference Implementation

The runnable Python 3.14 reference below mirrors `gate.rs` and `decision.rs` verbatim. Any data-generation agent `MUST` validate every synthesized JSONL record through `validate_calibration_record()` before committing it to a shard.

```python
"""Reference Stage 2 gate mirror, prompt serializer, and JSONL validator for SPEC-WG-CALIB-001."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Literal

EARLY_EXIT_MIN_MARGIN: float = 1.15
MAX_RANKED_ALTS: int = 5
MAX_SENTENCE_SIDE_BYTES: int = 480
MAX_GLOSS_CHARS: int = 120
KEEP_ORIGINAL_OPTION_ID: str = "keep_original"
SCHEMA_VERSION: int = 1

VALID_GATE_REASONS: frozenset[str] = frozenset(
    {
        "margin_below_threshold",
        "high_confusion_word",
        "runner_up_high_confusion",
        "in_vocabulary_token",
        "identifier_or_acronym",
        "edit_distance_too_wide",
        "top_not_in_core_dict",
        "non_spelling_category",
    }
)

HIGH_CONFUSION_WORDS: frozenset[str] = frozenset(
    {
        "accept", "affect", "allowed", "aloud", "altar", "alter", "are",
        "bare", "bear", "brake", "break", "buy", "by", "bye", "cite",
        "collage", "colleague", "college", "complement", "compliment",
        "council", "counsel", "desert", "dessert", "discreet", "discrete",
        "effect", "elicit", "except", "hear", "here", "illicit", "it's",
        "its", "knew", "know", "loose", "lose", "new", "no", "our",
        "passed", "past", "peace", "piece", "plain", "plane", "principal",
        "principle", "right", "rite", "role", "roll", "scene", "seam",
        "seem", "seen", "sight", "site", "stair", "stare", "stationary",
        "stationery", "steal", "steel", "tail", "tale", "than", "their",
        "then", "there", "they're", "thorough", "threw", "through", "to",
        "too", "two", "waist", "wait", "waste", "weak", "wear", "weather",
        "week", "weight", "where", "whether", "who's", "whose", "write",
        "you're", "your",
    }
)


@dataclass(frozen=True, slots=True)
class CandidateFeature:
    """Stage 1 candidate record matching lexical::CandidateFeatures."""

    word: str
    stat_score: float
    edit_distance: int
    phonetic_distance: int
    qwerty_penalty: float
    in_core_dict: bool
    gloss: str | None = None


@dataclass(frozen=True, slots=True)
class EarlyExitDecision:
    """Mirror of gate::EarlyExitDecision."""

    fast_exit: bool
    margin: float
    reason: str


def is_high_confusion_word(word: str) -> bool:
    """Return True if word is in the 94-word HIGH_CONFUSION_WORDS set."""
    return word.strip().lower() in HIGH_CONFUSION_WORDS


def is_identifier_or_proper_pattern(token: str) -> bool:
    """Mirror of gate::is_identifier_or_proper_pattern."""
    trimmed = token.strip()
    if not trimmed:
        return False
    if "_" in trimmed or any(ch.isascii() and ch.isdigit() for ch in trimmed):
        return True
    alpha = [ch for ch in trimmed if ch.isascii() and ch.isalpha()]
    if len(alpha) >= 2 and all(ch.isupper() for ch in alpha):
        return True
    return any(ch.isascii() and ch.isupper() for ch in trimmed[1:])


def evaluate_early_exit(
    original: str,
    category: str,
    is_oov: bool,
    candidates: list[CandidateFeature],
) -> EarlyExitDecision:
    """Exact mirror of crates/gremlin-app/src/proofread/gate.rs::evaluate_early_exit."""
    if category != "spelling":
        return EarlyExitDecision(False, 0.0, "non_spelling_category")
    if not is_oov:
        return EarlyExitDecision(False, 0.0, "in_vocabulary_token")
    if is_identifier_or_proper_pattern(original):
        return EarlyExitDecision(False, 0.0, "identifier_or_acronym")
    if not candidates:
        return EarlyExitDecision(False, 0.0, "no_candidates")

    w1 = candidates[0]
    if not w1.in_core_dict:
        return EarlyExitDecision(False, 0.0, "top_not_in_core_dict")

    tight_mechanical = w1.edit_distance <= 1 or (
        w1.phonetic_distance == 0
        and w1.edit_distance <= 2
        and w1.qwerty_penalty <= 0.5
    )
    if not tight_mechanical:
        return EarlyExitDecision(False, 0.0, "edit_distance_too_wide")

    if is_high_confusion_word(original) or is_high_confusion_word(w1.word):
        return EarlyExitDecision(False, 0.0, "high_confusion_word")

    if len(candidates) >= 2:
        w2 = candidates[1]
        margin = w1.stat_score - w2.stat_score
        if is_high_confusion_word(w2.word):
            return EarlyExitDecision(False, margin, "runner_up_high_confusion")
        if margin < EARLY_EXIT_MIN_MARGIN:
            return EarlyExitDecision(False, margin, "margin_below_threshold")
        return EarlyExitDecision(True, margin, "clear_oov_margin")

    return EarlyExitDecision(True, float("inf"), "singleton_oov_core_match")


def format_safedecide_prompts(
    sentence: str,
    start_byte: int,
    end_byte: int,
    original: str,
    candidates: list[CandidateFeature],
    original_gloss: str | None = None,
) -> list[tuple[str, str, str]]:
    """Return [(option_id, label, exact_cross_encoder_prompt), ...] matching decision.rs."""
    raw = sentence.encode("utf-8")
    trimmed_sentence = sentence.strip()
    question = (
        f"Select the best replacement for '{original}' in this sentence, "
        "or keep the original word."
    )
    out: list[tuple[str, str, str]] = []

    for idx, cand in enumerate(candidates[:MAX_RANKED_ALTS]):
        cand_sent = (
            raw[:start_byte] + cand.word.encode("utf-8") + raw[end_byte:]
        ).decode("utf-8").strip()
        gloss = (cand.gloss or "").strip()
        desc = f"{cand_sent} | {cand.word} {gloss}" if gloss else cand_sent
        prompt = f"State: {trimmed_sentence}\nQuestion: {question}\nOption: {cand.word} — {desc}"
        out.append((f"alt_{idx}", cand.word, prompt))

    if not any(c.word.lower() == original.lower() for c in candidates[:MAX_RANKED_ALTS]):
        og = (original_gloss or "").strip()
        if og:
            orig_desc = f"Keep '{original}' unchanged: {trimmed_sentence} | {original} {og}"
        else:
            orig_desc = f"Keep '{original}' unchanged: {trimmed_sentence}"
        prompt = (
            f"State: {trimmed_sentence}\nQuestion: {question}\n"
            f"Option: {original} — {orig_desc}"
        )
        out.append((KEEP_ORIGINAL_OPTION_ID, original, prompt))

    return out


def validate_calibration_record(record: dict[str, object]) -> None:
    """Raise ValueError if a synthesized JSONL record violates SPEC-WG-CALIB-001."""
    if record.get("schema_version") != SCHEMA_VERSION:
        raise ValueError("Unsupported schema_version")

    sentence = str(record["sentence"])
    raw = sentence.encode("utf-8")
    if len(raw) > 2 * MAX_SENTENCE_SIDE_BYTES:
        raise ValueError(f"Sentence exceeds {2 * MAX_SENTENCE_SIDE_BYTES} UTF-8 bytes")

    start_byte = int(record["start_byte"])  # type: ignore[arg-type]
    end_byte = int(record["end_byte"])  # type: ignore[arg-type]
    original = str(record["original"])
    if not (0 <= start_byte < end_byte <= len(raw)):
        raise ValueError("Invalid UTF-8 byte span")
    if raw[start_byte:end_byte].decode("utf-8") != original:
        raise ValueError("Span slice does not match original verbatim")

    raw_cands = record["candidates"]
    if not isinstance(raw_cands, list) or not (2 <= len(raw_cands) <= MAX_RANKED_ALTS):
        raise ValueError(f"candidates must contain 2..={MAX_RANKED_ALTS} entries")

    cands: list[CandidateFeature] = []
    seen_words: set[str] = set()
    prev_score = float("inf")
    for item in raw_cands:
        assert isinstance(item, dict)
        word = str(item["word"])
        low = word.lower()
        if low in seen_words:
            raise ValueError(f"Duplicate candidate word: {word}")
        seen_words.add(low)
        score = float(item["stat_score"])
        if score > prev_score:
            raise ValueError("candidates must be sorted descending by stat_score")
        prev_score = score
        gloss = item.get("gloss")
        if isinstance(gloss, str) and len(gloss) > MAX_GLOSS_CHARS:
            raise ValueError(f"gloss exceeds {MAX_GLOSS_CHARS} chars")
        cands.append(
            CandidateFeature(
                word=word,
                stat_score=score,
                edit_distance=int(item["edit_distance"]),
                phonetic_distance=int(item["phonetic_distance"]),
                qwerty_penalty=float(item["qwerty_penalty"]),
                in_core_dict=bool(item["in_core_dict"]),
                gloss=str(gloss) if gloss is not None else None,
            )
        )

    decision = evaluate_early_exit(
        original=original,
        category=str(record["category"]),
        is_oov=bool(record["is_oov"]),
        candidates=cands,
    )
    if decision.fast_exit:
        raise ValueError(
            f"Record rejected by Stage 2 quick-break exclusion ({decision.reason}, "
            f"margin={decision.margin:.3f})"
        )
    if decision.reason != record.get("gate_reason"):
        raise ValueError(
            f"gate_reason mismatch: declared={record.get('gate_reason')}, "
            f"actual={decision.reason}"
        )

    gold_id = str(record["gold_option_id"])
    valid_ids = {f"alt_{i}" for i in range(len(cands))} | {KEEP_ORIGINAL_OPTION_ID}
    if gold_id not in valid_ids:
        raise ValueError(f"Invalid gold_option_id: {gold_id}")
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

- **Design Invariants (By Construction):**
  - **Zero Quick-Break Contamination:** `validate_calibration_record()` enforces `evaluate_early_exit(...).fast_exit == False` and `len(candidates) >= 2`.
  - **Bit-Exact Prompt Serialization:** `format_safedecide_prompts()` matches `build_pill_rerank_request()` + `format_cross_encoder_input()` in `decision.rs` (em-dash `—` U+2014 separator, `|` gloss delimiter, verbatim `Question:` string).
  - **Leak-Free Splits:** Template families and target confusion pairs (e.g., all `colleague`/`collage`/`college` items, or disjoint sentence templates) are grouped by split hash so validation ECE reflects true out-of-sample generalization.
- **Behavior Near Rated Limits (Derating Zone):**
  - **Long Sentences (`> 380 tokens` with gloss):** `encode_truncated()` silently truncates past `512` tokens, which can clip the `Option:` gloss at the tail of the prompt. Synthetic sentences `SHOULD` stay within `12 to 45 words` (`<= 300 B`) so the full `Option:` line always fits inside `512` tokens.
  - **Gloss Absence (`gloss = null`):** `10% to 25%` of synthetic slates `MUST` intentionally omit glosses on one or more candidates to mirror live `dict.db` misses (proper nouns, inflected forms, neologisms).
- **Failure Modes & Fault Recovery (Beyond Limits):**
  - **Synthetic Label Bias (Always-Pick-`alt_0`):** If the generator places the gold answer at `alt_0` too often, `alpha` overfits to Stage 1's rank-1 candidate. Mitigation: at least `35%` of non-`keep_original` records `MUST` have `gold_option_id in {"alt_1", "alt_2", "alt_3", "alt_4"}` (Stage 1 wrong, Stage 1.5 rescues!).
  - **Artificial Margin Separation:** If synthetic `stat_score` values are fabricated as round numbers (`-1.0, -2.0`), `alpha` calibration will not transfer to real `lexical.rs` scores. Mitigation: run generated `(original, sentence)` pairs through Word Gremlin's real `LexicalEngine` (or the exact Stage 4.1 cost equation) to populate `stat_score` and `candidates`.
  - **Over-Clean Synthetic Prose:** Real clipboard/proofread captures contain contractions, markdown punctuation, parentheses, quotes, and technical terms. Include at least `25%` informal/technical prose registers.
- **Known Edge Cases & Trade-Offs:**
  - **INT8 Quantization Shift:** `safedecide-140m` ships as INT8 (`model_quantized.onnx`), whose raw logits shift slightly relative to FP32. All calibration forward passes `MUST` execute against the exact shipped INT8 `assets/decision_models/safedecide-140m/model.onnx` via ONNX Runtime (`ort`), not an FP32 PyTorch checkpoint.
  - **Exact Achievable ECE & Top-1 Ceiling:** Marked `TBD` until the first `N = 6,000` calibration sweep completes on `safedecide-140m` INT8.

---

## 8. Appendices

### Appendix 8.1: Normative 94-Word `HIGH_CONFUSION_WORDS` Set (`gate.rs`)

`accept`, `affect`, `allowed`, `aloud`, `altar`, `alter`, `are`, `bare`, `bear`, `brake`, `break`, `buy`, `by`, `bye`, `cite`, `collage`, `colleague`, `college`, `complement`, `compliment`, `council`, `counsel`, `desert`, `dessert`, `discreet`, `discrete`, `effect`, `elicit`, `except`, `hear`, `here`, `illicit`, `it's`, `its`, `knew`, `know`, `loose`, `lose`, `new`, `no`, `our`, `passed`, `past`, `peace`, `piece`, `plain`, `plane`, `principal`, `principle`, `right`, `rite`, `role`, `roll`, `scene`, `seam`, `seem`, `seen`, `sight`, `site`, `stair`, `stare`, `stationary`, `stationery`, `steal`, `steel`, `tail`, `tale`, `than`, `their`, `then`, `there`, `they're`, `thorough`, `threw`, `through`, `to`, `too`, `two`, `waist`, `wait`, `waste`, `weak`, `wear`, `weather`, `week`, `weight`, `where`, `whether`, `who's`, `whose`, `write`, `you're`, `your`.

### Appendix 8.2: Symbol Glossary

| Symbol | Definition | Unit |
| :--- | :--- | :--- |
| `S_stat(w)` | Stage 1 statistical score (`-cost(w)`) | score units |
| `Delta` | Statistical margin `S_stat(w_1) - S_stat(w_2)` | score units |
| `P_AI(w)` | Temperature-calibrated SafeDecide-140M softmax probability | probability `[0, 1]` |
| `T_choice` | Scalar softmax temperature for `DecisionKind::Choice` | dimensionless |
| `alpha`, `beta` | Stage 4 log-space fusion weights on `S_stat_centered` and `ln(P_AI)` | dimensionless |
| `gamma_oov`, `gamma_in_vocab` | Stage 4 conservatism penalties when `w != x` | nats |
| `tau_auto`, `tau_suggest` | Stage 4 posterior thresholds for `AutoCorrect` and `Suggest` | probability `[0, 1]` |

### Appendix 8.3: Normative References

- `SPEC-META-001` — Formal Specification Blueprint (`user:docs-technical-spec`)
- `SPEC-WG-PROOF-001` — Word Gremlin Proofread Review & Tier 1.5 Smart Ranking Specification (`docs/specs/SPEC-WG-PROOF-001.md`)
- `crates/gremlin-app/src/proofread/gate.rs` — Authoritative Stage 2 Early-Exit Margin Gate
- `crates/gremlin-app/src/proofread/decision.rs` — Authoritative `CrossEncoderAdapter`, prompt formatter, and Stage 4 `fuse_candidate_scores()`
- `crates/gremlin-app/src/lexical.rs` — Authoritative Stage 1 `CandidateFeatures` and `score_candidate()` cost function
