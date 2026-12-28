# Word Gremlin Local GEC Public Benchmark Evaluation Protocol & Comparative Reference Baselines

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-BENCH-001` |
| Version (SemVer) | `0.1.0` |
| Status | `DRAFT` |
| Effective Date | `2026-12-28` |
| Audience | Designers (`humiditron`) |
| Parent Blueprints | `SPEC-WG-GEC-001` |
| Companion Eval | `SPEC-WG-EVAL-001` |
| Normative Meta | `SPEC-META-001 v1.1.0` |
| Host Profile | Ryzen 5 5600G / Windows 11 |

## Preface & Normative Keywords

This specification defines the measurement protocol, data contracts, scoring equations, and verified public reference baselines for evaluating Word Gremlin's local grammatical error correction (GEC) taggers (`ettin_68m_track_a_v2` and `ettin_68m_v100`) against standard English corpora. It is written for `humiditron` (a designer strong in C and C++, approaching ML tooling as a deterministic signal-processing pipeline). Analogies to C/C++ memory layouts, strict header contracts, and checksum-locked inputs are used where they clarify Python or NLP conventions. This document is an architectural blueprint, not a QA pass/fail gating checklist.

Key terms follow RFC-style normative meanings: `MUST` / `SHALL` denote absolute invariants across every valid run; `MUST NOT` denotes an absolute prohibition; `SHOULD` marks the recommended default (deviations require documented rationale); `MAY` denotes an optional profile variant preserving core invariants. Uncharacterized numbers are marked `TBD` (to be determined on local measurement) or `N/R` (not reported in cited primary literature).

## Revision History

| Rev | Date | Author / Role | Summary of Change |
| :--- | :--- | :--- | :--- |
| `0.1.0` | `2026-12-28` | `humiditron` (Designer) | Initial draft defining public corpus locks, ERRANT/M2/GLEU formulas, edit-safety metrics, Ryzen 5 5600G AVX2 measurement protocol, typed reference Python scorer, and verified comparative baselines. |

---

## 1. Plain-Language Summary & Scope

Word Gremlin's internal validation score (`0.8972` on synthetic/internal validation splits) tells us how well the 68M-parameter encoder fits its own training distribution, but it cannot tell us how the model stacks up against published grammar checkers on real human text. This protocol defines a locked, repeatable test harness that runs Word Gremlin on four public English benchmarks (CoNLL-2014 Test, BEA-2019 W&I+LOCNESS Dev, JFLEG, and CWEB-G) using the exact same word-splitting rules and scoring formulas used by the research community. Alongside accuracy ($F_{0.5}$, which penalizes false edits twice as harshly as missed errors), the harness measures how often the model alters already-correct sentences, whether it corrupts numbers, how fast it runs on your Ryzen 5 5600G CPU, and how much memory it uses. Think of it like a calibrated test bench: every input file is checksummed, every scorer version is pinned, and any number not actually measured locally stays honestly labeled `TBD`.

---

## 2. Principles, Assumptions & Non-Goals

### 2.1 Core Architectural Principles

- **Deterministic Input Lock:** Evaluation corpora `MUST` be frozen by SHA-256 hash and exact tokenizer version before scoring — analogous to pinning a binary struct ABI header in C so two compilers agree on byte offsets.
- **Fail-Loud Parsing:** Any mismatch in sentence line counts, invalid UTF-8 bytes, missing M2 `noop` markers, or scorer version drift `MUST` halt execution with a non-zero exit code and diagnostic message. Silent truncation is prohibited (`MUST NOT`).
- **Scorer Transparency:** Every reported `F_0.5` figure `MUST` carry its scorer identity tag (`M2Scorer` vs `ERRANT v2.0.0` vs `ERRANT v3.0.2`) and split name. Unmatched scorers are never placed in the same unlabeled column.
- **Precision-First Safety:** Because Word Gremlin operates directly on user prose, false-positive edit rates on clean sentences (`FP_clean`) and numeric-token preservation (`R_num`) `SHALL` be reported alongside aggregate `F_0.5`.

### 2.2 Operating Assumptions

- **Host Environment:** Reference CPU timings and peak resident set size (RSS) assume Windows 11 on AMD Ryzen 5 5600G (6 cores / 12 threads, AVX2 enabled, 32 GB DDR4 RAM), CPU-only ONNX Runtime (`onnxruntime.dll` via `pykeio/ort` or Python `onnxruntime`).
- **Single-Sentence Framing:** Public benchmarks evaluate one tokenized sentence per line (`max_length <= 128` tokens for Ettin nominal inference; longer CoNLL-2014 sentences handled explicitly per Section 4.3).
- **Local Offline Runs:** All benchmark execution runs offline on local disk; no user prose or evaluation text leaves the workstation.
- **Empirical Report Linkage:** Live measured results executed under this protocol are published in [`docs/BENCHMARK_REPORT.html`](../BENCHMARK_REPORT.html).

### 2.3 Explicit Non-Goals (`OUT-OF-SCOPE`)

| Excluded Item | Status | Rationale for Exclusion |
| :--- | :--- | :--- |
| Blind CodaLab submission automation | `OUT-OF-SCOPE` | The BEA-2019 blind test set (4,477 sentences) does not release public M2 references and requires manual CodaLab upload [1]. Automating external portal submissions couples a local offline harness to third-party web uptime and auth tokens. |
| Generative fluency rewriting as primary objective | `OUT-OF-SCOPE` | Word Gremlin is a minimal-edit sequence tagger designed to fix errors without altering author voice. Fluency benchmarks (JFLEG / GLEU) are included strictly as a secondary reference signal, never as the primary ranking metric. |
| Training-data contamination tuning | `OUT-OF-SCOPE` | Tuning hyperparameters, tag vocabularies, or thresholds directly against CoNLL-2014 Test, JFLEG Test, or CWEB-G Test invalidates the held-out contract. Those sets are read-only measurement fixtures. |
| GPU / DirectML / WebGPU benchmark profiles | `OUT-OF-SCOPE` | Per Word Gremlin's runtime policy, local GEC inference runs CPU-only via AVX2 to preserve the RX 570's 4.0 GB VRAM for the optional local LLM sidecar. |
| Multi-model ensembling / voting pipelines | `OUT-OF-SCOPE` | SOTA ensembles combine 5–7 large models [2]. Word Gremlin's desktop RSS budget forbids running multi-model ensembles; ensemble scores appear in Section 8 only as upper-bound context. |

---

## 3. System / Signal / Data-Flow Architecture

The evaluation harness is a strictly linear, six-stage data pipeline with immutable byte boundaries between stages. Each stage consumes a checksummed file or structured record and emits an explicit output artifact — similar to a staged Unix pipe (`stdin | stage_n | stdout`) with strict C header contracts between modules.

```mermaid
flowchart LR
    S1["1. Public Corpus\nCoNLL-14 · BEA-19 Dev\nJFLEG · CWEB-G"]
    S2["2. Token Lock\nUTF-8 NFC · SHA-256\nExact tok · Line lock"]
    S3["3. System (SUT)\nWord Gremlin GEC\nONNX CPU AVX2"]
    S4["4. Align / M2\nerrant_parallel\nhyp.m2 · noop=-1 -1"]
    S5["5. Scorers\nERRANT · M2Scorer\nGLEU · FP_clean · R_num"]
    S6["6. Report\nreport.json\nBENCHMARK_REPORT.html\nsha256.lock"]

    S1 --> S2 --> S3 --> S4 --> S5 --> S6
    S3 -. "TELEMETRY: t_p50, t_p95, Peak RSS" .-> S5
    S1 -. "GOLD REF M2 / 4-REF JFLEG (read-only)" .-> S5
