# AGENTS.md - Word Gremlin Project Contract

> Universal engineering invariants (zero fallbacks/stubs, Two-Strike protocol, Rust/TypeScript/Python rules, and lexicon) live in global `GEMINI.md`. This file defines Word Gremlin-specific architecture, artifact gates, and asset guardrails.

## 1. Objective
Build **Word Gremlin** (`docs/ARCHITECTURE.md` and `docs/SKIN_PIPELINE.md`), a CPU-only (4-8 GB RAM) Tauri v2 + Rust desktop spellcheck co-pilot with hot-reloadable pixel-art skins, a lazy `llama.cpp` sidecar, and a Rust stdio MCP tool server (`crates/gremlin-mcp-tools`).

## 2. Required Runtime Artifacts & Asset Gates
- **Missing/Malformed Artifact Gate:** If `config.default.json`, `llama-server.exe`, `gremlin-mcp-tools.exe`, a `.gguf` model, `dict.db`, `frequency_dictionary_en.txt`, any skin asset, or an MCP tool call is missing, malformed, or fails, raise an explicit `ALERT` / `Err(...)` naming the failure and path, halt that operation, and wait for user instruction.

### 2.1 Asset Generation & Subagent Guardrails (Anti-Loop & Double-Confirmation)
- **Zero Retry / Regeneration Loops:** Never run automatic retry/backoff loops or autonomous "regenerate until good" loops around image/video generation unless the user explicitly requests a bounded retry window in that turn. On any error or visual defect, stop after one attempt, report it, and wait.
- **Mandatory Double-Confirmation:** Before any generative media API call or spawning `skin-walker`, present the exact model(s), call count, estimated cost/credits, prompt(s), reference inputs, and target output path(s), and double-confirm with the user.
- **Master Approval Gate:** Never chain from Master generation into action sheets, videos, or batch states without separate explicit user confirmation on the generated Master image.

## 3. Hard Constraints
- Zero telemetry. All configuration lives in `config.default.json` (`profile`, `active_skin`, `mascot_position`, `state_fps`, `hotkey`, `clipboard_watch`, `llm`, `mcp`).
- Online lookups (`web_dict_lookup` via Free Dictionary API v2, `wiki_lookup` via MediaWiki Action API `formatversion=2`) are strictly gated behind `mcp.allow_web` / `--allow-web` and must fail loudly when disabled.
- Passive clipboard checks and single-word lookups must remain deterministic (`symspell` + SQLite `dict.db` + `harper-core`) with zero LLM or MCP calls.
- Upstream dictionary assets (`dict.db` >= 50,000 entries, `frequency_dictionary_en.txt` >= 80,000 words) must be compiled from known-good open-source corpora via `scripts/app_scripts/build_dict_db.py`.
- No Node.js/`npx` or heavy Python MCP servers; use `crates/gremlin-mcp-tools` and stdio MCP servers registered in `mcp_servers.default.json`.
- No React/Vue/Angular; keep `src/` in Vanilla TypeScript + HTML5 Canvas + CSS.

## 4. Architecture & Tooling Map
1. **Core Lexical (`src-tauri/src/lexical.rs`):** Tier 1 (`symspell` + SQLite `dict.db`) and Tier 2 (`harper-core` with deduplicated overlapping spans).
2. **MCP Stdio Server (`crates/gremlin-mcp-tools/src/main.rs`):** `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search` (with path-traversal rejection), plus `--allow-web`-gated `web_dict_lookup` and `wiki_lookup`.
3. **Overlay & Skins (`src-tauri/src/{skins.rs,clipboard.rs,main.rs}` & `src/{animator.ts,bubble.ts,chat.ts,main.ts}`):** Full virtual-screen transparent overlay, OS-level cursor hit-testing, hot-reloadable skins (`skins/*`), per-state `state_fps` sliders, persistent `mascot_position`, and flush window stacking.
4. **Sidecar (`src-tauri/src/sidecar.rs`):** Lazy `llama-server` lifecycle, `mcp_servers.runtime.json` discovery, strict MCP tool routing, and idle TTL reaper.
5. **Scripts (`scripts/`):** `scripts/app_scripts/` (`build_dict_db.py`, `fetch_models.py` 1–8 hardware wizard, `gremlin.py`, and `package_release.py` portable release builder) and `scripts/skin_tools/` (skin & voice authoring pipeline + GIMP 3 plug-ins).
