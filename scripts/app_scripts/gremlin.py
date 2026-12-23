#!/usr/bin/env python3
"""Unified CLI entrypoint for Word Gremlin setup, dev, testing, and release."""

__all__ = ["build_parser", "main", "run"]

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path


def _resolve_command(cmd: list[str]) -> list[str]:
    """Resolve the first token of a command to a platform executable path."""
    resolved = list(cmd)
    if not resolved:
        return resolved
    exe = shutil.which(resolved[0])
    if exe is None and os.name == "nt":
        exe = shutil.which(f"{resolved[0]}.cmd") or shutil.which(f"{resolved[0]}.exe")
    if exe is not None:
        resolved[0] = exe
    return resolved


def run(cmd: list[str], cwd: Path) -> int:
    """Execute a subprocess command in the given working directory.

    Args:
        cmd: Command tokens to execute.
        cwd: Working directory for the child process.

    Returns:
        Exit code returned by the subprocess.
    """
    resolved = _resolve_command(cmd)
    print(f"==> {' '.join(cmd)}")
    return subprocess.run(resolved, cwd=cwd, check=False).returncode


def build_parser() -> argparse.ArgumentParser:
    """Construct the unified CLI argument parser.

    Returns:
        Configured argument parser for Word Gremlin commands.
    """
    parser = argparse.ArgumentParser(
        description="Word Gremlin unified developer & release CLI."
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p_setup = sub.add_parser("setup", help="Build dictionary DB (if missing).")
    p_setup.add_argument(
        "--rebuild-dict", action="store_true", help="Force rebuild dict.db."
    )

    sub.add_parser("dev", help="Launch Word Gremlin in Tauri dev mode.")
    sub.add_parser(
        "test", help="Run Rust workspace tests and frontend TypeScript/Vite build."
    )

    p_rel = sub.add_parser(
        "release", help="Build and verify the portable release package."
    )
    p_rel.add_argument("--zip", action="store_true", help="Also create a .zip archive.")
    p_rel.add_argument(
        "--include-model",
        action="store_true",
        help="Bundle the configured .gguf model into the release.",
    )
    p_rel.add_argument(
        "--skip-model-copy",
        action="store_true",
        help="(Default) Omit .gguf model from release folder.",
    )
    p_rel.add_argument(
        "--rebuild-dict",
        action="store_true",
        help="Rebuild dict.db before packaging.",
    )
    return parser


def _handle_setup(repo_root: Path, *, rebuild_dict: bool) -> int:
    dict_db = repo_root / "assets" / "dict.db"
    if rebuild_dict or not dict_db.is_file():
        cmd = [
            sys.executable,
            "scripts/app_scripts/build_dict_db.py",
            "--out-dir",
            "assets",
        ]
        rc = run(cmd, repo_root)
        if rc != 0:
            return rc
    print(
        "Dictionary ready. Install local llama-server backends and GGUF models "
        "in-app via Settings -> LLM & Models."
    )
    return 0


def _handle_release(repo_root: Path, args: argparse.Namespace) -> int:
    cmd = [sys.executable, "scripts/app_scripts/package_release.py"]
    flags = (
        (args.zip, "--zip"),
        (args.include_model, "--include-model"),
        (args.skip_model_copy, "--skip-model-copy"),
        (args.rebuild_dict, "--rebuild-dict"),
    )
    for enabled, flag in flags:
        if enabled:
            cmd.append(flag)
    return run(cmd, repo_root)


def main() -> int:
    """Parse CLI arguments and dispatch the requested subcommand.

    Returns:
        Process exit code (0 on success, non-zero on failure).
    """
    args = build_parser().parse_args()
    repo_root = Path(__file__).resolve().parents[2]

    if args.command == "setup":
        return _handle_setup(repo_root, rebuild_dict=args.rebuild_dict)
    if args.command == "dev":
        return run(["npm", "run", "tauri", "dev"], repo_root)
    if args.command == "test":
        rc = run(["cargo", "test", "--workspace"], repo_root)
        if rc != 0:
            return rc
        return run(["npm", "run", "build"], repo_root)
    if args.command == "release":
        return _handle_release(repo_root, args)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
