# Word Gremlin — Open TODOs

## Fixes

* add the removed space at the last char before paste.
* update tauri-core to v1.92.0 from v1.88.0

## Remaining Follow-Ups & Upstream-Blocked Items

* **Remove `zip` advisory exceptions (`deny.toml`, `.cargo/audit.toml`):** Drop the 8 `RUSTSEC-2026-*` `zip` ignores once upstream `harper-core` upgrades beyond `zip ^8` (`8.6.0`).
* **Unpin git `ptts` dependency (`src-tauri/Cargo.toml`):** Migrate `ptts` (`xn-ptts`) to a published `crates.io` release when available.
* **Enforce CI coverage threshold (`.github/workflows/ci.yml`):** Add a minimum `--fail-under-lines` gate to `cargo-llvm-cov` once baseline coverage is measured.
