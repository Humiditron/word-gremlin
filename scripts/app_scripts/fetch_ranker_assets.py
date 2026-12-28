#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       fetch_ranker_assets.py            ||#
#||  Abstract:   Sync Ettin GEC ONNX model assets. ||#
#||  Date:       12/27/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Sync staged Ettin-68M GEC ONNX bundles into assets/ranker_models/ for assets-v1 packaging."""

__all__ = [
    "ETTIN_GEC_MODEL_ID",
    "ETTIN_GEC_REQUIRED_FILES",
    "REPO_MODEL_SPECS",
    "BundleFileChecksum",
    "SHA256SumsManifest",
    "main",
    "sync_ranker_models",
    "verify_bundle_sha256sums",
]

import argparse
import json
import shutil
import sys
import zipfile
from dataclasses import dataclass
from pathlib import Path

from _app_common import REPO_ROOT, sha256_file
from pydantic import BaseModel, ConfigDict, Field, ValidationError

ETTIN_GEC_MODEL_ID = "ettin-gec-int8"
ETTIN_GEC_REQUIRED_FILES: tuple[str, ...] = (
    "ettin_gec_int8.onnx",
    "tokenizer.json",
    "tag_vocab.json",
    "calibration_lock.json",
    "SHA256SUMS.json",
)
LEGACY_MODEL_IDS: tuple[str, ...] = ("distilbert-mlm-int8",)


@dataclass(frozen=True, slots=True)
class RepoModelSpec:
    """Mapping from a staged release archive or directory into assets/ranker_models/<model_id>/."""

    model_id: str
    folder_names: tuple[str, ...]
    zip_glob: str
    required_files: tuple[str, ...]


REPO_MODEL_SPECS: tuple[RepoModelSpec, ...] = (
    RepoModelSpec(
        model_id=ETTIN_GEC_MODEL_ID,
        folder_names=(ETTIN_GEC_MODEL_ID, "ettin_gec"),
        zip_glob="release_v*.zip",
        required_files=ETTIN_GEC_REQUIRED_FILES,
    ),
)


class BundleFileChecksum(BaseModel):
    """Single file integrity entry inside ``SHA256SUMS.json``."""

    model_config = ConfigDict(frozen=True)

    bytes: int = Field(ge=0)
    sha256: str = Field(pattern=r"^[0-9a-fA-F]{64}$")


class SHA256SumsManifest(BaseModel):
    """Parsed ``SHA256SUMS.json`` bundle integrity manifest."""

    model_config = ConfigDict(frozen=True)

    version: str = Field(min_length=1)
    track: str = ""
    files: dict[str, BundleFileChecksum] = Field(min_length=1)


class V1ReleaseManifest(BaseModel):
    """Parsed ``manifest.json`` from ``SPEC-WG-GEC-V1-001`` release archives."""

    model_config = ConfigDict(frozen=True)

    release_version: str = Field(min_length=1)
    files: dict[str, BundleFileChecksum] = Field(min_length=1)


def _verify_zip_sidecar(zip_path: Path) -> None:
    sidecar = zip_path.with_name(f"{zip_path.name}.sha256")
    if not sidecar.is_file():
        return
    raw = sidecar.read_text(encoding="utf-8").strip()
    if not raw:
        raise ValueError(f"Empty SHA-256 sidecar file: {sidecar}")
    expected = raw.split()[0].lower()
    actual = sha256_file(zip_path).lower()
    if actual != expected:
        raise ValueError(
            f"SHA-256 mismatch for {zip_path.name}: expected {expected}, got {actual}"
        )


