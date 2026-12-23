---
name: word-gremlin-skins
description: >-
  End-to-end Word Gremlin desktop skin asset pipeline using the Turnkey Hybrid 720p
  workflow: Gemini Nano Banana 2.1 Cel-Shaded Master -> Gemini Omni 1.2 Flash 720p
  green-screen clips -> Agnes 2.5 Flash 1K B&W -> extract.py difference matting ->
  clean GIF preview up to the mandatory manual GIMP 3 handoff stop (Alpha Level Clamp,
  Autocrop & Center, Export Layers by Group) followed by normalize_sprites.py,
  bayer_dither.py, and pack_wgs.py.
---

# Word Gremlin Skins Pipeline (`word-gremlin-skins`)

This skill governs the creation and processing of **Word Gremlin** desktop pet skins (`docs/SKIN_PIPELINE.md`, `skins/<skin_id>/`) using the **Turnkey Hybrid `720p` Video + `1K` Agnes B&W** pipeline.

---

## 1. Purpose, Scope & Mandatory Guardrails

### 1.1 Pipeline Flow

```mermaid
graph TD;
    Ref["0. Source Reference (reference/)"] --> Master["1. gemini_master.py: Nano Banana 2.1 (#FFFFFF) + local #00FF00"];
    Master --> Approval{"User Approves Master + §2.1 Video Confirm?"};
    Approval -- "NO" --> Master;
    Approval -- "YES" --> Vid["2A. gemini_video_state.py: Omni 1.2 Flash 720p Green + ffmpeg frames"];
    Vid --> ConfirmBW{"§2.1 Agnes B&W Confirm?"};
    ConfirmBW -- "YES" --> BW["2B/3. agnes_bw_matte.py: Agnes 1K B&W + extract.py + GIF"];
    BW --> HardStop["4. MANDATORY HARD STOP: Hand Off to GIMP 3"];
    HardStop -. "Alpha Level Clamp -> Export -> normalize_sprites -> bayer_dither -> pack_wgs" .-> Final["skins/<skin_id>.wgs"];
```

### 1.2 Mandatory Guardrails (`AGENTS.md §2.1`)

1. **Zero Autonomous Retry Loops:** Never run retry/backoff loops on `429`/`503`/queue-full errors or autonomous "regenerate until good" loops. Stop after a single failed or defective call and report the sanitized error.
2. **Double-Confirmation Before Every Generative Stage:** Always run `--dry-run` on `gemini_master.py`, `gemini_video_state.py`, and `agnes_bw_matte.py` first, present exact model(s), call count, estimated cost, prompt(s), inputs, and output paths, and wait for explicit user confirmation.
3. **Master Approval Gate:** Never chain from Master generation into video states without explicit user visual sign-off on `master_white.png` and `master_green.png`.
4. **Clean Glance Previews Only:** Output `assets/previews/gif/<state>.gif` and an optional single-row `assets/previews/png/<state>_strip.png` bound to frame size (`N × 180×320`). Do **not** generate multi-row zoomed contact sheets.
5. **Stage 4 Hard Stop:** Automated scope ends at `assets/key_color/alphas/<state>/f1..fN.png` and `assets/previews/gif/<state>.gif`. Never overwrite `work/staged/<skin_id>/sprites/` or `assets/skins/<skin_id>.wgs` automatically.

---

## 2. Canonical Working Directory & States

All tracked worker scripts and GIMP plug-ins live under `scripts/skin_tools/`, while generated skin workspaces live under gitignored `work/src_skin/<skin_id>/` (see `docs/specs/SPEC-WORK-001.md`):

```text
scripts/skin_tools/
├── scripts/
│   ├── init_skin.py                      # Scaffold work/src_skin/<skin_id>/
│   ├── gemini_master.py                  # Stage 1: Master (#FFFFFF + local #00FF00)
│   ├── gemini_video_state.py             # Stage 2A: 720p green-screen clips + ffmpeg frames
│   ├── agnes_bw_matte.py                 # Stage 2B/3: Agnes 1K B&W + extract.py + GIF/strip
│   ├── extract.py                        # Two-pass B/W -> straight RGBA PNG
│   ├── normalize_sprites.py            # Post-handoff Step 1: CIELAB frame normalization
│   ├── bayer_dither.py                 # Post-handoff Step 2: ordered Bayer dithering
│   ├── pack_wgs.py                     # Post-handoff Step 3: .wgs v1 binary packager
│   ├── scene_pipeline.py               # Optional: normalize & stitch <action>.png
│   └── create_voice.py                 # Pocket TTS .safetensors voice exporter
└── gimp_plugins/
    ├── install_gimp_plugins.py         # Installs all 3 GIMP 3.2 plug-ins
    ├── wg-alpha-level-clamp/           # Alpha Level Clamp...
    ├── wg-autocrop-center-groups/      # Autocrop & Center Group Layers...
    └── wg-export-layers-by-group/      # Export Layers by Group...

work/
├── .env                                  # GEMINI_API_KEY & AGNES_API_KEY (gitignored, never print)
├── staged/<skin_id>/                     # Pack-ready master (skin.json, theme.css, voice/, sprites/)
├── src_splash/{source/, masters/, exports/}
└── src_skin/<skin_id>/
    ├── reference/<source>.(png|jpg)
    ├── masters/{master_white.png, master_green.png, master_meta.json}
    ├── gimp/*.xcf                        # Manual GIMP projects
    └── assets/
        ├── videos/<state>_green.mp4      # 720p (720x1280 @ 24fps)
        ├── key_color/
        │   ├── green/<state>/f1..fN.png
        │   ├── white/<state>/f1..fN.png
        │   ├── black/<state>/f1..fN.png
        │   └── alphas/<state>/f1..fN.png # STAGE 4 HARD STOP
        ├── previews/
        │   ├── gif/<state>.gif
        │   └── png/<state>_strip.png
        └── exports/<state>/1..N.png
```

