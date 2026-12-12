# Rust Code Assessment Report — Word Gremlin (`v0.1.0`)

> **Verification Scope:** Audited all 40 `.rs` files across `src-tauri/` and `crates/*`, workspace/crate `Cargo.toml` manifests, `Cargo.lock`, `rustfmt.toml`, and `.github/workflows/ci.yml`. Note: `rustc`/`cargo` are not installed in this environment, so `cargo clippy`, `cargo test`, `cargo audit`, and `cargo llvm-cov` were not executed; all findings below are from direct static inspection.

## 1) Architecture & Crate Structure: Scalability Challenges

### Workspace & Modularity

The workspace (`Cargo.toml`) separates the Tauri desktop host (`src-tauri`, package `word-gremlin`) from the shared IPC protocol (`crates/gremlin-protocol`) and two standalone stdio MCP servers (`crates/gremlin-mcp-tools`, `crates/gremlin-radio-mcp`). Within `src-tauri`, responsibilities are divided across `commands/{lexical,llm,mcp,radio,skin,tts}.rs`, `sidecar/{mod,process,installer,mcp,chat}.rs`, `lexical.rs`, `skins.rs`, `tts.rs`, `clipboard.rs`, `badges.rs`, `config.rs`, `logging.rs`, and `pocket_tts/*`.

* **Process-global path resolution:** `resolve_data_dir()`, `resolve_dict_db_path()`, `resolve_lexicon_fst_path()`, and `resolve_skins_dirs()` (`src-tauri/src/config.rs`) inspect environment variables and `current_exe()` directly as free functions. This prevents injecting isolated storage roots per test or supporting multiple independent runtime contexts.

* **Public facade leakage:** `src-tauri/src/pocket_tts/mod.rs` marks all 9 submodules `pub mod` rather than keeping internal modules private behind a narrow `pub use self::...;` facade. Similarly, `src-tauri/src/sidecar/mod.rs` exposes `pub mod chat; pub mod installer; pub mod mcp; pub mod process;` alongside `pub use self::...;` re-exports, allowing callers to bypass the facade.

* **Style-rule compliance notes:** All 40 `.rs` files carry 54-character ASCII title blocks (`/* ... */`) and `//!` module docs, use zero `pub(super)` / `pub(in ...)` visibilities, and avoid inline `crate::` / `super::` paths. However, `src-tauri/src/pocket_tts/mod.rs:15` retains `#![allow(dead_code)]` instead of scoped `#[expect(dead_code, reason = "...")]` attributes.

### Dependency Injection

* **Concrete state over traits:** `AppState` (`src-tauri/src/main.rs:82-92`) stores concrete `Mutex<AppConfig>`, `Arc<Mutex<LexicalEngine>>`, `Mutex<SkinManager>`, `Arc<ClipboardSentinel>`, `Arc<SidecarSupervisor>`, and `Arc<TtsSupervisor>` values directly. Neither `SidecarSupervisor`, `McpSessionPool`, `TtsSupervisor`, nor `PandoraClient` (`crates/gremlin-radio-mcp/src/pandora.rs`) sits behind a trait, preventing isolated unit testing of `commands/*` IPC handlers and `sidecar/chat.rs` tool-calling loops with mock transports.

* **Process-wide download callback singleton:** `src-tauri/src/pocket_tts/download.rs:35` defines `static PROGRESS_LISTENER: OnceLock<ProgressListener>`, coupling Hugging Face download progress reporting to a single global callback rather than an injected progress sink.

## 2) Error Handling: Debugging & Reliability Risk

* **Pervasive `Result<T, String>` across internal boundaries:** While `SidecarError` (`src-tauri/src/sidecar/mod.rs:37`), `CredsError` (`crates/gremlin-protocol/src/creds.rs`), and `PandoraError` (`crates/gremlin-radio-mcp/src/pandora.rs`) use `thiserror`, most internal and command boundaries still return `Result<T, String>`—including `config.rs`, `lexical.rs`, `skins.rs`, `tts.rs`, `sidecar/{chat,installer,mcp,process}.rs`, `commands/*`, `crates/gremlin-mcp-tools/src/main.rs`, and `crates/gremlin-radio-mcp/src/main.rs`. Converting failures to formatted strings early strips structured variants, prevents programmatic retry/recovery decisions, and forces callers to inspect error text.

* **Missing `# Errors` rustdoc contracts:** Only 9 functions across the entire workspace document `# Errors` (`creds.rs:92`, 6 handlers in `commands/radio.rs`, and 2 methods in `sidecar/mod.rs`). Nearly all other fallible `pub` functions in `src-tauri/src/` and `crates/*` omit `# Errors` sections.

