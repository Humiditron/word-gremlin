# **Word Gremlin Skin Archive Specification (.wgs v1)**

**Format Extension:** .wgs **MIME Type:** `application/vnd.word-gremlin-skin` **Endianness:** `Little-Endian (LE)` throughout **Alignment:** 64-byte boundaries for all payload blobs (required for zero-copy safetensors and SIMD/memory-mapped reads)

## **1. Design Goals & Constraints**

> 1. **Atomic Portability:** Bundle character frames, skin metadata (`manifest.json`), UI theme styles (`theme.css`), and optional Pocket TTS voice weights (`voice.safetensors`) into a single distributable file.  
> 2. **Zero-Copy Runtime:** Support memmap2 mapping in Rust so safetensors voice buffers and uncompressed PNG slices are served directly from memory without heap copies or temporary disk extraction.  
> 3. **Configurable Compression:** Support uncompressed raw slices (0) for instant zero-copy WebView2 PNG decoding and Zstd-compressed blobs (1) for solid/dictionary-compressed assets.  
> 4. **Strict Validation:** Reject malformed headers, out-of-bounds offsets, overlapping regions, or unaligned tensor blobs before exposing any slice to the renderer or audio worker.

## **2. Binary File Layout**

A .wgs file consists of three contiguous regions:

```
+-------------------------------------------------------------------+
| 1. FILE HEADER (32 bytes, fixed at offset 0x00)                   |
+-------------------------------------------------------------------+
| 2. PAYLOAD REGION (64-byte aligned blobs + zero-byte padding)     |
+-------------------------------------------------------------------+
| 3. TABLE OF CONTENTS (TOC) (variable length, placed at EOF)       |
+-------------------------------------------------------------------+
```

Placing the TOC at the end of the file allows single-pass streaming builders to write aligned payload blobs sequentially while accumulating TOC entries in memory, then flush the TOC and patch the 32-byte header at offset 0x00.

## **3. Header Specification (32 Bytes)**

| Offset | Size | Field        | Type      | Description                                                                      |
|:------ |:---- |:------------ |:--------- |:-------------------------------------------------------------------------------- |
| 0x00   | 8    | magic        | [u8; 8]   | ASCII magic + version: 57 47 53 4B 49 4E 00 01 ("WGSKIN0x01")                    |
| 0x08   | 4    | flags        | u32       | Bitfield (see Section 3.1). Reserved bits must be 0.                             |
| 0x0C   | 4    | entry_count  | u32       | Total number of entries in the TOC (must be &ge; 1).                             |
| 0x10   | 8    | toc_offset   | u64       | Byte offset from start of file to the first byte of the TOC.                     |
| 0x18   | 8    | toc_length   | u64       | Total byte length of the TOC section (toc_offset + toc_length == file_size).     |

### **3.1 flags Bitfield**

> * **Bit 0 (0x0000_0001):** `HAS_VOICE — 1` if voice.safetensors is included in the archive; 0 otherwise.  
> * **Bit 1 (0x0000_0002):** `HAS_THEME_CSS — 1` if theme.css is included; 0 otherwise.  
> * **Bit 2 (0x0000_0004):** `HAS_ZSTD_DICT — 1` if a shared Zstd dictionary (dict.zstd) is included for frame decompression; 0 otherwise.  
> * **Bit 3 (0x0000_0008):** `HAS_EXPRESSIVE_VOICE — 1` if an optional expressive voice pack (`voice/voice_manifest.json` + uncompressed `voice/*.safetensors`) is included in the archive; 0 otherwise.  
> * **Bits 4–31:** Reserved (must be 0).

## **4. Payload Region & Alignment Rules**

