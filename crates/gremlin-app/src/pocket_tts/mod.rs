/*
######################################################
||                                                  ||
||  File:       mod.rs                              ||
||  Abstract:   Pocket TTS subsystem facade.        ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Vendored MIT-licensed inference modules from Kyutai Labs `pocket-tts` v4.0.1
//! (<https://github.com/kyutai-labs/pocket-tts>).

#![expect(dead_code, reason = "Vendored upstream Kyutai pocket-tts modules")]

mod config;
pub use self::config::{CONFIGS as POCKET_CONFIGS, Config as PocketConfig, FlowType};
mod defaults;
pub use self::defaults::{
    MAX_TOKEN_PER_CHUNK, get_default_voice_for_language, predefined_voice_names,
};
mod download;
pub use self::download::{
    WeightQuant, ensure_gguf_model_downloaded, resolve_bundled_pocket_tts_asset,
    set_progress_listener,
};
mod model;
pub use self::model::{GenerationParams, LoadOptions, TtsModel, VoiceState};
mod weights;
pub use self::weights::load_single_vb;

mod audio;
mod rng;
mod text;
mod tokenizer;
