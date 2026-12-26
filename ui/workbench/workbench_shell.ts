/*
######################################################
||                                                  ||
||  File:       workbench_shell.ts                  ||
||  Abstract:   Floating workbench dock shell.      ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Icons } from "../icons";
import { DisposableBag, ScopedTimer } from "../lifecycle";
import { TICKER_INITIAL_DWELL_MS, TrackTickerBuffer } from "./track_ticker";

export type WorkbenchTab = "chat" | "proofread" | "bench" | "settings";

export interface WorkbenchStatusSummary {
  llmText: string;
  llmTitle: string;
  llmOnline: boolean;
  ttsText: string | null;
  ttsTitle: string;
  ttsKind: "loading" | "error" | "tts" | null;
}

export interface WorkbenchWeatherChip {
  iconKey: string;
  text: string;
  title: string;
  stale: boolean;
}

export interface WorkbenchHandlers {
  onLayoutChange?: () => void;
  onPositionCommit?: (x: number, y: number) => void;
  onTabChange?: (tab: WorkbenchTab) => void;
  onRadioToggle?: () => void;
  onOpenRadioSettings?: () => void;
  onToggleAbout?: () => void;
  onQuitApp?: () => void;
}

const TAB_TITLES: Readonly<Record<WorkbenchTab, string>> = {
  chat: "Chat",
  proofread: "Proofread Studio",
  bench: "Bench",
  settings: "Settings",
};

const DEFAULT_CHAT_WIDTH = 420;
const DEFAULT_WIDE_WIDTH = 840;
const MIN_CHAT_WIDTH = 320;
const MIN_WIDE_WIDTH = 640;
const DEFAULT_HEIGHT = 560;

/**
 * Single unified floating desktop Workbench shell hosting Chat, Proofread Studio,
 * Bench, and Settings behind a slim left navigation rail, bottom-left hover Radio
 * controls, and a calm bottom status strip with hover Weather forecast.
 */
export class WorkbenchShell {
  public readonly el: HTMLElement;
  private readonly handlers: WorkbenchHandlers;
  private readonly bag = new DisposableBag();

  private activeTab: WorkbenchTab = "chat";
  private pinnedPos: [number, number] | null = null;
  private dragging = false;

  private readonly breadcrumbEl: HTMLElement;
  private readonly navButtons = new Map<WorkbenchTab, HTMLButtonElement>();
  private readonly panes = new Map<WorkbenchTab, HTMLElement>();

  private readonly radioTileBtn: HTMLButtonElement;
  private readonly radioPopoverEl: HTMLElement;
  private readonly radioMiniTrackBtn: HTMLButtonElement;
  private readonly radioHideTimer = new ScopedTimer(this.bag);
  private readonly trackTicker = new TrackTickerBuffer();
  private readonly trackTickerTimer = new ScopedTimer(this.bag);
  private trackTickerPaused = false;
  private radioPinned = false;
  private radioActive = false;
  private radioHovered = false;
  private radioLaunchPending = false;

  private readonly llmDotEl: HTMLElement;
  private readonly llmLabelEl: HTMLElement;
  private readonly ttsChipEl: HTMLElement;
  private readonly weatherChipEl: HTMLButtonElement;
  private readonly weatherPopoverSlot: HTMLElement;
  private readonly versionBtn: HTMLButtonElement;
  private readonly aboutSlotEl: HTMLElement;
  private weatherOpenCallback: (() => void) | null = null;
  private weatherLeaveCallback: (() => void) | null = null;

