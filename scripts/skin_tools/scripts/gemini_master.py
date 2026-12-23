#!/usr/bin/env python3
"""Generate a cel-shaded master (white + #00FF00 green) via Gemini Nano Banana 2.1."""

__all__ = [
    "DEFAULT_MASTER_PROMPT",
    "EST_COST_USD",
    "MODEL_ID",
    "convert_white_to_green_master",
    "detect_image_mime",
    "load_gemini_api_key",
    "main",
    "parse_args",
]

import argparse
import base64
import json
import os
import sys
import tempfile
import time
from collections import deque
from io import BytesIO
from pathlib import Path

import numpy as np
from PIL import Image

MODEL_ID = "gemini-nano-banana-2.1"
EST_COST_USD = {"1K": 0.034, "2K": 0.050, "4K": 0.113}

DEFAULT_MASTER_PROMPT = (
    "Create a high-resolution, animation-ready 2D cel-shaded game asset master "
    "character from the provided reference image for a desktop pet skin. Art style: "
    "Clean HD 2D cel-shaded anime game illustration with crisp, consistent dark ink "
    "outlines, clean 2-to-3 tone flat cel-shading with distinct color blocks, vibrant "
    "colors, bold readable facial features, zero pixelation, zero blurry airbrushing, "
    "zero photorealism, zero 3D render, zero outer glow or bloom, and zero drop "
    "shadows. Render strictly front-facing in a neutral baseline pose matching the "
    "reference subject's likeness, silhouette, hair, unobstructed symmetrical open "
    "eyes, distinct neutral mouth, outfit/armor, and all visible limbs or accessories "
    "intact. Do not add legs, feet, or unshown lower anatomy. Frame the full uncropped "
    "subject cleanly centered with clear padding on all sides against a flat, uniform "
    "solid pure white (#FFFFFF) background with no pattern, no gradient, and no "
    "checkerboard."
)


def _atomic_write_text(path: Path, content: str) -> None:
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            newline="\n",
            dir=path.parent,
            prefix=f".{path.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp:
            tmp.write(content)
            tmp_path = Path(tmp.name)
        os.replace(tmp_path, path)
    except BaseException:
        if tmp_path is not None:
            tmp_path.unlink(missing_ok=True)
        raise


