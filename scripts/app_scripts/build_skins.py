#!/usr/bin/env python3
######################################################
#||                                                ||#
#||  File:       build_skins.py                    ||#
#||  Abstract:   Zero-arg video-to-skin pipeline.  ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

r"""Master zero-arg video-to-skin pipeline for Word Gremlin.

Discovers every skin under ``work/src_skin/<skin_id>/`` that contains
``videos/<state>_green.mp4`` clips and runs the complete pipeline:

  1. Extract smart keyframes from ``videos/<state>_green.mp4`` -> ``key_color/green/``
  2. Agnes two-pass B&W difference matting -> ``key_color/{white,black,alphas}/``
     (resumable via ``--skip-existing``, halts immediately on first API error)
  3. Per-State Frame-1 ECC auto-alignment + morphological global autocrop
     -> ``exports/<state>/1..N.png`` + onion-skin QA in ``work/ab_tests/<skin>/align/``
  4. Vectorized alpha clamping (``low=38, high=204, gamma=1.0``) on ``exports/``
  5. Mirror clean undithered ``exports/`` -> ``work/staged/<skin>/sprites/``
  6. Pack & verify ``assets/skins/<skin>.wgs`` via ``pack_wgs.py --preset``
     (ephemeral paired-cell affine CIELAB normalizer + 12-bit RGB444 Bayer dither)

Also discovers staged-only skins under ``work/staged/<skin_id>/`` (such as
``kitty``, which have ``skin.json`` + ``sprites/`` but no source videos) and
runs step 6 directly so theme/manifest edits repack cleanly.

Run with zero arguments to build all video-backed and staged-only skins::

    .\\.venv\\Scripts\\python.exe scripts\\app_scripts\\build_skins.py
"""

__all__ = [
    "COMPACT_TARGET_HEIGHT_PX",
    "DEFAULT_PRESET",
    "DEFAULT_TARGET_HEIGHT_PX",
    "FRAME_PICKS_FILENAME",
    "REPO_ROOT",
    "SKIN_TOOLS_DIR",
    "STATE_ORDER",
    "BuildConfig",
    "SkinPlan",
    "SkinScaleRow",
    "clamp_exports_tree",
    "compute_skin_scale_summary",
    "discover_staged_only_skins",
    "discover_video_skins",
    "extract_skin_videos",
    "load_frame_picks",
    "main",
    "mirror_exports_to_staged",
    "parse_args",
    "plan_skin_build",
    "resolve_state_frame_counts",
]

import argparse
import importlib
import json
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from PIL import Image
from pydantic import BaseModel, ConfigDict, Field, RootModel, ValidationError

REPO_ROOT = Path(__file__).resolve().parents[2]
SKIN_TOOLS_DIR = REPO_ROOT / "scripts" / "skin_tools" / "scripts"
DEFAULT_PRESET = (
    REPO_ROOT / "scripts" / "skin_tools" / "presets" / "03b_chan_16_b8.json"
)
STATE_ORDER = (
    "idle",
    "blink",
    "sniff",
    "smug",
    "thinking",
    "casting",
    "fixed",
    "drag",
)
AGNES_COST_PER_CALL_USD = 0.0
FRAME_PICKS_FILENAME = "frame_picks.json"
COMPACT_TARGET_HEIGHT_PX = 200
DEFAULT_TARGET_HEIGHT_PX = 400


def _load_skin_tool(name: str) -> Any:
    if str(SKIN_TOOLS_DIR) not in sys.path:
        sys.path.insert(0, str(SKIN_TOOLS_DIR))
    return importlib.import_module(name)


_alpha_clamp = _load_skin_tool("alpha_clamp")
_gemini_video_state = _load_skin_tool("gemini_video_state")
build_alpha_lut = _alpha_clamp.build_alpha_lut
clamp_image = _alpha_clamp.clamp_image
EXTRACTED_STAMP_NAME = _gemini_video_state.EXTRACTED_STAMP_NAME
STATE_SPECS = _gemini_video_state.STATE_SPECS
extract_exact_keyframes = _gemini_video_state.extract_exact_keyframes
extract_smart_keyframes = _gemini_video_state.extract_smart_keyframes