* **Silent error discarding (`let _ =` and `.ok()`):**

  * `crates/gremlin-radio-mcp/src/main.rs:419-420, 428-429, 440-441` and `crates/gremlin-radio-mcp/src/pandora.rs:376, 388` discard TCP write/flush results and `post_authed` responses (`add_feedback`, `sleep_song`) with `let _ = ...`.

  * `src-tauri/src/main.rs:385` discards `cfg.save()` errors in the tray menu handler; `src-tauri/src/sidecar/mod.rs:270` discards tool-call log write errors.

  * `src-tauri/src/logging.rs:53` discards `try_init()` errors silently.

* **Panic hygiene:** Production code contains zero unguarded `.unwrap()` or `.expect()` calls; fallback patterns (`.unwrap_or(...)`, `.unwrap_or_else(...)`, `.ok()`) are used throughout.

## 3) Type Safety & Correctness: Maintenance Deficits

### Newtype Patterns

* **Primitive obsession:** Configuration and domain values are passed as raw primitives without domain validation: network ports (`u16` in `config.rs`), idle and auto-hide durations (`idle_unload_seconds: u64`, `bubble_auto_hide_seconds: u64`), audio sample rates (`u32`), HSV color components (`hue: u16`, `saturation: u8`, `value: u8`), and Win32 window handles (`isize` in `clipboard.rs`).

* **String-dispatched IPC actions:** `crates/gremlin-protocol` defines typed `DaemonCommand` and `DaemonResponse` enums for daemon IPC, yet `commands/radio.rs:259` (`radio_control`) still parses raw action strings (`match act.as_str()`) and parses volume strings manually (`v_str.trim().parse::<f32>()`), duplicating validation logic at the Tauri boundary.

### Enum & Pattern Matching

* **No `#[non_exhaustive]` on public enums:** None of the public enums (`SidecarError`, `PandoraError`, `CredsError`, `DaemonCommand`, `DaemonResponse`, etc.) use `#[non_exhaustive]`, locking public API signatures to every current variant.

### Unsafe Code Inventory

Six `unsafe` blocks exist in production code, all confined to `src-tauri` (zero `unsafe` in `crates/*`), and all carry `// SAFETY:` comments with `unsafe_op_in_unsafe_fn = "deny"` enabled at the workspace level:

1. `src-tauri/src/lexical.rs:199` — `unsafe { Mmap::map(&fst_file) }` for memory-mapping `lexicon.fst`. **Risk:** File-backed `mmap` is inherently vulnerable to external file truncation or modification while mapped, which causes undefined behavior (`SIGBUS`/access violation) if another process or build script overwrites `lexicon.fst` while the app is running.

2. `src-tauri/src/main.rs:56` — Win32 `GetSystemMetrics` FFI call for virtual screen bounds.

3. `src-tauri/src/clipboard.rs:41` — Win32 `GetClipboardSequenceNumber`.

4. `src-tauri/src/clipboard.rs:57` — Win32 `IsClipboardFormatAvailable`.

5. `src-tauri/src/clipboard.rs:73` — Win32 `GetForegroundWindow` and `GetWindowThreadProcessId` with `&mut pid`.

6. `src-tauri/src/clipboard.rs:305` — Win32 window focus restoration (`AttachThreadInput`, `SetForegroundWindow`), `GetAsyncKeyState`, and `SendInput` keyboard synthesis (`Ctrl+V`). Note: `clipboard.rs:424-431` includes a compile-time/unit size check (`win32_input_struct_size_is_40_bytes`) verifying `INPUT` is 40 bytes on 64-bit Windows.

## 4) Async & Concurrency: Safety & Performance Risk

### Tokio & Threading Patterns

* **Untracked background `std::thread` loops without shutdown signals:**

  * `src-tauri/src/main.rs:278-316` (`gremlin-hittest`) spawns an infinite loop polling cursor position every `40 ms` (`std::thread::sleep`), discarding the `JoinHandle`.

  * `src-tauri/src/clipboard.rs:397-421` (`gremlin-clipboard`) spawns an infinite loop polling clipboard state every `250 ms`, discarding the `JoinHandle`.

  * `src-tauri/src/badges.rs:151` (`gremlin-badge-watcher`) spawns a `notify` watcher thread with a discarded `JoinHandle` and no shutdown channel.

  * `src-tauri/src/commands/lexical.rs:38` (`accept_fix`) spawns a detached `std::thread::spawn` to run `clipboard::synthesize_ctrl_v(target_hwnd)` with no tracking or concurrency guard if the user triggers rapid fixes.

  * `src-tauri/src/main.rs:433` spawns a detached `std::thread::spawn` for radio autostart.

