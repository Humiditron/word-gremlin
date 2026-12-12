# Word Gremlin — Authoring Tools & GIMP Plug-ins

This directory contains the **git-tracked** asset-authoring scripts (`scripts/skin_tools/scripts/`) and GIMP 3 plug-ins (`scripts/skin_tools/gimp_plugins/`) used to produce Word Gremlin pixel-art skins and custom Pocket TTS voice tensors.

Generated workspaces, intermediate frames, videos, and API keys stay isolated inside the **gitignored** `work/` directory (`work/.env` and `work/skins/<skin_id>/`).

---

## Directory Layout

```text
scripts/skin_tools/
├── README.md
├── scripts/
│   ├── init_skin.py                # Stage 0: Scaffold work/skins/<skin_id>/
│   ├── gemini_master.py            # Stage 1: Generate Cel-Shaded Master + local green-screen rig
│   ├── gemini_video_state.py       # Stage 2A: Generate 720p green-screen clips + extract frames
│   ├── agnes_bw_matte.py           # Stage 2B/3: Agnes 1K B&W passes + extract.py + GIF/strip preview
│   ├── extract.py                  # Standalone two-pass White/Black difference matte -> RGBA PNG
│   ├── scene_pipeline.py           # Post-GIMP: normalize exported frames & stitch <action>.png
│   ├── stitch.py                   # Standalone horizontal sprite-sheet stitcher
│   └── create_voice.py             # Export Kyutai Pocket TTS v4.0 .safetensors voice tensor
└── gimp_plugins/
    ├── install_gimp_plugins.py     # Installer for all 4 GIMP 3.2 Python plug-ins
    ├── wg-alpha-level-clamp/       # Alpha cleanup (remove haze / snap interior alpha)
    ├── pixellator-x9/              # Palette-constrained pixelation & quantization
    ├── wg-autocrop-center-groups/  # Autocrop & center frames across group layers
    └── wg-export-layers-by-group/  # Batch-export numbered PNGs per action group
```

---

## Quick Reference

| Tool | Stage / Domain | Purpose |
| :--- | :--- | :--- |
| [init_skin.py](scripts/init_skin.py) | Stage 0 (Skin) | Scaffolds `work/skins/<skin_id>/` folder structure |
| [gemini_master.py](scripts/gemini_master.py) | Stage 1 (Skin) | Generates `master_white.png` (`gemini-nano-banana-2.1`) & local `master_green.png` |
| [gemini_video_state.py](scripts/gemini_video_state.py) | Stage 2A (Skin) | Generates `720p` green-screen state videos (`gemini-omni-1.2-flash`) & extracts frames |
| [agnes_bw_matte.py](scripts/agnes_bw_matte.py) | Stage 2B/3 (Skin) | Runs Agnes `1K` `#FFFFFF`/`#000000` passes, mattes via `extract.py`, builds GIFs |
| [extract.py](scripts/extract.py) | Matting Utility | Computes straight RGBA PNG from White-bg + Black-bg image pair |
| [scene_pipeline.py](scripts/scene_pipeline.py) | Post-GIMP (Skin) | Normalizes exported frame names and stitches horizontal `<action>.png` sheets |
| [stitch.py](scripts/stitch.py) | Sprite Utility | Stitches numbered frame files (`[start..end]`) into a horizontal PNG strip |
| [create_voice.py](scripts/create_voice.py) | Voice (TTS) | Exports `.safetensors` voice embeddings for Pocket TTS v4.0 (`--skin` or `--output`) |
| [install_gimp_plugins.py](gimp_plugins/install_gimp_plugins.py) | Stage 4 (GIMP 3) | Installs all 4 Word Gremlin plug-ins into `%APPDATA%\GIMP\3.2\plug-ins` |

---

## Prerequisites & Environment

* **Python 3** with `pillow` and `numpy` (plus `google-genai` / `requests` for generative skin scripts).
* **`ffmpeg` & `ffprobe`** on `PATH` (for frame extraction in `gemini_video_state.py`).
* **`uvx`** on `PATH` (used by `create_voice.py` to run `pocket-tts export-voice` / `generate`).
* **`work/.env`** containing `GEMINI_API_KEY` and `AGNES_API_KEY` for Stages 1–2B (never commit `.env`).

---

## Skin Production Pipeline (`scripts/skin_tools/scripts/`)

For the full pipeline specification, see [SKIN_PIPELINE.md](../../docs/SKIN_PIPELINE.md).

