# Word Gremlin Configuration, Models & Tuning Guide

Default settings live in the immutable [`config.default.json`](../config.default.json) baseline, while runtime changes auto-save as sparse overrides to `.word-gremlin/config.user.json` (with a UTC `saved_at` timestamp). Built-in stdio MCP tool servers live in [`mcp_servers.default.json`](../mcp_servers.default.json), while user-added servers are saved to `.word-gremlin/mcp_servers.user.json`. Built-in local GGUF model profiles live in [`models.default.json`](../models.default.json), while external/custom models can be registered in `.word-gremlin/models.user.json`. Word Gremlin enforces a strict **zero-fallback** policy for required assets: missing or malformed `config.default.json`, `dict.db` (`dict.db.zst` in portable builds), `lexicon.fst`, or active local `.gguf` / `llama-server` binaries raise an explicit error banner instead of failing silently.

## 1. File Locations & Resolution Order

1. **Repo / Portable Root Detection (`resolve_repo_root`):**
   - Portable builds check the executable's directory first for `config.default.json` alongside `skins/` (or `assets/skins/`).
   - Development builds walk up from the working directory or executable path to locate `config.default.json`, `skins/`, or `assets/skins/`.
2. **Data & Dev Asset Directories (`resolve_data_dir`, `resolve_dict_db_path`, `resolve_lexicon_fst_path`, `resolve_skins_dirs`):**
   - Uses `<repo_root>/.word-gremlin` if present; otherwise falls back to `%USERPROFILE%\.word-gremlin` (Windows) or `$HOME/.word-gremlin`.
   - Stores `config.user.json`, `mcp_servers.user.json`, `models.user.json`, `badges/` (atomic `weather.json` and external badges), `models/`, `backends/`, `mcp_tool_calls.log`, `logs/` (`5 MiB` size-capped rotating `tracing` logs), and `mcp_servers.runtime.json`.
   - In local repo dev, `dict.db`, `lexicon.fst`, `pocket_tts/`, and tracked `skins/*.wgs` resolve from `<repo_root>/assets/` when not present under `.word-gremlin/` or top-level `skins/`.
3. **Runtime MCP Materialization:**
   - Reads `mcp.config_path` (default `mcp_servers.default.json`), filters out `mcp.disabled_servers`, resolves `${USER_DATA_DIR}` and `gremlin-mcp-tools`, appends `--allow-web` when `mcp.allow_web` is `true`, and writes `.word-gremlin/mcp_servers.runtime.json`.

## 2. `config.default.json` Schema Reference

### Top-Level Settings

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `active_skin` | `string` | `"gremlin"` | Skin archive ID under `assets/skins/` (`skins/<id>.wgs` in portable releases: `"gremlin"`, `"sourCherry"`, `"kitty"`, `"cybernetic"`). |
| `mascot_position` | `{ x, y } \| null` | `null` | Saved mascot coordinates (`null` centers near bottom edge on first launch). |
| `panel_positions` | `Record<string, { x, y }>` | `{}` | Saved coordinates for `"config"`, `"bubble"`, and `"chat"` panels. |
| `theme_color` | `object` | `{ hue_cycle: false, cycle_seconds: 60, ... }` | HSV theme cycling & custom override (`hue_cycle`, `custom_enabled`, `hue`, `saturation`, `value`, `cycle_seconds`). |
| `state_fps` | `Record<string, number>` | `{ idle: 4, blink: 8, ... }` | Per-animation-state frame rate (`1`–`24` fps across `idle`, `blink`, `sniff`, `thinking`, `fixed`, `smug`, `casting`, `drag`). |
| `skin_scales` | `Record<string, number>` | `{ gremlin: 0.18, sourCherry: 0.26, kitty: 0.33, cybernetic: 0.28 }` | Per-skin display scale multiplier (`0.1`–`3.0`). |
| `hotkey` | `string` | `"CommandOrControl+Shift+Space"` | Global hotkey to toggle the Chat / HUD drawer. |
| `accept_hotkey` | `string` | `"CommandOrControl+Shift+A"` | Global hotkey to accept the active diff-bubble suggestion. |
| `hotkeys_enabled` | `bool` | `true` | Registers global keyboard shortcuts (`hotkey`, `accept_hotkey`, `proofread.hotkey`); toggleable from the system tray. |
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
| `llm.ctx_size` | `number` | `8192` | Context window size passed to `llama-server`. |
| `llm.idle_unload_seconds` | `number` | `300` | Idle TTL (seconds) before `llama-server` is unloaded. |
| `llm.temperature` | `number` | `0.3` | Local sampling temperature (`0.0`–`2.0`). |
| `llm.top_k` | `number` | `40` | Local Top-K sampling cutoff (`1`–`200`). |
| `llm.top_p` | `number` | `0.9` | Local nucleus sampling `top_p` (`0.05`–`1.0`). |
| `llm.max_tokens` | `number` | `2048` | Local max completion tokens (`64`–`8192`). |
| `llm.thinking_enabled` | `bool` | `false` | Enables local reasoning (`Think (local reasoning)` toggle in Settings → LLM & Models); passes `--reasoning auto\|off` to `llama-server` and sends `enable_thinking: false` when off. |
| `llm.reasoning_budget` | `number` | `384` | Token budget cap (`0`–`2048`) for local reasoning/thinking models when `llm.thinking_enabled` is `true` (sent as `0` when disabled). |
| `llm.model_filename` | `string` | `"Qwen3.5-2B-Q4_K_M.gguf"` | Exact `.gguf` filename inside `llm.models_dir`. |
| `llm.models_dir` | `string` | `".word-gremlin/models"` | Directory containing local `.gguf` models. |
| `llm.active_backend` | `string` | `"vulkan"` | Key into `llm.backends` (`vulkan`, `cpu`, `cuda-12.4`, `cuda-13.5`, `rocm`, `sycl`, `openvino`). |
| `llm.backends` | `Record<string, { server_exe, n_gpu_layers }>` | `vulkan`, `cpu` | Executable path and GPU layer count per backend. |

