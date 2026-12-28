#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       pack_wgs.py                       ||#
#||  Abstract:   Pack & verify .wgs skin files.    ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Pack and verify Word Gremlin Skin Archive (.wgs v1) binary files.

Validates all 8 required states, enforces uniform PNG IHDR geometry
(color_type 3 or 6), normalizes manifest.json to schema_version=2, compresses
frames/manifest/CSS with Zstd (keeping safetensors uncompressed at 64-byte
alignment for zero-copy memmap2 reads), and writes IEEE CRC-32 checksums into
the EOF Table of Contents.
"""

__all__ = [
    "REQUIRED_STATES",
    "TocEntry",
    "compress_zstd",
    "decompress_zstd",
    "inject_voice_pack_into_wgs",
    "load_verified_voice_pack",
    "main",
    "pack_wgs",
    "parse_png_ihdr",
    "read_wgs_entries",
    "verify_wgs",
    "write_wgs_archive",
]

import argparse
import hashlib
import importlib
import io
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
import zlib
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from _skin_common import natural_frame_key
from pydantic import BaseModel, ConfigDict, Field, ValidationError

MAGIC = b"WGSKIN\x00\x01"
HEADER_SIZE = 32
ALIGNMENT = 64

FLAG_HAS_VOICE = 0x0000_0001
FLAG_HAS_THEME_CSS = 0x0000_0002
FLAG_HAS_ZSTD_DICT = 0x0000_0004
FLAG_HAS_EXPRESSIVE_VOICE = 0x0000_0008
ALLOWED_FLAGS_MASK = (
    FLAG_HAS_VOICE | FLAG_HAS_THEME_CSS | FLAG_HAS_ZSTD_DICT | FLAG_HAS_EXPRESSIVE_VOICE
)

CODEC_RAW = 0
CODEC_ZSTD = 1

KIND_MANIFEST = 1
KIND_CSS = 2
KIND_SAFETENSORS = 3
KIND_FRAME = 4
KIND_ZSTD_DICT = 5

REQUIRED_STATES = (
    "idle",
    "blink",
    "sniff",
    "smug",
    "thinking",
    "casting",
    "fixed",
    "drag",
)

FORBIDDEN_CSS_TOKENS = ("http://", "https://", "//", "<script", "javascript:")
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"

AssetTuple = tuple[str, int, bytes, bool]


@dataclass(frozen=True, slots=True)
class TocEntry:
    """Single table-of-contents record inside a ``.wgs`` archive."""

    path: str
    codec: int
    kind: int
    crc32: int
    data_offset: int
    stored_size: int
    uncompressed_size: int


class SkinManifestInput(BaseModel):
    """Validated input schema for source ``manifest.json`` / ``skin.json`` files."""

    model_config = ConfigDict(extra="allow")

    id: str | None = None
    name: str | None = None
    author: str | None = None
    fps: int = Field(default=8, ge=1, le=60)
    states: dict[str, Any]
    anchors: dict[str, Any]
    persona: dict[str, Any]


def parse_png_ihdr(data: bytes, label: str) -> tuple[int, int, int]:
    """Validate PNG signature and IHDR chunk.

    Args:
        data: Raw PNG file bytes.
        label: Diagnostic label used in error messages.

    Returns:
        Tuple of ``(width, height, color_type)``.

    Raises:
        ValueError: If signature, header, color type, or dimensions are invalid.
    """
    if len(data) < 33 or data[:8] != PNG_SIGNATURE:
        raise ValueError(f"{label}: invalid PNG signature")
    if data[12:16] != b"IHDR":
        raise ValueError(f"{label}: missing PNG IHDR chunk")
    width, height = struct.unpack(">II", data[16:24])
    color_type = data[25]
    if color_type not in (3, 6):
        raise ValueError(
            f"{label}: unsupported PNG color_type={color_type} "
            "(expected 3=indexed or 6=RGBA)"
        )
    if not (32 <= width <= 2048) or not (32 <= height <= 2048):
        raise ValueError(
            f"{label}: dimensions {width}x{height} outside allowed range 32..=2048"
        )
    return width, height, color_type


def validate_theme_css(css_text: str) -> None:
    """Reject external URLs or script references in skin CSS.

    Args:
        css_text: Raw ``theme.css`` stylesheet text.

    Raises:
        ValueError: If any forbidden URL or script token is present.
    """
    lower = css_text.lower()
    for token in FORBIDDEN_CSS_TOKENS:
        if token in lower:
            raise ValueError(
                f"theme.css contains forbidden external/script reference: '{token}'"
            )


def compress_zstd(raw: bytes, *, threads: int = 0) -> bytes:
    """Compress bytes using Zstd level 19 via ``compression.zstd``, ``zstandard``, or CLI.

    Args:
        raw: Uncompressed input payload bytes.
        threads: Worker thread count (``0`` auto-selects all CPU cores; ``1`` single-threaded).

    Returns:
        Zstd-compressed bytes.
    """
    workers = (os.cpu_count() or 1) if threads <= 0 else threads
    try:
        from compression import zstd as std_zstd

        if workers > 1 and len(raw) >= 1024 * 1024:
            opts: dict[int, int] = {
                int(std_zstd.CompressionParameter.compression_level): 19,
                int(std_zstd.CompressionParameter.nb_workers): workers,
            }
            return std_zstd.compress(raw, options=opts)
        return std_zstd.compress(raw, level=19)
    except ImportError:
        pass

    try:
        zstd_mod = importlib.import_module("zstandard")
    except ImportError as exc:
        zstd_bin = shutil.which("zstd")
        if not zstd_bin:
            raise RuntimeError(
                "Zstd compression requires Python 3.14+ (compression.zstd), "
                "'zstandard', or the 'zstd' CLI."
            ) from exc
        t_flag = "-T0" if threads <= 0 else f"-T{workers}"
        proc = subprocess.run(
            [zstd_bin, "-19", t_flag, "-q", "-c", "-"],
            input=raw,
            capture_output=True,
            timeout=300,
            check=False,
        )
        if proc.returncode != 0:
            err = proc.stderr.decode(errors="replace")
            raise RuntimeError(
                f"zstd CLI failed (rc={proc.returncode}): {err}"
            ) from exc
        return proc.stdout
    return bytes(zstd_mod.ZstdCompressor(level=19, threads=workers).compress(raw))


def decompress_zstd(compressed: bytes) -> bytes:
    """Decompress Zstd bytes via ``compression.zstd``, ``zstandard``, or CLI.

    Args:
        compressed: Zstd-compressed byte payload.

    Returns:
        Decompressed raw bytes.
    """
    try:
        from compression import zstd as std_zstd

        return std_zstd.decompress(compressed)
    except ImportError:
        pass

    try:
        zstd_mod = importlib.import_module("zstandard")
    except ImportError as exc:
        zstd_bin = shutil.which("zstd")
        if not zstd_bin:
            raise RuntimeError(
                "Zstd decompression requires Python 3.14+ (compression.zstd), "
                "'zstandard', or the 'zstd' CLI."
            ) from exc
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp_in = Path(tmpdir) / "blob.zst"
            tmp_in.write_bytes(compressed)
            proc = subprocess.run(
                [zstd_bin, "-d", "-q", "-c", str(tmp_in)],
                capture_output=True,
                timeout=120,
                check=False,
            )
        if proc.returncode != 0:
            err = proc.stderr.decode(errors="replace")
            raise RuntimeError(
                f"zstd CLI decompress failed (rc={proc.returncode}): {err}"
            ) from exc
        return proc.stdout
    return bytes(zstd_mod.ZstdDecompressor().decompress(compressed))


def validate_virtual_path(path: str) -> None:
    """Validate that an archive virtual path is safe and within 256 UTF-8 bytes.

    Args:
        path: POSIX-style archive entry path.

    Raises:
        ValueError: If the path is empty, too long, absolute, or traverses parents.
    """
    if not path or len(path.encode("utf-8")) > 256:
        raise ValueError(f"Invalid virtual path length: '{path}'")
    if path.startswith("/") or "\\" in path or ":" in path or ".." in path.split("/"):
        raise ValueError(f"Invalid virtual path: '{path}'")


def resolve_manifest_path(skin_dir: Path) -> Path:
    """Locate ``manifest.json`` or legacy ``skin.json`` in ``skin_dir``.

    Args:
        skin_dir: Root directory of the skin source tree.

    Returns:
        Path to the discovered manifest file.
    """
    for name in ("manifest.json", "skin.json"):
        candidate = skin_dir / name
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(f"Missing manifest.json or skin.json in {skin_dir}")


def resolve_frames_root(skin_dir: Path, frames_dir: Path | None) -> Path:
    """Locate the directory containing per-state PNG subdirectories.

    Args:
        skin_dir: Root directory of the skin source tree.
        frames_dir: Optional explicit override directory for frame folders.

    Returns:
        Path to the resolved frames root directory.
    """
    if frames_dir is not None:
        if not frames_dir.is_dir():
            raise NotADirectoryError(f"Frames directory not found: {frames_dir}")
        return frames_dir
    for candidate in (skin_dir / "frames", skin_dir / "sprites"):
        if candidate.is_dir():
            return candidate
    raise FileNotFoundError(f"Missing frames/ or sprites/ directory in {skin_dir}")


def sha256_bytes(data: bytes) -> str:
    """Return lowercase hex SHA-256 digest of ``data``.

    Args:
        data: Input byte payload.

    Returns:
        Lowercase 64-character hexadecimal SHA-256 digest.
    """
    return hashlib.sha256(data).hexdigest()


def _validate_voice_manifest(manifest: dict[str, Any], label: str) -> None:
    files = manifest.get("files", {})
    inf = manifest.get("inference", {})
    steer_mode = str(inf.get("steer_mode", "bures")).lower()
    hybrid_mode = str(inf.get("hybrid_mode", "seed-only")).lower()
    if steer_mode == "mlp":
        raise ValueError(
            f"{label}: steer_mode='mlp' (Head A) is no longer supported; "
            "use bures/coral/tangent-zca/adain"
        )
    if "anchor" not in files:
        raise ValueError(f"{label}: missing required 'anchor'")
    if hybrid_mode in ("nudge-only", "dual-hybrid") and "head_b" not in files:
        raise ValueError(f"{label}: requires 'head_b' for hybrid_mode='{hybrid_mode}'")


def _verify_blob_digest(raw: bytes, meta: dict[str, Any], label: str) -> None:
    expected_bytes = int(meta["bytes"])
    expected_sha = str(meta["sha256"]).lower()
    actual_sha = sha256_bytes(raw)
    if len(raw) != expected_bytes or actual_sha != expected_sha:
        raise ValueError(
            f"Integrity mismatch for {label}: "
            f"size {len(raw)} vs {expected_bytes}, "
            f"sha256 {actual_sha[:12]} vs {expected_sha[:12]}"
        )


def _read_voice_pack_dir(source: Path) -> tuple[bytes, dict[str, bytes]]:
    root = source
    nested = root / "voice" / "voice_manifest.json"
    if not (root / "voice_manifest.json").is_file() and nested.is_file():
        root = root / "voice"
    vm_path = root / "voice_manifest.json"
    if not vm_path.is_file():
        raise FileNotFoundError(f"Missing voice_manifest.json in {source}")
    manifest_bytes = vm_path.read_bytes()
    manifest = json.loads(manifest_bytes.decode("utf-8"))
    blobs: dict[str, bytes] = {}
    for key, meta in manifest.get("files", {}).items():
        fname = str(meta["filename"])
        fpath = root / fname
        if not fpath.is_file():
            raise FileNotFoundError(f"Missing expressive voice file '{key}': {fpath}")
        blobs[fname] = fpath.read_bytes()
    fallback = manifest.get("fallback_18m")
    if isinstance(fallback, dict) and fallback.get("filename"):
        fname = str(fallback["filename"])
        fpath = root / fname
        if not fpath.is_file():
            raise FileNotFoundError(f"Missing fallback_18m voice file: {fpath}")
        blobs[fname] = fpath.read_bytes()
    return manifest_bytes, blobs


def _read_voice_pack_zip(source: Path) -> tuple[bytes, dict[str, bytes]]:
    with zipfile.ZipFile(source, "r") as zf:
        names = zf.namelist()
        manifest_entries = [n for n in names if n.endswith("voice_manifest.json")]
        if not manifest_entries:
            raise FileNotFoundError(f"Missing voice_manifest.json inside {source}")
        manifest_entry = manifest_entries[0]
        prefix = manifest_entry[: -len("voice_manifest.json")]
        manifest_bytes = zf.read(manifest_entry)
        manifest = json.loads(manifest_bytes.decode("utf-8"))
        blobs: dict[str, bytes] = {}
        for key, meta in manifest.get("files", {}).items():
            fname = str(meta["filename"])
            entry = prefix + fname
            if entry not in names:
                raise FileNotFoundError(
                    f"Missing expressive voice entry '{key}' ({entry}) in {source}"
                )
            blobs[fname] = zf.read(entry)
        fallback = manifest.get("fallback_18m")
        if isinstance(fallback, dict) and fallback.get("filename"):
            fname = str(fallback["filename"])
            entry = prefix + fname
            if entry not in names:
                raise FileNotFoundError(
                    f"Missing fallback_18m voice entry ({entry}) in {source}"
                )
            blobs[fname] = zf.read(entry)
    return manifest_bytes, blobs


def load_verified_voice_pack(source: Path) -> list[AssetTuple]:
    """Load and SHA-256 verify an expressive voice pack from a directory or zip.

    Args:
        source: Path to a voice-pack directory or ``.zip`` bundle.

    Returns:
        List of verified ``(vpath, kind, raw_bytes, allow_compress)`` asset tuples.
    """
    if not source.exists():
        raise FileNotFoundError(f"Voice pack not found: {source}")
    if source.is_dir():
        manifest_bytes, blobs = _read_voice_pack_dir(source)
    elif source.suffix.lower() == ".zip":
        manifest_bytes, blobs = _read_voice_pack_zip(source)
    else:
        raise ValueError(
            f"Unsupported voice pack source (expected directory or .zip): {source}"
        )

    manifest = json.loads(manifest_bytes.decode("utf-8"))
    _validate_voice_manifest(manifest, f"voice_manifest.json in {source}")
    out: list[AssetTuple] = [
        ("voice/voice_manifest.json", KIND_MANIFEST, manifest_bytes, True)
    ]
    for key, meta in manifest.get("files", {}).items():
        fname = str(meta["filename"])
        raw = blobs[fname]
        _verify_blob_digest(raw, meta, f"expressive voice '{key}' ({fname})")
        out.append((f"voice/{fname}", KIND_SAFETENSORS, raw, False))

    fallback = manifest.get("fallback_18m")
    if isinstance(fallback, dict) and fallback.get("filename"):
        fname = str(fallback["filename"])
        raw = blobs[fname]
        _verify_blob_digest(raw, fallback, f"fallback_18m ({fname})")
        out.append((f"voice/{fname}", KIND_SAFETENSORS, raw, False))
    return out


def verify_expressive_voice_entries(
    wgs_path: Path, decoded: dict[str, bytes]
) -> tuple[bool, bool]:
    """Verify bundled expressive voice manifest and SHA-256 digests.

    Args:
        wgs_path: Archive path used in diagnostic messages.
        decoded: Mapping of archive virtual paths to decompressed bytes.

    Returns:
        Tuple of ``(has_expressive_voice, has_fallback_18m)``.
    """
    if "voice/voice_manifest.json" not in decoded:
        return False, False
    vm = json.loads(decoded["voice/voice_manifest.json"].decode("utf-8"))
    _validate_voice_manifest(vm, f"{wgs_path}: voice/voice_manifest.json")
    for key, meta in vm.get("files", {}).items():
        vpath = f"voice/{meta['filename']}"
        if vpath not in decoded:
            raise ValueError(
                f"{wgs_path}: missing expressive voice entry '{vpath}' ({key})"
            )
        _verify_blob_digest(decoded[vpath], meta, f"{wgs_path}: '{vpath}'")

    has_fallback_18m = False
    fallback = vm.get("fallback_18m")
    if isinstance(fallback, dict) and fallback.get("filename"):
        vpath = f"voice/{fallback['filename']}"
        if vpath not in decoded:
            raise ValueError(f"{wgs_path}: missing fallback_18m entry '{vpath}'")
        _verify_blob_digest(decoded[vpath], fallback, f"{wgs_path}: '{vpath}'")
        has_fallback_18m = True
    return True, has_fallback_18m


def _prepare_wgs_entry(
    item: AssetTuple,
    *,
    use_zstd: bool,
) -> tuple[str, int, bytes, int, int, int]:
    vpath, kind, raw_data, allow_compress = item
    validate_virtual_path(vpath)
    raw_crc = zlib.crc32(raw_data) & 0xFFFF_FFFF
    raw_len = len(raw_data)
    stored, codec = (raw_data, CODEC_RAW)
    if use_zstd and allow_compress:
        compressed = compress_zstd(raw_data, threads=1)
        if len(compressed) < raw_len:
            stored, codec = compressed, CODEC_ZSTD
    return vpath, kind, stored, codec, raw_crc, raw_len


def write_wgs_archive(
    output_wgs: Path,
    flags: int,
    assets: list[AssetTuple],
    *,
    codec_name: str = "zstd",
) -> tuple[int, int, int]:
    """Write a 64-byte-aligned ``.wgs`` archive with header and EOF TOC.

    Args:
        output_wgs: Destination ``.wgs`` file path.
        flags: Archive feature flag bitmask.
        assets: Ordered list of ``(vpath, kind, raw_bytes, allow_compress)`` tuples.
        codec_name: Compression codec (``"zstd"`` or ``"raw"``).

    Returns:
        Tuple of ``(entry_count, raw_total_bytes, archive_file_bytes)``.
    """
    use_zstd = codec_name == "zstd"
    output_wgs.parent.mkdir(parents=True, exist_ok=True)
    toc_entries: list[TocEntry] = []
    raw_total = 0

    max_workers = min(os.cpu_count() or 1, max(len(assets), 1))
    with ThreadPoolExecutor(max_workers=max_workers) as pool:
        prepared = list(
            pool.map(lambda it: _prepare_wgs_entry(it, use_zstd=use_zstd), assets)
        )

    with output_wgs.open("wb") as fout:
        fout.write(b"\x00" * ALIGNMENT)
        cursor = ALIGNMENT
        for vpath, kind, stored, codec, raw_crc, raw_len in prepared:
            if cursor % ALIGNMENT != 0:
                pad = ALIGNMENT - (cursor % ALIGNMENT)
                fout.write(b"\x00" * pad)
                cursor += pad
            raw_total += raw_len
            data_offset = cursor
            fout.write(stored)
            cursor += len(stored)
            toc_entries.append(
                TocEntry(
                    path=vpath,
                    codec=codec,
                    kind=kind,
                    crc32=raw_crc,
                    data_offset=data_offset,
                    stored_size=len(stored),
                    uncompressed_size=raw_len,
                )
            )

        toc_offset = cursor
        toc_buf = bytearray()
        for entry in toc_entries:
            path_bytes = entry.path.encode("utf-8")
            toc_buf.extend(struct.pack("<H", len(path_bytes)))
            toc_buf.extend(path_bytes)
            toc_buf.extend(
                struct.pack(
                    "<BBHIQQQ",
                    entry.codec,
                    entry.kind,
                    0,
                    entry.crc32,
                    entry.data_offset,
                    entry.stored_size,
                    entry.uncompressed_size,
                )
            )
        fout.write(toc_buf)
        fout.seek(0)
        header = struct.pack(
            "<8sIIQQ", MAGIC, flags, len(toc_entries), toc_offset, len(toc_buf)
        )
        if len(header) != HEADER_SIZE:
            raise RuntimeError(
                f"Unexpected WGS header length {len(header)} (expected {HEADER_SIZE})"
            )
        fout.write(header)

    return len(toc_entries), raw_total, output_wgs.stat().st_size


def read_wgs_entries(wgs_path: Path) -> tuple[int, list[AssetTuple]]:
    """Decode all entries from an existing ``.wgs`` archive for repacking.

    Args:
        wgs_path: Path to an existing ``.wgs`` archive.

    Returns:
        Tuple of ``(flags, assets)`` with all entries decompressed.
    """
    data = wgs_path.read_bytes()
    magic, flags, entry_count, toc_offset, _toc_len = struct.unpack(
        "<8sIIQQ", data[:HEADER_SIZE]
    )
    if magic != MAGIC:
        raise ValueError(f"{wgs_path}: invalid magic {magic!r}")
    pos = toc_offset
    assets: list[AssetTuple] = []
    for _ in range(entry_count):
        (path_len,) = struct.unpack("<H", data[pos : pos + 2])
        pos += 2
        vpath = data[pos : pos + path_len].decode("utf-8")
        pos += path_len
        codec, kind, _res, _crc, data_offset, stored_size, _uncomp = struct.unpack(
            "<BBHIQQQ", data[pos : pos + 32]
        )
        pos += 32
        blob = data[data_offset : data_offset + stored_size]
        raw = blob if codec == CODEC_RAW else decompress_zstd(blob)
        assets.append((vpath, kind, raw, kind != KIND_SAFETENSORS))
    return flags, assets


def inject_voice_pack_into_wgs(
    input_wgs: Path,
    output_wgs: Path,
    voice_pack: Path,
    *,
    codec_name: str = "zstd",
) -> dict[str, Any]:
    """Repack an existing ``.wgs`` archive, replacing its optional voice bundle.

    Args:
        input_wgs: Source ``.wgs`` archive path.
        output_wgs: Destination ``.wgs`` archive path.
        voice_pack: Directory or ``.zip`` containing the verified expressive voice pack.
        codec_name: Compression codec (``"zstd"`` or ``"raw"``).

    Returns:
        Summary dictionary containing skin metadata and archive byte counts.
    """
    verify_wgs(input_wgs)
    old_flags, old_assets = read_wgs_entries(input_wgs)
    voice_assets = load_verified_voice_pack(voice_pack)

    manifest_raw: bytes | None = None
    kept_assets: list[AssetTuple] = []
    for vpath, kind, raw, allow_compress in old_assets:
        if vpath.startswith("voice/"):
            continue
        if vpath == "manifest.json":
            manifest_raw = raw
            continue
        kept_assets.append((vpath, kind, raw, allow_compress))

    if manifest_raw is None:
        raise ValueError(f"{input_wgs}: missing manifest.json")
    manifest = json.loads(manifest_raw.decode("utf-8"))
    manifest["expressive_voice_bundled"] = True
    new_manifest_bytes = (json.dumps(manifest, indent=2) + "\n").encode("utf-8")

    new_assets: list[AssetTuple] = [
        ("manifest.json", KIND_MANIFEST, new_manifest_bytes, True),
        *kept_assets,
        *voice_assets,
    ]
    tmp_out = output_wgs.with_suffix(output_wgs.suffix + ".tmp")
    entry_count, raw_total, file_size = write_wgs_archive(
        tmp_out,
        old_flags | FLAG_HAS_EXPRESSIVE_VOICE,
        new_assets,
        codec_name=codec_name,
    )
    tmp_out.replace(output_wgs)
    return {
        "skin_id": manifest["id"],
        "output": str(output_wgs),
        "frame_size": f"{manifest['frame_width']}x{manifest['frame_height']}",
        "entries": entry_count,
        "raw_bytes": raw_total,
        "wgs_bytes": file_size,
    }


def resolve_voice_file(skin_dir: Path, skin_id: str) -> Path | None:
    """Locate an optional standalone ``.safetensors`` voice file for a skin.

    Args:
        skin_dir: Root directory of the skin source tree.
        skin_id: Canonical skin identifier used to disambiguate filenames.

    Returns:
        Path to the standalone voice file, or ``None`` if absent.
    """
    direct = skin_dir / "voice.safetensors"
    if direct.is_file():
        return direct
    voice_dir = skin_dir / "voice"
    if not voice_dir.is_dir():
        return None
    if (voice_dir / "voice_manifest.json").is_file():
        preferred = voice_dir / f"{skin_id}.safetensors"
        return preferred if preferred.is_file() else None
    matches = sorted(voice_dir.glob("*.safetensors"))
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        preferred = [p for p in matches if p.stem.lower() == skin_id.lower()]
        if len(preferred) == 1:
            return preferred[0]
        raise ValueError(
            f"Ambiguous .safetensors voice files in {voice_dir}: "
            f"{[p.name for p in matches]}"
        )
    return None


def _load_state_entry(
    state_dir: Path,
    state_name: str,
    state_cfg: dict[str, Any],
    *,
    skip_debug_grid: bool,
) -> tuple[list[tuple[str, bytes, int, int]], dict[str, Any]]:
    if not state_dir.is_dir():
        raise FileNotFoundError(
            f"Missing frame directory for state '{state_name}': {state_dir}"
        )
    png_files = sorted(
        (
            p
            for p in state_dir.glob("*.png")
            if not (skip_debug_grid and p.stem.endswith("_debug_grid"))
        ),
        key=natural_frame_key,
    )
    if not (1 <= len(png_files) <= 32):
        raise ValueError(
            f"State '{state_name}' in {state_dir} has {len(png_files)} PNG frames "
            "(must be 1..=32)"
        )
    records: list[tuple[str, bytes, int, int]] = []
    for idx, png_path in enumerate(png_files):
        png_bytes = png_path.read_bytes()
        w, h, _ = parse_png_ihdr(png_bytes, str(png_path))
        records.append((f"frames/{state_name}/{idx:03d}.png", png_bytes, w, h))
    state_out: dict[str, Any] = {
        "frames": len(png_files),
        "loop": bool(state_cfg.get("loop", True)),
        "pattern": f"frames/{state_name}/{{index:03}}.png",
    }
    if state_cfg.get("next") is not None:
        state_out["next"] = str(state_cfg["next"])
    return records, state_out


def _append_verified_records(
    records: list[tuple[str, bytes, int, int]],
    expected_dims: tuple[int, int] | None,
    *,
    frame_blobs: list[tuple[str, bytes]],
    dim_mismatches: list[str],
) -> tuple[int, int] | None:
    for vpath, png_bytes, w, h in records:
        if expected_dims is None:
            expected_dims = (w, h)
        elif (w, h) != expected_dims:
            dim_mismatches.append(
                f"  {vpath}: {w}x{h} (expected {expected_dims[0]}x{expected_dims[1]})"
            )
        frame_blobs.append((vpath, png_bytes))
    return expected_dims


def _collect_state_frames(
    frames_root: Path,
    states_in: dict[str, Any],
) -> tuple[list[tuple[str, bytes]], dict[str, dict[str, Any]], tuple[int, int]]:
    frame_blobs: list[tuple[str, bytes]] = []
    expected_dims: tuple[int, int] | None = None
    dim_mismatches: list[str] = []
    normalized_states: dict[str, dict[str, Any]] = {}

    for state_name in REQUIRED_STATES:
        records, state_out = _load_state_entry(
            frames_root / state_name,
            state_name,
            states_in[state_name],
            skip_debug_grid=True,
        )
        expected_dims = _append_verified_records(
            records,
            expected_dims,
            frame_blobs=frame_blobs,
            dim_mismatches=dim_mismatches,
        )
        normalized_states[state_name] = state_out

    if dim_mismatches:
        raise ValueError(
            "Frame dimension mismatch across states (refusing to pack):\n"
            + "\n".join(dim_mismatches)
        )
    if expected_dims is None:
        raise ValueError(f"No PNG frames found in {frames_root}")

    for extra_state, extra_cfg in states_in.items():
        if extra_state in normalized_states:
            continue
        records, state_out = _load_state_entry(
            frames_root / extra_state, extra_state, extra_cfg, skip_debug_grid=False
        )
        _append_verified_records(
            records,
            expected_dims,
            frame_blobs=frame_blobs,
            dim_mismatches=dim_mismatches,
        )
        normalized_states[extra_state] = state_out

    if dim_mismatches:
        raise ValueError(
            "Frame dimension mismatch across extra states (refusing to pack):\n"
            + "\n".join(dim_mismatches)
        )
    return frame_blobs, normalized_states, expected_dims


def _load_optional_bundles(
    skin_dir: Path, skin_id: str, *, voice_pack: Path | None
) -> tuple[int, bytes | None, bytes | None, list[AssetTuple]]:
    flags = 0
    theme_bytes: bytes | None = None
    theme_path = skin_dir / "theme.css"
    if theme_path.is_file():
        theme_text = theme_path.read_text(encoding="utf-8")
        validate_theme_css(theme_text)
        theme_bytes = theme_text.encode("utf-8")
        flags |= FLAG_HAS_THEME_CSS
    voice_bytes: bytes | None = None
    voice_path = resolve_voice_file(skin_dir, skin_id)
    if voice_path is not None:
        voice_bytes = voice_path.read_bytes()
        flags |= FLAG_HAS_VOICE
    expressive_assets: list[AssetTuple] = []
    if voice_pack is not None:
        expressive_assets = load_verified_voice_pack(voice_pack)
        flags |= FLAG_HAS_EXPRESSIVE_VOICE
    elif (skin_dir / "voice" / "voice_manifest.json").is_file():
        expressive_assets = load_verified_voice_pack(skin_dir / "voice")
        flags |= FLAG_HAS_EXPRESSIVE_VOICE
    return flags, theme_bytes, voice_bytes, expressive_assets


def _merge_opaque_runs(
    xs: list[int],
    *,
    max_gap: int,
    min_run: int,
) -> list[tuple[int, int]]:
    """Collapse sorted opaque column indices into contiguous runs, bridging tiny gaps."""
    runs: list[tuple[int, int]] = []
    run_start = xs[0]
    run_end = xs[0]
    for xi in xs[1:]:
        if xi - run_end <= max_gap:
            run_end = xi
        else:
            if run_end - run_start + 1 >= min_run:
                runs.append((run_start, run_end))
            run_start = xi
            run_end = xi
    if run_end - run_start + 1 >= min_run:
        runs.append((run_start, run_end))
    return runs


def _compute_frame1_hitbox_rects(
    frame_blobs: list[tuple[str, bytes]],
    frame_w: int,
    frame_h: int,
    *,
    bands: int = 16,
    alpha_threshold: int = 32,
) -> list[list[float]]:
    """Slice Frame 1 of the ``idle`` state into horizontal alpha-silhouette bands.

    Each returned ``[x, y, w, h]`` rectangle is normalized to ``[0.0, 1.0]``
    relative to ``(frame_w, frame_h)`` so the frontend can feed exact
    silhouette hitboxes (preserving ear tips while keeping empty space
    between ears click-through) to Win32 ``update_hit_region``.
    """
    if frame_w <= 0 or frame_h <= 0 or not frame_blobs:
        return []

    idle_blobs = [pair for pair in frame_blobs if pair[0].startswith("frames/idle/")]
    chosen_blob = (
        min(idle_blobs, key=lambda pair: pair[0])[1]
        if idle_blobs
        else frame_blobs[0][1]
    )

    import numpy as np
    from PIL import Image

    with Image.open(io.BytesIO(chosen_blob)) as img:
        rgba = img.convert("RGBA")
        if rgba.size != (frame_w, frame_h):
            rgba = rgba.resize((frame_w, frame_h), Image.Resampling.NEAREST)
        alpha = np.asarray(rgba, dtype=np.uint8)[:, :, 3]

    opaque_mask = alpha >= alpha_threshold
    if not bool(opaque_mask.any()):
        return []

    max_gap = max(2, round(frame_w * 0.04))
    min_run = max(2, round(frame_w * 0.01))
    rects: list[list[float]] = []

    for band_idx in range(bands):
        y0 = (band_idx * frame_h) // bands
        y1 = ((band_idx + 1) * frame_h) // bands
        if y1 <= y0:
            continue
        xs = [int(x) for x in np.flatnonzero(opaque_mask[y0:y1, :].any(axis=0))]
        if not xs:
            continue

        y_norm = round(y0 / frame_h, 4)
        h_norm = round((y1 - y0) / frame_h, 4)
        for rx0, rx1 in _merge_opaque_runs(xs, max_gap=max_gap, min_run=min_run):
            rects.append(
                [
                    round(rx0 / frame_w, 4),
                    y_norm,
                    round((rx1 - rx0 + 1) / frame_w, 4),
                    h_norm,
                ]
            )

    return rects


def pack_wgs(
    skin_dir: Path,
    output_wgs: Path,
    *,
    codec_name: str = "zstd",
    frames_dir: Path | None = None,
    voice_pack: Path | None = None,
) -> dict[str, Any]:
    """Validate ``skin_dir``, pack into ``output_wgs``, and return summary metrics.

    Args:
        skin_dir: Root directory containing manifest, frames, and optional assets.
        output_wgs: Destination ``.wgs`` archive path.
        codec_name: Compression codec (``"zstd"`` or ``"raw"``).
        frames_dir: Optional explicit override directory for state frame folders.
        voice_pack: Optional expressive voice pack directory or ``.zip``.

    Returns:
        Summary dictionary containing skin metadata and archive byte counts.
    """
    if not skin_dir.is_dir():
        raise NotADirectoryError(f"Skin directory not found: {skin_dir}")

    manifest_src_path = resolve_manifest_path(skin_dir)
    try:
        parsed_manifest = SkinManifestInput.model_validate_json(
            manifest_src_path.read_text(encoding="utf-8")
        )
    except ValidationError as exc:
        raise ValueError(f"Invalid skin manifest {manifest_src_path}: {exc}") from exc

    skin_id = (parsed_manifest.id or skin_dir.name).strip()
    if not skin_id or any(ch in skin_id for ch in ("/", "\\", "..")):
        raise ValueError(f"Invalid skin id: '{skin_id}'")

    states_in = parsed_manifest.states
    for req in REQUIRED_STATES:
        if req not in states_in:
            raise ValueError(
                f"Skin '{skin_id}' missing required state '{req}' "
                f"in {manifest_src_path}"
            )

    frames_root = resolve_frames_root(skin_dir, frames_dir)
    frame_blobs, normalized_states, (frame_w, frame_h) = _collect_state_frames(
        frames_root, states_in
    )
    hitbox_rects = _compute_frame1_hitbox_rects(frame_blobs, frame_w, frame_h)

    flags, theme_bytes, voice_bytes, expressive_assets = _load_optional_bundles(
        skin_dir, skin_id, voice_pack=voice_pack
    )

    manifest_v2 = {
        "schema_version": 2,
        "id": skin_id,
        "name": parsed_manifest.name or skin_id,
        "author": parsed_manifest.author or "Word Gremlin Core",
        "frame_width": frame_w,
        "frame_height": frame_h,
        "fps": parsed_manifest.fps,
        "voice_bundled": voice_bytes is not None,
        "expressive_voice_bundled": bool(expressive_assets),
        "theme_path": "theme.css" if theme_bytes is not None else None,
        "states": normalized_states,
        "anchors": parsed_manifest.anchors,
        "persona": parsed_manifest.persona,
        "hitbox_rects": hitbox_rects,
    }
    manifest_bytes = (json.dumps(manifest_v2, indent=2) + "\n").encode("utf-8")

    assets: list[AssetTuple] = [("manifest.json", KIND_MANIFEST, manifest_bytes, True)]
    if theme_bytes is not None:
        assets.append(("theme.css", KIND_CSS, theme_bytes, True))
    if voice_bytes is not None:
        assets.append(("voice.safetensors", KIND_SAFETENSORS, voice_bytes, False))
    assets.extend(expressive_assets)
    assets.extend((vpath, KIND_FRAME, blob, True) for vpath, blob in frame_blobs)

    entry_count, raw_total, file_size = write_wgs_archive(
        output_wgs, flags, assets, codec_name=codec_name
    )
    return {
        "skin_id": skin_id,
        "output": str(output_wgs),
        "frame_size": f"{frame_w}x{frame_h}",
        "entries": entry_count,
        "raw_bytes": raw_total,
        "wgs_bytes": file_size,
    }


def _parse_single_toc_entry(
    data: bytes,
    wgs_path: Path,
    pos: int,
    *,
    index: int,
    toc_bounds: tuple[int, int],
) -> tuple[TocEntry, int]:
    toc_offset, toc_end = toc_bounds
    if pos + 2 > toc_end:
        raise ValueError(f"{wgs_path}: truncated TOC at entry {index}")
    (path_len,) = struct.unpack("<H", data[pos : pos + 2])
    pos += 2
    if not (1 <= path_len <= 256) or pos + path_len + 32 > toc_end:
        raise ValueError(f"{wgs_path}: invalid TOC entry {index} path_len={path_len}")
    vpath = data[pos : pos + path_len].decode("utf-8")
    pos += path_len
    validate_virtual_path(vpath)

    codec, kind, reserved, crc32, data_offset, stored_size, uncomp_size = struct.unpack(
        "<BBHIQQQ", data[pos : pos + 32]
    )
    pos += 32

    if reserved != 0:
        raise ValueError(f"{wgs_path}: non-zero reserved field on '{vpath}'")
    if data_offset % ALIGNMENT != 0:
        raise ValueError(
            f"{wgs_path}: unaligned data_offset {data_offset} on '{vpath}'"
        )
    if data_offset + stored_size > toc_offset:
        raise ValueError(f"{wgs_path}: out-of-bounds blob on '{vpath}'")
    if kind == KIND_SAFETENSORS and codec != CODEC_RAW:
        raise ValueError(f"{wgs_path}: safetensors '{vpath}' must use codec=0")
    entry = TocEntry(vpath, codec, kind, crc32, data_offset, stored_size, uncomp_size)
    return entry, pos


def _parse_and_validate_toc(
    data: bytes,
    wgs_path: Path,
    *,
    entry_count: int,
    toc_offset: int,
    toc_length: int,
) -> dict[str, TocEntry]:
    pos = toc_offset
    toc_end = toc_offset + toc_length
    entries: dict[str, TocEntry] = {}

    for i in range(entry_count):
        entry, pos = _parse_single_toc_entry(
            data,
            wgs_path,
            pos,
            index=i,
            toc_bounds=(toc_offset, toc_end),
        )
        if entry.path in entries:
            raise ValueError(f"{wgs_path}: duplicate TOC path '{entry.path}'")
        entries[entry.path] = entry

    if pos != toc_end:
        raise ValueError(f"{wgs_path}: {toc_end - pos} trailing unread bytes in TOC")
    return entries


def _decode_archive_entries(
    wgs_path: Path, data: bytes, entries: dict[str, TocEntry]
) -> dict[str, bytes]:
    decoded: dict[str, bytes] = {}
    for vpath, entry in entries.items():
        blob = data[entry.data_offset : entry.data_offset + entry.stored_size]
        if entry.codec == CODEC_RAW:
            raw = blob
        elif entry.codec == CODEC_ZSTD:
            raw = decompress_zstd(blob)
        else:
            raise ValueError(
                f"{wgs_path}: unsupported codec {entry.codec} on '{vpath}'"
            )
        if len(raw) != entry.uncompressed_size:
            raise ValueError(
                f"{wgs_path}: size mismatch on '{vpath}' "
                f"(got {len(raw)}, expected {entry.uncompressed_size})"
            )
        actual_crc = zlib.crc32(raw) & 0xFFFF_FFFF
        if actual_crc != entry.crc32:
            raise ValueError(
                f"{wgs_path}: CRC-32 mismatch on '{vpath}' "
                f"(got 0x{actual_crc:08x}, expected 0x{entry.crc32:08x})"
            )
        decoded[vpath] = raw
    return decoded


def _verify_header(wgs_path: Path, data: bytes) -> tuple[int, int, int]:
    if len(data) < ALIGNMENT:
        raise ValueError(
            f"{wgs_path}: file too small ({len(data)} bytes < {ALIGNMENT})"
        )
    magic, flags, entry_count, toc_offset, toc_length = struct.unpack(
        "<8sIIQQ", data[:HEADER_SIZE]
    )
    if magic != MAGIC:
        raise ValueError(f"{wgs_path}: invalid magic {magic!r}")
    if flags & ~ALLOWED_FLAGS_MASK != 0:
        raise ValueError(f"{wgs_path}: reserved flag bits set: 0x{flags:08x}")
    if entry_count < 1:
        raise ValueError(f"{wgs_path}: entry_count must be >= 1")
    if toc_offset < ALIGNMENT or toc_offset + toc_length != len(data):
        raise ValueError(
            f"{wgs_path}: invalid TOC bounds (toc_offset={toc_offset}, "
            f"toc_length={toc_length}, file_size={len(data)})"
        )
    return entry_count, toc_offset, toc_length


def _verify_manifest_frames(
    wgs_path: Path, decoded: dict[str, bytes]
) -> tuple[dict[str, Any], int, int]:
    if "manifest.json" not in decoded:
        raise ValueError(f"{wgs_path}: missing manifest.json")
    manifest = json.loads(decoded["manifest.json"].decode("utf-8"))
    if manifest.get("schema_version") != 2:
        raise ValueError(
            f"{wgs_path}: expected schema_version=2, "
            f"got {manifest.get('schema_version')}"
        )
    fw = int(manifest["frame_width"])
    fh = int(manifest["frame_height"])
    states = manifest["states"]
    for req in REQUIRED_STATES:
        if req not in states:
            raise ValueError(f"{wgs_path}: manifest missing required state '{req}'")
    for state_name, cfg in states.items():
        pattern = str(cfg["pattern"])
        for idx in range(int(cfg["frames"])):
            fpath = pattern.replace("{index:03}", f"{idx:03d}")
            if fpath not in decoded:
                raise ValueError(
                    f"{wgs_path}: missing frame '{fpath}' for state '{state_name}'"
                )
            w, h, _ = parse_png_ihdr(decoded[fpath], f"{wgs_path}:{fpath}")
            if (w, h) != (fw, fh):
                raise ValueError(
                    f"{wgs_path}: frame '{fpath}' is {w}x{h}, expected {fw}x{fh}"
                )
    return manifest, fw, fh


def verify_wgs(wgs_path: Path) -> dict[str, Any]:
    """Strictly verify a ``.wgs`` archive header, TOC, alignment, CRC-32, and manifest.

    Args:
        wgs_path: Path to the ``.wgs`` archive to verify.

    Returns:
        Verification summary dictionary with skin metadata and entry counts.
    """
    if not wgs_path.is_file():
        raise FileNotFoundError(f"WGS archive not found: {wgs_path}")
    data = wgs_path.read_bytes()
    entry_count, toc_offset, toc_length = _verify_header(wgs_path, data)
    entries = _parse_and_validate_toc(
        data,
        wgs_path,
        entry_count=entry_count,
        toc_offset=toc_offset,
        toc_length=toc_length,
    )
    decoded = _decode_archive_entries(wgs_path, data, entries)
    manifest, fw, fh = _verify_manifest_frames(wgs_path, decoded)
    if "theme.css" in decoded:
        validate_theme_css(decoded["theme.css"].decode("utf-8"))
    has_expressive, has_fallback_18m = verify_expressive_voice_entries(
        wgs_path, decoded
    )
    return {
        "skin_id": manifest["id"],
        "file_bytes": len(data),
        "entries": len(entries),
        "frame_size": f"{fw}x{fh}",
        "voice_bundled": bool(manifest.get("voice_bundled")),
        "expressive_voice_bundled": has_expressive,
        "fallback_18m_bundled": has_fallback_18m,
    }


def _run_preprocess_step(cmd: list[str], label: str, *, timeout: float = 300.0) -> None:
    proc = subprocess.run(
        cmd, capture_output=True, text=True, timeout=timeout, check=False
    )
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip()
        raise RuntimeError(f"{label} failed (exit {proc.returncode}): {detail}")


def _pack_with_preset(
    staged_dir: Path,
    output_wgs: Path,
    preset_path: Path,
    *,
    codec_name: str,
    voice_pack: Path | None,
) -> dict[str, Any]:
    if not preset_path.is_file():
        raise FileNotFoundError(f"Bayer preset not found: {preset_path}")
    sprites_dir = staged_dir / "sprites"
    if not sprites_dir.is_dir():
        raise FileNotFoundError(f"Missing staged sprites directory: {sprites_dir}")
    scripts_dir = Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory(prefix="wg_pack_") as tmp:
        tmp_root = Path(tmp)
        norm_dir = tmp_root / "norm"
        dith_dir = tmp_root / "dithered"
        _run_preprocess_step(
            [
                sys.executable,
                str(scripts_dir / "normalize_sprites.py"),
                str(sprites_dir),
                str(norm_dir),
                "--ref-action",
                "idle",
                "--ref-frame",
                "0",
            ],
            "normalize_sprites.py",
        )
        _run_preprocess_step(
            [
                sys.executable,
                str(scripts_dir / "bayer_dither.py"),
                str(norm_dir),
                str(dith_dir),
                "--preset",
                str(preset_path),
            ],
            "bayer_dither.py",
        )
        return pack_wgs(
            staged_dir,
            output_wgs,
            codec_name=codec_name,
            frames_dir=dith_dir,
            voice_pack=voice_pack,
        )


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Pack or verify Word Gremlin .wgs v1 skin archives."
    )
    parser.add_argument(
        "input",
        type=Path,
        help="Staged skin directory (pack) or .wgs file (--verify / --voice-pack).",
    )
    parser.add_argument("output", type=Path, nargs="?", default=None)
    parser.add_argument("--codec", choices=("raw", "zstd"), default="zstd")
    parser.add_argument("--frames-dir", type=Path, default=None)
    parser.add_argument(
        "--preset",
        type=Path,
        default=None,
        help=(
            "Optional Bayer preset JSON; runs normalize_sprites.py + bayer_dither.py "
            "in an ephemeral temp dir before packing (leaves work/ untouched)."
        ),
    )
    parser.add_argument("--voice-pack", type=Path, default=None)
    parser.add_argument("--verify", action="store_true")
    return parser


def _dispatch_pack(args: argparse.Namespace) -> dict[str, Any]:
    if args.output is None:
        raise ValueError("Output .wgs path is required when packing.")
    if args.preset is not None and args.frames_dir is not None:
        raise ValueError("--preset cannot be combined with --frames-dir.")
    if args.input.is_file() and args.input.suffix.lower() == ".wgs":
        if args.preset is not None:
            raise ValueError("--preset applies only when packing a staged skin dir.")
        if args.voice_pack is None:
            raise ValueError(
                "Repacking an existing .wgs file requires --voice-pack <zip_or_dir>."
            )
        return inject_voice_pack_into_wgs(
            args.input, args.output, args.voice_pack, codec_name=args.codec
        )
    if args.preset is not None:
        return _pack_with_preset(
            args.input,
            args.output,
            args.preset,
            codec_name=args.codec,
            voice_pack=args.voice_pack,
        )
    return pack_wgs(
        args.input,
        args.output,
        codec_name=args.codec,
        frames_dir=args.frames_dir,
        voice_pack=args.voice_pack,
    )


def main(argv: list[str] | None = None) -> int:
    """Pack or verify a ``.wgs`` skin archive from CLI arguments.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success, 1 on failure).
    """
    args = _build_parser().parse_args(argv)
    try:
        if args.verify:
            info = verify_wgs(args.input)
            mb = info["file_bytes"] / (1024 * 1024)
            print(
                f"PASS [verify {args.input.name}]: id={info['skin_id']}, "
                f"{info['entries']} entries, frame={info['frame_size']}, "
                f"voice={info['voice_bundled']}, "
                f"expressive={info['expressive_voice_bundled']}, "
                f"lite18m={info['fallback_18m_bundled']}, size={mb:.2f} MB"
            )
            return 0

        info = _dispatch_pack(args)
        raw_mb = info["raw_bytes"] / (1024 * 1024)
        wgs_mb = info["wgs_bytes"] / (1024 * 1024)
        print(
            f"PASS [pack {info['skin_id']}]: {info['entries']} entries, "
            f"frame={info['frame_size']}, raw={raw_mb:.2f} MB -> "
            f"wgs={wgs_mb:.2f} MB ({info['output']})"
        )
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    else:
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
