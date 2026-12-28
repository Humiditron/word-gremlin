######################################################
#||                                                ||#
#||  File:       test_build_skins.py               ||#
#||  Abstract:   Skin pipeline script unit tests.  ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Unit tests for the zero-arg master video-to-skin script (build_skins.py)."""

__all__: list[str] = []

import importlib.util
import sys
from pathlib import Path
from typing import Any

import numpy as np
import pytest
from PIL import Image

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


def _write_test_mp4(path: Path, n_frames: int = 12) -> None:
    import cv2

    path.parent.mkdir(parents=True, exist_ok=True)
    fourcc = cv2.VideoWriter.fourcc(*"mp4v")
    writer = cv2.VideoWriter(str(path), fourcc, 12.0, (64, 64))
    if not writer.isOpened():
        raise RuntimeError(f"Could not open VideoWriter for {path}")
    try:
        for i in range(n_frames):
            frame = np.full((64, 64, 3), (i * 20 % 256, 200, 30), dtype=np.uint8)
            cv2.putText(
                frame,
                str(i),
                (8, 42),
                cv2.FONT_HERSHEY_SIMPLEX,
                1.0,
                (255, 255, 255),
                2,
            )
            writer.write(frame)
    finally:
        writer.release()


def test_frame_picks_invalidates_only_modified_state(tmp_path: Path) -> None:
    """Verify editing frame_picks.json re-extracts only the state whose indices changed."""
    work_root = tmp_path / "work"
    skin_root = work_root / "src_skin" / "gremlin"
    staged_dir = work_root / "staged" / "gremlin"
    staged_dir.mkdir(parents=True)
    (staged_dir / "skin.json").write_text(
        '{"id": "gremlin", "states": {"idle": {"frames": 2}, "drag": {"frames": 4}}}\n',
        encoding="utf-8",
    )
    _touch_video(skin_root / "videos" / "idle_green.mp4")
    _touch_video(skin_root / "videos" / "drag_green.mp4")

    # Both states cached with matching stamps initially.
    for st, idxs in (("idle", [0, 5]), ("drag", [0, 18, 36, 56])):
        g_dir = skin_root / "key_color" / "green" / st
        a_dir = skin_root / "key_color" / "alphas" / st
        for slot in range(1, len(idxs) + 1):
            _write_rgba(g_dir / f"f{slot}.png", (0, 255, 0, 255))
            _write_rgba(a_dir / f"f{slot}.png", (10, 20, 30, 255))
        (g_dir / ".extracted_frames.json").write_text(
            f'{{"indices": {idxs}}}\n', encoding="utf-8"
        )

    # Change ONLY drag in frame_picks.json.
    (skin_root / "frame_picks.json").write_text(
        '{"idle": [0, 5], "drag": [19, 28, 37, 46]}\n', encoding="utf-8"
    )
    plan = bs.plan_skin_build("gremlin", bs.BuildConfig(work_root=work_root))
    assert plan.states_to_extract == ("drag",)
    assert plan.picks_for("drag") == (19, 28, 37, 46)
    assert plan.pending_matte_frames == 4


def test_frame_picks_drives_frame_count_without_skin_json(tmp_path: Path) -> None:
    """Verify frame_picks.json length overrides defaults/skin.json and enforces 1..=32."""
    import pytest

    work_root = tmp_path / "work"
    skin_root = work_root / "src_skin" / "gremlin"
    _touch_video(skin_root / "videos" / "idle_green.mp4")
    _touch_video(skin_root / "videos" / "drag_green.mp4")
    (skin_root / "frame_picks.json").write_text(
        '{"idle": [0, 10, 20], "drag": [10, 18, 26, 34, 42, 50]}\n',
        encoding="utf-8",
    )
    plan = bs.plan_skin_build("gremlin", bs.BuildConfig(work_root=work_root))
    assert plan.frame_count("idle") == 3
    assert plan.frame_count("drag") == 6
    assert plan.total_frames == 9

    (skin_root / "frame_picks.json").write_text('{"idle": []}\n', encoding="utf-8")
    with pytest.raises(ValueError, match="1\\.\\.=32"):
        bs.plan_skin_build("gremlin", bs.BuildConfig(work_root=work_root))


