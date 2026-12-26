/*
######################################################
||                                                  ||
||  File:       logs_section.ts                     ||
||  Abstract:   Runtime log viewer section.         ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { invoke } from "@tauri-apps/api/core";
import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";

export interface ToolCallLogEntry {
  timestamp_ms: number;
  source: string;
  tool_name: string;
  elapsed_ms: number;
  ok: boolean;
  output_preview: string;
}

type LogTab = "mcp" | "system";

function classifySystemLine(line: string): "error" | "warn" | "info" {
  if (/\bERROR\b/.test(line)) {
    return "error";
  }
  if (/\bWARN\b/.test(line)) {
    return "warn";
  }
  return "info";
}

/**
 * In-app Logs viewer rendered inside Settings -> Logs with switchable
 * MCP Tool Calls and System Logs (word-gremlin.log) tabs.
 */
export class LogsSection {
  public readonly el: HTMLElement;
  private readonly listEl: HTMLElement;
  private readonly countEl: HTMLElement;
  private readonly mcpTabBtn: HTMLButtonElement;
  private readonly sysTabBtn: HTMLButtonElement;
  private readonly refreshBtn: HTMLButtonElement;
  private readonly copyBtn: HTMLButtonElement;
  private activeTab: LogTab = "mcp";
  private mcpEntries: ToolCallLogEntry[] = [];
  private systemLines: string[] = [];

  constructor() {
    this.el = document.createElement("div");
    this.el.className = "wb-logs-section";

    const toolbar = document.createElement("div");
    toolbar.className = "wb-logs-toolbar";

    const tabGroup = document.createElement("div");
    tabGroup.className = "wb-logs-tabs";
    tabGroup.setAttribute("role", "tablist");

    this.mcpTabBtn = document.createElement("button");
    this.mcpTabBtn.type = "button";
    this.mcpTabBtn.className = "wb-logs-tab active";
    this.mcpTabBtn.textContent = "MCP Tools";
    this.mcpTabBtn.setAttribute("role", "tab");
    this.mcpTabBtn.setAttribute("aria-selected", "true");
    this.mcpTabBtn.onclick = () => this.switchTab("mcp");

    this.sysTabBtn = document.createElement("button");
    this.sysTabBtn.type = "button";
    this.sysTabBtn.className = "wb-logs-tab";
    this.sysTabBtn.textContent = "System Logs";
    this.sysTabBtn.setAttribute("role", "tab");
    this.sysTabBtn.setAttribute("aria-selected", "false");
    this.sysTabBtn.onclick = () => this.switchTab("system");

    tabGroup.append(this.mcpTabBtn, this.sysTabBtn);

    this.countEl = document.createElement("span");
    this.countEl.className = "wb-logs-count";

    const actions = document.createElement("div");
    actions.className = "wb-logs-actions";

    this.copyBtn = document.createElement("button");
    this.copyBtn.type = "button";
    this.copyBtn.className = "wg-btn wg-btn-ghost";
    this.copyBtn.appendChild(Icons.clipboard(11));
    this.copyBtn.appendChild(document.createTextNode("Copy"));
    this.copyBtn.onclick = () => void this.copyLogs();

    this.refreshBtn = document.createElement("button");
    this.refreshBtn.type = "button";
    this.refreshBtn.className = "wg-btn wg-btn-ghost";
    this.refreshBtn.appendChild(Icons.refresh(11));
    this.refreshBtn.appendChild(document.createTextNode("Refresh"));
    this.refreshBtn.onclick = () => void this.refresh();

    actions.append(this.copyBtn, this.refreshBtn);
    toolbar.append(tabGroup, this.countEl, actions);

    this.listEl = document.createElement("div");
    this.listEl.className = "wb-logs-frame";
    this.listEl.setAttribute("role", "log");
    this.listEl.setAttribute("aria-live", "polite");

    this.el.append(toolbar, this.listEl);
    this.renderEntries();
  }

