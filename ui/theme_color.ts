/*
######################################################
||                                                  ||
||  File:       theme_color.ts                      ||
||  Abstract:   HSV theme palette & OKLab cycling.  ||
||  Date:       01/01/2027                          ||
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

function hsvToRgbUnit(hDeg: number, sPct: number, vPct: number): [number, number, number] {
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

  return [clamp(r1 + m, 0, 1), clamp(g1 + m, 0, 1), clamp(b1 + m, 0, 1)];
}

export function hsvToHex(hDeg: number, sPct: number, vPct: number): string {
  const [r, g, b] = hsvToRgbUnit(hDeg, sPct, vPct);
  const toHex = (val: number) =>
    Math.round(clamp(val * 255, 0, 255))
      .toString(16)
      .padStart(2, "0");
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

/**
 * Formats an HSV color as fractional CSS `rgb(r g b)` to avoid 8-bit integer
 * quantization banding on low-value dark backgrounds during smooth hue cycling.
 */
function hsvToSmoothRgb(hDeg: number, sPct: number, vPct: number): string {
  const [r, g, b] = hsvToRgbUnit(hDeg, sPct, vPct);
  return `rgb(${(r * 255).toFixed(2)} ${(g * 255).toFixed(2)} ${(b * 255).toFixed(2)})`;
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
    bg: hsvToSmoothRgb(h, clamp(34 * sRatio, 0, 100), clamp(13 * vRatio, 0, 100)),
    fg: hsvToSmoothRgb(h, clamp(2 * sRatio, 0, 100), 97),
    accent: hsvToSmoothRgb(h, clamp(78 * sRatio, 0, 100), clamp(90 * vRatio, 0, 100)),
    border: hsvToSmoothRgb(h, clamp(80 * sRatio, 0, 100), clamp(64 * vRatio, 0, 100)),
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

function glowHueToSmoothCss(hue: number): string {
  return hsvToSmoothRgb(hue, 86, 100);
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

function srgbToLinear(c: number): number {
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
}

/**
 * Converts an HSV hue angle (at the default accent saturation/value) into
 * Björn Ottosson's perceptual OKLab coordinates `(L, a, b)`.
 */
function hsvAccentToOklab(hueDeg: number): [number, number, number] {
  const [sr, sg, sb] = hsvToRgbUnit(hueDeg, 78, 90);
  const r = srgbToLinear(sr);
  const g = srgbToLinear(sg);
  const b = srgbToLinear(sb);

  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);

  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

/**
 * Precomputed 360-entry perceptual angular-velocity table derived from OKLab
 * arc-length density (`1 / dE_oklab`) with circular Gaussian smoothing and
 * harmonic-mean normalization so:
 * - perceived color change per second is uniform across all 360° (red, orange,
 *   yellow, green, cyan, blue, violet, magenta),
 * - there are no velocity kinks at HSV's 60° sector corners, and
 * - a full 360° revolution completes in the exact configured `cycle_seconds`.
 */
const PERCEPTUAL_VELOCITY_LUT: Float64Array = (() => {
  const lab = new Array<[number, number, number]>(360);
  for (let d = 0; d < 360; d += 1) {
    lab[d] = hsvAccentToOklab(d);
  }

  const rawVel = new Float64Array(360);
  let meanSpeed = 0;
  const speeds = new Float64Array(360);
  for (let d = 0; d < 360; d += 1) {
    const prev = lab[(d + 359) % 360] ?? [0, 0, 0];
    const next = lab[(d + 1) % 360] ?? [0, 0, 0];
    const dL = (next[0] - prev[0]) * 0.5;
    const da = (next[1] - prev[1]) * 0.5;
    const db = (next[2] - prev[2]) * 0.5;
    const speed = Math.max(1e-5, Math.hypot(dL, da, db));
    speeds[d] = speed;
    meanSpeed += speed;
  }
  meanSpeed /= 360;

  for (let d = 0; d < 360; d += 1) {
    const rel = meanSpeed / (speeds[d] ?? meanSpeed);
    rawVel[d] = clamp(rel, 0.35, 2.2);
  }

  // Circular Gaussian smoothing (sigma = 8 deg) removes HSV 60-degree corner kinks.
  const radius = 20;
  const sigma = 8;
  const kernel = new Float64Array(radius * 2 + 1);
  let kSum = 0;
  for (let i = -radius; i <= radius; i += 1) {
    const w = Math.exp(-(i * i) / (2 * sigma * sigma));
    kernel[i + radius] = w;
    kSum += w;
  }

  const smoothed = new Float64Array(360);
  let invSum = 0;
  for (let d = 0; d < 360; d += 1) {
    let acc = 0;
    for (let i = -radius; i <= radius; i += 1) {
      acc += (rawVel[(d + i + 360) % 360] ?? 1) * (kernel[i + radius] ?? 0);
    }
    const v = acc / kSum;
    smoothed[d] = v;
    invSum += 1 / v;
  }

  const norm = invSum / 360;
  for (let d = 0; d < 360; d += 1) {
    smoothed[d] = (smoothed[d] ?? 1) * norm;
  }
  return smoothed;
})();

/**
 * Returns the OKLab-normalized angular-velocity multiplier at `hueDeg` so
 * perceived color velocity stays smooth and uniform across the entire 360°
 * wheel while keeping total `cycle_seconds` unchanged.
 *
 * @param hueDeg - Current HSV hue angle in degrees.
 * @returns Normalized step-size multiplier (> 0).
 */
export function perceptualHueStepScale(hueDeg: number): number {
  const wrapped = ((hueDeg % 360) + 360) % 360;
  const i0 = Math.floor(wrapped) % 360;
  const i1 = (i0 + 1) % 360;
  const t = wrapped - Math.floor(wrapped);
  const v0 = PERCEPTUAL_VELOCITY_LUT[i0] ?? 1;
  const v1 = PERCEPTUAL_VELOCITY_LUT[i1] ?? 1;
  return v0 + (v1 - v0) * t;
}

/**
 * Advances a hue angle by `baseDeltaDeg` using midpoint (RK2) integration over
 * `perceptualHueStepScale` for smooth, drift-free frame stepping.
 */
function advancePerceptualHue(hueDeg: number, baseDeltaDeg: number): number {
  const halfStep = baseDeltaDeg * perceptualHueStepScale(hueDeg) * 0.5;
  const midHue = (hueDeg + halfStep + 360) % 360;
  const fullStep = baseDeltaDeg * perceptualHueStepScale(midHue);
  return (hueDeg + fullStep + 360) % 360;
}

function clampCycleSeconds(rawCycleSeconds: number, fallbackSeconds: number): number {
  return clamp(rawCycleSeconds > 0 ? rawCycleSeconds : fallbackSeconds, 10, 600);
}

const MAX_FRAME_DT_SEC = 0.25;

/**
 * Owns VSync-locked (`requestAnimationFrame`) theme hue-cycle and border-glow-cycle
 * animations across windows so `main.ts` and `panels.ts` share one smooth lifecycle.
 */
export class ThemeColorController {
  private readonly shouldSkipTick: () => boolean;
  private readonly onLiveHue: ((hue: number) => void) | undefined;
  private rafId: number | null = null;
  private lastFrameMs: number | null = null;
  private liveCycleHue = DEFAULT_THEME_COLOR_SETTINGS.hue;
  private liveGlowHue = DEFAULT_THEME_COLOR_SETTINGS.border_glow_hue;

  constructor(options: ThemeColorControllerOptions = {}) {
    this.shouldSkipTick = options.shouldSkipTick ?? (() => false);
    this.onLiveHue = options.onLiveHue;
  }

  public stop(): void {
    if (this.rafId !== null) {
      globalThis.cancelAnimationFrame(this.rafId);
      this.rafId = null;
    }
    this.lastFrameMs = null;
  }

  public apply(settings: ThemeColorSettings): void {
    this.stop();

    const themeCycles = settings.hue_cycle;
    const glowCustomActive =
      settings.border_glow_enabled && settings.border_glow_custom && !settings.sync_theme_glow;
    const glowCycles = glowCustomActive && (settings.hue_cycle || settings.border_glow_cycle);

    if (themeCycles) {
      this.liveCycleHue = ((settings.hue % 360) + 360) % 360;
      applyThemeColorVars(this.liveCycleHue, settings.saturation, settings.value);
    } else if (settings.custom_enabled) {
      applyThemeColorVars(settings.hue, settings.saturation, settings.value);
    } else {
      clearThemeColorVars();
    }

    if (glowCycles) {
      this.liveGlowHue = ((settings.border_glow_hue % 360) + 360) % 360;
      applyWindowEffects({
        borderGlowEnabled: true,
        borderGlowColor: glowHueToSmoothCss(this.liveGlowHue),
        borderGlowIntensity: settings.border_glow_intensity,
        transparencyEnabled: settings.transparency_enabled,
        windowOpacity: settings.window_opacity,
      });
    } else {
      applyWindowEffects({
        borderGlowEnabled: settings.border_glow_enabled,
        borderGlowColor: glowCustomActive ? glowHueToSmoothCss(settings.border_glow_hue) : null,
        borderGlowIntensity: settings.border_glow_intensity,
        transparencyEnabled: settings.transparency_enabled,
        windowOpacity: settings.window_opacity,
      });
    }

    if (!themeCycles && !glowCycles) {
      return;
    }

    const themeDegPerSec =
      360 / clampCycleSeconds(settings.cycle_seconds, DEFAULT_THEME_COLOR_SETTINGS.cycle_seconds);
    const glowDegPerSec =
      360 /
      clampCycleSeconds(
        settings.cycle_seconds,
        DEFAULT_THEME_COLOR_SETTINGS.border_glow_cycle_seconds,
      );

    let lastReportedHue = Math.round(this.liveCycleHue) % 360;
    if (themeCycles) {
      this.onLiveHue?.(lastReportedHue);
    }

    const tick = (nowMs: number): void => {
      const prevMs = this.lastFrameMs;
      this.lastFrameMs = nowMs;

      if (prevMs !== null && !this.shouldSkipTick()) {
        const dtSec = clamp((nowMs - prevMs) / 1000, 0, MAX_FRAME_DT_SEC);
        if (dtSec > 0) {
          if (themeCycles) {
            this.liveCycleHue = advancePerceptualHue(this.liveCycleHue, themeDegPerSec * dtSec);
            applyThemeColorVars(this.liveCycleHue, settings.saturation, settings.value);
            const roundedHue = Math.round(this.liveCycleHue) % 360;
            if (roundedHue !== lastReportedHue) {
              lastReportedHue = roundedHue;
              this.onLiveHue?.(roundedHue);
            }
          }
          if (glowCycles) {
            this.liveGlowHue = advancePerceptualHue(this.liveGlowHue, glowDegPerSec * dtSec);
            applyWindowEffects({
              borderGlowEnabled: true,
              borderGlowColor: glowHueToSmoothCss(this.liveGlowHue),
              borderGlowIntensity: settings.border_glow_intensity,
              transparencyEnabled: settings.transparency_enabled,
              windowOpacity: settings.window_opacity,
            });
          }
        }
      }

      this.rafId = globalThis.requestAnimationFrame(tick);
    };

    this.rafId = globalThis.requestAnimationFrame(tick);
  }

  public dispose(): void {
    this.stop();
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
