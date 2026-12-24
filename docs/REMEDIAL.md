# Word Gremlin — Remedial Guide & Operator Workbook

| Field | Value |
| :--- | :--- |
| Document Format | `REM-SPEC-001` |
| Project & Version | `word-gremlin` v`0.1.6` |
| Effective Date | `2026-12-23` |
| Visual Companion | [REMEDIAL.html](REMEDIAL.html) |

Never touched Rust, Tauri, or a multi-language desktop build before? This workbook explains how Word Gremlin works in plain English, walks through one-time Windows setup, documents everyday hotkeys and tray controls, lists verified operator defaults, and gives copy-paste fixes for common snags.

- **Dev quickstart & release packaging:** [README.md](../README.md#prerequisites--first-time-setup)
- **Full lint, test & build gates:** [CONTRIBUTING.md](../CONTRIBUTING.md#required-local-gates)
- **Deep module map & invariants:** [ARCHITECTURE.md](ARCHITECTURE.md)
- **Exhaustive config key reference:** [CONFIGURATION.md](CONFIGURATION.md)

---

## 1. The 60-Second Mental Model

Think of Word Gremlin as a **three-stage editorial assistant glued together by Tauri v2**:

1. **The Fast-Path Inspector (Rust — `< 15 ms`, Zero AI):** Whenever you copy text (`Ctrl+C`), the Rust backend filters out code/URLs and checks the text locally using a memory-mapped FST lexicon (`lexicon.fst`, `< 2 ms`), a local SQLite Wiktionary database (`dict.db`), and the offline `harper-core` grammar engine (`< 10 ms`). If it spots a typo or grammar slip, a **Diff Bubble** pops up next to your pixel-art mascot.
2. **The On-Demand AI & Tool Bench (Lazy `llama-server` or Remote API + MCP):** When you press `Ctrl+Shift+Space` to open the **Chat Drawer**, Word Gremlin wakes up a local `llama.cpp` sidecar (`127.0.0.1:8088`, auto-unloaded after `300s` idle) or calls your chosen remote API (`openrouter`, `agnes`, or `gemini`), optionally invoking stdio **MCP** (Model Context Protocol) tools for dictionary lookups, local notes, weather, or Pandora radio.
3. **The Floating Pixel-Art Shell (`ui/` — Vanilla TypeScript + HTML5 Canvas + Vite 8):** Renders the transparent mascot overlay, magnetic-snapping panels, and standalone tool windows, while Python helper scripts (`scripts/`) build the dictionary database, compile `.wgs` skin packs, and zip clean portable releases.

**Single Most Important Invariant:** Word Gremlin is **local-first with zero telemetry**. Passive spellcheck, grammar checking, and Pocket TTS run 100% on your machine with `< 65 MB` idle RAM. Data leaves your host only when you explicitly configure a remote LLM provider, enable web MCP lookups (`allow_web: true`), set a weather location, stream Pandora radio, or download a model/backend.

---

## 2. Prerequisites, Toolchain & Environment Setup

Install these tools once on Windows (in this order), then **close and reopen PowerShell** so Windows refreshes `PATH`.

| Requirement | Version / Target | Why It Is Needed |
| :--- | :--- | :--- |
| Microsoft C++ Build Tools | Visual Studio Build Tools (**Desktop development with C++**) | Provides `link.exe` so Rust can link native Windows `.exe` binaries. |
| Rust (`rustup`) | `1.92+` (Edition 2024: `rustc`, `cargo`, `rustfmt`, `clippy`) | Compiles the four Rust workspace crates (`gremlin-app`, `gremlin-mcp-tools`, `gremlin-radio-mcp`, `gremlin-protocol`). |
| Node.js | `24 LTS` (`node`, `npm`) | Runs Vite 8 frontend builds, TypeScript/Biome/Oxlint/ESLint checks, and native `node --test`. |
| Python | `3.14+` (`python`) | Runs dictionary builder (`build_dict_db.py`), skin tools, and portable `.zip` release packaging. |
| WebView2 Runtime | Windows 10/11 built-in (or Evergreen Bootstrapper) | Powers Tauri v2's lightweight desktop webview without bundling Chromium. |

```powershell
# 1. Verify all five tools respond in a fresh PowerShell window
rustc --version
cargo --version
node --version
npm --version
python --version

# 2. Install frontend packages, build the offline dictionary + FST index, and compile Rust
npm install
python scripts/app_scripts/build_dict_db.py --out-dir assets
cargo build --workspace
```

*(First-run note: the initial `cargo` compile takes 5–10 minutes while `harper-core` and `ptts` build with optimizations. Subsequent builds reuse `target/` and finish in seconds.)*

---

## 3. Repository Architecture & File Map

```text
Ctrl+C Copy ──► Noise Filter ──► Tier 1 (lexicon.fst + dict.db, <2ms) ──► Tier 2 (harper-core, <10ms) ──► Diff Bubble
                                                                                                             │
Ctrl+Shift+Space ──► Chat Drawer ──► Tier 3 (Lazy llama-server :8088 OR OpenRouter/Agnes/Gemini) ◄───────────┘
                          │                  │
                          ▼                  ▼
                 Pocket TTS (CPU)     MCP Session Pool (gremlin-mcp-tools + gremlin-radio-mcp + user stdio)
```

| Path | Plain-English Role |
| :--- | :--- |
| `ui/` | Floating frontend: mascot canvas (`index.html`), Diff Bubble / Chat Drawer / Settings (`panels.html`), and standalone tool windows (`tool_window.html`). |
| `crates/gremlin-app/` | Main Rust + Tauri v2 daemon: clipboard watcher, Tier 1/2 lexical engine, Pocket TTS, `llama-server` supervisor, `.wgs` skin protocol, tray menu, and `5 MiB` rotating logs. |
| `crates/gremlin-mcp-tools/` | Built-in stdio MCP server: local dictionary, custom words, local notes, plus opt-in web dictionary, Wikipedia, geocoding, and MET Norway weather. |
| `crates/gremlin-radio-mcp/` | Pure-Rust Pandora radio daemon (`127.0.0.1:<port>`) and stdio MCP server with machine-bound encrypted `player.hash` credentials. |
| `crates/gremlin-protocol/` | Shared Rust types for radio state snapshots and encrypted credential files (`player.hash`, `api_keys.hash`). |
| `assets/` | Tracked `splash.png` plus gitignored dev binaries (`skins/*.wgs`, `dict.db`, `lexicon.fst`, `pocket_tts/`, `.kaikki/`) hosted on the `assets-v1` GitHub Release. |
| `scripts/` | Python and Node utilities (`scripts/app_scripts/` for dictionary/release/IPC checks; `scripts/skin_tools/` for pixel-art skin authoring). |
| `.word-gremlin/` | Local runtime state directory: `config.user.json`, `logs/word-gremlin.log`, `mcp_tool_calls.log`, `badges/`, `models/`, `pocket_tts/`, and portable dictionary files. |

---

## 4. Plain-English Subsystem Deep Dives

### 4.1 Everyday App Controls & System Tray
Once launched, the pixel-art mascot floats on your desktop and a **Word Gremlin** icon sits in the Windows system tray (bottom-right taskbar):

- **Copy Text (`Ctrl+C`):** Inspects copied text locally in `< 15 ms` and opens the **Diff Bubble** if a typo or grammar issue is detected. URLs, file paths, JSON, and code snippets are intentionally skipped.
- **Accept Fix (`Ctrl+Shift+A` or click Accept):** Writes the corrected text to your clipboard, restores focus to your previous foreground window, and optionally pastes it (`auto_paste_on_accept`).
- **Open / Hide Chat (`Ctrl+Shift+Space`, double-click mascot, or left-click tray icon):** Toggles the **Chat Drawer** for local or remote LLM chat with MCP tool traces and optional weather marquee.
- **Right-Click System Tray Menu:**
  - **Toggle Chat / HUD** — Opens or closes the Chat Drawer (restoring the overlay if hidden).
  - **Hide / Show Mascot** — Temporarily hides or restores the on-screen mascot overlay.
  - **Open Settings & Speeds** — Opens the Settings drawer even when the mascot is hidden.
  - **Toggle Clipboard Inspector** — Pauses or resumes automatic `Ctrl+C` checking.
  - **Unload LLM Sidecar** — Immediately stops `llama-server` to reclaim GPU/RAM while keeping spellcheck active.
  - **Quit Word Gremlin** — Cleanly terminates the app, `llama-server`, and the radio daemon (backed by a Windows Job Object so no orphan processes survive).

### 4.2 Multi-Window Tauri v2 Shell & IPC Hardening
Instead of cramming everything into one giant transparent window, Word Gremlin uses three focused Tauri webviews:
- **`index.html` (`main.ts`):** Always-on-top mascot canvas using an OS-level mouse hook for crisp pixel hit-testing.
- **`panels.html` (`panels.ts`):** Hosts the Diff Bubble, Chat Drawer, and Settings Drawer with magnetic edge snapping (`snap_solver.ts`) and persistent `SnapBond` clusters.
- **`tool_window.html` (`tool_window.ts`):** Hosts standalone decorated utility windows (such as the benchmark widget via `?widget=<id>`).

Every frontend `invoke()` call is checked against Rust's `generate_handler![]` list by `npm run check:ipc` (currently `66` frontend targets verified against `72` Rust commands), and `tauri.conf.json` enforces `withGlobalTauri: false` with an explicit Content Security Policy.

### 4.3 `.wgs` v1 Skins & On-Demand Pocket TTS
- **`.wgs` Skin Archives:** Each mascot skin (`gremlin`, `sourCherry`, `kitty`, `cybernetic`) is packed into a single memory-mapped `.wgs` binary served over the custom `wgs://` protocol with header, alignment, CRC-32, and `64 MiB` Zstd decompression caps. For skin authoring, see [docs/HOW_TO_FILET_MIGNON.md](HOW_TO_FILET_MIGNON.md) and [scripts/skin_tools/README.md](../scripts/skin_tools/README.md).
- **Offline Pocket TTS (`ptts`):** Runs neural text-to-speech in-process on CPU using GGUF-only (`q8_0` or `q4_0`) checkpoints (`english_18m_refl_2026-10` lightweight or `100m-v2` expressive). To keep portable release zips small, the app downloads only the selected GGUF checkpoint on demand into `.word-gremlin/pocket_tts/` and streams synthesized sentences gaplessly into the Web Audio queue.

---

## 5. Operator Reference (Profiles, Flags & Tuning)

All runtime defaults live in [`config.default.json`](../config.default.json) and are overridden per-user in `.word-gremlin/config.user.json` (or via **Settings** in the app).

| Setting (`config.default.json`) | Default | Valid Values / Units | Effect |
| :--- | :--- | :--- | :--- |
| `active_skin` | `"gremlin"` | `"gremlin"`, `"sourCherry"`, `"kitty"`, `"cybernetic"` | Selects the active `.wgs` mascot skin (default scales: `0.18`, `0.30`, `0.33`, `0.32`). |
| `hotkey` / `accept_hotkey` | `CommandOrControl+Shift+Space` / `...+A` | Tauri accelerator string | Global hotkeys to toggle the Chat Drawer and accept a Diff Bubble fix. |
| `clipboard_watch` | `true` | `true` / `false` | Enables or pauses passive `Ctrl+C` Tier 1/2 spell and grammar inspection. |
| `auto_paste_on_accept` | `false` | `true` / `false` | Automatically sends `Ctrl+V` after restoring focus when accepting a fix. |
| `llm.provider` | `"openrouter"` | `"local"`, `"openrouter"`, `"agnes"`, `"gemini"` | Routes Chat Drawer requests to local `llama-server` or an OpenAI-compatible remote API. |
| `llm.active_backend` | `"vulkan"` | `"vulkan"`, `"cpu"`, `"cuda-12.4"`, `"cuda-13.5"`, `"rocm"`, `"sycl"`, `"openvino"` | Selects which `llama.cpp` backend binary runs on `127.0.0.1:8088`. |
| `llm.model_filename` | `"Qwen3.5-2B-Q4_K_M.gguf"` | `.gguf` file in `.word-gremlin/models` | Local GGUF model loaded by `llama-server` (`ctx_size: 8192`, `max_tokens: 2048`). |
| `llm.idle_unload_seconds` | `300` | Seconds (`>= 0`) | Auto-unloads `llama-server` after inactivity to return RSS below `65 MB`. |
| `llm.temperature` / `top_k` / `top_p` | `0.3` / `40` / `0.9` | Float / Int / Float | Controls local LLM sampling creativity (`thinking_enabled: false`, `reasoning_budget: 384`). |
| `mcp.enabled` / `mcp.allow_web` | `true` / `false` | `true` / `false` | Enables stdio MCP tools; `allow_web` gates web dictionary, Wikipedia, and weather tools. |
| `tts.enabled` / `tts.auto_speak` | `false` / `false` | `true` / `false` | Enables offline Pocket TTS (`english_18m_refl_2026-10`, `quant: "q8_0"` or `"q4_0"`, `dsp_profile: "post-gen-tts"`). |
| `radio.enabled` / `squelch_on_speak` | `false` / `true` | `true` / `false` | Enables optional Pandora radio MCP (`provider: "pandora"`) and ducks volume while TTS speaks. |
| `theme_color.hue_cycle` | `false` | `true` / `false` (`cycle_seconds: 20`) | Cycles `--gremlin-*` UI accent colors smoothly around the HSV wheel (default `hue: 199`). |

---

## 6. Detailed Use Cases & Copy-Paste Recipes

1. **First Verified Dev Run (Live Reload):**
   ```powershell
   npm run tauri dev
   ```
   *Expected result:* Vite compiles `ui/` and Cargo launches the floating mascot + system tray icon. Copy a misspelled sentence (`Ctrl+C`) to confirm the Diff Bubble pops up in `< 15 ms`.
2. **Switch Between Local `llama-server` and Remote APIs (In-App):**
   Open **Settings → LLM & Models**:
   - *Offline local mode:* Pick `vulkan` (GPU) or `cpu`, click install to fetch `llama-server`, download a `.gguf` model into `.word-gremlin/models`, and set provider to **Local**.
   - *Remote API mode:* Select **OpenRouter** (`openrouter/free`), **Agnes AI** (`agnes-3.0-flash`), or **Google Gemini** (`gemini-3.5-flash-lite`) and save your API key.
3. **Build a Clean Portable Windows `.zip` Release:**
   ```powershell
   python scripts/app_scripts/package_release.py --zip
   ```
   *Expected result:* Produces `release/WordGremlin-Portable/` plus `release/WordGremlin-v0.1.6-Portable.zip` and its `.sha256` checksum sidecar (automatically stripping API keys and resetting window coordinates). Pass `--include-model` to bundle the configured `.gguf` file.
4. **Refresh Static `assets-v1` Skins or Dictionary Without Re-Quantizing TTS:**
   ```powershell
   .\.venv\Scripts\python.exe scripts\app_scripts\pack_ci_assets.py --skip-quantize
   .\scripts\app_scripts\upload_ci_assets.ps1
   ```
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
| Diff Bubble never triggers / `dict.db` missing | Dictionary index has not been built yet (or copied text is code/URL) | Run `python scripts/app_scripts/build_dict_db.py --out-dir assets`. Remember URLs, file paths, JSON, and code snippets are intentionally ignored. |
| First `cargo` build takes 5–10 minutes | Compiling `harper-core` and `ptts` with optimizations | Normal on the first run; Cargo caches compiled artifacts in `target/` for future builds. |
| `npm run build` fails with `Cannot find module` | `node_modules/` missing or out of date | Run `npm install` again in the repository root. |
| Hid the mascot and cannot find Settings | Mascot overlay is hidden | Right-click the **Word Gremlin** system tray icon and choose **Open Settings & Speeds**—it restores the overlay and opens Settings automatically. |
| Chat says no model or `llama-server` is missing | No local backend or GGUF model installed yet | Open **Settings → LLM & Models** to install `vulkan` or `cpu` and download a model, or switch to a remote provider (`openrouter`, `agnes`, `gemini`). |
| Need to inspect runtime or MCP tool errors | Diagnostics required | Check `.word-gremlin/logs/word-gremlin.log` (`5 MiB` rotating log) and `.word-gremlin/mcp_tool_calls.log`. |

---

## 8. Format Note (`REM-SPEC-001`)

This repository maintains paired `docs/REMEDIAL.md` (diff-friendly text) and [`docs/REMEDIAL.html`](REMEDIAL.html) (illustrated zero-JS visual companion) onboarding guides. Update both files in the same pass whenever commands, defaults, versions, or measured figures change.
