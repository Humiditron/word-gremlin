#!/usr/bin/env python3
"""Stage static binary assets (dict.db.zst, lexicon.fst, pocket_tts.zip, skins.zip, SHA256SUMS.txt) for GitHub Release hosting."""

__all__ = [
    "REQUIRED_TTS_FILES",
    "ZSTD_MAGIC",
    "main",
    "pack_pocket_tts_zip",
    "pack_skins_zip",
    "sha256_file",
    "stage_ci_assets",
]

import argparse
import hashlib
import shutil
import sys
import zipfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"
REQUIRED_TTS_FILES = (
    Path("LICENSE-POCKET-TTS.md"),
    Path("languages/english_18m_refl_2026-10/model.safetensors"),
    Path("languages/english_18m_refl_2026-10/tokenizer.model"),
    Path("languages/english_2026-10/model.safetensors"),
    Path("languages/english_2026-09/tokenizer.model"),
)


def sha256_file(path: Path) -> str:
    """Compute the lowercase hexadecimal SHA-256 digest of a file."""
    hasher = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def pack_pocket_tts_zip(tts_dir: Path, dst_zip: Path) -> Path:
    """Pack ``assets/pocket_tts`` into a store-only (uncompressed) ZIP archive.

    Safetensors model weights are floating-point tensors that barely compress,
    so ``ZIP_STORED`` avoids wasted CPU while keeping extraction near-instant.
    """
    if not tts_dir.is_dir():
        raise FileNotFoundError(f"Missing Pocket TTS directory: {tts_dir}")
    for rel in REQUIRED_TTS_FILES:
        if not (tts_dir / rel).is_file():
            raise FileNotFoundError(
                f"Missing required Pocket TTS file: {tts_dir / rel}"
            )

    files = sorted(p for p in tts_dir.rglob("*") if p.is_file())
    tmp_zip = dst_zip.with_name(f".{dst_zip.name}.tmp")
    tmp_zip.unlink(missing_ok=True)
    try:
        with zipfile.ZipFile(tmp_zip, "w", compression=zipfile.ZIP_STORED) as zf:
            for file_path in files:
                arcname = file_path.relative_to(tts_dir).as_posix()
                zf.write(file_path, arcname=arcname)
        tmp_zip.replace(dst_zip)
    except BaseException:
        tmp_zip.unlink(missing_ok=True)
        raise
    return dst_zip


def pack_skins_zip(skins_dir: Path, dst_zip: Path) -> Path:
    """Pack ``assets/skins/*.wgs`` into a store-only (uncompressed) ZIP archive.

    ``.wgs`` archives are already Zstd-compressed with 64-byte-aligned raw
    ``.safetensors`` payloads, so ``ZIP_STORED`` avoids double-compression.
    """
    if not skins_dir.is_dir():
        raise FileNotFoundError(f"Missing skins directory: {skins_dir}")
    wgs_files = sorted(skins_dir.glob("*.wgs"))
    if not wgs_files:
        raise FileNotFoundError(f"No .wgs skin archives found in: {skins_dir}")

    tmp_zip = dst_zip.with_name(f".{dst_zip.name}.tmp")
    tmp_zip.unlink(missing_ok=True)
    try:
        with zipfile.ZipFile(tmp_zip, "w", compression=zipfile.ZIP_STORED) as zf:
            for file_path in wgs_files:
                zf.write(file_path, arcname=file_path.name)
        tmp_zip.replace(dst_zip)
    except BaseException:
        tmp_zip.unlink(missing_ok=True)
        raise
    return dst_zip


