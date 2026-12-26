/*
######################################################
||                                                  ||
||  File:       proto_vox.rs                        ||
||  Abstract:   SPEC-DSP-PROTO-VOX-001 voice-box.   ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Dependency-free IEEE-754 `f64` implementation of the frozen
//! `SPEC-DSP-PROTO-VOX-001` (Rev 1.0.0) `#3` android voice-box DSP chain
//! (`P0–P4` host core + optional `P5` standalone conditioning for offline tests).
//!
//! Strictly operates post-synthesis ahead of `SPEC-DSP-ORCH-001` Slots `S8–S9`
//! (BS.1770-4 loudness calibration + `4x` true-peak limiting). Excluded sandbox
//! experiments (secondary comb, Schroeder all-pass dispersion, upper-band grit,
//! and telemetry chirps) are omitted per `SPEC-DSP-PROTO-VOX-001` §3.

use std::f64::consts::{PI, SQRT_2};

use anyhow::{Result, bail};

const NYQUIST_GUARD_RATIO: f64 = 0.45;
const ZING_LO_HZ: f64 = 1400.0;
const ZING_HI_HZ: f64 = 3400.0;
const RMS_GATE_THRESHOLD: f64 = 0.015;
const DROPOUT_GAIN: f64 = 0.06;
/// Restrict memory-fragmentation glitches to the low/mid band so ZOH/stutter
/// never introduces harsh high-pitched aliasing above 2.2 kHz.
const GLITCH_BAND_MAX_HZ: f64 = 2200.0;

fn apply_stutter_burst(
    low_mid: &mut [f64],
    pos: usize,
    sr: f64,
    ramp: &[f64],
    rng: &mut Xoshiro256PlusPlus,
) -> usize {
    let fade = ramp.len();
    let total = low_mid.len();
    let slice_len = ((sr * rng.uniform(0.025, 0.055)) as usize)
        .max(1)
        .min(total - pos);
    let reps = rng.gen_range_usize(2, 5);
    let mut seg = low_mid[pos..pos + slice_len].to_vec();
    if seg.len() > 2 * fade {
        for idx in 0..fade {
            seg[idx] *= ramp[idx];
            let tail_idx = seg.len() - 1 - idx;
            seg[tail_idx] *= ramp[idx];
        }
    }
    for rep in 0..reps {
        let dst = pos.saturating_add(rep.saturating_mul(slice_len));
        if dst.saturating_add(slice_len) <= total {
            low_mid[dst..dst + slice_len].copy_from_slice(&seg);
        }
    }
    let gap = ((sr * rng.uniform(0.18, 0.45)) as usize).max(1);
    pos.saturating_add(reps.saturating_mul(slice_len))
        .saturating_add(gap)
}

fn apply_dropout_burst(
    low_mid: &mut [f64],
    pos: usize,
    sr: f64,
    fade: usize,
    rng: &mut Xoshiro256PlusPlus,
) -> usize {
    let total = low_mid.len();
    let drop_len = ((sr * rng.uniform(0.012, 0.028)) as usize)
        .max(1)
        .min(total - pos);
    let start_raw = low_mid[pos];
    let end_raw = low_mid[pos + drop_len - 1];
    let mut seg: Vec<f64> = low_mid[pos..pos + drop_len]
        .iter()
        .map(|&sample| sample * DROPOUT_GAIN)
        .collect();
    if drop_len > 2 * fade {
        let fade_start_target = seg[fade - 1];
        let fade_end_start = seg[drop_len - fade];
        let denom = (fade - 1) as f64;
        for idx in 0..fade {
            let frac = idx as f64 / denom;
            seg[idx] = start_raw + (fade_start_target - start_raw) * frac;
            seg[drop_len - fade + idx] = fade_end_start + (end_raw - fade_end_start) * frac;
        }
    }
    low_mid[pos..pos + drop_len].copy_from_slice(&seg);
    let gap = ((sr * rng.uniform(0.20, 0.45)) as usize).max(1);
    pos.saturating_add(drop_len).saturating_add(gap)
}

#[cfg(test)]
const LIMITER_DRIVE: f64 = 1.15;
#[cfg(test)]
const TARGET_PEAK: f64 = 0.891; // -1.00 dBFS

/// Frozen parameter set for `SPEC-DSP-PROTO-VOX-001` Rev 1.0.0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProtoVoxConfig {
    /// Asymmetric kazoo membrane saturation mix in `[0.0, 1.0]`.
    pub buzz: f64,
    /// Metallic ring-modulator carrier frequency in Hz.
    pub ring_hz: f64,
    /// Ring-modulator wet mix in `[0.0, 1.0]`.
    pub ring_wet: f64,
    /// Housing feedback comb delay in milliseconds (`> 0.0`).
    pub comb_delay_ms: f64,
    /// Housing comb feedback gain in `[0.0, 1.0)`.
    pub comb_feedback: f64,
    /// Housing comb wet mix in `[0.0, 1.0]`.
    pub comb_wet: f64,
    /// 4th-order Butterworth bandpass lower cutoff frequency in Hz.
    pub lo_hz: f64,
    /// 4th-order Butterworth bandpass upper cutoff frequency in Hz (clamped to `0.45 * f_s`).
    pub hi_hz: f64,
    /// Voiced-only memory fragmentation glitch probability in `[0.0, 1.0]`.
    pub glitch: f64,
    /// Deterministic PRNG seed for `xoshiro256++` glitch generation.
    pub seed: u64,
}

impl Default for ProtoVoxConfig {
    /// Returns the frozen Word Gremlin `#3` Proto-VOX nominal parameters.
    fn default() -> Self {
        Self {
            buzz: 0.38,
            ring_hz: 85.0,
            ring_wet: 0.22,
            comb_delay_ms: 4.9,
            comb_feedback: 0.39,
            comb_wet: 0.27,
            lo_hz: 210.0,
            hi_hz: 5900.0,
            glitch: 0.14,
            seed: 42,
        }
    }
}

impl ProtoVoxConfig {
    /// Returns the secondary `#1` Classic Proto-VOX reference preset.
    #[cfg(test)]
    #[must_use]
    pub const fn classic_reference() -> Self {
        Self {
            buzz: 0.38,
            ring_hz: 85.0,
            ring_wet: 0.22,
            comb_delay_ms: 5.2,
            comb_feedback: 0.42,
            comb_wet: 0.32,
            lo_hz: 280.0,
            hi_hz: 4200.0,
            glitch: 0.14,
            seed: 42,
        }
    }

    /// Validates all parameters for `sample_rate` and returns `f_hi_eff = min(hi_hz, 0.45 * f_s)`.
    ///
    /// # Errors
    ///
    /// Returns an error if `sample_rate == 0` or any parameter is non-finite or out of bounds.
    pub fn validate(&self, sample_rate: u32) -> Result<f64> {
        if sample_rate == 0 {
            bail!("Proto-VOX sample rate must be greater than 0");
        }
        let sr = f64::from(sample_rate);
        check_finite("buzz", self.buzz)?;
        check_finite("ring_hz", self.ring_hz)?;
        check_finite("ring_wet", self.ring_wet)?;
        check_finite("comb_delay_ms", self.comb_delay_ms)?;
        check_finite("comb_feedback", self.comb_feedback)?;
        check_finite("comb_wet", self.comb_wet)?;
        check_finite("lo_hz", self.lo_hz)?;
        check_finite("hi_hz", self.hi_hz)?;
        check_finite("glitch", self.glitch)?;

        if !(0.0..=1.0).contains(&self.buzz) {
            bail!("Proto-VOX buzz must be in [0.0, 1.0], got {}", self.buzz);
        }
        if self.ring_hz < 0.0 || self.ring_hz >= 0.5 * sr {
            bail!(
                "Proto-VOX ring_hz must be in [0.0, {:.1}), got {}",
                0.5 * sr,
                self.ring_hz
            );
        }
        if !(0.0..=1.0).contains(&self.ring_wet) {
            bail!(
                "Proto-VOX ring_wet must be in [0.0, 1.0], got {}",
                self.ring_wet
            );
        }
        if self.comb_delay_ms <= 0.0 {
            bail!(
                "Proto-VOX comb_delay_ms must be > 0.0, got {}",
                self.comb_delay_ms
            );
        }
        if !(0.0..1.0).contains(&self.comb_feedback) {
            bail!(
                "Proto-VOX comb_feedback must be in [0.0, 1.0), got {}",
                self.comb_feedback
            );
        }
        if !(0.0..=1.0).contains(&self.comb_wet) {
            bail!(
                "Proto-VOX comb_wet must be in [0.0, 1.0], got {}",
                self.comb_wet
            );
        }
        if !(0.0..=1.0).contains(&self.glitch) {
            bail!(
                "Proto-VOX glitch must be in [0.0, 1.0], got {}",
                self.glitch
            );
        }

        let effective_hi = self.hi_hz.min(NYQUIST_GUARD_RATIO * sr);
        if self.lo_hz <= 0.0 || self.hi_hz <= 0.0 || self.lo_hz >= effective_hi {
            bail!(
                "Proto-VOX bandpass bounds invalid for {sample_rate} Hz: lo_hz={}, hi_hz={} (effective_hi={effective_hi:.1})",
                self.lo_hz,
                self.hi_hz
            );
        }
        Ok(effective_hi)
    }
}

/// Runs the frozen Word Gremlin Host Mode core (`P0–P4`) and returns `f64` samples
/// ready for direct hand-off to `SPEC-DSP-ORCH-001` Slots `S8–S9`.
///
/// Stage `P5` is intentionally omitted here to uphold the single-pass limiting invariant.
///
/// # Errors
///
/// Returns an error if `input` is empty, contains non-finite samples, or `config` fails validation.
pub fn process_core_f64(
    input: &[f64],
    sample_rate: u32,
    config: &ProtoVoxConfig,
) -> Result<Vec<f64>> {
    let effective_hi = config.validate(sample_rate)?;
    if input.is_empty() {
        bail!("Proto-VOX input audio buffer is empty");
    }
    if !input.iter().all(|s| s.is_finite()) {
        bail!("Proto-VOX input audio contains NaN or infinite samples");
    }

    // P0: Peak normalization prior to nonlinear drive & RMS gating.
    let mut normalized = input.to_vec();
    let in_peak = max_abs(&normalized);
    if in_peak > 1e-9 {
        let inv = 1.0 / in_peak;
        for sample in &mut normalized {
            *sample *= inv;
        }
    }

    // P1: Metallic kazoo saturation + 2nd-order zing bandpass + 85 Hz ring mod.
    let buzzed = metallic_kazoo(
        &normalized,
        sample_rate,
        config.buzz,
        config.ring_hz,
        config.ring_wet,
    )?;

    // P2: Housing feedback comb filter.
    let combed = metal_comb(
        &buzzed,
        sample_rate,
        config.comb_delay_ms,
        config.comb_feedback,
        config.comb_wet,
    );

    // P3: 4th-order Butterworth voice-box bandpass.
    let limited = bandlimit(&combed, sample_rate, config.lo_hz, effective_hi)?;

    // P4: Deterministic voiced-only memory fragmentation glitch engine.
    Ok(fragment_memory(
        &limited,
        sample_rate,
        config.glitch,
        config.seed,
    ))
}

/// Runs standalone `P0–P5` (including `tanh(1.15 * y)` and `-1.00 dBFS` peak scaling)
/// for offline regression verification.
#[cfg(test)]
pub fn process_standalone_f32(
    input: &[f64],
    sample_rate: u32,
    config: &ProtoVoxConfig,
) -> Result<Vec<f32>> {
    let mut fragmented = process_core_f64(input, sample_rate, config)?;
    for sample in &mut fragmented {
        *sample = (LIMITER_DRIVE * *sample).tanh();
    }
    let out_peak = max_abs(&fragmented);
    let scale = if out_peak > 1e-9 {
        TARGET_PEAK / out_peak
    } else {
        1.0
    };
    let mut output = Vec::with_capacity(fragmented.len());
    for sample in fragmented {
        output.push((sample * scale) as f32);
    }
    Ok(output)
}

/// Stage P1: asymmetric rectified membrane saturation, sheet-metal zing bandpass, and ring mod.
///
/// # Errors
///
/// Returns an error if the internal 2nd-order zing bandpass cannot be constructed for `sample_rate`.
pub fn metallic_kazoo(
    input: &[f64],
    sample_rate: u32,
    buzz: f64,
    ring_hz: f64,
    ring_wet: f64,
) -> Result<Vec<f64>> {
    let mut rect_mean = 0.0;
    for &sample in input {
        rect_mean += sample.abs();
    }
    if !input.is_empty() {
        rect_mean /= input.len() as f64;
    }

    let mut driven = Vec::with_capacity(input.len());
    for &sample in input {
        let rect = sample.abs() - rect_mean;
        driven.push((3.2 * (sample + buzz * rect + 0.04)).tanh());
    }

    let sr = f64::from(sample_rate);
    let zing_hi = ZING_HI_HZ.min(NYQUIST_GUARD_RATIO * sr);
    let zing_lo = ZING_LO_HZ.min(0.5 * zing_hi);
    let zing_sos = design_butterworth_bandpass_sos(2, zing_lo, zing_hi, sr)?;
    let zing = apply_sos(&zing_sos, &driven);

    let mut out = Vec::with_capacity(input.len());
    let two_pi_ring_over_sr = 2.0 * PI * ring_hz / sr;
    for idx in 0..input.len() {
        let mixed = (1.0 - buzz) * input[idx] + buzz * (0.65 * driven[idx] + 0.85 * zing[idx]);
        let carrier = (two_pi_ring_over_sr * idx as f64).sin();
        out.push((1.0 - ring_wet) * mixed + ring_wet * (mixed * carrier));
    }
    Ok(out)
}

/// Stage P2: single short metallic housing feedback comb filter.
#[must_use]
pub fn metal_comb(
    input: &[f64],
    sample_rate: u32,
    delay_ms: f64,
    feedback: f64,
    wet: f64,
) -> Vec<f64> {
    let delay_samples = ((f64::from(sample_rate) * delay_ms / 1000.0) as usize).max(1);
    let mut wet_buf = vec![0.0; input.len()];
    for idx in 0..input.len() {
        let fb = if idx >= delay_samples {
            wet_buf[idx - delay_samples]
        } else {
            0.0
        };
        wet_buf[idx] = input[idx] + feedback * fb;
    }

    let mut out = Vec::with_capacity(input.len());
    for idx in 0..input.len() {
        out.push((1.0 - wet) * input[idx] + wet * wet_buf[idx]);
    }
    out
}

/// Stage P3: 4th-order Butterworth bandpass filter via 4 cascaded DF-II transposed biquads.
///
/// # Errors
///
/// Returns an error if the bandpass cutoff frequencies are invalid for `sample_rate`.
pub fn bandlimit(input: &[f64], sample_rate: u32, lo_hz: f64, hi_hz: f64) -> Result<Vec<f64>> {
    let sr = f64::from(sample_rate);
    let effective_hi = hi_hz.min(NYQUIST_GUARD_RATIO * sr);
    let sos = design_butterworth_bandpass_sos(4, lo_hz, effective_hi, sr)?;
    Ok(apply_sos(&sos, input))
}

/// Stage P4: deterministic voiced-only stutter, zero-order-hold, and brief dropout glitch engine,
/// band-limited strictly to the low/mid band (`<= 2200 Hz`) so high frequencies stay clean.
#[must_use]
pub fn fragment_memory(input: &[f64], sample_rate: u32, glitch_rate: f64, seed: u64) -> Vec<f64> {
    if glitch_rate <= 0.0 || input.is_empty() || sample_rate == 0 {
        return input.to_vec();
    }

    let sr = f64::from(sample_rate);
    let cutoff_hz = GLITCH_BAND_MAX_HZ.min(NYQUIST_GUARD_RATIO * sr);
    let Ok(lpf) = design_butterworth_lowpass_2nd(cutoff_hz, sr) else {
        return input.to_vec();
    };
    let low_mid_orig = apply_sos(&[lpf], input);
    let mut low_mid = low_mid_orig.clone();
    let mut any_glitch = false;

    let mut rng = Xoshiro256PlusPlus::from_seed(seed);
    let total = low_mid.len();
    let fade = ((sr * 0.002) as usize).max(8);
    let mut pos = (sr * 0.15) as usize;
    let end_margin = (sr * 0.12) as usize;
    let rms_win = ((sr * 0.04) as usize).max(1);
    let ramp = build_raised_cosine_ramp(fade);

    while pos < total.saturating_sub(end_margin) {
        let chunk_end = pos.saturating_add(rms_win).min(total);
        let rms = compute_rms(&low_mid[pos..chunk_end]);
        if rms < RMS_GATE_THRESHOLD || rng.next_f64() > glitch_rate {
            pos = pos.saturating_add(((sr * rng.uniform(0.08, 0.22)) as usize).max(1));
            continue;
        }
        any_glitch = true;

        let mode_roll = rng.next_f64();
        if mode_roll < 0.45 {
            pos = apply_stutter_burst(&mut low_mid, pos, sr, &ramp, &mut rng);
        } else if mode_roll < 0.80 {
            let burst_len = ((sr * rng.uniform(0.045, 0.12)) as usize)
                .max(1)
                .min(total - pos);
            let step = rng.gen_range_usize(3, 7);
            for offset in 0..burst_len {
                let held_idx = pos + (offset / step) * step;
                let dry = low_mid[pos + offset];
                let held = low_mid[held_idx];
                low_mid[pos + offset] = 0.85 * held + 0.15 * dry;
            }
            let gap = ((sr * rng.uniform(0.16, 0.38)) as usize).max(1);
            pos = pos.saturating_add(burst_len).saturating_add(gap);
        } else {
            pos = apply_dropout_burst(&mut low_mid, pos, sr, fade, &mut rng);
        }
    }

    if !any_glitch {
        return input.to_vec();
    }

    // Re-filter the glitched low/mid band to remove ZOH staircase aliasing above 2.2 kHz,
    // then recombine with the untouched original high band.
    let low_mid_post = apply_sos(&[lpf], &low_mid);
    let mut out = Vec::with_capacity(total);
    for i in 0..total {
        let high_clean = input[i] - low_mid_orig[i];
        out.push(low_mid_post[i] + high_clean);
    }
    out
}

/// Mixes a deterministic 64-bit utterance counter into a base seed via `SplitMix64`.
#[must_use]
pub const fn mix_utterance_seed(base_seed: u64, turn: u64) -> u64 {
    let mut state = base_seed.wrapping_add(turn.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    splitmix64(&mut state)
}

#[derive(Debug, Clone, Copy)]
struct Complex64 {
    re: f64,
    im: f64,
}

impl Complex64 {
    fn from_polar(mag: f64, angle: f64) -> Self {
        Self {
            re: mag * angle.cos(),
            im: mag * angle.sin(),
        }
    }

    const fn add(self, rhs: Self) -> Self {
        Self {
            re: self.re + rhs.re,
            im: self.im + rhs.im,
        }
    }

    const fn sub(self, rhs: Self) -> Self {
        Self {
            re: self.re - rhs.re,
            im: self.im - rhs.im,
        }
    }

    const fn mul(self, rhs: Self) -> Self {
        Self {
            re: self.re * rhs.re - self.im * rhs.im,
            im: self.re * rhs.im + self.im * rhs.re,
        }
    }

    const fn div(self, rhs: Self) -> Self {
        let denom = rhs.re * rhs.re + rhs.im * rhs.im;
        Self {
            re: (self.re * rhs.re + self.im * rhs.im) / denom,
            im: (self.im * rhs.re - self.re * rhs.im) / denom,
        }
    }

    const fn norm_sq(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    fn sqrt(self) -> Self {
        let mag = self.norm_sq().sqrt();
        if mag == 0.0 {
            return Self { re: 0.0, im: 0.0 };
        }
        let re = ((mag + self.re) * 0.5).max(0.0).sqrt();
        let im_abs = ((mag - self.re) * 0.5).max(0.0).sqrt();
        let im = if self.im < 0.0 { -im_abs } else { im_abs };
        Self { re, im }
    }
}

#[derive(Debug, Clone, Copy)]
struct BiquadSection {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

/// Analytical bilinear `lp2bp` Butterworth bandpass SOS design matching
/// `scipy.signal.butter(order, [lo_hz, hi_hz], btype="bandpass", fs=sample_rate, output="sos")`.
fn design_butterworth_bandpass_sos(
    order: usize,
    lo_hz: f64,
    hi_hz: f64,
    sample_rate: f64,
) -> Result<Vec<BiquadSection>> {
    if order == 0 {
        bail!("Proto-VOX filter order must be greater than 0");
    }
    if sample_rate <= 0.0 || lo_hz <= 0.0 || hi_hz <= lo_hz || hi_hz >= 0.5 * sample_rate {
        bail!("Invalid bandpass frequencies [{lo_hz}, {hi_hz}] for {sample_rate} Hz");
    }

    let w_lo = 4.0 * (PI * lo_hz / sample_rate).tan();
    let w_hi = 4.0 * (PI * hi_hz / sample_rate).tan();
    let bw = w_hi - w_lo;
    let w0_sq = w_lo * w_hi;
    let four = Complex64 { re: 4.0, im: 0.0 };

    let mut bp_poles = Vec::with_capacity(2 * order);
    for k in 0..order {
        let angle = PI * (2 * k + order + 1) as f64 / (2 * order) as f64;
        let proto_pole = Complex64::from_polar(1.0, angle);
        let half = Complex64 {
            re: 0.5 * bw * proto_pole.re,
            im: 0.5 * bw * proto_pole.im,
        };
        let disc = half.mul(half).sub(Complex64 { re: w0_sq, im: 0.0 });
        let root = disc.sqrt();
        bp_poles.push(half.add(root));
        bp_poles.push(half.sub(root));
    }

    let mut denom_prod = Complex64 { re: 1.0, im: 0.0 };
    let mut upper_z_poles = Vec::with_capacity(order);
    for &pole in &bp_poles {
        let diff = four.sub(pole);
        denom_prod = denom_prod.mul(diff);
        let z_pole = four.add(pole).div(diff);
        if z_pole.im > 0.0 {
            upper_z_poles.push(z_pole);
        }
    }

    if upper_z_poles.len() != order {
        bail!(
            "Expected {order} conjugate pole pairs for bandpass filter, found {}",
            upper_z_poles.len()
        );
    }

    let gain = (bw * 4.0).powi(order as i32) / denom_prod.re;
    let mut sections = Vec::with_capacity(order);
    for (idx, z_pole) in upper_z_poles.into_iter().enumerate() {
        let sec_gain = if idx == 0 { gain } else { 1.0 };
        sections.push(BiquadSection {
            b0: sec_gain,
            b1: 0.0,
            b2: -sec_gain,
            a1: -2.0 * z_pole.re,
            a2: z_pole.norm_sq(),
        });
    }
    Ok(sections)
}

/// Designs a bilinear-transformed 2nd-order Butterworth low-pass biquad section.
fn design_butterworth_lowpass_2nd(cutoff_hz: f64, sample_rate: f64) -> Result<BiquadSection> {
    if sample_rate <= 0.0 || cutoff_hz <= 0.0 || cutoff_hz >= 0.5 * sample_rate {
        bail!("Invalid low-pass cutoff {cutoff_hz} Hz for {sample_rate} Hz");
    }
    let k = (PI * cutoff_hz / sample_rate).tan();
    let k_sq = k * k;
    let sqrt2_k = SQRT_2 * k;
    let norm = 1.0 / (1.0 + sqrt2_k + k_sq);
    let b0 = k_sq * norm;
    Ok(BiquadSection {
        b0,
        b1: 2.0 * b0,
        b2: b0,
        a1: 2.0 * (k_sq - 1.0) * norm,
        a2: (1.0 - sqrt2_k + k_sq) * norm,
    })
}

fn apply_sos(sections: &[BiquadSection], input: &[f64]) -> Vec<f64> {
    let mut buf = input.to_vec();
    for section in sections {
        let mut z1 = 0.0;
        let mut z2 = 0.0;
        for sample in &mut buf {
            let x = *sample;
            let y = section.b0 * x + z1;
            z1 = section.b1 * x - section.a1 * y + z2;
            z2 = section.b2 * x - section.a2 * y;
            *sample = y;
        }
    }
    buf
}

fn build_raised_cosine_ramp(fade: usize) -> Vec<f64> {
    if fade <= 1 {
        return vec![1.0; fade];
    }
    let denom = (fade - 1) as f64;
    let mut ramp = Vec::with_capacity(fade);
    for idx in 0..fade {
        let phase = PI * idx as f64 / denom;
        ramp.push(0.5 - 0.5 * phase.cos());
    }
    ramp
}

fn compute_rms(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0;
    for &sample in samples {
        sum_sq += sample * sample;
    }
    (sum_sq / samples.len() as f64).sqrt()
}

fn max_abs(samples: &[f64]) -> f64 {
    let mut peak = 0.0;
    for &sample in samples {
        let mag = sample.abs();
        if mag > peak {
            peak = mag;
        }
    }
    peak
}

fn check_finite(name: &str, value: f64) -> Result<()> {
    if !value.is_finite() {
        bail!("Proto-VOX {name} must be finite, got {value}");
    }
    Ok(())
}

/// Deterministic `xoshiro256++` PRNG seeded via `SplitMix64`.
struct Xoshiro256PlusPlus {
    state: [u64; 4],
}

impl Xoshiro256PlusPlus {
    const fn from_seed(seed: u64) -> Self {
        let mut sm = seed;
        let state = [
            splitmix64(&mut sm),
            splitmix64(&mut sm),
            splitmix64(&mut sm),
            splitmix64(&mut sm),
        ];
        Self { state }
    }

    const fn next_u64(&mut self) -> u64 {
        let result = self.state[0]
            .wrapping_add(self.state[3])
            .rotate_left(23)
            .wrapping_add(self.state[0]);
        let t = self.state[1] << 17;

        self.state[2] ^= self.state[0];
        self.state[3] ^= self.state[1];
        self.state[1] ^= self.state[2];
        self.state[0] ^= self.state[3];
        self.state[2] ^= t;
        self.state[3] = self.state[3].rotate_left(45);
        result
    }

    fn next_f64(&mut self) -> f64 {
        const SCALE: f64 = 1.0 / ((1u64 << 53) as f64);
        (self.next_u64() >> 11) as f64 * SCALE
    }

    fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next_f64()
    }

    const fn gen_range_usize(&mut self, lo: usize, hi_exclusive: usize) -> usize {
        lo + (self.next_u64() as usize % (hi_exclusive - lo))
    }
}

const fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq_hz: f64, sample_rate: u32, len: usize) -> Vec<f64> {
        let mut out = Vec::with_capacity(len);
        let sr = f64::from(sample_rate);
        for idx in 0..len {
            out.push((2.0 * PI * freq_hz * idx as f64 / sr).sin());
        }
        out
    }

    #[test]
    fn butterworth_bandpass_passes_midband_and_attenuates_stopbands() {
        for sample_rate in [24_000u32, 48_000u32] {
            let len = sample_rate as usize;
            let settle = len / 2;

            let mid_4 = bandlimit(
                &sine_wave(1000.0, sample_rate, len),
                sample_rate,
                280.0,
                4200.0,
            )
            .expect("order-4 passband filter should succeed");
            let low_4 = bandlimit(
                &sine_wave(60.0, sample_rate, len),
                sample_rate,
                280.0,
                4200.0,
            )
            .expect("order-4 low-stop filter should succeed");
            let high_4 = bandlimit(
                &sine_wave(11000.0, sample_rate, len),
                sample_rate,
                280.0,
                4200.0,
            )
            .expect("order-4 high-stop filter should succeed");

            assert!(compute_rms(&mid_4[settle..]) > 0.68);
            assert!(compute_rms(&low_4[settle..]) < 0.01);
            assert!(compute_rms(&high_4[settle..]) < 0.01);
        }
    }

    #[test]
    fn metal_comb_matches_geometric_impulse_response() {
        let sr = 24_000u32;
        let delay_ms = 5.0;
        let delay = (f64::from(sr) * delay_ms / 1000.0) as usize;
        let feedback = 0.42;
        let mut impulse = vec![0.0; delay * 4];
        impulse[0] = 1.0;

        let out = metal_comb(&impulse, sr, delay_ms, feedback, 1.0);
        assert!((out[0] - 1.0).abs() < 1e-12);
        assert!((out[delay] - feedback).abs() < 1e-12);
        assert!((out[2 * delay] - feedback * feedback).abs() < 1e-12);
        assert!((out[3 * delay] - feedback.powi(3)).abs() < 1e-12);
    }

    #[test]
    fn frozen_and_classic_presets_are_finite_and_deterministic() {
        let sr = 24_000u32;
        let len = (f64::from(sr) * 1.5) as usize;
        let mut signal = Vec::with_capacity(len);
        for idx in 0..len {
            let t = idx as f64 / f64::from(sr);
            signal.push(0.55 * (2.0 * PI * 190.0 * t).sin() + 0.30 * (2.0 * PI * 570.0 * t).sin());
        }

        for cfg in [
            ProtoVoxConfig::default(),
            ProtoVoxConfig::classic_reference(),
        ] {
            let out_a = process_standalone_f32(&signal, sr, &cfg).expect("standalone");
            let out_b = process_standalone_f32(&signal, sr, &cfg).expect("repeat");
            assert_eq!(out_a.len(), signal.len());
            assert!(out_a.iter().all(|s| s.is_finite()));
            assert_eq!(out_a, out_b);

            let peak = out_a.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!((peak - TARGET_PEAK as f32).abs() < 1e-3);
        }
    }

    #[test]
    fn fragment_memory_preserves_silence_and_handles_short_clips() {
        let sr = 24_000u32;
        let silence = vec![0.0; sr as usize];
        assert_eq!(fragment_memory(&silence, sr, 1.0, 42), silence);

        let short = vec![0.25; 10];
        let short_out = fragment_memory(&short, sr, 1.0, 42);
        assert_eq!(short_out.len(), short.len());
        assert_eq!(short_out, short);

        let hundred_ms = vec![0.25; (sr / 10) as usize];
        assert_eq!(fragment_memory(&hundred_ms, sr, 1.0, 42), hundred_ms);
    }

    #[test]
    fn fragment_memory_keeps_high_band_aliasing_suppressed() {
        let sr = 24_000u32;
        let tone = sine_wave(350.0, sr, sr as usize);
        let glitched = fragment_memory(&tone, sr, 1.0, 42);
        let diff: Vec<f64> = glitched.iter().zip(&tone).map(|(g, t)| g - t).collect();
        let high_residual = bandlimit(&diff, sr, 4500.0, 10_500.0).expect("high-band probe");
        let mid_residual = bandlimit(&diff, sr, 200.0, 2000.0).expect("mid-band probe");
        let high_rms = compute_rms(&high_residual);
        let mid_rms = compute_rms(&mid_residual);
        assert!(
            mid_rms > 0.01,
            "expected audible low/mid glitch energy, got {mid_rms:.5}"
        );
        assert!(
            high_rms < mid_rms * 0.20,
            "expected suppressed high-band aliasing: high={high_rms:.5} vs mid={mid_rms:.5}"
        );
    }
}
