# Contributing to Word Gremlin

Thanks for contributing to **Word Gremlin**. This guide covers local setup, required verification gates, and our review rubric.

## Prerequisites

- **Rust `1.92+`** (Edition 2024: `rustc`, `cargo`, `rustfmt`, `clippy`)
- **Node.js `24 LTS`** (`node`, `npm`)
- **Python `3.14+`** (with `ruff`, `ty`, and `pytest` for dictionary generation, asset packing, release scripts, and tests)

See [README.md](README.md#prerequisites--first-time-setup) for first-time asset setup and [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for module layout and invariants.

## Local Development

```powershell
npm install
python scripts/app_scripts/build_dict_db.py --out-dir assets
cargo build --workspace
npm run tauri dev
```

## Required Local Gates

Run these checks before opening or updating a pull request (on Windows PowerShell 5.1, use `;` instead of `&&` when chaining commands on one line):

```powershell
# Rust formatting, strict Clippy (clippy.toml thresholds), and tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity
cargo test --workspace

# TypeScript unit tests, IPC parity, linting (Biome + Oxlint + ESLint), and production bundle
npm test
npm run check:ipc
npm run lint
npm run build

# Python linting, formatting, type-checking, and unit tests
ruff check scripts tests/python
ruff format --check scripts tests/python
ty check scripts tests/python
pytest tests/python
```

All four workspace crates (`word-gremlin`, `gremlin-protocol`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) enforce the thresholds in [`clippy.toml`](clippy.toml):
- `cognitive-complexity-threshold = 15`
- `excessive-nesting-threshold = 4`
- `too-many-arguments-threshold = 5`
- `too-many-lines-threshold = 60`
- `max-fn-params-bools = 1`
- Every `unsafe` block must include a `// SAFETY:` justification.

Run `npm run check:ipc` whenever adding, renaming, or removing Tauri IPC commands so `ui/` `invoke()` targets stay in lockstep with `generate_handler![]`.

## Architectural & Asset Guardrails

- **Zero telemetry:** Keep Tier 1/2 lexical checks and Pocket TTS strictly local; gate any new network calls behind explicit opt-in configuration (e.g., `mcp.allow_web` / `--allow-web`).
- **Frontend stack:** Keep `ui/` in Vanilla TypeScript + HTML5 Canvas + CSS styled via `--gremlin-*` theme variables with `withGlobalTauri: false`.
- **Dynamic MCP prompts:** Do not hardcode MCP tool lists inside `.wgs` skin manifests; active tools are injected dynamically at runtime.
- **Architectural decisions:** Record significant, lasting architectural trade-offs as numbered MADR records in [`docs/decisions/`](docs/decisions/). Never rewrite accepted ADRs—supersede them with a new numbered record.

## Code Review Rubric (Conventional Comments)

To keep reviews clear and actionable, prefix review comments with a [Conventional Comments](https://conventionalcomments.org/) label and optional `(blocking)` / `(non-blocking)` decoration:

- **`praise:`** Highlight a solid pattern or clean fix.
- **`nitpick:`** Minor style or phrasing preference (always non-blocking).
- **`suggestion:`** Concrete improvement with rationale.
- **`issue:`** Bug, regression, safety gap, or contract violation (typically blocking).
- **`question:`** Clarification needed before approving.
- **`thought:`** Non-blocking idea for future work.
- **`chore:`** Small follow-up task (docs, formatting, cleanup).

## License

By contributing, you agree that your contributions will be licensed under the [MIT License](LICENSE).
