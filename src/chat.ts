import type { ChatReply, SidecarStatus, ToolCallRecord } from "./types";

export interface ChatHandlers {
  onSend: (prompt: string) => Promise<ChatReply>;
  onRefreshStatus: () => Promise<SidecarStatus>;
  onToggleConfig: () => Promise<void>;
  onSpeak?: (text: string, sourceId?: string) => Promise<void>;
  shouldAutoSpeak?: () => boolean;
  onLayoutChange?: () => void;
  onPositionCommit?: (x: number, y: number) => void;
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
  private msgSeq = 0;
  private activeSpeakId: string | null = null;
  private speakButtons = new Map<string, HTMLButtonElement>();

  constructor(el: HTMLElement, handlers: ChatHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.renderShell();
  }

  public setActiveSpeakId(id: string | null): void {
    this.activeSpeakId = id;
    for (const [msgId, btn] of this.speakButtons.entries()) {
      const isPlaying = id === msgId;
      btn.textContent = isPlaying ? "⏹ Stop" : "🔊 Speak";
      btn.title = isPlaying
        ? "Click to stop speaking"
        : "Speak aloud via local Pocket TTS (18M)";
    }
  }

  public setOffset(dx: number, dy: number): void {
    this.offsetX = dx;
    this.offsetY = dy;
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public setPosition(x: number, y: number): void {
    const maxLeft = Math.max(8, window.innerWidth - 80);
    const maxTop = Math.max(8, window.innerHeight - 60);
    const clampedLeft = Math.max(8, Math.min(Math.round(x), maxLeft));
    const clampedTop = Math.max(8, Math.min(Math.round(y), maxTop));
    this.pinnedPos = [clampedLeft, clampedTop];
    this.el.style.left = `${clampedLeft}px`;
    this.el.style.top = `${clampedTop}px`;
  }

  public anchorTo(mascotX: number, mascotY: number): void {
    if (this.pinnedPos) {
      const maxLeft = Math.max(8, window.innerWidth - 80);
      const maxTop = Math.max(8, window.innerHeight - 60);
      const clampedLeft = Math.max(8, Math.min(this.pinnedPos[0], maxLeft));
      const clampedTop = Math.max(8, Math.min(this.pinnedPos[1], maxTop));
      this.el.style.left = `${clampedLeft}px`;
      this.el.style.top = `${clampedTop}px`;
      return;
    }
    if (!this.isVisible()) {
      return;
    }

    const w = this.el.offsetWidth || 340;
    const h = this.el.offsetHeight || 360;
    let left = mascotX + this.offsetX;
    if (left < 8) {
      left = mascotX + 140;
    }
    const top = mascotY + this.offsetY;
    const maxLeft = Math.max(8, window.innerWidth - w - 8);
    const maxTop = Math.max(8, window.innerHeight - h - 8);
    const clampedLeft = Math.max(8, Math.min(left, maxLeft));
    const clampedTop = Math.max(8, Math.min(top, maxTop));
    this.pinnedPos = [clampedLeft, clampedTop];
    this.el.style.left = `${clampedLeft}px`;
    this.el.style.top = `${clampedTop}px`;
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
    this.inputEl.placeholder = "Ask Gremlin...";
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
        const replyText = reply.content || "(empty response)";
        const msgId = this.appendMessage("gremlin", replyText, reply.tool_calls);
        if (this.shouldAutoSpeakReply(reply)) {
          void this.handlers.onSpeak?.(reply.content, msgId);
        }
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
      if (this.pinnedPos) {
        this.handlers.onPositionCommit?.(Math.round(this.pinnedPos[0]), Math.round(this.pinnedPos[1]));
      }
      this.handlers.onLayoutChange?.();
    });
  }

  private appendMessage(
    role: "user" | "gremlin",
    text: string,
    toolCalls?: ToolCallRecord[],
  ): string {
    const msgId = `chat-${++this.msgSeq}`;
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
    body.className = "chat-msg-body";
    if (role === "gremlin") {
      body.appendChild(renderMarkdown(text));
    } else {
      body.textContent = text;
    }
    div.appendChild(body);
    if (role === "gremlin" && this.handlers.onSpeak && text.trim()) {
      const speakBtn = document.createElement("button");
      speakBtn.className = "gremlin-btn";
      speakBtn.style.marginTop = "4px";
      speakBtn.style.padding = "1px 6px";
      speakBtn.style.fontSize = "10px";
      const isPlaying = this.activeSpeakId === msgId;
      speakBtn.textContent = isPlaying ? "⏹ Stop" : "🔊 Speak";
      speakBtn.title = isPlaying
        ? "Click to stop speaking"
        : "Speak aloud via local Pocket TTS (18M)";
      speakBtn.onclick = () => {
        void this.handlers.onSpeak!(text, msgId);
      };
      this.speakButtons.set(msgId, speakBtn);
      div.appendChild(speakBtn);
    }
    this.logEl.appendChild(div);
    this.logEl.scrollTop = this.logEl.scrollHeight;
    return msgId;
  }

  private shouldAutoSpeakReply(reply: ChatReply): boolean {
    if (!this.handlers.shouldAutoSpeak?.()) return false;
    const trimmed = reply.content?.trim() ?? "";
    if (!trimmed) return false;
    if (/^(error|alert|failed|warning)\b\s*[:!]/i.test(trimmed)) return false;
    return true;
  }
}

