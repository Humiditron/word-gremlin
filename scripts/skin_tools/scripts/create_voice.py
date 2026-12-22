#!/usr/bin/env python3
"""Export a local Pocket TTS v4.0 (.safetensors) voice KV-cache directly from an audio clip."""

from __future__ import annotations

import argparse
from pathlib import Path
import subprocess
import sys

DEFAULT_LANGUAGE = "english_18m_refl_2026-10"
DEFAULT_DEMO_TEXT = (
    "Welcome to Word Gremlin, your offline desktop lexical co-pilot. "
    "Toss me a typo, a tricky definition, or a rough sentence and I'll clean it up in seconds."
)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Export a Kyutai Pocket TTS v4.0 .safetensors voice KV-cache directly from a "
            "reference audio clip. Runtime generation settings (speed, temperature, decode "
            "steps, noise clamp, EOS threshold) are controlled in Word Gremlin's Voice & TTS UI."
        )
    )
    parser.add_argument("--input", required=True, help="Input audio clip (.wav, .mp3, .flac)")
    dest = parser.add_mutually_exclusive_group(required=True)
    dest.add_argument("--skin", help="Target skin ID (writes to assets/skins/<skin>/voice/<skin>.safetensors)")
    dest.add_argument("--output", help="Explicit output .safetensors file path")
    parser.add_argument(
        "--language",
        default=DEFAULT_LANGUAGE,
        help=f"Pocket TTS v4.0 checkpoint/language (default: {DEFAULT_LANGUAGE})",
    )
    parser.add_argument(
        "--demo",
        "--demo-out",
        dest="demo",
        help="Optional output .wav path to synthesize a stock-settings preview clip after export",
    )
    parser.add_argument(
        "--demo-text",
        default=DEFAULT_DEMO_TEXT,
        help="Text to speak when --demo is provided",
    )
    parser.add_argument("--dry-run", action="store_true", help="Print commands without executing")
    return parser.parse_args()


def main() -> int:
    args = parse_args()

    repo_root = Path(__file__).resolve().parents[3]
    in_path = Path(args.input).expanduser().resolve()
    if not in_path.is_file():
        print(f"ERROR: Input audio file not found: {in_path}", file=sys.stderr)
        return 1

    if args.skin:
        skin_dir = repo_root / "assets" / "skins" / args.skin
        if not skin_dir.is_dir():
            print(f"ERROR: Skin directory not found: {skin_dir}", file=sys.stderr)
            return 1
        out_path = skin_dir / "voice" / f"{args.skin}.safetensors"
    else:
        out_path = Path(args.output).expanduser().resolve()

    demo_path = Path(args.demo).expanduser().resolve() if args.demo else None

    export_cmd = [
        "uvx",
        "pocket-tts",
        "export-voice",
        "--language",
        args.language,
        str(in_path),
        str(out_path),
    ]

    demo_cmd: list[str] | None = None
    if demo_path is not None:
        demo_cmd = [
            "uvx",
            "pocket-tts",
            "generate",
            "--language",
            args.language,
            "--voice",
            str(out_path),
            "--text",
            args.demo_text,
            "--output-path",
            str(demo_path),
        ]

    print(f"input audio : {in_path}")
    print(f"output voice: {out_path}")
    print(f"language    : {args.language}")
    print(f"export cmd  : {' '.join(export_cmd)}")
    if demo_cmd:
        print(f"demo output : {demo_path}")
        print(f"demo cmd    : {' '.join(demo_cmd)}")

    if args.dry_run:
        return 0

    out_path.parent.mkdir(parents=True, exist_ok=True)
    proc = subprocess.run(export_cmd, check=False)
    if proc.returncode != 0:
        print(
            "\nNote: voice cloning weights are gated on Hugging Face. Accept the terms at "
            "https://huggingface.co/kyutai/pocket-tts and run `uvx hf auth login` (or set HF_TOKEN).",
            file=sys.stderr,
        )
        return proc.returncode

    if demo_cmd and demo_path is not None:
        demo_path.parent.mkdir(parents=True, exist_ok=True)
        proc = subprocess.run(demo_cmd, check=False)
        if proc.returncode != 0:
            print(f"ERROR: pocket-tts generate failed with exit code {proc.returncode}.", file=sys.stderr)
            return proc.returncode

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
