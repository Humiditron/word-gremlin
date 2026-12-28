/*
######################################################
||                                                  ||
||  File:       drawer.ts                           ||
||  Abstract:   Settings drawer shell & tabs.       ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { getVersion } from "@tauri-apps/api/app";

declare const __BUILD_DATE__: string;

import { Icons } from "../icons";
import { logIpcError } from "../ipc_errors";
import { DisposableBag, ScopedTimer } from "../lifecycle";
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
  private readonly bag = new DisposableBag();
  private readonly scrollIdleTimer = new ScopedTimer(this.bag);
  private readonly aboutOverlayEl: HTMLElement;
  private aboutTitleEl: HTMLElement | null = null;
  private currentVersion = "";
  private activeCategory: SettingsCategory = "general";

  private readonly generalSection: GeneralSection;
  private readonly proofreadSection: ProofreadSection;
  private readonly mcpSection: McpSection;
  private readonly llmSection: LlmSection;
  private readonly ttsSection: TtsSection;
  private readonly radioSection: RadioSection;
  private readonly weatherSection: WeatherSection;
  private readonly themeSection: ThemeSection;
  private readonly speedsSection: SpeedsSection;
  private readonly logsSection: LogsSection;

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
    this.aboutOverlayEl = this.buildAboutOverlay();
    this.generalSection = new GeneralSection(this.handlers);
    this.proofreadSection = new ProofreadSection();
    this.mcpSection = new McpSection(this.handlers);
    this.llmSection = new LlmSection(this.handlers);
    this.ttsSection = new TtsSection(this.handlers);
    this.radioSection = new RadioSection(this.handlers);
    this.weatherSection = new WeatherSection(this.handlers);
    this.themeSection = new ThemeSection(this.handlers);
    this.speedsSection = new SpeedsSection(this.handlers);
    this.logsSection = new LogsSection();
    this.render();
  }

  public dispose(): void {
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

    void getVersion()
      .then((v) => {
        this.currentVersion = `v${v}`;
        if (this.aboutTitleEl) {
          this.aboutTitleEl.textContent = `Word Gremlin ${this.currentVersion}`;
        }
        this.onVersionReady?.(this.currentVersion);
      })
      .catch((err) => logIpcError("getVersion", err));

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
        subtitle: "Accent palette, window border glow, and transparency effects.",
        sections: () => [this.themeSection.details, this.themeSection.transparencyDetails],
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
        subtitle: "Deterministic spellcheck, Smart Ranker (Ettin-68M GEC), and Deep Pass options.",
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
        subtitle: "Local weather, Pandora radio daemon, and MCP tool servers.",
        sections: () => [
          this.weatherSection.details,
          this.radioSection.details,
          this.mcpSection.details,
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
        this.scrollIdleTimer.schedule(180, () => {
          this.scrolling = false;
        });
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
    const credits: Array<{
      name: string;
      detail: string;
      link?: { label: string; href: string };
    }> = [
      {
        name: "Tauri v2, Vite 8, TypeScript & markdown-it-ts",
        detail:
          "Desktop shell & global shortcuts (MIT/Apache-2.0), frontend bundler (MIT), static typing (Apache-2.0), and chat Markdown renderer (MIT).",
      },
      {
        name: "Font Awesome Free 7.x",
        detail: "UI iconography across the Workbench, Chat, Radio, and Settings (CC BY 4.0) — ",
        link: {
          label: "fontawesome.com",
          href: "https://fontawesome.com",
        },
      },
      {
        name: "Harper, BurntSushi fst, rusqlite & Kaikki.org",
        detail:
          "Offline English grammar (Apache-2.0), FST indexes (Unlicense/MIT), embedded SQLite (MIT), and Wiktionary corpus (CC BY-SA 4.0).",
      },
      {
        name: "Ettin-68M (JHU CLSP), pyke ort & ONNX Runtime",
        detail: "Opt-in Stage 3 neural grammar & spelling correction (MIT) — ",
        link: {
          label: "jhu-clsp/ettin-encoder-68m",
          href: "https://huggingface.co/jhu-clsp/ettin-encoder-68m",
        },
      },
      {
        name: "Kyutai Labs (Pocket TTS), xn-ptts, xn, SentencePiece & Symphonia",
        detail:
          "Offline neural speech weights (CC BY 4.0), Rust inference (MIT/Apache-2.0), tokenization (Apache-2.0), and audio decoding (MPL-2.0).",
      },
      {
        name: "Tokio, Serde, Reqwest, Rayon, arboard, notify, memmap2, zstd & mimalloc",
        detail:
          "Async runtime, serialization, HTTP/TLS, parallelism, clipboard, watchers, mmap, compression, and allocator (MIT / Apache-2.0 / BSD-3-Clause / CC0-1.0).",
      },
      {
        name: "llama.cpp, pianobar, MET Norway & OpenStreetMap Nominatim",
        detail:
          "Optional local LLM runtime (MIT), Pandora radio reference (MIT), weather forecasts (CC BY 4.0), and geocoding (ODbL).",
      },
      {
        name: "Agnes AI, ffmpeg & Python Tooling",
        detail:
          "1K B&W mattes and Pillow / NumPy / OpenCV / scikit-image / Pydantic / Ruff sprite, dictionary, and release tooling.",
      },
    ];
    for (const entry of credits) {
      const li = document.createElement("li");
      const strong = document.createElement("strong");
      strong.textContent = `${entry.name}: `;
      li.appendChild(strong);
      li.appendChild(document.createTextNode(entry.detail));
      if (entry.link) {
        const anchor = document.createElement("a");
        anchor.href = entry.link.href;
        anchor.target = "_blank";
        anchor.rel = "noopener noreferrer";
        anchor.textContent = entry.link.label;
        li.appendChild(anchor);
        li.appendChild(document.createTextNode("."));
      }
      list.appendChild(li);
    }
    card.appendChild(list);

    const aiSection = document.createElement("section");
    aiSection.className = "about-ai-section";
    const aiHeading = document.createElement("div");
    aiHeading.className = "about-ai-heading";
    aiHeading.textContent = "Google & AI Developer Tooling";
    const aiBody = document.createElement("p");
    aiBody.className = "about-ai-body";
    aiBody.textContent =
      "Special thanks to Google, Google DeepMind (Antigravity), and the broader AI engineering community—whose models, research, and developer tooling made an ambitious multi-language local-first desktop app possible. A very special thank you to Google's Gemini: without Gemini's steady collaboration across architecture, implementation, and audits, finishing a project of this caliber would not have been possible.";
    aiSection.append(aiHeading, aiBody);
    card.appendChild(aiSection);

    const footer = document.createElement("div");
    footer.className = "about-footer";
    const note = document.createElement("span");
    note.textContent = "Full licenses & notices: THIRD_PARTY_NOTICES.md";
    const footerActions = document.createElement("div");
    footerActions.className = "about-footer-actions";

    const doneBtn = document.createElement("button");
    doneBtn.type = "button";
    doneBtn.className = "wg-btn wg-btn-primary";
    doneBtn.textContent = "Close";
    doneBtn.onclick = () => this.hideAbout();

    footerActions.appendChild(doneBtn);
    footer.appendChild(note);
    footer.appendChild(footerActions);
    card.appendChild(footer);

    overlay.appendChild(card);
    return overlay;
  }
}
