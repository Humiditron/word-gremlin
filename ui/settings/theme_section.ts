import type { ThemeColorSettings } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class ThemeSection {
  public readonly details: HTMLDetailsElement;
  public readonly glowDetails: HTMLDetailsElement;
  public readonly transparencyDetails: HTMLDetailsElement;

  private hueCycleInput!: HTMLInputElement;
  private customColorInput!: HTMLInputElement;
  private hueSliderEl!: HTMLInputElement;
  private hueValEl!: HTMLElement;
  private satSliderEl!: HTMLInputElement;
  private satValEl!: HTMLElement;
  private valSliderEl!: HTMLInputElement;
  private valValEl!: HTMLElement;
  private cycleSliderEl!: HTMLInputElement;
  private cycleValEl!: HTMLElement;

  private borderGlowInput!: HTMLInputElement;
  private borderGlowCustomInput!: HTMLInputElement;
  private borderGlowCycleInput!: HTMLInputElement;
  private glowCycleSliderEl!: HTMLInputElement;
  private glowCycleValEl!: HTMLElement;
  private glowHueSliderEl!: HTMLInputElement;
  private glowHueValEl!: HTMLElement;

  private transparencyInput!: HTMLInputElement;
  private opacitySliderEl!: HTMLInputElement;
  private opacityValEl!: HTMLElement;

  private themeColorState: ThemeColorSettings = {
    hue_cycle: false,
    custom_enabled: false,
    hue: 199,
    saturation: 78,
    value: 90,
    cycle_seconds: 20,
    border_glow_enabled: false,
    border_glow_custom: false,
    border_glow_hue: 199,
    border_glow_cycle: false,
    border_glow_cycle_seconds: 20,
    transparency_enabled: false,
    window_opacity: 85,
  };
  private saveReqSeq = 0;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Theme & Colors", true, () => {
      if (this.details.open) {
        this.syncHueControlsOnly();
      }
      this.handlers.onLayoutChange?.();
    });
    this.details = details;
    this.build(body);

    const glow = makeCollapsibleSection("Window Border Glow", true, () => {
      this.handlers.onLayoutChange?.();
    });
    this.glowDetails = glow.details;
    this.buildGlow(glow.body);

    const transparency = makeCollapsibleSection("Window Transparency", true, () => {
      this.handlers.onLayoutChange?.();
    });
    this.transparencyDetails = transparency.details;
    this.buildTransparency(transparency.body);
  }

  private makeSlider(
    parent: HTMLElement,
    label: string,
    min: number,
    max: number,
    step: number,
    val: number,
    unit: string,
    onInputVal: (n: number) => void,
  ): [HTMLInputElement, HTMLElement] {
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
      void this.handlers.onSaveThemeColor({ ...this.themeColorState }, false);
    };
    slider.onchange = () => {
      const n = Number(slider.value);
      onInputVal(n);
      void this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
    };
    row.appendChild(lbl);
    row.appendChild(slider);
    row.appendChild(valEl);
    parent.appendChild(row);
    return [slider, valEl];
  }

  private async commitToggle(patch: Partial<ThemeColorSettings>): Promise<void> {
    const reqId = ++this.saveReqSeq;
    this.themeColorState = { ...this.themeColorState, ...patch };
    await this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
    if (reqId !== this.saveReqSeq) {
      return;
    }
  }

  private build(colorSec: HTMLDivElement): void {
    this.hueCycleInput = makeToggle(colorSec, "HSV Hue Cycle", async (v) => {
      await this.commitToggle({ hue_cycle: v });
    });
    this.customColorInput = makeToggle(colorSec, "Custom Color Override", async (v) => {
      await this.commitToggle({ custom_enabled: v });
    });

    [this.cycleSliderEl, this.cycleValEl] = this.makeSlider(
      colorSec,
      "Cycle",
      10,
      600,
      5,
      this.themeColorState.cycle_seconds,
      "s",
      (n) => {
        this.themeColorState.cycle_seconds = n;
      },
    );
    [this.hueSliderEl, this.hueValEl] = this.makeSlider(
      colorSec,
      "Hue",
      0,
      359,
      1,
      this.themeColorState.hue,
      "°",
      (n) => {
        this.themeColorState.hue = n;
      },
    );
    [this.satSliderEl, this.satValEl] = this.makeSlider(
      colorSec,
      "Sat",
      0,
      100,
      1,
      this.themeColorState.saturation,
      "%",
      (n) => {
        this.themeColorState.saturation = n;
      },
    );
    [this.valSliderEl, this.valValEl] = this.makeSlider(
      colorSec,
      "Val",
      20,
      100,
      1,
      this.themeColorState.value,
      "%",
      (n) => {
        this.themeColorState.value = n;
      },
    );
  }

  private buildGlow(glowSec: HTMLDivElement): void {
    this.borderGlowInput = makeToggle(glowSec, "Window Border Glow", async (v) => {
      await this.commitToggle({ border_glow_enabled: v });
    });
    this.borderGlowCustomInput = makeToggle(
      glowSec,
      "Custom Glow Hue (off matches theme)",
      async (v) => {
        await this.commitToggle({ border_glow_custom: v });
      },
    );
    this.borderGlowCycleInput = makeToggle(glowSec, "Custom Glow Hue Cycle", async (v) => {
      const patch: Partial<ThemeColorSettings> = v
        ? { border_glow_cycle: true, border_glow_custom: true }
        : { border_glow_cycle: false };
      if (v) {
        this.borderGlowCustomInput.checked = true;
      }
      await this.commitToggle(patch);
    });

    [this.glowCycleSliderEl, this.glowCycleValEl] = this.makeSlider(
      glowSec,
      "Cycle",
      10,
      600,
      5,
      this.themeColorState.border_glow_cycle_seconds,
      "s",
      (n) => {
        this.themeColorState.border_glow_cycle_seconds = n;
      },
    );
    [this.glowHueSliderEl, this.glowHueValEl] = this.makeSlider(
      glowSec,
      "Hue",
      0,
      359,
      1,
      this.themeColorState.border_glow_hue,
      "°",
      (n) => {
        this.themeColorState.border_glow_hue = n;
      },
    );
  }

  private buildTransparency(transSec: HTMLDivElement): void {
    this.transparencyInput = makeToggle(transSec, "Window Transparency", async (v) => {
      await this.commitToggle({ transparency_enabled: v });
    });

    [this.opacitySliderEl, this.opacityValEl] = this.makeSlider(
      transSec,
      "Opacity",
      35,
      100,
      1,
      this.themeColorState.window_opacity,
      "%",
      (n) => {
        this.themeColorState.window_opacity = n;
      },
    );
  }

  public setThemeColor(settings: ThemeColorSettings): void {
    this.themeColorState = { ...settings };
    this.hueCycleInput.checked = settings.hue_cycle;
    this.customColorInput.checked = settings.custom_enabled;
    this.hueSliderEl.value = String(settings.hue);
    this.hueValEl.textContent = `${settings.hue}°`;
    this.satSliderEl.value = String(settings.saturation);
    this.satValEl.textContent = `${settings.saturation}%`;
    this.valSliderEl.value = String(settings.value);
    this.valValEl.textContent = `${settings.value}%`;
    this.cycleSliderEl.value = String(settings.cycle_seconds);
    this.cycleValEl.textContent = `${settings.cycle_seconds}s`;

    this.borderGlowInput.checked = settings.border_glow_enabled;
    this.borderGlowCustomInput.checked = settings.border_glow_custom;
    this.borderGlowCycleInput.checked = settings.border_glow_cycle;
    this.glowCycleSliderEl.value = String(settings.border_glow_cycle_seconds);
    this.glowCycleValEl.textContent = `${settings.border_glow_cycle_seconds}s`;
    this.glowHueSliderEl.value = String(settings.border_glow_hue);
    this.glowHueValEl.textContent = `${settings.border_glow_hue}°`;

    this.transparencyInput.checked = settings.transparency_enabled;
    this.opacitySliderEl.value = String(settings.window_opacity);
    this.opacityValEl.textContent = `${settings.window_opacity}%`;
  }

  public syncLiveHue(_hue: number): void {}

  private syncHueControlsOnly(): void {
    const h = this.themeColorState.hue;
    this.hueSliderEl.value = String(h);
    this.hueValEl.textContent = `${h}°`;
  }
}
