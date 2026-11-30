#!/usr/bin/env python3
"""Generate valid pixel-art horizontal sprite strips for Word Gremlin skins."""

import argparse
import json
from pathlib import Path
from PIL import Image, ImageDraw


def draw_gremlin_frame(
    frame_size: int,
    frame_idx: int,
    total_frames: int,
    state: str,
    palette: dict[str, tuple[int, int, int, int]],
) -> Image.Image:
    img = Image.new("RGBA", (frame_size, frame_size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Scale helper from a 32x32 logical pixel grid
    scale = max(1, frame_size // 32)
    offset_x = (frame_size - 32 * scale) // 2
    offset_y = (frame_size - 32 * scale) // 2

    bob = 0
    if state == "idle":
        # Gentle breathing: hold still most frames, bob 1px on frames 3-4 only
        bob = -1 if (frame_idx in (3, 4)) else 0
    elif state in ("thinking", "casting"):
        bob = -1 if (frame_idx // 2) % 2 == 1 else 0
    elif state == "sniff":
        bob = 1 if frame_idx % 2 == 0 else 0
    elif state == "drag":
        bob = -1 if (frame_idx // 2) % 2 == 0 else 1

    def px(gx: int, gy: int, color_key: str) -> None:
        if gx < 0 or gy < 0 or gx >= 32 or gy >= 32:
            return
        x0 = offset_x + gx * scale
        y0 = offset_y + (gy + bob) * scale
        draw.rectangle([x0, y0, x0 + scale - 1, y0 + scale - 1], fill=palette[color_key])

    # Pixel-art gremlin silhouette (32x32 grid)
    body_coords = [
        (11, 10), (12, 10), (13, 10), (14, 10), (15, 10), (16, 10), (17, 10), (18, 10), (19, 10), (20, 10),
        (10, 11), (21, 11),
        (9, 12), (22, 12),
        (9, 13), (22, 13),
        (9, 14), (22, 14),
        (9, 15), (22, 15),
        (9, 16), (22, 16),
        (9, 17), (22, 17),
        (10, 18), (21, 18),
        (10, 19), (21, 19),
        (11, 20), (12, 20), (13, 20), (14, 20), (15, 20), (16, 20), (17, 20), (18, 20), (19, 20), (20, 20),
    ]
    fill_coords = [
        (x, y)
        for y in range(11, 20)
        for x in range(10, 21)
        if not ((y == 11 or y == 18 or y == 19) and (x == 10 or x == 20))
    ]

    # Pointy gremlin ears
    ear_outline = [(7, 9), (8, 9), (8, 10), (9, 10), (22, 10), (23, 10), (23, 9), (24, 9)]
    ear_fill = [(8, 10), (23, 10)]

    for x, y in fill_coords + ear_fill:
        shade = "body_hi" if y < 15 else "body"
        px(x, y, shade)
    for x, y in body_coords + ear_outline:
        px(x, y, "outline")

    # Eyes & expression per state
    is_blinking = state == "blink" or (state == "idle" and total_frames > 2 and frame_idx == total_frames - 1)
    if is_blinking:
        for ex in (12, 13, 18, 19):
            px(ex, 14, "outline")
    else:
        for ex, ey in [(12, 13), (12, 14), (13, 13), (13, 14), (18, 13), (18, 14), (19, 13), (19, 14)]:
            px(ex, ey, "eye")
        px(12, 13, "glint")
        px(18, 13, "glint")

    if state == "smug":
        # Raised brow & smirk
        px(18, 11, "outline")
        px(19, 11, "outline")
        for mx in (14, 15, 16, 17, 18):
            px(mx, 17, "outline")
    elif state == "fixed":
        # Happy open grin
        for mx in (13, 14, 15, 16, 17, 18):
            px(mx, 17, "accent")
            px(mx, 18, "outline")
    elif state in ("thinking", "casting"):
        # Spark/thought pip above head
        spark_x = 24 if frame_idx % 2 == 0 else 25
        px(spark_x, 6, "accent")
        px(spark_x, 7, "accent")
        px(spark_x - 1, 7, "accent")
        px(spark_x + 1, 7, "accent")
    else:
        for mx in (14, 15, 16, 17):
            px(mx, 17, "outline")

    return img


def clean_alpha_halos(img: Image.Image) -> Image.Image:
    """Snap semi-transparent fringe pixels (0 < alpha < 64) to 0 per SPEC-SKIN-PIXEL-AI-004."""
    rgba = img.convert("RGBA")
    pixels = rgba.load()
    w, h = rgba.size
    for y in range(h):
        for x in range(w):
            r, g, b, a = pixels[x, y]
            if 0 < a < 64:
                pixels[x, y] = (0, 0, 0, 0)
    return rgba


def build_strip(
    out_path: Path,
    frame_size: int,
    frames: int,
    state: str,
    palette: dict[str, tuple[int, int, int, int]],
) -> None:
    strip = Image.new("RGBA", (frame_size * frames, frame_size), (0, 0, 0, 0))
    for i in range(frames):
        frame = draw_gremlin_frame(frame_size, i, frames, state, palette)
        strip.paste(frame, (i * frame_size, 0))
    out_path.parent.mkdir(parents=True, exist_ok=True)
    clean_alpha_halos(strip).save(out_path, format="PNG")


def main() -> None:
    parser = argparse.ArgumentParser(description="Generate or clean Word Gremlin pixel-art sprite strips.")
    parser.add_argument("--skin-json", type=Path, default=Path("skins/gremlin_default/skin.json"))
    parser.add_argument("--out-dir", type=Path, default=Path("skins/gremlin_default/sprites"))
    parser.add_argument("--clean-dir", type=Path, help="Snap 0 < alpha < 64 to 0 on all PNGs in directory.")
    args = parser.parse_args()

    if args.clean_dir:
        cleaned = 0
        for png in sorted(args.clean_dir.glob("*.png")):
            with Image.open(png) as im:
                clean_alpha_halos(im).save(png, format="PNG")
            cleaned += 1
        print(f"Cleaned alpha halos on {cleaned} PNGs in {args.clean_dir}")
        return

    palette = {
        "outline": (24, 24, 32, 255),
        "body": (62, 168, 108, 255),
        "body_hi": (98, 206, 138, 255),
        "eye": (245, 248, 250, 255),
        "glint": (255, 255, 255, 255),
        "accent": (244, 196, 48, 255),
    }

    if args.skin_json.exists():
        data = json.loads(args.skin_json.read_text(encoding="utf-8"))
        frame_w = int(data.get("frame_width", 128))
        states_cfg = data.get("states", {})
    else:
        frame_w = 128
        states_cfg = {
            "idle": {"sheet": "sprites/idle.png", "frames": 6},
            "blink": {"sheet": "sprites/blink.png", "frames": 3},
            "sniff": {"sheet": "sprites/sniff.png", "frames": 4},
            "smug": {"sheet": "sprites/smug.png", "frames": 5},
            "thinking": {"sheet": "sprites/thinking.png", "frames": 4},
            "casting": {"sheet": "sprites/casting.png", "frames": 4},
            "fixed": {"sheet": "sprites/fixed.png", "frames": 4},
            "drag": {"sheet": "sprites/drag.png", "frames": 2},
        }

    for state_name, cfg in states_cfg.items():
        frames = int(cfg.get("frames", 4))
        sheet_rel = Path(cfg.get("sheet", f"sprites/{state_name}.png"))
        sheet_name = sheet_rel.name
        build_strip(args.out_dir / sheet_name, frame_w, frames, state_name, palette)

    print(f"Generated {len(states_cfg)} sprite strips in {args.out_dir}")


if __name__ == "__main__":
    main()
