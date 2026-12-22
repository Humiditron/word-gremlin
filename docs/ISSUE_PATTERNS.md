# Word Gremlin — Issue Pattern Log

Persistent register of recurring defect patterns discovered during codebase audits. Use the **Detection Heuristic** column in future sweeps to verify regressions stay out and track open architectural refactors.

---

## Pattern Index

| ID | Category | Severity | Status | Summary |
| --- | --- | --- | --- | --- |
| `WG-PAT-001` | IPC / Threading | High | Fixed | Synchronous `#[tauri::command] fn` performing disk I/O, mutex waits, or subprocess calls on the WebView UI thread. |
| `WG-PAT-002` | Frontend State | High | Fixed | Missing monotonic request-sequence guard (`reqSeq`) on overlapping async settings saves. |
| `WG-PAT-003` | Concurrency / State | High | Fixed | Overloading `loaded: false` for `TryLockError::WouldBlock`, causing UI clobbering during warmup/synthesis. |
| `WG-PAT-004` | Locking / Deadlock | High | Fixed | Lock-order inversion violating canonical `config -> skins -> tts` order (`src-tauri/src/main.rs:91`). |
| `WG-PAT-005` | Frontend State | Medium | Fixed | Optimistic UI state mutation before IPC confirmation without rollback on error. |
| `WG-PAT-006` | Architecture / I/O | Medium | Fixed | Global `Mutex<AppConfig>` + synchronous `cfg.save()` on every control toggle. |
| `WG-PAT-007` | Architecture / Sidecar | Medium | Fixed | Unscoped `sidecar.update_config()` triggering teardown/materialization on unrelated settings changes. |
| `WG-PAT-008` | Performance / IPC | Medium | Fixed | Heavy `preflight_check()` (disk writes + GGUF header reads) executed inside `sidecar_status`. |
| `WG-PAT-009` | Audio / State Machine | Medium | Fixed | Uncoordinated radio `squelchedByTts` state fighting manual pause/skip actions during speech. |
| `WG-PAT-010` | Startup Latency | Low | Fixed | Serial `await invoke(...)` waterfall during frontend bootstrap. |
| `WG-PAT-011` | CI / Supply Chain | High | Fixed | Lockfile drift (`npm ci`) and forked Git source mismatch in `deny.toml`. |
| `WG-PAT-012` | Window Lifecycle | Medium | Fixed | Async `onCloseRequested` handler running cleanup without `preventDefault()` + re-entrancy guard before WebView teardown. |
| `WG-PAT-013` | Tauri ACL / Security | Medium | Fixed | Calling `window.destroy()` without `"core:window:allow-destroy"` in `capabilities/default.json`. |
| `WG-PAT-014` | Cross-Language Sync | Low | Mitigated | Duplicated window/widget ID validation constants across TypeScript and Rust without shared codegen. |
| `WG-PAT-015` | Frontend / Error Handling | High | Fixed | Silent `.catch(() => {})` (26) and empty `catch {}` (6) hiding runtime/IPC errors, including dead `radio_squelch`. |
| `WG-PAT-016` | Memory / Resource | High | Fixed | Unbounded `read_to_end` decompression (`.wgs`), full-file log reads (`mcp_tool_calls.log`, `llama-server`), and uncapped HTTP body reads. |
| `WG-PAT-017` | Network / Timeouts | High | Fixed | `reqwest` clients setting only `connect_timeout` (no total/read timeout) or falling back to untimed `Client::new()`. |
| `WG-PAT-018` | Frontend Lifecycle | Medium | Fixed | Discarded Tauri `UnlistenFn` handles (14) and global `window.addEventListener` calls (36 across `src/`) with zero `removeEventListener` cleanup. |
| `WG-PAT-019` | IPC / Threading | Medium | Fixed | Residual synchronous `#[tauri::command] fn` handlers (`get_tool_call_logs`, `sidecar_stop`, `accept_fix`) doing blocking I/O or waits on the UI thread. |
| `WG-PAT-020` | Rust / Error Handling | Medium | Fixed | Swallowed thread-spawn, atomic disk write, socket timeout, and parse errors via `let _ =` (96 high-signal), `.ok()` (43), and `Err(_) =>` (11). |
| `WG-PAT-021` | Cross-Language Drift | Medium | Fixed | Missing Rust IPC command (`radio_squelch`, fixed), 6 intentional host/reserved Rust commands verified by `npm run check:ipc`, and stale `0.0.4` literal in `bump_version.py` (fixed). |
| `WG-PAT-022` | Windows / Subprocesses | Medium | Fixed | Missing `CREATE_NO_WINDOW` on `reg.exe`, Windows Job Objects for daemons, and Python `shell=True` / unchecked `subprocess.run`. |
| `WG-PAT-023` | Panic / Crash Paths | Low | Fixed | Unchecked mmap/string slicing and allowed narrowing casts under `panic = "abort"`, plus 8 TS `!.` non-null assertions. |
| `WG-PAT-024` | Python Tooling | Low | Fixed | Silent `except ...: pass/continue` blocks (3), non-atomic direct file writes, 2 unclosed `sqlite3.connect` handles, and CWD-relative `--out-dir` defaults. |
| `WG-PAT-025` | Vite / Build Hygiene | Medium | Fixed | `__BUILD_DATE__` + `emptyOutDir: true` + unconditional `beforeBuildCommand` rewriting `dist/` (and wiping `.input-hash`), plus 329 KB `panels` bundle bloat. |
| `WG-PAT-026` | Frontend Async Races | Medium | Fixed | Residual async handlers missing `reqSeq` guards (`weather`, `theme`, `speeds`, `drawer`) and 66 unhandled `void ...()` promise calls without `.catch()`. |
| `WG-PAT-027` | Tauri Security | Medium | Fixed | `tauri.conf.json` sets `"csp": null` alongside `"withGlobalTauri": true`, leaving WebView without a Content Security Policy. |
| `WG-PAT-028` | Frontend / Contract Drift | Low | Fixed | Duplicated `MainEvent` and `PanelsAction` discriminated unions copy-pasted across `src/main.ts` and `src/panels.ts`. |
| `WG-PAT-029` | Windows / Resource Lifecycle | Medium | Fixed | `SizeCappedLogWriter::rotate()` calls `fs::rename` while `self.file` still holds an open Windows handle; `.part` download files lack RAII cleanup on mid-stream error. |
| `WG-PAT-030` | Build / Hash Drift | Low | Fixed | `package_release.py` hashed stale root `index.html` and omitted `WG_BUILD_DATE`, diverging from `ensure_dist.mjs` on `dist/.input-hash`. |

