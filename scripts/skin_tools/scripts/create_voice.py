#!/usr/bin/env python3
"""Export a local Pocket TTS v4.0 (.safetensors) voice KV-cache from an audio clip."""

__all__ = ["DEFAULT_DEMO_TEXT", "DEFAULT_LANGUAGE", "main", "parse_args"]

import argparse
import subprocess
import sys
from pathlib import Path

DEFAULT_LANGUAGE = "english_18m_refl_2026-10"
DEFAULT_DEMO_TEXT = (
    "Welcome to Word Gremlin, your offline desktop lexical co-pilot. "
    "Toss me a typo, a tricky definition, or a rough sentence and I'll clean it "
    "up in seconds."
)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for exporting a Pocket TTS voice cache.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    parser = argparse.ArgumentParser(
        description=(
            "Export a Kyutai Pocket TTS v4.0 .safetensors voice KV-cache directly "
            "from a reference audio clip. Runtime generation settings are controlled "
            "in Word Gremlin's Voice & TTS UI."
        )
    )
    parser.add_argument(
        "--input", required=True, help="Input audio clip (.wav, .mp3, .flac)"
    )
    dest = parser.add_mutually_exclusive_group(required=True)
    dest.add_argument(
        "--skin",
        help="Target skin ID (writes to assets/skins/<skin>/voice/<skin>.safetensors)",
    )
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
        help="Optional output .wav path to synthesize a preview clip after export",
    )
    parser.add_argument(
        "--demo-text",
        default=DEFAULT_DEMO_TEXT,
        help="Text to speak when --demo is provided",
    )
    parser.add_argument(
        "--dry-run", action="store_true", help="Print commands without executing"
    )
    return parser.parse_args(argv)


def _resolve_output_path(repo_root: Path, args: argparse.Namespace) -> Path | None:
    if not args.skin:
        return Path(args.output).expanduser().resolve()
    skin_dir = repo_root / "assets" / "skins" / args.skin
    if not skin_dir.is_dir():
        print(f"ERROR: Skin directory not found: {skin_dir}", file=sys.stderr)
        return None
    return skin_dir / "voice" / f"{args.skin}.safetensors"


def main(argv: list[str] | None = None) -> int:
    """Export a Pocket TTS voice cache and optional preview clip.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success, non-zero on failure).
    """
    args = parse_args(argv)
    repo_root = Path(__file__).resolve().parents[3]
    in_path = Path(args.input).expanduser().resolve()
    if not in_path.is_file():
        print(f"ERROR: Input audio file not found: {in_path}", file=sys.stderr)
        return 1

    out_path = _resolve_output_path(repo_root, args)
    if out_path is None:
        return 1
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
    demo_cmd = (
        [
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
        if demo_path is not None
        else None
    )

    print(f"input audio : {in_path}")
    print(f"output voice: {out_path}")
    print(f"language    : {args.language}")
    print(f"export cmd  : {' '.join(export_cmd)}")
    if demo_cmd is not None:
        print(f"demo output : {demo_path}")
        print(f"demo cmd    : {' '.join(demo_cmd)}")
    if args.dry_run:
        return 0

    out_path.parent.mkdir(parents=True, exist_ok=True)
    proc = subprocess.run(export_cmd, check=False)
    if proc.returncode != 0:
        print(
            "\nNote: voice cloning weights are gated on Hugging Face. Accept the "
            "terms at https://huggingface.co/kyutai/pocket-tts and run "
            "`uvx hf auth login` (or set HF_TOKEN).",
            file=sys.stderr,
        )
        return proc.returncode

    if demo_cmd is not None and demo_path is not None:
        demo_path.parent.mkdir(parents=True, exist_ok=True)
        proc = subprocess.run(demo_cmd, check=False)
        if proc.returncode != 0:
            print(
                f"ERROR: pocket-tts generate failed with exit code {proc.returncode}.",
                file=sys.stderr,
            )
            return proc.returncode
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
