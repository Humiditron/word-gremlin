# Word Gremlin Asset Production Workspace & Skin Pipeline Specification (`work/`)

| Field | Value |
| :--- | :--- |
| **Document ID** | `SPEC-WORK-001` |
| **Version** | `3.0.0` |
| **Status** | `ACTIVE` |
| **Date** | `2026-12-23` |
| **Audience** | Designers, Asset Pipeline Maintainers, Automation Agents |
| **Normative References** | `docs/WGS_SKIN_BIN_FORMAL_SPEC.md`, `docs/specs/SPEC-REPO-001.md`, `scripts/skin_tools/README.md` |

## Preface

This specification defines the canonical directory topology, strict directory ownership rules, ephemeral scratch boundaries, and end-to-end skin build and release workflow for the gitignored `work/` workspace in **Word Gremlin**. Every script under `scripts/skin_tools/scripts/` and `scripts/app_scripts/` `MUST` conform to these exact directory contracts without creating ad-hoc sibling folders inside `work/`, `work/src_skin/<id>/assets/`, or `work/staged/<id>/`.

## Revision History

| Version | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| `1.0.0` | `2026-12-22` | Word Gremlin Maintainers | Initial formal specification locking `work/src_skin/`, `work/src_splash/`, and `work/staged/` layouts. |
| `2.0.0` | `2026-12-23` | Word Gremlin Maintainers | Locked zero-clutter workflow: banned ad-hoc folders (`work/out/`, `sprites_norm/`, `exports_cleaned/`, `edits/`), routed all ephemeral QA/edits/alignment into `work/ab_tests/<id>/`, added single-command `pack_wgs.py --preset` ephemeral normalize+dither build, and formalized release handoff (`assets-v1` + `package_release.py`). |
| `2.1.0` | `2026-12-23` | Word Gremlin Maintainers | Upgraded default Bayer preset to 12-bit RGB444 (`03b_chan_16_b8.json`, `16/16/16`, `8x8` Bayer, `0.75` strength; cuts max dither error in half for `+0.29 MB`) and upgraded `normalize_sprites.py` to paired-cell Huber-IRLS affine CIELAB matching (`knee=95.0`). |
| `3.0.0` | `2026-12-23` | Word Gremlin Maintainers | Flattened `work/src_skin/<id>/` (removed `gimp/` and nested `assets/`), added `work/archive/` for legacy backups, added Per-State Frame-1 ECC `--self-align` + morphological global union autocrop in `align_frames.py`, and introduced the 3-script master workflow (`build_skins.py`, `pack_ci_assets.py` + `upload_ci_assets.ps1`, `package_release.py`). |

---

## 1. Plain-Language Summary & Scope

`work/` is a gitignored local production workspace split into **five** top-level directories: `src_splash/` (splash art), `src_skin/<id>/` (flat, GIMP-free video-to-skin authoring roots), `staged/<id>/` (clean, undithered pack-ready masters), `ab_tests/<id>/` (disposable QA, edits, proofs, and onion-skin alignment checks), and `archive/` (cold backups of retired workspaces). Packed runtime `.wgs` archives write directly to `assets/skins/<id>.wgs`, never into `work/`. Keeping `work/staged/<id>/sprites/` strictly undithered lets `build_skins.py` and `pack_wgs.py --preset` normalize, Bayer-dither in an OS temp folder, and pack `.wgs` with zero leftover directories.

**Scope:**
- **In Scope:** Canonical `work/` directory tree, flat `src_skin/<id>/` layout, Agnes B&W alpha backbone, Per-State Frame-1 ECC auto-alignment, and the 3-script master pipeline (`build_skins.py`, `pack_ci_assets.py` + `upload_ci_assets.ps1`, `package_release.py`).
- **Out of Scope:** Binary `.wgs` container layout (`docs/WGS_SKIN_BIN_FORMAL_SPEC.md`), repository root structure (`docs/specs/SPEC-REPO-001.md`), and upstream voice model training (`pocket-steer`).

---

## 2. Principles, Assumptions & Non-Goals

