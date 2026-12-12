import type { TtsDownloadProgress, TtsParamOverrides, TtsStatus } from "../types";
import {
  ConfigHandlers,
  hideProgressBar,
  makeCollapsibleSection,
  makeProgressBar,
  makeToggle,
  makeTuningSliderRow,
  setProgressBar,
} from "./ui_helpers";

export class TtsSection {
  public readonly details: HTMLDetailsElement;
  private ttsEnabledInput!: HTMLInputElement;
  private ttsAutoSpeakInput!: HTMLInputElement;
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
  private noiseSlider!: HTMLInputElement;
  private noiseValEl!: HTMLSpanElement;
  private eosSlider!: HTMLInputElement;
  private eosValEl!: HTMLSpanElement;

  private overrides: TtsParamOverrides = {
    speed: false,
    temperature: false,
    sampler_decode_steps: false,
    noise_clamp: false,
    eos_threshold: false,
  };

  constructor(private handlers: ConfigHandlers) {
    const { details, body } = makeCollapsibleSection("Voice & TTS (Pocket TTS 18M)", false, () =>
      this.handlers.onLayoutChange?.(),
    );
    this.details = details;
    this.build(body);
  }

  private build(ttsSec: HTMLDivElement): void {
    this.ttsEnabledInput = makeToggle(ttsSec, "Enable Local TTS (Pocket TTS 18M)", () =>
      this.persistTtsSettings(),
    );
    this.ttsAutoSpeakInput = makeToggle(ttsSec, "Auto-speak chat replies", () =>
      this.persistTtsSettings(),
    );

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
    this.eosSlider = eosRow.slider;
    this.eosValEl = eosRow.valEl;

    const ttsBtnRow = document.createElement("div");
    ttsBtnRow.className = "config-row";
    this.ttsLoadBtnEl = document.createElement("button");
    this.ttsLoadBtnEl.className = "gremlin-btn";
    this.ttsLoadBtnEl.textContent = "Load Pocket TTS (18M)";
    this.ttsLoadBtnEl.onclick = async () => {
      this.ttsLoadBtnEl.disabled = true;
      this.ttsStatusEl.textContent = "Loading / downloading Pocket TTS (18M)...";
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
    if (this.ttsLoadBtnEl) this.ttsLoadBtnEl.disabled = loading;
    if (loading && message && this.ttsStatusEl) this.ttsStatusEl.textContent = message;
    if (!loading) hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
  }

  public setActiveSpeakId(id: string | null): void {
    if (!this.ttsTestBtnEl) return;
    const active = id === "settings-test";
    this.ttsTestBtnEl.textContent = active ? "⏹ Stop" : "Test";
    this.ttsTestBtnEl.title = active ? "Click to stop test audio" : "Speak a test phrase";
  }

  public setTtsStatus(status: TtsStatus): void {
    if (this.ttsLoadBtnEl) this.ttsLoadBtnEl.disabled = false;
    if (this.ttsEnabledInput) this.ttsEnabledInput.checked = status.enabled;
    if (this.ttsAutoSpeakInput) this.ttsAutoSpeakInput.checked = status.auto_speak;

    this.overrides = { ...status.overrides };
    if (this.ttsResetBtnEl) {
      this.ttsResetBtnEl.disabled = !(
        this.overrides.speed ||
        this.overrides.temperature ||
        this.overrides.sampler_decode_steps ||
        this.overrides.noise_clamp ||
        this.overrides.eos_threshold
      );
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

    const eos = status.eos_threshold ?? status.default_eos_threshold ?? -1.0;
    this.eosSlider.value = String(eos);
    this.eosValEl.textContent = eos.toFixed(2);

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
        opt.textContent =
          v.language === "custom"
            ? `★ ${v.name} (custom)`
            : v.language
              ? `${v.name} (${v.language})`
              : v.name;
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
        hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      } else if (status.loaded) {
        const activeLabel = status.effective_voice || "default";
        this.ttsStatusEl.textContent = `Loaded • ${status.voices.length} voices • Active: ${activeLabel}`;
        hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
      } else {
        const activeLabel = status.effective_voice || "default";
        this.ttsStatusEl.textContent = `Not loaded • ${status.model} • Voice: ${activeLabel}`;
      }
    }
  }

  public updateTtsDownloadProgress(prog: TtsDownloadProgress): void {
    if (!this.ttsStatusEl) return;
    if (prog.done) {
      this.ttsStatusEl.textContent = "Loading Pocket TTS (18M)...";
      hideProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl);
    } else {
      const mb = (prog.downloaded_bytes / (1024 * 1024)).toFixed(1);
      const pct = prog.percent !== null ? ` (${prog.percent}%)` : "";
      this.ttsStatusEl.textContent = `Downloading ${prog.filename}: ${mb} MB${pct}`;
      setProgressBar(this.ttsProgressTrackEl, this.ttsProgressFillEl, prog.percent);
    }
  }

  private async persistTtsSettings(): Promise<void> {
    try {
      const noiseVal = Number(this.noiseSlider.value);
      const next = await this.handlers.onSaveTtsSettings(
        Boolean(this.ttsEnabledInput?.checked),
        Boolean(this.ttsAutoSpeakInput?.checked),
        this.ttsVoiceSelectEl?.value ?? "",
        this.overrides.speed ? Number(this.speedSlider.value) : null,
        this.overrides.temperature ? Number(this.tempSlider.value) : null,
        this.overrides.sampler_decode_steps ? Math.round(Number(this.stepsSlider.value)) : null,
        this.overrides.noise_clamp && noiseVal > 0 ? noiseVal : null,
        this.overrides.eos_threshold ? Number(this.eosSlider.value) : null,
      );
      this.setTtsStatus(next);
    } catch (err) {
      if (this.ttsStatusEl) {
        this.ttsStatusEl.textContent = `TTS error: ${String(err)}`;
      }
    }
  }
}
