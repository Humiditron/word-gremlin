# How to Filet Mignon — The Word Gremlin Skinning Pipeline

## Plain-Language Summary

Turn raw character art into a verified `.wgs` desktop pet skin while keeping `work/` strictly compliant with [`SPEC-WORK-001`](specs/SPEC-WORK-001.md):

1. Author masters, videos, and B&W mattes under `work/src_skin/<skin_id>/`.
2. Export clean, aligned, undithered `1..N.png` frames to `work/src_skin/<skin_id>/assets/exports/<state>/` and copy them to `work/staged/<skin_id>/sprites/<state>/`.
3. Keep all ephemeral edits, proofs, alignment QA, and pre-pack scratch under `work/ab_tests/<skin_id>/`.
4. Normalize (paired-cell affine CIELAB), apply 12-bit ordered Bayer dithering (`03b_chan_16_b8.json`), and pack directly to `assets/skins/<skin_id>.wgs`.

Every generative CLI prints a `--dry-run` receipt before spending credits, loads keys strictly from `work/.env` (never shell env vars), and halts on the first error without retrying (`AGENTS.md §2.1`).

---

## Turnkey CLI Recipes (Copy-Paste Ready)

Run all commands from the repository root (`C:\Users\Matt\Documents\GitHub\word-gremlin`).

### Recipe A — Surgical Single-Frame Edit (`agnes_frame_edit.py`)

Targets only the specific frame(s) that need an anatomy or detail fix. Outputs and intermediates land in `work\ab_tests\<skin>\` (`edits_out\`, `edits_work\`, `previews\`), leaving `assets\exports\` untouched. Pass `--white-only` to proof Pass A (`$0.034` at `1K`) before matting.

```powershell
# 1. Dry-run first (0 API calls)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_frame_edit.py `
  --skin cybernetic `
  --state fixed `
  --frames 4 `
  --backend banana `
  --white-only `
  --ref work\src_skin\cybernetic\assets\exports\fixed\1.png `
  --prompt "Use Image 1 as the exact base frame. Only repair the neck collar and upper chest plate directly under the chin so the armor plating, seam lines, and shading match Image 2 cleanly. Do not change the head, face, eyes, expression, hair, pose, arms, hands, lower torso, waist cables, framing, or colors anywhere else. Place on a solid pure white hex 0xFFFFFF background." `
  --dry-run

# 2. Live run (remove --dry-run after verifying cost and paths)
```

- **Prompting rule:** Name only the exact region and target geometry to change. Never use catch-all prompts mentioning glow, limbs, or eyes across unrelated states.
- **Promote when approved:** Copy verified frames into `work\src_skin\<skin>\assets\exports\<state>\` and `work\staged\<skin>\sprites\<state>\`.

### Recipe B — Mathematical Auto-Alignment & Onion-Skin QA (`align_frames.py`)

Locks drifted or freshly matted frames (`RGBA` or white-background proofs) to hand-tuned `assets\exports\` geometry using silhouette bounding-box initialization + OpenCV affine ECC registration (`$0.00`). Writes aligned frames to `work\ab_tests\<skin>\aligned\` and magenta/cyan onion-skin QA strips & GIFs to `work\ab_tests\<skin>\align\`.

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\align_frames.py `
  --skin cybernetic `
  --src-dir work\src_skin\cybernetic\assets\key_color\alphas `
  --all-states `
  --keep-ref-names
```

### Recipe C — Single-Command Pack, Verify & Release (`$0.00`, Zero Extra Dirs)

Reads clean undithered frames from `work\staged\<skin>\sprites\`, runs `normalize_sprites.py` + `bayer_dither.py` inside an auto-cleaned OS temp directory, and writes directly to `assets\skins\<skin>.wgs`:

```powershell
# 1. Normalize + Bayer 03b (12-bit 16/16/16 8x8) + pack into assets/skins/ (zero leftover dirs in work/)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py `
  work\staged\cybernetic assets\skins\cybernetic.wgs `
  --preset scripts\skin_tools\presets\03b_chan_16_b8.json

# 2. Verify archive integrity (CRC-32, IHDR, manifest, alignment)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py `
  --verify assets\skins\cybernetic.wgs

# 3. Publish updated skins.zip to GitHub Release assets-v1 (for CI & tagged releases)
.\.venv\Scripts\python.exe scripts\app_scripts\pack_ci_assets.py --skip-quantize
gh release upload assets-v1 release\ci-assets\skins.zip release\ci-assets\SHA256SUMS.txt --clobber

# 4. Or build a local portable release zip
.\.venv\Scripts\python.exe scripts\app_scripts\package_release.py --zip
```

#### Batch Rebuild & Upload All Staged Skins (`work\staged\*`)

Recompiles every skin under `work\staged\`, verifies each `.wgs`, rebuilds `release\ci-assets\skins.zip` + `SHA256SUMS.txt`, and uploads to `assets-v1` in one shot:

```powershell
$ErrorActionPreference = "Stop"
$py     = ".\.venv\Scripts\python.exe"
$preset = "scripts\skin_tools\presets\03b_chan_16_b8.json"

foreach ($s in (Get-ChildItem -Directory "work\staged" | Sort-Object Name)) {
    $outWgs = "assets\skins\$($s.Name).wgs"
    & $py scripts\skin_tools\scripts\pack_wgs.py $s.FullName $outWgs --preset $preset
    if ($LASTEXITCODE -ne 0) { throw "pack_wgs failed for $($s.Name)" }
    & $py scripts\skin_tools\scripts\pack_wgs.py --verify $outWgs
    if ($LASTEXITCODE -ne 0) { throw "verify failed for $($s.Name)" }
}

