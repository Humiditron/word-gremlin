/*
######################################################
||                                                  ||
||  File:       proofread_widget.ts                 ||
||  Abstract:   Proofread Review dialog widget.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Standalone Proofread Review Dialog widget (`widget=proofread`). */

import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import { DisposableBag, LatestRequestGate } from "../lifecycle";
import type { MainEvent, PanelsAction } from "../types";
import type { PanelWidget, WindowHostContext } from "../windowing/widget";
import { DocPane } from "./doc_pane";
import { bindProofreadKeyboard } from "./keyboard";
import { type CategoryFilter, TriagePane } from "./triage_pane";
import {
  applyUtf8BytePatches,
  type BlockOverride,
  type BytePatch,
  type DecisionDownloadProgress,
  type DocPaneMode,
  encodeUtf8,
  type IssueDecision,
  type OrphanResolution,
  type Pass2ChunkEvent,
  type ProofreadConfig,
  type ProofreadIssue,
  type ProofreadLaunchPayload,
  type ProofreadPass1Response,
  type ProofreadReport,
  type SmartRankUpdate,
  sliceUtf8Bytes,
  type WgbOrphan,
} from "./types";

const MAX_UNDO_STATES = 256;

interface UndoSnapshot {
  decisions: Map<number, IssueDecision>;
  activeIssueId: number | null;
}

export class ProofreadWidget implements PanelWidget {
  public readonly id = "proofread";
  public readonly defaultTitle = "Word Gremlin — Proofread Review";
  public readonly displayTitle = "Proofread Review";
  public readonly icon = (): SVGSVGElement => Icons.proofread(13);

  private ctx: WindowHostContext | null = null;
  private bag = new DisposableBag();
  private keyAbort: AbortController | null = null;

  private rootEl: HTMLDivElement = document.createElement("div");
  private sourceBadgeEl: HTMLSpanElement = document.createElement("span");
  private telemetryEl: HTMLSpanElement = document.createElement("span");
  private smartBadgeEl: HTMLButtonElement = document.createElement("button");
  private deepPassBtn: HTMLButtonElement = document.createElement("button");
  private progressWrapEl: HTMLDivElement = document.createElement("div");
  private progressFillEl: HTMLDivElement = document.createElement("div");
  private progressLabelEl: HTMLSpanElement = document.createElement("span");
  private recoveryBannerEl: HTMLDivElement = document.createElement("div");
  private errorBannerEl: HTMLDivElement = document.createElement("div");
  private footerLeftEl: HTMLDivElement = document.createElement("div");
  private wgbBadgeEl: HTMLSpanElement = document.createElement("span");
  private saveAsBtn: HTMLButtonElement = document.createElement("button");
  private magicFixBtn: HTMLButtonElement = document.createElement("button");
  private applyBtn: HTMLButtonElement = document.createElement("button");
  private guardModalEl: HTMLDivElement = document.createElement("div");
  private fileInputEl: HTMLInputElement = document.createElement("input");

  private docPane: DocPane | null = null;
  private triagePane: TriagePane | null = null;

  private source = "empty";
  private filePath: string | null = null;
  private text = "";
  private mode: DocPaneMode = "diff";
  private report: ProofreadReport | null = null;
  private overrides = new Map<number, BlockOverride>();
  private decisions = new Map<number, IssueDecision>();
  private undoStack: UndoSnapshot[] = [];
  private activeIssueId: number | null = null;
  private filterCategory: CategoryFilter = "all";
  private searchQuery = "";
  private wgbStaged = false;
  private orphans: WgbOrphan[] = [];

  private readonly pass1Gate = new LatestRequestGate();
  private pass1Running = false;
  private smartRankingRunning = false;
  private smartTogglePending = false;
  private smartToggleStatusLabel: string | null = null;
  private smartRankSummary: {
    evaluated: number;
    reranked: number;
    elapsedMs: number;
    error: string | null;
  } | null = null;
  private pass2Running = false;
  private smartFixingIssueId: number | null = null;
  private readingAloud = false;
  private readStartLine = 1;
  private config: ProofreadConfig | null = null;
  private pendingGuardAction: (() => Promise<void> | void) | null = null;

  public async mount(container: HTMLElement, ctx: WindowHostContext): Promise<void> {
    this.ctx = ctx;
    this.rootEl = this.buildLayout();
    container.appendChild(this.rootEl);

    this.keyAbort = new AbortController();
    bindProofreadKeyboard(
      {
        onNextIssue: () => this.stepActiveIssue(1),
        onPrevIssue: () => this.stepActiveIssue(-1),
        onAcceptActive: () => {
          if (this.activeIssueId !== null) {
            this.acceptIssue(this.activeIssueId);
          }
        },
        onDismissActive: () => {
          if (this.activeIssueId !== null) {
            this.dismissIssue(this.activeIssueId);
          }
        },
        onPickAlt: (idx) => this.pickAlternativeByIndex(idx),
        onFocusCustomWriteIn: () => this.triagePane?.focusCustomWriteIn(),
        onUndo: () => this.undo(),
        onSwitchMode: (m) => this.docPane?.switchMode(m),
        onApplyPrimary: () => void this.applyPrimary(),
        onCancelOrClose: () => void this.requestClose(),
      },
      this.keyAbort.signal,
    );

    this.bindDragAndDrop();
    await this.bindBackendEvents();
    await this.loadInitialState();
  }

  public onCloseRequested(): boolean {
    if (!this.hasDirtyDecisions()) {
      return true;
    }
    this.pendingGuardAction = async () => {
      await this.ctx?.close();
    };
    this.guardModalEl.classList.remove("hidden");
    return false;
  }

  public async dispose(): Promise<void> {
    this.keyAbort?.abort();
    this.keyAbort = null;
    this.docPane?.dispose();
    this.docPane = null;
    this.triagePane = null;
    this.bag.dispose();
    if (this.readingAloud) {
      this.stopReadAloud();
    }
    try {
      await invoke("proofread_close_session");
    } catch (err) {
      logIpcError("proofread_close_session", err);
    }
    this.rootEl.remove();
  }

  private buildLayout(): HTMLDivElement {
    const root = document.createElement("div");
    root.className = "wg-proofread-root";
    root.appendChild(this.buildToolbar());
    root.appendChild(this.buildProgressBar());

    this.recoveryBannerEl = document.createElement("div");
    this.recoveryBannerEl.className = "wg-pr-banner hidden";
    this.recoveryBannerEl.setAttribute("role", "status");
    this.recoveryBannerEl.setAttribute("aria-live", "polite");
    root.appendChild(this.recoveryBannerEl);

    this.errorBannerEl = document.createElement("div");
    this.errorBannerEl.className = "wg-pr-banner wg-pr-banner-error hidden";
    this.errorBannerEl.setAttribute("role", "alert");
    root.appendChild(this.errorBannerEl);

    root.appendChild(this.buildSplitPanes());
    root.appendChild(this.buildFooter());

    this.guardModalEl = this.buildUnsavedGuardModal();
    root.appendChild(this.guardModalEl);
    return root;
  }

