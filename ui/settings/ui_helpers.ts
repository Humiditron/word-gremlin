/*
######################################################
||                                                  ||
||  File:       ui_helpers.ts                       ||
||  Abstract:   Shared settings DOM builders.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { fireAndLog } from "../ipc_errors";
import type {
  GeocodeCandidate,
  GremlinState,
  LlmSettings,
  McpOverview,
  ModelDownloadProgress,
  ModelProfileStatus,
  RadioSettings,
  RemoteModelInfo,
  SaveLlmSettingsParams,
  SkinPreview,
  ThemeColorSettings,
  TtsDownloadProgress,
  TtsStatus,
  WeatherSettings,
} from "../types";

/**
 * Render status text with an optional inline profile-themed monochrome spinner.
 *
 * @param el - Target status container element.
 * @param text - Status message text to display.
 * @param spinning - Whether to prepend an animated monochrome spinner icon.
 */
export function setStatusWithSpinner(el: HTMLElement, text: string, spinning: boolean): void {
  if (spinning) {
    const existingText = el.querySelector<HTMLSpanElement>(".wg-busy-inline > .wg-busy-text");
    if (existingText) {
      existingText.textContent = text;
      return;
    }
    el.innerHTML = "";
    const wrap = document.createElement("span");
    wrap.className = "wg-busy-inline";
    wrap.appendChild(Icons.spinner(11));
    const textEl = document.createElement("span");
    textEl.className = "wg-busy-text";
    textEl.textContent = text;
    wrap.appendChild(textEl);
    el.appendChild(wrap);
  } else {
    el.textContent = text;
  }
}

export const ACTION_STATES = [
  "idle",
  "blink",
  "sniff",
  "thinking",
  "fixed",
  "smug",
  "casting",
  "drag",
] as const;

export interface ConfigHandlers {
  onListSkins: () => Promise<string[]>;
  onGetSkinPreview: (skinId: string) => Promise<SkinPreview>;
  onSelectSkin: (skinId: string) => Promise<void>;
  onSetSkinScale: (skinId: string, scale: number, persist: boolean) => Promise<void>;
  onSetClipboardWatch: (enabled: boolean) => Promise<void>;
  onSetAutoPaste: (enabled: boolean) => Promise<void>;
  onSetBubbleAutoHide: (seconds: number) => Promise<void>;
  onSetAllowWeb: (allow: boolean) => Promise<void>;
  onGetMcpOverview: () => Promise<McpOverview>;
  onSaveMcpSettings: (
    enabled: boolean,
    allowWeb: boolean,
    disabledServers: string[],
    disabledTools: string[],
  ) => Promise<McpOverview>;
  onAddMcpServer: (name: string, command: string, args: string[]) => Promise<McpOverview>;
  onRemoveMcpServer: (name: string) => Promise<McpOverview>;
  onSetStateFps: (stateName: string, fps: number) => Promise<void>;
  onDemoState?: (stateName: GremlinState, loops?: number) => void;
  onSaveThemeColor: (settings: ThemeColorSettings, persist: boolean) => Promise<void>;
  onSaveLlmSettings: (params: SaveLlmSettingsParams) => Promise<LlmSettings>;
  onListRemoteModels: (
    provider: string,
    baseUrl: string,
    apiKey: string,
    freeOnly: boolean,
    chatOnly: boolean,
  ) => Promise<RemoteModelInfo[]>;
  onSelectOrDownloadModel: (profileKey: string) => Promise<LlmSettings>;
  onInstallBackend: (backendName: string) => Promise<LlmSettings>;
  onListModelProfiles: () => Promise<ModelProfileStatus[]>;
  onSaveTtsSettings: (
    enabled: boolean,
    autoSpeak: boolean,
    voice: string,
    speed?: number | null,
    temperature?: number | null,
    samplerDecodeSteps?: number | null,
    noiseClamp?: number | null,
    eosThreshold?: number | null,
    expressiveEnabled?: boolean | null,
    dspProfile?: string | null,
    quant?: string | null,
    quantizeMimi?: boolean | null,
    randomizeSeed?: boolean | null,
  ) => Promise<TtsStatus>;
  onWarmupTts: () => Promise<TtsStatus>;
  onTestSpeak: (text: string, sourceId?: string) => Promise<void>;
  onSaveRadioSettings: (
    enabled: boolean,
    username: string,
    password: string,
    defaultStation: string,
    autostart: boolean,
    squelchOnSpeak: boolean,
  ) => Promise<RadioSettings>;
  onRelaunchRadio: () => Promise<RadioSettings>;
  onStopRadio: () => Promise<RadioSettings>;
  onSaveWeatherSettings: (
    latitude: number | null,
    longitude: number | null,
    placeLabel: string,
    unit: string,
  ) => Promise<WeatherSettings>;
  onLookupWeatherLocation: (query: string) => Promise<GeocodeCandidate[]>;
  onQuickInspect: () => Promise<void>;
  onShowLogs: () => Promise<void>;
  onStopSidecar: () => Promise<void>;
  onQuitApp: () => Promise<void>;
  onOpenBench?: () => void;
  onLayoutChange?: () => void;
  onSnapPreview?: (rawX: number, rawY: number) => { x: number; y: number } | null;
  onDragDelta?: (dx: number, dy: number, detach: boolean) => void;
  onPositionCommit?: (x: number, y: number) => void;
}

