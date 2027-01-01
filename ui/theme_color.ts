/*
######################################################
||                                                  ||
||  File:       theme_color.ts                      ||
||  Abstract:   HSV theme palette & CSS vars.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { DEFAULT_THEME_COLOR_SETTINGS } from "./default_config.ts";
import type { ThemeColorSettings } from "./types.ts";

export interface DerivedThemePalette {
  bg: string;
  fg: string;
  accent: string;
  border: string;
  ok: string;
}

const THEME_CSS_VARS = [
  "--gremlin-bg",
  "--gremlin-fg",
  "--gremlin-accent",
  "--gremlin-border",
  "--gremlin-ok",
] as const;

function clamp(n: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(hi, n));
}

export function hsvToHex(hDeg: number, sPct: number, vPct: number): string {
  const h = ((hDeg % 360) + 360) % 360;
  const s = clamp(sPct, 0, 100) / 100;
  const v = clamp(vPct, 0, 100) / 100;
  const c = v * s;
  const x = c * (1 - Math.abs(((h / 60) % 2) - 1));
  const m = v - c;

  let r1: number;
  let g1: number;
  let b1: number;
  if (h < 60) {
    [r1, g1, b1] = [c, x, 0];
  } else if (h < 120) {
    [r1, g1, b1] = [x, c, 0];
  } else if (h < 180) {
    [r1, g1, b1] = [0, c, x];
  } else if (h < 240) {
    [r1, g1, b1] = [0, x, c];
  } else if (h < 300) {
    [r1, g1, b1] = [x, 0, c];
  } else {
    [r1, g1, b1] = [c, 0, x];
  }

  const toHex = (val: number) =>
    Math.round(clamp((val + m) * 255, 0, 255))
      .toString(16)
      .padStart(2, "0");
  return `#${toHex(r1)}${toHex(g1)}${toHex(b1)}`;
}

export function deriveThemePalette(
  hue: number,
  saturation: number,
  value: number,
): DerivedThemePalette {
  const h = ((hue % 360) + 360) % 360;
  const sRatio = clamp(saturation, 0, 100) / 78;
  const vRatio = clamp(value, 20, 100) / 90;

  return {
    bg: hsvToHex(h, clamp(34 * sRatio, 0, 100), clamp(13 * vRatio, 0, 100)),
    fg: hsvToHex(h, clamp(2 * sRatio, 0, 100), 97),
    accent: hsvToHex(h, clamp(78 * sRatio, 0, 100), clamp(90 * vRatio, 0, 100)),
    border: hsvToHex(h, clamp(80 * sRatio, 0, 100), clamp(64 * vRatio, 0, 100)),
    ok: "#4ade80",
  };
}

export function applyThemeColorVars(
  hue: number,
  saturation: number,
  value: number,
): DerivedThemePalette {
  const pal = deriveThemePalette(hue, saturation, value);
  const rootStyle = document.documentElement.style;
  rootStyle.setProperty("--gremlin-bg", pal.bg);
  rootStyle.setProperty("--gremlin-fg", pal.fg);
  rootStyle.setProperty("--gremlin-accent", pal.accent);
  rootStyle.setProperty("--gremlin-border", pal.border);
  rootStyle.setProperty("--gremlin-ok", pal.ok);
  return pal;
}

export function clearThemeColorVars(): void {
  const rootStyle = document.documentElement.style;
  for (const prop of THEME_CSS_VARS) {
    rootStyle.removeProperty(prop);
  }
}

export interface WindowVisualEffects {
  borderGlowEnabled: boolean;
  borderGlowColor: string | null;
  borderGlowIntensity: number;
  transparencyEnabled: boolean;
  windowOpacity: number;
}

export function glowHueToHex(hue: number): string {
  return hsvToHex(hue, 86, 100);
}

export function applyWindowEffects(effects: WindowVisualEffects): void {
  const root = document.documentElement;
  const rootStyle = root.style;

  if (effects.borderGlowEnabled) {
    const scale = clamp(Math.round(effects.borderGlowIntensity), 10, 200) / 100;
    root.setAttribute("data-border-glow", "on");
    rootStyle.setProperty("--wb-glow-intensity", scale.toFixed(2));
    if (effects.borderGlowColor !== null && effects.borderGlowColor !== "") {
      rootStyle.setProperty("--wb-glow-color", effects.borderGlowColor);
    } else {
      rootStyle.removeProperty("--wb-glow-color");
    }
  } else {
    root.removeAttribute("data-border-glow");
    rootStyle.removeProperty("--wb-glow-color");
    rootStyle.removeProperty("--wb-glow-intensity");
  }

  if (effects.transparencyEnabled) {
    const pct = clamp(Math.round(effects.windowOpacity), 35, 100);
    root.setAttribute("data-window-transparency", "on");
    rootStyle.setProperty("--wb-window-alpha", `${pct}%`);
  } else {
    root.removeAttribute("data-window-transparency");
    rootStyle.removeProperty("--wb-window-alpha");
  }
}

export interface ThemeColorControllerOptions {
  shouldSkipTick?: () => boolean;
  onLiveHue?: (hue: number) => void;
}

const CYCLE_FRAME_MS = 33;
const YELLOW_BAND_CENTER_DEG = 60;
const YELLOW_BAND_WIDTH_DEG = 24;
const YELLOW_BAND_SLOWDOWN = 0.52;

function rawPerceptualHueScale(hueDeg: number): number {
  const wrapped = ((hueDeg % 360) + 360) % 360;
  const rawDelta = Math.abs(wrapped - YELLOW_BAND_CENTER_DEG);
  const dist = Math.min(rawDelta, 360 - rawDelta);
  const ratio = dist / YELLOW_BAND_WIDTH_DEG;
  return 1 - YELLOW_BAND_SLOWDOWN * Math.exp(-(ratio * ratio));
}

/**
 * Harmonic-mean normalization factor so slowing down through the narrow yellow
 * perceptual band preserves the exact full-wheel `cycle_seconds` duration.
 */
