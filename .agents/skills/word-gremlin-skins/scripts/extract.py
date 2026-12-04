#!/usr/bin/env python3
"""Two-pass alpha and straight-color extraction from renders over white and black."""

from __future__ import annotations

import argparse
from pathlib import Path
import sys
import numpy as np
from PIL import Image, UnidentifiedImageError


def extract_alpha_two_pass(
    img_on_white_path: Path,
    img_on_black_path: Path,
    output_path: Path,
) -> None:
    if not img_on_white_path.is_file():
        raise FileNotFoundError(f"FAIL: White-background input not found: {img_on_white_path}")
    if not img_on_black_path.is_file():
        raise FileNotFoundError(f"FAIL: Black-background input not found: {img_on_black_path}")

    try:
        with Image.open(img_on_white_path) as im_w:
            rgb_white = np.asarray(im_w.convert("RGB"), dtype=np.float64)
    except (UnidentifiedImageError, OSError) as exc:
        raise ValueError(f"FAIL: Unable to decode white-background image '{img_on_white_path}': {exc}") from exc

    try:
        with Image.open(img_on_black_path) as im_b:
            rgb_black = np.asarray(im_b.convert("RGB"), dtype=np.float64)
    except (UnidentifiedImageError, OSError) as exc:
        raise ValueError(f"FAIL: Unable to decode black-background image '{img_on_black_path}': {exc}") from exc

    if rgb_white.shape != rgb_black.shape:
        raise ValueError(
            f"FAIL: Dimension mismatch: white image is {rgb_white.shape[1]}x{rgb_white.shape[0]} "
            f"({rgb_white.shape[2]} ch), black image is {rgb_black.shape[1]}x{rgb_black.shape[0]} "
            f"({rgb_black.shape[2]} ch)"
        )

    if rgb_white.size == 0 or rgb_white.shape[0] == 0 or rgb_white.shape[1] == 0:
        raise ValueError("FAIL: Input images must have non-zero width and height")

    # Euclidean RGB distance between WHITE (255, 255, 255) and BLACK (0, 0, 0)
    bg_dist = np.sqrt(3.0 * 255.0 * 255.0)

    # Pixel-wise RGB distance between the two renders
    diff = rgb_white - rgb_black
    pixel_dist = np.sqrt(np.sum(diff * diff, axis=-1))

    # Alpha from background delta, clamped to [0.0, 1.0]
    alpha = np.clip(1.0 - (pixel_dist / bg_dist), 0.0, 1.0)

    # Un-premultiply foreground color from the image composited over black (0, 0, 0)
    mask = alpha > 0.01
    rgb_out = np.zeros_like(rgb_black, dtype=np.float64)
    alpha_expanded = alpha[..., np.newaxis]

    np.divide(
        rgb_black,
        alpha_expanded,
        out=rgb_out,
        where=mask[..., np.newaxis],
    )

    rgb_u8 = np.clip(np.rint(rgb_out), 0, 255).astype(np.uint8)
    alpha_u8 = np.clip(np.rint(alpha * 255.0), 0, 255).astype(np.uint8)

    rgba_u8 = np.dstack((rgb_u8, alpha_u8))
    out_img = Image.fromarray(rgba_u8, mode="RGBA")

    output_path.parent.mkdir(parents=True, exist_ok=True)
    out_img.save(output_path, format="PNG")

    opaque_ratio = float(np.mean(alpha >= 0.99)) * 100.0
    transparent_ratio = float(np.mean(alpha <= 0.01)) * 100.0
    print(
        f"PASS: Wrote {output_path} ({rgba_u8.shape[1]}x{rgba_u8.shape[0]} RGBA) | "
        f"opaque(>=0.99): {opaque_ratio:.2f}%, transparent(<=0.01): {transparent_ratio:.2f}%"
    )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Extract straight RGBA PNG from an image over white and an image over black."
    )
    parser.add_argument("input_white", type=Path, help="Path to image rendered over white (input.png)")
    parser.add_argument("input_black", type=Path, help="Path to image rendered over black (input2.png)")
    parser.add_argument("output", type=Path, help="Path for output RGBA PNG (out.png)")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        extract_alpha_two_pass(args.input_white, args.input_black, args.output)
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())