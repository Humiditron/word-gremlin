/*
######################################################
||                                                  ||
||  File:       lib.rs                              ||
||  Abstract:   Soli-Bench crate facade & policy.   ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Compartmentalized Klondike Solitaire LLM qualification bench (`SPEC-WG-SOL-001`).
//!
//! This crate isolates all Soli-Bench state transitions, sidecar/OpenAI-compatible
//! agent adapters, and qualification policy checks inside `crates/soli-bench/` so
//! the entire feature can be maintained or removed cleanly without entangling
//! `gremlin-app`.

#![forbid(unsafe_code)]
#![deny(clippy::indexing_slicing)]

use serde::Deserialize;
use serde::Serialize;
use thiserror::Error;

pub mod agent;
pub mod engine;
pub mod runner;
pub mod seeds;
pub mod sidecar;

/// Sidecar `/health` startup timeout in milliseconds (`SPEC-WG-SOL-001` §6).
pub const SIDECAR_STARTUP_TIMEOUT_MS: u64 = 15_000;

/// Sidecar `/health` polling interval in milliseconds (`SPEC-WG-SOL-001` §6).
pub const SIDECAR_POLL_INTERVAL_MS: u64 = 100;

/// Maximum queued IPC turn events before throttling (`SPEC-WG-SOL-001` §6).
pub const IPC_EVENT_BACKLOG_MAX: usize = 256;

/// Default local `llama-server` context window in tokens (`SPEC-WG-SOL-001` §6).
pub const LOCAL_CTX_TOKENS: u32 = 4_096;

/// Per-move inference timeout in milliseconds (`SPEC-WG-SOL-001` §6).
pub const MOVE_TIMEOUT_MS: u64 = 30_000;

/// Consecutive illegal move retries before episode abort (`SPEC-WG-SOL-001` §6).
pub const MAX_ILLEGAL_RETRIES: u32 = 3;

/// Repeated board state count before cycle stagnation abort (`SPEC-WG-SOL-001` §6).
pub const CYCLE_REPEAT_LIMIT: u32 = 3;

/// Default maximum illegal move proposal rate (`SPEC-WG-SOL-001` §6).
pub const QUAL_MAX_ILLEGAL_RATE: f64 = 0.02;

/// Default maximum cycle stagnation abort rate (`SPEC-WG-SOL-001` §6).
pub const QUAL_MAX_CYCLE_RATE: f64 = 0.10;

/// Default maximum P95 per-move latency in milliseconds (`SPEC-WG-SOL-001` §6).
pub const QUAL_MAX_P95_LATENCY_MS: u64 = 5_000;

/// Canonical typed fault codes emitted across Soli-Bench Rust and IPC boundaries.
#[derive(Debug, Error, Serialize, PartialEq, Eq)]
#[serde(tag = "code", content = "detail")]
pub enum BenchError {
    /// Configuration or metric value outside valid bounds.
    #[error("ERR_INVALID_PARAMETER: {0}")]
    InvalidParameter(String),
    /// Managed `llama-server` process could not be spawned.
    #[error("ERR_SIDECAR_START: {0}")]
    SidecarStart(String),
    /// Managed `llama-server` sidecar failed `/health` within the startup timeout.
    #[error("ERR_SIDECAR_START_TIMEOUT: llama-server failed health check within {0} ms")]
    SidecarStartTimeout(u64),
    /// HTTP transport or remote/local OpenAI-compatible API error.
    #[error("ERR_AGENT_HTTP: {0}")]
    AgentHttp(String),
    /// Agent inference exceeded the per-move timeout.
    #[error("ERR_AGENT_TIMEOUT: move exceeded {0} ms")]
    AgentTimeout(u64),
    /// Agent proposed a syntactically invalid or rule-violating move.
    #[error("ERR_ILLEGAL_MOVE: {0}")]
    IllegalMove(String),
    /// Trace or artifact filesystem I/O failure.
    #[error("ERR_TRACE_IO: {0}")]
    TraceIo(String),
    /// Operator cancelled an active run.
    #[error("ERR_RUN_CANCELLED: run {0} halted by operator")]
    RunCancelled(String),
}

/// Final qualification outcome for a completed Soli-Bench run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum QualificationVerdict {
    /// Model satisfied every configured qualification threshold.
    Qualified,
    /// Model violated one or more configured qualification thresholds.
    Rejected,
}

/// Thresholds used to classify a model as [`QualificationVerdict::Qualified`] or
/// [`QualificationVerdict::Rejected`].
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct QualificationPolicy {
    /// Minimum win rate across evaluated deals (`[0.0, 1.0]`).
    pub min_win_rate: f64,
    /// Maximum illegal move proposal rate (`[0.0, 1.0]`).
    pub max_illegal_rate: f64,
    /// Maximum cycle stagnation abort rate (`[0.0, 1.0]`).
    pub max_cycle_rate: f64,
    /// Maximum P95 per-move wall-clock latency in milliseconds.
    pub max_p95_latency_ms: u64,
}

impl Default for QualificationPolicy {
    fn default() -> Self {
        Self {
            min_win_rate: 0.0,
            max_illegal_rate: QUAL_MAX_ILLEGAL_RATE,
            max_cycle_rate: QUAL_MAX_CYCLE_RATE,
            max_p95_latency_ms: QUAL_MAX_P95_LATENCY_MS,
        }
    }
}

/// Aggregate performance and reliability metrics from a completed Soli-Bench run.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AggregateMetrics {
    /// Fraction of deals solved (`[0.0, 1.0]`).
    pub win_rate: f64,
    /// Fraction of turns with an illegal or malformed move proposal (`[0.0, 1.0]`).
    pub illegal_move_rate: f64,
    /// Fraction of deals aborted due to board-state cycles (`[0.0, 1.0]`).
    pub cycle_stagnation_rate: f64,
    /// 95th-percentile per-move wall-clock latency in milliseconds.
    pub latency_p95_ms: u64,
}

/// Qualification verdict together with every violated policy rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualificationReport {
    /// Overall pass/fail verdict.
    pub verdict: QualificationVerdict,
    /// Human-readable descriptions of every violated inequality (empty when qualified).
    pub failed_rules: Vec<String>,
}

/// Four-component sub-score breakdown for [`FitnessGrade`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FitnessBreakdown {
    /// Rule validity score (`0.0..=35.0`, derived from `illegal_move_rate`).
    pub validity: f64,
    /// Board progress score (`0.0..=35.0`, derived from `avg_foundation_cards` + `win_rate`).
    pub progress: f64,
    /// Loop stability score (`0.0..=15.0`, derived from `cycle_stagnation_rate` + repeats).
    pub stability: f64,
    /// Responsiveness score (`0.0..=15.0`, derived from `latency_p95_ms`).
    pub speed: f64,
}

/// Formal 0-100 fitness score and letter grade (`A+` through `F`) for a Soli-Bench run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FitnessGrade {
    /// Letter grade (`A+`, `A`, `A-`, `B+`, `B`, `B-`, `C+`, `C`, `C-`, `D`, `F`).
    pub letter: String,
    /// Composite fitness score (`0..=100`).
    pub score: u8,
    /// True when fewer than 5 deals were evaluated (e.g. Single Seed).
    pub provisional: bool,
    /// True when an `ILLEGAL_ABORT` or `CYCLE_ABORT` capped the grade at `C+` (`69`).
    pub capped_by_abort: bool,
    /// Individual component scores summing to the uncapped total.
    pub breakdown: FitnessBreakdown,
}

/// Evaluates aggregate run metrics against a [`QualificationPolicy`] with zero silent fallbacks.
///
/// # Returns
///
/// A [`QualificationReport`] containing [`QualificationVerdict::Qualified`] when all checks pass,
/// or [`QualificationVerdict::Rejected`] with every failing inequality listed in `failed_rules`.
///
/// # Errors
///
/// Returns [`BenchError::InvalidParameter`] if any rate in `policy` or `metrics` is non-finite
/// or outside `[0.0, 1.0]`.
pub fn evaluate_qualification(
    policy: &QualificationPolicy,
    metrics: &AggregateMetrics,
) -> Result<QualificationReport, BenchError> {
    validate_unit_interval("policy.min_win_rate", policy.min_win_rate)?;
    validate_unit_interval("policy.max_illegal_rate", policy.max_illegal_rate)?;
    validate_unit_interval("policy.max_cycle_rate", policy.max_cycle_rate)?;

    validate_unit_interval("metrics.win_rate", metrics.win_rate)?;
    validate_unit_interval("metrics.illegal_move_rate", metrics.illegal_move_rate)?;
    validate_unit_interval(
        "metrics.cycle_stagnation_rate",
        metrics.cycle_stagnation_rate,
    )?;

    let mut failed_rules = Vec::new();

    if metrics.win_rate < policy.min_win_rate {
        failed_rules.push(format!(
            "win_rate {:.4} < min {:.4}",
            metrics.win_rate, policy.min_win_rate
        ));
    }
    if metrics.illegal_move_rate > policy.max_illegal_rate {
        failed_rules.push(format!(
            "illegal_move_rate {:.4} > max {:.4}",
            metrics.illegal_move_rate, policy.max_illegal_rate
        ));
    }
    if metrics.cycle_stagnation_rate > policy.max_cycle_rate {
        failed_rules.push(format!(
            "cycle_stagnation_rate {:.4} > max {:.4}",
            metrics.cycle_stagnation_rate, policy.max_cycle_rate
        ));
    }
    if metrics.latency_p95_ms > policy.max_p95_latency_ms {
        failed_rules.push(format!(
            "latency_p95_ms {} ms > max {} ms",
            metrics.latency_p95_ms, policy.max_p95_latency_ms
        ));
    }

    let verdict = if failed_rules.is_empty() {
        QualificationVerdict::Qualified
    } else {
        QualificationVerdict::Rejected
    };

    Ok(QualificationReport {
        verdict,
        failed_rules,
    })
}

/// Maps a `0..=100` numeric fitness score to a standard letter grade (`A+` through `F`).
#[must_use]
pub const fn score_to_letter_grade(score: u8) -> &'static str {
    match score {
        95..=100 => "A+",
        90..=94 => "A",
        85..=89 => "A-",
        80..=84 => "B+",
        75..=79 => "B",
        70..=74 => "B-",
        65..=69 => "C+",
        60..=64 => "C",
        55..=59 => "C-",
        50..=54 => "D",
        _ => "F",
    }
}

/// Computes a formal 0-100 [`FitnessGrade`] (`A+` through `F`) from completed run metrics.
#[must_use]
pub fn evaluate_fitness_grade(
    metrics: &AggregateMetrics,
    avg_foundation_cards: f64,
    seed_count: usize,
    had_abort: bool,
    total_repeats: u32,
) -> FitnessGrade {
    let validity = 35.0 * (1.0 - (metrics.illegal_move_rate / 0.12).clamp(0.0, 1.0));
    let progress = 25.0 * (avg_foundation_cards / 26.0).clamp(0.0, 1.0)
        + 10.0 * metrics.win_rate.clamp(0.0, 1.0);
    let repeat_penalty = (f64::from(total_repeats) * 0.5).min(5.0);
    let stability = (15.0 * (1.0 - metrics.cycle_stagnation_rate.clamp(0.0, 1.0)) - repeat_penalty)
        .clamp(0.0, 15.0);
    let speed = if metrics.latency_p95_ms <= 1_000 {
        15.0
    } else if metrics.latency_p95_ms >= 5_000 {
        0.0
    } else {
        15.0 * (1.0 - ((metrics.latency_p95_ms - 1_000) as f64 / 4_000.0))
    };

    let raw_score = (validity + progress + stability + speed)
        .clamp(0.0, 100.0)
        .round() as u8;
    let capped_by_abort = had_abort && raw_score > 69;
    let score = if capped_by_abort { 69 } else { raw_score };

    FitnessGrade {
        letter: score_to_letter_grade(score).to_string(),
        score,
        provisional: seed_count < 5,
        capped_by_abort,
        breakdown: FitnessBreakdown {
            validity,
            progress,
            stability,
            speed,
        },
    }
}

fn validate_unit_interval(name: &str, value: f64) -> Result<(), BenchError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(BenchError::InvalidParameter(format!(
            "{name} must be finite and within [0.0, 1.0], got {value}"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn baseline_policy() -> QualificationPolicy {
        QualificationPolicy {
            min_win_rate: 0.20,
            max_illegal_rate: QUAL_MAX_ILLEGAL_RATE,
            max_cycle_rate: QUAL_MAX_CYCLE_RATE,
            max_p95_latency_ms: QUAL_MAX_P95_LATENCY_MS,
        }
    }

    #[test]
    fn qualifies_when_all_metrics_meet_policy() {
        let metrics = AggregateMetrics {
            win_rate: 0.35,
            illegal_move_rate: 0.01,
            cycle_stagnation_rate: 0.05,
            latency_p95_ms: 1_250,
        };
        let report = evaluate_qualification(&baseline_policy(), &metrics);
        assert_eq!(
            report,
            Ok(QualificationReport {
                verdict: QualificationVerdict::Qualified,
                failed_rules: Vec::new(),
            })
        );
    }

    #[test]
    fn fitness_grade_scores_a_plus_and_caps_aborts() {
        let elite = AggregateMetrics {
            win_rate: 1.0,
            illegal_move_rate: 0.0,
            cycle_stagnation_rate: 0.0,
            latency_p95_ms: 850,
        };
        let grade = evaluate_fitness_grade(&elite, 52.0, 5, false, 0);
        assert_eq!(grade.letter, "A+");
        assert_eq!(grade.score, 100);
        assert!(!grade.provisional);
        assert!(!grade.capped_by_abort);

        let aborted = evaluate_fitness_grade(&elite, 30.0, 1, true, 0);
        assert_eq!(aborted.letter, "C+");
        assert_eq!(aborted.score, 69);
        assert!(aborted.provisional);
        assert!(aborted.capped_by_abort);
    }

    #[test]
    fn rejects_and_lists_all_violated_rules() {
        let metrics = AggregateMetrics {
            win_rate: 0.10,
            illegal_move_rate: 0.05,
            cycle_stagnation_rate: 0.20,
            latency_p95_ms: 6_500,
        };
        let report = evaluate_qualification(&baseline_policy(), &metrics);
        assert!(matches!(
            report,
            Ok(ref r) if r.verdict == QualificationVerdict::Rejected && r.failed_rules.len() == 4
        ));
    }

    #[test]
    fn halts_on_nan_or_out_of_range_metrics() {
        let metrics = AggregateMetrics {
            win_rate: f64::NAN,
            illegal_move_rate: 0.0,
            cycle_stagnation_rate: 0.0,
            latency_p95_ms: 500,
        };
        let result = evaluate_qualification(&baseline_policy(), &metrics);
        assert!(matches!(result, Err(BenchError::InvalidParameter(_))));
    }
}
