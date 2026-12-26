/*
######################################################
||                                                  ||
||  File:       hybrid.rs                           ||
||  Abstract:   SPEC-TTS-HYBRID-001 dual-mode core. ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Pure-Rust `SPEC-TTS-HYBRID-001` Dual-Mode Emotion MLP Hybrid runtime:
//! model-parameterized Flow LM layer bounds, `HeadBMlp` hidden-state steering
//! inference, L2 norm ceiling, zero-anchor guarantee, and residual-stream hook.

use anyhow::{Context, Result, bail};
use safetensors::SafeTensors;

use crate::expressive_tts::manifest::{IN_DIM, ModelKind};

const LAYER_NORM_EPS: f32 = 1e-5;
const NORM_EPS: f32 = 1e-8;

pub const ALPHA_MIN: f32 = 0.0;
pub const ALPHA_MAX: f32 = 1.2;
pub const MOOD_NORM_MAX: f32 = 0.35;
pub const MAX_REL_NUDGE_RATIO: f32 = 0.15;
pub const ENVELOPE_HOLD_STEPS: usize = 12;
pub const ENVELOPE_DECAY_END_STEP: usize = 40;
pub const ENVELOPE_FLOOR: f32 = 0.35;

/// Verified Kyutai Pocket TTS architecture geometry and safe Flow LM hook band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelProfile {
    pub name: &'static str,
    pub d_model: usize,
    pub num_layers: usize,
    pub hook_layer_min: usize,
    pub hook_layer_max: usize,
    pub hook_layer_default: usize,
}

/// Verified `100m` / `100m-v2` / `100m-rl` geometry: 6 layers (`0..=5`), safe band `2..=4`.
pub const MODEL_100M: ModelProfile = ModelProfile {
    name: "100m",
    d_model: 1024,
    num_layers: 6,
    hook_layer_min: 2,
    hook_layer_max: 4,
    hook_layer_default: 3,
};

/// Verified `18m-base` / `18m-refl` geometry: 8 layers (`0..=7`), safe band `3..=5`.
pub const MODEL_18M: ModelProfile = ModelProfile {
    name: "18m",
    d_model: 512,
    num_layers: 8,
    hook_layer_min: 3,
    hook_layer_max: 5,
    hook_layer_default: 4,
};

impl ModelProfile {
    /// Returns the verified [`ModelProfile`] for a [`ModelKind`].
    #[must_use]
    pub const fn for_kind(kind: ModelKind) -> Self {
        match kind {
            ModelKind::Full100M | ModelKind::V2100M | ModelKind::Rl100M => MODEL_100M,
            ModelKind::Base18M | ModelKind::Refl18M => MODEL_18M,
        }
    }

    /// Validates that `layer_idx` falls inside the safe middle hook band for this model.
    ///
    /// # Errors
    ///
    /// Returns an error if `layer_idx` is outside `[hook_layer_min, hook_layer_max]`
    /// or `>= num_layers`.
    pub fn validate_hook_layer(&self, layer_idx: usize) -> Result<()> {
        if layer_idx < self.hook_layer_min
            || layer_idx > self.hook_layer_max
            || layer_idx >= self.num_layers
        {
            bail!(
                "Hook layer {layer_idx} is out of bounds for {} (num_layers={}, safe band {}..={})",
                self.name,
                self.num_layers,
                self.hook_layer_min,
                self.hook_layer_max
            );
        }
        Ok(())
    }
}

/// Steering mode pairing prompt conditioning (`Head A`/anchor) and Flow LM hook (`Head B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HybridMode {
    SeedOnly,
    NudgeOnly,
    #[default]
    DualHybrid,
}

impl HybridMode {
    /// Parses a hybrid mode name (`seed-only`, `nudge-only`, or `dual-hybrid`).
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` is not a recognized mode.
    pub fn from_name(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "seed-only" | "seed_only" | "seed" => Ok(Self::SeedOnly),
            "nudge-only" | "nudge_only" | "nudge" => Ok(Self::NudgeOnly),
            "dual-hybrid" | "dual_hybrid" | "dual" | "hybrid" => Ok(Self::DualHybrid),
            other => {
                bail!("Unknown hybrid_mode '{other}'. Expected: seed-only, nudge-only, dual-hybrid")
            }
        }
    }

    /// Returns the canonical lowercase label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SeedOnly => "seed-only",
            Self::NudgeOnly => "nudge-only",
            Self::DualHybrid => "dual-hybrid",
        }
    }
}

/// Validated runtime configuration for `SPEC-TTS-HYBRID-001` inference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HybridRuntimeConfig {
    pub mode: HybridMode,
    pub alpha: f32,
    pub hook_layer: usize,
    pub gamma: f32,
}

impl HybridRuntimeConfig {
    /// Builds and validates a [`HybridRuntimeConfig`] for `profile`.
    ///
    /// # Errors
    ///
    /// Returns an error if `alpha` is outside `[0.0, 1.2]` or `hook_layer` is out of band.
    pub fn build(
        profile: &ModelProfile,
        mode: HybridMode,
        alpha: f32,
        hook_layer: Option<usize>,
    ) -> Result<Self> {
        if !alpha.is_finite() || !(ALPHA_MIN..=ALPHA_MAX).contains(&alpha) {
            bail!("hybrid_alpha {alpha} is outside safe bounds [{ALPHA_MIN:.1}, {ALPHA_MAX:.1}]");
        }
        let resolved_layer = hook_layer.unwrap_or(profile.hook_layer_default);
        profile.validate_hook_layer(resolved_layer)?;
        Ok(Self {
            mode,
            alpha,
            hook_layer: resolved_layer,
            gamma: 1.0,
        })
    }
}

/// Active per-utterance hidden-state nudge passed into `synthesize_from_tensor_with_nudge`.
pub struct ActiveHiddenNudge<'a> {
    pub mood_vec: &'a [f32],
    pub alpha: f32,
    pub gamma_l: f32,
    pub layer_idx: usize,
    pub profile: ModelProfile,
}

struct LinearLayer {
    in_dim: usize,
    out_dim: usize,
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl LinearLayer {
    fn from_tensors(st: &SafeTensors<'_>, prefix: &str) -> Result<Self> {
        let (weight, w_shape) = read_f32_tensor(st, &format!("{prefix}.weight"))?;
        let (bias, b_shape) = read_f32_tensor(st, &format!("{prefix}.bias"))?;
        if w_shape.len() != 2 || b_shape.len() != 1 || w_shape[0] != b_shape[0] {
            bail!("Invalid Head B linear shapes for '{prefix}': W={w_shape:?}, b={b_shape:?}");
        }
        Ok(Self {
            in_dim: w_shape[1],
            out_dim: w_shape[0],
            weight,
            bias,
        })
    }

    fn forward(&self, x: &[f32]) -> Result<Vec<f32>> {
        if x.len() != self.in_dim {
            bail!(
                "Head B linear input len {} != expected {}",
                x.len(),
                self.in_dim
            );
        }
        let mut out = self.bias.clone();
        for (o, dst) in out.iter_mut().enumerate() {
            let row = &self.weight[o * self.in_dim..(o + 1) * self.in_dim];
            let mut acc = [0.0_f32; 8];
            let (rc, rr) = row.as_chunks::<8>();
            let (xc, xr) = x.as_chunks::<8>();
            for (wr, vr) in rc.iter().zip(xc) {
                fma_chunk_8(&mut acc, wr, vr);
            }
            let mut total =
                ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]));
            for (&w, &v) in rr.iter().zip(xr) {
                total = w.mul_add(v, total);
            }
            *dst += total;
        }
        Ok(out)
    }
}

#[inline]
fn fma_chunk_8(acc: &mut [f32; 8], wr: &[f32; 8], vr: &[f32; 8]) {
    for k in 0..8 {
        acc[k] = wr[k].mul_add(vr[k], acc[k]);
    }
}

struct LayerNormLayer {
    dim: usize,
    weight: Vec<f32>,
    bias: Vec<f32>,
}

impl LayerNormLayer {
    fn from_tensors(st: &SafeTensors<'_>, prefix: &str) -> Result<Self> {
        let (weight, w_shape) = read_f32_tensor(st, &format!("{prefix}.weight"))?;
        let (bias, b_shape) = read_f32_tensor(st, &format!("{prefix}.bias"))?;
        if w_shape.len() != 1 || b_shape != w_shape {
            bail!("Invalid Head B LayerNorm shapes for '{prefix}': W={w_shape:?}, b={b_shape:?}");
        }
        Ok(Self {
            dim: w_shape[0],
            weight,
            bias,
        })
    }

    fn forward(&self, x: &[f32]) -> Result<Vec<f32>> {
        if x.len() != self.dim {
            bail!(
                "Head B LayerNorm input len {} != expected {}",
                x.len(),
                self.dim
            );
        }
        let inv_n = 1.0_f32 / self.dim as f32;
        let mut s_acc = [0.0_f32; 8];
        let (xc, xr) = x.as_chunks::<8>();
        for c in xc {
            for k in 0..8 {
                s_acc[k] += c[k];
            }
        }
        let mut sum = ((s_acc[0] + s_acc[1]) + (s_acc[2] + s_acc[3]))
            + ((s_acc[4] + s_acc[5]) + (s_acc[6] + s_acc[7]));
        for &v in xr {
            sum += v;
        }
        let mean = sum * inv_n;

        let mut v_acc = [0.0_f32; 8];
        let (xc2, xr2) = x.as_chunks::<8>();
        for c in xc2 {
            for k in 0..8 {
                let d = c[k] - mean;
                v_acc[k] = d.mul_add(d, v_acc[k]);
            }
        }
        let mut var_sum = ((v_acc[0] + v_acc[1]) + (v_acc[2] + v_acc[3]))
            + ((v_acc[4] + v_acc[5]) + (v_acc[6] + v_acc[7]));
        for &v in xr2 {
            let d = v - mean;
            var_sum = d.mul_add(d, var_sum);
        }
        let var = var_sum * inv_n;
        let inv_std = 1.0_f32 / (var + LAYER_NORM_EPS).sqrt();
        let mut out = Vec::with_capacity(self.dim);
        for i in 0..self.dim {
            out.push(((x[i] - mean) * inv_std).mul_add(self.weight[i], self.bias[i]));
        }
        Ok(out)
    }
}

/// Loaded `SPEC-TTS-HYBRID-001` Head B Core-Nudge MLP (`11 -> 128 -> d_model`).
pub struct HeadBMlp {
    in_proj: LinearLayer,
    norm: LayerNormLayer,
    out_proj: LinearLayer,
    mood_zero: Vec<f32>,
    hook_layer: Option<usize>,
    d_model: usize,
    norm_max: f32,
}

impl HeadBMlp {
    /// Loads and validates Head B (`head_b.safetensors`) directly from memory bytes.
    ///
    /// # Errors
    ///
    /// Returns an error if the safetensors buffer is malformed, contains non-finite
    /// values, or mismatches `profile.d_model` or `IN_DIM`.
    pub fn from_bytes(bytes: &[u8], profile: &ModelProfile, label: &str) -> Result<Self> {
        let st = SafeTensors::deserialize(bytes)
            .with_context(|| format!("Invalid Head B safetensors archive '{label}'"))?;

        let in_proj = LinearLayer::from_tensors(&st, "head_b.in_proj")?;
        if in_proj.in_dim != IN_DIM {
            bail!(
                "Head B '{label}' expects {} emotion axes, but IN_DIM={IN_DIM}",
                in_proj.in_dim
            );
        }
        let hidden_dim = in_proj.out_dim;
        let norm = LayerNormLayer::from_tensors(&st, "head_b.norm")?;
        let out_proj = LinearLayer::from_tensors(&st, "head_b.out_proj")?;
        if norm.dim != hidden_dim || out_proj.in_dim != hidden_dim {
            bail!("Head B hidden dimension mismatch against hidden_dim={hidden_dim}");
        }
        if out_proj.out_dim != profile.d_model {
            bail!(
                "Head B '{label}' outputs {} dims, expected d_model={} for {}",
                out_proj.out_dim,
                profile.d_model,
                profile.name
            );
        }
        let (mood_zero, mz_shape) = read_f32_tensor(&st, "head_b.mood_zero")?;
        if mz_shape != [profile.d_model] {
            bail!(
                "head_b.mood_zero shape {mz_shape:?} != expected [{}]",
                profile.d_model
            );
        }

        let hook_layer = if let Ok(t) = st.tensor("head_b.hook_layer")
            && let Some(first) = t.data().as_chunks::<8>().0.first()
        {
            let layer = i64::from_le_bytes(*first) as usize;
            profile.validate_hook_layer(layer)?;
            Some(layer)
        } else {
            None
        };

        let norm_max = read_f32_tensor(&st, "head_b.mood_norm_max")
            .map_or(MOOD_NORM_MAX, |(vals, _)| {
                vals.first().copied().unwrap_or(MOOD_NORM_MAX)
            });
        if !norm_max.is_finite() || norm_max <= 0.0 || norm_max > 32.0 {
            bail!("Invalid head_b.mood_norm_max={norm_max} (expected in (0.0, 32.0])");
        }

        Ok(Self {
            in_proj,
            norm,
            out_proj,
            mood_zero,
            hook_layer,
            d_model: profile.d_model,
            norm_max,
        })
    }

    /// Returns the Flow LM layer index this checkpoint was trained against, if recorded.
    #[must_use]
    pub const fn hook_layer(&self) -> Option<usize> {
        self.hook_layer
    }

    /// Runs the unanchored forward pass `f_B(x)` for normalized inputs `x` in `[0.0, 1.0]`.
    ///
    /// # Errors
    ///
    /// Returns an error if any input or output value is non-finite.
    pub fn raw_forward(&self, x: &[f32; IN_DIM]) -> Result<Vec<f32>> {
        if !x.iter().all(|v| v.is_finite()) {
            bail!("Normalized emotion vector contains NaN or Inf");
        }
        let h = self.in_proj.forward(x)?;
        let mut normed = self.norm.forward(&h)?;
        for v in &mut normed {
            *v = silu(*v);
        }
        let out = self.out_proj.forward(&normed)?;
        if !out.iter().all(|v| v.is_finite()) {
            bail!("Head B forward pass produced non-finite values");
        }
        Ok(out)
    }

    /// Predicts the anchored, L2-norm-clamped hidden-state `mood_vec[d_model]`.
    ///
    /// # Errors
    ///
    /// Returns an error if forward inference produces non-finite values.
    pub fn predict_mood_vec(&self, sliders: &[u8; IN_DIM]) -> Result<Vec<f32>> {
        if sliders[1..].iter().all(|&u| u == 0) {
            return Ok(vec![0.0_f32; self.d_model]);
        }
        let mut x = [0.0_f32; IN_DIM];
        for (dst, &u) in x.iter_mut().zip(sliders) {
            *dst = f32::from(u) / 255.0_f32;
        }
        let raw = self.raw_forward(&x)?;
        let mut mood = Vec::with_capacity(self.d_model);
        let mut norm_sq = 0.0_f64;
        for (&r, &z) in raw.iter().zip(&self.mood_zero) {
            let d = r - z;
            norm_sq = f64::from(d).mul_add(f64::from(d), norm_sq);
            mood.push(d);
        }
        let norm = norm_sq.sqrt() as f32;
        if norm > NORM_EPS {
            let target_norm = self.norm_max * (norm / self.norm_max).tanh();
            let scale = target_norm / (norm + NORM_EPS);
            for v in &mut mood {
                *v *= scale;
            }
        }
        Ok(mood)
    }
}

/// ADSR-style per-frame attenuation envelope for Head B steering.
#[must_use]
pub fn step_envelope(step: usize) -> f32 {
    if step < ENVELOPE_HOLD_STEPS {
        1.0
    } else if step >= ENVELOPE_DECAY_END_STEP {
        ENVELOPE_FLOOR
    } else {
        let t = (step - ENVELOPE_HOLD_STEPS) as f32
            / (ENVELOPE_DECAY_END_STEP - ENVELOPE_HOLD_STEPS) as f32;
        let cos_blend = 0.5_f32 * (1.0_f32 + (std::f32::consts::PI * t).cos());
        (1.0_f32 - ENVELOPE_FLOOR).mul_add(cos_blend, ENVELOPE_FLOOR)
    }
}

/// Parameters for [`apply_hidden_hook`].
pub struct HiddenHookParams<'a> {
    pub mood_vec: &'a [f32],
    pub alpha: f32,
    pub gamma_l: f32,
    pub layer_idx: usize,
    pub profile: &'a ModelProfile,
}

/// Applies an exact 2D plane rotation in `(u_h, u_perp)` preserving `||h_l||`.
///
/// # Errors
///
/// Returns an error if bounds or tensor dimensions are invalid or values are non-finite.
pub fn apply_hidden_hook(h_l: &mut [f32], params: &HiddenHookParams<'_>) -> Result<()> {
    let HiddenHookParams {
        mood_vec,
        alpha,
        gamma_l,
        layer_idx,
        profile,
    } = *params;
    if !alpha.is_finite() || !(ALPHA_MIN..=ALPHA_MAX).contains(&alpha) {
        bail!("alpha {alpha} outside safe bounds [{ALPHA_MIN:.1}, {ALPHA_MAX:.1}]");
    }
    if !gamma_l.is_finite() || gamma_l < 0.0 {
        bail!("gamma_l {gamma_l} must be a finite non-negative float");
    }
    profile.validate_hook_layer(layer_idx)?;
    if mood_vec.len() != profile.d_model {
        bail!(
            "mood_vec len {} != model d_model {}",
            mood_vec.len(),
            profile.d_model
        );
    }
    if h_l.is_empty() || !h_l.len().is_multiple_of(profile.d_model) {
        bail!(
            "hidden state buffer len {} is not a positive multiple of d_model {}",
            h_l.len(),
            profile.d_model
        );
    }
    if !mood_vec.iter().all(|v| v.is_finite()) {
        bail!("mood_vec contains non-finite values");
    }

    let gain = f64::from(alpha) * f64::from(gamma_l);
    let mut m_acc = [0.0_f64; 4];
    let (mc, mr) = mood_vec.as_chunks::<4>();
    for c in mc {
        for k in 0..4 {
            let m = f64::from(c[k]);
            m_acc[k] = m.mul_add(m, m_acc[k]);
        }
    }
    let mut mood_norm_sq = (m_acc[0] + m_acc[1]) + (m_acc[2] + m_acc[3]);
    for &v in mr {
        let m = f64::from(v);
        mood_norm_sq = m.mul_add(m, mood_norm_sq);
    }
    let mood_norm = mood_norm_sq.sqrt();
    if gain == 0.0 || mood_norm <= f64::from(NORM_EPS) {
        return Ok(());
    }
    for token_slice in h_l.chunks_exact_mut(profile.d_model) {
        // Fuse h_norm^2 and dot(h, m) into a single 4-lane pass and reuse mood_norm^2
        // via Pythagorean identity (4 passes -> 2 passes per decode frame).
        let mut h_acc = [0.0_f64; 4];
        let mut d_acc = [0.0_f64; 4];
        let (hc, hr) = token_slice.as_chunks::<4>();
        let (mc_tok, mr_tok) = mood_vec.as_chunks::<4>();
        for (ch, cm) in hc.iter().zip(mc_tok) {
            for k in 0..4 {
                let h = f64::from(ch[k]);
                let m = f64::from(cm[k]);
                h_acc[k] = h.mul_add(h, h_acc[k]);
                d_acc[k] = h.mul_add(m, d_acc[k]);
            }
        }
        let mut h_norm_sq = (h_acc[0] + h_acc[1]) + (h_acc[2] + h_acc[3]);
        let mut dot_hm = (d_acc[0] + d_acc[1]) + (d_acc[2] + d_acc[3]);
        for (&ch, &cm) in hr.iter().zip(mr_tok) {
            let h = f64::from(ch);
            let m = f64::from(cm);
            h_norm_sq = h.mul_add(h, h_norm_sq);
            dot_hm = h.mul_add(m, dot_hm);
        }
        let h_norm = h_norm_sq.sqrt();
        if h_norm <= f64::from(NORM_EPS) {
            continue;
        }
        let inv_h = 1.0_f64 / h_norm;
        let m_par = dot_hm * inv_h;
        let m_perp_norm = m_par.mul_add(-m_par, mood_norm_sq).max(0.0).sqrt();
        if m_perp_norm <= f64::from(NORM_EPS) {
            continue;
        }
        let max_step = h_norm * f64::from(MAX_REL_NUDGE_RATIO);
        let eff_step = (gain * m_perp_norm).min(max_step);
        let theta = (eff_step * inv_h).atan();
        let (sin_t, cos_t) = theta.sin_cos();
        let inv_perp = 1.0_f64 / m_perp_norm;

        for (h, &m) in token_slice.iter_mut().zip(mood_vec) {
            let u_h = f64::from(*h) * inv_h;
            let u_perp = m_par.mul_add(-u_h, f64::from(m)) * inv_perp;
            *h = (h_norm * cos_t.mul_add(u_h, sin_t * u_perp)) as f32;
        }
    }
    Ok(())
}

fn silu(x: f32) -> f32 {
    x / (1.0_f32 + (-x).exp())
}

fn read_f32_tensor(st: &SafeTensors<'_>, name: &str) -> Result<(Vec<f32>, Vec<usize>)> {
    let t = st
        .tensor(name)
        .with_context(|| format!("Missing tensor '{name}' in Head B safetensors"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_bounds_and_plane_rotation_preserve_norm() {
        assert!(MODEL_100M.validate_hook_layer(3).is_ok());
        assert!(MODEL_100M.validate_hook_layer(5).is_err());
        assert!(MODEL_18M.validate_hook_layer(4).is_ok());
        assert!(MODEL_18M.validate_hook_layer(6).is_err());

        let mut h = vec![0.0_f32; MODEL_100M.d_model];
        h[0] = 2.0_f32;
        let mut mood = vec![0.0_f32; MODEL_100M.d_model];
        mood[1] = 10.0_f32;
        apply_hidden_hook(
            &mut h,
            &HiddenHookParams {
                mood_vec: &mood,
                alpha: 1.0,
                gamma_l: 1.0,
                layer_idx: 3,
                profile: &MODEL_100M,
            },
        )
        .expect("valid hook");
        let new_norm = h.iter().map(|v| v * v).sum::<f32>().sqrt();
        assert!((new_norm - 2.0).abs() < 1e-5);
        assert!((0.25..=0.31).contains(&h[1]));
    }
}
