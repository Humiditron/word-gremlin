######################################################
#||                                                ||#
#||  File:       _skin_common.py                   ||#
#||  Abstract:   Shared skin pipeline utilities.   ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Shared utilities for Word Gremlin skin pipeline scripts."""

__all__ = [
    "FRAME_PICKS_FILENAME",
    "STATE_ORDER",
    "atomic_write_bytes",
    "atomic_write_text",
    "load_agnes_api_key",
    "load_env_key",
    "load_gemini_api_key",
    "natural_frame_key",
    "resolve_state_frame_counts",
    "resolve_states",
    "rgba_to_gif_frame",
]

import os
import re
import sys
import tempfile
from pathlib import Path
from typing import TYPE_CHECKING, Any

import numpy as np
from pydantic import BaseModel, ConfigDict, Field

if TYPE_CHECKING:
    from collections.abc import Mapping

    from PIL import Image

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
FRAME_PICKS_FILENAME = "frame_picks.json"
_NUM_RE = re.compile(r"(\d+)")


def atomic_write_bytes(path: Path, data: bytes) -> None:
    """Write raw bytes atomically via a sibling temporary file.

    Args:
        path: Destination file path.
        data: Raw byte payload to write.
    """
    path.parent.mkdir(parents=True, exist_ok=True)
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


def atomic_write_text(
    path: Path,
    content: str,
    *,
    newline: str | None = "\n",
) -> None:
    """Write UTF-8 text atomically via a sibling temporary file.

    Args:
        path: Destination file path.
        content: Text content to write.
        newline: Line ending translation mode matching ``io.TextIOWrapper``.
    """
    if newline is None:
        normalized = content.replace("\n", os.linesep)
    elif newline == "":
        normalized = content
    else:
        normalized = content.replace("\n", newline)
    atomic_write_bytes(path, normalized.encode("utf-8"))


def natural_frame_key(path: Path) -> tuple[int, str]:
    """Sort frame filenames numerically when digits are present.

    Args:
        path: Frame file path.

    Returns:
        Sort key tuple ``(numeric_prefix, filename)``.
    """
    match = _NUM_RE.search(path.stem)
    if match:
        return (int(match.group(1)), path.name)
    return (sys.maxsize, path.name)


def resolve_states(
    source_dir: Path,
    states_arg: list[str] | None,
    *,
    all_states: bool,
) -> list[str]:
    """Resolve ordered animation state names from CLI flags or directory scan.

    Args:
        source_dir: Directory containing per-state frame subdirectories.
        states_arg: Optional repeatable ``--state`` CLI values (comma-separated).
        all_states: If ``True``, discover all subdirectories under ``source_dir``.

    Returns:
        Deduplicated, ordered list of state directory names.

    Raises:
        FileNotFoundError: If ``all_states`` is ``True`` and no subdirectories exist.
        ValueError: If neither ``all_states`` nor valid ``states_arg`` values are given.
    """
    if all_states:
        found = sorted(p.name for p in source_dir.iterdir() if p.is_dir())
        if not found:
            raise FileNotFoundError(
                f"FAIL: No state subdirectories found in {source_dir}"
            )
        return found

    if not states_arg:
        raise ValueError("FAIL: Specify at least one --state or pass --all-states.")

    resolved: list[str] = []
    for entry in states_arg:
        for item in entry.split(","):
            name = item.strip()
            if name and name not in resolved:
                resolved.append(name)
    if not resolved:
        raise ValueError("FAIL: No valid state names parsed from --state.")
    return resolved


