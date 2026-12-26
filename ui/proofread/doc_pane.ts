/*
######################################################
||                                                  ||
||  File:       doc_pane.ts                         ||
||  Abstract:   Proofread document editor pane.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Left-pane document view (Edit / Diff / Preview), clickable line-number gutter, and Read Aloud control. */

import { Icons } from "../icons";
import { ScopedTimer } from "../lifecycle";
import {
  type BlockOverride,
  type DocPaneMode,
  encodeUtf8,
  type IssueDecision,
  type ParagraphBlock,
  type ProofreadIssue,
  sliceUtf8Bytes,
} from "./types";

export interface DocPaneHandlers {
  onModeChange: (mode: DocPaneMode) => void;
  onEditCommit: (nextText: string) => void;
  onSelectIssue: (issueId: number) => void;
  onToggleBlockOverride: (blockId: number, override: BlockOverride | null) => void;
  onToggleReadAloud: () => void;
  onSelectReadStartLine: (line: number) => void;
}

export interface DocPaneRenderState {
  mode: DocPaneMode;
  text: string;
  blocks: readonly ParagraphBlock[];
  issues: readonly ProofreadIssue[];
  decisions: ReadonlyMap<number, IssueDecision>;
  activeIssueId: number | null;
  readingAloud: boolean;
  readStartLine: number;
}

interface ByteLine {
  lineNum: number;
  startByte: number;
  endByte: number;
}

function parseCssPx(value: string, fallback = 0): number {
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) ? parsed : fallback;
}

function countNewlinesBefore(bytes: Uint8Array, limit: number): number {
  let count = 0;
  const end = Math.min(limit, bytes.length);
  for (let i = 0; i < end; i++) {
    if (bytes[i] === 0x0a) {
      count += 1;
    }
  }
  return count;
}

function splitRangeIntoLines(bytes: Uint8Array, startByte: number, endByte: number): ByteLine[] {
  const safeStart = Math.max(0, Math.min(startByte, bytes.length));
  const safeEnd = Math.max(safeStart, Math.min(endByte, bytes.length));
  let lineNum = 1 + countNewlinesBefore(bytes, safeStart);
  const lines: ByteLine[] = [];
  let lineStart = safeStart;

  for (let i = safeStart; i < safeEnd; i++) {
    if (bytes[i] === 0x0a) {
      const contentEnd = i > lineStart && bytes[i - 1] === 0x0d ? i - 1 : i;
      lines.push({ lineNum, startByte: lineStart, endByte: contentEnd });
      lineNum += 1;
      lineStart = i + 1;
    }
  }
  if (lineStart <= safeEnd) {
    const contentEnd = safeEnd > lineStart && bytes[safeEnd - 1] === 0x0d ? safeEnd - 1 : safeEnd;
    lines.push({ lineNum, startByte: lineStart, endByte: contentEnd });
  }
  return lines;
}

export class DocPane {
  public readonly el: HTMLDivElement;
  private modeButtons: Record<DocPaneMode, HTMLButtonElement>;
  private ttsFromChip: HTMLButtonElement;
  private readAloudBtn: HTMLButtonElement;
  private bodyEl: HTMLDivElement;
  private editWrapEl: HTMLDivElement;
  private editGutterEl: HTMLDivElement;
  private editorEl: HTMLTextAreaElement;
  private measureMirrorEl: HTMLDivElement;
  private editorResizeObserver: ResizeObserver | null = null;
  private currentMode: DocPaneMode = "diff";
  private currentReadStartLine = 1;
  private editDirty = false;
  private readonly editDebounceTimer = new ScopedTimer();
  private handlers: DocPaneHandlers;