  constructor(el: HTMLElement, handlers: WorkbenchHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.el.innerHTML = "";
    this.el.classList.add("wb-host");
    this.el.style.width = `${DEFAULT_CHAT_WIDTH}px`;
    this.el.style.height = `${DEFAULT_HEIGHT}px`;

    const shell = document.createElement("div");
    shell.className = "wb-shell";

    const { titlebarEl, breadcrumbEl, quitBtn, closeBtn } = this.buildTitlebar();
    this.breadcrumbEl = breadcrumbEl;
    this.bindDrag(titlebarEl, [quitBtn, closeBtn]);
    shell.appendChild(titlebarEl);

    const mainRow = document.createElement("div");
    mainRow.className = "wb-main";

    const { railEl, radioTileBtn, radioPopoverEl } = this.buildRail();
    this.radioTileBtn = radioTileBtn;
    this.radioPopoverEl = radioPopoverEl;
    mainRow.appendChild(railEl);

    const stageEl = document.createElement("div");
    stageEl.className = "wb-stage";
    for (const tab of ["chat", "proofread", "bench", "settings"] as const) {
      const pane = document.createElement("section");
      pane.className = tab === "chat" ? "wb-pane" : "wb-pane hidden";
      pane.dataset.tab = tab;
      pane.setAttribute("aria-label", TAB_TITLES[tab]);
      this.panes.set(tab, pane);
      stageEl.appendChild(pane);
    }
    mainRow.appendChild(stageEl);
    shell.appendChild(mainRow);

    const status = this.buildStatusBar();
    this.llmDotEl = status.llmDotEl;
    this.llmLabelEl = status.llmLabelEl;
    this.ttsChipEl = status.ttsChipEl;
    this.weatherChipEl = status.weatherChipEl;
    this.radioMiniTrackBtn = status.radioMiniTrackBtn;
    this.versionBtn = status.versionBtn;
    shell.appendChild(status.barEl);

    this.weatherPopoverSlot = document.createElement("div");
    this.weatherPopoverSlot.className = "wb-weather-popover-slot";
    shell.appendChild(this.weatherPopoverSlot);
    shell.appendChild(this.radioPopoverEl);

    this.aboutSlotEl = document.createElement("div");
    this.aboutSlotEl.className = "wb-about-slot";
    shell.appendChild(this.aboutSlotEl);

    this.el.appendChild(shell);
    this.bindGlobalShortcuts();
    this.syncTabChrome();
  }

  public dispose(): void {
    this.bag.dispose();
  }

  public getPane(tab: WorkbenchTab): HTMLElement {
    const pane = this.panes.get(tab);
    if (!pane) {
      throw new Error(`Missing workbench pane for tab: ${tab}`);
    }
    return pane;
  }

  public mountRadioDeck(deckEl: HTMLElement): void {
    this.radioPopoverEl.innerHTML = "";
    deckEl.classList.remove("hidden");
    this.radioPopoverEl.appendChild(deckEl);
  }

  public mountWeatherHood(hoodEl: HTMLElement, onEnter: () => void, onLeave: () => void): void {
    this.weatherPopoverSlot.innerHTML = "";
    this.weatherPopoverSlot.appendChild(hoodEl);
    this.weatherOpenCallback = onEnter;
    this.weatherLeaveCallback = onLeave;
  }

  public mountAboutOverlay(overlayEl: HTMLElement): void {
    this.aboutSlotEl.innerHTML = "";
    this.aboutSlotEl.appendChild(overlayEl);
  }

  public setVersion(version: string): void {
    this.versionBtn.textContent = version !== "" ? `${version} · About` : "About";
  }

  public setStatusSummary(summary: WorkbenchStatusSummary): void {
    this.llmDotEl.classList.toggle("online", summary.llmOnline);
    this.llmLabelEl.textContent = summary.llmText;
    this.llmLabelEl.title = summary.llmTitle;

    if (summary.ttsText !== null && summary.ttsText !== "") {
      this.ttsChipEl.classList.remove("hidden");
      this.ttsChipEl.dataset.kind = summary.ttsKind ?? "tts";
      this.ttsChipEl.textContent = summary.ttsText;
      this.ttsChipEl.title = summary.ttsTitle;
    } else {
      this.ttsChipEl.classList.add("hidden");
    }
  }

  public setWeatherChip(chip: WorkbenchWeatherChip | null): void {
    if (!chip) {
      this.weatherChipEl.classList.add("hidden");
      return;
    }
    this.weatherChipEl.classList.remove("hidden");
    this.weatherChipEl.classList.toggle("stale", chip.stale);
    this.weatherChipEl.title = chip.title;
    this.weatherChipEl.innerHTML = "";
    this.weatherChipEl.appendChild(Icons.weather(chip.iconKey, 12));
    const span = document.createElement("span");
    span.textContent = chip.text;
    this.weatherChipEl.appendChild(span);
  }

