#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       package_release.py                ||#
#||  Abstract:   Portable release zip packager.    ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Build and assemble a self-contained portable Word Gremlin release package."""

__all__ = [
    "REPO_ROOT",
    "atomic_write_text",
    "compress_dict_db_zst",
    "compute_frontend_input_hash",
    "ensure_dict_db_zst",
    "ensure_frontend_built",
    "main",
    "run_step",
    "sanitize_release_config",
    "verify_dict_assets",
    "verify_staged_release",
    "write_sha256_file",
]

import argparse
import contextlib
import hashlib
import importlib
import json
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path
from typing import Any

from _app_common import (
    REPO_ROOT,
    ZSTD_MAGIC,
    atomic_write_text,
    run_step,
    sha256_file,
)

REQUIRED_SKINS = ("gremlin", "kitty", "sourCherry", "cybernetic")
REMOTE_LLM_KEYS = ("gemini", "openrouter", "agnes")
FRONTEND_INPUT_FILES = (
    "package.json",
    "package-lock.json",
    "tsconfig.json",
    "vite.config.ts",
    "assets/splash.png",
)
MIN_DICT_ZST_BYTES = 10 * 1024 * 1024
MIN_FST_BYTES = 1 * 1024 * 1024


def _verify_fst_indexes(dict_dir: Path) -> tuple[float, float]:
    sizes_bytes: list[int] = []
    specs = (
        ("lexicon.fst", MIN_FST_BYTES),
        ("phonetic.fst", MIN_FST_BYTES),
    )
    for name, min_bytes in specs:
        idx_path = dict_dir / name
        if not idx_path.is_file():
            raise RuntimeError(
                f"Missing {idx_path}. Run: python scripts/app_scripts/build_dict_db.py "
                "--out-dir assets"
            )
        idx_size = idx_path.stat().st_size
        if idx_size < min_bytes:
            raise RuntimeError(
                f"{idx_path} is too small ({idx_size} bytes; expected >= {min_bytes})"
            )
        sizes_bytes.append(idx_size)
    return (
        sizes_bytes[0] / (1024 * 1024),
        sizes_bytes[1] / (1024 * 1024),
    )


def _verify_dict_sqlite(db_path: Path, *, fst_mb: float, phon_mb: float) -> None:
    with contextlib.closing(sqlite3.connect(db_path)) as conn:
        count = conn.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
        lex_count = conn.execute("SELECT COUNT(*) FROM lexicon").fetchone()[0]
    if count < 50_000 or lex_count < 50_000:
        raise RuntimeError(
            f"{db_path} has only {count} entries / {lex_count} lexicon keys "
            "(expected >= 50,000)"
        )
    print(
        f"Verified dictionary assets: {count:,} SQLite entries, "
        f"{lex_count:,} lexicon keys, lexicon.fst ({fst_mb:.1f} MB), "
        f"phonetic.fst ({phon_mb:.1f} MB)"
    )


def _verify_dict_zst(zst_path: Path, *, fst_mb: float, phon_mb: float) -> None:
    zst_size = zst_path.stat().st_size
    if zst_size < MIN_DICT_ZST_BYTES:
        raise RuntimeError(
            f"{zst_path} is too small ({zst_size} bytes; expected >= {MIN_DICT_ZST_BYTES})"
        )
    with zst_path.open("rb") as fh:
        magic = fh.read(4)
    if magic != ZSTD_MAGIC:
        raise RuntimeError(
            f"{zst_path} failed Zstd magic check (got {magic!r}, expected {ZSTD_MAGIC!r})"
        )
    zst_mb = zst_size / (1024 * 1024)
    print(
        f"Verified pre-compressed dictionary assets: {zst_path.name} "
        f"({zst_mb:.1f} MB), lexicon.fst ({fst_mb:.1f} MB), "
        f"phonetic.fst ({phon_mb:.1f} MB)"
    )


def verify_dict_assets(dict_dir: Path) -> None:
    """Validate dictionary assets (``dict.db`` or ``dict.db.zst``) and FST indexes.

    Args:
        dict_dir: Directory containing ``lexicon.fst``, ``phonetic.fst``,
            and ``dict.db`` or ``dict.db.zst``.

    Raises:
        RuntimeError: If required files are missing, malformed, or below minimum size/count.
    """
    fst_mb, phon_mb = _verify_fst_indexes(dict_dir)
    db_path = dict_dir / "dict.db"
    if db_path.is_file():
        _verify_dict_sqlite(db_path, fst_mb=fst_mb, phon_mb=phon_mb)
        return
    zst_path = dict_dir / "dict.db.zst"
    if zst_path.is_file():
        _verify_dict_zst(zst_path, fst_mb=fst_mb, phon_mb=phon_mb)
        return
    raise RuntimeError(
        f"Missing {db_path} and {zst_path}. Run: python scripts/app_scripts/build_dict_db.py "
        "--out-dir assets"
    )