  constructor(handlers: DocPaneHandlers) {
    this.handlers = handlers;
    this.el = document.createElement("div");
    this.el.className = "wg-pr-doc-pane";

    const bar = document.createElement("div");
    bar.className = "wg-pr-pane-bar";

    const modeGroup = document.createElement("div");
    modeGroup.className = "wg-pr-mode-group";
    const mkMode = (mode: DocPaneMode, label: string, shortcut: string): HTMLButtonElement => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "wg-btn wg-btn-chip";
      btn.textContent = label;
      btn.title = `${label} mode (${shortcut})`;
      btn.onclick = () => this.switchMode(mode);
      modeGroup.appendChild(btn);
      return btn;
    };

    this.modeButtons = {
      edit: mkMode("edit", "Edit", "Ctrl+1"),
      diff: mkMode("diff", "Diff", "Ctrl+2"),
      preview: mkMode("preview", "Preview", "Ctrl+3"),
    };

    const readGroup = document.createElement("div");
    readGroup.className = "wg-pr-toolbar-group";

    this.ttsFromChip = document.createElement("button");
    this.ttsFromChip.type = "button";
    this.ttsFromChip.className = "wg-btn wg-btn-chip wg-pr-tts-from hidden";
    this.ttsFromChip.title = "Click to reset Read Aloud start back to line 1";
    this.ttsFromChip.onclick = () => this.handlers.onSelectReadStartLine(1);

    this.readAloudBtn = document.createElement("button");
    this.readAloudBtn.type = "button";
    this.readAloudBtn.className = "wg-btn wg-btn-ghost";
    this.readAloudBtn.title =
      "Read prose aloud via Pocket TTS (reads highlighted selection, or from the selected line number)";
    this.readAloudBtn.onclick = () => this.handlers.onToggleReadAloud();

    readGroup.appendChild(this.ttsFromChip);
    readGroup.appendChild(this.readAloudBtn);
    bar.appendChild(modeGroup);
    bar.appendChild(readGroup);
    this.el.appendChild(bar);

    this.bodyEl = document.createElement("div");
    this.bodyEl.className = "wg-pr-doc-body";
    this.el.appendChild(this.bodyEl);

    this.editWrapEl = document.createElement("div");
    this.editWrapEl.className = "wg-pr-edit-wrap";

    this.editGutterEl = document.createElement("div");
    this.editGutterEl.className = "wg-pr-edit-gutter";

    this.editorEl = document.createElement("textarea");
    this.editorEl.className = "wg-pr-editor";
    this.editorEl.spellcheck = false;
    this.editorEl.placeholder = "Paste or type text here, or drop a UTF-8 .md / .txt file...";
    this.editorEl.addEventListener("input", () => {
      this.editDirty = true;
      this.renderEditGutter(this.editorEl.value, this.currentReadStartLine);
    });
    this.editorEl.addEventListener("scroll", () => {
      this.editGutterEl.scrollTop = this.editorEl.scrollTop;
    });

    this.measureMirrorEl = document.createElement("div");
    this.measureMirrorEl.className = "wg-pr-editor-mirror";
    this.measureMirrorEl.setAttribute("aria-hidden", "true");

    this.editWrapEl.append(this.editGutterEl, this.editorEl, this.measureMirrorEl);

