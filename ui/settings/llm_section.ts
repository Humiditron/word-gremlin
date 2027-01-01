/*
######################################################
||                                                  ||
||  File:       llm_section.ts                      ||
||  Abstract:   LLM & sidecar settings section.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { LatestRequestGate } from "../lifecycle";
import type {
  LlmSettings,
  ModelDownloadProgress,
  ModelProfileStatus,
  RemoteModelInfo,
  SaveLlmSettingsParams,
} from "../types";
import {
  type ConfigHandlers,
  hideProgressBar,
  makeCollapsibleSection,
  makeProgressBar,
  makeToggle,
  makeTuningSliderRow,
  setProgressBar,
  setStatusWithSpinner,
} from "./ui_helpers";

export class LlmSection {
  public readonly details: HTMLDetailsElement;
  private providerSelectEl: HTMLSelectElement = document.createElement("select");
  private localPanelEl: HTMLDivElement = document.createElement("div");
  private openaiPanelEl: HTMLDivElement = document.createElement("div");
  private backendSelectEl: HTMLSelectElement = document.createElement("select");
  private backendInstallBtnEl: HTMLButtonElement = document.createElement("button");
  private modelSelectEl: HTMLSelectElement = document.createElement("select");
  private modelBtnEl: HTMLButtonElement = document.createElement("button");
  private portInput: HTMLInputElement = document.createElement("input");
  private extraArgsInput: HTMLInputElement = document.createElement("input");
  private idleUnloadToggle: HTMLInputElement = document.createElement("input");
  private modelStatusEl: HTMLDivElement = document.createElement("div");
  private modelProgressTrackEl: HTMLDivElement = document.createElement("div");
  private modelProgressFillEl: HTMLDivElement = document.createElement("div");
  private remoteModelSelectEl: HTMLSelectElement = document.createElement("select");
  private remoteRefreshBtnEl: HTMLButtonElement = document.createElement("button");
  private showFreeRowEl: HTMLLabelElement = document.createElement("label");
  private showFreeInput: HTMLInputElement = document.createElement("input");
  private chatOnlyRowEl: HTMLLabelElement = document.createElement("label");
  private chatOnlyInput: HTMLInputElement = document.createElement("input");
  private remoteModelStatusEl: HTMLDivElement = document.createElement("div");
  private openaiKeyInput: HTMLInputElement = document.createElement("input");
  private openaiModelInput: HTMLInputElement = document.createElement("input");
  private openaiUrlInput: HTMLInputElement = document.createElement("input");

  private tempRowEl: HTMLDivElement = document.createElement("div");
  private tempSlider: HTMLInputElement = document.createElement("input");
  private tempValEl: HTMLSpanElement = document.createElement("span");
  private topkRowEl: HTMLDivElement = document.createElement("div");
  private topkSlider: HTMLInputElement = document.createElement("input");
  private topkValEl: HTMLSpanElement = document.createElement("span");
  private toppRowEl: HTMLDivElement = document.createElement("div");
  private toppSlider: HTMLInputElement = document.createElement("input");
  private toppValEl: HTMLSpanElement = document.createElement("span");
  private maxTokSlider: HTMLInputElement = document.createElement("input");
  private maxTokValEl: HTMLSpanElement = document.createElement("span");
  private thinkingRowEl: HTMLLabelElement = document.createElement("label");
  private thinkingInput: HTMLInputElement = document.createElement("input");
  private reasoningRowEl: HTMLDivElement = document.createElement("div");
  private reasoningSlider: HTMLInputElement = document.createElement("input");
  private reasoningValEl: HTMLSpanElement = document.createElement("span");
  private tuningNoteEl: HTMLDivElement = document.createElement("div");

  private llmSettings: LlmSettings | null = null;
  private localModels: ModelProfileStatus[] = [];
  private remoteModelsById = new Map<string, RemoteModelInfo>();
  private bodyEl: HTMLDivElement;
  private readonly remoteModelGate = new LatestRequestGate();
  private readonly saveGate = new LatestRequestGate();
  private busyDepth = 0;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("LLM & Models");
    this.details = details;
    this.bodyEl = body;
    this.build(body);
  }

  private pushBusy(): void {
    this.busyDepth += 1;
    this.bodyEl.classList.add("config-section-busy");
    this.bodyEl.setAttribute("aria-busy", "true");
  }

  private popBusy(): void {
    this.busyDepth = Math.max(0, this.busyDepth - 1);
    const busy = this.busyDepth > 0;
    this.bodyEl.classList.toggle("config-section-busy", busy);
    this.bodyEl.setAttribute("aria-busy", busy ? "true" : "false");
  }

  private build(llmSec: HTMLDivElement): void {
    llmSec.appendChild(this.buildProviderRow());
    llmSec.appendChild(this.buildLocalPanel());
    llmSec.appendChild(this.buildRemotePanel());
    this.buildSamplingControls(llmSec);
  }

  private buildProviderRow(): HTMLDivElement {
    const provRow = document.createElement("div");
    provRow.className = "config-row";
    const provLbl = document.createElement("span");
    provLbl.textContent = "Provider";
    this.providerSelectEl = document.createElement("select");
    this.providerSelectEl.className = "gremlin-select";
    for (const [val, label] of [
      ["local", "Local (llama.cpp)"],
      ["openrouter", "OpenRouter"],
      ["agnes", "Agnes AI"],
      ["gemini", "Google Gemini"],
    ] as const) {
      const opt = document.createElement("option");
      opt.value = val;
      opt.textContent = label;
      this.providerSelectEl.appendChild(opt);
    }
    this.providerSelectEl.onchange = () => {
      const prov = this.providerSelectEl.value;
      this.populateRemoteInputs(prov);
      this.populateSamplingInputs(prov);
      this.syncProviderPanels();
      void this.saveLlmConfig();
      if (prov !== "local") {
        void this.refreshRemoteModels();
      }
    };
    provRow.append(provLbl, this.providerSelectEl);
    return provRow;
  }

  private buildLocalPanel(): HTMLDivElement {
    this.localPanelEl = document.createElement("div");
    this.localPanelEl.className = "llm-subpanel";

    const backendRow = document.createElement("div");
    backendRow.className = "config-row";
    const backendLbl = document.createElement("span");
    backendLbl.textContent = "Backend";
    this.backendSelectEl = document.createElement("select");
    this.backendSelectEl.className = "gremlin-select";
    this.backendSelectEl.style.flex = "1";
    this.backendSelectEl.style.minWidth = "0";
    this.backendSelectEl.onchange = () => {
      this.syncLocalBackendAction();
      const selected = this.llmSettings?.backends?.find(
        (b) => b.name === this.backendSelectEl.value,
      );
      if (selected?.configured === true) {
        void this.saveLlmConfig();
      }
    };
    this.backendInstallBtnEl = document.createElement("button");
    this.backendInstallBtnEl.className = "gremlin-btn";
    this.backendInstallBtnEl.textContent = "Install";
    this.backendInstallBtnEl.onclick = () => void this.installSelectedBackend();
    backendRow.append(backendLbl, this.backendSelectEl, this.backendInstallBtnEl);

    const modelRow = document.createElement("div");
    modelRow.className = "config-row";
    const modelLbl = document.createElement("span");
    modelLbl.textContent = "Model";
    this.modelSelectEl = document.createElement("select");
    this.modelSelectEl.className = "gremlin-select";
    this.modelSelectEl.style.flex = "1";
    this.modelSelectEl.style.minWidth = "0";
    this.modelSelectEl.onchange = () => this.syncLocalModelAction();
    this.modelBtnEl = document.createElement("button");
    this.modelBtnEl.className = "gremlin-btn";
    this.modelBtnEl.textContent = "Use";
    this.modelBtnEl.title = "Activate or download selected GGUF model";
    this.modelBtnEl.onclick = () => void this.activateSelectedModel();
    modelRow.append(modelLbl, this.modelSelectEl, this.modelBtnEl);

    const portRow = this.buildLocalPortRow();
    const extraArgsRow = this.buildLocalExtraArgsRow();

    this.modelStatusEl = document.createElement("div");
    this.modelStatusEl.className = "config-status-text";
    this.modelStatusEl.textContent = "Add custom GGUFs in .word-gremlin/models.user.json.";
    const modelBar = makeProgressBar();
    this.modelProgressTrackEl = modelBar.trackEl;
    this.modelProgressFillEl = modelBar.fillEl;

    this.localPanelEl.append(backendRow, modelRow, portRow, extraArgsRow);
    this.idleUnloadToggle = makeToggle(
      this.localPanelEl,
      "Unload local LLM when idle (300s)",
      () => void this.saveLlmConfig(),
    );
    const idleLabel = this.idleUnloadToggle.closest("label");
    if (idleLabel) {
      idleLabel.title =
        "When checked, llama-server unloads after idle timeout to free RAM/VRAM. Uncheck to keep the local LLM resident with zero reload latency.";
    }
    this.localPanelEl.append(this.modelStatusEl, this.modelProgressTrackEl);
    return this.localPanelEl;
  }

  private buildLocalPortRow(): HTMLDivElement {
    const portRow = document.createElement("div");
    portRow.className = "config-row config-row-left";
    const portLbl = document.createElement("span");
    portLbl.textContent = "Port";
    this.portInput = document.createElement("input");
    this.portInput.type = "number";
    this.portInput.min = "1";
    this.portInput.max = "65535";
    this.portInput.step = "1";
    this.portInput.className = "config-input";
    this.portInput.placeholder = "8088";
    this.portInput.style.width = "96px";
    this.portInput.title = "Local llama-server TCP port (1-65535)";
    this.portInput.onchange = () => void this.saveLlmConfig();
    portRow.append(portLbl, this.portInput);
    return portRow;
  }

  private buildLocalExtraArgsRow(): HTMLDivElement {
    const argsRow = document.createElement("div");
    argsRow.className = "config-row";
    const argsLbl = document.createElement("span");
    argsLbl.textContent = "Extra Args";
    this.extraArgsInput = document.createElement("input");
    this.extraArgsInput.type = "text";
    this.extraArgsInput.className = "config-input";
    this.extraArgsInput.placeholder = "-ctk q8_0 -ctv q8_0 --prio -1";
    this.extraArgsInput.spellcheck = false;
    this.extraArgsInput.style.flex = "1";
    this.extraArgsInput.style.minWidth = "0";
    this.extraArgsInput.style.fontFamily = "monospace";
    this.extraArgsInput.title =
      "Extra CLI flags appended to llama-server (restarts sidecar on change)";
    this.extraArgsInput.onchange = () => void this.saveLlmConfig();
    argsRow.append(argsLbl, this.extraArgsInput);
    return argsRow;
  }

  private async installSelectedBackend(): Promise<void> {
    const backendName = this.backendSelectEl.value;
    if (backendName === "") {
      return;
    }
    this.backendInstallBtnEl.disabled = true;
    this.pushBusy();
    setStatusWithSpinner(
      this.modelStatusEl,
      `Fetching latest llama.cpp ${backendName} release...`,
      true,
    );
    try {
      const updated = await this.handlers.onInstallBackend(backendName);
      this.setLlmSettings(updated);
      this.modelStatusEl.textContent = `Installed & activated backend: ${updated.active_backend}`;
    } catch (err) {
      this.modelStatusEl.textContent = `Backend install error: ${String(err)}`;
    } finally {
      this.backendInstallBtnEl.disabled = false;
      this.popBusy();
    }
  }

  private async activateSelectedModel(): Promise<void> {
    const key = this.modelSelectEl.value;
    if (key === "") {
      return;
    }
    this.modelBtnEl.disabled = true;
    this.pushBusy();
    setStatusWithSpinner(this.modelStatusEl, "Checking / downloading model...", true);
    try {
      const updated = await this.handlers.onSelectOrDownloadModel(key);
      this.setLlmSettings(updated);
      const profiles = await this.handlers.onListModelProfiles();
      this.setModelProfiles(profiles);
      this.modelStatusEl.textContent = `Active: ${updated.active_model_filename}`;
    } catch (err) {
      this.modelStatusEl.textContent = `Error: ${String(err)}`;
      hideProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl);
    } finally {
      this.modelBtnEl.disabled = false;
      this.popBusy();
    }
  }

  private buildRemotePanel(): HTMLDivElement {
    this.openaiPanelEl = document.createElement("div");
    this.openaiPanelEl.className = "llm-subpanel hidden";

    const remoteModelRow = document.createElement("div");
    remoteModelRow.className = "config-row";
    this.remoteModelSelectEl = document.createElement("select");
    this.remoteModelSelectEl.className = "gremlin-select";
    this.remoteModelSelectEl.style.flex = "1";
    this.remoteModelSelectEl.style.minWidth = "0";
    this.remoteModelSelectEl.onchange = () => {
      const chosen = this.remoteModelSelectEl.value;
      if (chosen !== "") {
        this.openaiModelInput.value = chosen;
        this.applyModelDefaultsIfPresent(chosen);
        this.syncProviderPanels();
        void this.saveLlmConfig();
      }
    };
    this.remoteRefreshBtnEl = document.createElement("button");
    this.remoteRefreshBtnEl.type = "button";
    this.remoteRefreshBtnEl.className = "gremlin-btn";
    this.remoteRefreshBtnEl.appendChild(Icons.refresh(12));
    this.remoteRefreshBtnEl.title = "Fetch models from provider /v1/models";
    this.remoteRefreshBtnEl.setAttribute("aria-label", "Refresh remote models");
    this.remoteRefreshBtnEl.onclick = () => void this.refreshRemoteModels();
    remoteModelRow.append(this.remoteModelSelectEl, this.remoteRefreshBtnEl);

    const makeFilterCheck = (labelText: string, hidden = false) => {
      const label = document.createElement("label");
      label.className = hidden ? "web-toggle-label hidden" : "web-toggle-label";
      const input = document.createElement("input");
      input.type = "checkbox";
      input.checked = true;
      input.onchange = () => void this.refreshRemoteModels();
      const span = document.createElement("span");
      span.textContent = labelText;
      label.append(input, span);
      return { label, input };
    };
    const showFree = makeFilterCheck("Show :free");
    this.showFreeRowEl = showFree.label;
    this.showFreeInput = showFree.input;
    const chatOnly = makeFilterCheck("Chat models only", true);
    this.chatOnlyRowEl = chatOnly.label;
    this.chatOnlyInput = chatOnly.input;

    this.remoteModelStatusEl = document.createElement("div");
    this.remoteModelStatusEl.className = "config-status-text";

    this.openaiKeyInput = document.createElement("input");
    this.openaiKeyInput.type = "password";
    this.openaiKeyInput.className = "config-input";
    this.openaiKeyInput.placeholder = "API Key (or env var)";
    this.openaiModelInput = document.createElement("input");
    this.openaiModelInput.type = "text";
    this.openaiModelInput.className = "config-input";
    this.openaiModelInput.placeholder = "Model ID";
    this.openaiModelInput.oninput = () => this.syncProviderPanels();
    this.openaiUrlInput = document.createElement("input");
    this.openaiUrlInput.type = "text";
    this.openaiUrlInput.className = "config-input";
    this.openaiUrlInput.placeholder = "Base URL (https://.../v1)";
    const saveOpenAiBtn = document.createElement("button");
    saveOpenAiBtn.className = "gremlin-btn";
    saveOpenAiBtn.textContent = "Save Provider Config";
    saveOpenAiBtn.onclick = () => void this.saveLlmConfig();

    this.openaiPanelEl.append(
      remoteModelRow,
      this.showFreeRowEl,
      this.chatOnlyRowEl,
      this.remoteModelStatusEl,
      this.openaiKeyInput,
      this.openaiModelInput,
      this.openaiUrlInput,
      saveOpenAiBtn,
    );
    return this.openaiPanelEl;
  }

  private buildSamplingControls(llmSec: HTMLDivElement): void {
    const tuningTitle = document.createElement("div");
    tuningTitle.className = "mcp-subsection-title";
    tuningTitle.textContent = "Sampling & Generation";
    llmSec.appendChild(tuningTitle);

    const onSave = () => void this.saveLlmConfig();
    const tempRow = makeTuningSliderRow({
      parent: llmSec,
      labelText: "Temp",
      min: 0.0,
      max: 2.0,
      step: 0.05,
      initial: 0.3,
      formatVal: (v) => v.toFixed(2),
      onCommit: onSave,
    });
    this.tempRowEl = tempRow.row;
    this.tempSlider = tempRow.slider;
    this.tempValEl = tempRow.valEl;

    const topkRow = makeTuningSliderRow({
      parent: llmSec,
      labelText: "Top-K",
      min: 1,
      max: 200,
      step: 1,
      initial: 40,
      formatVal: (v) => String(Math.round(v)),
      onCommit: onSave,
    });
    this.topkRowEl = topkRow.row;
    this.topkSlider = topkRow.slider;
    this.topkValEl = topkRow.valEl;

    const toppRow = makeTuningSliderRow({
      parent: llmSec,
      labelText: "Top-P",
      min: 0.05,
      max: 1.0,
      step: 0.05,
      initial: 0.9,
      formatVal: (v) => v.toFixed(2),
      onCommit: onSave,
    });
    this.toppRowEl = toppRow.row;
    this.toppSlider = toppRow.slider;
    this.toppValEl = toppRow.valEl;

    const maxTokRow = makeTuningSliderRow({
      parent: llmSec,
      labelText: "Max Tok",
      min: 64,
      max: 8192,
      step: 64,
      initial: 512,
      formatVal: (v) => String(Math.round(v)),
      onCommit: onSave,
    });
    this.maxTokSlider = maxTokRow.slider;
    this.maxTokValEl = maxTokRow.valEl;

    this.thinkingRowEl = document.createElement("label");
    this.thinkingRowEl.className = "web-toggle-label";
    this.thinkingInput = document.createElement("input");
    this.thinkingInput.type = "checkbox";
    this.thinkingInput.checked = false;
    this.thinkingInput.onchange = () => {
      this.syncThinkingState();
      void this.saveLlmConfig();
    };
    const thinkingSpan = document.createElement("span");
    thinkingSpan.textContent = "Think (local reasoning)";
    this.thinkingRowEl.append(this.thinkingInput, thinkingSpan);
    llmSec.appendChild(this.thinkingRowEl);

    const reasoningRow = makeTuningSliderRow({
      parent: llmSec,
      labelText: "Budget",
      min: 0,
      max: 2048,
      step: 64,
      initial: 384,
      formatVal: (v) => (Math.round(v) === 0 ? "Off" : String(Math.round(v))),
      onCommit: onSave,
    });
    this.reasoningRowEl = reasoningRow.row;
    this.reasoningSlider = reasoningRow.slider;
    this.reasoningValEl = reasoningRow.valEl;

    this.tuningNoteEl = document.createElement("div");
    this.tuningNoteEl.className = "config-status-text llm-tuning-note";
    llmSec.appendChild(this.tuningNoteEl);
  }

  private formatBackendOption(b: LlmSettings["backends"][number]): { text: string; title: string } {
    const kind = b.n_gpu_layers > 0 ? "GPU" : "CPU";
    const ver = b.version?.trim() ?? "";
    let statusTag = "unavailable";
    if (b.available) {
      statusTag = ver !== "" ? ver : "installed";
    } else if (b.installable === true) {
      statusTag = "download";
    }
    const verPrefix = ver !== "" ? `version=${ver}, ` : "";
    const title =
      b.server_exe !== ""
        ? `${b.server_exe} (${verPrefix}n_gpu_layers=${b.n_gpu_layers})`
        : `Not installed — click Install to fetch latest llama.cpp ${b.name} release`;
    return { text: `${b.name} (${kind}, ${statusTag})`, title };
  }

  private populateBackendSelect(settings: LlmSettings): void {
    this.backendSelectEl.innerHTML = "";
    for (const b of settings.backends ?? []) {
      const opt = document.createElement("option");
      const { text, title } = this.formatBackendOption(b);
      opt.value = b.name;
      opt.textContent = text;
      opt.title = title;
      this.backendSelectEl.appendChild(opt);
    }
    if (settings.active_backend !== "") {
      this.backendSelectEl.value = settings.active_backend;
    }
    this.syncLocalBackendAction();
  }

  public setLlmSettings(settings: LlmSettings): void {
    this.llmSettings = settings;
    const validProviders = new Set(["local", "openrouter", "agnes", "gemini"]);
    const activeProvider = validProviders.has(settings.provider) ? settings.provider : "local";
    this.providerSelectEl.value = activeProvider;
    this.portInput.value = String(settings.port ?? 8088);
    this.extraArgsInput.value = settings.extra_args ?? "";
    this.idleUnloadToggle.checked = settings.idle_unload_enabled ?? true;
    this.populateBackendSelect(settings);
    this.populateRemoteInputs(activeProvider);
    this.populateSamplingInputs(activeProvider);
    this.syncProviderPanels();
    if (activeProvider !== "local") {
      void this.refreshRemoteModels();
    }
  }

  public setModelProfiles(profiles: ModelProfileStatus[]): void {
    this.localModels = profiles;
    this.modelSelectEl.innerHTML = "";
    for (const p of profiles) {
      const opt = document.createElement("option");
      opt.value = p.key;
      const statusTag = p.downloaded ? "installed" : "download";
      opt.textContent = `${p.label} (${p.size_hint}, ${statusTag})`;
      opt.title = p.filename;
      this.modelSelectEl.appendChild(opt);
    }
    const active = profiles.find((p) => p.active);
    if (active) {
      this.modelSelectEl.value = active.key;
    }
    this.syncLocalModelAction();
  }

  public updateDownloadProgress(prog: ModelDownloadProgress): void {
    if (prog.done) {
      this.modelStatusEl.textContent = `Ready: ${prog.filename}`;
      hideProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl);
      this.modelBtnEl.disabled = false;
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(0);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      this.modelStatusEl.textContent = `Downloading ${prog.filename}: ${mb} MB${pct}`;
      setProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl, prog.percent);
    }
  }

  private populateRemoteInputs(provider: string): void {
    const remote = this.llmSettings?.remotes?.[provider];
    if (!remote) {
      return;
    }
    this.openaiKeyInput.value = remote.api_key ?? "";
    this.openaiKeyInput.placeholder = remote.has_env_key
      ? `Using ${remote.api_key_env} env var`
      : `${remote.api_key_env} (or paste key)`;
    this.openaiModelInput.value = remote.model ?? "";
    this.openaiUrlInput.value = remote.base_url ?? "";
  }

  private syncLocalBackendAction(): void {
    const selected = this.llmSettings?.backends?.find((b) => b.name === this.backendSelectEl.value);
    if (selected?.installable !== true) {
      this.backendInstallBtnEl.classList.add("hidden");
      return;
    }
    this.backendInstallBtnEl.classList.remove("hidden");
    this.backendInstallBtnEl.textContent = selected.available ? "Update" : "Install";
    this.backendInstallBtnEl.title = selected.available
      ? `Re-download latest llama.cpp ${selected.name} release`
      : `Download latest llama.cpp ${selected.name} release from GitHub`;
  }

  private syncLocalModelAction(): void {
    const selected = this.localModels.find((m) => m.key === this.modelSelectEl.value);
    if (!selected) {
      this.modelBtnEl.textContent = "Use";
      return;
    }
    this.modelBtnEl.textContent = selected.downloaded ? "Use" : "Download";
    if (selected.active && selected.downloaded) {
      this.modelStatusEl.textContent = `Active: ${selected.filename}`;
    } else if (selected.downloaded) {
      this.modelStatusEl.textContent = `Ready on disk: ${selected.filename}`;
    } else {
      this.modelStatusEl.textContent = `Not downloaded (${selected.size_hint}). Click Download to fetch.`;
    }
  }

  private populateSamplingInputs(provider: string): void {
    if (!this.llmSettings) {
      return;
    }
    const remote = provider !== "local" ? this.llmSettings.remotes?.[provider] : undefined;
    const temp = remote?.temperature ?? this.llmSettings.temperature ?? 0.3;
    const topK = remote?.top_k ?? this.llmSettings.top_k ?? 40;
    const topP = remote?.top_p ?? this.llmSettings.top_p ?? 0.9;
    const maxTok = remote?.max_tokens ?? this.llmSettings.max_tokens ?? 2048;
    const reasoningBudget = this.llmSettings.reasoning_budget ?? 384;
    const thinkingEnabled = Boolean(this.llmSettings.thinking_enabled);

    this.tempSlider.value = String(temp);
    this.tempValEl.textContent = temp.toFixed(2);
    this.topkSlider.value = String(topK);
    this.topkValEl.textContent = String(Math.round(topK));
    this.toppSlider.value = String(topP);
    this.toppValEl.textContent = topP.toFixed(2);
    this.maxTokSlider.value = String(maxTok);
    this.maxTokValEl.textContent = String(Math.round(maxTok));
    this.thinkingInput.checked = thinkingEnabled;
    this.reasoningSlider.value = String(reasoningBudget);
    this.reasoningValEl.textContent =
      Math.round(reasoningBudget) === 0 ? "Off" : String(Math.round(reasoningBudget));
    this.syncThinkingState();
  }

  private localModelSupportsThinking(): boolean {
    const raw = (
      this.llmSettings?.active_model_filename ??
      this.modelSelectEl.value ??
      ""
    ).toLowerCase();
    if (raw === "") {
      return true;
    }
    return (
      raw.includes("qwen3") ||
      raw.includes("qwq") ||
      raw.includes("deepseek-r1") ||
      raw.includes("r1-distill") ||
      raw.includes("reason") ||
      raw.includes("think")
    );
  }

  private syncThinkingState(): void {
    const supported = this.localModelSupportsThinking();
    this.thinkingInput.disabled = !supported;
    this.thinkingRowEl.classList.toggle("config-section-busy", !supported);
    this.thinkingRowEl.setAttribute("aria-disabled", supported ? "false" : "true");
    this.thinkingRowEl.title = supported
      ? "Enable local chain-of-thought reasoning tokens"
      : "Not supported by this local model (requires a reasoning model such as Qwen3/Qwen3.5 or DeepSeek-R1)";
    const budgetActive = supported && this.thinkingInput.checked;
    this.reasoningSlider.disabled = !budgetActive;
    this.reasoningRowEl.classList.toggle("config-section-busy", !budgetActive);
    this.reasoningRowEl.setAttribute("aria-disabled", budgetActive ? "false" : "true");
  }

  private applyModelDefaultsIfPresent(modelId: string): void {
    const info = this.remoteModelsById.get(modelId);
    if (!info) {
      return;
    }
    if (typeof info.default_temperature === "number") {
      this.tempSlider.value = String(info.default_temperature);
      this.tempValEl.textContent = info.default_temperature.toFixed(2);
    }
    if (typeof info.default_top_k === "number") {
      this.topkSlider.value = String(info.default_top_k);
      this.topkValEl.textContent = String(Math.round(info.default_top_k));
    }
    if (typeof info.default_top_p === "number") {
      this.toppSlider.value = String(info.default_top_p);
      this.toppValEl.textContent = info.default_top_p.toFixed(2);
    }
  }

  private isGeminiDeprecatedSamplingModel(modelId: string): boolean {
    const bare = modelId
      .trim()
      .replace(/^models\//, "")
      .toLowerCase();
    return (
      bare.startsWith("gemini-3.6") ||
      bare.startsWith("gemini-3.8") ||
      bare.startsWith("gemini-3.9") ||
      bare.startsWith("gemini-4")
    );
  }

  private resolveSamplingSupport(
    prov: string,
    activeModel: string,
    supported?: string[],
  ): { supportsTemp: boolean; supportsTopP: boolean; supportsTopK: boolean } {
    if (prov === "gemini" && this.isGeminiDeprecatedSamplingModel(activeModel)) {
      return { supportsTemp: false, supportsTopP: false, supportsTopK: false };
    }
    if (prov === "openrouter" && supported && supported.length > 0) {
      return {
        supportsTemp: supported.includes("temperature"),
        supportsTopP: supported.includes("top_p"),
        supportsTopK: supported.includes("top_k"),
      };
    }
    return {
      supportsTemp: true,
      supportsTopP: true,
      supportsTopK: prov === "local" || prov === "openrouter" || prov === "agnes",
    };
  }

  private formatLocalThinkingLabel(): string {
    if (!this.localModelSupportsThinking()) {
      return "N/A (unsupported by model)";
    }
    if (!this.thinkingInput?.checked) {
      return "Off";
    }
    const rawBudget = this.reasoningSlider?.value ?? this.llmSettings?.reasoning_budget ?? 384;
    const budget = Math.round(Number(rawBudget));
    return budget === 0 ? "Off" : `${budget} tok`;
  }

  private formatOpenRouterParams(flags: {
    supportsTemp: boolean;
    supportsTopP: boolean;
    supportsTopK: boolean;
  }): string {
    const active: string[] = [];
    if (flags.supportsTemp) {
      active.push("Temp");
    }
    if (flags.supportsTopK) {
      active.push("Top-K");
    }
    if (flags.supportsTopP) {
      active.push("Top-P");
    }
    active.push("Max Tokens");
    return active.join(", ");
  }

  private formatTuningNote(
    prov: string,
    activeModel: string,
    flags: { supportsTemp: boolean; supportsTopP: boolean; supportsTopK: boolean },
  ): string {
    if (prov === "local") {
      return `Local llama.cpp\nActive: Temp, Top-K, Top-P, Max Tokens & Think (${this.formatLocalThinkingLabel()}).`;
    }
    if (prov === "agnes") {
      return "Agnes AI\nActive: Temp, Top-K, Top-P & Max Tokens.";
    }
    if (prov === "openrouter") {
      const modelLabel = activeModel !== "" ? activeModel : "auto";
      return `OpenRouter (${modelLabel})\nActive: ${this.formatOpenRouterParams(flags)}.`;
    }
    if (!flags.supportsTemp) {
      return `Google Gemini (${activeModel})\nActive: Max Tokens (Temp, Top-P & Top-K deprecated on 3.6+/4.x).`;
    }
    const geminiModel = activeModel !== "" ? activeModel : "3.5-flash-lite";
    return `Google Gemini (${geminiModel})\nActive: Temp, Top-P & Max Tokens (Top-K unsupported; keep Temp 1.0 on 3.x).`;
  }

  private syncProviderPanels(): void {
    const prov = this.providerSelectEl.value;
    const isRemote = prov !== "local";
    const inputModel = this.openaiModelInput.value;
    const savedModel = this.llmSettings?.remotes?.[prov]?.model ?? "";
    const activeModel = (inputModel !== "" ? inputModel : savedModel).trim();
    const openRouterMeta =
      prov === "openrouter" ? this.remoteModelsById.get(activeModel) : undefined;
    const supported = openRouterMeta?.supported_parameters;

    const { supportsTemp, supportsTopP, supportsTopK } = this.resolveSamplingSupport(
      prov,
      activeModel,
      supported,
    );

    this.localPanelEl.classList.toggle("hidden", isRemote);
    this.openaiPanelEl.classList.toggle("hidden", !isRemote);
    this.showFreeRowEl.classList.toggle("hidden", prov !== "openrouter");
    this.chatOnlyRowEl.classList.toggle("hidden", prov !== "gemini" && prov !== "agnes");
    this.tempRowEl.classList.toggle("hidden", !supportsTemp);
    this.topkRowEl.classList.toggle("hidden", !supportsTopK);
    this.toppRowEl.classList.toggle("hidden", !supportsTopP);
    this.thinkingRowEl.classList.toggle("hidden", isRemote);
    this.reasoningRowEl.classList.toggle("hidden", isRemote);
    this.syncThinkingState();

    this.tuningNoteEl.textContent = this.formatTuningNote(prov, activeModel, {
      supportsTemp,
      supportsTopP,
      supportsTopK,
    });
  }

  private renderRemoteModelOptions(models: RemoteModelInfo[], currentModel: string): void {
    this.remoteModelsById.clear();
    this.remoteModelSelectEl.innerHTML = "";
    for (const m of models) {
      this.remoteModelsById.set(m.id, m);
      const opt = document.createElement("option");
      opt.value = m.id;
      opt.textContent = m.id;
      opt.title = m.name;
      this.remoteModelSelectEl.appendChild(opt);
    }
    if (currentModel !== "" && !models.some((m) => m.id === currentModel)) {
      const customOpt = document.createElement("option");
      customOpt.value = currentModel;
      customOpt.textContent = `${currentModel} (custom)`;
      this.remoteModelSelectEl.appendChild(customOpt);
    }
    if (currentModel !== "") {
      this.remoteModelSelectEl.value = currentModel;
    }
  }

  private firstNonEmpty(primary: string, fallback?: string): string {
    return primary !== "" ? primary : (fallback ?? "");
  }

  private async refreshRemoteModels(): Promise<void> {
    const provider = this.providerSelectEl.value;
    if (provider === "local") {
      return;
    }
    const seq = this.remoteModelGate.next();
    const remote = this.llmSettings?.remotes?.[provider];
    const baseUrl = this.firstNonEmpty(this.openaiUrlInput.value, remote?.base_url);
    const apiKey = this.openaiKeyInput.value;
    const freeOnly = provider === "openrouter" && Boolean(this.showFreeInput?.checked);
    const chatOnly = provider === "openrouter" || Boolean(this.chatOnlyInput?.checked);

    this.remoteRefreshBtnEl.disabled = true;
    this.remoteModelStatusEl.textContent = "Fetching models...";
    try {
      const models = await this.handlers.onListRemoteModels(
        provider,
        baseUrl,
        apiKey,
        freeOnly,
        chatOnly,
      );
      if (!this.remoteModelGate.isCurrent(seq)) {
        return;
      }
      const currentModel = this.firstNonEmpty(this.openaiModelInput.value, remote?.model).trim();
      this.renderRemoteModelOptions(models, currentModel);
      this.syncProviderPanels();
      const tag = freeOnly ? " :free" : chatOnly ? " chat" : "";
      this.remoteModelStatusEl.textContent = `${models.length}${tag} model(s) loaded`;
    } catch (err) {
      if (!this.remoteModelGate.isCurrent(seq)) {
        return;
      }
      this.remoteModelStatusEl.textContent = `Model list: ${String(err)}`;
    } finally {
      if (this.remoteModelGate.isCurrent(seq)) {
        this.remoteRefreshBtnEl.disabled = false;
      }
    }
  }

  private parseLocalPortInput(): number | null {
    const raw = this.portInput.value.trim();
    if (raw === "") {
      return this.llmSettings?.port ?? 8088;
    }
    const parsed = Number(raw);
    if (!Number.isInteger(parsed) || parsed < 1 || parsed > 65535) {
      this.modelStatusEl.textContent = "Error: Port must be an integer between 1 and 65535.";
      return null;
    }
    return parsed;
  }

  private buildSaveLlmParams(
    provider: string,
    localPort: number | undefined,
  ): SaveLlmSettingsParams {
    const remote = this.llmSettings?.remotes?.[provider];
    return {
      provider,
      baseUrl:
        this.openaiUrlInput.value !== "" ? this.openaiUrlInput.value : (remote?.base_url ?? ""),
      model:
        this.openaiModelInput.value !== "" ? this.openaiModelInput.value : (remote?.model ?? ""),
      apiKey: this.openaiKeyInput.value,
      activeBackend:
        this.backendSelectEl.value !== ""
          ? this.backendSelectEl.value
          : (this.llmSettings?.active_backend ?? ""),
      ...(localPort !== undefined ? { port: localPort } : {}),
      ...(provider === "local"
        ? {
            extraArgs: this.extraArgsInput.value.trim(),
            idleUnloadEnabled: this.idleUnloadToggle.checked,
          }
        : {}),
      temperature: Number(this.tempSlider.value),
      topK: Math.round(Number(this.topkSlider.value)),
      topP: Number(this.toppSlider.value),
      maxTokens: Math.round(Number(this.maxTokSlider.value)),
      reasoningBudget: Math.round(Number(this.reasoningSlider.value)),
      thinkingEnabled: this.thinkingInput.checked,
    };
  }

  private async saveLlmConfig(): Promise<void> {
    const seq = this.saveGate.next();
    const provider = this.providerSelectEl.value !== "" ? this.providerSelectEl.value : "local";
    const localPort = provider === "local" ? this.parseLocalPortInput() : undefined;
    if (localPort === null) {
      return;
    }
    const params = this.buildSaveLlmParams(provider, localPort);
    this.pushBusy();
    try {
      const updated = await this.handlers.onSaveLlmSettings(params);
      if (!this.saveGate.isCurrent(seq)) {
        return;
      }
      this.setLlmSettings(updated);
      if (provider === "local") {
        this.modelStatusEl.textContent = `Local llama-server configured on port ${updated.port}.`;
      }
    } catch (err) {
      if (!this.saveGate.isCurrent(seq)) {
        return;
      }
      this.modelStatusEl.textContent = `Error: ${String(err)}`;
    } finally {
      this.popBusy();
    }
  }
}
