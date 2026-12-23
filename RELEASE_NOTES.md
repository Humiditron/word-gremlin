# Word Gremlin v0.1.5 Release Notes

**Word Gremlin v0.1.5** delivers a ground-up refactored codebase (`ui/` + `crates/`) under a strict zero-warning Rust, TypeScript, and Python linting baseline, adds a **Think (local reasoning)** UI toggle with budget control in **Settings → LLM & Models**, and introduces automated Windows portable release builds with SHA-256-verified CI assets.

## New

- **Local LLM Thinking Control in Settings (`Settings → LLM & Models`):** Added a **Think (local reasoning)** checkbox (`llm.thinking_enabled`, default `false`) paired with the **Budget** (`0–2048` tokens) slider. When unchecked, the budget slider locks/grays out, `llama-server` starts with `--reasoning off --reasoning-budget 0`, and local chat requests pass `enable_thinking: false` for faster, lower-latency responses; toggling it on restarts the sidecar with `--reasoning auto` and your configured budget.
- **Automated Windows Portable Release CI (`.github/workflows/release.yml`):** Tag pushes (`v*`) and manual workflow dispatches now download and SHA-256-verify static assets (`dict.db.zst`, `lexicon.fst`, `pocket_tts.zip`, `skins.zip`) from the `assets-v1` release and automatically build and publish `WordGremlin-v0.1.5-Portable.zip` + `.sha256`.
- **Strict Multi-Language Linting & Contributor Gates:** Added repo-root `clippy.toml` (enforcing cognitive complexity, nesting, argument count, function length, and boolean parameter bounds), `pyproject.toml` (Ruff), `biome.json`, `eslint.config.mjs`, Oxlint/Oxfmt, `CONTRIBUTING.md`, `docs/decisions/0001-strict-workspace-clippy-baseline.md`, and formal repo/workspace specs (`SPEC-REPO-001`, `SPEC-WORK-001`).

## Improved

- **Brand-New Refactored Codebase (`ui/` & `crates/`):** Consolidated the Tauri desktop app into `crates/gremlin-app/` alongside `gremlin-protocol`, `gremlin-mcp-tools`, and `gremlin-radio-mcp`, moved frontend sources into `ui/`, refactored Rust, TypeScript, and Python modules into focused, low-complexity helpers, and extracted non-Windows clipboard and hit-test polling loops cleanly.
- **Rust Edition 2024 & Zero-Warning Strict Clippy Workspace:** Upgraded all four crates and `rustfmt.toml` to **Rust Edition 2024** (`unsafe extern "system"`, `if let` chains), pinned `unwrap_used`, `expect_used`, `await_holding_lock`, `large_futures`, `wildcard_imports`, `todo`, and `unimplemented` to `deny` in `[workspace.lints.clippy]`, remediated all 206 strict Clippy findings across `crates/gremlin-app` while keeping all Tauri IPC contracts intact, documented `// SAFETY:` invariants on `unsafe` blocks, and brought all four Rust crates to `0` warnings/errors with `163/163` passing workspace tests.
- **Lighter Git History & Faster Release Builds:** Hosted `.wgs` skin archives as CI release assets (`skins.zip` under `assets-v1`), removed obsolete `create_voice.py` and `scene_pipeline.py` utilities, upgraded GitHub Actions (`checkout@v6`, `setup-node@v7`, `setup-python@v7`), and raised `[profile.release]` `codegen-units` to `16` for faster release compilation.

## Fixed

- **Weather Test Fixture Path & Stale Lint Attributes:** Fixed the relative `config.default.json` path in `crates/gremlin-app/src/commands/weather.rs` after the `crates/` layout move and removed unfulfilled `#[expect(...)]` attributes in `config.rs` and `expressive_tts/math/linalg.rs`.

## Supported Artifacts & Verification

- **Portable Windows Release:** Built via `python scripts/app_scripts/package_release.py --zip` or `.github/workflows/release.yml` (`release/WordGremlin-v0.1.5-Portable.zip` + `.sha256` sidecar), bundling `word-gremlin.exe`, `gremlin-mcp-tools.exe`, `gremlin-radio-mcp.exe`, `.wgs` skins, and `dict.db.zst`.
- **Verification Gate:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity`, `cargo test --workspace` (163/163 passing), `npm test` (24/24 passing), `npm run check:ipc` (66/66 matched), and `npm run build`.

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
