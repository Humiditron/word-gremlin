/*
######################################################
||                                                  ||
||  File:       types.ts                            ||
||  Abstract:   Soli-Bench IPC schema & parser.     ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

/** Playing card suit matching Rust `soli_bench::engine::Suit`. */
export type Suit = "clubs" | "diamonds" | "hearts" | "spades";

/** Playing card rank matching Rust `soli_bench::engine::Rank`. */
export type Rank =
  | "Ace"
  | "Two"
  | "Three"
  | "Four"
  | "Five"
  | "Six"
  | "Seven"
  | "Eight"
  | "Nine"
  | "Ten"
  | "Jack"
  | "Queen"
  | "King";

export interface Card {
  suit: Suit;
  rank: Rank;
}

export interface PublicTableauColumn {
  face_down_count: number;
  face_up: Card[];
}

export interface PublicObservation {
  stock_count: number;
  waste_top: Card | null;
  waste_count: number;
  foundations: [Card | null, Card | null, Card | null, Card | null];
  tableau: PublicTableauColumn[];
  turn: number;
}

export interface OpenTableauColumn {
  face_down: Card[];
  face_up: Card[];
}

export interface OpenBoardSnapshot {
  stock: Card[];
  waste: Card[];
  foundations: Card[][];
  tableau: OpenTableauColumn[];
  turn: number;
}

export interface TurnSnapshot {
  seed_u64: number;
  turn: number;
  proposed_move: string;
  is_legal: boolean;
  latency_ms: number;
  public_board: PublicObservation;
  open_board: OpenBoardSnapshot;
}

export type TerminalStatus =
  "WON" | "STUCK" | "CYCLE_ABORT" | "TURN_LIMIT" | "ILLEGAL_ABORT" | "TIMEOUT";

export interface GameEndSummary {
  seed_u64: number;
  seed_index: number;
  seed_total: number;
  terminal_status: TerminalStatus;
  turns: number;
  foundation_cards: number;
  illegal_moves: number;
  repeat_moves: number;
  guardrail_assists: number;
}

export interface AggregateMetrics {
  win_rate: number;
  illegal_move_rate: number;
  cycle_stagnation_rate: number;
  latency_p95_ms: number;
}

export interface QualificationReport {
  verdict: "QUALIFIED" | "REJECTED";
  failed_rules: string[];
}

export interface FitnessBreakdown {
  validity: number;
  progress: number;
  stability: number;
  speed: number;
}

export interface FitnessGrade {
  letter: string;
  score: number;
  provisional: boolean;
  capped_by_abort: boolean;
  breakdown: FitnessBreakdown;
}

export interface RunSummary {
  player_label: string;
  games: GameEndSummary[];
  metrics: AggregateMetrics;
  avg_foundation_cards: number;
  total_repeat_moves: number;
  total_guardrail_assists: number;
  qualification: QualificationReport;
  grade: FitnessGrade;
  trace_path: string | null;
}

export type SoliBenchEvent =
  | { type: "started"; player_label: string }
  | { type: "turn"; snapshot: TurnSnapshot }
  | { type: "game_end"; game: GameEndSummary }
  | { type: "summary"; summary: RunSummary }
  | { type: "cancelled"; completed_seeds: number };

export interface SoliBenchRequest {
  agent: "local_llm" | "greedy" | "random";
  track: "track_a" | "track_b";
  preset: "single" | "smoke5" | "bench20";
  customSeed?: number;
  turnCap?: number;
}

const VALID_SUITS = new Set<string>(["clubs", "diamonds", "hearts", "spades"]);
const VALID_RANKS = new Set<string>([
  "Ace",
  "Two",
  "Three",
  "Four",
  "Five",
  "Six",
  "Seven",
  "Eight",
  "Nine",
  "Ten",
  "Jack",
  "Queen",
  "King",
]);

function isRecord(val: unknown): val is Record<string, unknown> {
  return typeof val === "object" && val !== null && !Array.isArray(val);
}

function isCard(val: unknown): val is Card {
  return (
    isRecord(val) &&
    typeof val.suit === "string" &&
    VALID_SUITS.has(val.suit) &&
    typeof val.rank === "string" &&
    VALID_RANKS.has(val.rank)
  );
}

function isTurnSnapshot(val: unknown): val is TurnSnapshot {
  if (!isRecord(val)) {
    return false;
  }
  return (
    typeof val.seed_u64 === "number" &&
    typeof val.turn === "number" &&
    typeof val.proposed_move === "string" &&
    typeof val.is_legal === "boolean" &&
    typeof val.latency_ms === "number" &&
    isRecord(val.public_board) &&
    isRecord(val.open_board)
  );
}

