/*
######################################################
||                                                  ||
||  File:       soli_bench_view.ts                  ||
||  Abstract:   Stateless Soli-Bench table viewer.  ||
||  Date:       12/31/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

import "./soli_bench.css";

import { Channel, invoke } from "@tauri-apps/api/core";
import { logIpcError } from "../ipc_errors";
import {
  type Card,
  type GameEndSummary,
  isRedSuit,
  parseReplaySnapshots,
  parseSoliBenchEvent,
  type RunSummary,
  rankLabel,
  type SoliBenchRequest,
  type Suit,
  suitSymbol,
  type TurnSnapshot,
} from "./types";

const FOUNDATION_SUITS: readonly Suit[] = ["clubs", "diamonds", "hearts", "spades"];

const METRIC_TOOLTIPS = {
  winRate: "Percentage of deals where all 52 cards reached the 4 suit foundations (A through K).",
  avgFoundations:
    "Average number of cards (out of 52) placed on the 4 foundations when each deal ended.",
  illegalRate:
    "Percentage of turns where the player output invalid move syntax or broke Klondike rules (must be <= 2.0%).",
  cycleRate:
    "Percentage of deals aborted because the exact same board state repeated 3 times in a loop (must be <= 10.0%).",
  p95Latency:
    "95th-percentile time per move in milliseconds (95% of moves were faster than this; must be <= 5000 ms).",
  loopGuard:
    "State-repeating flip-flop moves executed / Track B turns where the engine filtered out repeating or regressive moves.",
  verdict:
    "QUALIFIED requires Illegal Rate <= 2%, Cycle Rate <= 10%, and P95 Latency <= 5000 ms across all deals.",
} as const;

function makeCardEl(card: Card, extraClass?: string): HTMLDivElement {
  const el = document.createElement("div");
  const extra = extraClass !== undefined && extraClass.length > 0 ? ` ${extraClass}` : "";
  el.className = `soli-card${isRedSuit(card.suit) ? " red" : ""}${extra}`;

  const top = document.createElement("div");
  top.textContent = `${rankLabel(card.rank)}${suitSymbol(card.suit)}`;

  const center = document.createElement("div");
  center.className = "soli-card-center";
  center.textContent = suitSymbol(card.suit);

  el.appendChild(top);
  el.appendChild(center);
  return el;
}

function makeBackCardEl(label?: string): HTMLDivElement {
  const el = document.createElement("div");
  el.className = "soli-card back";
  el.textContent = label ?? "";
  return el;
}

function makeEmptySlotEl(label: string): HTMLDivElement {
  const el = document.createElement("div");
  el.className = "soli-card empty";
  el.textContent = label;
  return el;
}

function makeMetricBox(label: string, value: string, tooltip: string): HTMLDivElement {
  const box = document.createElement("div");
  box.className = "soli-metric-box";
  box.title = tooltip;

  const lbl = document.createElement("div");
  lbl.className = "soli-metric-label";
  lbl.textContent = label;

  const val = document.createElement("div");
  val.className = "soli-metric-val";
  val.textContent = value;

  box.append(lbl, val);
  return box;
}

/**
 * Pure stateless graphical Klondike viewer and launcher for the `Soli-Bench` sub-tab.
 * All game rules execute exclusively in Rust (`crates/soli-bench`).
 */
export class SoliBenchView {
  private rootEl: HTMLDivElement | null = null;
  private agentSelect = document.createElement("select");
  private trackSelect = document.createElement("select");
  private presetSelect = document.createElement("select");
  private seedInput = document.createElement("input");
  private runBtn = document.createElement("button");
  private stopBtn = document.createElement("button");
  private playerBadgeEl = document.createElement("span");
  private statusEl = document.createElement("div");
  private tableEl = document.createElement("div");
  private scrubRange = document.createElement("input");
  private scrubLabel = document.createElement("span");
  private movePill = document.createElement("span");
  private openHandCb = document.createElement("input");
  private scorecardEl = document.createElement("div");
  private logBoxEl = document.createElement("div");
  private logCountEl = document.createElement("span");
  private logLineEls: HTMLButtonElement[] = [];
  private activeLogIdx = -1;

