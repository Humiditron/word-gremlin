import { defineConfig } from "vite";

const buildDate = new Date().toLocaleDateString("en-US", {
  year: "numeric",
  month: "long",
  day: "numeric",
});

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
  },
});
