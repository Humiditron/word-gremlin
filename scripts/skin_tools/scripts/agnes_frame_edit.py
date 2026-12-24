#!/usr/bin/env python3
"""Edit and clean exported skin frames via Banana/Agnes B&W matting and alpha clamping.

Supports three backends (``--backend``):
  - ``hybrid`` (default): Gemini Nano Banana 2.1 for Pass A (surgical edit +
    ``#FFFFFF`` backdrop) and Agnes 2.5 Flash for Pass B (``#000000`` backdrop).
  - ``banana``: Gemini Nano Banana 2.1 for both Pass A and Pass B.
  - ``agnes``: Agnes 2.5 Flash for both Pass A and Pass B.

Per selected frame:
  1. Composites RGBA source frames onto solid ``#FFFFFF`` before sending.
  2. Runs Pass A (optional edit prompt + optional ``--ref`` anchors -> ``#FFFFFF``)
     and Pass B (Pass A output bytes -> ``#000000``).
  3. Extracts straight RGBA via ``extract.extract_alpha_two_pass``.
  4. Resizes with premultiplied-alpha LANCZOS back to exact source dimensions.
  5. Clamps alpha via ``alpha_clamp`` (default ``low=38, high=204, gamma=1.0``).
  6. Writes non-destructively to an output tree and updates GIF/strip previews.
"""

__all__ = [
    "AGNES_COST_USD",
    "BACKENDS",
    "DEFAULT_CLEANUP_PROMPT",
    "ApiCredentials",
    "EditConfig",
    "FrameJob",
    "attach_paired_refs",
    "build_white_edit_prompt",
    "call_agnes_multi_edit",
    "call_banana_multi_edit",
    "collect_frame_jobs",
    "estimate_run_cost",
    "flatten_rgba_to_png_bytes",
    "main",
    "natural_frame_key",
    "parse_args",
    "parse_frame_filter",
    "resize_rgba_exact",
]

import argparse
import base64
import io
import json
import os
import re
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from agnes_bw_matte import (
    AGNES_ENDPOINT,
    AGNES_MODEL,
    BLACK_PROMPT,
    PreviewSpec,
    build_strip_and_gif,
    detect_mime,
    load_agnes_api_key,
)
from alpha_clamp import build_alpha_lut, clamp_image
from extract import extract_alpha_two_pass
from gemini_master import (
    EST_COST_USD as BANANA_COST_USD,
)
from gemini_master import (
    MODEL_ID as BANANA_MODEL,
)
from gemini_master import (
    detect_image_mime,
    load_gemini_api_key,
)
from PIL import Image

_NUM_RE = re.compile(r"(\d+)")
BACKENDS = ("hybrid", "banana", "agnes")
AGNES_COST_USD = {"1K": 0.010, "2K": 0.018}

DEFAULT_CLEANUP_PROMPT = (
    "Place the character from Image 1 on a flat solid pure white hex 0xFFFFFF "
    "background and cleanly remove only resize edge fringe around the outer "
    "silhouette. Keep every pixel of the character's pose, limbs, hands, face, "
    "eyes, expression, cel-shaded ink outlines, palette, shading, lighting, "
    "framing, and alignment completely identical."
)


@dataclass(frozen=True, slots=True)
class ApiCredentials:
    """Resolved API keys needed for the selected backend."""

    gemini_key: str | None = None
    agnes_key: str | None = None


@dataclass(frozen=True, slots=True)
class EditConfig:
    """Configuration bundle for frame editing, matting, and alpha clamping."""

    backend: str = "hybrid"
    size: str = "1K"
    ratio: str = "9:16"
    low: int = 38
    high: int = 204
    gamma: float = 1.0
    delay: float = 0.5
    fps: int = 6
    cell_w: int = 180
    cell_h: int = 320
    white_prompt: str = DEFAULT_CLEANUP_PROMPT
    ref_paths: tuple[Path, ...] = ()
    ref_dir: Path | None = None
    white_only: bool = False
    in_place: bool = False
    skip_existing: bool = False
    skip_previews: bool = False


@dataclass(frozen=True, slots=True)
class FrameJob:
    """Single source-to-destination frame edit job."""

    state: str
    src_path: Path
    dst_path: Path
    edit_dir: Path
    target_size: tuple[int, int]
    selected: bool
    paired_ref_path: Path | None = None


