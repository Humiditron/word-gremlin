/*
######################################################
||                                                  ||
||  File:       main.ts                             ||
||  Abstract:   Mascot window & TTS entry point.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { Channel, invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import "./workbench/workbench.css";
import { SpriteAnimator } from "./animator";
import { DiffBubble } from "./bubble";
import { createDefaultThemeColorSettings } from "./default_config";
import { fireAndLog, logIpcError, optionalIpc } from "./ipc_errors";
import { DisposableBag } from "./lifecycle";
import { ThemeColorController } from "./theme_color";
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

type TtsStreamEvent =
  | { event: "chunk"; seq: number; sample_rate: number; wav_base64: string }
  | {
      event: "done";
      total_chunks: number;
      total_audio_secs: number;
      elapsed_ms: number;
      cancelled: boolean;
    };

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

class TtsStreamPlayer {
  private audioCtx: AudioContext | null = null;
  private speakGeneration = 0;
  private slowRenderMode = false;
  private nextStartTime = 0;
  private activeSpeakId: string | null = null;
  private cancelPendingStreamWait: (() => void) | null = null;
  private radioSquelchEnabled = true;
  private squelchedByTts = false;
  private readonly activeSources = new Set<AudioBufferSourceNode>();
  private readonly onSpeakIdChange: (id: string | null) => void;
  private readonly onSpeakError: (err: unknown) => void;

  constructor(onSpeakIdChange: (id: string | null) => void, onSpeakError: (err: unknown) => void) {
    this.onSpeakIdChange = onSpeakIdChange;
    this.onSpeakError = onSpeakError;
  }

  public setRadioSquelchEnabled(enabled: boolean): void {
    this.radioSquelchEnabled = enabled;
  }

  public stop(): void {
    this.speakGeneration += 1;
    this.cancelPendingStreamWait?.();
    this.cancelPendingStreamWait = null;
    for (const src of this.activeSources) {
      try {
        src.stop();
      } catch {
        // Ignore already-stopped source nodes.
      }
    }
    this.activeSources.clear();
    this.nextStartTime = 0;
    this.setActiveSpeakId(null);
    this.unsquelchRadio();
    void invoke("tts_stop").catch((err) => logIpcError("tts_stop", err));
  }

  public async speak(text: string, sourceId?: string): Promise<void> {
    const clean = text.trim();
    if (clean === "") {
      return;
    }
    if (sourceId !== undefined && sourceId !== "" && this.activeSpeakId === sourceId) {
      this.stop();
      return;
    }
    this.stop();
    const gen = this.speakGeneration;
    this.setActiveSpeakId(sourceId ?? "__global__");
    this.squelchRadio();
    try {
      const ctx = await this.ensureAudioContext();
      if (gen !== this.speakGeneration) {
        return;
      }
      await this.runStream(ctx, clean, gen);
    } catch (err) {
      if (gen === this.speakGeneration) {
        this.setActiveSpeakId(null);
        this.unsquelchRadio();
        this.onSpeakError(err);
      }
    }
  }

  private setActiveSpeakId(id: string | null): void {
    this.activeSpeakId = id;
    this.onSpeakIdChange(id);
    emitToPanels({ type: "speak-state", id });
  }

  private async ensureAudioContext(): Promise<AudioContext> {
    if (!this.audioCtx) {
      this.audioCtx = new AudioContext();
    }
    if (this.audioCtx.state === "suspended") {
      await this.audioCtx.resume();
    }
    return this.audioCtx;
  }

  private squelchRadio(): void {
    if (!this.radioSquelchEnabled || this.squelchedByTts) {
      return;
    }
    this.squelchedByTts = true;
    emitToPanels({ type: "radio-squelch", squelched: true });
  }

  private unsquelchRadio(): void {
    if (!this.squelchedByTts) {
      return;
    }
    this.squelchedByTts = false;
    emitToPanels({ type: "radio-squelch", squelched: false });
  }

  private async waitForStreamDone(
    doneReceived: Promise<void>,
    finishDoneWait: () => void,
  ): Promise<void> {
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
      if (this.cancelPendingStreamWait === finishDoneWait) {
        this.cancelPendingStreamWait = null;
      }
    }
  }

  private scheduleBuffer(
    ctx: AudioContext,
    gen: number,
    audioBuffer: AudioBuffer,
    isStreamFinished: () => boolean,
  ): void {
    const src = ctx.createBufferSource();
    src.buffer = audioBuffer;
    src.connect(ctx.destination);
    const startAt = Math.max(ctx.currentTime + 0.015, this.nextStartTime);
    this.nextStartTime = startAt + audioBuffer.duration;
    this.activeSources.add(src);
    src.onended = () => {
      this.activeSources.delete(src);
      if (gen === this.speakGeneration && isStreamFinished() && this.activeSources.size === 0) {
        this.setActiveSpeakId(null);
        this.unsquelchRadio();
      }
    };
    src.start(startAt);
  }

  private async decodeAndRouteChunk(
    ctx: AudioContext,
    gen: number,
    wavB64: string,
    seq: number,
    streamState: {
      streamStartMs: number;
      bufferingUntilDone: boolean;
      deferredBuffers: AudioBuffer[];
      isFinished: () => boolean;
    },
  ): Promise<void> {
    if (gen !== this.speakGeneration) {
      return;
    }
    const audioBuffer = await ctx.decodeAudioData(decodeBase64ToArrayBuffer(wavB64));
    if (gen !== this.speakGeneration) {
      return;
    }
    if (seq === 0 && audioBuffer.duration > 0.05) {
      const renderSecs = (performance.now() - streamState.streamStartMs) / 1000;
      if (renderSecs / audioBuffer.duration >= 0.95) {
        streamState.bufferingUntilDone = true;
      }
    }
    if (streamState.bufferingUntilDone) {
      streamState.deferredBuffers.push(audioBuffer);
    } else {
      this.scheduleBuffer(ctx, gen, audioBuffer, streamState.isFinished);
    }
  }

  private async runStream(ctx: AudioContext, clean: string, gen: number): Promise<void> {
    const onEvent = new Channel<TtsStreamEvent>();
    let decodeChain = Promise.resolve();
    let streamFinished = false;
    const deferredBuffers: AudioBuffer[] = [];
    const streamState: {
      streamStartMs: number;
      bufferingUntilDone: boolean;
      deferredBuffers: AudioBuffer[];
      doneEvent: Extract<TtsStreamEvent, { event: "done" }> | null;
      isFinished: () => boolean;
    } = {
      streamStartMs: performance.now(),
      bufferingUntilDone: this.slowRenderMode,
      deferredBuffers,
      doneEvent: null,
      isFinished: () => streamFinished,
    };

    let resolveWait: (() => void) | null = null;
    const donePromise = new Promise<void>((resolve) => {
      resolveWait = resolve;
    });
    const finishWait = () => {
      const fn = resolveWait;
      resolveWait = null;
      fn?.();
    };
    this.cancelPendingStreamWait = finishWait;

    onEvent.onmessage = (msg) => {
      if (gen !== this.speakGeneration) {
        return;
      }
      if (msg.event === "done") {
        streamState.doneEvent = msg;
        finishWait();
        return;
      }
      const { wav_base64: wavB64, seq } = msg;
      decodeChain = decodeChain.then(() =>
        this.decodeAndRouteChunk(ctx, gen, wavB64, seq, streamState),
      );
    };

    await invoke("tts_speak_stream", { text: clean, onEvent });
    if (gen === this.speakGeneration) {
      await this.waitForStreamDone(donePromise, finishWait);
    }
    await decodeChain;

    const finalDone = streamState.doneEvent;
    if (finalDone && !finalDone.cancelled && finalDone.total_audio_secs > 0.1) {
      this.slowRenderMode = finalDone.elapsed_ms / 1000 / finalDone.total_audio_secs >= 0.95;
    }
    if (
      gen === this.speakGeneration &&
      streamState.deferredBuffers.length > 0 &&
      finalDone?.cancelled !== true
    ) {
      this.nextStartTime = ctx.currentTime + 0.015;
      for (const buf of streamState.deferredBuffers) {
        this.scheduleBuffer(ctx, gen, buf, () => streamFinished);
      }
    }

    streamFinished = true;
    if (gen === this.speakGeneration) {
      if (this.activeSources.size === 0) {
        this.setActiveSpeakId(null);
        this.unsquelchRadio();
      }
      const refreshed = await invoke<TtsStatus>("get_tts_status");
      emitToPanels({ type: "tts-status", status: refreshed });
    }
  }
}

function createMainHitSync(options: {
  animator: SpriteAnimator;
  bubbleEl: HTMLElement;
  isHidden: () => boolean;
  isDragging: () => boolean;
}): () => void {
  let hitSyncRaf: number | null = null;
  let lastHitSignature = "";
  let wasDragging = false;

  const flush = () => {
    if (options.isHidden()) {
      if (lastHitSignature === "hidden") {
        return;
      }
      lastHitSignature = "hidden";
      void invoke("update_hit_region", { rects: [], dragging: false }).catch((err) =>
        logIpcError("update_hit_region(hidden)", err),
      );
      return;
    }

    const anyDragging = options.isDragging();
    if (anyDragging && wasDragging) {
      return;
    }
    wasDragging = anyDragging;

    const rects: HitRect[] = [...options.animator.getHitRects()];
    if (!options.bubbleEl.classList.contains("hidden")) {
      const r = options.bubbleEl.getBoundingClientRect();
      rects.push({ x: r.left - 6, y: r.top - 6, width: r.width + 12, height: r.height + 12 });
    }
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

  return () => {
    if (hitSyncRaf !== null) {
      return;
    }
    hitSyncRaf = requestAnimationFrame(() => {
      hitSyncRaf = null;
      flush();
    });
  };
}

function wireBubbleResize(
  bubbleEl: HTMLElement,
  bubble: DiffBubble,
  syncHitRegions: () => void,
): { dispose: () => void; isResizing: () => boolean } {
  const getDynamicBounds = () => ({
    minW: 440,
    minH: 140,
    maxW: Math.max(440, Math.floor(window.innerWidth * 0.9)),
    maxH: Math.max(140, Math.floor(window.innerHeight * 0.85)),
  });
  return attachResizeHandles(bubbleEl, {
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
    onResizeStart: syncHitRegions,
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
}

async function loadInitialMainState(ctx: {
  animator: SpriteAnimator;
  bubble: DiffBubble;
  ttsPlayer: TtsStreamPlayer;
  themeController: ThemeColorController;
  setSkinScales: (scales: Record<string, number>) => void;
  setThemeColor: (tc: ThemeColorSettings) => void;
  setSavedMascotPos: (pos: { x: number; y: number } | null) => void;
  applyLoadedSkin: (skin: LoadedSkin, preservePos: boolean) => Promise<void>;
  reanchorBubble: () => void;
}): Promise<void> {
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
      optionalIpc(invoke<RadioSettings>("get_radio_settings"), "get_radio_settings"),
      invoke<ThemeColorSettings>("get_theme_color"),
    ]);

    ctx.setSkinScales(loadedScales);
    await ctx.applyLoadedSkin(skin, false);

    if (savedPos) {
      ctx.setSavedMascotPos(savedPos);
      ctx.animator.setOrigin(savedPos.x, savedPos.y);
    } else {
      ctx.animator.setBottomCenter(Math.round(window.innerWidth / 2), window.innerHeight - 16);
    }
    if (savedPanels.bubble) {
      ctx.bubble.setPosition(savedPanels.bubble.x, savedPanels.bubble.y);
    }
    ctx.animator.setStateFps(savedFps);
    ctx.bubble.setAutoHideSeconds(autoHideSecs);
    if (radioCfg) {
      ctx.ttsPlayer.setRadioSquelchEnabled(radioCfg.squelch_on_speak ?? true);
    }
    ctx.setThemeColor(loadedThemeColor);
    ctx.themeController.apply(loadedThemeColor);
    ctx.reanchorBubble();

    const splashEl = document.getElementById("startup-splash");
    if (splashEl) {
      splashEl.classList.add("fade-out");
      window.setTimeout(() => splashEl.remove(), 200);
    }
  } catch (err) {
    document.getElementById("startup-splash")?.remove();
    ctx.bubble.showAlert("Skin Load Failed", String(err), {
      fatal: true,
      onAcknowledge: () => fireAndLog(invoke("quit_app"), "quit_app"),
    });
    ctx.reanchorBubble();
  }

  try {
    const startupAlert = await invoke<string | null>("get_startup_alert");
    if (startupAlert !== null && startupAlert !== undefined && startupAlert !== "") {
      ctx.bubble.showAlert("Startup Preflight Failed", startupAlert, {
        fatal: true,
        onAcknowledge: () => fireAndLog(invoke("quit_app"), "quit_app"),
      });
      ctx.reanchorBubble();
    }
  } catch (err) {
    ctx.bubble.showAlert("Backend IPC Error", String(err), {
      fatal: true,
      onAcknowledge: () => fireAndLog(invoke("quit_app"), "quit_app"),
    });
    ctx.reanchorBubble();
  }
}

async function subscribeMainEvents(ctx: {
  bag: DisposableBag;
  animator: SpriteAnimator;
  bubble: DiffBubble;
  ttsPlayer: TtsStreamPlayer;
  themeController: ThemeColorController;
  applyLoadedSkin: (skin: LoadedSkin, preservePos: boolean, scale?: number) => Promise<void>;
  reanchorBubble: () => void;
  toggleMascotHidden: () => void;
}): Promise<void> {
  const handlePanelsAction = async (act: PanelsAction): Promise<void> => {
    switch (act.type) {
      case "animator-state":
        ctx.animator.setState(act.state, act.nextState);
        break;
      case "animator-demo":
        ctx.animator.playDemo(act.state, act.loops);
        break;
      case "apply-skin":
        await ctx.applyLoadedSkin(act.skin, act.preservePos, act.scale);
        break;
      case "skin-scale":
        ctx.animator.setScale(act.scale);
        break;
      case "state-fps":
        ctx.animator.setStateFps(act.map);
        break;
      case "bubble-auto-hide":
        ctx.bubble.setAutoHideSeconds(act.seconds);
        break;
      case "quick-inspect":
        ctx.bubble.showReport(act.report);
        ctx.animator.setState("sniff", "smug");
        ctx.reanchorBubble();
        break;
      case "speak-text":
        await ctx.ttsPlayer.speak(act.text, act.sourceId);
        break;
      case "stop-speak":
        ctx.ttsPlayer.stop();
        break;
      case "theme-color":
        ctx.themeController.apply(act.themeColor);
        break;
      case "radio-squelch":
        ctx.ttsPlayer.setRadioSquelchEnabled(act.enabled);
        break;
      case "bubble-alert":
        ctx.bubble.showAlert(
          act.title,
          act.message,
          act.level !== undefined ? { level: act.level } : undefined,
        );
        ctx.reanchorBubble();
        break;
      case "tts-auto-speak":
      case "tts-status":
        break;
    }
  };

  ctx.bag.add(
    await listen<PanelsAction>("gremlin://panels-action", (ev) => {
      fireAndLog(handlePanelsAction(ev.payload), "panels-action");
    }),
  );
  ctx.bag.add(
    await listen<string>("gremlin://startup-alert", (ev) => {
      ctx.bubble.showAlert("Startup Alert", ev.payload);
      ctx.reanchorBubble();
    }),
  );
  ctx.bag.add(
    await listen<{ report: LexicalReport }>("gremlin://lexical-finding", (ev) => {
      ctx.bubble.showReport(ev.payload.report);
      ctx.animator.setState("sniff", "smug");
      ctx.reanchorBubble();
    }),
  );
  ctx.bag.add(
    await listen<void>("gremlin://quick-accept", () => {
      fireAndLog(
        ctx.bubble.acceptCurrentFix().then((accepted) => {
          if (accepted) {
            ctx.reanchorBubble();
          }
        }),
        "quick-accept",
      );
    }),
  );
  ctx.bag.add(
    await listen<number>("gremlin://bubble-auto-hide-changed", (ev) => {
      ctx.bubble.setAutoHideSeconds(ev.payload);
    }),
  );
  ctx.bag.add(await listen<void>("gremlin://toggle-hide", () => ctx.toggleMascotHidden()));
}

async function bootstrap(): Promise<void> {
  const canvas = document.getElementById("gremlin-canvas");
  const bubbleEl = document.getElementById("diff-bubble");
  if (!(canvas instanceof HTMLCanvasElement) || !bubbleEl) {
    return;
  }

  const animator = new SpriteAnimator(canvas);
  const overlayRoot = document.getElementById("overlay-root");
  let mascotHidden = false;
  let skinScales: Record<string, number> = {};
  let themeStyleEl: HTMLStyleElement | null = null;
  let bubbleResize: { dispose: () => void; isResizing: () => boolean } | null = null;

  const themeController = new ThemeColorController({
    shouldSkipTick: () => mascotHidden || bubbleEl.classList.contains("hidden"),
  });
  themeController.apply(createDefaultThemeColorSettings());

  const syncHitRegions = createMainHitSync({
    animator,
    bubbleEl,
    isHidden: () => mascotHidden,
    isDragging: () =>
      animator.isDragging() || bubble.isDragging() || (bubbleResize?.isResizing() ?? false),
  });

  const reanchorBubble = () => {
    const [ox, oy] = animator.getOrigin();
    bubble.anchorTo(ox, oy, null);
    syncHitRegions();
  };

  const ttsPlayer = new TtsStreamPlayer(
    (id) => bubble.setActiveSpeakId(id),
    (err) => {
      bubble.showAlert("TTS Speak Failed", String(err));
      reanchorBubble();
    },
  );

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
    onSmartRank: async (report) => {
      animator.setState("thinking");
      try {
        const ranked = await invoke<LexicalReport>("hotfix_smart_rank", { report });
        animator.setState("fixed");
        return ranked;
      } catch (err) {
        animator.setState("idle");
        throw err;
      }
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
    onSpeak: (text, sourceId) => ttsPlayer.speak(text, sourceId),
    onDismiss: () => {
      bubble.hide();
      animator.setState("idle");
      syncHitRegions();
    },
    onLayoutChange: syncHitRegions,
    onPositionCommit: (x, y) => {
      void invoke("save_panel_position", {
        panelId: "bubble",
        x: Math.round(x),
        y: Math.round(y),
      }).catch((err) => logIpcError("save_panel_position(bubble)", err));
    },
  });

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

  let savedMascotPos: { x: number; y: number } | null = null;
  const setSavedMascotPos = (pos: { x: number; y: number } | null): void => {
    savedMascotPos = pos;
  };
  const handleViewportResize = (): void => {
    if (savedMascotPos && window.innerWidth > 0 && window.innerHeight > 0) {
      animator.setOrigin(savedMascotPos.x, savedMascotPos.y);
    }
    reanchorBubble();
  };

  canvas.addEventListener("contextmenu", (ev: MouseEvent) => {
    ev.preventDefault();
    emitToPanels({ type: "mascot-toggle-chat" });
  });
  animator.setCallbacks(
    syncHitRegions,
    () => emitToPanels({ type: "mascot-toggle-chat" }),
    (dragging: boolean) => {
      syncHitRegions();
      if (!dragging) {
        const [ox, oy] = animator.getOrigin();
        savedMascotPos = { x: Math.round(ox), y: Math.round(oy) };
        emitToPanels({ type: "mascot-origin", x: savedMascotPos.x, y: savedMascotPos.y });
        void invoke("save_mascot_position", {
          x: savedMascotPos.x,
          y: savedMascotPos.y,
        }).catch((err) => logIpcError("save_mascot_position", err));
      }
    },
  );

  const bag = new DisposableBag();
  bag.add(() => animator.dispose());
  bag.add(() => bubble.dispose());
  const observer = new MutationObserver(syncHitRegions);
  observer.observe(bubbleEl, { attributes: true, attributeFilter: ["class"] });
  bag.add(() => observer.disconnect());
  const resizeObserver = new ResizeObserver(syncHitRegions);
  resizeObserver.observe(bubbleEl);
  bag.add(() => resizeObserver.disconnect());
  bag.add(() => themeController.dispose());
  bag.listen(window, "resize", handleViewportResize);
  window.addEventListener("beforeunload", () => bag.dispose(), { once: true });

  bubbleResize = wireBubbleResize(bubbleEl, bubble, syncHitRegions);
  bag.add(() => bubbleResize?.dispose());

  await loadInitialMainState({
    animator,
    bubble,
    ttsPlayer,
    themeController,
    setSkinScales: (s) => {
      skinScales = s;
    },
    setThemeColor: () => {},
    setSavedMascotPos,
    applyLoadedSkin,
    reanchorBubble,
  });

  await subscribeMainEvents({
    bag,
    animator,
    bubble,
    ttsPlayer,
    themeController,
    applyLoadedSkin,
    reanchorBubble,
    toggleMascotHidden: () => {
      mascotHidden = !mascotHidden;
      animator.setPaused(mascotHidden);
      overlayRoot?.classList.toggle("hidden", mascotHidden);
      syncHitRegions();
    },
  });
}

fireAndLog(bootstrap(), "bootstrap");
