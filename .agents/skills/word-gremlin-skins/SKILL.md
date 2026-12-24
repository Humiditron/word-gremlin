---
name: word-gremlin-skins
description: >-
  End-to-end Word Gremlin desktop skin asset pipeline aligned with SPEC-WORK-001 v3.0.0:
  Gemini Nano Banana 2.1 Cel-Shaded Master -> Gemini Omni 1.2 Flash 720p green-screen clips
  -> optional make_contact_sheet.py frame picking -> build_skins.py (resumable Agnes 2.5
  Flash 1K B&W matting, extract.py, Per-State F1 ECC --self-align + global autocrop,
  alpha_clamp.py, paired-cell CIELAB normalize_sprites.py, 12-bit 03b Bayer dither, and
  pack_wgs.py verification) with optional GIMP 3 manual plug-ins.
---

# Word Gremlin Skins Pipeline (`word-gremlin-skins`)

Agent execution skill for creating and building **Word Gremlin** `.wgs` v1 desktop pet skins under the flat **`SPEC-WORK-001 v3.0.0`** workspace (`work/src_skin/<skin_id>/`).

- **Workspace directory contract:** [`docs/specs/SPEC-WORK-001.md`](../../../docs/specs/SPEC-WORK-001.md)
- **Script inventory & prerequisites:** [`scripts/skin_tools/README.md`](../../../scripts/skin_tools/README.md)
- **Step-by-step operator cookbook:** [`docs/HOW_TO_FILET_MIGNON.md`](../../../docs/HOW_TO_FILET_MIGNON.md)
- **Binary `.wgs` v1 format spec:** [`docs/WGS_SKIN_BIN_FORMAL_SPEC.md`](../../../docs/WGS_SKIN_BIN_FORMAL_SPEC.md)

## 1. Pipeline Flow & Mandatory Guardrails (`AGENTS.md §2.1`)

```mermaid
graph TD;
    Ref["0. init_skin.py + reference/"] --> Master["1. gemini_master.py: Nano Banana 2.1 (#FFFFFF + #00FF00)"];
    Master --> Approval{"User Approves Master + §2.1 Video Confirm?"};
    Approval -- "NO" --> Master;
    Approval -- "YES" --> Vid["2A. gemini_video_state.py: Omni 1.2 Flash 720p Green Clips"];
    Vid --> Picks["Optional: make_contact_sheet.py + frame_picks.json"];
    Picks --> ConfirmBW{"§2.1 Agnes B&W Confirm?"};
    ConfirmBW -- "YES" --> Build["2B–5. build_skins.py: Agnes 1K B&W -> align --self-align -> alpha_clamp -> normalize -> 03b Bayer -> pack_wgs"];
    Build --> Final["assets/skins/<skin_id>.wgs"];
```

1. **Zero Autonomous Retry Loops:** Never run retry/backoff loops on `429`/`503`/queue-full errors or "regenerate until good" loops. Stop after a single failed or defective call and report the sanitized error.
2. **Double-Confirmation Before Every Generative Stage:** Always run `--dry-run` first (`gemini_master.py`, `gemini_video_state.py`, `agnes_bw_matte.py`, or `build_skins.py --dry-run`), present exact model(s), call count, estimated cost, prompt(s), input(s), and output path(s), and wait for explicit user confirmation.
3. **Master Approval Gate:** Never chain from Stage 1 (`masters/master_white.png`, `masters/master_green.png`) into Stage 2A without explicit visual sign-off from the user.
4. **Secret Hygiene:** Keys (`GEMINI_API_KEY`, `AGNES_API_KEY`) load strictly from gitignored `work/.env`. Never print or log them.
5. **Confirm Before Overwriting Packed Skins:** Confirm before running live `build_skins.py` or `pack_wgs.py` when it will overwrite `work/staged/<skin_id>/sprites/` or `assets/skins/<skin_id>.wgs`.

## 2. Canonical 8 States

The 8 canonical skin states are `idle`, `blink`, `sniff`, `smug`, `thinking`, `casting`, `fixed`, and `drag` (each generated as an independent `720p` loop with `first_frame = last_frame = masters/master_green.png` and positive-only prompts; see [`docs/specs/SPEC-WORK-001.md`](../../../docs/specs/SPEC-WORK-001.md) for default frame counts, durations, and estimated per-state costs).

## 3. Agent Execution Sequence

Run all commands from the repository root (`.\.venv\Scripts\python.exe` on Windows):

1. **Stage 0 — Scaffold:** `init_skin.py <skin_id>` creates flat `work/src_skin/<skin_id>/{reference,masters,videos,key_color,previews,exports}`.
2. **Stage 1 — Cel-Shaded Master (`gemini-nano-banana-2.1`):** Run `gemini_master.py <skin_id> --dry-run`, obtain §2.1 confirmation, run live, inspect `masters/master_white.png` and `masters/master_green.png`, and **stop for user approval**.
3. **Stage 2A — `720p` Green-Screen Clips (`gemini-omni-1.2-flash` on `v1beta`):** Run `gemini_video_state.py <skin_id> --state <state> --resolution 720p --dry-run` (or `--all-states`), obtain §2.1 confirmation, and run live into `videos/<state>_green.mp4` + `key_color/green/<state>/f1..fN.png`.
4. **Optional Frame Picking:** Run `make_contact_sheet.py --skin <skin_id>` to render `previews/png/<state>_contact_sheet.png` and seed `frame_picks.json` (edit 0-based indices as needed before matting).
5. **Stages 2B–5 — Automated Video-to-Skin Build (`build_skins.py`):**
   - Run `scripts/app_scripts/build_skins.py --skin <skin_id> --dry-run` and obtain §2.1 confirmation for pending Agnes B&W calls (`$0.00` free, resumable via `--skip-existing`).
   - Run `scripts/app_scripts/build_skins.py --skin <skin_id>` to execute: keyframe extraction → `agnes_bw_matte.py --skip-existing` + `extract.py` → `align_frames.py --self-align` (Per-State F1 ECC + global autocrop) → `alpha_clamp.py` (`38/204/1.0`) → mirror clean undithered PNGs to `work/staged/<skin_id>/sprites/` → `pack_wgs.py --verify` (ephemeral paired-cell Huber-IRLS CIELAB normalization + 12-bit `03b_chan_16_b8.json` Bayer dither → `assets/skins/<skin_id>.wgs`).
   - For single-frame touch-ups, use `agnes_frame_edit.py` (`--white-only` for proofing; full B&W matte before promotion). For manual GIMP 3 overrides, use the optional plug-ins listed in [`scripts/skin_tools/README.md`](../../../scripts/skin_tools/README.md).
