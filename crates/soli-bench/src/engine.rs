/*
######################################################
||                                                  ||
||  File:       engine.rs                           ||
||  Abstract:   Deterministic Klondike Turn-1 core. ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Deterministic Klondike Solitaire (Turn-1 / Draw-1) rules engine.
//!
//! All deck dealing, legal move enumeration, canonical move parsing, cycle
//! detection, and zero-leakage [`PublicObservation`] projections live in this
//! module so the TypeScript viewer stays a pure stateless renderer.

use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;
use serde::Serialize;

use crate::BenchError;
use crate::CYCLE_REPEAT_LIMIT;

/// Number of playing cards in a standard deck.
pub const DECK_SIZE: usize = 52;

/// Number of Klondike tableau columns.
pub const TABLEAU_COLS: usize = 7;

/// Number of Klondike foundation piles (one per suit).
pub const FOUNDATION_PILES: usize = 4;

/// Playing card suit in canonical order (`Clubs`, `Diamonds`, `Hearts`, `Spades`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Suit {
    /// Clubs (black).
    Clubs = 0,
    /// Diamonds (red).
    Diamonds = 1,
    /// Hearts (red).
    Hearts = 2,
    /// Spades (black).
    Spades = 3,
}

impl Suit {
    /// All four suits in canonical foundation index order.
    pub const ALL: [Self; FOUNDATION_PILES] =
        [Self::Clubs, Self::Diamonds, Self::Hearts, Self::Spades];

    /// Returns `true` for red suits (`Diamonds` and `Hearts`).
    #[must_use]
    pub const fn is_red(self) -> bool {
        matches!(self, Self::Diamonds | Self::Hearts)
    }

    /// Returns the zero-based foundation pile index (`0..4`).
    #[must_use]
    pub const fn foundation_index(self) -> usize {
        self as usize
    }

    /// Returns the single-letter canonical suit code (`C`, `D`, `H`, `S`).
    #[must_use]
    pub const fn code(self) -> char {
        match self {
            Self::Clubs => 'C',
            Self::Diamonds => 'D',
            Self::Hearts => 'H',
            Self::Spades => 'S',
        }
    }

    /// Parses a single-letter suit code (`C`, `D`, `H`, `S`, case-insensitive).
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::IllegalMove`] if `ch` is not a valid suit code.
    pub fn from_code(ch: char) -> Result<Self, BenchError> {
        match ch.to_ascii_uppercase() {
            'C' => Ok(Self::Clubs),
            'D' => Ok(Self::Diamonds),
            'H' => Ok(Self::Hearts),
            'S' => Ok(Self::Spades),
            other => Err(BenchError::IllegalMove(format!(
                "unknown suit code '{other}'"
            ))),
        }
    }
}

/// Playing card rank from `Ace` (`1`) through `King` (`13`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum Rank {
    /// Ace (value 1).
    Ace = 1,
    /// Two (value 2).
    Two = 2,
    /// Three (value 3).
    Three = 3,
    /// Four (value 4).
    Four = 4,
    /// Five (value 5).
    Five = 5,
    /// Six (value 6).
    Six = 6,
    /// Seven (value 7).
    Seven = 7,
    /// Eight (value 8).
    Eight = 8,
    /// Nine (value 9).
    Nine = 9,
    /// Ten (value 10).
    Ten = 10,
    /// Jack (value 11).
    Jack = 11,
    /// Queen (value 12).
    Queen = 12,
    /// King (value 13).
    King = 13,
}

impl Rank {
    /// All 13 ranks in ascending order (`Ace` through `King`).
    pub const ALL: [Self; 13] = [
        Self::Ace,
        Self::Two,
        Self::Three,
        Self::Four,
        Self::Five,
        Self::Six,
        Self::Seven,
        Self::Eight,
        Self::Nine,
        Self::Ten,
        Self::Jack,
        Self::Queen,
        Self::King,
    ];

    /// Numeric value in `1..=13`.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Canonical short rank label (`"A"`, `"2"`..`"10"`, `"J"`, `"Q"`, `"K"`).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ace => "A",
            Self::Two => "2",
            Self::Three => "3",
            Self::Four => "4",
            Self::Five => "5",
            Self::Six => "6",
            Self::Seven => "7",
            Self::Eight => "8",
            Self::Nine => "9",
            Self::Ten => "10",
            Self::Jack => "J",
            Self::Queen => "Q",
            Self::King => "K",
        }
    }
}

/// A single playing card identified by [`Suit`] and [`Rank`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Card {
    /// Card suit.
    pub suit: Suit,
    /// Card rank.
    pub rank: Rank,
}

impl Card {
    /// Creates a new card.
    #[must_use]
    pub const fn new(suit: Suit, rank: Rank) -> Self {
        Self { suit, rank }
    }

    /// Unique compact card ID in `0..52` (`suit * 13 + (rank - 1)`).
    #[must_use]
    pub const fn compact_id(self) -> u8 {
        (self.suit as u8) * 13 + (self.rank as u8 - 1)
    }

    /// Returns `true` if `self` can be placed directly onto `target` in a tableau column
    /// (alternating color and rank strictly one lower).
    #[must_use]
    pub const fn can_stack_on_tableau(self, target: Self) -> bool {
        self.suit.is_red() != target.suit.is_red() && self.rank.as_u8() + 1 == target.rank.as_u8()
    }
}

impl fmt::Display for Card {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.rank.code(), self.suit.code())
    }
}

/// Canonical Klondike move action shared across engine, LLM prompts, and replay traces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Move {
    /// Flip the top card from stock onto the waste pile (`DRAW`).
    Draw,
    /// Turn the entire waste pile back over into an empty stock (`RECYCLE`).
    Recycle,
    /// Move the top waste card onto its matching suit foundation (`W->F`).
    WasteToFoundation,
    /// Move the top waste card onto 0-based tableau column `dst` (`W->T1`..`W->T7`).
    WasteToTableau {
        /// Destination tableau column index (`0..7`).
        dst: u8,
    },
    /// Move the top face-up card from 0-based tableau column `src` to its foundation (`T1->F`).
    TableauToFoundation {
        /// Source tableau column index (`0..7`).
        src: u8,
    },
    /// Move `count` face-up cards from `src` tableau column onto `dst` tableau column (`T1:2->T4`).
    TableauToTableau {
        /// Source tableau column index (`0..7`).
        src: u8,
        /// Number of face-up cards to move (`>= 1`).
        count: u8,
        /// Destination tableau column index (`0..7`).
        dst: u8,
    },
    /// Move the top card from a suit foundation back onto `dst` tableau column (`FS->T3`).
    FoundationToTableau {
        /// Source foundation suit.
        suit: Suit,
        /// Destination tableau column index (`0..7`).
        dst: u8,
    },
}

impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Draw => write!(f, "DRAW"),
            Self::Recycle => write!(f, "RECYCLE"),
            Self::WasteToFoundation => write!(f, "W->F"),
            Self::WasteToTableau { dst } => write!(f, "W->T{}", dst + 1),
            Self::TableauToFoundation { src } => write!(f, "T{}->F", src + 1),
            Self::TableauToTableau { src, count, dst } => {
                if count == 1 {
                    write!(f, "T{}->T{}", src + 1, dst + 1)
                } else {
                    write!(f, "T{}:{count}->T{}", src + 1, dst + 1)
                }
            }
            Self::FoundationToTableau { suit, dst } => {
                write!(f, "F{}->T{}", suit.code(), dst + 1)
            }
        }
    }
}

/// Parses a canonical move token (`DRAW`, `RECYCLE`, `W->F`, `W->T3`, `T1->F`, `T2:3->T5`,
/// `FS->T4`) with strict validation and zero silent fallback.
///
/// # Errors
///
/// Returns [`BenchError::IllegalMove`] if the string is syntactically invalid or references
/// an out-of-range tableau column or zero card count.
pub fn parse_move(raw: &str) -> Result<Move, BenchError> {
    let trimmed = raw.trim().to_ascii_uppercase();
    if trimmed == "DRAW" {
        return Ok(Move::Draw);
    }
    if trimmed == "RECYCLE" {
        return Ok(Move::Recycle);
    }

    let Some((lhs, rhs)) = trimmed.split_once("->") else {
        return Err(BenchError::IllegalMove(format!(
            "unrecognized move syntax '{raw}'"
        )));
    };

    if lhs == "W" {
        if rhs == "F" {
            return Ok(Move::WasteToFoundation);
        }
        let dst = parse_tableau_col(rhs)?;
        return Ok(Move::WasteToTableau { dst });
    }

    if let Some(suit_str) = lhs.strip_prefix('F') {
        let mut chars = suit_str.chars();
        let (Some(ch), None) = (chars.next(), chars.next()) else {
            return Err(BenchError::IllegalMove(format!(
                "invalid foundation source '{lhs}'"
            )));
        };
        let suit = Suit::from_code(ch)?;
        let dst = parse_tableau_col(rhs)?;
        return Ok(Move::FoundationToTableau { suit, dst });
    }

    if lhs.starts_with('T') {
        let (src, count) = parse_tableau_src_and_count(lhs)?;
        if rhs == "F" {
            if count != 1 {
                return Err(BenchError::IllegalMove(format!(
                    "foundation moves transfer exactly 1 card, got '{raw}'"
                )));
            }
            return Ok(Move::TableauToFoundation { src });
        }
        let dst = parse_tableau_col(rhs)?;
        if src == dst {
            return Err(BenchError::IllegalMove(format!(
                "source and destination tableau columns are identical in '{raw}'"
            )));
        }
        return Ok(Move::TableauToTableau { src, count, dst });
    }

    Err(BenchError::IllegalMove(format!(
        "unrecognized move source '{lhs}' in '{raw}'"
    )))
}

fn parse_tableau_col(token: &str) -> Result<u8, BenchError> {
    let Some(num_str) = token.strip_prefix('T') else {
        return Err(BenchError::IllegalMove(format!(
            "expected tableau column T1..T7, got '{token}'"
        )));
    };
    let col: u8 = num_str
        .parse()
        .map_err(|_| BenchError::IllegalMove(format!("invalid tableau column index '{token}'")))?;
    if !(1..=7).contains(&col) {
        return Err(BenchError::IllegalMove(format!(
            "tableau column out of range 1..=7: '{token}'"
        )));
    }
    Ok(col - 1)
}

fn parse_tableau_src_and_count(token: &str) -> Result<(u8, u8), BenchError> {
    if let Some((col_part, count_part)) = token.split_once(':') {
        let src = parse_tableau_col(col_part)?;
        let count: u8 = count_part
            .parse()
            .map_err(|_| BenchError::IllegalMove(format!("invalid card count in '{token}'")))?;
        if count == 0 || usize::from(count) > DECK_SIZE {
            return Err(BenchError::IllegalMove(format!(
                "card count must be in 1..={DECK_SIZE}, got {count}"
            )));
        }
        Ok((src, count))
    } else {
        let src = parse_tableau_col(token)?;
        Ok((src, 1))
    }
}

/// Public-only view of a single tableau column (strictly hides face-down card identities).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicTableauColumn {
    /// Count of face-down cards beneath the face-up stack.
    pub face_down_count: usize,
    /// Ordered face-up cards from deepest to top-most.
    pub face_up: Vec<Card>,
}

/// Zero-leakage board projection passed to LLM and classical agents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicObservation {
    /// Number of cards remaining face-down in stock.
    pub stock_count: usize,
    /// Top visible card in the waste pile, if any.
    pub waste_top: Option<Card>,
    /// Total cards currently in the waste pile.
    pub waste_count: usize,
    /// Top visible card on each suit foundation (`Clubs`, `Diamonds`, `Hearts`, `Spades`).
    pub foundations: [Option<Card>; FOUNDATION_PILES],
    /// Public view of all 7 tableau columns.
    pub tableau: [PublicTableauColumn; TABLEAU_COLS],
    /// Zero-based turn index completed so far.
    pub turn: u32,
}

/// Full-visibility tableau column used solely for human Post-Move Inspection in the viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenTableauColumn {
    /// Face-down cards from bottom to top.
    pub face_down: Vec<Card>,
    /// Face-up cards from bottom to top.
    pub face_up: Vec<Card>,
}

/// Full-visibility board snapshot emitted exclusively to the human designer's viewer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenBoardSnapshot {
    /// Face-down stock cards (top of stock is last element).
    pub stock: Vec<Card>,
    /// Face-up waste cards (top of waste is last element).
    pub waste: Vec<Card>,
    /// Complete foundation piles in canonical suit order.
    pub foundations: [Vec<Card>; FOUNDATION_PILES],
    /// Complete tableau columns including face-down cards.
    pub tableau: [OpenTableauColumn; TABLEAU_COLS],
    /// Zero-based turn index completed so far.
    pub turn: u32,
}

/// Outcome returned after a legal move is applied to [`EngineState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveOutcome {
    /// `true` when all 52 cards occupy the foundations.
    pub is_won: bool,
    /// `true` when the resulting board state was already visited earlier in the episode.
    pub is_state_repeat: bool,
    /// `true` when the resulting board state has appeared [`CYCLE_REPEAT_LIMIT`] times.
    pub is_cycle_abort: bool,
    /// Total number of cards currently placed on foundations (`0..=52`).
    pub foundation_cards: usize,
}

/// Terminal status recorded when an episode ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TerminalStatus {
    /// All 52 cards placed on the four foundations.
    Won,
    /// No legal moves remain.
    Stuck,
    /// Board state repeated [`CYCLE_REPEAT_LIMIT`] times.
    CycleAbort,
    /// Episode reached its configured turn cap.
    TurnLimit,
    /// Agent exceeded consecutive illegal move retries.
    IllegalAbort,
    /// Agent timed out on a move.
    Timeout,
}

/// Internal tableau column storage inside [`EngineState`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct TableauColumn {
    face_down: Vec<Card>,
    face_up: Vec<Card>,
}

/// Authoritative Klondike Turn-1 game state owned exclusively by Rust.
#[derive(Debug, Clone)]
pub struct EngineState {
    seed: u64,
    stock: Vec<Card>,
    waste: Vec<Card>,
    foundations: [Vec<Card>; FOUNDATION_PILES],
    tableau: [TableauColumn; TABLEAU_COLS],
    turn: u32,
    state_counts: HashMap<Vec<u8>, u32>,
}

impl EngineState {
    /// Initializes a deterministic Klondike Turn-1 deal from a `SplitMix64` `seed`.
    #[must_use]
    pub fn from_seed(seed: u64) -> Self {
        let mut deck = canonical_deck();
        shuffle_splitmix64(&mut deck, seed);

        let mut deck_iter = deck.into_iter();
        let tableau = std::array::from_fn(|col_idx| {
            let face_down: Vec<Card> = deck_iter.by_ref().take(col_idx).collect();
            let face_up: Vec<Card> = deck_iter.by_ref().take(1).collect();
            TableauColumn { face_down, face_up }
        });

        let stock: Vec<Card> = deck_iter.collect();
        let mut state = Self {
            seed,
            stock,
            waste: Vec::with_capacity(24),
            foundations: std::array::from_fn(|_| Vec::with_capacity(13)),
            tableau,
            turn: 0,
            state_counts: HashMap::new(),
        };
        let initial_fp = state.board_fingerprint();
        state.state_counts.insert(initial_fp, 1);
        state
    }

    /// Returns the `SplitMix64` seed used to deal this game.
    #[must_use]
    pub const fn seed(&self) -> u64 {
        self.seed
    }

    /// Returns the number of legal moves applied so far.
    #[must_use]
    pub const fn turn(&self) -> u32 {
        self.turn
    }

    /// Returns the total number of cards placed across all four foundations (`0..=52`).
    #[must_use]
    pub fn foundation_card_count(&self) -> usize {
        self.foundations.iter().map(Vec::len).sum()
    }

    /// Returns `true` when all 52 cards occupy the four foundations.
    #[must_use]
    pub fn is_won(&self) -> bool {
        self.foundation_card_count() == DECK_SIZE
    }

    /// Projects the current state into a zero-leakage [`PublicObservation`].
    #[must_use]
    pub fn public_observation(&self) -> PublicObservation {
        let foundations = self.foundations.each_ref().map(|pile| pile.last().copied());
        let tableau = self.tableau.each_ref().map(|col| PublicTableauColumn {
            face_down_count: col.face_down.len(),
            face_up: col.face_up.clone(),
        });
        PublicObservation {
            stock_count: self.stock.len(),
            waste_top: self.waste.last().copied(),
            waste_count: self.waste.len(),
            foundations,
            tableau,
            turn: self.turn,
        }
    }

    /// Projects the current state into a full-visibility [`OpenBoardSnapshot`] for human inspection.
    #[must_use]
    pub fn open_snapshot(&self) -> OpenBoardSnapshot {
        let tableau = self.tableau.each_ref().map(|col| OpenTableauColumn {
            face_down: col.face_down.clone(),
            face_up: col.face_up.clone(),
        });
        OpenBoardSnapshot {
            stock: self.stock.clone(),
            waste: self.waste.clone(),
            foundations: self.foundations.clone(),
            tableau,
            turn: self.turn,
        }
    }

    /// Enumerates all legal Klondike Turn-1 moves in a deterministic canonical order.
    #[must_use]
    pub fn legal_moves(&self) -> Vec<Move> {
        let mut moves = Vec::new();
        self.push_foundation_moves(&mut moves);
        self.push_tableau_to_tableau_moves(&mut moves);
        self.push_waste_to_tableau_moves(&mut moves);

        if !self.stock.is_empty() {
            moves.push(Move::Draw);
        } else if !self.waste.is_empty() {
            moves.push(Move::Recycle);
        }

        self.push_foundation_to_tableau_moves(&mut moves);
        moves
    }

    /// Enumerates legal moves that avoid immediate state repetition and regressive
    /// foundation/empty-column yo-yo loops (e.g. pulling A/2/3 back off foundations or
    /// shuttling a card between two identical stacks). Falls back to all non-repeating moves,
    /// then all legal moves, if no progressive fresh move exists.
    #[must_use]
    pub fn non_repeating_legal_moves(&self) -> Vec<Move> {
        let all = self.legal_moves();
        let fresh: Vec<Move> = all
            .iter()
            .copied()
            .filter(|&mv| {
                let mut probe = self.clone();
                probe.apply_move(mv).is_ok()
                    && !self.state_counts.contains_key(&probe.board_fingerprint())
            })
            .collect();
        let progressive: Vec<Move> = fresh
            .iter()
            .copied()
            .filter(|&mv| !self.is_regressive_or_noop_move(mv))
            .collect();
        if !progressive.is_empty() {
            progressive
        } else if !fresh.is_empty() {
            fresh
        } else {
            all
        }
    }

    /// Returns `true` when no progressive non-draw/recycle move exists anywhere in the
    /// full stock/waste cycle, meaning further `DRAW`/`RECYCLE` turns can only loop.
    #[must_use]
    pub fn is_stock_cycle_deadlocked(&self) -> bool {
        let mut probe = self.clone();
        let max_steps = probe.stock.len() + probe.waste.len() + 1;
        for _ in 0..max_steps {
            let has_board_progress = probe.legal_moves().into_iter().any(|mv| {
                !matches!(mv, Move::Draw | Move::Recycle) && !probe.is_regressive_or_noop_move(mv)
            });
            if has_board_progress {
                return false;
            }
            let next_cycle_move = if !probe.stock.is_empty() {
                Move::Draw
            } else if !probe.waste.is_empty() {
                Move::Recycle
            } else {
                return true;
            };
            if probe.apply_move(next_cycle_move).is_err() {
                return true;
            }
        }
        true
    }

    fn is_regressive_or_noop_move(&self, mv: Move) -> bool {
        match mv {
            Move::FoundationToTableau { .. } => true,
            Move::TableauToTableau { src, count, dst } => {
                let (Some(src_col), Some(dst_col)) = (
                    self.tableau.get(usize::from(src)),
                    self.tableau.get(usize::from(dst)),
                ) else {
                    return false;
                };
                let count_usize = usize::from(count);
                let empty_king_shuffle = src_col.face_down.is_empty()
                    && count_usize == src_col.face_up.len()
                    && dst_col.face_down.is_empty()
                    && dst_col.face_up.is_empty();
                let useless_partial_split = count_usize < src_col.face_up.len()
                    && src_col
                        .face_up
                        .get(src_col.face_up.len() - count_usize - 1)
                        .is_some_and(|&uncovered| !self.can_place_on_foundation(uncovered));
                empty_king_shuffle || useless_partial_split
            }
            Move::Draw
            | Move::Recycle
            | Move::WasteToFoundation
            | Move::WasteToTableau { .. }
            | Move::TableauToFoundation { .. } => false,
        }
    }

    /// Validates and applies `mv` to this state, updating turn count and cycle tracking.
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::IllegalMove`] without mutating the board if `mv` violates
    /// Klondike rules in the current position.
    pub fn apply_move(&mut self, mv: Move) -> Result<MoveOutcome, BenchError> {
        if !self.is_move_legal(mv) {
            return Err(BenchError::IllegalMove(format!(
                "move '{mv}' is not legal on turn {}",
                self.turn
            )));
        }

        match mv {
            Move::Draw => {
                if let Some(card) = self.stock.pop() {
                    self.waste.push(card);
                }
            }
            Move::Recycle => {
                while let Some(card) = self.waste.pop() {
                    self.stock.push(card);
                }
            }
            Move::WasteToFoundation => {
                if let Some(card) = self.waste.pop()
                    && let Some(pile) = self.foundations.get_mut(card.suit.foundation_index())
                {
                    pile.push(card);
                }
            }
            Move::WasteToTableau { dst } => {
                if let Some(card) = self.waste.pop()
                    && let Some(col) = self.tableau.get_mut(usize::from(dst))
                {
                    col.face_up.push(card);
                }
            }
            Move::TableauToFoundation { src } => {
                let src_idx = usize::from(src);
                let popped = self
                    .tableau
                    .get_mut(src_idx)
                    .and_then(|col| col.face_up.pop());
                if let Some(card) = popped
                    && let Some(pile) = self.foundations.get_mut(card.suit.foundation_index())
                {
                    pile.push(card);
                    self.flip_exposed_tableau_card(src_idx);
                }
            }
            Move::TableauToTableau { src, count, dst } => {
                let src_idx = usize::from(src);
                let dst_idx = usize::from(dst);
                let moved: Vec<Card> = self.tableau.get_mut(src_idx).map_or_else(Vec::new, |col| {
                    let split_at = col.face_up.len().saturating_sub(usize::from(count));
                    col.face_up.drain(split_at..).collect()
                });
                if let Some(dst_col) = self.tableau.get_mut(dst_idx) {
                    dst_col.face_up.extend(moved);
                }
                self.flip_exposed_tableau_card(src_idx);
            }
            Move::FoundationToTableau { suit, dst } => {
                let popped = self
                    .foundations
                    .get_mut(suit.foundation_index())
                    .and_then(Vec::pop);
                if let Some(card) = popped
                    && let Some(col) = self.tableau.get_mut(usize::from(dst))
                {
                    col.face_up.push(card);
                }
            }
        }

        self.turn = self.turn.saturating_add(1);
        let fp = self.board_fingerprint();
        let count = self.state_counts.entry(fp).or_insert(0);
        *count = count.saturating_add(1);
        let is_state_repeat = *count > 1;
        let is_cycle_abort = *count >= CYCLE_REPEAT_LIMIT;

        Ok(MoveOutcome {
            is_won: self.is_won(),
            is_state_repeat,
            is_cycle_abort,
            foundation_cards: self.foundation_card_count(),
        })
    }

    /// Verifies the 52-card bijection invariant: every card in the deck appears exactly once.
    ///
    /// # Errors
    ///
    /// Returns [`BenchError::InvalidParameter`] if any card is missing or duplicated.
    pub fn verify_bijection(&self) -> Result<(), BenchError> {
        let mut seen = [false; DECK_SIZE];
        let mut total = 0usize;

        let mut visit = |card: Card| -> Result<(), BenchError> {
            let idx = usize::from(card.compact_id());
            let Some(slot) = seen.get_mut(idx) else {
                return Err(BenchError::InvalidParameter(format!(
                    "card id out of range: {card}"
                )));
            };
            if *slot {
                return Err(BenchError::InvalidParameter(format!(
                    "duplicate card detected in state: {card}"
                )));
            }
            *slot = true;
            total += 1;
            Ok(())
        };

        for &card in &self.stock {
            visit(card)?;
        }
        for &card in &self.waste {
            visit(card)?;
        }
        for pile in &self.foundations {
            for &card in pile {
                visit(card)?;
            }
        }
        for col in &self.tableau {
            for &card in &col.face_down {
                visit(card)?;
            }
            for &card in &col.face_up {
                visit(card)?;
            }
        }

        if total != DECK_SIZE {
            return Err(BenchError::InvalidParameter(format!(
                "deck bijection violated: expected {DECK_SIZE} cards, found {total}"
            )));
        }
        Ok(())
    }

    fn push_foundation_moves(&self, moves: &mut Vec<Move>) {
        for (src_idx, col) in self.tableau.iter().enumerate() {
            if let Some(&top) = col.face_up.last()
                && self.can_place_on_foundation(top)
            {
                moves.push(Move::TableauToFoundation { src: src_idx as u8 });
            }
        }
        if let Some(&top) = self.waste.last()
            && self.can_place_on_foundation(top)
        {
            moves.push(Move::WasteToFoundation);
        }
    }

    fn push_tableau_to_tableau_moves(&self, moves: &mut Vec<Move>) {
        for (src_idx, src_col) in self.tableau.iter().enumerate() {
            self.push_tableau_moves_from_col(src_idx, src_col, moves);
        }
    }

    fn push_tableau_moves_from_col(
        &self,
        src_idx: usize,
        src_col: &TableauColumn,
        moves: &mut Vec<Move>,
    ) {
        let face_up_len = src_col.face_up.len();
        for (start, &moving_bottom) in src_col.face_up.iter().enumerate() {
            let count = (face_up_len - start) as u8;
            let legal_dsts = self
                .tableau
                .iter()
                .enumerate()
                .filter(|(dst_idx, dst_col)| {
                    *dst_idx != src_idx && can_place_on_tableau_col(moving_bottom, dst_col)
                });
            for (dst_idx, _) in legal_dsts {
                moves.push(Move::TableauToTableau {
                    src: src_idx as u8,
                    count,
                    dst: dst_idx as u8,
                });
            }
        }
    }

    fn push_waste_to_tableau_moves(&self, moves: &mut Vec<Move>) {
        let Some(&top) = self.waste.last() else {
            return;
        };
        for (dst_idx, dst_col) in self.tableau.iter().enumerate() {
            if can_place_on_tableau_col(top, dst_col) {
                moves.push(Move::WasteToTableau { dst: dst_idx as u8 });
            }
        }
    }

    fn push_foundation_to_tableau_moves(&self, moves: &mut Vec<Move>) {
        for suit in Suit::ALL {
            let Some(&top) = self
                .foundations
                .get(suit.foundation_index())
                .and_then(|pile| pile.last())
            else {
                continue;
            };
            let legal_dsts = self
                .tableau
                .iter()
                .enumerate()
                .filter(|(_, dst_col)| can_place_on_tableau_col(top, dst_col));
            for (dst_idx, _) in legal_dsts {
                moves.push(Move::FoundationToTableau {
                    suit,
                    dst: dst_idx as u8,
                });
            }
        }
    }

    fn is_move_legal(&self, mv: Move) -> bool {
        match mv {
            Move::Draw => !self.stock.is_empty(),
            Move::Recycle => self.stock.is_empty() && !self.waste.is_empty(),
            Move::WasteToFoundation => self
                .waste
                .last()
                .is_some_and(|&card| self.can_place_on_foundation(card)),
            Move::WasteToTableau { dst } => {
                let Some(dst_col) = self.tableau.get(usize::from(dst)) else {
                    return false;
                };
                self.waste
                    .last()
                    .is_some_and(|&card| can_place_on_tableau_col(card, dst_col))
            }
            Move::TableauToFoundation { src } => {
                let Some(src_col) = self.tableau.get(usize::from(src)) else {
                    return false;
                };
                src_col
                    .face_up
                    .last()
                    .is_some_and(|&card| self.can_place_on_foundation(card))
            }
            Move::TableauToTableau { src, count, dst } => {
                if src == dst || count == 0 {
                    return false;
                }
                let (Some(src_col), Some(dst_col)) = (
                    self.tableau.get(usize::from(src)),
                    self.tableau.get(usize::from(dst)),
                ) else {
                    return false;
                };
                let count_usize = usize::from(count);
                let Some(&moving_bottom) = src_col
                    .face_up
                    .len()
                    .checked_sub(count_usize)
                    .and_then(|idx| src_col.face_up.get(idx))
                else {
                    return false;
                };
                can_place_on_tableau_col(moving_bottom, dst_col)
            }
            Move::FoundationToTableau { suit, dst } => {
                let Some(dst_col) = self.tableau.get(usize::from(dst)) else {
                    return false;
                };
                self.foundations
                    .get(suit.foundation_index())
                    .and_then(|pile| pile.last())
                    .is_some_and(|&card| can_place_on_tableau_col(card, dst_col))
            }
        }
    }

    fn can_place_on_foundation(&self, card: Card) -> bool {
        let Some(pile) = self.foundations.get(card.suit.foundation_index()) else {
            return false;
        };
        match pile.last() {
            None => card.rank == Rank::Ace,
            Some(&top) => card.rank.as_u8() == top.rank.as_u8() + 1,
        }
    }

    fn flip_exposed_tableau_card(&mut self, col_idx: usize) {
        if let Some(col) = self.tableau.get_mut(col_idx)
            && col.face_up.is_empty()
            && let Some(card) = col.face_down.pop()
        {
            col.face_up.push(card);
        }
    }

    fn board_fingerprint(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(72);
        buf.push(self.stock.len() as u8);
        for &c in &self.stock {
            buf.push(c.compact_id());
        }
        buf.push(self.waste.len() as u8);
        for &c in &self.waste {
            buf.push(c.compact_id());
        }
        for pile in &self.foundations {
            buf.push(pile.len() as u8);
        }
        for col in &self.tableau {
            buf.push(col.face_down.len() as u8);
            for &c in &col.face_down {
                buf.push(c.compact_id());
            }
            buf.push(col.face_up.len() as u8);
            for &c in &col.face_up {
                buf.push(c.compact_id());
            }
        }
        buf
    }
}

fn can_place_on_tableau_col(card: Card, dst: &TableauColumn) -> bool {
    match dst.face_up.last() {
        None => dst.face_down.is_empty() && card.rank == Rank::King,
        Some(&target) => card.can_stack_on_tableau(target),
    }
}

fn canonical_deck() -> [Card; DECK_SIZE] {
    std::array::from_fn(|idx| {
        let suit = Suit::ALL.get(idx / 13).copied().unwrap_or(Suit::Clubs);
        let rank = Rank::ALL.get(idx % 13).copied().unwrap_or(Rank::Ace);
        Card::new(suit, rank)
    })
}

fn shuffle_splitmix64(deck: &mut [Card; DECK_SIZE], seed: u64) {
    let mut state = seed;
    for i in (1..DECK_SIZE).rev() {
        let rnd = splitmix64_next(&mut state);
        let j = (rnd % ((i + 1) as u64)) as usize;
        deck.swap(i, j);
    }
}

const fn splitmix64_next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn initial_deal_preserves_bijection_and_layout() {
        let state = EngineState::from_seed(0x5011_0001);
        assert_eq!(state.verify_bijection(), Ok(()));
        let obs = state.public_observation();
        assert_eq!(obs.stock_count, 24);
        assert_eq!(obs.waste_count, 0);
        assert_eq!(obs.waste_top, None);
        for (col_idx, col) in obs.tableau.iter().enumerate() {
            assert_eq!(col.face_down_count, col_idx);
            assert_eq!(col.face_up.len(), 1);
        }
    }

    #[test]
    fn same_seed_deals_identically_and_different_seeds_diverge() {
        let a = EngineState::from_seed(42);
        let b = EngineState::from_seed(42);
        let c = EngineState::from_seed(43);
        assert_eq!(a.open_snapshot(), b.open_snapshot());
        assert_ne!(a.open_snapshot(), c.open_snapshot());
    }

    #[test]
    fn draw_and_recycle_cycle_triggers_abort_on_third_repeat() {
        let mut state = EngineState::from_seed(99);
        // Drain stock (24 draws) + 1 recycle = 25 moves per full cycle back to start.
        // Initial state count is 1; after 1st full pass count is 2; after 2nd pass count is 3.
        let mut saw_cycle_abort = false;
        for _ in 0..50 {
            let mv = if state.public_observation().stock_count > 0 {
                Move::Draw
            } else {
                Move::Recycle
            };
            let outcome = state.apply_move(mv);
            assert!(outcome.is_ok());
            if matches!(outcome, Ok(o) if o.is_cycle_abort) {
                saw_cycle_abort = true;
                break;
            }
        }
        assert!(saw_cycle_abort);
        assert_eq!(state.verify_bijection(), Ok(()));
    }

    #[test]
    fn parse_move_accepts_all_canonical_forms() {
        assert_eq!(parse_move("DRAW"), Ok(Move::Draw));
        assert_eq!(parse_move("  recycle "), Ok(Move::Recycle));
        assert_eq!(parse_move("W->F"), Ok(Move::WasteToFoundation));
        assert_eq!(parse_move("W->T7"), Ok(Move::WasteToTableau { dst: 6 }));
        assert_eq!(
            parse_move("T1->F"),
            Ok(Move::TableauToFoundation { src: 0 })
        );
        assert_eq!(
            parse_move("T2:3->T5"),
            Ok(Move::TableauToTableau {
                src: 1,
                count: 3,
                dst: 4
            })
        );
        assert_eq!(
            parse_move("FS->T4"),
            Ok(Move::FoundationToTableau {
                suit: Suit::Spades,
                dst: 3
            })
        );
    }

    #[test]
    fn parse_move_rejects_malformed_inputs() {
        let invalid = [
            "", "T0->T1", "T8->F", "T2:0->T3", "T2->T2", "T2:2->F", "FX->T1",
        ];
        for raw in invalid {
            assert!(matches!(parse_move(raw), Err(BenchError::IllegalMove(_))));
        }
    }

    #[test]
    fn non_repeating_legal_moves_filters_two_stack_ping_pong() {
        let mut state = EngineState::from_seed(99);
        state.tableau[0].face_down.clear();
        state.tableau[0].face_up = vec![
            Card::new(Suit::Hearts, Rank::Three),
            Card::new(Suit::Spades, Rank::Two),
        ];
        state.tableau[1].face_down.clear();
        state.tableau[1].face_up = vec![Card::new(Suit::Diamonds, Rank::Three)];
        state.state_counts.clear();
        state.state_counts.insert(state.board_fingerprint(), 1);

        let forward = Move::TableauToTableau {
            src: 0,
            count: 1,
            dst: 1,
        };
        let reverse = Move::TableauToTableau {
            src: 1,
            count: 1,
            dst: 0,
        };
        assert!(state.apply_move(forward).is_ok());

        let all = state.legal_moves();
        assert!(all.contains(&reverse));

        let filtered = state.non_repeating_legal_moves();
        assert!(!filtered.contains(&reverse));
        assert!(filtered.contains(&Move::Draw));
    }

    #[test]
    fn non_repeating_legal_moves_suppresses_foundation_yoyo() {
        let mut state = EngineState::from_seed(99);
        state.foundations[Suit::Spades.foundation_index()] = vec![
            Card::new(Suit::Spades, Rank::Ace),
            Card::new(Suit::Spades, Rank::Two),
            Card::new(Suit::Spades, Rank::Three),
        ];
        state.tableau[0].face_down.clear();
        state.tableau[0].face_up = vec![Card::new(Suit::Hearts, Rank::Four)];
        state.state_counts.clear();
        state.state_counts.insert(state.board_fingerprint(), 1);

        let pull_down = Move::FoundationToTableau {
            suit: Suit::Spades,
            dst: 0,
        };
        assert!(state.legal_moves().contains(&pull_down));

        let filtered = state.non_repeating_legal_moves();
        assert!(!filtered.contains(&pull_down));
        assert!(filtered.contains(&Move::Draw));
    }

    #[test]
    fn non_repeating_legal_moves_suppresses_useless_partial_split() {
        let mut state = EngineState::from_seed(99);
        state.foundations[Suit::Clubs.foundation_index()] = vec![Card::new(Suit::Clubs, Rank::Ace)];
        state.tableau[4].face_down.clear();
        state.tableau[4].face_up = vec![
            Card::new(Suit::Clubs, Rank::Three),
            Card::new(Suit::Diamonds, Rank::Two),
        ];
        state.tableau[5].face_down.clear();
        state.tableau[5].face_up = vec![Card::new(Suit::Spades, Rank::Three)];
        state.state_counts.clear();
        state.state_counts.insert(state.board_fingerprint(), 1);

        let split = Move::TableauToTableau {
            src: 4,
            count: 1,
            dst: 5,
        };
        assert!(state.legal_moves().contains(&split));
        // 3C cannot go to Foundation yet (only AC is up), so splitting 2D off 3C onto 3S is suppressed.
        assert!(!state.non_repeating_legal_moves().contains(&split));

        // Once 2C reaches Foundation, 3C can go up, so splitting 2D off 3C is immediately allowed.
        state.foundations[Suit::Clubs.foundation_index()].push(Card::new(Suit::Clubs, Rank::Two));
        assert!(state.non_repeating_legal_moves().contains(&split));
    }

    #[test]
    fn stock_cycle_deadlock_detects_unplayable_draw_loop() {
        let mut state = EngineState::from_seed(99);
        for col in &mut state.tableau {
            col.face_down.clear();
            col.face_up = vec![Card::new(Suit::Clubs, Rank::Five)];
        }
        state.stock = vec![
            Card::new(Suit::Spades, Rank::Seven),
            Card::new(Suit::Clubs, Rank::Nine),
        ];
        state.waste = vec![Card::new(Suit::Hearts, Rank::Eight)];
        for pile in &mut state.foundations {
            pile.clear();
        }
        assert!(state.is_stock_cycle_deadlocked());

        // Burying a playable Ace in the stock breaks the deadlock.
        state.stock.insert(0, Card::new(Suit::Diamonds, Rank::Ace));
        assert!(!state.is_stock_cycle_deadlocked());
    }

    proptest! {
        #[test]
        fn bijection_and_move_roundtrip_hold_for_random_playouts(
            seed in any::<u64>(),
            choices in prop::collection::vec(any::<usize>(), 1..60),
        ) {
            let mut state = EngineState::from_seed(seed);
            for choice in choices {
                let legal = state.legal_moves();
                if legal.is_empty() {
                    break;
                }
                for mv in &legal {
                    let text = mv.to_string();
                    prop_assert_eq!(parse_move(&text), Ok(*mv));
                }
                let mv = legal[choice % legal.len()];
                let res = state.apply_move(mv);
                prop_assert!(res.is_ok());
                prop_assert_eq!(state.verify_bijection(), Ok(()));
            }
        }

        #[test]
        fn public_observation_is_invariant_under_hidden_card_permutation(
            seed in any::<u64>(),
            perm_seed in any::<u64>(),
        ) {
            let state = EngineState::from_seed(seed);
            let before = state.public_observation();

            // Gather all hidden cards (stock + all tableau face_down), permute them,
            // and place them back into the exact same hidden slots.
            let mut mutated = state.clone();
            let mut hidden: Vec<Card> = Vec::new();
            hidden.extend_from_slice(&mutated.stock);
            for col in &mutated.tableau {
                hidden.extend_from_slice(&col.face_down);
            }
            let mut rng = perm_seed;
            for i in (1..hidden.len()).rev() {
                let j = (splitmix64_next(&mut rng) % ((i + 1) as u64)) as usize;
                hidden.swap(i, j);
            }
            let mut idx = 0usize;
            for slot in &mut mutated.stock {
                *slot = hidden[idx];
                idx += 1;
            }
            for col in &mut mutated.tableau {
                for slot in &mut col.face_down {
                    *slot = hidden[idx];
                    idx += 1;
                }
            }

            prop_assert_eq!(mutated.verify_bijection(), Ok(()));
            prop_assert_eq!(mutated.public_observation(), before);
        }
    }
}