---

## Detailed Pattern Notes

### `WG-PAT-001`: Blocking Work Inside Synchronous Tauri Commands
- **Root Cause**: In Tauri v2, a non-`async` `#[tauri::command] fn` executes on the main WebView event-loop thread—similar in Win32 C/C++ to performing blocking file I/O or `WaitForSingleObject` inside `WndProc`.
- **Fixed (2026-12-21)**: Converted to `async` + `tokio::task::spawn_blocking`:
  - `src-tauri/src/commands/tts.rs`: `get_tts_status`, `save_tts_settings`
  - `src-tauri/src/commands/llm.rs`: `save_llm_settings`, `list_model_profiles`
  - `src-tauri/src/commands/skin.rs`: `reload_skin`
  - `src-tauri/src/commands/mcp.rs`: `set_allow_web`
  - `src-tauri/src/commands/radio.rs`: `save_radio_settings`
  - `src-tauri/src/commands/weather.rs`: `save_weather_settings`
  - `src-tauri/src/commands/lexical.rs`: `inspect_text`, `add_user_word`
- **Fixed (2026-12-21 — Pass 2)**:
  - `src-tauri/src/commands/skin.rs`: `get_active_skin`, `list_skins`, `get_skin_preview`, `save_mascot_position`, `save_panel_position`, `save_theme_color`, `save_state_fps`, `save_skin_scale`
  - `src-tauri/src/commands/lexical.rs`: `set_clipboard_watch`, `set_auto_paste`, `save_bubble_auto_hide`
- **Detection Heuristic**: Search `src-tauri/src/commands/` for `^pub fn ` near `cfg.save(`, `.lock(`, `fs::`, or `update_config(`.