  public setRadioState(active: boolean, playing: boolean, trackLabel?: string): void {
    const wasActive = this.radioActive;
    this.radioActive = active;
    if (!active) {
      this.hideRadioPopoverImmediate();
    } else if (!wasActive && (this.radioLaunchPending || this.radioHovered)) {
      this.radioLaunchPending = false;
      this.showRadioPopover();
    }
    this.radioTileBtn.classList.toggle("active", active);
    this.radioTileBtn.classList.toggle("playing", playing);
    this.radioTileBtn.setAttribute("aria-pressed", String(playing));
    this.radioTileBtn.title = playing
      ? "Pandora Radio Playing (hover for controls, click to pause, right-click for settings)"
      : active
        ? "Pandora Radio Paused (hover for controls, click to play, right-click for settings)"
        : "Launch Pandora Radio (right-click for settings)";

    this.syncRadioMiniTrack(playing, trackLabel);
  }

  private syncRadioMiniTrack(playing: boolean, trackLabel?: string): void {
    const trimmed = trackLabel?.trim() ?? "";
    if (!playing || trimmed === "") {
      this.trackTickerTimer.clear();
      this.trackTicker.clear();
      this.radioMiniTrackBtn.classList.remove("is-scrolling");
      this.radioMiniTrackBtn.classList.add("hidden");
      return;
    }

    const reducedMotion = this.prefersReducedMotion();
    const trackChanged = this.trackTicker.setText(trimmed);
    const shouldScroll = this.trackTicker.isOverflowing && !reducedMotion;

    this.radioMiniTrackBtn.classList.remove("hidden");
    this.radioMiniTrackBtn.classList.toggle("is-scrolling", shouldScroll);
    this.radioMiniTrackBtn.title = `Now playing: ${trimmed} (hover to pause, click for Radio controls)`;
    this.radioMiniTrackBtn.setAttribute("aria-label", `Now playing: ${trimmed}`);

    if (reducedMotion) {
      this.trackTickerTimer.clear();
      this.radioMiniTrackBtn.textContent = trimmed;
      return;
    }

    if (!trackChanged && this.trackTickerTimer.isActive()) {
      return;
    }

    this.renderTrackTickerFrame();
    if (!shouldScroll || this.trackTickerPaused) {
      this.trackTickerTimer.clear();
      return;
    }
    const delayMs = trackChanged ? TICKER_INITIAL_DWELL_MS : this.trackTicker.nextDelayMs();
    this.scheduleTrackTickerTick(delayMs);
  }

  private prefersReducedMotion(): boolean {
    return window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? false;
  }

  private renderTrackTickerFrame(): void {
    this.radioMiniTrackBtn.textContent = this.trackTicker.currentFrame();
  }

  private scheduleTrackTickerTick(delayMs: number): void {
    this.trackTickerTimer.clear();
    if (!this.trackTicker.isOverflowing || this.trackTickerPaused || this.prefersReducedMotion()) {
      return;
    }
    this.trackTickerTimer.schedule(delayMs, () => {
      this.trackTicker.step();
      this.renderTrackTickerFrame();
      this.scheduleTrackTickerTick(this.trackTicker.nextDelayMs());
    });
  }

  private pauseTrackTicker(): void {
    this.trackTickerPaused = true;
    this.trackTickerTimer.clear();
  }

  private resumeTrackTicker(): void {
    this.trackTickerPaused = false;
    if (
      this.radioMiniTrackBtn.classList.contains("hidden") ||
      !this.trackTicker.isOverflowing ||
      this.prefersReducedMotion()
    ) {
      return;
    }
    const delayMs = this.trackTicker.isAtStart
      ? TICKER_INITIAL_DWELL_MS
      : this.trackTicker.nextDelayMs();
    this.scheduleTrackTickerTick(delayMs);
  }

  public getActiveTab(): WorkbenchTab {
    return this.activeTab;
  }

