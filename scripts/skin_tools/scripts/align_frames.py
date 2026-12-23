#!/usr/bin/env python3
"""Auto-align edited or matted skin frames to hand-tuned export references.

Uses a two-stage mathematical registration pipeline per frame:
  1. **Coarse silhouette alignment:** Scales and translates the moving frame onto
     the reference canvas using foreground centroids and bounding-box extents.
  2. **Sub-pixel ECC registration (``cv2.findTransformECC``):** Refines shrink,
     grow, rotation, skew, and translation on Gaussian-smoothed feature maps
     (melting away Bayer dithering in reference exports while locking bold ink
     outlines, face, torso, and silhouette edges).

Applies a halo-free premultiplied-alpha warp onto the exact reference canvas
dimensions and writes magenta/cyan onion-skin QA overlays, strips, and GIFs.
"""

__all__ = [
    "MODES",
    "AlignConfig",
    "AlignMetrics",
    "WarpLimits",
    "align_single_frame",
    "build_onion_skin",
    "compute_coarse_affine",
    "decompose_affine",
    "main",
    "parse_args",
    "refine_ecc_affine",
    "warp_rgba_premultiplied",
]

import argparse
import math
from dataclasses import dataclass
from pathlib import Path

import cv2
import numpy as np
from agnes_bw_matte import PreviewSpec, build_strip_and_gif
from agnes_frame_edit import natural_frame_key
from PIL import Image

MODES = ("affine", "euclidean", "translation")
_MODE_TO_CV2 = {
    "affine": cv2.MOTION_AFFINE,
    "euclidean": cv2.MOTION_EUCLIDEAN,
    "translation": cv2.MOTION_TRANSLATION,
}


@dataclass(frozen=True, slots=True)
class WarpLimits:
    """Safety guardrails preventing runaway ECC warps on heavily edited frames."""

    max_scale_drift: float = 0.15
    max_rot_deg: float = 6.0
    max_shear: float = 0.08
    max_shift_px: float = 80.0


@dataclass(frozen=True, slots=True)
class AlignConfig:
    """Configuration bundle for frame auto-alignment and onion-skin QA."""

    mode: str = "affine"
    blur_sigma: float = 2.0
    ecc_iters: int = 120
    ecc_eps: float = 1e-4
    white_bg_thresh: int = 248
    limits: WarpLimits = WarpLimits()
    fps: int = 6
    cell_w: int = 180
    cell_h: int = 320
    skip_onion_skin: bool = False


@dataclass(frozen=True, slots=True)
class AlignMetrics:
    """Quantitative before/after registration metrics for one aligned frame."""

    state: str
    frame_name: str
    dx: float
    dy: float
    sx: float
    sy: float
    rot_deg: float
    shear: float
    iou_before: float
    iou_after: float
    ncc_before: float
    ncc_after: float
    used_ecc: bool


def _extract_fg_mask(rgba: np.ndarray, *, white_bg_thresh: int = 248) -> np.ndarray:
    """Return boolean foreground mask for RGBA or white-background RGB sprites."""
    alpha = rgba[:, :, 3]
    if int(alpha.min()) < 250:
        return alpha >= 128
    rgb = rgba[:, :, :3]
    is_white = (
        (rgb[:, :, 0] >= white_bg_thresh)
        & (rgb[:, :, 1] >= white_bg_thresh)
        & (rgb[:, :, 2] >= white_bg_thresh)
    )
    return ~is_white


def _build_feature_map(
    rgba: np.ndarray,
    *,
    blur_sigma: float,
    white_bg_thresh: int,
) -> np.ndarray:
    """Build a dither-proof float32 feature map combining tone and silhouette."""
    fg = _extract_fg_mask(rgba, white_bg_thresh=white_bg_thresh)
    rgb = rgba[:, :, :3].astype(np.float32) / 255.0
    luma = 0.299 * rgb[:, :, 0] + 0.587 * rgb[:, :, 1] + 0.114 * rgb[:, :, 2]
    # Composite luminance onto neutral 1.0 white backdrop so transparent RGB noise
    # cannot bias correlation, then blend with strong foreground silhouette weight.
    alpha_f = (
        rgba[:, :, 3].astype(np.float32) / 255.0
        if int(rgba[:, :, 3].min()) < 250
        else fg.astype(np.float32)
    )
    comp = luma * alpha_f + (1.0 - alpha_f)
    feat = 0.65 * (1.0 - comp) + 0.35 * alpha_f
    if blur_sigma > 0.0:
        feat = cv2.GaussianBlur(feat, (0, 0), sigmaX=blur_sigma, sigmaY=blur_sigma)
    return np.ascontiguousarray(feat, dtype=np.float32)


