import type { LlmSettings, ModelDownloadProgress, ModelProfileStatus } from "./types";

export interface ConfigDrawerHandlers {
  onListSkins: () => Promise<string[]>;
  onSelectSkin: (skinId: string) => Promise<void>;
  onSetSkinScale: (skinId: string, scale: number, persist: boolean) => Promise<void>;
  onSetClipboardWatch: (enabled: boolean) => Promise<void>;
  onSetAutoPaste: (enabled: boolean) => Promise<void>;
  onSetBubbleAutoHide: (seconds: number) => Promise<void>;
  onSetAllowWeb: (allow: boolean) => Promise<void>;
  onSetStateFps: (stateName: string, fps: number) => Promise<void>;
  onSaveLlmSettings: (
    provider: string,
    openaiBaseUrl: string,
    openaiModel: string,
    openaiApiKey: string,
  ) => Promise<LlmSettings>;
  onSelectOrDownloadModel: (profileKey: string) => Promise<LlmSettings>;
  onListModelProfiles: () => Promise<ModelProfileStatus[]>;
  onQuickInspect: () => Promise<void>;
  onShowLogs: () => Promise<void>;
  onStopSidecar: () => Promise<void>;
  onQuitApp: () => Promise<void>;
  onLayoutChange?: () => void;
}

const ACTION_STATES = ["idle", "blink", "sniff", "smug", "thinking", "casting", "fixed", "drag"];

export class ConfigDrawer {
  private el: HTMLElement;
  private handlers: ConfigDrawerHandlers;
  private skinSelectEl!: HTMLSelectElement;
  private sizeSliderEl!: HTMLInputElement;
  private sizeMetricEl!: HTMLElement;
  private hideSliderEl!: HTMLInputElement;
  private hideMetricEl!: HTMLElement;
  private clipWatchInput!: HTMLInputElement;
  private autoPasteInput!: HTMLInputElement;
  private allowWebInput!: HTMLInputElement;
  private providerSelectEl!: HTMLSelectElement;
  private localPanelEl!: HTMLElement;
  private openaiPanelEl!: HTMLElement;
  private modelSelectEl!: HTMLSelectElement;
  private modelBtnEl!: HTMLButtonElement;
  private modelStatusEl!: HTMLElement;
  private openaiKeyInput!: HTMLInputElement;
  private openaiModelInput!: HTMLInputElement;
  private openaiUrlInput!: HTMLInputElement;
  private speedsEl!: HTMLElement;
  private stateFpsMap: Record<string, number> = {};
  private skinScales: Record<string, number> = {};
  private activeSkinId = "";
  private nativeWidth = 128;
  private nativeHeight = 128;
  private llmSettings: LlmSettings | null = null;
  private pinnedPos: [number, number] | null = null;
  private dragging = false;

