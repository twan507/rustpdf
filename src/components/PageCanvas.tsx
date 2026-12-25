import React, { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  ArrowDownToLine,
  ArrowUpToLine,
  Copy,
  FoldVertical,
  Highlighter,
  Combine,
  Scissors,
  Underline,
  X,
} from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import { InlineTextOverlay, type InlineTextApplyPayload } from "./InlineTextOverlay";
import { TextCutLayer } from "./TextCutLayer";
import {
  computeAspectLockedRect,
  computeGroupBounds,
  computeObjectSmartSnap,
  computeRotationDeltaDeg,
  hitTestPageObjects,
  marqueeIntersectsObject,
  type SmartSnapGuide,
} from "../utils/editorGeometry";
import { paragraphToRuns, runsToPlainText } from "../utils/richTextRuns";
import {
  buildTextSelection,
  findNearestCharIndex,
  findParagraphBoundsAt,
  findWordBoundsAt,
} from "../utils/pdfTextCopy";
import {
  computePageRenderScale,
  fetchCachedPageUrl,
  fetchCachedTileUrl,
  getCachedPageUrl,
  type RenderPriority,
} from "../api/renderCache";
import { strings, type Lang } from "../i18n/vi";
import type {
  AnnotationInfo,
  AnnotTool,
  CreateAnnotationReq,
  DocInfo,
  FontFamilyInfo,
  InteractionMode,
  MeasurementItem,
  MeasureTool,
  MeasureUnit,
  NormRect,
  PageDimensionInfo,
  PageGuide,
  PageObjectInfo,
  PageTextMap,
  ParagraphInfo,
  ParagraphRunInput,
  PdfSignatureStatus,
  ReplaceParagraphReq,
  RulerUnit,
  ScrollMode,
  SearchMatch,
  ShapeTextSpec,
  ViewportTracker,
} from "../types";
import {
  chooseRulerStep,
  computeGridSnapStepNorm,
  formatGuideReadout,
  formatRulerLabel,
  PT_PER_UNIT,
} from "../utils/rulerMath";

interface PageCanvasProps {
  lang: Lang;
  doc: DocInfo;
  globalRenderRev: number;
  pageRevisions: Record<number, number>;
  pageIndex: number;
  onPageChange: (pageIndex: number) => void;
  onJumpPage: (pageIndex: number) => void;
  scrollRequest: { page: number; seq: number } | null;
  fitRequest: { kind: "page" | "width"; seq: number } | null;
  scrollMode: ScrollMode;
  viewportTracker: ViewportTracker;
  zoom: number;
  onZoomChange?: (z: number) => void;
  mode: InteractionMode;
  objects: PageObjectInfo[];
  selectedObjIndex: number | null;
  selectedObjIndices?: number[];
  onSelectObj: (idx: number | null) => void;
  onSelectObjs?: (indices: number[]) => void;
  searchHighlights: SearchMatch[];
  fonts: FontFamilyInfo[];
  cropRect: NormRect;
  setCropRect: (r: NormRect) => void;
  onTransformObj: (
    pageIdx: number,
    objIdx: number,
    dxNorm: number,
    dyNorm: number,
    sx: number,
    sy: number
  ) => Promise<void> | void;
  onTransformObjectsBatch?: (
    pageIdx: number,
    objIndices: number[],
    dxNorm: number,
    dyNorm: number,
    sx: number,
    sy: number,
    rotateDeg: number,
    flipH: boolean,
    flipV: boolean
  ) => Promise<void> | void;
  onReplaceText: (
    pageIdx: number,
    objIdx: number,
    text: string,
    font: string,
    bold: boolean,
    italic: boolean,
    size: number,
    rgba: [number, number, number, number]
  ) => void;
  onAddText: (
    pageIdx: number,
    text: string,
    nx: number,
    ny: number,
    font: string,
    bold: boolean,
    italic: boolean,
    size: number,
    rgba: [number, number, number, number]
  ) => void;
  onSetShapeText?: (pageIdx: number, objIdx: number, spec: ShapeTextSpec) => Promise<void> | void;
  onCopyText?: (text: string) => void;
  annotTool?: AnnotTool;
  annotColor?: string;
  annotStrokeWidth?: number;
  pageAnnotations?: AnnotationInfo[];
  onAddAnnotation?: (pageIdx: number, req: CreateAnnotationReq) => Promise<void> | void;
  selectedAnnotIndex?: number | null;
  onSelectAnnot?: (idx: number | null) => void;
  onUpdateAnnotation?: (
    pageIdx: number,
    annotIdx: number,
    newRect: NormRect | null,
    newColor: [number, number, number, number] | null,
    newContents: string | null
  ) => Promise<void> | void;
  onDeleteAnnotation?: (pageIdx: number, annotIdx: number) => Promise<void> | void;
  measureTool?: MeasureTool;
  measureScaleRatio?: number;
  measureUnit?: MeasureUnit;
  calibratingScale?: boolean;
  calibratedMmPerPt?: number | null;
  measurements?: MeasurementItem[];
  onAddMeasurement?: (item: Omit<MeasurementItem, "id">) => void;
  onDeleteMeasurement?: (id: string) => void;
  onFinishCalibrate?: (distPt: number, realMm: number) => void;
  onCancelCalibrate?: () => void;
  pendingRedactions?: { pageIndex: number; rect: NormRect }[];
  onAddPendingRedaction?: (pageIndex: number, rect: NormRect) => void;
  onRemovePendingRedaction?: (index: number) => void;
  paragraphs?: ParagraphInfo[];
  onReplaceParagraph?: (req: ReplaceParagraphReq) => void;
  onJoinParagraphs?: (pageIdx: number, paras: ParagraphInfo[]) => Promise<void> | void;
  onSplitTextBlock?: (req: ReplaceParagraphReq, charsBefore: number) => Promise<void> | void;
  reflowView?: boolean;
  onExitReflow?: () => void;
  onOpenOcr?: () => void;
  onSwitchToSelect?: () => void;
  signatures?: PdfSignatureStatus[];
  onInspectSignature?: (sig: PdfSignatureStatus, idx: number) => void;
  theme?: "light" | "dark";
  isFullscreen?: boolean;
  showRulers?: boolean;
  showGrid?: boolean;
  snapToGrid?: boolean;
  rulerUnit?: RulerUnit;
  onCycleRulerUnit?: () => void;
  guides?: PageGuide[];
  onAddGuide?: (guide: Omit<PageGuide, "id">) => void;
  onUpdateGuide?: (id: string, posNorm: number) => void;
  onDeleteGuide?: (id: string) => void;
  onClearPageGuides?: (pageIndex: number) => void;
}

type DragKind =
  | "move_obj"
  | "resize_obj_nw"
  | "resize_obj_n"
  | "resize_obj_ne"
  | "resize_obj_e"
  | "resize_obj_se"
  | "resize_obj_s"
  | "resize_obj_sw"
  | "resize_obj_w"
  | "rotate_obj"
  | "move_annot"
  | "resize_annot_nw"
  | "resize_annot_n"
  | "resize_annot_ne"
  | "resize_annot_e"
  | "resize_annot_se"
  | "resize_annot_s"
  | "resize_annot_sw"
  | "resize_annot_w"
  | "move_crop"
  | "resize_crop_nw"
  | "resize_crop_ne"
  | "resize_crop_sw"
  | "resize_crop_se";

interface DragState {
  kind: DragKind;
  objIdx: number;
  objIndices?: number[];
  startX: number;
  startY: number;
  dxNorm: number;
  dyNorm: number;
  moved: boolean;
  committing: boolean;
  origRect: NormRect;
  stageW: number;
  stageH: number;
  altKey: boolean;
  shiftKey?: boolean;
  centerPx?: { x: number; y: number };
  rotateDeg?: number;
  origRectsByIdx?: Record<number, NormRect>;
}

/** Dashed cut lines between the lines of a text block; clicking one splits the block there. */
const TextCuts: React.FC<{
  para: ParagraphInfo;
  tip: string;
  onCut: (charsBefore: number) => void;
}> = ({ para, tip, onCut }) => {
  const lines = para.lines ?? [];
  if (lines.length < 2 || Math.abs(para.angle_deg ?? 0) > 1) return null;
  let before = 0;
  return (
    <>
      {lines.slice(1).map((line, i) => {
        const above = lines[i].norm_rect;
        before += [...lines[i].text.replace(/\s/g, "")].length;
        const charsBefore = before;
        const y = (above.y + above.h + line.norm_rect.y) / 2;
        return (
          <button
            key={i}
            type="button"
            className="text-cut"
            data-tool="cut-text-block"
            style={{ top: `${((y - para.norm_rect.y) / Math.max(1e-6, para.norm_rect.h)) * 100}%` }}
            title={tip}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => {
              e.stopPropagation();
              onCut(charsBefore);
            }}
          >
            <Scissors size={12} />
          </button>
        );
      })}
    </>
  );
};

interface TextEditorState {
  pageIdx: number;
  isNew: boolean;
  objIdx: number;
  nx: number;
  ny: number;
  normRect: NormRect;
  columnWidthPt: number;
  angleDeg: number;
  text: string;
  font: string;
  bold: boolean;
  italic: boolean;
  size: number;
  color: string;
  runs: ParagraphRunInput[];
  align: "left" | "center" | "right" | "justify";
  lineSpacingPt: number;
  pushBelow: boolean;
  firstBaselineNorm?: [number, number] | null;
}

interface ParagraphEditorState {
  pageIdx: number;
  para: ParagraphInfo;
  objIndices: number[];
  columnWidthPt: number;
  origNormRect: NormRect;
  angleDeg: number;
  firstBaselineNorm: [number, number] | null;
  text: string;
  font: string;
  bold: boolean;
  italic: boolean;
  size: number;
  color: string;
  runs: ParagraphRunInput[];
  align: "left" | "center" | "right" | "justify";
  lineSpacingPt: number;
  pushBelow: boolean;
}

interface ShapeEditorState {
  pageIdx: number;
  objIdx: number;
  spec: ShapeTextSpec;
}

function hexToRgba(hex: string): [number, number, number, number] {
  const clean = hex.replace("#", "");
  const r = parseInt(clean.slice(0, 2), 16) || 0;
  const g = parseInt(clean.slice(2, 4), 16) || 0;
  const b = parseInt(clean.slice(4, 6), 16) || 0;
  return [r, g, b, 255];
}

function rgbaToHex(rgba: [number, number, number, number]): string {
  const toH = (n: number) => n.toString(16).padStart(2, "0");
  return `#${toH(rgba[0])}${toH(rgba[1])}${toH(rgba[2])}`;
}

function matchFontFamily(pdfFontName: string | null, fonts: FontFamilyInfo[]): string {
  const fallback = fonts[0]?.family ?? "Arial";
  if (!pdfFontName || fonts.length === 0) return fallback;
  const cleaned = pdfFontName.replace(/^[A-Z]{6}\+/, "").toLowerCase();
  const exact = fonts.find((f) => cleaned === f.family.toLowerCase());
  if (exact) return exact.family;
  const partial = fonts.find(
    (f) => cleaned.includes(f.family.toLowerCase()) || f.family.toLowerCase().includes(cleaned)
  );
  return partial ? partial.family : fallback;
}

const PAGE_EDGE_SNAP_PX = 8;
const GUIDE_SNAP_PX = 7;
const GRID_SNAP_PX = 6;
const PASTEBOARD_MOVE_MARGIN = 0.35;
const PASTEBOARD_RESIZE_MIN = -2.0;
const PASTEBOARD_RESIZE_MAX = 3.0;
const REFLOW_INLINE_NORM_RECT: NormRect = { x: 0.02, y: 0.25, w: 0.96, h: 0.6 };

interface SnapContext {
  snapToGrid: boolean;
  gridStepNormX: number;
  gridStepNormY: number;
  vGuides: number[];
  hGuides: number[];
}

interface PreviewRectResult {
  rect: NormRect;
  snapLeft: boolean;
  snapRight: boolean;
  snapTop: boolean;
  snapBottom: boolean;
  snapGuideXs: number[];
  snapGuideYs: number[];
  snapGridX?: boolean;
  snapGridY?: boolean;
}

function findNearestGuide(
  val: number,
  guides: number[],
  thresh: number
): number | null {
  let best: number | null = null;
  let bestDist = thresh;
  for (const g of guides) {
    const d = Math.abs(val - g);
    if (d <= bestDist) {
      bestDist = d;
      best = g;
    }
  }
  return best;
}

function findNearestGridLine(
  val: number,
  step: number,
  thresh: number
): number | null {
  if (step <= 0) return null;
  const snapped = Math.round(val / step) * step;
  return Math.abs(val - snapped) <= thresh ? snapped : null;
}

function computePreviewRectWithSnap(
  orig: NormRect,
  kind: DragKind,
  dx: number,
  dy: number,
  stageW: number,
  stageH: number,
  bypassSnap = false,
  snapCtx?: SnapContext
): PreviewRectResult {
  const snapX = stageW > 1 ? PAGE_EDGE_SNAP_PX / stageW : 0.012;
  const snapY = stageH > 1 ? PAGE_EDGE_SNAP_PX / stageH : 0.012;
  const guideSnapX = stageW > 1 ? GUIDE_SNAP_PX / stageW : 0.01;
  const guideSnapY = stageH > 1 ? GUIDE_SNAP_PX / stageH : 0.01;
  const gridThreshX =
    snapCtx && snapCtx.gridStepNormX > 0
      ? Math.min(stageW > 1 ? GRID_SNAP_PX / stageW : 0.009, snapCtx.gridStepNormX * 0.35)
      : 0;
  const gridThreshY =
    snapCtx && snapCtx.gridStepNormY > 0
      ? Math.min(stageH > 1 ? GRID_SNAP_PX / stageH : 0.009, snapCtx.gridStepNormY * 0.35)
      : 0;

  if (kind === "move_obj" || kind === "move_annot") {
    let x = Math.max(
      -orig.w - PASTEBOARD_MOVE_MARGIN,
      Math.min(1 + PASTEBOARD_MOVE_MARGIN, orig.x + dx)
    );
    let y = Math.max(
      -orig.h - PASTEBOARD_MOVE_MARGIN,
      Math.min(1 + PASTEBOARD_MOVE_MARGIN, orig.y + dy)
    );
    const snapGuideXs: number[] = [];
    const snapGuideYs: number[] = [];
    let snapGridX = false;
    let snapGridY = false;

    if (!bypassSnap) {
      let xLocked = false;
      const dLeft = Math.abs(x);
      const dRight = Math.abs(x + orig.w - 1);
      if (dLeft <= snapX && dLeft <= dRight) {
        x = 0;
        xLocked = true;
      } else if (dRight <= snapX) {
        x = 1 - orig.w;
        xLocked = true;
      }

      if (!xLocked && snapCtx && snapCtx.vGuides.length > 0) {
        let bestDelta = guideSnapX + 1;
        let bestPos = x;
        let hitGuide: number | null = null;
        for (const g of snapCtx.vGuides) {
          const candidates: [number, number][] = [
            [Math.abs(x - g), g],
            [Math.abs(x + orig.w - g), g - orig.w],
            [Math.abs(x + orig.w * 0.5 - g), g - orig.w * 0.5],
          ];
          for (const [d, candidateX] of candidates) {
            if (d <= guideSnapX && d < bestDelta) {
              bestDelta = d;
              bestPos = candidateX;
              hitGuide = g;
            }
          }
        }
        if (hitGuide !== null) {
          x = bestPos;
          xLocked = true;
          snapGuideXs.push(hitGuide);
        }
      }

      if (!xLocked && snapCtx?.snapToGrid && gridThreshX > 0) {
        const gL = findNearestGridLine(x, snapCtx.gridStepNormX, gridThreshX);
        const gR = findNearestGridLine(x + orig.w, snapCtx.gridStepNormX, gridThreshX);
        if (gL !== null && (gR === null || Math.abs(x - gL) <= Math.abs(x + orig.w - gR))) {
          x = gL;
          snapGridX = true;
        } else if (gR !== null) {
          x = gR - orig.w;
          snapGridX = true;
        }
      }

      let yLocked = false;
      const dTop = Math.abs(y);
      const dBottom = Math.abs(y + orig.h - 1);
      if (dTop <= snapY && dTop <= dBottom) {
        y = 0;
        yLocked = true;
      } else if (dBottom <= snapY) {
        y = 1 - orig.h;
        yLocked = true;
      }

      if (!yLocked && snapCtx && snapCtx.hGuides.length > 0) {
        let bestDelta = guideSnapY + 1;
        let bestPos = y;
        let hitGuide: number | null = null;
        for (const g of snapCtx.hGuides) {
          const candidates: [number, number][] = [
            [Math.abs(y - g), g],
            [Math.abs(y + orig.h - g), g - orig.h],
            [Math.abs(y + orig.h * 0.5 - g), g - orig.h * 0.5],
          ];
          for (const [d, candidateY] of candidates) {
            if (d <= guideSnapY && d < bestDelta) {
              bestDelta = d;
              bestPos = candidateY;
              hitGuide = g;
            }
          }
        }
        if (hitGuide !== null) {
          y = bestPos;
          yLocked = true;
          snapGuideYs.push(hitGuide);
        }
      }

      if (!yLocked && snapCtx?.snapToGrid && gridThreshY > 0) {
        const gT = findNearestGridLine(y, snapCtx.gridStepNormY, gridThreshY);
        const gB = findNearestGridLine(y + orig.h, snapCtx.gridStepNormY, gridThreshY);
        if (gT !== null && (gB === null || Math.abs(y - gT) <= Math.abs(y + orig.h - gB))) {
          y = gT;
          snapGridY = true;
        } else if (gB !== null) {
          y = gB - orig.h;
          snapGridY = true;
        }
      }
    }

    const snapLeft = !bypassSnap && Math.abs(x) <= 0.0015;
    const snapRight = !bypassSnap && Math.abs(x + orig.w - 1) <= 0.0015;
    const snapTop = !bypassSnap && Math.abs(y) <= 0.0015;
    const snapBottom = !bypassSnap && Math.abs(y + orig.h - 1) <= 0.0015;

    return {
      rect: { x, y, w: orig.w, h: orig.h },
      snapLeft,
      snapRight,
      snapTop,
      snapBottom,
      snapGuideXs,
      snapGuideYs,
      snapGridX,
      snapGridY,
    };
  }

  const minDim = 0.015;
  let left = orig.x;
  let top = orig.y;
  let right = orig.x + orig.w;
  let bottom = orig.y + orig.h;

  const moveL = kind.endsWith("_nw") || kind.endsWith("_sw") || kind.endsWith("_w");
  const moveR = kind.endsWith("_ne") || kind.endsWith("_se") || kind.endsWith("_e");
  const moveT = kind.endsWith("_nw") || kind.endsWith("_ne") || kind.endsWith("_n");
  const moveB = kind.endsWith("_sw") || kind.endsWith("_se") || kind.endsWith("_s");

  let snapLeft = false;
  let snapRight = false;
  let snapTop = false;
  let snapBottom = false;
  const snapGuideXs: number[] = [];
  const snapGuideYs: number[] = [];
  let snapGridX = false;
  let snapGridY = false;

  if (moveL) {
    left = Math.max(PASTEBOARD_RESIZE_MIN, Math.min(right - minDim, orig.x + dx));
    if (!bypassSnap) {
      let locked = false;
      if (Math.abs(left) <= snapX && 0 <= right - minDim) {
        left = 0;
        snapLeft = true;
        locked = true;
      } else if (Math.abs(left - 1) <= snapX && 1 <= right - minDim) {
        left = 1;
        snapRight = true;
        locked = true;
      }
      if (!locked && snapCtx?.vGuides.length) {
        const g = findNearestGuide(left, snapCtx.vGuides, guideSnapX);
        if (g !== null && g <= right - minDim) {
          left = g;
          locked = true;
          snapGuideXs.push(g);
        }
      }
      if (!locked && snapCtx?.snapToGrid && gridThreshX > 0) {
        const gl = findNearestGridLine(left, snapCtx.gridStepNormX, gridThreshX);
        if (gl !== null && gl <= right - minDim) {
          left = gl;
          snapGridX = true;
        }
      }
    }
  }
  if (moveR) {
    right = Math.min(PASTEBOARD_RESIZE_MAX, Math.max(left + minDim, orig.x + orig.w + dx));
    if (!bypassSnap) {
      let locked = false;
      if (Math.abs(right - 1) <= snapX && 1 >= left + minDim) {
        right = 1;
        snapRight = true;
        locked = true;
      } else if (Math.abs(right) <= snapX && 0 >= left + minDim) {
        right = 0;
        snapLeft = true;
        locked = true;
      }
      if (!locked && snapCtx?.vGuides.length) {
        const g = findNearestGuide(right, snapCtx.vGuides, guideSnapX);
        if (g !== null && g >= left + minDim) {
          right = g;
          locked = true;
          snapGuideXs.push(g);
        }
      }
      if (!locked && snapCtx?.snapToGrid && gridThreshX > 0) {
        const gl = findNearestGridLine(right, snapCtx.gridStepNormX, gridThreshX);
        if (gl !== null && gl >= left + minDim) {
          right = gl;
          snapGridX = true;
        }
      }
    }
  }
  if (moveT) {
    top = Math.max(PASTEBOARD_RESIZE_MIN, Math.min(bottom - minDim, orig.y + dy));
    if (!bypassSnap) {
      let locked = false;
      if (Math.abs(top) <= snapY && 0 <= bottom - minDim) {
        top = 0;
        snapTop = true;
        locked = true;
      } else if (Math.abs(top - 1) <= snapY && 1 <= bottom - minDim) {
        top = 1;
        snapBottom = true;
        locked = true;
      }
      if (!locked && snapCtx?.hGuides.length) {
        const g = findNearestGuide(top, snapCtx.hGuides, guideSnapY);
        if (g !== null && g <= bottom - minDim) {
          top = g;
          locked = true;
          snapGuideYs.push(g);
        }
      }
      if (!locked && snapCtx?.snapToGrid && gridThreshY > 0) {
        const gl = findNearestGridLine(top, snapCtx.gridStepNormY, gridThreshY);
        if (gl !== null && gl <= bottom - minDim) {
          top = gl;
          snapGridY = true;
        }
      }
    }
  }
  if (moveB) {
    bottom = Math.min(PASTEBOARD_RESIZE_MAX, Math.max(top + minDim, orig.y + orig.h + dy));
    if (!bypassSnap) {
      let locked = false;
      if (Math.abs(bottom - 1) <= snapY && 1 >= top + minDim) {
        bottom = 1;
        snapBottom = true;
        locked = true;
      } else if (Math.abs(bottom) <= snapY && 0 >= top + minDim) {
        bottom = 0;
        snapTop = true;
        locked = true;
      }
      if (!locked && snapCtx?.hGuides.length) {
        const g = findNearestGuide(bottom, snapCtx.hGuides, guideSnapY);
        if (g !== null && g >= top + minDim) {
          bottom = g;
          locked = true;
          snapGuideYs.push(g);
        }
      }
      if (!locked && snapCtx?.snapToGrid && gridThreshY > 0) {
        const gl = findNearestGridLine(bottom, snapCtx.gridStepNormY, gridThreshY);
        if (gl !== null && gl >= top + minDim) {
          bottom = gl;
          snapGridY = true;
        }
      }
    }
  }

  return {
    rect: { x: left, y: top, w: right - left, h: bottom - top },
    snapLeft,
    snapRight,
    snapTop,
    snapBottom,
    snapGuideXs,
    snapGuideYs,
    snapGridX,
    snapGridY,
  };
}

function computeObjectDragResult(
  orig: NormRect,
  kind: DragKind,
  dx: number,
  dy: number,
  stageW: number,
  stageH: number,
  altKey: boolean,
  shiftKey: boolean,
  snapCtx: SnapContext | undefined,
  objects: PageObjectInfo[],
  dragIndices: number[]
): PreviewRectResult & { smartGuides: SmartSnapGuide[] } {
  const isCornerResize =
    kind === "resize_obj_nw" ||
    kind === "resize_obj_ne" ||
    kind === "resize_obj_sw" ||
    kind === "resize_obj_se";
  if (shiftKey && isCornerResize) {
    return {
      rect: computeAspectLockedRect(orig, kind, dx, dy, orig.w / Math.max(0.001, orig.h)),
      snapLeft: false,
      snapRight: false,
      snapTop: false,
      snapBottom: false,
      snapGuideXs: [],
      snapGuideYs: [],
      snapGridX: false,
      snapGridY: false,
      smartGuides: [],
    };
  }
  const base = computePreviewRectWithSnap(orig, kind, dx, dy, stageW, stageH, altKey, snapCtx);
  if (!altKey && (kind === "move_obj" || kind.startsWith("resize_obj_"))) {
    const lockX = base.snapLeft || base.snapRight || base.snapGuideXs.length > 0 || !!base.snapGridX;
    const lockY = base.snapTop || base.snapBottom || base.snapGuideYs.length > 0 || !!base.snapGridY;
    const smart = computeObjectSmartSnap(
      base.rect,
      kind,
      stageW,
      stageH,
      objects,
      new Set(dragIndices),
      5,
      { lockX, lockY }
    );
    return {
      ...base,
      rect: smart.rect,
      smartGuides: smart.guides,
    };
  }
  return { ...base, smartGuides: [] };
}

interface TextSelectionState {
  pageIdx: number;
  startIdx: number;
  endIdx: number;
  rects: NormRect[];
  text: string;
}

type PendingImageAction =
  | {
      kind: "select_drag" | "highlight_drag" | "underline_drag";
      docId: string;
      pageIdx: number;
      key: string;
      startNx: number;
      startNy: number;
      endNx: number;
      endNy: number;
    }
  | {
      kind: "select_all";
      docId: string;
      pageIdx: number;
      key: string;
    }
  | {
      kind: "select_word" | "select_paragraph";
      docId: string;
      pageIdx: number;
      key: string;
      nx: number;
      ny: number;
    };

function pointNearCharBox(tm: PageTextMap | null | undefined, nx: number, ny: number): boolean {
  if (!tm || tm.rects.length === 0) return false;
  const pad = 0.015;
  for (let i = 0; i < tm.rects.length; i++) {
    const [rx, ry, rw, rh] = tm.rects[i];
    if (rw <= 1e-6 || rh <= 1e-6) continue;
    if (nx >= rx - pad && nx <= rx + rw + pad && ny >= ry - pad && ny <= ry + rh + pad) {
      return true;
    }
  }
  return false;
}

interface AnnotDraftState {
  pageIdx: number;
  tool: AnnotTool;
  startX: number;
  startY: number;
  curX: number;
  curY: number;
  points: [number, number][];
}

interface MeasureDraftState {
  pageIdx: number;
  points: [number, number][];
  cursor: [number, number] | null;
}

