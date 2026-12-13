# Changelog

All notable changes to **Word Gremlin** are documented in this file.

## [0.1.2] - 2026-12-13

### Added
- **Third-Party Notices & License Audit (`THIRD_PARTY_NOTICES.md`, `scripts/app_scripts/package_release.py`):** Documented MIT source licensing, Kaikki.org / English Wiktionary `CC BY-SA 4.0` dictionary data, Kyutai Pocket TTS `CC BY 4.0` / `MIT` notices, Google Gemini / Agnes AI / GIMP 3 skin pipeline attribution, `pianobar` (`libpiano`, `MIT`), and vetted Rust/npm dependency licenses; staged and verified `LICENSE` and `THIRD_PARTY_NOTICES.md` in portable release bundles.
- **Interactive Settings Version Pill & Credits Modal (`src/settings/drawer.ts`, `src/styles.css`, `vite.config.ts`):** Converted the Settings header version badge into a clickable pill that opens a Thank-You & Credits overlay displaying the active version, compile-time `__BUILD_DATE__`, maintainers (`Humiditron` & `Antigravity (Google DeepMind)`), and credits for Kyutai Labs, `pianobar`, Kaikki.org & English Wiktionary, Google & Google DeepMind developers, Agnes AI, Harper, `llama.cpp`, Tauri, and GIMP 3.
- **Versioned Portable Zip Packaging (`scripts/app_scripts/package_release.py`):** `--zip` now defaults to `release/WordGremlin-v<version>-Portable.zip` based on `package.json`.

### Changed
- **Standardized Chat Markdown Renderer (`src/chat.ts`, `src/styles.css`, `package.json`):** Replaced the custom regex Markdown parser with `markdown-it-ts` (`v1.1.8`, `MIT`) configured with `html: false`, `linkify: true`, `breaks: true`, `http://`/`https://`-only `validateLink`, `target="_blank" rel="noopener noreferrer"` on anchors, and scoped `.chat-md` theme rules (including blockquotes and tables).
- **Attribution Sync (`README.md`):** Replaced the outdated Webster's dictionary reference with Kaikki.org / English Wiktionary (`CC BY-SA 4.0`) and expanded Acknowledgments & Attribution.

### Fixed
- **Startup Mouse Freeze (`src-tauri/src/main.rs`):** Decoupled the Windows `WH_MOUSE_LL` hook (`gremlin-mouse-hook` thread) from Tauri hit-testing (`gremlin-hittest` thread) via a Win32 auto-reset event (`CreateEventW`/`SetEvent`/`WaitForSingleObject`) and enabled `set_ignore_cursor_events(true)` immediately in `setup()` so WebView2 initialization never stalls global cursor input.
- **Accept Focus Restoration & Auto-Paste (`src-tauri/src/commands/lexical.rs`, `src-tauri/src/clipboard.rs`):** Made foreground focus restoration in `accept_fix` unconditional (even when `auto_paste_on_accept` is `false`), released overlay click-through on the main thread before calling `restore_foreground_window`, added `PeekMessageW` queue initialization, `AllowSetForegroundWindow`, `SwitchToThisWindow` fallback, and mouse-button release waiting before `Ctrl+V` synthesis.
- **Correction Bubble Position Persistence (`src/bubble.ts`):** Preserved user-pinned `DiffBubble` coordinates across `hide()` and auto-anchoring, clamped pinned coordinates against actual bubble dimensions, consolidated `window` drag listeners into the constructor, and hid the bubble before invoking `onAcceptFix`.

## [0.1.1] - 2026-12-13

### Added
- **Portable `.wgs` v1 Skin Archive Format (`src-tauri/src/wgs.rs`, `src-tauri/src/skins.rs`, `src-tauri/src/main.rs`):** Added zero-copy `memmap2` `.wgs` v1 archive reader with strict header, alignment, bounds, and CRC-32 validation, `wgs://` custom URI scheme protocol serving packed PNG frames, `theme.css`, and `manifest.json`, and direct in-memory `voice.safetensors` loading.
- **Supply-Chain & Coverage CI Gates (`.github/workflows/ci.yml`, `deny.toml`):** Added `supply-chain` (`cargo-deny` + `rustsec/audit-check`) and `cargo-llvm-cov` jobs to CI.

