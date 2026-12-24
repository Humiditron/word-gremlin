# AGENTS.md — Word Gremlin Project Contract

This file defines Word Gremlin-specific architecture, artifact gates, and asset guardrails.

## 1. Objective
Maintain **Word Gremlin** (`docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, `docs/WGS_SKIN_BIN_FORMAL_SPEC.md`, `docs/specs/SPEC-REPO-001.md`, `docs/specs/SPEC-WORK-001.md`, `docs/REMEDIAL.md`, `docs/ISSUE_PATTERNS.md`), a Tauri v2 + Rust desktop spellcheck co-pilot with hot-reloadable `.wgs` pixel-art skins, a lazy `llama.cpp` sidecar, offline Pocket TTS, a two-section stdio MCP Tools Manager (`crates/gremlin-mcp-tools` + user-configured MCP servers), and opt-in pure-Rust Pandora radio (`crates/gremlin-radio-mcp`).

## 2. Required Runtime Artifacts & Asset Gates
- **Missing/Malformed Artifact Gate:** If `config.default.json`, `llama-server`, `gremlin-mcp-tools`, a `.gguf` model, `dict.db` (`dict.db.zst` in portable builds), `lexicon.fst`, any `.wgs` skin archive, or an MCP tool call is missing, malformed, or fails, raise an explicit `ALERT` / `Err(...)` naming the failure and path, and halt that operation.

### 2.1 Asset Generation Guardrails
- **Zero Retry Loops:** Never run autonomous regenerate loops around image/video generation. On any error or defect, stop after one attempt, report it, and wait.
- **Confirmation Gates:** Confirm model, prompt, and target output paths before generating or replacing skin assets.

## 3. Hard Constraints
- Zero telemetry. All configuration lives in `config.default.json` and `mcp_servers.default.json`.
- Online lookups (`web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, `get_forecast`) are strictly gated behind `mcp.allow_web` / `--allow-web` and must fail loudly when disabled.
- Passive clipboard checks and single-word lookups must remain deterministic (memory-mapped `fst` `lexicon.fst` + persistent SQLite `dict.db` + `harper-core`) with zero LLM or MCP calls.
- Upstream dictionary assets (`assets/dict.db` >= 50,000 entries, `assets/lexicon.fst` >= 80,000 keys) are built via `scripts/app_scripts/build_dict_db.py` (with portable releases staging `dict.db.zst` and `lexicon.fst` under `.word-gremlin/`).
- Keep `ui/` in Vanilla TypeScript + HTML5 Canvas + CSS (no React/Vue/Angular), styled strictly via `--gremlin-*` theme variables, with `withGlobalTauri: false` and explicit CSP enforced in `crates/gremlin-app/tauri.conf.json`.
- Do not hardcode MCP tool lists inside `.wgs` skin `manifest.json` `persona.system_prompt`; active tools are injected dynamically by `crates/gremlin-app/src/sidecar/chat.rs`.
- Run `npm run check:ipc` whenever adding, renaming, or removing Tauri IPC commands so frontend `invoke()` targets stay in lockstep with `generate_handler![]`.

## 4. Modular Architecture Map
1. **Core Lexical (`crates/gremlin-app/src/lexical.rs`):** Tier 1 (memory-mapped `fst` `lexicon.fst` + persistent SQLite `dict.db`) and Tier 2 (`harper-core` with deduplicated spans).
2. **MCP Stdio Server (`crates/gremlin-mcp-tools/src/{main.rs,weather.rs}`):** `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus `--allow-web`-gated `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast` (MET Norway + Nominatim).
3. **Overlay, Multi-Window Shell, Logging & Settings (`crates/gremlin-app/src/{skins.rs,wgs.rs,clipboard.rs,config.rs,logging.rs,job_object.rs,win32_ffi.rs,main.rs}`, `crates/gremlin-app/src/commands/{skin,lexical,llm,mcp,tts,radio,bench,weather,windows}.rs`, `ui/{main.ts,panels.ts,tool_window.ts,animator.ts,bubble.ts,chat.ts,icons.ts,lifecycle.ts,ipc_errors.ts,types.ts}`, `ui/windowing/*`, `ui/settings/*`):** Transparent mascot overlay, separate `panels.html` / `tool_window.html` hosts with magnetic `SnapSolver` & `PanelWidget` contract, `DisposableBag` lifecycle cleanup, Win32 Job Object sidecar binding, `5 MiB` size-capped rotating `tracing` logs, hot-reloadable `.wgs` v1 skins (`assets/skins/*.wgs`) via `wgs://`, cycling weather marquee pill, and modular Settings drawer.
4. **Sidecar (`crates/gremlin-app/src/sidecar/{mod.rs,process.rs,installer.rs,mcp.rs,chat.rs}`):** Lazy `llama-server` lifecycle, cross-platform `llama.cpp` installer with bounded HTTP + RAII `.part` cleanup, persistent `McpSessionPool` stdio manager, and 5-turn tool-calling chat loop with LLM sampling controls.
5. **Offline TTS & Expressive Audio FX (`crates/gremlin-app/src/{tts.rs,pocket_tts/*,expressive_tts/*}`):** In-process Kyutai Pocket TTS v4.0 using GGUF-only (`q8_0` / `q4_0`) checkpoints fetched on demand on startup/selection (`18m-refl` LT + `100m-v2` HQ expressive prosody), universal 10-slot `SPEC-DSP-ORCH-001` studio mastering, and 32-slot skin-only character FX (`Proto-VOX #3`).
6. **Assets & Scripts (`assets/`, `scripts/`):** Repo assets under `assets/` (tracked `assets/splash.png`; gitignored `skins/*.wgs`, `dict.db`, `lexicon.fst`, `pocket_tts/` hosted in GitHub Release `assets-v1`, plus local `.kaikki/`); `scripts/app_scripts/` (`build_dict_db.py`, `build_skins.py`, `bump_version.py`, `check_ipc_commands.mjs`, `ensure_dist.mjs`, `pack_ci_assets.py`, `upload_ci_assets.ps1`, `package_release.py`) and `scripts/skin_tools/`.
7. **Radio MCP & Protocol (`crates/gremlin-protocol/src/{lib.rs,radio.rs,creds.rs}`, `crates/gremlin-radio-mcp/src/{main.rs,pandora.rs,blowfish.rs}`, `crates/gremlin-app/src/{commands/radio.rs,badges.rs}`, `ui/settings/radio_section.ts`):** Opt-in pure-Rust `libpiano` Pandora client, typed daemon IPC, encrypted `player.hash` store, and `notify`-backed badge/radio watcher.

## 5. Verification Commands
All four workspace crates (`word-gremlin`, `gremlin-protocol`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) enforce strict thresholds in `clippy.toml` (`cognitive-complexity-threshold = 15`, `excessive-nesting-threshold = 4`, `too-many-arguments-threshold = 5`, `too-many-lines-threshold = 60`, `max-fn-params-bools = 1`, `check-private-items = false`) and `// SAFETY:` comments on every `unsafe` block.

```powershell
# Rust formatting, strict Clippy & tests (MSRV 1.92+)
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity
cargo test --workspace

# TypeScript / Vite 8 / Biome + Oxlint + ESLint / IPC parity (Node.js 24 LTS)
npm test
npm run check:ipc
npm run lint
npm run build

# Python 3.14+ linting, formatting, type-checking & unit tests
ruff check scripts tests/python
ruff format --check scripts tests/python
ty check scripts tests/python
pytest tests/python
```

For architectural layout and invariants, see [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).
