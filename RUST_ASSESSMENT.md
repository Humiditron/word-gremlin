# Rust Code Assessment Report — Word Gremlin (`v0.1.0`)

## 1) Architecture & Crate Structure: Scalability Challenges

### Workspace & Modularity
The Cargo workspace (`Cargo.toml`) separates the desktop host (`src-tauri`, package `word-gremlin`) from the shared protocol library (`crates/gremlin-protocol`) and two standalone stdio MCP servers (`crates/gremlin-mcp-tools` and `crates/gremlin-radio-mcp`). Within `src-tauri`, subsystems are split cleanly across `commands/{lexical,llm,mcp,radio,skin,tts}.rs`, `sidecar/{mod,process,installer,mcp,chat}.rs`, `logging.rs`, `badges.rs`, and `pocket_tts/*`.

Remaining structural coupling points:
- **Process-global path resolution:** `resolve_data_dir()` and `resolve_repo_root()` in `src-tauri/src/config.rs` are free functions inspecting environment variables and `current_exe()` rather than injected path configuration, which limits isolated multi-instance tests or swapping storage roots cleanly.

### Dependency Injection
- **Concrete state over traits:** `AppState` (`src-tauri/src/main.rs`) holds concrete `Mutex<AppConfig>`, `Mutex<LexicalEngine>`, `Arc<SidecarSupervisor>`, `Arc<TtsSupervisor>`, and `Mutex<SkinManager>` instances directly. Subsystems (`LexicalEngine`, `SidecarSupervisor`, `TtsSupervisor`, `PandoraClient`) do not sit behind traits, making it difficult to unit-test Tauri IPC handlers (`commands/*`) or chat tool-calling loops (`sidecar/chat.rs`) with mock HTTP/process backends.
- **Global callback singleton:** `src-tauri/src/pocket_tts/download.rs` uses a static `OnceLock<ProgressListener>` (`PROGRESS_LISTENER`) to bridge Hugging Face download progress back to Tauri events, coupling `pocket_tts` to a single process-wide listener.

---

## 2) Error Handling: Debugging & Reliability Risk

- **Mixed typed errors and `Result<T, String>`:** `PandoraError` (`crates/gremlin-radio-mcp/src/pandora.rs`), `CredsError` (`crates/gremlin-protocol/src/creds.rs`), and `SidecarError` (`src-tauri/src/sidecar/mod.rs`) provide typed `thiserror` error boundaries, and `SidecarSupervisor::{update_config, set_allow_web}` and `DaemonEngine::save_state` now propagate failures. However, most Tauri command and internal helper signatures (`config.rs`, `lexical.rs`, `commands/*`, `tts.rs`) still return `Result<T, String>`, losing structured error variants across intermediate layers.
- **Missing `# Errors` rustdoc sections:** Public fallible functions across `src-tauri/src/` and `crates/*` largely omit `# Errors` documentation blocks detailing concrete failure modes (outside `SidecarSupervisor` and `gremlin-protocol`).
- **Panic hygiene:** Non-test `.unwrap()` calls in `src-tauri/src/pocket_tts/{config,defaults,text,tokenizer}.rs` use safe fallbacks (`.unwrap_or(...)` / `.filter_map(...)`), leaving zero unguarded `.unwrap()` calls in non-test production code.

---

## 3) Type Safety & Correctness: Maintenance Deficits

- **Primitive obsession:** Port numbers (`u16` in `config.rs`), durations (`idle_unload_seconds: u64`, `bubble_auto_hide_seconds: u64`), audio sample rates (`u32`), and HSV parameters (`hue: u16`, `saturation: u8`, `value: u8`) are passed as raw primitives rather than validated domain newtypes.
- **Typed radio IPC vs. string-routed UI actions:** `crates/gremlin-protocol` defines typed JSON-line `DaemonCommand` / `DaemonResponse` enums for daemon IPC, while `commands/radio.rs` (`radio_control`) still dispatches UI action strings via `match act.as_str()`.
- **Unsafe code inventory:**
  - `unsafe` is confined to two Windows-only modules: `src-tauri/src/main.rs` (virtual screen metrics via `GetSystemMetrics`) and `src-tauri/src/clipboard.rs` (Win32 clipboard sequence polling, `GlobalLock`/`GlobalUnlock`, and `SendInput` for `Ctrl+V`).
  - All `unsafe` blocks carry `// SAFETY:` comments, and `Cargo.toml` enforces `unsafe_op_in_unsafe_fn = "deny"` at the workspace level. No `unsafe` exists in `crates/gremlin-protocol`, `crates/gremlin-mcp-tools`, or `crates/gremlin-radio-mcp`.

