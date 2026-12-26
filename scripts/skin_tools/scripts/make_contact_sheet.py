#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       make_contact_sheet.py             ||#
#||  Abstract:   Numbered video contact sheets.    ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

r"""Generate numbered video contact sheets and seed ``frame_picks.json`` configs.

Reads ``work/src_skin/<skin>/videos/<state>_green.mp4`` clips, seeds any missing
states in ``work/src_skin/<skin>/frame_picks.json`` with the default smart-picked
frame indices (never overwriting manual edits), and renders numbered contact sheets
to ``work/src_skin/<skin>/previews/png/<state>_contact_sheet.png``.

Typical workflow::

    .\.venv\Scripts\python.exe scripts\skin_tools\scripts\make_contact_sheet.py --skin gremlin
    # Inspect previews/png/<state>_contact_sheet.png and edit frame_picks.json
    .\.venv\Scripts\python.exe scripts\app_scripts\build_skins.py --skin gremlin
"""

__all__ = [
    "DEFAULT_COLS",
    "DEFAULT_TILE_WIDTH",
    "FRAME_PICKS_FILENAME",
    "STATE_ORDER",
    "ProcessOptions",
    "SheetStyle",
    "build_contact_sheet",
    "main",
    "parse_args",
    "process_skin",
]

import argparse
import json
from collections import Counter
from dataclasses import dataclass
from pathlib import Path
from typing import Any

import cv2
from _skin_common import atomic_write_text
from gemini_video_state import (
    EXTRACTED_STAMP_NAME,
    STATE_SPECS,
    select_smart_keyframe_indices,
)
from PIL import Image, ImageDraw, ImageFont

SCRIPTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parents[2]

STATE_ORDER = (
    "idle",
    "blink",
    "sniff",
    "smug",
    "thinking",
    "casting",
    "fixed",
    "drag",
)
FRAME_PICKS_FILENAME = "frame_picks.json"
DEFAULT_COLS = 9
DEFAULT_TILE_WIDTH = 180


@dataclass(frozen=True, slots=True)
class SheetStyle:
    """Layout parameters for numbered contact sheet rendering."""

    cols: int = DEFAULT_COLS
    tile_width: int = DEFAULT_TILE_WIDTH
    label_height: int = 26
    padding: int = 8


@dataclass(frozen=True, slots=True)
class ProcessOptions:
    """Per-run options for ``process_skin``."""

    states_filter: tuple[str, ...] = ()
    config_path: Path | None = None
    write_config: bool = True
    render_sheets: bool = True
    style: SheetStyle = SheetStyle()


def _resolve_frame_counts(
    skin_id: str, work_root: Path, states: tuple[str, ...]
) -> dict[str, int]:
    skin_json = work_root / "staged" / skin_id / "skin.json"
    staged_states: dict[str, object] = {}
    if skin_json.is_file():
        manifest = json.loads(skin_json.read_text(encoding="utf-8-sig"))
        raw = manifest.get("states")
        if isinstance(raw, dict):
            staged_states = raw

    counts: dict[str, int] = {}
    for st in states:
        entry = staged_states.get(st)
        raw_n = entry.get("frames") if isinstance(entry, dict) else None
        counts[st] = (
            int(raw_n)
            if isinstance(raw_n, int) and raw_n >= 1
            else int(STATE_SPECS[st]["frames"])
        )
    return counts


def _load_existing_picks(cfg_path: Path) -> dict[str, list[int]]:
    if not cfg_path.is_file():
        return {}
    payload = json.loads(cfg_path.read_text(encoding="utf-8-sig"))
    if not isinstance(payload, dict):
        raise TypeError(f"FAIL: {cfg_path} must be a JSON object mapping state -> list")
    picks: dict[str, list[int]] = {}
    for key, val in payload.items():
        if isinstance(key, str) and isinstance(val, list):
            picks[key] = [int(i) for i in val]
    return picks


def _load_font() -> ImageFont.FreeTypeFont | ImageFont.ImageFont:
    for name in ("consola.ttf", "DejaVuSansMono.ttf", "arial.ttf"):
        try:
            return ImageFont.truetype(name, 16)
        except OSError:
            continue
    return ImageFont.load_default()


def _decode_rgb_frames(mp4_path: Path) -> tuple[list[Any], float]:
    cap = cv2.VideoCapture(str(mp4_path))
    if not cap.isOpened():
        raise RuntimeError(f"FAIL: cv2.VideoCapture could not open {mp4_path}")
    fps = float(cap.get(cv2.CAP_PROP_FPS) or 24.0)
    frames: list[Any] = []
    try:
        while True:
            ok, bgr = cap.read()
            if not ok:
                break
            frames.append(cv2.cvtColor(bgr, cv2.COLOR_BGR2RGB))
    finally:
        cap.release()
    if not frames:
        raise RuntimeError(f"FAIL: Video contains 0 decodable frames: {mp4_path}")
    return frames, fps


