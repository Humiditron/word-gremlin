import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { SpriteAnimator, type GremlinState } from "./animator";
import { DiffBubble } from "./bubble";
import { fireAndLog, logIpcError } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import { applyThemeColorVars, clearThemeColorVars } from "./theme_color";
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
import { solveSnap, type Rect } from "./windowing/snap_solver";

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
  };
  let liveCycleHue = 199;
  let hueCycleTimer: number | null = null;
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
    if (!radioSquelchEnabled || squelchedByTts) return;
    squelchedByTts = true;
    emitToPanels({ type: "radio-squelch", squelched: true });
  };

  const unsquelchRadioAfterSpeak = () => {
    if (!squelchedByTts) return;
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

  const speakText = async (text: string, sourceId?: string): Promise<void> => {
    const clean = text.trim();
    if (!clean) return;
    if (sourceId && activeSpeakId === sourceId) {
      stopStreamingAudio();
      return;
    }
    stopStreamingAudio();
    const gen = speakGeneration;
    setActiveSpeakId(sourceId ?? "__global__");
    squelchRadioForSpeak();
    try {
      const ctx = await ensureAudioContext();
      if (gen !== speakGeneration) return;

      const { Channel } = await import("@tauri-apps/api/core");
      const onEvent = new Channel<TtsStreamEvent>();
      let decodeChain = Promise.resolve();
      let streamFinished = false;
      let doneEvent: TtsStreamEvent | null = null;
      let resolveDoneWait: (() => void) | null = null;
      const doneReceived = new Promise<void>((resolve) => {
        resolveDoneWait = resolve;
      });
      const finishDoneWait = () => {
        if (resolveDoneWait) {
          const fn = resolveDoneWait;
          resolveDoneWait = null;
          fn();
        }
      };
      cancelPendingStreamWait = finishDoneWait;
      const streamStartMs = performance.now();
      let bufferingUntilDone = ttsSlowRenderMode;
      const deferredBuffers: AudioBuffer[] = [];

      const scheduleBuffer = (audioBuffer: AudioBuffer) => {
        const src = ctx.createBufferSource();
        src.buffer = audioBuffer;
        src.connect(ctx.destination);
        const startAt = Math.max(ctx.currentTime + 0.015, nextStartTime);
        nextStartTime = startAt + audioBuffer.duration;
        activeSources.add(src);
        src.onended = () => {
          activeSources.delete(src);
          if (gen === speakGeneration && streamFinished && activeSources.size === 0) {
            setActiveSpeakId(null);
            unsquelchRadioAfterSpeak();
          }
        };
        src.start(startAt);
      };

      onEvent.onmessage = (msg) => {
        if (gen !== speakGeneration) return;
        if (msg.event === "done") {
          doneEvent = msg;
          finishDoneWait();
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
        let doneTimeoutId: number | null = null;
        try {
          await Promise.race([
            doneReceived,
            new Promise<void>((resolve) => {
              doneTimeoutId = window.setTimeout(resolve, 1500);
            }),
          ]);
        } finally {
          if (doneTimeoutId !== null) window.clearTimeout(doneTimeoutId);
          if (cancelPendingStreamWait === finishDoneWait) cancelPendingStreamWait = null;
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
        emitToPanels({ type: "tts-status", status: refreshed });
      }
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

  const flushHitRegions = () => {
    if (mascotHidden) {
      if (lastHitSignature === "hidden") return;
      lastHitSignature = "hidden";
      void invoke("update_hit_region", { rects: [], dragging: false }).catch((err) =>
        logIpcError("update_hit_region(hidden)", err),
      );
      return;
    }

    const anyDragging = animator.isDragging() || bubble.isDragging();
    if (anyDragging && wasDragging) return;
    wasDragging = anyDragging;

    const rects: HitRect[] = [animator.getBounds()];
    if (!bubbleEl.classList.contains("hidden")) {
      const r = bubbleEl.getBoundingClientRect();
      rects.push({ x: r.left, y: r.top, width: r.width, height: r.height });
    }
    const sig = `${anyDragging ? 1 : 0}|${rects
      .map((r) => `${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)},${Math.round(r.height)}`)
      .join(";")}`;
    if (sig === lastHitSignature) return;
    lastHitSignature = sig;
    void invoke("update_hit_region", { rects, dragging: anyDragging }).catch((err) =>
      logIpcError("update_hit_region", err),
    );
  };

  const syncHitRegions = () => {
    if (hitSyncRaf !== null) return;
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
      hueCycleTimer = window.setInterval(() => {
        if (mascotHidden || bubbleEl.classList.contains("hidden")) return;
        liveCycleHue = (liveCycleHue + hueStep) % 360;
        applyThemeColorVars(liveCycleHue, themeColor.saturation, themeColor.value);
      }, stepMs);
    } else if (themeColor.custom_enabled) {
      applyThemeColorVars(themeColor.hue, themeColor.saturation, themeColor.value);
    } else {
      clearThemeColorVars();
    }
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
  const applyLoadedSkin = async (skin: LoadedSkin, preservePos: boolean, scaleOverride?: number) => {
    const prevAnchor = animator.getBottomCenter();
    bubble.setOffset(...skin.manifest.anchors.bubble_offset);

    if (skin.theme_css) {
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
  const bubbleResize = attachResizeHandles(bubbleEl, {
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
  bag.add(() => bubbleResize.dispose());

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
    if (radioCfg) radioSquelchEnabled = radioCfg.squelch_on_speak ?? true;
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
    if (startupAlert) {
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

  bag.add(
    await listen<PanelsAction>("gremlin://panels-action", async (ev) => {
      const act = ev.payload;
      if (act.type === "animator-state") {
        animator.setState(act.state, act.nextState);
      } else if (act.type === "apply-skin") {
        await applyLoadedSkin(act.skin, act.preservePos, act.scale);
      } else if (act.type === "skin-scale") {
        animator.setScale(act.scale);
      } else if (act.type === "state-fps") {
        animator.setStateFps(act.map);
      } else if (act.type === "bubble-auto-hide") {
        bubble.setAutoHideSeconds(act.seconds);
      } else if (act.type === "quick-inspect") {
        bubble.showReport(act.report);
        animator.setState("sniff", "smug");
        reanchorBubble();
      } else if (act.type === "speak-text") {
        await speakText(act.text, act.sourceId);
      } else if (act.type === "stop-speak") {
        stopStreamingAudio();
      } else if (act.type === "theme-color") {
        themeColor = act.themeColor;
        applyThemeColorMode();
      } else if (act.type === "radio-squelch") {
        radioSquelchEnabled = act.enabled;
      } else if (act.type === "bubble-alert") {
        bubble.showAlert(act.title, act.message, { level: act.level });
        reanchorBubble();
      }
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
          if (accepted) reanchorBubble();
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