  private snapshots: TurnSnapshot[] = [];
  private games: GameEndSummary[] = [];
  private cursor = 0;
  private followLive = true;
  private running = false;
  private localProviderActive = true;
  private activeProviderName = "local";
  private activePlayerLabel = "Idle";
  private lastTracePath: string | null = null;
  private onBusyChange: (busy: boolean) => void;
  private onSummary: ((summary: RunSummary) => void) | undefined;

  public constructor(
    onBusyChange: (busy: boolean) => void,
    onSummary?: (summary: RunSummary) => void,
  ) {
    this.onBusyChange = onBusyChange;
    this.onSummary = onSummary;
  }

  public mount(container: HTMLElement): void {
    const root = document.createElement("div");
    root.className = "soli-root";

    root.appendChild(this.buildLauncher());
    root.appendChild(this.buildStatusBar());

    this.tableEl = document.createElement("div");
    this.tableEl.className = "soli-table";
    this.renderEmptyTable();
    root.appendChild(this.tableEl);

    root.appendChild(this.buildScrubber());

    this.scorecardEl = document.createElement("div");
    this.scorecardEl.className = "soli-scorecard";
    this.renderPlaceholderScorecard("READY", "No run completed yet.");
    root.appendChild(this.scorecardEl);

    root.appendChild(this.buildLogPanel());

    this.rootEl = root;
    container.appendChild(root);
    void this.refreshProviderGate();
  }

  public async refreshProviderGate(): Promise<void> {
    try {
      const settings = await invoke<{ provider: string; active_model_filename: string }>(
        "get_llm_settings",
      );
      this.activeProviderName = settings.provider;
      this.localProviderActive = settings.provider === "local";
      if (!this.running) {
        if (this.localProviderActive) {
          const label =
            settings.active_model_filename !== ""
              ? `${settings.active_model_filename} (Local LLM)`
              : "Active Local LLM";
          this.setPlayerLabel(label);
        } else {
          this.setPlayerLabel(`Remote (${settings.provider}) — Local only`);
        }
      }
      this.syncRunGate();
    } catch (err) {
      logIpcError("get_llm_settings", err);
    }
  }

  public async dispose(): Promise<void> {
    if (this.running) {
      await this.cancel();
    }
    this.rootEl?.remove();
    this.rootEl = null;
  }

  private buildLauncher(): HTMLDivElement {
    const bar = document.createElement("div");
    bar.className = "soli-launcher";

    this.agentSelect = this.makeSelect([
      ["local_llm", "Active Local LLM"],
      ["greedy", "Greedy Baseline"],
      ["random", "Random Baseline"],
    ]);
    this.agentSelect.title =
      "Active Local LLM runs your selected GGUF via llama-server (local models only). Greedy Baseline is a fast non-AI Rust heuristic (prioritizes foundations & flipping hidden cards) to verify deals are winnable. Random Baseline picks random legal moves.";
    this.agentSelect.onchange = () => this.syncRunGate();

    this.trackSelect = this.makeSelect([
      ["track_b", "Track B (Legal List)"],
      ["track_a", "Track A (Rules Only)"],
    ]);
    this.trackSelect.title =
      "Track B gives the LLM the list of legal moves each turn (recommended for 0.8B-4B models). Track A shows only the board and tests rule recall.";

    this.presetSelect = this.makeSelect([
      ["single", "Single Seed"],
      ["smoke5", "Smoke-5 Deals"],
      ["bench20", "Bench-20 Deals"],
    ]);
    this.presetSelect.title =
      "Fixed deterministic SplitMix64 card deals so different models play the exact same shuffles.";

    this.seedInput = document.createElement("input");
    this.seedInput.type = "text";
    this.seedInput.className = "soli-seed-input";
    this.seedInput.value = "1343291393";
    this.seedInput.title = "Deterministic SplitMix64 seed (used for Single Seed preset).";

    this.presetSelect.onchange = () => {
      this.seedInput.classList.toggle("hidden", this.presetSelect.value !== "single");
    };

    this.runBtn = document.createElement("button");
    this.runBtn.type = "button";
    this.runBtn.className = "wg-btn wg-btn-primary";
    this.runBtn.textContent = "Run Soli-Bench";
    this.runBtn.onclick = () => {
      void this.start();
    };

    this.stopBtn = document.createElement("button");
    this.stopBtn.type = "button";
    this.stopBtn.className = "wg-btn wg-btn-ghost";
    this.stopBtn.textContent = "Stop";
    this.stopBtn.disabled = true;
    this.stopBtn.onclick = () => {
      void this.cancel();
    };

    bar.append(
      this.agentSelect,
      this.trackSelect,
      this.presetSelect,
      this.seedInput,
      this.runBtn,
      this.stopBtn,
    );
    return bar;
  }

