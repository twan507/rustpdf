import type { NormRect, PageTextMap } from "../types";

export type PageTextMapWithAngles = PageTextMap & {
  /** Optional visual clockwise angle in degrees `[0, 360)` per character, or `-1` if unknown. */
  angles?: number[];
};

interface LineGlyphItem {
  idx: number;
  expanded: string;
  x: number;
  y: number;
  w: number;
  h: number;
  hasBox: boolean;
  isCombining: boolean;
  isSoftHyphen: boolean;
  spaceBefore: boolean;
}

type LineDir = "horizontal" | "vertical_up" | "vertical_down";

function dirFromVisualAngle(deg: number | undefined): LineDir | null {
  if (typeof deg !== "number" || !Number.isFinite(deg) || deg < 0) return null;
  const d = ((deg % 360) + 360) % 360;
  if (d >= 45 && d < 135) return "vertical_down";
  if (d >= 225 && d < 315) return "vertical_up";
  return "horizontal";
}

interface ParsedVisualLine {
  dir: LineDir;
  items: LineGlyphItem[];
  firstIdx: number;
  lastIdx: number;
  fullText: string;
  left: number;
  right: number;
  centerY: number;
  refH: number;
  refBand: number;
  firstWordWidth: number;
  endsWithSoftHyphen: boolean;
  hasTabularGap: boolean;
  groupIdx: number;
}

interface ColumnGroup {
  colLeft: number;
  colRight: number;
  colWidth: number;
  normalStep: number;
  hasNormalStep: boolean;
}

interface ParsedPageLayout {
  aspectKey: number;
  aspect: number;
  codePoints: string[];
  len: number;
  lines: ParsedVisualLine[];
  groups: ColumnGroup[];
  charToLine: Int32Array;
  joinWithNext: boolean[];
  sameRowWithNext: boolean[];
}

const layoutCache = new WeakMap<PageTextMap, ParsedPageLayout>();

function safeAspect(aspect?: number): number {
  if (typeof aspect === "number" && Number.isFinite(aspect) && aspect > 0.1 && aspect < 10.0) {
    return aspect;
  }
  return 1.414;
}

function isNewlineChar(ch: string): boolean {
  return (
    ch === "\r" ||
    ch === "\n" ||
    ch === "\u000B" ||
    ch === "\u000C" ||
    ch === "\u0085" ||
    ch === "\u2028" ||
    ch === "\u2029"
  );
}

function isIgnorableChar(ch: string): boolean {
  return (
    ch === "\0" ||
    ch === "\uFEFF" ||
    ch === "\u200B" ||
    ch === "\u200C" ||
    ch === "\u200D" ||
    ch === "\u2060"
  );
}

function isSoftHyphenChar(ch: string): boolean {
  return ch === "\u00AD" || ch === "\uFFFE" || ch === "\u0002";
}

function isHorizontalSpace(ch: string): boolean {
  if (ch === " " || ch === "\t" || ch === "\u00A0" || ch === "\u1680") return true;
  const code = ch.charCodeAt(0);
  return (
    (code >= 0x2000 && code <= 0x200a) ||
    code === 0x202f ||
    code === 0x205f ||
    code === 0x3000
  );
}

function isCombiningMark(ch: string): boolean {
  const c = ch.charCodeAt(0);
  return (
    (c >= 0x0300 && c <= 0x036f) ||
    (c >= 0x1ab0 && c <= 0x1aff) ||
    (c >= 0x1dc0 && c <= 0x1dff) ||
    (c >= 0x20d0 && c <= 0x20ff) ||
    (c >= 0xfe20 && c <= 0xfe2f)
  );
}

function isCjkChar(ch: string): boolean {
  if (!ch) return false;
  const c = ch.codePointAt(0) ?? 0;
  return (
    (c >= 0x3040 && c <= 0x30ff) ||
    (c >= 0x3400 && c <= 0x4dbf) ||
    (c >= 0x4e00 && c <= 0x9fff) ||
    (c >= 0xf900 && c <= 0xfaff) ||
    (c >= 0xac00 && c <= 0xd7af)
  );
}

function expandLigature(ch: string): string {
  switch (ch) {
    case "\uFB00":
      return "ff";
    case "\uFB01":
      return "fi";
    case "\uFB02":
      return "fl";
    case "\uFB03":
      return "ffi";
    case "\uFB04":
      return "ffl";
    case "\uFB05":
    case "\uFB06":
      return "st";
    default:
      return ch;
  }
}

function noSpaceAfterChar(ch: string): boolean {
  return ch === "(" || ch === "[" || ch === "{" || ch === "“" || ch === "‘" || ch === "/" || ch === "«";
}

function noSpaceBeforeChar(ch: string): boolean {
  return (
    ch === "," ||
    ch === "." ||
    ch === ";" ||
    ch === ":" ||
    ch === "!" ||
    ch === "?" ||
    ch === ")" ||
    ch === "]" ||
    ch === "}" ||
    ch === "”" ||
    ch === "’" ||
    ch === "»" ||
    ch === "%" ||
    ch === "…"
  );
}

function medianNum(vals: number[]): number {
  if (vals.length === 0) return 0;
  const sorted = [...vals].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
}

function percentileNum(vals: number[], p: number): number {
  if (vals.length === 0) return 0;
  const sorted = [...vals].sort((a, b) => a - b);
  const idx = Math.floor((sorted.length - 1) * Math.max(0, Math.min(1, p)));
  return sorted[Math.min(sorted.length - 1, idx)];
}

