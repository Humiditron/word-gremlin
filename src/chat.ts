import type { ChatReply, SidecarStatus } from "./types";

export interface ChatHandlers {
  onSend: (prompt: string) => Promise<ChatReply>;
  onRefreshStatus: () => Promise<SidecarStatus>;
  onQuickInspect: () => Promise<void>;
  onStopSidecar: () => Promise<void>;
  onQuitApp: () => Promise<void>;
  onListSkins: () => Promise<string[]>;
  onSelectSkin: (skinId: string) => Promise<void>;
  onSetStateFps: (stateName: string, fps: number) => Promise<void>;
  onToggleAllowWeb: (allow: boolean) => Promise<void>;
  onLayoutChange?: () => void;
}

const ACTION_STATES = ["idle", "blink", "sniff", "smug", "thinking", "casting", "fixed", "drag"];

export class ChatDrawer {
  private el: HTMLElement;
  private handlers: ChatHandlers;
  private statusEl!: HTMLElement;
  private logEl!: HTMLElement;
  private inputEl!: HTMLInputElement;
  private skinSelectEl!: HTMLSelectElement;
  private speedsPanelEl!: HTMLElement;
  private webToggleInput!: HTMLInputElement;
  private stateFpsMap: Record<string, number> = {};
  private offsetX = -330;
  private offsetY = -380;
  private pinnedPos: [number, number] | null = null;
  private dragging = false;

  constructor(el: HTMLElement, handlers: ChatHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.renderShell();
  }

