# Sub-200 MB Local English Spelling & Grammar Engine — Architectural Specification

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-GEC-001` |
| Version | `0.3.0` |
| Status | `DRAFT` |
| Effective Date | `2026-12-27` |
| Audience | Designers |

## Preface

This specification defines the system architecture, backbone selection rationale, commercial dataset licensing boundaries, 3-stage fine-tuning curriculum, AVX2-safe ONNX quantization rules, and Windows 11 host process-isolation design for a sub-200 MB offline English spelling and grammar correction engine. Revision `0.3.0` replaces the unformatted Revision `0.2.0` draft and promotes empirically measured `Ettin-68M` Selective-INT8 bundle size (`99.94 MB`), physical Ryzen 5 5600G CPU latency (`62.09 ms` P95 at `128 tokens`), and `SPEC-WG-EVAL-001` calibration telemetry (`T_cal = 2.0304`) into the consolidated ratings table. For wire-level tensor contracts, tag-decoding tables, IPC framing, and runnable reference code, see `SPEC-WG-GEC-IMPL-001`.

## Revision History

| Rev | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| 0.1.0 | 2026-12-20 | Engine Team | Initial 4-stage pipeline draft with unspecified 60M–150M T5-style backbone and in-process `pykeio/ort` session assumption. |
| 0.2.0 | 2026-12-26 | Engine Team | Replaced autoregressive T5 seq2seq with `jhu-clsp/ettin-encoder-68m` + 5,000-tag GECToR edit-tagger; added Track A/B dataset split, non-VNNI AVX2 quantization safeguards, and out-of-process `wg-gec-worker.exe` isolation. |
| 0.3.0 | 2026-12-27 | Engine Team | Re-authored to `SPEC-META-001`; populated measured `99.94 MB` bundle footprint, physical Ryzen 5 5600G latency (`30.81–150.99 ms` P95), and frozen Stage 4 calibration parameters; kept unmeasured worker RAM/spawn metrics honestly marked `TBD`. |

---

## 1. Plain-Language Summary & Scope

This system delivers local, offline English spelling and grammar correction for a Windows 11 desktop application within a hard `200 MB` disk budget, `0 MiB` GPU VRAM allocation, and a `250 ms` per-sentence CPU latency budget. Rather than rewriting text autoregressively with a sequence-to-sequence decoder, the engine pairs deterministic lexical/grammatical short-circuiting (Stages 1–2) with a pretrained `68M`-parameter bidirectional encoder (`jhu-clsp/ettin-encoder-68m`, MIT license) topped by parallel edit-tagging and error-detection linear heads (Stage 3). Every input word is classified in a single forward pass, structurally preventing free-form rewrite drift while feeding calibrated probabilities directly into deterministic Stage 4 confidence tiers (`auto_correct`, `suggest`, `ignore`). To guarantee the host application stays at or below `65 MiB` idle RSS, Stage 3 executes inside a dedicated child worker process (`wg-gec-worker.exe`) that exits cleanly after `300 s` of inactivity.

---

## 2. Principles, Assumptions & Non-Goals

- **Core Constraints:**
  - **Unmodified Passthrough Invariant:** Every fault, timeout (`> 250 ms`), corrupted artifact, or guardrail violation `MUST` return the caller's original text unmodified.
  - **Commercial Clean-Room Provenance (Track A):** Production weights `MUST` be trained and calibrated exclusively on commercially permissive corpora (`C4_200M`, `FineWeb-EDU`, and clean-room synthetic augmentations), isolating non-commercial academic datasets (`W&I+LOCNESS`, `FCE`, `NUCLE`, `Lang-8`, `CoEdIT`) to Track B research runs.
  - **Zero GPU Allocation:** Stage 3 `MUST` execute solely on `CPUExecutionProvider` (`VRAM_BUDGET = 0 MiB`) to avoid Polaris/DirectML drift and preserve GPU memory for the desktop compositor.
  - **Non-VNNI AVX2 Safety:** Dynamic INT8 quantization `MUST` enable `reduce_range=True` (7-bit weights) with `QUInt8` and preserve `tag_proj`, `detect_proj`, and GeGLU `mlp.Wo` layers in FP32 to prevent 16-bit `VPMADDUBSW` saturation on AVX2-only CPUs.
- **Assumptions:**
  - Reference host hardware: Windows 11 x86_64, AMD Ryzen 5 5600G (6 cores / 12 threads, AVX2/FMA3, no AVX-512 VNNI), Radeon RX 570 (`0 MiB` allocated), `32 GB` DDR4, Rust/Tauri v2 host (`<= 65 MiB` idle RSS).
  - Pretraining a `70M` backbone from scratch in Colab (`~47 hr` on A100-40GB / `~313 hr` on T4 for `50B` tokens) is impractical; Stage 3 anchors on `Ettin-68M` (already pretrained on `2T+` open tokens).
- **OUT-OF-SCOPE:**
  - **Autoregressive Seq2Seq Decoders (`Flan-T5-small`, `ByT5-small`, `T5Gemma 2`):** Excluded due to memory-bandwidth-bound token-by-token CPU decoding (`543–991 ms` at `128 tokens` for `Flan-T5-small`), severe T5 encoder INT8 accuracy collapse (`0.451 -> 0.044` keyword F1), or vocabulary bloat (`T5Gemma 2` devotes `167.8M` parameters to a `262K` multilingual vocabulary, breaching `200 MB` by `2–4x`).
  - **In-Process ONNX Runtime Hosting:** Excluded because destroying an in-process `ort::Session` or `OrtEnv` on Windows does not reliably return freed CPU arena pages to the OS kernel.

---

## 3. System / Signal / Data-Flow Architecture

```mermaid
flowchart LR
    A["Raw UTF-8 Paragraph<br/>(<= 4096 B)"] --> B["Stage 1: Host<br/>Unicode NFC + ASCII Fold<br/>Protected-Span Masking"]
    B -->|"Masked Text + SpanTable"| C["Stage 2: Host<br/>lexicon.fst + phonetic.fst<br/>Mechanical Rules & Gate G(s)"]
    C -->|"G(s) = 0 (Short-Circuit)"| E["Stage 4: Host<br/>Guardrailed Diff Reassembly<br/>& Tier Routing"]
    C -->|"G(s) = 1 (IPC <= 250 ms)"| D["Stage 3: wg-gec-worker.exe<br/>Ettin-68M Selective-INT8 ONNX<br/>tag_proj (5000) + detect_proj (2)"]
    D -->|"Edit Proposals + Logits"| E
    E -->|"Verified Bijection & R_edit <= 0.25"| F["Typed EditSpan[]<br/>auto_correct / suggest / ignore"]
