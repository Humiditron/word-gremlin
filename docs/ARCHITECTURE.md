# Word Gremlin Architecture Specification

**Status:** Production Baseline (`1.0.2`)  
**Target Hardware:** CPU-Only or Entry GPU (`x86_64` Windows primary; Linux/macOS release matchers), 4 GB – 8 GB System RAM  

## 1. Architectural Vision & Hard Constraints

Word Gremlin is a local, deterministic-first desktop mascot and writing co-pilot. It monitors clipboard activity for typos and grammar mistakes with near-zero latency, provides an instant hotkey-summoned chat/scratchpad HUD, supports hot-reloadable pixel-art skin packs, and exposes a configurable two-section MCP tool system inside Chat Mode.

### 1.1 Engineering Guardrails
1. **Local-First / Zero Telemetry:** No analytics or crash reporters. Tier 1/2 lexical inspection and Pocket TTS synthesis run 100% locally in-process; remote LLM providers and `--allow-web` MCP lookups are strictly opt-in.
2. **Hard Determinism on the Fast Path:** Passive clipboard inspection and single-word lookups run strictly through deterministic engines (memory-mapped `fst` `lexicon.fst` + persistent SQLite `dict.db` + `harper-core`) in `< 15 ms` with zero LLM or MCP calls.
3. **Strict Memory & I/O Bounds:**
   * **Idle / Deterministic-Only Mode:** `< 65 MB` total RSS RAM (`llama-server` unloaded).
   * **4 GB – 8 GB Hardware Profiles:** Lazy-loaded `llama-server` with configurable idle TTL reaping (`idle_unload_enabled`, `idle_unload_seconds`) and Win32 Job Object binding (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) so child processes never survive an unexpected host exit.
   * **Bounded Reads & Archives:** `.wgs` Zstd decompression is capped at `64 MiB` with `entry_mmap_slice` bounds checks; log tails use bounded `read_tail_lines`; HTTP installer/sidecar reads enforce explicit timeouts and body caps with RAII `.part` cleanup.
4. **WebView & IPC Hardening:** `crates/gremlin-app/tauri.conf.json` enforces `withGlobalTauri: false` and an explicit Content Security Policy (CSP). Frontend `invoke()` targets are validated against Rust `generate_handler![]` by `npm run check:ipc` (`scripts/app_scripts/check_ipc_commands.mjs`), and frontend listeners/timers/observers tear down deterministically via `DisposableBag` (`ui/lifecycle.ts`).
5. **Truthful Health & Validation Checks:** Startup diagnostics verify binary presence, SQLite schema integrity, GGUF magic bytes, and `llama-server` `/health` readiness without silent fallbacks.

## 2. System Topology

* **Frontend (`ui/` — Vanilla TypeScript + HTML5 Canvas + CSS, Vite 8 / Rolldown):**
  * **Two-Window Shell:**
    * `index.html` + `main.ts`: Transparent, always-on-top mascot overlay with decoupled OS-level cursor hit-testing (`gremlin-mouse-hook` signaling `gremlin-hittest`), `animator.ts` (exact-interval sprite sheet state machine), and `bubble.ts` diff/dictionary popover.
    * `panels.html` + `panels.ts` + `ui/workbench/` (`workbench_shell.ts`, `workbench.css`): Single unified floating Workbench hosting Chat (`chat.ts` lazy-loaded `markdown-it-ts` LLM + MCP trace drawer with weather pill & attached top-expanding forecast hood), Proofread Studio (`ui/proofread/*`), Bench (`ui/settings/bench_widget.ts` + `ui/soli_bench/*`), and Settings (`ui/settings/*`), coordinated by `ui/windowing/` (`hit_sync.ts`, `snap_solver.ts`, `resize_controller.ts`, `widget.ts`) for coalesced hit-region synchronization, magnetic edge snapping, persistent `SnapBond` clusters, and directional resizing.
  * **Shared Utilities:** `audio_utils.ts` (`decodeBase64ToArrayBuffer`, `ensureResumedAudioContext`, `stopAudioSources`), `default_config.ts`, `lifecycle.ts` (`DisposableBag`, `LatestRequestGate`, `ScopedTimer`), `ipc_errors.ts` (`logIpcError`, `fireAndLog`, `optionalIpc`), `icons.ts` (monochrome inline SVGs + `blocks-shuffle-3` `.wg-spinner`), `theme_color.ts` (`ThemeColorController`, `perceptualHueStepScale`, `syncSkinThemeStyle`: 30 Hz HSV hue cycling with yellow-band pacing, border glow, window transparency, and `--gremlin-*` CSS vars), `types.ts` (consolidated IPC/event contracts), `ui/proofread/*` (`proofread_widget.ts`, `doc_pane.ts`, `triage_pane.ts`, `keyboard.ts`, `types.ts`), `ui/soli_bench/*` (`soli_bench_view.ts`, `soli_bench.css`, `types.ts`), and modular `ui/settings/*` (`drawer.ts`, `bench_widget.ts`, `general_section.ts`, `proofread_section.ts`, `mcp_section.ts`, `llm_section.ts`, `radio_section.ts`, `tts_section.ts`, `weather_section.ts`, `theme_section.ts`, `speeds_section.ts`, `logs_section.ts`).
