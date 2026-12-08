#!/usr/bin/env python3
"""Interactive & CLI setup wizard for Word Gremlin using the unified config.default.json."""

import argparse
import json
import sys
import urllib.request
from pathlib import Path

GGUF_MAGIC = b"GGUF"

HARDWARE_PROFILES: list[dict[str, object]] = [
    {
        "num": 1,
        "key": "1_cpu_4gb",
        "aliases": ["4gb_cpu"],
        "label": "4 GB System RAM   (CPU-Only / Fast Recommended)",
        "backend": "cpu",
        "n_gpu_layers": 0,
        "ctx_size": 1024,
        "filename": "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
        "size_hint": "~1.0 GB",
        "url": "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
    },
    {
        "num": 2,
        "key": "2_cpu_8gb",
        "aliases": ["8gb_cpu"],
        "label": "8 GB System RAM   (CPU-Only Standard Laptop)",
        "backend": "cpu",
        "n_gpu_layers": 0,
        "ctx_size": 2048,
        "filename": "Llama-3.2-3B-Instruct-Q4_K_M.gguf",
        "size_hint": "~2.0 GB",
        "url": "https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF/resolve/main/Llama-3.2-3B-Instruct-Q4_K_M.gguf",
    },
    {
        "num": 3,
        "key": "3_cpu_16gb",
        "aliases": ["16gb_cpu"],
        "label": "16+ GB System RAM (CPU-Only High-Accuracy Desktop)",
        "backend": "cpu",
        "n_gpu_layers": 0,
        "ctx_size": 4096,
        "filename": "Qwen2.5-7B-Instruct-Q4_K_M.gguf",
        "size_hint": "~4.7 GB",
        "url": "https://huggingface.co/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/main/qwen2.5-7b-instruct-q4_k_m.gguf",
    },
    {
        "num": 4,
        "key": "4_gpu_2gb",
        "aliases": ["2gb_gpu"],
        "label": "GPU 2-4 GB VRAM   (Entry Vulkan / iGPU)",
        "backend": "vulkan",
        "n_gpu_layers": 99,
        "ctx_size": 2048,
        "filename": "Qwen2.5-1.5B-Instruct-Q4_K_M.gguf",
        "size_hint": "~1.0 GB",
        "url": "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf",
    },
    {
        "num": 5,
        "key": "5_gpu_4gb",
        "aliases": ["4gb_gpu"],
        "label": "GPU 4-6 GB VRAM   (Laptop dGPU / Vulkan)",
        "backend": "vulkan",
        "n_gpu_layers": 99,
        "ctx_size": 4096,
        "filename": "Llama-3.2-3B-Instruct-Q4_K_M.gguf",
        "size_hint": "~2.0 GB",
        "url": "https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF/resolve/main/Llama-3.2-3B-Instruct-Q4_K_M.gguf",
    },
    {
        "num": 6,
        "key": "6_gpu_8gb",
        "aliases": ["8gb_gpu"],
        "label": "GPU 8 GB VRAM     (Desktop GPU Balanced)",
        "backend": "vulkan",
        "n_gpu_layers": 99,
        "ctx_size": 8192,
        "filename": "Qwen2.5-7B-Instruct-Q4_K_M.gguf",
        "size_hint": "~4.7 GB",
        "url": "https://huggingface.co/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/main/qwen2.5-7b-instruct-q4_k_m.gguf",
    },
    {
        "num": 7,
        "key": "7_gpu_12gb",
        "aliases": ["12gb_gpu"],
        "label": "GPU 12 GB VRAM    (High-Precision Q6_K)",
        "backend": "vulkan",
        "n_gpu_layers": 99,
        "ctx_size": 8192,
        "filename": "Qwen2.5-7B-Instruct-Q6_K.gguf",
        "size_hint": "~6.2 GB",
        "url": "https://huggingface.co/Qwen/Qwen2.5-7B-Instruct-GGUF/resolve/main/qwen2.5-7b-instruct-q6_k.gguf",
    },
    {
        "num": 8,
        "key": "8_gpu_16gb",
        "aliases": ["16gb_gpu"],
        "label": "GPU 16+ GB VRAM   (Enthusiast 14B Q4_K_M)",
        "backend": "vulkan",
        "n_gpu_layers": 99,
        "ctx_size": 8192,
        "filename": "Qwen2.5-14B-Instruct-Q4_K_M.gguf",
        "size_hint": "~9.0 GB",
        "url": "https://huggingface.co/Qwen/Qwen2.5-14B-Instruct-GGUF/resolve/main/qwen2.5-14b-instruct-q4_k_m.gguf",
    },
]


