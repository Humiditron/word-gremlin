#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       pack_ci_assets.py                 ||#
#||  Abstract:   Stage CI release asset bundles.   ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Stage static binary asset chunks (lexical.zip, pocket_tts_bundle.zip, skins.zip, ranker_models.zip, assets.sha256) for GitHub Release hosting."""

__all__ = [
    "GGUF_CHECKPOINTS",
    "GGUF_QUANT_TARGETS",
    "LEXICAL_CHUNK_ZIP",
    "POCKET_TTS_BUNDLE_ZIP",
    "RANKER_BUNDLE_ALLOWED_NAMES",
    "RANKER_MODELS_CHUNK_ZIP",
    "RANKER_MODELS_DIR_NAME",
    "RANKER_MODEL_IDS",
    "REQUIRED_TTS_FILES",
    "ZSTD_MAGIC",
    "ensure_pocket_tts_ggufs",
    "main",
    "pack_pocket_tts_zip",
    "pack_ranker_model_zip",
    "pack_skins_zip",
    "pack_stored_chunk_zip",
    "sha256_file",
    "stage_ci_assets",
    "stage_ranker_assets",
    "stage_standalone_tts_ggufs",
]

import argparse
import json
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

from _app_common import REPO_ROOT, ZSTD_MAGIC, atomic_write_text, sha256_file
from fetch_ranker_assets import (
    ETTIN_GEC_MODEL_ID,
    ETTIN_GEC_REQUIRED_FILES,
    sync_ranker_models,
    verify_bundle_sha256sums,
)

GGUF_HASH_MANIFEST = ".gguf_hashes.json"
GGUF_CONVERTER_FLAGS = ("--force-bf16", "--no-mimi-encoder")
GGUF_CHECKPOINTS = (
    Path("languages/english_18m_refl_2026-10"),
    Path("languages/english_2026-10"),
)
GGUF_QUANT_TARGETS: tuple[tuple[str, str], ...] = (
    ("q8_0", "model.q8.gguf"),
    ("q4_0", "model.q4.gguf"),
)
REQUIRED_TTS_FILES = (
    Path("LICENSE-POCKET-TTS.md"),
    Path("languages/english_18m_refl_2026-10/tokenizer.model"),
    Path("languages/english_2026-09/tokenizer.model"),
)
EXCLUDED_TTS_NAMES = frozenset({"model.safetensors", GGUF_HASH_MANIFEST})
RANKER_MODELS_DIR_NAME = "ranker_models"
RANKER_MODEL_IDS = (ETTIN_GEC_MODEL_ID,)
RANKER_BUNDLE_ALLOWED_NAMES = frozenset(ETTIN_GEC_REQUIRED_FILES)
MIN_ONNX_FILE_BYTES = 64
LEXICAL_CHUNK_ZIP = "lexical.zip"
POCKET_TTS_BUNDLE_ZIP = "pocket_tts_bundle.zip"
RANKER_MODELS_CHUNK_ZIP = "ranker_models.zip"


def _resolve_ptts_manifest(repo_root: Path) -> Path:
    """Locate the pinned ``ptts`` crate manifest via ``cargo metadata``."""
    proc = subprocess.run(
        ["cargo", "metadata", "--format-version", "1"],
        cwd=repo_root,
        capture_output=True,
        text=True,
        timeout=60,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"cargo metadata failed (exit {proc.returncode}): {proc.stderr.strip()}"
        )
    meta = json.loads(proc.stdout)
    for pkg in meta.get("packages", ()):
        if pkg.get("name") == "ptts":
            manifest = Path(pkg["manifest_path"])
            if manifest.is_file():
                return manifest
    raise FileNotFoundError(
        "Could not locate pinned 'ptts' package in cargo metadata. "
        "Run 'cargo fetch' in the repository root first."
    )


def _load_gguf_hash_cache(cache_path: Path) -> dict[str, dict[str, object]]:
    if not cache_path.is_file():
        return {}
    try:
        data = json.loads(cache_path.read_text(encoding="utf-8"))
        return data if isinstance(data, dict) else {}
    except OSError, json.JSONDecodeError:
        return {}


def _save_gguf_hash_cache(
    cache_path: Path, cache: dict[str, dict[str, object]]
) -> None:
    atomic_write_text(cache_path, json.dumps(cache, indent=2, sort_keys=True) + "\n")