@dataclass(frozen=True, slots=True)
class BuildConfig:
    """Runtime options for the zero-arg master video-to-skin pipeline."""

    work_root: Path
    preset: Path = DEFAULT_PRESET
    agnes_size: str = "1K"
    pad: int = 16
    low: int = 38
    high: int = 204
    gamma: float = 1.0
    force_extract: bool = False
    force_matte: bool = False
    skip_pack: bool = False
    dry_run: bool = False
    target_height: int | None = None


@dataclass(frozen=True, slots=True)
class SkinPlan:
    """Pre-flight extraction and Agnes API call summary for one skin."""

    skin_id: str
    states: tuple[str, ...]
    state_frame_counts: tuple[tuple[str, int], ...]
    states_to_extract: tuple[str, ...]
    total_frames: int
    pending_matte_frames: int
    state_frame_picks: tuple[tuple[str, tuple[int, ...]], ...] = ()

    @property
    def pending_api_calls(self) -> int:
        """Return exact Agnes API calls required (2 passes per pending frame).

        Returns:
            Number of Agnes API edit calls remaining.
        """
        return self.pending_matte_frames * 2

    def frame_count(self, state: str) -> int:
        """Return resolved frame count for ``state``.

        Args:
            state: Canonical animation state name.

        Returns:
            Number of frames configured for the state.
        """
        return dict(self.state_frame_counts)[state]

    def picks_for(self, state: str) -> tuple[int, ...] | None:
        """Return explicit 0-based frame indices for ``state``, or ``None``.

        Args:
            state: Canonical animation state name.

        Returns:
            Tuple of 0-based frame indices, or ``None`` when using uniform sampling.
        """
        return dict(self.state_frame_picks).get(state)


def discover_video_skins(
    work_root: Path,
    *,
    requested: list[str] | None = None,
) -> list[str]:
    """Return sorted skin IDs under ``work/src_skin/`` that have state videos.

    Args:
        work_root: Path to the repository ``work/`` directory.
        requested: Optional explicit list of skin IDs to restrict discovery.

    Returns:
        Sorted list of skin directory names containing ``videos/*_green.mp4``.

    Raises:
        FileNotFoundError: If ``work/src_skin/`` or a requested skin is missing.
    """
    src_skin = work_root / "src_skin"
    if not src_skin.is_dir():
        raise FileNotFoundError(f"FAIL: src_skin directory not found: {src_skin}")

    candidates = (
        list(dict.fromkeys(requested))
        if requested
        else sorted(p.name for p in src_skin.iterdir() if p.is_dir())
    )
    found: list[str] = []
    for skin_id in candidates:
        vid_dir = src_skin / skin_id / "videos"
        if not vid_dir.is_dir():
            if requested:
                raise FileNotFoundError(
                    f"FAIL: Videos folder missing for '{skin_id}': {vid_dir}"
                )
            continue
        if any((vid_dir / f"{st}_green.mp4").is_file() for st in STATE_ORDER):
            found.append(skin_id)
        elif requested:
            raise FileNotFoundError(
                f"FAIL: No canonical <state>_green.mp4 clips in {vid_dir}"
            )
    return found


def _has_staged_skin(work_root: Path, skin_id: str) -> bool:
    staged_dir = work_root / "staged" / skin_id
    return (staged_dir / "skin.json").is_file() and (staged_dir / "sprites").is_dir()


def discover_staged_only_skins(
    work_root: Path,
    *,
    exclude: set[str] | None = None,
) -> list[str]:
    """Return sorted skin IDs under ``work/staged/`` that have no source videos.

    Args:
        work_root: Path to the repository ``work/`` directory.
        exclude: Optional set of video-backed skin IDs to omit.

    Returns:
        Sorted list of staged-only skin directory names ready to pack.
    """
    staged_root = work_root / "staged"
    if not staged_root.is_dir():
        return []
    excluded = exclude or set()
    return sorted(
        p.name
        for p in staged_root.iterdir()
        if p.is_dir() and p.name not in excluded and _has_staged_skin(work_root, p.name)
    )