  private buildToolbar(): HTMLDivElement {
    const toolbar = document.createElement("div");
    toolbar.className = "wg-pr-toolbar";

    const tbLeft = document.createElement("div");
    tbLeft.className = "wg-pr-toolbar-group";

    this.sourceBadgeEl = document.createElement("span");
    this.sourceBadgeEl.className = "wg-pr-badge";
    this.sourceBadgeEl.textContent = "Empty";

    this.fileInputEl = document.createElement("input");
    this.fileInputEl.type = "file";
    this.fileInputEl.accept =
      ".txt,.md,.markdown,.rst,.tex,.json,.toml,.yaml,.yml,.html,.csv,text/*";
    this.fileInputEl.className = "hidden";
    this.fileInputEl.onchange = () => {
      const file = this.fileInputEl.files?.[0];
      if (file) {
        void this.openBrowserFile(file);
      }
      this.fileInputEl.value = "";
    };

    const makeActionBtn = (
      icon: SVGSVGElement,
      label: string,
      title: string,
      onClick: () => void,
    ): HTMLButtonElement => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "wg-btn wg-btn-ghost";
      btn.appendChild(icon);
      btn.appendChild(document.createTextNode(label));
      btn.title = title;
      btn.onclick = onClick;
      return btn;
    };

    this.telemetryEl = document.createElement("span");
    this.telemetryEl.className = "wg-pr-telemetry";
    this.telemetryEl.setAttribute("role", "status");
    this.telemetryEl.setAttribute("aria-live", "polite");
    this.telemetryEl.textContent = "Ready";

    tbLeft.append(
      this.sourceBadgeEl,
      makeActionBtn(
        Icons.fileOpen(12),
        "Open",
        "Open a UTF-8 text or Markdown file (stages .wgb backup)",
        () => void this.openNativeFile(),
      ),
      makeActionBtn(Icons.paste(12), "Paste", "Paste clipboard text into Proofread Review", () => {
        void this.pasteFromClipboard();
      }),
      makeActionBtn(
        Icons.refresh(12),
        "Re-check",
        "Reload settings and re-run Tier 1 + Smart Ranking on current text",
        () => void this.rerunPipeline(),
      ),
      makeActionBtn(Icons.trash(12), "Clear", "Clear the Proofread editor and reset metrics", () =>
        this.clearEditor(),
      ),
      this.telemetryEl,
      this.fileInputEl,
    );

    const tbRight = document.createElement("div");
    tbRight.className = "wg-pr-toolbar-group";

    this.smartBadgeEl = document.createElement("button");
    this.smartBadgeEl.type = "button";
    this.smartBadgeEl.className = "wb-pill-toggle";
    this.smartBadgeEl.onclick = () => void this.toggleSmartRanking();

    this.deepPassBtn = document.createElement("button");
    this.deepPassBtn.type = "button";
    this.deepPassBtn.className = "wg-btn";
    this.deepPassBtn.onclick = () => void this.togglePass2();

