import type { ChatReply, SidecarStatus, ToolCallRecord } from "./types";

export interface ChatHandlers {
  onSend: (prompt: string) => Promise<ChatReply>;
  onRefreshStatus: () => Promise<SidecarStatus>;
  onToggleConfig: () => Promise<void>;
  onLayoutChange?: () => void;
}

export class ChatDrawer {
  private el: HTMLElement;
  private handlers: ChatHandlers;
  private statusEl!: HTMLElement;
  private logEl!: HTMLElement;
  private inputEl!: HTMLInputElement;
  private offsetX = -350;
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

  public anchorTo(mascotX: number, mascotY: number): void {
    const w = this.el.offsetWidth || 340;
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

  public async toggle(): Promise<void> {
    if (this.isVisible()) {
      this.el.classList.add("hidden");
    } else {
      this.el.classList.remove("hidden");
      this.inputEl.focus();
      await this.refreshStatus();
    }
  }

  public async open(): Promise<void> {
    if (!this.isVisible()) {
      this.el.classList.remove("hidden");
      this.inputEl.focus();
      await this.refreshStatus();
    }
  }

  public appendSystemNotice(text: string): void {
    this.appendMessage("gremlin", text);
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

    const headerBtns = document.createElement("div");
    headerBtns.style.display = "flex";
    headerBtns.style.gap = "4px";

    const cfgBtn = document.createElement("button");
    cfgBtn.className = "gremlin-btn";
    cfgBtn.textContent = "⚙";
    cfgBtn.title = "Open Settings & Action Speeds";
    cfgBtn.onclick = () => void this.handlers.onToggleConfig();

    const closeBtn = document.createElement("button");
    closeBtn.className = "gremlin-btn";
    closeBtn.textContent = "×";
    closeBtn.onclick = () => {
      this.el.classList.add("hidden");
      this.handlers.onLayoutChange?.();
    };

    headerBtns.appendChild(cfgBtn);
    headerBtns.appendChild(closeBtn);

    header.appendChild(title);
    header.appendChild(this.statusEl);
    header.appendChild(headerBtns);
    this.bindDrag(header, headerBtns);
    this.el.appendChild(header);

    this.logEl = document.createElement("div");
    this.logEl.className = "chat-log";
    this.appendMessage(
      "gremlin",
      "Copy text for instant deterministic checks, or ask me here (Ctrl+Shift+Space).",
    );
    this.el.appendChild(this.logEl);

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
        this.appendMessage("gremlin", reply.content || "(empty response)", reply.tool_calls);
      } catch (err) {
        this.appendMessage("gremlin", `Error: ${String(err)}`);
      }
      await this.refreshStatus();
    };
    this.el.appendChild(row);
  }

  private bindDrag(handle: HTMLElement, skipEl: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;

    handle.addEventListener("mousedown", (ev: MouseEvent) => {
      if (skipEl.contains(ev.target as Node) || ev.button !== 0) return;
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
      const w = this.el.offsetWidth || 340;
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

  private appendMessage(
    role: "user" | "gremlin",
    text: string,
    toolCalls?: ToolCallRecord[],
  ): void {
    const div = document.createElement("div");
    div.className = `chat-msg ${role}`;
    if (toolCalls && toolCalls.length > 0) {
      for (const tc of toolCalls) {
        const trace = document.createElement("div");
        trace.className = "chat-tool-trace";
        trace.textContent = `🔧 ${tc.tool_name}(${JSON.stringify(tc.arguments)}) • ${tc.elapsed_ms}ms • ${tc.ok ? "OK" : "ERR"}`;
        const detail = document.createElement("div");
        detail.className = "chat-tool-detail hidden";
        detail.textContent = `source: ${tc.source}\noutput: ${tc.output_preview}`;
        trace.onclick = () => detail.classList.toggle("hidden");
        trace.appendChild(detail);
        div.appendChild(trace);
      }
    }
    const body = document.createElement("div");
    body.textContent = text;
    div.appendChild(body);
    this.logEl.appendChild(div);
    this.logEl.scrollTop = this.logEl.scrollHeight;
  }
}