def _discover_requested_skins(
    work_root: Path,
    requested: list[str],
) -> tuple[list[str], list[str]]:
    video_skins: list[str] = []
    staged_only: list[str] = []
    for skin_id in dict.fromkeys(requested):
        vid_dir = work_root / "src_skin" / skin_id / "videos"
        if vid_dir.is_dir() and any(
            (vid_dir / f"{st}_green.mp4").is_file() for st in STATE_ORDER
        ):
            video_skins.append(skin_id)
        elif _has_staged_skin(work_root, skin_id):
            staged_only.append(skin_id)
        else:
            raise FileNotFoundError(
                f"FAIL: Skin '{skin_id}' has neither videos in {vid_dir} "
                f"nor staged assets in {work_root / 'staged' / skin_id}"
            )
    return video_skins, staged_only


def resolve_state_frame_counts(
    skin_id: str,
    work_root: Path,
    states: tuple[str, ...],
) -> dict[str, int]:
    """Resolve per-state frame counts from ``work/staged/<id>/skin.json`` or defaults.

    Args:
        skin_id: Skin folder name under ``work/src_skin/``.
        work_root: Path to the repository ``work/`` directory.
        states: Discovered state names.

    Returns:
        Mapping of ``state -> target_frame_count``.
    """
    skin_json = work_root / "staged" / skin_id / "skin.json"
    staged_states: dict[str, object] = {}
    if skin_json.is_file():
        manifest = _StagedSkinManifest.model_validate_json(
            skin_json.read_text(encoding="utf-8-sig")
        )
        staged_states = manifest.states

    counts: dict[str, int] = {}
    for st in states:
        entry = staged_states.get(st)
        raw_n = entry.get("frames") if isinstance(entry, dict) else None
        counts[st] = (
            int(raw_n)
            if isinstance(raw_n, int) and raw_n >= 1
            else int(STATE_SPECS[st]["frames"])
        )
    return counts


class _StagedSkinManifest(BaseModel):
    model_config = ConfigDict(extra="allow")
    states: dict[str, object] = Field(default_factory=dict)


class _FramePicksRoot(RootModel[dict[str, object]]):
    pass


def _parse_pick_list(state: str, raw: object) -> tuple[int, ...]:
    if not isinstance(raw, list) or not (1 <= len(raw) <= 32):
        raise ValueError(
            f"FAIL: frame_picks.json[{state!r}] must contain 1..=32 frame indices"
        )
    parsed: list[int] = []
    for val in raw:
        if isinstance(val, bool) or not isinstance(val, int) or val < 0:
            raise ValueError(
                f"FAIL: frame_picks.json[{state!r}] contains invalid frame index: "
                f"{val!r}"
            )
        parsed.append(val)
    return tuple(parsed)


def load_frame_picks(
    skin_root: Path,
    states: tuple[str, ...],
) -> dict[str, tuple[int, ...]]:
    """Load optional exact-frame overrides from ``work/src_skin/<id>/frame_picks.json``.

    When a state is listed in ``frame_picks.json``, its list length becomes the
    authoritative frame count for that state (1..=32 frames), overriding both
    ``skin.json`` and ``STATE_SPECS`` defaults.

    Args:
        skin_root: Skin source root ``work/src_skin/<skin_id>/``.
        states: Discovered state names.

    Returns:
        Mapping of ``state -> ordered 0-based frame indices`` for configured states.

    Raises:
        TypeError: If the JSON root is not an object.
        ValueError: If any state entry has invalid indices or count outside 1..=32.
    """
    cfg_path = skin_root / FRAME_PICKS_FILENAME
    if not cfg_path.is_file():
        return {}
    try:
        payload = _FramePicksRoot.model_validate_json(
            cfg_path.read_text(encoding="utf-8-sig")
        ).root
    except ValidationError as exc:
        raise TypeError(
            f"FAIL: {cfg_path} must be a JSON object mapping state -> list"
        ) from exc

    picks: dict[str, tuple[int, ...]] = {}
    for st in states:
        if st in payload:
            picks[st] = _parse_pick_list(st, payload[st])
    return picks