def stage_ci_assets(assets_dir: Path, out_dir: Path) -> list[tuple[str, str, int]]:
    """Stage ``dict.db.zst``, ``lexicon.fst``, ``pocket_tts.zip``, ``skins.zip``, and ``SHA256SUMS.txt``."""
    src_zst = assets_dir / "dict.db.zst"
    src_fst = assets_dir / "lexicon.fst"
    src_tts = assets_dir / "pocket_tts"
    src_skins = assets_dir / "skins"

    if not src_zst.is_file():
        raise FileNotFoundError(
            f"Missing {src_zst}. Run package_release.py once or compress assets/dict.db with zstd -19."
        )
    with src_zst.open("rb") as fh:
        if fh.read(4) != ZSTD_MAGIC:
            raise ValueError(f"{src_zst} is not a valid Zstd archive.")
    if not src_fst.is_file():
        raise FileNotFoundError(f"Missing {src_fst}.")

    out_dir.mkdir(parents=True, exist_ok=True)
    dst_zst = out_dir / "dict.db.zst"
    dst_fst = out_dir / "lexicon.fst"
    dst_tts = out_dir / "pocket_tts.zip"
    dst_skins = out_dir / "skins.zip"

    shutil.copy2(src_zst, dst_zst)
    shutil.copy2(src_fst, dst_fst)
    pack_pocket_tts_zip(src_tts, dst_tts)
    pack_skins_zip(src_skins, dst_skins)

    staged = (dst_zst, dst_fst, dst_tts, dst_skins)
    manifest_rows: list[tuple[str, str, int]] = []
    lines: list[str] = []
    for artifact in staged:
        digest = sha256_file(artifact)
        size = artifact.stat().st_size
        manifest_rows.append((artifact.name, digest, size))
        lines.append(f"{digest}  {artifact.name}")

    sums_path = out_dir / "SHA256SUMS.txt"
    sums_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return manifest_rows


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Stage static CI release assets (dict.db.zst, lexicon.fst, "
            "pocket_tts.zip, skins.zip, SHA256SUMS.txt)."
        )
    )
    parser.add_argument(
        "--assets-dir",
        type=Path,
        default=REPO_ROOT / "assets",
        help="Source assets directory (default: assets/).",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=REPO_ROOT / "release" / "ci-assets",
        help="Output staging directory (default: release/ci-assets/).",
    )
    parser.add_argument(
        "--tag",
        default="assets-v1",
        help="Target GitHub release tag printed in upload instructions (default: assets-v1).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """Entry point for staging CI release assets."""
    args = _build_parser().parse_args(argv)
    try:
        rows = stage_ci_assets(args.assets_dir.resolve(), args.out_dir.resolve())
    except Exception as exc:
        print(f"ALERT: Failed to stage CI assets: {exc}", file=sys.stderr)
        return 1

    out_rel = args.out_dir
    print(f"Staged CI assets in {args.out_dir.resolve()}:")
    total_bytes = 0
    for name, digest, size in rows:
        total_bytes += size
        print(
            f"  - {name:<16} {size / (1024 * 1024):6.2f} MiB  sha256:{digest[:16]}..."
        )
    print(
        f"  - {'SHA256SUMS.txt':<16} ({len(rows)} entries) | Total: {total_bytes / (1024 * 1024):.2f} MiB"
    )
    print("\nCreate the GitHub Release (first time):")
    print(
        f'  gh release create {args.tag} "{out_rel / "dict.db.zst"}" "{out_rel / "lexicon.fst"}" '
        f'"{out_rel / "pocket_tts.zip"}" "{out_rel / "skins.zip"}" "{out_rel / "SHA256SUMS.txt"}" '
        f'--title "Static Assets ({args.tag})" --notes "Pre-built dictionary, FST lexicon, Pocket TTS weights, and .wgs skins for CI release builds."'
    )
    print("\nOr update existing release assets in place:")
    print(
        f'  gh release upload {args.tag} "{out_rel / "dict.db.zst"}" "{out_rel / "lexicon.fst"}" '
        f'"{out_rel / "pocket_tts.zip"}" "{out_rel / "skins.zip"}" "{out_rel / "SHA256SUMS.txt"}" --clobber'
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
