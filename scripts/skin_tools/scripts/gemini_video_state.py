#!/usr/bin/env python3
"""Generate green-screen per-state clips via Gemini Omni 1.2 Flash and extract frames."""

__all__ = [
    "API_VERSION",
    "COST_PER_SEC",
    "EXTRACTED_STAMP_NAME",
    "MODEL_ID",
    "STATE_SPECS",
    "build_state_prompt",
    "extract_exact_keyframes",
    "extract_smart_keyframes",
    "load_gemini_api_key",
    "main",
    "parse_args",
    "probe_video",
    "select_smart_keyframe_indices",
]

import argparse
import base64
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

import cv2
import numpy as np

MODEL_ID = "gemini-omni-1.2-flash"
API_VERSION = "v1beta"
COST_PER_SEC = {"360p": 0.023, "720p": 0.070, "1080p": 0.104}
EXTRACTED_STAMP_NAME = ".extracted_frames.json"

# Positive-only state prompts: avoid negative words that trigger diffusion tokens.
STATE_SPECS: dict[str, dict[str, Any]] = {
    "idle": {
        "frames": 6,
        "duration_s": 4,
        "motion": (
            "Seamless looping calm idle animation. Eyes remain wide open, alert, and "
            "locked forward on every frame. Subtle calm breathing chest and shoulder "
            "rise-and-fall, gentle head micro-sway, and slight natural sway of hair "
            "strands and hanging details."
        ),
    },
    "blink": {
        "frames": 3,
        "duration_s": 3,
        "motion": (
            "Clean quick eye-blink cycle: opens wide, closes eyelids smoothly halfway "
            "then fully closed at mid-clip, and returns cleanly to wide open at the "
            "final frame while head, body, and arms stay completely steady."
        ),
    },
    "sniff": {
        "frames": 4,
        "duration_s": 3,
        "motion": (
            "Inquisitive sniffing motion: slight forward lean, subtle curious head "
            "tilt, gentle nose lift and twitch, then smooth return to neutral baseline "
            "pose. Eyes remain wide open and attentive."
        ),
    },
    "smug": {
        "frames": 5,
        "duration_s": 3,
        "motion": (
            "Confident smug expression build: raised eyebrow, half-lidded knowing eyes, "
            "confident grin, slight tilted chin, then smooth return to neutral baseline "
            "pose."
        ),
    },
    "thinking": {
        "frames": 4,
        "duration_s": 4,
        "motion": (
            "Contemplative thinking loop: eyes shift thoughtfully upward and "
            "side-to-side, subtle head tilt, gentle pondering hand or finger gesture "
            "if anatomically natural, returning cleanly to neutral baseline pose."
        ),
    },
    "casting": {
        "frames": 6,
        "duration_s": 4,
        "motion": (
            "Active spell-casting or energy-channeling sequence: crisp gesture wind-up, "
            "projecting bright cel-shaded energy/sparkles from hands or chest accents, "
            "holding release peak, and settling cleanly back to baseline."
        ),
    },
    "fixed": {
        "frames": 5,
        "duration_s": 3,
        "motion": (
            "Task-complete celebration confirmation: crisp confident nod or snap "
            "gesture, brief cel-shaded sparkle accent burst, proud upright posture, "
            "and smooth settle back to baseline."
        ),
    },
    "drag": {
        "frames": 2,
        "duration_s": 3,
        "motion": (
            "Picked-up and gently dangling pendulum sway: character suspended from "
            "above with hair, arms, and hanging cables swaying softly left-to-right "
            "under gravity, returning smoothly to center."
        ),
    },
}


def _atomic_write_bytes(path: Path, data: bytes) -> None:
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="wb",
            dir=path.parent,
            prefix=f".{path.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp:
            tmp.write(data)
            tmp_path = Path(tmp.name)
        os.replace(tmp_path, path)
    except BaseException:
        if tmp_path is not None:
            tmp_path.unlink(missing_ok=True)
        raise


