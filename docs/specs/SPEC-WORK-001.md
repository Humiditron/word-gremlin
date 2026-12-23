# Word Gremlin Asset Production Workspace Specification (`work/`)

| Field | Value |
| :--- | :--- |
| **Document ID** | `SPEC-WORK-001` |
| **Version** | `1.0.0` |
| **Status** | `ACTIVE` |
| **Date** | `2026-12-22` |
| **Audience** | Designers, Asset Pipeline Maintainers, Automation Agents |
| **Normative Reference** | `docs/WGS_SKIN_BIN_FORMAL_SPEC.md`, `scripts/skin_tools/README.md` |

## Preface

This specification defines the canonical directory layout, file naming conventions, stage boundaries, and CLI path contracts for the gitignored `work/` asset production workspace in **Word Gremlin**. It serves as the single architectural reference for both human artists and automated scripts under `scripts/skin_tools/scripts/`.

## Revision History

| Version | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| `1.0.0` | `2026-12-22` | Word Gremlin Maintainers | Initial formal specification locking `work/src_skin/`, `work/src_splash/`, and `work/staged/` layouts. |

---

## 1. Plain-Language Summary & Scope

The `work/` directory is a gitignored local production workspace that separates raw visual source art, chroma-keyed video/image matting intermediates, manual GIMP projects, splash screen masters, and pack-ready `.wgs` staging trees. Every generative and post-processing tool under `scripts/skin_tools/scripts/` resolves its inputs and outputs against this tree. Separating `src_skin/`, `src_splash/`, and `staged/` ensures that multi-hundred-megabyte authoring intermediates never pollute Git history or runtime `assets/skins/*.wgs` archives.

**Scope:**
- **In Scope:** Directory topology, identifier rules, file naming conventions, and tool I/O boundaries inside `<repo_root>/work/`.
- **Out of Scope:** Binary `.wgs` container encoding (`docs/WGS_SKIN_BIN_FORMAL_SPEC.md`), runtime application asset loading (`crates/gremlin-app/src/skins.rs`), and upstream Pocket TTS voice training (`pocket-steer`).

---

## 2. Principles, Assumptions & Non-Goals

### 2.1 Core Principles
1. **Git Isolation (`MUST`):** `<repo_root>/.gitignore` `MUST` ignore `/work/` so API credentials (`work/.env`), raw videos, and uncompressed `.xcf` masters are never committed.
2. **Source-to-Stage Unidirectionality (`MUST`):** Data `MUST` flow strictly from `work/src_skin/<skin_id>/` through manual GIMP handoff into `work/staged/<skin_id>/`, and finally into `assets/skins/<skin_id>.wgs`. Automated scripts `MUST NOT` overwrite `work/staged/<skin_id>/sprites/` or `assets/skins/<skin_id>.wgs` during Stages 0–3.
3. **Uniform Skin Topology (`MUST`):** Every skin under `work/src_skin/<skin_id>/` `MUST` use identical directory names (`reference/`, `masters/`, `gimp/`, `assets/{videos,key_color,previews,exports}`).
4. **Chroma-Key Master Preservation (`MUST`):** Raw green-screen videos (`assets/videos/`), chroma-key color passes (`assets/key_color/{green,white,black,alphas}`), `reference/`, and `masters/` `MUST` be retained as first-class authoring assets so any state can be re-extracted or re-matted without regenerating upstream video clips.

### 2.2 Assumptions
- Voice embeddings (`*.safetensors` and `voice_manifest.json`) are authored externally in `pocket-steer` and placed directly into `work/staged/<skin_id>/voice/`.
- Local API credentials (`GEMINI_API_KEY`, `AGNES_API_KEY`) are provided via environment variables or `work/.env`.

### 2.3 Explicit Non-Goals (`OUT-OF-SCOPE`)
- Storing raw voice recording takes inside `work/src_skin/<skin_id>/` (owned by `pocket-steer`).
- Version-controlling intermediate frames or `.xcf` files in Git (causes repository bloat exceeding `1 GiB`).
- Supporting legacy `work/skins/` or `work/v3_stage/` aliases (rejected to enforce a single canonical path contract).

---

## 3. System & Data-Flow Architecture

