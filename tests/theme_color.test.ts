import { describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  applyThemeColorVars,
  clearThemeColorVars,
  deriveThemePalette,
  hsvToHex,
} from "../src/theme_color.ts";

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
});