def _read_extract_stamp(g_dir: Path) -> tuple[int, ...] | None:
    stamp_path = g_dir / EXTRACTED_STAMP_NAME
    if not stamp_path.is_file():
        return None
    try:
        data = json.loads(stamp_path.read_text(encoding="utf-8-sig"))
    except json.JSONDecodeError as exc:
        print(
            f"WARN: Corrupt extract stamp {stamp_path}; rebuilding cache ({exc})",
            file=sys.stderr,
        )
        return None
    raw = data.get("indices") if isinstance(data, dict) else None
    if not isinstance(raw, list):
        return None
    if any(isinstance(v, bool) or not isinstance(v, int) for v in raw):
        return None
    return tuple(raw)


def _green_cache_matches(
    g_dir: Path,
    n_frames: int,
    *,
    expected_picks: tuple[int, ...] | None = None,
) -> bool:
    if not g_dir.is_dir():
        return False
    existing = {p.name for p in g_dir.glob("f*.png")}
    expected = {f"f{i}.png" for i in range(1, n_frames + 1)}
    if existing != expected:
        return False
    if expected_picks is not None:
        return _read_extract_stamp(g_dir) == expected_picks
    return True


def plan_skin_build(skin_id: str, config: BuildConfig) -> SkinPlan:
    """Inspect a skin's videos and cached frames to compute pending API spend.

    Args:
        skin_id: Skin folder name under ``work/src_skin/``.
        config: Active pipeline configuration.

    Returns:
        ``SkinPlan`` with discovered states and pending extraction/matte counts.
    """
    skin_root = config.work_root / "src_skin" / skin_id
    vid_dir = skin_root / "videos"
    states = tuple(st for st in STATE_ORDER if (vid_dir / f"{st}_green.mp4").is_file())
    if "idle" not in states:
        raise FileNotFoundError(
            f"FAIL: '{skin_id}' is missing required anchor video idle_green.mp4"
        )

    counts = resolve_state_frame_counts(skin_id, config.work_root, states)
    picks = load_frame_picks(skin_root, states)
    for st, idx_tuple in picks.items():
        counts[st] = len(idx_tuple)
    to_extract: list[str] = []
    total_frames = 0
    pending_matte = 0
    for st in states:
        n_frames = counts[st]
        total_frames += n_frames
        g_dir = skin_root / "key_color" / "green" / st
        needs_extract = config.force_extract or not _green_cache_matches(
            g_dir, n_frames, expected_picks=picks.get(st)
        )
        if needs_extract:
            to_extract.append(st)

        a_dir = skin_root / "key_color" / "alphas" / st
        for i in range(1, n_frames + 1):
            if (
                needs_extract
                or config.force_matte
                or not (a_dir / f"f{i}.png").is_file()
            ):
                pending_matte += 1

    return SkinPlan(
        skin_id=skin_id,
        states=states,
        state_frame_counts=tuple((st, counts[st]) for st in states),
        states_to_extract=tuple(to_extract),
        total_frames=total_frames,
        pending_matte_frames=pending_matte,
        state_frame_picks=tuple((st, picks[st]) for st in states if st in picks),
    )