### 2.1 Core Principles
1. **Strict Five-Bucket Root (`MUST`):** Top-level directories inside `work/` `MUST` be limited exclusively to `src_splash/`, `src_skin/`, `staged/`, `ab_tests/`, and `archive/`. Scripts `MUST NOT` create `work/out/`, `work/tmp/`, `work/skins/`, or `work/_temp/`.
2. **Flat Authoring Masters (`MUST`):** `work/src_skin/<id>/` `MUST` contain only `reference/`, `masters/`, `videos/`, `key_color/{green,white,black,alphas}`, `previews/{gif,png}`, and `exports/`. Editing, alignment, and proofing scripts `MUST NOT` create extra directories inside `work/src_skin/<id>/`.
3. **Fresh Two-Pass B&W Matting (`MUST`):** Final RGBA alphas `MUST` come from Agnes two-pass `#FFFFFF`/`#000000` difference matting (`agnes_bw_matte.py` + `extract.py`). Single-pass `--white-only` outputs are strictly for visual proofing and `MUST NOT` be flood-fill dematted into `exports/` or `staged/`.
4. **Pure Undithered Staging (`MUST`):** `work/staged/<id>/` `MUST` contain only `skin.json`, `theme.css`, `voice/`, and `sprites/<state>/1..N.png`. `sprites/` `MUST` hold clean, aligned, clamped, **undithered** RGBA frames.
5. **Single Ephemeral Zone (`MUST`):** All disposable outputs — `test_skin_pipeline.py` A/B sheets, `agnes_frame_edit.py` edits/proofs, and `align_frames.py` onion-skin QA — `MUST` default to `work/ab_tests/<id>/`. Deleting `work/ab_tests/` at any time `MUST NOT` lose any authoring master or staged asset.
6. **Zero-Residue Packing (`MUST`):** `pack_wgs.py --preset <json>` `MUST` run `normalize_sprites.py` and `bayer_dither.py` inside a Python `tempfile.TemporaryDirectory()` that auto-deletes on exit and write the final archive directly to `assets/skins/<id>.wgs`.
6. **Key Isolation & Spend Gate (`MUST`):** Generative scripts (`gemini_master.py`, `gemini_video_state.py`, `agnes_bw_matte.py`, `agnes_frame_edit.py`) `MUST` load `GEMINI_API_KEY` and `AGNES_API_KEY` strictly from `work/.env` (ignoring shell environment variables), support `--dry-run`, and halt on the first error with zero retry loops.

### 2.2 Assumptions
- Voice embeddings (`voice_manifest.json` + `*.safetensors`) are authored externally in `pocket-steer` and placed directly in `work/staged/<id>/voice/`.
- Standard Bayer dither preset is `scripts/skin_tools/presets/03b_chan_16_b8.json` (12-bit RGB444 `16/16/16`, `4,096` colors, `8x8` Bayer matrix, `0.75` strength).

### 2.3 Explicit Non-Goals (`OUT-OF-SCOPE`)
- Retaining normalized or Bayer-dithered frame copies on disk after packing (fully deterministic and reproducible in `< 5 s` from `work/staged/<id>/sprites/`).
- Committing any file under `work/` or `assets/skins/*.wgs` to Git (`assets/skins/*.wgs` ships via GitHub Release `assets-v1/skins.zip`).

---

## 3. System & Data-Flow Architecture

```mermaid
flowchart LR
    Vid["work/src_skin/&lt;id&gt;/videos/<br/>&lt;state&gt;_green.mp4"] -->|build_skins.py: extract| Green["key_color/green/&lt;state&gt;/f1..fN.png"]
    Green -->|Agnes B&W two-pass| Alphas["key_color/{white,black,alphas}/<br/>+ previews/{gif,png}/"]
    Alphas -->|align_frames --self-align + alpha_clamp| Exports["exports/&lt;state&gt;/1..N.png<br/>(clean undithered RGBA)"]
    Exports -.->|onion-skin QA / A-B| AB["work/ab_tests/&lt;id&gt;/<br/>(disposable scratch)"]
    Exports -->|mirror| Staged["work/staged/&lt;id&gt;/<br/>skin.json, theme.css, voice/, sprites/"]
    Staged -->|pack_wgs --preset 03b| Wgs["assets/skins/&lt;id&gt;.wgs"]
    Wgs -->|Script 2: pack_ci_assets.py + upload_ci_assets.ps1| CI["release/ci-assets/skins.zip<br/>-&gt; gh release assets-v1"]
    Wgs -->|Script 3: package_release.py --zip| Rel["release/word-gremlin-*.zip"]
```