const PERCEPTUAL_SCALE_NORM = (() => {
  let invSum = 0;
  for (let deg = 0; deg < 360; deg += 1) {
    invSum += 1 / rawPerceptualHueScale(deg);
  }
  return invSum / 360;
})();

/**
 * Returns the angular-velocity multiplier at `hueDeg` that eases movement
 * through HSV's perceptually compressed yellow band (~45°–75°) while keeping
 * total 360° cycle time unchanged.
 *
 * @param hueDeg - Current HSV hue angle in degrees.
 * @returns Normalized step-size multiplier (> 0).
 */
export function perceptualHueStepScale(hueDeg: number): number {
  return rawPerceptualHueScale(hueDeg) * PERCEPTUAL_SCALE_NORM;
}

function computeCycleTiming(
  rawCycleSeconds: number,
  fallbackSeconds: number,
): {
  stepMs: number;
  baseHueStep: number;
} {
  const cycleSecs = clamp(rawCycleSeconds > 0 ? rawCycleSeconds : fallbackSeconds, 10, 600);
  const stepMs = CYCLE_FRAME_MS;
  const baseHueStep = (360 * stepMs) / (cycleSecs * 1000);
  return { stepMs, baseHueStep };
}

/**
 * Owns theme hue-cycle and border-glow-cycle intervals across windows so
 * `main.ts` and `panels.ts` share one deterministic visual lifecycle.
 */
export class ThemeColorController {
  private readonly shouldSkipTick: () => boolean;
  private readonly onLiveHue: ((hue: number) => void) | undefined;
  private hueCycleTimer: ReturnType<typeof globalThis.setInterval> | null = null;
  private glowCycleTimer: ReturnType<typeof globalThis.setInterval> | null = null;
  private liveCycleHue = DEFAULT_THEME_COLOR_SETTINGS.hue;
  private liveGlowHue = DEFAULT_THEME_COLOR_SETTINGS.border_glow_hue;

  constructor(options: ThemeColorControllerOptions = {}) {
    this.shouldSkipTick = options.shouldSkipTick ?? (() => false);
    this.onLiveHue = options.onLiveHue;
  }

  public stop(): void {
    if (this.hueCycleTimer !== null) {
      globalThis.clearInterval(this.hueCycleTimer);
      this.hueCycleTimer = null;
    }
    if (this.glowCycleTimer !== null) {
      globalThis.clearInterval(this.glowCycleTimer);
      this.glowCycleTimer = null;
    }
  }