def _compute_iou(mask_a: np.ndarray, mask_b: np.ndarray) -> float:
    inter = int(np.logical_and(mask_a, mask_b).sum())
    union = int(np.logical_or(mask_a, mask_b).sum())
    return (inter / union) if union > 0 else 1.0


def _compute_ncc(img_a: np.ndarray, img_b: np.ndarray) -> float:
    a = img_a.ravel() - float(img_a.mean())
    b = img_b.ravel() - float(img_b.mean())
    denom = float(np.linalg.norm(a) * np.linalg.norm(b))
    return float(np.dot(a, b) / denom) if denom > 1e-8 else 0.0


def decompose_affine(
    warp_2x3: np.ndarray,
) -> tuple[float, float, float, float, float, float]:
    """Decompose a 2x3 affine matrix into ``(sx, sy, rot_deg, shear, tx, ty)``.

    Args:
        warp_2x3: 2x3 float32/float64 affine matrix mapping reference -> moving
            or moving -> reference coordinates.

    Returns:
        Tuple of ``(sx, sy, rot_deg, shear, tx, ty)``.
    """
    a, b, tx = float(warp_2x3[0, 0]), float(warp_2x3[0, 1]), float(warp_2x3[0, 2])
    c, d, ty = float(warp_2x3[1, 0]), float(warp_2x3[1, 1]), float(warp_2x3[1, 2])
    sx = math.hypot(a, c)
    rot_rad = math.atan2(c, a)
    det = a * d - b * c
    sy = (det / sx) if sx > 1e-8 else 0.0
    shear = (a * b + c * d) / (sx * sx) if sx > 1e-8 else 0.0
    return sx, sy, math.degrees(rot_rad), shear, tx, ty


def compute_coarse_affine(
    moving_mask: np.ndarray,
    ref_mask: np.ndarray,
    *,
    uniform_scale: bool = True,
) -> np.ndarray:
    """Compute a coarse 2x3 warp mapping ``ref`` coordinates into ``moving`` space.

    Uses ``cv2.WARP_INVERSE_MAP`` convention (same as ``cv2.findTransformECC``):
    given a destination pixel ``(x_ref, y_ref)`` on the reference canvas,
    ``warp @ [x_ref, y_ref, 1]`` yields the source pixel ``(x_mov, y_mov)``.

    Args:
        moving_mask: Boolean foreground mask of the moving frame.
        ref_mask: Boolean foreground mask of the reference export frame.
        uniform_scale: If ``True``, lock ``sx == sy`` for coarse initialization.

    Returns:
        2x3 ``float32`` inverse-mapping affine matrix.
    """
    mov_h, mov_w = moving_mask.shape
    ref_h, ref_w = ref_mask.shape
    m_ys, m_xs = np.where(moving_mask)
    r_ys, r_xs = np.where(ref_mask)

    if len(m_xs) == 0 or len(r_xs) == 0:
        sx = mov_w / float(ref_w)
        sy = mov_h / float(ref_h)
        return np.array([[sx, 0.0, 0.0], [0.0, sy, 0.0]], dtype=np.float32)

    m_w = max(float(m_xs.max() - m_xs.min()), 1.0)
    m_h = max(float(m_ys.max() - m_ys.min()), 1.0)
    r_w = max(float(r_xs.max() - r_xs.min()), 1.0)
    r_h = max(float(r_ys.max() - r_ys.min()), 1.0)

    sx = m_w / r_w
    sy = m_h / r_h
    if uniform_scale:
        scale = 0.5 * (sx + sy)
        sx = scale
        sy = scale

    m_cx, m_cy = float(m_xs.mean()), float(m_ys.mean())
    r_cx, r_cy = float(r_xs.mean()), float(r_ys.mean())
    tx = m_cx - sx * r_cx
    ty = m_cy - sy * r_cy
    return np.array([[sx, 0.0, tx], [0.0, sy, ty]], dtype=np.float32)