  private switchTab(tab: LogTab): void {
    if (this.activeTab === tab) {
      return;
    }
    this.activeTab = tab;
    this.mcpTabBtn.classList.toggle("active", tab === "mcp");
    this.mcpTabBtn.setAttribute("aria-selected", String(tab === "mcp"));
    this.sysTabBtn.classList.toggle("active", tab === "system");
    this.sysTabBtn.setAttribute("aria-selected", String(tab === "system"));
    void this.refresh();
  }

  public async refresh(): Promise<void> {
    this.refreshBtn.disabled = true;
    try {
      if (this.activeTab === "mcp") {
        this.mcpEntries = await invoke<ToolCallLogEntry[]>("get_tool_call_logs", { limit: 40 });
      } else {
        this.systemLines = await invoke<string[]>("get_system_logs", { limit: 150 });
      }
    } catch (err) {
      logIpcError(this.activeTab === "mcp" ? "get_tool_call_logs" : "get_system_logs", err);
      if (this.activeTab === "mcp") {
        this.mcpEntries = [];
      } else {
        this.systemLines = [];
      }
    } finally {
      this.refreshBtn.disabled = false;
    }
    this.renderEntries();
  }

  private async copyLogs(): Promise<void> {
    const text =
      this.activeTab === "mcp"
        ? this.mcpEntries
            .map((r) => {
              const ts = new Date(r.timestamp_ms).toLocaleTimeString();
              return `[${ts}] ${r.source} -> ${r.tool_name} (${r.ok ? "ok" : "ERR"}, ${r.elapsed_ms}ms)\n  ${r.output_preview}`;
            })
            .join("\n\n")
        : this.systemLines.join("\n");
    if (text.trim() === "") {
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
    } catch (err) {
      logIpcError("clipboard.writeText(logs)", err);
    }
  }

  private renderMcpEntries(): void {
    this.countEl.textContent = this.mcpEntries.length > 0 ? `${this.mcpEntries.length} calls` : "";
    this.copyBtn.disabled = this.mcpEntries.length === 0;

    if (this.mcpEntries.length === 0) {
      const empty = document.createElement("div");
      empty.className = "wb-logs-empty";
      empty.textContent =
        "No MCP tool calls recorded yet. Weather, radio, or web tool calls will appear here.";
      this.listEl.appendChild(empty);
      return;
    }

    for (const entry of this.mcpEntries) {
      const row = document.createElement("div");
      row.className = entry.ok ? "wb-log-row" : "wb-log-row error";

      const head = document.createElement("div");
      head.className = "wb-log-row-head";

      const ts = document.createElement("span");
      ts.className = "wb-log-ts";
      ts.textContent = new Date(entry.timestamp_ms).toLocaleTimeString();

      const tool = document.createElement("span");
      tool.className = "wb-log-tool";
      tool.textContent = `${entry.source} · ${entry.tool_name}`;

      const badge = document.createElement("span");
      badge.className = entry.ok ? "wb-log-badge ok" : "wb-log-badge err";
      badge.textContent = entry.ok ? `OK · ${entry.elapsed_ms}ms` : `ERR · ${entry.elapsed_ms}ms`;

      head.append(ts, tool, badge);

      const preview = document.createElement("div");
      preview.className = "wb-log-preview";
      preview.textContent = entry.output_preview;

      row.append(head, preview);
      this.listEl.appendChild(row);
    }
  }

  private renderSystemLines(): void {
    this.countEl.textContent =
      this.systemLines.length > 0 ? `${this.systemLines.length} lines` : "";
    this.copyBtn.disabled = this.systemLines.length === 0;

    if (this.systemLines.length === 0) {
      const empty = document.createElement("div");
      empty.className = "wb-logs-empty";
      empty.textContent = "No system log entries found in logs/word-gremlin.log yet.";
      this.listEl.appendChild(empty);
      return;
    }

    for (const line of this.systemLines) {
      const row = document.createElement("div");
      const level = classifySystemLine(line);
      row.className = `wb-syslog-line wb-syslog-${level}`;
      row.textContent = line;
      this.listEl.appendChild(row);
    }
    this.listEl.scrollTop = this.listEl.scrollHeight;
  }

  private renderEntries(): void {
    this.listEl.innerHTML = "";
    if (this.activeTab === "mcp") {
      this.renderMcpEntries();
    } else {
      this.renderSystemLines();
    }
  }
}
