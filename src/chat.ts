import type { ChatReply, SidecarStatus } from "./types";

export interface ChatHandlers {
  onSend: (prompt: string) => Promise<ChatReply>;
  onRefreshStatus: () => Promise<SidecarStatus>;
  onQuickInspect: () => Promise<void>;
  onStopSidecar: () => Promise<void>;
  onQuitApp: () => Promise<void>;
}

export class ChatDrawer {
  private el: HTMLElement;
  private handlers: ChatHandlers;
  private statusEl!: HTMLElement;
  private logEl!: HTMLElement;
  private inputEl!: HTMLInputElement;
  private offsetX = -300;
  private offsetY = -380;

  constructor(el: HTMLElement, handlers: ChatHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.renderShell();
  }

  public setOffset(dx: number, dy: number): void {
    this.offsetX = dx;
    this.offsetY = dy;
  }

  public anchorTo(mascotX: number, mascotY: number): void {
    const left = Math.max(8, Math.min(mascotX + this.offsetX, window.innerWidth - 320));
    const top = Math.max(8, Math.min(mascotY + this.offsetY, window.innerHeight - 370));
    this.el.style.left = `${left}px`;
    this.el.style.top = `${top}px`;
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
    }
  }

  public async refreshStatus(): Promise<void> {
    try {
      const status = await this.handlers.onRefreshStatus();
      if (status.running && status.healthy) {
        this.statusEl.textContent = `Ready • ${status.model_name}`;
      } else if (status.preflight_ok) {
        this.statusEl.textContent = "Idle / Unloaded (<65MB)";
      } else {
        this.statusEl.textContent = "Deterministic-Only";
      }
    } catch {
      this.statusEl.textContent = "Offline";
    }
  }

  private renderShell(): void {
    this.el.innerHTML = "";

    const header = document.createElement("div");
    header.className = "chat-header";
    const title = document.createElement("strong");
    title.textContent = "Word Gremlin Chat";
    this.statusEl = document.createElement("span");
    this.statusEl.className = "chat-status";
    this.statusEl.textContent = "Idle / Unloaded";
    const closeBtn = document.createElement("button");
    closeBtn.className = "gremlin-btn";
    closeBtn.textContent = "×";
    closeBtn.onclick = () => this.el.classList.add("hidden");

    header.appendChild(title);
    header.appendChild(this.statusEl);
    header.appendChild(closeBtn);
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

    this.el.appendChild(chips);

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

  private appendMessage(role: "user" | "gremlin", text: string): void {
    const div = document.createElement("div");
    div.className = `chat-msg ${role}`;
    div.textContent = text;
    this.logEl.appendChild(div);
    this.logEl.scrollTop = this.logEl.scrollHeight;
  }
}
