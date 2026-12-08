#!/usr/bin/env python3
"""Export a local Pocket TTS v4.0 (.safetensors) voice tensor from an audio clip, with optional tempo scaling and demo synthesis."""

from __future__ import annotations

import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

DEFAULT_LANGUAGE = "english_18m_refl_2026-10"
DEFAULT_DEMO_TEXT = (
    "Welcome to Word Gremlin, your offline desktop lexical co-pilot. "
    "Toss me a typo, a tricky definition, or a rough sentence and I'll clean it up in seconds."
)


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Export a Kyutai Pocket TTS v4.0 .safetensors voice tensor from an audio clip."
    )
    parser.add_argument("--input", required=True, help="Input audio clip (.wav, .mp3, .flac)")
    dest = parser.add_mutually_exclusive_group(required=True)
    dest.add_argument("--skin", help="Target skin ID (writes to skins/<skin>/voice/<skin>.safetensors)")
    dest.add_argument("--output", help="Explicit output .safetensors file path")
    parser.add_argument(
        "--language",
        default=DEFAULT_LANGUAGE,
        help=f"Pocket TTS v4.0 checkpoint/language (default: {DEFAULT_LANGUAGE})",
    )
    parser.add_argument(
        "--rate",
        type=float,
        default=1.0,
        help="Pitch-preserving tempo scale via ffmpeg atempo before export (0.5 to 2.0, default: 1.0)",
    )
    parser.add_argument(
        "--demo",
        "--demo-out",
        dest="demo",
        help="Optional output .wav path to synthesize a preview clip after exporting the tensor",
    )
    parser.add_argument(
        "--temp",
        "--temperature",
        dest="temp",
        type=float,
        help="Sampling temperature for --demo synthesis (e.g. 0.25)",
    )
    parser.add_argument(
        "--steps",
        type=int,
        help="Sampler decode steps for --demo synthesis (e.g. 4)",
    )
    parser.add_argument(
        "--eos-threshold",
        type=float,
        help="EOS threshold for --demo synthesis (e.g. -5.5)",
    )
    parser.add_argument(
        "--frames-after-eos",
        type=int,
        help="Trailing frames after EOS for --demo synthesis (e.g. 6)",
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

    if not (0.5 <= args.rate <= 2.0):
        print(f"ERROR: --rate must be between 0.5 and 2.0 (got {args.rate})", file=sys.stderr)
        return 1

    repo_root = Path(__file__).resolve().parents[3]
    in_path = Path(args.input).expanduser().resolve()
    if not in_path.is_file():
        print(f"ERROR: Input audio file not found: {in_path}", file=sys.stderr)
        return 1

    if args.skin:
        skin_dir = repo_root / "skins" / args.skin
        if not skin_dir.is_dir():
            print(f"ERROR: Skin directory not found: {skin_dir}", file=sys.stderr)
            return 1
        out_path = skin_dir / "voice" / f"{args.skin}.safetensors"
    else:
        out_path = Path(args.output).expanduser().resolve()

    synth_flags_used = any(
        val is not None
        for val in (args.temp, args.steps, args.eos_threshold, args.frames_after_eos)
    )
    if synth_flags_used and not args.demo:
        print(
            "Note: --temp / --steps / --eos-threshold / --frames-after-eos only take effect when --demo <wav> is provided.",
            file=sys.stderr,
        )

    use_ffmpeg = abs(args.rate - 1.0) > 1e-6
    if use_ffmpeg and not shutil.which("ffmpeg"):
        print("ERROR: --rate != 1.0 requires `ffmpeg` on PATH, but it was not found.", file=sys.stderr)
        return 1

    demo_path = Path(args.demo).expanduser().resolve() if args.demo else None

    with tempfile.TemporaryDirectory(prefix="gremlin_voice_") as tmp_dir:
        export_input = in_path
        ffmpeg_cmd: list[str] | None = None
        if use_ffmpeg:
            export_input = Path(tmp_dir) / f"{in_path.stem}_rate{args.rate:.2f}.wav"
            ffmpeg_cmd = [
                "ffmpeg",
                "-y",
                "-v",
                "error",
                "-i",
                str(in_path),
                "-filter:a",
                f"atempo={args.rate:.4f}",
                "-ar",
                "24000",
                "-ac",
                "1",
                str(export_input),
            ]

        export_cmd = [
            "uvx",
            "pocket-tts",
            "export-voice",
            "--language",
            args.language,
            str(export_input),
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
            ]
            if args.temp is not None:
                demo_cmd.extend(["--temperature", str(args.temp)])
            if args.steps is not None:
                demo_cmd.extend(["--sampler-decode-steps", str(args.steps)])
            if args.eos_threshold is not None:
                demo_cmd.extend(["--eos-threshold", str(args.eos_threshold)])
            if args.frames_after_eos is not None:
                demo_cmd.extend(["--frames-after-eos", str(args.frames_after_eos)])
            demo_cmd.extend(["--text", args.demo_text, "--output-path", str(demo_path)])

        print(f"input audio : {in_path}")
        print(f"rate        : {args.rate}")
        print(f"output voice: {out_path}")
        print(f"language    : {args.language}")
        if ffmpeg_cmd:
            print(f"ffmpeg cmd  : {' '.join(ffmpeg_cmd)}")
        print(f"export cmd  : {' '.join(export_cmd)}")
        if demo_cmd:
            print(f"demo output : {demo_path}")
            print(f"demo cmd    : {' '.join(demo_cmd)}")

        if args.dry_run:
            return 0

        if ffmpeg_cmd:
            proc = subprocess.run(ffmpeg_cmd)
            if proc.returncode != 0:
                print(f"ERROR: ffmpeg failed with exit code {proc.returncode}.", file=sys.stderr)
                return proc.returncode

        out_path.parent.mkdir(parents=True, exist_ok=True)
        proc = subprocess.run(export_cmd)
        if proc.returncode != 0:
            print(
                "\nNote: voice cloning weights are gated on Hugging Face. Accept the terms at "
                "https://huggingface.co/kyutai/pocket-tts and run `uvx hf auth login` (or set HF_TOKEN).",
                file=sys.stderr,
            )
            return proc.returncode

        if demo_cmd and demo_path is not None:
            demo_path.parent.mkdir(parents=True, exist_ok=True)
            proc = subprocess.run(demo_cmd)
            if proc.returncode != 0:
                print(f"ERROR: pocket-tts generate failed with exit code {proc.returncode}.", file=sys.stderr)
                return proc.returncode

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
