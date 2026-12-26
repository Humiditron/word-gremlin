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
import { DisposableBag, ScopedTimer } from "../lifecycle";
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

function svgIcon(pathD: string): SVGSVGElement {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("width", "12");
  svg.setAttribute("height", "12");
  svg.setAttribute("fill", "none");
  svg.setAttribute("stroke", "currentColor");
  svg.setAttribute("stroke-width", "2");
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  svg.classList.add("bench-icon");
  const path = document.createElementNS(ns, "path");
  path.setAttribute("d", pathD);
  svg.appendChild(path);
  return svg;
}

function makeIconButton(
  iconPath: string,
  label: string,
  titleText: string,
  onClick: () => void,
): HTMLButtonElement {
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "wg-btn wg-btn-ghost bench-btn";
  btn.title = titleText;
  btn.appendChild(svgIcon(iconPath));
  btn.appendChild(document.createTextNode(label));
  btn.onclick = onClick;
  return btn;
}

const ICONS = {
  gauge: "M12 14l4-4M3.34 19a10 10 0 1 1 17.32 0",
  wave: "M2 12h2l3-7 4 14 3-7h2l2-3 2 3h2",
  scale: "M12 3v18M5 7h14M5 7l-2 7h4l-2-7M19 7l-2 7h4l-2-7",
  cpu: "M9 9h6v6H9zM9 1v3M15 1v3M9 20v3M15 20v3M20 9h3M20 14h3M1 9h3M1 14h3",
  play: "M5 3l14 9-14 9V3z",
  stop: "M6 6h12v12H6z",
  copy: "M8 8h10v12H8zM6 16H4V4h10v2",
};

export class BenchWidget implements PanelWidget {
  public readonly id = "benchmark";
  public readonly defaultTitle = "Word Gremlin — Runtime Benchmarks";
  public readonly displayTitle = "Runtime Benchmarks";
  public readonly icon = (): SVGSVGElement => svgIcon(ICONS.gauge);

  private ctx: WindowHostContext | null = null;
  private rootEl: HTMLElement | null = null;
  private envEl!: HTMLElement;
  private statusEl!: HTMLElement;
  private progressWrapEl!: HTMLDivElement;
  private progressFillEl!: HTMLDivElement;
  private tableWrapEl!: HTMLElement;
  private detailsEl!: HTMLElement;
  private playAudioCb!: HTMLInputElement;
  private runButtons: HTMLButtonElement[] = [];
  private stopBtn!: HTMLButtonElement;
  private copyBtn!: HTMLButtonElement;
  private running = false;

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
    if (this.running) {
      await this.stop();
    } else {
      this.stopAudio();
    }
    if (this.audioCtx) {
      const ctx = this.audioCtx;
      this.audioCtx = null;
      try {
        await ctx.close();
      } catch {
        // Ignore already-closed audio context.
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

    const controls = document.createElement("div");
    controls.className = "bench-controls";
    const addRun = (icon: string, label: string, tip: string, suite: BenchSuite) => {
      const btn = makeIconButton(icon, label, tip, () => void this.runSuite(suite));
      this.runButtons.push(btn);
      controls.appendChild(btn);
    };
    addRun(ICONS.wave, "TTS Suite", "Cold, Warm, and Neutral passes on active quant", "tts");
    addRun(
      ICONS.scale,
      "Q8 vs Q4",
      "Compare Q8_0 and Q4_0 side-by-side (expressive skins)",
      "tts-ab",
    );
    addRun(ICONS.cpu, "LLM Bench", "Exact llama.cpp timings + prosody tag check", "llm");
    addRun(ICONS.play, "E2E", "Combined LLM -> TTS prompt-to-audio benchmark", "e2e");
    addRun(ICONS.scale, "Ranker", "Benchmark active Tier 1.5 ONNX decision ranker", "ranker");

    this.stopBtn = makeIconButton(ICONS.stop, "Stop", "Cancel active benchmark", () => {
      void this.stop();
    });
    this.stopBtn.disabled = true;
    controls.appendChild(this.stopBtn);
    card.appendChild(controls);

    const optRow = document.createElement("label");
    optRow.className = "bench-opt-row";
    this.playAudioCb = document.createElement("input");
    this.playAudioCb.type = "checkbox";
    this.playAudioCb.checked = true;
    const optSpan = document.createElement("span");
    optSpan.textContent = "Play audio live during TTS / E2E";
    optRow.appendChild(this.playAudioCb);
    optRow.appendChild(optSpan);
    card.appendChild(optRow);

    this.envEl = document.createElement("div");
    this.envEl.className = "bench-env hidden";
    card.appendChild(this.envEl);

    this.statusEl = document.createElement("div");
    this.statusEl.className = "bench-status";
    this.statusEl.setAttribute("role", "status");
    this.statusEl.setAttribute("aria-live", "polite");
    this.statusEl.textContent = "Ready. Choose a suite above to measure live local latency.";
    card.appendChild(this.statusEl);

    this.progressWrapEl = document.createElement("div");
    this.progressWrapEl.className = "wg-progress hidden";
    const progressTrack = document.createElement("div");
    progressTrack.className = "wg-progress-track";
    this.progressFillEl = document.createElement("div");
    this.progressFillEl.className = "wg-progress-fill indeterminate";
    progressTrack.appendChild(this.progressFillEl);
    this.progressWrapEl.appendChild(progressTrack);
    card.appendChild(this.progressWrapEl);

    this.tableWrapEl = document.createElement("div");
    this.tableWrapEl.className = "bench-results";
    card.appendChild(this.tableWrapEl);

    this.detailsEl = document.createElement("div");
    this.detailsEl.className = "bench-details";
    card.appendChild(this.detailsEl);

    const footer = document.createElement("div");
    footer.className = "about-footer";
    this.copyBtn = makeIconButton(
      ICONS.copy,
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

    footer.appendChild(this.copyBtn);
    footer.appendChild(clearBtn);
    card.appendChild(footer);

    return card;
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
    } catch {
      // Ignore if no TTS stream is active.
    }
  }

  private stopAudio(): void {
    for (const src of this.activeSources) {
      try {
        src.stop();
        src.disconnect();
      } catch {
        // Ignore already-stopped nodes.
      }
    }
    this.activeSources = [];
    this.nextStartTime = 0;
  }

  private enqueueWavChunk(wavBase64: string): void {
    this.audioChain = this.audioChain
      .then(async () => {
        if (!this.audioCtx) {
          this.audioCtx = new AudioContext();
        }
        if (this.audioCtx.state === "suspended") {
          await this.audioCtx.resume();
        }
        const bin = atob(wavBase64);
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i += 1) {
          bytes[i] = bin.charCodeAt(i);
        }
        const decoded = await this.audioCtx.decodeAudioData(bytes.buffer.slice(0));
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
      .catch(() => {
        // Audio playback errors must not interrupt metric collection.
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
    } catch {
      this.statusEl.textContent = "Clipboard copy failed.";
    }
  }
}