def build_contact_sheet(
    mp4_path: Path,
    out_path: Path,
    *,
    active_picks: list[int],
    is_custom: bool = False,
    style: SheetStyle | None = None,
) -> tuple[int, int, int]:
    """Render a numbered contact sheet PNG for every frame in ``mp4_path``.

    Args:
        mp4_path: Source MP4 clip path.
        out_path: Destination PNG path.
        active_picks: Active 0-based frame indices highlighted on the sheet.
        is_custom: When ``True``, highlights picks in green; otherwise orange.
        style: Optional grid layout configuration.

    Returns:
        Tuple of ``(sheet_width, sheet_height, total_frames)``.
    """
    cfg = style or SheetStyle()
    frames, fps = _decode_rgb_frames(mp4_path)
    total = len(frames)
    rows = (total + cfg.cols - 1) // cfg.cols
    h0, w0 = frames[0].shape[:2]
    tile_h = round(cfg.tile_width * h0 / w0)
    cell_w = cfg.tile_width + cfg.padding
    cell_h = tile_h + cfg.label_height + cfg.padding

    sheet_w = cfg.cols * cell_w + cfg.padding
    sheet_h = rows * cell_h + cfg.padding
    sheet = Image.new("RGB", (sheet_w, sheet_h), (24, 24, 28))
    draw = ImageDraw.Draw(sheet)
    font = _load_font()

    pick_counts = Counter(active_picks)
    header_pick = (36, 150, 72) if is_custom else (210, 120, 20)
    border_pick = (80, 225, 120) if is_custom else (255, 175, 40)

    for idx, rgb in enumerate(frames):
        r, c = divmod(idx, cfg.cols)
        x = cfg.padding + c * cell_w
        y = cfg.padding + r * cell_h
        tile = Image.fromarray(rgb).resize(
            (cfg.tile_width, tile_h), Image.Resampling.LANCZOS
        )
        sheet.paste(tile, (x, y + cfg.label_height))

        hits = pick_counts.get(idx, 0)
        bg = header_pick if hits > 0 else (40, 42, 48)
        draw.rectangle(
            [x, y, x + cfg.tile_width - 1, y + cfg.label_height - 1], fill=bg
        )
        suffix = f" x{hits}" if hits > 1 else (" *" if hits == 1 else "")
        tag = f"#{idx:02d} ({idx / fps:.2f}s){suffix}"
        draw.text((x + 6, y + 5), tag, fill=(255, 255, 255), font=font)
        if hits > 0:
            draw.rectangle(
                [x, y, x + cfg.tile_width - 1, y + cfg.label_height + tile_h - 1],
                outline=border_pick,
                width=3,
            )

    out_path.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out_path)
    return sheet_w, sheet_h, total


def _maybe_stamp_existing_green_cache(
    skin_root: Path, state: str, indices: list[int]
) -> None:
    g_dir = skin_root / "key_color" / "green" / state
    stamp_path = g_dir / EXTRACTED_STAMP_NAME
    if not g_dir.is_dir() or stamp_path.is_file():
        return
    existing = {p.name for p in g_dir.glob("f*.png")}
    expected = {f"f{i}.png" for i in range(1, len(indices) + 1)}
    if existing == expected:
        atomic_write_text(stamp_path, json.dumps({"indices": indices}, indent=2) + "\n")


