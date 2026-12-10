import { hsvToHex } from "./theme_color";
import type {
  LlmSettings,
  ModelDownloadProgress,
  ModelProfileStatus,
  RemoteModelInfo,
  SkinPreview,
  ThemeColorSettings,
  TtsDownloadProgress,
  TtsStatus,
} from "./types";

export interface ConfigDrawerHandlers {
  onListSkins: () => Promise<string[]>;
  onSelectSkin: (skinId: string) => Promise<void>;
  onGetSkinPreview: (skinId: string) => Promise<SkinPreview>;
  onSetSkinScale: (skinId: string, scale: number, persist: boolean) => Promise<void>;
  onSetClipboardWatch: (enabled: boolean) => Promise<void>;
  onSetAutoPaste: (enabled: boolean) => Promise<void>;
  onSetBubbleAutoHide: (seconds: number) => Promise<void>;
  onSetAllowWeb: (allow: boolean) => Promise<void>;
  onSetStateFps: (stateName: string, fps: number) => Promise<void>;
  onSaveThemeColor: (settings: ThemeColorSettings, persist: boolean) => Promise<void>;
  onSaveLlmSettings: (
    provider: string,
    openaiBaseUrl: string,
    openaiModel: string,
    openaiApiKey: string,
    activeBackend?: string,
  ) => Promise<LlmSettings>;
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
  onSaveTtsSettings: (enabled: boolean, autoSpeak: boolean, voice: string) => Promise<TtsStatus>;
  onWarmupTts: () => Promise<TtsStatus>;
  onTestSpeak: (text: string, sourceId?: string) => Promise<void>;
  onQuickInspect: () => Promise<void>;
  onShowLogs: () => Promise<void>;
  onStopSidecar: () => Promise<void>;
  onQuitApp: () => Promise<void>;
  onLayoutChange?: () => void;
  onPositionCommit?: (x: number, y: number) => void;
}

const ACTION_STATES = ["idle", "blink", "sniff", "smug", "thinking", "casting", "fixed", "drag"];

export class ConfigDrawer {
  private el: HTMLElement;
  private handlers: ConfigDrawerHandlers;
  private skinPickerBtnEl!: HTMLButtonElement;
  private skinPickerMenuEl!: HTMLDivElement;
  private skinPreviewEl!: HTMLDivElement;
  private skinPreviewCanvasEl!: HTMLCanvasElement;
  private skinPreviewNameEl!: HTMLElement;
  private skinPreviewDimsEl!: HTMLElement;
  private skinList: string[] = [];
  private highlightedSkinIdx = -1;
  private previewCache: Map<string, SkinPreview> = new Map();
  private previewImageCache: Map<string, HTMLImageElement> = new Map();
  private previewReqSeq = 0;
  private sizeSliderEl!: HTMLInputElement;
  private sizeMetricEl!: HTMLElement;
  private hideSliderEl!: HTMLInputElement;
  private hideMetricEl!: HTMLElement;
  private clipWatchInput!: HTMLInputElement;
  private autoPasteInput!: HTMLInputElement;
  private allowWebInput!: HTMLInputElement;
  private hueCycleInput!: HTMLInputElement;
  private customColorInput!: HTMLInputElement;
  private hueSliderEl!: HTMLInputElement;
  private satSliderEl!: HTMLInputElement;
  private valSliderEl!: HTMLInputElement;
  private cycleSliderEl!: HTMLInputElement;
  private hueValEl!: HTMLElement;
  private satValEl!: HTMLElement;
  private valValEl!: HTMLElement;
  private cycleValEl!: HTMLElement;
  private colorSwatchEl!: HTMLElement;
  private colorHexEl!: HTMLElement;
  private themeColorState: ThemeColorSettings = {
    hue_cycle: false,
    custom_enabled: false,
    hue: 199,
    saturation: 78,
    value: 90,
    cycle_seconds: 360,
  };
  private providerSelectEl!: HTMLSelectElement;
  private backendSelectEl!: HTMLSelectElement;
  private backendInstallBtnEl!: HTMLButtonElement;
  private localPanelEl!: HTMLElement;
  private openaiPanelEl!: HTMLElement;
  private modelSelectEl!: HTMLSelectElement;
  private modelBtnEl!: HTMLButtonElement;
  private modelStatusEl!: HTMLElement;
  private localModels: ModelProfileStatus[] = [];
  private modelProgressTrackEl!: HTMLDivElement;
  private modelProgressFillEl!: HTMLDivElement;
  private openaiKeyInput!: HTMLInputElement;
  private openaiModelInput!: HTMLInputElement;
  private openaiUrlInput!: HTMLInputElement;
  private remoteModelSelectEl!: HTMLSelectElement;
  private remoteRefreshBtnEl!: HTMLButtonElement;
  private showFreeRowEl!: HTMLLabelElement;
  private showFreeInput!: HTMLInputElement;
  private chatOnlyRowEl!: HTMLLabelElement;
  private chatOnlyInput!: HTMLInputElement;
  private remoteModelStatusEl!: HTMLElement;
  private remoteModelReqSeq = 0;
  private ttsEnabledInput!: HTMLInputElement;
  private ttsAutoSpeakInput!: HTMLInputElement;
  private ttsVoiceSelectEl!: HTMLSelectElement;
  private ttsVoiceDescEl!: HTMLElement;
  private ttsLoadBtnEl!: HTMLButtonElement;
  private ttsTestBtnEl!: HTMLButtonElement;
  private ttsStatusEl!: HTMLElement;
  private ttsProgressTrackEl!: HTMLDivElement;
  private ttsProgressFillEl!: HTMLDivElement;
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
      this.closeSkinPicker(false);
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

  public setPosition(x: number, y: number): void {
    const maxLeft = Math.max(8, window.innerWidth - 80);
    const maxTop = Math.max(8, window.innerHeight - 60);
    const clampedLeft = Math.max(8, Math.min(Math.round(x), maxLeft));
    const clampedTop = Math.max(8, Math.min(Math.round(y), maxTop));
    this.pinnedPos = [clampedLeft, clampedTop];
    this.el.style.left = `${clampedLeft}px`;
    this.el.style.top = `${clampedTop}px`;
  }

