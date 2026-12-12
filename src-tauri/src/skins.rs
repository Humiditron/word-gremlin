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
fn parse_png_ihdr(bytes: &[u8]) -> Result<(u32, u32, u8), String> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || &bytes[0..8] != PNG_SIG {
        return Err("Invalid PNG signature".to_string());
    }
    if &bytes[12..16] != b"IHDR" {
        return Err("Missing PNG IHDR chunk".to_string());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let color_type = bytes[25];
    Ok((width, height, color_type))
}

fn validate_theme_css(css: &str) -> Result<(), String> {
    let lower = css.to_ascii_lowercase();
    for forbidden in ["http://", "https://", "//", "<script", "javascript:"] {
        if lower.contains(forbidden) {
            return Err(format!(
                "theme.css contains forbidden external/script reference: '{forbidden}'"
            ));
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

pub fn load_and_validate_skin(skin_dir: &Path) -> Result<LoadedSkin, String> {
    let manifest_path = skin_dir.join("skin.json");
    let raw_manifest = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("Failed to read {}: {e}", manifest_path.display()))?;
    let mut manifest: SkinManifest = serde_json::from_str(&raw_manifest)
        .map_err(|e| format!("Failed to parse {}: {e}", manifest_path.display()))?;

    if !(32..=2048).contains(&manifest.frame_width) || !(32..=2048).contains(&manifest.frame_height)
    {
        return Err(format!(
            "Skin frame dimensions {}x{} outside allowed range 32..=2048",
            manifest.frame_width, manifest.frame_height
        ));
    }
    if manifest.fps == 0 || manifest.fps > 60 {
        return Err(format!("Skin fps {} must be in 1..=60", manifest.fps));
    }

    for req in REQUIRED_STATES {
        if !manifest.states.contains_key(*req) {
            return Err(format!(
                "Skin '{}' missing required state '{req}'",
                manifest.id
            ));
        }
    }

    let css_path = skin_dir.join("theme.css");
    let theme_css = if css_path.is_file() {
        let css = fs::read_to_string(&css_path)
            .map_err(|e| format!("Failed to read {}: {e}", css_path.display()))?;
        validate_theme_css(&css)?;
        css
    } else {
        String::new()
    };

    let canon_skin_dir = fs::canonicalize(skin_dir)
        .map_err(|e| format!("Failed to canonicalize {}: {e}", skin_dir.display()))?;

    let mut sprites_data_urls = HashMap::new();
    for (state_name, state_cfg) in &manifest.states {
        if state_cfg.frames == 0 || state_cfg.frames > 32 {
            return Err(format!(
                "State '{state_name}' has invalid frame count {} (must be 1..=32)",
                state_cfg.frames
            ));
        }
        if state_cfg.sheet.contains("..")
            || state_cfg.sheet.starts_with('/')
            || state_cfg.sheet.contains(':')
        {
            return Err(format!(
                "State '{state_name}' sheet path '{}' contains invalid traversal",
                state_cfg.sheet
            ));
        }

        let sprite_path = canon_skin_dir.join(&state_cfg.sheet);
        let canon_sprite = fs::canonicalize(&sprite_path).map_err(|e| {
            format!(
                "Missing sprite for state '{state_name}' at {}: {e}",
                sprite_path.display()
            )
        })?;
        if !canon_sprite.starts_with(&canon_skin_dir) {
            return Err(format!(
                "Sprite path for state '{state_name}' escapes skin directory"
            ));
        }

        let bytes = fs::read(&canon_sprite)
            .map_err(|e| format!("Failed to read {}: {e}", canon_sprite.display()))?;
        let (w, h, color_type) = parse_png_ihdr(&bytes)
            .map_err(|e| format!("Invalid PNG in {}: {e}", canon_sprite.display()))?;

        if color_type != 6 {
            return Err(format!(
                "Sprite {} must use RGBA (color_type=6), got {color_type}",
                canon_sprite.display()
            ));
        }
        let expected_w = manifest.frame_width * state_cfg.frames;
        if w != expected_w || h != manifest.frame_height {
            return Err(format!(
                "Sprite {} dimensions {}x{} do not match expected {}x{}",
                canon_sprite.display(),
                w,
                h,
                expected_w,
                manifest.frame_height
            ));
        }

        let data_url = format!("data:image/png;base64,{}", encode_base64(&bytes));
        sprites_data_urls.insert(state_name.clone(), data_url);
    }

    if manifest
        .persona
        .voice
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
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
                        .map(|e| e.eq_ignore_ascii_case("safetensors"))
                        .unwrap_or(false)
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
    pub fn new(search_dirs: Vec<PathBuf>) -> Self {
        Self { search_dirs }
    }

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

    pub fn load_skin(&self, skin_id: &str) -> Result<LoadedSkin, String> {
        if skin_id.contains("..") || skin_id.contains('/') || skin_id.contains('\\') {
            return Err(format!("Invalid skin id: '{skin_id}'"));
        }
        for dir in &self.search_dirs {
            let candidate = dir.join(skin_id);
            if candidate.is_dir() && candidate.join("skin.json").is_file() {
                return load_and_validate_skin(&candidate);
            }
        }
        Err(format!("Skin '{skin_id}' not found in search directories"))
    }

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

    pub fn load_skin_preview(&self, skin_id: &str) -> Result<SkinPreview, String> {
        if skin_id.contains("..") || skin_id.contains('/') || skin_id.contains('\\') {
            return Err(format!("Invalid skin id: '{skin_id}'"));
        }
        for dir in &self.search_dirs {
            let skin_dir = dir.join(skin_id);
            let manifest_path = skin_dir.join("skin.json");
            if !(skin_dir.is_dir() && manifest_path.is_file()) {
                continue;
            }
            let raw_manifest = fs::read_to_string(&manifest_path)
                .map_err(|e| format!("Failed to read {}: {e}", manifest_path.display()))?;
            let manifest: SkinManifest = serde_json::from_str(&raw_manifest)
                .map_err(|e| format!("Failed to parse {}: {e}", manifest_path.display()))?;

            let idle_cfg = manifest
                .states
                .get("idle")
                .ok_or_else(|| format!("Skin '{}' missing required state 'idle'", manifest.id))?;
            if idle_cfg.frames == 0 || idle_cfg.frames > 32 {
                return Err(format!(
                    "State 'idle' has invalid frame count {} (must be 1..=32)",
                    idle_cfg.frames
                ));
            }
            if idle_cfg.sheet.contains("..")
                || idle_cfg.sheet.starts_with('/')
                || idle_cfg.sheet.contains(':')
            {
                return Err(format!(
                    "State 'idle' sheet path '{}' contains invalid traversal",
                    idle_cfg.sheet
                ));
            }

            let canon_skin_dir = fs::canonicalize(&skin_dir)
                .map_err(|e| format!("Failed to canonicalize {}: {e}", skin_dir.display()))?;
            let sprite_path = canon_skin_dir.join(&idle_cfg.sheet);
            let canon_sprite = fs::canonicalize(&sprite_path).map_err(|e| {
                format!(
                    "Missing idle sprite for skin '{}' at {}: {e}",
                    manifest.id,
                    sprite_path.display()
                )
            })?;
            if !canon_sprite.starts_with(&canon_skin_dir) {
                return Err("Sprite path for state 'idle' escapes skin directory".to_string());
            }

            let bytes = fs::read(&canon_sprite)
                .map_err(|e| format!("Failed to read {}: {e}", canon_sprite.display()))?;
            let (w, h, color_type) = parse_png_ihdr(&bytes)
                .map_err(|e| format!("Invalid PNG in {}: {e}", canon_sprite.display()))?;
            if color_type != 6 {
                return Err(format!(
                    "Sprite {} must use RGBA (color_type=6), got {color_type}",
                    canon_sprite.display()
                ));
            }
            let expected_w = manifest.frame_width * idle_cfg.frames;
            if w != expected_w || h != manifest.frame_height {
                return Err(format!(
                    "Sprite {} dimensions {}x{} do not match expected {}x{}",
                    canon_sprite.display(),
                    w,
                    h,
                    expected_w,
                    manifest.frame_height
                ));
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
        Err(format!("Skin '{skin_id}' not found in search directories"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::resolve_skins_dirs;

    #[test]
    fn loads_and_validates_gremlin_skin() {
        let mgr = SkinManager::new(resolve_skins_dirs());
        let skins = mgr.list_skins();
        assert!(skins.contains(&"gremlin".to_string()));

        let loaded = mgr
            .load_skin("gremlin")
            .expect("gremlin skin should validate cleanly");
        assert_eq!(loaded.manifest.id, "gremlin");
        assert_eq!(loaded.manifest.frame_width, 736);
        assert_eq!(loaded.manifest.frame_height, 1080);
        assert_eq!(loaded.sprites_data_urls.len(), 8);
        assert!(loaded.sprites_data_urls["idle"].starts_with("data:image/png;base64,"));
    }

    #[test]
    fn loads_and_validates_kitty_skin() {
        let mgr = SkinManager::new(resolve_skins_dirs());
        let skins = mgr.list_skins();
        assert!(skins.contains(&"kitty".to_string()));

        let kitty = mgr
            .load_skin("kitty")
            .expect("kitty skin should validate cleanly");
        assert_eq!(kitty.manifest.id, "kitty");
        assert_eq!(kitty.manifest.frame_width, 512);
        assert_eq!(kitty.manifest.frame_height, 600);
        assert_eq!(kitty.sprites_data_urls.len(), 8);
        assert!(kitty.sprites_data_urls["idle"].starts_with("data:image/png;base64,"));
    }

    #[test]
    fn loads_and_validates_sour_cherry_skin() {
        let mgr = SkinManager::new(resolve_skins_dirs());
        let skins = mgr.list_skins();
        assert!(skins.contains(&"sourCherry".to_string()));

        let sour_cherry = mgr
            .load_skin("sourCherry")
            .expect("sourCherry skin should validate cleanly");
        assert_eq!(sour_cherry.manifest.id, "sourCherry");
        assert_eq!(sour_cherry.manifest.frame_width, 574);
        assert_eq!(sour_cherry.manifest.frame_height, 1024);
        assert_eq!(sour_cherry.sprites_data_urls.len(), 8);
        assert!(sour_cherry.sprites_data_urls["idle"].starts_with("data:image/png;base64,"));
    }

    #[test]
    fn loads_and_validates_cybernetic_skin() {
        let mgr = SkinManager::new(resolve_skins_dirs());
        let skins = mgr.list_skins();
        assert!(skins.contains(&"cybernetic".to_string()));

        let cyber = mgr
            .load_skin("cybernetic")
            .expect("cybernetic skin should validate cleanly");
        assert_eq!(cyber.manifest.id, "cybernetic");
        assert_eq!(cyber.manifest.frame_width, 574);
        assert_eq!(cyber.manifest.frame_height, 1024);
        assert_eq!(cyber.sprites_data_urls.len(), 8);
        assert!(cyber.sprites_data_urls["idle"].starts_with("data:image/png;base64,"));
    }

    #[test]
    fn loads_skin_preview_for_all_skins() {
        let mgr = SkinManager::new(resolve_skins_dirs());
        for skin_id in ["gremlin", "kitty", "sourCherry", "cybernetic"] {
            let preview = mgr
                .load_skin_preview(skin_id)
                .unwrap_or_else(|e| panic!("preview for '{skin_id}' should load cleanly: {e}"));
            assert_eq!(preview.id, skin_id);
            assert!(preview.idle_frames >= 1);
            assert!(preview
                .idle_sheet_data_url
                .starts_with("data:image/png;base64,"));
        }
    }

    #[test]
    fn rejects_external_url_in_theme_css() {
        let res = validate_theme_css("body { background: url(https://evil.example/bg.png); }");
        assert!(res.is_err());
    }

    #[test]
    fn optional_skin_voices_load_cleanly() {
        let mgr = SkinManager::new(resolve_skins_dirs());
        let discovered = mgr.discover_all_skin_voices();
        let gremlin = mgr.load_skin("gremlin").expect("gremlin should load");
        if discovered.iter().any(|(name, _)| name == "gremlin") {
            assert_eq!(gremlin.manifest.persona.voice.as_deref(), Some("gremlin"));
        } else {
            assert!(gremlin.manifest.persona.voice.is_none());
        }

        let cyber = mgr.load_skin("cybernetic").expect("cybernetic should load");
        if discovered.iter().any(|(name, _)| name == "cybernetic") {
            assert_eq!(cyber.manifest.persona.voice.as_deref(), Some("cybernetic"));
        }
    }
}
