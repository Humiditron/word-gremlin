# AGENTS.md — Word Gremlin Project Contract

This file defines Word Gremlin-specific architecture, artifact gates, and asset guardrails.

## 1. Objective
Maintain **Word Gremlin** (`docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, `docs/SKIN_PIPELINE.md`, `docs/WGS_SKIN_BIN_FORMAL_SPEC.md`, `docs/FOR_DUMMIES.md`), a Tauri v2 + Rust desktop spellcheck co-pilot with hot-reloadable `.wgs` pixel-art skins, a lazy `llama.cpp` sidecar, offline Pocket TTS, a two-section stdio MCP Tools Manager (`crates/gremlin-mcp-tools` + user-configured MCP servers), and opt-in pure-Rust Pandora radio (`crates/gremlin-radio-mcp`).

## 2. Required Runtime Artifacts & Asset Gates
- **Missing/Malformed Artifact Gate:** If `config.default.json`, `llama-server`, `gremlin-mcp-tools`, a `.gguf` model, `dict.db` (`dict.db.zst` in portable builds), `lexicon.fst`, any `.wgs` skin archive, or an MCP tool call is missing, malformed, or fails, raise an explicit `ALERT` / `Err(...)` naming the failure and path, and halt that operation.

### 2.1 Asset Generation Guardrails
- **Zero Retry Loops:** Never run autonomous regenerate loops around image/video generation. On any error or defect, stop after one attempt, report it, and wait.
- **Confirmation Gates:** Confirm model, prompt, and target output paths before generating or replacing skin assets.

## 3. Hard Constraints
- Zero telemetry. All configuration lives in `config.default.json` and `mcp_servers.default.json`.
- Online lookups (`web_dict_lookup`, `wiki_lookup`) are strictly gated behind `mcp.allow_web` / `--allow-web` and must fail loudly when disabled.
- Passive clipboard checks and single-word lookups must remain deterministic (memory-mapped `fst` `lexicon.fst` + persistent SQLite `dict.db` + `harper-core`) with zero LLM or MCP calls.
- Upstream dictionary assets (`dict.db` >= 50,000 entries, `lexicon.fst` >= 80,000 keys) are built via `scripts/app_scripts/build_dict_db.py`.
- Keep `src/` in Vanilla TypeScript + HTML5 Canvas + CSS (no React/Vue/Angular), styled strictly via `--gremlin-*` theme variables.
- Do not hardcode MCP tool lists inside `.wgs` skin `manifest.json` `persona.system_prompt`; active tools are injected dynamically by `src-tauri/src/sidecar/chat.rs`.

## 4. Modular Architecture Map
1. **Core Lexical (`src-tauri/src/lexical.rs`):** Tier 1 (memory-mapped `fst` `lexicon.fst` + persistent SQLite `dict.db`) and Tier 2 (`harper-core` with deduplicated spans).
2. **MCP Stdio Server (`crates/gremlin-mcp-tools/src/main.rs`):** `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus `--allow-web`-gated `web_dict_lookup` and `wiki_lookup`.
3. **Overlay, Logging & Settings (`src-tauri/src/{skins.rs,wgs.rs,clipboard.rs,logging.rs,main.rs}`, `src-tauri/src/commands/*`, `src/{animator.ts,bubble.ts,chat.ts,main.ts}`, `src/settings/*`):** Transparent virtual-screen overlay, hit-testing, daily rotating `tracing` logs, hot-reloadable `.wgs` v1 skins via `wgs://`, and modular Settings drawer.
4. **Sidecar (`src-tauri/src/sidecar/{mod.rs,process.rs,installer.rs,mcp.rs,chat.rs}`):** Lazy `llama-server` lifecycle, cross-platform `llama.cpp` installer, persistent `McpSessionPool` stdio manager, and 5-turn tool-calling chat loop with LLM sampling controls.
5. **Offline TTS (`src-tauri/src/{tts.rs,pocket_tts/*}`):** In-process Kyutai Pocket TTS v4.0 (`18M`, `q8_0`) with runtime speed/temperature/steps/noise/EOS controls.
6. **Scripts (`scripts/`):** `scripts/app_scripts/` (`build_dict_db.py`, `bump_version.py`, `gremlin.py`, `package_release.py`) and `scripts/skin_tools/`.
7. **Radio MCP & Protocol (`crates/gremlin-protocol/src/{lib.rs,radio.rs,creds.rs}`, `crates/gremlin-radio-mcp/src/{main.rs,pandora.rs,blowfish.rs}`, `src-tauri/src/{commands/radio.rs,badges.rs}`, `src/settings/radio_section.ts`):** Opt-in pure-Rust `libpiano` Pandora client, typed daemon IPC, encrypted `player.hash` store, and `notify`-backed badge/radio watcher.
