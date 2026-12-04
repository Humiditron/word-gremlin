# `sprite-gen-mcp` Capabilities & Sub-Task Reference

This reference documents all 39 tools exposed by `sprite-gen-mcp` (`C:/Users/Matt/Documents/GitHub/sprite-gen-mcp/server.js`) and how to invoke them for **Word Gremlin** skin production.

---

## 1. Runtime & Environment Constraints

| Constraint | Value / Rule |
| :--- | :--- |
| **Default Provider** | `agnes` (`agnes-image-2.5-flash` via `https://apihub.agnes-ai.com/v1`) |
| **API Key Injection** | `AGNES_API_KEY` in `mcp_config.json` `env` (or `config/settings.json`) |
| **GIF Encoder** | `SPRITE_GEN_GIFSICLE_PATH=C:/gifsicle-1.97-win64/gifsicle.exe` (falls back to multi-page `sharp` GIF) |
| **Output Root Boundary** | `validateOutputPath` requires `output_path` to resolve inside `process.cwd()` |
| **No-Overwrite Guard** | `validateOutputPath` rejects writing to an existing file; remove stale outputs or use a fresh path |
| **Agnes Native Ratios** | `1:1`, `3:4`, `4:3`, `16:9`, `9:16`, `2:3`, `3:2`, `21:9` at `1K`, `2K`, `3K`, `4K` |
| **Raw B/W Pass Flag** | Set `skip_cutout: true` and `crop_mode: "none"` on `sprite_generate_image` to keep raw `#FFFFFF` / `#000000` backgrounds intact for `extract.py` |

---

## 2. Complete Tool Inventory (39 Tools)

### 2.1 Configuration & Discovery (7 Tools)

| Tool | Purpose |
| :--- | :--- |
| `sprite__info` | Returns server version, `defaultProvider`, all 4 providers, and `configured` provider IDs |
| `sprite__config` | `list`, `get`, `set`, `set_key`, `set_provider`, `get_default` |
| `sprite_style_list` | Lists all 35 built-in art style presets (e.g., `pixel_perfect`, `pixel_art`, `retro_pixel`) |
| `sprite_animation_list` | Lists built-in animation sequence templates |
| `sprite_effect_list` | Lists built-in VFX effect templates |
| `sprite_weapon_list` | Lists built-in weapon sprite templates |
| `sprite_session_list` | Lists stored generation sessions for iterative `sprite_edit` |

### 2.2 AI Image & Sprite Generation (7 Tools)

| Tool | Purpose |
| :--- | :--- |
| `sprite_generate_image` | Core text-to-image and image-to-image (`imageUrls`) generator; supports `style: "none"` (raw prompt passthrough), `skip_cutout: true` for raw B/W backgrounds, or auto-cutout + sheet packing |
| `sprite_edit` | Iterative natural-language edit referencing a prior `session_id` |
| `sprite_animation_sequence` | Generates a multi-frame animation sheet from `reference_image_path` |
| `sprite_generate_effect` | Generates VFX sprites from preset IDs |
| `sprite_generate_weapon` | Generates weapon sprites from preset IDs |
| `sprite_generate_background` | Generates 3-layer parallax backgrounds |
| `sprite_batch_generate` | Batch generates up to 50 sprite items |

### 2.3 Cutout, Sheet Processing & Video/Tile Pipelines (6 Tools)

| Tool | Purpose |
| :--- | :--- |
| `sprite_cutout` | Single-pass corner-sampled chroma-key removal + bbox crop + validation (`all_ok`) |
| `sprite__sheet` | Converts an existing image into a grid sprite sheet (`auto`, `fixed`, `none` crop modes) |
| `sprite_batch_process` | Batch processes up to 100 images through the sheet/cutout pipeline |
| `sprite_autotile` | Generates 16 autotile variants for tilemaps |
| `sprite_video_to_sheet` | Converts video clips to pixel-art sprite sheets via `ffmpeg` |
| `sprite_extract_video_frames` | Extracts individual PNG frames from video via `ffmpeg` |

### 2.4 Quality Control, Palette & Animated Previews (4 Tools)

| Tool | Purpose |
| :--- | :--- |
| `sprite_qc_report` | Reports grid dimensions, per-frame `transparency_ratio`, `content_ratio`, `color_diversity`, `edge_touch`, and empty frames |
| `sprite_palette_extract` | Extracts dominant color palette from an image |
| `sprite_detect_animations` | Auto-detects non-empty cell ranges in a sprite sheet |
| `sprite_preview_gif` | Slices a sheet by `cell_width`/`cell_height` and builds a looping animated GIF (`gifsicle` or multi-page `sharp`) |

