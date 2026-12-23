# How to Filet Mignon — The Word Gremlin Skinning Pipeline

## Plain-Language Summary

*Filet* ("thread" or "strip") + *mignon* ("cute" or "dainty"): this guide walks through turning raw character art into clean, crisp sprite strips and a packed `.wgs` desktop pet skin. You start with reference art, generate a neutral cel-shaded master, animate eight short state clips on a green screen, pull transparent alpha mattes with two-pass black/white difference matting, touch up any wobbly transitions or resized edges with the frame editor, normalize brightness and color across every frame, apply ordered Bayer pixel dithering (`04c_chan_8_b8.json`), and pack everything into a single verified `.wgs` binary archive. Every generative step prints a `--dry-run` receipt before spending a cent, and every cleanup step preserves your `assets/exports/` stage masters untouched.

## Turnkey CLI Recipes (Copy-Paste Ready)

Run all commands from the repository root (`C:\Users\Matt\Documents\GitHub\word-gremlin`).

### Recipe A — Test & Fix a Single Glitchy Frame (`thinking/2.png`, 2 API Calls)

Uses `thinking/1.png` and `thinking/3.png` as neighbor references so Agnes bridges the hand pose cleanly, copies the untouched `thinking` frames (`1`, `3`, `4`) alongside the edited frame into `exports_cleaned\thinking\`, and generates `thinking_cleaned.gif` + `thinking_cleaned_strip.png` for instant visual verification:

```powershell
# 1. Dry-run first (0 API calls — verify model, prompt, and paths)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_frame_edit.py `
  --skin cybernetic `
  --state thinking `
  --frames 2 `
  --ref work\src_skin\cybernetic\assets\exports\thinking\1.png `
  --ref work\src_skin\cybernetic\assets\exports\thinking\3.png `
  --prompt "Smooth out the janky hand movement so it bridges naturally between the first and third reference frames, clean up tonal consistency, and sharpen dark cel-shaded ink outlines and edges." `
  --dry-run

# 2. Live run (2 Agnes API calls)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_frame_edit.py `
  --skin cybernetic `
  --state thinking `
  --frames 2 `
  --ref work\src_skin\cybernetic\assets\exports\thinking\1.png `
  --ref work\src_skin\cybernetic\assets\exports\thinking\3.png `
  --prompt "Smooth out the janky hand movement so it bridges naturally between the first and third reference frames, clean up tonal consistency, and sharpen dark cel-shaded ink outlines and edges."

# 3. Inspect the preview GIF and glance strip
Invoke-Item work\src_skin\cybernetic\assets\previews\gif\thinking_cleaned.gif
Invoke-Item work\src_skin\cybernetic\assets\previews\png\thinking_cleaned_strip.png
```

### Recipe B — Clean One Full State Set (`thinking`, 8 API Calls)

Runs the built-in tonal and edge cleanup (no custom prompt required) across every frame in a single state before committing to all 8 states:

```powershell
# 1. Dry-run first (0 API calls)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_frame_edit.py `
  --skin cybernetic `
  --state thinking `
  --dry-run

# 2. Live run (2 API calls per frame in thinking)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_frame_edit.py `
  --skin cybernetic `
  --state thinking

# 3. Inspect preview
Invoke-Item work\src_skin\cybernetic\assets\previews\gif\thinking_cleaned.gif
```

### Recipe C — Full Turnkey Cleanup -> Normalize -> Bayer `04c` -> Pack & Verify `.wgs`