    if (typeof ResizeObserver !== "undefined") {
      this.editorResizeObserver = new ResizeObserver(() => {
        if (this.currentMode === "edit") {
          this.renderEditGutter(this.editorEl.value, this.currentReadStartLine);
        }
      });
      this.editorResizeObserver.observe(this.editorEl);
    }
  }

  public dispose(): void {
    this.clearEditDebounce();
    this.editorResizeObserver?.disconnect();
    this.editorResizeObserver = null;
  }

  public getSelectedText(): string {
    if (this.currentMode === "edit") {
      const start = this.editorEl.selectionStart;
      const end = this.editorEl.selectionEnd;
      if (end > start) {
        return this.editorEl.value.slice(start, end).trim();
      }
      return "";
    }
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) {
      return "";
    }
    const anchor = sel.anchorNode;
    if (anchor && this.bodyEl.contains(anchor)) {
      return sel.toString().trim();
    }
    return "";
  }

  private clearEditDebounce(): void {
    this.editDebounceTimer.clear();
  }

  public clearPendingEdit(): void {
    this.clearEditDebounce();
    this.editDirty = false;
    this.editorEl.value = "";
  }

  public switchMode(nextMode: DocPaneMode): void {
    const leavingEditWithChanges =
      this.currentMode === "edit" && nextMode !== "edit" && this.editDirty;
    this.handlers.onModeChange(nextMode);
    if (leavingEditWithChanges) {
      this.editDirty = false;
      const nextText = this.editorEl.value;
      this.editDebounceTimer.schedule(500, () => {
        if (this.currentMode !== "edit") {
          this.handlers.onEditCommit(nextText);
        }
      });
    }
  }

  public flushPendingEdit(): string | null {
    if (this.currentMode === "edit" && this.editDirty) {
      this.clearEditDebounce();
      this.editDirty = false;
      return this.editorEl.value;
    }
    return null;
  }

  public render(state: DocPaneRenderState): void {
    this.currentMode = state.mode;
    this.currentReadStartLine = state.readStartLine;
    for (const key of ["edit", "diff", "preview"] as const) {
      this.modeButtons[key].classList.toggle("active", state.mode === key);
    }

    if (state.readStartLine > 1) {
      this.ttsFromChip.textContent = `From L${state.readStartLine} ×`;
      this.ttsFromChip.classList.remove("hidden");
    } else {
      this.ttsFromChip.classList.add("hidden");
    }

    this.readAloudBtn.innerHTML = "";
    this.readAloudBtn.appendChild(state.readingAloud ? Icons.stop(10) : Icons.volume(12));
    this.readAloudBtn.appendChild(
      document.createTextNode(state.readingAloud ? "Stop Reading" : "Read Aloud"),
    );
    this.readAloudBtn.classList.toggle("wg-btn-primary", state.readingAloud);
    this.readAloudBtn.classList.toggle("wg-btn-ghost", !state.readingAloud);

    this.bodyEl.innerHTML = "";
    if (state.mode === "edit") {
      if (this.editorEl.value !== state.text && !this.editDirty) {
        this.editorEl.value = state.text;
      }
      this.bodyEl.appendChild(this.editWrapEl);
      this.renderEditGutter(this.editorEl.value, state.readStartLine);
      requestAnimationFrame(() => {
        if (this.currentMode === "edit") {
          this.renderEditGutter(this.editorEl.value, this.currentReadStartLine);
        }
      });
      return;
    }

    if (state.text.trim() === "") {
      const empty = document.createElement("div");
      empty.className = "wg-pr-empty";
      empty.textContent =
        "No document loaded yet. Paste text (Ctrl+V), click Open, or drop a UTF-8 file here.";
      this.bodyEl.appendChild(empty);
      return;
    }

    if (state.mode === "preview") {
      this.renderPreview(state);
      return;
    }

    this.renderDiff(state);
  }

  private buildGutterButton(lineNum: number, readStartLine: number): HTMLButtonElement {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = lineNum === readStartLine ? "wg-pr-gutter tts-start" : "wg-pr-gutter";
    btn.textContent = String(lineNum);
    btn.title =
      lineNum === readStartLine && readStartLine > 1
        ? `Read Aloud starts at line ${lineNum} (click to reset to line 1)`
        : `Start Read Aloud from line ${lineNum}`;
    btn.onclick = () => {
      const next = lineNum === readStartLine ? 1 : lineNum;
      this.handlers.onSelectReadStartLine(next);
    };
    return btn;
  }

  private renderEditGutter(text: string, readStartLine: number): void {
    const lines = text.split("\n");
    const style = window.getComputedStyle(this.editorEl);
    const padLeft = parseCssPx(style.paddingLeft);
    const padRight = parseCssPx(style.paddingRight);
    const padTop = parseCssPx(style.paddingTop);
    const padBottom = parseCssPx(style.paddingBottom);
    const borderTop = parseCssPx(style.borderTopWidth);
    const borderBottom = parseCssPx(style.borderBottomWidth);
    const contentWidth = Math.max(40, this.editorEl.clientWidth - padLeft - padRight);
    const lineHeightPx = parseCssPx(style.lineHeight, 20.15);

    this.editGutterEl.style.paddingTop = `${padTop + borderTop}px`;
    this.editGutterEl.style.paddingBottom = `${padBottom + borderBottom}px`;
    this.measureMirrorEl.style.width = `${contentWidth}px`;
    this.measureMirrorEl.style.fontFamily = style.fontFamily;
    this.measureMirrorEl.style.fontSize = style.fontSize;
    this.measureMirrorEl.style.fontWeight = style.fontWeight;
    this.measureMirrorEl.style.lineHeight = style.lineHeight;
    this.measureMirrorEl.style.letterSpacing = style.letterSpacing;
    this.measureMirrorEl.style.wordSpacing = style.wordSpacing;
    this.measureMirrorEl.style.tabSize = style.tabSize;
    this.measureMirrorEl.style.wordBreak = style.wordBreak;
    this.measureMirrorEl.style.overflowWrap = style.overflowWrap;

    this.editGutterEl.innerHTML = "";
    const count = Math.max(1, lines.length);
    for (let i = 0; i < count; i++) {
      const rawLine = lines[i] ?? "";
      this.measureMirrorEl.textContent = rawLine.length > 0 ? rawLine : "\u00a0";
      const measuredH = this.measureMirrorEl.getBoundingClientRect().height;
      const rowH = measuredH > 0 ? Math.max(lineHeightPx, measuredH) : lineHeightPx;
      const btn = this.buildGutterButton(i + 1, readStartLine);
      btn.style.height = `${rowH}px`;
      btn.style.minHeight = "0";
      btn.style.lineHeight = `${lineHeightPx}px`;
      this.editGutterEl.appendChild(btn);
    }
    this.editGutterEl.scrollTop = this.editorEl.scrollTop;
  }

  private renderPreviewLine(
    line: ByteLine,
    bytes: Uint8Array,
    accepted: ReadonlyArray<{ issue: ProofreadIssue; decision: IssueDecision }>,
    readStartLine: number,
  ): HTMLDivElement {
    const row = document.createElement("div");
    row.className = "wg-pr-line";
    row.appendChild(this.buildGutterButton(line.lineNum, readStartLine));

    const content = document.createElement("div");
    content.className = "wg-pr-line-content";
    let cursor = line.startByte;

    for (const { issue, decision } of accepted) {
      if (issue.end_byte <= line.startByte || issue.start_byte >= line.endByte) {
        continue;
      }
      const spanStart = Math.max(issue.start_byte, line.startByte);
      const spanEnd = Math.min(issue.end_byte, line.endByte);
      if (spanStart < cursor) {
        continue;
      }
      if (spanStart > cursor) {
        content.appendChild(document.createTextNode(sliceUtf8Bytes(bytes, cursor, spanStart)));
      }
      const span = document.createElement("span");
      span.className = "wg-pr-preview-applied";
      span.textContent = decision.replacement;
      span.title = `Applied: "${issue.original}" -> "${decision.replacement}" (click to select or undo)`;
      span.setAttribute("role", "button");
      span.tabIndex = 0;
      span.onclick = () => this.handlers.onSelectIssue(issue.id);
      span.onkeydown = (ev) => {
        if (ev.key === "Enter" || ev.key === " ") {
          ev.preventDefault();
          this.handlers.onSelectIssue(issue.id);
        }
      };
      content.appendChild(span);
      cursor = spanEnd;
    }

    if (cursor < line.endByte) {
      content.appendChild(document.createTextNode(sliceUtf8Bytes(bytes, cursor, line.endByte)));
    } else if (line.startByte === line.endByte) {
      content.appendChild(document.createTextNode("\u00a0"));
    }
    row.appendChild(content);
    return row;
  }

  private renderPreview(state: DocPaneRenderState): void {
    const bytes = encodeUtf8(state.text);
    const pre = document.createElement("div");
    pre.className = "wg-pr-preview";

    const accepted = state.issues
      .map((issue) => ({ issue, decision: state.decisions.get(issue.id) }))
      .filter(
        (entry): entry is { issue: ProofreadIssue; decision: IssueDecision } =>
          entry.decision?.status === "accepted",
      )
      .sort((a, b) => a.issue.start_byte - b.issue.start_byte);

    for (const line of splitRangeIntoLines(bytes, 0, bytes.length)) {
      pre.appendChild(this.renderPreviewLine(line, bytes, accepted, state.readStartLine));
    }
    this.bodyEl.appendChild(pre);
  }

  private renderDiff(state: DocPaneRenderState): void {
    const bytes = encodeUtf8(state.text);
    const container = document.createElement("div");
    container.className = "wg-pr-diff-list";

    const issuesByBlock = new Map<number, ProofreadIssue[]>();
    for (const issue of state.issues) {
      const list = issuesByBlock.get(issue.block_id) ?? [];
      list.push(issue);
      issuesByBlock.set(issue.block_id, list);
    }

    for (const block of state.blocks) {
      const blockEl =
        block.kind === "code"
          ? this.renderCodeBlock(block, bytes, state.readStartLine)
          : this.renderProseBlock(block, bytes, issuesByBlock.get(block.id) ?? [], state);
      container.appendChild(blockEl);
    }

    this.bodyEl.appendChild(container);
    const activeEl = container.querySelector(".wg-pr-issue-span.active");
    if (activeEl instanceof HTMLElement) {
      activeEl.scrollIntoView({ block: "nearest", behavior: "smooth" });
    }
  }

  private renderCodeBlock(
    block: ParagraphBlock,
    bytes: Uint8Array,
    readStartLine: number,
  ): HTMLDivElement {
    const blockEl = document.createElement("div");
    blockEl.className = "wg-pr-block wg-pr-block-code";

    const head = document.createElement("div");
    head.className = "wg-pr-code-header";
    const tag = document.createElement("span");
    tag.className = "wg-busy-inline";
    tag.appendChild(Icons.codeBlock(11));
    tag.appendChild(
      document.createTextNode(`code (${Math.round(block.prose_score * 100)}% prose)`),
    );
    const toggleBtn = document.createElement("button");
    toggleBtn.type = "button";
    toggleBtn.className = "wg-btn wg-btn-chip";
    toggleBtn.textContent = "Check Block";
    toggleBtn.title = "Force prose inspection on this block";
    toggleBtn.onclick = () => this.handlers.onToggleBlockOverride(block.id, "force_prose");
    head.appendChild(tag);
    head.appendChild(toggleBtn);
    blockEl.appendChild(head);

    const codeBody = document.createElement("div");
    codeBody.className = "wg-pr-code-body";
    const lines = splitRangeIntoLines(bytes, block.start_byte, block.end_byte);
    for (const line of lines) {
      const row = document.createElement("div");
      row.className = "wg-pr-line";
      row.appendChild(this.buildGutterButton(line.lineNum, readStartLine));
      const content = document.createElement("div");
      content.className = "wg-pr-line-content";
      content.textContent =
        line.startByte < line.endByte
          ? sliceUtf8Bytes(bytes, line.startByte, line.endByte)
          : "\u00a0";
      row.appendChild(content);
      codeBody.appendChild(row);
    }
    blockEl.appendChild(codeBody);
    return blockEl;
  }

  private renderProseLine(
    line: ByteLine,
    bytes: Uint8Array,
    sorted: readonly ProofreadIssue[],
    state: DocPaneRenderState,
  ): HTMLDivElement {
    const row = document.createElement("div");
    row.className = "wg-pr-line";
    row.appendChild(this.buildGutterButton(line.lineNum, state.readStartLine));

    const content = document.createElement("div");
    content.className = "wg-pr-line-content";
    let cursor = line.startByte;

    for (const issue of sorted) {
      if (issue.end_byte <= line.startByte || issue.start_byte >= line.endByte) {
        continue;
      }
      const spanStart = Math.max(issue.start_byte, line.startByte);
      const spanEnd = Math.min(issue.end_byte, line.endByte);
      if (spanStart < cursor) {
        continue;
      }
      if (spanStart > cursor) {
        content.appendChild(document.createTextNode(sliceUtf8Bytes(bytes, cursor, spanStart)));
      }
      content.appendChild(this.renderIssueSpan(issue, state));
      cursor = spanEnd;
    }

    if (cursor < line.endByte) {
      content.appendChild(document.createTextNode(sliceUtf8Bytes(bytes, cursor, line.endByte)));
    } else if (line.startByte === line.endByte) {
      content.appendChild(document.createTextNode("\u00a0"));
    }
    row.appendChild(content);
    return row;
  }

  private renderProseBlock(
    block: ParagraphBlock,
    bytes: Uint8Array,
    rawIssues: readonly ProofreadIssue[],
    state: DocPaneRenderState,
  ): HTMLDivElement {
    const blockEl = document.createElement("div");
    blockEl.className = `wg-pr-block wg-pr-block-${block.kind}`;

    if (block.manual_override === "force_prose") {
      const head = document.createElement("div");
      head.className = "wg-pr-code-header";
      const tag = document.createElement("span");
      tag.textContent = "Forced prose check";
      const resetBtn = document.createElement("button");
      resetBtn.type = "button";
      resetBtn.className = "wg-btn wg-btn-chip";
      resetBtn.textContent = "Skip as Code";
      resetBtn.onclick = () => this.handlers.onToggleBlockOverride(block.id, "force_code");
      head.appendChild(tag);
      head.appendChild(resetBtn);
      blockEl.appendChild(head);
    }

    const para = document.createElement("div");
    para.className = "wg-pr-prose-body";
    const sorted = [...rawIssues].sort((a, b) => a.start_byte - b.start_byte);
    for (const line of splitRangeIntoLines(bytes, block.start_byte, block.end_byte)) {
      para.appendChild(this.renderProseLine(line, bytes, sorted, state));
    }

    blockEl.appendChild(para);
    return blockEl;
  }

  private renderIssueSpan(issue: ProofreadIssue, state: DocPaneRenderState): HTMLSpanElement {
    const decision = state.decisions.get(issue.id);
    const span = document.createElement("span");
    span.className = "wg-pr-issue-span";
    if (state.activeIssueId === issue.id) {
      span.classList.add("active");
    }
    if (decision?.status === "accepted") {
      span.classList.add("accepted");
    } else if (decision?.status === "dismissed") {
      span.classList.add("dismissed");
    }
    span.title = issue.message;
    span.setAttribute("role", "button");
    span.tabIndex = 0;
    span.onclick = () => this.handlers.onSelectIssue(issue.id);
    span.onkeydown = (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        this.handlers.onSelectIssue(issue.id);
      }
    };

    if (decision?.status === "dismissed") {
      span.textContent = issue.original;
      return span;
    }

    if (decision?.status === "accepted") {
      const appliedEl = document.createElement("span");
      appliedEl.className = "diff-applied";
      appliedEl.textContent = decision.replacement;
      span.title = `Applied: "${issue.original}" -> "${decision.replacement}" (click to edit or undo)`;
      span.appendChild(appliedEl);
      return span;
    }

    const oldEl = document.createElement("span");
    oldEl.className = "diff-old";
    oldEl.textContent = issue.original;
    const newEl = document.createElement("span");
    newEl.className = "diff-new";
    newEl.textContent = decision?.replacement ?? issue.suggestion;
    span.appendChild(oldEl);
    span.appendChild(newEl);
    return span;
  }
}