```mermaid
flowchart LR
    Ref["work/src_skin/&lt;id&gt;/reference/"] --> S1["Stage 1: gemini_master.py"]
    S1 --> Masters["work/src_skin/&lt;id&gt;/masters/<br/>master_white.png + master_green.png"]
    Masters --> S2A["Stage 2A: gemini_video_state.py"]
    S2A --> Vid["assets/videos/&lt;state&gt;_green.mp4"]
    S2A --> Green["assets/key_color/green/&lt;state&gt;/f1..fN.png"]
    Green --> S2B["Stage 2B/3: agnes_bw_matte.py"]
    S2B --> WB["assets/key_color/{white,black}/&lt;state&gt;/"]
    WB --> Alphas["assets/key_color/alphas/&lt;state&gt;/f1..fN.png"]
    Alphas --> Prev["assets/previews/{gif,png}/"]
    Alphas --> GIMP["Stage 4 (Manual GIMP 3)<br/>gimp/*.xcf -&gt; assets/exports/&lt;state&gt;/1..N.png"]
    GIMP --> Staged["work/staged/&lt;id&gt;/<br/>skin.json, theme.css, voice/, sprites/&lt;state&gt;/"]
    Staged --> Pack["normalize_sprites.py -&gt; bayer_dither.py -&gt; pack_wgs.py"]
    Pack --> Out["assets/skins/&lt;id&gt;.wgs"]
```

### Canonical Directory Tree

```text
work/
├── .env                                       # Local GEMINI_API_KEY & AGNES_API_KEY (never commit)
├── .gitignore                                 # Defense-in-depth ignore (*.env)
├── README.md                                  # Quick operator workflow guide
├── ab_tests/                                  # Optional QA output from test_skin_pipeline.py
├── src_splash/                                # Splash screen source art & renders
│   ├── source/                                # Editable GIMP masters (*.xcf)
│   ├── masters/                               # Raw/generated high-res master images (*.png, *.jpeg)
│   └── exports/                               # Final exported splash renders (splash.png, splash_min.png)
├── src_skin/                                  # Per-skin authoring workspaces
│   └── <skin_id>/
│       ├── reference/                         # Input concept / character reference images
│       ├── masters/                           # master_white.png, master_green.png, master_meta.json
│       ├── gimp/                              # Manual GIMP project files (*.xcf)
│       └── assets/
│           ├── videos/                        # <state>_green.mp4 (720p) + video_states_meta.json
│           ├── key_color/
│           │   ├── green/<state>/             # Extracted green-screen frames (f1..fN.png)
│           │   ├── white/<state>/             # Agnes Pass A (#FFFFFF) frames (f1..fN.png)
│           │   ├── black/<state>/             # Agnes Pass B (#000000) frames (f1..fN.png)
│           │   └── alphas/<state>/            # extract.py straight-RGBA frames (f1..fN.png)
│           ├── previews/
│           │   ├── gif/                       # Animated state previews (<state>.gif)
│           │   └── png/                       # Single-row glance strips (<state>_strip.png or <state>.png)
│           └── exports/<state>/               # Post-GIMP numbered exports (1..N.png)
└── staged/                                    # Pack-ready skin staging masters
    └── <skin_id>/
        ├── skin.json                          # Skin metadata, persona, and state definitions
        ├── theme.css                          # --gremlin-* theme stylesheet
        ├── voice/                             # Staged from pocket-steer (*.safetensors, voice_manifest.json)
        └── sprites/<state>/                   # Final normalized/export frames (1..N.png)
```

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Stage 0 — Workspace Scaffolding (`init_skin.py`)
- **Input:** `<skin_id>` matching `^[a-z0-9][a-z0-9_-]*$` (existing legacy camelCase IDs such as `sourCherry` are permitted when pre-existing on disk, while newly scaffolded skins `MUST` match the lowercase pattern).
- **Output:** Creates `work/src_skin/<skin_id>/` and all 11 canonical subdirectories listed in Section 6.

### 4.2 Stage 1 — Master Rig (`gemini_master.py`)
- **Inputs:** Explicit `--ref <path>` or the first sorted image (`*.png`, `*.jpg`, `*.jpeg`, `*.webp`) inside `work/src_skin/<skin_id>/reference/`.
- **Outputs:** `work/src_skin/<skin_id>/masters/master_white.png`, `master_green.png`, and `master_meta.json`.
- **Invariant:** Stage 2A `MUST NOT` run until `masters/master_white.png` and `masters/master_green.png` pass visual sign-off.

### 4.3 Stage 2A — State Video & Frame Extraction (`gemini_video_state.py`)
- **Input:** `work/src_skin/<skin_id>/masters/master_green.png`.
- **Outputs:**
  - `work/src_skin/<skin_id>/assets/videos/<state>_green.mp4` (`720 x 1280 px`, `24 fps`)
  - `work/src_skin/<skin_id>/assets/videos/video_states_meta.json`
  - `work/src_skin/<skin_id>/assets/key_color/green/<state>/f1.png .. fN.png`

