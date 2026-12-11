#!/usr/bin/env python3
"""Build and assemble a self-contained portable Word Gremlin release package."""

import argparse
import json
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path


def run_step(cmd: list[str], cwd: Path, env: dict[str, str] | None = None) -> None:
    print(f"==> Running: {' '.join(cmd)}")
    proc = subprocess.run(cmd, cwd=cwd, env=env, shell=(os.name == "nt" and cmd[0] == "npm"))
    if proc.returncode != 0:
        raise RuntimeError(f"Command failed with exit code {proc.returncode}: {' '.join(cmd)}")


def verify_dict_assets(data_dir: Path) -> None:
    db_path = data_dir / "dict.db"
    freq_path = data_dir / "frequency_dictionary_en.txt"
    if not db_path.is_file():
        raise RuntimeError(f"Missing {db_path}. Run: python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin")
    if not freq_path.is_file():
        raise RuntimeError(f"Missing {freq_path}. Run: python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin")

    conn = sqlite3.connect(db_path)
    count = conn.execute("SELECT COUNT(*) FROM entries").fetchone()[0]
    conn.close()
    if count < 50_000:
        raise RuntimeError(f"{db_path} has only {count} entries (expected >= 50,000)")

    freq_count = sum(1 for line in freq_path.read_text(encoding="utf-8").splitlines() if line.strip())
    if freq_count < 80_000:
        raise RuntimeError(f"{freq_path} has only {freq_count} words (expected >= 80,000)")
    print(f"Verified dictionary assets: {count} SQLite entries, {freq_count} SymSpell frequency words")


def sanitize_release_config(src_cfg_path: Path, dst_cfg_path: Path) -> dict:
    cfg = json.loads(src_cfg_path.read_text(encoding="utf-8"))
    cfg["mascot_position"] = None
    cfg["panel_positions"] = {}
    cfg["clipboard_watch"] = True
    theme = cfg.setdefault("theme_color", {})
    theme["hue_cycle"] = False
    theme.setdefault("cycle_seconds", 20)
    mcp = cfg.setdefault("mcp", {})
    mcp["enabled"] = True
    mcp["allow_web"] = False
    tts = cfg.setdefault("tts", {})
    tts["enabled"] = False
    tts["auto_speak"] = False
    llm = cfg.setdefault("llm", {})
    llm["models_dir"] = ".word-gremlin/models"
    backends = llm.get("backends", {})
    if isinstance(backends, dict):
        for name, entry in backends.items():
            if isinstance(entry, dict):
                exe = str(entry.get("server_exe", ""))
                if exe and Path(exe).is_absolute():
                    entry["server_exe"] = f".word-gremlin/backends/{name}/llama-server.exe"
    for remote_key in ("gemini", "openrouter", "agnes"):
        remote = llm.setdefault(remote_key, {})
        remote["api_key"] = ""
    radio = cfg.setdefault("radio", {})
    radio["enabled"] = False
    dst_cfg_path.write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")
    return cfg


def verify_staged_release(out_dir: Path, ext: str) -> None:
    required_files = [
        out_dir / f"word-gremlin{ext}",
        out_dir / f"gremlin-mcp-tools{ext}",
        out_dir / f"gremlin-radio-mcp{ext}",
        out_dir / "config.default.json",
        out_dir / "mcp_servers.default.json",
        out_dir / ".word-gremlin" / "dict.db",
        out_dir / ".word-gremlin" / "frequency_dictionary_en.txt",
        out_dir / ".word-gremlin" / "pocket_tts" / "LICENSE-POCKET-TTS.md",
        out_dir / ".word-gremlin" / "pocket_tts" / "languages" / "english_18m_refl_2026-10" / "model.safetensors",
    ]
    for path in required_files:
        if not path.is_file():
            raise RuntimeError(f"Release verification failed: missing {path}")

    staged_cfg = json.loads((out_dir / "config.default.json").read_text(encoding="utf-8"))
    for remote_key in ("gemini", "openrouter", "agnes"):
        if staged_cfg.get("llm", {}).get(remote_key, {}).get("api_key", ""):
            raise RuntimeError(
                f"Release verification failed: {remote_key} API key was not stripped from staged config"
            )

    skins_dir = out_dir / "skins"
    for skin_id in ("gremlin", "kitty", "sourCherry", "cybernetic"):
        if not (skins_dir / skin_id / "skin.json").is_file():
            raise RuntimeError(f"Release verification failed: missing skin '{skin_id}'")

    # Smoke-test staged gremlin-mcp-tools binary via JSON-RPC stdio
    mcp_bin = out_dir / f"gremlin-mcp-tools{ext}"
    init_req = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
    list_req = json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
    proc = subprocess.run(
        [str(mcp_bin), "--data-dir", str(out_dir / ".word-gremlin")],
        input=f"{init_req}\n{list_req}\n",
        text=True,
        capture_output=True,
        timeout=15,
    )
    if proc.returncode != 0 or "dict_lookup" not in proc.stdout:
        raise RuntimeError(
            f"Release verification failed: gremlin-mcp-tools smoke test failed (rc={proc.returncode}): {proc.stderr}"
        )

    radio_bin = out_dir / f"gremlin-radio-mcp{ext}"
    radio_proc = subprocess.run(
        [str(radio_bin), "--data-dir", str(out_dir / ".word-gremlin")],
        input=f"{init_req}\n{list_req}\n",
        text=True,
        capture_output=True,
        timeout=15,
    )
    if radio_proc.returncode != 0 or "radio_now_playing" not in radio_proc.stdout:
        raise RuntimeError(
            f"Release verification failed: gremlin-radio-mcp smoke test failed (rc={radio_proc.returncode}): {radio_proc.stderr}"
        )
    print("Verified staged release binaries, skins, config, and MCP stdio tools.")


