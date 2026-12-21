# Word Gremlin Configuration Guide

Default settings live in the immutable [`config.default.json`](../config.default.json) baseline, while any runtime changes you make are auto-saved as sparse overrides to `.word-gremlin/config.user.json` (with a UTC `saved_at` timestamp). Built-in stdio MCP tool servers are defined in the immutable [`mcp_servers.default.json`](../mcp_servers.default.json), while user-added servers are saved to `.word-gremlin/mcp_servers.user.json`. Word Gremlin enforces a strict **zero-fallback** policy for required assets: missing or malformed `config.default.json`, `dict.db` (`dict.db.zst` in portable builds), `lexicon.fst`, or active local `.gguf` / `llama-server` binaries raise an explicit error banner instead of failing silently.

## 1. File Locations & Resolution Order

1. **Repo / Portable Root Detection (`resolve_repo_root`):**
   - Portable builds check the executable's directory first for `config.default.json` alongside `skins/` (or `assets/skins/`).
   - Development builds walk up from the working directory or executable path to locate `config.default.json`, `skins/`, or `assets/skins/`.
2. **Data & Dev Asset Directories (`resolve_data_dir`, `resolve_dict_db_path`, `resolve_lexicon_fst_path`, `resolve_skins_dirs`):**
   - Uses `<repo_root>/.word-gremlin` if present; otherwise falls back to `%USERPROFILE%\.word-gremlin` (Windows) or `$HOME/.word-gremlin`.
   - Stores `config.user.json` (auto-saved user overrides + `saved_at`), `mcp_servers.user.json` (user-added MCP servers), `badges/` (atomic `weather.json` and external badges), `models/`, `backends/`, `mcp_tool_calls.log`, `logs/` (`5 MiB` size-capped rotating `tracing` logs), and `mcp_servers.runtime.json`.
   - In local repo dev, `dict.db`, `lexicon.fst`, `pocket_tts/`, and tracked `skins/*.wgs` resolve from `<repo_root>/assets/` when not present under `.word-gremlin/` or top-level `skins/`.
3. **Runtime MCP Materialization:**
   - Word Gremlin reads `mcp.config_path` (default `mcp_servers.default.json`), filters out `mcp.disabled_servers`, resolves `${USER_DATA_DIR}` and `gremlin-mcp-tools`, appends `--allow-web` when `mcp.allow_web` is `true`, and writes `.word-gremlin/mcp_servers.runtime.json`.

## 2. `config.default.json` Schema Reference

### Top-Level Settings

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `active_skin` | `string` | `"gremlin"` | Skin archive ID under `assets/skins/` (`skins/<id>.wgs` in portable releases: `"gremlin"`, `"sourCherry"`, `"kitty"`, `"cybernetic"`). |
| `mascot_position` | `{ x, y } \| null` | `null` | Saved mascot coordinates (`null` centers near bottom edge on first launch). |
| `panel_positions` | `Record<string, { x, y }>` | `{}` | Saved coordinates for `"config"`, `"bubble"`, and `"chat"` panels. |
| `theme_color` | `object` | `{ hue_cycle: false, cycle_seconds: 20, ... }` | HSV theme cycling & custom override (`hue_cycle`, `custom_enabled`, `hue`, `saturation`, `value`, `cycle_seconds`). |
| `state_fps` | `Record<string, number>` | `{ idle: 4, blink: 8, ... }` | Per-animation-state frame rate (`1`–`24` fps). |
| `skin_scales` | `Record<string, number>` | `{ ... }` | Per-skin display scale multiplier (`0.1`–`3.0`). |
| `hotkey` | `string` | `"CommandOrControl+Shift+Space"` | Global hotkey to toggle the Chat / HUD drawer. |
| `accept_hotkey` | `string` | `"CommandOrControl+Shift+A"` | Global hotkey to accept the active diff-bubble suggestion. |
| `clipboard_watch` | `bool` | `true` | Enables deterministic local clipboard watching. |
| `auto_paste_on_accept` | `bool` | `false` | Synthesizes `Ctrl+V` into the source window after accepting a fix. |
| `bubble_auto_hide_seconds` | `number` | `0` | Auto-hide delay for the diff bubble (`0` = off, max `60`). |