def _within_limits(
    refined_2x3: np.ndarray,
    coarse_2x3: np.ndarray,
    limits: WarpLimits,
) -> bool:
    """Return ``True`` if the ECC delta relative to coarse warp stays inside bounds."""
    c_sx, c_sy, _, _, c_tx, c_ty = decompose_affine(coarse_2x3)
    r_sx, r_sy, r_rot, r_shear, r_tx, r_ty = decompose_affine(refined_2x3)
    if c_sx <= 1e-6 or c_sy <= 1e-6:
        return False
    scale_drift_x = abs(r_sx / c_sx - 1.0)
    scale_drift_y = abs(r_sy / c_sy - 1.0)
    shift_drift = math.hypot(r_tx - c_tx, r_ty - c_ty)
    return (
        scale_drift_x <= limits.max_scale_drift
        and scale_drift_y <= limits.max_scale_drift
        and abs(r_rot) <= limits.max_rot_deg
        and abs(r_shear) <= limits.max_shear
        and shift_drift <= limits.max_shift_px
    )


def refine_ecc_affine(
    moving_feat: np.ndarray,
    ref_feat: np.ndarray,
    init_warp: np.ndarray,
    *,
    config: AlignConfig,
) -> tuple[np.ndarray, bool]:
    """Refine a coarse inverse-mapping warp using OpenCV ``findTransformECC``.

    Args:
        moving_feat: Float32 feature map of the moving frame.
        ref_feat: Float32 feature map of the reference export frame.
        init_warp: Initial 2x3 float32 inverse-mapping matrix.
        config: Alignment configuration including mode, iterations, and guardrails.

    Returns:
        Tuple of ``(best_warp_2x3, used_ecc)``.
    """
    motion = _MODE_TO_CV2[config.mode]
    criteria = (
        cv2.TERM_CRITERIA_EPS | cv2.TERM_CRITERIA_COUNT,
        config.ecc_iters,
        config.ecc_eps,
    )

    # Pre-warp moving_feat with the coarse matrix onto ref canvas so ECC solves a
    # small near-identity delta in ref pixel space (fast and numerically stable).
    ref_h, ref_w = ref_feat.shape
    coarse_feat = cv2.warpAffine(
        moving_feat,
        init_warp,
        (ref_w, ref_h),
        flags=cv2.INTER_LINEAR | cv2.WARP_INVERSE_MAP,
        borderMode=cv2.BORDER_CONSTANT,
        borderValue=0.0,
    )
    delta = np.eye(2, 3, dtype=np.float32)
    try:
        cv2.findTransformECC(
            ref_feat,
            coarse_feat,
            delta,
            motion,
            criteria,
            inputMask=None,
        )
    except cv2.error:
        return init_warp.copy(), False

    # Compose total inverse warp: p_mov = init_warp @ (delta @ p_ref).
    init_3x3 = np.vstack([init_warp.astype(np.float64), [0.0, 0.0, 1.0]])
    delta_3x3 = np.vstack([delta.astype(np.float64), [0.0, 0.0, 1.0]])
    composed = (init_3x3 @ delta_3x3)[:2, :].astype(np.float32)

    if not _within_limits(composed, init_warp, config.limits):
        return init_warp.copy(), False

    refined_feat = cv2.warpAffine(
        moving_feat,
        composed,
        (ref_w, ref_h),
        flags=cv2.INTER_LINEAR | cv2.WARP_INVERSE_MAP,
        borderMode=cv2.BORDER_CONSTANT,
        borderValue=0.0,
    )
    if _compute_ncc(ref_feat, refined_feat) < _compute_ncc(ref_feat, coarse_feat):
        return init_warp.copy(), False
    return composed, True