### 2.1 Canonical 8-State Table (`720p` Per-State Clips)

Each state uses its own short loop (`first_frame = last_frame = master_green.png`, positive-only prompt with zero negative-token triggers like mentioning `"blink"` inside `idle`) rather than packing all 8 states into one 15s clip (since keyframe interpolation caps at `10s` and per-state clips are independently re-rollable for ~\$0.21–\$0.28):

| # | State | Frames | Video Duration | Loop | Next State | Est. `720p` Video Cost | Agnes Calls (`1K` B&W) |
| :---: | :--- | :---: | :---: | :---: | :--- | :---: | :---: |
| 1 | `idle` | 6 | `4s` | `true` | — | ~\$0.28 | 12 |
| 2 | `blink` | 3 | `3s` | `false` | `idle` | ~\$0.21 | 6 |
| 3 | `sniff` | 4 | `3s` | `false` | `idle` | ~\$0.21 | 8 |
| 4 | `smug` | 5 | `3s` | `false` | `idle` | ~\$0.21 | 10 |
| 5 | `thinking` | 4 | `4s` | `true` | — | ~\$0.28 | 8 |
| 6 | `casting` | 4 | `4s` | `true` | — | ~\$0.28 | 8 |
| 7 | `fixed` | 4 | `3s` | `false` | `idle` | ~\$0.21 | 8 |
| 8 | `drag` | 2 | `3s` | `true` | — | ~\$0.21 | 4 |

---

## 3. Turnkey CLI Execution Guide

1. **Stage 0 — Scaffold:**
   ```bash
   python scripts/skin_tools/scripts/init_skin.py <skin_id>
   ```
2. **Stage 1 — Cel-Shaded Master (`gemini-nano-banana-2.1`):**
   - Art style: **Clean HD 2D Cel-Shaded Game Asset** (crisp dark ink outlines, 2–3 tone flat cel-shading, zero glow/bloom/drop shadows) so frames survive video compression and quantize cleanly in **Pixellator-X9**.
   ```bash
   python scripts/skin_tools/scripts/gemini_master.py <skin_id> --dry-run
   python scripts/skin_tools/scripts/gemini_master.py <skin_id>
   ```
   - Inspect `master_white.png` & `master_green.png` via `read_file` and get user approval.
3. **Stage 2A — `720p` Green-Screen State Video + Frame Extraction (`gemini-omni-1.2-flash` on `v1beta`):**
   ```bash
   python scripts/skin_tools/scripts/gemini_video_state.py <skin_id> --state idle --resolution 720p --dry-run
   python scripts/skin_tools/scripts/gemini_video_state.py <skin_id> --state idle --resolution 720p
   ```
   - Use `--all-states` when generating the full 8-state skin (~27s total, ~\$1.89).
4. **Stage 2B / 3 — Agnes `1K` B&W Conversion + `extract.py` + GIF (`agnes-image-2.5-flash`):**
   ```bash
   python scripts/skin_tools/scripts/agnes_bw_matte.py <skin_id> --state idle --dry-run
   python scripts/skin_tools/scripts/agnes_bw_matte.py <skin_id> --state idle
   ```
   - Outputs `assets/key_color/alphas/<state>/f1..fN.png` and `assets/previews/gif/<state>.gif` (plus `assets/previews/png/<state>_strip.png` unless `--no-strip`).
5. **Stage 4 — Mandatory Hard Stop & Handoff.**

---

## 4. Post-Handoff Manual GIMP 3 Workflow (User-Owned)

1. Install/update all 3 plug-ins anytime: `python scripts/skin_tools/gimp_plugins/install_gimp_plugins.py` (restart GIMP 3.2).
2. Open `assets/key_color/alphas/<state>/f1..fN.png` as layers inside named action folders (`1`..`N`).
3. **Word Gremlin → Alpha Level Clamp...** (`wg-alpha-level-clamp`): Default `low=38`, `high=204`, `gamma=1.0`, `zero-rgb-when-transparent=True` — eliminates `extract.py` background haze and snaps semi-opaque interior regions to solid `255`.
4. **Word Gremlin → Autocrop & Center Group Layers...** (`wg-autocrop-center-groups`): Optional — trim transparent margins and center every frame.
5. **Word Gremlin → Export Layers by Group...** (`wg-export-layers-by-group`): Export numbered PNGs to `work/src_skin/<skin_id>/assets/exports/<action>/` (or `work/staged/<skin_id>/sprites/<action>/`).
6. **Normalize, Bayer-dither, and pack `.wgs`:**
   ```bash
   python scripts/skin_tools/scripts/normalize_sprites.py work/staged/<skin_id>/sprites <norm_dir>
   python scripts/skin_tools/scripts/bayer_dither.py <norm_dir> <dither_dir> --mode channel --r-levels 32 --g-levels 32 --b-levels 32
   python scripts/skin_tools/scripts/pack_wgs.py work/staged/<skin_id> assets/skins/<skin_id>.wgs
   ```
