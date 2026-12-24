import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ChatDrawer } from "./chat";
import { fireAndLog, logIpcError } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import { BenchWidget } from "./settings/bench_widget";
import { ConfigDrawer } from "./settings/drawer";
import { applyThemeColorVars, clearThemeColorVars } from "./theme_color";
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
import {
  applyExpansionAnchor,
  type ExpandDirection,
  OverlayPanel,
} from "./windowing/overlay_panel";
import { attachResizeHandles } from "./windowing/resize_controller";
import {
  detectSnapBond,
  propagateResizeBonds,
  type Rect,
  type SnapBond,
  solveSnap,
  wouldCreateCycle,
} from "./windowing/snap_solver";

const emitToMain = (action: PanelsAction): void => {
  void emit("gremlin://panels-action", action).catch((err) =>
    logIpcError(`emit(${action.type})`, err),
  );
};

async function bootstrapPanels(): Promise<void> {
  const overlayRoot = document.getElementById("overlay-root");
  const chatEl = document.getElementById("chat-drawer");
  const configEl = document.getElementById("config-drawer");
  if (!chatEl || !configEl) {
    return;
  }

  const benchEl = document.createElement("div");
  overlayRoot?.appendChild(benchEl);

  let mascotHidden = false;
  let mascotOrigin: [number, number] = [Math.round(window.innerWidth / 2), window.innerHeight - 16];
  let activeSystemPrompt = "";
  let skinScales: Record<string, number> = {};
  let currentSkinId = "";
  let ttsAutoSpeak = false;
  let ttsWarming = false;
  let themeColor: ThemeColorSettings = {
    hue_cycle: false,
    custom_enabled: false,
    hue: 199,
    saturation: 78,
    value: 90,
    cycle_seconds: 20,
  };
  let liveCycleHue = 199;
  let hueCycleTimer: number | null = null;
  let themeStyleEl: HTMLStyleElement | null = null;

  let hitSyncRaf: number | null = null;
  let lastHitSignature = "";
  let wasDragging = false;

  const collectVisiblePanelHitRects = (): HitRect[] => {
    const rects: HitRect[] = [...configDrawer.getExtraHitRects()];
    for (const el of [chatEl, configEl, benchEl]) {
      if (!el.classList.contains("hidden")) {
        const r = el.getBoundingClientRect();
        rects.push({ x: r.left, y: r.top, width: r.width, height: r.height });
      }
    }
    return rects;
  };

  const buildHitSignature = (rects: readonly HitRect[], anyDragging: boolean): string => {
    const body = rects
      .map(
        (r) =>
          `${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)},${Math.round(r.height)}`,
      )
      .join(";");
    return `${anyDragging ? 1 : 0}|${body}`;
  };

  const flushHitRegions = () => {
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

    const anyDragging = chat.isDragging() || configDrawer.isDragging() || benchPanel.isDragging();
    if (anyDragging && wasDragging) {
      return;
    }
    wasDragging = anyDragging;

    const rects = collectVisiblePanelHitRects();
    const sig = buildHitSignature(rects, anyDragging);
    if (sig === lastHitSignature) {
      return;
    }
    lastHitSignature = sig;
    void invoke("update_panels_hit_region", {
      rects,
      dragging: anyDragging,
    }).catch((err) => logIpcError("update_panels_hit_region", err));
  };

  const syncHitRegions = () => {
    if (hitSyncRaf !== null) {
      return;
    }
    hitSyncRaf = requestAnimationFrame(() => {
      hitSyncRaf = null;
      flushHitRegions();
    });
  };

  const stopHueCycle = () => {
    if (hueCycleTimer !== null) {
      window.clearInterval(hueCycleTimer);
      hueCycleTimer = null;
    }
  };

  const applyThemeColorMode = () => {
    stopHueCycle();
    if (themeColor.hue_cycle) {
      const rawCycle = themeColor.cycle_seconds > 0 ? themeColor.cycle_seconds : 360;
      const cycleSecs = Math.max(10, Math.min(600, rawCycle));
      const rawStepMs = Math.round((cycleSecs * 1000) / 360);
      const stepMs = Math.max(50, rawStepMs);
      const hueStep = Math.max(1, Math.round((360 * stepMs) / (cycleSecs * 1000)));
      liveCycleHue = ((Math.round(themeColor.hue) % 360) + 360) % 360;
      applyThemeColorVars(liveCycleHue, themeColor.saturation, themeColor.value);
      configDrawer.syncLiveHue(liveCycleHue);
      hueCycleTimer = window.setInterval(() => {
        if (configDrawer.isScrollingActive()) {
          return;
        }
        if (
          mascotHidden ||
          (chatEl.classList.contains("hidden") &&
            configEl.classList.contains("hidden") &&
            benchEl.classList.contains("hidden"))
        ) {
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
  };

  type PanelId = "chat" | "config" | "bench";
  let activeBonds: SnapBond[] = [];

  const getPanelEl = (panelId: PanelId): HTMLElement => {
    if (panelId === "chat") {
      return chatEl;
    }
    if (panelId === "config") {
      return configEl;
    }
    return benchEl;
  };

  const getPanelRect = (el: HTMLElement): Rect => {
    const r = el.getBoundingClientRect();
    const x = Number.parseFloat(el.style.left);
    const y = Number.parseFloat(el.style.top);
    return {
      x: Number.isFinite(x) ? x : r.left,
      y: Number.isFinite(y) ? y : r.top,
      w: r.width,
      h: r.height,
    };
  };

  const getFastPanelRect = (el: HTMLElement): Rect => {
    const x = Number.parseFloat(el.style.left);
    const y = Number.parseFloat(el.style.top);
    return {
      x: Number.isFinite(x) ? x : 0,
      y: Number.isFinite(y) ? y : 0,
      w: el.offsetWidth,
      h: el.offsetHeight,
    };
  };

  const getPanelEntries = (): Array<{ id: PanelId; el: HTMLElement }> => [
    { id: "chat", el: chatEl },
    { id: "config", el: configEl },
    { id: "bench", el: benchEl },
  ];

  const getOverlayWorkArea = (): Rect => ({
    x: 0,
    y: 0,
    w: window.innerWidth,
    h: window.innerHeight,
  });

  const getAllPanelRects = (): Record<string, Rect> => {
    const map: Record<string, Rect> = {};
    for (const p of getPanelEntries()) {
      if (!p.el.classList.contains("hidden")) {
        map[p.id] = getPanelRect(p.el);
      }
    }
    return map;
  };

  const persistPanelPos = (panelId: PanelId, x: number, y: number) => {
    if (panelId === "bench") {
      return;
    }
    void invoke("save_panel_position", {
      panelId,
      x: Math.round(x),
      y: Math.round(y),
    }).catch((err) => logIpcError(`save_panel_position(${panelId})`, err));
  };

  const getExpandDirectionForPanel = (panelId: PanelId): ExpandDirection => {
    const bond = activeBonds.find((b) => b.childId === panelId);
    if (!bond) {
      return "center";
    }
    if (bond.edge === "top") {
      return "up";
    }
    if (bond.edge === "bottom") {
      return "down";
    }
    if (bond.edge === "left") {
      return "left";
    }
    return "right";
  };

  const tryAddBond = (candidate: SnapBond | null): boolean => {
    if (!candidate || wouldCreateCycle(activeBonds, candidate.anchorId, candidate.childId)) {
      return false;
    }
    activeBonds.push(candidate);
    return true;
  };

  const refreshChatChildBonds = (panelRect: Rect): void => {
    for (const peer of getPanelEntries()) {
      if (peer.id === "chat" || peer.el.classList.contains("hidden")) {
        continue;
      }
      if (activeBonds.some((b) => b.childId === peer.id)) {
        continue;
      }
      tryAddBond(detectSnapBond("chat", panelRect, peer.id, getPanelRect(peer.el)));
    }
  };

  const refreshBondsForPanel = (panelId: PanelId, panelRect: Rect): void => {
    if (panelId === "chat") {
      refreshChatChildBonds(panelRect);
      return;
    }

    activeBonds = activeBonds.filter((b) => b.childId !== panelId);
    const orderedPeers = getPanelEntries().sort((a, b) =>
      a.id === "chat" ? -1 : b.id === "chat" ? 1 : 0,
    );
    for (const peer of orderedPeers) {
      if (peer.id === panelId || peer.el.classList.contains("hidden")) {
        continue;
      }
      if (tryAddBond(detectSnapBond(peer.id, getPanelRect(peer.el), panelId, panelRect))) {
        break;
      }
    }
  };

  const setPanelPinnedPos = (panelId: PanelId, x: number, y: number): void => {
    if (panelId === "chat") {
      chat.setPosition(x, y);
    } else if (panelId === "bench") {
      benchPanel.setPosition(x, y);
    } else {
      configDrawer.setPosition(x, y);
      configEl.style.left = `${Math.round(x)}px`;
      configEl.style.top = `${Math.round(y)}px`;
    }
  };

  const handlePanelSnapPreview = (
    panelId: PanelId,
    rawX: number,
    rawY: number,
  ): { x: number; y: number } | null => {
    const el = getPanelEl(panelId);
    const rect: Rect = { x: rawX, y: rawY, w: el.offsetWidth, h: el.offsetHeight };
    const siblingRects = getPanelEntries()
      .filter((p) => p.id !== panelId && !p.el.classList.contains("hidden"))
      .map((p) => getFastPanelRect(p.el));
    const snapped = solveSnap(rect, siblingRects);
    const didSnap = snapped.snappedX || snapped.snappedY;
    el.classList.toggle("snap-hover", didSnap);
    return didSnap ? { x: snapped.x, y: snapped.y } : null;
  };

  const toPanelId = (id: string): PanelId | null => {
    if (id === "chat" || id === "config" || id === "bench") {
      return id;
    }
    return null;
  };

  const getOtherBondPanel = (bond: SnapBond, panelId: PanelId): PanelId | null => {
    if (bond.anchorId === panelId) {
      return toPanelId(bond.childId);
    }
    if (bond.childId === panelId) {
      return toPanelId(bond.anchorId);
    }
    return null;
  };

  const collectBondedPeers = (rootId: PanelId): Set<PanelId> => {
    const bondedPeers = new Set<PanelId>();
    const queue: PanelId[] = [rootId];
    while (queue.length > 0) {
      const cur = queue.shift();
      if (cur === undefined) {
        continue;
      }
      for (const b of activeBonds) {
        const other = getOtherBondPanel(b, cur);
        if (other !== null && other !== rootId && !bondedPeers.has(other)) {
          bondedPeers.add(other);
          queue.push(other);
        }
      }
    }
    return bondedPeers;
  };

  const translateBondedPeer = (
    peer: { id: PanelId; el: HTMLElement },
    dx: number,
    dy: number,
  ): void => {
    const curX = Number.parseFloat(peer.el.style.left);
    const curY = Number.parseFloat(peer.el.style.top);
    const baseX = Number.isFinite(curX) ? curX : 0;
    const baseY = Number.isFinite(curY) ? curY : 0;
    const nx = Math.round(
      Math.max(8, Math.min(baseX + dx, window.innerWidth - peer.el.offsetWidth - 8)),
    );
    const ny = Math.round(
      Math.max(8, Math.min(baseY + dy, window.innerHeight - peer.el.offsetHeight - 8)),
    );
    if (peer.id === "bench") {
      benchPanel.setPosition(nx, ny);
      return;
    }
    configDrawer.setPosition(nx, ny);
    configEl.style.left = `${nx}px`;
    configEl.style.top = `${ny}px`;
  };

  const handlePanelDragDelta = (
    draggedId: PanelId,
    dx: number,
    dy: number,
    detach: boolean,
  ): void => {
    if (activeBonds.length === 0) {
      return;
    }
    if (draggedId !== "chat" || detach) {
      activeBonds = activeBonds.filter((b) => b.anchorId !== draggedId && b.childId !== draggedId);
      return;
    }

    const bondedPeers = collectBondedPeers(draggedId);
    for (const peer of getPanelEntries()) {
      if (bondedPeers.has(peer.id) && !peer.el.classList.contains("hidden")) {
        translateBondedPeer(peer, dx, dy);
      }
    }
  };

  const handlePanelDragCommit = (panelId: PanelId, x: number, y: number): void => {
    const el = getPanelEl(panelId);
    el.classList.remove("snap-hover");
    const rect = { ...getPanelRect(el), x, y };
    const siblingRects = getPanelEntries()
      .filter((p) => p.id !== panelId && !p.el.classList.contains("hidden"))
      .map((p) => getPanelRect(p.el));
    const snapped = solveSnap(rect, siblingRects);
    const committed: Rect = { ...rect, x: snapped.x, y: snapped.y };
    setPanelPinnedPos(panelId, committed.x, committed.y);
    persistPanelPos(panelId, committed.x, committed.y);
    refreshBondsForPanel(panelId, committed);
    for (const peer of getPanelEntries()) {
      if (peer.id === panelId || peer.el.classList.contains("hidden")) {
        continue;
      }
      const r = getPanelRect(peer.el);
      if (activeBonds.some((b) => b.anchorId === peer.id || b.childId === peer.id)) {
        persistPanelPos(peer.id, r.x, r.y);
      }
    }
  };

  const reanchorPanels = () => {
    const [ox, oy] = mascotOrigin;
    chat.anchorTo(ox, oy);
    let chatRect: { left: number; right: number; top: number } | null = null;
    if (chat.isVisible()) {
      const base = getPanelRect(chatEl);
      chatRect = { left: base.x, right: base.x + base.w, top: base.y };
    }
    configDrawer.anchorTo(ox, oy, chatRect);
    if (
      chat.isVisible() &&
      configDrawer.isVisible() &&
      !activeBonds.some((b) => b.childId === "config")
    ) {
      refreshBondsForPanel("config", getPanelRect(configEl));
    }
    syncHitRegions();
  };

  const warmupTtsInBackground = async (currentStatus: TtsStatus): Promise<void> => {
    if (ttsWarming) {
      return;
    }
    ttsWarming = true;
    const modelLabel =
      currentStatus.expressive_supported &&
      currentStatus.expressive_enabled &&
      currentStatus.expressive_model !== null &&
      currentStatus.expressive_model !== undefined &&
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

  const applyLocalThemeCss = (skin: LoadedSkin) => {
    currentSkinId = skin.manifest.id;
    activeSystemPrompt = skin.manifest.persona.system_prompt;
    chat.setOffset(...skin.manifest.anchors.chat_offset);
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

  const chat = new ChatDrawer(chatEl, {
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
      await configDrawer.toggle();
      reanchorPanels();
    },
    onQuitApp: async () => invoke<void>("quit_app"),
    onRadioControl: async (action, value) =>
      invoke<void>("radio_control", { action, value: value ?? null }),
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
    onStopSpeak: () => {
      emitToMain({ type: "stop-speak" });
    },
    shouldAutoSpeak: () => ttsAutoSpeak,
    onLayoutChange: () => {
      if (chat.isDragging() || configDrawer.isDragging() || benchPanel.isDragging()) {
        syncHitRegions();
      } else {
        reanchorPanels();
      }
    },
    onSnapPreview: (rawX, rawY) => handlePanelSnapPreview("chat", rawX, rawY),
    onDragDelta: (dx, dy, detach) => {
      handlePanelDragDelta("chat", dx, dy, detach);
    },
    onPositionCommit: (x, y) => {
      handlePanelDragCommit("chat", x, y);
    },
  });

  const configDrawer = new ConfigDrawer(configEl, {
    onListSkins: async () => invoke<string[]>("list_skins"),
    onGetSkinPreview: async (skinId: string) => invoke<SkinPreview>("get_skin_preview", { skinId }),
    onSelectSkin: async (skinId: string) => {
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
        reanchorPanels();
      } catch (err) {
        emitToMain({ type: "bubble-alert", title: "Switch Skin Failed", message: String(err) });
      }
    },
    onSetSkinScale: async (skinId: string, scale: number, persist: boolean) => {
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
    onSetClipboardWatch: async (enabled: boolean) => {
      await invoke("set_clipboard_watch", { enabled });
    },
    onSetAutoPaste: async (enabled: boolean) => {
      await invoke("set_auto_paste", { enabled });
    },
    onSetBubbleAutoHide: async (seconds: number) => {
      const saved = await invoke<number>("save_bubble_auto_hide", { seconds });
      emitToMain({ type: "bubble-auto-hide", seconds: saved });
    },
    onSetAllowWeb: async (allow: boolean) => {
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
            hueCycle: settings.hue_cycle,
            customEnabled: settings.custom_enabled,
            hue: settings.hue,
            saturation: settings.saturation,
            value: settings.value,
            cycleSeconds: settings.cycle_seconds,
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
        const status = r.ok ? "ok" : "ERR";
        return `[${ts}] ${r.source} -> ${r.tool_name} (${status}, ${r.elapsed_ms}ms)\n  ${r.output_preview}`;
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
    onQuitApp: async () => {
      await invoke("quit_app");
    },
    onOpenBench: () => {
      const anchor = configDrawer.isVisible()
        ? configEl.getBoundingClientRect()
        : chat.isVisible()
          ? chatEl.getBoundingClientRect()
          : null;
      void benchPanel.toggle(anchor).then(() => {
        if (benchPanel.isVisible()) {
          refreshBondsForPanel("bench", getPanelRect(benchEl));
          void getCurrentWindow()
            .setFocus()
            .catch((err) => logIpcError("setFocus(bench)", err));
        }
        syncHitRegions();
      });
    },
    onLayoutChange: () => {
      if (chat.isDragging() || configDrawer.isDragging() || benchPanel.isDragging()) {
        syncHitRegions();
      } else {
        reanchorPanels();
      }
    },
    onSnapPreview: (rawX, rawY) => handlePanelSnapPreview("config", rawX, rawY),
    onDragDelta: (dx, dy, detach) => {
      handlePanelDragDelta("config", dx, dy, detach);
    },
    onPositionCommit: (x, y) => {
      handlePanelDragCommit("config", x, y);
    },
  });

  const benchPanel = new OverlayPanel(benchEl, new BenchWidget(), {
    id: "bench",
    defaultWidth: 560,
    defaultHeight: 400,
    expandDirection: "down",
    handlers: {
      onLayoutChange: () => {
        syncHitRegions();
      },
      onSnapPreview: (rawX, rawY) => handlePanelSnapPreview("bench", rawX, rawY),
      onDragDelta: (dx, dy, detach) => {
        handlePanelDragDelta("bench", dx, dy, detach);
      },
      onPositionCommit: (x, y) => {
        handlePanelDragCommit("bench", x, y);
      },
      onResizeCommit: (finalRect) => {
        const siblingRects = getPanelEntries()
          .filter((p) => p.id !== "bench" && !p.el.classList.contains("hidden"))
          .map((p) => getPanelRect(p.el));
        const snapped = solveSnap(finalRect, siblingRects);
        benchPanel.setPosition(snapped.x, snapped.y);
        refreshBondsForPanel("bench", { ...finalRect, x: snapped.x, y: snapped.y });
      },
      getExpandDirection: () => getExpandDirectionForPanel("bench"),
    },
  });

  const bag = new DisposableBag();
  bag.add(() => benchPanel.dispose());
  bag.add(() => configDrawer.dispose());
  bag.add(() => stopHueCycle());
  window.addEventListener("beforeunload", () => bag.dispose(), { once: true });

  const observer = new MutationObserver(() => syncHitRegions());
  observer.observe(chatEl, { attributes: true, attributeFilter: ["class"] });
  observer.observe(configEl, { attributes: true, attributeFilter: ["class"] });
  observer.observe(benchEl, { attributes: true, attributeFilter: ["class"] });
  bag.add(() => observer.disconnect());

  let lastConfigSize: { w: number; h: number } | null = null;
  const applyConfigExpansion = (prev: { w: number; h: number }, next: DOMRect): void => {
    const dir = getExpandDirectionForPanel("config");
    const moved = applyExpansionAnchor(configEl, prev.w, prev.h, next.width, next.height, dir);
    if (!moved) {
      return;
    }
    const nx = Number.parseFloat(configEl.style.left);
    const ny = Number.parseFloat(configEl.style.top);
    if (Number.isFinite(nx) && Number.isFinite(ny)) {
      configDrawer.setPosition(nx, ny);
    }
  };

  const handleConfigResize = (): void => {
    if (!configDrawer.isVisible() || configDrawer.isDragging()) {
      lastConfigSize = null;
      return;
    }
    const r = configEl.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) {
      return;
    }
    if (lastConfigSize) {
      applyConfigExpansion(lastConfigSize, r);
    }
    lastConfigSize = { w: r.width, h: r.height };
  };

  const resizeObserver = new ResizeObserver((entries) => {
    for (const entry of entries) {
      if (entry.target === configEl) {
        handleConfigResize();
      }
    }
    syncHitRegions();
  });
  resizeObserver.observe(chatEl);
  resizeObserver.observe(configEl);
  resizeObserver.observe(benchEl);
  bag.add(() => resizeObserver.disconnect());
  bag.listen(window, "resize", () => reanchorPanels());

  const overlayPanels = getPanelEntries().filter((p) => p.id !== "bench");
  const applyPanelRect = (el: HTMLElement, rect: Rect): void => {
    el.style.left = `${Math.round(rect.x)}px`;
    el.style.top = `${Math.round(rect.y)}px`;
    el.style.width = `${Math.round(rect.w)}px`;
    el.style.height = `${Math.round(rect.h)}px`;
    syncHitRegions();
  };

  const syncPropagatedPeer = (
    peer: { id: PanelId; el: HTMLElement },
    r: Rect,
    persist: boolean,
  ): void => {
    const prev = getPanelRect(peer.el);
    if (Math.round(prev.x) === Math.round(r.x) && Math.round(prev.y) === Math.round(r.y)) {
      return;
    }
    peer.el.style.left = `${Math.round(r.x)}px`;
    peer.el.style.top = `${Math.round(r.y)}px`;
    if (persist) {
      persistPanelPos(peer.id, r.x, r.y);
    }
  };

  const applyPropagatedRects = (
    sourceId: PanelId,
    nextRects: Readonly<Record<string, Rect>>,
    persist: boolean,
  ): void => {
    for (const peer of getPanelEntries()) {
      if (peer.id === sourceId || peer.el.classList.contains("hidden")) {
        continue;
      }
      const r = nextRects[peer.id];
      if (r) {
        syncPropagatedPeer(peer, r, persist);
      }
    }
    syncHitRegions();
  };

  for (const { id, el } of overlayPanels) {
    const getDynamicBounds = () => ({
      minW: 260,
      minH: 140,
      maxW: Math.max(260, Math.floor(window.innerWidth * 0.9)),
      maxH: Math.max(140, Math.floor(window.innerHeight * 0.85)),
    });
    const resizeHandle = attachResizeHandles(el, {
      bounds: getDynamicBounds(),
      getBounds: getDynamicBounds,
      getRect: () => getPanelRect(el),
      onResize: (nextRect) => {
        applyPanelRect(el, nextRect);
        if (activeBonds.length > 0) {
          const rects = getAllPanelRects();
          rects[id] = nextRect;
          const prop = propagateResizeBonds(rects, activeBonds, id, getOverlayWorkArea());
          activeBonds = prop.activeBonds;
          applyPropagatedRects(id, prop.nextRects, false);
        }
      },
      onResizeEnd: (finalRect) => {
        const siblingRects = overlayPanels
          .filter((p) => p.id !== id && !p.el.classList.contains("hidden"))
          .map((p) => getPanelRect(p.el));
        const snapped = solveSnap(finalRect, siblingRects);
        const committed: Rect = { ...finalRect, x: snapped.x, y: snapped.y };
        applyPanelRect(el, committed);
        persistPanelPos(id, committed.x, committed.y);
        refreshBondsForPanel(id, committed);
        if (activeBonds.length > 0) {
          const rects = getAllPanelRects();
          rects[id] = committed;
          const prop = propagateResizeBonds(rects, activeBonds, id, getOverlayWorkArea());
          activeBonds = prop.activeBonds;
          applyPropagatedRects(id, prop.nextRects, true);
        }
      },
    });
    bag.add(() => resizeHandle.dispose());
  }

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
      chat.setPosition(savedPanels.chat.x, savedPanels.chat.y);
    }
    if (savedPanels.config) {
      configDrawer.setPosition(savedPanels.config.x, savedPanels.config.y);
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
    reanchorPanels();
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
      reanchorPanels();
    } else if (msg.type === "mascot-toggle-chat") {
      mascotHidden = false;
      await chat.toggle();
      reanchorPanels();
      if (chat.isVisible()) {
        void getCurrentWindow()
          .setFocus()
          .catch((err) => logIpcError("setFocus(chat)", err));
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
          await chat.toggle();
          reanchorPanels();
          if (chat.isVisible()) {
            void getCurrentWindow()
              .setFocus()
              .catch((err) => logIpcError("setFocus(toggle-chat)", err));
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
          reanchorPanels();
          try {
            await configDrawer.open();
            void getCurrentWindow()
              .setFocus()
              .catch((err) => logIpcError("setFocus(settings)", err));
          } finally {
            reanchorPanels();
          }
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
    await listen<void>("gremlin://toggle-hide", () => {
      mascotHidden = !mascotHidden;
      if (overlayRoot) {
        overlayRoot.classList.toggle("hidden", mascotHidden);
      }
      syncHitRegions();
    }),
  );

  void currentSkinId;
}

fireAndLog(bootstrapPanels(), "bootstrapPanels");
