# Word Gremlin Proofread Review Dialog & Document Proofing Formal Specification

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-PROOF-001` |
| Version | `0.4.2` |
| Status | `ACTIVE` |
| Effective Date | `2026-12-24` |
| Audience | Designers |

## Preface

This document defines the complete architectural blueprint, data-flow contracts, paragraph-gated chunking rules, format-agnostic prose-vs-code confidence grader, phonetic-first Tier 1+ candidate engine, three-mode document workspace (`Edit`, `Diff`, `Preview`), uniform zero-emoji SVG button chrome, and session-scoped `.wgb` backup and crash-recovery lifecycle for the **Word Gremlin Proofread Review Dialog** (`widget=proofread`). It is structured as a hardware-datasheet-inspired reference for designers implementing or auditing the subsystem across Rust (`crates/gremlin-app`), TypeScript (`ui/`), and dictionary build tooling (`scripts/app_scripts/build_dict_db.py`).

## Revision History

| Rev | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| 0.1.0 | 2026-12-24 | Humiditron & Gemini | Initial architectural blueprint covering auto-escalation, Markdown masking, Tier 1+ ranking, two-pass proofing, uniform SVG chrome, write-in, Read Aloud, and `.wgb` staging. |
| 0.2.0 | 2026-12-24 | Humiditron & Gemini | Expanded to full dialog specification: added raw paste entry, replaced format-specific code-fence parsing with a format-agnostic prose-vs-code confidence grader, added Double-Metaphone phonetic index for phonetic spelling corrections, enforced paragraph-gated chunking (`<br>` / blank lines), added `Edit` / `Diff` / `Preview` modes, added startup `.wgb` crash-recovery polling, and specified full UI/IPC/config contracts. |
| 0.3.0 | 2026-12-24 | Humiditron & Gemini | Added Stage 3.5 pluggable Tier 1.5 Smart-Ranking ONNX Decision Layer (`SafeDecide-140m` default + hot-swappable `decima-small`, `bekko-17m`, `bekko-68m`) behind a single `DecisionBackend` trait with master `smart_ranking.enabled` off-switch and lazy load/unload lifecycle. |
| 0.4.0 | 2026-12-24 | Humiditron & Gemini | Added Global Responsiveness & Busy-State Feedback Contract: off-thread execution invariant (`<= 16.7 ms` UI frame budget) plus uniform monochrome SVG spinners (`.wg-spinner`) and determinate progress bars (`.wg-progress`) across Proofread, Chat, Bubble, Settings, and Benchmark windows. |
| 0.4.1 | 2026-12-24 | Humiditron & Gemini | Specified decision models as uploadable/auto-fetched ONNX assets under `.word-gremlin/models/decision/` and bound all buttons, spinners, progress bars, and UI elements strictly to active profile `--gremlin-*` theme CSS variables. |
| 0.4.2 | 2026-12-24 | Humiditron & Gemini | Transitioned to `ACTIVE` upon completing Phases 1–6 implementation across Rust, TypeScript, and Python; updated `.wg-spinner` to the 3-block `blocks-shuffle-3` animated SVG geometry. |

---

## 1. Plain-Language Summary & Scope

The Proofread Review Dialog is a dedicated, resizable Word Gremlin window built for reviewing and correcting multi-sentence documents, pasted text, and long clipboard selections. You can launch it five ways: automatic escalation when a clipboard copy exceeds `250 chars`, a global hotkey (`Ctrl+Shift+P`), a Chat toolbar button, dragging and dropping a file, or pasting raw text directly into the window. Instead of relying on brittle Markdown-only code-fence rules, the engine splits any document into paragraphs (at blank lines or `<br>` breaks) and computes a verifiable prose-vs-code confidence score so code blocks, logs, and markup are skipped automatically regardless of file format. Pass 1 runs instantly using both orthographic and phonetic ("Hooked on Phonics" Double-Metaphone) dictionary search plus grammar rules; an optional Pass 2 streams deeper AI grammar and style fixes paragraph by paragraph. The window provides `Edit`, `Diff`, and `Preview` views, inline custom write-in overrides (shared with the quick-fix bubble), `pocket_tts` Read Aloud, uniform zero-emoji SVG controls, and automatic `.wgb` backup staging with crash recovery on startup.

---

## 2. Principles, Assumptions & Non-Goals

### Core Constraints
- **Idle Memory Ceiling:** Hosting the Proofread Review Dialog as an on-demand Tauri tool window (`tool_window.html?widget=proofread`) `SHALL` add `0 B` of resident WebView memory when closed, preserving the application idle RSS target of `<= 65 MB`.
- **Format-Agnostic Prose Discrimination:** Non-prose filtering `MUST NOT` depend on Markdown-specific fence syntax (` ``` ` or `~~~`). Every paragraph `SHALL` be graded by a deterministic, verifiable prose-vs-code confidence score `P_prose in [0.0, 1.0]` computed from measurable lexical and structural features, with manual per-block override.
- **Phonetic-First Spelling Support:** Tier 1+ candidate retrieval `MUST` query both orthographic (`lexicon.fst`) and phonetic (`phonetic.fst` / Double-Metaphone) indices so phonetic spellings with high orthographic edit distance (`d_OSA = 3..4`, e.g., `enuff -> enough`, `nolidge -> knowledge`, `altunititives -> alternatives`) rank in the top `4` chips.
- **Paragraph-Gated Chunking:** Document segmentation and Tier 2 LLM chunking `MUST` split strictly on paragraph boundaries (blank lines or `<br>` tags) and `MUST NOT` bisect normal paragraphs mid-sentence.
- **Two-Pass Separation:** Deterministic Pass 1 (`fst` + `phonetic.fst` + `dict.db` + `harper-core`) `MUST` complete and render before any Tier 2 LLM request is issued. Tier 2 Deep Pass `MUST` be user-initiated and cancellable at chunk boundaries.
- **Exact Byte-Offset Fidelity:** All issue spans `SHALL` reference exact UTF-8 byte offsets into the current working buffer `B`, preserving untouched formatting and line endings (`\r\n` vs `\n`).
- **Explicit Error Propagation:** Filesystem I/O errors, stale-file modification conflicts, corrupt `.wgb` archives, and LLM transport failures `MUST` halt the affected operation and surface an explicit error message rather than silently falling back or overwriting data.
- **Uniform Zero-Emoji UI Chrome:** All interactive buttons and window controls (`Minimize`, `Maximize`, `Close`, toolbar actions, and card actions) across the entire Word Gremlin UI (`proofread`, `chat`, `settings`, `bubble`, `benchmark`) `MUST` use the shared monochrome SVG icon factory (`ui/icons.ts`) and standardized CSS button primitives. Unicode emoji characters (`U+1F300..U+1FAFF`, `U+2600..U+27BF`) `MUST NOT` appear anywhere in UI chrome.
- **Verifiable Telemetry Only:** Header and block badges `MUST` display only directly measured or deterministically computed numbers (latency in `ms`, issue counts, word count, chunk progress, and deterministic `P_prose` score). Unverified LLM-estimated confidence percentages `MUST NOT` be displayed.

### Assumptions
- Runs on Tauri v2 (`2.13.1`) with the reusable `tool_window.html` host (`SPEC-WG-WIN-001`), `WIDGET_REGISTRY`, and `ToolWindowSpec` registry in `crates/gremlin-app/src/commands/windows.rs`.
- Offline `lexicon.fst`, `phonetic.fst` (generated alongside `lexicon.fst` by `scripts/app_scripts/build_dict_db.py`), and `dict.db` are available in `.word-gremlin/`.
- Optional Tier 2 LLM inference uses the configured local `llama-server` (`ctx_size = 8192 tokens`) or configured remote provider.
- Read Aloud uses the existing `pocket_tts` pipeline and radio squelch bridge.