def resolve_profile(choice_or_key: str | int) -> dict[str, object]:
    raw = str(choice_or_key).strip().lower()
    for p in HARDWARE_PROFILES:
        if raw == str(p["num"]) or raw == str(p["key"]).lower() or raw in [str(a).lower() for a in p["aliases"]]:  # type: ignore[union-attr]
            return p
    raise ValueError(f"Unknown hardware profile '{choice_or_key}'. Valid options: 1-8.")


def print_menu() -> None:
    print("\n=== Word Gremlin Hardware & Model Profiles (1-8) ===")
    for p in HARDWARE_PROFILES:
        print(
            f"  [{p['num']}] {p['label']}  ->  {p['filename']} ({p['size_hint']}, ctx={p['ctx_size']})"
        )
    print()


def verify_gguf(path: Path) -> bool:
    if not path.is_file() or path.stat().st_size < 1_000_000:
        return False
    with path.open("rb") as f:
        return f.read(4) == GGUF_MAGIC


def normalize_server_exe(raw_path: str) -> Path:
    p = Path(raw_path.strip().strip('"').strip("'"))
    if p.is_dir():
        for candidate_name in ("llama-server.exe", "llama-server"):
            c = p / candidate_name
            if c.is_file():
                return c.resolve()
    if p.is_file():
        return p.resolve()
    raise FileNotFoundError(f"llama-server executable not found at: {p}")


def resolve_models_dir(app_cfg: dict[str, object], app_config_path: Path) -> Path:
    llm = app_cfg.get("llm", {})
    raw_dir = str(llm.get("models_dir", ".word-gremlin/models"))  # type: ignore[union-attr]
    p = Path(raw_dir)
    return p if p.is_absolute() else (app_config_path.parent / p)


def verify_app_config(app_config_path: Path) -> tuple[str, Path, Path, str]:
    if not app_config_path.is_file():
        raise RuntimeError(f"Missing required config: {app_config_path}")

    cfg = json.loads(app_config_path.read_text(encoding="utf-8"))
    llm = cfg.get("llm", {})
    active_backend = llm.get("active_backend")
    backends = llm.get("backends", {})
    if not active_backend or active_backend not in backends:
        raise RuntimeError(
            f"Invalid llm.active_backend '{active_backend}' in {app_config_path}; "
            f"available: {list(backends.keys())}"
        )

    server_exe_str = backends[active_backend].get("server_exe", "")
    server_exe = Path(server_exe_str)
    if not server_exe_str or not server_exe.is_file():
        raise RuntimeError(
            f"Configured llama-server binary for backend '{active_backend}' not found at: {server_exe}"
        )

    models_dir = resolve_models_dir(cfg, app_config_path)
    model_filename = str(llm.get("model_filename", ""))
    return active_backend, server_exe, models_dir, model_filename


def download_file(url: str, dest: Path) -> None:
    if not url.startswith(("https://", "http://")):
        raise ValueError(f"Unsupported URL scheme for model download: {url}")
    part = dest.with_suffix(".gguf.part")
    print(f"Downloading {url} -> {dest}")
    req = urllib.request.Request(url, headers={"User-Agent": "word-gremlin-fetch/0.4"})
    with urllib.request.urlopen(req, timeout=120) as resp, part.open("wb") as out:
        total = int(resp.headers.get("Content-Length") or 0)
        downloaded = 0
        while True:
            chunk = resp.read(1024 * 1024)
            if not chunk:
                break
            out.write(chunk)
            downloaded += len(chunk)
            if total > 0:
                pct = downloaded * 100 // total
                print(
                    f"\r  {downloaded // (1024 * 1024)} MB / {total // (1024 * 1024)} MB ({pct}%)",
                    end="",
                    flush=True,
                )
    print()
    if not verify_gguf(part):
        part.unlink(missing_ok=True)
        raise RuntimeError(f"Downloaded file failed GGUF magic verification: {dest.name}")
    part.replace(dest)


def update_app_config(
    app_config_path: Path,
    profile: dict[str, object],
    server_exe: Path,
) -> Path:
    cfg = json.loads(app_config_path.read_text(encoding="utf-8"))
    backend = str(profile["backend"])
    n_gpu_layers = int(profile["n_gpu_layers"])  # type: ignore[arg-type]

    cfg["profile"] = str(profile["key"])
    llm = cfg.setdefault("llm", {})
    llm["model_filename"] = str(profile["filename"])
    llm["ctx_size"] = int(profile["ctx_size"])  # type: ignore[arg-type]
    llm["active_backend"] = backend
    backends = llm.setdefault("backends", {})
    backends[backend] = {"server_exe": str(server_exe), "n_gpu_layers": n_gpu_layers}

    app_config_path.write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")
    return resolve_models_dir(cfg, app_config_path)


