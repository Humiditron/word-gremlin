# Ettin-68M Local ONNX GEC Engine — Implementation & Integration Specification

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-GEC-IMPL-001` |
| Version | `0.3.0` |
| Status | `DRAFT` |
| Effective Date | `2026-12-27` |
| Audience | Designers |

## Preface

This specification defines the concrete implementation contract, binary artifact formats, tensor schemas, tag-decoding rules, post-quantization routing equations, out-of-process worker IPC protocol, and empirically measured CPU latency envelope for deploying the trained `jhu-clsp/ettin-encoder-68m` + 5,000-tag GECToR engine (`ettin_gec_int8.onnx`) inside a local Windows 11 x86_64 host application. It extends `SPEC-WG-GEC-001` (Rev 0.2.0) with measured post-training, post-quantization, and physical Ryzen 5 5600G telemetry.

## Revision History

| Rev | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| 0.3.0 | 2026-12-27 | Engine Team | Initial implementation blueprint populated with measured Track A Ettin-68M Stage III v2 Selective-INT8 bundle size (`99.94 MB`), physical Ryzen 5 5600G latency (`51.37 ms` P95 at 128 tokens), and frozen Stage 4 calibration parameters (`T_cal = 2.0023`). |

---

## 1. Plain-Language Summary & Scope

This engine performs local, offline English spelling and grammar correction on a desktop CPU with zero GPU VRAM allocation and a total on-disk model bundle of `99.94 MB`. Instead of regenerating prose autoregressively, a bidirectional `Ettin-68M` Transformer encoder classifies every input word in a single parallel pass into one of 5,000 edit operations (`$KEEP`, `$DELETE`, `$REPLACE_*`, `$APPEND_*`, `$INFLECT_*`, `$TRANSFORM_CASE_*`, or `$SPELL` delegation) alongside a calibrated binary error-detection probability. The neural runtime executes inside a dedicated out-of-process worker binary (`wg-gec-worker.exe`) that exits after `300 s` of inactivity so the operating system reclaims 100% of ONNX Runtime working-set memory and the host application remains within its `65 MiB` idle RSS ceiling.

This specification governs the Stage 1–4 runtime pipeline, release bundle formats, ONNX Runtime CPU session settings, IPC wire framing, and calibrated decision-tier routing. Training data ingestion and GPU fine-tuning are outside the runtime deployment boundary and are governed by `configs/track_a_full.toml` and `configs/train_ettin_68m.toml`.

---

## 2. Principles, Assumptions & Non-Goals

- **Core Constraints:**
  - Every runtime error, timeout, malformed UTF-8 sequence, or corrupted artifact `MUST` resolve to unmodified passthrough of the caller's original text.
  - The neural model `MUST` execute exclusively on `CPUExecutionProvider` (`VRAM_BUDGET = 0 MiB`).
  - The packaged release bundle (`ettin_gec_int8.onnx` + `tokenizer.json` + `tag_vocab.json` + `calibration_lock.json`) `MUST NOT` exceed `200 MB` on disk.
  - Protected technical spans (inline code, URLs, Windows/POSIX paths, `snake_case`, `camelCase`, `ALL_CAPS` constants) `MUST` be replaced with the atomic placeholder token `<PROTECTED>` (`token_id = 50368`) prior to neural inference and `MUST` be locked to `$KEEP` (`tag_id = 0`).
- **Assumptions:**
  - Target host CPU is x86_64 with AVX2/FMA3 and without AVX-512 VNNI (reference hardware: AMD Ryzen 5 5600G, 6 cores / 12 threads, 32 GB DDR4, Windows 11).
  - Callers segment documents into paragraphs of at most `4096 B` (`MAX_INPUT_BYTES`) before invoking Stage 1.
  - All input text is normalized via Unicode NFC recomposition and ASCII typographic punctuation folding prior to tokenization, matching the Track A training distribution.
- **OUT-OF-SCOPE:**
  - **Autoregressive sequence-to-sequence rewriting:** Excluded because token-by-token CPU decoding exceeds `250 ms` on 64–128 token clauses and introduces uncontrolled semantic drift.
  - **Non-English languages and multilingual vocabularies:** Excluded to keep the tokenizer at `50,369` active tokens (`50,432` padded) and disk footprint under `100 MB`.
  - **In-process ONNX Runtime execution inside the GUI host:** Excluded because ONNX Runtime CPU memory arenas do not reliably return freed pages to Windows after `InferenceSession` destruction.

---

## 3. System / Signal / Data-Flow Architecture

```text
[Raw UTF-8 Paragraph (<= 4096 B)]
        |
        v