interface LineBuilder {
  dir: LineDir;
  items: LineGlyphItem[];
  text: string;
  left: number;
  right: number;
  tailBandLo: number;
  tailBandHi: number;
  tailBandC: number;
  refBand: number;
  lastAdvStart: number;
  lastAdvEnd: number;
  heights: number[];
  centersY: number[];
  firstWordLeft: number | null;
  firstWordRight: number | null;
  firstWordDone: boolean;
  pendingSpace: boolean;
  endsWithSoftHyphen: boolean;
  hasTabularGap: boolean;
}

function projectGlyph(
  dir: LineDir,
  x: number,
  y: number,
  w: number,
  h: number
): [number, number, number, number, number] {
  if (dir === "horizontal") return [x, x + w, y, y + h, h];
  if (dir === "vertical_up") return [-(y + h), -y, x, x + w, w];
  return [y, y + h, x, x + w, w];
}

function lineEmAdv(dir: LineDir, refBand: number, aspect: number): number {
  return dir === "horizontal" ? refBand * aspect : refBand / aspect;
}

function createLineBuilder(
  dir: LineDir,
  idx: number,
  ch: string,
  x: number,
  y: number,
  w: number,
  h: number
): LineBuilder {
  const isSoft = isSoftHyphenChar(ch);
  const expanded = isSoft ? "\u00AD" : expandLigature(ch);
  const [advStart, advEnd, bandLo, bandHi, bandSize] = projectGlyph(dir, x, y, w, h);
  return {
    dir,
    items: [
      {
        idx,
        expanded,
        x,
        y,
        w,
        h,
        hasBox: true,
        isCombining: false,
        isSoftHyphen: isSoft,
        spaceBefore: false,
      },
    ],
    text: expanded,
    left: x,
    right: x + w,
    tailBandLo: bandLo,
    tailBandHi: bandHi,
    tailBandC: (bandLo + bandHi) * 0.5,
    refBand: Math.max(bandSize, 0.004),
    lastAdvStart: advStart,
    lastAdvEnd: advEnd,
    heights: [h],
    centersY: [y + h * 0.5],
    firstWordLeft: x,
    firstWordRight: x + w,
    firstWordDone: false,
    pendingSpace: false,
    endsWithSoftHyphen: isSoft,
    hasTabularGap: false,
  };
}

function sameVisualLine(
  lb: LineBuilder,
  x: number,
  y: number,
  w: number,
  h: number,
  aspect: number,
  angleDeg?: number
): boolean {
  const gDir = dirFromVisualAngle(angleDeg);
  if (gDir !== null && gDir !== lb.dir) {
    return false;
  }
  const [advStart, _advEnd, bandLo, bandHi, bandSize] = projectGlyph(lb.dir, x, y, w, h);
  const bandC = (bandLo + bandHi) * 0.5;
  const maxB = Math.max(bandSize, lb.refBand);
  const minB = Math.min(bandSize, lb.refBand);
  const emAdv = lineEmAdv(lb.dir, lb.refBand, aspect);

  const wrapped = advStart < lb.lastAdvStart - Math.max(emAdv * 1.2, 0.012);
  if (wrapped) {
    return false;
  }

  if (lb.dir !== "horizontal") {
    const gap = advStart - lb.lastAdvEnd;
    if (gap > Math.max(emAdv * 4.5, 0.08)) {
      return false;
    }
  }

  const overlap = Math.min(bandHi, lb.tailBandHi) - Math.max(bandLo, lb.tailBandLo);
  if (overlap >= minB * 0.25 && Math.abs(bandC - lb.tailBandC) <= maxB * 0.65) {
    return true;
  }

  // Superscript / subscript / small punctuation close to previous glyph
  if (
    bandSize < lb.refBand * 0.85 &&
    advStart - lb.lastAdvEnd <= emAdv * 1.5 &&
    bandHi >= lb.tailBandLo - lb.refBand * 0.25 &&
    bandLo <= lb.tailBandHi + lb.refBand * 0.25
  ) {
    return true;
  }

  // Larger inline glyph sharing the same baseline
  const maxEmAdv = lineEmAdv(lb.dir, maxB, aspect);
  if (
    lb.refBand < bandSize * 0.85 &&
    advStart - lb.lastAdvEnd <= maxEmAdv * 2.0 &&
    (Math.abs(bandHi - lb.tailBandHi) <= maxB * 0.45 || overlap >= minB * 0.4)
  ) {
    return true;
  }

  return false;
}