function isGameEndSummary(val: unknown): val is GameEndSummary {
  if (!isRecord(val)) {
    return false;
  }
  return (
    typeof val.seed_u64 === "number" &&
    typeof val.seed_index === "number" &&
    typeof val.seed_total === "number" &&
    typeof val.terminal_status === "string" &&
    typeof val.turns === "number" &&
    typeof val.foundation_cards === "number" &&
    typeof val.illegal_moves === "number" &&
    typeof val.repeat_moves === "number" &&
    typeof val.guardrail_assists === "number"
  );
}

function isFitnessGrade(val: unknown): val is FitnessGrade {
  return (
    isRecord(val) &&
    typeof val.letter === "string" &&
    typeof val.score === "number" &&
    typeof val.provisional === "boolean" &&
    typeof val.capped_by_abort === "boolean" &&
    isRecord(val.breakdown)
  );
}

function isRunSummary(val: unknown): val is RunSummary {
  if (!isRecord(val)) {
    return false;
  }
  return (
    typeof val.player_label === "string" &&
    Array.isArray(val.games) &&
    isRecord(val.metrics) &&
    typeof val.avg_foundation_cards === "number" &&
    typeof val.total_repeat_moves === "number" &&
    typeof val.total_guardrail_assists === "number" &&
    isRecord(val.qualification) &&
    isFitnessGrade(val.grade)
  );
}

/**
 * Strictly parses an incoming Tauri `Channel` payload at the TypeScript boundary.
 * Throws `ERR_BOUNDARY_PARSE` on any unknown or malformed event frame.
 */
export function parseSoliBenchEvent(raw: unknown): SoliBenchEvent {
  if (!isRecord(raw) || typeof raw.type !== "string") {
    throw new Error(`ERR_BOUNDARY_PARSE: missing event type in ${JSON.stringify(raw)}`);
  }

  switch (raw.type) {
    case "started": {
      if (typeof raw.player_label !== "string") {
        throw new Error("ERR_BOUNDARY_PARSE: malformed started payload");
      }
      return { type: "started", player_label: raw.player_label };
    }
    case "turn": {
      if (!isTurnSnapshot(raw)) {
        throw new Error("ERR_BOUNDARY_PARSE: malformed turn snapshot payload");
      }
      return { type: "turn", snapshot: raw };
    }
    case "game_end": {
      if (!isGameEndSummary(raw)) {
        throw new Error("ERR_BOUNDARY_PARSE: malformed game_end payload");
      }
      return { type: "game_end", game: raw };
    }
    case "summary": {
      if (!isRunSummary(raw)) {
        throw new Error("ERR_BOUNDARY_PARSE: malformed summary payload");
      }
      return { type: "summary", summary: raw };
    }
    case "cancelled": {
      if (typeof raw.completed_seeds !== "number") {
        throw new Error("ERR_BOUNDARY_PARSE: malformed cancelled payload");
      }
      return { type: "cancelled", completed_seeds: raw.completed_seeds };
    }
    default:
      throw new Error(`ERR_BOUNDARY_PARSE: unrecognized event type '${raw.type}'`);
  }
}

/**
 * Validates an array of replayed `TurnSnapshot`s returned by `soli_bench_replay`.
 */
export function parseReplaySnapshots(raw: unknown): TurnSnapshot[] {
  if (!Array.isArray(raw)) {
    throw new Error("ERR_BOUNDARY_PARSE: replay payload is not an array");
  }
  const out: TurnSnapshot[] = [];
  for (const item of raw) {
    if (!isTurnSnapshot(item)) {
      throw new Error("ERR_BOUNDARY_PARSE: malformed snapshot in replay trace");
    }
    out.push(item);
  }
  return out;
}

/** Short rank label for card rendering. */
export function rankLabel(rank: Rank): string {
  switch (rank) {
    case "Ace":
      return "A";
    case "Two":
      return "2";
    case "Three":
      return "3";
    case "Four":
      return "4";
    case "Five":
      return "5";
    case "Six":
      return "6";
    case "Seven":
      return "7";
    case "Eight":
      return "8";
    case "Nine":
      return "9";
    case "Ten":
      return "10";
    case "Jack":
      return "J";
    case "Queen":
      return "Q";
    case "King":
      return "K";
  }
}

/** Unicode suit symbol for card rendering. */
export function suitSymbol(suit: Suit): string {
  const map: Record<Suit, string> = {
    clubs: "\u2663",
    diamonds: "\u2666",
    hearts: "\u2665",
    spades: "\u2660",
  };
  return map[suit];
}

/** Returns true for red suits (`diamonds`, `hearts`). */
export function isRedSuit(suit: Suit): boolean {
  return suit === "diamonds" || suit === "hearts";
}

export { isCard };
