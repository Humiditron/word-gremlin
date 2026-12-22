# Word Gremlin For Dummies — Setup, Usage, Building & Testing

Never touched Rust or a Tauri build chain before? No problem. This guide explains what Word Gremlin does in plain English, how to install prerequisites, how to use everyday controls, and the exact commands to run, test, and package a release on Windows.

---

## 1. The 30-Second Mental Model

Word Gremlin has three parts glued together by **Tauri**:

* **Frontend (`src/` — TypeScript + HTML/CSS + Vite):** Draws the pixel-art mascot, Diff Bubble, Chat Drawer, and Settings panels. Managed by **Node.js (`npm`)**.
* **Backend (`src-tauri/` + `crates/` — Rust):** Handles the clipboard watcher, offline spell/grammar check (`fst` `lexicon.fst` + `dict.db` + `harper-core`), Pocket TTS CPU audio, `llama-server` sidecar, MCP tool helpers (`gremlin-mcp-tools`, `gremlin-radio-mcp`, `gremlin-protocol`), system tray, and rotating logs. Managed by **Cargo (`cargo`)**.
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
3. **Node.js 24 (LTS)**
   * Download and install **Node.js 24 LTS** from [nodejs.org](https://nodejs.org/).
   * This installs `node` and `npm` (required for Vite 8).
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

# 2. Build the local SQLite dictionary (dict.db) and FST lexicon index (lexicon.fst)
python scripts/app_scripts/build_dict_db.py --out-dir assets
```

---

## 4. Everyday App Controls

Once running, the pixel-art mascot floats on your desktop and a **Word Gremlin** icon sits in your Windows system tray (bottom-right taskbar):

* **Copy Text (`Ctrl+C`):** Checks the copied text locally in under 15 ms. If a typo or grammar issue is found, the **Diff Bubble** appears near the mascot.
* **Accept Fix (`Ctrl+Shift+A` or click Accept):** Replaces your clipboard with the corrected text (and pastes it automatically if **Auto-paste** is enabled in Settings).
* **Open / Hide Chat (`Ctrl+Shift+Space` or left-click tray icon):** Toggles the **Chat Drawer** for talking to a local `llama-server` model or a remote API (`openrouter`, `agnes`, `gemini`).
* **Right-Click the System Tray Icon:**
  * **Toggle Chat / HUD** — Opens or closes the Chat Drawer (and restores the overlay if it was hidden).
  * **Hide / Show Mascot** — Temporarily hides or restores the on-screen overlay.
  * **Open Settings & Speeds** — Opens the Settings drawer even when the Chat Drawer or mascot is hidden.
  * **Toggle Clipboard Inspector** — Pauses or resumes automatic `Ctrl+C` checking.
  * **Unload LLM Sidecar** — Frees GPU/RAM by stopping `llama-server` while keeping spellcheck active.
  * **Quit Word Gremlin** — Shuts down the app, `llama-server`, and the radio daemon cleanly.

---

## 5. What Each Folder Does

| Folder | Plain-English Purpose |
| :--- | :--- |
| `src/` | Floating UI: mascot canvas, Diff Bubble, Chat Drawer, and Settings panels (TypeScript + CSS). |
| `src-tauri/` | Rust desktop engine: clipboard watcher, spell/grammar engine, Pocket TTS, `llama-server` manager, tray menu, and rotating logs. |
| `crates/gremlin-mcp-tools/` | Built-in local tool server (dictionary lookup, custom words, local notes, optional web & MET Norway weather lookup). |
| `crates/gremlin-radio-mcp/` | Optional Pandora radio player daemon and MCP server. |
| `crates/gremlin-protocol/` | Shared radio state and encrypted credential (`player.hash`) helpers used by both the app and radio daemon. |
| `assets/` | Project assets: Git-tracked `assets/skins/*.wgs` skin archives plus gitignored `dict.db`, `lexicon.fst`, `pocket_tts/`, and `.kaikki/` dev data. |
| `scripts/` | Python helper scripts to build `dict.db`, bump version numbers, author skins, and package portable `.zip` releases. |
| `.word-gremlin/` | Local runtime data folder: `config.user.json`, `badges/`, `logs/` (`5 MiB` rotating), downloaded models, notes, and portable `dict.db`/`lexicon.fst`. |

---

## 6. Day-to-Day Dev, Test & Packaging Commands

### Run the App in Dev Mode (Live Reload)
```powershell
npm run tauri dev
```
* **First run warning:** The very first compile takes several minutes because Cargo downloads and builds all Rust crates (including `harper-core` and `ptts`). Subsequent runs only recompile what changed and take a few seconds.
* Editing files in `src/` hot-reloads the UI automatically. Editing `.rs` files triggers an automatic Rust rebuild.

### Check Frontend IPC Parity, TypeScript & UI Bundle
```powershell
npm run check:ipc
npm run build
```
`check:ipc` verifies every TypeScript `invoke()` call matches a registered Rust Tauri command; `build` runs `tsc` and `vite build` (bundles the UI into `dist/`). During `tauri build`, `scripts/app_scripts/ensure_dist.mjs` automatically skips redundant frontend rebuilds when inputs have not changed.

### Check Rust Formatting, Lints & Tests
```powershell
# Check formatting (exits non-zero if anything needs formatting)
cargo fmt --all -- --check

# Auto-format all Rust files if cargo fmt --check complained
cargo fmt --all

# Run the strict Rust linter across all 4 workspace crates
cargo clippy --workspace --all-targets -- -D warnings

# Run all unit and stdio integration tests
cargo test --workspace
```

### Build a Portable Release
Build optimized release binaries (`word-gremlin.exe`, `gremlin-mcp-tools.exe`, and `gremlin-radio-mcp.exe`) and assemble a clean portable folder in `release/WordGremlin-Portable/`:

```powershell
# Creates release/WordGremlin-Portable/
python scripts/app_scripts/package_release.py

# Same as above, plus release/WordGremlin-v<version>-Portable.zip
python scripts/app_scripts/package_release.py --zip
```

Pass `--include-model` if you also want your configured `.gguf` model bundled into the portable folder. Packaging automatically strips API keys and resets window coordinates so you never leak personal settings.

### Quick Pre-Release Checklist
Before tagging or publishing a release, run these five commands in order (use `;` rather than `&&` if chaining on one line in Windows PowerShell 5.1) and make sure all five pass:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run check:ipc
npm run build
```

---

## 7. Common Gotchas & Troubleshooting

| Symptom | Cause | Fix |
| :--- | :--- | :--- |
| `error: linker 'link.exe' not found` | Missing Windows C++ linker | Open Visual Studio Installer and install **Desktop development with C++**. |
| `'cargo' is not recognized` | `PATH` not refreshed | Close and reopen PowerShell after running `rustup-init.exe`. |
| Spellcheck bubble never triggers / `dict.db` missing | Dictionary hasn't been built yet | Run `python scripts/app_scripts/build_dict_db.py --out-dir assets`. Note that URLs, file paths, JSON, and code snippets are intentionally ignored. |
| First `cargo` build takes 5–10 minutes | Compiling `harper-core` and `ptts` with optimizations | Normal on the first run; Cargo caches the compiled artifacts in `target/` for future builds. |
| `npm run build` fails with `Cannot find module` | `node_modules/` missing or stale | Run `npm install` again. |
| Hid the mascot and can't find Settings | `#overlay-root` is hidden | Right-click the **Word Gremlin** tray icon and click **Open Settings & Speeds**—it restores the overlay and opens Settings automatically. |
| Chat says no model or `llama-server` is missing | No local backend/model installed yet | Open **Settings → LLM & Models** to install a backend (`vulkan` or `cpu`) and download a model, or switch to a remote API provider. |
| Need to inspect runtime or tool logs | Diagnostics needed | Check `.word-gremlin/logs/word-gremlin.log` (`5 MiB` size-capped rotating log) and `.word-gremlin/mcp_tool_calls.log` for MCP tool call history. |
