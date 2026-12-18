import type { NormRect, PageObjectInfo } from "../types";

export interface SmartSnapGuide {
  axis: "h" | "v";
  posNorm: number;
}

/**
 * Check if normalized point (px, py) lies inside an 8-float quad [x1,y1, x2,y2, x3,y3, x4,y4].
 * Works regardless of CW/CCW vertex winding order.
 */
export function pointInQuad(px: number, py: number, quad: number[]): boolean {
  if (quad.length < 8) return false;
  const pts: [number, number][] = [
    [quad[0], quad[1]],
    [quad[2], quad[3]],
    [quad[4], quad[5]],
    [quad[6], quad[7]],
  ];
  let hasPos = false;
  let hasNeg = false;
  for (let i = 0; i < 4; i++) {
    const [ax, ay] = pts[i];
    const [bx, by] = pts[(i + 1) & 3];
    const cross = (bx - ax) * (py - ay) - (by - ay) * (px - ax);
    if (cross > 1e-7) hasPos = true;
    else if (cross < -1e-7) hasNeg = true;
    if (hasPos && hasNeg) return false;
  }
  return true;
}

/**
 * Shortest Euclidean distance in pixels from point (px, py) to finite line segment (x1, y1)-(x2, y2).
 */
export function distToSegmentPx(
  px: number,
  py: number,
  x1: number,
  y1: number,
  x2: number,
  y2: number
): number {
  const dx = x2 - x1;
  const dy = y2 - y1;
  const lenSq = dx * dx + dy * dy;
  if (lenSq <= 1e-9) {
    return Math.hypot(px - x1, py - y1);
  }
  const t = Math.max(0, Math.min(1, ((px - x1) * dx + (py - y1) * dy) / lenSq));
  const projX = x1 + t * dx;
  const projY = y1 + t * dy;
  return Math.hypot(px - projX, py - projY);
}

/**
 * Top-down Z-order hit test supporting rotated quads and stroke-only transparent path pass-through.
 */
export function hitTestPageObjects(
  nx: number,
  ny: number,
  stageW: number,
  stageH: number,
  objects: PageObjectInfo[],
  options?: { excludeText?: boolean; strokeTolPx?: number }
): PageObjectInfo | null {
  const excludeText = !!options?.excludeText;
  const baseTol = options?.strokeTolPx ?? 7;
  const px = nx * stageW;
  const py = ny * stageH;

  for (let i = objects.length - 1; i >= 0; i--) {
    const obj = objects[i];
    if (excludeText && obj.obj_type === "text") continue;

    if (obj.is_stroke_only_path && obj.path_hit_segments && obj.path_hit_segments.length > 0) {
      const tol = Math.max(baseTol, (obj.stroke_width || 1) * 1.5);
      let hit = false;
      for (const seg of obj.path_hit_segments) {
        if (seg.length < 4) continue;
        const d = distToSegmentPx(
          px,
          py,
          seg[0] * stageW,
          seg[1] * stageH,
          seg[2] * stageW,
          seg[3] * stageH
        );
        if (d <= tol) {
          hit = true;
          break;
        }
      }
      if (hit) return obj;
      continue;
    }

    if (obj.quad && obj.quad.length === 8) {
      if (pointInQuad(nx, ny, obj.quad)) {
        return obj;
      }
      continue;
    }

    const r = obj.norm_rect;
    if (nx >= r.x && nx <= r.x + r.w && ny >= r.y && ny <= r.y + r.h) {
      return obj;
    }
  }

  // Pass 2: small/thin object forgiveness (3px padding) for thin lines & tiny labels
  const padX = 3 / Math.max(1, stageW);
  const padY = 3 / Math.max(1, stageH);
  for (let i = objects.length - 1; i >= 0; i--) {
    const obj = objects[i];
    if (excludeText && obj.obj_type === "text") continue;
    if (obj.is_stroke_only_path) continue;
    const r = obj.norm_rect;
    if (r.w * stageW < 18 || r.h * stageH < 18) {
      if (
        nx >= r.x - padX &&
        nx <= r.x + r.w + padX &&
        ny >= r.y - padY &&
        ny <= r.y + r.h + padY
      ) {
        return obj;
      }
    }
  }
  return null;
}

