# Word Gremlin Linux Desktop Port — Architectural & Platform Specification

| Field | Value |
| :--- | :--- |
| Document ID | `SPEC-WG-LINUX-001` |
| Version | `0.1.0` |
| Status | `DRAFT` |
| Effective Date | `2026-12-27` |
| Audience | Designers |

## Preface

This specification defines the platform abstraction layer, display-server operating profiles (X11/XWayland vs. native Wayland), clipboard monitoring contract, native file-dialog integration, ONNX Runtime Linux distribution loader, orphan-child process containment, and portable release packaging required to ship **Word Gremlin** on `x86_64-unknown-linux-gnu` desktops without regressing the Windows 11 baseline or the `<= 65 MiB` idle host RSS invariant. All core engines (`lexical.rs`, `proofread/*`, `wg-gec-worker`, `pocket_tts/*`, `expressive_tts/*`, `sidecar/*`, `gremlin-mcp-tools`, `gremlin-radio-mcp`, `wgs.rs`, and `ui/*`) already compile on `ubuntu-latest` CI; this blueprint governs the remaining `win32_ffi.rs` parity surface.

## Revision History

| Rev | Date | Author | Summary |
| :--- | :--- | :--- | :--- |
| 0.1.0 | 2026-12-27 | Engine Team | Initial `SPEC-META-001` architectural blueprint defining X11/XWayland full-mascot and native Wayland workbench profiles, Linux `libonnxruntime.so` installer, `PR_SET_PDEATHSIG` child containment, and `.tar.gz`/AppImage packaging. |

---

## 1. Plain-Language Summary & Scope

This specification defines the Linux-specific OS adapters needed to run Word Gremlin natively on modern Linux desktop distributions (Ubuntu 24.04+, Fedora 40+, Arch Linux). Because Word Gremlin's dictionary, spellcheck, `GECToR` ONNX worker (`wg-gec-worker`), Pocket TTS synthesizer, MCP servers, and TypeScript frontend are already portable, porting requires replacing five Windows-only subsystems currently isolated behind `#[cfg(windows)]`: transparent mascot hit-testing, clipboard monitoring and optional auto-paste, native file open/save dialogs, ONNX Runtime dynamic-library installation, and parent-death child process termination. Two explicit runtime profiles are defined so the application degrades predictably across X11/XWayland (full floating mascot + hit-testing + auto-paste) and native Wayland (tray + Proofread/Chat Workbench + Accept & Copy without global cursor spying).

---

## 2. Principles, Assumptions & Non-Goals

- **Core Constraints:**
  - **Zero Engine Divergence:** `lexical.rs`, `proofread/*`, `wg-gec-worker`, `sidecar/*`, `pocket_tts/*`, and `ui/*` `MUST` share a single cross-platform implementation; OS-specific code `MUST` remain isolated behind `#[cfg(target_os = "linux")]` / `#[cfg(windows)]` module boundaries.
  - **Explicit Profile Degradation:** When running under a native Wayland session where global cursor coordinates or synthetic `Ctrl+V` injection are disallowed by the compositor, Word Gremlin `MUST` surface the active profile honestly and fall back to safe deterministic behavior (Workbench-only mode + Accept & Copy) rather than failing silently or hanging.
  - **Zero Orphaned Child Processes:** Every spawned daemon (`wg-gec-worker`, `llama-server`, `gremlin-radio-mcp`) `MUST` terminate automatically if the host `word-gremlin` process exits abruptly (`SIGKILL` / crash).
  - **Idle Memory Invariant:** Host RSS with `llama-server` and `wg-gec-worker` unloaded `MUST` remain `<= 65 MiB` on `x86_64` Linux (measured `TBD` pending GTK/WebKitGTK baseline profiling).