  private scaleWidthForTabTransition(prevTab: WorkbenchTab, nextTab: WorkbenchTab): void {
    const wasCompact = prevTab === "chat";
    const isCompact = nextTab === "chat";
    if (wasCompact === isCompact) {
      return;
    }
    const parsedWidth = Number.parseFloat(this.el.style.width);
    const fallbackWidth = wasCompact ? DEFAULT_CHAT_WIDTH : DEFAULT_WIDE_WIDTH;
    const curW =
      this.el.offsetWidth > 0
        ? this.el.offsetWidth
        : Number.isFinite(parsedWidth) && parsedWidth > 0
          ? parsedWidth
          : fallbackWidth;
    const maxW = Math.max(MIN_WIDE_WIDTH, Math.floor(window.innerWidth * 0.94));
    const nextW = isCompact
      ? Math.min(maxW, Math.max(MIN_CHAT_WIDTH, Math.round(curW / 2)))
      : Math.min(maxW, Math.max(MIN_WIDE_WIDTH, Math.round(curW * 2)));
    this.el.style.width = `${nextW}px`;
    if (this.pinnedPos) {
      this.setPosition(this.pinnedPos[0], this.pinnedPos[1]);
    }
  }

  public setTabVisible(tab: WorkbenchTab, visible: boolean): void {
    const btn = this.navButtons.get(tab);
    if (btn) {
      btn.classList.toggle("hidden", !visible);
    }
    if (!visible && this.activeTab === tab) {
      this.setActiveTab("chat");
    }
  }