* **Core Daemon (`crates/gremlin-app/src/` — Rust Edition 2024, MSRV 1.92+ + Tauri v2):**
  * `main.rs`: Tauri app bootstrap, managed `AppState`, global shortcuts (`Ctrl+Shift+Space` chat, `Ctrl+Shift+P` proofread), startup `.wgb` orphan crash-recovery polling, and structured lifecycle cleanup (a `tokio::task::JoinSet` supervisor owns background loops `run_weather_refresh_loop` and `run_idle_reaper`, logs unexpected panics, and aborts all tasks cleanly on exit).
  * `logging.rs`: Structured `tracing` logs with `5 MiB` size-capped rotation (`.log` → `.log.1`, closing the active handle before rename on Windows) and bounded `read_tail_lines` under `.word-gremlin/logs/`.
  * `part_file.rs`: Shared RAII `PartFileGuard` template for atomic `.part` download/extraction cleanup across sidecar, ONNX ranker, and Pocket TTS installers.
  * `job_object.rs`: Windows Job Object guard (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) binding `llama-server`, `wg-gec-worker`, and `gremlin-radio-mcp` child processes.
  * `commands/*`: Modular Tauri IPC handlers (`skin.rs`, `lexical.rs`, `proofread.rs`, `llm.rs`, `mcp.rs`, `tts.rs`, `radio.rs`, `bench.rs`, `soli_bench.rs`, `weather.rs`), offloading blocking disk/process calls onto `tokio::task::spawn_blocking`.
  * `phonetic.rs`: Double-Metaphone encoder and staggered ANSI QWERTY-weighted OSA edit distance (`qwerty_osa_distance`).
  * `lexical.rs`: Persistent `Mutex<Connection>` SQLite handle (`dict.db`, auto-inflated from `dict.db.zst`) + memory-mapped `fst` (`lexicon.fst` and Double-Metaphone `phonetic.fst`) + `harper-core` powering Stage 1 candidate generation.
  * `lib.rs`: Thin library root re-exporting `config`, `lexical`, `part_file`, `phonetic`, and `proofread` so integration tests (`crates/gremlin-app/tests/proofread_eval.rs`) exercise the public offline proofread engine independently of `main.rs`.
  * `proofread/*`: Document proofing engine (`mod.rs`, `segmenter.rs`, `gate.rs`, `gec_text.rs`, `gec_worker.rs`, `ranker.rs`, `ranker_installer.rs`, `pass2.rs`, `wgb.rs`) providing format-agnostic prose-vs-code grading, Stage 1 normalization & `<PROTECTED>` span masking, Stage 2 Early-Exit Margin Gate, opt-in Stage 3 out-of-process Ettin-68M `GECToR` sidecar (`wg-gec-worker`, `0 B` retained when off or idle), Stage 4 calibrated `AutoCorrect`/`Suggest` routing with `R_edit <= 0.25` and Ettin arbitration (`suppress_uncorroborated_tier1_grammar`), paragraph-gated Tier 2 LLM chunking, and session-scoped `.wgb` atomic backup staging & crash recovery.
  * `clipboard.rs`: Clipboard listener with noise/code filter, auto-escalation to the Proofread Review Dialog (`> 100 words`), unconditional Win32 foreground focus restoration on Accept, and optional `Ctrl+V` auto-paste.
  * `skins.rs` + `wgs.rs`: Hot-reloadable `.wgs` v1 skin archive loader (`assets/skins/*.wgs` in dev, `skins/*.wgs` in portable builds) over `wgs://` serving zstd-compressed PNG frames, `theme.css`, `manifest.json`, and 64-byte-aligned raw safetensors voice buffers via `memmap2`.
  * `sidecar/*`: Modular LLM & MCP supervisor (`mod.rs`, `process.rs`, `installer.rs`, `mcp.rs`, `chat.rs`) with persistent `McpSessionPool`, 5-turn multi-tool chat loop, dynamic `## Tool Calling Protocol` & prosody prompt injection, native + `<tool_call>` XML fallback routing, local tool-call temperature capping (`<= 0.3`), and cross-platform `llama.cpp` installer.
  * `tts.rs` + `pocket_tts/` + `expressive_tts/`: In-process Kyutai Pocket TTS v4.0 using GGUF-only (`q8_0` / `q4_0`) checkpoints fetched on demand on startup/selection (`18m-refl` LT + `100m-v2` HQ expressive prosody), universal 10-slot `SPEC-DSP-ORCH-001` studio mastering, 32-slot skin-only character FX (`Proto-VOX #3`), and pipelined sentence streaming.
