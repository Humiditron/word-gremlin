# Word Gremlin v0.1.3 Release Notes

**Word Gremlin v0.1.3** introduces full-feature pure-Rust expressive prosody TTS (ported from `emotion-mlp-lab`), a universal 10-slot studio Audio FX mastering pipeline across every TTS voice, a 32-slot skin-only character FX table (`SPEC-DSP-PROTO-VOX-001` with `Proto-VOX #3` on `cybernetic.wgs`), expressive voice packs inside `.wgs` v1 skins (`sourCherry.wgs` and `cybernetic.wgs`), per-sentence pipelined audio streaming, clean tag-free chat rendering, trailing-space preservation on paste, and updated Tauri/Rust/Pocket TTS dependencies.

## New

- **Expressive Prosody TTS (`SpeakerSubspace` + `Head B` Dual-Hybrid & 4 Steering Modes):** Supports `bures`, `coral`, `tangent-zca`, and `adain` steering (operating in the 32-D `SpeakerSubspace` when present), `Head B` Flow LM middle-layer residual hooks (`generate_step_with_hook` with smooth radial `tanh` norm saturation), deterministic `Pcg32`/`Legacy` RNG with 32-D spherical L2 norm ceiling (`7.2`), per-emotion `emotion_tuning` (`temp`, `intensity_scale`, `hybrid_alpha_scale`, `pause_ms`), primed KV-cache `PromptCache`, and `PaceTracker`.
- **Normal / Emotional Voice Mode Toggle (`Settings → Voice & TTS`):** Enabled for skins bundling an expressive voice pack (`sourCherry.wgs`, `cybernetic.wgs`); disabled with an info hint on non-expressive skins (`gremlin.wgs`, `kitty.wgs`). Toggling Emotional mode off stays on the skin's already-loaded model in neutral `SeedOnly` mode instead of reloading legacy `18m-refl`.
- **32-Slot Skin-Only Built-In Character FX Table (`SPEC-DSP-PROTO-VOX-001`):** Skins can declare a `voice_params.skin_fx_slot` (`1..=32`) for deterministic character DSP chained directly in `f64` into mastering Slots `S8–S9`. Slot `1` implements `Proto-VOX #3` (wired on `cybernetic.wgs`) with low/mid-band-only (`<= 2200 Hz`) glitching and post-glitch Butterworth LPF to eliminate high-pitched aliasing.
- **Model-Follows-Skin Runtime:** Expressive skins automatically load the exact `Q80F32` model & tokenizer pinned in `voice/voice_manifest.json` (`100m-v2` for `sourCherry.wgs` and `cybernetic.wgs`) and unload the inactive backend to keep RAM lean.
- **Universal Studio Audio FX Presets (`SPEC-DSP-ORCH-001`):** A pure-Rust `f64` 10-slot mastering chain (with cached sinc FIR, LR4 allpass phase compensation, and true-peak limiting) runs across **all** TTS models and voices, selectable in Settings → Voice & TTS:
  - `Post-Gen TTS (Studio Default)` (`-16 LUFS`, `-1.5 dBTP`)
  - `Raw Clone (-18 LUFS Transparent)` (`-18 LUFS`, `-1.5 dBTP`)
  - `Dry / Linear (0% THD)` (`-19 LUFS`, `-3.0 dBTP`)
  - `Spoken Word / Podcast` (`-16 LUFS`, `-3.0 dBTP`, `AsymTanh`, 2% IR)
  - `Broadcast VO (EBU R128)` (`-23 LUFS`, `-2.0 dBTP`)
  - `Studio Presence` (`-14 LUFS`, `-1.0 dBTP`)
  - `Off (Raw PCM Bypass)`
