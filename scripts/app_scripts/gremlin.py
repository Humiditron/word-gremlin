#!/usr/bin/env python3
"""Unified CLI entrypoint for Word Gremlin setup, dev, testing, and portable release."""

import argparse
import os
import subprocess
import sys
from pathlib import Path


def run(cmd: list[str], cwd: Path) -> int:
    print(f"==> {' '.join(cmd)}")
    use_shell = os.name == "nt" and cmd[0] in ("npm", "npx")
    return subprocess.run(cmd, cwd=cwd, shell=use_shell).returncode


def main() -> int:
    parser = argparse.ArgumentParser(description="Word Gremlin unified developer & release CLI.")
    sub = parser.add_subparsers(dest="command", required=True)

    p_setup = sub.add_parser("setup", help="Build dictionary DB (if missing) and run model wizard.")
    p_setup.add_argument("--rebuild-dict", action="store_true", help="Force rebuild dict.db.")
    p_setup.add_argument("extra", nargs=argparse.REMAINDER, help="Extra args passed to fetch_models.py.")

    sub.add_parser("dev", help="Launch Word Gremlin in Tauri dev mode.")
    sub.add_parser("test", help="Run Rust workspace tests and frontend TypeScript/Vite build.")

    p_rel = sub.add_parser("release", help="Build and verify the portable release package.")
    p_rel.add_argument("--zip", action="store_true", help="Also create a .zip archive.")
    p_rel.add_argument("--include-model", action="store_true", help="Bundle the configured .gguf model into the release.")
    p_rel.add_argument("--skip-model-copy", action="store_true", help="(Default) Omit .gguf model from release folder.")
    p_rel.add_argument("--rebuild-dict", action="store_true", help="Rebuild dict.db before packaging.")

    args = parser.parse_args()
    repo_root = Path(__file__).resolve().parents[2]

    if args.command == "setup":
        dict_db = repo_root / ".word-gremlin" / "dict.db"
        if args.rebuild_dict or not dict_db.is_file():
            rc = run([sys.executable, "scripts/app_scripts/build_dict_db.py", "--out-dir", ".word-gremlin"], repo_root)
            if rc != 0:
                return rc
        return run([sys.executable, "scripts/app_scripts/fetch_models.py", *args.extra], repo_root)

    if args.command == "dev":
        return run(["npm", "run", "tauri", "dev"], repo_root)

    if args.command == "test":
        rc = run(["cargo", "test", "--workspace"], repo_root)
        if rc != 0:
            return rc
        return run(["npm", "run", "build"], repo_root)

    if args.command == "release":
        cmd = [sys.executable, "scripts/app_scripts/package_release.py"]
        if args.zip:
            cmd.append("--zip")
        if args.include_model:
            cmd.append("--include-model")
        if args.skip_model_copy:
            cmd.append("--skip-model-copy")
        if args.rebuild_dict:
            cmd.append("--rebuild-dict")
        return run(cmd, repo_root)

    return 1


if __name__ == "__main__":
    raise SystemExit(main())