### Canonical Directory Tree

```text
work/                                          # [GITIGNORED] Local production workspace
├── .env                                       # GEMINI_API_KEY & AGNES_API_KEY (strictly file-loaded)
├── .gitignore                                 # Defense-in-depth ignore (*.env)
├── README.md                                  # Quick operator index
├── archive/                                   # Cold backups of retired workspaces (e.g. src_skin_legacy_*.zip)
├── src_splash/                                # Splash screen authoring
│   ├── source/                                # Editable GIMP masters (*.xcf)
│   ├── masters/                               # Raw/generated high-res splash masters
│   └── exports/                               # Final splash candidates (promoted to assets/splash.png)
├── src_skin/<skin_id>/                        # Flat video-to-skin authoring root (Stages 0–3)
│   ├── reference/                             # Optional concept / character sheet
│   ├── masters/                               # Optional master_white.png, master_green.png, master_meta.json
│   ├── videos/                                # Source of truth: <state>_green.mp4 (8 states)
│   ├── frame_picks.json                       # Optional per-state exact 0-based frame indices (1..=32)
│   ├── key_color/
│   │   ├── green/<state>/                     # Extracted green-screen frames (f1..fN.png + .extracted_frames.json)
│   │   ├── white/<state>/                     # Agnes Pass A (#FFFFFF) mattes
│   │   ├── black/<state>/                     # Agnes Pass B (#000000) mattes
│   │   └── alphas/<state>/                    # True two-pass B&W straight-RGBA mattes
│   ├── previews/
│   │   ├── gif/                               # Animated state previews (<state>.gif)
│   │   └── png/                               # State strips (<state>_strip.png) & contact sheets (<state>_contact_sheet.png)
│   └── exports/<state>/                       # Auto-aligned, autocropped, clamped, undithered 1..N.png
├── staged/<skin_id>/                          # Pack-ready master (zero scratch allowed; kitty grandfathered)
│   ├── skin.json                              # Behavioral metadata, anchors, persona, state transitions (no sizes/counts)
│   ├── theme.css                              # --gremlin-* CSS tokens
│   ├── voice/                                 # Staged from pocket-steer (*.safetensors, voice_manifest.json)
│   └── sprites/<state>/                       # Clean, aligned, clamped, undithered 1..N.png
└── ab_tests/<skin_id>/                        # [EPHEMERAL] Safe to delete anytime
    ├── align/                                 # F1 Before/After onion-skins, GIFs, align_metrics.json
    ├── aligned/                               # Standalone align_frames.py output
    ├── edits_out/                             # Default agnes_frame_edit.py output
    ├── edits_work/                            # Default agnes_frame_edit.py intermediate passes
    ├── previews/                              # Default agnes_frame_edit.py preview GIFs/strips
    └── *                                      # test_skin_pipeline.py A/B comparison sheets & proofs

assets/skins/<skin_id>.wgs                     # [GITIGNORED] Final packed runtime archive
release/                                       # [GITIGNORED] CI asset bundles & portable zips
```

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Stage 0 — Scaffold (`init_skin.py`)
- **When:** Starting a new skin.
- **Where:** Creates `work/src_skin/<skin_id>/` with the exact 10 canonical subdirectories (`SKIN_ID_RE = ^[a-z0-9][a-z0-9_-]*$`).

### 4.2 Stage 1 — Master Rig (`gemini_master.py`)
- **When:** After placing concept art in `reference/`.
- **Where:** Reads `work/src_skin/<id>/reference/` -> writes `masters/master_white.png`, `master_green.png`, `master_meta.json`.

