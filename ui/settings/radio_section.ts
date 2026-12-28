/*
######################################################
||                                                  ||
||  File:       radio_section.ts                    ||
||  Abstract:   Pandora radio settings section.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { LatestRequestGate } from "../lifecycle";
import type { RadioSettings } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class RadioSection {
  public readonly details: HTMLDetailsElement;

  private readonly enabledEl: HTMLInputElement;
  private readonly autostartEl: HTMLInputElement;
  private readonly squelchEl: HTMLInputElement;
  private readonly userEl = document.createElement("input");
  private readonly passEl = document.createElement("input");
  private readonly stationEl = document.createElement("input");
  private readonly saveBtn = document.createElement("button");
  private readonly runningBadgeEl = document.createElement("span");
  private readonly statusEl = document.createElement("div");
  private currentSettings: RadioSettings | null = null;
  private readonly saveGate = new LatestRequestGate();

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection("Radio & Music (Pandora)", Icons.music(13));
    this.details = details;
    const toggles = this.render(body);
    this.enabledEl = toggles.enabledEl;
    this.autostartEl = toggles.autostartEl;
    this.squelchEl = toggles.squelchEl;
  }

  public setRadioSettings(settings: RadioSettings): void {
    this.currentSettings = settings;
    this.enabledEl.checked = settings.enabled;
    this.autostartEl.checked = settings.autostart;
    this.squelchEl.checked = settings.squelch_on_speak ?? true;
    this.userEl.value = settings.username;
    this.passEl.value = "";
    this.stationEl.value = settings.default_station;

    this.userEl.placeholder = settings.has_env_user
      ? "Using PANDORA_USER env var"
      : "Pandora email / username";
    this.passEl.placeholder = settings.has_env_password
      ? "Using PANDORA_PASSWORD env var"
      : settings.has_password
        ? "••••••••"
        : "Pandora password";

    if (settings.running) {
      this.runningBadgeEl.textContent = "● Running";
      this.runningBadgeEl.style.color = "var(--gremlin-accent)";
    } else {
      this.runningBadgeEl.textContent = "○ Stopped";
      this.runningBadgeEl.style.color = "";
    }

    this.statusEl.textContent =
      settings.username !== ""
        ? "Credentials encrypted in player.hash"
        : "Enter Pandora credentials & click Save";
    this.statusEl.title = settings.hash_path;
  }

  private render(body: HTMLElement): {
    enabledEl: HTMLInputElement;
    autostartEl: HTMLInputElement;
    squelchEl: HTMLInputElement;
  } {
    const enabledEl = makeToggle(body, "Enable Radio MCP (Pandora)", async () => {
      await this.persistSettings();
    });

    const userRow = document.createElement("div");
    userRow.className = "config-row";
    this.userEl.type = "text";
    this.userEl.className = "config-input";
    this.userEl.placeholder = "Pandora email / username";
    userRow.appendChild(this.userEl);
    body.appendChild(userRow);

    const passRow = document.createElement("div");
    passRow.className = "config-row";
    this.passEl.type = "password";
    this.passEl.className = "config-input";
    this.passEl.placeholder = "Pandora password";
    passRow.appendChild(this.passEl);
    body.appendChild(passRow);

    const stationRow = document.createElement("div");
    stationRow.className = "config-row";
    this.stationEl.type = "text";
    this.stationEl.className = "config-input";
    this.stationEl.placeholder = "Default station (optional)";
    stationRow.appendChild(this.stationEl);
    body.appendChild(stationRow);

    const autostartEl = makeToggle(body, "Autostart radio daemon on launch", async () => {
      await this.persistSettings();
    });

    const squelchEl = makeToggle(body, "Auto-squelch radio while speaking", async () => {
      await this.persistSettings();
    });

    const saveRow = document.createElement("div");
    saveRow.className = "config-row";

    this.saveBtn.type = "button";
    this.saveBtn.className = "gremlin-btn";
    this.saveBtn.style.width = "100%";
    this.saveBtn.style.flex = "1";
    this.saveBtn.textContent = "Save";
    this.saveBtn.title = "Save Radio settings & encrypt credentials to player.hash";
    this.saveBtn.onclick = async () => {
      await this.persistSettings();
    };
    saveRow.appendChild(this.saveBtn);
    body.appendChild(saveRow);

    const statusRow = document.createElement("div");
    statusRow.className = "config-row";
    statusRow.style.justifyContent = "space-between";
    statusRow.style.gap = "8px";

    this.statusEl.className = "config-status-text";
    this.statusEl.textContent = "Enter Pandora credentials & click Save";

    this.runningBadgeEl.className = "chat-status";
    this.runningBadgeEl.textContent = "○ Stopped";
    this.runningBadgeEl.title = "Background Pandora core status";

    statusRow.appendChild(this.statusEl);
    statusRow.appendChild(this.runningBadgeEl);
    body.appendChild(statusRow);
    return { enabledEl, autostartEl, squelchEl };
  }

  private async persistSettings(): Promise<void> {
    const seq = this.saveGate.next();
    this.saveBtn.disabled = true;
    try {
      const updated = await this.handlers.onSaveRadioSettings(
        this.enabledEl.checked,
        this.userEl.value,
        this.passEl.value,
        this.stationEl.value,
        this.autostartEl.checked,
        this.squelchEl.checked,
      );
      if (!this.saveGate.isCurrent(seq)) {
        return;
      }
      this.setRadioSettings(updated);
      this.statusEl.textContent = "Saved • Encrypted in player.hash";
    } catch (err) {
      if (!this.saveGate.isCurrent(seq)) {
        return;
      }
      this.statusEl.textContent = `Save error: ${String(err)}`;
      if (this.currentSettings) {
        this.enabledEl.checked = this.currentSettings.enabled;
        this.autostartEl.checked = this.currentSettings.autostart;
        this.squelchEl.checked = this.currentSettings.squelch_on_speak ?? true;
      }
    } finally {
      if (this.saveGate.isCurrent(seq)) {
        this.saveBtn.disabled = false;
        this.handlers.onLayoutChange?.();
      }
    }
  }
}
