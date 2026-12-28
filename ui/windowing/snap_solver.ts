/*
######################################################
||                                                  ||
||  File:       snap_solver.ts                      ||
||  Abstract:   Magnetic edge & bond DAG solver.    ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

export type SnapEdge = "top" | "bottom" | "left" | "right";
export type SnapCrossAlign = "none" | "start" | "end" | "center";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface SnapNode {
  readonly id: string;
  readonly bounds: Rect;
  readonly fieldRadiusPx: number;
  readonly activeEdges: readonly SnapEdge[];
}

export interface SnapBond {
  readonly anchorId: string;
  readonly childId: string;
  readonly edge: SnapEdge;
  readonly gapPx: number;
  readonly align?: SnapCrossAlign;
}

export interface SnapCluster extends SnapNode {
  readonly members: readonly SnapNode[];
  readonly bonds: readonly SnapBond[];
}

export const MIN_SNAP_FIELD_PX = 6;
export const MAX_SNAP_FIELD_PX = 24;
export const SNAP_THRESHOLD_PX = 12; // T_snap (px)
export const SNAP_RELEASE_PX = 18; // T_release = 1.5 * T_snap (px)

function assertValidField(radiusPx: number): void {
  if (!Number.isFinite(radiusPx) || radiusPx < MIN_SNAP_FIELD_PX || radiusPx > MAX_SNAP_FIELD_PX) {
    throw new RangeError(
      `Snap threshold out of rated range [${MIN_SNAP_FIELD_PX}, ${MAX_SNAP_FIELD_PX}] px: ${radiusPx}`,
    );
  }
}

/**
 * Computes the axis-aligned bounding box (AABB) union of all cluster members.
 */
export function computeClusterBounds(members: readonly SnapNode[]): Rect {
  if (members.length === 0) {
    throw new RangeError("SnapCluster must contain at least one member node");
  }
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const m of members) {
    minX = Math.min(minX, m.bounds.x);
    minY = Math.min(minY, m.bounds.y);
    maxX = Math.max(maxX, m.bounds.x + m.bounds.w);
    maxY = Math.max(maxY, m.bounds.y + m.bounds.h);
  }
  return { x: minX, y: minY, w: maxX - minX, h: maxY - minY };
}

/**
 * Resolves magnetic edge snapping for `candidate` against `targets`.
 * Evaluates X and Y independently; picks minimum distance <= threshold.
 * Equation: engage iff |a - b| <= threshold.
 */
export function solveSnap(
  candidate: Rect,
  targets: readonly Rect[],
  thresholdPx: number = SNAP_THRESHOLD_PX,
): { x: number; y: number; snappedX: boolean; snappedY: boolean } {
  assertValidField(thresholdPx);

  let bestDx: number | null = null;
  let bestDy: number | null = null;

  const tryAxis = (delta: number, current: number | null): number | null => {
    const abs = Math.abs(delta);
    if (abs > thresholdPx) {
      return current;
    }
    if (current === null || abs < Math.abs(current)) {
      return delta;
    }
    return current;
  };

  for (const t of targets) {
    // Horizontal edge pairs: left-left, left-right, right-left, right-right
    bestDx = tryAxis(t.x - candidate.x, bestDx);
    bestDx = tryAxis(t.x + t.w - candidate.x, bestDx);
    bestDx = tryAxis(t.x - (candidate.x + candidate.w), bestDx);
    bestDx = tryAxis(t.x + t.w - (candidate.x + candidate.w), bestDx);

    // Vertical edge pairs: top-top, top-bottom, bottom-top, bottom-bottom
    bestDy = tryAxis(t.y - candidate.y, bestDy);
    bestDy = tryAxis(t.y + t.h - candidate.y, bestDy);
    bestDy = tryAxis(t.y - (candidate.y + candidate.h), bestDy);
    bestDy = tryAxis(t.y + t.h - (candidate.y + candidate.h), bestDy);
  }

  return {
    x: bestDx !== null ? candidate.x + bestDx : candidate.x,
    y: bestDy !== null ? candidate.y + bestDy : candidate.y,
    snappedX: bestDx !== null,
    snappedY: bestDy !== null,
  };
}

/**
 * Resolves magnetic snapping between polymorphic `SnapNode`s using
 * `effective_field = max(candidate.fieldRadiusPx, target.fieldRadiusPx)`.
 */
function isCloserDelta(current: number | null, candidateDelta: number): boolean {
  return current === null || Math.abs(candidateDelta) < Math.abs(current);
}

