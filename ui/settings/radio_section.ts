import { Icons } from "../icons";
import type { RadioSettings } from "../types";
import { type ConfigHandlers, makeCollapsibleSection, makeToggle } from "./ui_helpers";

export class RadioSection {
  public readonly details: HTMLDetailsElement;

  private enabledEl!: HTMLInputElement;
  private autostartEl!: HTMLInputElement;
  private squelchEl!: HTMLInputElement;
  private userEl!: HTMLInputElement;
  private passEl!: HTMLInputElement;
  private stationEl!: HTMLInputElement;
  private saveBtn!: HTMLButtonElement;
  private relaunchBtn!: HTMLButtonElement;
  private stopBtn!: HTMLButtonElement;
  private runningBadgeEl!: HTMLSpanElement;
  private statusEl!: HTMLDivElement;
  private currentSettings: RadioSettings | null = null;
  private saveReqSeq = 0;

  private handlers: ConfigHandlers;

  constructor(handlers: ConfigHandlers) {
    this.handlers = handlers;
    const { details, body } = makeCollapsibleSection(
      "Radio & Music (Pandora)",
      false,
      () => this.handlers.onLayoutChange?.(),
      Icons.music(13),
    );
    this.details = details;
    this.render(body);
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
      this.relaunchBtn.textContent = "↻ Relaunch";
      this.stopBtn.disabled = false;
    } else {
      this.runningBadgeEl.textContent = "○ Stopped";
      this.runningBadgeEl.style.color = "";
      this.relaunchBtn.textContent = "▶ Launch";
      this.stopBtn.disabled = true;
    }

    this.statusEl.textContent =
      settings.username !== ""
        ? "Credentials encrypted in player.hash"
        : "Enter Pandora credentials & click Save";
    this.statusEl.title = settings.hash_path;
  }

  private render(body: HTMLElement): void {
    this.enabledEl = makeToggle(body, "Enable Radio MCP (Pandora)", async () => {
      await this.persistSettings();
    });

    const userRow = document.createElement("div");
    userRow.className = "config-row";
    this.userEl = document.createElement("input");
    this.userEl.type = "text";
    this.userEl.className = "config-input";
    this.userEl.placeholder = "Pandora email / username";
    userRow.appendChild(this.userEl);
    body.appendChild(userRow);

    const passRow = document.createElement("div");
    passRow.className = "config-row";
    this.passEl = document.createElement("input");
    this.passEl.type = "password";
    this.passEl.className = "config-input";
    this.passEl.placeholder = "Pandora password";
    passRow.appendChild(this.passEl);
    body.appendChild(passRow);

    const stationRow = document.createElement("div");
    stationRow.className = "config-row";
    this.stationEl = document.createElement("input");
    this.stationEl.type = "text";
    this.stationEl.className = "config-input";
    this.stationEl.placeholder = "Default station (optional)";
    stationRow.appendChild(this.stationEl);
    body.appendChild(stationRow);

    this.autostartEl = makeToggle(body, "Autostart radio daemon on launch", async () => {
      await this.persistSettings();
    });

    this.squelchEl = makeToggle(body, "Auto-squelch radio while speaking", async () => {
      await this.persistSettings();
    });

    const saveRow = document.createElement("div");
    saveRow.className = "config-row";
    saveRow.style.gap = "6px";
    saveRow.style.flexWrap = "wrap";

    this.saveBtn = document.createElement("button");
    this.saveBtn.type = "button";
    this.saveBtn.className = "gremlin-btn";
    this.saveBtn.textContent = "Save";
    this.saveBtn.title = "Save Radio settings & encrypt credentials to player.hash";
    this.saveBtn.onclick = async () => {
      await this.persistSettings();
    };

    this.relaunchBtn = document.createElement("button");
    this.relaunchBtn.type = "button";
    this.relaunchBtn.className = "gremlin-btn";
    this.relaunchBtn.textContent = "▶ Launch";
    this.relaunchBtn.title = "Start or relaunch the background Pandora core";
    this.relaunchBtn.onclick = async () => {
      this.relaunchBtn.disabled = true;
      this.statusEl.textContent = "Connecting to Pandora...";
      try {
        const updated = await this.handlers.onRelaunchRadio();
        this.setRadioSettings(updated);
        this.statusEl.textContent = updated.running
          ? "Pandora core running"
          : "Failed to start — check credentials";
      } catch (err) {
        this.statusEl.textContent = `Launch error: ${String(err)}`;
      } finally {
        this.relaunchBtn.disabled = false;
        this.handlers.onLayoutChange?.();
      }
    };

    this.stopBtn = document.createElement("button");
    this.stopBtn.type = "button";
    this.stopBtn.className = "gremlin-btn";
    this.stopBtn.style.display = "inline-flex";
    this.stopBtn.style.alignItems = "center";
    this.stopBtn.style.gap = "4px";
    this.stopBtn.appendChild(Icons.stop(9));
    this.stopBtn.appendChild(document.createTextNode("Stop"));
    this.stopBtn.title = "Stop the background Pandora core";
    this.stopBtn.onclick = async () => {
      this.stopBtn.disabled = true;
      try {
        const updated = await this.handlers.onStopRadio();
        this.setRadioSettings(updated);
        this.statusEl.textContent = "Pandora core stopped";
      } catch (err) {
        this.statusEl.textContent = `Stop error: ${String(err)}`;
        this.stopBtn.disabled = false;
      } finally {
        this.handlers.onLayoutChange?.();
      }
    };

    this.runningBadgeEl = document.createElement("span");
    this.runningBadgeEl.className = "chat-status";
    this.runningBadgeEl.textContent = "○ Stopped";
    this.runningBadgeEl.title = "Background Pandora core status";

    saveRow.appendChild(this.saveBtn);
    saveRow.appendChild(this.relaunchBtn);
    saveRow.appendChild(this.stopBtn);
    saveRow.appendChild(this.runningBadgeEl);
    body.appendChild(saveRow);

    this.statusEl = document.createElement("div");
    this.statusEl.className = "config-status-text";
    this.statusEl.textContent = "Enter Pandora credentials & click Save";
    body.appendChild(this.statusEl);
  }

  private async persistSettings(): Promise<void> {
    const seq = ++this.saveReqSeq;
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
      if (seq !== this.saveReqSeq) {
        return;
      }
      this.setRadioSettings(updated);
      this.statusEl.textContent = "Saved • Encrypted in player.hash";
    } catch (err) {
      if (seq !== this.saveReqSeq) {
        return;
      }
      this.statusEl.textContent = `Save error: ${String(err)}`;
      if (this.currentSettings) {
        this.enabledEl.checked = this.currentSettings.enabled;
        this.autostartEl.checked = this.currentSettings.autostart;
        this.squelchEl.checked = this.currentSettings.squelch_on_speak ?? true;
      }
    } finally {
      if (seq === this.saveReqSeq) {
        this.saveBtn.disabled = false;
        this.handlers.onLayoutChange?.();
      }
    }
  }
}
