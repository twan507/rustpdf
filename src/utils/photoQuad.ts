export type PageQuad = [
  [number, number],
  [number, number],
  [number, number],
  [number, number],
];

export const FULL_FRAME_QUAD: PageQuad = [
  [0, 0],
  [1, 0],
  [1, 1],
  [0, 1],
];

const MIN_EDGE_LEN = 0.015;
const MIN_SIN_ANGLE = 0.06;
const MIN_AREA = 0.002;

function clamp01(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.max(0, Math.min(1, v));
}

function signedArea(quad: PageQuad): number {
  let sum = 0;
  for (let i = 0; i < 4; i++) {
    const a = quad[i];
    const b = quad[(i + 1) % 4];
    sum += a[0] * b[1] - b[0] * a[1];
  }
  return 0.5 * sum;
}

/**
 * Mirrors Rust `photo_rectify::is_valid_quad` with a small safety margin so any quad accepted by
 * the UI is strictly convex, clockwise TL->TR->BR->BL, non-self-intersecting, and within `[0, 1]`.
 */
export function isValidQuad(quad: PageQuad): boolean {
  for (const [x, y] of quad) {
    if (!Number.isFinite(x) || !Number.isFinite(y) || x < 0 || x > 1 || y < 0 || y > 1) {
      return false;
    }
  }
  const edges: [number, number][] = [];
  const lens: number[] = [];
  for (let i = 0; i < 4; i++) {
    const a = quad[i];
    const b = quad[(i + 1) % 4];
    const dx = b[0] - a[0];
    const dy = b[1] - a[1];
    const len = Math.hypot(dx, dy);
    if (!Number.isFinite(len) || len < MIN_EDGE_LEN) {
      return false;
    }
    edges.push([dx, dy]);
    lens.push(len);
  }
  for (let i = 0; i < 4; i++) {
    const prev = edges[(i + 3) % 4];
    const next = edges[i];
    const cross = prev[0] * next[1] - prev[1] * next[0];
    const sinAngle = cross / (lens[(i + 3) % 4] * lens[i]);
    if (!Number.isFinite(sinAngle) || sinAngle < MIN_SIN_ANGLE) {
      return false;
    }
  }
  const area = signedArea(quad);
  return Number.isFinite(area) && area >= MIN_AREA;
}

export function cloneQuad(quad: PageQuad): PageQuad {
  return [
    [quad[0][0], quad[0][1]],
    [quad[1][0], quad[1][1]],
    [quad[2][0], quad[2][1]],
    [quad[3][0], quad[3][1]],
  ];
}

function withCorner(quad: PageQuad, idx: number, x: number, y: number): PageQuad {
  const next = cloneQuad(quad);
  next[idx] = [x, y];
  return next;
}

/**
 * Moves a single corner towards `(targetX, targetY)`, clamping to `[0, 1]` and stopping cleanly
 * at the convex boundary so the quad can never become self-intersecting or degenerate.
 */
export function moveQuadCorner(
  quad: PageQuad,
  cornerIdx: number,
  targetX: number,
  targetY: number,
): PageQuad {
  const tx = clamp01(targetX);
  const ty = clamp01(targetY);
  const direct = withCorner(quad, cornerIdx, tx, ty);
  if (isValidQuad(direct)) return direct;

  const [ox, oy] = quad[cornerIdx];
  let lo = 0;
  let hi = 1;
  let best = quad;
  for (let iter = 0; iter < 16; iter++) {
    const mid = 0.5 * (lo + hi);
    const cand = withCorner(quad, cornerIdx, ox + (tx - ox) * mid, oy + (ty - oy) * mid);
    if (isValidQuad(cand)) {
      best = cand;
      lo = mid;
    } else {
      hi = mid;
    }
  }
  if (lo > 0.05) return best;

  // If moving straight hit a constraint immediately, try sliding along X or Y alone.
  const slideX = withCorner(quad, cornerIdx, tx, oy);
  const slideY = withCorner(quad, cornerIdx, ox, ty);
  const validX = isValidQuad(slideX);
  const validY = isValidQuad(slideY);
  if (validX && validY) {
    return Math.abs(tx - ox) >= Math.abs(ty - oy) ? slideX : slideY;
  }
  if (validX) return slideX;
  if (validY) return slideY;
  return best;
}

