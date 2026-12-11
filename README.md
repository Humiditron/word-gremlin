# Word Gremlin

A local-first desktop spellcheck co-pilot and pixel-art mascot built with **Tauri v2**, **Rust**, **Vanilla TypeScript + HTML5 Canvas**, a lazy `llama.cpp` sidecar, and a modular stdio **MCP Tools Manager** (`gremlin-mcp-tools` + user-configured MCP servers).

## Quick Navigation

* [Architecture & Capabilities](#architecture--capabilities)
* [Prerequisites & First-Time Setup](#prerequisites--first-time-setup)
* [Running & Packaging](#running--packaging)
* [Using Word Gremlin](#using-word-gremlin)
* [Configuration & Docs](#configuration--docs)
* [Verification](#verification)

**External Resources & Project Docs:**
* [llama.cpp Prebuilt Releases (`llama-server` — CPU / Vulkan / CUDA / ROCm / SYCL / OpenVINO)](https://github.com/ggml-org/llama.cpp/releases)
* [Kyutai Pocket TTS Models (Hugging Face)](https://huggingface.co/kyutai/pocket-tts)
* [OpenRouter (Free / Remote LLM Provider)](https://openrouter.ai/)
* Docs: [ARCHITECTURE.md](docs/ARCHITECTURE.md) · [CONFIGURATION.md](docs/CONFIGURATION.md) · [SKIN_PIPELINE.md](docs/SKIN_PIPELINE.md) · [AGENTS.md](AGENTS.md)
* Skin Authoring & GIMP Plug-ins: [scripts/skin_tools/README.md](scripts/skin_tools/README.md)

## Architecture & Capabilities

Word Gremlin runs **local-first** with zero telemetry:

1. **Tier 1 — Instant Deterministic Lookup (`< 2 ms`, Zero AI):**
   - `symspell` using an 82,834-word English frequency corpus (`.word-gremlin/frequency_dictionary_en.txt`).
   - Persistent SQLite dictionary (`.word-gremlin/dict.db`) built from Webster's Unabridged English Dictionary (`102,219` entries) plus a `user_dictionary` table for custom words.
2. **Tier 2 — Offline Grammar & Multi-Word Linter (`< 10 ms`, Zero AI):**
   - `harper-core` offline English grammar and spelling engine, paired with a noise/code filter that ignores URLs, file paths, JSON, and source code snippets.
3. **Tier 3 — Lazy Local LLM or Remote Provider + Dynamic MCP Tool Calling:**
   - **Local Sidecar (`llama-server`):** Starts on demand (`127.0.0.1:8088`) and automatically unloads after `idle_unload_seconds` (default `300s`). Supports in-app installation of `vulkan`, `cpu`, `cuda-12.4`, `cuda-13.5`, `rocm`, `sycl`, and `openvino` backends from `ggml-org/llama.cpp` releases (Windows primary, with Linux/macOS asset matching).
   - **Remote Providers:** OpenAI-compatible routing for `openrouter`, `agnes`, and `openai` with live `/v1/models` browsing.
   - **LLM Sampling Controls:** Tune `temperature`, `top_k`, `top_p`, and `max_tokens` directly in **Settings → LLM & Models**.
4. **Two-Section MCP Tools Manager (`Settings → MCP Tools Manager`):**
   - **Section A — Built-in Tools (`gremlin_tools`):** Toggle `mcp.enabled`, `allow_web`, and individual built-in tools (`dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, `web_dict_lookup`, `wiki_lookup`).
   - **Section B — User MCP Servers:** Select from configured servers in `mcp_servers.default.json`, inspect discovered `tools/list` schemas asynchronously, toggle servers or individual tools on/off, and add/remove custom stdio MCP servers.
   - Enabled tools are injected dynamically into the active skin's system prompt at chat time.
5. **Offline Neural TTS (Kyutai Pocket TTS v4.0 — 18M, Q8):**
   - In-process CPU synthesis (`english_18m_refl_2026-10`, `q8_0`) with sentence/clause streaming over Tauri `Channel` into a gapless Web Audio `AudioContext` queue.
   - Includes **Auto-speak**, per-skin custom `.safetensors` voices, and runtime voice controls (**Speed** `0.5×–2.0×`, **Temperature**, **Decode Steps**, **Noise Clamp**, **EOS Threshold**).
6. **Theme-Synced Overlay & Live HSV Hue Cycling:**
   - All UI panels and controls bind to `--gremlin-*` theme CSS variables, with optional **HSV Hue Cycle** (`cycle_seconds: 20`) and customizable in **Settings → Theme & Colors**.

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
3. **Build the Rust workspace** (including `gremlin-mcp-tools`):
   ```powershell
   cargo build --workspace
   ```
4. **Configure Local LLM or Remote Provider (In-App):**
   Open **Settings → LLM & Models** to install a `llama.cpp` backend and download a GGUF model, or select **OpenRouter / Agnes AI / OpenAI** and enter your API key.

## Running & Packaging

### Development Mode (Live Reload)
```powershell
npm run tauri dev
```

### Portable Release Package
Build optimized release binaries (`word-gremlin.exe` + `gremlin-mcp-tools.exe`) and assemble a clean portable bundle in `release/WordGremlin-Portable/`:
```powershell
python scripts/app_scripts/package_release.py
```
Pass `--zip` to also generate `release/WordGremlin-Portable.zip`, or `--include-model` to bundle the configured `.gguf` model. Release packaging automatically resets window coordinates, strips API keys, and enables `hue_cycle`, `clipboard_watch`, `mcp.enabled`, and `tts.enabled` (with `hue_cycle`, `allow_web`, and `auto_speak` defaulting to `false`).
> Note: when you're ready to ship this in a new portable zip, run,
> `python scripts/app_scripts/bump_version.py patch --commit --tag --push` and,
> `python scripts/app_scripts/package_release.py --out-dir release/WordGremlin-v0.0.0-Portable --zip`

## Using Word Gremlin

* **Passive Clipboard Check:** Copy any word or sentence (`Ctrl+C`). Word Gremlin inspects it in `< 15 ms` and opens the diff bubble when typos or grammar issues are found:
  * **Accept Fix (`Ctrl+Shift+A`)** — Writes corrected text to the clipboard (and auto-pastes if enabled).
  * **✨ Smart Fix** — Rewrites text using the active LLM provider.
  * **🔊 Speak / ⏹ Stop** — Speaks the definition or corrected text via Pocket TTS.
  * **+ Dict** — Adds the flagged word to `user_dictionary`.
* **Chat & Settings:** Press **`Ctrl+Shift+Space`** (or double-click / right-click the mascot, or use the **System Tray** icon) to toggle the Chat Drawer, and click **⚙** to open Settings.
* **Unload / Quit:** Use **Unload LLM** in Chat/Settings/Tray to stop `llama-server` while keeping deterministic spellcheck active, or **Quit** to exit cleanly.

## Configuration & Docs

* [`config.default.json`](config.default.json) — Unified app, LLM, MCP, TTS, theme, and hotkey configuration.
* [`mcp_servers.default.json`](mcp_servers.default.json) — Built-in and user-installed stdio MCP server registry.
* [Configuration Guide](docs/CONFIGURATION.md) · [Architecture Spec](docs/ARCHITECTURE.md) · [Skin Pipeline](docs/SKIN_PIPELINE.md)

## Verification

```powershell
cargo test --workspace
npm run build
```

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
