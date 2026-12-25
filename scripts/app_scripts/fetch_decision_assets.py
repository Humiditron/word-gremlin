#!/usr/bin/env python3
"""Sync local Tier 1.5 ONNX decision model repos into assets/decision_models/ for assets-v1 packaging."""

__all__ = [
    "REPO_MODEL_SPECS",
    "main",
    "sync_decision_models",
]

import argparse
import shutil
import sys
from dataclasses import dataclass
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]


@dataclass(frozen=True, slots=True)
class RepoModelSpec:
    """Mapping from a local model repo/folder into a normalized assets/decision_models/<model_id>/ bundle."""

    model_id: str
    folder_names: tuple[str, ...]
    onnx_mappings: tuple[tuple[str, tuple[str, ...]], ...]
    tokenizer_candidates: tuple[str, ...]
    config_candidates: tuple[str, ...]


REPO_MODEL_SPECS: tuple[RepoModelSpec, ...] = (
    RepoModelSpec(
        model_id="safedecide-140m",
        folder_names=("safedecide-140m",),
        onnx_mappings=(
            (
                "model.onnx",
                (
                    "model.onnx",
                    "onnx/model_quantized.onnx",
                    "onnx/model.onnx",
                    "model_quantized.onnx",
                ),
            ),
        ),
        tokenizer_candidates=("tokenizer.json", "onnx/tokenizer.json"),
        config_candidates=("config.json", "onnx/config.json"),
    ),
    RepoModelSpec(
        model_id="decima-small",
        folder_names=("decima-small",),
        onnx_mappings=(
            (
                "encoder.onnx",
                (
                    "encoder.onnx",
                    "onnx/int8/encoder.onnx",
                    "onnx/encoder.onnx",
                ),
            ),
            (
                "scorer.onnx",
                (
                    "scorer.onnx",
                    "onnx/int8/scorer.onnx",
                    "onnx/scorer.onnx",
                ),
            ),
        ),
        tokenizer_candidates=(
            "tokenizer.json",
            "onnx/int8/tokenizer/tokenizer.json",
            "onnx/int8/tokenizer.json",
            "onnx/fp32/tokenizer/tokenizer.json",
            "pytorch/encoder/tokenizer.json",
        ),
        config_candidates=(
            "config.json",
            "onnx/int8/config.json",
            "pytorch/encoder/config.json",
        ),
    ),
    RepoModelSpec(
        model_id="bekko-17m",
        folder_names=("bekko-17m", "bekko-system-one-v0-17m"),
        onnx_mappings=(
            (
                "model.onnx",
                (
                    "model.onnx",
                    "onnx_browser/model.onnx",
                    "onnx/model_quantized.onnx",
                    "onnx/model.onnx",
                ),
            ),
        ),
        tokenizer_candidates=(
            "tokenizer.json",
            "onnx_browser/tokenizer.json",
            "onnx/tokenizer.json",
        ),
        config_candidates=(
            "config.json",
            "onnx_browser/config.json",
            "onnx/config.json",
        ),
    ),
    RepoModelSpec(
        model_id="bekko-68m",
        folder_names=("bekko-68m", "bekko-system-one-v0-68m"),
        onnx_mappings=(
            (
                "model.onnx",
                (
                    "model.onnx",
                    "onnx_browser/model.onnx",
                    "onnx/model_quantized.onnx",
                    "onnx/model.onnx",
                    "model_quantized.onnx",
                ),
            ),
        ),
        tokenizer_candidates=(
            "tokenizer.json",
            "onnx_browser/tokenizer.json",
            "onnx/tokenizer.json",
        ),
        config_candidates=(
            "config.json",
            "onnx_browser/config.json",
            "onnx/config.json",
        ),
    ),
)


def _first_existing(root: Path, candidates: tuple[str, ...]) -> Path | None:
    for rel in candidates:
        candidate = root / rel
        if candidate.is_file():
            return candidate
    return None


def _sync_single_model(src_root: Path, dst_root: Path, spec: RepoModelSpec) -> bool:
    repo_dir = next(
        (src_root / name for name in spec.folder_names if (src_root / name).is_dir()),
        None,
    )
    if repo_dir is None:
        return False

    primary_name, primary_candidates = spec.onnx_mappings[0]
    primary_onnx = _first_existing(repo_dir, primary_candidates)
    tokenizer_path = _first_existing(repo_dir, spec.tokenizer_candidates)
    if primary_onnx is None or tokenizer_path is None:
        return False

    dst_dir = dst_root / spec.model_id
    dst_dir.mkdir(parents=True, exist_ok=True)
    shutil.copy2(primary_onnx, dst_dir / primary_name)
    for extra_name, extra_candidates in spec.onnx_mappings[1:]:
        extra_src = _first_existing(repo_dir, extra_candidates)
        if extra_src is not None:
            shutil.copy2(extra_src, dst_dir / extra_name)
    shutil.copy2(tokenizer_path, dst_dir / "tokenizer.json")
    config_path = _first_existing(repo_dir, spec.config_candidates)
    if config_path is not None:
        shutil.copy2(config_path, dst_dir / "config.json")
    return True


def sync_decision_models(src_root: Path, dst_root: Path) -> list[str]:
    """Copy and normalize local decision model repos from ``src_root`` into ``dst_root``.

    Supports both normalized ``<model_id>/`` folders and raw Hugging Face clone layouts
    (e.g. ``safedecide-140m/onnx/``, ``decima-small/onnx/int8/``, ``bekko-system-one-v0-17m/onnx_browser/``).

    Args:
        src_root: Parent directory containing model repo subdirectories.
        dst_root: Destination ``assets/decision_models/`` directory.

    Returns:
        List of model IDs synced into ``dst_root``.
    """
    if not src_root.is_dir():
        return []

    return [
        spec.model_id
        for spec in REPO_MODEL_SPECS
        if _sync_single_model(src_root, dst_root, spec)
    ]


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Sync local Tier 1.5 ONNX decision model repos into assets/decision_models/ "
            "for assets-v1 packaging."
        )
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=REPO_ROOT / "assets" / "decision_models",
        help="Destination directory (default: assets/decision_models/).",
    )
    parser.add_argument(
        "--from-dir",
        type=Path,
        default=REPO_ROOT.parent,
        help="Parent directory containing cloned model repos (default: parent of word-gremlin repo).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """Entry point for staging Tier 1.5 ONNX decision models into ``assets/decision_models/``.

    Args:
        argv: Optional CLI argument list (defaults to ``sys.argv[1:]``).

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args(argv)
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    try:
        synced = sync_decision_models(args.from_dir.resolve(), out_dir)
        if synced:
            print(f"Synced decision models into {out_dir}: {', '.join(synced)}")
        else:
            print(
                f"No decision models found under {args.from_dir.resolve()} "
                "(pass --from-dir <path> or place <model_id>/ folders directly in assets/decision_models/)."
            )
    except Exception as exc:
        print(f"ALERT: Failed to sync decision models: {exc}", file=sys.stderr)
        return 1

    print("\nNext steps:")
    print(r"  .\.venv\Scripts\python.exe scripts/app_scripts/pack_ci_assets.py")
    print(r"  .\scripts\app_scripts\upload_ci_assets.ps1")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
