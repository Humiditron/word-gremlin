# Word Gremlin — Authoring Tools & GIMP Plug-ins

This directory contains the **git-tracked** asset-authoring scripts (`scripts/skin_tools/scripts/`) and GIMP 3 plug-ins (`scripts/skin_tools/gimp_plugins/`) used to produce Word Gremlin pixel-art skins and custom Pocket TTS voice tensors.

Generated workspaces, intermediate frames, videos, and API keys stay isolated inside the **gitignored** `work/` directory (`work/.env`, `work/src_skin/<skin_id>/`, `work/src_splash/`, `work/staged/<skin_id>/`; see [`docs/specs/SPEC-WORK-001.md`](../../docs/specs/SPEC-WORK-001.md)).

---

## Directory Layout

```text
scripts/skin_tools/
├── README.md
├── scripts/
│   ├── init_skin.py                # Stage 0: Scaffold work/src_skin/<skin_id>/
│   ├── gemini_master.py            # Stage 1: Generate Cel-Shaded Master + local green-screen rig
│   ├── gemini_video_state.py       # Stage 2A: Generate 720p green-screen clips + extract frames
│   ├── agnes_bw_matte.py           # Stage 2B/3: Agnes 1K B&W passes + extract.py + GIF/strip preview
│   ├── extract.py                  # Standalone two-pass White/Black difference matte -> RGBA PNG
│   ├── alpha_clamp.py                  # Post-GIMP Step 0: Clamp alpha haze & solidify interior body
│   ├── normalize_sprites.py            # Post-GIMP Step 1: CIELAB color/brightness normalization
│   ├── bayer_dither.py                 # Post-GIMP Step 2: Ordered Bayer dithering (channel or palette)
│   ├── pack_wgs.py                     # Post-GIMP Step 3: Validate & pack .wgs binary skin archive
│   ├── test_skin_pipeline.py           # A/B/C/D test harness (norm proof, alignment GIFs, Bayer matrix)
│   ├── scene_pipeline.py               # Optional: normalize exported frames & stitch <action>.png
│   └── create_voice.py                 # Export Kyutai Pocket TTS v4.0 .safetensors voice tensor
├── presets/                            # Versioned Bayer JSON test presets (00..10)
└── gimp_plugins/
    ├── install_gimp_plugins.py         # Installer for all 3 GIMP 3.2 Python plug-ins
    ├── wg-alpha-level-clamp/           # Alpha cleanup (remove haze / snap interior alpha)
    ├── wg-autocrop-center-groups/      # Autocrop & center frames across group layers
    └── wg-export-layers-by-group/      # Batch-export numbered PNGs per action group
```

---

## Quick Reference

| Tool | Stage / Domain | Purpose |
| :--- | :--- | :--- |
| [init_skin.py](scripts/init_skin.py) | Stage 0 (Skin) | Scaffolds `work/src_skin/<skin_id>/` folder structure |
| [gemini_master.py](scripts/gemini_master.py) | Stage 1 (Skin) | Generates `master_white.png` (`gemini-nano-banana-2.1`) & local `master_green.png` |
| [gemini_video_state.py](scripts/gemini_video_state.py) | Stage 2A (Skin) | Generates `720p` green-screen state videos (`gemini-omni-1.2-flash`) & extracts frames |
| [agnes_bw_matte.py](scripts/agnes_bw_matte.py) | Stage 2B/3 (Skin) | Runs Agnes `1K` `#FFFFFF`/`#000000` passes, mattes via `extract.py`, builds GIFs |
| [extract.py](scripts/extract.py) | Matting Utility | Computes straight RGBA PNG from White-bg + Black-bg image pair |
| [alpha_clamp.py](scripts/alpha_clamp.py) | Post-GIMP Step 0 | Clamps alpha haze (`<=38 -> 0`) and solidifies interior body (`>=204 -> 255`) |
| [normalize_sprites.py](scripts/normalize_sprites.py) | Post-GIMP Step 1 | CIELAB color, brightness, and hue normalization across action frames |
| [bayer_dither.py](scripts/bayer_dither.py) | Post-GIMP Step 2 | Ordered Bayer dithering (`--mode channel` or `--mode palette`) |
| [pack_wgs.py](scripts/pack_wgs.py) | Post-GIMP Step 3 | Validates, optimizes, and packs `.wgs` binary skin archive (`--verify`) |
| [test_skin_pipeline.py](scripts/test_skin_pipeline.py) | QA / A/B/C/D | Runs alpha clamp, normalization, alignment proof GIFs, and JSON Bayer presets (`--presets`) into `work/ab_tests/<skin>/` |
| [scene_pipeline.py](scripts/scene_pipeline.py) | Optional Utility | Normalizes exported frame names and stitches horizontal `<action>.png` sheets |
| [create_voice.py](scripts/create_voice.py) | Voice (TTS) | Exports `.safetensors` voice embeddings for Pocket TTS v4.0 (`--skin` or `--output`) |
| [install_gimp_plugins.py](gimp_plugins/install_gimp_plugins.py) | Stage 4 (GIMP 3) | Installs all 3 Word Gremlin plug-ins into `%APPDATA%\GIMP\3.2\plug-ins` |