/**
 * Translates an edge (`edgeIdx` -> `(edgeIdx + 1) % 4`) by `(dx, dy)` while keeping both endpoints
 * within `[0, 1]` and keeping the quad strictly convex.
 */
export function moveQuadEdge(
  quad: PageQuad,
  edgeIdx: number,
  dx: number,
  dy: number,
): PageQuad {
  const i0 = edgeIdx % 4;
  const i1 = (edgeIdx + 1) % 4;
  const p0 = quad[i0];
  const p1 = quad[i1];

  const minDx = Math.max(-p0[0], -p1[0]);
  const maxDx = Math.min(1 - p0[0], 1 - p1[0]);
  const minDy = Math.max(-p0[1], -p1[1]);
  const maxDy = Math.min(1 - p0[1], 1 - p1[1]);
  const cdx = Math.max(minDx, Math.min(maxDx, Number.isFinite(dx) ? dx : 0));
  const cdy = Math.max(minDy, Math.min(maxDy, Number.isFinite(dy) ? dy : 0));

  const apply = (scale: number): PageQuad => {
    const next = cloneQuad(quad);
    next[i0] = [clamp01(p0[0] + cdx * scale), clamp01(p0[1] + cdy * scale)];
    next[i1] = [clamp01(p1[0] + cdx * scale), clamp01(p1[1] + cdy * scale)];
    return next;
  };

  const full = apply(1);
  if (isValidQuad(full)) return full;

  let lo = 0;
  let hi = 1;
  let best = quad;
  for (let iter = 0; iter < 16; iter++) {
    const mid = 0.5 * (lo + hi);
    const cand = apply(mid);
    if (isValidQuad(cand)) {
      best = cand;
      lo = mid;
    } else {
      hi = mid;
    }
  }
  return best;
}

/**
 * Places the corner-drag magnifier in the diagonally opposite quadrant so it never covers the
 * corner currently being dragged.
 */
export function magnifierCorner(
  pt: [number, number],
): "top-left" | "top-right" | "bottom-left" | "bottom-right" {
  const horiz = pt[0] < 0.5 ? "right" : "left";
  const vert = pt[1] < 0.5 ? "bottom" : "top";
  return `${vert}-${horiz}` as "top-left" | "top-right" | "bottom-left" | "bottom-right";
}

export function quadsEqual(a: PageQuad, b: PageQuad, eps = 1e-4): boolean {
  for (let i = 0; i < 4; i++) {
    if (Math.abs(a[i][0] - b[i][0]) > eps || Math.abs(a[i][1] - b[i][1]) > eps) {
      return false;
    }
  }
  return true;
}

export function isNoOpDropSlot(
  fromIdx: number,
  targetIdx: number,
  edge: "before" | "after",
): boolean {
  const rawSlot = edge === "before" ? targetIdx : targetIdx + 1;
  return rawSlot === fromIdx || rawSlot === fromIdx + 1;
}

export function moveItemToSlot<T>(
  list: readonly T[],
  fromIdx: number,
  targetIdx: number,
  edge: "before" | "after",
): T[] {
  if (
    fromIdx < 0 ||
    fromIdx >= list.length ||
    targetIdx < 0 ||
    targetIdx >= list.length ||
    isNoOpDropSlot(fromIdx, targetIdx, edge)
  ) {
    return [...list];
  }
  const rawSlot = edge === "before" ? targetIdx : targetIdx + 1;
  const next = [...list];
  const [moved] = next.splice(fromIdx, 1);
  const insertAt = rawSlot > fromIdx ? rawSlot - 1 : rawSlot;
  next.splice(insertAt, 0, moved);
  return next;
}