def load_gemini_api_key(work_root: Path) -> str:
    """Load ``GEMINI_API_KEY`` strictly from ``work_root/.env`` (never ``os.environ``).

    Args:
        work_root: Base ``work/`` directory containing the ``.env`` file.

    Returns:
        Non-empty API key string.

    Raises:
        FileNotFoundError: If ``work_root/.env`` is missing.
        ValueError: If ``GEMINI_API_KEY`` is missing or empty in ``.env``.
    """
    env_path = work_root / ".env"
    if not env_path.is_file():
        raise FileNotFoundError(
            f"FAIL: {env_path} not found (keys are loaded strictly from work/.env)."
        )
    for raw_line in env_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("export "):
            line = line[len("export ") :].strip()
        if "=" not in line:
            continue
        key, val = line.split("=", 1)
        if key.strip() == "GEMINI_API_KEY":
            cleaned = val.strip().strip('"').strip("'")
            if cleaned:
                return cleaned
    raise ValueError(f"FAIL: GEMINI_API_KEY missing or empty in {env_path}.")


def build_state_prompt(
    state: str, duration_s: int, *, motion_override: str | None = None
) -> str:
    """Build the looping green-screen video generation prompt for a state.

    Args:
        state: Canonical animation state name.
        duration_s: Clip duration in seconds.
        motion_override: Optional custom motion clause.

    Returns:
        Full prompt string for Gemini Omni.
    """
    spec = STATE_SPECS[state]
    motion = motion_override if motion_override is not None else spec["motion"]
    return (
        f"Seamless {duration_s}-second looping animation of this exact 2D cel-shaded "
        "character on a flat, uniform solid bright green (#00FF00) background. Use "
        "this image as both the starting frame and the final frame. Locked static "
        f"camera with zero camera movement, zero zoom, and zero pan. {motion} "
        "Preserve exact 2D cel-shaded dark ink outlines, flat cel colors, proportions, "
        "all limbs and details, and clean uniform bright green (#00FF00) background "
        "with zero green light spill onto the character."
    )


def probe_video(mp4_path: Path) -> dict[str, Any]:
    """Probe primary video stream metadata via ``ffprobe``.

    Args:
        mp4_path: Path to the MP4 clip.

    Returns:
        Stream metadata dictionary reported by ``ffprobe``.

    Raises:
        RuntimeError: If no video stream is found.
    """
    cmd = [
        "ffprobe",
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-count_frames",
        "-show_entries",
        "stream=width,height,r_frame_rate,avg_frame_rate,nb_frames,nb_read_frames,duration",
        "-of",
        "json",
        str(mp4_path),
    ]
    res = subprocess.run(cmd, capture_output=True, text=True, check=True, timeout=60)
    streams = json.loads(res.stdout).get("streams") or []
    if not streams:
        raise RuntimeError(f"FAIL: ffprobe found no video stream in {mp4_path}")
    return streams[0]


