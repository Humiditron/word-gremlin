/*
######################################################
||                                                  ||
||  File:       tts_section.ts                      ||
||  Abstract:   TTS voice & FX settings section.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { LatestRequestGate } from "../lifecycle";
import type { TtsDownloadProgress, TtsParamOverrides, TtsStatus, TtsVoiceOption } from "../types";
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

function formatVoiceDisplayName(voiceId: string, voices: TtsVoiceOption[]): string {
  const clean = voiceId.trim();
  if (clean === "") {
    return "default";
  }
  const match = voices.find((v) => v.name.toLowerCase() === clean.toLowerCase());
  if (match?.label !== undefined && match.label !== "") {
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
  private ttsEnabledInput: HTMLInputElement = document.createElement("input");
  private ttsAutoSpeakInput: HTMLInputElement = document.createElement("input");
  private expressiveEnabledInput: HTMLInputElement = document.createElement("input");
  private expressiveToggleLabelEl: HTMLLabelElement | null = null;
  private expressiveHintEl: HTMLDivElement = document.createElement("div");
  private dspProfileSelectEl: HTMLSelectElement = document.createElement("select");
  private quantRowEl: HTMLDivElement = document.createElement("div");
  private quantSelectEl: HTMLSelectElement = document.createElement("select");
  private quantizeMimiInput: HTMLInputElement = document.createElement("input");
  private quantizeMimiLabelEl: HTMLLabelElement | null = null;
  private randomizeSeedInput: HTMLInputElement = document.createElement("input");
  private randomizeSeedLabelEl: HTMLLabelElement | null = null;
  private ttsVoiceSelectEl: HTMLSelectElement = document.createElement("select");
  private ttsVoiceDescEl: HTMLDivElement = document.createElement("div");
  private ttsResetBtnEl: HTMLButtonElement = document.createElement("button");
  private ttsStatusEl: HTMLDivElement = document.createElement("div");
  private ttsProgressTrackEl: HTMLDivElement = document.createElement("div");
  private ttsProgressFillEl: HTMLDivElement = document.createElement("div");

  private speedSlider: HTMLInputElement = document.createElement("input");
  private speedValEl: HTMLSpanElement = document.createElement("span");
  private tempSlider: HTMLInputElement = document.createElement("input");
  private tempValEl: HTMLSpanElement = document.createElement("span");
  private stepsRow: HTMLDivElement = document.createElement("div");
  private stepsSlider: HTMLInputElement = document.createElement("input");
  private stepsValEl: HTMLSpanElement = document.createElement("span");
  private noiseRow: HTMLDivElement = document.createElement("div");
  private noiseSlider: HTMLInputElement = document.createElement("input");
  private noiseValEl: HTMLSpanElement = document.createElement("span");
  private eosRow: HTMLDivElement = document.createElement("div");
  private eosSlider: HTMLInputElement = document.createElement("input");
  private eosValEl: HTMLSpanElement = document.createElement("span");

  private overrides: TtsParamOverrides = {
    speed: false,
    temperature: false,
    sampler_decode_steps: false,
    noise_clamp: false,
    eos_threshold: false,
  };
  private bodyEl: HTMLDivElement;
  private readonly saveGate = new LatestRequestGate();
  private loading = false;
  private saving = false;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Voice & TTS (Pocket TTS)");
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
    this.buildCoreToggles(ttsSec);
    this.buildSelectRows(ttsSec);
    this.buildRuntimeVoiceControls(ttsSec);
  }

  private buildCoreToggles(ttsSec: HTMLDivElement): void {
    this.ttsEnabledInput = makeToggle(ttsSec, "Enable Local TTS (Pocket TTS)", () =>
      this.persistTtsSettings(),
    );
    this.ttsStatusEl = document.createElement("div");
    this.ttsStatusEl.className = "config-status-text";
    this.ttsStatusEl.textContent = "Not loaded • english_18m_refl_2026-10";
    const ttsBar = makeProgressBar();
    this.ttsProgressTrackEl = ttsBar.trackEl;
    this.ttsProgressFillEl = ttsBar.fillEl;
    ttsSec.append(this.ttsStatusEl, this.ttsProgressTrackEl);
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
  }

  private buildSelectRows(ttsSec: HTMLDivElement): void {
    const makeSelectRow = (
      label: string,
      options: ReadonlyArray<readonly [string, string]>,
      defaultVal?: string,
    ): { row: HTMLDivElement; select: HTMLSelectElement } => {
      const row = document.createElement("div");
      row.className = "config-row";
      const lbl = document.createElement("span");
      lbl.textContent = label;
      const select = document.createElement("select");
      select.className = "gremlin-select";
      select.style.flex = "1";
      select.style.minWidth = "0";
      for (const [value, text] of options) {
        const opt = document.createElement("option");
        opt.value = value;
        opt.textContent = text;
        select.appendChild(opt);
      }
      if (defaultVal !== undefined) {
        select.value = defaultVal;
      }
      select.onchange = () => void this.persistTtsSettings();
      row.append(lbl, select);
      return { row, select };
    };

    const fxRow = makeSelectRow(
      "Audio FX",
      [
        ["post-gen-tts", "Post-Gen TTS (Studio Default)"],
        ["raw-clone", "Raw Clone (-18 LUFS Transparent)"],
        ["pre-extract", "Dry / Linear (0% THD)"],
        ["spoken-word", "Spoken Word / Podcast"],
        ["broadcast-vo", "Broadcast VO (EBU R128)"],
        ["music-lead", "Studio Presence"],
        ["off", "Off (Raw PCM Bypass)"],
      ],
      "post-gen-tts",
    );
    this.dspProfileSelectEl = fxRow.select;
    ttsSec.appendChild(fxRow.row);

    const quantRow = makeSelectRow(
      "Quant",
      [
        ["q8_0", "Q8_0 (Balanced)"],
        ["q4_0", "Q4_0 (Fastest)"],
      ],
      "q8_0",
    );
    this.quantRowEl = quantRow.row;
    this.quantSelectEl = quantRow.select;
    ttsSec.appendChild(quantRow.row);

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

    const voiceRow = makeSelectRow("Voice", []);
    this.ttsVoiceSelectEl = voiceRow.select;
    ttsSec.appendChild(voiceRow.row);

    this.ttsVoiceDescEl = document.createElement("div");
    this.ttsVoiceDescEl.className = "config-status-text hidden";
    ttsSec.appendChild(this.ttsVoiceDescEl);
  }

  private buildRuntimeVoiceControls(ttsSec: HTMLDivElement): void {
    const runtimeTitle = document.createElement("div");
    runtimeTitle.className = "mcp-subsection-title";
    runtimeTitle.textContent = "Runtime Voice Controls";
    ttsSec.appendChild(runtimeTitle);

    const speedRow = makeTuningSliderRow({
      parent: ttsSec,
      labelText: "Speed",
      min: 0.5,
      max: 2.0,
      step: 0.05,
      initial: 1.0,
      formatVal: (v) => `${v.toFixed(2)}×`,
      onCommit: () => {
        this.overrides.speed = true;
        void this.persistTtsSettings();
      },
    });
    this.speedSlider = speedRow.slider;
    this.speedValEl = speedRow.valEl;

    const tempRow = makeTuningSliderRow({
      parent: ttsSec,
      labelText: "Temp",
      min: 0.0,
      max: 1.5,
      step: 0.05,
      initial: 0.3,
      formatVal: (v) => v.toFixed(2),
      onCommit: () => {
        this.overrides.temperature = true;
        void this.persistTtsSettings();
      },
    });
    this.tempSlider = tempRow.slider;
    this.tempValEl = tempRow.valEl;

    const stepsRow = makeTuningSliderRow({
      parent: ttsSec,
      labelText: "Steps",
      min: 1,
      max: 20,
      step: 1,
      initial: 1,
      formatVal: (v) => String(Math.round(v)),
      onCommit: () => {
        this.overrides.sampler_decode_steps = true;
        void this.persistTtsSettings();
      },
    });
    this.stepsRow = stepsRow.row;
    this.stepsSlider = stepsRow.slider;
    this.stepsValEl = stepsRow.valEl;

    const noiseRow = makeTuningSliderRow({
      parent: ttsSec,
      labelText: "Noise",
      min: 0.0,
      max: 5.0,
      step: 0.1,
      initial: 0.0,
      formatVal: (v) => (v <= 0 ? "Off" : v.toFixed(1)),
      onCommit: (v) => {
        this.overrides.noise_clamp = v > 0;
        void this.persistTtsSettings();
      },
    });
    this.noiseRow = noiseRow.row;
    this.noiseSlider = noiseRow.slider;
    this.noiseValEl = noiseRow.valEl;

    const eosRow = makeTuningSliderRow({
      parent: ttsSec,
      labelText: "EOS",
      min: -10.0,
      max: 0.0,
      step: 0.25,
      initial: -1.0,
      formatVal: (v) => v.toFixed(2),
      onCommit: () => {
        this.overrides.eos_threshold = true;
        void this.persistTtsSettings();
      },
    });
    this.eosRow = eosRow.row;
    this.eosSlider = eosRow.slider;
    this.eosValEl = eosRow.valEl;

    const ttsBtnRow = document.createElement("div");
    ttsBtnRow.className = "config-row";
    this.ttsResetBtnEl = document.createElement("button");
    this.ttsResetBtnEl.type = "button";
    this.ttsResetBtnEl.className = "gremlin-btn";
    this.ttsResetBtnEl.style.width = "100%";
    this.ttsResetBtnEl.style.flex = "1";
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
    ttsBtnRow.appendChild(this.ttsResetBtnEl);
    ttsSec.appendChild(ttsBtnRow);
  }

  public setTtsLoading(loading: boolean, message?: string): void {
    this.loading = loading;
    if (loading && message !== undefined && message !== "") {
      setStatusWithSpinner(this.ttsStatusEl, message, true);
    }
    if (!loading) {
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    }
    this.syncBusyState();
  }

  public setActiveSpeakId(_id: string | null): void {}

  private syncExpressiveControls(status: TtsStatus): void {
    const disabled = !status.expressive_supported;
    this.expressiveEnabledInput.disabled = disabled;
    this.expressiveEnabledInput.checked = status.expressive_supported && status.expressive_enabled;
    this.expressiveToggleLabelEl?.classList.toggle("disabled", disabled);
    if (this.expressiveToggleLabelEl) {
      this.expressiveToggleLabelEl.title = disabled
        ? "Unavailable: selected voice does not support emotional prosody"
        : "Toggle emotional prosody tags and steering for expressive voices";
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
      .filter((part): part is string => part !== null && part !== undefined && part !== "")
      .join(" + ");
    this.expressiveHintEl.textContent =
      stack !== "" ? `Emotional • ${model} (${stack})` : `Emotional • ${model}`;
  }

  private syncQuantSelect(status: TtsStatus): void {
    const isExpressive = status.expressive_supported;
    this.quantSelectEl.disabled = !isExpressive;
    this.quantRowEl.classList.toggle("disabled", !isExpressive);
    if (!isExpressive) {
      this.quantSelectEl.value = "q8_0";
      this.quantRowEl.title =
        "Fixed at Q8_0 for 18m-refl models (Q4_0 applies to 100m-v2 expressive voices)";
      return;
    }
    if (status.quant !== "") {
      this.quantSelectEl.value = status.quant.toLowerCase().startsWith("q4") ? "q4_0" : "q8_0";
    }
    this.quantRowEl.title = "Quantization precision for expressive 100m-v2 models";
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
    const hasOverride = Object.values(this.overrides).some(Boolean);
    this.ttsResetBtnEl.disabled = !hasOverride;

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
    if (v.label !== undefined && v.label !== "") {
      return v.label;
    }
    if (v.language === "custom") {
      return `${v.name} (custom)`;
    }
    if (v.language !== "") {
      return `${v.name} (${v.language})`;
    }
    return v.name;
  }

  private syncVoiceSelect(status: TtsStatus): void {
    this.ttsVoiceSelectEl.innerHTML = "";
    const defaultOpt = document.createElement("option");
    defaultOpt.value = "";
    defaultOpt.textContent =
      status.skin_default_voice !== null &&
      status.skin_default_voice !== undefined &&
      status.skin_default_voice !== ""
        ? `(Skin default: ${formatVoiceDisplayName(status.skin_default_voice, status.voices)})`
        : "(Default voice)";
    this.ttsVoiceSelectEl.appendChild(defaultOpt);
    for (const v of status.voices) {
      const opt = document.createElement("option");
      opt.value = v.name;
      opt.textContent = this.formatVoiceOptionLabel(v);
      if (v.description !== "") {
        opt.title = v.description;
      }
      this.ttsVoiceSelectEl.appendChild(opt);
    }
    if (status.voice !== "" && !status.voices.some((v) => v.name === status.voice)) {
      const customOpt = document.createElement("option");
      customOpt.value = status.voice;
      customOpt.textContent = status.voice;
      this.ttsVoiceSelectEl.appendChild(customOpt);
    }
    this.ttsVoiceSelectEl.value = status.voice;

    const lookupName = status.effective_voice !== "" ? status.effective_voice : status.voice;
    const match = status.voices.find((v) => v.name.toLowerCase() === lookupName.toLowerCase());
    const desc = match?.description?.trim() ?? "";
    this.ttsVoiceDescEl.textContent = desc;
    this.ttsVoiceDescEl.classList.toggle("hidden", desc.length === 0);
  }

  private syncStatusText(status: TtsStatus, isLoading: boolean): void {
    if (status.error !== null && status.error !== undefined && status.error !== "") {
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
    const hasError = status.error !== null && status.error !== undefined && status.error !== "";
    const isLoading = Boolean(status.loading) || (this.loading && !status.loaded && !hasError);
    this.loading = isLoading;
    this.syncBusyState();
    this.ttsEnabledInput.checked = status.enabled;
    this.ttsAutoSpeakInput.checked = status.auto_speak;
    this.syncExpressiveControls(status);
    if (status.dsp_profile !== "") {
      this.dspProfileSelectEl.value = status.dsp_profile;
    }
    this.syncQuantizationControls(status);
    this.syncTuningSliders(status);
    this.syncVoiceSelect(status);
    this.syncStatusText(status, isLoading);
  }

  public updateTtsDownloadProgress(prog: TtsDownloadProgress): void {
    if (prog.done) {
      setStatusWithSpinner(this.ttsStatusEl, "Loading Pocket TTS...", true);
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(1);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      setStatusWithSpinner(this.ttsStatusEl, `Downloading ${prog.filename}: ${mb} MB${pct}`, true);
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
    const seq = this.saveGate.next();
    this.saving = true;
    this.syncBusyState();
    try {
      const next = await this.saveCurrentTtsSettings();
      if (this.saveGate.isCurrent(seq)) {
        this.setTtsStatus(next);
      }
    } catch (err) {
      if (this.saveGate.isCurrent(seq)) {
        this.ttsStatusEl.textContent = `TTS error: ${String(err)}`;
      }
    } finally {
      if (this.saveGate.isCurrent(seq)) {
        this.saving = false;
        this.syncBusyState();
      }
    }
  }
}
