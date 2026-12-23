# Word Gremlin Repository Directory Structure Specification

| Field | Value |
| :--- | :--- |
| **Document ID** | `SPEC-REPO-001` |
| **Version** | `1.0.0` |
| **Status** | `ACTIVE` |
| **Date** | `2026-12-22` |
| **Audience** | Designers, Engineers, Build/CI Maintainers, Automation Agents |
| **Normative References** | `docs/ARCHITECTURE.md`, `docs/specs/SPEC-WORK-001.md`, `docs/WGS_SKIN_BIN_FORMAL_SPEC.md` |

## Preface

This specification defines the canonical root directory topology, tracked vs. gitignored boundaries, and build-tool path contracts for the **Word Gremlin** repository. It establishes clear separation between the Vanilla TypeScript frontend (`ui/`), the unified Rust Cargo workspace (`crates/`), runtime assets (`assets/`), automation scripts (`scripts/`), documentation (`docs/`), tests (`tests/`), and the gitignored asset production workspace (`work/`).

## Revision History

| Version | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| `1.0.0` | `2026-12-22` | Word Gremlin Maintainers | Initial formal specification locking the `ui/` + `crates/gremlin-app/` root topology. |

---

## 1. Plain-Language Summary & Scope

**Word Gremlin** is a Tauri v2 + Rust desktop application with a Vanilla TypeScript frontend, three companion Rust crates, Python/Node build and asset-authoring scripts, and binary `.wgs` skin archives. To keep the repository root immediately readable and eliminate generic boilerplate names (`src/`, `src-tauri/`), all web UI source code lives in `ui/` and all Rust crates (including the Tauri v2 desktop host) live together under `crates/`. Build outputs, dependency caches, and raw media authoring files remain strictly isolated in gitignored directories (`dist/`, `target/`, `node_modules/`, `release/`, `work/`).

**Scope:**
- **In Scope:** Top-level directories, root configuration manifests, Git tracking boundaries, and cross-tool path invariants (Cargo, Tauri CLI, Vite, TypeScript, ESLint, Biome, CI, and release packaging).
- **Out of Scope:** Internal `work/` skin-authoring layout (`docs/specs/SPEC-WORK-001.md`) and `.wgs` binary format internals (`docs/WGS_SKIN_BIN_FORMAL_SPEC.md`).

---

## 2. Principles, Assumptions & Non-Goals

### 2.1 Core Principles
1. **Explicit Domain Naming (`MUST`):** Top-level source directories `MUST` identify their runtime role (`ui/` for web frontend, `crates/` for all Rust crates) rather than using generic `src/` or `src-tauri/` labels.
2. **Single Rust Workspace Root (`MUST`):** All Rust packages (`gremlin-app`, `gremlin-protocol`, `gremlin-mcp-tools`, `gremlin-radio-mcp`) `MUST` reside under `crates/` and be declared in the root `Cargo.toml` `[workspace] members`.
3. **Immutable Root Config Anchors (`MUST`):** `config.default.json` and `mcp_servers.default.json` `MUST` remain at the repository root because `crates/gremlin-app/src/config.rs` and `scripts/app_scripts/package_release.py` anchor portable and dev root discovery on `config.default.json`.
4. **Strict Gitignore Hygiene (`MUST`):** Generated build outputs (`dist/`, `target/`, `release/`), dependency caches (`node_modules/`, `.venv/`, `.ruff_cache/`), large runtime downloads (`assets/dict.db`, `assets/lexicon.fst`, `assets/pocket_tts/`, `assets/.kaikki/`), and raw authoring media (`work/`) `MUST NOT` be committed to Git.
5. **Cross-Tool Path Lockstep (`MUST`):** Any directory rename affecting `ui/` or `crates/gremlin-app/` `MUST` update Cargo, Tauri, Vite, TypeScript, ESLint, Biome, IPC parity (`check_ipc_commands.mjs`), and frontend input-hash parity (`ensure_dist.mjs` ↔ `package_release.py`) in the same commit.

### 2.2 Assumptions
- Tauri v2 CLI (`@tauri-apps/cli`) auto-discovers `crates/gremlin-app/tauri.conf.json` from the repository root without requiring a top-level `src-tauri/` folder.
- Vite builds from `root: "ui"` into `outDir: "../dist"`, which `crates/gremlin-app/tauri.conf.json` embeds via `"frontendDist": "../../dist"`.

