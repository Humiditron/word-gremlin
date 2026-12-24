import { Icons } from "./icons";
import { fireAndLog, logFrontendError } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import type { LexicalIssue, LexicalReport } from "./types";

export interface BubbleHandlers {
  onAcceptFix: (corrected: string) => Promise<void>;
  onAddWord: (word: string) => Promise<void>;
  onSmartFix?: (original: string) => Promise<string>;
  onSpeak?: (text: string, sourceId?: string) => Promise<void>;
  onDismiss: () => void;
  onLayoutChange?: () => void;
  onSnapPreview?: (rawX: number, rawY: number) => { x: number; y: number } | null;
  onDragDelta?: (dx: number, dy: number, detach: boolean) => void;
  onPositionCommit?: (x: number, y: number) => void;
}

export class DiffBubble {
  private el: HTMLElement;
  private handlers: BubbleHandlers;
  private pinnedPos: [number, number] | null = null;
  private dragging = false;
  private dragDetach = false;
  private acceptTrigger: (() => Promise<boolean>) | null = null;
  private autoHideSeconds = 0;
  private autoHideTimer: number | null = null;
  private hovered = false;
  private speakBtnEl: HTMLButtonElement | null = null;
  private activeSpeakId: string | null = null;
  private dragStartX = 0;
  private dragStartY = 0;
  private dragOrigLeft = 0;
  private dragOrigTop = 0;
  private bag = new DisposableBag();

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
      const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 340;
      const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 200;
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
    if (this.autoHideTimer !== null) {
      window.clearTimeout(this.autoHideTimer);
      this.autoHideTimer = null;
    }
  }

  private scheduleAutoHide(): void {
    this.clearAutoHideTimer();
    if (this.autoHideSeconds <= 0 || this.hovered || !this.isVisible()) {
      return;
    }
    this.autoHideTimer = window.setTimeout(() => {
      this.autoHideTimer = null;
      if (!this.hovered && this.isVisible()) {
        this.hide();
        this.handlers.onDismiss();
      }
    }, this.autoHideSeconds * 1000);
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
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 340;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 200;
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

  public hide(): void {
    this.clearAutoHideTimer();
    this.el.classList.add("hidden");
    this.el.classList.remove("alert-mode");
    this.el.innerHTML = "";
    this.acceptTrigger = null;
  }

  public showAlert(
    title: string,
    detail: string,
    opts?: { fatal?: boolean; level?: "info" | "warn" | "error"; onAcknowledge?: () => void },
  ): void {
    logFrontendError(opts?.level ?? "error", `ALERT: ${title}`, detail);
    this.clearAutoHideTimer();
    this.el.innerHTML = "";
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

  private formatReportHeader(report: LexicalReport, issueCount: number): string {
    const tierLabel =
      report.tier_used === 1
        ? "Tier 1"
        : report.tier_used === 3
          ? "Tier 3 (LLM)"
          : "Tier 2 (Harper)";
    const fixCount = issueCount > 0 ? ` • ${issueCount} fix${issueCount > 1 ? "es" : ""}` : "";
    return `Word Gremlin • ${tierLabel} • ${(report.elapsed_micros / 1000).toFixed(1)}ms${fixCount}`;
  }

  private formatAcceptButtonLabel(totalIssues: number, selectedCount: number): string {
    if (selectedCount === 0) {
      return "Keep Original";
    }
    if (totalIssues === 1) {
      return "Accept Fix";
    }
    return `Apply Selected (${selectedCount})`;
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

  private createAddDictButton(word: string, onAdded: () => void): HTMLButtonElement {
    const addBtn = document.createElement("button");
    addBtn.className = "gremlin-btn";
    addBtn.style.padding = "1px 4px";
    addBtn.style.fontSize = "10px";
    addBtn.textContent = "+Dict";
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

  private createDiffFixToken(
    issue: LexicalIssue,
    isEnabled: boolean,
    replacement: string,
    onToggle: () => void,
  ): HTMLSpanElement {
    const token = document.createElement("span");
    token.className = isEnabled ? "diff-fix-token" : "diff-fix-token skipped";
    token.title = isEnabled ? "Click to skip this fix" : "Click to include this fix";
    token.onclick = onToggle;

    if (isEnabled) {
      const oldSpan = document.createElement("span");
      oldSpan.className = "diff-old";
      oldSpan.textContent = issue.original;
      const newSpan = document.createElement("span");
      newSpan.className = "diff-new";
      newSpan.textContent = replacement;
      token.appendChild(oldSpan);
      token.appendChild(newSpan);
    } else {
      token.textContent = issue.original;
    }
    return token;
  }

  private createDiffFixChip(
    issue: LexicalIssue,
    isEnabled: boolean,
    replacement: string,
    callbacks: {
      onCheckedChange: (checked: boolean) => void;
      onWordAdded: () => void;
      onSelectAlt: (alt: string) => void;
    },
  ): HTMLLabelElement {
    const chip = document.createElement("label");
    chip.className = isEnabled ? "diff-fix-chip" : "diff-fix-chip skipped";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = isEnabled;
    cb.onchange = () => callbacks.onCheckedChange(cb.checked);
    const txt = document.createElement("span");
    txt.textContent = `${issue.original} → ${replacement}`;
    chip.appendChild(cb);
    chip.appendChild(txt);

    const trimmedWord = issue.original.trim();
    if (/^[a-zA-Z-]{2,48}$/.test(trimmedWord)) {
      chip.appendChild(this.createAddDictButton(trimmedWord, callbacks.onWordAdded));
    }

    const alts = issue.alternatives ?? [];
    if (alts.length > 1) {
      chip.appendChild(this.createAltRow(alts, replacement, callbacks.onSelectAlt));
    }
    return chip;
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
    speakBtn.className = "gremlin-btn";
    const isPlaying = this.activeSpeakId === "bubble";
    speakBtn.style.display = "inline-flex";
    speakBtn.style.alignItems = "center";
    speakBtn.appendChild(isPlaying ? Icons.stop(10) : Icons.volume(12));
    speakBtn.title = isPlaying ? "Click to stop speaking" : "Speak aloud via local Pocket TTS";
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

  public showReport(report: LexicalReport): void {
    const target = this.el;
    target.classList.remove("alert-mode");
    target.innerHTML = "";
    this.acceptTrigger = null;

    const sortedIssues = [...report.issues].sort((a, b) => a.start - b.start);
    const enabled = sortedIssues.map(() => true);
    const selectedText = sortedIssues.map((i) => i.suggestion);
    const hasAlternatives = sortedIssues.some((i) => (i.alternatives?.length ?? 0) > 1);
    const showChips = sortedIssues.length > 1 || hasAlternatives;

    const header = document.createElement("div");
    header.className = "bubble-header";
    header.textContent = this.formatReportHeader(report, sortedIssues.length);
    this.bindDrag(header);
    target.appendChild(header);

    const preview = document.createElement("div");
    preview.className = "diff-preview";
    target.appendChild(preview);

    const chipList = document.createElement("div");
    chipList.className = "diff-fix-list";
    if (showChips) {
      target.appendChild(chipList);
    }

    const actions = document.createElement("div");
    actions.className = "bubble-actions";
    target.appendChild(actions);

    const acceptBtn = document.createElement("button");
    acceptBtn.className = "gremlin-btn primary";

    const buildSelectedText = (): string =>
      this.applySelectedIssueEdits(report.original, sortedIssues, enabled, selectedText);

    const renderDiffContent = () => {
      preview.innerHTML = "";
      chipList.innerHTML = "";

      if (report.dict_entry && sortedIssues.length === 0) {
        this.renderDictReport(preview, report.dict_entry);
        return;
      }

      if (sortedIssues.length === 0) {
        this.renderCleanReport(preview, report.original);
        return;
      }

      const chars = Array.from(report.original);
      let cursor = 0;
      sortedIssues.forEach((issue: LexicalIssue, idx: number) => {
        if (issue.start > cursor) {
          preview.appendChild(document.createTextNode(chars.slice(cursor, issue.start).join("")));
        }
        const isEnabled = Boolean(enabled[idx]);
        const replacement = selectedText[idx] ?? "";
        preview.appendChild(
          this.createDiffFixToken(issue, isEnabled, replacement, () => {
            enabled[idx] = enabled[idx] !== true;
            renderDiffContent();
          }),
        );
        cursor = issue.end;

        if (showChips) {
          chipList.appendChild(
            this.createDiffFixChip(issue, isEnabled, replacement, {
              onCheckedChange: (checked) => {
                enabled[idx] = checked;
                renderDiffContent();
              },
              onWordAdded: () => {
                enabled[idx] = false;
                renderDiffContent();
              },
              onSelectAlt: (alt) => {
                selectedText[idx] = alt;
                enabled[idx] = true;
                renderDiffContent();
              },
            }),
          );
        }
      });

      if (cursor < chars.length) {
        preview.appendChild(document.createTextNode(chars.slice(cursor).join("")));
      }

      const msgDiv = document.createElement("div");
      msgDiv.className = "diff-issue-msg";
      const selectedCount = enabled.filter(Boolean).length;
      msgDiv.textContent =
        sortedIssues.length === 1
          ? (sortedIssues[0]?.message ?? "")
          : `Click any fix above or uncheck chips below (${selectedCount}/${sortedIssues.length} selected)`;
      preview.appendChild(msgDiv);

      acceptBtn.textContent = this.formatAcceptButtonLabel(sortedIssues.length, selectedCount);
      acceptBtn.disabled = false;
    };

    renderDiffContent();

    if (sortedIssues.length > 0 && report.corrected !== report.original) {
      const performAccept = async (): Promise<boolean> => {
        const selectedCount = enabled.filter(Boolean).length;
        if (selectedCount === 0) {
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

      const singleWord = sortedIssues.length === 1 ? (sortedIssues[0]?.original.trim() ?? "") : "";
      if (/^[a-zA-Z-]{2,48}$/.test(singleWord)) {
        actions.appendChild(
          this.createAddDictButton(singleWord, () => {
            this.hide();
          }),
        );
      }
    }

    this.speakBtnEl = this.createReportSpeakButton(report, buildSelectedText);
    if (this.speakBtnEl) {
      actions.appendChild(this.speakBtnEl);
    }

    const onSmartFix = this.handlers.onSmartFix;
    if (onSmartFix && !report.dict_entry) {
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
        smartBtn.textContent = "Fixing...";
        try {
          const fixed = await onSmartFix(report.original);
          const elapsedMicros = Math.round((performance.now() - t0) * 1000);
          this.showReport({
            skipped_as_noise: false,
            tier_used: 3,
            elapsed_micros: elapsedMicros,
            original: report.original,
            corrected: fixed,
            issues:
              fixed === report.original
                ? []
                : [
                    {
                      start: 0,
                      end: Array.from(report.original).length,
                      original: report.original,
                      suggestion: fixed,
                      message: "LLM phonetic & grammar rewrite",
                      kind: "smart_fix",
                      alternatives: [fixed],
                    },
                  ],
            dict_entry: null,
          });
          this.handlers.onLayoutChange?.();
        } catch (err) {
          this.showAlert("Smart Fix Failed", String(err));
          this.handlers.onLayoutChange?.();
        }
      };
      actions.appendChild(smartBtn);
    }

    const dismissBtn = document.createElement("button");
    dismissBtn.className = "gremlin-btn";
    dismissBtn.textContent = "Dismiss";
    dismissBtn.onclick = () => this.handlers.onDismiss();
    actions.appendChild(dismissBtn);

    target.classList.remove("hidden");
    this.scheduleAutoHide();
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
