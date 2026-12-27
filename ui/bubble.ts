/*
######################################################
||                                                  ||
||  File:       bubble.ts                           ||
||  Abstract:   Floating speech bubble widget.      ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "./icons";
import { fireAndLog, logFrontendError } from "./ipc_errors";
import { DisposableBag, ScopedTimer } from "./lifecycle";
import type { LexicalIssue, LexicalReport } from "./types";

export interface BubbleHandlers {
  onAcceptFix: (corrected: string) => Promise<void>;
  onAddWord: (word: string) => Promise<void>;
  onSmartRank?: (report: LexicalReport) => Promise<LexicalReport>;
  onSmartFix?: (original: string) => Promise<string>;
  onSpeak?: (text: string, sourceId?: string) => Promise<void>;
  onDismiss: () => void;
  onLayoutChange?: () => void;
  onSnapPreview?: (rawX: number, rawY: number) => { x: number; y: number } | null;
  onDragDelta?: (dx: number, dy: number, detach: boolean) => void;
  onPositionCommit?: (x: number, y: number) => void;
}

/** Builds a synthetic Tier 3 report for an LLM Smart Fix rewrite. */
function buildSmartFixReport(
  original: string,
  fixed: string,
  elapsedMicros: number,
): LexicalReport {
  const issues: LexicalIssue[] =
    fixed === original
      ? []
      : [
          {
            start: 0,
            end: Array.from(original).length,
            original,
            suggestion: fixed,
            message: "LLM phonetic & grammar rewrite",
            kind: "smart_fix",
            alternatives: [fixed],
          },
        ];
  return {
    skipped_as_noise: false,
    tier_used: 3,
    elapsed_micros: elapsedMicros,
    original,
    corrected: fixed,
    issues,
    dict_entry: null,
  };
}

export class DiffBubble {
  private el: HTMLElement;
  private handlers: BubbleHandlers;
  private pinnedPos: [number, number] | null = null;
  private dragging = false;
  private dragDetach = false;
  private acceptTrigger: (() => Promise<boolean>) | null = null;
  private bag = new DisposableBag();
  private autoHideSeconds = 0;
  private readonly autoHideTimer = new ScopedTimer(this.bag);
  private hovered = false;
  private speakBtnEl: HTMLButtonElement | null = null;
  private activeSpeakId: string | null = null;
  private dragStartX = 0;
  private dragStartY = 0;
  private dragOrigLeft = 0;
  private dragOrigTop = 0;

  constructor(el: HTMLElement, handlers: BubbleHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.bag.listen(this.el, "mouseenter", () => {
      this.hovered = true;
      this.clearAutoHideTimer();
    });
    this.bag.listen(this.el, "mouseleave", () => {
      this.hovered = false;
      this.scheduleAutoHide();
    });
    this.bag.listen(window, "mousemove", (ev: MouseEvent) => {
      if (!this.dragging) {
        return;
      }
      const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 440;
      const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 170;
      const prevLeft = this.pinnedPos ? this.pinnedPos[0] : this.dragOrigLeft;
      const prevTop = this.pinnedPos ? this.pinnedPos[1] : this.dragOrigTop;
      let nextLeft = Math.round(
        Math.max(
          8,
          Math.min(this.dragOrigLeft + (ev.clientX - this.dragStartX), window.innerWidth - w - 8),
        ),
      );
      let nextTop = Math.round(
        Math.max(
          8,
          Math.min(this.dragOrigTop + (ev.clientY - this.dragStartY), window.innerHeight - h - 8),
        ),
      );
      const snapped = this.handlers.onSnapPreview?.(nextLeft, nextTop);
      if (snapped) {
        nextLeft = Math.round(snapped.x);
        nextTop = Math.round(snapped.y);
      }
      this.pinnedPos = [nextLeft, nextTop];
      this.el.style.left = `${nextLeft}px`;
      this.el.style.top = `${nextTop}px`;
      const dx = nextLeft - prevLeft;
      const dy = nextTop - prevTop;
      if (dx !== 0 || dy !== 0) {
        this.handlers.onDragDelta?.(dx, dy, this.dragDetach);
      }
      this.handlers.onLayoutChange?.();
    });
    this.bag.listen(window, "mouseup", () => {
      if (!this.dragging) {
        return;
      }
      this.dragging = false;
      this.dragDetach = false;
      if (this.pinnedPos) {
        this.handlers.onPositionCommit?.(
          Math.round(this.pinnedPos[0]),
          Math.round(this.pinnedPos[1]),
        );
      }
      this.handlers.onLayoutChange?.();
    });
  }