### Changed
- **Rust Style-Guide & Pre-Release Hardening:**
  - Replaced `#[allow(dead_code)]` with scoped `#[expect(dead_code, reason = "...")]` attributes across `src-tauri/src/{config.rs,tts.rs,wgs.rs}`.
  - Eliminated remaining production `.unwrap()` / `.expect()` calls in `wgs.rs`, `pocket_tts/download.rs`, and `pocket_tts/weights.rs`.
  - Removed inline `crate::` / `super::` paths and normalized module header ordering across `src-tauri` and `crates/gremlin-radio-mcp`.
  - Added structured `tracing` (`stderr`) logging to `crates/gremlin-radio-mcp`, replacing ad-hoc `eprintln!` calls.
  - Added tracked worker thread `JoinHandle`s (`gremlin-autopaste`, `gremlin-radio-autostart`), immediate `tokio::sync::Notify` shutdown for `sidecar::spawn_idle_reaper`, and documented `AppState` multi-mutex lock ordering (`config` -> `skins` -> `tts`).

## [0.1.0] - 2026-12-11

### Added
- **Persistent MCP Stdio Session Pool (`src-tauri/src/sidecar/mcp.rs`):** Added `McpSessionPool` to `SidecarSupervisor`, keeping `(command, args)` stdio child processes warm across `tools/list` and multi-turn `tools/call` loops with incrementing JSON-RPC `id`s, transparent single-retry respawn on child exit, config-change invalidation, and idle TTL reaping aligned with `idle_unload_seconds`.
- **Structured Rotating Logging (`src-tauri/src/logging.rs`):** Initialized `tracing`, `tracing-subscriber`, and `tracing-appender` in `main.rs` with daily rotating logs in `.word-gremlin/logs/word-gremlin.log`, `RUST_LOG` filtering (`word_gremlin=info,warn` default), and `tracing` spans around LLM chat turns and MCP tool calls (while keeping `mcp_tool_calls.log` JSON-lines for the Settings UI).

### Changed
- **Event-Driven Badge & Radio Watcher (`src-tauri/src/badges.rs`):** Replaced the 400 ms `std::thread::sleep` polling loop with a `notify` (`RecommendedWatcher`) filesystem watcher on `.word-gremlin/` using a bounded 50 ms debounce window and existing snapshot deduplication (retaining a 500 ms polling fallback if OS watcher initialization fails).
- **Diagnostics Cleanup:** Replaced ad-hoc `eprintln!` calls across `main.rs`, `sidecar/mod.rs`, `commands/radio.rs`, and `tts.rs` with structured `tracing` events, and surfaced clipboard/emit diagnostics in `clipboard.rs`.
- **Rust Style & Docs Consolidation:** Standardized `use crate::...` imports, `use`/`mod` header ordering, and `//!` module docstrings across all workspace crates; consolidated `docs/BUILD_AND_TEST.md` into `docs/FOR_DUMMIES.md` and synced `README.md`, `AGENTS.md`, `RELEASE_NOTES.md`, and `RUST_ASSESSMENT.md` for `v0.1.0`.

### Fixed
- **Tray Menu Settings & Chat Visibility (`src-tauri/src/main.rs`, `src/main.ts`):** Opening **Open Settings & Speeds** or **Toggle Chat / HUD** from the system tray now restores `#overlay-root` when hidden, unminimizes/shows/focuses the `main` window, and always reanchors hit regions.

## [0.0.9] - 2026-12-11

### Changed
- **Default Distribution Skin:** Switched `active_skin` in `config.default.json` (and documented defaults in `docs/CONFIGURATION.md` and `docs/SUPPORTED_MODELS.md`) from `"sourCherry"` to `"gremlin"`.
- **Config Cleanup:** Removed the unused `profile` (`"4_gpu_2gb"`) field from `config.default.json`, `AppConfig`, `LlmSettingsDto`, `src/types.ts`, and `docs/CONFIGURATION.md`.
- **Shared `crates/gremlin-protocol` Crate:** Extracted `RadioPlayerState`, `StationEntry`, `WGPH1:` `player.hash` credential storage (`CredsError`), and typed JSON-line IPC (`DaemonCommand`, `DaemonResponse`) into `crates/gremlin-protocol`, removing duplicated protocol/crypto code between `src-tauri/src/commands/radio.rs` and `crates/gremlin-radio-mcp`.
- **Typed Error & Command Boundaries:** Added `PandoraError` (with `AuthExpired` replacing `(1001)` substring matching) in `crates/gremlin-radio-mcp/src/pandora.rs` and `SidecarError` in `src-tauri/src/sidecar/mod.rs`; updated `SidecarSupervisor::{update_config, set_allow_web}` to surface `materialize_mcp_if_enabled` errors instead of discarding them.
- **Tauri Request Structs:** Replaced flat multi-argument signatures in `save_llm_settings` (`SaveLlmSettingsRequest`), `save_tts_settings` (`SaveTtsSettingsRequest`), and `TtsSupervisor::speak_stream` (`SpeakContext`), updating `src/main.ts` payloads and removing `clippy::too_many_arguments` suppressions.
- **Tooling, CI & Dependency Hygiene:** Added `.github/workflows/ci.yml` (`cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run build`), declared `rust-version = "1.88"` in `[workspace.package]`, and trimmed `crates/gremlin-mcp-tools` `tokio` features from `"full"` to `["rt-multi-thread", "macros", "io-std", "time", "process"]`.