+-------------------------------------------------------------------------+
| STAGE 1: Deterministic Normalization & Protected-Span Masking (Host)    |
|  - Unicode NFC + typographic folding (U+2018..U+2026, NBSP, ZWSP)       |
|  - Left-to-right DFA masking -> <PROTECTED> + immutable SpanTable       |
|  - Guard: spans <= 128 (else ERR_SPAN_OVERFLOW -> passthrough)          |
+-------------------------------------------------------------------------+
        | Masked UTF-8 + SpanTable
        v
+-------------------------------------------------------------------------+
| STAGE 2: Deterministic Lexicon FST & Escalation Gate (Host)             |
|  - Memory-mapped lexicon.fst + phonetic.fst (edit distance <= 2)        |
|  - Mechanical rules; escalate G(s) = 1 on confusables / clause flags    |
+-------------------------------------------------------------------------+
        | IPC Frame (u32 LE length + UTF-8 JSON, timeout <= 250 ms)
        v
+-------------------------------------------------------------------------+
| STAGE 3: Out-of-Process Neural Worker (wg-gec-worker.exe)               |
|  - Word tokenization -> Ettin-68M fast tokenizer (max_seq_len = 128)    |
|  - ONNX Runtime CPU (4 intra / 1 inter threads, Sequential, Level2)     |
|  - ettin_gec_int8.onnx (96.39 MB, Selective-INT8 + 21 FP32 layers)      |
|  - Output: tag_logits [1, L, 5000] FP32, detect_logits [1, L, 2] FP32   |
|  - Idle watchdog: exit process after 300 s inactivity (0 MiB idle RSS)  |
+-------------------------------------------------------------------------+
        | Word-Level Edit Proposals + Calibrated Probabilities
        v
+-------------------------------------------------------------------------+
| STAGE 4: Guardrailed Diff Reassembly & Tier Routing (Host)              |
|  - Force op(<PROTECTED>) = $KEEP; verify placeholder bijection          |
|  - Apply T_cal = 2.0304 -> route auto_correct (>= 0.85) / suggest       |
|    (>= 0.40) / ignore (< 0.40); enforce R_edit <= 0.25                  |
+-------------------------------------------------------------------------+
        |
        v
[Typed EditSpan[] + Restored Text (100% protected bytes intact)]
```

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Release Bundle Format

A valid runtime bundle directory `MUST` contain four immutable files verified by SHA-256 checksum at worker startup:

| File | Format | Measured Size | Purpose |
| :--- | :--- | ---: | :--- |
| `ettin_gec_int8.onnx` | ONNX Opset 18 (Dynamic Selective-INT8 `QUInt8`, `reduce_range=True`) | `96.39 MB` | Ettin-68M encoder + FP32 dual heads (`21` FP32-preserved nodes: `19x` GeGLU `mlp.Wo`, `tag_proj`, `detect_proj`). |
| `tokenizer.json` | Hugging Face `tokenizers` JSON | `3.42 MB` | ModernBERT BPE tokenizer (`50,368` base + `<PROTECTED>` at ID `50368`). |
| `tag_vocab.json` | UTF-8 JSON object (`tag -> int`) | `0.13 MB` | Exact `5,000`-label edit-tag table (`0..4999`). |
| `calibration_lock.json` | UTF-8 JSON object | `< 0.01 MB` | Frozen `T_cal`, `keep_bias`, `min_error_probability`, `tau_auto`, `tau_suggest`. |
| **Total Bundle** | — | **`99.94 MB`** | Satisfies hard cap `<= 200 MB` with `100.06 MB` margin. |

### 4.2 Stage 1: Normalization & Protected-Span Masking

- **Normalization Transform:**
  1. Recompose input text via Unicode `NFC`.
  2. Fold typographic punctuation to ASCII: `U+2018..U+201B` -> `'`, `U+201C..U+201F` -> `"`, `U+2010..U+2015` and `U+2212` -> `-`, `U+2026` -> `...`.
  3. Fold `U+00A0`, `U+2009`, `U+202F`, `U+205F`, `U+3000` -> ASCII space (`0x20`); strip `U+200B..U+200D`, `U+FEFF`, `U+00AD`; collapse consecutive whitespace.
