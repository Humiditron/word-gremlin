# Word Gremlin

A local, CPU-friendly desktop spellcheck co-pilot and pixel-art mascot built with **Tauri v2**, **Rust**, **Vanilla TypeScript + HTML5 Canvas**, a lazy `llama.cpp` sidecar, and a lightweight Rust stdio MCP tool server (`gremlin-mcp-tools`).

---

## Quick Navigation

**Sections:**
* [Scope & Architecture](#scope--architecture)
* [Prerequisites & First-Time Setup](#prerequisites--first-time-setup)
* [How to Start the App](#how-to-start-the-app)
* [How to Use the App](#how-to-use-the-app)
* [How to Stop the App](#how-to-stop-the-app)
* [Configuration](#configuration)
* [Verification Commands](#verification-commands)
* [Contributors](#contributors)

**Downloads, Config & Specs:**
* [llama.cpp Prebuilt Releases (`llama-server.exe` — CPU / Vulkan / CUDA)](https://github.com/ggml-org/llama.cpp/releases)
* [Kyutai Pocket TTS Models (Hugging Face)](https://huggingface.co/kyutai/pocket-tts)
* [OpenRouter (Free / Remote LLM Provider)](https://openrouter.ai/)
* Project Config: [config.default.json](config.default.json) · [mcp_servers.default.json](mcp_servers.default.json)
* Architecture & Config Docs: [ARCHITECTURE.md](docs/ARCHITECTURE.md) · [CONFIGURATION.md](docs/CONFIGURATION.md) · [SKIN_PIPELINE.md](docs/SKIN_PIPELINE.md)
* Authoring Tools & GIMP Plug-ins: [scripts/skin_tools/README.md](scripts/skin_tools/README.md)

---

## Scope & Architecture

Word Gremlin runs **local-first** with zero telemetry: passive Tier 1/2 spellcheck and offline neural TTS run 100% locally on your machine, while Tier 3 chat supports both a lazy local `llama.cpp` sidecar (`127.0.0.1:8088`) and optional remote OpenAI-compatible providers (`openrouter`, `agnes`, `openai`):

1. **Tier 1 — Instant Deterministic Lookup (`< 2 ms`, Zero AI):**
   - `symspell` using the official 82,834-word English frequency corpus (`.word-gremlin/frequency_dictionary_en.txt`).
   - Local SQLite dictionary (`.word-gremlin/dict.db`) built from Webster's Unabridged English Dictionary (`102,219` entries) plus a `user_dictionary` table for custom words.
2. **Tier 2 — Offline Grammar & Multi-Word Linter (`< 10 ms`, Zero AI):**
   - `harper-core` offline English grammar and spelling engine, paired with a noise/code filter that ignores URLs, file paths, JSON, and source code snippets.
3. **Tier 3 — Lazy Local LLM or Remote Provider + MCP Tools (On-Demand Chat & Smart Fix):**
   - `llama-server` (`--n-gpu-layers 0` on CPU, or Vulkan via `llm.backends` in `config.default.json`) starts **only** when you send a chat message or click **✨ Smart Fix**, and automatically unloads after `idle_unload_seconds` (default `300s`) to return RAM to `< 65 MB`. You can also switch providers in Settings to `openrouter`, `agnes`, or `openai`.
   - `crates/gremlin-mcp-tools` exposes 6 stdio MCP tools:
     - `dict_lookup` — Look up definitions, POS, IPA, and synonyms in `dict.db`.
     - `user_dict_add` — Add custom words to `user_dictionary` and the frequency list.
     - `notes_append` — Append markdown notes safely inside `.word-gremlin/notes/` (path-traversal protected).
     - `notes_search` — Search across `.word-gremlin/notes/`.
     - `web_dict_lookup` — Online Free Dictionary API v2 lookup (strictly gated behind `mcp.allow_web` / `--allow-web`).
     - `wiki_lookup` — Online Wikipedia summary lookup (strictly gated behind `mcp.allow_web` / `--allow-web`).
4. **Offline Neural TTS (Kyutai Pocket TTS v4.0 — 18M, Q8):**
   - In-process `xn` / `ptts` CPU synthesis (`english_18m_refl_2026-10`, `q8_0`) with sentence/clause streaming over Tauri `Channel` into a gapless Web Audio `AudioContext` queue, click-to-stop toggle (`🔊 Speak` ↔ `⏹ Stop`), optional **Auto-speak**, and per-skin custom `.safetensors` voices.
5. **Fail-Loud Policy (No Silent Fallbacks):**
   - Missing or invalid `config.default.json`, configured `.gguf` model, `llama-server.exe`, `dict.db`, or `frequency_dictionary_en.txt` halts initialization or raises an immediate `ALERT` banner in the overlay UI.

---

## Prerequisites & First-Time Setup

Ensure **Rust** (`cargo`, `rustc`), **Node.js** (`npm`), and **Python 3** are installed and on `PATH`.

1. **Install frontend dependencies:**
   ```powershell
   npm install
   ```
2. **Build the local SQLite dictionary (`dict.db`) and SymSpell frequency corpus:**
   ```powershell
   python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin
   ```
   *(Fetches and caches Webster's Unabridged JSON and SymSpell's 82,765-word frequency list into `.word-gremlin/cache/`.)*
3. **Configure `llama-server.exe` & Download a Hardware-Matched Model (1–8 Wizard):**
   Run the interactive setup wizard to point Word Gremlin to your `llama-server.exe` binary and choose a profile (`1`–`8`) matching your RAM / GPU VRAM:
   ```powershell
   python scripts/app_scripts/fetch_models.py
   ```
   * **Options 1–3 (CPU-Only):** `4 GB` (`Qwen2.5-1.5B`), `8 GB` (`Llama-3.2-3B`), `16+ GB` (`Qwen2.5-7B`)
   * **Options 4–8 (Vulkan GPU):** `2–4 GB`, `4–6 GB`, `8 GB`, `12 GB` (`Q6_K`), `16+ GB` (`14B`)
   * **Non-interactive / CLI flags:**
     ```powershell
     python scripts/app_scripts/fetch_models.py --list
     python scripts/app_scripts/fetch_models.py --choice 1 --server-exe "C:\llama-b12633-bin-win-cpu-x64\llama-server.exe"
     python scripts/app_scripts/fetch_models.py --verify-only
     ```
4. **Build the Rust workspace** (including `gremlin-mcp-tools`):
   ```powershell
   cargo build --workspace
   ```

---

## How to Start the App

### Development Mode (Live Reload)
```powershell
npm run tauri dev
```
This starts the Vite dev server and launches the transparent, always-on-top Tauri overlay window.

### Production Build & Portable Release Package
To build optimized release binaries (`word-gremlin.exe` + `gremlin-mcp-tools.exe`) and assemble a self-contained portable folder in `release/WordGremlin-Portable/` (with zero console window on launch):
```powershell
python scripts/app_scripts/package_release.py
```
*(Pass `--zip` to also generate `release/WordGremlin-Portable.zip`, or `--include-model` to bundle the configured `.gguf` model instead of omitting it by default.)*

Then launch `.\release\WordGremlin-Portable\word-gremlin.exe` directly, or run `npm run tauri build` to generate NSIS/MSI installers.

---

## How to Use the App

* **Passive Clipboard Check:** Copy any word or sentence (`Ctrl+C`). Word Gremlin inspects it deterministically in `< 15 ms` (ignoring code/URLs/JSON). If it spots a typo or grammar issue, it transitions to `smug` and opens the diff bubble:
  * **Accept Fix** (or **`Ctrl+Shift+A`**) — Writes the corrected text back to your clipboard (and auto-pastes if **Auto-Paste on Accept** is enabled).
  * **✨ Smart Fix** — Rewrites the text using the active LLM provider.
  * **🔊 Speak / ⏹ Stop** — Reads the definition or corrected text aloud via Pocket TTS (click again to stop).
  * **+ Dict** — Adds the flagged word to `user_dictionary` so it won't be flagged again.
  * **Dismiss** — Closes the bubble.
* **Move the Mascot & Popups Independently:** Click and drag the pixel-art gremlin anywhere on your screen (skins share a persistent bottom-center anchor across switches and scale changes). Each popup (`chat`, `bubble`, `config`) moves independently via its header, anchors by its top-left corner, and persists its `(x, y)` coordinates across reboots. Transparent background pixels pass clicks through to underlying desktop windows.
* **Open Chat, Settings & System Tray:** Press **`Ctrl+Shift+Space`** (or double-click / right-click the gremlin, or use the **System Tray** icon) to toggle the chat drawer, and click **⚙** to open collapsible Settings (**General & Skin** with `idle` frame #1 hover preview, **LLM & Models** with download progress bar, **Voice & TTS (Pocket TTS 18M)** with Auto-speak, voice selector, download progress bar, and Test Speak toggle, **Theme & Colors** with HSV Hue Cycle + Custom Color Override, and **Action Speeds (FPS)**). Sending a prompt lazy-starts `llama-server` (when `provider` is `"local"`) with `gremlin-mcp-tools` attached.

---

## How to Stop the App

* **Quit Completely (In-App):** Open the Chat Drawer (`Ctrl+Shift+Space` or click/right-click the gremlin) and click **Quit App**. This cleanly terminates `llama-server` (if running) and exits Word Gremlin.
* **Unload Only the LLM Sidecar (Keep Deterministic Spellcheck Running):** Click **Unload LLM** in the Chat Drawer, or wait `300` seconds for the idle TTL reaper to unload `llama-server` automatically.
* **Quit from Terminal:** Press **`Ctrl+C`** in the terminal running `npm run tauri dev` (on window exit, the Rust backend also terminates the `llama-server` child process).

---

## Configuration

Everything is configured in **one single file**, `config.default.json`:
* `active_skin`: Active skin pack in `skins/` (`"gremlin"`, `"kitty"`, `"sourCherry"`, `"cybernetic"`). Switchable live from the Settings skin dropdown (with `idle` frame #1 hover preview; full-animation inspection GIFs live in `skins/_preview_assets/skins/`).
* `mascot_position` & `panel_positions`: Saved `{ "x": ..., "y": ... }` coordinates for the mascot and each independent popup (`chat`, `bubble`, `config`).
* `skin_scales` & `state_fps`: Per-skin display scale and per-state animation FPS overrides.
* `theme_color`: Persistent HSV Hue Cycle (`hue_cycle`, `cycle_seconds`) and Custom Color Override (`custom_enabled`, `hue`, `saturation`, `value`) settings.
* `hotkey`, `accept_hotkey`, `clipboard_watch`, `auto_paste_on_accept`, `bubble_auto_hide_seconds`: Global chat/accept hotkeys and clipboard/bubble behavior toggles.
* `llm`: Active `provider` (`"local"`, `"openrouter"`, `"agnes"`, `"openai"`), `model_filename`, `models_dir`, `ctx_size`, `port` (`8088`), `idle_unload_seconds`, `active_backend` (`"cpu"` or `"vulkan"`) with `backends.<name>.server_exe`, plus remote provider config blocks.
* `mcp`: Enables `gremlin-mcp-tools` (`mcp_servers.default.json`) and `--allow-web` gating (`allow_web`).
* `tts`: Offline Pocket TTS settings (`enabled`, `auto_speak`, `model`, `quant`, `voice`, `skin_voices`, `lang`).

---

## Verification Commands

```powershell
cargo test --workspace
npm run build
python scripts/app_scripts/fetch_models.py --verify-only
```

---

## Contributors

* **Antigravity (Google DeepMind)** — Cyber Girl skin pipeline, smart keyframe extraction, HSV theme controls, independent panel layout, and UI polish.