* **Soli-Bench Qualification Crate (`crates/soli-bench/`):**
  * Compartmentalized deterministic Klondike Turn-1 LLM benchmark (`engine.rs`, `agent.rs`, `runner.rs`, `seeds.rs`, `sidecar.rs`; `#![forbid(unsafe_code)]`, `#![deny(clippy::indexing_slicing)]`) with 3-tier anti-loop move filtering, deadlocked stock-cycle detection (`Stuck` vs. `CycleAbort`), illegal-move retry feedback, and bit-exact `trace.jsonl` replay (`SPEC-WG-SOL-001`).
* **Built-in MCP Server (`crates/gremlin-mcp-tools/`):**
  * Rust stdio binary exposing `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus `--allow-web`-gated `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast` (`weather.rs` backed by MET Norway `api.met.no` + OpenStreetMap Nominatim).
* **Pure-Rust Pandora Radio MCP (`crates/gremlin-radio-mcp/`) & State Watcher (`crates/gremlin-app/src/badges.rs`):**
  * `gremlin-radio-mcp` implements a pure-Rust port of `libpiano` (Blowfish-ECB + Pandora HTTPS JSON API, adapted from [`pianobar`](https://codeberg.org/purplesym/pianobar)) (`blowfish.rs`, `pandora.rs`, plus shared `gremlin-protocol`) with encrypted `.word-gremlin/player.hash` credentials, structured `tracing` logging to `stderr`, a detached `--daemon` core (`127.0.0.1:<port>`), and a stdio MCP server exposing 6 radio tools.
  * `badges.rs` watches `.word-gremlin/radio_state.json` (emitting `gremlin://radio-state`) and `.word-gremlin/badges/*.json` via `notify` (`ReadDirectoryChangesW` on Windows) with a 50 ms debounce and snapshot deduplication.

## 3. Repository Layout

