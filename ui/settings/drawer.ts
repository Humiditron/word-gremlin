import { getVersion } from "@tauri-apps/api/app";

declare const __BUILD_DATE__: string;

import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import { DisposableBag } from "../lifecycle";
import type {
  LlmSettings,
  McpOverview,
  ModelDownloadProgress,
  ModelProfileStatus,
  RadioSettings,
  ThemeColorSettings,
  TtsDownloadProgress,
  TtsStatus,
  WeatherSettings,
} from "../types";
import { GeneralSection } from "./general_section";
import { LlmSection } from "./llm_section";
import { McpSection } from "./mcp_section";
import { RadioSection } from "./radio_section";
import { SpeedsSection } from "./speeds_section";
import { ThemeSection } from "./theme_section";
import { TtsSection } from "./tts_section";
import type { ConfigHandlers } from "./ui_helpers";
import { WeatherSection } from "./weather_section";

export class ConfigDrawer {
  private pinnedPos: [number, number] | null = null;
  private dragging = false;
  private scrolling = false;
  private scrollIdleTimer: number | null = null;
  private bag = new DisposableBag();
  private aboutOverlayEl: HTMLElement | null = null;
  private aboutTitleEl: HTMLElement | null = null;
  private currentVersion = "";

  private generalSection!: GeneralSection;
  private mcpSection!: McpSection;
  private llmSection!: LlmSection;
  private ttsSection!: TtsSection;
  private radioSection!: RadioSection;
  private weatherSection!: WeatherSection;
  private themeSection!: ThemeSection;
  private speedsSection!: SpeedsSection;

  private el: HTMLElement;
  private handlers: ConfigHandlers;

  constructor(el: HTMLElement, handlers: ConfigHandlers) {
    this.el = el;
    this.handlers = handlers;
    this.render();
  }

  public setPosition(x: number, y: number): void {
    this.pinnedPos = [x, y];
  }