def _invoke_quantize(
    cmd: list[str], *, repo_root: Path, label: str, timeout: float = 600.0
) -> None:
    proc = subprocess.run(cmd, cwd=repo_root, timeout=timeout, check=False)
    if proc.returncode != 0:
        raise RuntimeError(
            f"xn-ptts quantize failed for {label} (exit {proc.returncode})"
        )


def _quantize_single_gguf(
    *,
    ptts_manifest: Path,
    src_st: Path,
    dst_gguf: Path,
    quant_arg: str,
    repo_root: Path,
) -> str:
    tmp_gguf = dst_gguf.with_name(f".{dst_gguf.name}.tmp")
    tmp_gguf.unlink(missing_ok=True)
    label = f"{src_st.parent.name}/{dst_gguf.name}"
    cmd = [
        "cargo",
        "run",
        "--release",
        "--manifest-path",
        str(ptts_manifest),
        "--example",
        "quantize",
        "--",
        str(src_st),
        str(tmp_gguf),
        "--quant",
        quant_arg,
        *GGUF_CONVERTER_FLAGS,
    ]
    try:
        _invoke_quantize(cmd, repo_root=repo_root, label=label)
        tmp_gguf.replace(dst_gguf)
    except BaseException:
        tmp_gguf.unlink(missing_ok=True)
        raise
    return sha256_file(dst_gguf)


def _is_cached_gguf_valid(
    dst_gguf: Path,
    cached_outputs: dict[str, object],
    *,
    src_matches: bool,
) -> bool:
    return (
        src_matches
        and dst_gguf.is_file()
        and cached_outputs.get(dst_gguf.name) == sha256_file(dst_gguf)
    )


def _ensure_checkpoint_ggufs(
    ckpt_dir: Path,
    cache_key: str,
    entry: dict[str, object],
    *,
    repo_root: Path,
    force: bool,
) -> tuple[dict[str, object] | None, bool]:
    """Ensure q8/q4 GGUFs exist for one checkpoint; returns ``(new_entry, dirty)``."""
    src_st = ckpt_dir / "model.safetensors"
    if not src_st.is_file():
        if not force and all(
            (ckpt_dir / fname).is_file() for _, fname in GGUF_QUANT_TARGETS
        ):
            return None, False
        raise FileNotFoundError(
            f"Missing source safetensors checkpoint {src_st} needed to build GGUF weights."
        )

    flags_list = list(GGUF_CONVERTER_FLAGS)
    src_sha = sha256_file(src_st)
    raw_outputs = entry.get("outputs")
    cached_outputs = raw_outputs if isinstance(raw_outputs, dict) else {}
    src_matches = (
        not force
        and entry.get("source_sha256") == src_sha
        and entry.get("flags") == flags_list
    )

    ptts_manifest: Path | None = None
    outputs_hashes: dict[str, str] = {}
    dirty = False
    for quant_arg, filename in GGUF_QUANT_TARGETS:
        dst_gguf = ckpt_dir / filename
        if _is_cached_gguf_valid(dst_gguf, cached_outputs, src_matches=src_matches):
            outputs_hashes[filename] = str(cached_outputs[filename])
            print(f"Skipping {cache_key}/{filename} (hash match)")
            continue
        ptts_manifest = ptts_manifest or _resolve_ptts_manifest(repo_root)
        print(
            f"Quantizing {cache_key}/model.safetensors -> {filename} ({quant_arg})..."
        )
        outputs_hashes[filename] = _quantize_single_gguf(
            ptts_manifest=ptts_manifest,
            src_st=src_st,
            dst_gguf=dst_gguf,
            quant_arg=quant_arg,
            repo_root=repo_root,
        )
        dirty = True

    new_entry: dict[str, object] = {
        "source_sha256": src_sha,
        "flags": flags_list,
        "outputs": outputs_hashes,
    }
    return new_entry, dirty or (entry != new_entry)


