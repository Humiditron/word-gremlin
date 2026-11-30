# Word Gremlin (Bootstrap Seed)

Local, CPU-friendly desktop spellcheck co-pilot with pixel-art skins, a lazy `llama.cpp` sidecar, and a Rust `rmcp` MCP tool server.

## Included in This Bootstrap Archive
- `docs/SPEC-DESK-SPELL-003.md` — Master system & build specification.
- `docs/SPEC-SKIN-PIXEL-AI-004.md` — AI pixel-art / animated-emoji skin pipeline specification.
- `AGENTS.md` — Autonomous coding agent build contract.
- `scripts/generate_placeholder_sprites.py` — Generates valid horizontal pixel-art PNG sprite strips for all states in `skins/gremlin_default/sprites/`.
- `scripts/build_dict_db.py` — Builds a local SQLite dictionary (`dict.db`) and SymSpell frequency corpus (`frequency_dictionary_en.txt`) offline/deterministically.
- `skins/gremlin_default/` — Starter `skin.json`, `theme.css`, and placeholder pixel-art sprite sheets.
- Starter config & manifest templates (`config.default.json`, `mcp_servers.default.json`, `package.json`, `tsconfig.json`, `src-tauri/Cargo.toml`, `crates/gremlin-mcp-tools/Cargo.toml`).

## Quick Start
1. Generate or refresh starter pixel-art sprite strips:
   ```bash
   python3 scripts/generate_placeholder_sprites.py --out-dir skins/gremlin_default/sprites
   ```
2. Build the local dictionary SQLite DB and word frequency list:
   ```bash
   python3 scripts/build_dict_db.py --out-dir ~/.word-gremlin
   ```
3. Hand `AGENTS.md` and `docs/SPEC-DESK-SPELL-003.md` to your coding agent to implement the remaining source files and run `cargo test`.
