#!/usr/bin/env python3
"""
Pack and verify Word Gremlin Skin Archive (.wgs v1) binary files.

Validates all 8 required states, enforces uniform PNG IHDR geometry
(color_type 3 or 6), normalizes manifest.json to schema_version=2,
compresses frames/manifest/CSS with Zstd (keeping voice.safetensors
uncompressed at 64-byte alignment for zero-copy memmap2 reads), and
writes IEEE CRC-32 checksums into the EOF Table of Contents.
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile
import zlib

MAGIC = b"WGSKIN\x00\x01"
HEADER_SIZE = 32
ALIGNMENT = 64

FLAG_HAS_VOICE = 0x0000_0001
FLAG_HAS_THEME_CSS = 0x0000_0002
FLAG_HAS_ZSTD_DICT = 0x0000_0004
FLAG_HAS_EXPRESSIVE_VOICE = 0x0000_0008
ALLOWED_FLAGS_MASK = (
    FLAG_HAS_VOICE
    | FLAG_HAS_THEME_CSS
    | FLAG_HAS_ZSTD_DICT
    | FLAG_HAS_EXPRESSIVE_VOICE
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
_NUM_RE = re.compile(r"(\d+)")


@dataclass(frozen=True)
class TocEntry:
    path: str
    codec: int
    kind: int
    crc32: int
    data_offset: int
    stored_size: int
    uncompressed_size: int


def natural_frame_key(path: Path) -> tuple[int, str]:
    match = _NUM_RE.search(path.stem)
    if match:
        return (int(match.group(1)), path.name)
    return (sys.maxsize, path.name)


def parse_png_ihdr(data: bytes, label: str) -> tuple[int, int, int]:
    """Validate PNG signature + IHDR and return `(width, height, color_type)`."""
    if len(data) < 33 or data[:8] != PNG_SIGNATURE:
        raise ValueError(f"{label}: invalid PNG signature")
    if data[12:16] != b"IHDR":
        raise ValueError(f"{label}: missing PNG IHDR chunk")
    width, height = struct.unpack(">II", data[16:24])
    color_type = data[25]
    if color_type not in (3, 6):
        raise ValueError(
            f"{label}: unsupported PNG color_type={color_type} (expected 3=indexed or 6=RGBA)"
        )
    if not (32 <= width <= 2048) or not (32 <= height <= 2048):
        raise ValueError(
            f"{label}: dimensions {width}x{height} outside allowed range 32..=2048"
        )
    return width, height, color_type


def validate_theme_css(css_text: str) -> None:
    lower = css_text.lower()
    for token in FORBIDDEN_CSS_TOKENS:
        if token in lower:
            raise ValueError(f"theme.css contains forbidden external/script reference: '{token}'")


def compress_zstd(raw: bytes) -> bytes:
    """Compress bytes using Zstd level 19 via `zstandard` module or `zstd` CLI."""
    try:
        import zstandard as zstd  # type: ignore

        cctx = zstd.ZstdCompressor(level=19)
        return cctx.compress(raw)
    except ImportError:
        zstd_bin = shutil.which("zstd")
        if not zstd_bin:
            raise RuntimeError(
                "Zstd compression requires either Python 'zstandard' or 'zstd' CLI on PATH."
            )
        proc = subprocess.run(
            [zstd_bin, "-19", "-q", "-c", "-"],
            input=raw,
            capture_output=True,
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(f"zstd CLI failed (rc={proc.returncode}): {proc.stderr.decode(errors='replace')}")
        return proc.stdout


def decompress_zstd(compressed: bytes) -> bytes:
    """Decompress Zstd bytes via `zstandard` module or `zstd` CLI."""
    try:
        import zstandard as zstd  # type: ignore

        dctx = zstd.ZstdDecompressor()
        return dctx.decompress(compressed)
    except ImportError:
        zstd_bin = shutil.which("zstd")
        if not zstd_bin:
            raise RuntimeError(
                "Zstd decompression requires either Python 'zstandard' or 'zstd' CLI on PATH."
            )
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp_in = Path(tmpdir) / "blob.zst"
            tmp_in.write_bytes(compressed)
            proc = subprocess.run(
                [zstd_bin, "-d", "-q", "-c", str(tmp_in)],
                capture_output=True,
                check=False,
            )
        if proc.returncode != 0:
            raise RuntimeError(f"zstd CLI decompress failed (rc={proc.returncode}): {proc.stderr.decode(errors='replace')}")
        return proc.stdout


def validate_virtual_path(path: str) -> None:
    if not path or len(path.encode("utf-8")) > 256:
        raise ValueError(f"Invalid virtual path length: '{path}'")
    if path.startswith("/") or "\\" in path or ":" in path or ".." in path.split("/"):
        raise ValueError(f"Invalid virtual path: '{path}'")


def resolve_manifest_path(skin_dir: Path) -> Path:
    manifest = skin_dir / "manifest.json"
    if manifest.is_file():
        return manifest
    skin_json = skin_dir / "skin.json"
    if skin_json.is_file():
        return skin_json
    raise FileNotFoundError(f"Missing manifest.json or skin.json in {skin_dir}")


def resolve_frames_root(skin_dir: Path, frames_dir: Path | None) -> Path:
    if frames_dir is not None:
        if not frames_dir.is_dir():
            raise NotADirectoryError(f"Frames directory not found: {frames_dir}")
        return frames_dir
    for candidate in (skin_dir / "frames", skin_dir / "sprites"):
        if candidate.is_dir():
            return candidate
    raise FileNotFoundError(f"Missing frames/ or sprites/ directory in {skin_dir}")


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def load_verified_voice_pack(source: Path) -> list[tuple[str, int, bytes, bool]]:
    """Load and SHA-256 verify an expressive voice pack from a directory or .zip bundle."""
    if not source.exists():
        raise FileNotFoundError(f"Voice pack not found: {source}")

    blobs: dict[str, bytes] = {}
    manifest_bytes: bytes

    if source.is_dir():
        root = source
        if not (root / "voice_manifest.json").is_file() and (root / "voice" / "voice_manifest.json").is_file():
            root = root / "voice"
        vm_path = root / "voice_manifest.json"
        if not vm_path.is_file():
            raise FileNotFoundError(f"Missing voice_manifest.json in {source}")
        manifest_bytes = vm_path.read_bytes()
        manifest = json.loads(manifest_bytes.decode("utf-8"))
        files = manifest.get("files", {})
        for key, meta in files.items():
            fname = str(meta["filename"])
            fpath = root / fname
            if not fpath.is_file():
                raise FileNotFoundError(f"Missing expressive voice file '{key}': {fpath}")
            blobs[fname] = fpath.read_bytes()
        fallback_18m = manifest.get("fallback_18m")
        if isinstance(fallback_18m, dict) and fallback_18m.get("filename"):
            fname = str(fallback_18m["filename"])
            fpath = root / fname
            if not fpath.is_file():
                raise FileNotFoundError(f"Missing fallback_18m voice file: {fpath}")
            blobs[fname] = fpath.read_bytes()
    elif source.suffix.lower() == ".zip":
        with zipfile.ZipFile(source, "r") as zf:
            names = zf.namelist()
            manifest_entries = [n for n in names if n.endswith("voice_manifest.json")]
            if not manifest_entries:
                raise FileNotFoundError(f"Missing voice_manifest.json inside {source}")
            manifest_entry = manifest_entries[0]
            prefix = manifest_entry[: -len("voice_manifest.json")]
            manifest_bytes = zf.read(manifest_entry)
            manifest = json.loads(manifest_bytes.decode("utf-8"))
            files = manifest.get("files", {})
            for key, meta in files.items():
                fname = str(meta["filename"])
                entry = prefix + fname
                if entry not in names:
                    raise FileNotFoundError(f"Missing expressive voice entry '{key}' ({entry}) in {source}")
                blobs[fname] = zf.read(entry)
            fallback_18m = manifest.get("fallback_18m")
            if isinstance(fallback_18m, dict) and fallback_18m.get("filename"):
                fname = str(fallback_18m["filename"])
                entry = prefix + fname
                if entry not in names:
                    raise FileNotFoundError(f"Missing fallback_18m voice entry ({entry}) in {source}")
                blobs[fname] = zf.read(entry)
    else:
        raise ValueError(f"Unsupported voice pack source (expected directory or .zip): {source}")

    files = manifest.get("files", {})
    inf = manifest.get("inference", {})
    steer_mode = str(inf.get("steer_mode", "bures")).lower()
    hybrid_mode = str(inf.get("hybrid_mode", "seed-only")).lower()
    if steer_mode == "mlp":
        raise ValueError(
            f"voice_manifest.json in {source}: steer_mode='mlp' (Head A) is no longer supported; "
            "use bures/coral/tangent-zca/adain"
        )
    if "anchor" not in files:
        raise ValueError(f"voice_manifest.json in {source} must define 'anchor'")
    if hybrid_mode in ("nudge-only", "dual-hybrid") and "head_b" not in files:
        raise ValueError(
            f"voice_manifest.json in {source} requires 'head_b' for hybrid_mode='{hybrid_mode}'"
        )

    out: list[tuple[str, int, bytes, bool]] = [
        ("voice/voice_manifest.json", KIND_MANIFEST, manifest_bytes, True)
    ]
    for key, meta in files.items():
        fname = str(meta["filename"])
        raw = blobs[fname]
        expected_bytes = int(meta["bytes"])
        expected_sha = str(meta["sha256"]).lower()
        actual_sha = sha256_bytes(raw)
        if len(raw) != expected_bytes or actual_sha != expected_sha:
            raise ValueError(
                f"Integrity mismatch for expressive voice '{key}' ({fname}): "
                f"size {len(raw)} vs {expected_bytes}, sha256 {actual_sha[:12]} vs {expected_sha[:12]}"
            )
        # Safetensors blobs MUST remain uncompressed (codec=0) for zero-copy memmap2 access.
        out.append((f"voice/{fname}", KIND_SAFETENSORS, raw, False))

    fallback_18m = manifest.get("fallback_18m")
    if isinstance(fallback_18m, dict) and fallback_18m.get("filename"):
        fname = str(fallback_18m["filename"])
        raw = blobs[fname]
        expected_bytes = int(fallback_18m["bytes"])
        expected_sha = str(fallback_18m["sha256"]).lower()
        actual_sha = sha256_bytes(raw)
        if len(raw) != expected_bytes or actual_sha != expected_sha:
            raise ValueError(
                f"Integrity mismatch for fallback_18m ({fname}): "
                f"size {len(raw)} vs {expected_bytes}, sha256 {actual_sha[:12]} vs {expected_sha[:12]}"
            )
        # Safetensors blobs MUST remain uncompressed (codec=0) for zero-copy memmap2 access.
        out.append((f"voice/{fname}", KIND_SAFETENSORS, raw, False))

    return out


def verify_expressive_voice_entries(wgs_path: Path, decoded: dict[str, bytes]) -> tuple[bool, bool]:
    if "voice/voice_manifest.json" not in decoded:
        return False, False
    vm = json.loads(decoded["voice/voice_manifest.json"].decode("utf-8"))
    files = vm.get("files", {})
    inf = vm.get("inference", {})
    steer_mode = str(inf.get("steer_mode", "bures")).lower()
    hybrid_mode = str(inf.get("hybrid_mode", "seed-only")).lower()
    if steer_mode == "mlp":
        raise ValueError(
            f"{wgs_path}: voice/voice_manifest.json uses removed steer_mode='mlp' (Head A); "
            "use bures/coral/tangent-zca/adain"
        )
    if "anchor" not in files:
        raise ValueError(f"{wgs_path}: voice/voice_manifest.json missing required 'anchor'")
    if hybrid_mode in ("nudge-only", "dual-hybrid") and "head_b" not in files:
        raise ValueError(
            f"{wgs_path}: voice/voice_manifest.json missing required 'head_b' for hybrid_mode='{hybrid_mode}'"
        )
    for key, meta in files.items():
        vpath = f"voice/{meta['filename']}"
        if vpath not in decoded:
            raise ValueError(f"{wgs_path}: missing expressive voice entry '{vpath}' ({key})")
        raw = decoded[vpath]
        expected_bytes = int(meta["bytes"])
        expected_sha = str(meta["sha256"]).lower()
        actual_sha = sha256_bytes(raw)
        if len(raw) != expected_bytes or actual_sha != expected_sha:
            raise ValueError(
                f"{wgs_path}: expressive voice SHA-256 mismatch on '{vpath}': "
                f"size {len(raw)} vs {expected_bytes}, sha256 {actual_sha[:12]} vs {expected_sha[:12]}"
            )
    has_fallback_18m = False
    fallback_18m = vm.get("fallback_18m")
    if isinstance(fallback_18m, dict) and fallback_18m.get("filename"):
        vpath = f"voice/{fallback_18m['filename']}"
        if vpath not in decoded:
            raise ValueError(f"{wgs_path}: missing fallback_18m entry '{vpath}'")
        raw = decoded[vpath]
        expected_bytes = int(fallback_18m["bytes"])
        expected_sha = str(fallback_18m["sha256"]).lower()
        actual_sha = sha256_bytes(raw)
        if len(raw) != expected_bytes or actual_sha != expected_sha:
            raise ValueError(
                f"{wgs_path}: fallback_18m SHA-256 mismatch on '{vpath}': "
                f"size {len(raw)} vs {expected_bytes}, sha256 {actual_sha[:12]} vs {expected_sha[:12]}"
            )
        has_fallback_18m = True
    return True, has_fallback_18m


def write_wgs_archive(
    output_wgs: Path,
    flags: int,
    assets: list[tuple[str, int, bytes, bool]],
    codec_name: str = "zstd",
) -> tuple[int, int, int]:
    use_zstd = codec_name == "zstd"
    output_wgs.parent.mkdir(parents=True, exist_ok=True)
    toc_entries: list[TocEntry] = []
    raw_total = 0

    with output_wgs.open("wb") as fout:
        fout.write(b"\x00" * ALIGNMENT)
        cursor = ALIGNMENT
        for vpath, kind, raw_data, allow_compress in assets:
            validate_virtual_path(vpath)
            if cursor % ALIGNMENT != 0:
                pad = ALIGNMENT - (cursor % ALIGNMENT)
                fout.write(b"\x00" * pad)
                cursor += pad

            raw_crc = zlib.crc32(raw_data) & 0xFFFF_FFFF
            raw_len = len(raw_data)
            raw_total += raw_len

            if use_zstd and allow_compress:
                compressed = compress_zstd(raw_data)
                if len(compressed) < raw_len:
                    stored = compressed
                    codec = CODEC_ZSTD
                else:
                    stored = raw_data
                    codec = CODEC_RAW
            else:
                stored = raw_data
                codec = CODEC_RAW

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
        toc_length = len(toc_buf)

        fout.seek(0)
        header = struct.pack("<8sIIQQ", MAGIC, flags, len(toc_entries), toc_offset, toc_length)
        assert len(header) == HEADER_SIZE
        fout.write(header)

    return len(toc_entries), raw_total, output_wgs.stat().st_size


def read_wgs_entries(wgs_path: Path) -> tuple[int, list[tuple[str, int, bytes, bool]]]:
    """Decode all entries from an existing .wgs archive for safe repacking."""
    data = wgs_path.read_bytes()
    magic, flags, entry_count, toc_offset, toc_length = struct.unpack("<8sIIQQ", data[:HEADER_SIZE])
    if magic != MAGIC:
        raise ValueError(f"{wgs_path}: invalid magic {magic!r}")
    pos = toc_offset
    assets: list[tuple[str, int, bytes, bool]] = []
    for _ in range(entry_count):
        (path_len,) = struct.unpack("<H", data[pos : pos + 2])
        pos += 2
        vpath = data[pos : pos + path_len].decode("utf-8")
        pos += path_len
        codec, kind, _reserved, _crc32, data_offset, stored_size, _uncomp = struct.unpack(
            "<BBHIQQQ", data[pos : pos + 32]
        )
        pos += 32
        blob = data[data_offset : data_offset + stored_size]
        raw = blob if codec == CODEC_RAW else decompress_zstd(blob)
        allow_compress = kind != KIND_SAFETENSORS
        assets.append((vpath, kind, raw, allow_compress))
    return flags, assets


def inject_voice_pack_into_wgs(
    input_wgs: Path,
    output_wgs: Path,
    voice_pack: Path,
    codec_name: str = "zstd",
) -> dict:
    """Repack an existing .wgs archive, adding/replacing its optional voice/* bundle."""
    verify_wgs(input_wgs)
    old_flags, old_assets = read_wgs_entries(input_wgs)
    voice_assets = load_verified_voice_pack(voice_pack)

    manifest_raw: bytes | None = None
    kept_assets: list[tuple[str, int, bytes, bool]] = []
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

    new_assets: list[tuple[str, int, bytes, bool]] = [
        ("manifest.json", KIND_MANIFEST, new_manifest_bytes, True),
        *kept_assets,
        *voice_assets,
    ]
    new_flags = old_flags | FLAG_HAS_EXPRESSIVE_VOICE

    tmp_out = output_wgs.with_suffix(output_wgs.suffix + ".tmp")
    entry_count, raw_total, file_size = write_wgs_archive(tmp_out, new_flags, new_assets, codec_name)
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
    direct = skin_dir / "voice.safetensors"
    if direct.is_file():
        return direct
    voice_dir = skin_dir / "voice"
    if voice_dir.is_dir():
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
            raise ValueError(f"Ambiguous .safetensors voice files in {voice_dir}: {[p.name for p in matches]}")
    return None


def pack_wgs(
    skin_dir: Path,
    output_wgs: Path,
    codec_name: str = "zstd",
    frames_dir: Path | None = None,
    voice_pack: Path | None = None,
) -> dict:
    """Validate `skin_dir`, pack into `output_wgs`, and return summary metrics."""
    if not skin_dir.is_dir():
        raise NotADirectoryError(f"Skin directory not found: {skin_dir}")

    manifest_src_path = resolve_manifest_path(skin_dir)
    raw_manifest = json.loads(manifest_src_path.read_text(encoding="utf-8"))
    skin_id = str(raw_manifest.get("id") or skin_dir.name).strip()
    if not skin_id or any(ch in skin_id for ch in ("/", "\\", "..")):
        raise ValueError(f"Invalid skin id: '{skin_id}'")

    fps = int(raw_manifest.get("fps", 8))
    if not (1 <= fps <= 60):
        raise ValueError(f"Skin fps {fps} must be in 1..=60")

    states_in = raw_manifest.get("states")
    if not isinstance(states_in, dict):
        raise ValueError(f"{manifest_src_path} missing 'states' object")
    for req in REQUIRED_STATES:
        if req not in states_in:
            raise ValueError(f"Skin '{skin_id}' missing required state '{req}' in {manifest_src_path}")

    frames_root = resolve_frames_root(skin_dir, frames_dir)

    frame_blobs: list[tuple[str, bytes]] = []
    expected_dims: tuple[int, int] | None = None
    dim_mismatches: list[str] = []
    normalized_states: dict[str, dict] = {}

    for state_name in REQUIRED_STATES:
        state_cfg = states_in[state_name]
        state_dir = frames_root / state_name
        if not state_dir.is_dir():
            raise FileNotFoundError(f"Missing frame directory for state '{state_name}': {state_dir}")
        png_files = sorted(
            (p for p in state_dir.glob("*.png") if not p.stem.endswith("_debug_grid")),
            key=natural_frame_key,
        )
        if not (1 <= len(png_files) <= 32):
            raise ValueError(
                f"State '{state_name}' in {state_dir} has {len(png_files)} PNG frames (must be 1..=32)"
            )

        for idx, png_path in enumerate(png_files):
            png_bytes = png_path.read_bytes()
            w, h, _ = parse_png_ihdr(png_bytes, str(png_path))
            if expected_dims is None:
                expected_dims = (w, h)
            elif (w, h) != expected_dims:
                dim_mismatches.append(
                    f"  {png_path}: {w}x{h} (expected {expected_dims[0]}x{expected_dims[1]})"
                )
            vpath = f"frames/{state_name}/{idx:03d}.png"
            frame_blobs.append((vpath, png_bytes))

        state_out = {
            "frames": len(png_files),
            "loop": bool(state_cfg.get("loop", True)),
            "pattern": f"frames/{state_name}/{{index:03}}.png",
        }
        if state_cfg.get("next") is not None:
            state_out["next"] = str(state_cfg["next"])
        normalized_states[state_name] = state_out

    if dim_mismatches:
        raise ValueError(
            "Frame dimension mismatch across states (refusing to pack):\n" + "\n".join(dim_mismatches)
        )
    assert expected_dims is not None
    frame_w, frame_h = expected_dims

    # Preserve optional extra states if present in manifest & directory.
    for extra_state, extra_cfg in states_in.items():
        if extra_state in normalized_states:
            continue
        extra_dir = frames_root / extra_state
        if not extra_dir.is_dir():
            raise FileNotFoundError(f"Manifest declares state '{extra_state}' but directory is missing: {extra_dir}")
        png_files = sorted(extra_dir.glob("*.png"), key=natural_frame_key)
        if not (1 <= len(png_files) <= 32):
            raise ValueError(f"State '{extra_state}' has {len(png_files)} frames (must be 1..=32)")
        for idx, png_path in enumerate(png_files):
            png_bytes = png_path.read_bytes()
            w, h, _ = parse_png_ihdr(png_bytes, str(png_path))
            if (w, h) != expected_dims:
                raise ValueError(f"{png_path}: {w}x{h} != expected {frame_w}x{frame_h}")
            frame_blobs.append((f"frames/{extra_state}/{idx:03d}.png", png_bytes))
        state_out = {
            "frames": len(png_files),
            "loop": bool(extra_cfg.get("loop", True)),
            "pattern": f"frames/{extra_state}/{{index:03}}.png",
        }
        if extra_cfg.get("next") is not None:
            state_out["next"] = str(extra_cfg["next"])
        normalized_states[extra_state] = state_out

    flags = 0
    theme_path = skin_dir / "theme.css"
    theme_bytes: bytes | None = None
    if theme_path.is_file():
        theme_text = theme_path.read_text(encoding="utf-8")
        validate_theme_css(theme_text)
        theme_bytes = theme_text.encode("utf-8")
        flags |= FLAG_HAS_THEME_CSS

    voice_path = resolve_voice_file(skin_dir, skin_id)
    voice_bytes: bytes | None = None
    if voice_path is not None:
        voice_bytes = voice_path.read_bytes()
        flags |= FLAG_HAS_VOICE

    expressive_assets: list[tuple[str, int, bytes, bool]] = []
    if voice_pack is not None:
        expressive_assets = load_verified_voice_pack(voice_pack)
        flags |= FLAG_HAS_EXPRESSIVE_VOICE
    elif (skin_dir / "voice" / "voice_manifest.json").is_file():
        expressive_assets = load_verified_voice_pack(skin_dir / "voice")
        flags |= FLAG_HAS_EXPRESSIVE_VOICE

    manifest_v2 = {
        "schema_version": 2,
        "id": skin_id,
        "name": str(raw_manifest.get("name") or skin_id),
        "author": str(raw_manifest.get("author") or "Word Gremlin Core"),
        "frame_width": frame_w,
        "frame_height": frame_h,
        "fps": fps,
        "voice_bundled": voice_bytes is not None,
        "expressive_voice_bundled": bool(expressive_assets),
        "theme_path": "theme.css" if theme_bytes is not None else None,
        "states": normalized_states,
        "anchors": raw_manifest["anchors"],
        "persona": raw_manifest["persona"],
    }
    manifest_bytes = (json.dumps(manifest_v2, indent=2) + "\n").encode("utf-8")

    # Assemble asset list: (vpath, kind, raw_bytes, allow_compress)
    assets: list[tuple[str, int, bytes, bool]] = [
        ("manifest.json", KIND_MANIFEST, manifest_bytes, True),
    ]
    if theme_bytes is not None:
        assets.append(("theme.css", KIND_CSS, theme_bytes, True))
    if voice_bytes is not None:
        # voice.safetensors MUST remain uncompressed (codec=0) for zero-copy memmap2 loading.
        assets.append(("voice.safetensors", KIND_SAFETENSORS, voice_bytes, False))
    assets.extend(expressive_assets)
    for vpath, png_bytes in frame_blobs:
        assets.append((vpath, KIND_FRAME, png_bytes, True))

    entry_count, raw_total, file_size = write_wgs_archive(output_wgs, flags, assets, codec_name)
    return {
        "skin_id": skin_id,
        "output": str(output_wgs),
        "frame_size": f"{frame_w}x{frame_h}",
        "entries": entry_count,
        "raw_bytes": raw_total,
        "wgs_bytes": file_size,
    }


def verify_wgs(wgs_path: Path) -> dict:
    """Strictly verify a .wgs archive's header, TOC, alignment, CRC-32, and manifest."""
    if not wgs_path.is_file():
        raise FileNotFoundError(f"WGS archive not found: {wgs_path}")
    data = wgs_path.read_bytes()
    if len(data) < ALIGNMENT:
        raise ValueError(f"{wgs_path}: file too small ({len(data)} bytes < {ALIGNMENT})")

    magic, flags, entry_count, toc_offset, toc_length = struct.unpack("<8sIIQQ", data[:HEADER_SIZE])
    if magic != MAGIC:
        raise ValueError(f"{wgs_path}: invalid magic {magic!r}")
    if flags & ~ALLOWED_FLAGS_MASK != 0:
        raise ValueError(f"{wgs_path}: reserved flag bits set: 0x{flags:08x}")
    if entry_count < 1:
        raise ValueError(f"{wgs_path}: entry_count must be >= 1")
    if toc_offset < ALIGNMENT or toc_offset + toc_length != len(data):
        raise ValueError(
            f"{wgs_path}: invalid TOC bounds (toc_offset={toc_offset}, toc_length={toc_length}, file_size={len(data)})"
        )

    pos = toc_offset
    toc_end = toc_offset + toc_length
    entries: dict[str, TocEntry] = {}

    for i in range(entry_count):
        if pos + 2 > toc_end:
            raise ValueError(f"{wgs_path}: truncated TOC at entry {i}")
        (path_len,) = struct.unpack("<H", data[pos : pos + 2])
        pos += 2
        if not (1 <= path_len <= 256) or pos + path_len + 32 > toc_end:
            raise ValueError(f"{wgs_path}: invalid TOC entry {i} path_len={path_len}")
        vpath = data[pos : pos + path_len].decode("utf-8")
        pos += path_len
        validate_virtual_path(vpath)
        if vpath in entries:
            raise ValueError(f"{wgs_path}: duplicate TOC path '{vpath}'")

        codec, kind, reserved, crc32, data_offset, stored_size, uncomp_size = struct.unpack(
            "<BBHIQQQ", data[pos : pos + 32]
        )
        pos += 32

        if reserved != 0:
            raise ValueError(f"{wgs_path}: non-zero reserved field on '{vpath}'")
        if data_offset % ALIGNMENT != 0:
            raise ValueError(f"{wgs_path}: unaligned data_offset {data_offset} on '{vpath}'")
        if data_offset + stored_size > toc_offset:
            raise ValueError(f"{wgs_path}: out-of-bounds blob on '{vpath}'")
        if kind == KIND_SAFETENSORS and codec != CODEC_RAW:
            raise ValueError(f"{wgs_path}: safetensors '{vpath}' must use codec=0")

        entries[vpath] = TocEntry(vpath, codec, kind, crc32, data_offset, stored_size, uncomp_size)

    if pos != toc_end:
        raise ValueError(f"{wgs_path}: {toc_end - pos} trailing unread bytes in TOC")

    decoded: dict[str, bytes] = {}
    for vpath, entry in entries.items():
        blob = data[entry.data_offset : entry.data_offset + entry.stored_size]
        if entry.codec == CODEC_RAW:
            raw = blob
        elif entry.codec == CODEC_ZSTD:
            raw = decompress_zstd(blob)
        else:
            raise ValueError(f"{wgs_path}: unsupported codec {entry.codec} on '{vpath}'")
        if len(raw) != entry.uncompressed_size:
            raise ValueError(
                f"{wgs_path}: size mismatch on '{vpath}' (got {len(raw)}, expected {entry.uncompressed_size})"
            )
        actual_crc = zlib.crc32(raw) & 0xFFFF_FFFF
        if actual_crc != entry.crc32:
            raise ValueError(
                f"{wgs_path}: CRC-32 mismatch on '{vpath}' (got 0x{actual_crc:08x}, expected 0x{entry.crc32:08x})"
            )
        decoded[vpath] = raw

    if "manifest.json" not in decoded:
        raise ValueError(f"{wgs_path}: missing manifest.json")
    manifest = json.loads(decoded["manifest.json"].decode("utf-8"))
    if manifest.get("schema_version") != 2:
        raise ValueError(f"{wgs_path}: expected schema_version=2, got {manifest.get('schema_version')}")

    fw = int(manifest["frame_width"])
    fh = int(manifest["frame_height"])
    states = manifest["states"]
    for req in REQUIRED_STATES:
        if req not in states:
            raise ValueError(f"{wgs_path}: manifest missing required state '{req}'")

    for state_name, cfg in states.items():
        count = int(cfg["frames"])
        pattern = str(cfg["pattern"])
        for idx in range(count):
            fpath = pattern.replace("{index:03}", f"{idx:03d}")
            if fpath not in decoded:
                raise ValueError(f"{wgs_path}: missing frame '{fpath}' for state '{state_name}'")
            w, h, _ = parse_png_ihdr(decoded[fpath], f"{wgs_path}:{fpath}")
            if (w, h) != (fw, fh):
                raise ValueError(f"{wgs_path}: frame '{fpath}' is {w}x{h}, expected {fw}x{fh}")

    if "theme.css" in decoded:
        validate_theme_css(decoded["theme.css"].decode("utf-8"))

    has_expressive, has_fallback_18m = verify_expressive_voice_entries(wgs_path, decoded)

    return {
        "skin_id": manifest["id"],
        "file_bytes": len(data),
        "entries": len(entries),
        "frame_size": f"{fw}x{fh}",
        "voice_bundled": bool(manifest.get("voice_bundled")),
        "expressive_voice_bundled": has_expressive,
        "fallback_18m_bundled": has_fallback_18m,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Pack or verify Word Gremlin .wgs v1 skin archives.")
    parser.add_argument("input", type=Path, help="Staged skin directory (pack) or .wgs file (--verify / --voice-pack repack).")
    parser.add_argument("output", type=Path, nargs="?", default=None, help="Output .wgs file path when packing.")
    parser.add_argument("--codec", choices=("raw", "zstd"), default="zstd", help="Compression codec for frames/JSON/CSS (default: zstd).")
    parser.add_argument("--frames-dir", type=Path, default=None, help="Optional override directory containing <state>/*.png frames.")
    parser.add_argument("--voice-pack", type=Path, default=None, help="Optional expressive voice pack (.zip or voice/ dir) to bundle with SHA-256 verification.")
    parser.add_argument("--verify", action="store_true", help="Verify an existing .wgs file instead of packing.")
    args = parser.parse_args(argv)

    try:
        if args.verify:
            info = verify_wgs(args.input)
            mb = info["file_bytes"] / (1024 * 1024)
            print(
                f"PASS [verify {args.input.name}]: id={info['skin_id']}, "
                f"{info['entries']} entries, frame={info['frame_size']}, "
                f"voice={info['voice_bundled']}, expressive={info['expressive_voice_bundled']}, "
                f"lite18m={info['fallback_18m_bundled']}, size={mb:.2f} MB"
            )
            return 0

        if args.output is None:
            raise ValueError("Output .wgs path is required when packing.")
        if args.input.is_file() and args.input.suffix.lower() == ".wgs":
            if args.voice_pack is None:
                raise ValueError("Repacking an existing .wgs file requires --voice-pack <zip_or_dir>.")
            info = inject_voice_pack_into_wgs(
                input_wgs=args.input,
                output_wgs=args.output,
                voice_pack=args.voice_pack,
                codec_name=args.codec,
            )
        else:
            info = pack_wgs(
                skin_dir=args.input,
                output_wgs=args.output,
                codec_name=args.codec,
                frames_dir=args.frames_dir,
                voice_pack=args.voice_pack,
            )
        raw_mb = info["raw_bytes"] / (1024 * 1024)
        wgs_mb = info["wgs_bytes"] / (1024 * 1024)
        print(
            f"PASS [pack {info['skin_id']}]: {info['entries']} entries, "
            f"frame={info['frame_size']}, raw={raw_mb:.2f} MB -> wgs={wgs_mb:.2f} MB ({info['output']})"
        )
        return 0
    except Exception as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
