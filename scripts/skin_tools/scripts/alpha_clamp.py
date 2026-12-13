#!/usr/bin/env python3
"""
Standalone vectorized alpha level clamper for Word Gremlin sprite frames.

Matches `wg-alpha-level-clamp` (`low=38`, `high=204`, `gamma=1.0`):
  - alpha <= low  -> 0 (and zeroes RGB by default for clean PNG/Zstd compression)
  - alpha >= high -> 255 (eliminates semi-transparent pinholes in the main sprite body)
  - low < alpha < high -> smooth gamma-mapped ramp for edge AA / beam glow
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

import numpy as np
from PIL import Image


def build_alpha_lut(
    low_threshold: int = 38,
    high_threshold: int = 204,
    gamma: float = 1.0,
    hard_binary: bool = False,
) -> np.ndarray:
    """Build a 256-entry uint8 alpha lookup table."""
    if not (0 <= low_threshold < high_threshold <= 255):
        raise ValueError(
            f"Thresholds must satisfy 0 <= low < high <= 255 (got low={low_threshold}, high={high_threshold})."
        )
    if gamma <= 0.0:
        raise ValueError(f"Gamma must be > 0 (got {gamma}).")

    lut = np.zeros(256, dtype=np.uint8)
    if hard_binary:
        midpoint = (low_threshold + high_threshold) // 2
        lut[midpoint:] = 255
        return lut

    inv_gamma = 1.0 / float(gamma)
    span = float(high_threshold - low_threshold)
    for a in range(256):
        if a <= low_threshold:
            lut[a] = 0
        elif a >= high_threshold:
            lut[a] = 255
        else:
            t = (a - low_threshold) / span
            lut[a] = int(max(0, min(255, round((t ** inv_gamma) * 255.0))))
    return lut


def clamp_image(
    src_path: Path,
    dst_path: Path,
    lut: np.ndarray,
    zero_rgb_when_transparent: bool = True,
) -> tuple[int, int, int]:
    """Clamp alpha on `src_path`, save RGBA PNG to `dst_path`, and return (snapped_zero, snapped_solid, mid_glow)."""
    with Image.open(src_path) as im:
        rgba = np.array(im.convert("RGBA"), dtype=np.uint8)

    orig_a = rgba[:, :, 3]
    new_a = lut[orig_a]
    rgba[:, :, 3] = new_a

    snapped_zero = int(np.sum((orig_a > 0) & (new_a == 0)))
    snapped_solid = int(np.sum((orig_a < 255) & (new_a == 255)))
    mid_glow = int(np.sum((new_a > 0) & (new_a < 255)))

    if zero_rgb_when_transparent:
        rgba[new_a == 0, :3] = 0

    dst_path.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(rgba, mode="RGBA").save(dst_path, format="PNG", optimize=True)
    return snapped_zero, snapped_solid, mid_glow


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Clamp alpha channel levels on PNG sprites to remove interior semi-opacity and background haze."
    )
    parser.add_argument("input", type=Path, help="Input PNG file or directory tree.")
    parser.add_argument("output", type=Path, help="Output PNG file or directory tree.")
    parser.add_argument("--low", type=int, default=38, help="Snap alpha <= low to 0 (default: 38).")
    parser.add_argument("--high", type=int, default=204, help="Snap alpha >= high to 255 (default: 204).")
    parser.add_argument("--gamma", type=float, default=1.0, help="Ramp gamma between low and high (default: 1.0).")
    parser.add_argument("--hard-binary", action="store_true", help="Snap alpha strictly to 0 or 255 at midpoint.")
    parser.add_argument("--keep-transparent-rgb", action="store_true", help="Do not zero RGB on pixels with alpha == 0.")
    args = parser.parse_args(argv)

    try:
        lut = build_alpha_lut(
            low_threshold=args.low,
            high_threshold=args.high,
            gamma=args.gamma,
            hard_binary=args.hard_binary,
        )
        zero_rgb = not args.keep_transparent_rgb

        if args.input.is_file():
            sz, ss, mg = clamp_image(args.input, args.output, lut, zero_rgb_when_transparent=zero_rgb)
            print(f"PASS: {args.output} (snapped_zero={sz}, snapped_solid={ss}, mid_glow={mg})")
            return 0

        if not args.input.is_dir():
            raise FileNotFoundError(f"Input path does not exist: {args.input}")

        pngs = sorted(p for p in args.input.rglob("*.png") if not p.stem.endswith("_debug_grid"))
        if not pngs:
            raise ValueError(f"No PNG files found under {args.input}")

        tot_zero = 0
        tot_solid = 0
        tot_glow = 0
        for src in pngs:
            rel = src.relative_to(args.input)
            dst = args.output / rel
            sz, ss, mg = clamp_image(src, dst, lut, zero_rgb_when_transparent=zero_rgb)
            tot_zero += sz
            tot_solid += ss
            tot_glow += mg

        print(
            f"PASS: Clamped {len(pngs)} PNG(s) (low={args.low}, high={args.high}, gamma={args.gamma}) -> {args.output} "
            f"[snapped_zero={tot_zero}, snapped_solid={tot_solid}, mid_glow={tot_glow}]"
        )
        return 0
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
