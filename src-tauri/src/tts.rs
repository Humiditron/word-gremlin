use crate::config::{resolve_data_dir, TtsConfig};
use base64::Engine as _;
use ptts::checkpoint::{Checkpoint, ResolveOptions};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions, Synth};
use ptts::voice_catalog::{VoiceCatalog, DEFAULT_VOICE_CATALOG};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsVoiceOption {
    pub name: String,
    pub language: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TtsStatus {
    pub enabled: bool,
    pub auto_speak: bool,
    pub loaded: bool,
    pub model: String,
    pub quant: String,
    pub active_skin: String,
    pub skin_default_voice: Option<String>,
    pub voice: String,
    pub effective_voice: String,
    pub voices: Vec<TtsVoiceOption>,
    pub error: Option<String>,
}

struct LoadedTts {
    cache_key: (String, String, String),
    synth: Synth,
    catalog: Option<VoiceCatalog>,
    voices: Vec<TtsVoiceOption>,
}

pub struct TtsSupervisor {
    state: Mutex<Option<LoadedTts>>,
}

pub fn discover_custom_voices(extra_voices: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    let mut merged = Vec::new();
    let mut seen = HashSet::new();

    for (name, path) in extra_voices {
        let clean = name.trim();
        if !clean.is_empty() && path.is_file() && seen.insert(clean.to_ascii_lowercase()) {
            merged.push((clean.to_string(), path.clone()));
        }
    }

    let global_dir = resolve_data_dir().join("voices");
    if global_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&global_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("safetensors"))
                        .unwrap_or(false)
                {
                    if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                        let clean = stem.trim();
                        if !clean.is_empty() && seen.insert(clean.to_ascii_lowercase()) {
                            merged.push((clean.to_string(), p));
                        }
                    }
                }
            }
        }
    }

    merged.sort_by(|a, b| a.0.to_ascii_lowercase().cmp(&b.0.to_ascii_lowercase()));
    merged
}

impl TtsSupervisor {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(None),
        }
    }

    pub fn status(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        custom_voices: &[(String, PathBuf)],
    ) -> TtsStatus {
        let override_voice = cfg
            .skin_voices
            .get(active_skin)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let effective_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let skin_default = skin_default_voice
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let custom = discover_custom_voices(custom_voices);

        let Ok(guard) = self.state.lock() else {
            return TtsStatus {
                enabled: cfg.enabled,
                auto_speak: cfg.auto_speak,
                loaded: false,
                model: cfg.model.clone(),
                quant: cfg.quant.clone(),
                active_skin: active_skin.to_string(),
                skin_default_voice: skin_default,
                voice: override_voice,
                effective_voice,
                voices: Vec::new(),
                error: Some("TTS state lock poisoned".to_string()),
            };
        };
        let (loaded, voices) = match guard.as_ref() {
            Some(l) if l.cache_key == cache_key_for(cfg) => {
                (true, merge_custom_into_options(&l.voices, &custom))
            }
            _ => (
                false,
                custom
                    .iter()
                    .map(|(name, _)| TtsVoiceOption {
                        name: name.clone(),
                        language: "custom".to_string(),
                        description: "Custom voice (.safetensors)".to_string(),
                    })
                    .collect(),
            ),
        };
        TtsStatus {
            enabled: cfg.enabled,
            auto_speak: cfg.auto_speak,
            loaded,
            model: cfg.model.clone(),
            quant: cfg.quant.clone(),
            active_skin: active_skin.to_string(),
            skin_default_voice: skin_default,
            voice: override_voice,
            effective_voice,
            voices,
            error: None,
        }
    }

    pub fn warmup(
        &self,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        custom_voices: &[(String, PathBuf)],
    ) -> Result<TtsStatus, String> {
        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "TTS state lock poisoned".to_string())?;
        ensure_loaded(&mut guard, cfg, &custom)?;
        let voices = guard
            .as_ref()
            .map(|l| merge_custom_into_options(&l.voices, &custom))
            .unwrap_or_default();
        let override_voice = cfg
            .skin_voices
            .get(active_skin)
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let effective_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let skin_default = skin_default_voice
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(TtsStatus {
            enabled: cfg.enabled,
            auto_speak: cfg.auto_speak,
            loaded: true,
            model: cfg.model.clone(),
            quant: cfg.quant.clone(),
            active_skin: active_skin.to_string(),
            skin_default_voice: skin_default,
            voice: override_voice,
            effective_voice,
            voices,
            error: None,
        })
    }

    pub fn speak_wav_base64(
        &self,
        text: &str,
        cfg: &TtsConfig,
        active_skin: &str,
        skin_default_voice: Option<&str>,
        custom_voices: &[(String, PathBuf)],
    ) -> Result<String, String> {
        if !cfg.enabled {
            return Err("TTS is disabled in Settings -> Voice & TTS".to_string());
        }
        let clean = text.trim();
        if clean.is_empty() {
            return Err("Nothing to speak".to_string());
        }

        let custom = discover_custom_voices(custom_voices);
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "TTS state lock poisoned".to_string())?;
        ensure_loaded(&mut guard, cfg, &custom)?;

        let loaded = guard
            .as_mut()
            .ok_or_else(|| "TTS engine failed to remain loaded".to_string())?;

        register_custom_voices(&mut loaded.synth, &custom);

        let target_voice = cfg.resolve_voice(active_skin, skin_default_voice);
        let t0 = std::time::Instant::now();
        let pcm = if !target_voice.is_empty() {
            let resolved_voice = if let Some((custom_name, custom_path)) = custom
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&target_voice))
            {
                if !loaded
                    .synth
                    .voices()
                    .iter()
                    .any(|v| v.eq_ignore_ascii_case(custom_name))
                {
                    loaded
                        .synth
                        .add_voice_file(custom_name, custom_path)
                        .map_err(|e| {
                            format!(
                                "Failed to load custom voice '{}' from {}: {e}",
                                custom_name,
                                custom_path.display()
                            )
                        })?;
                }
                custom_name.clone()
            } else if let Some(ref catalog) = loaded.catalog {
                catalog
                    .register(&mut loaded.synth, &target_voice)
                    .map_err(|e| format!("Failed to register voice '{target_voice}': {e}"))?
            } else {
                target_voice
            };
            let opts = SpeechOptions::default().voice(&resolved_voice);
            loaded
                .synth
                .say_with(clean, &opts)
                .map_err(|e| format!("Phonon TTS synthesis failed: {e}"))?
        } else {
            loaded
                .synth
                .say(clean)
                .map_err(|e| format!("Phonon TTS synthesis failed: {e}"))?
        };

        let sample_rate = loaded.synth.sample_rate();
        let audio_secs = pcm.len() as f32 / sample_rate.max(1) as f32;
        eprintln!(
            "[TTS] synthesized {:.2}s audio in {}ms",
            audio_secs,
            t0.elapsed().as_millis()
        );
        let wav = encode_pcm_f32_to_wav(&pcm, sample_rate)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(wav))
    }
}