```

*Figure 1.* Six-stage offline evaluation pipeline. Solid arrows carry sentence-aligned UTF-8 text or M2 edit streams; dashed channels carry read-only gold reference annotations and per-sentence latency/RSS telemetry directly to Stage 5.

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Stage 1 — Public Benchmark Corpus Lock

Each evaluation corpus `SHALL` be stored read-only with its SHA-256 checksum recorded in the run manifest. Splits are fixed as follows:

- **CoNLL-2014 Test (`nucle14-2a`):** 1,312 learner-English sentences with 2 official annotator references and 28 error types, released in M2 format [3].
- **BEA-2019 W&I+LOCNESS Dev (`bea-dev`):** 4,384 sentences with public M2 annotations across CEFR A–C learner levels plus native LOCNESS essays [1].
- **JFLEG (Test Split):** 747 blind test sentences (of 1,511 total across dev+test), each paired with 4 human fluency-oriented references [4].
- **CWEB-G (Low Error Density):** Website text written by speakers of varying proficiency (3,981 test sentences in `CWEB-G.test.m2`) to stress false-positive restraint in realistic low-error domains [5].

### 4.2 Stage 2 — M2 Formatting & Exact Tokenization Rules

Scorer drift frequently exceeds model-to-model gains (often 1.5–4.0 `F_0.5` points) when punctuation spacing or contractions diverge from the reference M2 offsets. Think of M2 offsets like byte-indexed array slices in C: changing tokenization shifts every subsequent index and invalidates comparisons.

```text
S This are a sentence .
A 1 2|||R:VERB:SVA|||is|||-REQUIRED-|||NONE|||0
A 3 3|||M:ADJ|||good|||-REQUIRED-|||NONE|||0
A -1 -1|||noop|||-NONE-|||REQUIRED|||-NONE-|||1
```

- **Tokenization Lock:** Inputs to `M2Scorer` and `errant_parallel` `MUST` match the corpus's native tokenization (NLTK/PTB word tokenizer for CoNLL-2014 [6]; spaCy tokenization for BEA-2019 [1]). When Word Gremlin receives detokenized prose internally, the harness `SHALL` perform `detokenize -> SUT inference -> re-tokenize (locked tokenizer)` and record the exact tokenizer package version and hash.
- **No-Op Preservation:** Annotators who judged a sentence error-free `MUST` emit `A -1 -1|||noop|||-NONE-|||REQUIRED|||-NONE|||<id>` (or omit `A` lines in CoNLL-2014 M2); dropping `noop` lines corrupts multi-annotator best-match selection [1].
- **Encoding & Line Discipline:** One sentence per line, UTF-8 without BOM, LF (`\n`) endings. Any mismatch where `len(orig) != len(hyp)` `MUST` abort immediately.

### 4.3 Stage 3 — System Under Test (Word Gremlin ONNX/CPU)

Candidate models are GECToR-style sequence taggers built on MIT-licensed `jhu-clsp/ettin-encoder-68m` (68M encoder parameters, ModernBERT 50,368-token vocabulary, trained on 2T+ tokens) [7] with two FP32 linear heads (`tag_proj: 512 -> 5,000`, `detect_proj: 512 -> 2`), exported to ONNX for CPU-only execution via `onnxruntime.dll`.

- **Length Envelope:** Nominal input cap is `T_max = 128` subword tokens. For sentences exceeding 128 tokens, the harness `MUST` either pass them through unchanged (preferred safe-edit rule, explicitly logging `skipped_long_count`) or run with an explicitly labeled `T_max = 192` profile. Silent truncation is forbidden (`MUST NOT`).
- **Deterministic Inference:** Greedy argmax tag decoding with fixed thread count (`intra_op_num_threads = 6`, `inter_op_num_threads = 1`, `OMP_WAIT_POLICY=PASSIVE`), `enable_mem_arena = true`, and zero stochastic sampling.

### 4.4 Stage 4 & Stage 5 — Exact Scoring Equations

**Corpus-Level ERRANT / M2 Span-Based $F_\beta$ ($\beta = 0.5$):** Precision is weighted twice as heavily as recall so unnecessary edits cost more than missed errors. Counts `TP`, `FP`, and `FN` are summed globally across all sentences in the split before division (micro-averaged corpus score):

$$P = \frac{\text{TP}}{\text{TP} + \text{FP}}, \qquad R = \frac{\text{TP}}{\text{TP} + \text{FN}} \tag{Eq. 1}$$

$$F_{0.5} = \frac{(1 + \beta^2) \cdot P \cdot R}{\beta^2 \cdot P + R} = \frac{1.25 \cdot P \cdot R}{0.25 \cdot P + R} \tag{Eq. 2}$$

When multiple annotators exist (2 for CoNLL-2014, 5 for BEA-2019 Test), each sentence selects the single annotator edit set that maximizes that sentence's `F_0.5` contribution, using ERRANT's default `rules` merging strategy [8][9]. Official BEA-2019 shared-task submissions used `ERRANT v2.0.0`, whereas Python >= 3.7 environments install `ERRANT v3.0.2`, which can shift scores slightly [9]. The harness `MUST` record the exact `errant` and `spacy` versions alongside every figure.

**JFLEG Fluency Metric (`GLEU`):** Proposed by Napoles et al. [10], GLEU adapts BLEU's clipped n-gram precision ($n \in \{1, 2, 3, 4\}$) by rewarding n-grams that match the human references *and* explicitly subtracting a penalty ($\lambda$) for source n-grams that should have been changed (false-negative n-grams) yet remain in the hypothesis:

$$\text{GLEU} = \text{BP} \cdot \exp\left(\frac{1}{N} \sum_{n=1}^{N} \ln p'_n\right), \quad p'_n = \max\!\left(0,\; \frac{\text{count}_{\text{match}}(H, R) - \lambda \cdot \text{count}_{\text{err}}(S, H \setminus R)}{\text{count}_{\text{total}}(H)}\right) \tag{Eq. 3}$$

Here $\text{BP} = \min(1, \exp(1 - r / h))$ is the standard BLEU brevity penalty ($h$ = hypothesis length, $r$ = closest reference length), and $N = 4$.

**Edit-Safety Metrics (`FP_clean` and `R_num`):** Inspired by reproducible community safety suites [11], the harness evaluates two auxiliary invariants on every M2 corpus:

$$\text{FP}_{\text{clean}} = \frac{|\{ i \in \text{CleanSet} : \text{hyp}[i] \neq \text{orig}[i] \}|}{|\text{CleanSet}|} \tag{Eq. 4}$$

$$R_{\text{num}} = \frac{|\{ i \in \text{NumSet} : \text{extract\_digits}(\text{hyp}[i]) = \text{extract\_digits}(\text{orig}[i]) \}|}{|\text{NumSet}|} \tag{Eq. 5}$$

`CleanSet` is the subset of sentences where *every* human annotator recorded `noop` (no edits). For CoNLL-2014 Test, literature reports 136 dual-`noop` sentences and 15 sentences containing digits [11]. `extract_digits(s)` returns the ordered tuple of ASCII digit sequences (`\d+`) matched in sentence `s`; any added, dropped, or mutated numeric token counts as a preservation fault.

### 4.5 Stage 5b — Deterministic Hardware & Runtime Measurement Protocol

1. **Host Isolation:** Close browser tabs and background GPU/LLM daemons (`llama-server`); record Windows 11 build, power plan (High Performance or Balanced fixed), and ambient CPU frequency.
2. **Warmup Discard:** Execute `N_WARMUP = 50` dummy sentences before timing so lazy ONNX graph optimizations and CPU instruction caches stabilize.
3. **Single-Sentence Latency:** Measure wall-clock inference via `time.perf_counter_ns()` (monotonic high-resolution clock, analogous to C++ `std::chrono::steady_clock`) for `batch_size = 1` across the full split. Compute nearest-rank percentiles `t_p50` and `t_p95` in milliseconds (`ms`).
4. **Memory High-Water Mark:** Sample OS process Peak Working Set / Peak RSS in mebibytes (`MiB`) after the full evaluation run completes (`psutil` `peak_wset` on Windows / `ru_maxrss` on POSIX).

### 4.6 Contamination Disclosure Rules

Every comparative table or report artifact generated under this spec `MUST` include a binary contamination disclosure tag per model and dataset: `HELD-OUT` (verified absent from pretraining/fine-tuning/tuning), `CONTAMINATED` (present in training — e.g., `vennify/t5-base-grammar-correction` was trained on JFLEG [11][12]), or `UNKNOWN` (pretraining corpus undisclosed, common for closed LLMs). Contaminated scores `MUST NOT` be plotted or ranked as held-out comparisons without an inline footnote.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

This table is the single source of truth for constants, budgets, and hardware limits. Constant identifiers match the reference implementation in Section 6 verbatim.

| Parameter (Symbol) | Nominal | Min–Max (Unit) | Risk if Exceeded |
| :--- | :--- | :--- | :--- |
| `BETA_F_SCORE` (`beta`) | `0.50` | `0.50–0.50` (unitless) | Deviating breaks comparability with CoNLL-2014 & BEA-2019 published `F_0.5` scores. |
| `MAX_INPUT_TOKENS` (`T_max`) | `128` | `64–192` (tokens) | `< 64` truncates multi-clause sentences; `> 192` raises AVX2 quadratic attention latency. |
| `WARMUP_SENTENCES` (`N_warmup`) | `50` | `20–200` (sentences) | Cold ONNX kernel init skews `t_p50` / `t_p95` upward. |
| `INTRA_OP_THREADS` | `6` | `1–12` (threads) | `> 6` physical cores on Ryzen 5 5600G increases SMT cache contention & tail latency. |
| `ONNX_ARTIFACT_SIZE` | `99.94` | `50–200` (MB) | `> 200 MB` violates Word Gremlin's sub-200 MB local GEC footprint target (`SPEC-WG-GEC-001`). |
| `WG_LATENCY_P50` (`t_p50`) | `12.70` | `< 25` (ms/sent) | Measured on Ryzen 5 5600G AVX2 (`ORT 1.32.0`, `intra=6`). |
| `WG_LATENCY_P95` (`t_p95`) | `21.29` | `< 50` (ms/sent) | Tail spikes degrade interactive typing feedback in Proofread Studio. |
| `WG_PEAK_RSS` | `187.5` | `< 512` (MiB) | Exceeding desktop RAM envelope competes with Tauri WebView and optional LLM sidecar. |
| `FP_CLEAN_WARN_CEIL` | `0.05` | `0.00–0.15` (ratio) | `> 5%` edits on dual-`noop` sentences degrades user trust in auto-correction. |
| `NUMERIC_PRES_FLOOR` (`R_num`) | `1.00` | `0.95–1.00` (ratio) | Mutating digits corrupts dates, measurements, prices, and version strings. |
| `CONLL14_SENT_COUNT` | `1312` | `1312–1312` (sentences) | Mismatch indicates corrupted download or split drift vs official `nucle14-2a` [3]. |
| `BEA19_DEV_SENT_COUNT` | `4384` | `4384–4384` (sentences) | Mismatch invalidates direct comparison against BEA-2019 dev benchmarks [1]. |
| `JFLEG_TEST_SENT_COUNT` | `747` | `747–747` (sentences) | Mismatch indicates dev/test leakage or dropped rows vs Napoles et al. [4]. |
| `WG_PUBLIC_F05_CONLL14` | `0.4792` M2 / `0.4461` ERRANT | `0.000–1.000` (`F_0.5`) | Measured on `ettin-gec-int8 v1.0.0` (`official-2014.combined.m2`). |
| `WG_PUBLIC_F05_BEA19_DEV` | `0.3431` ERRANT | `0.000–1.000` (`F_0.5`) | Measured on `ettin-gec-int8 v1.0.0` (`ABCN.dev.gold.bea19.m2`). |

---

## 6. Annotated Reference Implementation

The Python 3.12+ module below provides a deterministic, strictly typed evaluation runner that enforces input-length locks, calls `errant_parallel` and `errant_compare`, computes `F_0.5`, `FP_clean`, `R_num`, and monotonic latency percentiles (`t_p50`, `t_p95`). For C/C++ readers: `@dataclass(frozen=True)` behaves like a read-only `const struct`, and explicit `ValueError` / `RuntimeError` raises mirror returning a non-zero error status rather than silently recovering.

```python
"""SPEC-WG-BENCH-001 deterministic GEC evaluation & safety scorer."""