---

## 4) Async & Concurrency: Safety & Performance Risk

- **Untracked background threads (`std::thread::spawn`):** `badges.rs` (`gremlin-badge-watcher`), `clipboard.rs` (`gremlin-clipboard`), and `main.rs` (`gremlin-hittest`) spawn infinite loops without shutdown channels or `JoinHandle` tracking; they terminate only on process exit.
- **Synchronous I/O in startup waits:** Blocking radio daemon commands (`radio_control`, `badge_click`, `relaunch_radio_daemon`, `stop_radio_daemon`) run on `tokio::task::spawn_blocking`, and `gremlin-radio-mcp`'s `run_daemon` enforces 5-second TCP read/write timeouts. However, `spawn_radio_daemon_if_ready` (`commands/radio.rs`) and `RadioClient::ensure_daemon` (`crates/gremlin-radio-mcp/src/main.rs`) still poll startup readiness using `std::thread::sleep`.
- **Lock ordering & `.await` safety:** No `std::sync::MutexGuard` is held across an `.await` point in `sidecar/*` or `commands/*`. Maintaining a single documented lock hierarchy between `config` and `skins` (`commands/skin.rs` vs `commands/tts.rs`) prevents future circular deadlocks.
- **Timeouts:** External HTTP clients (`sidecar/installer.rs`, `sidecar/chat.rs`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) configure explicit connect/request timeouts (`10–60 s`).

---

## 5) Testing: Barrier to Expansion & Refactoring

- **Strong unit coverage on core algorithms, sparse coverage on orchestration:**
  - `lexical.rs`, `skins.rs`, `tts.rs`, `badges.rs`, `sidecar/mcp.rs` (`McpSessionPool`), `gremlin-protocol` (`creds.rs`, `radio.rs`), `blowfish.rs`, `pocket_tts/text.rs`, and `gremlin-mcp-tools` (including `tests/stdio_integration.rs`) include focused unit and integration tests.
  - `commands/*`, `sidecar/{chat,installer,process}.rs`, `clipboard.rs` runtime flows, and `crates/gremlin-radio-mcp/src/pandora.rs` have little to no automated test coverage because concrete HTTP/process dependencies are not abstracted behind traits.
- **Filesystem coupling in tests:** Several tests (`lexical.rs`, `skins.rs`) invoke `resolve_dict_db_path()` or `resolve_skins_dirs()`, which depend on repository assets existing on disk, rather than using fully synthetic temporary fixtures.

---

## 6) CI/CD & Tooling: Process Gaps

- **CI workflow active:** `.github/workflows/ci.yml` runs `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `npm run build`.
- **Missing supply-chain & coverage gates:** No `deny.toml` (`cargo-deny`), `cargo-audit`, or `cargo-llvm-cov` workflow is configured yet.
- **Style & lint baseline:** `Cargo.toml` declares `rust-version = "1.88"` and `[workspace.lints]` (`unknown_lints = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `unused_must_use = "deny"`, `clippy::dbg_macro = "deny"`). `src-tauri/src/pocket_tts/mod.rs` retains `#![allow(dead_code)]` for vendored upstream inference code.

---

## 7) API Design & Documentation: Onboarding Cost

- **Project & module docs:** `README.md`, `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, `docs/SKIN_PIPELINE.md`, `docs/SUPPORTED_MODELS.md`, and `docs/FOR_DUMMIES.md` cover architecture, configuration, and onboarding, and all 39 `.rs` files carry 54-char title blocks and `//!` module summaries. However, many `pub` structs and functions inside `src-tauri/src/` still lack `///` rustdoc comments and `# Errors` contracts.
- **Typed IPC payloads:** `save_llm_settings` (`SaveLlmSettingsRequest`), `save_tts_settings` (`SaveTtsSettingsRequest`), and `TtsSupervisor::speak_stream` (`SpeakContext`) use typed request structs.