def verify_bundle_sha256sums(bundle_dir: Path) -> SHA256SumsManifest:
    """Verify every file in ``bundle_dir`` against ``SHA256SUMS.json``.

    Args:
        bundle_dir: Extracted Ettin GEC model directory.

    Returns:
        The validated ``SHA256SumsManifest``.

    Raises:
        FileNotFoundError: If ``SHA256SUMS.json`` or a required bundle file is missing.
        ValueError: If ``SHA256SUMS.json`` is malformed or any file size/digest mismatches.
    """
    sums_path = bundle_dir / "SHA256SUMS.json"
    if not sums_path.is_file():
        raise FileNotFoundError(f"Missing SHA256SUMS.json in {bundle_dir}")

    try:
        manifest = SHA256SumsManifest.model_validate_json(
            sums_path.read_text(encoding="utf-8")
        )
    except ValidationError as exc:
        raise ValueError(f"Malformed SHA256SUMS.json ({sums_path}): {exc}") from exc

    required_payloads = {
        name for name in ETTIN_GEC_REQUIRED_FILES if name != "SHA256SUMS.json"
    }
    missing_entries = sorted(required_payloads - manifest.files.keys())
    if missing_entries:
        raise ValueError(
            f"SHA256SUMS.json ({sums_path}) omits required files: {', '.join(missing_entries)}"
        )

    for filename, entry in manifest.files.items():
        if Path(filename).name != filename or filename in {".", ".."}:
            raise ValueError(
                f"Unsafe path '{filename}' in SHA256SUMS.json ({sums_path})"
            )
        target = bundle_dir / filename
        if not target.is_file():
            raise FileNotFoundError(
                f"Missing bundle file '{filename}' referenced by {sums_path}"
            )
        actual_size = target.stat().st_size
        if actual_size != entry.bytes:
            raise ValueError(
                f"Size mismatch for {target}: expected {entry.bytes} bytes, got {actual_size}"
            )
        expected = entry.sha256.lower()
        actual = sha256_file(target).lower()
        if actual != expected:
            raise ValueError(
                f"SHA-256 mismatch for {target}: expected {expected}, got {actual}"
            )

    return manifest


def _write_v1_zip_members(zf: zipfile.ZipFile, zip_path: Path, dst_dir: Path) -> None:
    v1_required = (
        "ettin_gec_int8.onnx",
        "tokenizer.json",
        "tag_vocab.json",
        "calibration.json",
        "manifest.json",
    )
    names = set(zf.namelist())
    missing = [req for req in v1_required if req not in names]
    if missing:
        raise FileNotFoundError(
            f"Archive {zip_path} is missing required v1 files: {', '.join(missing)}"
        )
    try:
        manifest = V1ReleaseManifest.model_validate_json(
            zf.read("manifest.json").decode("utf-8")
        )
    except ValidationError as exc:
        raise ValueError(f"Malformed manifest.json in {zip_path}: {exc}") from exc

    v1_map = (
        ("ettin_gec_int8.onnx", "ettin_gec_int8.onnx"),
        ("tokenizer.json", "tokenizer.json"),
        ("tag_vocab.json", "tag_vocab.json"),
        ("calibration.json", "calibration_lock.json"),
    )
    sums_files: dict[str, dict[str, object]] = {}
    for src_name, dst_name in v1_map:
        entry = manifest.files.get(src_name)
        if entry is None:
            raise ValueError(
                f"manifest.json in {zip_path} omits required file '{src_name}'"
            )
        (dst_dir / dst_name).write_bytes(zf.read(src_name))
        sums_files[dst_name] = {"bytes": entry.bytes, "sha256": entry.sha256}

    sums_payload = {
        "version": manifest.release_version,
        "track": "track_a_commercial",
        "files": sums_files,
    }
    (dst_dir / "SHA256SUMS.json").write_text(
        json.dumps(sums_payload, indent=2) + "\n", encoding="utf-8"
    )


def _write_zip_members(
    zip_path: Path, dst_dir: Path, required_files: tuple[str, ...]
) -> None:
    with zipfile.ZipFile(zip_path, "r") as zf:
        names = set(zf.namelist())
        if "SHA256SUMS.json" not in names and "manifest.json" in names:
            _write_v1_zip_members(zf, zip_path, dst_dir)
            return
        missing = [req for req in required_files if req not in names]
        if missing:
            raise FileNotFoundError(
                f"Archive {zip_path} is missing required files: {', '.join(missing)}"
            )
        for req in required_files:
            (dst_dir / req).write_bytes(zf.read(req))


def _extract_from_zip(zip_path: Path, dst_dir: Path, spec: RepoModelSpec) -> None:
    _verify_zip_sidecar(zip_path)
    tmp_dir = dst_dir.with_name(f".{dst_dir.name}.tmp")
    if tmp_dir.exists():
        shutil.rmtree(tmp_dir)
    tmp_dir.mkdir(parents=True, exist_ok=True)
    try:
        _write_zip_members(zip_path, tmp_dir, spec.required_files)
        verify_bundle_sha256sums(tmp_dir)
        if dst_dir.exists():
            shutil.rmtree(dst_dir)
        tmp_dir.replace(dst_dir)
    except BaseException:
        if tmp_dir.exists():
            shutil.rmtree(tmp_dir, ignore_errors=True)
        raise