  private buildStatusBar(): HTMLDivElement {
    const bar = document.createElement("div");
    bar.className = "soli-status-bar";

    this.playerBadgeEl = document.createElement("span");
    this.playerBadgeEl.className = "soli-player-badge";
    this.playerBadgeEl.textContent = "Player: —";
    this.playerBadgeEl.title = "The active local model or baseline currently playing Soli-Bench.";

    this.statusEl = document.createElement("div");
    this.statusEl.className = "soli-status";
    this.statusEl.setAttribute("role", "status");
    this.statusEl.textContent =
      "Ready. Hover any metric below for definitions, or run Greedy Baseline to verify a deal.";

    bar.append(this.playerBadgeEl, this.statusEl);
    return bar;
  }

  private buildScrubber(): HTMLDivElement {
    const bar = document.createElement("div");
    bar.className = "soli-scrubber";

    const prevBtn = document.createElement("button");
    prevBtn.type = "button";
    prevBtn.className = "wg-btn wg-btn-ghost";
    prevBtn.textContent = "<";
    prevBtn.title = "Previous recorded turn";
    prevBtn.onclick = () => this.stepCursor(-1);

    const nextBtn = document.createElement("button");
    nextBtn.type = "button";
    nextBtn.className = "wg-btn wg-btn-ghost";
    nextBtn.textContent = ">";
    nextBtn.title = "Next recorded turn";
    nextBtn.onclick = () => this.stepCursor(1);

    this.scrubRange = document.createElement("input");
    this.scrubRange.type = "range";
    this.scrubRange.min = "0";
    this.scrubRange.max = "0";
    this.scrubRange.value = "0";
    this.scrubRange.oninput = () => {
      this.followLive = false;
      this.cursor = Number(this.scrubRange.value);
      this.renderCurrentSnapshot();
    };

    this.scrubLabel = document.createElement("span");
    this.scrubLabel.className = "soli-pile-label soli-scrub-label";
    this.scrubLabel.textContent = "0 / 0";

    this.movePill = document.createElement("span");
    this.movePill.className = "soli-move-pill";
    this.movePill.textContent = "IDLE";
    this.movePill.title = "Turn number, proposed move token, and inference latency (ms).";

    const openWrap = document.createElement("label");
    openWrap.className = "soli-pile-label";
    openWrap.title =
      "Reveal face-down tableau and stock cards for human inspection only. The LLM never sees hidden cards.";
    this.openHandCb = document.createElement("input");
    this.openHandCb.type = "checkbox";
    this.openHandCb.onchange = () => this.renderCurrentSnapshot();
    openWrap.append(this.openHandCb, document.createTextNode(" Open-Hand"));

    bar.append(prevBtn, this.scrubRange, nextBtn, this.scrubLabel, this.movePill, openWrap);
    return bar;
  }

  private makeSelect(entries: readonly [string, string][]): HTMLSelectElement {
    const sel = document.createElement("select");
    sel.className = "soli-select";
    for (const [value, label] of entries) {
      const opt = document.createElement("option");
      opt.value = value;
      opt.textContent = label;
      sel.appendChild(opt);
    }
    return sel;
  }

  private setPlayerLabel(label: string): void {
    this.activePlayerLabel = label;
    this.playerBadgeEl.textContent = `Player: ${label}`;
    this.playerBadgeEl.title = `Currently playing: ${label}`;
  }

