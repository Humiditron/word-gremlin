---
name: word-gremlin-skins
description: >-
  End-to-end Word Gremlin desktop skin asset pipeline using sprite-gen-mcp (Agnes AI),
  strict numbered prompt constraints, two-pass white/black background generation, and
  extract.py difference matting up to the mandatory manual GIMP handoff stop. Use when
  creating, regenerating, auditing, or troubleshooting Word Gremlin pixel-art skins,
  master rigs, B/W sprite sheets, alpha sheets, or skin.json/sprite strips.
---

# Word Gremlin Skins Pipeline (`word-gremlin-skins`)

This skill governs the creation and processing of **Word Gremlin** desktop pet skins (`docs/SPEC-SKIN-PIXEL-AI-004.md`, `skins/<skin_id>/`) using `sprite-gen-mcp` (Agnes AI `agnes-image-2.5-flash`) and two-pass white/black background difference matting.

---

## 1. Purpose, Scope & Mandatory Hard-Stop Contract

### 1.1 Pipeline Flow

```mermaid
graph TD;
    Ref["0. Source Reference (ref/)"] --> Master["1. Generate Master Rig (master_img/master.png)"];
    Master --> Approval{"User Approves Master?"};
    Approval -- "NO" --> Master;
    Approval -- "YES" --> WhitePass["2A. Derive White-BG Sheet (assets/white/)"];
    WhitePass --> BlackPass["2B. Derive Black-BG Sheet from White (assets/black/)"];
    BlackPass --> Diff["3. Two-Pass Alpha Diff via extract.py (assets/alphas/)"];
    Diff --> HardStop["4. MANDATORY HARD STOP: Hand Off to User"];
    HardStop -. "User Manual GIMP Sizing & Editing" .-> Exports["Post-Handoff: assets/exports/ -> scene_pipeline.py -> assets/v1/"];
```

### 1.2 Mandatory Hard-Stop Rule

1. **Automated scope ends at `assets/alphas/<action>.png`.**
2. First generate and verify `master_img/master.png` from `ref/<source>`.
3. From the approved `master.png`, derive the paired **White (`#FFFFFF`)** and **Black (`#000000`)** sprite sheets for each requested state.
4. Run [extract.py](./scripts/extract.py) on each White/Black pair to produce transparent RGBA sheets in `assets/alphas/<action>.png`.
5. **STOP IMMEDIATELY.** Do **not** slice frames, resize cells, or overwrite `skins/<skin_id>/sprites/*.png` automatically. Present the verified `master_img/master.png`, `assets/white/`, `assets/black/`, and `assets/alphas/` outputs to the user so they can manually size and edit each final sheet by hand in GIMP (unless the user explicitly invokes a post-handoff step or opts into the proposed automation in Section 6).

---

## 2. Canonical Working Directory & Progress Tracking

Use the `nth_girl` layout (`C:\Users\Matt\Documents\new_skins_WG\work\nth_girl`) as the canonical working directory structure for every skin under the gitignored `work/skins/<skin_id>/` directory (`/work/` in `.gitignore`, so `sprite-gen-mcp` can write directly inside `process.cwd()` without polluting `git status`):

```text
work/
├── scripts/                              # init_skin.py, extract.py, scene_pipeline.py, stitch.py
├── gimp_plugins/                         # wg-autocrop-center-groups/, wg-export-layers-by-group/, pixellator-x9/, install_gimp_plugins.py
├── palettes/                             # Saved/exported .json and .gpl color palettes
├── exports/                              # Default output target for export_layers_by_group.py
└── skins/<skin_id>/
    ├── ref/
    │   └── <source_image>.(jpg|png)      # Original concept/reference image
    ├── master_img/
    │   └── master.png                    # Stage 1: Approved animation-ready master rig
    └── assets/
        ├── white/
        │   └── <action>_white.(jpg|png)  # Stage 2A: Action sheet over solid #FFFFFF
        ├── black/
        │   └── <action>_black.(jpg|png)  # Stage 2B: Action sheet over solid #000000
        ├── alphas/
        │   ├── <action>.png              # Stage 3: extract.py straight-RGBA output (HARD STOP HERE)
        │   └── <action>.xcf              # Post-handoff: User's manual GIMP workfiles
        ├── master_imgs.xcf               # Post-handoff: User's combined GIMP master
        ├── exports/
        │   └── <action>/
        │       └── 1.png .. N.png        # Post-handoff: Exported individual frames
        └── v1/
            └── <action>.png              # Post-handoff: Stitched final sheets (scene_pipeline.py)
```