### `WG-PAT-002`: Missing Request Sequence Guards on Async UI Saves
- **Root Cause**: Rapid checkbox/slider interactions send overlapping IPC saves. Without a monotonic `reqSeq` counter (comparing the request ID against the latest ID before committing the response), an older response arriving late overwrites newer DOM state.
- **Fixed (2026-12-21)**:
  - `src/settings/tts_section.ts`: `saveReqSeq` in `persistTtsSettings()`
  - `src/settings/mcp_section.ts`: `saveReqSeq` in `persistOverviewChanges()`
  - `src/settings/radio_section.ts`: `saveReqSeq` in `persistSettings()`
  - `src/settings/llm_section.ts`: `saveReqSeq` in `saveLlmConfig()` (alongside existing `remoteModelReqSeq`)
- **Detection Heuristic**: Review every `async` handler in `src/settings/*.ts` that calls `this.set*(...)` after an `await this.handlers.*`.

### `WG-PAT-003`: Overloading `loaded: false` for Busy Mutexes (`WouldBlock`)
- **Root Cause**: `TtsSupervisor::status()` returned `loaded: false` when `self.state.try_lock()` hit `WouldBlock`, making the frontend confuse `"actively loading"` or `"actively speaking"` with `"not loaded"`.
- **Fixed (2026-12-21)**:
  - Added `is_loading: AtomicBool` with RAII `LoadingGuard` and single-flight `compare_exchange` in `src-tauri/src/tts.rs`.
  - Added `last_loaded: AtomicBool` snapshot on `TtsSupervisor` (`src-tauri/src/tts.rs`) updated on successful `try_lock()` and returned on `TryLockError::WouldBlock`.
  - Added `loading: bool` to `TtsStatus` in Rust and TypeScript (`src/types.ts`).
  - Updated `src/settings/tts_section.ts` and `src/main.ts` to preserve loading state and prevent duplicate warmups.
- **Detection Heuristic**: Grep for `TryLockError::WouldBlock` and check whether callers can distinguish `busy` from `unloaded`.

### `WG-PAT-004`: Lock-Order Inversion
- **Root Cause**: Canonical lock order in `src-tauri/src/main.rs:91` is `config -> skins -> tts`. `reload_skin` held `skins` while locking `config`.
- **Fixed (2026-12-21)**: Scoped `skins` lock inside `spawn_blocking` so it drops before `config` is locked (`src-tauri/src/commands/skin.rs`).
- **Detection Heuristic**: Search for functions acquiring more than one of `state.config`, `state.skins`, `state.tts` without closing braces between them.

### `WG-PAT-005`: Optimistic UI Mutation Without Error Rollback
- **Root Cause**: `McpSection` mutated `this.overview` immediately before `onSaveMcpSettings()` confirmed success. On failure, UI state diverged from persisted config.
- **Fixed (2026-12-21)**: `catch` block in `McpSection.persistOverviewChanges()` now calls `void this.refresh()` to re-sync from host state.
- **Detection Heuristic**: Check checkbox/toggle `onchange` handlers that mutate cached model objects prior to `await`.

### `WG-PAT-006`: Synchronous `cfg.save()` Across 14+ Handlers
- **Root Cause**: Every toggle/slider immediately writes `config.user.json` to disk, risking brief stalls under Windows Defender/antivirus scanning and out-of-order concurrent writes.
- **Fixed (2026-12-21)**: Added a single background `wg-config-writer` thread (`CONFIG_SAVE_DEBOUNCE_MS = 150`) with `AppConfig::save_debounced()` and `AppConfig::flush_pending_saves()` called from `quit_app` (`src-tauri/src/config.rs`, `src-tauri/src/main.rs`). Switched high-frequency writers in `src-tauri/src/commands/skin.rs` and `src-tauri/src/commands/lexical.rs` to `save_debounced()`.

### `WG-PAT-007`: Unscoped `sidecar.update_config()` Calls
- **Root Cause**: `update_config()` unconditionally called `materialize_mcp_if_enabled()` even when unrelated weather/radio settings changed.
- **Fixed (2026-12-21)**: Gated `invalidate_preflight_cache()` and `materialize_mcp_if_enabled()` inside `SidecarSupervisor::update_config()` (`src-tauri/src/sidecar/mod.rs`) behind `if should_stop || mcp_changed`.