function segmentsIntersect(
  ax: number,
  ay: number,
  bx: number,
  by: number,
  cx: number,
  cy: number,
  dx: number,
  dy: number
): boolean {
  if (
    Math.max(ax, bx) < Math.min(cx, dx) ||
    Math.max(cx, dx) < Math.min(ax, bx) ||
    Math.max(ay, by) < Math.min(cy, dy) ||
    Math.max(cy, dy) < Math.min(ay, by)
  ) {
    return false;
  }
  const orient = (px: number, py: number, qx: number, qy: number, rx: number, ry: number) =>
    (qx - px) * (ry - py) - (qy - py) * (rx - px);
  const o1 = orient(ax, ay, bx, by, cx, cy);
  const o2 = orient(ax, ay, bx, by, dx, dy);
  const o3 = orient(cx, cy, dx, dy, ax, ay);
  const o4 = orient(cx, cy, dx, dy, bx, by);
  if (((o1 > 0 && o2 < 0) || (o1 < 0 && o2 > 0)) && ((o3 > 0 && o4 < 0) || (o3 < 0 && o4 > 0))) {
    return true;
  }
  const eps = 1e-9;
  const onSeg = (px: number, py: number, qx: number, qy: number, rx: number, ry: number) =>
    qx >= Math.min(px, rx) - eps &&
    qx <= Math.max(px, rx) + eps &&
    qy >= Math.min(py, ry) - eps &&
    qy <= Math.max(py, ry) + eps;
  if (Math.abs(o1) <= eps && onSeg(ax, ay, cx, cy, bx, by)) return true;
  if (Math.abs(o2) <= eps && onSeg(ax, ay, dx, dy, bx, by)) return true;
  if (Math.abs(o3) <= eps && onSeg(cx, cy, ax, ay, dx, dy)) return true;
  if (Math.abs(o4) <= eps && onSeg(cx, cy, bx, by, dx, dy)) return true;
  return false;
}

/**
 * Determine whether a marquee rectangle [mx0, my0, mx1, my1] intersects a PDF page object.
 * Stroke-only paths (such as table/page borders) only match if at least one stroke segment intersects the marquee.
 */
export function marqueeIntersectsObject(
  mx0: number,
  my0: number,
  mx1: number,
  my1: number,
  obj: PageObjectInfo
): boolean {
  const r = obj.norm_rect;
  if (r.x + r.w < mx0 || r.x > mx1 || r.y + r.h < my0 || r.y > my1) {
    return false;
  }
  if (obj.is_stroke_only_path && obj.path_hit_segments && obj.path_hit_segments.length > 0) {
    for (const seg of obj.path_hit_segments) {
      if (seg.length < 4) continue;
      const [sx0, sy0, sx1, sy1] = seg;
      if (
        (sx0 >= mx0 && sx0 <= mx1 && sy0 >= my0 && sy0 <= my1) ||
        (sx1 >= mx0 && sx1 <= mx1 && sy1 >= my0 && sy1 <= my1)
      ) {
        return true;
      }
      if (
        segmentsIntersect(sx0, sy0, sx1, sy1, mx0, my0, mx1, my0) ||
        segmentsIntersect(sx0, sy0, sx1, sy1, mx1, my0, mx1, my1) ||
        segmentsIntersect(sx0, sy0, sx1, sy1, mx1, my1, mx0, my1) ||
        segmentsIntersect(sx0, sy0, sx1, sy1, mx0, my1, mx0, my0)
      ) {
        return true;
      }
    }
    return false;
  }
  return true;
}

/**
 * Compute union bounding box of normalized rectangles.
 */
export function computeGroupBounds(rects: NormRect[]): NormRect | null {
  if (rects.length === 0) return null;
  let minX = rects[0].x;
  let minY = rects[0].y;
  let maxX = rects[0].x + rects[0].w;
  let maxY = rects[0].y + rects[0].h;
  for (let i = 1; i < rects.length; i++) {
    const r = rects[i];
    if (r.x < minX) minX = r.x;
    if (r.y < minY) minY = r.y;
    if (r.x + r.w > maxX) maxX = r.x + r.w;
    if (r.y + r.h > maxY) maxY = r.y + r.h;
  }
  return {
    x: minX,
    y: minY,
    w: Math.max(0.002, maxX - minX),
    h: Math.max(0.002, maxY - minY),
  };
}

/**
 * Compute corner-resized rectangle locked to an aspect ratio (used when Shift is held).
 */
