import type MarkdownIt from "markdown-it-ts";
import { RadioDeck } from "./chat/radio_deck";
import { formatStaleAge, parseWeatherBadgeDetails, WeatherHood } from "./chat/weather_hood";
import { Icons } from "./icons";
import { fireAndLog, logIpcError } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import type {
  ChatReply,
  ExternalBadge,
  RadioPlayerState,
  SidecarStatus,
  ToolCallRecord,
  TtsStatus,
} from "./types";

export interface ChatHandlers {
  onSend: (prompt: string) => Promise<ChatReply>;
  onRefreshStatus: () => Promise<SidecarStatus>;
  onToggleConfig: () => Promise<void>;
  onQuitApp?: () => Promise<void>;
  onRadioControl?: (action: string, value?: string) => Promise<void> | void;
  onToggleContext?: (enabled: boolean) => Promise<void> | void;
  onClearHistory?: () => Promise<void> | void;
  onDeleteMessage?: (role: "user" | "gremlin", text: string) => Promise<void> | void;
  onSpeak?: (text: string, sourceId?: string) => Promise<void>;
  onStopSpeak?: () => void;
  shouldAutoSpeak?: () => boolean;
  onLayoutChange?: () => void;
  onSnapPreview?: (rawX: number, rawY: number) => { x: number; y: number } | null;
  onDragDelta?: (dx: number, dy: number, detach: boolean) => void;
  onPositionCommit?: (x: number, y: number) => void;
}

export class ChatDrawer {
  private el: HTMLElement;
  private handlers: ChatHandlers;
  private marqueeEl!: HTMLElement;
  private marqueeTrackEl!: HTMLElement;
  private marqueeBadges: Array<{
    kind?: "weather" | "loading" | "error" | "tts" | "default";
    iconKey?: string;
    text: string;
    title: string;
    stale?: boolean;
  }> = [];
  private radioDeck!: RadioDeck;
  private weatherHood!: WeatherHood;
  private llmBadgeText = "Idle";
  private llmBadgeTitle = "";
  private ttsStatus: TtsStatus | null = null;
  private ttsLoading = false;
  private contextEnabled = true;
  private logEl!: HTMLElement;
  private inputEl!: HTMLInputElement;
  private headerStopBtn!: HTMLButtonElement;
  private radioHeaderBtn!: HTMLButtonElement;
  private weatherAddedHeight = 0;
  private weatherShiftedUp = 0;
  private radioAddedHeight = 0;
  private offsetX = -350;
  private offsetY = -380;
  private pinnedPos: [number, number] | null = null;
  private dragging = false;
  private msgSeq = 0;
  private activeSpeakId: string | null = null;
  private speakButtons = new Map<string, HTMLButtonElement>();
  private readonly bag = new DisposableBag();

  constructor(el: HTMLElement, handlers: ChatHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.renderShell();
  }

  public dispose(): void {
    this.bag.dispose();
  }

