# Rust Code Assessment Report — Word Gremlin (`v0.0.8`)

## 1) Architecture & Crate Structure: Scalability Challenges

### Workspace & Modularity
The Cargo workspace (`Cargo.toml`) cleanly separates the desktop host (`src-tauri`, package `word-gremlin`) from the two standalone stdio MCP servers (`crates/gremlin-mcp-tools` and `crates/gremlin-radio-mcp`). Within `src-tauri`, the `v0.0.7`/`v0.0.8` refactors split monolithic modules into `commands/{lexical,llm,mcp,radio,skin,tts}.rs`, `sidecar/{mod,process,installer,mcp,chat}.rs`, and `pocket_tts/*`.

However, several structural coupling points limit scalability:
- **No shared domain/protocol library crate:** `RadioPlayerState` and `StationEntry` are duplicated between `crates/gremlin-radio-mcp/src/main.rs` and `src-tauri/src/commands/radio.rs`, and the `WGPH1:` `player.hash` encryption/MAC implementation is duplicated between `crates/gremlin-radio-mcp/src/creds.rs` and `src-tauri/src/commands/radio.rs`. Any schema or key-derivation change requires synchronized edits across two binaries.
- **Process-global path resolution:** `resolve_data_dir()` and `resolve_repo_root()` in `src-tauri/src/config.rs` are free functions inspecting environment variables and `current_exe()` rather than injected path configuration, which prevents running isolated multi-instance tests or swapping storage roots cleanly.

### Dependency Injection
- **Concrete state over traits:** `AppState` (`src-tauri/src/main.rs`) holds concrete `Mutex<AppConfig>`, `Mutex<LexicalEngine>`, `Arc<SidecarSupervisor>`, `Arc<TtsSupervisor>`, and `Mutex<SkinManager>` instances directly. None of the subsystems (`LexicalEngine`, `SidecarSupervisor`, `TtsSupervisor`, `PandoraClient`) sit behind traits, making it difficult to unit-test Tauri IPC handlers (`commands/*`) or chat tool-calling loops (`sidecar/chat.rs`) with mock HTTP/process backends.
- **Global callback singleton:** `src-tauri/src/pocket_tts/download.rs` uses a static `OnceLock<ProgressListener>` (`PROGRESS_LISTENER`) to bridge Hugging Face download progress back to Tauri events, coupling the `pocket_tts` module to a single process-wide listener.

---

## 2) Error Handling: Debugging & Reliability Risk

- **Stringly-typed `Result<T, String>` across crate layers:** Nearly all internal and Tauri command boundaries (`config.rs`, `lexical.rs`, `sidecar/*`, `commands/*`, `tts.rs`, `gremlin-radio-mcp`) return `Result<T, String>` rather than typed error enums (`thiserror`) or contextual `anyhow::Error` chains. While Tauri commands serialize `String` errors cleanly to the WebView, intermediate layers lose structured error variants (e.g., transient network failure vs. invalid configuration vs. poisoned mutex), forcing callers like `fetch_playlist_for` in `crates/gremlin-radio-mcp/src/main.rs` to match on substring `err.contains("(1001)")`.
- **Silent error swallowing:** Several background loops and best-effort operations discard `Result` values via `let _ = ...` or `.ok()`:
  - `DaemonEngine::save_state` (`crates/gremlin-radio-mcp/src/main.rs`) ignores `write_json_atomic` errors (`let _ = write_json_atomic(...)`), so disk-full or permission failures during state updates are never surfaced.
  - `SidecarSupervisor::update_config` and `set_allow_web` (`src-tauri/src/sidecar/mod.rs`) ignore `materialize_mcp_if_enabled` errors with `let _ = ...` to keep their infallible signatures.
  - `spawn_badge_watcher` (`src-tauri/src/badges.rs`) silently skips unreadable or malformed badge/state JSON files without logging diagnostics.
- **Missing `# Errors` rustdoc sections:** Public fallible functions across `src-tauri/src/` and `crates/*` largely omit `# Errors` documentation blocks detailing concrete failure modes.
- **Panic hygiene:** Non-test `.unwrap()` calls in `src-tauri/src/pocket_tts/{config,defaults,text,tokenizer}.rs` were replaced with safe fallbacks (`.unwrap_or(...)` / `.filter_map(...)`) in `v0.0.8`, leaving zero unguarded `.unwrap()` calls in non-test production code.

---

## 3) Type Safety & Correctness: Maintenance Deficits

