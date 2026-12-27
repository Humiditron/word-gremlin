# Ettin-68M GEC Track A v0.4.0 Clean-Room Training Data Specification

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-GEC-DATA-001` |
| Version | `0.4.1` |
| Status | `ACTIVE` |
| Effective Date | `2026-12-27` |
| Audience | Designers |

## Preface

This specification defines the clean-room synthetic corruption curriculum, class-balance ratios, in-place tail-slot `tag_vocab.json` surgery, tag-alignment invariants, and post-quantization calibration splits required to train `ettin-gec-int8` Revision `0.4.0` (`jhu-clsp/ettin-encoder-68m` + 5,000-tag `GECToR` head). Revision `0.4.1` rebalances Stage II and Stage III so general GEC error classes (articles, prepositions, noun number, deletions, spelling, and `<PROTECTED>` spans) retain `>= 46%` of errorful rows, replaces a full Stage 0+I rebuild with in-place tail-slot surgery (`IDs 4950..4999`) for missing confusable tags, fixes sentence-initial casing on `$REPLACE_*` tags, guards `F4_COMMA_SPLICE` against parenthetical false positives, and expands `F3_PARTICIPLE` to cover passive auxiliaries and intervening adverbs.

## Revision History

| Rev | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| 0.4.0 | 2026-12-27 | Engine Team | Initial `SPEC-META-001` blueprint for Track A `v0.4.0` targeted grammar & confusable corruption curriculum. |
| 0.4.1 | 2026-12-27 | Engine Team | Rebalanced Stage II/III (`>= 46%` general GEC errorful share), added in-place tail-slot vocab surgery (`4950..4999`), fixed `$REPLACE_*` casing contract, added finite-clause + parenthetical guards for `F4_COMMA_SPLICE`, and expanded `F3_PARTICIPLE` to passive auxiliaries and intervening adverbs. |

---

## 1. Plain-Language Summary & Scope

`ettin-gec-int8` (`v0.3.0`) achieves `70.38%` zero-shot precision on CoNLL-2014 at `15.70 ms` P50 CPU latency, but its recall on complex English syntax (`10.37%` CoNLL-2014; `2/12` on `UNIT_TEST_SPELLING_GRAMMAR.md` Test 3) and three missing contextual confusables (`complement`, `stationery`, `elicit`) is constrained by its Stage II/III synthetic corruptor and 5,000-tag vocabulary tail. This specification upgrades the Track A clean-room corruptor to balance general GEC (`48%` of Stage II / `46.7%` of Stage III errorful rows) with targeted syntax/confusable families, performs in-place tail-slot replacement (`IDs 4950..4999`) so fine-tuning resumes directly from the existing Stage I checkpoint without repeating Stage 0+I, and preserves 100% commercial clean-room provenance (`CC-BY-4.0` / `ODC-BY` / `MIT`) within the `<= 99.94 MB` ONNX bundle budget.

---

## 2. Principles, Assumptions & Non-Goals

- **Core Constraints:**
  - **Commercial Clean-Room Provenance (Track A):** Every training and calibration sentence `MUST` originate exclusively from `C4_200M` (`CC-BY-4.0` / `ODC-BY`) or `FineWeb-EDU` (`ODC-BY`). Non-commercial academic corpora (`NUCLE`, `W&I+LOCNESS`, `FCE`, `Lang-8`, `CoEdIT`) `MUST NOT` enter any training, validation, or calibration split.
  - **General GEC Floor (`>= 45%` of Errorful Rows):** General GEC classes (articles `a/an/the`, prepositions, noun number, redundant-word deletions, `$SPELL` typos, and `<PROTECTED>` spans) `MUST` occupy `>= 45%` of all corrupted rows in both Stage II and Stage III so CoNLL-2014 / real-world prose recall does not regress in favor of narrow unit-test constructions.
  - **In-Place Tail-Slot Vocabulary Surgery:** Adding missing confusable tags `MUST` preserve `tag_vocab.json` IDs `0..4949` verbatim, overwrite only tail IDs `4950..4999` (`TAIL_SLOT_COUNT = 50`), and re-initialize only rows `4950..4999` of `tag_proj.weight` and `tag_proj.bias` before resuming directly into Stage II + III (eliminating a 5.4-hour Stage 0+I retrain).
  - **Case-Inheriting `$REPLACE_*` Contract:** Lowercase `$REPLACE_<word>` tags `MUST` inherit sentence-initial capitalization from the source token at decode time (`preserve_query_casing(source_word, target)` when `target` is all-lowercase and `source_word` is Titlecase), while explicit proper-noun/acronym tags (containing uppercase characters) apply verbatim.
  - **Hard Negative Contrastive Pairing:** Every corrupted grammar, comma-splice, or confusable family `MUST` be paired in `F0_HARD_NEG` with uncorrupted clean sentences containing the *exact same syntactic construction* (including valid parenthetical `, however,` / `, therefore,`, valid `neither...nor`, valid confusables, and singular `they/their`) labeled `100% $KEEP`.
  - **Sentence-Level Distribution Parity:** Every Stage II and Stage III training example `MUST` be a single normalized sentence (`8 <= words <= 64`, `<= 128` BPE tokens), matching Word Gremlin's sentence-chunked runtime (`MAX_CHUNK_WORDS = 64`).
- **Assumptions:**
  - Dependency parsing and POS/morphology extraction run offline during dataset generation using `spaCy` (`en_core_web_sm` or `en_core_web_md`, MIT) + `lemminflect` (MIT) on `FineWeb-EDU` shard `000` (training) and disjoint shard `001` (calibration/test).
  - Model architecture (`Ettin-encoder-68m`, 19 layers, `d_model = 512`, `TAG_VOCAB_SIZE = 5000`, `21` FP32-preserved ONNX nodes) remains unchanged from `SPEC-WG-GEC-001`.
- **OUT-OF-SCOPE:**
  - **Dangling Modifiers & Full-Clause Rewrites:** Structural discourse rewrites cannot be expressed as single-pass token tags and remain the responsibility of Tier 3 **Deep Pass (LLM)**.
  - **Track B Fine-Tuning:** Fine-tuning on `W&I+LOCNESS` or `NUCLE` is excluded from production weights.
  - **32M Backbone Reduction:** Deferred until `v0.4.0` `68M` diagnostics and recall/precision targets are empirically characterized.

---

## 3. System / Signal / Data-Flow Architecture

```mermaid
flowchart LR
    A["FineWeb-EDU Shards<br/>Shard 000 (Train)<br/>Shard 001 (Cal/Test)"] --> B["Stage A: Sentence Filter<br/>NFC + ASCII Fold<br/>8 <= words <= 64"]
    B --> C["Stage B: Dependency Parse<br/>spaCy + lemminflect<br/>Clause & Head Extraction"]
    C --> D["Stage C: Balanced Corruptor<br/>48% General GEC +<br/>52% Targeted F1-F5"]
    C --> E["Stage D: Hard Negative Pool<br/>40% Identity ($KEEP)<br/>Parentheticals + Traps"]
    D --> F["Stage E: Tag-Vocab Gate<br/>Tail-Slot IDs 4950..4999<br/>R_edit <= 0.25"]
    E --> F
    F --> G["Resume Stage I Ckpt -> Stage II (650k)<br/>-> Stage III (120k) -> INT8 Cal (4k)"]