- **Optional Expressive `.wgs` v1 Voice Packs:** Added `FLAG_HAS_EXPRESSIVE_VOICE` (`0x0000_0008`), SHA-256 integrity checks (`voice/{voice_manifest.json,anchor.safetensors,head_b.safetensors}`), clean staging without legacy `voice.safetensors`, and `--voice-pack` / `.wgs` repack support in `pack_wgs.py`.
- **Automatic `.sha256` Release Sidecars:** `package_release.py --zip` now automatically writes a matching `<archive>.zip.sha256` checksum file.
- **In-App Runtime Benchmarks Popup (Hidden in Version Pill → Credits → `Benchmarks`):** Keeps the Settings footer clean while letting you run **TTS Suite**, **Q8 vs Q4** side-by-side comparison, **LLM Bench** (real `llama.cpp` `timings`/`usage` prompt & generation `tok/s` + prosody tag check), or **E2E (LLM → TTS)** with detected CPU/cores/SIMD hardware metadata, monochrome SVG icons, structured metric tables, and one-click **Copy Markdown**.
- **Selectable Expressive TTS Quantization (`Q8_0` / `Q4_0`), Opt-In Q8 Mimi Decoder & Randomize Seed Toggle:** Added a **Quant** dropdown, **Q8 Mimi Decoder (Opt-In)** toggle, and **Randomize Seed (Per Reply)** checkbox (`Off`: fixed manifest seed `42` / `0x2A`; `On`: random seed per reply; Benchmarks stay deterministic) in `Settings → Voice & TTS`.
- **WebView2 Frontend Runtime Polish:** Replaced the 60–144 Hz `requestAnimationFrame` idle sprite loop with an exact-interval `setTimeout` scheduler (paused when hidden), moved drag positioning to GPU-composited `translate3d`, pre-decoded sprites with `createImageBitmap` (disposed on skin switch), coalesced `update_hit_region` IPC once per frame with dirty-rect skipping, and paused `hue_cycle` CSS updates when all panels are hidden.
- **Hot-Path Performance Pass (`SPEC-RUST-OPT-001`):** Optimized polyphase FIR resamplers (per-phase taps + `as_chunks::<4>` FMA), dynamics threshold fast-paths, in-place DSP buffers, `O(N)` BS.1770-4 loudness, fused 2-pass `apply_hidden_hook`, single-eigensolve `spd_matrix_sqrt_and_inv_sqrt`, 4-lane WSOLA, pre-sized WAV encoding, zero-alloc stack DP `damerau_levenshtein`, cached SQLite statements, `[profile.profiling]`, and portable `x86-64-v3` build flags.
- **MET Norway Weather MCP Tools, Cycling Marquee Pill & ZIP/City Settings:** Added `geocode_place` (OpenStreetMap Nominatim), `get_current_weather`, and `get_forecast` (`1–24 h` hourly or `3–7 d` daily) inside `gremlin-mcp-tools` under `mcp.allow_web` / `requires_web`, backed by MET Norway (`api.met.no`, `CC BY 4.0`, commercial use permitted), an offline-first disk cache, 4-decimal coordinate truncation, streaming `512 KiB` response cap, HTTP 404/non-2xx logging, atomic `.word-gremlin/badges/weather.json` updates, monochrome inline SVG weather & radio icons, automatic startup + 15-minute background refresh, a cycling weather pill in the chat-header marquee with a hover-to-expand 3-day outlook popup bubble, and a **Settings → Weather (MET Norway)** panel for setting your default location by ZIP/postal code, city search, or manual coordinates (`°F` / `°C`).
- **Dual-Tier `18m-refl` Lite Voices (`HQ` / `LT` Auto-Population):** `cybernetic.wgs` and `sourCherry.wgs` now bundle a SHA-256-verified `fallback_18m` (`voice/voice_18m_refl.safetensors`) clone alongside the `100m-v2` expressive pack. Settings → Voice & TTS auto-populates `name (HQ)` and `name (LT)` options, formats them cleanly in the chat marquee, and disables LLM prosody tags automatically when `(LT)` is selected.