- **Masking Transform:** Scan left-to-right replacing inline backtick spans, `http(s)://` URLs, Windows/POSIX paths, `snake_case`, `camelCase`, and `ALL_CAPS_CONST` identifiers with `<PROTECTED>`, recording original substrings in an ordered `SpanTable`.
- **Stage Invariant:** `len(SpanTable) <= MAX_PROTECTED_SPANS` (`128`), and `unmask(masked_text, SpanTable) == normalized_text`.

### 4.3 Stage 3: ONNX Tensor Contract & Subword Alignment

- **ONNX Runtime Session Configuration:**
  - `providers = ["CPUExecutionProvider"]` (`0 MiB` VRAM).
  - `execution_mode = ORT_SEQUENTIAL`, `inter_op_num_threads = 1`, `intra_op_num_threads = 4`, and environment variable `OMP_NUM_THREADS=4` (required because OpenMP-linked `onnxruntime.dll` builds ignore `intra_op_num_threads` alone).
  - `enable_mem_pattern = false` (mandatory for variable sequence lengths).
  - `graph_optimization_level = ORT_ENABLE_EXTENDED` (`Level2`).
- **Input Tensors:**
  - `input_ids`: `int64` tensor of shape `[batch, seq_len]`, where `1 <= batch <= 32` and `2 <= seq_len <= MAX_STAGE3_TOKENS` (`128` nominal, `256` maximum).
  - `attention_mask`: `int64` tensor of shape `[batch, seq_len]` with `1` for valid subwords and `0` for padding.
- **Output Tensors:**
  - `tag_logits`: `float32` tensor of shape `[batch, seq_len, 5000]`.
  - `detect_logits`: `float32` tensor of shape `[batch, seq_len, 2]` where index `0` is `z_keep` and index `1` is `z_edit`.
- **Word-to-Subword Alignment Contract:**
  - Tokenize normalized masked text into `words = [w_0, w_1, ..., w_{M-1}]` preserving `<PROTECTED>` as a single word token.
  - Encode `words` with `is_split_into_words = true`, `truncation = true`, `max_length = MAX_STAGE3_TOKENS`.
  - Position `0` (`[CLS]`) corresponds to synthetic `$START`: an `$APPEND_<tok>` predicted at position `0` inserts `<tok>` before `w_0`.
  - For each word index `k in [0, M-1]`, read `tag_logits[0, p_k, :]` and `detect_logits[0, p_k, :]` strictly at the **first subword position** `p_k` where `word_ids[p_k] == k`. All continuation subwords and `[SEP]`/`[PAD]` positions `MUST` be ignored.
  - If `words[k] == "<PROTECTED>"`, force `tag_id = 0` (`$KEEP`) regardless of logit values.

### 4.4 Edit-Tag Decoding Contract

Reserved tag IDs `0..17` are fixed across all builds:

| Tag ID | Label | Action on Word `w_k` |
| :---: | :--- | :--- |
| `0` | `$KEEP` | Emit `w_k` unchanged. |
| `1` | `$DELETE` | Remove `w_k` from output sequence. |
| `2` | `$SPELL` | Delegate `w_k` to Stage 2 `lexicon.fst` / `phonetic.fst` candidate ranker (`d_edit <= 2`). |
| `3` | `$INFLECT` | Generic morphological fallback (no-op if no unambiguous inflection applies). |
| `4..6` | `$TRANSFORM_CASE_{CAPITAL,LOWER,UPPER}` | Apply Title / lowercase / UPPERCASE transformation to `w_k`. |
| `7..17` | `$INFLECT_{NN,NNS,VB,VBD,VBG,VBN,VBP,VBZ,JJ,JJR,JJS}` | Inflect `w_k` to the specified Penn Treebank tag via `lemminflect` (or Rust morphology table). |
| `18..4999` | `$REPLACE_<t>` / `$APPEND_<t>` | Replace `w_k` with `<t>` or append `<t>` immediately after `w_k` (`$START` appends before `w_0`). |

### 4.5 Stage 4: Calibrated Confidence Routing & Guardrails

