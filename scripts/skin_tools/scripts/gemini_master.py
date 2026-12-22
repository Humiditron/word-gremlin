#!/usr/bin/env python3
"""Generate a Clean HD 2D Cel-Shaded Master (white + local #00FF00 green) via Gemini Nano Banana 2.1."""

from __future__ import annotations

import argparse
import base64
from collections import deque
import json
import os
from pathlib import Path
import sys
import tempfile
import time

import numpy as np
from PIL import Image

MODEL_ID = "gemini-nano-banana-2.1"
EST_COST_USD = {"1K": 0.034, "2K": 0.050, "4K": 0.113}

DEFAULT_MASTER_PROMPT = (
    "Create a high-resolution, animation-ready 2D cel-shaded game asset master character "
    "from the provided reference image for a desktop pet skin. Art style: Clean HD 2D "
    "cel-shaded anime game illustration with crisp, consistent dark ink outlines, clean "
    "2-to-3 tone flat cel-shading with distinct color blocks, vibrant colors, bold readable "
    "facial features, zero pixelation, zero blurry airbrushing, zero photorealism, zero 3D "
    "render, zero outer glow or bloom, and zero drop shadows. Render strictly front-facing "
    "in a neutral baseline pose matching the reference subject's likeness, silhouette, hair, "
    "unobstructed symmetrical open eyes, distinct neutral mouth, outfit/armor, and all visible "
    "limbs or accessories intact. Do not add legs, feet, or unshown lower anatomy. Frame the "
    "full uncropped subject cleanly centered with clear padding on all sides against a flat, "
    "uniform solid pure white (#FFFFFF) background with no pattern, no gradient, and no checkerboard."
)


def load_gemini_api_key(work_root: Path) -> str:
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
            line = line[len("export "):].strip()
        if "=" not in line:
            continue
        key, val = line.split("=", 1)
        if key.strip() == "GEMINI_API_KEY":
            val = val.strip()
            if (val.startswith('"') and val.endswith('"')) or (val.startswith("'") and val.endswith("'")):
                val = val[1:-1].strip()
            if val:
                return val

    raise ValueError(f"FAIL: GEMINI_API_KEY missing or empty in {env_path}.")


def detect_image_mime(raw: bytes) -> str:
    if raw.startswith(b"\xff\xd8"):
        return "image/jpeg"
    if raw.startswith(b"\x89PNG"):
        return "image/png"
    if raw.startswith(b"RIFF") and raw[8:12] == b"WEBP":
        return "image/webp"
    raise ValueError("FAIL: Unsupported image bytes (expected PNG, JPEG, or WebP).")


def _label_components_4conn(mask: np.ndarray):
    h, w = mask.shape
    labels = np.zeros((h, w), dtype=np.int32)
    comps = []
    cid = 0
    for y in range(h):
        for x in range(w):
            if mask[y, x] and labels[y, x] == 0:
                cid += 1
                q = deque([(y, x)])
                labels[y, x] = cid
                area = 0
                touches_border = False
                ys: list[int] = []
                xs: list[int] = []
                while q:
                    cy, cx = q.popleft()
                    area += 1
                    ys.append(cy)
                    xs.append(cx)
                    if cy == 0 or cy == h - 1 or cx == 0 or cx == w - 1:
                        touches_border = True
                    if cy > 0 and mask[cy - 1, cx] and labels[cy - 1, cx] == 0:
                        labels[cy - 1, cx] = cid
                        q.append((cy - 1, cx))
                    if cy + 1 < h and mask[cy + 1, cx] and labels[cy + 1, cx] == 0:
                        labels[cy + 1, cx] = cid
                        q.append((cy + 1, cx))
                    if cx > 0 and mask[cy, cx - 1] and labels[cy, cx - 1] == 0:
                        labels[cy, cx - 1] = cid
                        q.append((cy, cx - 1))
                    if cx + 1 < w and mask[cy, cx + 1] and labels[cy, cx + 1] == 0:
                        labels[cy, cx + 1] = cid
                        q.append((cy, cx + 1))
                comps.append((cid, area, touches_border, float(np.mean(xs)) / w, float(np.mean(ys)) / h))
    return labels, comps