def natural_frame_key(path: Path) -> tuple[int, str]:
    """Sort frame filenames numerically when digits are present.

    Args:
        path: Frame file path.

    Returns:
        Sort key tuple ``(numeric_prefix, filename)``.
    """
    match = _NUM_RE.search(path.stem)
    if match:
        return (int(match.group(1)), path.name)
    return (sys.maxsize, path.name)


def _atomic_write_bytes(dst: Path, data: bytes) -> None:
    dst.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb",
            dir=dst.parent,
            prefix=f".{dst.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp:
            tmp.write(data)
            tmp_path = Path(tmp.name)
        os.replace(tmp_path, dst)
    except BaseException:
        if tmp_path is not None:
            tmp_path.unlink(missing_ok=True)
        raise


def build_white_edit_prompt(
    user_prompt: str | None,
    *,
    ref_count: int = 0,
) -> str:
    """Build the Pass A edit prompt with explicit image roles and ``#FFFFFF`` lock.

    Args:
        user_prompt: Optional user edit instruction. When ``None`` or blank,
            uses ``DEFAULT_CLEANUP_PROMPT``.
        ref_count: Number of extra ``--ref`` images appended after Image 1.

    Returns:
        Pass A prompt string enforcing a pure white ``0xFFFFFF`` background.
    """
    cleaned = (user_prompt or "").strip()
    base = cleaned or DEFAULT_CLEANUP_PROMPT
    lower = base.lower()

    if ref_count > 0 and "image 1" not in lower:
        ref_labels = ", ".join(f"Image {idx}" for idx in range(2, ref_count + 2))
        role_prefix = (
            f"Use Image 1 as the exact base frame to edit and preserve its framing, "
            f"alignment, face, torso, and outfit identically. Use {ref_labels} "
            f"strictly as visual references for the requested fix only. "
        )
        base = role_prefix + base
        lower = base.lower()

    if "0xffffff" in lower or "#ffffff" in lower:
        return base

    return (
        f"{base} Make the background solid pure white hex 0xFFFFFF. "
        "Keep the character's framing, alignment, and untouched details identical."
    )


def parse_frame_filter(raw_filter: str | None) -> set[str] | None:
    """Parse a comma-separated frame selector such as ``'1,3,f5'``.

    Args:
        raw_filter: Comma-separated frame stems or numbers, or ``None``.

    Returns:
        Normalized set of frame stems, or ``None`` when all frames are selected.

    Raises:
        ValueError: If ``raw_filter`` is provided but contains no valid tokens.
    """
    if raw_filter is None:
        return None
    tokens = {tok.strip() for tok in raw_filter.split(",") if tok.strip()}
    if not tokens:
        raise ValueError("FAIL: --frames was provided but contained no frame names.")
    return tokens


def flatten_rgba_to_png_bytes(
    src_path: Path,
    *,
    bg_rgb: tuple[int, int, int] = (255, 255, 255),
) -> bytes:
    """Composite an RGBA/RGB image onto a solid backdrop and encode as PNG bytes.

    Args:
        src_path: Source PNG path.
        bg_rgb: Background RGB color tuple (default pure white).

    Returns:
        Encoded RGB PNG bytes safe to send to generative image APIs.
    """
    with Image.open(src_path) as im:
        rgba = im.convert("RGBA")
        backdrop = Image.new("RGBA", rgba.size, (*bg_rgb, 255))
        composited = Image.alpha_composite(backdrop, rgba).convert("RGB")
        buf = io.BytesIO()
        composited.save(buf, format="PNG", optimize=True)
        return buf.getvalue()


def _align_matte_pair(
    white_path: Path,
    black_path: Path,
    aligned_dir: Path,
) -> tuple[Path, Path]:
    """Match white/black dimensions when hybrid models return different 1K grids."""
    with Image.open(white_path) as w_im, Image.open(black_path) as b_im:
        if w_im.size == b_im.size:
            return white_path, black_path
        target = (min(w_im.width, b_im.width), min(w_im.height, b_im.height))
        aligned_dir.mkdir(parents=True, exist_ok=True)
        w_out = aligned_dir / f"w_{white_path.name}"
        b_out = aligned_dir / f"b_{black_path.name}"
        w_im.convert("RGB").resize(target, resample=Image.Resampling.LANCZOS).save(
            w_out, format="PNG"
        )
        b_im.convert("RGB").resize(target, resample=Image.Resampling.LANCZOS).save(
            b_out, format="PNG"
        )
        return w_out, b_out


