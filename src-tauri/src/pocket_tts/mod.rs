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
//! (https://github.com/kyutai-labs/pocket-tts).

#![expect(dead_code, reason = "Vendored upstream Kyutai pocket-tts modules")]

pub mod audio;
pub mod config;
pub mod defaults;
pub mod download;
pub mod model;
pub mod rng;
pub mod text;
pub mod tokenizer;
pub mod weights;