### 2.1 Required Word Gremlin States Checklist

| # | State (`<action>`) | Frames | Loop | Next State | White Sheet | Black Sheet | Alpha Sheet (`extract.py`) |
| :---: | :--- | :---: | :---: | :--- | :--- | :--- | :--- |
| 1 | `idle` | 6 | `true` | — | `white/idle_white.*` | `black/idle_black.*` | `alphas/idle.png` |
| 2 | `blink` | 3 | `false` | `idle` | `white/blink_white.*` | `black/blink_black.*` | `alphas/blink.png` |
| 3 | `sniff` | 4 | `false` | `idle` | `white/sniff_white.*` | `black/sniff_black.*` | `alphas/sniff.png` |
| 4 | `smug` | 5 | `false` | `idle` | `white/smug_white.*` | `black/smug_black.*` | `alphas/smug.png` |
| 5 | `thinking` | 4 | `true` | — | `white/thinking_white.*` | `black/thinking_black.*` | `alphas/thinking.png` |
| 6 | `casting` | 4 | `true` | — | `white/casting_white.*` | `black/casting_black.*` | `alphas/casting.png` |
| 7 | `fixed` | 4 | `false` | `idle` | `white/fixed_white.*` | `black/fixed_black.*` | `alphas/fixed.png` |
| 8 | `drag` | 2 | `true` | — | `white/drag_white.*` | `black/drag_black.*` | `alphas/drag.png` |

---

## 3. `sprite-gen-mcp` Capabilities & Sub-Task Execution Guide

See [sprite_gen_mcp_reference.md](./references/sprite_gen_mcp_reference.md) for the full 39-tool catalog and JSON argument templates.

### 3.1 Task-to-Tool Mapping

| Sub-Task | Tool / Script | Key Arguments / Notes |
| :--- | :--- | :--- |
| Verify Agnes & server health | `sprite__info` | Confirm `defaultProvider === "agnes"` and `"agnes"` in `configured` |
| Generate `master_img/master.png` | `sprite_generate_image` | `provider: "agnes"`, `style: "clean_hd"`, `imageUrls: [ref]`, `skip_cutout: true`, `crop_mode: "none"` |
| Derive White-BG sheet | `sprite_generate_image` | `imageUrls: [master.png]`, `style: "clean_hd"`, `skip_cutout: true`, `crop_mode: "none"`, `width: 2048`, `height: 878` (or `1312x736`) |
| Derive Black-BG sheet | `sprite_generate_image` | `imageUrls: [white_sheet]`, `style: "none"`, `skip_cutout: true`, `crop_mode: "none"`, identical `width`/`height` |
| Two-pass alpha extraction | [extract.py](./scripts/extract.py) | `python extract.py <white> <black> <alpha.png>` |
| Single-pass chroma cutout (alt) | `sprite_cutout` | Corner-sampled chroma removal + `all_ok` validation (not for B/W diff) |
| Post-handoff stitching | [scene_pipeline.py](./scripts/scene_pipeline.py) | `python scene_pipeline.py <exports_dir> --direction rtl` |
| Post-handoff QC & GIF preview | `sprite_qc_report`, `sprite_preview_gif` | Uses `gifsicle` (`SPRITE_GEN_GIFSICLE_PATH`) or multi-page `sharp` |

### 3.2 Step-by-Step Automated Procedure (Stops at Stage 4)

