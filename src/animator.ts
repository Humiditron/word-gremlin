import type { LoadedSkin } from "./types";

export type GremlinState =
  | "idle"
  | "blink"
  | "sniff"
  | "smug"
  | "thinking"
  | "casting"
  | "fixed"
  | "drag";

export class SpriteAnimator {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private skin: LoadedSkin | null = null;
  private images: Map<string, HTMLImageElement> = new Map();
  private state: GremlinState = "idle";
  private frameIdx = 0;
  private lastTick = 0;
  private rafId: number | null = null;
  private idleLoops = 0;

  private originX = 320;
  private originY = 400;
  private dragging = false;
  private dragOffsetX = 0;
  private dragOffsetY = 0;
  private onMoveCallback?: (x: number, y: number) => void;
  private onClickCallback?: () => void;

  constructor(canvas: HTMLCanvasElement) {
    this.canvas = canvas;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) {
      throw new Error("2D Canvas context unavailable");
    }
    this.ctx = context;
    this.ctx.imageSmoothingEnabled = false;
    this.bindPointerEvents();
  }

  public setCallbacks(onMove: (x: number, y: number) => void, onClick: () => void): void {
    this.onMoveCallback = onMove;
    this.onClickCallback = onClick;
  }

  public getOrigin(): [number, number] {
    return [this.originX, this.originY];
  }

  public async loadSkin(skin: LoadedSkin): Promise<void> {
    this.skin = skin;
    this.canvas.width = skin.manifest.frame_width;
    this.canvas.height = skin.manifest.frame_height;
    this.ctx.imageSmoothingEnabled = false;

    const [ox, oy] = skin.manifest.anchors.mascot_origin;
    this.setOrigin(ox, oy);

    this.images.clear();
    const loads = Object.entries(skin.sprites_data_urls).map(
      ([stateName, dataUrl]) =>
        new Promise<void>((resolve, reject) => {
          const img = new Image();
          img.onload = () => {
            this.images.set(stateName, img);
            resolve();
          };
          img.onerror = () => reject(new Error(`Failed to decode sprite for ${stateName}`));
          img.src = dataUrl;
        }),
    );
    await Promise.all(loads);
    this.setState("idle");
    this.start();
  }

  public setOrigin(x: number, y: number): void {
    const maxX = Math.max(0, window.innerWidth - this.canvas.width);
    const maxY = Math.max(0, window.innerHeight - this.canvas.height);
    this.originX = Math.max(0, Math.min(x, maxX));
    this.originY = Math.max(0, Math.min(y, maxY));
    this.canvas.style.left = `${this.originX}px`;
    this.canvas.style.top = `${this.originY}px`;
    this.onMoveCallback?.(this.originX, this.originY);
  }

  public setState(nextState: GremlinState): void {
    if (this.state === nextState && nextState !== "idle") {
      return;
    }
    this.state = nextState;
    this.frameIdx = 0;
    this.idleLoops = 0;
  }

  public isOpaqueAtClient(clientX: number, clientY: number): boolean {
    const rect = this.canvas.getBoundingClientRect();
    const localX = Math.floor(clientX - rect.left);
    const localY = Math.floor(clientY - rect.top);
    if (localX < 0 || localY < 0 || localX >= this.canvas.width || localY >= this.canvas.height) {
      return false;
    }
    const pixel = this.ctx.getImageData(localX, localY, 1, 1).data;
    return pixel[3] > 20;
  }

  public start(): void {
    if (this.rafId !== null) {
      return;
    }
    this.lastTick = performance.now();
    const loop = (now: number) => {
      this.tick(now);
      this.rafId = requestAnimationFrame(loop);
    };
    this.rafId = requestAnimationFrame(loop);
  }

  private tick(now: number): void {
    if (!this.skin) {
      return;
    }
    const fps = this.skin.manifest.fps || 10;
    const frameDuration = 1000 / fps;
    if (now - this.lastTick < frameDuration) {
      return;
    }
    this.lastTick = now;

    const stateCfg = this.skin.manifest.states[this.state] ?? this.skin.manifest.states["idle"];
    const img = this.images.get(this.state) ?? this.images.get("idle");
    if (!stateCfg || !img) {
      return;
    }

    const fw = this.skin.manifest.frame_width;
    const fh = this.skin.manifest.frame_height;
    this.ctx.clearRect(0, 0, fw, fh);
    this.ctx.imageSmoothingEnabled = false;
    this.ctx.drawImage(img, this.frameIdx * fw, 0, fw, fh, 0, 0, fw, fh);

    this.frameIdx += 1;
    if (this.frameIdx >= stateCfg.frames) {
      if (stateCfg.loop) {
        this.frameIdx = 0;
        if (this.state === "idle") {
          this.idleLoops += 1;
          if (this.idleLoops >= 4) {
            this.setState("blink");
          }
        }
      } else {
        const next = (stateCfg.next as GremlinState | undefined) ?? "idle";
        this.setState(next);
      }
    }
  }

  private bindPointerEvents(): void {
    let downX = 0;
    let downY = 0;

    this.canvas.addEventListener("mousedown", (ev: MouseEvent) => {
      if (!this.isOpaqueAtClient(ev.clientX, ev.clientY)) {
        return;
      }
      this.dragging = true;
      downX = ev.clientX;
      downY = ev.clientY;
      this.dragOffsetX = ev.clientX - this.originX;
      this.dragOffsetY = ev.clientY - this.originY;
      this.setState("drag");
    });

    window.addEventListener("mousemove", (ev: MouseEvent) => {
      if (!this.dragging) {
        return;
      }
      this.setOrigin(ev.clientX - this.dragOffsetX, ev.clientY - this.dragOffsetY);
    });

    window.addEventListener("mouseup", (ev: MouseEvent) => {
      if (!this.dragging) {
        return;
      }
      this.dragging = false;
      this.setState("idle");
      const moved = Math.hypot(ev.clientX - downX, ev.clientY - downY);
      if (moved < 5) {
        this.onClickCallback?.();
      }
    });
  }
}