> 1. **First Payload Offset:** Begins immediately after the 32-byte header, padded with `0x00` bytes to offset `0x40` (64 bytes).  
> 2. **Blob Alignment:** Every payload entry's data_offset **must** satisfy `data_offset % 64 == 0`.  
> 3. **Padding:** Any gap between prev_offset + prev_stored_size and the next 64-byte boundary must be zero-filled (`0x00`).  
> 4. **Compression Rules:**
		> * manifest.json and theme.css: Stored uncompressed (0) or Zstd-compressed (1).  
		> * voice.safetensors: **Must** be stored uncompressed (0) so SafeTensors::deserialize can map tensor data directly from the memmap2 slice without heap allocation.  
		> * frames `frames/<action>/<index:03>.png`: Stored as PNG (`color_type=3` indexed + `tRNS` or `color_type=6` RGBA), either uncompressed (0) or Zstd-compressed (1).

## **5. Table of Contents (TOC) Specification**

Starting at toc_offset, the TOC contains entry_count packed records with no inter-record padding:

| Offset (Rel) | Size      | Field        | Type   | Description                                                                                |
|:------------ |:--------- |:------------ |:------ |:------------------------------------------------------------------------------------------ |
| 0x00         | 2         | path_len     | u16    | Byte length of path (must be `1.. = 256`).                                                    |
| 0x02         | path_len  | path         | [u8]   | Normalized UTF-8 forward-slash virtual path (e.g., `"frames/idle/000.png"`).               |
| +0x00        | 1         | codec        | u8     | `0 = RawUncompressed`, `1 = Zstd standard`, `2 = Zstd with dict.zstd`.                     |
| +0x01        | 1         | kind         | u8     | Asset type tag: `1 = Manifest`, `2 = CSS`, `3 = Safetensors`, `4 = Frame`, `5 = ZstdDict`. |
| +0x02        | 2         | reserved     | u16    | Must be 0.                                                                                 |
| +0x04        | 4         | crc32        | u32    | IEEE CRC-32 checksum of the **uncompressed** payload bytes.                                |
| +0x08        | 8         | data_offset  | u64    | Absolute byte offset in the .wgs file `(data_offset % 64 == 0)`.                           |
| +0x10        | 8         | stored_size  | u64    | Byte length of the blob inside the .wgs file.                                              |
| +0x18        | 8         | uncompressed_size | u64    | Uncompressed byte length (equals `stored_size` when `codec == 0`).                    |

### **5.1 Virtual Path Rules**

> * Paths must use / separators, contain no leading, no .. traversal segments, and no Windows drive prefixes.  
> * **Required path:** manifest.json (kind = 1).  
> * **Standard optional paths:**
		> 1. theme.css (`kind = 2`)  
		> 2. voice.safetensors (`kind = 3`, `codec = 0`)  
		> 3. dict.zstd (`kind = 5`, `codec = 0`)  
		> 4. `voice/voice_manifest.json` (`kind = 1`, `codec = 0|1`) — optional expressive voice pack manifest (schema_version = 1) with SHA-256 digests  
		> 5. `voice/anchor.safetensors`, optional `voice/head_b.safetensors`, and optional `fallback_18m` entry (`voice/voice_18m_refl.safetensors`, `kind = 3`, `codec = 0`, 64-byte aligned, SHA-256 verified against `voice_manifest.json`)  
		> 6. `frames/<action>/<index:03>.png` (`kind = 4`, zero-padded 3-digit index `000–999`, PNG `color_type` 3 or 6)

## **6. manifest.json Schema (v2)**