1. **Stage 0 — Preflight & Workspace Scaffold:**
   - Call `sprite__info` to verify `agnes` is configured.
   - Scaffold `work/skins/<skin_id>/` via `python work/scripts/init_skin.py <skin_id>`.
   - Remember `sprite-gen-mcp`'s `validateOutputPath` requires `output_path` to resolve inside `process.cwd()` (satisfied directly by `./work/skins/<skin_id>/...`) and refuses to overwrite existing files.

2. **Stage 1 — Generate Master Rig (`master_img/master.png`):**
   - Run `sprite_generate_image` with `imageUrls: ["<path_to_ref>"]`, `style: "clean_hd"`, `width: 736`, `height: 1312` (or `1024x1024` for square subjects), `grid_cols: 1`, `grid_rows: 1`, `crop_mode: "none"`, `skip_cutout: true`, using **Master Prompt Section 0** (Section 4.2) with `"solid uniform #00FF00 background, flat single color, no pattern, no checkerboard"` (avoid the phrase `"chroma-key"`, which triggers checkerboard artifacts).
   - Inspect the generated `master.png` visually and obtain user confirmation before generating all 8 action sheets.

3. **Stage 2 — Derive White & Black Action Sheets:**
   - **Pass A (White `#FFFFFF`):** For each state (`1`–`8`), call `sprite_generate_image` with `imageUrls: ["<path_to_master.png>"]`, `style: "clean_hd"`, `crop_mode: "none"`, `skip_cutout: true`, using the state's prompt from **Section 4.2** combined with **Global Constraints 0–7** (Section 4.1) and specifying **solid uniform pure white `#FFFFFF` background, flat single color, no pattern, no checkerboard** (replacing `#00FF00`).
   - **Pass B (Black `#000000`):** Pass the exact generated White sheet as `imageUrls: ["<path_to_white_sheet>"]` with `style: "none"` (raw prompt passthrough so no style suffix relights the foreground), identical `width`/`height`, `crop_mode: "none"`, `skip_cutout: true`, and prompt: `"please make the background solid black hex 0x000000. Keep every pixel, pose, expression, palette, shading, lighting, framing, and cell alignment of the character and effects completely identical."`
   - Verify `white.size == black.size` before proceeding.

4. **Stage 3 — Two-Pass Difference Matting (`extract.py`):**
   - [extract.py](./scripts/extract.py) computes straight alpha from the Euclidean RGB distance between the white render ($I_W$) and black render ($I_B$):

$$
\alpha = \operatorname{clip}\left(1 - \frac{\lVert I_W - I_B \rVert_2}{\sqrt{3 \cdot 255^2}},\ 0,\ 1\right), \quad C_{\text{straight}} = \frac{I_B}{\alpha}
$$

   - Run for each state:

     ```bash
     python work/scripts/extract.py \
       "work/skins/<skin_id>/assets/white/<action>_white.png" \
       "work/skins/<skin_id>/assets/black/<action>_black.png" \
       "work/skins/<skin_id>/assets/alphas/<action>.png"
     ```

   - Confirm `PASS: Wrote ... RGBA` with sensible `opaque(>=0.99)` and `transparent(<=0.01)` ratios, and visually inspect `assets/alphas/<action>.png` to ensure pure-white details (whiskers, sparkles, eye highlights) were preserved.

5. **Stage 4 — MANDATORY HARD STOP & Handoff:**
   - Report all generated files (`master_img/master.png`, `assets/white/*`, `assets/black/*`, `assets/alphas/*`) and `extract.py` metrics.
   - **HALT** so the user can manually size, align, and edit the final sheets in GIMP.

---

## 4. Fixed Prompt Constraints (Numbered Sections)

### 4.1 Global Prompt Constraints (Rules 0–7)

Apply all 8 numbered rules across every generation prompt:

0. **Nice Work (Quality Momentum):** Maintain consistent high-craft visual continuity across the master and every derived action sheet.
1. **Base Reference Model:** Always attach `master_img/master.png` via `imageUrls` when generating action sheets (and attach the White sheet when deriving the Black sheet).
2. **Background:**
   - For chroma-key master rigs: solid flat `#00FF00` chroma-key green background, with no `#00FF00` used inside the character's palette.
   - For two-pass B/W difference matting: Pass A uses `"please make the background solid white hex 0xFFFFFF."` (`#FFFFFF`), and Pass B swaps to `"please make the background solid black hex 0x000000."` (`#000000`).
