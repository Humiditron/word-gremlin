/*
######################################################
||                                                  ||
||  File:       synth.rs                            ||
||  Abstract:   Flow LM synthesis & tagged streams. ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Core Pocket TTS flow-matching synthesis loop with `SPEC-TTS-HYBRID-001`
//! Flow LM middle-layer hook, live pace tracking, cancellation, and DSP polish.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Result, bail};
use ptts::tts_model::{TTSModel, TTSState};
use xn::{BackendQ, Tensor};

use crate::expressive_tts::dsp::MasterProfile;
use crate::expressive_tts::hybrid::{
    ALPHA_MAX, ALPHA_MIN, ActiveHiddenNudge, HiddenHookParams, HybridMode, HybridRuntimeConfig,
    apply_hidden_hook, step_envelope,
};
use crate::expressive_tts::manifest::SAMPLE_RATE;
use crate::expressive_tts::rng::{CpuNoiseRng, RngConfig};
use crate::expressive_tts::skin::{
    CachedPrompt, LoadedExpressiveVoice, PromptCache, SteerMode, mix_to_sliders,
};
use crate::expressive_tts::skin_fx::{SkinFxConfig, apply_post_synth_fx};
use crate::expressive_tts::tags::{
    ClauseBreak, ClauseChunk, EmotionWeight, canonical_emotion, parse_tagged_stream,
    prepare_text_for_tts, split_inner_clauses,
};

/// Maximum queued Mimi latents decoded together in one batched call.
pub const MIMI_DECODE_BATCH: usize = 16;
const LATENT_QUEUE_CAP: usize = 32;

/// Clones a primed Flow LM KV-cache state into a fresh buffer sized for `seq_budget`.
///
/// Uses `FlowLMState::new` so it compiles against `ptts v0.10.0` (private `pending_bos_out`).
///
/// # Errors
///
/// Returns an error if the filled prefix exceeds `seq_budget` or tensor allocation fails.
pub fn clone_tts_state_with_budget<Q: BackendQ>(
    primed: &TTSState<Q>,
    seq_budget: usize,
) -> Result<TTSState<Q>> {
    let transformer_state = primed
        .flow_lm_state
        .transformer_state
        .with_seq_budget(seq_budget)?;
    Ok(TTSState {
        flow_lm_state: ptts::flow_lm::FlowLMState::new(
            transformer_state,
            primed.flow_lm_state.conditions.clone(),
        ),
    })
}

/// Smooth onset temperature ramp over the first four 80 ms decode frames.
#[must_use]
pub const fn temp_onset_envelope(step: usize) -> f32 {
    match step {
        0 => 0.50,
        1 => 0.70,
        2 => 0.85,
        3 => 0.95,
        _ => 1.00,
    }
}

/// Synthesizes raw mono 24 kHz PCM audio from a cached primed Flow LM KV state,
/// pipelining Flow LM generation and batched Mimi decoding across two threads.
///
/// Checks `stop` between decode steps and decoder batches so `tts_stop` cancels cleanly.
///
/// # Errors
///
/// Returns an error if text preparation, KV cloning, flow generation, hook
/// validation, or Mimi decoding fails.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit synthesis parameters avoid wrapper indirection"
)]
pub fn synthesize_from_primed_state_with_nudge<Q: BackendQ<T = f32, B = xn::CpuDevice>>(
    model: &TTSModel<Q>,
    primed_state: &TTSState<Q>,
    cond_frames: usize,
    text: &str,
    seed: u64,
    temperature: f32,
    rng_cfg: RngConfig,
    nudge: Option<&ActiveHiddenNudge<'_>>,
    stop: &AtomicBool,
) -> Result<(Vec<f32>, usize)> {
    let (prepared, frames_after_eos) = prepare_text_for_tts(text)?;
    let tokens = model.flow_lm.conditioner.tokenize(&prepared)?;
    let max_gen_frames = ptts::plan::frame_budget(tokens.len(), 12.5).max(40);

    let budget = model.voice_prompt_len(cond_frames) + tokens.len() + max_gen_frames + 4;
    let mut state = clone_tts_state_with_budget(primed_state, budget)?;
    model.prompt_text(&mut state, &tokens)?;

    let mut rng = CpuNoiseRng::new(seed, temperature * temp_onset_envelope(0), rng_cfg);
    let mut eos_policy = ptts::plan::EosPolicy::new(frames_after_eos);
    let mut prev_lat: Option<Tensor<f32, xn::CpuDevice>> = None;
    let mut gen_frames = 0usize;

    let pcm = std::thread::scope(|scope| -> Result<Vec<f32>> {
        let (lat_tx, lat_rx) =
            std::sync::mpsc::sync_channel::<Tensor<f32, xn::CpuDevice>>(LATENT_QUEUE_CAP);

        let decode_handle =
            scope.spawn(move || decode_latent_batches(model, &lat_rx, stop, max_gen_frames));

        let flow_res = run_flow_loop(
            model,
            &mut state,
            &mut rng,
            &mut eos_policy,
            &mut prev_lat,
            &mut gen_frames,
            max_gen_frames,
            temperature,
            nudge,
            &lat_tx,
            stop,
        );

        drop(lat_tx);
        let decoded = decode_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Mimi decoder worker thread panicked"))?;
        flow_res?;
        decoded
    })?;

    if stop.load(Ordering::Relaxed) {
        return Ok((Vec::new(), 0));
    }
    if gen_frames == 0 || pcm.is_empty() {
        bail!("Flow LM generated 0 latent frames");
    }

    Ok((pcm, gen_frames))
}

struct ClauseTiming {
    ms_per_word: f32,
    voiced_s: f32,
    internal_gap_ms: Option<f32>,
}

struct PaceTracker {
    pace_ema_ms: f32,
    gap_ema_ms: f32,
    alpha: f32,
}

impl PaceTracker {
    const TRIM_KEPT_MS: f32 = 45.0;

    const fn new() -> Self {
        Self {
            pace_ema_ms: 280.0,
            gap_ema_ms: 140.0,
            alpha: 0.35,
        }
    }

    fn update(&mut self, timing: &ClauseTiming) {
        self.pace_ema_ms = self
            .alpha
            .mul_add(timing.ms_per_word, (1.0 - self.alpha) * self.pace_ema_ms);
        if let Some(gap_ms) = timing.internal_gap_ms {
            let clamped = gap_ms.clamp(60.0, 400.0);
            self.gap_ema_ms = self
                .alpha
                .mul_add(clamped, (1.0 - self.alpha) * self.gap_ema_ms);
        }
    }

    fn rhythm_beat_ms(&self) -> f32 {
        0.70_f32.mul_add(self.pace_ema_ms, 0.30 * (self.gap_ema_ms * 1.8))
    }

    fn breath_scale(voiced_s: f32) -> f32 {
        0.35_f32.mul_add(1.0 - (-voiced_s.max(0.0) / 1.8).exp(), 0.85)
    }

    fn inner_pause_ms(&self, brk: ClauseBreak, voiced_s: f32) -> usize {
        let beat = self.rhythm_beat_ms() * Self::breath_scale(voiced_s);
        let target_total = match brk {
            ClauseBreak::Sentence => (1.50 * beat).clamp(280.0, 520.0),
            ClauseBreak::End => return 0,
        };
        (target_total - Self::TRIM_KEPT_MS).max(40.0).round() as usize
    }

    fn segment_pause_ms(
        &self,
        voice: &LoadedExpressiveVoice,
        pause_weights: &[(&str, f32)],
        seg_voiced_s: f32,
    ) -> usize {
        let beat = self.rhythm_beat_ms() * Self::breath_scale(seg_voiced_s);
        let mood_ratio =
            (voice.manifest.blend_mood_pause_ms(pause_weights) as f32 / 260.0).clamp(0.75, 1.25);
        let target_total = (1.75 * beat * mood_ratio).clamp(300.0, 600.0);
        (target_total - Self::TRIM_KEPT_MS).max(80.0).round() as usize
    }
}

fn analyze_and_trim_clause(pcm: &mut Vec<f32>, word_count: usize, trim_tail: bool) -> ClauseTiming {
    let win = (SAMPLE_RATE / 100).max(1);
    let n_frames = pcm.len() / win;
    if n_frames < 4 {
        return ClauseTiming {
            ms_per_word: 280.0,
            voiced_s: 0.5,
            internal_gap_ms: None,
        };
    }

    let mut db_frames = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let slice = &pcm[f * win..(f + 1) * win];
        let sum_sq: f32 = slice.iter().map(|&s| s * s).sum();
        let rms = (sum_sq / win as f32 + 1e-12).sqrt();
        db_frames.push(20.0 * rms.log10());
    }

    let mut sorted_db = db_frames.clone();
    sorted_db.sort_by(f32::total_cmp);
    let p95_idx = ((sorted_db.len() - 1) * 95) / 100;
    let peak_db = sorted_db[p95_idx];
    let voiced_thresh_db = peak_db - 32.0;
    let tail_thresh_db = peak_db - 46.0;

    let first_voiced = db_frames.iter().position(|&d| d >= voiced_thresh_db);
    let last_voiced = db_frames.iter().rposition(|&d| d >= voiced_thresh_db);

    let (Some(first_v), Some(last_v)) = (first_voiced, last_voiced) else {
        return ClauseTiming {
            ms_per_word: 280.0,
            voiced_s: 0.5,
            internal_gap_ms: None,
        };
    };

    let mut voiced_frames = 0usize;
    let mut gap_sum_ms = 0.0_f32;
    let mut gap_count = 0usize;
    let mut run = 0usize;
    for &d in &db_frames[first_v..=last_v] {
        if d >= voiced_thresh_db {
            if run >= 3 {
                gap_sum_ms += (run * 10) as f32;
                gap_count += 1;
            }
            run = 0;
            voiced_frames += 1;
        } else {
            run += 1;
        }
    }

    let voiced_ms = (voiced_frames * 10) as f32;
    let ms_per_word = (voiced_ms / word_count.max(1) as f32).clamp(160.0, 520.0);
    let internal_gap_ms = (gap_count > 0).then_some(gap_sum_ms / gap_count as f32);

    if trim_tail {
        let last_audible = db_frames
            .iter()
            .rposition(|&d| d >= tail_thresh_db)
            .unwrap_or(last_v);
        let end_sample = ((last_audible + 1) * win + (SAMPLE_RATE * 35 / 1000)).min(pcm.len());
        if end_sample > win && end_sample < pcm.len() {
            pcm.truncate(end_sample);
            let fade_out = (SAMPLE_RATE * 10 / 1000).min(pcm.len());
            let start = pcm.len().saturating_sub(fade_out);
            for (k, sample) in pcm[start..].iter_mut().enumerate() {
                let t = k as f32 / (fade_out.saturating_sub(1).max(1) as f32);
                *sample *= 1.0 - t;
            }
        }
    }

    ClauseTiming {
        ms_per_word,
        voiced_s: voiced_ms / 1000.0,
        internal_gap_ms,
    }
}

/// Synthesizes a multi-segment tagged dialogue stream, streaming each sentence (`clause`)
/// through a pipelined DSP/FX worker thread so playback starts on sentence 1 while sentence 2
/// synthesizes.
///
/// # Errors
///
/// Returns an error if tag parsing, prompt caching, synthesis, or DSP polishing fails.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit synthesis parameters avoid wrapper indirection"
)]
pub fn synth_tagged_streaming<Q, F>(
    model: &TTSModel<Q>,
    voice: &LoadedExpressiveVoice,
    cache: &mut PromptCache<Q>,
    tagged_text: &str,
    mix_gain: f32,
    steer_mode: SteerMode,
    hybrid_cfg: HybridRuntimeConfig,
    master_profile: MasterProfile,
    skin_fx: Option<SkinFxConfig>,
    utterance_turn: u64,
    temp_override: Option<f32>,
    rng_cfg: RngConfig,
    stop: &AtomicBool,
    mut on_segment: F,
) -> Result<usize>
where
    Q: BackendQ<T = f32, B = xn::CpuDevice>,
    F: FnMut(Vec<f32>, usize) -> Result<()> + Send,
{
    let segments = parse_tagged_stream(tagged_text)?;
    let mut pace = PaceTracker::new();
    let uses_head_b = matches!(
        hybrid_cfg.mode,
        HybridMode::NudgeOnly | HybridMode::DualHybrid
    );

    std::thread::scope(|scope| -> Result<usize> {
        // Bounded to 2 clauses so Flow LM stays ahead of DSP/IPC without unbounded PCM buffering.
        let (job_tx, job_rx) = std::sync::mpsc::sync_channel::<RawClauseJob>(2);

        let post_handle = scope.spawn(move || {
            post_process_clauses(&job_rx, stop, master_profile, skin_fx, &mut on_segment)
        });

        let synth_res = (|| -> Result<()> {
            let mut chunk_idx = 0u64;
            for (idx, seg) in segments
                .iter()
                .enumerate()
                .take_while(|_| !stop.load(Ordering::Relaxed))
            {
                let pause_weights: Vec<(&str, f32)> = seg
                    .mix
                    .iter()
                    .filter(|e| e.percent > 0)
                    .map(|e| (canonical_emotion(&e.emotion), f32::from(e.percent)))
                    .collect();
                let bures_mix = voice.manifest.blend_bures_mix(&pause_weights);
                let (damped_mix, prompt_mix_gain, prompt_steer) = resolve_prompt_mix_and_steer(
                    &seg.mix,
                    hybrid_cfg.mode,
                    bures_mix,
                    mix_gain,
                    steer_mode,
                );
                let prompt_mix = damped_mix.as_deref().unwrap_or(&seg.mix[..]);
                let (cached, is_hit) = cache.get_or_build(
                    voice,
                    model,
                    (prompt_mix, prompt_mix_gain, prompt_steer),
                )?;
                let mood_vec_owned = resolve_mood_vec(uses_head_b, voice, &seg.mix)?;
                let axis_alpha_scale = voice.manifest.blend_hybrid_alpha_scale(&pause_weights);
                let eff_alpha = (hybrid_cfg.alpha * axis_alpha_scale).clamp(ALPHA_MIN, ALPHA_MAX);
                let active_nudge = mood_vec_owned.as_deref().map(|mv| ActiveHiddenNudge {
                    mood_vec: mv,
                    alpha: eff_alpha,
                    gamma_l: hybrid_cfg.gamma,
                    layer_idx: hybrid_cfg.hook_layer,
                    profile: voice.model_profile,
                });

                let eff_temp = temp_override
                    .unwrap_or_else(|| voice.manifest.emotion_default_temp(&cached.primary_axis));
                let clauses = split_inner_clauses(&seg.text);
                let is_last_seg = idx + 1 >= segments.len();

                let mut seg_ctx = SegmentSynthCtx {
                    model,
                    voice,
                    cached,
                    is_hit,
                    clauses: &clauses,
                    pause_weights: &pause_weights,
                    idx,
                    total_segs: segments.len(),
                    is_last_seg,
                    eff_temp,
                    eff_alpha,
                    rng_cfg,
                    active_nudge: active_nudge.as_ref(),
                    pace: &mut pace,
                    utterance_turn,
                    chunk_idx: &mut chunk_idx,
                    job_tx: &job_tx,
                    stop,
                };
                synth_segment_clauses(&mut seg_ctx)?;
            }
            Ok(())
        })();

        drop(job_tx);
        let emitted = post_handle
            .join()
            .map_err(|_| anyhow::anyhow!("Expressive DSP post-processing worker panicked"))??;
        synth_res?;
        Ok(emitted)
    })
}

fn decode_latent_batches<Q: BackendQ<T = f32, B = xn::CpuDevice>>(
    model: &TTSModel<Q>,
    lat_rx: &std::sync::mpsc::Receiver<Tensor<f32, xn::CpuDevice>>,
    stop: &AtomicBool,
    max_gen_frames: usize,
) -> Result<Vec<f32>> {
    let mut mimi_state = model.init_mimi_state(1)?;
    let mut out_pcm = Vec::with_capacity(max_gen_frames * 1920);
    let fade_len = SAMPLE_RATE / 200;
    let mut fade_in = true;

    while let Ok(first) = lat_rx.recv() {
        if stop.load(Ordering::Relaxed) {
            return Ok(Vec::new());
        }
        let mut batch = Vec::with_capacity(MIMI_DECODE_BATCH);
        batch.push(first);
        while batch.len() < MIMI_DECODE_BATCH {
            let Ok(next) = lat_rx.try_recv() else {
                break;
            };
            batch.push(next);
        }
        let batched = if batch.len() == 1 {
            let Some(single) = batch.pop() else {
                continue;
            };
            single
        } else {
            let refs: Vec<&Tensor<f32, xn::CpuDevice>> = batch.iter().collect();
            Tensor::cat(&refs, 1)?
        };
        let mut chunk = model.decode_latent(&batched, &mut mimi_state)?.to_vec()?;
        if fade_in {
            apply_first_chunk_fade(&mut chunk, fade_len);
            fade_in = false;
        }
        out_pcm.extend_from_slice(&chunk);
    }
    Ok(out_pcm)
}

fn apply_first_chunk_fade(chunk: &mut [f32], fade_len: usize) {
    let n = fade_len.min(chunk.len());
    let denom = fade_len.saturating_sub(1).max(1) as f32;
    for (i, sample) in chunk[..n].iter_mut().enumerate() {
        *sample *= i as f32 / denom;
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Flow generation loop forwards model state, RNG, EOS policy, channel, and stop flag"
)]
fn run_flow_loop<Q: BackendQ<T = f32, B = xn::CpuDevice>>(
    model: &TTSModel<Q>,
    state: &mut TTSState<Q>,
    rng: &mut CpuNoiseRng,
    eos_policy: &mut ptts::plan::EosPolicy,
    prev_lat: &mut Option<Tensor<f32, xn::CpuDevice>>,
    gen_frames: &mut usize,
    max_gen_frames: usize,
    temperature: f32,
    nudge: Option<&ActiveHiddenNudge<'_>>,
    lat_tx: &std::sync::mpsc::SyncSender<Tensor<f32, xn::CpuDevice>>,
    stop: &AtomicBool,
) -> Result<()> {
    for step in 0..max_gen_frames {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let step_temp = if eos_policy.saw_eos() {
            0.0
        } else {
            temperature * temp_onset_envelope(step)
        };
        rng.set_temperature(step_temp);
        let input = match prev_lat.as_ref() {
            None => ptts::flow_lm::StepInput::Bos { batch: 1 },
            Some(lat) => ptts::flow_lm::StepInput::Latent(lat),
        };
        let active_step_nudge = (!eos_policy.saw_eos()).then_some(nudge).flatten();
        let (lat, is_eos) = run_flow_step(model, state, input, rng, step, active_step_nudge)?;
        let gated_eos = is_eos && step >= 4;
        *gen_frames += 1;
        if lat_tx.send(lat.clone()).is_err() {
            break;
        }
        *prev_lat = Some(lat);
        if eos_policy.should_stop(gated_eos) {
            break;
        }
        if eos_policy.saw_eos() {
            rng.set_temperature(0.0);
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_arguments,
    reason = "Flow step wrapper forwards model state, RNG, step index, and optional hidden nudge"
)]
fn run_flow_step<Q: BackendQ<T = f32, B = xn::CpuDevice>>(
    model: &TTSModel<Q>,
    state: &mut TTSState<Q>,
    input: ptts::flow_lm::StepInput<'_, Q>,
    rng: &mut CpuNoiseRng,
    step: usize,
    active_step_nudge: Option<&ActiveHiddenNudge<'_>>,
) -> Result<(Tensor<f32, xn::CpuDevice>, bool)> {
    let Some(active) = active_step_nudge else {
        return Ok(model.generate_step(state, input, rng)?);
    };
    let step_alpha = (active.alpha * step_envelope(step)).clamp(ALPHA_MIN, ALPHA_MAX);
    Ok(
        model.generate_step_with_hook(state, input, rng, |layer_idx, h| {
            if layer_idx != active.layer_idx {
                return Ok(h);
            }
            let shape = h.dims().to_vec();
            let mut vals = h.to_vec()?;
            apply_hidden_hook(
                &mut vals,
                &HiddenHookParams {
                    mood_vec: active.mood_vec,
                    alpha: step_alpha,
                    gamma_l: active.gamma_l,
                    layer_idx,
                    profile: &active.profile,
                },
            )
            .map_err(|e| xn::Error::wrap(std::io::Error::other(e.to_string())))?;
            Tensor::from_vec(vals, shape, h.device())
        })?,
    )
}

struct RawClauseJob {
    pcm: Vec<f32>,
    pause_ms: usize,
    turn: u64,
}

fn post_process_clauses(
    job_rx: &std::sync::mpsc::Receiver<RawClauseJob>,
    stop: &AtomicBool,
    master_profile: MasterProfile,
    skin_fx: Option<SkinFxConfig>,
    on_segment: &mut impl FnMut(Vec<f32>, usize) -> Result<()>,
) -> Result<usize> {
    let mut emitted = 0usize;
    while let Ok(job) = job_rx.recv() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let polished = apply_post_synth_fx(
            &job.pcm,
            SAMPLE_RATE as u32,
            master_profile,
            skin_fx,
            job.turn,
        )?;
        if stop.load(Ordering::Relaxed) {
            break;
        }
        on_segment(polished, job.pause_ms)?;
        emitted += 1;
    }
    Ok(emitted)
}

fn resolve_prompt_mix_and_steer(
    seg_mix: &[EmotionWeight],
    mode: HybridMode,
    bures_mix: f32,
    mix_gain: f32,
    steer_mode: SteerMode,
) -> (Option<Vec<EmotionWeight>>, f32, SteerMode) {
    if mode == HybridMode::NudgeOnly {
        return (Some(Vec::new()), mix_gain, SteerMode::Bures);
    }
    if mode != HybridMode::DualHybrid || bures_mix >= 1.0 {
        return (None, mix_gain, steer_mode);
    }
    let has_non_neutral = seg_mix
        .iter()
        .any(|e| e.percent > 0 && canonical_emotion(&e.emotion) != "neutral");
    if !has_non_neutral || bures_mix <= 0.0 {
        return (Some(Vec::new()), mix_gain, steer_mode);
    }
    let mut m = Vec::with_capacity(seg_mix.len() + 1);
    let mut max_exp: u8 = 0;
    for e in seg_mix {
        if e.percent == 0 || canonical_emotion(&e.emotion) == "neutral" {
            continue;
        }
        let w = ((f32::from(e.percent) * bures_mix).round() as u8).clamp(1, 73);
        max_exp = max_exp.max(w);
        m.push(EmotionWeight {
            emotion: e.emotion.clone(),
            percent: w,
        });
    }
    let neut_pct = ((1.0 - bures_mix) * 100.0).round() as u8;
    m.insert(
        0,
        EmotionWeight {
            emotion: "neutral".to_string(),
            percent: neut_pct.max(max_exp).clamp(40, 74),
        },
    );
    (Some(m), 1.0, steer_mode)
}

fn resolve_mood_vec(
    uses_head_b: bool,
    voice: &LoadedExpressiveVoice,
    mix: &[EmotionWeight],
) -> Result<Option<Vec<f32>>> {
    if !uses_head_b {
        return Ok(None);
    }
    let sliders = mix_to_sliders(&voice.manifest, mix);
    Ok(Some(voice.predict_head_b_mood(&sliders)?))
}

struct SegmentSynthCtx<'a, Q: BackendQ<T = f32, B = xn::CpuDevice>> {
    model: &'a TTSModel<Q>,
    voice: &'a LoadedExpressiveVoice,
    cached: &'a CachedPrompt<Q>,
    is_hit: bool,
    clauses: &'a [ClauseChunk],
    pause_weights: &'a [(&'a str, f32)],
    idx: usize,
    total_segs: usize,
    is_last_seg: bool,
    eff_temp: f32,
    eff_alpha: f32,
    rng_cfg: RngConfig,
    active_nudge: Option<&'a ActiveHiddenNudge<'a>>,
    pace: &'a mut PaceTracker,
    utterance_turn: u64,
    chunk_idx: &'a mut u64,
    job_tx: &'a std::sync::mpsc::SyncSender<RawClauseJob>,
    stop: &'a AtomicBool,
}

fn synth_segment_clauses<Q: BackendQ<T = f32, B = xn::CpuDevice>>(
    ctx: &mut SegmentSynthCtx<'_, Q>,
) -> Result<()> {
    for (c_idx, clause) in ctx.clauses.iter().enumerate() {
        if ctx.stop.load(Ordering::Relaxed) {
            break;
        }
        let clause_t0 = Instant::now();
        let clause_seed = ctx
            .rng_cfg
            .seed
            .wrapping_add((ctx.idx as u64) * 31)
            .wrapping_add(c_idx as u64);
        let (mut clause_pcm, gen_frames) = synthesize_from_primed_state_with_nudge(
            ctx.model,
            &ctx.cached.primed_state,
            ctx.cached.frames,
            &clause.text,
            clause_seed,
            ctx.eff_temp,
            ctx.rng_cfg,
            ctx.active_nudge,
            ctx.stop,
        )?;
        if ctx.stop.load(Ordering::Relaxed) || clause_pcm.is_empty() {
            break;
        }
        let trim_tail = !ctx.is_last_seg || (clause.after_break != ClauseBreak::End);
        let timing = analyze_and_trim_clause(&mut clause_pcm, clause.word_count, trim_tail);
        ctx.pace.update(&timing);

        let pause_ms = if clause.after_break != ClauseBreak::End {
            ctx.pace.inner_pause_ms(clause.after_break, timing.voiced_s)
        } else if !ctx.is_last_seg {
            ctx.pace
                .segment_pause_ms(ctx.voice, ctx.pause_weights, timing.voiced_s)
        } else {
            0
        };

        tracing::info!(
            seg = ctx.idx + 1,
            total_segs = ctx.total_segs,
            clause = c_idx + 1,
            total_clauses = ctx.clauses.len(),
            cache = if ctx.is_hit && c_idx == 0 {
                "HIT"
            } else if c_idx > 0 {
                "REUSE"
            } else {
                "MISS"
            },
            mix = %ctx.cached.mix_summary,
            eff_alpha = format_args!("{:.2}", ctx.eff_alpha),
            gen_frames,
            temp = format_args!("{:.2}", ctx.eff_temp),
            pause_ms,
            elapsed_ms = clause_t0.elapsed().as_millis(),
            "Synthesized expressive clause"
        );

        let job = RawClauseJob {
            pcm: clause_pcm,
            pause_ms,
            turn: ctx.utterance_turn.wrapping_add(*ctx.chunk_idx),
        };
        *ctx.chunk_idx = ctx.chunk_idx.wrapping_add(1);
        if ctx.job_tx.send(job).is_err() {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::temp_onset_envelope;

    #[test]
    fn temp_onset_envelope_ramps_smoothly_to_unity() {
        assert!((temp_onset_envelope(0) - 0.50).abs() < f32::EPSILON);
        assert!((temp_onset_envelope(1) - 0.70).abs() < f32::EPSILON);
        assert!((temp_onset_envelope(2) - 0.85).abs() < f32::EPSILON);
        assert!((temp_onset_envelope(3) - 0.95).abs() < f32::EPSILON);
        assert!((temp_onset_envelope(4) - 1.00).abs() < f32::EPSILON);
        assert!((temp_onset_envelope(40) - 1.00).abs() < f32::EPSILON);
    }
}
