#!/usr/bin/env python3
"""Scaffold a new Word Gremlin skin workspace under work/skins/<skin_id>/."""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

SKIN_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")

SUBDIRS = (
    "ref",
    "master_img",
    "assets/videos",
    "assets/green",
    "assets/white",
    "assets/black",
    "assets/alphas",
    "assets/previews",
    "assets/exports",
    "assets/v1",
)


def init_skin(skin_id: str, work_root: Path) -> Path:
    """Create the canonical skin working directories for skin_id."""
    if not SKIN_ID_RE.match(skin_id):
        raise ValueError(
            f"FAIL: Invalid skin_id '{skin_id}'. Must match ^[a-z0-9][a-z0-9_-]*$"
        )

    skin_root = work_root / "skins" / skin_id
    for rel in SUBDIRS:
        (skin_root / rel).mkdir(parents=True, exist_ok=True)
    return skin_root


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    default_work_root = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description="Scaffold a gitignored Word Gremlin skin working directory."
    )
    parser.add_argument(
        "skin_id",
        help="Lowercase skin identifier (matches ^[a-z0-9][a-z0-9_-]*$)",
    )
    parser.add_argument(
        "--work-root",
        type=Path,
        default=default_work_root,
        help=f"Work root directory (default: {default_work_root})",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    try:
        skin_root = init_skin(args.skin_id, args.work_root.resolve())
        print(f"PASS: Initialized skin workspace at {skin_root}")
        return 0
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