  public setActiveTab(tab: WorkbenchTab): void {
    if (this.activeTab === tab) {
      return;
    }
    const prevTab = this.activeTab;
    this.activeTab = tab;
    this.scaleWidthForTabTransition(prevTab, tab);
    this.syncTabChrome();
    this.handlers.onTabChange?.(tab);
    this.handlers.onLayoutChange?.();
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public open(tab?: WorkbenchTab): void {
    if (tab !== undefined && tab !== this.activeTab) {
      const prevTab = this.activeTab;
      this.activeTab = tab;
      this.scaleWidthForTabTransition(prevTab, tab);
      this.syncTabChrome();
      this.handlers.onTabChange?.(tab);
    } else if (tab !== undefined) {
      this.syncTabChrome();
      this.handlers.onTabChange?.(tab);
    }
    if (!this.isVisible()) {
      this.el.classList.remove("hidden");
    }
    this.handlers.onLayoutChange?.();
  }

  public close(): void {
    if (!this.isVisible()) {
      return;
    }
    this.hideRadioPopoverImmediate();
    this.el.classList.add("hidden");
    this.handlers.onLayoutChange?.();
  }

  public toggle(tab?: WorkbenchTab): void {
    if (this.isVisible() && (tab === undefined || this.activeTab === tab)) {
      this.close();
      return;
    }
    this.open(tab);
  }

  public setPosition(x: number, y: number): void {
    const fallbackW = this.activeTab === "chat" ? DEFAULT_CHAT_WIDTH : DEFAULT_WIDE_WIDTH;
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : fallbackW;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : DEFAULT_HEIGHT;
    const clampedX = Math.max(8, Math.min(Math.round(x), Math.max(8, window.innerWidth - w - 8)));
    const clampedY = Math.max(8, Math.min(Math.round(y), Math.max(8, window.innerHeight - h - 8)));
    this.pinnedPos = [clampedX, clampedY];
    this.el.style.left = `${clampedX}px`;
    this.el.style.top = `${clampedY}px`;
  }

  public anchorTo(mascotX: number, mascotY: number): void {
    if (this.dragging) {
      return;
    }
    if (this.pinnedPos) {
      this.setPosition(this.pinnedPos[0], this.pinnedPos[1]);
      return;
    }
    if (!this.isVisible()) {
      return;
    }
    const fallbackW = this.activeTab === "chat" ? DEFAULT_CHAT_WIDTH : DEFAULT_WIDE_WIDTH;
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : fallbackW;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : DEFAULT_HEIGHT;
    const idealLeft = mascotX - w - 24;
    const left = idealLeft >= 16 ? idealLeft : Math.min(window.innerWidth - w - 16, mascotX + 132);
    const top = Math.max(16, Math.min(mascotY - h + 48, window.innerHeight - h - 16));
    this.setPosition(left, top);
  }

  private buildTitlebar(): {
    titlebarEl: HTMLElement;
    breadcrumbEl: HTMLElement;
    quitBtn: HTMLButtonElement;
    closeBtn: HTMLButtonElement;
  } {
    const titlebarEl = document.createElement("header");
    titlebarEl.className = "wb-titlebar";

    const left = document.createElement("div");
    left.className = "wb-title-left";

    const brandMark = document.createElement("span");
    brandMark.className = "wb-brand-mark";
    brandMark.appendChild(Icons.sparkles(13));

    const brandName = document.createElement("span");
    brandName.className = "wb-brand-name";
    brandName.textContent = "Word Gremlin";

    const sep = document.createElement("span");
    sep.className = "wb-title-sep";
    sep.textContent = "/";

    const breadcrumbEl = document.createElement("span");
    breadcrumbEl.className = "wb-title-crumb";
    breadcrumbEl.textContent = TAB_TITLES.chat;

    left.appendChild(brandMark);
    left.appendChild(brandName);
    left.appendChild(sep);
    left.appendChild(breadcrumbEl);

    const ctrls = document.createElement("div");
    ctrls.className = "wb-title-ctrls";

    const quitBtn = document.createElement("button");
    quitBtn.type = "button";
    quitBtn.className = "wg-win-ctrl wg-win-ctrl-quit";
    quitBtn.title = "Quit Word Gremlin";
    quitBtn.setAttribute("aria-label", "Quit Word Gremlin");
    quitBtn.appendChild(Icons.power(12));
    quitBtn.onclick = () => this.handlers.onQuitApp?.();

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "wg-win-ctrl wg-win-ctrl-close";
    closeBtn.title = "Hide Word Gremlin";
    closeBtn.setAttribute("aria-label", "Hide Word Gremlin");
    closeBtn.appendChild(Icons.close(12));
    closeBtn.onclick = () => this.close();

    ctrls.appendChild(quitBtn);
    ctrls.appendChild(closeBtn);

    titlebarEl.appendChild(left);
    titlebarEl.appendChild(ctrls);
    return { titlebarEl, breadcrumbEl, quitBtn, closeBtn };
  }

  private buildRail(): {
    railEl: HTMLElement;
    radioTileBtn: HTMLButtonElement;
    radioPopoverEl: HTMLElement;
  } {
    const railEl = document.createElement("nav");
    railEl.className = "wb-rail";
    railEl.setAttribute("aria-label", "Primary navigation");

    const topGroup = document.createElement("div");
    topGroup.className = "wb-rail-group";

    const items: Array<{ tab: WorkbenchTab; label: string; icon: () => SVGSVGElement }> = [
      { tab: "chat", label: "Chat", icon: () => Icons.chat(16) },
      { tab: "proofread", label: "Proofread", icon: () => Icons.proofread(16) },
      { tab: "bench", label: "Bench", icon: () => Icons.bench(16) },
      { tab: "settings", label: "Settings", icon: () => Icons.gear(16) },
    ];

    for (const item of items) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "wb-nav-btn";
      btn.dataset.tab = item.tab;
      btn.setAttribute("aria-label", item.label);
      btn.appendChild(item.icon());
      const lbl = document.createElement("span");
      lbl.className = "wb-nav-label";
      lbl.textContent = item.label;
      btn.appendChild(lbl);
      btn.onclick = () => this.setActiveTab(item.tab);
      this.navButtons.set(item.tab, btn);
      topGroup.appendChild(btn);
    }

    const bottomGroup = document.createElement("div");
    bottomGroup.className = "wb-rail-bottom";

    const radioTileBtn = document.createElement("button");
    radioTileBtn.type = "button";
    radioTileBtn.className = "wb-radio-tile";
    radioTileBtn.setAttribute("aria-label", "Pandora Radio");
    radioTileBtn.setAttribute("aria-pressed", "false");
    radioTileBtn.title = "Launch Pandora Radio (right-click for settings)";

    const iconWrap = document.createElement("span");
    iconWrap.className = "wb-radio-tile-icon";
    iconWrap.appendChild(Icons.music(16));

    const eqWrap = document.createElement("span");
    eqWrap.className = "wb-eq";
    eqWrap.setAttribute("aria-hidden", "true");
    for (let i = 0; i < 3; i += 1) {
      const bar = document.createElement("span");
      bar.className = "wb-eq-bar";
      eqWrap.appendChild(bar);
    }

    const radioLbl = document.createElement("span");
    radioLbl.className = "wb-nav-label";
    radioLbl.textContent = "Radio";

    radioTileBtn.appendChild(iconWrap);
    radioTileBtn.appendChild(eqWrap);
    radioTileBtn.appendChild(radioLbl);

    const radioPopoverEl = document.createElement("div");
    radioPopoverEl.className = "wb-radio-popover hidden";
    radioPopoverEl.setAttribute("role", "region");
    radioPopoverEl.setAttribute("aria-label", "Pandora Radio Controls");

    radioTileBtn.addEventListener("mouseenter", () => {
      this.radioHovered = true;
      this.showRadioPopover();
    });
    radioTileBtn.addEventListener("mouseleave", () => {
      this.radioHovered = false;
      this.scheduleRadioPopoverHide();
    });
    radioTileBtn.onclick = () => {
      if (this.radioActive) {
        this.radioPinned = !this.radioPinned;
        if (this.radioPinned) {
          this.showRadioPopover();
        } else {
          this.hideRadioPopoverImmediate();
        }
      } else {
        this.radioLaunchPending = true;
      }
      this.handlers.onRadioToggle?.();
    };
    radioTileBtn.addEventListener("contextmenu", (ev) => {
      ev.preventDefault();
      this.hideRadioPopoverImmediate();
      this.handlers.onOpenRadioSettings?.();
    });

    radioPopoverEl.addEventListener("mouseenter", () => this.showRadioPopover());
    radioPopoverEl.addEventListener("mouseleave", () => this.scheduleRadioPopoverHide());

    bottomGroup.appendChild(radioTileBtn);
    railEl.appendChild(topGroup);
    railEl.appendChild(bottomGroup);
    return { railEl, radioTileBtn, radioPopoverEl };
  }

