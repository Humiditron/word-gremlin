# How to Filet Mignon — The Word Gremlin Skinning Pipeline

## Plain-Language Summary

Turn concept art (or existing green-screen state clips) into verified `.wgs` desktop pet skins while keeping `work/` strictly compliant with [`SPEC-WORK-001`](specs/SPEC-WORK-001.md) (`v3.0.0`):

1. **New skin authoring (Stages 0–2A):** Scaffold `work/src_skin/<skin_id>/` with `init_skin.py`, generate `masters/master_white.png` + `master_green.png` from `reference/` with `gemini_master.py`, and generate all 8 green-screen state clips into `videos/<state>_green.mp4` with `gemini_video_state.py`.
2. **Automated video-to-skin build (`build_skins.py`, zero args):** Extracts keyframes, runs fresh Agnes two-pass B&W difference matting (`$0.00` free), self-aligns every state via Per-State Frame-1 ECC + global autocrop, clamps alpha (`38/204/1.0`), mirrors clean undithered frames into `work/staged/<skin_id>/sprites/`, and packs + verifies `assets/skins/<skin_id>.wgs` using paired-cell affine CIELAB normalization and 12-bit RGB444 Bayer dithering (`03b_chan_16_b8.json`).
3. **Grandfathered skins:** `kitty` stays directly in `work/staged/kitty/` (and `assets/skins/kitty.wgs`) until its video clips are authored; `build_skins.py` automatically skips skins without `work/src_skin/<id>/videos/`.
4. **Ephemeral QA:** All onion-skin alignment checks, surgical edits, and A/B proofs live under `work/ab_tests/<skin_id>/`.

Every generative CLI supports `--dry-run`, loads API keys strictly from `work/.env` (never shell env vars), and halts on the first error with zero retry loops (`AGENTS.md §2.1`).

## Creating a Brand-New Skin (Stages 0–2A: Reference -> Masters -> Videos)

Run all commands from the repository root (`C:\Users\Matt\Documents\GitHub\word-gremlin`).

### Stage 0 — Scaffold Workspace (`init_skin.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\init_skin.py <skin_id>
```

Drop your concept art or character sheet into `work\src_skin\<skin_id>\reference\`.

### Stage 1 — Cel-Shaded Master (`gemini_master.py`)

Ingests `work\src_skin\<skin_id>\reference\` and generates `masters\master_white.png`, `masters\master_green.png`, and `masters\master_meta.json`:

```powershell
# 1. Dry-run first (0 API calls)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_master.py <skin_id> `
  --ref work\src_skin\<skin_id>\reference\ref.png --image-size 1K --aspect-ratio 9:16 --dry-run

# 2. Live run (remove --dry-run after verifying cost and paths)
```

Visually inspect `masters\master_white.png` and `masters\master_green.png` before moving to Stage 2A.

### Stage 2A — Green-Screen State Clips (`gemini_video_state.py`)

Ingests `work\src_skin\<skin_id>\masters\master_green.png` and generates `720p` green-screen clips into `work\src_skin\<skin_id>\videos\<state>_green.mp4` (plus initial keyframes in `key_color\green\<state>\`):

```powershell
# 1. Dry-run all 8 states (idle, blink, sniff, smug, thinking, casting, fixed, drag)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py <skin_id> --all-states --dry-run

# 2. Live run (or pass --state idle first to test one clip)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py <skin_id> --all-states
```

Before running `build_skins.py`, make sure `work\staged\<skin_id>\` contains `skin.json`, `theme.css`, and `voice\` (`voice_manifest.json` + `*.safetensors` from `pocket-steer`). If `skin.json` isn't there yet, `build_skins.py` still stages all `sprites\` cleanly and skips `.wgs` packing until metadata is ready.

## The Three Master Scripts

### 1. Build Videos -> Staged -> `.wgs` (`build_skins.py`, Zero Args)

```powershell
# 1. Inspect discovered skins & exact pending Agnes API calls (0 API calls)
.\.venv\Scripts\python.exe scripts\app_scripts\build_skins.py --dry-run

# 2. Run the full video-to-skin pipeline with zero arguments
.\.venv\Scripts\python.exe scripts\app_scripts\build_skins.py
```

- **Agnes B&W matting is `$0.00` (free) and resumable by default:** Skips any frame whose `key_color\alphas\<state>\fN.png` already exists (`--skip-existing`). If an error occurs mid-run, fix it and re-run to pick up where it stopped.
- **Exact Frame Picking (`make_contact_sheet.py` + `frame_picks.json`):**
  ```powershell
  # Dump default picks into work\src_skin\<skin>\frame_picks.json + render numbered contact sheets
  .\.venv\Scripts\python.exe scripts\skin_tools\scripts\make_contact_sheet.py --skin gremlin
  # Single state only (or pass --config-only to dump defaults without PNGs)
  .\.venv\Scripts\python.exe scripts\skin_tools\scripts\make_contact_sheet.py --skin gremlin --state drag
  ```
  Open `work\src_skin\<skin>\previews\png\<state>_contact_sheet.png` (**orange** border = smart default, **green** border = custom pick), edit the 0-based frame numbers in `work\src_skin\<skin>\frame_picks.json` (1..=32 frames, any order including repeated indices for ping-pong loops), and re-run `build_skins.py --skin <skin>`. Only the state(s) whose indices changed are re-extracted and re-matted.
- **Clean separation between `frame_picks.json`, `skin.json`, and packed `manifest.json`:**
  - *`work\src_skin\<skin>\frame_picks.json` (authoring input):* Authoritative frame count and exact 0-based indices per state (overrides `STATE_SPECS` defaults when present; omitted states use smart extraction).
  - *`work\staged\<skin>\skin.json` (authoring input, required only at `.wgs` pack time):* Behavioral and identity metadata only — `id`, `name`, `author`, `fps`, `states` (`loop`/`next`), `anchors` (`mascot_origin`, `bubble_offset`, `chat_offset`), and `persona` (`system_prompt`, `voice`, `voice_params`). Do **not** include `schema_version`, `frame_width`, `frame_height`, `sheet`, or `frames`.
  - *`manifest.json` inside `assets\skins\<skin>.wgs` (auto-generated output):* `pack_wgs.py` measures `frame_width`, `frame_height`, and `states.<state>.frames` directly from the staged PNGs at pack time.
- **Useful optional flags:** `--skin cybernetic` (target one skin), `--skip-pack` (stop after updating `work\staged\<skin>\sprites\`), `--pad 16` (autocrop padding), `--force-extract`, `--force-matte`.
- **QA artifacts:** Check `work\ab_tests\<skin>\align\` for Frame-1 Before/After magenta/cyan onion-skins, per-state preview GIFs, and `align_metrics.json`.

### 2. Build & Upload CI Assets (`pack_ci_assets.py` + `upload_ci_assets.ps1`)

```powershell
# Build release\ci-assets\ (skins.zip, dict.db.zst, lexicon.fst, pocket_tts.zip, SHA256SUMS.txt)
.\.venv\Scripts\python.exe scripts\app_scripts\pack_ci_assets.py --skip-quantize