## Improved

- **Low-Latency Pipelined TTS Streaming & Slow-Render Guard:** Synthesizes Flow LM and 16-frame batched Mimi decoding across 2 threads, pre-warms `neutral_mid` KV state on skin load, buckets multi-emotion `PromptCache` keys to 25% steps, and streams each sentence (`clause`) through a dedicated DSP/Proto-VOX/WSOLA/IPC worker thread so sentence 1 plays while sentence 2 renders. If synthesis runs slower than real-time (`RTF >= 0.95`), playback automatically buffers until all chunks complete for gapless output.
- **Clean Chat Display & Spoken Markdown Stripping:** Prosody formatting rules are dynamically injected into the LLM system prompt only when expressive mode is active; chat bubbles display clean tag-stripped text while passing raw tagged `tts_content` (with spoken markdown stripped before synthesis) to TTS and replay.
- **Repository Asset Layout (`assets/`):** Consolidated `.kaikki/`, `dict.db`, `lexicon.fst`, `pocket_tts/`, and Git-tracked `skins/` into a dedicated repo `assets/` directory (`assets/*` + `!assets/skins/` in `.gitignore`) with Rust dev-fallback resolvers while keeping portable releases unchanged (`skins/` + `.word-gremlin/`).
- **Dependencies, Pocket TTS Configs & Toolchain:** Updated `tauri` to `2.13.1`, `@tauri-apps/cli` to `^2.13.1`, workspace `rust-version` to `"1.92"`, `xn` to `0.2.16`, pinned `ptts` to `Humiditron/xn-ptts` (`7cdd9b7724e6777120b0a152d2262766e90fa355`), and synced upstream Kyutai Pocket TTS configs (`english_2026-10.yaml`, `english_2026-10_wer_rl.yaml`).

## Fixed

- **Trailing/Leading Whitespace on Paste:** `LexicalEngine::inspect` now preserves surrounding whitespace (and shifts issue offsets accordingly) so Accept Fix no longer drops trailing spaces copied during double-click selection.
- **Grayed-Out Gated & Unused TTS Controls:** Controls that do not apply to the active voice/model are now disabled and visually grayed out without overwriting saved preferences (`Emotional Prosody`, `Quant`, `Q8 Mimi Decoder`, and `Randomize Seed` on `18m-refl` / LT voices; `Noise` and `EOS` on `100m-v2` HQ expressive voices).
- **Voice-Owner-Locked Character FX:** Skin-specific character DSP (`Proto-VOX #3` slot `1` on `cybernetic`) now stays locked to the selected voice's owning skin even when used on a different mascot skin (and clears when a non-FX voice is picked).
- **5 MiB Log Size Cap:** `word-gremlin.log` and `mcp_tool_calls.log` now automatically rotate at `5 MiB` (`.log` → `.log.1`) so log directories cannot grow unbounded.
- **Expressive TTS Start/Stop, Stutter & Markdown Pause Fixes:** Replaced legacy 8-space text padding with `ptts::preprocess::Normalize` + `prepare_text_prompt`, kept commas/semicolons intact (sentence-ending splits only), gated EOS at `step >= 4`, cached verified expressive voice packs in `SkinManager`, and inserted natural pauses on Markdown format changes (headers, tables, bullets, blockquotes).
- **Lite `18m-refl` Dropouts & Ignored `temperature`:** Fixed `NoiseRng` and `merge_lite_tuning` treating `noise_clamp: 0.0` as zero noise (which ignored `temperature` and caused `18m-refl` to hit max length without EOS); `0.0` now means unclamped Gaussian.
- **TTS Checkbox UI Stall During Load:** Switched `TtsSupervisor::status()` to non-blocking `try_lock()` so enabling Local TTS and immediately toggling Auto-speak stays responsive instead of blocking on model load.

---

## Contributors
- **Humiditron**
- **Antigravity (Google DeepMind)**
