# Supported Models, Provider APIs & Tuning Guide

Word Gremlin supports both **local offline GGUF inference (`llama.cpp`)** and **remote OpenAI-compatible APIs** (`OpenRouter`, `Agnes AI`, and `Google Gemini`). This guide explains how Word Gremlin discovers models, selects compatible sampling parameters per provider, obtains API keys, and recommends tuning values for every slider in **Settings**.

---

## 1. How to Get API Keys (Per Remote Provider)

Word Gremlin checks each provider's environment variable first, then falls back to the inline key saved in **Settings → LLM & Models**.

| Provider | Env Variable | Free Tier Available? | Where to Get a Key |
| :--- | :--- | :--- | :--- |
| **Google Gemini** | `GEMINI_API_KEY` | **Yes** (no credit card required) | 1. Open [Google AI Studio](https://aistudio.google.com/apikey) and sign in with a Google account.<br>2. Click **Create API key** (creates or selects a Google Cloud project).<br>3. Copy the `AIza...` key and paste it into **Settings → LLM & Models → Google Gemini** (or set `GEMINI_API_KEY`).<br>*Note: Free-tier quota is shared across all keys in the same project and resets at midnight Pacific Time.* |
| **OpenRouter** | `OPENROUTER_API_KEY` | **Yes** (`openrouter/free` & `:free` models) | 1. Sign in at [OpenRouter](https://openrouter.ai/) and open [openrouter.ai/keys](https://openrouter.ai/keys).<br>2. Click **Create Key** and paste it into **Settings → LLM & Models → OpenRouter** (or set `OPENROUTER_API_KEY`).<br>3. If `openrouter/free` returns a 404 data-policy error, enable the free-model prompt policy at [openrouter.ai/settings/privacy](https://openrouter.ai/settings/privacy). |
| **Agnes AI** | `AGNES_API_KEY` | Account-dependent | 1. Sign in at [Agnes AI](https://apihub.agnes-ai.com) and open your API key dashboard.<br>2. Generate an API key and paste it into **Settings → LLM & Models → Agnes AI** (or set `AGNES_API_KEY`). |

---

## 2. How Word Gremlin Queries Models & Selects Parameters

### Local (`llama.cpp` + GGUF Profiles)
- **Backend Binary Discovery (`src-tauri/src/sidecar/installer.rs`):**
  - Queries `GET https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15`.
  - Skips `draft` releases while **including** `prerelease` tags (since `ggml-org/llama.cpp` tags all `b*` binary builds such as `b13146` as `prerelease: true`, whereas `/releases/latest` can resolve to non-binary source tags like `v1.1.1`).
  - Selects the newest release containing the platform/backend zip (`llama-*-bin-win-vulkan-x64.zip`, `cpu`, `cuda-12.4` + `cudart`, `cuda-13.5` + `cudart`, `rocm`, `sycl`, `openvino`).
- **Local Model Profiles:**
  - Built-in one-click downloads from Hugging Face (`gemma-4-E2B-it-Q4_K_M.gguf`, `granite-4.2-3b-Q4_K_M.gguf`, `LFM3-1.7B-QAD-Q4_0.gguf`, `Qwen2.5-1.5B-Instruct-Q4_K_M.gguf`) plus automatic scanning of any `.gguf` placed in `.word-gremlin/models/`.
- **Parameters Sent:** Always sends `temperature`, `top_k`, `top_p`, and `max_tokens`.

### OpenRouter (`https://openrouter.ai/api/v1`)
- **Discovery Query:** `GET https://openrouter.ai/api/v1/models`
- **Capability Introspection:** OpenRouter's catalog response includes `supported_parameters` (e.g. `["temperature", "top_p", "top_k", "max_tokens", "tools"]`), `default_parameters` (`temperature`, `top_p`, `top_k`), and `top_provider.max_completion_tokens`.
- **Automatic UI Adaptation:**
  - When you pick a specific model from the OpenRouter dropdown, Word Gremlin reads its `supported_parameters` to show/hide `Temp`, `Top-K`, and `Top-P`.
  - If `default_parameters` supplies recommended values for that slug, the sliders auto-populate to match.
  - `openrouter/free` (Auto Router) is pinned at the top of the list; OpenRouter accepts `temperature`, `top_p`, `top_k`, and `max_tokens` and silently drops any field unsupported by the downstream routed host.

### Agnes AI (`https://apihub.agnes-ai.com/v1`)
- **Discovery Query:** `GET https://apihub.agnes-ai.com/v1/models` (filtered to chat-compatible IDs when **Chat models only** is enabled).
- **Parameters Sent:** Agnes models (`agnes-3.0-flash`, `agnes-3.0-pro`, `agnes-2.5-pro`, etc.) support **all four** knobs: `temperature`, `top_k`, `top_p`, and `max_tokens`. For reasoning-capable Agnes models (`agnes-3.0-pro`), increase `Max Tok` (`2048`–`8192`) so thinking tokens do not truncate the reply.

### Google Gemini (`https://generativelanguage.googleapis.com/v1beta/openai`)
- **Discovery Query:** `GET https://generativelanguage.googleapis.com/v1beta/openai/models` (strips any `models/` prefix from returned IDs).
- **Chat-Only Filtering:** Excludes non-chat media/embedding families (`imagen`, `veo`, `lyria`, `banana`, `genie`, `aqa`, `embedding`, `tts-`, `whisper`, `transcribe`, `live`, `audio`, `moderation`).
- **Model-Aware Parameter Rules (`src-tauri/src/sidecar/chat.rs` & `src/settings/llm_section.ts`):**
  - **`top_k` is never sent** to Gemini's OpenAI-compatibility endpoint (it rejects unknown OpenAI fields).
  - **Gemini 3.5 / 3.1 Flash-Lite & Gemma 4** (`gemini-3.5-flash-lite`, `gemini-3.1-flash-lite`, `gemma-4-31b-it`, `gemma-4-26b-a4b-it`): sends `temperature`, `top_p`, and `max_tokens`. Keep `temperature` at `1.0` on Gemini 3.x models so reasoning stays stable; `smart_fix` also preserves `temperature` on Gemini instead of forcing `0.1`.
  - **Gemini 3.6+ & 4.x** (`gemini-3.6*`, `gemini-3.8*`, `gemini-3.9*`, `gemini-4*`): Google deprecated custom `temperature`, `top_p`, and `top_k` on these models, so Word Gremlin hides those sliders and omits them from requests while keeping `max_tokens` (`2048+` recommended since internal thinking tokens count toward `max_tokens`).
  - **Free-Tier RPM Tip:** `gemini-3.5-flash-lite` (~15 RPM) and `gemma-4-31b-it` (~30 RPM) handle multi-turn MCP tool loops much better than `gemini-3.8-flash` (~5 RPM).

---

## 3. Supported Models & Default Presets

### Built-in Local GGUF Models
| Model | Quant | Size | Context | Good For |
| :--- | :--- | :--- | :--- | :--- |
| `LFM3-1.7B-QAD-Q4_0.gguf` | `Q4_0` | ~1.0 GB | 4096 | Fastest local CPU/GPU responses & quick fixes |
| `Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` | `Q4_K_M` | ~1.0 GB | 2048 | Crisp instruction following & spellcheck |
| `granite-4.2-3b-Q4_K_M.gguf` | `Q4_K_M` | ~2.1 GB | 4096 | Balanced reasoning & tool calling |
| `gemma-4-E2B-it-Q4_K_M.gguf` | `Q4_K_M` | ~2.9 GB | 4096 | Higher-quality chat & rewriting |

### Provider Default Presets (`config.default.json`)
| Provider | Default Model | `temperature` | `top_k` | `top_p` | `max_tokens` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `local` | `Qwen2.5-1.5B-Instruct-Q4_K_M.gguf` | `0.30` | `40` | `0.90` | `512` |
| `openrouter` | `openrouter/free` | `0.40` | `40` | `0.95` | `2048` |
| `agnes` | `agnes-3.0-flash` | `0.30` | `40` | `0.90` | `2048` |
| `gemini` | `gemini-3.5-flash-lite` | `1.00` | *(n/a)* | `0.95` | `2048` |

---

## 4. Deep Dive: Every Slider & Setting

### General & Skin
| Control | Range / Type | Default | What It Does & Good Settings |
| :--- | :--- | :--- | :--- |
| **Skin** | Dropdown | `gremlin` | Active `.wgs` skin archive (`assets/skins/<id>.wgs` in dev; `skins/<id>.wgs` in portable releases). |
| **Size** | `0.10×` – `3.00×` | Per-skin (`0.20–0.35`) | Display size of the desktop mascot. |
| **Clipboard Inspector** | Toggle | `true` | Runs Tier 1/2 local spellcheck (`< 15 ms`) whenever you copy text. |
| **Auto-paste on Accept (Ctrl+V)** | Toggle | `false` | Automatically sends `Ctrl+V` into the source app after accepting a fix. |
| **Auto-hide** | `0` – `60 s` | `0 s` (never) | Auto-dismisses the diff bubble after N seconds. `8–12 s` is great if you want hands-free cleanup. |

### MCP Tools Manager
| Control | Type | Default | What It Does & Good Settings |
| :--- | :--- | :--- | :--- |
| **Enable MCP Tools** | Toggle | `true` | Enables stdio tool calling (`dict_lookup`, `user_dict_add`, `notes_*`, plus user MCP servers). |
| **Allow Web Lookup (web_dict / wiki / weather)** | Toggle | `false` | Enables `web_dict_lookup`, `wiki_lookup`, `geocode_place`, `get_current_weather`, and `get_forecast`. Leave `false` for strict offline privacy; enable when you want live web or MET Norway weather lookups. |
| **Per-Server / Per-Tool Toggles** | Checkboxes | Enabled | Disables noisy tools so small local models don't waste context or misfire. |

### LLM Sampling & Generation
| Slider | Range | Default | What It Does | Recommended Settings |
| :--- | :--- | :--- | :--- | :--- |
| **Temp** | `0.00` – `2.00` | `0.30` (`1.00` Gemini) | Controls randomness. Lower = deterministic & faithful; higher = more creative. Note: `smart_fix` forces `0.10` on local/OpenRouter/Agnes, and preserves your setting on Gemini 3.x. | **Local/Agnes Spellcheck:** `0.10–0.30`<br>**Co-pilot Chat:** `0.50–0.70`<br>**Gemini 3.x:** `1.00` |
| **Top-K** | `1` – `200` | `40` | Caps candidate tokens per step to the top *K* most likely tokens (active on `local`, `openrouter`, `agnes`; omitted on `gemini`). | **Focused / Code:** `20–40`<br>**Conversational:** `40–60` |
| **Top-P** | `0.05` – `1.00` | `0.90` (`0.95` Gemini/OR) | Nucleus sampling: keeps the smallest token set whose cumulative probability reaches *P*. | **Balanced:** `0.90–0.95`<br>**Strict:** `0.80` |
| **Max Tok** | `64` – `8192` | `512` (local) / `2048` (remote) | Maximum output tokens per turn (includes hidden thinking tokens on Gemini 3.x/4.x and reasoning models!). | **Local 1.5B–3B:** `512–1024`<br>**Remote Chat:** `2048–4096` |

### Voice & TTS (Pocket TTS 18M)
| Control | Range | Default | What It Does | Recommended Settings |
| :--- | :--- | :--- | :--- | :--- |
| **Enable Local TTS** | Toggle | `false` | Loads the 18M CPU neural TTS engine when enabled (kept `false` by default so startup stays instant). | `true` if you use voice playback regularly. |
| **Auto-speak** | Toggle | `false` | Speaks every Gremlin chat reply automatically. | `false` (use per-message **Speak** button) or `true` for hands-free listening. |
| **Speed** | `0.50×` – `2.00×` | `1.00×` *(skin)* | Pitch-preserving time-domain **WSOLA** speed stretch (~24 ms Hann overlap-add) in Rust—changes pacing without chipmunk pitch shift or STFT echo. | **Natural:** `1.00×`<br>**Brisk:** `1.15×–1.30×` |
| **Temp** | `0.00` – `1.50` | `0.30` *(stock)* | Expressiveness / prosody variance in Pocket TTS. Lower = steadier pacing; higher = livelier inflection. | **Stock (`18m_refl`):** `0.30`<br>**Expressive:** `0.45–0.65` |
| **Steps** | `1` – `20` | `1` *(locked)* | Flow-matching decode steps (`sampler_decode_steps`). Disabled and locked to `1` on drifting/pointwise models (`english_18m_refl_2026-10`); active only on LSD/flow-matching models (`english`). | **Drifting/Pointwise:** `1` *(fixed)*<br>**LSD (`english`):** `3–8` |
| **Noise** | `Off` – `5.0` | `Off` *(unclamped)* | Truncates initial Gaussian noise to `[-clamp, clamp]`; `Off` (`0.0`) disables clamping. | **Stock:** `Off`<br>**Tame artifacts:** `1.5–2.5` |
| **EOS** | `-10.0` – `0.0` | `-1.00` *(stock)* | End-of-sequence log-odds threshold. More negative = waits longer before stopping; closer to `0` = cuts off sooner. | **Stock (`18m_refl`):** `-1.00`<br>**Longer tail:** `-2.00` to `-3.00` |

### Theme & Colors / Action Speeds (FPS)
- **HSV Hue Cycle (`hue_cycle`, default `false`):** Smoothly rotates `--gremlin-accent` across all panels over `Cycle` (`10–600 s`, default `20 s`).
- **Custom Color Override (`custom_enabled`, default `false`):** Locks all panels to your chosen **Hue** (`0–359°`), **Sat** (`0–100%`), and **Val** (`20–100%`) instead of the skin's `theme.css`.
- **Action Speeds (FPS) (`1–24 fps`):** Controls playback FPS for the 8 skin sprite states: `idle`, `blink`, `sniff`, `thinking`, `fixed`, `smug`, `casting`, and `drag`. Default `4 fps` (`blink: 8 fps`).
