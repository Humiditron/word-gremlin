# Master Specification: Desktop Spellcheck Co-Pilot ("Word Gremlin")
**Document ID:** `SPEC-DESK-SPELL-003`  
**Status:** Production Bootstrap Baseline  
**Target Hardware:** CPU-Only (`x86_64` Windows/Linux & `aarch64` Raspberry Pi), 4 GB - 8 GB System RAM  
**Primary Environments:** Windows 10/11 (Native GUI), Linux Desktop / Raspberry Pi OS (Native GUI), WSL2 (Backend compilation & CLI test harness)

---

## 1. Architectural Vision & Hard Constraints
Word Gremlin is a local, deterministic-first desktop mascot and writing co-pilot. It monitors clipboard activity for typos and grammar mistakes with near-zero latency, provides an instant hotkey-summoned chat/scratchpad HUD, supports hot-reloadable visual/persona skin packs (including pixel-art sprite strips), and exposes tightly scoped Model Context Protocol (MCP) tool calling inside Chat Mode.

### 1.1 Non-Negotiable Engineering Guardrails
1. **Zero Cloud / Zero Telemetry:** No external HTTP calls, analytics, crash reporters, or cloud LLM fallbacks. All execution happens on `127.0.0.1` or in-process.
2. **Hard Determinism on the Fast Path:** Passive clipboard inspection and single-word lookups must never invoke an LLM or MCP tools. They run strictly through deterministic engines (`symspell` + SQLite dictionary + `harper-core`) in `< 15 ms`.
3. **Strict Memory Budgets:**
   * **Idle / Deterministic-Only Mode:** `< 65 MB` total RSS RAM (`llama-server` unloaded).
   * **4 GB Hardware Profile (e.g., Raspberry Pi):** `< 1.4 GB` total RSS RAM (`Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` or `Llama-3.2-3B-Instruct-Q4_K_M.gguf` with `-c 1024`).
   * **8 GB Hardware Profile (Standard Laptop):** `< 2.6 GB` total RSS RAM (`Llama-3.2-3B-Instruct-Q4_K_M.gguf` or `Phi-4-Mini-Q4_K_M.gguf` with `-c 2048`).
4. **No Heavy Runtimes for MCP:** Community `npx`/Node.js or heavy Python MCP servers are prohibited on the default bundle. Built-in MCP tools compile as a single lightweight Rust stdio binary (`gremlin-mcp-tools`, `< 6 MB` RSS RAM) using `rmcp`.
5. **Truthful Health & Validation Checks:** Startup diagnostics and test harnesses must verify actual binary presence, SQLite schema integrity, model GGUF magic bytes, and `llama-server` HTTP `/health` readiness without mocking or stubbing pass states.

---

## 2. System Topology
* **Frontend (Tauri v2 WebView):** Transparent, always-on-top, frameless overlay running an HTML5 Canvas pixel-art sprite animator, compact diff bubble, and hotkey chat/scratchpad drawer (`Ctrl + Shift + Space`).
* **Core Daemon (Rust Backend):**
  * **Tier 1 (`< 2 ms`, Zero AI):** `symspell` frequency dictionary lookup + `rusqlite` local dictionary (`dict.db`).
  * **Tier 2 (`< 10 ms`, Zero AI):** `harper-core` offline grammar linter for multi-word text.
  * **OS Hooks:** Clipboard listener with noise/code filter + auto-paste + global shortcut + click-through hit-testing.
  * **Skin Manager:** Hot-reloadable skin pack loader (`skin.json` + `theme.css` + PNG sprite sheets).
  * **Sidecar Supervisor:** Lazy-starts `llama-server` on `127.0.0.1:8080` and unloads after idle TTL.
* **Tier 3 AI Sidecar (`llama-server`):** CPU-only (`--n-gpu-layers 0`) inference with `--mcp-servers-config` pointing to `gremlin-mcp-tools`.
* **MCP Tool Server (`gremlin-mcp-tools`):** Rust stdio binary exposing `dict_lookup`, `user_dict_add`, `notes_append`, and `notes_search`.

---

## 3. Repository Scaffolding Layout
```text
word-gremlin/
├── AGENTS.md
├── README.md
├── config.default.json
├── mcp_servers.default.json
├── package.json
├── tsconfig.json
├── docs/
│   ├── SPEC-DESK-SPELL-003.md
│   └── SPEC-SKIN-PIXEL-AI-004.md
├── scripts/
│   ├── generate_placeholder_sprites.py
│   └── build_dict_db.py
├── skins/
│   └── gremlin_default/
│       ├── skin.json
│       ├── theme.css
│       └── sprites/
├── src/
│   ├── index.html
│   ├── styles.css
│   ├── main.ts
│   ├── animator.ts
│   ├── bubble.ts
│   └── chat.ts
├── src-tauri/
│   ├── Cargo.toml
│   ├── tauri.conf.json
│   ├── capabilities/default.json
│   └── src/
│       ├── main.rs
│       ├── config.rs
│       ├── lexical.rs
│       ├── clipboard.rs
│       ├── sidecar.rs
│       └── skins.rs
└── crates/
    └── gremlin-mcp-tools/
        ├── Cargo.toml
        └── src/main.rs
```

---

## 4. Subsystem Contracts & Execution Phases
* **Phase 1:** Workspace setup, sprite & dictionary generation scripts (`scripts/generate_placeholder_sprites.py`, `scripts/build_dict_db.py`), and `lexical.rs` unit tests.
* **Phase 2:** `gremlin-mcp-tools` stdio server implementation and JSON-RPC integration tests (including path-traversal checks).
* **Phase 3:** Tauri transparent overlay, click-through hit-testing, clipboard sentinel, and Canvas sprite/diff bubble UI.
* **Phase 4:** `llama-server` lazy sidecar lifecycle, idle reaper, and hotkey chat drawer.
