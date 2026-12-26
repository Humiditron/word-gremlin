/*
######################################################
||                                                  ||
||  File:       dsp.rs                              ||
||  Abstract:   SPEC-DSP-ORCH-001 10-slot DSP.      ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Pure-Rust IEEE-754 `f64` implementation of the unified 10-slot
//! `SPEC-DSP-ORCH-001` (Rev 1.0.0) vocal & TTS audio pipeline for
//! `f_s in {24000, 44100, 48000} Hz`, plus `MasterProfile::Off` raw bypass.
//!
//! Applied universally across all Word Gremlin TTS models and voices.

use std::collections::{HashMap, VecDeque};
use std::f64::consts::{PI, SQRT_2};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Result, bail};
use rand_distr::{Distribution, StandardNormal};

use crate::expressive_tts::rng::Pcg32;

const NYQUIST_GUARD_RATIO: f64 = 0.45;
const DEESS_F_LO_HZ: f64 = 4500.0;
const DEESS_F_HI_HZ: f64 = 9000.0;
const BS1770_ABS_GATE_LKFS: f64 = -70.0;
const BS1770_REL_GATE_LU: f64 = -10.0;
const EPS_FLOOR: f64 = 1e-12;
const LIM_OS_FACTOR: usize = 4;

/// Canonical routing profile per `SPEC-DSP-ORCH-001` Rev 1.0.0, plus `Off` bypass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MasterProfile {
    /// Post-synthesis TTS warming & mastering (`-16.0 LUFS`, `-1.5 dBTP`, default).
    #[default]
    PostGenTts,
    /// Strictly linear TTS encoder conditioning (`-19.0 LUFS`, `-3.0 dBTP`, 0.0% THD).
    PreExtract,
    /// Spoken-word / podcast mastering (`-16.0 LUFS`, `-3.0 dBTP`, `AsymTanh`, 2% IR).
    SpokenWord,
    /// EBU R128 broadcast voiceover (`-23.0 LUFS`, `-2.0 dBTP`, FET->Opto + 10% NY, +1 dB air).
    BroadcastVo,
    /// Dense vocal presence (`-14.0 LUFS`, `-1.0 dBTP`, `AsymTanh` 100%, 15% NY, 6% IR).
    MusicLead,
    /// Transparent clone-fidelity path: DC block + linear `-18.0 LUFS` + `-1.5 dBTP` guard only.
    RawClone,
    /// Raw PCM bypass (zero DSP processing).
    Off,
}

impl MasterProfile {
    /// Parses a UI/config DSP preset identifier.
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` does not match a known profile.
    pub fn from_name(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "post-gen-tts" | "post_gen_tts" | "post-tts" | "tts" => Ok(Self::PostGenTts),
            "pre-extract" | "pre_extract" | "dry-tts" | "dry_tts" | "dry" => Ok(Self::PreExtract),
            "spoken-word" | "spoken_word" | "spoken" => Ok(Self::SpokenWord),
            "broadcast-vo" | "broadcast_vo" | "broadcast" | "vo" => Ok(Self::BroadcastVo),
            "music-lead" | "music_lead" | "music" => Ok(Self::MusicLead),
            "raw-clone" | "raw_clone" | "clone" | "transparent" => Ok(Self::RawClone),
            "off" | "bypass" | "none" | "raw" => Ok(Self::Off),
            other => bail!(
                "Unknown DSP Audio FX preset '{other}'. Expected: post-gen-tts, raw-clone, pre-extract, spoken-word, broadcast-vo, music-lead, off"
            ),
        }
    }

    /// Canonical serialized preset identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PostGenTts => "post-gen-tts",
            Self::PreExtract => "pre-extract",
            Self::SpokenWord => "spoken-word",
            Self::BroadcastVo => "broadcast-vo",
            Self::MusicLead => "music-lead",
            Self::RawClone => "raw-clone",
            Self::Off => "off",
        }
    }
}

/// Applies the requested `MasterProfile` to a mono PCM buffer, returning a new buffer.
///
/// For `MasterProfile::Off`, returns a copy of `pcm` untouched.
///
/// # Errors
///
/// Returns an error if `sample_rate` is unsupported or `pcm` contains non-finite samples.
pub fn apply_master_profile(
    pcm: &[f32],
    sample_rate: u32,
    profile: MasterProfile,
) -> Result<Vec<f32>> {
    if pcm.is_empty() || profile == MasterProfile::Off {
        return Ok(pcm.to_vec());
    }
    let peak = pcm.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
    if peak < 1e-5 {
        return Ok(pcm.to_vec());
    }
    let mut out = pcm.to_vec();
    let _ = polish_playback_segment_with_profile(&mut out, sample_rate as usize, profile)?;
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShaperMode {
    Bypass,
    PolyH2H3,
    AsymTanh,
}

#[derive(Debug, Clone, Copy)]
struct OrchConfig {
    fs_hz: usize,
    dc_pole_r: f64,
    hpf_fc_hz: f64,
    sub_fc_hz: f64,
    sub_q: f64,
    sub_gain_db: f64,
    deess_thresh_db: f64,
    deess_ratio: f64,
    deess_max_gr_db: f64,
    deess_la_ms: f64,
    tilt_slope_db_oct: f64,
    tilt_pivot_hz: f64,
    dyn_3k5_fc_hz: f64,
    dyn_3k5_gain_db: f64,
    shaper_mode: ShaperMode,
    xo_lo_hz: f64,
    xo_hi_hz: f64,
    sat_g: f64,
    sat_b: f64,
    poly_a2: f64,
    poly_a3: f64,
    f_dc_post_hz: f64,
    warm_wet_mix: f64,
    fet_enable: bool,
    fet_thresh_db: f64,
    fet_ratio: f64,
    fet_knee_db: f64,
    fet_atk_ms: f64,
    fet_rel_ms: f64,
    opto_thresh_db: f64,
    opto_ratio: f64,
    opto_knee_db: f64,
    opto_atk_ms: f64,
    opto_rel_ms: f64,
    par_blend: f64,
    air_enable: bool,
    air_fc_hz: f64,
    air_gain_db: f64,
    ir_wet: f64,
    target_lufs: f64,
    tp_ceiling_dbtp: f64,
    lim_la_ms: f64,
    lim_rel_ms: f64,
}

impl OrchConfig {
    fn preset(profile: MasterProfile, fs_hz: usize) -> Result<Self> {
        if !matches!(fs_hz, 24_000 | 44_100 | 48_000) {
            bail!("Unsupported sample rate {fs_hz} Hz (expected 24000, 44100, or 48000)");
        }
        let cfg = match profile {
            MasterProfile::PreExtract | MasterProfile::RawClone => Self {
                fs_hz,
                dc_pole_r: 0.9975,
                hpf_fc_hz: 70.0,
                sub_fc_hz: 350.0,
                sub_q: 4.5,
                sub_gain_db: 0.0,
                deess_thresh_db: -22.0,
                deess_ratio: 4.0,
                deess_max_gr_db: 0.0,
                deess_la_ms: 1.0,
                tilt_slope_db_oct: 0.0,
                tilt_pivot_hz: 800.0,
                dyn_3k5_fc_hz: 3800.0,
                dyn_3k5_gain_db: 0.0,
                shaper_mode: ShaperMode::Bypass,
                xo_lo_hz: 150.0,
                xo_hi_hz: 4000.0,
                sat_g: 1.6,
                sat_b: 0.25,
                poly_a2: 0.08,
                poly_a3: 0.06,
                f_dc_post_hz: 10.0,
                warm_wet_mix: 0.0,
                fet_enable: false,
                fet_thresh_db: -18.0,
                fet_ratio: 4.0,
                fet_knee_db: 4.0,
                fet_atk_ms: 1.5,
                fet_rel_ms: 50.0,
                opto_thresh_db: -22.0,
                opto_ratio: 2.5,
                opto_knee_db: 6.0,
                opto_atk_ms: 15.0,
                opto_rel_ms: 180.0,
                par_blend: 0.0,
                air_enable: false,
                air_fc_hz: 12_000.0,
                air_gain_db: 0.0,
                ir_wet: 0.0,
                target_lufs: if profile == MasterProfile::RawClone {
                    -18.0
                } else {
                    -19.0
                },
                tp_ceiling_dbtp: if profile == MasterProfile::RawClone {
                    -1.5
                } else {
                    -3.0
                },
                lim_la_ms: 2.0,
                lim_rel_ms: 60.0,
            },
            MasterProfile::PostGenTts | MasterProfile::Off => Self {
                fs_hz,
                dc_pole_r: 0.9975,
                hpf_fc_hz: 75.0,
                sub_fc_hz: 350.0,
                sub_q: 4.5,
                sub_gain_db: -1.5,
                deess_thresh_db: -22.0,
                deess_ratio: 4.0,
                deess_max_gr_db: -2.5,
                deess_la_ms: 1.0,
                tilt_slope_db_oct: -0.4,
                tilt_pivot_hz: 800.0,
                dyn_3k5_fc_hz: 3800.0,
                dyn_3k5_gain_db: -1.5,
                shaper_mode: ShaperMode::PolyH2H3,
                xo_lo_hz: 150.0,
                xo_hi_hz: 4000.0,
                sat_g: 1.6,
                sat_b: 0.25,
                poly_a2: 0.05,
                poly_a3: 0.03,
                f_dc_post_hz: 10.0,
                warm_wet_mix: 0.25,
                fet_enable: false,
                fet_thresh_db: -18.0,
                fet_ratio: 4.0,
                fet_knee_db: 4.0,
                fet_atk_ms: 1.5,
                fet_rel_ms: 50.0,
                opto_thresh_db: -22.0,
                opto_ratio: 2.0,
                opto_knee_db: 8.0,
                opto_atk_ms: 15.0,
                opto_rel_ms: 180.0,
                par_blend: 0.0,
                air_enable: true,
                air_fc_hz: 8_500.0,
                air_gain_db: 0.8,
                ir_wet: 0.0,
                target_lufs: -16.0,
                tp_ceiling_dbtp: -1.5,
                lim_la_ms: 2.0,
                lim_rel_ms: 60.0,
            },
            MasterProfile::SpokenWord => Self {
                fs_hz,
                dc_pole_r: 0.9975,
                hpf_fc_hz: 80.0,
                sub_fc_hz: 320.0,
                sub_q: 4.5,
                sub_gain_db: -2.0,
                deess_thresh_db: -22.0,
                deess_ratio: 4.0,
                deess_max_gr_db: -3.0,
                deess_la_ms: 1.0,
                tilt_slope_db_oct: -0.6,
                tilt_pivot_hz: 800.0,
                dyn_3k5_fc_hz: 3800.0,
                dyn_3k5_gain_db: -2.0,
                shaper_mode: ShaperMode::AsymTanh,
                xo_lo_hz: 150.0,
                xo_hi_hz: 4000.0,
                sat_g: 1.4,
                sat_b: 0.20,
                poly_a2: 0.08,
                poly_a3: 0.06,
                f_dc_post_hz: 10.0,
                warm_wet_mix: 0.30,
                fet_enable: true,
                fet_thresh_db: -18.0,
                fet_ratio: 4.0,
                fet_knee_db: 4.0,
                fet_atk_ms: 1.5,
                fet_rel_ms: 50.0,
                opto_thresh_db: -22.0,
                opto_ratio: 2.5,
                opto_knee_db: 6.0,
                opto_atk_ms: 15.0,
                opto_rel_ms: 180.0,
                par_blend: 0.0,
                air_enable: false,
                air_fc_hz: 12_000.0,
                air_gain_db: 0.0,
                ir_wet: 0.02,
                target_lufs: -16.0,
                tp_ceiling_dbtp: -3.0,
                lim_la_ms: 2.0,
                lim_rel_ms: 60.0,
            },
            MasterProfile::BroadcastVo => Self {
                fs_hz,
                dc_pole_r: 0.9975,
                hpf_fc_hz: 80.0,
                sub_fc_hz: 300.0,
                sub_q: 4.5,
                sub_gain_db: -2.5,
                deess_thresh_db: -22.0,
                deess_ratio: 4.0,
                deess_max_gr_db: -4.0,
                deess_la_ms: 1.0,
                tilt_slope_db_oct: -0.5,
                tilt_pivot_hz: 800.0,
                dyn_3k5_fc_hz: 3800.0,
                dyn_3k5_gain_db: -2.0,
                shaper_mode: ShaperMode::Bypass,
                xo_lo_hz: 150.0,
                xo_hi_hz: 4000.0,
                sat_g: 1.6,
                sat_b: 0.25,
                poly_a2: 0.08,
                poly_a3: 0.06,
                f_dc_post_hz: 10.0,
                warm_wet_mix: 0.0,
                fet_enable: true,
                fet_thresh_db: -18.0,
                fet_ratio: 4.0,
                fet_knee_db: 4.0,
                fet_atk_ms: 1.5,
                fet_rel_ms: 50.0,
                opto_thresh_db: -22.0,
                opto_ratio: 2.5,
                opto_knee_db: 6.0,
                opto_atk_ms: 15.0,
                opto_rel_ms: 180.0,
                par_blend: 0.10,
                air_enable: true,
                air_fc_hz: if fs_hz == 24_000 { 10_500.0 } else { 12_000.0 },
                air_gain_db: 1.0,
                ir_wet: 0.0,
                target_lufs: -23.0,
                tp_ceiling_dbtp: -2.0,
                lim_la_ms: 2.0,
                lim_rel_ms: 60.0,
            },
            MasterProfile::MusicLead => Self {
                fs_hz,
                dc_pole_r: 0.9975,
                hpf_fc_hz: 85.0,
                sub_fc_hz: 300.0,
                sub_q: 4.5,
                sub_gain_db: -3.0,
                deess_thresh_db: -22.0,
                deess_ratio: 4.0,
                deess_max_gr_db: -3.5,
                deess_la_ms: 1.0,
                tilt_slope_db_oct: -0.7,
                tilt_pivot_hz: 800.0,
                dyn_3k5_fc_hz: 3800.0,
                dyn_3k5_gain_db: -2.5,
                shaper_mode: ShaperMode::AsymTanh,
                xo_lo_hz: 120.0,
                xo_hi_hz: 4500.0,
                sat_g: 1.6,
                sat_b: 0.25,
                poly_a2: 0.08,
                poly_a3: 0.06,
                f_dc_post_hz: 10.0,
                warm_wet_mix: 1.0,
                fet_enable: true,
                fet_thresh_db: -18.0,
                fet_ratio: 4.0,
                fet_knee_db: 4.0,
                fet_atk_ms: 1.5,
                fet_rel_ms: 50.0,
                opto_thresh_db: -22.0,
                opto_ratio: 2.5,
                opto_knee_db: 6.0,
                opto_atk_ms: 15.0,
                opto_rel_ms: 180.0,
                par_blend: 0.15,
                air_enable: true,
                air_fc_hz: 12_000.0,
                air_gain_db: 1.5,
                ir_wet: 0.06,
                target_lufs: -14.0,
                tp_ceiling_dbtp: -1.0,
                lim_la_ms: 2.0,
                lim_rel_ms: 60.0,
            },
        };
        let eff_fs = if cfg.fs_hz < 44_100 && cfg.shaper_mode != ShaperMode::Bypass {
            48_000
        } else {
            cfg.fs_hz
        };
        let nyq_guard = NYQUIST_GUARD_RATIO * eff_fs as f64;
        if cfg.air_enable && cfg.air_fc_hz > nyq_guard {
            bail!(
                "air_fc_hz={} exceeds Nyquist guard ({nyq_guard:.1} Hz) at {eff_fs} Hz",
                cfg.air_fc_hz
            );
        }
        Ok(cfg)
    }
}

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    fn from_raw(b: [f64; 3], a: [f64; 3]) -> Self {
        let a0 = a[0];
        Self {
            b0: b[0] / a0,
            b1: b[1] / a0,
            b2: b[2] / a0,
            a1: a[1] / a0,
            a2: a[2] / a0,
        }
    }

    fn process_in_place(&self, x: &mut [f64]) {
        let (mut z1, mut z2) = (0.0_f64, 0.0_f64);
        for slot in x.iter_mut() {
            let xn = *slot;
            let yn = self.b0.mul_add(xn, z1);
            z1 = self.b1.mul_add(xn, self.a1.mul_add(-yn, z2));
            z2 = self.b2.mul_add(xn, -self.a2 * yn);
            *slot = yn;
        }
    }

    fn process(&self, x: &[f64]) -> Vec<f64> {
        let mut out = x.to_vec();
        self.process_in_place(&mut out);
        out
    }

    fn butterworth_allpass_2nd(fs: usize, fc: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs as f64;
        let cw = w0.cos();
        let alpha = w0.sin() / SQRT_2;
        Self::from_raw(
            [1.0 - alpha, -2.0 * cw, 1.0 + alpha],
            [1.0 + alpha, -2.0 * cw, 1.0 - alpha],
        )
    }

    fn butterworth_lpf(fs: usize, fc: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs as f64;
        let cw = w0.cos();
        let alpha = w0.sin() / SQRT_2;
        Self::from_raw(
            [(1.0 - cw) * 0.5, 1.0 - cw, (1.0 - cw) * 0.5],
            [1.0 + alpha, -2.0 * cw, 1.0 - alpha],
        )
    }

    fn butterworth_hpf(fs: usize, fc: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs as f64;
        let cw = w0.cos();
        let alpha = w0.sin() / SQRT_2;
        Self::from_raw(
            [(1.0 + cw) * 0.5, -(1.0 + cw), (1.0 + cw) * 0.5],
            [1.0 + alpha, -2.0 * cw, 1.0 - alpha],
        )
    }

    fn rbj_peaking(fs: usize, fc: f64, q: f64, gain_db: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs as f64;
        let alpha = w0.sin() / (2.0 * q);
        let a_lin = 10.0_f64.powf(gain_db / 40.0);
        let cw = w0.cos();
        Self::from_raw(
            [
                alpha.mul_add(a_lin, 1.0),
                -2.0 * cw,
                alpha.mul_add(-a_lin, 1.0),
            ],
            [
                alpha.mul_add(1.0 / a_lin, 1.0),
                -2.0 * cw,
                alpha.mul_add(-1.0 / a_lin, 1.0),
            ],
        )
    }

    fn rbj_bandpass(fs: usize, fc: f64, q: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs as f64;
        let alpha = w0.sin() / (2.0 * q);
        let cw = w0.cos();
        Self::from_raw([alpha, 0.0, -alpha], [1.0 + alpha, -2.0 * cw, 1.0 - alpha])
    }

    fn rbj_high_shelf(fs: usize, fc: f64, gain_db: f64) -> Self {
        let w0 = 2.0 * PI * fc / fs as f64;
        let cw = w0.cos();
        let a_lin = 10.0_f64.powf(gain_db / 40.0);
        let sq_a = 2.0 * a_lin.sqrt() * (w0.sin() * 0.5 * SQRT_2);
        Self::from_raw(
            [
                a_lin * (a_lin - 1.0).mul_add(cw, (a_lin + 1.0) + sq_a),
                -2.0 * a_lin * (a_lin + 1.0).mul_add(cw, a_lin - 1.0),
                a_lin * (a_lin - 1.0).mul_add(cw, (a_lin + 1.0) - sq_a),
            ],
            [
                (a_lin - 1.0).mul_add(-cw, (a_lin + 1.0) + sq_a),
                2.0 * (a_lin + 1.0).mul_add(-cw, a_lin - 1.0),
                (a_lin - 1.0).mul_add(-cw, (a_lin + 1.0) - sq_a),
            ],
        )
    }
}

fn dc_block_in_place(x: &mut [f64], pole_r: f64) {
    let (mut x_prev, mut y_prev) = (0.0_f64, 0.0_f64);
    for slot in x.iter_mut() {
        let xn = *slot;
        let yn = pole_r.mul_add(y_prev, xn - x_prev);
        x_prev = xn;
        y_prev = yn;
        *slot = yn;
    }
}

fn dc_block(x: &[f64], pole_r: f64) -> Vec<f64> {
    let mut out = x.to_vec();
    dc_block_in_place(&mut out, pole_r);
    out
}

struct PolyphaseKernel {
    h: Arc<[f64]>,
    half: usize,
    half_lobes: usize,
    /// Per-phase reversed taps aligned to ascending `x[k_out - half_lobes ..]` indices.
    /// Length is `2 * half_lobes + 1` for every phase (last slot `0.0` when unused).
    phase_taps: Vec<Box<[f64]>>,
}

fn cached_sinc_fir_kernel(factor: usize, half_lobes: usize) -> Arc<PolyphaseKernel> {
    type SincKernelCache = Mutex<HashMap<(usize, usize), Arc<PolyphaseKernel>>>;
    static KERNEL_CACHE: OnceLock<SincKernelCache> = OnceLock::new();
    let cache = KERNEL_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (factor, half_lobes);
    if let Ok(guard) = cache.lock()
        && let Some(existing) = guard.get(&key)
    {
        return Arc::clone(existing);
    }
    let half = factor * half_lobes;
    let len = 2 * half + 1;
    let cutoff = 0.90 / factor as f64;
    let mut h = Vec::with_capacity(len);
    let mut sum = 0.0_f64;
    for i in 0..len {
        let m = i as f64 - half as f64;
        let sinc = if m.abs() < 1e-12 {
            1.0
        } else {
            let arg = PI * cutoff * m;
            arg.sin() / arg
        };
        let w = 0.08_f64.mul_add(
            (4.0 * PI * i as f64 / (len - 1) as f64).cos(),
            0.50_f64.mul_add(-(2.0 * PI * i as f64 / (len - 1) as f64).cos(), 0.42),
        );
        let val = sinc * w;
        h.push(val);
        sum += val;
    }
    for v in &mut h {
        *v /= sum;
    }
    let win_len = 2 * half_lobes + 1;
    let mut phase_taps = Vec::with_capacity(factor);
    for phase in 0..factor {
        let mut rev = vec![0.0_f64; win_len];
        let mut tap = phase;
        let mut j = 0usize;
        while tap < len && j < win_len {
            // Reversed so ascending input slice aligns with descending tap index.
            rev[2 * half_lobes - j] = h[tap] * factor as f64;
            tap += factor;
            j += 1;
        }
        phase_taps.push(rev.into_boxed_slice());
    }
    let arc = Arc::new(PolyphaseKernel {
        h: Arc::from(h),
        half,
        half_lobes,
        phase_taps,
    });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, Arc::clone(&arc));
    }
    arc
}

#[inline]
fn dot_f64_4lane(a: &[f64], b: &[f64]) -> f64 {
    let mut acc = [0.0_f64; 4];
    let (ac, ar) = a.as_chunks::<4>();
    let (bc, br) = b.as_chunks::<4>();
    for (ca, cb) in ac.iter().zip(bc) {
        acc[0] = ca[0].mul_add(cb[0], acc[0]);
        acc[1] = ca[1].mul_add(cb[1], acc[1]);
        acc[2] = ca[2].mul_add(cb[2], acc[2]);
        acc[3] = ca[3].mul_add(cb[3], acc[3]);
    }
    let mut total = (acc[0] + acc[1]) + (acc[2] + acc[3]);
    for (&va, &vb) in ar.iter().zip(br.iter()) {
        total = va.mul_add(vb, total);
    }
    total
}

#[inline]
fn sum_sq_f64_4lane(a: &[f64]) -> f64 {
    let mut acc = [0.0_f64; 4];
    let (chunks, rem) = a.as_chunks::<4>();
    for c in chunks {
        acc[0] = c[0].mul_add(c[0], acc[0]);
        acc[1] = c[1].mul_add(c[1], acc[1]);
        acc[2] = c[2].mul_add(c[2], acc[2]);
        acc[3] = c[3].mul_add(c[3], acc[3]);
    }
    let mut total = (acc[0] + acc[1]) + (acc[2] + acc[3]);
    for &v in rem {
        total = v.mul_add(v, total);
    }
    total
}

fn upsample_poly(x: &[f64], factor: usize) -> Vec<f64> {
    let kern = cached_sinc_fir_kernel(factor, 6);
    let half_lobes = kern.half_lobes;
    let win_len = 2 * half_lobes + 1;
    let n = x.len();
    let mut out = vec![0.0_f64; n * factor];
    if n == 0 {
        return out;
    }

    let interior_start = half_lobes.min(n);
    let interior_end = n.saturating_sub(half_lobes).max(interior_start);

    // Edge-head frames.
    for k_out in 0..interior_start {
        let base_out = k_out * factor;
        for (phase, taps) in kern.phase_taps.iter().enumerate() {
            out[base_out + phase] = dot_edge_frame(x, k_out, half_lobes, taps);
        }
    }

    // Branch-free interior frames using 4-lane FMA accumulators.
    for k_out in interior_start..interior_end {
        let x_slice = &x[k_out - half_lobes..k_out - half_lobes + win_len];
        let base_out = k_out * factor;
        for (phase, taps) in kern.phase_taps.iter().enumerate() {
            out[base_out + phase] = dot_f64_4lane(x_slice, taps);
        }
    }

    // Edge-tail frames.
    for k_out in interior_end..n {
        let base_out = k_out * factor;
        for (phase, taps) in kern.phase_taps.iter().enumerate() {
            out[base_out + phase] = dot_edge_frame(x, k_out, half_lobes, taps);
        }
    }
    out
}

fn dot_edge_frame(x: &[f64], k_out: usize, half_lobes: usize, taps: &[f64]) -> f64 {
    let n = x.len();
    let mut acc = 0.0_f64;
    for (m, &coeff) in taps.iter().enumerate() {
        let raw_k = k_out as isize + m as isize - half_lobes as isize;
        if raw_k >= 0 && (raw_k as usize) < n {
            acc = x[raw_k as usize].mul_add(coeff, acc);
        }
    }
    acc
}

fn downsample_poly(x_os: &[f64], factor: usize, out_len: usize) -> Vec<f64> {
    let kern = cached_sinc_fir_kernel(factor, 6);
    let h = &kern.h;
    let half = kern.half;
    let k_len = h.len();
    let n_os = x_os.len();
    let mut out = vec![0.0_f64; out_len];
    if out_len == 0 || n_os == 0 {
        return out;
    }

    let interior_start = half.div_ceil(factor).min(out_len);
    let interior_end = if n_os > half {
        ((n_os - 1 - half) / factor + 1)
            .min(out_len)
            .max(interior_start)
    } else {
        interior_start
    };

    for (k, slot) in out[..interior_start].iter_mut().enumerate() {
        let center = (k * factor) as isize;
        let mut acc = 0.0_f64;
        for (tap, &coeff) in h.iter().enumerate() {
            let pos = center + tap as isize - half as isize;
            if pos >= 0 && (pos as usize) < n_os {
                acc = x_os[pos as usize].mul_add(coeff, acc);
            }
        }
        *slot = acc;
    }

    for (k_rel, slot) in out[interior_start..interior_end].iter_mut().enumerate() {
        let start = (interior_start + k_rel) * factor - half;
        *slot = dot_f64_4lane(&x_os[start..start + k_len], h);
    }

    for (k_rel, slot) in out[interior_end..].iter_mut().enumerate() {
        let center = ((interior_end + k_rel) * factor) as isize;
        let mut acc = 0.0_f64;
        for (tap, &coeff) in h.iter().enumerate() {
            let pos = center + tap as isize - half as isize;
            if pos >= 0 && (pos as usize) < n_os {
                acc = x_os[pos as usize].mul_add(coeff, acc);
            }
        }
        *slot = acc;
    }
    out
}

fn lr4_split(x: &[f64], fs: usize, fc: f64) -> (Vec<f64>, Vec<f64>) {
    let lp = Biquad::butterworth_lpf(fs, fc);
    let hp = Biquad::butterworth_hpf(fs, fc);
    let mut lo = x.to_vec();
    lp.process_in_place(&mut lo);
    lp.process_in_place(&mut lo);
    let mut hi = x.to_vec();
    hp.process_in_place(&mut hi);
    hp.process_in_place(&mut hi);
    (lo, hi)
}

fn stage1_linear_prep_in_place(x: &mut [f64], fs: usize, dc_r: f64, hpf_fc: f64) {
    dc_block_in_place(x, dc_r);
    Biquad::butterworth_hpf(fs, hpf_fc).process_in_place(x);
}

struct DeesserParams {
    thresh_db: f64,
    ratio: f64,
    max_gr_db: f64,
    la_ms: f64,
}

fn stage3_deesser(x: &[f64], fs: usize, params: DeesserParams) -> Vec<f64> {
    let DeesserParams {
        thresh_db,
        ratio,
        max_gr_db,
        la_ms,
    } = params;
    if max_gr_db.abs() < 1e-9 {
        return x.to_vec();
    }
    let fc = (DEESS_F_LO_HZ * DEESS_F_HI_HZ).sqrt();
    let q = fc / (DEESS_F_HI_HZ - DEESS_F_LO_HZ);
    let x_sc = Biquad::rbj_bandpass(fs, fc, q).process(x);

    let a_atk = (-1.0 / (fs as f64 * 0.001)).exp();
    let a_rel = (-1.0 / (fs as f64 * 0.025)).exp();
    let slope = 1.0 - 1.0 / ratio;
    // Fast-path threshold: below this envelope, gain reduction is exactly 0 dB (gain = 1.0).
    let thresh_lin = 10.0_f64.powf(thresh_db / 20.0);
    let mut env = 0.0_f64;
    let mut g_de = Vec::with_capacity(x.len());
    for &s in &x_sc {
        let m = s.abs();
        let c = if m > env { a_atk } else { a_rel };
        env = c.mul_add(env, (1.0 - c) * m);
        let gain = if env <= thresh_lin {
            1.0
        } else {
            let lvl = 20.0 * env.max(EPS_FLOOR).log10();
            let gr = ((thresh_db - lvl) * slope).clamp(max_gr_db, 0.0);
            10.0_f64.powf(gr / 20.0)
        };
        g_de.push(gain);
    }

    let la = ((fs as f64 * la_ms * 1e-3).round() as usize).max(1);
    let mut out = vec![0.0_f64; x.len()];
    for n in la..x.len() {
        out[n] = x[n - la] * g_de[n];
    }
    out
}

fn stage5_lr4_warming(x: &[f64], fs: usize, cfg: &OrchConfig) -> Vec<f64> {
    if cfg.shaper_mode == ShaperMode::Bypass {
        return x.to_vec();
    }
    let (mut lo_b, rest_b) = lr4_split(x, fs, cfg.xo_lo_hz);
    let (core_b, hi_b) = lr4_split(&rest_b, fs, cfg.xo_hi_hz);
    // Match the 360-degree phase rotation of the 4 kHz LR4 split on the low band.
    Biquad::butterworth_allpass_2nd(fs, cfg.xo_hi_hz).process_in_place(&mut lo_b);
    let mut core_os = upsample_poly(&core_b, 4);
    match cfg.shaper_mode {
        ShaperMode::PolyH2H3 => {
            let lim = 1.2_f64.min(1.0 / (3.0 * cfg.poly_a3).sqrt());
            for s in &mut core_os {
                let xc = s.clamp(-lim, lim);
                *s = cfg
                    .poly_a3
                    .mul_add(-xc * xc * xc, cfg.poly_a2.mul_add(xc * xc, xc));
            }
        }
        ShaperMode::AsymTanh => {
            let tb = cfg.sat_b.tanh();
            let norm = cfg.sat_g * tb.mul_add(-tb, 1.0);
            for s in &mut core_os {
                *s = (cfg.sat_g.mul_add(*s, cfg.sat_b).tanh() - tb) / norm;
            }
        }
        ShaperMode::Bypass => {}
    }
    let sh_down = downsample_poly(&core_os, 4, core_b.len());
    let post_r = (-2.0 * PI * cfg.f_dc_post_hz / fs as f64).exp();
    let sh = dc_block(&sh_down, post_r);
    let dry = 1.0 - cfg.warm_wet_mix;
    let mut out = Vec::with_capacity(x.len());
    for i in 0..x.len() {
        out.push(lo_b[i] + dry.mul_add(core_b[i], cfg.warm_wet_mix * sh[i]) + hi_b[i]);
    }
    out
}

#[expect(
    clippy::too_many_arguments,
    reason = "compressor parameters mirror SPEC-DSP-ORCH-001 Section 6"
)]
fn soft_knee_comp_in_place(
    x: &mut [f64],
    fs: usize,
    thresh_db: f64,
    ratio: f64,
    knee_db: f64,
    atk_ms: f64,
    rel_ms: f64,
    rms_mode: bool,
) {
    let a_atk = (-1.0 / (fs as f64 * atk_ms * 1e-3)).exp();
    let a_rel = (-1.0 / (fs as f64 * rel_ms * 1e-3)).exp();
    let half_w = 0.5 * knee_db;
    let slope = 1.0 - 1.0 / ratio;
    let inv_2knee = if knee_db > 0.0 {
        1.0 / (2.0 * knee_db)
    } else {
        0.0
    };
    let thresh_lin_lo = if rms_mode {
        10.0_f64.powf((thresh_db - half_w) / 10.0)
    } else {
        10.0_f64.powf((thresh_db - half_w) / 20.0)
    };
    let mut env = 0.0_f64;
    for slot in x.iter_mut() {
        let s = *slot;
        let det = if rms_mode { s * s } else { s.abs() };
        let c = if det > env { a_atk } else { a_rel };
        env = c.mul_add(env, (1.0 - c) * det);
        if env <= thresh_lin_lo {
            continue;
        }
        let lvl = if rms_mode {
            10.0 * env.max(EPS_FLOOR).log10()
        } else {
            20.0 * env.max(EPS_FLOOR).log10()
        };
        let over = lvl - thresh_db;
        let gr = if knee_db > 0.0 && over < half_w {
            let k = over + half_w;
            -(slope * k * k) * inv_2knee
        } else {
            -slope * over
        };
        *slot = s * 10.0_f64.powf(gr / 20.0);
    }
}

fn stage6_dynamics(mut sig: Vec<f64>, fs: usize, cfg: &OrchConfig) -> Vec<f64> {
    if cfg.fet_enable {
        soft_knee_comp_in_place(
            &mut sig,
            fs,
            cfg.fet_thresh_db,
            cfg.fet_ratio,
            cfg.fet_knee_db,
            cfg.fet_atk_ms,
            cfg.fet_rel_ms,
            false,
        );
    }
    soft_knee_comp_in_place(
        &mut sig,
        fs,
        cfg.opto_thresh_db,
        cfg.opto_ratio,
        cfg.opto_knee_db,
        cfg.opto_atk_ms,
        cfg.opto_rel_ms,
        true,
    );
    if cfg.par_blend <= 0.0 {
        return sig;
    }
    let mut ny = sig.clone();
    soft_knee_comp_in_place(
        &mut ny,
        fs,
        cfg.fet_thresh_db - 6.0,
        8.0,
        2.0,
        0.5,
        30.0,
        false,
    );
    let dry = 1.0 - cfg.par_blend;
    for (dst, &n_val) in sig.iter_mut().zip(ny.iter()) {
        *dst = dry.mul_add(*dst, cfg.par_blend * n_val);
    }
    sig
}

fn stage7_air_and_ir(mut sig: Vec<f64>, fs: usize, cfg: &OrchConfig) -> Vec<f64> {
    if cfg.air_enable && cfg.air_gain_db > 0.0 {
        Biquad::rbj_high_shelf(fs, cfg.air_fc_hz, cfg.air_gain_db).process_in_place(&mut sig);
    }
    if cfg.ir_wet <= 0.0 {
        return sig;
    }
    let ir = cached_micro_ambience_ir(fs);
    let ir_len = ir.len();
    let dry = 1.0 - cfg.ir_wet;
    let mut out = vec![0.0_f64; sig.len()];
    for n in 0..sig.len() {
        let mut wet = 0.0_f64;
        let max_k = ir_len.min(n + 1);
        for k in 1..max_k {
            wet = sig[n - k].mul_add(ir[k], wet);
        }
        out[n] = dry.mul_add(sig[n], cfg.ir_wet * wet);
    }
    out
}

fn cached_micro_ambience_ir(fs: usize) -> Arc<[f64]> {
    static IR_CACHE: OnceLock<Mutex<HashMap<usize, Arc<[f64]>>>> = OnceLock::new();
    let cache = IR_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(existing) = guard.get(&fs)
    {
        return Arc::clone(existing);
    }
    let ir_len = ((0.018 * fs as f64).round() as usize).max(2);
    let mut ir = vec![0.0_f64; ir_len];
    let mut rng = Pcg32::with_seed(0x5EED_0017_u64);
    let mut norm_sq = 0.0_f64;
    for (i, slot) in ir.iter_mut().enumerate().skip(1) {
        let z: f64 = StandardNormal.sample(&mut rng);
        let decay = (-(i as f64 / fs as f64) / 0.004).exp();
        let v = z * decay;
        *slot = v;
        norm_sq = v.mul_add(v, norm_sq);
    }
    let inv_norm = 1.0 / norm_sq.sqrt().max(EPS_FLOOR);
    for v in &mut ir {
        *v *= inv_norm;
    }
    let arc: Arc<[f64]> = Arc::from(ir);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(fs, Arc::clone(&arc));
    }
    arc
}

fn k_weight_biquads(fs: usize) -> (Biquad, Biquad) {
    match fs {
        24_000 => (
            Biquad::from_raw(
                [
                    1.487_900_220_962_28,
                    -2.246_205_468_141_14,
                    0.904_909_123_246_44,
                ],
                [1.0, -1.390_234_605_192_82, 0.536_838_481_260_40],
            ),
            Biquad::from_raw(
                [1.0, -2.0, 1.0],
                [1.0, -1.980_144_126_228_93, 0.980_242_817_859_28],
            ),
        ),
        44_100 => (
            Biquad::from_raw(
                [
                    1.530_841_230_050_35,
                    -2.650_979_995_154_73,
                    1.169_079_079_921_59,
                ],
                [1.0, -1.663_655_113_256_02, 0.712_595_428_073_23],
            ),
            Biquad::from_raw(
                [1.0, -2.0, 1.0],
                [1.0, -1.989_169_673_629_80, 0.989_199_035_787_04],
            ),
        ),
        _ => (
            Biquad::from_raw(
                [
                    1.535_124_859_586_97,
                    -2.691_696_189_406_38,
                    1.198_392_810_852_85,
                ],
                [1.0, -1.690_659_293_182_41, 0.732_480_774_215_85],
            ),
            Biquad::from_raw(
                [1.0, -2.0, 1.0],
                [1.0, -1.990_047_454_833_98, 0.990_072_250_366_21],
            ),
        ),
    }
}

fn integrated_lufs(x: &[f64], fs: usize) -> f64 {
    let (s1, s2) = k_weight_biquads(fs);
    let mut y = x.to_vec();
    s1.process_in_place(&mut y);
    s2.process_in_place(&mut y);
    let blk = (0.4 * fs as f64).round() as usize;
    let hop = (0.1 * fs as f64).round() as usize;
    if y.len() < blk {
        let z_s = sum_sq_f64_4lane(&y) / y.len().max(1) as f64;
        return if z_s <= EPS_FLOOR {
            f64::NEG_INFINITY
        } else {
            10.0_f64.mul_add(z_s.log10(), -0.691)
        };
    }

    // Compute 100 ms hop-block sums once and combine 4 adjacent hops per 400 ms block (O(N)).
    let n_hops = y.len() / hop;
    let mut hop_sums = Vec::with_capacity(n_hops);
    for h_idx in 0..n_hops {
        let start = h_idx * hop;
        hop_sums.push(sum_sq_f64_4lane(&y[start..start + hop]));
    }
    let inv_blk = 1.0 / blk as f64;
    let mut z_vals = Vec::with_capacity(n_hops.saturating_sub(3));
    if blk == hop * 4 {
        for w in hop_sums.windows(4) {
            z_vals.push((w[0] + w[1] + w[2] + w[3]) * inv_blk);
        }
    } else {
        let mut start = 0usize;
        while start + blk <= y.len() {
            z_vals.push(sum_sq_f64_4lane(&y[start..start + blk]) * inv_blk);
            start += hop;
        }
    }

    let mut abs_sum = 0.0_f64;
    let mut abs_cnt = 0usize;
    for &z in &z_vals {
        let lk = 10.0_f64.mul_add(z.max(EPS_FLOOR).log10(), -0.691);
        if lk > BS1770_ABS_GATE_LKFS {
            abs_sum += z;
            abs_cnt += 1;
        }
    }
    if abs_cnt == 0 {
        return f64::NEG_INFINITY;
    }
    let gamma_r = 10.0_f64.mul_add((abs_sum / abs_cnt as f64).log10(), -0.691) + BS1770_REL_GATE_LU;
    let thresh = BS1770_ABS_GATE_LKFS.max(gamma_r);

    let mut rel_sum = 0.0_f64;
    let mut rel_cnt = 0usize;
    for &z in &z_vals {
        let lk = 10.0_f64.mul_add(z.max(EPS_FLOOR).log10(), -0.691);
        if lk > thresh {
            rel_sum += z;
            rel_cnt += 1;
        }
    }
    if rel_cnt == 0 {
        f64::NEG_INFINITY
    } else {
        10.0_f64.mul_add((rel_sum / rel_cnt as f64).log10(), -0.691)
    }
}

fn measure_true_peak_dbtp(x: &[f64]) -> f64 {
    let x_os = upsample_poly(x, LIM_OS_FACTOR);
    let pk = x_os.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    20.0 * pk.max(EPS_FLOOR).log10()
}

fn stage9_true_peak_limiter(x: &[f64], fs: usize, cfg: &OrchConfig) -> (Vec<f64>, f64) {
    let n = x.len();
    let ceil_lin = 10.0_f64.powf(cfg.tp_ceiling_dbtp / 20.0);
    let x_os = upsample_poly(x, LIM_OS_FACTOR);
    let mut req_g = Vec::with_capacity(n);
    for k in 0..n {
        let base = k * LIM_OS_FACTOR;
        let pk = x_os[base..base + LIM_OS_FACTOR]
            .iter()
            .map(|v| v.abs())
            .fold(0.0_f64, f64::max);
        req_g.push((ceil_lin / pk.max(EPS_FLOOR)).min(1.0));
    }

    let la = ((fs as f64 * cfg.lim_la_ms * 1e-3).round() as usize).max(1);
    let a_rl = (-1.0 / (fs as f64 * cfg.lim_rel_ms * 1e-3)).exp();

    let mut dq: VecDeque<(usize, f64)> = VecDeque::with_capacity(la + 2);
    let mut g_env = Vec::with_capacity(n);
    let mut g_cur = 1.0_f64;
    for (i, &rg) in req_g.iter().enumerate() {
        while dq.back().is_some_and(|&(_, v)| v >= rg) {
            dq.pop_back();
        }
        dq.push_back((i, rg));
        if dq.front().is_some_and(|&(idx, _)| idx + la < i) {
            dq.pop_front();
        }
        let w_min = dq.front().map_or(1.0, |&(_, v)| v);
        g_cur = if w_min < g_cur {
            w_min
        } else {
            a_rl.mul_add(g_cur, (1.0 - a_rl) * w_min)
        };
        g_env.push(g_cur);
    }

    let half = la / 2;
    let mut prefix = vec![0.0_f64; n + 1];
    for i in 0..n {
        prefix[i + 1] = prefix[i] + g_env[i];
    }
    let mut out = vec![0.0_f64; n];
    let mut min_gain = 1.0_f64;
    for i in la..n {
        let lo = i.saturating_sub(half);
        let hi = (lo + la).min(n);
        let win_len = (hi - lo).max(1) as f64;
        let g_sm = (prefix[hi] - prefix[lo]) / win_len;
        let g = g_env[i].min(g_sm);
        if g < min_gain {
            min_gain = g;
        }
        out[i] = x[i - la] * g;
    }

    let gr_db = 20.0 * min_gain.max(EPS_FLOOR).log10();
    (out, gr_db)
}

fn apply_edge_fades(x: &mut [f64], fs: usize) {
    let fade_in = ((fs as f64 * 0.005).round() as usize).min(x.len() / 2);
    for (i, sample) in x[..fade_in].iter_mut().enumerate() {
        let t = i as f64 / fade_in.max(1) as f64;
        *sample *= 0.5 * (1.0 - (PI * t).cos());
    }
    let fade_out = ((fs as f64 * 0.010).round() as usize).min(x.len() / 2);
    let n = x.len();
    for (i, sample) in x[n - fade_out..].iter_mut().enumerate() {
        let t = (i + 1) as f64 / fade_out.max(1) as f64;
        *sample *= 0.5 * (1.0 + (PI * t).cos());
    }
}

fn finish_s8_s9_f64(
    mut final_sig: Vec<f64>,
    final_fs: usize,
    profile: MasterProfile,
    cfg: &OrchConfig,
) -> (Vec<f64>, f64) {
    let max_makeup_db = match profile {
        MasterProfile::PreExtract
        | MasterProfile::PostGenTts
        | MasterProfile::RawClone
        | MasterProfile::Off => 6.0,
        MasterProfile::SpokenWord | MasterProfile::BroadcastVo | MasterProfile::MusicLead => 18.0,
    };
    let lufs_pre = integrated_lufs(&final_sig, final_fs);
    let trim_db = if lufs_pre.is_finite() {
        (cfg.target_lufs - lufs_pre).clamp(-18.0, max_makeup_db)
    } else {
        0.0
    };
    let trim_lin = 10.0_f64.powf(trim_db / 20.0);
    for s in &mut final_sig {
        *s *= trim_lin;
    }

    let lim_la = ((final_fs as f64 * cfg.lim_la_ms * 1e-3).round() as usize).max(1);
    let final_len = final_sig.len();
    final_sig.extend(std::iter::repeat_n(0.0_f64, lim_la));
    let (mut limited, gr_db) = stage9_true_peak_limiter(&final_sig, final_fs, cfg);
    limited.copy_within(lim_la..lim_la + final_len, 0);
    limited.truncate(final_len);
    let mut aligned = limited;
    if gr_db < -1e-6 {
        let tp_post = measure_true_peak_dbtp(&aligned);
        if tp_post > cfg.tp_ceiling_dbtp {
            let safety = 10.0_f64.powf((cfg.tp_ceiling_dbtp - tp_post) / 20.0);
            for s in &mut aligned {
                *s *= safety;
            }
        }
    }
    apply_edge_fades(&mut aligned, final_fs);
    (aligned, gr_db)
}

/// Runs `SPEC-DSP-ORCH-001` Slots `S8` (BS.1770-4 loudness calibration) and `S9`
/// (`4x` true-peak limiting + safety trim + edge fades) directly on an `f64` buffer.
///
/// Used as the Host Mode hand-off for built-in skin-only character DSP slots (e.g. Proto-VOX).
///
/// # Errors
///
/// Returns an error if `sig` is empty, contains non-finite samples, or `sample_rate` is unsupported.
pub fn apply_loudness_and_limiter_f64(
    sig: &[f64],
    sample_rate: usize,
    profile: MasterProfile,
) -> Result<Vec<f32>> {
    if sig.is_empty() {
        bail!("Cannot master an empty audio buffer");
    }
    if sig.iter().any(|s| !s.is_finite()) {
        bail!("Character DSP produced NaN or infinite audio samples");
    }
    if profile == MasterProfile::Off {
        return Ok(sig.iter().map(|&v| v as f32).collect());
    }
    let cfg = OrchConfig::preset(profile, sample_rate)?;
    let (aligned, _gr_db) = finish_s8_s9_f64(sig.to_vec(), sample_rate, profile, &cfg);
    Ok(aligned.into_iter().map(|v| v as f32).collect())
}

/// Applies the unified 10-slot `SPEC-DSP-ORCH-001` vocal & TTS pipeline in place.
///
/// # Errors
///
/// Returns an error if `pcm` is empty, non-finite, near-silent, or `sample_rate`
/// is not in `{24000, 44100, 48000} Hz`.
pub fn polish_playback_segment_with_profile(
    pcm: &mut [f32],
    sample_rate: usize,
    profile: MasterProfile,
) -> Result<(f32, f32, f32)> {
    if pcm.is_empty() {
        bail!("Cannot master an empty audio buffer");
    }
    if pcm.iter().any(|s| !s.is_finite()) {
        bail!("Synthesis produced NaN or infinite audio samples");
    }
    if profile == MasterProfile::Off {
        let pk = pcm.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
        return Ok((pk, pk, 0.0));
    }
    let cfg = OrchConfig::preset(profile, sample_rate)?;
    let peak_before = pcm.iter().map(|s| s.abs()).fold(0.0_f32, f32::max);
    if peak_before < 1e-5 {
        bail!("Synthesis produced near-silent audio (peak={peak_before:.2e})");
    }

    if profile == MasterProfile::RawClone {
        // Transparent clone-fidelity path: DC block + linear -18.0 LUFS + -1.5 dBTP guard only.
        let mut sig: Vec<f64> = pcm.iter().map(|&v| f64::from(v)).collect();
        dc_block_in_place(&mut sig, cfg.dc_pole_r);
        let (aligned, gr_db) = finish_s8_s9_f64(sig, sample_rate, profile, &cfg);
        let mut peak_after = 0.0_f32;
        for (dst, &val) in pcm.iter_mut().zip(aligned.iter()) {
            let f = val as f32;
            if f.abs() > peak_after {
                peak_after = f.abs();
            }
            *dst = f;
        }
        return Ok((peak_before, peak_after, gr_db as f32));
    }

    let warming_active = cfg.shaper_mode != ShaperMode::Bypass;
    let bridged = sample_rate < 44_100 && warming_active;
    let eff_fs = if bridged { 48_000 } else { sample_rate };

    let input_f64: Vec<f64> = pcm.iter().map(|&v| f64::from(v)).collect();
    let bridged_sig = if bridged {
        upsample_poly(&input_f64, 2)
    } else {
        input_f64
    };
    let orig_eff_len = bridged_sig.len();

    let deess_la = if cfg.deess_max_gr_db < 0.0 {
        ((eff_fs as f64 * cfg.deess_la_ms * 1e-3).round() as usize).max(1)
    } else {
        0
    };

    let mut sig = Vec::with_capacity(orig_eff_len + deess_la);
    sig.extend_from_slice(&bridged_sig);
    sig.extend(std::iter::repeat_n(0.0_f64, deess_la));

    stage1_linear_prep_in_place(&mut sig, eff_fs, cfg.dc_pole_r, cfg.hpf_fc_hz);
    if cfg.sub_gain_db.abs() > 1e-9 {
        Biquad::rbj_peaking(eff_fs, cfg.sub_fc_hz, cfg.sub_q, cfg.sub_gain_db)
            .process_in_place(&mut sig);
    }
    sig = stage3_deesser(
        &sig,
        eff_fs,
        DeesserParams {
            thresh_db: cfg.deess_thresh_db,
            ratio: cfg.deess_ratio,
            max_gr_db: cfg.deess_max_gr_db,
            la_ms: cfg.deess_la_ms,
        },
    );
    // Align S3 lookahead in-place immediately so S4-S7 never process padded zeros.
    if deess_la > 0 {
        sig.copy_within(deess_la..deess_la + orig_eff_len, 0);
        sig.truncate(orig_eff_len);
    }
    if cfg.tilt_slope_db_oct < 0.0 {
        Biquad::rbj_high_shelf(eff_fs, cfg.tilt_pivot_hz, cfg.tilt_slope_db_oct * 2.0)
            .process_in_place(&mut sig);
    }
    if cfg.dyn_3k5_gain_db < 0.0 {
        Biquad::rbj_peaking(eff_fs, cfg.dyn_3k5_fc_hz, 1.4, cfg.dyn_3k5_gain_db)
            .process_in_place(&mut sig);
    }
    sig = stage5_lr4_warming(&sig, eff_fs, &cfg);
    sig = stage6_dynamics(sig, eff_fs, &cfg);
    sig = stage7_air_and_ir(sig, eff_fs, &cfg);

    let mut final_sig = sig;
    let final_fs = if bridged {
        final_sig = downsample_poly(&final_sig, 2, pcm.len());
        sample_rate
    } else {
        eff_fs
    };

    let (aligned, gr_db) = finish_s8_s9_f64(final_sig, final_fs, profile, &cfg);

    let mut peak_after = 0.0_f32;
    for (dst, &val) in pcm.iter_mut().zip(aligned.iter()) {
        let f = val as f32;
        if f.abs() > peak_after {
            peak_after = f.abs();
        }
        *dst = f;
    }
    Ok((peak_before, peak_after, gr_db as f32))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_profiles_and_off_bypass_behave_correctly() {
        let sr = 24_000;
        let base: Vec<f32> = (0..sr)
            .map(|i| 0.25 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sr as f32).sin())
            .collect();
        let bypassed = apply_master_profile(&base, sr as u32, MasterProfile::Off).expect("off");
        assert_eq!(bypassed, base);

        for profile in [
            MasterProfile::PreExtract,
            MasterProfile::PostGenTts,
            MasterProfile::SpokenWord,
            MasterProfile::BroadcastVo,
            MasterProfile::MusicLead,
        ] {
            let out = apply_master_profile(&base, sr as u32, profile).expect("profile");
            assert_eq!(out.len(), base.len());
            assert!(out.iter().all(|v| v.is_finite()));
            let out_pk = out.iter().map(|v| v.abs()).fold(0.0_f32, f32::max);
            assert!(out_pk > 0.01 && out_pk <= 0.92);
        }
    }

    #[test]
    fn post_gen_tts_enforces_true_peak_ceiling_at_24khz() {
        let sr = 24_000;
        let mut pcm: Vec<f32> = (0..sr)
            .map(|i| {
                let t = i as f32 / sr as f32;
                0.30 * (2.0 * std::f32::consts::PI * 300.0 * t).sin()
                    + 0.12 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin()
                    + 0.06 * (2.0 * std::f32::consts::PI * 6200.0 * t).sin()
            })
            .collect();
        let (_pk_in, pk_out, _gr) =
            polish_playback_segment_with_profile(&mut pcm, sr, MasterProfile::PostGenTts)
                .expect("polish");
        let f64_buf: Vec<f64> = pcm.iter().map(|&v| f64::from(v)).collect();
        let tp = measure_true_peak_dbtp(&f64_buf);
        assert!(tp <= -1.45, "expected <= -1.5 dBTP, got {tp:.2}");
        assert!(pk_out <= 0.86);
    }

    #[test]
    fn raw_clone_hits_target_lufs_transparently() {
        let sr = 24_000;
        let mut buf: Vec<f32> = (0..sr)
            .map(|i| 0.15 * (2.0 * std::f32::consts::PI * 500.0 * i as f32 / sr as f32).sin())
            .collect();
        let (_in_pk, out_pk, gr_db) =
            polish_playback_segment_with_profile(&mut buf, sr, MasterProfile::RawClone)
                .expect("raw-clone");
        let f64_buf: Vec<f64> = buf.iter().map(|&v| f64::from(v)).collect();
        let lufs = integrated_lufs(&f64_buf, sr);
        assert!(
            (lufs - (-18.0)).abs() < 0.35,
            "expected ~-18.0 LUFS, got {lufs:.2}"
        );
        assert!(
            gr_db >= -0.05,
            "unexpected limiting GR on clean -18 LUFS sine: {gr_db}"
        );
        assert!(out_pk < 0.85);
    }

    #[test]
    fn lr4_allpass_phase_compensation_preserves_flat_magnitude() {
        let fs = 48_000;
        let mut cfg = OrchConfig::preset(MasterProfile::PostGenTts, fs).expect("preset");
        cfg.warm_wet_mix = 0.0;
        for freq in [80.0_f64, 500.0, 2500.0, 6000.0] {
            let sig: Vec<f64> = (0..fs)
                .map(|i| 0.2 * (2.0 * PI * freq * i as f64 / fs as f64).sin())
                .collect();
            let out = stage5_lr4_warming(&sig, fs, &cfg);
            let rms = |xs: &[f64]| {
                let tail = &xs[xs.len() / 2..];
                (tail.iter().map(|v| v * v).sum::<f64>() / tail.len() as f64).sqrt()
            };
            let ratio = rms(&out) / rms(&sig);
            assert!(
                (ratio - 1.0).abs() < 0.03,
                "LR4 dry magnitude drift at {freq} Hz: ratio={ratio:.4}"
            );
        }
    }

    #[test]
    fn limiter_tail_has_no_boundary_attenuation() {
        let fs = 24_000;
        let cfg = OrchConfig::preset(MasterProfile::RawClone, fs).expect("preset");
        let amp = 10.0_f64.powf(-12.0 / 20.0);
        let la = ((fs as f64 * cfg.lim_la_ms * 1e-3).round() as usize).max(1);
        let n = fs / 2;
        let mut x: Vec<f64> = (0..n)
            .map(|i| amp * (2.0 * PI * 440.0 * i as f64 / fs as f64).sin())
            .collect();
        x.extend(std::iter::repeat_n(0.0_f64, la));
        let (limited, gr_db) = stage9_true_peak_limiter(&x, fs, &cfg);
        assert!(
            gr_db >= -1e-6,
            "steady -12 dBFS sine should not engage limiter: {gr_db}"
        );
        let tail = &limited[la + n - 100..la + n];
        let orig_tail = &x[n - 100..n];
        for (&a, &b) in tail.iter().zip(orig_tail) {
            assert!((a - b).abs() < 1e-9, "tail sample altered: {a} vs {b}");
        }
    }
}