def resize_rgba_exact(
    src_path: Path,
    dst_path: Path,
    target_size: tuple[int, int],
) -> None:
    """Resize a straight-RGBA PNG to exact ``target_size`` without edge halos.

    Uses premultiplied-alpha LANCZOS resampling so transparent pixels do not
    bleed black or white fringes into semi-transparent edges.

    Args:
        src_path: Input straight-RGBA PNG path.
        dst_path: Output RGBA PNG path.
        target_size: Target ``(width, height)`` tuple in pixels.

    Raises:
        ValueError: If target dimensions are non-positive.
    """
    target_w, target_h = target_size
    if target_w <= 0 or target_h <= 0:
        raise ValueError(f"Invalid target size: {target_size}")

    dst_path.parent.mkdir(parents=True, exist_ok=True)
    with Image.open(src_path) as im:
        rgba = im.convert("RGBA")
        if rgba.size == (target_w, target_h):
            rgba.save(dst_path, format="PNG", optimize=True)
            return

        arr = np.asarray(rgba, dtype=np.float32)
        alpha = arr[:, :, 3:4] / 255.0
        premult = np.empty_like(arr)
        premult[:, :, :3] = arr[:, :, :3] * alpha
        premult[:, :, 3:4] = arr[:, :, 3:4]

        premult_img = Image.fromarray(
            np.clip(np.rint(premult), 0, 255).astype(np.uint8), mode="RGBA"
        )
        resized = premult_img.resize(
            (target_w, target_h), resample=Image.Resampling.LANCZOS
        )

        out = np.asarray(resized, dtype=np.float32)
        out_a = out[:, :, 3:4]
        out_rgb = np.zeros_like(out[:, :, :3])
        nz = out_a[:, :, 0] > 0.0
        out_rgb[nz] = np.clip(out[nz, :3] * (255.0 / out_a[nz]), 0.0, 255.0)

        final = np.empty((target_h, target_w, 4), dtype=np.uint8)
        final[:, :, :3] = np.rint(out_rgb).astype(np.uint8)
        final[:, :, 3] = np.clip(np.rint(out[:, :, 3]), 0, 255).astype(np.uint8)
        final[final[:, :, 3] == 0, :3] = 0

        Image.fromarray(final, mode="RGBA").save(dst_path, format="PNG", optimize=True)


def call_agnes_multi_edit(
    api_key: str,
    image_bytes_list: list[bytes],
    prompt: str,
    *,
    options: tuple[str, str, str],
) -> tuple[bytes, int]:
    """Send an image edit request with one or more images to Agnes 2.5 Flash.

    Args:
        api_key: Agnes API bearer token.
        image_bytes_list: Target image bytes followed by optional reference bytes.
        prompt: Editing prompt string.
        options: Tuple of ``(size, ratio, label)`` request settings.

    Returns:
        Tuple of ``(output_image_bytes, elapsed_ms)``.

    Raises:
        ValueError: If ``image_bytes_list`` is empty.
        RuntimeError: On HTTP failure, unsupported URL scheme, or missing output.
    """
    if not image_bytes_list:
        raise ValueError("FAIL: image_bytes_list must contain at least one image.")

    size, ratio, label = options
    data_uris = [
        f"data:{detect_mime(raw)};base64,{base64.b64encode(raw).decode('utf-8')}"
        for raw in image_bytes_list
    ]
    payload = json.dumps(
        {
            "model": AGNES_MODEL,
            "prompt": prompt,
            "size": size,
            "n": 1,
            "extra_body": {"ratio": ratio, "image": data_uris},
        }
    ).encode("utf-8")

    req = urllib.request.Request(
        AGNES_ENDPOINT,
        data=payload,
        method="POST",
        headers={
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
            "User-Agent": "word-gremlin-pipeline/1.0",
        },
    )
    t0 = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=180) as resp:
            body = resp.read().decode("utf-8")
    except urllib.error.HTTPError as exc:
        err_body = exc.read().decode("utf-8", errors="replace")[:500]
        raise RuntimeError(f"FAIL: {label} HTTP {exc.code}: {err_body}") from exc

    data = json.loads(body)
    item = (data.get("data") or [{}])[0]
    if item.get("b64_json"):
        out_bytes = base64.b64decode(item["b64_json"])
    elif item.get("url"):
        dl_url = str(item["url"])
        if not dl_url.startswith(("https://", "http://")):
            raise RuntimeError(
                f"FAIL: {label} returned unsupported URL scheme: {dl_url}"
            )
        with urllib.request.urlopen(dl_url, timeout=120) as dl:
            out_bytes = dl.read()
    else:
        raise RuntimeError(f"FAIL: {label} missing b64_json and url: {body[:400]}")

    elapsed_ms = round((time.perf_counter() - t0) * 1000)
    return out_bytes, elapsed_ms


