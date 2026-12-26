/*
######################################################
||                                                  ||
||  File:       chat.ts                             ||
||  Abstract:   Chat panel & message controller.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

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
import type { WorkbenchStatusSummary, WorkbenchWeatherChip } from "./workbench/workbench_shell";

export interface ChatHandlers {
  onSend: (prompt: string) => Promise<ChatReply>;
  onRefreshStatus: () => Promise<SidecarStatus>;
  onToggleConfig?: () => Promise<void>;
  onQuitApp?: () => Promise<void>;
  onRadioControl?: (action: string, value?: string) => Promise<void> | void;
  onOpenRadioSettings?: () => void;
  onToggleContext?: (enabled: boolean) => Promise<void> | void;
  onClearHistory?: () => Promise<void> | void;
  onDeleteMessage?: (role: "user" | "gremlin", text: string) => Promise<void> | void;
  onSpeak?: (text: string, sourceId?: string) => Promise<void>;
  onStopSpeak?: () => void;
  shouldAutoSpeak?: () => boolean;
  onLayoutChange?: () => void;
  onStatusUpdate?: (summary: WorkbenchStatusSummary) => void;
  onWeatherChipUpdate?: (chip: WorkbenchWeatherChip | null) => void;
  onRadioSummaryUpdate?: (active: boolean, playing: boolean, trackLabel?: string) => void;
}

export class ChatDrawer {
  private el: HTMLElement;
  private handlers: ChatHandlers;
  private radioDeck!: RadioDeck;
  private weatherHood!: WeatherHood;
  private llmBadgeText = "Idle";
  private llmBadgeTitle = "Idle";
  private llmOnline = false;
  private ttsStatus: TtsStatus | null = null;
  private ttsLoading = false;
  private contextEnabled = true;
  private logEl!: HTMLElement;
  private inputEl!: HTMLInputElement;
  private headerStopBtn!: HTMLButtonElement;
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

  public getRadioDeckEl(): HTMLElement {
    return this.radioDeck.el;
  }

  public getWeatherHoodEl(): HTMLElement {
    return this.weatherHood.el;
  }

  public showWeatherHood(): void {
    this.weatherHood.show();
  }

  public scheduleHideWeatherHood(): void {
    this.weatherHood.scheduleHide();
  }

  public toggleRadioPlayback(): void {
    const act = this.radioDeck.isActive() ? "toggle" : "open";
    void this.handlers.onRadioControl?.(act);
  }

  public focusInput(): void {
    this.inputEl.focus();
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

  public isRadioPlaying(): boolean {
    return this.radioDeck.isPlaying();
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
    this.emitStatusSummary();
  }

  public setTtsLoading(loading: boolean): void {
    this.ttsLoading = loading;
    this.emitStatusSummary();
  }

  public setRadioState(state: RadioPlayerState, notifyLayout = true): void {
    this.radioDeck.setState(state, notifyLayout);
    const playing = state.active && state.playing && !state.paused;
    const trackLabel =
      state.title !== ""
        ? state.artist !== ""
          ? `${state.artist} — ${state.title}`
          : state.title
        : state.station;
    this.handlers.onRadioSummaryUpdate?.(state.active, playing, trackLabel);
  }

  public setRadioSquelched(squelched: boolean): void {
    this.radioDeck.setSquelched(squelched);
  }

  public setExternalBadges(badges: ExternalBadge[]): void {
    const nextWeather = badges.find((b) => b.id === "weather" && b.active) ?? null;
    this.weatherHood.setBadge(nextWeather);
    this.handlers.onWeatherChipUpdate?.(this.buildWeatherChip());
  }

  private buildTtsBadge(): {
    kind: "loading" | "error" | "tts";
    text: string;
    title: string;
  } | null {
    if (this.ttsLoading) {
      return { kind: "loading", text: "Loading TTS…", title: "Loading Pocket TTS" };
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
    const modelLabel = this.ttsStatus.model !== "" ? this.ttsStatus.model : "Pocket TTS";
    return {
      kind: "tts",
      text: `TTS · ${voiceName}`,
      title: `Voice: ${voiceName} (${modelLabel})`,
    };
  }

  private buildWeatherChip(): WorkbenchWeatherChip | null {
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
      iconKey,
      text: `${weatherBadge.text}${ageSuffix}`,
      title: weatherBadge.tooltip !== "" ? weatherBadge.tooltip : weatherBadge.text,
      stale,
    };
  }

  private emitStatusSummary(): void {
    const tts = this.buildTtsBadge();
    this.handlers.onStatusUpdate?.({
      llmText: this.llmBadgeText,
      llmTitle: this.llmBadgeTitle,
      llmOnline: this.llmOnline,
      ttsText: tts?.text ?? null,
      ttsTitle: tts?.title ?? "",
      ttsKind: tts?.kind ?? null,
    });
  }

  public async refreshStatus(): Promise<void> {
    try {
      const status = await this.handlers.onRefreshStatus();
      this.llmBadgeTitle = status.model_name;
      const shortModel = status.model_name.replace(/-Instruct.*$/i, "").replace(/\.gguf$/i, "");
      if (status.running && status.healthy) {
        this.llmOnline = true;
        this.llmBadgeText = `Local · ${shortModel}`;
      } else if (status.preflight_ok) {
        this.llmOnline = false;
        this.llmBadgeText = `Idle · ${shortModel}`;
      } else {
        this.llmOnline = false;
        this.llmBadgeText = "Deterministic";
      }
    } catch (err) {
      logIpcError("sidecar_status", err);
      this.llmOnline = false;
      this.llmBadgeText = "Offline";
      this.llmBadgeTitle = "Offline";
    }
    this.emitStatusSummary();
  }

  private renderShell(): void {
    this.el.innerHTML = "";

    const root = document.createElement("div");
    root.className = "wb-chat-root";

    const header = document.createElement("div");
    header.className = "wb-chat-header";

    const heading = document.createElement("h2");
    heading.className = "wb-view-title";
    heading.textContent = "Chat";

    const actions = document.createElement("div");
    actions.className = "wb-chat-actions";

    this.headerStopBtn = document.createElement("button");
    this.headerStopBtn.className = "wg-btn wg-btn-danger hidden";
    this.headerStopBtn.type = "button";
    this.headerStopBtn.appendChild(Icons.stop(10));
    this.headerStopBtn.appendChild(document.createTextNode(" Stop"));
    this.headerStopBtn.title = "Stop speaking";
    this.headerStopBtn.onclick = () => this.handlers.onStopSpeak?.();

    const ctxBtn = document.createElement("button");
    ctxBtn.className = "wb-pill-toggle active";
    ctxBtn.type = "button";
    ctxBtn.setAttribute("aria-pressed", "true");
    ctxBtn.title = "Chat Memory ON (click to toggle multi-turn context)";
    const ctxDot = document.createElement("span");
    ctxDot.className = "wb-pill-dot";
    const ctxText = document.createElement("span");
    ctxText.textContent = "Context: On";
    ctxBtn.appendChild(ctxDot);
    ctxBtn.appendChild(ctxText);
    ctxBtn.onclick = () => {
      this.contextEnabled = !this.contextEnabled;
      ctxBtn.classList.toggle("active", this.contextEnabled);
      ctxBtn.setAttribute("aria-pressed", String(this.contextEnabled));
      ctxText.textContent = this.contextEnabled ? "Context: On" : "Context: Off";
      ctxBtn.title = this.contextEnabled
        ? "Chat Memory ON (click to toggle multi-turn context)"
        : "Chat Memory OFF (single-turn mode; click to enable)";
      void this.handlers.onToggleContext?.(this.contextEnabled);
    };

    const clearBtn = document.createElement("button");
    clearBtn.className = "wg-btn wg-btn-ghost";
    clearBtn.type = "button";
    clearBtn.appendChild(Icons.trash(12));
    clearBtn.appendChild(document.createTextNode("Clear"));
    clearBtn.title = "Start a new chat";
    clearBtn.onclick = () => this.clearChat();

    actions.appendChild(this.headerStopBtn);
    actions.appendChild(ctxBtn);
    actions.appendChild(clearBtn);

    header.appendChild(heading);
    header.appendChild(actions);
    root.appendChild(header);

    this.weatherHood = new WeatherHood((_visible, changed) => {
      if (changed) {
        this.handlers.onLayoutChange?.();
      }
    });

    this.radioDeck = new RadioDeck({
      ...(this.handlers.onRadioControl !== undefined
        ? { onControl: this.handlers.onRadioControl }
        : {}),
      ...(this.handlers.onOpenRadioSettings !== undefined
        ? { onOpenSettings: this.handlers.onOpenRadioSettings }
        : {}),
      onStateChange: (_active, notifyLayout) => {
        if (notifyLayout) {
          this.handlers.onLayoutChange?.();
        }
      },
    });

    this.logEl = document.createElement("div");
    this.logEl.className = "chat-log";
    this.appendMessage(
      "gremlin",
      "Copy text for instant deterministic checks, or ask me here (Ctrl+Shift+Space).",
    );
    root.appendChild(this.logEl);

    const row = document.createElement("form");
    row.className = "wb-chat-composer";
    this.inputEl = document.createElement("input");
    this.inputEl.type = "text";
    this.inputEl.className = "wb-chat-input";
    this.inputEl.placeholder = "Message Word Gremlin…";
    const sendBtn = document.createElement("button");
    sendBtn.className = "wg-btn wg-btn-primary";
    sendBtn.type = "submit";
    sendBtn.textContent = "Send";

    row.appendChild(this.inputEl);
    row.appendChild(sendBtn);
    row.onsubmit = async (ev) => {
      ev.preventDefault();
      const text = this.inputEl.value.trim();
      if (text === "" || sendBtn.disabled) {
        return;
      }
      this.inputEl.value = "";
      this.appendMessage("user", text);
      sendBtn.disabled = true;
      const pendingEl = document.createElement("div");
      pendingEl.className = "chat-msg gremlin wg-busy-inline";
      pendingEl.appendChild(Icons.spinner(11));
      pendingEl.appendChild(document.createTextNode("Thinking…"));
      this.logEl.appendChild(pendingEl);
      this.logEl.scrollTop = this.logEl.scrollHeight;
      try {
        const reply = await this.handlers.onSend(text);
        pendingEl.remove();
        const replyText = reply.content !== "" ? reply.content : "(empty response)";
        const speakText = reply.tts_content ?? reply.content;
        const msgId = this.appendMessage("gremlin", replyText, reply.tool_calls, speakText);
        if (this.shouldAutoSpeakReply(reply)) {
          void this.handlers.onSpeak?.(speakText, msgId);
        }
      } catch (err) {
        pendingEl.remove();
        this.appendMessage("gremlin", `Error: ${String(err)}`);
      } finally {
        sendBtn.disabled = false;
      }
      await this.refreshStatus();
    };
    root.appendChild(row);
    this.el.appendChild(root);
    this.emitStatusSummary();
  }

  private appendToolTraces(container: HTMLDivElement, toolCalls?: ToolCallRecord[]): void {
    if (!toolCalls || toolCalls.length === 0) {
      return;
    }
    for (const tc of toolCalls) {
      const trace = document.createElement("button");
      trace.type = "button";
      trace.className = "chat-tool-trace";
      trace.setAttribute("aria-expanded", "false");
      trace.appendChild(Icons.wrench(10));
      trace.appendChild(
        document.createTextNode(
          ` ${tc.tool_name}(${JSON.stringify(tc.arguments)}) • ${tc.elapsed_ms}ms • ${tc.ok ? "OK" : "ERR"}`,
        ),
      );
      const detail = document.createElement("div");
      detail.className = "chat-tool-detail hidden";
      detail.textContent = `source: ${tc.source}\noutput: ${tc.output_preview}`;
      trace.onclick = () => {
        const hidden = detail.classList.toggle("hidden");
        trace.setAttribute("aria-expanded", String(!hidden));
      };
      container.appendChild(trace);
      container.appendChild(detail);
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
    delBtn.appendChild(Icons.close(11));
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
