#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       normalize_sprites.py              ||#
#||  Abstract:   Turnkey sprite frame normalizer.  ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Turnkey sprite normalizer for per-action frame directories and sprite sheets.

Uses grid-cell delta-E filtering (to ignore action flashes), Gaussian smoothing
(to handle Bayer dithering), and decoupled per-channel CIELAB alignment with
soft-knee highlight protection so white levels never clip and bright magic/effect
colors never wash out.
"""

__all__ = [
    "NormalizeConfig",
    "build_grid",
    "get_cell_medians",
    "load_image_lab",
    "main",
    "natural_frame_key",
    "normalize_frame_against_ref",
    "normalize_frame_tree",
    "normalize_sheet",
    "robust_affine_1d",
    "save_lab_png",
    "slice_frames",
    "smooth_for_measurement",
    "soft_rolloff_highlights",
]

import argparse
import itertools
import sys
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from _skin_common import natural_frame_key
from PIL import Image
from skimage import color, filters, io, util


@dataclass(frozen=True, slots=True)
class _ReferenceContext:
    ref_lab_meas: np.ndarray
    ref_alpha: np.ndarray
    ref_cell_medians: dict[int, np.ndarray]
    grid_cells: list[tuple[slice, slice]]


@dataclass(frozen=True, slots=True)
class _ToneTransform:
    l_gain: float
    l_offset: float
    a_shift: float
    b_shift: float
    sat_scale: float


@dataclass(frozen=True, slots=True)
class NormalizeConfig:
    """Configuration for CIELAB frame normalization."""

    grid_rows: int = 24
    grid_cols: int = 24
    max_delta_e: float = 14.0
    min_cell_opacity: float = 0.7
    min_matching_cells: int = 4
    strength_l: float = 0.95
    strength_ab: float = 0.95
    strength_sat: float = 0.50
    max_gain_dev: float = 0.15
    blur_sigma: float = 2.0
    alpha_threshold: int = 128
    meter_mode: str = "grid"
    on_low_match: str = "error"
    save_debug_grid: bool = False


def slice_frames(
    height: int, width: int, *, frame_w: int, frame_h: int
) -> list[tuple[slice, slice]]:
    """Return row-major frame slices for a sprite sheet.

    Args:
        height: Sheet height in pixels.
        width: Sheet width in pixels.
        frame_w: Single frame width in pixels.
        frame_h: Single frame height in pixels.

    Returns:
        List of ``(row_slice, col_slice)`` tuples in row-major order.

    Raises:
        ValueError: If sheet dimensions are not evenly divisible by frame size.
    """
    if width % frame_w != 0 or height % frame_h != 0:
        raise ValueError(
            f"Sheet dimensions ({width}x{height}) are not evenly divisible by "
            f"frame size ({frame_w}x{frame_h})."
        )
    cols = width // frame_w
    rows = height // frame_h
    return [
        (slice(r * frame_h, (r + 1) * frame_h), slice(c * frame_w, (c + 1) * frame_w))
        for r, c in itertools.product(range(rows), range(cols))
    ]


def build_grid(
    frame_h: int, frame_w: int, *, grid_rows: int, grid_cols: int
) -> list[tuple[slice, slice]]:
    """Partition a frame into a uniform grid of measurement cells.

    Args:
        frame_h: Frame height in pixels.
        frame_w: Frame width in pixels.
        grid_rows: Number of vertical grid rows.
        grid_cols: Number of horizontal grid columns.

    Returns:
        List of ``(row_slice, col_slice)`` measurement cell bounds.
    """
    cell_h = max(1, frame_h // grid_rows)
    cell_w = max(1, frame_w // grid_cols)
    return [
        (slice(gr * cell_h, (gr + 1) * cell_h), slice(gc * cell_w, (gc + 1) * cell_w))
        for gr, gc in itertools.product(range(grid_rows), range(grid_cols))
    ]


def get_cell_medians(
    frame_lab: np.ndarray,
    frame_alpha: np.ndarray,
    grid_cells: list[tuple[slice, slice]],
    *,
    alpha_threshold: int,
    min_cell_opacity: float,
) -> dict[int, np.ndarray]:
    """Compute median CIELAB color per sufficiently opaque grid cell.

    Args:
        frame_lab: Frame image in CIELAB coordinates.
        frame_alpha: 8-bit alpha channel array.
        grid_cells: Measurement cell slices from ``build_grid``.
        alpha_threshold: Minimum alpha value treated as opaque.
        min_cell_opacity: Minimum opaque pixel fraction required per cell.

    Returns:
        Mapping of cell index to 3-element median CIELAB vector.
    """
    medians: dict[int, np.ndarray] = {}
    for idx, (cy, cx) in enumerate(grid_cells):
        solid = frame_alpha[cy, cx] >= alpha_threshold
        if solid.size > 0 and solid.mean() >= min_cell_opacity:
            medians[idx] = np.median(frame_lab[cy, cx][solid], axis=0)
    return medians


def smooth_for_measurement(frame_lab: np.ndarray, sigma: float) -> np.ndarray:
    """Apply optional Gaussian blur to suppress dither noise during measurement.

    Args:
        frame_lab: Input CIELAB image array.
        sigma: Gaussian standard deviation in pixels (``<= 0`` skips blur).

    Returns:
        Smoothed CIELAB image array.
    """
    if sigma <= 0.0:
        return frame_lab
    return filters.gaussian(
        frame_lab, sigma=sigma, channel_axis=-1, preserve_range=True
    )


def load_image_lab(path: Path) -> tuple[np.ndarray, np.ndarray, bool]:
    """Load a PNG image as ``(lab, alpha, has_alpha)``.

    Args:
        path: Source PNG file path.

    Returns:
        Tuple of ``(cielab_array, alpha_u8, has_alpha)``.
    """
    img = io.imread(path)
    has_alpha = img.ndim == 3 and img.shape[2] == 4
    rgb = (
        util.img_as_float(color.gray2rgb(img))
        if img.ndim == 2
        else util.img_as_float(img[:, :, :3])
    )
    alpha = (
        img[:, :, 3].astype(np.uint8)
        if has_alpha
        else np.full(rgb.shape[:2], 255, dtype=np.uint8)
    )
    return color.rgb2lab(rgb), alpha, has_alpha


def soft_rolloff_highlights(
    lightness: np.ndarray, *, knee: float = 95.0, ceiling: float = 100.0
) -> np.ndarray:
    """Compress lightness values above ``knee`` smoothly toward ``ceiling``.

    Args:
        lightness: CIELAB L* channel array.
        knee: Threshold above which soft compression starts.
        ceiling: Asymptotic upper bound for compressed lightness.

    Returns:
        Highlight-protected lightness array.
    """
    out = lightness.copy()
    mask = out > knee
    if np.any(mask):
        headroom = max(1e-4, ceiling - knee)
        excess = out[mask] - knee
        out[mask] = knee + headroom * (1.0 - np.exp(-excess / headroom))
    return out


def robust_affine_1d(
    src_vals: np.ndarray,
    ref_vals: np.ndarray,
    *,
    max_gain_dev: float = 0.15,
) -> tuple[float, float]:
    """Fit ``ref_vals ~= gain * src_vals + offset`` via Huber IRLS.

    Args:
        src_vals: 1-D source lightness samples paired with ``ref_vals``.
        ref_vals: 1-D reference lightness samples.
        max_gain_dev: Maximum allowed deviation of ``gain`` from ``1.0``.

    Returns:
        Tuple of ``(gain, offset)``.
    """
    if src_vals.size < 4 or float(np.std(src_vals)) < 2.0:
        return 1.0, float(np.median(ref_vals - src_vals))

    gain = 1.0
    offset = float(np.median(ref_vals - src_vals))
    lo_gain = 1.0 - max_gain_dev
    hi_gain = 1.0 + max_gain_dev

    for _ in range(8):
        resid = ref_vals - (gain * src_vals + offset)
        mad = float(np.median(np.abs(resid))) + 1e-3
        delta = 1.5 * 1.4826 * mad
        abs_r = np.abs(resid)
        weights = np.where(abs_r <= delta, 1.0, delta / np.maximum(abs_r, 1e-6))
        sum_w = float(np.sum(weights))
        if sum_w < 1e-6:
            break
        mean_x = float(np.sum(weights * src_vals) / sum_w)
        mean_y = float(np.sum(weights * ref_vals) / sum_w)
        var_x = float(np.sum(weights * (src_vals - mean_x) ** 2))
        if var_x < 1e-3:
            gain = 1.0
            offset = mean_y - mean_x
        else:
            cov_xy = float(np.sum(weights * (src_vals - mean_x) * (ref_vals - mean_y)))
            gain = float(np.clip(cov_xy / var_x, lo_gain, hi_gain))
            offset = mean_y - gain * mean_x
    return gain, offset


def _fit_paired_tone_transform(
    cur_vecs: np.ndarray,
    ref_vecs: np.ndarray,
    cfg: NormalizeConfig,
) -> _ToneTransform:
    l_gain = 1.0
    l_offset = 0.0
    if cfg.strength_l > 0.0:
        raw_g, raw_b = robust_affine_1d(
            cur_vecs[:, 0], ref_vecs[:, 0], max_gain_dev=cfg.max_gain_dev
        )
        l_gain = 1.0 + (raw_g - 1.0) * cfg.strength_l
        l_offset = raw_b * cfg.strength_l

    a_shift = 0.0
    b_shift = 0.0
    if cfg.strength_ab > 0.0:
        a_shift = float(np.median(ref_vecs[:, 1] - cur_vecs[:, 1])) * cfg.strength_ab
        b_shift = float(np.median(ref_vecs[:, 2] - cur_vecs[:, 2])) * cfg.strength_ab

    sat_scale = 1.0
    if cfg.strength_sat > 0.0:
        ref_c = np.hypot(ref_vecs[:, 1], ref_vecs[:, 2])
        cur_c = np.hypot(cur_vecs[:, 1] + a_shift, cur_vecs[:, 2] + b_shift)
        chroma_mask = (ref_c >= 6.0) & (cur_c >= 6.0)
        if int(np.sum(chroma_mask)) >= 3:
            ratio = float(
                np.clip(np.median(ref_c[chroma_mask] / cur_c[chroma_mask]), 0.85, 1.25)
            )
            sat_scale = 1.0 + (ratio - 1.0) * cfg.strength_sat

    return _ToneTransform(
        l_gain=l_gain,
        l_offset=l_offset,
        a_shift=a_shift,
        b_shift=b_shift,
        sat_scale=sat_scale,
    )


def _fit_global_tone_transform(
    frame_lab_meas: np.ndarray,
    frame_alpha: np.ndarray,
    ref_ctx: _ReferenceContext,
    *,
    cfg: NormalizeConfig,
) -> _ToneTransform:
    ref_mask = ref_ctx.ref_alpha >= cfg.alpha_threshold
    cur_mask = frame_alpha >= cfg.alpha_threshold
    if not np.any(cur_mask) or not np.any(ref_mask):
        raise ValueError(
            "Frame or reference has no opaque pixels above "
            f"alpha_threshold={cfg.alpha_threshold}."
        )
    quantiles = np.linspace(15.0, 85.0, 15)
    ref_q = np.column_stack(
        [
            np.percentile(ref_ctx.ref_lab_meas[:, :, ch][ref_mask], quantiles)
            for ch in range(3)
        ]
    )
    cur_q = np.column_stack(
        [
            np.percentile(frame_lab_meas[:, :, ch][cur_mask], quantiles)
            for ch in range(3)
        ]
    )
    return _fit_paired_tone_transform(cur_q, ref_q, cfg)


def _measure_tone_transform(
    frame_lab_meas: np.ndarray,
    frame_alpha: np.ndarray,
    ref_ctx: _ReferenceContext,
    *,
    cfg: NormalizeConfig,
    label: str,
) -> tuple[_ToneTransform, list[int], str]:
    if cfg.meter_mode == "global":
        return (
            _fit_global_tone_transform(frame_lab_meas, frame_alpha, ref_ctx, cfg=cfg),
            [],
            "global",
        )

    curr_cell_medians = get_cell_medians(
        frame_lab_meas,
        frame_alpha,
        ref_ctx.grid_cells,
        alpha_threshold=cfg.alpha_threshold,
        min_cell_opacity=cfg.min_cell_opacity,
    )
    matched_cells = [
        c_idx
        for c_idx, ref_vec in ref_ctx.ref_cell_medians.items()
        if c_idx in curr_cell_medians
        and float(np.linalg.norm(curr_cell_medians[c_idx] - ref_vec)) <= cfg.max_delta_e
    ]

    if len(matched_cells) < cfg.min_matching_cells:
        if cfg.on_low_match == "error":
            raise ValueError(
                f"[{label}] Only {len(matched_cells)} grid cells matched reference "
                f"(minimum required: {cfg.min_matching_cells}, "
                f"max_delta_e={cfg.max_delta_e}). Tune --max-delta-e / "
                "--min-matching-cells or pass --on-low-match global."
            )
        return (
            _fit_global_tone_transform(frame_lab_meas, frame_alpha, ref_ctx, cfg=cfg),
            matched_cells,
            f"global-override (matched {len(matched_cells)} cells)",
        )

    ref_vecs = np.array(
        [ref_ctx.ref_cell_medians[c_idx] for c_idx in matched_cells], dtype=np.float64
    )
    cur_vecs = np.array(
        [curr_cell_medians[c_idx] for c_idx in matched_cells], dtype=np.float64
    )
    return (
        _fit_paired_tone_transform(cur_vecs, ref_vecs, cfg),
        matched_cells,
        f"{len(matched_cells)} cells",
    )


def normalize_frame_against_ref(
    frame_lab: np.ndarray,
    frame_alpha: np.ndarray,
    ref_ctx: _ReferenceContext,
    *,
    cfg: NormalizeConfig,
    label: str,
) -> tuple[np.ndarray, np.ndarray | None, str]:
    """Normalize one frame in CIELAB space against a pre-measured reference frame.

    Args:
        frame_lab: Target frame in CIELAB space.
        frame_alpha: Target frame uint8 alpha channel.
        ref_ctx: Pre-measured reference frame context and grid cells.
        cfg: Normalization configuration.
        label: Human-readable frame label for error reporting.

    Returns:
        Tuple of ``(normalized_lab, optional_debug_overlay, mode_note)``.

    Raises:
        ValueError: If no opaque pixels exist or grid cell matching fails.
    """
    out_lab = frame_lab.copy()
    apply_mask = frame_alpha > 0
    if not np.any(apply_mask):
        raise ValueError(f"[{label}] Frame has no visible pixels (alpha > 0).")

    frame_lab_meas = smooth_for_measurement(out_lab, cfg.blur_sigma)
    xform, matched_cells, mode_note = _measure_tone_transform(
        frame_lab_meas,
        frame_alpha,
        ref_ctx,
        cfg=cfg,
        label=label,
    )

    if cfg.strength_l > 0.0:
        mapped_l = xform.l_gain * out_lab[:, :, 0][apply_mask] + xform.l_offset
        out_lab[:, :, 0][apply_mask] = soft_rolloff_highlights(
            mapped_l, knee=95.0, ceiling=100.0
        )

    if cfg.strength_ab > 0.0:
        out_lab[:, :, 1][apply_mask] += xform.a_shift
        out_lab[:, :, 2][apply_mask] += xform.b_shift

    if cfg.strength_sat > 0.0 and xform.sat_scale != 1.0:
        out_lab[:, :, 1][apply_mask] *= xform.sat_scale
        out_lab[:, :, 2][apply_mask] *= xform.sat_scale

    out_lab[:, :, 0] = np.clip(out_lab[:, :, 0], 0.0, 100.0)
    out_lab[:, :, 1] = np.clip(out_lab[:, :, 1], -128.0, 127.0)
    out_lab[:, :, 2] = np.clip(out_lab[:, :, 2], -128.0, 127.0)

    dbg_overlay = None
    if cfg.save_debug_grid:
        dbg_overlay = util.img_as_ubyte(np.clip(color.lab2rgb(out_lab), 0, 1))
        for c_idx in matched_cells:
            cy, cx = ref_ctx.grid_cells[c_idx]
            dbg_overlay[cy, cx, 1] = np.minimum(
                255, dbg_overlay[cy, cx, 1].astype(int) + 90
            )
    return out_lab, dbg_overlay, mode_note


def save_lab_png(
    path: Path, lab: np.ndarray, alpha: np.ndarray, *, has_alpha: bool
) -> None:
    """Convert CIELAB + alpha back to PNG and save without mutating dimensions.

    Args:
        path: Destination PNG path.
        lab: CIELAB image array.
        alpha: 8-bit alpha channel array.
        has_alpha: When True, preserve the alpha channel in the output PNG.
    """
    rgb_out = util.img_as_ubyte(np.clip(color.lab2rgb(lab), 0, 1))
    out_img = np.dstack((rgb_out, alpha)) if has_alpha else rgb_out
    path.parent.mkdir(parents=True, exist_ok=True)
    io.imsave(path, out_img)


def _scan_action_frames(
    input_dir: Path,
) -> tuple[dict[str, list[Path]], tuple[int, int]]:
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
            raise ValueError(
                f"Action directory '{adir.name}' contains no PNG frames: {adir}"
            )
        for path in pngs:
            with Image.open(path) as im:
                size = im.size
            if expected_size is None:
                expected_size = size
            elif size != expected_size:
                mismatches.append(
                    f"  {path}: {size[0]}x{size[1]} "
                    f"(expected {expected_size[0]}x{expected_size[1]})"
                )
        action_frames[adir.name] = pngs

    if mismatches:
        raise ValueError(
            "Frame dimension mismatch across action directories "
            "(refusing to resize):\n" + "\n".join(mismatches)
        )
    if expected_size is None:
        raise ValueError(f"No PNG frames discovered in {input_dir}")
    return action_frames, expected_size


def _load_tree_reference(
    input_dir: Path,
    action_frames: dict[str, list[Path]],
    *,
    frame_size: tuple[int, int],
    ref_spec: tuple[str, int, Path | None],
) -> tuple[np.ndarray, np.ndarray, str]:
    ref_action, ref_frame_idx, ref_sheet_path = ref_spec
    frame_w, frame_h = frame_size
    if ref_sheet_path is not None:
        ref_lab, ref_alpha, _ = load_image_lab(ref_sheet_path)
        if ref_lab.shape[1] != frame_w or ref_lab.shape[0] != frame_h:
            raise ValueError(
                f"Reference image {ref_sheet_path} size "
                f"{ref_lab.shape[1]}x{ref_lab.shape[0]} does not match "
                f"frame size {frame_w}x{frame_h}."
            )
        return ref_lab, ref_alpha, ref_sheet_path.name

    if ref_action not in action_frames:
        raise ValueError(
            f"Reference action '{ref_action}' not found in {input_dir}. "
            f"Available: {', '.join(sorted(action_frames))}"
        )
    ref_list = action_frames[ref_action]
    if not (0 <= ref_frame_idx < len(ref_list)):
        raise IndexError(
            f"Reference frame index {ref_frame_idx} out of range for "
            f"'{ref_action}' (0..{len(ref_list) - 1})."
        )
    ref_path = ref_list[ref_frame_idx]
    ref_lab, ref_alpha, _ = load_image_lab(ref_path)
    return ref_lab, ref_alpha, f"{ref_action}/{ref_path.name}"


def normalize_frame_tree(
    input_dir: Path,
    output_dir: Path,
    *,
    ref_spec: tuple[str, int, Path | None],
    cfg: NormalizeConfig,
) -> None:
    """Normalize a per-action directory tree into ``000..NNN.png`` frames.

    Args:
        input_dir: Input directory containing action subdirectories.
        output_dir: Destination root directory for normalized frames.
        ref_spec: Tuple of ``(ref_action, ref_frame_idx, ref_sheet_path)``.
        cfg: Normalization configuration.
    """
    ref_action, ref_frame_idx, ref_sheet_path = ref_spec
    action_frames, (frame_w, frame_h) = _scan_action_frames(input_dir)
    grid_cells = build_grid(
        frame_h, frame_w, grid_rows=cfg.grid_rows, grid_cols=cfg.grid_cols
    )
    ref_lab, ref_alpha, ref_label = _load_tree_reference(
        input_dir, action_frames, frame_size=(frame_w, frame_h), ref_spec=ref_spec
    )
    ref_lab_meas = smooth_for_measurement(ref_lab, cfg.blur_sigma)
    ref_cell_medians = get_cell_medians(
        ref_lab_meas,
        ref_alpha,
        grid_cells,
        alpha_threshold=cfg.alpha_threshold,
        min_cell_opacity=cfg.min_cell_opacity,
    )
    if not ref_cell_medians and cfg.meter_mode == "grid":
        raise ValueError(f"No solid grid cells found in reference frame {ref_label}.")

    ref_ctx = _ReferenceContext(
        ref_lab_meas=ref_lab_meas,
        ref_alpha=ref_alpha,
        ref_cell_medians=ref_cell_medians,
        grid_cells=grid_cells,
    )
    print(f"Master reference: {ref_label} ({frame_w}x{frame_h})")
    for action_name, pngs in action_frames.items():
        for idx, frame_path in enumerate(pngs):
            out_path = output_dir / action_name / f"{idx:03d}.png"
            is_ref = (
                ref_sheet_path is None
                and action_name == ref_action
                and idx == ref_frame_idx
            )
            frame_lab, frame_alpha, has_alpha = load_image_lab(frame_path)
            if is_ref:
                save_lab_png(out_path, frame_lab, frame_alpha, has_alpha=has_alpha)
                print(
                    f"  [{action_name}/{frame_path.name} -> {out_path.name}] "
                    "reference frame (copied)"
                )
                continue
            norm_lab, dbg_overlay, note = normalize_frame_against_ref(
                frame_lab,
                frame_alpha,
                ref_ctx,
                cfg=cfg,
                label=f"{action_name}/{frame_path.name}",
            )
            save_lab_png(out_path, norm_lab, frame_alpha, has_alpha=has_alpha)
            if dbg_overlay is not None:
                dbg_out = (
                    np.dstack((dbg_overlay, frame_alpha)) if has_alpha else dbg_overlay
                )
                io.imsave(
                    out_path.with_name(f"{out_path.stem}_debug_grid.png"), dbg_out
                )
            print(
                f"  [{action_name}/{frame_path.name} -> {out_path.name}] sampled {note}"
            )


def _resolve_sheet_reference(
    input_path: Path,
    sheet_data: tuple[np.ndarray, np.ndarray, list[tuple[slice, slice]]],
    *,
    frame_size: tuple[int, int | None],
    ref_spec: tuple[Path | None, int],
) -> tuple[np.ndarray, np.ndarray, bool]:
    lab, alpha, frames = sheet_data
    frame_w, frame_h = frame_size
    ref_sheet_path, ref_frame_idx = ref_spec
    if ref_sheet_path is not None and ref_sheet_path.resolve() != input_path.resolve():
        ref_lab_full, ref_alpha_full, _ = load_image_lab(ref_sheet_path)
        rh, rw = ref_lab_full.shape[:2]
        ry, rx = slice_frames(rh, rw, frame_w=frame_w, frame_h=frame_h or rh)[
            ref_frame_idx
        ]
        return ref_lab_full[ry, rx], ref_alpha_full[ry, rx], False
    ry, rx = frames[ref_frame_idx]
    return lab[ry, rx].copy(), alpha[ry, rx], True


def normalize_sheet(
    input_path: Path,
    output_path: Path,
    *,
    frame_size: tuple[int, int | None],
    ref_spec: tuple[Path | None, int],
    cfg: NormalizeConfig,
) -> None:
    """Normalize a horizontal/grid sprite sheet against a reference frame.

    Args:
        input_path: Source sprite-sheet PNG path.
        output_path: Destination sprite-sheet PNG path.
        frame_size: Tuple of ``(frame_w, optional_frame_h)``.
        ref_spec: Tuple of ``(optional_ref_sheet_path, ref_frame_idx)``.
        cfg: Normalization configuration.
    """
    frame_w, frame_h = frame_size
    _, ref_frame_idx = ref_spec
    lab, alpha, has_alpha = load_image_lab(input_path)
    h, w = lab.shape[:2]
    actual_frame_h = frame_h or h
    frames = slice_frames(h, w, frame_w=frame_w, frame_h=actual_frame_h)
    grid_cells = build_grid(
        actual_frame_h, frame_w, grid_rows=cfg.grid_rows, grid_cols=cfg.grid_cols
    )

    ref_lab, ref_alpha, is_self_ref = _resolve_sheet_reference(
        input_path,
        (lab, alpha, frames),
        frame_size=frame_size,
        ref_spec=ref_spec,
    )
    ref_lab_meas = smooth_for_measurement(ref_lab, cfg.blur_sigma)
    ref_cell_medians = get_cell_medians(
        ref_lab_meas,
        ref_alpha,
        grid_cells,
        alpha_threshold=cfg.alpha_threshold,
        min_cell_opacity=cfg.min_cell_opacity,
    )
    if not ref_cell_medians and cfg.meter_mode == "grid":
        raise ValueError(
            f"No solid grid cells found in reference frame {ref_frame_idx}."
        )

    ref_ctx = _ReferenceContext(
        ref_lab_meas=ref_lab_meas,
        ref_alpha=ref_alpha,
        ref_cell_medians=ref_cell_medians,
        grid_cells=grid_cells,
    )
    debug_img = (
        util.img_as_ubyte(np.clip(color.lab2rgb(lab), 0, 1))
        if cfg.save_debug_grid
        else None
    )
    for idx, (fy, fx) in enumerate(frames):
        if is_self_ref and idx == ref_frame_idx:
            continue
        norm_lab, dbg_overlay, note = normalize_frame_against_ref(
            lab[fy, fx],
            alpha[fy, fx],
            ref_ctx,
            cfg=cfg,
            label=f"{input_path.name}#frame{idx:02d}",
        )
        lab[fy, fx] = norm_lab
        if debug_img is not None and dbg_overlay is not None:
            debug_img[fy, fx] = dbg_overlay
        print(f"  [{input_path.name}] Frame {idx:02d}: sampled {note}")

    save_lab_png(output_path, lab, alpha, has_alpha=has_alpha)
    if debug_img is not None:
        dbg_out = np.dstack((debug_img, alpha)) if has_alpha else debug_img
        dbg_name = f"{output_path.stem}_debug_grid{output_path.suffix}"
        io.imsave(output_path.with_name(dbg_name), dbg_out)


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Normalize brightness, hue, and saturation across per-action sprite "
            "frame directories or sprite sheets."
        )
    )
    parser.add_argument(
        "input",
        type=Path,
        help="Input PNG sheet, directory of sheets, or action subdirectories.",
    )
    parser.add_argument("output", type=Path, help="Output PNG file or directory.")
    parser.add_argument("--frame-width", "-w", type=int, default=None)
    parser.add_argument("--frame-height", "-H", type=int, default=None)
    parser.add_argument("--ref-sheet", type=Path, default=None)
    parser.add_argument("--ref-action", type=str, default="idle")
    parser.add_argument("--ref-frame", type=int, default=0)
    parser.add_argument("--grid", type=int, default=24)
    parser.add_argument("--max-delta-e", type=float, default=14.0)
    parser.add_argument("--min-matching-cells", type=int, default=4)
    parser.add_argument("--strength-l", type=float, default=0.95)
    parser.add_argument("--strength-ab", type=float, default=0.95)
    parser.add_argument("--strength-sat", type=float, default=0.50)
    parser.add_argument("--max-gain-dev", type=float, default=0.15)
    parser.add_argument("--blur-sigma", type=float, default=2.0)
    parser.add_argument("--meter-mode", choices=("grid", "global"), default="grid")
    parser.add_argument("--on-low-match", choices=("error", "global"), default="error")
    parser.add_argument("--debug-grid", action="store_true")
    return parser


def _fail(msg: str) -> int:
    print(f"FAIL: {msg}", file=sys.stderr)
    return 1


def _dispatch_sheet_dir(args: argparse.Namespace, cfg: NormalizeConfig) -> int:
    if args.frame_width is None:
        return _fail(
            "--frame-width is required when normalizing a directory of sheets."
        )
    pngs = sorted(
        p for p in args.input.glob("*.png") if not p.stem.endswith("_debug_grid")
    )
    if not pngs:
        return _fail(f"No PNG files or action subdirectories found in {args.input}")
    ref_sheet = args.ref_sheet or pngs[0]
    print(f"Master reference: {ref_sheet.name} (frame {args.ref_frame})")
    for sheet_path in pngs:
        normalize_sheet(
            sheet_path,
            args.output / sheet_path.name,
            frame_size=(args.frame_width, args.frame_height),
            ref_spec=(ref_sheet, args.ref_frame),
            cfg=cfg,
        )
    return 0


def _dispatch_input(args: argparse.Namespace, cfg: NormalizeConfig) -> int:
    if args.input.is_file():
        if args.frame_width is None:
            return _fail(
                "--frame-width is required when normalizing a sprite-sheet file."
            )
        normalize_sheet(
            args.input,
            args.output,
            frame_size=(args.frame_width, args.frame_height),
            ref_spec=(args.ref_sheet, args.ref_frame),
            cfg=cfg,
        )
        return 0
    if not args.input.is_dir():
        return _fail(f"Input path does not exist: {args.input}")
    subdirs = [
        p for p in args.input.iterdir() if p.is_dir() and not p.name.startswith("_")
    ]
    if subdirs:
        normalize_frame_tree(
            args.input,
            args.output,
            ref_spec=(args.ref_action, args.ref_frame, args.ref_sheet),
            cfg=cfg,
        )
        return 0
    return _dispatch_sheet_dir(args, cfg)


def main() -> int:
    """Normalize sprite sheets or per-action frame trees from CLI arguments.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args()
    cfg = NormalizeConfig(
        grid_rows=args.grid,
        grid_cols=args.grid,
        max_delta_e=args.max_delta_e,
        min_matching_cells=args.min_matching_cells,
        strength_l=args.strength_l,
        strength_ab=args.strength_ab,
        strength_sat=args.strength_sat,
        max_gain_dev=args.max_gain_dev,
        blur_sigma=args.blur_sigma,
        meter_mode=args.meter_mode,
        on_low_match=args.on_low_match,
        save_debug_grid=args.debug_grid,
    )

    try:
        return _dispatch_input(args, cfg)
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