function pushGlyphToLine(
  lb: LineBuilder,
  idx: number,
  rawCh: string,
  x: number,
  y: number,
  w: number,
  h: number,
  aspect: number
): void {
  const isSoft = isSoftHyphenChar(rawCh);
  const ch = isSoft ? "\u00AD" : rawCh;

  if (isCombiningMark(ch)) {
    lb.items.push({
      idx,
      expanded: ch,
      x,
      y,
      w,
      h,
      hasBox: w > 0.0001 && h > 0.0001,
      isCombining: true,
      isSoftHyphen: false,
      spaceBefore: false,
    });
    lb.text += ch;
    lb.endsWithSoftHyphen = false;
    return;
  }

  const [advStart, advEnd, bandLo, bandHi, bandSize] = projectGlyph(lb.dir, x, y, w, h);
  const emAdv = lineEmAdv(lb.dir, lb.refBand, aspect);
  const gap = advStart - lb.lastAdvEnd;
  const lastCh =
    lb.items.length > 0 ? lb.items[lb.items.length - 1].expanded : "";

  const explicitSpace = lb.pendingSpace && gap > -emAdv * 0.12;
  const geometricSpace =
    !lb.pendingSpace &&
    gap > Math.max(emAdv * 0.16, 0.0012) &&
    !noSpaceAfterChar(lastCh) &&
    !noSpaceBeforeChar(ch) &&
    !(isCjkChar(lastCh) && isCjkChar(ch));

  const insertedSpace =
    (explicitSpace || geometricSpace) && lb.text.length > 0 && !lb.text.endsWith(" ");

  if (insertedSpace) {
    lb.text += " ";
    if (!lb.firstWordDone && lb.firstWordLeft !== null) {
      lb.firstWordDone = true;
    }
  }
  if (lb.dir === "horizontal" && gap >= Math.max(emAdv * 3.5, 0.045)) {
    lb.hasTabularGap = true;
  }

  const expanded = isSoft ? "\u00AD" : expandLigature(ch);
  lb.items.push({
    idx,
    expanded,
    x,
    y,
    w,
    h,
    hasBox: true,
    isCombining: false,
    isSoftHyphen: isSoft,
    spaceBefore: insertedSpace,
  });
  lb.text += expanded;
  lb.endsWithSoftHyphen = isSoft;
  lb.pendingSpace = false;

  if (!lb.firstWordDone) {
    lb.firstWordLeft = lb.firstWordLeft === null ? x : Math.min(lb.firstWordLeft, x);
    lb.firstWordRight = lb.firstWordRight === null ? x + w : Math.max(lb.firstWordRight, x + w);
  }

  lb.left = Math.min(lb.left, x);
  lb.right = Math.max(lb.right, x + w);
  lb.lastAdvStart = advStart;
  lb.lastAdvEnd = Math.max(lb.lastAdvEnd, advEnd);

  if (bandSize >= lb.refBand * 0.55 && bandSize <= lb.refBand * 1.85) {
    lb.tailBandLo = lb.tailBandLo * 0.65 + bandLo * 0.35;
    lb.tailBandHi = lb.tailBandHi * 0.65 + bandHi * 0.35;
    lb.tailBandC = (lb.tailBandLo + lb.tailBandHi) * 0.5;
    lb.refBand = Math.max(lb.refBand * 0.7 + bandSize * 0.3, 0.004);
    lb.heights.push(h);
    lb.centersY.push(y + h * 0.5);
  } else if (lb.heights.length < 2 && bandSize > lb.refBand) {
    lb.tailBandLo = bandLo;
    lb.tailBandHi = bandHi;
    lb.tailBandC = (bandLo + bandHi) * 0.5;
    lb.refBand = Math.max(bandSize, 0.004);
    lb.heights.push(h);
    lb.centersY.push(y + h * 0.5);
  }
}

function finalizeLine(lb: LineBuilder): ParsedVisualLine | null {
  const fullText = lb.text.trim();
  if (!fullText || lb.items.length === 0) return null;
  const refH = Math.max(medianNum(lb.heights), 0.004);
  const centerY = medianNum(lb.centersY);
  const firstWordWidth =
    lb.firstWordLeft !== null && lb.firstWordRight !== null
      ? Math.max(0, lb.firstWordRight - lb.firstWordLeft)
      : 0;
  return {
    dir: lb.dir,
    items: lb.items,
    firstIdx: lb.items[0].idx,
    lastIdx: lb.items[lb.items.length - 1].idx,
    fullText,
    left: lb.left,
    right: lb.right,
    centerY,
    refH,
    refBand: lb.refBand,
    firstWordWidth,
    endsWithSoftHyphen: lb.endsWithSoftHyphen,
    hasTabularGap: lb.hasTabularGap,
    groupIdx: 0,
  };
}

function peekNextBoxGlyph(
  codePoints: string[],
  rects: [number, number, number, number][],
  len: number,
  start: number
): { x: number; y: number; w: number; h: number; idx: number; sawSpace: boolean } | null {
  let sawSpace = false;
  for (let j = start; j < len; j++) {
    const ch = codePoints[j] ?? "";
    if (isIgnorableChar(ch) || isNewlineChar(ch)) continue;
    if (isHorizontalSpace(ch)) {
      sawSpace = true;
      continue;
    }
    const [x, y, w, h] = rects[j];
    if (w > 0.0001 && h > 0.0001) {
      return { x, y, w, h, idx: j, sawSpace };
    }
  }
  return null;
}

