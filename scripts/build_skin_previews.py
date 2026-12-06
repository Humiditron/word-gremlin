#!/usr/bin/env python3
"""Build full-animation inspection GIFs (all states, all frames) into skins/preview_assets/<skin_id>.gif."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

import numpy as np
from PIL import Image

MAX_PREVIEW_DIM = 256
CANONICAL_STATE_ORDER = ("idle", "blink", "sniff", "smug", "thinking", "casting", "fixed", "drag")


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


def build_skin_inspection_gif(skin_dir: Path, out_dir: Path) -> tuple[Path, int, tuple[int, int], int]:
    manifest_path = skin_dir / "skin.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))

    skin_id = str(manifest["id"])
    fw = int(manifest["frame_width"])
    fh = int(manifest["frame_height"])
    fps = int(manifest.get("fps", 8))
    states: dict = manifest["states"]

    ordered_states = [s for s in CANONICAL_STATE_ORDER if s in states]
    ordered_states.extend(sorted(s for s in states if s not in CANONICAL_STATE_ORDER))

    scale = min(1.0, MAX_PREVIEW_DIM / max(fw, fh))
    target_w = max(16, int(round(fw * scale)))
    target_h = max(16, int(round(fh * scale)))
    resampling = (
        Image.Resampling.NEAREST
        if max(fw, fh) <= MAX_PREVIEW_DIM
        else Image.Resampling.LANCZOS
    )

    pal_frames: list[Image.Image] = []
    for state_name in ordered_states:
        state_cfg = states[state_name]
        n_frames = int(state_cfg["frames"])
        sheet_path = skin_dir / str(state_cfg["sheet"])
        if not sheet_path.is_file():
            raise FileNotFoundError(f"Missing sprite sheet for '{skin_id}/{state_name}': {sheet_path}")

        with Image.open(sheet_path) as sheet:
            sheet_rgba = sheet.convert("RGBA")
            expected_w = fw * n_frames
            if sheet_rgba.size != (expected_w, fh):
                raise ValueError(
                    f"Sprite dimensions mismatch for '{skin_id}/{state_name}': got {sheet_rgba.size}, expected {(expected_w, fh)}"
                )
            for idx in range(n_frames):
                crop = sheet_rgba.crop((idx * fw, 0, (idx + 1) * fw, fh))
                if (target_w, target_h) != (fw, fh):
                    crop = crop.resize((target_w, target_h), resampling)
                pal_frames.append(rgba_to_gif_frame(crop))

    if not pal_frames:
        raise RuntimeError(f"Skin '{skin_id}' produced 0 frames")

    out_dir.mkdir(parents=True, exist_ok=True)
    out_path = out_dir / f"{skin_id}.gif"
    duration_ms = max(100, int(round(1000 / max(1, min(fps, 8)))))

    pal_frames[0].save(
        out_path,
        format="GIF",
        save_all=True,
        append_images=pal_frames[1:],
        duration=duration_ms,
        loop=0,
        disposal=2,
        transparency=255,
        optimize=False,
    )
    return out_path, len(pal_frames), (target_w, target_h), out_path.stat().st_size


def main() -> int:
    parser = argparse.ArgumentParser(description="Build full-animation inspection GIFs for all Word Gremlin skins.")
    parser.add_argument("--skins-dir", type=Path, default=Path("skins"))
    parser.add_argument("--out-dir", type=Path, default=Path("skins/preview_assets"))
    args = parser.parse_args()

    if not args.skins_dir.is_dir():
        raise FileNotFoundError(f"Skins directory not found: {args.skins_dir}")

    skin_dirs = sorted(
        d for d in args.skins_dir.iterdir()
        if d.is_dir() and d.name != "preview_assets" and (d / "skin.json").is_file()
    )
    if not skin_dirs:
        raise RuntimeError(f"No skin directories found under {args.skins_dir}")

    for sdir in skin_dirs:
        out_path, total_frames, (tw, th), size_b = build_skin_inspection_gif(sdir, args.out_dir)
        with Image.open(out_path) as check:
            actual_frames = getattr(check, "n_frames", 1)
            if actual_frames != total_frames:
                raise RuntimeError(
                    f"GIF frame count mismatch for {out_path}: expected {total_frames}, got {actual_frames}"
                )
        print(f"PASS: {out_path} ({tw}x{th}, {total_frames}f across all states, {size_b / 1024:.1f} KB)")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        raise SystemExit(1)
