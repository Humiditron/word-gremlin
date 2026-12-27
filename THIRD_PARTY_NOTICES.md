# Third-Party Notices & Asset Attribution

Word Gremlin source code is licensed under the [MIT License](LICENSE) (`Copyright (c) 2026 Humiditron`).
Bundled datasets, neural model weights, artwork, and third-party libraries remain under their respective licenses as detailed below.

---

## 1. Dictionary, Lexicon & Homophone Data (`assets/dict.db`, `assets/lexicon.fst`, `assets/phonetic.fst`, `assets/confusables.fst`, portable `dict.db.zst`)

### English Dictionary & Lexicon (`dict.db`, `dict.db.zst`, `lexicon.fst`, `phonetic.fst`)

* **Source:** [Kaikki.org English Wiktionary JSONL](https://kaikki.org/dictionary/English/) (`kaikki.org-dictionary-English-words.jsonl`), extracted from [English Wiktionary](https://en.wiktionary.org/) using [`tatuylonen/wiktextract`](https://github.com/tatuylonen/wiktextract).
* **License:** **Creative Commons Attribution-ShareAlike 4.0 International (CC BY-SA 4.0)** (<https://creativecommons.org/licenses/by-sa/4.0/>) and GNU Free Documentation License (GFDL).
* **Attribution & Modifications:**
  * Compiled from English Wiktionary entries contributed by Wiktionary authors and structured by Kaikki.org / `wiktextract`.
  * Processed by [`scripts/app_scripts/build_dict_db.py`](scripts/app_scripts/build_dict_db.py) and `build_lexicon_fst` to filter noise, normalize parts of speech, IPA, hyphenation, and `short_gloss` definitions, and compile into SQLite (`dict.db` / `dict.db.zst`) plus `fst` Levenshtein and Double-Metaphone automatons (`lexicon.fst`, `phonetic.fst`).
  * Separate from the MIT-licensed Word Gremlin source code, the compiled dictionary and lexicon data files are distributed under **CC BY-SA 4.0**.

### Homophone & Confusable Index (`confusables.fst`)

* **Source:** [CMUdict (The Carnegie Mellon Pronouncing Dictionary)](https://github.com/cmusphinx/cmudict), maintained by the Speech Group in the School of Computer Science at Carnegie Mellon University.
* **License:** **BSD-2-Clause License** (`Copyright (C) 1993-2015 Carnegie Mellon University. All rights reserved.`).
* **Attribution & Modifications:**
  * Stress markers are stripped from ARPAbet pronunciations, variant entries are collapsed, and shared-pronunciation English words are grouped and compiled into `confusables.fst` via `build_lexicon_fst` for Stage 1.5 contextual homophone ranking.
  * Required BSD-2-Clause notice and disclaimer:

> Copyright (C) 1993-2015 Carnegie Mellon University. All rights reserved.
>
> Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:
> 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following disclaimer.
> 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following disclaimer in the documentation and/or other materials provided with the distribution.
>
> THIS SOFTWARE IS PROVIDED BY CARNEGIE MELLON UNIVERSITY ``AS IS'' AND ANY EXPRESSED OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL CARNEGIE MELLON UNIVERSITY NOR ITS EMPLOYEES BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

---

## 2. Offline Neural TTS Models & Voices (`assets/pocket_tts/` & On-Demand `assets-v1` GGUF)

* **Project:** Kyutai Pocket TTS (`english_18m_refl_2026-10` LT and `100m-v2` HQ, `q8_0` / `q4_0` GGUF)
* **Upstream Repositories:**
  * <https://huggingface.co/kyutai/pocket-tts>
  * <https://github.com/kyutai-labs/pocket-tts>
* **License:** **Creative Commons Attribution 4.0 International (CC BY 4.0)** (<https://creativecommons.org/licenses/by/4.0/>).
* **Prohibited Use Notice:** Use of the Pocket TTS model weights and voice embeddings is subject to Kyutai's Prohibited Use Notice in `LICENSE-POCKET-TTS.md` (staged into `.word-gremlin/pocket_tts/` in portable releases).

---

## 3. Pixel-Art Skins (`assets/skins/*.wgs`), UI Icons & Application Icons

* **Skins:** `gremlin.wgs`, `kitty.wgs`, `sourCherry.wgs`, and `cybernetic.wgs` (plus application icons in `crates/gremlin-app/icons/` and the custom shuffling-boxes loading spinner in `ui/icons.ts`) were authored and curated by **Humiditron**.
* **UI Icons (`ui/icons.ts`):**
  * **[Font Awesome Free 7.x](https://fontawesome.com)** ([`FortAwesome/Font-Awesome`](https://github.com/FortAwesome/Font-Awesome)) — Solid and Regular inline SVG icons across the Workbench, Chat, Radio, Proofread Studio, Bench, Weather, and Settings.
  * **License:** Icons licensed under **Creative Commons Attribution 4.0 International (CC BY 4.0)** (<https://fontawesome.com/license/free>); code licensed under **MIT**.
* **Generation & Authoring Pipeline (`scripts/skin_tools/`):**
  * **Google Gemini & Google DeepMind Developers** (`gemini-nano-banana-2.1` for cel-shaded master sprites, `gemini-omni-1.2-flash` for `720p` animation clips, and the engineers behind Antigravity and the Gemini developer tools used to build Word Gremlin).
  * **Agnes AI** (`Agnes 2.5 Flash` for `1K` black-and-white difference-matte passes).
  * **[`ffmpeg`](https://ffmpeg.org/)**, **[Pillow](https://github.com/python-pillow/Pillow)**, **[NumPy](https://github.com/numpy/numpy)**, **[OpenCV](https://github.com/opencv/opencv)**, **[scikit-image](https://github.com/scikit-image/scikit-image)**, **[Pydantic](https://github.com/pydantic/pydantic)**, and **[Ruff](https://github.com/astral-sh/ruff)**.

---

## 4. Vendored & Ported Upstream Source Code

* **Kyutai Pocket TTS Inference (`crates/gremlin-app/src/pocket_tts/`):**
  * Vendored inference modules from Kyutai Labs [`pocket-tts`](https://github.com/kyutai-labs/pocket-tts) v4.0.1 (**MIT License**), paired with [`gradium-ai/xn-ptts`](https://github.com/gradium-ai/xn-ptts) (`ptts`, **MIT OR Apache-2.0**) and [`LaurentMazare/xn`](https://github.com/LaurentMazare/xn) (`xn`, **MIT OR Apache-2.0**).
* **Pandora Radio Client & Cipher (`crates/gremlin-radio-mcp/src/{pandora.rs,blowfish.rs}`):**
  * Pure-Rust port of the `libpiano` Pandora JSON API and Blowfish-ECB `crypt.c` implementation from [`pianobar`](https://codeberg.org/purplesym/pianobar) (**MIT License**).

---

## 5. Key Open-Source Dependencies

Dependency manifests (`Cargo.lock` and `package-lock.json`) were vetted for license compatibility: all bundled Rust and npm dependencies use permissive licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `BSL-1.0`, `CC0-1.0`, `Unlicense`, `Zlib`, `Unicode-3.0`, `CDLA-Permissive-2.0`) or file-level weak copyleft (`MPL-2.0`), with **zero** GPL, AGPL, LGPL-only, or unlicensed packages.

### Core Rust Crates
* **`tauri` & `tauri-plugin-global-shortcut`** (`MIT OR Apache-2.0`) — Desktop application framework and global hotkeys (<https://github.com/tauri-apps/tauri>).
* **`harper-core`** (`Apache-2.0`) — Offline English grammar and spelling engine (<https://github.com/automattic/harper>).
* **`ort`** (`MIT OR Apache-2.0`) — Rust bindings for ONNX Runtime (`load-dynamic`) (<https://github.com/pykeio/ort>).
* **`rusqlite` / SQLite** (`MIT` / Public Domain) — Embedded SQLite engine (<https://github.com/rusqlite/rusqlite>).
* **`fst`** (`Unlicense/MIT`) — Finite-state transducer Levenshtein and phonetic indexes (<https://github.com/BurntSushi/fst>).
* **`memmap2`** (`MIT OR Apache-2.0`) — Memory-mapped `.wgs` and `.fst` file I/O (<https://github.com/RazrFalcon/memmap2-rs>).
* **`arboard`** (`MIT OR Apache-2.0`) — Cross-platform clipboard access (<https://github.com/1Password/arboard>).
* **`notify`** (`CC0-1.0`) — Filesystem watcher for radio state and badges (<https://github.com/notify-rs/notify>).
* **`mimalloc`** (`MIT`) — High-performance allocator (<https://github.com/purpleprotocol/mimalloc_rust>, upstream <https://github.com/microsoft/mimalloc>).
* **`zstd`** (`BSD-3-Clause / MIT`) & **`zip`** (`MIT`) — Zstandard and ZIP compression (<https://github.com/gyscos/zstd-rs>, <https://github.com/zip-rs/zip>).
* **`sentencepiece`** (`MIT OR Apache-2.0`, upstream [Google SentencePiece](https://github.com/google/sentencepiece) `Apache-2.0`), **`tokenizers`** (`Apache-2.0`, <https://github.com/huggingface/tokenizers>), **`hf-hub`** (`Apache-2.0`, <https://github.com/huggingface/hf-hub>), & **`safetensors`** (`Apache-2.0`, <https://github.com/huggingface/safetensors>) — Tokenization, model hub, and tensor loading.
* **`tokio`** & **`tracing` / `tracing-subscriber` / `tracing-appender`** (`MIT`) — Async runtime and structured logging (<https://github.com/tokio-rs/tokio>, <https://github.com/tokio-rs/tracing>).
* **`reqwest`** & **`rustls`** (`MIT OR Apache-2.0`) — HTTPS client and TLS (<https://github.com/seanmonstar/reqwest>, <https://github.com/rustls/rustls>).
* **`serde` / `serde_json`** (`MIT OR Apache-2.0`) — Serialization (<https://github.com/serde-rs/serde>).
* **`rayon`** (`MIT OR Apache-2.0`) — Data parallelism (<https://github.com/rayon-rs/rayon>).
* **`thiserror`** & **`anyhow`** (`MIT OR Apache-2.0`) — Ergonomic error handling (<https://github.com/dtolnay/thiserror>, <https://github.com/dtolnay/anyhow>).
* **`sha2`**, **`base64`**, **`rand`**, **`half`** (`MIT OR Apache-2.0`) — Cryptography, encoding, RNG, and FP16 math.

### Unmodified `MPL-2.0` Rust Dependencies
* **`symphonia`** (`0.5.5` suite, `MPL-2.0`) — Pure-Rust audio decoding (<https://github.com/pdeljanov/Symphonia>).
* **`cssparser` / `cssparser-macros`** (`MPL-2.0`, <https://github.com/servo/rust-cssparser>) and **`selectors`** (`MPL-2.0`, <https://github.com/servo/stylo>).
* **`colored`** (`MPL-2.0`, <https://github.com/mackwic/colored>), **`dtoa-short`** (`MPL-2.0`, <https://github.com/upsuper/dtoa-short>), and **`option-ext`** (`MPL-2.0`, <https://github.com/soc/option-ext>).

### Frontend (`npm`) Dependencies
* **`@tauri-apps/api`**, **`@tauri-apps/cli`** (`MIT OR Apache-2.0`) — Tauri frontend bindings & CLI (<https://github.com/tauri-apps/tauri>).
* **`markdown-it-ts`** (`MIT`, <https://github.com/Simon-He95/markdown-it-ts>) — Chat Markdown parser/renderer (with `mdurl`, `linkify-it`, `punycode.js` (`MIT`) and `entities` (`BSD-2-Clause`)).
* **`vite`** (`MIT`, <https://github.com/vitejs/vite>) — Vite 8 / Rolldown bundler.
* **`typescript`** (`Apache-2.0`, <https://github.com/microsoft/TypeScript>) — Static typing.
* **`@biomejs/biome`** (`MIT OR Apache-2.0`, <https://github.com/biomejs/biome>), **`oxlint` / `oxfmt`** (`MIT`, <https://github.com/oxc-project/oxc>), **`eslint` / `typescript-eslint`** (`MIT`, <https://github.com/eslint/eslint>) — Dev linting & formatting.

---

## 6. Optional User-Configured Runtime Tools & Online APIs (Not Bundled)

* **`llama.cpp` (`llama-server`):** <https://github.com/ggml-org/llama.cpp> (**MIT License**) — Optionally downloaded by the user via **Settings → LLM & Models**.
* **Microsoft ONNX Runtime (`onnxruntime.dll`):** <https://github.com/microsoft/onnxruntime> (**MIT License**) — Optionally downloaded on demand when Stage 3 Smart Ranking (`proofread.smart_ranking.enabled`) is turned on.
* **JHU CLSP Ettin-68M (`jhu-clsp/ettin-encoder-68m`, Selective-INT8 ONNX):** <https://huggingface.co/jhu-clsp/ettin-encoder-68m> (**MIT License**) — Optional single-pass `GECToR` grammar and spelling edit-tagger (`ettin-gec-int8`, fine-tuned on commercially permissive Track A corpora: Google Research `C4_200M` **CC-BY-4.0 / ODC-BY** and Hugging Face `FineWeb-EDU` **ODC-BY**) downloaded on demand and executed inside the isolated `wg-gec-worker` sidecar.
* **Free Dictionary API v2 & English Wikipedia (MediaWiki Action API):** Optional online lookups gated behind `mcp.allow_web` / `--allow-web`. Wikipedia content is licensed under **CC BY-SA 4.0**.
* **MET Norway Weather API (`api.met.no`):** Optional global weather & forecast lookups gated behind `mcp.allow_web` / `--allow-web`, provided by the Norwegian Meteorological Institute (<https://api.met.no/>) under **Creative Commons Attribution 4.0 International (CC BY 4.0)** (commercial use permitted).
* **OpenStreetMap Nominatim:** Optional user-initiated ZIP code and city geocoding (<https://nominatim.openstreetmap.org/>; OpenStreetMap data © OpenStreetMap contributors under **ODbL**).