def _copy_from_dir(repo_dir: Path, dst_dir: Path, spec: RepoModelSpec) -> None:
    missing = [req for req in spec.required_files if not (repo_dir / req).is_file()]
    if missing:
        raise FileNotFoundError(
            f"Directory {repo_dir} is missing required files: {', '.join(missing)}"
        )
    tmp_dir = dst_dir.with_name(f".{dst_dir.name}.tmp")
    if tmp_dir.exists():
        shutil.rmtree(tmp_dir)
    tmp_dir.mkdir(parents=True, exist_ok=True)
    try:
        for req in spec.required_files:
            shutil.copy2(repo_dir / req, tmp_dir / req)
        verify_bundle_sha256sums(tmp_dir)
        if dst_dir.exists():
            shutil.rmtree(dst_dir)
        tmp_dir.replace(dst_dir)
    except BaseException:
        if tmp_dir.exists():
            shutil.rmtree(tmp_dir, ignore_errors=True)
        raise


def _sync_single_model(src_root: Path, dst_root: Path, spec: RepoModelSpec) -> bool:
    dst_dir = dst_root / spec.model_id

    zips = sorted(p for p in src_root.glob(spec.zip_glob) if p.is_file())
    if zips:
        _extract_from_zip(zips[-1], dst_dir, spec)
        return True

    repo_dir = next(
        (src_root / name for name in spec.folder_names if (src_root / name).is_dir()),
        None,
    )
    if repo_dir is not None:
        _copy_from_dir(repo_dir, dst_dir, spec)
        return True

    if all((src_root / req).is_file() for req in spec.required_files):
        _copy_from_dir(src_root, dst_dir, spec)
        return True

    return False


def _prune_legacy_models(dst_root: Path) -> None:
    for legacy_id in LEGACY_MODEL_IDS:
        legacy_dir = dst_root / legacy_id
        if legacy_dir.is_dir():
            shutil.rmtree(legacy_dir)


def sync_ranker_models(src_root: Path, dst_root: Path) -> list[str]:
    """Sync and SHA-256-verify staged Ettin GEC model bundles from ``src_root`` into ``dst_root``.

    Supports staged ``release_v*.zip`` archives (with optional ``.sha256`` sidecar) as well as
    extracted ``ettin-gec-int8/`` directories containing ``SHA256SUMS.json``.

    Args:
        src_root: Staging directory (default: ``assets/.ettin_gec``).
        dst_root: Destination ``assets/ranker_models/`` directory.

    Returns:
        List of model IDs synced into ``dst_root``.
    """
    if not src_root.is_dir():
        return []

    dst_root.mkdir(parents=True, exist_ok=True)
    synced = [
        spec.model_id
        for spec in REPO_MODEL_SPECS
        if _sync_single_model(src_root, dst_root, spec)
    ]
    if synced:
        _prune_legacy_models(dst_root)
    return synced


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Sync staged Ettin-68M GEC ONNX bundles into assets/ranker_models/ "
            "for assets-v1 packaging."
        )
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=REPO_ROOT / "assets" / "ranker_models",
        help="Destination directory (default: assets/ranker_models/).",
    )
    parser.add_argument(
        "--from-dir",
        type=Path,
        default=REPO_ROOT / "assets" / ".ettin_gec",
        help="Stage directory containing release_v*.zip or extracted bundle (default: assets/.ettin_gec).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """Entry point for staging Ettin-68M GEC bundles into ``assets/ranker_models/``.

    Args:
        argv: Optional CLI argument list (defaults to ``sys.argv[1:]``).

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args(argv)
    out_dir = args.out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    try:
        synced = sync_ranker_models(args.from_dir.resolve(), out_dir)
        if synced:
            print(f"Synced ranker models into {out_dir}: {', '.join(synced)}")
        else:
            print(
                f"No Ettin GEC bundles found under {args.from_dir.resolve()} "
                "(pass --from-dir <path> or place release_v*.zip in assets/.ettin_gec/)."
            )
    except Exception as exc:
        print(f"ALERT: Failed to sync ranker models: {exc}", file=sys.stderr)
        return 1

    print("\nNext steps:")
    print(r"  .\.venv\Scripts\python.exe scripts/app_scripts/pack_ci_assets.py")
    print(r"  .\scripts\app_scripts\upload_ci_assets.ps1")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
