# Pixel-Art Skin Pipeline Specification

**Status:** Production Baseline  
**Visual Aesthetic:** Crisp Pixel Art / Animated Desktop Emoji (`image-rendering: pixelated`, nearest-neighbor scaling, straight alpha transparency)

## 1. Purpose & Aesthetic Target

This specification defines how to generate, quantize, validate, and package pixel-art sprite sheets for Word Gremlin skins without muddy anti-aliasing, alpha halos, or runtime bloat.

## 2. Authoring Workflow

1. **Pixel-Native / Grid-Constrained Generation:**
   - Generate at a compact base resolution (`32x32` or `64x64`) or downscale cleanly via **nearest-neighbor** (`Resampling.NEAREST`) to the target frame grid.
   - Keep silhouettes expressive with a 1–2 px dark outline so the mascot stays legible over both light and dark desktop windows.
2. **Deterministic Preprocessing & `.wgs` Packaging (`scripts/skin_tools/`):**
   - Normalize per-action frame color/luminance via `normalize_sprites.py`, apply ordered Bayer dithering via `bayer_dither.py`, and pack into a `.wgs` binary skin archive via `pack_wgs.py`.
   - Required states: `idle` (loop), `blink`, `sniff`, `smug`, `thinking` (loop), `casting` (loop), `fixed`, `drag` (loop).
3. **Theme CSS (`theme.css`):**
   - Skins define `--gremlin-bg`, `--gremlin-fg`, `--gremlin-accent`, `--gremlin-border`, `--gremlin-danger`, and `--gremlin-ok` so all panels, sliders, and MCP controls adapt seamlessly (with optional live HSV Hue Cycle overlay).
4. **Persona & Voice (`manifest.json` inside `.wgs`):**
   - `persona.system_prompt` defines the mascot's personality and writing style. **Do not hardcode MCP tool lists** in `persona.system_prompt`—Word Gremlin injects currently enabled MCP tools dynamically at runtime.
   - `persona.voice` and `persona.voice_params` (`speed`, `temperature`, `sampler_decode_steps`, `noise_clamp`, `eos_threshold`, `frames_after_eos`) configure default Pocket TTS character expression, which users can override at runtime in **Settings → Voice & TTS**.

## 3. Hard Validation Rules

1. **Strict Nearest-Neighbor Scaling:** Never use bilinear, bicubic, or Lanczos resampling on pixel-art sprites.
2. **Exact Frame Geometry:** Every frame PNG in a `.wgs` skin must have identical `frame_width × frame_height` dimensions and use `RGBA` (`color_type=6`) or indexed palette + `tRNS` (`color_type=3`).
3. **Alpha Halo Guardrail:** Snap pixels with `0 < alpha < 64` to `0` (transparent) to eliminate dirty fringe artifacts.
4. **Offline Skin Validation:** Skin packs must load locally without external URLs, scripts inside `theme.css`, or unbounded frame counts (`frames <= 32`, dimensions in `32..=2048`).

For the binary archive layout, see [WGS_SKIN_BIN_FORMAL_SPEC.md](WGS_SKIN_BIN_FORMAL_SPEC.md). For the full authoring scripts and GIMP 3 plug-ins, see [scripts/skin_tools/README.md](../scripts/skin_tools/README.md).
