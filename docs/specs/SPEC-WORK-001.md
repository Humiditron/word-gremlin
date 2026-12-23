# Word Gremlin Asset Production Workspace & Skin Pipeline Specification (`work/`)

| Field | Value |
| :--- | :--- |
| **Document ID** | `SPEC-WORK-001` |
| **Version** | `2.1.0` |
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

---

## 1. Plain-Language Summary & Scope

`work/` is a gitignored local production workspace split into exactly **four** top-level directories: `src_splash/` (splash art), `src_skin/<id>/` (raw authoring masters), `staged/<id>/` (clean, undithered pack-ready masters), and `ab_tests/<id>/` (disposable QA, edits, proofs, and alignment scratch). Packed runtime `.wgs` archives write directly to `assets/skins/<id>.wgs`, never into `work/`. Keeping `work/staged/<id>/sprites/` strictly undithered lets a single `pack_wgs.py --preset` command normalize, Bayer-dither in an OS temp folder, and pack `.wgs` with zero leftover directories, while keeping `test_skin_pipeline.py` free of double-dithering.

**Scope:**
- **In Scope:** Canonical `work/` directory tree, per-directory ownership ("what, when, where"), stage-by-stage tool I/O boundaries, single-command `.wgs` build, and release distribution (`pack_ci_assets.py` + `package_release.py`).
- **Out of Scope:** Binary `.wgs` container layout (`docs/WGS_SKIN_BIN_FORMAL_SPEC.md`), repository root structure (`docs/specs/SPEC-REPO-001.md`), and upstream voice model training (`pocket-steer`).

---

## 2. Principles, Assumptions & Non-Goals

### 2.1 Core Principles
1. **Strict Four-Bucket Root (`MUST`):** Top-level directories inside `work/` `MUST` be limited exclusively to `src_splash/`, `src_skin/`, `staged/`, and `ab_tests/`. Scripts `MUST NOT` create `work/out/`, `work/tmp/`, `work/skins/`, or `work/v3_stage/`.
2. **Pure Authoring Masters (`MUST`):** `work/src_skin/<id>/` `MUST` contain only `reference/`, `masters/`, `gimp/`, and `assets/{videos,key_color,previews,exports}`. Editing, alignment, and proofing scripts `MUST NOT` create extra directories (such as `edits/`, `exports_cleaned/`, `alphas_aligned/`, `final_sprites/`, or `proofs_*/`) inside `work/src_skin/<id>/assets/`.
3. **Pure Undithered Staging (`MUST`):** `work/staged/<id>/` `MUST` contain only `skin.json`, `theme.css`, `voice/`, and `sprites/<state>/1..N.png`. `sprites/` `MUST` hold clean, aligned, **undithered** RGBA frames. Scripts `MUST NOT` write `sprites_norm/`, `sprites_clamped/`, or Bayer-dithered frames into `work/staged/<id>/`.
4. **Single Ephemeral Zone (`MUST`):** All disposable outputs — `test_skin_pipeline.py` A/B sheets, `agnes_frame_edit.py` edits/proofs, and `align_frames.py` aligned frames/onion-skins — `MUST` default to `work/ab_tests/<id>/`. Deleting `work/ab_tests/` at any time `MUST NOT` lose any authoring master or staged asset.
5. **Zero-Residue Packing (`MUST`):** `pack_wgs.py --preset <json>` `MUST` run `normalize_sprites.py` and `bayer_dither.py` inside a Python `tempfile.TemporaryDirectory()` that auto-deletes on exit and write the final archive directly to `assets/skins/<id>.wgs`.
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
    Ref["work/src_skin/&lt;id&gt;/reference/"] -->|Stage 1| Masters["masters/<br/>master_white + master_green"]
    Masters -->|Stage 2A| Vid["assets/videos/<br/>+ key_color/green/"]
    Vid -->|Stage 2B| Alphas["assets/key_color/{white,black,alphas}/<br/>+ previews/{gif,png}/"]
    Alphas -->|Stage 3: GIMP / align_frames / surgical edit| Exports["assets/exports/&lt;state&gt;/1..N.png<br/>(clean undithered RGBA)"]
    Exports -.->|ephemeral QA / edits / align| AB["work/ab_tests/&lt;id&gt;/<br/>(disposable scratch)"]
    Exports -->|Stage 4: copy| Staged["work/staged/&lt;id&gt;/<br/>skin.json, theme.css, voice/, sprites/"]
    Staged -->|QA: test_skin_pipeline.py| AB
    Staged -->|Stage 5: pack_wgs.py --preset| Wgs["assets/skins/&lt;id&gt;.wgs"]
    Wgs -->|Stage 6A: pack_ci_assets.py| CI["release/ci-assets/skins.zip<br/>-&gt; gh release assets-v1"]
    Wgs -->|Stage 6B: package_release.py --zip| Rel["release/word-gremlin-*.zip"]
