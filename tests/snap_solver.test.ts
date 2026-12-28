/*
######################################################
||                                                  ||
||  File:       snap_solver.test.ts                 ||
||  Abstract:   Window snap solver unit tests.      ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  computeClusterBounds,
  detectSnapBond,
  MAX_SNAP_FIELD_PX,
  MIN_SNAP_FIELD_PX,
  propagateResizeBonds,
  type Rect,
  resolveSnapBond,
  SNAP_THRESHOLD_PX,
  type SnapBond,
  type SnapNode,
  solveNodeSnap,
  solveSnap,
  translateCluster,
  wouldCreateCycle,
} from "../ui/windowing/snap_solver.ts";

describe("snap_solver", () => {
  describe("computeClusterBounds", () => {
    it("computes the AABB union of multiple nodes", () => {
      const members: SnapNode[] = [
        {
          id: "a",
          bounds: { x: 100, y: 200, w: 300, h: 150 },
          fieldRadiusPx: 12,
          activeEdges: ["right"],
        },
        {
          id: "b",
          bounds: { x: 400, y: 180, w: 250, h: 400 },
          fieldRadiusPx: 12,
          activeEdges: ["left"],
        },
      ];
      assert.deepEqual(computeClusterBounds(members), {
        x: 100,
        y: 180,
        w: 550,
        h: 400,
      });
    });

    it("throws RangeError on empty member list", () => {
      assert.throws(() => computeClusterBounds([]), RangeError);
    });
  });

  describe("solveSnap", () => {
    it("snaps X and Y independently within threshold and picks closest edge", () => {
      const target: Rect = { x: 100, y: 100, w: 200, h: 200 };
      const candidate: Rect = { x: 308, y: 105, w: 150, h: 150 };
      const res = solveSnap(candidate, [target], SNAP_THRESHOLD_PX);
      assert.deepEqual(res, { x: 300, y: 100, snappedX: true, snappedY: true });
    });

    it("does not snap when edges exceed threshold", () => {
      const target: Rect = { x: 100, y: 100, w: 200, h: 200 };
      const candidate: Rect = { x: 320, y: 130, w: 150, h: 150 };
      const res = solveSnap(candidate, [target], SNAP_THRESHOLD_PX);
      assert.deepEqual(res, { x: 320, y: 130, snappedX: false, snappedY: false });
    });

    it("rejects out-of-range thresholds", () => {
      const rect: Rect = { x: 0, y: 0, w: 100, h: 100 };
      assert.throws(() => solveSnap(rect, [], MIN_SNAP_FIELD_PX - 1), RangeError);
      assert.throws(() => solveSnap(rect, [], MAX_SNAP_FIELD_PX + 1), RangeError);
      assert.throws(() => solveSnap(rect, [], Number.NaN), RangeError);
    });
  });

  describe("solveNodeSnap", () => {
    it("uses max(candidate.fieldRadiusPx, target.fieldRadiusPx) and skips self", () => {
      const candidate: SnapNode = {
        id: "chat",
        bounds: { x: 318, y: 100, w: 200, h: 300 },
        fieldRadiusPx: 8,
        activeEdges: ["left"],
      };
      const target: SnapNode = {
        id: "settings",
        bounds: { x: 100, y: 100, w: 200, h: 300 },
        fieldRadiusPx: 20,
        activeEdges: ["right"],
      };
      const res = solveNodeSnap(candidate, [candidate, target]);
      assert.equal(res.snappedX, true);
      assert.equal(res.x, 300);
      assert.equal(res.matchedTargetId, "settings");
    });
  });

  describe("resolveSnapBond", () => {
    const anchor: Rect = { x: 200, y: 200, w: 300, h: 400 };
    const child: Rect = { x: 0, y: 0, w: 200, h: 100 };

    it("computes all four cardinal edges with cross-axis alignment", () => {
      assert.deepEqual(resolveSnapBond({ anchor, child, edge: "top", gapPx: 6, align: "center" }), {
        x: 250,
        y: 94,
        detached: false,
      });
      assert.deepEqual(resolveSnapBond({ anchor, child, edge: "bottom", gapPx: 4, align: "end" }), {
        x: 300,
        y: 604,
        detached: false,
      });
      assert.deepEqual(resolveSnapBond({ anchor, child, edge: "left", gapPx: 0, align: "start" }), {
        x: 0,
        y: 200,
        detached: false,
      });
      assert.deepEqual(
        resolveSnapBond({ anchor, child, edge: "right", gapPx: 8, align: "center" }),
        { x: 508, y: 350, detached: false },
      );
    });

    it("marks bond detached when workArea clamping forces overlap", () => {
      const workArea: Rect = { x: 0, y: 0, w: 1920, h: 1080 };
      const topAnchor: Rect = { x: 200, y: 40, w: 300, h: 400 };
      const res = resolveSnapBond({
        anchor: topAnchor,
        child,
        edge: "top",
        gapPx: 6,
        workArea,
        align: "start",
      });
      assert.equal(res.y, 0);
      assert.equal(res.detached, true);
    });

    it("throws RangeError for negative or non-finite gapPx", () => {
      assert.throws(() => resolveSnapBond({ anchor, child, edge: "right", gapPx: -1 }), RangeError);
      assert.throws(
        () => resolveSnapBond({ anchor, child, edge: "right", gapPx: Number.POSITIVE_INFINITY }),
        RangeError,
      );
    });
  });

  describe("wouldCreateCycle", () => {
    it("detects self-loops, direct cycles, and transitive cycles", () => {
      const bonds: SnapBond[] = [
        { anchorId: "a", childId: "b", edge: "right", gapPx: 0 },
        { anchorId: "b", childId: "c", edge: "bottom", gapPx: 0 },
      ];
      assert.equal(wouldCreateCycle(bonds, "a", "a"), true);
      assert.equal(wouldCreateCycle(bonds, "b", "a"), true);
      assert.equal(wouldCreateCycle(bonds, "c", "a"), true);
      assert.equal(wouldCreateCycle(bonds, "a", "d"), false);
      assert.equal(wouldCreateCycle(bonds, "c", "d"), false);
    });
  });

  describe("detectSnapBond", () => {
    it("detects flush cardinal bond when perpendicular overlap is positive", () => {
      const anchor: Rect = { x: 100, y: 100, w: 300, h: 400 };
      const rightChild: Rect = { x: 404, y: 150, w: 250, h: 300 };
      assert.deepEqual(
        detectSnapBond({
          anchorId: "chat",
          anchorRect: anchor,
          childId: "settings",
          childRect: rightChild,
        }),
        {
          anchorId: "chat",
          childId: "settings",
          edge: "right",
          gapPx: 4,
        },
      );
    });

    it("returns null when perpendicular overlap is zero or self-bonding", () => {
      const anchor: Rect = { x: 100, y: 100, w: 300, h: 400 };
      const nonOverlapping: Rect = { x: 400, y: 600, w: 200, h: 100 };
      assert.equal(
        detectSnapBond({
          anchorId: "chat",
          anchorRect: anchor,
          childId: "settings",
          childRect: nonOverlapping,
        }),
        null,
      );
      assert.equal(
        detectSnapBond({
          anchorId: "chat",
          anchorRect: anchor,
          childId: "chat",
          childRect: anchor,
        }),
        null,
      );
    });
  });

  describe("propagateResizeBonds", () => {
    it("propagates resize through multi-hop DAG and detaches overlapping bonds", () => {
      const rects: Record<string, Rect> = {
        chat: { x: 100, y: 200, w: 350, h: 400 },
        settings: { x: 400, y: 200, w: 250, h: 400 },
        bench: { x: 650, y: 200, w: 200, h: 200 },
        bubble: { x: 100, y: 50, w: 300, h: 120 },
      };
      const bonds: SnapBond[] = [
        { anchorId: "chat", childId: "settings", edge: "right", gapPx: 0, align: "start" },
        { anchorId: "settings", childId: "bench", edge: "right", gapPx: 4, align: "start" },
        { anchorId: "chat", childId: "bubble", edge: "top", gapPx: 6, align: "start" },
      ];
      // Shrink workArea top so bubble cannot fit above chat (y=200 - 120 - 6 = 74 < 100)
      const workArea: Rect = { x: 0, y: 100, w: 1920, h: 980 };
      const { nextRects, activeBonds, detachedBonds } = propagateResizeBonds({
        rects,
        bonds,
        resizedAnchorId: "chat",
        workArea,
      });
      assert.equal(nextRects.settings.x, 450);
      assert.equal(nextRects.bench.x, 704);
      assert.equal(activeBonds.length, 2);
      assert.equal(detachedBonds.length, 1);
      assert.equal(detachedBonds[0].childId, "bubble");
    });
  });

  describe("translateCluster", () => {
    const rects: Record<string, Rect> = {
      a: { x: 100, y: 100, w: 200, h: 200 },
      b: { x: 300, y: 100, w: 200, h: 200 },
      c: { x: 700, y: 100, w: 200, h: 200 },
    };
    const bonds: SnapBond[] = [{ anchorId: "a", childId: "b", edge: "right", gapPx: 0 }];

    it("translates all connected cluster members by (dx, dy) while leaving unbonded windows alone", () => {
      const { nextRects, activeBonds } = translateCluster({
        rects,
        bonds,
        draggedId: "b",
        dx: 25,
        dy: -10,
      });
      assert.equal(nextRects.a.x, 125);
      assert.equal(nextRects.a.y, 90);
      assert.equal(nextRects.b.x, 325);
      assert.equal(nextRects.b.y, 90);
      assert.equal(nextRects.c.x, 700);
      assert.equal(activeBonds.length, 1);
    });

    it("detaches dragged window when detachDragged is true (Alt-drag)", () => {
      const { nextRects, activeBonds } = translateCluster({
        rects,
        bonds,
        draggedId: "b",
        dx: 50,
        dy: 0,
        detachDragged: true,
      });
      assert.equal(nextRects.a.x, 100);
      assert.equal(nextRects.b.x, 350);
      assert.equal(activeBonds.length, 0);
    });
  });
});
