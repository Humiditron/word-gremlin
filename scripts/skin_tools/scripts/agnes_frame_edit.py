#!/usr/bin/env python3
"""Edit and clean exported skin frames via Agnes B&W matting and alpha clamping.

Supports selective or full-state tonal/edge cleanup on RGBA sprite frames
(for example ``work/src_skin/<skin>/assets/exports/<state>/1..N.png``):
  1. Flattens RGBA source frames onto solid ``#FFFFFF`` before sending to Agnes.
  2. Runs Pass A (optional edit/cleanup prompt + ``#FFFFFF`` background) and
     Pass B (``#000000`` background from Pass A output) via Agnes 2.5 Flash.
  3. Extracts straight RGBA via ``extract.extract_alpha_two_pass``.
  4. Resizes with premultiplied-alpha LANCZOS back to exact source dimensions.
  5. Clamps alpha via ``alpha_clamp`` (default ``low=38, high=204, gamma=1.0``).
  6. Writes non-destructively to an output tree and updates GIF/strip previews.
"""

__all__ = [
    "DEFAULT_CLEANUP_PROMPT",
    "EditConfig",
    "FrameJob",
    "build_white_edit_prompt",
    "call_agnes_multi_edit",
    "collect_frame_jobs",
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
from PIL import Image

_NUM_RE = re.compile(r"(\d+)")

DEFAULT_CLEANUP_PROMPT = (
    "Clean up tonal consistency, sharpen dark cel-shaded ink outlines and edges, "
    "and remove resize aliasing or edge fringe. Make the background solid pure "
    "white hex 0xFFFFFF. Keep every detail of the character's pose, expression, "
    "silhouette, framing, alignment, and color palette completely identical."
)


@dataclass(frozen=True, slots=True)
class EditConfig:
    """Configuration bundle for Agnes frame editing and alpha clamping."""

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
    in_place: bool = False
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


def build_white_edit_prompt(user_prompt: str | None) -> str:
    """Build the Pass A Agnes prompt while guaranteeing a ``#FFFFFF`` backdrop.

    Args:
        user_prompt: Optional user edit instruction. When ``None`` or blank,
            returns ``DEFAULT_CLEANUP_PROMPT``.

    Returns:
        Pass A prompt string enforcing a pure white ``0xFFFFFF`` background.
    """
    cleaned = (user_prompt or "").strip()
    if not cleaned:
        return DEFAULT_CLEANUP_PROMPT

    lower = cleaned.lower()
    if "0xffffff" in lower or "#ffffff" in lower:
        return cleaned

    return (
        f"{cleaned} Make the background solid pure white hex 0xFFFFFF. "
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
        Encoded RGB PNG bytes safe to send to Agnes.
    """
    with Image.open(src_path) as im:
        rgba = im.convert("RGBA")
        backdrop = Image.new("RGBA", rgba.size, (*bg_rgb, 255))
        composited = Image.alpha_composite(backdrop, rgba).convert("RGB")
        buf = io.BytesIO()
        composited.save(buf, format="PNG", optimize=True)
        return buf.getvalue()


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
        edits_root: Root directory for intermediate Agnes white/black/alpha files.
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


def _process_single_job(
    api_key: str,
    job: FrameJob,
    *,
    ref_bytes: list[bytes],
    lut: np.ndarray,
    config: EditConfig,
) -> None:
    if not job.selected:
        if job.src_path.resolve() != job.dst_path.resolve():
            job.dst_path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(job.src_path, job.dst_path)
        print(f"  [copy] {job.state}/{job.src_path.name} -> {job.dst_path}")
        return

    name = job.src_path.name
    white_out = job.edit_dir / "white" / name
    black_out = job.edit_dir / "black" / name
    raw_alpha_out = job.edit_dir / "raw_alpha" / name
    resized_out = job.edit_dir / "resized" / name

    flat_bytes = flatten_rgba_to_png_bytes(job.src_path)
    white_bytes, w_ms = call_agnes_multi_edit(
        api_key,
        [flat_bytes, *ref_bytes],
        config.white_prompt,
        options=(config.size, config.ratio, f"{job.state}/{name} WHITE"),
    )
    _atomic_write_bytes(white_out, white_bytes)
    print(f"  [white] {job.state}/{name} ({len(white_bytes):,}B, {w_ms}ms)")

    black_bytes, b_ms = call_agnes_multi_edit(
        api_key,
        [white_bytes],
        BLACK_PROMPT,
        options=(config.size, config.ratio, f"{job.state}/{name} BLACK"),
    )
    _atomic_write_bytes(black_out, black_bytes)
    print(f"  [black] {job.state}/{name} ({len(black_bytes):,}B, {b_ms}ms)")

    raw_alpha_out.parent.mkdir(parents=True, exist_ok=True)
    extract_alpha_two_pass(white_out, black_out, raw_alpha_out)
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


def _print_dry_run(
    jobs: list[FrameJob],
    config: EditConfig,
    *,
    source_dir: Path,
    output_dir: Path,
) -> None:
    selected = [j for j in jobs if j.selected]
    copied = [j for j in jobs if not j.selected]
    states = list(dict.fromkeys(j.state for j in jobs))
    print("[DRY RUN] Agnes Frame Edit + B&W Matte + Alpha Clamp")
    print(f"  model         : {AGNES_MODEL}")
    print(f"  endpoint      : {AGNES_ENDPOINT}")
    print(f"  size / ratio  : {config.size} / {config.ratio}")
    print(
        f"  alpha clamp   : low={config.low}, high={config.high}, gamma={config.gamma}"
    )
    print(f"  source dir    : {source_dir}")
    print(f"  output dir    : {output_dir}")
    print(f"  states ({len(states)})    : {', '.join(states)}")
    print(f"  frames to edit: {len(selected)} (copy untouched: {len(copied)})")
    print(f"  api calls     : {len(selected) * 2} (2 passes per edited frame)")
    if config.ref_paths:
        print(f"  references    : {', '.join(str(p) for p in config.ref_paths)}")
    print(f"  pass A prompt : {config.white_prompt}")
    print(f"  pass B prompt : {BLACK_PROMPT}")
    for job in selected:
        w, h = job.target_size
        print(f"    EDIT {job.state}/{job.src_path.name} ({w}x{h}) -> {job.dst_path}")


def _rebuild_state_previews(
    jobs: list[FrameJob],
    previews_root: Path,
    config: EditConfig,
) -> None:
    spec = PreviewSpec(cell_w=config.cell_w, cell_h=config.cell_h, fps=config.fps)
    states = list(dict.fromkeys(j.state for j in jobs))
    for state in states:
        state_paths = [j.dst_path for j in jobs if j.state == state]
        gif_path = previews_root / "gif" / f"{state}_cleaned.gif"
        strip_path = previews_root / "png" / f"{state}_cleaned_strip.png"
        build_strip_and_gif(state_paths, strip_path, gif_path, spec=spec)
        print(f"  [preview] {gif_path} & {strip_path}")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for Agnes frame editing.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    default_work = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description=(
            "Run Agnes 2.5 Flash tonal/edge edit + B&W difference matting + "
            "alpha clamping on exported skin frames."
        )
    )
    parser.add_argument("--skin", required=True, help="Skin ID (e.g. cybernetic).")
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
        help="Optional reference image path(s) passed to Agnes Pass A.",
    )
    parser.add_argument(
        "--source-dir",
        type=Path,
        help="Source frames root (default: work/src_skin/<skin>/assets/exports).",
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        help="Output frames root (default: work/src_skin/<skin>/assets/exports_cleaned).",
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
    parser.add_argument("--skip-previews", action="store_true")
    parser.add_argument("--dry-run", action="store_true")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Run selective or full-state Agnes frame editing and alpha clamping.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (``0`` on success).
    """
    args = parse_args(argv)
    skin_root = args.work_root / "src_skin" / args.skin
    source_dir = args.source_dir or (skin_root / "assets" / "exports")
    output_dir = (
        source_dir
        if args.in_place
        else (args.output_dir or (skin_root / "assets" / "exports_cleaned"))
    )
    edits_root = skin_root / "assets" / "edits"

    if not source_dir.is_dir():
        raise FileNotFoundError(f"FAIL: Source directory not found: {source_dir}")

    ref_paths = tuple(args.ref)
    for ref in ref_paths:
        if not ref.is_file():
            raise FileNotFoundError(f"FAIL: Reference image not found: {ref}")

    states = _resolve_states(source_dir, args.state, all_states=args.all_states)
    frame_filter = parse_frame_filter(args.frames)
    config = EditConfig(
        size=args.size,
        ratio=args.ratio,
        low=args.low,
        high=args.high,
        gamma=args.gamma,
        delay=args.delay,
        fps=args.fps,
        white_prompt=build_white_edit_prompt(args.prompt),
        ref_paths=ref_paths,
        in_place=args.in_place,
        skip_previews=args.skip_previews,
    )
    jobs = collect_frame_jobs(
        source_dir,
        output_dir,
        edits_root,
        states=states,
        frame_filter=frame_filter,
    )

    if args.dry_run:
        _print_dry_run(jobs, config, source_dir=source_dir, output_dir=output_dir)
        return 0

    api_key = load_agnes_api_key(args.work_root)
    lut = build_alpha_lut(config.low, config.high, config.gamma)
    ref_bytes = [flatten_rgba_to_png_bytes(ref) for ref in config.ref_paths]

    selected_count = sum(1 for j in jobs if j.selected)
    print(
        f"Editing {selected_count}/{len(jobs)} frame(s) across {len(states)} state(s) "
        f"using {AGNES_MODEL}..."
    )
    for idx, job in enumerate(jobs):
        _process_single_job(api_key, job, ref_bytes=ref_bytes, lut=lut, config=config)
        if job.selected and idx + 1 < len(jobs) and config.delay > 0:
            time.sleep(config.delay)

    if not config.skip_previews:
        _rebuild_state_previews(jobs, skin_root / "assets" / "previews", config)

    print(f"OK: Frame edit complete -> {output_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