### Fixed
- **Radio Daemon TCP Read/Write Timeouts & State Persistence:** Added 5-second `set_read_timeout`/`set_write_timeout` on accepted `TcpStream` connections in `crates/gremlin-radio-mcp` `run_daemon` to prevent half-open client stalls, and surfaced `write_json_atomic` errors in `DaemonEngine::save_state`.

## [0.0.8] - 2026-12-11

### Fixed
- **Settings & Chat Scroll Rendering Glitch:** Isolated `.config-scroll` and `.chat-log` into dedicated composited GPU layers (`transform: translateZ(0)`, `will-change: scroll-position`, `contain: layout style paint`, `overscroll-behavior: contain`), gave `#chat-drawer` an opaque `--gremlin-bg` backing, added `contain: layout style` to `.config-accordion`, throttled `hue_cycle` `:root` CSS variable updates to `>= 50 ms`, paused live hue DOM/variable mutations during active `.config-scroll` scrolling and when `Theme & Colors` is collapsed, and closed the floating skin picker menu on scroll.
- **Radio & Settings UI Styling/State:** Fixed undefined `.config-input-row` / `.config-status-line` classes and missing `.config-input` styling in `src/settings/radio_section.ts`, and ensured `stopBtn` re-enables on stop errors.
- **Frontend Error Propagation & Input Debouncing:** Added `try/catch` error reporting in `src/settings/tts_section.ts`, `src/bubble.ts` (`performAccept` and `+Dict`), and `src/settings/speeds_section.ts`, and moved FPS slider persistence from `oninput` to `onchange` to avoid rapid disk writes while dragging.
- **Backend MCP, Radio & Sidecar Hardening:** Fixed `remove_user_mcp_server` error message when removing `radio`, generated unique fallback `call_<idx>` IDs and returned tool errors to the LLM in `sidecar/chat.rs`, ensured `SidecarSupervisor::update_config` / `set_allow_web` stop the sidecar on `host`/`port`/`enabled`/`mcp` changes and re-materialize `mcp_servers.runtime.json`, masked Pandora passwords over Tauri IPC (`has_password`), converted blocking radio daemon commands (`radio_control`, `badge_click`, `relaunch_radio_daemon`, `stop_radio_daemon`) to `async` with `spawn_blocking`, and gated `radio_state.json` reads in `badges.rs` on file metadata changes.
- **Documentation & Attribution Sync:** Updated `docs/ARCHITECTURE.md` and `docs/SUPPORTED_MODELS.md` to match `v0.0.8` defaults, UI labels, and HSV slider bounds, and added `pianobar` (`https://codeberg.org/purplesym/pianobar`) attribution for the C-to-Rust `libpiano` port across `README.md`, `docs/ARCHITECTURE.md`, and `crates/gremlin-radio-mcp`.
- **Rust Style, Clippy & Privacy Docs:** Applied workspace `rustfmt` formatting, updated `rustfmt.toml` for warning-free stable `rustfmt` runs, resolved all 5 Clippy errors in `crates/gremlin-radio-mcp` (`blowfish.rs` and `creds.rs`), added an explicit zero-telemetry **Privacy & Data Handling** section to `README.md`, and added `docs/BUILD_AND_TEST.md` and `RUST_ASSESSMENT.md`.
- **Chat Controls, One-Shot Action Preview & Voice Pipeline Cleanup:** Added a **New Chat** clear button and per-message `×` delete controls in `src/chat.ts` wired to `clear_chat_history` and `delete_chat_message` (`src-tauri/src/commands/llm.rs`, `src-tauri/src/sidecar/mod.rs`), updated `onSetStateFps` in `src/main.ts` so action speed previews play once and return to `idle`, simplified `scripts/skin_tools/scripts/create_voice.py` (removing `--rate`, `--temp`, `--steps`, `--eos-threshold`, `--frames-after-eos`) to export raw reference audio KV-caches directly, aligned all `skins/*/skin.json` `voice_params` to the stock `english_18m_refl_2026-10` profile (`temperature: 0.3`, `sampler_decode_steps: 1`), and added the 54-char title block to `src-tauri/build.rs`.

## [0.0.7] - 2026-12-10

