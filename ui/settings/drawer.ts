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
import { LogsSection } from "./logs_section";
import { McpSection } from "./mcp_section";
import { ProofreadSection } from "./proofread_section";
import { RadioSection } from "./radio_section";
import { SpeedsSection } from "./speeds_section";
import { ThemeSection } from "./theme_section";
import { TtsSection } from "./tts_section";
import type { ConfigHandlers } from "./ui_helpers";
import { WeatherSection } from "./weather_section";

type SettingsCategory =
  "general" | "theme" | "models" | "proofread" | "voice" | "connections" | "logs";

interface CategoryDef {
  id: SettingsCategory;
  label: string;
  subtitle: string;
  sections: () => HTMLElement[];
}

export class ConfigDrawer {
  private scrolling = false;
  private scrollIdleTimer: number | null = null;
  private readonly bag = new DisposableBag();
  private aboutOverlayEl!: HTMLElement;
  private aboutTitleEl: HTMLElement | null = null;
  private currentVersion = "";
  private activeCategory: SettingsCategory = "general";

  private generalSection!: GeneralSection;
  private proofreadSection!: ProofreadSection;
  private mcpSection!: McpSection;
  private llmSection!: LlmSection;
  private ttsSection!: TtsSection;
  private radioSection!: RadioSection;
  private weatherSection!: WeatherSection;
  private themeSection!: ThemeSection;
  private speedsSection!: SpeedsSection;
  private logsSection!: LogsSection;

  private readonly navButtons = new Map<SettingsCategory, HTMLButtonElement>();
  private readonly categoryPanes = new Map<SettingsCategory, HTMLElement>();
  private readonly el: HTMLElement;
  private readonly handlers: ConfigHandlers;
  private readonly onVersionReady: ((version: string) => void) | undefined;

  constructor(
    el: HTMLElement,
    handlers: ConfigHandlers,
    onVersionReady?: (version: string) => void,
  ) {
    this.el = el;
    this.handlers = handlers;
    this.onVersionReady = onVersionReady;
    this.render();
  }

  public dispose(): void {
    if (this.scrollIdleTimer !== null) {
      window.clearTimeout(this.scrollIdleTimer);
      this.scrollIdleTimer = null;
    }
    this.bag.dispose();
  }

  public isScrollingActive(): boolean {
    return this.scrolling;
  }

  public getExtraHitRects(): { x: number; y: number; width: number; height: number }[] {
    return this.generalSection.getExtraHitRects();
  }

  public getAboutOverlayEl(): HTMLElement {
    return this.aboutOverlayEl;
  }

  public toggleAbout(): void {
    if (this.aboutOverlayEl.classList.contains("hidden")) {
      this.showAbout();
    } else {
      this.hideAbout();
    }
  }

  public showAbout(): void {
    if (this.aboutTitleEl) {
      this.aboutTitleEl.textContent =
        this.currentVersion !== "" ? `Word Gremlin ${this.currentVersion}` : "Word Gremlin";
    }
    this.aboutOverlayEl.classList.remove("hidden");
  }

  public hideAbout(): void {
    this.aboutOverlayEl.classList.add("hidden");
  }