### 4.3 Stage 2A — Green-Screen Clips (`gemini_video_state.py`)
- **When:** After visual sign-off on `masters/master_green.png`.
- **Where:** Reads `masters/master_green.png` -> writes `videos/<state>_green.mp4` (`720 x 1280 px`, `24 fps`) and `key_color/green/<state>/f1..fN.png`.

### 4.4 Stage 2B — B&W Difference Matting (`agnes_bw_matte.py` + `extract.py`)
- **When:** Immediately after Stage 2A frame extraction (or automatically via `build_skins.py`).
- **Where:** Reads `key_color/green/<state>/` -> writes `key_color/{white,black,alphas}/<state>/f1..fN.png` and `previews/{gif,png}/`. Agnes calls are `$0.00` (free) and resumable via `--skip-existing`.

### 4.5 Stage 3 — Self-Alignment, Clamping & Surgical Fixes
- **When:** Turning raw `key_color/alphas/` into uniform, clean, aligned `1..N.png` exports (automated by `build_skins.py`).
- **Where:**
  - **Per-State Frame-1 ECC Self-Align (`align_frames.py --self-align`):** Registers Frame 1 of each state to `idle/f1`, applies each state's single rigid premultiplied-alpha warp uniformly across `f1..fN`, crops to a shared even-dimension morphological union bounding box (`--pad 16`), writes `exports/<state>/1..N.png`, and emits F1 Before/After onion-skin QA + `align_metrics.json` in `work/ab_tests/<id>/align/`.
  - **Vectorized Alpha Clamp (`alpha_clamp.py`):** Clamps `exports/<state>/1..N.png` (`low=38, high=204, gamma=1.0`).
  - **Surgical Frame Edit (broken frames only):** `agnes_frame_edit.py` (`--frames <N>`, `--white-only` for `$0.034` proofing only; full two-pass B&W matting required before promotion) -> writes to `work/ab_tests/<id>/edits_out/` and `edits_work/`.

### 4.6 Stage 4 — Staging Handoff (`src_skin` -> `staged`)
- **When:** Automatically mirrored by `build_skins.py` (or copied manually after surgical edits).
- **Where:** Mirror `work/src_skin/<id>/exports/` -> `work/staged/<id>/sprites/` alongside `skin.json`, `theme.css`, and `voice/`. Grandfathered skins without video clips (`kitty`) remain directly in `work/staged/<id>/`.
- **Optional Visual QA:** Run `test_skin_pipeline.py <id> --skip-alpha-clamp --presets 00_norm_only,03b_chan_16_b8 --skip-wgs` to inspect normalized vs. Bayer proofs in `work/ab_tests/<id>/`.

### 4.7 Stage 5 — Single-Command `.wgs` Pack & Verify (`pack_wgs.py`)
- **When:** Automatically executed by `build_skins.py` (or standalone for grandfathered skins).
- **Where:** Reads `work/staged/<id>/`, runs paired-cell affine `normalize_sprites.py` + `bayer_dither.py` (`03b_chan_16_b8.json`) inside an OS `tempfile.TemporaryDirectory()`, writes directly to `assets/skins/<id>.wgs`, and removes the temp dir automatically.
- **Command:**
  ```powershell
  .\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py `
    work\staged\<id> assets\skins\<id>.wgs `
    --preset scripts\skin_tools\presets\03b_chan_16_b8.json

  .\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py --verify assets\skins\<id>.wgs
  ```

### 4.8 Stage 6 — Three-Script Build & Release Distribution
- **Script 1 — Videos -> Staged -> `.wgs` (Zero Args):**
  ```powershell
  .\.venv\Scripts\python.exe scripts\app_scripts\build_skins.py
  ```
- **Script 2 — GitHub CI Assets (`assets-v1`):**
  ```powershell
  .\.venv\Scripts\python.exe scripts\app_scripts\pack_ci_assets.py --skip-quantize
  .\scripts\app_scripts\upload_ci_assets.ps1
  ```
- **Script 3 — Local Portable Release Zip:**
  ```powershell
  .\.venv\Scripts\python.exe scripts\app_scripts\package_release.py --zip
  ```