```

### Canonical Directory Tree

```text
work/                                          # [GITIGNORED] Local production workspace
├── .env                                       # GEMINI_API_KEY & AGNES_API_KEY (strictly file-loaded)
├── .gitignore                                 # Defense-in-depth ignore (*.env)
├── README.md                                  # Quick operator index
├── src_splash/                                # Splash screen authoring
│   ├── source/                                # Editable GIMP masters (*.xcf)
│   ├── masters/                               # Raw/generated high-res splash masters
│   └── exports/                               # Final splash candidates (promoted to assets/splash.png)
├── src_skin/<skin_id>/                        # Permanent authoring masters (Stages 0–3)
│   ├── reference/                             # Input concept / character sheet
│   ├── masters/                               # master_white.png, master_green.png, master_meta.json
│   ├── gimp/                                  # Manual GIMP 3 projects (*.xcf)
│   └── assets/
│       ├── videos/                            # <state>_green.mp4 (720p) + video_states_meta.json
│       ├── key_color/
│       │   ├── green/<state>/                 # Extracted green-screen frames (f1..fN.png)
│       │   ├── white/<state>/                 # Pass A (#FFFFFF) mattes (f1..fN.png)
│       │   ├── black/<state>/                 # Pass B (#000000) mattes (f1..fN.png)
│       │   └── alphas/<state>/                # Raw straight-RGBA mattes (f1..fN.png)
│       ├── previews/
│       │   ├── gif/                           # Stage 2B animated previews (<state>.gif)
│       │   └── png/                           # Stage 2B glance strips (<state>_strip.png)
│       └── exports/<state>/                   # Final clean, aligned, undithered RGBA (1..N.png)
├── staged/<skin_id>/                          # Pack-ready master (Stage 4 — zero scratch allowed)
│   ├── skin.json                              # Metadata, persona, state map
│   ├── theme.css                              # --gremlin-* CSS tokens
│   ├── voice/                                 # Staged from pocket-steer (*.safetensors, voice_manifest.json)
│   └── sprites/<state>/                       # Clean, aligned, undithered 1..N.png (mirror of assets/exports/)
└── ab_tests/<skin_id>/                        # [EPHEMERAL] Safe to delete anytime
    ├── aligned/                               # Default align_frames.py output
    ├── align/                                 # Default align_frames.py onion-skin QA (frames/, gif/, png/)
    ├── edits_out/                             # Default agnes_frame_edit.py output
    ├── edits_work/                            # Default agnes_frame_edit.py intermediate passes
    ├── previews/                              # Default agnes_frame_edit.py preview GIFs/strips
    └── *                                      # test_skin_pipeline.py A/B comparison sheets & proofs

