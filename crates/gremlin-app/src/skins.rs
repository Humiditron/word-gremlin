/*
######################################################
||                                                  ||
||  File:       skins.rs                            ||
||  Abstract:   Hot-reloadable .wgs skin manager.   ||
||  Date:       12/12/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Mascot `.wgs` skin archive discovery, strict validation, and URI routing.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::expressive_tts::{SkinFxConfig, resolve_skin_fx_slot};
#[cfg(test)]
use crate::wgs::FLAG_HAS_EXPRESSIVE_VOICE;
use crate::wgs::WgsArchive;

fn collect_wgs_skin_ids(dir: &Path, ids: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let is_wgs = p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("wgs"));
        if !is_wgs {
            continue;
        }
        let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let id = stem.to_string();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
}

/// Errors produced when discovering, loading, or validating `.wgs` mascot skins.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SkinError {
    /// Skin identifier contains invalid path traversal characters.
    #[error("Invalid skin id: '{0}'")]
    InvalidSkinId(String),
    /// Requested `.wgs` skin was not found in any configured search directory.
    #[error("Skin '{0}.wgs' not found in search directories")]
    NotFound(String),
    /// Filesystem I/O failure while reading or mapping skin files.
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: std::io::Error,
    },
    /// JSON manifest parsing failure.
    #[error("{context}: {source}")]
    ManifestParse {
        context: String,
        #[source]
        source: serde_json::Error,
    },
    /// Skin archive, manifest, sprite PNG, or `theme.css` validation failure.
    #[error("{0}")]
    Validation(String),
}

pub const REQUIRED_STATES: &[&str] = &[
    "idle", "blink", "sniff", "smug", "thinking", "casting", "fixed", "drag",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinStateConfig {
    pub frames: u32,
    #[serde(rename = "loop")]
    pub loop_anim: bool,
    pub next: Option<String>,
    pub pattern: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinAnchors {
    pub mascot_origin: [i32; 2],
    pub bubble_offset: [i32; 2],
    pub chat_offset: [i32; 2],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SkinVoiceParams {
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub sampler_decode_steps: Option<usize>,
    #[serde(default)]
    pub noise_clamp: Option<f32>,
    #[serde(default)]
    pub eos_threshold: Option<f32>,
    #[serde(default)]
    pub frames_after_eos: Option<usize>,
    /// Optional 1-based slot (`1..=32`) in the skin-only built-in character FX table.
    /// Slot `1` = frozen `SPEC-DSP-PROTO-VOX-001` (`#3`) android voice-box processor;
    /// Slot `2` = duration-preserving WSOLA + windowed-sinc pitch shift.
    #[serde(default)]
    pub skin_fx_slot: Option<u8>,
    /// Optional glitch probability override (`0.0..=1.0`) for Slot `1` (`Proto-VOX`).
    #[serde(default)]
    pub skin_fx_glitch: Option<f64>,
    /// Optional base PRNG seed override for Slot `1` (`Proto-VOX`).
    #[serde(default)]
    pub skin_fx_seed: Option<u64>,
    /// Optional pitch multiplier override (`0.80..=1.25`) for Slot `2` (`PitchShift`).
    #[serde(default)]
    pub skin_fx_pitch: Option<f64>,
}

impl SkinVoiceParams {
    /// Returns the runtime [`SkinFxConfig`] when `skin_fx_slot` is set.
    #[must_use]
    pub const fn skin_fx_config(&self) -> Option<SkinFxConfig> {
        let Some(slot) = self.skin_fx_slot else {
            return None;
        };
        Some(SkinFxConfig {
            slot,
            glitch_override: self.skin_fx_glitch,
            seed: self.skin_fx_seed,
            pitch_ratio: self.skin_fx_pitch,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinPersona {
    pub system_prompt: String,
    #[serde(default)]
    pub voice: Option<String>,
    #[serde(default)]
    pub voice_params: Option<SkinVoiceParams>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub author: String,
    pub frame_width: u32,
    pub frame_height: u32,
    pub fps: u32,
    #[serde(default)]
    pub voice_bundled: bool,
    #[serde(default)]
    pub expressive_voice_bundled: bool,
    #[serde(default)]
    pub theme_path: Option<String>,
    pub states: HashMap<String, SkinStateConfig>,
    pub anchors: SkinAnchors,
    pub persona: SkinPersona,
    /// Optional Frame-1 alpha-silhouette hitbox strips normalized to `[0.0, 1.0]` as `[x, y, w, h]`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hitbox_rects: Vec<[f32; 4]>,
}

/// Zero-copy-verified bytes for an optional expressive voice pack bundled inside a `.wgs` archive.
#[derive(Debug, Clone)]
pub struct ExpressiveVoicePackBytes {
    pub skin_id: String,
    pub manifest_json: Vec<u8>,
    pub anchor_bytes: Arc<[u8]>,
    pub head_b_bytes: Option<Arc<[u8]>>,
    pub fallback_18m_bytes: Option<Arc<[u8]>>,
}

#[derive(Debug, Deserialize)]
struct VoicePackFileEntry {
    filename: String,
    bytes: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct VoicePackFilesManifest {
    files: HashMap<String, VoicePackFileEntry>,
    #[serde(default)]
    fallback_18m: Option<VoicePackFileEntry>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn read_verified_voice_blob(
    archive: &WgsArchive,
    skin_id: &str,
    key: &str,
    meta: &VoicePackFileEntry,
) -> Result<Arc<[u8]>, SkinError> {
    let vpath = format!("voice/{}", meta.filename);
    let slice = archive.raw_slice(&vpath)?;
    if slice.len() as u64 != meta.bytes {
        return Err(SkinError::Validation(format!(
            "{skin_id}.wgs: expressive voice '{key}' ({vpath}) size mismatch: got {} bytes, expected {}",
            slice.len(),
            meta.bytes
        )));
    }
    let actual_sha = sha256_hex(slice);
    if !actual_sha.eq_ignore_ascii_case(&meta.sha256) {
        return Err(SkinError::Validation(format!(
            "{skin_id}.wgs: expressive voice '{key}' ({vpath}) SHA-256 mismatch: got {actual_sha}, expected {}",
            meta.sha256
        )));
    }
    Ok(Arc::from(slice))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedSkin {
    pub manifest: SkinManifest,
    pub theme_css: String,
    pub frame_urls: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinPreview {
    pub id: String,
    pub name: String,
    pub frame_width: u32,
    pub frame_height: u32,
    pub idle_frames: u32,
    pub idle_frame_url: String,
}

/// Builds the platform-appropriate `wgs` custom-protocol URL for an archive entry.
#[must_use]
pub fn wgs_asset_url(skin_id: &str, entry_path: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("http://wgs.localhost/{skin_id}/{entry_path}")
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("wgs://localhost/{skin_id}/{entry_path}")
    }
}

/// Formats a `frames/<state>/{index:03}.png` pattern for frame `index`.
#[must_use]
pub fn resolve_frame_pattern(pattern: &str, index: u32) -> String {
    pattern.replace("{index:03}", &format!("{index:03}"))
}

/// Inspect PNG IHDR header: returns `(width, height, color_type)`.
/// Valid skin `color_type`s are `3` (indexed + `tRNS`) and `6` (RGBA).
pub fn parse_png_ihdr(bytes: &[u8]) -> Result<(u32, u32, u8), SkinError> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || &bytes[0..8] != PNG_SIG {
        return Err(SkinError::Validation("Invalid PNG signature".to_string()));
    }
    if &bytes[12..16] != b"IHDR" {
        return Err(SkinError::Validation("Missing PNG IHDR chunk".to_string()));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let color_type = bytes[25];
    Ok((width, height, color_type))
}

fn validate_theme_css(css: &str) -> Result<(), SkinError> {
    let lower = css.to_ascii_lowercase();
    for forbidden in ["http://", "https://", "//", "<script", "javascript:"] {
        if lower.contains(forbidden) {
            return Err(SkinError::Validation(format!(
                "theme.css contains forbidden external/script reference: '{forbidden}'"
            )));
        }
    }
    Ok(())
}

fn validate_skin_id(skin_id: &str) -> Result<(), SkinError> {
    if skin_id.is_empty()
        || skin_id.contains("..")
        || skin_id.contains('/')
        || skin_id.contains('\\')
    {
        return Err(SkinError::InvalidSkinId(skin_id.to_string()));
    }
    Ok(())
}

fn validate_manifest_basics(manifest: &SkinManifest) -> Result<(), SkinError> {
    if manifest.schema_version != 2 {
        return Err(SkinError::Validation(format!(
            "Skin '{}' has unsupported schema_version {} (expected 2)",
            manifest.id, manifest.schema_version
        )));
    }
    if !(32..=2048).contains(&manifest.frame_width) || !(32..=2048).contains(&manifest.frame_height)
    {
        return Err(SkinError::Validation(format!(
            "Skin frame dimensions {}x{} outside allowed range 32..=2048",
            manifest.frame_width, manifest.frame_height
        )));
    }
    if manifest.fps == 0 || manifest.fps > 60 {
        return Err(SkinError::Validation(format!(
            "Skin fps {} must be in 1..=60",
            manifest.fps
        )));
    }
    for req in REQUIRED_STATES {
        if !manifest.states.contains_key(*req) {
            return Err(SkinError::Validation(format!(
                "Skin '{}' missing required state '{req}'",
                manifest.id
            )));
        }
    }
    if let Some(params) = &manifest.persona.voice_params {
        if let Some(slot) = params.skin_fx_slot {
            resolve_skin_fx_slot(slot)
                .map_err(|e| SkinError::Validation(format!("Skin '{}': {e}", manifest.id)))?;
        }
        if let Some(glitch) = params.skin_fx_glitch
            && (!glitch.is_finite() || !(0.0..=1.0).contains(&glitch))
        {
            return Err(SkinError::Validation(format!(
                "Skin '{}': skin_fx_glitch must be finite and in 0.0..=1.0, got {glitch}",
                manifest.id
            )));
        }
        if let Some(pitch) = params.skin_fx_pitch
            && (!pitch.is_finite() || !(0.80..=1.25).contains(&pitch))
        {
            return Err(SkinError::Validation(format!(
                "Skin '{}': skin_fx_pitch must be finite and in 0.80..=1.25, got {pitch}",
                manifest.id
            )));
        }
    }
    Ok(())
}

fn validate_frame_bytes(
    vpath: &str,
    bytes: &[u8],
    expected_w: u32,
    expected_h: u32,
) -> Result<(), SkinError> {
    let (w, h, color_type) = parse_png_ihdr(bytes)?;
    if color_type != 3 && color_type != 6 {
        return Err(SkinError::Validation(format!(
            "Sprite {vpath} must use indexed (color_type=3) or RGBA (color_type=6), got {color_type}"
        )));
    }
    if w != expected_w || h != expected_h {
        return Err(SkinError::Validation(format!(
            "Sprite {vpath} dimensions {w}x{h} do not match expected {expected_w}x{expected_h}"
        )));
    }
    Ok(())
}

pub struct SkinManager {
    search_dirs: Vec<PathBuf>,
    archives: HashMap<String, Arc<WgsArchive>>,
    expressive_packs: HashMap<String, Option<ExpressiveVoicePackBytes>>,
}

impl SkinManager {
    /// Creates a [`SkinManager`] searching `search_dirs` in priority order for `*.wgs` archives.
    #[must_use]
    pub fn new(search_dirs: Vec<PathBuf>) -> Self {
        Self {
            search_dirs,
            archives: HashMap::new(),
            expressive_packs: HashMap::new(),
        }
    }

    /// Lists all unique `.wgs` skin identifiers across configured search directories.
    #[must_use]
    pub fn list_skins(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for dir in &self.search_dirs {
            collect_wgs_skin_ids(dir, &mut ids);
        }
        ids.sort();
        ids
    }

    fn find_wgs_path(&self, skin_id: &str) -> Result<PathBuf, SkinError> {
        validate_skin_id(skin_id)?;
        let filename = format!("{skin_id}.wgs");
        for dir in &self.search_dirs {
            let candidate = dir.join(&filename);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
        Err(SkinError::NotFound(skin_id.to_string()))
    }

    /// Opens (or returns cached) [`WgsArchive`] for `skin_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` is invalid, missing, or fails `.wgs` validation.
    pub fn open_archive(&mut self, skin_id: &str) -> Result<Arc<WgsArchive>, SkinError> {
        validate_skin_id(skin_id)?;
        if let Some(arch) = self.archives.get(skin_id) {
            return Ok(Arc::clone(arch));
        }
        let path = self.find_wgs_path(skin_id)?;
        let arch = Arc::new(WgsArchive::open(&path)?);
        self.archives.insert(skin_id.to_string(), Arc::clone(&arch));
        Ok(arch)
    }

    /// Evicts any cached archive for `skin_id` and re-opens it from disk.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` is invalid, missing, or fails `.wgs` validation.
    pub fn reload_archive(&mut self, skin_id: &str) -> Result<Arc<WgsArchive>, SkinError> {
        validate_skin_id(skin_id)?;
        self.archives.remove(skin_id);
        self.expressive_packs.remove(skin_id);
        self.open_archive(skin_id)
    }

    fn load_from_archive(skin_id: &str, archive: &WgsArchive) -> Result<LoadedSkin, SkinError> {
        let manifest_bytes = archive.read_entry("manifest.json")?;
        let mut manifest: SkinManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|source| SkinError::ManifestParse {
                context: format!("Failed to parse manifest.json in {skin_id}.wgs"),
                source,
            })?;
        validate_manifest_basics(&manifest)?;

        let theme_css = if archive.has_entry("theme.css") {
            let css_bytes = archive.read_entry("theme.css")?;
            let css = String::from_utf8(css_bytes).map_err(|e| {
                SkinError::Validation(format!(
                    "theme.css in {skin_id}.wgs is not valid UTF-8: {e}"
                ))
            })?;
            validate_theme_css(&css)?;
            css
        } else {
            String::new()
        };

        let mut frame_urls = HashMap::with_capacity(manifest.states.len());
        for (state_name, state_cfg) in &manifest.states {
            if state_cfg.frames == 0 || state_cfg.frames > 32 {
                return Err(SkinError::Validation(format!(
                    "State '{state_name}' has invalid frame count {} (must be 1..=32)",
                    state_cfg.frames
                )));
            }
            let mut urls = Vec::with_capacity(state_cfg.frames as usize);
            for idx in 0..state_cfg.frames {
                let vpath = resolve_frame_pattern(&state_cfg.pattern, idx);
                let png_bytes = archive.read_entry(&vpath)?;
                validate_frame_bytes(
                    &vpath,
                    &png_bytes,
                    manifest.frame_width,
                    manifest.frame_height,
                )?;
                urls.push(wgs_asset_url(skin_id, &vpath));
            }
            frame_urls.insert(state_name.clone(), urls);
        }

        if manifest
            .persona
            .voice
            .as_deref()
            .map_or("", str::trim)
            .is_empty()
            && archive.has_entry("voice.safetensors")
        {
            manifest.persona.voice = Some(manifest.id.clone());
        }
        manifest.voice_bundled = archive.has_entry("voice.safetensors");
        manifest.expressive_voice_bundled = archive.has_entry("voice/voice_manifest.json");

        Ok(LoadedSkin {
            manifest,
            theme_css,
            frame_urls,
        })
    }

    /// Loads, validates, and returns `skin_id` from its `.wgs` archive.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` is invalid, missing, or fails validation.
    pub fn load_skin(&mut self, skin_id: &str) -> Result<LoadedSkin, SkinError> {
        let archive = self.open_archive(skin_id)?;
        Self::load_from_archive(skin_id, &archive)
    }

    /// Evicts any cached archive for `skin_id`, reloads from disk, and validates it.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` is invalid, missing, or fails validation.
    pub fn reload_skin(&mut self, skin_id: &str) -> Result<LoadedSkin, SkinError> {
        let archive = self.reload_archive(skin_id)?;
        Self::load_from_archive(skin_id, &archive)
    }

    /// Loads lightweight metadata and the first `idle` frame URL for `skin_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` is invalid/missing or fails `idle` frame validation.
    pub fn load_skin_preview(&mut self, skin_id: &str) -> Result<SkinPreview, SkinError> {
        let archive = self.open_archive(skin_id)?;
        let manifest_bytes = archive.read_entry("manifest.json")?;
        let manifest: SkinManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|source| SkinError::ManifestParse {
                context: format!("Failed to parse manifest.json in {skin_id}.wgs"),
                source,
            })?;
        validate_manifest_basics(&manifest)?;

        let idle_cfg = manifest.states.get("idle").ok_or_else(|| {
            SkinError::Validation(format!(
                "Skin '{}' missing required state 'idle'",
                manifest.id
            ))
        })?;
        if idle_cfg.frames == 0 || idle_cfg.frames > 32 {
            return Err(SkinError::Validation(format!(
                "State 'idle' has invalid frame count {} (must be 1..=32)",
                idle_cfg.frames
            )));
        }

        let first_vpath = resolve_frame_pattern(&idle_cfg.pattern, 0);
        let first_bytes = archive.read_entry(&first_vpath)?;
        validate_frame_bytes(
            &first_vpath,
            &first_bytes,
            manifest.frame_width,
            manifest.frame_height,
        )?;

        Ok(SkinPreview {
            id: manifest.id,
            name: manifest.name,
            frame_width: manifest.frame_width,
            frame_height: manifest.frame_height,
            idle_frames: idle_cfg.frames,
            idle_frame_url: wgs_asset_url(skin_id, &first_vpath),
        })
    }

    /// Returns zero-copy-verified `voice.safetensors` bytes for `skin_id`, if bundled.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` cannot be opened or its `voice.safetensors` fails CRC-32.
    pub fn load_skin_voice_bytes(&mut self, skin_id: &str) -> Result<Option<Arc<[u8]>>, SkinError> {
        let archive = self.open_archive(skin_id)?;
        if !archive.has_entry("voice.safetensors") {
            return Ok(None);
        }
        let slice = archive.raw_slice("voice.safetensors")?;
        Ok(Some(Arc::from(slice)))
    }

    /// Loads and SHA-256 verifies the optional expressive voice pack (`voice/*`) for `skin_id`.
    ///
    /// Returns `Ok(None)` when the skin does not bundle `voice/voice_manifest.json`.
    ///
    /// # Errors
    ///
    /// Returns an error if the archive cannot be opened, the voice manifest is malformed,
    /// the required `anchor` entry is missing, or any entry fails size/SHA-256 verification.
    /// `head_b` is optional at the archive layer and validated against `hybrid_mode` by
    /// `LoadedExpressiveVoice::ensure_modes_ready`.
    pub fn load_expressive_voice_pack(
        &mut self,
        skin_id: &str,
    ) -> Result<Option<ExpressiveVoicePackBytes>, SkinError> {
        validate_skin_id(skin_id)?;
        if let Some(cached) = self.expressive_packs.get(skin_id) {
            return Ok(cached.clone());
        }
        let archive = self.open_archive(skin_id)?;
        if !archive.has_entry("voice/voice_manifest.json") {
            self.expressive_packs.insert(skin_id.to_string(), None);
            return Ok(None);
        }
        let manifest_json = archive.read_entry("voice/voice_manifest.json")?;
        let parsed: VoicePackFilesManifest =
            serde_json::from_slice(&manifest_json).map_err(|source| SkinError::ManifestParse {
                context: format!("Failed to parse voice/voice_manifest.json in {skin_id}.wgs"),
                source,
            })?;

        let anchor_meta = parsed.files.get("anchor").ok_or_else(|| {
            SkinError::Validation(format!(
                "{skin_id}.wgs: voice_manifest.json missing required 'anchor' entry"
            ))
        })?;
        let anchor_bytes = read_verified_voice_blob(&archive, skin_id, "anchor", anchor_meta)?;
        let head_b_bytes = match parsed.files.get("head_b") {
            Some(meta) => Some(read_verified_voice_blob(&archive, skin_id, "head_b", meta)?),
            None => None,
        };
        let fallback_18m_bytes = match parsed.fallback_18m.as_ref() {
            Some(meta) => Some(read_verified_voice_blob(
                &archive,
                skin_id,
                "fallback_18m",
                meta,
            )?),
            None => None,
        };

        let pack = ExpressiveVoicePackBytes {
            skin_id: skin_id.to_string(),
            manifest_json,
            anchor_bytes,
            head_b_bytes,
            fallback_18m_bytes,
        };
        self.expressive_packs
            .insert(skin_id.to_string(), Some(pack.clone()));
        Ok(Some(pack))
    }

    /// Lists all unique skin voice names bundled inside discovered `.wgs` archives.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "Retained for skin-voice discovery tests; runtime enumerates expressive + legacy voices via list_skins"
        )
    )]
    #[must_use]
    pub fn discover_all_skin_voices(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for skin_id in self.list_skins() {
            let has_voice = self
                .open_archive(&skin_id)
                .is_ok_and(|arch| arch.has_entry("voice.safetensors"));
            if has_voice && seen.insert(skin_id.to_ascii_lowercase()) {
                out.push(skin_id);
            }
        }
        out.sort_by_key(|a| a.to_ascii_lowercase());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wgs::{
        CODEC_RAW, CODEC_ZSTD, FLAG_HAS_THEME_CSS, FLAG_HAS_VOICE, KIND_CSS, KIND_FRAME,
        KIND_MANIFEST, KIND_SAFETENSORS, WGS_ALIGNMENT, WGS_MAGIC, crc32_ieee,
    };
    use tempfile::TempDir;

    fn adler32(data: &[u8]) -> u32 {
        let mut a = 1u32;
        let mut b = 0u32;
        for &byte in data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn push_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&chunk_type);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(&chunk_type);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32_ieee(&crc_input).to_be_bytes());
    }

    fn make_synthetic_png(width: u32, height: u32, color_type: u8) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.push(8);
        ihdr.push(color_type);
        ihdr.push(0);
        ihdr.push(0);
        ihdr.push(0);
        push_png_chunk(&mut out, *b"IHDR", &ihdr);
        if color_type == 3 {
            push_png_chunk(&mut out, *b"PLTE", &[0, 0, 0, 255, 255, 255]);
            push_png_chunk(&mut out, *b"tRNS", &[0]);
        }
        let bpp = match color_type {
            6 => 4usize,
            3 => 1usize,
            _ => 3usize,
        };
        let row_bytes = 1 + (width as usize) * bpp;
        let raw = vec![0u8; row_bytes * (height as usize)];
        let mut zlib = Vec::with_capacity(raw.len() + 11);
        zlib.push(0x78);
        zlib.push(0x01);
        let len = raw.len() as u16;
        zlib.push(0x01);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw);
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
        push_png_chunk(&mut out, *b"IDAT", &zlib);
        push_png_chunk(&mut out, *b"IEND", &[]);
        out
    }

    fn encode_wgs_entries_and_toc(entries: &[(String, u8, u8, Vec<u8>)]) -> (Vec<u8>, Vec<u8>) {
        let mut out = vec![0u8; WGS_ALIGNMENT as usize];
        let mut toc = Vec::new();
        for (vpath, codec, kind, raw) in entries {
            while !(out.len() as u64).is_multiple_of(WGS_ALIGNMENT) {
                out.push(0);
            }
            let data_offset = out.len() as u64;
            let stored = if *codec == CODEC_ZSTD {
                zstd::bulk::compress(raw, 3).expect("compress")
            } else {
                raw.clone()
            };
            let crc = crc32_ieee(raw);
            out.extend_from_slice(&stored);
            let pb = vpath.as_bytes();
            toc.extend_from_slice(&(pb.len() as u16).to_le_bytes());
            toc.extend_from_slice(pb);
            toc.push(*codec);
            toc.push(*kind);
            toc.extend_from_slice(&0u16.to_le_bytes());
            toc.extend_from_slice(&crc.to_le_bytes());
            toc.extend_from_slice(&data_offset.to_le_bytes());
            toc.extend_from_slice(&(stored.len() as u64).to_le_bytes());
            toc.extend_from_slice(&(raw.len() as u64).to_le_bytes());
        }
        (out, toc)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "test fixture builder configures synthetic WGS archive dimensions and flags"
    )]
    fn write_synthetic_wgs(
        dir: &std::path::Path,
        skin_id: &str,
        frame_w: u32,
        frame_h: u32,
        include_states: &[&str],
        color_type: u8,
        include_voice: bool,
    ) {
        let mut states = HashMap::new();
        let mut entries: Vec<(String, u8, u8, Vec<u8>)> = Vec::new();

        for &st in include_states {
            states.insert(
                st.to_string(),
                SkinStateConfig {
                    frames: 2,
                    loop_anim: st == "idle",
                    next: (st != "idle").then(|| "idle".to_string()),
                    pattern: format!("frames/{st}/{{index:03}}.png"),
                },
            );
            for idx in 0..2 {
                let png = make_synthetic_png(frame_w, frame_h, color_type);
                entries.push((
                    format!("frames/{st}/{idx:03}.png"),
                    CODEC_ZSTD,
                    KIND_FRAME,
                    png,
                ));
            }
        }

        let manifest = SkinManifest {
            schema_version: 2,
            id: skin_id.to_string(),
            name: format!("Synthetic {skin_id}"),
            author: "Test".to_string(),
            frame_width: frame_w,
            frame_height: frame_h,
            fps: 8,
            voice_bundled: include_voice,
            expressive_voice_bundled: false,
            theme_path: Some("theme.css".to_string()),
            states,
            anchors: SkinAnchors {
                mascot_origin: [16, 16],
                bubble_offset: [0, -20],
                chat_offset: [20, 0],
            },
            persona: SkinPersona {
                system_prompt: "You are a helpful test mascot.".to_string(),
                voice: include_voice.then(|| skin_id.to_string()),
                voice_params: None,
            },
            hitbox_rects: Vec::new(),
        };
        let manifest_bytes = serde_json::to_vec_pretty(&manifest).expect("manifest json");
        entries.insert(
            0,
            (
                "manifest.json".to_string(),
                CODEC_RAW,
                KIND_MANIFEST,
                manifest_bytes,
            ),
        );
        entries.insert(
            1,
            (
                "theme.css".to_string(),
                CODEC_RAW,
                KIND_CSS,
                b":root { --gremlin-bg: #111; }".to_vec(),
            ),
        );
        let mut flags = FLAG_HAS_THEME_CSS;
        if include_voice {
            flags |= FLAG_HAS_VOICE;
            entries.insert(
                2,
                (
                    "voice.safetensors".to_string(),
                    CODEC_RAW,
                    KIND_SAFETENSORS,
                    b"synthetic-voice".to_vec(),
                ),
            );
        }

        let mut out = vec![0u8; WGS_ALIGNMENT as usize];
        let mut toc = Vec::new();
        for (vpath, codec, kind, raw) in &entries {
            while !(out.len() as u64).is_multiple_of(WGS_ALIGNMENT) {
                out.push(0);
            }
            let data_offset = out.len() as u64;
            let stored = if *codec == CODEC_ZSTD {
                zstd::bulk::compress(raw, 3).expect("zstd")
            } else {
                raw.clone()
            };
            let crc = crc32_ieee(raw);
            out.extend_from_slice(&stored);
            let pb = vpath.as_bytes();
            toc.extend_from_slice(&(pb.len() as u16).to_le_bytes());
            toc.extend_from_slice(pb);
            toc.push(*codec);
            toc.push(*kind);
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
        out[8..12].copy_from_slice(&flags.to_le_bytes());
        out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        out[16..24].copy_from_slice(&toc_offset.to_le_bytes());
        out[24..32].copy_from_slice(&toc_length.to_le_bytes());

        fs::write(dir.join(format!("{skin_id}.wgs")), out).expect("write wgs");
    }

    #[test]
    fn loads_validates_lists_and_previews_wgs_skins() {
        let dir1 = TempDir::new().expect("tempdir 1");
        let dir2 = TempDir::new().expect("tempdir 2");

        write_synthetic_wgs(dir1.path(), "alpha", 32, 48, REQUIRED_STATES, 6, true);
        write_synthetic_wgs(dir2.path(), "beta", 64, 64, REQUIRED_STATES, 3, false);

        let mut mgr = SkinManager::new(vec![dir1.path().to_path_buf(), dir2.path().to_path_buf()]);
        assert_eq!(
            mgr.list_skins(),
            vec!["alpha".to_string(), "beta".to_string()]
        );

        let loaded = mgr.load_skin("alpha").expect("alpha should load");
        assert_eq!(loaded.manifest.id, "alpha");
        assert_eq!(loaded.frame_urls.len(), REQUIRED_STATES.len());
        assert_eq!(loaded.frame_urls["idle"].len(), 2);

        let beta = mgr.load_skin("beta").expect("beta indexed PNG should load");
        assert_eq!(beta.manifest.frame_width, 64);

        let preview = mgr.load_skin_preview("beta").expect("beta preview");
        assert_eq!(preview.id, "beta");
        assert_eq!(preview.idle_frames, 2);
        assert!(preview.idle_frame_url.contains("/beta/frames/idle/000.png"));

        let voices = mgr.discover_all_skin_voices();
        assert_eq!(voices, vec!["alpha".to_string()]);
        let vbytes = mgr
            .load_skin_voice_bytes("alpha")
            .expect("voice bytes")
            .expect("some voice");
        assert_eq!(&*vbytes, b"synthetic-voice");
    }

    #[test]
    fn rejects_missing_state_bad_color_type_and_traversal() {
        let dir = TempDir::new().expect("tempdir");
        write_synthetic_wgs(dir.path(), "missing_drag", 32, 32, &["idle"], 6, false);
        write_synthetic_wgs(dir.path(), "rgb_only", 32, 32, REQUIRED_STATES, 2, false);

        let mut mgr = SkinManager::new(vec![dir.path().to_path_buf()]);
        assert!(matches!(
            mgr.load_skin("../escape"),
            Err(SkinError::InvalidSkinId(_))
        ));
        assert!(matches!(
            mgr.load_skin("unknown_skin"),
            Err(SkinError::NotFound(_))
        ));
        assert!(matches!(
            mgr.load_skin("missing_drag"),
            Err(SkinError::Validation(_))
        ));
        assert!(matches!(
            mgr.load_skin("rgb_only"),
            Err(SkinError::Validation(_))
        ));
    }

    #[test]
    fn rejects_external_url_in_theme_css() {
        let res = validate_theme_css("body { background: url(https://evil.example/bg.png); }");
        assert!(res.is_err());
    }

    #[test]
    fn loads_and_verifies_expressive_voice_pack_and_rejects_tamper() {
        let dir = TempDir::new().expect("tempdir");
        let anchor = b"synthetic-anchor-weights";
        let head_b = b"synthetic-head-b-weights";

        let write_pack = |name: &str, bad_sha: bool| {
            let png = make_synthetic_png(32, 32, 6);
            let mut entries: Vec<(String, u8, u8, Vec<u8>)> = Vec::new();
            let mut states = serde_json::Map::new();
            for st in REQUIRED_STATES {
                states.insert(
                    (*st).to_string(),
                    serde_json::json!({
                        "frames": 1,
                        "loop": true,
                        "pattern": format!("frames/{st}/{{index:03}}.png"),
                    }),
                );
                entries.push((
                    format!("frames/{st}/000.png"),
                    CODEC_RAW,
                    KIND_FRAME,
                    png.clone(),
                ));
            }
            let manifest = serde_json::json!({
                "schema_version": 2,
                "id": name,
                "name": name,
                "author": "test",
                "frame_width": 32,
                "frame_height": 32,
                "fps": 8,
                "voice_bundled": false,
                "expressive_voice_bundled": true,
                "states": states,
                "anchors": { "mascot_origin": [0, 0], "bubble_offset": [0, 0], "chat_offset": [0, 0] },
                "persona": { "system_prompt": "test" },
            });
            let anchor_sha = if bad_sha {
                "0".repeat(64)
            } else {
                sha256_hex(anchor)
            };
            let mut vm_files = serde_json::Map::new();
            vm_files.insert(
                "anchor".to_string(),
                serde_json::json!({ "filename": "anchor.safetensors", "bytes": anchor.len(), "sha256": anchor_sha }),
            );
            vm_files.insert(
                "head_b".to_string(),
                serde_json::json!({ "filename": "head_b.safetensors", "bytes": head_b.len(), "sha256": sha256_hex(head_b) }),
            );
            let fallback_18m = b"synthetic-18m-refl";
            let fallback_sha = if bad_sha {
                "1".repeat(64)
            } else {
                sha256_hex(fallback_18m)
            };
            let voice_manifest = serde_json::json!({
                "schema_version": 1,
                "inference": {
                    "steer_mode": "bures",
                    "hybrid_mode": "dual-hybrid"
                },
                "files": vm_files,
                "fallback_18m": {
                    "filename": "voice_18m_refl.safetensors",
                    "bytes": fallback_18m.len(),
                    "sha256": fallback_sha
                }
            });
            entries.insert(
                0,
                (
                    "manifest.json".to_string(),
                    CODEC_RAW,
                    KIND_MANIFEST,
                    serde_json::to_vec(&manifest).expect("manifest"),
                ),
            );
            entries.push((
                "voice/voice_manifest.json".to_string(),
                CODEC_ZSTD,
                KIND_MANIFEST,
                serde_json::to_vec(&voice_manifest).expect("vm"),
            ));
            entries.push((
                "voice/anchor.safetensors".to_string(),
                CODEC_RAW,
                KIND_SAFETENSORS,
                anchor.to_vec(),
            ));
            entries.push((
                "voice/head_b.safetensors".to_string(),
                CODEC_RAW,
                KIND_SAFETENSORS,
                head_b.to_vec(),
            ));
            entries.push((
                "voice/voice_18m_refl.safetensors".to_string(),
                CODEC_RAW,
                KIND_SAFETENSORS,
                fallback_18m.to_vec(),
            ));

            let (mut out, toc) = encode_wgs_entries_and_toc(&entries);
            let toc_offset = out.len() as u64;
            let toc_length = toc.len() as u64;
            out.extend_from_slice(&toc);
            out[0..8].copy_from_slice(WGS_MAGIC);
            out[8..12].copy_from_slice(&FLAG_HAS_EXPRESSIVE_VOICE.to_le_bytes());
            out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
            out[16..24].copy_from_slice(&toc_offset.to_le_bytes());
            out[24..32].copy_from_slice(&toc_length.to_le_bytes());
            fs::write(dir.path().join(format!("{name}.wgs")), out).expect("write");
        };

        write_pack("expr_ok", false);
        write_pack("expr_bad", true);

        let mut mgr = SkinManager::new(vec![dir.path().to_path_buf()]);
        let loaded = mgr.load_skin("expr_ok").expect("load expr_ok");
        assert!(loaded.manifest.expressive_voice_bundled);

        let pack = mgr
            .load_expressive_voice_pack("expr_ok")
            .expect("pack read")
            .expect("pack present");
        assert_eq!(&*pack.anchor_bytes, anchor);
        assert_eq!(pack.head_b_bytes.as_deref(), Some(&head_b[..]));
        assert_eq!(
            pack.fallback_18m_bytes.as_deref(),
            Some(&b"synthetic-18m-refl"[..])
        );

        assert!(matches!(
            mgr.load_expressive_voice_pack("expr_bad"),
            Err(SkinError::Validation(_))
        ));
    }

    #[test]
    fn validates_skin_only_fx_slot_and_glitch_bounds() {
        let mut states = HashMap::new();
        for &req in REQUIRED_STATES {
            states.insert(
                req.to_string(),
                SkinStateConfig {
                    frames: 1,
                    loop_anim: false,
                    next: None,
                    pattern: format!("frames/{req}/{{index:03}}.png"),
                },
            );
        }
        let make_manifest = |slot: Option<u8>, glitch: Option<f64>| SkinManifest {
            schema_version: 2,
            id: "cybernetic".to_string(),
            name: "cybernetic".to_string(),
            author: "Test".to_string(),
            frame_width: 64,
            frame_height: 64,
            fps: 8,
            voice_bundled: false,
            expressive_voice_bundled: false,
            theme_path: None,
            states: states.clone(),
            anchors: SkinAnchors {
                mascot_origin: [0, 0],
                bubble_offset: [0, 0],
                chat_offset: [0, 0],
            },
            persona: SkinPersona {
                system_prompt: "test".to_string(),
                voice: None,
                voice_params: Some(SkinVoiceParams {
                    skin_fx_slot: slot,
                    skin_fx_glitch: glitch,
                    ..SkinVoiceParams::default()
                }),
            },
            hitbox_rects: Vec::new(),
        };

        assert!(validate_manifest_basics(&make_manifest(Some(1), Some(0.14))).is_ok());
        assert!(validate_manifest_basics(&make_manifest(Some(2), None)).is_ok());
        assert!(validate_manifest_basics(&make_manifest(None, None)).is_ok());
        assert!(validate_manifest_basics(&make_manifest(Some(0), None)).is_err());
        assert!(validate_manifest_basics(&make_manifest(Some(3), None)).is_err());
        assert!(validate_manifest_basics(&make_manifest(Some(33), None)).is_err());
        assert!(validate_manifest_basics(&make_manifest(Some(1), Some(1.5))).is_err());
        let mut bad_pitch = make_manifest(Some(2), None);
        if let Some(params) = bad_pitch.persona.voice_params.as_mut() {
            params.skin_fx_pitch = Some(1.5);
        }
        assert!(validate_manifest_basics(&bad_pitch).is_err());
    }
}
