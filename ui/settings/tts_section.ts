import { Icons } from "../icons";
import type { TtsDownloadProgress, TtsParamOverrides, TtsStatus, TtsVoiceOption } from "../types";
import {
  type ConfigHandlers,
  hideProgressBar,
  makeCollapsibleSection,
  makeProgressBar,
  makeToggle,
  makeTuningSliderRow,
  setProgressBar,
} from "./ui_helpers";

function formatVoiceDisplayName(voiceId: string, voices: TtsVoiceOption[]): string {
  const clean = voiceId.trim();
  if (!clean) {
    return "default";
  }
  const match = voices.find((v) => v.name.toLowerCase() === clean.toLowerCase());
  if (match?.label) {
    return match.label.replace(/^★\s*/, "");
  }
  const lower = clean.toLowerCase();
  if (lower.endsWith(":hq")) {
    return `${clean.slice(0, -3)} (HQ)`;
  }
  if (lower.endsWith(":lt")) {
    return `${clean.slice(0, -3)} (LT)`;
  }
  return clean;
}

export class TtsSection {
  public readonly details: HTMLDetailsElement;
  private ttsEnabledInput!: HTMLInputElement;
  private ttsAutoSpeakInput!: HTMLInputElement;
  private expressiveEnabledInput!: HTMLInputElement;
  private expressiveToggleLabelEl: HTMLLabelElement | null = null;
  private expressiveHintEl!: HTMLDivElement;
  private dspProfileSelectEl!: HTMLSelectElement;
  private quantRowEl!: HTMLDivElement;
  private quantSelectEl!: HTMLSelectElement;
  private quantizeMimiInput!: HTMLInputElement;
  private quantizeMimiLabelEl: HTMLLabelElement | null = null;
  private randomizeSeedInput!: HTMLInputElement;
  private randomizeSeedLabelEl: HTMLLabelElement | null = null;
  private ttsVoiceSelectEl!: HTMLSelectElement;
  private ttsVoiceDescEl!: HTMLDivElement;
  private ttsLoadBtnEl!: HTMLButtonElement;
  private ttsTestBtnEl!: HTMLButtonElement;
  private ttsResetBtnEl!: HTMLButtonElement;
  private ttsStatusEl!: HTMLDivElement;
  private ttsProgressTrackEl!: HTMLDivElement;
  private ttsProgressFillEl!: HTMLDivElement;

  private speedSlider!: HTMLInputElement;
  private speedValEl!: HTMLSpanElement;
  private tempSlider!: HTMLInputElement;
  private tempValEl!: HTMLSpanElement;
  private stepsRow!: HTMLDivElement;
  private stepsSlider!: HTMLInputElement;
  private stepsValEl!: HTMLSpanElement;
  private noiseRow!: HTMLDivElement;
  private noiseSlider!: HTMLInputElement;
  private noiseValEl!: HTMLSpanElement;
  private eosRow!: HTMLDivElement;
  private eosSlider!: HTMLInputElement;
  private eosValEl!: HTMLSpanElement;