fn cache_key_for(cfg: &TtsConfig) -> (String, String, String) {
    (
        cfg.model.trim().to_string(),
        cfg.quant.trim().to_ascii_lowercase(),
        cfg.lang.trim().to_ascii_lowercase(),
    )
}

fn parse_quant(raw: &str) -> Result<Quant, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "q8" | "q8_0" => Ok(Quant::Q80),
        "f32" => Ok(Quant::F32),
        "q8_1" => Ok(Quant::Q81),
        "q8k" => Ok(Quant::Q8k),
        "q6k" => Ok(Quant::Q6k),
        "q5" | "q5_0" => Ok(Quant::Q50),
        "q5_1" => Ok(Quant::Q51),
        "q5k" => Ok(Quant::Q5k),
        "q4" | "q4_0" => Ok(Quant::Q40),
        "q4_1" => Ok(Quant::Q41),
        "q4k" => Ok(Quant::Q4k),
        other => Err(format!(
            "Invalid tts.quant '{other}' (expected f32, q8_0, q8_1, q8k, q6k, q5_0, q5_1, q5k, q4_0, q4_1, q4k)"
        )),
    }
}

fn parse_lang(raw: &str) -> Lang {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fr" => Lang::Fr,
        "de" => Lang::De,
        "es" => Lang::Es,
        "pt" => Lang::Pt,
        _ => Lang::En,
    }
}

fn register_custom_voices(synth: &mut Synth, custom: &[(String, PathBuf)]) {
    let existing: HashSet<String> = synth
        .voices()
        .into_iter()
        .map(|v| v.to_ascii_lowercase())
        .collect();
    for (name, path) in custom {
        if existing.contains(&name.to_ascii_lowercase()) {
            continue;
        }
        if let Err(e) = synth.add_voice_file(name, path) {
            eprintln!(
                "[TTS] warning: failed to register custom voice '{}' ({}): {e}",
                name,
                path.display()
            );
        }
    }
}