def sanitize_release_config(src_cfg_path: Path, dst_cfg_path: Path) -> dict[str, Any]:
    """Strip local paths and API keys when writing the release default config.

    Args:
        src_cfg_path: Path to source ``config.default.json``.
        dst_cfg_path: Path to write sanitized release config.

    Returns:
        Sanitized configuration dictionary.
    """
    cfg: dict[str, Any] = json.loads(src_cfg_path.read_text(encoding="utf-8"))
    cfg["mascot_position"] = None
    cfg["panel_positions"] = {}
    cfg["clipboard_watch"] = True
    theme = cfg.setdefault("theme_color", {})
    theme["hue_cycle"] = False
    theme.setdefault("cycle_seconds", 20)
    mcp = cfg.setdefault("mcp", {})
    mcp["enabled"] = True
    mcp["allow_web"] = False
    tts = cfg.setdefault("tts", {})
    tts["enabled"] = False
    tts["auto_speak"] = False
    llm = cfg.setdefault("llm", {})
    llm["models_dir"] = ".word-gremlin/models"
    _normalize_backend_paths(llm.get("backends", {}))
    for remote_key in REMOTE_LLM_KEYS:
        llm.setdefault(remote_key, {})["api_key"] = ""
    cfg.setdefault("radio", {})["enabled"] = False
    atomic_write_text(dst_cfg_path, json.dumps(cfg, indent=2) + "\n")
    return cfg


def _normalize_backend_paths(backends: object) -> None:
    if not isinstance(backends, dict):
        return
    for name, entry in backends.items():
        if not isinstance(entry, dict):
            continue
        exe = str(entry.get("server_exe", ""))
        if exe and Path(exe).is_absolute():
            entry["server_exe"] = f".word-gremlin/backends/{name}/llama-server.exe"


def _compress_zst_stream(src_db: Path, tmp_zst: Path) -> None:
    """Compress ``src_db`` to ``tmp_zst`` using multi-threaded Zstd level 19."""
    workers = os.cpu_count() or 1
    try:
        from compression import zstd as std_zstd
    except ImportError:
        pass
    else:
        options: dict[int, int] = {
            int(std_zstd.CompressionParameter.compression_level): 19,
            int(std_zstd.CompressionParameter.nb_workers): workers,
        }
        with (
            src_db.open("rb") as fin,
            std_zstd.open(tmp_zst, "wb", options=options) as fout,
        ):
            shutil.copyfileobj(fin, fout, length=1024 * 1024)
        return

    try:
        zstd_mod = importlib.import_module("zstandard")
    except ImportError as exc:
        zstd_bin = shutil.which("zstd")
        if not zstd_bin:
            raise RuntimeError(
                "zstd compression requires Python 3.14+ (compression.zstd), "
                "'zstandard' (pip install zstandard), or the 'zstd' CLI on PATH."
            ) from exc
        cmd = [zstd_bin, "-19", "-T0", "-f", "-q", str(src_db), "-o", str(tmp_zst)]
        run_step(cmd, src_db.parent)
        return

    cctx = zstd_mod.ZstdCompressor(level=19, threads=-1)
    with src_db.open("rb") as fin, tmp_zst.open("wb") as fout:
        cctx.copy_stream(fin, fout)


def compress_dict_db_zst(src_db: Path, dst_zst: Path) -> None:
    """Compress ``dict.db`` using multi-threaded Zstd level 19 via Python or CLI.

    Args:
        src_db: Source SQLite database path.
        dst_zst: Destination ``.zst`` file path.

    Raises:
        RuntimeError: If neither stdlib ``compression.zstd``, ``zstandard``, nor ``zstd`` CLI is available.
    """
    workers = os.cpu_count() or 1
    print(f"Compressing {src_db} -> {dst_zst} (zstd level 19, {workers} threads)...")
    tmp_zst = dst_zst.with_name(f".{dst_zst.name}.tmp")
    tmp_zst.unlink(missing_ok=True)
    try:
        _compress_zst_stream(src_db, tmp_zst)
        os.replace(tmp_zst, dst_zst)
    except BaseException:
        tmp_zst.unlink(missing_ok=True)
        raise
    src_mb = src_db.stat().st_size / (1024 * 1024)
    dst_mb = dst_zst.stat().st_size / (1024 * 1024)
    print(
        f"Compressed {src_db.name}: {src_mb:.1f} MB -> {dst_zst.name}: {dst_mb:.1f} MB"
    )