export function solveNodeSnap(
  candidate: SnapNode,
  targets: readonly SnapNode[],
): { x: number; y: number; snappedX: boolean; snappedY: boolean; matchedTargetId: string | null } {
  assertValidField(candidate.fieldRadiusPx);
  let bestDx: number | null = null;
  let bestDy: number | null = null;
  let matchedTargetId: string | null = null;

  for (const target of targets) {
    if (target.id === candidate.id) {
      continue;
    }
    assertValidField(target.fieldRadiusPx);
    const effectiveField = Math.max(candidate.fieldRadiusPx, target.fieldRadiusPx);
    const solved = solveSnap(candidate.bounds, [target.bounds], effectiveField);
    const dx = solved.x - candidate.bounds.x;
    const dy = solved.y - candidate.bounds.y;

    if (solved.snappedX && isCloserDelta(bestDx, dx)) {
      bestDx = dx;
      matchedTargetId = target.id;
    }
    if (solved.snappedY && isCloserDelta(bestDy, dy)) {
      bestDy = dy;
      matchedTargetId = target.id;
    }
  }

  return {
    x: bestDx !== null ? candidate.bounds.x + bestDx : candidate.bounds.x,
    y: bestDy !== null ? candidate.bounds.y + bestDy : candidate.bounds.y,
    snappedX: bestDx !== null,
    snappedY: bestDy !== null,
    matchedTargetId,
  };
}

/**
 * Recomputes a bonded child window's origin after its anchor moves or resizes.
 * - top:    y = anchor.y - child.h - gapPx (expands up with anchor.y)
 * - bottom: y = anchor.y + anchor.h + gapPx (expands down with anchor.h)
 * - left:   x = anchor.x - child.w - gapPx (expands left with anchor.x)
 * - right:  x = anchor.x + anchor.w + gapPx (expands right with anchor.w)
 * Optional `align` tracks the cross axis ("start" | "end" | "center").
 * Returns `detached: true` if clamping to `workArea` would force overlap.
 */
function alignCrossAxis(
  anchorStart: number,
  anchorSize: number,
  childSize: number,
  align: SnapCrossAlign,
  fallback: number,
): number {
  if (align === "start") {
    return anchorStart;
  }
  if (align === "end") {
    return anchorStart + anchorSize - childSize;
  }
  if (align === "center") {
    return anchorStart + (anchorSize - childSize) / 2;
  }
  return fallback;
}

function bondOverlapsAnchor(
  anchor: Rect,
  child: Rect,
  edge: SnapEdge,
  clampedX: number,
  clampedY: number,
): boolean {
  if (edge === "top") {
    return clampedY + child.h > anchor.y;
  }
  if (edge === "bottom") {
    return clampedY < anchor.y + anchor.h;
  }
  if (edge === "left") {
    return clampedX + child.w > anchor.x;
  }
  return clampedX < anchor.x + anchor.w;
}

export interface ResolveSnapBondOptions {
  readonly anchor: Rect;
  readonly child: Rect;
  readonly edge: SnapEdge;
  readonly gapPx: number;
  readonly workArea?: Rect | undefined;
  readonly align?: SnapCrossAlign | undefined;
}

export function resolveSnapBond(options: ResolveSnapBondOptions): {
  x: number;
  y: number;
  detached: boolean;
} {
  const { anchor, child, edge, gapPx, workArea, align = "none" } = options;
  if (!Number.isFinite(gapPx) || gapPx < 0) {
    throw new RangeError(`Snap bond gap must be >= 0 px: ${gapPx}`);
  }

  const isVertical = edge === "top" || edge === "bottom";
  const x = isVertical
    ? alignCrossAxis(anchor.x, anchor.w, child.w, align, child.x)
    : edge === "left"
      ? anchor.x - child.w - gapPx
      : anchor.x + anchor.w + gapPx;
  const y = !isVertical
    ? alignCrossAxis(anchor.y, anchor.h, child.h, align, child.y)
    : edge === "top"
      ? anchor.y - child.h - gapPx
      : anchor.y + anchor.h + gapPx;

  if (!workArea) {
    return { x, y, detached: false };
  }
  const clampedX = Math.max(workArea.x, Math.min(x, workArea.x + workArea.w - child.w));
  const clampedY = Math.max(workArea.y, Math.min(y, workArea.y + workArea.h - child.h));
  const detached = bondOverlapsAnchor(anchor, child, edge, clampedX, clampedY);
  return { x: clampedX, y: clampedY, detached };
}

