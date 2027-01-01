# Word Gremlin v1.0.2 Release Notes

**Word Gremlin v1.0.2** introduces the **Soli-Bench** deterministic Klondike LLM qualification suite, consolidates all six benchmark suites into the **Bench** sidebar, surfaces installed `llama.cpp` build versions, adds opt-out idle-unload toggles for `llama-server` and `wg-gec-worker`, and smooths out hue cycling across the yellow band.

For exhaustive technical changes, see [`CHANGELOG.md`](CHANGELOG.md#102---2027-01-01).

## New

- **Soli-Bench Klondike Qualification Suite:** Deterministic Klondike Turn-1 benchmark in the Workbench **Bench** tab with a theme-matched cyber video-poker table, neon wireframe cards, local-only `LocalLlm` gating, 3-tier anti-loop + deadlocked stock-cycle detection, illegal-move retry feedback, loop/guardrail telemetry (`Loop / Guard` metric), and a clickable scrollable **RAW TURN LOG** viewer.
- **Installed `llama.cpp` Version Display:** Shows the installed `llama.cpp` release tag (`bNNNN`) next to each local backend in **Settings → Models & LLM** (automatically persisted on install/update and probed once with a bounded timeout for existing binaries).
- **Idle-Unload Toggles:** Optional toggles to keep `wg-gec-worker` (`Unload GEC worker when idle (300s)`) and `llama-server` warm in memory instead of auto-unloading after inactivity.
- **Hardened Agent Tool Calling & Third-Party MCP Template:** Structured `## Tool Calling Protocol` system prompt, `<tool_call>` XML fallback routing for local GGUFs, local tool-call temperature capping (`<= 0.3`), and a copy-paste third-party MCP server template + compatibility contract in [`docs/CONFIGURATION.md`](docs/CONFIGURATION.md#3-mcp_serversdefaultjson--word-gremlinmcp_serversuserjson-schema).

## Improved

- **Unified Bench Sidebar:** All six suites (`TTS Suite`, `Q8 vs Q4`, `LLM Bench`, `E2E`, `Ranker`, and `Soli-Bench`) are now directly selectable in the **BENCH** sidebar under the single **Bench** rail icon.
- **Smooth Yellow-Band Hue Cycling:** Theme and border-glow cycling now run at 30 Hz with fractional hue interpolation and harmonic-mean-normalized yellow-band pacing (`~45°–75°`), eliminating coarse stepping across orange, yellow, and lime while keeping exact `cycle_seconds` timing.

## Supported Artifacts

- **Portable Windows Release:** Built via `python scripts/app_scripts/package_release.py --zip` or `.github/workflows/release.yml` (`release/WordGremlin-v1.0.2-Portable.zip` + `.sha256` sidecar).

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
