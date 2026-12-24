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

- **Rust (`Cargo.toml`, `clippy.toml`):** All four workspace crates enforce the complexity/size thresholds recorded in [`clippy.toml`](clippy.toml) and [ADR 0001](docs/decisions/0001-strict-workspace-clippy-baseline.md), workspace lint ratchets (`multiple_unsafe_ops_per_block`, `clone_on_ref_ptr`, `wildcard_enum_match_arm`), and `// SAFETY:` justifications on every `unsafe` block.
- **TypeScript (`tsconfig.json`, `biome.json`, `eslint.config.mjs`):** Strict-Plus compiler flags paired with Biome, Oxlint, and type-aware ESLint (including `@typescript-eslint/strict-boolean-expressions`). Run `npm run check:ipc` whenever adding, renaming, or removing Tauri IPC commands so `ui/` `invoke()` targets stay in lockstep with `generate_handler![]`.
- **Python (`pyproject.toml`):** Ruff (`target-version = "py314"`, Google docstrings), `ty`, and `pyright` across `scripts/` and `tests/python/`.
- **Architectural decisions:** Record significant, lasting architectural trade-offs as numbered MADR records in [`docs/decisions/`](docs/decisions/). Never rewrite accepted ADRs—supersede them with a new numbered record.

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