  public anchorTo(mascotX: number, mascotY: number, chatRect?: DOMRect | null): void {
    if (this.pinnedPos) {
      const maxLeft = Math.max(8, window.innerWidth - 80);
      const maxTop = Math.max(8, window.innerHeight - 60);
      const clampedLeft = Math.max(8, Math.min(this.pinnedPos[0], maxLeft));
      const clampedTop = Math.max(8, Math.min(this.pinnedPos[1], maxTop));
      this.el.style.left = `${clampedLeft}px`;
      this.el.style.top = `${clampedTop}px`;
      return;
    }
    if (!this.isVisible()) {
      return;
    }

    const w = this.el.offsetWidth || 280;
    const h = this.el.offsetHeight || 360;
    let left: number;
    let top: number;

    if (chatRect && chatRect.width > 0 && chatRect.height > 0) {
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
    const clampedLeft = Math.max(8, Math.min(left, maxLeft));
    const clampedTop = Math.max(8, Math.min(top, maxTop));
    this.pinnedPos = [clampedLeft, clampedTop];
    this.el.style.left = `${clampedLeft}px`;
    this.el.style.top = `${clampedTop}px`;
  }

  public setActiveSkin(skinId: string): void {
    this.activeSkinId = skinId;
    if (this.skinPickerBtnEl) {
      this.skinPickerBtnEl.textContent = skinId || "(none)";
    }
    this.renderSkinMenuOptions();
    this.syncSizeControls();
  }

  public getExtraHitRects(): { x: number; y: number; width: number; height: number }[] {
    const rects: { x: number; y: number; width: number; height: number }[] = [];
    for (const el of [this.skinPickerMenuEl, this.skinPreviewEl]) {
      if (el && !el.classList.contains("hidden")) {
        const r = el.getBoundingClientRect();
        if (r.width > 0 && r.height > 0) {
          rects.push({ x: r.left, y: r.top, width: r.width, height: r.height });
        }
      }
    }
    return rects;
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
    const validProviders = new Set(["local", "openrouter", "agnes", "openai"]);
    const activeProvider = validProviders.has(settings.provider) ? settings.provider : "local";
    if (this.providerSelectEl) {
      this.providerSelectEl.value = activeProvider;
    }
    if (this.backendSelectEl) {
      this.backendSelectEl.innerHTML = "";
      for (const b of settings.backends ?? []) {
        const opt = document.createElement("option");
        opt.value = b.name;
        const kind = b.n_gpu_layers > 0 ? "GPU" : "CPU";
        const icon = b.available ? "✓ " : b.installable ? "↓ " : "⚠ ";
        opt.textContent = `${icon}${b.name} (${kind})`;
        opt.title = b.server_exe
          ? `${b.server_exe} (n_gpu_layers=${b.n_gpu_layers})`
          : `Not installed — click Install to fetch latest llama.cpp ${b.name} release`;
        this.backendSelectEl.appendChild(opt);
      }
      if (settings.active_backend) {
        this.backendSelectEl.value = settings.active_backend;
      }
      this.syncLocalBackendAction();
    }
    this.populateRemoteInputs(activeProvider);
    this.syncProviderPanels();
    if (activeProvider !== "local") {
      void this.refreshRemoteModels();
    }
  }

  public setTtsLoading(loading: boolean, message?: string): void {
    if (this.ttsLoadBtnEl) {
      this.ttsLoadBtnEl.disabled = loading;
    }
    if (loading && message && this.ttsStatusEl) {
      this.ttsStatusEl.textContent = message;
    }
    if (!loading) {
      this.hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    }
  }

  public setActiveSpeakId(id: string | null): void {
    if (!this.ttsTestBtnEl) return;
    const active = id === "settings-test";
    this.ttsTestBtnEl.textContent = active ? "⏹ Stop" : "Test";
    this.ttsTestBtnEl.title = active ? "Click to stop test audio" : "Speak a test phrase";
  }

  public setTtsStatus(status: TtsStatus): void {
    if (this.ttsLoadBtnEl) {
      this.ttsLoadBtnEl.disabled = false;
    }
    if (this.ttsEnabledInput) {
      this.ttsEnabledInput.checked = status.enabled;
    }
    if (this.ttsAutoSpeakInput) {
      this.ttsAutoSpeakInput.checked = status.auto_speak;
    }
    if (this.ttsVoiceSelectEl) {
      this.ttsVoiceSelectEl.innerHTML = "";
      const defaultOpt = document.createElement("option");
      defaultOpt.value = "";
      defaultOpt.textContent = status.skin_default_voice
        ? `(Skin default: ${status.skin_default_voice})`
        : "(Default voice)";
      this.ttsVoiceSelectEl.appendChild(defaultOpt);
      for (const v of status.voices) {
        const opt = document.createElement("option");
        opt.value = v.name;
        if (v.language === "custom") {
          opt.textContent = `★ ${v.name} (custom)`;
        } else {
          opt.textContent = v.language ? `${v.name} (${v.language})` : v.name;
        }
        if (v.description) opt.title = v.description;
        this.ttsVoiceSelectEl.appendChild(opt);
      }
      if (status.voice && !status.voices.some((v) => v.name === status.voice)) {
        const customOpt = document.createElement("option");
        customOpt.value = status.voice;
        customOpt.textContent = status.voice;
        this.ttsVoiceSelectEl.appendChild(customOpt);
      }
      this.ttsVoiceSelectEl.value = status.voice || "";
    }
    if (this.ttsVoiceDescEl) {
      const lookupName = status.effective_voice || status.voice || "";
      const match = status.voices.find((v) => v.name.toLowerCase() === lookupName.toLowerCase());
      const desc = match?.description?.trim() ?? "";
      this.ttsVoiceDescEl.textContent = desc;
      this.ttsVoiceDescEl.classList.toggle("hidden", desc.length === 0);
    }
    if (this.ttsStatusEl) {
      if (status.error) {
        this.ttsStatusEl.textContent = `Error: ${status.error}`;
        this.hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      } else if (status.loaded) {
        const activeLabel = status.effective_voice || "default";
        this.ttsStatusEl.textContent = `Loaded • ${status.voices.length} voices • Active: ${activeLabel}`;
        this.hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      } else {
        const activeLabel = status.effective_voice || "default";
        this.ttsStatusEl.textContent = `Not loaded • ${status.model} • Voice: ${activeLabel}`;
      }
    }
  }

  private populateRemoteInputs(provider: string): void {
    const remote = this.llmSettings?.remotes?.[provider];
    if (!remote) return;
    if (this.openaiKeyInput) {
      this.openaiKeyInput.value = remote.api_key ?? "";
      this.openaiKeyInput.placeholder = remote.has_env_key
        ? `Using ${remote.api_key_env} env var`
        : `${remote.api_key_env} (or paste key)`;
    }
    if (this.openaiModelInput) {
      this.openaiModelInput.value = remote.model ?? "";
    }
    if (this.openaiUrlInput) {
      this.openaiUrlInput.value = remote.base_url ?? "";
    }
  }

  public setThemeColor(settings: ThemeColorSettings): void {
    this.themeColorState = { ...settings };
    if (this.hueCycleInput) this.hueCycleInput.checked = settings.hue_cycle;
    if (this.customColorInput) this.customColorInput.checked = settings.custom_enabled;
    if (this.hueSliderEl) this.hueSliderEl.value = String(settings.hue);
    if (this.hueValEl) this.hueValEl.textContent = `${settings.hue}°`;
    if (this.satSliderEl) this.satSliderEl.value = String(settings.saturation);
    if (this.satValEl) this.satValEl.textContent = `${settings.saturation}%`;
    if (this.valSliderEl) this.valSliderEl.value = String(settings.value);
    if (this.valValEl) this.valValEl.textContent = `${settings.value}%`;
    if (this.cycleSliderEl) this.cycleSliderEl.value = String(settings.cycle_seconds);
    if (this.cycleValEl) this.cycleValEl.textContent = `${settings.cycle_seconds}s`;
    this.syncThemeSwatch();
  }

  public syncLiveHue(hue: number): void {
    const h = ((Math.round(hue) % 360) + 360) % 360;
    this.themeColorState.hue = h;
    if (this.hueSliderEl) this.hueSliderEl.value = String(h);
    if (this.hueValEl) this.hueValEl.textContent = `${h}°`;
    this.syncThemeSwatch();
  }

  private syncThemeSwatch(): void {
    const hex = hsvToHex(
      this.themeColorState.hue,
      this.themeColorState.saturation,
      this.themeColorState.value,
    );
    if (this.colorSwatchEl) this.colorSwatchEl.style.backgroundColor = hex;
    if (this.colorHexEl) this.colorHexEl.textContent = hex;
  }

  public setModelProfiles(profiles: ModelProfileStatus[]): void {
    this.localModels = profiles;
    if (!this.modelSelectEl) return;
    this.modelSelectEl.innerHTML = "";
    for (const p of profiles) {
      const opt = document.createElement("option");
      opt.value = p.key;
      opt.textContent = `${p.downloaded ? "✓ " : "↓ "}${p.label} (${p.size_hint})`;
      opt.title = p.filename;
      this.modelSelectEl.appendChild(opt);
    }
    const active = profiles.find((p) => p.active);
    if (active) {
      this.modelSelectEl.value = active.key;
    }
    this.syncLocalModelAction();
  }

  private syncLocalBackendAction(): void {
    if (!this.backendSelectEl || !this.backendInstallBtnEl) return;
    const selected = this.llmSettings?.backends?.find(
      (b) => b.name === this.backendSelectEl.value,
    );
    if (!selected || !selected.installable) {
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
    if (!this.modelSelectEl || !this.modelBtnEl) return;
    const selected = this.localModels.find((m) => m.key === this.modelSelectEl.value);
    if (!selected) {
      this.modelBtnEl.textContent = "Use";
      return;
    }
    this.modelBtnEl.textContent = selected.downloaded ? "Use" : "Download";
    if (this.modelStatusEl) {
      if (selected.active && selected.downloaded) {
        this.modelStatusEl.textContent = `Active: ${selected.filename}`;
      } else if (selected.downloaded) {
        this.modelStatusEl.textContent = `Ready on disk: ${selected.filename}`;
      } else {
        this.modelStatusEl.textContent = `Not downloaded (${selected.size_hint}). Click Download to fetch.`;
      }
    }
  }

  private makeProgressBar(): { trackEl: HTMLDivElement; fillEl: HTMLDivElement } {
    const trackEl = document.createElement("div");
    trackEl.className = "download-progress-track hidden";
    const fillEl = document.createElement("div");
    fillEl.className = "download-progress-fill";
    trackEl.appendChild(fillEl);
    return { trackEl, fillEl };
  }

  private setProgressBar(
    trackEl: HTMLDivElement | undefined,
    fillEl: HTMLDivElement | undefined,
    percent: number | null,
  ): void {
    if (!trackEl || !fillEl) return;
    trackEl.classList.remove("hidden");
    if (percent !== null) {
      fillEl.classList.remove("indeterminate");
      fillEl.style.width = `${Math.max(0, Math.min(100, percent))}%`;
    } else {
      fillEl.classList.add("indeterminate");
      fillEl.style.width = "40%";
    }
  }

  private hideProgressBar(
    trackEl: HTMLDivElement | undefined,
    fillEl: HTMLDivElement | undefined,
  ): void {
    if (!trackEl || !fillEl) return;
    trackEl.classList.add("hidden");
    fillEl.classList.remove("indeterminate");
    fillEl.style.width = "0%";
  }

  public updateDownloadProgress(prog: ModelDownloadProgress): void {
    if (!this.modelStatusEl) return;
    if (prog.done) {
      this.modelStatusEl.textContent = `Ready: ${prog.filename}`;
      this.hideProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl);
      if (this.modelBtnEl) this.modelBtnEl.disabled = false;
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(0);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      this.modelStatusEl.textContent = `Downloading ${prog.filename}: ${mb} MB${pct}`;
      this.setProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl, prog.percent);
    }
  }