/**
 * Returns true if adding `anchorId -> childId` would create a cycle in the bond DAG.
 */
export function wouldCreateCycle(
  bonds: readonly SnapBond[],
  anchorId: string,
  childId: string,
): boolean {
  if (anchorId === childId) {
    return true;
  }
  const childrenByAnchor = new Map<string, string[]>();
  for (const b of bonds) {
    let list = childrenByAnchor.get(b.anchorId);
    if (!list) {
      list = [];
      childrenByAnchor.set(b.anchorId, list);
    }
    list.push(b.childId);
  }
  const visited = new Set<string>();
  const stack: string[] = [childId];
  while (stack.length > 0) {
    const cur = stack.pop();
    if (cur === undefined) {
      break;
    }
    if (cur === anchorId) {
      return true;
    }
    if (visited.has(cur)) {
      continue;
    }
    visited.add(cur);
    for (const next of childrenByAnchor.get(cur) ?? []) {
      stack.push(next);
    }
  }
  return false;
}

/**
 * Detects if `childRect` is flush (within `thresholdPx`) to any cardinal edge
 * of `anchorRect`, with perpendicular overlap so adjacent panels form a `SnapBond`.
 */
export interface DetectSnapBondOptions {
  readonly anchorId: string;
  readonly anchorRect: Rect;
  readonly childId: string;
  readonly childRect: Rect;
  readonly thresholdPx?: number | undefined;
}

export function detectSnapBond(options: DetectSnapBondOptions): SnapBond | null {
  const { anchorId, anchorRect, childId, childRect, thresholdPx = SNAP_THRESHOLD_PX } = options;
  if (anchorId === childId) {
    return null;
  }
  const overlapX =
    Math.min(anchorRect.x + anchorRect.w, childRect.x + childRect.w) -
    Math.max(anchorRect.x, childRect.x);
  const overlapY =
    Math.min(anchorRect.y + anchorRect.h, childRect.y + childRect.h) -
    Math.max(anchorRect.y, childRect.y);

  const candidates: Array<{ edge: SnapEdge; dist: number; valid: boolean }> = [
    { edge: "top", dist: Math.abs(childRect.y + childRect.h - anchorRect.y), valid: overlapX > 0 },
    {
      edge: "bottom",
      dist: Math.abs(childRect.y - (anchorRect.y + anchorRect.h)),
      valid: overlapX > 0,
    },
    { edge: "left", dist: Math.abs(childRect.x + childRect.w - anchorRect.x), valid: overlapY > 0 },
    {
      edge: "right",
      dist: Math.abs(childRect.x - (anchorRect.x + anchorRect.w)),
      valid: overlapY > 0,
    },
  ];

  let best: { edge: SnapEdge; dist: number } | null = null;
  for (const c of candidates) {
    if (!c.valid || c.dist > thresholdPx) {
      continue;
    }
    if (!best || c.dist < best.dist) {
      best = { edge: c.edge, dist: c.dist };
    }
  }
  if (!best) {
    return null;
  }
  return { anchorId, childId, edge: best.edge, gapPx: Math.round(best.dist) };
}

/**
 * Propagates a resize/move of `resizedAnchorId` outward across all bonded dependents
 * in breadth-first DAG order. Any bond whose clamped placement would overlap its
 * anchor is cleanly detached instead of jittering.
 */
function groupBondsByAnchor(bonds: readonly SnapBond[]): Map<string, SnapBond[]> {
  const byAnchor = new Map<string, SnapBond[]>();
  for (const b of bonds) {
    const list = byAnchor.get(b.anchorId);
    if (list) {
      list.push(b);
    } else {
      byAnchor.set(b.anchorId, [b]);
    }
  }
  return byAnchor;
}

function propagateAnchorBonds(
  anchorId: string,
  anchorRect: Rect,
  byAnchor: Map<string, SnapBond[]>,
  nextRects: Record<string, Rect>,
  workArea: Rect | undefined,
  visited: Set<string>,
  queue: string[],
  detachedSet: Set<SnapBond>,
): void {
  for (const bond of byAnchor.get(anchorId) ?? []) {
    const childRect = nextRects[bond.childId];
    if (!childRect) {
      continue;
    }

    const resolved = resolveSnapBond({
      anchor: anchorRect,
      child: childRect,
      edge: bond.edge,
      gapPx: bond.gapPx,
      workArea,
      align: bond.align ?? "none",
    });
    nextRects[bond.childId] = { ...childRect, x: resolved.x, y: resolved.y };
    if (resolved.detached) {
      detachedSet.add(bond);
      continue;
    }
    if (!visited.has(bond.childId)) {
      visited.add(bond.childId);
      queue.push(bond.childId);
    }
  }
}

