#!/usr/bin/env python3
"""
Turnkey sprite normalizer for per-action frame directories and horizontal sprite sheets.

Uses grid-cell delta-E filtering (to ignore action flashes), Gaussian smoothing
(to handle Bayer dithering), and decoupled per-channel CIELAB alignment with
soft-knee highlight protection so white levels never clip and bright magic/effect
colors never wash out.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
from pathlib import Path
import re
import sys

import numpy as np
from PIL import Image
from skimage import color, filters, io, util

_NUM_RE = re.compile(r"(\d+)")


@dataclass(frozen=True)
class NormalizeConfig:
    """Configuration for CIELAB frame normalization."""

    grid_rows: int = 24
    grid_cols: int = 24
    max_delta_e: float = 14.0
    min_cell_opacity: float = 0.7
    min_matching_cells: int = 4
    strength_l: float = 0.85
    strength_ab: float = 0.80
    strength_sat: float = 0.45
    blur_sigma: float = 2.0
    alpha_threshold: int = 128
    meter_mode: str = "grid"
    on_low_match: str = "error"
    save_debug_grid: bool = False


def natural_frame_key(path: Path) -> tuple[int, str]:
    """Sort frame filenames numerically when a number is present (f1, f2, ..., f10)."""
    match = _NUM_RE.search(path.stem)
    if match:
        return (int(match.group(1)), path.name)
    return (sys.maxsize, path.name)


def slice_frames(height: int, width: int, frame_w: int, frame_h: int) -> list[tuple[slice, slice]]:
    """Return row-major frame slices for a sprite sheet."""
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
    """Partition a frame into a uniform grid of measurement cells."""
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
    """Compute median CIELAB color per sufficiently opaque grid cell."""
    medians: dict[int, np.ndarray] = {}
    for idx, (cy, cx) in enumerate(grid_cells):
        solid = frame_alpha[cy, cx] >= alpha_threshold
        if solid.size > 0 and solid.mean() >= min_cell_opacity:
            medians[idx] = np.median(frame_lab[cy, cx][solid], axis=0)
    return medians


def smooth_for_measurement(frame_lab: np.ndarray, sigma: float) -> np.ndarray:
    """Apply optional Gaussian blur to suppress dither noise during measurement."""
    if sigma <= 0.0:
        return frame_lab
    return filters.gaussian(frame_lab, sigma=sigma, channel_axis=-1, preserve_range=True)


def load_image_lab(path: Path) -> tuple[np.ndarray, np.ndarray, bool]:
    """Load a PNG as `(lab, alpha, has_alpha)`."""
    img = io.imread(path)
    has_alpha = img.ndim == 3 and img.shape[2] == 4
    if img.ndim == 2:
        rgb = util.img_as_float(color.gray2rgb(img))
    else:
        rgb = util.img_as_float(img[:, :, :3])
    alpha = img[:, :, 3].astype(np.uint8) if has_alpha else np.full(rgb.shape[:2], 255, dtype=np.uint8)
    lab = color.rgb2lab(rgb)
    return lab, alpha, has_alpha


def soft_rolloff_highlights(L: np.ndarray, knee: float = 85.0, ceiling: float = 99.0) -> np.ndarray:
    """Compress values above `knee` smoothly toward `ceiling` so white shading never clips."""
    out = L.copy()
    mask = out > knee
    if np.any(mask):
        headroom = ceiling - knee
        excess = out[mask] - knee
        out[mask] = knee + headroom * (1.0 - np.exp(-excess / headroom))
    return out


def normalize_frame_against_ref(
    frame_lab: np.ndarray,
    frame_alpha: np.ndarray,
    ref_lab_meas: np.ndarray,
    ref_alpha: np.ndarray,
    ref_cell_medians: dict[int, np.ndarray],
    grid_cells: list[tuple[slice, slice]],
    cfg: NormalizeConfig,
    label: str,
) -> tuple[np.ndarray, np.ndarray | None, str]:
    """Normalize one frame in CIELAB space against a pre-measured reference frame."""
    frame_lab = frame_lab.copy()
    frame_lab_meas = smooth_for_measurement(frame_lab, cfg.blur_sigma)

    matched_cells: list[int] = []
    ref_cell_mask = np.zeros_like(ref_alpha, dtype=bool)
    curr_cell_mask = np.zeros_like(frame_alpha, dtype=bool)

    if cfg.meter_mode == "global":
        ref_cell_mask = ref_alpha >= cfg.alpha_threshold
        curr_cell_mask = frame_alpha >= cfg.alpha_threshold
        mode_note = "global"
    else:
        curr_cell_medians = get_cell_medians(
            frame_lab_meas, frame_alpha, grid_cells, cfg.alpha_threshold, cfg.min_cell_opacity
        )
        for c_idx, ref_vec in ref_cell_medians.items():
            if c_idx in curr_cell_medians:
                delta_e = float(np.linalg.norm(curr_cell_medians[c_idx] - ref_vec))
                if delta_e <= cfg.max_delta_e:
                    matched_cells.append(c_idx)

        if len(matched_cells) < cfg.min_matching_cells:
            if cfg.on_low_match == "error":
                raise ValueError(
                    f"[{label}] Only {len(matched_cells)} grid cells matched reference "
                    f"(minimum required: {cfg.min_matching_cells}, max_delta_e={cfg.max_delta_e}). "
                    "Tune --max-delta-e / --min-matching-cells or pass --on-low-match global."
                )
            ref_cell_mask = ref_alpha >= cfg.alpha_threshold
            curr_cell_mask = frame_alpha >= cfg.alpha_threshold
            mode_note = f"global-override (matched {len(matched_cells)} cells)"
        else:
            for c_idx in matched_cells:
                cy, cx = grid_cells[c_idx]
                ref_cell_mask[cy, cx] = ref_alpha[cy, cx] >= cfg.alpha_threshold
                curr_cell_mask[cy, cx] = frame_alpha[cy, cx] >= cfg.alpha_threshold
            mode_note = f"{len(matched_cells)} cells"

    apply_mask = frame_alpha > 0
    if not np.any(curr_cell_mask) or not np.any(ref_cell_mask):
        raise ValueError(f"[{label}] Frame or reference has no opaque pixels above alpha_threshold={cfg.alpha_threshold}.")

    if cfg.strength_l > 0.0:
        ref_L_sample = ref_lab_meas[:, :, 0][ref_cell_mask & (ref_lab_meas[:, :, 0] <= 85.0)]
        curr_L_sample = frame_lab_meas[:, :, 0][curr_cell_mask & (frame_lab_meas[:, :, 0] <= 85.0)]
        if ref_L_sample.size > 0 and curr_L_sample.size > 0:
            l_shift = (float(np.median(ref_L_sample)) - float(np.median(curr_L_sample))) * cfg.strength_l
            L_shifted = frame_lab[:, :, 0][apply_mask] + l_shift
            frame_lab[:, :, 0][apply_mask] = soft_rolloff_highlights(L_shifted, knee=85.0, ceiling=99.0)

    if cfg.strength_ab > 0.0:
        for ch in (1, 2):
            ref_med = float(np.median(ref_lab_meas[:, :, ch][ref_cell_mask]))
            curr_med = float(np.median(frame_lab_meas[:, :, ch][curr_cell_mask]))
            ab_shift = (ref_med - curr_med) * cfg.strength_ab
            frame_lab[:, :, ch][apply_mask] += ab_shift

    if cfg.strength_sat > 0.0:
        ref_chroma = np.hypot(ref_lab_meas[:, :, 1], ref_lab_meas[:, :, 2])
        curr_chroma = np.hypot(frame_lab_meas[:, :, 1], frame_lab_meas[:, :, 2])
        ref_c_vals = ref_chroma[ref_cell_mask & (ref_chroma >= 6.0)]
        curr_c_vals = curr_chroma[curr_cell_mask & (curr_chroma >= 6.0)]
        if ref_c_vals.size > 0 and curr_c_vals.size > 0:
            ref_c_med = float(np.median(ref_c_vals))
            curr_c_med = float(np.median(curr_c_vals))
            if curr_c_med > 1e-4:
                raw_ratio = np.clip(ref_c_med / curr_c_med, 0.85, 1.25)
                sat_scale = 1.0 + (raw_ratio - 1.0) * cfg.strength_sat
                frame_lab[:, :, 1][apply_mask] *= sat_scale
                frame_lab[:, :, 2][apply_mask] *= sat_scale

    frame_lab[:, :, 0] = np.clip(frame_lab[:, :, 0], 0, 100)
    frame_lab[:, :, 1] = np.clip(frame_lab[:, :, 1], -128, 127)
    frame_lab[:, :, 2] = np.clip(frame_lab[:, :, 2], -128, 127)

    dbg_overlay = None
    if cfg.save_debug_grid:
        dbg_overlay = util.img_as_ubyte(np.clip(color.lab2rgb(frame_lab), 0, 1))
        for c_idx in matched_cells:
            cy, cx = grid_cells[c_idx]
            dbg_overlay[cy, cx, 1] = np.minimum(255, dbg_overlay[cy, cx, 1].astype(int) + 90)

    return frame_lab, dbg_overlay, mode_note


def save_lab_png(path: Path, lab: np.ndarray, alpha: np.ndarray, has_alpha: bool) -> None:
    """Convert CIELAB + alpha back to PNG and save without mutating dimensions."""
    rgb_out = util.img_as_ubyte(np.clip(color.lab2rgb(lab), 0, 1))
    out_img = np.dstack((rgb_out, alpha)) if has_alpha else rgb_out
    path.parent.mkdir(parents=True, exist_ok=True)
    io.imsave(path, out_img)


def normalize_frame_tree(
    input_dir: Path,
    output_dir: Path,
    ref_action: str,
    ref_frame_idx: int,
    ref_sheet_path: Path | None,
    cfg: NormalizeConfig,
) -> None:
    """Normalize a per-action directory tree (`<input_dir>/<action>/*.png`) into `000..NNN.png`."""
    action_dirs = sorted(
        p for p in input_dir.iterdir() if p.is_dir() and not p.name.startswith("_")
    )
    if not action_dirs:
        raise ValueError(f"No action subdirectories found in {input_dir}")

    action_frames: dict[str, list[Path]] = {}
    expected_size: tuple[int, int] | None = None
    mismatches: list[str] = []

    for adir in action_dirs:
        pngs = sorted(
            (p for p in adir.glob("*.png") if not p.stem.endswith("_debug_grid")),
            key=natural_frame_key,
        )
        if not pngs:
            raise ValueError(f"Action directory '{adir.name}' contains no PNG frames: {adir}")
        for p in pngs:
            with Image.open(p) as im:
                size = im.size
            if expected_size is None:
                expected_size = size
            elif size != expected_size:
                mismatches.append(f"  {p}: {size[0]}x{size[1]} (expected {expected_size[0]}x{expected_size[1]})")
        action_frames[adir.name] = pngs

    if mismatches:
        raise ValueError(
            "Frame dimension mismatch across action directories (refusing to resize):\n"
            + "\n".join(mismatches)
        )

    assert expected_size is not None
    frame_w, frame_h = expected_size
    grid_cells = build_grid(frame_h, frame_w, cfg.grid_rows, cfg.grid_cols)

    if ref_sheet_path is not None:
        ref_lab, ref_alpha, _ = load_image_lab(ref_sheet_path)
        if ref_lab.shape[1] != frame_w or ref_lab.shape[0] != frame_h:
            raise ValueError(
                f"Reference image {ref_sheet_path} size {ref_lab.shape[1]}x{ref_lab.shape[0]} "
                f"does not match frame size {frame_w}x{frame_h}."
            )
        ref_label = ref_sheet_path.name
    else:
        if ref_action not in action_frames:
            raise ValueError(
                f"Reference action '{ref_action}' not found in {input_dir}. "
                f"Available: {', '.join(sorted(action_frames))}"
            )
        ref_list = action_frames[ref_action]
        if not (0 <= ref_frame_idx < len(ref_list)):
            raise IndexError(
                f"Reference frame index {ref_frame_idx} out of range for '{ref_action}' (0..{len(ref_list) - 1})."
            )
        ref_path = ref_list[ref_frame_idx]
        ref_lab, ref_alpha, _ = load_image_lab(ref_path)
        ref_label = f"{ref_action}/{ref_path.name}"

    ref_lab_meas = smooth_for_measurement(ref_lab, cfg.blur_sigma)
    ref_cell_medians = get_cell_medians(
        ref_lab_meas, ref_alpha, grid_cells, cfg.alpha_threshold, cfg.min_cell_opacity
    )
    if not ref_cell_medians and cfg.meter_mode == "grid":
        raise ValueError(f"No solid grid cells found in reference frame {ref_label}.")

    print(f"Master reference: {ref_label} ({frame_w}x{frame_h})")

    for action_name, pngs in action_frames.items():
        for idx, frame_path in enumerate(pngs):
            out_path = output_dir / action_name / f"{idx:03d}.png"
            is_ref = ref_sheet_path is None and action_name == ref_action and idx == ref_frame_idx
            frame_lab, frame_alpha, has_alpha = load_image_lab(frame_path)
            if is_ref:
                save_lab_png(out_path, frame_lab, frame_alpha, has_alpha)
                print(f"  [{action_name}/{frame_path.name} -> {out_path.name}] reference frame (copied)")
                continue

            norm_lab, dbg_overlay, note = normalize_frame_against_ref(
                frame_lab=frame_lab,
                frame_alpha=frame_alpha,
                ref_lab_meas=ref_lab_meas,
                ref_alpha=ref_alpha,
                ref_cell_medians=ref_cell_medians,
                grid_cells=grid_cells,
                cfg=cfg,
                label=f"{action_name}/{frame_path.name}",
            )
            save_lab_png(out_path, norm_lab, frame_alpha, has_alpha)
            if dbg_overlay is not None:
                dbg_out = np.dstack((dbg_overlay, frame_alpha)) if has_alpha else dbg_overlay
                dbg_path = out_path.with_name(f"{out_path.stem}_debug_grid.png")
                io.imsave(dbg_path, dbg_out)
            print(f"  [{action_name}/{frame_path.name} -> {out_path.name}] sampled {note}")


def normalize_sheet(
    input_path: Path,
    output_path: Path,
    frame_w: int,
    frame_h: int | None,
    ref_sheet_path: Path | None,
    ref_frame_idx: int,
    cfg: NormalizeConfig,
) -> None:
    """Normalize a horizontal/grid sprite sheet against a reference frame."""
    lab, alpha, has_alpha = load_image_lab(input_path)
    h, w = lab.shape[:2]
    actual_frame_h = frame_h or h
    frames = slice_frames(h, w, frame_w, actual_frame_h)
    grid_cells = build_grid(actual_frame_h, frame_w, cfg.grid_rows, cfg.grid_cols)

    if ref_sheet_path is not None and ref_sheet_path.resolve() != input_path.resolve():
        ref_lab_full, ref_alpha_full, _ = load_image_lab(ref_sheet_path)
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

    ref_lab_meas = smooth_for_measurement(ref_lab, cfg.blur_sigma)
    ref_cell_medians = get_cell_medians(
        ref_lab_meas, ref_alpha, grid_cells, cfg.alpha_threshold, cfg.min_cell_opacity
    )
    if not ref_cell_medians and cfg.meter_mode == "grid":
        raise ValueError(f"No solid grid cells found in reference frame {ref_frame_idx}.")

    debug_img = util.img_as_ubyte(np.clip(color.lab2rgb(lab), 0, 1)) if cfg.save_debug_grid else None

    for idx, (fy, fx) in enumerate(frames):
        if is_self_ref and idx == ref_frame_idx:
            continue
        norm_lab, dbg_overlay, note = normalize_frame_against_ref(
            frame_lab=lab[fy, fx],
            frame_alpha=alpha[fy, fx],
            ref_lab_meas=ref_lab_meas,
            ref_alpha=ref_alpha,
            ref_cell_medians=ref_cell_medians,
            grid_cells=grid_cells,
            cfg=cfg,
            label=f"{input_path.name}#frame{idx:02d}",
        )
        lab[fy, fx] = norm_lab
        if debug_img is not None and dbg_overlay is not None:
            debug_img[fy, fx] = dbg_overlay
        print(f"  [{input_path.name}] Frame {idx:02d}: sampled {note}")

    save_lab_png(output_path, lab, alpha, has_alpha)
    if debug_img is not None:
        dbg_out = np.dstack((debug_img, alpha)) if has_alpha else debug_img
        dbg_path = output_path.with_name(f"{output_path.stem}_debug_grid{output_path.suffix}")
        io.imsave(dbg_path, dbg_out)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Normalize brightness, hue, and saturation across per-action sprite frame directories or sprite sheets."
    )
    parser.add_argument("input", type=Path, help="Input PNG sheet, directory of sheets, or directory of action subdirectories.")
    parser.add_argument("output", type=Path, help="Output PNG file or directory.")
    parser.add_argument("--frame-width", "-w", type=int, default=None, help="Width of a single frame (required for sprite-sheet mode).")
    parser.add_argument("--frame-height", "-H", type=int, default=None, help="Height of a single frame (defaults to full sheet height).")
    parser.add_argument("--ref-sheet", type=Path, default=None, help="External reference PNG frame or sheet.")
    parser.add_argument("--ref-action", type=str, default="idle", help="Reference action subdirectory in frame-tree mode (default: idle).")
    parser.add_argument("--ref-frame", type=int, default=0, help="Reference frame index (0-based, default: 0).")
    parser.add_argument("--grid", type=int, default=24, help="Grid divisions per axis (default: 24 -> 24x24).")
    parser.add_argument("--max-delta-e", type=float, default=14.0, help="Max CIELAB color diff for cell matching (default: 14.0).")
    parser.add_argument("--min-matching-cells", type=int, default=4, help="Minimum matched grid cells required (default: 4).")
    parser.add_argument("--strength-l", type=float, default=0.85, help="Brightness shift strength 0.0-1.0 (default: 0.85).")
    parser.add_argument("--strength-ab", type=float, default=0.80, help="Hue/tint shift strength 0.0-1.0 (default: 0.80).")
    parser.add_argument("--strength-sat", type=float, default=0.45, help="Saturation ratio strength 0.0-1.0 (default: 0.45).")
    parser.add_argument("--blur-sigma", type=float, default=2.0, help="Gaussian blur sigma for dither-safe measurement (default: 2.0).")
    parser.add_argument("--meter-mode", choices=("grid", "global"), default="grid", help="Cell-filtered metering or global opaque-pixel metering (default: grid).")
    parser.add_argument("--on-low-match", choices=("error", "global"), default="error", help="Behavior when fewer than --min-matching-cells match (default: error).")
    parser.add_argument("--debug-grid", action="store_true", help="Save a *_debug_grid.png highlighting which cells were sampled.")

    args = parser.parse_args()
    cfg = NormalizeConfig(
        grid_rows=args.grid,
        grid_cols=args.grid,
        max_delta_e=args.max_delta_e,
        min_matching_cells=args.min_matching_cells,
        strength_l=args.strength_l,
        strength_ab=args.strength_ab,
        strength_sat=args.strength_sat,
        blur_sigma=args.blur_sigma,
        meter_mode=args.meter_mode,
        on_low_match=args.on_low_match,
        save_debug_grid=args.debug_grid,
    )

    try:
        if args.input.is_file():
            if args.frame_width is None:
                raise ValueError("--frame-width is required when normalizing a sprite-sheet file.")
            normalize_sheet(
                input_path=args.input,
                output_path=args.output,
                frame_w=args.frame_width,
                frame_h=args.frame_height,
                ref_sheet_path=args.ref_sheet,
                ref_frame_idx=args.ref_frame,
                cfg=cfg,
            )
            return 0

        if not args.input.is_dir():
            raise FileNotFoundError(f"Input path does not exist: {args.input}")

        subdirs = [p for p in args.input.iterdir() if p.is_dir() and not p.name.startswith("_")]
        if subdirs:
            normalize_frame_tree(
                input_dir=args.input,
                output_dir=args.output,
                ref_action=args.ref_action,
                ref_frame_idx=args.ref_frame,
                ref_sheet_path=args.ref_sheet,
                cfg=cfg,
            )
            return 0

        if args.frame_width is None:
            raise ValueError("--frame-width is required when normalizing a directory of sprite sheets.")
        pngs = sorted(p for p in args.input.glob("*.png") if not p.stem.endswith("_debug_grid"))
        if not pngs:
            raise ValueError(f"No PNG files or action subdirectories found in {args.input}")
        ref_sheet = args.ref_sheet or pngs[0]
        print(f"Master reference: {ref_sheet.name} (frame {args.ref_frame})")
        for sheet_path in pngs:
            normalize_sheet(
                input_path=sheet_path,
                output_path=args.output / sheet_path.name,
                frame_w=args.frame_width,
                frame_h=args.frame_height,
                ref_sheet_path=ref_sheet,
                ref_frame_idx=args.ref_frame,
                cfg=cfg,
            )
        return 0
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
