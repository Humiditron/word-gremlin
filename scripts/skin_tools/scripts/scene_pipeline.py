#!/usr/bin/env python3
"""Normalize frame filenames (1..6) and stitch action folders into scenes."""

__all__ = [
    "FRAME_RE",
    "main",
    "normalize_directory_names",
    "stitch_action_scene",
]

import argparse
import re
import sys
from pathlib import Path

from PIL import Image, UnidentifiedImageError

FRAME_RE = re.compile(
    r"^(?:.*?[#_\-\s]|f)?0*([1-6])\.(png|jpg|jpeg|webp|bmp)$", re.IGNORECASE
)


def _collect_frame_candidates(action_dir: Path) -> dict[int, list[Path]]:
    matched: dict[int, list[Path]] = {i: [] for i in range(1, 7)}
    for entry in sorted(action_dir.iterdir()):
        if not entry.is_file():
            continue
        match = FRAME_RE.match(entry.name)
        if match:
            matched[int(match.group(1))].append(entry)
    return matched


def _stage_temp_frames(
    action_dir: Path, matched: dict[int, list[Path]], *, dry_run: bool
) -> dict[int, tuple[Path, Path]]:
    temp_map: dict[int, tuple[Path, Path]] = {}
    for idx in range(1, 7):
        files = matched[idx]
        if not files:
            continue
        if len(files) > 1:
            names = ", ".join(p.name for p in files)
            raise ValueError(
                f"FAIL [{action_dir.name}]: Ambiguous files for frame {idx}: {names}"
            )
        src = files[0]
        tmp = action_dir / f".__tmp_norm_{idx}_{src.name}"
        if not dry_run and src != tmp:
            src.rename(tmp)
        temp_map[idx] = (src, tmp)
    return temp_map


def normalize_directory_names(
    action_dir: Path, *, dry_run: bool = False
) -> dict[int, Path]:
    """Rename numbered frame files in ``action_dir`` to ``1.png .. 6.png``.

    Args:
        action_dir: Directory containing frame image files for one action.
        dry_run: When True, compute target names without modifying disk.

    Returns:
        Mapping from 1-based frame index to canonical destination PNG path.

    Raises:
        NotADirectoryError: If ``action_dir`` is not a directory.
        ValueError: If multiple files map to the same frame index.
        FileExistsError: If a destination PNG already exists unexpectedly.
    """
    if not action_dir.is_dir():
        raise NotADirectoryError(f"FAIL: Not a directory: {action_dir}")

    matched = _collect_frame_candidates(action_dir)
    temp_map = _stage_temp_frames(action_dir, matched, dry_run=dry_run)

    final_map: dict[int, Path] = {}
    for idx, (orig_src, tmp) in temp_map.items():
        dst = action_dir / f"{idx}.png"
        if not dry_run:
            if dst.exists() and dst != tmp:
                raise FileExistsError(
                    f"FAIL [{action_dir.name}]: Target already exists: {dst}"
                )
            read_path = tmp if tmp.exists() else orig_src
            with Image.open(read_path) as im:
                im.convert("RGBA").save(dst, format="PNG")
            if tmp.exists() and tmp != dst:
                tmp.unlink()
        final_map[idx] = dst
    return final_map


def _load_scene_frames(
    ordered_paths: list[tuple[int, Path]], action_name: str
) -> tuple[list[tuple[int, Image.Image]], tuple[int, int] | None, str | None]:
    frames: list[tuple[int, Image.Image]] = []
    expected_size: tuple[int, int] | None = None
    for idx, path in ordered_paths:
        try:
            with Image.open(path) as raw:
                img = raw.convert("RGBA").copy()
        except (UnidentifiedImageError, OSError) as exc:
            for _, im in frames:
                im.close()
            return (
                [],
                None,
                f"FAIL [{action_name}]: Corrupt frame {idx} ({path.name}): {exc}",
            )

        if expected_size is None:
            expected_size = img.size
        elif img.size != expected_size:
            img.close()
            for _, im in frames:
                im.close()
            return (
                [],
                None,
                f"FAIL [{action_name}]: Frame {idx} size {img.size} "
                f"!= expected {expected_size}",
            )
        frames.append((idx, img))
    return frames, expected_size, None