def load_gemini_api_key(work_root: Path) -> str:
    """Load ``GEMINI_API_KEY`` from the environment or ``work_root/.env``.

    Args:
        work_root: Base ``work/`` directory containing an optional ``.env`` file.

    Returns:
        Non-empty API key string.

    Raises:
        FileNotFoundError: If env var is unset and ``.env`` is missing.
        ValueError: If ``GEMINI_API_KEY`` is missing or empty in ``.env``.
    """
    env_val = os.environ.get("GEMINI_API_KEY", "").strip()
    if env_val:
        return env_val

    env_path = work_root / ".env"
    if not env_path.is_file():
        raise FileNotFoundError(
            f"FAIL: GEMINI_API_KEY not set in environment and {env_path} not found."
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
        if key.strip() == "GEMINI_API_KEY":
            cleaned = val.strip().strip('"').strip("'").strip()
            if cleaned:
                return cleaned

    raise ValueError(f"FAIL: GEMINI_API_KEY missing or empty in {env_path}.")


def detect_image_mime(raw: bytes) -> str:
    """Detect PNG, JPEG, or WebP MIME type from magic bytes.

    Args:
        raw: Encoded image bytes.

    Returns:
        MIME type string.

    Raises:
        ValueError: If bytes do not match PNG, JPEG, or WebP signatures.
    """
    if raw.startswith(b"\xff\xd8"):
        return "image/jpeg"
    if raw.startswith(b"\x89PNG"):
        return "image/png"
    if raw.startswith(b"RIFF") and raw[8:12] == b"WEBP":
        return "image/webp"
    raise ValueError("FAIL: Unsupported image bytes (expected PNG, JPEG, or WebP).")


def _flood_component(
    mask: np.ndarray,
    labels: np.ndarray,
    start: tuple[int, int],
    *,
    cid: int,
) -> tuple[int, int, bool, float, float]:
    start_y, start_x = start
    h, w = mask.shape
    queue = deque([(start_y, start_x)])
    labels[start_y, start_x] = cid
    area = 0
    touches_border = False
    sum_x = 0
    sum_y = 0

    while queue:
        cy, cx = queue.popleft()
        area += 1
        sum_x += cx
        sum_y += cy
        if cy in (0, h - 1) or cx in (0, w - 1):
            touches_border = True
        for ny, nx in ((cy - 1, cx), (cy + 1, cx), (cy, cx - 1), (cy, cx + 1)):
            if 0 <= ny < h and 0 <= nx < w and mask[ny, nx] and labels[ny, nx] == 0:
                labels[ny, nx] = cid
                queue.append((ny, nx))
    return (cid, area, touches_border, sum_x / (area * w), sum_y / (area * h))


def _label_components_4conn(
    mask: np.ndarray,
) -> tuple[np.ndarray, list[tuple[int, int, bool, float, float]]]:
    h, w = mask.shape
    labels = np.zeros((h, w), dtype=np.int32)
    comps: list[tuple[int, int, bool, float, float]] = []
    cid = 0
    for y in range(h):
        for x in range(w):
            if mask[y, x] and labels[y, x] == 0:
                cid += 1
                comps.append(_flood_component(mask, labels, (y, x), cid=cid))
    return labels, comps


def convert_white_to_green_master(white_path: Path, green_path: Path) -> float:
    """Convert flat ``#FFFFFF`` background to ``#00FF00`` while protecting interiors.

    Args:
        white_path: Source white-background master PNG.
        green_path: Destination green-screen master PNG.

    Returns:
        Percentage of pixels replaced with ``#00FF00``.
    """
    with Image.open(white_path) as im:
        arr = np.asarray(im.convert("RGB"), dtype=np.uint8).copy()

    h, w, _ = arr.shape
    arr_f = arr.astype(np.float32)
    dist_w = np.linalg.norm(arr_f - 255.0, axis=-1)
    min_c = np.min(arr_f, axis=-1)
    white_mask = (dist_w < 24.0) & (min_c >= 235.0)

    labels, comps = _label_components_4conn(white_mask)
    replace_mask = np.zeros((h, w), dtype=bool)

    for cid, area, touches_border, cx_norm, cy_norm in comps:
        if touches_border:
            replace_mask |= labels == cid
            continue
        in_face = (0.35 <= cx_norm <= 0.65) and (0.09 <= cy_norm <= 0.33)
        in_chest = (0.30 <= cx_norm <= 0.70) and (0.38 <= cy_norm <= 0.62)
        if in_face or in_chest or area < 25:
            continue
        in_body = (0.14 <= cx_norm <= 0.86) and (0.33 <= cy_norm <= 0.73)
        mean_val = float(np.mean(arr_f[labels == cid]))
        if (in_body and area >= 150 and mean_val >= 253.0) or (
            not in_body and mean_val >= 249.0
        ):
            replace_mask |= labels == cid

    dilated = np.zeros_like(replace_mask)
    dilated[1:, :] |= replace_mask[:-1, :]
    dilated[:-1, :] |= replace_mask[1:, :]
    dilated[:, 1:] |= replace_mask[:, :-1]
    dilated[:, :-1] |= replace_mask[:, 1:]
    chroma_spread = np.max(arr_f, axis=-1) - np.min(arr_f, axis=-1)
    fringe_mask = dilated & (~replace_mask) & (dist_w < 60.0) & (chroma_spread < 18.0)

    final_green_mask = replace_mask | fringe_mask
    arr[final_green_mask] = np.array([0, 255, 0], dtype=np.uint8)
    green_path.parent.mkdir(parents=True, exist_ok=True)
    Image.fromarray(arr, mode="RGB").save(green_path, format="PNG")
    return float(np.mean(final_green_mask) * 100.0)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for master image generation.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    default_work_root = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description=(
            "Generate master_white.png via Gemini Nano Banana 2.1 and local "
            "master_green.png."
        )
    )
    parser.add_argument(
        "skin_id", help="Skin identifier under work/src_skin/<skin_id>/"
    )
    parser.add_argument(
        "--ref",
        action="append",
        dest="refs",
        type=Path,
        default=None,
        help="Reference image path (repeatable; default: first image in reference/)",
    )
    parser.add_argument(
        "--image-size",
        choices=("1K", "2K", "4K"),
        default="1K",
        help="Output size tier (default: 1K)",
    )
    parser.add_argument(
        "--aspect-ratio", default="9:16", help="Output aspect ratio (default: 9:16)"
    )
    parser.add_argument(
        "--prompt", default=DEFAULT_MASTER_PROMPT, help="Override master prompt"
    )
    parser.add_argument(
        "--local-green-only",
        action="store_true",
        help="Rebuild master_green.png from existing master_white.png ($0)",
    )
    parser.add_argument("--work-root", type=Path, default=default_work_root)
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print confirmation details without calling API",
    )
    return parser.parse_args(argv)