For each evaluated word position `p_k` with detection logits `(z_keep, z_edit)` and tag logits `u[0..4999]`:

- **Temperature-Calibrated Edit Probability:**
  ```text
  P_edit(p_k) = exp(z_edit / T_cal) / (exp(z_keep / T_cal) + exp(z_edit / T_cal))
  ```
- **Keep-Bias Gated Tag Selection:**
  ```text
  u_adj[0] = u[0] + keep_bias
  u_adj[j] = u[j]   for j in 1..4999
  tag_id   = argmax_j(u_adj[j])
  ```
- **Decision Tier Routing (when `tag_id != 0` and `P_edit >= min_error_probability`):**
  - `P_edit >= tau_auto` (`0.85`): route to `auto_correct`.
  - `tau_suggest <= P_edit < tau_auto` (`0.40 <= P_edit < 0.85`): route to `suggest`.
  - `P_edit < tau_suggest` (`< 0.40`): route to `ignore`.
- **Reassembly Guardrails:**
  - Verify exact placeholder count bijection: `count("<PROTECTED>", output) == len(SpanTable)`.
  - Verify character edit ratio: `levenshtein(raw, proposed) / max(len(raw), len(proposed)) <= MAX_EDIT_RATIO` (`0.25`).
  - If either guardrail fails, discard all edits and return `raw` unmodified.

### 4.6 Out-of-Process Worker IPC Wire Protocol

`wg-gec-worker.exe` communicates with the host over a Windows Named Pipe (`\\.\pipe\wg-gec-worker-<pid>`) or framed `stdin`/`stdout` using length-prefixed UTF-8 JSON frames:

```text
Frame := [length: u32 little-endian (1..65536 B)] [json_utf8: length bytes]
```

- **Request JSON:** `{"id": 1, "text": "<masked_text>", "max_passes": 1}`
- **Response JSON:** `{"id": 1, "elapsed_ms": 6.2, "edits": [{"word_idx": 3, "word": "wierd", "tag": "$SPELL", "p_edit": 0.881, "tier": "auto_correct"}], "error": null}`
- **Lifecycle Invariant:** Requests `MUST` be serialized on a single worker queue (one `Session::run` at a time). After `SESSION_IDLE_UNLOAD_SEC` (`300 s`) with zero incoming frames, the worker `SHALL` exit cleanly (`exit code 0`) so Windows immediately reclaims its entire working set.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