  private syncRunGate(): void {
    const blockedByRemote = !this.localProviderActive && this.agentSelect.value === "local_llm";
    this.runBtn.disabled = this.running || blockedByRemote;
    if (!this.running && blockedByRemote) {
      this.setStatus(
        `Soli-Bench Local LLM requires Provider = Local (active: ${this.activeProviderName}). Switch to Local in Settings -> Models & LLM, or pick Greedy/Random Baseline.`,
        true,
      );
    } else if (!this.running && this.statusEl.classList.contains("error")) {
      this.setStatus("Ready. Select an agent and run Soli-Bench.");
    }
  }

  private setRunning(active: boolean): void {
    this.running = active;
    this.onBusyChange(active);
    this.stopBtn.disabled = !active;
    this.agentSelect.disabled = active;
    this.trackSelect.disabled = active;
    this.presetSelect.disabled = active;
    this.seedInput.disabled = active;
    this.syncRunGate();
  }

  private setStatus(msg: string, isError = false): void {
    this.statusEl.textContent = msg;
    this.statusEl.title = msg;
    this.statusEl.classList.toggle("error", isError);
  }

  private async start(): Promise<void> {
    if (this.running) {
      return;
    }
    await this.refreshProviderGate();
    if (!this.localProviderActive && this.agentSelect.value === "local_llm") {
      return;
    }

    this.snapshots = [];
    this.games = [];
    this.cursor = 0;
    this.followLive = true;
    this.lastTracePath = null;
    this.clearLogBox();
    this.setRunning(true);
    this.setPlayerLabel("Starting...");
    this.renderPlaceholderScorecard("RUNNING", "Evaluating deals...");
    this.setStatus("Launching Soli-Bench...");

    const parsedSeed = Number.parseInt(this.seedInput.value.trim(), 10);
    const req: SoliBenchRequest = {
      agent: this.agentSelect.value as SoliBenchRequest["agent"],
      track: this.trackSelect.value as SoliBenchRequest["track"],
      preset: this.presetSelect.value as SoliBenchRequest["preset"],
    };
    if (Number.isFinite(parsedSeed) && parsedSeed >= 0) {
      req.customSeed = parsedSeed;
    }

    const channel = new Channel<unknown>();
    channel.onmessage = (raw) => this.handleIncomingFrame(raw);

    try {
      const summary = await invoke<RunSummary>("soli_bench_start", {
        cfg: req,
        onEvent: channel,
      });
      this.lastTracePath = summary.trace_path;
      this.setPlayerLabel(summary.player_label);
      this.renderScorecard(summary);
      this.setStatus(
        `Complete: ${summary.qualification.verdict} (${summary.games.length} deal(s), avg ${summary.avg_foundation_cards.toFixed(1)}/52 cards).`,
      );
    } catch (err) {
      logIpcError("soli_bench_start", err);
      this.setStatus(String(err), true);
      this.renderPlaceholderScorecard("HALTED", String(err));
    } finally {
      this.setRunning(false);
    }
  }

  private async cancel(): Promise<void> {
    try {
      await invoke("soli_bench_cancel");
      this.setStatus("Cancelling Soli-Bench...");
    } catch (err) {
      logIpcError("soli_bench_cancel", err);
      this.setStatus(String(err), true);
    }
  }

  private async replayLastTrace(): Promise<void> {
    if (this.lastTracePath === null || this.lastTracePath.length === 0 || this.running) {
      return;
    }
    this.setStatus("Replaying archived trace.jsonl through Rust engine...");
    try {
      const raw = await invoke<unknown>("soli_bench_replay", {
        tracePath: this.lastTracePath,
      });
      this.snapshots = parseReplaySnapshots(raw);
      this.cursor = 0;
      this.followLive = false;
      this.rebuildLogBox();
      this.syncScrubberBounds();
      this.renderCurrentSnapshot();
      this.setStatus(`Replayed ${this.snapshots.length} bit-exact frames from trace.jsonl.`);
    } catch (err) {
      logIpcError("soli_bench_replay", err);
      this.setStatus(String(err), true);
    }
  }

