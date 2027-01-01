/*
######################################################
||                                                  ||
||  File:       panels.ts                           ||
||  Abstract:   Multi-panel window entry point.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./workbench/workbench.css";
import { ChatDrawer } from "./chat";
import { createDefaultThemeColorSettings } from "./default_config";
import { fireAndLog, logIpcError, optionalIpc } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import { ProofreadWidget } from "./proofread/proofread_widget";
import type { ProofreadConfig, ProofreadLaunchPayload } from "./proofread/types";
import { BenchWidget } from "./settings/bench_widget";
import { ConfigDrawer } from "./settings/drawer";
import type { ConfigHandlers } from "./settings/ui_helpers";
import { syncSkinThemeStyle, ThemeColorController } from "./theme_color";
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
import { createHitRegionSync } from "./windowing/hit_sync";
import { attachResizeHandles } from "./windowing/resize_controller";
import type { Rect } from "./windowing/snap_solver";
import type { PanelWidget, WindowHostContext } from "./windowing/widget";
import { WorkbenchShell, type WorkbenchTab } from "./workbench/workbench_shell";

const RESIZE_HIT_PAD_PX = 6;

interface PanelsState {
  mascotHidden: boolean;
  mascotOrigin: [number, number];
  activeSystemPrompt: string;
  skinScales: Record<string, number>;
  ttsAutoSpeak: boolean;
  ttsWarming: boolean;
  themeColor: ThemeColorSettings;
  themeStyleEl: HTMLStyleElement | null;
  proofreadEnabled: boolean;
  proofreadMounted: boolean;
  benchMounted: boolean;
}

const emitToMain = (action: PanelsAction): void => {
  void emit("gremlin://panels-action", action).catch((err) =>
    logIpcError(`emit(${action.type})`, err),
  );
};

function focusWorkbench(): void {
  void getCurrentWindow()
    .setFocus()
    .catch((err) => logIpcError("setFocus(workbench)", err));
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
    close: () => {
      onClose();
      return Promise.resolve();
    },
    setTitle: () => Promise.resolve(),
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

function createPanelsHitSync(options: {
  workbenchEl: HTMLElement;
  state: PanelsState;
  getExtraHitRects: () => HitRect[];
  isDragging: () => boolean;
}): () => void {
  return createHitRegionSync({
    isHidden: () => options.state.mascotHidden,
    isDragging: options.isDragging,
    getRects: () => {
      const rects: HitRect[] = [...options.getExtraHitRects()];
      if (!options.workbenchEl.classList.contains("hidden")) {
        const r = options.workbenchEl.getBoundingClientRect();
        rects.push({
          x: r.left - RESIZE_HIT_PAD_PX,
          y: r.top - RESIZE_HIT_PAD_PX,
          width: r.width + RESIZE_HIT_PAD_PX * 2,
          height: r.height + RESIZE_HIT_PAD_PX * 2,
        });
      }
      return rects;
    },
    sendHitRegion: (rects, dragging) => {
      void invoke("update_panels_hit_region", { rects, dragging }).catch((err) =>
        logIpcError("update_panels_hit_region", err),
      );
    },
  });
}

function wireWorkbenchResize(
  workbenchEl: HTMLElement,
  workbench: WorkbenchShell,
  syncHitRegions: () => void,
): { dispose: () => void; isResizing: () => boolean } {
  const getDynamicBounds = () => ({
    minW: workbench.getActiveTab() === "chat" ? 320 : 600,
    minH: 360,
    maxW: Math.max(600, window.innerWidth - 16),
    maxH: Math.max(360, window.innerHeight - 16),
  });

  return attachResizeHandles(workbenchEl, {
    bounds: getDynamicBounds(),
    getBounds: getDynamicBounds,
    getRect: () => getElementRect(workbenchEl),
    onResizeStart: syncHitRegions,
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
}

async function warmupTtsInBackground(
  state: PanelsState,
  configDrawer: ConfigDrawer,
  chat: ChatDrawer,
  currentStatus: TtsStatus,
): Promise<void> {
  if (state.ttsWarming || !currentStatus.enabled || currentStatus.loaded || currentStatus.loading) {
    return;
  }
  state.ttsWarming = true;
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
    state.ttsWarming = false;
    configDrawer.setTtsLoading(false);
    chat.setTtsLoading(false);
  }
}

function applyLocalThemeCss(
  state: PanelsState,
  configDrawer: ConfigDrawer,
  skin: LoadedSkin,
): void {
  state.activeSystemPrompt = skin.manifest.persona.system_prompt;
  configDrawer.setActiveSkin(skin.manifest.id);
  configDrawer.setSkinMetrics(
    skin.manifest.id,
    skin.manifest.frame_width,
    skin.manifest.frame_height,
  );
  state.themeStyleEl = syncSkinThemeStyle(state.themeStyleEl, skin.theme_css);
}

async function showMcpToolCallLogs(): Promise<void> {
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
}

interface ConfigDrawerHandlerCtx {
  state: PanelsState;
  workbench: WorkbenchShell;
  chat: ChatDrawer;
  themeController: ThemeColorController;
  getConfigDrawer: () => ConfigDrawer;
  syncHitRegions: () => void;
}

async function refreshMcpOverview(
  getConfigDrawer: () => ConfigDrawer,
  reason: string,
): Promise<void> {
  try {
    getConfigDrawer().setMcpOverview(await invoke<McpOverview>("get_mcp_overview"));
  } catch (err) {
    logIpcError(`get_mcp_overview(${reason})`, err);
  }
}

function createSkinAndGeneralHandlers(
  ctx: ConfigDrawerHandlerCtx,
): Pick<
  ConfigHandlers,
  | "onListSkins"
  | "onGetSkinPreview"
  | "onSelectSkin"
  | "onSetSkinScale"
  | "onSetClipboardWatch"
  | "onSetAutoPaste"
  | "onSetBubbleAutoHide"
  | "onSetAllowWeb"
> {
  const { state, chat, getConfigDrawer, syncHitRegions } = ctx;
  return {
    onListSkins: async () => invoke<string[]>("list_skins"),
    onGetSkinPreview: async (skinId) => invoke<SkinPreview>("get_skin_preview", { skinId }),
    onSelectSkin: async (skinId) => {
      try {
        const skin = await invoke<LoadedSkin>("reload_skin", { skinId });
        const configDrawer = getConfigDrawer();
        applyLocalThemeCss(state, configDrawer, skin);
        const savedScale = state.skinScales[skin.manifest.id];
        emitToMain({
          type: "apply-skin",
          skin,
          preservePos: true,
          ...(savedScale !== undefined ? { scale: savedScale } : {}),
        });
        const refreshedTts = await invoke<TtsStatus>("get_tts_status");
        state.ttsAutoSpeak = refreshedTts.auto_speak;
        configDrawer.setTtsStatus(refreshedTts);
        chat.setTtsStatus(refreshedTts);
        emitToMain({ type: "tts-status", status: refreshedTts });
        if (refreshedTts.enabled && !refreshedTts.loaded && !refreshedTts.loading) {
          void warmupTtsInBackground(state, configDrawer, chat, refreshedTts);
        }
        syncHitRegions();
      } catch (err) {
        emitToMain({ type: "bubble-alert", title: "Switch Skin Failed", message: String(err) });
      }
    },
    onSetSkinScale: async (skinId, scale, persist) => {
      state.skinScales[skinId] = scale;
      emitToMain({ type: "skin-scale", scale });
      if (!persist) {
        return;
      }
      try {
        state.skinScales = await invoke<Record<string, number>>("save_skin_scale", {
          skinId,
          scale,
        });
        getConfigDrawer().setSkinScalesMap(state.skinScales);
      } catch (err) {
        emitToMain({
          type: "bubble-alert",
          title: "Save Skin Scale Failed",
          message: String(err),
        });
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
  };
}

function createLlmAndMcpHandlers(
  ctx: ConfigDrawerHandlerCtx,
): Pick<
  ConfigHandlers,
  | "onGetMcpOverview"
  | "onSaveMcpSettings"
  | "onAddMcpServer"
  | "onRemoveMcpServer"
  | "onSaveLlmSettings"
  | "onListRemoteModels"
  | "onSelectOrDownloadModel"
  | "onInstallBackend"
  | "onListModelProfiles"
> {
  const { chat } = ctx;
  return {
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
    onSaveLlmSettings: async (params) => {
      const updated = await invoke<LlmSettings>("save_llm_settings", {
        request: {
          provider: params.provider,
          baseUrl: params.baseUrl,
          model: params.model,
          apiKey: params.apiKey,
          activeBackend: params.activeBackend ?? null,
          port: params.port ?? null,
          extraArgs: params.extraArgs ?? null,
          idleUnloadEnabled: params.idleUnloadEnabled ?? null,
          temperature: params.temperature ?? null,
          topK: params.topK ?? null,
          topP: params.topP ?? null,
          maxTokens: params.maxTokens ?? null,
          thinkingEnabled: params.thinkingEnabled ?? null,
          reasoningBudget: params.reasoningBudget ?? null,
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
  };
}

function createTtsAndThemeHandlers(
  ctx: ConfigDrawerHandlerCtx,
): Pick<
  ConfigHandlers,
  | "onSaveTtsSettings"
  | "onWarmupTts"
  | "onTestSpeak"
  | "onQuickInspect"
  | "onSaveThemeColor"
  | "onSetStateFps"
  | "onDemoState"
> {
  const { state, chat, themeController, getConfigDrawer } = ctx;
  return {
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
      state.ttsAutoSpeak = next.auto_speak;
      chat.setTtsStatus(next);
      emitToMain({ type: "tts-auto-speak", enabled: next.auto_speak });
      emitToMain({ type: "tts-status", status: next });
      if (next.enabled && !next.loaded && !next.loading) {
        void warmupTtsInBackground(state, getConfigDrawer(), chat, next);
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
      state.themeColor = settings;
      themeController.apply(state.themeColor);
      emitToMain({ type: "theme-color", themeColor: state.themeColor });
      if (!persist) {
        return;
      }
      try {
        state.themeColor = await invoke<ThemeColorSettings>("save_theme_color", { settings });
        themeController.apply(state.themeColor);
        emitToMain({ type: "theme-color", themeColor: state.themeColor });
      } catch (err) {
        emitToMain({
          type: "bubble-alert",
          title: "Save Theme Color Failed",
          message: String(err),
        });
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
        getConfigDrawer().setStateFpsMap(savedMap);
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
  };
}

function createMediaAndSystemHandlers(
  ctx: ConfigDrawerHandlerCtx,
): Pick<
  ConfigHandlers,
  | "onSaveRadioSettings"
  | "onRelaunchRadio"
  | "onStopRadio"
  | "onSaveWeatherSettings"
  | "onLookupWeatherLocation"
  | "onShowLogs"
  | "onStopSidecar"
  | "onQuitApp"
  | "onOpenBench"
  | "onLayoutChange"
> {
  const { workbench, chat, getConfigDrawer, syncHitRegions } = ctx;
  return {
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
      await refreshMcpOverview(getConfigDrawer, "after-radio-save");
      return updated;
    },
    onRelaunchRadio: async () => invoke<RadioSettings>("relaunch_radio_daemon"),
    onStopRadio: async () => invoke<RadioSettings>("stop_radio_daemon"),
    onSaveWeatherSettings: async (latitude, longitude, placeLabel, unit) => {
      const updated = await invoke<WeatherSettings>("save_weather_settings", {
        latitude,
        longitude,
        placeLabel,
        unit,
      });
      await refreshMcpOverview(getConfigDrawer, "after-weather-save");
      return updated;
    },
    onLookupWeatherLocation: async (query) =>
      invoke<GeocodeCandidate[]>("lookup_weather_location", { query }),
    onShowLogs: showMcpToolCallLogs,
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
    onLayoutChange: syncHitRegions,
  };
}

function createConfigDrawerHandlers(ctx: ConfigDrawerHandlerCtx): ConfigHandlers {
  return {
    ...createSkinAndGeneralHandlers(ctx),
    ...createLlmAndMcpHandlers(ctx),
    ...createTtsAndThemeHandlers(ctx),
    ...createMediaAndSystemHandlers(ctx),
  };
}

async function loadInitialPanelsState(ctx: {
  state: PanelsState;
  workbench: WorkbenchShell;
  chat: ChatDrawer;
  configDrawer: ConfigDrawer;
  themeController: ThemeColorController;
}): Promise<void> {
  const { state, workbench, chat, configDrawer, themeController } = ctx;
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
      proofreadCfg,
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
      optionalIpc(invoke<McpOverview>("get_mcp_overview"), "get_mcp_overview"),
      invoke<LlmSettings>("get_llm_settings"),
      invoke<ModelProfileStatus[]>("list_model_profiles"),
      invoke<TtsStatus>("get_tts_status"),
      optionalIpc(invoke<RadioSettings>("get_radio_settings"), "get_radio_settings"),
      optionalIpc(invoke<RadioPlayerState>("get_radio_state"), "get_radio_state"),
      optionalIpc(invoke<WeatherSettings>("get_weather_settings"), "get_weather_settings"),
      invoke<ThemeColorSettings>("get_theme_color"),
      optionalIpc(invoke<ProofreadConfig>("proofread_get_settings"), "proofread_get_settings"),
    ]);
    state.proofreadEnabled = proofreadCfg?.enabled ?? true;
    workbench.setTabVisible("proofread", state.proofreadEnabled);

    state.skinScales = loadedScales;
    configDrawer.setSkinScalesMap(state.skinScales);
    applyLocalThemeCss(state, configDrawer, skin);
    await configDrawer.refreshSkins();
    configDrawer.setActiveSkin(skin.manifest.id);

    if (savedPos) {
      state.mascotOrigin = [savedPos.x, savedPos.y];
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
    state.ttsAutoSpeak = ttsStatus.auto_speak;
    configDrawer.setTtsStatus(ttsStatus);
    chat.setTtsStatus(ttsStatus);
    if (ttsStatus.enabled && !ttsStatus.loaded && !ttsStatus.loading) {
      void warmupTtsInBackground(state, configDrawer, chat, ttsStatus);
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
    state.themeColor = loadedThemeColor;
    configDrawer.setThemeColor(state.themeColor);
    themeController.apply(state.themeColor);
    await chat.refreshStatus();
  } catch (err) {
    emitToMain({ type: "bubble-alert", title: "Panels Init Failed", message: String(err) });
  }
}

async function subscribePanelsEvents(ctx: {
  bag: DisposableBag;
  overlayRoot: HTMLElement | null;
  state: PanelsState;
  workbench: WorkbenchShell;
  chat: ChatDrawer;
  configDrawer: ConfigDrawer;
  ensureTabMounted: (tab: WorkbenchTab) => Promise<void>;
  syncHitRegions: () => void;
}): Promise<void> {
  const {
    bag,
    overlayRoot,
    state,
    workbench,
    chat,
    configDrawer,
    ensureTabMounted,
    syncHitRegions,
  } = ctx;

  const toggleChatWorkbench = async (): Promise<void> => {
    state.mascotHidden = false;
    workbench.toggle("chat");
    workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]);
    if (workbench.isVisible()) {
      chat.focusInput();
      await chat.refreshStatus();
      focusWorkbench();
    }
  };

  const handleMainEvent = async (msg: MainEvent): Promise<void> => {
    switch (msg.type) {
      case "speak-state":
        chat.setActiveSpeakId(msg.id);
        configDrawer.setActiveSpeakId(msg.id);
        break;
      case "tts-status":
        state.ttsAutoSpeak = msg.status.auto_speak;
        configDrawer.setTtsStatus(msg.status);
        chat.setTtsStatus(msg.status);
        break;
      case "mascot-origin":
        state.mascotOrigin = [msg.x, msg.y];
        workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]);
        break;
      case "mascot-toggle-chat":
        await toggleChatWorkbench();
        break;
      case "radio-squelch":
        chat.setRadioSquelched(msg.squelched);
        break;
    }
  };

  bag.add(
    await listen<MainEvent>("gremlin://main-event", (ev) => {
      fireAndLog(handleMainEvent(ev.payload), "main-event");
    }),
  );
  const toggleProofreadWorkbench = async (): Promise<void> => {
    if (!state.proofreadEnabled) {
      return;
    }
    state.mascotHidden = false;
    workbench.toggle("proofread");
    workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]);
    if (workbench.isVisible()) {
      await ensureTabMounted("proofread");
      syncHitRegions();
      focusWorkbench();
    } else {
      syncHitRegions();
    }
  };

  bag.add(
    await listen<void>("gremlin://toggle-chat", () => {
      fireAndLog(toggleChatWorkbench(), "toggle-chat");
    }),
  );
  bag.add(
    await listen<void>("gremlin://toggle-proofread", () => {
      fireAndLog(toggleProofreadWorkbench(), "toggle-proofread");
    }),
  );
  bag.add(
    await listen<boolean>("proofread:enabled-changed", (ev) => {
      state.proofreadEnabled = ev.payload;
      workbench.setTabVisible("proofread", ev.payload);
      syncHitRegions();
    }),
  );
  bag.add(
    await listen<void>("gremlin://open-settings", () => {
      fireAndLog(
        (async () => {
          state.mascotHidden = false;
          workbench.open("settings");
          workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]);
          await configDrawer.refreshSkins();
          focusWorkbench();
        })(),
        "open-settings",
      );
    }),
  );
  bag.add(
    await listen<void>("gremlin://open-about", () => {
      state.mascotHidden = false;
      workbench.open("settings");
      workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]);
      configDrawer.showAbout();
      focusWorkbench();
    }),
  );
  await subscribeSettingsAndBadgeEvents({ bag, chat, configDrawer });
  bag.add(
    await listen<ProofreadLaunchPayload | null>("proofread:open-docked", (ev) => {
      if (!state.proofreadEnabled) {
        return;
      }
      fireAndLog(
        (async () => {
          state.mascotHidden = false;
          const wasMounted = state.proofreadMounted;
          workbench.open("proofread");
          workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]);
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
      state.mascotHidden = !state.mascotHidden;
      overlayRoot?.classList.toggle("hidden", state.mascotHidden);
      syncHitRegions();
    }),
  );
}

async function subscribeSettingsAndBadgeEvents(ctx: {
  bag: DisposableBag;
  chat: ChatDrawer;
  configDrawer: ConfigDrawer;
}): Promise<void> {
  const { bag, chat, configDrawer } = ctx;
  bag.add(
    await listen<boolean>("gremlin://clipboard-watch-changed", (ev) =>
      configDrawer.setClipboardWatch(ev.payload),
    ),
  );
  bag.add(
    await listen<boolean>("gremlin://auto-paste-changed", (ev) =>
      configDrawer.setAutoPaste(ev.payload),
    ),
  );
  bag.add(
    await listen<number>("gremlin://bubble-auto-hide-changed", (ev) =>
      configDrawer.setBubbleAutoHide(ev.payload),
    ),
  );
  bag.add(
    await listen<ModelDownloadProgress>("gremlin://model-download-progress", (ev) =>
      configDrawer.updateDownloadProgress(ev.payload),
    ),
  );
  bag.add(
    await listen<TtsDownloadProgress>("gremlin://tts-download-progress", (ev) =>
      configDrawer.updateTtsDownloadProgress(ev.payload),
    ),
  );
  bag.add(
    await listen<RadioPlayerState>("gremlin://radio-state", (ev) => chat.setRadioState(ev.payload)),
  );
  bag.add(
    await listen<ExternalBadge[]>("gremlin://badges-updated", (ev) =>
      chat.setExternalBadges(ev.payload),
    ),
  );
  void invoke<ExternalBadge[]>("get_external_badges")
    .then((badges) => chat.setExternalBadges(badges))
    .catch((err) => logIpcError("get_external_badges", err));
}

function createPanelsChatDrawer(options: {
  state: PanelsState;
  workbench: WorkbenchShell;
  getConfigDrawer: () => ConfigDrawer;
  syncHitRegions: () => void;
}): ChatDrawer {
  const { state, workbench, getConfigDrawer, syncHitRegions } = options;
  return new ChatDrawer(workbench.getPane("chat"), {
    onSend: async (message) => {
      emitToMain({ type: "animator-state", state: "thinking" });
      try {
        const reply = await invoke<ChatReply>("chat_send", {
          prompt: message,
          systemPrompt: state.activeSystemPrompt,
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
    onToggleConfig: () => {
      workbench.open("settings");
      return Promise.resolve();
    },
    onQuitApp: async () => invoke<void>("quit_app"),
    onRadioControl: async (action, value) =>
      invoke<void>("radio_control", { action, value: value ?? null }),
    onOpenRadioSettings: () => {
      workbench.open("settings");
      getConfigDrawer().openCategory("connections");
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
    shouldAutoSpeak: () => state.ttsAutoSpeak,
    onLayoutChange: syncHitRegions,
    onStatusUpdate: (summary) => workbench.setStatusSummary(summary),
    onWeatherChipUpdate: (chip) => workbench.setWeatherChip(chip),
    onRadioSummaryUpdate: (active, playing, trackLabel) =>
      workbench.setRadioState(active, playing, trackLabel),
  });
}

function registerPanelsLifecycle(options: {
  workbenchEl: HTMLElement;
  state: PanelsState;
  workbench: WorkbenchShell;
  chat: ChatDrawer;
  configDrawer: ConfigDrawer;
  proofreadWidget: ProofreadWidget;
  benchWidget: BenchWidget;
  themeController: ThemeColorController;
  resizeHandle: { dispose: () => void; isResizing: () => boolean };
  syncHitRegions: () => void;
}): DisposableBag {
  const {
    workbenchEl,
    state,
    workbench,
    chat,
    configDrawer,
    proofreadWidget,
    benchWidget,
    themeController,
    resizeHandle,
    syncHitRegions,
  } = options;
  const bag = new DisposableBag();
  bag.add(() => resizeHandle.dispose());
  bag.add(() => workbench.dispose());
  bag.add(() => chat.dispose());
  bag.add(() => configDrawer.dispose());
  bag.add(() => {
    void proofreadWidget.dispose();
    void benchWidget.dispose();
  });
  bag.add(() => themeController.dispose());
  const observer = new MutationObserver(syncHitRegions);
  observer.observe(workbenchEl, { attributes: true, attributeFilter: ["class"] });
  bag.add(() => observer.disconnect());
  const resizeObserver = new ResizeObserver(syncHitRegions);
  resizeObserver.observe(workbenchEl);
  bag.add(() => resizeObserver.disconnect());
  bag.listen(window, "resize", () =>
    workbench.anchorTo(state.mascotOrigin[0], state.mascotOrigin[1]),
  );
  window.addEventListener("beforeunload", () => bag.dispose(), { once: true });
  return bag;
}

async function bootstrapPanels(): Promise<void> {
  const overlayRoot = document.getElementById("overlay-root");
  const workbenchEl = document.getElementById("workbench-root");
  if (!workbenchEl) {
    return;
  }

  const state: PanelsState = {
    mascotHidden: false,
    mascotOrigin: [Math.round(window.innerWidth / 2), window.innerHeight - 16],
    activeSystemPrompt: "",
    skinScales: {},
    ttsAutoSpeak: false,
    ttsWarming: false,
    themeColor: createDefaultThemeColorSettings(),
    themeStyleEl: null,
    proofreadEnabled: true,
    proofreadMounted: false,
    benchMounted: false,
  };

  const proofreadWidget = new ProofreadWidget();
  const benchWidget = new BenchWidget();
  let resizeHandle: { dispose: () => void; isResizing: () => boolean } | null = null;

  const syncHitRegions = createPanelsHitSync({
    workbenchEl,
    state,
    getExtraHitRects: () => configDrawer.getExtraHitRects(),
    isDragging: () => workbench.isDragging() || resizeHandle?.isResizing() === true,
  });

  const ensureTabMounted = async (tab: WorkbenchTab): Promise<void> => {
    if (tab === "proofread") {
      if (!state.proofreadMounted) {
        state.proofreadMounted = true;
        await mountLazyWidget(proofreadWidget, workbench.getPane("proofread"), () =>
          workbench.setActiveTab("chat"),
        );
      } else {
        await proofreadWidget.refreshConfig();
      }
    } else if (tab === "bench" && !state.benchMounted) {
      state.benchMounted = true;
      await mountLazyWidget(benchWidget, workbench.getPane("bench"), () =>
        workbench.setActiveTab("chat"),
      );
    } else if (tab === "settings") {
      await configDrawer.refreshSkins();
    } else if (tab === "chat") {
      chat.focusInput();
      await chat.refreshStatus();
    }
  };

  const workbench = new WorkbenchShell(workbenchEl, {
    onLayoutChange: syncHitRegions,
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
    onRadioToggle: () => chat.toggleRadioPlayback(),
    onOpenRadioSettings: () => {
      workbench.open("settings");
      configDrawer.openCategory("connections");
    },
    onToggleAbout: () => configDrawer.toggleAbout(),
    onQuitApp: () => fireAndLog(invoke<void>("quit_app"), "quit_app"),
  });

  const themeController = new ThemeColorController({
    shouldSkipTick: () =>
      state.mascotHidden || !workbench.isVisible() || configDrawer.isScrollingActive(),
    onLiveHue: (hue) => configDrawer.syncLiveHue(hue),
  });

  const chat = createPanelsChatDrawer({
    state,
    workbench,
    getConfigDrawer: () => configDrawer,
    syncHitRegions,
  });
  workbench.mountRadioDeck(chat.getRadioDeckEl());
  workbench.mountWeatherHood(
    chat.getWeatherHoodEl(),
    () => chat.showWeatherHood(),
    () => chat.scheduleHideWeatherHood(),
  );

  const configDrawer: ConfigDrawer = new ConfigDrawer(
    workbench.getPane("settings"),
    createConfigDrawerHandlers({
      state,
      workbench,
      chat,
      themeController,
      getConfigDrawer: () => configDrawer,
      syncHitRegions,
    }),
    (version) => workbench.setVersion(version),
  );
  workbench.mountAboutOverlay(configDrawer.getAboutOverlayEl());

  resizeHandle = wireWorkbenchResize(workbenchEl, workbench, syncHitRegions);
  const bag = registerPanelsLifecycle({
    workbenchEl,
    state,
    workbench,
    chat,
    configDrawer,
    proofreadWidget,
    benchWidget,
    themeController,
    resizeHandle,
    syncHitRegions,
  });

  await loadInitialPanelsState({ state, workbench, chat, configDrawer, themeController });
  await subscribePanelsEvents({
    bag,
    overlayRoot,
    state,
    workbench,
    chat,
    configDrawer,
    ensureTabMounted,
    syncHitRegions,
  });
}

fireAndLog(bootstrapPanels(), "bootstrapPanels");