def call_banana_multi_edit(
    api_key: str,
    image_bytes_list: list[bytes],
    prompt: str,
    *,
    options: tuple[str, str, str],
) -> tuple[bytes, int]:
    """Send an image edit request to Gemini Nano Banana 2.1.

    Args:
        api_key: Gemini API key.
        image_bytes_list: Target image bytes followed by optional reference bytes.
        prompt: Editing prompt string.
        options: Tuple of ``(size, ratio, label)`` request settings.

    Returns:
        Tuple of ``(output_png_bytes, elapsed_ms)``.

    Raises:
        ValueError: If ``image_bytes_list`` is empty.
        RuntimeError: If Gemini returns no image payload.
    """
    if not image_bytes_list:
        raise ValueError("FAIL: image_bytes_list must contain at least one image.")

    size, ratio, label = options
    from google import genai  # deferred so --dry-run stays lightweight
    from google.genai import types

    inputs: list[dict[str, str]] = [
        {"type": "text", "text": prompt},
        *(
            {
                "type": "image",
                "data": base64.b64encode(raw).decode("utf-8"),
                "mime_type": detect_image_mime(raw),
            }
            for raw in image_bytes_list
        ),
    ]

    client = genai.Client(
        api_key=api_key,
        http_options=types.HttpOptions(
            retry_options=types.HttpRetryOptions(attempts=1),
            timeout=180_000,
        ),
    )
    t0 = time.perf_counter()
    interaction = client.interactions.create(
        model=BANANA_MODEL,
        input=inputs,
        response_format={
            "type": "image",
            "aspect_ratio": ratio,
            "image_size": size,
        },
    )
    elapsed_ms = round((time.perf_counter() - t0) * 1000)

    out_obj = getattr(interaction, "output_image", None)
    out_data = getattr(out_obj, "data", None) if out_obj is not None else None
    if not out_data:
        raise RuntimeError(
            f"FAIL: {label} ({BANANA_MODEL}) returned no output_image.data "
            f"(id={getattr(interaction, 'id', None)})"
        )
    return base64.b64decode(out_data), elapsed_ms


def _pass_models(backend: str) -> tuple[str, str]:
    if backend == "hybrid":
        return BANANA_MODEL, AGNES_MODEL
    if backend == "banana":
        return BANANA_MODEL, BANANA_MODEL
    return AGNES_MODEL, AGNES_MODEL


def estimate_run_cost(
    backend: str,
    frame_count: int,
    size: str,
    *,
    white_only: bool = False,
) -> tuple[int, int, float]:
    """Compute API call counts and list-price USD estimate for ``backend``.

    Args:
        backend: One of ``"hybrid"``, ``"banana"``, or ``"agnes"``.
        frame_count: Number of frames scheduled for editing.
        size: Resolution tier (``"1K"`` or ``"2K"``).
        white_only: When ``True``, count Pass A calls only.

    Returns:
        Tuple of ``(banana_calls, agnes_calls, estimated_usd)``.
    """
    if white_only:
        b_calls = frame_count if backend in ("hybrid", "banana") else 0
        a_calls = frame_count if backend == "agnes" else 0
    elif backend == "hybrid":
        b_calls, a_calls = frame_count, frame_count
    elif backend == "banana":
        b_calls, a_calls = frame_count * 2, 0
    else:
        b_calls, a_calls = 0, frame_count * 2

    est_usd = b_calls * BANANA_COST_USD[size] + a_calls * AGNES_COST_USD.get(
        size, 0.010
    )
    return b_calls, a_calls, round(est_usd, 4)


def _load_credentials(
    backend: str,
    work_root: Path,
    *,
    white_only: bool = False,
) -> ApiCredentials:
    need_gemini = backend in ("hybrid", "banana")
    need_agnes = (
        (backend == "agnes") if white_only else (backend in ("hybrid", "agnes"))
    )
    gemini_key = load_gemini_api_key(work_root) if need_gemini else None
    agnes_key = load_agnes_api_key(work_root) if need_agnes else None
    return ApiCredentials(gemini_key=gemini_key, agnes_key=agnes_key)


