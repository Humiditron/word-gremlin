# Word Gremlin Configuration Guide

All Word Gremlin runtime settings live in a single unified JSON file ([`config.default.json`](../config.default.json)), with stdio MCP tool servers defined in [`mcp_servers.default.json`](../mcp_servers.default.json). Word Gremlin enforces a strict **zero-fallback** policy: if a configured file, model, binary, or API key is missing or malformed, the app surfaces an explicit error instead of silently substituting defaults.

---

## 1. File Locations & Resolution Order

1. **Repo / Portable Root Detection (`resolve_repo_root`):**
   - In portable builds, Word Gremlin checks the executable's own directory first for `config.default.json` and `skins/`.
   - In development (`cargo tauri dev`), it walks up from the current working directory (or executable path) to find `config.default.json`.
2. **Data Directory (`resolve_data_dir`):**
   - Uses `<repo_root>/.word-gremlin` if present; otherwise falls back to `%USERPROFILE%\.word-gremlin` (Windows) or `$HOME/.word-gremlin`.
   - Stores `dict.db`, `frequency_dictionary_en.txt`, downloaded `.gguf` models (`.word-gremlin/models/`), `mcp_tool_calls.log`, and the generated `mcp_servers.runtime.json`.
3. **Runtime MCP Materialization:**
   - On preflight, Word Gremlin reads `mcp.config_path` (default `mcp_servers.default.json`), resolves `${USER_DATA_DIR}` and the `gremlin-mcp-tools` binary path, appends `--allow-web` if `mcp.allow_web` is `true`, and writes `.word-gremlin/mcp_servers.runtime.json`.

---

## 2. `config.default.json` Schema Reference

### Top-Level Settings

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `profile` | `string` | `"4_gpu_2gb"` | Active baseline local profile key (`"1_cpu_4gb"` or `"4_gpu_2gb"`). |
| `active_skin` | `string` | `"kitty"` (Rust default: `"sourCherry"`) | Folder ID under `skins/` for the active desktop mascot skin. |
| `mascot_position` | `{ x, y } \| null` | `{ "x": 20, "y": 884 }` | Saved screen coordinates of the mascot sprite. |
| `panel_positions` | `Record<string, { x, y }>` | `{ chat, config, bubble }` | Saved screen coordinates for `"config"`, `"bubble"`, and `"chat"` panels. |
| `theme_color` | `object` | `{ hue_cycle: true, ... }` | HSV theme override (`hue_cycle`, `custom_enabled`, `hue`, `saturation`, `value`, `cycle_seconds`). |
| `state_fps` | `Record<string, number>` | `{ idle: 4, blink: 8, ... }` | Per-animation-state frame rate (`1`–`24` fps). |
| `skin_scales` | `Record<string, number>` | `{}` | Per-skin display scale multiplier (`0.1`–`3.0`). |
| `hotkey` | `string` | `"CommandOrControl+Shift+Space"` | Global hotkey to toggle the Chat / HUD drawer (`gremlin://toggle-chat`). |
| `accept_hotkey` | `string` | `"CommandOrControl+Shift+A"` | Global hotkey to accept the active diff-bubble suggestion. |
| `clipboard_watch` | `bool` | `true` | Enables deterministic local clipboard watching (SymSpell + Harper). |
| `auto_paste_on_accept` | `bool` | `false` | Automatically synthesizes `Ctrl+V` into the source window after accepting a fix. |
| `bubble_auto_hide_seconds` | `number` | `0` | Auto-hide delay for the diff bubble (`0` = off, max `60`). |

### `llm` Section

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `llm.enabled` | `bool` | `true` | Master toggle for LLM chat and `smart_fix` inference. |
| `llm.provider` | `string` | `"openrouter"` (Rust default: `"local"`) | Active inference provider: `"local"`, `"openrouter"`, `"agnes"`, or `"openai"`. |
| `llm.host` | `string` | `"127.0.0.1"` | Bind host for the local `llama-server` sidecar. |
| `llm.port` | `number` | `8088` | Bind port for the local `llama-server` sidecar. |
| `llm.ctx_size` | `number` | `2048` | Context window size passed to `llama-server`. |
| `llm.idle_unload_seconds` | `number` | `300` | Idle TTL (seconds) before the local `llama-server` process is reaped. |
| `llm.model_filename` | `string` | `"Qwen2.5-1.5B-Instruct-Q4_K_M.gguf"` | Exact `.gguf` filename inside `llm.models_dir` (no glob guessing). |
| `llm.models_dir` | `string` | `".word-gremlin/models"` | Directory containing local `.gguf` models. |
| `llm.active_backend` | `string` | `"vulkan"` | Key into `llm.backends` (e.g., `"cpu"` or `"vulkan"`). |
| `llm.backends` | `Record<string, { server_exe, n_gpu_layers }>` | `cpu`, `vulkan` | Explicit path to `llama-server.exe` and GPU layer offload count per backend. |

