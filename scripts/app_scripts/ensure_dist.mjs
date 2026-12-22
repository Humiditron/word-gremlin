#!/usr/bin/env node
/**
 * Hash-gated frontend build runner for `tauri.conf.json` `beforeBuildCommand`
 * (WG-PAT-025). Skips `npm run build` when `dist/index.html` and
 * `dist/.input-hash` already match current frontend inputs, preventing
 * unnecessary `dist/` rewrites and Tauri asset re-embedding.
 */
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const distDir = path.join(repoRoot, "dist");
const distIndex = path.join(distDir, "index.html");
const hashFile = path.join(distDir, ".input-hash");

function collectFiles(dir, out) {
  if (!existsSync(dir)) return;
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      collectFiles(full, out);
    } else if (entry.isFile()) {
      out.push(full);
    }
  }
}

function computeInputHash() {
  const files = [];
  collectFiles(path.join(repoRoot, "src"), files);
  for (const rel of [
    "package.json",
    "package-lock.json",
    "tsconfig.json",
    "vite.config.ts",
    "assets/splash.png",
  ]) {
    const full = path.join(repoRoot, rel);
    if (existsSync(full) && statSync(full).isFile()) {
      files.push(full);
    }
  }

  const relPairs = [...new Set(files)]
    .map((full) => [path.relative(repoRoot, full).replace(/\\/g, "/"), full])
    .sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));

  const hasher = createHash("sha256");
  const buildDateOverride = (process.env.WG_BUILD_DATE || "").trim();
  if (buildDateOverride) {
    hasher.update(`WG_BUILD_DATE=${buildDateOverride}\0`, "utf-8");
  }
  for (const [relPosix, full] of relPairs) {
    hasher.update(relPosix, "utf-8");
    hasher.update("\0");
    hasher.update(readFileSync(full));
    hasher.update("\0");
  }
  return hasher.digest("hex");
}

const force = process.env.WG_FORCE_FRONTEND === "1";
const currentHash = computeInputHash();

if (process.argv.includes("--print-hash")) {
  console.log(currentHash);
  process.exit(0);
}

if (!force && existsSync(distIndex) && existsSync(hashFile)) {
  const cachedHash = readFileSync(hashFile, "utf-8").trim();
  if (cachedHash === currentHash) {
    console.log(`[ensure_dist] Frontend inputs unchanged (${currentHash.slice(0, 12)}); skipping npm run build.`);
    process.exit(0);
  }
}

const res =
  process.platform === "win32"
    ? spawnSync("cmd.exe", ["/d", "/s", "/c", "npm run build"], {
        cwd: repoRoot,
        stdio: "inherit",
      })
    : spawnSync("npm", ["run", "build"], {
        cwd: repoRoot,
        stdio: "inherit",
      });
if (res.status !== 0) {
  process.exit(res.status ?? 1);
}
if (!existsSync(distIndex)) {
  console.error(`[ensure_dist] Build succeeded but ${distIndex} is missing.`);
  process.exit(1);
}
writeFileSync(hashFile, `${currentHash}\n`, "utf-8");