  public setActiveSpeakId(id: string | null): void {
    this.activeSpeakId = id;
    if (!this.speakBtnEl) {
      return;
    }
    const isPlaying = id === "bubble";
    this.speakBtnEl.innerHTML = "";
    this.speakBtnEl.appendChild(isPlaying ? Icons.stop(10) : Icons.volume(12));
    this.speakBtnEl.title = isPlaying
      ? "Click to stop speaking"
      : "Speak aloud via local Pocket TTS";
  }

  public setAutoHideSeconds(seconds: number): void {
    this.autoHideSeconds = Math.max(0, Math.min(60, Math.round(seconds)));
    if (this.isVisible() && !this.el.classList.contains("alert-mode")) {
      this.scheduleAutoHide();
    }
  }

  private clearAutoHideTimer(): void {
    this.autoHideTimer.clear();
  }

  private scheduleAutoHide(): void {
    this.autoHideTimer.clear();
    if (this.autoHideSeconds <= 0 || this.hovered || !this.isVisible()) {
      return;
    }
    this.autoHideTimer.schedule(this.autoHideSeconds * 1000, () => {
      if (!this.hovered && this.isVisible()) {
        this.hide();
        this.handlers.onDismiss();
      }
    });
  }

  public setOffset(_dx: number, _dy: number): void {}

  public isDragging(): boolean {
    return this.dragging;
  }

  public resetPin(): void {
    this.pinnedPos = null;
  }

  public setPosition(x: number, y: number): void {
    const maxLeft = Math.max(8, window.innerWidth - 80);
    const maxTop = Math.max(8, window.innerHeight - 60);
    const clampedLeft = Math.max(8, Math.min(Math.round(x), maxLeft));
    const clampedTop = Math.max(8, Math.min(Math.round(y), maxTop));
    this.pinnedPos = [clampedLeft, clampedTop];
    this.el.style.left = `${clampedLeft}px`;
    this.el.style.top = `${clampedTop}px`;
  }

