#!/usr/bin/env python3
"""Stitch available numbered frame images into a horizontal sprite sheet."""

from __future__ import annotations

import argparse
from pathlib import Path
import sys
from PIL import Image, UnidentifiedImageError


def find_frame_path(
    input_dir: Path,
    index: int,
    ext: str | None,
    pad_widths: tuple[int, ...] = (0, 2, 3, 4),
) -> Path | None:
    extensions = (ext.lstrip("."),) if ext else ("png", "webp", "bmp", "jpg", "jpeg")

    stems: list[str] = []
    for width in pad_widths:
        token = str(index).zfill(width) if width > 0 else str(index)
        for candidate_stem in (token, f"frame_{token}"):
            if candidate_stem not in stems:
                stems.append(candidate_stem)

    candidates: list[Path] = []
    for stem in stems:
        for e in extensions:
            path = input_dir / f"{stem}.{e}"
            if path not in candidates:
                candidates.append(path)

    matches = [p for p in candidates if p.is_file()]
    if not matches:
        return None
    if len(matches) > 1:
        found = ", ".join(str(p) for p in matches)
        raise ValueError(f"FAIL: Ambiguous files for frame {index}: {found}")
    return matches[0]


def stitch_available_horizontal(
    input_dir: Path,
    output_path: Path,
    start: int = 0,
    end: int = 6,
    min_frames: int = 2,
    ext: str | None = None,
    pad: int | None = None,
) -> None:
    if not input_dir.is_dir():
        raise NotADirectoryError(f"FAIL: Input directory does not exist: {input_dir}")
    if end < start:
        raise ValueError(f"FAIL: End index ({end}) must be >= start index ({start})")
    if min_frames < 1:
        raise ValueError(f"FAIL: min_frames ({min_frames}) must be >= 1")
    if pad is not None and pad < 0:
        raise ValueError(f"FAIL: pad ({pad}) must be >= 0")

    pad_widths = (pad,) if pad is not None else (0, 2, 3, 4)

    frames: list[Image.Image] = []
    used_indices: list[int] = []
    skipped_indices: list[int] = []
    expected_size: tuple[int, int] | None = None

    try:
        for idx in range(start, end + 1):
            frame_path = find_frame_path(input_dir, idx, ext, pad_widths=pad_widths)
            if frame_path is None:
                skipped_indices.append(idx)
                continue

            try:
                with Image.open(frame_path) as raw_img:
                    img = raw_img.convert("RGBA").copy()
            except (UnidentifiedImageError, OSError) as exc:
                raise ValueError(f"FAIL: Unable to decode '{frame_path}': {exc}") from exc

            w, h = img.size
            if w <= 0 or h <= 0:
                raise ValueError(f"FAIL: Frame {idx} ('{frame_path}') has invalid dimensions {w}x{h}")

            if expected_size is None:
                expected_size = (w, h)
            elif img.size != expected_size:
                raise ValueError(
                    f"FAIL: Dimension mismatch at frame {idx} ('{frame_path}'): "
                    f"got {w}x{h}, expected {expected_size[0]}x{expected_size[1]}"
                )

            frames.append(img)
            used_indices.append(idx)

        if len(frames) < min_frames:
            raise ValueError(
                f"FAIL: Found only {len(frames)} frame(s) ({used_indices}) in [{start}..{end}]; "
                f"need at least {min_frames}"
            )

        assert expected_size is not None
        frame_w, frame_h = expected_size
        sheet_w = frame_w * len(frames)
        sheet_h = frame_h

        sheet = Image.new("RGBA", (sheet_w, sheet_h), (0, 0, 0, 0))
        for i, frame in enumerate(frames):
            sheet.paste(frame, (i * frame_w, 0))

        output_path.parent.mkdir(parents=True, exist_ok=True)
        sheet.save(output_path, format="PNG")

        skipped_note = f", skipped missing indices {skipped_indices}" if skipped_indices else ""
        print(
            f"PASS: Wrote {output_path} ({sheet_w}x{sheet_h} RGBA) from {len(frames)} frames "
            f"{used_indices}, each {frame_w}x{frame_h}{skipped_note}"
        )
    finally:
        for frame in frames:
            frame.close()


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Stitch available frames in [start..end] left-to-right into a horizontal PNG sprite sheet."
    )
    parser.add_argument(
        "input_dir",
        nargs="?",
        type=Path,
        default=Path("."),
        help="Directory containing frame files (default: current directory)",
    )
    parser.add_argument(
        "-o",
        "--output",
        type=Path,
        default=Path("sprite_sheet.png"),
        help="Output PNG path (default: sprite_sheet.png)",
    )
    parser.add_argument(
        "--start",
        type=int,
        default=0,
        help="First frame index to check (default: 0)",
    )
    parser.add_argument(
        "--end",
        type=int,
        default=6,
        help="Last frame index to check inclusive (default: 6)",
    )
    parser.add_argument(
        "--min-frames",
        type=int,
        default=2,
        help="Minimum number of available frames required to build the sheet (default: 2)",
    )
    parser.add_argument(
        "--ext",
        type=str,
        default=None,
        help="Optional explicit extension filter (e.g. png, webp)",
    )
    parser.add_argument(
        "--pad",
        type=int,
        default=None,
        help="Optional fixed zero-pad width (e.g. 2 for 01.png); auto-checks unpadded and 2..4 by default",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        stitch_available_horizontal(
            input_dir=args.input_dir,
            output_path=args.output,
            start=args.start,
            end=args.end,
            min_frames=args.min_frames,
            ext=args.ext,
            pad=args.pad,
        )
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())