### `mcp` Section

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `mcp.enabled` | `bool` | `true` | Master toggle for stdio MCP tool discovery and execution. |
| `mcp.allow_web` | `bool` | `false` | Passes `--allow-web` to `gremlin-mcp-tools`, gating `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast`. |
| `mcp.config_path` | `string` | `"mcp_servers.default.json"` | Path (relative to repo root) to the MCP server registry JSON. |
| `mcp.disabled_servers` | `string[]` | `[]` | Server names disabled in the MCP Manager. |
| `mcp.disabled_tools` | `string[]` | `[]` | `<server>::<tool>` keys disabled in the MCP Manager. |

### `tts` Section (Offline Kyutai Pocket TTS v4.0 + Expressive Prosody & Audio FX)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `tts.enabled` | `bool` | `false` | Enables offline CPU neural TTS via in-process Pocket TTS. |
| `tts.auto_speak` | `bool` | `false` | Automatically speaks incoming Gremlin chat replies aloud. |
| `tts.expressive_enabled` | `bool` | `true` | Enables **Emotional Prosody** mode when the active `.wgs` skin bundles an expressive voice pack (`voice/voice_manifest.json`). |
| `tts.dsp_profile` | `string` | `"post-gen-tts"` | Universal 10-slot `SPEC-DSP-ORCH-001` Audio FX preset across all TTS voices: `"post-gen-tts"`, `"raw-clone"`, `"pre-extract"`, `"spoken-word"`, `"broadcast-vo"`, `"music-lead"`, or `"off"` (raw bypass). |
| `tts.model` | `string` | `"english_18m_refl_2026-10"` | Default Pocket TTS checkpoint for Normal mode / non-expressive skins. |
| `tts.quant` | `string` | `"q8_0"` | Quantization (`"q8_0"` or `"q4_0"`). Matching GGUF checkpoints are downloaded on demand on startup/selection into `.word-gremlin/pocket_tts/` (overridable via `WORD_GREMLIN_TTS_ASSETS_URL`). |
| `tts.quantize_mimi` | `bool` | `false` | Opt-in Q8 Mimi audio decoder quantization for expressive `100m-v2` models. |
| `tts.randomize_seed` | `bool` | `false` | Random seed per reply when `true`; fixed manifest seed (`42`) when `false` (Benchmarks always stay deterministic). |
| `tts.skin_voices` | `Record<string, string>` | `{}` | Per-skin user voice overrides (including `:hq` / `:lt` dual-tier selectors). |
| `tts.lang` | `string` | `"en"` | Legacy language tag (unused; model selection is driven by `tts.model`). |
| `tts.speed` | `number \| null` | `null` | Runtime pitch-preserving WSOLA time-stretch override (`0.5`–`2.0`). |
| `tts.temperature` | `number \| null` | `null` | Runtime sampling temperature override (`0.0`–`1.5`; stock `0.3`). |
| `tts.sampler_decode_steps` | `number \| null` | `null` | Runtime decode steps override (`1`–`20`; locked to `1` on drifting/pointwise models). |
| `tts.noise_clamp` | `number \| null` | `null` | Runtime noise clamp override (`0.1`–`5.0`; `null`/`0` = unclamped Gaussian). |
| `tts.eos_threshold` | `number \| null` | `null` | Runtime end-of-sequence threshold override (`-10.0`–`0.0`; stock `-1.0`). |

