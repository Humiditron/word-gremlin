# AGENTS.md — Word Gremlin Agent Contract

Operational rules, artifact gates, and non-negotiable constraints for coding and asset agents working in **Word Gremlin**.

- **Architecture, repo layout & invariants:** [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- **Canonical verification commands & lint baselines:** [CONTRIBUTING.md](CONTRIBUTING.md#required-local-gates)
- **Configuration & model defaults:** [docs/CONFIGURATION.md](docs/CONFIGURATION.md)
- **Skin production workflow & subagent:** [`.agents/skills/word-gremlin-skins/SKILL.md`](.agents/skills/word-gremlin-skins/SKILL.md) · [`.agents/agents/skin-walker.md`](.agents/agents/skin-walker.md)

## 1. Missing/Malformed Artifact Gate
If `config.default.json`, `llama-server`, `gremlin-mcp-tools`, a `.gguf` model, `dict.db` (`dict.db.zst` in portable builds), `lexicon.fst`, `phonetic.fst`, any `.wgs` skin archive, or an MCP tool call is missing, malformed, or fails, raise an explicit `ALERT` / `Err(...)` naming the failure and path, and halt that operation. Never fabricate silent fallbacks.

## 2. Asset Generation Guardrails (§2.1)
- **Zero Retry Loops:** Never run autonomous retry/backoff loops on `429`/`503`/queue-full errors or "regenerate until good" loops. On any error or defect, stop after one attempt, report the sanitized error, and wait.
- **Double-Confirmation Gate:** Before running any generative skin script (`gemini_master.py`, `gemini_video_state.py`, `agnes_bw_matte.py`), run `--dry-run` first, present the exact model(s), call count, estimated cost, prompt(s), input(s), and output path(s), and wait for explicit user confirmation.
- **Secret Hygiene:** Load API keys strictly from gitignored `work/.env` (never shell env vars for skin scripts) and never print or log secrets.

## 3. Non-Negotiable Code Constraints
- **Zero telemetry:** All configuration lives in `config.default.json` and `mcp_servers.default.json`. Online lookups (`web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, `get_forecast`) remain strictly gated behind `mcp.allow_web` / `--allow-web` and must fail loudly when disabled.
- **Deterministic fast path:** Passive clipboard checks and single-word lookups must remain deterministic (`fst` `lexicon.fst` + SQLite `dict.db` + `harper-core`) with zero LLM or MCP calls.
- **Frontend stack:** Keep `ui/` in Vanilla TypeScript + HTML5 Canvas + CSS (no React/Vue/Angular), styled via `--gremlin-*` theme variables, with `withGlobalTauri: false` and explicit CSP in `crates/gremlin-app/tauri.conf.json`.
- **Dynamic prompt injection:** Never hardcode MCP tool lists or prosody addenda inside `.wgs` skin `manifest.json` `persona.system_prompt`; active tools and prosody rules are injected dynamically at runtime by `crates/gremlin-app/src/sidecar/chat.rs`.
- **IPC lockstep:** Run `npm run check:ipc` whenever adding, renaming, or removing Tauri IPC commands so frontend `invoke()` targets match `generate_handler![]`.
- **Before finishing any code change:** Run the relevant stack gates in [CONTRIBUTING.md](CONTRIBUTING.md#required-local-gates) and confirm zero warnings/errors.