def stitch_action_scene(
    action_dir: Path,
    out_dir: Path,
    *,
    direction: str = "rtl",
    min_frames: int = 1,
) -> tuple[bool, str]:
    """Stitch normalized ``1..6.png`` frames into ``<out_dir>/<action>.png``.

    Args:
        action_dir: Directory containing normalized numbered PNG frames.
        out_dir: Output directory for the stitched scene sheet.
        direction: Frame order direction (``"rtl"`` or ``"ltr"``).
        min_frames: Minimum required frame count.

    Returns:
        Tuple of ``(succeeded, status_message)``.
    """
    action_name = action_dir.name
    ordered_paths = [
        (idx, action_dir / f"{idx}.png")
        for idx in range(1, 7)
        if (action_dir / f"{idx}.png").is_file()
    ]
    if len(ordered_paths) < min_frames:
        return (
            False,
            f"FAIL [{action_name}]: Found {len(ordered_paths)} frames (< {min_frames})",
        )

    frames, expected_size, err = _load_scene_frames(ordered_paths, action_name)
    if err is not None or expected_size is None:
        return False, err or f"FAIL [{action_name}]: No valid frames loaded"

    try:
        fw, fh = expected_size
        count = len(frames)
        scene = Image.new("RGBA", (fw * count, fh), (0, 0, 0, 0))
        for slot_i, (_frame_num, im) in enumerate(frames):
            x = (count - 1 - slot_i) * fw if direction == "rtl" else slot_i * fw
            scene.paste(im, (x, 0))

        out_dir.mkdir(parents=True, exist_ok=True)
        out_file = out_dir / f"{action_name}.png"
        scene.save(out_file, format="PNG")
        sep = " <- " if direction == "rtl" else " -> "
        order_str = sep.join(str(num) for num, _ in frames)
        return (
            True,
            f"PASS [{action_name}]: {out_file} ({scene.width}x{scene.height}) "
            f"[{order_str}]",
        )
    finally:
        for _, im in frames:
            im.close()


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Normalize frame names and stitch action scenes."
    )
    parser.add_argument(
        "root_dir", type=Path, help="Root folder containing action subdirectories"
    )
    parser.add_argument(
        "-o",
        "--out-dir",
        type=Path,
        default=None,
        help="Output folder for <action>.png (default: root_dir)",
    )
    parser.add_argument(
        "--direction",
        choices=("rtl", "ltr"),
        default="rtl",
        help="Placement order for frames 1..6 (default: rtl)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Check/rename preview without modifying files",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """Normalize frame names and stitch scenes for every action subdirectory.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 if all succeeded, 1 otherwise).
    """
    args = _build_parser().parse_args(argv)
    if not args.root_dir.is_dir():
        print(f"FAIL: Root directory not found: {args.root_dir}", file=sys.stderr)
        return 1

    out_dir = args.out_dir or args.root_dir
    action_dirs = sorted(d for d in args.root_dir.iterdir() if d.is_dir())
    if not action_dirs:
        print(
            f"FAIL: No action subdirectories found in {args.root_dir}", file=sys.stderr
        )
        return 1

    failures = 0
    for action_dir in action_dirs:
        try:
            normalize_directory_names(action_dir, dry_run=args.dry_run)
            if args.dry_run:
                print(f"DRY-RUN [{action_dir.name}]: Normalized target 1..6 mapped")
                continue
            ok, msg = stitch_action_scene(
                action_dir, out_dir=out_dir, direction=args.direction
            )
            print(msg, file=sys.stdout if ok else sys.stderr)
            if not ok:
                failures += 1
        except Exception as exc:
            failures += 1
            print(f"FAIL [{action_dir.name}]: {exc}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())