  public anchorTo(
    ox: number,
    oy: number,
    chatRect?: { left: number; right: number; top: number } | null,
  ): void {
    if (this.dragging) {
      return;
    }
    if (this.pinnedPos) {
      const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 344;
      const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 480;
      const clampedX = Math.max(8, Math.min(this.pinnedPos[0], window.innerWidth - w - 8));
      const clampedY = Math.max(8, Math.min(this.pinnedPos[1], window.innerHeight - h - 8));
      this.el.style.left = `${clampedX}px`;
      this.el.style.top = `${clampedY}px`;
      return;
    }
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 344;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 480;
    let left = ox + 140;
    let top = Math.max(8, Math.min(oy - 80, window.innerHeight - h - 8));
    if (chatRect) {
      const rightCandidate = Math.round(chatRect.right);
      if (rightCandidate + w <= window.innerWidth - 8) {
        left = rightCandidate;
      } else {
        left = Math.round(chatRect.left - w);
      }
      top = Math.max(8, Math.min(Math.round(chatRect.top), window.innerHeight - h - 8));
    }
    if (left < 8) {
      left = Math.min(window.innerWidth - w - 8, ox + 140);
    }
    this.el.style.left = `${left}px`;
    this.el.style.top = `${top}px`;
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public isScrollingActive(): boolean {
    return this.scrolling;
  }

  public getExtraHitRects(): { x: number; y: number; width: number; height: number }[] {
    return this.generalSection.getExtraHitRects();
  }

  public async open(): Promise<void> {
    this.el.classList.remove("hidden");
    await this.generalSection.refreshSkins();
  }

  public close(): void {
    this.hideAbout();
    this.generalSection.closeSkinPicker(false);
    this.el.classList.add("hidden");
  }

  private showAbout(): void {
    if (!this.aboutOverlayEl) {
      return;
    }
    if (this.aboutTitleEl) {
      this.aboutTitleEl.textContent =
        this.currentVersion !== "" ? `Word Gremlin ${this.currentVersion}` : "Word Gremlin";
    }
    this.aboutOverlayEl.classList.remove("hidden");
  }

  private hideAbout(): void {
    this.aboutOverlayEl?.classList.add("hidden");
  }

  public async toggle(): Promise<void> {
    if (this.isVisible()) {
      this.close();
    } else {
      await this.open();
    }
  }

  public setActiveSkin(skinId: string): void {
    this.generalSection.setActiveSkin(skinId);
  }

  public setSkinScalesMap(scales: Record<string, number>): void {
    this.generalSection.setSkinScalesMap(scales);
  }

  public setSkinMetrics(skinId: string, nativeWidth: number, nativeHeight: number): void {
    this.generalSection.setSkinMetrics(skinId, nativeWidth, nativeHeight);
  }

  public setClipboardWatch(enabled: boolean): void {
    this.generalSection.setClipboardWatch(enabled);
  }

  public setAutoPaste(enabled: boolean): void {
    this.generalSection.setAutoPaste(enabled);
  }

  public setAllowWeb(allow: boolean): void {
    this.mcpSection.setAllowWeb(allow);
  }

  public setMcpOverview(overview: McpOverview): void {
    this.mcpSection.setOverview(overview);
  }

  public setBubbleAutoHide(seconds: number): void {
    this.generalSection.setBubbleAutoHide(seconds);
  }

  public setLlmSettings(settings: LlmSettings): void {
    this.llmSection.setLlmSettings(settings);
  }

  public setTtsLoading(loading: boolean, message?: string): void {
    this.ttsSection.setTtsLoading(loading, message);
  }

  public setActiveSpeakId(id: string | null): void {
    this.ttsSection.setActiveSpeakId(id);
  }

  public setTtsStatus(status: TtsStatus): void {
    this.ttsSection.setTtsStatus(status);
  }

  public setThemeColor(settings: ThemeColorSettings): void {
    this.themeSection.setThemeColor(settings);
  }

  public syncLiveHue(hue: number): void {
    if (!this.isVisible() || this.scrolling) {
      return;
    }
    this.themeSection.syncLiveHue(hue);
  }

  public setModelProfiles(profiles: ModelProfileStatus[]): void {
    this.llmSection.setModelProfiles(profiles);
  }

  public updateDownloadProgress(prog: ModelDownloadProgress): void {
    this.llmSection.updateDownloadProgress(prog);
  }

  public updateTtsDownloadProgress(prog: TtsDownloadProgress): void {
    this.ttsSection.updateTtsDownloadProgress(prog);
  }

  public setRadioSettings(settings: RadioSettings): void {
    this.radioSection.setRadioSettings(settings);
  }

  public setWeatherSettings(settings: WeatherSettings): void {
    this.weatherSection.setWeatherSettings(settings);
  }

  public setStateFpsMap(map: Record<string, number>): void {
    this.speedsSection.setStateFpsMap(map);
  }

  public async refreshSkins(): Promise<void> {
    await this.generalSection.refreshSkins();
  }

  private render(): void {
    this.el.innerHTML = "";

    const header = document.createElement("div");
    header.className = "chat-header";
    const titleWrap = document.createElement("span");
    titleWrap.className = "config-title-wrap";
    const title = document.createElement("span");
    title.className = "chat-title";
    title.style.display = "inline-flex";
    title.style.alignItems = "center";
    title.style.gap = "5px";
    title.appendChild(Icons.gear(12));
    title.appendChild(document.createTextNode("Settings & Speeds"));
    const versionBadge = document.createElement("button");
    versionBadge.type = "button";
    versionBadge.className = "config-version";
    versionBadge.title = "Credits & Thank You";
    versionBadge.onclick = () => {
      if (this.aboutOverlayEl?.classList.contains("hidden") === true) {
        this.showAbout();
      } else {
        this.hideAbout();
      }
    };
    void getVersion()
      .then((v) => {
        this.currentVersion = `v${v}`;
        versionBadge.textContent = this.currentVersion;
        if (this.aboutTitleEl) {
          this.aboutTitleEl.textContent = `Word Gremlin ${this.currentVersion}`;
        }
      })
      .catch((err) => logIpcError("getVersion", err));
    titleWrap.appendChild(title);
    titleWrap.appendChild(versionBadge);
    const closeBtn = document.createElement("button");
    closeBtn.className = "gremlin-btn";
    closeBtn.textContent = "×";
    closeBtn.onclick = () => {
      this.hideAbout();
      this.generalSection.closeSkinPicker(false);
      this.el.classList.add("hidden");
      this.handlers.onLayoutChange?.();
    };
    header.appendChild(titleWrap);
    header.appendChild(closeBtn);
    this.bindDrag(header, closeBtn, versionBadge);
    this.el.appendChild(header);

    const scrollBody = document.createElement("div");
    scrollBody.className = "config-scroll";
    scrollBody.addEventListener(
      "scroll",
      () => {
        this.scrolling = true;
        this.generalSection.closeSkinPicker(false);
        if (this.scrollIdleTimer !== null) {
          window.clearTimeout(this.scrollIdleTimer);
        }
        this.scrollIdleTimer = window.setTimeout(() => {
          this.scrolling = false;
          this.scrollIdleTimer = null;
        }, 180);
      },
      { passive: true },
    );

    this.generalSection = new GeneralSection(this.handlers);
    this.mcpSection = new McpSection(this.handlers);
    this.llmSection = new LlmSection(this.handlers);
    this.ttsSection = new TtsSection(this.handlers);
    this.radioSection = new RadioSection(this.handlers);
    this.weatherSection = new WeatherSection(this.handlers);
    this.themeSection = new ThemeSection(this.handlers);
    this.speedsSection = new SpeedsSection(this.handlers);

    scrollBody.appendChild(this.generalSection.details);
    scrollBody.appendChild(this.mcpSection.details);
    scrollBody.appendChild(this.llmSection.details);
    scrollBody.appendChild(this.ttsSection.details);
    scrollBody.appendChild(this.radioSection.details);
    scrollBody.appendChild(this.weatherSection.details);
    scrollBody.appendChild(this.themeSection.details);
    scrollBody.appendChild(this.speedsSection.details);
    this.el.appendChild(scrollBody);

    const footer = document.createElement("div");
    footer.className = "config-actions";
    const mkBtn = (label: string, fn: () => Promise<void>, icon?: SVGSVGElement) => {
      const b = document.createElement("button");
      b.className = "gremlin-btn";
      if (icon) {
        b.style.display = "inline-flex";
        b.style.alignItems = "center";
        b.style.gap = "4px";
        b.appendChild(icon);
      }
      b.appendChild(document.createTextNode(label));
      b.onclick = () => void fn();
      footer.appendChild(b);
    };
    mkBtn("Sample", this.handlers.onQuickInspect);
    mkBtn("Logs", this.handlers.onShowLogs, Icons.clipboard(11));
    mkBtn("Unload LLM", this.handlers.onStopSidecar);
    mkBtn("Quit", this.handlers.onQuitApp);
    this.el.appendChild(footer);
    this.el.appendChild(this.buildAboutOverlay());
  }

  private buildAboutOverlay(): HTMLElement {
    const overlay = document.createElement("div");
    overlay.className = "about-overlay hidden";
    overlay.addEventListener("click", (ev) => {
      if (ev.target === overlay) {
        this.hideAbout();
      }
    });

    const card = document.createElement("div");
    card.className = "about-card";

    const head = document.createElement("div");
    head.className = "about-header";
    const title = document.createElement("span");
    title.className = "chat-title";
    title.textContent =
      this.currentVersion !== "" ? `Word Gremlin ${this.currentVersion}` : "Word Gremlin";
    this.aboutTitleEl = title;

    const closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "gremlin-btn";
    closeBtn.textContent = "×";
    closeBtn.onclick = () => this.hideAbout();
    head.appendChild(title);
    head.appendChild(closeBtn);
    card.appendChild(head);

    const meta = document.createElement("div");
    meta.className = "about-meta";
    meta.textContent = `Built ${__BUILD_DATE__} • Maintainers & Devs: Humiditron & Antigravity (Google DeepMind)`;
    card.appendChild(meta);

    const intro = document.createElement("p");
    intro.className = "about-intro";
    intro.textContent =
      "Thank you to the open-source projects, contributors, and AI teams whose work powers Word Gremlin:";
    card.appendChild(intro);

    const list = document.createElement("ul");
    list.className = "about-list";
    const credits: Array<[string, string]> = [
      [
        "Kyutai Labs (Pocket TTS)",
        "Offline neural speech weights (CC BY 4.0) & Rust inference (MIT) via xn-ptts / xn.",
      ],
      [
        "pianobar (libpiano)",
        "Pandora radio protocol & Blowfish-ECB reference ported to pure Rust (MIT).",
      ],
      [
        "Kaikki.org & English Wiktionary",
        "Dictionary & lexicon corpus via wiktextract (CC BY-SA 4.0).",
      ],
      [
        "Google & Google DeepMind Developers",
        "Thank you to the engineers & researchers behind Gemini (Nano Banana 2.1, Omni 1.2 Flash), Antigravity, and the developer tools that made building Word Gremlin possible.",
      ],
      [
        "MET Norway (api.met.no) & OpenStreetMap Nominatim",
        "Global weather forecasts (CC BY 4.0) and optional ZIP/city geocoding (ODbL).",
      ],
      [
        "Agnes AI, Harper, llama.cpp, Tauri & GIMP 3",
        "1K B&W mattes, offline grammar, local LLM runtime, desktop shell, and sprite tooling.",
      ],
    ];
    for (const [name, detail] of credits) {
      const li = document.createElement("li");
      const strong = document.createElement("strong");
      strong.textContent = `${name}: `;
      li.appendChild(strong);
      li.appendChild(document.createTextNode(detail));
      list.appendChild(li);
    }
    card.appendChild(list);

    const footer = document.createElement("div");
    footer.className = "about-footer";
    const note = document.createElement("span");
    note.textContent = "Full licenses & notices: THIRD_PARTY_NOTICES.md";
    const footerActions = document.createElement("div");
    footerActions.className = "about-footer-actions";
    const benchBtn = document.createElement("button");
    benchBtn.type = "button";
    benchBtn.className = "gremlin-btn bench-btn";
    benchBtn.title = "Open runtime TTS & LLM benchmarks";
    const benchSvg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    benchSvg.setAttribute("viewBox", "0 0 24 24");
    benchSvg.setAttribute("width", "12");
    benchSvg.setAttribute("height", "12");
    benchSvg.setAttribute("fill", "none");
    benchSvg.setAttribute("stroke", "currentColor");
    benchSvg.setAttribute("stroke-width", "2");
    benchSvg.setAttribute("stroke-linecap", "round");
    benchSvg.setAttribute("stroke-linejoin", "round");
    const benchPath = document.createElementNS("http://www.w3.org/2000/svg", "path");
    benchPath.setAttribute("d", "M12 14l4-4M3.34 19a10 10 0 1 1 17.32 0");
    benchSvg.appendChild(benchPath);
    benchBtn.appendChild(benchSvg);
    benchBtn.appendChild(document.createTextNode("Benchmarks"));
    benchBtn.onclick = () => {
      this.hideAbout();
      this.handlers.onOpenBench?.();
    };
    const doneBtn = document.createElement("button");
    doneBtn.type = "button";
    doneBtn.className = "gremlin-btn primary";
    doneBtn.textContent = "Close";
    doneBtn.onclick = () => this.hideAbout();
    footerActions.appendChild(benchBtn);
    footerActions.appendChild(doneBtn);
    footer.appendChild(note);
    footer.appendChild(footerActions);
    card.appendChild(footer);

    overlay.appendChild(card);
    this.aboutOverlayEl = overlay;
    return overlay;
  }

  private bindDrag(handle: HTMLElement, closeBtn: HTMLElement, versionBadge: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;
    let dragDetach = false;

    this.bag.listen(handle, "mousedown", (ev: MouseEvent) => {
      if (ev.target === closeBtn || ev.target === versionBadge || ev.button !== 0) {
        return;
      }
      ev.preventDefault();
      this.dragging = true;
      dragDetach = ev.altKey;
      const rect = this.el.getBoundingClientRect();
      startX = ev.clientX;
      startY = ev.clientY;
      origLeft = rect.left;
      origTop = rect.top;
      this.handlers.onLayoutChange?.();
    });

    this.bag.listen(window, "mousemove", (ev: MouseEvent) => {
      if (!this.dragging) {
        return;
      }
      const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : 344;
      const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : 480;
      const prevLeft = this.pinnedPos ? this.pinnedPos[0] : origLeft;
      const prevTop = this.pinnedPos ? this.pinnedPos[1] : origTop;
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

  public dispose(): void {
    if (this.scrollIdleTimer !== null) {
      window.clearTimeout(this.scrollIdleTimer);
      this.scrollIdleTimer = null;
    }
    this.generalSection.dispose();
    this.bag.dispose();
  }
}