def ensure_dict_db_zst(
    dict_assets_dir: Path,
    *,
    min_zst_bytes: int = MIN_DICT_ZST_BYTES,
) -> Path:
    """Return a fresh ``dict.db.zst`` path, reusing a SHA-256 cached archive when valid.

    When ``dict.db`` is absent (pre-compressed CI asset mode), returns the existing
    ``dict.db.zst`` directly. Otherwise hashes ``dict.db`` and skips Zstd level-19
    recompression when ``dict.db.zst`` already matches ``.dict_db.sha256`` and
    passes basic size and magic-header validation.

    Args:
        dict_assets_dir: Directory containing ``dict.db`` and/or ``dict.db.zst``.
        min_zst_bytes: Minimum valid ``dict.db.zst`` size in bytes.

    Returns:
        Path to the ready-to-stage ``dict.db.zst`` archive.
    """
    src_db = dict_assets_dir / "dict.db"
    cached_zst = dict_assets_dir / "dict.db.zst"
    if not src_db.is_file():
        return cached_zst

    stamp_path = dict_assets_dir / ".dict_db.sha256"
    db_hash = sha256_file(src_db)
    cached_hash = (
        stamp_path.read_text(encoding="utf-8").strip() if stamp_path.is_file() else ""
    )
    if (
        cached_hash == db_hash
        and cached_zst.is_file()
        and cached_zst.stat().st_size >= min_zst_bytes
    ):
        with cached_zst.open("rb") as f:
            magic = f.read(len(ZSTD_MAGIC))
        if magic == ZSTD_MAGIC:
            print(f"Reusing cached {cached_zst} (dict.db SHA-256 unchanged)")
            return cached_zst

    compress_dict_db_zst(src_db, cached_zst)
    atomic_write_text(stamp_path, f"{db_hash}\n")
    return cached_zst


def _required_release_paths(out_dir: Path, ext: str) -> tuple[Path, ...]:
    data_dir = out_dir / ".word-gremlin"
    tts_lang = data_dir / "pocket_tts" / "languages"
    return (
        out_dir / f"word-gremlin{ext}",
        out_dir / f"gremlin-mcp-tools{ext}",
        out_dir / f"gremlin-radio-mcp{ext}",
        out_dir / f"wg-gec-worker{ext}",
        out_dir / "config.default.json",
        out_dir / "mcp_servers.default.json",
        out_dir / "models.default.json",
        out_dir / "LICENSE",
        out_dir / "THIRD_PARTY_NOTICES.md",
        out_dir / "BENCHMARK_REPORT.html",
        data_dir / "dict.db.zst",
        data_dir / "lexicon.fst",
        data_dir / "phonetic.fst",
        data_dir / "pocket_tts" / "LICENSE-POCKET-TTS.md",
        tts_lang / "english_18m_refl_2026-10" / "tokenizer.model",
        tts_lang / "english_2026-09" / "tokenizer.model",
    )


def _smoke_test_mcp_binary(bin_path: Path, data_dir: Path, expected_tool: str) -> None:
    init_req = json.dumps(
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
    )
    list_req = json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    proc = subprocess.run(
        [str(bin_path), "--data-dir", str(data_dir)],
        input=f"{init_req}\n{list_req}\n",
        text=True,
        capture_output=True,
        timeout=15,
        check=False,
    )
    if proc.returncode != 0 or expected_tool not in proc.stdout:
        raise RuntimeError(
            f"Release verification failed: {bin_path.name} smoke test failed "
            f"(rc={proc.returncode}): {proc.stderr}"
        )