```

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Stage A & Stage B: Sentence Hygiene & Syntactic Extraction
- **Input Normalization:** Apply Unicode `NFC` recomposition and ASCII typographic folding (`’ -> '`, `“/” -> "`, `— -> -`) identically to `crates/gremlin-app/src/proofread/gec_text.rs::normalize_text`.
- **Length Bounds:** Retain sentences with `MIN_SENT_WORDS = 8` through `MAX_SENT_WORDS = 64` and `<= 128` Ettin BPE tokens; drop fragments, all-caps headers, and tables.
- **Dependency Extraction:** Parse each candidate sentence to identify finite verb heads (`VERB` / `AUX` with `Morph.VerbForm == Fin`), nominal/clausal subjects (`nsubj` / `nsubjpass` / `csubj`), passive/perfect auxiliary chains (`have/has/had/be/been/being` + `0..=2` `ADV` + `VBN`), and independent-clause semicolon boundaries (`; <conjunctive_adverb>`).

### 4.2 Stage C: Balanced 6-Family Corruption Curriculum (Stage II & Stage III)

| Family ID | Target Linguistic Phenomenon | Corruption Transform (`Clean -> Corrupted`) | Target Recovery Tag(s) | Stage II Share (100% Errorful) | Stage III Share (60% Errorful + 40% Clean) |
| :--- | :--- | :--- | :--- | ---: | ---: |
| `F6_GENERAL_GEC` | **General GEC Core:** Articles (`a/an/the`), prepositions, noun number, redundant-word deletions, `$SPELL` typos, and `<PROTECTED>` spans | Drop/swap articles & prepositions, flip simple noun number, duplicate/insert redundant function words, inject keyboard-adjacent typos (`d_edit <= 2`), splice `<PROTECTED>` adjacent to errors | `$SPELL`, `$DELETE`, `$APPEND_*`, `$REPLACE_*`, `$INFLECT_{NN,NNS}`, `$KEEP` on `<PROTECTED>` | **`48%`** | **`28%`** *(`46.7%` of errorful)* |
| `F1_LONG_SVA` | Long-distance subject-verb agreement (prepositional, parenthetical, relative clauses; collective & pluralia-tantum nouns) | Flip finite verb number (`VBZ <-> VBP`, `is <-> are`, `was <-> were`, `has <-> have`) when subject-verb distance `d_sv >= 3` or subject head is collective/plural (`flock`, `society`, `wetlands`, `data`) | `$INFLECT_VBZ`, `$INFLECT_VBP`, `$REPLACE_is/are/was/were/has/have` | `14%` | `8%` |
| `F5_CONFUSABLE` | Expanded contextual homophones & real-word confusables (`35` bidirectional pairs including `complement/compliment`, `stationery/stationary`, `elicit/illicit`, `ensure/insure`, `principle/principal`, `affect/effect`, `whether/weather`, `their/there/they're`, `its/it's`) | Substitute surface word with confusable partner; emit lowercase `$REPLACE_<low>` tag (case-inheriting at decode) | `$REPLACE_<low>` *(pinned in `tag_vocab.json`)* | `14%` | `8%` |
| `F3_PARTICIPLE` | Perfect (`have/has/had`) and passive (`be/been/being/is/are/was/were`) participles, including `0..=2` intervening adverbs (`had already driven`, `will be quickly distributed`) | Replace `VBN` with irregular `VBD` (`driven -> drove`) or base `VB` (`distributed -> distribute`, `compiled -> compile`) | `$INFLECT_VBN` | `12%` | `8%` |
| `F2_CORR_GERUND` | Correlative (`neither...nor`, `either...or`) and gerund-subject (`Sustaining ... requires`) agreement | Flip finite verb number governed by `csubj` (`VBG` head) or second conjunct of `neither...nor` / `either...or` | `$INFLECT_VBZ`, `$INFLECT_VBP`, `$REPLACE_was/were/is/are` | `6%` | `4%` |
| `F4_COMMA_SPLICE` | Conjunctive-adverb comma splices (`; otherwise` / `; therefore` / `; however` / `; moreover` / `; consequently`) **strictly between two independent finite clauses** | Verify `has_finite_verb(left) and has_finite_verb(right)` and `tokens_after_adv >= 3`, then replace `; <adv>` with `, <adv>` | `$REPLACE_;` | `6%` | `4%` |
| `F0_HARD_NEG` | **Clean Identity (`$KEEP`) with Matched Syntactic Traps** | Zero corruption (`100% $KEEP`); includes clean parenthetical `, however,` / `, therefore,`, valid long-distance SVA, valid confusable words, singular `they/their`, rare valid vocabulary, and `<PROTECTED>` technical prose | `$KEEP` (all tokens) | `0%` *(Stage II)* | **`40%`** *(Stage III)* |