  private overrides: TtsParamOverrides = {
    speed: false,
    temperature: false,
    sampler_decode_steps: false,
    noise_clamp: false,
    eos_threshold: false,
  };
  private bodyEl: HTMLDivElement;
  private saveReqSeq = 0;
  private loading = false;
  private saving = false;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Voice & TTS (Pocket TTS)", false, () =>
      this.handlers.onLayoutChange?.(),
    );
    this.details = details;
    this.bodyEl = body;
    this.build(body);
  }

  private syncBusyState(): void {
    const busy = this.loading || this.saving;
    this.bodyEl.classList.toggle("config-section-busy", busy);
    this.bodyEl.setAttribute("aria-busy", busy ? "true" : "false");
  }

  private build(ttsSec: HTMLDivElement): void {
    this.ttsEnabledInput = makeToggle(ttsSec, "Enable Local TTS (Pocket TTS)", () =>
      this.persistTtsSettings(),
    );
    this.ttsAutoSpeakInput = makeToggle(ttsSec, "Auto-speak chat replies", () =>
      this.persistTtsSettings(),
    );
    this.expressiveEnabledInput = makeToggle(ttsSec, "Voice Mode: Emotional Prosody", () =>
      this.persistTtsSettings(),
    );
    this.expressiveToggleLabelEl = this.expressiveEnabledInput.closest("label");
    this.expressiveHintEl = document.createElement("div");
    this.expressiveHintEl.className = "config-status-text";
    this.expressiveHintEl.textContent = "Normal mode (active skin has no expressive voice pack)";
    ttsSec.appendChild(this.expressiveHintEl);

    const fxRow = document.createElement("div");
    fxRow.className = "config-row";
    const fxLbl = document.createElement("span");
    fxLbl.textContent = "Audio FX";
    this.dspProfileSelectEl = document.createElement("select");
    this.dspProfileSelectEl.className = "gremlin-select";
    this.dspProfileSelectEl.style.flex = "1";
    this.dspProfileSelectEl.style.minWidth = "0";
    const fxPresets: Array<[string, string]> = [
      ["post-gen-tts", "Post-Gen TTS (Studio Default)"],
      ["raw-clone", "Raw Clone (-18 LUFS Transparent)"],
      ["pre-extract", "Dry / Linear (0% THD)"],
      ["spoken-word", "Spoken Word / Podcast"],
      ["broadcast-vo", "Broadcast VO (EBU R128)"],
      ["music-lead", "Studio Presence"],
      ["off", "Off (Raw PCM Bypass)"],
    ];
    for (const [value, label] of fxPresets) {
      const opt = document.createElement("option");
      opt.value = value;
      opt.textContent = label;
      this.dspProfileSelectEl.appendChild(opt);
    }
    this.dspProfileSelectEl.value = "post-gen-tts";
    this.dspProfileSelectEl.onchange = () => void this.persistTtsSettings();
    fxRow.appendChild(fxLbl);
    fxRow.appendChild(this.dspProfileSelectEl);
    ttsSec.appendChild(fxRow);

    const quantRow = document.createElement("div");
    quantRow.className = "config-row";
    this.quantRowEl = quantRow;
    const quantLbl = document.createElement("span");
    quantLbl.textContent = "Quant";
    this.quantSelectEl = document.createElement("select");
    this.quantSelectEl.className = "gremlin-select";
    this.quantSelectEl.style.flex = "1";
    this.quantSelectEl.style.minWidth = "0";
    for (const [value, label] of [
      ["q8_0", "Q8_0 (Balanced)"],
      ["q4_0", "Q4_0 (Fastest)"],
    ] as const) {
      const opt = document.createElement("option");
      opt.value = value;
      opt.textContent = label;
      this.quantSelectEl.appendChild(opt);
    }
    this.quantSelectEl.value = "q8_0";
    this.quantSelectEl.onchange = () => void this.persistTtsSettings();
    quantRow.appendChild(quantLbl);
    quantRow.appendChild(this.quantSelectEl);
    ttsSec.appendChild(quantRow);

    this.quantizeMimiInput = makeToggle(ttsSec, "Q8 Mimi Decoder (Opt-In)", () =>
      this.persistTtsSettings(),
    );
    this.quantizeMimiLabelEl = this.quantizeMimiInput.closest("label");
    this.quantizeMimiInput.title =
      "Quantize Mimi decoder transformer & widest convs to q8_0 on CPU (reduces L3/DRAM traffic; slight fidelity/RAM tradeoff)";

    this.randomizeSeedInput = makeToggle(ttsSec, "Randomize Seed (Per Reply)", () =>
      this.persistTtsSettings(),
    );
    this.randomizeSeedLabelEl = this.randomizeSeedInput.closest("label");
    this.randomizeSeedInput.title =
      "Off: fixed manifest seed (42 / 0x2A). On: random seed each reply for natural variation.";

    const ttsVoiceRow = document.createElement("div");
    ttsVoiceRow.className = "config-row";
    const ttsVoiceLbl = document.createElement("span");
    ttsVoiceLbl.textContent = "Voice";
    this.ttsVoiceSelectEl = document.createElement("select");
    this.ttsVoiceSelectEl.className = "gremlin-select";
    this.ttsVoiceSelectEl.style.flex = "1";
    this.ttsVoiceSelectEl.style.minWidth = "0";
    this.ttsVoiceSelectEl.onchange = () => void this.persistTtsSettings();
    ttsVoiceRow.appendChild(ttsVoiceLbl);
    ttsVoiceRow.appendChild(this.ttsVoiceSelectEl);
    ttsSec.appendChild(ttsVoiceRow);

    this.ttsVoiceDescEl = document.createElement("div");
    this.ttsVoiceDescEl.className = "config-status-text hidden";
    ttsSec.appendChild(this.ttsVoiceDescEl);

    const runtimeTitle = document.createElement("div");
    runtimeTitle.className = "mcp-subsection-title";
    runtimeTitle.textContent = "Runtime Voice Controls";
    ttsSec.appendChild(runtimeTitle);

    const speedRow = makeTuningSliderRow(
      ttsSec,
      "Speed",
      0.5,
      2.0,
      0.05,
      1.0,
      (v) => `${v.toFixed(2)}×`,
      () => {
        this.overrides.speed = true;
        void this.persistTtsSettings();
      },
    );
    this.speedSlider = speedRow.slider;
    this.speedValEl = speedRow.valEl;

    const tempRow = makeTuningSliderRow(
      ttsSec,
      "Temp",
      0.0,
      1.5,
      0.05,
      0.3,
      (v) => v.toFixed(2),
      () => {
        this.overrides.temperature = true;
        void this.persistTtsSettings();
      },
    );
    this.tempSlider = tempRow.slider;
    this.tempValEl = tempRow.valEl;

    const stepsRow = makeTuningSliderRow(
      ttsSec,
      "Steps",
      1,
      20,
      1,
      1,
      (v) => String(Math.round(v)),
      () => {
        this.overrides.sampler_decode_steps = true;
        void this.persistTtsSettings();
      },
    );
    this.stepsRow = stepsRow.row;
    this.stepsSlider = stepsRow.slider;
    this.stepsValEl = stepsRow.valEl;

    const noiseRow = makeTuningSliderRow(
      ttsSec,
      "Noise",
      0.0,
      5.0,
      0.1,
      0.0,
      (v) => (v <= 0 ? "Off" : v.toFixed(1)),
      (v) => {
        this.overrides.noise_clamp = v > 0;
        void this.persistTtsSettings();
      },
    );
    this.noiseRow = noiseRow.row;
    this.noiseSlider = noiseRow.slider;
    this.noiseValEl = noiseRow.valEl;

    const eosRow = makeTuningSliderRow(
      ttsSec,
      "EOS",
      -10.0,
      0.0,
      0.25,
      -1.0,
      (v) => v.toFixed(2),
      () => {
        this.overrides.eos_threshold = true;
        void this.persistTtsSettings();
      },
    );
    this.eosRow = eosRow.row;
    this.eosSlider = eosRow.slider;
    this.eosValEl = eosRow.valEl;

    const ttsBtnRow = document.createElement("div");
    ttsBtnRow.className = "config-row";
    this.ttsLoadBtnEl = document.createElement("button");
    this.ttsLoadBtnEl.className = "gremlin-btn";
    this.ttsLoadBtnEl.textContent = "Load TTS Model";
    this.ttsLoadBtnEl.onclick = async () => {
      this.ttsLoadBtnEl.disabled = true;
      this.ttsStatusEl.textContent = "Loading / downloading active TTS model...";
      try {
        const next = await this.handlers.onWarmupTts();
        this.setTtsStatus(next);
      } catch (err) {
        this.ttsStatusEl.textContent = `Error: ${String(err)}`;
      } finally {
        this.ttsLoadBtnEl.disabled = false;
        hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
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
        this.ttsStatusEl.textContent = `Error: ${String(err)}`;
      }
    };
    this.ttsResetBtnEl = document.createElement("button");
    this.ttsResetBtnEl.className = "gremlin-btn";
    this.ttsResetBtnEl.textContent = "Reset";
    this.ttsResetBtnEl.title = "Reset runtime voice sliders to active skin/model defaults";
    this.ttsResetBtnEl.disabled = true;
    this.ttsResetBtnEl.onclick = () => {
      this.overrides = {
        speed: false,
        temperature: false,
        sampler_decode_steps: false,
        noise_clamp: false,
        eos_threshold: false,
      };
      void this.persistTtsSettings();
    };
    ttsBtnRow.appendChild(this.ttsLoadBtnEl);
    ttsBtnRow.appendChild(this.ttsTestBtnEl);
    ttsBtnRow.appendChild(this.ttsResetBtnEl);
    ttsSec.appendChild(ttsBtnRow);

    this.ttsStatusEl = document.createElement("div");
    this.ttsStatusEl.className = "config-status-text";
    this.ttsStatusEl.textContent = "Not loaded • english_18m_refl_2026-10";
    const ttsBar = makeProgressBar();
    this.ttsProgressTrackEl = ttsBar.trackEl;
    this.ttsProgressFillEl = ttsBar.fillEl;
    ttsSec.appendChild(this.ttsStatusEl);
    ttsSec.appendChild(this.ttsProgressTrackEl);
  }

  public setTtsLoading(loading: boolean, message?: string): void {
    this.loading = loading;
    if (this.ttsLoadBtnEl) {
      this.ttsLoadBtnEl.disabled = loading;
    }
    if (loading && message && this.ttsStatusEl) {
      this.ttsStatusEl.textContent = message;
    }
    if (!loading) {
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    }
    this.syncBusyState();
  }

  public setActiveSpeakId(id: string | null): void {
    if (!this.ttsTestBtnEl) {
      return;
    }
    const active = id === "settings-test";
    this.ttsTestBtnEl.innerHTML = "";
    if (active) {
      this.ttsTestBtnEl.style.display = "inline-flex";
      this.ttsTestBtnEl.style.alignItems = "center";
      this.ttsTestBtnEl.style.gap = "4px";
      this.ttsTestBtnEl.appendChild(Icons.stop(9));
      this.ttsTestBtnEl.appendChild(document.createTextNode("Stop"));
    } else {
      this.ttsTestBtnEl.style.display = "";
      this.ttsTestBtnEl.textContent = "Test";
    }
    this.ttsTestBtnEl.title = active ? "Click to stop test audio" : "Speak a test phrase";
  }

  private syncExpressiveControls(status: TtsStatus): void {
    if (this.expressiveEnabledInput) {
      const disabled = !status.expressive_supported;
      this.expressiveEnabledInput.disabled = disabled;
      this.expressiveEnabledInput.checked =
        status.expressive_supported && status.expressive_enabled;
      this.expressiveToggleLabelEl?.classList.toggle("disabled", disabled);
      if (this.expressiveToggleLabelEl) {
        this.expressiveToggleLabelEl.title = disabled
          ? "Unavailable: selected voice does not support emotional prosody"
          : "Toggle emotional prosody tags and steering for expressive voices";
      }
    }
    if (!this.expressiveHintEl) {
      return;
    }
    if (!status.expressive_supported) {
      const isLite = status.effective_voice.toLowerCase().endsWith(":lt");
      this.expressiveHintEl.textContent = isLite
        ? "Lite 18m-refl voice (normal mode only)"
        : "Normal only (active voice has no expressive pack)";
      return;
    }
    if (!status.expressive_enabled) {
      this.expressiveHintEl.textContent = "Normal mode (toggle on for expressive prosody)";
      return;
    }
    const model = status.expressive_model ?? status.model;
    const stack = [status.expressive_steer_mode, status.expressive_hybrid_mode]
      .filter(Boolean)
      .join(" + ");
    this.expressiveHintEl.textContent = stack
      ? `Emotional • ${model} (${stack})`
      : `Emotional • ${model}`;
  }

  private syncQuantSelect(status: TtsStatus): void {
    if (!this.quantSelectEl) {
      return;
    }
    const isExpressive = status.expressive_supported;
    this.quantSelectEl.disabled = !isExpressive;
    this.quantRowEl?.classList.toggle("disabled", !isExpressive);
    if (!isExpressive) {
      this.quantSelectEl.value = "q8_0";
      if (this.quantRowEl) {
        this.quantRowEl.title =
          "Fixed at Q8_0 for 18m-refl models (Q4_0 applies to 100m-v2 expressive voices)";
      }
      return;
    }
    if (status.quant) {
      this.quantSelectEl.value = status.quant.toLowerCase().startsWith("q4") ? "q4_0" : "q8_0";
    }
    if (this.quantRowEl) {
      this.quantRowEl.title = "Quantization precision for expressive 100m-v2 models";
    }
  }

  private syncQuantizationControls(status: TtsStatus): void {
    const isExpressive = status.expressive_supported;
    this.syncQuantSelect(status);
    this.syncExpressiveCheckbox(
      this.quantizeMimiInput,
      this.quantizeMimiLabelEl,
      Boolean(status.quantize_mimi),
      isExpressive,
      "Quantize Mimi decoder transformer & widest convs to q8_0 on CPU (reduces L3/DRAM traffic; slight fidelity/RAM tradeoff)",
    );
    this.syncExpressiveCheckbox(
      this.randomizeSeedInput,
      this.randomizeSeedLabelEl,
      Boolean(status.randomize_seed),
      isExpressive,
      "Off: fixed manifest seed (42 / 0x2A). On: random seed each reply for natural variation.",
    );
  }

  private syncExpressiveCheckbox(
    input: HTMLInputElement | null,
    label: HTMLLabelElement | null,
    checked: boolean,
    isExpressive: boolean,
    activeTitle: string,
  ): void {
    if (!input) {
      return;
    }
    input.disabled = !isExpressive;
    input.checked = checked;
    label?.classList.toggle("disabled", !isExpressive);
    if (label) {
      label.title = isExpressive ? activeTitle : "Only applies to 100m-v2 expressive voices";
    }
  }

  private syncTuningSliders(status: TtsStatus): void {
    const isExpressive = status.expressive_supported;
    this.overrides = { ...status.overrides };
    if (this.ttsResetBtnEl) {
      const hasOverride = Object.values(this.overrides).some(Boolean);
      this.ttsResetBtnEl.disabled = !hasOverride;
    }

    const spd = status.speed ?? 1.0;
    this.speedSlider.value = String(spd);
    this.speedValEl.textContent = `${spd.toFixed(2)}×`;

    const tmp = status.temperature ?? status.default_temperature ?? 0.3;
    this.tempSlider.value = String(tmp);
    this.tempValEl.textContent = tmp.toFixed(2);

    const stp = status.supports_decode_steps ? (status.sampler_decode_steps ?? 1) : 1;
    this.stepsSlider.value = String(stp);
    this.stepsValEl.textContent = String(Math.round(stp));
    this.stepsSlider.disabled = !status.supports_decode_steps;
    this.stepsRow.classList.toggle("disabled", !status.supports_decode_steps);
    this.stepsRow.title = status.supports_decode_steps
      ? "Flow-matching decode steps (1–20)"
      : `Fixed at 1 step for ${status.flow_type} models`;

    const ns = status.noise_clamp ?? 0.0;
    this.noiseSlider.value = String(ns);
    this.noiseValEl.textContent = ns <= 0 ? "Off" : ns.toFixed(1);
    this.noiseSlider.disabled = isExpressive;
    this.noiseRow.classList.toggle("disabled", isExpressive);
    this.noiseRow.title = isExpressive
      ? "Controlled by expressive voice_manifest.json"
      : "Optional Gaussian noise clamp for 18m-refl synthesis (0 = Off)";

    const eos = status.eos_threshold ?? status.default_eos_threshold ?? -1.0;
    this.eosSlider.value = String(eos);
    this.eosValEl.textContent = eos.toFixed(2);
    this.eosSlider.disabled = isExpressive;
    this.eosRow.classList.toggle("disabled", isExpressive);
    this.eosRow.title = isExpressive
      ? "Controlled by expressive voice_manifest.json"
      : "End-of-sequence logit threshold for 18m-refl synthesis";
  }

  private formatVoiceOptionLabel(v: TtsStatus["voices"][number]): string {
    if (v.label) {
      return v.label;
    }
    if (v.language === "custom") {
      return `★ ${v.name} (custom)`;
    }
    if (v.language) {
      return `${v.name} (${v.language})`;
    }
    return v.name;
  }

  private syncVoiceSelect(status: TtsStatus): void {
    if (this.ttsVoiceSelectEl) {
      this.ttsVoiceSelectEl.innerHTML = "";
      const defaultOpt = document.createElement("option");
      defaultOpt.value = "";
      defaultOpt.textContent = status.skin_default_voice
        ? `(Skin default: ${formatVoiceDisplayName(status.skin_default_voice, status.voices)})`
        : "(Default voice)";
      this.ttsVoiceSelectEl.appendChild(defaultOpt);
      for (const v of status.voices) {
        const opt = document.createElement("option");
        opt.value = v.name;
        opt.textContent = this.formatVoiceOptionLabel(v);
        if (v.description) {
          opt.title = v.description;
        }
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
  }

  private syncStatusText(status: TtsStatus, isLoading: boolean): void {
    if (!this.ttsStatusEl) {
      return;
    }
    if (status.error) {
      this.ttsStatusEl.textContent = `Error: ${status.error}`;
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      return;
    }
    if (isLoading) {
      // Preserve active loading/download progress text while checkboxes are toggled.
      return;
    }
    const activeLabel = formatVoiceDisplayName(status.effective_voice, status.voices);
    if (status.loaded) {
      this.ttsStatusEl.textContent = `Loaded • ${status.voices.length} voices • Active: ${activeLabel}`;
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      return;
    }
    this.ttsStatusEl.textContent = `Not loaded • ${status.model} • Voice: ${activeLabel}`;
  }

  public setTtsStatus(status: TtsStatus): void {
    const isLoading = Boolean(status.loading) || (this.loading && !status.loaded && !status.error);
    this.loading = isLoading;
    if (this.ttsLoadBtnEl) {
      this.ttsLoadBtnEl.disabled = isLoading;
    }
    this.syncBusyState();
    if (this.ttsEnabledInput) {
      this.ttsEnabledInput.checked = status.enabled;
    }
    if (this.ttsAutoSpeakInput) {
      this.ttsAutoSpeakInput.checked = status.auto_speak;
    }
    this.syncExpressiveControls(status);
    if (this.dspProfileSelectEl && status.dsp_profile) {
      this.dspProfileSelectEl.value = status.dsp_profile;
    }
    this.syncQuantizationControls(status);
    this.syncTuningSliders(status);
    this.syncVoiceSelect(status);
    this.syncStatusText(status, isLoading);
  }

  public updateTtsDownloadProgress(prog: TtsDownloadProgress): void {
    if (!this.ttsStatusEl) {
      return;
    }
    if (prog.done) {
      this.ttsStatusEl.textContent = "Loading Pocket TTS...";
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(1);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      this.ttsStatusEl.textContent = `Downloading ${prog.filename}: ${mb} MB${pct}`;
      setProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl, prog.percent);
    }
  }

  private readOptionalSliderOverride(
    slider: HTMLInputElement,
    enabled: boolean,
    transform: (val: number) => number,
    requirePositive = false,
  ): number | null {
    if (slider.disabled || !enabled) {
      return null;
    }
    const val = Number(slider.value);
    if (requirePositive && val <= 0) {
      return null;
    }
    return transform(val);
  }

  private async saveCurrentTtsSettings(): Promise<TtsStatus> {
    return this.handlers.onSaveTtsSettings(
      Boolean(this.ttsEnabledInput?.checked),
      Boolean(this.ttsAutoSpeakInput?.checked),
      this.ttsVoiceSelectEl?.value ?? "",
      this.overrides.speed ? Number(this.speedSlider.value) : null,
      this.overrides.temperature ? Number(this.tempSlider.value) : null,
      this.overrides.sampler_decode_steps ? Math.round(Number(this.stepsSlider.value)) : null,
      this.readOptionalSliderOverride(this.noiseSlider, this.overrides.noise_clamp, (v) => v, true),
      this.readOptionalSliderOverride(this.eosSlider, this.overrides.eos_threshold, (v) => v),
      this.expressiveEnabledInput?.disabled ? null : Boolean(this.expressiveEnabledInput?.checked),
      this.dspProfileSelectEl?.value ?? "post-gen-tts",
      this.quantSelectEl?.disabled ? null : (this.quantSelectEl?.value ?? "q8_0"),
      this.quantizeMimiInput?.disabled ? null : Boolean(this.quantizeMimiInput?.checked),
      this.randomizeSeedInput?.disabled ? null : Boolean(this.randomizeSeedInput?.checked),
    );
  }

  private async persistTtsSettings(): Promise<void> {
    const seq = ++this.saveReqSeq;
    this.saving = true;
    this.syncBusyState();
    try {
      const next = await this.saveCurrentTtsSettings();
      if (seq === this.saveReqSeq) {
        this.setTtsStatus(next);
      }
    } catch (err) {
      if (seq === this.saveReqSeq && this.ttsStatusEl) {
        this.ttsStatusEl.textContent = `TTS error: ${String(err)}`;
      }
    } finally {
      if (seq === this.saveReqSeq) {
        this.saving = false;
        this.syncBusyState();
      }
    }
  }
}
