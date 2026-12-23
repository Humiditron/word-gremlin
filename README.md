# Word Gremlin

A local-first desktop spellcheck co-pilot and pixel-art mascot built with **Tauri v2**, **Rust**, **Vanilla TypeScript + HTML5 Canvas**, a lazy `llama.cpp` sidecar, and a modular stdio **MCP Tools Manager** (`gremlin-mcp-tools` + user-configured MCP servers).

## Quick Navigation

* [Architecture & Capabilities](#architecture--capabilities)
* [Privacy & Data Handling](#privacy--data-handling)
* [Prerequisites & First-Time Setup](#prerequisites--first-time-setup)
* [Running & Packaging](#running--packaging)
* [Using Word Gremlin](#using-word-gremlin)
* [Configuration & Docs](#configuration--docs)
* [Verification](#verification)

**External Resources & Project Docs:**
* [llama.cpp Prebuilt Releases (`llama-server` — CPU / Vulkan / CUDA / ROCm / SYCL / OpenVINO)](https://github.com/ggml-org/llama.cpp/releases)
* [Kyutai Pocket TTS Models (Hugging Face)](https://huggingface.co/kyutai/pocket-tts)
* [OpenRouter (Free / Remote LLM Provider)](https://openrouter.ai/)
* Docs: [REMEDIAL.md](docs/REMEDIAL.md) · [ARCHITECTURE.md](docs/ARCHITECTURE.md) · [CONFIGURATION.md](docs/CONFIGURATION.md) · [WGS_SKIN_BIN_FORMAL_SPEC.md](docs/WGS_SKIN_BIN_FORMAL_SPEC.md) · [SPEC-REPO-001.md](docs/specs/SPEC-REPO-001.md) · [SPEC-WORK-001.md](docs/specs/SPEC-WORK-001.md) · [ISSUE_PATTERNS.md](docs/ISSUE_PATTERNS.md) · [AGENTS.md](AGENTS.md)
* Skin Authoring & GIMP Plug-ins: [scripts/skin_tools/README.md](scripts/skin_tools/README.md)

## Architecture & Capabilities

Word Gremlin runs **local-first** with zero telemetry:

1. **Tier 1 — Instant Deterministic Lookup (`< 2 ms`, Zero AI):**
   - Memory-mapped `fst` Levenshtein index (`assets/lexicon.fst` in dev; `.word-gremlin/lexicon.fst` in portable releases) built from an English frequency corpus.
   - Persistent SQLite dictionary (`assets/dict.db` in dev; `.word-gremlin/dict.db` auto-inflated from `dict.db.zst` in portable releases) built from [Kaikki.org](https://kaikki.org/) English Wiktionary data (CC BY-SA 4.0) plus a `user_dictionary` table for custom words.
2. **Tier 2 — Offline Grammar & Multi-Word Linter (`< 10 ms`, Zero AI):**
   - `harper-core` offline English grammar and spelling engine, paired with a noise/code filter that ignores URLs, file paths, JSON, and source code snippets.
3. **Tier 3 — Lazy Local LLM or Remote Provider + Dynamic MCP Tool Calling:**
   - **Local Sidecar (`llama-server`):** Starts on demand (`127.0.0.1:8088`) and automatically unloads after `idle_unload_seconds` (default `300s`). Supports in-app installation of `vulkan`, `cpu`, `cuda-12.4`, `cuda-13.5`, `rocm`, `sycl`, and `openvino` backends from `ggml-org/llama.cpp` releases (Windows primary, with Linux/macOS asset matching).
   - **Remote Providers:** OpenAI-compatible routing for `openrouter`, `agnes`, and `gemini` (Google AI Studio) with live `/v1/models` browsing and per-model parameter intelligence.
   - **LLM Sampling & Thinking Controls:** Tune `temperature`, `top_k`, `top_p`, `max_tokens`, and local reasoning (**Think** toggle + **Budget** slider) directly in **Settings → LLM & Models**.
4. **Two-Section MCP Tools Manager (`Settings → MCP Tools Manager`):**
   - **Section A — Built-in Tools (`gremlin_tools`):** Toggle `mcp.enabled`, `allow_web`, and individual built-in tools (`dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus web-gated `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast`).
   - **Section B — User MCP Servers:** Select from configured servers in `mcp_servers.default.json`, inspect discovered `tools/list` schemas asynchronously, toggle servers or individual tools on/off, and add/remove custom stdio MCP servers.
   - Enabled tools are injected dynamically into the active skin's system prompt at chat time, backed by persistent `McpSessionPool` stdio sessions.
5. **Offline Neural TTS (Kyutai Pocket TTS v4.0 GGUF + Expressive Prosody & Studio Audio FX):**
   - In-process CPU synthesis using GGUF-only (`Q8_0` / `Q4_0`) checkpoints for both `18m-refl` (`LT`) and expressive `100m-v2` (`HQ`) voice packs, fetched on demand on startup/selection into `.word-gremlin/pocket_tts/` with pipelined sentence streaming over Tauri `Channel` into a gapless Web Audio `AudioContext` queue.
   - Includes **Auto-speak**, universal 10-slot studio mastering presets (`SPEC-DSP-ORCH-001`), skin-only character FX (`Proto-VOX #3` on `cybernetic.wgs`), and runtime voice controls (**Speed** `0.5×–2.0×`, **Temperature**, **Decode Steps**, **Noise Clamp**, **EOS Threshold**).
6. **Theme-Synced Overlay, `.wgs` v1 Skins, Weather Pill & Live HSV Hue Cycling:**
   - Skins are distributed as single-file, memory-mapped `.wgs` v1 archives (`assets/skins/*.wgs`) served over the `wgs://` custom protocol with strict header, alignment, and CRC-32 validation.
   - Optional **MET Norway** weather pill cycles inside the chat-header marquee with monochrome SVG icons, an attached top-expanding 3-day forecast hood, and automatic startup + 15-minute background refresh.
   - All UI panels and controls bind to `--gremlin-*` theme CSS variables, with optional **HSV Hue Cycle** (`cycle_seconds: 20`) and customizable in **Settings → Theme & Colors**.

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
2. **Build the local SQLite dictionary (`dict.db`) and FST lexicon index (`lexicon.fst`):**
   ```powershell
   python scripts/app_scripts/build_dict_db.py --out-dir assets
   ```
3. **Build the Rust workspace** (including `gremlin-mcp-tools`):
   ```powershell
   cargo build --workspace
   ```
4. **Configure Local LLM or Remote Provider (In-App):**
   Open **Settings → LLM & Models** to install a `llama.cpp` backend and download a GGUF model, or select **OpenRouter / Agnes AI / Google Gemini** and enter your API key (see [docs/CONFIGURATION.md](docs/CONFIGURATION.md#5-remote-provider-api-keys-supported-models--tuning) for key setup).

## Running & Packaging

### Development Mode (Live Reload)
```powershell
npm run tauri dev
```

### Portable Release Package (Local)
Build optimized release binaries (`word-gremlin.exe`, `gremlin-mcp-tools.exe`, and `gremlin-radio-mcp.exe`) and assemble a clean portable bundle (including `.wgs` skin archives and `dict.db.zst`) in `release/WordGremlin-Portable/`:
```powershell
python scripts/app_scripts/package_release.py
```
Pass `--zip` to also generate `release/WordGremlin-v<version>-Portable.zip` and its matching `.sha256` checksum sidecar (`release/WordGremlin-v<version>-Portable.zip.sha256`), or `--include-model` to bundle the configured `.gguf` model. Release packaging automatically resets window coordinates, strips API keys, and enables `clipboard_watch` and `mcp.enabled` (with `hue_cycle`, `allow_web`, `tts.enabled`, and `auto_speak` defaulting to `false`).

### Hosting Static Assets (`assets-v1`) & Automated Windows Releases
Large binary assets (`dict.db.zst`, `lexicon.fst`, `assets/pocket_tts/`, standalone Pocket TTS GGUF weights, and `assets/skins/*.wgs`) are gitignored and hosted outside Git history on the dedicated **`assets-v1`** GitHub Release. The [Windows Portable Release workflow](.github/workflows/release.yml) downloads the static bundle (`dict.db.zst`, `lexicon.fst`, `pocket_tts.zip` metadata/tokenizers/voice embeddings, and `skins.zip`), verifies their SHA-256 digests against `SHA256SUMS.txt`, builds the app, and publishes a lightweight portable `.zip` without bundled model checkpoints—the app downloads only the selected Pocket TTS GGUF (`q8_0` or `q4_0`) on startup/selection.

1. **Stage the `assets-v1` upload bundle locally** (auto-quantizes `model.q8.gguf` and `model.q4.gguf` from local `model.safetensors` with SHA-256 hash-skip, packs `pocket_tts.zip` without model checkpoints, copies the 4 standalone `pocket_tts-*.gguf` files, packs `skins.zip`, and writes `SHA256SUMS.txt` in `release/ci-assets/`):
   ```powershell
   python scripts/app_scripts/pack_ci_assets.py
   ```
2. **Create the `assets-v1` release (first time only):**
   ```powershell
   gh release create assets-v1 `
     "release/ci-assets/dict.db.zst" `
     "release/ci-assets/lexicon.fst" `
     "release/ci-assets/pocket_tts.zip" `
     "release/ci-assets/skins.zip" `
     "release/ci-assets/pocket_tts-english_18m_refl_2026-10-q8.gguf" `
     "release/ci-assets/pocket_tts-english_18m_refl_2026-10-q4.gguf" `
     "release/ci-assets/pocket_tts-english_2026-10-q8.gguf" `
     "release/ci-assets/pocket_tts-english_2026-10-q4.gguf" `
     "release/ci-assets/SHA256SUMS.txt" `
     --title "Static Assets (assets-v1)" `
     --notes "Pre-built dictionary, FST lexicon, Pocket TTS metadata/embeddings, standalone on-demand GGUF weights, and .wgs skins."
   ```
3. **Update one or more static assets later** (always re-run `pack_ci_assets.py` first so `SHA256SUMS.txt` stays in sync):
   ```powershell
   gh release upload assets-v1 `
     "release/ci-assets/dict.db.zst" `
     "release/ci-assets/lexicon.fst" `
     "release/ci-assets/pocket_tts.zip" `
     "release/ci-assets/skins.zip" `
     "release/ci-assets/pocket_tts-english_18m_refl_2026-10-q8.gguf" `
     "release/ci-assets/pocket_tts-english_18m_refl_2026-10-q4.gguf" `
     "release/ci-assets/pocket_tts-english_2026-10-q8.gguf" `
     "release/ci-assets/pocket_tts-english_2026-10-q4.gguf" `
     "release/ci-assets/SHA256SUMS.txt" `
     --clobber
   ```
4. **Publish a Windows Portable Release via CI:**
   - Bump version manifests (`python scripts/app_scripts/bump_version.py <version>`), commit, and push a version tag:
     ```powershell
     git tag v0.1.6
     git push origin v0.1.6
     ```
   - Or trigger **Actions → Release (Windows Portable) → Run workflow** for a manual dry-run that uploads the portable `.zip` as a workflow artifact without creating a GitHub Release.

## Using Word Gremlin

* **Passive Clipboard Check:** Copy any word or sentence (`Ctrl+C`). Word Gremlin inspects it in `< 15 ms` and opens the diff bubble when typos or grammar issues are found:
  * **Accept Fix (`Ctrl+Shift+A`)** — Writes corrected text to the clipboard (and auto-pastes if enabled).
  * **✨ Smart Fix** — Rewrites text using the active LLM provider.
  * **🔊 Speak / ⏹ Stop** — Speaks the definition or corrected text via Pocket TTS.
  * **+ Dict** — Adds the flagged word to `user_dictionary`.
* **Chat & Settings:** Press **`Ctrl+Shift+Space`** (or double-click / right-click the mascot, or use the **System Tray** icon) to toggle the Chat Drawer, and click **⚙** to open Settings.
  * *Note:* Because the local `llama-server` sidecar is lazy-loaded on demand (and unloaded when idle), **time to first reply is a little slow once first initialized** while the model loads and warms up; subsequent replies in the same session are much faster.
* **Unload / Quit:** Use **Unload LLM** in Chat/Settings/Tray to stop `llama-server` while keeping deterministic spellcheck active, or **Quit** to exit cleanly.

## Configuration & Docs

* [`config.default.json`](config.default.json) — Unified app, LLM, MCP, TTS, theme, and hotkey configuration.
* [`mcp_servers.default.json`](mcp_servers.default.json) — Built-in and user-installed stdio MCP server registry.
* [Remedial Handbook](docs/REMEDIAL.md) · [Configuration, Models & Tuning](docs/CONFIGURATION.md) · [Architecture Spec](docs/ARCHITECTURE.md) · [Repo Structure Spec](docs/specs/SPEC-REPO-001.md) · [Work Directory Spec](docs/specs/SPEC-WORK-001.md) · [`.wgs` Skin & Pipeline Spec](docs/WGS_SKIN_BIN_FORMAL_SPEC.md) · [Issue Patterns](docs/ISSUE_PATTERNS.md) · [Release Notes](RELEASE_NOTES.md) · [Changelog](CHANGELOG.md)

## Verification

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity
cargo test --workspace
npm test
npm run check:ipc
npm run lint
npm run build
ruff check scripts tests/python
ruff format --check scripts tests/python
ty check scripts tests/python
pytest tests/python
```

## Acknowledgments & Attribution

* **Dictionary & Lexicon Data:** Compiled from [Kaikki.org](https://kaikki.org/) English Wiktionary JSONL (`tatuylonen/wiktextract`), licensed under **CC BY-SA 4.0** (separate from the MIT-licensed source code).
* **Skin Art & Animation Pipeline:** Pixel-art skins (`assets/skins/*.wgs`) authored by Humiditron using **Google Gemini** (`gemini-nano-banana-2.1`, `gemini-omni-1.2-flash`), **Agnes AI** (`Agnes 2.5 Flash`), **GIMP 3**, `ffmpeg`, Pillow, and NumPy.
* **Google & Google DeepMind Developers:** Thank you to the engineers and researchers behind Gemini, Antigravity, and the developer tools used to build Word Gremlin.
* **Offline Neural TTS:** [Kyutai Pocket TTS](https://github.com/kyutai-labs/pocket-tts) (`english_18m_refl_2026-10` and `100m-v2`, **CC BY 4.0** weights / **MIT** inference) via [`Humiditron/xn-ptts`](https://github.com/Humiditron/xn-ptts) (fork of `gradium-ai/xn-ptts`) & [`LaurentMazare/xn`](https://github.com/LaurentMazare/xn).
* **Offline Grammar & Linting:** [Harper (`harper-core`)](https://github.com/automattic/harper) (**Apache-2.0**).
* **Local LLM Runtime (Optional):** [`llama.cpp`](https://github.com/ggml-org/llama.cpp) (**MIT**).
* **Pandora Radio Protocol (`crates/gremlin-radio-mcp`):** Pure-Rust port of the `libpiano` Pandora JSON API and Blowfish-ECB C implementation from [`pianobar`](https://codeberg.org/purplesym/pianobar) (**MIT**).
* **Weather & Geocoding (Optional):** [MET Norway (`api.met.no`)](https://api.met.no/) global weather forecasts (**CC BY 4.0**) and [OpenStreetMap Nominatim](https://nominatim.openstreetmap.org/) ZIP/city geocoding (**ODbL**).
* **Full License & Dependency Notices:** See [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**

## Contributing

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for local setup, required verification gates, architectural guardrails, and our code review rubric. Significant design trade-offs are recorded in [`docs/decisions/`](docs/decisions/).

## License

MIT License — see [`LICENSE`](LICENSE) for full text. Third-party data and dependency licenses are listed in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
