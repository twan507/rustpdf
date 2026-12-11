import React, { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  ArrowDownToLine,
  ArrowUpToLine,
  Copy,
  FoldVertical,
  Highlighter,
  Underline,
  X,
} from "lucide-react";
import { pdfApi } from "../api/pdfApi";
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
  PageObjectInfo,
  PageTextMap,
  ParagraphInfo,
  PdfSignatureStatus,
  ReplaceParagraphReq,
  ScrollMode,
  SearchMatch,
  ShapeTextSpec,
  ViewportTracker,
} from "../types";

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
  onSelectObj: (idx: number | null) => void;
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
  reflowView?: boolean;
  onExitReflow?: () => void;
  onOpenOcr?: () => void;
  signatures?: PdfSignatureStatus[];
  onInspectSignature?: (sig: PdfSignatureStatus, idx: number) => void;
}

type DragKind =
  | "move_obj"
  | "resize_obj_nw"
  | "resize_obj_ne"
  | "resize_obj_sw"
  | "resize_obj_se"
  | "move_annot"
  | "resize_annot_nw"
  | "resize_annot_ne"
  | "resize_annot_sw"
  | "resize_annot_se"
  | "move_crop"
  | "resize_crop_nw"
  | "resize_crop_ne"
  | "resize_crop_sw"
  | "resize_crop_se";

interface DragState {
  kind: DragKind;
  objIdx: number;
  startX: number;
  startY: number;
  dxNorm: number;
  dyNorm: number;
  moved: boolean;
  committing: boolean;
  origRect: NormRect;
}

interface TextEditorState {
  pageIdx: number;
  isNew: boolean;
  objIdx: number;
  nx: number;
  ny: number;
  text: string;
  font: string;
  bold: boolean;
  italic: boolean;
  size: number;
  color: string;
}