### 2.3 Explicit Non-Goals (`OUT-OF-SCOPE`)
- Moving `config.default.json` or `mcp_servers.default.json` into a `config/` subdirectory (breaks root-anchored portable discovery in `config.rs`).
- Adopting a JS monorepo workspace (`pnpm-workspace.yaml` / Turborepo) for a single Vanilla TypeScript frontend.

---

## 3. Repository Topology & Build Data-Flow

```mermaid
flowchart TD
    UI["ui/ (Vanilla TS + HTML + CSS)"] -->|tsc + vite build| Dist["dist/ (gitignored bundle)"]
    Tests["tests/ (*.test.ts)"] -.->|imports| UI
    Dist -->|frontendDist: ../../dist| App["crates/gremlin-app/ (Tauri v2 Host)"]
    Proto["crates/gremlin-protocol/"] --> App
    Proto --> Radio["crates/gremlin-radio-mcp/"]
    MCP["crates/gremlin-mcp-tools/"] -->|stdio sidecar| App
    Radio -->|stdio/daemon sidecar| App
    Assets["assets/ (skins/*.wgs, splash.png, dict.db, pocket_tts)"] --> App
    Work["work/ (gitignored, SPEC-WORK-001)"] -->|pack_wgs.py| Assets
    App -->|package_release.py| Rel["release/ (gitignored portable zip)"]
```

### Canonical Root Tree

```text
word-gremlin/
├── ui/                              # [TRACKED] Vanilla TypeScript + HTML5 Canvas + CSS frontend
│   ├── index.html                   # Mascot overlay entrypoint
│   ├── panels.html                  # Floating panels host entrypoint
│   ├── tool_window.html             # Standalone tool window entrypoint
│   ├── chat/                        # Chat subcomponents (radio_deck.ts, weather_hood.ts)
│   ├── settings/                    # Modular Settings drawer sections & bench widget
│   ├── windowing/                   # SnapSolver, OverlayPanel, ResizeController, PanelWidget
│   └── *.ts, styles.css             # Core views & shared utilities
├── crates/                          # [TRACKED] Unified Rust Cargo workspace
│   ├── gremlin-app/                 # Tauri v2 desktop application (Cargo.toml, tauri.conf.json, src/)
│   ├── gremlin-mcp-tools/           # Built-in offline + --allow-web MCP stdio server
│   ├── gremlin-protocol/            # Shared IPC, radio state, and credential protocol crate
│   └── gremlin-radio-mcp/           # Opt-in pure-Rust Pandora radio MCP daemon
├── assets/                          # [MIXED] Runtime assets (splash.png tracked; binary packs hosted in assets-v1)
│   ├── splash.png                   # Tracked splash image
│   ├── skins/                       # [IGNORED] .wgs binary skin archives (hosted in assets-v1/skins.zip)
│   ├── dict.db / dict.db.zst        # [IGNORED] Generated SQLite dictionary (hosted in assets-v1)
│   ├── lexicon.fst                  # [IGNORED] Generated FST spellcheck index (hosted in assets-v1)
│   ├── pocket_tts/                  # [IGNORED] Kyutai Pocket TTS weights (hosted in assets-v1/pocket_tts.zip)
│   └── .kaikki/                     # [IGNORED] Raw Wiktionary JSONL download cache
├── scripts/                         # [TRACKED] Automation, build, release, and asset tooling
│   ├── app_scripts/                 # build_dict_db.py, bump_version.py, check_ipc_commands.mjs, ensure_dist.mjs, pack_ci_assets.py, package_release.py
│   └── skin_tools/                  # Generative/matting/packing pipeline, presets, GIMP 3 plug-ins
├── tests/                           # [TRACKED] Node-runner TypeScript unit tests (*.test.ts)
├── docs/                            # [TRACKED] Architecture, configuration, remedial handbook, formal specs
│   └── specs/                       # Formal SPEC-XXX-001.md specifications
├── .agents/                         # [TRACKED] Repo-local agent definitions & skills
├── .cargo/                          # [TRACKED] Cargo build/linker configuration
├── .github/                         # [TRACKED] GitHub Actions CI workflows
├── work/                            # [IGNORED] Local skin/splash authoring workspace (SPEC-WORK-001)
├── dist/                            # [IGNORED] Vite production bundle consumed by Tauri
├── target/                          # [IGNORED] Cargo compilation artifacts
├── node_modules/                    # [IGNORED] npm packages (reproducible via npm ci)
├── release/                         # [IGNORED] Packaged portable release archives
├── .venv/ / .ruff_cache/            # [IGNORED] Local Python virtualenv and linter cache
└── <root manifests & docs>          # Cargo.toml, package.json, config.default.json, mcp_servers.default.json, etc.
```