---

## 5. Consolidated Directory Ownership, Bounds & Ratings Table

| Slot | Canonical Path | Owner / Producer | Lifespan | Allowed Contents | Prohibited Contents |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `ENV_FILE` | `work/.env` | Designer | Permanent | `GEMINI_API_KEY`, `AGNES_API_KEY` | Committed secrets |
| `ARCHIVE_ROOT` | `work/archive/` | Archival backup | Cold backup | Timestamped legacy workspace `.zip` archives | Live build outputs |
| `SPLASH_ROOT` | `work/src_splash/{source,masters,exports}/` | Designer (GIMP 3) | Permanent | `.xcf`, raw PNG/JPEG, `splash*.png` | Skin assets |
| `SKIN_REF` | `work/src_skin/<id>/reference/` | Designer | Permanent | `>= 1` reference image | Generated outputs |
| `SKIN_MASTERS` | `work/src_skin/<id>/masters/` | `gemini_master.py` | Permanent | `master_white.png`, `master_green.png`, `master_meta.json` | Frame sequences |
| `SKIN_VIDEOS` | `work/src_skin/<id>/videos/` | `gemini_video_state.py` | Permanent | `<= 8` MP4 clips (`720 x 1280 px`, `24 fps`) + meta | Edits or proofs |
| `SKIN_KEY_COLOR` | `work/src_skin/<id>/key_color/{green,white,black,alphas}/<state>/` | Stage 2A / 2B | Permanent | `f1..fN.png` (`2 <= N <= 6` nominal) | Numbered `1..N.png` |
| `SKIN_PREVIEWS` | `work/src_skin/<id>/previews/{gif,png}/` | `agnes_bw_matte.py` | Permanent | `<state>.gif`, `<state>_strip.png` | `align/`, edit proofs |
| `SKIN_EXPORTS` | `work/src_skin/<id>/exports/<state>/` | Stage 3 (`align_frames --self-align` + `alpha_clamp`) | Permanent | Uniform `1..N.png` undithered RGBA (`32..=2048 px`) | Bayer-dithered frames |
| `STAGED_ROOT` | `work/staged/<id>/` | Stage 4 (`build_skins.py`) | Permanent | `skin.json`, `theme.css`, `voice/`, undithered `sprites/<state>/1..N.png` | `sprites_norm/`, `sprites_clamped/`, dithered PNGs |
| `AB_TESTS` | `work/ab_tests/<id>/` | QA / Edit / Align tools | Ephemeral | `align/`, `aligned/`, `edits_out/`, `edits_work/`, `previews/`, A/B reports | Sole copy of any master |
| `RUNTIME_WGS` | `assets/skins/<id>.wgs` | `pack_wgs.py` / `build_skins.py` | Runtime artifact | Verified `.wgs` v1 binary (`<= 64 MiB` per entry) | `work/out/*.wgs` |
| `RELEASE_OUT` | `release/` | `pack_ci_assets.py`, `package_release.py` | Build artifact | `ci-assets/*`, `SHA256SUMS.txt`, portable `.zip` | Raw source PNGs |

---

## 6. Annotated Reference Implementation

Canonical `work/src_skin/<skin_id>/` scaffolding (`scripts/skin_tools/scripts/init_skin.py`):