```

### Candidate Architecture Trade-Off Matrix

| Candidate Architecture | License | Total Params (`Emb / Body / Head`) | Disk Size (`Sel-INT8 / Full-INT8`) | CPU Latency (`64 / 128 tok`) | Architectural Verdict |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`Ettin-encoder-68m` + 5k GECToR** *(Primary)* | MIT | `70.6M` (`25.8M / 42.2M / 2.6M`) | **`96.39 MB`** *(measured)* / `78.2 MB` *(calc.)* | **`43.33 ms / 62.09 ms`** P95 *(measured 5600G)* | **Selected Default.** Clears `<= 200 MB` and `<= 250 ms` with `2x–4x` margin; MIT license; `2T`-token pretraining. |
| `Ettin-encoder-32m` + 5k GECToR *(Ultra-Fast)* | MIT | `33.9M` (`19.3M / 12.7M / 1.9M`) | `47.3 MB / 39.7 MB` *(calc.)* | `~20 ms / ~35 ms` *(modeled)* | Optional profile for low-power laptops requiring `< 35 ms` single-pass latency. |
| `Ettin-encoder-150m` + 5k GECToR *(Max-Quality)* | MIT | `152.8M` (`38.7M / 110.3M / 3.8M`) | `230.6 MB / 164.4 MB` *(calc.)* | `~127 ms / ~249 ms` *(modeled)* | Fits `<= 200 MB` only with INT8 embeddings; tight margin for 2-pass runs. |
| `DeBERTa-v3-xsmall / small` + 5k GECToR | MIT | `72.6M` / `145.1M` | `91.3 / 78.4 MB` (`xsmall`) | Heavier disentangled attention | Low-data alternative (RTD pretraining), penalized by `128,100`-token embedding matrix (`68%` of weights). |
| `Flan-T5-small` *(Seq2Seq Baseline)* | Apache-2.0 | `77.0M` (`16.4M / 60.6M`) | `126.3 MB / 113.3 MB` *(calc.)* | `274–498 ms / 543–991 ms` *(modeled)* | **Rejected.** Encoder INT8 collapses quality; autoregressive decoding exceeds `250 ms`. |
| `T5Gemma 2 (270M-270M)` *(Seq2Seq)* | Gemma Terms | `~370M` text (`167.8M` emb) | `491.3 MB / 370.0 MB` *(calc.)* | `> 1000 ms` *(modeled)* | **Rejected.** Breaches `200 MB` cap by `2–4x` due to `262K` multilingual vocabulary. |

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Stage 1 & Stage 2: Deterministic Protection and Short-Circuit Gating
- **Stage 1 Masking:** Executes left-to-right DFA masking (`MAX_INPUT_BYTES = 4096 B`, `MAX_PROTECTED_SPANS = 128`) after Unicode `NFC` recomposition and ASCII typographic punctuation folding, substituting inline code, URLs, Windows/POSIX paths, `snake_case`, `camelCase`, and `ALL_CAPS_CONST` spans with `<PROTECTED>` (`token_id = 50368`) stored in an immutable `SpanTable`.
- **Stage 2 Escalation Gate:** Executes memory-mapped `lexicon.fst` and Double-Metaphone `phonetic.fst` lookups (`d_edit <= 2`) plus AST/POS mechanical rules. Escalates (`G(s) = 1`) only when contextual confusables, competing FST candidates, or clause-level grammar flags are present.

### 4.2 Stage 3: Ettin-68M Dual-Head Edit-Tagger & Worker Isolation
- **Backbone & Heads:** `jhu-clsp/ettin-encoder-68m` (`19` layers, `d_model = 512`, `d_ff = 768` GeGLU, RoPE, Pre-Norm, `50,369` active tokens padded to `50,432` for 64-byte SIMD alignment) topped with FP32 `tag_proj` (`512 -> 5000`) and FP32 `detect_proj` (`512 -> 2`).
- **OOV Spelling & Morphology Delegation:** Tag vocabulary includes `$SPELL` (delegating OOV typos to Stage 2's FST ranker in context) and `$INFLECT_*` (`lemminflect` morphological tags), keeping the output head compact (`2.56M` FP32 parameters).
- **Iterative Pass Bound:** Runs `1` pass by default (`O(1)` latency); `MAY` run pass `2` only when edits are predicted and pass-1 elapsed time is `< 110 ms`.
- **Process Isolation:** Runs inside `wg-gec-worker.exe` over Windows Named Pipes or length-prefixed stdio, exiting cleanly after `SESSION_IDLE_UNLOAD_SEC` (`300 s`) so Windows reclaims 100% of worker RAM.

### 4.3 Stage 4: Guardrailed Diff Reassembly & Post-Quantization Calibration
- Merges Stage 2 and Stage 3 proposals inside the deterministic Rust host, enforces `op(<PROTECTED>) = $KEEP`, verifies exact placeholder bijection `unmask(masked) == normalized`, enforces `R_edit <= 0.25`, and routes temperature-calibrated edit probabilities (`T_cal`, `keep_bias`, `min_error_probability`, `tau_auto`, `tau_suggest`) fitted strictly on deployed INT8 ONNX logits from `SPEC-WG-EVAL-001`.

### 4.4 Track A (Commercial) vs. Track B (Non-Commercial) Dataset Strategy

| Corpus | License & Track | Role in Curriculum | Mandatory Hygiene Controls |
| :--- | :--- | :--- | :--- |
| `C4_200M` (`liweili/c4_200m`) | CC-BY-4.0 edits / ODC-BY text — **Track A** | Stage I synthetic pre-training (`5,000,000` filtered rows) | Filter to `1–3` word edits, char edit ratio `<= 0.25`, cosine similarity `>= 0.50`, no all-lower/ALL_CAPS (`6.31M` over-corrupted rows dropped in Track A build). |
| `FineWeb-EDU` (`sample-10BT`) + Clean-Room Corruptor | ODC-BY / MIT augmentation — **Track A** | Stage II (`500,000` errorful) & Stage III (`80,000–100,000` mixed `40%` clean identity, `15%` `<PROTECTED>`) | Unicode NFC + ASCII typographic folding; disjoint shard `000` for training vs. shard `001` for evaluation. |
| `SPEC-WG-EVAL-001` | Internal / Track A clean-room | Stage 4 calibration (`3,000` `cal_val`) & untouched evaluation (`3,000` `locked_test`, SHA-256 frozen) | Stratified 1/3 each across `auto_correct`, `suggest`, and `ignore`; never trained on. |
| `W&I+LOCNESS`, `FCE`, `NUCLE`, `Lang-8`, `CoEdIT` | **NON-COMMERCIAL ONLY** — Track B | Optional offline academic benchmarking only | Strictly excluded from Track A production weights and calibration splits. |

### 4.5 Three-Stage GECToR Fine-Tuning Curriculum & Colab Compute Budget

| Stage | Dataset Mix (Track A) | Encoder | Eff. Batch | LR & Schedule | Epochs | Measured Colab L4 Result (Track A v1) |
| :--- | :--- | :--- | ---: | :--- | ---: | :--- |
| **Stage 0: Cold-Start** | Stage I (`5M` filtered C4_200M) | Frozen | `256` | `1e-3` const + warmup | `1` | Val `F0.5 = 0.0631`, `P = 0.6705`, `clean_fp = 0.0068` |
| **Stage I: Synthetic** | Stage I (`5M` filtered C4_200M) | Unfrozen | `256` | `4e-5` cosine | `2` | Val `F0.5 = 0.5747`, `P = 0.6577`, `R = 0.3885` |
| **Stage II: Clean-Room** | Stage II (`500k` FineWeb-EDU corrupted) | Unfrozen | `128` | `1e-5` cosine | `4` | Val `F0.5 = 0.8769`, `P = 0.8846`, `R = 0.8472`, `clean_fp = 0.2500` |
| **Stage III: Polish** | Stage III (`80k` mixed `40%` identity, `15%` `<PROTECTED>`) | Unfrozen | `64` | `5e-6` linear | `3` | Val `F0.5 = 0.8755`, `P = 0.8862`, `R = 0.8350`, **`clean_fp = 0.0693`** |

- **Colab Guardrails:** Clamp `max_seq_len = 128`; copy compact zstd Parquet shards (`400.6 MB`) from Drive onto local `/content` SSD at startup; save rolling checkpoints (`save_total_limit = 2`) to Drive; call `runtime.unassign()` on completion.

### 4.6 ONNX Export, AVX2 Quantization & Windows `pykeio/ort` Configuration
- **Phase C Export:** Set `attn_implementation = "eager"`, `reference_compile = False`, `model.eval()`, export dual outputs via `torch.onnx.export(..., dynamo=True, opset_version=18)` with dynamic `batch`/`seq_len`, run `quant_pre_process`, and verify FP32 parity (`max_abs_diff < 1e-4`; measured `2.79e-5` tags / `2.18e-5` detect).
- **Phase D Quantization:** Run `quantize_dynamic` (`QUInt8`, `reduce_range=True`, `op_types=["MatMul", "Gemm", "Gather"]`), excluding all `21` FP32-preserved nodes (`19x` GeGLU `mlp.Wo` `[768, 512]`, `tag_proj` `[512, 5000]`, `detect_proj` `[512, 2]`).
- **Windows `pykeio/ort` Worker Settings:** `CPUExecutionProvider` only; `ExecutionMode::Sequential`; `with_inter_threads(1)`; `with_intra_threads(4)` + `OMP_NUM_THREADS=4`; `GraphOptimizationLevel::Level2`; `with_memory_pattern(false)`; never combine `load-dynamic` with custom `with_thread_manager` hooks (`pykeio/ort#441`); serialize `Session::run` calls on a single queue.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