def main() -> int:
    parser = argparse.ArgumentParser(description="Build and package Word Gremlin portable release.")
    parser.add_argument("--out-dir", type=Path, default=Path("release/WordGremlin-Portable"))
    parser.add_argument("--rebuild-dict", action="store_true", help="Rebuild dict.db before packaging.")
    parser.add_argument("--include-model", action="store_true", help="Bundle the configured .gguf model into the release package.")
    parser.add_argument("--skip-model-copy", action="store_true", help="(Default) Omit .gguf model from release package.")
    parser.add_argument("--zip", action="store_true", help="Also create a .zip archive next to --out-dir.")
    args = parser.parse_args()

    repo_root = Path(__file__).resolve().parents[2]
    data_dir = repo_root / ".word-gremlin"

    try:
        if args.rebuild_dict:
            run_step([sys.executable, "scripts/app_scripts/build_dict_db.py", "--out-dir", ".word-gremlin"], repo_root)

        verify_dict_assets(data_dir)
        app_cfg = json.loads((repo_root / "config.default.json").read_text(encoding="utf-8"))
        provider = str(app_cfg.get("llm", {}).get("provider", "local")).lower()
        include_model = args.include_model and not args.skip_model_copy and provider == "local"
        if include_model:
            model_filename = app_cfg["llm"]["model_filename"]
            raw_models_dir = Path(app_cfg["llm"].get("models_dir", ".word-gremlin/models"))
            src_models_dir = raw_models_dir if raw_models_dir.is_absolute() else (repo_root / raw_models_dir)
            src_model = src_models_dir / model_filename
            if not src_model.is_file():
                raise RuntimeError(f"Configured model missing for --include-model: {src_model}")
            with src_model.open("rb") as mf:
                if mf.read(4) != b"GGUF":
                    raise RuntimeError(f"Configured model failed GGUF magic check: {src_model}")

        # Build frontend & release Rust binaries
        run_step(["npm", "run", "build"], repo_root)
        run_step(["cargo", "build", "--release", "--workspace"], repo_root)

        ext = ".exe" if os.name == "nt" else ""
        app_bin = repo_root / "target" / "release" / f"word-gremlin{ext}"
        mcp_bin = repo_root / "target" / "release" / f"gremlin-mcp-tools{ext}"
        radio_bin = repo_root / "target" / "release" / f"gremlin-radio-mcp{ext}"
        for b in (app_bin, mcp_bin, radio_bin):
            if not b.is_file():
                raise RuntimeError(f"Expected release binary not found: {b}")

        out_dir = (repo_root / args.out_dir) if not args.out_dir.is_absolute() else args.out_dir
        if out_dir.exists():
            shutil.rmtree(out_dir)
        out_dir.mkdir(parents=True, exist_ok=True)

        shutil.copy2(app_bin, out_dir / app_bin.name)
        shutil.copy2(mcp_bin, out_dir / mcp_bin.name)
        shutil.copy2(radio_bin, out_dir / radio_bin.name)
        sanitize_release_config(repo_root / "config.default.json", out_dir / "config.default.json")
        for cfg_file in ("mcp_servers.default.json", "README.md", "LICENSE"):
            src = repo_root / cfg_file
            if src.is_file():
                shutil.copy2(src, out_dir / cfg_file)

        shutil.copytree(repo_root / "skins", out_dir / "skins")
        out_scripts = out_dir / "scripts" / "app_scripts"
        out_scripts.mkdir(parents=True, exist_ok=True)
        for script_name in ("gremlin.py", "build_dict_db.py"):
            s = repo_root / "scripts" / "app_scripts" / script_name
            if s.is_file():
                shutil.copy2(s, out_scripts / script_name)

        out_data = out_dir / ".word-gremlin"
        out_models = out_data / "models"
        out_models.mkdir(parents=True, exist_ok=True)
        shutil.copy2(data_dir / "dict.db", out_data / "dict.db")
        shutil.copy2(data_dir / "frequency_dictionary_en.txt", out_data / "frequency_dictionary_en.txt")

        src_pocket_tts = data_dir / "pocket_tts"
        req_tts_model = src_pocket_tts / "languages" / "english_18m_refl_2026-10" / "model.safetensors"
        req_tts_license = src_pocket_tts / "LICENSE-POCKET-TTS.md"
        if not req_tts_model.is_file() or not req_tts_license.is_file():
            raise RuntimeError(
                f"Missing bundled Pocket TTS assets in {src_pocket_tts} "
                "(expected model.safetensors and LICENSE-POCKET-TTS.md)"
            )
        shutil.copytree(src_pocket_tts, out_data / "pocket_tts")

        model_filename = app_cfg["llm"]["model_filename"]
        raw_models_dir = Path(app_cfg["llm"].get("models_dir", ".word-gremlin/models"))
        src_models_dir = raw_models_dir if raw_models_dir.is_absolute() else (repo_root / raw_models_dir)

        if include_model:
            src_model = src_models_dir / model_filename
            dst_model = out_models / model_filename
            print(f"Staging model {src_model} -> {dst_model}")
            try:
                dst_model.hardlink_to(src_model)
            except OSError:
                shutil.copy2(src_model, dst_model)
        else:
            print("Skipping .gguf model copy (compact release; fetch via Settings -> LLM & Models).")

        verify_staged_release(out_dir, ext)
        print(f"\nPortable release ready at: {out_dir}")

        if args.zip:
            zip_base = out_dir.parent / out_dir.name
            archive_path = shutil.make_archive(str(zip_base), "zip", root_dir=out_dir.parent, base_dir=out_dir.name)
            print(f"Created zip archive: {archive_path}")

        return 0
    except Exception as exc:
        print(f"ALERT: Packaging failed: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