### `WG-PAT-008`: Heavy Filesystem Preflight Inside `sidecar_status`
- **Root Cause**: `src-tauri/src/sidecar/process.rs:199` ran `preflight_check()` (writing `mcp_servers.runtime.json` and reading GGUF headers) on every status refresh.
- **Fixed (2026-12-21)**: Added `cached_preflight: Mutex<Option<Result<(), String>>>` on `SidecarSupervisor` and `cached_preflight_summary()` called by `status()`, invalidated on runtime config or `allow_web` changes (`src-tauri/src/sidecar/mod.rs`, `src-tauri/src/sidecar/process.rs`).

### `WG-PAT-009`: Uncoordinated Radio Squelch vs. Manual Playback
- **Root Cause**: `src/main.ts:111–147, 174–213` unconditionally calls `radio_control("play")` after speech ends when `squelchedByTts` is `true`, even if the user manually paused/skipped mid-speech.
- **Fixed (2026-12-21)**: `onRadioControl` in `src/main.ts` clears `squelchedByTts = false` on explicit user playback commands (`pause`, `stop`, `play`, `next`, `prev`, `skip`, `station`). Verified `await decodeChain;` already executes after `doneTimeoutId` (`src/main.ts:271`).

### `WG-PAT-010`: Serial Startup IPC Waterfall
- **Fixed (2026-12-21)**: Batched independent startup `invoke(...)` calls in `src/main.ts` with `Promise.all`.

### `WG-PAT-011`: CI Drift (`package-lock.json` & `deny.toml`)
- **Open (Manual Desk Steps)**:
  - `deny.toml:46`: update `allow-git` from `gabrieldemarmiesse/xn-ptts` to `Humiditron/xn-ptts`.
  - Run `npm install` to sync `package-lock.json` to `@tauri-apps/cli@2.13.1`, then verify `npm ci && npm run build`.

### `WG-PAT-012`: Async Close Handler Racing WebView Teardown
- **Root Cause**: Calling `await dispose()` inside Tauri's `onCloseRequested` without `event.preventDefault()` lets WebView2 tear down the window before async cleanup (`tts_stop`, `AudioContext.close()`) completes. Clicking close twice can also re-enter cleanup.
- **Fixed (2026-12-21)**: `src/tool_window.ts` calls `event.preventDefault()`, gates re-entry with a `closing` flag, awaits idempotent `disposeOnce()`, and then calls `currentWindow.destroy()`.
- **Detection Heuristic**: Grep `onCloseRequested` handlers that `await` inside the callback without calling `preventDefault()`.

### `WG-PAT-013`: Missing Capability Permission on Programmatic Window Destroy
- **Root Cause**: In Tauri v2, `window.close()` and `window.destroy()` map to separate ACL permissions. Calling `destroy()` with only `core:window:allow-close` fails silently or rejects.
- **Fixed (2026-12-21)**: Added `"core:window:allow-destroy"` alongside `"core:window:allow-close"` in `src-tauri/capabilities/default.json`.
- **Detection Heuristic**: Cross-check `\.destroy\(` calls in `src/` against `allow-destroy` in `src-tauri/capabilities/*.json`.

### `WG-PAT-014`: Duplicated Cross-Language Validation Constants
- **Root Cause**: `MAX_WIDGET_ID_LEN` / regex checks in TypeScript (`src/tool_window.ts`) and `MAX_TOOL_WINDOW_ID_LEN` / byte checks in Rust (`src-tauri/src/commands/windows.rs`) have no shared schema or codegen step and can drift independently.
- **Mitigated (2026-12-21)**: Added explicit cross-reference sync comments in both files. Consider generating a shared JSON/TS manifest if the tool-window registry grows.
- **Detection Heuristic**: Search for paired `MAX_*_LEN` constants across `src/` and `src-tauri/src/`.

