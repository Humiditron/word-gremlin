# Word Gremlin v0.0.8 Release Notes

**Word Gremlin v0.0.8** resolves the Settings/Chat scroll rendering glitch when multiple features and `HSV Hue Cycle` are active, hardens frontend and backend error propagation, passes all 53 workspace tests and strict Clippy lints, and brings documentation in sync with the codebase.

## Highlights

- **Smooth Composited Scrolling (`src/styles.css`, `src/main.ts`, `src/settings/*`):** Promoted `.config-scroll` and `.chat-log` to isolated GPU compositor layers, added opaque backing on `#chat-drawer`, throttled `hue_cycle` updates, paused live hue DOM/CSS-variable mutations while scrolling or when `Theme & Colors` is collapsed, and closed the floating skin picker menu on scroll.
- **Chat Controls & Action Preview Fixes:** Added a **New Chat** clear button and per-message `×` delete controls (synced with backend chat memory), and fixed action speed sliders so every action plays once and returns to the `idle` loop.
- **Voice Export & Stock TTS Profile:** Simplified `create_voice.py` to export raw reference clips directly without `--rate` or synthesis flags, and set all skin `voice_params` to Kyutai's stock `english_18m_refl_2026-10` profile (`temperature: 0.3`, `sampler_decode_steps: 1`).
- **Settings UI & Error Reporting Fixes:** Fixed missing input/status CSS classes and `stopBtn` recovery in `radio_section.ts`, moved FPS slider disk writes from `oninput` to `onchange` in `speeds_section.ts`, and added `try/catch` error handling in `tts_section.ts` and `bubble.ts`.
- **Backend MCP, Radio & Sidecar Hardening:** Fixed the built-in server error message in `remove_user_mcp_server`, assigned unique fallback tool `call_id`s in `sidecar/chat.rs`, synchronized `mcp_servers.runtime.json` and sidecar lifecycle on `host`/`port`/`enabled`/`mcp` config updates, masked radio passwords over IPC, and resolved all Clippy lints in `gremlin-radio-mcp` (`blowfish.rs` and `creds.rs`).
- **Privacy & Documentation Sync:** Added an explicit zero-telemetry **Privacy & Data Handling** section to `README.md`, added `docs/BUILD_AND_TEST.md` and `RUST_ASSESSMENT.md`, and updated `docs/ARCHITECTURE.md` and `docs/SUPPORTED_MODELS.md` for `v0.0.8`.

## Upgrade & Verification Notes

- Verified on Windows: `cargo test --workspace` (53/53 passing) and `npm run build` (`tsc && vite build`, 24 modules).
- Re-run `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings` after pulling `v0.0.8`.

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