interface NoteEditorState {
  pageIdx: number;
  annotIdx?: number;
  nx: number;
  ny: number;
  text: string;
}

interface RedactDraftState {
  pageIdx: number;
  startX: number;
  startY: number;
  curX: number;
  curY: number;
}

interface CalibEditorState {
  pageIdx: number;
  distPt: number;
  nx: number;
  ny: number;
  realMm: string;
}

function annotRgba(hex: string, alpha = 255): [number, number, number, number] {
  const [r, g, b] = hexToRgba(hex);
  return [r, g, b, alpha];
}

function computeMeasureResult(
  points: [number, number][],
  kind: MeasureTool,
  pageWpt: number,
  pageHpt: number,
  scaleRatio: number,
  calibratedMmPerPt: number | null,
  unit: MeasureUnit
): { label: string; value: number; unit: string } {
  const mmPerPt = calibratedMmPerPt ?? (25.4 / 72) * scaleRatio;
  if (kind === "area") {
    if (points.length < 3) return { label: "0", value: 0, unit: unit === "mm" ? "mm²" : unit === "cm" ? "cm²" : "m²" };
    let areaPt2 = 0;
    for (let i = 0; i < points.length; i++) {
      const [x1, y1] = points[i];
      const [x2, y2] = points[(i + 1) % points.length];
      areaPt2 += x1 * pageWpt * (y2 * pageHpt) - x2 * pageWpt * (y1 * pageHpt);
    }
    const areaMm2 = Math.abs(areaPt2) * 0.5 * mmPerPt * mmPerPt;
    if (unit === "mm") {
      return { label: `${areaMm2.toFixed(0)} mm²`, value: areaMm2, unit: "mm²" };
    }
    if (unit === "cm") {
      const val = areaMm2 / 100;
      return { label: `${val.toFixed(2)} cm²`, value: val, unit: "cm²" };
    }
    const val = areaMm2 / 1_000_000;
    return { label: `${val.toFixed(2)} m²`, value: val, unit: "m²" };
  }

  let distPt = 0;
  for (let i = 1; i < points.length; i++) {
    const dx = (points[i][0] - points[i - 1][0]) * pageWpt;
    const dy = (points[i][1] - points[i - 1][1]) * pageHpt;
    distPt += Math.hypot(dx, dy);
  }
  const mm = distPt * mmPerPt;
  if (unit === "mm") {
    return { label: `${mm.toFixed(1)} mm`, value: mm, unit: "mm" };
  }
  if (unit === "cm") {
    const val = mm / 10;
    return { label: `${val.toFixed(2)} cm`, value: val, unit: "cm" };
  }
  const val = mm / 1000;
  return { label: `${val.toFixed(3)} m`, value: val, unit: "m" };
}

interface PageSlotProps {
  lang: Lang;
  docId: string;
  pageRev: number;
  pageMeta: PageDimensionInfo;
  pageLabel: string;
  zoom: number;
  isActive: boolean;
  nearActive: boolean;
  reflowView: boolean;
  viewportEl: HTMLDivElement | null;
  mode: InteractionMode;
  objects: PageObjectInfo[];
  selectedObjIndex: number | null;
  selectedObjIndices: number[];
  dragState: DragState | null;
  cropRect: NormRect;
  pageMatches: SearchMatch[];
  fonts: FontFamilyInfo[];
  textSelection: TextSelectionState | null;
  textEditor: TextEditorState | null;
  paraEditor: ParagraphEditorState | null;
  selectedParaIds: number[];
  marqueeRect: NormRect | null;
  justDraggedUntilRef: React.MutableRefObject<number>;
  annotTool: AnnotTool;
  annotColor: string;
  annotStrokeWidth: number;
  pageAnnotations: AnnotationInfo[];
  selectedAnnotIndex: number | null;
  annotDraft: AnnotDraftState | null;
  measureTool: MeasureTool;
  measureScaleRatio: number;
  measureUnit: MeasureUnit;
  calibratingScale: boolean;
  calibratedMmPerPt: number | null;
  pageMeasurements: MeasurementItem[];
  measureDraft: MeasureDraftState | null;
  measureFinishLabel: string;
  onCommitMeasureDraft?: () => void;
  pagePendingRedactions: { item: { pageIndex: number; rect: NormRect }; globalIdx: number }[];
  redactDraft: RedactDraftState | null;
  paragraphs: ParagraphInfo[];
  pageSignatures: { sig: PdfSignatureStatus; globalIdx: number }[];
  sigClickHint: string;
  onInspectSignature?: (sig: PdfSignatureStatus, idx: number) => void;
  copyLabel: string;
  highlightLabel: string;
  underlineLabel: string;
  deleteLabel: string;
  fetchPageUrl: (
    pageIdx: number,
    pageRev: number,
    renderScale: number,
    priority?: RenderPriority,
    isCancelled?: () => boolean
  ) => Promise<string>;
  fetchTileUrl: (
    pageIdx: number,
    pageRev: number,
    virtualW: number,
    virtualH: number,
    tileX: number,
    tileY: number,
    tileW: number,
    tileH: number,
    isCancelled?: () => boolean
  ) => Promise<string>;
  tileSeq: number;
  onPageRendered: (pageIdx: number, pageRev: number) => void;
  registerRef: (pageIndex: number, el: HTMLDivElement | null, prevEl?: HTMLDivElement | null) => void;
  onActivatePage: (pageIndex: number) => void;
  onSelectObj: (idx: number | null) => void;
  onSelectObjs: (indices: number[]) => void;
  onToggleParaSelect: (paraId: number, multi: boolean) => void;
  onClearParaSelect: () => void;
  onJoinSelectedParas: (pageIdx: number, paras: ParagraphInfo[]) => void;
  onCommitInlineText: (payload: InlineTextApplyPayload) => void;
  onSplitInlinePara: (payload: InlineTextApplyPayload, charsBefore: number) => void;
  onSplitPara: (pageIdx: number, para: ParagraphInfo, charsBefore: number) => void;
  /** Character positions of the active page, loaded in Split Text mode. */
  cutTextMap: PageTextMap | null;
  onCancelInlineText: () => void;
  onSelectAnnot?: (idx: number | null) => void;
  onDeleteMeasurement?: (id: string) => void;
  onRemovePendingRedaction?: (index: number) => void;
  setDragState: (d: DragState | null) => void;
  setTextEditor: (ed: TextEditorState | null) => void;
  setNoteEditor: (ed: NoteEditorState | null) => void;
  setParaEditor: (ed: ParagraphEditorState | null) => void;
  setShapeEditor: (ed: ShapeEditorState | null) => void;
  onStartMarquee: (pageIdx: number, nx: number, ny: number, additive: boolean) => void;
  onStageMouseDown: (pageIdx: number, nx: number, ny: number, e: React.MouseEvent<HTMLDivElement>) => void;
  onStageMouseMove: (pageIdx: number, nx: number, ny: number) => void;
  onStageMouseUp: (pageIdx: number, nx: number, ny: number) => void;
  onStageDoubleClick: (pageIdx: number, nx: number, ny: number) => void;
  onCopySelection: () => void;
  onQuickAnnotateSelection: (kind: "highlight" | "underline") => void;
  snapContext?: SnapContext;
  pageGuides?: PageGuide[];
  rulerUnit?: RulerUnit;
  draggingGuideId?: string | null;
  onStartMoveGuide?: (guide: PageGuide, e: React.MouseEvent<HTMLDivElement>) => void;
  onDeleteGuide?: (id: string) => void;
  guideTip?: string;
}