3. **Pixel Fidelity:** Modern 15-bit pixel art, crisp hard-edged pixels, zero anti-aliasing, zero blur, zero soft drop shadows.
4. **Grid & Spacing:** Single horizontal row divided into `N` equal-width horizontal cells with fixed horizontal padding/spacing between every frame and a consistent invisible baseline/ground anchor.
5. **Orientation:** Front-facing model matching the reference subject's proportions, palette, silhouettes, and features across all frames.
6. **Aspect-Ratio, Full-Fit Scaling & Anti-Cropping:** Strictly preserve the master reference's exact framing, crop boundaries, likeness, build, costume/gear, key visual traits, and width-to-height aspect ratio. Zoom out and uniformly scale down the entire uncropped master reference proportionally across both X and Y axes so 100% of the reference silhouette fits inside each cell with clear margin padding around the top, left, and right edges, and the bottom edge anchored directly to the common floor baseline. Do not crop, slice, or clip any existing features or accessories at cell boundaries; do not horizontally thin, narrow, or squish the silhouette; keep exact facial proportions, eye spacing, and head-to-body ratio identical to the master reference across every frame and generation.
7. **Model-Independent, Framing-Locked & Rig-Ready:** Render the master with unobstructed symmetrical eyes, clean neutral mouth/nose boundaries, and separated limbs/appendages so downstream animation states articulate without morphing or hallucinated parts. Do not extend the anatomy downward, do not invent or add legs, feet, or lower body parts not visible in the master reference, and do not crop or clip any existing features at cell boundaries.

### 4.2 Master & Action State Prompts (Sections 0–8)

*(Note: When running the two-pass B/W pipeline in Stage 2, substitute `#00FF00` with `#FFFFFF` for Pass A, then derive Pass B with `#000000`.)*

#### 0. Master Reference Image Generation (Animation-Ready Rig)

> Create a high-resolution, animation-ready master character reference image from the provided reference image for an AI agent desktop skin. Render strictly front-facing in a neutral baseline pose with clear part separation: unobstructed symmetrical open eyes, distinct neutral mouth/nose lines, and separated arms, ears, or accessories. Preserve exact reference framing and crop boundaries—do not add legs, feet, or unshown lower anatomy. Center with generous `#00FF00` padding on top, left, and right, and seat the bottom edge flat on a common floor baseline. Modern 15-bit pixel art, crisp hard-edged pixels, zero anti-aliasing, zero blur, solid flat `#00FF00` background with no `#00FF00` in the character palette.

#### 1. Idle (6 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 6 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show a calm breathing idle cycle: subtle chest/shoulder rise-and-fall and gentle head micro-sway. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 2. Blink (3 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 3 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show a quick eye-blink sequence: frame 1 eyes open, frame 2 eyelids half-closed, frame 3 eyelids fully closed, with body and head completely stationary. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 3. Sniff (4 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 4 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show an inquisitive sniffing motion: slight forward lean, subtle head tilt, and nose lift/twitch while staying anchored to the floor baseline. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 4. Smug (5 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 5 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show a smug expression build: raised eyebrow or narrowed eyes, confident grin, and slight knowing head tilt while anchored to the floor baseline. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 5. Thinking (4 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 4 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show a contemplation loop: hand near chin/jaw if anatomically natural, upward or side-to-side gaze shift, and subtle head tilt while anchored to the floor baseline. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 6. Casting (4 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 4 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show an active casting sequence: gesture wind-up, projecting crisp 15-bit pixel sparkles/energy outward, and holding release pose while anchored to the floor baseline. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 7. Fixed (4 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 4 equal-width cells with fixed spacing and a common floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins, bottom edge anchored flat to the floor baseline. Show a task-complete ("fixed") confirmation: crisp tap/snap gesture, brief pixel sparkle burst, and proud upright settle anchored to the floor baseline. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

