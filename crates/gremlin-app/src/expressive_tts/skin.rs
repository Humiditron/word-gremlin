/*
######################################################
||                                                  ||
||  File:       skin.rs                             ||
||  Abstract:   Voice skin, steering, prompt cache. ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Expressive voice skin loader (`from_pack_bytes`), all 5 geometric/MLP
//! emotion steering modes (`bures`, `coral`, `tangent-zca`, `adain`, `mlp`),
//! and key-first in-RAM prompt conditioning cache.

use std::collections::HashMap;
use std::sync::OnceLock;

use anyhow::{bail, Context, Result};
use ptts::tts_model::{TTSModel, TTSState};
use safetensors::SafeTensors;
use serde::{Deserialize, Serialize};
use xn::{BackendQ, Tensor};

use crate::expressive_tts::hybrid::{HeadBMlp, HybridMode, HybridRuntimeConfig, ModelProfile};
use crate::expressive_tts::manifest::{VoiceManifest, DEFAULT_VAR_GAIN, EMOTION_AXES, IN_DIM};
use crate::expressive_tts::math::{
    bures_barycenter_steer, coral_align_frames, effective_convex_weights, frechet_mean_sphere,
    normalize_unit, spherical_exp, spherical_log, PromptDistView, SpeakerSubspace, ThinCovFactor,
};
use crate::expressive_tts::tags::{canonical_emotion, percent_to_tier, EmotionWeight};
use crate::skins::ExpressiveVoicePackBytes;

/// Steering algorithm used when mixing multiple emotions or slider weights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SteerMode {
    /// Gaussian Wasserstein-2 (Bures) barycenter + Tangent-Space ZCA centroid.
    #[default]
    Bures,
    /// Full-covariance CORAL alignment + Tangent-Space ZCA centroid.
    Coral,
    /// 1D speaker vector Tangent-Space ZCA + Fréchet mean geodesic shift only.
    TangentZca,
    /// Legacy diagonal per-channel `AdaIN` + Euclidean centroid delta + L2 lock.
    Adain,
}

impl SteerMode {
    /// Parses a steering mode name (`bures`, `coral`, `tangent-zca`, `adain`).
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` does not match a known steering mode.
    pub fn from_name(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bures" | "w2" | "wasserstein" => Ok(Self::Bures),
            "coral" => Ok(Self::Coral),
            "tangent-zca" | "tangent_zca" | "zca" | "frechet" => Ok(Self::TangentZca),
            "adain" | "legacy" | "legacy-adain" => Ok(Self::Adain),
            other => bail!(
                "Unknown steer_mode '{other}'. Expected one of: bures, coral, tangent-zca, adain"
            ),
        }
    }

    /// Returns the canonical lowercase label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bures => "bures",
            Self::Coral => "coral",
            Self::TangentZca => "tangent-zca",
            Self::Adain => "adain",
        }
    }
}

/// Serialized metadata identifying an anchor bucket and its chosen clip ID.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnchorMeta {
    pub bucket: String,
    pub id: String,
}

/// One loaded anchor embedding along with precomputed moments and a lazy covariance factor.
pub struct AnchorEntry {
    pub meta: AnchorMeta,
    pub frames: usize,
    pub emb: Vec<f32>,
    pub mean_f64: Vec<f64>,
    pub std_f32: Vec<f32>,
    cov: OnceLock<ThinCovFactor>,
}

impl AnchorEntry {
    /// Returns the anchor's covariance factor, computing it lazily on first access.
    #[must_use]
    pub fn cov(&self, emb_dim: usize) -> &ThinCovFactor {
        self.cov
            .get_or_init(|| compute_anchor_cov(&self.emb, self.frames, emb_dim, &self.mean_f64))
    }
}

/// Loaded multi-anchor expressive voice pack with optional `SpeakerSubspace`
/// and optional Head B (`HeadBMlp`).
pub struct LoadedExpressiveVoice {
    pub skin_id: String,
    pub manifest: VoiceManifest,
    pub emb_dim: usize,
    pub model_profile: ModelProfile,
    pub anchors: Vec<AnchorEntry>,
    pub subspace: Option<SpeakerSubspace>,
    pub head_b: Option<HeadBMlp>,
}

/// Steered prompt embedding and diagnostic metadata ready for tensor conversion.
pub struct SteeredResult {
    pub cond_vec: Vec<f32>,
    pub cond_frames: usize,
    pub anchor_bucket: String,
    pub anchor_id: String,
    pub primary_axis: String,
    pub mix_summary: String,
}

/// Cached primed Flow LM KV-cache state stored in RAM for zero-prefill reuse.
pub struct CachedPrompt<Q: BackendQ> {
    pub primed_state: TTSState<Q>,
    pub frames: usize,
    #[expect(dead_code, reason = "Retained for prompt-cache diagnostics")]
    pub anchor_bucket: String,
    #[expect(dead_code, reason = "Retained for prompt-cache diagnostics")]
    pub anchor_id: String,
    pub primary_axis: String,
    pub mix_summary: String,
    #[expect(dead_code, reason = "Retained for prompt-cache diagnostics")]
    pub is_mixed: bool,
}

/// In-RAM primed Flow LM KV-cache prompt cache with key-first lookup.
pub struct PromptCache<Q: BackendQ> {
    pub entries: HashMap<String, CachedPrompt<Q>>,
    pub hits: usize,
    pub misses: usize,
}

impl<Q: BackendQ> PromptCache<Q> {
    /// Creates an empty prompt cache.
    #[must_use]
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            hits: 0,
            misses: 0,
        }
    }
}

impl<Q: BackendQ<T = f32, B = xn::CpuDevice>> PromptCache<Q> {
    /// Returns a cached primed KV-cache state or steers, runs `prompt_audio` once,
    /// and caches the result on a miss.
    ///
    /// # Errors
    ///
    /// Returns an error if steering, tensor creation, or `prompt_audio` fails.
    pub fn get_or_build(
        &mut self,
        skin: &LoadedExpressiveVoice,
        model: &TTSModel<Q>,
        mix_req: (&[EmotionWeight], f32, SteerMode),
    ) -> Result<(&CachedPrompt<Q>, bool)> {
        let (mix, mix_gain, steer_mode) = mix_req;
        let key = skin.cache_key_for_mix(mix, mix_gain, steer_mode);
        if self.entries.contains_key(&key) {
            self.hits += 1;
            return Ok((&self.entries[&key], true));
        }

        self.misses += 1;
        let steered = skin.steer_mix(mix, mix_gain, steer_mode)?;
        let cond_tensor = Tensor::from_vec(
            steered.cond_vec,
            (1, steered.cond_frames, skin.emb_dim),
            model.device(),
        )?;
        let mut primed_state =
            model.init_flow_lm_state(1, model.voice_prompt_len(steered.cond_frames))?;
        model.prompt_audio(&mut primed_state, &cond_tensor)?;
        let is_mixed = mix.iter().filter(|e| e.percent > 0).count() > 1 && mix_gain > 0.0;
        self.entries.insert(
            key.clone(),
            CachedPrompt {
                primed_state,
                frames: steered.cond_frames,
                anchor_bucket: steered.anchor_bucket,
                anchor_id: steered.anchor_id,
                primary_axis: steered.primary_axis,
                mix_summary: steered.mix_summary,
                is_mixed,
            },
        );
        Ok((&self.entries[&key], false))
    }
}

impl<Q: BackendQ> Default for PromptCache<Q> {
    fn default() -> Self {
        Self::new()
    }
}

fn compute_anchor_mean_std(emb: &[f32], frames: usize, emb_dim: usize) -> (Vec<f64>, Vec<f32>) {
    let active = frames.saturating_sub(2).max(1);
    let mut mean = vec![0.0_f64; emb_dim];
    for f in 0..active {
        let slice = &emb[f * emb_dim..(f + 1) * emb_dim];
        for (m, &v) in mean.iter_mut().zip(slice) {
            *m += f64::from(v);
        }
    }
    let inv_active = 1.0 / active as f64;
    for m in &mut mean {
        *m *= inv_active;
    }

    let mut var = vec![0.0_f64; emb_dim];
    for f in 0..active {
        let slice = &emb[f * emb_dim..(f + 1) * emb_dim];
        for ((vr, &v), &m) in var.iter_mut().zip(slice).zip(&mean) {
            let d = f64::from(v) - m;
            *vr = d.mul_add(d, *vr);
        }
    }
    let std: Vec<f32> = var
        .into_iter()
        .map(|vr| ((vr * inv_active).sqrt() as f32).max(1e-4))
        .collect();
    (mean, std)
}

fn compute_anchor_cov(emb: &[f32], frames: usize, emb_dim: usize, mean: &[f64]) -> ThinCovFactor {
    let active = frames.saturating_sub(2).max(1);
    let mut centered = Vec::with_capacity(active * emb_dim);
    for f in 0..active {
        let slice = &emb[f * emb_dim..(f + 1) * emb_dim];
        for (&v, &m) in slice.iter().zip(mean) {
            centered.push(f64::from(v) - m);
        }
    }
    let denom = (active.saturating_sub(1)).max(1) as f64;
    ThinCovFactor::from_centered_rows(&centered, active, emb_dim, denom, 1e-2)
}

fn read_f32_tensor(st: &SafeTensors<'_>, name: &str) -> Result<(Vec<f32>, Vec<usize>)> {
    let t = st.tensor(name)?;
    let vals = t
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect();
    Ok((vals, t.shape().to_vec()))
}

fn read_i64_tensor(st: &SafeTensors<'_>, name: &str) -> Result<Vec<i64>> {
    let t = st.tensor(name)?;
    Ok(t.data()
        .as_chunks::<8>()
        .0
        .iter()
        .map(|b| i64::from_le_bytes(*b))
        .collect())
}

impl LoadedExpressiveVoice {
    /// Loads a verified expressive voice pack directly from `.wgs` memory slices.
    ///
    /// # Errors
    ///
    /// Returns an error if the manifest, anchor safetensors, Head A, or Head B fails validation.
    pub fn from_pack_bytes(pack: &ExpressiveVoicePackBytes) -> Result<Self> {
        let manifest = VoiceManifest::from_json_bytes(&pack.manifest_json)?;
        let spec = manifest.model_spec()?;
        let st = SafeTensors::deserialize(&pack.anchor_bytes)
            .with_context(|| format!("Invalid anchor.safetensors in {}.wgs", pack.skin_id))?;

        let anchor_frames = read_i64_tensor(&st, "anchor_frames")?;
        let (anchor_embs_flat, emb_shape) = read_f32_tensor(&st, "anchor_embs_flat")?;
        let metas: Vec<AnchorMeta> = serde_json::from_slice(st.tensor("anchor_meta_json")?.data())?;

        if emb_shape.len() != 2 || emb_shape[1] != spec.emb_dim {
            bail!(
                "{}.wgs anchor.safetensors has emb_dim {:?}, expected {} for {}",
                pack.skin_id,
                emb_shape.get(1),
                spec.emb_dim,
                spec.label
            );
        }
        let emb_dim = emb_shape[1];
        let k = anchor_frames.len();
        if k == 0 || metas.len() != k {
            bail!("Corrupt anchor bank metadata in {}.wgs", pack.skin_id);
        }

        let mut anchors = Vec::with_capacity(k);
        let mut frame_cursor = 0usize;

        for (i, meta) in metas.into_iter().enumerate() {
            let frames = anchor_frames[i] as usize;
            let start = frame_cursor * emb_dim;
            let end = (frame_cursor + frames) * emb_dim;
            if end > anchor_embs_flat.len() {
                bail!("Anchor {i} slice exceeds anchor_embs_flat length");
            }
            let emb = anchor_embs_flat[start..end].to_vec();
            let (mean_f64, std_f32) = compute_anchor_mean_std(&emb, frames, emb_dim);
            anchors.push(AnchorEntry {
                meta,
                frames,
                emb,
                mean_f64,
                std_f32,
                cov: OnceLock::new(),
            });
            frame_cursor += frames;
        }

        let subspace = if spec.has_low_rank_speaker_proj() {
            load_speaker_subspace(&st, &pack.skin_id, emb_dim, spec.latent_dim())?
        } else {
            None
        };
        let model_profile = ModelProfile::for_kind(spec.kind);
        let head_b = match pack.head_b_bytes.as_deref() {
            Some(bytes) => Some(HeadBMlp::from_bytes(
                bytes,
                &model_profile,
                &format!("{}.wgs:voice/head_b.safetensors", pack.skin_id),
            )?),
            None => None,
        };

        Ok(Self {
            skin_id: pack.skin_id.clone(),
            manifest,
            emb_dim,
            model_profile,
            anchors,
            subspace,
            head_b,
        })
    }

    /// Predicts the anchored, L2-clamped Head B hidden-state `mood_vec`.
    ///
    /// # Errors
    ///
    /// Returns an error if Head B is absent or forward inference fails.
    pub fn predict_head_b_mood(&self, sliders: &[u8; IN_DIM]) -> Result<Vec<f32>> {
        let head = self.head_b.as_ref().with_context(|| {
            format!(
                "Expressive voice '{}.wgs' does not include head_b.safetensors",
                self.skin_id
            )
        })?;
        head.predict_mood_vec(sliders)
    }

    /// Finds an anchor by bucket name, defaulting to `neutral_mid` or the first anchor.
    #[must_use]
    pub fn find_bucket(&self, bucket: &str) -> &AnchorEntry {
        self.anchors
            .iter()
            .find(|a| a.meta.bucket == bucket)
            .or_else(|| self.anchors.iter().find(|a| a.meta.bucket == "neutral_mid"))
            .unwrap_or(&self.anchors[0])
    }

    /// Computes a deterministic prompt cache key without running steering math.
    #[must_use]
    pub fn cache_key_for_mix(
        &self,
        mix: &[EmotionWeight],
        mix_gain: f32,
        steer_mode: SteerMode,
    ) -> String {
        let resolved = self.resolve_mix(mix);
        if resolved.is_empty() {
            return self.find_bucket("neutral_mid").meta.bucket.clone();
        }
        if resolved.len() == 1 || mix_gain <= 0.0 {
            return resolved[0].0.meta.bucket.clone();
        }
        // Bucket multi-emotion percentages to 25% steps so minor LLM jitter (e.g. 65% vs 70%)
        // reuses the primed Flow LM KV state instead of re-running Bures + prompt_audio.
        let summary = resolved
            .iter()
            .map(|r| format!("{} {}%", r.2, quantize_mix_percent(r.1)))
            .collect::<Vec<_>>()
            .join(" + ");
        format!("{summary}|g={mix_gain:.2}|m={}", steer_mode.as_str())
    }

    /// Steers a prompt embedding from one or more [`EmotionWeight`] entries.
    ///
    /// # Errors
    ///
    /// Returns an error if steering math fails.
    pub fn steer_mix(
        &self,
        mix: &[EmotionWeight],
        mix_gain: f32,
        steer_mode: SteerMode,
    ) -> Result<SteeredResult> {
        let resolved = self.resolve_mix(mix);
        if resolved.is_empty() {
            let base = self.find_bucket("neutral_mid");
            return Ok(SteeredResult {
                cond_vec: base.emb.clone(),
                cond_frames: base.frames,
                anchor_bucket: base.meta.bucket.clone(),
                anchor_id: base.meta.id.clone(),
                primary_axis: "neutral".to_string(),
                mix_summary: "neutral 50%".to_string(),
            });
        }

        let primary = resolved[0].0;
        let primary_axis = resolved[0].2.to_string();
        let summary = resolved
            .iter()
            .map(|r| r.3.as_str())
            .collect::<Vec<_>>()
            .join(" + ");

        if resolved.len() == 1 || mix_gain <= 0.0 {
            return Ok(SteeredResult {
                cond_vec: primary.emb.clone(),
                cond_frames: primary.frames,
                anchor_bucket: primary.meta.bucket.clone(),
                anchor_id: primary.meta.id.clone(),
                primary_axis,
                mix_summary: summary,
            });
        }

        let raw_weights: Vec<f64> = resolved.iter().map(|r| f64::from(r.1)).collect();
        let eff_weights = effective_convex_weights(&raw_weights, f64::from(mix_gain));

        let steered = if let Some(ref sub) = self.subspace {
            steer_mix_in_subspace(sub, &resolved, &eff_weights, steer_mode)?
        } else {
            let mean_refs: Vec<&[f64]> = resolved.iter().map(|r| r.0.mean_f64.as_slice()).collect();
            match steer_mode {
                SteerMode::Bures => {
                    let target_mean = mix_centroid_frechet(&mean_refs, &eff_weights, self.emb_dim);
                    let prompts: Vec<PromptDistView<'_>> = resolved
                        .iter()
                        .zip(&eff_weights)
                        .map(|(r, &w)| PromptDistView {
                            emb: &r.0.emb,
                            total_frames: r.0.frames,
                            mean: &r.0.mean_f64,
                            weight: w,
                        })
                        .collect();
                    bures_barycenter_steer(&prompts, self.emb_dim, &target_mean)
                }
                SteerMode::Coral => {
                    let target_mean = mix_centroid_frechet(&mean_refs, &eff_weights, self.emb_dim);
                    let sec_covs: Vec<(&ThinCovFactor, f64)> = resolved[1..]
                        .iter()
                        .zip(&eff_weights[1..])
                        .map(|(r, &w)| (r.0.cov(self.emb_dim), w))
                        .collect();
                    let var_strength = (DEFAULT_VAR_GAIN * 2.0).clamp(0.0, 1.0);
                    coral_align_frames(
                        &primary.emb,
                        primary.frames,
                        self.emb_dim,
                        &primary.mean_f64,
                        primary.cov(self.emb_dim),
                        &target_mean,
                        &sec_covs,
                        var_strength,
                    )
                }
                SteerMode::TangentZca => {
                    let target_mean = mix_centroid_frechet(&mean_refs, &eff_weights, self.emb_dim);
                    apply_tangent_zca_frame_shift(
                        &primary.emb,
                        primary.frames,
                        self.emb_dim,
                        &primary.mean_f64,
                        &target_mean,
                    )
                }
                SteerMode::Adain => steer_legacy_adain(&resolved, self.emb_dim, mix_gain),
            }
        };

        Ok(SteeredResult {
            cond_vec: steered,
            cond_frames: primary.frames,
            anchor_bucket: primary.meta.bucket.clone(),
            anchor_id: primary.meta.id.clone(),
            primary_axis,
            mix_summary: summary,
        })
    }

    /// Validates that Head B is loaded and `hook_layer` matches when required by `hybrid_mode`.
    ///
    /// # Errors
    ///
    /// Returns an error if Head B is missing or `hook_layer` mismatches.
    pub fn ensure_modes_ready(
        &self,
        _steer_mode: SteerMode,
        hybrid_cfg: &HybridRuntimeConfig,
    ) -> Result<()> {
        if matches!(
            hybrid_cfg.mode,
            HybridMode::NudgeOnly | HybridMode::DualHybrid
        ) {
            let head = self.head_b.as_ref().with_context(|| {
                format!(
                    "Expressive voice '{}.wgs' missing Head B for hybrid_mode={}",
                    self.skin_id,
                    hybrid_cfg.mode.as_str()
                )
            })?;
            if head
                .hook_layer()
                .is_some_and(|ckpt_layer| ckpt_layer != hybrid_cfg.hook_layer)
            {
                bail!(
                    "Head B in '{}.wgs' was trained for hook_layer={:?}, but manifest requests hook_layer={}",
                    self.skin_id,
                    head.hook_layer(),
                    hybrid_cfg.hook_layer
                );
            }
        }
        Ok(())
    }

    fn resolve_mix(&self, mix: &[EmotionWeight]) -> Vec<(&AnchorEntry, f32, &'static str, String)> {
        let mut resolved = Vec::new();
        for item in mix {
            if item.percent == 0 {
                continue;
            }
            let axis = canonical_emotion(&item.emotion);
            let scaled_pct = (f32::from(item.percent) * self.manifest.emotion_intensity_scale(axis))
                .round()
                .clamp(1.0, 100.0) as u8;
            let tier = percent_to_tier(scaled_pct);
            let bucket = format!("{axis}_{tier}");
            let anchor = self.find_bucket(&bucket);
            resolved.push((
                anchor,
                f32::from(item.percent),
                axis,
                format!("{axis} {}%", item.percent),
            ));
        }
        resolved.sort_by(|a, b| b.1.total_cmp(&a.1));
        resolved
    }
}

fn mix_centroid_frechet(vectors: &[&[f64]], eff_weights: &[f64], dim: usize) -> Vec<f64> {
    if vectors.is_empty() || dim == 0 {
        return vec![0.0_f64; dim];
    }
    if vectors.len() == 1 {
        return vectors[0].to_vec();
    }
    let mut units = Vec::with_capacity(vectors.len());
    let mut norms = Vec::with_capacity(vectors.len());
    for &v in vectors {
        let (u, n) = normalize_unit(v);
        units.push(u);
        norms.push(n.max(1e-6));
    }
    let unit_refs: Vec<&[f64]> = units.iter().map(Vec::as_slice).collect();
    let karcher = frechet_mean_sphere(&unit_refs, eff_weights, dim);
    let log_norm: f64 = norms
        .iter()
        .zip(eff_weights)
        .map(|(&r, &w)| w * r.ln())
        .sum();
    let target_norm = log_norm.exp();
    karcher.into_iter().map(|v| v * target_norm).collect()
}

fn steer_mix_in_subspace(
    sub: &SpeakerSubspace,
    resolved: &[(&AnchorEntry, f32, &'static str, String)],
    eff_weights: &[f64],
    steer_mode: SteerMode,
) -> Result<Vec<f32>> {
    let z_dim = sub.latent_dim();
    let mut z_embs = Vec::with_capacity(resolved.len());
    let mut z_means = Vec::with_capacity(resolved.len());
    let mut z_stds = Vec::with_capacity(resolved.len());

    for r in resolved {
        let z = sub.project_frames(&r.0.emb, r.0.frames)?;
        let (m, s) = compute_anchor_mean_std(&z, r.0.frames, z_dim);
        z_embs.push(z);
        z_means.push(m);
        z_stds.push(s);
    }

    let primary_frames = resolved[0].0.frames;
    let mean_refs: Vec<&[f64]> = z_means.iter().map(Vec::as_slice).collect();
    let target_mean = mix_centroid_frechet(&mean_refs, eff_weights, z_dim);

    let steered_z = match steer_mode {
        SteerMode::Bures => {
            let prompts: Vec<PromptDistView<'_>> = resolved
                .iter()
                .enumerate()
                .map(|(i, r)| PromptDistView {
                    emb: &z_embs[i],
                    total_frames: r.0.frames,
                    mean: &z_means[i],
                    weight: eff_weights[i],
                })
                .collect();
            bures_barycenter_steer(&prompts, z_dim, &target_mean)
        }
        SteerMode::Coral => {
            let z_covs: Vec<ThinCovFactor> = resolved
                .iter()
                .enumerate()
                .map(|(i, r)| compute_anchor_cov(&z_embs[i], r.0.frames, z_dim, &z_means[i]))
                .collect();
            let sec_covs: Vec<(&ThinCovFactor, f64)> = z_covs[1..]
                .iter()
                .zip(&eff_weights[1..])
                .map(|(c, &w)| (c, w))
                .collect();
            let var_strength = (DEFAULT_VAR_GAIN * 2.0).clamp(0.0, 1.0);
            coral_align_frames(
                &z_embs[0],
                primary_frames,
                z_dim,
                &z_means[0],
                &z_covs[0],
                &target_mean,
                &sec_covs,
                var_strength,
            )
        }
        SteerMode::TangentZca => apply_tangent_zca_frame_shift(
            &z_embs[0],
            primary_frames,
            z_dim,
            &z_means[0],
            &target_mean,
        ),
        SteerMode::Adain => steer_latent_adain(
            &z_embs[0],
            primary_frames,
            z_dim,
            &AdainStats {
                z_means: &z_means,
                z_stds: &z_stds,
                eff_weights,
            },
        ),
    };

    sub.lift_frames(&steered_z, primary_frames)
}

struct AdainStats<'a> {
    z_means: &'a [Vec<f64>],
    z_stds: &'a [Vec<f32>],
    eff_weights: &'a [f64],
}

fn steer_latent_adain(
    primary_z: &[f32],
    primary_frames: usize,
    z_dim: usize,
    stats: &AdainStats<'_>,
) -> Vec<f32> {
    let AdainStats {
        z_means,
        z_stds,
        eff_weights,
    } = *stats;
    let mut delta_mean = vec![0.0_f32; z_dim];
    let mut log_std_ratio = vec![0.0_f32; z_dim];
    for i in 1..z_means.len() {
        let w = eff_weights[i] as f32;
        for d in 0..z_dim {
            delta_mean[d] = w.mul_add(z_means[i][d] as f32 - z_means[0][d] as f32, delta_mean[d]);
            let ratio = (z_stds[i][d] / z_stds[0][d]).clamp(0.5, 2.0);
            log_std_ratio[d] = w.mul_add(ratio.ln(), log_std_ratio[d]);
        }
    }

    let mut steered = primary_z.to_vec();
    let active_frames = primary_frames.saturating_sub(2).max(1);
    for f in 0..active_frames {
        let frame = &mut steered[f * z_dim..(f + 1) * z_dim];
        let orig_norm = frame.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        for d in 0..z_dim {
            let std_scale = (DEFAULT_VAR_GAIN * log_std_ratio[d])
                .clamp(-0.25, 0.25)
                .exp();
            let p_mean = z_means[0][d] as f32;
            let centered = frame[d] - p_mean;
            frame[d] = p_mean + centered.mul_add(std_scale, delta_mean[d]);
        }
        let new_norm = frame.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        let scale = orig_norm / new_norm;
        for v in frame.iter_mut() {
            *v *= scale;
        }
    }
    steered
}

fn apply_tangent_zca_frame_shift(
    primary_emb: &[f32],
    total_frames: usize,
    emb_dim: usize,
    primary_mean: &[f64],
    target_mean: &[f64],
) -> Vec<f32> {
    let mut out = primary_emb.to_vec();
    let active_frames = total_frames.saturating_sub(2).max(1);
    let (src_unit, src_norm) = normalize_unit(primary_mean);
    let (tgt_unit, tgt_norm) = normalize_unit(target_mean);
    let geodesic = spherical_log(&src_unit, &tgt_unit);
    let norm_ratio = if src_norm > 1e-6 {
        tgt_norm / src_norm
    } else {
        1.0
    };

    for f in 0..active_frames {
        let frame = &mut out[f * emb_dim..(f + 1) * emb_dim];
        let frame_f64: Vec<f64> = frame.iter().map(|&v| f64::from(v)).collect();
        let (frame_unit, orig_norm) = normalize_unit(&frame_f64);
        let dot: f64 = frame_unit.iter().zip(&geodesic).map(|(&p, &u)| p * u).sum();
        let proj_tan: Vec<f64> = frame_unit
            .iter()
            .zip(&geodesic)
            .map(|(&p, &u)| dot.mul_add(-p, u))
            .collect();
        let moved = spherical_exp(&frame_unit, &proj_tan);
        let new_norm = orig_norm * norm_ratio;
        for (dst, &v) in frame.iter_mut().zip(&moved) {
            *dst = (v * new_norm) as f32;
        }
    }
    out
}

fn steer_legacy_adain(
    resolved: &[(&AnchorEntry, f32, &'static str, String)],
    emb_dim: usize,
    mix_gain: f32,
) -> Vec<f32> {
    let primary = resolved[0].0;
    let total_w: f32 = resolved.iter().map(|r| r.1).sum::<f32>().max(1.0);
    let mut delta_mean = vec![0.0f32; emb_dim];
    let mut log_std_ratio = vec![0.0f32; emb_dim];

    for &(sec_anchor, raw_w, _, _) in &resolved[1..] {
        let w = raw_w / total_w;
        for d in 0..emb_dim {
            delta_mean[d] = w.mul_add(
                sec_anchor.mean_f64[d] as f32 - primary.mean_f64[d] as f32,
                delta_mean[d],
            );
            let ratio = (sec_anchor.std_f32[d] / primary.std_f32[d]).clamp(0.5, 2.0);
            log_std_ratio[d] = w.mul_add(ratio.ln(), log_std_ratio[d]);
        }
    }

    let mut steered = primary.emb.clone();
    let active_frames = primary.frames.saturating_sub(2).max(1);
    for f in 0..active_frames {
        let frame = &mut steered[f * emb_dim..(f + 1) * emb_dim];
        let orig_norm = frame.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        for d in 0..emb_dim {
            let std_scale = (DEFAULT_VAR_GAIN * log_std_ratio[d])
                .clamp(-0.25, 0.25)
                .exp();
            let p_mean = primary.mean_f64[d] as f32;
            let centered = frame[d] - p_mean;
            frame[d] = mix_gain.mul_add(delta_mean[d], centered.mul_add(std_scale, p_mean));
        }
        let new_norm = frame.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
        let scale = orig_norm / new_norm;
        for v in frame.iter_mut() {
            *v *= scale;
        }
    }
    steered
}

/// Converts a tagged [`EmotionWeight`] mix into an 11-axis `0..=255` slider vector.
#[must_use]
pub fn mix_to_sliders(manifest: &VoiceManifest, mix: &[EmotionWeight]) -> [u8; IN_DIM] {
    let mut sliders = [0u8; IN_DIM];
    for item in mix {
        if item.percent == 0 {
            continue;
        }
        let axis = canonical_emotion(&item.emotion);
        if let Some(idx) = EMOTION_AXES.iter().position(|&a| a == axis) {
            let scaled_pct = (f32::from(item.percent.min(100))
                * manifest.emotion_intensity_scale(axis))
            .clamp(0.0, 100.0);
            let val = (scaled_pct * 2.55_f32).round().clamp(0.0, 255.0) as u8;
            sliders[idx] = sliders[idx].max(val);
        }
    }
    if sliders[1..].iter().all(|&v| v == 0) {
        sliders[0] = 0;
    }
    sliders
}

fn quantize_mix_percent(pct: f32) -> u8 {
    (((pct / 25.0).round().clamp(1.0, 4.0)) as u8) * 25
}

fn load_speaker_subspace(
    st: &SafeTensors<'_>,
    skin_id: &str,
    emb_dim: usize,
    latent_dim: usize,
) -> Result<Option<SpeakerSubspace>> {
    let Ok((w_spk, w_shape)) = read_f32_tensor(st, "speaker_proj_weight") else {
        tracing::info!(
            skin = %skin_id,
            latent_dim,
            "Expressive voice pack predates speaker_proj_weight metadata; using ambient steering"
        );
        return Ok(None);
    };
    if w_shape != [emb_dim, latent_dim] {
        bail!(
            "{skin_id}.wgs anchor.safetensors has speaker_proj_weight shape {w_shape:?}, expected [{emb_dim}, {latent_dim}]"
        );
    }
    Ok(Some(SpeakerSubspace::from_weight(
        &w_spk, emb_dim, latent_dim,
    )?))
}

#[cfg(test)]
mod tests {
    use super::quantize_mix_percent;

    #[test]
    fn quantize_mix_percent_buckets_nearby_llm_weights() {
        assert_eq!(quantize_mix_percent(10.0), 25);
        assert_eq!(quantize_mix_percent(30.0), 25);
        assert_eq!(quantize_mix_percent(35.0), 25);
        assert_eq!(quantize_mix_percent(45.0), 50);
        assert_eq!(quantize_mix_percent(65.0), 75);
        assert_eq!(quantize_mix_percent(70.0), 75);
        assert_eq!(quantize_mix_percent(95.0), 100);
    }
}