def extract_skin_videos(plan: SkinPlan, config: BuildConfig) -> None:
    """Extract green-screen keyframes for any uncached, resized, or repicked states.

    Honors exact 0-based frame indices in ``frame_picks.json`` when present and
    falls back to smart keyframe extraction otherwise. Clears stale
    ``key_color/{white,black,alphas}/<state>`` whenever a state is re-extracted.

    Args:
        plan: Pre-flight build plan for one skin.
        config: Active pipeline configuration.
    """
    skin_root = config.work_root / "src_skin" / plan.skin_id
    for st in plan.states_to_extract:
        mp4_path = skin_root / "videos" / f"{st}_green.mp4"
        out_dir = skin_root / "key_color" / "green" / st
        for sub in ("white", "black", "alphas"):
            stale = skin_root / "key_color" / sub / st
            if stale.exists():
                shutil.rmtree(stale)
        picks = plan.picks_for(st)
        if picks is not None:
            extracted = extract_exact_keyframes(mp4_path, out_dir, picks)
            mode = f"exact {list(picks)}"
        else:
            n_frames = plan.frame_count(st)
            extracted, _ = extract_smart_keyframes(mp4_path, out_dir, n_frames)
            mode = "smart"
        print(
            f"  [extract] {plan.skin_id}/{st}: {len(extracted)} keyframes "
            f"({mode}) -> {out_dir}",
            flush=True,
        )


def clamp_exports_tree(
    exports_dir: Path,
    *,
    low: int = 38,
    high: int = 204,
    gamma: float = 1.0,
) -> int:
    """Apply vectorized alpha clamping in-place across ``exports/<state>/*.png``.

    Args:
        exports_dir: Root containing per-state aligned RGBA PNGs.
        low: Alpha floor snapped to 0.
        high: Alpha ceiling snapped to 255.
        gamma: Mid-range ramp gamma.

    Returns:
        Number of PNG frames clamped.
    """
    lut = build_alpha_lut(low_threshold=low, high_threshold=high, gamma=gamma)
    count = 0
    for png in sorted(exports_dir.rglob("*.png")):
        clamp_image(png, png, lut, zero_rgb_when_transparent=True)
        count += 1
    return count


def mirror_exports_to_staged(
    exports_dir: Path,
    staged_sprites_dir: Path,
    *,
    states: tuple[str, ...],
) -> int:
    """Mirror clean undithered ``exports/<state>/*.png`` into ``staged/sprites/``.

    Preserves ``skin.json``, ``theme.css``, and ``voice/`` in ``work/staged/<skin>/``.

    Args:
        exports_dir: Source ``work/src_skin/<skin>/exports`` directory.
        staged_sprites_dir: Target ``work/staged/<skin>/sprites`` directory.
        states: State directory names to mirror.

    Returns:
        Total number of PNG frames copied.
    """
    copied = 0
    for st in states:
        src_st = exports_dir / st
        dst_st = staged_sprites_dir / st
        if not src_st.is_dir():
            raise FileNotFoundError(f"FAIL: Missing aligned state folder: {src_st}")
        dst_st.mkdir(parents=True, exist_ok=True)
        for old in dst_st.glob("*.png"):
            old.unlink()
        for png in sorted(src_st.glob("*.png")):
            shutil.copy2(png, dst_st / png.name)
            copied += 1
    return copied


def _run_subprocess(cmd: list[str], *, label: str, timeout_sec: float = 3600.0) -> None:
    print(f"  [{label}] {' '.join(cmd)}", flush=True)
    proc = subprocess.run(cmd, cwd=REPO_ROOT, check=False, timeout=timeout_sec)
    if proc.returncode != 0:
        raise RuntimeError(f"FAIL: {label} exited with code {proc.returncode}")