  public setOffset(dx: number, dy: number): void {
    this.offsetX = dx;
    this.offsetY = dy;
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public resetPin(): void {
    this.pinnedPos = null;
  }

  public anchorTo(mascotX: number, mascotY: number): void {
    const w = this.el.offsetWidth || 310;
    const h = this.el.offsetHeight || 360;
    let left: number;
    let top: number;
    if (this.pinnedPos) {
      [left, top] = this.pinnedPos;
    } else {
      left = mascotX + this.offsetX;
      if (left < 8) {
        left = mascotX + 140;
      }
      top = mascotY + this.offsetY;
    }
    const maxLeft = Math.max(8, window.innerWidth - w - 8);
    const maxTop = Math.max(8, window.innerHeight - h - 8);
    this.el.style.left = `${Math.max(8, Math.min(left, maxLeft))}px`;
    this.el.style.top = `${Math.max(8, Math.min(top, maxTop))}px`;
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public containsPoint(clientX: number, clientY: number): boolean {
    if (!this.isVisible()) {
      return false;
    }
    const r = this.el.getBoundingClientRect();
    return clientX >= r.left && clientX <= r.right && clientY >= r.top && clientY <= r.bottom;
  }

  public async toggle(): Promise<void> {
    if (this.isVisible()) {
      this.el.classList.add("hidden");
    } else {
      this.el.classList.remove("hidden");
      this.inputEl.focus();
      await this.refreshStatus();
      await this.refreshSkins();
    }
  }

  public setActiveSkin(skinId: string): void {
    if (this.skinSelectEl) {
      this.skinSelectEl.value = skinId;
    }
  }

  public setStateFpsMap(map: Record<string, number>): void {
    this.stateFpsMap = { ...map };
    this.renderSpeedSliders();
  }

  public setAllowWeb(allow: boolean): void {
    if (this.webToggleInput) {
      this.webToggleInput.checked = allow;
    }
  }

  private renderSpeedSliders(): void {
    if (!this.speedsPanelEl) return;
    this.speedsPanelEl.innerHTML = "";
    for (const st of ACTION_STATES) {
      const row = document.createElement("div");
      row.className = "speed-row";
      const label = document.createElement("span");
      label.textContent = st;
      const slider = document.createElement("input");
      slider.type = "range";
      slider.min = "1";
      slider.max = "24";
      const cur = this.stateFpsMap[st] ?? 8;
      slider.value = String(cur);
      const valEl = document.createElement("span");
      valEl.textContent = `${cur} fps`;

      slider.oninput = () => {
        const nextFps = Number(slider.value);
        valEl.textContent = `${nextFps} fps`;
        this.stateFpsMap[st] = nextFps;
        void this.handlers.onSetStateFps(st, nextFps);
      };

      row.appendChild(label);
      row.appendChild(slider);
      row.appendChild(valEl);
      this.speedsPanelEl.appendChild(row);
    }
  }

  public async refreshSkins(): Promise<void> {
    try {
      const skins = await this.handlers.onListSkins();
      const current = this.skinSelectEl.value;
      this.skinSelectEl.innerHTML = "";
      for (const id of skins) {
        const opt = document.createElement("option");
        opt.value = id;
        opt.textContent = id;
        this.skinSelectEl.appendChild(opt);
      }
      if (current && skins.includes(current)) {
        this.skinSelectEl.value = current;
      }
    } catch {
      // Ignore if offline
    }
  }

  public async refreshStatus(): Promise<void> {
    try {
      const status = await this.handlers.onRefreshStatus();
      this.statusEl.title = status.model_name;
      const shortModel = status.model_name
        .replace(/-Instruct.*$/i, "")
        .replace(/\.gguf$/i, "");
      if (status.running && status.healthy) {
        this.statusEl.textContent = `● ${shortModel}`;
      } else if (status.preflight_ok) {
        this.statusEl.textContent = `Idle • ${shortModel}`;
      } else {
        this.statusEl.textContent = "Deterministic";
      }
    } catch {
      this.statusEl.textContent = "Offline";
    }
  }

  private renderShell(): void {
    this.el.innerHTML = "";

    const header = document.createElement("div");
    header.className = "chat-header";
    const title = document.createElement("span");
    title.className = "chat-title";
    title.textContent = "Word Gremlin";
    this.statusEl = document.createElement("span");
    this.statusEl.className = "chat-status";
    this.statusEl.textContent = "Idle";
    const closeBtn = document.createElement("button");
    closeBtn.className = "gremlin-btn";
    closeBtn.textContent = "×";
    closeBtn.onclick = () => {
      this.el.classList.add("hidden");
      this.handlers.onLayoutChange?.();
    };

    header.appendChild(title);
    header.appendChild(this.statusEl);
    header.appendChild(closeBtn);
    this.bindDrag(header, closeBtn);
    this.el.appendChild(header);

    this.logEl = document.createElement("div");
    this.logEl.className = "chat-log";
    this.appendMessage("gremlin", "Copy text for instant deterministic checks, or ask me here (Ctrl+Shift+Space).");
    this.el.appendChild(this.logEl);

    const chips = document.createElement("div");
    chips.className = "chat-chips";
    const inspectChip = document.createElement("button");
    inspectChip.className = "gremlin-btn";
    inspectChip.textContent = "Check Sample";
    inspectChip.onclick = () => this.handlers.onQuickInspect();
    chips.appendChild(inspectChip);

    const unloadChip = document.createElement("button");
    unloadChip.className = "gremlin-btn";
    unloadChip.textContent = "Unload LLM";
    unloadChip.onclick = async () => {
      await this.handlers.onStopSidecar();
      await this.refreshStatus();
    };
    chips.appendChild(unloadChip);

    const quitChip = document.createElement("button");
    quitChip.className = "gremlin-btn";
    quitChip.textContent = "Quit App";
    quitChip.onclick = () => this.handlers.onQuitApp();
    chips.appendChild(quitChip);

    this.skinSelectEl = document.createElement("select");
    this.skinSelectEl.className = "gremlin-select";
    this.skinSelectEl.title = "Switch Gremlin Skin";
    this.skinSelectEl.onchange = async () => {
      await this.handlers.onSelectSkin(this.skinSelectEl.value);
    };
    chips.appendChild(this.skinSelectEl);

    const speedsBtn = document.createElement("button");
    speedsBtn.className = "gremlin-btn";
    speedsBtn.textContent = "⚙ Speeds";
    speedsBtn.onclick = () => {
      this.speedsPanelEl.classList.toggle("hidden");
      this.handlers.onLayoutChange?.();
    };
    chips.appendChild(speedsBtn);

    const webLabel = document.createElement("label");
    webLabel.className = "web-toggle-label";
    webLabel.title = "Allow Wikipedia & Free Dictionary online lookups";
    this.webToggleInput = document.createElement("input");
    this.webToggleInput.type = "checkbox";
    this.webToggleInput.onchange = () => {
      void this.handlers.onToggleAllowWeb(this.webToggleInput.checked);
    };
    const webSpan = document.createElement("span");
    webSpan.textContent = "Web";
    webLabel.appendChild(this.webToggleInput);
    webLabel.appendChild(webSpan);
    chips.appendChild(webLabel);

    this.el.appendChild(chips);

    this.speedsPanelEl = document.createElement("div");
    this.speedsPanelEl.className = "speed-sliders-panel hidden";
    this.renderSpeedSliders();
    this.el.appendChild(this.speedsPanelEl);

    const row = document.createElement("form");
    row.className = "chat-input-row";
    this.inputEl = document.createElement("input");
    this.inputEl.type = "text";
    this.inputEl.placeholder = "Ask Gremlin (local LLM + MCP)...";
    const sendBtn = document.createElement("button");
    sendBtn.className = "gremlin-btn primary";
    sendBtn.type = "submit";
    sendBtn.textContent = "Send";

    row.appendChild(this.inputEl);
    row.appendChild(sendBtn);
    row.onsubmit = async (ev) => {
      ev.preventDefault();
      const text = this.inputEl.value.trim();
      if (!text) return;
      this.inputEl.value = "";
      this.appendMessage("user", text);
      try {
        const reply = await this.handlers.onSend(text);
        this.appendMessage("gremlin", reply.content || "(empty response)");
      } catch (err) {
        this.appendMessage("gremlin", `Error: ${String(err)}`);
      }
      await this.refreshStatus();
    };
    this.el.appendChild(row);
  }

  private bindDrag(handle: HTMLElement, closeBtn: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;

    handle.addEventListener("mousedown", (ev: MouseEvent) => {
      if (ev.target === closeBtn) return;
      ev.preventDefault();
      this.dragging = true;
      const rect = this.el.getBoundingClientRect();
      startX = ev.clientX;
      startY = ev.clientY;
      origLeft = rect.left;
      origTop = rect.top;
      this.handlers.onLayoutChange?.();
    });

    window.addEventListener("mousemove", (ev: MouseEvent) => {
      if (!this.dragging) return;
      const w = this.el.offsetWidth || 310;
      const h = this.el.offsetHeight || 360;
      const nextLeft = Math.max(8, Math.min(origLeft + (ev.clientX - startX), window.innerWidth - w - 8));
      const nextTop = Math.max(8, Math.min(origTop + (ev.clientY - startY), window.innerHeight - h - 8));
      this.pinnedPos = [nextLeft, nextTop];
      this.el.style.left = `${nextLeft}px`;
      this.el.style.top = `${nextTop}px`;
      this.handlers.onLayoutChange?.();
    });

    window.addEventListener("mouseup", () => {
      if (!this.dragging) return;
      this.dragging = false;
      this.handlers.onLayoutChange?.();
    });
  }

  private appendMessage(role: "user" | "gremlin", text: string): void {
    const div = document.createElement("div");
    div.className = `chat-msg ${role}`;
    div.textContent = text;
    this.logEl.appendChild(div);
    this.logEl.scrollTop = this.logEl.scrollHeight;
  }
}