def _select_climax_and_buckets(
    sharpness: np.ndarray,
    action_delta: np.ndarray,
    cum_norm: np.ndarray,
    *,
    num_frames: int,
) -> tuple[list[int], int]:
    total = len(sharpness)
    if total == 0:
        raise RuntimeError("FAIL: Video contains 0 decodable frames.")
    if num_frames == 1:
        return [0], 0

    lo = max(1, round(total * 0.10))
    hi = min(total - 2, round(total * 0.85))
    if lo >= hi:
        lo, hi = 1, max(1, total - 1)

    window_indices = np.arange(lo, hi + 1)
    k_top = min(len(window_indices), max(3, round(len(window_indices) * 0.15)))
    top_order = np.argsort(action_delta[window_indices])[::-1][:k_top]
    climax_candidates = window_indices[top_order]
    climax_idx = int(climax_candidates[int(np.argmax(sharpness[climax_candidates]))])

    if num_frames == 2:
        return sorted({0, climax_idx}), climax_idx

    targets = [k / num_frames for k in range(1, num_frames)]
    climax_pos = float(cum_norm[climax_idx])
    climax_slot = int(np.argmin([abs(t - climax_pos) for t in targets]))
    half_w = 0.28 / num_frames
    chosen: set[int] = {0, climax_idx}
    max_search = max(1, total - 2)

    for slot_i, tgt in enumerate(targets):
        if slot_i == climax_slot:
            continue
        lo_c, hi_c = tgt - half_w, tgt + half_w
        cands = [
            i
            for i in range(1, max_search + 1)
            if lo_c <= cum_norm[i] <= hi_c and i not in chosen
        ]
        if not cands:
            order = np.argsort(np.abs(cum_norm[1 : max_search + 1] - tgt)) + 1
            cands = [int(i) for i in order if int(i) not in chosen][:3]
        if not cands:
            raise RuntimeError(
                f"FAIL: Unable to pick {num_frames} unique frames from "
                f"{total}-frame video."
            )
        chosen.add(int(max(cands, key=lambda idx: float(sharpness[idx]))))

    return sorted(chosen), climax_idx


def _scan_video_metrics(mp4_path: Path) -> tuple[np.ndarray, np.ndarray]:
    cap = cv2.VideoCapture(str(mp4_path))
    if not cap.isOpened():
        raise RuntimeError(f"FAIL: cv2.VideoCapture could not open {mp4_path}")

    sharpness_list: list[float] = []
    small_list: list[np.ndarray] = []
    try:
        while True:
            ret, frame = cap.read()
            if not ret:
                break
            gray = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
            sharpness_list.append(float(cv2.Laplacian(gray, cv2.CV_64F).var()))
            small = cv2.resize(frame, (180, 320), interpolation=cv2.INTER_AREA).astype(
                np.float32
            )
            small_list.append(small)
    finally:
        cap.release()

    if not sharpness_list:
        raise RuntimeError(f"FAIL: Video contains 0 decodable frames: {mp4_path}")
    return np.asarray(sharpness_list, dtype=np.float64), np.stack(small_list, axis=0)


def _write_selected_frames(
    mp4_path: Path,
    out_dir: Path,
    selected_indices: list[int],
    *,
    climax_idx: int,
    metrics: tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray],
) -> tuple[list[Path], list[dict[str, Any]]]:
    sharpness, action_delta, cum_norm, smalls = metrics
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    selected_set = set(selected_indices)
    cap = cv2.VideoCapture(str(mp4_path))
    if not cap.isOpened():
        raise RuntimeError(f"FAIL: cv2.VideoCapture could not reopen {mp4_path}")

    extracted: list[Path] = []
    selected_meta: list[dict[str, Any]] = []
    prev_selected_idx: int | None = None
    slot = 0
    idx = 0
    try:
        while True:
            ret, frame = cap.read()
            if not ret:
                break
            if idx in selected_set:
                slot += 1
                out_path = out_dir / f"f{slot}.png"
                if not cv2.imwrite(str(out_path), frame):
                    raise RuntimeError(f"FAIL: cv2.imwrite failed writing {out_path}")
                prev_diff = (
                    0.0
                    if prev_selected_idx is None
                    else float(np.mean(np.abs(smalls[idx] - smalls[prev_selected_idx])))
                )
                prev_selected_idx = idx
                extracted.append(out_path)
                selected_meta.append(
                    {
                        "slot": slot,
                        "frame_idx": idx,
                        "sharpness": round(float(sharpness[idx]), 2),
                        "action_delta": round(float(action_delta[idx]), 2),
                        "cum_motion": round(float(cum_norm[idx]), 3),
                        "prev_step_diff": round(prev_diff, 2),
                        "is_climax": idx == climax_idx,
                    }
                )
            idx += 1
    finally:
        cap.release()
    return extracted, selected_meta


def _write_extract_stamp(out_dir: Path, indices: list[int]) -> None:
    stamp_path = out_dir / EXTRACTED_STAMP_NAME
    stamp_path.write_text(
        json.dumps({"indices": [int(i) for i in indices]}, indent=2) + "\n",
        encoding="utf-8",
    )