#### Remote Provider Blocks (`llm.openrouter`, `llm.agnes`, `llm.openai`)

All three remote providers share the same OpenAI-compatible `/chat/completions` schema so you can switch providers in Settings without overwriting your other API keys or model IDs:

| Field | `llm.openrouter` Default | `llm.agnes` Default | `llm.openai` Default |
| :--- | :--- | :--- | :--- |
| `base_url` | `"https://openrouter.ai/api/v1"` | `"https://apihub.agnes-ai.com/v1"` | `"https://api.openai.com/v1"` |
| `model` | `"openrouter/free"` | `"agnes-3.0-flash"` | `"gpt-5.5"` (Rust default: `"gpt-4o-mini"`) |
| `api_key_env` | `"OPENROUTER_API_KEY"` | `"AGNES_API_KEY"` | `"OPENAI_API_KEY"` |
| `api_key` | `""` | `""` | `""` |
| `max_tokens` | `8192` (Rust default: `2048`) | `2048` | `1024` |
| `extra_headers` | `{ "X-Title": "Word Gremlin" }` | `{}` | `{}` |

> **API Key Resolution:** Word Gremlin checks the environment variable named in `api_key_env` first; if unset/empty, it reads the inline `api_key` field. If both are empty, preflight fails loudly.

### `mcp` Section

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `mcp.enabled` | `bool` | `true` | Enables stdio MCP tool discovery and execution during chat. |
| `mcp.allow_web` | `bool` | `true` | Passes `--allow-web` to `gremlin-mcp-tools`, gating `web_dict_lookup` and `wiki_lookup`. |
| `mcp.config_path` | `string` | `"mcp_servers.default.json"` | Path (relative to repo root) to the MCP server template JSON. |

### `tts` Section (Offline Kyutai Pocket TTS v4.0 — 18M)

| Key | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `tts.enabled` | `bool` | `true` (Rust default: `false`) | Enables offline CPU neural TTS via in-process Kyutai Pocket TTS v4.0 (`english_18m_refl_2026-10`). |
| `tts.auto_speak` | `bool` | `true` (Rust default: `false`) | Automatically speaks incoming Gremlin chat replies aloud. |
| `tts.model` | `string` | `"english_18m_refl_2026-10"` | Pocket TTS v4.0 checkpoint name (`english_18m_refl_2026-10`, `english_7m_2026-10`, `english_2m_2026-10`). |
| `tts.quant` | `string` | `"q8_0"` | Quantization (`"q8_0"` for fast int8 CPU inference, or `"f32"`). |
| `tts.voice` | `string` | `""` | Global fallback voice name (if neither `skin_voices` nor skin `persona.voice` is set). |
| `tts.skin_voices` | `Record<string, string>` | `{}` | Optional per-skin user voice overrides (e.g. `{ "cybernetic": "cybernetic" }`), taking precedence over `persona.voice` in `skins/<id>/skin.json`. |
| `tts.lang` | `string` | `"en"` | Language tag. |

> **Per-Skin Voice Precedence:** `tts.skin_voices[active_skin]` → `skins/<active_skin>/skin.json` `persona.voice` → `tts.voice` → Pocket TTS default (`alba`).

#### Custom Voices (Optional)
- Drop any Pocket TTS v4.0 `.safetensors` voice embedding into `skins/<skin_id>/voice/<name>.safetensors` (e.g., `skins/cybernetic/voice/cybernetic.safetensors`) or `.word-gremlin/voices/<name>.safetensors`.
- Skin-bundled voices appear automatically in the Voice dropdown (`★ <name> (custom)`) and become that skin's default voice if `persona.voice` is unset.
- To export a new `.safetensors` voice embedding locally from a 5–10s audio clip (`.wav`, `.mp3`, `.flac`), accept the gated terms at `https://huggingface.co/kyutai/pocket-tts`, run `uvx hf auth login` (or set `HF_TOKEN`), and run:
  ```powershell
  python scripts/skin_tools/scripts/create_voice.py --input my_voice.wav --skin cybernetic
  ```

---

## 3. `mcp_servers.default.json` Schema Reference

Word Gremlin uses standard stdio MCP server definitions:

```json
{
  "mcpServers": {
    "gremlin_tools": {
      "command": "./gremlin-mcp-tools",
      "args": [
        "--data-dir",
        "${USER_DATA_DIR}"
      ]
    }
  }
}
```