---

## 8) Dependencies: Supply Chain & Bloat Risk

- **Locked dependency graph & trimmed MCP features:** `Cargo.lock` locks workspace dependencies, and `crates/gremlin-mcp-tools` limits `tokio` to `["rt-multi-thread", "macros", "io-std", "time", "process"]`.
- **Git-pinned and heavy ML/NLP dependencies:** `src-tauri/Cargo.toml` pulls `ptts` from a pinned Git revision (`https://github.com/gabrieldemarmiesse/xn-ptts`), `xn`, `hf-hub` (with `blocking`), `harper-core`, `rusqlite` (`bundled`), `symspell`, and `tokio` (`full` features in `src-tauri`). Trimming `tokio` features in `src-tauri` and separating async/blocking HTTP paths would reduce compile times and binary footprint.

---

## 9) Performance & Resource Management: Production Readiness

- **Strengths:** Persistent `Mutex<Connection>` in `lexical.rs`, WSOLA pitch-preserving time stretching and streaming chunk emission in `tts.rs`, persistent `McpSessionPool` stdio sessions (`sidecar/mcp.rs`), event-driven `notify` badge/radio watching with 50 ms debounce (`badges.rs`), daily rotating `tracing` logs (`logging.rs`), and lazy `llama-server` idle reaping (`sidecar/process.rs`) align well with the `< 65 MB` idle RSS target.
- **Remaining polling loops:** `clipboard.rs` (`250 ms`) and `main.rs` (`gremlin-hittest` at `40 ms`) still use continuous polling loops; OS-native hooks (`WM_CLIPBOARDUPDATE` / window-region events) would eliminate the remaining idle wakeups.

---

## 10) Refactoring Estimation & Summary

### Top 3 Risks
1. **Untested Orchestration & Concrete Coupling (`commands/*`, `sidecar/{chat,installer}.rs`):** Lack of trait-based dependency injection prevents automated regression testing of LLM chat loops, MCP tool routing, and installer flows without live external services.
2. **Stringly-Typed Internal Error Boundaries (`Result<T, String>`):** While `gremlin-protocol`, `PandoraError`, and `SidecarError` cover key boundaries, remaining `Result<T, String>` helpers lose structured error context.
3. **Remaining Polling Loops & Untracked Threads (`clipboard.rs`, `gremlin-hittest`):** Unbounded `std::thread` loops lack explicit shutdown tokens and OS event-driven hooks.

### Refactoring Scope
- Introduce traits for LLM transport, MCP process execution, and Pandora HTTP calls to enable mock-based unit tests for `sidecar/chat.rs` and `commands/*`.
- Convert remaining internal `Result<T, String>` helpers to `thiserror` error enums with `# Errors` rustdoc coverage.
- Migrate `clipboard.rs` to `WM_CLIPBOARDUPDATE` and add `deny.toml` / `cargo-audit` / `cargo-llvm-cov` gates to `.github/workflows/ci.yml`.

### Time Estimates

#### Minimal (Critical Gaps): 1–2 Days
Add `deny.toml` / `cargo-audit` to CI, trim `tokio` features in `src-tauri/Cargo.toml`, and add `# Errors` rustdoc sections to public fallible APIs.

#### Comprehensive (Full Compliance): 1–1.5 Weeks
Introduce trait-based DI across `sidecar/*` and `commands/*`, convert remaining `Result<T, String>` internals to `thiserror`, migrate `clipboard.rs` to `WM_CLIPBOARDUPDATE` with graceful shutdown tokens, and raise test coverage across orchestration paths toward the `>= 90%` target.

### Justification
With `gremlin-protocol`, CI workflows, persistent MCP sessions, structured `tracing` logs, and the `notify` badge/radio watcher in place for `v0.1.0`, the highest-leverage remaining work is trait-based testability for LLM/MCP orchestration and eliminating the final Win32 polling loops.