def _build_one_skin(plan: SkinPlan, config: BuildConfig) -> None:
    skin = plan.skin_id
    skin_root = config.work_root / "src_skin" / skin
    staged_root = config.work_root / "staged" / skin
    exports_dir = skin_root / "exports"
    py = sys.executable

    print(
        f"\n=== Building skin: {skin} ({len(plan.states)} states, {plan.total_frames} frames) ==="
    )

    # 1. Extract smart keyframes from green-screen videos
    if plan.states_to_extract:
        extract_skin_videos(plan, config)
    else:
        print(f"  [extract] {skin}: all {len(plan.states)} state(s) already cached.")

    # 2. Agnes two-pass B&W matting (mandatory alpha backbone)
    if plan.pending_matte_frames > 0 or config.force_matte:
        matte_cmd = [
            py,
            str(SKIN_TOOLS_DIR / "agnes_bw_matte.py"),
            skin,
            "--all-states",
            "--size",
            config.agnes_size,
            "--work-root",
            str(config.work_root),
        ]
        if not config.force_matte:
            matte_cmd.append("--skip-existing")
        _run_subprocess(matte_cmd, label="agnes-matte")
    else:
        print(f"  [matte  ] {skin}: all {plan.total_frames} alpha(s) already cached.")

    # 3. Per-State Frame-1 ECC auto-alignment + morphological global autocrop
    align_cmd = [
        py,
        str(SKIN_TOOLS_DIR / "align_frames.py"),
        "--skin",
        skin,
        "--src-dir",
        str(skin_root / "key_color" / "alphas"),
        "--output-dir",
        str(exports_dir),
        "--self-align",
        "--all-states",
        "--pad",
        str(config.pad),
        "--videos-dir",
        str(skin_root / "videos"),
        "--work-root",
        str(config.work_root),
    ]
    _run_subprocess(align_cmd, label="self-align")

    # 4. Vectorized alpha clamp (low=38, high=204, gamma=1.0)
    clamped = clamp_exports_tree(
        exports_dir, low=config.low, high=config.high, gamma=config.gamma
    )
    print(f"  [clamp  ] Clamped {clamped} frame(s) in {exports_dir}")

    # 5. Mirror clean undithered exports -> work/staged/<skin>/sprites/
    copied = mirror_exports_to_staged(
        exports_dir, staged_root / "sprites", states=plan.states
    )
    print(f"  [stage  ] Mirrored {copied} frame(s) -> {staged_root / 'sprites'}")

    # 6. Pack & verify .wgs via ephemeral normalize + 12-bit Bayer dither
    _pack_staged_skin(skin, config)


def _pack_staged_skin(skin: str, config: BuildConfig) -> None:
    staged_root = config.work_root / "staged" / skin
    py = sys.executable
    if config.skip_pack:
        print(f"  [pack   ] Skipped (--skip-pack). Staged ready at {staged_root}")
        return
    if not (staged_root / "skin.json").is_file():
        print(
            f"  [pack   ] NOTE: {staged_root / 'skin.json'} not found; "
            "skipping .wgs pack until skin metadata/voice are staged."
        )
        return
    wgs_out = REPO_ROOT / "assets" / "skins" / f"{skin}.wgs"
    _run_subprocess(
        [
            py,
            str(SKIN_TOOLS_DIR / "pack_wgs.py"),
            str(staged_root),
            str(wgs_out),
            "--preset",
            str(config.preset),
        ],
        label="pack-wgs",
    )
    _run_subprocess(
        [py, str(SKIN_TOOLS_DIR / "pack_wgs.py"), "--verify", str(wgs_out)],
        label="verify-wgs",
    )


@dataclass(frozen=True, slots=True)
class SkinScaleRow:
    """Frame dimensions and suggested config.default.json scales for one skin."""

    skin_id: str
    width: int
    height: int
    scale_compact: float
    scale_tall: float
    suggested_scale: float
    target_px: int


def _load_existing_skin_scales(config_path: Path) -> dict[str, float]:
    if not config_path.is_file():
        return {}
    try:
        raw = json.loads(config_path.read_text(encoding="utf-8-sig"))
    except (OSError, json.JSONDecodeError):
        return {}
    scales = raw.get("skin_scales") if isinstance(raw, dict) else None
    if not isinstance(scales, dict):
        return {}
    return {
        str(k): float(v)
        for k, v in scales.items()
        if isinstance(v, (int, float)) and not isinstance(v, bool) and v > 0
    }