def ensure_pocket_tts_ggufs(
    tts_dir: Path,
    *,
    repo_root: Path = REPO_ROOT,
    force: bool = False,
) -> None:
    """Build ``model.q8.gguf`` and ``model.q4.gguf`` from ``model.safetensors`` on demand.

    Skips conversion for any checkpoint whose source ``model.safetensors`` SHA-256
    and converter flags match ``.gguf_hashes.json`` and whose target GGUFs exist
    with matching digests. Fails loudly if a required GGUF is missing and its
    source ``model.safetensors`` is not present.

    Args:
        tts_dir: Source ``assets/pocket_tts`` directory.
        repo_root: Repository root used to resolve the pinned ``ptts`` crate.
        force: When True, rebuild GGUF checkpoints even on SHA-256 cache match.

    Raises:
        FileNotFoundError: If a required GGUF and its source safetensors are missing.
    """
    cache_path = tts_dir / GGUF_HASH_MANIFEST
    cache = _load_gguf_hash_cache(cache_path)
    cache_dirty = False

    for checkpoint_rel in GGUF_CHECKPOINTS:
        cache_key = checkpoint_rel.as_posix()
        raw_entry = cache.get(cache_key)
        entry = raw_entry if isinstance(raw_entry, dict) else {}
        new_entry, dirty = _ensure_checkpoint_ggufs(
            tts_dir / checkpoint_rel,
            cache_key,
            entry,
            repo_root=repo_root,
            force=force,
        )
        if new_entry is not None and dirty:
            cache[cache_key] = new_entry
            cache_dirty = True

    if cache_dirty:
        _save_gguf_hash_cache(cache_path, cache)


def pack_pocket_tts_zip(
    tts_dir: Path,
    dst_zip: Path,
    *,
    quantize: bool = True,
    force_quantize: bool = False,
) -> Path:
    """Pack ``assets/pocket_tts`` metadata, tokenizers, and voice embeddings into a ZIP.

    Excludes both ``*.gguf`` and ``model.safetensors`` checkpoints so the
    release bundle stays lightweight and the app fetches only the selected GGUF.

    Args:
        tts_dir: Source ``assets/pocket_tts`` directory.
        dst_zip: Output ZIP path to write atomically.
        quantize: When True, build missing or stale GGUF checkpoints first.
        force_quantize: When True, force GGUF re-quantization.

    Returns:
        Path to the written ``dst_zip`` archive.

    Raises:
        FileNotFoundError: If ``tts_dir`` or a required metadata file is missing.
    """
    if not tts_dir.is_dir():
        raise FileNotFoundError(f"Missing Pocket TTS directory: {tts_dir}")
    if quantize:
        ensure_pocket_tts_ggufs(tts_dir, force=force_quantize)
    for rel in REQUIRED_TTS_FILES:
        if not (tts_dir / rel).is_file():
            raise FileNotFoundError(
                f"Missing required Pocket TTS file: {tts_dir / rel}"
            )

    files = sorted(
        p
        for p in tts_dir.rglob("*")
        if p.is_file()
        and p.name not in EXCLUDED_TTS_NAMES
        and p.suffix.lower() != ".gguf"
        and not p.name.endswith(".tmp")
    )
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


def stage_standalone_tts_ggufs(tts_dir: Path, out_dir: Path) -> list[Path]:
    """Copy standalone Pocket TTS GGUF checkpoints into ``out_dir`` for on-demand fetch.

    Args:
        tts_dir: Source ``assets/pocket_tts`` directory.
        out_dir: Staging directory for flattened GGUF artifacts.

    Returns:
        List of staged GGUF file paths.

    Raises:
        FileNotFoundError: If any expected GGUF checkpoint is missing.
    """
    staged: list[Path] = []
    for checkpoint_rel in GGUF_CHECKPOINTS:
        for quant_arg, filename in GGUF_QUANT_TARGETS:
            src = tts_dir / checkpoint_rel / filename
            if not src.is_file():
                raise FileNotFoundError(
                    f"Missing Pocket TTS GGUF checkpoint to stage: {src}"
                )
            quant_label = quant_arg.split("_", 1)[0]
            dst = out_dir / f"pocket_tts-{checkpoint_rel.name}-{quant_label}.gguf"
            shutil.copy2(src, dst)
            staged.append(dst)
    return staged