& $py scripts\app_scripts\pack_ci_assets.py --skip-quantize
if ($LASTEXITCODE -ne 0) { throw "pack_ci_assets failed" }

gh release upload assets-v1 "release\ci-assets\skins.zip" "release\ci-assets\SHA256SUMS.txt" --clobber
```

### Recipe D — Visual A/B Proof Harness (`test_skin_pipeline.py`)

Generates side-by-side normalized frames, alignment-proof GIFs, and preset comparison matrices under `work\ab_tests\<skin>\` from the clean undithered frames in `work\staged\<skin>\sprites\`:

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\test_skin_pipeline.py cybernetic `
  --skip-alpha-clamp --presets 00_norm_only,03b_chan_16_b8 --skip-wgs
```

---

## Canonical Workspace Layout (`SPEC-WORK-001`)

| Directory | Purpose |
| :--- | :--- |
| `work/src_skin/<skin_id>/reference/` | Input concept art or character sheet |
| `work/src_skin/<skin_id>/masters/` | `master_white.png`, `master_green.png`, `master_meta.json` |
| `work/src_skin/<skin_id>/gimp/` | Manual GIMP 3 `.xcf` project files |
| `work/src_skin/<skin_id>/assets/videos/` | Raw 720p green-screen `.mp4` clips per state |
| `work/src_skin/<skin_id>/assets/key_color/{green,white,black,alphas}/` | Extracted green frames, B&W passes, and raw alpha mattes (`f1..fN.png`) |
| `work/src_skin/<skin_id>/assets/previews/{gif,png}/` | Stage 2B/3 matting preview GIFs and glance strips |
| `work/src_skin/<skin_id>/assets/exports/<state>/1..N.png` | Clean, aligned, undithered stage masters |
| `work/staged/<skin_id>/` | Pack-ready `skin.json`, `theme.css`, `voice/`, and clean undithered `sprites/<state>/1..N.png` |
| `work/ab_tests/<skin_id>/` | Ephemeral QA, `agnes_frame_edit.py` edits/proofs, `align_frames.py` outputs, and pre-pack scratch |
| `assets/skins/<skin_id>.wgs` | Final hot-reloadable `.wgs` v1 binary archive |

### Required Animation States & Prerequisites

- Every `.wgs` skin requires all 8 states with **strictly uniform PNG dimensions** across every frame (e.g. `574x1024`): `idle`, `blink`, `sniff`, `smug`, `thinking`, `casting`, `fixed`, `drag`.
- Store API keys in `work/.env` (gitignored): `GEMINI_API_KEY` and `AGNES_API_KEY`.

---

## Full Stage-by-Stage Reference

### Stage 0 — Scaffold Workspace (`init_skin.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\init_skin.py cybernetic
```

Drop reference art into `work\src_skin\cybernetic\reference\`.

### Stage 1 — Cel-Shaded Master (`gemini_master.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_master.py cybernetic `
  --ref work\src_skin\cybernetic\reference\ref.png --image-size 1K --aspect-ratio 9:16 --dry-run
```

### Stage 2A — Green-Screen State Clips (`gemini_video_state.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py cybernetic --all-states --dry-run
```

### Stage 2B — Two-Pass B&W Matting (`agnes_bw_matte.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_bw_matte.py cybernetic --all-states --dry-run
```

Outputs land in `assets/key_color/alphas/<state>/` with previews in `assets/previews/{gif,png}/`.

### Stage 3 — Alignment & Export (GIMP 3 or `align_frames.py`)

- Use `scripts/skin_tools/gimp_plugins/` (`wg-alpha-level-clamp`, `wg-autocrop-center-groups`, `wg-export-layers-by-group`) to establish hand-tuned `assets/exports/<state>/1..N.png`.
- Use `alpha_clamp.py` (`--low 38 --high 204 --gamma 1.0`) + `align_frames.py` to mathematically re-clamp and lock updated `alphas/` or edited frames to `assets/exports/` with zero geometric drift.

### Stage 4 — Surgical Frame Editing (`agnes_frame_edit.py`)

- `--backend hybrid` (default): `gemini-nano-banana-2.1` Pass A + `agnes-image-2.5-flash` Pass B.
- `--backend banana`: Nano Banana 2.1 for both passes (`GEMINI_API_KEY` only).
- `--white-only`: Pass A (`#FFFFFF`) only for fast visual proofing (`$0.034/frame` at `1K`).
- `--ref <path>` / `--ref-dir <dir>`: explicit `Image 2+` visual references.
- `--skip-existing`: resumes cleanly without overwriting already-edited files in `--output-dir`.

### Stage 5 — Post-Process, Pack & Verify

Run **Recipe C** (`pack_wgs.py --preset scripts\skin_tools\presets\03b_chan_16_b8.json` -> `pack_wgs.py --verify`) and **Recipe D** (`test_skin_pipeline.py`) for visual QA.

---

## Troubleshooting & Guardrails

- **IHDR dimension mismatch in `pack_wgs.py`:** Every frame across all 8 states must share exact `(width, height)`. Both `agnes_frame_edit.py` and `align_frames.py` lock outputs to exact reference dimensions.
- **Double-dithering in `test_skin_pipeline.py`:** Never overwrite `work/staged/<skin>/sprites/` with Bayer-dithered frames; always pack with `pack_wgs.py --preset` so normalization and dithering run inside an auto-cleaned OS temp directory.
- **API error mid-run:** Scripts halt immediately on the first HTTP/API error without retrying. Resume with `--skip-existing` after resolving the issue.
