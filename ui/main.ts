import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import "./workbench/workbench.css";
import { SpriteAnimator } from "./animator";
import { DiffBubble } from "./bubble";
import { fireAndLog, logIpcError } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import {
  applyThemeColorVars,
  applyWindowEffects,
  clearThemeColorVars,
  glowHueToHex,
} from "./theme_color";
import type {
  HitRect,
  LexicalReport,
  LoadedSkin,
  MainEvent,
  PanelsAction,
  RadioSettings,
  ThemeColorSettings,
  TtsStatus,
} from "./types";
import { attachResizeHandles } from "./windowing/resize_controller";
import { type Rect, solveSnap } from "./windowing/snap_solver";

const emitToPanels = (ev: MainEvent): void => {
  void emit("gremlin://main-event", ev).catch((err) => logIpcError(`emit(${ev.type})`, err));
};

function decodeBase64ToArrayBuffer(b64: string): ArrayBuffer {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    bytes[i] = bin.charCodeAt(i);
  }
  return bytes.buffer;
}

async function bootstrap(): Promise<void> {
  const canvas = document.getElementById("gremlin-canvas") as HTMLCanvasElement | null;
  const bubbleEl = document.getElementById("diff-bubble");
  if (!canvas || !bubbleEl) {
    return;
  }

  const animator = new SpriteAnimator(canvas);
  const overlayRoot = document.getElementById("overlay-root");
  let mascotHidden = false;
  let skinScales: Record<string, number> = {};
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
  let radioSquelchEnabled = true;
  let squelchedByTts = false;
  let audioCtx: AudioContext | null = null;
  let speakGeneration = 0;
  let ttsSlowRenderMode = false;
  let nextStartTime = 0;
  let activeSpeakId: string | null = null;
  let cancelPendingStreamWait: (() => void) | null = null;
  const activeSources = new Set<AudioBufferSourceNode>();

  const setActiveSpeakId = (id: string | null): void => {
    activeSpeakId = id;
    bubble.setActiveSpeakId(id);
    emitToPanels({ type: "speak-state", id });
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

  const squelchRadioForSpeak = () => {
    if (!radioSquelchEnabled || squelchedByTts) {
      return;
    }
    squelchedByTts = true;
    emitToPanels({ type: "radio-squelch", squelched: true });
  };

  const unsquelchRadioAfterSpeak = () => {
    if (!squelchedByTts) {
      return;
    }
    squelchedByTts = false;
    emitToPanels({ type: "radio-squelch", squelched: false });
  };

  const stopStreamingAudio = () => {
    speakGeneration += 1;
    cancelPendingStreamWait?.();
    cancelPendingStreamWait = null;
    for (const src of activeSources) {
      try {
        src.stop();
      } catch {
        // Ignore already-stopped source nodes.
      }
    }
    activeSources.clear();
    nextStartTime = 0;
    setActiveSpeakId(null);
    unsquelchRadioAfterSpeak();
    void invoke("tts_stop").catch((err) => logIpcError("tts_stop", err));
  };

  const createStreamDoneWaiter = (): { promise: Promise<void>; finish: () => void } => {
    let resolveWait: (() => void) | null = null;
    const promise = new Promise<void>((resolve) => {
      resolveWait = resolve;
    });
    const finish = () => {
      if (!resolveWait) {
        return;
      }
      const fn = resolveWait;
      resolveWait = null;
      fn();
    };
    return { promise, finish };
  };

  const waitForStreamDone = async (
    doneReceived: Promise<void>,
    finishDoneWait: () => void,
  ): Promise<void> => {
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
  };

  const shouldBufferChunk = (seq: number, durationSecs: number, streamStartMs: number): boolean => {
    if (seq !== 0 || durationSecs <= 0.05) {
      return false;
    }
    const renderSecs = (performance.now() - streamStartMs) / 1000;
    return renderSecs / durationSecs >= 0.95;
  };

  const updateSlowRenderMode = (
    doneSnapshot: Extract<TtsStreamEvent, { event: "done" }> | null,
  ): void => {
    if (!doneSnapshot || doneSnapshot.cancelled || doneSnapshot.total_audio_secs <= 0.1) {
      return;
    }
    const overallRtf = doneSnapshot.elapsed_ms / 1000 / doneSnapshot.total_audio_secs;
    ttsSlowRenderMode = overallRtf >= 0.95;
  };

  const createBufferScheduler = (
    ctx: AudioContext,
    gen: number,
    isStreamFinished: () => boolean,
  ): ((audioBuffer: AudioBuffer) => void) => {
    return (audioBuffer: AudioBuffer) => {
      const src = ctx.createBufferSource();
      src.buffer = audioBuffer;
      src.connect(ctx.destination);
      const startAt = Math.max(ctx.currentTime + 0.015, nextStartTime);
      nextStartTime = startAt + audioBuffer.duration;
      activeSources.add(src);
      src.onended = () => {
        activeSources.delete(src);
        if (gen === speakGeneration && isStreamFinished() && activeSources.size === 0) {
          setActiveSpeakId(null);
          unsquelchRadioAfterSpeak();
        }
      };
      src.start(startAt);
    };
  };

  const finalizeStreamPlayback = (
    ctx: AudioContext,
    gen: number,
    doneSnapshot: Extract<TtsStreamEvent, { event: "done" }> | null,
    deferredBuffers: AudioBuffer[],
    scheduleBuffer: (audioBuffer: AudioBuffer) => void,
  ): void => {
    updateSlowRenderMode(doneSnapshot);
    if (gen === speakGeneration && deferredBuffers.length > 0 && doneSnapshot?.cancelled !== true) {
      nextStartTime = ctx.currentTime + 0.015;
      for (const buf of deferredBuffers) {
        scheduleBuffer(buf);
      }
    }
  };

  const createTtsChunkDecoder = (options: {
    ctx: AudioContext;
    gen: number;
    streamStartMs: number;
    initialBuffering: boolean;
    deferredBuffers: AudioBuffer[];
    scheduleBuffer: (audioBuffer: AudioBuffer) => void;
  }): ((wavB64: string, seq: number) => Promise<void>) => {
    let bufferingUntilDone = options.initialBuffering;
    return async (wavB64: string, seq: number): Promise<void> => {
      if (options.gen !== speakGeneration) {
        return;
      }
      const buf = decodeBase64ToArrayBuffer(wavB64);
      const audioBuffer = await options.ctx.decodeAudioData(buf);
      if (options.gen !== speakGeneration) {
        return;
      }
      if (shouldBufferChunk(seq, audioBuffer.duration, options.streamStartMs)) {
        bufferingUntilDone = true;
      }
      if (bufferingUntilDone) {
        options.deferredBuffers.push(audioBuffer);
      } else {
        options.scheduleBuffer(audioBuffer);
      }
    };
  };

  const runTtsStream = async (ctx: AudioContext, clean: string, gen: number): Promise<void> => {
    const { Channel } = await import("@tauri-apps/api/core");
    const onEvent = new Channel<TtsStreamEvent>();
    let decodeChain = Promise.resolve();
    let streamFinished = false;
    const doneState: { event: Extract<TtsStreamEvent, { event: "done" }> | null } = { event: null };
    const doneWaiter = createStreamDoneWaiter();
    cancelPendingStreamWait = doneWaiter.finish;
    const streamStartMs = performance.now();
    const deferredBuffers: AudioBuffer[] = [];

    const scheduleBuffer = createBufferScheduler(ctx, gen, () => streamFinished);
    const decodeChunk = createTtsChunkDecoder({
      ctx,
      gen,
      streamStartMs,
      initialBuffering: ttsSlowRenderMode,
      deferredBuffers,
      scheduleBuffer,
    });

    onEvent.onmessage = (msg) => {
      if (gen !== speakGeneration) {
        return;
      }
      if (msg.event === "done") {
        doneState.event = msg;
        doneWaiter.finish();
        return;
      }
      const wavB64 = msg.wav_base64;
      const seq = msg.seq;
      decodeChain = decodeChain.then(() => decodeChunk(wavB64, seq));
    };

    await invoke("tts_speak_stream", { text: clean, onEvent });
    if (gen === speakGeneration) {
      await waitForStreamDone(doneWaiter.promise, doneWaiter.finish);
    }
    await decodeChain;
    finalizeStreamPlayback(ctx, gen, doneState.event, deferredBuffers, scheduleBuffer);
    streamFinished = true;
    if (gen === speakGeneration) {
      if (activeSources.size === 0) {
        setActiveSpeakId(null);
        unsquelchRadioAfterSpeak();
      }
      const refreshed = await invoke<TtsStatus>("get_tts_status");
      emitToPanels({ type: "tts-status", status: refreshed });
    }
  };

  const speakText = async (text: string, sourceId?: string): Promise<void> => {
    const clean = text.trim();
    if (clean === "") {
      return;
    }
    if (sourceId !== undefined && sourceId !== "" && activeSpeakId === sourceId) {
      stopStreamingAudio();
      return;
    }
    stopStreamingAudio();
    const gen = speakGeneration;
    setActiveSpeakId(sourceId ?? "__global__");
    squelchRadioForSpeak();
    try {
      const ctx = await ensureAudioContext();
      if (gen !== speakGeneration) {
        return;
      }
      await runTtsStream(ctx, clean, gen);
    } catch (err) {
      if (gen === speakGeneration) {
        setActiveSpeakId(null);
        unsquelchRadioAfterSpeak();
        bubble.showAlert("TTS Speak Failed", String(err));
        reanchorBubble();
      }
    }
  };

  let hitSyncRaf: number | null = null;
  let lastHitSignature = "";
  let wasDragging = false;

  let bubbleResize: { dispose: () => void; isResizing: () => boolean } | null = null;

  const collectMainHitRects = (): HitRect[] => {
    const rects: HitRect[] = [animator.getBounds()];
    if (!bubbleEl.classList.contains("hidden")) {
      const r = bubbleEl.getBoundingClientRect();
      rects.push({
        x: r.left - 6,
        y: r.top - 6,
        width: r.width + 12,
        height: r.height + 12,
      });
    }
    return rects;
  };

  const flushHitRegions = () => {
    if (mascotHidden) {
      if (lastHitSignature === "hidden") {
        return;
      }
      lastHitSignature = "hidden";
      void invoke("update_hit_region", { rects: [], dragging: false }).catch((err) =>
        logIpcError("update_hit_region(hidden)", err),
      );
      return;
    }

    const anyDragging =
      animator.isDragging() || bubble.isDragging() || (bubbleResize?.isResizing() ?? false);
    if (anyDragging && wasDragging) {
      return;
    }
    wasDragging = anyDragging;

    const rects = collectMainHitRects();
    const sig = `${anyDragging ? 1 : 0}|${rects
      .map(
        (r) =>
          `${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)},${Math.round(r.height)}`,
      )
      .join(";")}`;
    if (sig === lastHitSignature) {
      return;
    }
    lastHitSignature = sig;
    void invoke("update_hit_region", { rects, dragging: anyDragging }).catch((err) =>
      logIpcError("update_hit_region", err),
    );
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
    if (glowCycleTimer !== null) {
      window.clearInterval(glowCycleTimer);
      glowCycleTimer = null;
    }
  };

  const applyWindowGlowAndTransparency = () => {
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
        if (mascotHidden || bubbleEl.classList.contains("hidden")) {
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
      hueCycleTimer = window.setInterval(() => {
        if (mascotHidden || bubbleEl.classList.contains("hidden")) {
          return;
        }
        liveCycleHue = (liveCycleHue + hueStep) % 360;
        applyThemeColorVars(liveCycleHue, themeColor.saturation, themeColor.value);
      }, stepMs);
    } else if (themeColor.custom_enabled) {
      applyThemeColorVars(themeColor.hue, themeColor.saturation, themeColor.value);
    } else {
      clearThemeColorVars();
    }
    applyWindowGlowAndTransparency();
  };

  const reanchorBubble = () => {
    const [ox, oy] = animator.getOrigin();
    bubble.anchorTo(ox, oy, null);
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
      void invoke("save_panel_position", {
        panelId: "bubble",
        x: Math.round(x),
        y: Math.round(y),
      }).catch((err) => logIpcError("save_panel_position(bubble)", err));
    },
  });

  let themeStyleEl: HTMLStyleElement | null = null;
  const applyLoadedSkin = async (
    skin: LoadedSkin,
    preservePos: boolean,
    scaleOverride?: number,
  ) => {
    const prevAnchor = animator.getBottomCenter();
    bubble.setOffset(...skin.manifest.anchors.bubble_offset);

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

    const scale = scaleOverride ?? skinScales[skin.manifest.id] ?? 1.0;
    skinScales[skin.manifest.id] = scale;
    canvas.style.visibility = "hidden";
    try {
      await animator.loadSkin(skin);
      animator.setScale(scale);
      if (preservePos) {
        animator.setBottomCenter(prevAnchor[0], prevAnchor[1]);
      }
      reanchorBubble();
    } finally {
      canvas.style.visibility = "";
    }
  };

  canvas.addEventListener("contextmenu", (ev: MouseEvent) => {
    ev.preventDefault();
    emitToPanels({ type: "mascot-toggle-chat" });
  });

  animator.setCallbacks(
    () => {
      syncHitRegions();
    },
    () => {
      emitToPanels({ type: "mascot-toggle-chat" });
    },
    (dragging: boolean) => {
      syncHitRegions();
      if (!dragging) {
        const [ox, oy] = animator.getOrigin();
        emitToPanels({ type: "mascot-origin", x: Math.round(ox), y: Math.round(oy) });
        void invoke("save_mascot_position", {
          x: Math.round(ox),
          y: Math.round(oy),
        }).catch((err) => logIpcError("save_mascot_position", err));
      }
    },
  );

  const bag = new DisposableBag();
  bag.add(() => animator.dispose());
  bag.add(() => bubble.dispose());
  const observer = new MutationObserver(() => syncHitRegions());
  observer.observe(bubbleEl, { attributes: true, attributeFilter: ["class"] });
  bag.add(() => observer.disconnect());
  const resizeObserver = new ResizeObserver(() => syncHitRegions());
  resizeObserver.observe(bubbleEl);
  bag.add(() => resizeObserver.disconnect());
  bag.add(() => stopHueCycle());
  bag.listen(window, "resize", () => reanchorBubble());
  window.addEventListener("beforeunload", () => bag.dispose(), { once: true });

  const getDynamicBounds = () => ({
    minW: 260,
    minH: 140,
    maxW: Math.max(260, Math.floor(window.innerWidth * 0.9)),
    maxH: Math.max(140, Math.floor(window.innerHeight * 0.85)),
  });
  const attachedBubbleResize = attachResizeHandles(bubbleEl, {
    bounds: getDynamicBounds(),
    getBounds: getDynamicBounds,
    getRect: () => {
      const r = bubbleEl.getBoundingClientRect();
      const x = Number.parseFloat(bubbleEl.style.left);
      const y = Number.parseFloat(bubbleEl.style.top);
      return {
        x: Number.isFinite(x) ? x : r.left,
        y: Number.isFinite(y) ? y : r.top,
        w: r.width,
        h: r.height,
      };
    },
    onResizeStart: () => {
      syncHitRegions();
    },
    onResize: (nextRect: Rect) => {
      bubbleEl.style.left = `${Math.round(nextRect.x)}px`;
      bubbleEl.style.top = `${Math.round(nextRect.y)}px`;
      bubbleEl.style.width = `${Math.round(nextRect.w)}px`;
      bubbleEl.style.height = `${Math.round(nextRect.h)}px`;
      syncHitRegions();
    },
    onResizeEnd: (finalRect: Rect) => {
      const snapped = solveSnap(finalRect, []);
      bubbleEl.style.left = `${Math.round(snapped.x)}px`;
      bubbleEl.style.top = `${Math.round(snapped.y)}px`;
      bubble.setPosition(snapped.x, snapped.y);
      void invoke("save_panel_position", {
        panelId: "bubble",
        x: Math.round(snapped.x),
        y: Math.round(snapped.y),
      }).catch((err) => logIpcError("save_panel_position(bubble-resize)", err));
      syncHitRegions();
    },
  });
  bubbleResize = attachedBubbleResize;
  bag.add(() => attachedBubbleResize.dispose());

  try {
    const [
      loadedScales,
      skin,
      savedPos,
      savedPanels,
      savedFps,
      autoHideSecs,
      radioCfg,
      loadedThemeColor,
    ] = await Promise.all([
      invoke<Record<string, number>>("get_skin_scales"),
      invoke<LoadedSkin>("get_active_skin"),
      invoke<{ x: number; y: number } | null>("get_mascot_position"),
      invoke<Record<string, { x: number; y: number }>>("get_panel_positions"),
      invoke<Record<string, number>>("get_state_fps"),
      invoke<number>("get_bubble_auto_hide"),
      invoke<RadioSettings>("get_radio_settings").catch(() => null),
      invoke<ThemeColorSettings>("get_theme_color"),
    ]);

    skinScales = loadedScales;
    await applyLoadedSkin(skin, false);

    if (savedPos) {
      animator.setOrigin(savedPos.x, savedPos.y);
    } else {
      animator.setBottomCenter(Math.round(window.innerWidth / 2), window.innerHeight - 16);
    }

    if (savedPanels.bubble) {
      bubble.setPosition(savedPanels.bubble.x, savedPanels.bubble.y);
    }

    animator.setStateFps(savedFps);
    bubble.setAutoHideSeconds(autoHideSecs);
    if (radioCfg) {
      radioSquelchEnabled = radioCfg.squelch_on_speak ?? true;
    }
    themeColor = loadedThemeColor;
    applyThemeColorMode();

    reanchorBubble();
    const splashEl = document.getElementById("startup-splash");
    if (splashEl) {
      splashEl.classList.add("fade-out");
      window.setTimeout(() => splashEl.remove(), 200);
    }
  } catch (err) {
    document.getElementById("startup-splash")?.remove();
    bubble.showAlert("Skin Load Failed", String(err), {
      fatal: true,
      onAcknowledge: () => fireAndLog(invoke("quit_app"), "quit_app"),
    });
    reanchorBubble();
  }

  try {
    const startupAlert = await invoke<string | null>("get_startup_alert");
    if (startupAlert !== null && startupAlert !== undefined && startupAlert !== "") {
      bubble.showAlert("Startup Preflight Failed", startupAlert, {
        fatal: true,
        onAcknowledge: () => fireAndLog(invoke("quit_app"), "quit_app"),
      });
      reanchorBubble();
    }
  } catch (err) {
    bubble.showAlert("Backend IPC Error", String(err), {
      fatal: true,
      onAcknowledge: () => fireAndLog(invoke("quit_app"), "quit_app"),
    });
    reanchorBubble();
  }

  const handlePanelsAction = async (act: PanelsAction): Promise<void> => {
    switch (act.type) {
      case "animator-state":
        animator.setState(act.state, act.nextState);
        break;
      case "animator-demo":
        animator.playDemo(act.state, act.loops);
        break;
      case "apply-skin":
        await applyLoadedSkin(act.skin, act.preservePos, act.scale);
        break;
      case "skin-scale":
        animator.setScale(act.scale);
        break;
      case "state-fps":
        animator.setStateFps(act.map);
        break;
      case "bubble-auto-hide":
        bubble.setAutoHideSeconds(act.seconds);
        break;
      case "quick-inspect":
        bubble.showReport(act.report);
        animator.setState("sniff", "smug");
        reanchorBubble();
        break;
      case "speak-text":
        await speakText(act.text, act.sourceId);
        break;
      case "stop-speak":
        stopStreamingAudio();
        break;
      case "theme-color":
        themeColor = act.themeColor;
        applyThemeColorMode();
        break;
      case "radio-squelch":
        radioSquelchEnabled = act.enabled;
        break;
      case "bubble-alert":
        bubble.showAlert(
          act.title,
          act.message,
          act.level !== undefined ? { level: act.level } : undefined,
        );
        reanchorBubble();
        break;
      case "tts-auto-speak":
      case "tts-status":
        break;
    }
  };

  bag.add(
    await listen<PanelsAction>("gremlin://panels-action", (ev) => {
      fireAndLog(handlePanelsAction(ev.payload), "panels-action");
    }),
  );

  bag.add(
    await listen<string>("gremlin://startup-alert", (ev) => {
      bubble.showAlert("Startup Alert", ev.payload);
      reanchorBubble();
    }),
  );

  bag.add(
    await listen<{ report: LexicalReport }>("gremlin://lexical-finding", (ev) => {
      bubble.showReport(ev.payload.report);
      animator.setState("sniff", "smug");
      reanchorBubble();
    }),
  );

  bag.add(
    await listen<void>("gremlin://quick-accept", () => {
      fireAndLog(
        bubble.acceptCurrentFix().then((accepted) => {
          if (accepted) {
            reanchorBubble();
          }
        }),
        "quick-accept",
      );
    }),
  );

  bag.add(
    await listen<void>("gremlin://toggle-hide", () => {
      mascotHidden = !mascotHidden;
      animator.setPaused(mascotHidden);
      if (overlayRoot) {
        overlayRoot.classList.toggle("hidden", mascotHidden);
      }
      syncHitRegions();
    }),
  );
}

fireAndLog(bootstrap(), "bootstrap");
