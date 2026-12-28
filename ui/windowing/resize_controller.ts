/*
######################################################
||                                                  ||
||  File:       resize_controller.ts                ||
||  Abstract:   Pointer-capture resize handles.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import type { Rect } from "./snap_solver";

export type ResizeHandle =
  "top" | "bottom" | "left" | "right" | "top-left" | "top-right" | "bottom-left" | "bottom-right";

export interface SizeBounds {
  readonly minW: number;
  readonly minH: number;
  readonly maxW: number;
  readonly maxH: number;
}

export const ALL_RESIZE_HANDLES: readonly ResizeHandle[] = [
  "top",
  "bottom",
  "left",
  "right",
  "top-left",
  "top-right",
  "bottom-left",
  "bottom-right",
];

export interface ApplyResizeDeltaOptions {
  readonly rect: Rect;
  readonly handle: ResizeHandle;
  readonly dx: number;
  readonly dy: number;
  readonly bounds: SizeBounds;
}

/**
 * Applies pointer delta `(dx, dy)` for any cardinal or dual-axis resize handle.
 * Clamps size to `bounds` before adjusting origin so opposite edges stay pinned.
 */
export function applyResizeDelta(options: ApplyResizeDeltaOptions): Rect {
  const { rect, handle, dx, dy, bounds } = options;
  let { x, y, w, h } = rect;
  const right = x + w;
  const bottom = y + h;

  const growLeft = handle === "left" || handle === "top-left" || handle === "bottom-left";
  const growRight = handle === "right" || handle === "top-right" || handle === "bottom-right";
  const growTop = handle === "top" || handle === "top-left" || handle === "top-right";
  const growBottom = handle === "bottom" || handle === "bottom-left" || handle === "bottom-right";

  if (growRight) {
    w = Math.min(bounds.maxW, Math.max(bounds.minW, w + dx));
  } else if (growLeft) {
    w = Math.min(bounds.maxW, Math.max(bounds.minW, w - dx));
    x = right - w;
  }

  if (growBottom) {
    h = Math.min(bounds.maxH, Math.max(bounds.minH, h + dy));
  } else if (growTop) {
    h = Math.min(bounds.maxH, Math.max(bounds.minH, h - dy));
    y = bottom - h;
  }

  return { x, y, w, h };
}

export interface ResizeControllerOptions {
  readonly bounds: SizeBounds;
  readonly getBounds?: () => SizeBounds;
  readonly handles?: readonly ResizeHandle[];
  readonly getRect: () => Rect;
  readonly onResizeStart?: (handle: ResizeHandle) => void;
  readonly onResize: (nextRect: Rect, handle: ResizeHandle) => void;
  readonly onResizeEnd?: (finalRect: Rect, handle: ResizeHandle) => void;
}

export interface ResizeHandleController {
  dispose: () => void;
  isResizing: () => boolean;
}

/**
 * Mounts 8-handle (or custom subset) pointer-capture resize handles onto a positioned
 * DOM panel element. Returns a `dispose()` callback that removes all handles and listeners.
 */
export function attachResizeHandles(
  el: HTMLElement,
  options: ResizeControllerOptions,
): ResizeHandleController {
  const handles = options.handles ?? ALL_RESIZE_HANDLES;
  const nodes: HTMLElement[] = [];
  const controller = new AbortController();
  const listenerOpts = { signal: controller.signal };
  let resizing = false;

  for (const handle of handles) {
    const grip = document.createElement("div");
    grip.className = "wg-resize-handle";
    grip.dataset.handle = handle;
    grip.setAttribute("aria-hidden", "true");

    let startX = 0;
    let startY = 0;
    let startRect: Rect | null = null;
    let activeBounds: SizeBounds = options.bounds;
    let activePointerId: number | null = null;

    const onPointerDown = (ev: PointerEvent) => {
      if (ev.button !== 0) {
        return;
      }
      ev.preventDefault();
      ev.stopPropagation();
      startX = ev.clientX;
      startY = ev.clientY;
      startRect = options.getRect();
      activeBounds = options.getBounds?.() ?? options.bounds;
      activePointerId = ev.pointerId;
      resizing = true;
      grip.setPointerCapture(ev.pointerId);
      options.onResizeStart?.(handle);
    };

    const onPointerMove = (ev: PointerEvent) => {
      if (activePointerId !== ev.pointerId || !startRect) {
        return;
      }
      ev.preventDefault();
      const nextRect = applyResizeDelta({
        rect: startRect,
        handle,
        dx: ev.clientX - startX,
        dy: ev.clientY - startY,
        bounds: activeBounds,
      });
      options.onResize(nextRect, handle);
    };

    const endDrag = (ev: PointerEvent) => {
      if (activePointerId !== ev.pointerId || !startRect) {
        return;
      }
      const finalRect = applyResizeDelta({
        rect: startRect,
        handle,
        dx: ev.clientX - startX,
        dy: ev.clientY - startY,
        bounds: activeBounds,
      });
      if (grip.hasPointerCapture(ev.pointerId)) {
        grip.releasePointerCapture(ev.pointerId);
      }
      activePointerId = null;
      startRect = null;
      resizing = false;
      options.onResizeEnd?.(finalRect, handle);
    };

    grip.addEventListener("pointerdown", onPointerDown, listenerOpts);
    grip.addEventListener("pointermove", onPointerMove, listenerOpts);
    grip.addEventListener("pointerup", endDrag, listenerOpts);
    grip.addEventListener("pointercancel", endDrag, listenerOpts);
    el.appendChild(grip);
    nodes.push(grip);
  }

  return {
    isResizing: () => resizing,
    dispose: () => {
      resizing = false;
      controller.abort();
      for (const n of nodes) {
        n.remove();
      }
    },
  };
}
