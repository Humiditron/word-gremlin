/*
######################################################
||                                                  ||
||  File:       hit_sync.ts                         ||
||  Abstract:   RAF-coalesced hit-region sync.      ||
||  Date:       12/28/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import type { HitRect } from "../types";

export interface HitRegionSyncOptions {
  readonly isHidden: () => boolean;
  readonly isDragging: () => boolean;
  readonly getRects: () => HitRect[];
  readonly sendHitRegion: (rects: HitRect[], dragging: boolean) => void;
  readonly scheduleFrame?: (cb: () => void) => number;
}

/**
 * Builds a deterministic integer-rounded signature for a set of hit rectangles
 * and drag state so unchanged frames skip redundant IPC updates.
 */
export function buildHitSignature(rects: readonly HitRect[], anyDragging: boolean): string {
  const body = rects
    .map(
      (r) => `${Math.round(r.x)},${Math.round(r.y)},${Math.round(r.width)},${Math.round(r.height)}`,
    )
    .join(";");
  return `${anyDragging ? 1 : 0}|${body}`;
}

/**
 * Creates a requestAnimationFrame-coalesced hit-region synchronizer shared
 * between the mascot window (`main.ts`) and panels window (`panels.ts`).
 */
export function createHitRegionSync(options: HitRegionSyncOptions): () => void {
  const schedule = options.scheduleFrame ?? ((cb: () => void) => requestAnimationFrame(cb));
  let hitSyncRaf: number | null = null;
  let lastHitSignature = "";
  let wasDragging = false;

  const flush = (): void => {
    if (options.isHidden()) {
      if (lastHitSignature === "hidden") {
        return;
      }
      lastHitSignature = "hidden";
      options.sendHitRegion([], false);
      return;
    }

    const anyDragging = options.isDragging();
    if (anyDragging && wasDragging) {
      return;
    }
    wasDragging = anyDragging;

    const rects = options.getRects();
    const sig = buildHitSignature(rects, anyDragging);
    if (sig === lastHitSignature) {
      return;
    }
    lastHitSignature = sig;
    options.sendHitRegion(rects, anyDragging);
  };

  return () => {
    if (hitSyncRaf !== null) {
      return;
    }
    hitSyncRaf = schedule(() => {
      hitSyncRaf = null;
      flush();
    });
  };
}
