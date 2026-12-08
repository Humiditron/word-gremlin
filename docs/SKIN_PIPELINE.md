# Specification: AI-Assisted Pixel-Art Skin Pipeline ("Animated Emoji Gremlins")
**Document:** Word Gremlin Pixel-Art Skin Pipeline Specification  
**Status:** Production Baseline  
**Visual Aesthetic:** Crisp Pixel Art / Animated Desktop Emoji (`image-rendering: pixelated`, nearest-neighbor scaling, straight alpha transparency)

---

## 1. Purpose & Aesthetic Target
This specification defines how to generate, quantize, validate, and package pixel-art sprite sheets for Word Gremlin skins—both manually and using AI image/sprite generation tools—without muddy anti-aliasing, melted pixels, or runtime bloat.

---

## 2. Recommended Tools & How to Use Them

### 2.1 Generation Approaches
1. **Pixel-Native / Grid-Constrained Image Generation (Best for Character Concept & Base Frames):**
   * Generate at a low pixel-art base resolution (e.g., `32x32` or `64x64` logical pixels) or generate cleanly and immediately downscale via **nearest-neighbor** (`Resampling.NEAREST`) to the target frame grid (`64x64` or `128x128` logical pixels with crisp pixel blocks).
   * Keep character silhouettes compact and expressive like an **animated desktop emoji**: large readable eyes/brows, clear mouth/expression shifts, and a clean 1–2 px dark outline so the gremlin stays legible over light and dark windows.
2. **Deterministic Sprite-Sheet Assembly & Cleanup (`scripts/skin_tools/scripts/scene_pipeline.py`, `stitch.py` & Pillow/NumPy):**
   * Assemble individual animation frames into horizontal PNG sprite strips (`width = frame_width * frames`, `height = frame_height`).
   * Enforce strict alpha thresholding/cleanup so semi-transparent AI fringe halos (`alpha` between `1` and `127`) do not leave faint gray ghost boxes over transparent desktop areas.

### 2.2 Prompting & Generation Workflow
* **Step 1 — Lock Style & Palette:** Choose a small cohesive palette (e.g., 12–24 colors + transparent background) and consistent outline/lighting direction (top-left light source).
* **Step 2 — Generate State-by-State:** Generate key expressions for the required states:
  * `idle` (looping breathing/bobbing)
  * `blink` (one-shot eye blink -> `idle`)
  * `sniff` (one-shot leaning forward/ear twitch -> `idle`)
  * `smug` (one-shot grin/raised brow when catching a typo -> `idle`)
  * `thinking` (looping head-scratch/ponder while local LLM runs)
  * `casting` (looping spark/scroll/tool animation during MCP call)
  * `fixed` (one-shot celebratory pop on accepted fix -> `idle`)
  * `drag` (looping dangling/flailing while dragged)
* **Step 3 — Quantize & Pack:** Run nearest-neighbor scaling, alpha cleanup, horizontal strip packing, and `skin.json` validation before placing the folder into `~/.word-gremlin/skins/<skin_id>/`.

---

## 3. Hard Constraints & Validation Rules
1. **Strict Nearest-Neighbor Scaling:** Never use bilinear, bicubic, or Lanczos upscaling/downscaling on pixel-art sprites; bilinear blur destroys crisp pixel edges and inflates unique color counts.
2. **Exact Strip Geometry:** Every sprite PNG must satisfy `image.width == frame_width * frames` and `image.height == frame_height` and use `RGBA` mode.
3. **Alpha Halo Guardrail:** Pixels with `0 < alpha < 64` should be snapped to `0` (transparent) to eliminate dirty AI background artifacts around sprite edges.
4. **Offline Skin Validation:** Skin packs must load locally without external asset URLs, scripts inside `theme.css`, or unbounded frame counts (`frames <= 32`, `frame_width` and `frame_height` in `32..=2048`).
5. **Persona & Voice Coupling:** Each `skin.json` may define its own `persona.system_prompt`, `persona.voice`, and `persona.voice_params` (and optionally bundle `.safetensors` embeddings under `skins/<skin_id>/voice/`). For the full authoring scripts and GIMP 3 plug-ins, see [scripts/skin_tools/README.md](../scripts/skin_tools/README.md).