### `WG-PAT-015`: Silent Promise Swallowing Masking Dead IPC
- **Root Cause**: Chaining `.catch(() => {})` (26 sites) or empty `catch {}` (6 sites) onto `invoke(...)` and async UI handlers hides real host errors—most visibly `src/main.ts:117, 123` invoking nonexistent `radio_squelch` on every TTS utterance.
- **Open Sites**: `src/main.ts:117, 123, 133, 141, 279, 297, 378, 428, 475`, `src/panels.ts:111, 135, 245, 702, 763`, `src/chat.ts:271, 284`, `src/settings/general_section.ts:248`, `src/settings/bench_widget.ts:126, 280, 290`.
- **Detection Heuristic**: Grep `src/` for `\.catch\(\s*\(\s*\)\s*=>\s*\{\s*\}\s*\)` and empty `catch\s*\{\s*\}`.

### `WG-PAT-016`: Unbounded Decompression & Log/HTTP Memory Reads
- **Root Cause**: Reading untrusted `.wgs` archives, append-only logs, or remote HTTP bodies with `read_to_end`, `fs::read_to_string`, or `.text()/.json().await` without byte caps risks OOM aborts under `panic = "abort"` (`Cargo.toml:84`).
- **Open Sites**: `src-tauri/src/wgs.rs:366–369` (uncapped Zstd `read_to_end` + `Vec::with_capacity(entry.uncompressed_size as usize)`), `src-tauri/src/commands/mcp.rs:217` (full `mcp_tool_calls.log`), `src-tauri/src/sidecar/process.rs:360` (full `llama-server` log), `src-tauri/src/sidecar/installer.rs:593`, `src-tauri/src/sidecar/mod.rs:257`.
- **Detection Heuristic**: Search `src-tauri/src/` for `read_to_end\(` without `.take(`, `fs::read_to_string\(` on `.log` files, and `\.(text|bytes|json)\(\)\.await`.

### `WG-PAT-017`: HTTP Clients Missing Total or Read Timeouts
- **Root Cause**: Configuring only `connect_timeout(...)` or falling back to `reqwest::Client::new()` allows a connected but stalled remote peer to hang downloads or GitHub API requests indefinitely.
- **Open Sites**: `src-tauri/src/sidecar/installer.rs:453–456, 566–569`, `src-tauri/src/sidecar/mod.rs:369–372`.
- **Detection Heuristic**: Audit every `reqwest::Client::builder()` and `Client::new()` call for explicit `.timeout(...)` or `.read_timeout(...)`.

### `WG-PAT-018`: Uncleaned Tauri Event & Global `window` DOM Listeners
- **Root Cause**: Discarding `UnlistenFn` from `listen(...)` and registering `window.addEventListener(...)` without matching `removeEventListener(...)` leaks closures whenever panels or widgets re-mount.
- **Open Sites**: 14 `listen()` calls in `src/main.ts:543–591` and `src/panels.ts:1000–1065`; global `window.addEventListener` in `src/windowing/overlay_panel.ts:256, 284`, `src/bubble.ts:46`, `src/animator.ts:328, 343`, `src/settings/general_section.ts:101`, `src/main.ts:437`, `src/panels.ts:853` (36 `addEventListener` vs. 0 `removeEventListener` in `src/`); 2 `setInterval` (`src/main.ts:324`, `src/panels.ts:163`).
- **Detection Heuristic**: Check every `await listen(` for a captured `UnlistenFn` and every `window.addEventListener(` for a paired `removeEventListener(` in `dispose()`.

### `WG-PAT-019`: Residual Blocking Synchronous Tauri Commands
- **Root Cause**: Three remaining non-`async` `#[tauri::command] fn` handlers still perform file reads, blocking `child.wait()`, or Win32 clipboard/mutex calls on the UI thread (`WG-PAT-001` gap).
- **Open Sites**: `src-tauri/src/commands/mcp.rs:212` (`get_tool_call_logs`), `src-tauri/src/commands/llm.rs:451` (`sidecar_stop`), `src-tauri/src/commands/lexical.rs:48` (`accept_fix`).
- **Detection Heuristic**: Search `src-tauri/src/commands/` for `^pub fn ` calling `fs::`, `.stop()`, `.wait()`, or `apply_fix(`.