function detectLineDir(
  x0: number,
  y0: number,
  w0: number,
  h0: number,
  codePoints: string[],
  rects: [number, number, number, number][],
  len: number,
  nextStart: number,
  aspect: number,
  angleDeg?: number
): LineDir {
  // Prefer exact visual angle from PDFium (FPDFText_GetCharAngle + /Rotate) when available.
  const angleDir = dirFromVisualAngle(angleDeg);
  if (angleDir !== null) return angleDir;

  // Geometric fallback only when character angle is unavailable.
  const g1 = peekNextBoxGlyph(codePoints, rects, len, nextStart);
  if (!g1) return "horizontal";
  const dxIso = g1.x + g1.w * 0.5 - (x0 + w0 * 0.5);
  const dyIso = (g1.y + g1.h * 0.5 - (y0 + h0 * 0.5)) * aspect;
  if (Math.abs(dyIso) <= Math.abs(dxIso) * 1.5) return "horizontal";

  const xOverlap = Math.min(x0 + w0, g1.x + g1.w) - Math.max(x0, g1.x);
  const maxW = Math.max(w0, g1.w);
  const minW = Math.min(w0, g1.w);
  if (xOverlap < minW * 0.25 || Math.abs(dxIso) > maxW * 0.65) return "horizontal";

  const emAdv = maxW / aspect;
  const rotatedShape = w0 >= h0 * aspect * 1.05 || g1.w >= g1.h * aspect * 1.05;
  const g2 = peekNextBoxGlyph(codePoints, rects, len, g1.idx + 1);
  let next2GoesHorizontal = false;
  if (g2) {
    const dx2 = g2.x + g2.w * 0.5 - (g1.x + g1.w * 0.5);
    const dy2 = (g2.y + g2.h * 0.5 - (g1.y + g1.h * 0.5)) * aspect;
    next2GoesHorizontal = Math.abs(dx2) > Math.abs(dy2) * 1.5;
  }
  if (dyIso < 0) {
    const gapUp = y0 - (g1.y + g1.h);
    const maxGap = g1.sawSpace ? emAdv * 1.5 : emAdv * 0.85;
    if (rotatedShape && !next2GoesHorizontal && gapUp >= -emAdv * 0.4 && gapUp <= maxGap) {
      return "vertical_up";
    }
  } else {
    const gapDown = g1.y - (y0 + h0);
    const tightDown = !g1.sawSpace && gapDown >= -emAdv * 0.4 && gapDown <= emAdv * 0.22;
    const spacedDown = g1.sawSpace && gapDown >= -emAdv * 0.25 && gapDown <= emAdv * 1.0;
    if ((tightDown || spacedDown) && rotatedShape && !next2GoesHorizontal) {
      return "vertical_down";
    }
  }
  return "horizontal";
}

function finalizeColumnGroup(lines: ParsedVisualLine[], indices: number[]): ColumnGroup {
  const lefts = indices.map((i) => lines[i].left);
  const rights = indices.map((i) => lines[i].right);
  const colLeft = lefts.length <= 3 ? Math.min(...lefts) : percentileNum(lefts, 0.2);
  const colRight = rights.length <= 3 ? Math.max(...rights) : percentileNum(rights, 0.85);

  const steps: number[] = [];
  for (let k = 1; k < indices.length; k++) {
    const a = lines[indices[k - 1]];
    const b = lines[indices[k]];
    const avgH = (a.refH + b.refH) * 0.5;
    const dy = b.centerY - a.centerY;
    if (dy >= avgH * 0.85 && dy <= avgH * 2.6) {
      steps.push(dy);
    }
  }
  const hasNormalStep = steps.length >= 2;
  const avgHGroup =
    indices.reduce((sum, i) => sum + lines[i].refH, 0) / Math.max(1, indices.length);
  const normalStep = steps.length > 0 ? percentileNum(steps, 0.35) : avgHGroup * 1.25;

  return {
    colLeft,
    colRight,
    colWidth: Math.max(0, colRight - colLeft),
    normalStep,
    hasNormalStep,
  };
}

function isAllCapsHeading(s: string): boolean {
  let letters = 0;
  for (const ch of s) {
    if (/\p{L}/u.test(ch)) {
      if (/\p{Ll}/u.test(ch)) return false;
      letters += 1;
    }
  }
  return letters >= 4;
}

function hasLowercase(s: string): boolean {
  return /\p{Ll}/u.test(s);
}

function firstLetter(s: string): string | null {
  const m = s.match(/\p{L}/u);
  return m ? m[0] : null;
}

function endsWithTerminalPunct(s: string): boolean {
  const trimmed = s.replace(/[\s"'”’)\]}»]+$/u, "");
  return /[.!?;;…]$/.test(trimmed);
}

const RE_UNCONDITIONAL_BULLET = /^(?:[-•●○▪▫■□▸▹►◆◇❖✓✔✗✘–—*+])\s+/;
const RE_NUMBERED_LIST = /^\(?\d{1,3}(?:\.\d{1,3})*[.)]\s+/;
const RE_ROMAN_LIST = /^(?:I|II|III|IV|V|VI|VII|VIII|IX|X|XI|XII)[.)]\s+/;
const RE_STRUCTURAL_HEADING =
  /^(?:Điều|Chương|Mục|Khoản|Phần|Phụ lục|Bảng|Hình|Chapter|Section|Article|Appendix|Table|Figure)\s+(?:\d+|[IVXLC]+)(?:[.:)\-–—\s]|$)/i;

function startsLetteredList(s: string, allowUpperDot: boolean): boolean {
  const t = s.trimStart();
  if (/^\(?[a-zđA-ZĐ]\)\s+/.test(t)) return true;
  if (allowUpperDot && /^[A-ZĐ]\.\s+/.test(t)) return true;
  return false;
}

function startsAnyListMarker(s: string): boolean {
  const t = s.trimStart();
  return (
    RE_UNCONDITIONAL_BULLET.test(t) ||
    RE_NUMBERED_LIST.test(t) ||
    RE_ROMAN_LIST.test(t) ||
    startsLetteredList(t, true)
  );
}

function looksLikeKeyValueLine(s: string): boolean {
  const t = s.trim();
  const colon = t.indexOf(":");
  if (colon < 2 || colon > 38) return false;
  const key = t.slice(0, colon);
  const val = t.slice(colon + 1);
  if (!val || !/^\s+\S/.test(val)) return false;
  return !/[.;?!]/.test(key);
}