* **Blocking `std::thread::sleep` polling loops:**

  * `src-tauri/src/commands/radio.rs:133` (`spawn_radio_daemon_if_ready`) and `crates/gremlin-radio-mcp/src/main.rs:509` (`RadioClient::ensure_daemon`) poll daemon startup up to 40 times with `120 ms` sleeps (`4.8 s` worst case).

  * `src-tauri/src/commands/radio.rs:346, 368` sleep `200 ms` / `120 ms` inside `spawn_blocking` after sending `DaemonCommand::Quit` rather than awaiting process exit or socket closure.

  * `src-tauri/src/clipboard.rs:343, 349, 360, 362, 381, 383` sleep synchronously during window-focus and keystroke synthesis.

* **Idle reaper task:** `src-tauri/src/sidecar/mod.rs:346-354` spawns a `tokio::time::interval` loop via `tauri::async_runtime::spawn` with no `CancellationToken` for graceful shutdown.

### Shared State & Lock Safety

* **No `.await` across `std::sync::MutexGuard`:** Verified that `commands/*` and `sidecar/*` drop `std::sync::Mutex` guards before `.await` or `spawn_blocking`.

* **Multi-mutex lock discipline:** Both `commands/skin.rs:27-36` and `commands/tts.rs:31-42` acquire `state.config` before `state.skins` (or drop `config` first in `tts.rs`), avoiding inversion today, but this lock ordering is undocumented and unenforced by types.

## 5) Testing: Barrier to Expansion & Refactoring

### Coverage

* **Unit test distribution (48 total `#[test]` / `#[tokio::test]` functions across 13 files):**

  * Core algorithms have focused coverage: `lexical.rs` (12), `pocket_tts/text.rs` (9), `skins.rs` (7), `tts.rs` (7), `pocket_tts/config.rs` (5), `config.rs` (3), `sidecar/mcp.rs` (3), `gremlin-protocol/src/radio.rs` (3), `gremlin-mcp-tools/src/main.rs` (3), `badges.rs` (2), `pocket_tts/audio.rs` (2), `pocket_tts/rng.rs` (2), plus 1 test each in `pocket_tts/{defaults,download,model}.rs`, `gremlin-protocol/src/creds.rs`, `gremlin-radio-mcp/src/blowfish.rs`, `clipboard.rs` (Windows-only), and `gremlin-mcp-tools/tests/stdio_integration.rs`.

  * **Zero automated tests** exist in `commands/*` (all 6 IPC command modules), `sidecar/{chat,installer,process,mod}.rs`, `crates/gremlin-radio-mcp/src/{main,pandora}.rs`, `src-tauri/src/main.rs`, `src-tauri/src/bin/build_lexicon_fst.rs`, and `pocket_tts/{tokenizer,weights}.rs`.

* **Coverage gate gap:** With zero coverage on LLM chat/tool orchestration, installer downloads, Pandora API flows, and Tauri IPC handlers, the codebase falls well short of the `>= 90%` enterprise coverage target, making refactoring high-risk.

### Test Quality & Isolation

* **Filesystem/repo-asset coupling:** Tests in `lexical.rs` and `skins.rs` rely on `resolve_dict_db_path()` / `resolve_skins_dirs()` or repo assets on disk instead of self-contained synthetic temporary directories.

* **No property or fuzz testing:** Binary/wire parsers (`blowfish.rs` ECB hex codec, `pocket_tts/weights.rs` safetensors parsing, `gremlin-protocol/src/radio.rs` JSON-line daemon protocol, and `lexical.rs` FST/phonetic rewrite ranking) lack `proptest` or `cargo-fuzz` coverage.

## 6) CI/CD & Tooling: Process Gaps

### Pipelines