def _resolve_ref_paths(skin_root: Path, explicit_refs: list[Path] | None) -> list[Path]:
    if explicit_refs:
        for ref_path in explicit_refs:
            if not ref_path.is_file():
                raise FileNotFoundError(f"FAIL: Reference image not found: {ref_path}")
        return explicit_refs
    ref_dir = skin_root / "reference"
    allowed = (".png", ".jpg", ".jpeg", ".webp")
    candidates = (
        sorted(
            p for p in ref_dir.iterdir() if p.is_file() and p.suffix.lower() in allowed
        )
        if ref_dir.is_dir()
        else []
    )
    if not candidates:
        raise FileNotFoundError(
            f"FAIL: No reference image found in {ref_dir}; pass --ref <path>."
        )
    return [candidates[0]]


def _build_genai_inputs(prompt: str, ref_paths: list[Path]) -> list[dict[str, str]]:
    inputs: list[dict[str, str]] = [{"type": "text", "text": prompt}]
    for ref_path in ref_paths:
        ref_bytes = ref_path.read_bytes()
        inputs.append(
            {
                "type": "image",
                "data": base64.b64encode(ref_bytes).decode("utf-8"),
                "mime_type": detect_image_mime(ref_bytes),
            }
        )
    return inputs


def main(argv: list[str] | None = None) -> int:
    """Generate white and green master images for a skin.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success).
    """
    args = parse_args(argv)
    work_root = args.work_root.resolve()
    skin_root = work_root / "src_skin" / args.skin_id
    master_dir = skin_root / "masters"
    white_path = master_dir / "master_white.png"
    green_path = master_dir / "master_green.png"
    meta_path = master_dir / "master_meta.json"

    if args.local_green_only:
        if not white_path.is_file():
            raise FileNotFoundError(f"FAIL: master_white.png not found: {white_path}")
        pct_green = convert_white_to_green_master(white_path, green_path)
        print(f"PASS: Rebuilt {green_path} locally (#00FF00={pct_green:.2f}%)")
        return 0

    ref_paths = _resolve_ref_paths(skin_root, args.refs)
    if args.dry_run:
        print(
            json.dumps(
                {
                    "dry_run": True,
                    "model": MODEL_ID,
                    "call_count": 1,
                    "estimated_cost_usd": EST_COST_USD[args.image_size],
                    "aspect_ratio": args.aspect_ratio,
                    "image_size": args.image_size,
                    "ref_inputs": [str(p) for p in ref_paths],
                    "outputs": [str(white_path), str(green_path)],
                    "prompt": args.prompt,
                },
                indent=2,
            )
        )
        return 0

    api_key = load_gemini_api_key(work_root)
    from google import genai  # deferred so --dry-run stays lightweight

    inputs = _build_genai_inputs(args.prompt, ref_paths)

    master_dir.mkdir(parents=True, exist_ok=True)
    client = genai.Client(api_key=api_key)
    t0 = time.perf_counter()
    interaction = client.interactions.create(
        model=MODEL_ID,
        input=inputs,
        response_format={
            "type": "image",
            "aspect_ratio": args.aspect_ratio,
            "image_size": args.image_size,
        },
    )
    elapsed_ms = round((time.perf_counter() - t0) * 1000)

    out_obj = getattr(interaction, "output_image", None)
    out_data = getattr(out_obj, "data", None) if out_obj is not None else None
    if not out_data:
        raise RuntimeError(
            f"FAIL: {MODEL_ID} returned no output_image.data "
            f"(id={getattr(interaction, 'id', None)})"
        )

    with Image.open(BytesIO(base64.b64decode(out_data))) as im:
        im_rgb = im.convert("RGB")
        width, height = im_rgb.size
        im_rgb.save(white_path, format="PNG")
        arr_f = np.asarray(im_rgb, dtype=np.float32)

    pct_white = float(np.mean(np.linalg.norm(arr_f - 255.0, axis=-1) < 30.0) * 100.0)
    pct_green = convert_white_to_green_master(white_path, green_path)

    meta = {
        "model": MODEL_ID,
        "interaction_id": getattr(interaction, "id", None),
        "elapsed_ms": elapsed_ms,
        "width": width,
        "height": height,
        "pct_near_white": round(pct_white, 2),
        "pct_pure_green": round(pct_green, 2),
        "ref_inputs": [str(p) for p in ref_paths],
        "master_white": str(white_path),
        "master_green": str(green_path),
    }
    _atomic_write_text(meta_path, json.dumps(meta, indent=2))
    print(
        f"PASS: Wrote {white_path} and {green_path} ({width}x{height}) "
        f"in {elapsed_ms / 1000:.1f}s"
    )
    print(json.dumps(meta, indent=2))
    return 0


if __name__ == "__main__":
    try:
        exit_code = main()
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1) from exc
    raise SystemExit(exit_code)
