import MarkdownIt from "markdown-it-ts";
import { Icons } from "./icons";
import type {
  ChatReply,
  ExternalBadge,
  RadioPlayerState,
  SidecarStatus,
  ToolCallRecord,
  TtsStatus,
  WeatherBadgeDetails,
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
  private radioEl!: HTMLElement;
  private radioArtEl!: HTMLImageElement;
  private radioArtFallbackEl!: HTMLElement;
  private radioTitleEl!: HTMLElement;
  private radioTimeEl!: HTMLElement;
  private radioStationEl!: HTMLSelectElement;
  private radioProgressFillEl!: HTMLElement;
  private radioPlayBtn!: HTMLButtonElement;
  private radioLoveBtn!: HTMLButtonElement;
  private radioVolEl!: HTMLInputElement;
  private radioAudio = new Audio();
  private lastTrackSeq = 0;
  private radioState: RadioPlayerState | null = null;
  private llmBadgeText = "Idle";
  private llmBadgeTitle = "";
  private ttsStatus: TtsStatus | null = null;
  private ttsLoading = false;
  private contextEnabled = true;
  private logEl!: HTMLElement;
  private inputEl!: HTMLInputElement;
  private headerStopBtn!: HTMLButtonElement;
  private radioHeaderBtn!: HTMLButtonElement;
  private weatherPopoverEl!: HTMLElement;
  private weatherPopoverOpen = false;
  private weatherPopoverHideTimer: number | null = null;
  private weatherBadge: ExternalBadge | null = null;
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

  constructor(el: HTMLElement, handlers: ChatHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.renderShell();
  }

  public setActiveSpeakId(id: string | null): void {
    this.activeSpeakId = id;
    this.headerStopBtn.classList.toggle("hidden", id === null);
    for (const [msgId, btn] of this.speakButtons.entries()) {
      const isPlaying = id === msgId;
      btn.innerHTML = "";
      btn.appendChild(isPlaying ? Icons.stop(9) : Icons.volume(11));
      btn.appendChild(document.createTextNode(isPlaying ? " Stop" : " Speak"));
      btn.title = isPlaying
        ? "Click to stop speaking"
        : "Speak aloud via local Pocket TTS";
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

  public isRadioPlaying(): boolean {
    return Boolean(this.radioState?.active && this.radioState.playing && !this.radioState.paused);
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
    this.radioState = state;
    this.radioHeaderBtn.classList.toggle("primary", Boolean(state.active));
    this.radioHeaderBtn.title = state.active
      ? "Pandora Radio Active (click to pause/play)"
      : "Launch Pandora Radio Player";
    if (!state.active) {
      this.radioAudio.pause();
      if (this.radioAudio.hasAttribute("src")) {
        this.radioAudio.removeAttribute("src");
        this.radioAudio.load();
      }
      this.lastTrackSeq = 0;
      this.radioEl.classList.add("hidden");
      this.syncExpansionGeometry();
      if (notifyLayout) {
        this.handlers.onLayoutChange?.();
      }
      return;
    }

    this.radioEl.classList.remove("hidden");
    const trackText = [state.title, state.artist].filter(Boolean).join(" • ") || "Pandora Ready • Press ▶";
    this.radioTitleEl.textContent = trackText;
    this.radioTitleEl.title = state.album ? `${trackText} (${state.album})` : trackText;

    if (state.artwork_url) {
      if (this.radioArtEl.src !== state.artwork_url) {
        this.radioArtEl.src = state.artwork_url;
      }
      this.radioArtEl.classList.remove("hidden");
      this.radioArtFallbackEl.classList.add("hidden");
    } else {
      this.radioArtEl.classList.add("hidden");
      this.radioArtFallbackEl.classList.remove("hidden");
    }

    if (document.activeElement !== this.radioStationEl) {
      this.radioStationEl.innerHTML = "";
      for (const st of state.available_stations ?? []) {
        const opt = document.createElement("option");
        opt.value = st.id;
        opt.textContent = st.name;
        if (st.id === state.station_id || st.name === state.station) {
          opt.selected = true;
        }
        this.radioStationEl.appendChild(opt);
      }
    }

    this.radioPlayBtn.replaceChildren(state.paused ? Icons.play() : Icons.pause());
    this.radioPlayBtn.title = state.paused ? "Resume playback" : "Pause playback";
    this.radioLoveBtn.classList.toggle("primary", Boolean(state.loved));

    if (document.activeElement !== this.radioVolEl) {
      this.radioVolEl.value = String(state.volume ?? 0.85);
    }
    this.radioAudio.volume = Math.max(0, Math.min(1, state.volume ?? 0.85));

    if (state.track_seq !== this.lastTrackSeq && state.stream_url) {
      this.lastTrackSeq = state.track_seq;
      this.radioAudio.pause();
      this.radioAudio.src = state.stream_url;
      this.radioAudio.load();
      if (!state.paused) {
        const tryPlay = () => {
          if (this.radioState && !this.radioState.paused && this.radioState.track_seq === state.track_seq) {
            void this.radioAudio.play().catch(() => {});
          }
        };
        if (this.radioAudio.readyState >= 2) {
          tryPlay();
        } else {
          this.radioAudio.addEventListener("canplay", tryPlay, { once: true });
        }
      }
    } else if (this.radioAudio.src) {
      if (state.paused && !this.radioAudio.paused) {
        this.radioAudio.pause();
      } else if (!state.paused && this.radioAudio.paused && this.radioAudio.readyState >= 2) {
        void this.radioAudio.play().catch(() => {});
      }
    }

    this.updateRadioTime();
    this.syncExpansionGeometry();
    if (notifyLayout) {
      this.handlers.onLayoutChange?.();
    }
  }

  private formatSec(sec: number): string {
    if (!Number.isFinite(sec) || sec < 0) return "0:00";
    const s = Math.floor(sec);
    const m = Math.floor(s / 60);
    const rem = s % 60;
    return `${m}:${rem < 10 ? "0" : ""}${rem}`;
  }

  private updateRadioTime(): void {
    const cur = this.radioAudio.currentTime || 0;
    const dur =
      Number.isFinite(this.radioAudio.duration) && this.radioAudio.duration > 0
        ? this.radioAudio.duration
        : (this.radioState?.duration_sec ?? 0);
    this.radioTimeEl.textContent =
      dur > 0 ? `${this.formatSec(cur)} / ${this.formatSec(dur)}` : this.formatSec(cur);
    const pct = dur > 0 ? Math.min(100, Math.max(0, (cur / dur) * 100)) : 0;
    this.radioProgressFillEl.style.width = `${pct.toFixed(1)}%`;
  }

  public setExternalBadges(badges: ExternalBadge[]): void {
    const nextWeather = badges.find((b) => b.id === "weather" && b.active) ?? null;
    this.weatherBadge = nextWeather;
    this.renderWeatherBadge();
  }

  private formatStaleAge(fetchedAtUnixS: number): string {
    const nowS = Math.floor(Date.now() / 1000);
    const ageS = Math.max(0, nowS - fetchedAtUnixS);
    if (ageS < 60) return `${ageS}s`;
    const mins = Math.floor(ageS / 60);
    if (mins < 60) return `${mins}m`;
    const hrs = Math.floor(mins / 60);
    const remM = mins % 60;
    return remM > 0 ? `${hrs}h ${remM}m` : `${hrs}h`;
  }

  private measureAttachedDelta(el: HTMLElement): number {
    const rectH = el.getBoundingClientRect().height;
    if (rectH <= 0) {
      return 0;
    }
    const cs = window.getComputedStyle(el);
    const parentCs = window.getComputedStyle(this.el);
    const marginTop = Number.parseFloat(cs.marginTop) || 0;
    const marginBottom = Number.parseFloat(cs.marginBottom) || 0;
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

    const rawWeatherDelta =
      this.weatherPopoverEl && !this.weatherPopoverEl.classList.contains("hidden")
        ? this.measureAttachedDelta(this.weatherPopoverEl)
        : 0;
    const rawRadioDelta =
      this.radioEl && !this.radioEl.classList.contains("hidden")
        ? this.measureAttachedDelta(this.radioEl)
        : 0;

    const maxAllowedH = Math.max(140, window.innerHeight - 16);
    const roundedCore = Math.round(coreHeight);
    const nextTotalHeight = Math.min(maxAllowedH, Math.round(coreHeight + rawWeatherDelta + rawRadioDelta));
    const nextRadioAdded = Math.min(rawRadioDelta, Math.max(0, nextTotalHeight - roundedCore));
    const nextWeatherAdded = Math.min(rawWeatherDelta, Math.max(0, nextTotalHeight - roundedCore - nextRadioAdded));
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

  private setWeatherPopoverVisible(visible: boolean): void {
    if (!this.weatherPopoverEl) {
      return;
    }
    const wasHidden = this.weatherPopoverEl.classList.contains("hidden");
    this.weatherPopoverOpen = visible;
    this.weatherPopoverEl.classList.toggle("hidden", !visible);
    this.syncExpansionGeometry();
    this.marqueeEl?.classList.toggle("weather-hover-paused", visible);
    if (wasHidden !== !visible) {
      this.handlers.onLayoutChange?.();
    }
  }

  private showWeatherPopover(): void {
    if (this.weatherPopoverHideTimer !== null) {
      window.clearTimeout(this.weatherPopoverHideTimer);
      this.weatherPopoverHideTimer = null;
    }
    this.setWeatherPopoverVisible(true);
  }

  private scheduleHideWeatherPopover(): void {
    if (this.weatherPopoverHideTimer !== null) {
      window.clearTimeout(this.weatherPopoverHideTimer);
    }
    this.weatherPopoverHideTimer = window.setTimeout(() => {
      this.weatherPopoverHideTimer = null;
      this.setWeatherPopoverVisible(false);
    }, 200);
  }

  private formatForecastDayLabel(dateIso: string): string {
    const parts = dateIso.split("-").map(Number);
    if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) {
      return dateIso;
    }
    const dt = new Date(Date.UTC(parts[0], parts[1] - 1, parts[2]));
    const weekday = dt.toLocaleDateString(undefined, { weekday: "short", timeZone: "UTC" });
    return `${weekday} ${parts[1]}/${parts[2]}`;
  }

  private renderWeatherBadge(): void {
    if (!this.weatherPopoverEl) {
      return;
    }
    const badge = this.weatherBadge;
    this.renderHeaderBadges();
    if (!badge) {
      this.setWeatherPopoverVisible(false);
      return;
    }

    const details = (badge.details ?? null) as WeatherBadgeDetails | null;
    const stale = Boolean(details?.stale);
    const place = details?.place || "Local Weather";
    const iconKey = badge.icon || details?.symbol_code || "thermometer";

    this.weatherPopoverEl.innerHTML = "";
    this.weatherPopoverEl.classList.toggle("stale", stale);

    const headerRow = document.createElement("div");
    headerRow.className = "weather-hood-header";

    const titleWrap = document.createElement("div");
    titleWrap.className = "weather-hood-title-wrap";
    titleWrap.appendChild(Icons.weather(iconKey, 15));

    const titleText = document.createElement("span");
    titleText.className = "weather-hood-place";
    titleText.textContent = place;
    titleWrap.appendChild(titleText);

    const nowPill = document.createElement("span");
    nowPill.className = stale ? "weather-hood-now stale" : "weather-hood-now";
    const ageSuffix =
      stale && details?.fetched_at_unix_s
        ? ` · ${this.formatStaleAge(details.fetched_at_unix_s)} old`
        : "";
    nowPill.textContent = `${badge.text}${ageSuffix}`;

    const headerRight = document.createElement("div");
    headerRight.className = "weather-hood-right";
    headerRight.appendChild(nowPill);

    headerRow.appendChild(titleWrap);
    headerRow.appendChild(headerRight);
    this.weatherPopoverEl.appendChild(headerRow);

    if (details?.air_quality?.us_aqi != null) {
      const aqRow = document.createElement("div");
      aqRow.className = "weather-popover-row weather-popover-aq";
      const pm25 =
        details.air_quality.pm2_5 != null ? ` · PM2.5 ${details.air_quality.pm2_5.toFixed(1)}` : "";
      aqRow.textContent = `Air Quality: US AQI ${Math.round(details.air_quality.us_aqi)}${pm25}`;
      this.weatherPopoverEl.appendChild(aqRow);
    }

    const unitSym = details?.unit === "celsius" ? "°C" : "°F";
    const days = details?.forecast_3day ?? [];
    if (days.length > 0) {
      const grid = document.createElement("div");
      grid.className = "weather-hood-grid";
      for (const day of days) {
        const card = document.createElement("div");
        card.className = "weather-day-card";

        const dateEl = document.createElement("div");
        dateEl.className = "weather-day-date";
        dateEl.textContent = this.formatForecastDayLabel(day.date);

        const iconRow = document.createElement("div");
        iconRow.className = "weather-day-cond";
        iconRow.appendChild(Icons.weather(day.symbol_code || "cloud", 14));
        const condSpan = document.createElement("span");
        condSpan.textContent = day.label;
        condSpan.title = day.label;
        iconRow.appendChild(condSpan);

        const tempEl = document.createElement("div");
        tempEl.className = "weather-day-temps";
        tempEl.textContent = `${day.hi}° / ${day.lo}${unitSym}`;

        const metaEl = document.createElement("div");
        metaEl.className = "weather-day-meta";
        metaEl.textContent =
          day.precip_mm != null && day.precip_mm > 0
            ? `${day.precip_mm.toFixed(1)} mm`
            : day.precip_pct != null
              ? `${day.precip_pct}%`
              : "Dry";

        card.appendChild(dateEl);
        card.appendChild(iconRow);
        card.appendChild(tempEl);
        card.appendChild(metaEl);
        grid.appendChild(card);
      }
      this.weatherPopoverEl.appendChild(grid);
    } else {
      const emptyRow = document.createElement("div");
      emptyRow.className = "weather-popover-row";
      emptyRow.textContent = badge.text;
      this.weatherPopoverEl.appendChild(emptyRow);
    }

    this.weatherPopoverEl.classList.toggle("hidden", !this.weatherPopoverOpen);
  }

  private renderHeaderBadges(): void {
    const badges: Array<{
      kind?: "weather" | "loading" | "error" | "tts" | "default";
      iconKey?: string;
      text: string;
      title: string;
      stale?: boolean;
    }> = [{ kind: "default", text: this.llmBadgeText, title: this.llmBadgeTitle || this.llmBadgeText }];
    if (this.ttsLoading) {
      badges.push({
        kind: "loading",
        text: "Loading TTS...",
        title: "Loading Pocket TTS",
      });
    } else if (this.ttsStatus?.enabled) {
      if (this.ttsStatus.error) {
        badges.push({
          kind: "error",
          text: "TTS Error",
          title: this.ttsStatus.error,
        });
      } else {
        const rawVoice = this.ttsStatus.effective_voice || this.ttsStatus.voice || "default";
        const voiceName = rawVoice.toLowerCase().endsWith(":hq")
          ? `${rawVoice.slice(0, -3)} (HQ)`
          : rawVoice.toLowerCase().endsWith(":lt")
            ? `${rawVoice.slice(0, -3)} (LT)`
            : rawVoice;
        const rawModel = this.ttsStatus.model?.trim() ?? "";
        const shortModel = rawModel
          ? rawModel.split(/[\\/]/).pop()?.replace(/^kyutai[-_]?/i, "") || "TTS"
          : "TTS";
        badges.push({
          kind: "tts",
          text: `${voiceName} • ${shortModel}`,
          title: `Voice: ${voiceName} (${rawModel || "Pocket TTS"})`,
        });
      }
    }
    if (this.weatherBadge && this.weatherBadge.active) {
      const details = (this.weatherBadge.details ?? null) as WeatherBadgeDetails | null;
      const stale = Boolean(details?.stale);
      const ageSuffix =
        stale && details?.fetched_at_unix_s
          ? ` (stale · ${this.formatStaleAge(details.fetched_at_unix_s)})`
          : "";
      badges.push({
        kind: "weather",
        iconKey: this.weatherBadge.icon || details?.symbol_code || "thermometer",
        text: `${this.weatherBadge.text}${ageSuffix}`,
        title: this.weatherBadge.tooltip || this.weatherBadge.text,
        stale,
      });
    }

    const unchanged =
      badges.length === this.marqueeBadges.length &&
      badges.every(
        (b, idx) =>
          b.kind === this.marqueeBadges[idx].kind &&
          b.iconKey === this.marqueeBadges[idx].iconKey &&
          b.text === this.marqueeBadges[idx].text &&
          b.title === this.marqueeBadges[idx].title &&
          b.stale === this.marqueeBadges[idx].stale,
      );
    if (unchanged) {
      return;
    }
    this.marqueeBadges = badges;
    this.marqueeTrackEl.innerHTML = "";
    for (const b of badges) {
      const pill = document.createElement("span");
      pill.className = b.kind === "weather" ? "chat-status chat-status-weather" : "chat-status";
      if (b.stale) {
        pill.classList.add("stale");
      }
      pill.title = b.title;
      if (b.kind === "weather") {
        pill.appendChild(Icons.weather(b.iconKey || "thermometer", 12));
        const label = document.createElement("span");
        label.textContent = b.text;
        pill.appendChild(label);
        pill.addEventListener("mouseenter", () => this.showWeatherPopover());
        pill.addEventListener("mouseleave", () => this.scheduleHideWeatherPopover());
      } else if (b.kind === "loading") {
        pill.appendChild(Icons.hourglass(10));
        pill.appendChild(document.createTextNode(b.text));
      } else if (b.kind === "error") {
        pill.appendChild(Icons.alertTriangle(10));
        pill.appendChild(document.createTextNode(b.text));
      } else if (b.kind === "tts") {
        pill.appendChild(Icons.volume(10));
        pill.appendChild(document.createTextNode(b.text));
      } else {
        pill.textContent = b.text;
      }
      this.marqueeTrackEl.appendChild(pill);
    }

    this.marqueeTrackEl.style.animation = "none";
    void this.marqueeTrackEl.offsetWidth;
    this.marqueeTrackEl.style.animation = "";
  }

  public async refreshStatus(): Promise<void> {
    try {
      const status = await this.handlers.onRefreshStatus();
      this.llmBadgeTitle = status.model_name;
      const shortModel = status.model_name
        .replace(/-Instruct.*$/i, "")
        .replace(/\.gguf$/i, "");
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
      const act = this.radioState?.active ? "toggle" : "open";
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

    this.weatherPopoverEl = document.createElement("div");
    this.weatherPopoverEl.className = "chat-weather-popover hidden";
    this.weatherPopoverEl.addEventListener("mouseenter", () => this.showWeatherPopover());
    this.weatherPopoverEl.addEventListener("mouseleave", () => this.scheduleHideWeatherPopover());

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
    this.renderWeatherBadge();
    this.bindDrag(header, headerBtns);
    this.el.appendChild(this.weatherPopoverEl);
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
      if (!text) return;
      this.inputEl.value = "";
      this.appendMessage("user", text);
      try {
        const reply = await this.handlers.onSend(text);
        const replyText = reply.content || "(empty response)";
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

    this.radioEl = document.createElement("div");
    this.radioEl.className = "chat-radio-player hidden";

    const mainRow = document.createElement("div");
    mainRow.className = "radio-player-main";

    const artWrap = document.createElement("div");
    artWrap.className = "radio-art-wrap";
    this.radioArtEl = document.createElement("img");
    this.radioArtEl.className = "radio-art hidden";
    this.radioArtEl.alt = "Album art";
    this.radioArtFallbackEl = document.createElement("div");
    this.radioArtFallbackEl.className = "radio-art-fallback";
    this.radioArtFallbackEl.appendChild(Icons.music(18));
    artWrap.appendChild(this.radioArtEl);
    artWrap.appendChild(this.radioArtFallbackEl);

    const metaCol = document.createElement("div");
    metaCol.className = "radio-meta";

    const titleRow = document.createElement("div");
    titleRow.className = "radio-title-row";
    this.radioTitleEl = document.createElement("span");
    this.radioTitleEl.className = "radio-title";
    this.radioTitleEl.textContent = "Pandora Radio";
    this.radioTimeEl = document.createElement("span");
    this.radioTimeEl.className = "radio-time";
    this.radioTimeEl.textContent = "0:00";
    titleRow.appendChild(this.radioTitleEl);
    titleRow.appendChild(this.radioTimeEl);

    this.radioStationEl = document.createElement("select");
    this.radioStationEl.className = "gremlin-select radio-station-select";
    this.radioStationEl.title = "Switch Pandora station";
    this.radioStationEl.onchange = () => {
      const val = this.radioStationEl.value;
      if (val) {
        void this.handlers.onRadioControl?.("play_station", val);
      }
    };

    const progTrack = document.createElement("div");
    progTrack.className = "radio-progress-track";
    this.radioProgressFillEl = document.createElement("div");
    this.radioProgressFillEl.className = "radio-progress-fill";
    progTrack.appendChild(this.radioProgressFillEl);

    metaCol.appendChild(titleRow);
    metaCol.appendChild(this.radioStationEl);
    metaCol.appendChild(progTrack);

    mainRow.appendChild(artWrap);
    mainRow.appendChild(metaCol);

    const ctrlRow = document.createElement("div");
    ctrlRow.className = "radio-controls-row";

    const mkCtrl = (icon: SVGSVGElement, title: string, fn: () => void): HTMLButtonElement => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "gremlin-btn radio-ctrl-btn";
      b.appendChild(icon);
      b.title = title;
      b.onclick = (ev) => {
        ev.stopPropagation();
        fn();
      };
      return b;
    };

    this.radioPlayBtn = mkCtrl(Icons.play(), "Pause / Play", () => {
      void this.handlers.onRadioControl?.("toggle");
    });
    const skipBtn = mkCtrl(Icons.forwardStep(), "Skip track", () => {
      void this.handlers.onRadioControl?.("next");
    });
    this.radioLoveBtn = mkCtrl(Icons.thumbsUp(), "Love track", () => {
      void this.handlers.onRadioControl?.("love");
    });
    const banBtn = mkCtrl(Icons.thumbsDown(), "Ban track & skip", () => {
      void this.handlers.onRadioControl?.("ban");
    });

    this.radioVolEl = document.createElement("input");
    this.radioVolEl.type = "range";
    this.radioVolEl.className = "radio-vol-slider";
    this.radioVolEl.min = "0";
    this.radioVolEl.max = "1";
    this.radioVolEl.step = "0.05";
    this.radioVolEl.value = "0.85";
    this.radioVolEl.title = "Volume";
    this.radioVolEl.oninput = () => {
      const v = Number(this.radioVolEl.value);
      this.radioAudio.volume = Math.max(0, Math.min(1, v));
    };
    this.radioVolEl.onchange = () => {
      void this.handlers.onRadioControl?.("volume", this.radioVolEl.value);
    };

    const quitBtn = mkCtrl(Icons.stop(), "Quit radio player", () => {
      void this.handlers.onRadioControl?.("quit");
    });

    ctrlRow.appendChild(this.radioPlayBtn);
    ctrlRow.appendChild(skipBtn);
    ctrlRow.appendChild(this.radioLoveBtn);
    ctrlRow.appendChild(banBtn);
    ctrlRow.appendChild(this.radioVolEl);
    ctrlRow.appendChild(quitBtn);

    this.radioEl.appendChild(mainRow);
    this.radioEl.appendChild(ctrlRow);
    this.el.appendChild(this.radioEl);

    this.radioAudio.ontimeupdate = () => this.updateRadioTime();
    this.radioAudio.onended = () => {
      void this.handlers.onRadioControl?.("next");
    };
  }

  private bindDrag(handle: HTMLElement, skipEl: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;

    handle.addEventListener("mousedown", (ev: MouseEvent) => {
      const targetEl = ev.target as HTMLElement | null;
      if (skipEl.contains(ev.target as Node) || targetEl?.closest("button, .chat-badge-marquee") || ev.button !== 0) {
        return;
      }
      ev.preventDefault();
      this.dragging = true;
      const rect = this.el.getBoundingClientRect();
      startX = ev.clientX;
      startY = ev.clientY;
      origLeft = rect.left;
      origTop = rect.top + this.weatherShiftedUp;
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
    if (toolCalls && toolCalls.length > 0) {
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
      speakBtn.style.display = "inline-flex";
      speakBtn.style.alignItems = "center";
      speakBtn.style.gap = "4px";
      speakBtn.appendChild(isPlaying ? Icons.stop(9) : Icons.volume(11));
      speakBtn.appendChild(document.createTextNode(isPlaying ? " Stop" : " Speak"));
      speakBtn.title = isPlaying
        ? "Click to stop speaking"
        : "Speak aloud via local Pocket TTS";
      speakBtn.onclick = () => {
        void this.handlers.onSpeak!(ttsText ?? text, msgId);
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

const chatMarkdown = new MarkdownIt({
  html: false,
  linkify: true,
  breaks: true,
});

chatMarkdown.validateLink = (url: string): boolean => /^https?:\/\//i.test(url.trim());

const defaultLinkOpen = chatMarkdown.renderer.rules.link_open;
chatMarkdown.renderer.rules.link_open = (tokens, idx, options, env, self) => {
  tokens[idx].attrSet("target", "_blank");
  tokens[idx].attrSet("rel", "noopener noreferrer");
  return defaultLinkOpen
    ? defaultLinkOpen(tokens, idx, options, env, self)
    : self.renderToken(tokens, idx, options);
};

function renderMarkdown(text: string): HTMLElement {
  const container = document.createElement("div");
  container.className = "chat-md";
  container.innerHTML = chatMarkdown.render(text);
  return container;
}