> **Precedence:** `tts.skin_voices[active_skin]` → `manifest.json` `persona.voice` inside the `.wgs` skin → Pocket TTS default (`alba`). Non-null `tts.*` runtime sliders override `persona.voice_params`; click **Reset** in **Settings → Voice & TTS** to clear overrides. Skin-only character FX (`persona.voice_params.skin_fx_slot`, e.g. Slot `1` = `Proto-VOX #3` on `cybernetic`) follow the selected voice's owning skin and hand off directly to `SPEC-DSP-ORCH-001` Slots `S8–S9`.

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
| `weather.latitude` | `number \| null` | `null` | Saved default latitude (truncated to 4 decimal places for `api.met.no`). |
| `weather.longitude` | `number \| null` | `null` | Saved default longitude (truncated to 4 decimal places for `api.met.no`). |
| `weather.place_label` | `string` | `""` | Display label for the saved location (populated via ZIP/city lookup or manual entry). |
| `weather.unit` | `string` | `"fahrenheit"` | Display temperature unit (`"fahrenheit"` or `"celsius"`). |

### `proofread` Section (Proofread Review Dialog & Tier 1.5 Smart Ranking)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `proofread.auto_escalate_words` | `int` | `100` | Clipboard word-count threshold (`> 100 words`) that opens the Proofread Review Dialog instead of the quick-fix bubble (`0` disables auto-escalation). |
| `proofread.hotkey` | `string` | `"CommandOrControl+Shift+P"` | Global shortcut to open the Proofread Review Dialog. |
| `proofread.prose_threshold` | `number` | `0.60` | Upper hysteresis threshold (`P_prose >= 0.60`) classifying a paragraph as prose. |
| `proofread.code_threshold` | `number` | `0.35` | Lower hysteresis threshold (`P_prose <= 0.35`) classifying a paragraph as code/markup. |
| `proofread.phonetic_enabled` | `bool` | `true` | Enables Double-Metaphone `phonetic.fst` lookup alongside `lexicon.fst` in Tier 1+ ranking. |
| `proofread.chunk_max_chars` | `int` | `1200` | Maximum target character size per paragraph-gated Tier 2 LLM Deep Pass chunk. |
| `proofread.auto_paste_on_apply` | `bool` | `false` | Automatically pastes corrected clipboard text on **Apply & Copy**. |
| `proofread.poll_wgb_on_startup` | `bool` | `true` | Scans `.word-gremlin/active_wgb_sessions.json` and `recent_doc_dirs` on startup for orphaned `.wgb` crash backups. |
| `proofread.recent_doc_dirs` | `string[]` | `[]` | Recently opened document parent directories (capped at `16`) scanned during startup `.wgb` recovery polling. |
| `proofread.smart_ranking.enabled` | `bool` | `false` | Master toggle for optional Tier 1.5 Ettin-68M GEC sidecar (`wg-gec-worker`; lazy-loaded under `.word-gremlin/models/ranker/`, `0 B` when off or idle). |
| `proofread.smart_ranking.model_id` | `string` | `"ettin-gec-int8"` | Active Tier 1.5 GEC model (`"ettin-gec-int8"`; legacy `"distilbert-mlm-int8"` configs auto-migrate). |
| `proofread.smart_ranking.automate_threshold` | `number` | `0.85` | Calibrated `P_edit` confidence threshold (`tau_auto`) for automated Tier 1.5 corrections (`calibration_lock.json`: `T_cal = 2.0023`, `tau_suggest = 0.40`). |
| `proofread.smart_ranking.rank_code_vs_prose` | `bool` | `false` | Deprecated legacy flag retained for config compatibility; Stage 0 deterministic segmentation is authoritative. |
| `proofread.smart_ranking.rank_selection_pills` | `bool` | `true` | Deprecated legacy flag retained for config compatibility; Ettin-68M runs single-pass paragraph tagging. |
| `proofread.smart_ranking.rank_hotfix` | `bool` | `true` | Automatically runs Tier 1.5 Ettin-68M GEC on multi-word Hot-Fix clipboard clips. |

