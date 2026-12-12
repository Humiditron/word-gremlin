# Word Gremlin v0.0.9 Execution Plan, Audit & Refactoring Report

**Baseline:** `v0.0.8` (2026-12-11)  
**Target:** `v0.0.9`  
**Scope:** High-ROI architectural hardening, protocol deduplication, typed error boundaries, CI/MSRV gates, default skin alignment (`gremlin`), and targeted runtime improvements—explicitly filtering out low-return boilerplate from `RUST_ASSESSMENT.md`.

---

## 1. v0.0.8 Release Audit & Assessment Triage

### What v0.0.8 Delivered Cleanly
- **WebView Compositor & UI Stability:** Isolated `.config-scroll` and `.chat-log` into dedicated GPU compositor layers, throttled `hue_cycle` `:root` mutations (`>= 50 ms`), paused live hue updates during active scroll or when `Theme & Colors` is collapsed, and moved FPS slider persistence from `oninput` to `onchange`.
- **Async & IPC Hardening:** Moved blocking radio daemon commands (`radio_control`, `badge_click`, `relaunch_radio_daemon`, `stop_radio_daemon`) onto `tokio::task::spawn_blocking`, masked Pandora passwords over Tauri IPC (`has_password`), synced `mcp_servers.runtime.json` and sidecar lifecycle on config changes, and returned tool errors to the LLM in `src-tauri/src/sidecar/chat.rs`.
- **Code Hygiene:** Resolved all Clippy lints in `crates/gremlin-radio-mcp`, removed non-test `.unwrap()` calls in `pocket_tts`, added `rustfmt.toml` + `[workspace.lints]`, and verified 53/53 workspace tests and 24/24 frontend modules.

### Remaining v0.0.8 Gaps Confirmed
1. **Unbounded Daemon `TcpListener` Reads (`crates/gremlin-radio-mcp/src/main.rs`):** `send_to_daemon` sets a 15s `set_read_timeout`, but `run_daemon` accepts connections in `listener.incoming()` without setting a read timeout on the accepted `TcpStream`. A stalled or half-open connection blocks all subsequent radio commands.
2. **Duplicated Radio Protocol & Crypto:** `RadioPlayerState`, `StationEntry`, and the `WGPH1:` `player.hash` encryption/MAC logic are duplicated across `src-tauri/src/commands/radio.rs` and `crates/gremlin-radio-mcp/src/{main,creds}.rs`.
3. **Stringly-Typed IPC & Errors:** Radio TCP commands use raw string prefixes (`__PING__`, `QUIT`, `PLAY_STATION:...`), and internal modules pass `Result<T, String>` (forcing substring matching such as `err.contains("(1001)")` in `gremlin-radio-mcp`).
4. **Silent Error Drops (`let _ = ...`):** `DaemonEngine::save_state` ignores `write_json_atomic` failures, and `SidecarSupervisor::{update_config, set_allow_web}` ignore `materialize_mcp_if_enabled` errors.
5. **Missing CI & MSRV:** No `.github/workflows/` pipeline enforces `fmt`, `clippy`, `test`, or `npm run build`. `Cargo.toml` omits `rust-version = "1.81"`, even though `#[expect(clippy::too_many_arguments)]` requires Rust `1.81+`.
6. **Distribution Default Skin:** `config.default.json` currently sets `"active_skin": "sourCherry"` instead of `"gremlin"`.

### Triage of `RUST_ASSESSMENT.md` Recommendations

