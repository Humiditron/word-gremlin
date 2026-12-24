"""Unit tests for the zero-arg master video-to-skin script (build_skins.py)."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path
from typing import TYPE_CHECKING, Any

import numpy as np
from PIL import Image

if TYPE_CHECKING:
    import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]
APP_SCRIPTS = REPO_ROOT / "scripts" / "app_scripts"


def _load_build_skins() -> Any:
    if str(APP_SCRIPTS) not in sys.path:
        sys.path.insert(0, str(APP_SCRIPTS))
    script_path = APP_SCRIPTS / "build_skins.py"
    spec = importlib.util.spec_from_file_location("wg_build_skins", script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Unable to load {script_path}")
    module = importlib.util.module_from_spec(spec)
    sys.modules["wg_build_skins"] = module
    spec.loader.exec_module(module)
    return module


bs = _load_build_skins()


def _touch_video(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(b"fake-mp4")


def _write_rgba(path: Path, rgba: tuple[int, int, int, int]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    arr = np.full((8, 8, 4), rgba, dtype=np.uint8)
    Image.fromarray(arr, mode="RGBA").save(path)


def test_discover_video_skins_ignores_non_video_folders(tmp_path: Path) -> None:
    """Verify discovery picks only skins with canonical <state>_green.mp4 clips."""
    work_root = tmp_path / "work"
    _touch_video(work_root / "src_skin" / "cybernetic" / "videos" / "idle_green.mp4")
    _touch_video(work_root / "src_skin" / "gremlin" / "videos" / "idle_green.mp4")
    # Grandfathered / empty skin folder without videos should be skipped cleanly.
    (work_root / "src_skin" / "kitty").mkdir(parents=True)

    assert bs.discover_video_skins(work_root) == ["cybernetic", "gremlin"]


def test_plan_skin_build_counts_resumable_pending_agnes_calls(tmp_path: Path) -> None:
    """Verify plan_skin_build skips already-matted frames when calculating API calls."""
    work_root = tmp_path / "work"
    skin_root = work_root / "src_skin" / "demo"
    _touch_video(skin_root / "videos" / "idle_green.mp4")
    _touch_video(skin_root / "videos" / "drag_green.mp4")

    # Pre-cache all 6 extracted idle green frames + 2 idle alphas -> 4 idle + 2 drag = 6 pending.
    for idx in range(1, 7):
        _write_rgba(
            skin_root / "key_color" / "green" / "idle" / f"f{idx}.png",
            (0, 255, 0, 255),
        )
    _write_rgba(
        skin_root / "key_color" / "alphas" / "idle" / "f1.png", (10, 20, 30, 255)
    )
    _write_rgba(
        skin_root / "key_color" / "alphas" / "idle" / "f2.png", (10, 20, 30, 255)
    )

    plan = bs.plan_skin_build("demo", bs.BuildConfig(work_root=work_root))
    assert plan.states == ("idle", "drag")
    assert plan.total_frames == 8
    assert plan.pending_matte_frames == 6
    assert plan.pending_api_calls == 12


def test_clamp_and_mirror_exports_to_staged_preserves_metadata(tmp_path: Path) -> None:
    """Verify clamping snaps low alpha and mirroring preserves skin.json & voice/."""
    work_root = tmp_path / "work"
    exports = work_root / "src_skin" / "demo" / "exports"
    staged = work_root / "staged" / "demo"
    (staged / "voice").mkdir(parents=True)
    (staged / "skin.json").write_text('{"id": "demo"}\n', encoding="utf-8")
    (staged / "sprites" / "idle").mkdir(parents=True)
    # Stale frame 99.png should be pruned when mirroring.
    _write_rgba(staged / "sprites" / "idle" / "99.png", (255, 0, 0, 255))

    _write_rgba(exports / "idle" / "1.png", (200, 100, 50, 20))
    _write_rgba(exports / "idle" / "2.png", (200, 100, 50, 240))

    clamped = bs.clamp_exports_tree(exports)
    assert clamped == 2
    copied = bs.mirror_exports_to_staged(exports, staged / "sprites", states=("idle",))
    assert copied == 2
    assert (staged / "skin.json").is_file()
    assert not (staged / "sprites" / "idle" / "99.png").exists()

    arr1 = np.asarray(Image.open(staged / "sprites" / "idle" / "1.png"), dtype=np.uint8)
    arr2 = np.asarray(Image.open(staged / "sprites" / "idle" / "2.png"), dtype=np.uint8)
    assert int(arr1[:, :, 3].max()) == 0
    assert int(arr2[:, :, 3].min()) == 255


def test_main_dry_run_prints_plan_without_mutating(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """Verify --dry-run reports pending Agnes API calls and exits 0 cleanly."""
    work_root = tmp_path / "work"
    _touch_video(work_root / "src_skin" / "demo" / "videos" / "idle_green.mp4")
    rc = bs.main(["--work-root", str(work_root), "--dry-run"])
    assert rc == 0
    out = capsys.readouterr().out
    assert "Discovered 1 video-backed skin(s): demo" in out
    assert "Total pending Agnes API calls: 12" in out
    assert "DRY RUN:" in out


def test_plan_skin_build_honors_staged_skin_json_frame_counts(tmp_path: Path) -> None:
    """Verify per-skin skin.json frame counts override defaults and invalidate stale caches."""
    work_root = tmp_path / "work"
    skin_root = work_root / "src_skin" / "gremlin"
    staged_dir = work_root / "staged" / "gremlin"
    staged_dir.mkdir(parents=True)
    (staged_dir / "skin.json").write_text(
        '{"id": "gremlin", "states": {"idle": {"frames": 6}, "drag": {"frames": 4}}}\n',
        encoding="utf-8",
    )
    _touch_video(skin_root / "videos" / "idle_green.mp4")
    _touch_video(skin_root / "videos" / "drag_green.mp4")

    # Cache all 6 idle frames (green + alphas) so idle stays skipped.
    for idx in range(1, 7):
        _write_rgba(
            skin_root / "key_color" / "green" / "idle" / f"f{idx}.png",
            (0, 255, 0, 255),
        )
        _write_rgba(
            skin_root / "key_color" / "alphas" / "idle" / f"f{idx}.png",
            (10, 20, 30, 255),
        )

    # Simulate stale 2-frame green + alpha cache for drag (vs 4 in skin.json).
    for idx in (1, 2):
        _write_rgba(
            skin_root / "key_color" / "green" / "drag" / f"f{idx}.png",
            (0, 255, 0, 255),
        )
        _write_rgba(
            skin_root / "key_color" / "alphas" / "drag" / f"f{idx}.png",
            (10, 20, 30, 255),
        )

    plan = bs.plan_skin_build("gremlin", bs.BuildConfig(work_root=work_root))
    assert plan.frame_count("drag") == 4
    assert plan.total_frames == 10
    assert plan.states_to_extract == ("drag",)
    assert plan.pending_matte_frames == 4
    assert plan.pending_api_calls == 8