def convert_white_to_green_master(white_path: Path, green_path: Path) -> float:
    """Convert flat #FFFFFF background & exterior gaps to #00FF00 while protecting face & chest interior."""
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
            replace_mask |= (labels == cid)
            continue

        in_face_box = (0.35 <= cx_norm <= 0.65) and (0.09 <= cy_norm <= 0.33)
        in_chest_box = (0.30 <= cx_norm <= 0.70) and (0.38 <= cy_norm <= 0.62)
        in_body_box = (0.14 <= cx_norm <= 0.86) and (0.33 <= cy_norm <= 0.73)
        if in_face_box or in_chest_box:
            continue

        if area >= 25:
            mean_val = float(np.mean(arr_f[labels == cid]))
            if in_body_box:
                if area >= 150 and mean_val >= 253.0:
                    replace_mask |= (labels == cid)
            elif mean_val >= 249.0:
                replace_mask |= (labels == cid)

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
    default_work_root = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description="Generate master_white.png via Gemini Nano Banana 2.1 and local master_green.png."
    )
    parser.add_argument("skin_id", help="Skin identifier under work/skins/<skin_id>/")
    parser.add_argument("--ref", action="append", dest="refs", type=Path, default=None, help="Reference image path (repeatable; default: first image in ref/)")
    parser.add_argument("--image-size", choices=("1K", "2K", "4K"), default="1K", help="Output size tier (default: 1K)")
    parser.add_argument("--aspect-ratio", default="9:16", help="Output aspect ratio (default: 9:16)")
    parser.add_argument("--prompt", default=DEFAULT_MASTER_PROMPT, help="Override master prompt")
    parser.add_argument("--local-green-only", action="store_true", help="Rebuild master_green.png from existing master_white.png ($0)")
    parser.add_argument("--work-root", type=Path, default=default_work_root)
    parser.add_argument("--dry-run", action="store_true", help="Print §2.1 confirmation details without calling API")
    return parser.parse_args(argv)


def _resolve_ref_paths(skin_root: Path, explicit_refs: list[Path] | None) -> list[Path]:
    if explicit_refs:
        for ref_path in explicit_refs:
            if not ref_path.is_file():
                raise FileNotFoundError(f"FAIL: Reference image not found: {ref_path}")
        return explicit_refs
    ref_dir = skin_root / "ref"
    candidates = sorted(
        p for p in ref_dir.iterdir()
        if p.is_file() and p.suffix.lower() in (".png", ".jpg", ".jpeg", ".webp")
    ) if ref_dir.is_dir() else []
    if not candidates:
        raise FileNotFoundError(f"FAIL: No reference image found in {ref_dir}; pass --ref <path>.")
    return [candidates[0]]


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    work_root = args.work_root.resolve()
    skin_root = work_root / "skins" / args.skin_id
    master_dir = skin_root / "master_img"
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
        summary = {
            "dry_run": True,
            "model": MODEL_ID,
            "call_count": 1,
            "estimated_cost_usd": EST_COST_USD[args.image_size],
            "aspect_ratio": args.aspect_ratio,
            "image_size": args.image_size,
            "ref_inputs": [str(p) for p in ref_paths],
            "outputs": [str(white_path), str(green_path)],
            "prompt": args.prompt,
        }
        print(json.dumps(summary, indent=2))
        return 0

    api_key = load_gemini_api_key(work_root)
    from google import genai  # deferred so --dry-run / --local-green-only stay lightweight

    inputs: list[dict[str, str]] = [{"type": "text", "text": args.prompt}]
    for ref_path in ref_paths:
        ref_bytes = ref_path.read_bytes()
        ref_mime = detect_image_mime(ref_bytes)
        ref_b64 = base64.b64encode(ref_bytes).decode("utf-8")
        inputs.append({"type": "image", "data": ref_b64, "mime_type": ref_mime})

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
            f"FAIL: {MODEL_ID} returned no output_image.data (id={getattr(interaction, 'id', None)})"
        )

    raw_out = base64.b64decode(out_data)
    # Normalize to lossless PNG on disk
    from io import BytesIO
    with Image.open(BytesIO(raw_out)) as im:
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
    tmp_meta: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            newline="\n",
            dir=meta_path.parent,
            prefix=f".{meta_path.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp:
            tmp.write(json.dumps(meta, indent=2))
            tmp_meta = Path(tmp.name)
        os.replace(tmp_meta, meta_path)
    except BaseException:
        if tmp_meta is not None:
            tmp_meta.unlink(missing_ok=True)
        raise
    print(f"PASS: Wrote {white_path} and {green_path} ({width}x{height}) in {elapsed_ms/1000:.1f}s")
    print(json.dumps(meta, indent=2))
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1)
