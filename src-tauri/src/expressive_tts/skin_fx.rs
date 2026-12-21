/*
######################################################
||                                                  ||
||  File:       skin_fx.rs                          ||
||  Abstract:   32-slot skin-only built-in FX table.||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Built-in 32-slot skin-only character DSP table (`1..=32`).
//!
//! Only skin manifests (`manifest.json -> persona.voice_params.skin_fx_slot`)
//! may address these slots; they are intentionally omitted from user-facing
//! Settings UI dropdowns. Every active slot executes strictly post-synthesis
//! and hands its `f64` output directly to `SPEC-DSP-ORCH-001` Slots `S8–S9`.

use anyhow::{bail, Result};

use crate::expressive_tts::dsp::{
    apply_loudness_and_limiter_f64, apply_master_profile, MasterProfile,
};
use crate::expressive_tts::proto_vox::{mix_utterance_seed, process_core_f64, ProtoVoxConfig};

/// Total number of slots in the built-in skin-only character FX table (`1..=32`).
pub const SKIN_FX_TABLE_SLOTS: u8 = 32;

/// Slot 1: Frozen `SPEC-DSP-PROTO-VOX-001` (`#3`) android voice-box processor (cybernetic).
pub const SKIN_FX_SLOT_PROTO_VOX: u8 = 1;

/// Static descriptor for a slot in the 32-entry skin-only FX table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinFxKind {
    /// Slot 1: `SPEC-DSP-PROTO-VOX-001` Rev 1.0.0 (`#3` frozen defaults).
    ProtoVox,
}

/// Fixed 32-slot built-in skin FX lookup table (1-indexed externally: slot `s` maps to index `s - 1`).
pub const SKIN_FX_TABLE: [Option<SkinFxKind>; SKIN_FX_TABLE_SLOTS as usize] = {
    let mut table = [None; SKIN_FX_TABLE_SLOTS as usize];
    table[(SKIN_FX_SLOT_PROTO_VOX - 1) as usize] = Some(SkinFxKind::ProtoVox);
    table
};

/// Runtime invocation descriptor resolved from a skin's `persona.voice_params`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkinFxConfig {
    /// 1-based slot index in `1..=32`.
    pub slot: u8,
    /// Optional glitch rate override (`0.0..=1.0`) for Slot 1 (`Proto-VOX`).
    pub glitch_override: Option<f64>,
    /// Optional base PRNG seed override (defaults to `42`).
    pub seed: Option<u64>,
}

/// Validates that `slot` is in `1..=32` and currently allocated in [`SKIN_FX_TABLE`].
///
/// # Errors
///
/// Returns an explicit error if `slot` is `0`, `> 32`, or references a reserved/unallocated slot.
pub fn resolve_skin_fx_slot(slot: u8) -> Result<SkinFxKind> {
    if slot == 0 || slot > SKIN_FX_TABLE_SLOTS {
        bail!("Invalid skin_fx_slot {slot}: must be within 1..={SKIN_FX_TABLE_SLOTS}");
    }
    SKIN_FX_TABLE[(slot - 1) as usize].ok_or_else(|| {
        anyhow::anyhow!(
            "Skin FX slot {slot} of {SKIN_FX_TABLE_SLOTS} is reserved/unallocated (allocated: 1 = proto-vox)"
        )
    })
}

/// Runs post-synthesis audio conditioning:
/// - If `skin_fx` is `None`, applies the standard 10-slot `SPEC-DSP-ORCH-001` `master_profile`.
/// - If `skin_fx` is `Some(cfg)`, runs the allocated built-in skin FX slot (`P0–P4`) strictly
///   post-synthesis and hands the `f64` buffer directly to `SPEC-DSP-ORCH-001` Slots `S8–S9`
///   (single-pass limiting, omitting standalone `P5`).
///
/// # Errors
///
/// Returns an error if the slot is invalid/unallocated, parameters are out of range,
/// or downstream loudness/limiting fails.
pub fn apply_post_synth_fx(
    pcm: &[f32],
    sample_rate: u32,
    master_profile: MasterProfile,
    skin_fx: Option<SkinFxConfig>,
    utterance_turn: u64,
) -> Result<Vec<f32>> {
    let Some(fx) = skin_fx else {
        return apply_master_profile(pcm, sample_rate, master_profile);
    };
    if pcm.is_empty() {
        return Ok(Vec::new());
    }
    let peak = pcm.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
    if peak < 1e-5 {
        return Ok(pcm.to_vec());
    }

    let kind = resolve_skin_fx_slot(fx.slot)?;
    let input_f64: Vec<f64> = pcm.iter().map(|&v| f64::from(v)).collect();

    let fx_f64 = match kind {
        SkinFxKind::ProtoVox => {
            let mut cfg = ProtoVoxConfig::default();
            if let Some(glitch) = fx.glitch_override {
                cfg.glitch = glitch;
            }
            let base_seed = fx.seed.unwrap_or(cfg.seed);
            cfg.seed = mix_utterance_seed(base_seed, utterance_turn);
            process_core_f64(&input_f64, sample_rate, &cfg)?
        }
    };

    // Host Mode hand-off: omit P5 and route directly into SPEC-DSP-ORCH-001 Slots S8-S9.
    // When user Audio FX is Off, still apply PostGenTts S8-S9 (-16.0 LUFS / -1.5 dBTP)
    // so Proto-VOX output is never left uncalibrated or clipping.
    let s8_s9_profile = if master_profile == MasterProfile::Off {
        MasterProfile::PostGenTts
    } else {
        master_profile
    };
    apply_loudness_and_limiter_f64(&fx_f64, sample_rate as usize, s8_s9_profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn table_has_32_slots_with_slot_1_proto_vox_and_rejects_invalid() {
        assert_eq!(SKIN_FX_TABLE.len(), 32);
        assert_eq!(
            resolve_skin_fx_slot(1).expect("slot 1"),
            SkinFxKind::ProtoVox
        );
        assert!(resolve_skin_fx_slot(0).is_err());
        assert!(resolve_skin_fx_slot(2).is_err());
        assert!(resolve_skin_fx_slot(32).is_err());
        assert!(resolve_skin_fx_slot(33).is_err());
    }

    #[test]
    fn slot_1_proto_vox_hands_off_to_s8_s9_without_clipping() {
        let sr = 24_000u32;
        let pcm: Vec<f32> = (0..sr as usize)
            .map(|i| {
                let t = i as f32 / sr as f32;
                0.35 * (2.0 * PI * 220.0 * t).sin() + 0.18 * (2.0 * PI * 660.0 * t).sin()
            })
            .collect();
        let fx = SkinFxConfig {
            slot: SKIN_FX_SLOT_PROTO_VOX,
            glitch_override: Some(0.14),
            seed: Some(42),
        };
        let out_a = apply_post_synth_fx(&pcm, sr, MasterProfile::PostGenTts, Some(fx), 0)
            .expect("host handoff");
        let out_b = apply_post_synth_fx(&pcm, sr, MasterProfile::PostGenTts, Some(fx), 0)
            .expect("deterministic repeat");
        assert_eq!(out_a.len(), pcm.len());
        assert!(out_a.iter().all(|s| s.is_finite()));
        assert_eq!(out_a, out_b);
        let peak = out_a.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(peak > 0.05 && peak <= 0.86, "unexpected peak {peak}");
    }
}
