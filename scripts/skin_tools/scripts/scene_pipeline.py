#!/usr/bin/env python3
"""Normalize frame filenames (1..6) and stitch action folders into <action>.png scenes."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path
from PIL import Image, UnidentifiedImageError

FRAME_RE = re.compile(r"^(?:.*?[#_\-\s]|f)?0*([1-6])\.(png|jpg|jpeg|webp|bmp)$", re.IGNORECASE)


def normalize_directory_names(action_dir: Path, dry_run: bool = False) -> dict[int, Path]:
    """Rename numbered frame files in action_dir to 1.png .. 6.png without altering images."""
    if not action_dir.is_dir():
        raise NotADirectoryError(f"FAIL: Not a directory: {action_dir}")

    matched: dict[int, list[Path]] = {i: [] for i in range(1, 7)}
    for entry in sorted(action_dir.iterdir()):
        if not entry.is_file():
            continue
        m = FRAME_RE.match(entry.name)
        if m:
            idx = int(m.group(1))
            matched[idx].append(entry)

    # First pass: rename to temporary names to avoid collisions (e.g., 2.png -> 1.png)
    temp_map: dict[int, Path] = {}
    for idx in range(1, 7):
        files = matched[idx]
        if not files:
            continue
        if len(files) > 1:
            names = ", ".join(p.name for p in files)
            raise ValueError(f"FAIL [{action_dir.name}]: Ambiguous files for frame {idx}: {names}")
        src = files[0]
        tmp = action_dir / f".__tmp_norm_{idx}_{src.name}"
        if not dry_run and src != tmp:
            src.rename(tmp)
        temp_map[idx] = tmp

    # Second pass: move to canonical <idx>.png
    final_map: dict[int, Path] = {}
    for idx, tmp in temp_map.items():
        dst = action_dir / f"{idx}.png"
        if not dry_run:
            if dst.exists() and dst != tmp:
                raise FileExistsError(f"FAIL [{action_dir.name}]: Target already exists: {dst}")
            with Image.open(tmp if tmp.exists() else src) as im:
                im.convert("RGBA").save(dst, format="PNG")
            if tmp.exists() and tmp != dst:
                tmp.unlink()
        final_map[idx] = dst

    return final_map


def stitch_action_scene(
    action_dir: Path,
    out_dir: Path,
    direction: str = "rtl",
    min_frames: int = 1,
) -> tuple[bool, str]:
    """Stitch normalized 1..6 PNGs into <out_dir>/<action>.png preserving exact frame WxH."""
    action_name = action_dir.name
    ordered_paths: list[tuple[int, Path]] = []
    for idx in range(1, 7):
        p = action_dir / f"{idx}.png"
        if p.is_file():
            ordered_paths.append((idx, p))

    if len(ordered_paths) < min_frames:
        return False, f"FAIL [{action_name}]: Found {len(ordered_paths)} frames (< {min_frames})"

    frames: list[tuple[int, Image.Image]] = []
    expected_size: tuple[int, int] | None = None

    try:
        for idx, path in ordered_paths:
            try:
                with Image.open(path) as raw:
                    img = raw.convert("RGBA").copy()
            except (UnidentifiedImageError, OSError) as exc:
                return False, f"FAIL [{action_name}]: Corrupt frame {idx} ({path.name}): {exc}"

            if expected_size is None:
                expected_size = img.size
            elif img.size != expected_size:
                return (
                    False,
                    f"FAIL [{action_name}]: Frame {idx} size {img.size} != expected {expected_size}",
                )
            frames.append((idx, img))

        assert expected_size is not None
        fw, fh = expected_size
        n = len(frames)
        scene = Image.new("RGBA", (fw * n, fh), (0, 0, 0, 0))

        # For RTL: frame index 0 in `frames` (frame #1) goes to rightmost slot (n - 1) * fw
        for slot_i, (frame_num, im) in enumerate(frames):
            if direction == "rtl":
                x = (n - 1 - slot_i) * fw
            else:
                x = slot_i * fw
            scene.paste(im, (x, 0))

        out_dir.mkdir(parents=True, exist_ok=True)
        out_file = out_dir / f"{action_name}.png"
        scene.save(out_file, format="PNG")
        order_str = " <- ".join(str(num) for num, _ in frames) if direction == "rtl" else " -> ".join(
            str(num) for num, _ in frames
        )
        return True, f"PASS [{action_name}]: {out_file} ({scene.width}x{scene.height}) [{order_str}]"
    finally:
        for _, im in frames:
            im.close()


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Normalize frame names and stitch action scenes.")
    parser.add_argument("root_dir", type=Path, help="Root folder containing action subdirectories")
    parser.add_argument(
        "-o", "--out-dir", type=Path, default=None, help="Output folder for <action>.png (default: root_dir)"
    )
    parser.add_argument(
        "--direction",
        choices=("rtl", "ltr"),
        default="rtl",
        help="Placement order for frames 1..6: 'rtl' places 1 on right to N on left (default: rtl)",
    )
    parser.add_argument("--dry-run", action="store_true", help="Check/rename preview without modifying files")
    args = parser.parse_args(argv)

    if not args.root_dir.is_dir():
        print(f"FAIL: Root directory not found: {args.root_dir}", file=sys.stderr)
        return 1

    out_dir = args.out_dir or args.root_dir
    action_dirs = sorted([d for d in args.root_dir.iterdir() if d.is_dir()])
    if not action_dirs:
        print(f"FAIL: No action subdirectories found in {args.root_dir}", file=sys.stderr)
        return 1

    failures = 0
    for d in action_dirs:
        try:
            normalize_directory_names(d, dry_run=args.dry_run)
            if not args.dry_run:
                ok, msg = stitch_action_scene(d, out_dir=out_dir, direction=args.direction)
                print(msg if ok else msg, file=sys.stderr if not ok else sys.stdout)
                if not ok:
                    failures += 1
            else:
                print(f"DRY-RUN [{d.name}]: Normalized target 1..6 mapped")
        except Exception as exc:
            failures += 1
            print(f"FAIL [{d.name}]: {exc}", file=sys.stderr)

    return 1 if failures else 0


if __name__ == "__main__":
    raise SystemExit(main())