### 4.4 Stage 2B & 3 — Dual-Background Matting & Previews (`agnes_bw_matte.py`)
- **Input:** `work/src_skin/<skin_id>/assets/key_color/green/<state>/f*.png`.
- **Outputs:**
  - `work/src_skin/<skin_id>/assets/key_color/white/<state>/f1..fN.png`
  - `work/src_skin/<skin_id>/assets/key_color/black/<state>/f1..fN.png`
  - `work/src_skin/<skin_id>/assets/key_color/alphas/<state>/f1..fN.png`
  - `work/src_skin/<skin_id>/assets/previews/gif/<state>.gif`
  - `work/src_skin/<skin_id>/assets/previews/png/<state>_strip.png` (omitted when `--no-strip` is passed)
- **Boundary:** Automated generation `MUST` halt here for manual Stage 4 GIMP processing.

### 4.5 Stage 4 — Manual GIMP 3 & Staging (`src_skin` → `staged`)
- **Working Files:** GIMP `.xcf` projects live in `work/src_skin/<skin_id>/gimp/`.
- **Exports:** GIMP `wg-export-layers-by-group` writes numbered `1.png .. N.png` frames to `work/src_skin/<skin_id>/assets/exports/<state>/` or directly into `work/staged/<skin_id>/sprites/<state>/`.
- **Staging Master:** `work/staged/<skin_id>/` is the authoritative input directory for `normalize_sprites.py`, `bayer_dither.py`, `pack_wgs.py`, and `test_skin_pipeline.py` (default `--stage-dir work/staged`).

### 4.6 Splash Assets (`work/src_splash/`)
- `source/`: Editable `.xcf` source compositions.
- `masters/`: High-resolution uncropped/generated master images (`.jpeg`, `.png`).
- `exports/`: Exported production splash candidates (`splash.png`, `splash_min.png`) promoted manually to `assets/splash.png`.

---

## 5. Consolidated Path, Parameter & Ratings Table

| Symbol / Slot | Canonical Relative Path (from `work/`) | Producer | Consumer | Bounds / Format |
| :--- | :--- | :--- | :--- | :--- |
| `ENV_FILE` | `.env` | User | `gemini_master.py`, `gemini_video_state.py`, `agnes_bw_matte.py` | Key-value pairs; never committed |
| `SKIN_REF` | `src_skin/<id>/reference/` | User | `gemini_master.py` | `>= 1` image (`.png`, `.jpg`, `.jpeg`, `.webp`) |
| `SKIN_MASTERS` | `src_skin/<id>/masters/` | `gemini_master.py` | `gemini_video_state.py` | `master_white.png`, `master_green.png`, `master_meta.json` |
| `SKIN_GIMP` | `src_skin/<id>/gimp/` | User (GIMP 3) | User (GIMP 3) | `*.xcf` project files |
| `SKIN_VIDEOS` | `src_skin/<id>/assets/videos/` | `gemini_video_state.py` | `gemini_video_state.py --reextract-only` | `8` states max; `720 x 1280 px` @ `24 fps` MP4 |
| `KEY_GREEN` | `src_skin/<id>/assets/key_color/green/<state>/` | `gemini_video_state.py` | `agnes_bw_matte.py` | `f1.png .. fN.png` (`2 <= N <= 6` nominal) |
| `KEY_WHITE` | `src_skin/<id>/assets/key_color/white/<state>/` | `agnes_bw_matte.py` | `extract.py` | `#FFFFFF` background `f1..fN.png` |
| `KEY_BLACK` | `src_skin/<id>/assets/key_color/black/<state>/` | `agnes_bw_matte.py` | `extract.py` | `#000000` background `f1..fN.png` |
| `KEY_ALPHAS` | `src_skin/<id>/assets/key_color/alphas/<state>/` | `agnes_bw_matte.py` / `extract.py` | GIMP 3 Stage 4 | Straight-alpha 8-bit RGBA `f1..fN.png` |
| `PREV_GIF` | `src_skin/<id>/assets/previews/gif/` | `agnes_bw_matte.py` | Visual review | `<state>.gif` (`180 x 320 px` @ `6 fps` default) |
| `PREV_PNG` | `src_skin/<id>/assets/previews/png/` | `agnes_bw_matte.py` | Visual review | `<state>_strip.png` (`N * 180 x 320 px` default) |
| `SKIN_EXPORTS` | `src_skin/<id>/assets/exports/<state>/` | GIMP 3 export | Staging copy | Numbered `1.png .. N.png` |
| `STAGED_ROOT` | `staged/<id>/` | Stage 4 + `pocket-steer` | `normalize_sprites.py`, `bayer_dither.py`, `pack_wgs.py`, `test_skin_pipeline.py` | `skin.json`, `theme.css`, `voice/`, `sprites/<state>/` |
| `SPLASH_ROOT` | `src_splash/{source,masters,exports}/` | User (GIMP 3) | Manual promotion to `assets/splash.png` | `.xcf` in `source/`, raw in `masters/`, PNG in `exports/` |
| `AB_TESTS` | `ab_tests/<id>/` | `test_skin_pipeline.py` | Visual QA | Ephemeral HTML report & proof images |