assets/skins/<skin_id>.wgs                     # [GITIGNORED] Final packed runtime archive (Stage 5)
release/                                       # [GITIGNORED] CI asset bundles & portable zips (Stage 6)
```

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Stage 0 — Scaffold (`init_skin.py`)
- **When:** Starting a new skin.
- **Where:** Creates `work/src_skin/<skin_id>/` with the exact 11 canonical subdirectories (`SKIN_ID_RE = ^[a-z0-9][a-z0-9_-]*$`).

### 4.2 Stage 1 — Master Rig (`gemini_master.py`)
- **When:** After placing concept art in `reference/`.
- **Where:** Reads `work/src_skin/<id>/reference/` -> writes `masters/master_white.png`, `master_green.png`, `master_meta.json`.

### 4.3 Stage 2A — Green-Screen Clips (`gemini_video_state.py`)
- **When:** After visual sign-off on `masters/master_green.png`.
- **Where:** Reads `masters/master_green.png` -> writes `assets/videos/<state>_green.mp4` (`720 x 1280 px`, `24 fps`) and `assets/key_color/green/<state>/f1..fN.png`.

### 4.4 Stage 2B — B&W Difference Matting (`agnes_bw_matte.py` + `extract.py`)
- **When:** Immediately after Stage 2A frame extraction.
- **Where:** Reads `assets/key_color/green/<state>/` -> writes `assets/key_color/{white,black,alphas}/<state>/f1..fN.png` and `assets/previews/{gif,png}/`.

### 4.5 Stage 3 — Alignment, Clamping & Surgical Fixes
- **When:** Turning raw `assets/key_color/alphas/` into uniform, clean, aligned `1..N.png` exports.
- **Where:**
  - **Manual GIMP 3:** `.xcf` in `gimp/` -> export to `assets/exports/<state>/1..N.png`.
  - **Local Clamp + Math Align (`$0.00`):** `alpha_clamp.py` (`low=38, high=204, gamma=1.0`) + `align_frames.py` -> writes to `work/ab_tests/<id>/aligned/` + onion-skin QA in `work/ab_tests/<id>/align/`.
  - **Surgical Frame Edit (broken frames only):** `agnes_frame_edit.py` (`--frames <N>`, `--white-only` for `$0.034` proofing) -> writes to `work/ab_tests/<id>/edits_out/` and `edits_work/`.
  - **Promotion:** Copy verified frames into `work/src_skin/<id>/assets/exports/<state>/1..N.png`, then delete `work/ab_tests/<id>/`.

### 4.6 Stage 4 — Staging Handoff (`src_skin` -> `staged`)
- **When:** Whenever `assets/exports/` is approved.
- **Where:** Copy `work/src_skin/<id>/assets/exports/` -> `work/staged/<id>/sprites/` alongside `skin.json`, `theme.css`, and `voice/`.
- **Optional Visual QA:** Run `test_skin_pipeline.py <id> --skip-alpha-clamp --presets 00_norm_only,03b_chan_16_b8 --skip-wgs` to inspect normalized vs. Bayer proofs in `work/ab_tests/<id>/`.

### 4.7 Stage 5 — Single-Command `.wgs` Pack & Verify (`pack_wgs.py`)
- **When:** Building a runtime skin archive from `work/staged/<id>/`.
- **Where:** Reads `work/staged/<id>/`, runs paired-cell affine `normalize_sprites.py` + `bayer_dither.py` inside an OS `tempfile.TemporaryDirectory()`, writes directly to `assets/skins/<id>.wgs`, and removes the temp dir automatically.
- **Command:**
  ```powershell
  .\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py `
    work\staged\<id> assets\skins\<id>.wgs `
    --preset scripts\skin_tools\presets\03b_chan_16_b8.json

  .\.venv\Scripts\python.exe scripts\skin_tools\scripts\pack_wgs.py --verify assets\skins\<id>.wgs
  ```

### 4.8 Stage 6 — Release Distribution
- **GitHub CI / Tagged Releases (`assets-v1`):**
  ```powershell
  .\.venv\Scripts\python.exe scripts\app_scripts\pack_ci_assets.py --skip-quantize
  gh release upload assets-v1 release\ci-assets\skins.zip release\ci-assets\SHA256SUMS.txt --clobber
  ```
- **Local Portable Release Zip:**
  ```powershell
  .\.venv\Scripts\python.exe scripts\app_scripts\package_release.py --zip
  ```

---

## 5. Consolidated Directory Ownership, Bounds & Ratings Table

| Slot | Canonical Path | Owner / Producer | Lifespan | Allowed Contents | Prohibited Contents |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `ENV_FILE` | `work/.env` | Designer | Permanent | `GEMINI_API_KEY`, `AGNES_API_KEY` | Committed secrets |
| `SPLASH_ROOT` | `work/src_splash/{source,masters,exports}/` | Designer (GIMP 3) | Permanent | `.xcf`, raw PNG/JPEG, `splash*.png` | Skin assets |
| `SKIN_REF` | `work/src_skin/<id>/reference/` | Designer | Permanent | `>= 1` reference image | Generated outputs |
| `SKIN_MASTERS` | `work/src_skin/<id>/masters/` | `gemini_master.py` | Permanent | `master_white.png`, `master_green.png`, `master_meta.json` | Frame sequences |
| `SKIN_GIMP` | `work/src_skin/<id>/gimp/` | Designer (GIMP 3) | Permanent | `*.xcf` projects | Exported PNGs |
| `SKIN_VIDEOS` | `work/src_skin/<id>/assets/videos/` | `gemini_video_state.py` | Permanent | `<= 8` MP4 clips (`720 x 1280 px`, `24 fps`) + meta | Edits or proofs |
| `SKIN_KEY_COLOR` | `work/src_skin/<id>/assets/key_color/{green,white,black,alphas}/<state>/` | Stage 2A / 2B | Permanent | `f1..fN.png` (`2 <= N <= 6` nominal) | Numbered `1..N.png` |
| `SKIN_PREVIEWS` | `work/src_skin/<id>/assets/previews/{gif,png}/` | `agnes_bw_matte.py` | Permanent | `<state>.gif`, `<state>_strip.png` | `align/`, edit proofs |
| `SKIN_EXPORTS` | `work/src_skin/<id>/assets/exports/<state>/` | Stage 3 promotion | Permanent | Uniform `1..N.png` undithered RGBA (`32..=2048 px`) | Bayer-dithered frames |
| `STAGED_ROOT` | `work/staged/<id>/` | Stage 4 handoff | Permanent | `skin.json`, `theme.css`, `voice/`, undithered `sprites/<state>/1..N.png` | `sprites_norm/`, `sprites_clamped/`, dithered PNGs |
| `AB_TESTS` | `work/ab_tests/<id>/` | QA / Edit / Align tools | Ephemeral | `aligned/`, `align/`, `edits_out/`, `edits_work/`, `previews/`, A/B reports | Sole copy of any master |
| `RUNTIME_WGS` | `assets/skins/<id>.wgs` | `pack_wgs.py` | Runtime artifact | Verified `.wgs` v1 binary (`<= 64 MiB` per entry) | `work/out/*.wgs` |
| `RELEASE_OUT` | `release/` | `pack_ci_assets.py`, `package_release.py` | Build artifact | `ci-assets/skins.zip`, `SHA256SUMS.txt`, portable `.zip` | Raw source PNGs |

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
| `pack_wgs.py --preset` combined with `--frames-dir` | Prints `FAIL: --preset cannot be combined with --frames-dir.` and exits with code `1`. |
| Missing `work/staged/<id>/sprites/` during `pack_wgs.py --preset` | Raises `FileNotFoundError` before creating any `.wgs` file; temp dir is cleaned automatically. |
| Missing `GEMINI_API_KEY` or `AGNES_API_KEY` in `work/.env` | Halts immediately without reading shell env vars, printing secrets, or retrying. |
| Deleting `work/ab_tests/` between runs | Zero data loss; every permanent master remains intact in `src_skin/` and `staged/`. |
| Frame dimension mismatch across states | `pack_wgs.py` rejects the build loudly before writing `assets/skins/<id>.wgs`. |

**Known Trade-Offs & `TBD` Items:**
- Frame naming intentionally uses `f1..fN.png` in automated `assets/key_color/` outputs and `1..N.png` in curated `assets/exports/` and `staged/*/sprites/` folders.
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
| `casting` | `4` | `true` | — |
| `fixed` | `4` | `false` | `idle` |
| `drag` | `2` | `true` | — |

### Appendix B — Authoritative Tool Script I/O Map

| Script | Reads From | Writes To |
| :--- | :--- | :--- |
| `scripts/skin_tools/scripts/init_skin.py` | CLI `skin_id` | `work/src_skin/<id>/**` |
| `scripts/skin_tools/scripts/gemini_master.py` | `work/src_skin/<id>/reference/` | `work/src_skin/<id>/masters/` |
| `scripts/skin_tools/scripts/gemini_video_state.py` | `work/src_skin/<id>/masters/master_green.png` | `assets/videos/`, `assets/key_color/green/<state>/` |
| `scripts/skin_tools/scripts/agnes_bw_matte.py` | `assets/key_color/green/<state>/` | `assets/key_color/{white,black,alphas}/`, `assets/previews/{gif,png}/` |
| `scripts/skin_tools/scripts/align_frames.py` | `--src-dir` + `assets/exports/` | `work/ab_tests/<id>/{aligned,align}/` |
| `scripts/skin_tools/scripts/agnes_frame_edit.py` | `assets/exports/` (or `--source-dir`) | `work/ab_tests/<id>/{edits_out,edits_work,previews}/` |
| `scripts/skin_tools/scripts/test_skin_pipeline.py` | `work/staged/<id>/` | `work/ab_tests/<id>/` |
| `scripts/skin_tools/scripts/pack_wgs.py --preset` | `work/staged/<id>/` (via OS temp dir) | `assets/skins/<id>.wgs` |
| `scripts/app_scripts/pack_ci_assets.py` | `assets/` | `release/ci-assets/` (`skins.zip`, `SHA256SUMS.txt`) |
| `scripts/app_scripts/package_release.py` | `assets/`, `dist/`, `target/` | `release/` (portable `.zip`) |