* **Existing CI (`.github/workflows/ci.yml`):** Runs on `windows-latest` and `ubuntu-latest` for `push` (`main`, `master`) and `pull_request`, executing `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `npm run build` (TypeScript/Vite).

* **Missing CI quality gates:**

  * No `cargo llvm-cov` coverage collection or minimum threshold enforcement.

  * No `cargo audit` or `cargo deny` (`deny.toml`) supply-chain/license/advisory checks.

  * Clippy runs with default lints (`-D warnings`) rather than `clippy::pedantic` / `clippy::nursery` workspace lints.

### Tooling & Conventions

* **`rustfmt.toml`:** Sets `edition = "2021"`, with `comment_width = 120`, `format_code_in_doc_comments = true`, `group_imports = "StdExternalCrate"`, `imports_granularity = "Item"`, and `wrap_comments = true` commented out because they require nightly `rustfmt`.

* **Workspace lints (`Cargo.toml:13-19`):** Configures `unknown_lints = "deny"`, `unsafe_op_in_unsafe_fn = "deny"`, `unused_must_use = "deny"`, and `clippy::dbg_macro = "deny"`. Missing `missing_docs`, `pedantic`, and `nursery` lints.

* **Missing config files:** No `deny.toml`, `clippy.toml`, or pre-commit hook configuration is present.

## 7) API Design & Documentation: Onboarding Cost

### Public API

* **Zero `#[must_use]` annotations:** None of the workspace's 40 `.rs` files use `#[must_use]` on pure constructors, outcome types, or non-`Result` builders.

* **Over-exposed internals:** `src-tauri/src/pocket_tts/mod.rs` and `src-tauri/src/sidecar/mod.rs` expose internal submodules as `pub mod`, widening the internal surface beyond what `commands/*` and `main.rs` require.

### Documentation

* **Missing `#![deny(missing_docs)]` and `///` coverage:** `crates/gremlin-protocol/Cargo.toml` is a library crate without `#![deny(missing_docs)]`. Across `src-tauri` and `crates/*`, dozens of `pub fn` items (including `commands/{lexical,llm,mcp,skin,tts}.rs`, `config.rs`, `skins.rs`, `tts.rs`, `sidecar/{chat,installer,mcp,mod,process}.rs`, `gremlin-radio-mcp/src/pandora.rs`, and `gremlin-mcp-tools/src/main.rs`) lack `///` rustdoc comments and `# Errors` / `# Safety` sections.

* **Project-level documentation:** `README.md`, `AGENTS.md`, `CHANGELOG.md`, `RELEASE_NOTES.md`, and `docs/{ARCHITECTURE,CONFIGURATION,FOR_DUMMIES,SKIN_PIPELINE,SUPPORTED_MODELS}.md` provide strong architectural and onboarding context, though `RUST_ASSESSMENT.md` in the repo root was out of date (e.g., referencing `symspell`, 39 `.rs` files instead of 40, and omitting `lexical.rs:199` `unsafe`).

## 8) Dependencies: Supply Chain & Bloat Risk

### Dependency Audit (`Cargo.lock`)

* **Large dependency graph with heavy version duplication:** `Cargo.lock` resolves **945 packages (847 unique crates)** with **77 duplicated crate versions**, including:

  * `reqwest`: `0.12.28`, `0.13.5`

  * `windows`: `0.58.0`, `0.61.3`, `0.62.2` and `windows-sys`: `0.45.0`, `0.52.0`, `0.59.0`, `0.61.2`

  * `hashbrown`: 6 versions (`0.12.3` through `0.17.2`)

  * `zip`: `2.6.1`, `7.4.0`, `8.6.0`

  * `zstd`: `0.13.6`, `0.14.5`

  * `base64`: 4 versions (`0.13.1`, `0.21.7`, `0.22.1`, `0.23.1`)

  * `rand`: `0.8.8`, `0.9.5`, `0.10.4`

  * `syn`: `2.0.119`, `3.0.10`

  * `thiserror`: `1.0.69`, `2.0.21`

* **Git-pinned dependency:** `src-tauri/Cargo.toml:21` depends on `ptts` via a Git URL (`https://github.com/gabrieldemarmiesse/xn-ptts`, pinned to `rev = "7efa26973f81bba42cf2ace8da2c1eb9b605d54d"`), which complicates offline/reproducible supply-chain auditing compared to crates.io releases.

* **Unnecessary feature bloat in `src-tauri`:** `src-tauri/Cargo.toml:19` enables `tokio = { version = "1", features = ["full"] }` (unlike `crates/gremlin-mcp-tools/Cargo.toml:8`, which trims `tokio` to 5 explicit features) and enables both async and `"blocking"` on `reqwest` (`line 18`) and `hf-hub` (`line 31`).

* **MSRV declared:** `Cargo.toml:11` declares `rust-version = "1.88"`, and `.github/workflows/ci.yml` pins `dtolnay/rust-toolchain@1.88`.

### Security

* `Cargo.lock` is committed for reproducible desktop/CLI builds, but neither `cargo-audit` nor `cargo-deny` is configured to block vulnerable or unmaintained transitive crates before release.

## 9) Performance & Resource Management: Production Readiness

### Memory & Resource Management

