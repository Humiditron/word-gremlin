# Word Gremlin v0.1.4 Release Notes

**Word Gremlin v0.1.4** is a stability, security, and performance hardening release covering the entire Rust, TypeScript, Python, and CI codebase (`WG-PAT-001`–`WG-PAT-030`). It introduces the reusable multi-window and magnetic panel-snapping architecture, encrypts remote LLM API keys at rest, tunes `llama-server` per model, cuts initial panel bundle size by over 60% via lazy Markdown loading and Vite 8, binds sidecar processes to Windows Job Objects for crash-safe cleanup, enforces a locked-down WebView CSP, and brings the build to `0` npm vulnerabilities, `0` Clippy warnings, `163/163` passing Rust workspace tests, and `24/24` passing TypeScript unit tests.

## New

- **Reusable Tool Window & Magnetic Snapping Architecture:** Split floating panels (`panels.html`) and standalone decorated utility windows (`tool_window.html?widget=<id>`) out of the transparent mascot overlay, migrated **Benchmarks** onto the reusable `PanelWidget` contract, and added magnetic edge snapping with persistent `SnapBond` clusters and directional resizing.
- **Encrypted At-Rest LLM API Keys (`.word-gremlin/api_keys.hash`):** Remote `gemini`, `openrouter`, and `agnes` API keys are now encrypted using `gremlin-protocol`'s `WGPH1:` store and never written in plaintext to `config.user.json`.
- **Crash-Safe Sidecar Cleanup & Centralized Win32 FFI (`job_object.rs`, `win32_ffi.rs`):** `llama-server` and `gremlin-radio-mcp` child processes are bound to a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object so no orphan background processes survive an unexpected exit, and all 12 scattered Win32 `extern "system"` blocks are consolidated into `crates/gremlin-app/src/win32_ffi.rs` with Win64 ABI size assertions.
- **Zero-Dependency TypeScript Tests, IPC Parity Gate & CI Hardening:** Added `npm test` (24 native Node 24 TypeScript unit tests across `snap_solver`, `lifecycle`, and `theme_color`), `npm run check:ipc` (66/66 TS `invoke()` targets verified against 72 Rust commands), Rust failure-injection tests (Windows Job Object kill-on-close, `PartFileGuard`, multi-rotation logging), Python `py_compile` + `ensure_dist.mjs --print-hash` vs `package_release.py` hash-parity checks, and `cargo llvm-cov` summary + `lcov.info` artifact uploads.
- **Frontend Error Forwarding (`log_frontend_error`):** WebView errors, IPC failures, and fatal alerts now forward directly into `.word-gremlin/logs/word-gremlin.log`, and acknowledging a fatal startup alert cleanly exits the app.

## Improved

- **Faster Builds, Modular Chat Drawer & Smaller Initial Panel Bundle:** Upgraded to **Vite 8.4.5** (Rolldown) and **Node 24 LTS** in CI, extracted `RadioDeck` and `WeatherHood` out of `ui/chat.ts` (`1,169` → `644` lines), made `__BUILD_DATE__` deterministic, and lazy-loaded `markdown-it-ts` on first chat render—cutting `panels` from `329.35 kB` (`101.49 kB` gzip) down to `125.97 kB` (`31.99 kB` gzip) with `0` npm audit vulnerabilities.
- **`llama-server` Per-Model & CPU/GPU Tuning:** Added `--jinja`, `--no-warmup`, `-fa on`, `-b 2048`, `-ub 256` (CPU) / `-ub 512` (GPU), physical-core `-t` threading on CPU-only runs, per-model `repeat_penalty` (`1.1` LFM3, `1.05` Qwen2.5, `1.0` Gemma 4 / Granite 4.2), and `enable_thinking: false` on fast non-tool Granite 4.2 / LFM3 requests.
- **WebView Security Hardening:** Disabled `withGlobalTauri` and locked down CSP `connect-src` to `'self' ipc: http://ipc.localhost http://wgs.localhost wgs:` (removing broad `https:` / `http:` XHR/fetch origins).
- **Settings Busy-State Locking & Smooth Skin Swaps:** Grayed out and locked TTS, LLM, and General/Skin sections during active reloads, passed target `scale` inline with `apply-skin`, and hid the mascot canvas while loading frames to eliminate pre-swap stretch.
- **Responsive Async Commands & Deterministic Cleanup:** Moved blocking log-tail, sidecar-stop, and fix-accept work onto `tokio::task::spawn_blocking`, added `CREATE_NO_WINDOW` to Windows registry probes, wired all Tauri listeners/timers/observers through a centralized `DisposableBag`, and added sequence guards (`reqSeq`) to prevent out-of-order async UI updates in Settings.
- **Hardened Python Tooling & Streamlined Docs:** Applied atomic temp-file + `os.replace` writes, `contextlib.closing` SQLite cleanup, `shutil.which` executable resolution (zero `shell=True`), repo-root-anchored `--out-dir` defaults, and consolidated docs (`docs/CONFIGURATION.md`, `docs/WGS_SKIN_BIN_FORMAL_SPEC.md`, `docs/ARCHITECTURE.md`, `docs/REMEDIAL.md`, `docs/ISSUE_PATTERNS.md`).

## Fixed

- **Runtime CSP, Theme Save & Pandora Album Art:** Allowed `http://wgs.localhost` / `wgs:` for `.wgs` skin frame decoding and `http:` for Pandora album art, and fixed `save_theme_color` IPC payload keys (`hueCycle`, `customEnabled`, `hue`, `saturation`, `value`, `cycleSeconds`).
- **Bounded Memory & Network Safety:** Capped `.wgs` Zstd entry decompression at `64 MiB` with strict mmap slice checks, bounded log-tail reads (`read_tail_lines`), enforced explicit HTTP timeouts and body caps on installer/sidecar requests, and added RAII `.part` cleanup on failed downloads.
- **Windows Log Rotation, UTF-8 Safety & IPC Routing:** Closed the active log file handle before renaming in `SizeCappedLogWriter::rotate()` so `5 MiB` rotation never fails with a Windows sharing violation, replaced raw byte-index string slicing with UTF-8-safe `split_once`/`.get`, and fixed the `radio_squelch` event route (`gremlin://main-event`).

## Supported Artifacts & Verification

- **Portable Windows Release:** Built via `python scripts/app_scripts/package_release.py --zip` (`release/WordGremlin-v0.1.4-Portable.zip` + `.sha256` sidecar), bundling `word-gremlin.exe`, `gremlin-mcp-tools.exe`, `gremlin-radio-mcp.exe`, `.wgs` skins, and `dict.db.zst`.
- **Verification Gate:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity`, `cargo test --workspace` (163/163 passing), `npm test` (24/24 passing), `npm run check:ipc` (66/66 matched), and `npm run build`.

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