def verify_staged_release(out_dir: Path, ext: str) -> None:
    """Verify staged release files, sanitized config, skins, and MCP binaries.

    Args:
        out_dir: Staged release directory.
        ext: Executable suffix (``".exe"`` on Windows, ``""`` elsewhere).

    Raises:
        RuntimeError: If any required artifact or smoke test fails.
    """
    for path in _required_release_paths(out_dir, ext):
        if not path.is_file():
            raise RuntimeError(f"Release verification failed: missing {path}")

    staged_cfg = json.loads(
        (out_dir / "config.default.json").read_text(encoding="utf-8")
    )
    for remote_key in REMOTE_LLM_KEYS:
        if staged_cfg.get("llm", {}).get(remote_key, {}).get("api_key", ""):
            raise RuntimeError(
                f"Release verification failed: {remote_key} API key was not stripped "
                "from staged config"
            )

    skins_dir = out_dir / "skins"
    pack_wgs_script = REPO_ROOT / "scripts" / "skin_tools" / "scripts" / "pack_wgs.py"
    for skin_id in REQUIRED_SKINS:
        wgs_path = skins_dir / f"{skin_id}.wgs"
        if not wgs_path.is_file():
            raise RuntimeError(
                f"Release verification failed: missing skin '{skin_id}.wgs'"
            )
        run_step(
            [sys.executable, str(pack_wgs_script), "--verify", str(wgs_path)],
            cwd=REPO_ROOT,
        )

    data_dir = out_dir / ".word-gremlin"
    _smoke_test_mcp_binary(out_dir / f"gremlin-mcp-tools{ext}", data_dir, "dict_lookup")
    _smoke_test_mcp_binary(
        out_dir / f"gremlin-radio-mcp{ext}", data_dir, "radio_now_playing"
    )
    print("Verified staged release binaries, skins, config, and MCP stdio tools.")


def compute_frontend_input_hash(repo_root: Path) -> str:
    """Compute a deterministic SHA-256 digest of all frontend build inputs.

    Matches ``ensure_dist.mjs``.

    Args:
        repo_root: Repository root directory.

    Returns:
        Hexadecimal SHA-256 digest string.
    """
    hasher = hashlib.sha256()
    build_date_override = os.environ.get("WG_BUILD_DATE", "").strip()
    if build_date_override:
        hasher.update(f"WG_BUILD_DATE={build_date_override}\0".encode())
    input_files: list[Path] = []
    ui_dir = repo_root / "ui"
    if ui_dir.is_dir():
        input_files.extend(p for p in ui_dir.rglob("*") if p.is_file())
    for rel in FRONTEND_INPUT_FILES:
        candidate = repo_root / rel
        if candidate.is_file():
            input_files.append(candidate)

    ordered = sorted(
        set(input_files), key=lambda p: p.relative_to(repo_root).as_posix()
    )
    for file_path in ordered:
        rel_posix = file_path.relative_to(repo_root).as_posix()
        hasher.update(rel_posix.encode("utf-8"))
        hasher.update(b"\0")
        hasher.update(file_path.read_bytes())
        hasher.update(b"\0")
    return hasher.hexdigest()


def ensure_frontend_built(
    repo_root: Path,
    *,
    skip_frontend: bool,
    force_frontend: bool,
) -> None:
    """Build ``dist/`` unless skipped or inputs match ``dist/.input-hash``.

    Args:
        repo_root: Repository root directory.
        skip_frontend: Reuse existing ``dist/`` without rebuilding.
        force_frontend: Rebuild even when cached input hash matches.

    Raises:
        RuntimeError: If ``dist/index.html`` is missing when required.
    """
    dist_dir = repo_root / "dist"
    dist_index = dist_dir / "index.html"
    hash_file = dist_dir / ".input-hash"

    if skip_frontend:
        if not dist_index.is_file():
            raise RuntimeError(
                f"--skip-frontend specified, but {dist_index} does not exist."
            )
        print("Skipping frontend build (--skip-frontend).")
        return

    current_hash = compute_frontend_input_hash(repo_root)
    if not force_frontend and dist_index.is_file() and hash_file.is_file():
        cached_hash = hash_file.read_text(encoding="utf-8").strip()
        if cached_hash == current_hash:
            print(
                f"Frontend inputs unchanged ({current_hash[:12]}); "
                "skipping npm run build."
            )
            return

    run_step(["npm", "run", "build"], repo_root)
    if not dist_index.is_file():
        raise RuntimeError(f"Frontend build completed without producing {dist_index}")
    atomic_write_text(hash_file, f"{current_hash}\n", newline="\n")


def write_sha256_file(archive_path: Path) -> tuple[Path, str]:
    """Compute and write a standard ``sha256sum`` sidecar file.

    Args:
        archive_path: Path to the archive to hash.

    Returns:
        Tuple of ``(sha256_file_path, hex_digest)``.
    """
    digest = sha256_file(archive_path)
    sha_path = archive_path.with_name(f"{archive_path.name}.sha256")
    atomic_write_text(sha_path, f"{digest}  {archive_path.name}\n", newline="\n")
    return sha_path, digest


