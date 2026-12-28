/*
######################################################
||                                                  ||
||  File:       theme_section.ts                    ||
||  Abstract:   Skin & theme color settings UI.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { createDefaultThemeColorSettings } from "../default_config";
import type { ThemeColorSettings } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class ThemeSection {
  public readonly details: HTMLDetailsElement;
  public readonly transparencyDetails: HTMLDetailsElement;

  private customColorInput: HTMLInputElement = document.createElement("input");
  private borderGlowCustomInput: HTMLInputElement = document.createElement("input");
  private syncThemeGlowInput: HTMLInputElement = document.createElement("input");
  private hueCycleInput: HTMLInputElement = document.createElement("input");
  private borderGlowInput: HTMLInputElement = document.createElement("input");

  private cycleSliderEl: HTMLInputElement = document.createElement("input");
  private cycleValEl: HTMLElement = document.createElement("span");
  private hueSliderEl: HTMLInputElement = document.createElement("input");
  private hueValEl: HTMLElement = document.createElement("span");
  private satSliderEl: HTMLInputElement = document.createElement("input");
  private satValEl: HTMLElement = document.createElement("span");
  private valSliderEl: HTMLInputElement = document.createElement("input");
  private valValEl: HTMLElement = document.createElement("span");

  private glowHueRowEl: HTMLElement = document.createElement("div");
  private glowHueSliderEl: HTMLInputElement = document.createElement("input");
  private glowHueValEl: HTMLElement = document.createElement("span");
  private glowIntensitySliderEl: HTMLInputElement = document.createElement("input");
  private glowIntensityValEl: HTMLElement = document.createElement("span");

  private transparencyInput: HTMLInputElement = document.createElement("input");
  private opacitySliderEl: HTMLInputElement = document.createElement("input");
  private opacityValEl: HTMLElement = document.createElement("span");

  private themeColorState: ThemeColorSettings = createDefaultThemeColorSettings();

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Colors & Border Glow");
    this.details = details;
    this.build(body);

    const transparency = makeCollapsibleSection("Window Transparency");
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
  ): { row: HTMLElement; slider: HTMLInputElement; valEl: HTMLElement } {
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
    return { row, slider, valEl };
  }

  private syncGlowSliderState(): void {
    const glowHueDisabled =
      this.themeColorState.sync_theme_glow || !this.themeColorState.border_glow_custom;
    this.glowHueSliderEl.disabled = glowHueDisabled;
    this.glowHueRowEl.classList.toggle("disabled", glowHueDisabled);
  }

  private async commitToggle(patch: Partial<ThemeColorSettings>): Promise<void> {
    this.themeColorState = { ...this.themeColorState, ...patch };
    this.syncGlowSliderState();
    await this.handlers.onSaveThemeColor({ ...this.themeColorState }, true);
  }

  private build(colorSec: HTMLDivElement): void {
    this.customColorInput = makeToggle(colorSec, "Custom Hue", async (v) => {
      await this.commitToggle({ custom_enabled: v });
    });
    this.borderGlowCustomInput = makeToggle(colorSec, "Custom Glow Hue", async (v) => {
      const patch: Partial<ThemeColorSettings> = v
        ? { border_glow_custom: true, sync_theme_glow: false }
        : { border_glow_custom: false };
      if (v) {
        this.syncThemeGlowInput.checked = false;
      }
      await this.commitToggle(patch);
    });
    this.syncThemeGlowInput = makeToggle(colorSec, "Sync Hue (Theme + Glow)", async (v) => {
      const patch: Partial<ThemeColorSettings> = v
        ? { sync_theme_glow: true, border_glow_custom: false }
        : { sync_theme_glow: false };
      if (v) {
        this.borderGlowCustomInput.checked = false;
      }
      await this.commitToggle(patch);
    });
    this.hueCycleInput = makeToggle(colorSec, "Cycle Color", async (v) => {
      await this.commitToggle({ hue_cycle: v, border_glow_cycle: v });
    });
    this.borderGlowInput = makeToggle(colorSec, "Border Glow", async (v) => {
      await this.commitToggle({ border_glow_enabled: v });
    });

    const cycle = this.makeSlider(
      colorSec,
      "Cycle",
      10,
      600,
      5,
      this.themeColorState.cycle_seconds,
      "s",
      (n) => {
        this.themeColorState.cycle_seconds = n;
        this.themeColorState.border_glow_cycle_seconds = n;
      },
    );
    this.cycleSliderEl = cycle.slider;
    this.cycleValEl = cycle.valEl;

    const hue = this.makeSlider(colorSec, "Hue", 0, 359, 1, this.themeColorState.hue, "°", (n) => {
      this.themeColorState.hue = n;
    });
    this.hueSliderEl = hue.slider;
    this.hueValEl = hue.valEl;

    const sat = this.makeSlider(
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
    this.satSliderEl = sat.slider;
    this.satValEl = sat.valEl;

    const val = this.makeSlider(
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
    this.valSliderEl = val.slider;
    this.valValEl = val.valEl;

    const glowHue = this.makeSlider(
      colorSec,
      "Glow Hue",
      0,
      359,
      1,
      this.themeColorState.border_glow_hue,
      "°",
      (n) => {
        this.themeColorState.border_glow_hue = n;
      },
    );
    this.glowHueRowEl = glowHue.row;
    this.glowHueSliderEl = glowHue.slider;
    this.glowHueValEl = glowHue.valEl;

    const glowIntensity = this.makeSlider(
      colorSec,
      "Intensity",
      10,
      200,
      5,
      this.themeColorState.border_glow_intensity,
      "%",
      (n) => {
        this.themeColorState.border_glow_intensity = n;
      },
    );
    this.glowIntensitySliderEl = glowIntensity.slider;
    this.glowIntensityValEl = glowIntensity.valEl;

    this.syncGlowSliderState();
  }

  private buildTransparency(transSec: HTMLDivElement): void {
    this.transparencyInput = makeToggle(transSec, "Window Transparency", async (v) => {
      await this.commitToggle({ transparency_enabled: v });
    });

    const opacity = this.makeSlider(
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
    this.opacitySliderEl = opacity.slider;
    this.opacityValEl = opacity.valEl;
  }

  public setThemeColor(settings: ThemeColorSettings): void {
    this.themeColorState = { ...settings };
    this.customColorInput.checked = settings.custom_enabled;
    this.borderGlowCustomInput.checked = settings.border_glow_custom && !settings.sync_theme_glow;
    this.syncThemeGlowInput.checked = settings.sync_theme_glow;
    this.hueCycleInput.checked = settings.hue_cycle;
    this.borderGlowInput.checked = settings.border_glow_enabled;

    this.cycleSliderEl.value = String(settings.cycle_seconds);
    this.cycleValEl.textContent = `${settings.cycle_seconds}s`;
    this.hueSliderEl.value = String(settings.hue);
    this.hueValEl.textContent = `${settings.hue}°`;
    this.satSliderEl.value = String(settings.saturation);
    this.satValEl.textContent = `${settings.saturation}%`;
    this.valSliderEl.value = String(settings.value);
    this.valValEl.textContent = `${settings.value}%`;

    this.glowHueSliderEl.value = String(settings.border_glow_hue);
    this.glowHueValEl.textContent = `${settings.border_glow_hue}°`;
    this.glowIntensitySliderEl.value = String(settings.border_glow_intensity);
    this.glowIntensityValEl.textContent = `${settings.border_glow_intensity}%`;

    this.transparencyInput.checked = settings.transparency_enabled;
    this.opacitySliderEl.value = String(settings.window_opacity);
    this.opacityValEl.textContent = `${settings.window_opacity}%`;
    this.syncGlowSliderState();
  }

  public syncLiveHue(_hue: number): void {}
}