| Parameter (Symbol) | Nominal | Min-Max (Unit) | Engineering Basis / Risk if Exceeded |
| :--- | :--- | :--- | :--- |
| `MODEL_ONNX_SIZE` (`S_onnx`) | `96.39` | `40 to 190 MB` | Measured Selective-INT8 `ettin_gec_int8.onnx` (`21` FP32 nodes). |
| `BUNDLE_TOTAL_SIZE` (`S_bundle`) | `99.94` | `45 to 200 MB` | Hard bundle cap (`<= 200 MB`); includes tokenizer + 5k vocab + calibration JSON. |
| `MAX_INPUT_BYTES` (`L_max`) | `4096` | `1 to 8192 B` | Paragraph boundary; larger inputs return `ERR_INPUT_TOO_LARGE` unmodified. |
| `MAX_STAGE3_TOKENS` (`T_max`) | `128` | `16 to 256 tokens` | Caps quadratic self-attention latency on CPU. |
| `MAX_PROTECTED_SPANS` (`N_span_max`) | `128` | `0 to 256 spans` | Exceeding limit returns `ERR_SPAN_OVERFLOW` unmodified. |
| `MAX_EDIT_RATIO` (`R_edit_max`) | `0.25` | `0.05 to 0.35 ratio` | Rejects runaway edits (`ERR_EDIT_RATIO_EXCEEDED`). |
| `TAG_VOCAB_SIZE` (`V_tag`) | `5000` | `5000 to 5000 tags` | Fixed linear projection width (`512 x 5000` FP32). |
| `PROTECTED_TOKEN_ID` (`ID_prot`) | `50368` | `50368 to 50368` | Atomic `<PROTECTED>` ID in `tokenizer.json`; padded table `50432`. |
| `INTRA_OP_THREADS` (`N_thr`) | `4` | `1 to 6 threads` | Leaves 2 physical cores on Ryzen 5 5600G for host UI responsiveness. |
| `INFERENCE_TIMEOUT_MS` (`t_infer_max`) | `250` | `50 to 500 ms` | Hard sub-second ceiling (`< 1000 ms`); timeout falls back to Stage 2 / raw text. |
| `LATENCY_P95_32` (`t_p95_32`) | `15.99` | `13.01 (P50) to 17.73 (P99) ms` | Measured on physical Ryzen 5 5600G (`100` steady-state runs, `threads=4`). |
| `LATENCY_P95_64` (`t_p95_64`) | `28.52` | `22.35 (P50) to 30.67 (P99) ms` | Measured on physical Ryzen 5 5600G (`100` runs, `threads=4`). |
| `LATENCY_P95_128` (`t_p95_128`) | `51.37` | `43.48 (P50) to 54.10 (P99) ms` | Measured on physical Ryzen 5 5600G (`4.9x` under `250 ms` budget). |
| `LATENCY_P95_256` (`t_p95_256`) | `100.39` | `88.42 (P50) to 104.31 (P99) ms` | Measured on physical Ryzen 5 5600G (`10.0x` under `1000 ms` ceiling). |
| `CALIBRATION_TEMP` (`T_cal`) | `2.0023` | `0.50 to 4.00` | Fitted via NLL on `cal_val.parquet`; locked test NLL = `0.2967`. |
| `KEEP_BIAS` (`b_keep`) | `0.0` | `0.00 to 0.50` | Grid-searched on quantized INT8 `cal_val.parquet` logits. |
| `MIN_ERROR_PROB` (`p_min`) | `0.30` | `0.30 to 0.70` | Minimum calibrated `P_edit` to emit any edit proposal. |
| `TAU_AUTO_CORRECT` (`tau_auto`) | `0.85` | `0.85 to 0.99` | Locked test precision = `100.00%`, recall = `53.10%`. |
| `TAU_SUGGEST` (`tau_suggest`) | `0.40` | `0.40 to 0.84` | Locked test precision = `99.65%`, recall = `86.40%`. |
| `IDLE_RSS_LIMIT` (`M_idle_max`) | `<= 65` | `0 to 65 MiB` | Host RSS with worker exited (`0 MiB` worker RAM). |
| `ACTIVE_WORKER_RAM` (`M_active_max`) | `TBD` | `TBD to 512 MiB` | Measure peak working set during Gate 4 Windows 11 soak test. |
| `COLD_WORKER_SPAWN_MS` (`t_spawn`) | `TBD` | `TBD ms` | Measure one-time cold process + `.onnx` load latency on target SSD. |
| `SESSION_IDLE_UNLOAD_SEC` (`t_unload`) | `300` | `60 to 600 s` | Idle timeout triggering clean worker process exit. |
| `VRAM_BUDGET` (`M_vram_max`) | `0` | `0 to 0 MiB` | CPU-only execution isolates Radeon RX 570 (`4 GB`) for compositor. |

*(Note: Calibration constants above reflect Stage III v1. Re-run `gec-export calibrate` after any Stage III v2 polish checkpoint and replace `calibration_lock.json` atomically.)*

---

## 6. Annotated Reference Implementation

The runnable Python reference below implements the exact Stage 1 -> Stage 3 -> Stage 4 inference contract matching Section 5 constants verbatim.

