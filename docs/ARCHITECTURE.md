# Word Gremlin Architecture Specification

**Status:** Production Baseline (`0.1.2`)  
**Target Hardware:** CPU-Only or Entry GPU (`x86_64` Windows primary; Linux/macOS release matchers), 4 GB – 8 GB System RAM  

## 1. Architectural Vision & Hard Constraints

Word Gremlin is a local, deterministic-first desktop mascot and writing co-pilot. It monitors clipboard activity for typos and grammar mistakes with near-zero latency, provides an instant hotkey-summoned chat/scratchpad HUD, supports hot-reloadable pixel-art skin packs, and exposes a configurable two-section MCP tool system inside Chat Mode.

### 1.1 Engineering Guardrails
1. **Local-First / Zero Telemetry:** No analytics or crash reporters. Tier 1/2 lexical inspection and Pocket TTS synthesis run 100% locally in-process; remote LLM providers and `--allow-web` MCP lookups are strictly opt-in.
2. **Hard Determinism on the Fast Path:** Passive clipboard inspection and single-word lookups run strictly through deterministic engines (memory-mapped `fst` `lexicon.fst` + persistent SQLite `dict.db` + `harper-core`) in `< 15 ms` with zero LLM or MCP calls.
3. **Strict Memory Budgets:**
   * **Idle / Deterministic-Only Mode:** `< 65 MB` total RSS RAM (`llama-server` unloaded).
   * **4 GB – 8 GB Hardware Profiles:** Lazy-loaded `llama-server` with idle TTL reaping (`idle_unload_seconds`).
4. **Lightweight Stdio MCP:** Built-in tools compile into a single Rust binary (`gremlin-mcp-tools`), while user-installed stdio MCP servers are managed and inspected asynchronously via `tokio::task::spawn_blocking` with JSON-RPC `id` matching.
5. **Truthful Health & Validation Checks:** Startup diagnostics verify binary presence, SQLite schema integrity, GGUF magic bytes, and `llama-server` `/health` readiness without silent fallbacks.

## 2. System Topology

* **Frontend (`src/` — Vanilla TypeScript + HTML5 Canvas + CSS):**
  * Transparent, always-on-top overlay with decoupled OS-level cursor hit-testing (`gremlin-mouse-hook` signaling `gremlin-hittest`).
  * `animator.ts` (sprite sheet state machine), `bubble.ts` (persistent-position diff/dictionary popover), `chat.ts` (`markdown-it-ts` LLM + MCP trace drawer), `theme_color.ts` (HSV hue cycling + `--gremlin-*` CSS vars), and modular `src/settings/*` (`drawer.ts` with clickable credits modal, `general_section.ts`, `mcp_section.ts`, `llm_section.ts`, `tts_section.ts`, `theme_section.ts`, `speeds_section.ts`).
* **Core Daemon (`src-tauri/src/` — Rust + Tauri v2):**
  * `logging.rs`: Structured `tracing` + `tracing-appender` daily rotating logs under `.word-gremlin/logs/`.
  * `commands/*`: Modular Tauri IPC handlers (`skin.rs`, `lexical.rs`, `llm.rs`, `mcp.rs`, `tts.rs`, `radio.rs`).
  * `lexical.rs`: Persistent `Mutex<Connection>` SQLite handle (`dict.db`, auto-inflated from `dict.db.zst`) + memory-mapped `fst` (`lexicon.fst`) + `harper-core`.
  * `clipboard.rs`: Clipboard listener with noise/code filter, unconditional Win32 foreground focus restoration on Accept, and optional `Ctrl+V` auto-paste.
  * `skins.rs` + `wgs.rs`: Hot-reloadable `.wgs` v1 skin archive loader (`wgs://` custom URI scheme protocol serving zstd-compressed PNG frames, `theme.css`, `manifest.json`, and 64-byte-aligned raw `voice.safetensors` buffers via `memmap2`).
  * `sidecar/*`: Modular LLM & MCP supervisor:
    * `mod.rs`: `SidecarSupervisor`, logging, idle reaper.
    * `process.rs`: `llama-server` preflight, spawn, health check, stop.
    * `installer.rs`: Cross-platform `llama.cpp` GitHub release scraper & GGUF downloader.
    * `mcp.rs`: Two-section MCP overview inspection, persistent `McpSessionPool` stdio JSON-RPC client (lazy spawn, crash respawn, idle reaping), server add/remove, and `mcp_servers.runtime.json` materialization.
    * `chat.rs`: 5-turn multi-tool chat loop, dynamic system-prompt tool injection, `temperature`/`top_k`/`top_p`/`max_tokens` sampling, and `smart_fix`.
  * `tts.rs` + `pocket_tts/`: In-process Kyutai Pocket TTS v4.0 (`18M`, `q8_0`) with runtime voice parameter overrides and streaming audio chunks.