def warp_rgba_premultiplied(
    src_rgba: np.ndarray,
    warp_2x3: np.ndarray,
    target_size: tuple[int, int],
    *,
    opaque_white_bg: bool = False,
) -> np.ndarray:
    """Warp an RGBA image without edge halos via premultiplied-alpha bicubic warp.

    Args:
        src_rgba: Source ``(H, W, 4)`` uint8 RGBA array.
        warp_2x3: 2x3 inverse-mapping affine matrix (``ref -> src``).
        target_size: Output ``(width, height)`` tuple matching the reference frame.
        opaque_white_bg: When ``True`` (e.g. white-only proofs), fill border pixels
            with solid ``#FFFFFF`` and return opaque RGBA.

    Returns:
        Warped ``(target_h, target_w, 4)`` uint8 RGBA array.
    """
    target_w, target_h = target_size
    if opaque_white_bg:
        warped_rgb = cv2.warpAffine(
            src_rgba[:, :, :3],
            warp_2x3,
            (target_w, target_h),
            flags=cv2.INTER_CUBIC | cv2.WARP_INVERSE_MAP,
            borderMode=cv2.BORDER_CONSTANT,
            borderValue=(255, 255, 255),
        )
        out = np.empty((target_h, target_w, 4), dtype=np.uint8)
        out[:, :, :3] = warped_rgb
        out[:, :, 3] = 255
        return out

    arr = src_rgba.astype(np.float32)
    alpha = arr[:, :, 3:4] / 255.0
    premult = np.empty_like(arr)
    premult[:, :, :3] = arr[:, :, :3] * alpha
    premult[:, :, 3:4] = arr[:, :, 3:4]

    warped = cv2.warpAffine(
        premult,
        warp_2x3,
        (target_w, target_h),
        flags=cv2.INTER_CUBIC | cv2.WARP_INVERSE_MAP,
        borderMode=cv2.BORDER_CONSTANT,
        borderValue=(0.0, 0.0, 0.0, 0.0),
    )
    warped_a = np.clip(warped[:, :, 3:4], 0.0, 255.0)
    out_rgb = np.zeros((target_h, target_w, 3), dtype=np.float32)
    nz = warped_a[:, :, 0] > 0.5
    out_rgb[nz] = np.clip(warped[nz, :3] * (255.0 / warped_a[nz]), 0.0, 255.0)

    final = np.empty((target_h, target_w, 4), dtype=np.uint8)
    final[:, :, :3] = np.rint(out_rgb).astype(np.uint8)
    final[:, :, 3] = np.rint(warped_a[:, :, 0]).astype(np.uint8)
    final[final[:, :, 3] == 0, :3] = 0
    return final


def build_onion_skin(
    ref_rgba: np.ndarray,
    aligned_rgba: np.ndarray,
    *,
    white_bg_thresh: int = 248,
) -> np.ndarray:
    """Render a magenta/cyan onion-skin overlay comparing ``ref`` vs ``aligned``.

    Reference pixels are tinted magenta and aligned pixels are tinted cyan over
    a dark charcoal slate background; exact alignment cancels into neutral gray/white
    while any sub-pixel drift pops out as a magenta or cyan fringe.

    Args:
        ref_rgba: Reference export ``(H, W, 4)`` uint8 RGBA array.
        aligned_rgba: Aligned moving ``(H, W, 4)`` uint8 RGBA array.
        white_bg_thresh: Threshold used when ``aligned_rgba`` has no alpha channel.

    Returns:
        ``(H, W, 3)`` uint8 RGB onion-skin diagnostic image.
    """
    ref_fg = _extract_fg_mask(ref_rgba, white_bg_thresh=white_bg_thresh).astype(
        np.float32
    )
    ali_fg = _extract_fg_mask(aligned_rgba, white_bg_thresh=white_bg_thresh).astype(
        np.float32
    )
    ref_luma = (
        0.299 * ref_rgba[:, :, 0]
        + 0.587 * ref_rgba[:, :, 1]
        + 0.114 * ref_rgba[:, :, 2]
    ).astype(np.float32) / 255.0
    ali_luma = (
        0.299 * aligned_rgba[:, :, 0]
        + 0.587 * aligned_rgba[:, :, 1]
        + 0.114 * aligned_rgba[:, :, 2]
    ).astype(np.float32) / 255.0

    # Emphasize both ink outlines (low luma inside fg) and bright fills.
    r_sig = ref_fg * (0.35 + 0.65 * ref_luma)
    a_sig = ali_fg * (0.35 + 0.65 * ali_luma)

    h, w = ref_fg.shape
    canvas = np.full((h, w, 3), 24.0, dtype=np.float32)
    # Magenta = (R, B) for reference; Cyan = (G, B) for aligned.
    canvas[:, :, 0] += 231.0 * r_sig
    canvas[:, :, 1] += 231.0 * a_sig
    canvas[:, :, 2] += 115.5 * (r_sig + a_sig)
    return np.clip(np.rint(canvas), 0, 255).astype(np.uint8)