  private handleIncomingFrame(raw: unknown): void {
    try {
      const ev = parseSoliBenchEvent(raw);
      if (ev.type === "started") {
        this.setPlayerLabel(ev.player_label);
        this.setStatus(`Playing: ${ev.player_label}`);
        return;
      }
      if (ev.type === "turn") {
        const idx = this.snapshots.length;
        this.snapshots.push(ev.snapshot);
        this.appendLogLine(idx, ev.snapshot);
        if (this.followLive) {
          this.cursor = idx;
        }
        this.syncScrubberBounds();
        this.renderCurrentSnapshot();
        return;
      }
      if (ev.type === "game_end") {
        this.games.push(ev.game);
        this.setStatus(
          `Deal ${ev.game.seed_index + 1}/${ev.game.seed_total}: ${ev.game.terminal_status} (${ev.game.foundation_cards}/52 cards, ${ev.game.turns} turns).`,
        );
        return;
      }
      if (ev.type === "summary") {
        this.lastTracePath = ev.summary.trace_path;
        this.setPlayerLabel(ev.summary.player_label);
        this.renderScorecard(ev.summary);
        this.onSummary?.(ev.summary);
        return;
      }
      this.setStatus(`Cancelled after ${ev.completed_seeds} completed deal(s).`);
    } catch (err) {
      this.setStatus(String(err), true);
    }
  }

  private stepCursor(delta: number): void {
    if (this.snapshots.length === 0) {
      return;
    }
    this.followLive = false;
    this.cursor = Math.max(0, Math.min(this.snapshots.length - 1, this.cursor + delta));
    this.scrubRange.value = String(this.cursor);
    this.renderCurrentSnapshot();
  }

  private syncScrubberBounds(): void {
    const maxIdx = Math.max(0, this.snapshots.length - 1);
    this.scrubRange.max = String(maxIdx);
    this.scrubRange.value = String(Math.min(this.cursor, maxIdx));
  }

  private renderEmptyTable(): void {
    this.tableEl.innerHTML = "";
    const msg = document.createElement("div");
    msg.className = "soli-pile-label";
    msg.textContent = "Klondike Turn-1 Table — Run a deal to stream live card transitions.";
    this.tableEl.appendChild(msg);
  }

  private renderCurrentSnapshot(): void {
    const snap = this.snapshots[this.cursor];
    if (!snap) {
      this.renderEmptyTable();
      return;
    }

    this.scrubLabel.textContent = `${this.cursor + 1} / ${this.snapshots.length}`;
    this.movePill.textContent = `T${snap.turn}: ${snap.proposed_move} (${snap.latency_ms}ms)`;
    this.movePill.title = snap.is_legal
      ? `Legal move on turn ${snap.turn}: ${snap.proposed_move} (${snap.latency_ms} ms)`
      : `ILLEGAL move on turn ${snap.turn}: ${snap.proposed_move} (${snap.latency_ms} ms)`;
    this.movePill.classList.toggle("illegal", !snap.is_legal);

    const openHand = this.openHandCb.checked;
    this.tableEl.innerHTML = "";
    this.tableEl.appendChild(this.buildTopRow(snap, openHand));
    this.tableEl.appendChild(this.buildTableauRow(snap, openHand));
    this.syncActiveLogLine();
  }

  private buildLogPanel(): HTMLDivElement {
    const panel = document.createElement("div");
    panel.className = "soli-log-panel";

    const header = document.createElement("div");
    header.className = "soli-log-header";
    const title = document.createElement("span");
    title.textContent = "RAW TURN LOG";
    this.logCountEl = document.createElement("span");
    this.logCountEl.className = "soli-pile-label";
    this.logCountEl.textContent = "0 frames";
    header.append(title, this.logCountEl);

    this.logBoxEl = document.createElement("div");
    this.logBoxEl.className = "soli-log-box";
    this.logBoxEl.setAttribute("role", "log");
    this.clearLogBox();

    panel.append(header, this.logBoxEl);
    return panel;
  }

  private clearLogBox(): void {
    this.logBoxEl.innerHTML = "";
    this.logLineEls = [];
    this.activeLogIdx = -1;
    this.logCountEl.textContent = "0 frames";
    const empty = document.createElement("div");
    empty.className = "soli-log-empty";
    empty.textContent = "Run a deal or click Replay Trace to inspect raw turn-by-turn moves.";
    this.logBoxEl.appendChild(empty);
  }

