#!/usr/bin/env python3
"""Bump Word Gremlin semantic version across JS, Tauri, and Rust workspace manifests."""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

SEMVER_RE = re.compile(r"^v?(\d+)\.(\d+)\.(\d+)$")
CARGO_PKG_VERSION_RE = re.compile(
    r'(\[package\][\s\S]*?^version\s*=\s*")([^"]+)(")',
    re.MULTILINE,
)

VERSION_FILES = (
    Path("package.json"),
    Path("src-tauri/tauri.conf.json"),
    Path("src-tauri/Cargo.toml"),
    Path("crates/gremlin-protocol/Cargo.toml"),
    Path("crates/gremlin-mcp-tools/Cargo.toml"),
    Path("crates/gremlin-radio-mcp/Cargo.toml"),
)


def run_cmd(cmd: list[str], cwd: Path) -> None:
    completed = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, check=False)
    if completed.returncode != 0:
        detail = completed.stderr.strip() or completed.stdout.strip() or f"exit code {completed.returncode}"
        raise RuntimeError(f"Command failed ({' '.join(cmd)}): {detail}")


def parse_semver(raw: str) -> tuple[int, int, int]:
    match = SEMVER_RE.match(raw.strip())
    if not match:
        raise ValueError(f"Invalid semantic version '{raw}' (expected X.Y.Z)")
    return int(match.group(1)), int(match.group(2)), int(match.group(3))


def compute_next_version(current: str, target: str) -> str:
    major, minor, patch = parse_semver(current)
    clean = target.strip().lower()
    if clean == "patch":
        return f"{major}.{minor}.{patch + 1}"
    if clean == "minor":
        return f"{major}.{minor + 1}.0"
    if clean == "major":
        return f"{major + 1}.0.0"
    n_major, n_minor, n_patch = parse_semver(target)
    return f"{n_major}.{n_minor}.{n_patch}"


def atomic_write_text(path: Path, content: str) -> None:
    tmp_path: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode="w",
            encoding="utf-8",
            newline="\n",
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


def update_json_version(path: Path, new_version: str, dry_run: bool) -> str:
    data = json.loads(path.read_text(encoding="utf-8"))
    old_version = str(data.get("version", ""))
    if not old_version:
        raise RuntimeError(f"Missing 'version' field in {path}")
    if not dry_run:
        data["version"] = new_version
        atomic_write_text(path, json.dumps(data, indent=2) + "\n")
    return old_version


def update_cargo_toml_version(path: Path, new_version: str, dry_run: bool) -> str:
    raw = path.read_text(encoding="utf-8")
    match = CARGO_PKG_VERSION_RE.search(raw)
    if not match:
        raise RuntimeError(f"Could not locate [package] version in {path}")
    old_version = match.group(2)
    if not dry_run:
        updated = CARGO_PKG_VERSION_RE.sub(rf"\g<1>{new_version}\g<3>", raw, count=1)
        atomic_write_text(path, updated)
    return old_version


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Bump Word Gremlin version across package.json, tauri.conf.json, Cargo.toml, and Cargo.lock."
    )
    parser.add_argument(
        "target",
        help="Bump kind ('patch', 'minor', 'major') or explicit semver ('0.1.5' / 'v0.1.5').",
    )
    parser.add_argument("--dry-run", action="store_true", help="Print planned version changes without writing files.")
    parser.add_argument("--skip-lockfile", action="store_true", help="Skip refreshing Cargo.lock via cargo metadata.")
    parser.add_argument("--commit", action="store_true", help="Stage version files and create a git commit.")
    parser.add_argument("--tag", action="store_true", help="Create an annotated git tag v<version>.")
    parser.add_argument("--push", action="store_true", help="Push commit and tag (if created) to origin.")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[2]
    pkg_json = repo_root / "package.json"
    if not pkg_json.is_file():
        print(f"ALERT: Missing {pkg_json}", file=sys.stderr)
        return 1

    try:
        current_version = str(json.loads(pkg_json.read_text(encoding="utf-8"))["version"])
        new_version = compute_next_version(current_version, args.target)
        print(f"Version bump: {current_version} -> {new_version}{' (dry-run)' if args.dry_run else ''}")

        for rel_path in VERSION_FILES:
            full_path = repo_root / rel_path
            if not full_path.is_file():
                raise RuntimeError(f"Required version file missing: {full_path}")
            if full_path.suffix == ".json":
                old = update_json_version(full_path, new_version, args.dry_run)
            else:
                old = update_cargo_toml_version(full_path, new_version, args.dry_run)
            print(f"  {rel_path}: {old} -> {new_version}")

        if not args.dry_run and not args.skip_lockfile:
            # Refresh Cargo.lock workspace package versions.
            run_cmd(["cargo", "metadata", "--format-version", "1"], repo_root)
            print("  Cargo.lock: refreshed workspace versions")

        if args.dry_run:
            return 0

        if args.commit:
            to_stage = [str(p) for p in VERSION_FILES] + ["Cargo.lock"]
            run_cmd(["git", "add", *to_stage], repo_root)
            run_cmd(["git", "commit", "-m", f"Bump version to v{new_version}"], repo_root)
            print(f"  git commit: Bump version to v{new_version}")

        if args.tag:
            tag_name = f"v{new_version}"
            run_cmd(["git", "tag", "-a", tag_name, "-m", f"Word Gremlin {tag_name}"], repo_root)
            print(f"  git tag: {tag_name}")

        if args.push:
            run_cmd(["git", "push", "origin", "HEAD"], repo_root)
            if args.tag:
                run_cmd(["git", "push", "origin", f"v{new_version}"], repo_root)
            print("  git push: pushed to origin")

        return 0
    except Exception as exc:
        print(f"ALERT: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
