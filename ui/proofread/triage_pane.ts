/*
######################################################
||                                                  ||
||  File:       triage_pane.ts                      ||
||  Abstract:   Proofread issue triage deck.        ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Right-pane Triage Deck for reviewing, ranking, and accepting proofreading issues. */

import { Icons } from "../icons";
import type { IssueDecision, ProofreadIssue } from "./types";

export type CategoryFilter = "all" | "spelling" | "grammar" | "style" | "punctuation";

export interface TriagePaneHandlers {
  onSelectIssue: (issueId: number) => void;
  onAcceptIssue: (issueId: number, replacement?: string) => void;
  onDismissIssue: (issueId: number) => void;
  onRevertIssue: (issueId: number) => void;
  onSelectReplacement: (issueId: number, replacement: string) => void;
  onAddWord: (word: string, issueId: number) => Promise<void>;
  onSmartFixIssue: (issue: ProofreadIssue) => Promise<void>;
  onAcceptAll: () => void;
  onResetAll: () => void;
  onUndo: () => void;
  onFilterChange: (category: CategoryFilter, query: string) => void;
}

export interface TriagePaneRenderState {
  issues: readonly ProofreadIssue[];
  decisions: ReadonlyMap<number, IssueDecision>;
  activeIssueId: number | null;
  category: CategoryFilter;
  searchQuery: string;
  canUndo: boolean;
  smartFixingIssueId: number | null;
}

const CATEGORIES: ReadonlyArray<{ id: CategoryFilter; label: string }> = [
  { id: "all", label: "All" },
  { id: "spelling", label: "Spelling" },
  { id: "grammar", label: "Grammar" },
  { id: "style", label: "Style" },
  { id: "punctuation", label: "Punctuation" },
];

function matchesCategory(issueCategory: string, filter: CategoryFilter): boolean {
  if (filter === "all") {
    return true;
  }
  const norm = issueCategory.toLowerCase();
  if (filter === "spelling") {
    return norm.includes("spell") || norm.includes("typo");
  }
  if (filter === "grammar") {
    return norm.includes("grammar") || norm.includes("cap");
  }
  if (filter === "punctuation") {
    return norm.includes("punct");
  }
  return norm.includes("style") || norm.includes("word") || norm.includes("smart");
}

function originLabel(origin: ProofreadIssue["origin"]): string {
  if (origin === "smart_ranked") {
    return "Smart Ranked";
  }
  if (origin === "pass2_llm") {
    return "LLM";
  }
  return "Tier 1";
}

export class TriagePane {
  public readonly el: HTMLDivElement;
  private filterBtns = new Map<CategoryFilter, HTMLButtonElement>();
  private searchInput: HTMLInputElement;
  private undoBtn: HTMLButtonElement;
  private listEl: HTMLDivElement;
  private activeCustomInput: HTMLInputElement | null = null;
  private handlers: TriagePaneHandlers;
  private currentCategory: CategoryFilter = "all";

  constructor(handlers: TriagePaneHandlers) {
    this.handlers = handlers;
    this.el = document.createElement("div");
    this.el.className = "wg-pr-triage-pane";

    const filterRow = document.createElement("div");
    filterRow.className = "wg-pr-filter-row";
    for (const cat of CATEGORIES) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "wg-btn wg-btn-chip";
      btn.textContent = cat.label;
      btn.onclick = () => {
        this.currentCategory = cat.id;
        this.handlers.onFilterChange(cat.id, this.searchInput.value);
      };
      this.filterBtns.set(cat.id, btn);
      filterRow.appendChild(btn);
    }
    this.el.appendChild(filterRow);

    const toolRow = document.createElement("div");
    toolRow.className = "wg-pr-triage-tools";

    this.searchInput = document.createElement("input");
    this.searchInput.type = "search";
    this.searchInput.className = "diff-custom-input";
    this.searchInput.placeholder = "Filter issues...";
    this.searchInput.setAttribute("aria-label", "Filter issues");
    this.searchInput.addEventListener("input", () => {
      this.handlers.onFilterChange(this.currentCategory, this.searchInput.value);
    });

    const resetBtn = document.createElement("button");
    resetBtn.type = "button";
    resetBtn.className = "wg-btn wg-btn-ghost";
    resetBtn.textContent = "Reset";
    resetBtn.title = "Reset all decisions to pending";
    resetBtn.onclick = () => this.handlers.onResetAll();

    this.undoBtn = document.createElement("button");
    this.undoBtn.type = "button";
    this.undoBtn.className = "wg-btn wg-btn-ghost";
    this.undoBtn.title = "Undo last decision (Ctrl+Z)";
    this.undoBtn.appendChild(Icons.undo(11));
    this.undoBtn.appendChild(document.createTextNode("Undo"));
    this.undoBtn.onclick = () => this.handlers.onUndo();

    toolRow.appendChild(this.searchInput);
    toolRow.appendChild(resetBtn);
    toolRow.appendChild(this.undoBtn);
    this.el.appendChild(toolRow);

