/*
######################################################
||                                                  ||
||  File:       animator.ts                         ||
||  Abstract:   Mascot sprite animation driver.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import { DisposableBag } from "./lifecycle";
import type { GremlinState, LoadedSkin } from "./types";

export type { GremlinState };

/** Loads one sprite frame image and upgrades it to an ImageBitmap when supported. */
async function decodeSkinFrame(
  url: string,
  stateName: string,
  idx: number,
): Promise<ImageBitmap | HTMLImageElement> {
  const img = await new Promise<HTMLImageElement>((resolve, reject) => {
    const el = new Image();
    el.crossOrigin = "anonymous";
    el.onload = () => resolve(el);
    el.onerror = () => reject(new Error(`Failed to decode frame ${idx} for ${stateName} (${url})`));
    el.src = url;
  });
  if (typeof createImageBitmap !== "function") {
    return img;
  }
  try {
    return await createImageBitmap(img);
  } catch {
    // WebView2 may reject createImageBitmap on certain decoded textures; fall back to HTMLImageElement.
    return img;
  }
}

const HITBOX_BANDS = 16;
const HITBOX_ALPHA_THRESHOLD = 32;
const HITBOX_GAP_MERGE_RATIO = 0.04;
const HITBOX_MIN_RUN_RATIO = 0.01;

function scanOpaqueBandColumns(
  data: Uint8ClampedArray,
  sw: number,
  y0: number,
  y1: number,
): Uint8Array {
  const colOpaque = new Uint8Array(sw);
  for (let y = y0; y < y1; y++) {
    const rowOff = y * sw * 4;
    for (let x = 0; x < sw; x++) {
      if ((data[rowOff + x * 4 + 3] ?? 0) >= HITBOX_ALPHA_THRESHOLD) {
        colOpaque[x] = 1;
      }
    }
  }
  return colOpaque;
}

function mergeOpaqueRuns(
  colOpaque: Uint8Array,
  gapPx: number,
  minRunPx: number,
): [number, number][] {
  const merged: [number, number][] = [];
  let x = 0;
  while (x < colOpaque.length) {
    while (x < colOpaque.length && colOpaque[x] === 0) {
      x += 1;
    }
    if (x >= colOpaque.length) {
      break;
    }
    const start = x;
    while (x < colOpaque.length && colOpaque[x] === 1) {
      x += 1;
    }
    const prev = merged[merged.length - 1];
    if (prev && start - prev[1] <= gapPx) {
      prev[1] = x;
    } else {
      merged.push([start, x]);
    }
  }
  return merged.filter(([rx0, rx1]) => rx1 - rx0 >= minRunPx);
}

function computeFrame1HitboxNormRects(
  frame: ImageBitmap | HTMLImageElement,
  frameW: number,
  frameH: number,
): [number, number, number, number][] {
  if (frameW <= 0 || frameH <= 0) {
    return [];
  }
  const maxDim = 128;
  const scale = Math.min(1, maxDim / Math.max(frameW, frameH));
  const sw = Math.max(1, Math.round(frameW * scale));
  const sh = Math.max(1, Math.round(frameH * scale));
  const probe = document.createElement("canvas");
  probe.width = sw;
  probe.height = sh;
  const pctx = probe.getContext("2d", { willReadFrequently: true });
  if (!pctx) {
    return [];
  }
  pctx.clearRect(0, 0, sw, sh);
  pctx.drawImage(frame, 0, 0, sw, sh);
  const data = pctx.getImageData(0, 0, sw, sh).data;

  const gapPx = Math.max(1, Math.round(sw * HITBOX_GAP_MERGE_RATIO));
  const minRunPx = Math.max(1, Math.round(sw * HITBOX_MIN_RUN_RATIO));
  const rects: [number, number, number, number][] = [];

  for (let b = 0; b < HITBOX_BANDS; b++) {
    const y0 = Math.floor((b * sh) / HITBOX_BANDS);
    const y1 = Math.max(y0 + 1, Math.floor(((b + 1) * sh) / HITBOX_BANDS));
    const colOpaque = scanOpaqueBandColumns(data, sw, y0, y1);
    const runs = mergeOpaqueRuns(colOpaque, gapPx, minRunPx);
    for (const [rx0, rx1] of runs) {
      rects.push([
        Math.round((rx0 / sw) * 10000) / 10000,
        Math.round((y0 / sh) * 10000) / 10000,
        Math.round(((rx1 - rx0) / sw) * 10000) / 10000,
        Math.round(((y1 - y0) / sh) * 10000) / 10000,
      ]);
    }
  }
  return rects;
}

