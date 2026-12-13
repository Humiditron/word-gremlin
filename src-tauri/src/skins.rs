/*
######################################################
||                                                  ||
||  File:       skins.rs                            ||
||  Abstract:   Hot-reloadable skin manager.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Mascot skin manifest loader and sprite-sheet discovery.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Errors produced when discovering, loading, or validating mascot skins.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SkinError {
    /// Skin identifier contains invalid path traversal characters.
    #[error("Invalid skin id: '{0}'")]
    InvalidSkinId(String),
    /// Requested skin was not found in any configured search directory.
    #[error("Skin '{0}' not found in search directories")]
    NotFound(String),
    /// Filesystem I/O failure while reading or canonicalizing skin files.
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
    /// Skin manifest, sprite PNG, or `theme.css` validation failure.
    #[error("{0}")]
    Validation(String),
}

const REQUIRED_STATES: &[&str] = &[
    "idle", "blink", "sniff", "smug", "thinking", "casting", "fixed", "drag",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinStateConfig {
    pub sheet: String,
    pub frames: u32,
    #[serde(rename = "loop")]
    pub loop_anim: bool,
    pub next: Option<String>,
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
    pub states: HashMap<String, SkinStateConfig>,
    pub anchors: SkinAnchors,
    pub persona: SkinPersona,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadedSkin {
    pub manifest: SkinManifest,
    pub theme_css: String,
    pub sprites_data_urls: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkinPreview {
    pub id: String,
    pub name: String,
    pub frame_width: u32,
    pub frame_height: u32,
    pub idle_frames: u32,
    pub idle_sheet_data_url: String,
}

/// Inspect PNG IHDR header: returns `(width, height, color_type)`.
/// `color_type == 6` is RGBA.
fn parse_png_ihdr(bytes: &[u8]) -> Result<(u32, u32, u8), SkinError> {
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

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 {
            chunk[1] as usize
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            chunk[2] as usize
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 0x3f] as char);
        out.push(TABLE[(n >> 12) & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

/// Reads, validates, and base64-encodes all sprite sheets and theme CSS in `skin_dir`.
///
/// # Errors
///
/// Returns an error if `skin.json` or sprite files are missing/unreadable, dimensions or `fps` are out of bounds,
/// required states are absent, `theme.css` contains disallowed external URLs, or path traversal is detected.
pub fn load_and_validate_skin(skin_dir: &Path) -> Result<LoadedSkin, SkinError> {
    let manifest_path = skin_dir.join("skin.json");
    let raw_manifest = fs::read_to_string(&manifest_path).map_err(|source| SkinError::Io {
        context: format!("Failed to read {}", manifest_path.display()),
        source,
    })?;
    let mut manifest: SkinManifest =
        serde_json::from_str(&raw_manifest).map_err(|source| SkinError::ManifestParse {
            context: format!("Failed to parse {}", manifest_path.display()),
            source,
        })?;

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

    let css_path = skin_dir.join("theme.css");
    let theme_css = if css_path.is_file() {
        let css = fs::read_to_string(&css_path).map_err(|source| SkinError::Io {
            context: format!("Failed to read {}", css_path.display()),
            source,
        })?;
        validate_theme_css(&css)?;
        css
    } else {
        String::new()
    };

    let canon_skin_dir = fs::canonicalize(skin_dir).map_err(|source| SkinError::Io {
        context: format!("Failed to canonicalize {}", skin_dir.display()),
        source,
    })?;

    let mut sprites_data_urls = HashMap::new();
    for (state_name, state_cfg) in &manifest.states {
        if state_cfg.frames == 0 || state_cfg.frames > 32 {
            return Err(SkinError::Validation(format!(
                "State '{state_name}' has invalid frame count {} (must be 1..=32)",
                state_cfg.frames
            )));
        }
        if state_cfg.sheet.contains("..")
            || state_cfg.sheet.starts_with('/')
            || state_cfg.sheet.contains(':')
        {
            return Err(SkinError::Validation(format!(
                "State '{state_name}' sheet path '{}' contains invalid traversal",
                state_cfg.sheet
            )));
        }

        let sprite_path = canon_skin_dir.join(&state_cfg.sheet);
        let canon_sprite = fs::canonicalize(&sprite_path).map_err(|source| SkinError::Io {
            context: format!(
                "Missing sprite for state '{state_name}' at {}",
                sprite_path.display()
            ),
            source,
        })?;
        if !canon_sprite.starts_with(&canon_skin_dir) {
            return Err(SkinError::Validation(format!(
                "Sprite path for state '{state_name}' escapes skin directory"
            )));
        }

        let bytes = fs::read(&canon_sprite).map_err(|source| SkinError::Io {
            context: format!("Failed to read {}", canon_sprite.display()),
            source,
        })?;
        let (w, h, color_type) = parse_png_ihdr(&bytes)?;

        if color_type != 6 {
            return Err(SkinError::Validation(format!(
                "Sprite {} must use RGBA (color_type=6), got {color_type}",
                canon_sprite.display()
            )));
        }
        let expected_w = manifest.frame_width * state_cfg.frames;
        if w != expected_w || h != manifest.frame_height {
            return Err(SkinError::Validation(format!(
                "Sprite {} dimensions {}x{} do not match expected {}x{}",
                canon_sprite.display(),
                w,
                h,
                expected_w,
                manifest.frame_height
            )));
        }

        let data_url = format!("data:image/png;base64,{}", encode_base64(&bytes));
        sprites_data_urls.insert(state_name.clone(), data_url);
    }

    if manifest
        .persona
        .voice
        .as_deref()
        .map_or("", str::trim)
        .is_empty()
    {
        let local_voices = discover_voice_files_in_dir(skin_dir);
        if let Some((preferred, _)) = local_voices
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&manifest.id))
            .or_else(|| local_voices.first())
        {
            manifest.persona.voice = Some(preferred.clone());
        }
    }

    Ok(LoadedSkin {
        manifest,
        theme_css,
        sprites_data_urls,
    })
}

fn discover_voice_files_in_dir(skin_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let voice_dir = skin_dir.join("voice");
    if voice_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&voice_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"))
                {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        let name = stem.trim().to_string();
                        if !name.is_empty() {
                            found.push((name, p));
                        }
                    }
                }
            }
        }
    }
    let single = skin_dir.join("voice.safetensors");
    if single.is_file() {
        if let Some(stem) = skin_dir.file_name().and_then(|s| s.to_str()) {
            let name = stem.trim().to_string();
            if !name.is_empty() && !found.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                found.push((name, single));
            }
        }
    }
    found.sort_by_key(|a| a.0.to_ascii_lowercase());
    found
}

pub struct SkinManager {
    search_dirs: Vec<PathBuf>,
}

impl SkinManager {
    /// Creates a [`SkinManager`] searching `search_dirs` in priority order.
    #[must_use]
    pub const fn new(search_dirs: Vec<PathBuf>) -> Self {
        Self { search_dirs }
    }

    /// Lists all unique skin directory names containing a `skin.json` across search directories.
    #[must_use]
    pub fn list_skins(&self) -> Vec<String> {
        let mut ids = Vec::new();
        for dir in &self.search_dirs {
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_dir() && p.join("skin.json").is_file() {
                        if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                            if !ids.contains(&name.to_string()) {
                                ids.push(name.to_string());
                            }
                        }
                    }
                }
            }
        }
        ids.sort();
        ids
    }

    /// Loads and validates `skin_id` from the first matching search directory.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` contains path traversal characters, is not found, or fails validation.
    pub fn load_skin(&self, skin_id: &str) -> Result<LoadedSkin, SkinError> {
        if skin_id.contains("..") || skin_id.contains('/') || skin_id.contains('\\') {
            return Err(SkinError::InvalidSkinId(skin_id.to_string()));
        }
        for dir in &self.search_dirs {
            let candidate = dir.join(skin_id);
            if candidate.is_dir() && candidate.join("skin.json").is_file() {
                return load_and_validate_skin(&candidate);
            }
        }
        Err(SkinError::NotFound(skin_id.to_string()))
    }

    /// Discovers custom `.safetensors` voice files bundled inside `skin_id`.
    #[must_use]
    pub fn discover_skin_voice_files(&self, skin_id: &str) -> Vec<(String, PathBuf)> {
        if skin_id.contains("..") || skin_id.contains('/') || skin_id.contains('\\') {
            return Vec::new();
        }
        for dir in &self.search_dirs {
            let candidate = dir.join(skin_id);
            if candidate.is_dir() && candidate.join("skin.json").is_file() {
                return discover_voice_files_in_dir(&candidate);
            }
        }
        Vec::new()
    }

    /// Discovers and deduplicates custom `.safetensors` voice files across all installed skins.
    #[must_use]
    pub fn discover_all_skin_voices(&self) -> Vec<(String, PathBuf)> {
        let mut all = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for skin_id in self.list_skins() {
            for (name, path) in self.discover_skin_voice_files(&skin_id) {
                if seen.insert(name.to_ascii_lowercase()) {
                    all.push((name, path));
                }
            }
        }
        all
    }

    /// Loads lightweight manifest metadata and the `idle` sprite sheet preview for `skin_id`.
    ///
    /// # Errors
    ///
    /// Returns an error if `skin_id` is invalid or missing, or if the `idle` sprite sheet fails validation.
    pub fn load_skin_preview(&self, skin_id: &str) -> Result<SkinPreview, SkinError> {
        if skin_id.contains("..") || skin_id.contains('/') || skin_id.contains('\\') {
            return Err(SkinError::InvalidSkinId(skin_id.to_string()));
        }
        for dir in &self.search_dirs {
            let skin_dir = dir.join(skin_id);
            let manifest_path = skin_dir.join("skin.json");
            if !(skin_dir.is_dir() && manifest_path.is_file()) {
                continue;
            }
            let raw_manifest =
                fs::read_to_string(&manifest_path).map_err(|source| SkinError::Io {
                    context: format!("Failed to read {}", manifest_path.display()),
                    source,
                })?;
            let manifest: SkinManifest =
                serde_json::from_str(&raw_manifest).map_err(|source| SkinError::ManifestParse {
                    context: format!("Failed to parse {}", manifest_path.display()),
                    source,
                })?;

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
            if idle_cfg.sheet.contains("..")
                || idle_cfg.sheet.starts_with('/')
                || idle_cfg.sheet.contains(':')
            {
                return Err(SkinError::Validation(format!(
                    "State 'idle' sheet path '{}' contains invalid traversal",
                    idle_cfg.sheet
                )));
            }

            let canon_skin_dir = fs::canonicalize(&skin_dir).map_err(|source| SkinError::Io {
                context: format!("Failed to canonicalize {}", skin_dir.display()),
                source,
            })?;
            let sprite_path = canon_skin_dir.join(&idle_cfg.sheet);
            let canon_sprite = fs::canonicalize(&sprite_path).map_err(|source| SkinError::Io {
                context: format!(
                    "Missing idle sprite for skin '{}' at {}",
                    manifest.id,
                    sprite_path.display()
                ),
                source,
            })?;
            if !canon_sprite.starts_with(&canon_skin_dir) {
                return Err(SkinError::Validation(
                    "Sprite path for state 'idle' escapes skin directory".to_string(),
                ));
            }

            let bytes = fs::read(&canon_sprite).map_err(|source| SkinError::Io {
                context: format!("Failed to read {}", canon_sprite.display()),
                source,
            })?;
            let (w, h, color_type) = parse_png_ihdr(&bytes)?;
            if color_type != 6 {
                return Err(SkinError::Validation(format!(
                    "Sprite {} must use RGBA (color_type=6), got {color_type}",
                    canon_sprite.display()
                )));
            }
            let expected_w = manifest.frame_width * idle_cfg.frames;
            if w != expected_w || h != manifest.frame_height {
                return Err(SkinError::Validation(format!(
                    "Sprite {} dimensions {}x{} do not match expected {}x{}",
                    canon_sprite.display(),
                    w,
                    h,
                    expected_w,
                    manifest.frame_height
                )));
            }

            return Ok(SkinPreview {
                id: manifest.id,
                name: manifest.name,
                frame_width: manifest.frame_width,
                frame_height: manifest.frame_height,
                idle_frames: idle_cfg.frames,
                idle_sheet_data_url: format!("data:image/png;base64,{}", encode_base64(&bytes)),
            });
        }
        Err(SkinError::NotFound(skin_id.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn crc32_ieee(data: &[u8]) -> u32 {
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
        ihdr.push(8); // bit depth
        ihdr.push(color_type);
        ihdr.push(0); // compression
        ihdr.push(0); // filter
        ihdr.push(0); // interlace
        push_png_chunk(&mut out, *b"IHDR", &ihdr);

        let bpp = if color_type == 6 { 4usize } else { 3usize };
        let row_bytes = 1 + (width as usize) * bpp;
        let raw = vec![0u8; row_bytes * (height as usize)];
        let mut zlib = Vec::with_capacity(raw.len() + 11);
        zlib.push(0x78);
        zlib.push(0x01);
        let len = raw.len() as u16;
        zlib.push(0x01); // final stored block
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw);
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
        push_png_chunk(&mut out, *b"IDAT", &zlib);
        push_png_chunk(&mut out, *b"IEND", &[]);
        out
    }

    fn write_synthetic_skin(
        root: &Path,
        skin_id: &str,
        frame_w: u32,
        frame_h: u32,
        include_states: &[&str],
        voice_file: Option<&str>,
    ) {
        let skin_dir = root.join(skin_id);
        fs::create_dir_all(&skin_dir).expect("mkdir skin_dir");

        let mut states = HashMap::new();
        for &st in include_states {
            let sheet_name = format!("{st}.png");
            let png = make_synthetic_png(frame_w * 2, frame_h, 6);
            fs::write(skin_dir.join(&sheet_name), png).expect("write png");
            states.insert(
                st.to_string(),
                SkinStateConfig {
                    sheet: sheet_name,
                    frames: 2,
                    loop_anim: st == "idle",
                    next: (st != "idle").then(|| "idle".to_string()),
                },
            );
        }

        let voice_name = voice_file.map(|vf| {
            Path::new(vf)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(skin_id)
                .to_string()
        });
        if let Some(vf) = voice_file {
            let voice_dir = skin_dir.join("voice");
            fs::create_dir_all(&voice_dir).expect("mkdir voice_dir");
            fs::write(voice_dir.join(vf), b"synthetic-voice").expect("write voice");
        }

        let manifest = SkinManifest {
            schema_version: 1,
            id: skin_id.to_string(),
            name: format!("Synthetic {skin_id}"),
            author: "Test".to_string(),
            frame_width: frame_w,
            frame_height: frame_h,
            fps: 8,
            states,
            anchors: SkinAnchors {
                mascot_origin: [16, 16],
                bubble_offset: [0, -20],
                chat_offset: [20, 0],
            },
            persona: SkinPersona {
                system_prompt: "You are a helpful test mascot.".to_string(),
                voice: voice_name,
                voice_params: None,
            },
        };
        fs::write(
            skin_dir.join("skin.json"),
            serde_json::to_string_pretty(&manifest).expect("serialize manifest"),
        )
        .expect("write skin.json");
        fs::write(skin_dir.join("theme.css"), ":root { --gremlin-bg: #111; }")
            .expect("write theme.css");
    }

    #[test]
    fn loads_validates_lists_and_previews_synthetic_skins() {
        let dir1 = TempDir::new().expect("tempdir 1");
        let dir2 = TempDir::new().expect("tempdir 2");

        write_synthetic_skin(
            dir1.path(),
            "alpha",
            32,
            48,
            REQUIRED_STATES,
            Some("alpha.safetensors"),
        );
        write_synthetic_skin(dir2.path(), "beta", 64, 64, REQUIRED_STATES, None);

        let mgr = SkinManager::new(vec![dir1.path().to_path_buf(), dir2.path().to_path_buf()]);
        let skins = mgr.list_skins();
        assert_eq!(skins, vec!["alpha".to_string(), "beta".to_string()]);

        let loaded = mgr.load_skin("alpha").expect("alpha should load");
        assert_eq!(loaded.manifest.id, "alpha");
        assert_eq!(loaded.sprites_data_urls.len(), REQUIRED_STATES.len());
        assert!(loaded.sprites_data_urls["idle"].starts_with("data:image/png;base64,"));

        let preview = mgr.load_skin_preview("beta").expect("beta preview");
        assert_eq!(preview.id, "beta");
        assert_eq!(preview.idle_frames, 2);
        assert!(preview
            .idle_sheet_data_url
            .starts_with("data:image/png;base64,"));

        let voices = mgr.discover_all_skin_voices();
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].0, "alpha");
    }

    #[test]
    fn rejects_missing_state_bad_dimensions_non_rgba_and_traversal() {
        let dir = TempDir::new().expect("tempdir");
        write_synthetic_skin(dir.path(), "missing_drag", 32, 32, &["idle"], None);

        write_synthetic_skin(dir.path(), "bad_dim", 32, 32, REQUIRED_STATES, None);
        fs::write(
            dir.path().join("bad_dim").join("idle.png"),
            make_synthetic_png(31, 32, 6),
        )
        .expect("overwrite bad_dim idle");

        write_synthetic_skin(dir.path(), "rgb_only", 32, 32, REQUIRED_STATES, None);
        fs::write(
            dir.path().join("rgb_only").join("idle.png"),
            make_synthetic_png(64, 32, 2),
        )
        .expect("overwrite rgb_only idle");

        let mgr = SkinManager::new(vec![dir.path().to_path_buf()]);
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
            mgr.load_skin("bad_dim"),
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
}
