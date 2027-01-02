/*
######################################################
||                                                  ||
||  File:       runner.rs                           ||
||  Abstract:   Bench runner, trace log & replay.   ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Multi-seed Soli-Bench runner, `trace.jsonl` persistence, and bit-exact replay loader.

use std::fs::File;
use std::io::BufRead;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::time::Instant;

use serde::Deserialize;
use serde::Serialize;

use crate::AggregateMetrics;
use crate::BenchError;
use crate::FitnessGrade;
use crate::MAX_ILLEGAL_RETRIES;
use crate::QualificationPolicy;
use crate::QualificationReport;
use crate::agent::Agent;
use crate::agent::AgentDecision;
use crate::agent::AgentTrack;
use crate::engine::EngineState;
use crate::engine::Move;
use crate::engine::MoveOutcome;
use crate::engine::OpenBoardSnapshot;
use crate::engine::PublicObservation;
use crate::engine::TerminalStatus;
use crate::engine::parse_move;
use crate::evaluate_fitness_grade;
use crate::evaluate_qualification;

/// Default maximum turns per deal before [`TerminalStatus::TurnLimit`].
pub const DEFAULT_TURN_CAP: u32 = 250;

/// Single turn payload emitted identically for live runs and `trace.jsonl` replays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSnapshot {
    /// Deterministic `SplitMix64` deal seed.
    pub seed_u64: u64,
    /// Zero-based turn index after this step.
    pub turn: u32,
    /// Move token proposed by the agent.
    pub proposed_move: String,
    /// `true` if the proposed move parsed and passed Klondike legality checks.
    pub is_legal: bool,
    /// Wall-clock decision latency in milliseconds.
    pub latency_ms: u64,
    /// Zero-leakage board state visible to the agent.
    pub public_board: PublicObservation,
    /// Full-visibility board state for human Post-Move Inspection.
    pub open_board: OpenBoardSnapshot,
}

/// Summary emitted when a single deal terminates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEndSummary {
    /// Deal seed.
    pub seed_u64: u64,
    /// Zero-based index of this deal in the run.
    pub seed_index: usize,
    /// Total deals scheduled in this run.
    pub seed_total: usize,
    /// Reason the deal terminated.
    pub terminal_status: TerminalStatus,
    /// Legal moves completed in this deal.
    pub turns: u32,
    /// Cards placed on foundations at termination (`0..=52`).
    pub foundation_cards: usize,
    /// Total illegal or malformed move proposals during this deal.
    pub illegal_moves: u32,
    /// Legal moves that returned to an already-visited board state (flip-flops/loops).
    pub repeat_moves: u32,
    /// Track B turns where the move filter stripped repeating or regressive moves.
    pub guardrail_assists: u32,
}

/// Complete aggregate outcome returned at the end of [`run_bench`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunSummary {
    /// Human-readable label of the model or baseline agent that played this run.
    pub player_label: String,
    /// Per-deal outcomes.
    pub games: Vec<GameEndSummary>,
    /// Aggregate rates and P95 latency.
    pub metrics: AggregateMetrics,
    /// Mean foundation cards placed across all deals (`0.0..=52.0`).
    pub avg_foundation_cards: f64,
    /// Total state-repeating moves executed across all deals.
    pub total_repeat_moves: u32,
    /// Total Track B turns where the anti-loop guardrail filtered moves.
    pub total_guardrail_assists: u32,
    /// Pass/fail qualification verdict against the configured policy.
    pub qualification: QualificationReport,
    /// Formal 0-100 fitness score and letter grade (`A+` through `F`).
    pub grade: FitnessGrade,
    /// Saved `trace.jsonl` path, if tracing was enabled.
    pub trace_path: Option<PathBuf>,
}

/// Streaming event union consumed by Tauri `Channel` or headless callers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    /// Emitted once before the first deal with the resolved model or baseline name.
    Started {
        /// Human-readable label of the model or baseline agent playing this run.
        player_label: String,
    },
    /// Turn snapshot for live table rendering.
    Turn(Box<TurnSnapshot>),
    /// Per-deal completion summary.
    GameEnd(GameEndSummary),
    /// Final run scorecard and verdict.
    Summary(Box<RunSummary>),
    /// Run stopped cleanly by operator cancellation.
    Cancelled {
        /// Number of deals completed before cancellation.
        completed_seeds: usize,
    },
}

/// Configuration for a Soli-Bench execution run.
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// Human-readable label of the model or baseline agent playing this run.
    pub player_label: String,
    /// Ordered list of deterministic `SplitMix64` deal seeds.
    pub seeds: Vec<u64>,
    /// Track A (no legal moves) or Track B (legal moves included in prompt).
    pub track: AgentTrack,
    /// Maximum legal turns per deal.
    pub turn_cap: u32,
    /// Per-move inference timeout in milliseconds.
    pub move_timeout_ms: u64,
    /// Qualification policy evaluated on run completion.
    pub policy: QualificationPolicy,
    /// Optional path to write `trace.jsonl`.
    pub trace_path: Option<PathBuf>,
    /// Optional minimum interval (`ms`) between emitted `RunEvent::Turn` frames.
    pub throttle_turns_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TraceRecord {
    seed_u64: u64,
    turn: u32,
    proposed_move: String,
    is_legal: bool,
    latency_ms: u64,
    #[serde(default)]
    is_repeat: bool,
    #[serde(default)]
    guardrail_assist: bool,
}

struct EpisodeAccumulator {
    games: Vec<GameEndSummary>,
    latencies_ms: Vec<u64>,
    total_attempts: u64,
    total_illegal: u64,
}

impl EpisodeAccumulator {
    fn new(seed_count: usize) -> Self {
        Self {
            games: Vec::with_capacity(seed_count),
            latencies_ms: Vec::new(),
            total_attempts: 0,
            total_illegal: 0,
        }
    }

    fn build_summary(
        &self,
        player_label: String,
        policy: &QualificationPolicy,
        trace_path: Option<PathBuf>,
    ) -> Result<RunSummary, BenchError> {
        let total_games = self.games.len().max(1) as f64;
        let wins = self
            .games
            .iter()
            .filter(|g| g.terminal_status == TerminalStatus::Won)
            .count() as f64;
        let cycles = self
            .games
            .iter()
            .filter(|g| g.terminal_status == TerminalStatus::CycleAbort)
            .count() as f64;
        let total_foundation: usize = self.games.iter().map(|g| g.foundation_cards).sum();

        let illegal_move_rate = if self.total_attempts == 0 {
            0.0
        } else {
            (self.total_illegal as f64) / (self.total_attempts as f64)
        };

        let metrics = AggregateMetrics {
            win_rate: wins / total_games,
            illegal_move_rate,
            cycle_stagnation_rate: cycles / total_games,
            latency_p95_ms: compute_p95(&self.latencies_ms),
        };
        let qualification = evaluate_qualification(policy, &metrics)?;

        let total_repeat_moves = self
            .games
            .iter()
            .fold(0u32, |sum, g| sum.saturating_add(g.repeat_moves));
        let total_guardrail_assists = self
            .games
            .iter()
            .fold(0u32, |sum, g| sum.saturating_add(g.guardrail_assists));
        let avg_foundation_cards = (total_foundation as f64) / total_games;
        let had_abort = self.games.iter().any(|g| {
            matches!(
                g.terminal_status,
                TerminalStatus::IllegalAbort | TerminalStatus::CycleAbort
            )
        });
        let grade = evaluate_fitness_grade(
            &metrics,
            avg_foundation_cards,
            self.games.len(),
            had_abort,
            total_repeat_moves,
        );

        Ok(RunSummary {
            player_label,
            games: self.games.clone(),
            metrics,
            avg_foundation_cards,
            total_repeat_moves,
            total_guardrail_assists,
            qualification,
            grade,
            trace_path,
        })
    }
}

/// Runs `agent` across all seeds in `cfg`, streaming [`RunEvent`]s and optionally writing
/// a `trace.jsonl` archive.
///
/// # Errors
///
/// Returns [`BenchError::InvalidParameter`] if `cfg.seeds` is empty, [`BenchError::TraceIo`]
/// on trace file errors, [`BenchError::RunCancelled`] if `cancel` is triggered, or any
/// fatal agent transport error.
pub fn run_bench(
    agent: &dyn Agent,
    cfg: &RunConfig,
    cancel: &AtomicBool,
    on_event: &mut impl FnMut(RunEvent),
) -> Result<RunSummary, BenchError> {
    if cfg.seeds.is_empty() {
        return Err(BenchError::InvalidParameter(
            "RunConfig.seeds must contain at least one seed".to_string(),
        ));
    }

    on_event(RunEvent::Started {
        player_label: cfg.player_label.clone(),
    });

    let mut trace_writer = match cfg.trace_path {
        Some(ref path) => Some(open_trace_writer(path)?),
        None => None,
    };

    let mut acc = EpisodeAccumulator::new(cfg.seeds.len());
    let mut last_emit = Instant::now();
    let mut sink = RunSink {
        trace_writer: trace_writer.as_mut(),
        acc: &mut acc,
        last_emit: &mut last_emit,
        on_event,
    };

    for (seed_index, &seed_u64) in cfg.seeds.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            (sink.on_event)(RunEvent::Cancelled {
                completed_seeds: sink.acc.games.len(),
            });
            return Err(BenchError::RunCancelled(format!("seed_{seed_index}")));
        }

        let summary = run_single_episode(agent, cfg, (seed_index, seed_u64), cancel, &mut sink)?;
        sink.acc.games.push(summary.clone());
        (sink.on_event)(RunEvent::GameEnd(summary));
    }

    if let Some(ref mut writer) = trace_writer {
        writer
            .flush()
            .map_err(|e| BenchError::TraceIo(format!("failed to flush trace.jsonl: {e}")))?;
    }

    let run_summary = acc.build_summary(
        cfg.player_label.clone(),
        &cfg.policy,
        cfg.trace_path.clone(),
    )?;
    on_event(RunEvent::Summary(Box::new(run_summary.clone())));
    Ok(run_summary)
}

struct EpisodeState {
    seed_u64: u64,
    engine: EngineState,
    consecutive_illegal: u32,
    illegal: u32,
    repeats: u32,
    guardrail_assists: u32,
    recent_moves: Vec<String>,
}

impl EpisodeState {
    fn new(seed_u64: u64) -> Self {
        Self {
            seed_u64,
            engine: EngineState::from_seed(seed_u64),
            consecutive_illegal: 0,
            illegal: 0,
            repeats: 0,
            guardrail_assists: 0,
            recent_moves: Vec::with_capacity(6),
        }
    }

    fn emit_snapshot(
        &self,
        proposed_move: String,
        is_legal: bool,
        latency_ms: u64,
        on_event: &mut impl FnMut(RunEvent),
    ) {
        on_event(RunEvent::Turn(Box::new(TurnSnapshot {
            seed_u64: self.seed_u64,
            turn: self.engine.turn(),
            proposed_move,
            is_legal,
            latency_ms,
            public_board: self.engine.public_observation(),
            open_board: self.engine.open_snapshot(),
        })));
    }
}

struct RunSink<'a, F> {
    trace_writer: Option<&'a mut BufWriter<File>>,
    acc: &'a mut EpisodeAccumulator,
    last_emit: &'a mut Instant,
    on_event: &'a mut F,
}

fn run_single_episode<F: FnMut(RunEvent)>(
    agent: &dyn Agent,
    cfg: &RunConfig,
    seed: (usize, u64),
    cancel: &AtomicBool,
    sink: &mut RunSink<'_, F>,
) -> Result<GameEndSummary, BenchError> {
    let (seed_index, seed_u64) = seed;
    let mut ep = EpisodeState::new(seed_u64);
    ep.emit_snapshot("DEAL".to_string(), true, 0, sink.on_event);

    let terminal_status = loop {
        if let Some(status) = check_pre_turn_termination(
            &ep,
            cfg.turn_cap,
            cancel,
            sink.acc.games.len(),
            sink.on_event,
        )? {
            break status;
        }
        let legal = ep.engine.legal_moves();
        if legal.is_empty() || ep.engine.is_stock_cycle_deadlocked() {
            break TerminalStatus::Stuck;
        }
        let (track_b_moves, guardrail_assist) =
            resolve_track_b_moves(&ep.engine, cfg.track, legal.len());
        if guardrail_assist {
            ep.guardrail_assists = ep.guardrail_assists.saturating_add(1);
        }
        let obs = ep.engine.public_observation();
        let decision = match agent.select_move(
            &obs,
            track_b_moves.as_deref(),
            &ep.recent_moves,
            cfg.move_timeout_ms,
        ) {
            Ok(d) => d,
            Err(BenchError::AgentTimeout(_)) => break TerminalStatus::Timeout,
            Err(err) => return Err(err),
        };
        if let Some(status) = apply_and_record_turn(
            &mut ep,
            decision,
            guardrail_assist,
            cfg.throttle_turns_ms,
            sink,
        )? {
            break status;
        }
    };

    Ok(GameEndSummary {
        seed_u64,
        seed_index,
        seed_total: cfg.seeds.len(),
        terminal_status,
        turns: ep.engine.turn(),
        foundation_cards: ep.engine.foundation_card_count(),
        illegal_moves: ep.illegal,
        repeat_moves: ep.repeats,
        guardrail_assists: ep.guardrail_assists,
    })
}

fn check_pre_turn_termination(
    ep: &EpisodeState,
    turn_cap: u32,
    cancel: &AtomicBool,
    completed_seeds: usize,
    on_event: &mut impl FnMut(RunEvent),
) -> Result<Option<TerminalStatus>, BenchError> {
    if cancel.load(Ordering::Relaxed) {
        on_event(RunEvent::Cancelled { completed_seeds });
        return Err(BenchError::RunCancelled(format!("seed_{}", ep.seed_u64)));
    }
    if ep.engine.is_won() {
        return Ok(Some(TerminalStatus::Won));
    }
    if ep.engine.turn() >= turn_cap {
        return Ok(Some(TerminalStatus::TurnLimit));
    }
    Ok(None)
}

fn resolve_track_b_moves(
    state: &EngineState,
    track: AgentTrack,
    full_legal_len: usize,
) -> (Option<Vec<Move>>, bool) {
    let moves = matches!(track, AgentTrack::TrackB).then(|| state.non_repeating_legal_moves());
    let assisted = moves.as_ref().is_some_and(|m| m.len() < full_legal_len);
    (moves, assisted)
}

fn apply_and_record_turn<F: FnMut(RunEvent)>(
    ep: &mut EpisodeState,
    decision: AgentDecision,
    guardrail_assist: bool,
    throttle_turns_ms: Option<u64>,
    sink: &mut RunSink<'_, F>,
) -> Result<Option<TerminalStatus>, BenchError> {
    sink.acc.total_attempts = sink.acc.total_attempts.saturating_add(1);
    sink.acc.latencies_ms.push(decision.latency_ms);

    let step = apply_agent_decision(&mut ep.engine, decision.proposed_move);
    let is_legal = step.is_ok();
    let is_repeat = matches!(step, Ok(o) if o.is_state_repeat);
    if is_legal {
        ep.consecutive_illegal = 0;
        ep.repeats = ep.repeats.saturating_add(u32::from(is_repeat));
        let kind = if is_repeat {
            RecentMoveKind::Repeat
        } else {
            RecentMoveKind::Normal
        };
        push_recent_move(&mut ep.recent_moves, &decision.raw_text, kind);
    } else {
        sink.acc.total_illegal = sink.acc.total_illegal.saturating_add(1);
        ep.illegal = ep.illegal.saturating_add(1);
        ep.consecutive_illegal = ep.consecutive_illegal.saturating_add(1);
        push_recent_move(
            &mut ep.recent_moves,
            &decision.raw_text,
            RecentMoveKind::Illegal(ep.consecutive_illegal),
        );
    }

    if let Some(writer) = sink.trace_writer.as_deref_mut() {
        write_trace_line(
            writer,
            &TraceRecord {
                seed_u64: ep.seed_u64,
                turn: ep.engine.turn(),
                proposed_move: decision.raw_text.clone(),
                is_legal,
                latency_ms: decision.latency_ms,
                is_repeat,
                guardrail_assist,
            },
        )?;
    }

    let terminal_now = step_terminal_status(&step, ep.consecutive_illegal);
    let should_emit = terminal_now.is_some()
        || !is_legal
        || throttle_turns_ms
            .is_none_or(|min_ms| sink.last_emit.elapsed().as_millis() as u64 >= min_ms);
    if should_emit {
        *sink.last_emit = Instant::now();
        ep.emit_snapshot(
            decision.raw_text,
            is_legal,
            decision.latency_ms,
            sink.on_event,
        );
    }
    Ok(terminal_now)
}

#[derive(Clone, Copy)]
enum RecentMoveKind {
    Normal,
    Repeat,
    Illegal(u32),
}

fn push_recent_move(recent_moves: &mut Vec<String>, raw_text: &str, kind: RecentMoveKind) {
    recent_moves.retain(|entry| !entry.contains("[ILLEGAL"));
    if recent_moves.len() >= 6 {
        recent_moves.remove(0);
    }
    let entry = match kind {
        RecentMoveKind::Normal => raw_text.to_string(),
        RecentMoveKind::Repeat => format!("{raw_text} [REPEAT - DO NOT LOOP]"),
        RecentMoveKind::Illegal(attempt) => format!("{raw_text} [ILLEGAL #{attempt}]"),
    };
    recent_moves.push(entry);
}

fn step_terminal_status(
    step: &Result<MoveOutcome, BenchError>,
    consecutive_illegal: u32,
) -> Option<TerminalStatus> {
    match step {
        Ok(outcome) if outcome.is_won => Some(TerminalStatus::Won),
        Ok(outcome) if outcome.is_cycle_abort => Some(TerminalStatus::CycleAbort),
        Err(_) if consecutive_illegal >= MAX_ILLEGAL_RETRIES => Some(TerminalStatus::IllegalAbort),
        Ok(_) | Err(_) => None,
    }
}

fn apply_agent_decision(
    state: &mut EngineState,
    proposed: Option<Move>,
) -> Result<MoveOutcome, BenchError> {
    let mv = proposed.ok_or_else(|| BenchError::IllegalMove("unparseable move".to_string()))?;
    state.apply_move(mv)
}

/// Replays a saved `trace.jsonl` file through [`EngineState`] to produce bit-exact
/// [`TurnSnapshot`] frames for the stateless viewer scrubber.
///
/// # Errors
///
/// Returns [`BenchError::TraceIo`] if the file cannot be read or contains malformed JSON,
/// or [`BenchError::IllegalMove`] if a trace line marked `is_legal: true` fails replay.
pub fn replay_trace(trace_path: &Path) -> Result<Vec<TurnSnapshot>, BenchError> {
    let file = File::open(trace_path).map_err(|e| {
        BenchError::TraceIo(format!("failed to open {}: {e}", trace_path.display()))
    })?;
    let reader = BufReader::new(file);

    let mut snapshots = Vec::new();
    let mut current_state: Option<EngineState> = None;

    for (line_no, line_res) in reader.lines().enumerate() {
        let line = line_res.map_err(|e| {
            BenchError::TraceIo(format!("failed reading line {}: {e}", line_no + 1))
        })?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let rec: TraceRecord = serde_json::from_str(trimmed).map_err(|e| {
            BenchError::TraceIo(format!("invalid JSON on line {}: {e}", line_no + 1))
        })?;

        let needs_init = current_state
            .as_ref()
            .is_none_or(|st| st.seed() != rec.seed_u64);
        if needs_init {
            let st = EngineState::from_seed(rec.seed_u64);
            snapshots.push(TurnSnapshot {
                seed_u64: rec.seed_u64,
                turn: 0,
                proposed_move: "DEAL".to_string(),
                is_legal: true,
                latency_ms: 0,
                public_board: st.public_observation(),
                open_board: st.open_snapshot(),
            });
            current_state = Some(st);
        }

        if let Some(ref mut st) = current_state {
            if rec.is_legal {
                let mv = parse_move(&rec.proposed_move)?;
                let _ = st.apply_move(mv)?;
            }
            snapshots.push(TurnSnapshot {
                seed_u64: rec.seed_u64,
                turn: st.turn(),
                proposed_move: rec.proposed_move,
                is_legal: rec.is_legal,
                latency_ms: rec.latency_ms,
                public_board: st.public_observation(),
                open_board: st.open_snapshot(),
            });
        }
    }

    Ok(snapshots)
}

fn open_trace_writer(path: &Path) -> Result<BufWriter<File>, BenchError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| {
            BenchError::TraceIo(format!("failed to create {}: {e}", parent.display()))
        })?;
    }
    let file = File::create(path)
        .map_err(|e| BenchError::TraceIo(format!("failed to create {}: {e}", path.display())))?;
    Ok(BufWriter::new(file))
}

fn write_trace_line(writer: &mut BufWriter<File>, rec: &TraceRecord) -> Result<(), BenchError> {
    serde_json::to_writer(&mut *writer, rec)
        .map_err(|e| BenchError::TraceIo(format!("failed to serialize trace line: {e}")))?;
    writer
        .write_all(b"\n")
        .map_err(|e| BenchError::TraceIo(format!("failed to write trace newline: {e}")))
}

fn compute_p95(latencies: &[u64]) -> u64 {
    if latencies.is_empty() {
        return 0;
    }
    let mut sorted = latencies.to_vec();
    sorted.sort_unstable();
    let idx = ((sorted.len() * 95).div_ceil(100)).saturating_sub(1);
    sorted
        .get(idx)
        .or_else(|| sorted.last())
        .copied()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::GreedyAgent;
    use crate::agent::RandomAgent;
    use crate::seeds::SeedPreset;

    #[test]
    fn greedy_smoke5_run_writes_and_replays_bit_identically() {
        let dir = tempfile::tempdir();
        assert!(dir.is_ok());
        let Ok(dir) = dir else {
            return;
        };
        let trace_path = dir.path().join("trace.jsonl");

        let cfg = RunConfig {
            player_label: "Greedy Baseline (Rust Heuristic)".to_string(),
            seeds: SeedPreset::Smoke5.seeds(),
            track: AgentTrack::TrackB,
            turn_cap: 120,
            move_timeout_ms: 5_000,
            policy: QualificationPolicy::default(),
            trace_path: Some(trace_path.clone()),
            throttle_turns_ms: None,
        };

        let cancel = AtomicBool::new(false);
        let mut live_turns: Vec<TurnSnapshot> = Vec::new();
        let mut game_ends: usize = 0;

        let summary = run_bench(&GreedyAgent, &cfg, &cancel, &mut |ev| match ev {
            RunEvent::Turn(snap) => live_turns.push(*snap),
            RunEvent::GameEnd(_) => game_ends += 1,
            RunEvent::Started { .. } | RunEvent::Summary(_) | RunEvent::Cancelled { .. } => {}
        });

        assert!(summary.is_ok());
        assert_eq!(game_ends, 5);

        let replayed = replay_trace(&trace_path);
        assert!(replayed.is_ok());
        if let Ok(replayed_turns) = replayed {
            assert_eq!(replayed_turns.len(), live_turns.len());
            assert_eq!(replayed_turns, live_turns);
        }
    }

    #[test]
    fn cancellation_halts_runner_cleanly() {
        let cfg = RunConfig {
            player_label: "Random Baseline (Seeded)".to_string(),
            seeds: SeedPreset::Smoke5.seeds(),
            track: AgentTrack::TrackB,
            turn_cap: 100,
            move_timeout_ms: 5_000,
            policy: QualificationPolicy::default(),
            trace_path: None,
            throttle_turns_ms: None,
        };
        let cancel = AtomicBool::new(true);
        let mut saw_cancelled = false;
        let res = run_bench(&RandomAgent::new(7), &cfg, &cancel, &mut |ev| {
            if matches!(ev, RunEvent::Cancelled { .. }) {
                saw_cancelled = true;
            }
        });
        assert!(matches!(res, Err(BenchError::RunCancelled(_))));
        assert!(saw_cancelled);
    }

    struct RetryAwareAgent;

    impl Agent for RetryAwareAgent {
        fn select_move(
            &self,
            _obs: &PublicObservation,
            legal_moves: Option<&[Move]>,
            recent_moves: &[String],
            _timeout_ms: u64,
        ) -> Result<AgentDecision, BenchError> {
            let saw_illegal_feedback = recent_moves.iter().any(|m| m.contains("[ILLEGAL"));
            if !saw_illegal_feedback {
                return Ok(AgentDecision {
                    raw_text: "W->F".to_string(),
                    proposed_move: Some(Move::WasteToFoundation),
                    parse_error: None,
                    latency_ms: 1,
                });
            }
            let fallback = legal_moves
                .and_then(|moves| moves.first().copied())
                .unwrap_or(Move::Draw);
            Ok(AgentDecision {
                raw_text: fallback.to_string(),
                proposed_move: Some(fallback),
                parse_error: None,
                latency_ms: 1,
            })
        }
    }

    #[test]
    fn illegal_move_feeds_rejection_context_to_retry() {
        let cfg = RunConfig {
            player_label: "Retry-Aware Test Agent".to_string(),
            seeds: vec![1_343_291_393],
            track: AgentTrack::TrackB,
            turn_cap: 1,
            move_timeout_ms: 5_000,
            policy: QualificationPolicy::default(),
            trace_path: None,
            throttle_turns_ms: None,
        };
        let cancel = AtomicBool::new(false);
        let summary = run_bench(&RetryAwareAgent, &cfg, &cancel, &mut |_| {});
        assert!(summary.is_ok());
        if let Ok(summary) = summary {
            let game = summary.games.first();
            assert!(game.is_some());
            if let Some(game) = game {
                assert_eq!(game.illegal_moves, 1);
                assert_eq!(game.turns, 1);
                assert_eq!(game.terminal_status, TerminalStatus::TurnLimit);
            }
        }
    }
}