- **Assumptions:**
  - Target architecture: `x86_64-unknown-linux-gnu` (`glibc >= 2.35`), AVX2/FMA3 CPU for `wg-gec-worker`.
  - System runtime libraries: `libwebkit2gtk-4.1`, `libayatana-appindicator3` (or `libappindicator3`), `librsvg2`, `libasound2`, and `libssl3` (matching `.github/workflows/ci.yml`).
  - Composited desktop environment (KWin, Mutter, Picom, XFCE4, Sway, Hyprland) for ARGB alpha-channel window transparency.
- **OUT-OF-SCOPE:**
  - **Wayland Compositor Protocol Hacks:** Bypassing Wayland's security boundary via `uinput` root daemons (`/dev/uinput`) or desktop-specific D-Bus private APIs is excluded to avoid requiring elevated privileges or breaking across compositors.
  - **ARM64 (`aarch64-unknown-linux-gnu`) Packaging:** Deferred until `onnxruntime-linux-aarch64-*.tgz` and `llama.cpp` ARM64 release matchers are characterized on target hardware.
  - **Native Distribution Packaging (`.deb`, `.rpm`, Flatpak):** Initial Linux release targets a self-contained portable `.tar.gz` (mirroring `WordGremlin-Portable.zip`) and optional AppImage.

---

## 3. System / Signal / Data-Flow Architecture

```mermaid
flowchart TB
    A["Linux Session Startup<br/>(XDG_SESSION_TYPE / DISPLAY / WAYLAND_DISPLAY)"] --> B{"Display Profile<br/>Detection"}
    B -->|"X11 or XWayland<br/>(GDK_BACKEND=x11)"| C["Profile L-X11 (Full Parity)<br/>- Transparent Mascot Overlay<br/>- XQueryPointer Hit-Test (16 ms)<br/>- XFixes Clipboard + XTest Ctrl+V"]
    B -->|"Native Wayland"| D["Profile L-WL (Workbench Mode)<br/>- System Tray + Workbench Window<br/>- arboard / wl-paste Watch<br/>- Accept & Copy (No Auto-Paste)"]
    C --> E["Shared Linux Platform Adapters<br/>- job_object.rs: prctl(PR_SET_PDEATHSIG, SIGTERM)<br/>- proofread.rs: rfd / XDG FileChooser Portal<br/>- ranker_installer.rs: onnxruntime-linux-x64-*.tgz -> libonnxruntime.so"]
    D --> E
    E --> F["Cross-Platform Core<br/>lexical.rs + proofread/* + wg-gec-worker + sidecar/* + ui/*"]
```

### Subsystem Parity Matrix (Windows vs. Linux)

