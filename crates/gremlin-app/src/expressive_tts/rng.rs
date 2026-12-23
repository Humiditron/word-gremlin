/*
######################################################
||                                                  ||
||  File:       rng.rs                              ||
||  Abstract:   PCG32 & spherical Flow LM RNG.      ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Deterministic PCG32 / ChaCha12 Ziggurat Gaussian noise RNG with optional
//! per-axis rejection clamp and isotropic 32-D spherical L2 norm ceiling.

use anyhow::{bail, Result};
use rand::{RngCore, SeedableRng};
use rand_distr::{Distribution, StandardNormal};
use serde::{Deserialize, Serialize};

/// Default deterministic RNG seed for expressive synthesis.
pub const DEFAULT_RNG_SEED: u64 = 42;

/// Default per-axis Gaussian tail cutoff (`0.0` disables per-axis rejection).
pub const DEFAULT_NOISE_CLAMP: f32 = 0.0;

/// Default isotropic 32-D spherical L2 norm ceiling per Flow LM noise frame.
pub const DEFAULT_SPHERICAL_MAX_NORM: f32 = 7.2;

/// Pocket TTS latent noise dimension drawn per 80 ms Flow LM decode step.
pub const LATENT_NOISE_DIM: usize = 32;

const MAX_REJECTION_ITERS: usize = 16;

/// Selectable Flow LM noise PRNG backend (`pcg32` or `legacy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RngBackend {
    /// Fast PCG32 (XSH-RR 64/32) driving `rand_distr::StandardNormal` Ziggurat.
    #[default]
    Pcg32,
    /// Legacy `rand::rngs::StdRng` (`ChaCha12`) driving `rand_distr::StandardNormal` Ziggurat.
    Legacy,
}

impl RngBackend {
    /// Parses a string RNG backend name (`pcg32` or `legacy`).
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` does not match a known RNG backend.
    pub fn from_name(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pcg32" | "pcg" | "fast" => Ok(Self::Pcg32),
            "legacy" | "std" | "stdrng" | "chacha" => Ok(Self::Legacy),
            other => bail!("Unknown RNG backend '{other}'. Expected 'pcg32' or 'legacy'"),
        }
    }
}

/// Thread-safe Flow LM noise configuration passed by value into synthesis calls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RngConfig {
    pub backend: RngBackend,
    pub seed: u64,
    pub noise_clamp: f32,
    pub spherical_max_norm: f32,
}

impl Default for RngConfig {
    fn default() -> Self {
        Self {
            backend: RngBackend::default(),
            seed: DEFAULT_RNG_SEED,
            noise_clamp: DEFAULT_NOISE_CLAMP,
            spherical_max_norm: DEFAULT_SPHERICAL_MAX_NORM,
        }
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    const fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// Fast deterministic PCG32 (XSH-RR 64/32) generator seeded via `SplitMix64`.
pub struct Pcg32 {
    state: u64,
    inc: u64,
}

impl Pcg32 {
    /// Creates a new PCG32 generator seeded via `SplitMix64`.
    #[must_use]
    pub fn with_seed(seed: u64) -> Self {
        let mut sm = SplitMix64(seed);
        let init_state = sm.next();
        let init_seq = sm.next();
        let mut rng = Self {
            state: 0,
            inc: (init_seq << 1) | 1,
        };
        let _ = rng.next_u32();
        rng.state = rng.state.wrapping_add(init_state);
        let _ = rng.next_u32();
        rng
    }

    /// Returns a uniform float in `[0.0, 1.0)` with 24-bit mantissa precision.
    #[expect(dead_code, reason = "Part of Pcg32 utility surface")]
    pub fn next_unit_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }
}

impl RngCore for Pcg32 {
    fn next_u32(&mut self) -> u32 {
        let old_state = self.state;
        self.state = old_state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(self.inc);
        let xorshifted = (((old_state >> 18) ^ old_state) >> 27) as u32;
        let rot = (old_state >> 59) as u32;
        xorshifted.rotate_right(rot)
    }

    fn next_u64(&mut self) -> u64 {
        (u64::from(self.next_u32()) << 32) | u64::from(self.next_u32())
    }

    fn fill_bytes(&mut self, dst: &mut [u8]) {
        for chunk in dst.chunks_mut(4) {
            let bytes = self.next_u32().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

enum NoiseEngine {
    Pcg32(Pcg32),
    Legacy(Box<rand::rngs::StdRng>),
}

/// Deterministic Ziggurat Gaussian noise generator scaled by `sqrt(temperature)`
/// with optional per-axis rejection clamping and 32-D spherical L2 norm ceiling.
pub struct CpuNoiseRng {
    engine: NoiseEngine,
    temperature: f32,
    noise_clamp: f32,
    spherical_max_norm: f32,
    frame_buf: [f32; LATENT_NOISE_DIM],
    frame_idx: usize,
}

impl CpuNoiseRng {
    /// Creates a seeded noise generator from an explicit [`RngConfig`].
    #[must_use]
    pub fn new(seed: u64, temperature: f32, cfg: RngConfig) -> Self {
        let engine = match cfg.backend {
            RngBackend::Pcg32 => NoiseEngine::Pcg32(Pcg32::with_seed(seed)),
            RngBackend::Legacy => {
                NoiseEngine::Legacy(Box::new(rand::rngs::StdRng::seed_from_u64(seed)))
            }
        };
        Self {
            engine,
            temperature,
            noise_clamp: cfg.noise_clamp.max(0.0),
            spherical_max_norm: cfg.spherical_max_norm.max(0.0),
            frame_buf: [0.0; LATENT_NOISE_DIM],
            frame_idx: LATENT_NOISE_DIM,
        }
    }

    /// Updates the sampling temperature in place (e.g. onset ramp or post-EOS mute).
    pub const fn set_temperature(&mut self, temperature: f32) {
        self.temperature = temperature;
    }

    fn next_standard_normal(&mut self) -> f32 {
        match &mut self.engine {
            NoiseEngine::Pcg32(rng) => StandardNormal.sample(rng),
            NoiseEngine::Legacy(rng) => StandardNormal.sample(rng.as_mut()),
        }
    }

    fn next_truncated_normal(&mut self) -> f32 {
        if self.noise_clamp <= 0.0 {
            return self.next_standard_normal();
        }
        for _ in 0..MAX_REJECTION_ITERS {
            let z = self.next_standard_normal();
            if z.abs() <= self.noise_clamp {
                return z;
            }
        }
        self.next_standard_normal()
            .clamp(-self.noise_clamp, self.noise_clamp)
    }

    fn refill_spherical_frame(&mut self) {
        let mut sum_sq = 0.0_f64;
        for i in 0..LATENT_NOISE_DIM {
            let z = self.next_truncated_normal();
            self.frame_buf[i] = z;
            sum_sq = f64::from(z).mul_add(f64::from(z), sum_sq);
        }
        let norm = sum_sq.sqrt() as f32;
        if norm > self.spherical_max_norm && norm > 0.0 {
            let rescale = self.spherical_max_norm / norm;
            for slot in &mut self.frame_buf {
                *slot *= rescale;
            }
        }
        self.frame_idx = 0;
    }
}

impl ptts::flow_lm::Rng for CpuNoiseRng {
    fn sample(&mut self) -> f32 {
        let scale = self.temperature.max(0.0).sqrt();
        if scale == 0.0 {
            return 0.0;
        }
        let z = if self.spherical_max_norm > 0.0 {
            if self.frame_idx >= LATENT_NOISE_DIM {
                self.refill_spherical_frame();
            }
            let val = self.frame_buf[self.frame_idx];
            self.frame_idx += 1;
            val
        } else {
            self.next_truncated_normal()
        };
        z * scale
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ptts::flow_lm::Rng;

    fn assert_matching_bounded_frame(a: &mut CpuNoiseRng, b: &mut CpuNoiseRng, norm_limit: f32) {
        let mut sum_sq = 0.0_f64;
        for _ in 0..LATENT_NOISE_DIM {
            let va = a.sample();
            let vb = b.sample();
            assert!((va - vb).abs() < f32::EPSILON);
            assert!(va.is_finite());
            sum_sq += f64::from(va) * f64::from(va);
        }
        assert!((sum_sq.sqrt() as f32) <= norm_limit);
    }

    #[test]
    fn pcg32_and_legacy_ziggurat_rngs_are_deterministic_and_bounded() {
        let temp = 0.64_f32;
        let scale = temp.sqrt();
        let norm_limit = DEFAULT_SPHERICAL_MAX_NORM.mul_add(scale, 1e-4);
        for backend in [RngBackend::Pcg32, RngBackend::Legacy] {
            let cfg = RngConfig {
                backend,
                ..RngConfig::default()
            };
            let mut a = CpuNoiseRng::new(42, temp, cfg);
            let mut b = CpuNoiseRng::new(42, temp, cfg);
            for _frame in 0..16 {
                assert_matching_bounded_frame(&mut a, &mut b, norm_limit);
            }
            a.set_temperature(0.0);
            assert!(a.sample().abs() < f32::EPSILON);
        }
    }

    #[test]
    fn spherical_norm_cap_rescales_32d_frames_cleanly() {
        let cap = 3.0_f32;
        let cfg = RngConfig {
            spherical_max_norm: cap,
            ..RngConfig::default()
        };
        let mut rng = CpuNoiseRng::new(1337, 1.0, cfg);
        for _frame in 0..32 {
            let mut sum_sq = 0.0_f64;
            for _ in 0..LATENT_NOISE_DIM {
                let v = rng.sample();
                sum_sq += f64::from(v) * f64::from(v);
            }
            assert!((sum_sq.sqrt() as f32) <= cap + 1e-4);
        }
    }
}