---

## 4. Directory-by-Directory Specifications

### 4.1 Frontend (`ui/`)
- **Entrypoints:** `ui/index.html`, `ui/panels.html`, `ui/tool_window.html` `MUST` remain at the top level of `ui/` to match `vite.config.ts` (`root: "ui"`).
- **Submodules:** Domain-grouped under `ui/chat/`, `ui/settings/`, and `ui/windowing/`.
- **Constraints:** Vanilla TypeScript + HTML5 Canvas + CSS only (zero frontend framework runtimes); all styling via `--gremlin-*` CSS custom properties.

### 4.2 Rust Workspace (`crates/`)
- **`crates/gremlin-app/`:** Primary Tauri v2 desktop binary (`package.name = "word-gremlin"`), containing `Cargo.toml`, `tauri.conf.json`, `build.rs`, `capabilities/`, `icons/`, and `src/` (`commands/`, `sidecar/`, `pocket_tts/`, `expressive_tts/`, `bin/build_lexicon_fst.rs`).
- **`crates/gremlin-protocol/`:** Shared protocol types and encrypted credential helpers consumed by `gremlin-app` (`path = "../gremlin-protocol"`) and `gremlin-radio-mcp`.
- **`crates/gremlin-mcp-tools/`:** Standalone stdio MCP server binary.
- **`crates/gremlin-radio-mcp/`:** Opt-in pure-Rust Pandora radio MCP/daemon binary.

### 4.3 Runtime Assets (`assets/`)
- Tracked subset (controlled by `.gitignore`): `assets/splash.png`.
- Ignored binary/runtime artifacts (hosted in GitHub Release `assets-v1` for CI): `skins/*.wgs` (`skins.zip`), `dict.db` / `dict.db.zst`, `lexicon.fst`, `pocket_tts/` (`pocket_tts.zip`), and local `.kaikki/` download cache.

### 4.4 Scripts (`scripts/`)
- **`scripts/app_scripts/`:** Application build, version bumping, dictionary compilation, IPC parity, hash-gated `dist/` building, and portable release packaging.
- **`scripts/skin_tools/`:** Skin authoring pipeline (`scripts/`, `presets/`, `gimp_plugins/`).

### 4.5 Tests (`tests/`)
- Houses TypeScript unit tests executed via `node --test tests/*.test.ts` (`npm test`), importing directly from `../ui/*.ts`.
- Rust unit and integration tests live alongside their respective crates under `crates/*/src/` and `crates/*/tests/`.

### 4.6 Documentation (`docs/`)
- High-level guides at `docs/` root (`ARCHITECTURE.md`, `CONFIGURATION.md`, `ISSUE_PATTERNS.md`, `REMEDIAL.md`, `WGS_SKIN_BIN_FORMAL_SPEC.md`).
- Formal datasheet-style blueprints under `docs/specs/SPEC-XXX-001.md` (`SPEC-REPO-001.md`, `SPEC-WORK-001.md`).

---

## 5. Consolidated Root Directory & Manifest Contract Table

