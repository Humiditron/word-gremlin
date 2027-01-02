/*
######################################################
||                                                  ||
||  File:       bench_widget.ts                     ||
||  Abstract:   Unified runtime benchmark suite.    ||
||  Date:       01/01/2027                          ||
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
import type { RunSummary } from "../soli_bench/types";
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

type BenchSuite = "tts" | "llm" | "tools" | "e2e" | "ranker";

interface BenchSuiteMeta {
  suite: BenchSuite;
  navLabel: string;
  title: string;
  category: string;
  subtitle: string;
  target: string;
  runLabel: string;
  hasAudioOption: boolean;
}

interface SuiteOutputState {
  envLines: string[];
  statusText: string;
  headers: string[];
  rows: Array<{ pass: string; cols: string[]; detail: string | undefined }>;
  mdDetails: string[];
}

interface BenchReportEntry {
  timestamp: string;
  suiteLabel: string;
  category: string;
  modelLabel: string;
  headline: string;
  badgeText: string;
  tierClass: string;
  markdownSection: string;
}

const RUNTIME_SUITES: readonly BenchSuiteMeta[] = [
  {
    suite: "tts",
    navLabel: "TTS Suite",
    title: "TTS Suite",
    category: "Latency Bench",
    subtitle:
      "Measures Cold, Warm, and Neutral voice synthesis speed on your active Pocket TTS quant.",
    target: "TTFA < 500 ms · RTF < 0.50x (faster than real time)",
    runLabel: "Run TTS Suite",
    hasAudioOption: true,
  },
  {
    suite: "llm",
    navLabel: "LLM Bench",
    title: "LLM Bench",
    category: "Throughput + Sanity",
    subtitle:
      "Measures prompt/decode tok/s on llama.cpp and verifies expressive [<emotion %>] prosody tag emission.",
    target: "Decode >= 25 t/s · Prosody Tags PASS",
    runLabel: "Run LLM Bench",
    hasAudioOption: false,
  },
  {
    suite: "tools",
    navLabel: "Tool Call",
    title: "Tool Calling Bench",
    category: "Capability Eval",
    subtitle:
      "6 synthetic MCP tool probes testing JSON schema args, typed ints, enums, and no-tool restraint.",
    target: "Grade >= B (80+/100) · Native parser",
    runLabel: "Run Tool Bench",
    hasAudioOption: false,
  },
  {
    suite: "e2e",
    navLabel: "E2E",
    title: "End-to-End (LLM -> TTS)",
    category: "Integration Bench",
    subtitle:
      "Chains expressive LLM generation straight into streaming TTS to measure total perceived latency.",
    target: "Low prompt-to-first-audio turnaround · Tags PASS",
    runLabel: "Run E2E",
    hasAudioOption: true,
  },
  {
    suite: "ranker",
    navLabel: "Ranker",
    title: "GEC Ranker",
    category: "Accuracy + Speed",
    subtitle:
      "Tests Tier 1.5 ONNX GEC ranker cold load, prose-vs-code tie-breaking, homophones, and 20x warm speed.",
    target: "Accurate top picks · Order-invariant · < 100 ms warm",
    runLabel: "Run Ranker",
    hasAudioOption: false,
  },
];

function createEmptyOutputState(meta?: BenchSuiteMeta): SuiteOutputState {
  const label = meta?.runLabel ?? "Run";
  return {
    envLines: [],
    statusText: `Ready. Click ${label} above to measure live local performance.`,
    headers: [],
    rows: [],
    mdDetails: [],
  };
}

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

function letterToTierClass(letter: string): string {
  const ch = letter.trim().charAt(0).toLowerCase();
  if (ch === "a") return "tier-a";
  if (ch === "b") return "tier-b";
  if (ch === "c") return "tier-c";
  if (ch === "d") return "tier-d";
  return "tier-f";
}

function nowTimeLabel(): string {
  const d = new Date();
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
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

  private reportNavBtn: HTMLButtonElement = document.createElement("button");
  private reportEnvEl: HTMLElement = document.createElement("div");
  private reportStatusEl: HTMLElement = document.createElement("div");
  private reportTableWrapEl: HTMLElement = document.createElement("div");
  private reportCopyBtn: HTMLButtonElement = document.createElement("button");
  private reportEntries: BenchReportEntry[] = [];
  private latestHw: BenchHardwareInfo | null = null;
  private latestEnvLines: string[] = [];

  private running = false;
  private runningSuite: BenchSuite | null = null;
  private activeSuite: BenchSuite = "tts";
  private suiteOutputs = new Map<BenchSuite, SuiteOutputState>();
  private soliView: SoliBenchView | null = null;
  private soliMounted = false;

  private audioCtx: AudioContext | null = null;
  private nextStartTime = 0;
  private activeSources: AudioBufferSourceNode[] = [];
  private audioChain: Promise<void> = Promise.resolve();
  private lifecycle = new DisposableBag();
  private copyResetTimer = new ScopedTimer(this.lifecycle);
  private reportCopyResetTimer = new ScopedTimer(this.lifecycle);

  public mount(container: HTMLElement, ctx: WindowHostContext): void {
    this.ctx = ctx;
    this.lifecycle = new DisposableBag();
    this.copyResetTimer = new ScopedTimer(this.lifecycle);
    this.reportCopyResetTimer = new ScopedTimer(this.lifecycle);
    this.runButtons = [];
    this.suiteOutputs.clear();
    for (const meta of RUNTIME_SUITES) {
      this.suiteOutputs.set(meta.suite, createEmptyOutputState(meta));
    }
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

  private getSuiteState(suite: BenchSuite): SuiteOutputState {
    let st = this.suiteOutputs.get(suite);
    if (!st) {
      st = createEmptyOutputState(RUNTIME_SUITES.find((m) => m.suite === suite));
      this.suiteOutputs.set(suite, st);
    }
    return st;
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
    this.activeSuite = initialMeta?.suite ?? "tts";

    const runtimePane = document.createElement("div");
    runtimePane.className = "wb-settings-pane";
    const {
      headerEl: runtimeHeader,
      titleEl: runtimeTitle,
      subEl: runtimeSub,
      categoryEl: runtimeCategory,
      targetEl: runtimeTarget,
    } = this.buildPaneHeader(
      initialMeta?.title ?? "TTS Suite",
      initialMeta?.subtitle ?? "",
      initialMeta?.category ?? "Bench",
      initialMeta?.target ?? "",
    );
    runtimePane.appendChild(runtimeHeader);

    const { runBtn, optRow } = this.buildRuntimeControls(
      runtimePane,
      initialMeta?.runLabel ?? "Run TTS Suite",
    );
    optRow.classList.toggle("hidden", !(initialMeta?.hasAudioOption ?? false));
    this.buildRuntimeOutputBody(runtimePane);
    this.renderSuiteOutput(this.activeSuite);

    const soliPane = document.createElement("div");
    soliPane.className = "wb-settings-pane hidden";
    const { headerEl: soliHeader } = this.buildPaneHeader(
      "Soli-Bench",
      "Multi-turn stateful Klondike decision loop testing rule discipline, planning, and loop stability.",
      "Endurance / Loop Eval",
      "QUALIFIED · Grade >= B (use Smoke5 or Bench20 for official grade)",
    );
    const soliHost = document.createElement("div");
    soliPane.append(soliHeader, soliHost);

    const reportPane = this.buildReportPane();
    reportPane.classList.add("hidden");

    this.buildSidebarNav({
      sidebar,
      reportPane,
      runtimePane,
      soliPane,
      soliHost,
      runtimeTitle,
      runtimeSub,
      runtimeCategory,
      runtimeTarget,
      runBtn,
      optRow,
    });

    const contentWrap = document.createElement("div");
    contentWrap.className = "wb-settings-content";
    const scrollBody = document.createElement("div");
    scrollBody.className = "wb-settings-scroll";
    scrollBody.append(runtimePane, soliPane, reportPane);
    contentWrap.appendChild(scrollBody);
    layout.append(sidebar, contentWrap);
    card.appendChild(layout);
    return card;
  }

  private buildPaneHeader(
    title: string,
    subtitle: string,
    category: string,
    target: string,
  ): {
    headerEl: HTMLElement;
    titleEl: HTMLElement;
    subEl: HTMLElement;
    categoryEl: HTMLElement;
    targetEl: HTMLElement;
  } {
    const headerEl = document.createElement("div");
    headerEl.className = "wb-settings-pane-header";
    const titleEl = document.createElement("h2");
    titleEl.className = "wb-view-title";
    titleEl.textContent = title;
    const subEl = document.createElement("p");
    subEl.className = "wb-view-subtitle";
    subEl.textContent = subtitle;

    const metaStrip = document.createElement("div");
    metaStrip.className = "bench-meta-strip";

    const catPill = document.createElement("span");
    catPill.className = "bench-meta-pill";
    const catStrong = document.createElement("strong");
    catStrong.textContent = "Type:";
    const categoryEl = document.createElement("span");
    categoryEl.textContent = category;
    catPill.append(catStrong, categoryEl);

    const targetPill = document.createElement("span");
    targetPill.className = "bench-meta-pill target";
    const targetStrong = document.createElement("strong");
    targetStrong.textContent = "Target:";
    const targetEl = document.createElement("span");
    targetEl.textContent = target;
    targetPill.append(targetStrong, targetEl);

    metaStrip.append(catPill, targetPill);
    headerEl.append(titleEl, subEl, metaStrip);
    return { headerEl, titleEl, subEl, categoryEl, targetEl };
  }

  private buildReportPane(): HTMLDivElement {
    const pane = document.createElement("div");
    pane.className = "wb-settings-pane";
    const { headerEl } = this.buildPaneHeader(
      "Benchmark Report",
      "Unified session ledger accumulating every completed test so you can compare models side by side.",
      "Unified Report",
      "Run tests from the sidebar; every completed run logs here automatically",
    );

    const controls = document.createElement("div");
    controls.className = "bench-controls";

    this.reportCopyBtn = makeIconButton(
      () => Icons.copy(12),
      "Copy Full Report",
      "Copy the unified Markdown report with executive comparison table and full test details",
      () => void this.copyFullReport(),
    );
    this.reportCopyBtn.disabled = true;

    const clearBtn = document.createElement("button");
    clearBtn.type = "button";
    clearBtn.className = "wg-btn wg-btn-ghost";
    clearBtn.textContent = "Clear Report";
    clearBtn.onclick = () => {
      this.reportEntries = [];
      this.renderReportTable();
      this.reportStatusEl.textContent = "Report cleared. Run any bench tab to capture new entries.";
    };

    controls.append(this.reportCopyBtn, clearBtn);

    this.reportEnvEl = document.createElement("div");
    this.reportEnvEl.className = "bench-env hidden";

    this.reportStatusEl = document.createElement("div");
    this.reportStatusEl.className = "bench-status";
    this.reportStatusEl.textContent =
      "Every completed test (TTS, LLM, Tool Call, E2E, Ranker, Solitaire) accumulates here automatically.";

    this.reportTableWrapEl = document.createElement("div");
    this.reportTableWrapEl.className = "bench-results";
    this.renderReportTable();

    pane.append(headerEl, controls, this.reportEnvEl, this.reportStatusEl, this.reportTableWrapEl);
    return pane;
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
    reportPane: HTMLElement;
    runtimePane: HTMLElement;
    soliPane: HTMLElement;
    soliHost: HTMLElement;
    runtimeTitle: HTMLElement;
    runtimeSub: HTMLElement;
    runtimeCategory: HTMLElement;
    runtimeTarget: HTMLElement;
    runBtn: HTMLButtonElement;
    optRow: HTMLElement;
  }): void {
    const navBtns: HTMLButtonElement[] = [];
    const setActiveNav = (activeBtn: HTMLButtonElement): void => {
      for (const b of navBtns) {
        b.classList.toggle("active", b === activeBtn);
      }
    };
    const showOnly = (target: HTMLElement): void => {
      opts.runtimePane.classList.toggle("hidden", target !== opts.runtimePane);
      opts.soliPane.classList.toggle("hidden", target !== opts.soliPane);
      opts.reportPane.classList.toggle("hidden", target !== opts.reportPane);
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
        showOnly(opts.runtimePane);
        opts.runtimeTitle.textContent = meta.title;
        opts.runtimeSub.textContent = meta.subtitle;
        opts.runtimeCategory.textContent = meta.category;
        opts.runtimeTarget.textContent = meta.target;
        opts.runBtn.textContent = meta.runLabel;
        opts.optRow.classList.toggle("hidden", !meta.hasAudioOption);
        this.renderSuiteOutput(meta.suite);
      };
      navBtns.push(btn);
      opts.sidebar.appendChild(btn);
    }

    const soliTabBtn = document.createElement("button");
    soliTabBtn.type = "button";
    soliTabBtn.className = "wb-settings-nav-btn";
    soliTabBtn.textContent = "Solitaire";
    soliTabBtn.onclick = () => {
      setActiveNav(soliTabBtn);
      showOnly(opts.soliPane);
      if (!this.soliMounted) {
        this.soliMounted = true;
        this.soliView = new SoliBenchView(
          (busy) => this.ctx?.setBusy(busy),
          (summary) => this.recordSolitaireEntry(summary),
        );
        this.soliView.mount(opts.soliHost);
      } else {
        void this.soliView?.refreshProviderGate();
      }
    };
    navBtns.push(soliTabBtn);
    opts.sidebar.appendChild(soliTabBtn);

    this.reportNavBtn = document.createElement("button");
    this.reportNavBtn.type = "button";
    this.reportNavBtn.className = "wb-settings-nav-btn";
    this.reportNavBtn.textContent = "Report";
    this.reportNavBtn.onclick = () => {
      setActiveNav(this.reportNavBtn);
      showOnly(opts.reportPane);
      this.renderReportTable();
    };
    navBtns.push(this.reportNavBtn);
    opts.sidebar.appendChild(this.reportNavBtn);
  }

  private buildRuntimeOutputBody(runtimePane: HTMLElement): void {
    this.envEl = document.createElement("div");
    this.envEl.className = "bench-env hidden";

    this.statusEl = document.createElement("div");
    this.statusEl.className = "bench-status";
    this.statusEl.setAttribute("role", "status");
    this.statusEl.setAttribute("aria-live", "polite");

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
      "Copy hardware block and Markdown metric table for this test",
      () => void this.copyResults(),
    );
    this.copyBtn.disabled = true;

    const clearBtn = document.createElement("button");
    clearBtn.type = "button";
    clearBtn.className = "wg-btn wg-btn-ghost";
    clearBtn.textContent = "Clear";
    clearBtn.onclick = () => this.clearSuiteOutput(this.activeSuite);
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

  private clearSuiteOutput(suite: BenchSuite): void {
    const meta = RUNTIME_SUITES.find((m) => m.suite === suite);
    this.suiteOutputs.set(suite, createEmptyOutputState(meta));
    if (this.activeSuite === suite) {
      this.renderSuiteOutput(suite);
    }
  }

  private renderSuiteOutput(suite: BenchSuite): void {
    const st = this.getSuiteState(suite);
    if (st.envLines.length > 0) {
      this.envEl.textContent = st.envLines.join("\n");
      this.envEl.classList.remove("hidden");
    } else {
      this.envEl.textContent = "";
      this.envEl.classList.add("hidden");
    }

    const isThisRunning = this.running && this.runningSuite === suite;
    this.progressWrapEl.classList.toggle("hidden", !isThisRunning);
    if (isThisRunning) {
      setStatusWithSpinner(this.statusEl, st.statusText, true);
    } else {
      this.statusEl.textContent = st.statusText;
    }

    this.tableWrapEl.innerHTML = "";
    this.detailsEl.innerHTML = "";
    if (st.headers.length > 0) {
      this.ensureTable(st.headers);
    }
    for (const row of st.rows) {
      this.appendTableRowDom(st.headers, row.pass, row.cols, row.detail);
    }
    this.copyBtn.disabled = st.rows.length === 0;
  }

  private setRunning(active: boolean, suite: BenchSuite | null = null): void {
    this.running = active;
    this.runningSuite = active ? suite : null;
    this.ctx?.setBusy(active);
    this.progressWrapEl.classList.toggle("hidden", !(active && this.activeSuite === suite));
    for (const btn of this.runButtons) {
      btn.disabled = active;
    }
    this.stopBtn.disabled = !active;
  }

  private async stop(): Promise<void> {
    this.stopAudio();
    if (this.runningSuite !== null) {
      this.getSuiteState(this.runningSuite).statusText = "Stopping benchmark...";
    }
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

  private recordEnvironment(suite: BenchSuite, hw: BenchHardwareInfo): void {
    this.latestHw = hw;
    const lines = [
      `CPU: ${hw.cpuModel} (${hw.physicalCores}C/${hw.logicalCores}T, ${hw.simd}, ${hw.osArch})`,
      `TTS: ${hw.skin} | ${hw.ttsModel} (${hw.ttsQuant}) | steer=${hw.ttsSteerMode} hybrid=${hw.ttsHybridMode} dsp=${hw.ttsDsp}`,
      `LLM: ${hw.llmProvider} | ${hw.llmModel} | backend=${hw.llmBackend}`,
    ];
    this.latestEnvLines = lines;
    this.getSuiteState(suite).envLines = lines;

    this.reportEnvEl.textContent = lines.join("\n");
    this.reportEnvEl.classList.remove("hidden");

    if (this.activeSuite === suite) {
      this.envEl.textContent = lines.join("\n");
      this.envEl.classList.remove("hidden");
    }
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

  private appendTableRowDom(
    headers: string[],
    pass: string,
    cols: string[],
    detail?: string,
  ): void {
    const tbody = this.ensureTable(headers.length > 0 ? headers : cols);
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
    this.copyBtn.disabled = false;

    if (detail !== undefined && detail !== "") {
      const note = document.createElement("div");
      note.className = "bench-row-detail";
      const strong = document.createElement("strong");
      strong.textContent = `${pass}: `;
      note.appendChild(strong);
      note.appendChild(document.createTextNode(detail));
      this.detailsEl.appendChild(note);
    }
  }

  private async runSuite(suite: BenchSuite): Promise<void> {
    if (this.running) {
      return;
    }
    this.stopAudio();
    this.clearSuiteOutput(suite);
    const st = this.getSuiteState(suite);
    st.statusText = `Starting ${suite.toUpperCase()} benchmark...`;
    this.setRunning(true, suite);
    if (this.activeSuite === suite) {
      this.renderSuiteOutput(suite);
    }

    const onEvent = new Channel<BenchEvent>();
    onEvent.onmessage = (msg) => {
      const cur = this.getSuiteState(suite);
      if (msg.event === "environment") {
        this.recordEnvironment(suite, msg.hw);
      } else if (msg.event === "tableHeader") {
        cur.headers = msg.columns;
        if (this.activeSuite === suite) {
          this.ensureTable(msg.columns);
        }
      } else if (msg.event === "tableRow") {
        cur.rows.push({ pass: msg.pass, cols: msg.cols, detail: msg.detail });
        if (msg.detail !== undefined && msg.detail !== "") {
          cur.mdDetails.push(`- **${msg.pass}:** ${msg.detail.replace(/\n/g, " | ")}`);
        }
        if (this.activeSuite === suite) {
          this.appendTableRowDom(cur.headers, msg.pass, msg.cols, msg.detail);
        }
      } else if (msg.event === "progress") {
        cur.statusText = `${msg.step}: ${msg.detail}`;
        if (this.activeSuite === suite) {
          setStatusWithSpinner(this.statusEl, cur.statusText, true);
        }
      } else if (msg.event === "audioChunk") {
        this.enqueueWavChunk(msg.wav_base64);
      }
    };

    try {
      let summary: BenchSummary;
      if (suite === "tts") {
        summary = await invoke<BenchSummary>("bench_run_tts", {
          playAudio: this.playAudioCb.checked,
          compareQ40: false,
          onEvent,
        });
      } else if (suite === "llm") {
        summary = await invoke<BenchSummary>("bench_run_llm", { onEvent });
      } else if (suite === "tools") {
        summary = await invoke<BenchSummary>("bench_run_tools", { onEvent });
      } else if (suite === "ranker") {
        summary = await invoke<BenchSummary>("bench_run_ranker", { onEvent });
      } else {
        summary = await invoke<BenchSummary>("bench_run_e2e", {
          playAudio: this.playAudioCb.checked,
          onEvent,
        });
      }
      const cur = this.getSuiteState(suite);
      cur.statusText = summary.cancelled
        ? `Cancelled after ${summary.totalMs} ms.`
        : `Done (${summary.suite.toUpperCase()}) in ${summary.totalMs} ms.`;
      if (!summary.cancelled && cur.rows.length > 0) {
        this.recordRuntimeEntry(suite, cur, summary.totalMs);
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      this.getSuiteState(suite).statusText = `Error: ${msg}`;
    } finally {
      this.setRunning(false, null);
      if (this.activeSuite === suite) {
        this.renderSuiteOutput(suite);
      }
    }
  }

  private recordRuntimeEntry(suite: BenchSuite, st: SuiteOutputState, totalMs: number): void {
    const meta = RUNTIME_SUITES.find((m) => m.suite === suite);
    const suiteLabel = meta?.navLabel ?? suite.toUpperCase();
    const category = meta?.category ?? "Bench";
    const hw = this.latestHw;
    const modelLabel =
      suite === "tts"
        ? hw
          ? `${hw.ttsModel} (${hw.ttsQuant})`
          : "Pocket TTS"
        : suite === "ranker"
          ? st.rows[0]?.cols[1] ?? "ONNX Ranker"
          : hw
            ? `${hw.llmModel} (${hw.llmBackend})`
            : "Active LLM";

    let badgeText = "DONE";
    let tierClass = "tier-pass";
    let headline = `${st.rows.length} pass(es) · ${totalMs} ms`;

    if (suite === "tools") {
      const gradeRow = st.rows.at(-1)?.cols;
      const letter = gradeRow?.[6] ?? "F";
      const score = gradeRow?.[5] ?? "0/100";
      const passRate = gradeRow?.[1] ?? "";
      const p95 = gradeRow?.[4] ?? "";
      const parser = gradeRow?.[3] ?? "";
      badgeText = `${letter} (${score})`;
      tierClass = letterToTierClass(letter);
      headline = `${passRate} · ${p95} · ${parser}`;
    } else if (suite === "llm") {
      const plainRow = st.rows[0]?.cols;
      const emoRow = st.rows[1]?.cols;
      const genTps = plainRow?.[4] ?? "--";
      const tags = emoRow?.[6] ?? "n/a";
      const tagsPass = tags.includes("PASS");
      badgeText = tagsPass ? "PASS" : "WARN";
      tierClass = tagsPass ? "tier-pass" : "tier-warn";
      headline = `Gen ${genTps} t/s · Tags ${tags} · ${totalMs} ms`;
    } else if (suite === "tts") {
      const warmRow = st.rows[1]?.cols ?? st.rows[0]?.cols;
      const ttfa = warmRow?.[2] ?? "--";
      const rtf = warmRow?.[5] ?? "--";
      const speed = warmRow?.[6] ?? "--";
      badgeText = "PASS";
      tierClass = "tier-pass";
      headline = `Warm TTFA ${ttfa} · RTF ${rtf} (${speed})`;
    } else if (suite === "e2e") {
      const lastRow = st.rows.at(-1)?.cols;
      badgeText = "PASS";
      tierClass = "tier-pass";
      headline = `Total ${totalMs} ms · ${lastRow?.[0] ?? "E2E"}`;
    } else if (suite === "ranker") {
      badgeText = "PASS";
      tierClass = "tier-pass";
      headline = `${st.rows.length} checks · ${totalMs} ms`;
    }

    const mdLines = [`### ${suiteLabel} — ${modelLabel} (${badgeText})`];
    if (st.headers.length > 0) {
      mdLines.push(`| ${st.headers.join(" | ")} |`);
      mdLines.push(`| ${st.headers.map(() => "---").join(" | ")} |`);
    }
    for (const r of st.rows) {
      mdLines.push(`| ${r.cols.join(" | ")} |`);
    }
    if (st.mdDetails.length > 0) {
      mdLines.push("", ...st.mdDetails);
    }

    this.reportEntries.push({
      timestamp: nowTimeLabel(),
      suiteLabel,
      category,
      modelLabel,
      headline,
      badgeText,
      tierClass,
      markdownSection: mdLines.join("\n"),
    });
    this.renderReportTable();
  }

  private recordSolitaireEntry(summary: RunSummary): void {
    const prov = summary.grade.provisional ? " · Prov" : "";
    const badgeText = `${summary.grade.letter} (${summary.grade.score}/100${prov})`;
    const tierClass = letterToTierClass(summary.grade.letter);
    const headline = `${summary.qualification.verdict} · Avg ${summary.avg_foundation_cards.toFixed(1)}/52 · Illegal ${(summary.metrics.illegal_move_rate * 100).toFixed(1)}% · P95 ${summary.metrics.latency_p95_ms} ms`;

    const bd = summary.grade.breakdown;
    const mdLines = [
      `### Solitaire — ${summary.player_label} (${badgeText})`,
      "| Verdict | Grade | Deals | Avg Foundations | Illegal Rate | Cycle Rate | P95 Latency |",
      "| --- | --- | --- | --- | --- | --- | --- |",
      `| ${summary.qualification.verdict} | ${badgeText} | ${summary.games.length} | ${summary.avg_foundation_cards.toFixed(1)} / 52 | ${(summary.metrics.illegal_move_rate * 100).toFixed(2)}% | ${(summary.metrics.cycle_stagnation_rate * 100).toFixed(1)}% | ${summary.metrics.latency_p95_ms} ms |`,
      "",
      `- **Breakdown:** Validity ${bd.validity.toFixed(1)}/35 · Progress ${bd.progress.toFixed(1)}/35 · Stability ${bd.stability.toFixed(1)}/15 · Speed ${bd.speed.toFixed(1)}/15`,
    ];

    this.reportEntries.push({
      timestamp: nowTimeLabel(),
      suiteLabel: "Solitaire",
      category: "Endurance / Loop Eval",
      modelLabel: summary.player_label,
      headline,
      badgeText,
      tierClass,
      markdownSection: mdLines.join("\n"),
    });
    this.renderReportTable();
  }

  private renderReportTable(): void {
    this.reportNavBtn.textContent =
      this.reportEntries.length > 0 ? `Report (${this.reportEntries.length})` : "Report";
    this.reportCopyBtn.disabled = this.reportEntries.length === 0;
    this.reportTableWrapEl.innerHTML = "";

    if (this.reportEntries.length === 0) {
      const empty = document.createElement("div");
      empty.className = "bench-report-empty";
      empty.textContent =
        "No benchmark entries recorded yet. Run any test from the sidebar — every completed run accumulates here for side-by-side comparison and Markdown export.";
      this.reportTableWrapEl.appendChild(empty);
      return;
    }

    const table = document.createElement("table");
    table.className = "bench-table";
    const thead = document.createElement("thead");
    const headRow = document.createElement("tr");
    for (const col of ["Time", "Test", "Model / Profile", "Key Metrics", "Grade / Status"]) {
      const th = document.createElement("th");
      th.textContent = col;
      headRow.appendChild(th);
    }
    thead.appendChild(headRow);

    const tbody = document.createElement("tbody");
    for (const entry of this.reportEntries) {
      const tr = document.createElement("tr");

      const tdTime = document.createElement("td");
      tdTime.textContent = entry.timestamp;

      const tdTest = document.createElement("td");
      tdTest.className = "bench-cell-label";
      tdTest.textContent = entry.suiteLabel;
      tdTest.title = entry.category;

      const tdModel = document.createElement("td");
      tdModel.textContent = entry.modelLabel;

      const tdMetrics = document.createElement("td");
      tdMetrics.textContent = entry.headline;

      const tdBadge = document.createElement("td");
      const badge = document.createElement("span");
      badge.className = `bench-report-badge ${entry.tierClass}`;
      badge.textContent = entry.badgeText;
      tdBadge.appendChild(badge);

      tr.append(tdTime, tdTest, tdModel, tdMetrics, tdBadge);
      tbody.appendChild(tr);
    }

    table.append(thead, tbody);
    this.reportTableWrapEl.appendChild(table);
  }

  private async copyFullReport(): Promise<void> {
    if (this.reportEntries.length === 0) {
      return;
    }
    const lines: string[] = ["# Word Gremlin Benchmark Report", ""];
    if (this.latestEnvLines.length > 0) {
      lines.push("## Environment", ...this.latestEnvLines.map((l) => `- ${l}`), "");
    }
    lines.push(
      "## Summary Comparison",
      "| Time | Test | Category | Model / Profile | Key Metrics | Grade / Status |",
      "| --- | --- | --- | --- | --- | --- |",
    );
    for (const e of this.reportEntries) {
      lines.push(
        `| ${e.timestamp} | ${e.suiteLabel} | ${e.category} | ${e.modelLabel} | ${e.headline} | ${e.badgeText} |`,
      );
    }
    lines.push("", "## Detailed Entries", "");
    for (const e of this.reportEntries) {
      lines.push(e.markdownSection, "");
    }

    try {
      await navigator.clipboard.writeText(lines.join("\n"));
      const prev = this.reportCopyBtn.lastChild;
      if (prev) {
        prev.textContent = "Copied";
      }
      this.reportCopyResetTimer.schedule(1200, () => {
        if (prev) {
          prev.textContent = "Copy Full Report";
        }
      });
    } catch (err) {
      logIpcError("bench.copyFullReport", err);
      this.reportStatusEl.textContent = "Clipboard copy failed.";
    }
  }

  private async copyResults(): Promise<void> {
    const st = this.getSuiteState(this.activeSuite);
    if (st.rows.length === 0) {
      return;
    }
    const lines: string[] = [];
    if (st.envLines.length > 0) {
      lines.push(...st.envLines.map((l) => `- ${l}`), "");
    }
    if (st.headers.length > 0) {
      lines.push(`| ${st.headers.join(" | ")} |`);
      lines.push(`| ${st.headers.map(() => "---").join(" | ")} |`);
    }
    for (const r of st.rows) {
      lines.push(`| ${r.cols.join(" | ")} |`);
    }
    if (st.mdDetails.length > 0) {
      lines.push("", ...st.mdDetails);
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
    } catch (err) {
      logIpcError("bench.copyResults", err);
      this.statusEl.textContent = "Clipboard copy failed.";
    }
  }
}