### Added
- **Two-Section MCP Tools Manager (`Settings → MCP Tools Manager`):**
  - **Section A (Built-in Tools):** Toggle `mcp.enabled`, `allow_web`, and individual `gremlin_tools` (`dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, `web_dict_lookup`, `wiki_lookup`).
  - **Section B (User MCP Servers):** Dropdown selector for `mcp_servers.default.json` entries, live `tools/list` schema discovery, per-server and per-tool toggles, and an in-app form to add or remove custom stdio MCP servers.
- **LLM Sampling & Generation Controls (`Settings → LLM & Models`):** Persistent sliders for `temperature`, `top_k`, `top_p`, and `max_tokens` (with automatic reasoning-model temperature guard).
- **Pocket TTS Runtime Controls (`Settings → Voice & TTS`):** Persistent runtime sliders for pitch-preserving playback `speed` (`0.5×–2.0×` via speech-optimized WSOLA time-stretching), `temperature`, `sampler_decode_steps`, `noise_clamp`, and `eos_threshold`.
- **Settings Version Badge:** Displays the active application version (`v0.0.7`) in the Settings drawer header.
- **Cross-Platform `llama.cpp` Release Matching:** Added Linux and macOS release asset matchers alongside Windows in the backend installer.
- **New App Icon:** High-contrast Pen Nib + Red Spellcheck Squiggle icon (`src-tauri/icons/icon.png`, `32x32.png`, `128x128.png`, `128x128@2x.png`, `icon.ico`).
- **Toggleable Multi-Turn Chat Memory (`src-tauri/src/sidecar/{mod.rs,chat.rs}`, `src/chat.ts`):** Added a rolling 6-turn `chat_history` buffer for `chat_completion` (keeping `smart_fix` single-turn) with a **🧠** header toggle (`set_chat_context` / `clear_chat_history`).
- **Pure-Rust Pandora Core & Extended Chat-Floor UI Player (`crates/gremlin-radio-mcp`):**
  - Ported `pianobar`'s `libpiano` protocol into pure Rust (`blowfish.rs`, `pandora.rs`, `creds.rs`)—no external `pianobar.exe` binary required.
  - Added encrypted credential storage in `.word-gremlin/player.hash` (`WGPH1:` SHA-256 keystream + MAC, with `PANDORA_USER`/`PANDORA_PASSWORD` env precedence) and removed plaintext credential storage.
  - Added stdio MCP server + `--daemon` core (`127.0.0.1:<port>`) exposing 6 tools (`radio_now_playing`, `radio_play_station`, `radio_skip`, `radio_rate`, `radio_playback`, `radio_quit`), auto-enabled when Radio MCP is toggled on.
  - Extended the chat window floor (`src/chat.ts`) with a themed HTML5 `<audio>` player (album art, live time/progress bar, station dropdown, Play/Pause, Skip, Love, Ban, Volume slider, and Quit `⏹`) plus a 1-click **🎵** header launcher and **Settings → Radio & Music (Pandora)** (`src/settings/radio_section.ts`) with `▶ Launch` / `↻ Relaunch`, `⏹ Stop`, and live `● Running` / `○ Stopped` status.

### Changed
- **Modular Architecture:**
  - Split `src-tauri/src/sidecar.rs` into `sidecar/{mod.rs,process.rs,installer.rs,mcp.rs,chat.rs}`.
  - Extracted Tauri IPC handlers from `src-tauri/src/main.rs` into `commands/{mod.rs,skin.rs,lexical.rs,llm.rs,mcp.rs,tts.rs}`.
  - Split `src/config_drawer.ts` into modular sections under `src/settings/`.
- **Performance & Tool Calling:**
  - Reuses a persistent `Mutex<Connection>` SQLite handle in `lexical.rs` instead of reopening `dict.db` per lookup.
  - Runs stdio MCP calls inside `tokio::task::spawn_blocking` with JSON-RPC `id` matching, removes the `prompt_wants_tools` keyword gate, and raises the multi-turn tool loop cap to 5 turns.
- **Dynamic Skin Prompts:** Removed hardcoded MCP tool lists from `skins/*/skin.json` `persona.system_prompt`; enabled tools are injected dynamically at chat time.
- **Theme & Deployment Defaults:** Aligned `src/styles.css` to `--gremlin-*` CSS variables and set `hue_cycle`, `mcp.allow_web`, and `tts.auto_speak` defaults to `false`.
- **Documentation:** Revamped `README.md`, `AGENTS.md`, `docs/ARCHITECTURE.md`, `docs/CONFIGURATION.md`, and `docs/SKIN_PIPELINE.md`.

## [0.0.6] - 2026-12-01

### Added
- Initial release with Tier 1 (`symspell` + SQLite `dict.db`) and Tier 2 (`harper-core`) deterministic spellcheck, lazy `llama.cpp` sidecar + remote providers, Kyutai Pocket TTS v4.0 (`18M`, `q8_0`), and 4 hot-reloadable pixel-art skins (`gremlin`, `sourCherry`, `kitty`, `cybernetic`).