- **Primitive obsession:** Port numbers (`u16` in `config.rs`), durations (`idle_unload_seconds: u64`, `bubble_auto_hide_seconds: u64`), audio sample rates (`u32`), and HSV parameters (`hue: u16`, `saturation: u8`, `value: u8`) are passed as raw primitives rather than validated domain newtypes.
- **String-typed protocol commands:** The TCP IPC protocol between `commands/radio.rs` and `gremlin-radio-mcp` (`__PING__`, `QUIT`, `PLAY_STATION:...`, `VOL:...`) and `radio_control` actions use raw string prefixes and `match act.as_str()` rather than a shared serialized `enum` (e.g., `serde_json` line-delimited commands).
- **Unsafe code inventory:**
  - `unsafe` is confined to two Windows-only modules: `src-tauri/src/main.rs` (cursor hit-testing via `GetCursorPos` / `ScreenToClient` in `gremlin-hittest`) and `src-tauri/src/clipboard.rs` (Win32 clipboard sequence polling, `GlobalLock`/`GlobalUnlock`, and `SendInput` for `Ctrl+V`).
  - All `unsafe` blocks carry `// SAFETY:` comments, and `Cargo.toml` enforces `unsafe_op_in_unsafe_fn = "deny"` at the workspace level. No unnecessary `unsafe` exists in `crates/gremlin-mcp-tools` or `crates/gremlin-radio-mcp`.

---

## 4) Async & Concurrency: Safety & Performance Risk

- **Untracked background threads (`std::thread::spawn`):** `badges.rs` (`gremlin-badge-watcher`), `clipboard.rs` (`gremlin-clipboard`), and `main.rs` (`gremlin-hittest`) spawn infinite polling `std::thread` loops (`400 ms`, `250 ms`, and `40 ms` respectively) without shutdown channels or `JoinHandle` tracking; they terminate only on process exit.
- **Synchronous I/O in `SidecarSupervisor` / `radio.rs`:**
  - In `v0.0.8`, blocking radio daemon commands (`radio_control`, `badge_click`, `relaunch_radio_daemon`, `stop_radio_daemon`) were moved onto `tokio::task::spawn_blocking` so they no longer block Tauri's async executor.
  - `spawn_radio_daemon_if_ready` (`commands/radio.rs`) and `RadioClient::ensure_daemon` (`crates/gremlin-radio-mcp/src/main.rs`) still poll up to `40 * 120 ms = 4.8 s` using `std::thread::sleep`.
  - `gremlin-radio-mcp` runs a single-threaded blocking `TcpListener::incoming()` loop; a stalled client connection without a read timeout could block subsequent daemon commands.
- **Lock ordering & `.await` safety:** No `std::sync::MutexGuard` is held across an `.await` point in `sidecar/*` or `commands/*`. In `commands/skin.rs` (`reload_skin`), `skins` is locked before `config`, whereas `commands/tts.rs` (`active_skin_voice_info`) drops `config` before locking `skins`; maintaining a single documented lock hierarchy prevents future circular deadlocks.
- **Timeouts:** External HTTP clients (`sidecar/installer.rs`, `sidecar/chat.rs`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) configure explicit connect/request timeouts (`10–30 s`).

---

## 5) Testing: Barrier to Expansion & Refactoring

- **Strong unit coverage on core algorithms, zero coverage on orchestration:**
  - `lexical.rs`, `skins.rs`, `tts.rs`, `badges.rs`, `creds.rs`, `blowfish.rs`, `pocket_tts/text.rs`, and `gremlin-mcp-tools` (including `tests/stdio_integration.rs`) include focused unit and stdio integration tests.
  - `commands/*`, `sidecar/{chat,installer,process}.rs`, `clipboard.rs` runtime flows, and `crates/gremlin-radio-mcp/src/pandora.rs` have little to no automated test coverage because concrete HTTP/process dependencies are not abstracted behind traits.
- **Filesystem coupling in tests:** Several tests (`lexical.rs`, `skins.rs`) invoke `resolve_dict_db_path()` or `resolve_skins_dirs()`, which depend on repository assets existing on disk, rather than using fully synthetic temporary fixtures.
- **Verified test & build status (Windows):** `cargo test --workspace` passes all 53 tests (47 in `word-gremlin`, 3 unit + 1 stdio integration in `gremlin-mcp-tools`, 2 unit in `gremlin-radio-mcp`), and `npm run build` (`tsc && vite build`) succeeds across 24 frontend modules. Automated coverage percentages (`cargo-llvm-cov`) have not yet been measured.

---

## 6) CI/CD & Tooling: Process Gaps

- **Missing automated CI/CD pipeline:** The repository has no `.github/workflows/` CI definitions to enforce `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, or `npm run build` on pull requests.
- **Missing supply-chain & coverage gates:** No `deny.toml` (`cargo-deny`), `cargo-audit`, or `cargo-llvm-cov` configuration is present.
- **Style & lint baseline added in `v0.0.8`:** `rustfmt.toml` (configured for stable `rustfmt` with nightly-only keys commented out) and `[workspace.lints]` (`unknown_lints = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `unused_must_use = "deny"`, `clippy::dbg_macro = "deny"`) were added in `v0.0.8`, alongside `CHANGELOG.md`, `RELEASE_NOTES.md`, `docs/BUILD_AND_TEST.md`, and `scripts/app_scripts/bump_version.py`. All 5 initial Clippy lints in `gremlin-radio-mcp` (`blowfish.rs` and `creds.rs`) were resolved.

---

## 7) API Design & Documentation: Onboarding Cost