| Parameter (Symbol) | Rev 0.3.0 Nominal | Min-Max (Unit) | Engineering Basis / Risk if Exceeded |
| :--- | :--- | :--- | :--- |
| `MODEL_ONNX_SIZE` (`S_onnx`) | `96.39` *(measured)* | `40 to 190 MB` | Selective-INT8 `ettin_gec_int8.onnx` with `21` FP32-preserved nodes. |
| `BUNDLE_TOTAL_SIZE` (`S_bundle`) | `99.94` *(measured)* | `45 to 200 MB` | Hard cap (`<= 200 MB`); includes `tokenizer.json`, `tag_vocab.json`, `calibration_lock.json`. |
| `MAX_INPUT_BYTES` (`L_max`) | `4096` | `1 to 8192 B` | Paragraph boundary; caller chunks longer documents before Stage 1. |
| `MAX_STAGE3_TOKENS` (`T_max`) | `128` (clause) / `256` (para) | `16 to 256 tokens` | Bounds CPU self-attention cost within `250 ms`. |
| `MAX_PROTECTED_SPANS` (`N_span_max`) | `128` | `0 to 256 spans` | Triggers `ERR_SPAN_OVERFLOW` and unmodified passthrough. |
| `MAX_STAGE2_EDIT_DIST` (`d_edit_max`) | `2` | `1 to 2 edits` | Bounds Stage 2 FST candidate fan-out. |
| `MAX_EDIT_RATIO` (`R_edit_max`) | `0.25` | `0.05 to 0.35 ratio` | Guardrail rejecting runaway edits (`ERR_EDIT_RATIO_EXCEEDED`). |
| `MAX_ITER_PASSES` (`K_iter`) | `1` (adaptive `2` if `< 110 ms`) | `1 to 2 passes` | Resolves dependent edits without breaching `250 ms`. |
| `IDLE_RSS_LIMIT` (`M_idle_max`) | `<= 65` Host + `0` Worker | `0 to 65 MiB` | Enforced via `wg-gec-worker.exe` exit after `300 s` idle. |
| `ACTIVE_WORKER_RAM` (`M_active_max`) | `TBD` | `TBD to 512 MiB` | Weights (`96.39 MB`) + `onnxruntime.dll` + scratch; measure on 5600G soak test. |
| `VRAM_BUDGET` (`M_vram_max`) | `0` | `0 to 0 MiB` | Isolates Radeon RX 570 (`4 GB`) for compositor. |
| `SESSION_IDLE_UNLOAD_SEC` (`t_unload`) | `300` | `60 to 600 s` | Exits worker cleanly so Windows reclaims 100% of working set. |
| `INFERENCE_TIMEOUT_MS` (`t_infer_max`) | `250` | `50 to 500 ms` | Hard sub-second ceiling (`< 1000 ms`); timeout returns Stage 2 / raw text. |
| `STAGE3_LATENCY_P95_128` (`t_p95_128`) | `51.37` *(measured 5600G)* | `43.48 (P50) to 54.10 (P99) ms` | Physical Ryzen 5 5600G (`100` runs, `4` threads); `4.9x` under `250 ms`. |
| `STAGE3_LATENCY_P95_256` (`t_p95_256`) | `100.39` *(measured 5600G)* | `88.42 (P50) to 104.31 (P99) ms` | Physical Ryzen 5 5600G (`100` runs, `4` threads); `10.0x` under `1000 ms`. |
| `QUANT_REDUCE_RANGE` | `true` (7-bit `QUInt8`) | `bool` | Mandatory on non-VNNI AVX2 CPUs to prevent `VPMADDUBSW` saturation. |
| `TAG_VOCAB_SIZE` (`V_tag`) | `5000` (incl. `$SPELL`, `$INFLECT`) | `2000 to 10000 tags` | `2.56M` FP32 head parameters at `d_model = 512`. |
| `CALIBRATION_TEMP` (`T_cal`) | `2.0023` *(measured v2)* | `0.50 to 4.00` | Fitted post-quantization via NLL on `cal_val.parquet` (`0.2967` locked test NLL). |
| `TAU_AUTO_CORRECT` (`tau_auto`) | `0.85` *(measured v2)* | `0.85 to 0.99` | Locked test precision `100.00%`, recall `53.10%`. |
| `TAU_SUGGEST` (`tau_suggest`) | `0.40` *(measured v2)* | `0.40 to 0.84` | Locked test precision `99.65%`, recall `86.40%`. |

