#!/usr/bin/env python3
"""Run Agnes 2.5 Flash B&W matting, extract alpha, and build GIF/strip previews."""

__all__ = [
    "AGNES_ENDPOINT",
    "AGNES_MODEL",
    "BLACK_PROMPT",
    "WHITE_PROMPT",
    "AgnesImageItem",
    "AgnesImageResponse",
    "PreviewSpec",
    "build_strip_and_gif",
    "call_agnes_edit",
    "detect_mime",
    "load_agnes_api_key",
    "main",
    "parse_agnes_image_payload",
    "parse_args",
    "rgba_to_gif_frame",
]

import argparse
import base64
import json
import os
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from extract import extract_alpha_two_pass
from PIL import Image
from pydantic import BaseModel, ConfigDict, Field, ValidationError

AGNES_ENDPOINT = "https://apihub.agnes-ai.com/v1/images/generations"
AGNES_MODEL = "agnes-image-2.5-flash"

WHITE_PROMPT = (
    "please make the background solid white hex 0xFFFFFF. Keep every pixel, pose, "
    "expression, open eyes, cel-shaded ink outlines, palette, shading, lighting, "
    "framing, and alignment of the character and all details completely identical."
)

BLACK_PROMPT = (
    "please make the background solid black hex 0x000000. Keep every pixel, pose, "
    "expression, open eyes, cel-shaded ink outlines, palette, shading, lighting, "
    "framing, and alignment of the character and all details completely identical."
)


@dataclass(frozen=True, slots=True)
class PreviewSpec:
    """Sizing and frame-rate options for preview strips and GIFs."""

    cell_w: int = 180
    cell_h: int = 320
    fps: int = 6


class AgnesImageItem(BaseModel):
    """Single image item returned by the Agnes image generation endpoint."""

    model_config = ConfigDict(frozen=True)

    b64_json: str | None = None
    url: str | None = None


class AgnesImageResponse(BaseModel):
    """Validated top-level response payload from the Agnes image endpoint."""

    model_config = ConfigDict(frozen=True)

    data: list[AgnesImageItem] = Field(default_factory=list)


def parse_agnes_image_payload(body: str, *, label: str) -> bytes:
    """Validate an Agnes JSON response and decode or fetch its image bytes.

    Args:
        body: Raw UTF-8 JSON response body from the Agnes endpoint.
        label: Short label included in error diagnostics.

    Returns:
        Decoded raw image bytes.

    Raises:
        RuntimeError: If JSON validation fails, fields are missing, or URL scheme is unsupported.
    """
    try:
        parsed = AgnesImageResponse.model_validate_json(body)
    except ValidationError as exc:
        raise RuntimeError(
            f"FAIL: {label} returned malformed JSON payload: {body[:400]}"
        ) from exc

    if not parsed.data:
        raise RuntimeError(f"FAIL: {label} returned empty data array: {body[:400]}")

    item = parsed.data[0]
    if item.b64_json:
        return base64.b64decode(item.b64_json)
    if item.url:
        if not item.url.startswith(("https://", "http://")):
            raise RuntimeError(
                f"FAIL: {label} returned unsupported URL scheme: {item.url}"
            )
        with urllib.request.urlopen(item.url, timeout=120) as dl:
            return dl.read()
    raise RuntimeError(f"FAIL: {label} missing b64_json and url: {body[:400]}")


def _atomic_write_bytes(dst: Path, data: bytes) -> None:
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


def load_agnes_api_key(work_root: Path) -> str:
    """Load ``AGNES_API_KEY`` strictly from ``work_root/.env`` (never ``os.environ``).

    Args:
        work_root: Base ``work/`` directory containing the ``.env`` file.

    Returns:
        Non-empty API key string.

    Raises:
        FileNotFoundError: If ``work_root/.env`` is missing.
        ValueError: If ``AGNES_API_KEY`` is missing or empty in ``.env``.
    """
    env_path = work_root / ".env"
    if not env_path.is_file():
        raise FileNotFoundError(
            f"FAIL: {env_path} not found (keys are loaded strictly from work/.env)."
        )

    for raw_line in env_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export ") :].strip()
        if "=" not in line:
            continue
        key, val = line.split("=", 1)
        if key.strip() == "AGNES_API_KEY":
            cleaned = val.strip().strip('"').strip("'").strip()
            if cleaned:
                return cleaned

    raise ValueError(f"FAIL: AGNES_API_KEY missing or empty in {env_path}.")