# Preview staged upload list (dry run)
.\scripts\app_scripts\upload_ci_assets.ps1 -DryRun

# Upload to GitHub Release assets-v1 (--clobber)
.\scripts\app_scripts\upload_ci_assets.ps1
```

- **What `--skip-quantize` does:** Skips Pocket TTS GGUF conversion (`model.safetensors` -> `model.q8.gguf` / `model.q4.gguf` via `ptts`) and requires pre-built `.gguf` files already on disk. Pass `--skip-quantize` whenever you are only rebuilding skins or dictionary assets so the script runs fast without checking TTS quantization. Omit it (or pass `--force-quantize`) only when updating Pocket TTS voice checkpoints.

### 3. Build Portable App Release (`package_release.py`)

```powershell
.\.venv\Scripts\python.exe scripts\app_scripts\package_release.py --zip
```

## Individual Tool Recipes (When Needed)

### Standalone Self-Alignment (`align_frames.py --self-align`)

Registers Frame 1 of every state to `idle/f1` via OpenCV affine ECC, applies each state's single rigid premultiplied-alpha warp uniformly to all frames in that state (preserving 100% of in-state pose motion), and applies a morphological global union autocrop to a uniform even `(W, H)` canvas:

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\align_frames.py `
  --skin cybernetic `
  --src-dir work\src_skin\cybernetic\key_color\alphas `
  --output-dir work\src_skin\cybernetic\exports `
  --self-align `
  --all-states
```

### Standalone Pack & Verify (Grandfathered or Re-Staged Skins)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py `
  work\staged\kitty assets\skins\kitty.wgs `
  --preset scripts\skin_tools\presets\03b_chan_16_b8.json

.\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py --verify assets\skins\kitty.wgs
```

### Surgical Single-Frame Edit (`agnes_frame_edit.py`)

Targets only specific broken frames. Use `--white-only` strictly for fast `$0.034` visual proofing; always re-run full two-pass B&W matting (`--backend hybrid` or `--backend banana` without `--white-only`) before promoting any edited frame to `exports/` and `staged/`.

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_frame_edit.py `
  --skin cybernetic --state fixed --frames 4 --backend hybrid `
  --ref work\src_skin\cybernetic\exports\fixed\1.png `
  --prompt "Use Image 1 as the exact base frame. Only repair..." --dry-run
```

### Visual A/B Proof Harness (`test_skin_pipeline.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\test_skin_pipeline.py cybernetic `
  --skip-alpha-clamp --presets 00_norm_only,03b_chan_16_b8 --skip-wgs
```

## Canonical Workspace Layout (`SPEC-WORK-001 v3.0.0`)

| Directory | Purpose |
| :--- | :--- |
| `work/archive/` | Cold backups of retired workspaces (`src_skin_legacy_2026-12-23.zip`) |
| `work/src_skin/<skin_id>/reference/` | Concept art or character sheet (Stage 1 input) |
| `work/src_skin/<skin_id>/masters/` | `master_white.png`, `master_green.png`, `master_meta.json` (Stage 1 output / Stage 2A input) |
| `work/src_skin/<skin_id>/videos/` | Raw 720p green-screen `<state>_green.mp4` clips (Stage 2A output / `build_skins.py` input) |
| `work/src_skin/<skin_id>/frame_picks.json` | Optional per-state exact 0-based frame indices (1..=32; seeded by `make_contact_sheet.py`, authoritative in `build_skins.py`) |
| `work/src_skin/<skin_id>/key_color/{green,white,black,alphas}/` | Extracted green frames (`f1..fN.png` + `.extracted_frames.json`), Agnes `#FFFFFF`/`#000000` passes, and true B&W RGBA mattes |
| `work/src_skin/<skin_id>/previews/{gif,png}/` | Matting preview GIFs, glance strips, and numbered `<state>_contact_sheet.png` pickers |
| `work/src_skin/<skin_id>/exports/<state>/1..N.png` | Auto-aligned, autocropped, clamped, undithered stage masters |
| `work/staged/<skin_id>/` | Pack-ready `skin.json` (behavioral metadata only), `theme.css`, `voice/`, and clean undithered `sprites/<state>/1..N.png` |
| `work/ab_tests/<skin_id>/` | Ephemeral alignment onion-skins, A/B proofs, and surgical edits |
| `assets/skins/<skin_id>.wgs` | Final hot-reloadable `.wgs` v1 binary archive |