```json
{
  "schema_version": 2,
  "id": "sourCherry",
  "name": "sourCherry",
  "author": "Word Gremlin Core",
  "frame_width": 736,
  "frame_height": 1312,
  "fps": 8,
  "voice_bundled": true,
  "expressive_voice_bundled": false,
  "theme_path": "theme.css",
  "states": {
    "idle":     { "frames": 6, "loop": true,  "pattern": "frames/idle/{index:03}.png" },
    "blink":    { "frames": 3, "loop": false, "next": "idle", "pattern": "frames/blink/{index:03}.png" },
    "sniff":    { "frames": 4, "loop": false, "next": "idle", "pattern": "frames/sniff/{index:03}.png" },
    "smug":     { "frames": 5, "loop": false, "next": "idle", "pattern": "frames/smug/{index:03}.png" },
    "thinking": { "frames": 4, "loop": true,  "pattern": "frames/thinking/{index:03}.png" },
    "casting":  { "frames": 6, "loop": true,  "pattern": "frames/casting/{index:03}.png" },
    "fixed":    { "frames": 5, "loop": false, "next": "idle", "pattern": "frames/fixed/{index:03}.png" },
    "drag":     { "frames": 2, "loop": true,  "pattern": "frames/drag/{index:03}.png" }
  },
  "anchors": {
    "mascot_origin": [320, 400],
    "bubble_offset": [-260, -90],
    "chat_offset": [-300, -380]
  },
  "persona": {
    "system_prompt": "...",
    "voice": "sourCherry",
    "voice_params": {
      "eos_threshold": -1.0,
      "noise_clamp": 1.0,
      "temperature": 0.35,
      "sampler_decode_steps": 1,
      "skin_fx_slot": 1,
      "skin_fx_glitch": 0.14,
      "skin_fx_seed": 42
    }
  }
}
```

### **6.1 Strict State Validation Rules**

> * All 8 required states (`idle`, `blink`, `sniff`, `smug`, `thinking`, `casting`, `fixed`, `drag`) **must** be present in `states` with `1..=32` frames each.
> * Every frame PNG across all states **must** match `frame_width × frame_height` and use PNG `color_type` `3` (indexed + `tRNS`) or `6` (RGBA).
> * Missing states, missing frames, or mismatched dimensions fail loudly on load (zero fallbacks).

### **6.2 Skin-Only Built-In Character FX Table (`1..=32`)**

`persona.voice_params.skin_fx_slot` addresses Word Gremlin's fixed 32-slot built-in character DSP table. These slots are intentionally skin-only and are **not** exposed in the user Settings UI. Active slots execute strictly post-synthesis and hand their `f64` buffer directly to `SPEC-DSP-ORCH-001` Slots `S8–S9` (single-pass loudness calibration and `4x` true-peak limiting; standalone `P5` is omitted).

| Slot | Identifier | Specification | Status |
| :---: | :--- | :--- | :--- |
| `1` | `proto-vox` | `SPEC-DSP-PROTO-VOX-001` Rev 1.0.0 (`#3` frozen defaults: `210–5900 Hz`, comb `4.9 ms / 0.39 / 0.27`, buzz `0.38`, ring `85 Hz / 0.22`, glitch `0.14`) | Allocated (`cybernetic`) |
| `2..=32` | — | Reserved for future skin-only character DSP processors | Unallocated (rejected on load) |

Optional overrides inside `persona.voice_params` for Slot `1`:
- `skin_fx_glitch` (`f64`, `0.0..=1.0`, default `0.14`)
- `skin_fx_seed` (`u64`, base PRNG seed mixed per utterance via `SplitMix64`, default `42`)

## **7. theme.css Contract**

`theme.css` defines Word Gremlin's `--gremlin-*` CSS custom properties on `:root` so switching `.wgs` skins updates the UI without requiring DOM teardown:

```css
:root {
  --gremlin-bg:     #211616;
  --gremlin-fg:     #f7f2f2;
  --gremlin-accent: #e63232;
  --gremlin-border: #a32121;
  --gremlin-ok:     #ed2121;
}
```

## **8. Runtime Architecture & Validation Rules**

### **8.1 Rust Loader Validation (WgsArchive::open)**

When opening a .wgs file via memmap2::Mmap:

> 1. Verify `file.len() >= 64` and `magic == b"WGSKIN0x01"`.  
> 2. Verify `toc_offset.checked_add(toc_length)` == `Some(file.len() as u64)` and `toc_offset >= 64`.  
> 3. Parse entry_count records; reject duplicate paths, invalid UTF-8, path traversal (..), or trailing unread TOC bytes.  
> 4. For every TOC entry:
		> * Assert `data_offset % 64 == 0`.  
		> * Assert `data_offset.checked_add(stored_size) <= Some(toc_offset)`.  
		> * If `kind == 3` (Safetensors), assert `codec == 0`.