export function computeAspectLockedRect(
  orig: NormRect,
  kind: string,
  dxNorm: number,
  dyNorm: number,
  aspectRatio: number
): NormRect {
  const safeRatio =
    aspectRatio > 1e-4 ? aspectRatio : orig.w / Math.max(0.001, orig.h);
  const anchorRight = orig.x + orig.w;
  const anchorBottom = orig.y + orig.h;
  const minSize = 0.015;

  if (kind === "resize_obj_se") {
    const maxW = 4.0;
    const maxH = 4.0;
    const rawW = Math.max(minSize, Math.min(maxW, orig.w + dxNorm));
    const rawH = Math.max(minSize, Math.min(maxH, orig.h + dyNorm));
    let w: number;
    let h: number;
    if (rawW / orig.w >= rawH / Math.max(0.001, orig.h)) {
      w = rawW;
      h = w / safeRatio;
    } else {
      h = rawH;
      w = h * safeRatio;
    }
    if (h > maxH) {
      h = maxH;
      w = h * safeRatio;
    }
    if (w > maxW) {
      w = maxW;
      h = w / safeRatio;
    }
    return { x: orig.x, y: orig.y, w: Math.max(minSize, w), h: Math.max(minSize, h) };
  }

  if (kind === "resize_obj_nw") {
    const maxW = 4.0;
    const maxH = 4.0;
    const rawW = Math.max(minSize, Math.min(maxW, orig.w - dxNorm));
    const rawH = Math.max(minSize, Math.min(maxH, orig.h - dyNorm));
    let w: number;
    let h: number;
    if (rawW / orig.w >= rawH / Math.max(0.001, orig.h)) {
      w = rawW;
      h = w / safeRatio;
    } else {
      h = rawH;
      w = h * safeRatio;
    }
    if (h > maxH) {
      h = maxH;
      w = h * safeRatio;
    }
    if (w > maxW) {
      w = maxW;
      h = w / safeRatio;
    }
    return {
      x: anchorRight - Math.max(minSize, w),
      y: anchorBottom - Math.max(minSize, h),
      w: Math.max(minSize, w),
      h: Math.max(minSize, h),
    };
  }

  if (kind === "resize_obj_ne") {
    const maxW = 4.0;
    const maxH = 4.0;
    const rawW = Math.max(minSize, Math.min(maxW, orig.w + dxNorm));
    const rawH = Math.max(minSize, Math.min(maxH, orig.h - dyNorm));
    let w: number;
    let h: number;
    if (rawW / orig.w >= rawH / Math.max(0.001, orig.h)) {
      w = rawW;
      h = w / safeRatio;
    } else {
      h = rawH;
      w = h * safeRatio;
    }
    if (h > maxH) {
      h = maxH;
      w = h * safeRatio;
    }
    if (w > maxW) {
      w = maxW;
      h = w / safeRatio;
    }
    return {
      x: orig.x,
      y: anchorBottom - Math.max(minSize, h),
      w: Math.max(minSize, w),
      h: Math.max(minSize, h),
    };
  }

  if (kind === "resize_obj_sw") {
    const maxW = 4.0;
    const maxH = 4.0;
    const rawW = Math.max(minSize, Math.min(maxW, orig.w - dxNorm));
    const rawH = Math.max(minSize, Math.min(maxH, orig.h + dyNorm));
    let w: number;
    let h: number;
    if (rawW / orig.w >= rawH / Math.max(0.001, orig.h)) {
      w = rawW;
      h = w / safeRatio;
    } else {
      h = rawH;
      w = h * safeRatio;
    }
    if (h > maxH) {
      h = maxH;
      w = h * safeRatio;
    }
    if (w > maxW) {
      w = maxW;
      h = w / safeRatio;
    }
    return {
      x: anchorRight - Math.max(minSize, w),
      y: orig.y,
      w: Math.max(minSize, w),
      h: Math.max(minSize, h),
    };
  }

  return orig;
}

/**
 * Compute signed clockwise rotation delta in degrees between pointer start & current position around (cxPx, cyPx).
 */
export function computeRotationDeltaDeg(
  cxPx: number,
  cyPx: number,
  startX: number,
  startY: number,
  curX: number,
  curY: number,
  snap15: boolean
): number {
  const a0 = Math.atan2(startY - cyPx, startX - cxPx);
  const a1 = Math.atan2(curY - cyPx, curX - cxPx);
  let deg = ((a1 - a0) * 180) / Math.PI;
  while (deg > 180) deg -= 360;
  while (deg < -180) deg += 360;
  if (snap15) {
    return Math.round(deg / 15) * 15;
  }
  return Math.round(deg * 10) / 10;
}

/**
 * Snap object edges/centers against page center, 5% margins, and sibling objects.
 */
