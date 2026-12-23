"""Unit tests for mathematical frame auto-alignment and onion-skin QA."""

__all__: list[str] = []

import importlib.util
import sys
from pathlib import Path
from typing import Any

import cv2
import numpy as np
from PIL import Image

REPO_ROOT = Path(__file__).resolve().parents[2]
SKIN_SCRIPTS_DIR = REPO_ROOT / "scripts" / "skin_tools" / "scripts"


def _load_align_frames() -> Any:
    if str(SKIN_SCRIPTS_DIR) not in sys.path:
        sys.path.insert(0, str(SKIN_SCRIPTS_DIR))
    script_path = SKIN_SCRIPTS_DIR / "align_frames.py"
    spec = importlib.util.spec_from_file_location("wg_align_frames", script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Unable to load {script_path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules["wg_align_frames"] = module
    spec.loader.exec_module(module)
    return module


af = _load_align_frames()


def _make_synthetic_character(size: tuple[int, int] = (120, 200)) -> np.ndarray:
    """Draw a high-contrast synthetic cel-shaded figure with internal landmarks."""
    w, h = size
    arr = np.zeros((h, w, 4), dtype=np.uint8)
    # Head
    cv2.circle(arr, (w // 2, h // 4), 22, (230, 190, 160, 255), -1)
    cv2.circle(arr, (w // 2, h // 4), 22, (20, 20, 25, 255), 3)
    # Eyes
    cv2.circle(arr, (w // 2 - 8, h // 4 - 2), 4, (30, 180, 220, 255), -1)
    cv2.circle(arr, (w // 2 + 8, h // 4 - 2), 4, (30, 180, 220, 255), -1)
    # Torso + armor stripe
    cv2.rectangle(
        arr, (w // 2 - 26, h // 4 + 22), (w // 2 + 26, h - 30), (70, 90, 140, 255), -1
    )
    cv2.rectangle(
        arr, (w // 2 - 26, h // 4 + 22), (w // 2 + 26, h - 30), (15, 15, 20, 255), 3
    )
    cv2.rectangle(
        arr,
        (w // 2 - 12, h // 4 + 40),
        (w // 2 + 12, h // 4 + 75),
        (220, 210, 80, 255),
        -1,
    )
    return arr


def _apply_forward_warp(
    rgba: np.ndarray,
    *,
    dst_size: tuple[int, int],
    scale: float,
    rot_deg: float,
    shift: tuple[float, float],
) -> np.ndarray:
    h, w = rgba.shape[:2]
    mat = cv2.getRotationMatrix2D((w / 2.0, h / 2.0), rot_deg, scale)
    mat[0, 2] += shift[0] + (dst_size[0] - w) / 2.0
    mat[1, 2] += shift[1] + (dst_size[1] - h) / 2.0
    return cv2.warpAffine(
        rgba,
        mat,
        dst_size,
        flags=cv2.INTER_LINEAR,
        borderMode=cv2.BORDER_CONSTANT,
        borderValue=(0, 0, 0, 0),
    )


def test_align_single_frame_recovers_shift_scale_rotation_rgba(tmp_path: Path) -> None:
    """Verify RGBA alignment recovers known shift/scale/rotation with clean alpha."""
    ref_rgba = _make_synthetic_character((120, 200))
    moved_rgba = _apply_forward_warp(
        ref_rgba, dst_size=(150, 250), scale=1.18, rot_deg=2.5, shift=(11.0, -14.0)
    )

    ref_p = tmp_path / "ref" / "idle" / "1.png"
    src_p = tmp_path / "src" / "idle" / "f1.png"
    dst_p = tmp_path / "out" / "idle" / "1.png"
    onion_p = tmp_path / "onion" / "1.png"
    ref_p.parent.mkdir(parents=True)
    src_p.parent.mkdir(parents=True)
    Image.fromarray(ref_rgba, mode="RGBA").save(ref_p)
    Image.fromarray(moved_rgba, mode="RGBA").save(src_p)

    metrics = af.align_single_frame(src_p, ref_p, dst_p, onion_path=onion_p)
    assert metrics.used_ecc is True
    assert metrics.iou_after > 0.94
    assert metrics.iou_after > metrics.iou_before
    assert metrics.ncc_after > 0.96
    assert onion_p.is_file()

    with Image.open(dst_p) as out_im:
        assert (out_im.size, out_im.mode) == ((120, 200), "RGBA")
        out_arr = np.asarray(out_im, dtype=np.uint8)
        assert np.all(out_arr[out_arr[:, :, 3] == 0, :3] == 0)


def test_align_single_frame_supports_white_background_proofs(tmp_path: Path) -> None:
    """Verify white-background RGB proofs align cleanly against RGBA references."""
    ref_rgba = _make_synthetic_character((120, 200))
    moved_rgba = _apply_forward_warp(
        ref_rgba, dst_size=(140, 232), scale=1.12, rot_deg=-1.8, shift=(-9.0, 12.0)
    )
    # Composite moving frame onto solid white RGB (just like --white-only proofs).
    alpha = moved_rgba[:, :, 3:4].astype(np.float32) / 255.0
    white_rgb = np.rint(
        moved_rgba[:, :, :3].astype(np.float32) * alpha + 255.0 * (1.0 - alpha)
    ).astype(np.uint8)

    ref_p = tmp_path / "ref" / "idle" / "1.png"
    src_p = tmp_path / "proofs" / "idle" / "f1.png"
    dst_p = tmp_path / "out" / "idle" / "1.png"
    ref_p.parent.mkdir(parents=True)
    src_p.parent.mkdir(parents=True)
    Image.fromarray(ref_rgba, mode="RGBA").save(ref_p)
    Image.fromarray(white_rgb, mode="RGB").save(src_p)

    metrics = af.align_single_frame(src_p, ref_p, dst_p)
    assert metrics.iou_after > 0.94
    with Image.open(dst_p) as out_im:
        assert (out_im.size, out_im.mode) == ((120, 200), "RGB")


def test_main_cli_aligns_state_with_keep_ref_names(tmp_path: Path) -> None:
    """Verify CLI pairs f1.png<->1.png, renames when requested, and builds onion QA."""
    work_root = tmp_path / "work"
    ref_dir = work_root / "src_skin" / "demo" / "assets" / "exports"
    src_dir = work_root / "src_skin" / "demo" / "assets" / "matted"
    out_dir = work_root / "src_skin" / "demo" / "assets" / "aligned"
    (ref_dir / "idle").mkdir(parents=True)
    (src_dir / "idle").mkdir(parents=True)

    ref_rgba = _make_synthetic_character((100, 160))
    moved_rgba = _apply_forward_warp(
        ref_rgba, dst_size=(120, 192), scale=1.15, rot_deg=1.0, shift=(6.0, -8.0)
    )
    Image.fromarray(ref_rgba, mode="RGBA").save(ref_dir / "idle" / "1.png")
    Image.fromarray(moved_rgba, mode="RGBA").save(src_dir / "idle" / "f1.png")

    rc = af.main(
        [
            "--skin",
            "demo",
            "--work-root",
            str(work_root),
            "--src-dir",
            str(src_dir),
            "--output-dir",
            str(out_dir),
            "--all-states",
            "--keep-ref-names",
        ]
    )
    assert rc == 0
    assert (out_dir / "idle" / "1.png").is_file()
    onion_dir = work_root / "ab_tests" / "demo" / "align"
    assert (onion_dir / "frames" / "idle" / "1.png").is_file()
    assert (onion_dir / "png" / "idle_onion_strip.png").is_file()
    assert (onion_dir / "gif" / "idle_onion.gif").is_file()