def prompt_interactive(app_config_path: Path) -> tuple[Path, dict[str, object]]:
    cfg = json.loads(app_config_path.read_text(encoding="utf-8"))
    llm = cfg.get("llm", {})
    active = str(llm.get("active_backend", "cpu"))
    existing_exe = str(llm.get("backends", {}).get(active, {}).get("server_exe", ""))

    print("=== Word Gremlin Setup Wizard ===")
    print("Step 1: Configure llama-server executable path")
    if existing_exe and Path(existing_exe).is_file():
        print(f"  Current path [{active}]: {existing_exe}")
        prompt_msg = "Press Enter to keep current path, or paste path to llama-server.exe (or folder): "
    else:
        prompt_msg = "Paste full path to llama-server.exe (or folder containing it): "

    while True:
        raw = input(prompt_msg).lstrip("\ufeff").strip()
        candidate_str = raw if raw else existing_exe
        if not candidate_str:
            print("ALERT: llama-server path is required.", file=sys.stderr)
            continue
        try:
            server_exe = normalize_server_exe(candidate_str)
            print(f"  Verified llama-server: {server_exe}")
            break
        except FileNotFoundError as exc:
            print(f"ALERT: {exc}", file=sys.stderr)

    print_menu()
    while True:
        raw_choice = input("Select hardware profile [1-8]: ").lstrip("\ufeff").strip()
        try:
            profile = resolve_profile(raw_choice)
            print(f"  Selected [{profile['num']}] {profile['key']} -> {profile['filename']}")
            return server_exe, profile
        except ValueError as exc:
            print(f"ALERT: {exc}", file=sys.stderr)


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Interactive & CLI setup wizard for Word Gremlin (unified config.default.json)."
    )
    parser.add_argument("--app-config", type=Path, default=Path("config.default.json"))
    parser.add_argument("--choice", type=int, choices=range(1, 9), help="Hardware profile number (1-8).")
    parser.add_argument("--profile", type=str, help="Profile key or alias (e.g. 1_cpu_4gb, 4gb_cpu, 6_gpu_8gb).")
    parser.add_argument("--server-exe", type=str, help="Path to llama-server.exe (or folder containing it).")
    parser.add_argument("--list", action="store_true", help="List the 1-8 hardware/model profiles and exit.")
    parser.add_argument("--verify-only", action="store_true", help="Verify config.default.json and configured GGUF model.")
    args = parser.parse_args()

    if args.list:
        print_menu()
        return 0

    if args.verify_only:
        try:
            backend, server_exe, models_dir, model_filename = verify_app_config(args.app_config)
            print(f"Verified config.default.json [{backend}]: {server_exe}")
        except Exception as exc:
            print(f"ALERT: Configuration error: {exc}", file=sys.stderr)
            return 1

        target = models_dir / model_filename
        if not verify_gguf(target):
            print(
                f"ALERT: Configured model missing or invalid GGUF: {target}\n"
                f"Run: python scripts/app_scripts/fetch_models.py",
                file=sys.stderr,
            )
            return 1
        print(f"Verified configured GGUF: {target} ({target.stat().st_size // (1024 * 1024)} MB)")
        return 0

    if args.choice is not None or args.profile is not None:
        try:
            profile = resolve_profile(args.choice if args.choice is not None else args.profile)  # type: ignore[arg-type]
            if args.server_exe:
                server_exe = normalize_server_exe(args.server_exe)
            else:
                cfg = json.loads(args.app_config.read_text(encoding="utf-8"))
                llm = cfg.get("llm", {})
                backend = str(profile["backend"])
                existing = str(llm.get("backends", {}).get(backend, {}).get("server_exe", ""))
                if not existing:
                    active = str(llm.get("active_backend", "cpu"))
                    existing = str(llm.get("backends", {}).get(active, {}).get("server_exe", ""))
                server_exe = normalize_server_exe(existing)
        except Exception as exc:
            print(f"ALERT: {exc}", file=sys.stderr)
            return 1
    else:
        try:
            server_exe, profile = prompt_interactive(args.app_config)
        except (EOFError, KeyboardInterrupt):
            print("\nSetup cancelled.", file=sys.stderr)
            return 1

    models_dir = update_app_config(args.app_config, profile, server_exe)
    models_dir.mkdir(parents=True, exist_ok=True)
    target = models_dir / str(profile["filename"])
    if verify_gguf(target):
        print(f"Configured model already present and verified: {target}")
        return 0

    try:
        download_file(str(profile["url"]), target)
        print(f"Successfully downloaded and verified {target}")
        return 0
    except Exception as exc:
        print(f"ALERT: Model download failed: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
