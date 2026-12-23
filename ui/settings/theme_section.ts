import { hsvToHex } from "../theme_color";
import type { ThemeColorSettings } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class ThemeSection {
  public readonly details: HTMLDetailsElement;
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
  private colorSwatchEl!: HTMLElement;
  private colorHexEl!: HTMLElement;

  private themeColorState: ThemeColorSettings = {
    hue_cycle: false,
    custom_enabled: false,
    hue: 199,
    saturation: 78,
    value: 90,
    cycle_seconds: 20,
  };
  private saveReqSeq = 0;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Theme & Colors", false, () => {
      if (this.details.open) {
        this.syncHueControlsOnly();
      }
      this.handlers.onLayoutChange?.();
    });
    this.details = details;
    this.build(body);
  }

  private build(colorSec: HTMLDivElement): void {
    this.hueCycleInput = makeToggle(colorSec, "HSV Hue Cycle", async (v) => {
      const reqId = ++this.saveReqSeq;
      this.themeColorState = { ...this.themeColorState, hue_cycle: v };
      await this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
      if (reqId !== this.saveReqSeq) {
        return;
      }
    });
    this.customColorInput = makeToggle(colorSec, "Custom Color Override", async (v) => {
      const reqId = ++this.saveReqSeq;
      this.themeColorState = { ...this.themeColorState, custom_enabled: v };
      await this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
      if (reqId !== this.saveReqSeq) {
        return;
      }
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

    [this.cycleSliderEl, this.cycleValEl] = makeHsvSlider(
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
    [this.hueSliderEl, this.hueValEl] = makeHsvSlider(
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
    [this.satSliderEl, this.satValEl] = makeHsvSlider(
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
    [this.valSliderEl, this.valValEl] = makeHsvSlider(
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
    this.syncThemeSwatch();
  }

  public setThemeColor(settings: ThemeColorSettings): void {
    this.themeColorState = { ...settings };
    if (this.hueCycleInput) {
      this.hueCycleInput.checked = settings.hue_cycle;
    }
    if (this.customColorInput) {
      this.customColorInput.checked = settings.custom_enabled;
    }
    if (this.hueSliderEl) {
      this.hueSliderEl.value = String(settings.hue);
    }
    if (this.hueValEl) {
      this.hueValEl.textContent = `${settings.hue}°`;
    }
    if (this.satSliderEl) {
      this.satSliderEl.value = String(settings.saturation);
    }
    if (this.satValEl) {
      this.satValEl.textContent = `${settings.saturation}%`;
    }
    if (this.valSliderEl) {
      this.valSliderEl.value = String(settings.value);
    }
    if (this.valValEl) {
      this.valValEl.textContent = `${settings.value}%`;
    }
    if (this.cycleSliderEl) {
      this.cycleSliderEl.value = String(settings.cycle_seconds);
    }
    if (this.cycleValEl) {
      this.cycleValEl.textContent = `${settings.cycle_seconds}s`;
    }
    this.syncThemeSwatch();
  }

  public syncLiveHue(hue: number): void {
    const h = ((Math.round(hue) % 360) + 360) % 360;
    this.themeColorState.hue = h;
    if (!this.details.open) {
      return;
    }
    this.syncHueControlsOnly();
  }

  private syncHueControlsOnly(): void {
    const h = this.themeColorState.hue;
    if (this.hueSliderEl) {
      this.hueSliderEl.value = String(h);
    }
    if (this.hueValEl) {
      this.hueValEl.textContent = `${h}°`;
    }
    this.syncThemeSwatch();
  }

  private syncThemeSwatch(): void {
    const hex = hsvToHex(
      this.themeColorState.hue,
      this.themeColorState.saturation,
      this.themeColorState.value,
    );
    if (this.colorSwatchEl) {
      this.colorSwatchEl.style.backgroundColor = hex;
    }
    if (this.colorHexEl) {
      this.colorHexEl.textContent = hex;
    }
  }
}