### 1. `init_skin.py` — Scaffold Skin Workspace
Creates `work/skins/<skin_id>/` with `ref/`, `master_img/`, and `assets/` subdirectories.

* **Options:** `--work-root <path>` (defaults to `<repo_root>/work`)
* **Example:**
  ```powershell
  python scripts/skin_tools/scripts/init_skin.py cybernetic
  ```

### 2. `gemini_master.py` — Stage 1 Master Rig
Generates `master_white.png` via `gemini-nano-banana-2.1` from a reference image in `ref/` and locally keys out `#00FF00` into `master_green.png`.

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
Runs Agnes `2.5 Flash` (`1K`) dual-background passes (`#FFFFFF` and `#000000`), invokes `extract.py` to produce straight RGBA frames in `assets/alphas/<state>/`, and builds clean animated GIFs + optional glance strips in `assets/previews/`.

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

### 6. `scene_pipeline.py` — Post-GIMP Normalization & Action Stitching
Normalizes exported frame filenames per action subfolder and stitches each action into a horizontal `<action>.png` sprite sheet.

* **Options:** `-o / --out-dir <dir>`, `--direction {rtl,ltr}` (default `rtl`), `--dry-run`
* **Example:**
  ```powershell
  python scripts/skin_tools/scripts/scene_pipeline.py "work/skins/cybernetic/assets/exports" --out-dir "work/skins/cybernetic/assets/v1" --direction rtl
  ```

### 7. `stitch.py` — Standalone Horizontal Sprite Stitcher
Stitches numbered frame images in `[start..end]` left-to-right into a single horizontal PNG strip.

* **Options:** `-o / --output <path>`, `--start`, `--end`, `--min-frames`, `--ext`, `--pad`
* **Example:**
  ```powershell
  python scripts/skin_tools/scripts/stitch.py work/skins/cybernetic/assets/exports/idle -o idle.png --start 1 --end 6
  ```

---

## Voice Authoring (`scripts/skin_tools/scripts/create_voice.py`)

Exports a Kyutai Pocket TTS v4.0 `.safetensors` voice KV-cache directly from a raw reference audio clip (`.wav`, `.mp3`, `.flac`), with optional stock-settings demo WAV synthesis (`--demo`).

* **Options:** `--input <audio>` (required), `--skin <id>` or `--output <path>` (one required), `--language` (default `english_18m_refl_2026-10`), `--demo <wav>`, `--demo-text`, `--dry-run`
* **Note:** `pocket-tts export-voice` encodes only the reference audio's KV-cache. Runtime generation settings (**Speed**, **Temperature**, **Decode Steps**, **Noise Clamp**, **EOS Threshold**) are configured in **Settings → Voice & TTS** or `skin.json`.
* **Examples:**
  ```powershell
  # Export directly into skins/cybernetic/voice/cybernetic.safetensors
  python scripts/skin_tools/scripts/create_voice.py --input my_voice.wav --skin cybernetic

  # Export and synthesize a stock-settings preview WAV
  python scripts/skin_tools/scripts/create_voice.py --input my_voice.wav --skin kitty --demo work/kitty_demo.wav
  ```

---

## GIMP 3 Plug-ins (`scripts/skin_tools/gimp_plugins/`)

### Installer (`install_gimp_plugins.py`)
Copies all 4 plug-in folders into your GIMP 3.2 plug-ins directory (`%APPDATA%\GIMP\3.2\plug-ins` by default). Restart GIMP after running.

* **Options:** `--target-dir <path>`
* **Example:**
  ```powershell
  python scripts/skin_tools/gimp_plugins/install_gimp_plugins.py
  ```

### Included Plug-ins (Stage 4 Workflow Order)
1. **`wg-alpha-level-clamp`** (*Word Gremlin → Alpha Level Clamp...*): Clamps faint background haze (`low=38`) and snaps near-opaque interior pixels (`high=204`), zeroing RGB on transparent pixels.
2. **`pixellator-x9`** (*Word Gremlin → Pixellator-X9...*): Quantizes and pixelates frames against saved `.json`/`.gpl` palettes.
3. **`wg-autocrop-center-groups`** (*Word Gremlin → Autocrop & Center Group Layers...*): Trims transparent margins and centers frames consistently across layer groups.
4. **`wg-export-layers-by-group`** (*Word Gremlin → Export Layers by Group...*): Exports each action group's layers as numbered PNGs (`1.png .. N.png`) ready for `scene_pipeline.py`.