fn merge_custom_into_options(
    base: &[TtsVoiceOption],
    custom: &[(String, PathBuf)],
) -> Vec<TtsVoiceOption> {
    let mut out = Vec::with_capacity(custom.len() + base.len());
    let mut seen = HashSet::new();
    for (name, _) in custom {
        if seen.insert(name.to_ascii_lowercase()) {
            out.push(TtsVoiceOption {
                name: name.clone(),
                language: "custom".to_string(),
                description: "Custom voice (.safetensors)".to_string(),
            });
        }
    }
    for v in base {
        if seen.insert(v.name.to_ascii_lowercase()) {
            out.push(v.clone());
        }
    }
    out
}

fn build_voice_options(synth: &Synth, catalog: Option<&VoiceCatalog>) -> Vec<TtsVoiceOption> {
    let mut options = Vec::new();
    let mut seen = HashSet::new();

    if let Some(cat) = catalog {
        if let Ok(entries) = cat.voices() {
            for v in entries {
                if seen.insert(v.name.to_ascii_lowercase()) {
                    options.push(TtsVoiceOption {
                        name: v.name.clone(),
                        language: v.language.clone().unwrap_or_default(),
                        description: v.description.clone().unwrap_or_default(),
                    });
                }
            }
        }
    }

    for local_name in synth.voices() {
        if seen.insert(local_name.to_ascii_lowercase()) {
            options.push(TtsVoiceOption {
                name: local_name,
                language: String::new(),
                description: "Checkpoint voice".to_string(),
            });
        }
    }

    options.sort_by(|a, b| {
        let a_en = a.language.eq_ignore_ascii_case("en");
        let b_en = b.language.eq_ignore_ascii_case("en");
        b_en.cmp(&a_en)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    options
}

fn ensure_loaded(
    slot: &mut Option<LoadedTts>,
    cfg: &TtsConfig,
    custom_voices: &[(String, PathBuf)],
) -> Result<(), String> {
    let key = cache_key_for(cfg);
    if slot.as_ref().map(|l| l.cache_key == key).unwrap_or(false) {
        return Ok(());
    }

    let model = key.0.as_str();
    if model.is_empty() {
        return Err("tts.model must not be empty".to_string());
    }
    let quant = parse_quant(&key.1)?;
    let lang = parse_lang(&key.2);

    let checkpoint = Checkpoint::locate(
        model,
        ResolveOptions {
            quant,
            weights: None,
        },
    )
    .map_err(|e| format!("Failed to locate Phonon TTS checkpoint '{model}': {e}"))?;

    let mut synth = checkpoint
        .builder(lang)
        .device(DeviceKind::Cpu)
        .build()
        .map_err(|e| format!("Failed to load Phonon TTS model '{model}': {e}"))?;
    checkpoint.register_voices(&mut synth);
    register_custom_voices(&mut synth, custom_voices);

    let catalog = VoiceCatalog::new(DEFAULT_VOICE_CATALOG).ok();
    let voices = build_voice_options(&synth, catalog.as_ref());

    *slot = Some(LoadedTts {
        cache_key: key,
        synth,
        catalog,
        voices,
    });
    Ok(())
}

pub fn encode_pcm_f32_to_wav(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, String> {
    let mut wav = Vec::with_capacity(44 + samples.len() * 2);
    ptts::wav::write_pcm_as_wav(&mut wav, samples, sample_rate, 1)
        .map_err(|e| format!("Failed to encode WAV audio: {e}"))?;
    Ok(wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_pcm_f32_to_wav_produces_valid_header() {
        let samples = vec![0.0f32, 0.5, -0.5, 1.0, -1.0];
        let wav = encode_pcm_f32_to_wav(&samples, 24_000).expect("wav encode should succeed");
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]), 24_000);
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 10);
    }

    #[test]
    fn tts_disabled_fails_loudly() {
        let sup = TtsSupervisor::new();
        let cfg = TtsConfig::default();
        let err = sup
            .speak_wav_base64("Hello world", &cfg, "cyber_girl", None, &[])
            .expect_err("disabled TTS must fail loudly");
        assert!(err.contains("disabled"));
    }

    #[test]
    fn tts_voice_resolution_prefers_skin_override_then_skin_default() {
        let mut cfg = TtsConfig::default();
        cfg.voice = "GlobalVoice".to_string();
        assert_eq!(
            cfg.resolve_voice("cyber_girl", Some("SkinVoice")),
            "SkinVoice"
        );
        assert_eq!(cfg.resolve_voice("cyber_girl", None), "GlobalVoice");

        cfg.skin_voices
            .insert("cyber_girl".to_string(), "OverrideVoice".to_string());
        assert_eq!(
            cfg.resolve_voice("cyber_girl", Some("SkinVoice")),
            "OverrideVoice"
        );
        assert_eq!(
            cfg.resolve_voice("lynx_cat", Some("LynxVoice")),
            "LynxVoice"
        );
    }
}