---

## 6. Annotated Reference Implementation

The canonical workspace scaffolder (`scripts/skin_tools/scripts/init_skin.py`) enforces the exact `src_skin/<skin_id>/` directory contract:

```python
import re
from pathlib import Path

SKIN_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")

SUBDIRS = (
    "reference",
    "masters",
    "gimp",
    "assets/videos",
    "assets/key_color/green",
    "assets/key_color/white",
    "assets/key_color/black",
    "assets/key_color/alphas",
    "assets/previews/gif",
    "assets/previews/png",
    "assets/exports",
)


def init_skin(skin_id: str, work_root: Path) -> Path:
    if not SKIN_ID_RE.match(skin_id):
        raise ValueError(
            f"FAIL: Invalid skin_id '{skin_id}'. Must match ^[a-z0-9][a-z0-9_-]*$"
        )
    skin_root = work_root / "src_skin" / skin_id
    for rel in SUBDIRS:
        (skin_root / rel).mkdir(parents=True, exist_ok=True)
    return skin_root
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

| Condition | Expected Deterministic Behavior |
| :--- | :--- |
| Invalid `skin_id` passed to `init_skin.py` | Raises `ValueError` and exits with code `1` before creating any directory. |
| Missing `reference/` image in `gemini_master.py` | Raises `FileNotFoundError` naming `work/src_skin/<id>/reference` and halts with exit code `1`. |
| Missing `masters/master_green.png` in `gemini_video_state.py` | Raises `FileNotFoundError` and halts (no silent fallback to `master_white.png`). |
| Missing `assets/key_color/green/<state>/f*.png` in `agnes_bw_matte.py` | Raises `FileNotFoundError` and halts before calling external APIs. |
| Missing `work/staged/<id>/sprites/` in `test_skin_pipeline.py` | Prints `FAIL: Missing sprites directory` to `stderr` and exits non-zero. |
| Missing `GEMINI_API_KEY` or `AGNES_API_KEY` | Halts immediately without printing secret values or retrying. |

**Known Trade-Offs & `TBD` Items:**
- Frame numbering uses `f1..fN.png` during automated matting (`assets/key_color/*`) and `1..N.png` after GIMP group export (`assets/exports/*`, `staged/*/sprites/*`). Both conventions are intentionally preserved to distinguish raw automated outputs from manually curated GIMP exports.
- Maximum workspace disk budget per skin is uncharacterized (`TBD`); a full 8-state skin with `720p` clips and `1K` B&W passes typically occupies `250 MiB – 450 MiB`.

---

## 8. Appendices

### Appendix A — Canonical 8 Animation States

| State | Default Frames | Loop | Next State |
| :--- | :---: | :---: | :--- |
| `idle` | `6` | `true` | — |
| `blink` | `3` | `false` | `idle` |
| `sniff` | `4` | `false` | `idle` |
| `smug` | `5` | `false` | `idle` |
| `thinking` | `4` | `true` | — |
| `casting` | `4` | `true` | — |
| `fixed` | `4` | `false` | `idle` |
| `drag` | `2` | `true` | — |

### Appendix B — Authoritative Tool Scripts

| Script | Reads From | Writes To |
| :--- | :--- | :--- |
| `scripts/skin_tools/scripts/init_skin.py` | CLI `skin_id` | `work/src_skin/<id>/**` |
| `scripts/skin_tools/scripts/gemini_master.py` | `work/src_skin/<id>/reference/` | `work/src_skin/<id>/masters/` |
| `scripts/skin_tools/scripts/gemini_video_state.py` | `work/src_skin/<id>/masters/master_green.png` | `work/src_skin/<id>/assets/videos/`, `assets/key_color/green/<state>/` |
| `scripts/skin_tools/scripts/agnes_bw_matte.py` | `work/src_skin/<id>/assets/key_color/green/<state>/` | `assets/key_color/{white,black,alphas}/<state>/`, `assets/previews/{gif,png}/` |
| `scripts/skin_tools/scripts/test_skin_pipeline.py` | `work/staged/<id>/` | `work/ab_tests/<id>/` |
| `scripts/skin_tools/scripts/pack_wgs.py` | `work/staged/<id>/` | `assets/skins/<id>.wgs` |