  private buildStatusBar(): {
    barEl: HTMLElement;
    llmDotEl: HTMLElement;
    llmLabelEl: HTMLElement;
    ttsChipEl: HTMLElement;
    weatherChipEl: HTMLButtonElement;
    radioMiniTrackBtn: HTMLButtonElement;
    versionBtn: HTMLButtonElement;
  } {
    const barEl = document.createElement("footer");
    barEl.className = "wb-statusbar";

    const left = document.createElement("div");
    left.className = "wb-status-left";

    const llmWrap = document.createElement("span");
    llmWrap.className = "wb-status-item";
    const llmDotEl = document.createElement("span");
    llmDotEl.className = "wb-status-dot";
    const llmLabelEl = document.createElement("span");
    llmLabelEl.className = "wb-status-label";
    llmLabelEl.textContent = "Idle";
    llmWrap.appendChild(llmDotEl);
    llmWrap.appendChild(llmLabelEl);

    const ttsChipEl = document.createElement("span");
    ttsChipEl.className = "wb-status-chip hidden";

    const weatherChipEl = document.createElement("button");
    weatherChipEl.type = "button";
    weatherChipEl.className = "wb-weather-chip hidden";
    weatherChipEl.addEventListener("mouseenter", () => this.weatherOpenCallback?.());
    weatherChipEl.addEventListener("mouseleave", () => this.weatherLeaveCallback?.());
    weatherChipEl.addEventListener("focus", () => this.weatherOpenCallback?.());
    weatherChipEl.addEventListener("blur", () => this.weatherLeaveCallback?.());

    left.appendChild(llmWrap);
    left.appendChild(ttsChipEl);
    left.appendChild(weatherChipEl);

    const right = document.createElement("div");
    right.className = "wb-status-right";

    const radioMiniTrackBtn = document.createElement("button");
    radioMiniTrackBtn.type = "button";
    radioMiniTrackBtn.className = "wb-status-track hidden";
    this.bag.listen(radioMiniTrackBtn, "mouseenter", () => this.pauseTrackTicker());
    this.bag.listen(radioMiniTrackBtn, "mouseleave", () => this.resumeTrackTicker());
    this.bag.listen(radioMiniTrackBtn, "focus", () => this.pauseTrackTicker());
    this.bag.listen(radioMiniTrackBtn, "blur", () => this.resumeTrackTicker());
    radioMiniTrackBtn.onclick = () => {
      this.radioPinned = !this.radioPinned;
      if (this.radioPinned) {
        this.showRadioPopover();
      } else {
        this.hideRadioPopoverImmediate();
      }
    };

    const versionBtn = document.createElement("button");
    versionBtn.type = "button";
    versionBtn.className = "wb-status-version";
    versionBtn.textContent = "About";
    versionBtn.title = "Credits & Version";
    versionBtn.onclick = () => this.handlers.onToggleAbout?.();

    right.appendChild(radioMiniTrackBtn);
    right.appendChild(versionBtn);

    barEl.appendChild(left);
    barEl.appendChild(right);
    return {
      barEl,
      llmDotEl,
      llmLabelEl,
      ttsChipEl,
      weatherChipEl,
      radioMiniTrackBtn,
      versionBtn,
    };
  }