    tbRight.append(this.smartBadgeEl, this.deepPassBtn);
    toolbar.append(tbLeft, tbRight);
    return toolbar;
  }

  private buildProgressBar(): HTMLDivElement {
    this.progressWrapEl = document.createElement("div");
    this.progressWrapEl.className = "wg-progress wg-pr-progress hidden";
    const track = document.createElement("div");
    track.className = "wg-progress-track";
    this.progressFillEl = document.createElement("div");
    this.progressFillEl.className = "wg-progress-fill";
    track.appendChild(this.progressFillEl);
    this.progressLabelEl = document.createElement("span");
    this.progressLabelEl.className = "wg-progress-label";
    this.progressLabelEl.setAttribute("role", "status");
    this.progressLabelEl.setAttribute("aria-live", "polite");
    this.progressWrapEl.append(track, this.progressLabelEl);
    return this.progressWrapEl;
  }

  private buildSplitPanes(): HTMLDivElement {
    const split = document.createElement("div");
    split.className = "wg-pr-split";

    const docPane = new DocPane({
      onModeChange: (nextMode) => {
        this.mode = nextMode;
        this.render();
      },
      onEditCommit: (nextText) => {
        this.text = nextText;
        this.overrides.clear();
        if (this.mode !== "edit") {
          void this.runPass1();
        }
      },
      onSelectIssue: (issueId) => {
        this.activeIssueId = issueId;
        this.render();
      },
      onToggleBlockOverride: (blockId, override) => {
        if (override === null) {
          this.overrides.delete(blockId);
        } else {
          this.overrides.set(blockId, override);
        }
        if (this.mode !== "edit") {
          void this.runPass1();
        }
      },
      onToggleReadAloud: () => this.toggleReadAloud(),
      onSelectReadStartLine: (line) => {
        this.readStartLine = Math.max(1, line);
        this.render();
      },
    });

    const triagePane = new TriagePane({
      onSelectIssue: (issueId) => {
        this.activeIssueId = issueId;
        this.render();
      },
      onAcceptIssue: (issueId, replacement) => this.acceptIssue(issueId, replacement),
      onDismissIssue: (issueId) => this.dismissIssue(issueId),
      onRevertIssue: (issueId) => this.revertIssue(issueId),
      onSelectReplacement: (issueId, replacement) => this.selectReplacement(issueId, replacement),
      onAddWord: (word, issueId) => this.addUserWord(word, issueId),
      onSmartFixIssue: (issue) => this.runSmartFixForIssue(issue),
      onAcceptAll: () => this.acceptAllPending(),
      onResetAll: () => this.resetAllDecisions(),
      onUndo: () => this.undo(),
      onFilterChange: (cat, q) => {
        this.filterCategory = cat;
        this.searchQuery = q;
        this.render();
      },
    });

    this.docPane = docPane;
    this.triagePane = triagePane;
    split.append(docPane.el, triagePane.el);
    return split;
  }

  private buildFooter(): HTMLDivElement {
    const footer = document.createElement("div");
    footer.className = "wg-pr-footer";

    this.footerLeftEl = document.createElement("div");
    this.footerLeftEl.className = "wg-pr-footer-left";

    const footerRight = document.createElement("div");
    footerRight.className = "wg-pr-footer-right";

    this.wgbBadgeEl = document.createElement("span");
    this.wgbBadgeEl.className = "wg-pr-badge hidden";
    this.wgbBadgeEl.textContent = ".wgb staged";

    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "wg-btn wg-btn-ghost";
    cancelBtn.textContent = "Cancel";
    cancelBtn.onclick = () => void this.requestClose();

    this.saveAsBtn = document.createElement("button");
    this.saveAsBtn.type = "button";
    this.saveAsBtn.className = "wg-btn wg-btn-ghost";
    this.saveAsBtn.textContent = "Save As";
    this.saveAsBtn.title = "Save patched text to a chosen file";
    this.saveAsBtn.onclick = () => void this.saveAsNative();

    this.magicFixBtn = document.createElement("button");
    this.magicFixBtn.type = "button";
    this.magicFixBtn.className = "wg-btn";
    this.magicFixBtn.title = "Accept all pending suggestions and apply immediately";
    this.magicFixBtn.onclick = () => void this.magicFixAndApply();

    this.applyBtn = document.createElement("button");
    this.applyBtn.type = "button";
    this.applyBtn.className = "wg-btn wg-btn-primary";
    this.applyBtn.onclick = () => void this.applyPrimary();

    footerRight.append(this.wgbBadgeEl, cancelBtn, this.saveAsBtn, this.magicFixBtn, this.applyBtn);
    footer.append(this.footerLeftEl, footerRight);
    return footer;
  }

  private buildUnsavedGuardModal(): HTMLDivElement {
    const overlay = document.createElement("div");
    overlay.className = "about-overlay hidden";

    const card = document.createElement("div");
    card.className = "about-card wg-pr-guard-card";

    const title = document.createElement("strong");
    title.textContent = "Unapplied Proofread Changes";
    const desc = document.createElement("p");
    desc.textContent =
      "You have accepted edits that have not been applied yet. Apply them first or discard?";

    const btns = document.createElement("div");
    btns.className = "about-footer-actions";

    const applyFirstBtn = document.createElement("button");
    applyFirstBtn.type = "button";
    applyFirstBtn.className = "wg-btn wg-btn-primary";
    applyFirstBtn.textContent = "Apply First";
    applyFirstBtn.onclick = async () => {
      overlay.classList.add("hidden");
      const ok = await this.applyPrimary();
      if (ok && this.pendingGuardAction) {
        const next = this.pendingGuardAction;
        this.pendingGuardAction = null;
        await next();
      }
    };

    const discardBtn = document.createElement("button");
    discardBtn.type = "button";
    discardBtn.className = "wg-btn wg-btn-danger";
    discardBtn.textContent = "Discard";
    discardBtn.onclick = async () => {
      overlay.classList.add("hidden");
      this.decisions.clear();
      this.undoStack = [];
      const next = this.pendingGuardAction;
      this.pendingGuardAction = null;
      if (next) {
        await next();
      }
    };

    const cancelBtn = document.createElement("button");
    cancelBtn.type = "button";
    cancelBtn.className = "wg-btn wg-btn-ghost";
    cancelBtn.textContent = "Cancel";
    cancelBtn.onclick = () => {
      overlay.classList.add("hidden");
      this.pendingGuardAction = null;
    };

    btns.appendChild(applyFirstBtn);
    btns.appendChild(discardBtn);
    btns.appendChild(cancelBtn);
    card.appendChild(title);
    card.appendChild(desc);
    card.appendChild(btns);
    overlay.appendChild(card);
    return overlay;
  }

  private bindDragAndDrop(): void {
    this.bag.listen(this.rootEl, "dragover", (ev: DragEvent) => {
      ev.preventDefault();
      this.rootEl.classList.add("drag-hover");
    });
    this.bag.listen(this.rootEl, "dragleave", () => {
      this.rootEl.classList.remove("drag-hover");
    });
    this.bag.listen(this.rootEl, "drop", (ev: DragEvent) => {
      ev.preventDefault();
      this.rootEl.classList.remove("drag-hover");
      const file = ev.dataTransfer?.files?.[0];
      if (file) {
        void this.openBrowserFile(file);
      }
    });
  }

  private async bindBackendEvents(): Promise<void> {
    this.bag.add(
      await listen<ProofreadLaunchPayload>("proofread:launch", (ev) => {
        this.guardIfDirty(() => this.applyLaunchPayload(ev.payload));
      }),
    );

    try {
      this.bag.add(
        await getCurrentWindow().onDragDropEvent((ev) => {
          const p = ev.payload;
          if (p.type === "enter" || p.type === "over") {
            this.rootEl.classList.add("drag-hover");
          } else if (p.type === "leave") {
            this.rootEl.classList.remove("drag-hover");
          } else if (p.type === "drop") {
            this.rootEl.classList.remove("drag-hover");
            const droppedPath = p.paths[0];
            if (droppedPath !== undefined && droppedPath !== "") {
              void this.openNativePath(droppedPath);
            }
          }
        }),
      );
    } catch (err) {
      logIpcError("onDragDropEvent", err);
    }

    this.bag.add(
      await listen<MainEvent>("gremlin://main-event", (ev) => {
        if (ev.payload.type === "speak-state") {
          const next = ev.payload.id === "proofread";
          if (this.readingAloud !== next) {
            this.readingAloud = next;
            this.render();
          }
        }
      }),
    );

    this.bag.add(
      await listen<DecisionDownloadProgress>("proofread:model-download-progress", (ev) => {
        this.handleSmartDownloadProgress(ev.payload);
      }),
    );

    this.bag.add(
      await listen<SmartRankUpdate>("proofread:smart-rank-update", (ev) => {
        const u = ev.payload;
        if (u.total > 0) {
          const pct = Math.round((u.completed / u.total) * 100);
          this.showProgress(pct, `Smart Ranking (${u.stage}) ${u.completed}/${u.total}`);
        }
      }),
    );

    this.bag.add(
      await listen<Pass2ChunkEvent>("proofread:pass2-chunk", (ev) => {
        this.handlePass2Chunk(ev.payload);
      }),
    );
  }

  private handleSmartDownloadProgress(p: DecisionDownloadProgress): void {
    if (!this.smartTogglePending) {
      return;
    }
    if (p.stage === "verifying") {
      this.smartToggleStatusLabel = "Verifying Smart Rank...";
      this.showProgress(null, "Verifying Smart Rank checksums...");
    } else if (p.stage === "complete") {
      this.smartToggleStatusLabel = "Loading Smart Rank...";
      this.showProgress(null, "Loading Smart Rank worker...");
    } else {
      const pct = p.total_bytes > 0 ? Math.round(p.percent) : null;
      const pctSuffix = pct !== null ? ` (${pct}%)` : "";
      const target = p.file_name !== "" ? p.file_name : p.model_id;
      this.smartToggleStatusLabel =
        pct !== null ? `Downloading (${pct}%)...` : "Downloading Smart Rank...";
      this.showProgress(pct, `Downloading ${target}${pctSuffix}...`);
    }
    this.renderSmartRankBadge();
  }

  private handlePass2Chunk(chunk: Pass2ChunkEvent): void {
    if (chunk.issues.length > 0 && this.report) {
      this.mergePass2Issues(chunk.issues);
    }
    if (chunk.done) {
      this.pass2Running = false;
      this.hideProgress();
    } else if (chunk.total_chunks > 0) {
      const pct = Math.round((chunk.chunk_index / chunk.total_chunks) * 100);
      this.showProgress(pct, `Deep Pass (LLM): chunk ${chunk.chunk_index}/${chunk.total_chunks}`);
    }
    this.render();
  }

  private mergePass2Issues(incoming: Pass2ChunkEvent["issues"]): void {
    if (!this.report) {
      return;
    }
    let nextId = this.report.issues.reduce((max, i) => Math.max(max, i.id), -1) + 1;
    for (const p2 of incoming) {
      const blockId =
        this.report.blocks.find((b) => p2.start_byte >= b.start_byte && p2.end_byte <= b.end_byte)
          ?.id ?? 0;
      const preservedAlts = this.replaceOverlappingPass1Issues(
        p2.start_byte,
        p2.end_byte,
        p2.suggestion,
      );
      this.report.issues.push({
        id: nextId,
        block_id: blockId,
        start_byte: p2.start_byte,
        end_byte: p2.end_byte,
        original: p2.original,
        suggestion: p2.suggestion,
        alternatives: preservedAlts,
        category: p2.category,
        message: p2.message,
        origin: "pass2_llm",
        auth_tier: "suggest",
      });
      nextId += 1;
    }
    this.report.issues.sort((a, b) => a.start_byte - b.start_byte);
  }

  private replaceOverlappingPass1Issues(
    startByte: number,
    endByte: number,
    topSuggestion: string,
  ): string[] {
    if (!this.report) {
      return [topSuggestion];
    }
    const preservedAlts: string[] = [topSuggestion];
    const overlapIds = new Set<number>();
    for (const existing of this.report.issues) {
      if (existing.start_byte >= endByte || existing.end_byte <= startByte) {
        continue;
      }
      overlapIds.add(existing.id);
      this.decisions.delete(existing.id);
      for (const alt of existing.alternatives) {
        if (!preservedAlts.includes(alt)) {
          preservedAlts.push(alt);
        }
      }
    }
    if (overlapIds.size > 0) {
      this.report.issues = this.report.issues.filter((i) => !overlapIds.has(i.id));
    }
    return preservedAlts;
  }

  private async loadInitialState(): Promise<void> {
    try {
      this.config = await invoke<ProofreadConfig>("proofread_get_settings");
    } catch (err) {
      logIpcError("proofread_get_settings", err);
    }

    try {
      const launch = await invoke<ProofreadLaunchPayload | null>("proofread_take_launch_payload");
      if (launch) {
        await this.applyLaunchPayload(launch);
        return;
      }
    } catch (err) {
      logIpcError("proofread_take_launch_payload", err);
    }

    try {
      const orphans = await invoke<WgbOrphan[]>("proofread_poll_wgb_recovery");
      if (orphans.length > 0) {
        this.orphans = orphans;
      }
    } catch (err) {
      logIpcError("proofread_poll_wgb_recovery", err);
    }

    this.mode = "edit";
    this.render();
  }

  private async applyLaunchPayload(payload: ProofreadLaunchPayload): Promise<void> {
    this.source = payload.source;
    this.filePath = payload.file_path;
    this.orphans = payload.orphans ?? [];
    this.overrides.clear();
    this.decisions.clear();
    this.undoStack = [];
    this.activeIssueId = null;

    if (payload.text !== null && payload.text !== "") {
      this.text = payload.text;
      this.mode = "diff";
      await this.runPass1();
    } else {
      this.text = "";
      this.report = null;
      this.mode = "edit";
      this.render();
    }
  }

  private async openNativeFile(): Promise<void> {
    try {
      const picked = await invoke<{ path: string; text: string } | null>(
        "proofread_pick_open_file",
      );
      if (!picked) {
        return;
      }
      this.loadOpenedFile(picked.path, picked.text);
    } catch (err) {
      this.showError(`Failed to open file: ${String(err)}`);
    }
  }

  private async openNativePath(filePath: string): Promise<void> {
    try {
      const opened = await invoke<{ path: string; text: string }>("proofread_read_file_path", {
        path: filePath,
      });
      this.loadOpenedFile(opened.path, opened.text);
    } catch (err) {
      this.showError(`Failed to read dropped file: ${String(err)}`);
    }
  }

  private loadOpenedFile(path: string, content: string): void {
    this.guardIfDirty(async () => {
      this.source = "file";
      this.filePath = path;
      this.text = content;
      this.overrides.clear();
      this.decisions.clear();
      this.undoStack = [];
      this.mode = "diff";
      await this.runPass1();
    });
  }

  private async openBrowserFile(file: File): Promise<void> {
    try {
      const content = await file.text();
      const nativePath: unknown = Reflect.get(file, "path");
      const resolvedPath = typeof nativePath === "string" && nativePath !== "" ? nativePath : null;
      this.guardIfDirty(async () => {
        this.source = resolvedPath !== null ? "file" : "raw_paste";
        this.filePath = resolvedPath;
        this.text = content;
        this.overrides.clear();
        this.decisions.clear();
        this.undoStack = [];
        this.mode = "diff";
        await this.runPass1();
      });
    } catch (err) {
      this.showError(`Failed to read file: ${String(err)}`);
    }
  }

  private async pasteFromClipboard(): Promise<void> {
    try {
      const clipText = await navigator.clipboard.readText();
      if (clipText.trim() === "") {
        this.showError("Clipboard is empty.");
        return;
      }
      this.guardIfDirty(async () => {
        this.source = "raw_paste";
        this.filePath = null;
        this.text = clipText;
        this.overrides.clear();
        this.decisions.clear();
        this.undoStack = [];
        this.mode = "diff";
        await this.runPass1();
      });
    } catch (err) {
      this.showError(`Clipboard read failed: ${String(err)}`);
    }
  }

  private clearEditor(): void {
    this.clearError();
    this.pass1Gate.invalidate();
    this.pass1Running = false;
    this.smartRankingRunning = false;
    if (this.pass2Running) {
      this.pass2Running = false;
      void invoke("proofread_pass2_cancel").catch((err) =>
        logIpcError("proofread_pass2_cancel", err),
      );
    }
    this.docPane?.clearPendingEdit();
    this.source = "empty";
    this.filePath = null;
    this.text = "";
    this.report = null;
    this.overrides.clear();
    this.decisions.clear();
    this.undoStack = [];
    this.activeIssueId = null;
    this.filterCategory = "all";
    this.searchQuery = "";
    this.wgbStaged = false;
    this.smartRankSummary = null;
    this.readStartLine = 1;
    this.hideProgress();
    this.ctx?.setBusy(false);
    this.render();
  }

  private async runPass1(): Promise<void> {
    const reqId = this.pass1Gate.next();
    this.clearError();
    if (this.text.trim() === "") {
      this.report = null;
      this.decisions.clear();
      this.undoStack = [];
      this.activeIssueId = null;
      this.pass1Running = false;
      this.smartRankingRunning = false;
      this.hideProgress();
      this.ctx?.setBusy(this.pass2Running);
      this.render();
      return;
    }
    this.pass1Running = true;
    this.smartRankSummary = null;
    this.ctx?.setBusy(true);
    this.render();

    const overridesObj: Record<number, BlockOverride> = {};
    for (const [blockId, val] of this.overrides.entries()) {
      overridesObj[blockId] = val;
    }

    try {
      const res = await invoke<ProofreadPass1Response>("proofread_pass1", {
        request: {
          text: this.text,
          file_path: this.filePath,
          overrides: overridesObj,
        },
      });
      if (!this.pass1Gate.isCurrent(reqId)) {
        return;
      }
      this.report = res.report;
      this.wgbStaged = res.wgb_staged;
      this.decisions.clear();
      this.undoStack = [];
      this.activeIssueId = res.report.issues[0]?.id ?? null;
      this.pass1Running = false;
      this.render();

      if (this.config?.smart_ranking.enabled === true && res.report.prose_word_count > 0) {
        await this.runSmartRanking(res.report, reqId);
      }
    } catch (err) {
      if (!this.pass1Gate.isCurrent(reqId)) {
        return;
      }
      this.pass1Running = false;
      this.showError(`Pass 1 failed: ${String(err)}`);
    } finally {
      if (this.pass1Gate.isCurrent(reqId)) {
        this.pass1Running = false;
        this.ctx?.setBusy(this.smartRankingRunning || this.pass2Running);
        this.render();
      }
    }
  }

  private async rerunPipeline(): Promise<void> {
    const flushed = this.docPane?.flushPendingEdit() ?? null;
    if (flushed !== null) {
      this.text = flushed;
    }
    try {
      this.config = await invoke<ProofreadConfig>("proofread_get_settings");
    } catch (err) {
      logIpcError("proofread_get_settings", err);
    }
    await this.runPass1();
  }

  private async runSmartRanking(baseReport: ProofreadReport, reqId: number): Promise<void> {
    this.smartRankingRunning = true;
    this.smartRankSummary = null;
    this.showProgress(null, "Smart Rank: scoring candidates...");
    this.render();
    const started = performance.now();
    try {
      const ranked = await invoke<ProofreadReport>("proofread_smart_rank", {
        text: this.text,
        report: baseReport,
      });
      if (!this.pass1Gate.isCurrent(reqId)) {
        return;
      }
      this.report = ranked;
      const elapsedMs = Math.round(performance.now() - started);
      let evaluated = 0;
      let reranked = 0;
      for (const issue of ranked.issues) {
        if (issue.rank_note !== undefined && issue.rank_note !== null && issue.rank_note !== "") {
          evaluated += 1;
        }
        if (issue.origin === "smart_ranked") {
          reranked += 1;
        }
      }
      this.smartRankSummary = { evaluated, reranked, elapsedMs, error: null };
    } catch (err) {
      if (!this.pass1Gate.isCurrent(reqId)) {
        return;
      }
      const msg = String(err);
      const elapsedMs = Math.round(performance.now() - started);
      this.smartRankSummary = {
        evaluated: 0,
        reranked: 0,
        elapsedMs,
        error: msg,
      };
      this.showError(`Smart Rank failed: ${msg}`);
      logIpcError("proofread_smart_rank", err);
    } finally {
      if (this.pass1Gate.isCurrent(reqId)) {
        this.smartRankingRunning = false;
        this.hideProgress();
        this.render();
      }
    }
  }

  private async togglePass2(): Promise<void> {
    if (this.pass2Running) {
      try {
        await invoke("proofread_pass2_cancel");
      } catch (err) {
        logIpcError("proofread_pass2_cancel", err);
      }
      return;
    }
    const flushed = this.docPane?.flushPendingEdit() ?? null;
    if (flushed !== null) {
      this.text = flushed;
      await this.runPass1();
    }
    if (!this.report || this.text.trim() === "") {
      return;
    }
    this.clearError();
    this.pass2Running = true;
    this.ctx?.setBusy(true);
    this.showProgress(null, "Deep Pass (LLM): starting...");
    this.render();

    try {
      await invoke("proofread_pass2_start", {
        text: this.text,
        blocks: this.report.blocks,
        pass1Issues: this.report.issues,
      });
    } catch (err) {
      this.showError(`Deep Pass (LLM) failed: ${String(err)}`);
    } finally {
      this.pass2Running = false;
      this.hideProgress();
      this.ctx?.setBusy(false);
      this.render();
    }
  }

  private pushUndo(): void {
    const cloned = new Map<number, IssueDecision>();
    for (const [k, v] of this.decisions.entries()) {
      cloned.set(k, { ...v });
    }
    this.undoStack.push({
      decisions: cloned,
      activeIssueId: this.activeIssueId,
    });
    if (this.undoStack.length > MAX_UNDO_STATES) {
      this.undoStack.shift();
    }
  }

  private undo(): void {
    const snap = this.undoStack.pop();
    if (!snap) {
      return;
    }
    this.decisions = snap.decisions;
    this.activeIssueId = snap.activeIssueId;
    this.render();
  }

  private acceptIssue(issueId: number, replacement?: string): void {
    const issue = this.report?.issues.find((i) => i.id === issueId);
    if (!issue) {
      return;
    }
    this.pushUndo();
    const chosen = replacement ?? this.decisions.get(issueId)?.replacement ?? issue.suggestion;
    this.decisions.set(issueId, { status: "accepted", replacement: chosen });
    this.advanceToNextPending(issueId);
    this.render();
  }

  private dismissIssue(issueId: number): void {
    const issue = this.report?.issues.find((i) => i.id === issueId);
    if (!issue) {
      return;
    }
    this.pushUndo();
    const current = this.decisions.get(issueId)?.replacement ?? issue.suggestion;
    this.decisions.set(issueId, { status: "dismissed", replacement: current });
    this.advanceToNextPending(issueId);
    this.render();
  }

  private revertIssue(issueId: number): void {
    if (!this.decisions.has(issueId)) {
      return;
    }
    this.pushUndo();
    this.decisions.delete(issueId);
    this.activeIssueId = issueId;
    this.render();
  }

  private selectReplacement(issueId: number, replacement: string): void {
    this.pushUndo();
    this.decisions.set(issueId, { status: "accepted", replacement });
    this.render();
  }

  private pickAlternativeByIndex(idx: number): void {
    if (this.activeIssueId === null || !this.report) {
      return;
    }
    const issue = this.report.issues.find((i) => i.id === this.activeIssueId);
    const alt = issue?.alternatives[idx];
    if (issue && alt !== undefined) {
      this.acceptIssue(issue.id, alt);
    }
  }

  private acceptAllPending(): void {
    if (!this.report || this.report.issues.length === 0) {
      return;
    }
    this.pushUndo();
    for (const issue of this.report.issues) {
      const existing = this.decisions.get(issue.id);
      if (!existing || existing.status === "pending") {
        this.decisions.set(issue.id, {
          status: "accepted",
          replacement: existing?.replacement ?? issue.suggestion,
        });
      }
    }
    this.activeIssueId = null;
    this.render();
  }

  private resetAllDecisions(): void {
    if (this.decisions.size === 0) {
      return;
    }
    this.pushUndo();
    this.decisions.clear();
    this.activeIssueId = this.report?.issues[0]?.id ?? null;
    this.render();
  }

  private stepActiveIssue(delta: number): void {
    if (!this.report || !this.triagePane) {
      return;
    }
    const filtered = this.triagePane.getFilteredIssues(
      this.report.issues,
      this.filterCategory,
      this.searchQuery,
    );
    if (filtered.length === 0) {
      return;
    }
    const curIdx = filtered.findIndex((i) => i.id === this.activeIssueId);
    const nextIdx = curIdx === -1 ? 0 : (curIdx + delta + filtered.length) % filtered.length;
    this.activeIssueId = filtered[nextIdx]?.id ?? null;
    this.render();
  }

  private advanceToNextPending(fromIssueId: number): void {
    if (!this.report || !this.triagePane) {
      return;
    }
    const filtered = this.triagePane.getFilteredIssues(
      this.report.issues,
      this.filterCategory,
      this.searchQuery,
    );
    const startIdx = filtered.findIndex((i) => i.id === fromIssueId);
    for (let step = 1; step <= filtered.length; step++) {
      const cand = filtered[(Math.max(0, startIdx) + step) % filtered.length];
      if (cand && (this.decisions.get(cand.id)?.status ?? "pending") === "pending") {
        this.activeIssueId = cand.id;
        return;
      }
    }
    this.activeIssueId = null;
  }

  private async addUserWord(word: string, issueId: number): Promise<void> {
    try {
      await invoke("add_user_word", { word });
      this.dismissIssue(issueId);
    } catch (err) {
      this.showError(`Add to dictionary failed: ${String(err)}`);
    }
  }

  private async runSmartFixForIssue(issue: ProofreadIssue): Promise<void> {
    this.smartFixingIssueId = issue.id;
    this.render();
    try {
      const fixed = await invoke<string>("smart_fix_text", {
        text: issue.original,
      });
      if (fixed.trim() !== "") {
        if (!issue.alternatives.includes(fixed)) {
          issue.alternatives = [fixed, ...issue.alternatives.slice(0, 3)];
        }
        this.acceptIssue(issue.id, fixed);
      }
    } catch (err) {
      this.showError(`Smart Fix failed: ${String(err)}`);
    } finally {
      this.smartFixingIssueId = null;
      this.render();
    }
  }

  private collectAcceptedPatches(): BytePatch[] {
    if (!this.report) {
      return [];
    }
    const patches: BytePatch[] = [];
    for (const issue of this.report.issues) {
      const d = this.decisions.get(issue.id);
      if (d?.status === "accepted") {
        patches.push({
          start_byte: issue.start_byte,
          end_byte: issue.end_byte,
          replacement: d.replacement,
        });
      }
    }
    return patches;
  }

  private buildResultText(): string {
    const flushed = this.docPane?.flushPendingEdit() ?? null;
    const baseText = flushed ?? this.text;
    if (flushed !== null) {
      return baseText;
    }
    return applyUtf8BytePatches(baseText, this.collectAcceptedPatches());
  }

  private async magicFixAndApply(): Promise<void> {
    const flushed = this.docPane?.flushPendingEdit() ?? null;
    if (flushed !== null) {
      this.text = flushed;
      await this.runPass1();
    }
    this.acceptAllPending();
  }

  private async applyPrimary(forceOverwrite = false): Promise<boolean> {
    this.clearError();
    const patches = this.collectAcceptedPatches();
    const editedText = this.buildResultText();

    try {
      const result = await invoke<string>("proofread_apply_file", {
        request: {
          patches,
          edited_text: editedText,
          target_path: this.filePath,
          force_overwrite: forceOverwrite,
        },
      });
      this.text = result;
      this.wgbStaged = false;
      this.decisions.clear();
      this.undoStack = [];
      await this.ctx?.close();
      return true;
    } catch (err) {
      const msg = String(err);
      if (!forceOverwrite && msg.includes("SHA-256")) {
        this.showError(
          `External edit conflict detected on disk. Click Apply again to force overwrite or Cancel to keep disk copy. (${msg})`,
        );
      } else {
        this.showError(`Apply failed: ${msg}`);
      }
      return false;
    }
  }

  private async saveAsNative(): Promise<void> {
    this.clearError();
    const out = this.buildResultText();
    const defaultName =
      this.filePath !== null && this.filePath !== ""
        ? (this.filePath.split(/[\\/]/).pop() ?? "proofread-output.txt")
        : "proofread-output.txt";
    try {
      const savedPath = await invoke<string | null>("proofread_pick_save_file", {
        defaultName,
        text: out,
      });
      if (savedPath !== null && savedPath !== "") {
        this.filePath = savedPath;
        this.source = "file";
        this.text = out;
        this.decisions.clear();
        this.undoStack = [];
        this.render();
      }
    } catch (err) {
      this.showError(`Save As failed: ${String(err)}`);
    }
  }

  private toggleReadAloud(): void {
    if (this.readingAloud) {
      this.stopReadAloud();
      return;
    }
    const proseText = this.extractProseForReadAloud();
    if (proseText === "") {
      return;
    }
    this.readingAloud = true;
    const action: PanelsAction = {
      type: "speak-text",
      text: proseText,
      sourceId: "proofread",
    };
    void emit("gremlin://panels-action", action).catch((err) => logIpcError("speak-text", err));
    this.render();
  }

  private stopReadAloud(): void {
    this.readingAloud = false;
    const action: PanelsAction = { type: "stop-speak" };
    void emit("gremlin://panels-action", action).catch((err) => logIpcError("stop-speak", err));
    this.render();
  }

  private findLineStartByte(bytes: Uint8Array, targetLine: number): number | null {
    if (targetLine <= 1) {
      return 0;
    }
    let line = 1;
    for (let i = 0; i < bytes.length; i++) {
      if (bytes[i] === 0x0a) {
        line += 1;
        if (line === targetLine) {
          return i + 1;
        }
      }
    }
    return null;
  }

  private extractProseForReadAloud(): string {
    const selected = this.docPane?.getSelectedText() ?? "";
    if (selected !== "") {
      return selected;
    }
    const bytes = encodeUtf8(this.text);
    const startByte = this.findLineStartByte(bytes, this.readStartLine);
    if (startByte === null) {
      return "";
    }
    if (!this.report) {
      return sliceUtf8Bytes(bytes, startByte, bytes.length).trim();
    }
    const parts: string[] = [];
    for (const block of this.report.blocks) {
      if (block.kind === "code" || block.end_byte <= startByte) {
        continue;
      }
      const slice = sliceUtf8Bytes(
        bytes,
        Math.max(block.start_byte, startByte),
        block.end_byte,
      ).trim();
      if (slice !== "") {
        parts.push(slice);
      }
    }
    return parts.join("\n\n");
  }

  private hasDirtyDecisions(): boolean {
    for (const d of this.decisions.values()) {
      if (d.status === "accepted") {
        return true;
      }
    }
    return false;
  }

  private guardIfDirty(action: () => Promise<void> | void): void {
    if (!this.hasDirtyDecisions()) {
      void action();
      return;
    }
    this.pendingGuardAction = action;
    this.guardModalEl.classList.remove("hidden");
  }

  private requestClose(): void {
    this.guardIfDirty(async () => {
      await this.ctx?.close();
    });
  }

  private async resolveOrphan(orphan: WgbOrphan, resolution: OrphanResolution): Promise<void> {
    try {
      const recoveredText = await invoke<string | null>("proofread_resolve_wgb_orphan", {
        wgbPath: orphan.wgb_path,
        resolution,
      });
      this.orphans = this.orphans.filter((o) => o.wgb_path !== orphan.wgb_path);
      if (recoveredText !== null) {
        this.source = "file";
        this.filePath = orphan.meta.source_path;
        this.text = recoveredText;
        this.mode = "diff";
        await this.runPass1();
      } else {
        this.render();
      }
    } catch (err) {
      this.showError(`Crash recovery action failed: ${String(err)}`);
    }
  }

  private showProgress(percent: number | null, label: string): void {
    this.progressWrapEl.classList.remove("hidden");
    this.progressLabelEl.textContent = label;
    if (percent === null) {
      this.progressFillEl.classList.add("indeterminate");
      this.progressFillEl.style.width = "38%";
    } else {
      this.progressFillEl.classList.remove("indeterminate");
      this.progressFillEl.style.width = `${Math.max(0, Math.min(100, percent))}%`;
    }
  }

  private hideProgress(): void {
    this.progressWrapEl.classList.add("hidden");
    this.progressFillEl.classList.remove("indeterminate");
    this.progressFillEl.style.width = "0%";
    this.progressLabelEl.textContent = "";
  }

  private showError(msg: string): void {
    this.errorBannerEl.textContent = msg;
    this.errorBannerEl.classList.remove("hidden");
  }

  private clearError(): void {
    this.errorBannerEl.textContent = "";
    this.errorBannerEl.classList.add("hidden");
  }

  private renderRecoveryBanner(): void {
    const first = this.orphans[0];
    if (!first) {
      this.recoveryBannerEl.classList.add("hidden");
      this.recoveryBannerEl.innerHTML = "";
      return;
    }
    this.recoveryBannerEl.classList.remove("hidden");
    this.recoveryBannerEl.innerHTML = "";

    const text = document.createElement("span");
    text.textContent = `Recovered backup found for ${first.meta.source_path}`;

    const actions = document.createElement("div");
    actions.className = "wg-pr-toolbar-group";

    const mkBtn = (label: string, res: OrphanResolution, cls: string) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = cls;
      b.textContent = label;
      b.onclick = () => void this.resolveOrphan(first, res);
      actions.appendChild(b);
    };
    mkBtn("Restore Original", "restore_original", "wg-btn wg-btn-primary");
    mkBtn("Keep Live & Resume", "keep_live_and_resume", "wg-btn");
    mkBtn("Discard Backup", "discard_backup", "wg-btn wg-btn-ghost");

    this.recoveryBannerEl.appendChild(text);
    this.recoveryBannerEl.appendChild(actions);
  }

  private formatSourceLabel(): string {
    if (this.filePath !== null) {
      return this.filePath.split(/[\\/]/).pop() ?? "File";
    }
    if (this.source === "clipboard") {
      return "Clipboard";
    }
    if (this.source === "raw_paste") {
      return "Pasted";
    }
    if (this.source === "crash_recovery") {
      return "Recovery";
    }
    return "Empty";
  }

  public async refreshConfig(): Promise<void> {
    try {
      this.config = await invoke<ProofreadConfig>("proofread_get_settings");
      this.renderSmartRankBadge();
    } catch (err) {
      logIpcError("proofread_get_settings", err);
    }
  }

  private async toggleSmartRanking(): Promise<void> {
    if (this.smartTogglePending || this.smartRankingRunning) {
      return;
    }
    if (!this.config) {
      await this.refreshConfig();
    }
    if (!this.config) {
      return;
    }
    const nextEnabled = !this.config.smart_ranking.enabled;
    this.smartTogglePending = true;
    this.smartToggleStatusLabel = nextEnabled ? "Loading Smart Rank..." : "Unloading Smart Rank...";
    this.clearError();
    this.renderSmartRankBadge();
    try {
      const saved = await invoke<ProofreadConfig["smart_ranking"]>("proofread_set_smart_ranking", {
        config: { ...this.config.smart_ranking, enabled: nextEnabled },
      });
      this.config = { ...this.config, smart_ranking: saved };
      this.smartTogglePending = false;
      this.smartToggleStatusLabel = null;
      this.hideProgress();
      if (saved.enabled) {
        this.smartRankSummary = null;
        this.renderSmartRankBadge();
        if (this.report && this.report.prose_word_count > 0) {
          await this.runSmartRanking(this.report, this.pass1Gate.next());
        }
      } else {
        this.smartRankSummary = null;
        this.renderSmartRankBadge();
        if (this.text.trim() !== "") {
          await this.runPass1();
        }
      }
    } catch (err) {
      this.smartTogglePending = false;
      this.smartToggleStatusLabel = null;
      this.hideProgress();
      this.showError(`Smart Rank toggle failed: ${String(err)}`);
      this.renderSmartRankBadge();
    }
  }

  private renderSmartRankBadge(): void {
    const enabled = Boolean(this.config?.smart_ranking.enabled);
    const modelId = this.config?.smart_ranking.model_id ?? "ettin-gec-int8";
    this.smartBadgeEl.innerHTML = "";
    this.smartBadgeEl.setAttribute("aria-pressed", String(enabled));
    this.smartBadgeEl.disabled = this.smartTogglePending || this.smartRankingRunning;

    if (this.smartTogglePending) {
      this.smartBadgeEl.className = "wb-pill-toggle wg-busy-inline";
      this.smartBadgeEl.appendChild(Icons.spinner(10));
      this.smartBadgeEl.appendChild(
        document.createTextNode(
          this.smartToggleStatusLabel ??
            (enabled ? "Unloading Smart Rank..." : "Loading Smart Rank..."),
        ),
      );
      this.smartBadgeEl.title = "Updating Tier 1.5 Smart Ranking model";
      return;
    }

    if (this.smartRankingRunning) {
      this.smartBadgeEl.className = "wb-pill-toggle active wg-busy-inline";
      this.smartBadgeEl.appendChild(Icons.spinner(10));
      this.smartBadgeEl.appendChild(document.createTextNode("Smart Ranking..."));
      this.smartBadgeEl.title = `Running Smart Rank (${modelId})`;
      return;
    }

    const dot = document.createElement("span");
    dot.className = "wb-pill-dot";
    this.smartBadgeEl.appendChild(dot);

    if (!enabled) {
      this.smartBadgeEl.className = "wb-pill-toggle";
      this.smartBadgeEl.appendChild(document.createTextNode("Smart Rank: Off"));
      this.smartBadgeEl.title = `Click to enable Tier 1.5 Smart Rank (${modelId})`;
      return;
    }

    const summary = this.smartRankSummary;
    if (!summary) {
      this.smartBadgeEl.className = "wb-pill-toggle active";
      this.smartBadgeEl.appendChild(document.createTextNode(`Smart Rank: ${modelId}`));
      this.smartBadgeEl.title = `Smart Rank (${modelId}) enabled — click to disable and unload`;
      return;
    }

    if (summary.error !== null) {
      this.smartBadgeEl.className = "wb-pill-toggle active wg-pr-badge-danger";
      this.smartBadgeEl.appendChild(document.createTextNode(`Smart Rank: ${modelId} (failed)`));
      this.smartBadgeEl.title = `${summary.error} — click to disable`;
      return;
    }

    const suffix = `${summary.reranked}/${summary.evaluated} · ${summary.elapsedMs}ms`;
    this.smartBadgeEl.className = "wb-pill-toggle active";
    this.smartBadgeEl.appendChild(document.createTextNode(`Smart Rank: ${modelId} (${suffix})`));
    this.smartBadgeEl.title = `Smart Rank (${modelId}) evaluated ${summary.evaluated} issue(s), re-ranked ${summary.reranked} in ${summary.elapsedMs} ms — click to disable and unload`;
  }

  private renderHeaderStatus(): void {
    const label = this.formatSourceLabel();
    this.sourceBadgeEl.textContent = label;
    this.sourceBadgeEl.title = this.filePath ?? label;

    if (this.pass1Running) {
      this.telemetryEl.innerHTML = "";
      this.telemetryEl.className = "wg-pr-telemetry wg-busy-inline";
      this.telemetryEl.appendChild(Icons.spinner(11));
      this.telemetryEl.appendChild(document.createTextNode("Running Tier 1..."));
    } else if (this.report) {
      this.telemetryEl.className = "wg-pr-telemetry";
      const skipped = this.report.skipped_block_count ?? 0;
      const skipSuffix =
        skipped > 0 ? ` • ${skipped} code ${skipped === 1 ? "block" : "blocks"} skipped` : "";
      this.telemetryEl.textContent = `Tier 1 • ${this.report.elapsed_ms} ms • ${this.report.issues.length} issues • ${this.report.prose_word_count} words${skipSuffix}`;
    } else {
      this.telemetryEl.className = "wg-pr-telemetry";
      this.telemetryEl.textContent = "Ready";
    }

    this.renderSmartRankBadge();

    this.deepPassBtn.innerHTML = "";
    if (this.pass2Running) {
      this.deepPassBtn.className = "wg-btn wg-btn-danger";
      this.deepPassBtn.appendChild(Icons.stopCircle(12));
      this.deepPassBtn.appendChild(document.createTextNode("Stop LLM"));
    } else {
      this.deepPassBtn.className = "wg-btn";
      this.deepPassBtn.appendChild(Icons.sparkles(11));
      this.deepPassBtn.appendChild(document.createTextNode("Deep Pass (LLM)"));
    }
    this.deepPassBtn.disabled = this.text.trim() === "";
  }

  private renderFooterStatus(): void {
    const total = this.report?.issues.length ?? 0;
    let accepted = 0;
    let dismissed = 0;
    for (const d of this.decisions.values()) {
      if (d.status === "accepted") {
        accepted += 1;
      } else if (d.status === "dismissed") {
        dismissed += 1;
      }
    }
    const pending = Math.max(0, total - accepted - dismissed);
    this.footerLeftEl.textContent = `${accepted} accepted · ${dismissed} dismissed · ${pending} pending   |   J/K Nav · A Accept · D Dismiss · 1-4 Pick · E Custom · Ctrl+S Apply`;

    this.wgbBadgeEl.classList.toggle("hidden", !this.wgbStaged);
    this.saveAsBtn.classList.toggle("hidden", this.filePath !== null);
    const fixableCount = accepted + pending;
    this.magicFixBtn.innerHTML = "";
    this.magicFixBtn.appendChild(Icons.sparkles(11));
    this.magicFixBtn.appendChild(
      document.createTextNode(fixableCount > 0 ? `Magic Fix (${fixableCount})` : "Magic Fix"),
    );
    this.magicFixBtn.disabled = this.text.trim() === "" || fixableCount === 0;
    const baseApply = this.filePath !== null ? "Apply & Save" : "Apply & Copy";
    this.applyBtn.textContent = accepted > 0 ? `${baseApply} (${accepted})` : baseApply;
    this.applyBtn.disabled = this.text.trim() === "";
  }

  private render(): void {
    this.renderHeaderStatus();
    this.renderRecoveryBanner();

    this.docPane?.render({
      mode: this.mode,
      text: this.text,
      blocks: this.report?.blocks ?? [],
      issues: this.report?.issues ?? [],
      decisions: this.decisions,
      activeIssueId: this.activeIssueId,
      readingAloud: this.readingAloud,
      readStartLine: this.readStartLine,
    });

    this.triagePane?.render({
      issues: this.report?.issues ?? [],
      decisions: this.decisions,
      activeIssueId: this.activeIssueId,
      category: this.filterCategory,
      searchQuery: this.searchQuery,
      canUndo: this.undoStack.length > 0,
      smartFixingIssueId: this.smartFixingIssueId,
    });

    this.renderFooterStatus();
  }
}
