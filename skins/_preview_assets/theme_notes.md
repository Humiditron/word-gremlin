# --| Colors |--
> converter: [HSV2HEX](https://codeshack.io/hex-to-hsb-converter/?hex=000000)

## Bad_Seed_Value (`sourCherry.wgs`)
```css
--gremlin-bg:     #211616; /* hsv(0, 34%, 13%) */
--gremlin-fg:     #f7f2f2; /* hsv(0,  2%, 97%) */
--gremlin-accent: #e63232; /* hsv(0, 78%, 90%) */
--gremlin-border: #a32121; /* hsv(0, 80%, 64%) */
--gremlin-ok:     #ed2121; /* hsv(0, 86%, 93%) */
```

## Cyber_Girl (`cybernetic.wgs`)
```css
--gremlin-bg:     #161e21; /* hsv(199, 34%, 13%) */
--gremlin-fg:     #f2f6f7; /* hsv(199,  2%, 97%) */
--gremlin-accent: #32ade6; /* hsv(199, 78%, 90%) */
--gremlin-border: #217aa3; /* hsv(199, 80%, 64%) */
--gremlin-ok:     #22d3ee; /* hsv(199, 86%, 93%) */
```

## Lynx_Cat (`kitty.wgs`)
```css
--gremlin-bg:     #16211d; /* hsv(160, 34%, 13%) */
--gremlin-fg:     #f2f7f6; /* hsv(160,  2%, 97%) */
--gremlin-accent: #32e6aa; /* hsv(160, 78%, 90%) */
--gremlin-border: #21a378; /* hsv(160, 80%, 64%) */
--gremlin-ok:     #21eda9; /* hsv(160, 86%, 93%) */
```

## Gremlin_Default (`gremlin.wgs`)
```css
--gremlin-bg:     #1e1621; /* hsv(285, 34%, 13%) */
--gremlin-fg:     #c6c3c7; /* hsv(285,  2%, 97%) */
--gremlin-accent: #b932e6; /* hsv(285, 78%, 90%) */
--gremlin-border: #8321a3; /* hsv(285, 80%, 64%) */
--gremlin-ok:     #ba21ed; /* hsv(285, 86%, 93%) */
```

---

# --| Scales |--
> Native frame dimensions from `.wgs` `manifest.json` and default multipliers from `config.default.json` (`skin_scales`).

- **Bad_Seed_Value (`sourCherry.wgs`):** `574×1024 px`, `scale = 0.30` (`172×307 px`)
- **Cyber_Girl (`cybernetic.wgs`):** `574×1024 px`, `scale = 0.35` (`201×358 px`)
- **Lynx_Cat (`kitty.wgs`):** `512×600 px`, `scale = 0.32` (`164×192 px`)
- **Gremlin_Default (`gremlin.wgs`):** `736×1080 px`, `scale = 0.20` (`147×216 px`)

---

# --| Preview GIFs |--
> Generated from `skins/*.wgs` (`idle → blink → sniff → smug → thinking → casting → fixed → drag`) into `skins/_preview_assets/skins/` at nearest-neighbor `height = 256 px`.

| Preview | Dimensions | Frames | Frame Duration |
| :--- | :--- | :--- | :--- |
| `skins/_preview_assets/skins/sourCherry.gif` | `144×256` | `35` | `240 ms` (~4.17 fps) |
| `skins/_preview_assets/skins/cybernetic.gif` | `144×256` | `35` | `240 ms` (~4.17 fps) |
| `skins/_preview_assets/skins/kitty.gif` | `218×256` | `32` | `240 ms` (~4.17 fps) |
| `skins/_preview_assets/skins/gremlin.gif` | `174×256` | `37` | `300 ms` (~3.33 fps) |

---

# --| AI ID Codes |--
> **Lynx_Cat_ID** = `voice_hn3v9o3pqvl6`
> **Bad_Seed_Value_ID** = `voice_3rggund06a0u`
> **Gremlin_Default_ID** = `voice_gd3wrdu774bo`
> **?idk?** = `voice_v066wkr9b1ey`

---

# --| Voices |--
> Model: Kyutai Pocket TTS v4.0 (`english_18m_refl_2026-10`) exported via `scripts/skin_tools/scripts/create_voice.py` and packed into `.wgs` (`voice.safetensors`). Runtime generation defaults are stored in `manifest.json` (`persona.voice_params`).

| Skin | Source Clip | `temperature` | `sampler_decode_steps` | `noise_clamp` | `eos_threshold` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **kitty** | `work/skins/kitty/voice/001_B.wav` | `0.35` | `1` | `1.0` | `-1.0` |
| **cybernetic** | `work/skins/cybernetic/voice/001_B.wav` | `0.35` | `1` | `1.0` | `-1.0` |
| **sourCherry** | `work/skins/sourCherry/voice/001_B.wav` | `0.35` | `1` | `1.0` | `-1.0` |
| **gremlin** | `work/skins/gremlin/voice/001_B.wav` | `0.35` | `1` | `1.0` | `-1.0` |

### Commands

```powershell
# kitty (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/kitty/voice/001_B.wav --output work/skins/kitty/voice/kitty.safetensors --demo skins/_preview_assets/voices/kitty.wav

# cybernetic (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/cybernetic/voice/001_B.wav --output work/skins/cybernetic/voice/cybernetic.safetensors --demo skins/_preview_assets/voices/cybernetic.wav

# sourCherry (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/sourCherry/voice/001_B.wav --output work/skins/sourCherry/voice/sourCherry.safetensors --demo skins/_preview_assets/voices/sourCherry.wav

# gremlin (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/gremlin/voice/001_B.wav --output work/skins/gremlin/voice/gremlin.safetensors --demo skins/_preview_assets/voices/gremlin.wav
```