def load_env_key(work_root: Path, key_name: str) -> str:
    """Load a required API key strictly from ``work_root/.env`` (never ``os.environ``).

    Args:
        work_root: Base ``work/`` directory containing the ``.env`` file.
        key_name: Exact key name to read (for example ``GEMINI_API_KEY``).

    Returns:
        Non-empty secret string.

    Raises:
        FileNotFoundError: If ``work_root/.env`` is missing.
        ValueError: If ``key_name`` is missing or empty in ``.env``.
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
        if key.strip() == key_name:
            cleaned = val.strip().strip('"').strip("'").strip()
            if cleaned:
                return cleaned

    raise ValueError(f"FAIL: {key_name} missing or empty in {env_path}.")


def load_gemini_api_key(work_root: Path) -> str:
    """Load ``GEMINI_API_KEY`` strictly from ``work_root/.env`` (never ``os.environ``).

    Args:
        work_root: Base ``work/`` directory containing the ``.env`` file.

    Returns:
        Non-empty Gemini API key string.
    """
    return load_env_key(work_root, "GEMINI_API_KEY")


def load_agnes_api_key(work_root: Path) -> str:
    """Load ``AGNES_API_KEY`` strictly from ``work_root/.env`` (never ``os.environ``).

    Args:
        work_root: Base ``work/`` directory containing the ``.env`` file.

    Returns:
        Non-empty Agnes API key string.
    """
    return load_env_key(work_root, "AGNES_API_KEY")


def rgba_to_gif_frame(
    frame: Image.Image,
    *,
    alpha_threshold: int = 128,
    transparent_index: int = 0,
) -> Image.Image:
    """Quantize an RGBA image to 255 colors with a reserved transparent palette slot.

    Args:
        frame: Source PIL image (converted to RGBA).
        alpha_threshold: Pixels with alpha strictly below this value become transparent.
        transparent_index: Palette index reserved for transparency (``0`` or ``255``).

    Returns:
        Palette-mode PIL image with ``info["transparency"]`` set.

    Raises:
        ValueError: If ``transparent_index`` is not ``0`` or ``255`` or palette extraction fails.
    """
    if transparent_index not in (0, 255):
        raise ValueError(
            f"transparent_index must be 0 or 255, got {transparent_index}."
        )

    from PIL import Image as PilImage

    arr = np.asarray(frame.convert("RGBA"), dtype=np.uint8)
    transparent_mask = arr[..., 3] < alpha_threshold

    quantized = PilImage.fromarray(arr[..., :3], mode="RGB").quantize(
        colors=255,
        method=PilImage.Quantize.MEDIANCUT,
        dither=PilImage.Dither.NONE,
    )
    pal_data = quantized.getpalette()
    if pal_data is None:
        raise ValueError("Failed to extract RGB palette from quantized GIF frame.")

    idx_arr = np.asarray(quantized, dtype=np.uint8).copy()
    if transparent_index == 0:
        idx_arr = idx_arr + 1
        idx_arr[transparent_mask] = 0
        full_pal = [0, 0, 0, *(int(v) for v in pal_data[: 255 * 3])]
        full_pal.extend([0] * (256 * 3 - len(full_pal)))
    else:
        idx_arr[transparent_mask] = 255
        full_pal = [int(v) for v in pal_data[: 256 * 3]]
        if len(full_pal) < 256 * 3:
            full_pal.extend([0] * (256 * 3 - len(full_pal)))
        full_pal[255 * 3 : 255 * 3 + 3] = [0, 0, 0]

    out = PilImage.fromarray(idx_arr, mode="P")
    out.putpalette(full_pal)
    out.info["transparency"] = transparent_index
    return out


class _StagedSkinManifest(BaseModel):
    model_config = ConfigDict(extra="allow")
    states: dict[str, object] = Field(default_factory=dict)


def resolve_state_frame_counts(
    skin_id: str,
    work_root: Path,
    states: tuple[str, ...],
    *,
    state_specs: Mapping[str, Mapping[str, Any]],
) -> dict[str, int]:
    """Resolve per-state frame counts from ``work/staged/<id>/skin.json`` or defaults.

    Args:
        skin_id: Skin folder name under ``work/src_skin/``.
        work_root: Path to the repository ``work/`` directory.
        states: Discovered state names.
        state_specs: Canonical per-state defaults mapping (``STATE_SPECS``).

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
            else int(state_specs[st]["frames"])
        )
    return counts
