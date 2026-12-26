#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       init_skin.py                      ||#
#||  Abstract:   Scaffold new skin workspace.      ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Scaffold a new Word Gremlin skin workspace under work/src_skin/<skin_id>/."""

__all__ = ["SKIN_ID_RE", "SUBDIRS", "init_skin", "main", "parse_args"]

import argparse
import re
import sys
from pathlib import Path

SKIN_ID_RE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")

SUBDIRS = (
    "reference",
    "masters",
    "videos",
    "key_color/green",
    "key_color/white",
    "key_color/black",
    "key_color/alphas",
    "previews/gif",
    "previews/png",
    "exports",
)


def init_skin(skin_id: str, work_root: Path) -> Path:
    """Create the canonical skin working directories for ``skin_id``.

    Args:
        skin_id: Lowercase skin identifier matching ``^[a-z0-9][a-z0-9_-]*$``.
        work_root: Base ``work/`` directory path.

    Returns:
        Created skin workspace root directory.

    Raises:
        ValueError: If ``skin_id`` fails identifier validation.
    """
    if not SKIN_ID_RE.match(skin_id):
        raise ValueError(
            f"FAIL: Invalid skin_id '{skin_id}'. Must match ^[a-z0-9][a-z0-9_-]*$"
        )

    skin_root = work_root / "src_skin" / skin_id
    for rel in SUBDIRS:
        (skin_root / rel).mkdir(parents=True, exist_ok=True)
    return skin_root


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for scaffolding a skin workspace.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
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
    """Initialize a skin workspace from CLI arguments.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = parse_args(argv)
    try:
        skin_root = init_skin(args.skin_id, args.work_root.resolve())
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        return 1
    else:
        print(f"PASS: Initialized skin workspace at {skin_root}")
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