    this.listEl = document.createElement("div");
    this.listEl.className = "wg-pr-issue-list";
    this.el.appendChild(this.listEl);
  }

  public focusCustomWriteIn(): void {
    this.activeCustomInput?.focus();
    this.activeCustomInput?.select();
  }

  public getFilteredIssues(
    issues: readonly ProofreadIssue[],
    category: CategoryFilter,
    query: string,
  ): ProofreadIssue[] {
    const q = query.trim().toLowerCase();
    return issues.filter((issue) => {
      if (!matchesCategory(issue.category, category)) {
        return false;
      }
      if (q === "") {
        return true;
      }
      return (
        issue.original.toLowerCase().includes(q) ||
        issue.suggestion.toLowerCase().includes(q) ||
        issue.message.toLowerCase().includes(q)
      );
    });
  }

  public render(state: TriagePaneRenderState): void {
    this.currentCategory = state.category;
    for (const [id, btn] of this.filterBtns.entries()) {
      const isActive = id === state.category;
      btn.classList.toggle("active", isActive);
      btn.setAttribute("aria-pressed", String(isActive));
    }
    this.undoBtn.disabled = !state.canUndo;
    this.activeCustomInput = null;
    this.listEl.innerHTML = "";

    const filtered = this.getFilteredIssues(state.issues, state.category, state.searchQuery);
    if (filtered.length === 0) {
      const empty = document.createElement("div");
      empty.className = "wg-pr-empty";
      if (state.issues.length === 0) {
        empty.textContent = "No issues detected. Paste or open a file to proofread.";
      } else {
        const msg = document.createElement("div");
        const activeFilter = state.searchQuery !== "" ? state.searchQuery : state.category;
        msg.textContent = `No issues match "${activeFilter}".`;
        const clearBtn = document.createElement("button");
        clearBtn.type = "button";
        clearBtn.className = "wg-btn wg-btn-ghost";
        clearBtn.textContent = "Clear filters";
        clearBtn.style.marginTop = "6px";
        clearBtn.onclick = () => {
          this.currentCategory = "all";
          this.searchInput.value = "";
          this.handlers.onFilterChange("all", "");
        };
        empty.append(msg, clearBtn);
      }
      this.listEl.appendChild(empty);
      return;
    }

    for (const issue of filtered) {
      const decision = state.decisions.get(issue.id);
      const isActive = state.activeIssueId === issue.id;
      const card = this.renderCard(
        issue,
        decision,
        isActive,
        state.smartFixingIssueId === issue.id,
      );
      this.listEl.appendChild(card);
    }

    const activeCard = this.listEl.querySelector(".wg-pr-card.active");
    if (activeCard instanceof HTMLElement) {
      activeCard.scrollIntoView({ block: "nearest" });
    }
  }

  private buildCardHeader(opts: {
    issue: ProofreadIssue;
    decision: IssueDecision | undefined;
    isActive: boolean;
    rankNote: string | null;
  }): HTMLButtonElement {
    const { issue, decision, isActive, rankNote } = opts;
    const header = document.createElement("button");
    header.type = "button";
    header.className = "wg-pr-card-head";
    header.setAttribute("aria-expanded", String(isActive));
    header.onclick = () => this.handlers.onSelectIssue(issue.id);

    const diffText = document.createElement("span");
    diffText.className = "wg-pr-card-diff";
    const oldEl = document.createElement("span");
    oldEl.className = "diff-old";
    oldEl.textContent = issue.original;
    const newEl = document.createElement("span");
    newEl.className = "diff-new";
    newEl.textContent = decision?.replacement ?? issue.suggestion;
    diffText.appendChild(oldEl);
    diffText.appendChild(newEl);

    const badges = document.createElement("span");
    badges.className = "wg-pr-card-badges";
    const originBadge = document.createElement("span");
    originBadge.className = `wg-pr-badge wg-pr-badge-${issue.origin}`;
    originBadge.textContent = originLabel(issue.origin);
    if (rankNote !== null) {
      originBadge.title = rankNote;
    }
    const catBadge = document.createElement("span");
    catBadge.className = "wg-pr-badge";
    catBadge.textContent = issue.category;
    badges.appendChild(originBadge);
    badges.appendChild(catBadge);

    header.appendChild(diffText);
    header.appendChild(badges);
    return header;
  }

  private renderCard(
    issue: ProofreadIssue,
    decision: IssueDecision | undefined,
    isActive: boolean,
    isSmartFixing: boolean,
  ): HTMLDivElement {
    const card = document.createElement("div");
    card.className = "wg-pr-card";
    if (isActive) {
      card.classList.add("active");
    }
    if (decision?.status === "accepted") {
      card.classList.add("accepted");
    } else if (decision?.status === "dismissed") {
      card.classList.add("dismissed");
    }

    const rankNote =
      issue.rank_note !== undefined && issue.rank_note !== null && issue.rank_note !== ""
        ? issue.rank_note
        : null;
    card.appendChild(this.buildCardHeader({ issue, decision, isActive, rankNote }));

    if (rankNote !== null) {
      const rankNoteEl = document.createElement("div");
      rankNoteEl.className = "wg-pr-rank-note";
      rankNoteEl.textContent = rankNote;
      card.appendChild(rankNoteEl);
    }

    if (!isActive) {
      return card;
    }

    const msg = document.createElement("div");
    msg.className = "wg-pr-card-msg";
    msg.textContent = issue.message;
    card.appendChild(msg);

    const alts =
      issue.alternatives.length > 0 ? issue.alternatives.slice(0, 4) : [issue.suggestion];
    const currentReplacement = decision?.replacement ?? issue.suggestion;
    const pillRow = document.createElement("div");
    pillRow.className = "wg-pr-pill-row";
    alts.forEach((alt, idx) => {
      const pill = document.createElement("button");
      pill.type = "button";
      pill.className =
        alt === currentReplacement ? "wg-btn wg-btn-chip active" : "wg-btn wg-btn-chip";
      pill.textContent = `${idx + 1}. ${alt}`;
      pill.title = `Select suggestion ${idx + 1} (Key ${idx + 1})`;
      pill.onclick = () => this.handlers.onSelectReplacement(issue.id, alt);
      pillRow.appendChild(pill);
    });
    card.appendChild(pillRow);

    const customRow = document.createElement("div");
    customRow.className = "diff-custom-row";
    const customInput = document.createElement("input");
    customInput.type = "text";
    customInput.maxLength = 256;
    customInput.className = "diff-custom-input";
    customInput.placeholder = "Custom write-in... [E]";
    customInput.setAttribute("aria-label", "Custom replacement");
    this.activeCustomInput = customInput;

    const useCustomBtn = document.createElement("button");
    useCustomBtn.type = "button";
    useCustomBtn.className = "wg-btn wg-btn-ghost wg-pr-custom-use";
    useCustomBtn.textContent = "Use";

    const commitCustom = () => {
      const val = customInput.value.trim();
      if (val.length === 0) {
        return;
      }
      this.handlers.onAcceptIssue(issue.id, val);
    };
    customInput.addEventListener("keydown", (ev: KeyboardEvent) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        commitCustom();
      }
    });
    useCustomBtn.onclick = commitCustom;
    customRow.appendChild(customInput);
    customRow.appendChild(useCustomBtn);
    card.appendChild(customRow);

    const actions = document.createElement("div");
    actions.className = "wg-pr-card-actions";

    const acceptBtn = document.createElement("button");
    acceptBtn.type = "button";
    acceptBtn.className = "wg-btn wg-btn-primary";
    acceptBtn.appendChild(Icons.check(11));
    acceptBtn.appendChild(
      document.createTextNode(decision?.status === "accepted" ? "Accepted" : "Accept [A]"),
    );
    acceptBtn.onclick = () => this.handlers.onAcceptIssue(issue.id);

    const dismissBtn = document.createElement("button");
    dismissBtn.type = "button";
    dismissBtn.className = "wg-btn wg-btn-ghost";
    dismissBtn.textContent = "Dismiss [D]";
    dismissBtn.onclick = () => this.handlers.onDismissIssue(issue.id);

    actions.appendChild(acceptBtn);
    actions.appendChild(dismissBtn);

    if (decision && decision.status !== "pending") {
      const revertBtn = document.createElement("button");
      revertBtn.type = "button";
      revertBtn.className = "wg-btn wg-btn-ghost";
      revertBtn.title = "Revert this decision back to pending";
      revertBtn.appendChild(Icons.undo(11));
      revertBtn.appendChild(document.createTextNode("Undo"));
      revertBtn.onclick = () => this.handlers.onRevertIssue(issue.id);
      actions.appendChild(revertBtn);
    }

    const trimmedWord = issue.original.trim();
    if (/^[a-zA-Z-]{2,48}$/.test(trimmedWord)) {
      const dictBtn = document.createElement("button");
      dictBtn.type = "button";
      dictBtn.className = "wg-btn wg-btn-ghost";
      dictBtn.appendChild(Icons.bookPlus(11));
      dictBtn.appendChild(document.createTextNode("+Dict"));
      dictBtn.title = `Add '${trimmedWord}' to user dictionary`;
      dictBtn.onclick = () => void this.handlers.onAddWord(trimmedWord, issue.id);
      actions.appendChild(dictBtn);
    }

    const smartBtn = document.createElement("button");
    smartBtn.type = "button";
    smartBtn.className = "wg-btn wg-btn-ghost";
    smartBtn.disabled = isSmartFixing;
    if (isSmartFixing) {
      smartBtn.appendChild(Icons.spinner(11));
      smartBtn.appendChild(document.createTextNode("Fixing..."));
    } else {
      smartBtn.appendChild(Icons.sparkles(11));
      smartBtn.appendChild(document.createTextNode("Smart Fix"));
    }
    smartBtn.title = "Ask active LLM for a context rewrite of this span";
    smartBtn.onclick = () => void this.handlers.onSmartFixIssue(issue);
    actions.appendChild(smartBtn);

    card.appendChild(actions);
    return card;
  }
}