def _sample_skin_frame_size(work_root: Path, skin_id: str) -> tuple[int, int] | None:
    candidates = [
        work_root / "staged" / skin_id / "sprites" / "idle" / "1.png",
        work_root / "src_skin" / skin_id / "exports" / "idle" / "1.png",
    ]
    for path in candidates:
        if path.is_file():
            with Image.open(path) as im:
                return (im.width, im.height)
    sprites_dir = work_root / "staged" / skin_id / "sprites"
    if sprites_dir.is_dir():
        for png in sorted(sprites_dir.rglob("*.png")):
            with Image.open(png) as im:
                return (im.width, im.height)
    return None


def compute_skin_scale_summary(
    work_root: Path,
    skin_ids: list[str],
    *,
    target_height: int | None = None,
    config_path: Path = REPO_ROOT / "config.default.json",
) -> tuple[list[SkinScaleRow], dict[str, float]]:
    """Compute height-normalized ``skin_scales`` suggestions for built skins.

    When ``target_height`` is omitted, skins whose existing ``config.default.json``
    scale renders at ``<= 280 px`` target ``200 px`` (compact desk pet) while tall
    or newly added skins target ``400 px``.

    Args:
        work_root: Path to the repository ``work/`` directory.
        skin_ids: Ordered list of built skin IDs.
        target_height: Optional uniform target rendered height in CSS pixels.
        config_path: Path to ``config.default.json`` for existing scale lookup.

    Returns:
        Tuple of ``(rows, merged_skin_scales_dict)``.
    """
    existing = _load_existing_skin_scales(config_path)
    rows: list[SkinScaleRow] = []
    suggested: dict[str, float] = dict(existing)

    for skin_id in skin_ids:
        dims = _sample_skin_frame_size(work_root, skin_id)
        if dims is None:
            continue
        width, height = dims
        if height <= 0:
            continue
        scale_compact = round(COMPACT_TARGET_HEIGHT_PX / height, 2)
        scale_tall = round(DEFAULT_TARGET_HEIGHT_PX / height, 2)
        if target_height is not None:
            target_px = target_height
        else:
            prev = existing.get(skin_id)
            target_px = (
                COMPACT_TARGET_HEIGHT_PX
                if prev is not None and (height * prev) <= 280.0
                else DEFAULT_TARGET_HEIGHT_PX
            )
        chosen = round(target_px / height, 2)
        suggested[skin_id] = chosen
        rows.append(
            SkinScaleRow(
                skin_id=skin_id,
                width=width,
                height=height,
                scale_compact=scale_compact,
                scale_tall=scale_tall,
                suggested_scale=chosen,
                target_px=target_px,
            )
        )
    return rows, suggested