def _compute_video_selection(
    mp4_path: Path, num_frames: int
) -> tuple[list[int], int, tuple[np.ndarray, np.ndarray, np.ndarray, np.ndarray]]:
    if num_frames < 1:
        raise ValueError(f"FAIL: num_frames must be >= 1 (got {num_frames})")
    sharpness, smalls = _scan_video_metrics(mp4_path)
    action_delta = np.mean(np.abs(smalls - smalls[0]), axis=(1, 2, 3))
    step_motion = np.zeros(len(sharpness), dtype=np.float64)
    if len(sharpness) > 1:
        step_motion[1:] = np.mean(np.abs(smalls[1:] - smalls[:-1]), axis=(1, 2, 3))
    cum_motion = np.cumsum(step_motion)
    cum_norm = cum_motion / max(float(cum_motion[-1]), 1e-6)
    selected_indices, climax_idx = _select_climax_and_buckets(
        sharpness, action_delta, cum_norm, num_frames=num_frames
    )
    return selected_indices, climax_idx, (sharpness, action_delta, cum_norm, smalls)


def select_smart_keyframe_indices(
    mp4_path: Path,
    num_frames: int,
) -> tuple[list[int], int]:
    """Compute smart-selected 0-based frame indices without writing PNGs.

    Args:
        mp4_path: Source MP4 video path.
        num_frames: Number of keyframes to select (must be >= 1).

    Returns:
        Tuple of ``(selected_indices, climax_idx)``.

    Raises:
        ValueError: If ``num_frames`` is less than 1.
        RuntimeError: If decoding fails.
    """
    selected_indices, climax_idx, _ = _compute_video_selection(mp4_path, num_frames)
    return selected_indices, climax_idx


def _capture_video_frames(mp4_path: Path, needed: set[int]) -> dict[int, np.ndarray]:
    captured: dict[int, np.ndarray] = {}
    cap = cv2.VideoCapture(str(mp4_path))
    if not cap.isOpened():
        raise RuntimeError(f"FAIL: cv2.VideoCapture could not open {mp4_path}")
    idx = 0
    try:
        while True:
            ok, frame = cap.read()
            if not ok:
                break
            if idx in needed:
                captured[idx] = frame.copy()
            idx += 1
    finally:
        cap.release()

    missing = [i for i in sorted(needed) if i not in captured]
    if missing:
        raise RuntimeError(
            f"FAIL: Frame index(es) {missing} out of range for {mp4_path} "
            f"(total frames: {idx})"
        )
    return captured


def extract_exact_keyframes(
    mp4_path: Path,
    out_dir: Path,
    frame_indices: list[int] | tuple[int, ...],
) -> list[Path]:
    """Extract exact 0-based frame indices from a video in playback order.

    Supports arbitrary ordering (including repeated indices for ping-pong loops).
    Writes ``f1.png .. fN.png`` and ``.extracted_frames.json`` inside ``out_dir``.

    Args:
        mp4_path: Source MP4 video path.
        out_dir: Output directory for ``f1.png .. fN.png``.
        frame_indices: Ordered 0-based frame indices to extract.

    Returns:
        List of written PNG paths in playback order.

    Raises:
        ValueError: If ``frame_indices`` is empty or contains negative indices.
        RuntimeError: If decoding fails or any index exceeds video length.
    """
    indices = [int(i) for i in frame_indices]
    if not indices:
        raise ValueError("FAIL: frame_indices must be non-empty.")
    if any(i < 0 for i in indices):
        raise ValueError(f"FAIL: frame_indices must be >= 0 (got {indices})")

    captured = _capture_video_frames(mp4_path, set(indices))
    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)

    extracted: list[Path] = []
    for slot, fidx in enumerate(indices, start=1):
        out_path = out_dir / f"f{slot}.png"
        if not cv2.imwrite(str(out_path), captured[fidx]):
            raise RuntimeError(f"FAIL: cv2.imwrite failed writing {out_path}")
        extracted.append(out_path)

    _write_extract_stamp(out_dir, indices)
    return extracted