### 4.3 In-Place Tail-Slot `tag_vocab.json` Surgery (Stage I Resume)
1. Load the frozen `v0.3.0` `tag_vocab.json` (`5,000` entries, IDs `0..4999`).
2. Preserve IDs `0..4949` **verbatim** (`TAG_FROZEN_PREFIX = 4950`).
3. Collect all missing target tags required by `F5_CONFUSABLE` (`<= 50` tags; confirmed missing in `v0.3.0`: `$REPLACE_complement`, `$REPLACE_stationery`, `$REPLACE_elicit`, plus any other missing partners from the `35`-pair table).
4. Assign missing tags sequentially into tail IDs `4950..4999` (`TAIL_SLOT_COUNT = 50`).
5. When loading the `v0.3.0` Stage I checkpoint for Stage II training, copy `tag_proj.weight[0:4950]` and `tag_proj.bias[0:4950]` verbatim and re-initialize **only** `tag_proj.weight[4950:5000]` (`normal(0, 0.02)`) and `tag_proj.bias[4950:5000]` (`0.0`). Resume directly into Stage II (`650k` rows) → Stage III (`120k` rows), saving ~5.4 hours of Stage 0+I compute.

### 4.4 Stage D: Hard-Negative Contrastive Sampling (`F0_HARD_NEG`)
- At least `50%` of the `40%` clean identity slice in Stage III (`20%` of total Stage III rows) `MUST` be **hard negatives** containing valid occurrences of:
  - Parenthetical conjunctive adverbs inside a single clause (e.g., `"The committee, however, approved the budget."`, `"The result, therefore, remains valid."`) so `F4_COMMA_SPLICE` never fires on valid parentheticals.
  - Valid long-distance SVA, valid `neither...nor` / gerund agreement, valid `have/be + VBN` chains, valid confusable usages (`compliment`, `stationary`, `principal`, `illicit`, `insure`), and singular `they/their`.

