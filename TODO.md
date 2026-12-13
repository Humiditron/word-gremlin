Based on `RUST_ASSESSMENT.md` and the fixes already applied (`deny.toml`, CI gates, trimmed `tokio`, `gremlin-protocol` `#![deny(missing_docs)]`, `#[non_exhaustive]` errors, `tracing::warn!` on critical I/O, and `AtomicBool` shutdown flags), here is what remains open.

## Pre-Release Items (Before Tagging `v0.1.1`)

* **Rustdoc `# Errors` and `///` coverage:** Only 9 functions currently document `# Errors`. Most `pub` functions in `commands/{lexical,llm,mcp,skin,tts}.rs`, `config.rs`, `skins.rs`, `tts.rs`, `sidecar/{chat,installer,mcp,process}.rs`, `crates/gremlin-radio-mcp/src/pandora.rs`, and `crates/gremlin-mcp-tools/src/main.rs` still need `///` summaries and `# Errors` sections.
* **Remaining `#[must_use]` annotations:** Add `#[must_use]` to pure constructors/status types such as `McpSessionPool::new`, `SkinManager::new`, `TtsSupervisor::new`, and `ClipboardSentinel::new`.
* **First CI security & coverage run:** Push to trigger the new `supply-chain` (`cargo-deny` + `cargo-audit`) and `cargo-llvm-cov` jobs in `.github/workflows/ci.yml` to verify zero advisories or license violations.

## Larger Architectural & Testing Work (Post-`v0.1.0`)

* **Trait-based DI & orchestration test coverage (`>= 90%` target):**

* Abstract LLM HTTP transport, MCP tool execution, `PandoraClient`, `PROGRESS_LISTENER` (`pocket_tts/download.rs`), and path resolution (`config.rs`) behind traits/injected configs so `commands/*`, `sidecar/{chat,installer,process}.rs`, and `pandora.rs` (currently 0 tests) can be unit-tested with mocks.

* Decouple `lexical.rs` and `skins.rs` tests from on-disk repo assets using synthetic temporary directories, and add `proptest`/fuzz coverage for `blowfish.rs`, `pocket_tts/weights.rs`, and `gremlin-protocol`.

* **Replace `Result<T, String>` internals with `thiserror`:** Convert internal boundaries (`config.rs`, `lexical.rs`, `skins.rs`, `tts.rs`, `sidecar/*`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) to typed error enums, and replace `match act.as_str()` in `commands/radio.rs` with typed IPC action enums.

* **Eliminate remaining polling loops & sync startup sleeps:**

* Replace the `250 ms` clipboard polling loop (`clipboard.rs`) with a Win32 `WM_CLIPBOARDUPDATE` listener and make `gremlin-hittest` (`40 ms` loop in `main.rs`) window/cursor event-driven.

* Replace `120 ms` sleep-polling on radio daemon startup (`commands/radio.rs`, `gremlin-radio-mcp/src/main.rs`) with readiness signaling, and add clean shutdown handling to `badges.rs`.

* **API encapsulation, type safety & dependency dedup:**

* Narrow `pub mod` submodules in `pocket_tts/mod.rs` and `sidecar/mod.rs` behind `pub use self::...;` facades, and wrap raw primitives (ports, durations, sample rates, HSV values, `HWND`) in validated newtypes.

* Enable `clippy::pedantic` / `clippy::nursery` in `[workspace.lints]` and consolidate duplicate `reqwest` (`0.12`/`0.13`) and `windows` (`0.58`/`0.61`/`0.62`) versions in `Cargo.lock`.

## Optimal Enhancements and Preferred Formatting

* see `dcos\WGS_SKIN_BIN_FORMAL_SPEC.md` for more details about the portable skin format.