| Assessment Item | v0.0.9 Decision | Rationale |
| :--- | :--- | :--- |
| Shared `gremlin-protocol` crate | **Include** | Eliminates schema and crypto drift between `src-tauri` and `gremlin-radio-mcp`. |
| Typed `DaemonCommand` enum (JSON-lines) | **Include** | Replaces fragile string-prefix parsing on the radio TCP socket. |
| `set_read_timeout` on daemon `TcpStream` | **Include** | Closes a single-threaded daemon stall vector in `run_daemon`. |
| `thiserror` error enums in core modules | **Include (Targeted)** | Start with `gremlin-radio-mcp` and `sidecar/*`; keep `String` only at `#[tauri::command]` edges. |
| Request structs for Tauri commands | **Include** | Removes `#[expect(clippy::too_many_arguments)]` in `commands/{llm,tts}.rs` and `tts.rs`. |
| GitHub Actions CI + `rust-version = "1.81"` | **Include** | Automates `fmt`, `clippy`, `test`, and `npm run build` on every push/PR. |
| Surface/log ignored `Result`s | **Include** | Fixes silent state/MCP config failures in `DaemonEngine` and `SidecarSupervisor`. |
| Trim `tokio` `"full"` features | **Include** | Speeds up clean builds in `gremlin-mcp-tools` (and `src-tauri` where feasible). |
| Default skin `"gremlin"` in distribution | **Include** | Aligns `config.default.json` and docs with the signature mascot skin. |
| Persistent MCP stdio sessions | **Include (Stretch / Phase 4)** | Eliminates per-tool-call child process spawn and SQLite re-init overhead in `sidecar/mcp.rs`. |
| `tracing` structured logging | **Include (Stretch / Phase 4)** | Replaces `println!`/`eprintln!` and manual `tool_calls.log` appends. |
| Primitive newtypes (`Port(u16)`, `Hue(u16)`, etc.) | **Defer** | High boilerplate for internal config fields already bounded by `serde` and UI sliders. |
| Trait DI for `LexicalEngine`, `SkinManager`, `TtsSupervisor` | **Defer** | Excessive indirection; reserve traits for external I/O (LLM HTTP, Pandora HTTP, MCP stdio). |
| Replace `40 ms` `gremlin-hittest` cursor poll | **Defer** | Polling `GetCursorPos` is safer on Windows than a global `WH_MOUSE_LL` hook. |

---

## 2. v0.0.9 Execution Plan

### Phase 1: Distribution Defaults, Shared Protocol & Radio Daemon Hardening
**Goal:** Set `gremlin` as the distribution default skin and establish a single source of truth for radio state, `WGPH1:` credentials, and typed daemon IPC.

1. **Set `gremlin` as Distribution Default Skin:**
   - `config.default.json` (line 3): Change `"active_skin": "sourCherry"` to `"active_skin": "gremlin"`.
   - `docs/CONFIGURATION.md` (line 23) & `docs/SUPPORTED_MODELS.md` (line 78): Update documented default `active_skin` from `sourCherry` to `gremlin`.
2. **Create `crates/gremlin-protocol`:**
   - Add `"crates/gremlin-protocol"` to `[workspace].members` in root `Cargo.toml` and add `gremlin-protocol = { path = "../crates/gremlin-protocol" }` to `src-tauri/Cargo.toml` and `crates/gremlin-radio-mcp/Cargo.toml`.
   - Move `RadioPlayerState`, `StationEntry`, and `WGPH1:` credential helpers (`creds.rs`) into `crates/gremlin-protocol/src/{lib,radio,creds}.rs`.
   - Define `DaemonCommand` and `DaemonResponse` (`#[derive(Serialize, Deserialize)]`) for JSON-line IPC over `127.0.0.1:<port>`, replacing `"__PING__"`, `"__STOP__"`, `"QUIT"`, `"PLAY_STATION:..."`, `"VOL:..."`, etc.
3. **Harden `crates/gremlin-radio-mcp/src/main.rs`:**
   - Set `stream.set_read_timeout(Some(Duration::from_secs(5)))` on every accepted `TcpStream` in `run_daemon` before reading.
   - Replace `let _ = write_json_atomic(...)` in `DaemonEngine::save_state` with explicit error handling that records the failure in `last_error` / stderr.
   - Replace `err.contains("(1001)")` in `fetch_playlist_for` with a `PandoraError::AuthExpired` variant using `thiserror`.
4. **Update `src-tauri/src/commands/radio.rs`:**
   - Remove duplicated `RadioPlayerState`, `StationEntry`, and `WGPH1:` crypto functions; import them from `gremlin_protocol`.
   - Serialize `DaemonCommand` values instead of formatting raw command strings.

### Phase 2: Typed Error Boundaries & Tauri Command Structs
**Goal:** Eliminate `too_many_arguments` suppressions and silent `SidecarSupervisor` drops.