function partitionBonds(
  bonds: readonly SnapBond[],
  detachedSet: Set<SnapBond>,
): { activeBonds: SnapBond[]; detachedBonds: SnapBond[] } {
  const activeBonds: SnapBond[] = [];
  const detachedBonds: SnapBond[] = [];
  for (const b of bonds) {
    if (detachedSet.has(b)) {
      detachedBonds.push(b);
    } else {
      activeBonds.push(b);
    }
  }
  return { activeBonds, detachedBonds };
}

export interface PropagateResizeBondsOptions {
  readonly rects: Readonly<Record<string, Rect>>;
  readonly bonds: readonly SnapBond[];
  readonly resizedAnchorId: string;
  readonly workArea?: Rect | undefined;
}

export function propagateResizeBonds(options: PropagateResizeBondsOptions): {
  nextRects: Record<string, Rect>;
  activeBonds: SnapBond[];
  detachedBonds: SnapBond[];
} {
  const { rects, bonds, resizedAnchorId, workArea } = options;
  const nextRects: Record<string, Rect> = { ...rects };
  const detachedSet = new Set<SnapBond>();
  const byAnchor = groupBondsByAnchor(bonds);

  const visited = new Set<string>([resizedAnchorId]);
  const queue: string[] = [resizedAnchorId];

  while (queue.length > 0) {
    const anchorId = queue.shift();
    if (anchorId === undefined) {
      break;
    }
    const anchorRect = nextRects[anchorId];
    if (!anchorRect) {
      continue;
    }
    propagateAnchorBonds(
      anchorId,
      anchorRect,
      byAnchor,
      nextRects,
      workArea,
      visited,
      queue,
      detachedSet,
    );
  }

  return { nextRects, ...partitionBonds(bonds, detachedSet) };
}

/**
 * Translates every window connected to `draggedId` by active `SnapBond` edges
 * by the same `(dx, dy)` delta (undirected BFS over `bonds`).
 * Set `detachDragged = true` (e.g., Alt-drag) to move only `draggedId`.
 */
function pushAdjacency(adj: Map<string, string[]>, from: string, to: string): void {
  const list = adj.get(from);
  if (list) {
    list.push(to);
  } else {
    adj.set(from, [to]);
  }
}

function buildUndirectedAdjacency(bonds: readonly SnapBond[]): Map<string, string[]> {
  const adj = new Map<string, string[]>();
  for (const b of bonds) {
    pushAdjacency(adj, b.anchorId, b.childId);
    pushAdjacency(adj, b.childId, b.anchorId);
  }
  return adj;
}

export interface TranslateClusterOptions {
  readonly rects: Readonly<Record<string, Rect>>;
  readonly bonds: readonly SnapBond[];
  readonly draggedId: string;
  readonly dx: number;
  readonly dy: number;
  readonly detachDragged?: boolean | undefined;
}

export function translateCluster(options: TranslateClusterOptions): {
  nextRects: Record<string, Rect>;
  activeBonds: SnapBond[];
} {
  const { rects, bonds, draggedId, dx, dy, detachDragged = false } = options;
  const nextRects: Record<string, Rect> = { ...rects };
  if (!nextRects[draggedId]) {
    return { nextRects, activeBonds: [...bonds] };
  }
  if (detachDragged) {
    const r = nextRects[draggedId];
    nextRects[draggedId] = { ...r, x: r.x + dx, y: r.y + dy };
    const activeBonds = bonds.filter((b) => b.anchorId !== draggedId && b.childId !== draggedId);
    return { nextRects, activeBonds };
  }

  const adj = buildUndirectedAdjacency(bonds);

  const visited = new Set<string>([draggedId]);
  const queue: string[] = [draggedId];
  while (queue.length > 0) {
    const cur = queue.shift();
    if (cur === undefined) {
      break;
    }
    const r = nextRects[cur];
    if (r) {
      nextRects[cur] = { ...r, x: r.x + dx, y: r.y + dy };
    }
    for (const peer of adj.get(cur) ?? []) {
      if (!visited.has(peer)) {
        visited.add(peer);
        queue.push(peer);
      }
    }
  }

  return { nextRects, activeBonds: [...bonds] };
}