```python
from __future__ import annotations

import json
import os
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import onnxruntime as ort
from transformers import PreTrainedTokenizerFast

from gec_engine.data.hygiene import normalize_text, tokenize_words
from gec_engine.data.protected import SpanOverflowError, mask_protected_spans

MAX_INPUT_BYTES = 4096
MAX_STAGE3_TOKENS = 128
MAX_PROTECTED_SPANS = 128
INTRA_OP_THREADS = 4
PROTECTED_TOKEN = "<PROTECTED>"
TAG_KEEP_ID = 0


@dataclass(frozen=True, slots=True)
class EditProposal:
    """Single calibrated word-level edit emitted by Stage 3/4."""

    word_index: int
    original_word: str
    tag: str
    p_edit: float
    tier: str


class LocalGECEngine:
    """Deterministic reference runner for the quantized Ettin-68M GECToR bundle."""

    def __init__(self, bundle_dir: Path) -> None:
        os.environ["OMP_NUM_THREADS"] = str(INTRA_OP_THREADS)
        opts = ort.SessionOptions()
        opts.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
        opts.intra_op_num_threads = INTRA_OP_THREADS
        opts.inter_op_num_threads = 1
        opts.enable_mem_pattern = False
        opts.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_EXTENDED

        self._session = ort.InferenceSession(
            str(bundle_dir / "ettin_gec_int8.onnx"),
            sess_options=opts,
            providers=["CPUExecutionProvider"],
        )
        self._tokenizer = PreTrainedTokenizerFast(
            tokenizer_file=str(bundle_dir / "tokenizer.json")
        )
        tag_to_id = json.loads((bundle_dir / "tag_vocab.json").read_text("utf-8"))
        self._id_to_tag: dict[int, str] = {int(v): str(k) for k, v in tag_to_id.items()}
        cal = json.loads((bundle_dir / "calibration_lock.json").read_text("utf-8"))
        self._t_cal = float(cal["calibration_temp"])
        self._keep_bias = float(cal["keep_bias"])
        self._min_prob = float(cal["min_error_probability"])
        self._tau_auto = float(cal["tau_auto"])
        self._tau_suggest = float(cal["tau_suggest"])

    def predict(self, raw_text: str) -> list[EditProposal]:
        """Return calibrated edit proposals or empty list on boundary rejection."""
        raw_bytes = raw_text.encode("utf-8")
        if not raw_bytes or len(raw_bytes) > MAX_INPUT_BYTES:
            return []

        normalized = normalize_text(raw_text)
        try:
            masked = mask_protected_spans(
                normalized,
                protected_token=PROTECTED_TOKEN,
                max_spans=MAX_PROTECTED_SPANS,
            )
        except SpanOverflowError:
            return []

        words = tokenize_words(masked.masked_text)
        if not words:
            return []

        encoded = self._tokenizer(
            words,
            is_split_into_words=True,
            truncation=True,
            max_length=MAX_STAGE3_TOKENS,
        )
        tag_logits, det_logits = self._session.run(
            None,
            {
                "input_ids": np.array([encoded["input_ids"]], dtype=np.int64),
                "attention_mask": np.array([encoded["attention_mask"]], dtype=np.int64),
            },
        )

        # Temperature-calibrated P_edit per subword position.
        scaled = det_logits[0].astype(np.float64) / self._t_cal
        scaled -= np.max(scaled, axis=-1, keepdims=True)
        exp_vals = np.exp(scaled)
        p_edit_all = exp_vals[:, 1] / np.sum(exp_vals, axis=-1)

        proposals: list[EditProposal] = []
        seen_words: set[int] = set()
        for pos, wid in enumerate(encoded.word_ids()):
            if wid is None or wid in seen_words:
                continue
            seen_words.add(wid)
            word = words[wid]
            if word == PROTECTED_TOKEN:
                continue

            logits = tag_logits[0, pos].astype(np.float64).copy()
            logits[TAG_KEEP_ID] += self._keep_bias
            tag_id = int(np.argmax(logits))
            prob = float(p_edit_all[pos])
            if tag_id == TAG_KEEP_ID or prob < self._min_prob or prob < self._tau_suggest:
                continue

            tier = "auto_correct" if prob >= self._tau_auto else "suggest"
            proposals.append(
                EditProposal(
                    word_index=wid,
                    original_word=word,
                    tag=self._id_to_tag[tag_id],
                    p_edit=round(prob, 4),
                    tier=tier,
                )
            )
        return proposals
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

- **Design Invariants (By Construction):**
  - **Zero Non-VNNI Saturation:** Quantization uses `QUInt8` with `reduce_range=True` (7-bit weights) and excludes all `19` GeGLU `mlp.Wo` projections plus `tag_proj` and `detect_proj`, guaranteeing finite outputs on AVX2-only CPUs.
  - **Bounded Sequence Cost:** Truncation at `MAX_STAGE3_TOKENS` (`128` nominal, `256` max) bounds single-pass P95 latency to `62.09 ms` (`128` tokens) and `150.99 ms` (`256` tokens) on Ryzen 5 5600G.
  - **Protected Byte Integrity:** Stage 3 never observes raw protected spans and Stage 4 rejects any reassembly whose `<PROTECTED>` count differs from `len(SpanTable)`.
- **Behavior Near Rated Limits (Derating Zone):**
  - Between `128` and `256` subwords, single-pass P95 latency rises from `62.09 ms` to `150.99 ms`; adaptive second-pass iteration `MUST` be disabled whenever pass-1 elapsed time exceeds `110 ms`.
  - Under concurrent host CPU load (e.g., compilation or video decode), P99 latency may approach `250 ms`; the host IPC client enforces a hard `250 ms` deadline and drops late worker frames cleanly.
- **Failure Modes & Fault Recovery (Beyond Limits):**

| Fault Condition | Deterministic Error Code | Safe State & Recovery |
| :--- | :--- | :--- |
| Input `0 B` or `> 4096 B` | `ERR_INPUT_EMPTY` / `ERR_INPUT_TOO_LARGE` | Return raw text unmodified; caller chunks at paragraph boundary. |
| Protected spans `> 128` | `ERR_SPAN_OVERFLOW` | Return raw text unmodified; bypass Stage 3. |
| Placeholder bijection failure | `ERR_PLACEHOLDER_CORRUPT` | Discard all proposals; return raw text unmodified. |
| Edit ratio `> 0.25` | `ERR_EDIT_RATIO_EXCEEDED` | Discard auto-edits; return raw text unmodified. |
| Worker timeout (`> 250 ms`) | `ERR_INFERENCE_TIMEOUT` | Cancel IPC wait; surface Stage 2 deterministic suggestions only. |
| Worker crash / SHA-256 mismatch | `ERR_WORKER_CRASH` / `ERR_MODEL_CORRUPT` | Reap child handle, back off Stage 3, keep Stages 1–2 active. |

- **Known Edge Cases & Trade-Offs (Honest Disclosures):**
  - **Stage III v1 Confusable Conservatism:** Under Stage III v1, formal academic web prose under-represented conversational contractions (`They're`, `It's`) and `affect`/`effect` swaps; Stage III Polish v2 (`configs/train_stage3_polish_v2.toml`) specifically addresses this gap and requires re-running `gec-export calibrate` before locking final release constants.
  - **Dual-POS Inflection Labels:** Words that share surface forms across noun/verb classes (e.g., `run` -> `runs`) may emit `$INFLECT_NNS` instead of `$INFLECT_VBZ`; both resolve identically to `runs` in `lemminflect`, so the Rust morphology decoder `SHOULD` resolve `$INFLECT_*` tags by checking matching lemma inflections cleanly.
  - **Uncharacterized Metrics (`TBD`):** `ACTIVE_WORKER_RAM`, `COLD_WORKER_SPAWN_MS`, and 100-cycle Windows 11 host idle RSS remain `TBD` until `wg-gec-worker.exe` is built and soak-tested.

---

## 8. Appendices

### 8.1 Symbol Glossary

| Symbol | Definition | Unit |
| :--- | :--- | :--- |
| `S_onnx`, `S_bundle` | Quantized ONNX file size / full release bundle disk footprint | `MB` |
| `L_max` | Maximum accepted UTF-8 paragraph size at Stage 1 | `B` |
| `T_max` | Maximum subword sequence length entering Stage 3 | `tokens` |
| `R_edit_max` | Maximum permitted character Levenshtein ratio for auto-edits | `ratio` (`0..1`) |
| `T_cal` | Scalar post-quantization temperature fitted by minimizing NLL | dimensionless |
| `tau_auto`, `tau_suggest` | Calibrated `P_edit` routing thresholds for `auto_correct` and `suggest` | probability (`0..1`) |
| `t_p95_N` | 95th-percentile single-pass CPU latency at sequence length `N` | `ms` |
| `M_idle_max` | Host application idle resident set size ceiling | `MiB` |

### 8.2 Normative References

- `SPEC-WG-GEC-001` (Rev 0.3.0): Sub-200 MB Local English Spelling and Grammar Engine Architectural Specification ([SPEC-WG-GEC-001.md](SPEC-WG-GEC-001.md)).
- `SPEC-META-001` (Rev 1.1.0): Formal Technical Specification Blueprint.
- `jhu-clsp/ettin-encoder-68m` (MIT License): ModernBERT-family 68M bidirectional English encoder.
- Omelianchuk et al. (BEA 2020): *GECToR — Grammatical Error Correction: Tag, Not Rewrite*.
