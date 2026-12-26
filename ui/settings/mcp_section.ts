/*
######################################################
||                                                  ||
||  File:       mcp_section.ts                      ||
||  Abstract:   MCP server settings section.        ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { LatestRequestGate } from "../lifecycle";
import type { McpOverview, McpServerInfo } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class McpSection {
  public readonly details: HTMLDetailsElement;
  private mcpEnabledInput!: HTMLInputElement;
  private allowWebInput!: HTMLInputElement;
  private builtinContainerEl!: HTMLDivElement;
  private userSelectEl!: HTMLSelectElement;
  private userServerDetailEl!: HTMLDivElement;
  private userRemoveBtnEl!: HTMLButtonElement;
  private refreshBtnEl!: HTMLButtonElement;
  private addNameInput!: HTMLInputElement;
  private addCmdInput!: HTMLInputElement;
  private addArgsInput!: HTMLInputElement;
  private statusEl!: HTMLDivElement;

  private overview: McpOverview | null = null;
  private selectedUserServer = "";
  private readonly saveGate = new LatestRequestGate();

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("MCP Tools Manager", false, () =>
      this.handlers.onLayoutChange?.(),
    );
    this.details = details;
    this.build(body);
  }

  private build(sec: HTMLDivElement): void {
    const topRow = document.createElement("div");
    topRow.className = "config-row";
    this.mcpEnabledInput = makeToggle(topRow, "Enable MCP Tools", () => {
      void this.persistOverviewChanges();
    });
    this.refreshBtnEl = document.createElement("button");
    this.refreshBtnEl.type = "button";
    this.refreshBtnEl.className = "gremlin-btn";
    this.refreshBtnEl.appendChild(Icons.refresh(12));
    this.refreshBtnEl.title = "Refresh MCP servers & tool schemas";
    this.refreshBtnEl.setAttribute("aria-label", "Refresh MCP servers");
    this.refreshBtnEl.onclick = () => void this.refresh();
    topRow.appendChild(this.refreshBtnEl);
    sec.appendChild(topRow);

    // Section A: Built-in Tools (gremlin_tools)
    const builtinSectionHeader = document.createElement("div");
    builtinSectionHeader.className = "mcp-subsection-title";
    builtinSectionHeader.textContent = "Section A · Built-in Tools (gremlin_tools)";
    sec.appendChild(builtinSectionHeader);

    this.allowWebInput = makeToggle(sec, "Allow Web Lookup (web_dict / wiki)", (v) => {
      if (this.overview) {
        this.overview.allow_web = v;
      }
      void this.persistOverviewChanges();
    });

    this.builtinContainerEl = document.createElement("div");
    this.builtinContainerEl.className = "mcp-tools-list";
    sec.appendChild(this.builtinContainerEl);

    // Section B: User-Installed MCP Servers
    const userSectionHeader = document.createElement("div");
    userSectionHeader.className = "mcp-subsection-title";
    userSectionHeader.textContent = "Section B · User MCP Servers";
    sec.appendChild(userSectionHeader);

    const userSelectRow = document.createElement("div");
    userSelectRow.className = "config-row";
    this.userSelectEl = document.createElement("select");
    this.userSelectEl.className = "gremlin-select";
    this.userSelectEl.style.flex = "1";
    this.userSelectEl.onchange = () => {
      this.selectedUserServer = this.userSelectEl.value;
      this.renderSelectedUserServer();
    };
    this.userRemoveBtnEl = document.createElement("button");
    this.userRemoveBtnEl.className = "gremlin-btn";
    this.userRemoveBtnEl.textContent = "Remove";
    this.userRemoveBtnEl.title = "Remove selected user MCP server";
    this.userRemoveBtnEl.onclick = () => void this.removeSelectedUserServer();
    userSelectRow.appendChild(this.userSelectEl);
    userSelectRow.appendChild(this.userRemoveBtnEl);
    sec.appendChild(userSelectRow);

    this.userServerDetailEl = document.createElement("div");
    this.userServerDetailEl.className = "mcp-tools-list";
    sec.appendChild(this.userServerDetailEl);

    // Add custom user MCP server form
    const addBox = document.createElement("details");
    addBox.className = "mcp-add-box";
    const addSum = document.createElement("summary");
    addSum.className = "mcp-add-summary";
    addSum.textContent = "+ Add User MCP Server";
    const addBody = document.createElement("div");
    addBody.className = "llm-subpanel";

    this.addNameInput = document.createElement("input");
    this.addNameInput.type = "text";
    this.addNameInput.className = "config-input";
    this.addNameInput.placeholder = "Server name (e.g. filesystem)";

    this.addCmdInput = document.createElement("input");
    this.addCmdInput.type = "text";
    this.addCmdInput.className = "config-input";
    this.addCmdInput.placeholder = "Command (e.g. npx or python)";

    this.addArgsInput = document.createElement("input");
    this.addArgsInput.type = "text";
    this.addArgsInput.className = "config-input";
    this.addArgsInput.placeholder = "Args (space-separated)";

    const addBtn = document.createElement("button");
    addBtn.className = "gremlin-btn";
    addBtn.textContent = "Add MCP Server";
    addBtn.onclick = () => void this.handleAddServer();

    addBody.appendChild(this.addNameInput);
    addBody.appendChild(this.addCmdInput);
    addBody.appendChild(this.addArgsInput);
    addBody.appendChild(addBtn);
    addBox.appendChild(addSum);
    addBox.appendChild(addBody);
    sec.appendChild(addBox);

    this.statusEl = document.createElement("div");
    this.statusEl.className = "config-status-text";
    sec.appendChild(this.statusEl);
  }

  public setAllowWeb(allow: boolean): void {
    this.allowWebInput.checked = allow;
  }

  public setOverview(overview: McpOverview): void {
    this.overview = overview;
    this.mcpEnabledInput.checked = overview.enabled;
    this.allowWebInput.checked = overview.allow_web;
    this.renderBuiltinTools();
    this.renderUserServerSelect();
    this.renderSelectedUserServer();
    const builtinCount = overview.builtin_servers.reduce((acc, s) => acc + s.tools.length, 0);
    this.statusEl.textContent = `${builtinCount} built-in tool(s) • ${overview.user_servers.length} user server(s)`;
  }

  public async refresh(): Promise<void> {
    this.refreshBtnEl.disabled = true;
    this.statusEl.textContent = "Inspecting MCP servers...";
    try {
      const next = await this.handlers.onGetMcpOverview();
      this.setOverview(next);
    } catch (err) {
      this.statusEl.textContent = `MCP error: ${String(err)}`;
    } finally {
      this.refreshBtnEl.disabled = false;
    }
  }

  private renderBuiltinTools(): void {
    this.builtinContainerEl.innerHTML = "";
    const builtin = this.overview?.builtin_servers ?? [];
    if (builtin.length === 0) {
      const empty = document.createElement("div");
      empty.className = "config-status-text";
      empty.textContent = "No built-in MCP server found.";
      this.builtinContainerEl.appendChild(empty);
      return;
    }
    for (const srv of builtin) {
      this.renderServerTools(this.builtinContainerEl, srv, false);
    }
  }

  private renderUserServerSelect(): void {
    this.userSelectEl.innerHTML = "";
    const users = this.overview?.user_servers ?? [];
    if (users.length === 0) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "(No user MCP servers configured)";
      this.userSelectEl.appendChild(opt);
      this.selectedUserServer = "";
      this.userRemoveBtnEl.disabled = true;
      return;
    }
    this.userRemoveBtnEl.disabled = false;
    for (const srv of users) {
      const opt = document.createElement("option");
      opt.value = srv.name;
      const statusTag = srv.enabled ? "on" : "off";
      opt.textContent = `${srv.name} (${srv.tools.length} tools, ${statusTag})`;
      this.userSelectEl.appendChild(opt);
    }
    if (!users.some((u) => u.name === this.selectedUserServer)) {
      this.selectedUserServer = users[0]?.name ?? "";
    }
    this.userSelectEl.value = this.selectedUserServer;
  }

  private renderSelectedUserServer(): void {
    this.userServerDetailEl.innerHTML = "";
    const users = this.overview?.user_servers ?? [];
    const srv = users.find((u) => u.name === this.selectedUserServer);
    if (!srv) {
      return;
    }
    this.renderServerTools(this.userServerDetailEl, srv, true);
  }

  private renderServerTools(
    container: HTMLDivElement,
    srv: McpServerInfo,
    showServerToggle: boolean,
  ): void {
    if (showServerToggle) {
      const srvToggle = makeToggle(
        container,
        `Enable server "${srv.name}" (${srv.command})`,
        (checked) => {
          srv.enabled = checked;
          void this.persistOverviewChanges();
        },
      );
      srvToggle.checked = srv.enabled;
    }

    if (srv.error !== null && srv.error !== undefined && srv.error !== "") {
      const errEl = document.createElement("div");
      errEl.className = "config-status-text";
      errEl.style.display = "inline-flex";
      errEl.style.alignItems = "center";
      errEl.style.gap = "4px";
      errEl.appendChild(Icons.alertTriangle(11));
      errEl.appendChild(document.createTextNode(srv.error));
      container.appendChild(errEl);
    }

    for (const tool of srv.tools) {
      container.appendChild(this.renderToolRow(srv, tool));
    }
  }

  private renderToolRow(
    srv: McpServerInfo,
    tool: McpServerInfo["tools"][number],
  ): HTMLLabelElement {
    const webBlocked = tool.requires_web && !this.allowWebInput.checked;
    const weatherBlocked =
      tool.requires_weather === true && this.overview?.weather_configured !== true;
    const isDisabled = !srv.enabled || webBlocked || weatherBlocked;

    const label = document.createElement("label");
    label.className = isDisabled ? "mcp-tool-row disabled" : "mcp-tool-row";
    const baseTitle = tool.description !== "" ? tool.description : tool.name;
    if (weatherBlocked) {
      label.title = `${baseTitle} (Configure a location in Weather to unlock)`;
    } else if (webBlocked) {
      label.title = `${baseTitle} (Enable Allow Web Lookup to unlock)`;
    } else {
      label.title = baseTitle;
    }

    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = tool.enabled;
    cb.disabled = isDisabled;
    cb.onchange = () => {
      tool.enabled = cb.checked;
      void this.persistOverviewChanges();
    };

    const nameSpan = document.createElement("span");
    nameSpan.className = "mcp-tool-name";
    if (tool.requires_web) {
      nameSpan.style.display = "inline-flex";
      nameSpan.style.alignItems = "center";
      nameSpan.style.gap = "4px";
      nameSpan.appendChild(document.createTextNode(tool.name));
      nameSpan.appendChild(Icons.globe(10));
    } else {
      nameSpan.textContent = tool.name;
    }

    const descSpan = document.createElement("span");
    descSpan.className = "mcp-tool-desc";
    descSpan.textContent = tool.description;

    label.appendChild(cb);
    label.appendChild(nameSpan);
    label.appendChild(descSpan);
    return label;
  }

  private collectDisabledMcpTargets(overview: McpOverview): {
    disabledServers: string[];
    disabledTools: string[];
  } {
    const disabledServers: string[] = [];
    const disabledTools: string[] = [];
    for (const srv of [...overview.builtin_servers, ...overview.user_servers]) {
      if (!srv.enabled) {
        if (srv.name !== "radio") {
          disabledServers.push(srv.name);
        } else {
          continue;
        }
      }
      for (const tool of srv.tools) {
        if (!tool.enabled) {
          disabledTools.push(`${srv.name}::${tool.name}`);
        }
      }
    }
    return { disabledServers, disabledTools };
  }

  private async persistOverviewChanges(): Promise<void> {
    if (!this.overview) {
      return;
    }
    const seq = this.saveGate.next();
    const { disabledServers, disabledTools } = this.collectDisabledMcpTargets(this.overview);
    try {
      const next = await this.handlers.onSaveMcpSettings(
        this.mcpEnabledInput.checked,
        this.allowWebInput.checked,
        disabledServers,
        disabledTools,
      );
      if (!this.saveGate.isCurrent(seq)) {
        return;
      }
      this.setOverview(next);
    } catch (err) {
      if (!this.saveGate.isCurrent(seq)) {
        return;
      }
      this.statusEl.textContent = `Save error: ${String(err)}`;
      // Re-sync local overview from host so optimistic checkbox changes roll back cleanly.
      void this.refresh();
    }
  }

  private async handleAddServer(): Promise<void> {
    const name = this.addNameInput.value.trim();
    const command = this.addCmdInput.value.trim();
    const args = this.addArgsInput.value
      .trim()
      .split(/\s+/)
      .filter((a) => a.length > 0);
    if (name === "" || command === "") {
      this.statusEl.textContent = "Server name and command are required.";
      return;
    }
    this.statusEl.textContent = `Adding & inspecting '${name}'...`;
    try {
      const next = await this.handlers.onAddMcpServer(name, command, args);
      this.selectedUserServer = name;
      this.addNameInput.value = "";
      this.addCmdInput.value = "";
      this.addArgsInput.value = "";
      this.setOverview(next);
    } catch (err) {
      this.statusEl.textContent = `Add failed: ${String(err)}`;
    }
  }

  private async removeSelectedUserServer(): Promise<void> {
    if (this.selectedUserServer === "") {
      return;
    }
    const target = this.selectedUserServer;
    this.statusEl.textContent = `Removing '${target}'...`;
    try {
      const next = await this.handlers.onRemoveMcpServer(target);
      this.selectedUserServer = "";
      this.setOverview(next);
    } catch (err) {
      this.statusEl.textContent = `Remove failed: ${String(err)}`;
    }
  }
}
