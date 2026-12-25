import { DisposableBag } from "../lifecycle";
import { attachResizeHandles, type SizeBounds } from "./resize_controller";
import type { Rect } from "./snap_solver";
import type { PanelWidget, WindowHostContext } from "./widget";
import { createWindowShell, type WindowShell } from "./window_shell";

export type ExpandDirection = "up" | "down" | "left" | "right" | "center";

export interface OverlayPanelHandlers {
  readonly onLayoutChange?: () => void;
  readonly onSnapPreview?: (rawX: number, rawY: number) => { x: number; y: number } | null;
  readonly onDragDelta?: (dx: number, dy: number, detach: boolean) => void;
  readonly onPositionCommit?: (x: number, y: number) => void;
  readonly onResizeCommit?: (rect: Rect) => void;
  readonly getExpandDirection?: () => ExpandDirection;
}

export interface OverlayPanelOptions {
  readonly id: string;
  readonly defaultWidth?: number;
  readonly defaultHeight?: number;
  readonly bounds?: SizeBounds;
  readonly expandDirection?: ExpandDirection;
  readonly handlers?: OverlayPanelHandlers;
}

const DEFAULT_BOUNDS: SizeBounds = {
  minW: 360,
  minH: 260,
  maxW: 960,
  maxH: 820,
};

/**
 * Adjusts `el.style.left`/`top` when a panel's dimensions change from
 * `(prevW, prevH)` to `(nextW, nextH)` so the anchored edge or center stays put.
 */
export function applyExpansionAnchor(
  el: HTMLElement,
  prevW: number,
  prevH: number,
  nextW: number,
  nextH: number,
  direction: ExpandDirection,
): boolean {
  const dw = nextW - prevW;
  const dh = nextH - prevH;
  if (Math.abs(dw) < 0.5 && Math.abs(dh) < 0.5) {
    return false;
  }

  const rect = el.getBoundingClientRect();
  const curLeft = Number.isFinite(Number.parseFloat(el.style.left))
    ? Number.parseFloat(el.style.left)
    : rect.left;
  const curTop = Number.isFinite(Number.parseFloat(el.style.top))
    ? Number.parseFloat(el.style.top)
    : rect.top;

  let nextLeft = curLeft;
  let nextTop = curTop;

  if (direction === "up") {
    nextTop = curTop - dh;
  } else if (direction === "left") {
    nextLeft = curLeft - dw;
  } else if (direction === "center") {
    nextLeft = curLeft - dw / 2;
    nextTop = curTop - dh / 2;
  }

  const maxLeft = Math.max(8, window.innerWidth - nextW - 8);
  const maxTop = Math.max(8, window.innerHeight - nextH - 8);
  nextLeft = Math.max(8, Math.min(nextLeft, maxLeft));
  nextTop = Math.max(8, Math.min(nextTop, maxTop));

  el.style.left = `${Math.round(nextLeft)}px`;
  el.style.top = `${Math.round(nextTop)}px`;
  return true;
}

/**
 * Reusable borderless, draggable, resizable, theme-synced floating overlay panel
 * inside `#overlay-root` that hosts any `PanelWidget`.
 */
export class OverlayPanel {
  public readonly id: string;
  private pinnedPos: [number, number] | null = null;
  private dragging = false;
  private resizing = false;
  private mounted = false;
  private shell!: WindowShell;
  private bodyEl!: HTMLElement;
  private resizeHandle: { dispose: () => void; isResizing: () => boolean } | null = null;
  private resizeObserver: ResizeObserver | null = null;
  private bag = new DisposableBag();
  private lastSize: { w: number; h: number } | null = null;
  private suppressAnchorAdjust = false;
  private readonly bounds: SizeBounds;
  private readonly defaultWidth: number;
  private readonly defaultHeight: number;
  private readonly defaultExpandDirection: ExpandDirection;
  private readonly handlers: OverlayPanelHandlers;

  private readonly el: HTMLElement;
  private readonly widget: PanelWidget;

  constructor(el: HTMLElement, widget: PanelWidget, options: OverlayPanelOptions) {
    this.el = el;
    this.widget = widget;
    this.id = options.id;
    this.bounds = options.bounds ?? DEFAULT_BOUNDS;
    this.defaultWidth = options.defaultWidth ?? 640;
    this.defaultHeight = options.defaultHeight ?? 480;
    this.defaultExpandDirection = options.expandDirection ?? "down";
    this.handlers = options.handlers ?? {};

    this.el.className = "overlay-panel hidden";
    this.el.style.width = `${this.defaultWidth}px`;
    this.el.style.height = `${this.defaultHeight}px`;

    this.buildChrome();
    this.bindResizeHandles();
    this.bindExpansionObserver();
  }