* **Strengths:** Uses `mimalloc` (`src-tauri/src/main.rs:43`), memory-mapped `lexicon.fst` (`fst::Map<Mmap>`), persistent `Mutex<Connection>` in `lexical.rs`, WSOLA time-stretching and streaming PCM/WAV chunks in `tts.rs`, persistent `McpSessionPool` stdio sessions (`sidecar/mcp.rs`), event-driven `notify` badge/radio watching (`badges.rs`), daily rotating `tracing` logs (`logging.rs`), and idle `llama-server` reaping (`sidecar/process.rs`).

* **Continuous idle polling wakeups:**

  * `gremlin-hittest` (`src-tauri/src/main.rs:283`) wakes every `40 ms` (25 Hz) continuously to poll cursor coordinates and hit-test rectangles, preventing deep CPU idle states on battery-powered laptops.

  * `gremlin-clipboard` (`src-tauri/src/clipboard.rs:400`) wakes every `250 ms` (4 Hz) continuously via `GetClipboardSequenceNumber` instead of registering an OS-native `WM_CLIPBOARDUPDATE` listener.

### I/O & Observability

* **HTTP timeouts:** External HTTP clients (`sidecar/mod.rs:119`, `sidecar/installer.rs`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) configure explicit timeouts (`10–60 s`).

* **Dual logging crates:** `src-tauri/Cargo.toml` includes both `tracing` (`0.1`) and `log` (`0.4`), whereas structured spans (`#[tracing::instrument]`) are used only sparingly (e.g., `sidecar/chat.rs:47`) and `crates/*` rely mostly on `eprintln!` / file appends rather than `tracing`.

## 10) Refactoring Estimation & Summary

### Top 3 Risks

1. **Untested Orchestration & Concrete Coupling (`commands/*`, `sidecar/{chat,installer}.rs`, `pandora.rs`):** Zero automated tests cover LLM chat/tool loops, model/backend installers, Pandora HTTP flows, or Tauri IPC commands because concrete `reqwest`, `Command`, and `AppState` types are not abstracted behind traits.

2. **Stringly-Typed Error Boundaries & Silent Discards (`Result<T, String>`, `let _ = ...`):** Most internal modules and IPC handlers convert errors to `String` early and discard I/O/persistence errors in radio daemon and tray handlers, obscuring root causes in production.

3. **Continuous Polling Loops & Untracked Threads (`main.rs`, `clipboard.rs`, `badges.rs`, `commands/radio.rs`):** Discarded `std::thread` handles with `40 ms` / `250 ms` polling loops and `120 ms` sleep-based daemon startup waits waste idle power and lack clean shutdown coordination.

### Refactoring Scope

* Extract traits for LLM HTTP transport, MCP tool execution, and Pandora API client to enable deterministic mock-based unit tests across `sidecar/chat.rs`, `commands/*`, and `gremlin-radio-mcp`.

* Replace internal `Result<T, String>` signatures with `thiserror` error enums, remove `let _ =` error discards on critical I/O, and add `# Errors` rustdoc sections.

* Replace `40 ms` / `250 ms` polling threads with OS event hooks (`WM_CLIPBOARDUPDATE` / window-event-driven hit-testing) and `CancellationToken`-based shutdown.

* Trim `tokio` features in `src-tauri/Cargo.toml`, add `deny.toml` / `cargo-audit` / `cargo-llvm-cov` to `.github/workflows/ci.yml`, and deduplicate conflicting `reqwest` / `windows` transitive versions where possible.

### Time Estimates

#### Minimal (Critical Gaps): 2–3 Days

Add `deny.toml` and `cargo-audit` to `.github/workflows/ci.yml`, trim `tokio` features in `src-tauri/Cargo.toml`, replace `let _ =` error discards in `gremlin-radio-mcp` and `main.rs`, replace `#![allow(dead_code)]` in `pocket_tts/mod.rs` with scoped `#[expect(...)]`, and document `# Errors` / `# Safety` on public APIs.

#### Comprehensive (Full Compliance): 1.5–2 Weeks

Introduce trait-based DI across `sidecar/*`, `commands/*`, and `pandora.rs`; convert internal `Result<T, String>` boundaries to `thiserror`; migrate `clipboard.rs` to `WM_CLIPBOARDUPDATE` and add shutdown tokens to background threads; enable `clippy::pedantic` and `cargo-llvm-cov` (`>= 90%` target) in CI; and build mock-backed test suites for orchestration paths.

### Justification

Resolving the concrete coupling and error-boundary gaps before or immediately after `v0.1.0` prevents regressions in LLM tool routing, radio daemon IPC, and installer flows as new features are added, while eliminating idle polling loops preserves the application's low-footprint desktop profile.