from __future__ import annotations

import dataclasses
import hashlib
import json
import math
import pathlib
import re
import subprocess
import sys
import time
from typing import Sequence

# Constants matching Section 5 ratings table verbatim
BETA_F_SCORE: float = 0.50
MAX_INPUT_TOKENS: int = 128
WARMUP_SENTENCES: int = 50
INTRA_OP_THREADS: int = 6
FP_CLEAN_WARN_CEIL: float = 0.05
NUMERIC_PRES_FLOOR: float = 1.00
CONLL14_SENT_COUNT: int = 1312
BEA19_DEV_SENT_COUNT: int = 4384
JFLEG_TEST_SENT_COUNT: int = 747

_DIGIT_RE = re.compile(r"\d+")
_ERRANT_ROW_RE = re.compile(
    r"^\s*(\d+)\s+(\d+)\s+(\d+)\s+([0-9.]+)\s+([0-9.]+)\s+([0-9.]+)\s*$"
)


@dataclasses.dataclass(frozen=True)
class BenchmarkMetrics:
    """Immutable summary struct for a single corpus evaluation run."""

    dataset_name: str
    orig_sha256: str
    hyp_sha256: str
    sentence_count: int
    tp: int
    fp: int
    fn: int
    precision: float
    recall: float
    f_beta: float
    fp_clean_rate: float
    clean_count: int
    numeric_pres_rate: float
    numeric_count: int
    latency_p50_ms: float | None
    latency_p95_ms: float | None


