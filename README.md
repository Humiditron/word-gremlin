# Word Gremlin

A local-first desktop spellcheck co-pilot and pixel-art mascot built with **Tauri v2**, **Rust**, **Vanilla TypeScript + HTML5 Canvas**, a lazy `llama.cpp` sidecar, and a modular stdio **MCP Tools Manager** (`gremlin-mcp-tools` + user-configured MCP servers).

## Quick Navigation

* [Capabilities](#capabilities)
* [Proofread Benchmarks (CoNLL-2014)](#proofread-benchmarks-conll-2014)
* [Privacy & Data Handling](#privacy--data-handling)
* [Prerequisites & First-Time Setup](#prerequisites--first-time-setup)
* [Running & Packaging](#running--packaging)
* [Using Word Gremlin](#using-word-gremlin)
* [Documentation Map](#documentation-map)

**External Resources & Project Docs:**
* [llama.cpp Prebuilt Releases (`llama-server` — CPU / Vulkan / CUDA / ROCm / SYCL / OpenVINO)](https://github.com/ggml-org/llama.cpp/releases)
* [Kyutai Pocket TTS Models (Hugging Face)](https://huggingface.co/kyutai/pocket-tts)
* [OpenRouter (Free / Remote LLM Provider)](https://openrouter.ai/)
* Docs: [REMEDIAL.md](docs/REMEDIAL.md) · [REMEDIAL.html](docs/REMEDIAL.html) · [ARCHITECTURE.md](docs/ARCHITECTURE.md) · [CONFIGURATION.md](docs/CONFIGURATION.md) · [WGS_SKIN_BIN_FORMAL_SPEC.md](docs/WGS_SKIN_BIN_FORMAL_SPEC.md) · [SPEC-REPO-001.md](docs/specs/SPEC-REPO-001.md) · [SPEC-WG-PROOF-001.md](docs/specs/SPEC-WG-PROOF-001.md) · [SPEC-WG-SOL-001](docs/specs/SPEC-WG-SOL-001) · [SPEC-WORK-001.md](docs/specs/SPEC-WORK-001.md) · [ISSUE_PATTERNS.md](docs/ISSUE_PATTERNS.md) · [AGENTS.md](AGENTS.md)
* Skin Authoring Tools: [scripts/skin_tools/README.md](scripts/skin_tools/README.md)

## Capabilities

Word Gremlin runs **local-first** with zero telemetry (see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the module map and runtime invariants):

1. **Tier 1 — Four-Stage Spellchecking & Instant Lookup (`< 2 ms`, Zero AI by Default):**
   - Memory-mapped `fst` indexes (`lexicon.fst` and Double-Metaphone `phonetic.fst`), staggered ANSI QWERTY-weighted OSA edit distance, split-word recovery, and a persistent SQLite dictionary (`dict.db`, auto-inflated from `dict.db.zst` in portable releases) built from [Kaikki.org](https://kaikki.org/) English Wiktionary data (CC BY-SA 4.0) with a `user_dictionary` table.
   - Stage 2 Early-Exit Margin Gate bypasses neural inference on clear single-edit typos; optional Stage 3 Ettin-68M `GECToR` grammar & spelling correction (`proofread.smart_ranking.enabled`, isolated `wg-gec-worker` sidecar with `0 B` retained when off or idle, plus opt-out idle-unload toggle) routes calibrated edits into `AutoCorrect` / `Suggest` decisions.
2. **Tier 2 — Offline Grammar & Proofread Studio (`Ctrl+Shift+P`):**
   - `harper-core` offline English grammar and spelling engine with a format-agnostic prose-vs-code confidence grader that skips URLs, file paths, JSON, and source code.
   - Unified floating Workbench (`Edit` / `Diff` / `Preview`, Triage Deck with inline Custom Write-In, Pocket TTS Read Aloud, `.wgb` atomic crash recovery, clipboard auto-escalation `> 100 words`, and cancellable paragraph-gated LLM Deep Pass).
3. **Tier 3 — Lazy Local LLM or Remote Provider + Dynamic MCP Tool Calling:**
   - **Local Sidecar (`llama-server`):** Starts on demand (`127.0.0.1:8088`) with optional idle unload (`idle_unload_enabled`, default `300s`). Supports in-app installation of `vulkan`, `cpu`, `cuda-12.4`, `cuda-13.5`, `rocm`, `sycl`, and `openvino` backends from `ggml-org/llama.cpp` releases with installed `b*` build version badges.
   - **Remote Providers:** OpenAI-compatible routing for `openrouter`, `agnes`, and `gemini` (Google AI Studio) with live `/v1/models` browsing and per-model parameter intelligence.
   - **LLM Sampling & Thinking Controls:** Tune `temperature`, `top_k`, `top_p`, `max_tokens`, and local reasoning (**Think** toggle + **Budget** slider) directly in **Settings → LLM & Models** (local tool-calling turns cap temperature at `<= 0.3`).
4. **Two-Section MCP Tools Manager (`Settings → MCP Tools Manager`):**
   - **Section A — Built-in Tools (`gremlin_tools`):** Toggle `mcp.enabled`, `allow_web`, and individual built-in tools (`dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus web-gated `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast`).
   - **Section B — User MCP Servers:** Configure built-in (`mcp_servers.default.json`) and third-party (`.word-gremlin/mcp_servers.user.json`) stdio MCP servers, inspect discovered `tools/list` schemas asynchronously, and toggle servers or individual tools on/off (see [docs/CONFIGURATION.md](docs/CONFIGURATION.md#3-mcp_serversdefaultjson--word-gremlinmcp_serversuserjson-schema) for the third-party template and compatibility contract).
   - Enabled tools are injected dynamically into the active skin's system prompt under `## Tool Calling Protocol` with native `tool_calls` and `<tool_call>` XML fallback routing, backed by persistent `McpSessionPool` stdio sessions.
5. **Unified Bench Sidebar & Soli-Bench (`Bench` Tab):**
   - Six built-in evaluation suites (`TTS Suite`, `Q8 vs Q4`, `LLM Bench`, `E2E`, `Ranker`, and **Soli-Bench** — deterministic Klondike Turn-1 local LLM qualification with live neon table canvas, anti-loop/deadlock detection, and trace replay).
6. **Offline Neural TTS (Kyutai Pocket TTS v4.0 GGUF + Expressive Prosody & Studio Audio FX):**
   - In-process CPU synthesis using GGUF-only (`Q8_0` / `Q4_0`) checkpoints for both `18m-refl` (`LT`) and expressive `100m-v2` (`HQ`) voice packs, fetched on demand on startup/selection into `.word-gremlin/pocket_tts/` with pipelined sentence streaming over Tauri `Channel` into a gapless Web Audio `AudioContext` queue.
   - Includes **Auto-speak**, universal 10-slot studio mastering presets (`SPEC-DSP-ORCH-001`), skin-only character FX (`Proto-VOX #3` on `cybernetic.wgs`), and runtime voice controls (**Speed** `0.5×–2.0×`, **Temperature**, **Decode Steps**, **Noise Clamp**, **EOS Threshold**).
7. **Theme-Synced Overlay, `.wgs` v1 Skins, Weather Pill & Live HSV Hue Cycling:**
   - Skins are distributed as single-file, memory-mapped `.wgs` v1 archives (`assets/skins/*.wgs`) served over the `wgs://` custom protocol with strict header, alignment, and CRC-32 validation.
   - Optional **MET Norway** weather pill displays monochrome SVG icons, an attached top-expanding 3-day forecast hood, and automatic startup + 15-minute background refresh.
   - All UI panels and controls bind to `--gremlin-*` theme CSS variables, with optional **HSV Hue Cycle** (`cycle_seconds: 60`, 30 Hz sub-degree stepping with perceptual yellow-band pacing) and customizable in **Settings → Theme & Colors**.

## Proofread Benchmarks (CoNLL-2014)

Zero-shot evaluation on the official **CoNLL-2014** test set (`official-2014.combined.m2`, `1,312` L2 essays, scored with NUS `m2scorer`, CPU-only `onnxruntime.dll` `1.32.0`, `0 MiB` GPU VRAM, `0 B` idle RAM). `ettin-gec-int8` is a `96.39 MB` Selective-INT8 `Ettin-68M` GECToR model trained strictly on Track A commercial corpora (`C4_200M` + `FineWeb-EDU`, never trained on NUCLE/W&I/FCE) and calibrated for high-precision desktop prose rather than aggressive essay rewrites:

| Engine | Precision | Recall | `F0.5` | Edits / Lines | P50 Latency | P95 Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| Control: [`past/spellcheck`](https://github.com/past/spellcheck) *(Norvig Bayes, 29k vocab)* | `0.2053` | `0.0523` | `0.1295` | `573` / `414` | `0.01 ms` | `35.85 ms` |
| Word Gremlin Pass 1 *(`lexicon.fst` + `harper-core`, zero ONNX)* | `0.4233` | `0.0845` | `0.2348` | `415` / `313` | `5.08 ms` | `19.21 ms` |
| `ettin-gec-int8` `v1.0.0` Only *(1-pass `wg-gec-worker.exe`, CPU)* | **`0.6875`** | `0.2167` | `0.4792` | `680` / `539` | `11.58 ms` | `21.23 ms` |
| **Word Gremlin Combined `v1.0.0`** *(Pass 1 + Ettin Arbitration)* | `0.6404` | **`0.2390`** | **`0.4793`** | `849` / `618` | `~16.7 ms` | `~40.4 ms` |

## Privacy & Data Handling

Word Gremlin collects **zero data**—there is no telemetry, no analytics, and no crash or usage reporting:

* **All Data Remains on Your Host:** Clipboard checks, your custom dictionary (`user_dictionary`), notes, configuration files, local `llama.cpp` models, and Pocket TTS audio synthesis stay strictly on your machine.
* **Remote Traffic Only When Explicitly Configured:** With deterministic spellcheck, offline grammar (`harper-core`), Pocket TTS, and a local `llama-server`, Word Gremlin operates entirely offline. Data leaves your host only when you explicitly choose a **remote LLM API** (`openrouter`, `agnes`, or `gemini`) for chat/agent support, enable optional web MCP lookups (`allow_web`), configure a **Weather** location (MET Norway + OpenStreetMap Nominatim), stream Pandora radio, or download a model/backend.
* **Passwords Are Protected & Never Logged:** Radio credentials are never written to plaintext config files or logs; they are stored locally in a salted, machine-bound, SHA-256 encrypted and MAC-authenticated `player.hash` file and masked in UI responses. Release packaging (`package_release.py`) also strips API keys automatically.

## Prerequisites & First-Time Setup

Ensure **Rust 1.92+** (Edition 2024: `cargo`, `rustc`), **Node.js 24 LTS** (`npm`), and **Python 3.14+** are installed and on `PATH`.

1. **Install frontend dependencies:**
   ```powershell
   npm install
   ```
2. **Build the local SQLite dictionary (`dict.db`, `dict.db.zst`) and FST indexes (`lexicon.fst`, `phonetic.fst`):**
   ```powershell
   python scripts/app_scripts/build_dict_db.py --out-dir assets
   ```
3. **Build the Rust workspace** (including `gremlin-mcp-tools`):
   ```powershell
   cargo build --workspace
   ```
4. **Configure Local LLM or Remote Provider (In-App):**
   Open **Settings → LLM & Models** to install a `llama.cpp` backend and download a GGUF model, or select **OpenRouter / Agnes AI / Google Gemini** and enter your API key (see [docs/CONFIGURATION.md](docs/CONFIGURATION.md#6-remote-provider-api-keys-supported-models--tuning) for key setup).

## Running & Packaging

### Development Mode (Live Reload)
```powershell
npm run tauri dev
```

### Portable Release Package (Local)
Build optimized release binaries (`word-gremlin.exe`, `wg-gec-worker.exe`, `gremlin-mcp-tools.exe`, and `gremlin-radio-mcp.exe`) and assemble a clean portable bundle (including `.wgs` skin archives and `dict.db.zst`) in `release/WordGremlin-Portable/`:
```powershell
python scripts/app_scripts/package_release.py
```
Pass `--zip` to also generate `release/WordGremlin-v<version>-Portable.zip` and its matching `.sha256` checksum sidecar (`release/WordGremlin-v<version>-Portable.zip.sha256`), or `--include-model` to bundle the configured `.gguf` model. Release packaging automatically resets window coordinates, strips API keys, and enables `clipboard_watch` and `mcp.enabled` (with `hue_cycle`, `allow_web`, `tts.enabled`, and `auto_speak` defaulting to `false`).

### Hosting Static Assets (`assets-v1`) & Automated Windows Releases
Large binary assets are gitignored and hosted outside Git history on the dedicated **`assets-v1`** GitHub Release as chunked archives (`lexical.zip`, `pocket_tts_bundle.zip`, `skins.zip`, optional `ranker_models.zip`, and `assets.sha256`). The [Windows Portable Release workflow](.github/workflows/release.yml) downloads and SHA-256-verifies these bundles, builds the app, and publishes a lightweight portable `.zip` without bundled model checkpoints—the app fetches only the selected Pocket TTS GGUF (`q8_0` or `q4_0`) on startup/selection.

#### Fetched Asset Source URLs (For Independent Verification & Scanning)
Every binary or model checkpoint that Word Gremlin can download at runtime comes from one of these canonical sources:

| Asset | When Fetched | Source URL |
| :--- | :--- | :--- |
| Static bundles (`lexical.zip`, `pocket_tts_bundle.zip`, `skins.zip`, `ranker_models.zip`), `assets.sha256` & Pocket TTS GGUFs | Release build / TTS / Smart Ranking | [GitHub Release `assets-v1`](../../releases/tag/assets-v1) (`Humiditron/word-gremlin`) |
| Pocket TTS upstream weights (`CC BY 4.0`) | Upstream reference | <https://huggingface.co/kyutai/pocket-tts> |
| Ettin-68M GEC (`ettin-gec-int8`) upstream backbone (`MIT`) | Upstream reference | <https://huggingface.co/jhu-clsp/ettin-encoder-68m> |
| Microsoft ONNX Runtime (`onnxruntime.dll`, Win x64 CPU) | Opt-in Smart Ranking | <https://github.com/microsoft/onnxruntime> (GitHub Releases) |
| `llama.cpp` (`llama-server`, Win x64 Vulkan / CPU) | Settings → LLM & Models | <https://github.com/ggml-org/llama.cpp/releases> |
| `Qwen3.5-4B-Q3_K_M.gguf` | Settings → LLM & Models | <https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/main/Qwen3.5-4B-Q3_K_M.gguf> |
| `gemma-4-E2B-it-Q4_K_M.gguf` | Settings → LLM & Models | <https://huggingface.co/unsloth/gemma-4-E2B-it-GGUF/resolve/main/gemma-4-E2B-it-Q4_K_M.gguf> |
| `Phi-4-mini-instruct-Q4_K_M.gguf` | Settings → LLM & Models | <https://huggingface.co/unsloth/Phi-4-mini-instruct-GGUF/resolve/main/Phi-4-mini-instruct-Q4_K_M.gguf> |
| `Spark-X2.6-4B-Q4_K_M.gguf` | Settings → LLM & Models | <https://huggingface.co/XHToken/Spark-X2.6-4B-GGUF/resolve/main/Spark-X2.6-4B-Q4_K_M.gguf> |
| `Qwen3.5-2B-Q4_K_M.gguf` | Settings → LLM & Models | <https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/main/Qwen3.5-2B-Q4_K_M.gguf> |
| `LFM3-1.7B-QAD-Q4_0.gguf` | Settings → LLM & Models | <https://huggingface.co/LiquidAI/LFM3-1.7B-GGUF/resolve/main/LFM3-1.7B-QAD-Q4_0.gguf> |
| `Qwen3.5-0.8B-Q6_K.gguf` | Settings → LLM & Models | <https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/main/Qwen3.5-0.8B-Q6_K.gguf> |

For the canonical from-scratch asset rebuild, turnkey `assets-v1` sync, and automated release workflow (`cut_release.ps1` / `upload_ci_assets.ps1 -Pack -IfChanged`), see [CONTRIBUTING.md](CONTRIBUTING.md#from-scratch-asset-build--release-workflow). You can also trigger **Actions → Release (Windows Portable) → Run workflow** for a manual dry-run.

## Using Word Gremlin

Copy any text (`Ctrl+C`) for instant offline spell/grammar checks in the Diff Bubble, press **`Ctrl+Shift+Space`** (or double-click the mascot) to open the Chat Drawer, press **`Ctrl+Shift+P`** to open Proofread Studio, and click **⚙** for Settings. For the full hotkey list, system tray menu, and troubleshooting, see [docs/REMEDIAL.md](docs/REMEDIAL.md#41-everyday-app-controls--system-tray) (or the illustrated [REMEDIAL.html](docs/REMEDIAL.html)). *(Note: because `llama-server` lazy-loads on demand, the first local reply warms up the model; subsequent replies in the same session are much faster.)*

## Documentation Map

Each document owns a single concern to avoid redundant copies:

* **Onboarding & Troubleshooting (`REM-SPEC-001`):** [docs/REMEDIAL.md](docs/REMEDIAL.md) · [docs/REMEDIAL.html](docs/REMEDIAL.html) (plain-English Windows setup, controls, defaults, and troubleshooting)
* **Architecture & Repo Layout:** [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) · [docs/decisions/](docs/decisions/) (ADRs) · [docs/ISSUE_PATTERNS.md](docs/ISSUE_PATTERNS.md)
* **Configuration & Defaults:** [`config.default.json`](config.default.json) · [`mcp_servers.default.json`](mcp_servers.default.json) · [`models.default.json`](models.default.json) · [docs/CONFIGURATION.md](docs/CONFIGURATION.md)
* **Skin Pipeline & Specs:** [docs/HOW_TO_FILET_MIGNON.md](docs/HOW_TO_FILET_MIGNON.md) · [scripts/skin_tools/README.md](scripts/skin_tools/README.md) · [docs/WGS_SKIN_BIN_FORMAL_SPEC.md](docs/WGS_SKIN_BIN_FORMAL_SPEC.md) · [docs/specs/SPEC-REPO-001.md](docs/specs/SPEC-REPO-001.md) · [docs/specs/SPEC-WG-BENCH-001.md](docs/specs/SPEC-WG-BENCH-001.md) · [docs/specs/SPEC-WG-CALIB-001.md](docs/specs/SPEC-WG-CALIB-001.md) · [docs/specs/SPEC-WG-PROOF-001.md](docs/specs/SPEC-WG-PROOF-001.md) · [docs/specs/SPEC-WG-SOL-001](docs/specs/SPEC-WG-SOL-001) · [docs/specs/SPEC-WG-GEC-001.md](docs/specs/SPEC-WG-GEC-001.md) · [docs/specs/SPEC-WG-GEC-DATA-001.md](docs/specs/SPEC-WG-GEC-DATA-001.md) · [docs/specs/SPEC-WG-GEC-IMPL-001.md](docs/specs/SPEC-WG-GEC-IMPL-001.md) · [docs/specs/SPEC-WG-LINUX-001.md](docs/specs/SPEC-WG-LINUX-001.md) · [docs/specs/SPEC-WORK-001.md](docs/specs/SPEC-WORK-001.md)
* **Verification Gates & Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md#required-local-gates) · [AGENTS.md](AGENTS.md)
* **Release History:** [RELEASE_NOTES.md](RELEASE_NOTES.md) · [CHANGELOG.md](CHANGELOG.md)

## Acknowledgments & Attribution

Word Gremlin stands on the shoulders of an extraordinary open-source ecosystem—thank you to every maintainer and contributor behind these projects:

* **Desktop Shell & Frontend:** [Tauri v2](https://github.com/tauri-apps/tauri) (`MIT OR Apache-2.0`), [Vite 8 / Rolldown](https://github.com/vitejs/vite) (`MIT`), [TypeScript](https://github.com/microsoft/TypeScript) (`Apache-2.0`), [Font Awesome Free 7.x](https://fontawesome.com) (`CC BY 4.0` icons / `MIT` code), [`markdown-it-ts`](https://github.com/Simon-He95/markdown-it-ts) (`MIT`), and [Biome](https://github.com/biomejs/biome) / [Oxlint](https://github.com/oxc-project/oxc) / [ESLint](https://github.com/eslint/eslint) (`MIT / Apache-2.0`).
* **Dictionary, Spellcheck & Offline Grammar:** [Kaikki.org](https://kaikki.org/) English Wiktionary JSONL via [`tatuylonen/wiktextract`](https://github.com/tatuylonen/wiktextract) (**CC BY-SA 4.0**, separate from MIT source code), [Harper (`harper-core`)](https://github.com/automattic/harper) (**Apache-2.0**), [BurntSushi `fst`](https://github.com/BurntSushi/fst) (**Unlicense/MIT**), and [`rusqlite`](https://github.com/rusqlite/rusqlite) / [SQLite](https://www.sqlite.org/) (**MIT** / Public Domain).
* **Opt-In Neural GEC & Tokenization:** [Ettin-68M (`jhu-clsp/ettin-encoder-68m`)](https://huggingface.co/jhu-clsp/ettin-encoder-68m) (**MIT**), [pyke `ort`](https://github.com/pykeio/ort) (**MIT OR Apache-2.0**), [Microsoft ONNX Runtime](https://github.com/microsoft/onnxruntime) (**MIT**), Hugging Face [`tokenizers`](https://github.com/huggingface/tokenizers), [`hf-hub`](https://github.com/huggingface/hf-hub), and [`safetensors`](https://github.com/huggingface/safetensors) (**Apache-2.0**).
* **Offline Neural TTS & Audio:** [Kyutai Pocket TTS](https://github.com/kyutai-labs/pocket-tts) (`english_18m_refl_2026-10` and `100m-v2`, **CC BY 4.0** weights / **MIT** inference) via [`Humiditron/xn-ptts`](https://github.com/Humiditron/xn-ptts) (fork of [`gradium-ai/xn-ptts`](https://github.com/gradium-ai/xn-ptts), **MIT OR Apache-2.0**) & [`LaurentMazare/xn`](https://github.com/LaurentMazare/xn) (**MIT OR Apache-2.0**), [Google SentencePiece](https://github.com/google/sentencepiece) (**Apache-2.0**), and [Symphonia](https://github.com/pdeljanov/Symphonia) (**MPL-2.0**).
* **Core Rust Infrastructure:** [Tokio](https://github.com/tokio-rs/tokio) & [`tracing`](https://github.com/tokio-rs/tracing) (**MIT**), [Serde](https://github.com/serde-rs/serde) (**MIT OR Apache-2.0**), [Reqwest](https://github.com/seanmonstar/reqwest) & [Rustls](https://github.com/rustls/rustls) (**MIT OR Apache-2.0**), [Rayon](https://github.com/rayon-rs/rayon) (**MIT OR Apache-2.0**), [`arboard`](https://github.com/1Password/arboard) (**MIT OR Apache-2.0**), [`notify`](https://github.com/notify-rs/notify) (**CC0-1.0**), [`memmap2`](https://github.com/RazrFalcon/memmap2-rs) (**MIT OR Apache-2.0**), [`zstd-rs`](https://github.com/gyscos/zstd-rs) (**BSD-3-Clause / MIT**), [`zip`](https://github.com/zip-rs/zip) (**MIT**), [Microsoft `mimalloc`](https://github.com/microsoft/mimalloc) (**MIT**), and [`thiserror`](https://github.com/dtolnay/thiserror) / [`anyhow`](https://github.com/dtolnay/anyhow) (**MIT OR Apache-2.0**).
* **Local LLM Runtime (Optional):** [`llama.cpp`](https://github.com/ggml-org/llama.cpp) (**MIT**).
* **Pandora Radio Protocol (`crates/gremlin-radio-mcp`):** Pure-Rust port of the `libpiano` Pandora JSON API and Blowfish-ECB C implementation from [`pianobar`](https://codeberg.org/purplesym/pianobar) (**MIT**).
* **Weather & Geocoding (Optional):** [MET Norway (`api.met.no`)](https://api.met.no/) global weather forecasts (**CC BY 4.0**) and [OpenStreetMap Nominatim](https://nominatim.openstreetmap.org/) ZIP/city geocoding (**ODbL**).
* **AI, Skin Art & Build Tooling:** Thank you to **Google & Google DeepMind** (Gemini & Antigravity), **Agnes AI** (`Agnes 2.5 Flash`), [`ffmpeg`](https://ffmpeg.org/), [Pillow](https://github.com/python-pillow/Pillow), [NumPy](https://github.com/numpy/numpy), [OpenCV](https://github.com/opencv/opencv), [scikit-image](https://github.com/scikit-image/scikit-image), [Pydantic](https://github.com/pydantic/pydantic), and [Ruff](https://github.com/astral-sh/ruff).
* **Full License & Dependency Notices:** See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for local setup, required verification gates, architectural guardrails, and our code review rubric. Significant design trade-offs are recorded in [`docs/decisions/`](docs/decisions/).

## License

MIT License — see [`LICENSE`](LICENSE) for full text. Third-party data and dependency licenses are listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