def _dispatch_edit_call(
    model_name: str,
    creds: ApiCredentials,
    images: list[bytes],
    *,
    prompt: str,
    options: tuple[str, str, str],
) -> tuple[bytes, int]:
    if model_name == BANANA_MODEL:
        if not creds.gemini_key:
            raise ValueError("FAIL: Missing GEMINI_API_KEY for Banana call.")
        return call_banana_multi_edit(creds.gemini_key, images, prompt, options=options)

    if not creds.agnes_key:
        raise ValueError("FAIL: Missing AGNES_API_KEY for Agnes call.")
    return call_agnes_multi_edit(creds.agnes_key, images, prompt, options=options)


def _resolve_states(
    source_dir: Path,
    states_arg: list[str] | None,
    *,
    all_states: bool,
) -> list[str]:
    if all_states:
        found = sorted(p.name for p in source_dir.iterdir() if p.is_dir())
        if not found:
            raise FileNotFoundError(
                f"FAIL: No state subdirectories found in {source_dir}"
            )
        return found

    if not states_arg:
        raise ValueError("FAIL: Specify at least one --state or pass --all-states.")

    resolved: list[str] = []
    for entry in states_arg:
        for item in entry.split(","):
            name = item.strip()
            if name and name not in resolved:
                resolved.append(name)
    if not resolved:
        raise ValueError("FAIL: No valid state names parsed from --state.")
    return resolved


def collect_frame_jobs(
    source_dir: Path,
    output_dir: Path,
    edits_root: Path,
    *,
    states: list[str],
    frame_filter: set[str] | None = None,
) -> list[FrameJob]:
    """Discover all frames for the requested states and mark selected edits.

    Args:
        source_dir: Root directory containing per-state PNG folders.
        output_dir: Destination root directory for merged output frames.
        edits_root: Root directory for intermediate white/black/alpha files.
        states: Ordered list of state directory names to process.
        frame_filter: Optional set of frame stems to edit (all when ``None``).

    Returns:
        Ordered list of ``FrameJob`` records.

    Raises:
        FileNotFoundError: If a state directory or PNG frames are missing.
        ValueError: If ``frame_filter`` matches zero frames in a state.
    """
    jobs: list[FrameJob] = []
    for state in states:
        state_src = source_dir / state
        if not state_src.is_dir():
            raise FileNotFoundError(f"FAIL: Missing state directory: {state_src}")

        pngs = sorted(state_src.glob("*.png"), key=natural_frame_key)
        if not pngs:
            raise FileNotFoundError(f"FAIL: No PNG frames found in {state_src}")

        matched_any = False
        for src in pngs:
            is_selected = frame_filter is None or src.stem in frame_filter
            matched_any = matched_any or is_selected
            with Image.open(src) as im:
                size = im.size
            jobs.append(
                FrameJob(
                    state=state,
                    src_path=src,
                    dst_path=output_dir / state / src.name,
                    edit_dir=edits_root / state,
                    target_size=size,
                    selected=is_selected,
                )
            )
        if not matched_any:
            raise ValueError(
                f"FAIL: --frames {sorted(frame_filter or set())} matched zero "
                f"frames in {state_src}"
            )
    return jobs


def attach_paired_refs(jobs: list[FrameJob], ref_dir: Path) -> list[FrameJob]:
    """Pair each job with its index-matched reference PNG under ``ref_dir``.

    Frames within each state are matched in ``natural_frame_key`` order so
    ``f1.png..fN.png`` pairs cleanly with ``1.png..N.png``.

    Args:
        jobs: Ordered list of discovered ``FrameJob`` records.
        ref_dir: Root directory containing per-state reference PNG folders.

    Returns:
        Updated list of ``FrameJob`` records with ``paired_ref_path`` set.

    Raises:
        FileNotFoundError: If a state folder or reference PNGs are missing.
        ValueError: If reference frame count does not match source frame count.
    """
    if not ref_dir.is_dir():
        raise FileNotFoundError(f"FAIL: Reference directory not found: {ref_dir}")

    refs_by_state: dict[str, list[Path]] = {}
    for state in dict.fromkeys(j.state for j in jobs):
        state_ref_dir = ref_dir / state
        if not state_ref_dir.is_dir():
            raise FileNotFoundError(
                f"FAIL: Missing reference state directory: {state_ref_dir}"
            )
        ref_pngs = sorted(state_ref_dir.glob("*.png"), key=natural_frame_key)
        state_jobs = [j for j in jobs if j.state == state]
        if len(ref_pngs) != len(state_jobs):
            raise ValueError(
                f"FAIL: Reference frame count mismatch in {state}: "
                f"{len(ref_pngs)} ref PNG(s) vs {len(state_jobs)} source PNG(s)"
            )
        refs_by_state[state] = ref_pngs

    state_idx: dict[str, int] = {}
    paired: list[FrameJob] = []
    for job in jobs:
        idx = state_idx.get(job.state, 0)
        state_idx[job.state] = idx + 1
        paired.append(
            FrameJob(
                state=job.state,
                src_path=job.src_path,
                dst_path=job.dst_path,
                edit_dir=job.edit_dir,
                target_size=job.target_size,
                selected=job.selected,
                paired_ref_path=refs_by_state[job.state][idx],
            )
        )
    return paired


