# Third-Party Notices & Asset Attribution

Word Gremlin source code is licensed under the [MIT License](LICENSE) (`Copyright (c) 2026 Humiditron`).
Bundled datasets, neural model weights, artwork, and third-party libraries remain under their respective licenses as detailed below.

---

## 1. Dictionary & Lexicon Data (`assets/dict.db`, `assets/lexicon.fst`, portable `dict.db.zst`)

* **Source:** [Kaikki.org English Wiktionary JSONL](https://kaikki.org/dictionary/English/) (`kaikki.org-dictionary-English-words.jsonl`), extracted from [English Wiktionary](https://en.wiktionary.org/) using [`tatuylonen/wiktextract`](https://github.com/tatuylonen/wiktextract).
* **License:** **Creative Commons Attribution-ShareAlike 4.0 International (CC BY-SA 4.0)** (<https://creativecommons.org/licenses/by-sa/4.0/>) and GNU Free Documentation License (GFDL).
* **Attribution & Modifications:**
  * Compiled from English Wiktionary entries contributed by Wiktionary authors and structured by Kaikki.org / `wiktextract`.
  * Processed by [`scripts/app_scripts/build_dict_db.py`](scripts/app_scripts/build_dict_db.py) to filter noise, normalize parts of speech, IPA, hyphenation, and glosses, and compile into SQLite (`dict.db` / `dict.db.zst`) and an `fst` Levenshtein automaton (`lexicon.fst`).
  * Separate from the MIT-licensed Word Gremlin source code, the compiled dictionary and lexicon data files are distributed under **CC BY-SA 4.0**.

---

## 2. Bundled Neural TTS Model & Voices (`assets/pocket_tts/`)

* **Project:** Kyutai Pocket TTS (`english_18m_refl_2026-10`, `q8_0`)
* **Upstream Repositories:**
  * <https://huggingface.co/kyutai/pocket-tts>
  * <https://github.com/kyutai-labs/pocket-tts>
* **License:** **Creative Commons Attribution 4.0 International (CC BY 4.0)** (<https://creativecommons.org/licenses/by/4.0/>).
* **Prohibited Use Notice:** Use of the bundled Pocket TTS model weights and voice embeddings is subject to Kyutai's Prohibited Use Notice in [`assets/pocket_tts/LICENSE-POCKET-TTS.md`](assets/pocket_tts/LICENSE-POCKET-TTS.md) (staged into `.word-gremlin/pocket_tts/` in portable releases).

---

## 3. Pixel-Art Skins (`assets/skins/*.wgs`) & Application Icons

* **Skins:** `gremlin.wgs`, `kitty.wgs`, `sourCherry.wgs`, and `cybernetic.wgs` (plus application icons in `crates/gremlin-app/icons/`) were authored and curated by **Humiditron**.
* **Generation & Authoring Pipeline (`scripts/skin_tools/`):**
  * **Google Gemini & Google DeepMind Developers** (`gemini-nano-banana-2.1` for cel-shaded master sprites, `gemini-omni-1.2-flash` for `720p` animation clips, and the engineers behind Antigravity and the Gemini developer tools used to build Word Gremlin).
  * **Agnes AI** (`Agnes 2.5 Flash` for `1K` black-and-white difference-matte passes).
  * **GIMP 3** (manual alpha cleanup, alignment, and layer export via `scripts/skin_tools/gimp_plugins/`), **`ffmpeg`**, **Pillow**, and **NumPy** (post-processing, CIELAB normalization, ordered Bayer dithering, and `.wgs` packing).

---

## 4. Vendored & Ported Upstream Source Code

* **Kyutai Pocket TTS Inference (`crates/gremlin-app/src/pocket_tts/`):**
  * Vendored inference modules from Kyutai Labs [`pocket-tts`](https://github.com/kyutai-labs/pocket-tts) v4.0.1 (**MIT License**), paired with [`gradium-ai/xn-ptts`](https://github.com/gradium-ai/xn-ptts) (`ptts`, **MIT OR Apache-2.0**) and [`LaurentMazare/xn`](https://github.com/LaurentMazare/xn) (`xn`, **MIT/Apache-2.0**).
* **Pandora Radio Client & Cipher (`crates/gremlin-radio-mcp/src/{pandora.rs,blowfish.rs}`):**
  * Pure-Rust port of the `libpiano` Pandora JSON API and Blowfish-ECB `crypt.c` implementation from [`pianobar`](https://codeberg.org/purplesym/pianobar) (**MIT License**).

---

## 5. Key Open-Source Dependencies

Dependency manifests (`Cargo.lock` and `package-lock.json`) were vetted for license compatibility: all bundled Rust and npm dependencies use permissive licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `BSL-1.0`, `CC0-1.0`, `Unlicense`, `Zlib`, `Unicode-3.0`, `CDLA-Permissive-2.0`) or file-level weak copyleft (`MPL-2.0`), with **zero** GPL, AGPL, LGPL-only, or unlicensed packages.

### Core Rust Crates
* **`tauri`** (`MIT OR Apache-2.0`) — Desktop application framework (<https://github.com/tauri-apps/tauri>).
* **`harper-core`** (`Apache-2.0`) — Offline English grammar and spelling engine (<https://github.com/automattic/harper>).
* **`rusqlite` / SQLite** (`MIT` / Public Domain) — Embedded SQLite engine (<https://github.com/rusqlite/rusqlite>).
* **`fst`** (`Unlicense/MIT`) — Finite-state transducer Levenshtein index (<https://github.com/BurntSushi/fst>).
* **`arboard`** (`MIT OR Apache-2.0`) — Cross-platform clipboard access (<https://github.com/1Password/arboard>).
* **`notify`** (`CC0-1.0`) — Filesystem watcher (<https://github.com/notify-rs/notify>).
* **`mimalloc`** (`MIT`) — Memory allocator (<https://github.com/purpleprotocol/mimalloc_rust>).
* **`zstd`** (`BSD-3-Clause`) — Zstandard compression (<https://github.com/gyscos/zstd-rs>).
* **`sentencepiece`** (`MIT OR Apache-2.0`) & **`tokenizers`** (`Apache-2.0`) — Text tokenization.
* **`reqwest` / `tokio` / `serde`** (`MIT OR Apache-2.0`) — HTTP, async runtime, and serialization.

### Unmodified `MPL-2.0` Rust Dependencies
* **`symphonia`** (`0.5.5` suite, `MPL-2.0`) — Pure-Rust audio decoding (<https://github.com/pdeljanov/Symphonia>).
* **`cssparser` / `cssparser-macros`** (`MPL-2.0`, <https://github.com/servo/rust-cssparser>) and **`selectors`** (`MPL-2.0`, <https://github.com/servo/stylo>).
* **`colored`** (`MPL-2.0`, <https://github.com/mackwic/colored>), **`dtoa-short`** (`MPL-2.0`, <https://github.com/upsuper/dtoa-short>), and **`option-ext`** (`MPL-2.0`, <https://github.com/soc/option-ext>).

### Frontend (`npm`) Dependencies
* **`@tauri-apps/api`**, **`@tauri-apps/cli`** (`MIT OR Apache-2.0`)
* **`markdown-it-ts`** (`MIT`, <https://github.com/Simon-He95/markdown-it-ts>) — Chat Markdown parser/renderer (with `mdurl`, `linkify-it`, `punycode.js` (`MIT`) and `entities` (`BSD-2-Clause`)).
* **`typescript`** (`Apache-2.0`)
* **`vite`** (`MIT`)
* **`source-map-js`** (`BSD-3-Clause`)
* **`picocolors`** (`ISC`)

---

## 6. Optional User-Configured Runtime Tools & Online APIs (Not Bundled)

* **`llama.cpp` (`llama-server`):** <https://github.com/ggml-org/llama.cpp> (**MIT License**) — Optionally downloaded by the user via **Settings → LLM & Models**.
* **Free Dictionary API v2 & English Wikipedia (MediaWiki Action API):** Optional online lookups gated behind `mcp.allow_web` / `--allow-web`. Wikipedia content is licensed under **CC BY-SA 4.0**.
* **MET Norway Weather API (`api.met.no`):** Optional global weather & forecast lookups gated behind `mcp.allow_web` / `--allow-web`, provided by the Norwegian Meteorological Institute (<https://api.met.no/>) under **Creative Commons Attribution 4.0 International (CC BY 4.0)** (commercial use permitted).
* **OpenStreetMap Nominatim:** Optional user-initiated ZIP code and city geocoding (<https://nominatim.openstreetmap.org/>; OpenStreetMap data © OpenStreetMap contributors under **ODbL**).