  public updateTtsDownloadProgress(prog: TtsDownloadProgress): void {
    if (!this.ttsStatusEl) return;
    if (prog.done) {
      this.ttsStatusEl.textContent = "Loading Pocket TTS (18M)...";
      this.hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(1);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      this.ttsStatusEl.textContent = `Downloading ${prog.filename}: ${mb} MB${pct}`;
      this.setProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl, prog.percent);
    }
  }

  private syncProviderPanels(): void {
    if (!this.providerSelectEl || !this.localPanelEl || !this.openaiPanelEl) return;
    const prov = this.providerSelectEl.value;
    const isRemote = prov !== "local";
    this.localPanelEl.classList.toggle("hidden", isRemote);
    this.openaiPanelEl.classList.toggle("hidden", !isRemote);
    if (this.showFreeRowEl) {
      this.showFreeRowEl.classList.toggle("hidden", prov !== "openrouter");
    }
    if (this.chatOnlyRowEl) {
      this.chatOnlyRowEl.classList.toggle("hidden", prov !== "openai" && prov !== "agnes");
    }
  }

  private async refreshRemoteModels(): Promise<void> {
    if (!this.providerSelectEl || !this.remoteModelSelectEl || !this.remoteModelStatusEl) return;
    const provider = this.providerSelectEl.value;
    if (provider === "local") return;

    const seq = ++this.remoteModelReqSeq;
    const remote = this.llmSettings?.remotes?.[provider];
    const baseUrl = this.openaiUrlInput?.value || remote?.base_url || "";
    const apiKey = this.openaiKeyInput?.value ?? "";
    const freeOnly = provider === "openrouter" ? Boolean(this.showFreeInput?.checked) : false;
    const chatOnly = provider === "openrouter" ? true : Boolean(this.chatOnlyInput?.checked);

    if (this.remoteRefreshBtnEl) this.remoteRefreshBtnEl.disabled = true;
    this.remoteModelStatusEl.textContent = "Fetching models...";

    try {
      const models = await this.handlers.onListRemoteModels(provider, baseUrl, apiKey, freeOnly, chatOnly);
      if (seq !== this.remoteModelReqSeq) return;

      const currentModel = (this.openaiModelInput?.value || remote?.model || "").trim();
      this.remoteModelSelectEl.innerHTML = "";
      for (const m of models) {
        const opt = document.createElement("option");
        opt.value = m.id;
        opt.textContent = m.id;
        opt.title = m.name;
        this.remoteModelSelectEl.appendChild(opt);
      }

      if (currentModel && !models.some((m) => m.id === currentModel)) {
        const customOpt = document.createElement("option");
        customOpt.value = currentModel;
        customOpt.textContent = `${currentModel} (custom)`;
        this.remoteModelSelectEl.appendChild(customOpt);
      }
      if (currentModel) {
        this.remoteModelSelectEl.value = currentModel;
      }

      const tag = freeOnly ? " :free" : chatOnly ? " chat" : "";
      this.remoteModelStatusEl.textContent = `${models.length}${tag} model(s) loaded`;
    } catch (err) {
      if (seq !== this.remoteModelReqSeq) return;
      this.remoteModelStatusEl.textContent = `Model list: ${String(err)}`;
    } finally {
      if (seq === this.remoteModelReqSeq && this.remoteRefreshBtnEl) {
        this.remoteRefreshBtnEl.disabled = false;
      }
    }
  }

  public setStateFpsMap(map: Record<string, number>): void {
    this.stateFpsMap = { ...map };
    this.renderSpeedSliders();
  }

  public async refreshSkins(): Promise<void> {
    try {
      const skins = await this.handlers.onListSkins();
      this.skinList = skins;
      if (this.skinPickerBtnEl && this.activeSkinId) {
        this.skinPickerBtnEl.textContent = this.activeSkinId;
      } else if (this.skinPickerBtnEl && skins.length > 0) {
        this.skinPickerBtnEl.textContent = skins[0];
      }
      this.renderSkinMenuOptions();
    } catch {
      // Ignore if offline
    }
  }

  private renderSkinMenuOptions(): void {
    if (!this.skinPickerMenuEl) return;
    this.skinPickerMenuEl.innerHTML = "";
    this.skinList.forEach((id, idx) => {
      const opt = document.createElement("button");
      opt.type = "button";
      opt.className = "skin-picker-option";
      opt.setAttribute("role", "option");
      const isSelected = id === this.activeSkinId;
      opt.setAttribute("aria-selected", String(isSelected));
      if (isSelected) opt.classList.add("selected");
      if (idx === this.highlightedSkinIdx) opt.classList.add("highlighted");
      opt.textContent = id;
      opt.onmouseenter = () => {
        void this.highlightSkinIndex(idx);
      };
      opt.onclick = () => {
        void this.selectSkinFromPicker(id);
      };
      this.skinPickerMenuEl.appendChild(opt);
    });
  }

  private isSkinMenuOpen(): boolean {
    return Boolean(this.skinPickerMenuEl && !this.skinPickerMenuEl.classList.contains("hidden"));
  }

  private openSkinPicker(): void {
    if (!this.skinPickerMenuEl || !this.skinPickerBtnEl) return;
    this.highlightedSkinIdx = Math.max(0, this.skinList.indexOf(this.activeSkinId));
    this.renderSkinMenuOptions();
    this.skinPickerMenuEl.classList.remove("hidden");
    this.skinPickerBtnEl.setAttribute("aria-expanded", "true");
    this.positionSkinMenu();
    if (this.skinList.length > 0) {
      void this.highlightSkinIndex(this.highlightedSkinIdx);
    }
    this.handlers.onLayoutChange?.();
  }

  private closeSkinPicker(notify = true): void {
    if (this.skinPickerMenuEl) {
      this.skinPickerMenuEl.classList.add("hidden");
    }
    if (this.skinPreviewEl) {
      this.skinPreviewEl.classList.add("hidden");
    }
    if (this.skinPickerBtnEl) {
      this.skinPickerBtnEl.setAttribute("aria-expanded", "false");
    }
    this.highlightedSkinIdx = -1;
    if (notify) {
      this.handlers.onLayoutChange?.();
    }
  }

  private positionSkinMenu(): void {
    if (!this.skinPickerBtnEl || !this.skinPickerMenuEl) return;
    const btnRect = this.skinPickerBtnEl.getBoundingClientRect();
    const menuW = Math.max(160, btnRect.width);
    const menuH = this.skinPickerMenuEl.offsetHeight || Math.min(200, this.skinList.length * 28 + 8);
    let left = Math.max(8, Math.min(btnRect.left, window.innerWidth - menuW - 8));
    let top = btnRect.bottom + 4;
    if (top + menuH > window.innerHeight - 8) {
      top = Math.max(8, btnRect.top - menuH - 4);
    }
    this.skinPickerMenuEl.style.left = `${left}px`;
    this.skinPickerMenuEl.style.top = `${top}px`;
    this.skinPickerMenuEl.style.minWidth = `${menuW}px`;
  }

  private positionSkinPreview(): void {
    if (!this.skinPickerMenuEl || !this.skinPreviewEl) return;
    const menuRect = this.skinPickerMenuEl.getBoundingClientRect();
    const prevW = this.skinPreviewEl.offsetWidth || 168;
    const prevH = this.skinPreviewEl.offsetHeight || 220;
    let left = menuRect.right + 8;
    if (left + prevW > window.innerWidth - 8) {
      left = Math.max(8, menuRect.left - prevW - 8);
    }
    const top = Math.max(8, Math.min(menuRect.top, window.innerHeight - prevH - 8));
    this.skinPreviewEl.style.left = `${left}px`;
    this.skinPreviewEl.style.top = `${top}px`;
  }

  private async highlightSkinIndex(idx: number): Promise<void> {
    if (idx < 0 || idx >= this.skinList.length) return;
    this.highlightedSkinIdx = idx;
    const opts = this.skinPickerMenuEl.querySelectorAll(".skin-picker-option");
    opts.forEach((el, i) => {
      el.classList.toggle("highlighted", i === idx);
    });
    const skinId = this.skinList[idx];
    const reqId = ++this.previewReqSeq;
    let preview = this.previewCache.get(skinId);
    if (!preview) {
      try {
        preview = await this.handlers.onGetSkinPreview(skinId);
        this.previewCache.set(skinId, preview);
      } catch {
        return;
      }
    }
    if (reqId !== this.previewReqSeq || !this.isSkinMenuOpen()) return;
    let img = this.previewImageCache.get(skinId);
    if (!img) {
      try {
        img = await new Promise<HTMLImageElement>((resolve, reject) => {
          const decoded = new Image();
          decoded.onload = () => resolve(decoded);
          decoded.onerror = () => reject(new Error(`Failed to decode idle preview for ${skinId}`));
          decoded.src = preview!.idle_sheet_data_url;
        });
        this.previewImageCache.set(skinId, img);
      } catch {
        return;
      }
    }
    if (reqId !== this.previewReqSeq || !this.isSkinMenuOpen()) return;
    const scale = Math.min(1.0, 148 / preview.frame_width, 168 / preview.frame_height);
    const drawW = Math.max(16, Math.round(preview.frame_width * scale));
    const drawH = Math.max(16, Math.round(preview.frame_height * scale));
    this.skinPreviewCanvasEl.width = drawW;
    this.skinPreviewCanvasEl.height = drawH;
    const ctx = this.skinPreviewCanvasEl.getContext("2d");
    if (ctx) {
      ctx.clearRect(0, 0, drawW, drawH);
      ctx.imageSmoothingEnabled = false;
      ctx.drawImage(img, 0, 0, preview.frame_width, preview.frame_height, 0, 0, drawW, drawH);
    }
    this.skinPreviewNameEl.textContent = preview.name;
    this.skinPreviewDimsEl.textContent = `${preview.frame_width}×${preview.frame_height}px`;
    this.skinPreviewEl.classList.remove("hidden");
    this.positionSkinPreview();
    this.handlers.onLayoutChange?.();
  }

  private async selectSkinFromPicker(skinId: string): Promise<void> {
    this.closeSkinPicker(false);
    this.setActiveSkin(skinId);
    await this.handlers.onSelectSkin(skinId);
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
      this.closeSkinPicker(false);
      this.el.classList.add("hidden");
      this.handlers.onLayoutChange?.();
    };
    header.appendChild(title);
    header.appendChild(closeBtn);
    this.bindDrag(header, closeBtn);
    this.el.appendChild(header);

    const scrollBody = document.createElement("div");
    scrollBody.className = "config-scroll";

    // General & Skin
    const { details: genAcc, body: genSec } = this.makeCollapsibleSection("General & Skin", true);

    const skinRow = document.createElement("div");
    skinRow.className = "config-row";
    const skinLbl = document.createElement("span");
    skinLbl.textContent = "Skin";
    this.skinPickerBtnEl = document.createElement("button");
    this.skinPickerBtnEl.type = "button";
    this.skinPickerBtnEl.className = "gremlin-select skin-picker-btn";
    this.skinPickerBtnEl.setAttribute("aria-haspopup", "listbox");
    this.skinPickerBtnEl.setAttribute("aria-expanded", "false");
    this.skinPickerBtnEl.textContent = this.activeSkinId || "Select skin...";
    this.skinPickerBtnEl.onclick = (ev) => {
      ev.stopPropagation();
      if (this.isSkinMenuOpen()) {
        this.closeSkinPicker();
      } else {
        this.openSkinPicker();
      }
    };
    this.skinPickerBtnEl.onkeydown = (ev) => {
      if (ev.key === "ArrowDown" || ev.key === "ArrowUp") {
        ev.preventDefault();
        if (!this.isSkinMenuOpen()) {
          this.openSkinPicker();
          return;
        }
        if (this.skinList.length === 0) return;
        const delta = ev.key === "ArrowDown" ? 1 : -1;
        const next = (this.highlightedSkinIdx + delta + this.skinList.length) % this.skinList.length;
        void this.highlightSkinIndex(next);
      } else if (ev.key === "Enter" && this.isSkinMenuOpen() && this.highlightedSkinIdx >= 0) {
        ev.preventDefault();
        void this.selectSkinFromPicker(this.skinList[this.highlightedSkinIdx]);
      } else if (ev.key === "Escape" && this.isSkinMenuOpen()) {
        ev.preventDefault();
        this.closeSkinPicker();
      }
    };
    skinRow.appendChild(skinLbl);
    skinRow.appendChild(this.skinPickerBtnEl);
    genSec.appendChild(skinRow);

    const mountRoot = document.getElementById("overlay-root") ?? document.body;
    this.skinPickerMenuEl = document.createElement("div");
    this.skinPickerMenuEl.className = "skin-picker-menu hidden";
    this.skinPickerMenuEl.setAttribute("role", "listbox");

    this.skinPreviewEl = document.createElement("div");
    this.skinPreviewEl.className = "skin-preview-popover hidden";
    this.skinPreviewCanvasEl = document.createElement("canvas");
    this.skinPreviewCanvasEl.className = "skin-preview-canvas";
    const meta = document.createElement("div");
    meta.className = "skin-preview-meta";
    this.skinPreviewNameEl = document.createElement("div");
    this.skinPreviewNameEl.className = "skin-preview-name";
    this.skinPreviewDimsEl = document.createElement("div");
    this.skinPreviewDimsEl.className = "skin-preview-dims";
    meta.appendChild(this.skinPreviewNameEl);
    meta.appendChild(this.skinPreviewDimsEl);
    this.skinPreviewEl.appendChild(this.skinPreviewCanvasEl);
    this.skinPreviewEl.appendChild(meta);
    mountRoot.appendChild(this.skinPickerMenuEl);
    mountRoot.appendChild(this.skinPreviewEl);

    window.addEventListener("mousedown", (ev: MouseEvent) => {
      if (!this.isSkinMenuOpen()) return;
      const target = ev.target as Node | null;
      if (
        target &&
        (this.skinPickerBtnEl.contains(target) ||
          this.skinPickerMenuEl.contains(target) ||
          this.skinPreviewEl.contains(target))
      ) {
        return;
      }
      this.closeSkinPicker();
    });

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
    scrollBody.appendChild(genAcc);

    // LLM & Models
    const { details: llmAcc, body: llmSec } = this.makeCollapsibleSection("LLM & Models", false);

    const provRow = document.createElement("div");
    provRow.className = "config-row";
    const provLbl = document.createElement("span");
    provLbl.textContent = "Provider";
    this.providerSelectEl = document.createElement("select");
    this.providerSelectEl.className = "gremlin-select";
    for (const [val, label] of [
      ["local", "Local (llama.cpp)"],
      ["openrouter", "OpenRouter (Free Router)"],
      ["agnes", "Agnes AI"],
      ["openai", "OpenAI / Custom"],
    ]) {
      const o = document.createElement("option");
      o.value = val;
      o.textContent = label;
      this.providerSelectEl.appendChild(o);
    }
    this.providerSelectEl.onchange = () => {
      const selected = this.providerSelectEl.value;
      this.populateRemoteInputs(selected);
      this.syncProviderPanels();
      void this.saveLlmConfig();
      if (selected !== "local") {
        void this.refreshRemoteModels();
      }
    };
    provRow.appendChild(provLbl);
    provRow.appendChild(this.providerSelectEl);
    llmSec.appendChild(provRow);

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
      if (selected?.configured) {
        void this.saveLlmConfig();
      } else if (this.modelStatusEl && selected) {
        this.modelStatusEl.textContent = `Backend '${selected.name}' not installed. Click Install.`;
      }
    };
    this.backendInstallBtnEl = document.createElement("button");
    this.backendInstallBtnEl.className = "gremlin-btn";
    this.backendInstallBtnEl.textContent = "Install";
    this.backendInstallBtnEl.onclick = async () => {
      const name = this.backendSelectEl.value;
      if (!name) return;
      this.backendInstallBtnEl.disabled = true;
      this.modelStatusEl.textContent = `Fetching latest llama.cpp ${name} release...`;
      try {
        const updated = await this.handlers.onInstallBackend(name);
        this.setLlmSettings(updated);
        this.modelStatusEl.textContent = `Ready: ${name}`;
      } catch (err) {
        this.modelStatusEl.textContent = `Error: ${String(err)}`;
        this.hideProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl);
      } finally {
        this.backendInstallBtnEl.disabled = false;
      }
    };
    backendRow.appendChild(backendLbl);
    backendRow.appendChild(this.backendSelectEl);
    backendRow.appendChild(this.backendInstallBtnEl);
    this.localPanelEl.appendChild(backendRow);

    const modelRow = document.createElement("div");
    modelRow.className = "config-row";
    const modelLbl = document.createElement("span");
    modelLbl.textContent = "Model";
    this.modelSelectEl = document.createElement("select");
    this.modelSelectEl.className = "gremlin-select";
    this.modelSelectEl.style.flex = "1";
    this.modelSelectEl.style.minWidth = "0";
    this.modelSelectEl.onchange = () => {
      this.syncLocalModelAction();
    };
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
        this.hideProgressBar(this.modelProgressTrackEl, this.modelProgressFillEl);
      } finally {
        this.modelBtnEl.disabled = false;
      }
    };
    modelRow.appendChild(modelLbl);
    modelRow.appendChild(this.modelSelectEl);
    modelRow.appendChild(this.modelBtnEl);
    this.modelStatusEl = document.createElement("div");
    this.modelStatusEl.className = "config-status-text";
    this.modelStatusEl.textContent = "Edit config.default.json for custom GGUFs.";
    const modelBar = this.makeProgressBar();
    this.modelProgressTrackEl = modelBar.trackEl;
    this.modelProgressFillEl = modelBar.fillEl;
    this.localPanelEl.appendChild(modelRow);
    this.localPanelEl.appendChild(this.modelStatusEl);
    this.localPanelEl.appendChild(this.modelProgressTrackEl);
    llmSec.appendChild(this.localPanelEl);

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
      if (chosen && this.openaiModelInput) {
        this.openaiModelInput.value = chosen;
        void this.saveLlmConfig();
      }
    };
    this.remoteRefreshBtnEl = document.createElement("button");
    this.remoteRefreshBtnEl.className = "gremlin-btn";
    this.remoteRefreshBtnEl.textContent = "↻";
    this.remoteRefreshBtnEl.title = "Fetch models from provider /v1/models";
    this.remoteRefreshBtnEl.onclick = () => void this.refreshRemoteModels();
    remoteModelRow.appendChild(this.remoteModelSelectEl);
    remoteModelRow.appendChild(this.remoteRefreshBtnEl);

    this.showFreeRowEl = document.createElement("label");
    this.showFreeRowEl.className = "web-toggle-label";
    this.showFreeInput = document.createElement("input");
    this.showFreeInput.type = "checkbox";
    this.showFreeInput.checked = true;
    this.showFreeInput.onchange = () => void this.refreshRemoteModels();
    const showFreeSpan = document.createElement("span");
    showFreeSpan.textContent = "Show :free";
    this.showFreeRowEl.appendChild(this.showFreeInput);
    this.showFreeRowEl.appendChild(showFreeSpan);

    this.chatOnlyRowEl = document.createElement("label");
    this.chatOnlyRowEl.className = "web-toggle-label hidden";
    this.chatOnlyInput = document.createElement("input");
    this.chatOnlyInput.type = "checkbox";
    this.chatOnlyInput.checked = true;
    this.chatOnlyInput.onchange = () => void this.refreshRemoteModels();
    const chatOnlySpan = document.createElement("span");
    chatOnlySpan.textContent = "Chat models only";
    this.chatOnlyRowEl.appendChild(this.chatOnlyInput);
    this.chatOnlyRowEl.appendChild(chatOnlySpan);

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
    this.openaiUrlInput = document.createElement("input");
    this.openaiUrlInput.type = "text";
    this.openaiUrlInput.className = "config-input";
    this.openaiUrlInput.placeholder = "Base URL (https://.../v1)";
    const saveOpenAiBtn = document.createElement("button");
    saveOpenAiBtn.className = "gremlin-btn";
    saveOpenAiBtn.textContent = "Save Provider Config";
    saveOpenAiBtn.onclick = () => void this.saveLlmConfig();
    this.openaiPanelEl.appendChild(remoteModelRow);
    this.openaiPanelEl.appendChild(this.showFreeRowEl);
    this.openaiPanelEl.appendChild(this.chatOnlyRowEl);
    this.openaiPanelEl.appendChild(this.remoteModelStatusEl);
    this.openaiPanelEl.appendChild(this.openaiKeyInput);
    this.openaiPanelEl.appendChild(this.openaiModelInput);
    this.openaiPanelEl.appendChild(this.openaiUrlInput);
    this.openaiPanelEl.appendChild(saveOpenAiBtn);
    llmSec.appendChild(this.openaiPanelEl);
    scrollBody.appendChild(llmAcc);

    // Voice & TTS (Pocket TTS 18M)
    const { details: ttsAcc, body: ttsSec } = this.makeCollapsibleSection("Voice & TTS (Pocket TTS 18M)", false);
    this.ttsEnabledInput = this.makeToggle(ttsSec, "Enable Local TTS (Pocket TTS 18M)", async (v) => {
      const next = await this.handlers.onSaveTtsSettings(
        v,
        Boolean(this.ttsAutoSpeakInput?.checked),
        this.ttsVoiceSelectEl?.value ?? "",
      );
      this.setTtsStatus(next);
    });
    this.ttsAutoSpeakInput = this.makeToggle(ttsSec, "Auto-speak chat replies", async (v) => {
      const next = await this.handlers.onSaveTtsSettings(
        Boolean(this.ttsEnabledInput?.checked),
        v,
        this.ttsVoiceSelectEl?.value ?? "",
      );
      this.setTtsStatus(next);
    });

    const ttsVoiceRow = document.createElement("div");
    ttsVoiceRow.className = "config-row";
    const ttsVoiceLbl = document.createElement("span");
    ttsVoiceLbl.textContent = "Voice";
    this.ttsVoiceSelectEl = document.createElement("select");
    this.ttsVoiceSelectEl.className = "gremlin-select";
    this.ttsVoiceSelectEl.style.flex = "1";
    this.ttsVoiceSelectEl.style.minWidth = "0";
    this.ttsVoiceSelectEl.onchange = async () => {
      const next = await this.handlers.onSaveTtsSettings(
        Boolean(this.ttsEnabledInput?.checked),
        Boolean(this.ttsAutoSpeakInput?.checked),
        this.ttsVoiceSelectEl.value,
      );
      this.setTtsStatus(next);
    };
    ttsVoiceRow.appendChild(ttsVoiceLbl);
    ttsVoiceRow.appendChild(this.ttsVoiceSelectEl);
    ttsSec.appendChild(ttsVoiceRow);

    this.ttsVoiceDescEl = document.createElement("div");
    this.ttsVoiceDescEl.className = "config-status-text hidden";
    ttsSec.appendChild(this.ttsVoiceDescEl);

    const ttsBtnRow = document.createElement("div");
    ttsBtnRow.className = "config-row";
    this.ttsLoadBtnEl = document.createElement("button");
    this.ttsLoadBtnEl.className = "gremlin-btn";
    this.ttsLoadBtnEl.textContent = "Load Pocket TTS (18M)";
    this.ttsLoadBtnEl.onclick = async () => {
      this.ttsLoadBtnEl.disabled = true;
      if (this.ttsStatusEl) {
        this.ttsStatusEl.textContent = "Loading / downloading Pocket TTS (18M)...";
      }
      try {
        const next = await this.handlers.onWarmupTts();
        this.setTtsStatus(next);
      } catch (err) {
        if (this.ttsStatusEl) {
          this.ttsStatusEl.textContent = `Error: ${String(err)}`;
        }
      } finally {
        this.ttsLoadBtnEl.disabled = false;
        this.hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      }
    };
    this.ttsTestBtnEl = document.createElement("button");
    this.ttsTestBtnEl.className = "gremlin-btn";
    this.ttsTestBtnEl.textContent = "Test";
    this.ttsTestBtnEl.title = "Speak a test phrase";
    this.ttsTestBtnEl.onclick = async () => {
      try {
        await this.handlers.onTestSpeak("Hello! Word Gremlin is ready to speak.", "settings-test");
      } catch (err) {
        if (this.ttsStatusEl) {
          this.ttsStatusEl.textContent = `Error: ${String(err)}`;
        }
      }
    };
    ttsBtnRow.appendChild(this.ttsLoadBtnEl);
    ttsBtnRow.appendChild(this.ttsTestBtnEl);
    ttsSec.appendChild(ttsBtnRow);

    this.ttsStatusEl = document.createElement("div");
    this.ttsStatusEl.className = "config-status-text";
    this.ttsStatusEl.textContent = "Not loaded • english_18m_refl_2026-10";
    const ttsBar = this.makeProgressBar();
    this.ttsProgressTrackEl = ttsBar.trackEl;
    this.ttsProgressFillEl = ttsBar.fillEl;
    ttsSec.appendChild(this.ttsStatusEl);
    ttsSec.appendChild(this.ttsProgressTrackEl);
    scrollBody.appendChild(ttsAcc);

    // Theme & Colors (HSV Hue Cycle & Custom Override)
    const { details: colorAcc, body: colorSec } = this.makeCollapsibleSection("Theme & Colors", false);

    this.hueCycleInput = this.makeToggle(colorSec, "HSV Hue Cycle", async (v) => {
      this.themeColorState = { ...this.themeColorState, hue_cycle: v };
      await this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
    });
    this.customColorInput = this.makeToggle(colorSec, "Custom Color Override", async (v) => {
      this.themeColorState = { ...this.themeColorState, custom_enabled: v };
      await this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
    });

    const swatchRow = document.createElement("div");
    swatchRow.className = "theme-color-row";
    const swatchLbl = document.createElement("span");
    swatchLbl.textContent = "Accent";
    this.colorSwatchEl = document.createElement("span");
    this.colorSwatchEl.className = "theme-swatch";
    this.colorHexEl = document.createElement("span");
    this.colorHexEl.className = "size-metric";
    swatchRow.appendChild(swatchLbl);
    swatchRow.appendChild(this.colorSwatchEl);
    swatchRow.appendChild(this.colorHexEl);
    colorSec.appendChild(swatchRow);

    const makeHsvSlider = (
      label: string,
      min: number,
      max: number,
      step: number,
      val: number,
      unit: string,
      onInputVal: (n: number) => void,
    ): [HTMLInputElement, HTMLElement] => {
      const row = document.createElement("div");
      row.className = "theme-slider-row";
      const lbl = document.createElement("span");
      lbl.textContent = label;
      const slider = document.createElement("input");
      slider.type = "range";
      slider.min = String(min);
      slider.max = String(max);
      slider.step = String(step);
      slider.value = String(val);
      const valEl = document.createElement("span");
      valEl.textContent = `${val}${unit}`;
      slider.oninput = () => {
        const n = Number(slider.value);
        valEl.textContent = `${n}${unit}`;
        onInputVal(n);
        this.syncThemeSwatch();
        void this.handlers.onSaveThemeColor({ ...this.themeColorState }, false);
      };
      slider.onchange = () => {
        const n = Number(slider.value);
        onInputVal(n);
        this.syncThemeSwatch();
        void this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
      };
      row.appendChild(lbl);
      row.appendChild(slider);
      row.appendChild(valEl);
      colorSec.appendChild(row);
      return [slider, valEl];
    };

    [this.cycleSliderEl, this.cycleValEl] = makeHsvSlider("Cycle", 10, 600, 5, this.themeColorState.cycle_seconds, "s", (n) => {
      this.themeColorState.cycle_seconds = n;
    });
    [this.hueSliderEl, this.hueValEl] = makeHsvSlider("Hue", 0, 359, 1, this.themeColorState.hue, "°", (n) => {
      this.themeColorState.hue = n;
    });
    [this.satSliderEl, this.satValEl] = makeHsvSlider("Sat", 0, 100, 1, this.themeColorState.saturation, "%", (n) => {
      this.themeColorState.saturation = n;
    });
    [this.valSliderEl, this.valValEl] = makeHsvSlider("Val", 20, 100, 1, this.themeColorState.value, "%", (n) => {
      this.themeColorState.value = n;
    });
    this.syncThemeSwatch();
    scrollBody.appendChild(colorAcc);

    // Action Speed Sliders
    const { details: speedAcc, body: speedSec } = this.makeCollapsibleSection("Action Speeds (FPS)", false);

    this.speedsEl = document.createElement("div");
    this.speedsEl.className = "speed-sliders-panel";
    this.renderSpeedSliders();
    speedSec.appendChild(this.speedsEl);
    scrollBody.appendChild(speedAcc);
    this.el.appendChild(scrollBody);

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
    const remote = this.llmSettings?.remotes?.[provider];
    const baseUrl = this.openaiUrlInput?.value || remote?.base_url || "";
    const model = this.openaiModelInput?.value || remote?.model || "";
    const apiKey = this.openaiKeyInput?.value ?? "";
    const activeBackend = this.backendSelectEl?.value || this.llmSettings?.active_backend || "";
    try {
      const updated = await this.handlers.onSaveLlmSettings(
        provider,
        baseUrl,
        model,
        apiKey,
        activeBackend,
      );
      this.setLlmSettings(updated);
    } catch (err) {
      if (this.modelStatusEl) {
        this.modelStatusEl.textContent = `Error: ${String(err)}`;
      }
    }
  }

  private makeCollapsibleSection(
    titleText: string,
    defaultOpen: boolean,
  ): { details: HTMLDetailsElement; body: HTMLDivElement } {
    const details = document.createElement("details");
    details.className = "config-accordion";
    details.open = defaultOpen;
    details.addEventListener("toggle", () => {
      this.handlers.onLayoutChange?.();
    });
    const summary = document.createElement("summary");
    summary.className = "config-accordion-summary";
    summary.textContent = titleText;
    const body = document.createElement("div");
    body.className = "config-section config-accordion-body";
    details.appendChild(summary);
    details.appendChild(body);
    return { details, body };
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
      if (this.pinnedPos) {
        this.handlers.onPositionCommit?.(Math.round(this.pinnedPos[0]), Math.round(this.pinnedPos[1]));
      }
      this.handlers.onLayoutChange?.();
    });
  }
}