def _validate_gguf_model(repo_root: Path, app_cfg: dict[str, Any]) -> Path:
    model_filename = app_cfg["llm"]["model_filename"]
    raw_models_dir = Path(app_cfg["llm"].get("models_dir", ".word-gremlin/models"))
    src_models_dir = (
        raw_models_dir if raw_models_dir.is_absolute() else (repo_root / raw_models_dir)
    )
    src_model = src_models_dir / model_filename
    if not src_model.is_file():
        raise RuntimeError(f"Configured model missing for --include-model: {src_model}")
    with src_model.open("rb") as mf:
        if mf.read(4) != b"GGUF":
            raise RuntimeError(f"Configured model failed GGUF magic check: {src_model}")
    return src_model


def _stage_files(
    repo_root: Path,
    out_dir: Path,
    dict_assets_dir: Path,
    *,
    ext: str,
    cargo_profile: str,
) -> None:
    target_dir = repo_root / "target" / cargo_profile
    for name in (
        "word-gremlin",
        "gremlin-mcp-tools",
        "gremlin-radio-mcp",
        "wg-gec-worker",
    ):
        binary = target_dir / f"{name}{ext}"
        if not binary.is_file():
            raise RuntimeError(f"Expected release binary not found: {binary}")
        shutil.copy2(binary, out_dir / binary.name)

    sanitize_release_config(
        repo_root / "config.default.json", out_dir / "config.default.json"
    )
    for cfg_file in (
        "mcp_servers.default.json",
        "models.default.json",
        "README.md",
        "LICENSE",
        "THIRD_PARTY_NOTICES.md",
    ):
        src = repo_root / cfg_file
        if src.is_file():
            shutil.copy2(src, out_dir / cfg_file)
    bench_report = repo_root / "docs" / "BENCHMARK_REPORT.html"
    if bench_report.is_file():
        shutil.copy2(bench_report, out_dir / "BENCHMARK_REPORT.html")

    out_skins = out_dir / "skins"
    out_skins.mkdir(parents=True, exist_ok=True)
    assets_skins = repo_root / "assets" / "skins"
    src_skins = assets_skins if assets_skins.is_dir() else (repo_root / "skins")
    for wgs_file in sorted(src_skins.glob("*.wgs")):
        shutil.copy2(wgs_file, out_skins / wgs_file.name)

    out_data = out_dir / ".word-gremlin"
    (out_data / "models").mkdir(parents=True, exist_ok=True)
    staged_zst = ensure_dict_db_zst(dict_assets_dir)
    print(f"Staging {staged_zst} -> {out_data / 'dict.db.zst'}")
    shutil.copy2(staged_zst, out_data / "dict.db.zst")
    shutil.copy2(dict_assets_dir / "lexicon.fst", out_data / "lexicon.fst")
    shutil.copy2(dict_assets_dir / "phonetic.fst", out_data / "phonetic.fst")


def _stage_pocket_tts(repo_root: Path, data_dir: Path, out_data: Path) -> None:
    assets_pocket_tts = repo_root / "assets" / "pocket_tts"
    src_pocket_tts = (
        assets_pocket_tts if assets_pocket_tts.is_dir() else (data_dir / "pocket_tts")
    )
    req_files = (
        src_pocket_tts / "LICENSE-POCKET-TTS.md",
        src_pocket_tts / "languages" / "english_18m_refl_2026-10" / "tokenizer.model",
        src_pocket_tts / "languages" / "english_2026-09" / "tokenizer.model",
    )
    missing = [str(p) for p in req_files if not p.is_file()]
    if missing:
        raise RuntimeError(
            f"Missing bundled Pocket TTS metadata/tokenizer assets in {src_pocket_tts}: {missing}"
        )
    # Exclude model checkpoints (*.gguf and model.safetensors): GGUFs are fetched on demand at runtime.
    shutil.copytree(
        src_pocket_tts,
        out_data / "pocket_tts",
        ignore=shutil.ignore_patterns(
            "*.gguf", "model.safetensors", ".gguf_hashes.json", "*.tmp"
        ),
    )


def _stage_model_file(out_models: Path, src_model: Path | None) -> None:
    if src_model is None:
        print(
            "Skipping .gguf model copy (compact release; fetch via "
            "Settings -> LLM & Models)."
        )
        return
    dst_model = out_models / src_model.name
    print(f"Staging model {src_model} -> {dst_model}")
    try:
        dst_model.hardlink_to(src_model)
    except OSError:
        shutil.copy2(src_model, dst_model)