def _matte_and_clamp(
    white_out: Path,
    black_out: Path,
    job: FrameJob,
    *,
    lut: np.ndarray,
) -> None:
    name = job.src_path.name
    raw_alpha_out = job.edit_dir / "raw_alpha" / name
    resized_out = job.edit_dir / "resized" / name
    raw_alpha_out.parent.mkdir(parents=True, exist_ok=True)
    aligned_w, aligned_b = _align_matte_pair(
        white_out, black_out, job.edit_dir / "aligned"
    )
    extract_alpha_two_pass(aligned_w, aligned_b, raw_alpha_out)
    resize_rgba_exact(raw_alpha_out, resized_out, job.target_size)
    snapped_zero, snapped_solid, mid_glow = clamp_image(
        resized_out,
        job.dst_path,
        lut,
        zero_rgb_when_transparent=True,
    )
    print(
        f"  [clamp] {job.state}/{name} {job.target_size[0]}x{job.target_size[1]} "
        f"(a->0: {snapped_zero}, a->255: {snapped_solid}, mid: {mid_glow})"
    )


def _process_single_job(
    creds: ApiCredentials,
    job: FrameJob,
    *,
    ref_bytes: list[bytes],
    lut: np.ndarray,
    config: EditConfig,
) -> bool:
    if config.skip_existing and job.dst_path.is_file():
        print(f"  [skip] {job.state}/{job.src_path.name} (already exists)")
        return False

    if not job.selected:
        if job.src_path.resolve() != job.dst_path.resolve():
            job.dst_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(job.src_path, job.dst_path)
        print(f"  [copy] {job.state}/{job.src_path.name} -> {job.dst_path}")
        return False

    name = job.src_path.name
    pass_a_model, pass_b_model = _pass_models(config.backend)
    white_out = job.edit_dir / "white" / name
    black_out = job.edit_dir / "black" / name

    pass_a_images = [flatten_rgba_to_png_bytes(job.src_path)]
    if job.paired_ref_path is not None:
        pass_a_images.append(flatten_rgba_to_png_bytes(job.paired_ref_path))
    pass_a_images.extend(ref_bytes)

    white_bytes, w_ms = _dispatch_edit_call(
        pass_a_model,
        creds,
        pass_a_images,
        prompt=config.white_prompt,
        options=(config.size, config.ratio, f"{job.state}/{name} WHITE"),
    )
    _atomic_write_bytes(white_out, white_bytes)
    print(
        f"  [white:{pass_a_model}] {job.state}/{name} ({len(white_bytes):,}B, {w_ms}ms)"
    )

    if config.white_only:
        _atomic_write_bytes(job.dst_path, white_bytes)
        print(f"  [proof-white] {job.state}/{name} -> {job.dst_path}")
        return True

    black_bytes, b_ms = _dispatch_edit_call(
        pass_b_model,
        creds,
        [white_bytes],
        prompt=BLACK_PROMPT,
        options=(config.size, config.ratio, f"{job.state}/{name} BLACK"),
    )
    _atomic_write_bytes(black_out, black_bytes)
    print(
        f"  [black:{pass_b_model}] {job.state}/{name} ({len(black_bytes):,}B, {b_ms}ms)"
    )
    _matte_and_clamp(white_out, black_out, job, lut=lut)
    return True