1. **Tauri Request Structs:**
   - `src-tauri/src/commands/llm.rs`: Introduce `SaveLlmSettingsRequest` (`#[derive(Deserialize)]`) for `save_llm_settings` and remove `#[expect(clippy::too_many_arguments)]`.
   - `src-tauri/src/commands/tts.rs`: Introduce `SaveTtsSettingsRequest` (`#[derive(Deserialize)]`) for `save_tts_settings` and remove `#[expect(clippy::too_many_arguments)]`.
   - `src-tauri/src/tts.rs`: Bundle voice/skin synthesis arguments into a `SpeakContext<'a>` struct for `TtsSupervisor::speak_stream`.
   - `src/main.ts`: Update the `invoke("save_llm_settings", { req: ... })` (line 566) and `invoke("save_tts_settings", { req: ... })` (line 621) payloads to match the new request structs.
2. **Surface Sidecar Errors (`src-tauri/src/sidecar/mod.rs`):**
   - Change `SidecarSupervisor::update_config` and `set_allow_web` (or log/return `Result<(), SidecarError>`) so `materialize_mcp_if_enabled` failures are surfaced to the caller instead of discarded with `let _ =`.
3. **Typed `SidecarError` (`src-tauri/src/sidecar/`):**
   - Add `thiserror` across `process.rs`, `installer.rs`, `mcp.rs`, and `chat.rs`, mapping to `String` only at `commands/llm.rs` and `commands/mcp.rs`.

### Phase 3: Tooling, CI/CD & Dependency Hygiene
**Goal:** Automated verification on every commit and faster clean builds.

1. **Declare MSRV:** Add `rust-version = "1.81"` under `[workspace.package]` (inherited by all workspace crates) in `Cargo.toml`.
2. **Add `.github/workflows/ci.yml`:**
   - Trigger on `push` and `pull_request`.
   - Jobs for Rust (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`) and Frontend (`npm ci && npm run build`).
   - Optional scheduled/manual `cargo audit` step.
3. **Trim `tokio` Features:**
   - In `crates/gremlin-mcp-tools/Cargo.toml`, replace `tokio = { version = "1", features = ["full"] }` with `features = ["rt-multi-thread", "macros", "io-std", "time", "process"]`.

### Phase 4: Runtime & Observability Enhancements (Optional for v0.0.9, or v0.1.0)
1. **Persistent MCP Sessions (`src-tauri/src/sidecar/mcp.rs`):**
   - Replace per-call `invoke_mcp_server_stdio` spawning with a `McpSessionPool` (`HashMap<String, ChildSession>`) held in `SidecarSupervisor` that keeps enabled MCP servers warm over stdio, performs JSON-RPC `initialize` once per session, and respawns cleanly if a child exits.
2. **Structured Logging (`tracing`):**
   - Replace `println!`/`eprintln!` and manual `tool_calls.log` appends in `sidecar/chat.rs`, `badges.rs`, and `clipboard.rs` with `tracing` + `tracing-subscriber` (console + rolling file in `.word-gremlin/logs/`).
3. **Event-Driven Watchers:**
   - Replace the `400 ms` poll in `src-tauri/src/badges.rs` with `notify` (watching `.word-gremlin/badges/` and `radio_state.json`).

---

## 3. Verification & Release Checklist (`v0.0.8` -> `v0.0.9`)

1. **Version Bump:** Run `python scripts/app_scripts/bump_version.py 0.0.9` (updates `Cargo.toml`, `package.json`, `tauri.conf.json`, `Cargo.lock`, and UI version strings).
2. **Formatting & Lints:**
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
3. **Automated Tests & Build:**
   - `cargo test --workspace` (verify existing 53 tests pass plus new unit tests for `gremlin-protocol` round-trips, `DaemonCommand` serialization, and `PandoraError::AuthExpired` handling).
   - `npm run build` (`tsc && vite build`).
4. **Manual Smoke Test (Windows):**
   - Launch with a clean `.word-gremlin/` config directory and verify `gremlin` loads as the active default skin.
   - Save LLM & TTS settings from the Settings drawer (verifying new request struct payloads).
   - Toggle Radio MCP on/off, start/stop Pandora daemon, verify `player.hash` read/write and `radio_state.json` updates.
   - Run a multi-turn chat with MCP tool calling enabled and confirm `mcp_servers.runtime.json` syncs cleanly.
5. **Release Docs:** Update `CHANGELOG.md` and `RELEASE_NOTES.md` for `v0.0.9`.