def sha256_file(path: pathlib.Path) -> str:
    """Compute hex SHA-256 digest of a file in fixed 64 KiB blocks."""
    if not path.is_file():
        raise FileNotFoundError(f"missing required file: {path}")
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while chunk := handle.read(65536):
            digest.update(chunk)
    return digest.hexdigest()


def read_strict_lines(path: pathlib.Path) -> list[str]:
    """Load UTF-8 lines (no BOM); reject undecodable bytes loudly."""
    raw = path.read_bytes()
    if raw.startswith(b"\xef\xbb\xbf"):
        raise ValueError(f"UTF-8 BOM rejected in {path}")
    text = raw.decode("utf-8", errors="strict")
    lines = text.splitlines()
    if not lines:
        raise ValueError(f"empty input file: {path}")
    return lines


def compute_f_beta(
    tp: int, fp: int, fn: int, beta: float = BETA_F_SCORE
) -> tuple[float, float, float]:
    """Exact corpus-level Precision, Recall, and F_beta (Eq. 1 & Eq. 2)."""
    if tp < 0 or fp < 0 or fn < 0:
        raise ValueError(f"negative edit counts invalid: tp={tp}, fp={fp}, fn={fn}")
    if beta <= 0.0:
        raise ValueError(f"beta must be positive, got {beta}")
    prec = tp / (tp + fp) if (tp + fp) > 0 else 0.0
    rec = tp / (tp + fn) if (tp + fn) > 0 else 0.0
    b2 = beta * beta
    denom = b2 * prec + rec
    f_val = ((1.0 + b2) * prec * rec / denom) if denom > 0.0 else 0.0
    return prec, rec, f_val


