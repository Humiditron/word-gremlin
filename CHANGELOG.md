# Changelog

All notable changes to **Word Gremlin** are documented in this file.

## [0.0.7] - 2026-12-10

### Added
- **Two-Section MCP Tools Manager (`Settings → MCP Tools Manager`):**
  - **Section A (Built-in Tools):** Toggle `mcp.enabled`, `allow_web`, and individual `gremlin_tools` (`dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, `web_dict_lookup`, `wiki_lookup`).
  - **Section B (User MCP Servers):** Dropdown selector for `mcp_servers.default.json` entries, live `tools/list` schema discovery, per-server and per-tool toggles, and an in-app form to add or remove custom stdio MCP servers.
- **LLM Sampling & Generation Controls (`Settings → LLM & Models`):** Persistent sliders for `temperature`, `top_k`, `top_p`, and `max_tokens` (with automatic reasoning-model temperature guard).
- **Pocket TTS Runtime Controls (`Settings → Voice & TTS`):** Persistent runtime sliders for pitch-preserving playback `speed` (`0.5×–2.0×` via `librosa-rs` phase-vocoder `time_stretch`), `temperature`, `sampler_decode_steps`, `noise_clamp`, and `eos_threshold`.
- **Settings Version Badge:** Displays the active application version (`v0.0.7`) in the Settings drawer header.
- **Cross-Platform `llama.cpp` Release Matching:** Added Linux and macOS release asset matchers alongside Windows in the backend installer.
- **New App Icon:** High-contrast Pen Nib + Red Spellcheck Squiggle icon (`src-tauri/icons/icon.png`, `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.ico`).

### Changed
- **Modular Architecture:**
  - Split `src-tauri/src/sidecar.rs` into `sidecar/{mod.rs,process.rs,installer.rs,mcp.rs,chat.rs}`.
  - Extracted Tauri IPC handlers from `src-tauri/src/main.rs` into `commands/{mod.rs,skin.rs,lexical.rs,llm.rs,mcp.rs,tts.rs}`.
  - Split `src/config_drawer.ts` into modular sections under `src/settings/`.
- **Performance & Tool Calling:**
  - Reuses a persistent `Mutex<Connection>` SQLite handle in `lexical.rs` instead of reopening `dict.db` per lookup.
  - Runs stdio MCP calls inside `tokio::task::spawn_blocking` with JSON-RPC `id` matching, removes the `prompt_wants_tools` keyword gate, and raises the multi-turn tool loop cap to 5 turns.
- **Dynamic Skin Prompts:** Removed hardcoded MCP tool lists from `skins/*/skin.json` `persona.system_prompt`; enabled tools are injected dynamically at chat time.
- **Theme & Deployment Defaults:** Aligned `src/styles.css` to `--gremlin-*` CSS variables and set `hue_cycle`, `mcp.allow_web`, and `tts.auto_speak` defaults to `false`.
- **Documentation:** Revamped `README.md`, `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, and `docs/SKIN_PIPELINE.md`.

## [0.0.6] - 2026-12-01

### Added
- Initial release with Tier 1 (`symspell` + SQLite `dict.db`) and Tier 2 (`harper-core`) deterministic spellcheck, lazy `llama.cpp` sidecar + remote providers, Kyutai Pocket TTS v4.0 (`18M`, `q8_0`), and 4 hot-reloadable pixel-art skins (`gremlin`, `sourCherry`, `kitty`, `cybernetic`).
