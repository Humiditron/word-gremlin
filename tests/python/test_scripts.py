"""Unit tests for Word Gremlin Python release, CI asset, and skin-packing scripts."""

__all__: list[str] = []

import importlib.util
import json
import struct
import zipfile
from pathlib import Path
from typing import Any

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]


def _load_script(rel_path: str, module_name: str) -> Any:
    """Dynamically load a standalone script from ``scripts/`` for unit testing."""
    script_path = REPO_ROOT / rel_path
    spec = importlib.util.spec_from_file_location(module_name, script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Unable to load script module from {script_path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


package_release = _load_script(
    "scripts/app_scripts/package_release.py", "wg_package_release"
)
pack_ci_assets = _load_script(
    "scripts/app_scripts/pack_ci_assets.py", "wg_pack_ci_assets"
)
pack_wgs = _load_script("scripts/skin_tools/scripts/pack_wgs.py", "wg_pack_wgs")


def test_zstd_roundtrip_and_dict_compression(tmp_path: Path) -> None:
    """Verify stdlib compression.zstd round-trip for in-memory and file streams."""
    payload = b"word-gremlin-zstd-payload-" * 128
    compressed = pack_wgs.compress_zstd(payload)
    assert compressed.startswith(pack_ci_assets.ZSTD_MAGIC)
    assert pack_wgs.decompress_zstd(compressed) == payload

    src_db = tmp_path / "dict.db"
    dst_zst = tmp_path / "dict.db.zst"
    src_db.write_bytes(payload)
    package_release.compress_dict_db_zst(src_db, dst_zst)
    assert dst_zst.is_file()
    assert pack_wgs.decompress_zstd(dst_zst.read_bytes()) == payload


def test_sanitize_release_config_strips_secrets_and_normalizes_paths(
    tmp_path: Path,
) -> None:
    """Verify release config sanitization clears remote API keys and radio state."""
    src_cfg = tmp_path / "config.json"
    dst_cfg = tmp_path / "release_config.json"
    raw_cfg = {
        "llm": {
            "active_backend": "vulkan",
            "local_model_path": "C:/models/test.gguf",
            "gemini": {"api_key": "secret-gemini"},
            "openrouter": {"api_key": "secret-or"},
            "agnes": {"api_key": "secret-agnes"},
            "backends": {
                "vulkan": {"server_exe": str(tmp_path / "llama-server.exe")},
            },
        },
        "radio": {"enabled": True},
    }
    src_cfg.write_text(json.dumps(raw_cfg), encoding="utf-8")

    sanitized = package_release.sanitize_release_config(src_cfg, dst_cfg)

    assert sanitized["llm"]["gemini"]["api_key"] == ""
    assert sanitized["llm"]["openrouter"]["api_key"] == ""
    assert sanitized["llm"]["agnes"]["api_key"] == ""
    assert sanitized["llm"]["models_dir"] == ".word-gremlin/models"
    assert sanitized["radio"]["enabled"] is False
    assert (
        sanitized["llm"]["backends"]["vulkan"]["server_exe"]
        == ".word-gremlin/backends/vulkan/llama-server.exe"
    )
    assert json.loads(dst_cfg.read_text(encoding="utf-8")) == sanitized


def test_pack_wgs_png_ihdr_and_theme_css_validation() -> None:
    """Verify PNG IHDR geometry validation and forbidden CSS token rejection."""
    ihdr_data = struct.pack(">IIBBBBB", 128, 128, 8, 6, 0, 0, 0)
    png_header = (
        b"\x89PNG\r\n\x1a\n"
        + struct.pack(">I", 13)
        + b"IHDR"
        + ihdr_data
        + b"\x00\x00\x00\x00"
    )
    assert pack_wgs.parse_png_ihdr(png_header, "idle/f1.png") == (128, 128, 6)

    with pytest.raises(ValueError, match="invalid PNG signature"):
        pack_wgs.parse_png_ihdr(b"not-a-png", "bad.png")

    pack_wgs.validate_theme_css(":root { --bg: #111; }")
    with pytest.raises(ValueError, match="forbidden external/script reference"):
        pack_wgs.validate_theme_css("body { background: url(https://evil.example); }")


def test_stage_ci_assets_creates_archives_and_checksums(tmp_path: Path) -> None:
    """Verify stage_ci_assets builds pocket_tts.zip, skins.zip, and SHA256SUMS.txt."""
    assets_dir = tmp_path / "assets"
    tts_dir = assets_dir / "pocket_tts"
    skins_dir = assets_dir / "skins"
    out_dir = tmp_path / "out"

    assets_dir.mkdir()
    skins_dir.mkdir()
    (assets_dir / "dict.db.zst").write_bytes(pack_wgs.compress_zstd(b"sqlite-data"))
    (assets_dir / "lexicon.fst").write_bytes(b"fst-bytes")
    (skins_dir / "gremlin.wgs").write_bytes(b"WGSKIN\x00\x01payload")

    for rel in pack_ci_assets.REQUIRED_TTS_FILES:
        file_path = tts_dir / rel
        file_path.parent.mkdir(parents=True, exist_ok=True)
        file_path.write_bytes(b"tensor-data")

    expected_ggufs: list[str] = []
    for ckpt in pack_ci_assets.GGUF_CHECKPOINTS:
        ckpt_dir = tts_dir / ckpt
        ckpt_dir.mkdir(parents=True, exist_ok=True)
        (ckpt_dir / "model.safetensors").write_bytes(b"raw-st")
        for quant_arg, filename in pack_ci_assets.GGUF_QUANT_TARGETS:
            (ckpt_dir / filename).write_bytes(b"GGUF\x03\x00\x00\x00")
            quant_label = quant_arg.split("_", 1)[0]
            expected_ggufs.append(f"pocket_tts-{ckpt.name}-{quant_label}.gguf")

    rows = pack_ci_assets.stage_ci_assets(assets_dir, out_dir, quantize=False)
    names = [name for name, _digest, _size in rows]
    assert names == [
        "dict.db.zst",
        "lexicon.fst",
        "pocket_tts.zip",
        "skins.zip",
        *expected_ggufs,
    ]

    sums_lines = (out_dir / "SHA256SUMS.txt").read_text(encoding="utf-8").splitlines()
    assert len(sums_lines) == 4 + len(expected_ggufs)
    with zipfile.ZipFile(out_dir / "pocket_tts.zip") as zf:
        tts_names = zf.namelist()
        assert not any(n.endswith((".gguf", "model.safetensors")) for n in tts_names)
    with zipfile.ZipFile(out_dir / "skins.zip") as zf:
        assert zf.namelist() == ["gremlin.wgs"]