const PageSlot: React.FC<PageSlotProps> = memo(
  ({
    lang,
    docId,
    pageRev,
    pageMeta,
    pageLabel,
    zoom,
    isActive,
    nearActive,
    reflowView,
    viewportEl,
    mode,
    objects,
    selectedObjIndex,
    selectedObjIndices,
    dragState,
    cropRect,
    pageMatches,
    fonts,
    textSelection,
    textEditor,
    paraEditor,
    selectedParaIds,
    marqueeRect,
    justDraggedUntilRef,
    annotTool,
    annotColor,
    annotStrokeWidth,
    pageAnnotations,
    selectedAnnotIndex,
    annotDraft,
    measureTool,
    measureScaleRatio,
    measureUnit,
    calibratingScale,
    calibratedMmPerPt,
    pageMeasurements,
    measureDraft,
    measureFinishLabel,
    onCommitMeasureDraft,
    pagePendingRedactions,
    redactDraft,
    paragraphs,
    pageSignatures,
    sigClickHint,
    onInspectSignature,
    copyLabel,
    highlightLabel,
    underlineLabel,
    deleteLabel,
    fetchPageUrl,
    fetchTileUrl,
    tileSeq,
    onPageRendered,
    registerRef,
    onActivatePage,
    onSelectObj,
    onSelectObjs,
    onToggleParaSelect,
    onClearParaSelect,
    onJoinSelectedParas,
    onSplitPara,
    cutTextMap,
    onCommitInlineText,
    onSplitInlinePara,
    onCancelInlineText,
    onSelectAnnot,
    onDeleteMeasurement,
    onRemovePendingRedaction,
    setDragState,
    setTextEditor,
    setNoteEditor,
    setParaEditor,
    setShapeEditor,
    onStartMarquee,
    onStageMouseDown,
    onStageMouseMove,
    onStageMouseUp,
    onStageDoubleClick,
    onCopySelection,
    onQuickAnnotateSelection,
    snapContext,
    pageGuides = [],
    rulerUnit = "mm",
    draggingGuideId = null,
    onStartMoveGuide,
    onDeleteGuide,
    guideTip = "",
  }) => {
    const localRef = useRef<HTMLDivElement | null>(null);
    const prevZoomSlotRef = useRef<number>(zoom);
    const [hoveredObjIdx, setHoveredObjIdx] = useState<number | null>(null);
    const [inView, setInView] = useState(() => nearActive);
    const [imgUrl, setImgUrl] = useState<string | null>(() => {
      if (typeof window === "undefined") return null;
      return getCachedPageUrl(
        docId,
        pageRev,
        pageMeta.index,
        computePageRenderScale(zoom, window.devicePixelRatio || 1)
      );
    });
    const [hiTile, setHiTile] = useState<{
      url: string;
      leftPct: number;
      topPct: number;
      widthPct: number;
      heightPct: number;
    } | null>(null);

    const setRefs = useCallback(
      (el: HTMLDivElement | null) => {
        const prevEl = localRef.current;
        if (el) {
          localRef.current = el;
          registerRef(pageMeta.index, el);
        } else {
          localRef.current = null;
          registerRef(pageMeta.index, null, prevEl);
        }
      },
      [pageMeta.index, registerRef]
    );

    useEffect(() => {
      const el = localRef.current;
      if (!el || typeof IntersectionObserver === "undefined") {
        setInView(true);
        return;
      }
      const obs = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            setInView(entry.isIntersecting);
          }
        },
        { root: viewportEl, rootMargin: "600px 0px" }
      );
      obs.observe(el);
      return () => obs.disconnect();
    }, [viewportEl]);

    const shouldRender = inView || nearActive;

    useEffect(() => {
      if (!shouldRender) {
        setImgUrl(null);
        setHiTile(null);
        return;
      }

      let active = true;
      const dpr = window.devicePixelRatio || 1;
      const renderScale = computePageRenderScale(zoom, dpr);
      const cachedSync = getCachedPageUrl(docId, pageRev, pageMeta.index, renderScale);
      if (cachedSync) {
        setImgUrl(cachedSync);
        onPageRendered(pageMeta.index, pageRev);
        prevZoomSlotRef.current = zoom;
        return () => {
          active = false;
        };
      }
      const zoomOnlyChange = prevZoomSlotRef.current !== zoom && imgUrl !== null;
      prevZoomSlotRef.current = zoom;

      const runFetch = () => {
        fetchPageUrl(pageMeta.index, pageRev, renderScale, 0, () => !active)
          .then(async (url) => {
            if (!active) return;
            const pre = new Image();
            pre.src = url;
            await pre.decode().catch(() => {});
            if (!active) return;
            setImgUrl(url);
            onPageRendered(pageMeta.index, pageRev);
          })
          .catch(() => {});
      };

      if (zoomOnlyChange) {
        const timer = window.setTimeout(runFetch, 120);
        return () => {
          active = false;
          window.clearTimeout(timer);
        };
      }

      runFetch();
      return () => {
        active = false;
      };
    }, [docId, pageRev, pageMeta.index, zoom, shouldRender, fetchPageUrl, onPageRendered]);

    const stageW = Math.round(pageMeta.width_pt * zoom * (96 / 72));
    const stageH = Math.round(pageMeta.height_pt * zoom * (96 / 72));

    const hiddenIndices = useMemo(() => {
      if (!isActive || reflowView) return [];
      if (textEditor && !textEditor.isNew && textEditor.pageIdx === pageMeta.index && textEditor.objIdx >= 0) {
        return [textEditor.objIdx];
      }
      if (paraEditor && paraEditor.pageIdx === pageMeta.index && paraEditor.objIndices.length > 0) {
        return paraEditor.objIndices;
      }
      return [];
    }, [isActive, reflowView, textEditor, paraEditor, pageMeta.index]);

    const hiddenKey = hiddenIndices.join(",");
    const [maskedImgUrl, setMaskedImgUrl] = useState<string | null>(null);
    const maskedUrlRef = useRef<string | null>(null);

    useEffect(() => {
      return () => {
        if (maskedUrlRef.current && maskedUrlRef.current.startsWith("blob:")) {
          URL.revokeObjectURL(maskedUrlRef.current);
          maskedUrlRef.current = null;
        }
      };
    }, []);

    useEffect(() => {
      if (!shouldRender || hiddenIndices.length === 0) {
        if (maskedUrlRef.current && maskedUrlRef.current.startsWith("blob:")) {
          URL.revokeObjectURL(maskedUrlRef.current);
        }
        maskedUrlRef.current = null;
        setMaskedImgUrl(null);
        return;
      }
      let cancelled = false;
      const dpr = window.devicePixelRatio || 1;
      const renderScale = computePageRenderScale(zoom, dpr);
      pdfApi
        .renderPageMaskedUrl(docId, pageMeta.index, renderScale, hiddenIndices)
        .then((url) => {
          if (cancelled) {
            if (url.startsWith("blob:")) URL.revokeObjectURL(url);
            return;
          }
          const prev = maskedUrlRef.current;
          maskedUrlRef.current = url;
          setMaskedImgUrl(url);
          if (prev && prev !== url && prev.startsWith("blob:")) {
            URL.revokeObjectURL(prev);
          }
        })
        .catch(() => {});
      return () => {
        cancelled = true;
      };
    }, [shouldRender, docId, pageMeta.index, pageRev, zoom, hiddenKey]);

    const activeSelectedIndices =
      selectedObjIndices.length > 0
        ? selectedObjIndices
        : selectedObjIndex !== null
          ? [selectedObjIndex]
          : [];

    // High-zoom (>185%) viewport-only tile sharpening (zero full-page stalls!)
    useEffect(() => {
      if (!shouldRender || zoom <= 1.85 || !localRef.current || !viewportEl) {
        setHiTile(null);
        return;
      }

      let active = true;
      const timer = window.setTimeout(() => {
        const el = localRef.current;
        if (!active || !el || !viewportEl) return;
        const vpRect = viewportEl.getBoundingClientRect();
        const stRect = el.getBoundingClientRect();
        const pad = 120;
        const visLeft = Math.max(0, vpRect.left - stRect.left - pad);
        const visTop = Math.max(0, vpRect.top - stRect.top - pad);
        const visRight = Math.min(stageW, vpRect.right - stRect.left + pad);
        const visBottom = Math.min(stageH, vpRect.bottom - stRect.top + pad);
        if (visRight - visLeft <= 8 || visBottom - visTop <= 8) {
          if (active) setHiTile(null);
          return;
        }

        const dpr = window.devicePixelRatio || 1;
        const tileDensity = Math.min(2.2, Math.max(1.35, dpr * 1.25));
        let virtualW = Math.max(1, Math.round(stageW * tileDensity));
        let virtualH = Math.max(1, Math.round(stageH * tileDensity));
        let x0 = Math.max(0, Math.floor((visLeft / Math.max(1, stageW)) * virtualW / 64) * 64);
        let y0 = Math.max(0, Math.floor((visTop / Math.max(1, stageH)) * virtualH / 64) * 64);
        let x1 = Math.min(virtualW, Math.ceil((visRight / Math.max(1, stageW)) * virtualW / 64) * 64);
        let y1 = Math.min(virtualH, Math.ceil((visBottom / Math.max(1, stageH)) * virtualH / 64) * 64);
        let tileW = Math.max(1, x1 - x0);
        let tileH = Math.max(1, y1 - y0);

        const maxTileArea = 4_500_000;
        if (tileW * tileH > maxTileArea) {
          const ratio = Math.sqrt(maxTileArea / (tileW * tileH));
          virtualW = Math.max(1, Math.round(virtualW * ratio));
          virtualH = Math.max(1, Math.round(virtualH * ratio));
          x0 = Math.min(virtualW - 1, Math.floor(x0 * ratio));
          y0 = Math.min(virtualH - 1, Math.floor(y0 * ratio));
          tileW = Math.max(1, Math.min(virtualW - x0, Math.floor(tileW * ratio)));
          tileH = Math.max(1, Math.min(virtualH - y0, Math.floor(tileH * ratio)));
        }

        fetchTileUrl(pageMeta.index, pageRev, virtualW, virtualH, x0, y0, tileW, tileH, () => !active)
          .then(async (url) => {
            if (!active) return;
            const pre = new Image();
            pre.src = url;
            await pre.decode().catch(() => {});
            if (!active) return;
            setHiTile({
              url,
              leftPct: (x0 / virtualW) * 100,
              topPct: (y0 / virtualH) * 100,
              widthPct: (tileW / virtualW) * 100,
              heightPct: (tileH / virtualH) * 100,
            });
          })
          .catch(() => {});
      }, 140);

      return () => {
        active = false;
        window.clearTimeout(timer);
      };
    }, [shouldRender, zoom, pageRev, tileSeq, stageW, stageH, pageMeta.index, viewportEl, fetchTileUrl]);
    const showActiveOutline = isActive && mode !== "view" && mode !== "hand";

    useEffect(() => {
      if (!isActive || mode !== "edit_object" || dragState || marqueeRect) {
        setHoveredObjIdx(null);
      }
    }, [isActive, mode, dragState, marqueeRect]);

    const getRawRelCoords = (e: React.MouseEvent<HTMLDivElement>): [number, number] => {
      const el = localRef.current;
      if (!el) return [0, 0];
      const rect = el.getBoundingClientRect();
      return [
        (e.clientX - rect.left) / Math.max(1, rect.width),
        (e.clientY - rect.top) / Math.max(1, rect.height),
      ];
    };

    const getRelCoords = (e: React.MouseEvent<HTMLDivElement>): [number, number] => {
      const [nx, ny] = getRawRelCoords(e);
      return [Math.max(0, Math.min(1, nx)), Math.max(0, Math.min(1, ny))];
    };

    const startEditObjectPointerDown = (
      e: React.MouseEvent<HTMLDivElement>,
      fallbackObj?: PageObjectInfo
    ) => {
      if (e.button !== 0 || mode !== "edit_object") return;
      const isSyntheticZero = e.clientX === 0 && e.clientY === 0;
      const [nx, ny] = getRawRelCoords(e);
      const hit =
        isSyntheticZero && fallbackObj
          ? fallbackObj
          : hitTestPageObjects(nx, ny, stageW, stageH, objects, {
              excludeText: false,
              strokeTolPx: 7,
            });
      const isMod = e.shiftKey || e.ctrlKey || e.metaKey;

      if (isMod) {
        if (hit) {
          const exists = activeSelectedIndices.includes(hit.index);
          const nextList = exists
            ? activeSelectedIndices.filter((i) => i !== hit.index)
            : [...activeSelectedIndices, hit.index];
          onSelectObjs(nextList);
          return;
        }
        onStartMarquee(pageMeta.index, nx, ny, true);
        return;
      }

      if (activeSelectedIndices.length >= 2) {
        const selObjs = objects.filter((o) => activeSelectedIndices.includes(o.index));
        const gBounds = computeGroupBounds(selObjs.map((o) => o.norm_rect));
        const inGroup =
          !!gBounds &&
          nx >= gBounds.x &&
          nx <= gBounds.x + gBounds.w &&
          ny >= gBounds.y &&
          ny <= gBounds.y + gBounds.h;
        if (inGroup && (!hit || activeSelectedIndices.includes(hit.index)) && gBounds) {
          const origRectsByIdx: Record<number, NormRect> = {};
          for (const o of selObjs) {
            origRectsByIdx[o.index] = o.norm_rect;
          }
          setTextEditor(null);
          setParaEditor(null);
          setDragState({
            kind: "move_obj",
            objIdx: activeSelectedIndices[0],
            objIndices: activeSelectedIndices,
            startX: e.clientX,
            startY: e.clientY,
            dxNorm: 0,
            dyNorm: 0,
            moved: false,
            committing: false,
            origRect: gBounds,
            stageW,
            stageH,
            altKey: e.altKey,
            shiftKey: e.shiftKey,
            origRectsByIdx,
          });
          return;
        }
      }

      if (hit) {
        setTextEditor(null);
        setParaEditor(null);
        onSelectObjs([hit.index]);
        setDragState({
          kind: "move_obj",
          objIdx: hit.index,
          objIndices: [hit.index],
          startX: e.clientX,
          startY: e.clientY,
          dxNorm: 0,
          dyNorm: 0,
          moved: false,
          committing: false,
          origRect: hit.norm_rect,
          stageW,
          stageH,
          altKey: e.altKey,
          shiftKey: e.shiftKey,
          origRectsByIdx: { [hit.index]: hit.norm_rect },
        });
        return;
      }

      onSelectObjs([]);
      setTextEditor(null);
      setParaEditor(null);
      onStartMarquee(pageMeta.index, nx, ny, false);
    };

    const handleStageClick = (e: React.MouseEvent<HTMLDivElement>) => {
      if (e.target !== localRef.current) return;
      if (performance.now() < justDraggedUntilRef.current) return;
      if (mode === "edit_object" && (e.shiftKey || e.ctrlKey || e.metaKey)) return;
      if (!isActive) {
        onActivatePage(pageMeta.index);
      }
      onSelectObj(null);
      onSelectObjs([]);
      onClearParaSelect();
      onSelectAnnot?.(null);
      if (mode === "add_text" && localRef.current) {
        const [nx, ny] = getRelCoords(e);
        const clampedX = Math.max(0.01, Math.min(0.88, nx));
        const clampedY = Math.max(0.01, Math.min(0.95, ny));
        const defFont = fonts[0]?.family ?? "Arial";
        setTextEditor({
          pageIdx: pageMeta.index,
          isNew: true,
          objIdx: -1,
          nx: clampedX,
          ny: clampedY,
          normRect: { x: clampedX, y: clampedY, w: 0.28, h: 0.04 },
          columnWidthPt: pageMeta.width_pt * 0.28,
          angleDeg: 0,
          text: "",
          font: defFont,
          bold: false,
          italic: false,
          size: 14,
          color: "#1b1f27",
          runs: [
            {
              text: "",
              font_family: defFont,
              font_size: 14,
              bold: false,
              italic: false,
              fill_rgba: [27, 31, 39, 255],
            },
          ],
          align: "left",
          lineSpacingPt: 17.6,
          pushBelow: false,
          firstBaselineNorm: null,
        });
      } else {
        setTextEditor(null);
        setParaEditor(null);
      }
    };

    const hoveredObj =
      mode === "edit_object" && hoveredObjIdx !== null
        ? objects.find((o) => o.index === hoveredObjIdx) ?? null
        : null;

    const stageCursor =
      mode === "hand"
        ? "grab"
        : mode === "add_text"
          ? "text"
          : mode === "view"
            ? "text"
            : mode === "edit_object"
              ? hoveredObj
                ? hoveredObj.obj_type === "image"
                  ? "grab"
                  : "pointer"
                : "default"
              : mode === "measure" || mode === "redact"
                ? "crosshair"
                : mode === "annotate"
                  ? annotTool === "highlight" || annotTool === "underline"
                    ? "text"
                    : "crosshair"
                  : "default";

    const svgW = Math.max(1, pageMeta.width_pt);
    const svgH = Math.max(1, pageMeta.height_pt);

    return (
      <div
        ref={setRefs}
        className={`page-stage ${showActiveOutline ? "active-edit" : ""}`}
        style={{
          width: stageW,
          height: stageH,
          cursor: stageCursor,
        }}
        onClick={handleStageClick}
        onMouseDown={(e) => {
          if (e.button !== 0) return;
          if (!isActive) onActivatePage(pageMeta.index);
          if (isActive && mode === "edit_object") {
            startEditObjectPointerDown(e);
            return;
          }
          const [nx, ny] = getRelCoords(e);
          onStageMouseDown(pageMeta.index, nx, ny, e);
        }}
        onMouseMove={(e) => {
          const [nx, ny] = getRelCoords(e);
          if (isActive && mode === "edit_object" && !dragState && !marqueeRect) {
            const [rawNx, rawNy] = getRawRelCoords(e);
            const hovered = hitTestPageObjects(rawNx, rawNy, stageW, stageH, objects, {
              excludeText: false,
              strokeTolPx: 7,
            });
            const nextIdx = hovered ? hovered.index : null;
            setHoveredObjIdx((prev) => (prev === nextIdx ? prev : nextIdx));
          }
          onStageMouseMove(pageMeta.index, nx, ny);
        }}
        onMouseLeave={() => setHoveredObjIdx(null)}
        onMouseUp={(e) => {
          const [nx, ny] = getRelCoords(e);
          onStageMouseUp(pageMeta.index, nx, ny);
        }}
        onDoubleClick={(e) => {
          const [nx, ny] = getRelCoords(e);
          onStageDoubleClick(pageMeta.index, nx, ny);
        }}
      >
        {(maskedImgUrl || imgUrl) ? (
          <img
            src={maskedImgUrl || imgUrl || undefined}
            alt=""
            decoding="async"
            style={{ width: stageW, height: stageH }}
          />
        ) : (
          <div className="page-placeholder">{pageLabel}</div>
        )}

        {hiTile && !maskedImgUrl && (
          <img
            className="page-hi-tile"
            src={hiTile.url}
            alt=""
            decoding="async"
            style={{
              left: `${hiTile.leftPct}%`,
              top: `${hiTile.topPct}%`,
              width: `${hiTile.widthPct}%`,
              height: `${hiTile.heightPct}%`,
            }}
          />
        )}

        {/* Search highlights */}
        {pageMatches.flatMap((m, mi) =>
          m.rects.map((r, ri) => (
            <div
              key={`${mi}-${ri}`}
              className="search-hl"
              style={{
                left: `${r.x * 100}%`,
                top: `${r.y * 100}%`,
                width: `${r.w * 100}%`,
                height: `${r.h * 100}%`,
              }}
            />
          ))
        )}

        {/* Text selection highlight strips + floating copy/annotate toolbar */}
        {textSelection && textSelection.pageIdx === pageMeta.index && (
          <>
            {textSelection.rects.map((r, ri) => (
              <div
                key={`sel-${ri}`}
                className="text-sel-rect"
                style={{
                  left: `${r.x * 100}%`,
                  top: `${r.y * 100}%`,
                  width: `${r.w * 100}%`,
                  height: `${r.h * 100}%`,
                }}
              />
            ))}
            {textSelection.rects.length > 0 && textSelection.text.length > 0 && (
              <div
                className="text-sel-toolbar"
                style={{
                  left: `${Math.min(72, Math.max(2, textSelection.rects[0].x * 100))}%`,
                  top: `${Math.max(4, textSelection.rects[0].y * 100)}%`,
                  bottom: "auto",
                }}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => e.stopPropagation()}
              >
                <button type="button" className="text-sel-btn" onClick={onCopySelection}>
                  <Copy size={13} />
                  <span>{copyLabel}</span>
                </button>
                <button
                  type="button"
                  className="text-sel-btn"
                  onClick={() => onQuickAnnotateSelection("highlight")}
                >
                  <Highlighter size={13} />
                  <span>{highlightLabel}</span>
                </button>
                <button
                  type="button"
                  className="text-sel-btn"
                  onClick={() => onQuickAnnotateSelection("underline")}
                >
                  <Underline size={13} />
                  <span>{underlineLabel}</span>
                </button>
              </div>
            )}
          </>
        )}

        {/* SVG overlay for active annotation drafts & CAD measurements (aspect-preserving viewBox) */}
        <svg className="svg-overlay-layer" viewBox={`0 0 ${svgW} ${svgH}`}>
          {annotDraft && annotDraft.pageIdx === pageMeta.index && (
            <>
              {(annotDraft.tool === "highlight" || annotDraft.tool === "underline") && (
                <rect
                  x={Math.min(annotDraft.startX, annotDraft.curX) * svgW}
                  y={Math.min(annotDraft.startY, annotDraft.curY) * svgH}
                  width={Math.abs(annotDraft.curX - annotDraft.startX) * svgW}
                  height={Math.abs(annotDraft.curY - annotDraft.startY) * svgH}
                  fill={annotDraft.tool === "highlight" ? annotColor : "transparent"}
                  fillOpacity={0.28}
                  stroke={annotColor}
                  strokeWidth={1.5}
                />
              )}
              {annotDraft.tool === "arrow" && (
                <line
                  x1={annotDraft.startX * svgW}
                  y1={annotDraft.startY * svgH}
                  x2={annotDraft.curX * svgW}
                  y2={annotDraft.curY * svgH}
                  stroke={annotColor}
                  strokeWidth={Math.max(1.5, annotStrokeWidth)}
                  strokeLinecap="round"
                />
              )}
              {annotDraft.tool === "ink" && annotDraft.points.length > 1 && (
                <polyline
                  points={annotDraft.points.map(([x, y]) => `${x * svgW},${y * svgH}`).join(" ")}
                  fill="none"
                  stroke={annotColor}
                  strokeWidth={Math.max(1.5, annotStrokeWidth)}
                  strokeLinecap="round"
                  strokeLinejoin="round"
                />
              )}
            </>
          )}

          {pageMeasurements.map((m) => {
            if (m.points.length < 2) return null;
            const ptsStr = m.points.map(([x, y]) => `${x * svgW},${y * svgH}`).join(" ");
            return (
              <g key={m.id}>
                {m.kind === "area" ? (
                  <polygon
                    points={ptsStr}
                    fill="rgba(229, 77, 46, 0.14)"
                    stroke="#e54d2e"
                    strokeWidth={1.8}
                  />
                ) : (
                  <polyline
                    points={ptsStr}
                    fill="none"
                    stroke="#e54d2e"
                    strokeWidth={1.8}
                  />
                )}
                {m.points.map(([px, py], idx) => (
                  <circle
                    key={idx}
                    cx={px * svgW}
                    cy={py * svgH}
                    r={3.2}
                    fill="#e54d2e"
                    stroke="#ffffff"
                    strokeWidth={1}
                  />
                ))}
              </g>
            );
          })}

          {measureDraft &&
            measureDraft.pageIdx === pageMeta.index &&
            measureDraft.points.length > 0 && (() => {
              const pts = measureDraft.cursor
                ? [...measureDraft.points, measureDraft.cursor]
                : measureDraft.points;
              const ptsStr = pts.map(([x, y]) => `${x * svgW},${y * svgH}`).join(" ");
              return (
                <g>
                  {measureTool === "area" && !calibratingScale && pts.length >= 3 ? (
                    <polygon
                      points={ptsStr}
                      fill="rgba(26, 115, 232, 0.14)"
                      stroke="#1a73e8"
                      strokeWidth={1.8}
                      strokeDasharray={calibratingScale ? "5 3" : undefined}
                    />
                  ) : (
                    <polyline
                      points={ptsStr}
                      fill="none"
                      stroke="#1a73e8"
                      strokeWidth={1.8}
                      strokeDasharray={calibratingScale ? "5 3" : undefined}
                    />
                  )}
                  {measureTool === "area" && !calibratingScale && measureDraft.points.length >= 3 && (
                    <circle
                      cx={measureDraft.points[0][0] * svgW}
                      cy={measureDraft.points[0][1] * svgH}
                      r={6.5}
                      fill="rgba(26, 115, 232, 0.16)"
                      stroke="#1a73e8"
                      strokeWidth={1.2}
                      strokeDasharray="2 2"
                    />
                  )}
                  {pts.map(([px, py], idx) => (
                    <circle
                      key={idx}
                      cx={px * svgW}
                      cy={py * svgH}
                      r={3.2}
                      fill="#1a73e8"
                      stroke="#ffffff"
                      strokeWidth={1}
                    />
                  ))}
                </g>
              );
            })()}
        </svg>

        {/* Crisp HTML CAD Measurement Badge Pills */}
        {pageMeasurements.map((m) => {
          if (m.points.length < 2) return null;
          let lx: number;
          let ly: number;
          if (m.kind === "area" && m.points.length >= 3) {
            lx = m.points.reduce((acc, pt) => acc + pt[0], 0) / m.points.length;
            ly = m.points.reduce((acc, pt) => acc + pt[1], 0) / m.points.length;
          } else {
            const first = m.points[0];
            const last = m.points[m.points.length - 1];
            lx = (first[0] + last[0]) / 2;
            ly = (first[1] + last[1]) / 2;
          }
          lx = Math.max(0.06, Math.min(0.94, lx));
          ly = Math.max(0.04, Math.min(0.96, ly));
          return (
            <div
              key={`mb-${m.id}`}
              className="measure-badge"
              style={{
                left: `${lx * 100}%`,
                top: `${ly * 100}%`,
                transform: "translate(-50%, -50%)",
                pointerEvents: measureDraft ? "none" : "auto",
              }}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => e.stopPropagation()}
            >
              <span className="measure-label-text">{m.label}</span>
              {onDeleteMeasurement && (
                <button
                  type="button"
                  className="measure-badge-del"
                  title={deleteLabel}
                  onClick={(e) => {
                    e.stopPropagation();
                    onDeleteMeasurement(m.id);
                  }}
                >
                  <X size={11} />
                </button>
              )}
            </div>
          );
        })}

        {/* Live HTML Badge for active CAD Measurement draft */}
        {measureDraft &&
          measureDraft.pageIdx === pageMeta.index &&
          !calibratingScale &&
          measureDraft.points.length > 0 && (() => {
            const pts = measureDraft.cursor
              ? [...measureDraft.points, measureDraft.cursor]
              : measureDraft.points;
            if (pts.length < 2) return null;
            const preview = computeMeasureResult(
              pts,
              measureTool,
              pageMeta.width_pt,
              pageMeta.height_pt,
              measureScaleRatio,
              calibratedMmPerPt,
              measureUnit
            );
            const minPts = measureTool === "area" ? 3 : 2;
            const canFinish =
              (measureTool === "area" || measureTool === "perimeter") &&
              measureDraft.points.length >= minPts;
            let lx: number;
            let ly: number;
            if (canFinish) {
              lx =
                measureDraft.points.reduce((acc, p) => acc + p[0], 0) /
                measureDraft.points.length;
              const minY = Math.min(...measureDraft.points.map((p) => p[1]));
              ly = Math.max(0.04, minY - 0.035);
            } else {
              const tip = pts[pts.length - 1];
              lx = tip[0];
              ly = tip[1] - 0.03;
            }
            lx = Math.max(0.08, Math.min(0.92, lx));
            ly = Math.max(0.04, Math.min(0.96, ly));
            return (
              <div
                className="measure-badge"
                style={{
                  left: `${lx * 100}%`,
                  top: `${ly * 100}%`,
                  transform: "translate(-50%, -50%)",
                  pointerEvents: canFinish ? "auto" : "none",
                }}
              >
                <span className="measure-label-text">{preview.label}</span>
                {canFinish && onCommitMeasureDraft && (
                  <button
                    type="button"
                    className="measure-finish-btn"
                    data-tool="measure-finish-btn"
                    onMouseDown={(ev) => {
                      ev.stopPropagation();
                      ev.preventDefault();
                    }}
                    onClick={(ev) => {
                      ev.stopPropagation();
                      onCommitMeasureDraft();
                    }}
                  >
                    ✓ {measureFinishLabel}
                  </button>
                )}
              </div>
            );
          })()}

        {/* Interactive Selectable / Movable / Resizable Drawn Annotations */}
        {isActive &&
          (mode === "view" || mode === "annotate") &&
          pageAnnotations.map((a) => {
            const isSel = selectedAnnotIndex === a.index;
            const isDraggingThis =
              dragState &&
              (dragState.kind === "move_annot" || dragState.kind.startsWith("resize_annot_")) &&
              dragState.objIdx === a.index;
            const liveRect =
              isDraggingThis && dragState
                ? computePreviewRectWithSnap(
                    dragState.origRect,
                    dragState.kind,
                    dragState.dxNorm,
                    dragState.dyNorm,
                    dragState.stageW || stageW,
                    dragState.stageH || stageH,
                    dragState.altKey,
                    snapContext
                  ).rect
                : a.norm_rect;
            return (
              <div
                key={`annot-${a.index}`}
                className={`annot-box ${isSel ? "selected" : ""}`}
                style={{
                  left: `${liveRect.x * 100}%`,
                  top: `${liveRect.y * 100}%`,
                  width: `${Math.max(0.015, liveRect.w) * 100}%`,
                  height: `${Math.max(0.015, liveRect.h) * 100}%`,
                  zIndex: isSel ? 550 : 25,
                }}
                title={a.contents || a.subtype}
                onMouseDown={(e) => {
                  e.stopPropagation();
                  onSelectAnnot?.(a.index);
                  setDragState({
                    kind: "move_annot",
                    objIdx: a.index,
                    startX: e.clientX,
                    startY: e.clientY,
                    dxNorm: 0,
                    dyNorm: 0,
                    moved: false,
                    committing: false,
                    origRect: a.norm_rect,
                    stageW,
                    stageH,
                    altKey: e.altKey,
                  });
                }}
                onClick={(e) => e.stopPropagation()}
                onDoubleClick={(e) => {
                  e.stopPropagation();
                  if (a.subtype === "text") {
                    setNoteEditor({
                      pageIdx: pageMeta.index,
                      annotIdx: a.index,
                      nx: a.norm_rect.x,
                      ny: a.norm_rect.y,
                      text: a.contents ?? "",
                    });
                  }
                }}
              >
                {isSel && (
                  <>
                    {(["nw", "n", "ne", "e", "se", "s", "sw", "w"] as const).map((handle) => (
                      <div
                        key={handle}
                        className={`obj-handle ${handle}`}
                        onMouseDown={(e) => {
                          e.stopPropagation();
                          setDragState({
                            kind: `resize_annot_${handle}`,
                            objIdx: a.index,
                            startX: e.clientX,
                            startY: e.clientY,
                            dxNorm: 0,
                            dyNorm: 0,
                            moved: true,
                            committing: false,
                            origRect: a.norm_rect,
                            stageW,
                            stageH,
                            altKey: e.altKey,
                          });
                        }}
                      />
                    ))}
                  </>
                )}
              </div>
            );
          })}

        {/* Interactive Digital Signature Hotspots (clickable in View / Hand mode) */}
        {(mode === "view" || mode === "hand") &&
          pageSignatures.map(({ sig, globalIdx }) => {
            if (!sig.norm_rect) return null;
            const isCryptoOk = sig.byte_range_valid && sig.crypto_valid;
            const cls = !isCryptoOk
              ? "invalid"
              : sig.trust_status === "trusted"
              ? "trusted"
              : "untrusted";
            return (
              <div
                key={`sig-hotspot-${globalIdx}`}
                className={`sig-widget-hotspot ${cls}`}
                data-tool="sig-hotspot"
                title={`${sig.signer_cn || sig.field_name} — ${sigClickHint}`}
                style={{
                  left: `${sig.norm_rect.x * 100}%`,
                  top: `${sig.norm_rect.y * 100}%`,
                  width: `${sig.norm_rect.w * 100}%`,
                  height: `${sig.norm_rect.h * 100}%`,
                }}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  onInspectSignature?.(sig, globalIdx);
                }}
              />
            );
          })}

        {/* Pending Redaction Overlays & Live Redaction Draft */}
        {pagePendingRedactions.map(({ item, globalIdx }) => (
          <div
            key={`redact-${globalIdx}`}
            className="redact-box"
            style={{
              left: `${item.rect.x * 100}%`,
              top: `${item.rect.y * 100}%`,
              width: `${item.rect.w * 100}%`,
              height: `${item.rect.h * 100}%`,
            }}
            onMouseDown={(e) => e.stopPropagation()}
            onClick={(e) => e.stopPropagation()}
          >
            {onRemovePendingRedaction && (
              <button
                type="button"
                className="redact-box-del"
                title={deleteLabel}
                onClick={(e) => {
                  e.stopPropagation();
                  onRemovePendingRedaction(globalIdx);
                }}
              >
                <X size={11} />
              </button>
            )}
          </div>
        ))}
        {redactDraft && redactDraft.pageIdx === pageMeta.index && (
          <div
            className="redact-box"
            style={{
              left: `${Math.min(redactDraft.startX, redactDraft.curX) * 100}%`,
              top: `${Math.min(redactDraft.startY, redactDraft.curY) * 100}%`,
              width: `${Math.abs(redactDraft.curX - redactDraft.startX) * 100}%`,
              height: `${Math.abs(redactDraft.curY - redactDraft.startY) * 100}%`,
              pointerEvents: "none",
            }}
          />
        )}

        {/* Reflow Paragraph Overlays */}
        {isActive &&
          mode === "edit_paragraph" &&
          paragraphs.map((para) => {
            const isParaMulti = selectedParaIds.includes(para.id);
            return (
              <div
                key={`para-${para.id}`}
                className={`para-box ${isParaMulti ? "para-multi-selected" : ""}`}
                style={{
                  left: `${para.norm_rect.x * 100}%`,
                  top: `${para.norm_rect.y * 100}%`,
                  width: `${Math.max(0.02, para.norm_rect.w) * 100}%`,
                  height: `${Math.max(0.015, para.norm_rect.h) * 100}%`,
                }}
                title={para.text}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  if (e.shiftKey || e.ctrlKey || e.metaKey) {
                    onToggleParaSelect(para.id, true);
                    return;
                  }
                  onClearParaSelect();
                  const runs = paragraphToRuns(para, fonts[0]?.family ?? "Arial");
                  const dom = runs[0];
                  setTextEditor(null);
                  setParaEditor({
                    pageIdx: pageMeta.index,
                    para,
                    objIndices: para.obj_indices,
                    columnWidthPt: para.column_width_pt,
                    origNormRect: para.norm_rect,
                    angleDeg: para.angle_deg ?? 0,
                    firstBaselineNorm: para.first_baseline_norm ?? null,
                    text: runsToPlainText(runs),
                    font: dom?.font_family ?? matchFontFamily(para.font_name, fonts),
                    bold: dom?.bold ?? para.bold,
                    italic: dom?.italic ?? para.italic,
                    size: dom?.font_size ?? Math.round((para.font_size || 12) * 10) / 10,
                    color: rgbaToHex(dom?.fill_rgba ?? para.fill_rgba),
                    runs,
                    align: ((para.align as "left" | "center" | "right" | "justify") || "left"),
                    lineSpacingPt: para.line_spacing_pt || (para.font_size || 12) * 1.26,
                    pushBelow: true,
                  });
                }}
              >
                <TextCuts
                  para={para}
                  tip={strings[lang].splitHereTip}
                  onCut={(charsBefore) => onSplitPara(pageMeta.index, para, charsBefore)}
                />
              </div>
            );
          })}

        {/* Split Text mode: the cut line follows the pointer */}
        {isActive && mode === "split_text" && (
          <TextCutLayer
            paragraphs={paragraphs}
            textMap={cutTextMap}
            tip={strings[lang].splitHereTip}
            onCut={(para, charsBefore) => onSplitPara(pageMeta.index, para, charsBefore)}
          />
        )}

        {/* Coherent Line & Paragraph Text Overlays in Edit Text mode */}
        {isActive &&
          mode === "edit_text" &&
          paragraphs.length > 0 &&
          objects.some((o) => o.obj_type === "text") &&
          paragraphs.map((para) => {
            const isParaMulti = selectedParaIds.includes(para.id);
            const liveRect = para.norm_rect;
            return (
              <div
                key={`edit-para-${para.id}`}
                className={`obj-box type-text mode-edit-text ${isParaMulti ? "para-multi-selected" : ""}`}
                style={{
                  left: `${liveRect.x * 100}%`,
                  top: `${liveRect.y * 100}%`,
                  width: `${Math.max(0.015, liveRect.w) * 100}%`,
                  height: `${Math.max(0.012, liveRect.h) * 100}%`,
                  zIndex: Math.max(400, 620 - Math.round(para.norm_rect.w * para.norm_rect.h * 200)),
                }}
                title={para.text}
                onMouseDown={(e) => {
                  e.stopPropagation();
                }}
                onClick={(e) => {
                  e.stopPropagation();
                  if (performance.now() < justDraggedUntilRef.current) return;
                  if (e.shiftKey || e.ctrlKey || e.metaKey) {
                    onToggleParaSelect(para.id, true);
                    return;
                  }
                  onClearParaSelect();
                  onSelectObj(null);
                  onSelectObjs([]);
                  const runs = paragraphToRuns(para, fonts[0]?.family ?? "Arial");
                  const dom = runs[0];
                  if (para.obj_indices.length === 1 && !para.has_mixed_styles) {
                    const singleObj = objects.find((o) => o.index === para.obj_indices[0]);
                    if (singleObj) {
                      setParaEditor(null);
                      setTextEditor({
                        pageIdx: pageMeta.index,
                        isNew: false,
                        objIdx: singleObj.index,
                        nx: singleObj.norm_rect.x,
                        ny: singleObj.norm_rect.y,
                        normRect: singleObj.norm_rect,
                        columnWidthPt: Math.max(para.column_width_pt, singleObj.norm_rect.w * pageMeta.width_pt),
                        angleDeg: singleObj.rotation_deg ?? para.angle_deg ?? 0,
                        text: singleObj.text ?? para.text,
                        font: dom?.font_family ?? matchFontFamily(singleObj.font_name ?? para.font_name, fonts),
                        bold: dom?.bold ?? ((singleObj.font_name ?? "").toLowerCase().includes("bold") || para.bold),
                        italic: dom?.italic ?? ((singleObj.font_name ?? "").toLowerCase().includes("italic") || para.italic),
                        size: dom?.font_size ?? Math.round((singleObj.font_size ?? para.font_size ?? 12) * 10) / 10,
                        color: rgbaToHex(dom?.fill_rgba ?? singleObj.fill_rgba ?? para.fill_rgba),
                        runs,
                        align: ((para.align as "left" | "center" | "right" | "justify") || "left"),
                        lineSpacingPt: para.line_spacing_pt || (singleObj.font_size ?? para.font_size ?? 12) * 1.26,
                        pushBelow: false,
                        firstBaselineNorm: para.first_baseline_norm ?? null,
                      });
                      return;
                    }
                  }
                  setTextEditor(null);
                  setParaEditor({
                    pageIdx: pageMeta.index,
                    para,
                    objIndices: para.obj_indices,
                    columnWidthPt: para.column_width_pt,
                    origNormRect: para.norm_rect,
                    angleDeg: para.angle_deg ?? 0,
                    firstBaselineNorm: para.first_baseline_norm ?? null,
                    text: runsToPlainText(runs),
                    font: dom?.font_family ?? matchFontFamily(para.font_name, fonts),
                    bold: dom?.bold ?? para.bold,
                    italic: dom?.italic ?? para.italic,
                    size: dom?.font_size ?? Math.round((para.font_size || 12) * 10) / 10,
                    color: rgbaToHex(dom?.fill_rgba ?? para.fill_rgba),
                    runs,
                    align: ((para.align as "left" | "center" | "right" | "justify") || "left"),
                    lineSpacingPt: para.line_spacing_pt || (para.font_size || 12) * 1.26,
                    pushBelow: para.line_count > 1,
                  });
                }}
              >
                <TextCuts
                  para={para}
                  tip={strings[lang].splitHereTip}
                  onCut={(charsBefore) => onSplitPara(pageMeta.index, para, charsBefore)}
                />
              </div>
            );
          })}

        {/* Floating Join Text Boxes Action Pill when multiple text boxes Shift-selected */}
        {isActive &&
          (mode === "edit_text" || mode === "edit_paragraph") &&
          selectedParaIds.length >= 2 &&
          (() => {
            const chosen = paragraphs.filter((p) => selectedParaIds.includes(p.id));
            const ub = computeGroupBounds(chosen.map((p) => p.norm_rect));
            if (chosen.length < 2 || !ub) return null;
            return (
              <button
                type="button"
                className="join-para-pill"
                data-tool="join-textboxes-btn"
                style={{
                  left: `${(ub.x + ub.w * 0.5) * 100}%`,
                  top: `${Math.max(0.03, ub.y) * 100}%`,
                }}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation();
                  onJoinSelectedParas(pageMeta.index, chosen);
                }}
              >
                <Combine size={13} />
                <span>{strings[lang].joinTextBoxesBtn} ({chosen.length})</span>
              </button>
            );
          })()}

        {/* Real PDF Object & Fallback Text Overlays (Edit Objects, Edit Text fallback) */}
        {isActive &&
          (mode === "edit_object" || (mode === "edit_text" && paragraphs.length === 0)) &&
          objects
            .filter((o) => (mode === "edit_text" ? o.obj_type === "text" : true))
            .map((obj) => {
              const isTextObj = obj.obj_type === "text";
              const canEditObj = mode === "edit_object";
              const canEditTxt = mode === "edit_text";
              const isSel = canEditObj && activeSelectedIndices.includes(obj.index);
              const isGrouped = activeSelectedIndices.length >= 2 && isSel;
              const isObjInDrag =
                canEditObj &&
                !!dragState &&
                ((dragState.objIndices?.includes(obj.index) ?? false) ||
                  dragState.objIdx === obj.index);
              const isDraggingThis =
                isObjInDrag &&
                (dragState?.kind === "move_obj" || dragState?.kind.startsWith("resize_obj_"));
              const isRotatingThis = isObjInDrag && dragState?.kind === "rotate_obj";

              const baseObjRect = dragState?.origRectsByIdx?.[obj.index] ?? obj.norm_rect;
              let liveRect = obj.norm_rect;
              if (isRotatingThis) {
                liveRect = baseObjRect;
              } else if (isDraggingThis && dragState) {
                const dragRes = computeObjectDragResult(
                  dragState.origRect,
                  dragState.kind,
                  dragState.dxNorm,
                  dragState.dyNorm,
                  dragState.stageW || stageW,
                  dragState.stageH || stageH,
                  dragState.altKey,
                  !!dragState.shiftKey,
                  snapContext,
                  objects,
                  dragState.objIndices ?? [dragState.objIdx]
                );
                if (isGrouped && dragState.kind.startsWith("resize_obj_")) {
                  const sxG = dragRes.rect.w / Math.max(0.001, dragState.origRect.w);
                  const syG = dragRes.rect.h / Math.max(0.001, dragState.origRect.h);
                  liveRect = {
                    x: dragRes.rect.x + (baseObjRect.x - dragState.origRect.x) * sxG,
                    y: dragRes.rect.y + (baseObjRect.y - dragState.origRect.y) * syG,
                    w: Math.max(0.005, baseObjRect.w * sxG),
                    h: Math.max(0.005, baseObjRect.h * syG),
                  };
                } else if (dragState.kind === "move_obj") {
                  const ddx = dragRes.rect.x - dragState.origRect.x;
                  const ddy = dragRes.rect.y - dragState.origRect.y;
                  liveRect = {
                    ...baseObjRect,
                    x: baseObjRect.x + ddx,
                    y: baseObjRect.y + ddy,
                  };
                } else {
                  liveRect = dragRes.rect;
                }
              }

              const zIdx = isSel
                ? 700
                : isTextObj
                  ? Math.max(400, 620 - Math.round(obj.norm_rect.w * obj.norm_rect.h * 200))
                  : Math.max(1, 350 - Math.round(obj.norm_rect.w * obj.norm_rect.h * 300));

              return (
                <div
                  key={obj.index}
                  className={`obj-box type-${obj.obj_type} ${
                    canEditObj ? "mode-edit-object" : "mode-edit-text"
                  } ${isSel ? "selected" : ""} ${
                    canEditObj && hoveredObjIdx === obj.index ? "is-hovered" : ""
                  } ${isDraggingThis || isRotatingThis ? "is-dragging" : ""}`}
                  style={{
                    left: `${liveRect.x * 100}%`,
                    top: `${liveRect.y * 100}%`,
                    width: `${Math.max(0.01, liveRect.w) * 100}%`,
                    height: `${Math.max(0.01, liveRect.h) * 100}%`,
                    zIndex: zIdx,
                    transform: isRotatingThis ? `rotate(${dragState?.rotateDeg ?? 0}deg)` : undefined,
                  }}
                  title={
                    isTextObj
                      ? obj.text ?? "Text"
                      : `${obj.obj_type} #${obj.index}`
                  }
                  onMouseDown={(e) => {
                    e.stopPropagation();
                    if (canEditObj) {
                      startEditObjectPointerDown(e, obj);
                    }
                  }}
                  onClick={(e) => {
                    e.stopPropagation();
                    if (canEditTxt && isTextObj) {
                      onSelectObj(null);
                      onSelectObjs([]);
                      const fam = matchFontFamily(obj.font_name, fonts);
                      const bold = (obj.font_name ?? "").toLowerCase().includes("bold");
                      const italic = (obj.font_name ?? "").toLowerCase().includes("italic");
                      const sz = Math.round((obj.font_size ?? 12) * 10) / 10;
                      setParaEditor(null);
                      setTextEditor({
                        pageIdx: pageMeta.index,
                        isNew: false,
                        objIdx: obj.index,
                        nx: obj.norm_rect.x,
                        ny: obj.norm_rect.y,
                        normRect: obj.norm_rect,
                        columnWidthPt: Math.max(60, obj.norm_rect.w * pageMeta.width_pt),
                        angleDeg: obj.rotation_deg ?? 0,
                        text: obj.text ?? "",
                        font: fam,
                        bold,
                        italic,
                        size: sz,
                        color: rgbaToHex(obj.fill_rgba),
                        runs: [
                          {
                            text: obj.text ?? "",
                            font_family: fam,
                            font_size: sz,
                            bold,
                            italic,
                            fill_rgba: obj.fill_rgba,
                          },
                        ],
                        align: "left",
                        lineSpacingPt: sz * 1.26,
                        pushBelow: false,
                        firstBaselineNorm: null,
                      });
                    }
                  }}
                  onDoubleClick={(e) => {
                    if (canEditObj && obj.obj_type === "path") {
                      e.stopPropagation();
                      onSelectObjs([obj.index]);
                      const existing = obj.shape_text;
                      setShapeEditor({
                        pageIdx: pageMeta.index,
                        objIdx: obj.index,
                        spec: existing
                          ? { ...existing }
                          : {
                              text: "",
                              font_family: fonts[0]?.family ?? "Arial",
                              font_size: 14,
                              bold: false,
                              italic: false,
                              color_rgba: [27, 31, 39, 255],
                              h_align: "center",
                              v_align: "middle",
                            },
                      });
                    }
                  }}
                >
                  {isSel && canEditObj && activeSelectedIndices.length === 1 && (
                    <>
                      <div
                        className="obj-rotate-handle"
                        data-tool="obj-rotate-handle"
                        onMouseDown={(e) => {
                          e.stopPropagation();
                          const boxEl = e.currentTarget.parentElement;
                          const br = boxEl?.getBoundingClientRect();
                          const centerPx = br
                            ? { x: br.left + br.width * 0.5, y: br.top + br.height * 0.5 }
                            : { x: e.clientX, y: e.clientY };
                          setDragState({
                            kind: "rotate_obj",
                            objIdx: obj.index,
                            objIndices: [obj.index],
                            startX: e.clientX,
                            startY: e.clientY,
                            dxNorm: 0,
                            dyNorm: 0,
                            moved: true,
                            committing: false,
                            origRect: obj.norm_rect,
                            stageW,
                            stageH,
                            altKey: e.altKey,
                            shiftKey: e.shiftKey,
                            centerPx,
                            rotateDeg: 0,
                            origRectsByIdx: { [obj.index]: obj.norm_rect },
                          });
                        }}
                      />
                      {isRotatingThis && (
                        <div className="obj-rotate-badge">
                          {(dragState?.rotateDeg ?? 0).toFixed(1)}°
                        </div>
                      )}
                      {(["nw", "n", "ne", "e", "se", "s", "sw", "w"] as const).map((handle) => (
                        <div
                          key={handle}
                          className={`obj-handle ${handle}`}
                          onMouseDown={(e) => {
                            e.stopPropagation();
                            setDragState({
                              kind: `resize_obj_${handle}`,
                              objIdx: obj.index,
                              objIndices: [obj.index],
                              startX: e.clientX,
                              startY: e.clientY,
                              dxNorm: 0,
                              dyNorm: 0,
                              moved: true,
                              committing: false,
                              origRect: obj.norm_rect,
                              stageW,
                              stageH,
                              altKey: e.altKey,
                              shiftKey: e.shiftKey,
                              origRectsByIdx: { [obj.index]: obj.norm_rect },
                            });
                          }}
                        />
                      ))}
                    </>
                  )}
                </div>
              );
            })}

        {/* Multi-Object Unified Selection Bounding Box */}
        {isActive &&
          mode === "edit_object" &&
          activeSelectedIndices.length >= 2 &&
          (() => {
            const selList = objects.filter((o) => activeSelectedIndices.includes(o.index));
            const gBounds = computeGroupBounds(selList.map((o) => o.norm_rect));
            if (selList.length < 2 || !gBounds) return null;
            const isGroupDrag =
              !!dragState &&
              (dragState.objIndices?.length ?? 0) >= 2 &&
              (dragState.kind === "move_obj" || dragState.kind.startsWith("resize_obj_"));
            const isGroupRot =
              !!dragState && (dragState.objIndices?.length ?? 0) >= 2 && dragState.kind === "rotate_obj";
            const liveGroup = isGroupRot && dragState
              ? dragState.origRect
              : isGroupDrag && dragState
                ? computeObjectDragResult(
                    dragState.origRect,
                    dragState.kind,
                    dragState.dxNorm,
                    dragState.dyNorm,
                    dragState.stageW || stageW,
                    dragState.stageH || stageH,
                    dragState.altKey,
                    !!dragState.shiftKey,
                    snapContext,
                    objects,
                    dragState.objIndices ?? activeSelectedIndices
                  ).rect
                : gBounds;
            return (
              <div
                className="obj-group-box"
                style={{
                  left: `${liveGroup.x * 100}%`,
                  top: `${liveGroup.y * 100}%`,
                  width: `${liveGroup.w * 100}%`,
                  height: `${liveGroup.h * 100}%`,
                  transform: isGroupRot ? `rotate(${dragState?.rotateDeg ?? 0}deg)` : undefined,
                }}
              >
                <div
                  className="obj-rotate-handle"
                  data-tool="obj-rotate-handle"
                  onMouseDown={(e) => {
                    e.stopPropagation();
                    const boxEl = e.currentTarget.parentElement;
                    const br = boxEl?.getBoundingClientRect();
                    const centerPx = br
                      ? { x: br.left + br.width * 0.5, y: br.top + br.height * 0.5 }
                      : { x: e.clientX, y: e.clientY };
                    const origRectsByIdx: Record<number, NormRect> = {};
                    for (const o of selList) {
                      origRectsByIdx[o.index] = o.norm_rect;
                    }
                    setDragState({
                      kind: "rotate_obj",
                      objIdx: activeSelectedIndices[0],
                      objIndices: activeSelectedIndices,
                      startX: e.clientX,
                      startY: e.clientY,
                      dxNorm: 0,
                      dyNorm: 0,
                      moved: true,
                      committing: false,
                      origRect: gBounds,
                      stageW,
                      stageH,
                      altKey: e.altKey,
                      shiftKey: e.shiftKey,
                      centerPx,
                      rotateDeg: 0,
                      origRectsByIdx,
                    });
                  }}
                />
                {isGroupRot && (
                  <div className="obj-rotate-badge">{(dragState?.rotateDeg ?? 0).toFixed(1)}°</div>
                )}
                {(["nw", "n", "ne", "e", "se", "s", "sw", "w"] as const).map((handle) => (
                  <div
                    key={handle}
                    className={`obj-handle ${handle}`}
                    onMouseDown={(e) => {
                      e.stopPropagation();
                      const origRectsByIdx: Record<number, NormRect> = {};
                      for (const o of selList) {
                        origRectsByIdx[o.index] = o.norm_rect;
                      }
                      setDragState({
                        kind: `resize_obj_${handle}`,
                        objIdx: activeSelectedIndices[0],
                        objIndices: activeSelectedIndices,
                        startX: e.clientX,
                        startY: e.clientY,
                        dxNorm: 0,
                        dyNorm: 0,
                        moved: true,
                        committing: false,
                        origRect: gBounds,
                        stageW,
                        stageH,
                        altKey: e.altKey,
                        shiftKey: e.shiftKey,
                        origRectsByIdx,
                      });
                    }}
                  />
                ))}
              </div>
            );
          })()}

        {/* Marquee Multi-Selection Rect */}
        {isActive && marqueeRect && (
          <div
            className="marquee-sel-box"
            style={{
              left: `${marqueeRect.x * 100}%`,
              top: `${marqueeRect.y * 100}%`,
              width: `${marqueeRect.w * 100}%`,
              height: `${marqueeRect.h * 100}%`,
            }}
          />
        )}

        {/* True On-Page WYSIWYG Inline Text / Paragraph Editor */}
        {isActive && !reflowView && textEditor && textEditor.pageIdx === pageMeta.index && (
          <InlineTextOverlay
            key={
              textEditor.isNew
                ? `new-${textEditor.pageIdx}-${Math.round(textEditor.nx * 1000)}-${Math.round(textEditor.ny * 1000)}`
                : `txt-${textEditor.pageIdx}-${textEditor.objIdx}`
            }
            lang={lang}
            fonts={fonts}
            pageWidthPt={pageMeta.width_pt}
            pageHeightPt={pageMeta.height_pt}
            stageW={stageW}
            stageH={stageH}
            isNew={textEditor.isNew}
            isParagraph={!textEditor.isNew && textEditor.runs.length > 0 && textEditor.text.includes("\n")}
            normRect={textEditor.normRect}
            columnWidthPt={textEditor.columnWidthPt}
            angleDeg={textEditor.angleDeg}
            runs={textEditor.runs}
            align={textEditor.align}
            lineSpacingPt={textEditor.lineSpacingPt}
            pushBelow={textEditor.pushBelow}
            flows={false}
            onApply={onCommitInlineText}
            onSplitAtCursor={onSplitInlinePara}
            onCancel={onCancelInlineText}
          />
        )}
        {isActive && !reflowView && paraEditor && paraEditor.pageIdx === pageMeta.index && (
          <InlineTextOverlay
            key={`para-${paraEditor.pageIdx}-${paraEditor.objIndices.join(",")}`}
            lang={lang}
            fonts={fonts}
            pageWidthPt={pageMeta.width_pt}
            pageHeightPt={pageMeta.height_pt}
            stageW={stageW}
            stageH={stageH}
            isNew={false}
            isParagraph={true}
            normRect={paraEditor.origNormRect}
            columnWidthPt={paraEditor.columnWidthPt}
            angleDeg={paraEditor.angleDeg}
            runs={paraEditor.runs}
            align={paraEditor.align}
            lineSpacingPt={paraEditor.lineSpacingPt}
            pushBelow={paraEditor.pushBelow}
            flows={!!paraEditor.para.flows}
            onApply={onCommitInlineText}
            onSplitAtCursor={onSplitInlinePara}
            onCancel={onCancelInlineText}
          />
        )}

        {/* Crop interactive box */}
        {isActive && mode === "crop" && (
          <div className="crop-overlay">
            <div
              className="crop-box"
              style={{
                left: `${cropRect.x * 100}%`,
                top: `${cropRect.y * 100}%`,
                width: `${cropRect.w * 100}%`,
                height: `${cropRect.h * 100}%`,
              }}
              onMouseDown={(e) => {
                e.stopPropagation();
                setDragState({
                  kind: "move_crop",
                  objIdx: -1,
                  startX: e.clientX,
                  startY: e.clientY,
                  dxNorm: 0,
                  dyNorm: 0,
                  moved: true,
                  committing: false,
                  origRect: cropRect,
                  stageW,
                  stageH,
                  altKey: e.altKey,
                });
              }}
            >
              {(["nw", "ne", "sw", "se"] as const).map((corner) => (
                <div
                  key={corner}
                  className={`crop-handle ${corner}`}
                  onMouseDown={(e) => {
                    e.stopPropagation();
                    setDragState({
                      kind: `resize_crop_${corner}`,
                      objIdx: -1,
                      startX: e.clientX,
                      startY: e.clientY,
                      dxNorm: 0,
                      dyNorm: 0,
                      moved: true,
                      committing: false,
                      origRect: cropRect,
                      stageW,
                      stageH,
                      altKey: e.altKey,
                    });
                  }}
                />
              ))}
            </div>
          </div>
        )}

        {/* Magnetic PDF page-edge & guide snap feedback during active drag/resize */}
        {(() => {
          const isObjDrag =
            !!dragState &&
            (dragState.kind === "move_obj" || dragState.kind.startsWith("resize_obj_"));
          const snapRes =
            isActive &&
            dragState &&
            dragState.moved &&
            !dragState.committing &&
            dragState.kind !== "move_crop" &&
            !dragState.kind.startsWith("resize_crop_") &&
            dragState.kind !== "rotate_obj"
              ? isObjDrag
                ? computeObjectDragResult(
                    dragState.origRect,
                    dragState.kind,
                    dragState.dxNorm,
                    dragState.dyNorm,
                    dragState.stageW || stageW,
                    dragState.stageH || stageH,
                    dragState.altKey,
                    !!dragState.shiftKey,
                    snapContext,
                    objects,
                    dragState.objIndices ?? [dragState.objIdx]
                  )
                : {
                    ...computePreviewRectWithSnap(
                      dragState.origRect,
                      dragState.kind,
                      dragState.dxNorm,
                      dragState.dyNorm,
                      dragState.stageW || stageW,
                      dragState.stageH || stageH,
                      dragState.altKey,
                      snapContext
                    ),
                    smartGuides: [] as SmartSnapGuide[],
                  }
              : null;

          return (
            <>
              {pageGuides.map((g) => {
                const isSnapped =
                  !!snapRes &&
                  (g.axis === "v"
                    ? snapRes.snapGuideXs.some((x) => Math.abs(x - g.posNorm) < 1e-4)
                    : snapRes.snapGuideYs.some((y) => Math.abs(y - g.posNorm) < 1e-4));
                const readout = formatGuideReadout(
                  g.posNorm,
                  g.axis === "v" ? pageMeta.width_pt : pageMeta.height_pt,
                  rulerUnit
                );
                return (
                  <div
                    key={g.id}
                    className={`user-guide axis-${g.axis} ${isSnapped ? "is-snapped" : ""} ${
                      draggingGuideId === g.id ? "is-dragging-hidden" : ""
                    }`}
                    data-guide-id={g.id}
                    data-guide-axis={g.axis}
                    style={
                      g.axis === "v"
                        ? { left: `${g.posNorm * 100}%` }
                        : { top: `${g.posNorm * 100}%` }
                    }
                    title={`${readout}${guideTip ? ` · ${guideTip}` : ""}`}
                    onMouseDown={(e) => {
                      if (e.button !== 0 || !onStartMoveGuide) return;
                      e.stopPropagation();
                      e.preventDefault();
                      onStartMoveGuide(g, e);
                    }}
                    onDoubleClick={(e) => {
                      e.stopPropagation();
                      onDeleteGuide?.(g.id);
                    }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      onDeleteGuide?.(g.id);
                    }}
                  />
                );
              })}
              {snapRes?.snapLeft && (
                <div className="page-snap-guide edge-left" data-snap-edge="left" />
              )}
              {snapRes?.snapRight && (
                <div className="page-snap-guide edge-right" data-snap-edge="right" />
              )}
              {snapRes?.snapTop && (
                <div className="page-snap-guide edge-top" data-snap-edge="top" />
              )}
              {snapRes?.snapBottom && (
                <div className="page-snap-guide edge-bottom" data-snap-edge="bottom" />
              )}
              {snapRes?.smartGuides.map((g, gi) => (
                <div
                  key={`osnap-${gi}`}
                  className={`page-snap-guide obj-snap-guide axis-${g.axis}`}
                  style={
                    g.axis === "v" ? { left: `${g.posNorm * 100}%` } : { top: `${g.posNorm * 100}%` }
                  }
                />
              ))}
            </>
          );
        })()}
      </div>
    );
  }
);

