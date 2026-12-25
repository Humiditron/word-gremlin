import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./workbench/workbench.css";
import { ChatDrawer } from "./chat";
import { fireAndLog, logIpcError } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import { ProofreadWidget } from "./proofread/proofread_widget";
import type { ProofreadLaunchPayload } from "./proofread/types";
import { BenchWidget } from "./settings/bench_widget";
import { ConfigDrawer } from "./settings/drawer";
import {
  applyThemeColorVars,
  applyWindowEffects,
  clearThemeColorVars,
  glowHueToHex,
} from "./theme_color";
import type {
  ChatReply,
  ExternalBadge,
  GeocodeCandidate,
  HitRect,
  LexicalReport,
  LlmSettings,
  LoadedSkin,
  MainEvent,
  McpOverview,
  ModelDownloadProgress,
  ModelProfileStatus,
  PanelsAction,
  RadioPlayerState,
  RadioSettings,
  RemoteModelInfo,
  SidecarStatus,
  SkinPreview,
  ThemeColorSettings,
  TtsDownloadProgress,
  TtsStatus,
  WeatherSettings,
} from "./types";
import { attachResizeHandles } from "./windowing/resize_controller";
import type { Rect } from "./windowing/snap_solver";
import type { PanelWidget, WindowHostContext } from "./windowing/widget";
import { WorkbenchShell, type WorkbenchTab } from "./workbench/workbench_shell";

const RESIZE_HIT_PAD_PX = 6;

const emitToMain = (action: PanelsAction): void => {
  void emit("gremlin://panels-action", action).catch((err) =>
    logIpcError(`emit(${action.type})`, err),
  );
};

function buildHitSignature(rects: readonly HitRect[], anyDragging: boolean): string {
  const body = rects
    .map(
      (r) => `${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)},${Math.round(r.height)}`,
    )
    .join(";");
  return `${anyDragging ? 1 : 0}|${body}`;
}

function getElementRect(el: HTMLElement): Rect {
  const r = el.getBoundingClientRect();
  const x = Number.parseFloat(el.style.left);
  const y = Number.parseFloat(el.style.top);
  return {
    x: Number.isFinite(x) ? x : r.left,
    y: Number.isFinite(y) ? y : r.top,
    w: r.width,
    h: r.height,
  };
}

function createEmbeddedWidgetContext(onClose: () => void): WindowHostContext {
  return {
    mode: "docked",
    close: async () => {
      onClose();
    },
    setTitle: async () => undefined,
    setBusy: () => undefined,
  };
}

async function mountLazyWidget(
  widget: PanelWidget,
  container: HTMLElement,
  onClose: () => void,
): Promise<void> {
  container.innerHTML = "";
  const ctx = createEmbeddedWidgetContext(onClose);
  await widget.mount(container, ctx);
}

