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

export class SpriteAnimator {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private skin: LoadedSkin | null = null;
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

  public getBounds(): { x: number; y: number; width: number; height: number } {
    // Tightly bind hit/outline box to the visible gremlin silhouette at current display size
    const [dw, dh] = this.getDisplaySize();
    const padX = Math.round(dw * 0.18);
    const padY = Math.round(dh * 0.2);
    return {
      x: this.originX + padX,
      y: this.originY + padY,
      width: Math.max(24, dw - padX * 2),
      height: Math.max(24, dh - padY * 2),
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
    this.applyCanvasScale();

    const [ox, oy] = skin.manifest.anchors.mascot_origin;
    this.setOrigin(ox, oy);

    this.setState("idle");
    this.start();
  }

  public setOrigin(x: number, y: number): void {
    const [dw, dh] = this.getDisplaySize();
    const padX = Math.round(dw * 0.18);
    const padY = Math.round(dh * 0.2);
    const minX = -padX;
    const minY = -padY;
    const maxX = Math.max(minX, window.innerWidth - dw + padX);
    const maxY = Math.max(minY, window.innerHeight - dh + padY);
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
