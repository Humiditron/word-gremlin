# Word Gremlin v0.1.1 Release Notes

**Word Gremlin v0.1.1** introduces single-file `.wgs` v1 portable skin archives and completes pre-release Rust safety, concurrency, and observability hardening across the workspace.

## New

- **Portable `.wgs` v1 Skin Archives (`skins/*.wgs`):** Skins (`gremlin`, `kitty`, `sourCherry`, `cybernetic`) are now distributed as single-file, memory-mapped `.wgs` v1 archives served via the `wgs://` custom protocol with strict header, 64-byte alignment, path-traversal, and IEEE CRC-32 validation.
- **CI Supply-Chain & Coverage Gates:** Added `cargo-deny`, `cargo-audit`, and `cargo-llvm-cov` coverage reporting to the CI workflow alongside Windows, Ubuntu, and frontend checks.

## Improved

- **Rust Safety & Style-Guide Compliance:** Eliminated remaining production `.unwrap()` / `.expect()` calls in `.wgs` and Pocket TTS loaders, replaced broad `#[allow(dead_code)]` attributes with scoped `#[expect(dead_code, reason = "...")]` annotations, and standardized module imports across all 41 Rust source files.
- **Structured Logging & Clean Shutdown:** Added structured `tracing` (`stderr`) logging to `gremlin-radio-mcp`, tracked background worker threads (`gremlin-autopaste`, `gremlin-radio-autostart`) for clean exit joining, added immediate `tokio::sync::Notify` wakeup for the sidecar idle reaper, and documented `AppState` lock ordering (`config` → `skins` → `tts`).
- **Documentation Sync:** Updated `README.md`, `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, `docs/FOR_DUMMIES.md`, `docs/SKIN_PIPELINE.md`, `docs/SUPPORTED_MODELS.md`, `RUST_ASSESSMENT.md`, and `TODO.md` for `v0.1.1`.

## Upgrade & Packaging Notes

- **Supported Platforms:** Windows (`x86_64` primary desktop bundle with `word-gremlin.exe`, `gremlin-mcp-tools.exe`, and `gremlin-radio-mcp.exe`), with Linux/macOS CI & release-asset matching.
- **Portable Bundle:** Run `python scripts/app_scripts/package_release.py --zip` to build and verify a clean portable bundle in `release/WordGremlin-Portable/`.

---

## Contributors
- **Humiditron**
- **Gemini**