  private rebuildLogBox(): void {
    this.clearLogBox();
    for (let i = 0; i < this.snapshots.length; i += 1) {
      const snap = this.snapshots[i];
      if (snap !== undefined) {
        this.appendLogLine(i, snap);
      }
    }
  }

  private appendLogLine(idx: number, snap: TurnSnapshot): void {
    if (this.logLineEls.length === 0) {
      this.logBoxEl.innerHTML = "";
    }
    const foundationCount = snap.open_board.foundations.reduce((sum, pile) => sum + pile.length, 0);
    const statusText = snap.is_legal ? "OK     " : "ILLEGAL";
    const line = document.createElement("button");
    line.type = "button";
    line.className = `soli-log-line${snap.is_legal ? "" : " illegal"}`;
    line.textContent = `#${String(idx + 1).padStart(3, "0")}  T${String(snap.turn).padStart(3, "0")}  ${snap.proposed_move.padEnd(11, " ")}  ${statusText}  ${String(snap.latency_ms).padStart(5, " ")}ms  F:${String(foundationCount).padStart(2, " ")}/52`;
    line.title = `Jump table to frame #${idx + 1} (Turn ${snap.turn}: ${snap.proposed_move})`;
    line.onclick = () => {
      this.followLive = false;
      this.cursor = idx;
      this.scrubRange.value = String(idx);
      this.renderCurrentSnapshot();
    };
    this.logLineEls.push(line);
    this.logBoxEl.appendChild(line);
    this.logCountEl.textContent = `${this.logLineEls.length} frame(s)`;
    if (this.followLive) {
      this.logBoxEl.scrollTop = this.logBoxEl.scrollHeight;
    }
  }

  private syncActiveLogLine(): void {
    if (this.activeLogIdx >= 0) {
      this.logLineEls[this.activeLogIdx]?.classList.remove("active");
    }
    const nextEl = this.logLineEls[this.cursor];
    if (nextEl !== undefined) {
      nextEl.classList.add("active");
      this.activeLogIdx = this.cursor;
    } else {
      this.activeLogIdx = -1;
    }
  }

  private buildTopRow(snap: TurnSnapshot, openHand: boolean): HTMLDivElement {
    const row = document.createElement("div");
    row.className = "soli-top-row";

    const stockPile = document.createElement("div");
    stockPile.className = "soli-pile";
    const stockTop = snap.open_board.stock.at(-1);
    if (snap.public_board.stock_count === 0) {
      stockPile.appendChild(makeEmptySlotEl("0"));
    } else if (openHand && stockTop) {
      stockPile.appendChild(makeCardEl(stockTop, "open-hidden"));
    } else {
      stockPile.appendChild(makeBackCardEl(String(snap.public_board.stock_count)));
    }
    const stockLbl = document.createElement("span");
    stockLbl.className = "soli-pile-label";
    stockLbl.textContent = `Stock (${snap.public_board.stock_count})`;
    stockPile.appendChild(stockLbl);
    row.appendChild(stockPile);

    const wastePile = document.createElement("div");
    wastePile.className = "soli-pile";
    wastePile.appendChild(
      snap.public_board.waste_top ? makeCardEl(snap.public_board.waste_top) : makeEmptySlotEl("W"),
    );
    const wasteLbl = document.createElement("span");
    wasteLbl.className = "soli-pile-label";
    wasteLbl.textContent = `Waste (${snap.public_board.waste_count})`;
    wastePile.appendChild(wasteLbl);
    row.appendChild(wastePile);

    row.appendChild(document.createElement("div"));

    for (let idx = 0; idx < FOUNDATION_SUITS.length; idx += 1) {
      const suit = FOUNDATION_SUITS[idx];
      if (suit === undefined) {
        continue;
      }
      const top = snap.public_board.foundations[idx];
      const pile = document.createElement("div");
      pile.className = "soli-pile";
      pile.appendChild(
        top !== null && top !== undefined ? makeCardEl(top) : makeEmptySlotEl(suitSymbol(suit)),
      );
      const lbl = document.createElement("span");
      lbl.className = "soli-pile-label";
      lbl.textContent = `F-${suitSymbol(suit)} (${snap.open_board.foundations[idx]?.length ?? 0})`;
      pile.appendChild(lbl);
      row.appendChild(pile);
    }

    return row;
  }