```python
import re
from pathlib import Path

SKIN_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")

SUBDIRS = (
    "reference",
    "masters",
    "videos",
    "key_color/green",
    "key_color/white",
    "key_color/black",
    "key_color/alphas",
    "previews/gif",
    "previews/png",
    "exports",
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
| `pack_wgs.py --preset` combined with `--frames-dir` | Prints `FAIL: --preset cannot be combined with --frames-dir.` and exits with code `1`. |
| Missing `work/staged/<id>/sprites/` during `pack_wgs.py --preset` | Raises `FileNotFoundError` before creating any `.wgs` file; temp dir is cleaned automatically. |
| Missing `GEMINI_API_KEY` or `AGNES_API_KEY` in `work/.env` | Halts immediately without reading shell env vars, printing secrets, or retrying. |
| Deleting `work/ab_tests/` between runs | Zero data loss; every permanent master remains intact in `src_skin/` and `staged/`. |
| Frame dimension mismatch across states | `pack_wgs.py` rejects the build loudly before writing `assets/skins/<id>.wgs`. |

**Known Trade-Offs & `TBD` Items:**
- Frame naming intentionally uses `f1..fN.png` in automated `key_color/` outputs and `1..N.png` in aligned `exports/` and `staged/*/sprites/` folders.
- Peak disk footprint per skin under `work/src_skin/<id>/` is uncharacterized (`TBD`); an 8-state skin with `720p` clips and `1K` B&W passes typically uses `250 MiB – 450 MiB`.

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
| `casting` | `6` | `true` | — |
| `fixed` | `5` | `false` | `idle` |
| `drag` | `2` | `true` | — |

> **Exact Frame Picking (`frame_picks.json`) & `skin.json` Contract:** When `work/src_skin/<id>/frame_picks.json` lists a state (e.g., `"drag": [19, 28, 37, 46]`), its index list (`1..=32` frames, arbitrary order) is the authoritative frame count and extraction plan for that state — overriding `STATE_SPECS` defaults. Editing a state's indices invalidates `.extracted_frames.json` and re-extracts/re-mattes only that state. `work/staged/<id>/skin.json` holds only behavioral/identity metadata (`id`, `name`, `author`, `fps`, `states` `loop`/`next`, `anchors`, `persona`) and is only required at `.wgs` pack time; `pack_wgs.py` auto-computes `frame_width`, `frame_height`, and `states.<state>.frames` directly from the staged PNGs when writing the archive `manifest.json`.

### Appendix B — Authoritative Tool Script I/O Map

| Script | Reads From | Writes To |
| :--- | :--- | :--- |
| `scripts/app_scripts/build_skins.py` | `work/src_skin/<id>/videos/`, optional `frame_picks.json` & `work/staged/<id>/skin.json` | `key_color/`, `exports/`, `work/staged/<id>/sprites/`, `assets/skins/<id>.wgs` |
| `scripts/skin_tools/scripts/make_contact_sheet.py` | `work/src_skin/<id>/videos/`, optional `frame_picks.json` | `work/src_skin/<id>/frame_picks.json`, `previews/png/<state>_contact_sheet.png` |
| `scripts/skin_tools/scripts/init_skin.py` | CLI `skin_id` | `work/src_skin/<id>/**` |
| `scripts/skin_tools/scripts/gemini_master.py` | `work/src_skin/<id>/reference/` | `work/src_skin/<id>/masters/` |
| `scripts/skin_tools/scripts/gemini_video_state.py` | `work/src_skin/<id>/masters/master_green.png` | `videos/`, `key_color/green/<state>/` |
| `scripts/skin_tools/scripts/agnes_bw_matte.py` | `key_color/green/<state>/` | `key_color/{white,black,alphas}/`, `previews/{gif,png}/` |
| `scripts/skin_tools/scripts/align_frames.py` | `--src-dir` (or `--self-align`) | `--output-dir` + `work/ab_tests/<id>/align/` |
| `scripts/skin_tools/scripts/agnes_frame_edit.py` | `exports/` (or `--source-dir`) | `work/ab_tests/<id>/{edits_out,edits_work,previews}/` |
| `scripts/skin_tools/scripts/test_skin_pipeline.py` | `work/staged/<id>/` | `work/ab_tests/<id>/` |
| `scripts/skin_tools/scripts/pack_wgs.py --preset` | `work/staged/<id>/` (via OS temp dir) | `assets/skins/<id>.wgs` |
| `scripts/app_scripts/pack_ci_assets.py` | `assets/` | `release/ci-assets/` (`skins.zip`, `SHA256SUMS.txt`, GGUFs) |
| `scripts/app_scripts/upload_ci_assets.ps1` | `release/ci-assets/` | GitHub Release `assets-v1` |
| `scripts/app_scripts/package_release.py` | `assets/`, `dist/`, `target/` | `release/` (portable `.zip`) |
