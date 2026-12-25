"""Unit tests for Word Gremlin Python release, CI asset, and skin-packing scripts."""

__all__: list[str] = []

import importlib.util
import json
import struct
import sys
import zipfile
from pathlib import Path
from typing import Any

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]


def _load_script(rel_path: str, module_name: str) -> Any:
    """Dynamically load a standalone script from ``scripts/`` for unit testing."""
    script_path = REPO_ROOT / rel_path
    parent_str = str(script_path.parent)
    if parent_str not in sys.path:
        sys.path.insert(0, parent_str)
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
    """Verify stage_ci_assets builds pocket_tts.zip, skins.zip, and assets.sha256."""
    assets_dir = tmp_path / "assets"
    tts_dir = assets_dir / "pocket_tts"
    skins_dir = assets_dir / "skins"
    out_dir = tmp_path / "out"

    assets_dir.mkdir()
    skins_dir.mkdir()
    (assets_dir / "dict.db.zst").write_bytes(pack_wgs.compress_zstd(b"sqlite-data"))
    (assets_dir / "lexicon.fst").write_bytes(b"fst-bytes")
    (assets_dir / "phonetic.fst").write_bytes(b"phon-fst-bytes")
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
        pack_ci_assets.LEXICAL_CHUNK_ZIP,
        pack_ci_assets.POCKET_TTS_BUNDLE_ZIP,
        "skins.zip",
    ]

    sums_lines = (out_dir / "assets.sha256").read_text(encoding="utf-8").splitlines()
    assert len(sums_lines) == 3

    with zipfile.ZipFile(out_dir / pack_ci_assets.LEXICAL_CHUNK_ZIP) as zf:
        assert zf.namelist() == ["dict.db.zst", "lexicon.fst", "phonetic.fst"]
        assert all(info.compress_type == zipfile.ZIP_STORED for info in zf.infolist())

    with zipfile.ZipFile(out_dir / pack_ci_assets.POCKET_TTS_BUNDLE_ZIP) as zf:
        assert zf.namelist() == ["pocket_tts.zip", *expected_ggufs]
        assert all(info.compress_type == zipfile.ZIP_STORED for info in zf.infolist())
        import io

        with zipfile.ZipFile(io.BytesIO(zf.read("pocket_tts.zip"))) as inner:
            tts_names = inner.namelist()
            assert not any(
                n.endswith((".gguf", "model.safetensors")) for n in tts_names
            )

    with zipfile.ZipFile(out_dir / "skins.zip") as zf:
        assert zf.namelist() == ["gremlin.wgs"]


def test_stage_ci_assets_includes_decision_models_and_onnx_dll(tmp_path: Path) -> None:
    """Verify stage_ci_assets bundles decision-<id>.zip inside zero-compression decision_models.zip."""
    assets_dir = tmp_path / "assets"
    tts_dir = assets_dir / "pocket_tts"
    skins_dir = assets_dir / "skins"
    decision_dir = assets_dir / "decision_models"
    out_dir = tmp_path / "out"

    assets_dir.mkdir()
    skins_dir.mkdir()
    (assets_dir / "dict.db.zst").write_bytes(pack_wgs.compress_zstd(b"sqlite-data"))
    (assets_dir / "lexicon.fst").write_bytes(b"fst-bytes")
    (assets_dir / "phonetic.fst").write_bytes(b"phon-fst-bytes")
    (skins_dir / "gremlin.wgs").write_bytes(b"WGSKIN\x00\x01payload")

    for rel in pack_ci_assets.REQUIRED_TTS_FILES:
        file_path = tts_dir / rel
        file_path.parent.mkdir(parents=True, exist_ok=True)
        file_path.write_bytes(b"tensor-data")

    for ckpt in pack_ci_assets.GGUF_CHECKPOINTS:
        ckpt_dir = tts_dir / ckpt
        ckpt_dir.mkdir(parents=True, exist_ok=True)
        for _quant_arg, filename in pack_ci_assets.GGUF_QUANT_TARGETS:
            (ckpt_dir / filename).write_bytes(b"GGUF\x03\x00\x00\x00")

    sd_dir = decision_dir / "safedecide-140m"
    sd_dir.mkdir(parents=True)
    (decision_dir / "onnxruntime.dll").write_bytes(b"MZ" + b"\x00" * 128)
    (sd_dir / "model.onnx").write_bytes(b"\x08\x03" * 64)
    (sd_dir / "tokenizer.json").write_text('{"version":"1.0"}', encoding="utf-8")
    (sd_dir / "ignored.tmp").write_bytes(b"skip-me")

    rows = pack_ci_assets.stage_ci_assets(assets_dir, out_dir, quantize=False)
    names = [name for name, _digest, _size in rows]
    assert "onnxruntime.dll" not in names
    assert "onnxruntime-win-x64.dll" not in names
    assert pack_ci_assets.DECISION_MODELS_CHUNK_ZIP in names

    with zipfile.ZipFile(out_dir / pack_ci_assets.DECISION_MODELS_CHUNK_ZIP) as outer:
        assert outer.namelist() == ["decision-safedecide-140m.zip"]
        assert all(
            info.compress_type == zipfile.ZIP_STORED for info in outer.infolist()
        )
        import io

        with zipfile.ZipFile(
            io.BytesIO(outer.read("decision-safedecide-140m.zip"))
        ) as inner:
            assert sorted(inner.namelist()) == ["model.onnx", "tokenizer.json"]


