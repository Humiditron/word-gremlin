#!/usr/bin/env python3
"""
Standalone ordered Bayer dithering preprocessor for Word Gremlin skins.

Supports two modes:
  1. `channel`: GIMP GEGL-equivalent per-channel RGB level quantization
     (e.g., 32/32/32 = 32,768 colors, RGBA PNG color_type=6).
  2. `palette`: Adaptive N-color palette quantization with ordered Bayer
     dithering (e.g., 96 colors, indexed PNG color_type=3 + tRNS).

By default (`--alpha-mode preserve`), 8-bit alpha is kept untouched (matching
GIMP Alpha=255) and RGB values on fully transparent pixels (alpha == 0) are
zeroed to maximize PNG/Zstd compression.
"""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

import numpy as np
from PIL import Image
from scipy.spatial import cKDTree


def build_bayer_matrix(size: int) -> np.ndarray:
    """Recursively construct a normalized `[0, 1)` Bayer threshold matrix of size 2, 4, or 8."""
    if size not in (2, 4, 8):
        raise ValueError(f"Bayer matrix size must be 2, 4, or 8 (got {size}).")
    m = np.array([[0, 2], [3, 1]], dtype=np.float32)
    cur = 2
    while cur < size:
        m = np.block(
            [
                [4 * m + 0, 4 * m + 2],
                [4 * m + 3, 4 * m + 1],
            ]
        )
        cur *= 2
    return (m + 0.5) / float(size * size)


def srgb_to_linear(c: np.ndarray) -> np.ndarray:
    """Convert normalized sRGB [0, 1] to linear light."""
    return np.where(c <= 0.04045, c / 12.92, np.power((c + 0.055) / 1.055, 2.4))


def linear_to_srgb(c: np.ndarray) -> np.ndarray:
    """Convert linear light [0, 1] to sRGB [0, 1]."""
    c = np.clip(c, 0.0, 1.0)
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.power(c, 1.0 / 2.4) - 0.055)


def quantize_channel_bayer(
    rgb: np.ndarray,
    levels: tuple[int, int, int],
    bayer_tiled: np.ndarray,
    strength: float,
    linear_light: bool,
) -> np.ndarray:
    """Apply ordered Bayer dithering independently to R, G, and B channels."""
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


def quantize_alpha_levels(alpha: np.ndarray, levels: int, bayer_tiled: np.ndarray, strength: float) -> np.ndarray:
    """Quantize alpha channel to `levels` steps using ordered Bayer dithering."""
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
    """
    Pick `accent_slots` underrepresented high-contrast RGBA colors via greedy
    farthest-point sampling in perceptually weighted 4D RGBA space.
    """
    if accent_slots <= 0 or visible_pixels.shape[0] == 0:
        return np.empty((0, 4), dtype=np.float32)

    # Deduplicate at 6-bit RGBA bins while keeping exact original pixel RGBA values.
    binned = visible_pixels >> 2
    _, uniq_idx = np.unique(binned, axis=0, return_index=True)
    cand_rgba = visible_pixels[uniq_idx].astype(np.float32)

    weights = np.array([1.414, 2.0, 1.732, 1.5], dtype=np.float32)
    tree = cKDTree(base_palette * weights)
    dists, _ = tree.query(cand_rgba * weights, workers=-1)
    min_dist_sq = dists.astype(np.float32) ** 2

    chosen: list[np.ndarray] = []
    cand_weighted = cand_rgba * weights
    for _ in range(accent_slots):
        best_idx = int(np.argmax(min_dist_sq))
        if min_dist_sq[best_idx] <= 1.0:
            break
        pick = cand_rgba[best_idx]
        chosen.append(pick)
        diff = cand_weighted - (pick * weights)
        d2 = np.sum(diff * diff, axis=1)
        min_dist_sq = np.minimum(min_dist_sq, d2)

    if not chosen:
        return np.empty((0, 4), dtype=np.float32)
    return np.vstack(chosen)