function shouldJoinLines(
  a: ParsedVisualLine,
  b: ParsedVisualLine,
  group: ColumnGroup,
  aspect: number
): boolean {
  const avgH = (a.refH + b.refH) * 0.5;
  const emW = avgH * aspect;
  const dy = b.centerY - a.centerY;

  // 1. Non-downward jump or side-by-side segment
  if (dy <= avgH * 0.25) return false;

  // 2. Different horizontal columns
  if (Math.min(a.right, b.right) <= Math.max(a.left, b.left) - emW * 0.5) return false;

  // 3. Major font-size shift (heading <-> body, body <-> footnote)
  const hRatio = Math.max(a.refH, b.refH) / Math.max(0.0005, Math.min(a.refH, b.refH));
  if (hRatio > 1.32) return false;

  // 4. Vertical paragraph gap
  if (group.hasNormalStep) {
    if (dy > group.normalStep * 1.32 && dy - group.normalStep > avgH * 0.25) return false;
    if (dy > avgH * 2.8) return false;
  } else if (dy > avgH * 1.95) {
    return false;
  }

  // 5. Table rows / multi-column headers / TOC dotted leaders
  if (a.hasTabularGap && b.hasTabularGap) return false;
  if (
    a.fullText.includes("....") ||
    b.fullText.includes("....") ||
    a.fullText.includes(". . .") ||
    b.fullText.includes(". . .")
  ) {
    return false;
  }

  // 5b. Narrow single-token table/label columns (e.g. "1"\n"2"\n"3" or "A"\n"B"\n"C")
  if (
    group.colWidth < emW * 4.5 &&
    !a.endsWithSoftHyphen &&
    !a.fullText.endsWith("-") &&
    !a.fullText.includes(" ") &&
    !b.fullText.includes(" ")
  ) {
    return false;
  }

  // 6. List / bullet / numbered / section markers on line B
  const bTrim = b.fullText.trimStart();
  if (
    RE_UNCONDITIONAL_BULLET.test(bTrim) ||
    RE_NUMBERED_LIST.test(bTrim) ||
    RE_ROMAN_LIST.test(bTrim)
  ) {
    return false;
  }

  const aTerm = endsWithTerminalPunct(a.fullText) || a.fullText.endsWith(":");
  const aIsList = startsAnyListMarker(a.fullText);
  const spareRight = group.colRight - a.right;
  const colIsWide = group.colWidth >= emW * 10.0;
  const firstWordFits = colIsWide && spareRight >= b.firstWordWidth + emW * 1.2;

  if (startsLetteredList(bTrim, aTerm || aIsList || firstWordFits)) {
    return false;
  }
  if (RE_STRUCTURAL_HEADING.test(bTrim) && (aTerm || firstWordFits || b.left > a.left + emW)) {
    return false;
  }

  // 7. Colon ending on line A ("Nơi nhận:", "Bao gồm:")
  const bFirst = firstLetter(b.fullText);
  const bStartsLower = bFirst !== null && /\p{Ll}/u.test(bFirst);
  const bStartsUpper = bFirst !== null && /\p{Lu}/u.test(bFirst);

  if (a.fullText.endsWith(":")) {
    if (firstWordFits || !bStartsLower) return false;
  }

  // 8. ALL-CAPS heading followed by Mixed-Case line ("CỘNG HÒA..." / "Độc lập...")
  if (isAllCapsHeading(a.fullText) && hasLowercase(b.fullText) && bStartsUpper) {
    return false;
  }

  // 9. Consecutive key-value form lines ("Họ và tên: ..." / "Ngày sinh: ...")
  if (looksLikeKeyValueLine(a.fullText) && looksLikeKeyValueLine(b.fullText)) {
    return false;
  }

  // 10. First-line paragraph indent on line B (excluding centered text and hanging list indents)
  const indentDelta = b.left - a.left;
  const aCenter = (a.left + a.right) * 0.5;
  const bCenter = (b.left + b.right) * 0.5;
  const aWidth = a.right - a.left;
  const bWidth = b.right - b.left;
  const isCenteredPair =
    Math.abs(aCenter - bCenter) <= emW * 1.2 &&
    ((b.right < a.right - emW * 0.6 && b.left > a.left + emW * 0.6) ||
      (a.right < b.right - emW * 0.6 && a.left > b.left + emW * 0.6));

  if (isCenteredPair && aWidth < bWidth - b.firstWordWidth - emW) {
    return false;
  }

  const isHangingListContinuation =
    aIsList && !startsAnyListMarker(b.fullText) && indentDelta > 0 && indentDelta <= emW * 4.5;

  if (
    !isCenteredPair &&
    !isHangingListContinuation &&
    indentDelta >= emW * 1.1 &&
    b.left > group.colLeft + emW * 0.9
  ) {
    return false;
  }

  // 11. Short line A ("first-word fit" test for flush-left paragraph endings & headings)
  if (firstWordFits) {
    if (aTerm) return false;
    const lastCh = a.fullText[a.fullText.length - 1] ?? "";
    const aEndsMidClause =
      lastCh === "," || lastCh === "(" || lastCh === "–" || lastCh === "—" || lastCh === "-";
    const muchShorter =
      spareRight >= b.firstWordWidth + emW * 2.5 &&
      a.right < group.colRight - group.colWidth * 0.18;

    if (muchShorter && !isCenteredPair && !aEndsMidClause) {
      if (!bStartsLower || aWidth < group.colWidth * 0.35) {
        return false;
      }
    }
  }

  return true;
}

