# Word Gremlin v0.1.6 Release Notes

**Word Gremlin v0.1.6** switches Pocket TTS model checkpoints to a **GGUF-only (`Q8_0` / `Q4_0`)** format, removes bundled TTS model weights from portable releases to drastically shrink download size, and adds on-demand startup/selection GGUF fetching with live progress reporting.

## New

- **On-Demand Pocket TTS GGUF Downloads (`pocket_tts/download.rs`, `expressive_tts/manifest.rs`):** On boot/startup or when switching between `18m-refl` (`LT`), `100m-v2` (`HQ`), `q8_0`, and `q4_0`, Word Gremlin checks local `.word-gremlin/pocket_tts/` first and downloads only the selected GGUF checkpoint from `assets-v1` (overridable via `WORD_GREMLIN_TTS_ASSETS_URL`), with live `TtsDownloadProgress` UI events, `GGUF` magic-header validation, and atomic `.gguf.part` writes.
- **Automated `q8_0` + `q4_0` GGUF Staging (`scripts/app_scripts/pack_ci_assets.py`):** Automatically builds `model.q8.gguf` and `model.q4.gguf` from local `model.safetensors` via pinned `xn-ptts` (`--force-bf16 --no-mimi-encoder`) with SHA-256 hash-skip (`.gguf_hashes.json`), and stages the 4 standalone `pocket_tts-*.gguf` release assets into `release/ci-assets/` + `SHA256SUMS.txt`.

## Improved

- **Much Smaller Portable Releases:** Portable bundles (`package_release.py`) and `pocket_tts.zip` (`~62.5 MiB`) now contain only metadata, tokenizers, license, and `.safetensors` voice embeddings—no bundled `model.safetensors` or `*.gguf` weights.
- **GGUF-Only Runtime Consistency:** Both Normal and Expressive TTS modes load strictly `q8_0` (`model.q8.gguf`) or `q4_0` (`model.q4.gguf`) GGUF checkpoints without silent fallbacks to raw `model.safetensors` or mismatched quantizations.

## Upgrade Notes

- **Hosting `assets-v1`:** Re-run `python scripts/app_scripts/pack_ci_assets.py` and upload the updated `pocket_tts.zip`, the 4 standalone `pocket_tts-*.gguf` files, and `SHA256SUMS.txt` to the `assets-v1` GitHub Release.
- **`tts.quant` Setting:** Valid values are now `"q8_0"` (default) and `"q4_0"` (`"f32"` has been removed).

## Supported Artifacts & Verification

- **Portable Windows Release:** Built via `python scripts/app_scripts/package_release.py --zip` or `.github/workflows/release.yml` (`release/WordGremlin-v0.1.6-Portable.zip` + `.sha256` sidecar), bundling `word-gremlin.exe`, `gremlin-mcp-tools.exe`, `gremlin-radio-mcp.exe`, `.wgs` skins, `dict.db.zst`, `lexicon.fst`, and Pocket TTS tokenizers/voice embeddings.
- **Verification Gate:** `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (139/139 in `word-gremlin`), and `python -m py_compile` on `pack_ci_assets.py` and `package_release.py`.

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
