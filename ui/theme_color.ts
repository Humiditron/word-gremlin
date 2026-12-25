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
  const h = ((Math.round(hue) % 360) + 360) % 360;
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
    root.setAttribute("data-border-glow", "on");
    if (effects.borderGlowColor !== null && effects.borderGlowColor !== "") {
      rootStyle.setProperty("--wb-glow-color", effects.borderGlowColor);
    } else {
      rootStyle.removeProperty("--wb-glow-color");
    }
  } else {
    root.removeAttribute("data-border-glow");
    rootStyle.removeProperty("--wb-glow-color");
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
