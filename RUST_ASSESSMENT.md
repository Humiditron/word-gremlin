# Rust Code Assessment Report — Word Gremlin (`v0.1.1`)

> **Scope:** Reflects remaining architectural, safety, testing, and dependency items on branch `dev` after completing the `v0.1.1` pre-release remediation (`.wgs` v1 portable skin archive reader, `rustdoc` `# Errors` / `#[must_use]` coverage, `thiserror` error enums, typed `RadioControlAction`, event-driven `WM_CLIPBOARDUPDATE` / `WH_MOUSE_LL` / radio readiness / `badges.rs` shutdown, `pocket_tts` & `sidecar` facades, validated newtypes, scoped `#[expect(dead_code, reason = "...")]`, zero production `.unwrap()`/`.expect()`, zero inline `crate::`/`super::` paths, structured `tracing` in `crates/gremlin-radio-mcp`, tracked worker threads + immediate idle-reaper `tokio::sync::Notify` shutdown, documented lock order, `reqwest` `0.13` & `rusqlite` `0.41.1` upgrades, `clippy::pedantic` / `nursery`, DI traits & mocks, synthetic temp-dir fixtures, `proptest` coverage, and green CI across Windows, Ubuntu, Frontend, and Supply Chain Audit).

## 1) Architecture & Coupling

* **Concrete `AppState` in `src-tauri/src/main.rs`:** `AppState` holds concrete `Mutex<AppConfig>`, `Arc<Mutex<LexicalEngine>>`, `Arc<Mutex<SkinManager>>`, `Arc<ClipboardSentinel>`, `Arc<SidecarSupervisor>`, and `Arc<TtsSupervisor>` fields. Pure helper logic in `commands/*` is unit-tested, while end-to-end `#[tauri::command]` handlers still require a live Tauri runtime.
* **Vendored `pocket_tts` lint scope:** `src-tauri/src/pocket_tts/mod.rs` uses `#![expect(dead_code, reason = "Vendored upstream Kyutai pocket-tts modules")]` at the module root to cover unused ported helpers across the 9 vendored submodules.
* **`AppPaths` wiring:** `AppPaths` (`src-tauri/src/config.rs`) supports isolated config load/save in tests, while runtime callers still use the global `resolve_*` helpers directly.

## 2) Unsafe Code Inventory

All `unsafe` blocks are confined to `src-tauri` across the 41 `.rs` workspace files (zero `unsafe` in `crates/*`), carry `// SAFETY:` comments, and compile with `unsafe_op_in_unsafe_fn = "deny"`:

1. `src-tauri/src/lexical.rs` — `unsafe { Mmap::map(&fst_file) }` for read-only memory-mapping of `lexicon.fst` (inherently sensitive to external truncation/overwrite while mapped).
2. `src-tauri/src/wgs.rs` — `unsafe { Mmap::map(&file) }` for zero-copy read-only memory-mapping of `.wgs` v1 skin archives (all header magic, alignment, bounds, and CRC-32 checksums are validated before slicing).
3. `src-tauri/src/main.rs` — Windows-only (`#[cfg(windows)]`) Win32 FFI for virtual screen bounds (`GetSystemMetrics`) and `WH_MOUSE_LL` click-through hit-testing (`SetWindowsHookExW`, `GetMessageW`, `GetCursorPos`, `PostThreadMessageW`).
4. `src-tauri/src/clipboard.rs` — Windows-only (`#[cfg(windows)]`) Win32 FFI for `GetClipboardSequenceNumber`, `IsClipboardFormatAvailable`, `GetForegroundWindow`, `GetWindowThreadProcessId`, `HWND_MESSAGE` + `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`), and `SendInput` (`Ctrl+V` synthesis, guarded by `win32_input_struct_size_is_40_bytes`).

## 3) Concurrency & Remaining Sleeps

* **Tracked worker threads & shutdown:** `commands/lexical.rs` (`gremlin-autopaste`) and `main.rs` (`gremlin-radio-autostart`) register their `JoinHandle<()>`s in `AppState::worker_handles` and join cleanly on `RunEvent::Exit`, while `sidecar::spawn_idle_reaper` uses `tokio::select!` with `Arc<tokio::sync::Notify>` for immediate wakeup on shutdown.
* **Synchronous synthesis sleeps:** `src-tauri/src/clipboard.rs` uses short synchronous `std::thread::sleep` pauses during Win32 window-focus restoration and `SendInput` keystroke synthesis.
* **Documented multi-mutex lock order:** `AppState` (`src-tauri/src/main.rs`) documents the canonical `config` -> `skins` -> `tts` lock acquisition order; `commands/skin.rs` and `commands/tts.rs` follow this order via short scoped lock blocks (not enforced by wrapper types).

## 4) Testing & CI

* **Coverage threshold:** `.github/workflows/ci.yml` collects `cargo-llvm-cov` `lcov.info` on `ubuntu-latest`, but does not yet enforce a minimum `--fail-under-lines` gate.
* **Untested binary/runtime entrypoints:** `src-tauri/src/bin/build_lexicon_fst.rs` and live Tauri `AppHandle` / `State` command wrappers remain uncovered by unit tests.

## 5) Dependencies & Observability

* **Upstream-pinned `zip 8.6.0` advisories:** `harper-core 3.2.0` constrains `zip = "^8"`, so 8 `zip` advisories (`RUSTSEC-2026-0367/0368/0369/0429/0545/0546/0547/0548`) are documented in `deny.toml` and `.cargo/audit.toml` (`word-gremlin` uses `extract_zip_safely` with `deflate` only and does not invoke the affected extraction/AES/legacy paths).
* **Git-pinned `ptts`:** `src-tauri/Cargo.toml` pins `ptts` (`xn-ptts`) by Git revision rather than a `crates.io` release.
* **Remaining transitive duplicates:** Some transitive version splits remain from upstream crates (`hashbrown`, `base64`, `rand`, `syn`, `thiserror`).
* **Logging consistency:** `src-tauri` and `crates/gremlin-radio-mcp` use structured `tracing` (`stderr` for stdio MCP safety); `crates/gremlin-mcp-tools` and `src-tauri/src/bin/build_lexicon_fst.rs` remain lightweight CLI/stdio binaries.