  public onTabDeactivated(): void {
    this.generalSection.closeSkinPicker(false);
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
    if (this.scrolling) {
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

  public openCategory(cat: SettingsCategory): void {
    this.setCategory(cat);
  }

  private setCategory(cat: SettingsCategory): void {
    this.activeCategory = cat;
    this.generalSection.closeSkinPicker(false);
    for (const [id, btn] of this.navButtons.entries()) {
      const active = id === cat;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-current", active ? "page" : "false");
    }
    for (const [id, pane] of this.categoryPanes.entries()) {
      pane.classList.toggle("hidden", id !== cat);
    }
    if (cat === "logs") {
      void this.logsSection.refresh();
    }
  }

  private render(): void {
    this.el.innerHTML = "";
    this.aboutOverlayEl = this.buildAboutOverlay();

    void getVersion()
      .then((v) => {
        this.currentVersion = `v${v}`;
        if (this.aboutTitleEl) {
          this.aboutTitleEl.textContent = `Word Gremlin ${this.currentVersion}`;
        }
        this.onVersionReady?.(this.currentVersion);
      })
      .catch((err) => logIpcError("getVersion", err));

    this.generalSection = new GeneralSection(this.handlers);
    this.proofreadSection = new ProofreadSection(this.handlers);
    this.mcpSection = new McpSection(this.handlers);
    this.llmSection = new LlmSection(this.handlers);
    this.ttsSection = new TtsSection(this.handlers);
    this.radioSection = new RadioSection(this.handlers);
    this.weatherSection = new WeatherSection(this.handlers);
    this.themeSection = new ThemeSection(this.handlers);
    this.speedsSection = new SpeedsSection(this.handlers);
    this.logsSection = new LogsSection();

    const categories: CategoryDef[] = [
      {
        id: "general",
        label: "General & Skins",
        subtitle: "Mascot skin, scale, clipboard inspector, and animation speeds.",
        sections: () => [this.generalSection.details, this.speedsSection.details],
      },
      {
        id: "theme",
        label: "Theme & Colors",
        subtitle: "HSV hue cycle and custom accent palette overrides.",
        sections: () => [this.themeSection.details],
      },
      {
        id: "models",
        label: "Models & LLM",
        subtitle: "Local sidecar runtime, active model profile, and download manager.",
        sections: () => [this.llmSection.details],
      },
      {
        id: "proofread",
        label: "Proofread & Ranker",
        subtitle: "Deterministic spellcheck, Smart Ranker (Decima), and Deep Pass options.",
        sections: () => [this.proofreadSection.details],
      },
      {
        id: "voice",
        label: "Voice & TTS",
        subtitle: "Local Pocket TTS voice selection, speed, and expressive speech settings.",
        sections: () => [this.ttsSection.details],
      },
      {
        id: "connections",
        label: "Connections",
        subtitle: "MCP tool servers, web access, local weather, and Pandora radio daemon.",
        sections: () => [
          this.mcpSection.details,
          this.weatherSection.details,
          this.radioSection.details,
        ],
      },
      {
        id: "logs",
        label: "Logs",
        subtitle: "Recent MCP tool calls, timings, and output previews.",
        sections: () => [this.logsSection.el],
      },
    ];

    const layout = document.createElement("div");
    layout.className = "wb-settings-layout";

    const sidebar = document.createElement("aside");
    sidebar.className = "wb-settings-nav";
    sidebar.setAttribute("aria-label", "Settings categories");

    const navHeading = document.createElement("div");
    navHeading.className = "wb-settings-nav-title";
    navHeading.textContent = "Settings";
    sidebar.appendChild(navHeading);

    const contentWrap = document.createElement("div");
    contentWrap.className = "wb-settings-content";

    const scrollBody = document.createElement("div");
    scrollBody.className = "wb-settings-scroll";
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

    for (const cat of categories) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "wb-settings-nav-btn";
      btn.textContent = cat.label;
      btn.onclick = () => this.setCategory(cat.id);
      this.navButtons.set(cat.id, btn);
      sidebar.appendChild(btn);

      const pane = document.createElement("div");
      pane.className = "wb-settings-pane";

      const header = document.createElement("div");
      header.className = "wb-settings-pane-header";
      const h2 = document.createElement("h2");
      h2.className = "wb-view-title";
      h2.textContent = cat.label;
      const sub = document.createElement("p");
      sub.className = "wb-view-subtitle";
      sub.textContent = cat.subtitle;
      header.appendChild(h2);
      header.appendChild(sub);
      pane.appendChild(header);

      const sections = cat.sections();
      for (const sec of sections) {
        if (sec instanceof HTMLDetailsElement) {
          sec.open = true;
        }
        pane.appendChild(sec);
      }
      this.categoryPanes.set(cat.id, pane);
      scrollBody.appendChild(pane);
    }

    const footer = document.createElement("div");
    footer.className = "wb-settings-footer";
    const mkBtn = (label: string, fn: () => Promise<void>, icon?: SVGSVGElement) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "wg-btn wg-btn-ghost";
      if (icon) {
        b.appendChild(icon);
      }
      b.appendChild(document.createTextNode(label));
      b.onclick = () => void fn();
      footer.appendChild(b);
    };
    mkBtn("Sample Check", this.handlers.onQuickInspect);
    mkBtn("Unload LLM", this.handlers.onStopSidecar);

    contentWrap.appendChild(scrollBody);
    contentWrap.appendChild(footer);

    layout.appendChild(sidebar);
    layout.appendChild(contentWrap);
    this.el.appendChild(layout);
    this.setCategory(this.activeCategory);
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
    closeBtn.className = "wg-win-ctrl wg-win-ctrl-close";
    closeBtn.title = "Close Credits";
    closeBtn.setAttribute("aria-label", "Close Credits");
    closeBtn.appendChild(Icons.close(12));
    closeBtn.onclick = () => this.hideAbout();
    head.appendChild(title);
    head.appendChild(closeBtn);
    card.appendChild(head);

    const meta = document.createElement("div");
    meta.className = "about-meta";
    meta.textContent = `Built ${__BUILD_DATE__} • Maintainers & Devs: Humiditron & Gemini`;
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
        "Thank you to the engineers & researchers behind Gemini and the developer tools that made building Word Gremlin possible.",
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
    benchBtn.className = "wg-btn wg-btn-ghost";
    benchBtn.title = "Open runtime TTS, Ranker & LLM benchmarks";
    benchBtn.appendChild(Icons.bench(12));
    benchBtn.appendChild(document.createTextNode("Benchmarks"));
    benchBtn.onclick = () => {
      this.hideAbout();
      this.handlers.onOpenBench?.();
    };

    const doneBtn = document.createElement("button");
    doneBtn.type = "button";
    doneBtn.className = "wg-btn wg-btn-primary";
    doneBtn.textContent = "Close";
    doneBtn.onclick = () => this.hideAbout();

    footerActions.appendChild(benchBtn);
    footerActions.appendChild(doneBtn);
    footer.appendChild(note);
    footer.appendChild(footerActions);
    card.appendChild(footer);

    overlay.appendChild(card);
    return overlay;
  }
}
