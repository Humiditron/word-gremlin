# Word Gremlin v0.1.0 Release Notes

**Word Gremlin v0.1.0** completes Phase 4 runtime optimization and observability: persistent MCP stdio sessions, structured rotating `tracing` logs, and an event-driven `notify` badge/radio watcher.

## Highlights

- **Persistent MCP Stdio Session Pool (`src-tauri/src/sidecar/mcp.rs`):** `SidecarSupervisor` now maintains a `McpSessionPool` keyed by `(command, args)` that runs the JSON-RPC `initialize` handshake once per server, reuses warm `stdin`/`stdout` pipes across multi-turn `tools/call` loops, transparently respawns crashed children once, closes sessions on config changes/exit, and reaps idle MCP servers on the `idle_unload_seconds` timer.
- **Structured Rotating Logging (`src-tauri/src/logging.rs`):** Added `tracing`, `tracing-subscriber`, and `tracing-appender` writing daily rotating logs to `.word-gremlin/logs/word-gremlin.log` with `RUST_LOG` filtering (`word_gremlin=info,warn` default), `tracing` spans around chat turns and tool calls, and structured replacements for ad-hoc `eprintln!` calls (while preserving `mcp_tool_calls.log` for the Settings UI).
- **Event-Driven Badge & Radio Watcher (`src-tauri/src/badges.rs`):** Replaced the 400 ms sleep loop with `notify::RecommendedWatcher` (`ReadDirectoryChangesW` on Windows) watching `.word-gremlin/` with a bounded 50 ms debounce and existing snapshot deduplication, eliminating idle wakeups while delivering near-instant radio/badge UI updates.
- **Tray Menu Settings & HUD Visibility Fix (`src-tauri/src/main.rs`, `src/main.ts`):** Right-clicking the tray icon to open **Open Settings & Speeds** or **Toggle Chat / HUD** now works reliably even when the Chat Drawer or mascot overlay is hidden.

## Upgrade & Verification Notes

- After extracting `v0.1.0`, run `cargo metadata --format-version 1` (or `cargo test --workspace`) on your local machine to resolve `notify = "7"` and refresh `Cargo.lock`.
- Verify on Windows/local dev: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `npm run build`.

---

## Contributors
- **Humiditron**
- **Gemini**
