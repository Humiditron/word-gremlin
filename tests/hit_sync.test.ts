/*
######################################################
||                                                  ||
||  File:       hit_sync.test.ts                    ||
||  Abstract:   Unit tests for hit_sync.ts.         ||
||  Date:       12/28/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type { HitRect } from "../ui/types.ts";
import { buildHitSignature, createHitRegionSync } from "../ui/windowing/hit_sync.ts";

describe("hit_sync", () => {
  it("builds deterministic integer-rounded hit signatures", () => {
    const rects: HitRect[] = [{ x: 10.4, y: 20.6, width: 100.2, height: 50.8 }];
    assert.equal(buildHitSignature(rects, false), "0|10,21,100,51");
    assert.equal(buildHitSignature(rects, true), "1|10,21,100,51");
  });

  it("coalesces multiple calls within a single frame and deduplicates identical rects", () => {
    const sent: Array<{ rects: HitRect[]; dragging: boolean }> = [];
    const queue: Array<() => void> = [];
    const currentRects: HitRect[] = [{ x: 0, y: 0, width: 80, height: 40 }];

    const sync = createHitRegionSync({
      isHidden: () => false,
      isDragging: () => false,
      getRects: () => [...currentRects],
      sendHitRegion: (rects, dragging) => {
        sent.push({ rects, dragging });
      },
      scheduleFrame: (cb) => {
        queue.push(cb);
        return queue.length;
      },
    });

    // Multiple triggers before the frame fires coalesce into one IPC send.
    sync();
    sync();
    assert.equal(queue.length, 1);
    queue.shift()?.();
    assert.equal(sent.length, 1);

    // Identical rects on the next frame are deduplicated.
    sync();
    queue.shift()?.();
    assert.equal(sent.length, 1);
  });

  it("clears hit region once when hidden and suppresses repeated dragging sends", () => {
    const sent: Array<{ rects: HitRect[]; dragging: boolean }> = [];
    const queue: Array<() => void> = [];
    let hidden = false;
    let dragging = true;

    const sync = createHitRegionSync({
      isHidden: () => hidden,
      isDragging: () => dragging,
      getRects: () => [{ x: 5, y: 5, width: 40, height: 40 }],
      sendHitRegion: (rects, isDragging) => {
        sent.push({ rects, dragging: isDragging });
      },
      scheduleFrame: (cb) => {
        queue.push(cb);
        return queue.length;
      },
    });

    // First dragging frame sends once; consecutive dragging frame is suppressed.
    sync();
    queue.shift()?.();
    sync();
    queue.shift()?.();
    assert.equal(sent.length, 1);
    assert.equal(sent[0]?.dragging, true);

    // Transition to hidden sends empty rects once; second hidden frame is deduplicated.
    hidden = true;
    dragging = false;
    sync();
    queue.shift()?.();
    sync();
    queue.shift()?.();
    assert.equal(sent.length, 2);
    assert.deepEqual(sent[1], { rects: [], dragging: false });
  });
});
