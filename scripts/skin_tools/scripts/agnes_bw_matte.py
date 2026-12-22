#!/usr/bin/env python3
"""Run Agnes 2.5 Flash B&W background conversion on extracted green frames, matte via extract.py, and build clean GIF/strip previews."""

from __future__ import annotations

import argparse
import base64
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import time
import urllib.request

import numpy as np
from PIL import Image

from extract import extract_alpha_two_pass

AGNES_ENDPOINT = "https://apihub.agnes-ai.com/v1/images/generations"
AGNES_MODEL = "agnes-image-2.5-flash"

WHITE_PROMPT = (
    "please make the background solid white hex 0xFFFFFF. Keep every pixel, pose, expression, "
    "open eyes, cel-shaded ink outlines, palette, shading, lighting, framing, and alignment of "
    "the character and all details completely identical."
)

BLACK_PROMPT = (
    "please make the background solid black hex 0x000000. Keep every pixel, pose, expression, "
    "open eyes, cel-shaded ink outlines, palette, shading, lighting, framing, and alignment of "
    "the character and all details completely identical."
)


def load_agnes_api_key(work_root: Path) -> str:
    env_val = os.environ.get("AGNES_API_KEY", "").strip()
    if env_val:
        return env_val

    env_path = work_root / ".env"
    if not env_path.is_file():
        raise FileNotFoundError(
            f"FAIL: AGNES_API_KEY not set in environment and {env_path} not found."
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
        if key.strip() == "AGNES_API_KEY":
            val = val.strip()
            if (val.startswith('"') and val.endswith('"')) or (val.startswith("'") and val.endswith("'")):
                val = val[1:-1].strip()
            if val:
                return val

    raise ValueError(f"FAIL: AGNES_API_KEY missing or empty in {env_path}.")


def detect_mime(raw: bytes) -> str:
    if raw.startswith(b"\xff\xd8"):
        return "image/jpeg"
    if raw.startswith(b"\x89PNG"):
        return "image/png"
    return "image/png"


def call_agnes_edit(api_key: str, input_bytes: bytes, prompt: str, size: str, ratio: str, label: str) -> tuple[bytes, int]:
    mime = detect_mime(input_bytes)
    data_uri = f"data:{mime};base64,{base64.b64encode(input_bytes).decode('utf-8')}"
    payload = json.dumps({
        "model": AGNES_MODEL,
        "prompt": prompt,
        "size": size,
        "n": 1,
        "extra_body": {
            "ratio": ratio,
            "image": [data_uri],
        },
    }).encode("utf-8")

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
            raise RuntimeError(f"FAIL: {label} returned unsupported URL scheme: {dl_url}")
        with urllib.request.urlopen(dl_url, timeout=120) as dl:
            out_bytes = dl.read()
    else:
        raise RuntimeError(f"FAIL: {label} missing b64_json and url: {body[:400]}")

    elapsed_ms = round((time.perf_counter() - t0) * 1000)
    return out_bytes, elapsed_ms


def rgba_to_gif_frame(frame: Image.Image) -> Image.Image:
    """Quantize an RGBA frame to 255 colors with palette index 255 reserved for transparency."""
    rgba = frame.convert("RGBA")
    arr = np.asarray(rgba, dtype=np.uint8)
    alpha = arr[..., 3]
    transparent_mask = alpha < 64

    rgb_img = Image.fromarray(arr[..., :3], mode="RGB")
    quantized = rgb_img.quantize(colors=255, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)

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
    cell_w: int,
    cell_h: int,
    fps: int,
) -> None:
    cells: list[Image.Image] = []
    for p in alpha_paths:
        with Image.open(p) as im:
            cells.append(im.convert("RGBA").resize((cell_w, cell_h), Image.Resampling.LANCZOS))

    if strip_path is not None:
        strip_img = Image.new("RGBA", (cell_w * len(cells), cell_h), (0, 0, 0, 0))
        for idx, cell in enumerate(cells):
            strip_img.paste(cell, (idx * cell_w, 0))
        strip_path.parent.mkdir(parents=True, exist_ok=True)
        strip_img.save(strip_path, format="PNG")

    if gif_path.exists():
        gif_path.unlink()
    gif_path.parent.mkdir(parents=True, exist_ok=True)

    pal_frames = [rgba_to_gif_frame(cell) for cell in cells]
    delay_ms = max(20, int(round(1000 / max(1, fps))))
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
    default_work_root = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description="Run Agnes 2.5 Flash B&W conversion + extract.py + clean GIF/strip preview."
    )
    parser.add_argument("skin_id", help="Skin identifier under work/skins/<skin_id>/")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--state", help="Single state under assets/green/<state>/")
    group.add_argument("--all-states", action="store_true", help="Process every state folder in assets/green/")
    parser.add_argument("--size", choices=("1K", "2K"), default="1K", help="Agnes image size (default: 1K)")
    parser.add_argument("--ratio", default="9:16", help="Agnes aspect ratio (default: 9:16)")
    parser.add_argument("--cell-width", type=int, default=180, help="Preview cell width (default: 180)")
    parser.add_argument("--cell-height", type=int, default=320, help="Preview cell height (default: 320)")
    parser.add_argument("--fps", type=int, default=6, help="Preview GIF FPS (default: 6)")
    parser.add_argument("--no-strip", action="store_true", help="Skip saving single-row glance strip PNG (GIF only)")
    parser.add_argument("--work-root", type=Path, default=default_work_root)
    parser.add_argument("--dry-run", action="store_true", help="Print §2.1 confirmation details without calling API")
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    work_root = args.work_root.resolve()
    skin_root = work_root / "skins" / args.skin_id
    green_root = skin_root / "assets" / "green"

    if args.all_states:
        if not green_root.is_dir():
            raise FileNotFoundError(f"FAIL: Green frames folder not found: {green_root}")
        states = sorted(p.name for p in green_root.iterdir() if p.is_dir())
        if not states:
            raise FileNotFoundError(f"FAIL: No state folders found under {green_root}")
    else:
        states = [args.state]

    jobs = []
    total_calls = 0
    for st in states:
        st_dir = green_root / st
        frames = sorted(st_dir.glob("f*.png"), key=lambda p: int(p.stem[1:]) if p.stem[1:].isdigit() else 999)
        if not frames:
            raise FileNotFoundError(f"FAIL: No f*.png frames found in {st_dir}")
        total_calls += len(frames) * 2
        jobs.append((st, frames))

    if args.dry_run:
        print(json.dumps({
            "dry_run": True,
            "model": AGNES_MODEL,
            "size": args.size,
            "ratio": args.ratio,
            "style": "none (raw passthrough)",
            "call_count": total_calls,
            "estimated_cost_usd": 0.0,
            "states": {st: [str(p) for p in frames] for st, frames in jobs},
            "prompts": {"pass_a_white": WHITE_PROMPT, "pass_b_black": BLACK_PROMPT},
            "outputs": {
                st: {
                    "alphas_dir": str(skin_root / "assets" / "alphas" / st),
                    "gif": str(skin_root / "assets" / "previews" / f"{st}.gif"),
                    "strip": None if args.no_strip else str(skin_root / "assets" / "previews" / f"{st}_strip.png"),
                }
                for st, _ in jobs
            },
        }, indent=2))
        return 0

    api_key = load_agnes_api_key(work_root)
    for st, frames in jobs:
        w_dir = skin_root / "assets" / "white" / st
        b_dir = skin_root / "assets" / "black" / st
        a_dir = skin_root / "assets" / "alphas" / st
        for d in (w_dir, b_dir, a_dir):
            if d.exists():
                shutil.rmtree(d)
            d.mkdir(parents=True, exist_ok=True)

        def _atomic_write_bytes(dst: Path, data: bytes) -> None:
            tmp_path: Path | None = None
            try:
                with tempfile.NamedTemporaryFile(
                    mode="wb", dir=dst.parent, prefix=f".{dst.name}.", suffix=".tmp", delete=False
                ) as tmp:
                    tmp.write(data)
                    tmp_path = Path(tmp.name)
                os.replace(tmp_path, dst)
            except BaseException:
                if tmp_path is not None:
                    tmp_path.unlink(missing_ok=True)
                raise

        alpha_paths: list[Path] = []
        for fp in frames:
            g_bytes = fp.read_bytes()
            w_bytes, w_ms = call_agnes_edit(api_key, g_bytes, WHITE_PROMPT, args.size, args.ratio, f"{st}/{fp.name}_white")
            w_out = w_dir / fp.name
            _atomic_write_bytes(w_out, w_bytes)
            print(f"  [{st}/{fp.name}] White: {w_ms/1000:.1f}s ({len(w_bytes)} bytes)", flush=True)

            b_bytes, b_ms = call_agnes_edit(api_key, w_bytes, BLACK_PROMPT, args.size, args.ratio, f"{st}/{fp.name}_black")
            b_out = b_dir / fp.name
            _atomic_write_bytes(b_out, b_bytes)
            print(f"  [{st}/{fp.name}] Black: {b_ms/1000:.1f}s ({len(b_bytes)} bytes)", flush=True)

            a_out = a_dir / fp.name
            extract_alpha_two_pass(w_out, b_out, a_out)
            alpha_paths.append(a_out)

        gif_out = skin_root / "assets" / "previews" / f"{st}.gif"
        strip_out = None if args.no_strip else (skin_root / "assets" / "previews" / f"{st}_strip.png")
        build_strip_and_gif(alpha_paths, strip_out, gif_out, args.cell_width, args.cell_height, args.fps)
        print(f"PASS: [{st}] Preview GIF -> {gif_out}" + (f" | Glance strip -> {strip_out}" if strip_out else ""))

    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1)
