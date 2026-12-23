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

mod audio;
mod config;
mod defaults;
mod download;
mod model;
mod rng;
mod text;
mod tokenizer;
mod weights;

pub use self::config::{Config as PocketConfig, FlowType, CONFIGS as POCKET_CONFIGS};
pub use self::defaults::{
    get_default_voice_for_language, predefined_voice_names, MAX_TOKEN_PER_CHUNK,
};
pub use self::download::set_progress_listener;
pub use self::model::{GenerationParams, LoadOptions, TtsModel, VoiceState};
