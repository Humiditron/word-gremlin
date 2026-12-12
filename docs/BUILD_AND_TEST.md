# The Idiot's Guide to Building & Testing Word Gremlin

Never touched Rust or a Tauri build chain before? No problem. This guide explains what every tool does and gives you the exact commands to install prerequisites, run the app, test changes, and package a release on Windows.

---

## 1. The 30-Second Mental Model

Word Gremlin has two halves glued together by **Tauri**:

* **Frontend (`src/` — TypeScript + HTML/CSS + Vite):** Draws the mascot, chat drawer, diff bubble, and settings UI. Managed by **Node.js (`npm`)**.
* **Backend (`src-tauri/` + `crates/` — Rust):** Handles the clipboard watcher, offline spell/grammar check, Pocket TTS audio, `llama-server` sidecar, and MCP tool helpers (`gremlin-mcp-tools`, `gremlin-radio-mcp`). Managed by **Cargo (`cargo`)**.
* **Helper Scripts (`scripts/app_scripts/` — Python 3):** Builds the local dictionary database and assembles clean portable `.zip` releases.

When you run a build, **Node** compiles the UI into `dist/`, and **Cargo** compiles the Rust code and bundles everything into `word-gremlin.exe`.

---

## 2. One-Time Windows Setup

Install these tools once (in this order). After installing, **close and reopen PowerShell** so Windows picks up the new `PATH` entries.

1. **Microsoft C++ Build Tools** *(required by Rust on Windows to link `.exe` files)*
   * Download [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/).
   * Run the installer and check **"Desktop development with C++"**.
2. **Rust (`rustup`)**
   * Download and run [`rustup-init.exe`](https://rustup.rs/) and press **Enter** for the default install.
   * This installs `rustc` (the compiler), `cargo` (the build & test tool), `rustfmt` (code formatter), and `clippy` (linter).
3. **Node.js (LTS)**
   * Download and install the **LTS** version from [nodejs.org](https://nodejs.org/).
   * This installs `node` and `npm`.
4. **Python 3**
   * Install Python 3.10+ from [python.org](https://www.python.org/downloads/) (check **"Add Python to PATH"** during setup).
5. **WebView2 Runtime**
   * Already built into Windows 10 and Windows 11. If you are on an older stripped-down build, grab the Evergreen Bootstrapper from [Microsoft Edge WebView2](https://developer.microsoft.com/en-us/microsoft-edge/webview2/).

### Sanity Check
Open a **fresh** PowerShell window in the repo folder and run:

```powershell
rustc --version
cargo --version
node --version
npm --version
python --version
```

If all five print a version number without errors, you are ready to go.

---

## 3. First-Time Repo Prep

Run these two commands once after cloning or unzipping the repo:

```powershell
# 1. Install frontend packages (TypeScript, Vite, Tauri CLI)
npm install

# 2. Build the local SQLite dictionary (dict.db) and SymSpell word list
python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin
```

---

## 4. Day-to-Day Commands

### Run the App in Dev Mode (Live Reload)
```powershell
npm run tauri dev
```
* **First run warning:** The very first compile takes several minutes because Cargo downloads and builds all Rust crates (including `harper-core` and `ptts`). Grab a coffee—subsequent runs only recompile what changed and take a few seconds.
* Editing files in `src/` hot-reloads the UI automatically. Editing `.rs` files triggers an automatic Rust rebuild.

### Check Frontend TypeScript & UI Bundle
```powershell
npm run build
```
Runs `tsc` (TypeScript type-checker) and `vite build` (bundles the UI into `dist/`). If there is a TypeScript error or missing import, it fails fast right here.

### Check Rust Formatting & Lints
```powershell
# Check formatting (exits non-zero if anything needs formatting)
cargo fmt --check

# Auto-format all Rust files if cargo fmt --check complained
cargo fmt

# Run the strict Rust linter across all 3 workspace crates
cargo clippy --workspace --all-targets -- -D warnings
```

### Run All Automated Tests
```powershell
cargo test --workspace
```
Runs unit tests across `src-tauri`, `gremlin-mcp-tools`, and `gremlin-radio-mcp`, plus the stdio integration tests.

---

## 5. Building a Portable Release

To build optimized release binaries (`word-gremlin.exe`, `gremlin-mcp-tools.exe`, and `gremlin-radio-mcp.exe`) and package a clean portable folder:

```powershell
# Creates release/WordGremlin-Portable/
python scripts/app_scripts/package_release.py

# Same as above, plus release/WordGremlin-Portable.zip
python scripts/app_scripts/package_release.py --zip
```

Pass `--include-model` if you also want your configured `.gguf` model bundled into the portable folder. Packaging automatically strips API keys and resets window coordinates so you never leak personal settings.

---

## 6. Quick Pre-Release Checklist

Before tagging or publishing a release, run these four commands in order and make sure all four pass:

```powershell
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build
```

---

## 7. Common Gotchas & Fixes

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| `error: linker 'link.exe' not found` | Missing Windows C++ linker | Open Visual Studio Installer and install **Desktop development with C++**. |
| `'cargo' is not recognized` | `PATH` not refreshed | Close and reopen PowerShell after running `rustup-init.exe`. |
| Spellcheck bubble never triggers / `dict.db` missing | Dictionary hasn't been built yet | Run `python scripts/app_scripts/build_dict_db.py --out-dir .word-gremlin`. |
| First `cargo` build takes 5–10 minutes | Compiling `harper-core` and `ptts` with optimizations | Normal on the first run; Cargo caches the compiled artifacts in `target/` for future builds. |
| `npm run build` fails with `Cannot find module` | `node_modules/` missing or stale | Run `npm install` again. |