async function bootstrapPanels(): Promise<void> {
  const overlayRoot = document.getElementById("overlay-root");
  const workbenchEl = document.getElementById("workbench-root");
  if (!workbenchEl) {
    return;
  }

  let mascotHidden = false;
  let mascotOrigin: [number, number] = [Math.round(window.innerWidth / 2), window.innerHeight - 16];
  let activeSystemPrompt = "";
  let skinScales: Record<string, number> = {};
  let ttsAutoSpeak = false;
  let ttsWarming = false;
  let themeColor: ThemeColorSettings = {
    hue_cycle: false,
    custom_enabled: false,
    hue: 199,
    saturation: 78,
    value: 90,
    cycle_seconds: 20,
    border_glow_enabled: false,
    border_glow_custom: false,
    border_glow_hue: 199,
    border_glow_cycle: false,
    border_glow_cycle_seconds: 20,
    transparency_enabled: false,
    window_opacity: 85,
  };
  let liveCycleHue = 199;
  let hueCycleTimer: number | null = null;
  let liveGlowHue = 199;
  let glowCycleTimer: number | null = null;
  let themeStyleEl: HTMLStyleElement | null = null;

  let hitSyncRaf: number | null = null;
  let lastHitSignature = "";
  let wasDragging = false;
  let proofreadMounted = false;
  let benchMounted = false;

  const proofreadWidget = new ProofreadWidget();
  const benchWidget = new BenchWidget();

  let resizeHandle: { dispose: () => void; isResizing: () => boolean } | null = null;

  const collectVisibleHitRects = (): HitRect[] => {
    const rects: HitRect[] = [...configDrawer.getExtraHitRects()];
    if (!workbenchEl.classList.contains("hidden")) {
      const r = workbenchEl.getBoundingClientRect();
      rects.push({
        x: r.left - RESIZE_HIT_PAD_PX,
        y: r.top - RESIZE_HIT_PAD_PX,
        width: r.width + RESIZE_HIT_PAD_PX * 2,
        height: r.height + RESIZE_HIT_PAD_PX * 2,
      });
    }
    return rects;
  };

  const flushHitRegions = (): void => {
    if (mascotHidden) {
      if (lastHitSignature === "hidden") {
        return;
      }
      lastHitSignature = "hidden";
      void invoke("update_panels_hit_region", { rects: [], dragging: false }).catch((err) =>
        logIpcError("update_panels_hit_region(hidden)", err),
      );
      return;
    }

    const anyDragging = workbench.isDragging() || resizeHandle?.isResizing() === true;
    if (anyDragging && wasDragging) {
      return;
    }
    wasDragging = anyDragging;

    const rects = collectVisibleHitRects();
    const sig = buildHitSignature(rects, anyDragging);
    if (sig === lastHitSignature) {
      return;
    }
    lastHitSignature = sig;
    void invoke("update_panels_hit_region", { rects, dragging: anyDragging }).catch((err) =>
      logIpcError("update_panels_hit_region", err),
    );
  };

  const syncHitRegions = (): void => {
    if (hitSyncRaf !== null) {
      return;
    }
    hitSyncRaf = requestAnimationFrame(() => {
      hitSyncRaf = null;
      flushHitRegions();
    });
  };

  const ensureTabMounted = async (tab: WorkbenchTab): Promise<void> => {
    if (tab === "proofread") {
      if (!proofreadMounted) {
        proofreadMounted = true;
        await mountLazyWidget(proofreadWidget, workbench.getPane("proofread"), () => {
          workbench.setActiveTab("chat");
        });
      } else {
        await proofreadWidget.refreshConfig();
      }
    } else if (tab === "bench" && !benchMounted) {
      benchMounted = true;
      await mountLazyWidget(benchWidget, workbench.getPane("bench"), () => {
        workbench.setActiveTab("chat");
      });
    } else if (tab === "settings") {
      await configDrawer.refreshSkins();
    } else if (tab === "chat") {
      chat.focusInput();
      await chat.refreshStatus();
    }
  };

  const focusWorkbench = (): void => {
    void getCurrentWindow()
      .setFocus()
      .catch((err) => logIpcError("setFocus(workbench)", err));
  };

  const workbench = new WorkbenchShell(workbenchEl, {
    onLayoutChange: () => syncHitRegions(),
    onPositionCommit: (x, y) => {
      void invoke("save_panel_position", { panelId: "chat", x, y }).catch((err) =>
        logIpcError("save_panel_position(workbench)", err),
      );
    },
    onTabChange: (tab) => {
      if (tab !== "settings") {
        configDrawer.onTabDeactivated();
      }
      fireAndLog(ensureTabMounted(tab), `mount-tab(${tab})`);
    },
    onRadioToggle: () => {
      chat.toggleRadioPlayback();
    },
    onOpenRadioSettings: () => {
      workbench.open("settings");
      configDrawer.openCategory("connections");
    },
    onToggleAbout: () => {
      configDrawer.toggleAbout();
    },
    onQuitApp: async () => invoke<void>("quit_app"),
  });

  const stopHueCycle = (): void => {
    if (hueCycleTimer !== null) {
      window.clearInterval(hueCycleTimer);
      hueCycleTimer = null;
    }
    if (glowCycleTimer !== null) {
      window.clearInterval(glowCycleTimer);
      glowCycleTimer = null;
    }
  };

  const applyWindowGlowAndTransparency = (): void => {
    const glowCustomActive = themeColor.border_glow_enabled && themeColor.border_glow_custom;
    if (glowCustomActive && themeColor.border_glow_cycle) {
      const rawGlowCycle =
        themeColor.border_glow_cycle_seconds > 0 ? themeColor.border_glow_cycle_seconds : 20;
      const glowCycleSecs = Math.max(10, Math.min(600, rawGlowCycle));
      const glowStepMs = Math.max(50, Math.round((glowCycleSecs * 1000) / 360));
      const glowHueStep = Math.max(1, Math.round((360 * glowStepMs) / (glowCycleSecs * 1000)));
      liveGlowHue = ((Math.round(themeColor.border_glow_hue) % 360) + 360) % 360;
      applyWindowEffects({
        borderGlowEnabled: true,
        borderGlowColor: glowHueToHex(liveGlowHue),
        transparencyEnabled: themeColor.transparency_enabled,
        windowOpacity: themeColor.window_opacity,
      });
      glowCycleTimer = window.setInterval(() => {
        if (mascotHidden || !workbench.isVisible() || configDrawer.isScrollingActive()) {
          return;
        }
        liveGlowHue = (liveGlowHue + glowHueStep) % 360;
        applyWindowEffects({
          borderGlowEnabled: true,
          borderGlowColor: glowHueToHex(liveGlowHue),
          transparencyEnabled: themeColor.transparency_enabled,
          windowOpacity: themeColor.window_opacity,
        });
      }, glowStepMs);
      return;
    }
    applyWindowEffects({
      borderGlowEnabled: themeColor.border_glow_enabled,
      borderGlowColor: glowCustomActive ? glowHueToHex(themeColor.border_glow_hue) : null,
      transparencyEnabled: themeColor.transparency_enabled,
      windowOpacity: themeColor.window_opacity,
    });
  };

  const applyThemeColorMode = (): void => {
    stopHueCycle();
    if (themeColor.hue_cycle) {
      const rawCycle = themeColor.cycle_seconds > 0 ? themeColor.cycle_seconds : 360;
      const cycleSecs = Math.max(10, Math.min(600, rawCycle));
      const stepMs = Math.max(50, Math.round((cycleSecs * 1000) / 360));
      const hueStep = Math.max(1, Math.round((360 * stepMs) / (cycleSecs * 1000)));
      liveCycleHue = ((Math.round(themeColor.hue) % 360) + 360) % 360;
      applyThemeColorVars(liveCycleHue, themeColor.saturation, themeColor.value);
      configDrawer.syncLiveHue(liveCycleHue);
      hueCycleTimer = window.setInterval(() => {
        if (mascotHidden || !workbench.isVisible() || configDrawer.isScrollingActive()) {
          return;
        }
        liveCycleHue = (liveCycleHue + hueStep) % 360;
        applyThemeColorVars(liveCycleHue, themeColor.saturation, themeColor.value);
        configDrawer.syncLiveHue(liveCycleHue);
      }, stepMs);
    } else if (themeColor.custom_enabled) {
      applyThemeColorVars(themeColor.hue, themeColor.saturation, themeColor.value);
    } else {
      clearThemeColorVars();
    }
    applyWindowGlowAndTransparency();
  };

  const warmupTtsInBackground = async (currentStatus: TtsStatus): Promise<void> => {
    if (ttsWarming || !currentStatus.enabled || currentStatus.loaded || currentStatus.loading) {
      return;
    }
    ttsWarming = true;
    const modelLabel =
      currentStatus.expressive_enabled &&
      currentStatus.expressive_model !== null &&
      currentStatus.expressive_model !== ""
        ? currentStatus.expressive_model
        : "18M";
    configDrawer.setTtsLoading(true, `Loading Pocket TTS (${modelLabel})...`);
    chat.setTtsLoading(true);
    try {
      const warmed = await invoke<TtsStatus>("tts_warmup");
      configDrawer.setTtsStatus(warmed);
      chat.setTtsStatus(warmed);
      emitToMain({ type: "tts-status", status: warmed });
    } catch (err) {
      const errStatus = { ...currentStatus, loaded: false, error: String(err) };
      configDrawer.setTtsStatus(errStatus);
      chat.setTtsStatus(errStatus);
      emitToMain({ type: "tts-status", status: errStatus });
    } finally {
      ttsWarming = false;
      configDrawer.setTtsLoading(false);
      chat.setTtsLoading(false);
    }
  };

  const applyLocalThemeCss = (skin: LoadedSkin): void => {
    activeSystemPrompt = skin.manifest.persona.system_prompt;
    configDrawer.setActiveSkin(skin.manifest.id);
    configDrawer.setSkinMetrics(
      skin.manifest.id,
      skin.manifest.frame_width,
      skin.manifest.frame_height,
    );
    if (skin.theme_css !== "") {
      if (!themeStyleEl) {
        themeStyleEl = document.createElement("style");
        themeStyleEl.id = "gremlin-skin-theme";
        document.head.appendChild(themeStyleEl);
      }
      themeStyleEl.textContent = skin.theme_css;
    } else if (themeStyleEl) {
      themeStyleEl.remove();
      themeStyleEl = null;
    }
  };

  const chat = new ChatDrawer(workbench.getPane("chat"), {
    onSend: async (message) => {
      emitToMain({ type: "animator-state", state: "thinking" });
      try {
        const reply = await invoke<ChatReply>("chat_send", {
          prompt: message,
          systemPrompt: activeSystemPrompt,
        });
        emitToMain({
          type: "animator-state",
          state: reply.used_mcp_tools ? "casting" : "smug",
          nextState: "idle",
        });
        return reply;
      } catch (err) {
        emitToMain({ type: "animator-state", state: "idle" });
        throw err;
      }
    },
    onRefreshStatus: async () => invoke<SidecarStatus>("sidecar_status"),
    onToggleConfig: async () => {
      workbench.open("settings");
    },
    onQuitApp: async () => invoke<void>("quit_app"),
    onRadioControl: async (action, value) =>
      invoke<void>("radio_control", { action, value: value ?? null }),
    onOpenRadioSettings: () => {
      workbench.open("settings");
      configDrawer.openCategory("connections");
    },
    onToggleContext: async (enabled) => invoke<void>("set_chat_context", { enabled }),
    onClearHistory: async () => invoke<void>("clear_chat_history"),
    onDeleteMessage: async (role, text) => invoke<void>("delete_chat_message", { role, text }),
    onSpeak: (text, sourceId) => {
      emitToMain({
        type: "speak-text",
        text,
        ...(sourceId !== undefined ? { sourceId } : {}),
      });
      return Promise.resolve();
    },
    onStopSpeak: () => emitToMain({ type: "stop-speak" }),
    shouldAutoSpeak: () => ttsAutoSpeak,
    onLayoutChange: () => syncHitRegions(),
    onStatusUpdate: (summary) => workbench.setStatusSummary(summary),
    onWeatherChipUpdate: (chip) => workbench.setWeatherChip(chip),
    onRadioSummaryUpdate: (active, playing, trackLabel) =>
      workbench.setRadioState(active, playing, trackLabel),
  });

  workbench.mountRadioDeck(chat.getRadioDeckEl());
  workbench.mountWeatherHood(
    chat.getWeatherHoodEl(),
    () => chat.showWeatherHood(),
    () => chat.scheduleHideWeatherHood(),
  );

  const configDrawer = new ConfigDrawer(
    workbench.getPane("settings"),
    {
      onListSkins: async () => invoke<string[]>("list_skins"),
      onGetSkinPreview: async (skinId) => invoke<SkinPreview>("get_skin_preview", { skinId }),
      onSelectSkin: async (skinId) => {
        try {
          const skin = await invoke<LoadedSkin>("reload_skin", { skinId });
          applyLocalThemeCss(skin);
          const savedScale = skinScales[skin.manifest.id];
          emitToMain({
            type: "apply-skin",
            skin,
            preservePos: true,
            ...(savedScale !== undefined ? { scale: savedScale } : {}),
          });
          const refreshedTts = await invoke<TtsStatus>("get_tts_status");
          ttsAutoSpeak = refreshedTts.auto_speak;
          configDrawer.setTtsStatus(refreshedTts);
          chat.setTtsStatus(refreshedTts);
          emitToMain({ type: "tts-status", status: refreshedTts });
          if (refreshedTts.enabled && !refreshedTts.loaded && !refreshedTts.loading) {
            void warmupTtsInBackground(refreshedTts);
          }
          syncHitRegions();
        } catch (err) {
          emitToMain({ type: "bubble-alert", title: "Switch Skin Failed", message: String(err) });
        }
      },
      onSetSkinScale: async (skinId, scale, persist) => {
        skinScales[skinId] = scale;
        emitToMain({ type: "skin-scale", scale });
        if (persist) {
          try {
            skinScales = await invoke<Record<string, number>>("save_skin_scale", { skinId, scale });
            configDrawer.setSkinScalesMap(skinScales);
          } catch (err) {
            emitToMain({
              type: "bubble-alert",
              title: "Save Skin Scale Failed",
              message: String(err),
            });
          }
        }
      },
      onSetClipboardWatch: async (enabled) => {
        await invoke("set_clipboard_watch", { enabled });
      },
      onSetAutoPaste: async (enabled) => {
        await invoke("set_auto_paste", { enabled });
      },
      onSetBubbleAutoHide: async (seconds) => {
        const saved = await invoke<number>("save_bubble_auto_hide", { seconds });
        emitToMain({ type: "bubble-auto-hide", seconds: saved });
      },
      onSetAllowWeb: async (allow) => {
        await invoke("set_allow_web", { allow });
      },
      onGetMcpOverview: async () => invoke<McpOverview>("get_mcp_overview"),
      onSaveMcpSettings: async (enabled, allowWeb, disabledServers, disabledTools) =>
        invoke<McpOverview>("save_mcp_settings", {
          enabled,
          allowWeb,
          disabledServers,
          disabledTools,
        }),
      onAddMcpServer: async (name, command, args) =>
        invoke<McpOverview>("add_mcp_server", { name, command, args }),
      onRemoveMcpServer: async (name) => invoke<McpOverview>("remove_mcp_server", { name }),
      onSaveLlmSettings: async (
        provider,
        baseUrl,
        model,
        apiKey,
        activeBackend,
        temperature,
        topK,
        topP,
        maxTokens,
        reasoningBudget,
        thinkingEnabled,
      ) => {
        const updated = await invoke<LlmSettings>("save_llm_settings", {
          request: {
            provider,
            baseUrl,
            model,
            apiKey,
            activeBackend: activeBackend ?? null,
            temperature: temperature ?? null,
            topK: topK ?? null,
            topP: topP ?? null,
            maxTokens: maxTokens ?? null,
            thinkingEnabled: thinkingEnabled ?? null,
            reasoningBudget: reasoningBudget ?? null,
          },
        });
        await chat.refreshStatus();
        return updated;
      },
      onListRemoteModels: async (provider, baseUrl, apiKey, freeOnly, chatOnly) =>
        invoke<RemoteModelInfo[]>("list_remote_models", {
          provider,
          baseUrl,
          apiKey,
          freeOnly,
          chatOnly,
        }),
      onSelectOrDownloadModel: async (profileKey) => {
        const updated = await invoke<LlmSettings>("select_or_download_model", { profileKey });
        await chat.refreshStatus();
        return updated;
      },
      onInstallBackend: async (backendName) => {
        const updated = await invoke<LlmSettings>("install_llama_backend", { backendName });
        await chat.refreshStatus();
        return updated;
      },
      onListModelProfiles: async () => invoke<ModelProfileStatus[]>("list_model_profiles"),
      onSaveTtsSettings: async (
        enabled,
        autoSpeak,
        voice,
        speed,
        temperature,
        samplerDecodeSteps,
        noiseClamp,
        eosThreshold,
        expressiveEnabled,
        dspProfile,
        quant,
        quantizeMimi,
        randomizeSeed,
      ) => {
        const next = await invoke<TtsStatus>("save_tts_settings", {
          request: {
            enabled,
            autoSpeak,
            voice,
            speed: speed ?? null,
            temperature: temperature ?? null,
            samplerDecodeSteps: samplerDecodeSteps ?? null,
            noiseClamp: noiseClamp ?? null,
            eosThreshold: eosThreshold ?? null,
            expressiveEnabled: expressiveEnabled ?? null,
            dspProfile: dspProfile ?? null,
            quant: quant ?? null,
            quantizeMimi: quantizeMimi ?? null,
            randomizeSeed: randomizeSeed ?? null,
          },
        });
        ttsAutoSpeak = next.auto_speak;
        chat.setTtsStatus(next);
        emitToMain({ type: "tts-auto-speak", enabled: next.auto_speak });
        emitToMain({ type: "tts-status", status: next });
        if (next.enabled && !next.loaded && !next.loading) {
          void warmupTtsInBackground(next);
        }
        return next;
      },
      onWarmupTts: async () => invoke<TtsStatus>("tts_warmup"),
      onTestSpeak: (text, sourceId) => {
        emitToMain({
          type: "speak-text",
          text,
          ...(sourceId !== undefined ? { sourceId } : {}),
        });
        return Promise.resolve();
      },
      onQuickInspect: async () => {
        const report = await invoke<LexicalReport>("inspect_text", {
          text: "I recieve teh message.",
        });
        if (report.issues.length > 0 || report.dict_entry) {
          emitToMain({ type: "quick-inspect", report });
        }
      },
      onSaveThemeColor: async (settings, persist) => {
        themeColor = settings;
        applyThemeColorMode();
        emitToMain({ type: "theme-color", themeColor });
        if (persist) {
          try {
            themeColor = await invoke<ThemeColorSettings>("save_theme_color", {
              settings,
            });
            applyThemeColorMode();
            emitToMain({ type: "theme-color", themeColor });
          } catch (err) {
            emitToMain({
              type: "bubble-alert",
              title: "Save Theme Color Failed",
              message: String(err),
            });
          }
        }
      },
      onSetStateFps: async (stateName, fps) => {
        emitToMain({ type: "state-fps", map: { [stateName]: fps } });
        try {
          const savedMap = await invoke<Record<string, number>>("save_state_fps", {
            stateName,
            fps,
          });
          emitToMain({ type: "state-fps", map: savedMap });
          configDrawer.setStateFpsMap(savedMap);
        } catch (err) {
          emitToMain({
            type: "bubble-alert",
            title: "Save Action Speed Failed",
            message: String(err),
          });
        }
      },
      onDemoState: (stateName, loops = 3) => {
        emitToMain({ type: "animator-demo", state: stateName, loops });
      },
      onSaveRadioSettings: async (
        enabled,
        username,
        password,
        defaultStation,
        autostart,
        squelchOnSpeak,
      ) => {
        const updated = await invoke<RadioSettings>("save_radio_settings", {
          enabled,
          username,
          password,
          defaultStation,
          autostart,
          squelchOnSpeak,
        });
        emitToMain({ type: "radio-squelch", enabled: updated.squelch_on_speak ?? true });
        try {
          configDrawer.setMcpOverview(await invoke<McpOverview>("get_mcp_overview"));
        } catch (err) {
          logIpcError("get_mcp_overview(after-radio-save)", err);
        }
        return updated;
      },
      onRelaunchRadio: async () => invoke<RadioSettings>("relaunch_radio_daemon"),
      onStopRadio: async () => invoke<RadioSettings>("stop_radio_daemon"),
      onSaveWeatherSettings: async (latitude, longitude, placeLabel, unit) =>
        invoke<WeatherSettings>("save_weather_settings", {
          latitude,
          longitude,
          placeLabel,
          unit,
        }),
      onLookupWeatherLocation: async (query) =>
        invoke<GeocodeCandidate[]>("lookup_weather_location", { query }),
      onShowLogs: async () => {
        const logs = await invoke<
          Array<{
            timestamp_ms: number;
            source: string;
            tool_name: string;
            elapsed_ms: number;
            ok: boolean;
            output_preview: string;
          }>
        >("get_tool_call_logs", { limit: 15 });
        if (logs.length === 0) {
          emitToMain({
            type: "bubble-alert",
            title: "MCP Tool Call Log",
            message: "No MCP tool calls recorded yet.",
            level: "info",
          });
          return;
        }
        const lines = logs.map((r) => {
          const ts = new Date(r.timestamp_ms).toLocaleTimeString();
          return `[${ts}] ${r.source} -> ${r.tool_name} (${r.ok ? "ok" : "ERR"}, ${r.elapsed_ms}ms)\n  ${r.output_preview}`;
        });
        emitToMain({
          type: "bubble-alert",
          title: `MCP Tool Calls (${logs.length})`,
          message: lines.join("\n\n"),
          level: "info",
        });
      },
      onStopSidecar: async () => {
        await invoke("sidecar_stop");
        emitToMain({ type: "animator-state", state: "idle" });
        await chat.refreshStatus();
      },
      onQuitApp: async () => invoke<void>("quit_app"),
      onOpenBench: () => {
        workbench.open("bench");
        focusWorkbench();
      },
      onLayoutChange: () => syncHitRegions(),
    },
    (version) => workbench.setVersion(version),
  );

  workbench.mountAboutOverlay(configDrawer.getAboutOverlayEl());

  const getDynamicBounds = () => ({
    minW: workbench.getActiveTab() === "chat" ? 320 : 600,
    minH: 360,
    maxW: Math.max(600, Math.floor(window.innerWidth * 0.94)),
    maxH: Math.max(360, Math.floor(window.innerHeight * 0.92)),
  });

  resizeHandle = attachResizeHandles(workbenchEl, {
    bounds: getDynamicBounds(),
    getBounds: getDynamicBounds,
    getRect: () => getElementRect(workbenchEl),
    onResizeStart: () => syncHitRegions(),
    onResize: (nextRect) => {
      workbenchEl.style.left = `${Math.round(nextRect.x)}px`;
      workbenchEl.style.top = `${Math.round(nextRect.y)}px`;
      workbenchEl.style.width = `${Math.round(nextRect.w)}px`;
      workbenchEl.style.height = `${Math.round(nextRect.h)}px`;
      syncHitRegions();
    },
    onResizeEnd: (finalRect) => {
      workbench.setPosition(finalRect.x, finalRect.y);
      void invoke("save_panel_position", {
        panelId: "chat",
        x: Math.round(finalRect.x),
        y: Math.round(finalRect.y),
      }).catch((err) => logIpcError("save_panel_position(resize)", err));
      syncHitRegions();
    },
  });

  const bag = new DisposableBag();
  bag.add(() => resizeHandle?.dispose());
  bag.add(() => workbench.dispose());
  bag.add(() => chat.dispose());
  bag.add(() => configDrawer.dispose());
  bag.add(() => {
    void proofreadWidget.dispose();
    void benchWidget.dispose();
  });
  bag.add(() => stopHueCycle());
  window.addEventListener("beforeunload", () => bag.dispose(), { once: true });

  const observer = new MutationObserver(() => syncHitRegions());
  observer.observe(workbenchEl, { attributes: true, attributeFilter: ["class"] });
  bag.add(() => observer.disconnect());

  const resizeObserver = new ResizeObserver(() => syncHitRegions());
  resizeObserver.observe(workbenchEl);
  bag.add(() => resizeObserver.disconnect());
  bag.listen(window, "resize", () => workbench.anchorTo(mascotOrigin[0], mascotOrigin[1]));

  try {
    const [
      loadedScales,
      skin,
      savedPos,
      savedPanels,
      savedFps,
      clipWatch,
      autoPaste,
      autoHideSecs,
      allowWeb,
      mcpOverview,
      llmSettings,
      modelProfiles,
      ttsStatus,
      radioCfg,
      radioState,
      weatherCfg,
      loadedThemeColor,
    ] = await Promise.all([
      invoke<Record<string, number>>("get_skin_scales"),
      invoke<LoadedSkin>("get_active_skin"),
      invoke<{ x: number; y: number } | null>("get_mascot_position"),
      invoke<Record<string, { x: number; y: number }>>("get_panel_positions"),
      invoke<Record<string, number>>("get_state_fps"),
      invoke<boolean>("get_clipboard_watch"),
      invoke<boolean>("get_auto_paste"),
      invoke<number>("get_bubble_auto_hide"),
      invoke<boolean>("get_allow_web"),
      invoke<McpOverview>("get_mcp_overview").catch(() => null),
      invoke<LlmSettings>("get_llm_settings"),
      invoke<ModelProfileStatus[]>("list_model_profiles"),
      invoke<TtsStatus>("get_tts_status"),
      invoke<RadioSettings>("get_radio_settings").catch(() => null),
      invoke<RadioPlayerState>("get_radio_state").catch(() => null),
      invoke<WeatherSettings>("get_weather_settings").catch(() => null),
      invoke<ThemeColorSettings>("get_theme_color"),
    ]);

    skinScales = loadedScales;
    configDrawer.setSkinScalesMap(skinScales);
    applyLocalThemeCss(skin);
    await configDrawer.refreshSkins();
    configDrawer.setActiveSkin(skin.manifest.id);

    if (savedPos) {
      mascotOrigin = [savedPos.x, savedPos.y];
    }
    if (savedPanels.chat) {
      workbench.setPosition(savedPanels.chat.x, savedPanels.chat.y);
    }

    configDrawer.setStateFpsMap(savedFps);
    configDrawer.setClipboardWatch(clipWatch);
    configDrawer.setAutoPaste(autoPaste);
    configDrawer.setBubbleAutoHide(autoHideSecs);
    configDrawer.setAllowWeb(allowWeb);
    if (mcpOverview) {
      configDrawer.setMcpOverview(mcpOverview);
    }
    configDrawer.setLlmSettings(llmSettings);
    configDrawer.setModelProfiles(modelProfiles);
    ttsAutoSpeak = ttsStatus.auto_speak;
    configDrawer.setTtsStatus(ttsStatus);
    chat.setTtsStatus(ttsStatus);
    if (ttsStatus.enabled && !ttsStatus.loaded && !ttsStatus.loading) {
      void warmupTtsInBackground(ttsStatus);
    }
    if (radioCfg) {
      configDrawer.setRadioSettings(radioCfg);
    }
    if (radioState) {
      chat.setRadioState(radioState, false);
    }
    if (weatherCfg) {
      configDrawer.setWeatherSettings(weatherCfg);
    }
    themeColor = loadedThemeColor;
    configDrawer.setThemeColor(themeColor);
    applyThemeColorMode();
    await chat.refreshStatus();
  } catch (err) {
    emitToMain({ type: "bubble-alert", title: "Panels Init Failed", message: String(err) });
  }

  const handleMainEvent = async (msg: MainEvent): Promise<void> => {
    if (msg.type === "speak-state") {
      chat.setActiveSpeakId(msg.id);
      configDrawer.setActiveSpeakId(msg.id);
    } else if (msg.type === "tts-status") {
      ttsAutoSpeak = msg.status.auto_speak;
      configDrawer.setTtsStatus(msg.status);
      chat.setTtsStatus(msg.status);
    } else if (msg.type === "mascot-origin") {
      mascotOrigin = [msg.x, msg.y];
      workbench.anchorTo(mascotOrigin[0], mascotOrigin[1]);
    } else if (msg.type === "mascot-toggle-chat") {
      mascotHidden = false;
      workbench.toggle("chat");
      workbench.anchorTo(mascotOrigin[0], mascotOrigin[1]);
      if (workbench.isVisible()) {
        chat.focusInput();
        await chat.refreshStatus();
        focusWorkbench();
      }
    } else if (msg.type === "radio-squelch") {
      chat.setRadioSquelched(msg.squelched);
    }
  };

  bag.add(
    await listen<MainEvent>("gremlin://main-event", (ev) => {
      fireAndLog(handleMainEvent(ev.payload), "main-event");
    }),
  );

  bag.add(
    await listen<void>("gremlin://toggle-chat", () => {
      fireAndLog(
        (async () => {
          mascotHidden = false;
          workbench.toggle("chat");
          workbench.anchorTo(mascotOrigin[0], mascotOrigin[1]);
          if (workbench.isVisible()) {
            chat.focusInput();
            await chat.refreshStatus();
            focusWorkbench();
          }
        })(),
        "toggle-chat",
      );
    }),
  );

  bag.add(
    await listen<void>("gremlin://open-settings", () => {
      fireAndLog(
        (async () => {
          mascotHidden = false;
          workbench.open("settings");
          workbench.anchorTo(mascotOrigin[0], mascotOrigin[1]);
          await configDrawer.refreshSkins();
          focusWorkbench();
        })(),
        "open-settings",
      );
    }),
  );

  bag.add(
    await listen<boolean>("gremlin://clipboard-watch-changed", (ev) => {
      configDrawer.setClipboardWatch(ev.payload);
    }),
  );

  bag.add(
    await listen<ModelDownloadProgress>("gremlin://model-download-progress", (ev) => {
      configDrawer.updateDownloadProgress(ev.payload);
    }),
  );

  bag.add(
    await listen<TtsDownloadProgress>("gremlin://tts-download-progress", (ev) => {
      configDrawer.updateTtsDownloadProgress(ev.payload);
    }),
  );

  bag.add(
    await listen<RadioPlayerState>("gremlin://radio-state", (ev) => {
      chat.setRadioState(ev.payload);
    }),
  );

  bag.add(
    await listen<ExternalBadge[]>("gremlin://badges-updated", (ev) => {
      chat.setExternalBadges(ev.payload);
    }),
  );
  void invoke<ExternalBadge[]>("get_external_badges")
    .then((badges) => chat.setExternalBadges(badges))
    .catch((err) => logIpcError("get_external_badges", err));

  bag.add(
    await listen<ProofreadLaunchPayload | null>("proofread:open-docked", (ev) => {
      fireAndLog(
        (async () => {
          mascotHidden = false;
          const wasMounted = proofreadMounted;
          workbench.open("proofread");
          workbench.anchorTo(mascotOrigin[0], mascotOrigin[1]);
          await ensureTabMounted("proofread");
          if (wasMounted && ev.payload !== null) {
            await emit("proofread:launch", ev.payload);
          }
          syncHitRegions();
          focusWorkbench();
        })(),
        "proofread:open-docked",
      );
    }),
  );

  bag.add(
    await listen<void>("gremlin://toggle-hide", () => {
      mascotHidden = !mascotHidden;
      if (overlayRoot) {
        overlayRoot.classList.toggle("hidden", mascotHidden);
      }
      syncHitRegions();
    }),
  );
}

fireAndLog(bootstrapPanels(), "bootstrapPanels");
