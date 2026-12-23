#!/usr/bin/env node
/**
 * Cross-checks TypeScript `invoke(...)` command targets in `ui/` against
 * Rust `generate_handler![...]` registrations in `crates/gremlin-app/src/main.rs` (WG-PAT-021).
 *
 * Exits non-zero if any TypeScript `invoke()` calls an unregistered Rust command.
 * Also reports registered Rust commands with no static TypeScript callers (informational).
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..", "..");
const uiDir = path.join(repoRoot, "ui");
const rustMainPath = path.join(repoRoot, "crates", "gremlin-app", "src", "main.rs");

function walkTsFiles(dir) {
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      results.push(...walkTsFiles(full));
    } else if (entry.name.endsWith(".ts")) {
      results.push(full);
    }
  }
  return results;
}

function extractInvokes(text) {
  const cmds = [];
  const startRe = /\binvoke\b/g;
  let match;
  while ((match = startRe.exec(text)) !== null) {
    let i = match.index + match[0].length;
    while (i < text.length && /\s/.test(text[i])) i += 1;
    // Skip optional balanced TypeScript generic type arguments: invoke<Record<string, T>>(...)
    if (text[i] === "<") {
      let depth = 0;
      while (i < text.length) {
        if (text[i] === "<") depth += 1;
        else if (text[i] === ">") {
          depth -= 1;
          if (depth === 0) {
            i += 1;
            break;
          }
        }
        i += 1;
      }
      while (i < text.length && /\s/.test(text[i])) i += 1;
    }
    if (text[i] !== "(") continue;
    i += 1;
    while (i < text.length && /\s/.test(text[i])) i += 1;
    const quote = text[i];
    if (quote !== '"' && quote !== "'") continue;
    const endQuote = text.indexOf(quote, i + 1);
    if (endQuote === -1) continue;
    const cmd = text.slice(i + 1, endQuote);
    if (/^[a-zA-Z0-9_]+$/.test(cmd)) {
      cmds.push(cmd);
    }
  }
  return cmds;
}

const tsCommands = new Map();
for (const file of walkTsFiles(uiDir)) {
  const text = fs.readFileSync(file, "utf8");
  const rel = path.relative(repoRoot, file).replaceAll("\\", "/");
  for (const cmd of extractInvokes(text)) {
    if (!tsCommands.has(cmd)) tsCommands.set(cmd, new Set());
    tsCommands.get(cmd).add(rel);
  }
}

const rustMain = fs.readFileSync(rustMainPath, "utf8");
const ghStart = rustMain.indexOf("generate_handler![");
if (ghStart === -1) {
  console.error("Could not locate generate_handler![] in crates/gremlin-app/src/main.rs");
  process.exit(2);
}
const ghEnd = rustMain.indexOf("])", ghStart);
const ghBlock = rustMain.slice(ghStart, ghEnd);

const rustCommands = new Set();
for (const rawLine of ghBlock.split(/\r?\n/)) {
  const line = rawLine.replace(/\/\/.*$/, "").trim();
  const match = line.match(/(?:[a-zA-Z0-9_]+::)*([a-zA-Z0-9_]+)\s*,?$/);
  if (match && !line.startsWith("generate_handler")) {
    rustCommands.add(match[1]);
  }
}

const missingInRust = [...tsCommands.keys()].filter((c) => !rustCommands.has(c)).sort();
const unusedInTs = [...rustCommands].filter((c) => !tsCommands.has(c)).sort();

console.log(`IPC check: ${tsCommands.size} TS invoke targets, ${rustCommands.size} Rust registered commands.`);

if (unusedInTs.length > 0) {
  console.log(`Uninvoked Rust commands (${unusedInTs.length}): ${unusedInTs.join(", ")}`);
}

if (missingInRust.length > 0) {
  console.error(`ERROR: Unregistered TS invoke() commands (${missingInRust.length}):`);
  for (const cmd of missingInRust) {
    console.error(`  - ${cmd} (referenced in: ${[...tsCommands.get(cmd)].join(", ")})`);
  }
  process.exit(1);
}

console.log("OK: All TypeScript invoke() targets are registered in Rust generate_handler![].");
