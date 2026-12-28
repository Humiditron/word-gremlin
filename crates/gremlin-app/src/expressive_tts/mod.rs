/*
######################################################
||                                                  ||
||  File:       mod.rs                              ||
||  Abstract:   Expressive TTS & DSP facade.        ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Pure-Rust expressive prosody TTS engine (`Head A` style-stat PCA MLP,
//! `Head B` Flow LM middle-layer residual hook, all 5 geometric/MLP steering
//! modes, PCG32/spherical RNG, emotion tag parser/stripper) and the universal
//! 10-slot `SPEC-DSP-ORCH-001` Audio FX mastering pipeline.

#![expect(
    clippy::suboptimal_flops,
    clippy::manual_midpoint,
    clippy::doc_markdown,
    reason = "Ported verbatim from emotion-mlp-lab reference math/DSP kernels"
)]

pub mod dsp;
pub mod hybrid;
pub mod manifest;
pub mod math;
pub mod proto_vox;
pub mod rng;
pub mod skin;
pub mod skin_fx;
pub mod synth;
pub mod tags;

pub use self::dsp::MasterProfile;
pub use self::hybrid::{HybridMode, HybridRuntimeConfig};
pub use self::manifest::{DEFAULT_MIX_GAIN, load_tts_only};
pub use self::skin::{LoadedExpressiveVoice, PromptCache, SteerMode};
pub use self::skin_fx::{SkinFxConfig, apply_post_synth_fx, resolve_skin_fx_slot};
pub use self::synth::synth_tagged_streaming;
pub use self::tags::{
    PROSODY_SYSTEM_PROMPT_ADDENDUM, sanitize_truncated_reply, strip_emotion_tags,
};

/// Read a little-endian `f32` tensor from `st` and reject non-finite (`NaN`/`Inf`) values.
pub(crate) fn read_f32_tensor(
    st: &safetensors::SafeTensors<'_>,
    name: &str,
) -> anyhow::Result<(Vec<f32>, Vec<usize>)> {
    use anyhow::{Context, bail};

    let t = st
        .tensor(name)
        .with_context(|| format!("Missing tensor '{name}' in safetensors"))?;
    let vals: Vec<f32> = t
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    if !vals.iter().all(|v| v.is_finite()) {
        bail!("Tensor '{name}' contains NaN or Inf values");
    }
    Ok((vals, t.shape().to_vec()))
}
