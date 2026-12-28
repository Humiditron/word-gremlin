# Word Gremlin — Remedial Guide & Operator Workbook

| Field | Value |
| :--- | :--- |
| Document Format | `REM-SPEC-001` |
| Project & Version | `word-gremlin` v`1.0.0` |
| Effective Date | `2026-12-28` |
| Visual Companion | [REMEDIAL.html](REMEDIAL.html) |

Never touched Rust, Tauri, or a multi-language desktop build before? This workbook explains how Word Gremlin works in plain English, walks through one-time Windows setup, documents everyday hotkeys and tray controls, lists verified operator defaults, and gives copy-paste fixes for common snags.

- **Dev quickstart & release packaging:** [README.md](../README.md#prerequisites--first-time-setup)
- **Full lint, test & build gates:** [CONTRIBUTING.md](../CONTRIBUTING.md#required-local-gates)
- **Deep module map & invariants:** [ARCHITECTURE.md](ARCHITECTURE.md)
- **Exhaustive config key reference:** [CONFIGURATION.md](CONFIGURATION.md)

---

## 1. The 60-Second Mental Model

Think of Word Gremlin as a **three-stage editorial assistant glued together by Tauri v2**:

1. **The Fast-Path Inspector (Rust — `< 15 ms`, Zero AI by Default):** Whenever you copy text (`Ctrl+C`), the Rust backend skips code/URLs and runs a four-stage spellcheck and grammar pipeline locally using memory-mapped FST indexes (`lexicon.fst` + Double-Metaphone `phonetic.fst`), QWERTY-weighted OSA edit distance, a local SQLite Wiktionary database (`dict.db` with `entries.short_gloss`), `harper-core` offline grammar (`< 10 ms`), and a Stage 2 Early-Exit Margin Gate. Short clips pop up in the **Diff Bubble** next to your mascot; long copies (`> 100 words`) can auto-escalate into **Proofread Studio**.
2. **The On-Demand Workbench, AI & MCP Bench (`Ctrl+Shift+Space` / `Ctrl+Shift+P`):** Opening **Chat** (`Ctrl+Shift+Space`) or **Proofread Studio** (`Ctrl+Shift+P`) inside the unified floating Workbench wakes up a local `llama.cpp` sidecar (`127.0.0.1:8088`, auto-unloaded after `300s` idle) or calls your chosen remote API (`openrouter`, `agnes`, or `gemini`), optionally invoking stdio **MCP** (Model Context Protocol) tools for dictionary lookups, local notes, weather, or Pandora radio, plus an opt-in Stage 3 **Ettin-68M GEC** sidecar (`wg-gec-worker.exe`, `0 B` retained when off or idle).
3. **The Two-Window Floating Pixel-Art Shell (`ui/` — Vanilla TypeScript + HTML5 Canvas + Vite 8):** Renders the transparent mascot overlay (`index.html`) and the unified floating Workbench (`panels.html` hosting Diff Bubble, Chat, Proofread Studio, Bench, and Settings), while Python 3.14 and PowerShell scripts (`scripts/`) build dictionaries, compile `.wgs` skin packs, sync chunked `assets-v1` bundles, and package portable releases.

**Single Most Important Invariant:** Word Gremlin is **local-first with zero telemetry**. Passive spellcheck, grammar checking, and Pocket TTS run 100% on your machine with `< 65 MB` idle RAM. Data leaves your host only when you explicitly configure a remote LLM provider, enable web MCP lookups (`allow_web: true`), set a weather location, stream Pandora radio, or download a model/backend.

---

## 2. Prerequisites, Toolchain & Environment Setup

Install these tools once on Windows (in this order), then **close and reopen PowerShell** so Windows refreshes `PATH`.

| Requirement | Version / Target | Why It Is Needed |
| :--- | :--- | :--- |
| Microsoft C++ Build Tools | Visual Studio Build Tools (**Desktop development with C++**) | Provides `link.exe` so Rust can link native Windows `.exe` binaries. |
| Rust (`rustup`) | `1.92+` (Edition 2024: `rustc`, `cargo`, `rustfmt`, `clippy`) | Compiles the five Rust workspace crates (`gremlin-app`, `gremlin-mcp-tools`, `gremlin-radio-mcp`, `gremlin-protocol`, `wg-gec-worker`). |
| Node.js | `24 LTS` (`node`, `npm`) | Runs Vite 8 frontend builds, TypeScript/Biome/Oxlint/ESLint checks, and native `node --test`. |
| Python | `3.14+` (`python`) | Runs dictionary builder (`build_dict_db.py`), skin tools, asset packing, and portable `.zip` release packaging. |
| WebView2 Runtime | Windows 10/11 built-in (or Evergreen Bootstrapper) | Powers Tauri v2's lightweight desktop webview without bundling Chromium. |

```powershell
# 1. Verify all five tools respond in a fresh PowerShell window
rustc --version
cargo --version
node --version
npm --version
python --version

# 2. Install frontend packages, build dict.db + lexicon.fst + phonetic.fst, and compile Rust
npm install
python scripts/app_scripts/build_dict_db.py --out-dir assets
cargo build --workspace
```

*(First-run note: the initial `cargo` compile takes 5–10 minutes while `harper-core` and `ptts` build with optimizations. Subsequent builds reuse `target/` and finish in seconds.)*

---

## 3. Repository Architecture & File Map

```text
Ctrl+C Copy ──► Prose/Noise Filter ──► Tier 1 (lexicon.fst + phonetic.fst + dict.db, <2ms)
                                             │
                                             ▼
                                       Tier 2 (harper-core + Margin Gate, <10ms) ──► Diff Bubble (or Proofread >100w)
                                                                                           │
Ctrl+Shift+Space / P ──► Unified Workbench (Chat · Proofread · Bench · Settings) ◄─────────┘
                              │                          │
                              ▼                          ▼
                     Pocket TTS (CPU GGUF)     Tier 3 LLM (:8088 or API) + Opt-In wg-gec-worker + McpSessionPool
```

| Path | Plain-English Role |
| :--- | :--- |
| `ui/` | Two-window floating frontend: transparent mascot canvas (`index.html`) and unified Workbench (`panels.html` + `ui/workbench/`, `ui/proofread/`, `ui/settings/`, `ui/windowing/`). |
| `crates/gremlin-app/` | Main Rust + Tauri v2 daemon: clipboard watcher, 4-stage lexical/proofread engine (`lexical.rs`, `phonetic.rs`, `proofread/*`), Pocket TTS, `llama-server` supervisor, `.wgs` skin protocol, RAII `.part` downloads (`part_file.rs`), `JoinSet` async supervision, tray menu, and `5 MiB` rotating logs. |
| `crates/gremlin-mcp-tools/` | Built-in stdio MCP server: local dictionary, custom words, local notes, plus opt-in web dictionary, Wikipedia, geocoding, and MET Norway weather. |
| `crates/gremlin-radio-mcp/` | Pure-Rust Pandora radio daemon (`127.0.0.1:<port>`) and stdio MCP server with machine-bound encrypted `player.hash` credentials. |
| `crates/gremlin-protocol/` | Shared Rust types for `wg-gec-worker` IPC framing, `SHA256SUMS.json` bundle checksum verification, radio state snapshots, and encrypted credential files (`player.hash`, `api_keys.hash`). |
| `crates/wg-gec-worker/` | Isolated out-of-process Stage 3 Ettin-68M GEC sidecar (`wg-gec-worker.exe`): verifies `SHA256SUMS.json`, runs INT8 ONNX Runtime + tokenizers over `u32 LE` length-prefixed JSON stdio, and auto-exits when idle (`0 B` retained). |
| `assets/` | Tracked `splash.png` plus gitignored dev binaries (`skins/*.wgs`, `dict.db`, `lexicon.fst`, `phonetic.fst`, `pocket_tts/`, optional `ranker_models/`, `.kaikki/`) hosted as chunked archives on the `assets-v1` GitHub Release. |
| `scripts/` | Python 3.14, PowerShell, and Node utilities (`scripts/app_scripts/` with `_app_common.py`, dictionary/release/IPC/CI-asset scripts; `scripts/skin_tools/` with `_skin_common.py` for pixel-art skin authoring). |
| `.word-gremlin/` | Local runtime state directory: `config.user.json`, `logs/word-gremlin.log`, `mcp_tool_calls.log`, `badges/`, `models/`, `pocket_tts/`, `.wgb` proofread crash backups, and portable dictionary files. |

---

## 4. Plain-English Subsystem Deep Dives

### 4.1 Everyday App Controls & System Tray
Once launched, the pixel-art mascot floats on your desktop and a **Word Gremlin** icon sits in the Windows system tray (bottom-right taskbar):

- **Copy Text (`Ctrl+C`):** Inspects copied text locally in `< 15 ms` and opens the **Diff Bubble** (with inline Custom Write-In) if a typo or grammar issue is detected. URLs, file paths, JSON, and code snippets are intentionally skipped. Long copies (`> 100 words`) can auto-escalate directly into **Proofread Studio**.
- **Accept Fix (`Ctrl+Shift+A` or click Accept):** Writes the corrected text to your clipboard, restores focus to your previous foreground window, and optionally pastes it (`auto_paste_on_accept`).
- **Open / Hide Chat (`Ctrl+Shift+Space`, double-click mascot, or left-click tray icon):** Toggles the **Chat** tab in the unified Workbench for local or remote LLM chat with MCP tool traces, an optional MET Norway weather pill + 3-day hover forecast hood, and a car-stereo rotating bottom-bar Now Playing ticker when Pandora radio is active.
- **Open Proofread Studio (`Ctrl+Shift+P`):** Opens the full document proofer (`Edit` / `Diff` / `Preview`, Triage Deck with inline Custom Write-In, Pocket TTS Read Aloud, drag-and-drop files, Save As, Apply & Save / Apply & Copy, cancellable paragraph-gated LLM Deep Pass, and `.wgb` atomic crash recovery).
- **Right-Click System Tray Menu:**
  - **Show / Hide Chat** — Opens or closes the Workbench Chat view (restoring the overlay if hidden).
  - **Open Proofread Studio** — Launches or focuses Proofread Studio inside the Workbench.
  - **Open Settings** — Opens the Settings tab even when the minion is hidden.
  - **Hide / Show Minion** — Temporarily hides or restores the on-screen minion overlay.
  - **Clipboard Inspection** *(checkable)* — Pauses or resumes automatic `Ctrl+C` checking (stays synced with Settings).
  - **Global Hotkeys** *(checkable)* — Dynamically registers or unregisters all global shortcuts (`Ctrl+Shift+Space`, `Ctrl+Shift+A`, `Ctrl+Shift+P`; persisted as `hotkeys_enabled`).
  - **Auto-Paste on Accept** *(checkable)* — Toggles automatic `Ctrl+V` pasting after accepting a fix.
  - **Auto-Hide Diff Bubble** *(checkable)* — Toggles automatic hiding of the Diff Bubble (`0s` off by default; toggles to `8s` or your last configured timeout).
  - **Unload LLM Sidecar** — Immediately stops `llama-server` to reclaim GPU/RAM while keeping spellcheck active.
  - **About v1.0.0** — Jumps straight to the in-app **About** overlay with version info, acknowledgments, and attribution links.
  - **Quit Word Gremlin** — Cleanly stops the app, `llama-server`, `wg-gec-worker`, and the radio daemon (backed by a Windows Job Object and `JoinSet` async task abort so no orphan processes survive).

### 4.2 Two-Window Tauri v2 Shell & IPC Hardening
Word Gremlin uses two focused Tauri webviews coordinated by `ui/workbench/workbench_shell.ts` and `ui/windowing/`:
- **`index.html` (`main.ts`):** Always-on-top mascot canvas using an OS-level mouse hook (`gremlin-mouse-hook`) for crisp pixel hit-testing, plus the lightweight Diff Bubble popover.
- **`panels.html` (`panels.ts`):** Single unified floating **Workbench** hosting Chat, Proofread Studio, Bench, and Settings with magnetic edge snapping (`snap_solver.ts`), directional resizing, and persistent `SnapBond` clusters.

Every frontend `invoke()` call is checked against Rust's `generate_handler![]` list by `npm run check:ipc` (`85` frontend targets verified 1-to-1 against `85` Rust registered commands), all UI icons render as inline **Font Awesome Free 7.x** SVGs (`ui/icons.ts`, CC BY 4.0) alongside the custom shuffling-boxes loading spinner, and `tauri.conf.json` enforces `withGlobalTauri: false` with an explicit Content Security Policy.

### 4.3 `.wgs` v1 Skins, On-Demand Pocket TTS & Chunked `assets-v1`
- **`.wgs` Skin Archives:** Each mascot skin (`gremlin`, `sourCherry`, `kitty`, `cybernetic`) is packed into a single memory-mapped `.wgs` binary served over the custom `wgs://` protocol with header, alignment, CRC-32, and `64 MiB` Zstd decompression caps. For skin authoring, see [docs/HOW_TO_FILET_MIGNON.md](HOW_TO_FILET_MIGNON.md) and [scripts/skin_tools/README.md](../scripts/skin_tools/README.md).
- **Offline Pocket TTS (`ptts`):** Runs neural text-to-speech in-process on CPU using GGUF-only (`q8_0` or `q4_0`) checkpoints (`english_18m_refl_2026-10` lightweight or `100m-v2` expressive). To keep portable release zips small, `assets-v1` hosts chunked archives (`lexical.zip`, `pocket_tts_bundle.zip`, `skins.zip`, optional `ranker_models.zip`, and `assets.sha256`), and the app fetches only the selected GGUF checkpoint on demand into `.word-gremlin/pocket_tts/` with RAII `.part` cleanup (`part_file.rs`) and streams sentences gaplessly into the Web Audio queue.

---

## 5. Operator Reference (Profiles, Flags & Tuning)

All runtime defaults live in [`config.default.json`](../config.default.json) and are overridden per-user in `.word-gremlin/config.user.json` (or via **Settings** in the app).

| Setting (`config.default.json`) | Default | Valid Values / Units | Effect |
| :--- | :--- | :--- | :--- |
| `active_skin` | `"gremlin"` | `"gremlin"`, `"sourCherry"`, `"kitty"`, `"cybernetic"` | Selects the active `.wgs` mascot skin (default scales: `0.18`, `0.26`, `0.33`, `0.28`). |
| `hotkey` / `accept_hotkey` | `CommandOrControl+Shift+Space` / `...+A` | Tauri accelerator string | Global hotkeys to toggle Chat and accept a Diff Bubble fix. |
| `proofread.hotkey` / `auto_escalate_words` | `CommandOrControl+Shift+P` / `100` | Accelerator / Word count | Opens Proofread Studio and sets the clipboard word-count threshold for automatic escalation. |
| `proofread.phonetic_enabled` | `true` | `true` / `false` | Enables Double-Metaphone (`phonetic.fst`) candidate generation alongside `lexicon.fst`. |
| `proofread.smart_ranking.enabled` | `false` | `true` / `false` (`model_id: "ettin-gec-int8"`) | Opt-in Stage 3 Ettin-68M GEC sidecar (`automate_threshold: 0.85`; retains `0 B` RAM when `false` or idle). |
| `clipboard_watch` | `true` | `true` / `false` | Enables or pauses passive `Ctrl+C` Tier 1/2 spell and grammar inspection. |
| `auto_paste_on_accept` | `false` | `true` / `false` | Automatically sends `Ctrl+V` after restoring focus when accepting a fix. |
| `llm.provider` | `"openrouter"` | `"local"`, `"openrouter"`, `"agnes"`, `"gemini"` | Routes Chat & Proofread Deep Pass requests to local `llama-server` or an OpenAI-compatible remote API. |
| `llm.active_backend` | `"vulkan"` | `"vulkan"`, `"cpu"`, `"cuda-12.4"`, `"cuda-13.5"`, `"rocm"`, `"sycl"`, `"openvino"` | Selects which `llama.cpp` backend binary runs on `127.0.0.1:<llm.port>`. |
| `llm.port` / `llm.extra_args` | `8088` / `""` | `1–65535` / CLI flag string | Configures the loopback port and optional extra `llama-server` CLI flags (blocks managed flags like `--host`, `--port`, `-m`/`--model`, `--api-key`, `--ssl-*`). |
| `llm.model_filename` | `"Qwen3.5-2B-Q4_K_M.gguf"` | `.gguf` file in `.word-gremlin/models` | Local GGUF model loaded by `llama-server` (`ctx_size: 8192`, `max_tokens: 2048`). |
| `llm.idle_unload_seconds` | `300` | Seconds (`>= 0`) | Auto-unloads `llama-server` after inactivity to return RSS below `65 MB`. |
| `llm.temperature` / `top_k` / `top_p` | `0.3` / `40` / `0.9` | Float / Int / Float | Controls local LLM sampling creativity (`thinking_enabled: false`, `reasoning_budget: 384`). |
| `mcp.enabled` / `mcp.allow_web` | `true` / `false` | `true` / `false` | Enables stdio MCP tools; `allow_web` gates web dictionary, Wikipedia, and weather tools. |
| `tts.enabled` / `tts.auto_speak` | `false` / `false` | `true` / `false` | Enables offline Pocket TTS (`english_18m_refl_2026-10`, `quant: "q8_0"` or `"q4_0"`, `dsp_profile: "post-gen-tts"`). |
| `radio.enabled` / `squelch_on_speak` | `false` / `true` | `true` / `false` | Enables optional Pandora radio MCP (`provider: "pandora"`, optional `default_station: ""` picked at runtime), drives the bottom-bar rotating track ticker, and ducks volume while TTS speaks. |
| `theme_color.hue_cycle` | `false` | `true` / `false` (`cycle_seconds: 60`) | Cycles `--gremlin-*` UI accent colors smoothly around the HSV wheel (default `hue: 199`). |

---

## 6. Detailed Use Cases & Copy-Paste Recipes

1. **First Verified Dev Run (Live Reload):**
   ```powershell
   npm run tauri dev
   ```
   *Expected result:* Vite compiles `ui/` and Cargo launches the floating mascot + system tray icon. Copy a misspelled sentence (`Ctrl+C`) to confirm the Diff Bubble pops up in `< 15 ms`, or press `Ctrl+Shift+P` to open Proofread Studio.
2. **Switch Between Local `llama-server` and Remote APIs (In-App):**
   Open **Settings → LLM & Models**:
   - *Offline local mode:* Pick `vulkan` (GPU) or `cpu`, click install to fetch `llama-server`, download a `.gguf` model into `.word-gremlin/models`, and set provider to **Local**.
   - *Remote API mode:* Select **OpenRouter** (`openrouter/free`), **Agnes AI** (`agnes-3.0-flash`), or **Google Gemini** (`gemini-3.5-flash-lite`) and save your API key.
3. **Build a Clean Portable Windows `.zip` Release:**
   ```powershell
   python scripts/app_scripts/package_release.py --zip
   ```
   *Expected result:* Produces `release/WordGremlin-Portable/` plus `release/WordGremlin-v1.0.0-Portable.zip` and its `.sha256` checksum sidecar (automatically stripping API keys and resetting window coordinates). Pass `--include-model` to bundle the configured `.gguf` file.
4. **Sync Changed Static `assets-v1` Bundles (Turnkey) or Preview a Release Cut:**
   ```powershell
   # Pack chunked assets and upload to assets-v1 only if assets.sha256 changed
   .\scripts\app_scripts\upload_ci_assets.ps1 -Pack -IfChanged

   # Preview an automated dev -> main -> tag release cut (no git mutations)
   .\scripts\app_scripts\cut_release.ps1 -Target patch -DryRun
   ```
   *(Add `-SyncRankerModels` to `upload_ci_assets.ps1` when refreshing the optional Stage 3 Ettin-68M GEC model bundle `ettin-gec-int8`.)*
5. **Inspect Runtime Logs or Run Full Pre-PR Verification Gates:**
   ```powershell
   # Tail the last 40 lines of the 5 MiB rotating runtime log
   Get-Content .word-gremlin/logs/word-gremlin.log -Tail 40
   ```
   For the complete Rust, TypeScript, IPC parity, and Python lint/test gate suite, run the canonical commands in [CONTRIBUTING.md — Required Local Gates](../CONTRIBUTING.md#required-local-gates).

---

## 7. Troubleshooting & Quick Fixes

| Symptom | Root Cause | Fix |
| :--- | :--- | :--- |
| `error: linker 'link.exe' not found` | Missing Windows C++ linker | Open Visual Studio Installer and install **Desktop development with C++**. |
| `'cargo' is not recognized` | `PATH` not refreshed after `rustup` install | Close and reopen PowerShell after running `rustup-init.exe`. |
| Diff Bubble never triggers / `dict.db` or `phonetic.fst` missing | Dictionary/FST indexes not built yet (or copied text is code/URL) | Run `python scripts/app_scripts/build_dict_db.py --out-dir assets`. Remember URLs, file paths, JSON, and code snippets are intentionally ignored. |
| Stage 3 Smart Ranking is inactive | `proofread.smart_ranking.enabled` defaults to `false` (`0 B` retained when off or idle) | Open **Settings → Proofread**, enable Smart Ranking, and download `ettin-gec-int8` on demand. |
| Unsaved Proofread Studio edits after an unexpected close | Session `.wgb` atomic backup remains on disk | Relaunch Word Gremlin (`poll_wgb_on_startup: true`) to recover the staged `.wgb` draft automatically. |
| First `cargo` build takes 5–10 minutes | Compiling `harper-core` and `ptts` with optimizations | Normal on the first run; Cargo caches compiled artifacts in `target/` for future builds. |
| `npm run build` fails with `Cannot find module` | `node_modules/` missing or out of date | Run `npm install` again in the repository root. |
| Hid the minion and cannot find Settings | Minion overlay is hidden | Right-click the **Word Gremlin** system tray icon and choose **Open Settings** (or **Hide / Show Minion**)—it restores the overlay automatically. |
| Chat says no model or `llama-server` is missing | No local backend or GGUF model installed yet | Open **Settings → LLM & Models** to install `vulkan` or `cpu` and download a model, or switch to a remote provider (`openrouter`, `agnes`, `gemini`). |
| Local `llama-server` fails to bind port `8088` | Another service is already listening on `127.0.0.1:8088` | Open **Settings → LLM & Models**, set **Port** to an open port (`1–65535`), and save—the sidecar restarts automatically on the new port. |
| Need to inspect runtime or MCP tool errors | Diagnostics required | Check `.word-gremlin/logs/word-gremlin.log` (`5 MiB` rotating log) and `.word-gremlin/mcp_tool_calls.log`. |

---

## 8. Format Note (`REM-SPEC-001`)

This repository maintains paired `docs/REMEDIAL.md` (diff-friendly text) and [`docs/REMEDIAL.html`](REMEDIAL.html) (illustrated zero-JS visual companion) onboarding guides. Update both files in the same pass whenever commands, defaults, versions, or measured figures change.
