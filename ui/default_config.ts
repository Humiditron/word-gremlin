/*
######################################################
||                                                  ||
||  File:       default_config.ts                   ||
||  Abstract:   Frontend config default values.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Canonical frontend config defaults sourced directly from `config.default.json`. */

import rawDefaultConfig from "../config.default.json" with { type: "json" };
import type { ThemeColorSettings } from "./types.ts";

/** Immutable baseline theme & window-effect defaults from `config.default.json`. */
export const DEFAULT_THEME_COLOR_SETTINGS: Readonly<ThemeColorSettings> = Object.freeze({
  ...rawDefaultConfig.theme_color,
});

/** Returns a fresh mutable copy of the default theme & window-effect settings. */
export function createDefaultThemeColorSettings(): ThemeColorSettings {
  return { ...rawDefaultConfig.theme_color };
}

/** Default global Proofread Review hotkey from `config.default.json`. */
export const DEFAULT_PROOFREAD_HOTKEY: string = rawDefaultConfig.proofread.hotkey;
