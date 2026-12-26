######################################################
#||                                                ||#
#||  File:       test_agnes_frame_edit.py          ||#
#||  Abstract:   Agnes frame-edit CLI unit tests.  ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Unit tests for the Banana/Agnes frame-editing, B&W matting, and alpha-clamp CLI."""

__all__: list[str] = []

import importlib.util
import io
import sys
from pathlib import Path
from typing import Any

import numpy as np
import pytest
from PIL import Image

REPO_ROOT = Path(__file__).resolve().parents[2]
SKIN_SCRIPTS_DIR = REPO_ROOT / "scripts" / "skin_tools" / "scripts"


def _load_agnes_frame_edit() -> Any:
    if str(SKIN_SCRIPTS_DIR) not in sys.path:
        sys.path.insert(0, str(SKIN_SCRIPTS_DIR))
    script_path = SKIN_SCRIPTS_DIR / "agnes_frame_edit.py"
    spec = importlib.util.spec_from_file_location("wg_agnes_frame_edit", script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Unable to load {script_path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules["wg_agnes_frame_edit"] = module
    spec.loader.exec_module(module)
    return module


afe = _load_agnes_frame_edit()


def _make_rgba_png(
    path: Path, size: tuple[int, int], rgba: tuple[int, int, int, int]
) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    img = Image.new("RGBA", size, rgba)
    img.save(path, format="PNG")


def _make_fake_matte(bg: int, size: tuple[int, int] = (20, 32)) -> bytes:
    w, h = size
    arr = np.full((h, w, 3), bg, dtype=np.uint8)
    arr[h // 5 : (h * 4) // 5, w // 5 : (w * 4) // 5] = [220, 40, 60]
    buf = io.BytesIO()
    Image.fromarray(arr, mode="RGB").save(buf, format="PNG")
    return buf.getvalue()


def test_build_white_edit_prompt_enforces_white_backdrop_and_roles() -> None:
    """Verify Pass A prompt enforces solid 0xFFFFFF background and ref roles."""
    assert afe.build_white_edit_prompt(None) == afe.DEFAULT_CLEANUP_PROMPT
    assert afe.build_white_edit_prompt("   ") == afe.DEFAULT_CLEANUP_PROMPT

    custom = afe.build_white_edit_prompt("Fix flickering collar glow.")
    assert "Fix flickering collar glow." in custom
    assert "0xFFFFFF" in custom

    with_refs = afe.build_white_edit_prompt("Fix hand pose.", ref_count=2)
    assert "Use Image 1 as the exact base frame" in with_refs
    assert "Image 2, Image 3" in with_refs
    assert "0xFFFFFF" in with_refs

    explicit = "Edit Image 1 eyes on solid #FFFFFF backdrop."
    assert afe.build_white_edit_prompt(explicit, ref_count=1) == explicit


def test_parse_frame_filter_variants() -> None:
    """Verify comma-separated frame filtering and empty-input rejection."""
    assert afe.parse_frame_filter(None) is None
    assert afe.parse_frame_filter("1, 3, f5") == {"1", "3", "f5"}
    with pytest.raises(ValueError, match="contained no frame names"):
        afe.parse_frame_filter(" , , ")


def test_estimate_run_cost_backends() -> None:
    """Verify API call counts and list-price estimates per backend."""
    assert afe.estimate_run_cost("hybrid", 2, "1K") == (2, 2, 0.088)
    assert afe.estimate_run_cost("banana", 2, "1K") == (4, 0, 0.136)
    assert afe.estimate_run_cost("agnes", 2, "1K") == (0, 4, 0.04)
    assert afe.estimate_run_cost("hybrid", 35, "1K", white_only=True) == (35, 0, 1.19)
    assert afe.estimate_run_cost("banana", 35, "2K", white_only=True) == (35, 0, 1.75)
    assert afe.estimate_run_cost("agnes", 35, "1K", white_only=True) == (0, 35, 0.35)


def test_flatten_rgba_to_png_bytes_composites_over_white(tmp_path: Path) -> None:
    """Verify transparent RGBA pixels composite cleanly onto solid white."""
    src = tmp_path / "sprite.png"
    arr = np.zeros((4, 4, 4), dtype=np.uint8)
    arr[0:2, 0:2] = [200, 10, 20, 255]
    Image.fromarray(arr, mode="RGBA").save(src, format="PNG")

    flat_bytes = afe.flatten_rgba_to_png_bytes(src)
    with Image.open(io.BytesIO(flat_bytes)) as out:
        assert out.mode == "RGB"
        assert out.size == (4, 4)
        out_arr = np.asarray(out, dtype=np.uint8)
        assert tuple(int(v) for v in out_arr[0, 0]) == (200, 10, 20)
        assert tuple(int(v) for v in out_arr[3, 3]) == (255, 255, 255)


def test_resize_rgba_exact_preserves_clean_edges_and_zeros_transparent_rgb(
    tmp_path: Path,
) -> None:
    """Verify premultiplied resize matches exact target size without dark halo."""
    src = tmp_path / "src.png"
    dst = tmp_path / "dst.png"
    arr = np.zeros((16, 16, 4), dtype=np.uint8)
    arr[4:12, 4:12] = [240, 200, 180, 255]
    Image.fromarray(arr, mode="RGBA").save(src, format="PNG")

    afe.resize_rgba_exact(src, dst, (8, 10))
    with Image.open(dst) as out:
        assert out.mode == "RGBA"
        assert out.size == (8, 10)
        out_arr = np.asarray(out, dtype=np.uint8)
        assert np.all(out_arr[out_arr[:, :, 3] == 0, :3] == 0)
        assert int(out_arr[5, 4, 3]) >= 240
        assert int(out_arr[5, 4, 0]) >= 230


def test_collect_frame_jobs_selective_and_missing_match(tmp_path: Path) -> None:
    """Verify selective frame targeting marks only requested frames."""
    src_root = tmp_path / "exports"
    out_root = tmp_path / "cleaned"
    edits_root = tmp_path / "edits"
    _make_rgba_png(src_root / "idle" / "1.png", (16, 32), (10, 20, 30, 255))
    _make_rgba_png(src_root / "idle" / "2.png", (16, 32), (10, 20, 30, 255))

    jobs = afe.collect_frame_jobs(
        src_root,
        out_root,
        edits_root,
        states=["idle"],
        frame_filter={"2"},
    )
    assert [(j.src_path.name, j.selected, j.target_size) for j in jobs] == [
        ("1.png", False, (16, 32)),
        ("2.png", True, (16, 32)),
    ]

    with pytest.raises(ValueError, match="matched zero frames"):
        afe.collect_frame_jobs(
            src_root,
            out_root,
            edits_root,
            states=["idle"],
            frame_filter={"99"},
        )


def test_main_hybrid_default_dry_run_and_mocked_execution(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """Verify default hybrid backend routes Pass A to Banana and Pass B to Agnes."""
    work_root = tmp_path / "work"
    exports = work_root / "src_skin" / "demo" / "exports"
    _make_rgba_png(exports / "idle" / "1.png", (10, 16), (0, 0, 0, 0))
    _make_rgba_png(exports / "idle" / "2.png", (10, 16), (255, 0, 0, 255))

    rc = afe.main(
        [
            "--skin",
            "demo",
            "--work-root",
            str(work_root),
            "--all-states",
            "--frames",
            "2",
            "--dry-run",
        ]
    )
    assert rc == 0
    captured = capsys.readouterr().out
    assert "backend       : hybrid" in captured
    assert "pass A model  : gemini-nano-banana-2.1" in captured
    assert "pass B model  : agnes-image-2.5-flash" in captured
    assert "banana=1, agnes=1" in captured

    white_png = _make_fake_matte(255, (24, 42))
    black_png = _make_fake_matte(0, (20, 32))
    calls: list[str] = []
    seen_keys: list[tuple[str, str]] = []

    def _fake_banana(
        api_key: str,
        _images: list[bytes],
        _prompt: str,
        *,
        options: tuple[str, str, str],
    ) -> tuple[bytes, int]:
        seen_keys.append(("banana", api_key))
        calls.append(f"banana:{options[2]}")
        return white_png, 25

    def _fake_agnes(
        api_key: str,
        _images: list[bytes],
        _prompt: str,
        *,
        options: tuple[str, str, str],
    ) -> tuple[bytes, int]:
        seen_keys.append(("agnes", api_key))
        calls.append(f"agnes:{options[2]}")
        return black_png, 11

    (work_root / ".env").write_text(
        "GEMINI_API_KEY=file-gemini\nAGNES_API_KEY=file-agnes\n", encoding="utf-8"
    )
    monkeypatch.setenv("GEMINI_API_KEY", "poison-env-gemini")
    monkeypatch.setenv("AGNES_API_KEY", "poison-env-agnes")
    monkeypatch.setattr(afe, "call_banana_multi_edit", _fake_banana)
    monkeypatch.setattr(afe, "call_agnes_multi_edit", _fake_agnes)

    rc_run = afe.main(
        [
            "--skin",
            "demo",
            "--work-root",
            str(work_root),
            "--all-states",
            "--frames",
            "2",
            "--delay",
            "0",
            "--skip-previews",
        ]
    )
    assert rc_run == 0
    assert calls == ["banana:idle/2.png WHITE", "agnes:idle/2.png BLACK"]
    assert seen_keys == [("banana", "file-gemini"), ("agnes", "file-agnes")]

    cleaned_dir = work_root / "ab_tests" / "demo" / "edits_out" / "idle"
    assert (cleaned_dir / "1.png").is_file()
    cleaned_2 = cleaned_dir / "2.png"
    assert cleaned_2.is_file()
    with Image.open(cleaned_2) as im:
        assert (im.size, im.mode) == ((10, 16), "RGBA")
        out_arr = np.asarray(im, dtype=np.uint8)
        assert (int(out_arr[0, 0, 3]), int(out_arr[8, 5, 3])) == (0, 255)


def test_main_full_banana_backend_skips_agnes_key(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Verify --backend banana runs both passes on Banana without AGNES_API_KEY."""
    work_root = tmp_path / "work"
    exports = work_root / "src_skin" / "demo" / "exports"
    _make_rgba_png(exports / "idle" / "1.png", (10, 16), (255, 0, 0, 255))

    white_png = _make_fake_matte(255)
    black_png = _make_fake_matte(0)
    calls: list[str] = []

    def _fake_banana(
        _api_key: str,
        _images: list[bytes],
        prompt: str,
        *,
        options: tuple[str, str, str],
    ) -> tuple[bytes, int]:
        calls.append(options[2])
        return (white_png, 20) if "0xFFFFFF" in prompt else (black_png, 19)

    (work_root / ".env").write_text("GEMINI_API_KEY=file-gemini\n", encoding="utf-8")
    monkeypatch.setenv("GEMINI_API_KEY", "poison-env-gemini")
    monkeypatch.delenv("AGNES_API_KEY", raising=False)
    monkeypatch.setattr(afe, "call_banana_multi_edit", _fake_banana)

    rc = afe.main(
        [
            "--skin",
            "demo",
            "--backend",
            "banana",
            "--work-root",
            str(work_root),
            "--all-states",
            "--delay",
            "0",
            "--skip-previews",
        ]
    )
    assert rc == 0
    assert calls == ["idle/1.png WHITE", "idle/1.png BLACK"]


def test_attach_paired_refs_and_white_only_mode(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """Verify --ref-dir pairs fN.png<->N.png and --white-only runs Pass A only."""
    work_root = tmp_path / "work"
    src_root = work_root / "src_skin" / "demo" / "assets" / "key_color" / "alphas"
    ref_root = work_root / "src_skin" / "demo" / "assets" / "exports_cleaned"
    out_root = work_root / "src_skin" / "demo" / "assets" / "proofs_white"
    _make_rgba_png(src_root / "idle" / "f1.png", (12, 20), (20, 40, 60, 255))
    _make_rgba_png(src_root / "idle" / "f2.png", (12, 20), (30, 50, 70, 255))
    _make_rgba_png(ref_root / "idle" / "1.png", (10, 16), (200, 10, 10, 255))
    _make_rgba_png(ref_root / "idle" / "2.png", (10, 16), (10, 200, 10, 255))

    rc_dry = afe.main(
        [
            "--skin",
            "demo",
            "--work-root",
            str(work_root),
            "--source-dir",
            str(src_root),
            "--ref-dir",
            str(ref_root),
            "--output-dir",
            str(out_root),
            "--all-states",
            "--white-only",
            "--dry-run",
        ]
    )
    assert rc_dry == 0
    out_text = capsys.readouterr().out
    assert "White-Only Proof (Pass A Only)" in out_text
    assert "pass B model  : (skipped: --white-only)" in out_text
    assert "banana=2, agnes=0" in out_text
    assert "[ref=idle/1.png]" in out_text
    assert "[ref=idle/2.png]" in out_text

    white_png = _make_fake_matte(255, (16, 28))
    seen_image_counts: list[int] = []

    def _fake_banana(
        _api_key: str,
        images: list[bytes],
        _prompt: str,
        *,
        options: tuple[str, str, str],
    ) -> tuple[bytes, int]:
        assert "WHITE" in options[2]
        seen_image_counts.append(len(images))
        return white_png, 15

    (work_root / ".env").write_text("GEMINI_API_KEY=file-gemini\n", encoding="utf-8")
    monkeypatch.setattr(afe, "call_banana_multi_edit", _fake_banana)

    rc_run = afe.main(
        [
            "--skin",
            "demo",
            "--work-root",
            str(work_root),
            "--source-dir",
            str(src_root),
            "--ref-dir",
            str(ref_root),
            "--output-dir",
            str(out_root),
            "--all-states",
            "--white-only",
            "--delay",
            "0",
            "--skip-previews",
        ]
    )
    assert rc_run == 0
    assert seen_image_counts == [2, 2]
    assert (out_root / "idle" / "f1.png").is_file()
    assert (out_root / "idle" / "f2.png").is_file()
    with Image.open(out_root / "idle" / "f1.png") as im:
        assert (im.size, im.mode) == ((16, 28), "RGB")

    # Verify count mismatch fails loudly.
    (ref_root / "idle" / "2.png").unlink()
    jobs = afe.collect_frame_jobs(
        src_root, out_root, tmp_path / "edits", states=["idle"]
    )
    with pytest.raises(ValueError, match="Reference frame count mismatch"):
        afe.attach_paired_refs(jobs, ref_root)


def test_parse_agnes_image_payload_validates_boundary() -> None:
    """Agnes JSON boundary parser validates schema, decodes b64, and rejects bad URLs."""
    import base64
    import json

    raw = b"fake-png-bytes"
    valid_body = json.dumps({"data": [{"b64_json": base64.b64encode(raw).decode()}]})
    assert afe.parse_agnes_image_payload(valid_body, label="test") == raw

    with pytest.raises(RuntimeError, match="malformed JSON payload"):
        afe.parse_agnes_image_payload("{not-json", label="test")

    with pytest.raises(RuntimeError, match="empty data array"):
        afe.parse_agnes_image_payload('{"data": []}', label="test")

    with pytest.raises(RuntimeError, match="unsupported URL scheme"):
        afe.parse_agnes_image_payload(
            '{"data": [{"url": "file:///etc/passwd"}]}', label="test"
        )