export function computeObjectSmartSnap(
  rect: NormRect,
  kind: string,
  stageW: number,
  stageH: number,
  otherObjects: PageObjectInfo[],
  excludeIndices: Set<number>,
  tolPx = 5,
  axisLock?: { lockX?: boolean; lockY?: boolean }
): { rect: NormRect; guides: SmartSnapGuide[] } {
  const tolX = tolPx / Math.max(1, stageW);
  const tolY = tolPx / Math.max(1, stageH);

  const vTargets: number[] = [0.05, 0.5, 0.95];
  const hTargets: number[] = [0.05, 0.5, 0.95];

  for (const obj of otherObjects) {
    if (excludeIndices.has(obj.index)) continue;
    const r = obj.norm_rect;
    vTargets.push(r.x, r.x + r.w * 0.5, r.x + r.w);
    hTargets.push(r.y, r.y + r.h * 0.5, r.y + r.h);
  }

  let out = { ...rect };
  const guides: SmartSnapGuide[] = [];

  if (kind === "move_obj") {
    if (!axisLock?.lockX) {
      const anchorsX = [rect.x, rect.x + rect.w * 0.5, rect.x + rect.w];
      let bestDx = 0;
      let bestDistX = tolX + 1e-6;
      let bestGuideX: number | null = null;
      for (const ax of anchorsX) {
        for (const tx of vTargets) {
          const d = Math.abs(tx - ax);
          if (d < bestDistX) {
            bestDistX = d;
            bestDx = tx - ax;
            bestGuideX = tx;
          }
        }
      }
      if (bestGuideX !== null) {
        out.x = out.x + bestDx;
        guides.push({ axis: "v", posNorm: bestGuideX });
      }
    }

    if (!axisLock?.lockY) {
      const anchorsY = [rect.y, rect.y + rect.h * 0.5, rect.y + rect.h];
      let bestDy = 0;
      let bestDistY = tolY + 1e-6;
      let bestGuideY: number | null = null;
      for (const ay of anchorsY) {
        for (const ty of hTargets) {
          const d = Math.abs(ty - ay);
          if (d < bestDistY) {
            bestDistY = d;
            bestDy = ty - ay;
            bestGuideY = ty;
          }
        }
      }
      if (bestGuideY !== null) {
        out.y = out.y + bestDy;
        guides.push({ axis: "h", posNorm: bestGuideY });
      }
    }
    return { rect: out, guides };
  }

  if (kind.startsWith("resize_obj_")) {
    const edge = kind.slice("resize_obj_".length);
    const minW = 0.01;
    const minH = 0.01;

    if (!axisLock?.lockX) {
      if (edge.includes("w")) {
        const right = out.x + out.w;
        let bestX: number | null = null;
        let bestD = tolX + 1e-6;
        for (const tx of vTargets) {
          const d = Math.abs(tx - out.x);
          if (d < bestD && right - tx >= minW) {
            bestD = d;
            bestX = tx;
          }
        }
        if (bestX !== null) {
          out.x = bestX;
          out.w = right - bestX;
          guides.push({ axis: "v", posNorm: bestX });
        }
      } else if (edge.includes("e")) {
        const curRight = out.x + out.w;
        let bestR: number | null = null;
        let bestD = tolX + 1e-6;
        for (const tx of vTargets) {
          const d = Math.abs(tx - curRight);
          if (d < bestD && tx - out.x >= minW) {
            bestD = d;
            bestR = tx;
          }
        }
        if (bestR !== null) {
          out.w = bestR - out.x;
          guides.push({ axis: "v", posNorm: bestR });
        }
      }
    }

    if (!axisLock?.lockY) {
      if (edge.includes("n")) {
        const bottom = out.y + out.h;
        let bestY: number | null = null;
        let bestD = tolY + 1e-6;
        for (const ty of hTargets) {
          const d = Math.abs(ty - out.y);
          if (d < bestD && bottom - ty >= minH) {
            bestD = d;
            bestY = ty;
          }
        }
        if (bestY !== null) {
          out.y = bestY;
          out.h = bottom - bestY;
          guides.push({ axis: "h", posNorm: bestY });
        }
      } else if (edge.includes("s")) {
        const curBottom = out.y + out.h;
        let bestB: number | null = null;
        let bestD = tolY + 1e-6;
        for (const ty of hTargets) {
          const d = Math.abs(ty - curBottom);
          if (d < bestD && ty - out.y >= minH) {
            bestD = d;
            bestB = ty;
          }
        }
        if (bestB !== null) {
          out.h = bestB - out.y;
          guides.push({ axis: "h", posNorm: bestB });
        }
      }
    }
  }

  return { rect: out, guides };
}