def detect_mime(raw: bytes) -> str:
    """Detect JPEG or PNG MIME type from magic bytes.

    Args:
        raw: Encoded image bytes.

    Returns:
        MIME type string (defaults to ``"image/png"``).
    """
    if raw.startswith(b"\xff\xd8"):
        return "image/jpeg"
    return "image/png"


def call_agnes_edit(
    api_key: str,
    input_bytes: bytes,
    prompt: str,
    *,
    options: tuple[str, str, str],
) -> tuple[bytes, int]:
    """Send an image background-edit request to Agnes 2.5 Flash.

    Args:
        api_key: Agnes API bearer token.
        input_bytes: Source image bytes.
        prompt: Editing prompt string.
        options: Tuple of ``(size, ratio, label)`` request settings.

    Returns:
        Tuple of ``(output_image_bytes, elapsed_ms)``.

    Raises:
        RuntimeError: On HTTP failure, unsupported URL scheme, or missing output.
    """
    size, ratio, label = options
    mime = detect_mime(input_bytes)
    data_uri = f"data:{mime};base64,{base64.b64encode(input_bytes).decode('utf-8')}"
    payload = json.dumps(
        {
            "model": AGNES_MODEL,
            "prompt": prompt,
            "size": size,
            "n": 1,
            "extra_body": {"ratio": ratio, "image": [data_uri]},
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

    out_bytes = parse_agnes_image_payload(body, label=label)
    elapsed_ms = round((time.perf_counter() - t0) * 1000)
    return out_bytes, elapsed_ms


def rgba_to_gif_frame(frame: Image.Image) -> Image.Image:
    """Quantize an RGBA frame to 255 colors with index 255 reserved transparent.

    Args:
        frame: Source PIL RGBA image.

    Returns:
        Palette-mode PIL image suitable for transparent GIF output.
    """
    rgba = frame.convert("RGBA")
    arr = np.asarray(rgba, dtype=np.uint8)
    transparent_mask = arr[..., 3] < 64

    rgb_img = Image.fromarray(arr[..., :3], mode="RGB")
    quantized = rgb_img.quantize(
        colors=255, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE
    )

    raw_pal = quantized.getpalette() or []
    if len(raw_pal) < 256 * 3:
        raw_pal = raw_pal + [0] * (256 * 3 - len(raw_pal))
    else:
        raw_pal = raw_pal[: 256 * 3]
    raw_pal[255 * 3 : 255 * 3 + 3] = [0, 0, 0]

    idx_arr = np.asarray(quantized, dtype=np.uint8).copy()
    idx_arr[transparent_mask] = 255

    pal_img = Image.fromarray(idx_arr, mode="P")
    pal_img.putpalette(raw_pal)
    pal_img.info["transparency"] = 255
    return pal_img


def build_strip_and_gif(
    alpha_paths: list[Path],
    strip_path: Path | None,
    gif_path: Path,
    *,
    spec: PreviewSpec | None = None,
) -> None:
    """Build a transparent preview GIF and optional horizontal glance strip PNG.

    Args:
        alpha_paths: Ordered list of extracted RGBA frame paths.
        strip_path: Optional output path for the single-row strip PNG.
        gif_path: Output path for the animated preview GIF.
        spec: Optional preview dimensions and frame rate configuration.
    """
    preview = spec or PreviewSpec()
    cells: list[Image.Image] = []
    for path in alpha_paths:
        with Image.open(path) as im:
            cells.append(
                im.convert("RGBA").resize(
                    (preview.cell_w, preview.cell_h), Image.Resampling.LANCZOS
                )
            )

    if strip_path is not None:
        strip_img = Image.new(
            "RGBA", (preview.cell_w * len(cells), preview.cell_h), (0, 0, 0, 0)
        )
        for idx, cell in enumerate(cells):
            strip_img.paste(cell, (idx * preview.cell_w, 0))
        strip_path.parent.mkdir(parents=True, exist_ok=True)
        strip_img.save(strip_path, format="PNG")

    gif_path.unlink(missing_ok=True)
    gif_path.parent.mkdir(parents=True, exist_ok=True)

    pal_frames = [rgba_to_gif_frame(cell) for cell in cells]
    delay_ms = max(20, round(1000 / max(1, preview.fps)))
    pal_frames[0].save(
        gif_path,
        format="GIF",
        save_all=True,
        append_images=pal_frames[1:],
        duration=delay_ms,
        loop=0,
        disposal=2,
        transparency=255,
    )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for the Agnes B&W matting pipeline.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    default_work_root = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description=(
            "Run Agnes 2.5 Flash B&W conversion + extract.py + clean GIF/strip preview."
        )
    )
    parser.add_argument(
        "skin_id", help="Skin identifier under work/src_skin/<skin_id>/"
    )
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--state", help="Single state under key_color/green/<state>/")
    group.add_argument(
        "--all-states",
        action="store_true",
        help="Process every state folder in key_color/green/",
    )
    parser.add_argument(
        "--size",
        choices=("1K", "2K"),
        default="1K",
        help="Agnes image size (default: 1K)",
    )
    parser.add_argument(
        "--ratio", default="9:16", help="Agnes aspect ratio (default: 9:16)"
    )
    parser.add_argument(
        "--cell-width", type=int, default=180, help="Preview cell width (default: 180)"
    )
    parser.add_argument(
        "--cell-height",
        type=int,
        default=320,
        help="Preview cell height (default: 320)",
    )
    parser.add_argument(
        "--fps", type=int, default=6, help="Preview GIF FPS (default: 6)"
    )
    parser.add_argument(
        "--no-strip",
        action="store_true",
        help="Skip saving single-row glance strip PNG (GIF only)",
    )
    parser.add_argument("--work-root", type=Path, default=default_work_root)
    parser.add_argument(
        "--skip-existing",
        action="store_true",
        help="Skip frames whose key_color/alphas/<state>/fN.png already exists (resumable)",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print confirmation details without calling API",
    )
    return parser.parse_args(argv)


def _collect_jobs(
    green_root: Path, args: argparse.Namespace
) -> tuple[list[tuple[str, list[Path]]], int]:
    if args.all_states:
        if not green_root.is_dir():
            raise FileNotFoundError(
                f"FAIL: Green frames folder not found: {green_root}"
            )
        states = sorted(p.name for p in green_root.iterdir() if p.is_dir())
        if not states:
            raise FileNotFoundError(f"FAIL: No state folders found under {green_root}")
    else:
        states = [args.state]

    jobs: list[tuple[str, list[Path]]] = []
    total_calls = 0
    for st in states:
        st_dir = green_root / st
        frames = sorted(
            st_dir.glob("f*.png"),
            key=lambda p: int(p.stem[1:]) if p.stem[1:].isdigit() else 999,
        )
        if not frames:
            raise FileNotFoundError(f"FAIL: No f*.png frames found in {st_dir}")
        total_calls += len(frames) * 2
        jobs.append((st, frames))
    return jobs, total_calls


def _process_state(
    api_key: str,
    skin_root: Path,
    state: str,
    *,
    frames: list[Path],
    args: argparse.Namespace,
) -> None:
    w_dir = skin_root / "key_color" / "white" / state
    b_dir = skin_root / "key_color" / "black" / state
    a_dir = skin_root / "key_color" / "alphas" / state
    for directory in (w_dir, b_dir, a_dir):
        if not args.skip_existing and directory.exists():
            shutil.rmtree(directory)
        directory.mkdir(parents=True, exist_ok=True)

    alpha_paths: list[Path] = []
    for fp in frames:
        a_out = a_dir / fp.name
        if args.skip_existing and a_out.is_file():
            print(f"  [{state}/{fp.name}] Skipped (existing alpha)", flush=True)
            alpha_paths.append(a_out)
            continue
        g_bytes = fp.read_bytes()
        w_bytes, w_ms = call_agnes_edit(
            api_key,
            g_bytes,
            WHITE_PROMPT,
            options=(args.size, args.ratio, f"{state}/{fp.name}_white"),
        )
        w_out = w_dir / fp.name
        _atomic_write_bytes(w_out, w_bytes)
        print(
            f"  [{state}/{fp.name}] White: {w_ms / 1000:.1f}s ({len(w_bytes)} bytes)",
            flush=True,
        )

        b_bytes, b_ms = call_agnes_edit(
            api_key,
            w_bytes,
            BLACK_PROMPT,
            options=(args.size, args.ratio, f"{state}/{fp.name}_black"),
        )
        b_out = b_dir / fp.name
        _atomic_write_bytes(b_out, b_bytes)
        print(
            f"  [{state}/{fp.name}] Black: {b_ms / 1000:.1f}s ({len(b_bytes)} bytes)",
            flush=True,
        )

        extract_alpha_two_pass(w_out, b_out, a_out)
        alpha_paths.append(a_out)

    gif_out = skin_root / "previews" / "gif" / f"{state}.gif"
    strip_out = (
        None if args.no_strip else skin_root / "previews" / "png" / f"{state}_strip.png"
    )
    spec = PreviewSpec(cell_w=args.cell_width, cell_h=args.cell_height, fps=args.fps)
    build_strip_and_gif(alpha_paths, strip_out, gif_out, spec=spec)
    extra = f" | Glance strip -> {strip_out}" if strip_out else ""
    print(f"PASS: [{state}] Preview GIF -> {gif_out}{extra}")


def _count_pending_calls(jobs: list[tuple[str, list[Path]]], alphas_root: Path) -> int:
    pending = 0
    for st, fs in jobs:
        state_dir = alphas_root / st
        for fp in fs:
            if not (state_dir / fp.name).is_file():
                pending += 2
    return pending


def main(argv: list[str] | None = None) -> int:
    """Run Agnes B&W matting across one or all states of a skin.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success).
    """
    args = parse_args(argv)
    work_root = args.work_root.resolve()
    skin_root = work_root / "src_skin" / args.skin_id
    jobs, total_calls = _collect_jobs(skin_root / "key_color" / "green", args)
    if args.skip_existing:
        pending_calls = _count_pending_calls(jobs, skin_root / "key_color" / "alphas")
    else:
        pending_calls = total_calls

    if args.dry_run:
        print(
            json.dumps(
                {
                    "dry_run": True,
                    "model": AGNES_MODEL,
                    "size": args.size,
                    "ratio": args.ratio,
                    "style": "none (raw passthrough)",
                    "skip_existing": args.skip_existing,
                    "call_count": pending_calls,
                    "total_possible_calls": total_calls,
                    "estimated_cost_usd": 0.0,
                    "states": {st: [str(p) for p in fs] for st, fs in jobs},
                    "prompts": {
                        "pass_a_white": WHITE_PROMPT,
                        "pass_b_black": BLACK_PROMPT,
                    },
                    "outputs": {
                        st: {
                            "alphas_dir": str(skin_root / "key_color" / "alphas" / st),
                            "gif": str(skin_root / "previews" / "gif" / f"{st}.gif"),
                            "strip": None
                            if args.no_strip
                            else str(
                                skin_root / "previews" / "png" / f"{st}_strip.png"
                            ),
                        }
                        for st, _ in jobs
                    },
                },
                indent=2,
            )
        )
        return 0

    api_key = load_agnes_api_key(work_root)
    for st, frames in jobs:
        _process_state(api_key, skin_root, st, frames=frames, args=args)
    return 0


if __name__ == "__main__":
    try:
        exit_code = main()
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1) from exc
    raise SystemExit(exit_code)