### 2.5 Engine Exporters & Staged CoverProp Workflows (15 Tools)

Available for Godot/Unity/Aseprite pipelines (not primary for Word Gremlin):

- **Exporters:** `sprite_export_godot`, `sprite_export_godot_scene`, `sprite_export_tpacker`, `sprite_export_aseprite`, `sprite_godot_import`, `sprite_godot_add_animation`, `sprite_godot_wire_animations`, `sprite_godot_scan`
- **CoverProp & Audit Workflows:** `sprite_generate_cover_prop`, `sprite_generate_cover_prop_phase1`, `sprite_approve_cover_prop`, `sprite_process_cover_prop_phase2`, `sprite_list_pending_reviews`, `sprite_create_workflow`, `sprite_get_workflow`, `sprite_concept_revise`, `sprite_concept_restart`, `sprite_select_views`, `sprite_generate_views`, `sprite_batch_generate_views`, `sprite_approve_view`, `sprite_reject_view`, `sprite_regenerate_view`, `sprite_generate_states`, `sprite_batch_generate_states`, `sprite_approve_state`, `sprite_reject_state`, `sprite_perform_qc`, `sprite_publish_workflow`, `sprite_audit_assets`, `sprite_regenerate_rejected_assets`

---

## 3. Word Gremlin Sub-Task Recipes

### 3.1 Preflight Check

```json
{
  "tool": "sprite__info",
  "arguments": {}
}
```

Verify `data.defaultProvider === "agnes"` and `"agnes"` is in `data.configured`.

### 3.2 Generate Master Reference (`master_img/master.png`)

```json
{
  "tool": "sprite_generate_image",
  "arguments": {
    "provider": "agnes",
    "style": "clean_hd",
    "width": 736,
    "height": 1312,
    "grid_cols": 1,
    "grid_rows": 1,
    "crop_mode": "none",
    "skip_cutout": true,
    "imageUrls": ["<ABS_PATH_TO_REF_IMAGE>"],
    "output_path": "./output/master.png",
    "prompt": "<SECTION_0_MASTER_PROMPT>"
  }
}
```

### 3.3 Generate White-Background Action Sheet (`assets/white/<action>_white.png`)

Use `16:9` (`1312x736` or `2048x1152`) or `21:9` (`2048x878`) depending on frame count (`2–4` frames fit cleanly in `16:9`; `5–6` frames benefit from `21:9`), with `skip_cutout: true` and `crop_mode: "none"`:

```json
{
  "tool": "sprite_generate_image",
  "arguments": {
    "provider": "agnes",
    "style": "clean_hd",
    "width": 2048,
    "height": 878,
    "grid_cols": 1,
    "grid_rows": 1,
    "crop_mode": "none",
    "skip_cutout": true,
    "imageUrls": ["<ABS_PATH_TO_MASTER_PNG>"],
    "output_path": "./output/idle_white.png",
    "prompt": "<ACTION_PROMPT_WITH_SOLID_WHITE_FFFFFF_BACKGROUND>"
  }
}
```

### 3.4 Derive Paired Black-Background Action Sheet (`assets/black/<action>_black.png`)

Pass the exact generated white-background sheet as `imageUrls[0]` with `style: "none"`, `skip_cutout: true`, and the identical dimensions so `extract.py` receives pixel-aligned pairs:

```json
{
  "tool": "sprite_generate_image",
  "arguments": {
    "provider": "agnes",
    "style": "none",
    "width": 2048,
    "height": 878,
    "grid_cols": 1,
    "grid_rows": 1,
    "crop_mode": "none",
    "skip_cutout": true,
    "imageUrls": ["<ABS_PATH_TO_WHITE_SHEET>"],
    "output_path": "./output/idle_black.png",
    "prompt": "please make the background solid black hex 0x000000. Keep every pixel, pose, expression, palette, shading, lighting, framing, and cell alignment of the character and effects completely identical."
  }
}
```

### 3.5 Post-Handoff QC & Animated GIF Preview

```json
{
  "tool": "sprite_qc_report",
  "arguments": {
    "image_path": "./output/blink.png",
    "cell_width": 128,
    "cell_height": 128
  }
}
```

```json
{
  "tool": "sprite_preview_gif",
  "arguments": {
    "image_path": "./output/blink.png",
    "cell_width": 128,
    "cell_height": 128,
    "fps": 6,
    "output_path": "./output/blink_preview.gif"
  }
}
```
