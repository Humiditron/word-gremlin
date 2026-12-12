#!/usr/bin/env python3
"""
Turnkey sprite sheet color, brightness, and hue normalizer.

Uses grid-cell delta-E filtering (to ignore action flashes), Gaussian smoothing
(to handle Bayer dithering), and decoupled per-channel CIELAB alignment with
soft-knee highlight protection so white levels never clip and bright magic/effect
colors never wash out.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys
import numpy as np
from skimage import color, filters, io, util


def slice_frames(height: int, width: int, frame_w: int, frame_h: int) -> list[tuple[slice, slice]]:
    if width % frame_w != 0 or height % frame_h != 0:
        raise ValueError(
            f"Sheet dimensions ({width}x{height}) are not evenly divisible by frame size ({frame_w}x{frame_h})."
        )
    cols = width // frame_w
    rows = height // frame_h
    return [
        (slice(r * frame_h, (r + 1) * frame_h), slice(c * frame_w, (c + 1) * frame_w))
        for r in range(rows)
        for c in range(cols)
    ]


def build_grid(frame_h: int, frame_w: int, grid_rows: int, grid_cols: int) -> list[tuple[slice, slice]]:
    cell_h = max(1, frame_h // grid_rows)
    cell_w = max(1, frame_w // grid_cols)
    return [
        (slice(gr * cell_h, (gr + 1) * cell_h), slice(gc * cell_w, (gc + 1) * cell_w))
        for gr in range(grid_rows)
        for gc in range(grid_cols)
    ]


def get_cell_medians(
    frame_lab: np.ndarray,
    frame_alpha: np.ndarray,
    grid_cells: list[tuple[slice, slice]],
    alpha_threshold: int,
    min_cell_opacity: float,
) -> dict[int, np.ndarray]:
    medians: dict[int, np.ndarray] = {}
    for idx, (cy, cx) in enumerate(grid_cells):
        solid = frame_alpha[cy, cx] >= alpha_threshold
        if solid.size > 0 and solid.mean() >= min_cell_opacity:
            medians[idx] = np.median(frame_lab[cy, cx][solid], axis=0)
    return medians


def smooth_for_measurement(frame_lab: np.ndarray, sigma: float) -> np.ndarray:
    if sigma <= 0.0:
        return frame_lab
    return filters.gaussian(frame_lab, sigma=sigma, channel_axis=-1, preserve_range=True)


def load_sheet(path: Path) -> tuple[np.ndarray, np.ndarray, bool]:
    img = io.imread(path)
    has_alpha = img.ndim == 3 and img.shape[2] == 4
    if img.ndim == 2:
        rgb = util.img_as_float(color.gray2rgb(img))
    else:
        rgb = util.img_as_float(img[:, :, :3])
    alpha = img[:, :, 3] if has_alpha else np.full(rgb.shape[:2], 255, dtype=np.uint8)
    lab = color.rgb2lab(rgb)
    return lab, alpha, has_alpha


def soft_rolloff_highlights(L: np.ndarray, knee: float = 85.0, ceiling: float = 99.0) -> np.ndarray:
    """Compresses values above `knee` smoothly toward `ceiling` so white shading never clips."""
    out = L.copy()
    mask = out > knee
    if np.any(mask):
        headroom = ceiling - knee
        excess = out[mask] - knee
        out[mask] = knee + headroom * (1.0 - np.exp(-excess / headroom))
    return out


def normalize_sheet(
    input_path: Path,
    output_path: Path,
    frame_w: int,
    frame_h: int | None = None,
    ref_sheet_path: Path | None = None,
    ref_frame_idx: int = 0,
    grid_rows: int = 24,
    grid_cols: int = 24,
    max_delta_e: float = 14.0,
    min_cell_opacity: float = 0.7,
    min_matching_cells: int = 4,
    strength_l: float = 0.85,
    strength_ab: float = 0.80,
    strength_sat: float = 0.45,
    blur_sigma: float = 2.0,
    alpha_threshold: int = 128,
    save_debug_grid: bool = False,
) -> None:
    lab, alpha, has_alpha = load_sheet(input_path)
    h, w = lab.shape[:2]
    actual_frame_h = frame_h or h
    frames = slice_frames(h, w, frame_w, actual_frame_h)
    grid_cells = build_grid(actual_frame_h, frame_w, grid_rows, grid_cols)

    if ref_sheet_path is not None and ref_sheet_path.resolve() != input_path.resolve():
        ref_lab_full, ref_alpha_full, _ = load_sheet(ref_sheet_path)
        rh, rw = ref_lab_full.shape[:2]
        ref_frames = slice_frames(rh, rw, frame_w, frame_h or rh)
        ry, rx = ref_frames[ref_frame_idx]
        ref_lab = ref_lab_full[ry, rx]
        ref_alpha = ref_alpha_full[ry, rx]
        is_self_ref = False
    else:
        ry, rx = frames[ref_frame_idx]
        ref_lab = lab[ry, rx].copy()
        ref_alpha = alpha[ry, rx]
        is_self_ref = True

    ref_lab_meas = smooth_for_measurement(ref_lab, blur_sigma)
    ref_cell_medians = get_cell_medians(
        ref_lab_meas, ref_alpha, grid_cells, alpha_threshold, min_cell_opacity
    )
    if not ref_cell_medians:
        raise ValueError(f"No solid grid cells found in reference frame {ref_frame_idx}.")

    debug_img = util.img_as_ubyte(np.clip(color.lab2rgb(lab), 0, 1)) if save_debug_grid else None

    for idx, (fy, fx) in enumerate(frames):
        if is_self_ref and idx == ref_frame_idx:
            continue

        frame_lab = lab[fy, fx].copy()
        frame_alpha = alpha[fy, fx]
        frame_lab_meas = smooth_for_measurement(frame_lab, blur_sigma)

        curr_cell_medians = get_cell_medians(
            frame_lab_meas, frame_alpha, grid_cells, alpha_threshold, min_cell_opacity
        )

        matched_cells: list[int] = []
        for c_idx, ref_vec in ref_cell_medians.items():
            if c_idx in curr_cell_medians:
                delta_e = float(np.linalg.norm(curr_cell_medians[c_idx] - ref_vec))
                if delta_e <= max_delta_e:
                    matched_cells.append(c_idx)

        ref_cell_mask = np.zeros_like(ref_alpha, dtype=bool)
        curr_cell_mask = np.zeros_like(frame_alpha, dtype=bool)

        used_fallback = len(matched_cells) < min_matching_cells
        if not used_fallback:
            for c_idx in matched_cells:
                cy, cx = grid_cells[c_idx]
                ref_cell_mask[cy, cx] = ref_alpha[cy, cx] >= alpha_threshold
                curr_cell_mask[cy, cx] = frame_alpha[cy, cx] >= alpha_threshold
        else:
            ref_cell_mask = ref_alpha >= alpha_threshold
            curr_cell_mask = frame_alpha >= alpha_threshold

        apply_mask = frame_alpha > 0
        if not np.any(curr_cell_mask) or not np.any(ref_cell_mask):
            continue

        # 1. Lightness (L): additive median alignment + soft highlight roll-off
        # Exclude extreme highlights (L > 85) from the median meter so bright eyes/whites don't skew it
        if strength_l > 0.0:
            ref_L_sample = ref_lab_meas[:, :, 0][ref_cell_mask & (ref_lab_meas[:, :, 0] <= 85.0)]
            curr_L_sample = frame_lab_meas[:, :, 0][curr_cell_mask & (frame_lab_meas[:, :, 0] <= 85.0)]
            if ref_L_sample.size > 0 and curr_L_sample.size > 0:
                l_shift = (float(np.median(ref_L_sample)) - float(np.median(curr_L_sample))) * strength_l
                L_shifted = frame_lab[:, :, 0][apply_mask] + l_shift
                frame_lab[:, :, 0][apply_mask] = soft_rolloff_highlights(L_shifted, knee=85.0, ceiling=99.0)

        # 2. Hue / White-balance (a, b): additive shift ONLY on matched body cells
        # No 3x3 cross-channel matrix -> orthogonal effect colors (cyan/gold sparks) never get muted
        if strength_ab > 0.0:
            for ch in (1, 2):
                ref_med = float(np.median(ref_lab_meas[:, :, ch][ref_cell_mask]))
                curr_med = float(np.median(frame_lab_meas[:, :, ch][curr_cell_mask]))
                ab_shift = (ref_med - curr_med) * strength_ab
                frame_lab[:, :, ch][apply_mask] += ab_shift

        # 3. Gentle Chroma (saturation) alignment without compressing high-chroma effect splashes
        if strength_sat > 0.0:
            ref_chroma = np.hypot(ref_lab_meas[:, :, 1], ref_lab_meas[:, :, 2])
            curr_chroma = np.hypot(frame_lab_meas[:, :, 1], frame_lab_meas[:, :, 2])
            ref_c_vals = ref_chroma[ref_cell_mask & (ref_chroma >= 6.0)]
            curr_c_vals = curr_chroma[curr_cell_mask & (curr_chroma >= 6.0)]
            if ref_c_vals.size > 0 and curr_c_vals.size > 0:
                ref_c_med = float(np.median(ref_c_vals))
                curr_c_med = float(np.median(curr_c_vals))
                if curr_c_med > 1e-4:
                    raw_ratio = np.clip(ref_c_med / curr_c_med, 0.85, 1.25)
                    sat_scale = 1.0 + (raw_ratio - 1.0) * strength_sat
                    frame_lab[:, :, 1][apply_mask] *= sat_scale
                    frame_lab[:, :, 2][apply_mask] *= sat_scale

        frame_lab[:, :, 0] = np.clip(frame_lab[:, :, 0], 0, 100)
        frame_lab[:, :, 1] = np.clip(frame_lab[:, :, 1], -128, 127)
        frame_lab[:, :, 2] = np.clip(frame_lab[:, :, 2], -128, 127)
        lab[fy, fx] = frame_lab

        if debug_img is not None and not used_fallback:
            frame_dbg = debug_img[fy, fx]
            for c_idx in matched_cells:
                cy, cx = grid_cells[c_idx]
                frame_dbg[cy, cx, 1] = np.minimum(255, frame_dbg[cy, cx, 1].astype(int) + 90)

        status = f"fallback (matched {len(matched_cells)})" if used_fallback else f"{len(matched_cells)} cells"
        print(f"  [{input_path.name}] Frame {idx:02d}: sampled {status}")

    rgb_out = util.img_as_ubyte(np.clip(color.lab2rgb(lab), 0, 1))
    out_img = np.dstack((rgb_out, alpha)) if has_alpha else rgb_out

    output_path.parent.mkdir(parents=True, exist_ok=True)
    io.imsave(output_path, out_img)

    if debug_img is not None:
        dbg_out = np.dstack((debug_img, alpha)) if has_alpha else debug_img
        dbg_path = output_path.with_name(f"{output_path.stem}_debug_grid{output_path.suffix}")
        io.imsave(dbg_path, dbg_out)


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Normalize brightness, hue, and saturation across sprite sheets without clipping whites or muting effect splashes."
    )
    parser.add_argument("input", type=Path, help="Input PNG file or directory of PNG sheets.")
    parser.add_argument("output", type=Path, help="Output PNG file or directory.")
    parser.add_argument("--frame-width", "-w", type=int, required=True, help="Width of a single frame in pixels.")
    parser.add_argument("--frame-height", "-H", type=int, default=None, help="Height of a single frame (defaults to full sheet height).")
    parser.add_argument("--ref-sheet", type=Path, default=None, help="Master reference sprite sheet to match all sheets against.")
    parser.add_argument("--ref-frame", type=int, default=0, help="Reference frame index (0-based, default: 0).")
    parser.add_argument("--grid", type=int, default=24, help="Grid divisions per axis (default: 24 -> 24x24).")
    parser.add_argument("--max-delta-e", type=float, default=14.0, help="Max CIELAB color diff for cell matching (default: 14.0).")
    parser.add_argument("--strength-l", type=float, default=0.85, help="Brightness shift strength 0.0-1.0 (default: 0.85).")
    parser.add_argument("--strength-ab", type=float, default=0.80, help="Hue/tint shift strength 0.0-1.0 (default: 0.80).")
    parser.add_argument("--strength-sat", type=float, default=0.45, help="Saturation ratio strength 0.0-1.0 (default: 0.45).")
    parser.add_argument("--blur-sigma", type=float, default=2.0, help="Gaussian blur sigma for dither-safe measurement (default: 2.0).")
    parser.add_argument("--debug-grid", action="store_true", help="Save a *_debug_grid.png highlighting which cells were sampled.")

    args = parser.parse_args()

    common_kwargs = dict(
        frame_w=args.frame_width,
        frame_h=args.frame_height,
        ref_frame_idx=args.ref_frame,
        grid_rows=args.grid,
        grid_cols=args.grid,
        max_delta_e=args.max_delta_e,
        strength_l=args.strength_l,
        strength_ab=args.strength_ab,
        strength_sat=args.strength_sat,
        blur_sigma=args.blur_sigma,
        save_debug_grid=args.debug_grid,
    )

    if args.input.is_file():
        normalize_sheet(
            input_path=args.input,
            output_path=args.output,
            ref_sheet_path=args.ref_sheet,
            **common_kwargs,
        )
    elif args.input.is_dir():
        pngs = sorted(p for p in args.input.glob("*.png") if not p.stem.endswith("_debug_grid"))
        if not pngs:
            sys.exit(f"No PNG files found in {args.input}")
        ref_sheet = args.ref_sheet or pngs[0]
        print(f"Master reference: {ref_sheet.name} (frame {args.ref_frame})")
        for sheet_path in pngs:
            normalize_sheet(
                input_path=sheet_path,
                output_path=args.output / sheet_path.name,
                ref_sheet_path=ref_sheet,
                **common_kwargs,
            )
    else:
        sys.exit(f"Input path does not exist: {args.input}")


if __name__ == "__main__":
    main()