"""Unit tests for the Agnes frame-editing, B&W matting, and alpha-clamp CLI."""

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


def test_build_white_edit_prompt_enforces_white_backdrop() -> None:
    """Verify Pass A prompt always enforces solid 0xFFFFFF background."""
    assert afe.build_white_edit_prompt(None) == afe.DEFAULT_CLEANUP_PROMPT
    assert afe.build_white_edit_prompt("   ") == afe.DEFAULT_CLEANUP_PROMPT

    custom = afe.build_white_edit_prompt("Fix flickering collar glow.")
    assert "Fix flickering collar glow." in custom
    assert "0xFFFFFF" in custom

    explicit = "Fix eyes on solid #FFFFFF backdrop."
    assert afe.build_white_edit_prompt(explicit) == explicit


def test_parse_frame_filter_variants() -> None:
    """Verify comma-separated frame filtering and empty-input rejection."""
    assert afe.parse_frame_filter(None) is None
    assert afe.parse_frame_filter("1, 3, f5") == {"1", "3", "f5"}
    with pytest.raises(ValueError, match="contained no frame names"):
        afe.parse_frame_filter(" , , ")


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


def test_main_dry_run_and_mocked_execution(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
) -> None:
    """Verify dry-run reporting and full mocked B&W matte + clamp pipeline."""
    work_root = tmp_path / "work"
    exports = work_root / "src_skin" / "demo" / "assets" / "exports"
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
    assert "[DRY RUN]" in captured
    assert "frames to edit: 1 (copy untouched: 1)" in captured
    assert "api calls     : 2" in captured

    def _make_fake_matte(bg: int) -> bytes:
        arr = np.full((32, 20, 3), bg, dtype=np.uint8)
        arr[6:26, 4:16] = [220, 40, 60]
        buf = io.BytesIO()
        Image.fromarray(arr, mode="RGB").save(buf, format="PNG")
        return buf.getvalue()

    white_png = _make_fake_matte(255)
    black_png = _make_fake_matte(0)

    def _fake_agnes(
        _api_key: str,
        _images: list[bytes],
        prompt: str,
        *,
        options: tuple[str, str, str],
    ) -> tuple[bytes, int]:
        _size, _ratio, label = options
        if "WHITE" in label or "0xFFFFFF" in prompt:
            return white_png, 12
        return black_png, 11

    monkeypatch.setenv("AGNES_API_KEY", "test-key")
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
    cleaned_1 = (
        work_root
        / "src_skin"
        / "demo"
        / "assets"
        / "exports_cleaned"
        / "idle"
        / "1.png"
    )
    cleaned_2 = (
        work_root
        / "src_skin"
        / "demo"
        / "assets"
        / "exports_cleaned"
        / "idle"
        / "2.png"
    )
    assert cleaned_1.is_file()
    assert cleaned_2.is_file()
    with Image.open(cleaned_2) as im:
        assert im.size == (10, 16)
        assert im.mode == "RGBA"
        out_arr = np.asarray(im, dtype=np.uint8)
        assert int(out_arr[0, 0, 3]) == 0
        assert int(out_arr[8, 5, 3]) == 255
