#!/usr/bin/env python3
"""Stage static binary asset chunks (lexical.zip, pocket_tts_bundle.zip, skins.zip, decision_models.zip, assets.sha256) for GitHub Release hosting."""

__all__ = [
    "DECISION_BUNDLE_ALLOWED_NAMES",
    "DECISION_MODELS_CHUNK_ZIP",
    "DECISION_MODELS_DIR_NAME",
    "DECISION_MODEL_IDS",
    "GGUF_CHECKPOINTS",
    "GGUF_QUANT_TARGETS",
    "LEXICAL_CHUNK_ZIP",
    "POCKET_TTS_BUNDLE_ZIP",
    "REQUIRED_TTS_FILES",
    "ZSTD_MAGIC",
    "ensure_pocket_tts_ggufs",
    "main",
    "pack_decision_model_zip",
    "pack_pocket_tts_zip",
    "pack_skins_zip",
    "pack_stored_chunk_zip",
    "sha256_file",
    "stage_ci_assets",
    "stage_decision_assets",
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
from fetch_decision_assets import sync_decision_models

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
DECISION_MODELS_DIR_NAME = "decision_models"
DECISION_MODEL_IDS = ("safedecide-140m", "decima-small", "bekko-17m", "bekko-68m")
DECISION_BUNDLE_ALLOWED_NAMES = frozenset(
    {"model.onnx", "encoder.onnx", "scorer.onnx", "tokenizer.json", "config.json"}
)
MIN_ONNX_FILE_BYTES = 64
LEXICAL_CHUNK_ZIP = "lexical.zip"
POCKET_TTS_BUNDLE_ZIP = "pocket_tts_bundle.zip"
DECISION_MODELS_CHUNK_ZIP = "decision_models.zip"


def _resolve_ptts_manifest(repo_root: Path) -> Path:
    """Locate the pinned ``ptts`` crate manifest via ``cargo metadata``."""
    proc = subprocess.run(
        ["cargo", "metadata", "--format-version", "1"],
        cwd=repo_root,
        capture_output=True,
        text=True,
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


def _invoke_quantize(cmd: list[str], *, repo_root: Path, label: str) -> None:
    proc = subprocess.run(cmd, cwd=repo_root, check=False)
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
    ptts_manifest: Path | None = None
    cache_dirty = False
    flags_list = list(GGUF_CONVERTER_FLAGS)

    for checkpoint_rel in GGUF_CHECKPOINTS:
        ckpt_dir = tts_dir / checkpoint_rel
        src_st = ckpt_dir / "model.safetensors"
        cache_key = checkpoint_rel.as_posix()
        raw_entry = cache.get(cache_key)
        entry = raw_entry if isinstance(raw_entry, dict) else {}

        if not src_st.is_file():
            if not force and all(
                (ckpt_dir / fname).is_file() for _, fname in GGUF_QUANT_TARGETS
            ):
                continue
            raise FileNotFoundError(
                f"Missing source safetensors checkpoint {src_st} needed to build GGUF weights."
            )

        src_sha = sha256_file(src_st)
        raw_outputs = entry.get("outputs")
        cached_outputs = raw_outputs if isinstance(raw_outputs, dict) else {}
        src_matches = (
            not force
            and entry.get("source_sha256") == src_sha
            and entry.get("flags") == flags_list
        )

        outputs_hashes: dict[str, str] = {}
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
            cache_dirty = True

        new_entry: dict[str, object] = {
            "source_sha256": src_sha,
            "flags": flags_list,
            "outputs": outputs_hashes,
        }
        if entry != new_entry:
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


def pack_decision_model_zip(model_dir: Path, dst_zip: Path) -> Path:
    """Pack a validated Tier 1.5 ONNX decision model directory into a flat ZIP archive.

    Args:
        model_dir: Directory containing ``model.onnx`` (or ``encoder.onnx``) and ``tokenizer.json``.
        dst_zip: Output ZIP path to write atomically.

    Returns:
        The written ``dst_zip`` path.

    Raises:
        FileNotFoundError: If required ONNX or tokenizer files are missing.
        ValueError: If the ONNX payload is truncated or HTML-corrupted.
    """
    primary_onnx = (
        model_dir / "model.onnx"
        if (model_dir / "model.onnx").is_file()
        else model_dir / "encoder.onnx"
    )
    if not primary_onnx.is_file():
        raise FileNotFoundError(
            f"Missing model.onnx or encoder.onnx in decision model directory: {model_dir}"
        )
    _validate_onnx_payload(primary_onnx)
    if not (model_dir / "tokenizer.json").is_file():
        raise FileNotFoundError(
            f"Missing tokenizer.json in decision model directory: {model_dir}"
        )

    files = sorted(
        p
        for p in model_dir.iterdir()
        if p.is_file() and p.name in DECISION_BUNDLE_ALLOWED_NAMES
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


def stage_decision_assets(decision_dir: Path, out_dir: Path) -> list[Path]:
    """Stage optional Tier 1.5 ONNX decision model ZIP bundles into ``out_dir``.

    Args:
        decision_dir: Source ``assets/decision_models`` directory.
        out_dir: Staging directory for per-model ZIP archives.

    Returns:
        List of staged decision-model ZIP paths (empty when ``decision_dir`` is absent).
    """
    if not decision_dir.is_dir():
        return []

    staged: list[Path] = []
    for model_id in DECISION_MODEL_IDS:
        model_dir = decision_dir / model_id
        if not model_dir.is_dir():
            continue
        dst_zip = out_dir / f"decision-{model_id}.zip"
        pack_decision_model_zip(model_dir, dst_zip)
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
    for name in ("dict.db.zst", "lexicon.fst", "phonetic.fst", "pocket_tts.zip"):
        (out_dir / name).unlink(missing_ok=True)
    for pattern in ("pocket_tts-*.gguf", "decision-*.zip"):
        for stale in out_dir.glob(pattern):
            stale.unlink(missing_ok=True)


def _validate_lexical_sources(assets_dir: Path) -> tuple[Path, Path, Path]:
    """Verify ``dict.db.zst``, ``lexicon.fst``, and ``phonetic.fst`` exist and are valid."""
    src_zst = assets_dir / "dict.db.zst"
    src_fst = assets_dir / "lexicon.fst"
    src_phon = assets_dir / "phonetic.fst"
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
    return src_zst, src_fst, src_phon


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
    (out_dir / "assets.sha256").write_text("\n".join(lines) + "\n", encoding="utf-8")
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
    src_zst, src_fst, src_phon = _validate_lexical_sources(assets_dir)
    src_tts = assets_dir / "pocket_tts"
    src_skins = assets_dir / "skins"

    out_dir.mkdir(parents=True, exist_ok=True)
    dst_lexical = out_dir / LEXICAL_CHUNK_ZIP
    dst_tts_bundle = out_dir / POCKET_TTS_BUNDLE_ZIP
    dst_skins = out_dir / "skins.zip"
    dst_decision_chunk = out_dir / DECISION_MODELS_CHUNK_ZIP

    pack_stored_chunk_zip(
        [
            (src_zst, "dict.db.zst"),
            (src_fst, "lexicon.fst"),
            (src_phon, "phonetic.fst"),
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

        staged_decision = stage_decision_assets(
            assets_dir / DECISION_MODELS_DIR_NAME, tmp_dir
        )
        if staged_decision:
            pack_stored_chunk_zip(
                [(path, path.name) for path in staged_decision],
                dst_decision_chunk,
            )
            staged.append(dst_decision_chunk)
        else:
            dst_decision_chunk.unlink(missing_ok=True)

    _cleanup_legacy_loose_assets(out_dir)
    return _write_sha256_manifest(staged, out_dir)


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description=(
            "Stage static CI release asset chunks (lexical.zip, pocket_tts_bundle.zip, "
            "skins.zip, optional decision_models.zip, assets.sha256)."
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
        "--sync-decision-models",
        action="store_true",
        help="Sync local Tier 1.5 ONNX decision model repos into assets/decision_models/ before staging.",
    )
    parser.add_argument(
        "--decision-models-src",
        type=Path,
        default=REPO_ROOT.parent,
        help="Parent directory containing cloned decision model repos (used with --sync-decision-models).",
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
        if args.sync_decision_models:
            synced = sync_decision_models(
                args.decision_models_src.resolve(),
                assets_dir / DECISION_MODELS_DIR_NAME,
            )
            if synced:
                print(f"Synced decision models: {', '.join(synced)}")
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