Cleans all 8 exported states (`assets\exports\` -> `assets\exports_cleaned\`), normalizes brightness/color in CIELAB, applies the standard `04c_chan_8_b8.json` retro Bayer dither, packs `assets\skins\cybernetic.wgs`, and runs integrity verification:

```powershell
$Skin = "cybernetic"
$Py   = ".\.venv\Scripts\python.exe"
$Src  = "work\src_skin\$Skin\assets\exports_cleaned"
$Norm = "work\staged\$Skin\sprites_norm"
$Out  = "work\staged\$Skin\sprites"
$Wgs  = "assets\skins\$Skin.wgs"

# Step 1: Dry-run all 8 states (verify call count & prompt before spending credits)
& $Py scripts\skin_tools\scripts\agnes_frame_edit.py --skin $Skin --all-states --dry-run

# Step 2: Run live Agnes tonal/edge cleanup + B&W matte + exact resize + alpha clamp
& $Py scripts\skin_tools\scripts\agnes_frame_edit.py --skin $Skin --all-states

# Step 3: CIELAB tonal & brightness normalization (anchored to idle frame 0)
& $Py scripts\skin_tools\scripts\normalize_sprites.py $Src $Norm `
  --ref-action idle --ref-frame 0

# Step 4: Ordered Bayer dithering using standard 04c preset (9-bit RGB333, 8x8 Bayer)
& $Py scripts\skin_tools\scripts\bayer_dither.py $Norm $Out `
  --preset scripts\skin_tools\presets\04c_chan_8_b8.json

# Step 5: Pack & verify .wgs archive
& $Py scripts\skin_tools\scripts\pack_wgs.py "work\staged\$Skin" $Wgs
& $Py scripts\skin_tools\scripts\pack_wgs.py --verify $Wgs
```

### Recipe D — Local-Only Post-Process & Pack (Zero API Calls)

Use this when your frames in `assets\exports\` (or `assets\exports_cleaned\`) are already clean and you only want to re-clamp, re-normalize, swap a Bayer preset, and repack `.wgs`:

```powershell
$Skin    = "cybernetic"
$Py      = ".\.venv\Scripts\python.exe"
$Exports = "work\src_skin\$Skin\assets\exports"
$Clamped = "work\staged\$Skin\sprites_clamped"
$Norm    = "work\staged\$Skin\sprites_norm"
$Out     = "work\staged\$Skin\sprites"
$Wgs     = "assets\skins\$Skin.wgs"

& $Py scripts\skin_tools\scripts\alpha_clamp.py $Exports $Clamped --low 38 --high 204 --gamma 1.0
& $Py scripts\skin_tools\scripts\normalize_sprites.py $Clamped $Norm --ref-action idle --ref-frame 0
& $Py scripts\skin_tools\scripts\bayer_dither.py $Norm $Out --preset scripts\skin_tools\presets\04c_chan_8_b8.json
& $Py scripts\skin_tools\scripts\pack_wgs.py "work\staged\$Skin" $Wgs
& $Py scripts\skin_tools\scripts\pack_wgs.py --verify $Wgs
```

## Workspace Layout & Data Flow

All raw creation work lives in gitignored `work/src_skin/<skin_id>/`, final pre-pack staging lives in `work/staged/<skin_id>/`, and packed runtime skins land in `assets/skins/<skin_id>.wgs`.

| Directory | Purpose |
| :--- | :--- |
| `work/src_skin/<skin_id>/reference/` | Input concept art or character sheet |
| `work/src_skin/<skin_id>/masters/` | `master_white.png`, `master_green.png`, `master_meta.json` |
| `work/src_skin/<skin_id>/assets/videos/` | Raw 720p green-screen `.mp4` clips per state |
| `work/src_skin/<skin_id>/assets/key_color/{green,white,black,alphas}/` | Extracted green frames, Agnes B&W passes, and raw alpha mattes |
| `work/src_skin/<skin_id>/assets/exports/<state>/1..N.png` | Resized / GIMP-aligned stage masters (never overwritten by default) |
| `work/src_skin/<skin_id>/assets/edits/<state>/` | Intermediate `white/`, `black/`, `raw_alpha/`, `resized/` from frame editing |
| `work/src_skin/<skin_id>/assets/exports_cleaned/<state>/1..N.png` | Cleaned, exact-size, alpha-clamped frames ready for post-processing |
| `work/staged/<skin_id>/` | Pack-ready `skin.json`, `theme.css`, `voice/`, and `sprites/<state>/1..N.png` |
| `assets/skins/<skin_id>.wgs` | Final hot-reloadable `.wgs` v1 binary archive |

### Required Animation States & Prerequisites

- Every `.wgs` skin must contain all 8 required states with **strictly uniform PNG dimensions** across every frame (for example `574x1024`): `idle`, `blink`, `sniff`, `smug`, `thinking`, `casting`, `fixed`, `drag`.
- Store API keys in `work/.env` (gitignored) or your shell environment: `GEMINI_API_KEY` (Stages 1 & 2A) and `AGNES_API_KEY` (Stages 2B & 4).
- **Confirmation Gate (`AGENTS.md §2.1`):** Always run generative CLIs with `--dry-run` first. Never wrap generative calls in autonomous retry loops.

## Full Stage-by-Stage Reference

### Stage 0 — Scaffold a New Skin Workspace (`init_skin.py`)

```powershell
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\init_skin.py cybernetic
```

Drop your reference artwork into `work\src_skin\cybernetic\reference\`.

### Stage 1 — Generate the Cel-Shaded Master (`gemini_master.py`)

Generates `masters/master_white.png` via Gemini Nano Banana 2.1 (`gemini-nano-banana-2.1`) and derives `masters/master_green.png` (`#00FF00` backdrop) locally:

```powershell
# Dry-run first
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_master.py cybernetic `
  --ref work\src_skin\cybernetic\reference\ref.png `
  --image-size 1K --aspect-ratio 9:16 --dry-run

# Live run
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_master.py cybernetic `
  --ref work\src_skin\cybernetic\reference\ref.png `
  --image-size 1K --aspect-ratio 9:16

# Local-only green master rebuild ($0)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_master.py cybernetic --local-green-only
```

### Stage 2A — Generate Per-State Green-Screen Video Clips (`gemini_video_state.py`)

Generates 720p green-screen `.mp4` clips via Gemini Omni 1.2 Flash (`gemini-omni-1.2-flash`) and extracts smart keyframes into `assets/key_color/green/<state>/f1..fN.png`:

```powershell
# Single state dry-run & live run
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py cybernetic --state idle --dry-run
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py cybernetic --state idle

# All 8 states at once (dry-run first)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py cybernetic --all-states --dry-run

# Re-extract smart keyframes locally without calling Gemini ($0)
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\gemini_video_state.py cybernetic --state thinking --frames 4 --reextract-only
```

### Stage 2B — Initial Agnes Two-Pass B&W Matting (`agnes_bw_matte.py`)

Converts green-screen frames into straight-RGBA sprites (`#FFFFFF` Pass A -> `#000000` Pass B -> `extract.py` difference matte):

```powershell
# Single state dry-run & live run
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_bw_matte.py cybernetic --state idle --dry-run
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_bw_matte.py cybernetic --state idle

# All states under assets/key_color/green/
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\agnes_bw_matte.py cybernetic --all-states
```

Outputs land in `assets/key_color/alphas/<state>/` with animated previews in `assets/previews/gif/<state>.gif` and `assets/previews/png/<state>_strip.png`.

### Stage 3 — GIMP 3 Alignment & Stage Master Export (Optional)

When aligning frames, cropping/centering layer groups, or doing manual touch-ups in GIMP 3, use the bundled plug-ins in `scripts/skin_tools/gimp_plugins/`:

1. `wg-alpha-level-clamp` (`low=38`, `high=204`, `gamma=1.0`) — removes interior semi-opacity and background haze.
2. `wg-autocrop-center-groups` — crops and centers every state group to a uniform canvas (e.g., `574x1024`).
3. `wg-export-layers-by-group` — exports clean stage masters to `work/src_skin/<skin_id>/assets/exports/<state>/1..N.png`.

### Stage 4 — Frame Editing & Export Cleanup (`agnes_frame_edit.py`)

Per selected frame, `agnes_frame_edit.py` runs:
1. **RGBA Flattening** onto solid `#FFFFFF` (prevents transparent edge fringing in Agnes).
2. **Pass A (Agnes Edit + `#FFFFFF`)** with either the built-in tonal/edge cleanup prompt or your custom `--prompt` plus optional repeatable `--ref` images.
3. **Pass B (Agnes `#000000`)** fed directly from Pass A's output bytes.
4. **Two-Pass Alpha Extraction** via `extract.extract_alpha_two_pass`.
5. **Premultiplied-Alpha Exact Resize** back to the exact source frame dimensions (e.g., `574x1024`) with LANCZOS so edges stay halo-free and `pack_wgs.py` IHDR checks always pass.
6. **Alpha Clamping** via `alpha_clamp.clamp_image` (`low=38`, `high=204`, `gamma=1.0`, zeroing RGB where `alpha == 0`).
7. **Non-Destructive Merge & Previews** into `assets/exports_cleaned/<state>/` and `assets/previews/{gif,png}/<state>_cleaned.*`.

See **Recipes A, B, and C** above for copy-paste commands. Pass `--in-place` only if you explicitly want to overwrite `--source-dir` instead of writing to `exports_cleaned/`.

### Stage 5 — Post-Processing & `.wgs` Packing

1. **Alpha Clamp (`alpha_clamp.py`):** Matches GIMP `wg-alpha-level-clamp` (`--low 38 --high 204 --gamma 1.0`, zeroing RGB where `alpha == 0`).
2. **CIELAB Normalization (`normalize_sprites.py`):** Aligns per-frame luminance and chroma against `--ref-action idle --ref-frame 0` while ignoring action flashes via grid-cell $\Delta E$ filtering.
3. **Ordered Bayer Dithering (`bayer_dither.py`):** Standard preset is **`scripts\skin_tools\presets\04c_chan_8_b8.json`** (`04c — Channel 8/8/8 (8x8 Retro)`: 9-bit RGB333 `8/8/8`, `8x8` Bayer matrix, `0.95` strength, `linear_light: false`, `alpha_mode: preserve`).
4. **Pack & Verify (`pack_wgs.py`):** Validates all 8 states, uniform PNG IHDR geometry, safe `theme.css`, manifest schema v2, 64-byte aligned `voice/` safetensors, Zstd compression, and EOF CRC-32 checksums. You can also pass `--frames-dir <path>` to pack from an alternate sprite folder without touching `work/staged/<skin>/sprites/`.

### Stage 6 — Visual A/B Matrix QA (`test_skin_pipeline.py`)

Generates side-by-side normalized frames, alignment-proof GIFs, and preset comparison matrices under `work/ab_tests/<skin_id>/`:

```powershell
# Run full preset matrix on staged cybernetic skin
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\test_skin_pipeline.py cybernetic

# Test only specific presets (e.g. norm-only vs 04c) without packing .wgs
.\.venv\Scripts\python.exe scripts\skin_tools\scripts\test_skin_pipeline.py cybernetic `
  --presets 00_norm_only,04c_chan_8_b8 --skip-wgs
```

## Troubleshooting & Guardrails

- **IHDR dimension mismatch in `pack_wgs.py`:** Every frame across all 8 states must share the exact same `(width, height)`. `agnes_frame_edit.py` locks every edited frame back to its source frame's exact dimensions automatically.
- **Dark fringes after resizing RGBA:** Never resize straight-RGBA with naive Pillow `.resize()` before clamping. `agnes_frame_edit.py` uses premultiplied-alpha LANCZOS followed by `alpha_clamp` (`zero_rgb_when_transparent=True`).
- **API error mid-run:** `agnes_frame_edit.py` halts immediately on the first HTTP or API error without retrying. Because it never wipes existing files, you can resume from the remaining `--state` / `--frames` once the issue is resolved.