- **High-level docs vs. sparse rustdoc:** `README.md`, `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, `docs/SKIN_PIPELINE.md`, and `docs/SUPPORTED_MODELS.md` provide strong architectural and user-facing documentation. However, most `pub` structs and functions inside `src-tauri/src/` lack `///` rustdoc comments, `# Errors` contracts, and doc-test examples.
- **Large parameter lists on Tauri commands:** `commands/llm.rs` and `commands/tts.rs` carry `#[expect(clippy::too_many_arguments, ...)]` because Tauri IPC commands accept flat form fields instead of deserialized request structs (`#[derive(Deserialize)] struct SaveTtsRequest { ... }`).

---

## 8) Dependencies: Supply Chain & Bloat Risk

- **Locked dependency graph:** `Cargo.lock` is present and updated to `0.0.8` for all workspace members.
- **Git-pinned and heavy ML/NLP dependencies:** `src-tauri/Cargo.toml` pulls `ptts` from a pinned Git revision (`https://github.com/gabrieldemarmiesse/xn-ptts`), `xn`, `hf-hub` (with `blocking`), `harper-core`, `rusqlite` (`bundled`), `symspell`, and `tokio` (`full` features in both `src-tauri` and `gremlin-mcp-tools`). Using `tokio` with `features = ["full"]` and bundling `reqwest` with both async and `blocking` features increases compile times and binary footprint.
- **No MSRV declared:** Neither `Cargo.toml` nor member manifests declare `rust-version` (note that `#[expect(...)]` requires Rust `1.81+`).

---

## 9) Performance & Resource Management: Production Readiness

- **Strengths:** Persistent `Mutex<Connection>` in `lexical.rs`, WSOLA pitch-preserving time stretching and streaming chunk emission in `tts.rs`, metadata-gated `radio_state.json` polling in `badges.rs` (`v0.0.8`), and lazy `llama-server` idle reaping (`sidecar/process.rs`) align well with the `< 65 MB` idle RSS target.
- **Risks:**
  - `badges.rs` (`400 ms`), `clipboard.rs` (`250 ms`), and `main.rs` (`40 ms`) run continuous polling loops; event-driven OS hooks (`notify` / `WM_CLIPBOARDUPDATE`) would eliminate idle wakeups.
  - `sidecar/mcp.rs` spawns a fresh `gremlin-mcp-tools` / `gremlin-radio-mcp` child process per `tools/list` and `tools/call` invocation (`invoke_mcp_server_stdio`), incurring process startup and SQLite/filesystem initialization overhead on every tool call instead of maintaining a persistent stdio session.
  - `sidecar/chat.rs` uses `println!` / `eprintln!` / file appends (`tool_calls.log`) rather than structured `tracing` spans.

---

## 10) Refactoring Estimation & Summary

### Top 3 Risks
1. **Untested Orchestration & Concrete Coupling (`commands/*`, `sidecar/{chat,installer}.rs`):** Lack of trait-based dependency injection prevents automated regression testing of LLM chat loops, MCP tool routing, and installer flows without live external services.
2. **Stringly-Typed Error & IPC Boundaries (`Result<T, String>`, text TCP commands):** Relying on formatted error strings and duplicated structs (`RadioPlayerState`, `creds.rs`) across `src-tauri` and `gremlin-radio-mcp` increases silent breakage risk during protocol changes.
3. **Absent CI/CD Quality Gates:** Without automated `fmt`, `clippy`, `test`, and `cargo-audit` workflows, regressions in formatting, lints, or cross-platform compilation are caught only manually.

### Refactoring Scope
- Extract a shared `gremlin-protocol` library crate for `RadioPlayerState`, `StationEntry`, `player.hash` crypto, and typed daemon commands.
- Replace `Result<T, String>` in core modules with `thiserror` error enums and add `# Errors` rustdoc coverage.
- Introduce traits for LLM transport, MCP process execution, and Pandora HTTP calls to enable mock-based unit tests for `sidecar/chat.rs` and `commands/*`.
- Add `.github/workflows/ci.yml` (`cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test --workspace`, `npm run build`, `cargo audit`) and `deny.toml`.
- Replace flat multi-argument Tauri command signatures with typed request structs and add `rust-version = "1.81"` to workspace manifests.

### Time Estimates

#### Minimal (Critical Gaps): 2–3 Days
Add GitHub Actions CI (`fmt`, `clippy`, `test`, `npm run build`), declare `rust-version = "1.81"`, add `read_timeout` to `gremlin-radio-mcp`'s TCP server loop, and convert flat Tauri command parameters in `commands/{llm,tts}.rs` to request structs.

#### Comprehensive (Full Compliance): 1.5–2 Weeks
Extract the shared `gremlin-protocol` crate, introduce `thiserror` error types and trait-based DI across `sidecar/*` and `commands/*`, add persistent MCP child-process pooling, migrate polling loops to event-driven watchers with graceful shutdown tokens, and raise test coverage across orchestration paths toward the `>= 90%` target.

### Justification
Addressing the CI, protocol-sharing, and trait-injection gaps eliminates the highest-probability sources of silent regressions as Word Gremlin adds new MCP servers, LLM providers, and radio backends. Establishing automated quality gates and mockable service boundaries reduces manual testing overhead and keeps future feature additions predictable for a small team.