### `WG-PAT-020`: Swallowed Thread-Spawn, Disk-Write, and Parse Errors in Rust
- **Root Cause**: Using `let _ =` (96 high-signal sites), `.ok()` (43 sites), or `Err(_) =>` (11 sites) on `thread::Builder::spawn`, atomic JSON persistence, socket timeouts, and JSONL parsing hides operational failures instead of logging or propagating them.
- **Open Sites**: `src-tauri/src/config.rs:38` (`wg-config-writer` spawn), `src-tauri/src/badges.rs:153`, `src-tauri/src/lexical.rs:291`, `crates/gremlin-radio-mcp/src/main.rs:455`, `crates/gremlin-mcp-tools/src/weather.rs:971, 1017, 1057`, `src-tauri/src/commands/radio.rs:48–50, 79, 86`, `src-tauri/src/sidecar/process.rs:395–396, 409–410`, `src-tauri/src/commands/mcp.rs:222`.
- **Detection Heuristic**: Grep Rust prod code for `let _ = .*(spawn|write_json|save_disk|kill|wait)` and `set_read_timeout.*\.ok\(\)`.

### `WG-PAT-021`: Cross-Language IPC & Script Version Drift
- **Root Cause**: No automated cross-check validates TypeScript `invoke("...")` targets against Rust `generate_handler![]`, allowing dead invocations and unused commands to accumulate.
- **Open Sites**: `src/main.ts:117, 123` (`radio_squelch` missing in Rust); 12 registered Rust commands in `src-tauri/src/main.rs` with zero static `src/` `invoke()` callers (`badge_click`, `detach_tool_window_bonds`, `get_panel_positions`, `get_skin_scales`, `get_state_fps`, `get_tool_call_logs`, `open_tool_window`, `save_skin_scale`, `save_state_fps`, `set_click_through`, `set_overlay_always_on_top`, `tts_speak`); stale `0.0.4` literal in `scripts/app_scripts/bump_version.py`.
- **Detection Heuristic**: Diff `invoke\("([^"]+)"` in `src/` against `generate_handler![]` in `src-tauri/src/main.rs`.

### `WG-PAT-022`: Windows Subprocess Console Flash & Orphaned Daemons
- **Root Cause**: Spawning Windows CLI tools without `CREATE_NO_WINDOW` (`0x0800_0000`) flashes a console window; spawning long-lived daemons without a Windows Job Object risks orphaned processes after an abrupt host exit. In Python scripts, `shell=True` and missing `check=True` mask command failures.
- **Open Sites**: `src-tauri/src/commands/bench.rs:107–114` (`reg.exe` missing `CREATE_NO_WINDOW`), `src-tauri/src/commands/radio.rs:113`, `crates/gremlin-radio-mcp/src/main.rs:577`; Python `shell=True` in `scripts/app_scripts/gremlin.py:14`, `scripts/app_scripts/package_release.py:17`; `subprocess.run` missing `check=True` (11 sites, notably `scripts/app_scripts/build_dict_db.py:467`, `scripts/skin_tools/scripts/create_voice.py:108, 119`).
- **Detection Heuristic**: Audit every `Command::new(` in Rust for `0x0800_0000` / `CREATE_NO_WINDOW` and every `subprocess.run(` in Python for `shell=` and `check=True`.

### `WG-PAT-023`: Unchecked Slicing & Narrowing Casts Under `panic = "abort"`
- **Root Cause**: With `panic = "abort"` in `Cargo.toml:84` and narrowing-cast lints globally allowed (`Cargo.toml:23–26`), unchecked arithmetic before slicing (`&mmap[start..end]`) or raw byte-index string slicing terminates the process immediately. In TypeScript, `!` non-null assertions bypass strict null checks on optional callbacks/maps.
- **Open Sites**: `src-tauri/src/wgs.rs:356–358`, `src-tauri/src/commands/bench.rs:120`, `src-tauri/src/sidecar/chat.rs:647, 657`, `src-tauri/src/pocket_tts/download.rs:198–199`, `src-tauri/src/lexical.rs:639`; TS `!` assertions (8 sites): `src/bubble.ts:556, 576`, `src/chat.ts:1064`, `src/settings/general_section.ts:351`, `src/windowing/snap_solver.ts:227, 297, 372, 373`.
- **Detection Heuristic**: Search Rust prod code for `&[a-z_]+\[[^]]*\.\.` (prefer `.get(...)` / `checked_add`) and TS for `!(\.|\[|\()`.