def extract_smart_keyframes(
    mp4_path: Path,
    out_dir: Path,
    num_frames: int,
) -> tuple[list[Path], list[dict[str, Any]]]:
    """Select sharp, motion-distributed keyframes from a video and save PNGs.

    Args:
        mp4_path: Source MP4 video path.
        out_dir: Output directory for ``f1.png .. fN.png``.
        num_frames: Number of keyframes to extract (must be >= 1).

    Returns:
        Tuple of ``(extracted_paths, selected_frame_metadata)``.

    Raises:
        ValueError: If ``num_frames`` is less than 1.
        RuntimeError: If decoding fails or extracted count differs from requested.
    """
    selected_indices, climax_idx, metrics = _compute_video_selection(
        mp4_path, num_frames
    )
    extracted, selected_meta = _write_selected_frames(
        mp4_path,
        out_dir,
        selected_indices,
        climax_idx=climax_idx,
        metrics=metrics,
    )
    if len(extracted) != num_frames:
        raise RuntimeError(
            f"FAIL: Expected {num_frames} extracted frames, got {len(extracted)} "
            f"in {out_dir}"
        )
    _write_extract_stamp(out_dir, selected_indices)
    return extracted, selected_meta


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    """Parse CLI arguments for state video generation and keyframe extraction.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Parsed argument namespace.
    """
    default_work_root = Path(__file__).resolve().parents[3] / "work"
    parser = argparse.ArgumentParser(
        description=(
            "Generate 720p green-screen state video(s) via Gemini Omni 1.2 Flash "
            "and extract frames."
        )
    )
    parser.add_argument(
        "skin_id", help="Skin identifier under work/src_skin/<skin_id>/"
    )
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument(
        "--state", choices=tuple(STATE_SPECS.keys()), help="Single state to generate"
    )
    group.add_argument(
        "--all-states", action="store_true", help="Generate all 8 canonical states"
    )
    parser.add_argument(
        "--resolution",
        choices=("360p", "720p", "1080p"),
        default="720p",
        help="Video resolution (default: 720p)",
    )
    parser.add_argument(
        "--duration",
        type=int,
        help="Override clip duration in seconds (3..10 for keyframe loop)",
    )
    parser.add_argument(
        "--frames",
        type=int,
        help="Override number of extracted keyframes (must be >= 1)",
    )
    parser.add_argument(
        "--reextract-only",
        action="store_true",
        help="Skip Gemini API and re-extract smart keyframes locally ($0)",
    )
    parser.add_argument(
        "--motion",
        default=None,
        help="Override motion description for a single --state",
    )
    parser.add_argument(
        "--aspect-ratio", default="9:16", help="Aspect ratio (default: 9:16)"
    )
    parser.add_argument("--work-root", type=Path, default=default_work_root)
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Print confirmation details without calling API",
    )
    return parser.parse_args(argv)


def _upsert_video_states_meta(
    meta_path: Path, new_results: list[dict[str, Any]]
) -> list[dict[str, Any]]:
    existing_by_state: dict[str, dict[str, Any]] = {}
    order: list[str] = []
    if meta_path.is_file():
        try:
            loaded = json.loads(meta_path.read_text(encoding="utf-8"))
            if isinstance(loaded, list):
                for item in loaded:
                    st = item.get("state") if isinstance(item, dict) else None
                    if st:
                        if st not in existing_by_state:
                            order.append(st)
                        existing_by_state[st] = item
        except json.JSONDecodeError as exc:
            print(f"WARN: Ignoring malformed {meta_path}: {exc}", file=sys.stderr)
    for item in new_results:
        st = item["state"]
        if st not in existing_by_state:
            order.append(st)
        existing_by_state[st] = item
    merged = [existing_by_state[st] for st in order]
    meta_path.parent.mkdir(parents=True, exist_ok=True)
    _atomic_write_bytes(meta_path, json.dumps(merged, indent=2).encode("utf-8"))
    return merged


