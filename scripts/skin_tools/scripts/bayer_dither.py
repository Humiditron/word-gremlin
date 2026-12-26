#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       bayer_dither.py                   ||#
#||  Abstract:   Ordered Bayer skin dithering.     ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Ordered Bayer dithering preprocessor for Word Gremlin skins.

Supports two modes:
  1. ``channel``: Per-channel RGB level quantization (RGBA PNG color_type=6).
  2. ``palette``: Adaptive N-color palette quantization with ordered Bayer
     dithering (indexed PNG color_type=3 + tRNS).

By default (``--alpha-mode preserve``), 8-bit alpha is kept untouched and RGB
values on fully transparent pixels (alpha == 0) are zeroed to improve
PNG/Zstd compression.
"""

__all__ = [
    "BayerConfig",
    "build_bayer_matrix",
    "linear_to_srgb",
    "load_preset_defaults",
    "main",
    "process_image",
    "quantize_alpha_levels",
    "quantize_channel_bayer",
    "quantize_palette_bayer",
    "select_accent_colors",
    "srgb_to_linear",
]

import argparse
import json
import sys
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.spatial import KDTree

PERCEPTUAL_RGBA_WEIGHTS = np.array([1.414, 2.0, 1.732, 1.5], dtype=np.float32)


@dataclass(frozen=True, slots=True)
class BayerConfig:
    """Configuration options controlling ordered Bayer dithering."""

    mode: str = "channel"
    levels: tuple[int, int, int] = (32, 32, 32)
    colors: int = 96
    matrix_size: int = 8
    strength: float = 1.0
    linear_light: bool = False
    alpha_mode: str = "preserve"
    alpha_levels: int = 255
    alpha_threshold: int = 128
    accent_slots: int | None = None


def build_bayer_matrix(size: int) -> np.ndarray:
    """Recursively construct a normalized ``[0, 1)`` Bayer threshold matrix.

    Args:
        size: Matrix dimension (must be 2, 4, or 8).

    Returns:
        Normalized ``float32`` Bayer matrix of shape ``(size, size)``.

    Raises:
        ValueError: If ``size`` is not 2, 4, or 8.
    """
    if size not in (2, 4, 8):
        raise ValueError(f"Bayer matrix size must be 2, 4, or 8 (got {size}).")
    matrix = np.array([[0, 2], [3, 1]], dtype=np.float32)
    cur = 2
    while cur < size:
        matrix = np.block(
            [
                [4 * matrix + 0, 4 * matrix + 2],
                [4 * matrix + 3, 4 * matrix + 1],
            ]
        )
        cur *= 2
    return (matrix + 0.5) / float(size * size)


def srgb_to_linear(c: np.ndarray) -> np.ndarray:
    """Convert normalized sRGB ``[0, 1]`` values to linear light.

    Args:
        c: Array of normalized sRGB values in ``[0, 1]``.

    Returns:
        Array of linear-light values with the same shape.
    """
    return np.where(c <= 0.04045, c / 12.92, np.power((c + 0.055) / 1.055, 2.4))


def linear_to_srgb(c: np.ndarray) -> np.ndarray:
    """Convert linear light ``[0, 1]`` values to sRGB ``[0, 1]``.

    Args:
        c: Array of linear-light values.

    Returns:
        Array of clipped sRGB values in ``[0, 1]``.
    """
    clipped = np.clip(c, 0.0, 1.0)
    return np.where(
        clipped <= 0.0031308,
        clipped * 12.92,
        1.055 * np.power(clipped, 1.0 / 2.4) - 0.055,
    )


def quantize_channel_bayer(
    rgb: np.ndarray,
    levels: tuple[int, int, int],
    bayer_tiled: np.ndarray,
    *,
    strength: float,
    linear_light: bool,
) -> np.ndarray:
    """Apply ordered Bayer dithering independently to R, G, and B channels.

    Args:
        rgb: Normalized float RGB image array in ``[0, 1]``.
        levels: Per-channel quantization levels ``(r, g, b)`` in ``2..=256``.
        bayer_tiled: Tiled Bayer threshold matrix matching image height/width.
        strength: Dither threshold multiplier.
        linear_light: When True, dither in linear light space.

    Returns:
        Quantized ``uint8`` RGB array.
    """
    work = srgb_to_linear(rgb) if linear_light else rgb.copy()
    offset = (bayer_tiled - 0.5) * strength
    out = np.empty_like(work)
    for ch in range(3):
        lvl = levels[ch]
        if lvl < 2 or lvl > 256:
            raise ValueError(f"Channel levels must be in 2..=256 (got {lvl}).")
        if lvl == 256:
            out[:, :, ch] = work[:, :, ch]
            continue
        steps = float(lvl - 1)
        dithered = work[:, :, ch] + offset / steps
        out[:, :, ch] = np.clip(np.round(dithered * steps) / steps, 0.0, 1.0)
    if linear_light:
        out = linear_to_srgb(out)
    return np.clip(np.round(out * 255.0), 0, 255).astype(np.uint8)


def quantize_alpha_levels(
    alpha: np.ndarray,
    levels: int,
    bayer_tiled: np.ndarray,
    *,
    strength: float,
) -> np.ndarray:
    """Quantize alpha channel to ``levels`` steps using ordered Bayer dithering.

    Args:
        alpha: Source ``uint8`` alpha plane.
        levels: Number of quantization steps in ``2..=256``.
        bayer_tiled: Tiled Bayer threshold matrix matching alpha shape.
        strength: Dither threshold multiplier.

    Returns:
        Quantized ``uint8`` alpha plane.
    """
    if levels < 2 or levels > 256:
        raise ValueError(f"Alpha levels must be in 2..=256 (got {levels}).")
    if levels == 256:
        return alpha
    a_f = alpha.astype(np.float32) / 255.0
    steps = float(levels - 1)
    offset = (bayer_tiled - 0.5) * strength
    q = np.clip(np.round((a_f + offset / steps) * steps) / steps, 0.0, 1.0)
    return np.clip(np.round(q * 255.0), 0, 255).astype(np.uint8)


def select_accent_colors(
    visible_pixels: np.ndarray,
    base_palette: np.ndarray,
    accent_slots: int,
) -> np.ndarray:
    """Pick underrepresented high-contrast RGBA colors via farthest-point sampling.

    Args:
        visible_pixels: Array of visible ``(N, 4)`` RGBA uint8 pixels.
        base_palette: Initial ``(M, 4)`` float32 RGBA palette entries.
        accent_slots: Maximum number of accent colors to select.

    Returns:
        Array of selected ``(K, 4)`` float32 RGBA accent colors.
    """
    if accent_slots <= 0 or visible_pixels.shape[0] == 0:
        return np.empty((0, 4), dtype=np.float32)

    binned = visible_pixels >> 2
    _, uniq_idx = np.unique(binned, axis=0, return_index=True)
    cand_rgba = visible_pixels[uniq_idx].astype(np.float32)

    tree = KDTree(base_palette * PERCEPTUAL_RGBA_WEIGHTS)
    dists, _ = tree.query(cand_rgba * PERCEPTUAL_RGBA_WEIGHTS, workers=-1)
    min_dist_sq = dists.astype(np.float32) ** 2

    chosen: list[np.ndarray] = []
    cand_weighted = cand_rgba * PERCEPTUAL_RGBA_WEIGHTS
    for _ in range(accent_slots):
        best_idx = int(np.argmax(min_dist_sq))
        if min_dist_sq[best_idx] <= 1.0:
            break
        pick = cand_rgba[best_idx]
        chosen.append(pick)
        diff = cand_weighted - (pick * PERCEPTUAL_RGBA_WEIGHTS)
        min_dist_sq = np.minimum(min_dist_sq, np.sum(diff * diff, axis=1))

    if not chosen:
        return np.empty((0, 4), dtype=np.float32)
    return np.vstack(chosen)


def quantize_palette_bayer(
    rgb_u8: np.ndarray,
    alpha_u8: np.ndarray,
    bayer_tiled: np.ndarray,
    *,
    cfg: BayerConfig,
) -> tuple[Image.Image, bytes]:
    """Build an adaptive RGBA palette with Bayer dithering and emit indexed PNG.

    Args:
        rgb_u8: Source RGB uint8 array.
        alpha_u8: Source alpha uint8 array.
        bayer_tiled: Tiled Bayer threshold matrix.
        cfg: Dithering configuration.

    Returns:
        Tuple of ``(indexed_pil_image, trns_bytes)``.

    Raises:
        ValueError: If palette size is out of bounds or image is fully transparent.
    """
    colors = cfg.colors
    if not (2 <= colors <= 255):
        raise ValueError(
            "Palette color count must be in 2..=255 "
            f"(reserve 1 slot for transparency, got {colors})."
        )

    visible_mask = alpha_u8 > 0
    if not np.any(visible_mask):
        raise ValueError("Image has no visible pixels (alpha > 0).")

    visible_pixels = np.column_stack((rgb_u8[visible_mask], alpha_u8[visible_mask]))
    default_accents = 24 if colors >= 64 else max(0, colors // 4)
    resolved_accents = (
        cfg.accent_slots if cfg.accent_slots is not None else default_accents
    )
    resolved_accents = max(0, min(resolved_accents, max(0, colors - 8)))
    base_colors = colors - resolved_accents

    sample_img = Image.fromarray(visible_pixels.reshape(1, -1, 4), mode="RGBA")
    quant = sample_img.quantize(
        colors=base_colors, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE
    )
    pal_data = quant.getpalette("RGBA")
    if pal_data is None:
        raise ValueError("Failed to extract RGBA palette from quantized image.")
    raw_rgba = pal_data[: base_colors * 4]
    base_palette = np.array(raw_rgba, dtype=np.float32).reshape(-1, 4)
    base_palette = base_palette[base_palette[:, 3] > 0.5]
    if base_palette.shape[0] == 0:
        base_palette = np.array([[255.0, 255.0, 255.0, 255.0]], dtype=np.float32)

    accents = select_accent_colors(visible_pixels, base_palette, resolved_accents)
    palette_rgba = (
        np.vstack([base_palette, accents]) if accents.size > 0 else base_palette
    )
    palette_u8 = np.clip(np.round(palette_rgba), 0, 255).astype(np.uint8)
    actual_colors = palette_u8.shape[0]

    spread = np.maximum(
        np.std(palette_u8.astype(np.float32), axis=0)
        / max(1.0, float(actual_colors) ** (1.0 / 3.0)),
        4.0,
    )
    bayer_centered = (bayer_tiled - 0.5) * cfg.strength * 1.5

    rgba_f = np.dstack((rgb_u8, alpha_u8)).astype(np.float32)
    rgba_f[:, :, :3] += bayer_centered[:, :, None] * spread[None, None, :3]
    glow_mask = (alpha_u8 > 0) & (alpha_u8 < 255)
    rgba_f[:, :, 3][glow_mask] += bayer_centered[glow_mask] * spread[3]
    rgba_f = np.clip(rgba_f, 0.0, 255.0)

    h, w, _ = rgba_f.shape
    tree = KDTree(palette_u8.astype(np.float32) * PERCEPTUAL_RGBA_WEIGHTS)
    indices = np.zeros((h, w), dtype=np.uint8)
    _, nearest = tree.query(rgba_f[visible_mask] * PERCEPTUAL_RGBA_WEIGHTS, workers=-1)
    indices[visible_mask] = nearest.astype(np.uint8) + 1  # index 0 reserved for alpha=0

    return _pack_indexed_palette(indices, palette_u8)


def _pack_indexed_palette(
    indices: np.ndarray, palette_u8: np.ndarray
) -> tuple[Image.Image, bytes]:
    rgb_list = [0, 0, 0, *palette_u8[:, :3].flatten().tolist()]
    rgb_list.extend([0] * (256 * 3 - len(rgb_list)))
    alpha_table = [0, *palette_u8[:, 3].tolist()]
    alpha_table.extend([255] * (256 - len(alpha_table)))
    trns_bytes = bytes(alpha_table[:256])
    out_im = Image.fromarray(indices, mode="P")
    out_im.putpalette(rgb_list)
    out_im.info["transparency"] = trns_bytes
    return out_im, trns_bytes


def process_image(src_path: Path, dst_path: Path, *, cfg: BayerConfig) -> None:
    """Read ``src_path``, apply Bayer dithering, and save optimized PNG to ``dst_path``.

    Args:
        src_path: Source PNG path.
        dst_path: Destination PNG path.
        cfg: Dithering configuration.

    Raises:
        ValueError: If ``cfg.mode`` is not ``"channel"`` or ``"palette"``.
    """
    with Image.open(src_path) as im:
        rgba = np.array(im.convert("RGBA"), dtype=np.uint8)

    h, w, _ = rgba.shape
    bayer = build_bayer_matrix(cfg.matrix_size)
    bayer_tiled = np.tile(bayer, (h // cfg.matrix_size + 1, w // cfg.matrix_size + 1))[
        :h, :w
    ]

    rgb_u8 = rgba[:, :, :3]
    alpha_u8 = rgba[:, :, 3]
    if cfg.alpha_mode == "levels":
        alpha_u8 = quantize_alpha_levels(
            alpha_u8, cfg.alpha_levels, bayer_tiled, strength=cfg.strength
        )

    dst_path.parent.mkdir(parents=True, exist_ok=True)
    if cfg.mode == "channel":
        rgb_f = rgb_u8.astype(np.float32) / 255.0
        q_rgb = quantize_channel_bayer(
            rgb_f,
            cfg.levels,
            bayer_tiled,
            strength=cfg.strength,
            linear_light=cfg.linear_light,
        )
        q_rgb[alpha_u8 == 0] = 0
        out_rgba = np.dstack((q_rgb, alpha_u8))
        Image.fromarray(out_rgba, mode="RGBA").save(
            dst_path, format="PNG", optimize=True
        )
    elif cfg.mode == "palette":
        out_im, trns_bytes = quantize_palette_bayer(
            rgb_u8, alpha_u8, bayer_tiled, cfg=cfg
        )
        out_im.save(dst_path, format="PNG", optimize=True, transparency=trns_bytes)
    else:
        raise ValueError(f"Unsupported dithering mode: {cfg.mode}")


def load_preset_defaults(preset_path: Path) -> dict[str, object]:
    """Load JSON preset defaults for Bayer dithering.

    Args:
        preset_path: Path to the preset JSON file.

    Returns:
        Dictionary of preset parameter overrides.

    Raises:
        FileNotFoundError: If ``preset_path`` does not exist.
        ValueError: If the JSON root is not an object.
    """
    if not preset_path.is_file():
        raise FileNotFoundError(f"Preset file not found: {preset_path}")
    data = json.loads(preset_path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise TypeError(f"Preset JSON must be an object: {preset_path}")
    return data


def _build_parser(defaults: dict[str, object]) -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Ordered Bayer dithering preprocessor (per-channel RGB levels or "
            "adaptive N-color palette)."
        )
    )
    parser.add_argument("input", type=Path, help="Input PNG file or directory tree.")
    parser.add_argument("output", type=Path, help="Output PNG file or directory tree.")
    parser.add_argument(
        "--preset",
        type=Path,
        default=None,
        help="Optional JSON preset file for default parameters.",
    )
    parser.add_argument(
        "--mode",
        choices=("channel", "palette"),
        default=defaults.get("mode", "channel"),
    )
    parser.add_argument("--r-levels", type=int, default=defaults.get("r_levels", 32))
    parser.add_argument("--g-levels", type=int, default=defaults.get("g_levels", 32))
    parser.add_argument("--b-levels", type=int, default=defaults.get("b_levels", 32))
    parser.add_argument("--colors", type=int, default=defaults.get("colors", 96))
    parser.add_argument(
        "--matrix",
        type=int,
        choices=(2, 4, 8),
        default=defaults.get("matrix", 8),
    )
    parser.add_argument("--strength", type=float, default=defaults.get("strength", 1.0))
    parser.add_argument(
        "--linear-light",
        action="store_true",
        default=bool(defaults.get("linear_light", False)),
    )
    parser.add_argument(
        "--alpha-mode",
        choices=("preserve", "levels"),
        default=defaults.get("alpha_mode", "preserve"),
    )
    parser.add_argument(
        "--alpha-levels", type=int, default=defaults.get("alpha_levels", 255)
    )
    parser.add_argument(
        "--alpha-threshold", type=int, default=defaults.get("alpha_threshold", 128)
    )
    parser.add_argument(
        "--accent-slots", type=int, default=defaults.get("accent_slots")
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """Apply ordered Bayer dithering to a PNG file or directory tree.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    pre_parser = argparse.ArgumentParser(add_help=False)
    pre_parser.add_argument("--preset", type=Path, default=None)
    pre_args, _ = pre_parser.parse_known_args(argv)

    try:
        defaults = (
            load_preset_defaults(pre_args.preset) if pre_args.preset is not None else {}
        )
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1

    args = _build_parser(defaults).parse_args(argv)
    cfg = BayerConfig(
        mode=args.mode,
        levels=(args.r_levels, args.g_levels, args.b_levels),
        colors=args.colors,
        matrix_size=args.matrix,
        strength=args.strength,
        linear_light=args.linear_light,
        alpha_mode=args.alpha_mode,
        alpha_levels=args.alpha_levels,
        alpha_threshold=args.alpha_threshold,
        accent_slots=args.accent_slots,
    )

    try:
        if args.input.is_file():
            process_image(args.input, args.output, cfg=cfg)
            print(f"PASS: {args.output}")
            return 0
        if not args.input.is_dir():
            print(f"FAIL: Input path does not exist: {args.input}", file=sys.stderr)
            return 1

        pngs = sorted(
            p for p in args.input.rglob("*.png") if not p.stem.endswith("_debug_grid")
        )
        if not pngs:
            print(f"FAIL: No PNG files found under {args.input}", file=sys.stderr)
            return 1
        for src in pngs:
            process_image(src, args.output / src.relative_to(args.input), cfg=cfg)
        print(
            f"PASS: Bayer-dithered {len(pngs)} PNG(s) ({cfg.mode} mode) "
            f"-> {args.output}"
        )
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    else:
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