export class SpriteAnimator {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private skin: LoadedSkin | null = null;
  private hitboxNormRects: [number, number, number, number][] = [];
  private frames: Map<string, (ImageBitmap | HTMLImageElement)[]> = new Map();
  private state: GremlinState = "idle";
  private oneShotNext: GremlinState | null = null;
  private repeatRemaining = 0;
  private stateFps: Record<string, number> = {};
  private frameIdx = 0;
  private timerId: number | null = null;
  private paused = false;
  private idleLoops = 0;

  private originX = 320;
  private originY = 400;
  private scale = 1.0;
  private dragging = false;
  private dragOffsetX = 0;
  private dragOffsetY = 0;
  private onMoveCallback?: (x: number, y: number) => void;
  private onClickCallback?: () => void;
  private onDragChangeCallback?: ((dragging: boolean) => void) | undefined;
  private bag = new DisposableBag();

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) {
      throw new Error("2D Canvas context unavailable");
    }
    this.ctx = context;
    this.ctx.imageSmoothingEnabled = false;
    this.canvas.style.left = "0px";
    this.canvas.style.top = "0px";
    this.bindPointerEvents();
  }

  public setCallbacks(
    onMove: (x: number, y: number) => void,
    onClick: () => void,
    onDragChange?: (dragging: boolean) => void,
  ): void {
    this.onMoveCallback = onMove;
    this.onClickCallback = onClick;
    this.onDragChangeCallback = onDragChange;
  }

  public getOrigin(): [number, number] {
    return [this.originX, this.originY];
  }

  public getBottomCenter(): [number, number] {
    const [dw, dh] = this.getDisplaySize();
    return [this.originX + dw / 2, this.originY + dh];
  }

  public setBottomCenter(anchorX: number, anchorY: number): void {
    const [dw, dh] = this.getDisplaySize();
    this.setOrigin(Math.round(anchorX - dw / 2), Math.round(anchorY - dh));
  }

  public getDisplaySize(): [number, number] {
    return [
      Math.max(16, Math.round(this.canvas.width * this.scale)),
      Math.max(16, Math.round(this.canvas.height * this.scale)),
    ];
  }

  private applyCanvasScale(): void {
    const [dw, dh] = this.getDisplaySize();
    this.canvas.style.width = `${dw}px`;
    this.canvas.style.height = `${dh}px`;
    this.canvas.style.imageRendering = this.scale < 1 ? "auto" : "pixelated";
  }

  public setScale(scale: number): void {
    const [ax, ay] = this.getBottomCenter();
    const clamped = Math.max(0.1, Math.min(3.0, Number.isFinite(scale) ? scale : 1.0));
    this.scale = Math.round(clamped * 100) / 100;
    this.applyCanvasScale();
    this.setBottomCenter(ax, ay);
  }

  public getHitRects(): { x: number; y: number; width: number; height: number }[] {
    const [dw, dh] = this.getDisplaySize();
    if (this.hitboxNormRects.length === 0) {
      return [
        {
          x: this.originX,
          y: this.originY,
          width: Math.max(24, dw),
          height: Math.max(24, dh),
        },
      ];
    }
    return this.hitboxNormRects.map(([nx, ny, nw, nh]) => ({
      x: Math.floor(this.originX + nx * dw),
      y: Math.floor(this.originY + ny * dh),
      width: Math.max(4, Math.ceil(nw * dw)),
      height: Math.max(4, Math.ceil(nh * dh)),
    }));
  }

  public getBounds(): { x: number; y: number; width: number; height: number } {
    const rects = this.getHitRects();
    let minX = Number.POSITIVE_INFINITY;
    let minY = Number.POSITIVE_INFINITY;
    let maxX = Number.NEGATIVE_INFINITY;
    let maxY = Number.NEGATIVE_INFINITY;
    for (const r of rects) {
      minX = Math.min(minX, r.x);
      minY = Math.min(minY, r.y);
      maxX = Math.max(maxX, r.x + r.width);
      maxY = Math.max(maxY, r.y + r.height);
    }
    return {
      x: minX,
      y: minY,
      width: Math.max(24, maxX - minX),
      height: Math.max(24, maxY - minY),
    };
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public async loadSkin(skin: LoadedSkin): Promise<void> {
    const nextFrames: Map<string, (ImageBitmap | HTMLImageElement)[]> = new Map();
    const loads: Promise<void>[] = [];
    for (const [stateName, urls] of Object.entries(skin.frame_urls)) {
      const stateImages: (ImageBitmap | HTMLImageElement)[] = [];
      nextFrames.set(stateName, stateImages);
      for (const [idx, url] of urls.entries()) {
        loads.push(
          decodeSkinFrame(url, stateName, idx).then((frame) => {
            stateImages[idx] = frame;
          }),
        );
      }
    }
    await Promise.all(loads);

    for (const stateList of this.frames.values()) {
      for (const frame of stateList) {
        if (typeof ImageBitmap !== "undefined" && frame instanceof ImageBitmap) {
          frame.close();
        }
      }
    }

    this.skin = skin;
    this.frames = nextFrames;
    this.canvas.width = skin.manifest.frame_width;
    this.canvas.height = skin.manifest.frame_height;
    this.ctx.imageSmoothingEnabled = false;
    const bakedHitbox = skin.manifest.hitbox_rects;
    if (bakedHitbox && bakedHitbox.length > 0) {
      this.hitboxNormRects = bakedHitbox;
    } else {
      const idleFrame1 = nextFrames.get("idle")?.[0];
      this.hitboxNormRects = idleFrame1
        ? computeFrame1HitboxNormRects(
            idleFrame1,
            skin.manifest.frame_width,
            skin.manifest.frame_height,
          )
        : [];
    }
    this.applyCanvasScale();

    const [dw, dh] = this.getDisplaySize();
    const defaultX = Math.max(16, window.innerWidth - dw - 24);
    const defaultY = Math.max(16, window.innerHeight - dh - 24);
    this.setOrigin(defaultX, defaultY);

    this.setState("idle");
    this.start();
  }

  public setOrigin(x: number, y: number): void {
    const [dw, dh] = this.getDisplaySize();
    const halfW = Math.floor(dw / 2);
    const halfH = Math.floor(dh / 2);
    const minX = -halfW;
    const minY = -halfH;
    const maxX = Math.max(minX, window.innerWidth - dw + halfW);
    const maxY = Math.max(minY, window.innerHeight - dh + halfH);
    this.originX = Math.max(minX, Math.min(x, maxX));
    this.originY = Math.max(minY, Math.min(y, maxY));
    this.canvas.style.transform = `translate3d(${this.originX}px, ${this.originY}px, 0)`;
    this.onMoveCallback?.(this.originX, this.originY);
  }

  public setStateFps(fpsMap: Record<string, number>): void {
    this.stateFps = { ...fpsMap };
    if (!this.paused && this.skin) {
      this.scheduleNext(this.currentFrameDurationMs());
    }
  }

  public setSingleStateFps(stateName: string, fps: number): void {
    this.stateFps[stateName] = Math.max(1, Math.min(24, fps));
    if (!this.paused && this.skin && this.state === stateName) {
      this.scheduleNext(this.currentFrameDurationMs());
    }
  }

  public setState(nextState: GremlinState, oneShotNext?: GremlinState): void {
    if (this.state === nextState && nextState !== "idle" && oneShotNext === undefined) {
      return;
    }
    this.state = nextState;
    this.oneShotNext = oneShotNext ?? null;
    this.repeatRemaining = 0;
    this.frameIdx = 0;
    this.idleLoops = 0;
    if (!this.paused && this.skin) {
      this.scheduleNext(0);
    }
  }

  /** Play an animation state a fixed number of full cycles before returning to nextState. */
  public playDemo(state: GremlinState, loops = 3, nextState: GremlinState = "idle"): void {
    this.state = state;
    this.repeatRemaining = Math.max(1, Math.round(loops)) - 1;
    this.oneShotNext = nextState;
    this.frameIdx = 0;
    this.idleLoops = 0;
    if (!this.paused && this.skin) {
      this.scheduleNext(0);
    }
  }

  public setPaused(paused: boolean): void {
    if (this.paused === paused) {
      return;
    }
    this.paused = paused;
    if (paused) {
      this.clearTimer();
    } else if (this.skin) {
      this.scheduleNext(0);
    }
  }

  public isOpaqueAtClient(clientX: number, clientY: number): boolean {
    const rect = this.canvas.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) {
      return false;
    }
    const localX = Math.floor(((clientX - rect.left) / rect.width) * this.canvas.width);
    const localY = Math.floor(((clientY - rect.top) / rect.height) * this.canvas.height);
    if (localX < 0 || localY < 0 || localX >= this.canvas.width || localY >= this.canvas.height) {
      return false;
    }
    const pixel = this.ctx.getImageData(localX, localY, 1, 1).data;
    return (pixel[3] ?? 0) > 20;
  }

  public start(): void {
    if (this.paused || !this.skin) {
      return;
    }
    this.scheduleNext(0);
  }

  private clearTimer(): void {
    if (this.timerId !== null) {
      window.clearTimeout(this.timerId);
      this.timerId = null;
    }
  }

  private currentFrameDurationMs(): number {
    const baseFps = this.stateFps[this.state] ?? this.skin?.manifest.fps ?? 8;
    return 1000 / Math.max(1, baseFps);
  }

  private scheduleNext(delayMs: number): void {
    this.clearTimer();
    if (this.paused || !this.skin) {
      return;
    }
    this.timerId = window.setTimeout(() => {
      this.timerId = null;
      this.drawAndAdvance();
      this.scheduleNext(this.currentFrameDurationMs());
    }, delayMs);
  }

  private drawAndAdvance(): void {
    if (!this.skin || this.paused) {
      return;
    }

    const stateCfg = this.skin.manifest.states[this.state];
    const stateFrames = this.frames.get(this.state);
    if (!stateCfg || !stateFrames || stateFrames.length === 0) {
      throw new Error(`Missing animation state '${this.state}' in skin '${this.skin.manifest.id}'`);
    }
    const frameImg = stateFrames[this.frameIdx];
    if (!frameImg) {
      throw new Error(
        `Missing frame ${this.frameIdx} for state '${this.state}' in skin '${this.skin.manifest.id}'`,
      );
    }

    const fw = this.skin.manifest.frame_width;
    const fh = this.skin.manifest.frame_height;
    this.ctx.clearRect(0, 0, fw, fh);
    this.ctx.imageSmoothingEnabled = false;
    this.ctx.drawImage(frameImg, 0, 0, fw, fh);

    this.frameIdx += 1;
    if (this.frameIdx >= stateCfg.frames) {
      this.advanceAfterEndOfState(stateCfg);
    }
  }

  private advanceAfterEndOfState(stateCfg: { loop: boolean; next?: string }): void {
    if (this.repeatRemaining > 0) {
      this.repeatRemaining -= 1;
      this.frameIdx = 0;
      return;
    }
    if (this.oneShotNext !== null) {
      const next = this.oneShotNext;
      this.oneShotNext = null;
      this.setState(next);
      return;
    }
    if (stateCfg.loop) {
      this.frameIdx = 0;
      if (this.state === "idle") {
        this.idleLoops += 1;
        if (this.idleLoops >= 2) {
          this.setState("blink");
        }
      }
      return;
    }
    const candidate = stateCfg.next;
    const validStates: readonly GremlinState[] = [
      "idle",
      "blink",
      "sniff",
      "smug",
      "thinking",
      "casting",
      "fixed",
      "drag",
    ];
    const isGremlinState = (val: string): val is GremlinState => validStates.some((s) => s === val);
    const next: GremlinState =
      this.skin &&
      candidate !== undefined &&
      candidate in this.skin.manifest.states &&
      isGremlinState(candidate)
        ? candidate
        : "idle";
    this.setState(next);
  }

  private bindPointerEvents(): void {
    let pointerDown = false;
    let downX = 0;
    let downY = 0;

    this.bag.listen(this.canvas, "mousedown", (ev: Event) => {
      if (!(ev instanceof MouseEvent) || ev.button !== 0) {
        return;
      }
      pointerDown = true;
      downX = ev.clientX;
      downY = ev.clientY;
      this.dragOffsetX = ev.clientX - this.originX;
      this.dragOffsetY = ev.clientY - this.originY;
    });

    this.bag.listen(window, "mousemove", (ev: MouseEvent) => {
      if (!pointerDown) {
        return;
      }
      if (!this.dragging) {
        if (Math.hypot(ev.clientX - downX, ev.clientY - downY) <= 5) {
          return;
        }
        this.dragging = true;
        this.setState("drag");
        this.onDragChangeCallback?.(true);
      }
      this.setOrigin(ev.clientX - this.dragOffsetX, ev.clientY - this.dragOffsetY);
    });

    this.bag.listen(window, "mouseup", (ev: MouseEvent) => {
      if (!pointerDown || ev.button !== 0) {
        return;
      }
      pointerDown = false;
      if (this.dragging) {
        this.dragging = false;
        this.setState("idle");
        this.onDragChangeCallback?.(false);
      }
    });

    this.bag.listen(this.canvas, "dblclick", (ev: MouseEvent) => {
      ev.preventDefault();
      this.onClickCallback?.();
    });
  }

  public dispose(): void {
    if (this.timerId !== null) {
      window.clearTimeout(this.timerId);
      this.timerId = null;
    }
    this.bag.dispose();
  }
}