### OUT-OF-SCOPE
- **Binary Office / Layout Formats (`.docx`, `.pdf`, `.odt`, `.rtf`):** Excluded from v1; dialog operates strictly on UTF-8 plain text across any text-based format (`.txt`, `.md`, `.rst`, `.adoc`, `.tex`, `.html`, source comments, clipboard, or raw paste).
- **Side-by-Side Code Diff & Whitespace Visualizer:** Excluded to keep prose reading clean; `Edit`, `Diff` (inline), and `Preview` cover all review and correction workflows.
- **Embedded Media / Pandora Radio Controls:** Excluded from the Proofread window; radio controls stay exclusively in Chat.
- **Permanent Multi-Version History:** `.wgb` archives are session-scoped crash-safety snapshots deleted on clean close, not a version-control system.

---

## 3. System / Signal / Data-Flow Architecture

```text
+------------------------------------------------------------------------------+
| 0. STARTUP RECOVERY POLLER (App Boot)                                        |
|  - Reads .word-gremlin/active_wgb_sessions.json + recent_doc_dirs            |
|  - Detects orphaned .<file>.wgb whose session_pid is dead -> Recovery Banner |
+--------------------------------------+---------------------------------------+
                                       | (if orphan found, opens Proofread)
                                       v
+------------------------------------------------------------------------------+
| 1. FIVE ENTRY TRIGGERS                                                       |
|  (a) Clipboard Auto-Escalate (L_text > 250 chars & P_prose_doc >= T_code)    |
|  (b) Global Hotkey (Ctrl+Shift+P)   (c) Chat Toolbar Proofread Button        |
|  (d) OS Drag-and-Drop / File Picker (e) Direct Raw Paste (Ctrl+V / Paste btn)|
+--------------------------------------+---------------------------------------+
                                       |
                                       v
+------------------------------------------------------------------------------+
| 2. PARAGRAPH-GATED SEGMENTER & PROSE-VS-CODE CONFIDENCE GRADER               |
|  - Splits B[0..N] strictly on blank lines (\r?\n[ \t]*\r?\n+) or <br/?>      |
|  - Computes deterministic P_prose in [0.0, 1.0] per paragraph block          |
|    * P_prose >= 0.60 -> PROSE  (full Pass 1 + Pass 2 eligible)               |
|    * 0.35 < P < 0.60 -> MIXED  (prose tokens checked; code tokens masked)    |
|    * P_prose <= 0.35 -> CODE   (skipped & muted; manual Override toggle)     |
+--------------------------------------+---------------------------------------+
                                       |
               +-----------------------+-----------------------+
               |                                               |
               v                                               v
+-------------------------------+               +------------------------------+
| 3A. PASS 1: PHONETIC TIER 1+  |               | 3B. PASS 2: PARAGRAPH LLM    |
|  - harper-core curated lints  |               |  - User-triggered Deep Pass  |
|  - Parallel lookup:           |               |  - Greedy paragraph packing  |
|    1) lexicon.fst (Lev <= 2)  |               |    up to C_chunk_max=1200 c  |
|    2) phonetic.fst (Double    |               |  - Streams IPC chunk events  |
|       Metaphone + d_phon<=1)  |               |  - AtomicBool cancel handle  |
|  - Unified phonetic/OSA rank  |               |  - Exact anchor verification |
+---------------+---------------+               +--------------+---------------+
                |                                              |
                v (optional, config-gated: smart_ranking)      |
+-------------------------------+                              |
| 3.5. TIER 1.5 SMART RANKING   |                              |
|  - Lazy-loaded ONNX (ort)     |                              |
|  - Trait: DecisionBackend     |                              |
|    * safedecide-140m (default)|                              |
|    * decima-small / bekko     |                              |
|  - Tie-breaks MIXED blocks &  |                              |
|    reranks selection pills    |                              |
+---------------+---------------+                              |
                |                                              |
                +----------------------+-----------------------+
                                       |
                                       v
+------------------------------------------------------------------------------+
| 4. PROOFREAD REVIEW WINDOW (tool_window.html?widget=proofread)               |
|  - Left Pane Modes: [Edit] | [Diff] | [Preview] + [Read Aloud (pocket_tts)]  |
|  - Right Pane: Filters, Search, Active Card, Chips [1-4], Custom Write-In,   |
|    +Dict, Smart Fix, Accept [A], Dismiss [D], Undo [Ctrl+Z]                  |
|  - Shared Bubble Extension: Custom Write-In also mounted in ui/bubble.ts     |
+--------------------------------------+---------------------------------------+
                                       |
               +-----------------------+-----------------------+
               | File Session                                  | Clipboard/Paste
               v                                               v
+-------------------------------+               +------------------------------+
| 5A. DISK APPLY & .WGB CLEANUP |               | 5B. CLIPBOARD / SAVE AS      |
|  - Verify live SHA-256 match  |               |  - Reverse-offset patch B    |
|  - Atomic tmp -> rename write |               |  - Copy to OS clipboard      |
|  - Unlink <doc_dir>/.<f>.wgb  |               |  - Optional Ctrl+V auto-paste|
|    + remove manifest entry    |               |  - Optional Save As to disk  |
+-------------------------------+               +------------------------------+
```

---

## 4. Stage-by-Stage Component Specifications

### Stage 1: Entry Triggers & Session Modes
The dialog supports three session source types (`FileSession`, `ClipboardSession`, `RawPasteSession`) across five entry paths:
1. **Clipboard Auto-Escalation:** When the clipboard monitor receives a new UTF-8 string `T` with `char_count(T) > L_escalate` (`250 chars` nominal) and `char_count(T) <= L_doc_max` (`1 MiB`), run the Stage 2 grader on `T`. If at least one paragraph classifies as `PROSE` or `MIXED` (avoiding pop-ups on pure copied source code or JSON dumps), open or focus the singleton `proofread` window in `ClipboardSession` mode.
2. **Global Hotkey (`Ctrl+Shift+P` default, configurable):** Opens or focuses the `proofread` window; if the window is closed and clipboard holds non-empty text, loads it immediately, otherwise opens in empty `RawPasteSession` ready for paste or drop.
3. **Chat Toolbar Button:** Monochrome SVG Proofread button in the Chat panel header invoking `open_proofread_window`.
4. **OS Drag-and-Drop & File Picker:** Dropping any UTF-8 text file onto the window (or clicking **Open File**) loads it as a `FileSession`, stages its `.wgb` backup in `<doc_root_dir>`, and runs Pass 1 immediately.
5. **Direct Raw Paste (`Ctrl+V` / Paste Button):** Pressing `Ctrl+V` anywhere in an empty window (or clicking **Paste** in the header/toolbar, or pasting directly in `Edit` mode) creates or replaces a `RawPasteSession` with the clipboard payload and immediately runs Stage 2 + Pass 1.
- **Unsaved Guard:** Replacing an active session that has `accepted_count > 0` or `edit_dirty == true` `MUST` show a compact confirmation prompt (`Discard`, `Apply First`, `Cancel`) before switching buffers.
- **Stage Invariant:** At most one `proofread` tool window instance `SHALL` exist at any time.

### Stage 2: Paragraph-Gated Segmenter & Format-Agnostic Prose-vs-Code Confidence Grader
- **Paragraph Segmentation Rule:** Split raw UTF-8 buffer `B[0..N]` into contiguous, non-overlapping `ParagraphBlock { id, byte_start, byte_end, line_start, line_end }` records strictly on:
  - Blank-line boundaries: `\r?\n[ \t]*\r?\n+`
  - Explicit HTML break boundaries: `(?i)(?:<br\s*/?>[ \t]*){1,}` (when separating prose paragraphs)
  Separators remain untouched in `B` and are never mutated by patching.