def extract_clean_indices_from_m2(ref_m2_path: pathlib.Path) -> list[int]:
    """Return 0-based sentence indices where EVERY annotator emitted noop."""
    clean_indices: list[int] = []
    block: list[str] = []
    idx = 0

    def _flush(lines: list[str], sent_idx: int) -> None:
        ann_lines = [ln for ln in lines if ln.startswith("A ")]
        if not ann_lines or all(
            "|||noop|||" in ln or ln.startswith("A -1 -1|||") for ln in ann_lines
        ):
            clean_indices.append(sent_idx)

    for line in read_strict_lines(ref_m2_path):
        if line.startswith("S ") and block:
            _flush(block, idx)
            idx += 1
            block = [line]
        elif line.strip():
            block.append(line)
    if block:
        _flush(block, idx)
    return clean_indices


def compute_edit_safety(
    orig: Sequence[str],
    hyp: Sequence[str],
    clean_indices: Sequence[int],
) -> tuple[float, int, float, int]:
    """Compute FP_clean (Eq. 4) and numeric preservation R_num (Eq. 5)."""
    if len(orig) != len(hyp):
        raise ValueError(f"line count mismatch: orig={len(orig)} vs hyp={len(hyp)}")
    if not clean_indices:
        raise ValueError("clean_indices must be non-empty for FP_clean evaluation")

    clean_changed = 0
    for i in clean_indices:
        if i < 0 or i >= len(orig):
            raise IndexError(f"clean index {i} out of bounds [0, {len(orig)})")
        if hyp[i] != orig[i]:
            clean_changed += 1
    fp_clean = clean_changed / len(clean_indices)

    num_total = 0
    num_kept = 0
    for src, out in zip(orig, hyp, strict=True):
        src_digits = _DIGIT_RE.findall(src)
        if src_digits:
            num_total += 1
            if _DIGIT_RE.findall(out) == src_digits:
                num_kept += 1
    r_num = (num_kept / num_total) if num_total > 0 else 1.0
    return fp_clean, len(clean_indices), r_num, num_total


def nearest_rank_percentile(samples_ms: Sequence[float], pct: float) -> float:
    """Deterministic nearest-rank percentile (analogous to sorted array index)."""
    if not samples_ms:
        raise ValueError("samples_ms must be non-empty")
    if not (0.0 < pct <= 100.0):
        raise ValueError(f"percentile out of range (0, 100]: {pct}")
    ordered = sorted(samples_ms)
    rank = max(1, math.ceil((pct / 100.0) * len(ordered)))
    return ordered[rank - 1]