def _create_release_zip(repo_root: Path, out_dir: Path) -> None:
    pkg_version = str(
        json.loads((repo_root / "package.json").read_text(encoding="utf-8")).get(
            "version", ""
        )
    ).strip()
    zip_stem = (
        f"WordGremlin-v{pkg_version}-Portable"
        if out_dir.name == "WordGremlin-Portable" and pkg_version
        else out_dir.name
    )
    zip_base = out_dir.parent / zip_stem
    archive_path = shutil.make_archive(
        str(zip_base), "zip", root_dir=out_dir.parent, base_dir=out_dir.name
    )
    print(f"Created zip archive: {archive_path}")
    sha_path, digest = write_sha256_file(Path(archive_path))
    print(f"Created SHA-256 checksum: {sha_path} ({digest})")


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Build and package Word Gremlin portable release."
    )
    parser.add_argument(
        "--out-dir", type=Path, default=REPO_ROOT / "release" / "WordGremlin-Portable"
    )
    parser.add_argument(
        "--rebuild-dict",
        action="store_true",
        help="Rebuild dict.db before packaging.",
    )
    parser.add_argument(
        "--include-model",
        action="store_true",
        help="Bundle the configured .gguf model into the release package.",
    )
    parser.add_argument(
        "--skip-model-copy",
        action="store_true",
        help="(Default) Omit .gguf model from release package.",
    )
    parser.add_argument(
        "--zip",
        action="store_true",
        help="Also create a .zip archive and .sha256 checksum next to --out-dir.",
    )
    parser.add_argument(
        "--fast",
        action="store_true",
        help="Use Cargo 'release-fast' profile for quick local staging.",
    )
    fe_group = parser.add_mutually_exclusive_group()
    fe_group.add_argument(
        "--skip-frontend",
        action="store_true",
        help="Skip npm run build and reuse existing dist/.",
    )
    fe_group.add_argument(
        "--force-frontend",
        action="store_true",
        help="Force npm run build even if dist/.input-hash matches.",
    )
    return parser


def _run_packaging(args: argparse.Namespace, repo_root: Path) -> None:
    data_dir = repo_root / ".word-gremlin"
    assets_dir = repo_root / "assets"
    dict_assets_dir = (
        assets_dir
        if (
            (assets_dir / "dict.db").is_file() or (assets_dir / "dict.db.zst").is_file()
        )
        else data_dir
    )
    if args.rebuild_dict:
        run_step(
            [
                sys.executable,
                "scripts/app_scripts/build_dict_db.py",
                "--out-dir",
                "assets",
            ],
            repo_root,
        )
        dict_assets_dir = assets_dir

    verify_dict_assets(dict_assets_dir)
    app_cfg = json.loads(
        (repo_root / "config.default.json").read_text(encoding="utf-8")
    )
    provider = str(app_cfg.get("llm", {}).get("provider", "local")).lower()
    include_model = (
        args.include_model and not args.skip_model_copy and provider == "local"
    )
    src_model = _validate_gguf_model(repo_root, app_cfg) if include_model else None

    ensure_frontend_built(
        repo_root,
        skip_frontend=args.skip_frontend,
        force_frontend=args.force_frontend,
    )
    cargo_profile = "release-fast" if args.fast else "release"
    cargo_cmd = (
        ["cargo", "build", "--profile", "release-fast", "--workspace"]
        if args.fast
        else ["cargo", "build", "--release", "--workspace"]
    )
    run_step(cargo_cmd, repo_root)

    out_dir = args.out_dir if args.out_dir.is_absolute() else (repo_root / args.out_dir)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    ext = ".exe" if os.name == "nt" else ""
    _stage_files(
        repo_root, out_dir, dict_assets_dir, ext=ext, cargo_profile=cargo_profile
    )
    _stage_pocket_tts(repo_root, data_dir, out_dir / ".word-gremlin")
    _stage_model_file(out_dir / ".word-gremlin" / "models", src_model)
    verify_staged_release(out_dir, ext)
    print(f"\nPortable release ready at: {out_dir}")
    if args.zip:
        _create_release_zip(repo_root, out_dir)


def main() -> int:
    """Build, stage, verify, and optionally zip a portable release.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args()
    repo_root = Path(__file__).resolve().parents[2]
    try:
        _run_packaging(args, repo_root)
    except Exception as exc:
        print(f"ALERT: Packaging failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