```text
word-gremlin/
├── .agents/
│   ├── agents/
│   │   └── skin-walker.md
│   └── skills/
│       └── word-gremlin-skins/
│           └── SKILL.md
├── AGENTS.md
├── CHANGELOG.md
├── CONTRIBUTING.md
├── README.md
├── RELEASE_NOTES.md
├── THIRD_PARTY_NOTICES.md
├── biome.json
├── clippy.toml
├── config.default.json
├── deny.toml
├── eslint.config.mjs
├── mcp_servers.default.json
├── models.default.json
├── package.json
├── pyproject.toml
├── rustfmt.toml
├── tsconfig.json
├── vite.config.ts
├── crates/
│   ├── gremlin-app/
│   │   ├── Cargo.toml
│   │   ├── tauri.conf.json
│   │   ├── capabilities/default.json
│   │   ├── icons/
│   │   └── src/
│   │       ├── main.rs
│   │       ├── badges.rs
│   │       ├── clipboard.rs
│   │       ├── config.rs
│   │       ├── job_object.rs
│   │       ├── lexical.rs
│   │       ├── logging.rs
│   │       ├── part_file.rs
│   │       ├── phonetic.rs
│   │       ├── skins.rs
│   │       ├── tts.rs
│   │       ├── wgs.rs
│   │       ├── win32_ffi.rs
│   │       ├── bin/
│   │       │   ├── bench_gec.rs
│   │       │   └── build_lexicon_fst.rs
│   │       ├── commands/
│   │       ├── proofread/
│   │       ├── sidecar/
│   │       ├── expressive_tts/
│   │       └── pocket_tts/
│   ├── gremlin-mcp-tools/
│   ├── gremlin-protocol/
│   ├── gremlin-radio-mcp/
│   ├── soli-bench/
│   └── wg-gec-worker/
├── docs/
│   ├── ARCHITECTURE.md
│   ├── CONFIGURATION.md
│   ├── HOW_TO_FILET_MIGNON.md
│   ├── ISSUE_PATTERNS.md
│   ├── REMEDIAL.html
│   ├── REMEDIAL.md
│   ├── WGS_SKIN_BIN_FORMAL_SPEC.md
│   ├── decisions/
│   │   └── 0001-strict-workspace-clippy-baseline.md
│   └── specs/
│       ├── SPEC-REPO-001.md
│       ├── SPEC-WG-BENCH-001.md
│       ├── SPEC-WG-CALIB-001.md
│       ├── SPEC-WG-GEC-001.md
│       ├── SPEC-WG-GEC-DATA-001.md
│       ├── SPEC-WG-GEC-IMPL-001.md
│       ├── SPEC-WG-LINUX-001.md
│       ├── SPEC-WG-PROOF-001.md
│       ├── SPEC-WG-SOL-001
│       └── SPEC-WORK-001.md
├── scripts/
│   ├── app_scripts/
│   │   ├── _app_common.py
│   │   ├── build_dict_db.py
│   │   ├── build_skins.py
│   │   ├── bump_version.py
│   │   ├── check_ipc_commands.mjs
│   │   ├── cut_release.ps1
│   │   ├── ensure_dist.mjs
│   │   ├── fetch_ranker_assets.py
│   │   ├── pack_ci_assets.py
│   │   ├── package_release.py
│   │   └── upload_ci_assets.ps1
│   └── skin_tools/
│       └── scripts/_skin_common.py
├── tests/
│   ├── hit_sync.test.ts
│   ├── lifecycle.test.ts
│   ├── proofread_utf8.test.ts
│   ├── snap_solver.test.ts
│   ├── theme_color.test.ts
│   ├── track_ticker.test.ts
│   └── python/
│       ├── test_agnes_frame_edit.py
│       ├── test_align_frames.py
│       ├── test_build_skins.py
│       ├── test_phonetic.py
│       └── test_scripts.py
├── assets/
│   ├── splash.png                  # Git-tracked splash image
│   ├── skins/                      # Gitignored locally (hosted as skins.zip in assets-v1)
│   │   ├── cybernetic.wgs
│   │   ├── gremlin.wgs
│   │   ├── kitty.wgs
│   │   └── sourCherry.wgs
│   ├── dict.db                     # Gitignored dev dictionary
│   ├── lexicon.fst                 # Gitignored dev FST index
│   ├── phonetic.fst                # Gitignored dev Double-Metaphone FST index
│   ├── pocket_tts/                 # Gitignored Pocket TTS tokenizers, voice embeddings & local GGUF cache
│   └── .kaikki/                    # Gitignored Wiktionary source cache
└── ui/
    ├── index.html
    ├── panels.html
    ├── styles.css
    ├── main.ts
    ├── panels.ts
    ├── animator.ts
    ├── audio_utils.ts
    ├── bubble.ts
    ├── chat.ts
    ├── default_config.ts
    ├── icons.ts
    ├── ipc_errors.ts
    ├── lifecycle.ts
    ├── theme_color.ts
    ├── types.ts
    ├── chat/
    │   ├── radio_deck.ts
    │   └── weather_hood.ts
    ├── proofread/
    │   ├── doc_pane.ts
    │   ├── keyboard.ts
    │   ├── proofread_widget.ts
    │   ├── triage_pane.ts
    │   └── types.ts
    ├── soli_bench/
    │   ├── soli_bench.css
    │   ├── soli_bench_view.ts
    │   └── types.ts
    ├── windowing/
    │   ├── hit_sync.ts
    │   ├── resize_controller.ts
    │   ├── snap_solver.ts
    │   └── widget.ts
    ├── workbench/
    │   ├── workbench.css
    │   └── workbench_shell.ts
    └── settings/
        ├── drawer.ts
        ├── bench_widget.ts
        ├── ui_helpers.ts
        ├── general_section.ts
        ├── proofread_section.ts
        ├── mcp_section.ts
        ├── llm_section.ts
        ├── radio_section.ts
        ├── tts_section.ts
        ├── weather_section.ts
        ├── theme_section.ts
        ├── speeds_section.ts
        └── logs_section.ts
```