### 4.5 Stage 4 Post-Quantization Calibration (`SPEC-WG-EVAL-002`)
- Expand `cal_val` (`4,000` rows) and `locked_test` (`4,000` rows) from disjoint `FineWeb-EDU` shard `001`, stratified across `F6_GENERAL_GEC`, `F1–F5`, and `F0_HARD_NEG`.
- Fit `T_cal`, `keep_bias`, `min_error_probability`, `tau_auto`, and `tau_suggest` strictly on exported Selective-INT8 ONNX logits, targeting `clean_fp_rate <= 0.03` on `F0_HARD_NEG` while maximizing `F0.5`.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

| Parameter (Symbol) | Rev 0.4.1 Nominal | Min-Max (Unit) | Engineering Basis / Risk if Exceeded |
| :--- | :---: | :---: | :--- |
| `STAGE2_ROWS` (`N_s2`) | `650,000` | `500,000 to 1,000,000 rows` | Resumes from Stage I checkpoint; fits within `<= 3.5 hr` Colab L4 budget. |
| `STAGE3_ROWS` (`N_s3`) | `120,000` | `80,000 to 200,000 rows` | Final polish (`60%` errorful / `40%` clean hard negatives). |
| `GENERAL_GEC_ERRORFUL_SHARE` (`r_gen`) | `0.48` (S2) / `0.467` (S3) | `0.45 to 0.60 (ratio)` | Below `0.45`, general CoNLL-2014 article/preposition/spelling recall degrades. |
| `TAG_FROZEN_PREFIX` / `TAIL_SLOT_COUNT` | `4,950` / `50` | `4,900–4,970` / `30–100 tags` | Enables Stage I checkpoint reuse without Stage 0+I retrain. |
| `CLEAN_IDENTITY_RATIO` (`r_clean`) | `0.40` | `0.35 to 0.50 (ratio)` | Controls `clean_fp_rate <= 0.03` on native/technical prose. |
| `HARD_NEG_SHARE_OF_CLEAN` (`r_hneg`) | `0.50` | `0.40 to 0.70 (ratio)` | Prevents trigger-word and parenthetical false positives. |
| `MIN_SENT_WORDS` / `MAX_SENT_WORDS` | `8` / `64` | `5 to 64 words` | Matches runtime `MAX_CHUNK_WORDS = 64` and `<= 128` BPE tokens. |
| `MAX_INTERVENING_ADVERBS` (`A_max`) | `2` | `0 to 2 tokens` | Covers `had already driven` / `will be quickly distributed` in `F3_PARTICIPLE`. |
| `MIN_CLAUSE_TOKENS_F4` (`C_min`) | `3` | `3 to 8 tokens` | Rejects parenthetical `, however,` inside a single clause in `F4_COMMA_SPLICE`. |
| `MAX_EDITS_PER_SENT` / `MAX_EDIT_RATIO` | `3` / `0.25` | `1–3 edits` / `<= 0.25` | Preserves single-pass learnability and Stage 4 `R_edit <= 0.25` guardrail. |

---

