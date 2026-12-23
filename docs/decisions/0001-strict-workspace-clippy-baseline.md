# 0001. Strict Workspace Clippy Baseline

- **Status:** Accepted
- **Date:** 2026-12-22

## Context and Problem Statement

Word Gremlin spans four Rust crates (`crates/gremlin-app`, `crates/gremlin-protocol`, `crates/gremlin-mcp-tools`, and `crates/gremlin-radio-mcp`) with Win32 FFI, memory-mapped `.wgs` archives, local SQLite/FST lookup, a lazy `llama.cpp` sidecar, and in-process neural TTS. Without enforced structural limits, complex command handlers and synthesis pipelines drift toward deep nesting, oversized functions, and undocumented `unsafe` blocks.

## Decision

Adopt a repository-root [`clippy.toml`](../../clippy.toml) with strict thresholds and enforce it across all workspace crates alongside `cargo fmt --all -- --check`:

- `cognitive-complexity-threshold = 15`
- `excessive-nesting-threshold = 4`
- `too-many-arguments-threshold = 5`
- `too-many-lines-threshold = 60`
- `max-fn-params-bools = 1`
- `allow-unwrap-in-tests = true` / `allow-expect-in-tests = true`
- `check-private-items = false`

Run Clippy with:

```powershell
cargo clippy --workspace --all-targets -- -D warnings -D clippy::undocumented_unsafe_blocks -D clippy::cognitive_complexity
```

## Consequences

- **Positive:** Keeps core modules (`lexical.rs`, `tts.rs`, `config.rs`, `sidecar/*`, `expressive_tts/*`, `commands/*`) decomposed into small, readable helpers and guarantees every `unsafe` block carries an explicit `// SAFETY:` justification.
- **Negative / Trade-offs:** Large pipelines occasionally require cohesive helper structs or extracted stage functions, while preserving existing Tauri IPC wire contracts (`snake_case` JSON, flat args) and `edition = "2021"`.