/**
 * Builds an always-open settings section container with a styled header.
 *
 * @param titleText - Visible section heading.
 * @param iconEl - Optional leading SVG icon element.
 * @returns The outer `<details>` element and its content `<body>` container.
 */
export function makeCollapsibleSection(
  titleText: string,
  iconEl?: SVGSVGElement,
): { details: HTMLDetailsElement; body: HTMLDivElement } {
  const details = document.createElement("details");
  details.className = "config-accordion";
  details.open = true;
  details.addEventListener("toggle", () => {
    if (!details.open) {
      details.open = true;
    }
  });
  const summary = document.createElement("summary");
  summary.className = "config-accordion-summary";
  summary.tabIndex = -1;
  if (iconEl) {
    summary.appendChild(iconEl);
  }
  summary.appendChild(document.createTextNode(titleText));
  const body = document.createElement("div");
  body.className = "config-section config-accordion-body";
  details.appendChild(summary);
  details.appendChild(body);
  return { details, body };
}

export function makeToggle(
  parent: HTMLElement,
  labelText: string,
  onChange: (val: boolean) => Promise<void> | void,
): HTMLInputElement {
  const label = document.createElement("label");
  label.className = "web-toggle-label";
  const input = document.createElement("input");
  input.type = "checkbox";
  input.onchange = () => fireAndLog(onChange(input.checked), `toggle(${labelText})`);
  const span = document.createElement("span");
  span.textContent = labelText;
  label.appendChild(input);
  label.appendChild(span);
  parent.appendChild(label);
  return input;
}

export function makeProgressBar(): { trackEl: HTMLDivElement; fillEl: HTMLDivElement } {
  const trackEl = document.createElement("div");
  trackEl.className = "download-progress-track hidden";
  const fillEl = document.createElement("div");
  fillEl.className = "download-progress-fill";
  trackEl.appendChild(fillEl);
  return { trackEl, fillEl };
}

export function setProgressBar(
  trackEl: HTMLDivElement | undefined,
  fillEl: HTMLDivElement | undefined,
  percent: number | null,
): void {
  if (!trackEl || !fillEl) {
    return;
  }
  trackEl.classList.remove("hidden");
  if (percent !== null) {
    fillEl.classList.remove("indeterminate");
    fillEl.style.width = `${Math.max(0, Math.min(100, percent))}%`;
  } else {
    fillEl.classList.add("indeterminate");
    fillEl.style.width = "40%";
  }
}

export function hideProgressBar(
  trackEl: HTMLDivElement | undefined,
  fillEl: HTMLDivElement | undefined,
): void {
  if (!trackEl || !fillEl) {
    return;
  }
  trackEl.classList.add("hidden");
  fillEl.classList.remove("indeterminate");
  fillEl.style.width = "0%";
}

export interface TuningSliderOptions {
  readonly parent: HTMLElement;
  readonly labelText: string;
  readonly min: number;
  readonly max: number;
  readonly step: number;
  readonly initial: number;
  readonly formatVal: (v: number) => string;
  readonly onCommit: (v: number) => void;
}

export function makeTuningSliderRow({
  parent,
  labelText,
  min,
  max,
  step,
  initial,
  formatVal,
  onCommit,
}: TuningSliderOptions): {
  row: HTMLDivElement;
  slider: HTMLInputElement;
  valEl: HTMLSpanElement;
} {
  const row = document.createElement("div");
  row.className = "tuning-slider-row";
  const lbl = document.createElement("span");
  lbl.textContent = labelText;
  const slider = document.createElement("input");
  slider.type = "range";
  slider.min = String(min);
  slider.max = String(max);
  slider.step = String(step);
  slider.value = String(initial);
  const valEl = document.createElement("span");
  valEl.className = "size-metric";
  valEl.textContent = formatVal(initial);

  slider.oninput = () => {
    valEl.textContent = formatVal(Number(slider.value));
  };
  slider.onchange = () => {
    const v = Number(slider.value);
    valEl.textContent = formatVal(v);
    onCommit(v);
  };

  row.appendChild(lbl);
  row.appendChild(slider);
  row.appendChild(valEl);
  parent.appendChild(row);
  return { row, slider, valEl };
}

export type { ModelDownloadProgress, TtsDownloadProgress };
