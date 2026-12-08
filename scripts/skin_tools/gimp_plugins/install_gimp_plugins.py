#!/usr/bin/env python3
"""Install Word Gremlin GIMP 3 plug-ins into the user's GIMP 3.2 plug-ins folder."""

from __future__ import annotations

import argparse
import os
import shutil
import sys
from pathlib import Path

PLUGINS = (
    "wg-autocrop-center-groups",
    "wg-export-layers-by-group",
    "pixellator-x9",
    "wg-alpha-level-clamp",
)


def default_gimp_plugins_dir() -> Path:
    appdata = os.environ.get("APPDATA")
    if appdata:
        return Path(appdata) / "GIMP" / "3.2" / "plug-ins"
    return Path.home() / ".config" / "GIMP" / "3.2" / "plug-ins"


def install_plugins(source_root: Path, target_dir: Path) -> list[Path]:
    if not target_dir.parent.is_dir():
        raise FileNotFoundError(
            f"FAIL: GIMP profile directory not found: {target_dir.parent}"
        )

    target_dir.mkdir(parents=True, exist_ok=True)
    installed: list[Path] = []

    for name in PLUGINS:
        src_dir = source_root / name
        src_py = src_dir / f"{name}.py"
        if not src_py.is_file():
            raise FileNotFoundError(f"FAIL: Missing plug-in entrypoint: {src_py}")

        dst_dir = target_dir / name
        dst_dir.mkdir(parents=True, exist_ok=True)
        dst_py = dst_dir / f"{name}.py"
        shutil.copy2(src_py, dst_py)
        installed.append(dst_py)

    return installed


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Install Word Gremlin GIMP 3 Python plug-ins."
    )
    parser.add_argument(
        "--target-dir",
        type=Path,
        default=default_gimp_plugins_dir(),
        help="Destination GIMP plug-ins directory (default: %%APPDATA%%\\GIMP\\3.2\\plug-ins)",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    source_root = Path(__file__).resolve().parent
    try:
        installed = install_plugins(source_root, args.target_dir.resolve())
        for p in installed:
            print(f"PASS: Installed {p}")
        return 0
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
