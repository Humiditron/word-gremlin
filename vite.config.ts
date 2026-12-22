import { readFileSync } from "node:fs";
import { defineConfig } from "vite";

const pkg = JSON.parse(
  readFileSync(new URL("./package.json", import.meta.url), "utf-8"),
) as { version?: string };

// Deterministic by default so `dist/` chunk hashes do not churn across calendar
// days when frontend sources are unchanged (WG-PAT-025). Release builds may
// still inject an explicit date via `WG_BUILD_DATE`.
const buildDate =
  process.env.WG_BUILD_DATE?.trim() || (pkg.version ? `v${pkg.version}` : "dev");

export default defineConfig({
  root: "src",
  clearScreen: false,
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
    target: "es2022",
    rollupOptions: {
      input: {
        main: "src/index.html",
        panels: "src/panels.html",
        tool_window: "src/tool_window.html",
      },
    },
  },
});