function escapeHtml(raw: string): string {
  return raw
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function renderInlineMarkdown(raw: string): string {
  const escaped = escapeHtml(raw);
  const codeSpans: string[] = [];
  let withCode = escaped.replace(/`([^`\n]+)`/g, (_m, code: string) => {
    const idx = codeSpans.length;
    codeSpans.push(`<code class="chat-md-code">${code}</code>`);
    return `\u0000CODE${idx}\u0000`;
  });

  withCode = withCode.replace(
    /\[([^\]\n]+)\]\((https?:\/\/[^\s)]+)\)/g,
    (_m, label: string, url: string) =>
      `<a class="chat-md-link" href="${url}" target="_blank" rel="noopener noreferrer">${label}</a>`,
  );
  withCode = withCode.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  withCode = withCode.replace(/__([^_\n]+)__/g, "<strong>$1</strong>");
  withCode = withCode.replace(/(^|[^*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");

  return withCode.replace(/\u0000CODE(\d+)\u0000/g, (_m, idx: string) => codeSpans[Number(idx)] ?? "");
}

function renderMarkdown(text: string): DocumentFragment {
  const frag = document.createDocumentFragment();
  const segments = text.split(/```/);

  for (let segIdx = 0; segIdx < segments.length; segIdx++) {
    const seg = segments[segIdx];
    if (segIdx % 2 === 1) {
      const firstNl = seg.indexOf("\n");
      const codeBody = firstNl >= 0 ? seg.slice(firstNl + 1) : seg;
      const pre = document.createElement("pre");
      pre.className = "chat-md-pre";
      const code = document.createElement("code");
      code.textContent = codeBody.replace(/\n$/, "");
      pre.appendChild(code);
      frag.appendChild(pre);
      continue;
    }

    const lines = seg.split(/\r?\n/);
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      const trimmed = line.trim();
      if (!trimmed) {
        i++;
        continue;
      }

      const heading = trimmed.match(/^(#{1,3})\s+(.+)$/);
      if (heading) {
        const h = document.createElement("div");
        h.className = "chat-md-h";
        h.innerHTML = renderInlineMarkdown(heading[2]);
        frag.appendChild(h);
        i++;
        continue;
      }

      if (/^[-*]\s+/.test(trimmed)) {
        const ul = document.createElement("ul");
        ul.className = "chat-md-list";
        while (i < lines.length && /^[-*]\s+/.test(lines[i].trim())) {
          const li = document.createElement("li");
          li.innerHTML = renderInlineMarkdown(lines[i].trim().replace(/^[-*]\s+/, ""));
          ul.appendChild(li);
          i++;
        }
        frag.appendChild(ul);
        continue;
      }

      if (/^\d+\.\s+/.test(trimmed)) {
        const ol = document.createElement("ol");
        ol.className = "chat-md-list";
        while (i < lines.length && /^\d+\.\s+/.test(lines[i].trim())) {
          const li = document.createElement("li");
          li.innerHTML = renderInlineMarkdown(lines[i].trim().replace(/^\d+\.\s+/, ""));
          ol.appendChild(li);
          i++;
        }
        frag.appendChild(ol);
        continue;
      }

      const paraLines: string[] = [];
      while (
        i < lines.length &&
        lines[i].trim() !== "" &&
        !/^(#{1,3})\s+/.test(lines[i].trim()) &&
        !/^[-*]\s+/.test(lines[i].trim()) &&
        !/^\d+\.\s+/.test(lines[i].trim())
      ) {
        paraLines.push(lines[i].trim());
        i++;
      }
      const p = document.createElement("p");
      p.className = "chat-md-p";
      p.innerHTML = paraLines.map((l) => renderInlineMarkdown(l)).join("<br>");
      frag.appendChild(p);
    }
  }

  return frag;
}