  private showRadioPopover(): void {
    if (!this.radioActive) {
      return;
    }
    this.radioHideTimer.clear();
    this.radioPopoverEl.classList.remove("hidden");
  }

  private scheduleRadioPopoverHide(): void {
    if (this.radioPinned) {
      return;
    }
    this.radioHideTimer.schedule(220, () => {
      this.radioPopoverEl.classList.add("hidden");
    });
  }

  private hideRadioPopoverImmediate(): void {
    this.radioPinned = false;
    this.radioHideTimer.clear();
    this.radioPopoverEl.classList.add("hidden");
  }

  private syncTabChrome(): void {
    this.breadcrumbEl.textContent = TAB_TITLES[this.activeTab];

    for (const [tab, btn] of this.navButtons.entries()) {
      const isActive = tab === this.activeTab;
      btn.classList.toggle("active", isActive);
      btn.setAttribute("aria-current", isActive ? "page" : "false");
    }
    for (const [tab, pane] of this.panes.entries()) {
      pane.classList.toggle("hidden", tab !== this.activeTab);
    }
  }

  private bindGlobalShortcuts(): void {
    this.bag.listen(window, "keydown", (kev) => {
      if (kev.key === "Escape" && this.radioPinned) {
        this.hideRadioPopoverImmediate();
      }
    });
    this.bag.listen(window, "pointerdown", (ev) => {
      if (!this.radioPinned) {
        return;
      }
      const target = ev.target instanceof Node ? ev.target : null;
      if (
        target &&
        !this.radioPopoverEl.contains(target) &&
        !this.radioTileBtn.contains(target) &&
        !this.radioMiniTrackBtn.contains(target)
      ) {
        this.hideRadioPopoverImmediate();
      }
    });
  }

  private bindDrag(handleEl: HTMLElement, ignoreEls: readonly HTMLElement[]): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;

    const onMove = (ev: MouseEvent) => {
      if (!this.dragging) {
        return;
      }
      const dx = ev.clientX - startX;
      const dy = ev.clientY - startY;
      this.setPosition(origLeft + dx, origTop + dy);
      this.handlers.onLayoutChange?.();
    };

    const onUp = () => {
      if (!this.dragging) {
        return;
      }
      this.dragging = false;
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      if (this.pinnedPos) {
        this.handlers.onPositionCommit?.(this.pinnedPos[0], this.pinnedPos[1]);
      }
      this.handlers.onLayoutChange?.();
    };

    this.bag.listen(handleEl, "mousedown", (mev) => {
      if (mev.button !== 0) {
        return;
      }
      const target = mev.target instanceof Node ? mev.target : null;
      if (target && ignoreEls.some((el) => el.contains(target))) {
        return;
      }
      mev.preventDefault();
      const rect = this.el.getBoundingClientRect();
      this.dragging = true;
      startX = mev.clientX;
      startY = mev.clientY;
      origLeft = rect.left;
      origTop = rect.top;
      this.handlers.onLayoutChange?.();
      window.addEventListener("mousemove", onMove, { signal: this.bag.signal });
      window.addEventListener("mouseup", onUp, { signal: this.bag.signal });
    });
  }
}