  constructor(el: HTMLElement, handlers: ConfigDrawerHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.render();
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public async toggle(): Promise<void> {
    if (this.isVisible()) {
      this.el.classList.add("hidden");
    } else {
      this.el.classList.remove("hidden");
      await this.refreshSkins();
    }
    this.handlers.onLayoutChange?.();
  }

  public async open(): Promise<void> {
    if (!this.isVisible()) {
      this.el.classList.remove("hidden");
      await this.refreshSkins();
      this.handlers.onLayoutChange?.();
    }
  }

  public anchorTo(mascotX: number, mascotY: number, chatRect?: DOMRect | null): void {
    const w = this.el.offsetWidth || 280;
    const h = this.el.offsetHeight || 360;
    let left: number;
    let top: number;

    if (this.pinnedPos) {
      [left, top] = this.pinnedPos;
    } else if (chatRect && chatRect.width > 0 && chatRect.height > 0) {
      // Dock cleanly to the right side of the Chat Drawer (or left if near right screen edge)
      left = chatRect.right + 8;
      if (left + w > window.innerWidth - 8) {
        left = chatRect.left - w - 8;
      }
      top = chatRect.top;
    } else {
      left = mascotX + 120;
      if (left + w > window.innerWidth - 8) {
        left = mascotX - w - 12;
      }
      top = mascotY - h + 80;
    }

    const maxLeft = Math.max(8, window.innerWidth - w - 8);
    const maxTop = Math.max(8, window.innerHeight - h - 8);
    this.el.style.left = `${Math.max(8, Math.min(left, maxLeft))}px`;
    this.el.style.top = `${Math.max(8, Math.min(top, maxTop))}px`;
  }

  public setActiveSkin(skinId: string): void {
    this.activeSkinId = skinId;
    if (this.skinSelectEl) {
      this.skinSelectEl.value = skinId;
    }
    this.syncSizeControls();
  }

  public setSkinScalesMap(map: Record<string, number>): void {
    this.skinScales = { ...map };
    this.syncSizeControls();
  }

  public setSkinMetrics(skinId: string, nativeWidth: number, nativeHeight: number): void {
    this.activeSkinId = skinId;
    this.nativeWidth = nativeWidth;
    this.nativeHeight = nativeHeight;
    this.syncSizeControls();
  }

  private syncSizeControls(): void {
    if (!this.sizeSliderEl || !this.sizeMetricEl) return;
    const scale = this.skinScales[this.activeSkinId] ?? 1.0;
    const clamped = Math.max(0.1, Math.min(3.0, scale));
    this.sizeSliderEl.value = clamped.toFixed(2);
    const dw = Math.max(16, Math.round(this.nativeWidth * clamped));
    const dh = Math.max(16, Math.round(this.nativeHeight * clamped));
    this.sizeMetricEl.textContent = `${Math.round(clamped * 100)}% (${dw}×${dh}px)`;
  }

  public setClipboardWatch(enabled: boolean): void {
    if (this.clipWatchInput) {
      this.clipWatchInput.checked = enabled;
    }
  }

  public setAutoPaste(enabled: boolean): void {
    if (this.autoPasteInput) {
      this.autoPasteInput.checked = enabled;
    }
  }

  public setAllowWeb(allow: boolean): void {
    if (this.allowWebInput) {
      this.allowWebInput.checked = allow;
    }
  }

  public setBubbleAutoHide(seconds: number): void {
    const clamped = Math.max(0, Math.min(60, Math.round(seconds)));
    if (this.hideSliderEl) {
      this.hideSliderEl.value = String(clamped);
    }
    if (this.hideMetricEl) {
      this.hideMetricEl.textContent = clamped === 0 ? "Off" : `${clamped}s`;
    }
  }

  public setLlmSettings(settings: LlmSettings): void {
    this.llmSettings = settings;
    if (this.providerSelectEl) {
      this.providerSelectEl.value = settings.provider === "openai" ? "openai" : "local";
    }
    if (this.openaiKeyInput) {
      this.openaiKeyInput.value = settings.openai_api_key;
      this.openaiKeyInput.placeholder = settings.openai_has_env_key
        ? `Using ${settings.openai_api_key_env} env var`
        : "sk-...";
    }
    if (this.openaiModelInput) {
      this.openaiModelInput.value = settings.openai_model;
    }
    if (this.openaiUrlInput) {
      this.openaiUrlInput.value = settings.openai_base_url;
    }
    this.syncProviderPanels();
  }

  public setModelProfiles(profiles: ModelProfileStatus[]): void {
    if (!this.modelSelectEl) return;
    this.modelSelectEl.innerHTML = "";
    for (const p of profiles) {
      const opt = document.createElement("option");
      opt.value = p.key;
      opt.textContent = `${p.downloaded ? "✓ " : "↓ "}${p.label} (${p.size_hint})`;
      this.modelSelectEl.appendChild(opt);
    }
    const active = profiles.find((p) => p.active);
    if (active) {
      this.modelSelectEl.value = active.key;
    }
  }

  public updateDownloadProgress(prog: ModelDownloadProgress): void {
    if (!this.modelStatusEl) return;
    if (prog.done) {
      this.modelStatusEl.textContent = `Ready: ${prog.filename}`;
      if (this.modelBtnEl) this.modelBtnEl.disabled = false;
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(0);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      this.modelStatusEl.textContent = `Downloading ${prog.filename}: ${mb} MB${pct}`;
    }
  }

  private syncProviderPanels(): void {
    if (!this.providerSelectEl || !this.localPanelEl || !this.openaiPanelEl) return;
    const isOpenAi = this.providerSelectEl.value === "openai";
    this.localPanelEl.classList.toggle("hidden", isOpenAi);
    this.openaiPanelEl.classList.toggle("hidden", !isOpenAi);
  }

  public setStateFpsMap(map: Record<string, number>): void {
    this.stateFpsMap = { ...map };
    this.renderSpeedSliders();
  }

  public async refreshSkins(): Promise<void> {
    try {
      const skins = await this.handlers.onListSkins();
      const current = this.skinSelectEl.value;
      this.skinSelectEl.innerHTML = "";
      for (const id of skins) {
        const opt = document.createElement("option");
        opt.value = id;
        opt.textContent = id;
        this.skinSelectEl.appendChild(opt);
      }
      if (current && skins.includes(current)) {
        this.skinSelectEl.value = current;
      }
    } catch {
      // Ignore if offline
    }
  }

  private render(): void {
    this.el.innerHTML = "";

    const header = document.createElement("div");
    header.className = "chat-header";
    const title = document.createElement("span");
    title.className = "chat-title";
    title.textContent = "⚙ Settings & Speeds";
    const closeBtn = document.createElement("button");
    closeBtn.className = "gremlin-btn";
    closeBtn.textContent = "×";
    closeBtn.onclick = () => {
      this.el.classList.add("hidden");
      this.handlers.onLayoutChange?.();
    };
    header.appendChild(title);
    header.appendChild(closeBtn);
    this.bindDrag(header, closeBtn);
    this.el.appendChild(header);

    // General & Toggles
    const genSec = document.createElement("div");
    genSec.className = "config-section";

    const skinRow = document.createElement("div");
    skinRow.className = "config-row";
    const skinLbl = document.createElement("span");
    skinLbl.textContent = "Skin";
    this.skinSelectEl = document.createElement("select");
    this.skinSelectEl.className = "gremlin-select";
    this.skinSelectEl.onchange = () => void this.handlers.onSelectSkin(this.skinSelectEl.value);
    skinRow.appendChild(skinLbl);
    skinRow.appendChild(this.skinSelectEl);
    genSec.appendChild(skinRow);

    const sizeRow = document.createElement("div");
    sizeRow.className = "size-row";
    const sizeLbl = document.createElement("span");
    sizeLbl.textContent = "Size";
    this.sizeSliderEl = document.createElement("input");
    this.sizeSliderEl.type = "range";
    this.sizeSliderEl.min = "0.1";
    this.sizeSliderEl.max = "3.0";
    this.sizeSliderEl.step = "0.05";
    this.sizeSliderEl.value = "1.00";
    this.sizeMetricEl = document.createElement("span");
    this.sizeMetricEl.className = "size-metric";
    this.sizeMetricEl.textContent = "100% (128×128px)";

    this.sizeSliderEl.oninput = () => {
      if (!this.activeSkinId) return;
      const val = Number(this.sizeSliderEl.value);
      this.skinScales[this.activeSkinId] = val;
      this.syncSizeControls();
      void this.handlers.onSetSkinScale(this.activeSkinId, val, false);
    };
    this.sizeSliderEl.onchange = () => {
      if (!this.activeSkinId) return;
      const val = Number(this.sizeSliderEl.value);
      this.skinScales[this.activeSkinId] = val;
      this.syncSizeControls();
      void this.handlers.onSetSkinScale(this.activeSkinId, val, true);
    };

    sizeRow.appendChild(sizeLbl);
    sizeRow.appendChild(this.sizeSliderEl);
    sizeRow.appendChild(this.sizeMetricEl);
    genSec.appendChild(sizeRow);

    const hideRow = document.createElement("div");
    hideRow.className = "auto-hide-row";
    hideRow.title = "Auto-hide diff bubble after N seconds (0 = Off, pauses on hover)";
    const hideLbl = document.createElement("span");
    hideLbl.textContent = "Auto-Hide";
    this.hideSliderEl = document.createElement("input");
    this.hideSliderEl.type = "range";
    this.hideSliderEl.min = "0";
    this.hideSliderEl.max = "60";
    this.hideSliderEl.step = "1";
    this.hideSliderEl.value = "0";
    this.hideMetricEl = document.createElement("span");
    this.hideMetricEl.className = "size-metric";
    this.hideMetricEl.textContent = "Off";
    this.hideSliderEl.oninput = () => {
      const s = Number(this.hideSliderEl.value);
      this.setBubbleAutoHide(s);
    };
    this.hideSliderEl.onchange = () => {
      const s = Number(this.hideSliderEl.value);
      this.setBubbleAutoHide(s);
      void this.handlers.onSetBubbleAutoHide(s);
    };
    hideRow.appendChild(hideLbl);
    hideRow.appendChild(this.hideSliderEl);
    hideRow.appendChild(this.hideMetricEl);
    genSec.appendChild(hideRow);

    this.clipWatchInput = this.makeToggle(genSec, "Clipboard Inspector (Ctrl+C)", (v) =>
      this.handlers.onSetClipboardWatch(v),
    );
    this.autoPasteInput = this.makeToggle(genSec, "Auto-Paste on Accept", (v) =>
      this.handlers.onSetAutoPaste(v),
    );
    this.allowWebInput = this.makeToggle(genSec, "Web & Wikipedia Lookups", (v) =>
      this.handlers.onSetAllowWeb(v),
    );
    this.el.appendChild(genSec);

    // LLM & Models
    const llmTitle = document.createElement("div");
    llmTitle.className = "config-section-title";
    llmTitle.textContent = "LLM & Models";
    this.el.appendChild(llmTitle);

    const llmSec = document.createElement("div");
    llmSec.className = "config-section";

    const provRow = document.createElement("div");
    provRow.className = "config-row";
    const provLbl = document.createElement("span");
    provLbl.textContent = "Provider";
    this.providerSelectEl = document.createElement("select");
    this.providerSelectEl.className = "gremlin-select";
    for (const [val, label] of [
      ["local", "Local (llama.cpp)"],
      ["openai", "OpenAI API"],
    ]) {
      const o = document.createElement("option");
      o.value = val;
      o.textContent = label;
      this.providerSelectEl.appendChild(o);
    }
    this.providerSelectEl.onchange = () => {
      this.syncProviderPanels();
      void this.saveLlmConfig();
    };
    provRow.appendChild(provLbl);
    provRow.appendChild(this.providerSelectEl);
    llmSec.appendChild(provRow);

    this.localPanelEl = document.createElement("div");
    this.localPanelEl.className = "llm-subpanel";
    const modelRow = document.createElement("div");
    modelRow.className = "config-row";
    this.modelSelectEl = document.createElement("select");
    this.modelSelectEl.className = "gremlin-select";
    this.modelSelectEl.style.flex = "1";
    this.modelSelectEl.style.minWidth = "0";
    this.modelBtnEl = document.createElement("button");
    this.modelBtnEl.className = "gremlin-btn";
    this.modelBtnEl.textContent = "Use";
    this.modelBtnEl.title = "Activate or download selected GGUF model";
    this.modelBtnEl.onclick = async () => {
      const key = this.modelSelectEl.value;
      if (!key) return;
      this.modelBtnEl.disabled = true;
      this.modelStatusEl.textContent = "Checking / downloading model...";
      try {
        const updated = await this.handlers.onSelectOrDownloadModel(key);
        this.setLlmSettings(updated);
        const profiles = await this.handlers.onListModelProfiles();
        this.setModelProfiles(profiles);
        this.modelStatusEl.textContent = `Active: ${updated.active_model_filename}`;
      } catch (err) {
        this.modelStatusEl.textContent = `Error: ${String(err)}`;
      } finally {
        this.modelBtnEl.disabled = false;
      }
    };
    modelRow.appendChild(this.modelSelectEl);
    modelRow.appendChild(this.modelBtnEl);
    this.modelStatusEl = document.createElement("div");
    this.modelStatusEl.className = "size-metric";
    this.modelStatusEl.style.fontSize = "10px";
    this.localPanelEl.appendChild(modelRow);
    this.localPanelEl.appendChild(this.modelStatusEl);
    llmSec.appendChild(this.localPanelEl);

    this.openaiPanelEl = document.createElement("div");
    this.openaiPanelEl.className = "llm-subpanel hidden";
    this.openaiKeyInput = document.createElement("input");
    this.openaiKeyInput.type = "password";
    this.openaiKeyInput.className = "config-input";
    this.openaiKeyInput.placeholder = "OpenAI API Key (or OPENAI_API_KEY env)";
    this.openaiModelInput = document.createElement("input");
    this.openaiModelInput.type = "text";
    this.openaiModelInput.className = "config-input";
    this.openaiModelInput.placeholder = "Model (e.g. gpt-4o-mini)";
    this.openaiUrlInput = document.createElement("input");
    this.openaiUrlInput.type = "text";
    this.openaiUrlInput.className = "config-input";
    this.openaiUrlInput.placeholder = "https://api.openai.com/v1";
    const saveOpenAiBtn = document.createElement("button");
    saveOpenAiBtn.className = "gremlin-btn";
    saveOpenAiBtn.textContent = "Save OpenAI Config";
    saveOpenAiBtn.onclick = () => void this.saveLlmConfig();
    this.openaiPanelEl.appendChild(this.openaiKeyInput);
    this.openaiPanelEl.appendChild(this.openaiModelInput);
    this.openaiPanelEl.appendChild(this.openaiUrlInput);
    this.openaiPanelEl.appendChild(saveOpenAiBtn);
    llmSec.appendChild(this.openaiPanelEl);
    this.el.appendChild(llmSec);

    // Action Speed Sliders
    const speedTitle = document.createElement("div");
    speedTitle.className = "config-section-title";
    speedTitle.textContent = "Action Speeds (FPS)";
    this.el.appendChild(speedTitle);

    this.speedsEl = document.createElement("div");
    this.speedsEl.className = "speed-sliders-panel";
    this.speedsEl.style.maxHeight = "140px";
    this.renderSpeedSliders();
    this.el.appendChild(this.speedsEl);

    // Actions Footer
    const footer = document.createElement("div");
    footer.className = "config-actions";
    const mkBtn = (label: string, fn: () => Promise<void>) => {
      const b = document.createElement("button");
      b.className = "gremlin-btn";
      b.textContent = label;
      b.onclick = () => void fn();
      footer.appendChild(b);
    };
    mkBtn("Sample", this.handlers.onQuickInspect);
    mkBtn("📋 Logs", this.handlers.onShowLogs);
    mkBtn("Unload LLM", this.handlers.onStopSidecar);
    mkBtn("Quit", this.handlers.onQuitApp);
    this.el.appendChild(footer);
  }

  private async saveLlmConfig(): Promise<void> {
    const provider = this.providerSelectEl?.value || "local";
    const baseUrl = this.openaiUrlInput?.value || this.llmSettings?.openai_base_url || "https://api.openai.com/v1";
    const model = this.openaiModelInput?.value || this.llmSettings?.openai_model || "gpt-4o-mini";
    const apiKey = this.openaiKeyInput?.value ?? "";
    try {
      const updated = await this.handlers.onSaveLlmSettings(provider, baseUrl, model, apiKey);
      this.setLlmSettings(updated);
    } catch (err) {
      if (this.modelStatusEl) {
        this.modelStatusEl.textContent = `Error: ${String(err)}`;
      }
    }
  }

  private makeToggle(
    parent: HTMLElement,
    labelText: string,
    onChange: (val: boolean) => Promise<void>,
  ): HTMLInputElement {
    const label = document.createElement("label");
    label.className = "web-toggle-label";
    const input = document.createElement("input");
    input.type = "checkbox";
    input.onchange = () => void onChange(input.checked);
    const span = document.createElement("span");
    span.textContent = labelText;
    label.appendChild(input);
    label.appendChild(span);
    parent.appendChild(label);
    return input;
  }

  private renderSpeedSliders(): void {
    if (!this.speedsEl) return;
    this.speedsEl.innerHTML = "";
    for (const st of ACTION_STATES) {
      const row = document.createElement("div");
      row.className = "speed-row";
      const label = document.createElement("span");
      label.textContent = st;
      const slider = document.createElement("input");
      slider.type = "range";
      slider.min = "1";
      slider.max = "24";
      const cur = this.stateFpsMap[st] ?? 8;
      slider.value = String(cur);
      const valEl = document.createElement("span");
      valEl.textContent = `${cur} fps`;

      slider.oninput = () => {
        const nextFps = Number(slider.value);
        valEl.textContent = `${nextFps} fps`;
        this.stateFpsMap[st] = nextFps;
        void this.handlers.onSetStateFps(st, nextFps);
      };

      row.appendChild(label);
      row.appendChild(slider);
      row.appendChild(valEl);
      this.speedsEl.appendChild(row);
    }
  }

  private bindDrag(handle: HTMLElement, closeBtn: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;

    handle.addEventListener("mousedown", (ev: MouseEvent) => {
      if (ev.target === closeBtn || ev.button !== 0) return;
      ev.preventDefault();
      this.dragging = true;
      const rect = this.el.getBoundingClientRect();
      startX = ev.clientX;
      startY = ev.clientY;
      origLeft = rect.left;
      origTop = rect.top;
      this.handlers.onLayoutChange?.();
    });

    window.addEventListener("mousemove", (ev: MouseEvent) => {
      if (!this.dragging) return;
      const w = this.el.offsetWidth || 280;
      const h = this.el.offsetHeight || 360;
      const nextLeft = Math.max(8, Math.min(origLeft + (ev.clientX - startX), window.innerWidth - w - 8));
      const nextTop = Math.max(8, Math.min(origTop + (ev.clientY - startY), window.innerHeight - h - 8));
      this.pinnedPos = [nextLeft, nextTop];
      this.el.style.left = `${nextLeft}px`;
      this.el.style.top = `${nextTop}px`;
      this.handlers.onLayoutChange?.();
    });

    window.addEventListener("mouseup", () => {
      if (!this.dragging) return;
      this.dragging = false;
      this.handlers.onLayoutChange?.();
    });
  }
}
