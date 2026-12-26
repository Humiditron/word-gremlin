/*
######################################################
||                                                  ||
||  File:       skin_fx.rs                          ||
||  Abstract:   32-slot skin-only built-in FX table.||
||  Date:       12/23/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Built-in 32-slot skin-only character DSP table (`1..=32`).
//!
//! Only skin manifests (`manifest.json -> persona.voice_params.skin_fx_slot`)
//! may address these slots; they are intentionally omitted from user-facing
//! Settings UI dropdowns. Every active slot executes strictly post-synthesis
//! and hands its `f64` output directly to `SPEC-DSP-ORCH-001` Slots `S8–S9`.

use std::f64::consts::PI;

use anyhow::{Result, bail};

use crate::expressive_tts::dsp::{
    MasterProfile, apply_loudness_and_limiter_f64, apply_master_profile,
};
use crate::expressive_tts::proto_vox::{ProtoVoxConfig, mix_utterance_seed, process_core_f64};

/// Total number of slots in the built-in skin-only character FX table (`1..=32`).
pub const SKIN_FX_TABLE_SLOTS: u8 = 32;

/// Slot 1: Frozen `SPEC-DSP-PROTO-VOX-001` (`#3`) android voice-box processor (cybernetic).
pub const SKIN_FX_SLOT_PROTO_VOX: u8 = 1;

/// Slot 2: Duration-preserving WSOLA + windowed-sinc pitch shift (gremlin).
pub const SKIN_FX_SLOT_PITCH_SHIFT: u8 = 2;

/// Default pitch multiplier for Slot 2 (`+4.5%` subtle gremlin lift).
pub const DEFAULT_PITCH_SHIFT_RATIO: f64 = 1.045;

/// Minimum allowed `skin_fx_pitch` multiplier (`-20%`).
pub const MIN_PITCH_SHIFT_RATIO: f64 = 0.80;

/// Maximum allowed `skin_fx_pitch` multiplier (`+25%`).
pub const MAX_PITCH_SHIFT_RATIO: f64 = 1.25;

/// Static descriptor for a slot in the 32-entry skin-only FX table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinFxKind {
    /// Slot 1: `SPEC-DSP-PROTO-VOX-001` Rev 1.0.0 (`#3` frozen defaults).
    ProtoVox,
    /// Slot 2: Duration-preserving WSOLA + windowed-sinc pitch shift.
    PitchShift,
}

/// Fixed 32-slot built-in skin FX lookup table (1-indexed externally: slot `s` maps to index `s - 1`).
pub const SKIN_FX_TABLE: [Option<SkinFxKind>; SKIN_FX_TABLE_SLOTS as usize] = {
    let mut table = [None; SKIN_FX_TABLE_SLOTS as usize];
    table[(SKIN_FX_SLOT_PROTO_VOX - 1) as usize] = Some(SkinFxKind::ProtoVox);
    table[(SKIN_FX_SLOT_PITCH_SHIFT - 1) as usize] = Some(SkinFxKind::PitchShift);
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
    /// Optional pitch ratio override (`0.80..=1.25`) for Slot 2 (`PitchShift`, defaults to `1.045`).
    pub pitch_ratio: Option<f64>,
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
            "Skin FX slot {slot} of {SKIN_FX_TABLE_SLOTS} is reserved/unallocated (allocated: 1 = proto-vox, 2 = pitch-shift)"
        )
    })
}

fn best_wsola_offset_f64(
    input: &[f64],
    target_win: &[f64],
    search_lo: usize,
    search_hi: usize,
    fallback: usize,
) -> usize {
    let hop = target_win.len();
    let mut best_in = fallback;
    let mut best_score = f64::NEG_INFINITY;

    for cand in search_lo..=search_hi {
        let cand_win = &input[cand..cand + hop];
        let mut dot = 0.0_f64;
        let mut energy = 0.0_f64;
        let mut i = 0usize;
        while i < hop {
            let t = target_win[i];
            let s = cand_win[i];
            dot += t * s;
            energy += s * s;
            i += 2;
        }
        let score = if energy > 1e-12 {
            dot / energy.sqrt()
        } else {
            0.0
        };
        if score > best_score {
            best_score = score;
            best_in = cand;
        }
    }
    best_in
}

fn wsola_stretch_f64(input: &[f64], rate: f64, sample_rate: u32) -> Vec<f64> {
    let sr = sample_rate as usize;
    let mut frame_len = (sr * 24 / 1000).max(256);
    if !frame_len.is_multiple_of(2) {
        frame_len += 1;
    }
    let hop_out = frame_len / 2;
    let tolerance = (sr * 6 / 1000).max(48);

    if (rate - 1.0).abs() < 1e-4 || input.len() < frame_len * 2 {
        return input.to_vec();
    }

    let window: Vec<f64> = (0..frame_len)
        .map(|i| 0.5 * (1.0 - (2.0 * PI * (i as f64) / (frame_len as f64)).cos()))
        .collect();

    let target_len = ((input.len() as f64) / rate).round() as usize;
    let expected_len = target_len + frame_len;
    let mut out = vec![0.0_f64; expected_len];
    let mut norm = vec![0.0_f64; expected_len];

    for i in 0..frame_len {
        out[i] += input[i] * window[i];
        norm[i] += window[i];
    }

    let mut out_pos = hop_out;
    let mut in_pos_f = (hop_out as f64) * rate;
    let max_in_start = input.len() - frame_len;

    while out_pos + frame_len <= expected_len {
        let nominal_in = in_pos_f.round() as isize;
        if nominal_in as usize >= max_in_start {
            break;
        }
        let search_lo = (nominal_in - tolerance as isize).max(0) as usize;
        let search_hi = ((nominal_in + tolerance as isize) as usize).min(max_in_start);
        let fallback = (nominal_in.max(0) as usize).min(max_in_start);
        let best_in = best_wsola_offset_f64(
            input,
            &out[out_pos..out_pos + hop_out],
            search_lo,
            search_hi,
            fallback,
        );
        for i in 0..frame_len {
            out[out_pos + i] += input[best_in + i] * window[i];
            norm[out_pos + i] += window[i];
        }
        out_pos += hop_out;
        in_pos_f += (hop_out as f64) * rate;
    }

    let final_len = out_pos.min(expected_len).max(target_len.min(expected_len));
    out.truncate(final_len);
    for (s, &n) in out.iter_mut().zip(norm.iter()) {
        if n > 1e-6 {
            *s /= n;
        }
    }
    out
}

fn resample_sinc_f64(input: &[f64], step: f64, out_len: usize) -> Vec<f64> {
    const HALF_WIDTH: isize = 8;

    if input.is_empty() || out_len == 0 {
        return Vec::new();
    }
    let cutoff = if step > 1.0 { 1.0 / step } else { 1.0 };
    let max_idx = (input.len() - 1) as isize;
    let half_w_f = HALF_WIDTH as f64;
    let mut out = Vec::with_capacity(out_len);

    for out_idx in 0..out_len {
        let pos = (out_idx as f64) * step;
        let center = pos.floor() as isize;
        let mut acc = 0.0_f64;
        let mut w_sum = 0.0_f64;

        for k in (1 - HALF_WIDTH)..=HALF_WIDTH {
            let src_idx = center + k;
            let dist = pos - (src_idx as f64);
            let x = dist * cutoff;
            let sinc = if x.abs() < 1e-12 {
                1.0
            } else {
                let px = PI * x;
                px.sin() / px
            };
            let hann = if dist.abs() >= half_w_f {
                0.0
            } else {
                0.5 * (1.0 + (PI * dist / half_w_f).cos())
            };
            let w = sinc * hann;
            let clamped = src_idx.clamp(0, max_idx) as usize;
            acc += input[clamped] * w;
            w_sum += w;
        }
        out.push(if w_sum.abs() > 1e-12 {
            acc / w_sum
        } else {
            0.0
        });
    }
    out
}

/// Applies duration-preserving pitch shift (`WSOLA` time-stretch + bandlimited
/// windowed-sinc resample) in `f64` while keeping exact input sample length.
///
/// # Errors
///
/// Returns an error if `ratio` is non-finite or outside `0.80..=1.25`.
pub fn pitch_shift_f64(input: &[f64], sample_rate: u32, ratio: f64) -> Result<Vec<f64>> {
    if !ratio.is_finite() || !(MIN_PITCH_SHIFT_RATIO..=MAX_PITCH_SHIFT_RATIO).contains(&ratio) {
        bail!(
            "Invalid skin_fx_pitch {ratio}: must be finite and within {MIN_PITCH_SHIFT_RATIO}..={MAX_PITCH_SHIFT_RATIO}"
        );
    }
    if (ratio - 1.0).abs() < 1e-4 || input.len() < 64 {
        return Ok(input.to_vec());
    }
    // Lengthen in time by `1 / ratio` via WSOLA, then resample at step `ratio` back to `input.len()`.
    let stretched = wsola_stretch_f64(input, 1.0 / ratio, sample_rate);
    Ok(resample_sinc_f64(&stretched, ratio, input.len()))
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
        SkinFxKind::PitchShift => {
            let ratio = fx.pitch_ratio.unwrap_or(DEFAULT_PITCH_SHIFT_RATIO);
            pitch_shift_f64(&input_f64, sample_rate, ratio)?
        }
    };

    // Host Mode hand-off: omit P5 and route directly into SPEC-DSP-ORCH-001 Slots S8-S9.
    // When user Audio FX is Off, still apply PostGenTts S8-S9 (-16.0 LUFS / -1.5 dBTP)
    // so skin FX output is never left uncalibrated or clipping.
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
    use std::f32::consts::PI as PI_F32;

    #[test]
    fn table_has_32_slots_with_allocated_slots_and_rejects_invalid() {
        assert_eq!(SKIN_FX_TABLE.len(), 32);
        assert_eq!(
            resolve_skin_fx_slot(1).expect("slot 1"),
            SkinFxKind::ProtoVox
        );
        assert_eq!(
            resolve_skin_fx_slot(2).expect("slot 2"),
            SkinFxKind::PitchShift
        );
        assert!(resolve_skin_fx_slot(0).is_err());
        assert!(resolve_skin_fx_slot(3).is_err());
        assert!(resolve_skin_fx_slot(32).is_err());
        assert!(resolve_skin_fx_slot(33).is_err());
    }

    #[test]
    fn slot_1_proto_vox_hands_off_to_s8_s9_without_clipping() {
        let sr = 24_000u32;
        let pcm: Vec<f32> = (0..sr as usize)
            .map(|i| {
                let t = i as f32 / sr as f32;
                0.35 * (2.0 * PI_F32 * 220.0 * t).sin() + 0.18 * (2.0 * PI_F32 * 660.0 * t).sin()
            })
            .collect();
        let fx = SkinFxConfig {
            slot: SKIN_FX_SLOT_PROTO_VOX,
            glitch_override: Some(0.14),
            seed: Some(42),
            pitch_ratio: None,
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

    #[test]
    fn slot_2_pitch_shift_preserves_length_raises_fundamental_and_avoids_clipping() {
        let sr = 24_000u32;
        let f0 = 220.0_f32;
        let pcm: Vec<f32> = (0..sr as usize)
            .map(|i| {
                let t = i as f32 / sr as f32;
                0.35 * (2.0 * PI_F32 * f0 * t).sin()
            })
            .collect();
        let fx = SkinFxConfig {
            slot: SKIN_FX_SLOT_PITCH_SHIFT,
            glitch_override: None,
            seed: None,
            pitch_ratio: Some(1.05),
        };
        let out = apply_post_synth_fx(&pcm, sr, MasterProfile::PostGenTts, Some(fx), 0)
            .expect("pitch shift ok");
        assert_eq!(out.len(), pcm.len());
        assert!(out.iter().all(|s| s.is_finite()));
        let peak = out.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        assert!(peak > 0.05 && peak <= 0.86, "unexpected peak {peak}");

        // Measure fundamental frequency on the steady middle 500 ms via upward zero crossings.
        let mid = &out[6_000..18_000];
        let crossings = mid.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        let measured_hz = (crossings as f32) / 0.5;
        let expected_hz = f0 * 1.05;
        assert!(
            (measured_hz - expected_hz).abs() < 4.0,
            "expected ~{expected_hz} Hz, measured {measured_hz} Hz"
        );
    }
}