---

## Prerequisites & Environment

* **Python 3** with `pillow` and `numpy` (plus `google-genai` / `requests` for generative skin scripts).
* **`ffmpeg` & `ffprobe`** on `PATH` (for frame extraction in `gemini_video_state.py`).
* **`uvx`** on `PATH` (used by `create_voice.py` to run `pocket-tts export-voice` / `generate`).
* **`work/.env`** containing `GEMINI_API_KEY` and `AGNES_API_KEY` for Stages 1–2B (never commit `.env`).

---

## Skin Production Pipeline (`scripts/skin_tools/scripts/`)

For the full `.wgs` binary and pixel-art pipeline specification, see [WGS_SKIN_BIN_FORMAL_SPEC.md](../../docs/WGS_SKIN_BIN_FORMAL_SPEC.md).

### 1. `init_skin.py` — Scaffold Skin Workspace
Creates `work/src_skin/<skin_id>/` with `reference/`, `masters/`, `gimp/`, and `assets/{videos,key_color,previews,exports}` subdirectories.

* **Options:** `--work-root <path>` (defaults to `<repo_root>/work`)
* **Example:**
  ```powershell
  python scripts/skin_tools/scripts/init_skin.py cybernetic
  ```

### 2. `gemini_master.py` — Stage 1 Master Rig
Generates `master_white.png` via `gemini-nano-banana-2.1` from a reference image in `reference/` and locally keys out `#00FF00` into `master_green.png`.

* **Options:** `--ref <path>` (repeatable), `--image-size {1K,2K,4K}`, `--aspect-ratio`, `--prompt`, `--local-green-only`, `--work-root`, `--dry-run`
* **Examples:**
  ```powershell
  python scripts/skin_tools/scripts/gemini_master.py cybernetic --dry-run
  python scripts/skin_tools/scripts/gemini_master.py cybernetic
  python scripts/skin_tools/scripts/gemini_master.py cybernetic --local-green-only
  ```

### 3. `gemini_video_state.py` — Stage 2A State Videos & Frame Extraction
Generates `720p` green-screen state loops via `gemini-omni-1.2-flash` (`first_frame = last_frame = master_green.png`) and extracts evenly spaced frames with `ffmpeg`.

* **Options:** `--state {idle,blink,sniff,smug,thinking,casting,fixed,drag}` or `--all-states`, `--resolution {360p,720p,1080p}`, `--duration`, `--frames`, `--reextract-only`, `--motion`, `--aspect-ratio`, `--work-root`, `--dry-run`
* **Examples:**
  ```powershell
  python scripts/skin_tools/scripts/gemini_video_state.py cybernetic --state idle --resolution 720p --dry-run
  python scripts/skin_tools/scripts/gemini_video_state.py cybernetic --state idle --resolution 720p
  python scripts/skin_tools/scripts/gemini_video_state.py cybernetic --all-states --resolution 720p
  python scripts/skin_tools/scripts/gemini_video_state.py cybernetic --state blink --reextract-only
  ```

### 4. `agnes_bw_matte.py` — Stage 2B/3 B&W Passes, Matting & Previews
Runs Agnes `2.5 Flash` (`1K`) dual-background passes (`#FFFFFF` and `#000000`), invokes `extract.py` to produce straight RGBA frames in `assets/key_color/alphas/<state>/`, and builds clean animated GIFs in `assets/previews/gif/` + optional glance strips in `assets/previews/png/`.

* **Options:** `--state <name>` or `--all-states`, `--size {1K,2K}`, `--ratio`, `--cell-width`, `--cell-height`, `--fps`, `--no-strip`, `--work-root`, `--dry-run`
* **Examples:**
  ```powershell
  python scripts/skin_tools/scripts/agnes_bw_matte.py cybernetic --state idle --dry-run
  python scripts/skin_tools/scripts/agnes_bw_matte.py cybernetic --state idle
  python scripts/skin_tools/scripts/agnes_bw_matte.py cybernetic --all-states --no-strip
  ```

### 5. `extract.py` — Standalone Difference Matting
Computes exact straight-alpha RGBA from a pair of images rendered over pure white and pure black backgrounds.

* **Positional Args:** `input_white input_black output`
* **Example:**
  ```powershell
  python scripts/skin_tools/scripts/extract.py white.png black.png out_rgba.png
  ```

### 6. `normalize_sprites.py` — Post-GIMP Step 1: CIELAB Normalization
Normalizes brightness, hue, and saturation across per-action frame directories (`sprites/<action>/*.png`) or horizontal sheets against a master reference frame.