### `llm` Section

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `llm.enabled` | `bool` | `true` | Master toggle for LLM chat and `smart_fix`. |
| `llm.provider` | `string` | `"openrouter"` | Active provider: `"local"`, `"openrouter"`, `"agnes"`, or `"gemini"`. |
| `llm.host` | `string` | `"127.0.0.1"` | Bind host for local `llama-server`. |
| `llm.port` | `number` | `8088` | Bind port for local `llama-server`. |
| `llm.ctx_size` | `number` | `2048` | Context window size passed to `llama-server`. |
| `llm.idle_unload_seconds` | `number` | `300` | Idle TTL (seconds) before `llama-server` is unloaded. |
| `llm.temperature` | `number` | `0.3` | Local sampling temperature (`0.0`–`2.0`). |
| `llm.top_k` | `number` | `40` | Local Top-K sampling cutoff (`1`–`200`). |
| `llm.top_p` | `number` | `0.9` | Local nucleus sampling `top_p` (`0.05`–`1.0`). |
| `llm.max_tokens` | `number` | `512` | Local max completion tokens (`64`–`8192`). |
| `llm.model_filename` | `string` | `"Qwen2.5-1.5B-Instruct-Q4_K_M.gguf"` | Exact `.gguf` filename inside `llm.models_dir`. |
| `llm.models_dir` | `string` | `".word-gremlin/models"` | Directory containing local `.gguf` models. |
| `llm.active_backend` | `string` | `"vulkan"` | Key into `llm.backends` (`vulkan`, `cpu`, `cuda-12.4`, `cuda-13.5`, `rocm`, `sycl`, `openvino`). |
| `llm.backends` | `Record<string, { server_exe, n_gpu_layers }>` | `vulkan`, `cpu` | Executable path and GPU layer count per backend. |

#### Remote Provider Blocks (`llm.openrouter`, `llm.agnes`, `llm.gemini`)
Each remote block defines `base_url`, `model`, `api_key_env`, `api_key`, `temperature`, `top_k`, `top_p`, `max_tokens`, and `extra_headers`. Word Gremlin checks `api_key_env` in the process environment first, then falls back to inline `api_key`. See [SUPPORTED_MODELS.md](SUPPORTED_MODELS.md) for provider API parameter rules and recommended presets.

### `mcp` Section

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `mcp.enabled` | `bool` | `true` | Master toggle for stdio MCP tool discovery and execution. |
| `mcp.allow_web` | `bool` | `false` | Passes `--allow-web` to `gremlin-mcp-tools`, gating `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast`. |
| `mcp.config_path` | `string` | `"mcp_servers.default.json"` | Path (relative to repo root) to the MCP server registry JSON. |
| `mcp.disabled_servers` | `string[]` | `[]` | List of server names disabled in the MCP Manager. |
| `mcp.disabled_tools` | `string[]` | `[]` | List of `<server>::<tool>` keys disabled in the MCP Manager. |

### `tts` Section (Offline Kyutai Pocket TTS v4.0 + Expressive Prosody & Audio FX)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `tts.enabled` | `bool` | `false` | Enables offline CPU neural TTS via in-process Pocket TTS. |
| `tts.auto_speak` | `bool` | `false` | Automatically speaks incoming Gremlin chat replies aloud. |
| `tts.expressive_enabled` | `bool` | `true` | Enables **Emotional Prosody** mode when the active `.wgs` skin bundles an expressive voice pack (`voice/voice_manifest.json`). Automatically loads the pinned `Q80F32` model & tokenizer specified by the skin. |
| `tts.dsp_profile` | `string` | `"post-gen-tts"` | Universal 10-slot `SPEC-DSP-ORCH-001` Audio FX mastering preset applied across **all** TTS models and voices: `"post-gen-tts"`, `"raw-clone"`, `"pre-extract"`, `"spoken-word"`, `"broadcast-vo"`, `"music-lead"`, or `"off"` (raw bypass). |
| `tts.model` | `string` | `"english_18m_refl_2026-10"` | Default Pocket TTS checkpoint name for Normal mode / non-expressive skins. |
| `tts.quant` | `string` | `"q8_0"` | Quantization (`"q8_0"`, `"q4_0"`, or `"f32"`). |
| `tts.quantize_mimi` | `bool` | `false` | Opt-in Q8 Mimi audio decoder quantization for expressive `100m-v2` models. |
| `tts.randomize_seed` | `bool` | `false` | Uses a random seed per reply when `true`; fixed manifest seed (`42`) when `false` (Benchmarks always stay deterministic). |
| `tts.skin_voices` | `Record<string, string>` | `{}` | Per-skin user voice overrides (including `:hq` / `:lt` dual-tier selectors). |
| `tts.lang` | `string` | `"en"` | Legacy language tag (unused; model selection is driven by `tts.model`). |
| `tts.speed` | `number \| null` | `null` | Runtime pitch-preserving WSOLA time-stretch speed override (`0.5`–`2.0`). |
| `tts.temperature` | `number \| null` | `null` | Runtime sampling temperature override (`0.0`–`1.5`; stock `0.3`). |
| `tts.sampler_decode_steps` | `number \| null` | `null` | Runtime decode steps override (`1`–`20`; ignored/locked to `1` on drifting/pointwise models). |
| `tts.noise_clamp` | `number \| null` | `null` | Runtime noise clamp override (`0.1`–`5.0`; `null`/`0` = unclamped). |
| `tts.eos_threshold` | `number \| null` | `null` | Runtime end-of-sequence threshold override (`-10.0`–`0.0`; stock `-1.0`). |