* **Built-in MCP Server (`crates/gremlin-mcp-tools/`):**
  * Rust stdio binary exposing `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus `--allow-web`-gated `web_dict_lookup` and `wiki_lookup`.
* **Pure-Rust Pandora Radio MCP (`crates/gremlin-radio-mcp/`) & State Watcher (`src-tauri/src/badges.rs`):**
  * `gremlin-radio-mcp` implements a pure-Rust port of `libpiano` (Blowfish-ECB + Pandora HTTPS JSON API, adapted from [`pianobar`](https://codeberg.org/purplesym/pianobar)) (`blowfish.rs`, `pandora.rs`, plus shared `gremlin-protocol`) with encrypted `.word-gremlin/player.hash` credentials, structured `tracing` logging to `stderr`, a detached `--daemon` core (`127.0.0.1:<port>`), and a stdio MCP server exposing `radio_now_playing`, `radio_play_station`, `radio_skip`, `radio_rate`, `radio_playback`, and `radio_quit`.
  * `badges.rs` watches `.word-gremlin/radio_state.json` (emitting `gremlin://radio-state`) and `.word-gremlin/badges/*.json` via `notify` (`ReadDirectoryChangesW` on Windows) with a 50 ms debounce and snapshot deduplication so both agent MCP calls and the extended chat-floor `<audio>` player (`src/chat.ts`) stay synchronized with zero idle polling.

## 3. Repository Layout

```text
word-gremlin/
├── AGENTS.md
├── CHANGELOG.md
├── README.md
├── RELEASE_NOTES.md
├── RUST_ASSESSMENT.md
├── THIRD_PARTY_NOTICES.md
├── TODO.md
├── config.default.json
├── deny.toml
├── mcp_servers.default.json
├── package.json
├── rustfmt.toml
├── tsconfig.json
├── vite.config.ts
├── crates/
│   ├── gremlin-mcp-tools/
│   ├── gremlin-protocol/
│   └── gremlin-radio-mcp/
├── docs/
│   ├── ARCHITECTURE.md
│   ├── CONFIGURATION.md
│   ├── FOR_DUMMIES.md
│   ├── SKIN_PIPELINE.md
│   ├── SUPPORTED_MODELS.md
│   └── WGS_SKIN_BIN_FORMAL_SPEC.md
├── scripts/
│   ├── app_scripts/
│   │   ├── build_dict_db.py
│   │   ├── bump_version.py
│   │   ├── gremlin.py
│   │   └── package_release.py
│   └── skin_tools/
├── skins/
│   ├── cybernetic.wgs
│   ├── gremlin.wgs
│   ├── kitty.wgs
│   └── sourCherry.wgs
├── src/
│   ├── index.html
│   ├── styles.css
│   ├── main.ts
│   ├── animator.ts
│   ├── bubble.ts
│   ├── chat.ts
│   ├── config_drawer.ts
│   ├── theme_color.ts
│   ├── types.ts
│   └── settings/
│       ├── drawer.ts
│       ├── ui_helpers.ts
│       ├── general_section.ts
│       ├── mcp_section.ts
│       ├── llm_section.ts
│       ├── radio_section.ts
│       ├── tts_section.ts
│       ├── theme_section.ts
│       └── speeds_section.ts
└── src-tauri/
    ├── Cargo.toml
    ├── tauri.conf.json
    ├── capabilities/default.json
    ├── icons/
    └── src/
        ├── main.rs
        ├── badges.rs
        ├── clipboard.rs
        ├── config.rs
        ├── lexical.rs
        ├── logging.rs
        ├── skins.rs
        ├── tts.rs
        ├── wgs.rs
        ├── bin/
        │   └── build_lexicon_fst.rs
        ├── commands/
        │   ├── mod.rs
        │   ├── skin.rs
        │   ├── lexical.rs
        │   ├── llm.rs
        │   ├── mcp.rs
        │   ├── radio.rs
        │   └── tts.rs
        ├── sidecar/
        │   ├── mod.rs
        │   ├── process.rs
        │   ├── installer.rs
        │   ├── mcp.rs
        │   └── chat.rs
        └── pocket_tts/
```