* **Options:** `--ref-action <name>`, `--ref-frame <idx>`, `--grid <N>`, `--max-delta-e <val>`, `--strength-l`, `--strength-ab`, `--strength-sat`, `--blur-sigma`, `--meter-mode {grid,global}`, `--on-low-match {error,global}`, `--debug-grid`
* **Example:**
  ```powershell
  python scripts/skin_tools/scripts/normalize_sprites.py work/staged/sourCherry/sprites work/staged/sourCherry/norm_sprites
  ```

### 7. `bayer_dither.py` — Post-GIMP Step 2: Ordered Bayer Dithering
Applies vectorized ordered Bayer dithering in either GIMP-style per-channel mode (`32/32/32` levels) or adaptive N-color indexed palette mode (`color_type=3` + `tRNS`), preserving 8-bit alpha (`--alpha-mode preserve`) and zeroing RGB on transparent pixels.

* **Options:** `--mode {channel,palette}`, `--r-levels`, `--g-levels`, `--b-levels`, `--colors`, `--matrix {2,4,8}`, `--strength`, `--linear-light`, `--alpha-mode {preserve,levels}`, `--alpha-levels`, `--preset <json>`
* **Examples:**
  ```powershell
  python scripts/skin_tools/scripts/bayer_dither.py work/staged/sourCherry/norm_sprites work/staged/sourCherry/dither_sprites --mode channel --r-levels 32 --g-levels 32 --b-levels 32
  python scripts/skin_tools/scripts/bayer_dither.py work/staged/sourCherry/norm_sprites work/staged/sourCherry/dither_idx --mode palette --colors 96
  ```

### 8. `pack_wgs.py` — Post-GIMP Step 3: `.wgs` Archive Packager & Verifier
Validates all 8 required states and uniform PNG frame dimensions (`color_type` 3 or 6), normalizes `manifest.json` (`schema_version: 2`), compresses frames/JSON/CSS with Zstd (keeping `voice.safetensors` uncompressed at 64-byte alignment), and packs `<skin_id>.wgs`.

* **Options:** `--codec {raw,zstd}` (default `zstd`), `--verify <wgs_file>`
* **Examples:**
  ```powershell
  python scripts/skin_tools/scripts/pack_wgs.py work/staged/sourCherry assets/skins/sourCherry.wgs
  python scripts/skin_tools/scripts/pack_wgs.py --verify assets/skins/sourCherry.wgs
  ```

---

## Voice Authoring (`scripts/skin_tools/scripts/create_voice.py`)

Exports a Kyutai Pocket TTS v4.0 `.safetensors` voice KV-cache directly from a raw reference audio clip (`.wav`, `.mp3`, `.flac`), with optional stock-settings demo WAV synthesis (`--demo`).

* **Options:** `--input <audio>` (required), `--skin <id>` or `--output <path>` (one required), `--language` (default `english_18m_refl_2026-10`), `--demo <wav>`, `--demo-text`, `--dry-run`
* **Note:** `pocket-tts export-voice` encodes only the reference audio's KV-cache. Runtime generation settings (**Speed**, **Temperature**, **Decode Steps**, **Noise Clamp**, **EOS Threshold**) are configured in **Settings → Voice & TTS** or `skin.json`.
* **Examples:**
  ```powershell
  # Export directly into assets/skins/cybernetic/voice/cybernetic.safetensors
  python scripts/skin_tools/scripts/create_voice.py --input my_voice.wav --skin cybernetic

  # Export and synthesize a stock-settings preview WAV
  python scripts/skin_tools/scripts/create_voice.py --input my_voice.wav --skin kitty --demo work/kitty_demo.wav
  ```

---

## GIMP 3 Plug-ins (`scripts/skin_tools/gimp_plugins/`)

### Installer (`install_gimp_plugins.py`)
Copies all 3 plug-in folders into your GIMP 3.2 plug-ins directory (`%APPDATA%\GIMP\3.2\plug-ins` by default). Restart GIMP after running.

* **Options:** `--target-dir <path>`
* **Example:**
  ```powershell
  python scripts/skin_tools/gimp_plugins/install_gimp_plugins.py
  ```

### Included Plug-ins (Stage 4 Workflow Order)
1. **`wg-alpha-level-clamp`** (*Word Gremlin → Alpha Level Clamp...*): Clamps faint background haze (`low=38`) and snaps near-opaque interior pixels (`high=204`), zeroing RGB on transparent pixels.
2. **`wg-autocrop-center-groups`** (*Word Gremlin → Autocrop & Center Group Layers...*): Optional helper to trim transparent margins and center frames consistently across layer groups.
3. **`wg-export-layers-by-group`** (*Word Gremlin → Export Layers by Group...*): Exports each action group's layers as numbered PNGs (`1.png .. N.png`) for `normalize_sprites.py` -> `bayer_dither.py` -> `pack_wgs.py`.