  public isVisible(): boolean {
    return !this.el.classList.contains("hidden");
  }

  public isDragging(): boolean {
    return this.dragging;
  }

  public isResizing(): boolean {
    return this.resizing || (this.resizeHandle?.isResizing() ?? false);
  }

  public setPosition(x: number, y: number): void {
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : this.defaultWidth;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : this.defaultHeight;
    const clampedX = Math.max(8, Math.min(x, window.innerWidth - w - 8));
    const clampedY = Math.max(8, Math.min(y, window.innerHeight - h - 8));
    this.pinnedPos = [clampedX, clampedY];
    this.el.style.left = `${Math.round(clampedX)}px`;
    this.el.style.top = `${Math.round(clampedY)}px`;
  }

  public anchorNear(anchorRect?: DOMRect | null): void {
    if (this.dragging) {
      return;
    }
    if (this.pinnedPos) {
      this.setPosition(this.pinnedPos[0], this.pinnedPos[1]);
      return;
    }
    const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : this.defaultWidth;
    const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : this.defaultHeight;
    let left = Math.round((window.innerWidth - w) / 2);
    let top = Math.round((window.innerHeight - h) / 2);
    if (anchorRect) {
      const rightCandidate = Math.round(anchorRect.right);
      if (rightCandidate + w <= window.innerWidth - 8) {
        left = rightCandidate;
        top = Math.max(8, Math.min(Math.round(anchorRect.top), window.innerHeight - h - 8));
      } else if (anchorRect.left - w >= 8) {
        left = Math.round(anchorRect.left - w);
        top = Math.max(8, Math.min(Math.round(anchorRect.top), window.innerHeight - h - 8));
      }
    }
    this.setPosition(left, top);
  }

  public async open(anchorRect?: DOMRect | null): Promise<void> {
    if (!this.mounted) {
      const ctx: WindowHostContext = {
        mode: "docked",
        close: async () => {
          await this.close();
        },
        setTitle: (title: string) => {
          this.shell.setTitle(title);
          return Promise.resolve();
        },
        setBusy: (busy: boolean) => {
          this.el.dataset.busy = busy ? "true" : "false";
        },
      };
      await this.widget.mount(this.bodyEl, ctx);
      this.mounted = true;
    }
    this.suppressAnchorAdjust = true;
    this.el.classList.remove("hidden");
    this.anchorNear(anchorRect);
    const r = this.el.getBoundingClientRect();
    this.lastSize = { w: r.width, h: r.height };
    this.suppressAnchorAdjust = false;
    this.handlers.onLayoutChange?.();
  }

  public async requestClose(): Promise<void> {
    if (!this.isVisible()) {
      return;
    }
    if (this.widget.onCloseRequested) {
      const allowed = await this.widget.onCloseRequested();
      if (!allowed) {
        return;
      }
    }
    await this.close();
  }

  public async close(): Promise<void> {
    if (!this.isVisible()) {
      return;
    }
    this.el.classList.add("hidden");
    if (this.mounted) {
      await this.widget.dispose();
      this.bodyEl.innerHTML = "";
      this.mounted = false;
    }
    this.handlers.onLayoutChange?.();
  }

  public async toggle(anchorRect?: DOMRect | null): Promise<void> {
    if (this.isVisible()) {
      await this.close();
    } else {
      await this.open(anchorRect);
    }
  }

  private buildChrome(): void {
    this.el.innerHTML = "";
    this.shell = createWindowShell({
      mode: "docked",
      title: this.widget.displayTitle ?? this.widget.defaultTitle,
      icon: this.widget.icon?.(),
      onClose: () => void this.requestClose(),
    });
    this.bindDrag(this.shell.titlebarEl, this.shell.closeBtn);
    this.bodyEl = this.shell.bodyEl;
    this.el.appendChild(this.shell.rootEl);
  }