def align_single_frame(
    src_path: Path,
    ref_path: Path,
    dst_path: Path,
    *,
    onion_path: Path | None = None,
    config: AlignConfig = AlignConfig(),
) -> AlignMetrics:
    """Align one source frame onto its reference export canvas and save output.

    Args:
        src_path: Input edited/matted PNG path (RGBA or white-background RGB).
        ref_path: Hand-tuned reference export PNG path.
        dst_path: Output aligned PNG path (matches ``ref_path`` dimensions).
        onion_path: Optional path to save a magenta/cyan onion-skin QA PNG.
        config: Alignment parameters and safety limits.

    Returns:
        ``AlignMetrics`` summarizing transform parameters and before/after scores.
    """
    with Image.open(src_path) as s_im, Image.open(ref_path) as r_im:
        src_rgba = np.asarray(s_im.convert("RGBA"), dtype=np.uint8)
        ref_rgba = np.asarray(r_im.convert("RGBA"), dtype=np.uint8)

    ref_h, ref_w = ref_rgba.shape[:2]
    is_white_proof = int(src_rgba[:, :, 3].min()) >= 250

    src_mask = _extract_fg_mask(src_rgba, white_bg_thresh=config.white_bg_thresh)
    ref_mask = _extract_fg_mask(ref_rgba, white_bg_thresh=config.white_bg_thresh)
    src_feat = _build_feature_map(
        src_rgba, blur_sigma=config.blur_sigma, white_bg_thresh=config.white_bg_thresh
    )
    ref_feat = _build_feature_map(
        ref_rgba, blur_sigma=config.blur_sigma, white_bg_thresh=config.white_bg_thresh
    )

    # Baseline: naive canvas resize without alignment.
    naive_scale = np.array(
        [
            [src_rgba.shape[1] / float(ref_w), 0.0, 0.0],
            [0.0, src_rgba.shape[0] / float(ref_h), 0.0],
        ],
        dtype=np.float32,
    )
    naive_feat = cv2.warpAffine(
        src_feat,
        naive_scale,
        (ref_w, ref_h),
        flags=cv2.INTER_LINEAR | cv2.WARP_INVERSE_MAP,
        borderMode=cv2.BORDER_CONSTANT,
        borderValue=0.0,
    )
    naive_mask = (
        cv2.warpAffine(
            src_mask.astype(np.uint8),
            naive_scale,
            (ref_w, ref_h),
            flags=cv2.INTER_NEAREST | cv2.WARP_INVERSE_MAP,
            borderMode=cv2.BORDER_CONSTANT,
            borderValue=0,
        )
        > 0
    )
    iou_before = _compute_iou(ref_mask, naive_mask)
    ncc_before = _compute_ncc(ref_feat, naive_feat)

    coarse_warp = compute_coarse_affine(src_mask, ref_mask, uniform_scale=True)
    best_warp, used_ecc = refine_ecc_affine(
        src_feat, ref_feat, coarse_warp, config=config
    )

    aligned_rgba = warp_rgba_premultiplied(
        src_rgba,
        best_warp,
        (ref_w, ref_h),
        opaque_white_bg=is_white_proof,
    )
    aligned_mask = _extract_fg_mask(
        aligned_rgba, white_bg_thresh=config.white_bg_thresh
    )
    aligned_feat = _build_feature_map(
        aligned_rgba,
        blur_sigma=config.blur_sigma,
        white_bg_thresh=config.white_bg_thresh,
    )
    iou_after = _compute_iou(ref_mask, aligned_mask)
    ncc_after = _compute_ncc(ref_feat, aligned_feat)

    dst_path.parent.mkdir(parents=True, exist_ok=True)
    out_img = (
        Image.fromarray(aligned_rgba[:, :, :3], mode="RGB")
        if is_white_proof
        else Image.fromarray(aligned_rgba, mode="RGBA")
    )
    out_img.save(dst_path, format="PNG", optimize=True)

    if onion_path is not None and not config.skip_onion_skin:
        onion_path.parent.mkdir(parents=True, exist_ok=True)
        onion_rgb = build_onion_skin(
            ref_rgba, aligned_rgba, white_bg_thresh=config.white_bg_thresh
        )
        Image.fromarray(onion_rgb, mode="RGB").save(
            onion_path, format="PNG", optimize=True
        )

    # Express shift/scale relative to naive canvas fit for intuitive logging.
    rel_3x3 = np.linalg.inv(
        np.vstack([naive_scale.astype(np.float64), [0.0, 0.0, 1.0]])
    ) @ np.vstack([best_warp.astype(np.float64), [0.0, 0.0, 1.0]])
    sx, sy, rot_deg, shear, dx, dy = decompose_affine(rel_3x3[:2, :])
    return AlignMetrics(
        state=src_path.parent.name,
        frame_name=src_path.name,
        dx=-dx,
        dy=-dy,
        sx=1.0 / sx if sx > 1e-6 else 1.0,
        sy=1.0 / sy if sy > 1e-6 else 1.0,
        rot_deg=-rot_deg,
        shear=-shear,
        iou_before=iou_before,
        iou_after=iou_after,
        ncc_before=ncc_before,
        ncc_after=ncc_after,
        used_ecc=used_ecc,
    )


