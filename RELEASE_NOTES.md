# Word Gremlin v0.0.7 Release Notes

**Word Gremlin v0.0.7** focuses on modularity, runtime control over MCP tools, LLMs, and Pocket TTS, and a sharper desktop icon.

## Highlights

- **Two-Section MCP Tools Manager:** Manage built-in `gremlin_tools` (including `allow_web` and per-tool toggles) in **Section A**, and inspect, toggle, add, or remove custom stdio MCP servers in **Section B**—with dynamic tool injection into the active skin's system prompt.
- **Granular LLM & Voice Controls:** Tune `temperature`, `top_k`, `top_p`, and `max_tokens` under **LLM & Models**, and adjust pitch-preserving playback `speed` (`0.5×–2.0×` via `librosa-rs`), `temperature`, `sampler_decode_steps`, `noise_clamp`, and `eos_threshold` under **Voice & TTS**—all persisted to `config.default.json`.
- **Faster Lookups & Non-Blocking MCP:** `lexical.rs` now reuses a persistent SQLite connection, and stdio MCP calls run off the async executor with JSON-RPC `id` matching and up to 5 tool-calling turns.
- **Clean Modular Codebase & Docs:** Backend sidecar and IPC commands are split into `src-tauri/src/sidecar/*` and `src-tauri/src/commands/*`, Settings UI is split into `src/settings/*` (with a `v0.0.7` header badge), and all public docs have been updated.
- **Refreshed App Icon & Safe Defaults:** Updated to the high-contrast Pen Nib + Red Squiggle icon, with `hue_cycle`, `mcp.allow_web`, and `tts.auto_speak` defaulting to `false`.

## Upgrade & Verification Notes

- Run `cargo test --workspace` and `npm run build` after pulling `v0.0.7`.
- Because `package.json`, `tauri.conf.json`, and `Cargo.toml` were bumped to `0.0.7`, run `cargo metadata --format-version 1` (or `cargo check --workspace`) locally to refresh `Cargo.lock`.