> **Precedence:** `tts.skin_voices[active_skin]` → `manifest.json` `persona.voice` inside `assets/skins/<active_skin>.wgs` (or `skins/<active_skin>.wgs` in portable builds) → Pocket TTS default (`alba`). Runtime voice parameters in `tts.*` (`speed`, `temperature`, `sampler_decode_steps`, `noise_clamp`, `eos_threshold`) override `persona.voice_params` in `manifest.json` when non-null; click **Reset** in **Settings → Voice & TTS** to clear overrides. Skin-only built-in character FX (`persona.voice_params.skin_fx_slot`, slots `1..=32`; Slot `1` = frozen `SPEC-DSP-PROTO-VOX-001` `#3` for `cybernetic`) are controlled exclusively by the selected voice's owning `.wgs` skin manifest and hand off directly to `SPEC-DSP-ORCH-001` Slots `S8–S9` (no user UI control; if `tts.dsp_profile` is `"off"`, `S8–S9` still run at `post-gen-tts` targets to prevent uncalibrated/clipping output).

### `radio` Section (Opt-In Pandora / `gremlin-radio-mcp`)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `radio.enabled` | `bool` | `false` | Enables the built-in `radio` MCP server (`gremlin-radio-mcp`). |
| `radio.provider` | `string` | `"pandora"` | Radio backend provider identifier (pure-Rust `libpiano` JSON API). |
| `radio.default_station` | `string` | `""` | Optional preferred station name. |
| `radio.autostart` | `bool` | `false` | Starts the background `gremlin-radio-mcp --daemon` on app launch when enabled. |
| `radio.squelch_on_speak` | `bool` | `true` | Automatically pauses radio playback while Pocket TTS is speaking and resumes afterward. |

### `weather` Section (MET Norway + OpenStreetMap Nominatim)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `weather.latitude` | `number \| null` | `null` | Saved default latitude (truncated to 4 decimal places for `api.met.no` requests). |
| `weather.longitude` | `number \| null` | `null` | Saved default longitude (truncated to 4 decimal places for `api.met.no` requests). |
| `weather.place_label` | `string` | `""` | Display label for the saved location (populated via ZIP/city lookup or manual entry). |
| `weather.unit` | `string` | `"fahrenheit"` | Display temperature unit (`"fahrenheit"` or `"celsius"`). |

## 3. `mcp_servers.default.json` Schema

Manage built-in (`gremlin_tools`) and user-installed stdio MCP servers via **Settings → MCP Tools Manager** or by editing `mcp_servers.default.json`:

```json
{
  "mcpServers": {
    "gremlin_tools": {
      "command": "./gremlin-mcp-tools",
      "args": ["--data-dir", "${USER_DATA_DIR}"]
    },
    "radio": {
      "command": "./gremlin-radio-mcp",
      "args": ["--data-dir", "${USER_DATA_DIR}"]
    }
  }
}
```

## 4. Environment Variables

| Variable | Purpose |
| :--- | :--- |
| `OPENROUTER_API_KEY` | API key for `llm.provider = "openrouter"`. |
| `AGNES_API_KEY` | API key for `llm.provider = "agnes"`. |
| `GEMINI_API_KEY` | API key (`AIza...`) from [Google AI Studio](https://aistudio.google.com/apikey) for `llm.provider = "gemini"`. |
| `WORD_GREMLIN_MODELS_DIR` | Overrides `llm.models_dir` for local `.gguf` files. |
| `WORD_GREMLIN_LLAMA_SERVER` | Overrides `llm.backends.<active_backend>.server_exe`. |
| `RAYON_NUM_THREADS` | Overrides the startup physical-core cap (`phys - 1`). |
| `HF_TOKEN` | Hugging Face token for gated Pocket TTS voice-cloning checkpoints. |
| `PANDORA_USER` | Overrides the username stored encrypted in `.word-gremlin/player.hash`. |
| `PANDORA_PASSWORD` | Overrides the password stored encrypted in `.word-gremlin/player.hash`. |
| `RUST_LOG` | Sets log filter level for `word-gremlin` (default `word_gremlin=info,warn`) and `gremlin-radio-mcp` (default `gremlin_radio_mcp=info,warn`). |
