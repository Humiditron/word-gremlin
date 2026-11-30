# AGENTS.md - Word Gremlin Autonomous Build Contract

## 1. Objective
Build **Word Gremlin** (`docs/SPEC-DESK-SPELL-003.md` and `docs/SPEC-SKIN-PIXEL-AI-004.md`), a CPU-only (4-8 GB RAM) Tauri v2 + Rust desktop spellcheck co-pilot with hot-reloadable pixel-art skins, a lazy `llama.cpp` sidecar, and a Rust `rmcp` stdio MCP server.

## 2. Hard Constraints
- Zero cloud APIs or telemetry.
- Passive clipboard checks and single-word lookups must remain deterministic (`symspell` + SQLite dictionary + `harper-core`) with zero LLM or MCP calls.
- No Node.js/`npx` or heavy Python MCP servers; use `crates/gremlin-mcp-tools`.
- No React/Vue/Angular; keep `src/` in TypeScript + HTML5 Canvas + CSS.
- Never use `unwrap()` on fallible runtime I/O in production Rust code; propagate errors explicitly.
- Never stub or fake test passes or health checks.

## 3. Execution Sequence
1. **Phase 1:** Scaffold Cargo workspace (`src-tauri` + `crates/gremlin-mcp-tools`), verify/run `scripts/generate_placeholder_sprites.py` and `scripts/build_dict_db.py`, implement `src-tauri/src/lexical.rs`, and pass `cargo test` unit tests for Tier 1/Tier 2.
2. **Phase 2:** Implement `crates/gremlin-mcp-tools/src/main.rs` (`dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`) and pass stdio JSON-RPC integration tests including path-traversal rejection.
3. **Phase 3:** Implement `src-tauri/src/skins.rs`, `clipboard.rs`, `main.rs`, and `src/{animator.ts,bubble.ts,main.ts}` with click-through hit-testing and diff bubble apply.
4. **Phase 4:** Implement `src-tauri/src/sidecar.rs` (`llama-server` health check, `--mcp-servers-config`, idle TTL reaper) and `src/chat.ts`.