## 4. Correction Pipeline Contract & Calibrated Constants

Word Gremlin runs a deterministic-first 5-stage correction cascade (`Stage 0`–`Stage 4`) across both Hot-Fix clipboard inspection (`clipboard.rs` + `ui/bubble.ts`) and Proofread Studio (`proofread/*` + `ui/proofread/*`):

1. **Stage 0 — Fence-Aware Segmentation & `SkipReason` Contract (`segmenter.rs`, `lexical.rs`):**
   * `split_paragraphs` preserves `` ``` `` and `~~~` fenced code blocks across blank lines and safely terminates unclosed fences at EOF as `ParagraphKind::Code` with `skip_reason: Some(SkipReason::CodeBlock)`.
   * Inline code spans, CLI flags (`--verbose`, `--locked`), and alphanumeric technical tokens (`arm64`, `riscv64`, `node_04`, `SPEC_019`) are masked on `Prose` / `Mixed` blocks while preserving natural ordinals (`1st`–`4th`).
   * `LexicalEngine::inspect_prose_block` bypasses the Hot-Fix noise filter for Stage 0-classified prose/mixed blocks so technical prose containing `::` or exceeding 2,000 bytes is never silently dropped.
   * `SkipReason` (`Empty`, `ExceedsByteLimit`, `CodeOrUrl`, `HighSymbolDensity`, `CodeBlock`) is surfaced explicitly in Hot-Fix on `DoubleCopy` (`DiffBubble::renderSkippedReport`) and counted in Proofread Studio's telemetry bar (`skipped_block_count`).
2. **Stage 1 — Multi-Channel Lexical & Grammar Candidate Generation (`lexical.rs`, `phonetic.rs`):**
   * Combines memory-mapped `lexicon.fst` (OSA edit distance), `phonetic.fst` (Double-Metaphone + QWERTY-weighted OSA), `harper-core` local spelling/grammar lints, and split-merge (`from_split_merge`).
   * Split-merge restricts 1-letter left halves to `{"a", "i"}` (rejecting 1-letter right halves), restricts 2-letter halves to closed-class English words (`am`, `an`, `as`, `at`, `be`, `by`, `do`, `go`, `he`, `if`, `in`, `is`, `it`, `me`, `my`, `no`, `of`, `on`, `or`, `so`, `to`, `up`, `us`, `we`), blocks 3-letter bound suffix fragments (`ing`, `ers`, `est`, `ity`, `ive`, `ous`, `ful`, `ism`, `ist`, `ish`, `ary`, `ory`, `dom`, `ize`, `ise`, `ble`, `ess`) on the right half, and combines weights via `min(w_left, w_right)`.
   * **OOV Proper-Noun & Relative Edit-Distance Guards:** Mid-sentence TitleCase OOV tokens (e.g., `Humiditron`) suppress `ed >= 2` rewrites while preserving sentence-start typos and `ed == 1` matches; distant `ed >= 3` non-core/non-phonetic candidates on short/medium tokens (`orig_len <= 8` or `ed / max(orig_len, cand_len) > 0.35`) are rejected (retaining OOV jargon like `kubeadm` and `zstdmt` while keeping core-dictionary phonetic typos such as `fonetik -> phonetic`).
   * `harper-core` handles single-pass local grammar (e.g. irregular participles like `had drove -> driven`); long-range subject-verb agreement, dangling modifiers, comma splices, and passive participles are intentionally deferred to Tier 2 LLM Deep Pass.
3. **Stage 2 — Early-Exit Margin Gate (`gate.rs`):**
   * Fast-exits unambiguous single-edit OOV typos directly to `AutoCorrect` when top-1 beats top-2 by the margin threshold and is not in `HIGH_CONFUSION_WORDS`, not an identifier/proper-noun pattern, and not a `from_split_merge` compound split (unknown OOV splits like `gremlincore -> gremlin core` escalate to Stage 3b rather than silently auto-correcting).
4. **Stage 3 — Out-of-Process Ettin-68M `GECToR` Sidecar (`wg-gec-worker`, `gec_worker.rs`, `gec_text.rs`, `ranker.rs`, `ettin-gec-int8`):**
   * Executes `jhu-clsp/ettin-encoder-68m` Selective-INT8 (`96.39 MB` ONNX + `tokenizer.json` + `tag_vocab.json` + `calibration_lock.json`, verified against `SHA256SUMS.json`) strictly on `CPUExecutionProvider` inside the isolated `wg-gec-worker` child process (bound to `DaemonJobObject`, `u32 LE` length-prefixed JSON stdio IPC, `250 ms` per-request timeout, `300 s` idle auto-exit guaranteeing `0 MiB` host/worker idle RSS; see [SPEC-WG-GEC-001.md](specs/SPEC-WG-GEC-001.md) and [SPEC-WG-GEC-IMPL-001.md](specs/SPEC-WG-GEC-IMPL-001.md)).
   * Stage 1 normalizes paragraphs (Unicode NFC + ASCII typographic folding) and masks inline code, URLs, paths, `snake_case`, `camelCase`, and `ALL_CAPS` spans with `<PROTECTED>` (`token_id = 50368`, `<= 128` spans), locking `<PROTECTED>` to `$KEEP` and enforcing exact placeholder bijection on unmask.
   * Single parallel forward pass emits `tag_logits [1, L, 5000]` and `detect_logits [1, L, 2]` (`$KEEP`, `$DELETE`, `$SPELL` -> Stage 2 FST delegation, `$TRANSFORM_CASE_*`, `$INFLECT_*` deterministic morphology validated against `lexicon.fst`, `$REPLACE_*`, `$APPEND_*` including `$START`).
5. **Stage 4 — Temperature-Calibrated Tier Routing & Guardrails (`ranker.rs`, `gec_text.rs`):**
   * Applies frozen post-quantization calibration from `calibration_lock.json` (`T_cal = 2.0023`, `keep_bias = 0.0`, `min_error_probability = 0.30`, `tau_auto = 0.85`, `tau_suggest = 0.40`) to route proposals into `AutoCorrect` / `Suggest`, and enforces `R_edit <= 0.25` across auto-correct edits with unmodified passthrough on any guardrail violation or worker fault.

