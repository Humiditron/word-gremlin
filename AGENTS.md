# AGENTS.md - Word Gremlin Autonomous Build Contract

## 1. Objective
Build **Word Gremlin** (`docs/ARCHITECTURE.md` and `docs/SKIN_PIPELINE.md`), a CPU-only (4-8 GB RAM) Tauri v2 + Rust desktop spellcheck co-pilot with hot-reloadable pixel-art skins, a lazy `llama.cpp` sidecar, and a Rust stdio MCP tool server (`crates/gremlin-mcp-tools`).

## 2. Standing Orders: Zero Fallbacks ("Sound Off and Wait for Instruction")
- **WE DO NOT FALL BACK. FALLBACK IS FAILURE.**
- Never implement silent fallbacks, default-config substitutions, directory-glob model guessing, `PATH` guessing, heuristic argument rewriting, raw-text JSON scraping, or silent cross-tool redirection (`"sometimes"`, `"what if"`, `"maybe"`).
- If any configuration file (`config.default.json`), binary (`llama-server.exe`, `gremlin-mcp-tools.exe`), model (`.gguf`), database (`dict.db`, `frequency_dictionary_en.txt`), skin asset, or MCP tool call is missing, malformed, or fails:
  1. **SOUND OFF immediately** (raise an explicit `ALERT` / `Err(...)` naming the exact failure and path),
  2. **HALT that operation**, and
  3. **WAIT for user instruction.**

### 2.1 Asset Generation & Subagent Guardrails (Anti-Loop & Double-Confirmation)
- **Treat asset generation with respect and care:** Every generative image or video API call consumes paid quota/credits and produces non-deterministic media; treat every call as an intentional, metered action—never a disposable background operation.
- **Zero autonomous generation or retry loops:**
  - Never run automatic retry loops, unattended backoff loops (e.g., on `429`/`503`/queue-full errors), or autonomous "regenerate until good" loops around image/video generation unless the user explicitly asks for a bounded retry window in that turn.
  - On any generation error, unexpected output, or quality defect, **STOP after a single attempt**, report the exact error or visual discrepancy, and wait for user instruction.
- **Mandatory double-confirmation before generating assets or spawning `skin-walker`:**
  - Before calling any generative media API/tool (image or video generation/editing) **or** invoking/spawning the `skin-walker` subagent, present the exact model(s), call count, estimated cost/credits, prompt(s), reference inputs, and target output path(s), and **explicitly double-confirm with the user** before executing.
  - Never chain from Master generation into action sheets, videos, or batch states without a separate explicit user confirmation on the generated Master image.

## 3. Hard Constraints
- Zero telemetry. All configuration lives in the single unified `config.default.json` (`profile`, `active_skin`, `mascot_position`, `state_fps`, `hotkey`, `clipboard_watch`, `llm`, `mcp`).
- Online lookups (`web_dict_lookup` via Free Dictionary API v2, `wiki_lookup` via MediaWiki Action API `formatversion=2`) are strictly gated behind `mcp.allow_web` / `--allow-web` and must fail loudly when disabled.
- Passive clipboard checks and single-word lookups must remain deterministic (`symspell` + SQLite `dict.db` + `harper-core`) with zero LLM or MCP calls.
- Upstream dictionary assets (`dict.db` >= 50,000 entries, `frequency_dictionary_en.txt` >= 80,000 words) must be compiled from known-good open-source corpora via `scripts/app_scripts/build_dict_db.py` (no toy fallbacks).
- No Node.js/`npx` or heavy Python MCP servers; use `crates/gremlin-mcp-tools` and any custom stdio MCP servers registered in `mcp_servers.default.json`.
- No React/Vue/Angular; keep `src/` in Vanilla TypeScript + HTML5 Canvas + CSS.
- Never use `unwrap()` on fallible runtime I/O in production Rust code; propagate errors explicitly.
- Never stub or fake test passes or health checks.

## 4. Architecture & Tooling Map
1. **Core Lexical (`src-tauri/src/lexical.rs`):** Tier 1 (`symspell` + SQLite `dict.db`) and Tier 2 (`harper-core` with deduplicated overlapping spans).
2. **MCP Stdio Server (`crates/gremlin-mcp-tools/src/main.rs`):** `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search` (with path-traversal rejection), plus `--allow-web`-gated `web_dict_lookup` and `wiki_lookup`.
3. **Overlay & Skins (`src-tauri/src/{skins.rs,clipboard.rs,main.rs}` & `src/{animator.ts,bubble.ts,chat.ts,main.ts}`):** Full virtual-screen transparent overlay, OS-level cursor hit-testing, hot-reloadable skins (`skins/*`), per-state `state_fps` sliders, persistent `mascot_position`, and flush window stacking.
4. **Sidecar (`src-tauri/src/sidecar.rs`):** Lazy `llama-server` lifecycle, `mcp_servers.runtime.json` discovery, strict MCP tool routing, and idle TTL reaper.
5. **Scripts (`scripts/`):** `scripts/app_scripts/` (`build_dict_db.py`, `fetch_models.py` 1–8 hardware wizard, `gremlin.py`, and `package_release.py` portable release builder) and `scripts/skin_tools/` (skin & voice authoring pipeline + GIMP 3 plug-ins).