### `WG-PAT-024`: Python Tooling Non-Atomic Writes, Unclosed Handles & Silent Excepts
- **Root Cause**: Offline build/release/skin scripts write directly to target files without temp-file + `os.replace`, leave `sqlite3.connect` handles outside `try/finally` or `contextlib.closing`, default `--out-dir` to a CWD-relative path, and silently drop errors in 3 `except` blocks (note: 0 bare `except:` and 0 text `open()`/`read_text()`/`write_text()` calls missing `encoding="utf-8"`).
- **Open Sites**: Non-atomic writes (14 sites): `scripts/app_scripts/bump_version.py:61, 73`, `scripts/app_scripts/package_release.py:67, 78, 200, 211`, `scripts/skin_tools/scripts/agnes_bw_matte.py:270, 275`, `gemini_master.py:283`, `gemini_video_state.py:338`; unclosed SQLite handles on exception (2 sites): `scripts/app_scripts/package_release.py:30–33`, `scripts/app_scripts/build_dict_db.py:511`; CWD-relative CLI default: `scripts/app_scripts/package_release.py:217`; silent `except` (3 sites): `scripts/app_scripts/build_dict_db.py:216`, `scripts/skin_tools/scripts/gemini_video_state.py:329`, `scripts/skin_tools/gimp_plugins/wg-export-layers-by-group/wg-export-layers-by-group.py:78`.
- **Detection Heuristic**: AST-scan `scripts/` for `write_text`/`write_bytes` without temp-replace, `sqlite3.connect` outside `with`/`try..finally`, and `except ...: pass|continue`.

### `WG-PAT-025`: Unnecessary `dist/` Rewrites & `panels` Bundle Bloat
- **Root Cause**: `vite.config.ts:3–7, 12–14` injects a daily `new Date().toLocaleDateString(...)` into `__BUILD_DATE__`, `vite.config.ts:21` sets `emptyOutDir: true`, and `src-tauri/tauri.conf.json:9` unconditionally runs `"beforeBuildCommand": "npm run build"`—wiping `dist/.input-hash` (used by `package_release.py:228–229`) and changing chunk hashes every day even with zero frontend edits. Separately, `dist/assets/panels-*.js` is **328.8 KB** (12.7× `main-*.js` at 25.9 KB) because `markdown-it-ts` is eagerly bundled into the `panels` entry instead of lazy-loaded when the chat drawer opens.
- **Open Sites**: `vite.config.ts:3–14, 21`, `src-tauri/tauri.conf.json:9`, `src/chat.ts:1` (eager `MarkdownIt` import).
- **Detection Heuristic**: Check `vite.config.ts` for build-time clock literals (`new Date()`) and inspect `dist/assets/*.js` sizes after `npm run build`.

### `WG-PAT-026`: Residual Frontend Async Races & Unhandled `void` Promises
- **Root Cause**: Four settings/drawer async paths outside `WG-PAT-002` lack monotonic `reqSeq` guards, and 66 fire-and-forget `void fn()` calls omit `.catch(...)`, turning rejected IPC/audio calls into unhandled promise rejections.
- **Open Sites**: Missing `reqSeq`: `src/settings/weather_section.ts:182, 219`, `src/settings/theme_section.ts:41, 45`, `src/settings/speeds_section.ts:46`, `src/settings/drawer.ts:216`; unhandled `void` promises (66 sites), e.g. `src/main.ts:374, 471, 586, 601`, `src/panels.ts:241, 514, 636, 987, 1076`, `src/bubble.ts:518`, `src/chat.ts:730`, `src/settings/bench_widget.ts:148`.
- **Detection Heuristic**: Grep `src/` for `\bvoid\s+[a-zA-Z0-9_.]+\(` without `.catch(` and audit `async` UI handlers in `src/settings/` for `reqSeq`.

