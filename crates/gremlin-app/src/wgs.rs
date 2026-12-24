/*
######################################################
||                                                  ||
||  File:       wgs.rs                              ||
||  Abstract:   Zero-copy .wgs v1 archive reader.   ||
||  Date:       12/12/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Memory-mapped reader and strict validator for Word Gremlin Skin (`.wgs` v1) archives.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use memmap2::Mmap;

use crate::skins::SkinError;

pub const WGS_MAGIC: &[u8; 8] = b"WGSKIN\x00\x01";
#[expect(dead_code, reason = "Part of the .wgs v1 binary format specification")]
pub const WGS_HEADER_SIZE: usize = 32;
pub const WGS_ALIGNMENT: u64 = 64;

pub const FLAG_HAS_VOICE: u32 = 0x0000_0001;
pub const FLAG_HAS_THEME_CSS: u32 = 0x0000_0002;
pub const FLAG_HAS_ZSTD_DICT: u32 = 0x0000_0004;
pub const FLAG_HAS_EXPRESSIVE_VOICE: u32 = 0x0000_0008;
const ALLOWED_FLAGS_MASK: u32 =
    FLAG_HAS_VOICE | FLAG_HAS_THEME_CSS | FLAG_HAS_ZSTD_DICT | FLAG_HAS_EXPRESSIVE_VOICE;

pub const CODEC_RAW: u8 = 0;
pub const CODEC_ZSTD: u8 = 1;

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Part of the .wgs v1 binary format specification")
)]
pub const KIND_MANIFEST: u8 = 1;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Part of the .wgs v1 binary format specification")
)]
pub const KIND_CSS: u8 = 2;
pub const KIND_SAFETENSORS: u8 = 3;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Part of the .wgs v1 binary format specification")
)]
pub const KIND_FRAME: u8 = 4;
#[expect(dead_code, reason = "Part of the .wgs v1 binary format specification")]
pub const KIND_ZSTD_DICT: u8 = 5;

#[derive(Debug, Clone)]
pub struct TocEntry {
    pub codec: u8,
    #[expect(dead_code, reason = "Retained for .wgs v1 TOC format completeness")]
    pub kind: u8,
    pub crc32: u32,
    pub data_offset: u64,
    pub stored_size: u64,
    pub uncompressed_size: u64,
}

/// Memory-mapped `.wgs` v1 skin archive.
#[derive(Debug)]
pub struct WgsArchive {
    mmap: Mmap,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Retained for .wgs v1 header format inspection")
    )]
    pub flags: u32,
    #[expect(dead_code, reason = "Retained for .wgs v1 header format inspection")]
    pub toc_offset: u64,
    entries: HashMap<String, TocEntry>,
}

/// Compute IEEE 802.3 CRC-32 checksum.
#[must_use]
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn read_u64_le(bytes: &[u8], offset: usize, path: &Path, label: &str) -> Result<u64, SkinError> {
    let slice = bytes
        .get(offset..offset + 8)
        .ok_or_else(|| SkinError::Validation(format!("{}: truncated {label}", path.display())))?;
    let arr: [u8; 8] = slice
        .try_into()
        .map_err(|_| SkinError::Validation(format!("{}: invalid {label} slice", path.display())))?;
    Ok(u64::from_le_bytes(arr))
}

fn validate_virtual_path(path: &str) -> Result<(), SkinError> {
    if path.is_empty() || path.len() > 256 {
        return Err(SkinError::Validation(format!(
            "Invalid virtual path length: '{path}'"
        )));
    }
    if path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.split('/').any(|seg| seg == ".." || seg.is_empty())
    {
        return Err(SkinError::Validation(format!(
            "Invalid virtual path in .wgs TOC: '{path}'"
        )));
    }
    Ok(())
}

impl WgsArchive {
    /// Opens and strictly validates a `.wgs` v1 archive via `memmap2`.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be opened/mapped, header magic/flags/bounds are invalid,
    /// TOC entries are malformed/unaligned/overlapping, `voice.safetensors` is compressed, or
    /// `manifest.json` is missing.
    pub fn open(path: &Path) -> Result<Self, SkinError> {
        let file = File::open(path).map_err(|source| SkinError::Io {
            context: format!("Failed to open {}", path.display()),
            source,
        })?;
        // SAFETY: Archive files are immutable during read; all bounds and alignments are validated before slicing.
        let mmap = unsafe {
            Mmap::map(&file).map_err(|source| SkinError::Io {
                context: format!("Failed to mmap {}", path.display()),
                source,
            })?
        };

        let bytes = &mmap[..];
        let file_len = bytes.len() as u64;
        if file_len < WGS_ALIGNMENT {
            return Err(SkinError::Validation(format!(
                "{}: file too small ({file_len} bytes < {WGS_ALIGNMENT})",
                path.display()
            )));
        }

        if &bytes[0..8] != WGS_MAGIC {
            return Err(SkinError::Validation(format!(
                "{}: invalid .wgs magic header",
                path.display()
            )));
        }

        let flags = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if (flags & !ALLOWED_FLAGS_MASK) != 0 {
            return Err(SkinError::Validation(format!(
                "{}: reserved header flags set (0x{flags:08x})",
                path.display()
            )));
        }

        let entry_count = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        if entry_count == 0 {
            return Err(SkinError::Validation(format!(
                "{}: entry_count must be >= 1",
                path.display()
            )));
        }

        let toc_offset = read_u64_le(bytes, 16, path, "toc_offset")?;
        let toc_length = read_u64_le(bytes, 24, path, "toc_length")?;

        if toc_offset < WGS_ALIGNMENT {
            return Err(SkinError::Validation(format!(
                "{}: toc_offset ({toc_offset}) < {WGS_ALIGNMENT}",
                path.display()
            )));
        }
        if toc_offset.checked_add(toc_length) != Some(file_len) {
            return Err(SkinError::Validation(format!(
                "{}: TOC bounds ({toc_offset} + {toc_length}) != file length ({file_len})",
                path.display()
            )));
        }

        let mut pos = toc_offset as usize;
        let toc_end = file_len as usize;
        let mut entries = HashMap::with_capacity(entry_count);

        for idx in 0..entry_count {
            if pos + 2 > toc_end {
                return Err(SkinError::Validation(format!(
                    "{}: truncated TOC at entry {idx}",
                    path.display()
                )));
            }
            let path_len = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]) as usize;
            pos += 2;
            if path_len == 0 || path_len > 256 || pos + path_len + 32 > toc_end {
                return Err(SkinError::Validation(format!(
                    "{}: invalid TOC entry {idx} path_len={path_len}",
                    path.display()
                )));
            }
            let vpath = std::str::from_utf8(&bytes[pos..pos + path_len]).map_err(|e| {
                SkinError::Validation(format!(
                    "{}: invalid UTF-8 path at TOC entry {idx}: {e}",
                    path.display()
                ))
            })?;
            pos += path_len;
            validate_virtual_path(vpath)?;

            if entries.contains_key(vpath) {
                return Err(SkinError::Validation(format!(
                    "{}: duplicate TOC path '{vpath}'",
                    path.display()
                )));
            }

            let codec = bytes[pos];
            let kind = bytes[pos + 1];
            let reserved = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]);
            let crc32 = u32::from_le_bytes([
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]);
            let data_offset = read_u64_le(bytes, pos + 8, path, "data_offset")?;
            let stored_size = read_u64_le(bytes, pos + 16, path, "stored_size")?;
            let uncompressed_size = read_u64_le(bytes, pos + 24, path, "uncompressed_size")?;
            pos += 32;

            if reserved != 0 {
                return Err(SkinError::Validation(format!(
                    "{}: non-zero reserved field on '{vpath}'",
                    path.display()
                )));
            }
            if data_offset % WGS_ALIGNMENT != 0 {
                return Err(SkinError::Validation(format!(
                    "{}: unaligned data_offset {data_offset} on '{vpath}'",
                    path.display()
                )));
            }
            let end_offset = data_offset.checked_add(stored_size).ok_or_else(|| {
                SkinError::Validation(format!("{}: offset overflow on '{vpath}'", path.display()))
            })?;
            if end_offset > toc_offset {
                return Err(SkinError::Validation(format!(
                    "{}: out-of-bounds blob on '{vpath}' ({end_offset} > {toc_offset})",
                    path.display()
                )));
            }
            if kind == KIND_SAFETENSORS && codec != CODEC_RAW {
                return Err(SkinError::Validation(format!(
                    "{}: safetensors '{vpath}' must use codec=0 (uncompressed)",
                    path.display()
                )));
            }
            if codec == CODEC_RAW && stored_size != uncompressed_size {
                return Err(SkinError::Validation(format!(
                    "{}: raw entry '{vpath}' stored_size ({stored_size}) != uncompressed_size ({uncompressed_size})",
                    path.display()
                )));
            }

            entries.insert(
                vpath.to_string(),
                TocEntry {
                    codec,
                    kind,
                    crc32,
                    data_offset,
                    stored_size,
                    uncompressed_size,
                },
            );
        }

        if pos != toc_end {
            return Err(SkinError::Validation(format!(
                "{}: {} trailing unread bytes in TOC",
                path.display(),
                toc_end - pos
            )));
        }

        if !entries.contains_key("manifest.json") {
            return Err(SkinError::Validation(format!(
                "{}: missing required manifest.json entry",
                path.display()
            )));
        }

        Ok(Self {
            mmap,
            flags,
            toc_offset,
            entries,
        })
    }

    /// Returns whether `vpath` exists in the TOC.
    #[must_use]
    pub fn has_entry(&self, vpath: &str) -> bool {
        self.entries.contains_key(vpath)
    }

    /// Maximum permitted uncompressed size for a single `.wgs` entry (`64 MiB`, WG-PAT-016).
    pub const MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

    /// Bounds-checked slice lookup into the memory-mapped `.wgs` archive (WG-PAT-023).
    fn entry_mmap_slice(&self, vpath: &str, entry: &TocEntry) -> Result<&[u8], SkinError> {
        let start = usize::try_from(entry.data_offset).map_err(|_| {
            SkinError::Validation(format!("Entry '{vpath}' data_offset overflows usize"))
        })?;
        let len = usize::try_from(entry.stored_size).map_err(|_| {
            SkinError::Validation(format!("Entry '{vpath}' stored_size overflows usize"))
        })?;
        let end = start.checked_add(len).ok_or_else(|| {
            SkinError::Validation(format!("Entry '{vpath}' byte range overflows usize"))
        })?;
        self.mmap.get(start..end).ok_or_else(|| {
            SkinError::Validation(format!(
                "Entry '{vpath}' range {start}..{end} exceeds archive length {}",
                self.mmap.len()
            ))
        })
    }

    /// Returns a zero-copy slice for an uncompressed (`codec == 0`) entry after verifying CRC-32.
    ///
    /// # Errors
    ///
    /// Returns an error if `vpath` is missing, is compressed, exceeds archive bounds,
    /// or fails CRC-32 verification.
    pub fn raw_slice(&self, vpath: &str) -> Result<&[u8], SkinError> {
        let entry = self
            .entries
            .get(vpath)
            .ok_or_else(|| SkinError::Validation(format!("Missing .wgs entry '{vpath}'")))?;
        if entry.codec != CODEC_RAW {
            return Err(SkinError::Validation(format!(
                "Entry '{vpath}' is compressed (codec={}); cannot borrow raw slice",
                entry.codec
            )));
        }
        let slice = self.entry_mmap_slice(vpath, entry)?;
        let actual_crc = crc32_ieee(slice);
        if actual_crc != entry.crc32 {
            return Err(SkinError::Validation(format!(
                "CRC-32 mismatch on '{vpath}': got 0x{actual_crc:08x}, expected 0x{:08x}",
                entry.crc32
            )));
        }
        Ok(slice)
    }

    /// Reads and decompresses `vpath`, verifying uncompressed size cap and IEEE CRC-32.
    ///
    /// # Errors
    ///
    /// Returns an error if `vpath` is missing, exceeds [`Self::MAX_ENTRY_BYTES`],
    /// uses an unsupported codec, fails decompression, or fails size/CRC-32 verification.
    pub fn read_entry(&self, vpath: &str) -> Result<Vec<u8>, SkinError> {
        let entry = self
            .entries
            .get(vpath)
            .ok_or_else(|| SkinError::Validation(format!("Missing .wgs entry '{vpath}'")))?;
        if entry.uncompressed_size > Self::MAX_ENTRY_BYTES {
            return Err(SkinError::Validation(format!(
                "Entry '{vpath}' uncompressed size {} exceeds limit {} bytes",
                entry.uncompressed_size,
                Self::MAX_ENTRY_BYTES
            )));
        }
        let stored = self.entry_mmap_slice(vpath, entry)?;

        let raw = match entry.codec {
            CODEC_RAW => stored.to_vec(),
            CODEC_ZSTD => {
                let decoder = zstd::stream::Decoder::new(stored).map_err(|e| {
                    SkinError::Validation(format!("Zstd decoder init failed on '{vpath}': {e}"))
                })?;
                let cap = usize::try_from(entry.uncompressed_size)
                    .unwrap_or(0)
                    .min(4 * 1024 * 1024);
                let mut out = Vec::with_capacity(cap);
                let limit = Self::MAX_ENTRY_BYTES.saturating_add(1);
                decoder.take(limit).read_to_end(&mut out).map_err(|e| {
                    SkinError::Validation(format!("Zstd decompress failed on '{vpath}': {e}"))
                })?;
                if out.len() as u64 > Self::MAX_ENTRY_BYTES {
                    return Err(SkinError::Validation(format!(
                        "Entry '{vpath}' decompressed stream exceeds limit {} bytes",
                        Self::MAX_ENTRY_BYTES
                    )));
                }
                out
            }
            other => {
                return Err(SkinError::Validation(format!(
                    "Unsupported .wgs codec {other} on '{vpath}'"
                )));
            }
        };

        if raw.len() as u64 != entry.uncompressed_size {
            return Err(SkinError::Validation(format!(
                "Uncompressed size mismatch on '{vpath}': got {}, expected {}",
                raw.len(),
                entry.uncompressed_size
            )));
        }

        let actual_crc = crc32_ieee(&raw);
        if actual_crc != entry.crc32 {
            return Err(SkinError::Validation(format!(
                "CRC-32 mismatch on '{vpath}': got 0x{actual_crc:08x}, expected 0x{:08x}",
                entry.crc32
            )));
        }

        Ok(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    fn build_test_wgs(entries: &[(&str, u8, u8, &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; WGS_ALIGNMENT as usize];
        let mut toc = Vec::new();

        for &(vpath, codec, kind, raw) in entries {
            while !(out.len() as u64).is_multiple_of(WGS_ALIGNMENT) {
                out.push(0);
            }
            let data_offset = out.len() as u64;
            let stored = if codec == CODEC_ZSTD {
                zstd::bulk::compress(raw, 3).expect("zstd compress")
            } else {
                raw.to_vec()
            };
            let crc = crc32_ieee(raw);
            out.extend_from_slice(&stored);

            let pb = vpath.as_bytes();
            toc.extend_from_slice(&(pb.len() as u16).to_le_bytes());
            toc.extend_from_slice(pb);
            toc.push(codec);
            toc.push(kind);
            toc.extend_from_slice(&0u16.to_le_bytes());
            toc.extend_from_slice(&crc.to_le_bytes());
            toc.extend_from_slice(&data_offset.to_le_bytes());
            toc.extend_from_slice(&(stored.len() as u64).to_le_bytes());
            toc.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        }

        let toc_offset = out.len() as u64;
        let toc_length = toc.len() as u64;
        out.extend_from_slice(&toc);

        out[0..8].copy_from_slice(WGS_MAGIC);
        out[8..12].copy_from_slice(&0u32.to_le_bytes());
        out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        out[16..24].copy_from_slice(&toc_offset.to_le_bytes());
        out[24..32].copy_from_slice(&toc_length.to_le_bytes());
        out
    }

    #[test]
    fn round_trip_raw_and_zstd_entries() {
        let manifest = br#"{"schema_version":2,"id":"test"}"#;
        let frame = vec![42u8; 4096];
        let bytes = build_test_wgs(&[
            ("manifest.json", CODEC_RAW, KIND_MANIFEST, manifest),
            ("frames/idle/000.png", CODEC_ZSTD, KIND_FRAME, &frame),
        ]);

        let tmp = NamedTempFile::new().expect("temp file");
        std::fs::write(tmp.path(), &bytes).expect("write wgs");

        let archive = WgsArchive::open(tmp.path()).expect("open valid wgs");
        assert_eq!(
            archive.raw_slice("manifest.json").expect("raw slice"),
            manifest
        );
        assert_eq!(
            archive
                .read_entry("frames/idle/000.png")
                .expect("zstd read"),
            frame
        );
    }

    #[test]
    fn rejects_corrupt_crc_and_compressed_safetensors() {
        let mut bad_crc = build_test_wgs(&[("manifest.json", CODEC_RAW, KIND_MANIFEST, b"{}")]);
        bad_crc[WGS_ALIGNMENT as usize] ^= 0xFF;
        let tmp1 = NamedTempFile::new().expect("temp1");
        std::fs::write(tmp1.path(), &bad_crc).expect("write");
        let arch1 = WgsArchive::open(tmp1.path()).expect("header valid");
        assert!(arch1.read_entry("manifest.json").is_err());

        let compressed_st = build_test_wgs(&[
            ("manifest.json", CODEC_RAW, KIND_MANIFEST, b"{}"),
            (
                "voice.safetensors",
                CODEC_ZSTD,
                KIND_SAFETENSORS,
                b"tensorbytes",
            ),
        ]);
        let tmp2 = NamedTempFile::new().expect("temp2");
        std::fs::write(tmp2.path(), &compressed_st).expect("write");
        assert!(WgsArchive::open(tmp2.path()).is_err());

        let compressed_anchor = build_test_wgs(&[
            ("manifest.json", CODEC_RAW, KIND_MANIFEST, b"{}"),
            (
                "voice/anchor.safetensors",
                CODEC_ZSTD,
                KIND_SAFETENSORS,
                b"anchorbytes",
            ),
        ]);
        let tmp3 = NamedTempFile::new().expect("temp3");
        std::fs::write(tmp3.path(), &compressed_anchor).expect("write");
        assert!(WgsArchive::open(tmp3.path()).is_err());
    }

    #[test]
    fn round_trip_expressive_voice_flag_and_raw_blobs() {
        let manifest = br#"{"schema_version":2,"id":"expressive","expressive_voice_bundled":true}"#;
        let voice_manifest = br#"{"schema_version":1,"skin_id":"expressive"}"#;
        let anchor = b"anchor-safetensors-stub";
        let mut bytes = build_test_wgs(&[
            ("manifest.json", CODEC_RAW, KIND_MANIFEST, manifest),
            (
                "voice/voice_manifest.json",
                CODEC_ZSTD,
                KIND_MANIFEST,
                voice_manifest,
            ),
            (
                "voice/anchor.safetensors",
                CODEC_RAW,
                KIND_SAFETENSORS,
                anchor,
            ),
        ]);
        bytes[8..12].copy_from_slice(&FLAG_HAS_EXPRESSIVE_VOICE.to_le_bytes());

        let tmp = NamedTempFile::new().expect("temp expressive wgs");
        std::fs::write(tmp.path(), &bytes).expect("write expressive wgs");
        let archive = WgsArchive::open(tmp.path()).expect("open expressive wgs");
        assert_eq!(
            archive.flags & FLAG_HAS_EXPRESSIVE_VOICE,
            FLAG_HAS_EXPRESSIVE_VOICE
        );
        assert_eq!(
            archive
                .read_entry("voice/voice_manifest.json")
                .expect("read voice manifest"),
            voice_manifest
        );
        assert_eq!(
            archive
                .raw_slice("voice/anchor.safetensors")
                .expect("raw anchor"),
            anchor
        );
    }

    #[test]
    fn rejects_oversized_uncompressed_entry() {
        let payload = b"hello world";
        let bytes = build_test_wgs(&[("manifest.json", CODEC_ZSTD, KIND_MANIFEST, payload)]);
        let tmp = NamedTempFile::new().expect("temp oversized wgs");
        std::fs::write(tmp.path(), &bytes).expect("write oversized wgs");
        let mut archive = WgsArchive::open(tmp.path()).expect("open oversized wgs");
        if let Some(entry) = archive.entries.get_mut("manifest.json") {
            entry.uncompressed_size = WgsArchive::MAX_ENTRY_BYTES + 1;
        }
        let err = archive
            .read_entry("manifest.json")
            .expect_err("must reject entry above MAX_ENTRY_BYTES");
        assert!(err.to_string().contains("exceeds limit"));
    }
}