def test_fetch_decision_assets_syncs_models(tmp_path: Path) -> None:
    """Verify local decision model clone layouts sync cleanly into assets/decision_models/."""
    fetch_mod = _load_script(
        "scripts/app_scripts/fetch_decision_assets.py", "wg_fetch_decision_assets"
    )
    decision_dir = tmp_path / "assets" / "decision_models"

    repos_root = tmp_path / "github_clones"
    sd_onnx = repos_root / "safedecide-140m" / "onnx"
    sd_onnx.mkdir(parents=True)
    (sd_onnx / "model_quantized.onnx").write_bytes(b"\x08" * 128)
    (repos_root / "safedecide-140m" / "tokenizer.json").write_text(
        "{}", encoding="utf-8"
    )

    dec_int8 = repos_root / "decima-small" / "onnx" / "int8"
    (dec_int8 / "tokenizer").mkdir(parents=True)
    (dec_int8 / "encoder.onnx").write_bytes(b"\x08" * 128)
    (dec_int8 / "scorer.onnx").write_bytes(b"\x08" * 128)
    (dec_int8 / "tokenizer" / "tokenizer.json").write_text("{}", encoding="utf-8")

    bekko_17 = repos_root / "bekko-system-one-v0-17m" / "onnx_browser"
    bekko_17.mkdir(parents=True)
    (bekko_17 / "model.onnx").write_bytes(b"\x08" * 128)
    (repos_root / "bekko-system-one-v0-17m" / "tokenizer.json").write_text(
        "{}", encoding="utf-8"
    )

    synced = fetch_mod.sync_decision_models(repos_root, decision_dir)
    assert synced == ["safedecide-140m", "decima-small", "bekko-17m"]
    assert sorted(p.name for p in (decision_dir / "safedecide-140m").iterdir()) == [
        "model.onnx",
        "tokenizer.json",
    ]
    assert sorted(p.name for p in (decision_dir / "decima-small").iterdir()) == [
        "encoder.onnx",
        "scorer.onnx",
        "tokenizer.json",
    ]
    assert sorted(p.name for p in (decision_dir / "bekko-17m").iterdir()) == [
        "model.onnx",
        "tokenizer.json",
    ]


def test_normalize_sprites_paired_affine_bimodal_invariance() -> None:
    """Verify paired affine normalizer removes contrast/tint drift without strobe."""
    import numpy as np

    norm_mod = _load_script(
        "scripts/skin_tools/scripts/normalize_sprites.py", "wg_normalize_sprites"
    )
    h, w = 96, 96
    ref_lab = np.zeros((h, w, 3), dtype=np.float64)
    # Bimodal sprite: left half dark suit (L=12), right half white armor (L=88)
    ref_lab[:, :48, 0] = 12.0
    ref_lab[:, 48:, 0] = 88.0
    ref_lab[:, :, 1] = 2.0
    ref_lab[:, :, 2] = -6.0
    ref_alpha = np.full((h, w), 255, dtype=np.uint8)

    # Frame with lower contrast (gain=0.92, offset=+4) and cooler tint (da=-2, db=+1.5)
    # plus a bright glow patch in the top-left corner that should be ignored by delta-E
    cur_lab = ref_lab.copy()
    cur_lab[:, :, 0] = 0.92 * cur_lab[:, :, 0] + 4.0
    cur_lab[:, :, 1] -= 2.0
    cur_lab[:, :, 2] += 1.5
    cur_lab[:24, :24, :] = [95.0, -25.0, -30.0]

    cfg = norm_mod.NormalizeConfig(
        grid_rows=8,
        grid_cols=8,
        blur_sigma=0.0,
        strength_l=1.0,
        strength_ab=1.0,
        strength_sat=0.0,
    )
    cells = norm_mod.build_grid(h, w, grid_rows=8, grid_cols=8)
    ref_cells = norm_mod.get_cell_medians(
        ref_lab, ref_alpha, cells, alpha_threshold=128, min_cell_opacity=0.7
    )
    ref_ctx = norm_mod._ReferenceContext(
        ref_lab_meas=ref_lab,
        ref_alpha=ref_alpha,
        ref_cell_medians=ref_cells,
        grid_cells=cells,
    )
    out_lab, _, _ = norm_mod.normalize_frame_against_ref(
        cur_lab, ref_alpha, ref_ctx, cfg=cfg, label="bimodal_test"
    )

    # Stationary white armor (L=88) and dark suit (L=12) must both lock back to ref
    assert abs(float(np.median(out_lab[24:, 48:, 0])) - 88.0) < 0.25
    assert abs(float(np.median(out_lab[24:, :48, 0])) - 12.0) < 0.25
    assert abs(float(np.median(out_lab[24:, :, 1])) - 2.0) < 0.25
    assert abs(float(np.median(out_lab[24:, :, 2])) - (-6.0)) < 0.25