def _format_frame_summary(selected_meta: list[dict[str, Any]]) -> tuple[int, str]:
    climax_entry = next((m for m in selected_meta if m["is_climax"]), selected_meta[0])
    idx_summary = ", ".join(
        f"f{m['slot']}=#{m['frame_idx']}"
        f"(s={m['sharpness']:.0f},d={m['action_delta']:.1f}"
        f"{'*' if m['is_climax'] else ''})"
        for m in selected_meta
    )
    return climax_entry["frame_idx"], idx_summary


def _build_jobs(
    skin_root: Path, args: argparse.Namespace
) -> tuple[list[dict[str, Any]], float]:
    states = list(STATE_SPECS.keys()) if args.all_states else [args.state]
    jobs: list[dict[str, Any]] = []
    total_cost = 0.0
    for st in states:
        dur = (
            args.duration
            if args.duration is not None
            else STATE_SPECS[st]["duration_s"]
        )
        n_frames = args.frames if args.frames is not None else STATE_SPECS[st]["frames"]
        est = (
            0.0
            if args.reextract_only
            else round(dur * COST_PER_SEC[args.resolution], 3)
        )
        total_cost += est
        jobs.append(
            {
                "state": st,
                "frames": n_frames,
                "duration_s": dur,
                "est_cost_usd": est,
                "video_out": str(skin_root / "videos" / f"{st}_green.mp4"),
                "frames_out": str(skin_root / "key_color" / "green" / st),
                "prompt": build_state_prompt(st, dur, motion_override=args.motion),
            }
        )
    return jobs, total_cost


def _run_reextract(jobs: list[dict[str, Any]]) -> list[dict[str, Any]]:
    results: list[dict[str, Any]] = []
    for job in jobs:
        st = job["state"]
        mp4_path = Path(job["video_out"])
        if not mp4_path.is_file():
            raise FileNotFoundError(
                f"FAIL: Video not found for --reextract-only: {mp4_path}"
            )
        stream = probe_video(mp4_path)
        total_frames = int(stream.get("nb_read_frames") or stream.get("nb_frames") or 0)
        extracted, selected_meta = extract_smart_keyframes(
            mp4_path, Path(job["frames_out"]), job["frames"]
        )
        climax_frame, idx_summary = _format_frame_summary(selected_meta)
        results.append(
            {
                "state": st,
                "interaction_id": None,
                "elapsed_ms": 0,
                "stream": stream,
                "selected_frames": selected_meta,
                "extracted_frames": [str(p) for p in extracted],
            }
        )
        print(
            f"PASS: [{st}] Re-extracted {len(extracted)} smart keyframes from "
            f"{mp4_path.name} ({total_frames}f, climax=#{climax_frame}): {idx_summary}"
        )
    return results


