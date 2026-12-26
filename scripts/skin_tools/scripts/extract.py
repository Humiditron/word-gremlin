#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       extract.py                        ||#
#||  Abstract:   Two-pass matte alpha extractor.   ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Two-pass alpha and straight-color extraction from renders over white and black."""

__all__ = ["extract_alpha_two_pass", "main", "parse_args"]

import argparse
import sys
from pathlib import Path

import numpy as np
from PIL import Image, UnidentifiedImageError


def _load_rgb_float(path: Path, label: str) -> np.ndarray:
    if not path.is_file():
        raise FileNotFoundError(f"FAIL: {label} input not found: {path}")
    try:
        with Image.open(path) as im:
            return np.asarray(im.convert("RGB"), dtype=np.float64)
    except (UnidentifiedImageError, OSError) as exc:
        raise ValueError(
            f"FAIL: Unable to decode {label.lower()} image '{path}': {exc}"
        ) from exc


def extract_alpha_two_pass(
    img_on_white_path: Path,
    img_on_black_path: Path,
    output_path: Path,
) -> None:
    """Extract straight RGBA PNG from paired white- and black-background renders.

    Args:
        img_on_white_path: Path to image rendered over solid white.
        img_on_black_path: Path to image rendered over solid black.
        output_path: Destination path for the un-premultiplied RGBA PNG.

    Raises:
        FileNotFoundError: If either input file does not exist.
        ValueError: If inputs cannot be decoded, are empty, or differ in size.
    """
    rgb_white = _load_rgb_float(img_on_white_path, "White-background")
    rgb_black = _load_rgb_float(img_on_black_path, "Black-background")

    if rgb_white.shape != rgb_black.shape:
        raise ValueError(
            f"FAIL: Dimension mismatch: white image is "
            f"{rgb_white.shape[1]}x{rgb_white.shape[0]} ({rgb_white.shape[2]} ch), "
            f"black image is {rgb_black.shape[1]}x{rgb_black.shape[0]} "
            f"({rgb_black.shape[2]} ch)"
        )
    if rgb_white.size == 0 or rgb_white.shape[0] == 0 or rgb_white.shape[1] == 0:
        raise ValueError("FAIL: Input images must have non-zero width and height")

    # Euclidean RGB distance between WHITE (255, 255, 255) and BLACK (0, 0, 0)
    bg_dist = np.sqrt(3.0 * 255.0 * 255.0)
    diff = rgb_white - rgb_black
    pixel_dist = np.sqrt(np.sum(diff * diff, axis=-1))
    alpha = np.clip(1.0 - (pixel_dist / bg_dist), 0.0, 1.0)

    # Un-premultiply foreground color from the render over black (0, 0, 0)
    mask = alpha > 0.01
    rgb_out = np.zeros_like(rgb_black, dtype=np.float64)
    np.divide(
        rgb_black,
        alpha[..., np.newaxis],
        out=rgb_out,
        where=mask[..., np.newaxis],
    )

    rgb_u8 = np.clip(np.rint(rgb_out), 0, 255).astype(np.uint8)
    alpha_u8 = np.clip(np.rint(alpha * 255.0), 0, 255).astype(np.uint8)
    rgba_u8 = np.dstack((rgb_u8, alpha_u8))

    output_path.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(rgba_u8, mode="RGBA").save(output_path, format="PNG")

    opaque_ratio = float(np.mean(alpha >= 0.99)) * 100.0
    transparent_ratio = float(np.mean(alpha <= 0.01)) * 100.0
    print(
        f"PASS: Wrote {output_path} ({rgba_u8.shape[1]}x{rgba_u8.shape[0]} RGBA) | "
        f"opaque(>=0.99): {opaque_ratio:.2f}%, "
        f"transparent(<=0.01): {transparent_ratio:.2f}%"
    )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for two-pass alpha extraction.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    parser = argparse.ArgumentParser(
        description=(
            "Extract straight RGBA PNG from an image over white and an image "
            "over black."
        )
    )
    parser.add_argument(
        "input_white", type=Path, help="Path to image rendered over white (input.png)"
    )
    parser.add_argument(
        "input_black", type=Path, help="Path to image rendered over black (input2.png)"
    )
    parser.add_argument("output", type=Path, help="Path for output RGBA PNG (out.png)")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Run two-pass alpha extraction from the command line.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = parse_args(argv)
    try:
        extract_alpha_two_pass(args.input_white, args.input_black, args.output)
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        return 1
    else:
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