function finalizeOutputText(s: string): string {
  const hasGreek = /[\u0370-\u037D\u037F-\u03FF\u1F00-\u1FFF]/.test(s);
  if (!s.includes("\u00AD") && (hasGreek || !s.includes("\u037E"))) return s;
  let out = s.replace(/\u00AD/g, "-");
  if (!hasGreek) {
    out = out.replace(/\u037E/g, ";");
  }
  return out;
}

function joinTwoLineTexts(acc: string, nextRaw: string, prevEndsSoftHyphen: boolean): string {
  const next = nextRaw.trim();
  if (!next) return acc;
  if (!acc) return next;

  const prev = acc.trimEnd();
  if (!prev) return next;

  const prevChars = Array.from(prev);
  const nextChars = Array.from(next);
  const lastCh = prevChars[prevChars.length - 1] ?? "";
  const prevLastCh = prevChars.length >= 2 ? prevChars[prevChars.length - 2] : "";
  const nextFirst = nextChars[0] ?? "";

  // 1. Soft hyphen (\u00AD) or literal hyphen ('-' / '\u2010') at end of previous line
  if (prevEndsSoftHyphen || lastCh === "\u00AD" || lastCh === "-" || lastCh === "\u2010") {
    const isShy = lastCh === "\u00AD";
    const isHyphen = isShy || lastCh === "-" || lastCh === "\u2010";
    if (isHyphen) {
      const beforeIsWs = !prevLastCh || /\s/.test(prevLastCh);
      if (!beforeIsWs) {
        if (/^[a-z]$/.test(prevLastCh) && /^[a-z]$/.test(nextFirst)) {
          // English word-wrap hyphenation: "docu-" + "ment" -> "document"
          return prevChars.slice(0, -1).join("") + next;
        }
        // Compound/code hyphen: "NĐ-" + "CP" -> "NĐ-CP", "UTF-" + "8" -> "UTF-8"
        const base = isShy ? `${prevChars.slice(0, -1).join("")}-` : prev;
        return base + next;
      }
      if (isShy) {
        return `${prevChars.slice(0, -1).join("")}- ${next}`;
      }
    }
  }

  // 2. Trailing slash (URLs or codes like "30/2020/" + "NĐ-CP")
  if (lastCh === "/" && prevLastCh && !/\s/.test(prevLastCh)) {
    return prev + next;
  }

  // 3. CJK joins without space
  if (isCjkChar(lastCh) && isCjkChar(nextFirst)) {
    return prev + next;
  }

  // 4. Standard continuous prose join
  return `${prev} ${next}`;
}

function getParsedLayout(tm: PageTextMapWithAngles, aspectInput?: number): ParsedPageLayout {
  const aspect = safeAspect(aspectInput);
  const aspectKey = Math.round(aspect * 100);
  const cached = layoutCache.get(tm);
  if (cached && cached.aspectKey === aspectKey) {
    return cached;
  }

  const codePoints = Array.from(tm.text);
  const len = Math.min(codePoints.length, tm.rects.length);
  const angles = tm.angles;
  const charToLine = new Int32Array(len).fill(-1);
  const lines: ParsedVisualLine[] = [];
  let current: LineBuilder | null = null;

  const commitCurrent = () => {
    if (!current) return;
    const finished = finalizeLine(current);
    if (finished) {
      const lineIdx = lines.length;
      lines.push(finished);
      for (const item of finished.items) {
        charToLine[item.idx] = lineIdx;
      }
    }
    current = null;
  };

  for (let i = 0; i < len; i++) {
    const raw = codePoints[i] ?? "";
    if (isIgnorableChar(raw) || isNewlineChar(raw)) {
      continue;
    }
    if (isHorizontalSpace(raw)) {
      if (current) {
        current.pendingSpace = true;
      }
      continue;
    }

    const [rx, ry, rw, rh] = tm.rects[i];
    const hasBox = rw > 0.0001 && rh > 0.0001;
    if (!hasBox) {
      if (isCombiningMark(raw) && current) {
        current.items.push({
          idx: i,
          expanded: raw,
          x: rx,
          y: ry,
          w: rw,
          h: rh,
          hasBox: false,
          isCombining: true,
          isSoftHyphen: false,
          spaceBefore: false,
        });
        current.text += raw;
      } else if (isSoftHyphenChar(raw) && current) {
        current.items.push({
          idx: i,
          expanded: "\u00AD",
          x: rx,
          y: ry,
          w: rw,
          h: rh,
          hasBox: false,
          isCombining: false,
          isSoftHyphen: true,
          spaceBefore: false,
        });
        current.text += "\u00AD";
        current.endsWithSoftHyphen = true;
      }
      continue;
    }

    const ang = angles && i < angles.length ? angles[i] : undefined;
    if (current && sameVisualLine(current, rx, ry, rw, rh, aspect, ang)) {
      pushGlyphToLine(current, i, raw, rx, ry, rw, rh, aspect);
    } else {
      commitCurrent();
      const dir = detectLineDir(rx, ry, rw, rh, codePoints, tm.rects, len, i + 1, aspect, ang);
      current = createLineBuilder(dir, i, raw, rx, ry, rw, rh);
    }
  }
  commitCurrent();

  // Group visual lines into column regions
  const groups: ColumnGroup[] = [];
  if (lines.length > 0) {
    let curIndices = [0];
    for (let li = 1; li < lines.length; li++) {
      const prev = lines[li - 1];
      const cur = lines[li];
      const avgH = (prev.refH + cur.refH) * 0.5;
      const emW = avgH * aspect;
      const dy = cur.centerY - prev.centerY;
      const hRatio = Math.max(prev.refH, cur.refH) / Math.max(0.0005, Math.min(prev.refH, cur.refH));
      const horizOverlap = Math.min(prev.right, cur.right) - Math.max(prev.left, cur.left);

      const sameGroup =
        prev.dir === "horizontal" &&
        cur.dir === "horizontal" &&
        dy >= -avgH * 0.3 &&
        dy <= avgH * 4.5 &&
        hRatio <= 1.45 &&
        horizOverlap > -emW * 0.5;

      if (sameGroup) {
        curIndices.push(li);
      } else {
        const gIdx = groups.length;
        for (const idx of curIndices) lines[idx].groupIdx = gIdx;
        groups.push(finalizeColumnGroup(lines, curIndices));
        curIndices = [li];
      }
    }
    const gIdx = groups.length;
    for (const idx of curIndices) lines[idx].groupIdx = gIdx;
    groups.push(finalizeColumnGroup(lines, curIndices));
  }

  // Precompute line-to-line join decisions across the page
  const joinWithNext = new Array<boolean>(lines.length).fill(false);
  const sameRowWithNext = new Array<boolean>(lines.length).fill(false);
  for (let li = 0; li + 1 < lines.length; li++) {
    const a = lines[li];
    const b = lines[li + 1];
    if (a.dir !== "horizontal" || b.dir !== "horizontal") continue;
    const avgH = (a.refH + b.refH) * 0.5;
    if (
      Math.abs(b.centerY - a.centerY) <= avgH * 0.5 &&
      b.left >= a.right - avgH * aspect * 0.2
    ) {
      sameRowWithNext[li] = true;
    } else if (a.groupIdx === b.groupIdx) {
      joinWithNext[li] = shouldJoinLines(a, b, groups[a.groupIdx], aspect);
    }
  }

  const parsed: ParsedPageLayout = {
    aspectKey,
    aspect,
    codePoints,
    len,
    lines,
    groups,
    charToLine,
    joinWithNext,
    sameRowWithNext,
  };
  layoutCache.set(tm, parsed);
  return parsed;
}