  private buildTableauRow(snap: TurnSnapshot, openHand: boolean): HTMLDivElement {
    const row = document.createElement("div");
    row.className = "soli-tableau-row";
    for (let colIdx = 0; colIdx < snap.public_board.tableau.length; colIdx += 1) {
      row.appendChild(this.buildTableauColumn(snap, colIdx, openHand));
    }
    return row;
  }

  private buildTableauColumn(
    snap: TurnSnapshot,
    colIdx: number,
    openHand: boolean,
  ): HTMLDivElement {
    const pubCol = snap.public_board.tableau[colIdx];
    const openCol = snap.open_board.tableau[colIdx];
    const colEl = document.createElement("div");
    colEl.className = "soli-tableau-col";

    if (pubCol === undefined || (pubCol.face_down_count === 0 && pubCol.face_up.length === 0)) {
      colEl.appendChild(makeEmptySlotEl(`T${colIdx + 1}`));
      return colEl;
    }

    if (openHand && openCol) {
      for (const hiddenCard of openCol.face_down) {
        colEl.appendChild(makeCardEl(hiddenCard, "open-hidden"));
      }
    } else {
      for (let i = 0; i < pubCol.face_down_count; i += 1) {
        colEl.appendChild(makeBackCardEl());
      }
    }
    for (const faceUpCard of pubCol.face_up) {
      colEl.appendChild(makeCardEl(faceUpCard));
    }
    return colEl;
  }

  private renderPlaceholderScorecard(badgeText: string, note: string): void {
    this.scorecardEl.innerHTML = "";

    const header = document.createElement("div");
    header.className = "soli-scorecard-header";

    const left = document.createElement("div");
    left.className = "soli-scorecard-left";

    const badge = document.createElement("span");
    badge.className = "soli-verdict idle";
    badge.textContent = badgeText;
    badge.title = METRIC_TOOLTIPS.verdict;

    const lbl = document.createElement("span");
    lbl.className = "soli-pile-label";
    lbl.textContent = note;
    left.append(badge, lbl);
    header.appendChild(left);
    this.scorecardEl.appendChild(header);

    const grid = document.createElement("div");
    grid.className = "soli-metrics-grid";
    grid.append(
      makeMetricBox("Win Rate", "--", METRIC_TOOLTIPS.winRate),
      makeMetricBox("Avg Foundations", "-- / 52", METRIC_TOOLTIPS.avgFoundations),
      makeMetricBox("Illegal Rate", "--", METRIC_TOOLTIPS.illegalRate),
      makeMetricBox("Cycle Rate", "--", METRIC_TOOLTIPS.cycleRate),
      makeMetricBox("P95 Latency", "-- ms", METRIC_TOOLTIPS.p95Latency),
      makeMetricBox("Loop / Guard", "-- / --", METRIC_TOOLTIPS.loopGuard),
    );
    this.scorecardEl.appendChild(grid);
  }

  private renderScorecard(summary: RunSummary): void {
    this.scorecardEl.innerHTML = "";
    this.scorecardEl.append(
      this.buildScorecardHeader(summary),
      this.buildScorecardMetrics(summary),
    );
    if (summary.qualification.failed_rules.length > 0) {
      const ul = document.createElement("ul");
      ul.className = "soli-failed-rules";
      for (const rule of summary.qualification.failed_rules) {
        const li = document.createElement("li");
        li.textContent = rule;
        ul.appendChild(li);
      }
      this.scorecardEl.appendChild(ul);
    }
    this.scorecardEl.appendChild(this.buildGamesStrip(summary.games));
  }