#### 8. Drag (2 Frames)

> Modern 15-bit pixel art sprite sheet of the front-facing character from the master reference image for an AI agent desktop skin. Single horizontal row divided into 2 equal-width cells with fixed spacing and a common bottom floor anchor baseline. Zoom out and uniformly scale down the entire uncropped master reference proportionally across X and Y so 100% fits inside each cell with clear `#00FF00` top, left, and right margins. Show being picked up and dragged: frame 1 lifted with ears, hair, arms, or accessories trailing downward from gravity; frame 2 gentle opposite pendulum sway at the exact same bottom anchor height. Preserve exact likeness, framing, width-to-height aspect ratio, and facial proportions—do not horizontally squish, clip cell edges, or invent legs/lower anatomy. Crisp hard-edged pixels, zero anti-aliasing, solid flat `#00FF00` background.

---

## 5. Post-Handoff Manual Workflow Reference (User-Owned)

After the Stage 4 hard stop, the user completes final sheet assembly by hand:

1. **GIMP Editing & Pixelation (`assets/alphas/*.xcf`, `master_imgs.xcf`):** Align frames, fix any pixel artifacts, and optionally run **Word Gremlin → Pixellator-X9...** (`pixellator-x9`) with configurable X/Y grid offset, `Nearest`/`Cubic`/`Average`/`Dominant` sampling, alpha preservation, and saved `.json`/`.gpl` palettes (`work/palettes/`). Group frames into named action folders (`1`..`6`) and use **Word Gremlin → Autocrop & Center Group Layers...** (`wg-autocrop-center-groups`) in GIMP 3 to autocrop & center group layers.
2. **Layer Group Export:** Run **Word Gremlin → Export Layers by Group...** (`wg-export-layers-by-group`) in GIMP 3 to export numbered frames to `work/exports/<action>/1.png .. N.png` (or choose `work/skins/<skin_id>/assets/exports/` in the plug-in dialog). Install/update both plug-ins anytime via `python work/gimp_plugins/install_gimp_plugins.py`.
3. **Normalize & Stitch:** Run `work/scripts/scene_pipeline.py` (or `work/scripts/stitch.py` for pre-numbered strips):

   ```bash
   python work/scripts/scene_pipeline.py "work/skins/<skin_id>/assets/exports" --dry-run
   python work/scripts/scene_pipeline.py "work/skins/<skin_id>/assets/exports" --out-dir "work/skins/<skin_id>/assets/v1" --direction rtl
   ```

4. **Optional Verification:** Run `sprite_qc_report` and `sprite_preview_gif` on the stitched `assets/v1/<action>.png` strips before copying into `skins/<skin_id>/sprites/` and updating `skin.json`.

---

## 6. Proposed Optional Automation (Opt-In Only)

*This proposal does **not** alter the mandatory Stage 4 hard stop. It is an opt-in blueprint if you want to automate the repetitive slicing/alignment step between `assets/alphas/<action>.png` and `assets/v1/<action>.png`:*

1. **Column-Projection Frame Segmentation (`auto_slice_and_pack.py`):**
   - Scan `assets/alphas/<action>.png` vertical alpha projections to locate `N` contiguous character islands and assert `detected_islands === expected_frames` (halting loudly if sparkles or stray pixels split a frame).
2. **Global Cross-State Scale & Floor Anchor:**
   - Compute the maximum bounding-box height/width across all 8 states so the character stays the exact same scale in `idle`, `blink`, `casting`, etc., then downscale each cropped frame using `Image.Resampling.NEAREST` into a uniform target cell (`128x128` or `256x256`) with bottom-floor alignment and `alpha < 64 -> 0` halo cleanup.
3. **Editable Intermediate + Stitch:**
   - Write individual frames to `assets/exports/<action>/1.png .. N.png` (preserving the ability to touch up any single frame in GIMP), invoke `scene_pipeline.py` to build `assets/v1/<action>.png`, and run `sprite_qc_report` + `sprite_preview_gif` (`gifsicle`) for instant animated review.