def _run_generate(
    api_key: str,
    master_green: Path,
    jobs: list[dict[str, Any]],
    *,
    args: argparse.Namespace,
) -> list[dict[str, Any]]:
    from google import genai
    from google.genai import types

    b64 = base64.b64encode(master_green.read_bytes()).decode("utf-8")
    client = genai.Client(
        api_key=api_key,
        http_options=types.HttpOptions(timeout=600_000, api_version=API_VERSION),
    )

    results: list[dict[str, Any]] = []
    for job in jobs:
        st = job["state"]
        mp4_path = Path(job["video_out"])
        mp4_path.parent.mkdir(parents=True, exist_ok=True)
        print(
            f"[{st}] Generating {job['duration_s']}s {args.resolution} "
            "green-screen clip...",
            flush=True,
        )
        t0 = time.perf_counter()
        res = client.interactions.create(
            model=MODEL_ID,
            input=[
                {"type": "image", "data": b64, "mime_type": "image/png"},
                {"type": "image", "data": b64, "mime_type": "image/png"},
                {"type": "text", "text": job["prompt"]},
            ],
            response_format={
                "type": "video",
                "aspect_ratio": args.aspect_ratio,
                "duration": f"{job['duration_s']}s",
                "resolution": args.resolution,
            },
        )
        elapsed_ms = round((time.perf_counter() - t0) * 1000)

        v_obj = getattr(res, "output_video", None)
        v_data = getattr(v_obj, "data", None) if v_obj is not None else None
        if not v_data:
            raise RuntimeError(
                f"FAIL: [{st}] {MODEL_ID} returned no output_video.data "
                f"(id={getattr(res, 'id', None)})"
            )
        _atomic_write_bytes(mp4_path, base64.b64decode(v_data))
        stream = probe_video(mp4_path)
        total_frames = int(stream.get("nb_read_frames") or stream.get("nb_frames") or 0)
        extracted, selected_meta = extract_smart_keyframes(
            mp4_path, Path(job["frames_out"]), job["frames"]
        )
        climax_frame, idx_summary = _format_frame_summary(selected_meta)
        results.append(
            {
                "state": st,
                "interaction_id": getattr(res, "id", None),
                "elapsed_ms": elapsed_ms,
                "stream": stream,
                "selected_frames": selected_meta,
                "extracted_frames": [str(p) for p in extracted],
            }
        )
        print(
            f"PASS: [{st}] {mp4_path.name} ({stream['width']}x{stream['height']}, "
            f"{total_frames}f) -> {len(extracted)} PNGs in {elapsed_ms / 1000:.1f}s "
            f"| climax=#{climax_frame}: {idx_summary}"
        )
    return results


def main(argv: list[str] | None = None) -> int:
    """Generate green-screen state clips or re-extract smart keyframes.

    Args:
        argv: Optional argument list overriding ``sys.argv``.

    Returns:
        Process exit code (0 on success).
    """
    args = parse_args(argv)
    work_root = args.work_root.resolve()
    skin_root = work_root / "src_skin" / args.skin_id
    master_green = skin_root / "masters" / "master_green.png"
    if not args.reextract_only and not master_green.is_file():
        raise FileNotFoundError(
            f"FAIL: Approved green master not found: {master_green}"
        )
    if args.frames is not None and args.frames < 1:
        raise ValueError(f"FAIL: --frames must be >= 1 (got {args.frames})")
    if args.motion is not None and args.all_states:
        raise ValueError(
            "FAIL: --motion cannot be combined with --all-states; pass a single --state."
        )
    if args.duration is not None and not (3 <= args.duration <= 10):
        raise ValueError(
            f"FAIL: Keyframe loop duration must be 3..10s (got {args.duration})"
        )

    jobs, total_cost = _build_jobs(skin_root, args)
    if args.dry_run:
        print(
            json.dumps(
                {
                    "dry_run": True,
                    "reextract_only": args.reextract_only,
                    "model": None if args.reextract_only else MODEL_ID,
                    "api_version": None if args.reextract_only else API_VERSION,
                    "resolution": args.resolution,
                    "aspect_ratio": args.aspect_ratio,
                    "call_count": 0 if args.reextract_only else len(jobs),
                    "estimated_total_cost_usd": round(total_cost, 3),
                    "master_input": None if args.reextract_only else str(master_green),
                    "jobs": jobs,
                },
                indent=2,
            )
        )
        return 0

    meta_path = skin_root / "videos" / "video_states_meta.json"
    if args.reextract_only:
        results = _run_reextract(jobs)
    else:
        api_key = load_gemini_api_key(work_root)
        results = _run_generate(api_key, master_green, jobs, args=args)
    _upsert_video_states_meta(meta_path, results)
    return 0


if __name__ == "__main__":
    try:
        exit_code = main()
    except Exception as exc:
        print(str(exc), file=sys.stderr)
        raise SystemExit(1) from exc
    raise SystemExit(exit_code)