  public setActiveSpeakId(id: string | null): void {
    this.activeSpeakId = id;
    this.headerStopBtn.classList.toggle("hidden", id === null);
    for (const [msgId, btn] of this.speakButtons.entries()) {
      const isPlaying = id === msgId;
      btn.innerHTML = "";
      btn.appendChild(isPlaying ? Icons.stop(9) : Icons.volume(11));
      btn.appendChild(document.createTextNode(isPlaying ? " Stop" : " Speak"));
      btn.title = isPlaying ? "Click to stop speaking" : "Speak aloud via local Pocket TTS";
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

    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 340;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 360;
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

  public isRadioPlaying(): boolean {
    return this.radioDeck.isPlaying();
  }

  public async toggle(): Promise<void> {
    if (this.isVisible()) {
      this.el.classList.add("hidden");
    } else {
      this.el.classList.remove("hidden");
      this.syncExpansionGeometry();
      this.inputEl.focus();
      await this.refreshStatus();
    }
  }

  public async open(): Promise<void> {
    if (!this.isVisible()) {
      this.el.classList.remove("hidden");
      this.syncExpansionGeometry();
      this.inputEl.focus();
      await this.refreshStatus();
    }
  }

  public appendSystemNotice(text: string): void {
    this.appendMessage("gremlin", text);
  }

  public clearChat(): void {
    if (this.activeSpeakId !== null) {
      this.handlers.onStopSpeak?.();
    }
    this.speakButtons.clear();
    this.logEl.innerHTML = "";
    this.appendMessage(
      "gremlin",
      "Started a new chat. Copy text for instant deterministic checks, or ask me here (Ctrl+Shift+Space).",
    );
    void this.handlers.onClearHistory?.();
  }

  public setTtsStatus(status: TtsStatus): void {
    this.ttsStatus = status;
    this.renderHeaderBadges();
  }

  public setTtsLoading(loading: boolean): void {
    this.ttsLoading = loading;
    this.renderHeaderBadges();
  }

  public setRadioState(state: RadioPlayerState, notifyLayout = true): void {
    this.radioDeck.setState(state, notifyLayout);
  }

  public setRadioSquelched(squelched: boolean): void {
    this.radioDeck.setSquelched(squelched);
  }

  public setExternalBadges(badges: ExternalBadge[]): void {
    const nextWeather = badges.find((b) => b.id === "weather" && b.active) ?? null;
    this.weatherHood.setBadge(nextWeather);
    this.renderHeaderBadges();
  }

  private measureAttachedDelta(el: HTMLElement): number {
    const rectH = el.getBoundingClientRect().height;
    if (rectH <= 0) {
      return 0;
    }
    const cs = window.getComputedStyle(el);
    const parentCs = window.getComputedStyle(this.el);
    const parsedTop = Number.parseFloat(cs.marginTop);
    const marginTop = Number.isFinite(parsedTop) ? parsedTop : 0;
    const parsedBottom = Number.parseFloat(cs.marginBottom);
    const marginBottom = Number.isFinite(parsedBottom) ? parsedBottom : 0;
    const rowGap = Number.parseFloat(parentCs.rowGap);
    const gap = Number.isFinite(rowGap) ? rowGap : 8;
    return Math.ceil(rectH + marginTop + marginBottom + gap);
  }

  private syncExpansionGeometry(): void {
    if (this.el.classList.contains("hidden")) {
      return;
    }
    const rect = this.el.getBoundingClientRect();
    if (rect.height <= 0) {
      return;
    }
    const coreHeight = Math.max(140, rect.height - this.weatherAddedHeight - this.radioAddedHeight);
    const coreTop = rect.top + this.weatherShiftedUp;

    const rawWeatherDelta = this.weatherHood?.isVisible()
      ? this.measureAttachedDelta(this.weatherHood.el)
      : 0;
    const rawRadioDelta = this.radioDeck?.isVisible()
      ? this.measureAttachedDelta(this.radioDeck.el)
      : 0;

    const maxAllowedH = Math.max(140, window.innerHeight - 16);
    const roundedCore = Math.round(coreHeight);
    const nextTotalHeight = Math.min(
      maxAllowedH,
      Math.round(coreHeight + rawWeatherDelta + rawRadioDelta),
    );
    const nextRadioAdded = Math.min(rawRadioDelta, Math.max(0, nextTotalHeight - roundedCore));
    const nextWeatherAdded = Math.min(
      rawWeatherDelta,
      Math.max(0, nextTotalHeight - roundedCore - nextRadioAdded),
    );
    const nextWeatherShift =
      nextWeatherAdded > 0 ? Math.min(nextWeatherAdded, Math.max(0, Math.floor(coreTop - 8))) : 0;

    if (
      nextWeatherAdded !== this.weatherAddedHeight ||
      nextRadioAdded !== this.radioAddedHeight ||
      nextWeatherShift !== this.weatherShiftedUp
    ) {
      this.el.style.height = `${nextTotalHeight}px`;
      this.el.style.marginTop = nextWeatherShift > 0 ? `${-nextWeatherShift}px` : "";
      this.weatherAddedHeight = nextWeatherAdded;
      this.radioAddedHeight = nextRadioAdded;
      this.weatherShiftedUp = nextWeatherShift;
    }
  }

  private buildTtsBadge(): {
    kind: "loading" | "error" | "tts";
    text: string;
    title: string;
  } | null {
    if (this.ttsLoading) {
      return { kind: "loading", text: "Loading TTS...", title: "Loading Pocket TTS" };
    }
    if (this.ttsStatus?.enabled !== true) {
      return null;
    }
    if (
      this.ttsStatus.error !== null &&
      this.ttsStatus.error !== undefined &&
      this.ttsStatus.error !== ""
    ) {
      return { kind: "error", text: "TTS Error", title: this.ttsStatus.error };
    }
    const rawVoice =
      this.ttsStatus.effective_voice !== ""
        ? this.ttsStatus.effective_voice
        : this.ttsStatus.voice !== ""
          ? this.ttsStatus.voice
          : "default";
    const lowerVoice = rawVoice.toLowerCase();
    const voiceName = lowerVoice.endsWith(":hq")
      ? `${rawVoice.slice(0, -3)} (HQ)`
      : lowerVoice.endsWith(":lt")
        ? `${rawVoice.slice(0, -3)} (LT)`
        : rawVoice;
    const rawModel = this.ttsStatus.model?.trim() ?? "";
    const trimmedModel =
      rawModel !== ""
        ? (rawModel
            .split(/[\\/]/)
            .pop()
            ?.replace(/^kyutai[-_]?/i, "") ?? "")
        : "";
    const shortModel = trimmedModel !== "" ? trimmedModel : "TTS";
    return {
      kind: "tts",
      text: `${voiceName} • ${shortModel}`,
      title: `Voice: ${voiceName} (${rawModel !== "" ? rawModel : "Pocket TTS"})`,
    };
  }

  private buildWeatherBadge(): {
    kind: "weather";
    iconKey: string;
    text: string;
    title: string;
    stale: boolean;
  } | null {
    const weatherBadge = this.weatherHood?.getBadge() ?? null;
    if (weatherBadge?.active !== true) {
      return null;
    }
    const details = parseWeatherBadgeDetails(weatherBadge.details);
    const stale = Boolean(details?.stale);
    const ageSuffix =
      stale && details?.fetched_at_unix_s !== undefined && details.fetched_at_unix_s > 0
        ? ` (stale · ${formatStaleAge(details.fetched_at_unix_s)})`
        : "";
    const iconKey =
      weatherBadge.icon !== ""
        ? weatherBadge.icon
        : details?.symbol_code !== undefined && details.symbol_code !== ""
          ? details.symbol_code
          : "thermometer";
    return {
      kind: "weather",
      iconKey,
      text: `${weatherBadge.text}${ageSuffix}`,
      title: weatherBadge.tooltip !== "" ? weatherBadge.tooltip : weatherBadge.text,
      stale,
    };
  }

  private createBadgePill(b: {
    kind?: "weather" | "loading" | "error" | "tts" | "default";
    iconKey?: string;
    text: string;
    title: string;
    stale?: boolean;
  }): HTMLSpanElement {
    const pill = document.createElement("span");
    pill.className = b.kind === "weather" ? "chat-status chat-status-weather" : "chat-status";
    if (b.stale === true) {
      pill.classList.add("stale");
    }
    pill.title = b.title;
    if (b.kind === "weather") {
      const iconKey = b.iconKey !== undefined && b.iconKey !== "" ? b.iconKey : "thermometer";
      pill.appendChild(Icons.weather(iconKey, 12));
      const label = document.createElement("span");
      label.textContent = b.text;
      pill.appendChild(label);
      pill.addEventListener("mouseenter", () => this.weatherHood.show());
      pill.addEventListener("mouseleave", () => this.weatherHood.scheduleHide());
      return pill;
    }
    if (b.kind === "loading") {
      pill.appendChild(Icons.hourglass(10));
    } else if (b.kind === "error") {
      pill.appendChild(Icons.alertTriangle(10));
    } else if (b.kind === "tts") {
      pill.appendChild(Icons.volume(10));
    }
    pill.appendChild(document.createTextNode(b.text));
    return pill;
  }

  private renderHeaderBadges(): void {
    const badges: Array<{
      kind?: "weather" | "loading" | "error" | "tts" | "default";
      iconKey?: string;
      text: string;
      title: string;
      stale?: boolean;
    }> = [
      {
        kind: "default",
        text: this.llmBadgeText,
        title: this.llmBadgeTitle !== "" ? this.llmBadgeTitle : this.llmBadgeText,
      },
    ];
    const ttsBadge = this.buildTtsBadge();
    if (ttsBadge) {
      badges.push(ttsBadge);
    }
    const weatherBadge = this.buildWeatherBadge();
    if (weatherBadge) {
      badges.push(weatherBadge);
    }
    const unchanged =
      badges.length === this.marqueeBadges.length &&
      badges.every((b, idx) => {
        const prev = this.marqueeBadges[idx];
        return (
          prev !== undefined &&
          b.kind === prev.kind &&
          b.iconKey === prev.iconKey &&
          b.text === prev.text &&
          b.title === prev.title &&
          b.stale === prev.stale
        );
      });
    if (unchanged) {
      return;
    }
    this.marqueeBadges = badges;
    this.marqueeTrackEl.innerHTML = "";
    for (const b of badges) {
      this.marqueeTrackEl.appendChild(this.createBadgePill(b));
    }
  }

  public async refreshStatus(): Promise<void> {
    try {
      const status = await this.handlers.onRefreshStatus();
      this.llmBadgeTitle = status.model_name;
      const shortModel = status.model_name.replace(/-Instruct.*$/i, "").replace(/\.gguf$/i, "");
      if (status.running && status.healthy) {
        this.llmBadgeText = `● ${shortModel}`;
      } else if (status.preflight_ok) {
        this.llmBadgeText = `Idle • ${shortModel}`;
      } else {
        this.llmBadgeText = "Deterministic";
      }
    } catch {
      this.llmBadgeText = "Offline";
      this.llmBadgeTitle = "Offline";
    }
    this.renderHeaderBadges();
  }

  private renderShell(): void {
    this.el.innerHTML = "";

    const header = document.createElement("div");
    header.className = "chat-header";

    const exitBtn = document.createElement("button");
    exitBtn.className = "gremlin-btn chat-exit-btn chat-header-icon-btn";
    exitBtn.type = "button";
    exitBtn.appendChild(Icons.power());
    exitBtn.title = "Exit Word Gremlin";
    exitBtn.setAttribute("aria-label", "Exit Word Gremlin");
    exitBtn.onclick = () => void this.handlers.onQuitApp?.();

    const title = document.createElement("span");
    title.className = "chat-title";
    title.textContent = "Word Gremlin";

    this.marqueeEl = document.createElement("div");
    this.marqueeEl.className = "chat-badge-marquee";
    this.marqueeEl.title = "Active models (click to pause/resume)";
    this.marqueeEl.onclick = () => this.marqueeEl.classList.toggle("paused");

    this.marqueeTrackEl = document.createElement("div");
    this.marqueeTrackEl.className = "chat-badge-track";
    this.marqueeEl.appendChild(this.marqueeTrackEl);

    const headerBtns = document.createElement("div");
    headerBtns.style.display = "flex";
    headerBtns.style.gap = "4px";
    headerBtns.style.flexShrink = "0";

    this.headerStopBtn = document.createElement("button");
    this.headerStopBtn.className = "gremlin-btn chat-header-stop-btn hidden";
    this.headerStopBtn.type = "button";
    this.headerStopBtn.appendChild(Icons.stop(10));
    this.headerStopBtn.appendChild(document.createTextNode(" Stop"));
    this.headerStopBtn.title = "Stop speaking";
    this.headerStopBtn.onclick = () => this.handlers.onStopSpeak?.();

    this.radioHeaderBtn = document.createElement("button");
    this.radioHeaderBtn.className = "gremlin-btn chat-header-icon-btn";
    this.radioHeaderBtn.type = "button";
    this.radioHeaderBtn.appendChild(Icons.music());
    this.radioHeaderBtn.title = "Open Pandora Radio Player";
    this.radioHeaderBtn.onclick = () => {
      const act = this.radioDeck.isActive() ? "toggle" : "open";
      void this.handlers.onRadioControl?.(act);
    };

    const ctxBtn = document.createElement("button");
    ctxBtn.className = "gremlin-btn primary chat-header-icon-btn";
    ctxBtn.type = "button";
    ctxBtn.appendChild(Icons.brain());
    ctxBtn.title = "Chat Memory ON (click to toggle multi-turn context)";
    ctxBtn.onclick = () => {
      this.contextEnabled = !this.contextEnabled;
      ctxBtn.classList.toggle("primary", this.contextEnabled);
      ctxBtn.title = this.contextEnabled
        ? "Chat Memory ON (click to toggle multi-turn context)"
        : "Chat Memory OFF (single-turn mode; click to enable)";
      void this.handlers.onToggleContext?.(this.contextEnabled);
    };

    const cfgBtn = document.createElement("button");
    cfgBtn.className = "gremlin-btn chat-header-icon-btn";
    cfgBtn.type = "button";
    cfgBtn.appendChild(Icons.gear());
    cfgBtn.title = "Open Settings & Action Speeds";
    cfgBtn.onclick = () => void this.handlers.onToggleConfig();

    const hideBtn = document.createElement("button");
    hideBtn.className = "gremlin-btn chat-header-icon-btn";
    hideBtn.type = "button";
    hideBtn.appendChild(Icons.eye());
    hideBtn.title = "Hide Chat Window";
    hideBtn.setAttribute("aria-label", "Hide Chat Window");
    hideBtn.onclick = () => {
      this.el.classList.add("hidden");
      this.handlers.onLayoutChange?.();
    };

    const clearBtn = document.createElement("button");
    clearBtn.className = "gremlin-btn chat-header-icon-btn";
    clearBtn.type = "button";
    clearBtn.appendChild(Icons.trash());
    clearBtn.title = "New Chat (clear chat history)";
    clearBtn.setAttribute("aria-label", "New Chat");
    clearBtn.onclick = () => this.clearChat();

    this.weatherHood = new WeatherHood((visible, changed) => {
      this.syncExpansionGeometry();
      this.marqueeEl?.classList.toggle("weather-hover-paused", visible);
      if (changed) {
        this.handlers.onLayoutChange?.();
      }
    });

    this.radioDeck = new RadioDeck({
      ...(this.handlers.onRadioControl !== undefined
        ? { onControl: this.handlers.onRadioControl }
        : {}),
      onStateChange: (active, notifyLayout) => {
        this.radioHeaderBtn.classList.toggle("primary", active);
        this.radioHeaderBtn.title = active
          ? "Pandora Radio Active (click to pause/play)"
          : "Launch Pandora Radio Player";
        this.syncExpansionGeometry();
        if (notifyLayout) {
          this.handlers.onLayoutChange?.();
        }
      },
    });

    headerBtns.appendChild(this.headerStopBtn);
    headerBtns.appendChild(this.radioHeaderBtn);
    headerBtns.appendChild(ctxBtn);
    headerBtns.appendChild(clearBtn);
    headerBtns.appendChild(cfgBtn);
    headerBtns.appendChild(hideBtn);

    header.appendChild(exitBtn);
    header.appendChild(title);
    header.appendChild(headerBtns);
    this.renderHeaderBadges();
    this.bindDrag(header, headerBtns);
    this.el.appendChild(this.weatherHood.el);
    this.el.appendChild(header);
    this.el.appendChild(this.marqueeEl);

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
      if (text === "") {
        return;
      }
      this.inputEl.value = "";
      this.appendMessage("user", text);
      try {
        const reply = await this.handlers.onSend(text);
        const replyText = reply.content !== "" ? reply.content : "(empty response)";
        const speakText = reply.tts_content ?? reply.content;
        const msgId = this.appendMessage("gremlin", replyText, reply.tool_calls, speakText);
        if (this.shouldAutoSpeakReply(reply)) {
          void this.handlers.onSpeak?.(speakText, msgId);
        }
      } catch (err) {
        this.appendMessage("gremlin", `Error: ${String(err)}`);
      }
      await this.refreshStatus();
    };
    this.el.appendChild(row);
    this.el.appendChild(this.radioDeck.el);
  }

  private bindDrag(handle: HTMLElement, skipEl: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;
    let dragDetach = false;

    handle.addEventListener("mousedown", (ev: MouseEvent) => {
      const targetEl = ev.target instanceof HTMLElement ? ev.target : null;
      const targetNode = ev.target instanceof Node ? ev.target : null;
      if (
        (targetNode !== null && skipEl.contains(targetNode)) ||
        targetEl?.closest("button, .chat-badge-marquee") ||
        ev.button !== 0
      ) {
        return;
      }
      ev.preventDefault();
      this.dragging = true;
      dragDetach = ev.altKey;
      const rect = this.el.getBoundingClientRect();
      startX = ev.clientX;
      startY = ev.clientY;
      origLeft = rect.left;
      origTop = rect.top + this.weatherShiftedUp;
      this.handlers.onLayoutChange?.();
    });

    this.bag.listen(window, "mousemove", (rawEv) => {
      if (!(rawEv instanceof MouseEvent)) {
        return;
      }
      const ev = rawEv;
      if (!this.dragging) {
        return;
      }
      const { w, h } = this.currentPanelSize();
      const [prevLeft, prevTop] = this.pinnedPos ?? [origLeft, origTop];
      let nextLeft = Math.round(
        Math.max(8, Math.min(origLeft + (ev.clientX - startX), window.innerWidth - w - 8)),
      );
      let nextTop = Math.round(
        Math.max(8, Math.min(origTop + (ev.clientY - startY), window.innerHeight - h - 8)),
      );
      const snapped = this.handlers.onSnapPreview?.(nextLeft, nextTop);
      if (snapped) {
        nextLeft = Math.round(snapped.x);
        nextTop = Math.round(snapped.y);
      }
      this.pinnedPos = [nextLeft, nextTop];
      this.el.style.left = `${nextLeft}px`;
      this.el.style.top = `${nextTop}px`;
      const dx = nextLeft - prevLeft;
      const dy = nextTop - prevTop;
      if (dx !== 0 || dy !== 0) {
        this.handlers.onDragDelta?.(dx, dy, dragDetach);
      }
      this.handlers.onLayoutChange?.();
    });

    this.bag.listen(window, "mouseup", () => {
      if (!this.dragging) {
        return;
      }
      this.dragging = false;
      dragDetach = false;
      if (this.pinnedPos) {
        this.handlers.onPositionCommit?.(
          Math.round(this.pinnedPos[0]),
          Math.round(this.pinnedPos[1]),
        );
      }
      this.handlers.onLayoutChange?.();
    });
  }

  private appendToolTraces(container: HTMLDivElement, toolCalls?: ToolCallRecord[]): void {
    if (!toolCalls || toolCalls.length === 0) {
      return;
    }
    for (const tc of toolCalls) {
      const trace = document.createElement("div");
      trace.className = "chat-tool-trace";
      trace.appendChild(Icons.wrench(10));
      trace.appendChild(
        document.createTextNode(
          ` ${tc.tool_name}(${JSON.stringify(tc.arguments)}) • ${tc.elapsed_ms}ms • ${tc.ok ? "OK" : "ERR"}`,
        ),
      );
      const detail = document.createElement("div");
      detail.className = "chat-tool-detail hidden";
      detail.textContent = `source: ${tc.source}\noutput: ${tc.output_preview}`;
      trace.onclick = () => detail.classList.toggle("hidden");
      trace.appendChild(detail);
      container.appendChild(trace);
    }
  }

  private appendMessage(
    role: "user" | "gremlin",
    text: string,
    toolCalls?: ToolCallRecord[],
    ttsText?: string,
  ): string {
    const msgId = `chat-${++this.msgSeq}`;
    const div = document.createElement("div");
    div.className = `chat-msg ${role}`;

    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "chat-msg-delete";
    delBtn.textContent = "×";
    delBtn.title = "Delete message";
    delBtn.setAttribute("aria-label", "Delete message");
    delBtn.onclick = (ev) => {
      ev.stopPropagation();
      if (this.activeSpeakId === msgId) {
        this.handlers.onStopSpeak?.();
      }
      this.speakButtons.delete(msgId);
      div.remove();
      void this.handlers.onDeleteMessage?.(role, text);
    };
    div.appendChild(delBtn);
    this.appendToolTraces(div, toolCalls);
    const body = document.createElement("div");
    body.className = "chat-msg-body";
    if (role === "gremlin") {
      body.appendChild(renderMarkdown(text));
    } else {
      body.textContent = text;
    }
    div.appendChild(body);
    if (role === "gremlin" && this.handlers.onSpeak && text.trim() !== "") {
      const speakBtn = document.createElement("button");
      speakBtn.className = "gremlin-btn";
      speakBtn.style.marginTop = "4px";
      speakBtn.style.padding = "1px 6px";
      speakBtn.style.fontSize = "10px";
      const isPlaying = this.activeSpeakId === msgId;
      speakBtn.style.display = "inline-flex";
      speakBtn.style.alignItems = "center";
      speakBtn.style.gap = "4px";
      speakBtn.appendChild(isPlaying ? Icons.stop(9) : Icons.volume(11));
      speakBtn.appendChild(document.createTextNode(isPlaying ? " Stop" : " Speak"));
      speakBtn.title = isPlaying ? "Click to stop speaking" : "Speak aloud via local Pocket TTS";
      speakBtn.onclick = () => {
        if (!this.handlers.onSpeak) {
          return;
        }
        fireAndLog(this.handlers.onSpeak(ttsText ?? text, msgId), "chat.onSpeak");
      };
      this.speakButtons.set(msgId, speakBtn);
      div.appendChild(speakBtn);
    }
    this.logEl.appendChild(div);
    this.logEl.scrollTop = this.logEl.scrollHeight;
    return msgId;
  }

  private shouldAutoSpeakReply(reply: ChatReply): boolean {
    if (this.handlers.shouldAutoSpeak?.() !== true) {
      return false;
    }
    const trimmed = reply.content?.trim() ?? "";
    if (trimmed === "") {
      return false;
    }
    if (/^(error|alert|failed|warning)\b\s*[:!]/i.test(trimmed)) {
      return false;
    }
    return true;
  }

  private currentPanelSize(): { w: number; h: number } {
    return {
      w: this.el.offsetWidth > 0 ? this.el.offsetWidth : 340,
      h: this.el.offsetHeight > 0 ? this.el.offsetHeight : 360,
    };
  }
}

type ChatMarkdownInstance = InstanceType<typeof MarkdownIt>;

let chatMarkdown: ChatMarkdownInstance | null = null;
let chatMarkdownPromise: Promise<ChatMarkdownInstance> | null = null;

function loadChatMarkdown(): Promise<ChatMarkdownInstance> {
  if (chatMarkdown) {
    return Promise.resolve(chatMarkdown);
  }
  if (!chatMarkdownPromise) {
    chatMarkdownPromise = import("markdown-it-ts")
      .then(({ default: MarkdownItCtor }) => {
        const md = new MarkdownItCtor({
          html: false,
          linkify: true,
          breaks: true,
        });
        md.validateLink = (url: string): boolean => /^https?:\/\//i.test(url.trim());
        const defaultLinkOpen = md.renderer.rules.link_open;
        md.renderer.rules.link_open = (tokens, idx, options, env, self) => {
          const token = tokens[idx];
          if (token) {
            token.attrSet("target", "_blank");
            token.attrSet("rel", "noopener noreferrer");
          }
          return defaultLinkOpen
            ? defaultLinkOpen(tokens, idx, options, env, self)
            : self.renderToken(tokens, idx, options);
        };
        chatMarkdown = md;
        return md;
      })
      .catch((err) => {
        chatMarkdownPromise = null;
        throw err;
      });
  }
  return chatMarkdownPromise;
}

function renderMarkdown(text: string): HTMLElement {
  const container = document.createElement("div");
  container.className = "chat-md";
  if (chatMarkdown) {
    container.innerHTML = chatMarkdown.render(text);
  } else {
    container.textContent = text;
    void loadChatMarkdown()
      .then((md) => {
        container.innerHTML = md.render(text);
      })
      .catch((err) => logIpcError("loadChatMarkdown", err));
  }
  return container;
}