## 3. `mcp_servers.default.json` Schema

Manage built-in (`gremlin_tools`, `radio`) and user-installed stdio MCP servers via **Settings → MCP Tools Manager** or by editing `mcp_servers.default.json`:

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

## 4. `models.default.json` & `.word-gremlin/models.user.json` Schema

Word Gremlin loads the local GGUF dropdown in **Settings → Models & LLM** from the shipped [`models.default.json`](../models.default.json) baseline and merges any custom entries from `.word-gremlin/models.user.json` (matching `key` or `filename` overrides a built-in entry; new entries are appended). Any `.gguf` file dropped directly into `.word-gremlin/models/` is also auto-discovered.

### External Model Template (`.word-gremlin/models.user.json`)

Create `.word-gremlin/models.user.json` using the template below to register external Hugging Face GGUFs (for one-click **Download** + **Use** in Settings) or local-only GGUFs (omit `url` when the file already lives in `.word-gremlin/models/`):

```json
{
  "models": [
    {
      "key": "Phi-4-mini-instruct-Q4_K_M.gguf",
      "label": "Phi-4 Mini Instruct (Q4_K_M)",
      "filename": "Phi-4-mini-instruct-Q4_K_M.gguf",
      "size_hint": "~2.5 GB",
      "ctx_size": 8192,
      "n_gpu_layers": 0,
      "url": "https://huggingface.co/unsloth/Phi-4-mini-instruct-GGUF/resolve/main/Phi-4-mini-instruct-Q4_K_M.gguf"
    }
  ]
}
```