def _resolve_states(
    src_dir: Path,
    states_arg: list[str] | None,
    *,
    all_states: bool,
) -> list[str]:
    if all_states:
        found = sorted(p.name for p in src_dir.iterdir() if p.is_dir())
        if not found:
            raise FileNotFoundError(f"FAIL: No state subdirectories in {src_dir}")
        return found
    if not states_arg:
        raise ValueError("FAIL: Specify at least one --state or pass --all-states.")
    resolved: list[str] = []
    for entry in states_arg:
        for item in entry.split(","):
            name = item.strip()
            if name and name not in resolved:
                resolved.append(name)
    return resolved


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for mathematical frame auto-alignment.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    default_work = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description=(
            "Auto-align edited/matted skin frames against hand-tuned reference "
            "exports using silhouette + OpenCV ECC registration and onion-skin QA."
        )
    )
    parser.add_argument("--skin", required=True, help="Skin ID (e.g. cybernetic).")
    parser.add_argument(
        "--src-dir",
        type=Path,
        required=True,
        help="Input frames root to align (RGBA or white-background proof PNGs).",
    )
    parser.add_argument(
        "--ref-dir",
        type=Path,
        help="Hand-tuned reference exports root (default: work/src_skin/<skin>/assets/exports).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        help="Destination root for aligned frames (default: work/ab_tests/<skin>/aligned).",
    )
    parser.add_argument(
        "--state",
        action="append",
        help="State name(s) to align (repeatable or comma-separated).",
    )
    parser.add_argument(
        "--all-states",
        action="store_true",
        help="Align every state subdirectory under --src-dir.",
    )
    parser.add_argument(
        "--mode",
        choices=MODES,
        default="affine",
        help="ECC motion model: affine (shrink/grow/rotate/skew/shift), euclidean, or translation.",
    )
    parser.add_argument("--blur-sigma", type=float, default=2.0)
    parser.add_argument("--max-scale-drift", type=float, default=0.15)
    parser.add_argument("--max-rot-deg", type=float, default=6.0)
    parser.add_argument("--max-shear", type=float, default=0.08)
    parser.add_argument("--work-root", type=Path, default=default_work)
    parser.add_argument("--fps", type=int, default=6)
    parser.add_argument(
        "--keep-ref-names",
        action="store_true",
        help="Save aligned outputs using the reference filenames (e.g. 1.png instead of f1.png).",
    )
    parser.add_argument("--skip-onion-skin", action="store_true")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Run mathematical auto-alignment and onion-skin QA across requested states.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (``0`` on success).
    """
    args = parse_args(argv)
    skin_root = args.work_root / "src_skin" / args.skin
    ab_root = args.work_root / "ab_tests" / args.skin
    ref_dir = args.ref_dir or (skin_root / "assets" / "exports")
    output_dir = args.output_dir or (ab_root / "aligned")
    onion_root = ab_root / "align"

    if not args.src_dir.is_dir():
        raise FileNotFoundError(f"FAIL: Source directory not found: {args.src_dir}")
    if not ref_dir.is_dir():
        raise FileNotFoundError(f"FAIL: Reference directory not found: {ref_dir}")

    states = _resolve_states(args.src_dir, args.state, all_states=args.all_states)
    config = AlignConfig(
        mode=args.mode,
        blur_sigma=args.blur_sigma,
        limits=WarpLimits(
            max_scale_drift=args.max_scale_drift,
            max_rot_deg=args.max_rot_deg,
            max_shear=args.max_shear,
        ),
        fps=args.fps,
        skip_onion_skin=args.skip_onion_skin,
    )

    spec = PreviewSpec(cell_w=config.cell_w, cell_h=config.cell_h, fps=config.fps)
    all_metrics: list[AlignMetrics] = []
    print(f"Aligning {len(states)} state(s) [{config.mode}] -> {output_dir}")

    for state in states:
        src_pngs = sorted((args.src_dir / state).glob("*.png"), key=natural_frame_key)
        ref_pngs = sorted((ref_dir / state).glob("*.png"), key=natural_frame_key)
        if not src_pngs:
            raise FileNotFoundError(f"FAIL: No PNGs in {args.src_dir / state}")
        if len(src_pngs) != len(ref_pngs):
            raise ValueError(
                f"FAIL: Frame count mismatch in {state}: "
                f"{len(src_pngs)} src vs {len(ref_pngs)} ref"
            )

        state_onions: list[Path] = []
        for src_p, ref_p in zip(src_pngs, ref_pngs, strict=True):
            out_name = ref_p.name if args.keep_ref_names else src_p.name
            dst_p = output_dir / state / out_name
            onion_p = onion_root / "frames" / state / out_name
            m = align_single_frame(
                src_p, ref_p, dst_p, onion_path=onion_p, config=config
            )
            all_metrics.append(m)
            state_onions.append(onion_p)
            tag = "ECC" if m.used_ecc else "COARSE"
            print(
                f"  [{tag:6s}] {state}/{out_name:8s} "
                f"d=({m.dx:+5.1f},{m.dy:+5.1f}) s=({m.sx:.3f},{m.sy:.3f}) "
                f"rot={m.rot_deg:+4.2f}deg shear={m.shear:+.3f} "
                f"IoU {m.iou_before:.3f}->{m.iou_after:.3f} "
                f"NCC {m.ncc_before:.3f}->{m.ncc_after:.3f}"
            )

        if not config.skip_onion_skin:
            gif_p = onion_root / "gif" / f"{state}_onion.gif"
            strip_p = onion_root / "png" / f"{state}_onion_strip.png"
            build_strip_and_gif(state_onions, strip_p, gif_p, spec=spec)
            print(f"  [onion ] {gif_p} & {strip_p}")

    mean_before = sum(m.iou_before for m in all_metrics) / max(len(all_metrics), 1)
    mean_after = sum(m.iou_after for m in all_metrics) / max(len(all_metrics), 1)
    print(
        f"OK: Aligned {len(all_metrics)} frame(s) "
        f"(mean IoU {mean_before:.4f} -> {mean_after:.4f}) -> {output_dir}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