- **`${USER_DATA_DIR}`** is automatically replaced with the resolved `.word-gremlin` directory when generating `.word-gremlin/mcp_servers.runtime.json`.
- Built-in `gremlin_tools` exposes: `dict_lookup`, `user_dict_add`, `notes_append`, `notes_search`, plus `--allow-web`-gated `web_dict_lookup` and `wiki_lookup`.

---

## 4. Environment Variables

| Variable | Purpose |
| :--- | :--- |
| `OPENROUTER_API_KEY` | API key for `llm.provider = "openrouter"` (unless overridden via `api_key_env` or inline `api_key`). |
| `AGNES_API_KEY` | API key for `llm.provider = "agnes"`. |
| `OPENAI_API_KEY` | API key for `llm.provider = "openai"`. |
| `WORD_GREMLIN_MODELS_DIR` | Overrides `llm.models_dir` for local `.gguf` files. |
| `WORD_GREMLIN_LLAMA_SERVER` | Overrides `llm.backends.<active_backend>.server_exe` for `llama-server`. |
| `RAYON_NUM_THREADS` | Overrides the startup physical-core cap (`phys - 1`) for the global Rayon thread pool. |
| `HF_TOKEN` | Hugging Face access token for gated Pocket TTS voice-cloning checkpoints (`uvx hf auth login` also works). |

---

## 5. Examples & Use Cases

### Use Case A: OpenRouter Free Router (`openrouter/free`) — Higher Thinking & Tool Calling
Best when you want strong reasoning and automatic tool-capable model routing across OpenRouter's free models without downloading local GGUFs.

```json
"llm": {
  "enabled": true,
  "provider": "openrouter",
  "openrouter": {
    "base_url": "https://openrouter.ai/api/v1",
    "model": "openrouter/free",
    "api_key_env": "OPENROUTER_API_KEY",
    "api_key": "",
    "max_tokens": 2048,
    "extra_headers": {
      "X-Title": "Word Gremlin"
    }
  }
}
```

- **Notes:** Free-tier accounts are capped at **20 RPM** and **50 requests/day** (increasing to **1,000 requests/day** after purchasing at least \$10 in lifetime credits). If OpenRouter returns a `404` data-policy error, enable free-model prompt settings at `https://openrouter.ai/settings/privacy`.

### Use Case B: Agnes AI (`agnes-3.0-flash`) — Fast, Generous Cloud Tier
Best for fast multimodal/agentic chat and MCP tool calling using your Agnes AI key.

```json
"llm": {
  "enabled": true,
  "provider": "agnes",
  "agnes": {
    "base_url": "https://apihub.agnes-ai.com/v1",
    "model": "agnes-3.0-flash",
    "api_key_env": "AGNES_API_KEY",
    "api_key": "",
    "max_tokens": 2048
  }
}
```

### Use Case C: Offline Local `llama.cpp` + Manual Larger GGUF Extension
The Settings UI offers the two condensed baselines (`1_cpu_4gb` and `4_gpu_2gb`), both using `Qwen2.5-1.5B-Instruct-Q4_K_M.gguf`. To run a larger or custom local GGUF (for example, `Qwen2.5-7B-Instruct-Q4_K_M.gguf` on an 8 GB GPU), drop the `.gguf` file into `.word-gremlin/models/` and edit `config.default.json`:

```json
"llm": {
  "enabled": true,
  "provider": "local",
  "ctx_size": 4096,
  "model_filename": "Qwen2.5-7B-Instruct-Q4_K_M.gguf",
  "models_dir": ".word-gremlin/models",
  "active_backend": "vulkan"
}
```

### Use Case D: Custom OpenAI-Compatible Endpoint (Groq, Gemini, or Remote Ollama)
Use the `"openai"` provider slot to point at any OpenAI-compatible `/chat/completions` endpoint. For example, Groq:

```json
"llm": {
  "enabled": true,
  "provider": "openai",
  "openai": {
    "base_url": "https://api.groq.com/openai/v1",
    "model": "qwen/qwen3.8-27b",
    "api_key_env": "GROQ_API_KEY",
    "api_key": "",
    "max_tokens": 1024
  }
}
```

### Use Case E: Adding a Custom Stdio MCP Server
Register additional local stdio MCP servers under `mcpServers` in [`mcp_servers.default.json`](../mcp_servers.default.json). Word Gremlin discovers every tool via `tools/list` on startup:

```json
{
  "mcpServers": {
    "gremlin_tools": {
      "command": "./gremlin-mcp-tools",
      "args": ["--data-dir", "${USER_DATA_DIR}"]
    },
    "my_custom_tools": {
      "command": "C:\\tools\\my-mcp-server.exe",
      "args": ["--stdio"]
    }
  }
}
```