def test_extract_exact_keyframes_and_contact_sheet(tmp_path: Path) -> None:
    """Verify exact-index extraction writes ordered PNGs + stamp and contact sheet seeds config."""
    import importlib
    import json

    skin_tools_dir = REPO_ROOT / "scripts" / "skin_tools" / "scripts"
    if str(skin_tools_dir) not in sys.path:
        sys.path.insert(0, str(skin_tools_dir))
    gvs: Any = importlib.import_module("gemini_video_state")
    mcs: Any = importlib.import_module("make_contact_sheet")

    work_root = tmp_path / "work"
    skin_root = work_root / "src_skin" / "demo"
    staged_dir = work_root / "staged" / "demo"
    staged_dir.mkdir(parents=True)
    (staged_dir / "skin.json").write_text(
        '{"id": "demo", "states": {"idle": {"frames": 3}, "drag": {"frames": 4}}}\n',
        encoding="utf-8",
    )
    _write_test_mp4(skin_root / "videos" / "idle_green.mp4", n_frames=12)
    _write_test_mp4(skin_root / "videos" / "drag_green.mp4", n_frames=12)

    # Pre-seed custom drag pick (including repeated index for ping-pong test).
    cfg_path = skin_root / "frame_picks.json"
    cfg_path.write_text('{"drag": [2, 5, 8, 5]}\n', encoding="utf-8")

    written_cfg, sheets = mcs.process_skin("demo", work_root)
    assert written_cfg == cfg_path
    assert len(sheets) == 2
    assert all(p.is_file() for p in sheets)

    merged = json.loads(cfg_path.read_text(encoding="utf-8"))
    # Custom drag pick preserved; idle auto-seeded with 3 smart picks.
    assert merged["drag"] == [2, 5, 8, 5]
    assert len(merged["idle"]) == 3

    out_dir = skin_root / "key_color" / "green" / "drag"
    extracted = gvs.extract_exact_keyframes(
        skin_root / "videos" / "drag_green.mp4", out_dir, [2, 5, 8, 5]
    )
    assert [p.name for p in extracted] == ["f1.png", "f2.png", "f3.png", "f4.png"]
    stamp = json.loads((out_dir / ".extracted_frames.json").read_text(encoding="utf-8"))
    assert stamp == {"indices": [2, 5, 8, 5]}


def test_discover_and_dry_run_includes_staged_only_skins(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """Verify staged-only skins like kitty are discovered and accepted via --skin."""
    work_root = tmp_path / "work"
    _touch_video(work_root / "src_skin" / "gremlin" / "videos" / "idle_green.mp4")
    staged_kitty = work_root / "staged" / "kitty"
    (staged_kitty / "sprites" / "idle").mkdir(parents=True)
    (staged_kitty / "skin.json").write_text('{"id": "kitty"}\n', encoding="utf-8")

    assert bs.discover_staged_only_skins(work_root, exclude={"gremlin"}) == ["kitty"]

    rc_all = bs.main(["--work-root", str(work_root), "--dry-run"])
    assert rc_all == 0
    out_all = capsys.readouterr().out
    assert "Discovered 1 video-backed skin(s): gremlin" in out_all
    assert "Discovered 1 staged-only skin(s) (pack only): kitty" in out_all

    rc_one = bs.main(["--work-root", str(work_root), "--skin", "kitty", "--dry-run"])
    assert rc_one == 0
    out_one = capsys.readouterr().out
    assert "Discovered 1 staged-only skin(s) (pack only): kitty" in out_one
    assert "DRY RUN:" in out_one


def test_compute_skin_scale_summary_normalizes_by_frame_height(tmp_path: Path) -> None:
    """Verify height-based skin_scales summary targets 200px (gremlin/kitty) and 350px (tall)."""
    work_root = tmp_path / "work"
    cfg_path = tmp_path / "config.default.json"
    cfg_path.write_text('{"skin_scales": {}}\n', encoding="utf-8")
    for skin_id, h in (
        ("gremlin", 1098),
        ("kitty", 600),
        ("sourCherry", 1312),
        ("cybernetic", 1236),
    ):
        p = work_root / "staged" / skin_id / "sprites" / "idle" / "1.png"
        p.parent.mkdir(parents=True, exist_ok=True)
        Image.new("RGBA", (736, h), (0, 0, 0, 0)).save(p)

    rows, merged = bs.compute_skin_scale_summary(
        work_root,
        ["gremlin", "kitty", "sourCherry", "cybernetic"],
        config_path=cfg_path,
    )
    assert len(rows) == 4
    assert merged["gremlin"] == 0.18
    assert merged["kitty"] == 0.33
    assert merged["sourCherry"] == 0.27
    assert merged["cybernetic"] == 0.28

    _, forced = bs.compute_skin_scale_summary(
        work_root, ["gremlin"], target_height=350, config_path=cfg_path
    )
    assert forced["gremlin"] == 0.32


def test_compute_skin_scale_summary_fails_fast_on_corrupt_config(
    tmp_path: Path,
) -> None:
    """Verify corrupt config.default.json raises instead of silently returning {}."""
    cfg_path = tmp_path / "config.default.json"
    cfg_path.write_text("{not valid json", encoding="utf-8")
    with pytest.raises(RuntimeError, match="Could not read skin_scales"):
        bs.compute_skin_scale_summary(tmp_path, ["gremlin"], config_path=cfg_path)

    cfg_path.write_text('{"skin_scales": [1, 2, 3]}\n', encoding="utf-8")
    with pytest.raises(TypeError, match="skin_scales"):
        bs.compute_skin_scale_summary(tmp_path, ["gremlin"], config_path=cfg_path)
