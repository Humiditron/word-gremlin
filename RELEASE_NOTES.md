# Word Gremlin v0.1.6 Release Notes

**Word Gremlin v0.1.6** switches Pocket TTS to **GGUF-only (`Q8_0` / `Q4_0`)** on-demand model downloads, ships a zero-arg video-to-skin build pipeline with clickable 3× animation previews in Settings, completes a full-stack 18-pillar code audit across Rust, TypeScript, and Python, and introduces the paired `REM-SPEC-001` operator handbook.

For exhaustive technical changes, see [`CHANGELOG.md`](CHANGELOG.md#016---2026-12-23).

## New

- **On-Demand Pocket TTS GGUF Downloads:** On startup or when switching between `18m-refl` (`LT`), `100m-v2` (`HQ`), `q8_0`, and `q4_0`, Word Gremlin fetches only the selected GGUF checkpoint from `assets-v1` (with live download progress, `GGUF` magic-header validation, and atomic `.gguf.part` writes).
- **Zero-Arg Video-to-Skin Pipeline & ECC Self-Alignment:** `scripts/app_scripts/build_skins.py` automates keyframe extraction, resumable Agnes B&W matting, per-state Frame-1 ECC self-alignment (`align_frames.py --self-align`), alpha clamping, 12-bit RGB444 Bayer dithering, and `.wgs` packing.
- **Clickable 3× Action Demo Labels:** Clicking any animation speed label in **Settings → Animation Speeds** previews that mascot action three times before returning to `idle`.
- **Illustrated `REM-SPEC-001` Operator Handbook:** Added [`docs/REMEDIAL.html`](docs/REMEDIAL.html) (zero-JS visual companion with 3 inline SVG diagrams) paired 1:1 with [`docs/REMEDIAL.md`](docs/REMEDIAL.md).

## Improved

- **Much Smaller Portable Releases:** Portable bundles and `pocket_tts.zip` (`~62.5 MiB`) now contain only metadata, tokenizers, license, and `.safetensors` voice embeddings—no bundled `model.safetensors` or `*.gguf` weights.
- **Full-Stack Quality & Lifecycle Hardening:** Resolved all new Clippy ratchets, 200 strict TypeScript boolean-expression diagnostics, and Python 3.14 boundary-parsing/timeout checks across the workspace, and tracked background async `JoinHandle`s in `AppState` for clean shutdown.
- **Single-Source-of-Truth Documentation:** Deduplicated overlapping docs across `README.md`, `CONTRIBUTING.md`, `AGENTS.md`, `docs/`, and `.agents/`.

## Upgrade Notes

- **Hosting `assets-v1`:** Run `python scripts/app_scripts/pack_ci_assets.py` (or `--skip-quantize` when only updating skins/dictionary) and upload via `.\scripts\app_scripts\upload_ci_assets.ps1`.
- **`tts.quant` Setting:** Valid values are strictly `"q8_0"` (default) and `"q4_0"` (`"f32"` has been removed).

## Supported Artifacts & Verification

- **Portable Windows Release:** Built via `python scripts/app_scripts/package_release.py --zip` or `.github/workflows/release.yml` (`release/WordGremlin-v0.1.6-Portable.zip` + `.sha256` sidecar).
- **Verified Local Gates:** Rust (`cargo fmt`, `clippy -D warnings`, `170/170` tests), TypeScript (`biome`, `oxlint`, `tsc --noEmit`, `eslint`, `vite build`, `24/24` tests, `66/66` IPC commands), and Python (`ruff`, `ty`, `pyright`, `27/27` tests).

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