def process_skin(
    skin_id: str,
    work_root: Path,
    *,
    options: ProcessOptions | None = None,
) -> tuple[Path, list[Path]]:
    """Seed ``frame_picks.json`` and render contact sheets for one skin.

    Args:
        skin_id: Skin folder name under ``work/src_skin/``.
        work_root: Path to the repository ``work/`` directory.
        options: Optional ``ProcessOptions`` controlling filtering and outputs.

    Returns:
        Tuple of ``(config_path, rendered_sheet_paths)``.
    """
    opts = options or ProcessOptions()
    skin_root = work_root / "src_skin" / skin_id
    vid_dir = skin_root / "videos"
    all_states = tuple(
        st for st in STATE_ORDER if (vid_dir / f"{st}_green.mp4").is_file()
    )
    if not all_states:
        raise FileNotFoundError(
            f"FAIL: No canonical <state>_green.mp4 clips found in {vid_dir}"
        )

    counts = _resolve_frame_counts(skin_id, work_root, all_states)
    cfg_path = opts.config_path or (skin_root / FRAME_PICKS_FILENAME)
    existing = _load_existing_picks(cfg_path)

    merged: dict[str, list[int]] = {}
    defaults: dict[str, list[int]] = {}
    for st in all_states:
        mp4 = vid_dir / f"{st}_green.mp4"
        smart_indices, _ = select_smart_keyframe_indices(mp4, counts[st])
        defaults[st] = smart_indices
        if st in existing:
            merged[st] = existing[st]
        else:
            merged[st] = smart_indices
            _maybe_stamp_existing_green_cache(skin_root, st, smart_indices)

    if opts.write_config:
        atomic_write_text(cfg_path, json.dumps(merged, indent=2) + "\n")

    render_states = (
        tuple(st for st in all_states if st in set(opts.states_filter))
        if opts.states_filter
        else all_states
    )
    rendered: list[Path] = []
    if opts.render_sheets:
        out_dir = skin_root / "previews" / "png"
        for st in render_states:
            mp4 = vid_dir / f"{st}_green.mp4"
            out_png = out_dir / f"{st}_contact_sheet.png"
            is_custom = merged[st] != defaults[st]
            w, h, n = build_contact_sheet(
                mp4,
                out_png,
                active_picks=merged[st],
                is_custom=is_custom,
                style=opts.style,
            )
            tag = "custom" if is_custom else "default"
            print(
                f"  [sheet] {skin_id}/{st}: {out_png.name} "
                f"({w}x{h}, {n}f, {tag} {merged[st]})",
                flush=True,
            )
            rendered.append(out_png)
    return cfg_path, rendered


def _discover_skins(work_root: Path, requested: list[str] | None) -> list[str]:
    src_skin = work_root / "src_skin"
    if not src_skin.is_dir():
        raise FileNotFoundError(f"FAIL: src_skin directory not found: {src_skin}")
    candidates = (
        list(dict.fromkeys(requested))
        if requested
        else sorted(p.name for p in src_skin.iterdir() if p.is_dir())
    )
    return [
        skin_id
        for skin_id in candidates
        if any(
            (src_skin / skin_id / "videos" / f"{st}_green.mp4").is_file()
            for st in STATE_ORDER
        )
    ]


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for contact-sheet generation and config seeding.

    Args:
        argv: Optional CLI argument list (defaults to ``sys.argv[1:]``).

    Returns:
        Parsed argument namespace.
    """
    parser = argparse.ArgumentParser(
        description=(
            "Generate numbered contact sheets from <state>_green.mp4 clips and "
            "seed work/src_skin/<skin>/frame_picks.json with default picks."
        )
    )
    parser.add_argument(
        "--skin",
        action="append",
        help="Specific skin ID to process (repeatable; default: all video-backed skins)",
    )
    parser.add_argument(
        "--state",
        action="append",
        choices=STATE_ORDER,
        help="Specific state(s) to render sheets for (repeatable; default: all states)",
    )
    parser.add_argument(
        "--config",
        type=Path,
        default=None,
        help="Optional explicit frame_picks.json path (single-skin runs only)",
    )
    parser.add_argument(
        "--no-write-config",
        action="store_true",
        help="Render contact sheets without creating or modifying frame_picks.json",
    )
    parser.add_argument(
        "--config-only",
        action="store_true",
        help="Dump/seed frame_picks.json without rendering contact sheet PNGs",
    )
    parser.add_argument("--cols", type=int, default=DEFAULT_COLS)
    parser.add_argument("--tile-width", type=int, default=DEFAULT_TILE_WIDTH)
    parser.add_argument("--work-root", type=Path, default=REPO_ROOT / "work")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Run contact-sheet generation and ``frame_picks.json`` seeding.

    Args:
        argv: Optional CLI argument list (defaults to ``sys.argv[1:]``).

    Returns:
        Process exit code (0 on success).
    """
    args = parse_args(argv)
    skins = _discover_skins(args.work_root, args.skin)
    if not skins:
        print("No video-backed skins discovered.", flush=True)
        return 0
    if args.config is not None and len(skins) > 1:
        raise ValueError("FAIL: --config can only be used with a single --skin.")

    opts = ProcessOptions(
        states_filter=tuple(args.state or ()),
        config_path=args.config,
        write_config=not args.no_write_config,
        render_sheets=not args.config_only,
        style=SheetStyle(cols=args.cols, tile_width=args.tile_width),
    )
    for skin_id in skins:
        cfg_path, sheets = process_skin(skin_id, args.work_root, options=opts)
        print(
            f"[ok] {skin_id}: config={cfg_path} | sheets={len(sheets)}",
            flush=True,
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