> 5. Verify manifest.json exists, parses cleanly, and every referenced frame path (0..frame_count) exists in the TOC.  
> 6. Verify crc32 lazily on first read (or eagerly on load—a 5 MB skin hashes in ~4 ms).

### **8.2 Tauri URI Scheme Routing (wgs://)**

> * Register wgs as a custom URI scheme in src-tauri:
> * `wgs://active/manifest.json` `-->` Content-Type: `application/json`  
> * `wgs://active/theme.css` `-->` Content-Type: `text/css`  
> * `wgs://active/frames/<action>/<index>.png` `-->` `Content-Type: image/png`
> * When the user switches skins in Rust:
		> 1. Swap the Arc <WgsArchive> inside Tauri's managed state.  
		> 2. If `voice.bundled == true`, pass `archive.slice("voice.safetensors")`? directly to the Pocket TTS worker to hot-swap the active speaker embedding.  
		> 3. Emit a `skin://changed` Tauri event with { id, manifest } so the frontend swaps `<link id="wg-skin-css"" href="wgs://active/theme.css?v=<id>">` and preloads the new idle frame URLs.

## **9. Build Pipeline Integration (pack_wgs.py)**

Recommended staging directory layout before packing:

```
skins_src/
  sourCherry/
    manifest.json
    theme.css
    voice.safetensors      # optional
    frames/
      idle/
        000.png
        001.png
      talk/
        000.png
```

**Build Steps:**

> 1. Run `normalize_sprites.py` to align brightness, hue, and saturation across per-action frames into `000..NNN.png`.  
> 2. Run `bayer_dither.py` to apply ordered Bayer dithering (`--mode channel` or `--mode palette`).  
> 3. Run `pack_wgs.py <staged_skin_dir> assets/skins/<skin_id>.wgs` to validate all states/dimensions, compress payloads, pad all blobs to 64-byte alignment, compute CRC-32 checksums, and emit the final binary.

## **10. Pixel-Art Authoring & Validation Guardrails**

Word Gremlin skins target crisp pixel art (`image-rendering: pixelated`, nearest-neighbor scaling, straight alpha transparency):

1. **Grid-Constrained Scaling:** Author at a compact base resolution (`32x32` or `64x64`) or downscale strictly via **nearest-neighbor** (`Resampling.NEAREST`)—never bilinear, bicubic, or Lanczos. Keep a 1–2 px dark outline for legibility over light and dark windows.
2. **Required Animation States:** `idle` (loop), `blink`, `sniff`, `smug`, `thinking` (loop), `casting` (loop), `fixed`, `drag` (loop).
3. **Exact Geometry & Alpha Hygiene:** Every frame PNG in a skin must share identical `frame_width × frame_height` dimensions (`32..=2048`, `frames <= 32`) using `RGBA` (`color_type=6`) or indexed palette + `tRNS` (`color_type=3`). Snap pixels with `0 < alpha < 64` to `0` to prevent alpha halo fringes.
4. **Theme CSS & Dynamic Prompts:** Define `--gremlin-bg`, `--gremlin-fg`, `--gremlin-accent`, `--gremlin-border`, `--gremlin-danger`, and `--gremlin-ok` in `theme.css` without external URLs or scripts. Do **not** hardcode MCP tool lists inside `manifest.json` `persona.system_prompt`—enabled tools are injected dynamically at runtime.
5. **Decompression Bounds:** Runtime Zstd decompression enforces a `64 MiB` per-entry cap (`MAX_ENTRY_BYTES`) alongside strict mmap slice bounds checks.

For the full authoring scripts and GIMP 3 plug-ins, see [scripts/skin_tools/README.md](../scripts/skin_tools/README.md).