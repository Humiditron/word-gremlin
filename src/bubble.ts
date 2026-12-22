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
  private offsetX = -360;
  private offsetY = -150;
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
      if (!this.dragging) return;
      const w = this.el.offsetWidth || 340;
      const h = this.el.offsetHeight || 200;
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
      if (!this.dragging) return;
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
    if (!this.speakBtnEl) return;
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

  public setOffset(dx: number, dy: number): void {
    this.offsetX = dx;
    this.offsetY = dy;
  }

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
    const w = this.el.offsetWidth || 340;
    const h = this.el.offsetHeight || 200;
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
    dismissBtn.textContent = opts?.fatal ? "Quit" : "Acknowledge";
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

  public showReport(report: LexicalReport): void {
    const target = this.el;
    target.classList.remove("alert-mode");
    target.innerHTML = "";
    this.acceptTrigger = null;

    const sortedIssues = [...report.issues].sort((a, b) => a.start - b.start);
    const enabled = sortedIssues.map(() => true);
    const selectedText = sortedIssues.map((i) => i.suggestion);
    const hasAlternatives = sortedIssues.some((i) => (i.alternatives?.length ?? 0) > 1);

    const header = document.createElement("div");
    header.className = "bubble-header";
    const tierLabel =
      report.tier_used === 1
        ? "Tier 1"
        : report.tier_used === 3
          ? "Tier 3 (LLM)"
          : "Tier 2 (Harper)";
    const fixCount =
      sortedIssues.length > 0
        ? ` • ${sortedIssues.length} fix${sortedIssues.length > 1 ? "es" : ""}`
        : "";
    header.textContent = `Word Gremlin • ${tierLabel} • ${(report.elapsed_micros / 1000).toFixed(1)}ms${fixCount}`;
    this.bindDrag(header);
    target.appendChild(header);

    const preview = document.createElement("div");
    preview.className = "diff-preview";
    target.appendChild(preview);

    const chipList = document.createElement("div");
    chipList.className = "diff-fix-list";
    if (sortedIssues.length > 1 || hasAlternatives) {
      target.appendChild(chipList);
    }

    const actions = document.createElement("div");
    actions.className = "bubble-actions";
    target.appendChild(actions);

    const acceptBtn = document.createElement("button");
    acceptBtn.className = "gremlin-btn primary";

    const buildSelectedText = (): string => {
      const chars = Array.from(report.original);
      for (let i = sortedIssues.length - 1; i >= 0; i--) {
        if (!enabled[i]) continue;
        const issue = sortedIssues[i];
        if (issue.end <= chars.length) {
          chars.splice(issue.start, issue.end - issue.start, ...Array.from(selectedText[i]));
        }
      }
      return chars.join("");
    };

    const renderDiffContent = () => {
      preview.innerHTML = "";
      chipList.innerHTML = "";

      if (report.dict_entry && sortedIssues.length === 0) {
        const entry = report.dict_entry;
        const title = document.createElement("div");
        title.className = "dict-title";
        const headText = entry.hyphenation ? `${entry.word} (${entry.hyphenation})` : entry.word;
        title.innerHTML = `<strong>${this.escapeHtml(headText)}</strong> <em>(${this.escapeHtml(entry.pos)})</em> ${this.escapeHtml(entry.ipa)}`;
        preview.appendChild(title);

        const list = document.createElement("div");
        list.className = "dict-senses";
        const structured = entry.senses && entry.senses.length > 0 ? entry.senses : null;
        if (structured) {
          for (const [idx, s] of structured.slice(0, 6).entries()) {
            const item = document.createElement("div");
            item.className = "dict-sense";
            const domainBadge = s.domain ? `[${this.escapeHtml(s.domain)}] ` : "";
            const posBadge = s.pos ? `(${this.escapeHtml(s.pos)}) ` : "";
            item.innerHTML = `<span>${idx + 1}. ${posBadge}${domainBadge}${this.escapeHtml(s.gloss)}</span>`;
            if (s.example) {
              const ex = document.createElement("div");
              ex.className = "diff-issue-msg";
              ex.textContent = `"${s.example}"`;
              item.appendChild(ex);
            }
            list.appendChild(item);
          }
          if (structured.length > 6) {
            const more = document.createElement("div");
            more.className = "diff-issue-msg";
            more.textContent = `...and ${structured.length - 6} more senses`;
            list.appendChild(more);
          }
        } else {
          const senses = this.splitDefinitions(entry.definition);
          for (const s of senses.slice(0, 6)) {
            const item = document.createElement("div");
            item.className = "dict-sense";
            item.textContent = s;
            list.appendChild(item);
          }
          if (senses.length > 6) {
            const more = document.createElement("div");
            more.className = "diff-issue-msg";
            more.textContent = `...and ${senses.length - 6} more senses`;
            list.appendChild(more);
          }
        }

        const metaParts: string[] = [];
        if (entry.synonyms) metaParts.push(`Syn: ${entry.synonyms}`);
        if (entry.antonyms) metaParts.push(`Ant: ${entry.antonyms}`);
        if (entry.etymology) metaParts.push(`Origin: ${entry.etymology}`);
        if (metaParts.length > 0) {
          const meta = document.createElement("div");
          meta.className = "diff-issue-msg";
          meta.textContent = metaParts.join(" · ");
          list.appendChild(meta);
        }
        preview.appendChild(list);
        return;
      }

      if (sortedIssues.length === 0) {
        const cleanDiv = document.createElement("div");
        cleanDiv.style.display = "inline-flex";
        cleanDiv.style.alignItems = "center";
        cleanDiv.style.gap = "5px";
        cleanDiv.appendChild(document.createTextNode("No spelling or grammar issues found"));
        cleanDiv.appendChild(Icons.check(12));
        const snippet = document.createElement("div");
        snippet.className = "diff-issue-msg";
        snippet.textContent = report.original;
        preview.appendChild(cleanDiv);
        preview.appendChild(snippet);
        return;
      }

      if (sortedIssues.length > 0) {
        const chars = Array.from(report.original);
        let cursor = 0;
        sortedIssues.forEach((issue: LexicalIssue, idx: number) => {
          if (issue.start > cursor) {
            preview.appendChild(document.createTextNode(chars.slice(cursor, issue.start).join("")));
          }
          const token = document.createElement("span");
          token.className = enabled[idx] ? "diff-fix-token" : "diff-fix-token skipped";
          token.title = enabled[idx] ? "Click to skip this fix" : "Click to include this fix";
          token.onclick = () => {
            enabled[idx] = !enabled[idx];
            renderDiffContent();
          };

          if (enabled[idx]) {
            const oldSpan = document.createElement("span");
            oldSpan.className = "diff-old";
            oldSpan.textContent = issue.original;
            const newSpan = document.createElement("span");
            newSpan.className = "diff-new";
            newSpan.textContent = selectedText[idx];
            token.appendChild(oldSpan);
            token.appendChild(newSpan);
          } else {
            token.textContent = issue.original;
          }
          preview.appendChild(token);
          cursor = issue.end;

          if (sortedIssues.length > 1 || hasAlternatives) {
            const chip = document.createElement("label");
            chip.className = enabled[idx] ? "diff-fix-chip" : "diff-fix-chip skipped";
            const cb = document.createElement("input");
            cb.type = "checkbox";
            cb.checked = enabled[idx];
            cb.onchange = () => {
              enabled[idx] = cb.checked;
              renderDiffContent();
            };
            const txt = document.createElement("span");
            txt.textContent = `${issue.original} → ${selectedText[idx]}`;
            chip.appendChild(cb);
            chip.appendChild(txt);

            if (/^[a-zA-Z-]{2,48}$/.test(issue.original.trim())) {
              const addBtn = document.createElement("button");
              addBtn.className = "gremlin-btn";
              addBtn.style.padding = "1px 4px";
              addBtn.style.fontSize = "10px";
              addBtn.textContent = "+Dict";
              addBtn.title = `Add '${issue.original.trim()}' to user dictionary`;
              addBtn.onclick = async (ev) => {
                ev.preventDefault();
                ev.stopPropagation();
                try {
                  await this.handlers.onAddWord(issue.original.trim());
                  enabled[idx] = false;
                  renderDiffContent();
                } catch (err) {
                  this.showAlert("Dictionary Update Failed", String(err));
                }
              };
              chip.appendChild(addBtn);
            }

            const alts = issue.alternatives ?? [];
            if (alts.length > 1) {
              const altRow = document.createElement("div");
              altRow.className = "diff-alt-row";
              for (const alt of alts.slice(0, 4)) {
                const pill = document.createElement("button");
                pill.type = "button";
                pill.className =
                  alt === selectedText[idx] ? "diff-alt-pill active" : "diff-alt-pill";
                pill.textContent = alt;
                pill.onclick = (ev) => {
                  ev.preventDefault();
                  ev.stopPropagation();
                  selectedText[idx] = alt;
                  enabled[idx] = true;
                  renderDiffContent();
                };
                altRow.appendChild(pill);
              }
              chip.appendChild(altRow);
            }
            chipList.appendChild(chip);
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
            ? sortedIssues[0].message
            : `Click any fix above or uncheck chips below (${selectedCount}/${sortedIssues.length} selected)`;
        preview.appendChild(msgDiv);

        acceptBtn.textContent =
          selectedCount === 0
            ? "Keep Original"
            : sortedIssues.length === 1
              ? "Accept Fix"
              : `Apply Selected (${selectedCount})`;
        acceptBtn.disabled = false;
      }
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

      if (sortedIssues.length === 1) {
        const firstWord = sortedIssues[0]?.original.trim() ?? "";
        if (/^[a-zA-Z-]{2,48}$/.test(firstWord)) {
          const dictBtn = document.createElement("button");
          dictBtn.className = "gremlin-btn";
          dictBtn.textContent = "+ Dict";
          dictBtn.onclick = async () => {
            try {
              await this.handlers.onAddWord(firstWord);
              this.hide();
            } catch (err) {
              this.showAlert("Dictionary Update Failed", String(err));
            }
          };
          actions.appendChild(dictBtn);
        }
      }
    }

    this.speakBtnEl = null;
    if (this.handlers.onSpeak) {
      const speakBtn = document.createElement("button");
      speakBtn.className = "gremlin-btn";
      const isPlaying = this.activeSpeakId === "bubble";
      speakBtn.style.display = "inline-flex";
      speakBtn.style.alignItems = "center";
      speakBtn.appendChild(isPlaying ? Icons.stop(10) : Icons.volume(12));
      speakBtn.title = isPlaying
        ? "Click to stop speaking"
        : "Speak aloud via local Pocket TTS";
      speakBtn.onclick = () => {
        const spokenText = report.dict_entry
          ? `${report.dict_entry.word}. ${this.splitDefinitions(report.dict_entry.definition)[0] ?? ""}`
          : buildSelectedText();
        if (!spokenText.trim() || !this.handlers.onSpeak) return;
        fireAndLog(this.handlers.onSpeak(spokenText, "bubble"), "bubble.onSpeak");
      };
      this.speakBtnEl = speakBtn;
      actions.appendChild(speakBtn);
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
      if (ev.button !== 0) return;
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
    return raw
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;");
  }
}