## 6. Annotated Reference Implementation

The following deterministic Python 3.14 reference snippet implements the `F3_PARTICIPLE` (active + passive + intervening adverbs), `F4_COMMA_SPLICE` (finite-clause-guarded), and `F5_CONFUSABLE` (case-inheriting) corruption primitives matching Section 5 verbatim:

```python
from __future__ import annotations

from dataclasses import dataclass

MIN_SENT_WORDS: int = 8
MAX_SENT_WORDS: int = 64
MAX_INTERVENING_ADVERBS: int = 2
MIN_CLAUSE_TOKENS_F4: int = 3

CONFUSABLE_PAIRS: tuple[tuple[str, str], ...] = (
    ("affect", "effect"),
    ("complement", "compliment"),
    ("principle", "principal"),
    ("stationery", "stationary"),
    ("whether", "weather"),
    ("there", "their"),
    ("their", "they're"),
    ("elicit", "illicit"),
    ("ensure", "insure"),
    ("its", "it's"),
)

PERFECT_AND_PASSIVE_AUX: frozenset[str] = frozenset(
    {"have", "has", "had", "be", "been", "being", "is", "are", "was", "were"}
)

IRREGULAR_VBN_TO_CORRUPT: dict[str, str] = {
    "driven": "drove",
    "written": "wrote",
    "broken": "broke",
    "spoken": "spoke",
    "chosen": "chose",
    "taken": "took",
    "given": "gave",
    "seen": "saw",
    "gone": "went",
    "begun": "began",
    "eaten": "ate",
    "fallen": "fell",
}

CONJUNCTIVE_ADVERBS: frozenset[str] = frozenset(
    {"otherwise", "therefore", "however", "moreover", "consequently", "furthermore"}
)


@dataclass(frozen=True)
class ParsedToken:
    text: str
    tag: str  # Penn Treebank POS tag (e.g. VBN, RB, VBZ, VBP, VBD)
    lemma: str
    is_finite_verb: bool


@dataclass(frozen=True)
class CorruptedExample:
    family: str
    source_tokens: tuple[str, ...]
    target_tags: tuple[str, ...]


def validate_sentence_bounds(tokens: list[ParsedToken]) -> bool:
    return MIN_SENT_WORDS <= len(tokens) <= MAX_SENT_WORDS


def preserve_casing(template: str, replacement: str) -> str:
    if template.isupper() and len(template) > 1:
        return replacement.upper()
    if template[:1].isupper():
        return replacement[:1].upper() + replacement[1:]
    return replacement


def corrupt_participle_f3(
    tokens: list[ParsedToken], tag_vocab: frozenset[str]
) -> CorruptedExample | None:
    """Corrupts active/passive `AUX + 0..=2 ADV + VBN` into `VBD` (irregular) or `VB` (regular)."""
    if not validate_sentence_bounds(tokens) or "$INFLECT_VBN" not in tag_vocab:
        return None
    for idx, tok in enumerate(tokens):
        if tok.text.lower() not in PERFECT_AND_PASSIVE_AUX:
            continue
        adv_seen = 0
        probe = idx + 1
        while probe < len(tokens) and tokens[probe].tag == "RB" and adv_seen < MAX_INTERVENING_ADVERBS:
            adv_seen += 1
            probe += 1
        if probe >= len(tokens) or tokens[probe].tag != "VBN":
            continue
        vbn_tok = tokens[probe]
        low = vbn_tok.text.lower()
        corrupt_surface = IRREGULAR_VBN_TO_CORRUPT.get(low, vbn_tok.lemma.lower())
        if corrupt_surface == low:
            continue
        corrupted = [t.text for t in tokens]
        corrupted[probe] = preserve_casing(vbn_tok.text, corrupt_surface)
        tags = ["$KEEP"] * len(tokens)
        tags[probe] = "$INFLECT_VBN"
        return CorruptedExample("F3_PARTICIPLE", tuple(corrupted), tuple(tags))
    return None


def corrupt_comma_splice_f4(
    tokens: list[ParsedToken], tag_vocab: frozenset[str]
) -> CorruptedExample | None:
    """Corrupts `; <adv>` -> `, <adv>` strictly between two independent finite clauses."""
    if not validate_sentence_bounds(tokens) or "$REPLACE_;" not in tag_vocab:
        return None
    for idx in range(MIN_CLAUSE_TOKENS_F4, len(tokens) - MIN_CLAUSE_TOKENS_F4):
        if tokens[idx].text != ";" or tokens[idx + 1].text.lower() not in CONJUNCTIVE_ADVERBS:
            continue
        left_has_finite = any(t.is_finite_verb for t in tokens[:idx])
        right_has_finite = any(t.is_finite_verb for t in tokens[idx + 2 :])
        # Reject parenthetical `, however,` where the adverb is immediately followed by a comma without a right clause.
        if not (left_has_finite and right_has_finite):
            continue
        corrupted = [t.text for t in tokens]
        corrupted[idx] = ","
        tags = ["$KEEP"] * len(tokens)
        tags[idx] = "$REPLACE_;"
        return CorruptedExample("F4_COMMA_SPLICE", tuple(corrupted), tuple(tags))
    return None


def corrupt_confusable_f5(
    tokens: list[ParsedToken], tag_vocab: frozenset[str]
) -> CorruptedExample | None:
    """Substitutes one clean confusable word; emits lowercase `$REPLACE_<low>` (case-inheriting at decode)."""
    if not validate_sentence_bounds(tokens):
        return None
    lookup: dict[str, str] = {}
    for a, b in CONFUSABLE_PAIRS:
        lookup[a] = b
        lookup[b] = a
    for idx, tok in enumerate(tokens):
        low = tok.text.lower()
        partner = lookup.get(low)
        # Runtime decoder applies preserve_query_casing(source, target) for lowercase $REPLACE_* tags.
        tag = f"$REPLACE_{low}"
        if partner is not None and tag in tag_vocab:
            corrupted = [t.text for t in tokens]
            corrupted[idx] = preserve_casing(tok.text, partner)
            tags = ["$KEEP"] * len(tokens)
            tags[idx] = tag
            return CorruptedExample("F5_CONFUSABLE", tuple(corrupted), tuple(tags))
    return None
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

- **Design Invariants by Construction:**
  - **Zero Leakage:** Training (`shard 000`) and calibration/evaluation (`shard 001`) are strictly disjoint at the document-shard level and deduplicated by normalized sentence SHA-256.
  - **1-Pass Tag Closure & Tail-Slot Compatibility:** Every non-`$KEEP` tag exists in `tag_vocab.json` (`0..4949` frozen + `4950..4999` tail-slot surgery), preserving `TAG_VOCAB_SIZE = 5000` and drop-in compatibility with `wg-gec-worker.exe`.
  - **Runtime Case-Inheriting Decode Synchronization:** `crates/gremlin-app/src/proofread/gec_text.rs::decode_gec_tag` `MUST` apply `preserve_query_casing(word, target)` on all-lowercase `$REPLACE_<target>` tags so sentence-initial `"Their" -> "$REPLACE_there"` decodes to `"There"` rather than `"there"`.
- **Known Limitations & Honest `TBD` Disclosures:**
  - **Measured `v0.3.0` `tag_vocab.json` Audit:** Confirmed `$REPLACE_affect`, `$REPLACE_principle`, `$REPLACE_whether`, `$REPLACE_there`, `$REPLACE_their`, `$REPLACE_its`, `$REPLACE_ensure`, `$REPLACE_;`, `$INFLECT_VBN`, `$INFLECT_VBZ`, and `$INFLECT_VBP` are **PRESENT**, while `$REPLACE_complement`, `$REPLACE_stationery`, and `$REPLACE_elicit` are **MISSING** and targeted for tail-slot surgery (`4950..4999`).
  - **Post-Training `v0.4.0` CoNLL-2014 `F0.5` and Test 3 Recall:** `TBD` (must be measured empirically after Stage II+III training and INT8 quantization).

---

## 8. Appendices

### Appendix A — Normative References
- `docs/specs/SPEC-WG-GEC-001.md` — Ettin-68M GEC System Architecture & Track A/B Licensing Policy.
- `docs/specs/SPEC-WG-GEC-IMPL-001.md` — Tensor Contracts, Tag Decoding & `wg-gec-worker` IPC Framing.
- `docs/UNIT_TEST_SPELLING_GRAMMAR.md` — 5-Passage Held-Out Regression Suite (Lexical, Contextual, Grammar, Code/Prose, Mixed).