def quantize_palette_bayer(
    rgb_u8: np.ndarray,
    alpha_u8: np.ndarray,
    colors: int,
    bayer_tiled: np.ndarray,
    strength: float,
    alpha_threshold: int,
    accent_slots: int | None = None,
) -> tuple[Image.Image, bytes]:
    """
    Build an adaptive N-color 4D RGBA palette (FASTOCTREE base + farthest-point
    accent/glow slots), apply ordered Bayer dithering in RGBA space (preserving
    solid alpha=255 and dithering 0<alpha<255 glow ramps), and emit an indexed
    PNG (`P` mode + 256-byte `tRNS` alpha table).
    """
    _ = alpha_threshold  # Retained in signature for preset compatibility; alpha > 0 is preserved.
    if not (2 <= colors <= 255):
        raise ValueError(f"Palette color count must be in 2..=255 (reserve 1 slot for transparency, got {colors}).")

    visible_mask = alpha_u8 > 0
    if not np.any(visible_mask):
        raise ValueError("Image has no visible pixels (alpha > 0).")

    visible_pixels = np.column_stack((rgb_u8[visible_mask], alpha_u8[visible_mask]))
    resolved_accents = accent_slots if accent_slots is not None else (24 if colors >= 64 else max(0, colors // 4))
    resolved_accents = max(0, min(resolved_accents, max(0, colors - 8)))
    base_colors = colors - resolved_accents

    sample_img = Image.fromarray(visible_pixels.reshape(1, -1, 4), mode="RGBA")
    quant = sample_img.quantize(colors=base_colors, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)
    raw_rgba = quant.getpalette("RGBA")[: base_colors * 4]
    base_palette = np.array(raw_rgba, dtype=np.float32).reshape(-1, 4)
    # Drop any unused zero-alpha padding entries; index 0 is reserved for alpha=0.
    base_palette = base_palette[base_palette[:, 3] > 0.5]
    if base_palette.shape[0] == 0:
        base_palette = np.array([[255.0, 255.0, 255.0, 255.0]], dtype=np.float32)

    accents = select_accent_colors(visible_pixels, base_palette, resolved_accents)
    palette_rgba = np.vstack([base_palette, accents]) if accents.size > 0 else base_palette
    palette_u8 = np.clip(np.round(palette_rgba), 0, 255).astype(np.uint8)
    actual_colors = palette_u8.shape[0]

    # Estimate per-channel spread for Bayer perturbation scaling.
    spread = np.maximum(np.std(palette_u8.astype(np.float32), axis=0) / max(1.0, float(actual_colors) ** (1.0 / 3.0)), 4.0)
    bayer_centered = (bayer_tiled - 0.5) * strength * 1.5

    rgba_f = np.dstack((rgb_u8, alpha_u8)).astype(np.float32)
    rgba_f[:, :, :3] += bayer_centered[:, :, None] * spread[None, None, :3]
    # Only dither alpha on semi-transparent glow pixels (0 < alpha < 255); keep alpha=255 solid.
    glow_mask = (alpha_u8 > 0) & (alpha_u8 < 255)
    rgba_f[:, :, 3][glow_mask] += bayer_centered[glow_mask] * spread[3]
    rgba_f = np.clip(rgba_f, 0.0, 255.0)

    # Exact nearest-palette-entry lookup via cKDTree in perceptually weighted 4D RGBA space.
    weights = np.array([1.414, 2.0, 1.732, 1.5], dtype=np.float32)
    h, w, _ = rgba_f.shape
    tree = cKDTree(palette_u8.astype(np.float32) * weights)
    indices = np.zeros((h, w), dtype=np.uint8)
    visible_pts = rgba_f[visible_mask] * weights
    _, nearest = tree.query(visible_pts, workers=-1)
    indices[visible_mask] = nearest.astype(np.uint8) + 1  # index 0 reserved for alpha=0

    rgb_list = [0, 0, 0] + palette_u8[:, :3].flatten().tolist()
    rgb_list.extend([0] * (256 * 3 - len(rgb_list)))

    alpha_table = [0] + palette_u8[:, 3].tolist()
    alpha_table.extend([255] * (256 - len(alpha_table)))
    trns_bytes = bytes(alpha_table[:256])

    out_im = Image.fromarray(indices, mode="P")
    out_im.putpalette(rgb_list)
    out_im.info["transparency"] = trns_bytes
    return out_im, trns_bytes


def process_image(
    src_path: Path,
    dst_path: Path,
    mode: str,
    levels: tuple[int, int, int],
    colors: int,
    matrix_size: int,
    strength: float,
    linear_light: bool,
    alpha_mode: str,
    alpha_levels: int,
    alpha_threshold: int,
    accent_slots: int | None = None,
) -> None:
    """Read `src_path`, apply Bayer dithering, and save optimized PNG to `dst_path`."""
    with Image.open(src_path) as im:
        rgba = np.array(im.convert("RGBA"), dtype=np.uint8)

    h, w, _ = rgba.shape
    bayer = build_bayer_matrix(matrix_size)
    bayer_tiled = np.tile(bayer, (h // matrix_size + 1, w // matrix_size + 1))[:h, :w]

    rgb_u8 = rgba[:, :, :3]
    alpha_u8 = rgba[:, :, 3]

    if alpha_mode == "levels":
        alpha_u8 = quantize_alpha_levels(alpha_u8, alpha_levels, bayer_tiled, strength)

    dst_path.parent.mkdir(parents=True, exist_ok=True)

    if mode == "channel":
        rgb_f = rgb_u8.astype(np.float32) / 255.0
        q_rgb = quantize_channel_bayer(rgb_f, levels, bayer_tiled, strength, linear_light)
        q_rgb[alpha_u8 == 0] = 0
        out_rgba = np.dstack((q_rgb, alpha_u8))
        Image.fromarray(out_rgba, mode="RGBA").save(dst_path, format="PNG", optimize=True)
    elif mode == "palette":
        out_im, trns_bytes = quantize_palette_bayer(
            rgb_u8=rgb_u8,
            alpha_u8=alpha_u8,
            colors=colors,
            bayer_tiled=bayer_tiled,
            strength=strength,
            alpha_threshold=alpha_threshold,
            accent_slots=accent_slots,
        )
        out_im.save(dst_path, format="PNG", optimize=True, transparency=trns_bytes)
    else:
        raise ValueError(f"Unsupported dithering mode: {mode}")


def load_preset_defaults(preset_path: Path) -> dict:
    """Load JSON preset defaults for Bayer dithering."""
    if not preset_path.is_file():
        raise FileNotFoundError(f"Preset file not found: {preset_path}")
    data = json.loads(preset_path.read_text(encoding="utf-8"))
    if not isinstance(data, dict):
        raise ValueError(f"Preset JSON must be an object: {preset_path}")
    return data


def main(argv: list[str] | None = None) -> int:
    pre_parser = argparse.ArgumentParser(add_help=False)
    pre_parser.add_argument("--preset", type=Path, default=None)
    pre_args, _ = pre_parser.parse_known_args(argv)

    defaults: dict = {}
    try:
        if pre_args.preset is not None:
            defaults = load_preset_defaults(pre_args.preset)
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1

    parser = argparse.ArgumentParser(
        description="Ordered Bayer dithering preprocessor (per-channel RGB levels or adaptive N-color palette)."
    )
    parser.add_argument("input", type=Path, help="Input PNG file or directory tree.")
    parser.add_argument("output", type=Path, help="Output PNG file or directory tree.")
    parser.add_argument("--preset", type=Path, default=None, help="Optional JSON preset file for default parameters.")
    parser.add_argument("--mode", choices=("channel", "palette"), default=defaults.get("mode", "channel"))
    parser.add_argument("--r-levels", type=int, default=defaults.get("r_levels", 32), help="Red channel levels (2..256, default: 32).")
    parser.add_argument("--g-levels", type=int, default=defaults.get("g_levels", 32), help="Green channel levels (2..256, default: 32).")
    parser.add_argument("--b-levels", type=int, default=defaults.get("b_levels", 32), help="Blue channel levels (2..256, default: 32).")
    parser.add_argument("--colors", type=int, default=defaults.get("colors", 96), help="Palette size in palette mode (2..255, default: 96).")
    parser.add_argument("--matrix", type=int, choices=(2, 4, 8), default=defaults.get("matrix", 8), help="Bayer matrix dimension (default: 8).")
    parser.add_argument("--strength", type=float, default=defaults.get("strength", 1.0), help="Dither threshold strength (default: 1.0).")
    parser.add_argument("--linear-light", action="store_true", default=bool(defaults.get("linear_light", False)), help="Dither in linear light instead of sRGB.")
    parser.add_argument("--alpha-mode", choices=("preserve", "levels"), default=defaults.get("alpha_mode", "preserve"), help="Keep 8-bit alpha untouched ('preserve') or quantize ('levels').")
    parser.add_argument("--alpha-levels", type=int, default=defaults.get("alpha_levels", 255), help="Alpha levels when --alpha-mode=levels.")
    parser.add_argument("--alpha-threshold", type=int, default=defaults.get("alpha_threshold", 128), help="Opaque cutoff for palette mode (default: 128).")
    parser.add_argument("--accent-slots", type=int, default=defaults.get("accent_slots", None), help="Palette slots reserved for farthest-point accent colors (default: 24 for >=64 colors).")

    args = parser.parse_args(argv)

    try:
        if args.input.is_file():
            process_image(
                src_path=args.input,
                dst_path=args.output,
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
            print(f"PASS: {args.output}")
            return 0

        if not args.input.is_dir():
            raise FileNotFoundError(f"Input path does not exist: {args.input}")

        pngs = sorted(p for p in args.input.rglob("*.png") if not p.stem.endswith("_debug_grid"))
        if not pngs:
            raise ValueError(f"No PNG files found under {args.input}")

        for src in pngs:
            rel = src.relative_to(args.input)
            dst = args.output / rel
            process_image(
                src_path=src,
                dst_path=dst,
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
        print(f"PASS: Bayer-dithered {len(pngs)} PNG(s) ({args.mode} mode) -> {args.output}")
        return 0
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
