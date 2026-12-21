import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { SpriteAnimator } from "./animator";
import { DiffBubble } from "./bubble";
import { ChatDrawer } from "./chat";
import { ConfigDrawer } from "./config_drawer";
import { applyThemeColorVars, clearThemeColorVars } from "./theme_color";
import type {
  ChatReply,
  ExternalBadge,
  GeocodeCandidate,
  LexicalReport,
  LlmSettings,
  LoadedSkin,
  McpOverview,
  ModelDownloadProgress,
  ModelProfileStatus,
  RadioPlayerState,
  RadioSettings,
  RemoteModelInfo,
  SidecarStatus,
  SkinPreview,
  ThemeColorSettings,
  ToolCallRecord,
  TtsDownloadProgress,
  TtsStatus,
  WeatherSettings,
} from "./types";

interface HitRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

async function bootstrap(): Promise<void> {
  const canvas = document.getElementById("gremlin-canvas") as HTMLCanvasElement | null;
  const bubbleEl = document.getElementById("diff-bubble");
  const chatEl = document.getElementById("chat-drawer");
  const configEl = document.getElementById("config-drawer");
  if (!canvas || !bubbleEl || !chatEl || !configEl) {
    return;
  }

  const animator = new SpriteAnimator(canvas);
  const overlayRoot = document.getElementById("overlay-root");
  let mascotHidden = false;
  let activeSystemPrompt = "";
  let skinScales: Record<string, number> = {};
  let currentSkinId = "";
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
  let ttsAutoSpeak = false;
  let radioSquelchEnabled = true;
  let squelchedByTts = false;
  let ttsWarming = false;
  let audioCtx: AudioContext | null = null;
  let speakGeneration = 0;
  let ttsSlowRenderMode = false;
  let nextStartTime = 0;
  let activeSpeakId: string | null = null;
  let cancelPendingStreamWait: (() => void) | null = null;
  const activeSources = new Set<AudioBufferSourceNode>();
  const speakStateListeners = new Set<(id: string | null) => void>();

  const setActiveSpeakId = (id: string | null): void => {
    activeSpeakId = id;
    for (const cb of speakStateListeners) {
      cb(id);
    }
  };

  type TtsStreamEvent =
    | { event: "chunk"; seq: number; sample_rate: number; wav_base64: string }
    | {
        event: "done";
        total_chunks: number;
        total_audio_secs: number;
        elapsed_ms: number;
        cancelled: boolean;
      };

  const ensureAudioContext = async (): Promise<AudioContext> => {
    if (!audioCtx) {
      audioCtx = new AudioContext();
    }
    if (audioCtx.state === "suspended") {
      await audioCtx.resume();
    }
    return audioCtx;
  };

  const decodeBase64ToArrayBuffer = (b64: string): ArrayBuffer => {
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) {
      bytes[i] = bin.charCodeAt(i);
    }
    return bytes.buffer;
  };

  const squelchRadioForSpeak = (): void => {
    if (radioSquelchEnabled && !squelchedByTts && chat.isRadioPlaying()) {
      squelchedByTts = true;
      void invoke<RadioPlayerState>("radio_control", { action: "pause", value: null })
        .then((st) => chat.setRadioState(st))
        .catch(() => {});
    }
  };

  const unsquelchRadioAfterSpeak = (): void => {
    if (squelchedByTts) {
      squelchedByTts = false;
      void invoke<RadioPlayerState>("radio_control", { action: "play", value: null })
        .then((st) => chat.setRadioState(st))
        .catch(() => {});
    }
  };

  const stopStreamingAudio = (keepSquelched = false): void => {
    speakGeneration += 1;
    cancelPendingStreamWait?.();
    cancelPendingStreamWait = null;
    for (const src of activeSources) {
      try {
        src.stop();
      } catch {
        // already stopped
      }
      src.disconnect();
    }
    activeSources.clear();
    nextStartTime = 0;
    setActiveSpeakId(null);
    void invoke("tts_stop").catch(() => {});
    if (!keepSquelched) {
      unsquelchRadioAfterSpeak();
    }
  };

  const warmupTtsInBackground = async (currentStatus: TtsStatus): Promise<void> => {
    if (ttsWarming) return;
    ttsWarming = true;
    configDrawer.setTtsLoading(true, "Loading Pocket TTS (18M)...");
    chat.setTtsLoading(true);
    try {
      const warmed = await invoke<TtsStatus>("tts_warmup");
      configDrawer.setTtsStatus(warmed);
      chat.setTtsStatus(warmed);
    } catch (err) {
      const errStatus = {
        ...currentStatus,
        loaded: false,
        error: String(err),
      };
      configDrawer.setTtsStatus(errStatus);
      chat.setTtsStatus(errStatus);
    } finally {
      ttsWarming = false;
      configDrawer.setTtsLoading(false);
      chat.setTtsLoading(false);
    }
  };

  const speakText = async (text: string, sourceId?: string): Promise<void> => {
    const clean = text.trim();
    if (!clean) return;
    if (sourceId && activeSpeakId === sourceId) {
      stopStreamingAudio(false);
      return;
    }
    stopStreamingAudio(true);
    squelchRadioForSpeak();
    const gen = speakGeneration;
    setActiveSpeakId(sourceId ?? "__generic__");
    let streamFinished = false;
    let finishDoneWait: () => void = () => {};
    const doneReceived = new Promise<void>((resolve) => {
      finishDoneWait = resolve;
    });
    cancelPendingStreamWait = finishDoneWait;
    try {
      const ctx = await ensureAudioContext();
      const streamStartMs = performance.now();
      let bufferingUntilDone = ttsSlowRenderMode;
      const deferredBuffers: AudioBuffer[] = [];
      let doneEvent: Extract<TtsStreamEvent, { event: "done" }> | null = null;
      const scheduleBuffer = (audioBuffer: AudioBuffer): void => {
        const source = ctx.createBufferSource();
        source.buffer = audioBuffer;
        source.connect(ctx.destination);
        const startAt = Math.max(ctx.currentTime + 0.015, nextStartTime);
        nextStartTime = startAt + audioBuffer.duration;
        activeSources.add(source);
        source.onended = () => {
          activeSources.delete(source);
          source.disconnect();
          if (gen === speakGeneration && streamFinished && activeSources.size === 0) {
            setActiveSpeakId(null);
            unsquelchRadioAfterSpeak();
          }
        };
        source.start(startAt);
      };

      let decodeChain = Promise.resolve();
      const onEvent = new Channel<TtsStreamEvent>();
      onEvent.onmessage = (msg) => {
        if (gen !== speakGeneration) {
          finishDoneWait();
          return;
        }
        if (msg.event === "done") {
          doneEvent = msg;
          finishDoneWait();
          return;
        }
        if (msg.event !== "chunk") {
          return;
        }
        const wavB64 = msg.wav_base64;
        const seq = msg.seq;
        decodeChain = decodeChain.then(async () => {
          if (gen !== speakGeneration) return;
          const buf = decodeBase64ToArrayBuffer(wavB64);
          const audioBuffer = await ctx.decodeAudioData(buf);
          if (gen !== speakGeneration) return;
          if (seq === 0 && audioBuffer.duration > 0.05) {
            const renderSecs = (performance.now() - streamStartMs) / 1000;
            if (renderSecs / audioBuffer.duration >= 0.95) {
              bufferingUntilDone = true;
            }
          }
          if (bufferingUntilDone) {
            deferredBuffers.push(audioBuffer);
          } else {
            scheduleBuffer(audioBuffer);
          }
        });
      };

      await invoke("tts_speak_stream", { text: clean, onEvent });
      if (gen === speakGeneration) {
        // Wait for the final "done" Channel message so queued chunk callbacks flush before checking activeSources.
        let doneTimeoutId: number | null = null;
        try {
          await Promise.race([
            doneReceived,
            new Promise<void>((resolve) => {
              doneTimeoutId = window.setTimeout(resolve, 1500);
            }),
          ]);
        } finally {
          if (doneTimeoutId !== null) {
            window.clearTimeout(doneTimeoutId);
          }
          if (cancelPendingStreamWait === finishDoneWait) {
            cancelPendingStreamWait = null;
          }
        }
      }
      await decodeChain;
      const doneSnapshot = doneEvent as Extract<TtsStreamEvent, { event: "done" }> | null;
      if (doneSnapshot && !doneSnapshot.cancelled && doneSnapshot.total_audio_secs > 0.1) {
        const overallRtf = doneSnapshot.elapsed_ms / 1000 / doneSnapshot.total_audio_secs;
        ttsSlowRenderMode = overallRtf >= 0.95;
      }
      if (gen === speakGeneration && deferredBuffers.length > 0 && !doneSnapshot?.cancelled) {
        nextStartTime = ctx.currentTime + 0.015;
        for (const buf of deferredBuffers) {
          scheduleBuffer(buf);
        }
      }
      streamFinished = true;
      if (gen === speakGeneration) {
        if (activeSources.size === 0) {
          setActiveSpeakId(null);
          unsquelchRadioAfterSpeak();
        }
        const refreshed = await invoke<TtsStatus>("get_tts_status");
        configDrawer.setTtsStatus(refreshed);
        chat.setTtsStatus(refreshed);
      }
    } catch (err) {
      if (gen === speakGeneration) {
        setActiveSpeakId(null);
        unsquelchRadioAfterSpeak();
        bubble.showAlert("TTS Speak Failed", String(err));
        reanchorPanels();
      }
    }
  };

  let hitSyncRaf: number | null = null;
  let lastHitSignature = "";

  const flushHitRegions = () => {
    if (mascotHidden) {
      if (lastHitSignature === "hidden") {
        return;
      }
      lastHitSignature = "hidden";
      void invoke("update_hit_region", { rects: [], dragging: false }).catch(() => {});
      return;
    }
    const rects: HitRect[] = [animator.getBounds(), ...configDrawer.getExtraHitRects()];
    for (const el of [bubbleEl, chatEl, configEl]) {
      if (!el.classList.contains("hidden")) {
        const r = el.getBoundingClientRect();
        rects.push({ x: r.left, y: r.top, width: r.width, height: r.height });
      }
    }
    const anyDragging =
      animator.isDragging() || bubble.isDragging() || chat.isDragging() || configDrawer.isDragging();
    const sig = `${anyDragging ? 1 : 0}|${rects
      .map((r) => `${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)},${Math.round(r.height)}`)
      .join(";")}`;
    if (sig === lastHitSignature) {
      return;
    }
    lastHitSignature = sig;
    void invoke("update_hit_region", {
      rects,
      dragging: anyDragging,
    }).catch(() => {});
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
      const cycleSecs = Math.max(10, Math.min(600, themeColor.cycle_seconds || 360));
      const rawStepMs = Math.round((cycleSecs * 1000) / 360);
      const stepMs = Math.max(50, rawStepMs);
      const hueStep = Math.max(1, Math.round((360 * stepMs) / (cycleSecs * 1000)));
      liveCycleHue = ((Math.round(themeColor.hue) % 360) + 360) % 360;
      applyThemeColorVars(liveCycleHue, themeColor.saturation, themeColor.value);
      configDrawer.syncLiveHue(liveCycleHue);
      hueCycleTimer = window.setInterval(() => {
        if (configDrawer.isScrollingActive()) return;
        if (
          mascotHidden ||
          (bubbleEl.classList.contains("hidden") &&
            chatEl.classList.contains("hidden") &&
            configEl.classList.contains("hidden"))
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

  const persistPanelPos = (panelId: "chat" | "bubble" | "config", x: number, y: number) => {
    void invoke("save_panel_position", {
      panelId,
      x: Math.round(x),
      y: Math.round(y),
    }).catch(() => {});
  };

  const reanchorPanels = () => {
    const [ox, oy] = animator.getOrigin();
    chat.anchorTo(ox, oy);
    const chatRect = chat.isVisible() ? chatEl.getBoundingClientRect() : null;
    bubble.anchorTo(ox, oy, chatRect);
    configDrawer.anchorTo(ox, oy, chatRect);
    syncHitRegions();
  };

  const bubble = new DiffBubble(bubbleEl, {
    onAcceptFix: async (corrected) => {
      await invoke("accept_fix", { corrected });
      animator.setState("fixed");
      syncHitRegions();
    },
    onAddWord: async (word) => {
      await invoke("add_user_word", { word });
      animator.setState("fixed");
      syncHitRegions();
    },
    onSmartFix: async (original) => {
      animator.setState("thinking");
      try {
        const fixed = await invoke<string>("smart_fix_text", { text: original });
        animator.setState("fixed");
        return fixed;
      } catch (err) {
        animator.setState("idle");
        throw err;
      }
    },
    onSpeak: speakText,
    onDismiss: () => {
      bubble.hide();
      animator.setState("idle");
      syncHitRegions();
    },
    onLayoutChange: () => {
      syncHitRegions();
    },
    onPositionCommit: (x, y) => {
      persistPanelPos("bubble", x, y);
    },
  });

  let themeStyleEl: HTMLStyleElement | null = null;
  const applyLoadedSkin = async (skin: LoadedSkin, preservePos: boolean) => {
    const prevAnchor = animator.getBottomCenter();
    currentSkinId = skin.manifest.id;
    activeSystemPrompt = skin.manifest.persona.system_prompt;
    bubble.setOffset(...skin.manifest.anchors.bubble_offset);
    chat.setOffset(...skin.manifest.anchors.chat_offset);
    configDrawer.setActiveSkin(skin.manifest.id);
    configDrawer.setSkinMetrics(
      skin.manifest.id,
      skin.manifest.frame_width,
      skin.manifest.frame_height,
    );

    if (skin.theme_css) {
      if (!themeStyleEl) {
        themeStyleEl = document.createElement("style");
        document.head.appendChild(themeStyleEl);
      }
      themeStyleEl.textContent = skin.theme_css;
    }
    await animator.loadSkin(skin);
    animator.setScale(skinScales[skin.manifest.id] ?? 1.0);
    if (preservePos) {
      animator.setBottomCenter(prevAnchor[0], prevAnchor[1]);
    }
  };

  const chat = new ChatDrawer(chatEl, {
    onSend: async (prompt): Promise<ChatReply> => {
      animator.setState("thinking");
      try {
        const reply = await invoke<ChatReply>("chat_send", {
          prompt,
          systemPrompt: activeSystemPrompt || null,
        });
        if (reply.used_mcp_tools) {
          animator.setState("casting", "fixed");
        } else {
          animator.setState("fixed");
        }
        return reply;
      } catch (err) {
        animator.setState("idle");
        throw err;
      }
    },
    onRefreshStatus: async (): Promise<SidecarStatus> => {
      return invoke<SidecarStatus>("sidecar_status");
    },
    onToggleConfig: async () => {
      await configDrawer.toggle();
      reanchorPanels();
    },
    onQuitApp: async () => {
      await invoke("quit_app");
    },
    onToggleContext: async (enabled: boolean) => {
      await invoke("set_chat_context", { enabled });
    },
    onClearHistory: async () => {
      await invoke("clear_chat_history");
    },
    onDeleteMessage: async (role: "user" | "gremlin", content: string) => {
      await invoke("delete_chat_message", { role, content });
    },
    onRadioControl: async (action: string, value?: string) => {
      try {
        const st = await invoke<RadioPlayerState>("radio_control", {
          action,
          value: value ?? null,
        });
        chat.setRadioState(st);
      } catch (err) {
        bubble.showAlert("Radio Action Failed", String(err));
        reanchorPanels();
      }
    },
    onSpeak: speakText,
    onStopSpeak: stopStreamingAudio,
    shouldAutoSpeak: () => ttsAutoSpeak,
    onLayoutChange: () => {
      reanchorPanels();
    },
    onPositionCommit: (x, y) => {
      persistPanelPos("chat", x, y);
    },
  });

  const configDrawer = new ConfigDrawer(configEl, {
    onListSkins: async () => invoke<string[]>("list_skins"),
    onGetSkinPreview: async (skinId: string) => invoke<SkinPreview>("get_skin_preview", { skinId }),
    onSelectSkin: async (skinId: string) => {
      try {
        const skin = await invoke<LoadedSkin>("reload_skin", { skinId });
        await applyLoadedSkin(skin, true);
        const [ox, oy] = animator.getOrigin();
        void invoke("save_mascot_position", { x: Math.round(ox), y: Math.round(oy) }).catch(() => {});
        const ttsStatus = await invoke<TtsStatus>("get_tts_status");
        ttsAutoSpeak = ttsStatus.auto_speak;
        configDrawer.setTtsStatus(ttsStatus);
        chat.setTtsStatus(ttsStatus);
        syncHitRegions();
      } catch (err) {
        bubble.showAlert("Skin Load Failed", String(err));
        if (currentSkinId) {
          configDrawer.setActiveSkin(currentSkinId);
        }
        reanchorPanels();
      }
    },
    onSetSkinScale: async (skinId: string, scale: number, persist: boolean) => {
      skinScales[skinId] = scale;
      animator.setScale(scale);
      if (persist) {
        try {
          skinScales = await invoke<Record<string, number>>("save_skin_scale", {
            skinId,
            scale,
          });
          configDrawer.setSkinScalesMap(skinScales);
          const [ox, oy] = animator.getOrigin();
          void invoke("save_mascot_position", { x: Math.round(ox), y: Math.round(oy) }).catch(() => {});
        } catch (err) {
          bubble.showAlert("Save Skin Scale Failed", String(err));
          reanchorPanels();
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
      bubble.setAutoHideSeconds(saved);
    },
    onSetAllowWeb: async (allow: boolean) => {
      await invoke("set_allow_web", { allow });
    },
    onGetMcpOverview: async () => invoke<McpOverview>("get_mcp_overview"),
    onSaveMcpSettings: async (
      enabled: boolean,
      allowWeb: boolean,
      disabledServers: string[],
      disabledTools: string[],
    ) =>
      invoke<McpOverview>("save_mcp_settings", {
        enabled,
        allowWeb,
        disabledServers,
        disabledTools,
      }),
    onAddMcpServer: async (name: string, command: string, args: string[]) =>
      invoke<McpOverview>("add_mcp_server", { name, command, args }),
    onRemoveMcpServer: async (name: string) =>
      invoke<McpOverview>("remove_mcp_server", { name }),
    onSetStateFps: async (stateName: string, fps: number) => {
      animator.setSingleStateFps(stateName, fps);
      animator.setState(stateName as never, stateName === "idle" ? undefined : ("idle" as never));
      await invoke("save_state_fps", { stateName, fps });
    },
    onSaveThemeColor: async (settings: ThemeColorSettings, persist: boolean) => {
      themeColor = { ...settings };
      applyThemeColorMode();
      if (persist) {
        try {
          themeColor = await invoke<ThemeColorSettings>("save_theme_color", {
            hueCycle: themeColor.hue_cycle,
            customEnabled: themeColor.custom_enabled,
            hue: Math.round(themeColor.hue),
            saturation: Math.round(themeColor.saturation),
            value: Math.round(themeColor.value),
            cycleSeconds: Math.round(themeColor.cycle_seconds),
          });
          configDrawer.setThemeColor(themeColor);
        } catch (err) {
          bubble.showAlert("Save Theme Color Failed", String(err));
          reanchorPanels();
        }
      }
    },
    onSaveLlmSettings: async (
      provider: string,
      baseUrl: string,
      model: string,
      apiKey: string,
      activeBackend?: string,
      temperature?: number,
      topK?: number,
      topP?: number,
      maxTokens?: number,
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
        },
      });
      await chat.refreshStatus();
      return updated;
    },
    onListRemoteModels: async (
      provider: string,
      baseUrl: string,
      apiKey: string,
      freeOnly: boolean,
      chatOnly: boolean,
    ) =>
      invoke<RemoteModelInfo[]>("list_remote_models", {
        provider,
        baseUrl,
        apiKey,
        freeOnly,
        chatOnly,
      }),
    onSelectOrDownloadModel: async (profileKey: string) => {
      const updated = await invoke<LlmSettings>("select_or_download_model", {
        profileKey,
      });
      await chat.refreshStatus();
      return updated;
    },
    onInstallBackend: async (backendName: string) => {
      const updated = await invoke<LlmSettings>("install_llama_backend", {
        backendName,
      });
      await chat.refreshStatus();
      return updated;
    },
    onListModelProfiles: async () => {
      return invoke<ModelProfileStatus[]>("list_model_profiles");
    },
    onSaveTtsSettings: async (
      enabled: boolean,
      autoSpeak: boolean,
      voice: string,
      speed?: number | null,
      temperature?: number | null,
      samplerDecodeSteps?: number | null,
      noiseClamp?: number | null,
      eosThreshold?: number | null,
      expressiveEnabled?: boolean | null,
      dspProfile?: string | null,
      quant?: string | null,
      quantizeMimi?: boolean | null,
      randomizeSeed?: boolean | null,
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
      if (next.enabled && !next.loaded) {
        void warmupTtsInBackground(next);
      }
      return next;
    },
    onWarmupTts: async () => invoke<TtsStatus>("tts_warmup"),
    onTestSpeak: speakText,
    onQuickInspect: async () => {
      const report = await invoke<LexicalReport>("inspect_text", {
        text: "I recieve teh message.",
      });
      if (report.issues.length > 0 || report.dict_entry) {
        bubble.showReport(report);
        animator.setState("sniff", "smug");
        reanchorPanels();
      }
    },
    onShowLogs: async () => {
      await chat.open();
      const logs = await invoke<ToolCallRecord[]>("get_tool_call_logs", { limit: 15 });
      if (logs.length === 0) {
        chat.appendSystemNotice("No MCP tool calls logged yet (.word-gremlin/mcp_tool_calls.log).");
      } else {
        const summary = logs
          .slice(-8)
          .map(
            (r) =>
              `[${r.source}] ${r.tool_name}(${JSON.stringify(r.arguments)}) • ${r.elapsed_ms}ms • ${r.ok ? "OK" : "ERR"}`,
          )
          .join("\n");
        chat.appendSystemNotice(`Recent MCP Tool Calls:\n${summary}`);
      }
      reanchorPanels();
    },
    onSaveRadioSettings: async (enabled, username, password, defaultStation, autostart, squelchOnSpeak) => {
      const updated = await invoke<RadioSettings>("save_radio_settings", {
        enabled,
        username,
        password,
        defaultStation,
        autostart,
        squelchOnSpeak,
      });
      radioSquelchEnabled = updated.squelch_on_speak ?? true;
      try {
        configDrawer.setMcpOverview(await invoke<McpOverview>("get_mcp_overview"));
      } catch {}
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
    onStopSidecar: async () => {
      await invoke("sidecar_stop");
      animator.setState("idle");
      await chat.refreshStatus();
    },
    onQuitApp: async () => {
      await invoke("quit_app");
    },
    onLayoutChange: () => {
      reanchorPanels();
    },
    onPositionCommit: (x, y) => {
      persistPanelPos("config", x, y);
    },
  });

  speakStateListeners.add((id) => {
    chat.setActiveSpeakId(id);
    bubble.setActiveSpeakId(id);
    configDrawer.setActiveSpeakId(id);
  });

  canvas.addEventListener("contextmenu", (ev: MouseEvent) => {
    ev.preventDefault();
    void chat.toggle().then(reanchorPanels);
  });

  animator.setCallbacks(
    () => {
      syncHitRegions();
    },
    () => {
      void chat.toggle().then(reanchorPanels);
    },
    (dragging: boolean) => {
      syncHitRegions();
      if (!dragging) {
        const [ox, oy] = animator.getOrigin();
        void invoke("save_mascot_position", {
          x: Math.round(ox),
          y: Math.round(oy),
        }).catch(() => {});
      }
    },
  );

  const observer = new MutationObserver(() => syncHitRegions());
  observer.observe(bubbleEl, { attributes: true, attributeFilter: ["class"] });
  observer.observe(chatEl, { attributes: true, attributeFilter: ["class"] });
  observer.observe(configEl, { attributes: true, attributeFilter: ["class"] });
  const resizeObserver = new ResizeObserver(() => syncHitRegions());
  resizeObserver.observe(bubbleEl);
  resizeObserver.observe(chatEl);
  resizeObserver.observe(configEl);
  window.addEventListener("resize", () => reanchorPanels());

  // Load active skin & persisted settings from Rust backend
  try {
    skinScales = await invoke<Record<string, number>>("get_skin_scales");
    configDrawer.setSkinScalesMap(skinScales);

    const skin = await invoke<LoadedSkin>("get_active_skin");
    await applyLoadedSkin(skin, false);
    await configDrawer.refreshSkins();
    configDrawer.setActiveSkin(skin.manifest.id);

    const savedPos = await invoke<{ x: number; y: number } | null>("get_mascot_position");
    if (savedPos) {
      animator.setOrigin(savedPos.x, savedPos.y);
    } else {
      animator.setBottomCenter(Math.round(window.innerWidth / 2), window.innerHeight - 16);
    }

    const savedPanels = await invoke<Record<string, { x: number; y: number }>>("get_panel_positions");
    if (savedPanels.chat) {
      chat.setPosition(savedPanels.chat.x, savedPanels.chat.y);
    }
    if (savedPanels.bubble) {
      bubble.setPosition(savedPanels.bubble.x, savedPanels.bubble.y);
    }
    if (savedPanels.config) {
      configDrawer.setPosition(savedPanels.config.x, savedPanels.config.y);
    }

    const savedFps = await invoke<Record<string, number>>("get_state_fps");
    animator.setStateFps(savedFps);
    configDrawer.setStateFpsMap(savedFps);

    configDrawer.setClipboardWatch(await invoke<boolean>("get_clipboard_watch"));
    configDrawer.setAutoPaste(await invoke<boolean>("get_auto_paste"));
    const autoHideSecs = await invoke<number>("get_bubble_auto_hide");
    bubble.setAutoHideSeconds(autoHideSecs);
    configDrawer.setBubbleAutoHide(autoHideSecs);
    configDrawer.setAllowWeb(await invoke<boolean>("get_allow_web"));
    try {
      configDrawer.setMcpOverview(await invoke<McpOverview>("get_mcp_overview"));
    } catch {
      // MCP tools inspection may be unavailable until binary is built
    }
    configDrawer.setLlmSettings(await invoke<LlmSettings>("get_llm_settings"));
    configDrawer.setModelProfiles(await invoke<ModelProfileStatus[]>("list_model_profiles"));
    const ttsStatus = await invoke<TtsStatus>("get_tts_status");
    ttsAutoSpeak = ttsStatus.auto_speak;
    configDrawer.setTtsStatus(ttsStatus);
    chat.setTtsStatus(ttsStatus);
    if (ttsStatus.enabled && !ttsStatus.loaded) {
      void warmupTtsInBackground(ttsStatus);
    }

    try {
      const radioCfg = await invoke<RadioSettings>("get_radio_settings");
      radioSquelchEnabled = radioCfg.squelch_on_speak ?? true;
      configDrawer.setRadioSettings(radioCfg);
    } catch {}
    try {
      chat.setRadioState(await invoke<RadioPlayerState>("get_radio_state"), false);
    } catch {}
    try {
      const weatherCfg = await invoke<WeatherSettings>("get_weather_settings");
      configDrawer.setWeatherSettings(weatherCfg);
    } catch {}

    themeColor = await invoke<ThemeColorSettings>("get_theme_color");
    configDrawer.setThemeColor(themeColor);
    applyThemeColorMode();

    reanchorPanels();
  } catch (err) {
    bubble.showAlert("Skin Load Failed", String(err));
    reanchorPanels();
  }

  try {
    const startupAlert = await invoke<string | null>("get_startup_alert");
    if (startupAlert) {
      bubble.showAlert("Startup Preflight Failed", startupAlert);
      reanchorPanels();
    }
  } catch (err) {
    bubble.showAlert("Backend IPC Error", String(err));
    reanchorPanels();
  }

  await listen<string>("gremlin://startup-alert", (ev) => {
    bubble.showAlert("Startup Alert", ev.payload);
    reanchorPanels();
  });

  await listen<{ report: LexicalReport }>("gremlin://lexical-finding", (ev) => {
    bubble.showReport(ev.payload.report);
    animator.setState("sniff", "smug");
    reanchorPanels();
  });

  const ensureOverlayVisible = () => {
    if (mascotHidden) {
      mascotHidden = false;
      animator.setPaused(false);
      if (overlayRoot) {
        overlayRoot.classList.remove("hidden");
      }
    }
  };

  await listen<void>("gremlin://toggle-chat", async () => {
    if (mascotHidden) {
      ensureOverlayVisible();
      if (!chat.isVisible()) {
        await chat.toggle();
      }
      reanchorPanels();
      return;
    }
    await chat.toggle();
    reanchorPanels();
  });

  await listen<void>("gremlin://open-settings", async () => {
    ensureOverlayVisible();
    reanchorPanels();
    try {
      await configDrawer.open();
    } finally {
      reanchorPanels();
    }
  });

  await listen<boolean>("gremlin://clipboard-watch-changed", (ev) => {
    configDrawer.setClipboardWatch(ev.payload);
  });

  await listen<void>("gremlin://quick-accept", () => {
    void bubble.acceptCurrentFix().then((accepted) => {
      if (accepted) {
        reanchorPanels();
      }
    });
  });

  await listen<ModelDownloadProgress>("gremlin://model-download-progress", (ev) => {
    configDrawer.updateDownloadProgress(ev.payload);
  });

  await listen<TtsDownloadProgress>("gremlin://tts-download-progress", (ev) => {
    configDrawer.updateTtsDownloadProgress(ev.payload);
  });

  await listen<RadioPlayerState>("gremlin://radio-state", (ev) => {
    chat.setRadioState(ev.payload);
  });

  await listen<ExternalBadge[]>("gremlin://badges-updated", (ev) => {
    chat.setExternalBadges(ev.payload);
  });
  void invoke<ExternalBadge[]>("get_external_badges")
    .then((badges) => chat.setExternalBadges(badges))
    .catch(() => {});

  await listen<void>("gremlin://toggle-hide", () => {
    mascotHidden = !mascotHidden;
    animator.setPaused(mascotHidden);
    if (overlayRoot) {
      overlayRoot.classList.toggle("hidden", mascotHidden);
    }
    syncHitRegions();
  });
}

void bootstrap();
