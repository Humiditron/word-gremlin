# --| Colors |--
> converter: [HSV2HEX](https://codeshack.io/hex-to-hsb-converter/?hex=000000)

## Bad_Seed_Value
```css
--gremlin-bg:     #211616; /* hsv(0, 34%, 13%) */
--gremlin-fg:     #f7f2f2; /* hsv(0,  2%, 97%) */
--gremlin-accent: #e63232; /* hsv(0, 78%, 90%) */
--gremlin-border: #a32121; /* hsv(0, 80%, 64%) */
--gremlin-ok:     #ed2121; /* hsv(0, 86%, 93%) */
```

## Cyber_Girl
```css
--gremlin-bg:     #161e21; /* hsv(199, 34%, 13%) */
--gremlin-fg:     #f2f6f7; /* hsv(199,  2%, 97%) */
--gremlin-accent: #32ade6; /* hsv(199, 78%, 90%) */
--gremlin-border: #217aa3; /* hsv(199, 80%, 64%) */
--gremlin-ok:     #22d3ee; /* hsv(199, 86%, 93%) */
```

## Lynx_Cat
```css
--gremlin-bg:     #16211d; /* hsv(160, 34%, 13%) */
--gremlin-fg:     #f2f7f6; /* hsv(160,  2%, 97%) */
--gremlin-accent: #32e6aa; /* hsv(160, 78%, 90%) */
--gremlin-border: #21a378; /* hsv(160, 80%, 64%) */
--gremlin-ok:     #21eda9; /* hsv(160, 86%, 93%) */
```

## Gremlin_Default
```css
--gremlin-bg:     #1e1621; /* hsv(285, 34%, 13%) */
--gremlin-fg:     #c6c3c7; /* hsv(285,  2%, 97%) */
--gremlin-accent: #b932e6; /* hsv(285, 78%, 90%) */
--gremlin-border: #8321a3; /* hsv(285, 80%, 64%) */
--gremlin-ok:     #ba21ed; /* hsv(285, 86%, 93%) */
```

---

# --| Scales |--

- **Bad_Seed_Value:** `1024 px`, `scale = 00.19`, `195px`
- **Cyber_Girl:** `1024 px`, `scale = 00.19`, `195px`
- **Lynx_Cat:** `600 px`, `scale = 00.32`, `192px`
- **Gremlin_Default:** `128 px`, `scale = 01.50`, `192px`

---

# --| AI ID Codes |--
> **Lynx_Cat_ID** = `voice_hn3v9o3pqvl6`
> **Bad_Seed_Value_ID** = `voice_3rggund06a0u`
> **Gremlin_Default_ID** = `voice_gd3wrdu774bo`
> **?idk?** = `voice_v066wkr9b1ey`

---

# --| Voices |--
> Model: Kyutai Pocket TTS v4.0 (`english_18m_refl_2026-10`) via `scripts/skin_tools/scripts/create_voice.py`

| Skin | Status | Source Clip | `--rate` | `--temp` | `--steps` | `--eos-threshold` | `--frames-after-eos` | `--noise-clamp` |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **kitty** | (`001_B.wav`) | `work/skins/kitty/voice/001_B.wav` | default | `0.35` | `4` | default (`-1.0`) | default | default |
| **cybernetic** | (`001_B.wav`) | `work/skins/cybernetic/voice/001_B.wav` | default | `0.35` | `4` | default (`-1.0`) | default | default |
| **sourCherry** | (`001_B.wav`) | `work/skins/sourCherry/voice/001_B.wav` | default | `0.35` | `4` | default (`-1.0`) | default | default |
| **gremlin** | (`001_B.wav`) | `work/skins/gremlin/voice/001_B.wav` | default | `0.35` | `4` | default (`-1.0`) | default | default |

### Commands

```powershell
# kitty (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/kitty/voice/001_B.wav --skin kitty --temp 0.35 --steps 4 --demo skins/_preview_assets/voices/kitty.wav

# cybernetic (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/cybernetic/voice/001_B.wav --skin cybernetic --temp 0.35 --steps 4 --demo skins/_preview_assets/voices/cybernetic.wav

# sourCherry (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/sourCherry/voice/001_B.wav --skin sourCherry --temp 0.35 --steps 4 --demo skins/_preview_assets/voices/sourCherry.wav

# gremlin (001_B.wav)
python scripts/skin_tools/scripts/create_voice.py --input work/skins/gremlin/voice/001_B.wav --skin gremlin --temp 0.35 --steps 4 --demo skins/_preview_assets/voices/gremlin.wav
```