| Field | Required | Default | Description |
| :--- | :--- | :--- | :--- |
| `filename` | **Yes** | — | Exact `.gguf` basename saved under `llm.models_dir` (no `/`, `\`, or `..`). |
| `url` | No | `""` | Direct `https://` download URL (e.g., Hugging Face `/resolve/main/...`). Leave empty for local-only `.gguf` files already on disk. |
| `key` | No | `filename` | Unique selector identifier (no `/`, `\`, or `..`). |
| `label` | No | `filename` | Display name shown in the **Settings → Models & LLM** dropdown. |
| `size_hint` | No | `"custom"` | Human-readable size badge shown next to `label` (e.g., `"~2.5 GB"`). |
| `ctx_size` | No | `8192` | Advisory context window size metadata for the profile. |
| `n_gpu_layers` | No | `0` | Advisory GPU layer hint metadata (runtime GPU offload follows `llm.active_backend`). |

> **Validation:** Malformed JSON, non-`.gguf` filenames, path separators (`/` or `\` or `..`), or non-`https://` URLs raise an explicit error instead of failing silently.

## 5. Environment Variables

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
| `WG_BUILD_DATE` | Optional compile-time override for the Settings version pill build string (defaults to `v<version>`). |

## 6. Remote Provider API Keys, Supported Models & Tuning

Word Gremlin checks each provider's environment variable first, then falls back to the inline key saved in **Settings → LLM & Models**.

### Remote Provider API Keys

| Provider | Env Variable | Where to Get a Key |
| :--- | :--- | :--- |
| **Google Gemini** | `GEMINI_API_KEY` | [Google AI Studio](https://aistudio.google.com/apikey) → **Create API key** (`AIza...`). Quota resets at midnight PT. |
| **OpenRouter** | `OPENROUTER_API_KEY` | [openrouter.ai/keys](https://openrouter.ai/keys) → **Create Key**. If `openrouter/free` returns 404, enable model prompt policy at [openrouter.ai/settings/privacy](https://openrouter.ai/settings/privacy). |
| **Agnes AI** | `AGNES_API_KEY` | [apihub.agnes-ai.com](https://apihub.agnes-ai.com) → API key dashboard. |

### Provider Discovery & Parameter Rules

* **Local (`llama.cpp`):** `sidecar/installer.rs` queries `ggml-org/llama.cpp` releases (including `prerelease` `b*` binary builds, skipping drafts) and matches platform/backend zips (`vulkan`, `cpu`, `cuda-12.4`, `cuda-13.5`, `rocm`, `sycl`, `openvino`). Always sends `temperature`, `top_k`, `top_p`, and `max_tokens`.
* **OpenRouter (`https://openrouter.ai/api/v1`):** Reads `supported_parameters` and `default_parameters` from `/v1/models` to auto-adapt visible sliders; pins `openrouter/free` at the top.
* **Agnes AI (`https://apihub.agnes-ai.com/v1`):** Supports all four knobs (`temperature`, `top_k`, `top_p`, `max_tokens`). For reasoning models (`agnes-3.0-pro`), use `max_tokens` `2048`–`8192`.
* **Google Gemini (`https://generativelanguage.googleapis.com/v1beta/openai`):** Strips `models/` prefixes, filters out non-chat media/embedding models, and **never sends `top_k`**. Keep `temperature` at `1.0` on Gemini 3.x models (`gemini-3.5-flash-lite` and `gemma-4-31b-it` handle multi-turn MCP loops well within standard RPM limits). For Gemini `3.6+` and `4.x`, custom `temperature`/`top_p`/`top_k` sliders are automatically hidden and omitted while keeping `max_tokens` (`2048+` recommended for thinking tokens).

### Built-In Local GGUF Profiles & Provider Defaults

| Local Model | Quant | Size | Context | Good For |
| :--- | :--- | :--- | :--- | :--- |
| `Qwen3.5-4B-Q3_K_M.gguf` | `Q3_K_M` | ~2.1 GB | 8192 | Highest-quality 4 GB Vulkan GPU chat & MCP tool calling |
| `Phi-4-mini-instruct-Q4_K_M.gguf` | `Q4_K_M` | ~2.5 GB | 8192 | Strong 3.8B instruction following, reasoning & structured edits (`unsloth/Phi-4-mini-instruct-GGUF:Q4_K_M`) |
| `Spark-X2.6-4B-Q4_K_M.gguf` | `Q4_K_M` | ~3.5 GB | 8192 | High-capability 4B on-device agent, coding & tool-calling model (`XHToken/Spark-X2.6-4B-GGUF:Q4_K_M`) |
| `Qwen3.5-2B-Q4_K_M.gguf` | `Q4_K_M` | ~1.2 GB | 8192 | Balanced default for both CPU-only and 4 GB GPU tool calling |
| `LFM3-1.7B-QAD-Q4_0.gguf` | `Q4_0` | ~1.0 GB | 8192 | Fast hybrid conv+attention agent & quick fixes |
| `Qwen3.5-0.8B-Q6_K.gguf` | `Q6_K` | ~0.6 GB | 8192 | Ultra-fast / low-RAM CPU-only tier |

| Provider | Default Model | `temperature` | `top_k` | `top_p` | `max_tokens` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `local` | `Qwen3.5-2B-Q4_K_M.gguf` | `0.30` | `40` | `0.90` | `2048` |
| `openrouter` | `openrouter/free` | `0.40` | `40` | `0.95` | `4096` |
| `agnes` | `agnes-3.0-flash` | `0.30` | `40` | `0.90` | `2048` |
| `gemini` | `gemini-3.5-flash-lite` | `1.00` | *(omitted)* | `0.95` | `4096` |

### Recommended Tuning Quick-Reference

* **Spellcheck / `smart_fix`:** `Temp 0.10–0.30` (`smart_fix` forces `0.10` on local/OpenRouter/Agnes and preserves your value on Gemini 3.x), `Top-K 20–40`, `Top-P 0.80–0.90`.
* **Co-pilot Chat:** `Temp 0.50–0.70` (`1.00` on Gemini 3.x), `Top-K 40–60`, `Top-P 0.90–0.95`, `Max Tok 2048–4096`.
* **Pocket TTS:** `Speed 1.00×` (natural) or `1.15×–1.30×` (brisk); `Temp 0.30` (stock `18m-refl`) or `0.45–0.65` (livelier); `Noise Off` (unclamped) or `1.5–2.5` (tame artifacts); `EOS -1.00` (stock) or `-2.00` to `-3.00` (longer tail).
