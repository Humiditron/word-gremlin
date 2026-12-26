/*
######################################################
||                                                  ||
||  File:       vite.config.ts                      ||
||  Abstract:   Vite 8 multi-entry build config.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

/** @fileoverview Vite 8 multi-entry frontend build configuration for Word Gremlin. */

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

function readPackageVersion(): string | undefined {
  const raw: unknown = JSON.parse(
    readFileSync(new URL("./package.json", import.meta.url), "utf-8"),
  );
  if (typeof raw === "object" && raw !== null && "version" in raw) {
    const version: unknown = Reflect.get(raw, "version");
    return typeof version === "string" && version.trim().length > 0 ? version.trim() : undefined;
  }
  return undefined;
}

const packageVersion = readPackageVersion();

// Deterministic by default so `dist/` chunk hashes do not churn across calendar
// days when frontend sources are unchanged (WG-PAT-025). Release builds may
// still inject an explicit date via `WG_BUILD_DATE`.
const buildDate =
  process.env.WG_BUILD_DATE?.trim() || (packageVersion ? `v${packageVersion}` : "dev");

export default defineConfig({
  root: "ui",
  clearScreen: false,
  resolve: {
    tsconfigPaths: true,
  },
  define: {
    __BUILD_DATE__: JSON.stringify(buildDate),
  },
  server: {
    port: 5173,
    strictPort: true,
  },
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    target: "es2023",
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("./ui/index.html", import.meta.url)),
        panels: fileURLToPath(new URL("./ui/panels.html", import.meta.url)),
      },
    },
  },
});
