/*
######################################################
||                                                  ||
||  File:       agent.rs                            ||
||  Abstract:   Unified Agent trait & baselines.    ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Unified [`Agent`] interface, OpenAI-compatible HTTP LLM adapter, and deterministic
//! classical baselines (`RandomAgent`, `GreedyAgent`).

use std::fmt::Write as _;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

use serde::Deserialize;
use serde::Serialize;

use crate::BenchError;
use crate::engine::Move;
use crate::engine::PublicObservation;
use crate::engine::Rank;
use crate::engine::Suit;
use crate::engine::parse_move;

/// Evaluation track controlling whether legal moves are shown to the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentTrack {
    /// Track A: model sees only [`PublicObservation`] and must recall rules itself.
    TrackA,
    /// Track B: model sees [`PublicObservation`] plus the enumerated legal moves list.
    TrackB,
}

/// Output returned by an [`Agent`] for a single turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDecision {
    /// Raw text token returned by the agent.
    pub raw_text: String,
    /// Parsed [`Move`] if syntactically valid, or `None` if malformed.
    pub proposed_move: Option<Move>,
    /// Parse error detail when `proposed_move` is `None`.
    pub parse_error: Option<String>,
    /// Wall-clock decision latency in milliseconds.
    pub latency_ms: u64,
}

/// Unified player interface shared by local GGUFs, remote APIs, and classical baselines.
pub trait Agent: Send + Sync {
    /// Selects a single Klondike move given only the zero-leakage [`PublicObservation`].
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::AgentTimeout`] or [`BenchError::AgentHttp`] on transport or
    /// timeout failures. Syntactically invalid LLM replies are returned inside
    /// [`AgentDecision`] so the runner can log them and enforce retry limits.
    fn select_move(
        &self,
        obs: &PublicObservation,
        legal_moves: Option<&[Move]>,
        recent_moves: &[String],
        timeout_ms: u64,
    ) -> Result<AgentDecision, BenchError>;
}

/// Deterministic seeded random baseline for smoke-testing the runner and viewer.
pub struct RandomAgent {
    rng_state: Mutex<u64>,
}

impl RandomAgent {
    /// Creates a new seeded random baseline agent.
    #[must_use]
    pub const fn new(seed: u64) -> Self {
        Self {
            rng_state: Mutex::new(seed),
        }
    }

    fn next_u64(&self) -> Result<u64, BenchError> {
        let mut guard = self
            .rng_state
            .lock()
            .map_err(|_| BenchError::InvalidParameter("random agent lock poisoned".to_string()))?;
        *guard = guard.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *guard;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        Ok(z ^ (z >> 31))
    }
}

impl Agent for RandomAgent {
    fn select_move(
        &self,
        _obs: &PublicObservation,
        legal_moves: Option<&[Move]>,
        _recent_moves: &[String],
        _timeout_ms: u64,
    ) -> Result<AgentDecision, BenchError> {
        let t0 = Instant::now();
        let moves = legal_moves.ok_or_else(|| {
            BenchError::InvalidParameter("RandomAgent requires legal_moves".to_string())
        })?;
        if moves.is_empty() {
            return Err(BenchError::IllegalMove(
                "no legal moves available".to_string(),
            ));
        }
        let idx = (self.next_u64()? as usize) % moves.len();
        let mv = *moves
            .get(idx)
            .ok_or_else(|| BenchError::IllegalMove("no legal moves available".to_string()))?;
        Ok(AgentDecision {
            raw_text: mv.to_string(),
            proposed_move: Some(mv),
            parse_error: None,
            latency_ms: t0.elapsed().as_millis() as u64,
        })
    }
}

/// Fast deterministic heuristic baseline prioritizing foundation plays and face-down reveals.
pub struct GreedyAgent;

impl GreedyAgent {
    fn score_move(obs: &PublicObservation, mv: Move) -> i32 {
        match mv {
            Move::TableauToFoundation { .. } => 100,
            Move::WasteToFoundation => 95,
            Move::TableauToTableau { src, count, dst } => {
                score_tableau_transfer(obs, usize::from(src), usize::from(count), usize::from(dst))
            }
            Move::WasteToTableau { .. } => 55,
            Move::Draw => 25,
            Move::Recycle => 15,
            Move::FoundationToTableau { .. } => -10,
        }
    }
}

fn score_tableau_transfer(
    obs: &PublicObservation,
    src_idx: usize,
    count: usize,
    dst_idx: usize,
) -> i32 {
    let (Some(src), Some(dst)) = (obs.tableau.get(src_idx), obs.tableau.get(dst_idx)) else {
        return 0;
    };
    let moves_full_face_up = count == src.face_up.len();

    // Avoid shuffling a King from an already-empty column (no face-down cards) to another empty column.
    if moves_full_face_up
        && src.face_down_count == 0
        && dst.face_up.is_empty()
        && src.face_up.first().is_some_and(|c| c.rank == Rank::King)
    {
        return -5;
    }

    if moves_full_face_up && src.face_down_count > 0 {
        return 85;
    }
    if moves_full_face_up {
        return 60;
    }
    10
}

impl Agent for GreedyAgent {
    fn select_move(
        &self,
        obs: &PublicObservation,
        legal_moves: Option<&[Move]>,
        _recent_moves: &[String],
        _timeout_ms: u64,
    ) -> Result<AgentDecision, BenchError> {
        let t0 = Instant::now();
        let moves = legal_moves.ok_or_else(|| {
            BenchError::InvalidParameter("GreedyAgent requires legal_moves".to_string())
        })?;
        let best = moves
            .iter()
            .copied()
            .max_by_key(|&mv| Self::score_move(obs, mv))
            .ok_or_else(|| BenchError::IllegalMove("no legal moves available".to_string()))?;

        Ok(AgentDecision {
            raw_text: best.to_string(),
            proposed_move: Some(best),
            parse_error: None,
            latency_ms: t0.elapsed().as_millis() as u64,
        })
    }
}

/// Configuration for [`OpenAiCompatAgent`].
#[derive(Debug, Clone)]
pub struct OpenAiCompatConfig {
    /// Endpoint base URL without a trailing slash (local loopback or hosted OpenAI-compat API).
    pub base_url: String,
    /// Optional Bearer token for hosted/remote APIs (`None` for local `llama-server`).
    pub api_key: Option<String>,
    /// Model identifier passed in the `/v1/chat/completions` payload.
    pub model_id: String,
}

/// Unified OpenAI-compatible HTTP client for local `llama-server` and remote LLMs.
pub struct OpenAiCompatAgent {
    cfg: OpenAiCompatConfig,
    client: reqwest::blocking::Client,
}

impl OpenAiCompatAgent {
    /// Constructs a new OpenAI-compatible agent.
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::InvalidParameter`] if `base_url` is empty, or
    /// [`BenchError::AgentHttp`] if the HTTP client fails to initialize.
    pub fn new(cfg: OpenAiCompatConfig) -> Result<Self, BenchError> {
        if cfg.base_url.trim().is_empty() {
            return Err(BenchError::InvalidParameter(
                "OpenAI-compatible base_url must not be empty".to_string(),
            ));
        }
        let client = reqwest::blocking::Client::builder()
            .build()
            .map_err(|e| BenchError::AgentHttp(format!("HTTP client init failed: {e}")))?;
        Ok(Self { cfg, client })
    }
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    temperature: f32,
    max_tokens: u32,
    messages: [ChatMessage<'a>; 2],
}

#[derive(Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Deserialize)]
struct ChatChoice {
    message: ChatChoiceMessage,
}

#[derive(Deserialize)]
struct ChatChoiceMessage {
    content: Option<String>,
}

const KLONDIKE_SYSTEM_PROMPT: &str = "You are playing Klondike Solitaire (Turn-1). \
Reply with ONLY one canonical move token and nothing else. \
Valid formats: DRAW, RECYCLE, W->F, W->T1..W->T7, T1->F..T7->F, T1->T2, T1:3->T4, FC->T1. \
Prefer moving cards to Foundations, uncovering face-down cards, or building Tableau stacks. \
Only choose DRAW or RECYCLE when no productive board move exists. \
Never undo your previous move, repeat a cycle, or pull cards down from Foundations unless no other move exists.";

const RETRY_TEMPERATURE_STEP_1: f32 = 0.3;
const RETRY_TEMPERATURE_STEP_2: f32 = 0.6;

impl OpenAiCompatAgent {
    fn post_chat_completion(
        &self,
        user_prompt: &str,
        temperature: f32,
        timeout_ms: u64,
    ) -> Result<String, BenchError> {
        let endpoint = format!(
            "{}/v1/chat/completions",
            self.cfg.base_url.trim_end_matches('/')
        );
        let payload = ChatCompletionRequest {
            model: &self.cfg.model_id,
            temperature,
            max_tokens: 32,
            messages: [
                ChatMessage {
                    role: "system",
                    content: KLONDIKE_SYSTEM_PROMPT,
                },
                ChatMessage {
                    role: "user",
                    content: user_prompt,
                },
            ],
        };
        let mut req = self
            .client
            .post(&endpoint)
            .timeout(Duration::from_millis(timeout_ms))
            .json(&payload);
        if let Some(ref key) = self.cfg.api_key
            && !key.trim().is_empty()
        {
            req = req.bearer_auth(key.trim());
        }
        let resp = req.send().map_err(|e| {
            if e.is_timeout() {
                BenchError::AgentTimeout(timeout_ms)
            } else {
                BenchError::AgentHttp(format!("request to {endpoint} failed: {e}"))
            }
        })?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().unwrap_or_default();
            return Err(BenchError::AgentHttp(format!(
                "endpoint returned HTTP {status}: {body}"
            )));
        }
        let parsed: ChatCompletionResponse = resp
            .json()
            .map_err(|e| BenchError::AgentHttp(format!("invalid completion JSON: {e}")))?;
        Ok(parsed
            .choices
            .first()
            .and_then(|c| c.message.content.as_deref())
            .unwrap_or("")
            .trim()
            .to_string())
    }
}

impl Agent for OpenAiCompatAgent {
    fn select_move(
        &self,
        obs: &PublicObservation,
        legal_moves: Option<&[Move]>,
        recent_moves: &[String],
        timeout_ms: u64,
    ) -> Result<AgentDecision, BenchError> {
        let t0 = Instant::now();
        let user_prompt = format_observation_prompt(obs, legal_moves, recent_moves);
        let retry_attempt = extract_illegal_retry(recent_moves).map(|(_, attempt)| attempt);
        let temperature = retry_temperature_for_attempt(retry_attempt);
        let raw_content = self.post_chat_completion(&user_prompt, temperature, timeout_ms)?;
        let token = extract_first_move_token(&raw_content);
        let latency_ms = t0.elapsed().as_millis() as u64;

        match parse_move(&token) {
            Ok(mv) => Ok(AgentDecision {
                raw_text: token,
                proposed_move: Some(mv),
                parse_error: None,
                latency_ms,
            }),
            Err(err) => Ok(AgentDecision {
                raw_text: raw_content,
                proposed_move: None,
                parse_error: Some(err.to_string()),
                latency_ms,
            }),
        }
    }
}

/// Formats a compact, deterministic prompt from [`PublicObservation`] (never leaks hidden cards).
#[must_use]
pub fn format_observation_prompt(
    obs: &PublicObservation,
    legal_moves: Option<&[Move]>,
    recent_moves: &[String],
) -> String {
    let mut out = String::with_capacity(512);
    let _ = writeln!(
        out,
        "Turn: {} | Stock: {} | Waste({}): {}",
        obs.turn,
        obs.stock_count,
        obs.waste_count,
        obs.waste_top
            .map_or_else(|| "-".to_string(), |c| c.to_string())
    );

    out.push_str("Foundations:");
    for suit in Suit::ALL {
        let top = obs
            .foundations
            .get(suit.foundation_index())
            .copied()
            .flatten()
            .map_or_else(|| "-".to_string(), |c| c.to_string());
        let _ = write!(out, " {}={}", suit.code(), top);
    }
    out.push('\n');

    for (idx, col) in obs.tableau.iter().enumerate() {
        let _ = write!(out, "T{} [down={}]:", idx + 1, col.face_down_count);
        if col.face_up.is_empty() {
            out.push_str(" (empty)");
        } else {
            for card in &col.face_up {
                let _ = write!(out, " {card}");
            }
        }
        out.push('\n');
    }

    let legal_history: Vec<&str> = recent_moves
        .iter()
        .map(String::as_str)
        .filter(|mv| !mv.contains("[ILLEGAL"))
        .collect();
    if !legal_history.is_empty() {
        out.push_str("Recent moves (do not repeat/undo):");
        for mv in legal_history {
            let _ = write!(out, " {mv}");
        }
        out.push('\n');
    }

    if let Some(moves) = legal_moves {
        out.push_str("Legal moves:");
        for mv in moves {
            let _ = write!(out, " {mv}");
        }
        out.push('\n');
    }
    if let Some((bad_move, prior_failures)) = extract_illegal_retry(recent_moves) {
        let next_attempt = prior_failures.saturating_add(1);
        let _ = write!(
            out,
            "Retry {next_attempt}/3: '{bad_move}' is ILLEGAL. Pick a DIFFERENT exact token from Legal moves above:"
        );
    } else {
        out.push_str("Choose the best move token:");
    }
    out
}

fn extract_illegal_retry(recent_moves: &[String]) -> Option<(&str, u32)> {
    recent_moves.iter().rev().find_map(|entry| {
        let (token, rest) = entry.split_once(" [ILLEGAL")?;
        let attempt = rest
            .split('#')
            .nth(1)
            .and_then(|s| s.trim_end_matches(']').parse::<u32>().ok())
            .unwrap_or(1);
        Some((token.trim(), attempt))
    })
}

const fn retry_temperature_for_attempt(attempt: Option<u32>) -> f32 {
    match attempt {
        None => 0.0,
        Some(1) => RETRY_TEMPERATURE_STEP_1,
        Some(_) => RETRY_TEMPERATURE_STEP_2,
    }
}

fn strip_think_blocks(raw: &str) -> &str {
    if let Some(end_idx) = raw.rfind("</think>")
        && let Some(after) = raw.get((end_idx + "</think>".len())..)
    {
        let trimmed = after.trim();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    raw
}

fn extract_first_move_token(raw: &str) -> String {
    let cleaned = strip_think_blocks(raw);
    let mut first = String::new();
    for part in cleaned.split_whitespace() {
        let trimmed = part.trim_matches(|ch: char| {
            matches!(
                ch,
                '`' | '"' | '\'' | '.' | ',' | ':' | ';' | '*' | '(' | ')'
            )
        });
        if first.is_empty() && !trimmed.is_empty() {
            first = trimmed.to_string();
        }
        if parse_move(trimmed).is_ok() {
            return trimmed.to_string();
        }
    }
    first
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineState;

    #[test]
    fn greedy_agent_selects_legal_moves_deterministically() {
        let state = EngineState::from_seed(0x5011_0001);
        let obs = state.public_observation();
        let legal = state.legal_moves();
        let agent = GreedyAgent;
        let decision = agent.select_move(&obs, Some(&legal), &[], 5_000);
        assert!(matches!(decision, Ok(ref d) if d.proposed_move.is_some()));
    }

    #[test]
    fn extract_token_strips_markdown_backticks() {
        assert_eq!(extract_first_move_token("`W->T3`"), "W->T3");
        assert_eq!(extract_first_move_token("DRAW.\nReasoning..."), "DRAW");
        assert_eq!(
            extract_first_move_token("<think>hmm</think> Move: T1->F"),
            "T1->F"
        );
    }

    #[test]
    fn illegal_retry_prompts_and_temperatures_escalate_across_attempts() {
        let state = EngineState::from_seed(0x5011_0001);
        let obs = state.public_observation();
        let legal = state.legal_moves();

        let retry1_history = vec!["W->T1 [ILLEGAL #1]".to_string()];
        let retry2_history = vec!["W->T1 [ILLEGAL #2]".to_string()];

        let prompt1 = format_observation_prompt(&obs, Some(&legal), &retry1_history);
        let prompt2 = format_observation_prompt(&obs, Some(&legal), &retry2_history);

        assert!(prompt1.contains("Retry 2/3: 'W->T1' is ILLEGAL."));
        assert!(prompt2.contains("Retry 3/3: 'W->T1' is ILLEGAL."));
        assert_ne!(prompt1, prompt2);

        assert_eq!(extract_illegal_retry(&retry1_history), Some(("W->T1", 1)));
        assert_eq!(extract_illegal_retry(&retry2_history), Some(("W->T1", 2)));
        assert_eq!(retry_temperature_for_attempt(None), 0.0);
        assert_eq!(
            retry_temperature_for_attempt(Some(1)),
            RETRY_TEMPERATURE_STEP_1
        );
        assert_eq!(
            retry_temperature_for_attempt(Some(2)),
            RETRY_TEMPERATURE_STEP_2
        );
    }
}