| Path | Tracked | Owner / Tool | Relative Path Dependencies | Recovery if Deleted |
| :--- | :---: | :--- | :--- | :--- |
| `ui/` | Yes | Vite, `tsc`, ESLint, Biome, `check_ipc_commands.mjs`, `ensure_dist.mjs`, `package_release.py` | `vite.config.ts` (`root: "ui"`), `tsconfig.json` (`ui/**/*.ts`) | Restore from Git |
| `crates/gremlin-app/` | Yes | Cargo, Tauri v2 CLI, `bump_version.py`, `build_dict_db.py`, `check_ipc_commands.mjs` | `frontendDist: "../../dist"`, `gremlin-protocol = { path = "../gremlin-protocol" }` | Restore from Git |
| `crates/gremlin-protocol/` | Yes | Cargo workspace | Referenced by `gremlin-app` and `gremlin-radio-mcp` | Restore from Git |
| `crates/gremlin-mcp-tools/` | Yes | Cargo workspace | Built into `target/<profile>/gremlin-mcp-tools` | Restore from Git |
| `crates/gremlin-radio-mcp/` | Yes | Cargo workspace | Built into `target/<profile>/gremlin-radio-mcp` | Restore from Git |
| `assets/` | Partial | Runtime app, `build_dict_db.py`, `pack_ci_assets.py`, `package_release.py` | `splash.png` tracked; `skins/*.wgs`, `dict.db.zst`, `lexicon.fst`, `pocket_tts/` hosted in `assets-v1` | Git + `gh release download assets-v1` |
| `scripts/` | Yes | Node 24+, Python 3.12+ | Resolves `repoRoot` two levels up from `scripts/app_scripts/` | Restore from Git |
| `tests/` | Yes | `npm test` (`node --test`), CI | Imports from `../ui/...` | Restore from Git |
| `docs/` | Yes | Maintainers, Agents | Referenced by `AGENTS.md` and `README.md` | Restore from Git |
| `work/` | No | `scripts/skin_tools/` | Governed by `SPEC-WORK-001.md` | Local backup only |
| `dist/` | No | `npm run build` / `ensure_dist.mjs` | Embedded by `crates/gremlin-app/tauri.conf.json` | `npm run build` |
| `target/` | No | Cargo | Workspace build cache (`cargo clean` safe) | `cargo build --workspace` |
| `node_modules/` | No | npm | Locked by `package-lock.json` | `npm ci` |
| `release/` | No | `package_release.py` | Output staging for portable `.zip` releases | Re-run `package_release.py` |
| `config.default.json` | Yes | `crates/gremlin-app/src/config.rs`, `package_release.py` | Anchors repo/portable root discovery | Restore from Git |
| `mcp_servers.default.json` | Yes | `crates/gremlin-app/src/sidecar/mcp.rs` | Referenced by `config.default.json` (`mcp.config_path`) | Restore from Git |

---

## 6. Annotated Reference Verification Contract

Every structural change to the repository root `MUST` satisfy the following deterministic verification sequence (mirroring `.github/workflows/ci.yml`):

```powershell
# 1. Frontend type-check, bundle, unit tests, lint, and TS<->Rust IPC parity
npm run build
npm test
npm run check:ipc
npm run lint

# 2. Verify ensure_dist.mjs and package_release.py hash identical frontend inputs
python -c "import pathlib, sys, subprocess; sys.path.insert(0, str(pathlib.Path('scripts/app_scripts').resolve())); import package_release; assert package_release.compute_frontend_input_hash(pathlib.Path('.')) == subprocess.check_output(['node', 'scripts/app_scripts/ensure_dist.mjs', '--print-hash'], text=True).strip()"

# 3. Verify Tauri v2 CLI auto-discovers crates/gremlin-app/tauri.conf.json and Cargo compiles all 4 crates
npx tauri info
cargo check --workspace
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

| Condition | Expected Deterministic Behavior |
| :--- | :--- |
| `dist/` missing during `cargo check` / `cargo build` | Tauri context macro fails loudly unless `mkdir -p dist` or `npm run build` has populated `dist/`. |
| `ui/` and `crates/gremlin-app/src/main.rs` IPC drift | `npm run check:ipc` exits with code `1` listing every unregistered `invoke()` target. |
| `ensure_dist.mjs` and `package_release.py` diverge on frontend directory path | CI input-hash parity check fails immediately with an `AssertionError` showing both SHA-256 digests. |
| `crates/gremlin-app/tauri.conf.json` has wrong `frontendDist` depth | `npx tauri build` fails loudly when resolving `frontendDist` or embeds an empty bundle. |
| `config.default.json` missing from repo or portable root | `AppConfig::load` returns an explicit error naming the missing path and halts (zero silent fallback). |

---

## 8. Appendices

### Appendix A — Root Configuration Files

| File | Role |
| :--- | :--- |
| `Cargo.toml` / `Cargo.lock` | Rust workspace definition (4 crates under `crates/`) and pinned dependency graph. |
| `package.json` / `package-lock.json` | Frontend scripts (`dev`, `build`, `test`, `check:ipc`, `lint`, `tauri`) and Node dependencies. |
| `vite.config.ts` | Vite 8 bundler configuration (`root: "ui"`, `outDir: "../dist"`). |
| `tsconfig.json` | Strict TypeScript compiler configuration (`include: ["ui/**/*.ts"]`). |
| `eslint.config.mjs` / `biome.json` | TypeScript/JS linting and formatting rules targeting `ui/**/*.ts` and `tests/**/*.ts`. |
| `rustfmt.toml` / `deny.toml` | Rust formatting and `cargo-deny` supply-chain/license policy. |
| `pyproject.toml` | Python tooling metadata and Ruff configuration for `scripts/`. |
| `config.default.json` / `mcp_servers.default.json` | Immutable runtime baseline configuration and MCP server registry. |
| `AGENTS.md` | Project contract and engineering invariants for automated agents. |