interface ParagraphEditorState {
  pageIdx: number;
  objIndices: number[];
  columnWidthPt: number;
  origNormRect: NormRect;
  text: string;
  font: string;
  bold: boolean;
  italic: boolean;
  size: number;
  color: string;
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

function computePreviewRect(orig: NormRect, kind: DragKind, dx: number, dy: number): NormRect {
  if (kind === "move_obj") {
    return { x: orig.x + dx, y: orig.y + dy, w: orig.w, h: orig.h };
  }
  if (kind === "move_annot") {
    return {
      x: Math.max(0, Math.min(1 - orig.w, orig.x + dx)),
      y: Math.max(0, Math.min(1 - orig.h, orig.y + dy)),
      w: orig.w,
      h: orig.h,
    };
  }
  const minDim = 0.015;
  let left = orig.x;
  let top = orig.y;
  let right = orig.x + orig.w;
  let bottom = orig.y + orig.h;

  if (
    kind === "resize_obj_nw" ||
    kind === "resize_obj_sw" ||
    kind === "resize_annot_nw" ||
    kind === "resize_annot_sw"
  ) {
    left = Math.max(0, Math.min(right - minDim, orig.x + dx));
  }
  if (
    kind === "resize_obj_ne" ||
    kind === "resize_obj_se" ||
    kind === "resize_annot_ne" ||
    kind === "resize_annot_se"
  ) {
    right = Math.min(1, Math.max(left + minDim, orig.x + orig.w + dx));
  }
  if (
    kind === "resize_obj_nw" ||
    kind === "resize_obj_ne" ||
    kind === "resize_annot_nw" ||
    kind === "resize_annot_ne"
  ) {
    top = Math.max(0, Math.min(bottom - minDim, orig.y + dy));
  }
  if (
    kind === "resize_obj_sw" ||
    kind === "resize_obj_se" ||
    kind === "resize_annot_sw" ||
    kind === "resize_annot_se"
  ) {
    bottom = Math.min(1, Math.max(top + minDim, orig.y + orig.h + dy));
  }
  return { x: left, y: top, w: right - left, h: bottom - top };
}

interface TextSelectionState {
  pageIdx: number;
  startIdx: number;
  endIdx: number;
  rects: NormRect[];
  text: string;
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

function findNearestCharIndex(tm: PageTextMap, nx: number, ny: number): number {
  const len = tm.rects.length;
  if (len === 0) return -1;
  let bestIdx = 0;
  let bestDist = Infinity;
  for (let i = 0; i < len; i++) {
    const [rx, ry, rw, rh] = tm.rects[i];
    const cx = rx + rw * 0.5;
    const cy = ry + rh * 0.5;
    const dx = cx - nx;
    const dy = (cy - ny) * 2.2;
    const d = dx * dx + dy * dy;
    if (d < bestDist) {
      bestDist = d;
      bestIdx = i;
    }
  }
  return bestIdx;
}

function buildTextSelection(
  tm: PageTextMap,
  a: number,
  b: number
): { rects: NormRect[]; text: string } {
  const codePoints = Array.from(tm.text);
  const len = Math.min(codePoints.length, tm.rects.length);
  if (len === 0 || a < 0 || b < 0) return { rects: [], text: "" };
  const lo = Math.max(0, Math.min(a, b));
  const hi = Math.min(len - 1, Math.max(a, b));

  const rects: NormRect[] = [];
  let text = "";
  let curLine: NormRect | null = null;
  let prevBox: { x: number; y: number; w: number; h: number } | null = null;

  for (let i = lo; i <= hi; i++) {
    const ch = codePoints[i] ?? "";
    const [cx, cy, cw, chh] = tm.rects[i];
    const hasBox = cw > 0.0005 && chh > 0.0005;
    if (prevBox && hasBox && prevBox.h > 0.0005) {
      const sameLine = Math.abs(cy - prevBox.y) < Math.max(chh, prevBox.h, 0.008) * 0.7;
      if (!sameLine && !text.endsWith("\n")) {
        text += "\n";
      } else if (
        sameLine &&
        cx - (prevBox.x + prevBox.w) > Math.max(prevBox.w, 0.004) * 0.45 &&
        !/\s$/.test(text) &&
        !/^\s/.test(ch)
      ) {
        text += " ";
      }
    }
    text += ch;
    if (hasBox) {
      if (!curLine) {
        curLine = { x: cx, y: cy, w: cw, h: chh };
      } else {
        const sameLine = Math.abs(cy - curLine.y) < Math.max(chh, curLine.h, 0.008) * 0.7;
        const closeX = cx <= curLine.x + curLine.w + 0.025 && cx >= curLine.x - 0.01;
        if (sameLine && closeX) {
          const left = Math.min(curLine.x, cx);
          const top = Math.min(curLine.y, cy);
          const right = Math.max(curLine.x + curLine.w, cx + cw);
          const bottom = Math.max(curLine.y + curLine.h, cy + chh);
          curLine = { x: left, y: top, w: right - left, h: bottom - top };
        } else {
          rects.push(curLine);
          curLine = { x: cx, y: cy, w: cw, h: chh };
        }
      }
      prevBox = { x: cx, y: cy, w: cw, h: chh };
    }
  }
  if (curLine) rects.push(curLine);
  return { rects, text: text.trim() };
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
  docId: string;
  pageRev: number;
  pageMeta: PageDimensionInfo;
  pageLabel: string;
  zoom: number;
  isActive: boolean;
  nearActive: boolean;
  viewportEl: HTMLDivElement | null;
  mode: InteractionMode;
  objects: PageObjectInfo[];
  selectedObjIndex: number | null;
  dragState: DragState | null;
  cropRect: NormRect;
  pageMatches: SearchMatch[];
  fonts: FontFamilyInfo[];
  textSelection: TextSelectionState | null;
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
  onSelectAnnot?: (idx: number | null) => void;
  onDeleteMeasurement?: (id: string) => void;
  onRemovePendingRedaction?: (index: number) => void;
  setDragState: (d: DragState | null) => void;
  setTextEditor: (ed: TextEditorState | null) => void;
  setNoteEditor: (ed: NoteEditorState | null) => void;
  setParaEditor: (ed: ParagraphEditorState | null) => void;
  setShapeEditor: (ed: ShapeEditorState | null) => void;
  onStageMouseDown: (pageIdx: number, nx: number, ny: number, e: React.MouseEvent<HTMLDivElement>) => void;
  onStageMouseMove: (pageIdx: number, nx: number, ny: number) => void;
  onStageMouseUp: (pageIdx: number, nx: number, ny: number) => void;
  onStageDoubleClick: (pageIdx: number, nx: number, ny: number) => void;
  onCopySelection: () => void;
  onQuickAnnotateSelection: (kind: "highlight" | "underline") => void;
}

const PageSlot: React.FC<PageSlotProps> = memo(
  ({
    docId,
    pageRev,
    pageMeta,
    pageLabel,
    zoom,
    isActive,
    nearActive,
    viewportEl,
    mode,
    objects,
    selectedObjIndex,
    dragState,
    cropRect,
    pageMatches,
    fonts,
    textSelection,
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
    onSelectAnnot,
    onDeleteMeasurement,
    onRemovePendingRedaction,
    setDragState,
    setTextEditor,
    setNoteEditor,
    setParaEditor,
    setShapeEditor,
    onStageMouseDown,
    onStageMouseMove,
    onStageMouseUp,
    onStageDoubleClick,
    onCopySelection,
    onQuickAnnotateSelection,
  }) => {
    const localRef = useRef<HTMLDivElement | null>(null);
    const prevZoomSlotRef = useRef<number>(zoom);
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

    const getRelCoords = (e: React.MouseEvent<HTMLDivElement>): [number, number] => {
      const el = localRef.current;
      if (!el) return [0, 0];
      const rect = el.getBoundingClientRect();
      const nx = Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
      const ny = Math.max(0, Math.min(1, (e.clientY - rect.top) / Math.max(1, rect.height)));
      return [nx, ny];
    };

    const handleStageClick = (e: React.MouseEvent<HTMLDivElement>) => {
      if (e.target !== localRef.current) return;
      if (!isActive) {
        onActivatePage(pageMeta.index);
      }
      onSelectObj(null);
      onSelectAnnot?.(null);
      if (mode === "add_text" && localRef.current) {
        const [nx, ny] = getRelCoords(e);
        setTextEditor({
          pageIdx: pageMeta.index,
          isNew: true,
          objIdx: -1,
          nx: Math.max(0.01, Math.min(0.95, nx)),
          ny: Math.max(0.01, Math.min(0.95, ny)),
          text: "",
          font: fonts[0]?.family ?? "Arial",
          bold: false,
          italic: false,
          size: 14,
          color: "#1b1f27",
        });
      } else {
        setTextEditor(null);
        setParaEditor(null);
      }
    };

    const stageCursor =
      mode === "hand"
        ? "grab"
        : mode === "add_text"
          ? "text"
          : mode === "view"
            ? "text"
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
          const [nx, ny] = getRelCoords(e);
          onStageMouseDown(pageMeta.index, nx, ny, e);
        }}
        onMouseMove={(e) => {
          const [nx, ny] = getRelCoords(e);
          onStageMouseMove(pageMeta.index, nx, ny);
        }}
        onMouseUp={(e) => {
          const [nx, ny] = getRelCoords(e);
          onStageMouseUp(pageMeta.index, nx, ny);
        }}
        onDoubleClick={(e) => {
          const [nx, ny] = getRelCoords(e);
          onStageDoubleClick(pageMeta.index, nx, ny);
        }}
      >
        {imgUrl ? (
          <img
            src={imgUrl}
            alt=""
            decoding="async"
            style={{ width: stageW, height: stageH }}
          />
        ) : (
          <div className="page-placeholder">{pageLabel}</div>
        )}