| Subsystem | Current Windows Implementation | Linux Profile `L-X11` (`x11` / `XWayland`) | Linux Profile `L-WL` (Native Wayland) | Source File |
| :--- | :--- | :--- | :--- | :--- |
| **Mascot Hit-Testing & Click-Through** | `SetWindowsHookExW` / `GetCursorPos` (`gremlin-hittest`) | `XQueryPointer` poll (`16 ms`) + `set_ignore_cursor_events` | Disabled (Workbench + Tray only; no global cursor access) | `crates/gremlin-app/src/main.rs` |
| **Clipboard Watcher** | `AddClipboardFormatListener` / `GetClipboardSequenceNumber` | `XFixesSelectSelectionInput` or `200 ms` `arboard` poll | `wl-paste --watch` child pipe or `250 ms` `arboard` poll | `crates/gremlin-app/src/clipboard.rs` |
| **Focus Restore & Auto-Paste** | `SetForegroundWindow` + `SendInput` (`Ctrl+V`) | `XSetInputFocus` + `XTestFakeKeyEvent` (`Ctrl+V`) | Disabled (Accept copies to clipboard; UI notes manual paste) | `crates/gremlin-app/src/clipboard.rs` |
| **Native Open / Save Dialogs** | `comdlg32.dll` (`GetOpenFileNameW` / `GetSaveFileNameW`) | `rfd` (`xdg-desktop-portal` FileChooser / GTK3) | `rfd` (`xdg-desktop-portal` FileChooser / GTK3) | `crates/gremlin-app/src/commands/proofread.rs` |
| **Child Process Containment** | `CreateJobObjectW` (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`) | `pre_exec` -> `prctl(PR_SET_PDEATHSIG, SIGTERM)` | `pre_exec` -> `prctl(PR_SET_PDEATHSIG, SIGTERM)` | `crates/gremlin-app/src/job_object.rs` |
| **ONNX Runtime Loader** | `onnxruntime-win-x64-*.zip` -> `onnxruntime.dll` | `onnxruntime-linux-x64-*.tgz` -> `libonnxruntime.so` | `onnxruntime-linux-x64-*.tgz` -> `libonnxruntime.so` | `crates/gremlin-app/src/proofread/ranker_installer.rs`, `config.rs` |
| **Global Shortcuts** | `tauri-plugin-global-shortcut` (Win32 `RegisterHotKey`) | `tauri-plugin-global-shortcut` (`XGrabKey`) | XDG `GlobalShortcuts` portal (compositor-dependent) | `crates/gremlin-app/src/main.rs` |

---

## 4. Stage-by-Stage Component Specifications

### 4.1 Display-Server Profile Detection (`crates/gremlin-app/src/platform_linux.rs`)
- On Linux startup, resolve `LinuxDisplayProfile` deterministically from environment variables before creating WebView windows:
  - If `GDK_BACKEND=x11` or (`XDG_SESSION_TYPE=x11` and `DISPLAY` is non-empty): select `LinuxDisplayProfile::X11`.
  - Else if `WAYLAND_DISPLAY` is non-empty or `XDG_SESSION_TYPE=wayland`:
    - If `WORD_GREMLIN_FORCE_XWAYLAND=1` and `DISPLAY` is non-empty: set `GDK_BACKEND=x11` prior to GTK initialization and select `LinuxDisplayProfile::X11`.
    - Otherwise select `LinuxDisplayProfile::WaylandWorkbench`.
  - Else (headless / missing display): fail loudly with `ERR_DISPLAY_UNAVAILABLE` and exit non-zero.

### 4.2 Parent-Death Child Containment (`crates/gremlin-app/src/job_object.rs`)
- On Linux (`#[cfg(target_os = "linux")]`), provide `configure_child_pdeathsig(cmd: &mut Command)` called prior to `Command::spawn()` for `wg-gec-worker`, `llama-server`, and `gremlin-radio-mcp`.
- Inside `std::os::unix::process::CommandExt::pre_exec` (marked `unsafe` with a `// SAFETY:` block documenting async-signal-safety):
  1. Capture parent PID `ppid_before` before `fork()`.
  2. Call `libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM)`.
  3. Re-check `libc::getppid() != ppid_before` to close the `fork()`/`prctl()` race window; if the parent already exited, call `libc::_exit(0)`.

### 4.3 ONNX Runtime Linux Loader (`ranker_installer.rs`, `config.rs`)
- **Asset Matcher:** Query `microsoft/onnxruntime` GitHub Releases for `onnxruntime-linux-x64-<semver>.tgz` (excluding `gpu`, `rocm`, `cuda`, `draft`, and `prerelease`).
- **Extraction:** Stream `.tgz` via `tokio::fs::File` into `.onnxruntime.tgz.part` guarded by `PartFileGuard`, then extract `lib/libonnxruntime.so*` inside `tokio::task::spawn_blocking` (using `flate2::read::GzDecoder` + `tar::Archive`, rejecting symlinks/traversal outside `dest_dir`, and creating/preserving the canonical `libonnxruntime.so` entry).
- **Resolution (`config.rs`):** `resolve_onnx_runtime_dll_path()` resolves `libonnxruntime.so` on Linux (`onnxruntime.dll` on Windows) from `<data_dir>/backends/onnxruntime/` and next to the host binary.
- **Worker Pass-Through (`wg-gec-worker`):** Already accepts `--ort-dll <path>` and calls `ort::init_from(&path)` on Linux with zero changes required.

### 4.4 Native File Dialogs (`commands/proofread.rs`)
- Replace the `#[cfg(not(windows))] None` stubs in `proofread_pick_open_file` and `proofread_pick_save_file` with `rfd::FileDialog` (executed inside `tokio::task::spawn_blocking`, using the `xdg-portal` feature on Linux so native KDE/GNOME file pickers work seamlessly without requiring GTK3 theme mismatches).

### 4.5 Clipboard Monitoring & Auto-Paste (`clipboard.rs`)
- **Profile `L-X11`:**
  - Watch clipboard changes via `XFixesSelectSelectionInput` (or bounded `200 ms` `arboard::Clipboard::get_text()` hash diff when XFixes is unavailable).
  - Record active window ID via `_NET_ACTIVE_WINDOW` before showing the Diff Bubble; on Accept with `auto_paste_on_accept = true`, restore focus (`_NET_ACTIVE_WINDOW`) and synthesize `Ctrl+V` via `XTestFakeKeyEvent` after a `40 ms` focus-settle delay.
- **Profile `L-WL`:**
  - Spawn `wl-paste --type text/plain --watch` (bound with `PR_SET_PDEATHSIG`) when `wl-paste` is present on `PATH`, falling back to `250 ms` `arboard` polling.
  - Disable `auto_paste_on_accept` cleanly (Accept writes corrected UTF-8 to the clipboard and notifies the user to paste manually).

### 4.6 Transparent Mascot Overlay & Hit-Testing (`main.rs`)
- **Profile `L-X11`:**
  - Enable ARGB visual transparency on the WebKitGTK mascot window; poll `XQueryPointer` at `16 ms` (`60 Hz`, matching Windows hit-test responsiveness) only while the mascot window is visible, toggling `window.set_ignore_cursor_events(bool)` whenever the cursor enters/leaves the non-transparent mascot bounding region.
- **Profile `L-WL`:**
  - Do not spawn the transparent mascot overlay window; launch directly with the System Tray icon (`libayatana-appindicator3`) and the floating Workbench window (`panels.html`) for Proofread Studio, Chat, Bench, and Settings.

### 4.7 Portable Linux Packaging (`package_release.py`, `.github/workflows/release.yml`)
- Stage `word-gremlin`, `wg-gec-worker`, `gremlin-mcp-tools`, `gremlin-radio-mcp` (`chmod 0755`), `config.default.json` (with `.word-gremlin/backends/*/llama-server` POSIX paths), `mcp_servers.default.json`, `skins/*.wgs`, and `.word-gremlin/{dict.db.zst,lexicon.fst,phonetic.fst,confusables.fst,pocket_tts/}` into `WordGremlin-v<version>-Linux-x64.tar.gz` + `.sha256`.

---

## 5. Consolidated Parameter, Tolerance & Ratings Table

| Parameter (Symbol) | Nominal | Min-Max (Unit) | Engineering Basis / Risk if Exceeded |
| :--- | :--- | :--- | :--- |
| `TARGET_TRIPLE` | `x86_64-unknown-linux-gnu` | `glibc >= 2.35` | Matches `ubuntu-latest` CI and `onnxruntime-linux-x64` ABI. |
| `X11_HITTEST_INTERVAL_MS` (`t_hit`) | `16` | `10 to 33 ms` | `60 Hz` X11 `XQueryPointer` cursor hit-test responsiveness; `< 10 ms` wastes CPU. |
| `CLIPBOARD_POLL_INTERVAL_MS` (`t_clip`) | `200` (`L-X11`) / `250` (`L-WL`) | `100 to 500 ms` | Fallback poll interval when `XFixes` / `wl-paste --watch` is unavailable. |
| `FOCUS_SETTLE_DELAY_MS` (`t_focus`) | `40` | `20 to 120 ms` | Delay between `_NET_ACTIVE_WINDOW` restore and `XTest` `Ctrl+V` injection. |
| `PDEATHSIG_SIGNAL` | `SIGTERM` (`15`) | `SIGTERM` / `SIGKILL` | Guarantees child daemons terminate if host crashes; `SIGTERM` allows `.part` cleanup. |
| `ORT_LINUX_ASSET_PREFIX` | `onnxruntime-linux-x64-` | `.tgz` (`API >= 22`) | CPU-only Linux ONNX Runtime archive for `wg-gec-worker`. |
| `HOST_IDLE_RSS_LINUX` (`M_idle_linux`) | `TBD` | `TBD to 65 MiB` | Measure WebKitGTK + GTK3 idle RSS on Ubuntu 24.04 before locking release ceiling. |
| `WORKER_IDLE_UNLOAD_SEC` (`t_unload`) | `300` | `60 to 600 s` | Shared with `SPEC-WG-GEC-IMPL-001`; `wg-gec-worker` exits cleanly (`0 MiB` retained). |
| `INFERENCE_TIMEOUT_MS` (`t_infer_max`) | `250` | `50 to 500 ms` | Shared with `SPEC-WG-GEC-IMPL-001`; unmodified passthrough on timeout. |

---

## 6. Annotated Reference Implementation

The runnable Rust reference below illustrates the two foundational Linux platform primitives: deterministic display-profile resolution and race-free `PR_SET_PDEATHSIG` child containment.

```rust
use std::env;
use std::io;
use std::process::Command;

/// Supported Linux desktop display profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxDisplayProfile {
    /// X11 or XWayland (`GDK_BACKEND=x11`): full mascot overlay, hit-test, and auto-paste.
    X11,
    /// Native Wayland: system tray + Workbench window + Accept & Copy (no global cursor hook).
    WaylandWorkbench,
}

/// Deterministic display-profile resolution errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayDetectError {
    /// Neither `DISPLAY` nor `WAYLAND_DISPLAY` is available (headless session).
    Unavailable,
}

/// Resolves the active Linux display profile from session environment variables.
///
/// # Errors
///
/// Returns [`DisplayDetectError::Unavailable`] when no graphical display server is present.
pub fn detect_linux_display_profile() -> Result<LinuxDisplayProfile, DisplayDetectError> {
    let gdk_backend = env::var("GDK_BACKEND").unwrap_or_default();
    let session_type = env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let has_x11 = env::var("DISPLAY").is_ok_and(|v| !v.trim().is_empty());
    let has_wayland = env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.trim().is_empty());
    let force_xwayland = env::var("WORD_GREMLIN_FORCE_XWAYLAND").as_deref() == Ok("1");

    if gdk_backend.eq_ignore_ascii_case("x11")
        || (session_type.eq_ignore_ascii_case("x11") && has_x11)
        || (force_xwayland && has_x11)
    {
        return Ok(LinuxDisplayProfile::X11);
    }
    if has_wayland || session_type.eq_ignore_ascii_case("wayland") {
        return Ok(LinuxDisplayProfile::WaylandWorkbench);
    }
    if has_x11 {
        return Ok(LinuxDisplayProfile::X11);
    }
    Err(DisplayDetectError::Unavailable)
}

/// Configures `cmd` on Linux so the spawned child receives `SIGTERM` if the parent exits.
///
/// Closes the classic `fork()`/`prctl()` race window by verifying `getppid()` immediately
/// after setting `PR_SET_PDEATHSIG`.
#[cfg(target_os = "linux")]
pub fn configure_child_pdeathsig(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;

    let parent_pid = std::process::id();
    // SAFETY: `prctl`, `getppid`, and `_exit` are async-signal-safe syscalls permitted
    // inside `pre_exec` between `fork()` and `exec()`.
    unsafe {
        cmd.pre_exec(move || {
            let rc = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if rc != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() as u32 != parent_pid {
                libc::_exit(0);
            }
            Ok(())
        });
    }
}
```

---

## 7. Operating Envelope, Design Invariants & Failure Modes

- **Design Invariants (By Construction):**
  - `wg-gec-worker` communicates strictly over length-prefixed stdio (`u32 LE` + UTF-8 JSON), requiring zero OS-specific IPC changes between Windows and Linux.
  - Separating `LinuxDisplayProfile::X11` and `LinuxDisplayProfile::WaylandWorkbench` prevents silent hangs on Wayland compositors that block global cursor queries or synthetic keystrokes.
- **Failure Modes & Fault Recovery:**

| Fault Condition | Deterministic Behavior | Safe State & Recovery |
| :--- | :--- | :--- |
| Headless session (no `DISPLAY` / `WAYLAND_DISPLAY`) | Return `ERR_DISPLAY_UNAVAILABLE` | Log clear diagnostic and exit non-zero before GTK init. |
| Non-composited X11 desktop (black box behind mascot) | Log compositor warning | Allow user to switch to Workbench-only mode in Settings. |
| `wl-paste` binary absent on Wayland | Fall back to `250 ms` `arboard` polling | Clipboard watch remains active without external CLI dependency. |
| XDG `GlobalShortcuts` portal unavailable on Wayland | Log shortcut registration failure | Tray menu and Workbench buttons remain fully functional. |
| `libonnxruntime.so` missing or version `< 1.22` | Worker emits `ERR_RUNTIME_UNAVAILABLE` | Stages 1–2 deterministic spellcheck/grammar remain active (`0 ms` impact). |
| Host process killed via `SIGKILL` | Kernel delivers `SIGTERM` via `PR_SET_PDEATHSIG` | `wg-gec-worker`, `llama-server`, and `gremlin-radio-mcp` exit cleanly. |

- **Remaining `TBD` Disclosures:**
  - `HOST_IDLE_RSS_LINUX` (WebKitGTK baseline RAM on Ubuntu 24.04 / Fedora 40) remains `TBD` until measured on a live Linux desktop.
  - `X11_HITTEST_INTERVAL_MS` CPU overhead under KWin vs. Mutter vs. XWayland remains `TBD` until profiled on target hardware.

---

## 8. Appendices

### 8.1 Recommended Linux Implementation Order
1. **Stage A (Zero-UI-Risk Core Parity, ~4 hours):** `PR_SET_PDEATHSIG` in `job_object.rs`, `onnxruntime-linux-x64-*.tgz` + `libonnxruntime.so` in `ranker_installer.rs` / `config.rs`, and `rfd` (`xdg-portal`) in `commands/proofread.rs`.
2. **Stage B (Clipboard & Audio Verification, ~1 day):** `clipboard.rs` Linux watcher (`arboard` / `wl-paste --watch` + X11 `XTest` auto-paste) and WebKitGTK Web Audio verification.
3. **Stage C (Display Profiles & Packaging, ~1–2 days):** `LinuxDisplayProfile` detection, X11 `XQueryPointer` hit-test loop in `main.rs`, and `ubuntu-latest` `.tar.gz` release job in `.github/workflows/release.yml`.

### 8.2 Normative References
- `SPEC-META-001` (Rev 1.1.0): Formal Technical Specification Blueprint.
- `SPEC-WG-GEC-001` / `SPEC-WG-GEC-IMPL-001` (Rev 0.3.0): Ettin-68M Local ONNX GEC Engine Specifications ([SPEC-WG-GEC-001.md](SPEC-WG-GEC-001.md), [SPEC-WG-GEC-IMPL-001.md](SPEC-WG-GEC-IMPL-001.md)).
- `docs/ARCHITECTURE.md`: Word Gremlin Architecture Specification ([ARCHITECTURE.md](../ARCHITECTURE.md)).
- Linux `prctl(2)` (`PR_SET_PDEATHSIG`): <https://man7.org/linux/man-pages/man2/prctl.2.html>.
- XDG Desktop Portal (`FileChooser`, `GlobalShortcuts`): <https://flatpak.github.io/xdg-desktop-portal/docs/>.
- Microsoft ONNX Runtime Linux Releases: <https://github.com/microsoft/onnxruntime/releases>.
