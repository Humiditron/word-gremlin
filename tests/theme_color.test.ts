/*
######################################################
||                                                  ||
||  File:       theme_color.test.ts                 ||
||  Abstract:   Theme color palette unit tests.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  applyThemeColorVars,
  applyWindowEffects,
  clearThemeColorVars,
  deriveThemePalette,
  glowHueToHex,
  hsvToHex,
  perceptualHueStepScale,
  ThemeColorController,
} from "../ui/theme_color.ts";

const HEX_RE = /^#[0-9a-f]{6}$/;

describe("theme_color", () => {
  describe("hsvToHex", () => {
    it("converts primary hues and grayscale accurately", () => {
      assert.equal(hsvToHex(0, 100, 100), "#ff0000");
      assert.equal(hsvToHex(120, 100, 100), "#00ff00");
      assert.equal(hsvToHex(240, 100, 100), "#0000ff");
      assert.equal(hsvToHex(0, 0, 0), "#000000");
      assert.equal(hsvToHex(0, 0, 100), "#ffffff");
    });

    it("wraps negative and >360 hues and clamps S/V", () => {
      assert.equal(hsvToHex(-60, 100, 100), hsvToHex(300, 100, 100));
      assert.equal(hsvToHex(420, 100, 100), hsvToHex(60, 100, 100));
      assert.equal(hsvToHex(180, -25, 150), "#ffffff");
      assert.equal(hsvToHex(180, 150, -10), "#000000");
    });
  });

  describe("deriveThemePalette", () => {
    it("produces valid 6-digit hex strings across all five tokens", () => {
      const pal = deriveThemePalette(270, 78, 90);
      for (const value of Object.values(pal)) {
        assert.match(value, HEX_RE);
      }
      assert.equal(pal.accent, hsvToHex(270, 78, 90));
    });

    it("clamps low value inputs to avoid unreadable black accents", () => {
      const clamped = deriveThemePalette(200, 78, 0);
      const floor = deriveThemePalette(200, 78, 20);
      assert.deepEqual(clamped, floor);
    });

    it("preserves fractional hue precision across the yellow band", () => {
      const p0 = deriveThemePalette(60.0, 78, 90);
      const pMid = deriveThemePalette(60.4, 78, 90);
      assert.notEqual(p0.accent, pMid.accent);
      assert.equal(pMid.accent, hsvToHex(60.4, 78, 90));
    });
  });

  describe("perceptualHueStepScale", () => {
    it("slows angular velocity in the yellow band while preserving full-cycle time", () => {
      const yellowScale = perceptualHueStepScale(60);
      const blueScale = perceptualHueStepScale(240);
      assert.ok(yellowScale < blueScale * 0.6);
      assert.equal(perceptualHueStepScale(-300), yellowScale);
      assert.equal(perceptualHueStepScale(420), yellowScale);

      let totalDurationRatio = 0;
      for (let deg = 0; deg < 360; deg += 1) {
        totalDurationRatio += 1 / perceptualHueStepScale(deg);
      }
      assert.ok(Math.abs(totalDurationRatio / 360 - 1) < 1e-6);
    });
  });

  describe("applyThemeColorVars / clearThemeColorVars", () => {
    it("sets and clears all five --gremlin-* CSS custom properties", () => {
      const props = new Map<string, string>();
      const prevDoc = (globalThis as { document?: unknown }).document;
      (globalThis as { document?: unknown }).document = {
        documentElement: {
          style: {
            setProperty(name: string, val: string) {
              props.set(name, val);
            },
            removeProperty(name: string) {
              props.delete(name);
            },
          },
        },
      };

      try {
        const pal = applyThemeColorVars(180, 78, 90);
        assert.equal(props.get("--gremlin-bg"), pal.bg);
        assert.equal(props.get("--gremlin-fg"), pal.fg);
        assert.equal(props.get("--gremlin-accent"), pal.accent);
        assert.equal(props.get("--gremlin-border"), pal.border);
        assert.equal(props.get("--gremlin-ok"), pal.ok);
        assert.equal(props.size, 5);

        clearThemeColorVars();
        assert.equal(props.size, 0);
      } finally {
        if (prevDoc === undefined) {
          delete (globalThis as { document?: unknown }).document;
        } else {
          (globalThis as { document?: unknown }).document = prevDoc;
        }
      }
    });
  });

  describe("applyWindowEffects / glowHueToHex", () => {
    it("toggles border glow and window transparency attributes and CSS vars", () => {
      const props = new Map<string, string>();
      const attrs = new Map<string, string>();
      const prevDoc = (globalThis as { document?: unknown }).document;
      (globalThis as { document?: unknown }).document = {
        documentElement: {
          setAttribute(name: string, val: string) {
            attrs.set(name, val);
          },
          removeAttribute(name: string) {
            attrs.delete(name);
          },
          style: {
            setProperty(name: string, val: string) {
              props.set(name, val);
            },
            removeProperty(name: string) {
              props.delete(name);
            },
          },
        },
      };

      try {
        const cyan = glowHueToHex(199);
        assert.match(cyan, HEX_RE);

        applyWindowEffects({
          borderGlowEnabled: true,
          borderGlowColor: cyan,
          borderGlowIntensity: 140,
          transparencyEnabled: true,
          windowOpacity: 72,
        });
        assert.equal(attrs.get("data-border-glow"), "on");
        assert.equal(props.get("--wb-glow-color"), cyan);
        assert.equal(props.get("--wb-glow-intensity"), "1.40");
        assert.equal(attrs.get("data-window-transparency"), "on");
        assert.equal(props.get("--wb-window-alpha"), "72%");

        // Solid theme-matched glow clears custom override and clamps low opacity/intensity
        applyWindowEffects({
          borderGlowEnabled: true,
          borderGlowColor: null,
          borderGlowIntensity: 0,
          transparencyEnabled: true,
          windowOpacity: 10,
        });
        assert.equal(attrs.get("data-border-glow"), "on");
        assert.equal(props.has("--wb-glow-color"), false);
        assert.equal(props.get("--wb-glow-intensity"), "0.10");
        assert.equal(props.get("--wb-window-alpha"), "35%");

        applyWindowEffects({
          borderGlowEnabled: false,
          borderGlowColor: null,
          borderGlowIntensity: 100,
          transparencyEnabled: false,
          windowOpacity: 85,
        });
        assert.equal(attrs.has("data-border-glow"), false);
        assert.equal(attrs.has("data-window-transparency"), false);
        assert.equal(props.size, 0);
      } finally {
        if (prevDoc === undefined) {
          delete (globalThis as { document?: unknown }).document;
        } else {
          (globalThis as { document?: unknown }).document = prevDoc;
        }
      }
    });
  });

  describe("ThemeColorController", () => {
    it("applies custom, default, and hue-cycle modes and cleans up timers on dispose", () => {
      const props = new Map<string, string>();
      const attrs = new Map<string, string>();
      const prevDoc = (globalThis as { document?: unknown }).document;
      (globalThis as { document?: unknown }).document = {
        documentElement: {
          setAttribute(name: string, val: string) {
            attrs.set(name, val);
          },
          removeAttribute(name: string) {
            attrs.delete(name);
          },
          style: {
            setProperty(name: string, val: string) {
              props.set(name, val);
            },
            removeProperty(name: string) {
              props.delete(name);
            },
          },
        },
      };

      const liveHues: number[] = [];
      const ctrl = new ThemeColorController({
        shouldSkipTick: () => true,
        onLiveHue: (hue) => liveHues.push(hue),
      });
      try {
        ctrl.apply({
          hue_cycle: true,
          custom_enabled: false,
          hue: 120,
          saturation: 78,
          value: 90,
          cycle_seconds: 20,
          border_glow_enabled: true,
          border_glow_custom: true,
          sync_theme_glow: false,
          border_glow_hue: 240,
          border_glow_intensity: 100,
          border_glow_cycle: true,
          border_glow_cycle_seconds: 20,
          transparency_enabled: true,
          window_opacity: 80,
        });
        assert.deepEqual(liveHues, [120]);
        assert.equal(attrs.get("data-border-glow"), "on");
        assert.equal(props.get("--wb-window-alpha"), "80%");

        ctrl.apply({
          hue_cycle: false,
          custom_enabled: false,
          hue: 120,
          saturation: 78,
          value: 90,
          cycle_seconds: 20,
          border_glow_enabled: false,
          border_glow_custom: false,
          sync_theme_glow: true,
          border_glow_hue: 240,
          border_glow_intensity: 100,
          border_glow_cycle: false,
          border_glow_cycle_seconds: 20,
          transparency_enabled: false,
          window_opacity: 85,
        });
        assert.equal(props.has("--gremlin-bg"), false);
        assert.equal(attrs.has("data-border-glow"), false);
      } finally {
        ctrl.dispose();
        if (prevDoc === undefined) {
          delete (globalThis as { document?: unknown }).document;
        } else {
          (globalThis as { document?: unknown }).document = prevDoc;
        }
      }
    });
  });
});