def _print_dry_run(
    jobs: list[FrameJob],
    config: EditConfig,
    *,
    source_dir: Path,
    output_dir: Path,
) -> None:
    skipped = [
        j for j in jobs if j.selected and config.skip_existing and j.dst_path.is_file()
    ]
    selected = [j for j in jobs if j.selected and j not in skipped]
    copied = [j for j in jobs if not j.selected]
    states = list(dict.fromkeys(j.state for j in jobs))
    pass_a_model, pass_b_model = _pass_models(config.backend)
    b_calls, a_calls, est_usd = estimate_run_cost(
        config.backend, len(selected), config.size, white_only=config.white_only
    )
    mode_label = (
        "White-Only Proof (Pass A Only)"
        if config.white_only
        else "Frame Edit + B&W Matte + Alpha Clamp"
    )
    print(f"[DRY RUN] {mode_label}")
    print(f"  backend       : {config.backend}")
    print(f"  pass A model  : {pass_a_model}")
    print(
        "  pass B model  : (skipped: --white-only)"
        if config.white_only
        else f"  pass B model  : {pass_b_model}"
    )
    print(f"  size / ratio  : {config.size} / {config.ratio}")
    if not config.white_only:
        print(
            f"  alpha clamp   : low={config.low}, high={config.high}, gamma={config.gamma}"
        )
    print(f"  source dir    : {source_dir}")
    if config.ref_dir is not None:
        print(f"  ref dir       : {config.ref_dir}")
    print(f"  output dir    : {output_dir}")
    print(f"  states ({len(states)})    : {', '.join(states)}")
    print(
        f"  frames to edit: {len(selected)} "
        f"(skip existing: {len(skipped)}, copy untouched: {len(copied)})"
    )
    print(
        f"  api calls     : {b_calls + a_calls} "
        f"(banana={b_calls}, agnes={a_calls}, est_list_usd=${est_usd:.4f})"
    )
    if config.ref_paths:
        print(f"  references    : {', '.join(str(p) for p in config.ref_paths)}")
    print(f"  pass A prompt : {config.white_prompt}")
    if not config.white_only:
        print(f"  pass B prompt : {BLACK_PROMPT}")
    for job in selected:
        w, h = job.target_size
        ref_note = (
            f" [ref={job.paired_ref_path.parent.name}/{job.paired_ref_path.name}]"
            if job.paired_ref_path is not None
            else ""
        )
        print(
            f"    EDIT {job.state}/{job.src_path.name} ({w}x{h}){ref_note} -> {job.dst_path}"
        )