export const PageCanvas: React.FC<PageCanvasProps> = memo(({
  lang,
  doc,
  globalRenderRev,
  pageRevisions,
  pageIndex,
  onPageChange,
  onJumpPage,
  scrollRequest,
  fitRequest,
  scrollMode,
  viewportTracker,
  zoom,
  onZoomChange,
  mode,
  objects,
  selectedObjIndex,
  selectedObjIndices = [],
  onSelectObj,
  onSelectObjs,
  searchHighlights,
  fonts,
  cropRect,
  setCropRect,
  onTransformObj,
  onTransformObjectsBatch,
  onReplaceText,
  onAddText,
  onSetShapeText,
  onCopyText,
  annotTool = "highlight",
  annotColor = "#ffea00",
  annotStrokeWidth = 2,
  pageAnnotations = [],
  onAddAnnotation,
  selectedAnnotIndex = null,
  onSelectAnnot,
  onUpdateAnnotation,
  onDeleteAnnotation: _onDeleteAnnotation,
  measureTool = "distance",
  measureScaleRatio = 100,
  measureUnit = "m",
  calibratingScale = false,
  calibratedMmPerPt = null,
  measurements = [],
  onAddMeasurement,
  onDeleteMeasurement,
  onFinishCalibrate,
  onCancelCalibrate,
  pendingRedactions = [],
  onAddPendingRedaction,
  onRemovePendingRedaction,
  paragraphs = [],
  onReplaceParagraph,
  onJoinParagraphs,
  onSplitTextBlock,
  reflowView = false,
  onExitReflow,
  onOpenOcr,
  onSwitchToSelect,
  signatures = [],
  onInspectSignature,
  theme = "light",
  isFullscreen = false,
  showRulers = false,
  showGrid = false,
  snapToGrid = false,
  rulerUnit = "mm",
  onCycleRulerUnit,
  guides = [],
  onAddGuide,
  onUpdateGuide,
  onDeleteGuide,
  onClearPageGuides,
}) => {
  const t = strings[lang];
  const viewportWrapRef = useRef<HTMLDivElement | null>(null);
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [viewportEl, setViewportEl] = useState<HTMLDivElement | null>(null);
  const hRulerRef = useRef<HTMLCanvasElement | null>(null);
  const vRulerRef = useRef<HTMLCanvasElement | null>(null);
  const gridCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const cursorPosRef = useRef<{ x: number; y: number } | null>(null);
  const overlayRafRef = useRef<number | null>(null);
  const pageRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  const programmaticScrollUntilRef = useRef<number>(0);
  const rafRef = useRef<number | null>(null);
  const scrollAnchorRef = useRef<{ page: number; relY: number }>({ page: 0, relY: 0 });
  const prevZoomRef = useRef<number>(zoom);
  const prevScrollModeRef = useRef<ScrollMode>(scrollMode);
  const lastSingleFlipRef = useRef<number>(0);
  const pendingLandBottomRef = useRef<boolean>(false);
  const pendingScrubFracRef = useRef<number | null>(null);
  const pageIndexLiveRef = useRef<number>(pageIndex);
  pageIndexLiveRef.current = pageIndex;
  const lastAppliedFitSeqRef = useRef<number>(0);
  const lastAppliedScrollSeqRef = useRef<number>(0);
  const zoomRef = useRef<number>(zoom);
  zoomRef.current = zoom;
  const resizeRafRef = useRef<number | null>(null);

  const prevPageIndexRef = useRef<number>(pageIndex);
  const scrollDirRef = useRef<1 | -1>(1);
  if (pageIndex !== prevPageIndexRef.current) {
    scrollDirRef.current = pageIndex > prevPageIndexRef.current ? 1 : -1;
    prevPageIndexRef.current = pageIndex;
  }
  const tileDebounceRef = useRef<number | null>(null);
  const [tileSeq, setTileSeq] = useState(0);
  const textMapCacheRef = useRef<Map<string, PageTextMap>>(new Map());
  const imageOcrDoneRef = useRef<Set<string>>(new Set());
  const imageOcrRunningKeyRef = useRef<string | null>(null);
  const imageOcrQueuedRef = useRef<{ docId: string; pageIdx: number; key: string } | null>(null);
  const imageOcrDwellTimerRef = useRef<number | null>(null);
  const pendingImageActionRef = useRef<PendingImageAction | null>(null);
  const [imageOcrReadingKey, setImageOcrReadingKey] = useState<string | null>(null);
  const docIdLiveRef = useRef(doc.doc_id);
  docIdLiveRef.current = doc.doc_id;
  const modeLiveRef = useRef(mode);
  modeLiveRef.current = mode;
  const annotToolLiveRef = useRef(annotTool);
  annotToolLiveRef.current = annotTool;
  const annotColorLiveRef = useRef(annotColor);
  annotColorLiveRef.current = annotColor;
  const reflowViewLiveRef = useRef(reflowView);
  reflowViewLiveRef.current = reflowView;
  const globalRenderRevLiveRef = useRef(globalRenderRev);
  globalRenderRevLiveRef.current = globalRenderRev;
  const pageRevisionsLiveRef = useRef(pageRevisions);
  pageRevisionsLiveRef.current = pageRevisions;
  const onAddAnnotationLiveRef = useRef(onAddAnnotation);
  onAddAnnotationLiveRef.current = onAddAnnotation;

  // The ref is the source of truth: a mouseup can arrive before React has rendered the last
  // mousemove, so handlers must read the drag from here and never wait for a render.
  const [dragState, renderDragState] = useState<DragState | null>(null);
  const dragStateRef = useRef<DragState | null>(null);
  const setDragState = useCallback((next: DragState | null) => {
    dragStateRef.current = next;
    renderDragState(next);
  }, []);
  const pendingCommitRef = useRef<{ pageIdx: number; targetRev: number; timer: number } | null>(
    null
  );
  const [textEditor, setTextEditor] = useState<TextEditorState | null>(null);
  const [paraEditor, setParaEditor] = useState<ParagraphEditorState | null>(null);
  const [selectedParaIds, setSelectedParaIds] = useState<number[]>([]);
  const [marqueeDraft, setMarqueeDraft] = useState<{
    pageIdx: number;
    startX: number;
    startY: number;
    curX: number;
    curY: number;
    additive?: boolean;
  } | null>(null);
  const marqueeDraftRef = useRef<typeof marqueeDraft>(null);
  marqueeDraftRef.current = marqueeDraft;
  const objectsRef = useRef(objects);
  objectsRef.current = objects;
  const activeSelIndicesRef = useRef<number[]>([]);
  activeSelIndicesRef.current =
    selectedObjIndices.length > 0
      ? selectedObjIndices
      : selectedObjIndex !== null
        ? [selectedObjIndex]
        : [];
  const justDraggedUntilRef = useRef<number>(0);
  const [shapeEditor, setShapeEditor] = useState<ShapeEditorState | null>(null);
  const [textSelection, setTextSelection] = useState<TextSelectionState | null>(null);
  const selDragRef = useRef<{
    pageIdx: number;
    startNx: number;
    startNy: number;
    active: boolean;
  } | null>(null);
  const [annotDraft, setAnnotDraft] = useState<AnnotDraftState | null>(null);
  const [measureDraft, setMeasureDraft] = useState<MeasureDraftState | null>(null);
  const [redactDraft, setRedactDraft] = useState<RedactDraftState | null>(null);
  const [noteEditor, setNoteEditor] = useState<NoteEditorState | null>(null);
  const [calibEditor, setCalibEditor] = useState<CalibEditorState | null>(null);
  const [guideDrag, setGuideDrag] = useState<{
    id: string | null;
    axis: "h" | "v";
    pageIndex: number;
    posNorm: number;
    clientPos: number;
    willDelete: boolean;
  } | null>(null);
  const guideDragRef = useRef<typeof guideDrag>(null);
  guideDragRef.current = guideDrag;
  const [spaceHeld, setSpaceHeld] = useState(false);
  const [isPanning, setIsPanning] = useState(false);
  const panRef = useRef<{
    startX: number;
    startY: number;
    scrollLeft: number;
    scrollTop: number;
  } | null>(null);

  // Clear temporary drafts when switching documents, pages, or modes
  useEffect(() => {
    setTextSelection(null);
    pendingImageActionRef.current = null;
    setImageOcrReadingKey(null);
    setTextEditor(null);
    setParaEditor(null);
    setSelectedParaIds([]);
    marqueeDraftRef.current = null;
    setMarqueeDraft(null);
    setShapeEditor(null);
    setAnnotDraft(null);
    setMeasureDraft(null);
    setRedactDraft(null);
    setNoteEditor(null);
    setCalibEditor(null);
  }, [doc.doc_id, mode, pageIndex]);

  const handleSelectObjs = useCallback(
    (indices: number[]) => {
      if (onSelectObjs) {
        onSelectObjs(indices);
      } else {
        onSelectObj(indices.length > 0 ? indices[indices.length - 1] : null);
      }
    },
    [onSelectObjs, onSelectObj]
  );

  const handleStartMarquee = useCallback(
    (pIdx: number, nx: number, ny: number, additive: boolean) => {
      const next = { pageIdx: pIdx, startX: nx, startY: ny, curX: nx, curY: ny, additive };
      marqueeDraftRef.current = next;
      setMarqueeDraft(next);
    },
    []
  );

  const hasMarqueeDraft = marqueeDraft !== null;
  useLayoutEffect(() => {
    if (!hasMarqueeDraft) return;
    const onWinMove = (ev: MouseEvent) => {
      const cur = marqueeDraftRef.current;
      if (!cur) return;
      const stageEl = pageRefs.current.get(cur.pageIdx);
      if (!stageEl) return;
      const r = stageEl.getBoundingClientRect();
      const nx = Math.max(-0.25, Math.min(1.25, (ev.clientX - r.left) / Math.max(1, r.width)));
      const ny = Math.max(-0.25, Math.min(1.25, (ev.clientY - r.top) / Math.max(1, r.height)));
      const next = { ...cur, curX: nx, curY: ny };
      marqueeDraftRef.current = next;
      setMarqueeDraft(next);
    };
    const onWinUp = (ev: MouseEvent) => {
      const cur = marqueeDraftRef.current;
      marqueeDraftRef.current = null;
      setMarqueeDraft(null);
      if (!cur) return;
      const stageEl = pageRefs.current.get(cur.pageIdx);
      let nx = cur.curX;
      let ny = cur.curY;
      if (stageEl) {
        const r = stageEl.getBoundingClientRect();
        nx = Math.max(-0.25, Math.min(1.25, (ev.clientX - r.left) / Math.max(1, r.width)));
        ny = Math.max(-0.25, Math.min(1.25, (ev.clientY - r.top) / Math.max(1, r.height)));
      }
      const mx0 = Math.min(cur.startX, nx);
      const my0 = Math.min(cur.startY, ny);
      const mw = Math.abs(nx - cur.startX);
      const mh = Math.abs(ny - cur.startY);
      if (mw >= 0.008 || mh >= 0.008) {
        justDraggedUntilRef.current = performance.now() + 80;
        const mx1 = mx0 + mw;
        const my1 = my0 + mh;
        const hits = objectsRef.current
          .filter((o) => marqueeIntersectsObject(mx0, my0, mx1, my1, o))
          .map((o) => o.index);
        if (cur.additive) {
          handleSelectObjs(Array.from(new Set([...activeSelIndicesRef.current, ...hits])));
        } else {
          handleSelectObjs(hits);
        }
      } else if (!cur.additive) {
        handleSelectObjs([]);
      }
    };
    window.addEventListener("mousemove", onWinMove);
    window.addEventListener("mouseup", onWinUp);
    return () => {
      window.removeEventListener("mousemove", onWinMove);
      window.removeEventListener("mouseup", onWinUp);
    };
  }, [hasMarqueeDraft, handleSelectObjs]);

  const handleToggleParaSelect = useCallback((paraId: number, multi: boolean) => {
    setSelectedParaIds((prev) => {
      if (!multi) return [paraId];
      return prev.includes(paraId) ? prev.filter((id) => id !== paraId) : [...prev, paraId];
    });
  }, []);

  const handleClearParaSelect = useCallback(() => {
    setSelectedParaIds([]);
  }, []);

  const handleJoinSelectedParas = useCallback(
    (pIdx: number, paras: ParagraphInfo[]) => {
      setSelectedParaIds([]);
      setTextEditor(null);
      setParaEditor(null);
      void onJoinParagraphs?.(pIdx, paras);
    },
    [onJoinParagraphs]
  );

  /** The write request for the block being edited in the inline editor. */
  const inlineRequest = useCallback(
    (payload: InlineTextApplyPayload): ReplaceParagraphReq | null => {
      const ed = textEditor && !textEditor.isNew ? textEditor : paraEditor;
      if (!ed) return null;
      const orig = "origNormRect" in ed ? ed.origNormRect : ed.normRect;
      // The reading view edits in a floating box whose own position means nothing on the page
      const rect = payload.posDirty && !reflowView ? payload.origNormRect : orig;
      const dx = rect.x - orig.x;
      const dy = rect.y - orig.y;
      return {
        page_index: ed.pageIdx,
        obj_indices: "objIndices" in ed ? ed.objIndices : [ed.objIdx],
        column_width_pt: payload.columnWidthPt,
        orig_norm_rect: rect,
        new_text: payload.text,
        font_family: payload.font,
        bold: payload.bold,
        italic: payload.italic,
        font_size: payload.size,
        fill_rgba: hexToRgba(payload.color),
        push_below: payload.pushBelow,
        align: payload.align,
        line_spacing_pt: payload.lineSpacingPt,
        angle_deg: ed.angleDeg,
        first_baseline_norm: ed.firstBaselineNorm
          ? [ed.firstBaselineNorm[0] + dx, ed.firstBaselineNorm[1] + dy]
          : null,
        runs: payload.runs,
        keep_lines: true,
        wrap: payload.wrap,
      };
    },
    [textEditor, paraEditor, reflowView]
  );

  const handleCommitInlineText = useCallback(
    (payload: InlineTextApplyPayload) => {
      if (textEditor) {
        const rgba = hexToRgba(payload.color);
        if (textEditor.isNew) {
          if (payload.text.trim()) {
            onAddText(
              textEditor.pageIdx,
              payload.text,
              payload.origNormRect.x,
              payload.origNormRect.y,
              payload.font,
              payload.bold,
              payload.italic,
              payload.size,
              rgba
            );
          }
        } else {
          const needsReflow =
            payload.widthDirty ||
            payload.posDirty ||
            payload.runs.length > 1 ||
            payload.text.includes("\n") ||
            payload.align !== "left" ||
            Math.abs(payload.origNormRect.x - textEditor.normRect.x) >= 1e-4 ||
            Math.abs(payload.origNormRect.y - textEditor.normRect.y) >= 1e-4;
          if (!needsReflow) {
            onReplaceText(
              textEditor.pageIdx,
              textEditor.objIdx,
              payload.text,
              payload.font,
              payload.bold,
              payload.italic,
              payload.size,
              rgba
            );
          } else {
            const req = inlineRequest(payload);
            if (req) onReplaceParagraph?.(req);
          }
        }
        setTextEditor(null);
        return;
      }

      if (paraEditor) {
        const req = inlineRequest(payload);
        if (req) onReplaceParagraph?.(req);
        setParaEditor(null);
      }
    },
    [textEditor, paraEditor, inlineRequest, onAddText, onReplaceText, onReplaceParagraph]
  );

  const handleSplitInlinePara = useCallback(
    (payload: InlineTextApplyPayload, charsBefore: number) => {
      const req = inlineRequest(payload);
      if (req) void onSplitTextBlock?.(req, charsBefore);
      setTextEditor(null);
      setParaEditor(null);
    },
    [inlineRequest, onSplitTextBlock]
  );

  const handleSplitPara = useCallback(
    (pageIdx: number, para: ParagraphInfo, charsBefore: number) => {
      const runs = paragraphToRuns(para, fonts[0]?.family ?? "Arial");
      void onSplitTextBlock?.(
        {
          page_index: pageIdx,
          obj_indices: para.obj_indices,
          column_width_pt: para.column_width_pt,
          orig_norm_rect: para.norm_rect,
          new_text: runsToPlainText(runs),
          font_family: para.font_name,
          bold: para.bold,
          italic: para.italic,
          font_size: para.font_size,
          fill_rgba: para.fill_rgba,
          push_below: false,
          align: para.align ?? "left",
          line_spacing_pt: para.line_spacing_pt ?? null,
          angle_deg: para.angle_deg ?? 0,
          first_baseline_norm: para.first_baseline_norm ?? null,
          runs,
          keep_lines: true,
          wrap: false,
        },
        charsBefore
      );
    },
    [fonts, onSplitTextBlock]
  );

  const handleCancelInlineText = useCallback(() => {
    setTextEditor(null);
    setParaEditor(null);
  }, []);

  // Hold Spacebar for temporary Hand pan mode
  useEffect(() => {
    const onSpaceDown = (e: KeyboardEvent) => {
      if (e.code !== "Space" || e.repeat) return;
      if (document.querySelector('[data-tool="combine-modal"]')) return;
      if (document.querySelector(".app-shell.is-fullscreen")) return;
      const el = document.activeElement as HTMLElement | null;
      const tag = (el?.tagName ?? "").toLowerCase();
      if (tag === "input" || tag === "textarea" || tag === "select" || el?.isContentEditable) {
        return;
      }
      e.preventDefault();
      setSpaceHeld(true);
    };
    const onSpaceUp = (e: KeyboardEvent) => {
      if (e.code === "Space") setSpaceHeld(false);
    };
    const onBlur = () => setSpaceHeld(false);
    window.addEventListener("keydown", onSpaceDown);
    window.addEventListener("keyup", onSpaceUp);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onSpaceDown);
      window.removeEventListener("keyup", onSpaceUp);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  // Global mousemove/mouseup for smooth Hand panning
  useEffect(() => {
    if (!isPanning) return;
    const onWinMove = (ev: MouseEvent) => {
      const pan = panRef.current;
      const vp = viewportRef.current;
      if (!pan || !vp) return;
      vp.scrollLeft = pan.scrollLeft - (ev.clientX - pan.startX);
      vp.scrollTop = pan.scrollTop - (ev.clientY - pan.startY);
    };
    const onWinUp = () => {
      panRef.current = null;
      setIsPanning(false);
    };
    window.addEventListener("mousemove", onWinMove);
    window.addEventListener("mouseup", onWinUp);
    return () => {
      window.removeEventListener("mousemove", onWinMove);
      window.removeEventListener("mouseup", onWinUp);
    };
  }, [isPanning]);

  const makeTextMapKey = useCallback((docId: string, pIdx: number): string => {
    const pRev = globalRenderRevLiveRef.current * 100000 + (pageRevisionsLiveRef.current[pIdx] ?? 0);
    return `${docId}:${pRev}:${pIdx}`;
  }, []);

  const ensureTextMap = useCallback(
    async (pIdx: number): Promise<PageTextMap | null> => {
      const pRev = globalRenderRev * 100000 + (pageRevisions[pIdx] ?? 0);
      const key = `${doc.doc_id}:${pRev}:${pIdx}`;
      const cached = textMapCacheRef.current.get(key);
      if (cached) return cached;
      try {
        const tm = await pdfApi.getPageTextMap(doc.doc_id, pIdx);
        textMapCacheRef.current.set(key, tm);
        if (textMapCacheRef.current.size > 24) {
          const oldest = textMapCacheRef.current.keys().next().value;
          if (oldest && oldest !== key) {
            textMapCacheRef.current.delete(oldest);
            imageOcrDoneRef.current.delete(oldest);
          }
        }
        return tm;
      } catch {
        return null;
      }
    },
    [doc.doc_id, globalRenderRev, pageRevisions]
  );

  const getPageAspect = useCallback(
    (pIdx: number): number => {
      const pm = doc.pages[pIdx];
      if (!pm || pm.width_pt <= 1) return 1.414;
      return pm.height_pt / pm.width_pt;
    },
    [doc.pages]
  );
  const getPageAspectLiveRef = useRef(getPageAspect);
  getPageAspectLiveRef.current = getPageAspect;

  const pumpImageOcrQueue = useCallback(() => {
    if (imageOcrRunningKeyRef.current !== null) return;
    const job = imageOcrQueuedRef.current;
    if (!job) return;
    imageOcrQueuedRef.current = null;
    if (imageOcrDoneRef.current.has(job.key)) {
      setImageOcrReadingKey((prev) => (prev === job.key ? null : prev));
      pumpImageOcrQueue();
      return;
    }
    if (
      job.docId !== docIdLiveRef.current ||
      (job.pageIdx !== pageIndexLiveRef.current && pendingImageActionRef.current?.key !== job.key)
    ) {
      setImageOcrReadingKey((prev) => (prev === job.key ? null : prev));
      return;
    }

    imageOcrRunningKeyRef.current = job.key;
    void pdfApi
      .getPageImageTextMap(job.docId, job.pageIdx)
      .then((mergedTm) => {
        textMapCacheRef.current.set(job.key, mergedTm);
        if (textMapCacheRef.current.size > 24) {
          const oldest = textMapCacheRef.current.keys().next().value;
          if (oldest && oldest !== job.key) {
            textMapCacheRef.current.delete(oldest);
            imageOcrDoneRef.current.delete(oldest);
          }
        }
        imageOcrDoneRef.current.add(job.key);

        const pending = pendingImageActionRef.current;
        const liveDrag = selDragRef.current;
        const stillHere =
          docIdLiveRef.current === job.docId &&
          pageIndexLiveRef.current === job.pageIdx &&
          !reflowViewLiveRef.current;

        if (pending && pending.key === job.key) {
          const stillDragging =
            pending.kind === "select_drag" &&
            !!liveDrag?.active &&
            liveDrag.pageIdx === job.pageIdx;
          if (!stillDragging) {
            pendingImageActionRef.current = null;
          }
          if (stillHere) {
            const aspect = getPageAspectLiveRef.current(job.pageIdx);
            const liveMode = modeLiveRef.current;
            const liveAnnot = annotToolLiveRef.current;

            if (pending.kind === "select_drag" && liveMode === "view") {
              if (mergedTm.rects.length > 0) {
                const i1 = findNearestCharIndex(mergedTm, pending.startNx, pending.startNy, aspect);
                const i2 = findNearestCharIndex(mergedTm, pending.endNx, pending.endNy, aspect);
                if (i1 >= 0 && i2 >= 0) {
                  const { rects, text } = buildTextSelection(mergedTm, i1, i2, aspect);
                  if (text.length > 0 || rects.length > 0) {
                    setTextSelection({
                      pageIdx: job.pageIdx,
                      startIdx: i1,
                      endIdx: i2,
                      rects,
                      text,
                    });
                  }
                }
              }
            } else if (
              (pending.kind === "highlight_drag" || pending.kind === "underline_drag") &&
              liveMode === "annotate" &&
              ((pending.kind === "highlight_drag" && liveAnnot === "highlight") ||
                (pending.kind === "underline_drag" && liveAnnot === "underline"))
            ) {
              const toolKind = pending.kind === "highlight_drag" ? "highlight" : "underline";
              let rects: NormRect[] = [];
              if (mergedTm.rects.length > 0) {
                const i1 = findNearestCharIndex(mergedTm, pending.startNx, pending.startNy, aspect);
                const i2 = findNearestCharIndex(mergedTm, pending.endNx, pending.endNy, aspect);
                if (i1 >= 0 && i2 >= 0) {
                  rects = buildTextSelection(mergedTm, i1, i2, aspect).rects;
                }
              }
              if (rects.length === 0) {
                rects = [
                  {
                    x: Math.min(pending.startNx, pending.endNx),
                    y: Math.min(pending.startNy, pending.endNy),
                    w: Math.max(0.01, Math.abs(pending.endNx - pending.startNx)),
                    h: Math.max(0.01, Math.abs(pending.endNy - pending.startNy)),
                  },
                ];
              }
              void onAddAnnotationLiveRef.current?.(job.pageIdx, {
                kind: toolKind,
                rects,
                color_rgba: annotRgba(
                  annotColorLiveRef.current,
                  toolKind === "highlight" ? 115 : 255
                ),
              });
            } else if (pending.kind === "select_all" && liveMode === "view") {
              if (mergedTm.rects.length > 0) {
                const endIdx = mergedTm.rects.length - 1;
                const { rects, text } = buildTextSelection(mergedTm, 0, endIdx, aspect);
                if (text.length > 0) {
                  setTextSelection({
                    pageIdx: job.pageIdx,
                    startIdx: 0,
                    endIdx,
                    rects,
                    text,
                  });
                }
              }
            } else if (
              (pending.kind === "select_word" || pending.kind === "select_paragraph") &&
              liveMode === "view"
            ) {
              if (mergedTm.rects.length > 0) {
                const idx = findNearestCharIndex(mergedTm, pending.nx, pending.ny, aspect);
                if (idx >= 0) {
                  const bounds =
                    pending.kind === "select_word"
                      ? findWordBoundsAt(mergedTm, idx, aspect)
                      : findParagraphBoundsAt(mergedTm, idx, aspect);
                  if (bounds) {
                    const [lo, hi] = bounds;
                    const { rects, text } = buildTextSelection(mergedTm, lo, hi, aspect);
                    if (text.length > 0) {
                      setTextSelection({
                        pageIdx: job.pageIdx,
                        startIdx: lo,
                        endIdx: hi,
                        rects,
                        text,
                      });
                    }
                  }
                }
              }
            }
          }
        }
      })
      .catch((err) => {
        console.error("Background image text recognition failed:", err);
        imageOcrDoneRef.current.add(job.key);
        if (pendingImageActionRef.current?.key === job.key) {
          pendingImageActionRef.current = null;
        }
      })
      .finally(() => {
        imageOcrRunningKeyRef.current = null;
        setImageOcrReadingKey((prev) => (prev === job.key ? null : prev));
        pumpImageOcrQueue();
      });
  }, []);

  const enqueueImageOcr = useCallback(
    (docId: string, pIdx: number, key: string, showBadge: boolean) => {
      if (imageOcrDoneRef.current.has(key)) return;
      if (showBadge) {
        setImageOcrReadingKey(key);
      }
      if (imageOcrRunningKeyRef.current === key) return;
      if (imageOcrDwellTimerRef.current !== null) {
        window.clearTimeout(imageOcrDwellTimerRef.current);
        imageOcrDwellTimerRef.current = null;
      }
      imageOcrQueuedRef.current = { docId, pageIdx: pIdx, key };
      pumpImageOcrQueue();
    },
    [pumpImageOcrQueue]
  );

  const [cutTextMap, setCutTextMap] = useState<PageTextMap | null>(null);
  useEffect(() => {
    if (mode !== "split_text") return;
    let alive = true;
    void ensureTextMap(pageIndex).then((tm) => {
      if (alive) setCutTextMap(tm);
    });
    return () => {
      alive = false;
      setCutTextMap(null);
    };
  }, [mode, pageIndex, ensureTextMap]);

  // Preload current page text map in view / text-markup modes so first drag selects immediately,
  // and after ~0.6 s dwell recognize text in images in the background (one page at a time).
  useEffect(() => {
    const eligible =
      !reflowView &&
      (mode === "view" ||
        (mode === "annotate" && (annotTool === "highlight" || annotTool === "underline")));
    if (!eligible) return;

    let alive = true;
    const targetDocId = doc.doc_id;
    const targetPage = pageIndex;
    const pRev = globalRenderRev * 100000 + (pageRevisions[targetPage] ?? 0);
    const key = `${targetDocId}:${pRev}:${targetPage}`;

    const mapPromise = ensureTextMap(targetPage);

    if (imageOcrDoneRef.current.has(key)) {
      return () => {
        alive = false;
      };
    }

    if (imageOcrDwellTimerRef.current !== null) {
      window.clearTimeout(imageOcrDwellTimerRef.current);
      imageOcrDwellTimerRef.current = null;
    }

    imageOcrDwellTimerRef.current = window.setTimeout(() => {
      imageOcrDwellTimerRef.current = null;
      void mapPromise.then((tm) => {
        if (!alive) return;
        if (!tm || !tm.has_unrecognized_images) return;
        if (imageOcrDoneRef.current.has(key)) return;
        enqueueImageOcr(targetDocId, targetPage, key, false);
      });
    }, 600);

    return () => {
      alive = false;
      if (imageOcrDwellTimerRef.current !== null) {
        window.clearTimeout(imageOcrDwellTimerRef.current);
        imageOcrDwellTimerRef.current = null;
      }
    };
  }, [
    mode,
    annotTool,
    reflowView,
    doc.doc_id,
    pageIndex,
    globalRenderRev,
    pageRevisions,
    ensureTextMap,
    enqueueImageOcr,
  ]);

  const commitMeasureDraft = useCallback(() => {
    if (
      mode !== "measure" ||
      calibratingScale ||
      (measureTool !== "perimeter" && measureTool !== "area") ||
      !measureDraft
    ) {
      return false;
    }
    const minPts = measureTool === "area" ? 3 : 2;
    if (measureDraft.points.length < minPts) return false;
    const pIdx = measureDraft.pageIdx;
    const pMeta = doc.pages[pIdx];
    if (!pMeta) return false;
    const pts = measureDraft.points;
    const res = computeMeasureResult(
      pts,
      measureTool,
      pMeta.width_pt,
      pMeta.height_pt,
      measureScaleRatio,
      calibratedMmPerPt,
      measureUnit
    );
    setMeasureDraft(null);
    onAddMeasurement?.({
      pageIndex: pIdx,
      kind: measureTool,
      points: pts,
      label: res.label,
      value: res.value,
      unit: res.unit,
    });
    return true;
  }, [
    mode,
    calibratingScale,
    measureTool,
    measureDraft,
    doc.pages,
    measureScaleRatio,
    calibratedMmPerPt,
    measureUnit,
    onAddMeasurement,
  ]);

  // Keyboard shortcuts: Ctrl+C copy, Ctrl+A select page text, Enter commit CAD polygon, Backspace undo vertex, Escape cancel
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (document.querySelector('[data-tool="combine-modal"]')) return;
      const el = document.activeElement as HTMLElement | null;
      const activeTag = (el?.tagName ?? "").toLowerCase();
      const isTextInput =
        activeTag === "input" ||
        activeTag === "textarea" ||
        activeTag === "select" ||
        !!el?.isContentEditable;

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "c") {
        if (isTextInput) return;
        if (textSelection && textSelection.text) {
          e.preventDefault();
          if (onCopyText) {
            onCopyText(textSelection.text);
          } else {
            navigator.clipboard?.writeText(textSelection.text).catch(() => {});
          }
        }
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
        if (isTextInput || mode !== "view" || reflowView) return;
        e.preventDefault();
        const targetPage = pageIndex;
        const targetDocId = doc.doc_id;
        void ensureTextMap(targetPage).then((tm) => {
          if (!tm) return;
          const key = makeTextMapKey(targetDocId, targetPage);
          if (tm.rects.length === 0 && tm.has_unrecognized_images && !imageOcrDoneRef.current.has(key)) {
            pendingImageActionRef.current = {
              kind: "select_all",
              docId: targetDocId,
              pageIdx: targetPage,
              key,
            };
            enqueueImageOcr(targetDocId, targetPage, key, true);
            return;
          }
          if (tm.rects.length === 0) return;
          const endIdx = tm.rects.length - 1;
          const { rects, text } = buildTextSelection(tm, 0, endIdx, getPageAspect(targetPage));
          if (text.length > 0) {
            setTextSelection({ pageIdx: targetPage, startIdx: 0, endIdx, rects, text });
          }
        });
      } else if (e.key === "Enter") {
        if (isTextInput) return;
        if (
          mode === "measure" &&
          !calibratingScale &&
          (measureTool === "area" || measureTool === "perimeter") &&
          measureDraft
        ) {
          if (commitMeasureDraft()) {
            e.preventDefault();
            e.stopPropagation();
          }
        }
      } else if (e.key === "Backspace") {
        if (isTextInput) return;
        if (mode === "measure" && measureDraft && measureDraft.points.length > 0) {
          e.preventDefault();
          setMeasureDraft((prev) =>
            !prev || prev.points.length <= 1
              ? null
              : { ...prev, points: prev.points.slice(0, -1) }
          );
        }
      } else if (e.key === "Escape") {
        if (calibratingScale) {
          setMeasureDraft(null);
          setCalibEditor(null);
          onCancelCalibrate?.();
        } else if (measureDraft) {
          setMeasureDraft(null);
        } else if (textSelection || pendingImageActionRef.current) {
          setTextSelection(null);
          pendingImageActionRef.current = null;
          setImageOcrReadingKey(null);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [
    mode,
    reflowView,
    doc.doc_id,
    pageIndex,
    ensureTextMap,
    makeTextMapKey,
    enqueueImageOcr,
    getPageAspect,
    measureTool,
    textSelection,
    onCopyText,
    calibratingScale,
    measureDraft,
    onCancelCalibrate,
    commitMeasureDraft,
  ]);

  const handleCopySelection = useCallback(() => {
    if (!textSelection || !textSelection.text) return;
    if (onCopyText) {
      onCopyText(textSelection.text);
    } else {
      navigator.clipboard?.writeText(textSelection.text).catch(() => {});
    }
  }, [textSelection, onCopyText]);

  const handleQuickAnnotateSelection = useCallback(
    (kind: "highlight" | "underline") => {
      if (!textSelection || textSelection.rects.length === 0 || !onAddAnnotation) return;
      onAddAnnotation(textSelection.pageIdx, {
        kind,
        rects: textSelection.rects,
        color_rgba:
          kind === "highlight" ? annotRgba("#ffea00", 115) : annotRgba(annotColor, 255),
      });
      setTextSelection(null);
    },
    [textSelection, onAddAnnotation, annotColor]
  );

  const handleStageMouseDown = useCallback(
    (pIdx: number, nx: number, ny: number, e: React.MouseEvent<HTMLDivElement>) => {
      if (mode === "view") {
        onSelectAnnot?.(null);
        if (e.detail >= 3) {
          selDragRef.current = null;
          const targetDocId = doc.doc_id;
          void ensureTextMap(pIdx).then((tm) => {
            if (!tm) return;
            const key = makeTextMapKey(targetDocId, pIdx);
            if (
              tm.has_unrecognized_images &&
              !imageOcrDoneRef.current.has(key) &&
              (tm.rects.length === 0 || !pointNearCharBox(tm, nx, ny))
            ) {
              pendingImageActionRef.current = {
                kind: "select_paragraph",
                docId: targetDocId,
                pageIdx: pIdx,
                key,
                nx,
                ny,
              };
              enqueueImageOcr(targetDocId, pIdx, key, true);
              return;
            }
            if (tm.rects.length === 0) return;
            const aspect = getPageAspect(pIdx);
            const idx = findNearestCharIndex(tm, nx, ny, aspect);
            if (idx < 0) return;
            const bounds = findParagraphBoundsAt(tm, idx, aspect);
            if (!bounds) return;
            const [lo, hi] = bounds;
            const { rects, text } = buildTextSelection(tm, lo, hi, aspect);
            if (text.length > 0) {
              setTextSelection({ pageIdx: pIdx, startIdx: lo, endIdx: hi, rects, text });
            }
          });
          return;
        }
        setTextSelection(null);
        pendingImageActionRef.current = null;
        selDragRef.current = { pageIdx: pIdx, startNx: nx, startNy: ny, active: true };
        void ensureTextMap(pIdx);
        return;
      }

      if (mode === "redact") {
        e.stopPropagation();
        setRedactDraft({ pageIdx: pIdx, startX: nx, startY: ny, curX: nx, curY: ny });
        return;
      }

      if (mode === "edit_object" && e.target === e.currentTarget) {
        setTextEditor(null);
        setParaEditor(null);
        const additive = e.shiftKey || e.ctrlKey || e.metaKey;
        if (!additive) {
          handleSelectObjs([]);
        }
        handleStartMarquee(pIdx, nx, ny, additive);
        return;
      }

      if (mode === "annotate") {
        if (annotTool === "note") {
          e.stopPropagation();
          setNoteEditor({ pageIdx: pIdx, nx, ny, text: "" });
          return;
        }
        if (annotTool === "stamp") {
          e.stopPropagation();
          onAddAnnotation?.(pIdx, {
            kind: "stamp",
            image_path: null,
            png_bytes: null,
            rect: {
              x: Math.max(0.02, Math.min(0.8, nx - 0.08)),
              y: Math.max(0.02, Math.min(0.88, ny - 0.04)),
              w: 0.16,
              h: 0.08,
            },
            remove_white_bg: true,
            white_threshold: 230,
          });
          return;
        }
        if (annotTool === "highlight" || annotTool === "underline") {
          void ensureTextMap(pIdx);
        }
        setAnnotDraft({
          pageIdx: pIdx,
          tool: annotTool,
          startX: nx,
          startY: ny,
          curX: nx,
          curY: ny,
          points: [[nx, ny]],
        });
        return;
      }

      if (mode === "measure") {
        e.stopPropagation();
        const activeEl = document.activeElement as HTMLElement | null;
        if (activeEl && activeEl.tagName === "BUTTON") {
          activeEl.blur();
        }
        if (calibratingScale) {
          if (!measureDraft || measureDraft.pageIdx !== pIdx || measureDraft.points.length === 0) {
            setMeasureDraft({ pageIdx: pIdx, points: [[nx, ny]], cursor: [nx, ny] });
          } else {
            const p1 = measureDraft.points[0];
            const pMeta = doc.pages[pIdx];
            const distPt = Math.hypot(
              (nx - p1[0]) * pMeta.width_pt,
              (ny - p1[1]) * pMeta.height_pt
            );
            setMeasureDraft(null);
            if (distPt > 2) {
              setCalibEditor({
                pageIdx: pIdx,
                distPt,
                nx,
                ny,
                realMm: "1000",
              });
            }
          }
          return;
        }

        if (measureTool === "distance") {
          if (!measureDraft || measureDraft.pageIdx !== pIdx || measureDraft.points.length === 0) {
            setMeasureDraft({ pageIdx: pIdx, points: [[nx, ny]], cursor: [nx, ny] });
          } else {
            const pts: [number, number][] = [measureDraft.points[0], [nx, ny]];
            const pMeta = doc.pages[pIdx];
            const res = computeMeasureResult(
              pts,
              "distance",
              pMeta.width_pt,
              pMeta.height_pt,
              measureScaleRatio,
              calibratedMmPerPt,
              measureUnit
            );
            setMeasureDraft(null);
            if (res.value > 0) {
              onAddMeasurement?.({
                pageIndex: pIdx,
                kind: "distance",
                points: pts,
                label: res.label,
                value: res.value,
                unit: res.unit,
              });
            }
          }
        } else {
          // perimeter or area polygon: click adds vertex; clicking near vertex #0 closes Area polygon
          if (
            measureTool === "area" &&
            measureDraft &&
            measureDraft.pageIdx === pIdx &&
            measureDraft.points.length >= 3 &&
            Math.hypot(measureDraft.points[0][0] - nx, measureDraft.points[0][1] - ny) < 0.016
          ) {
            commitMeasureDraft();
            return;
          }
          setMeasureDraft((prev) => {
            if (!prev || prev.pageIdx !== pIdx) {
              return { pageIdx: pIdx, points: [[nx, ny]], cursor: [nx, ny] };
            }
            const last = prev.points[prev.points.length - 1];
            if (last && Math.hypot(last[0] - nx, last[1] - ny) < 0.004) {
              return prev;
            }
            return { ...prev, points: [...prev.points, [nx, ny]], cursor: [nx, ny] };
          });
        }
      }
    },
    [
      mode,
      onSelectAnnot,
      doc.doc_id,
      ensureTextMap,
      makeTextMapKey,
      enqueueImageOcr,
      getPageAspect,
      annotTool,
      onAddAnnotation,
      calibratingScale,
      measureDraft,
      doc.pages,
      measureTool,
      measureScaleRatio,
      calibratedMmPerPt,
      measureUnit,
      onAddMeasurement,
      commitMeasureDraft,
      handleSelectObjs,
      handleStartMarquee,
    ]
  );

  const handleStageMouseMove = useCallback(
    (pIdx: number, nx: number, ny: number) => {
      if (mode === "redact" && redactDraft && redactDraft.pageIdx === pIdx) {
        setRedactDraft((prev) => (prev ? { ...prev, curX: nx, curY: ny } : null));
        return;
      }

      if (marqueeDraftRef.current) return;

      if (mode === "view" && selDragRef.current?.active && selDragRef.current.pageIdx === pIdx) {
        const drag = selDragRef.current;
        if (Math.hypot(nx - drag.startNx, ny - drag.startNy) < 0.005) return;
        const pRev = globalRenderRev * 100000 + (pageRevisions[pIdx] ?? 0);
        const key = `${doc.doc_id}:${pRev}:${pIdx}`;
        const tm = textMapCacheRef.current.get(key);
        if (
          tm?.has_unrecognized_images &&
          !imageOcrDoneRef.current.has(key) &&
          (tm.rects.length === 0 || !pointNearCharBox(tm, drag.startNx, drag.startNy))
        ) {
          pendingImageActionRef.current = {
            kind: "select_drag",
            docId: doc.doc_id,
            pageIdx: pIdx,
            key,
            startNx: drag.startNx,
            startNy: drag.startNy,
            endNx: nx,
            endNy: ny,
          };
          enqueueImageOcr(doc.doc_id, pIdx, key, true);
          return;
        }
        if (!tm || tm.rects.length === 0) return;
        const aspect = getPageAspect(pIdx);
        const i1 = findNearestCharIndex(tm, drag.startNx, drag.startNy, aspect);
        const i2 = findNearestCharIndex(tm, nx, ny, aspect);
        if (i1 >= 0 && i2 >= 0) {
          const { rects, text } = buildTextSelection(tm, i1, i2, aspect);
          setTextSelection({ pageIdx: pIdx, startIdx: i1, endIdx: i2, rects, text });
        }
        return;
      }

      if (mode === "annotate" && annotDraft && annotDraft.pageIdx === pIdx) {
        setAnnotDraft((prev) => {
          if (!prev) return null;
          if (prev.tool === "ink") {
            const last = prev.points[prev.points.length - 1];
            if (last && Math.hypot(last[0] - nx, last[1] - ny) < 0.003) return prev;
            return { ...prev, curX: nx, curY: ny, points: [...prev.points, [nx, ny]] };
          }
          return { ...prev, curX: nx, curY: ny };
        });
        return;
      }

      if (mode === "measure" && measureDraft && measureDraft.pageIdx === pIdx) {
        setMeasureDraft((prev) => (prev ? { ...prev, cursor: [nx, ny] } : null));
      }
    },
    [mode, globalRenderRev, pageRevisions, doc.doc_id, annotDraft, measureDraft, redactDraft, getPageAspect, enqueueImageOcr]
  );

  const handleStageMouseUp = useCallback(
    async (pIdx: number, nx: number, ny: number) => {
      if (marqueeDraftRef.current) return;

      if (mode === "redact" && redactDraft && redactDraft.pageIdx === pIdx) {
        const draft = redactDraft;
        setRedactDraft(null);
        const x = Math.min(draft.startX, nx);
        const y = Math.min(draft.startY, ny);
        const w = Math.abs(nx - draft.startX);
        const h = Math.abs(ny - draft.startY);
        if (w >= 0.008 && h >= 0.008) {
          onAddPendingRedaction?.(pIdx, { x, y, w, h });
        }
        return;
      }

      if (mode === "view" && selDragRef.current?.active) {
        const drag = selDragRef.current;
        drag.active = false;
        if (drag.pageIdx === pIdx && Math.hypot(nx - drag.startNx, ny - drag.startNy) >= 0.005) {
          const targetDocId = doc.doc_id;
          const tm = await ensureTextMap(pIdx);
          const key = makeTextMapKey(targetDocId, pIdx);
          if (
            tm?.has_unrecognized_images &&
            !imageOcrDoneRef.current.has(key) &&
            (tm.rects.length === 0 || !pointNearCharBox(tm, drag.startNx, drag.startNy))
          ) {
            pendingImageActionRef.current = {
              kind: "select_drag",
              docId: targetDocId,
              pageIdx: pIdx,
              key,
              startNx: drag.startNx,
              startNy: drag.startNy,
              endNx: nx,
              endNy: ny,
            };
            enqueueImageOcr(targetDocId, pIdx, key, true);
            return;
          }
          if (tm && tm.rects.length > 0) {
            const aspect = getPageAspect(pIdx);
            const i1 = findNearestCharIndex(tm, drag.startNx, drag.startNy, aspect);
            const i2 = findNearestCharIndex(tm, nx, ny, aspect);
            if (i1 >= 0 && i2 >= 0) {
              const { rects, text } = buildTextSelection(tm, i1, i2, aspect);
              setTextSelection({ pageIdx: pIdx, startIdx: i1, endIdx: i2, rects, text });
            }
          }
        } else {
          pendingImageActionRef.current = null;
          setImageOcrReadingKey(null);
        }
        return;
      }

      if (mode === "annotate" && annotDraft && annotDraft.pageIdx === pIdx) {
        const draft = annotDraft;
        setAnnotDraft(null);
        if (!onAddAnnotation) return;

        if (draft.tool === "highlight" || draft.tool === "underline") {
          const dragDist = Math.hypot(nx - draft.startX, ny - draft.startY);
          if (dragDist < 0.008) return;
          let rects: NormRect[] = [];
          const targetDocId = doc.doc_id;
          const tm = await ensureTextMap(pIdx);
          const key = makeTextMapKey(targetDocId, pIdx);
          if (
            tm?.has_unrecognized_images &&
            !imageOcrDoneRef.current.has(key) &&
            (tm.rects.length === 0 || !pointNearCharBox(tm, draft.startX, draft.startY))
          ) {
            pendingImageActionRef.current = {
              kind: draft.tool === "highlight" ? "highlight_drag" : "underline_drag",
              docId: targetDocId,
              pageIdx: pIdx,
              key,
              startNx: draft.startX,
              startNy: draft.startY,
              endNx: nx,
              endNy: ny,
            };
            enqueueImageOcr(targetDocId, pIdx, key, true);
            return;
          }
          if (tm && tm.rects.length > 0) {
            const aspect = getPageAspect(pIdx);
            const i1 = findNearestCharIndex(tm, draft.startX, draft.startY, aspect);
            const i2 = findNearestCharIndex(tm, nx, ny, aspect);
            if (i1 >= 0 && i2 >= 0) {
              rects = buildTextSelection(tm, i1, i2, aspect).rects;
            }
          }
          if (rects.length === 0) {
            rects = [
              {
                x: Math.min(draft.startX, nx),
                y: Math.min(draft.startY, ny),
                w: Math.max(0.01, Math.abs(nx - draft.startX)),
                h: Math.max(0.01, Math.abs(ny - draft.startY)),
              },
            ];
          }
          await onAddAnnotation(pIdx, {
            kind: draft.tool,
            rects,
            color_rgba: annotRgba(annotColor, draft.tool === "highlight" ? 115 : 255),
          });
        } else if (draft.tool === "arrow") {
          if (Math.hypot(nx - draft.startX, ny - draft.startY) < 0.01) return;
          await onAddAnnotation(pIdx, {
            kind: "arrow",
            start: [draft.startX, draft.startY],
            end: [nx, ny],
            color_rgba: annotRgba(annotColor, 255),
            stroke_width: annotStrokeWidth,
            label: null,
          });
        } else if (draft.tool === "ink") {
          const pts = [...draft.points, [nx, ny]] as [number, number][];
          if (pts.length < 2) return;
          await onAddAnnotation(pIdx, {
            kind: "ink",
            strokes: [pts],
            color_rgba: annotRgba(annotColor, 255),
            stroke_width: annotStrokeWidth,
          });
        }
      }
    },
    [
      mode,
      doc.doc_id,
      annotDraft,
      redactDraft,
      onAddPendingRedaction,
      onAddAnnotation,
      ensureTextMap,
      makeTextMapKey,
      enqueueImageOcr,
      getPageAspect,
      annotColor,
      annotStrokeWidth,
    ]
  );

  const handleStageDoubleClick = useCallback(
    async (pIdx: number, nx: number, ny: number) => {
      if (mode === "view") {
        const targetDocId = doc.doc_id;
        const tm = await ensureTextMap(pIdx);
        if (!tm) return;
        const key = makeTextMapKey(targetDocId, pIdx);
        if (
          tm.has_unrecognized_images &&
          !imageOcrDoneRef.current.has(key) &&
          (tm.rects.length === 0 || !pointNearCharBox(tm, nx, ny))
        ) {
          pendingImageActionRef.current = {
            kind: "select_word",
            docId: targetDocId,
            pageIdx: pIdx,
            key,
            nx,
            ny,
          };
          enqueueImageOcr(targetDocId, pIdx, key, true);
          return;
        }
        if (tm.rects.length === 0) return;
        const aspect = getPageAspect(pIdx);
        const idx = findNearestCharIndex(tm, nx, ny, aspect);
        if (idx < 0) return;
        const bounds = findWordBoundsAt(tm, idx, aspect);
        if (!bounds) return;
        const [lo, hi] = bounds;
        const { rects, text } = buildTextSelection(tm, lo, hi, aspect);
        if (text.length > 0) {
          setTextSelection({ pageIdx: pIdx, startIdx: lo, endIdx: hi, rects, text });
        }
        return;
      }

      if (
        mode === "measure" &&
        !calibratingScale &&
        (measureTool === "perimeter" || measureTool === "area") &&
        measureDraft &&
        measureDraft.pageIdx === pIdx
      ) {
        commitMeasureDraft();
      }
    },
    [
      mode,
      doc.doc_id,
      ensureTextMap,
      makeTextMapKey,
      enqueueImageOcr,
      getPageAspect,
      calibratingScale,
      measureTool,
      measureDraft,
      commitMeasureDraft,
    ]
  );

  const fetchPageUrl = useCallback(
    (
      pIdx: number,
      pageRev: number,
      renderScale: number,
      priority: RenderPriority = 0,
      isCancelled?: () => boolean
    ): Promise<string> => {
      return fetchCachedPageUrl(doc.doc_id, pageRev, pIdx, renderScale, priority, isCancelled);
    },
    [doc.doc_id]
  );

  // Reset scroll anchor when switching tabs (cross-tab renderCache preserves rendered pages!)
  useEffect(() => {
    scrollAnchorRef.current = { page: 0, relY: 0 };
  }, [doc.doc_id]);

  // Directional neighbor prefetch for BOTH continuous and single-page modes using aligned scale
  useEffect(() => {
    if (zoom > 2.2 || doc.page_count <= 1) return;
    let active = true;
    const dpr = window.devicePixelRatio || 1;
    const renderScale = computePageRenderScale(zoom, dpr);
    const dir = scrollDirRef.current;
    const candidates = [pageIndex + dir, pageIndex - dir, pageIndex + 2 * dir].filter(
      (idx) => idx >= 0 && idx < doc.page_count
    );
    const timer = window.setTimeout(() => {
      if (!active) return;
      for (const idx of candidates) {
        const pRev = globalRenderRev * 100000 + (pageRevisions[idx] ?? 0);
        void fetchPageUrl(idx, pRev, renderScale, 1, () => !active).catch(() => {});
      }
    }, 140);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [
    scrollMode,
    pageIndex,
    doc.page_count,
    zoom,
    globalRenderRev,
    pageRevisions,
    fetchPageUrl,
  ]);

  const onPageRendered = useCallback((pIdx: number, pRev: number) => {
    const pending = pendingCommitRef.current;
    if (pending && pending.pageIdx === pIdx && pRev >= pending.targetRev) {
      window.clearTimeout(pending.timer);
      pendingCommitRef.current = null;
      setDragState(null);
    }
  }, []);

  const setViewportRefs = useCallback((el: HTMLDivElement | null) => {
    viewportRef.current = el;
    setViewportEl(el);
  }, []);

  const registerPageRef = useCallback(
    (idx: number, el: HTMLDivElement | null, prevEl?: HTMLDivElement | null) => {
      if (el) {
        pageRefs.current.set(idx, el);
      } else if (!prevEl || pageRefs.current.get(idx) === prevEl) {
        pageRefs.current.delete(idx);
      }
    },
    []
  );

  const emitViewportSlice = useCallback(() => {
    const vp = viewportRef.current;
    if (!vp || doc.pages.length === 0) return;
    const vpTop = vp.scrollTop;
    const vpBottom = vpTop + vp.clientHeight;
    const clamp01 = (v: number) => Math.max(0, Math.min(1, v));

    if (scrollMode === "single") {
      const el = pageRefs.current.get(pageIndex);
      if (!el) {
        viewportTracker.emit({
          startPage: pageIndex,
          startFrac: 0,
          endPage: pageIndex,
          endFrac: 1,
        });
        return;
      }
      const elTop = el.offsetTop;
      const elH = Math.max(1, el.offsetHeight);
      const startFrac = clamp01((vpTop - elTop) / elH);
      const endFrac = clamp01(Math.max(Math.min(1, startFrac + 0.06), (vpBottom - elTop) / elH));
      viewportTracker.emit({
        startPage: pageIndex,
        startFrac,
        endPage: pageIndex,
        endFrac,
      });
      return;
    }

    let startPage: number | null = null;
    let startFrac = 0;
    let endPage: number | null = null;
    let endFrac = 1;

    for (const p of doc.pages) {
      const el = pageRefs.current.get(p.index);
      if (!el) continue;
      const elTop = el.offsetTop;
      const elH = Math.max(1, el.offsetHeight);
      const elBottom = elTop + elH;

      if (startPage === null && elBottom > vpTop) {
        startPage = p.index;
        startFrac = vpTop <= elTop ? 0 : clamp01((vpTop - elTop) / elH);
      }
      if (elTop < vpBottom) {
        endPage = p.index;
        endFrac = vpBottom >= elBottom ? 1 : clamp01((vpBottom - elTop) / elH);
      }
    }

    const sp = startPage ?? pageIndex;
    let ep = endPage ?? sp;
    if (ep < sp) {
      ep = sp;
      endFrac = Math.min(1, Math.max(startFrac + 0.06, 1));
    } else if (ep === sp && endFrac < startFrac + 0.04) {
      endFrac = Math.min(1, startFrac + 0.04);
    }

    viewportTracker.emit({
      startPage: sp,
      startFrac,
      endPage: ep,
      endFrac,
    });
  }, [doc.pages, pageIndex, scrollMode, viewportTracker]);

  // Subscribe to interactive left-sidebar viewport frame scrubbing
  useEffect(() => {
    const unsub = viewportTracker.subscribeScrub((targetPage, fracInPage) => {
      const vp = viewportRef.current;
      if (!vp || doc.pages.length === 0) return;
      const safePage = Math.max(0, Math.min(doc.pages.length - 1, targetPage));
      programmaticScrollUntilRef.current = 0;

      if (scrollMode === "single") {
        const clampedFrac = Math.max(0, Math.min(1, fracInPage));
        if (safePage !== pageIndexLiveRef.current) {
          pendingScrubFracRef.current = clampedFrac;
          onPageChange(safePage);
        } else {
          const el = pageRefs.current.get(safePage);
          if (el && vp.scrollHeight > vp.clientHeight) {
            const maxScroll = Math.max(0, vp.scrollHeight - vp.clientHeight);
            vp.scrollTop = Math.max(
              0,
              Math.min(maxScroll, el.offsetTop + el.offsetHeight * clampedFrac)
            );
          }
          emitViewportSlice();
        }
        return;
      }

      const el = pageRefs.current.get(safePage);
      if (!el) return;
      const elTop = el.offsetTop;
      const elH = Math.max(1, el.offsetHeight);
      let rawTop: number;
      if (fracInPage <= 1) {
        rawTop = elTop + elH * Math.max(0, fracInPage);
      } else {
        const nextEl = pageRefs.current.get(safePage + 1);
        const gapProg = Math.min(1, fracInPage - 1);
        const gapEnd = nextEl ? nextEl.offsetTop : elTop + elH;
        rawTop = elTop + elH + (gapEnd - (elTop + elH)) * gapProg;
      }
      const maxScroll = Math.max(0, vp.scrollHeight - vp.clientHeight);
      vp.scrollTop = Math.max(0, Math.min(maxScroll, rawTop));
      emitViewportSlice();
    });
    return unsub;
  }, [doc.pages.length, scrollMode, onPageChange, viewportTracker, emitViewportSlice]);

  // Apply deferred vertical scrub offset after Single-Page mode switches page
  useEffect(() => {
    if (scrollMode !== "single" || pendingScrubFracRef.current === null) return;
    const frac = pendingScrubFracRef.current;
    pendingScrubFracRef.current = null;
    const rafId = requestAnimationFrame(() => {
      const vp = viewportRef.current;
      const el = pageRefs.current.get(pageIndex);
      if (vp && el && vp.scrollHeight > vp.clientHeight) {
        const maxScroll = Math.max(0, vp.scrollHeight - vp.clientHeight);
        vp.scrollTop = Math.max(0, Math.min(maxScroll, el.offsetTop + el.offsetHeight * frac));
      }
      emitViewportSlice();
    });
    return () => cancelAnimationFrame(rafId);
  }, [pageIndex, scrollMode, emitViewportSlice]);

  useEffect(() => {
    setTextEditor(null);
  }, [doc.doc_id, mode]);

  // Fit Page / Fit Width computation (guarded by seq so zooming never snaps back!)
  useEffect(() => {
    if (
      !fitRequest ||
      fitRequest.seq === lastAppliedFitSeqRef.current ||
      !viewportRef.current ||
      !onZoomChange
    ) {
      return;
    }
    lastAppliedFitSeqRef.current = fitRequest.seq;
    const vp = viewportRef.current;
    const meta = doc.pages[pageIndex];
    if (!meta) return;
    const availW = Math.max(120, vp.clientWidth - 48);
    const availH = Math.max(120, vp.clientHeight - 48);
    const wZoom = availW / (meta.width_pt * (96 / 72));
    const hZoom = availH / (meta.height_pt * (96 / 72));
    const target = fitRequest.kind === "width" ? wZoom : Math.min(wZoom, hZoom);
    const clamped = Math.min(8.0, Math.max(0.25, +target.toFixed(2)));
    onZoomChange(clamped);
  }, [fitRequest, doc.pages, pageIndex, onZoomChange]);

  // Jump to requested page
  useEffect(() => {
    if (!scrollRequest || scrollRequest.seq === lastAppliedScrollSeqRef.current || !viewportRef.current) {
      return;
    }
    lastAppliedScrollSeqRef.current = scrollRequest.seq;
    const vp = viewportRef.current;
    programmaticScrollUntilRef.current = performance.now() + 220;
    if (scrollMode === "single") {
      if (pendingLandBottomRef.current) {
        pendingLandBottomRef.current = false;
        requestAnimationFrame(() => {
          if (viewportRef.current) {
            viewportRef.current.scrollTop = viewportRef.current.scrollHeight;
            emitViewportSlice();
          }
        });
      } else {
        vp.scrollTop = 0;
      }
    } else {
      const el = pageRefs.current.get(scrollRequest.page);
      if (el) {
        vp.scrollTop = scrollRequest.page === 0 ? 0 : Math.max(0, el.offsetTop - 16);
      }
    }
    scrollAnchorRef.current = { page: scrollRequest.page, relY: 0 };
    requestAnimationFrame(() => emitViewportSlice());
  }, [scrollRequest, scrollMode, emitViewportSlice]);

  // Restore scroll position when switching document tabs
  useEffect(() => {
    const vp = viewportRef.current;
    if (!vp) return;
    programmaticScrollUntilRef.current = performance.now() + 220;
    if (scrollMode === "single") {
      vp.scrollTop = 0;
    } else {
      const el = pageRefs.current.get(pageIndex);
      if (el && pageIndex > 0) {
        vp.scrollTop = Math.max(0, el.offsetTop - 16);
      } else {
        vp.scrollTop = 0;
      }
    }
    scrollAnchorRef.current = { page: pageIndex, relY: 0 };
    requestAnimationFrame(() => emitViewportSlice());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc.doc_id]);

  // Handle switching between continuous and single page mode
  useLayoutEffect(() => {
    if (prevScrollModeRef.current === scrollMode) return;
    prevScrollModeRef.current = scrollMode;
    const vp = viewportRef.current;
    if (!vp) return;
    programmaticScrollUntilRef.current = performance.now() + 220;
    if (scrollMode === "single") {
      vp.scrollTop = 0;
    } else {
      const el = pageRefs.current.get(pageIndex);
      if (el) {
        vp.scrollTop = pageIndex === 0 ? 0 : Math.max(0, el.offsetTop - 16);
      }
    }
    requestAnimationFrame(() => emitViewportSlice());
  }, [scrollMode, pageIndex, emitViewportSlice]);

  // Emit slice when active page changes in single mode
  useEffect(() => {
    if (scrollMode === "single") {
      requestAnimationFrame(() => emitViewportSlice());
    }
  }, [scrollMode, pageIndex, emitViewportSlice]);

  const fetchTileUrl = useCallback(
    (
      pIdx: number,
      pageRev: number,
      virtualW: number,
      virtualH: number,
      tileX: number,
      tileY: number,
      tileW: number,
      tileH: number,
      isCancelled?: () => boolean
    ): Promise<string> => {
      return fetchCachedTileUrl(
        doc.doc_id,
        pageRev,
        pIdx,
        virtualW,
        virtualH,
        tileX,
        tileY,
        tileW,
        tileH,
        isCancelled
      );
    },
    [doc.doc_id]
  );

  // Preserve scroll anchor (vertical & horizontal center) when zoom changes
  useLayoutEffect(() => {
    const oldZoom = prevZoomRef.current;
    if (oldZoom === zoom) return;
    prevZoomRef.current = zoom;
    const vp = viewportRef.current;
    if (!vp) return;
    const ratio = zoom / Math.max(0.05, oldZoom);
    if (vp.scrollWidth > vp.clientWidth + 4) {
      const oldCenterX = vp.scrollLeft + vp.clientWidth * 0.5;
      vp.scrollLeft = Math.max(0, oldCenterX * ratio - vp.clientWidth * 0.5);
    }
    if (scrollMode === "single") {
      requestAnimationFrame(() => emitViewportSlice());
      return;
    }
    const anchor = scrollAnchorRef.current;
    const el = pageRefs.current.get(anchor.page);
    if (el) {
      programmaticScrollUntilRef.current = performance.now() + 180;
      vp.scrollTop = Math.max(0, el.offsetTop + anchor.relY * el.offsetHeight);
    }
    requestAnimationFrame(() => emitViewportSlice());
  }, [zoom, scrollMode, emitViewportSlice]);

  // Re-emit slice when viewport container resizes (rAF-throttled for 60fps window drag)
  useEffect(() => {
    if (!viewportEl || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => {
      if (resizeRafRef.current !== null) return;
      resizeRafRef.current = requestAnimationFrame(() => {
        resizeRafRef.current = null;
        emitViewportSlice();
        scheduleDrawOverlays();
      });
    });
    ro.observe(viewportEl);
    emitViewportSlice();
    return () => {
      ro.disconnect();
      if (resizeRafRef.current !== null) {
        cancelAnimationFrame(resizeRafRef.current);
        resizeRafRef.current = null;
      }
    };
  }, [viewportEl, emitViewportSlice]);

  // Non-passive wheel listener: Ctrl+Wheel zoom + Single Page flip
  useEffect(() => {
    if (!viewportEl) return;
    const onWheel = (e: WheelEvent) => {
      if (e.ctrlKey && onZoomChange) {
        e.preventDefault();
        const step = e.deltaY < 0 ? 0.15 : -0.15;
        const next = Math.min(8.0, Math.max(0.25, +(zoomRef.current + step).toFixed(2)));
        onZoomChange(next);
        return;
      }
      if (scrollMode === "single" && Math.abs(e.deltaY) > 4) {
        const now = performance.now();
        const fitsVertically = viewportEl.scrollHeight <= viewportEl.clientHeight + 4;
        if (
          e.deltaY > 0 &&
          (fitsVertically ||
            viewportEl.scrollTop + viewportEl.clientHeight >= viewportEl.scrollHeight - 2)
        ) {
          if (pageIndex < doc.page_count - 1) {
            e.preventDefault();
            if (now - lastSingleFlipRef.current >= 220) {
              lastSingleFlipRef.current = now;
              pendingLandBottomRef.current = false;
              onJumpPage(pageIndex + 1);
            }
          }
        } else if (e.deltaY < 0 && (fitsVertically || viewportEl.scrollTop <= 2)) {
          if (pageIndex > 0) {
            e.preventDefault();
            if (now - lastSingleFlipRef.current >= 220) {
              lastSingleFlipRef.current = now;
              pendingLandBottomRef.current = !fitsVertically;
              onJumpPage(pageIndex - 1);
            }
          }
        }
      }
    };
    viewportEl.addEventListener("wheel", onWheel, { passive: false });
    return () => viewportEl.removeEventListener("wheel", onWheel);
  }, [viewportEl, onZoomChange, scrollMode, pageIndex, doc.page_count, onJumpPage]);

  // Global window drag tracking so dragging never gets stuck outside canvas
  const isDraggingActive = !!dragState && !dragState.committing;
  useLayoutEffect(() => {
    if (!isDraggingActive) return;

    const onWinMove = (e: MouseEvent) => {
      const activeStage = pageRefs.current.get(pageIndex);
      if (!activeStage) return;
      const rect = activeStage.getBoundingClientRect();

      const cur = dragStateRef.current;
      if (!cur || cur.committing) return;
      const pxDist = Math.hypot(e.clientX - cur.startX, e.clientY - cur.startY);
      if (!cur.moved && pxDist < 3) return;

      const dxNorm = (e.clientX - cur.startX) / Math.max(1, rect.width);
      const dyNorm = (e.clientY - cur.startY) / Math.max(1, rect.height);

      if (cur.kind === "move_crop") {
        const nx = Math.max(0, Math.min(1 - cur.origRect.w, cur.origRect.x + dxNorm));
        const ny = Math.max(0, Math.min(1 - cur.origRect.h, cur.origRect.y + dyNorm));
        setCropRect({ ...cur.origRect, x: nx, y: ny });
        const next = {
          ...cur,
          moved: true,
          dxNorm,
          dyNorm,
          stageW: rect.width,
          stageH: rect.height,
          altKey: e.altKey,
        };
        setDragState(next);
        return;
      }
      if (cur.kind.startsWith("resize_crop_")) {
        const o = cur.origRect;
        let left = o.x;
        let top = o.y;
        let right = o.x + o.w;
        let bottom = o.y + o.h;
        if (cur.kind === "resize_crop_nw" || cur.kind === "resize_crop_sw") {
          left = Math.max(0, Math.min(right - 0.05, o.x + dxNorm));
        }
        if (cur.kind === "resize_crop_ne" || cur.kind === "resize_crop_se") {
          right = Math.min(1, Math.max(left + 0.05, o.x + o.w + dxNorm));
        }
        if (cur.kind === "resize_crop_nw" || cur.kind === "resize_crop_ne") {
          top = Math.max(0, Math.min(bottom - 0.05, o.y + dyNorm));
        }
        if (cur.kind === "resize_crop_sw" || cur.kind === "resize_crop_se") {
          bottom = Math.min(1, Math.max(top + 0.05, o.y + o.h + dyNorm));
        }
        setCropRect({ x: left, y: top, w: right - left, h: bottom - top });
        const next = {
          ...cur,
          moved: true,
          dxNorm,
          dyNorm,
          stageW: rect.width,
          stageH: rect.height,
          altKey: e.altKey,
        };
        setDragState(next);
        return;
      }

      if (cur.kind === "rotate_obj" && cur.centerPx) {
        const deg = computeRotationDeltaDeg(
          cur.centerPx.x,
          cur.centerPx.y,
          cur.startX,
          cur.startY,
          e.clientX,
          e.clientY,
          e.shiftKey
        );
        const next: DragState = {
          ...cur,
          moved: true,
          stageW: rect.width,
          stageH: rect.height,
          altKey: e.altKey,
          shiftKey: e.shiftKey,
          rotateDeg: deg,
        };
        setDragState(next);
        return;
      }

      const next: DragState = {
        ...cur,
        moved: true,
        dxNorm,
        dyNorm,
        stageW: rect.width,
        stageH: rect.height,
        altKey: e.altKey,
        shiftKey: e.shiftKey,
      };
      setDragState(next);
    };

    const onWinUp = (e: MouseEvent) => {
      const cur = dragStateRef.current;
      if (!cur || cur.committing) return;
      if (!cur.moved) {
        setDragState(null);
        return;
      }

      const activeStage = pageRefs.current.get(pageIndex);
      const stageRect = activeStage?.getBoundingClientRect();
      const stageWUp = cur.stageW || stageRect?.width || 600;
      const stageHUp = cur.stageH || stageRect?.height || 800;
      const altKeyUp = e.altKey ?? cur.altKey;
      const activeMeta = doc.pages[pageIndex];
      const gridStep = computeGridSnapStepNorm(
        activeMeta?.width_pt ?? 595.28,
        activeMeta?.height_pt ?? 841.89,
        stageWUp,
        stageHUp,
        rulerUnit
      );
      const pageGuidesForUp = isFullscreen || reflowView ? [] : guides.filter((g) => g.pageIndex === pageIndex);
      const snapCtxUp: SnapContext = {
        snapToGrid: !!snapToGrid,
        gridStepNormX: gridStep.stepNormX,
        gridStepNormY: gridStep.stepNormY,
        vGuides: pageGuidesForUp.filter((g) => g.axis === "v").map((g) => g.posNorm),
        hGuides: pageGuidesForUp.filter((g) => g.axis === "h").map((g) => g.posNorm),
      };

      if (cur.kind === "rotate_obj") {
        const deg = cur.rotateDeg ?? 0;
        const targetIndices = cur.objIndices && cur.objIndices.length > 0 ? cur.objIndices : [cur.objIdx];
        if (Math.abs(deg) > 0.2 && onTransformObjectsBatch) {
          justDraggedUntilRef.current = performance.now() + 80;
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, committing: true };
          setDragState(next);
          void Promise.resolve(
            onTransformObjectsBatch(pageIndex, targetIndices, 0, 0, 1.0, 1.0, deg, false, false)
          ).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            setDragState(null);
          });
          return;
        }
        setDragState(null);
        return;
      }

      if (cur.kind === "move_obj") {
        const dragIndices = cur.objIndices && cur.objIndices.length > 0 ? cur.objIndices : [cur.objIdx];
        const nextRect = computeObjectDragResult(
          cur.origRect,
          cur.kind,
          cur.dxNorm,
          cur.dyNorm,
          stageWUp,
          stageHUp,
          altKeyUp,
          false,
          snapCtxUp,
          objects,
          dragIndices
        ).rect;
        const dxFinal = nextRect.x - cur.origRect.x;
        const dyFinal = nextRect.y - cur.origRect.y;
        if (Math.abs(dxFinal) > 0.0005 || Math.abs(dyFinal) > 0.0005) {
          justDraggedUntilRef.current = performance.now() + 80;
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, altKey: altKeyUp, committing: true };
          setDragState(next);
          const commitPromise =
            onTransformObjectsBatch && dragIndices.length > 1
              ? onTransformObjectsBatch(pageIndex, dragIndices, dxFinal, dyFinal, 1.0, 1.0, 0, false, false)
              : dragIndices.length === 1
                ? onTransformObj(pageIndex, dragIndices[0], dxFinal, dyFinal, 1.0, 1.0)
                : onTransformObjectsBatch?.(pageIndex, dragIndices, dxFinal, dyFinal, 1.0, 1.0, 0, false, false);
          void Promise.resolve(commitPromise).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            setDragState(null);
          });
          return;
        }
        setDragState(null);
        return;
      }

      if (cur.kind.startsWith("resize_obj_")) {
        const shiftHeld = e.shiftKey ?? !!cur.shiftKey;
        const dragIndices = cur.objIndices && cur.objIndices.length > 0 ? cur.objIndices : [cur.objIdx];
        const nextRect = computeObjectDragResult(
          cur.origRect,
          cur.kind,
          cur.dxNorm,
          cur.dyNorm,
          stageWUp,
          stageHUp,
          altKeyUp,
          shiftHeld,
          snapCtxUp,
          objects,
          dragIndices
        ).rect;
        const sx = Math.max(0.05, nextRect.w / Math.max(0.001, cur.origRect.w));
        const sy = Math.max(0.05, nextRect.h / Math.max(0.001, cur.origRect.h));
        const dxCenter =
          nextRect.x + nextRect.w * 0.5 - (cur.origRect.x + cur.origRect.w * 0.5);
        const dyCenter =
          nextRect.y + nextRect.h * 0.5 - (cur.origRect.y + cur.origRect.h * 0.5);
        if (
          Math.abs(sx - 1.0) > 0.001 ||
          Math.abs(sy - 1.0) > 0.001 ||
          Math.abs(dxCenter) > 0.0005 ||
          Math.abs(dyCenter) > 0.0005
        ) {
          if (cur.moved) {
            justDraggedUntilRef.current = performance.now() + 80;
          }
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, altKey: altKeyUp, shiftKey: shiftHeld, committing: true };
          setDragState(next);
          const commitPromise =
            onTransformObjectsBatch && dragIndices.length > 1
              ? onTransformObjectsBatch(pageIndex, dragIndices, dxCenter, dyCenter, sx, sy, 0, false, false)
              : onTransformObj(pageIndex, dragIndices[0], dxCenter, dyCenter, sx, sy);
          void Promise.resolve(commitPromise).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            setDragState(null);
          });
          return;
        }
        setDragState(null);
        return;
      }

      if (cur.kind === "move_annot" || cur.kind.startsWith("resize_annot_")) {
        const { rect: nextRect } = computePreviewRectWithSnap(
          cur.origRect,
          cur.kind,
          cur.dxNorm,
          cur.dyNorm,
          stageWUp,
          stageHUp,
          altKeyUp,
          snapCtxUp
        );
        const changed =
          Math.abs(nextRect.x - cur.origRect.x) > 0.0005 ||
          Math.abs(nextRect.y - cur.origRect.y) > 0.0005 ||
          Math.abs(nextRect.w - cur.origRect.w) > 0.0005 ||
          Math.abs(nextRect.h - cur.origRect.h) > 0.0005;
        if (changed && onUpdateAnnotation) {
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, altKey: altKeyUp, committing: true };
          setDragState(next);
          void Promise.resolve(
            onUpdateAnnotation(pageIndex, cur.objIdx, nextRect, null, null)
          ).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            setDragState(null);
          });
          return;
        }
        setDragState(null);
        return;
      }

      setDragState(null);
    };

    window.addEventListener("mousemove", onWinMove);
    window.addEventListener("mouseup", onWinUp);
    return () => {
      window.removeEventListener("mousemove", onWinMove);
      window.removeEventListener("mouseup", onWinUp);
    };
  }, [
    isDraggingActive,
    pageIndex,
    globalRenderRev,
    pageRevisions,
    setCropRect,
    onTransformObj,
    onTransformObjectsBatch,
    onUpdateAnnotation,
    objects,
    doc.pages,
    rulerUnit,
    snapToGrid,
    guides,
    isFullscreen,
    reflowView,
  ]);

  const showRulersActive = !!showRulers && !reflowView && !isFullscreen;
  const showGridActive = !!showGrid && !reflowView && !isFullscreen;

  const drawOverlays = useCallback(() => {
    const vp = viewportRef.current;
    const wrap = viewportWrapRef.current;
    if (!vp || !wrap) return;
    const activeStage = pageRefs.current.get(pageIndex);
    const meta = doc.pages[pageIndex] ?? doc.pages[0];
    if (!activeStage || !meta) return;

    const vpRect = vp.getBoundingClientRect();
    const wrapRect = wrap.getBoundingClientRect();
    const stRect = activeStage.getBoundingClientRect();
    const originX = stRect.left - vpRect.left;
    const originY = stRect.top - vpRect.top;
    const stageW = Math.max(1, stRect.width);
    const stageH = Math.max(1, stRect.height);

    const ptPerUnit = PT_PER_UNIT[rulerUnit];
    const pxPerUnitX = (stageW / Math.max(1, meta.width_pt)) * ptPerUnit;
    const pxPerUnitY = (stageH / Math.max(1, meta.height_pt)) * ptPerUnit;
    const stepX = chooseRulerStep(pxPerUnitX, rulerUnit);
    const stepY = chooseRulerStep(pxPerUnitY, rulerUnit);

    const dpr = Math.max(1, Math.min(3, window.devicePixelRatio || 1));
    const isDark = theme === "dark";
    const rulerBg = isDark ? "#20242e" : "#eceae4";
    const rulerPaperBg = isDark ? "#2a303f" : "#f8f7f4";
    const rulerBorder = isDark ? "#343a47" : "#d0cbc0";
    const tickCol = isDark ? "#8892a4" : "#64748b";
    const textCol = isDark ? "#cbd5e1" : "#334155";
    const accentCol = isDark ? "#eb6424" : "#d94a27";
    const rulerThickness = 22;

    if (showRulersActive && hRulerRef.current) {
      const c = hRulerRef.current;
      const w = Math.max(1, Math.round(wrapRect.width));
      const h = rulerThickness;
      const pw = Math.round(w * dpr);
      const ph = Math.round(h * dpr);
      if (c.width !== pw || c.height !== ph) {
        c.width = pw;
        c.height = ph;
        c.style.width = `${w}px`;
        c.style.height = `${h}px`;
      }
      const ctx = c.getContext("2d");
      if (ctx) {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.fillStyle = rulerBg;
        ctx.fillRect(0, 0, w, h);

        const bandL = Math.max(0, originX);
        const bandR = Math.min(w, originX + stageW);
        if (bandR > bandL) {
          ctx.fillStyle = rulerPaperBg;
          ctx.fillRect(bandL, 0, bandR - bandL, h);
        }

        const startMinor = Math.floor((0 - originX) / (stepX.minor * pxPerUnitX)) - 1;
        const endMinor = Math.ceil((w - originX) / (stepX.minor * pxPerUnitX)) + 1;
        ctx.strokeStyle = tickCol;
        ctx.fillStyle = textCol;
        ctx.lineWidth = 1;
        ctx.font = "10px system-ui, -apple-system, sans-serif";
        ctx.textBaseline = "top";
        ctx.textAlign = "left";

        ctx.beginPath();
        for (let i = startMinor; i <= endMinor; i++) {
          const val = i * stepX.minor;
          const x = originX + val * pxPerUnitX;
          if (x < -1 || x > w + 1) continue;
          const px = Math.round(x) + 0.5;
          const isMajor =
            ((i % stepX.subdivisions) + stepX.subdivisions) % stepX.subdivisions === 0;
          const isMid =
            !isMajor &&
            stepX.subdivisions >= 4 &&
            stepX.subdivisions % 2 === 0 &&
            Math.abs(
              ((i % stepX.subdivisions) + stepX.subdivisions) % stepX.subdivisions -
                stepX.subdivisions / 2
            ) === 0;
          const tickTop = isMajor ? 2 : isMid ? h - 10 : h - 6;
          ctx.moveTo(px, tickTop);
          ctx.lineTo(px, h);
        }
        ctx.stroke();

        const startMajor = Math.floor((0 - originX) / (stepX.major * pxPerUnitX)) - 1;
        const endMajor = Math.ceil((w - originX) / (stepX.major * pxPerUnitX)) + 1;
        for (let j = startMajor; j <= endMajor; j++) {
          const val = j * stepX.major;
          const x = originX + val * pxPerUnitX;
          if (x < -20 || x > w - 4) continue;
          ctx.fillText(formatRulerLabel(val, stepX.major), x + 3, 2);
        }

        ctx.strokeStyle = rulerBorder;
        ctx.beginPath();
        ctx.moveTo(0, h - 0.5);
        ctx.lineTo(w, h - 0.5);
        ctx.stroke();

        if (cursorPosRef.current) {
          const cx = Math.round(cursorPosRef.current.x) + 0.5;
          if (cx >= 0 && cx <= w) {
            ctx.strokeStyle = accentCol;
            ctx.beginPath();
            ctx.moveTo(cx, 0);
            ctx.lineTo(cx, h);
            ctx.stroke();
          }
        }
      }
    }

    if (showRulersActive && vRulerRef.current) {
      const c = vRulerRef.current;
      const w = rulerThickness;
      const h = Math.max(1, Math.round(wrapRect.height));
      const pw = Math.round(w * dpr);
      const ph = Math.round(h * dpr);
      if (c.width !== pw || c.height !== ph) {
        c.width = pw;
        c.height = ph;
        c.style.width = `${w}px`;
        c.style.height = `${h}px`;
      }
      const ctx = c.getContext("2d");
      if (ctx) {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.fillStyle = rulerBg;
        ctx.fillRect(0, 0, w, h);

        const bandT = Math.max(0, originY);
        const bandB = Math.min(h, originY + stageH);
        if (bandB > bandT) {
          ctx.fillStyle = rulerPaperBg;
          ctx.fillRect(0, bandT, w, bandB - bandT);
        }

        const startMinor = Math.floor((0 - originY) / (stepY.minor * pxPerUnitY)) - 1;
        const endMinor = Math.ceil((h - originY) / (stepY.minor * pxPerUnitY)) + 1;
        ctx.strokeStyle = tickCol;
        ctx.fillStyle = textCol;
        ctx.lineWidth = 1;
        ctx.font = "10px system-ui, -apple-system, sans-serif";
        ctx.textBaseline = "top";
        ctx.textAlign = "left";

        ctx.beginPath();
        for (let i = startMinor; i <= endMinor; i++) {
          const val = i * stepY.minor;
          const y = originY + val * pxPerUnitY;
          if (y < -1 || y > h + 1) continue;
          const py = Math.round(y) + 0.5;
          const isMajor =
            ((i % stepY.subdivisions) + stepY.subdivisions) % stepY.subdivisions === 0;
          const isMid =
            !isMajor &&
            stepY.subdivisions >= 4 &&
            stepY.subdivisions % 2 === 0 &&
            Math.abs(
              ((i % stepY.subdivisions) + stepY.subdivisions) % stepY.subdivisions -
                stepY.subdivisions / 2
            ) === 0;
          const tickLeft = isMajor ? 2 : isMid ? w - 10 : w - 6;
          ctx.moveTo(tickLeft, py);
          ctx.lineTo(w, py);
        }
        ctx.stroke();

        const startMajor = Math.floor((0 - originY) / (stepY.major * pxPerUnitY)) - 1;
        const endMajor = Math.ceil((h - originY) / (stepY.major * pxPerUnitY)) + 1;
        for (let j = startMajor; j <= endMajor; j++) {
          const val = j * stepY.major;
          const y = originY + val * pxPerUnitY;
          if (y < -20 || y > h - 4) continue;
          ctx.save();
          ctx.translate(2, y + 3);
          ctx.rotate(-Math.PI / 2);
          ctx.textAlign = "right";
          ctx.fillText(formatRulerLabel(val, stepY.major), 0, 0);
          ctx.restore();
        }

        ctx.strokeStyle = rulerBorder;
        ctx.beginPath();
        ctx.moveTo(w - 0.5, 0);
        ctx.lineTo(w - 0.5, h);
        ctx.stroke();

        if (cursorPosRef.current) {
          const cy = Math.round(cursorPosRef.current.y) + 0.5;
          if (cy >= 0 && cy <= h) {
            ctx.strokeStyle = accentCol;
            ctx.beginPath();
            ctx.moveTo(0, cy);
            ctx.lineTo(w, cy);
            ctx.stroke();
          }
        }
      }
    }

    if (showGridActive && gridCanvasRef.current) {
      const c = gridCanvasRef.current;
      const w = Math.max(1, Math.round(vp.clientWidth));
      const h = Math.max(1, Math.round(vp.clientHeight));
      const pw = Math.round(w * dpr);
      const ph = Math.round(h * dpr);
      if (c.width !== pw || c.height !== ph) {
        c.width = pw;
        c.height = ph;
        c.style.width = `${w}px`;
        c.style.height = `${h}px`;
      }
      const ctx = c.getContext("2d");
      if (ctx) {
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        ctx.clearRect(0, 0, w, h);

        const drawSubX = stepX.minor * pxPerUnitX >= 8;
        const drawSubY = stepY.minor * pxPerUnitY >= 8;

        const drawGridPass = (minorColor: string, majorColor: string) => {
          if (drawSubX || drawSubY) {
            ctx.strokeStyle = minorColor;
            ctx.lineWidth = 1;
            ctx.beginPath();
            if (drawSubX) {
              const s = Math.floor((0 - originX) / (stepX.minor * pxPerUnitX)) - 1;
              const e = Math.ceil((w - originX) / (stepX.minor * pxPerUnitX)) + 1;
              for (let i = s; i <= e; i++) {
                if (((i % stepX.subdivisions) + stepX.subdivisions) % stepX.subdivisions === 0) {
                  continue;
                }
                const px = Math.round(originX + i * stepX.minor * pxPerUnitX) + 0.5;
                if (px >= 0 && px <= w) {
                  ctx.moveTo(px, 0);
                  ctx.lineTo(px, h);
                }
              }
            }
            if (drawSubY) {
              const s = Math.floor((0 - originY) / (stepY.minor * pxPerUnitY)) - 1;
              const e = Math.ceil((h - originY) / (stepY.minor * pxPerUnitY)) + 1;
              for (let i = s; i <= e; i++) {
                if (((i % stepY.subdivisions) + stepY.subdivisions) % stepY.subdivisions === 0) {
                  continue;
                }
                const py = Math.round(originY + i * stepY.minor * pxPerUnitY) + 0.5;
                if (py >= 0 && py <= h) {
                  ctx.moveTo(0, py);
                  ctx.lineTo(w, py);
                }
              }
            }
            ctx.stroke();
          }

          ctx.strokeStyle = majorColor;
          ctx.lineWidth = 1;
          ctx.beginPath();
          {
            const s = Math.floor((0 - originX) / (stepX.major * pxPerUnitX)) - 1;
            const e = Math.ceil((w - originX) / (stepX.major * pxPerUnitX)) + 1;
            for (let j = s; j <= e; j++) {
              const px = Math.round(originX + j * stepX.major * pxPerUnitX) + 0.5;
              if (px >= 0 && px <= w) {
                ctx.moveTo(px, 0);
                ctx.lineTo(px, h);
              }
            }
          }
          {
            const s = Math.floor((0 - originY) / (stepY.major * pxPerUnitY)) - 1;
            const e = Math.ceil((h - originY) / (stepY.major * pxPerUnitY)) + 1;
            for (let j = s; j <= e; j++) {
              const py = Math.round(originY + j * stepY.major * pxPerUnitY) + 0.5;
              if (py >= 0 && py <= h) {
                ctx.moveTo(0, py);
                ctx.lineTo(w, py);
              }
            }
          }
          ctx.stroke();
        };

        // Pasteboard grid across entire viewport (softer)
        drawGridPass(
          isDark ? "rgba(148, 163, 184, 0.11)" : "rgba(100, 116, 139, 0.14)",
          isDark ? "rgba(148, 163, 184, 0.22)" : "rgba(100, 116, 139, 0.25)"
        );

        // Crisper blueprint grid inside the active PDF sheet bounds
        ctx.save();
        ctx.beginPath();
        ctx.rect(originX, originY, stageW, stageH);
        ctx.clip();
        ctx.clearRect(originX, originY, stageW, stageH);
        drawGridPass(
          isDark ? "rgba(96, 165, 250, 0.15)" : "rgba(37, 99, 235, 0.13)",
          isDark ? "rgba(96, 165, 250, 0.30)" : "rgba(37, 99, 235, 0.26)"
        );
        ctx.restore();
      }
    }
  }, [pageIndex, doc.pages, rulerUnit, theme, showRulersActive, showGridActive]);

  const scheduleDrawOverlays = useCallback(() => {
    if (!showRulersActive && !showGridActive) return;
    if (overlayRafRef.current !== null) return;
    overlayRafRef.current = requestAnimationFrame(() => {
      overlayRafRef.current = null;
      drawOverlays();
    });
  }, [showRulersActive, showGridActive, drawOverlays]);

  useLayoutEffect(() => {
    if (showRulersActive || showGridActive) {
      drawOverlays();
    }
  }, [showRulersActive, showGridActive, zoom, scrollMode, doc.doc_id, doc.revision, drawOverlays]);

  const startGuideDrag = (
    axis: "h" | "v",
    existingGuide: PageGuide | null,
    e: React.MouseEvent
  ) => {
    e.preventDefault();
    e.stopPropagation();
    const wrap = viewportWrapRef.current;
    const targetPage = existingGuide ? existingGuide.pageIndex : pageIndex;
    const st = pageRefs.current.get(targetPage);
    if (!wrap || !st) return;
    const wr = wrap.getBoundingClientRect();
    const sr = st.getBoundingClientRect();
    const initPosNorm = existingGuide
      ? existingGuide.posNorm
      : axis === "v"
        ? (e.clientX - sr.left) / Math.max(1, sr.width)
        : (e.clientY - sr.top) / Math.max(1, sr.height);
    const clientPos = axis === "v" ? e.clientX - wr.left : e.clientY - wr.top;
    const initialGuideDrag = {
      id: existingGuide ? existingGuide.id : null,
      axis,
      pageIndex: targetPage,
      posNorm: initPosNorm,
      clientPos,
      willDelete: existingGuide
        ? false
        : axis === "v"
          ? e.clientX <= wr.left + 2
          : e.clientY <= wr.top + 2,
    };
    guideDragRef.current = initialGuideDrag;
    setGuideDrag(initialGuideDrag);
  };

  useLayoutEffect(() => {
    if (!guideDrag) return;
    const onMove = (e: MouseEvent) => {
      const cur = guideDragRef.current;
      if (!cur) return;
      const wrap = viewportWrapRef.current;
      const st = pageRefs.current.get(cur.pageIndex);
      if (!wrap || !st) return;
      const wr = wrap.getBoundingClientRect();
      const sr = st.getBoundingClientRect();
      const dim = Math.max(1, cur.axis === "v" ? sr.width : sr.height);
      let posNorm =
        cur.axis === "v"
          ? (e.clientX - sr.left) / dim
          : (e.clientY - sr.top) / dim;
      posNorm = Math.max(-0.35, Math.min(1.35, posNorm));

      if (!e.altKey) {
        const edgeThresh = 5 / dim;
        for (const anchor of [0, 0.5, 1]) {
          if (Math.abs(posNorm - anchor) <= edgeThresh) {
            posNorm = anchor;
            break;
          }
        }
        if (snapToGrid) {
          const meta = doc.pages[cur.pageIndex];
          const gs = computeGridSnapStepNorm(
            meta?.width_pt ?? 595.28,
            meta?.height_pt ?? 841.89,
            sr.width,
            sr.height,
            rulerUnit
          );
          const step = cur.axis === "v" ? gs.stepNormX : gs.stepNormY;
          const gl = findNearestGridLine(posNorm, step, Math.min(6 / dim, step * 0.35));
          if (gl !== null) posNorm = gl;
        }
      }

      const willDelete =
        cur.axis === "v" ? e.clientX <= wr.left + 2 : e.clientY <= wr.top + 2;
      const clientPos =
        cur.axis === "v"
          ? sr.left + posNorm * sr.width - wr.left
          : sr.top + posNorm * sr.height - wr.top;
      const next = { ...cur, posNorm, clientPos, willDelete };
      guideDragRef.current = next;
      setGuideDrag(next);
    };

    const onUp = () => {
      const cur = guideDragRef.current;
      if (!cur) return;
      guideDragRef.current = null;
      setGuideDrag(null);
      if (cur.willDelete) {
        if (cur.id) onDeleteGuide?.(cur.id);
      } else if (cur.id) {
        onUpdateGuide?.(cur.id, cur.posNorm);
      } else {
        onAddGuide?.({ axis: cur.axis, pageIndex: cur.pageIndex, posNorm: cur.posNorm });
      }
    };

    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, [
    !!guideDrag,
    guideDrag?.id,
    guideDrag?.axis,
    guideDrag?.pageIndex,
    snapToGrid,
    rulerUnit,
    doc.pages,
    onAddGuide,
    onUpdateGuide,
    onDeleteGuide,
  ]);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
      if (overlayRafRef.current !== null) cancelAnimationFrame(overlayRafRef.current);
      if (pendingCommitRef.current) {
        window.clearTimeout(pendingCommitRef.current.timer);
      }
    };
  }, []);

  const handleScroll = () => {
    if (rafRef.current !== null) return;
    rafRef.current = requestAnimationFrame(() => {
      rafRef.current = null;
      const vp = viewportRef.current;
      if (!vp) return;

      emitViewportSlice();
      scheduleDrawOverlays();

      if (scrollMode === "single") {
        const el = pageRefs.current.get(pageIndex);
        if (el) {
          scrollAnchorRef.current = {
            page: pageIndex,
            relY: (vp.scrollTop - el.offsetTop) / Math.max(1, el.offsetHeight),
          };
        }
        return;
      }

      const vpTop = vp.scrollTop;
      const vpBottom = vpTop + vp.clientHeight;
      let bestPage = pageIndex;
      let bestOverlap = -1;
      let bestEl: HTMLDivElement | null = null;

      for (const p of doc.pages) {
        const el = pageRefs.current.get(p.index);
        if (!el) continue;
        const elTop = el.offsetTop;
        const elBottom = elTop + el.offsetHeight;
        const overlap = Math.max(0, Math.min(vpBottom, elBottom) - Math.max(vpTop, elTop));
        if (overlap > bestOverlap) {
          bestOverlap = overlap;
          bestPage = p.index;
          bestEl = el;
        }
      }

      if (bestEl) {
        scrollAnchorRef.current = {
          page: bestPage,
          relY: (vpTop - bestEl.offsetTop) / Math.max(1, bestEl.offsetHeight),
        };
      }

      if (performance.now() >= programmaticScrollUntilRef.current && bestPage !== pageIndex) {
        onPageChange(bestPage);
      }

      if (zoomRef.current > 1.85) {
        if (tileDebounceRef.current !== null) {
          window.clearTimeout(tileDebounceRef.current);
        }
        tileDebounceRef.current = window.setTimeout(() => {
          tileDebounceRef.current = null;
          setTileSeq((s) => s + 1);
        }, 140);
      }
    });
  };

  const pagesToRender =
    scrollMode === "single" ? doc.pages.filter((p) => p.index === pageIndex) : doc.pages;
  const editableTextCount = objects.filter((o) => o.obj_type === "text").length;
  const handActive = mode === "hand" || spaceHeld;
  const activeMeta = doc.pages[pageIndex] ?? doc.pages[0];
  const activeStageW = Math.round((activeMeta?.width_pt ?? 595.28) * zoom * (96 / 72));
  const activeStageH = Math.round((activeMeta?.height_pt ?? 841.89) * zoom * (96 / 72));
  const activeGridStep = computeGridSnapStepNorm(
    activeMeta?.width_pt ?? 595.28,
    activeMeta?.height_pt ?? 841.89,
    activeStageW,
    activeStageH,
    rulerUnit
  );
  const activePageGuides =
    isFullscreen || reflowView ? [] : guides.filter((g) => g.pageIndex === pageIndex);
  const activeSnapContext: SnapContext = {
    snapToGrid: !!snapToGrid,
    gridStepNormX: activeGridStep.stepNormX,
    gridStepNormY: activeGridStep.stepNormY,
    vGuides: activePageGuides.filter((g) => g.axis === "v").map((g) => g.posNorm),
    hGuides: activePageGuides.filter((g) => g.axis === "h").map((g) => g.posNorm),
  };

  const handleViewportMouseDownCapture = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button === 1 || (e.button === 0 && handActive)) {
      const vp = viewportRef.current;
      if (!vp) return;
      e.preventDefault();
      e.stopPropagation();
      panRef.current = {
        startX: e.clientX,
        startY: e.clientY,
        scrollLeft: vp.scrollLeft,
        scrollTop: vp.scrollTop,
      };
      setIsPanning(true);
    }
  };

  return (
    <div
      className={`canvas-ruler-shell ${showRulersActive ? "has-rulers" : ""}`}
      data-rulers={showRulersActive ? "on" : "off"}
      data-grid={showGridActive ? "on" : "off"}
      data-snap-grid={snapToGrid ? "on" : "off"}
    >
      {showRulersActive && (
        <>
          <button
            type="button"
            className="ruler-corner-btn"
            data-tool="ruler-unit-btn"
            title={t.rulerUnitTip}
            onClick={() => onCycleRulerUnit?.()}
            onContextMenu={(e) => {
              e.preventDefault();
              onClearPageGuides?.(pageIndex);
            }}
          >
            {rulerUnit}
          </button>
          <canvas
            ref={hRulerRef}
            className="ruler-canvas ruler-h"
            data-tool="ruler-h"
            title={t.rulerDragGuideHint}
            onMouseDown={(e) => {
              if (e.button === 0) startGuideDrag("h", null, e);
            }}
          />
          <canvas
            ref={vRulerRef}
            className="ruler-canvas ruler-v"
            data-tool="ruler-v"
            title={t.rulerDragGuideHint}
            onMouseDown={(e) => {
              if (e.button === 0) startGuideDrag("v", null, e);
            }}
          />
        </>
      )}

      <div
        ref={viewportWrapRef}
        className="canvas-viewport-wrap"
        onMouseMove={(e) => {
          if (!showRulersActive || !viewportWrapRef.current) return;
          const wr = viewportWrapRef.current.getBoundingClientRect();
          cursorPosRef.current = { x: e.clientX - wr.left, y: e.clientY - wr.top };
          scheduleDrawOverlays();
        }}
        onMouseLeave={() => {
          if (!cursorPosRef.current) return;
          cursorPosRef.current = null;
          scheduleDrawOverlays();
        }}
      >
        <div
          ref={setViewportRefs}
          className={`canvas-viewport ${scrollMode === "single" ? "single-page" : ""} ${handActive ? "hand-mode" : ""} ${isPanning ? "is-panning" : ""}`}
          onScroll={handleScroll}
          onMouseDownCapture={handleViewportMouseDownCapture}
        >
      {!reflowView && (mode === "edit_text" || mode === "split_text") && editableTextCount === 0 && (
        <div className="canvas-mode-banner">
          <span>{t.scannedPageNoTextBanner}</span>
          {onSwitchToSelect && (
            <button
              type="button"
              className="primary-btn"
              data-tool="banner-select-text"
              style={{ padding: "3px 10px", fontSize: 12 }}
              onClick={() => onSwitchToSelect()}
            >
              {t.selectTextToCopyBtn}
            </button>
          )}
        </div>
      )}
      {reflowView ? (
        <div className="reflow-reader-view">
          <div className="reflow-reader-bar">
            <strong>{t.reflowViewTitle}</strong>
            <span style={{ fontSize: 12, color: "var(--text-muted)", marginLeft: 8 }}>
              {t.pageWord} {pageIndex + 1} / {doc.page_count}
            </span>
            <div style={{ marginLeft: "auto", display: "flex", gap: 8 }}>
              {onOpenOcr && (
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => onOpenOcr()}
                >
                  {t.ocrBtn}
                </button>
              )}
              <button
                type="button"
                className="primary-btn"
                onClick={() => onExitReflow?.()}
              >
                {t.reflowExitBtn}
              </button>
            </div>
          </div>
          {paragraphs.length === 0 ? (
            <div className="reflow-para-card" style={{ color: "var(--text-muted)" }}>
              {t.reflowEmptyPage}
            </div>
          ) : (
            paragraphs.map((para) => (
              <div
                key={`reflow-${para.id}`}
                className="reflow-para-card"
                style={{
                  fontSize: `${Math.max(12, Math.round((para.font_size || 12) * zoom))}px`,
                  fontWeight: para.bold ? 700 : 400,
                  fontStyle: para.italic ? "italic" : "normal",
                  color: rgbaToHex(para.fill_rgba),
                  cursor: onReplaceParagraph ? "pointer" : "default",
                }}
                onClick={() => {
                  if (!onReplaceParagraph) return;
                  const runs = paragraphToRuns(para, fonts[0]?.family ?? "Arial");
                  const dom = runs[0];
                  setParaEditor({
                    pageIdx: pageIndex,
                    para,
                    objIndices: para.obj_indices,
                    columnWidthPt: para.column_width_pt,
                    origNormRect: para.norm_rect,
                    angleDeg: para.angle_deg ?? 0,
                    firstBaselineNorm: para.first_baseline_norm ?? null,
                    text: runsToPlainText(runs),
                    font: dom?.font_family ?? matchFontFamily(para.font_name, fonts),
                    bold: dom?.bold ?? para.bold,
                    italic: dom?.italic ?? para.italic,
                    size: dom?.font_size ?? Math.round((para.font_size || 12) * 10) / 10,
                    color: rgbaToHex(dom?.fill_rgba ?? para.fill_rgba),
                    runs,
                    align: ((para.align as "left" | "center" | "right" | "justify") || "left"),
                    lineSpacingPt: para.line_spacing_pt || (para.font_size || 12) * 1.26,
                    pushBelow: true,
                  });
                }}
              >
                {para.text}
              </div>
            ))
          )}
        </div>
      ) : (
      <div className="pages-stack">
        {pagesToRender.map((p) => {
          const pageMatches = searchHighlights.filter((m) => m.page_index === p.index);
          const isActive = p.index === pageIndex;
          const pRev = globalRenderRev * 100000 + (pageRevisions[p.index] ?? 0);
          return (
            <PageSlot
              key={scrollMode === "single" ? `${doc.doc_id}-single` : `${doc.doc_id}-${p.index}`}
              lang={lang}
              docId={doc.doc_id}
              pageRev={pRev}
              pageMeta={p}
              pageLabel={`${t.pageWord} ${p.index + 1}`}
              zoom={zoom}
              isActive={isActive}
              nearActive={isActive || (zoom <= 1.8 && Math.abs(p.index - pageIndex) <= 1)}
              reflowView={reflowView}
              viewportEl={viewportEl}
              mode={mode}
              objects={isActive ? objects : []}
              selectedObjIndex={isActive ? selectedObjIndex : null}
              selectedObjIndices={isActive ? selectedObjIndices : []}
              dragState={isActive ? dragState : null}
              cropRect={cropRect}
              pageMatches={pageMatches}
              fonts={fonts}
              textSelection={textSelection}
              textEditor={isActive && textEditor?.pageIdx === p.index ? textEditor : null}
              paraEditor={isActive && paraEditor?.pageIdx === p.index ? paraEditor : null}
              selectedParaIds={isActive ? selectedParaIds : []}
              marqueeRect={
                isActive && marqueeDraft && marqueeDraft.pageIdx === p.index
                  ? {
                      x: Math.min(marqueeDraft.startX, marqueeDraft.curX),
                      y: Math.min(marqueeDraft.startY, marqueeDraft.curY),
                      w: Math.abs(marqueeDraft.curX - marqueeDraft.startX),
                      h: Math.abs(marqueeDraft.curY - marqueeDraft.startY),
                    }
                  : null
              }
              justDraggedUntilRef={justDraggedUntilRef}
              annotTool={annotTool}
              annotColor={annotColor}
              annotStrokeWidth={annotStrokeWidth}
              pageAnnotations={isActive ? pageAnnotations : []}
              selectedAnnotIndex={isActive ? selectedAnnotIndex : null}
              annotDraft={annotDraft}
              measureTool={measureTool}
              measureScaleRatio={measureScaleRatio}
              measureUnit={measureUnit}
              calibratingScale={calibratingScale}
              calibratedMmPerPt={calibratedMmPerPt}
              pageMeasurements={measurements.filter((m) => m.pageIndex === p.index)}
              measureDraft={measureDraft}
              measureFinishLabel={t.measureFinishBtn}
              onCommitMeasureDraft={commitMeasureDraft}
              pagePendingRedactions={pendingRedactions
                .map((item, globalIdx) => ({ item, globalIdx }))
                .filter(({ item }) => item.pageIndex === p.index)}
              redactDraft={redactDraft}
              paragraphs={isActive ? paragraphs : []}
              pageSignatures={signatures
                .map((sig, globalIdx) => ({ sig, globalIdx }))
                .filter(({ sig }) => sig.page_index === p.index && !!sig.norm_rect)}
              sigClickHint={t.verifySigClickHint}
              onInspectSignature={onInspectSignature}
              copyLabel={t.copyText}
              highlightLabel={t.annotHighlight}
              underlineLabel={t.annotUnderline}
              deleteLabel={t.delete}
              fetchPageUrl={fetchPageUrl}
              fetchTileUrl={fetchTileUrl}
              tileSeq={zoom > 1.85 ? tileSeq : 0}
              onPageRendered={onPageRendered}
              registerRef={registerPageRef}
              onActivatePage={onPageChange}
              onSelectObj={onSelectObj}
              onSelectObjs={handleSelectObjs}
              onToggleParaSelect={handleToggleParaSelect}
              onClearParaSelect={handleClearParaSelect}
              onJoinSelectedParas={handleJoinSelectedParas}
              onSplitPara={handleSplitPara}
              cutTextMap={isActive ? cutTextMap : null}
              onCommitInlineText={handleCommitInlineText}
              onSplitInlinePara={handleSplitInlinePara}
              onCancelInlineText={handleCancelInlineText}
              onSelectAnnot={onSelectAnnot}
              onDeleteMeasurement={onDeleteMeasurement}
              onRemovePendingRedaction={onRemovePendingRedaction}
              setDragState={setDragState}
              setTextEditor={setTextEditor}
              setNoteEditor={setNoteEditor}
              setParaEditor={setParaEditor}
              setShapeEditor={setShapeEditor}
              onStartMarquee={handleStartMarquee}
              onStageMouseDown={handleStageMouseDown}
              onStageMouseMove={handleStageMouseMove}
              onStageMouseUp={handleStageMouseUp}
              onStageDoubleClick={handleStageDoubleClick}
              onCopySelection={handleCopySelection}
              onQuickAnnotateSelection={handleQuickAnnotateSelection}
              snapContext={isActive ? activeSnapContext : undefined}
              pageGuides={
                isFullscreen || reflowView
                  ? []
                  : guides.filter((g) => g.pageIndex === p.index)
              }
              rulerUnit={rulerUnit}
              draggingGuideId={guideDrag?.id ?? null}
              onStartMoveGuide={(g, ev) => startGuideDrag(g.axis, g, ev)}
              onDeleteGuide={onDeleteGuide}
              guideTip={t.guideDoubleClickTip}
            />
          );
        })}
      </div>
      )}
        </div>

        {showGridActive && (
          <canvas
            ref={gridCanvasRef}
            className="viewport-grid-canvas"
            data-tool="viewport-grid"
          />
        )}

        {guideDrag && (
          <>
            <div
              className={`guide-drag-ghost axis-${guideDrag.axis} ${guideDrag.willDelete ? "will-delete" : ""}`}
              style={
                guideDrag.axis === "v"
                  ? { left: `${guideDrag.clientPos}px` }
                  : { top: `${guideDrag.clientPos}px` }
              }
            />
            <div
              className={`guide-drag-badge ${guideDrag.willDelete ? "will-delete" : ""}`}
              style={
                guideDrag.axis === "v"
                  ? { left: `${Math.max(8, guideDrag.clientPos + 8)}px`, top: "10px" }
                  : { left: "10px", top: `${Math.max(8, guideDrag.clientPos + 8)}px` }
              }
            >
              {guideDrag.willDelete
                ? t.guideDeleteHint
                : `${guideDrag.axis === "v" ? "X" : "Y"}: ${formatGuideReadout(
                    guideDrag.posNorm,
                    guideDrag.axis === "v"
                      ? (doc.pages[guideDrag.pageIndex]?.width_pt ?? 595.28)
                      : (doc.pages[guideDrag.pageIndex]?.height_pt ?? 841.89),
                    rulerUnit
                  )}`}
            </div>
          </>
        )}

        {imageOcrReadingKey !== null && !reflowView && (
          <div
            className="image-ocr-status"
            data-tool="image-ocr-status"
            role="status"
            aria-live="polite"
          >
            <span className="image-ocr-spinner" aria-hidden="true" />
            <span>{t.imageOcrReading}</span>
          </div>
        )}
      </div>

      {/* Reflow Reader Mode inline edit fallback */}
      {reflowView && paraEditor && (
        <div
          style={{
            position: "fixed",
            left: "50%",
            bottom: 48,
            transform: "translateX(-50%)",
            width: "min(620px, 92vw)",
            height: 210,
            zIndex: 900,
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <InlineTextOverlay
            key={`reflow-para-${paraEditor.pageIdx}-${paraEditor.objIndices.join(",")}`}
            lang={lang}
            fonts={fonts}
            pageWidthPt={doc.pages[paraEditor.pageIdx]?.width_pt ?? 595.28}
            pageHeightPt={doc.pages[paraEditor.pageIdx]?.height_pt ?? 841.89}
            stageW={600}
            stageH={848}
            isNew={false}
            isParagraph={true}
            normRect={REFLOW_INLINE_NORM_RECT}
            columnWidthPt={paraEditor.columnWidthPt}
            angleDeg={0}
            runs={paraEditor.runs}
            align={paraEditor.align}
            lineSpacingPt={paraEditor.lineSpacingPt}
            pushBelow={paraEditor.pushBelow}
            flows={!!paraEditor.para.flows}
            onApply={handleCommitInlineText}
            onCancel={handleCancelInlineText}
          />
        </div>
      )}

      {/* Inline Shape Text Editor (double-click any shape in Edit Object mode) */}
      {shapeEditor && (
        <div
          className="floating-text-editor"
          data-tool="floating-shape-editor"
          onClick={(e) => e.stopPropagation()}
        >
          <div className="floating-row">
            <strong style={{ fontSize: 12 }}>{t.shapeTextSection}</strong>
            <select
              value={shapeEditor.spec.font_family}
              onChange={(e) =>
                setShapeEditor({
                  ...shapeEditor,
                  spec: { ...shapeEditor.spec, font_family: e.target.value },
                })
              }
            >
              {(fonts.length > 0 ? fonts : [{ family: "Arial", has_bold: true, has_italic: true }]).map(
                (f) => (
                  <option key={f.family} value={f.family}>
                    {f.family}
                  </option>
                )
              )}
            </select>
            <input
              type="number"
              className="input"
              style={{ width: 64 }}
              min={6}
              max={144}
              value={shapeEditor.spec.font_size}
              onChange={(e) =>
                setShapeEditor({
                  ...shapeEditor,
                  spec: { ...shapeEditor.spec, font_size: Number(e.target.value) || 14 },
                })
              }
            />
            <button
              type="button"
              className="icon-btn"
              style={{
                fontWeight: 700,
                borderColor: shapeEditor.spec.bold ? "var(--accent)" : undefined,
              }}
              onClick={() =>
                setShapeEditor({
                  ...shapeEditor,
                  spec: { ...shapeEditor.spec, bold: !shapeEditor.spec.bold },
                })
              }
            >
              B
            </button>
            <button
              type="button"
              className="icon-btn"
              style={{
                fontStyle: "italic",
                borderColor: shapeEditor.spec.italic ? "var(--accent)" : undefined,
              }}
              onClick={() =>
                setShapeEditor({
                  ...shapeEditor,
                  spec: { ...shapeEditor.spec, italic: !shapeEditor.spec.italic },
                })
              }
            >
              I
            </button>
            <input
              type="color"
              value={rgbaToHex(shapeEditor.spec.color_rgba)}
              onChange={(e) =>
                setShapeEditor({
                  ...shapeEditor,
                  spec: { ...shapeEditor.spec, color_rgba: hexToRgba(e.target.value) },
                })
              }
            />
          </div>

          <div className="floating-row" style={{ gap: 8 }}>
            <div className="align-seg-group" style={{ flex: 1 }}>
              <button
                type="button"
                className={`align-seg-btn ${shapeEditor.spec.h_align === "left" ? "active" : ""}`}
                onClick={() =>
                  setShapeEditor({
                    ...shapeEditor,
                    spec: { ...shapeEditor.spec, h_align: "left" },
                  })
                }
              >
                <AlignLeft size={12} />
                <span>{t.alignLeft}</span>
              </button>
              <button
                type="button"
                className={`align-seg-btn ${shapeEditor.spec.h_align === "center" ? "active" : ""}`}
                onClick={() =>
                  setShapeEditor({
                    ...shapeEditor,
                    spec: { ...shapeEditor.spec, h_align: "center" },
                  })
                }
              >
                <AlignCenter size={12} />
                <span>{t.alignCenter}</span>
              </button>
              <button
                type="button"
                className={`align-seg-btn ${shapeEditor.spec.h_align === "right" ? "active" : ""}`}
                onClick={() =>
                  setShapeEditor({
                    ...shapeEditor,
                    spec: { ...shapeEditor.spec, h_align: "right" },
                  })
                }
              >
                <AlignRight size={12} />
                <span>{t.alignRight}</span>
              </button>
            </div>

            <div className="align-seg-group" style={{ flex: 1 }}>
              <button
                type="button"
                className={`align-seg-btn ${shapeEditor.spec.v_align === "top" ? "active" : ""}`}
                onClick={() =>
                  setShapeEditor({
                    ...shapeEditor,
                    spec: { ...shapeEditor.spec, v_align: "top" },
                  })
                }
              >
                <ArrowUpToLine size={12} />
                <span>{t.alignTop}</span>
              </button>
              <button
                type="button"
                className={`align-seg-btn ${shapeEditor.spec.v_align === "middle" ? "active" : ""}`}
                onClick={() =>
                  setShapeEditor({
                    ...shapeEditor,
                    spec: { ...shapeEditor.spec, v_align: "middle" },
                  })
                }
              >
                <FoldVertical size={12} />
                <span>{t.alignMiddle}</span>
              </button>
              <button
                type="button"
                className={`align-seg-btn ${shapeEditor.spec.v_align === "bottom" ? "active" : ""}`}
                onClick={() =>
                  setShapeEditor({
                    ...shapeEditor,
                    spec: { ...shapeEditor.spec, v_align: "bottom" },
                  })
                }
              >
                <ArrowDownToLine size={12} />
                <span>{t.alignBottom}</span>
              </button>
            </div>
          </div>

          <textarea
            rows={3}
            value={shapeEditor.spec.text}
            placeholder={t.shapeTextPlaceholder}
            onChange={(e) =>
              setShapeEditor({
                ...shapeEditor,
                spec: { ...shapeEditor.spec, text: e.target.value },
              })
            }
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                setShapeEditor(null);
              } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                void onSetShapeText?.(shapeEditor.pageIdx, shapeEditor.objIdx, shapeEditor.spec);
                setShapeEditor(null);
              }
            }}
            autoFocus
          />

          <div className="floating-row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="secondary-btn" onClick={() => setShapeEditor(null)}>
              {t.cancel}
            </button>
            <button
              type="button"
              className="primary-btn"
              onClick={() => {
                void onSetShapeText?.(shapeEditor.pageIdx, shapeEditor.objIdx, shapeEditor.spec);
                setShapeEditor(null);
              }}
            >
              {t.apply}
            </button>
          </div>
        </div>
      )}

      {/* Inline Sticky Note Popover */}
      {noteEditor && (
        <div className="floating-text-editor" onClick={(e) => e.stopPropagation()}>
          <div className="floating-row">
            <strong style={{ fontSize: 12 }}>{t.annotNote}</strong>
          </div>
          <textarea
            rows={2}
            value={noteEditor.text}
            placeholder={t.annotNotePrompt}
            onChange={(e) => setNoteEditor({ ...noteEditor, text: e.target.value })}
            autoFocus
          />
          <div className="floating-row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="secondary-btn" onClick={() => setNoteEditor(null)}>
              {t.cancel}
            </button>
            <button
              type="button"
              className="primary-btn"
              onClick={() => {
                if (noteEditor.annotIdx !== undefined) {
                  onUpdateAnnotation?.(
                    noteEditor.pageIdx,
                    noteEditor.annotIdx,
                    null,
                    null,
                    noteEditor.text.trim()
                  );
                } else if (noteEditor.text.trim() && onAddAnnotation) {
                  onAddAnnotation(noteEditor.pageIdx, {
                    kind: "note",
                    x: noteEditor.nx,
                    y: noteEditor.ny,
                    contents: noteEditor.text.trim(),
                    color_rgba: annotRgba(annotColor, 255),
                  });
                }
                setNoteEditor(null);
              }}
            >
              {t.apply}
            </button>
          </div>
        </div>
      )}

      {/* Inline CAD Scale Calibration Popover */}
      {calibEditor && (
        <div className="floating-text-editor" onClick={(e) => e.stopPropagation()}>
          <div className="floating-row">
            <strong style={{ fontSize: 12 }}>{t.measureRealDistTitle}</strong>
          </div>
          <label className="field-label">{t.measureRealDistLabel}</label>
          <input
            type="number"
            className="input"
            min={1}
            step={10}
            value={calibEditor.realMm}
            onChange={(e) => setCalibEditor({ ...calibEditor, realMm: e.target.value })}
            autoFocus
          />
          <div className="floating-row" style={{ justifyContent: "flex-end" }}>
            <button
              type="button"
              className="secondary-btn"
              onClick={() => {
                setCalibEditor(null);
                onCancelCalibrate?.();
              }}
            >
              {t.cancel}
            </button>
            <button
              type="button"
              className="primary-btn"
              onClick={() => {
                const mm = Number(calibEditor.realMm);
                if (Number.isFinite(mm) && mm > 0) {
                  onFinishCalibrate?.(calibEditor.distPt, mm);
                }
                setCalibEditor(null);
              }}
            >
              {t.apply}
            </button>
          </div>
        </div>
      )}
    </div>
  );
});