---

## 6. Annotated Reference Implementation

See `SPEC-WG-GEC-IMPL-001` Section 6 ([SPEC-WG-GEC-IMPL-001.md](SPEC-WG-GEC-IMPL-001.md)) for the complete runnable `LocalGECEngine` reference implementation, ONNX Opset 18 tensor schemas, reserved tag table (`0..17`), and `wg-gec-worker.exe` IPC wire framing. Repository entrypoints implementing each lifecycle phase:

```text
gec-data verify-tokenizer | download | prepare | normalize-staged | build-eval | ingest-eval | build-polish-v2 | stats
gec-train --config configs/train_ettin_68m.toml
gec-export onnx | quantize | calibrate | benchmark
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

- **Design Invariants (By Construction):**
  - Single-pass bidirectional tagging bounds latency linearly (`20.59 ms` P50 at `32 tokens` -> `45.42 ms` P50 at `128 tokens` on Ryzen 5 5600G) and structurally prevents free-form sequence rewriting.
  - Out-of-process worker termination guarantees `0 MiB` steady-state neural RAM retention when idle.
- **Behavior Near Rated Limits (Derating Zone):**
  - Inputs between `128` and `256` tokens remain well inside `< 1000 ms` (`150.99 ms` P95) but disable pass-2 iteration whenever pass-1 exceeds `110 ms`.
- **Failure Modes & Fault Recovery:**

| Fault Condition | Deterministic Error Code | Safe State & Recovery |
| :--- | :--- | :--- |
| Input `0 B` or `> 4096 B` | `ERR_INPUT_EMPTY` / `ERR_INPUT_TOO_LARGE` | Return raw text unmodified; caller chunks at paragraph boundary. |
| Protected spans `> 128` | `ERR_SPAN_OVERFLOW` | Return raw text unmodified; bypass Stage 3. |
| Placeholder missing, edited, or reordered | `ERR_PLACEHOLDER_CORRUPT` | Discard all edits; return raw text unmodified and log diagnostic trace. |
| Cumulative auto-edit ratio `> 0.25` | `ERR_EDIT_RATIO_EXCEEDED` | Discard auto-edits; return raw text unmodified. |
| Worker IPC or Stage 3 timeout (`> 250 ms`) | `ERR_INFERENCE_TIMEOUT` | Cancel request; surface Stage 2 deterministic suggestions or raw text. |
| Worker crash, OOM, missing DLL, or SHA-256 mismatch | `ERR_WORKER_CRASH` / `ERR_RUNTIME_UNAVAILABLE` / `ERR_MODEL_CORRUPT` | Reap worker handle, disable Stage 3 with cooldown backoff, keep Stages 1–2 active. |

- **Remaining `TBD` Disclosures:**
  - `ACTIVE_WORKER_RAM`, `COLD_WORKER_SPAWN_MS`, and the 100-cycle Windows 11 host idle-RSS soak profile remain `TBD` pending Rust `wg-gec-worker.exe` implementation.
  - Stage III Polish v2 (`configs/train_stage3_polish_v2.toml`) calibration constants will supersede the v1 `T_cal` / `tau_auto` / `tau_suggest` rows upon completion.

---

## 8. Appendices

### 8.1 Symbol Glossary

| Symbol | Definition | Unit |
| :--- | :--- | :--- |
| `S_onnx`, `S_bundle` | Quantized ONNX artifact size / total release bundle disk footprint | `MB` |
| `L_max` | Maximum UTF-8 input paragraph length | `B` |
| `T_max` | Maximum subword sequence length entering Stage 3 | `tokens` |
| `N_span_max` | Maximum protected technical spans per paragraph | `spans` |
| `R_edit_max` | Maximum permitted character Levenshtein edit ratio | `ratio` |
| `T_cal` | Post-quantization scalar temperature minimizing NLL | dimensionless |
| `tau_auto`, `tau_suggest` | Calibrated probability thresholds for `auto_correct` and `suggest` | probability |
| `M_idle_max`, `M_active_max` | Host idle RSS ceiling / peak worker working set | `MiB` |
| `t_unload`, `t_infer_max` | Worker idle exit timeout (`s`) / inference deadline (`ms`) | `s`, `ms` |

### 8.2 Normative References

- `SPEC-WG-GEC-IMPL-001` (Rev 0.3.0): Ettin-68M Local ONNX GEC Engine — Implementation & Integration Specification ([SPEC-WG-GEC-IMPL-001.md](SPEC-WG-GEC-IMPL-001.md)).
- `SPEC-META-001` (Rev 1.1.0): Formal Technical Specification Blueprint.
- `jhu-clsp/ettin-encoder-68m` (MIT License): [https://huggingface.co/jhu-clsp/ettin-encoder-68m](https://huggingface.co/jhu-clsp/ettin-encoder-68m).
- Omelianchuk et al. (BEA 2020): *GECToR — Grammatical Error Correction: Tag, Not Rewrite*, [https://aclanthology.org/2020.bea-1.16/](https://aclanthology.org/2020.bea-1.16/).
- Google Research `C4_200M` Synthetic GEC Dataset (CC-BY-4.0 / ODC-BY): [https://github.com/google-research-datasets/C4_200M-synthetic-dataset-for-grammatical-error-correction](https://github.com/google-research-datasets/C4_200M-synthetic-dataset-for-grammatical-error-correction).
- ONNX Runtime Quantization & CPU AVX2 Guidelines: [https://onnxruntime.ai/docs/performance/model-optimizations/quantization.html](https://onnxruntime.ai/docs/performance/model-optimizations/quantization.html).
- `pykeio/ort` Rust ONNX Runtime SessionBuilder Reference: [https://docs.rs/ort/latest/ort/session/builder/struct.SessionBuilder.html](https://docs.rs/ort/latest/ort/session/builder/struct.SessionBuilder.html).
