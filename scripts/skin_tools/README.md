# Word Gremlin — Skin Authoring Tools & Optional GIMP Plug-ins

This directory contains the **git-tracked** asset-authoring scripts (`scripts/skin_tools/scripts/`), versioned Bayer presets (`scripts/skin_tools/presets/`), and optional GIMP 3 plug-ins (`scripts/skin_tools/gimp_plugins/`) used to produce Word Gremlin pixel-art skins.

Generated workspaces, intermediate frames, videos, and API keys stay isolated inside the **gitignored** `work/` directory (`work/.env`, `work/src_skin/<skin_id>/`, `work/src_splash/`, `work/staged/<skin_id>/`, `work/ab_tests/<skin_id>/`; see [`docs/specs/SPEC-WORK-001.md`](../../docs/specs/SPEC-WORK-001.md) and the end-to-end cookbook in [`docs/HOW_TO_FILET_MIGNON.md`](../../docs/HOW_TO_FILET_MIGNON.md)).

For zero-arg batch builds from videos to staged & packed `.wgs` archives, run `scripts/app_scripts/build_skins.py`.

## Directory Layout

```text
scripts/skin_tools/
├── README.md
├── scripts/
│   ├── _skin_common.py             # Shared atomic writes, natural frame sort, work/.env loaders, GIF helper
│   ├── init_skin.py                # Stage 0: Scaffold flat work/src_skin/<skin_id>/
│   ├── gemini_master.py            # Stage 1: Generate master_white.png + local master_green.png
│   ├── gemini_video_state.py       # Stage 2A: Generate 720p green-screen clips + extract keyframes
│   ├── agnes_bw_matte.py           # Stage 2B: Agnes 1K B&W passes ($0.00 free) + extract.py + GIF/strip
│   ├── extract.py                  # Standalone two-pass White/Black difference matte -> RGBA PNG
│   ├── align_frames.py             # Stage 3A: Per-State F1 ECC --self-align + global autocrop / ref align
│   ├── alpha_clamp.py              # Stage 3B: Clamp alpha haze (38) & solidify interior body (204)
│   ├── agnes_frame_edit.py         # Optional surgical single-frame edit + B&W matte + alpha clamp
│   ├── make_contact_sheet.py       # Generate numbered video contact sheets & seed frame_picks.json
│   ├── normalize_sprites.py        # Paired-cell Huber-IRLS affine CIELAB normalization
│   ├── bayer_dither.py             # Ordered Bayer dithering (channel or palette; default 03b 12-bit)
│   ├── pack_wgs.py                 # Validate & pack .wgs binary skin archive (--preset, --verify)
│   └── test_skin_pipeline.py       # A/B proof harness (norm proof, alignment GIFs, Bayer matrix)
├── presets/                        # Versioned Bayer JSON presets (default: 03b_chan_16_b8.json)
└── gimp_plugins/                   # Optional manual GIMP 3.2 Python plug-ins
    ├── install_gimp_plugins.py
    ├── wg-alpha-level-clamp/
    ├── wg-autocrop-center-groups/
    └── wg-export-layers-by-group/
```

## Quick Reference

| Tool | Stage / Domain | Purpose |
| :--- | :--- | :--- |
| [_skin_common.py](scripts/_skin_common.py) | Shared Helper | Atomic file writes, natural frame sort keys, `work/.env` API key loaders, and palette-quantized GIF frame builder |
| [init_skin.py](scripts/init_skin.py) | Stage 0 | Scaffolds flat `work/src_skin/<skin_id>/` (`reference/`, `masters/`, `videos/`, `key_color/`, `previews/`, `exports/`) |
| [gemini_master.py](scripts/gemini_master.py) | Stage 1 | Generates `master_white.png` (`gemini-nano-banana-2.1`) & local `master_green.png` |
| [gemini_video_state.py](scripts/gemini_video_state.py) | Stage 2A | Generates `720p` green-screen state videos (`gemini-omni-1.2-flash`) & extracts keyframes into `key_color/green/` |
| [agnes_bw_matte.py](scripts/agnes_bw_matte.py) | Stage 2B | Runs Agnes `1K` `#FFFFFF`/`#000000` passes (`$0.00` free, `--skip-existing`), mattes via `extract.py`, builds previews |
| [extract.py](scripts/extract.py) | Matting Utility | Computes straight RGBA PNG from White-bg + Black-bg image pair |
| [align_frames.py](scripts/align_frames.py) | Stage 3A | Per-State Frame-1 ECC `--self-align` + morphological global union autocrop (or `--ref-dir` lock) + onion-skin QA |
| [alpha_clamp.py](scripts/alpha_clamp.py) | Stage 3B | Clamps alpha haze (`<=38 -> 0`) and solidifies interior body (`>=204 -> 255`) |
| [agnes_frame_edit.py](scripts/agnes_frame_edit.py) | Surgical Edit | Selective single-frame edit (`--white-only` for proofing; full B&W matting required before promotion) |
| [make_contact_sheet.py](scripts/make_contact_sheet.py) | Stage 2A QA | Renders numbered video contact sheets & seeds `frame_picks.json` without overwriting manual picks |
| [normalize_sprites.py](scripts/normalize_sprites.py) | Pre-Pack Step 1 | Paired-cell Huber-IRLS affine CIELAB color/luminance normalization (`knee=95.0`) |
| [bayer_dither.py](scripts/bayer_dither.py) | Pre-Pack Step 2 | Ordered Bayer dithering (default `presets/03b_chan_16_b8.json`: 12-bit `16/16/16`, `8x8` Bayer, `0.75` strength) |
| [pack_wgs.py](scripts/pack_wgs.py) | Stage 5 | Runs ephemeral normalize + Bayer dither (`--preset`) and packs/verifies `assets/skins/<id>.wgs` |
| [test_skin_pipeline.py](scripts/test_skin_pipeline.py) | QA / A/B | Generates normalized proofs, alignment GIFs, and preset comparison matrices in `work/ab_tests/<skin>/` |
| [install_gimp_plugins.py](gimp_plugins/install_gimp_plugins.py) | Optional GIMP 3 | Installs optional Word Gremlin plug-ins into `%APPDATA%\GIMP\3.2\plug-ins` |

## Prerequisites & Environment

- **Python 3.14+** with `pillow`, `numpy`, `opencv-python-headless`, `scikit-image`, `pydantic` (plus `google-genai` / `requests` for generative scripts).
- **`ffmpeg` & `ffprobe`** on `PATH` (for frame extraction in `gemini_video_state.py` / `build_skins.py`).
- **`work/.env`** containing `GEMINI_API_KEY` and `AGNES_API_KEY` (strictly file-loaded, never committed).

For full stage-by-stage recipes and the 3-script master workflow (`build_skins.py`, `pack_ci_assets.py` + `upload_ci_assets.ps1`, `package_release.py`), see [`docs/HOW_TO_FILET_MIGNON.md`](../../docs/HOW_TO_FILET_MIGNON.md) and [`docs/WGS_SKIN_BIN_FORMAL_SPEC.md`](../../docs/WGS_SKIN_BIN_FORMAL_SPEC.md).