  public apply(settings: ThemeColorSettings): void {
    this.stop();
    this.applyThemeVars(settings);
    this.applyGlowAndTransparency(settings);
  }

  public dispose(): void {
    this.stop();
  }

  private applyThemeVars(settings: ThemeColorSettings): void {
    if (settings.hue_cycle) {
      const { stepMs, baseHueStep } = computeCycleTiming(
        settings.cycle_seconds,
        DEFAULT_THEME_COLOR_SETTINGS.cycle_seconds,
      );
      this.liveCycleHue = ((settings.hue % 360) + 360) % 360;
      applyThemeColorVars(this.liveCycleHue, settings.saturation, settings.value);
      let lastReportedHue = Math.round(this.liveCycleHue) % 360;
      this.onLiveHue?.(lastReportedHue);
      this.hueCycleTimer = globalThis.setInterval(() => {
        if (this.shouldSkipTick()) {
          return;
        }
        const step = baseHueStep * perceptualHueStepScale(this.liveCycleHue);
        this.liveCycleHue = (this.liveCycleHue + step) % 360;
        applyThemeColorVars(this.liveCycleHue, settings.saturation, settings.value);
        const roundedHue = Math.round(this.liveCycleHue) % 360;
        if (roundedHue !== lastReportedHue) {
          lastReportedHue = roundedHue;
          this.onLiveHue?.(roundedHue);
        }
      }, stepMs);
      return;
    }
    if (settings.custom_enabled) {
      applyThemeColorVars(settings.hue, settings.saturation, settings.value);
      return;
    }
    clearThemeColorVars();
  }

  private applyGlowAndTransparency(settings: ThemeColorSettings): void {
    const glowCustomActive =
      settings.border_glow_enabled && settings.border_glow_custom && !settings.sync_theme_glow;
    const glowShouldCycle = glowCustomActive && (settings.hue_cycle || settings.border_glow_cycle);
    if (!glowShouldCycle) {
      applyWindowEffects({
        borderGlowEnabled: settings.border_glow_enabled,
        borderGlowColor: glowCustomActive ? glowHueToHex(settings.border_glow_hue) : null,
        borderGlowIntensity: settings.border_glow_intensity,
        transparencyEnabled: settings.transparency_enabled,
        windowOpacity: settings.window_opacity,
      });
      return;
    }
    const { stepMs, baseHueStep } = computeCycleTiming(
      settings.cycle_seconds,
      DEFAULT_THEME_COLOR_SETTINGS.border_glow_cycle_seconds,
    );
    this.liveGlowHue = ((settings.border_glow_hue % 360) + 360) % 360;
    applyWindowEffects({
      borderGlowEnabled: true,
      borderGlowColor: glowHueToHex(this.liveGlowHue),
      borderGlowIntensity: settings.border_glow_intensity,
      transparencyEnabled: settings.transparency_enabled,
      windowOpacity: settings.window_opacity,
    });
    this.glowCycleTimer = globalThis.setInterval(() => {
      if (this.shouldSkipTick()) {
        return;
      }
      const step = baseHueStep * perceptualHueStepScale(this.liveGlowHue);
      this.liveGlowHue = (this.liveGlowHue + step) % 360;
      applyWindowEffects({
        borderGlowEnabled: true,
        borderGlowColor: glowHueToHex(this.liveGlowHue),
        borderGlowIntensity: settings.border_glow_intensity,
        transparencyEnabled: settings.transparency_enabled,
        windowOpacity: settings.window_opacity,
      });
    }, stepMs);
  }
}

/**
 * Synchronizes the skin-scoped `<style id="gremlin-skin-theme">` element in
 * `document.head`, removing it when the active skin provides no custom CSS.
 */
export function syncSkinThemeStyle(
  currentEl: HTMLStyleElement | null,
  themeCss: string,
): HTMLStyleElement | null {
  if (themeCss !== "") {
    const el = currentEl ?? document.createElement("style");
    if (!currentEl) {
      el.id = "gremlin-skin-theme";
      document.head.appendChild(el);
    }
    el.textContent = themeCss;
    return el;
  }
  currentEl?.remove();
  return null;
}
