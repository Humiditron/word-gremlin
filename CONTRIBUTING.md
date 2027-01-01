# Contributing to Word Gremlin

Thanks for contributing to **Word Gremlin**. This guide owns toolchain prerequisites, the canonical local verification gates, and our code review rubric.

- **First-time setup & dev commands:** [README.md](README.md#prerequisites--first-time-setup) (or [docs/REMEDIAL.md](docs/REMEDIAL.md) for step-by-step Windows onboarding)
- **System architecture, repo layout & engineering guardrails:** [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- **Agent operational rules & asset gates:** [AGENTS.md](AGENTS.md)

## Prerequisites

- **Rust `1.92+`** (Edition 2024: `rustc`, `cargo`, `rustfmt`, `clippy`)
- **Node.js `24 LTS`** (`node`, `npm`)
- **Python `3.14+`** (with `ruff`, `ty`, `pyright`, and `pytest` for dictionary generation, asset packing, release scripts, and tests)

## Required Local Gates

Run these checks before opening or updating a pull request (on Windows PowerShell 5.1, use `;` instead of `&&` when chaining commands on one line):

```powershell
# Rust formatting, strict Clippy, unit tests, and doctests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity
cargo test --workspace
cargo test --workspace --doc

# TypeScript unit tests, IPC parity, linting (Biome + Oxlint + ESLint), and production bundle
npm test
npm run check:ipc
npm run lint
npm run build

# Python linting, formatting, dual type-checking, and unit tests
ruff check scripts tests/python
ruff format --check scripts tests/python
ty check scripts tests/python
pyright
pytest tests/python
```

### Lint & Contract Baselines

- **Rust (`Cargo.toml`, `clippy.toml`):** All six workspace crates enforce the complexity/size thresholds recorded in [`clippy.toml`](clippy.toml) and [ADR 0001](docs/decisions/0001-strict-workspace-clippy-baseline.md), workspace lint ratchets (`multiple_unsafe_ops_per_block`, `clone_on_ref_ptr`, `wildcard_enum_match_arm`), `#![forbid(unsafe_code)]` + `#![deny(clippy::indexing_slicing)]` on `gremlin-protocol`, `gremlin-mcp-tools`, `gremlin-radio-mcp`, `wg-gec-worker`, and `soli-bench` (`allow-indexing-slicing-in-tests = true`), and `// SAFETY:` justifications on every `unsafe` block.
- **TypeScript (`tsconfig.json`, `biome.json`, `eslint.config.mjs`):** Strict-Plus compiler flags paired with Vite `8.4.6`, Biome, Oxlint, and type-aware ESLint (`@typescript-eslint/strict-boolean-expressions`, `@typescript-eslint/no-explicit-any`, and `@typescript-eslint/no-unused-vars` enforced as `"error"`). Run `npm run check:ipc` whenever adding, renaming, or removing Tauri IPC commands so `ui/` `invoke()` targets stay in lockstep with `generate_handler![]`.
- **Python (`pyproject.toml`):** Ruff (`target-version = "py314"`, Google docstrings, LF endings), `ty`, and `pyright` across `scripts/` and `tests/python/`.
- **File Headers:** All first-party Rust (excluding vendored `pocket_tts`), TypeScript, and Python source files carry a standard 54-character ASCII title block (`File`, `Abstract`, `Date`, `Author`, `License: MIT`, LF endings).
- **Architectural decisions:** Record significant, lasting architectural trade-offs as numbered MADR records in [`docs/decisions/`](docs/decisions/). Never rewrite accepted ADRs—supersede them with a new numbered record.

## From-Scratch Asset Build & Release Workflow

### One-Time Git Hook Setup

Activate the versioned `.githooks/pre-push` hook once per clone so pushing any `v*` release tag automatically packs `release/ci-assets/` and uploads to `assets-v1` when `assets.sha256` changes (normal branch pushes exit immediately):

```powershell
git config core.hooksPath .githooks
```

### Rebuilding Dictionary & FST Assets (`lexicon.fst` + `phonetic.fst`)

```powershell
# Fast path: recompile both FSTs from existing assets/dict.db
cargo run --release --manifest-path crates/gremlin-app/Cargo.toml --bin build_lexicon_fst -- --db assets/dict.db --out assets/lexicon.fst --phonetic-out assets/phonetic.fst

# Full from-scratch rebuild: rebuild dict.db, dict.db.zst, lexicon.fst, and phonetic.fst from Kaikki
.\.venv\Scripts\python.exe scripts/app_scripts/build_dict_db.py

# Rebuild skins (only when source art changes) and frontend bundle
.\.venv\Scripts\python.exe scripts/app_scripts/build_skins.py
npm ci
npm run build
```

### Cutting a Release (`dev` → `main` → `vX.Y.Z`)

From a clean `dev` branch, run `cut_release.ps1` to bump the version across all manifests + `Cargo.lock`, push `dev`, merge into `main`, sync changed CI assets to `assets-v1`, tag `main` HEAD, push `main` + tag (triggering `.github/workflows/release.yml`), and leave `HEAD` on `main`:

```powershell
# Dry-run preview (no git mutations or uploads)
.\scripts\app_scripts\cut_release.ps1 -Target patch -DryRun

# Real release (patch | minor | major | explicit X.Y.Z)
.\scripts\app_scripts\cut_release.ps1 -Target patch
```

Manual CI asset staging/upload (or skipping the pre-push hook for a one-off tag push):

```powershell
# Turnkey pack + upload only when assets.sha256 changed (add -SyncRankerModels to refresh ONNX repos)
.\scripts\app_scripts\upload_ci_assets.ps1 -Pack -IfChanged

# Or stage locally without uploading (add --sync-ranker-models to fetch/update assets/ranker_models/)
.\.venv\Scripts\python.exe scripts/app_scripts/pack_ci_assets.py

# Bypass pre-push hook on a single push if needed:
git push --no-verify origin vX.Y.Z
```

## Code Review Rubric (Conventional Comments)

Prefix review comments with a [Conventional Comments](https://conventionalcomments.org/) label and optional `(blocking)` / `(non-blocking)` decoration:

- **`praise:`** Highlight a solid pattern or clean fix.
- **`nitpick:`** Minor style or phrasing preference (always non-blocking).
- **`suggestion:`** Concrete improvement with rationale.
- **`issue:`** Bug, regression, safety gap, or contract violation (typically blocking).
- **`question:`** Clarification needed before approving.
- **`thought:`** Non-blocking idea for future work.
- **`chore:`** Small follow-up task (docs, formatting, cleanup).

## License

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
