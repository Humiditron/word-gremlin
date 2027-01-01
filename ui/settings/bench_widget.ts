/*
######################################################
||                                                  ||
||  File:       bench_widget.ts                     ||
||  Abstract:   LLM & ranker benchmark widget.      ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Channel, invoke } from "@tauri-apps/api/core";
import {
  decodeBase64ToArrayBuffer,
  ensureResumedAudioContext,
  stopAudioSources,
} from "../audio_utils";
import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import { DisposableBag, ScopedTimer } from "../lifecycle";
import { SoliBenchView } from "../soli_bench/soli_bench_view";
import type { PanelWidget, WindowHostContext } from "../windowing/widget";
import { setStatusWithSpinner } from "./ui_helpers";

interface BenchHardwareInfo {
  cpuModel: string;
  physicalCores: number;
  logicalCores: number;
  simd: string;
  osArch: string;
  skin: string;
  ttsModel: string;
  ttsQuant: string;
  ttsSteerMode: string;
  ttsHybridMode: string;
  ttsDsp: string;
  llmProvider: string;
  llmModel: string;
  llmBackend: string;
}

type BenchEvent =
  | { event: "environment"; hw: BenchHardwareInfo }
  | { event: "tableHeader"; columns: string[] }
  | { event: "tableRow"; pass: string; cols: string[]; detail?: string }
  | { event: "progress"; step: string; detail: string }
  | { event: "audioChunk"; seq: number; sample_rate: number; wav_base64: string };

interface BenchSummary {
  suite: string;
  totalMs: number;
  cancelled: boolean;
  rowCount: number;
}

type BenchSuite = "tts" | "tts-ab" | "llm" | "e2e" | "ranker";

interface BenchSuiteMeta {
  suite: BenchSuite;
  navLabel: string;
  title: string;
  subtitle: string;
  runLabel: string;
  hasAudioOption: boolean;
}

const RUNTIME_SUITES: readonly BenchSuiteMeta[] = [
  {
    suite: "tts",
    navLabel: "TTS Suite",
    title: "TTS Suite",
    subtitle: "Cold, Warm, and Neutral synthesis passes on the active quant.",
    runLabel: "Run TTS Suite",
    hasAudioOption: true,
  },
  {
    suite: "tts-ab",
    navLabel: "Q8 vs Q4",
    title: "Q8 vs Q4",
    subtitle: "Compare Q8_0 and Q4_0 voice quants side-by-side (expressive skins).",
    runLabel: "Run Q8 vs Q4",
    hasAudioOption: true,
  },
  {
    suite: "llm",
    navLabel: "LLM Bench",
    title: "LLM Bench",
    subtitle: "Exact llama.cpp prompt/decode timings and prosody tag check.",
    runLabel: "Run LLM Bench",
    hasAudioOption: false,
  },
  {
    suite: "e2e",
    navLabel: "E2E",
    title: "End-to-End (LLM -> TTS)",
    subtitle: "Combined local LLM generation to TTS audio latency benchmark.",
    runLabel: "Run E2E",
    hasAudioOption: true,
  },
  {
    suite: "ranker",
    navLabel: "Ranker",
    title: "GEC Ranker",
    subtitle: "Benchmark the active Tier 1.5 Ettin-68M GEC sidecar.",
    runLabel: "Run Ranker",
    hasAudioOption: false,
  },
];

function benchIcon(svg: SVGSVGElement): SVGSVGElement {
  svg.classList.add("bench-icon");
  return svg;
}

function makeIconButton(
  makeIcon: () => SVGSVGElement,
  label: string,
  titleText: string,
  onClick: () => void,
): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "wg-btn wg-btn-ghost bench-btn";
  btn.title = titleText;
  btn.appendChild(benchIcon(makeIcon()));
  btn.appendChild(document.createTextNode(label));
  btn.onclick = onClick;
  return btn;
}

export class BenchWidget implements PanelWidget {
  public readonly id = "benchmark";
  public readonly defaultTitle = "Word Gremlin — Runtime Benchmarks";
  public readonly displayTitle = "Runtime Benchmarks";
  public readonly icon = (): SVGSVGElement => benchIcon(Icons.gauge(12));

  private ctx: WindowHostContext | null = null;
  private rootEl: HTMLElement | null = null;
  private envEl: HTMLElement = document.createElement("div");
  private statusEl: HTMLElement = document.createElement("div");
  private progressWrapEl: HTMLDivElement = document.createElement("div");
  private progressFillEl: HTMLDivElement = document.createElement("div");
  private tableWrapEl: HTMLElement = document.createElement("div");
  private detailsEl: HTMLElement = document.createElement("div");
  private playAudioCb: HTMLInputElement = document.createElement("input");
  private runButtons: HTMLButtonElement[] = [];
  private stopBtn: HTMLButtonElement = document.createElement("button");
  private copyBtn: HTMLButtonElement = document.createElement("button");
  private running = false;
  private activeSuite: BenchSuite = "tts";
  private soliView: SoliBenchView | null = null;
  private soliMounted = false;

  private mdEnvLines: string[] = [];
  private mdHeaders: string[] = [];
  private mdRows: string[][] = [];
  private mdDetails: string[] = [];

  private audioCtx: AudioContext | null = null;
  private nextStartTime = 0;
  private activeSources: AudioBufferSourceNode[] = [];
  private audioChain: Promise<void> = Promise.resolve();
  private lifecycle = new DisposableBag();
  private copyResetTimer = new ScopedTimer(this.lifecycle);

  public mount(container: HTMLElement, ctx: WindowHostContext): void {
    this.ctx = ctx;
    this.lifecycle = new DisposableBag();
    this.copyResetTimer = new ScopedTimer(this.lifecycle);
    this.runButtons = [];
    const el = this.build();
    this.rootEl = el;
    container.appendChild(el);
  }

  public async dispose(): Promise<void> {
    this.lifecycle.dispose();
    if (this.soliView) {
      await this.soliView.dispose();
      this.soliView = null;
      this.soliMounted = false;
    }
    if (this.running) {
      await this.stop();
    } else {
      this.stopAudio();
    }
    if (this.audioCtx) {
      const ctx = this.audioCtx;
      this.audioCtx = null;
      if (ctx.state !== "closed") {
        try {
          await ctx.close();
        } catch (err) {
          logIpcError("bench.audioCtx.close", err);
        }
      }
    }
    this.rootEl?.remove();
    this.rootEl = null;
    this.ctx?.setBusy(false);
    this.ctx = null;
  }

  private build(): HTMLElement {
    const card = document.createElement("div");
    card.className = "wg-bench-root";
    const layout = document.createElement("div");
    layout.className = "wb-settings-layout";

    const sidebar = document.createElement("aside");
    sidebar.className = "wb-settings-nav";
    sidebar.setAttribute("aria-label", "Bench categories");
    const navHeading = document.createElement("div");
    navHeading.className = "wb-settings-nav-title";
    navHeading.textContent = "Bench";
    sidebar.appendChild(navHeading);

    const initialMeta = RUNTIME_SUITES[0];
    const runtimePane = document.createElement("div");
    runtimePane.className = "wb-settings-pane";
    const {
      headerEl: runtimeHeader,
      titleEl: runtimeTitle,
      subEl: runtimeSub,
    } = this.buildPaneHeader(initialMeta?.title ?? "TTS Suite", initialMeta?.subtitle ?? "");
    runtimePane.appendChild(runtimeHeader);

    const soliPane = document.createElement("div");
    soliPane.className = "wb-settings-pane hidden";
    const { headerEl: soliHeader } = this.buildPaneHeader(
      "Soli-Bench",
      "Deterministic Klondike Turn-1 qualification suite for local LLMs.",
    );
    const soliHost = document.createElement("div");
    soliPane.append(soliHeader, soliHost);

    const { runBtn, optRow } = this.buildRuntimeControls(
      runtimePane,
      initialMeta?.runLabel ?? "Run TTS Suite",
    );
    this.buildRuntimeOutputBody(runtimePane);
    this.buildSidebarNav({
      sidebar,
      runtimePane,
      soliPane,
      soliHost,
      runtimeTitle,
      runtimeSub,
      runBtn,
      optRow,
    });

    const contentWrap = document.createElement("div");
    contentWrap.className = "wb-settings-content";
    const scrollBody = document.createElement("div");
    scrollBody.className = "wb-settings-scroll";
    scrollBody.append(runtimePane, soliPane);
    contentWrap.appendChild(scrollBody);
    layout.append(sidebar, contentWrap);
    card.appendChild(layout);
    return card;
  }

  private buildPaneHeader(
    title: string,
    subtitle: string,
  ): { headerEl: HTMLElement; titleEl: HTMLElement; subEl: HTMLElement } {
    const headerEl = document.createElement("div");
    headerEl.className = "wb-settings-pane-header";
    const titleEl = document.createElement("h2");
    titleEl.className = "wb-view-title";
    titleEl.textContent = title;
    const subEl = document.createElement("p");
    subEl.className = "wb-view-subtitle";
    subEl.textContent = subtitle;
    headerEl.append(titleEl, subEl);
    return { headerEl, titleEl, subEl };
  }

  private buildRuntimeControls(
    runtimePane: HTMLElement,
    initialRunLabel: string,
  ): { runBtn: HTMLButtonElement; optRow: HTMLLabelElement } {
    const controls = document.createElement("div");
    controls.className = "bench-controls";
    const runBtn = document.createElement("button");
    runBtn.type = "button";
    runBtn.className = "wg-btn wg-btn-primary";
    runBtn.textContent = initialRunLabel;
    runBtn.onclick = () => void this.runSuite(this.activeSuite);
    this.runButtons.push(runBtn);

    this.stopBtn = makeIconButton(
      () => Icons.stop(11),
      "Stop",
      "Cancel active benchmark",
      () => {
        void this.stop();
      },
    );
    this.stopBtn.disabled = true;
    controls.append(runBtn, this.stopBtn);

    const optRow = document.createElement("label");
    optRow.className = "bench-opt-row";
    this.playAudioCb = document.createElement("input");
    this.playAudioCb.type = "checkbox";
    this.playAudioCb.checked = true;
    const optSpan = document.createElement("span");
    optSpan.textContent = "Play audio live during TTS / E2E";
    optRow.append(this.playAudioCb, optSpan);

    runtimePane.append(controls, optRow);
    return { runBtn, optRow };
  }

  private buildSidebarNav(opts: {
    sidebar: HTMLElement;
    runtimePane: HTMLElement;
    soliPane: HTMLElement;
    soliHost: HTMLElement;
    runtimeTitle: HTMLElement;
    runtimeSub: HTMLElement;
    runBtn: HTMLButtonElement;
    optRow: HTMLElement;
  }): void {
    const navBtns: HTMLButtonElement[] = [];
    const setActiveNav = (activeBtn: HTMLButtonElement): void => {
      for (const b of navBtns) {
        b.classList.toggle("active", b === activeBtn);
      }
    };

    for (const meta of RUNTIME_SUITES) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className =
        meta.suite === this.activeSuite ? "wb-settings-nav-btn active" : "wb-settings-nav-btn";
      btn.textContent = meta.navLabel;
      btn.onclick = () => {
        this.activeSuite = meta.suite;
        setActiveNav(btn);
        opts.runtimePane.classList.remove("hidden");
        opts.soliPane.classList.add("hidden");
        opts.runtimeTitle.textContent = meta.title;
        opts.runtimeSub.textContent = meta.subtitle;
        opts.runBtn.textContent = meta.runLabel;
        opts.optRow.classList.toggle("hidden", !meta.hasAudioOption);
      };
      navBtns.push(btn);
      opts.sidebar.appendChild(btn);
    }

    const soliTabBtn = document.createElement("button");
    soliTabBtn.type = "button";
    soliTabBtn.className = "wb-settings-nav-btn";
    soliTabBtn.textContent = "Soli-Bench";
    soliTabBtn.onclick = () => {
      setActiveNav(soliTabBtn);
      opts.soliPane.classList.remove("hidden");
      opts.runtimePane.classList.add("hidden");
      if (!this.soliMounted) {
        this.soliMounted = true;
        this.soliView = new SoliBenchView((busy) => this.ctx?.setBusy(busy));
        this.soliView.mount(opts.soliHost);
      } else {
        void this.soliView?.refreshProviderGate();
      }
    };
    navBtns.push(soliTabBtn);
    opts.sidebar.appendChild(soliTabBtn);
  }

  private buildRuntimeOutputBody(runtimePane: HTMLElement): void {
    this.envEl = document.createElement("div");
    this.envEl.className = "bench-env hidden";

    this.statusEl = document.createElement("div");
    this.statusEl.className = "bench-status";
    this.statusEl.setAttribute("role", "status");
    this.statusEl.setAttribute("aria-live", "polite");
    this.statusEl.textContent = "Ready. Click Run above to measure live local latency.";

    this.progressWrapEl = document.createElement("div");
    this.progressWrapEl.className = "wg-progress hidden";
    const progressTrack = document.createElement("div");
    progressTrack.className = "wg-progress-track";
    this.progressFillEl = document.createElement("div");
    this.progressFillEl.className = "wg-progress-fill indeterminate";
    progressTrack.appendChild(this.progressFillEl);
    this.progressWrapEl.appendChild(progressTrack);

    this.tableWrapEl = document.createElement("div");
    this.tableWrapEl.className = "bench-results";
    this.detailsEl = document.createElement("div");
    this.detailsEl.className = "bench-details";

    const footer = document.createElement("div");
    footer.className = "about-footer";
    this.copyBtn = makeIconButton(
      () => Icons.copy(12),
      "Copy Markdown",
      "Copy hardware block and Markdown metric table",
      () => void this.copyResults(),
    );
    this.copyBtn.disabled = true;

    const clearBtn = document.createElement("button");
    clearBtn.type = "button";
    clearBtn.className = "wg-btn wg-btn-ghost";
    clearBtn.textContent = "Clear";
    clearBtn.onclick = () => this.resetView();
    footer.append(this.copyBtn, clearBtn);

    runtimePane.append(
      this.envEl,
      this.statusEl,
      this.progressWrapEl,
      this.tableWrapEl,
      this.detailsEl,
      footer,
    );
  }

  private resetView(): void {
    this.envEl.textContent = "";
    this.envEl.classList.add("hidden");
    this.tableWrapEl.innerHTML = "";
    this.detailsEl.innerHTML = "";
    this.mdEnvLines = [];
    this.mdHeaders = [];
    this.mdRows = [];
    this.mdDetails = [];
    this.copyBtn.disabled = true;
    if (!this.running) {
      this.statusEl.textContent = "Ready. Select a benchmark above.";
    }
  }

  private setRunning(active: boolean): void {
    this.running = active;
    this.ctx?.setBusy(active);
    this.progressWrapEl.classList.toggle("hidden", !active);
    for (const btn of this.runButtons) {
      btn.disabled = active;
    }
    this.stopBtn.disabled = !active;
  }

  private async stop(): Promise<void> {
    this.stopAudio();
    setStatusWithSpinner(this.statusEl, "Stopping benchmark...", true);
    try {
      await invoke("tts_stop");
    } catch (err) {
      logIpcError("tts_stop", err);
    }
  }

  private stopAudio(): void {
    stopAudioSources(this.activeSources, { disconnect: true });
    this.activeSources = [];
    this.nextStartTime = 0;
  }

  private enqueueWavChunk(wavBase64: string): void {
    this.audioChain = this.audioChain
      .then(async () => {
        this.audioCtx = await ensureResumedAudioContext(this.audioCtx);
        const decoded = await this.audioCtx.decodeAudioData(decodeBase64ToArrayBuffer(wavBase64));
        const src = this.audioCtx.createBufferSource();
        src.buffer = decoded;
        src.connect(this.audioCtx.destination);
        const now = this.audioCtx.currentTime;
        const startAt = Math.max(now + 0.02, this.nextStartTime);
        src.start(startAt);
        this.nextStartTime = startAt + decoded.duration;
        this.activeSources.push(src);
        src.onended = () => {
          const idx = this.activeSources.indexOf(src);
          if (idx >= 0) {
            this.activeSources.splice(idx, 1);
          }
        };
      })
      .catch((err: unknown) => {
        logIpcError("benchAudio.enqueueWavChunk", err);
      });
  }

  private renderEnvironment(hw: BenchHardwareInfo): void {
    this.mdEnvLines = [
      `CPU: ${hw.cpuModel} (${hw.physicalCores}C/${hw.logicalCores}T, ${hw.simd}, ${hw.osArch})`,
      `TTS: ${hw.skin} | ${hw.ttsModel} (${hw.ttsQuant}) | steer=${hw.ttsSteerMode} hybrid=${hw.ttsHybridMode} dsp=${hw.ttsDsp}`,
      `LLM: ${hw.llmProvider} | ${hw.llmModel} | backend=${hw.llmBackend}`,
    ];
    this.envEl.textContent = this.mdEnvLines.join("\n");
    this.envEl.classList.remove("hidden");
  }

  private ensureTable(columns: string[]): HTMLTableSectionElement {
    let tbody = this.tableWrapEl.querySelector("tbody");
    if (!tbody) {
      this.tableWrapEl.innerHTML = "";
      const table = document.createElement("table");
      table.className = "bench-table";
      const thead = document.createElement("thead");
      const tr = document.createElement("tr");
      for (const col of columns) {
        const th = document.createElement("th");
        th.textContent = col;
        tr.appendChild(th);
      }
      thead.appendChild(tr);
      tbody = document.createElement("tbody");
      table.appendChild(thead);
      table.appendChild(tbody);
      this.tableWrapEl.appendChild(table);
    }
    return tbody;
  }

  private appendTableRow(pass: string, cols: string[], detail?: string): void {
    const tbody = this.ensureTable(this.mdHeaders.length > 0 ? this.mdHeaders : cols);
    const tr = document.createElement("tr");
    cols.forEach((cell, idx) => {
      const td = document.createElement("td");
      td.textContent = cell;
      if (idx === 0) {
        td.className = "bench-cell-label";
      }
      tr.appendChild(td);
    });
    tbody.appendChild(tr);
    this.mdRows.push(cols);
    this.copyBtn.disabled = false;

    if (detail !== undefined && detail !== "") {
      const note = document.createElement("div");
      note.className = "bench-row-detail";
      const strong = document.createElement("strong");
      strong.textContent = `${pass}: `;
      note.appendChild(strong);
      note.appendChild(document.createTextNode(detail));
      this.detailsEl.appendChild(note);
      this.mdDetails.push(`- **${pass}:** ${detail.replace(/\n/g, " | ")}`);
    }
  }

  private async runSuite(suite: BenchSuite): Promise<void> {
    if (this.running) {
      return;
    }
    this.stopAudio();
    this.resetView();
    this.setRunning(true);
    setStatusWithSpinner(this.statusEl, `Starting ${suite.toUpperCase()} benchmark...`, true);

    const onEvent = new Channel<BenchEvent>();
    onEvent.onmessage = (msg) => {
      if (msg.event === "environment") {
        this.renderEnvironment(msg.hw);
      } else if (msg.event === "tableHeader") {
        this.mdHeaders = msg.columns;
        this.ensureTable(msg.columns);
      } else if (msg.event === "tableRow") {
        this.appendTableRow(msg.pass, msg.cols, msg.detail);
      } else if (msg.event === "progress") {
        setStatusWithSpinner(this.statusEl, `${msg.step}: ${msg.detail}`, true);
      } else if (msg.event === "audioChunk") {
        this.enqueueWavChunk(msg.wav_base64);
      }
    };

    try {
      let summary: BenchSummary;
      if (suite === "tts" || suite === "tts-ab") {
        summary = await invoke<BenchSummary>("bench_run_tts", {
          playAudio: this.playAudioCb.checked,
          compareQ40: suite === "tts-ab",
          onEvent,
        });
      } else if (suite === "llm") {
        summary = await invoke<BenchSummary>("bench_run_llm", { onEvent });
      } else if (suite === "ranker") {
        summary = await invoke<BenchSummary>("bench_run_ranker", { onEvent });
      } else {
        summary = await invoke<BenchSummary>("bench_run_e2e", {
          playAudio: this.playAudioCb.checked,
          onEvent,
        });
      }
      this.statusEl.textContent = summary.cancelled
        ? `Cancelled after ${summary.totalMs} ms.`
        : `Done (${summary.suite.toUpperCase()}) in ${summary.totalMs} ms.`;
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.statusEl.textContent = `Error: ${msg}`;
    } finally {
      this.setRunning(false);
    }
  }

  private async copyResults(): Promise<void> {
    if (this.mdRows.length === 0) {
      return;
    }
    const lines: string[] = [];
    if (this.mdEnvLines.length > 0) {
      lines.push(...this.mdEnvLines.map((l) => `- ${l}`), "");
    }
    if (this.mdHeaders.length > 0) {
      lines.push(`| ${this.mdHeaders.join(" | ")} |`);
      lines.push(`| ${this.mdHeaders.map(() => "---").join(" | ")} |`);
    }
    for (const r of this.mdRows) {
      lines.push(`| ${r.join(" | ")} |`);
    }
    if (this.mdDetails.length > 0) {
      lines.push("", ...this.mdDetails);
    }
    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      const prev = this.copyBtn.lastChild;
      if (prev) {
        prev.textContent = "Copied";
      }
      this.copyResetTimer.schedule(1200, () => {
        if (prev) {
          prev.textContent = "Copy Markdown";
        }
      });
    } catch (err: unknown) {
      logIpcError("bench.copyMarkdown", err);
      this.statusEl.textContent = "Clipboard copy failed.";
    }
  }
}