  public anchorTo(mascotX: number, mascotY: number, stackAboveRect?: DOMRect | null): void {
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 440;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 170;
    const maxLeft = Math.max(8, window.innerWidth - w - 8);
    const maxTop = Math.max(8, window.innerHeight - h - 8);

    if (this.pinnedPos) {
      const clampedLeft = Math.max(8, Math.min(this.pinnedPos[0], maxLeft));
      const clampedTop = Math.max(8, Math.min(this.pinnedPos[1], maxTop));
      this.el.style.left = `${clampedLeft}px`;
      this.el.style.top = `${clampedTop}px`;
      return;
    }
    if (!this.isVisible()) {
      return;
    }

    let left: number;
    let top: number;

    if (stackAboveRect && stackAboveRect.width > 0 && stackAboveRect.height > 0) {
      left = stackAboveRect.left;
      const aboveTop = stackAboveRect.top - h - 6;
      top = aboveTop >= 8 ? aboveTop : stackAboveRect.bottom + 6;
    } else {
      left = mascotX - w - 12;
      if (left < 8) {
        left = mascotX + 116;
      }
      top = mascotY - h + 80;
      if (top < 8) {
        top = mascotY + 12;
      }
    }

    const clampedLeft = Math.max(8, Math.min(left, maxLeft));
    const clampedTop = Math.max(8, Math.min(top, maxTop));
    this.el.style.left = `${clampedLeft}px`;
    this.el.style.top = `${clampedTop}px`;
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public async acceptCurrentFix(): Promise<boolean> {
    if (!this.isVisible() || !this.acceptTrigger) {
      return false;
    }
    return this.acceptTrigger();
  }

  private clearContent(): void {
    for (const child of Array.from(this.el.children)) {
      if (!child.classList.contains("wg-resize-handle")) {
        child.remove();
      }
    }
  }

  public hide(): void {
    this.clearAutoHideTimer();
    this.el.classList.add("hidden");
    this.el.classList.remove("alert-mode");
    this.clearContent();
    this.acceptTrigger = null;
  }

  public showAlert(
    title: string,
    detail: string,
    opts?: { fatal?: boolean; level?: "info" | "warn" | "error"; onAcknowledge?: () => void },
  ): void {
    logFrontendError(opts?.level ?? "error", `ALERT: ${title}`, detail);
    this.clearAutoHideTimer();
    this.clearContent();
    this.el.classList.add("alert-mode");
    this.acceptTrigger = null;

    const header = document.createElement("div");
    header.className = "bubble-header";
    header.textContent = `ALERT: ${title}`;
    this.bindDrag(header);
    this.el.appendChild(header);

    const body = document.createElement("div");
    body.className = "diff-preview";
    body.textContent = detail;
    this.el.appendChild(body);

    const actions = document.createElement("div");
    actions.className = "bubble-actions";
    const dismissBtn = document.createElement("button");
    dismissBtn.className = "gremlin-btn";
    dismissBtn.textContent = opts?.fatal === true ? "Quit" : "Acknowledge";
    dismissBtn.onclick = () => {
      if (opts?.onAcknowledge) {
        opts.onAcknowledge();
      } else {
        this.handlers.onDismiss();
      }
    };
    actions.appendChild(dismissBtn);
    this.el.appendChild(actions);

    this.el.classList.remove("hidden");
  }

  private formatReportSubtitle(report: LexicalReport): string {
    const tierLabel =
      report.smart_ranked === true
        ? "Tier 1.5"
        : report.tier_used === 1
          ? "Tier 1"
          : report.tier_used === 3
            ? "Smart Fix"
            : "Harper";
    return `Hot-Fix Suggestion · ${tierLabel} · ${(report.elapsed_micros / 1000).toFixed(1)}ms`;
  }

  private formatAcceptButtonLabel(totalIssues: number, selectedCount: number): string {
    if (selectedCount === 0) {
      return "Keep Original";
    }
    if (totalIssues === 1 || selectedCount === 1) {
      return "Apply 1 fix";
    }
    return `Apply ${selectedCount} fixes`;
  }

  private appendDictOverflowNotice(list: HTMLElement, total: number): void {
    if (total <= 6) {
      return;
    }
    const more = document.createElement("div");
    more.className = "diff-issue-msg";
    more.textContent = `...and ${total - 6} more senses`;
    list.appendChild(more);
  }

  private renderDictSenses(
    list: HTMLElement,
    entry: NonNullable<LexicalReport["dict_entry"]>,
  ): void {
    const structured = entry.senses && entry.senses.length > 0 ? entry.senses : null;
    if (!structured) {
      const senses = this.splitDefinitions(entry.definition);
      for (const s of senses.slice(0, 6)) {
        const item = document.createElement("div");
        item.className = "dict-sense";
        item.textContent = s;
        list.appendChild(item);
      }
      this.appendDictOverflowNotice(list, senses.length);
      return;
    }

    for (const [idx, s] of structured.slice(0, 6).entries()) {
      const item = document.createElement("div");
      item.className = "dict-sense";
      const domainBadge = s.domain !== "" ? `[${this.escapeHtml(s.domain)}] ` : "";
      const posBadge = s.pos !== "" ? `(${this.escapeHtml(s.pos)}) ` : "";
      item.innerHTML = `<span>${idx + 1}. ${posBadge}${domainBadge}${this.escapeHtml(s.gloss)}</span>`;
      if (s.example !== "") {
        const ex = document.createElement("div");
        ex.className = "diff-issue-msg";
        ex.textContent = `"${s.example}"`;
        item.appendChild(ex);
      }
      list.appendChild(item);
    }
    this.appendDictOverflowNotice(list, structured.length);
  }

  private renderDictReport(
    preview: HTMLElement,
    entry: NonNullable<LexicalReport["dict_entry"]>,
  ): void {
    const title = document.createElement("div");
    title.className = "dict-title";
    const headText =
      entry.hyphenation !== null && entry.hyphenation !== undefined && entry.hyphenation !== ""
        ? `${entry.word} (${entry.hyphenation})`
        : entry.word;
    title.innerHTML = `<strong>${this.escapeHtml(headText)}</strong> <em>(${this.escapeHtml(entry.pos)})</em> ${this.escapeHtml(entry.ipa)}`;
    preview.appendChild(title);

    const list = document.createElement("div");
    list.className = "dict-senses";
    this.renderDictSenses(list, entry);

    const metaParts: string[] = [];
    if (entry.synonyms !== "") {
      metaParts.push(`Syn: ${entry.synonyms}`);
    }
    if (entry.antonyms !== null && entry.antonyms !== undefined && entry.antonyms !== "") {
      metaParts.push(`Ant: ${entry.antonyms}`);
    }
    if (entry.etymology !== null && entry.etymology !== undefined && entry.etymology !== "") {
      metaParts.push(`Origin: ${entry.etymology}`);
    }
    if (metaParts.length > 0) {
      const meta = document.createElement("div");
      meta.className = "diff-issue-msg";
      meta.textContent = metaParts.join(" · ");
      list.appendChild(meta);
    }
    preview.appendChild(list);
  }

  private renderCleanReport(preview: HTMLElement, original: string): void {
    const cleanDiv = document.createElement("div");
    cleanDiv.style.display = "inline-flex";
    cleanDiv.style.alignItems = "center";
    cleanDiv.style.gap = "5px";
    cleanDiv.appendChild(document.createTextNode("No spelling or grammar issues found"));
    cleanDiv.appendChild(Icons.check(12));
    const snippet = document.createElement("div");
    snippet.className = "diff-issue-msg";
    snippet.textContent = original;
    preview.appendChild(cleanDiv);
    preview.appendChild(snippet);
  }

  private renderSkippedReport(preview: HTMLElement, reason: string): void {
    const labelMap: Record<string, string> = {
      empty: "Skipped: clipboard text is empty.",
      exceeds_byte_limit:
        "Skipped: clip exceeds 2,000-byte Hot-Fix limit (open in Proofread Studio).",
      code_or_url: "Skipped: detected code syntax, path, or URL.",
      high_symbol_density: "Skipped: high symbol density (likely code or structured data).",
      code_block: "Skipped: classified as source code block.",
    };
    const msg = document.createElement("div");
    msg.className = "diff-issue-msg";
    msg.textContent = labelMap[reason] ?? `Skipped (${reason}).`;
    preview.appendChild(msg);
  }

  private createAddDictButton(word: string, onAdded: () => void): HTMLButtonElement {
    const addBtn = document.createElement("button");
    addBtn.type = "button";
    addBtn.className = "diff-dict-btn";
    addBtn.textContent = "+ Dict";
    addBtn.title = `Add '${word}' to user dictionary`;
    addBtn.onclick = async (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      try {
        await this.handlers.onAddWord(word);
        onAdded();
      } catch (err) {
        this.showAlert("Dictionary Update Failed", String(err));
      }
    };
    return addBtn;
  }

  private createAltRow(
    alts: readonly string[],
    currentSelection: string,
    onSelect: (alt: string) => void,
  ): HTMLDivElement {
    const altRow = document.createElement("div");
    altRow.className = "diff-alt-row";
    for (const alt of alts.slice(0, 4)) {
      const pill = document.createElement("button");
      pill.type = "button";
      pill.className = alt === currentSelection ? "diff-alt-pill active" : "diff-alt-pill";
      pill.textContent = alt;
      pill.onclick = (ev) => {
        ev.preventDefault();
        ev.stopPropagation();
        onSelect(alt);
      };
      altRow.appendChild(pill);
    }
    return altRow;
  }

  private createCustomWriteInRow(
    currentSelection: string,
    onApply: (customText: string) => void,
  ): HTMLDivElement {
    const row = document.createElement("div");
    row.className = "diff-custom-row";
    row.addEventListener("click", (ev) => ev.stopPropagation());

    const input = document.createElement("input");
    input.type = "text";
    input.maxLength = 256;
    input.className = "diff-custom-input";
    input.placeholder = "Custom fix...";
    input.value = "";
    input.setAttribute("aria-label", "Custom replacement text");
    input.title = `Type a custom replacement (current: ${currentSelection})`;

    const applyBtn = document.createElement("button");
    applyBtn.type = "button";
    applyBtn.className = "wg-btn wg-btn-chip";
    applyBtn.textContent = "Use";
    applyBtn.title = "Use custom replacement";

    const commit = () => {
      const trimmed = input.value.trim();
      if (trimmed.length === 0) {
        return;
      }
      onApply(trimmed);
    };

    input.addEventListener("keydown", (ev: KeyboardEvent) => {
      if (ev.key === "Enter") {
        ev.preventDefault();
        ev.stopPropagation();
        commit();
      }
    });
    applyBtn.onclick = (ev) => {
      ev.preventDefault();
      ev.stopPropagation();
      commit();
    };

    row.appendChild(input);
    row.appendChild(applyBtn);
    return row;
  }

  private createDiffFixToken(
    issue: LexicalIssue,
    isEnabled: boolean,
    isFocused: boolean,
    replacement: string,
    onClick: () => void,
  ): HTMLSpanElement {
    const token = document.createElement("span");
    token.className = ["diff-fix-token", isEnabled ? "" : "skipped", isFocused ? "focused" : ""]
      .filter(Boolean)
      .join(" ");
    token.title = isFocused
      ? isEnabled
        ? "Click to skip this fix"
        : "Click to include this fix"
      : "Click to inspect alternatives for this fix";
    token.onclick = onClick;

    if (isEnabled) {
      const oldPill = document.createElement("span");
      oldPill.className = "diff-old-pill";
      oldPill.textContent = issue.original;
      const arrow = document.createElement("span");
      arrow.className = "diff-arrow";
      arrow.textContent = "→";
      const newPill = document.createElement("span");
      newPill.className = "diff-new-pill";
      newPill.textContent = replacement;
      token.append(oldPill, arrow, newPill);
    } else {
      const skippedPill = document.createElement("span");
      skippedPill.className = "diff-skipped-pill";
      skippedPill.textContent = issue.original;
      token.appendChild(skippedPill);
    }
    return token;
  }

  private applySelectedIssueEdits(
    original: string,
    issues: readonly LexicalIssue[],
    enabled: readonly boolean[],
    selectedText: readonly string[],
  ): string {
    const chars = Array.from(original);
    for (let i = issues.length - 1; i >= 0; i--) {
      if (enabled[i] !== true) {
        continue;
      }
      const issue = issues[i];
      const replacement = selectedText[i];
      if (issue && replacement !== undefined && issue.end <= chars.length) {
        chars.splice(issue.start, issue.end - issue.start, ...Array.from(replacement));
      }
    }
    return chars.join("");
  }

  private createReportSpeakButton(
    report: LexicalReport,
    buildSelectedText: () => string,
  ): HTMLButtonElement | null {
    const onSpeak = this.handlers.onSpeak;
    if (!onSpeak) {
      return null;
    }
    const speakBtn = document.createElement("button");
    speakBtn.type = "button";
    speakBtn.className = "gremlin-btn";
    const isPlaying = this.activeSpeakId === "bubble";
    speakBtn.style.display = "inline-flex";
    speakBtn.style.alignItems = "center";
    speakBtn.appendChild(isPlaying ? Icons.stop(10) : Icons.volume(12));
    speakBtn.title = isPlaying ? "Click to stop speaking" : "Speak aloud via local Pocket TTS";
    speakBtn.setAttribute(
      "aria-label",
      isPlaying ? "Stop speaking" : "Speak aloud via local Pocket TTS",
    );
    speakBtn.onclick = () => {
      const spokenText = report.dict_entry
        ? `${report.dict_entry.word}. ${this.splitDefinitions(report.dict_entry.definition)[0] ?? ""}`
        : buildSelectedText();
      if (spokenText.trim() === "") {
        return;
      }
      fireAndLog(onSpeak(spokenText, "bubble"), "bubble.onSpeak");
    };
    return speakBtn;
  }

  private renderActiveIssueBar(
    altBarWrap: HTMLElement,
    opts: {
      issue: LexicalIssue;
      totalIssues: number;
      isEnabled: boolean;
      currentSel: string;
      customOpen: boolean;
      onSelectAlt: (alt: string) => void;
      onToggleCustom: () => void;
      onToggleSkip: () => void;
      onWordAdded: () => void;
    },
  ): void {
    const bar = document.createElement("div");
    bar.className = "diff-alt-bar";

    const alts = (opts.issue.alternatives ?? []).slice(0, 4);
    if (alts.length > 0) {
      const lbl = document.createElement("span");
      lbl.className = "diff-alt-label";
      lbl.textContent = "Alternatives:";
      bar.appendChild(lbl);
      bar.appendChild(this.createAltRow(alts, opts.currentSel, opts.onSelectAlt));
    }

    const customToggle = document.createElement("button");
    customToggle.type = "button";
    customToggle.className = opts.customOpen ? "diff-alt-pill active" : "diff-alt-pill";
    customToggle.textContent = "Edit";
    customToggle.title = "Type a custom replacement";
    customToggle.onclick = opts.onToggleCustom;
    bar.appendChild(customToggle);

    if (opts.totalIssues > 1) {
      const skipToggle = document.createElement("button");
      skipToggle.type = "button";
      skipToggle.className = opts.isEnabled ? "diff-alt-pill" : "diff-alt-pill active";
      skipToggle.textContent = opts.isEnabled ? "Skip" : "Include";
      skipToggle.title = opts.isEnabled ? "Skip this fix" : "Include this fix when applying";
      skipToggle.onclick = opts.onToggleSkip;
      bar.appendChild(skipToggle);
    }

    const trimmedWord = opts.issue.original.trim();
    if (/^[a-zA-Z-]{2,48}$/.test(trimmedWord)) {
      bar.appendChild(this.createAddDictButton(trimmedWord, opts.onWordAdded));
    }

    altBarWrap.appendChild(bar);
    if (opts.customOpen) {
      altBarWrap.appendChild(this.createCustomWriteInRow(opts.currentSel, opts.onSelectAlt));
    }
  }

  public showReport(report: LexicalReport): void {
    const target = this.el;
    target.classList.remove("alert-mode");
    this.clearContent();
    this.acceptTrigger = null;

    const sortedIssues = [...report.issues].sort((a, b) => a.start - b.start);
    const enabled = sortedIssues.map(() => true);
    const selectedText = sortedIssues.map((i) => i.suggestion);
    let activeIdx = 0;
    let customOpen = false;

    target.appendChild(this.buildReportHeader(report, sortedIssues.length));

    const preview = document.createElement("div");
    preview.className = "diff-preview";
    target.appendChild(preview);

    const altBarWrap = document.createElement("div");
    altBarWrap.className = "diff-alt-wrap";
    target.appendChild(altBarWrap);

    const actions = document.createElement("div");
    actions.className = "bubble-actions";
    target.appendChild(actions);

    const acceptBtn = document.createElement("button");
    acceptBtn.type = "button";
    acceptBtn.className = "gremlin-btn primary diff-apply-btn";

    const buildSelectedText = (): string =>
      this.applySelectedIssueEdits(report.original, sortedIssues, enabled, selectedText);

    const renderDiffContent = () => {
      preview.innerHTML = "";
      altBarWrap.innerHTML = "";
      if (report.dict_entry && sortedIssues.length === 0) {
        this.renderDictReport(preview, report.dict_entry);
        altBarWrap.classList.add("hidden");
        return;
      }
      if (sortedIssues.length === 0) {
        if (report.skip_reason != null) {
          this.renderSkippedReport(preview, report.skip_reason);
        } else {
          this.renderCleanReport(preview, report.original);
        }
        altBarWrap.classList.add("hidden");
        return;
      }
      altBarWrap.classList.remove("hidden");
      this.renderReportIssueSpans(
        preview,
        report.original,
        sortedIssues,
        enabled,
        selectedText,
        activeIdx,
        (idx) => {
          if (activeIdx !== idx) {
            activeIdx = idx;
            customOpen = false;
          } else {
            enabled[idx] = enabled[idx] !== true;
          }
          renderDiffContent();
        },
      );
      const activeIssue = sortedIssues[activeIdx];
      if (activeIssue) {
        this.renderActiveIssueBar(altBarWrap, {
          issue: activeIssue,
          totalIssues: sortedIssues.length,
          isEnabled: Boolean(enabled[activeIdx]),
          currentSel: selectedText[activeIdx] ?? activeIssue.suggestion,
          customOpen,
          onSelectAlt: (alt) => {
            selectedText[activeIdx] = alt;
            enabled[activeIdx] = true;
            customOpen = false;
            renderDiffContent();
          },
          onToggleCustom: () => {
            customOpen = !customOpen;
            renderDiffContent();
          },
          onToggleSkip: () => {
            enabled[activeIdx] = !(enabled[activeIdx] ?? false);
            renderDiffContent();
          },
          onWordAdded: () => {
            enabled[activeIdx] = false;
            if (sortedIssues.length === 1) {
              this.hide();
            } else {
              renderDiffContent();
            }
          },
        });
      }
      acceptBtn.textContent = this.formatAcceptButtonLabel(
        sortedIssues.length,
        enabled.filter(Boolean).length,
      );
      acceptBtn.disabled = false;
    };

    renderDiffContent();
    this.populateReportActions(
      actions,
      acceptBtn,
      report,
      sortedIssues,
      enabled,
      buildSelectedText,
    );

    target.classList.remove("hidden");
    this.scheduleAutoHide();
  }

  private buildReportHeader(report: LexicalReport, issueCount: number): HTMLDivElement {
    const header = document.createElement("div");
    header.className = "bubble-header";
    const headerTitle = document.createElement("span");
    headerTitle.className = "bubble-header-title";
    headerTitle.textContent = this.formatReportSubtitle(report);
    header.appendChild(headerTitle);
    if (issueCount > 0) {
      const badge = document.createElement("span");
      badge.className = "bubble-issue-badge";
      badge.textContent = `${issueCount} issue${issueCount === 1 ? "" : "s"}`;
      header.appendChild(badge);
    }
    this.bindDrag(header);
    return header;
  }

  private renderReportIssueSpans(
    preview: HTMLElement,
    original: string,
    sortedIssues: LexicalIssue[],
    enabled: boolean[],
    selectedText: string[],
    activeIdx: number,
    onSelect: (idx: number) => void,
  ): void {
    const chars = Array.from(original);
    let cursor = 0;
    sortedIssues.forEach((issue: LexicalIssue, idx: number) => {
      if (issue.start > cursor) {
        preview.appendChild(document.createTextNode(chars.slice(cursor, issue.start).join("")));
      }
      const isEnabled = Boolean(enabled[idx]);
      const replacement = selectedText[idx] ?? "";
      preview.appendChild(
        this.createDiffFixToken(issue, isEnabled, idx === activeIdx, replacement, () =>
          onSelect(idx),
        ),
      );
      cursor = issue.end;
    });
    if (cursor < chars.length) {
      preview.appendChild(document.createTextNode(chars.slice(cursor).join("")));
    }
  }

  private populateReportActions(
    actions: HTMLElement,
    acceptBtn: HTMLButtonElement,
    report: LexicalReport,
    sortedIssues: LexicalIssue[],
    enabled: boolean[],
    buildSelectedText: () => string,
  ): void {
    if (sortedIssues.length > 0 && report.corrected !== report.original) {
      const performAccept = async (): Promise<boolean> => {
        if (enabled.filter(Boolean).length === 0) {
          this.hide();
          this.handlers.onDismiss();
          return true;
        }
        try {
          const finalCorrected = buildSelectedText();
          this.hide();
          this.handlers.onLayoutChange?.();
          await this.handlers.onAcceptFix(finalCorrected);
          return true;
        } catch (err) {
          this.showAlert("Accept Fix Failed", String(err));
          this.handlers.onLayoutChange?.();
          return false;
        }
      };
      this.acceptTrigger = performAccept;
      acceptBtn.onclick = () => void performAccept();
      actions.appendChild(acceptBtn);
    }

    this.speakBtnEl = this.createReportSpeakButton(report, buildSelectedText);
    if (this.speakBtnEl) {
      actions.appendChild(this.speakBtnEl);
    }

    const onSmartRank = this.handlers.onSmartRank;
    const isMultiWord = /\s/.test(report.original.trim());
    if (onSmartRank && !report.dict_entry && report.smart_ranked !== true && isMultiWord) {
      actions.appendChild(this.createSmartRankButton(report, onSmartRank));
    }

    const onSmartFix = this.handlers.onSmartFix;
    if (onSmartFix && !report.dict_entry) {
      actions.appendChild(this.createSmartFixButton(report.original, onSmartFix));
    }

    const dismissBtn = document.createElement("button");
    dismissBtn.type = "button";
    dismissBtn.className = "diff-dismiss-btn";
    dismissBtn.textContent = "Dismiss";
    dismissBtn.onclick = () => this.handlers.onDismiss();
    actions.appendChild(dismissBtn);
  }

  private createSmartRankButton(
    report: LexicalReport,
    onSmartRank: (report: LexicalReport) => Promise<LexicalReport>,
  ): HTMLButtonElement {
    const rankBtn = document.createElement("button");
    rankBtn.type = "button";
    rankBtn.className = "gremlin-btn";
    rankBtn.style.display = "inline-flex";
    rankBtn.style.alignItems = "center";
    rankBtn.style.gap = "4px";
    rankBtn.appendChild(Icons.sparkles(11));
    rankBtn.appendChild(document.createTextNode("Smart Rank"));
    rankBtn.title = "Run Stage 1.5 Ettin-68M GEC grammar & spelling pass (fast, local)";
    rankBtn.onclick = async () => {
      rankBtn.disabled = true;
      rankBtn.innerHTML = "";
      rankBtn.appendChild(Icons.spinner(11));
      rankBtn.appendChild(document.createTextNode("Ranking..."));
      try {
        const ranked = await onSmartRank(report);
        this.showReport(ranked);
      } catch (err) {
        this.showAlert("Smart Rank Unavailable", String(err));
      } finally {
        this.handlers.onLayoutChange?.();
      }
    };
    return rankBtn;
  }

  private createSmartFixButton(
    original: string,
    onSmartFix: (text: string) => Promise<string>,
  ): HTMLButtonElement {
    const smartBtn = document.createElement("button");
    smartBtn.className = "gremlin-btn";
    smartBtn.style.display = "inline-flex";
    smartBtn.style.alignItems = "center";
    smartBtn.style.gap = "4px";
    smartBtn.appendChild(Icons.sparkles(11));
    smartBtn.appendChild(document.createTextNode("Smart Fix"));
    smartBtn.title = "Rewrite with active LLM (local or remote)";
    smartBtn.onclick = async () => {
      const t0 = performance.now();
      smartBtn.disabled = true;
      smartBtn.innerHTML = "";
      smartBtn.appendChild(Icons.spinner(11));
      smartBtn.appendChild(document.createTextNode("Fixing..."));
      try {
        const fixed = await onSmartFix(original);
        const elapsedMicros = Math.round((performance.now() - t0) * 1000);
        this.showReport(buildSmartFixReport(original, fixed, elapsedMicros));
      } catch (err) {
        this.showAlert("Smart Fix Failed", String(err));
      } finally {
        this.handlers.onLayoutChange?.();
      }
    };
    return smartBtn;
  }

  private bindDrag(handle: HTMLElement): void {
    handle.addEventListener("mousedown", (ev: MouseEvent) => {
      if (ev.button !== 0) {
        return;
      }
      ev.preventDefault();
      this.dragging = true;
      this.dragDetach = ev.altKey;
      const rect = this.el.getBoundingClientRect();
      this.dragStartX = ev.clientX;
      this.dragStartY = ev.clientY;
      this.dragOrigLeft = rect.left;
      this.dragOrigTop = rect.top;
      this.handlers.onLayoutChange?.();
    });
  }

  private splitDefinitions(raw: string): string[] {
    const parts = raw
      .split(/(?=\b\d+\.\s)/)
      .map((s) => s.trim())
      .filter(Boolean);
    return parts.length > 0 ? parts : [raw.trim()];
  }

  public dispose(): void {
    this.clearAutoHideTimer();
    this.bag.dispose();
  }

  private escapeHtml(raw: string): string {
    return raw.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  }
}