/**
 * Find the nearest selectable character index in `tm` to normalized page point `(nx, ny)`.
 * Skips zero-area synthetic control characters (`\r`, `\n`, synthetic spaces) and weights
 * cross-line proximity strongly (vertical offset for horizontal lines, horizontal offset for
 * vertical rotated lines) so drag selection stays locked to the cursor's line.
 */
export function findNearestCharIndex(
  tm: PageTextMapWithAngles,
  nx: number,
  ny: number,
  aspect?: number
): number {
  const len = tm.rects.length;
  if (len === 0) return -1;

  const layout = getParsedLayout(tm, aspect);
  let bestIdx = -1;
  let bestScore = Infinity;
  let bestCenterDist = Infinity;

  for (let i = 0; i < len; i++) {
    const [rx, ry, rw, rh] = tm.rects[i];
    if (rw <= 0.0001 || rh <= 0.0001) continue;

    const lineIdx = i < layout.charToLine.length ? layout.charToLine[i] : -1;
    let isVertical = lineIdx >= 0 && layout.lines[lineIdx].dir !== "horizontal";
    if (lineIdx < 0 && tm.angles && i < tm.angles.length) {
      const aDir = dirFromVisualAngle(tm.angles[i]);
      isVertical = aDir !== null && aDir !== "horizontal";
    }

    const vx = nx < rx ? rx - nx : nx > rx + rw ? nx - (rx + rw) : 0;
    const vy = ny < ry ? ry - ny : ny > ry + rh ? ny - (ry + rh) : 0;
    const score = isVertical
      ? vx * 4.5 * (vx * 4.5) + vy * vy
      : vx * vx + vy * 4.5 * (vy * 4.5);

    const cx = rx + rw * 0.5;
    const cy = ry + rh * 0.5;
    const centerDist = (cx - nx) * (cx - nx) + (cy - ny) * (cy - ny);

    if (score < bestScore - 1e-12 || (Math.abs(score - bestScore) <= 1e-12 && centerDist < bestCenterDist)) {
      bestScore = score;
      bestCenterDist = centerDist;
      bestIdx = i;
    }
  }

  return bestIdx;
}

/**
 * Find word boundaries `[lo, hi]` around character index `idx` for double-click selection.
 * Respects both explicit whitespace and geometric inter-word spaces.
 */
export function findWordBoundsAt(
  tm: PageTextMapWithAngles,
  idx: number,
  aspect?: number
): [number, number] | null {
  const layout = getParsedLayout(tm, aspect);
  if (idx < 0 || idx >= layout.len) return null;

  const lineIdx = layout.charToLine[idx];
  if (lineIdx < 0) return null;

  const line = layout.lines[lineIdx];
  const pos = line.items.findIndex((it) => it.idx === idx);
  if (pos < 0) return null;

  let loPos = pos;
  while (loPos > 0 && !line.items[loPos].spaceBefore) {
    loPos -= 1;
  }
  let hiPos = pos;
  while (hiPos + 1 < line.items.length && !line.items[hiPos + 1].spaceBefore) {
    hiPos += 1;
  }
  return [line.items[loPos].idx, line.items[hiPos].idx];
}