def _rebuild_state_previews(
    jobs: list[FrameJob],
    previews_root: Path,
    config: EditConfig,
) -> None:
    spec = PreviewSpec(cell_w=config.cell_w, cell_h=config.cell_h, fps=config.fps)
    suffix = "white_proof" if config.white_only else "cleaned"
    states = list(dict.fromkeys(j.state for j in jobs))
    for state in states:
        state_paths = [j.dst_path for j in jobs if j.state == state]
        gif_path = previews_root / "gif" / f"{state}_{suffix}.gif"
        strip_path = previews_root / "png" / f"{state}_{suffix}_strip.png"
        build_strip_and_gif(state_paths, strip_path, gif_path, spec=spec)
        print(f"  [preview] {gif_path} & {strip_path}")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for frame editing.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    default_work = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description=(
            "Run Banana/Agnes frame edit + B&W difference matting + "
            "alpha clamping on exported skin frames."
        )
    )
    parser.add_argument("--skin", required=True, help="Skin ID (e.g. cybernetic).")
    parser.add_argument(
        "--backend",
        choices=BACKENDS,
        default="hybrid",
        help=(
            "Model backend: 'hybrid' (default: Banana Pass A + Agnes Pass B), "
            "'banana' (Nano Banana 2.1 both passes), or 'agnes' (Agnes both passes)."
        ),
    )
    parser.add_argument(
        "--state",
        action="append",
        help="State name(s) to process (repeatable or comma-separated).",
    )
    parser.add_argument(
        "--all-states",
        action="store_true",
        help="Process every state subdirectory under --source-dir.",
    )
    parser.add_argument(
        "--frames",
        help="Optional comma-separated frame stems to edit (e.g. '1,3').",
    )
    parser.add_argument(
        "--prompt",
        help="Optional custom edit prompt for Pass A (pure white backdrop enforced).",
    )
    parser.add_argument(
        "--ref",
        action="append",
        type=Path,
        default=[],
        help="Optional global reference image path(s) passed to Pass A.",
    )
    parser.add_argument(
        "--ref-dir",
        type=Path,
        help=(
            "Optional per-state reference directory paired 1:1 by frame index as "
            "Image 2 (e.g. exports_cleaned paired with key_color/alphas)."
        ),
    )
    parser.add_argument(
        "--white-only",
        action="store_true",
        help=(
            "Run Pass A (#FFFFFF) only and write white-background proof PNGs "
            "(skips Pass B, B&W matting, resize, and alpha clamping)."
        ),
    )
    parser.add_argument(
        "--source-dir",
        type=Path,
        help="Source frames root (default: work/src_skin/<skin>/exports).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        help="Output frames root (default: work/ab_tests/<skin>/edits_out).",
    )
    parser.add_argument(
        "--in-place",
        action="store_true",
        help="Write edited frames directly back into --source-dir.",
    )
    parser.add_argument(
        "--work-root",
        type=Path,
        default=default_work,
        help=f"Work root directory (default: {default_work}).",
    )
    parser.add_argument("--size", choices=("1K", "2K"), default="1K")
    parser.add_argument("--ratio", default="9:16")
    parser.add_argument("--low", type=int, default=38)
    parser.add_argument("--high", type=int, default=204)
    parser.add_argument("--gamma", type=float, default=1.0)
    parser.add_argument("--delay", type=float, default=0.5)
    parser.add_argument("--fps", type=int, default=6)
    parser.add_argument(
        "--skip-existing",
        action="store_true",
        help="Skip selected frames whose output PNG already exists (resume after halt).",
    )
    parser.add_argument("--skip-previews", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Run selective or full-state frame editing, B&W matting, and alpha clamping.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (``0`` on success).
    """
    args = parse_args(argv)
    skin_root = args.work_root / "src_skin" / args.skin
    ab_root = args.work_root / "ab_tests" / args.skin
    source_dir = args.source_dir or (skin_root / "exports")
    if args.white_only:
        print(
            "NOTE: --white-only produces visual proofing PNGs only. "
            "Re-run full two-pass B&W matting before promoting any frame to exports/staged."
        )
    output_dir = (
        source_dir if args.in_place else (args.output_dir or (ab_root / "edits_out"))
    )
    edits_root = ab_root / "edits_work"

    if not source_dir.is_dir():
        raise FileNotFoundError(f"FAIL: Source directory not found: {source_dir}")

    ref_paths = tuple(args.ref)
    for ref in ref_paths:
        if not ref.is_file():
            raise FileNotFoundError(f"FAIL: Reference image not found: {ref}")

    states = _resolve_states(source_dir, args.state, all_states=args.all_states)
    frame_filter = parse_frame_filter(args.frames)
    total_refs = len(ref_paths) + (1 if args.ref_dir is not None else 0)
    config = EditConfig(
        backend=args.backend,
        size=args.size,
        ratio=args.ratio,
        low=args.low,
        high=args.high,
        gamma=args.gamma,
        delay=args.delay,
        fps=args.fps,
        white_prompt=build_white_edit_prompt(args.prompt, ref_count=total_refs),
        ref_paths=ref_paths,
        ref_dir=args.ref_dir,
        white_only=args.white_only,
        in_place=args.in_place,
        skip_existing=args.skip_existing,
        skip_previews=args.skip_previews,
    )
    jobs = collect_frame_jobs(
        source_dir,
        output_dir,
        edits_root,
        states=states,
        frame_filter=frame_filter,
    )
    if config.ref_dir is not None:
        jobs = attach_paired_refs(jobs, config.ref_dir)

    if args.dry_run:
        _print_dry_run(jobs, config, source_dir=source_dir, output_dir=output_dir)
        return 0

    creds = _load_credentials(
        config.backend, args.work_root, white_only=config.white_only
    )
    lut = build_alpha_lut(config.low, config.high, config.gamma)
    ref_bytes = [flatten_rgba_to_png_bytes(ref) for ref in config.ref_paths]

    pending_count = sum(
        1
        for j in jobs
        if j.selected and not (config.skip_existing and j.dst_path.is_file())
    )
    pass_a_model, pass_b_model = _pass_models(config.backend)
    pass_note = (
        f"A={pass_a_model}, white-only"
        if config.white_only
        else f"A={pass_a_model}, B={pass_b_model}"
    )
    print(
        f"Editing {pending_count}/{len(jobs)} frame(s) across {len(states)} state(s) "
        f"[backend={config.backend}: {pass_note}]..."
    )
    for idx, job in enumerate(jobs):
        did_edit = _process_single_job(
            creds, job, ref_bytes=ref_bytes, lut=lut, config=config
        )
        if did_edit and idx + 1 < len(jobs) and config.delay > 0:
            time.sleep(config.delay)

    if not config.skip_previews:
        _rebuild_state_previews(jobs, ab_root / "previews", config)

    print(f"OK: Frame edit complete -> {output_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