### `WG-PAT-027`: Disabled WebView CSP with Global Tauri Bridge
- **Root Cause**: `src-tauri/tauri.conf.json:41–43` sets `"csp": null` while `src-tauri/tauri.conf.json:13` enables `"withGlobalTauri": true`, exposing the full IPC bridge without a Content Security Policy floor.
- **Open Sites**: `src-tauri/tauri.conf.json:13, 41–43`.
- **Detection Heuristic**: Verify `app.security.csp` is non-null in `src-tauri/tauri.conf.json` and check whether `withGlobalTauri` is still required.

### `WG-PAT-028`: Duplicated Window-to-Window Event Unions (`MainEvent` / `PanelsAction`)
- **Root Cause**: Discovered during Phase 1 edits: `MainEvent` and `PanelsAction` are duplicated verbatim in `src/main.ts:23–43` and `src/panels.ts:50–70` rather than exported from `src/types.ts`, creating a contract drift hazard whenever a cross-window message variant is added.
- **Open Sites**: `src/main.ts:23–43`, `src/panels.ts:50–70`.
- **Detection Heuristic**: Grep `src/` for `type MainEvent` or `type PanelsAction` appearing in more than one file.

### `WG-PAT-029`: Windows Open-Handle Log Rotation & Orphaned `.part` Downloads
- **Root Cause**: Discovered during Phase 1 edits: (a) `src-tauri/src/logging.rs:48–55` calls `fs::rename(&self.path, &self.backup_path)?` while `self.file` still holds an open Windows handle to `&self.path`, risking `ERROR_SHARING_VIOLATION` on Windows; (b) `src-tauri/src/sidecar/installer.rs:475–493, 656–705` creates `*.part` files without an RAII cleanup guard, leaving large partial downloads behind if a stream or write error aborts mid-transfer.
- **Open Sites**: Fixed in Phase 4 (`src-tauri/src/logging.rs`, `src-tauri/src/sidecar/installer.rs`).
- **Detection Heuristic**: Audit `fs::rename(` calls where an open `File` handle to the source path is still in scope, and `File::create(&part)` without a drop guard.

### `WG-PAT-030`: Build Input Hash Drift Between Python & Node Helpers
- **Root Cause**: Discovered during Phase 5 edits: `scripts/app_scripts/package_release.py:164` hashed a stale repo-root `index.html` (actual Vite HTML files live under `src/`) and omitted `WG_BUILD_DATE`, causing `package_release.py` and `scripts/app_scripts/ensure_dist.mjs` to diverge on `dist/.input-hash`.
- **Open Sites**: Fixed in Phase 5 (`scripts/app_scripts/package_release.py:157–178`).
- **Detection Heuristic**: Verify `package_release.compute_frontend_input_hash(repo_root)` matches `dist/.input-hash` written by `ensure_dist.mjs`.

---

## Architecture Enhancements

- **Reusable Tool Window Template & Standalone Benchmark Window (`Implemented` — Phase 1, 2026-12-21)**: Migrated `BenchModal` onto the generic `src/tool_window.html?widget=<id>` host, `PanelWidget` / `WindowHostContext` contracts (`src/windowing/widget.ts`, `src/settings/bench_widget.ts`), and declarative Rust `TOOL_WINDOWS` registry (`src-tauri/src/commands/windows.rs`). Spec documented in `docs/TOOL_WINDOW_TEMPLATE_SPEC.md` (`SPEC-WG-WIN-001` v0.2.1).
- **8-Handle Resize, Magnetic `SnapNode`/`SnapCluster` & Host OS Snapping (`Implemented` — Phases 2–3, 2026-12-21)**:
  - Phase 2: `src/windowing/snap_solver.ts` and `src/windowing/resize_controller.ts` wired onto `bubble`, `chat`, and `config` in `src/main.ts` with dynamic `getBounds`, cycle-guarded `SnapBond` resize propagation, and rigid cluster drag (`Alt`-drag detach).
  - Phase 3: Host-side OS-window snapping, DAG resize propagation, cluster translation, `120 ms` re-entrancy cooldown (`SNAP_COOLDOWN_MS`), and `detach_tool_window_bonds` IPC command in `src-tauri/src/commands/windows.rs`.