/**
 * Find continuous paragraph boundaries `[lo, hi]` around character index `idx` for triple-click selection.
 */
export function findParagraphBoundsAt(
  tm: PageTextMapWithAngles,
  idx: number,
  aspect?: number
): [number, number] | null {
  const layout = getParsedLayout(tm, aspect);
  if (idx < 0 || idx >= layout.len) return null;

  const lineIdx = layout.charToLine[idx];
  if (lineIdx < 0) return null;

  let startLine = lineIdx;
  while (startLine > 0 && (layout.joinWithNext[startLine - 1] || layout.sameRowWithNext[startLine - 1])) {
    startLine -= 1;
  }
  let endLine = lineIdx;
  while (endLine + 1 < layout.lines.length && (layout.joinWithNext[endLine] || layout.sameRowWithNext[endLine])) {
    endLine += 1;
  }
  return [layout.lines[startLine].firstIdx, layout.lines[endLine].lastIdx];
}

/**
 * Build visual highlight rectangles and clean, continuous, paragraph-aware text
 * for a character range `[a, b]` on `tm`.
 *
 * - `rects` stay strictly split per visual line (and across wide column gaps) so
 *   selection overlays and highlight/underline annotations stay geometrically exact.
 * - `text` joins soft-wrapped lines and strips spurious mid-line PDFium line breaks
 *   while preserving intentional paragraph, heading, list, and table breaks.
 */
export function buildTextSelection(
  tm: PageTextMapWithAngles,
  a: number,
  b: number,
  aspect?: number
): { rects: NormRect[]; text: string } {
  const layout = getParsedLayout(tm, aspect);
  if (layout.len === 0 || a < 0 || b < 0) return { rects: [], text: "" };

  const lo = Math.max(0, Math.min(a, b));
  const hi = Math.min(layout.len - 1, Math.max(a, b));

  // Fallback for pages where PDFium returned text without character bounding boxes
  if (layout.lines.length === 0) {
    let raw = "";
    for (let i = lo; i <= hi; i++) {
      const ch = layout.codePoints[i] ?? "";
      if (isIgnorableChar(ch) || ch === "\r") continue;
      raw += isSoftHyphenChar(ch) ? "\u00AD" : expandLigature(ch);
    }
    return { rects: [], text: finalizeOutputText(raw.trim()) };
  }

  const rects: NormRect[] = [];
  const selectedSlices: {
    lineIdx: number;
    text: string;
    endsWithSoftHyphen: boolean;
  }[] = [];

  for (let li = 0; li < layout.lines.length; li++) {
    const line = layout.lines[li];
    if (line.lastIdx < lo || line.firstIdx > hi) continue;

    let sliceText = "";
    let endsSoft = false;
    let curRect: NormRect | null = null;
    const maxRectGap = Math.max(
      lineEmAdv(line.dir, line.refBand, layout.aspect) * 1.8,
      0.025
    );

    for (const item of line.items) {
      if (item.idx < lo || item.idx > hi) continue;

      if (sliceText.length > 0 && item.spaceBefore && !item.isCombining && !sliceText.endsWith(" ")) {
        sliceText += " ";
      }
      sliceText += item.expanded;
      endsSoft = item.isSoftHyphen;

      if (item.hasBox) {
        if (!curRect) {
          curRect = { x: item.x, y: item.y, w: item.w, h: item.h };
        } else {
          const closeAlongLine =
            line.dir === "horizontal"
              ? item.x <= curRect.x + curRect.w + maxRectGap && item.x >= curRect.x - 0.01
              : line.dir === "vertical_down"
                ? item.y <= curRect.y + curRect.h + maxRectGap && item.y >= curRect.y - 0.01
                : curRect.y <= item.y + item.h + maxRectGap &&
                  item.y <= curRect.y + curRect.h + 0.01;
          if (closeAlongLine) {
            const left = Math.min(curRect.x, item.x);
            const top = Math.min(curRect.y, item.y);
            const right = Math.max(curRect.x + curRect.w, item.x + item.w);
            const bottom = Math.max(curRect.y + curRect.h, item.y + item.h);
            curRect = { x: left, y: top, w: right - left, h: bottom - top };
          } else {
            rects.push(curRect);
            curRect = { x: item.x, y: item.y, w: item.w, h: item.h };
          }
        }
      }
    }

    if (curRect) {
      rects.push(curRect);
    }

    const trimmedSlice = sliceText.trim();
    if (trimmedSlice) {
      selectedSlices.push({
        lineIdx: li,
        text: trimmedSlice,
        endsWithSoftHyphen: endsSoft,
      });
    }
  }

  if (selectedSlices.length === 0) {
    return { rects, text: "" };
  }

  let out = selectedSlices[0].text;
  for (let si = 1; si < selectedSlices.length; si++) {
    const prev = selectedSlices[si - 1];
    const cur = selectedSlices[si];
    const consecutive = cur.lineIdx === prev.lineIdx + 1;

    if (consecutive && layout.sameRowWithNext[prev.lineIdx]) {
      out = `${out.trimEnd()} ${cur.text}`;
    } else if (consecutive && layout.joinWithNext[prev.lineIdx]) {
      out = joinTwoLineTexts(out, cur.text, prev.endsWithSoftHyphen);
    } else {
      out = `${out.trimEnd()}\n${cur.text}`;
    }
  }

  return {
    rects,
    text: finalizeOutputText(out.trim()),
  };
}
