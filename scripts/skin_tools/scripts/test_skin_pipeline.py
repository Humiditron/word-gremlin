#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       test_skin_pipeline.py             ||#
#||  Abstract:   Skin preprocessing test harness.  ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""End-to-end A/B/C/D test harness for Word Gremlin skin preprocessing.

Runs:
  1. Normalization proof (CIELAB delta-E telemetry + side-by-side comparison APNG)
  2. Alignment proof (crosshair/baseline/bbox GIF + multi-state onion-skin PNG)
  3. Bayer preset matrix across all JSON configs in ``scripts/skin_tools/presets/``
  4. Self-contained ``index.html`` visual review board
"""

__all__ = [
    "STATES_ORDER",
    "build_alignment_proofs",
    "build_norm_compare_apng",
    "build_state_animations",
    "collect_state_frames",
    "compute_lab_median",
    "compute_opaque_bbox",
    "draw_badge",
    "main",
    "make_detail_crop",
    "measure_color_error",
    "measure_normalization",
    "natural_frame_key",
    "render_html_report",
    "resize_nearest_height",
    "rgba_to_gif_frame",
    "run_checked",
    "save_apng",
    "save_transparent_gif",
]

import argparse
import html
import itertools
import json
import subprocess
import sys
from pathlib import Path
from typing import Any

import numpy as np
from _skin_common import atomic_write_text as _atomic_write_text
from _skin_common import (
    natural_frame_key,
    rgba_to_gif_frame,
)
from PIL import Image, ImageDraw
from skimage import color

SCRIPT_DIR = Path(__file__).resolve().parent
SKIN_TOOLS_DIR = SCRIPT_DIR.parent
REPO_ROOT = SKIN_TOOLS_DIR.parents[1]

STATES_ORDER = (
    "idle",
    "blink",
    "sniff",
    "smug",
    "thinking",
    "casting",
    "fixed",
    "drag",
)


def run_checked(cmd: list[str], label: str, *, timeout: float = 600.0) -> str:
    """Run a subprocess with an explicit timeout and raise RuntimeError on failure.

    Args:
        cmd: Command tokens to execute.
        label: Human-readable step label included in error messages.
        timeout: Maximum execution time in seconds (defaults to 600s).

    Returns:
        Trimmed standard output text.
    """
    try:
        proc = subprocess.run(
            cmd, capture_output=True, text=True, timeout=timeout, check=False
        )
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(f"{label} timed out after {timeout}s") from exc
    if proc.returncode != 0:
        detail = (
            proc.stderr.strip() or proc.stdout.strip() or f"exit code {proc.returncode}"
        )
        raise RuntimeError(f"{label} failed (rc={proc.returncode}):\n{detail}")
    return proc.stdout.strip()


def collect_state_frames(sprites_dir: Path) -> dict[str, list[Path]]:
    """Collect sorted PNG paths for each required state under ``sprites_dir``.

    Args:
        sprites_dir: Root directory containing per-state frame folders.

    Returns:
        Mapping of state name to naturally sorted PNG frame paths.
    """
    out: dict[str, list[Path]] = {}
    for st in STATES_ORDER:
        sdir = sprites_dir / st
        if not sdir.is_dir():
            raise FileNotFoundError(f"Missing required state directory: {sdir}")
        files = sorted(
            (p for p in sdir.glob("*.png") if not p.stem.endswith("_debug_grid")),
            key=natural_frame_key,
        )
        if not files:
            raise ValueError(f"State '{st}' contains no PNG frames: {sdir}")
        out[st] = files
    return out


def compute_lab_median(path: Path) -> np.ndarray:
    """Compute the median CIELAB color of opaque pixels in ``path``.

    Args:
        path: Source PNG frame path.

    Returns:
        3-element median CIELAB vector over opaque pixels.
    """
    with Image.open(path) as im:
        rgba = np.array(im.convert("RGBA"), dtype=np.uint8)
    mask = rgba[:, :, 3] >= 128
    if not np.any(mask):
        raise ValueError(f"Image has no opaque pixels >= 128: {path}")
    rgb_f = rgba[:, :, :3].astype(np.float32) / 255.0
    return np.median(color.rgb2lab(rgb_f)[mask], axis=0)


def measure_normalization(
    raw_frames: dict[str, list[Path]],
    norm_frames: dict[str, list[Path]],
) -> dict[str, dict[str, Any]]:
    """Measure per-state CIELAB delta-L and delta-E drift before and after normalization.

    Args:
        raw_frames: Mapping of state names to unnormalized frame paths.
        norm_frames: Mapping of state names to normalized frame paths.

    Returns:
        Per-state dictionary of mean and max delta-L / delta-E metrics.
    """
    raw_ref = compute_lab_median(raw_frames["idle"][0])
    norm_ref = compute_lab_median(norm_frames["idle"][0])
    per_state: dict[str, dict[str, Any]] = {}

    for st in STATES_ORDER:
        raw_de_list: list[float] = []
        norm_de_list: list[float] = []
        raw_dl_list: list[float] = []
        norm_dl_list: list[float] = []
        for r_path, n_path in zip(raw_frames[st], norm_frames[st], strict=True):
            r_diff = compute_lab_median(r_path) - raw_ref
            n_diff = compute_lab_median(n_path) - norm_ref
            raw_dl_list.append(float(abs(r_diff[0])))
            norm_dl_list.append(float(abs(n_diff[0])))
            raw_de_list.append(float(np.linalg.norm(r_diff)))
            norm_de_list.append(float(np.linalg.norm(n_diff)))
        per_state[st] = {
            "frames": len(raw_frames[st]),
            "raw_mean_delta_L": round(float(np.mean(raw_dl_list)), 3),
            "norm_mean_delta_L": round(float(np.mean(norm_dl_list)), 3),
            "raw_mean_delta_E": round(float(np.mean(raw_de_list)), 3),
            "norm_mean_delta_E": round(float(np.mean(norm_de_list)), 3),
            "raw_max_delta_E": round(float(np.max(raw_de_list)), 3),
            "norm_max_delta_E": round(float(np.max(norm_de_list)), 3),
        }
    return per_state


def save_apng(frames_rgba: list[Image.Image], out_path: Path, fps: int) -> None:
    """Save an animated PNG preserving full 8-bit alpha transparency.

    Args:
        frames_rgba: Ordered list of PIL frames to encode.
        out_path: Destination APNG file path.
        fps: Playback frame rate in frames per second.
    """
    if not frames_rgba:
        raise ValueError(f"Cannot write empty APNG: {out_path}")
    out_path.parent.mkdir(parents=True, exist_ok=True)
    duration_ms = max(20, round(1000.0 / max(1, fps)))
    rgba_frames = [im.convert("RGBA") for im in frames_rgba]
    rgba_frames[0].save(
        out_path,
        format="PNG",
        save_all=True,
        append_images=rgba_frames[1:],
        duration=duration_ms,
        loop=0,
        disposal=1,
    )


def save_transparent_gif(
    frames_rgba: list[Image.Image], out_path: Path, fps: int
) -> None:
    """Save a looping transparent GIF from RGBA frames.

    Args:
        frames_rgba: Ordered list of PIL frames to quantize and encode.
        out_path: Destination GIF file path.
        fps: Playback frame rate in frames per second.
    """
    if not frames_rgba:
        raise ValueError(f"Cannot write empty GIF: {out_path}")
    out_path.parent.mkdir(parents=True, exist_ok=True)
    duration_ms = max(20, round(1000.0 / max(1, fps)))
    gif_frames = [rgba_to_gif_frame(im) for im in frames_rgba]
    gif_frames[0].save(
        out_path,
        format="GIF",
        save_all=True,
        append_images=gif_frames[1:],
        duration=duration_ms,
        loop=0,
        disposal=2,
        transparency=0,
    )


def resize_nearest_height(im: Image.Image, target_h: int) -> Image.Image:
    """Scale an image to ``target_h`` using nearest-neighbor resampling.

    Args:
        im: Source PIL image.
        target_h: Target output height in pixels.

    Returns:
        Proportionally scaled PIL image.
    """
    if im.height == target_h:
        return im.copy()
    scale = target_h / float(im.height)
    target_w = max(1, round(im.width * scale))
    return im.resize((target_w, target_h), resample=Image.Resampling.NEAREST)


def draw_badge(
    draw: ImageDraw.ImageDraw,
    xy: tuple[int, int],
    text: str,
    *,
    fg: tuple[int, int, int, int],
) -> None:
    """Draw a dark translucent text label badge onto a PIL drawing context.

    Args:
        draw: Active PIL ``ImageDraw`` context.
        xy: Top-left ``(x, y)`` badge origin in pixels.
        text: Badge label string.
        fg: Foreground RGBA text color tuple.
    """
    x, y = xy
    pad = 4
    bbox = draw.textbbox((x + pad, y + pad), text)
    draw.rectangle(
        [bbox[0] - pad, bbox[1] - pad, bbox[2] + pad, bbox[3] + pad],
        fill=(12, 14, 18, 210),
    )
    draw.text((x + pad, y + pad), text, fill=fg)


def build_norm_compare_apng(
    raw_frames: dict[str, list[Path]],
    norm_frames: dict[str, list[Path]],
    out_path: Path,
    *,
    preview_h: int,
    fps: int,
) -> None:
    """Render side-by-side raw vs. normalized APNG comparison reel.

    Args:
        raw_frames: Mapping of state names to unnormalized frame paths.
        norm_frames: Mapping of state names to normalized frame paths.
        out_path: Destination APNG file path.
        preview_h: Preview frame height in pixels.
        fps: Playback frame rate in frames per second.
    """
    composed: list[Image.Image] = []
    for st in STATES_ORDER:
        for idx, (r_path, n_path) in enumerate(
            zip(raw_frames[st], norm_frames[st], strict=True)
        ):
            with Image.open(r_path) as rim, Image.open(n_path) as nim:
                r_scaled = resize_nearest_height(rim.convert("RGBA"), preview_h)
                n_scaled = resize_nearest_height(nim.convert("RGBA"), preview_h)
            w = r_scaled.width
            canvas = Image.new("RGBA", (w * 2 + 4, preview_h), (0, 0, 0, 0))
            canvas.paste(r_scaled, (0, 0))
            canvas.paste(n_scaled, (w + 4, 0))
            draw = ImageDraw.Draw(canvas)
            draw.line(
                [(w + 1, 0), (w + 1, preview_h)], fill=(120, 125, 140, 220), width=2
            )
            draw_badge(draw, (6, 6), f"RAW  {st}/{idx:03d}", fg=(255, 180, 180, 255))
            draw_badge(
                draw, (w + 10, 6), f"NORM {st}/{idx:03d}", fg=(160, 255, 180, 255)
            )
            composed.append(canvas)
    save_apng(composed, out_path, fps=fps)


def compute_opaque_bbox(
    rgba: Image.Image, *, alpha_threshold: int = 128
) -> tuple[int, int, int, int]:
    """Compute inclusive bounding box of pixels meeting ``alpha_threshold``.

    Args:
        rgba: Source RGBA PIL image.
        alpha_threshold: Minimum alpha value treated as opaque.

    Returns:
        Inclusive ``(x_min, y_min, x_max, y_max)`` pixel bounds.
    """
    arr = np.array(rgba, dtype=np.uint8)
    ys, xs = np.where(arr[:, :, 3] >= alpha_threshold)
    if ys.size == 0:
        return (0, 0, rgba.width - 1, rgba.height - 1)
    return (int(xs.min()), int(ys.min()), int(xs.max()), int(ys.max()))


def _measure_frame_bboxes(
    norm_frames: dict[str, list[Path]],
) -> list[tuple[str, int, Path, tuple[int, int, int, int], float, int]]:
    records: list[tuple[str, int, Path, tuple[int, int, int, int], float, int]] = []
    for st in STATES_ORDER:
        for idx, path in enumerate(norm_frames[st]):
            with Image.open(path) as im:
                bbox = compute_opaque_bbox(im.convert("RGBA"))
            cx = (bbox[0] + bbox[2]) / 2.0
            records.append((st, idx, path, bbox, cx, bbox[3]))
    return records


def build_alignment_proofs(
    norm_frames: dict[str, list[Path]],
    gif_path: Path,
    onion_path: Path,
    *,
    preview_h: int,
    fps: int,
) -> dict[str, Any]:
    """Generate alignment crosshair GIF and multi-state onion-skin PNG.

    Args:
        norm_frames: Mapping of state names to normalized frame paths.
        gif_path: Destination alignment crosshair GIF path.
        onion_path: Destination onion-skin composite PNG path.
        preview_h: Preview frame height in pixels.
        fps: Playback frame rate in frames per second.

    Returns:
        Dictionary of horizontal and vertical drift metrics across all states.
    """
    records = _measure_frame_bboxes(norm_frames)

    idle_cx = records[0][4]
    idle_bottom = records[0][5]
    max_dx = max(abs(r[4] - idle_cx) for r in records)
    max_dy = max(abs(r[5] - idle_bottom) for r in records)

    per_state_drift: dict[str, dict[str, Any]] = {}
    gif_frames: list[Image.Image] = []
    for st in STATES_ORDER:
        st_recs = [r for r in records if r[0] == st]
        per_state_drift[st] = {
            "max_abs_dx_px": round(max(abs(r[4] - idle_cx) for r in st_recs), 1),
            "max_abs_dy_px": int(max(abs(r[5] - idle_bottom) for r in st_recs)),
        }
        for _, idx, path, bbox, cx, bottom_y in st_recs:
            with Image.open(path) as im:
                scaled = resize_nearest_height(im.convert("RGBA"), preview_h)
                scale = preview_h / float(im.height)
            draw = ImageDraw.Draw(scaled)
            mid_x = scaled.width // 2
            ref_foot_y = round(idle_bottom * scale)
            sb = [round(v * scale) for v in bbox]
            draw.line(
                [(mid_x, 0), (mid_x, preview_h - 1)], fill=(0, 220, 255, 220), width=1
            )
            draw.line(
                [(0, ref_foot_y), (scaled.width - 1, ref_foot_y)],
                fill=(255, 200, 60, 220),
                width=1,
            )
            draw.rectangle(sb, outline=(80, 255, 120, 230), width=1)
            label = (
                f"{st}/{idx:03d} dx={cx - idle_cx:+.1f} dy={bottom_y - idle_bottom:+d}"
            )
            draw_badge(draw, (6, 6), label, fg=(235, 240, 250, 255))
            gif_frames.append(scaled)

    save_transparent_gif(gif_frames, gif_path, fps=fps)

    with Image.open(norm_frames["idle"][0]) as ref_im:
        ref_scaled = resize_nearest_height(ref_im.convert("RGBA"), preview_h)
        ref_scale = preview_h / float(ref_im.height)
    onion = Image.new("RGBA", ref_scaled.size, (18, 20, 26, 255))
    for st in STATES_ORDER:
        with Image.open(norm_frames[st][0]) as im:
            layer = resize_nearest_height(im.convert("RGBA"), preview_h)
        arr = np.array(layer, dtype=np.uint8)
        arr[:, :, 3] = (arr[:, :, 3].astype(np.float32) * 0.28).astype(np.uint8)
        onion = Image.alpha_composite(onion, Image.fromarray(arr, mode="RGBA"))

    odraw = ImageDraw.Draw(onion)
    ref_foot_y = round(idle_bottom * ref_scale)
    odraw.line(
        [(onion.width // 2, 0), (onion.width // 2, onion.height - 1)],
        fill=(0, 220, 255, 220),
        width=1,
    )
    odraw.line(
        [(0, ref_foot_y), (onion.width - 1, ref_foot_y)],
        fill=(255, 200, 60, 220),
        width=1,
    )
    draw_badge(
        odraw, (6, 6), "Onion-Skin (frame 0 x 8 states)", fg=(235, 240, 250, 255)
    )
    onion_path.parent.mkdir(parents=True, exist_ok=True)
    onion.save(onion_path, format="PNG")

    return {
        "idle_center_x_px": round(idle_cx, 1),
        "idle_foot_y_px": int(idle_bottom),
        "max_abs_dx_px": round(max_dx, 1),
        "max_abs_dy_px": int(max_dy),
        "per_state": per_state_drift,
    }


def make_detail_crop(
    src_png: Path,
    out_crop: Path,
    *,
    crop_size: int = 180,
    focus: str = "upper",
) -> tuple[int, str]:
    """Save a 2x nearest-neighbor detail crop and return ``(color_type, mode)``.

    Args:
        src_png: Source PNG frame path.
        out_crop: Destination detail crop PNG path.
        crop_size: Square crop window size in source pixels.
        focus: Crop anchor mode (``"upper"`` or ``"peak_chroma"``).

    Returns:
        Tuple of ``(png_color_type, pil_mode)`` from ``src_png``.
    """
    with Image.open(src_png) as im:
        im_rgba = im.convert("RGBA")
        mode = im.mode
        bbox = compute_opaque_bbox(im_rgba)
        if focus == "peak_chroma":
            arr = np.array(im_rgba, dtype=np.uint8)
            opaque = arr[:, :, 3] >= 128
            rgb_i = arr[:, :, :3].astype(np.int32)
            chroma = np.max(rgb_i, axis=2) - np.min(rgb_i, axis=2)
            chroma_vals = chroma[opaque]
            if chroma_vals.size > 0:
                ys, xs = np.where(opaque & (chroma >= np.percentile(chroma_vals, 95.0)))
                cx, cy = int(np.median(xs)), int(np.median(ys))
            else:
                cx, cy = (bbox[0] + bbox[2]) // 2, (bbox[1] + bbox[3]) // 2
        else:
            cx = (bbox[0] + bbox[2]) // 2
            cy = bbox[1] + int((bbox[3] - bbox[1]) * 0.28)
        half = crop_size // 2
        x0 = max(0, min(im_rgba.width - crop_size, cx - half))
        y0 = max(0, min(im_rgba.height - crop_size, cy - half))
        crop = im_rgba.crop((x0, y0, x0 + crop_size, y0 + crop_size))
        zoom = crop.resize(
            (crop_size * 2, crop_size * 2), resample=Image.Resampling.NEAREST
        )
    color_type = src_png.read_bytes()[25]
    out_crop.parent.mkdir(parents=True, exist_ok=True)
    zoom.save(out_crop, format="PNG")
    return color_type, mode


def measure_color_error(ref_png: Path, test_png: Path) -> dict[str, float]:
    """Measure p99.9 and max CIELAB delta-E over opaque pixels vs. reference.

    Args:
        ref_png: Reference PNG frame path.
        test_png: Candidate PNG frame path to evaluate.

    Returns:
        Dictionary with ``p999_delta_e`` and ``max_delta_e`` scores.
    """
    with Image.open(ref_png) as rim, Image.open(test_png) as tim:
        r_arr = np.array(rim.convert("RGBA"), dtype=np.uint8)
        t_arr = np.array(tim.convert("RGBA"), dtype=np.uint8)
    mask = r_arr[:, :, 3] >= 128
    if not np.any(mask):
        raise ValueError(f"No opaque pixels in {ref_png}")
    r_lab = color.rgb2lab(r_arr[:, :, :3][mask].astype(np.float32) / 255.0)
    t_lab = color.rgb2lab(t_arr[:, :, :3][mask].astype(np.float32) / 255.0)
    de = np.linalg.norm(t_lab - r_lab, axis=1)
    return {
        "p999_delta_e": round(float(np.percentile(de, 99.9)), 2),
        "max_delta_e": round(float(np.max(de)), 2),
    }


def build_state_animations(
    frames_dir: Path,
    out_apng: Path,
    out_gif: Path | None,
    *,
    states: tuple[str, ...],
    anim_cfg: tuple[int, int],
) -> None:
    """Build APNG (and optional GIF) previews for the requested states.

    Args:
        frames_dir: Root directory containing per-state frame folders.
        out_apng: Destination APNG file path.
        out_gif: Optional destination GIF file path.
        states: Ordered tuple of state names to concatenate.
        anim_cfg: Tuple of ``(preview_height_px, fps)``.
    """
    preview_h, fps = anim_cfg
    imgs: list[Image.Image] = []
    for st in states:
        for path in sorted((frames_dir / st).glob("*.png"), key=natural_frame_key):
            with Image.open(path) as im:
                imgs.append(resize_nearest_height(im.convert("RGBA"), preview_h))
    save_apng(imgs, out_apng, fps=fps)
    if out_gif is not None:
        save_transparent_gif(imgs, out_gif, fps=fps)


_REPORT_CSS = """\
  :root { --bg: #12141a; --card: #1b1f29; --border: #2c3242; --fg: #eef1f7; --muted: #9aa4b8; --accent: #ff5c77; }
  * { box-sizing: border-box; }
  body { margin: 0; padding: 24px; background: var(--bg); color: var(--fg); font: 14px/1.5 system-ui, -apple-system, sans-serif; }
  h1, h2, h3 { margin: 0 0 8px; }
  .toolbar { position: sticky; top: 0; z-index: 10; display: flex; gap: 10px; align-items: center; flex-wrap: wrap; padding: 12px 16px; margin: -24px -24px 24px; background: rgba(18,20,26,0.95); border-bottom: 1px solid var(--border); }
  .ctrl-group { display: flex; gap: 6px; align-items: center; }
  .ctrl-group input[type="range"] { width: 110px; accent-color: var(--accent); }
  .btn { padding: 6px 12px; border: 1px solid var(--border); border-radius: 6px; background: var(--card); color: var(--fg); cursor: pointer; font-weight: 600; }
  .btn.active { border-color: var(--accent); color: var(--accent); }
  .section { margin-bottom: 36px; }
  .two-col { display: grid; grid-template-columns: repeat(auto-fit, minmax(360px, 1fr)); gap: 16px; align-items: start; }
  .card { background: var(--card); border: 1px solid var(--border); border-radius: 10px; padding: 14px; }
  .card-head { display: flex; justify-content: space-between; align-items: center; gap: 8px; flex-wrap: wrap; }
  .pill { font-size: 11px; padding: 2px 8px; border-radius: 999px; background: #262c3b; color: var(--muted); }
  .notes { color: var(--muted); font-size: 12px; margin: 4px 0 10px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(360px, 1fr)); gap: 16px; }
  .media-pair { display: grid; grid-template-columns: 1fr 1fr; gap: 8px; }
  .preview-box { position: relative; border: 1px solid var(--border); border-radius: 8px; padding: 8px; display: flex; flex-direction: column; align-items: center; justify-content: center; min-height: 220px; overflow: hidden; }
  .preview-box img { max-width: 100%; height: auto; image-rendering: pixelated; }
  .preview-box span { margin-top: 6px; font-size: 11px; color: var(--muted); }
  .bg-dark { background: #14161c; }
  .bg-light { background: #f3f4f7; color: #222; }
  .bg-checker { background-color: #2b2f3a; background-image: linear-gradient(45deg, #3a404e 25%, transparent 25%), linear-gradient(-45deg, #3a404e 25%, transparent 25%), linear-gradient(45deg, transparent 75%, #3a404e 75%), linear-gradient(-45deg, transparent 75%, #3a404e 75%); background-size: 16px 16px; background-position: 0 0, 0 8px, 8px -8px, -8px 0; }
  table { width: 100%; border-collapse: collapse; font-size: 12px; }
  th, td { padding: 6px 8px; border-bottom: 1px solid var(--border); text-align: left; }
  th { color: var(--muted); font-weight: 600; }
  .stats { display: flex; justify-content: space-between; margin-top: 10px; font-size: 12px; color: var(--muted); }"""

_REPORT_JS_TEMPLATE = """\
const animEls = Array.from(document.querySelectorAll('.anim-frame')).map(img => ({
  img,
  frames: JSON.parse(img.dataset.frames || '[]')
})).filter(item => item.frames.length > 0);
let tickCount = 0;
let currentFps = __DEFAULT_FPS__;
let isPlaying = true;
let timerId = null;
function renderTick() {
  document.getElementById('tick-label').textContent = `t=${tickCount}`;
  for (const item of animEls) {
    const idx = ((tickCount % item.frames.length) + item.frames.length) % item.frames.length;
    item.img.src = item.frames[idx];
  }
}
function startTimer() {
  if (timerId !== null) clearInterval(timerId);
  if (!isPlaying) return;
  timerId = setInterval(() => { tickCount += 1; renderTick(); }, Math.max(20, Math.round(1000 / currentFps)));
}
function setFps(val) {
  currentFps = Math.max(1, Math.min(16, Number(val) || 4));
  document.getElementById('fps-label').textContent = `${currentFps} fps`;
  startTimer();
}
function togglePlay() {
  isPlaying = !isPlaying;
  document.getElementById('play-btn').textContent = isPlaying ? 'Pause' : 'Play';
  startTimer();
}
function stepFrames(delta) {
  if (isPlaying) togglePlay();
  tickCount += delta;
  renderTick();
}
function setBg(cls, btn) {
  document.querySelectorAll('.preview-box').forEach(el => {
    el.classList.remove('bg-dark', 'bg-light', 'bg-checker');
    el.classList.add(cls);
  });
  document.querySelectorAll('.toolbar .btn').forEach(b => {
    if (b.id !== 'play-btn' && b.textContent !== 'Prev' && b.textContent !== 'Next') b.classList.remove('active');
  });
  btn.classList.add('active');
}
startTimer();"""


def _render_preset_card_html(preset: dict[str, Any], raw_stage_bytes: int) -> str:
    png_mb = preset["png_bytes"] / (1024 * 1024)
    wgs_mb_str = (
        f"{preset['wgs_bytes'] / (1024 * 1024):.2f} MB"
        if preset["wgs_bytes"] is not None
        else "n/a"
    )
    savings = (1.0 - (preset["png_bytes"] / raw_stage_bytes)) * 100.0
    ctype_label = (
        "Indexed (color_type=3)" if preset["color_type"] == 3 else "RGBA (color_type=6)"
    )
    idle_err = preset["idle_error"]
    cast_err = preset["casting_error"]
    idle_json = html.escape(json.dumps(preset["idle_frame_paths"]))
    cast_json = html.escape(json.dumps(preset["casting_frame_paths"]))
    return (
        f'<div class="card">'
        f'<div class="card-head"><h3>{html.escape(preset["label"])}</h3>'
        f'<span class="pill">{html.escape(ctype_label)}</span></div>'
        f'<p class="notes">{html.escape(preset["notes"])}</p>'
        f'<div class="media-pair">'
        f'<div class="preview-box bg-dark"><img class="anim-frame" data-frames="{idle_json}" src="{html.escape(preset["idle_frame_paths"][0])}" alt="{html.escape(preset["stem"])} idle"><span>idle (live 8-bit alpha)</span></div>'
        f'<div class="preview-box bg-dark"><img class="anim-frame" data-frames="{cast_json}" src="{html.escape(preset["casting_frame_paths"][0])}" alt="{html.escape(preset["stem"])} casting"><span>casting (live 8-bit alpha)</span></div>'
        f'<div class="preview-box bg-dark"><img src="{html.escape(preset["crop_png"])}" alt="{html.escape(preset["stem"])} idle crop"><span>idle/000 2x crop</span></div>'
        f'<div class="preview-box bg-dark"><img src="{html.escape(preset["casting_crop_png"])}" alt="{html.escape(preset["stem"])} casting crop"><span>casting/002 2x crop</span></div>'
        f"</div>"
        f'<div class="stats"><div><b>PNGs:</b> {png_mb:.2f} MB ({savings:+.1f}% vs raw)</div>'
        f"<div><b>.wgs (zstd):</b> {wgs_mb_str}</div></div>"
        f'<div class="stats"><div><b>idle p99.9/max &Delta;E:</b> {idle_err["p999_delta_e"]} / {idle_err["max_delta_e"]}</div>'
        f"<div><b>cast/002 p99.9/max &Delta;E:</b> {cast_err['p999_delta_e']} / {cast_err['max_delta_e']}</div></div>"
        f"</div>"
    )


def render_html_report(report: dict[str, Any], out_html: Path) -> None:
    """Render the self-contained HTML review board for A/B/C/D comparison.

    Args:
        report: Aggregated pipeline metrics and preset results dictionary.
        out_html: Destination HTML file path.
    """
    skin_id = html.escape(report["skin_id"])
    raw_mb = report["raw_stage_png_bytes"] / (1024 * 1024)
    norm_rows = "".join(
        f"<tr><td>{html.escape(st)}</td><td>{m['frames']}</td>"
        f"<td>{m['raw_mean_delta_L']:.2f}</td><td>{m['norm_mean_delta_L']:.2f}</td>"
        f"<td>{m['raw_mean_delta_E']:.2f}</td><td><b>{m['norm_mean_delta_E']:.2f}</b></td>"
        f"<td>{m['raw_max_delta_E']:.2f} &rarr; {m['norm_max_delta_E']:.2f}</td></tr>"
        for st, m in report["normalization"].items()
    )
    align = report["alignment"]
    align_rows = "".join(
        f"<tr><td>{html.escape(st)}</td><td>{d['max_abs_dx_px']:.1f} px</td>"
        f"<td>{d['max_abs_dy_px']} px</td></tr>"
        for st, d in align["per_state"].items()
    )
    default_fps = int(report.get("fps", 4))
    preset_cards = "".join(
        _render_preset_card_html(p, report["raw_stage_png_bytes"])
        for p in report["presets"]
    )
    script_body = _REPORT_JS_TEMPLATE.replace("__DEFAULT_FPS__", str(default_fps))
    alpha_summary = html.escape(
        report.get("alpha_clamp_summary", "Alpha clamp skipped")
    )

    doc = (
        f'<!DOCTYPE html>\n<html lang="en">\n<head>\n<meta charset="utf-8">\n'
        f"<title>Word Gremlin Skin Pipeline A/B/C/D — {skin_id}</title>\n"
        f"<style>\n{_REPORT_CSS}\n</style>\n</head>\n<body>\n"
        f'<div class="toolbar"><strong>Word Gremlin A/B/C/D Review — {skin_id}</strong>'
        f'<span style="color:var(--muted)">Raw PNGs: {raw_mb:.2f} MB</span>'
        f'<div class="ctrl-group" style="margin-left:12px;"><span style="color:var(--muted)">Speed:</span>'
        f'<input id="fps-slider" type="range" min="1" max="16" value="{default_fps}" oninput="setFps(this.value)">'
        f'<span id="fps-label" style="min-width:44px;">{default_fps} fps</span>'
        f'<button id="play-btn" class="btn" onclick="togglePlay()">Pause</button>'
        f'<button class="btn" onclick="stepFrames(-1)">&larr; Prev</button>'
        f'<button class="btn" onclick="stepFrames(1)">Next &rarr;</button>'
        f'<span id="tick-label" style="color:var(--muted);font-size:12px;">t=0</span></div>'
        f'<span style="margin-left:auto;color:var(--muted)">Preview BG:</span>'
        f'<button class="btn active" onclick="setBg(\'bg-dark\', this)">Dark</button>'
        f'<button class="btn" onclick="setBg(\'bg-light\', this)">Light</button>'
        f'<button class="btn" onclick="setBg(\'bg-checker\', this)">Checkerboard</button></div>\n'
        f'<div class="section"><h2>1. Alpha Clamp &amp; Normalization Proof (Raw vs. Clamped + Normalized)</h2>'
        f'<p class="notes">{alpha_summary}</p><div class="two-col">'
        f'<div class="card"><div class="preview-box bg-dark"><img src="proofs/norm_compare_reel.png" alt="Raw vs Normalized Reel"><span>Left: Raw staged | Right: Normalized (8-bit alpha APNG)</span></div></div>'
        f'<div class="card"><table><thead><tr><th>State</th><th>Frames</th><th>Raw &Delta;L</th><th>Norm &Delta;L</th><th>Raw &Delta;E</th><th>Norm &Delta;E</th><th>Max &Delta;E</th></tr></thead><tbody>{norm_rows}</tbody></table></div>'
        f"</div></div>\n"
        f'<div class="section"><h2>2. Alignment Proof (Center Axis, Foot Baseline &amp; Onion-Skin)</h2><div class="two-col">'
        f'<div class="card"><div class="media-pair">'
        f'<div class="preview-box bg-dark"><img src="proofs/alignment_proof.gif" alt="Alignment Proof GIF"><span>Cyan: canvas center | Amber: idle foot | Green: bbox</span></div>'
        f'<div class="preview-box bg-dark"><img src="proofs/alignment_onion_skin.png" alt="Onion Skin"><span>Frame 0 x 8 states</span></div>'
        f"</div></div>"
        f'<div class="card"><p class="notes">Idle anchor: cx={align["idle_center_x_px"]} px, foot_y={align["idle_foot_y_px"]} px | Global max drift: dx={align["max_abs_dx_px"]} px, dy={align["max_abs_dy_px"]} px</p>'
        f"<table><thead><tr><th>State</th><th>Max |&Delta;x|</th><th>Max |&Delta;y|</th></tr></thead><tbody>{align_rows}</tbody></table></div>"
        f"</div></div>\n"
        f'<div class="section"><h2>3. Bayer Dithering A/B/C/D Matrix ({len(report["presets"])} Presets)</h2>'
        f'<div class="grid">{preset_cards}</div></div>\n'
        f"<script>\n{script_body}\n</script>\n</body>\n</html>\n"
    )
    _atomic_write_text(out_html, doc)


def _resolve_preset_files(args: argparse.Namespace) -> list[Path]:
    if not args.presets:
        preset_files = sorted(args.presets_dir.glob("*.json"))
        if not preset_files:
            raise ValueError(f"No JSON preset files found in {args.presets_dir}")
        return preset_files
    stems = [s.strip() for s in args.presets.split(",") if s.strip()]
    if not stems:
        raise ValueError("--presets was provided but empty.")
    preset_files: list[Path] = []
    for stem in stems:
        path = args.presets_dir / f"{stem}.json"
        if not path.is_file():
            raise FileNotFoundError(f"Requested preset '{stem}' not found: {path}")
        preset_files.append(path)
    return preset_files


def _build_preset_previews(
    stem: str,
    preset_frames_dir: Path,
    *,
    norm_dir: Path,
    out_dir: Path,
    anim_cfg: tuple[int, int],
) -> dict[str, Any]:
    idle_apng_rel = f"apng/{stem}_idle.png"
    casting_apng_rel = f"apng/{stem}_casting.png"
    idle_gif_rel = f"gifs/{stem}_idle.gif"
    crop_rel = f"crops/{stem}_crop.png"
    casting_crop_rel = f"crops/{stem}_casting_crop.png"
    build_state_animations(
        preset_frames_dir,
        out_dir / idle_apng_rel,
        out_dir / idle_gif_rel,
        states=("idle",),
        anim_cfg=anim_cfg,
    )
    build_state_animations(
        preset_frames_dir,
        out_dir / casting_apng_rel,
        None,
        states=("casting",),
        anim_cfg=anim_cfg,
    )
    color_type, _ = make_detail_crop(
        preset_frames_dir / "idle" / "000.png", out_dir / crop_rel, focus="upper"
    )
    make_detail_crop(
        preset_frames_dir / "casting" / "002.png",
        out_dir / casting_crop_rel,
        focus="peak_chroma",
    )
    return {
        "color_type": color_type,
        "idle_apng": idle_apng_rel,
        "casting_apng": casting_apng_rel,
        "idle_gif": idle_gif_rel,
        "crop_png": crop_rel,
        "casting_crop_png": casting_crop_rel,
        "idle_error": measure_color_error(
            norm_dir / "idle" / "000.png", preset_frames_dir / "idle" / "000.png"
        ),
        "casting_error": measure_color_error(
            norm_dir / "casting" / "002.png", preset_frames_dir / "casting" / "002.png"
        ),
    }


def _run_single_preset(
    preset_path: Path,
    skin_dir: Path,
    *,
    norm_dir: Path,
    out_dir: Path,
    args: argparse.Namespace,
) -> dict[str, Any]:
    cfg = json.loads(preset_path.read_text(encoding="utf-8"))
    stem = preset_path.stem
    if cfg.get("skip_bayer"):
        preset_frames_dir = norm_dir
    else:
        preset_frames_dir = out_dir / "frames" / stem
        run_checked(
            [
                sys.executable,
                str(SCRIPT_DIR / "bayer_dither.py"),
                str(norm_dir),
                str(preset_frames_dir),
                "--preset",
                str(preset_path),
            ],
            f"bayer_dither.py ({stem})",
        )

    png_bytes = sum(p.stat().st_size for p in preset_frames_dir.rglob("*.png"))
    wgs_bytes: int | None = None
    if not args.skip_wgs:
        wgs_path = out_dir / "wgs" / f"{stem}.wgs"
        run_checked(
            [
                sys.executable,
                str(SCRIPT_DIR / "pack_wgs.py"),
                str(skin_dir),
                str(wgs_path),
                "--codec",
                "zstd",
                "--frames-dir",
                str(preset_frames_dir),
            ],
            f"pack_wgs.py ({stem})",
        )
        run_checked(
            [
                sys.executable,
                str(SCRIPT_DIR / "pack_wgs.py"),
                "--verify",
                str(wgs_path),
            ],
            f"pack_wgs.py --verify ({stem})",
        )
        wgs_bytes = wgs_path.stat().st_size

    previews = _build_preset_previews(
        stem,
        preset_frames_dir,
        norm_dir=norm_dir,
        out_dir=out_dir,
        anim_cfg=(args.preview_height, args.fps),
    )
    wgs_str = (
        f"{wgs_bytes / (1024 * 1024):.2f} MB" if wgs_bytes is not None else "skipped"
    )
    print(
        f"  PASS [{stem}]: png={png_bytes / (1024 * 1024):.2f} MB, wgs={wgs_str}, "
        f"color_type={previews['color_type']}, "
        f"cast002_max_dE={previews['casting_error']['max_delta_e']}"
    )
    return {
        "stem": stem,
        "label": str(cfg.get("label", stem)),
        "notes": str(cfg.get("notes", "")),
        "png_bytes": png_bytes,
        "wgs_bytes": wgs_bytes,
        "idle_frame_paths": [
            p.relative_to(out_dir).as_posix()
            for p in sorted(
                (preset_frames_dir / "idle").glob("*.png"), key=natural_frame_key
            )
        ],
        "casting_frame_paths": [
            p.relative_to(out_dir).as_posix()
            for p in sorted(
                (preset_frames_dir / "casting").glob("*.png"), key=natural_frame_key
            )
        ],
        "config": cfg,
        **previews,
    }


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Run A/B/C/D preprocessing & alignment tests on a staged skin."
    )
    parser.add_argument("skin_id", help="Skin identifier under --stage-dir.")
    parser.add_argument("--stage-dir", type=Path, default=REPO_ROOT / "work" / "staged")
    parser.add_argument("--presets-dir", type=Path, default=SKIN_TOOLS_DIR / "presets")
    parser.add_argument("--out-dir", type=Path, default=None)
    parser.add_argument("--fps", type=int, default=4)
    parser.add_argument("--preview-height", type=int, default=420)
    parser.add_argument("--alpha-low", type=int, default=38)
    parser.add_argument("--alpha-high", type=int, default=204)
    parser.add_argument("--alpha-gamma", type=float, default=1.0)
    parser.add_argument("--skip-alpha-clamp", action="store_true")
    parser.add_argument("--presets", type=str, default=None)
    parser.add_argument("--skip-wgs", action="store_true")
    return parser


def _validate_harness_dirs(sprites_dir: Path, presets_dir: Path) -> bool:
    if not sprites_dir.is_dir():
        print(f"FAIL: Missing sprites directory: {sprites_dir}", file=sys.stderr)
        return False
    if not presets_dir.is_dir():
        print(f"FAIL: Missing presets directory: {presets_dir}", file=sys.stderr)
        return False
    return True


def main(argv: list[str] | None = None) -> int:
    """Run the end-to-end skin preprocessing test harness.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args(argv)
    skin_dir = args.stage_dir / args.skin_id
    sprites_dir = skin_dir / "sprites"
    if not _validate_harness_dirs(sprites_dir, args.presets_dir):
        return 1

    out_dir = args.out_dir or (REPO_ROOT / "work" / "ab_tests" / args.skin_id)
    clamped_dir = out_dir / "clamped"
    norm_dir = out_dir / "norm"
    proofs_dir = out_dir / "proofs"

    try:
        raw_frames = collect_state_frames(sprites_dir)
        raw_png_bytes = sum(
            p.stat().st_size for p in itertools.chain.from_iterable(raw_frames.values())
        )
        if args.skip_alpha_clamp:
            norm_input_dir = sprites_dir
            alpha_clamp_summary = "Alpha clamp skipped (--skip-alpha-clamp)"
        else:
            print(
                f"[0/4] Clamping alpha ({args.alpha_low}..{args.alpha_high}, "
                f"gamma={args.alpha_gamma}) -> {clamped_dir}"
            )
            alpha_clamp_summary = run_checked(
                [
                    sys.executable,
                    str(SCRIPT_DIR / "alpha_clamp.py"),
                    str(sprites_dir),
                    str(clamped_dir),
                    "--low",
                    str(args.alpha_low),
                    "--high",
                    str(args.alpha_high),
                    "--gamma",
                    str(args.alpha_gamma),
                ],
                "alpha_clamp.py",
            )
            print(f"  {alpha_clamp_summary}")
            norm_input_dir = clamped_dir

        print(f"[1/4] Normalizing {args.skin_id} -> {norm_dir}")
        run_checked(
            [
                sys.executable,
                str(SCRIPT_DIR / "normalize_sprites.py"),
                str(norm_input_dir),
                str(norm_dir),
            ],
            "normalize_sprites.py",
        )
        norm_frames = collect_state_frames(norm_dir)
        norm_metrics = measure_normalization(raw_frames, norm_frames)
        build_norm_compare_apng(
            raw_frames,
            norm_frames,
            proofs_dir / "norm_compare_reel.png",
            preview_h=args.preview_height,
            fps=args.fps,
        )

        print(f"[2/4] Building alignment proof GIF + onion-skin -> {proofs_dir}")
        align_metrics = build_alignment_proofs(
            norm_frames,
            proofs_dir / "alignment_proof.gif",
            proofs_dir / "alignment_onion_skin.png",
            preview_h=args.preview_height,
            fps=args.fps,
        )

        preset_files = _resolve_preset_files(args)
        print(f"[3/4] Running {len(preset_files)} Bayer presets...")
        preset_results = [
            _run_single_preset(
                p, skin_dir, norm_dir=norm_dir, out_dir=out_dir, args=args
            )
            for p in preset_files
        ]

        report = {
            "skin_id": args.skin_id,
            "fps": args.fps,
            "alpha_clamp_summary": alpha_clamp_summary,
            "raw_stage_png_bytes": raw_png_bytes,
            "normalization": norm_metrics,
            "alignment": align_metrics,
            "presets": preset_results,
        }
        _atomic_write_text(out_dir / "report.json", json.dumps(report, indent=2) + "\n")
        print(f"[4/4] Writing HTML review board -> {out_dir / 'index.html'}")
        render_html_report(report, out_dir / "index.html")
        print(f"PASS: A/B/C/D test suite complete -> {out_dir / 'index.html'}")
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    else:
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