        {hiTile && (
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
                ? computePreviewRect(
                    dragState.origRect,
                    dragState.kind,
                    dragState.dxNorm,
                    dragState.dyNorm
                  )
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
                    {(["nw", "ne", "sw", "se"] as const).map((corner) => (
                      <div
                        key={corner}
                        className={`obj-handle ${corner}`}
                        onMouseDown={(e) => {
                          e.stopPropagation();
                          setDragState({
                            kind: `resize_annot_${corner}`,
                            objIdx: a.index,
                            startX: e.clientX,
                            startY: e.clientY,
                            dxNorm: 0,
                            dyNorm: 0,
                            moved: true,
                            committing: false,
                            origRect: a.norm_rect,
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
          paragraphs.map((para) => (
            <div
              key={`para-${para.id}`}
              className="para-box"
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
                setParaEditor({
                  pageIdx: pageMeta.index,
                  objIndices: para.obj_indices,
                  columnWidthPt: para.column_width_pt,
                  origNormRect: para.norm_rect,
                  text: para.text,
                  font: matchFontFamily(para.font_name, fonts),
                  bold: para.bold,
                  italic: para.italic,
                  size: Math.round((para.font_size || 12) * 10) / 10,
                  color: rgbaToHex(para.fill_rgba),
                  pushBelow: true,
                });
              }}
            />
          ))}

        {/* Coherent Line & Paragraph Text Overlays in Edit Text & Edit All modes */}
        {isActive &&
          (mode === "edit_text" || mode === "edit_all") &&
          paragraphs.length > 0 &&
          objects.some((o) => o.obj_type === "text") &&
          paragraphs.map((para) => (
            <div
              key={`edit-para-${para.id}`}
              className="obj-box type-text mode-edit-text"
              style={{
                left: `${para.norm_rect.x * 100}%`,
                top: `${para.norm_rect.y * 100}%`,
                width: `${Math.max(0.015, para.norm_rect.w) * 100}%`,
                height: `${Math.max(0.012, para.norm_rect.h) * 100}%`,
                zIndex: Math.max(400, 620 - Math.round(para.norm_rect.w * para.norm_rect.h * 200)),
              }}
              title={para.text}
              onMouseDown={(e) => e.stopPropagation()}
              onClick={(e) => {
                e.stopPropagation();
                onSelectObj(null);
                if (para.obj_indices.length === 1) {
                  const singleObj = objects.find((o) => o.index === para.obj_indices[0]);
                  if (singleObj) {
                    setTextEditor({
                      pageIdx: pageMeta.index,
                      isNew: false,
                      objIdx: singleObj.index,
                      nx: singleObj.norm_rect.x,
                      ny: singleObj.norm_rect.y,
                      text: singleObj.text ?? para.text,
                      font: matchFontFamily(singleObj.font_name ?? para.font_name, fonts),
                      bold:
                        (singleObj.font_name ?? "").toLowerCase().includes("bold") || para.bold,
                      italic:
                        (singleObj.font_name ?? "").toLowerCase().includes("italic") ||
                        para.italic,
                      size: Math.round((singleObj.font_size ?? para.font_size ?? 12) * 10) / 10,
                      color: rgbaToHex(singleObj.fill_rgba ?? para.fill_rgba),
                    });
                    return;
                  }
                }
                setParaEditor({
                  pageIdx: pageMeta.index,
                  objIndices: para.obj_indices,
                  columnWidthPt: para.column_width_pt,
                  origNormRect: para.norm_rect,
                  text: para.text,
                  font: matchFontFamily(para.font_name, fonts),
                  bold: para.bold,
                  italic: para.italic,
                  size: Math.round((para.font_size || 12) * 10) / 10,
                  color: rgbaToHex(para.fill_rgba),
                  pushBelow: para.line_count > 1,
                });
              }}
            />
          ))}

        {/* Real PDF Object & Fallback Text Overlays (Edit Text, Edit Objects, Edit All) */}
        {isActive &&
          (mode === "edit_object" ||
            mode === "edit_all" ||
            (mode === "edit_text" && paragraphs.length === 0)) &&
          objects
            .filter((o) => {
              if (mode === "edit_text") return o.obj_type === "text";
              if (mode === "edit_object") return o.obj_type !== "text";
              // edit_all: show all non-text objects + fallback text objects when paragraphs unavailable
              return paragraphs.length > 0 ? o.obj_type !== "text" : true;
            })
            .map((obj) => {
              const isTextObj = obj.obj_type === "text";
              const canEditObj = mode === "edit_object" || mode === "edit_all";
              const canEditTxt = mode === "edit_text" || mode === "edit_all";
              const isSel = !isTextObj && selectedObjIndex === obj.index;
              const isDraggingThis = !isTextObj && dragState?.objIdx === obj.index;
              const liveRect =
                isDraggingThis && dragState
                  ? computePreviewRect(
                      dragState.origRect,
                      dragState.kind,
                      dragState.dxNorm,
                      dragState.dyNorm
                    )
                  : obj.norm_rect;

              const zIdx = isSel
                ? 700
                : isTextObj
                  ? Math.max(400, 620 - Math.round(obj.norm_rect.w * obj.norm_rect.h * 200))
                  : Math.max(1, 350 - Math.round(obj.norm_rect.w * obj.norm_rect.h * 300));

              return (
                <div
                  key={obj.index}
                  className={`obj-box type-${obj.obj_type} ${
                    isTextObj ? "mode-edit-text" : "mode-edit-object"
                  } ${isSel ? "selected" : ""} ${isDraggingThis ? "is-dragging" : ""}`}
                  style={{
                    left: `${liveRect.x * 100}%`,
                    top: `${liveRect.y * 100}%`,
                    width: `${Math.max(0.01, liveRect.w) * 100}%`,
                    height: `${Math.max(0.01, liveRect.h) * 100}%`,
                    zIndex: zIdx,
                  }}
                  title={
                    isTextObj
                      ? obj.text ?? "Text"
                      : `${obj.obj_type} #${obj.index}`
                  }
                  onMouseDown={(e) => {
                    e.stopPropagation();
                    if (canEditObj && !isTextObj) {
                      setTextEditor(null);
                      setParaEditor(null);
                      onSelectObj(obj.index);
                      setDragState({
                        kind: "move_obj",
                        objIdx: obj.index,
                        startX: e.clientX,
                        startY: e.clientY,
                        dxNorm: 0,
                        dyNorm: 0,
                        moved: false,
                        committing: false,
                        origRect: obj.norm_rect,
                      });
                    }
                  }}
                  onClick={(e) => {
                    e.stopPropagation();
                    if (canEditTxt && isTextObj) {
                      onSelectObj(null);
                      setTextEditor({
                        pageIdx: pageMeta.index,
                        isNew: false,
                        objIdx: obj.index,
                        nx: obj.norm_rect.x,
                        ny: obj.norm_rect.y,
                        text: obj.text ?? "",
                        font: matchFontFamily(obj.font_name, fonts),
                        bold: (obj.font_name ?? "").toLowerCase().includes("bold"),
                        italic: (obj.font_name ?? "").toLowerCase().includes("italic"),
                        size: Math.round((obj.font_size ?? 12) * 10) / 10,
                        color: rgbaToHex(obj.fill_rgba),
                      });
                    }
                  }}
                  onDoubleClick={(e) => {
                    if (canEditObj && obj.obj_type === "path") {
                      e.stopPropagation();
                      onSelectObj(obj.index);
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
                  {isSel && canEditObj && !isTextObj && (
                    <>
                      {(["nw", "ne", "sw", "se"] as const).map((corner) => (
                        <div
                          key={corner}
                          className={`obj-handle ${corner}`}
                          onMouseDown={(e) => {
                            e.stopPropagation();
                            setDragState({
                              kind: `resize_obj_${corner}`,
                              objIdx: obj.index,
                              startX: e.clientX,
                              startY: e.clientY,
                              dxNorm: 0,
                              dyNorm: 0,
                              moved: true,
                              committing: false,
                              origRect: obj.norm_rect,
                            });
                          }}
                        />
                      ))}
                    </>
                  )}
                </div>
              );
            })}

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
                    });
                  }}
                />
              ))}
            </div>
          </div>
        )}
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
  onSelectObj,
  searchHighlights,
  fonts,
  cropRect,
  setCropRect,
  onTransformObj,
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
  reflowView = false,
  onExitReflow,
  onOpenOcr,
  signatures = [],
  onInspectSignature,
}) => {
  const t = strings[lang];
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const [viewportEl, setViewportEl] = useState<HTMLDivElement | null>(null);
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

  const [dragState, setDragState] = useState<DragState | null>(null);
  const dragStateRef = useRef<DragState | null>(null);
  dragStateRef.current = dragState;
  const pendingCommitRef = useRef<{ pageIdx: number; targetRev: number; timer: number } | null>(
    null
  );
  const [textEditor, setTextEditor] = useState<TextEditorState | null>(null);
  const [paraEditor, setParaEditor] = useState<ParagraphEditorState | null>(null);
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
  const [spaceHeld, setSpaceHeld] = useState(false);
  const [isPanning, setIsPanning] = useState(false);
  const panRef = useRef<{
    startX: number;
    startY: number;
    scrollLeft: number;
    scrollTop: number;
  } | null>(null);

  // Clear temporary drafts when switching documents or modes
  useEffect(() => {
    setTextSelection(null);
    setTextEditor(null);
    setParaEditor(null);
    setShapeEditor(null);
    setAnnotDraft(null);
    setMeasureDraft(null);
    setRedactDraft(null);
    setNoteEditor(null);
    setCalibEditor(null);
  }, [doc.doc_id, mode]);

  // Hold Spacebar for temporary Hand pan mode
  useEffect(() => {
    const onSpaceDown = (e: KeyboardEvent) => {
      if (e.code !== "Space" || e.repeat) return;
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
          if (oldest) textMapCacheRef.current.delete(oldest);
        }
        return tm;
      } catch {
        return null;
      }
    },
    [doc.doc_id, globalRenderRev, pageRevisions]
  );

  // Preload current page text map in view / text-markup modes so first drag selects immediately
  useEffect(() => {
    if (
      mode === "view" ||
      (mode === "annotate" && (annotTool === "highlight" || annotTool === "underline"))
    ) {
      void ensureTextMap(pageIndex);
    }
  }, [mode, annotTool, pageIndex, ensureTextMap]);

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

  // Keyboard shortcuts: Ctrl+C copy, Enter commit CAD polygon, Backspace undo vertex, Escape cancel
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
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
          navigator.clipboard?.writeText(textSelection.text).catch(() => {});
          onCopyText?.(textSelection.text);
        }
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
        } else if (textSelection) {
          setTextSelection(null);
        }
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [
    mode,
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
    navigator.clipboard?.writeText(textSelection.text).catch(() => {});
    onCopyText?.(textSelection.text);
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
        setTextSelection(null);
        onSelectAnnot?.(null);
        selDragRef.current = { pageIdx: pIdx, startNx: nx, startNy: ny, active: true };
        void ensureTextMap(pIdx);
        return;
      }

      if (mode === "redact") {
        e.stopPropagation();
        setRedactDraft({ pageIdx: pIdx, startX: nx, startY: ny, curX: nx, curY: ny });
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
      ensureTextMap,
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
    ]
  );

  const handleStageMouseMove = useCallback(
    (pIdx: number, nx: number, ny: number) => {
      if (mode === "redact" && redactDraft && redactDraft.pageIdx === pIdx) {
        setRedactDraft((prev) => (prev ? { ...prev, curX: nx, curY: ny } : null));
        return;
      }

      if (mode === "view" && selDragRef.current?.active && selDragRef.current.pageIdx === pIdx) {
        const drag = selDragRef.current;
        if (Math.hypot(nx - drag.startNx, ny - drag.startNy) < 0.005) return;
        const pRev = globalRenderRev * 100000 + (pageRevisions[pIdx] ?? 0);
        const tm = textMapCacheRef.current.get(`${doc.doc_id}:${pRev}:${pIdx}`);
        if (!tm || tm.rects.length === 0) return;
        const i1 = findNearestCharIndex(tm, drag.startNx, drag.startNy);
        const i2 = findNearestCharIndex(tm, nx, ny);
        if (i1 >= 0 && i2 >= 0) {
          const { rects, text } = buildTextSelection(tm, i1, i2);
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
    [mode, globalRenderRev, pageRevisions, doc.doc_id, annotDraft, measureDraft, redactDraft]
  );

  const handleStageMouseUp = useCallback(
    async (pIdx: number, nx: number, ny: number) => {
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
          const tm = await ensureTextMap(pIdx);
          if (tm && tm.rects.length > 0) {
            const i1 = findNearestCharIndex(tm, drag.startNx, drag.startNy);
            const i2 = findNearestCharIndex(tm, nx, ny);
            if (i1 >= 0 && i2 >= 0) {
              const { rects, text } = buildTextSelection(tm, i1, i2);
              setTextSelection({ pageIdx: pIdx, startIdx: i1, endIdx: i2, rects, text });
            }
          }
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
          const tm = await ensureTextMap(pIdx);
          if (tm && tm.rects.length > 0) {
            const i1 = findNearestCharIndex(tm, draft.startX, draft.startY);
            const i2 = findNearestCharIndex(tm, nx, ny);
            if (i1 >= 0 && i2 >= 0) {
              rects = buildTextSelection(tm, i1, i2).rects;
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
    [mode, annotDraft, redactDraft, onAddPendingRedaction, onAddAnnotation, ensureTextMap, annotColor, annotStrokeWidth]
  );

  const handleStageDoubleClick = useCallback(
    async (pIdx: number, nx: number, ny: number) => {
      if (mode === "view") {
        const tm = await ensureTextMap(pIdx);
        if (!tm || tm.rects.length === 0) return;
        const codePoints = Array.from(tm.text);
        const len = Math.min(codePoints.length, tm.rects.length);
        const idx = findNearestCharIndex(tm, nx, ny);
        if (idx < 0 || idx >= len || !/\S/.test(codePoints[idx])) return;
        let lo = idx;
        let hi = idx;
        while (lo > 0 && /\S/.test(codePoints[lo - 1])) lo--;
        while (hi < len - 1 && /\S/.test(codePoints[hi + 1])) hi++;
        const { rects, text } = buildTextSelection(tm, lo, hi);
        setTextSelection({ pageIdx: pIdx, startIdx: lo, endIdx: hi, rects, text });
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
    [mode, ensureTextMap, calibratingScale, measureTool, measureDraft, commitMeasureDraft]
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

      setDragState((cur) => {
        if (!cur || cur.committing) return cur;
        const pxDist = Math.hypot(e.clientX - cur.startX, e.clientY - cur.startY);
        if (!cur.moved && pxDist < 3) return cur;

        const dxNorm = (e.clientX - cur.startX) / Math.max(1, rect.width);
        const dyNorm = (e.clientY - cur.startY) / Math.max(1, rect.height);

        if (cur.kind === "move_crop") {
          const nx = Math.max(0, Math.min(1 - cur.origRect.w, cur.origRect.x + dxNorm));
          const ny = Math.max(0, Math.min(1 - cur.origRect.h, cur.origRect.y + dyNorm));
          setCropRect({ ...cur.origRect, x: nx, y: ny });
          const next = { ...cur, moved: true, dxNorm, dyNorm };
          dragStateRef.current = next;
          return next;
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
          const next = { ...cur, moved: true, dxNorm, dyNorm };
          dragStateRef.current = next;
          return next;
        }

        const next = { ...cur, moved: true, dxNorm, dyNorm };
        dragStateRef.current = next;
        return next;
      });
    };

    const onWinUp = () => {
      const cur = dragStateRef.current;
      if (!cur || cur.committing) return;
      if (!cur.moved) {
        dragStateRef.current = null;
        setDragState(null);
        return;
      }

      if (cur.kind === "move_obj") {
        if (Math.abs(cur.dxNorm) > 0.002 || Math.abs(cur.dyNorm) > 0.002) {
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            dragStateRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, committing: true };
          dragStateRef.current = next;
          setDragState(next);
          void Promise.resolve(
            onTransformObj(pageIndex, cur.objIdx, cur.dxNorm, cur.dyNorm, 1.0, 1.0)
          ).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            dragStateRef.current = null;
            setDragState(null);
          });
          return;
        }
        dragStateRef.current = null;
        setDragState(null);
        return;
      }

      if (cur.kind.startsWith("resize_obj_")) {
        const nextRect = computePreviewRect(cur.origRect, cur.kind, cur.dxNorm, cur.dyNorm);
        const sx = Math.max(0.1, nextRect.w / Math.max(0.001, cur.origRect.w));
        const sy = Math.max(0.1, nextRect.h / Math.max(0.001, cur.origRect.h));
        const dxCenter =
          nextRect.x + nextRect.w * 0.5 - (cur.origRect.x + cur.origRect.w * 0.5);
        const dyCenter =
          nextRect.y + nextRect.h * 0.5 - (cur.origRect.y + cur.origRect.h * 0.5);
        if (Math.abs(sx - 1.0) > 0.008 || Math.abs(sy - 1.0) > 0.008) {
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            dragStateRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, committing: true };
          dragStateRef.current = next;
          setDragState(next);
          void Promise.resolve(
            onTransformObj(pageIndex, cur.objIdx, dxCenter, dyCenter, sx, sy)
          ).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            dragStateRef.current = null;
            setDragState(null);
          });
          return;
        }
        dragStateRef.current = null;
        setDragState(null);
        return;
      }

      if (cur.kind === "move_annot" || cur.kind.startsWith("resize_annot_")) {
        const nextRect = computePreviewRect(cur.origRect, cur.kind, cur.dxNorm, cur.dyNorm);
        const changed =
          Math.abs(nextRect.x - cur.origRect.x) > 0.002 ||
          Math.abs(nextRect.y - cur.origRect.y) > 0.002 ||
          Math.abs(nextRect.w - cur.origRect.w) > 0.002 ||
          Math.abs(nextRect.h - cur.origRect.h) > 0.002;
        if (changed && onUpdateAnnotation) {
          const targetRev = globalRenderRev * 100000 + (pageRevisions[pageIndex] ?? 0) + 1;
          const timer = window.setTimeout(() => {
            pendingCommitRef.current = null;
            dragStateRef.current = null;
            setDragState(null);
          }, 500);
          pendingCommitRef.current = { pageIdx: pageIndex, targetRev, timer };
          const next = { ...cur, committing: true };
          dragStateRef.current = next;
          setDragState(next);
          void Promise.resolve(
            onUpdateAnnotation(pageIndex, cur.objIdx, nextRect, null, null)
          ).catch(() => {
            window.clearTimeout(timer);
            pendingCommitRef.current = null;
            dragStateRef.current = null;
            setDragState(null);
          });
          return;
        }
        dragStateRef.current = null;
        setDragState(null);
        return;
      }

      dragStateRef.current = null;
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
    onUpdateAnnotation,
  ]);

  useEffect(() => {
    return () => {
      if (rafRef.current !== null) cancelAnimationFrame(rafRef.current);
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
      ref={setViewportRefs}
      className={`canvas-viewport ${scrollMode === "single" ? "single-page" : ""} ${handActive ? "hand-mode" : ""} ${isPanning ? "is-panning" : ""}`}
      onScroll={handleScroll}
      onMouseDownCapture={handleViewportMouseDownCapture}
    >
      {!reflowView && mode === "edit_text" && editableTextCount === 0 && (
        <div className="canvas-mode-banner">
          <span>{t.scannedPageNoTextBanner}</span>
          {onOpenOcr && (
            <button
              type="button"
              className="primary-btn"
              style={{ marginLeft: 10, padding: "3px 10px", fontSize: 12 }}
              onClick={() => onOpenOcr()}
            >
              {t.ocrBtn}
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
              {t.scannedPageNoTextBanner}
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
                  setParaEditor({
                    pageIdx: pageIndex,
                    objIndices: para.obj_indices,
                    columnWidthPt: para.column_width_pt,
                    origNormRect: para.norm_rect,
                    text: para.text,
                    font: matchFontFamily(para.font_name, fonts),
                    bold: para.bold,
                    italic: para.italic,
                    size: Math.round((para.font_size || 12) * 10) / 10,
                    color: rgbaToHex(para.fill_rgba),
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
              docId={doc.doc_id}
              pageRev={pRev}
              pageMeta={p}
              pageLabel={`${t.pageWord} ${p.index + 1}`}
              zoom={zoom}
              isActive={isActive}
              nearActive={isActive || (zoom <= 1.8 && Math.abs(p.index - pageIndex) <= 1)}
              viewportEl={viewportEl}
              mode={mode}
              objects={isActive ? objects : []}
              selectedObjIndex={isActive ? selectedObjIndex : null}
              dragState={isActive ? dragState : null}
              cropRect={cropRect}
              pageMatches={pageMatches}
              fonts={fonts}
              textSelection={textSelection}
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
              onSelectAnnot={onSelectAnnot}
              onDeleteMeasurement={onDeleteMeasurement}
              onRemovePendingRedaction={onRemovePendingRedaction}
              setDragState={setDragState}
              setTextEditor={setTextEditor}
              setNoteEditor={setNoteEditor}
              setParaEditor={setParaEditor}
              setShapeEditor={setShapeEditor}
              onStageMouseDown={handleStageMouseDown}
              onStageMouseMove={handleStageMouseMove}
              onStageMouseUp={handleStageMouseUp}
              onStageDoubleClick={handleStageDoubleClick}
              onCopySelection={handleCopySelection}
              onQuickAnnotateSelection={handleQuickAnnotateSelection}
            />
          );
        })}
      </div>
      )}

      {/* Inline Real Unicode Text Editor */}
      {textEditor && (
        <div className="floating-text-editor" onClick={(e) => e.stopPropagation()}>
          <div className="floating-row">
            <strong style={{ fontSize: 12 }}>
              {textEditor.isNew ? t.addTextTitle : t.editTextTitle}
            </strong>
            <select
              value={textEditor.font}
              onChange={(e) => setTextEditor({ ...textEditor, font: e.target.value })}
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
              value={textEditor.size}
              onChange={(e) =>
                setTextEditor({ ...textEditor, size: Number(e.target.value) || 12 })
              }
            />
            <button
              type="button"
              className="icon-btn"
              style={{ fontWeight: 700, borderColor: textEditor.bold ? "var(--accent)" : undefined }}
              onClick={() => setTextEditor({ ...textEditor, bold: !textEditor.bold })}
            >
              B
            </button>
            <button
              type="button"
              className="icon-btn"
              style={{
                fontStyle: "italic",
                borderColor: textEditor.italic ? "var(--accent)" : undefined,
              }}
              onClick={() => setTextEditor({ ...textEditor, italic: !textEditor.italic })}
            >
              I
            </button>
            <input
              type="color"
              value={textEditor.color}
              onChange={(e) => setTextEditor({ ...textEditor, color: e.target.value })}
            />
          </div>

          <textarea
            rows={2}
            value={textEditor.text}
            placeholder={t.textPlaceholder}
            onChange={(e) => setTextEditor({ ...textEditor, text: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                setTextEditor(null);
              } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                const rgba = hexToRgba(textEditor.color);
                if (textEditor.isNew) {
                  if (textEditor.text.trim()) {
                    onAddText(
                      textEditor.pageIdx,
                      textEditor.text,
                      textEditor.nx,
                      textEditor.ny,
                      textEditor.font,
                      textEditor.bold,
                      textEditor.italic,
                      textEditor.size,
                      rgba
                    );
                  }
                } else {
                  onReplaceText(
                    textEditor.pageIdx,
                    textEditor.objIdx,
                    textEditor.text,
                    textEditor.font,
                    textEditor.bold,
                    textEditor.italic,
                    textEditor.size,
                    rgba
                  );
                }
                setTextEditor(null);
              }
            }}
            autoFocus
          />

          <div className="floating-row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="secondary-btn" onClick={() => setTextEditor(null)}>
              {t.cancel}
            </button>
            <button
              type="button"
              className="primary-btn"
              onClick={() => {
                const rgba = hexToRgba(textEditor.color);
                if (textEditor.isNew) {
                  if (textEditor.text.trim()) {
                    onAddText(
                      textEditor.pageIdx,
                      textEditor.text,
                      textEditor.nx,
                      textEditor.ny,
                      textEditor.font,
                      textEditor.bold,
                      textEditor.italic,
                      textEditor.size,
                      rgba
                    );
                  }
                } else {
                  onReplaceText(
                    textEditor.pageIdx,
                    textEditor.objIdx,
                    textEditor.text,
                    textEditor.font,
                    textEditor.bold,
                    textEditor.italic,
                    textEditor.size,
                    rgba
                  );
                }
                setTextEditor(null);
              }}
            >
              {t.apply}
            </button>
          </div>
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

      {/* Inline Reflow Paragraph Editor */}
      {paraEditor && (
        <div className="floating-text-editor" onClick={(e) => e.stopPropagation()}>
          <div className="floating-row">
            <strong style={{ fontSize: 12 }}>{t.editParagraphTitle}</strong>
            <select
              value={paraEditor.font}
              onChange={(e) => setParaEditor({ ...paraEditor, font: e.target.value })}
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
              value={paraEditor.size}
              onChange={(e) =>
                setParaEditor({ ...paraEditor, size: Number(e.target.value) || 12 })
              }
            />
            <button
              type="button"
              className="icon-btn"
              style={{ fontWeight: 700, borderColor: paraEditor.bold ? "var(--accent)" : undefined }}
              onClick={() => setParaEditor({ ...paraEditor, bold: !paraEditor.bold })}
            >
              B
            </button>
            <button
              type="button"
              className="icon-btn"
              style={{
                fontStyle: "italic",
                borderColor: paraEditor.italic ? "var(--accent)" : undefined,
              }}
              onClick={() => setParaEditor({ ...paraEditor, italic: !paraEditor.italic })}
            >
              I
            </button>
            <input
              type="color"
              value={paraEditor.color}
              onChange={(e) => setParaEditor({ ...paraEditor, color: e.target.value })}
            />
          </div>

          <textarea
            rows={4}
            value={paraEditor.text}
            placeholder={t.textPlaceholder}
            onChange={(e) => setParaEditor({ ...paraEditor, text: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                setParaEditor(null);
              } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                e.preventDefault();
                onReplaceParagraph?.({
                  page_index: paraEditor.pageIdx,
                  obj_indices: paraEditor.objIndices,
                  column_width_pt: paraEditor.columnWidthPt,
                  orig_norm_rect: paraEditor.origNormRect,
                  new_text: paraEditor.text,
                  font_family: paraEditor.font,
                  bold: paraEditor.bold,
                  italic: paraEditor.italic,
                  font_size: paraEditor.size,
                  fill_rgba: hexToRgba(paraEditor.color),
                  push_below: paraEditor.pushBelow,
                });
                setParaEditor(null);
              }
            }}
            autoFocus
          />

          <div className="floating-row" style={{ justifyContent: "space-between", alignItems: "center" }}>
            <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 12 }}>
              <input
                type="checkbox"
                checked={paraEditor.pushBelow}
                onChange={(e) => setParaEditor({ ...paraEditor, pushBelow: e.target.checked })}
              />
              <span>{t.pushBelowLabel}</span>
            </label>
            <div style={{ display: "flex", gap: 8 }}>
              <button type="button" className="secondary-btn" onClick={() => setParaEditor(null)}>
                {t.cancel}
              </button>
              <button
                type="button"
                className="primary-btn"
                onClick={() => {
                  onReplaceParagraph?.({
                    page_index: paraEditor.pageIdx,
                    obj_indices: paraEditor.objIndices,
                    column_width_pt: paraEditor.columnWidthPt,
                    orig_norm_rect: paraEditor.origNormRect,
                    new_text: paraEditor.text,
                    font_family: paraEditor.font,
                    bold: paraEditor.bold,
                    italic: paraEditor.italic,
                    font_size: paraEditor.size,
                    fill_rgba: hexToRgba(paraEditor.color),
                    push_below: paraEditor.pushBelow,
                  });
                  setParaEditor(null);
                }}
              >
                {t.apply}
              </button>
            </div>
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