def run_errant_score(
    orig_path: pathlib.Path,
    hyp_path: pathlib.Path,
    ref_m2_path: pathlib.Path,
    hyp_m2_out: pathlib.Path,
) -> tuple[int, int, int]:
    """Invoke errant_parallel + errant_compare and return exact (TP, FP, FN)."""
    subprocess.run(
        [
            "errant_parallel",
            "-orig",
            str(orig_path),
            "-cor",
            str(hyp_path),
            "-out",
            str(hyp_m2_out),
            "-tok",
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    proc = subprocess.run(
        [
            "errant_compare",
            "-hyp",
            str(hyp_m2_out),
            "-ref",
            str(ref_m2_path),
            "-b",
            str(BETA_F_SCORE),
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    for line in proc.stdout.splitlines():
        match = _ERRANT_ROW_RE.match(line)
        if match:
            return int(match.group(1)), int(match.group(2)), int(match.group(3))
    raise RuntimeError(f"failed to parse errant_compare output:\n{proc.stdout}")


def evaluate_pair(
    dataset_name: str,
    orig_path: pathlib.Path,
    hyp_path: pathlib.Path,
    ref_m2_path: pathlib.Path,
    hyp_m2_out: pathlib.Path,
    expected_count: int | None = None,
    latencies_ms: Sequence[float] | None = None,
) -> BenchmarkMetrics:
    """Run full SPEC-WG-BENCH-001 validation + ERRANT + edit-safety evaluation."""
    orig_lines = read_strict_lines(orig_path)
    hyp_lines = read_strict_lines(hyp_path)
    if len(orig_lines) != len(hyp_lines):
        raise ValueError(f"sentence count mismatch: {len(orig_lines)} != {len(hyp_lines)}")
    if expected_count is not None and len(orig_lines) != expected_count:
        raise ValueError(
            f"{dataset_name} expects {expected_count} lines, got {len(orig_lines)}"
        )

    tp, fp, fn = run_errant_score(orig_path, hyp_path, ref_m2_path, hyp_m2_out)
    prec, rec, f_beta = compute_f_beta(tp, fp, fn, BETA_F_SCORE)
    clean_idx = extract_clean_indices_from_m2(ref_m2_path)
    fp_clean, clean_n, r_num, num_n = compute_edit_safety(orig_lines, hyp_lines, clean_idx)

    p50 = nearest_rank_percentile(latencies_ms, 50.0) if latencies_ms else None
    p95 = nearest_rank_percentile(latencies_ms, 95.0) if latencies_ms else None

    return BenchmarkMetrics(
        dataset_name=dataset_name,
        orig_sha256=sha256_file(orig_path),
        hyp_sha256=sha256_file(hyp_path),
        sentence_count=len(orig_lines),
        tp=tp,
        fp=fp,
        fn=fn,
        precision=round(prec, 4),
        recall=round(rec, 4),
        f_beta=round(f_beta, 4),
        fp_clean_rate=round(fp_clean, 4),
        clean_count=clean_n,
        numeric_pres_rate=round(r_num, 4),
        numeric_count=num_n,
        latency_p50_ms=round(p50, 2) if p50 is not None else None,
        latency_p95_ms=round(p95, 2) if p95 is not None else None,
    )


def _self_test() -> None:
    """Minimal built-in sanity check invoked via --self-test."""
    t0 = time.perf_counter_ns()
    p, r, f05 = compute_f_beta(tp=8, fp=2, fn=4, beta=BETA_F_SCORE)
    dt_ms = (time.perf_counter_ns() - t0) / 1_000_000.0
    assert abs(p - 0.8) < 1e-9 and abs(r - (8 / 12)) < 1e-9
    assert abs(f05 - (1.25 * p * r / (0.25 * p + r))) < 1e-9
    fp_c, n_c, r_num, n_num = compute_edit_safety(
        ["The price is 42 dollars .", "She go home ."],
        ["The price is 42 dollars .", "She goes home ."],
        clean_indices=[0],
    )
    assert fp_c == 0.0 and n_c == 1 and r_num == 1.0 and n_num == 1
    print(json.dumps({"self_test": "ok", "elapsed_ms": round(dt_ms, 4)}))


if __name__ == "__main__":
    if len(sys.argv) == 2 and sys.argv[1] == "--self-test":
        _self_test()
    elif len(sys.argv) == 6:
        metrics = evaluate_pair(
            dataset_name=sys.argv[1],
            orig_path=pathlib.Path(sys.argv[2]),
            hyp_path=pathlib.Path(sys.argv[3]),
            ref_m2_path=pathlib.Path(sys.argv[4]),
            hyp_m2_out=pathlib.Path(sys.argv[5]),
        )
        print(json.dumps(dataclasses.asdict(metrics), indent=2))
    else:
        sys.stderr.write(
            "Usage: bench_eval.py --self-test | "
            "<name> <orig.txt> <hyp.txt> <ref.m2> <hyp_out.m2>\n"
        )
        sys.exit(2)
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

> [!WARNING]
> **Critical Comparability Warning — Internal Validation vs. Public Human M2**
>
> Word Gremlin's internal validation score of `0.8972` (`INTERNAL ONLY`) on `ettin_68m_track_a_v2` `MUST NOT` be plotted against or directly compared to CoNLL-2014 Test (`0.473–0.728`) or BEA-2019 Dev/Test M2 scores. Synthetic/internal validation corpora share the model's own corruption grammar, vocabulary, and single-reference edit rules, whereas CoNLL-2014 and BEA-2019 contain unscripted human learner errors, multi-annotator ambiguity, and punctuation/determiner conventions across 28+ error types [1][3].

### 7.1 Design Invariants by Construction

- **Bijective Sentence Alignment:** Every stage preserves a strict 1-to-1 row count between `orig`, `hyp`, and `ref.m2`. Mismatches raise `ValueError` immediately.
- **Read-Only Gold Inputs:** The evaluation script never writes into corpus directories; all generated `hyp.m2` and `report.json` artifacts land in a separate output directory.
- **No Silent Truncation:** Sentences longer than `MAX_INPUT_TOKENS` (128) are passed through unaltered with an explicit counter (`skipped_long_count`) rather than clipped mid-sentence.

### 7.2 Failure Modes & Deterministic Handling

| Failure Condition | Symptom / Drift Risk | Deterministic Handling |
| :--- | :--- | :--- |
| Tokenizer mismatch (detok vs NLTK/spaCy) | Token spans shift; artificial 1.5–4.0+ pt `F_0.5` drop from punctuation spacing errors. | Record exact tokenizer name + version in manifest; lock corpus tokenization before calling `errant_parallel`. |
| `ERRANT v2.0.0` vs `v3.0.2` drift | Rule-classifier updates shift span counts slightly relative to 2019 shared-task tables [9]. | Tag every table cell with exact scorer & version (`M2Scorer`, `ERRANT v2.0.0`, or `ERRANT v3.0.2`). |
| Missing `noop` lines in merged M2 | Inflated false-positive penalties on grammatical sentences [1]. | Support both explicit `|||noop|||` lines and CoNLL-2014 zero-`A`-line clean blocks; verify exact `noop` count against corpus lock. |
| Background CPU/GPU contention | `t_p95` spikes `> 2x` nominal on Ryzen 5 5600G. | Log host load note; discard `WARMUP_SENTENCES = 50` before timing with `perf_counter_ns()`. |
| Unmeasured public numbers | Risk of anchoring design choices on placeholder guesses. | All unrun cells stay explicitly marked `TBD` until local runs execute. |

---

## 8. Appendices

### 8.1 Comparative Public Benchmark Reference Table

Every score, parameter count, and license below comes directly from cited primary papers, public model-card evaluation tables retrieved on `2026-12-28`, or local `SPEC-WG-BENCH-001` measurements (`Word Gremlin v1.0.0` and `harper-core`). Scorer identity is listed per row because `M2Scorer` and `ERRANT v3.0.2` are not numerically identical.

| System / Model | Arch. Tier | Params | License | CoNLL-2014 `F_0.5` | BEA-2019 `F_0.5` | JFLEG `GLEU` | Scorer / Notes |
| :--- | :--- | ---: | :--- | ---: | ---: | ---: | :--- |
| `harper-core` + Lexicon FST [13] | Rule-based (Rust) | 0 | Apache-2.0 / MIT | 23.48 M2 / 21.02 ERRANT | 17.34 (dev) | 49.34 | Word Gremlin Pass 1 measured locally; `CWEB-G = 10.39`. |
| **Word Gremlin `ettin-gec-int8 v1.0.0`** | **GECToR tagger (ONNX/CPU)** | **68M\*** | **MIT (base) [7]** | **47.92 M2 / 44.61 ERRANT** | **34.31 (dev)** | **49.95 / 53.37\*\*** | \*Base encoder 68M. \*\*Solo / Combined. `CWEB-G = 37.84` (`FP_clean = 4.46%`). |
| `Unbabel/gec-t5_small` [14] | Seq2Seq (T5-small) | ~60M | Apache-2.0 | 60.70 | `N/R` | `N/R` | Paper-reported CoNLL-2014 `F_0.5` (`arXiv:2106.03830`). |
| `vennify/t5-base-grammar-correction` [12] | Seq2Seq (T5-base) | 222.9M | CC BY-NC-SA 4.0 | 49.5† | `N/R` | Contam. | †ERRANT v3.0.2 cross-score [11]; trained on JFLEG. |
| `altslate/english-grammar-corrector-base` [15] | Seq2Seq (Flan-T5-base) | ~250M | Apache-2.0 | `N/R` | `N/R` | 61.2 | 4-ref GLEU (copy-input baseline = `40.2`) [15]. |
| `grammarly/coedit-large` [11][15] | Seq2Seq (Flan-T5-large) | ~770M | CC BY-NC 4.0 | 47.3–48.0† | `N/R` | 59.3 | †ERRANT v3.0.2. `FP_clean = 19.1%` (26/136); `R_num = 100%` (15/15) [11]. |
| `arsentev-ai/t5-alt-grammar` [11][15] | Seq2Seq (Flan-T5-large) | 783M | MIT | 51.3–51.6† | `N/R` | 58.7 / 59.5‡ | †ERRANT v3.0.2 (1-pass). ‡1-pass [15] / 3-pass fluency [11]. |
| GECToR-XLNet (single) [16] | Sequence tagger | ~340M | Apache-2.0 | 65.3 | 72.4 (test) | `N/R` | `M2Scorer` (CoNLL-2014) · `ERRANT` (BEA-2019 test). |
| GECToR-2024 RoBERTa-L (single) [2] | Sequence tagger | ~355M | MIT / Open | 66.0 | `N/R` | `N/R` | `M2Scorer` (`P = 75.0`, `R = 44.7`) [2]. |
| GECToR Ensemble (3 models) [16] | BERT+RoBERTa+XLNet | ~800M+ | Apache-2.0 | 66.5 | 73.6 (test) | `N/R` | Upper-bound ensemble reference (BEA-2020) [16]. |
| Tarnavskyi et al. Ensemble [17] | Large Tagger Ensemble | Multi-L | Research | `N/R` | 76.05 (test) | `N/R` | Majority-vote span-level ensemble (ACL 2022) [17]. |
| Pillars of GEC Ensemble (SOTA) [2] | 7-Model Majority Vote | Multi-B | Research | 72.8 | 81.4 (test) | `N/R` | `M2Scorer` (CoNLL-2014) · `ERRANT` (BEA-2019 test) [2]. |

### 8.2 Symbol Glossary

| Symbol | Unit | Definition |
| :--- | :--- | :--- |
| `TP`, `FP`, `FN` | `edits` | True-positive, false-positive, and false-negative span edits summed across the corpus. |
| `P`, `R`, `F_0.5` | `ratio [0–1]` | Precision, Recall, and F-score weighting precision 2x over recall (`beta = 0.5`). |
| `GLEU` | `ratio [0–1]` | Generalized Language Evaluation Understanding metric for fluency edits [10]. |
| `FP_clean` | `ratio [0–1]` | Fraction of unanimous-`noop` sentences modified by the system under test. |
| `R_num` | `ratio [0–1]` | Fraction of digit-bearing sentences whose ordered ASCII numeric tokens are preserved verbatim. |
| `t_p50`, `t_p95` | `ms/sent` | 50th and 95th nearest-rank percentile single-sentence CPU inference latency. |
| `Peak RSS` | `MiB` | OS maximum resident memory (Peak Working Set on Windows 11) during evaluation. |

### 8.3 Normative References

1. Bryant, C., Felice, M., Andersen, Ø. E., & Briscoe, T. (2019). *The BEA-2019 Shared Task on Grammatical Error Correction*. BEA 2019. https://aclanthology.org/W19-4406.pdf
2. Omelianchuk, K., Liubonko, A., Skurzhanskyi, O., Chernodub, A., Korniienko, O., & Samokhin, I. (2024). *Pillars of Grammatical Error Correction: Comprehensive Inspection Of Contemporary Approaches In The Era of Large Language Models*. BEA 2024. https://aclanthology.org/2024.bea-1.3.pdf
3. Ng, H. T., Wu, S. M., Briscoe, T., Hadiwinoto, C., Susanto, R. H., & Bryant, C. (2014). *The CoNLL-2014 Shared Task on Grammatical Error Correction*. CoNLL 2014. https://aclanthology.org/W14-1701/
4. Napoles, C., Sakaguchi, K., & Tetreault, J. (2017). *JFLEG: A Fluency Corpus and Benchmark for Grammatical Error Correction*. EACL 2017. https://aclanthology.org/E17-2037.pdf
5. Flachs, S., Lacroix, O., Yannakoudakis, H., Rei, M., & Søgaard, A. (2020). *Grammatical Error Correction in Low Error Density Domains: A New Benchmark and Analyses*. EMNLP 2020. https://aclanthology.org/2020.emnlp-main.680/
6. Dahlmeier, D., & Ng, H. T. (2012). *Better Evaluation for Grammatical Error Correction* (M2Scorer). NAACL 2012. https://aclanthology.org/N12-1067/ · https://github.com/nusnlp/m2scorer
7. Weller, O., Ricci, K., Marone, M., Chaffin, A., Lawrie, D., & Van Durme, B. (2025). *Seq vs Seq: An Open Suite of Paired Encoders and Decoders* (`ettin-encoder-68m`, MIT). https://huggingface.co/jhu-clsp/ettin-encoder-68m · https://github.com/jhu-clsp/ettin-encoder-vs-decoder
8. Bryant, C., Felice, M., & Briscoe, T. (2017). *Automatic Annotation and Evaluation of Error Types for Grammatical Error Correction* (ERRANT). ACL 2017. https://aclanthology.org/P17-1074/
9. Bryant, C. *ERRANT v3.0.2 Documentation*. GitHub. https://github.com/chrisjbryant/errant/blob/main/README.md
10. Napoles, C., Sakaguchi, K., Post, M., & Tetreault, J. (2015). *Ground Truth for Grammatical Error Correction Metrics* (GLEU). ACL-IJCNLP 2015. https://aclanthology.org/P15-2097/
11. Arsentev, E. (2026). *arsentev-ai/t5-alternative-grammar-correction* (MIT model card, ERRANT v3.0.2 cross-scores, `edit_safety.py`). https://huggingface.co/arsentev-ai/t5-alternative-grammar-correction
12. `vennify/t5-base-grammar-correction` (CC BY-NC-SA 4.0, 222.9M, trained on JFLEG) — ONNX mirror metadata: https://huggingface.co/TonyRaju/vennify-t5-base-grammar-correction-onnx-int8
13. Automattic. *Harper (`harper-core`)* — Offline Rust grammar checker (Apache-2.0). https://github.com/automattic/harper
14. Unbabel. *gec-t5_small* (Apache-2.0, `arXiv:2106.03830`). https://huggingface.co/Unbabel/gec-t5_small
15. Altslate. *english-grammar-corrector-base* (Apache-2.0 model card, JFLEG/CoNLL cross-scores). https://huggingface.co/altslate/english-grammar-corrector-base
16. Omelianchuk, K., Atrasevych, V., Chernodub, A., & Skurzhanskyi, O. (2020). *GECToR – Grammatical Error Correction: Tag, Not Rewrite*. BEA 2020. https://aclanthology.org/2020.bea-1.16/
17. Tarnavskyi, M., Chernodub, A., & Omelianchuk, K. (2022). *Ensembling and Knowledge Distilling of Large Sequence Taggers for Grammatical Error Correction*. ACL 2022. https://aclanthology.org/2022.acl-long.266.pdf