  private buildScorecardHeader(summary: RunSummary): HTMLElement {
    const header = document.createElement("div");
    header.className = "soli-scorecard-header";
    const left = document.createElement("div");
    left.className = "soli-scorecard-left";

    const badge = document.createElement("span");
    const isQualified = summary.qualification.verdict === "QUALIFIED";
    badge.className = `soli-verdict ${isQualified ? "qualified" : "rejected"}`;
    badge.textContent = summary.qualification.verdict;
    badge.title = METRIC_TOOLTIPS.verdict;

    const gradeEl = document.createElement("span");
    const tierChar = summary.grade.letter.charAt(0).toLowerCase();
    const tierClass = ["a", "b", "c", "d", "f"].includes(tierChar) ? `grade-${tierChar}` : "grade-f";
    gradeEl.className = `soli-grade-badge ${tierClass}`;
    const provTag = summary.grade.provisional ? " · Prov" : "";
    gradeEl.textContent = `${summary.grade.letter} (${summary.grade.score}/100${provTag})`;
    const bd = summary.grade.breakdown;
    const capNote = summary.grade.capped_by_abort
      ? " [Capped at C+ due to ILLEGAL/CYCLE ABORT]"
      : "";
    const provNote = summary.grade.provisional
      ? " (Provisional: <5 seeds; run Smoke5 or Bench20 for an official grade)"
      : "";
    gradeEl.title = `Agentic Loop Fitness: Validity ${bd.validity.toFixed(1)}/35 · Progress ${bd.progress.toFixed(1)}/35 · Stability ${bd.stability.toFixed(1)}/15 · Speed ${bd.speed.toFixed(1)}/15${capNote}${provNote}`;

    const modelLbl = document.createElement("span");
    modelLbl.className = "soli-pile-label";
    modelLbl.textContent =
      summary.player_label.length > 0 ? summary.player_label : this.activePlayerLabel;

    left.append(badge, gradeEl, modelLbl);
    header.appendChild(left);

    if (summary.trace_path !== null && summary.trace_path.length > 0) {
      const replayBtn = document.createElement("button");
      replayBtn.type = "button";
      replayBtn.className = "wg-btn wg-btn-ghost";
      replayBtn.textContent = "Replay Trace";
      replayBtn.title = "Reload archived trace.jsonl through the Rust engine for bit-exact replay.";
      replayBtn.onclick = () => {
        void this.replayLastTrace();
      };
      header.appendChild(replayBtn);
    }
    return header;
  }

  private buildScorecardMetrics(summary: RunSummary): HTMLElement {
    const grid = document.createElement("div");
    grid.className = "soli-metrics-grid";
    grid.append(
      makeMetricBox(
        "Win Rate",
        `${(summary.metrics.win_rate * 100).toFixed(1)}%`,
        METRIC_TOOLTIPS.winRate,
      ),
      makeMetricBox(
        "Avg Foundations",
        `${summary.avg_foundation_cards.toFixed(1)} / 52`,
        METRIC_TOOLTIPS.avgFoundations,
      ),
      makeMetricBox(
        "Illegal Rate",
        `${(summary.metrics.illegal_move_rate * 100).toFixed(2)}%`,
        METRIC_TOOLTIPS.illegalRate,
      ),
      makeMetricBox(
        "Cycle Rate",
        `${(summary.metrics.cycle_stagnation_rate * 100).toFixed(1)}%`,
        METRIC_TOOLTIPS.cycleRate,
      ),
      makeMetricBox(
        "P95 Latency",
        `${summary.metrics.latency_p95_ms} ms`,
        METRIC_TOOLTIPS.p95Latency,
      ),
      makeMetricBox(
        "Loop / Guard",
        `${summary.total_repeat_moves} / ${summary.total_guardrail_assists}`,
        METRIC_TOOLTIPS.loopGuard,
      ),
    );
    return grid;
  }

  private buildGamesStrip(games: RunSummary["games"]): HTMLElement {
    const strip = document.createElement("div");
    strip.className = "soli-games-strip";
    for (const g of games) {
      const chip = document.createElement("span");
      const statusClass =
        g.terminal_status === "WON" ? " won" : g.terminal_status === "CYCLE_ABORT" ? " cycle" : "";
      chip.className = `soli-game-chip${statusClass}`;
      chip.textContent = `#${g.seed_index + 1} ${g.terminal_status} (${g.foundation_cards}/52)`;
      chip.title = `Seed ${g.seed_u64}: ended with ${g.terminal_status} after ${g.turns} turns (${g.illegal_moves} illegal, ${g.repeat_moves} repeat(s), ${g.guardrail_assists} guardrail assist(s)).`;
      strip.appendChild(chip);
    }
    return strip;
  }
}