def pack_skins_zip(skins_dir: Path, dst_zip: Path) -> Path:
    """Pack ``assets/skins/*.wgs`` into a store-only (uncompressed) ZIP archive.

    Args:
        skins_dir: Source ``assets/skins`` directory containing ``.wgs`` archives.
        dst_zip: Output ZIP path to write atomically.

    Returns:
        Path to the written ``dst_zip`` archive.

    Raises:
        FileNotFoundError: If ``skins_dir`` is missing or contains no ``.wgs`` files.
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


def _validate_onnx_payload(path: Path) -> None:
    if path.stat().st_size < MIN_ONNX_FILE_BYTES:
        raise ValueError(
            f"ONNX file is too small ({path.stat().st_size} bytes): {path}"
        )
    with path.open("rb") as fh:
        prefix = fh.read(64).decode("utf-8", errors="ignore").lstrip().lower()
    if prefix.startswith(("<!doctype", "<html")):
        raise ValueError(f"ONNX file looks like an HTML error page: {path}")


def pack_ranker_model_zip(model_dir: Path, dst_zip: Path) -> Path:
    """Pack a validated Ettin-68M GEC ONNX model directory into a flat ZIP archive.

    Args:
        model_dir: Directory containing ``ettin_gec_int8.onnx``, ``tokenizer.json``,
            ``tag_vocab.json``, ``calibration_lock.json``, and ``SHA256SUMS.json``.
        dst_zip: Output ZIP path to write atomically.

    Returns:
        The written ``dst_zip`` path.

    Raises:
        FileNotFoundError: If required ONNX, tokenizer, vocab, calibration, or checksum files are missing.
        ValueError: If the ONNX payload is truncated/HTML-corrupted or SHA-256 verification fails.
    """
    primary_onnx = model_dir / "ettin_gec_int8.onnx"
    if not primary_onnx.is_file():
        raise FileNotFoundError(
            f"Missing ettin_gec_int8.onnx in ranker model directory: {model_dir}"
        )
    _validate_onnx_payload(primary_onnx)
    for required_name in ETTIN_GEC_REQUIRED_FILES:
        if not (model_dir / required_name).is_file():
            raise FileNotFoundError(
                f"Missing {required_name} in ranker model directory: {model_dir}"
            )
    verify_bundle_sha256sums(model_dir)

    files = sorted(
        p
        for p in model_dir.iterdir()
        if p.is_file() and p.name in RANKER_BUNDLE_ALLOWED_NAMES
    )
    tmp_zip = dst_zip.with_name(f".{dst_zip.name}.tmp")
    tmp_zip.unlink(missing_ok=True)
    try:
        with zipfile.ZipFile(
            tmp_zip, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6
        ) as zf:
            for file_path in files:
                zf.write(file_path, arcname=file_path.name)
        tmp_zip.replace(dst_zip)
    except BaseException:
        tmp_zip.unlink(missing_ok=True)
        raise
    return dst_zip


def stage_ranker_assets(ranker_dir: Path, out_dir: Path) -> list[Path]:
    """Stage optional Tier 1.5 ONNX ranker model ZIP bundles into ``out_dir``.

    Args:
        ranker_dir: Source ``assets/ranker_models`` directory.
        out_dir: Staging directory for per-model ZIP archives.

    Returns:
        List of staged ranker-model ZIP paths (empty when ``ranker_dir`` is absent).
    """
    if not ranker_dir.is_dir():
        return []

    staged: list[Path] = []
    for model_id in RANKER_MODEL_IDS:
        model_dir = ranker_dir / model_id
        if not model_dir.is_dir():
            continue
        dst_zip = out_dir / f"ranker-{model_id}.zip"
        pack_ranker_model_zip(model_dir, dst_zip)
        staged.append(dst_zip)

    return staged


def pack_stored_chunk_zip(
    entries: list[tuple[Path, str]],
    dst_zip: Path,
) -> Path:
    """Pack pre-compressed or binary asset files into a zero-compression (ZIP_STORED) chunk archive.

    Args:
        entries: Sequence of ``(source_path, archive_entry_name)`` pairs to store.
        dst_zip: Output ZIP path to write atomically.

    Returns:
        The written ``dst_zip`` path.

    Raises:
        ValueError: If ``entries`` is empty.
        FileNotFoundError: If any source file does not exist.
    """
    if not entries:
        raise ValueError(f"Cannot create empty stored chunk archive: {dst_zip}")

    for src_path, _arcname in entries:
        if not src_path.is_file():
            raise FileNotFoundError(f"Missing chunk member: {src_path}")

    tmp_zip = dst_zip.with_name(f".{dst_zip.name}.tmp")
    tmp_zip.unlink(missing_ok=True)
    try:
        with zipfile.ZipFile(tmp_zip, "w", compression=zipfile.ZIP_STORED) as zf:
            for src_path, arcname in entries:
                zf.write(src_path, arcname=arcname)
        tmp_zip.replace(dst_zip)
    except BaseException:
        tmp_zip.unlink(missing_ok=True)
        raise
    return dst_zip


def _cleanup_legacy_loose_assets(out_dir: Path) -> None:
    """Remove superseded loose asset files left over from older release layouts."""
    for name in (
        "dict.db.zst",
        "lexicon.fst",
        "phonetic.fst",
        "confusables.fst",
        "pocket_tts.zip",
    ):
        (out_dir / name).unlink(missing_ok=True)
    for pattern in ("pocket_tts-*.gguf", "ranker-*.zip"):
        for stale in out_dir.glob(pattern):
            stale.unlink(missing_ok=True)


def _validate_lexical_sources(assets_dir: Path) -> tuple[Path, Path, Path, Path]:
    """Verify ``dict.db.zst``, ``lexicon.fst``, ``phonetic.fst``, and ``confusables.fst`` exist."""
    src_zst = assets_dir / "dict.db.zst"
    src_fst = assets_dir / "lexicon.fst"
    src_phon = assets_dir / "phonetic.fst"
    src_conf = assets_dir / "confusables.fst"
    if not src_zst.is_file():
        raise FileNotFoundError(
            f"Missing {src_zst}. Run package_release.py once or compress assets/dict.db with zstd -19."
        )
    with src_zst.open("rb") as fh:
        if fh.read(4) != ZSTD_MAGIC:
            raise ValueError(f"{src_zst} is not a valid Zstd archive.")
    if not src_fst.is_file():
        raise FileNotFoundError(f"Missing {src_fst}.")
    if not src_phon.is_file():
        raise FileNotFoundError(f"Missing {src_phon}.")
    if not src_conf.is_file():
        raise FileNotFoundError(f"Missing {src_conf}.")
    return src_zst, src_fst, src_phon, src_conf


def _write_sha256_manifest(
    staged: list[Path], out_dir: Path
) -> list[tuple[str, str, int]]:
    """Compute SHA-256 digests for ``staged`` artifacts and write ``assets.sha256``."""
    manifest_rows: list[tuple[str, str, int]] = []
    lines: list[str] = []
    for artifact in staged:
        digest = sha256_file(artifact)
        size = artifact.stat().st_size
        manifest_rows.append((artifact.name, digest, size))
        lines.append(f"{digest}  {artifact.name}")
    atomic_write_text(out_dir / "assets.sha256", "\n".join(lines) + "\n")
    return manifest_rows


def stage_ci_assets(
    assets_dir: Path,
    out_dir: Path,
    *,
    quantize: bool = True,
    force_quantize: bool = False,
) -> list[tuple[str, str, int]]:
    """Stage zero-compression release chunks and ``assets.sha256``.

    Args:
        assets_dir: Source ``assets/`` directory.
        out_dir: Output staging directory (typically ``release/ci-assets``).
        quantize: When True, build missing or stale Pocket TTS GGUFs first.
        force_quantize: When True, force GGUF re-quantization.

    Returns:
        List of ``(filename, sha256_hex, size_bytes)`` rows written to ``assets.sha256``.
    """
    src_zst, src_fst, src_phon, src_conf = _validate_lexical_sources(assets_dir)
    src_tts = assets_dir / "pocket_tts"
    src_skins = assets_dir / "skins"

    out_dir.mkdir(parents=True, exist_ok=True)
    dst_lexical = out_dir / LEXICAL_CHUNK_ZIP
    dst_tts_bundle = out_dir / POCKET_TTS_BUNDLE_ZIP
    dst_skins = out_dir / "skins.zip"
    dst_ranker_chunk = out_dir / RANKER_MODELS_CHUNK_ZIP

    pack_stored_chunk_zip(
        [
            (src_zst, "dict.db.zst"),
            (src_fst, "lexicon.fst"),
            (src_phon, "phonetic.fst"),
            (src_conf, "confusables.fst"),
        ],
        dst_lexical,
    )
    staged: list[Path] = [dst_lexical]

    with tempfile.TemporaryDirectory(prefix=".wg-stage-", dir=out_dir) as tmp_name:
        tmp_dir = Path(tmp_name)
        tmp_tts_zip = tmp_dir / "pocket_tts.zip"
        pack_pocket_tts_zip(
            src_tts,
            tmp_tts_zip,
            quantize=quantize,
            force_quantize=force_quantize,
        )
        staged_ggufs = stage_standalone_tts_ggufs(src_tts, tmp_dir)
        tts_entries: list[tuple[Path, str]] = [
            (tmp_tts_zip, "pocket_tts.zip"),
            *((path, path.name) for path in staged_ggufs),
        ]
        pack_stored_chunk_zip(tts_entries, dst_tts_bundle)
        staged.append(dst_tts_bundle)

        pack_skins_zip(src_skins, dst_skins)
        staged.append(dst_skins)

        staged_ranker = stage_ranker_assets(
            assets_dir / RANKER_MODELS_DIR_NAME, tmp_dir
        )
        if staged_ranker:
            pack_stored_chunk_zip(
                [(path, path.name) for path in staged_ranker],
                dst_ranker_chunk,
            )
            staged.append(dst_ranker_chunk)
        else:
            dst_ranker_chunk.unlink(missing_ok=True)

    _cleanup_legacy_loose_assets(out_dir)
    return _write_sha256_manifest(staged, out_dir)


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Stage static CI release asset chunks (lexical.zip, pocket_tts_bundle.zip, "
            "skins.zip, optional ranker_models.zip, assets.sha256)."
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
    parser.add_argument(
        "--force-quantize",
        action="store_true",
        help="Rebuild model.q8.gguf and model.q4.gguf even when SHA-256 hashes match.",
    )
    parser.add_argument(
        "--skip-quantize",
        action="store_true",
        help="Skip GGUF conversion and require pre-built model.q8.gguf / model.q4.gguf files.",
    )
    parser.add_argument(
        "--sync-ranker-models",
        action="store_true",
        help="Sync local Tier 1.5 ONNX ranker model repos into assets/ranker_models/ before staging.",
    )
    parser.add_argument(
        "--ranker-models-src",
        type=Path,
        default=REPO_ROOT / "assets" / ".ettin_gec",
        help="Stage directory containing Ettin GEC release_v*.zip or bundle (used with --sync-ranker-models).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    """Entry point for staging CI release assets.

    Args:
        argv: Optional CLI argument list (defaults to ``sys.argv[1:]``).

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args(argv)
    assets_dir = args.assets_dir.resolve()
    try:
        if args.sync_ranker_models:
            synced = sync_ranker_models(
                args.ranker_models_src.resolve(),
                assets_dir / RANKER_MODELS_DIR_NAME,
            )
            if synced:
                print(f"Synced ranker models: {', '.join(synced)}")
        rows = stage_ci_assets(
            assets_dir,
            args.out_dir.resolve(),
            quantize=not args.skip_quantize,
            force_quantize=args.force_quantize,
        )
    except Exception as exc:
        print(f"ALERT: Failed to stage CI assets: {exc}", file=sys.stderr)
        return 1

    out_rel = args.out_dir
    print(f"Staged CI assets in {args.out_dir.resolve()}:")
    total_bytes = 0
    for name, digest, size in rows:
        total_bytes += size
        print(
            f"  - {name:<44} {size / (1024 * 1024):6.2f} MiB  sha256:{digest[:16]}..."
        )
    print(
        f"  - {'assets.sha256':<44} ({len(rows)} entries) | Total: {total_bytes / (1024 * 1024):.2f} MiB"
    )
    upload_args = (
        " ".join(f'"{out_rel / name}"' for name, _, _ in rows)
        + f' "{out_rel / "assets.sha256"}"'
    )
    print("\nCreate the GitHub Release (first time):")
    print(
        f"  gh release create {args.tag} {upload_args} "
        f'--title "Static Assets ({args.tag})" --notes "Pre-built dictionary, FST lexicon, Pocket TTS metadata/embeddings, standalone on-demand GGUF weights, and .wgs skins."'
    )
    print("\nOr update existing release assets in place:")
    print(f"  gh release upload {args.tag} {upload_args} --clobber")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