def test_app_common_helpers_and_bump_print_next(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """Verify shared app helper utilities and bump_version --print-next mode."""
    app_common = _load_script("scripts/app_scripts/_app_common.py", "wg_app_common")
    bump_mod = _load_script("scripts/app_scripts/bump_version.py", "wg_bump_version")

    target = tmp_path / "nested" / "sample.txt"
    app_common.atomic_write_text(target, "hello\nworld\n")
    assert target.read_bytes() == b"hello\nworld\n"
    assert len(app_common.sha256_file(target)) == 64

    out = app_common.run_captured([sys.executable, "-c", "print('ok')"], tmp_path)
    assert out.strip() == "ok"
    with pytest.raises(RuntimeError, match="Command failed"):
        app_common.run_captured([sys.executable, "-c", "raise SystemExit(2)"], tmp_path)

    rc = bump_mod.main(["patch", "--print-next"])
    assert rc == 0
    printed = capsys.readouterr().out.strip()
    current = json.loads((REPO_ROOT / "package.json").read_text(encoding="utf-8"))[
        "version"
    ]
    assert printed == bump_mod.compute_next_version(current, "patch")


def test_skin_common_helpers_env_keys_and_gif_quantization(tmp_path: Path) -> None:
    """Verify shared skin helpers: atomic I/O, natural sort, .env keys, and GIF frames."""
    from PIL import Image

    skin_common = _load_script(
        "scripts/skin_tools/scripts/_skin_common.py", "wg_skin_common"
    )

    blob = tmp_path / "nested" / "frame.bin"
    skin_common.atomic_write_bytes(blob, b"\x01\x02\x03")
    assert blob.read_bytes() == b"\x01\x02\x03"

    names = [
        Path("frame_10.png"),
        Path("frame_2.png"),
        Path("frame_1.png"),
        Path("z.png"),
    ]
    assert [p.name for p in sorted(names, key=skin_common.natural_frame_key)] == [
        "frame_1.png",
        "frame_2.png",
        "frame_10.png",
        "z.png",
    ]

    with pytest.raises(FileNotFoundError, match=r"work/\.env"):
        skin_common.load_gemini_api_key(tmp_path)

    (tmp_path / ".env").write_text(
        "# comment\nexport GEMINI_API_KEY=\"gem-secret\"\nAGNES_API_KEY='agnes-secret'\n",
        encoding="utf-8",
    )
    assert skin_common.load_gemini_api_key(tmp_path) == "gem-secret"
    assert skin_common.load_agnes_api_key(tmp_path) == "agnes-secret"
    with pytest.raises(ValueError, match="MISSING_KEY"):
        skin_common.load_env_key(tmp_path, "MISSING_KEY")

    rgba = Image.new("RGBA", (8, 8), (200, 50, 10, 255))
    rgba.putpixel((0, 0), (0, 0, 0, 0))
    pal0 = skin_common.rgba_to_gif_frame(rgba, alpha_threshold=128, transparent_index=0)
    assert pal0.mode == "P"
    assert pal0.info["transparency"] == 0
    assert pal0.getpixel((0, 0)) == 0

    pal255 = skin_common.rgba_to_gif_frame(
        rgba, alpha_threshold=64, transparent_index=255
    )
    assert pal255.mode == "P"
    assert pal255.info["transparency"] == 255
    assert pal255.getpixel((0, 0)) == 255

    with pytest.raises(ValueError, match="transparent_index"):
        skin_common.rgba_to_gif_frame(rgba, transparent_index=42)


def test_pack_wgs_rejects_malformed_manifest_via_pydantic(tmp_path: Path) -> None:
    """Verify pack_wgs rejects invalid manifest fps or missing required fields."""
    bad_skin = tmp_path / "bad_skin"
    bad_skin.mkdir()
    (bad_skin / "manifest.json").write_text(
        json.dumps(
            {"id": "bad", "fps": 999, "states": {}, "anchors": {}, "persona": {}}
        ),
        encoding="utf-8",
    )
    with pytest.raises(ValueError, match="Invalid skin manifest"):
        pack_wgs.pack_wgs(bad_skin, tmp_path / "out.wgs")
