######################################################
#||                                                ||#
#||  File:       _app_common.py                    ||#
#||  Abstract:   Shared build & release helpers.   ||#
#||  Date:       12/26/2026                        ||#
#||  Author:     Humiditron and Gemini             ||#
#||  License:    MIT                               ||#
#||                                                ||#
######################################################

"""Shared utilities for Word Gremlin build, versioning, and release scripts."""

__all__ = [
    "REPO_ROOT",
    "ZSTD_MAGIC",
    "atomic_write_text",
    "resolve_executable",
    "run_captured",
    "run_step",
    "sha256_file",
]

import hashlib
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"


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
        newline: Line ending mode forwarded to ``NamedTemporaryFile``.
    """
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            newline=newline,
            dir=path.parent,
            prefix=f".{path.name}.",
            suffix=".tmp",
            delete=False,
        ) as tmp:
            tmp.write(content)
            tmp_path = Path(tmp.name)
        os.replace(tmp_path, path)
    except BaseException:
        if tmp_path is not None:
            tmp_path.unlink(missing_ok=True)
        raise


def sha256_file(path: Path) -> str:
    """Compute the lowercase hexadecimal SHA-256 digest of a file.

    Args:
        path: Path to the file to hash.

    Returns:
        Lowercase 64-character hexadecimal SHA-256 digest.
    """
    hasher = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def resolve_executable(cmd: list[str]) -> list[str]:
    """Resolve the leading executable in ``cmd`` across POSIX and Windows PATHs.

    Args:
        cmd: Command token list.

    Returns:
        Copy of ``cmd`` with ``cmd[0]`` resolved to an absolute path when found.
    """
    resolved = list(cmd)
    if not resolved:
        return resolved
    exe = shutil.which(resolved[0])
    if exe is None and os.name == "nt":
        exe = shutil.which(f"{resolved[0]}.cmd") or shutil.which(f"{resolved[0]}.exe")
    if exe is not None:
        resolved[0] = exe
    return resolved


def run_step(
    cmd: list[str],
    cwd: Path,
    *,
    env: dict[str, str] | None = None,
    timeout: float | None = 1800.0,
) -> None:
    """Execute a build step streaming output live and fail fast on non-zero exit.

    Args:
        cmd: Command tokens to execute.
        cwd: Working directory for the subprocess.
        env: Optional environment override dictionary.
        timeout: Optional timeout in seconds (defaults to 1800s).

    Raises:
        RuntimeError: If the command exits non-zero or exceeds ``timeout``.
    """
    resolved = resolve_executable(cmd)
    print(f"==> Running: {' '.join(cmd)}")
    try:
        subprocess.run(resolved, cwd=cwd, env=env, timeout=timeout, check=True)
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(
            f"Command timed out after {timeout}s: {' '.join(cmd)}"
        ) from exc
    except subprocess.CalledProcessError as exc:
        raise RuntimeError(
            f"Command failed with exit code {exc.returncode}: {' '.join(cmd)}"
        ) from exc


def run_captured(
    cmd: list[str],
    cwd: Path,
    *,
    env: dict[str, str] | None = None,
    timeout: float | None = 120.0,
) -> str:
    """Execute a subprocess capturing output and raise RuntimeError on non-zero exit.

    Args:
        cmd: Command tokens to execute.
        cwd: Working directory for the subprocess.
        env: Optional environment override dictionary.
        timeout: Optional timeout in seconds (defaults to 120s).

    Returns:
        Captured standard output text.

    Raises:
        RuntimeError: If the command exits non-zero or exceeds ``timeout``.
    """
    resolved = resolve_executable(cmd)
    try:
        completed = subprocess.run(
            resolved,
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        raise RuntimeError(
            f"Command timed out after {timeout}s: {' '.join(cmd)}"
        ) from exc
    if completed.returncode != 0:
        detail = (
            completed.stderr.strip()
            or completed.stdout.strip()
            or f"exit code {completed.returncode}"
        )
        raise RuntimeError(f"Command failed ({' '.join(cmd)}): {detail}")
    return completed.stdout
