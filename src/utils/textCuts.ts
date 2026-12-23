import type { PageTextMap, ParagraphInfo } from "../types";

/** Where a click would split a text block. Coordinates are normalized to the page. */
export interface TextCut {
  /** `line`: between two lines. `word`: between two characters of one line. */
  kind: "line" | "word";
  /** Non-blank characters of the block before the cut. */
  charsBefore: number;
  /** Position of the cut line: `y` for `line`, `x` for `word`. */
  at: number;
  /** Extent across: left/right of the block, or top/bottom of the line. */
  from: number;
  to: number;
}

const visible = (s: string) => [...s.replace(/\s/g, "")].length;

/** Left and right edge of every visible character of a line, from left to right. */
function glyphEdges(line: { text: string; norm_rect: { x: number; y: number; w: number; h: number } }, map: PageTextMap | null) {
  const r = line.norm_rect;
  const edges: [number, number][] = [];
  if (map) {
    const chars = Array.from(map.text);
    for (let i = 0; i < map.rects.length; i++) {
      const [x, y, w, h] = map.rects[i];
      const [cx, cy] = [x + w / 2, y + h / 2];
      if (w <= 0 || !chars[i] || /\s/.test(chars[i])) continue;
      if (cx >= r.x - 0.002 && cx <= r.x + r.w + 0.002 && cy >= r.y - r.h * 0.1 && cy <= r.y + r.h * 1.1) {
        edges.push([x, x + w]);
      }
    }
  }
  edges.sort((a, b) => a[0] - b[0]);
  if (edges.length > 0) return edges;
  // No positions for this line: spread its characters evenly
  const all = [...line.text];
  const step = r.w / Math.max(1, all.length);
  return all.flatMap((c, i): [number, number][] => (/\s/.test(c) ? [] : [[r.x + i * step, r.x + (i + 1) * step]]));
}

/** The cut nearest to the pointer inside a block, or `null` where there is nothing to split. */
export function findTextCut(para: ParagraphInfo, map: PageTextMap | null, nx: number, ny: number): TextCut | null {
  const lines = para.lines ?? [];
  if (lines.length === 0 || Math.abs(para.angle_deg ?? 0) > 1) return null;
  const before = [0];
  for (const l of lines) before.push(before[before.length - 1] + visible(l.text));
  const middle = (i: number) => lines[i].norm_rect.y + lines[i].norm_rect.h / 2;

  for (let i = 1; i < lines.length; i++) {
    const [a, b] = [lines[i - 1].norm_rect, lines[i].norm_rect];
    const at = (a.y + a.h + b.y) / 2;
    if (Math.abs(ny - at) < (middle(i) - middle(i - 1)) * 0.2) {
      return { kind: "line", charsBefore: before[i], at, from: para.norm_rect.x, to: para.norm_rect.x + para.norm_rect.w };
    }
  }

  let row = 0;
  for (let i = 1; i < lines.length; i++) if (Math.abs(ny - middle(i)) < Math.abs(ny - middle(row))) row = i;
  const line = lines[row];
  const edges = glyphEdges(line, map);
  const count = visible(line.text);
  if (count < 2 || edges.length < 2) return null;

  // Character counts after which the line has a blank: cuts there are what people aim for
  const wordEnds = new Set<number>();
  let seen = 0;
  for (const c of line.text) {
    if (/\s/.test(c)) wordEnds.add(seen);
    else seen++;
  }
  let best: { d: number; n: number; x: number } | null = null;
  for (let j = 1; j < edges.length; j++) {
    const x = (edges[j - 1][1] + edges[j][0]) / 2;
    const n = Math.round((j * count) / edges.length);
    if (n < 1 || n >= count) continue;
    const d = Math.abs(nx - x) * (wordEnds.has(n) ? 0.6 : 1);
    if (!best || d < best.d) best = { d, n, x };
  }
  if (!best) return null;
  const r = line.norm_rect;
  return { kind: "word", charsBefore: before[row] + best.n, at: best.x, from: r.y - r.h * 0.2, to: r.y + r.h * 1.2 };
}