  private bindDrag(handle: HTMLElement, closeBtn: HTMLElement): void {
    let startX = 0;
    let startY = 0;
    let origLeft = 0;
    let origTop = 0;
    let dragDetach = false;

    this.bag.listen(handle, "mousedown", (ev: MouseEvent) => {
      if (ev.target === closeBtn || ev.button !== 0) {
        return;
      }
      ev.preventDefault();
      this.dragging = true;
      dragDetach = ev.altKey;
      const rect = this.el.getBoundingClientRect();
      startX = ev.clientX;
      startY = ev.clientY;
      origLeft = rect.left;
      origTop = rect.top;
      this.handlers.onLayoutChange?.();
    });

    this.bag.listen(window, "mousemove", (ev: MouseEvent) => {
      if (!this.dragging) {
        return;
      }
      const w = this.el.offsetWidth > 0 ? this.el.offsetWidth : this.defaultWidth;
      const h = this.el.offsetHeight > 0 ? this.el.offsetHeight : this.defaultHeight;
      const prevLeft = this.pinnedPos ? this.pinnedPos[0] : origLeft;
      const prevTop = this.pinnedPos ? this.pinnedPos[1] : origTop;
      let nextLeft = Math.round(
        Math.max(8, Math.min(origLeft + (ev.clientX - startX), window.innerWidth - w - 8)),
      );
      let nextTop = Math.round(
        Math.max(8, Math.min(origTop + (ev.clientY - startY), window.innerHeight - h - 8)),
      );
      const snapped = this.handlers.onSnapPreview?.(nextLeft, nextTop);
      if (snapped) {
        nextLeft = Math.round(snapped.x);
        nextTop = Math.round(snapped.y);
      }
      this.pinnedPos = [nextLeft, nextTop];
      this.el.style.left = `${nextLeft}px`;
      this.el.style.top = `${nextTop}px`;
      const dx = nextLeft - prevLeft;
      const dy = nextTop - prevTop;
      if (dx !== 0 || dy !== 0) {
        this.handlers.onDragDelta?.(dx, dy, dragDetach);
      }
      this.handlers.onLayoutChange?.();
    });

    this.bag.listen(window, "mouseup", () => {
      if (!this.dragging) {
        return;
      }
      this.dragging = false;
      dragDetach = false;
      if (this.pinnedPos) {
        this.handlers.onPositionCommit?.(
          Math.round(this.pinnedPos[0]),
          Math.round(this.pinnedPos[1]),
        );
      }
      this.handlers.onLayoutChange?.();
    });
  }

  private bindResizeHandles(): void {
    this.resizeHandle = attachResizeHandles(this.el, {
      bounds: this.bounds,
      getRect: () => {
        const r = this.el.getBoundingClientRect();
        const x = Number.parseFloat(this.el.style.left);
        const y = Number.parseFloat(this.el.style.top);
        return {
          x: Number.isFinite(x) ? x : r.left,
          y: Number.isFinite(y) ? y : r.top,
          w: r.width,
          h: r.height,
        };
      },
      onResizeStart: () => {
        this.resizing = true;
        this.handlers.onLayoutChange?.();
      },
      onResize: (next) => {
        this.suppressAnchorAdjust = true;
        this.pinnedPos = [next.x, next.y];
        this.el.style.left = `${Math.round(next.x)}px`;
        this.el.style.top = `${Math.round(next.y)}px`;
        this.el.style.width = `${Math.round(next.w)}px`;
        this.el.style.height = `${Math.round(next.h)}px`;
        this.lastSize = { w: next.w, h: next.h };
        this.suppressAnchorAdjust = false;
        this.handlers.onLayoutChange?.();
      },
      onResizeEnd: (finalRect) => {
        this.resizing = false;
        this.suppressAnchorAdjust = false;
        this.handlers.onResizeCommit?.(finalRect);
        this.handlers.onLayoutChange?.();
      },
    });
  }

  private bindExpansionObserver(): void {
    if (typeof ResizeObserver === "undefined") {
      return;
    }
    this.resizeObserver = new ResizeObserver((entries) => {
      this.handleObservedResize(entries);
    });
    this.resizeObserver.observe(this.el);
  }

  private handleObservedResize(entries: ResizeObserverEntry[]): void {
    if (!this.isVisible() || this.suppressAnchorAdjust || this.dragging || !entries[0]) {
      return;
    }
    const r = this.el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) {
      return;
    }
    if (this.lastSize) {
      const dir = this.handlers.getExpandDirection?.() ?? this.defaultExpandDirection;
      const moved = applyExpansionAnchor(
        this.el,
        this.lastSize.w,
        this.lastSize.h,
        r.width,
        r.height,
        dir,
      );
      if (moved) {
        const x = Number.parseFloat(this.el.style.left);
        const y = Number.parseFloat(this.el.style.top);
        if (Number.isFinite(x) && Number.isFinite(y)) {
          this.pinnedPos = [x, y];
        }
        this.handlers.onLayoutChange?.();
      }
    }
    this.lastSize = { w: r.width, h: r.height };
  }

  public dispose(): void {
    this.resizeObserver?.disconnect();
    this.resizeHandle?.dispose();
    this.bag.dispose();
  }
}