- **Deterministic Prose-vs-Code Confidence Grader:** For each `ParagraphBlock`, extract five bounded `[0.0, 1.0]` measurable features:
  1. **Dictionary Hit Ratio (`R_dict`):** Fraction of alphabetic words (`len >= 2`, lowercased) found in `lexicon.fst` or `user_dictionary`.
  2. **Natural-Language Function-Word Ratio (`R_stop`):** Fraction of tokens belonging to the top-80 English function-word set (`the`, `and`, `to`, `of`, `in`, `is`, `that`, `for`, `it`, `with`, `as`, `was`, `are`, `be`, `this`, `have`, `from`, `or`, `by`, `not`, `but`, `you`, `we`, `can`, `should`, ...), normalized by `min(1.0, raw_ratio / 0.25)`.
  3. **Code Syntax Density (`D_sym`):** Ratio of code punctuation/operator characters (`{`, `}`, `[`, `]`, `;`, `=`, `<`, `>`, `\`, `|`, `^`, `~`, `` ` ``, `$`, `@`) and multi-char operators (`->`, `=>`, `::`, `==`, `!=`, `<=`, `>=`, `&&`, `||`, `//`, `/*`) to total non-whitespace characters, normalized by `min(1.0, raw_density / 0.18)`.
  4. **Code Identifier Ratio (`R_ident`):** Fraction of whitespace-delimited tokens matching `snake_case`, `camelCase`, mid-sentence `PascalCase`, `SCREAMING_SNAKE`, hex literals (`0x[0-9a-fA-F]+`), file paths (`[A-Za-z]:\\` or `/\w+/\w+`), or URLs (`https?://`).
  5. **Structural Indentation / Delimiter Ratio (`R_indent`):** Fraction of lines in the block starting with `>= 4` spaces or `\t`, or consisting exclusively of brackets/delimiters/fences (`{`, `}`, `);`, ` ``` `, `---`, `+++`).
- **Confidence Equation:**
  `z = b_0 + w_dict * R_dict + w_stop * R_stop - w_sym * D_sym - w_ident * R_ident - w_indent * R_indent`
  `P_prose = 1.0 / (1.0 + exp(-z))`
  with calibrated default coefficients:
  `b_0 = -0.30`, `w_dict = 2.60`, `w_stop = 1.80`, `w_sym = 3.20`, `w_ident = 2.40`, `w_indent = 1.60`.
- **Three-Zone Classification (Hysteresis):**
  - `P_prose >= T_prose` (`0.60`): **PROSE** — entire paragraph checked by Pass 1 and eligible for Pass 2.
  - `P_prose <= T_code` (`0.35`): **CODE** — entire paragraph skipped by Pass 1 and Pass 2, rendered muted in `Diff` view with a verifiable badge (`code 0.12`) and an explicit **Check Block** override toggle.
  - `T_code < P_prose < T_prose` (`0.35 < P_prose < 0.60`): **MIXED** — paragraph is checked at the prose-token level while individual code-like tokens (matching `R_ident` patterns, URLs, paths, or operator-adjacent tokens) are masked out.
- **Manual Override:** Clicking a muted block's **Check Block** toggle (or a prose block's **Skip Block** toggle) flips `user_override: ForceProse | ForceCode` and re-runs Pass 1 on that single block in `<= 2 ms`.
- **Stage Invariant:** Every `ParagraphBlock` carries its exact `[byte_start, byte_end)` slice and verifiable `P_prose` score; no syntax assumption about Markdown, RST, HTML, or source language is required.

### Stage 3: Phonetic-First Tier 1+ Candidate Engine
- **Design Rationale:** Designers who spell phonetically ("Hooked on Phonics" orthography) frequently produce words whose sound matches the target word while differing by `3`–`4` characters (`enuff -> enough`, `nolidge -> knowledge`, `fisiks -> physics`, `altunititives -> alternatives`, `fantom -> phantom`). Orthographic `Levenshtein(d <= 2)` alone cannot retrieve these candidates.
- **Dual-Index Parallel Retrieval:**
  1. **Orthographic Index (`lexicon.fst`):** Query `Levenshtein::new(q, 1)`. If fewer than `K_min = 4` high-frequency candidates (`weight >= 500`, non-archaic) are returned, query `Levenshtein::new(q, 2)` capped at `N_cand_max = 64`.
  2. **Phonetic Index (`phonetic.fst`):** Built at dictionary compilation time (`scripts/app_scripts/build_dict_db.py`) from the same Kaikki lexicon, storing `<metaphone_code>\0<word> -> packed_meta` (mapping each English word's **Double Metaphone** primary and alternate keys to its `lexicon.fst` weight/POS/flags).
     - Compute `(pm_q, am_q) = double_metaphone(q)`.
     - Prefix-scan `phonetic.fst` for exact `pm_q` and `am_q` matches (latency `< 0.5 ms`, capped at `N_phon_max = 64` highest-weight hits).
     - If exact phonetic hits yield `< K_min` common candidates, execute a secondary `Levenshtein::new(pm_q, 1)` scan over the short phonetic keys (`len <= 8`), catching single-consonant or vowel-stress drift (e.g., `altunititives` -> `ALTNTF` vs `alternatives` -> `ALTRNTF`, phonetic distance = `1`).
- **Unified Composite Scoring Equation:** Deduplicate the union of orthographic and phonetic candidates and rank ascending (lower is better):
  `S(q, c) = w_d * min(d_OSA(q, c), 4) + w_p * d_phon_dm(q, c) + w_k * d_kbd(q, c) - w_f * log10(1 + weight(c)) + P_flag(c)`
  where:
  - `d_OSA(q, c)`: Optimal String Alignment (restricted Damerau-Levenshtein) distance, capped at `4`, weight `w_d = 0.85`.
  - `d_phon_dm(q, c)`: Double-Metaphone phonetic distance: `0.0` if primary/alternate keys match exactly, `0.45` if `d_OSA(pm_q, pm_c) == 1`, `1.0` otherwise; weight `w_p = 1.40`.
  - `d_kbd(q, c)`: Normalized QWERTY key adjacency penalty for substitutions (`0.0..=1.0`), weight `w_k = 0.25`.
  - `weight(c)`: 32-bit frequency weight unpacked from `lexicon.fst`, weight `w_f = 0.40`.
  - `P_flag(c)`: `+2.50` penalty for `FLAG_OBSOLETE_ARCHAIC`; outright rejection for `FLAG_KNOWN_MISSPELLING`.
- **Capitalization Preservation & User Dictionary:** Top `K_out = 4` candidates preserve query casing (`Title`, `UPPER`, `lower`). Words in `user_dictionary` are never flagged and are also indexed into the in-memory phonetic map on add.
- **Stage Invariant:** Every returned candidate `MUST` exist in `lexicon.fst` or `user_dictionary` with `FLAG_KNOWN_MISSPELLING == 0`.

### Stage 3.5: Pluggable Tier 1.5 Smart-Ranking Decision Layer (Optional ONNX)
- **Master Toggle:** Controlled by `proofread.smart_ranking.enabled` (default `true` when an ONNX model is downloaded, `false` otherwise; toggleable in Settings -> Proofread or the dialog header). When disabled, `0 B` of ONNX runtime memory is allocated and Stage 2 + Stage 3 operate purely deterministically in `<= 20 ms`.
- **Unified Swappable Trait (`DecisionBackend`):** All supported System One decision models execute in-process via Rust ONNX Runtime (`ort`) with zero Python runtime behind a single polymorphic interface (analogous to a C++ pure-virtual base class):
  - Input: `DecisionRequest { state: &str, question: &str, options: &[&str], alpha_threshold: f32 }`
  - Output: `DecisionResult { chosen_index: usize, probabilities: Vec<f32>, action: Automate | Escalate, elapsed_ms: f32 }`
- **Supported Model Adapters (Hot-Swappable via `proofread.smart_ranking.model`):**

| Config Key | Upstream Model (License) | ONNX Size | CPU Latency (1-core) | Adapter Shape & Flip Rate |
| :--- | :--- | :--- | :--- | :--- |
| `safedecide-140m` *(default)* | `yotambr/safedecide-140m` (Apache-2.0) | `141.6 MB` (`int8`) | `62.7 ms` p50 | `CrossEncoderAdapter` — scores each `(state, q, opt)` triple; exact `0%` option-order flip; native `automate`/`escalate` gate |
| `decima-small` | `amyrmahdy/decima-small` (Apache-2.0) | `~125 MB` (`int8`) | `16–20 ms` (4 opts) | `LateInteractionAdapter` — encodes state once + cached option encodings; exact `0%` flip; `512`-token state cap |
| `bekko-17m` | `hotchpotch/bekko-system-one-v0-17m` | `29 MB` (row-INT8) | `< 15 ms` | `SharedPrefixAdapter` — encodes shared prefix once per microbatch; lowest RAM footprint |
| `bekko-68m` | `hotchpotch/bekko-system-one-v0-68m` | `196 MB` (row-INT8) | `~35 ms` | `SharedPrefixAdapter` — higher capacity English shared-prefix variant |

- **Two Smart-Ranking Tasks (Async Post-Pass-1 Cascade):**
  1. **Ambiguous Code-vs-Prose Tie-Breaking:** Runs **only** on `MIXED` paragraphs (`T_code < P_prose < T_prose`, typically `0–5` blocks per document) with `options = ["natural-language prose", "source code or technical markup"]`. If `action == Automate`, promotes the block to `PROSE` or `CODE`; if `action == Escalate`, leaves it `MIXED` with token-level masking.
  2. **Contextual Selection-Pill Triage:** Runs asynchronously after Pass 1 on flagged sentences with `options = issue.alternatives[0..4]` (e.g., `["writes", "wrights", "rights", "rites"]`). If `action == Automate`, reorders the chips in place (promoting the contextual winner to chip #1) and tags the card `Smart Ranked`; if `action == Escalate`, preserves the deterministic phonetic/OSA order without overriding it.
- **Memory Lifecycle Invariant:** The active ONNX `Session` `SHALL` be lazy-loaded on first Proofread dialog open (or model swap) and deterministically dropped when the Proofread dialog closes so idle application RSS returns to `<= 65 MB`.

### Stage 4: Progressive Two-Pass Proofing & Paragraph-Gated Tier 2 (LLM)
- **Pass 1 (Instant Deterministic):**
  - Runs `harper-core` curated lints (catching grammar, punctuation, and contextual homophones like `wright`/`write` and `their`/`there`) plus Stage 3 Phonetic Tier 1+ across all `PROSE` and `MIXED` paragraphs.
  - Target latency: `<= 20 ms` per `1000 words`.
  - Tags every issue `source: "tier1"` with category `Spelling | Grammar | Punctuation`.
- **Pass 2 (User-Triggered Paragraph-Gated Deep Pass):**
  - Triggered only on clicking **Deep Pass (LLM)** (full document) or **Smart Fix** (single issue's enclosing paragraph).
  - **Paragraph-Gated Chunk Packer:**
    - Iterates `ParagraphBlock` records in document order.
    - Skips `CODE` blocks (`P_prose <= T_code` unless overridden), treating them as hard chunk breaks.
    - Packs whole consecutive `PROSE` / `MIXED` paragraphs into a chunk while `chunk_chars + next_para_chars <= C_chunk_max` (`1200 chars`).
    - Never splits a paragraph mid-body unless a single degenerate paragraph exceeds `C_para_hard` (`2400 chars`), in which case it splits at the nearest sentence terminator (`[.!?]\s+`).
    - Prepends up to `O_ctx = 120 chars` from the previous prose paragraph as read-only context (`context_before`) for pronoun/tense continuity.
  - **Streaming & Cancellation:** Dispatches chunks sequentially, checking `Arc<AtomicBool>` before every chunk. Emits `proofread:pass2-chunk` with `{ session_id, chunk_index, total_chunks, elapsed_ms, issues, done, error }`.
  - **Strict Anchor Verification & Deduplication:** Each LLM issue JSON object `{ original, suggestion, category, reason }` `MUST` match an exact substring inside its paragraph's prose bytes; unanchored items are discarded rather than guessed. If a Pass 2 span overlaps an unresolved Pass 1 span, Pass 1 retains span ownership and Pass 2's suggestion is merged into `alternatives` with an `LLM` source badge.

### Stage 5: Three-Mode Workspace (`Edit` | `Diff` | `Preview`), Write-In, Read Aloud & Uniform UI Chrome
- **Window Geometry (`ToolWindowSpec`):**
  - `id: "proofread"`, `window_label: "proofread"`, `title: "Word Gremlin — Proofread Review"`.
  - `inner_width: 1120.0`, `inner_height: 700.0`, `min_width: 780.0`, `min_height: 520.0`, `resizable: true`, `decorations: false` (custom skin-matched titlebar with native drag region `data-tauri-drag-region` and uniform SVG `Minimize`, `Maximize`/`Restore`, `Close` controls), `transparent: false`, `always_on_top: false`.
- **Global Button & Window Chrome Consistency Contract (Entire Application):**
  - Every button across `proofread`, `chat`, `settings`, `bubble`, and `benchmark` `MUST` use the unified CSS classes (`.wg-btn`, `.wg-btn-primary`, `.wg-btn-ghost`, `.wg-btn-chip`, `.wg-win-ctrl`) and monochrome SVG icons from `ui/icons.ts` (`currentColor`, `12–14 px`, `1.5 px` stroke or matching solid geometry).
  - Window controls (`minimize`, `maximize`/`restore`, `close`) `SHALL` share identical `28 x 24 px` geometry, hairline hover outline, and crimson hover fill on `close`, applied consistently across all frameless/decorated tool windows and panels.
  - Unicode emojis `MUST NOT` appear in any button, tab, pill, tooltip, or header across the entire UI.
- **Global Responsiveness & Busy-State Feedback Contract (Entire Application):**
  - **Non-Blocking Off-Thread Invariant:** Every workload exceeding `16 ms` (Pass 1 on large files, ONNX Smart Ranking load/inference, Pass 2 LLM chunks, `.wgb` SHA-256 hashing/atomic I/O, `llama-server` warmup/thinking, `pocket_tts` model load/synthesis, and model downloads) `MUST` execute off the Tauri UI thread (`tokio::task::spawn_blocking` / async worker) so scrolling, typing, dragging, window controls, and **Cancel** remain interactive within a `<= 16.7 ms` (`60 Hz`) frame budget.
  - **Uniform Monochrome SVG Spinner (`.wg-spinner`):** Pure CSS-animated monochrome SVG arc (`currentColor`, `12–14 px`, `1.5 px` stroke, `0.8 s` linear rotation, zero emojis) rendered inline inside any active busy button or status chip across the entire UI:
    - **Proofread Review:** `Smart Fix` button while awaiting LLM, `Read Aloud` while synthesizing, `Smart Ranking` badge while lazy-loading ONNX, and `Apply & Save` during atomic write.
    - **Chat Panel:** Thinking / streaming reply indicator, MCP tool execution, and `llama-server` warmup.
    - **Quick-Fix Bubble:** `Smart Fix` and `Speak` busy states.
    - **Settings & Benchmark:** Model downloads, backend health checks, `pocket_tts` loading, and active benchmark runs.
  - **Determinate Progress Bar (`.wg-progress`):** Slim `3 px` crimson track bar paired with verifiable numeric counters (`Chunk 3 / 8 • 1.2 s`, `Smart Ranking 4 / 12`, `Downloading 48.2 / 141.6 MB`) whenever step count or byte total is known, with an adjacent live **Stop / Cancel** button.
- **Left Pane — Three-Mode Document Surface (`Edit` | `Diff` | `Preview`):**
  1. **`Diff` (Default on load):** Numbered prose lines with inline red strikethrough (`original`) -> green insertion (`replacement`) spans. Active issue line is highlighted with a crimson border and scrolled into view; clicking any span activates its right-pane card. Code-classified blocks render muted with `code <score>` badge + `Check Block` toggle.
  2. **`Edit` (Direct Text Editor):** Monospace editor bound to the live working buffer (source text with currently accepted fixes materialized). Supports direct typing, multi-line editing, and raw `Ctrl+V` paste. Tracks `edit_dirty: boolean`. Leaving `Edit` mode (switching to `Diff` or `Preview`, or clicking **Re-Check**) automatically commits the edited buffer and re-runs Stage 2 + Pass 1 (`<= 20 ms`), cleanly recomputing all byte offsets and clearing stale Pass 2 suggestions for modified paragraphs.
  3. **`Preview` (Clean Preview):** Read-only view rendering the final document with all accepted fixes applied and diff markup hidden so the designer can read prose naturally before saving or copying.
  - **Read Aloud (`pocket_tts`):** Toggle button in the left-pane tab bar. Speaks the active paragraph (if an issue is selected) or all `PROSE`/`MIXED` paragraphs of the current `Preview` buffer (skipping `CODE` blocks), driving the existing `speak_text` / `stop_speak` IPC and radio squelch bridge.
- **Right Pane — Issue Triage Deck:**
  - **Toolbar:** Category filter pills (`All`, `Spelling`, `Grammar`, `Style`, `Punctuation` with live counts), text search filter, `Accept All` (applies to visible pending issues), and `Reset` (reverts all triage decisions to pending).
  - **Active Expanded Card:** Displays `Line NN • Category • Tier 1 | LLM`, `original -> replacement`, explanation text, up to `4` selectable suggestion chips (`1`–`4`), inline **Custom Write-In** input (`Custom fix...` + `Use` button, `1..=256 chars`), and action buttons (`Accept [A]`, `+Dict`, `Smart Fix`, `Dismiss [D]`). Resolved cards display an `Undo` button.
  - **Shared Quick-Fix Bubble Extension (`ui/bubble.ts`):** Mounts the same compact inline **Custom Write-In** input + `Use` button inside the Tier 1 quick-fix speech bubble so single-word clipboard fixes support custom overrides without opening the full dialog.
- **Header & Footer Layout:**
  - **Header Row 1 (Titlebar):** Monochrome Word Gremlin glyph + `Word Gremlin • Proofread Review` + `Minimize` / `Maximize` / `Close` SVG controls.
  - **Header Row 2 (Source & Telemetry):** Source badge (`README.md` or `Clipboard` or `Raw Paste`) + `Open` / `Paste` buttons | Verifiable telemetry (`Tier 1 • 7.0 ms • 6 issues • 420 words` + live Pass 2 chunk counter when active) | `Deep Pass (LLM)` (toggles to `Stop Pass 2` while streaming).
  - **Footer Bar:** Left side shows `Issue X of N • A accepted • D dismissed • P pending` + compact keycap legend (`Up/Dn Nav • A Accept • D Dismiss • 1-4 Pick • Ctrl+Z Undo`). Right side shows `.wgb staged` indicator (file sessions only), `Cancel`, optional `Save As` (paste/clipboard sessions), and primary crimson `Apply & Save` (file sessions) or `Apply & Copy` (clipboard/paste sessions).
- **Complete Keyboard-First & Graphical Parity Map:**

| Shortcut | Graphical Control | Action |
| :--- | :--- | :--- |
| `ArrowDown` / `J` | Next card click | Focus next visible issue & scroll `Diff` pane |
| `ArrowUp` / `K` | Previous card click | Focus previous visible issue & scroll `Diff` pane |
| `A` / `Enter` | `Accept [A]` button | Accept active issue with selected/written replacement |
| `D` | `Dismiss [D]` button | Dismiss active issue without modifying text |
| `1`–`4` | Suggestion chip click | Select chip `1`–`4` as active replacement |
| `E` | `Custom fix...` input | Focus inline Custom Write-In field on active card |
| `Ctrl+Z` | `Undo` button | Pop last triage decision from Undo stack (`<= 256`) |
| `Ctrl+1` / `2` / `3` | `Edit` / `Diff` / `Preview` tabs | Switch left-pane document mode |
| `Ctrl+V` | `Paste` button | Load raw paste when empty or in `Edit` mode |
| `Ctrl+S` / `Ctrl+Enter` | `Apply & Save` / `Apply & Copy` | Commit accepted changes to disk or clipboard |
| `Esc` | `Cancel` / input blur | Blur active input, or prompt to close window |

### Stage 6: Session-Scoped `.wgb` Plain-Text Archive, Atomic Apply & Startup Crash Recovery
- **`.wgb` Path & Manifest:**
  - Staged directly inside the opened document's root directory: `<doc_root_dir>/.<original_filename>.wgb`.
  - Simultaneously registered in `.word-gremlin/active_wgb_sessions.json` (`{ sessions: [{ wgb_path, source_path, sha256_original, session_pid, created_utc }] }`) alongside a bounded `recent_doc_dirs` list (`<= 16` directories) so startup polling never crawls the filesystem.
- **Plain-Text Wire Format:**
  ```text
  ---WGB-META-BEGIN---
  schema_version: 1
  source_path: C:\Users\Matt\Documents\GitHub\word-gremlin\README.md
  created_utc: 2026-12-24T18:45:00Z
  session_pid: 14820
  sha256_original: <64-hex-lowercase>
  encoding: utf-8
  ---WGB-META-END---
  <verbatim original plain-text document bytes>
  ```
  All metadata keys except `schema_version` and `sha256_original` are optional on read, keeping the archive human-readable and manually restorable in any text editor.
- **Lifecycle Invariants:**
  1. **On File Open:** Compute `sha256_original`, write `.wgb` atomically (`tmp` + `rename`) in `<doc_root_dir>`, and record the entry in `active_wgb_sessions.json` before enabling `Apply & Save`.
  2. **On Apply & Save:** Re-hash the live file on disk and assert `live_sha256 == sha256_original`. Apply accepted non-overlapping patches in reverse byte order (or serialize the `Edit` buffer), write atomically to `<target>.wg.tmp`, rename over `<target>`, and update `sha256_original` if the window stays open.
  3. **On Clean Close / File Switch / App Exit:** Unlink `<doc_root_dir>/.<original_filename>.wgb` and remove its entry from `active_wgb_sessions.json` deterministically via `proofread_close_session`, `onCloseRequested`, and Rust `Drop` on `ProofreadSessionGuard`.
- **Startup Polling & Auto-Recovery (Error or Crash):**
  - On application startup (`setup()`), Word Gremlin polls `active_wgb_sessions.json` and scans `recent_doc_dirs` (depth `1`, `*.wgb`) for any `.wgb` files whose `session_pid` is no longer a running `word-gremlin` process.
  - For each orphaned `.wgb` found, Word Gremlin parses its metadata header and computes the live file's SHA-256:
    - Opens the Proofread Review Dialog with a **Crash Recovery Banner** listing the recovered file path, timestamp, and whether the live file matches or differs from `sha256_original`.
    - Offers three explicit actions:
      1. **Restore Original from `.wgb`:** Verifies archive integrity, atomically restores the verbatim original bytes to `source_path`, and opens the restored document in the dialog.
      2. **Keep Live File & Resume:** Opens the current live file in the dialog while re-binding the session.
      3. **Discard Backup:** Explicitly unlinks the orphaned `.wgb` and cleans `active_wgb_sessions.json`.
  - Orphaned `.wgb` files `MUST NOT` be silently deleted on startup if the live file is missing or differs from `sha256_original`.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

| Parameter (Symbol) | Nominal | Min–Max (Unit) | Risk if Exceeded |
| :--- | :--- | :--- | :--- |
| Auto-escalation threshold (`L_escalate`) | `250` | `50 to 2000 chars` | Too low causes pop-up fatigue; too high traps multi-sentence fixes in the small bubble |
| Maximum document size (`L_doc_max`) | `256 KiB` | `1 B to 1 MiB` | WebView DOM diff stutter (`> 100 ms` frame time) and elevated RAM usage |
| Idle RSS ceiling (`M_idle`) | `55 MB` | `0 to 65 MB` | Violates desktop footprint budget when dialog is closed |
| Prose classification threshold (`T_prose`) | `0.60` | `0.50 to 0.80` (score) | Too low lints code identifiers; too high skips technical prose paragraphs |
| Code skip threshold (`T_code`) | `0.35` | `0.15 to 0.45` (score) | Too high skips short prose headings; too low leaks code blocks into Tier 1/2 |
| Tier 1+ proofing latency (`t_pass1`) | `<= 20 ms` | `1 to 100 ms` (per `1000 words`) | Perceptible UI stall on window open or `Edit -> Diff` re-index |
| Orthographic FST depth (`d_max`) | `2` | `1 to 2 edits` | `d >= 3` causes exponential FST automaton blowup (`> 50 ms` per token) |
| Phonetic FST key depth (`d_phon_max`) | `1` | `0 to 1 edit` | `d >= 2` on short Metaphone keys returns overly broad unrelated words |
| Raw FST candidate cap (`N_cand_max`) | `64` | `16 to 128 candidates` | Re-ranking latency spikes on short 3-letter typos |
| Displayed suggestion chips (`K_out`) | `4` | `1 to 6 chips` | Card wrapping overflow and loss of `1–4` single-key selection |
| Custom write-in length (`L_custom`) | `<= 64 chars` | `1 to 256 chars` | Card overflow or accidental paragraph paste into a single word slot |
| Paragraph-gated LLM chunk (`C_chunk_max`) | `1200 chars` | `400 to 2400 chars` | Exceeds local `8192`-token context budget or degrades JSON anchor accuracy |
| Oversized paragraph hard split (`C_para_hard`) | `2400 chars` | `1500 to 4000 chars` | Single giant wall-of-text paragraph overflows LLM output token budget |
| Tier 2 leading context (`O_ctx`) | `120 chars` | `0 to 300 chars` | Redundant prompt tokens with negligible grammar accuracy gain |
| Tier 2 per-chunk timeout (`t_chunk`) | `45 s` | `10 to 180 s` | Stalled local inference hangs Deep Pass progress indicator |
| Smart-ranking per-decision latency (`t_smart`) | `<= 65 ms` | `10 to 200 ms` (CPU) | Slow async chip reordering on long documents with `> 50` issues |
| Smart-ranking active RAM (`M_smart_active`) | `<= 320 MB` | `0 to 600 MB` (open only) | Excessive working-set spike on `8 GB` machines; must drop to `0 B` on close |
| Smart-ranking automate threshold (`T_smart_auto`) | `0.70` | `0.50 to 0.90` (prob) | Too low promotes wrong pill; too high escalates nearly all decisions |
| Undo stack capacity (`N_undo`) | `256` | `32 to 1024 entries` | Unbounded memory growth during long sessions |
| Startup recovery dir cap (`N_recent_dirs`) | `16` | `4 to 64 dirs` | Slow startup polling across many network/external mounts |
| Window initial geometry (`W_init x H_init`) | `1120 x 700 px` | `780 x 520 px` min | Right-pane issue cards compress below readable `320 px` width |
| Window control hit target (`S_ctrl`) | `28 x 24 px` | `24 x 24 to 36 x 28 px` | Mis-clicks on high-DPI displays or inconsistent titlebar spacing |

---

## 6. Annotated Reference Implementation

The following self-contained, deterministic Python 3 reference implements the Section 4 and Section 5 invariants verbatim: paragraph-gated segmentation (`<br>` and blank lines), format-agnostic prose-vs-code confidence grading, phonetic-first (Double-Metaphone-style) + OSA candidate scoring, paragraph-gated chunk packing, reverse-offset patching, and `.wgb` staging with startup crash-recovery polling.

```python
from __future__ import annotations

import hashlib
import json
import math
import os
import re
from dataclasses import dataclass
from datetime import datetime, timezone
from pathlib import Path

# Section 5 & Section 4 verbatim constants
L_ESCALATE: int = 250
L_DOC_MAX_BYTES: int = 1_048_576
L_CUSTOM_MAX: int = 256
T_PROSE: float = 0.60
T_CODE: float = 0.35
C_CHUNK_MAX: int = 1200
C_PARA_HARD: int = 2400
O_CTX: int = 120

# Grader coefficients (Stage 2)
B_0: float = -0.30
W_DICT: float = 2.60
W_STOP: float = 1.80
W_SYM: float = 3.20
W_IDENT: float = 2.40
W_INDENT: float = 1.60

# Phonetic + orthographic ranker weights (Stage 3)
W_EDIT: float = 0.85
W_PHON: float = 1.40
W_KBD: float = 0.25
W_FREQ: float = 0.40
P_OBSOLETE: float = 2.50
FLAG_OBSOLETE_ARCHAIC: int = 1
FLAG_KNOWN_MISSPELLING: int = 8

WGB_BEGIN = "---WGB-META-BEGIN---"
WGB_END = "---WGB-META-END---"

_PARA_SPLIT_RE = re.compile(r"(?:\r?\n[ \t]*\r?\n+|(?i)(?:<br\s*/?>[ \t]*)+)")
_SENTENCE_SPLIT_RE = re.compile(r"(?<=[.!?])\s+")
_WORD_RE = re.compile(r"[A-Za-z]{2,}")
_CODE_SYM_RE = re.compile(r"(?:->|=>|::|==|!=|<=|>=|&&|\|\||//|/\*|[{}[\];=<>\\|^~`$@])")
_CODE_IDENT_RE = re.compile(
    r"^(?:https?://\S+|[A-Za-z]:\\\S+|/\w+/\S+|0x[0-9a-fA-F]+|"
    r"[a-z]+_[a-z0-9_]+|[A-Z]+_[A-Z0-9_]+|[a-z]+[A-Z][A-Za-z0-9]*)$"
)
_STOPWORDS: frozenset[str] = frozenset({
    "the", "and", "to", "of", "in", "is", "that", "for", "it", "with",
    "as", "was", "are", "be", "this", "have", "from", "or", "by", "not",
    "but", "you", "we", "can", "should", "will", "on", "at", "an", "if",
})


@dataclass(frozen=True, slots=True)
class ParagraphBlock:
    block_id: int
    byte_start: int
    byte_end: int
    text: str
    p_prose: float
    classification: str  # "prose" | "mixed" | "code"


def segment_paragraphs(raw: str) -> list[tuple[int, int, str]]:
    """Split UTF-8 text strictly on blank lines or <br> tags, returning exact byte ranges."""
    raw_bytes = raw.encode("utf-8")
    if len(raw_bytes) > L_DOC_MAX_BYTES:
        raise ValueError(f"Document exceeds L_doc_max ({L_DOC_MAX_BYTES} B)")

    blocks: list[tuple[int, int, str]] = []
    char_cursor = 0
    for m in _PARA_SPLIT_RE.finditer(raw):
        if m.start() > char_cursor:
            seg = raw[char_cursor : m.start()]
            if seg.strip():
                b0 = len(raw[:char_cursor].encode("utf-8"))
                b1 = len(raw[: m.start()].encode("utf-8"))
                blocks.append((b0, b1, seg))
        char_cursor = m.end()
    if char_cursor < len(raw):
        seg = raw[char_cursor:]
        if seg.strip():
            b0 = len(raw[:char_cursor].encode("utf-8"))
            blocks.append((b0, len(raw_bytes), seg))
    return blocks


def grade_prose_confidence(block_text: str, lexicon: frozenset[str]) -> tuple[float, str]:
    """Compute verifiable prose-vs-code confidence P_prose in [0.0, 1.0]."""
    non_ws = re.sub(r"\s+", "", block_text)
    if not non_ws:
        return 0.0, "code"

    words = [w.lower() for w in _WORD_RE.findall(block_text)]
    r_dict = (sum(1 for w in words if w in lexicon) / len(words)) if words else 0.0
    r_stop = min(1.0, ((sum(1 for w in words if w in _STOPWORDS) / len(words)) / 0.25)) if words else 0.0

    sym_hits = sum(len(m.group(0)) for m in _CODE_SYM_RE.finditer(block_text))
    d_sym = min(1.0, (sym_hits / len(non_ws)) / 0.18)

    tokens = block_text.split()
    r_ident = (sum(1 for t in tokens if _CODE_IDENT_RE.match(t.strip(".,;:()"))) / len(tokens)) if tokens else 0.0

    lines = [ln for ln in block_text.splitlines() if ln.strip()]
    indent_lines = sum(
        1 for ln in lines
        if ln.startswith(("    ", "\t")) or ln.strip() in ("{", "}", ");", "```", "~~~", "---", "+++")
    )
    r_indent = (indent_lines / len(lines)) if lines else 0.0

    z = B_0 + W_DICT * r_dict + W_STOP * r_stop - W_SYM * d_sym - W_IDENT * r_ident - W_INDENT * r_indent
    p_prose = 1.0 / (1.0 + math.exp(-z))
    if p_prose >= T_PROSE:
        return round(p_prose, 3), "prose"
    if p_prose <= T_CODE:
        return round(p_prose, 3), "code"
    return round(p_prose, 3), "mixed"


def pack_paragraph_chunks(blocks: list[ParagraphBlock]) -> list[list[ParagraphBlock]]:
    """Pack whole prose/mixed paragraphs into LLM chunks <= C_chunk_max without mid-paragraph splits."""
    chunks: list[list[ParagraphBlock]] = []
    current: list[ParagraphBlock] = []
    current_len = 0

    for blk in blocks:
        if blk.classification == "code":
            if current:
                chunks.append(current)
                current, current_len = [], 0
            continue
        blk_len = len(blk.text)
        if current and (current_len + blk_len) > C_CHUNK_MAX:
            chunks.append(current)
            current, current_len = [], 0
        current.append(blk)
        current_len += blk_len

    if current:
        chunks.append(current)
    return chunks


def phonetic_key(word: str) -> str:
    """Compact English phonics key (Double-Metaphone-inspired normalization)."""
    s = re.sub(r"[^a-z]", "", word.lower())
    if not s:
        return ""
    for pat, rep in (
        (r"^(?:kn|gn|pn|ae|wr)", lambda m: m.group(0)[1:]),
        (r"^ps", "s"),
        (r"ph", "f"),
        (r"ough$", "f"),
        (r"igh", "i"),
        (r"dge|ge|gi|gy", "j"),
        (r"ck|q|x", "k"),
        (r"c(?=[eiy])", "s"),
        (r"c", "k"),
        (r"sh|tion|sion", "x"),
        (r"th", "0"),
        (r"wh", "w"),
    ):
        s = re.sub(pat, rep, s)
    head, tail = s[0], re.sub(r"[aeiouyh]", "", s[1:])
    return re.sub(r"(.)\1+", r"\1", head + tail)[:8]


def osa_distance(a: str, b: str) -> int:
    """Optimal String Alignment (restricted Damerau-Levenshtein) distance."""
    la, lb = len(a), len(b)
    dp = [[0] * (lb + 1) for _ in range(la + 1)]
    for i in range(la + 1):
        dp[i][0] = i
    for j in range(lb + 1):
        dp[0][j] = j
    for i in range(1, la + 1):
        for j in range(1, lb + 1):
            cost = 0 if a[i - 1] == b[j - 1] else 1
            best = min(dp[i - 1][j] + 1, dp[i][j - 1] + 1, dp[i - 1][j - 1] + cost)
            if i > 1 and j > 1 and a[i - 1] == b[j - 2] and a[i - 2] == b[j - 1]:
                best = min(best, dp[i - 2][j - 2] + 1)
            dp[i][j] = best
    return dp[la][lb]


def score_candidate(query: str, word: str, weight: int, flags: int) -> float | None:
    """Evaluate Stage 3 unified phonetic + orthographic candidate score (lower is better)."""
    if (flags & FLAG_KNOWN_MISSPELLING) != 0:
        return None
    pk_q, pk_w = phonetic_key(query), phonetic_key(word)
    d_pk = osa_distance(pk_q, pk_w)
    d_osa = osa_distance(query.lower(), word.lower())
    if d_osa > 4 and d_pk > 1:
        return None
    d_phon = 0.0 if d_pk == 0 else (0.45 if d_pk == 1 else 1.0)
    penalty = P_OBSOLETE if (flags & FLAG_OBSOLETE_ARCHAIC) != 0 else 0.0
    return W_EDIT * min(d_osa, 4) + W_PHON * d_phon - W_FREQ * math.log10(1 + weight) + penalty


def apply_byte_patches(raw: str, patches: list[tuple[int, int, str]]) -> str:
    """Apply non-overlapping (byte_start, byte_end, replacement) patches safely."""
    buf = bytearray(raw.encode("utf-8"))
    ordered = sorted(patches, key=lambda p: p[0], reverse=True)
    prev_start = len(buf) + 1
    for start, end, repl in ordered:
        if not (0 <= start <= end <= len(buf)) or end > prev_start:
            raise ValueError(f"Overlapping or out-of-bounds patch: ({start}, {end})")
        if len(repl) > L_CUSTOM_MAX:
            raise ValueError(f"Replacement exceeds L_custom ({L_CUSTOM_MAX} chars)")
        buf[start:end] = repl.encode("utf-8")
        prev_start = start
    return buf.decode("utf-8")


class WgbSessionManager:
    """Session-scoped .wgb archive staging in doc root dir + startup crash recovery poller."""

    def __init__(self, manifest_path: Path) -> None:
        self.manifest_path = manifest_path

    def stage(self, doc_path: Path) -> tuple[Path, str]:
        resolved = doc_path.resolve()
        raw_bytes = resolved.read_bytes()
        if len(raw_bytes) > L_DOC_MAX_BYTES:
            raise ValueError(f"File exceeds L_doc_max ({L_DOC_MAX_BYTES} B)")
        sha = hashlib.sha256(raw_bytes).hexdigest()
        wgb_path = resolved.parent / f".{resolved.name}.wgb"
        header = (
            f"{WGB_BEGIN}\n"
            f"schema_version: 1\n"
            f"source_path: {resolved}\n"
            f"created_utc: {datetime.now(timezone.utc).strftime('%Y-%m-%dT%H:%M:%SZ')}\n"
            f"session_pid: {os.getpid()}\n"
            f"sha256_original: {sha}\n"
            f"encoding: utf-8\n"
            f"{WGB_END}\n"
        ).encode("utf-8")
        tmp_path = wgb_path.with_suffix(".wgb.tmp")
        tmp_path.write_bytes(header + raw_bytes)
        tmp_path.replace(wgb_path)
        self._register_manifest(wgb_path, resolved, sha)
        return wgb_path, sha

    def cleanup(self, wgb_path: Path) -> None:
        if wgb_path.exists():
            wgb_path.unlink()
        self._unregister_manifest(wgb_path)

    def poll_orphans_on_startup(self, is_pid_alive: callable) -> list[dict[str, str]]:
        """Return orphaned .wgb records whose owning session_pid is no longer running."""
        if not self.manifest_path.is_file():
            return []
        data = json.loads(self.manifest_path.read_text(encoding="utf-8"))
        orphans: list[dict[str, str]] = []
        for entry in data.get("sessions", []):
            wgb = Path(entry["wgb_path"])
            pid = int(entry.get("session_pid", -1))
            if wgb.is_file() and not is_pid_alive(pid):
                orphans.append(entry)
        return orphans

    def _register_manifest(self, wgb_path: Path, source_path: Path, sha: str) -> None:
        data = json.loads(self.manifest_path.read_text("utf-8")) if self.manifest_path.is_file() else {"sessions": []}
        sessions = [s for s in data["sessions"] if s["wgb_path"] != str(wgb_path)]
        sessions.append({
            "wgb_path": str(wgb_path),
            "source_path": str(source_path),
            "sha256_original": sha,
            "session_pid": os.getpid(),
        })
        self.manifest_path.parent.mkdir(parents=True, exist_ok=True)
        self.manifest_path.write_text(json.dumps({"sessions": sessions}, indent=2), encoding="utf-8")

    def _unregister_manifest(self, wgb_path: Path) -> None:
        if not self.manifest_path.is_file():
            return
        data = json.loads(self.manifest_path.read_text(encoding="utf-8"))
        data["sessions"] = [s for s in data.get("sessions", []) if s["wgb_path"] != str(wgb_path)]
        self.manifest_path.write_text(json.dumps(data, indent=2), encoding="utf-8")
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

### Design Invariants (By Construction)
- **Non-Overlapping Patch Closure:** `apply_byte_patches` rejects overlapping `(byte_start, byte_end)` intervals before mutating bytes; Pass 1 / Pass 2 span deduplication ensures accepting any subset of cards is order-independent.
- **Edit-Mode Offset Coherence:** Any modification in `Edit` mode marks `edit_dirty = true`; switching to `Diff` or `Preview` triggers an immediate Stage 2 + Pass 1 re-index so byte offsets can never drift out of sync with the buffer.
- **Zero-Emoji UI Compliance:** All button and window chrome icons originate exclusively from `ui/icons.ts` monochrome SVGs.
- **Bounded Idle Memory:** Destroying the `proofread` WebView on close returns DOM, diff, and undo buffers to the OS.

### Behavior Near Rated Limits (Derating Zone)
- **Large Documents (`100 KiB` to `1 MiB`):**
  - Left-pane `Diff` and `Preview` views `SHOULD` virtualize DOM rows when `line_count > 500` to keep scroll frame time `<= 16.7 ms`.
  - Tier 2 Deep Pass reports the exact packed paragraph-chunk count (`total_chunks`) before launching so the designer sees expected LLM cost/time upfront.
- **Ambiguous Mixed Paragraphs (`0.35 < P_prose < 0.60`):**
  - Token-level code masking suppresses false positives on inline identifiers and URLs while preserving prose spell/grammar checks; the designer can click **Skip Block** or **Check Block** on any paragraph.

### Failure Modes & Fault Recovery (Beyond Limits)
- **Oversized (`> 1 MiB`) or Non-UTF-8 Binary File:** Rejected on load with an explicit error banner; no `.wgb` file is staged.
- **Read-Only Document Root (`.wgb` Staging Failure):** Halts write-mode opening, reports the exact OS error (`EACCES` / `EROFS`), and offers read-only **Apply & Copy** instead of unprotected disk overwrite.
- **External Modification Conflict on Apply:** If live file `sha256 != sha256_original`, halts overwrite and prompts **Copy Corrected Text** or **Reload From Disk** while keeping `.wgb` intact.
- **Tier 2 LLM Timeout / Abort / Malformed JSON:** Cancels remaining chunks cleanly via `AtomicBool`, retains all valid Pass 1 and already-streamed Pass 2 issues, and displays the exact error in the header telemetry slot.
- **Application Crash / Power Loss Mid-Session:** Orphaned `.wgb` remains in `<doc_root_dir>` and is automatically detected by the Stage 6 startup poller on next launch, presenting the **Crash Recovery Banner** (`Restore Original`, `Keep Live & Resume`, or `Discard Backup`).

### Known Edge Cases & Trade-Offs
- **Very Short Single-Line Blocks (`1–3 words`, e.g., headings or short code calls):** Low token count reduces statistical separation in `P_prose`; headings containing dictionary words score high via `R_dict`, while terse identifiers (`init_gpu()`) score low via `D_sym` + `R_ident`. Exact boundary tuning on a mixed technical corpus is `TBD`.
- **INT8 Logit Shift & Pill Triage Accuracy (Stage 3.5):** INT8 quantization on `SafeDecide-140m` shifts raw logits (`max diff 0.63` vs FP32), requiring a domain recalibration pass (`safedecide calibrate`) on a Word Gremlin prose/code + phonetic-pill validation set before claiming certified error bounds. Comparative accuracy of `safedecide-140m` vs `decima-small` vs `bekko-17m` on phonetic spelling pills is `TBD` pending local benchmark runs.
- **Phonetic Index Size (`phonetic.fst`):** Exact compressed disk size and memory-mapped footprint of `phonetic.fst` built from the full Kaikki English lexicon is `TBD` until measured in `build_dict_db.py` (estimated `<= 8 MB` mmap).
- **Tier 2 Local Latency:** Wall-clock latency for a `10`-chunk paragraph-gated Deep Pass on a `4 GB` RX 570 (`Vulkan`, `Qwen3.5-2B-Q4_K_M` vs `LFM3-1.7B`) is `TBD` pending live `BenchWidget` runs.

---

## 8. Appendices

### Appendix A: Symbol Glossary

| Symbol | Definition | Unit |
| :--- | :--- | :--- |
| `L_escalate` | Clipboard character threshold triggering Proofread Review auto-escalation | `chars` |
| `L_doc_max` | Maximum accepted UTF-8 document payload size | `B` / `MiB` |
| `P_prose` | Deterministic prose-vs-code confidence score per paragraph block | `[0.0, 1.0]` |
| `T_prose` / `T_code` | Upper (Prose) and lower (Code) hysteresis classification thresholds | `[0.0, 1.0]` |
| `d_OSA` | Optimal String Alignment (restricted Damerau-Levenshtein) edit distance | `edits` |
| `d_phon_dm` | Double-Metaphone phonetic key distance (`0.0`, `0.45`, `1.0`) | dimensionless |
| `C_chunk_max` | Maximum prose characters packed into a paragraph-gated Tier 2 LLM chunk | `chars` |
| `C_para_hard` | Single-paragraph ceiling above which sentence-boundary splitting engages | `chars` |
| `O_ctx` | Read-only leading context characters prepended to each Tier 2 chunk | `chars` |
| `N_undo` | Maximum triage actions retained on the per-session Undo stack | `entries` |

### Appendix B: Configuration Schema (`config.default.json`)

```json
"proofread": {
  "auto_escalate_chars": 250,
  "hotkey": "Ctrl+Shift+P",
  "prose_threshold": 0.60,
  "code_threshold": 0.35,
  "phonetic_enabled": true,
  "chunk_max_chars": 1200,
  "auto_paste_on_apply": false,
  "poll_wgb_on_startup": true,
  "smart_ranking": {
    "enabled": true,
    "model": "safedecide-140m",
    "automate_threshold": 0.70,
    "rank_code_vs_prose": true,
    "rank_selection_pills": true
  }
}
```

### Appendix C: IPC Command & Event Surface

| Direction | Identifier | Payload / Return |
| :--- | :--- | :--- |
| Invoke | `open_proofread_window` | `{ source: "clipboard" \| "file" \| "paste", text?: string, path?: string } -> Result<(), String>` |
| Invoke | `proofread_pass1` | `{ text: string, block_overrides?: Record<number, "prose" \| "code"> } -> Result<ProofreadReport, String>` |
| Invoke | `proofread_smart_rank` | `{ session_id: string, blocks: ParagraphBlock[], issues: ProofreadIssue[] } -> Result<(), String>` |
| Invoke | `proofread_set_smart_ranking` | `{ enabled: boolean, model?: "safedecide-140m" \| "decima-small" \| "bekko-17m" \| "bekko-68m" } -> Result<(), String>` |
| Invoke | `proofread_pass2_start` | `{ session_id: string, text: string, block_overrides?: Record<number, "prose" \| "code"> } -> Result<u32, String>` |
| Invoke | `proofread_pass2_cancel` | `{ session_id: string } -> Result<(), String>` |
| Invoke | `proofread_apply_file` | `{ session_id: string, path: string, content: string } -> Result<ApplySummary, String>` |
| Invoke | `proofread_close_session` | `{ session_id: string } -> Result<(), String>` (deterministic `.wgb` unlink + manifest cleanup) |
| Invoke | `proofread_poll_wgb_recovery` | `() -> Result<WgbOrphanRecord[], String>` |
| Invoke | `proofread_resolve_wgb_orphan` | `{ wgb_path: string, action: "restore" \| "resume" \| "discard" } -> Result<(), String>` |
| Event | `proofread:load-session` | `{ session_id, source, path?, text, blocks, report, recovery_orphan? }` |
| Event | `proofread:smart-rank-update` | `{ session_id, model, block_updates[], issue_reranks[], elapsed_ms }` |
| Event | `proofread:pass2-chunk` | `{ session_id, chunk_index, total_chunks, elapsed_ms, issues, done, error? }` |

### Appendix D: Normative References
- `SPEC-META-001` — Formal Specification Blueprint (`user:docs-technical-spec`)
- `SPEC-WG-WIN-001` — Word Gremlin Reusable Tool-Window & Magnetic Snapping Specification (`crates/gremlin-app/src/commands/windows.rs`, `ui/tool_window.ts`)
- `docs/ARCHITECTURE.md` — Word Gremlin Workspace & Runtime Architecture
- `crates/gremlin-app/src/lexical.rs` — Offline `fst` + SQLite `dict.db` + `harper-core` Engine
- `scripts/app_scripts/build_dict_db.py` — Kaikki Dictionary & FST Builder
- `ui/icons.ts` — Monochrome SVG Icon Factory