def _print_skin_scale_summary(
    work_root: Path, skin_ids: list[str], *, target_height: int | None = None
) -> None:
    rows, merged = compute_skin_scale_summary(
        work_root, skin_ids, target_height=target_height
    )
    if not rows:
        return
    print("\n=== Skin Scale Summary (height-normalized) ===")
    print(
        f"  {'Skin':12s}  {'Canvas':>10s}  {'@200px':>6s}  {'@400px':>6s}  {'Suggested':>15s}"
    )
    for row in rows:
        canvas = f"{row.width}x{row.height}"
        rendered = round(row.height * row.suggested_scale)
        print(
            f"  {row.skin_id:12s}  {canvas:>10s}  {row.scale_compact:6.2f}  "
            f"{row.scale_tall:6.2f}  {row.suggested_scale:6.2f} (~{rendered}px)"
        )
    snippet = json.dumps({"skin_scales": merged}, indent=2)
    print("\nCopy-paste for config.default.json:")
    print(snippet)


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse optional CLI overrides (zero args runs the full pipeline).

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    parser = argparse.ArgumentParser(
        description=(
            "Zero-arg master pipeline: convert work/src_skin/<id>/videos/*.mp4 "
            "via Agnes B&W matting + Per-State F1 ECC auto-align + alpha clamp "
            "into work/staged/<id>/sprites/ and packed assets/skins/<id>.wgs."
        )
    )
    parser.add_argument(
        "--skin",
        action="append",
        help="Optional skin ID filter (repeatable; default: all video-backed skins).",
    )
    parser.add_argument(
        "--work-root",
        type=Path,
        default=REPO_ROOT / "work",
        help="Work directory root (default: work/).",
    )
    parser.add_argument(
        "--preset",
        type=Path,
        default=DEFAULT_PRESET,
        help=f"Bayer dither preset JSON (default: {DEFAULT_PRESET.name}).",
    )
    parser.add_argument("--size", choices=("1K", "2K"), default="1K")
    parser.add_argument("--pad", type=int, default=16)
    parser.add_argument("--force-extract", action="store_true")
    parser.add_argument("--force-matte", action="store_true")
    parser.add_argument(
        "--skip-pack",
        action="store_true",
        help="Stop after staging clean undithered sprites into work/staged/<id>/.",
    )
    parser.add_argument(
        "--target-height",
        type=int,
        default=None,
        help=(
            "Optional uniform rendered mascot height in CSS px for the end-of-build "
            "skin_scales summary (default: 200px compact / 400px tall)."
        ),
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print discovered skins and exact pending Agnes API calls without running.",
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    """Execute the zero-arg video-to-skin master pipeline.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (``0`` on success).
    """
    args = parse_args(argv)
    config = BuildConfig(
        work_root=args.work_root.resolve(),
        preset=args.preset.resolve(),
        agnes_size=args.size,
        pad=args.pad,
        force_extract=args.force_extract,
        force_matte=args.force_matte,
        skip_pack=args.skip_pack,
        dry_run=args.dry_run,
        target_height=args.target_height,
    )
    if args.skin:
        skins, staged_only = _discover_requested_skins(config.work_root, args.skin)
    else:
        src_skin_dir = config.work_root / "src_skin"
        skins = discover_video_skins(config.work_root) if src_skin_dir.is_dir() else []
        staged_only = discover_staged_only_skins(config.work_root, exclude=set(skins))

    if not skins and not staged_only:
        print("No video-backed or staged skins found under work/. Nothing to do.")
        return 0

    plans = [plan_skin_build(s, config) for s in skins]
    if plans:
        total_calls = sum(p.pending_api_calls for p in plans)
        print(f"Discovered {len(plans)} video-backed skin(s): {', '.join(skins)}")
        for p in plans:
            print(
                f"  - {p.skin_id:12s}: {len(p.states)} states, {p.total_frames} frames | "
                f"extract={len(p.states_to_extract)} state(s) | "
                f"Agnes pending={p.pending_matte_frames}f ({p.pending_api_calls} calls, "
                f"${AGNES_COST_PER_CALL_USD:.2f} free @ {config.agnes_size})"
            )
        print(
            f"Total pending Agnes API calls: {total_calls} "
            f"(${AGNES_COST_PER_CALL_USD:.2f} free @ {config.agnes_size})"
        )
    if staged_only:
        print(
            f"Discovered {len(staged_only)} staged-only skin(s) (pack only): "
            f"{', '.join(staged_only)}"
        )

    if config.dry_run:
        print("DRY RUN: No files modified and zero API calls issued.")
        return 0

    for plan in plans:
        _build_one_skin(plan, config)
    for skin in staged_only:
        print(f"\n=== Packing staged-only skin: {skin} ===")
        _pack_staged_skin(skin, config)
    built_ids = [p.skin_id for p in plans] + list(staged_only)
    _print_skin_scale_summary(
        config.work_root, built_ids, target_height=config.target_height
    )
    total_built = len(built_ids)
    print(f"\nPASS: Completed skin pipeline for {total_built} skin(s).")
    return 0


if __name__ == "__main__":
    try:
        exit_code = main()
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1) from exc
    raise SystemExit(exit_code)
