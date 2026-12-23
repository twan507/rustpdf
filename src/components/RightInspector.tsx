import React, { useEffect, useRef, useState } from "react";
import {
  AlignCenter,
  AlignLeft,
  AlignRight,
  ArrowDown,
  ArrowDownToLine,
  ArrowUp,
  ArrowUpToLine,
  Ban,
  ChevronDown,
  ChevronRight,
  Compass,
  Copy,
  Crop,
  Eraser,
  FoldVertical,
  Hand,
  Highlighter,
  ImagePlus,
  Layers,
  MousePointerClick,
  PenTool,
  RotateCcw,
  RotateCw,
  Ruler,
  ScanText,
  Search,
  Sparkles,
  Stamp,
  Trash2,
  Type,
  X,
} from "lucide-react";
import { strings, type Lang } from "../i18n/vi";
import type {
  AnnotTool,
  AnnotationInfo,
  DocInfo,
  DocSearchResult,
  FontFamilyInfo,
  InteractionMode,
  MeasureTool,
  MeasureUnit,
  MeasurementItem,
  ModalKind,
  NormRect,
  ObjectStyleExtReq,
  PageObjectInfo,
  PdfSignatureStatus,
  SearchMatch,
  SearchScope,
  SearchSuggestion,
  ShapeTextSpec,
  TextHAlign,
  TextVAlign,
} from "../types";

function toCwAngle(ccwDeg: number): number {
  const n = (((-ccwDeg + 180) % 360) + 360) % 360 - 180;
  return Math.abs(n) < 0.05 ? 0 : n;
}

interface RightInspectorProps {
  lang: Lang;
  doc: DocInfo;
  currentPage: number;
  mode: InteractionMode;
  selectedObj: PageObjectInfo | null;
  selectedObjs?: PageObjectInfo[];
  cropRect: NormRect;
  setCropRect: (r: NormRect) => void;
  onApplyCrop: (pages: number[]) => void;
  onDeleteObj: () => void;
  onReorderZ: (toFront: boolean) => void;
  onReorderZStep?: (mode: "front" | "forward" | "backward" | "back") => void;
  onTransformBatch?: (
    indices: number[],
    dx: number,
    dy: number,
    sx: number,
    sy: number,
    rotateDeg: number,
    flipH: boolean,
    flipV: boolean
  ) => void;
  onAlignObjects?: (op: string) => void;
  onDuplicateObjs?: () => void;
  onReplaceImage?: () => void;
  onUngroupForm?: () => void;
  onStyleObj: (
    fill: [number, number, number, number] | null,
    stroke: [number, number, number, number] | null,
    strokeWidth: number | null
  ) => void;
  onStyleObjExt?: (req: ObjectStyleExtReq) => void;
  fonts?: FontFamilyInfo[];
  onSetShapeText?: (spec: ShapeTextSpec) => Promise<void> | void;
  searchMatches: SearchMatch[];
  onJumpToPage: (idx: number) => void;
  searchScope?: SearchScope;
  onChangeSearchScope?: (scope: SearchScope) => void;
  searchAllResults?: DocSearchResult[];
  searchSuggestions?: SearchSuggestion[];
  searchOcrPages?: number;
  searchBusy?: boolean;
  searchQueryActive?: string;
  openTabCount?: number;
  onApplySuggestion?: (term: string) => void;
  onJumpToDocMatch?: (docId: string, pageIndex: number) => void;
  // Annotations
  annotTool: AnnotTool;
  setAnnotTool: (t: AnnotTool) => void;
  annotColor: string;
  setAnnotColor: (c: string) => void;
  annotStrokeWidth: number;
  setAnnotStrokeWidth: (w: number) => void;
  stampRemoveWhiteBg: boolean;
  setStampRemoveWhiteBg: (b: boolean) => void;
  stampWhiteThreshold: number;
  setStampWhiteThreshold: (n: number) => void;
  pageAnnotations: AnnotationInfo[];
  selectedAnnotIndex?: number | null;
  onSelectAnnot?: (idx: number | null) => void;
  onUpdateAnnotation?: (
    pageIdx: number,
    annotIdx: number,
    newRect: NormRect | null,
    newColor: [number, number, number, number] | null,
    newContents: string | null
  ) => Promise<void> | void;
  onDeleteAnnotation: (idx: number) => void;
  onFlattenAnnotations: (allPages: boolean) => void;
  onOpenSignaturePad: () => void;
  onPickStampImage: () => void;
  // Redaction & Signatures
  pendingRedactions?: { pageIndex: number; rect: NormRect }[];
  redactFill?: "black" | "white";
  setRedactFill?: (f: "black" | "white") => void;
  onApplyRedactions?: () => Promise<void> | void;
  onClearPendingRedactions?: () => void;
  signatures?: PdfSignatureStatus[];
  onOpenModal?: (m: ModalKind) => void;
  // CAD Measurements
  measureTool: MeasureTool;
  setMeasureTool: (t: MeasureTool) => void;
  measureScaleRatio: number;
  onChangeScaleRatio: (ratio: number) => void;
  measureUnit: MeasureUnit;
  setMeasureUnit: (u: MeasureUnit) => void;
  calibratingScale: boolean;
  onToggleCalibrate: () => void;
  calibratedMmPerPt: number | null;
  measurements: MeasurementItem[];
  onDeleteMeasurement: (id: string) => void;
  onClearMeasurements: () => void;
  onBurnMeasurement: (item: MeasurementItem) => void;
  onCopyText: (txt: string) => void;
  editableTextCount?: number;
  onClose: () => void;
}

function rgbaToHex(rgba?: [number, number, number, number] | null): string {
  if (!rgba) return "#000000";
  const h = (n: number) => Math.max(0, Math.min(255, n)).toString(16).padStart(2, "0");
  return `#${h(rgba[0])}${h(rgba[1])}${h(rgba[2])}`;
}

function hexToRgba(hex: string): [number, number, number, number] {
  const c = hex.replace("#", "");
  return [
    parseInt(c.slice(0, 2), 16) || 0,
    parseInt(c.slice(2, 4), 16) || 0,
    parseInt(c.slice(4, 6), 16) || 0,
    255,
  ];
}

const PRESET_SCALES = [1, 20, 50, 100, 200, 500, 1000];
const ANNOT_SWATCHES = ["#ffeb3b", "#4caf50", "#2196f3", "#d94a27", "#1e40af", "#111827"];

export const RightInspector: React.FC<RightInspectorProps> = React.memo((p) => {
  const {
    lang,
    doc,
    currentPage,
    mode,
    selectedObj,
    cropRect,
    setCropRect,
    onApplyCrop,
    onDeleteObj,
    onReorderZ,
    onStyleObj,
    searchMatches,
    onJumpToPage,
    onClose,
  } = p;

  const t = strings[lang];
  const [cropScope, setCropScope] = useState<"current" | "all">("current");
  const [collapsedSearchDocs, setCollapsedSearchDocs] = useState<Record<string, boolean>>({});
  const [draftFill, setDraftFill] = useState("#ffffff");
  const [draftNoFill, setDraftNoFill] = useState(false);
  const [draftStroke, setDraftStroke] = useState("#d94a27");
  const [draftNoStroke, setDraftNoStroke] = useState(false);
  const [draftStrokeWidth, setDraftStrokeWidth] = useState(1);
  const noFillRef = useRef(false);
  const noStrokeRef = useRef(false);
  const [stText, setStText] = useState("");
  const [stFont, setStFont] = useState("Arial");
  const [stSize, setStSize] = useState(14);
  const [stBold, setStBold] = useState(false);
  const [stItalic, setStItalic] = useState(false);
  const [stColor, setStColor] = useState("#1b1f27");
  const [stHAlign, setStHAlign] = useState<TextHAlign>("center");
  const [stVAlign, setStVAlign] = useState<TextVAlign>("middle");
  const [draftAnnotNote, setDraftAnnotNote] = useState("");
  const [draftXPt, setDraftXPt] = useState("0");
  const [draftYPt, setDraftYPt] = useState("0");
  const [draftWPt, setDraftWPt] = useState("0");
  const [draftHPt, setDraftHPt] = useState("0");
  const [draftRotDeg, setDraftRotDeg] = useState("0");
  const [draftOpacity, setDraftOpacity] = useState(100);
  const styleTimerRef = useRef<number | null>(null);
  const selectedObjIdx = selectedObj?.index ?? null;
  const selectedObjsList = p.selectedObjs ?? (selectedObj ? [selectedObj] : []);
  const isMultiSelect = selectedObjsList.length >= 2;
  const selectedAnnot =
    p.selectedAnnotIndex != null
      ? p.pageAnnotations.find((a) => a.index === p.selectedAnnotIndex) ?? null
      : null;

  useEffect(() => {
    setDraftAnnotNote(selectedAnnot?.contents ?? "");
  }, [selectedAnnot?.index, selectedAnnot?.contents]);

  useEffect(() => {
    if (selectedObj && styleTimerRef.current === null) {
      const f = selectedObj.fill_rgba;
      const s = selectedObj.stroke_rgba;
      const isNoFill = (f?.[3] ?? 255) === 0;
      const isNoStroke = (s?.[3] ?? 0) === 0 || (selectedObj.stroke_width || 0) <= 0;
      noFillRef.current = isNoFill;
      noStrokeRef.current = isNoStroke;
      setDraftNoFill(isNoFill);
      setDraftNoStroke(isNoStroke);
      const fillIsZeroBlack = isNoFill && f && f[0] === 0 && f[1] === 0 && f[2] === 0;
      const strokeIsZeroBlack = isNoStroke && s && s[0] === 0 && s[1] === 0 && s[2] === 0;
      setDraftFill(fillIsZeroBlack ? "#ffffff" : rgbaToHex(f));
      setDraftStroke(strokeIsZeroBlack ? "#d94a27" : rgbaToHex(s));
      setDraftStrokeWidth(Math.round((selectedObj.stroke_width || 0) * 10) / 10);
    }
  }, [selectedObj]);

  useEffect(() => {
    if (selectedObj?.obj_type === "path") {
      const spec = selectedObj.shape_text;
      if (spec) {
        setStText(spec.text ?? "");
        setStFont(spec.font_family || p.fonts?.[0]?.family || "Arial");
        setStSize(Math.round((spec.font_size || 14) * 10) / 10);
        setStBold(!!spec.bold);
        setStItalic(!!spec.italic);
        setStColor(rgbaToHex(spec.color_rgba));
        setStHAlign(spec.h_align || "center");
        setStVAlign(spec.v_align || "middle");
      } else {
        setStText("");
        setStFont(p.fonts?.[0]?.family || "Arial");
        setStSize(14);
        setStBold(false);
        setStItalic(false);
        setStColor("#1b1f27");
        setStHAlign("center");
        setStVAlign("middle");
      }
    }
  }, [selectedObj?.index, selectedObj?.shape_text, p.fonts]);

  const buildShapeSpec = (overrides?: Partial<ShapeTextSpec>): ShapeTextSpec => ({
    text: stText,
    font_family: stFont || p.fonts?.[0]?.family || "Arial",
    font_size: Math.max(4, Number(stSize) || 14),
    bold: stBold,
    italic: stItalic,
    color_rgba: hexToRgba(stColor),
    h_align: stHAlign,
    v_align: stVAlign,
    ...overrides,
  });

  const commitShapeTextIfNonEmpty = (overrides?: Partial<ShapeTextSpec>) => {
    const next = buildShapeSpec(overrides);
    if (next.text.trim().length > 0) {
      void p.onSetShapeText?.(next);
    }
  };

  useEffect(() => {
    return () => {
      if (styleTimerRef.current !== null) {
        window.clearTimeout(styleTimerRef.current);
        styleTimerRef.current = null;
      }
    };
  }, [selectedObjIdx]);

  const scheduleStyle = (
    fill: [number, number, number, number] | null,
    stroke: [number, number, number, number] | null,
    sw: number | null,
    immediate = false
  ) => {
    if (styleTimerRef.current !== null) {
      window.clearTimeout(styleTimerRef.current);
      styleTimerRef.current = null;
    }
    if (immediate) {
      onStyleObj(fill, stroke, sw);
      return;
    }
    styleTimerRef.current = window.setTimeout(() => {
      styleTimerRef.current = null;
      onStyleObj(fill, stroke, sw);
    }, 220);
  };

  const pageMeta = doc.pages[currentPage] ?? { width_pt: 595.28, height_pt: 841.89 };
  const ptToMm = 25.4 / 72;

  useEffect(() => {
    if (!selectedObj) return;
    setDraftXPt((selectedObj.norm_rect.x * pageMeta.width_pt).toFixed(1));
    setDraftYPt((selectedObj.norm_rect.y * pageMeta.height_pt).toFixed(1));
    setDraftWPt((selectedObj.norm_rect.w * pageMeta.width_pt).toFixed(1));
    setDraftHPt((selectedObj.norm_rect.h * pageMeta.height_pt).toFixed(1));
    setDraftRotDeg(toCwAngle(selectedObj.rotation_deg ?? 0).toFixed(1));
    setDraftOpacity(Math.round((selectedObj.opacity ?? 1) * 100));
  }, [selectedObj, pageMeta.width_pt, pageMeta.height_pt]);

  const commitTransformInputs = () => {
    if (!selectedObj || !p.onTransformBatch) return;
    const oldXPt = selectedObj.norm_rect.x * pageMeta.width_pt;
    const oldYPt = selectedObj.norm_rect.y * pageMeta.height_pt;
    const oldWPt = Math.max(1, selectedObj.norm_rect.w * pageMeta.width_pt);
    const oldHPt = Math.max(1, selectedObj.norm_rect.h * pageMeta.height_pt);
    const newXPt = Number.isFinite(Number(draftXPt)) ? Number(draftXPt) : oldXPt;
    const newYPt = Number.isFinite(Number(draftYPt)) ? Number(draftYPt) : oldYPt;
    const newWPt = Math.max(2, Number.isFinite(Number(draftWPt)) ? Number(draftWPt) : oldWPt);
    const newHPt = Math.max(2, Number.isFinite(Number(draftHPt)) ? Number(draftHPt) : oldHPt);
    const curCw = toCwAngle(selectedObj.rotation_deg ?? 0);
    const newCw = Number.isFinite(Number(draftRotDeg)) ? Number(draftRotDeg) : curCw;
    const deltaCw = newCw - curCw;

    const oldCx = selectedObj.norm_rect.x + selectedObj.norm_rect.w * 0.5;
    const oldCy = selectedObj.norm_rect.y + selectedObj.norm_rect.h * 0.5;
    const newX = newXPt / pageMeta.width_pt;
    const newY = newYPt / pageMeta.height_pt;
    const newW = newWPt / pageMeta.width_pt;
    const newH = newHPt / pageMeta.height_pt;
    const dx = newX + newW * 0.5 - oldCx;
    const dy = newY + newH * 0.5 - oldCy;
    const sx = newWPt / oldWPt;
    const sy = newHPt / oldHPt;

    if (
      Math.abs(dx) > 1e-4 ||
      Math.abs(dy) > 1e-4 ||
      Math.abs(sx - 1) > 1e-3 ||
      Math.abs(sy - 1) > 1e-3 ||
      Math.abs(deltaCw) > 0.1
    ) {
      p.onTransformBatch([selectedObj.index], dx, dy, sx, sy, deltaCw, false, false);
    }
  };

  const dashPresetValue = (pat?: number[]): string => {
    if (!pat || pat.length === 0) return "solid";
    if (pat.length >= 4) return "dashdot";
    if (pat[0] <= 2.5) return "dotted";
    return "dashed";
  };

  const applyDashPreset = (preset: string) => {
    if (!selectedObj || !p.onStyleObjExt) return;
    const pattern =
      preset === "dashed"
        ? [6, 3]
        : preset === "dotted"
        ? [1.5, 2.5]
        : preset === "dashdot"
        ? [8, 3, 2, 3]
        : [];
    p.onStyleObjExt({ obj_indices: [selectedObj.index], dash_pattern: pattern });
  };

  const searchScope = p.searchScope ?? "current";
  const searchAllResults = p.searchAllResults ?? [];
  const searchSuggestions = p.searchSuggestions ?? [];
  const searchOcrPages = p.searchOcrPages ?? 0;
  const searchBusy = !!p.searchBusy;
  const openTabCount = p.openTabCount ?? 1;
  const allScopeTotalMatches = searchAllResults.reduce((acc, d) => acc + d.matches.length, 0);
  const allScopeDocsWithMatches = searchAllResults.filter((d) => d.matches.length > 0);
  const hasSearchPanelContent =
    searchBusy ||
    (searchScope === "all" ? allScopeTotalMatches > 0 : searchMatches.length > 0) ||
    searchSuggestions.length > 0 ||
    searchOcrPages > 0;

  const headerTitle =
    mode === "crop"
      ? t.cropHeader
      : mode === "redact"
      ? t.redactHeader
      : mode === "annotate"
      ? t.annotateHeader
      : mode === "measure"
      ? t.measureHeader
      : selectedAnnot
      ? t.selectedAnnotHeader
      : hasSearchPanelContent && !selectedObj && !isMultiSelect
      ? t.searchResultsHeader
      : t.inspector;

  const formatObjType = (raw: string) => {
    switch (raw) {
      case "text":
        return t.objTypeText;
      case "path":
        return t.objTypePath;
      case "image":
        return t.objTypeImage;
      case "form":
        return t.objTypeForm;
      case "shading":
        return t.objTypeShading;
      default:
        return raw;
    }
  };

  const formatAnnotType = (raw: string) => {
    switch (raw) {
      case "text":
        return t.annotTypeText;
      case "highlight":
        return t.annotTypeHighlight;
      case "underline":
        return t.annotTypeUnderline;
      case "stamp":
        return t.annotTypeStamp;
      case "ink":
        return t.annotTypeInk;
      default:
        return raw;
    }
  };

  const renderEmptyState = () => {
    const hint =
      mode === "hand"
        ? t.inspectorHandHint
        : mode === "view"
        ? t.inspectorViewHint
        : mode === "edit_text" || mode === "split_text"
        ? (p.editableTextCount ?? 1) === 0
          ? t.scannedPageNoTextBanner
          : mode === "split_text"
          ? t.inspectorSplitHint
          : t.inspectorTextModeHint
        : mode === "add_text"
        ? t.inspectorTextModeHint
        : t.inspectorHint;

    return (
      <div className="inspector-empty-state">
        <div className="inspector-empty-icon">
          {mode === "hand" ? (
            <Hand size={22} />
          ) : mode === "view" ? (
            <Search size={22} />
          ) : (
            <MousePointerClick size={22} />
          )}
        </div>
        <div className="inspector-empty-title">{t.inspectorEmptyTitle}</div>
        <div className="inspector-empty-desc">{hint}</div>
      </div>
    );
  };

  return (
    <aside className="sidebar-right">
      <div className="inspector-head">
        <span>{headerTitle}</span>
        <button
          type="button"
          className="sidebar-close-btn"
          title={t.closeRightPanel}
          onClick={onClose}
        >
          <X size={14} />
        </button>
      </div>

      {mode === "redact" && (
        <div className="inspector-card">
          <div className="inspector-card-title">
            <Eraser size={14} />
            <span>{t.redactHeader}</span>
          </div>
          <div className="inspector-hint-banner">{t.redactHint}</div>
          <div className="field-row">
            <label>{t.redactFillLabel}</label>
            <div className="inspector-btn-grid">
              <button
                type="button"
                className={
                  (p.redactFill ?? "black") === "black"
                    ? "primary-btn inspector-action-btn"
                    : "secondary-btn inspector-action-btn"
                }
                onClick={() => p.setRedactFill?.("black")}
              >
                {t.redactFillBlack}
              </button>
              <button
                type="button"
                className={
                  p.redactFill === "white"
                    ? "primary-btn inspector-action-btn"
                    : "secondary-btn inspector-action-btn"
                }
                onClick={() => p.setRedactFill?.("white")}
              >
                {t.redactFillWhite}
              </button>
            </div>
          </div>
          <div className="inspector-stat-pill">
            {t.redactPendingCount(p.pendingRedactions?.length ?? 0)}
          </div>
          <div className="floating-row">
            <button
              type="button"
              className="secondary-btn"
              disabled={(p.pendingRedactions?.length ?? 0) === 0}
              onClick={() => p.onClearPendingRedactions?.()}
            >
              {t.redactClearBtn}
            </button>
            <button
              type="button"
              className="danger-btn"
              style={{ flex: 1, justifyContent: "center" }}
              disabled={(p.pendingRedactions?.length ?? 0) === 0}
              onClick={() => p.onApplyRedactions?.()}
            >
              {t.redactApplyBtn}
            </button>
          </div>
        </div>
      )}

      {selectedAnnot && mode !== "crop" && mode !== "redact" && (
        <div className="inspector-card">
          <div className="inspector-card-title">
            <Highlighter size={14} />
            <span>
              {t.selectedAnnotHeader} — {formatAnnotType(selectedAnnot.subtype)} #
              {selectedAnnot.index + 1}
            </span>
          </div>
          <div className="inspector-hint-banner">{t.annotSelectHint}</div>
          <div className="field-row">
            <label>{t.annotColorLabel}</label>
            <div className="swatch-row">
              {ANNOT_SWATCHES.map((c) => {
                const curHex = rgbaToHex(selectedAnnot.color_rgba).toLowerCase();
                return (
                  <button
                    key={c}
                    type="button"
                    className={`swatch-dot ${curHex === c ? "active" : ""}`}
                    style={{ backgroundColor: c }}
                    onClick={() => {
                      const [r, g, b] = hexToRgba(c);
                      const alpha = selectedAnnot.subtype === "highlight" ? 115 : 255;
                      p.onUpdateAnnotation?.(
                        currentPage,
                        selectedAnnot.index,
                        null,
                        [r, g, b, alpha],
                        null
                      );
                    }}
                  />
                );
              })}
              <input
                type="color"
                aria-label={t.annotColorLabel}
                value={rgbaToHex(selectedAnnot.color_rgba)}
                onChange={(e) => {
                  const [r, g, b] = hexToRgba(e.target.value);
                  const alpha = selectedAnnot.subtype === "highlight" ? 115 : 255;
                  p.onUpdateAnnotation?.(
                    currentPage,
                    selectedAnnot.index,
                    null,
                    [r, g, b, alpha],
                    null
                  );
                }}
              />
            </div>
          </div>

          {selectedAnnot.subtype === "text" && (
            <div className="field-row">
              <label>{t.annotContentsLabel}</label>
              <textarea
                rows={3}
                className="input"
                value={draftAnnotNote}
                onChange={(e) => setDraftAnnotNote(e.target.value)}
              />
              <button
                type="button"
                className="primary-btn"
                style={{ width: "100%", justifyContent: "center", marginTop: 4 }}
                onClick={() =>
                  p.onUpdateAnnotation?.(
                    currentPage,
                    selectedAnnot.index,
                    null,
                    null,
                    draftAnnotNote.trim()
                  )
                }
              >
                {t.updateNoteBtn}
              </button>
            </div>
          )}

          <button
            type="button"
            className="danger-btn inspector-danger-btn"
            onClick={() => p.onDeleteAnnotation(selectedAnnot.index)}
          >
            <Trash2 size={14} />
            <span>{t.delete}</span>
          </button>
        </div>
      )}

      {mode === "crop" && (
        <div className="inspector-card">
          <div className="inspector-card-title">
            <Crop size={14} />
            <span>{t.cropHeader}</span>
          </div>
          <div className="inspector-stat-pill">
            {t.croppedSizeLabel}:{" "}
            <strong>
              {Math.round(cropRect.w * pageMeta.width_pt * ptToMm)} ×{" "}
              {Math.round(cropRect.h * pageMeta.height_pt * ptToMm)} mm
            </strong>
          </div>
          <div className="inspector-grid-2">
            <div className="field-row">
              <label>{t.marginLeft}</label>
              <input
                type="number"
                className="input"
                min={0}
                max={45}
                value={Math.round(cropRect.x * 100)}
                onChange={(e) => {
                  const right = cropRect.x + cropRect.w;
                  const v = Math.max(0, Math.min(right - 0.1, (Number(e.target.value) || 0) / 100));
                  setCropRect({ ...cropRect, x: v, w: Math.max(0.1, right - v) });
                }}
              />
            </div>
            <div className="field-row">
              <label>{t.marginRight}</label>
              <input
                type="number"
                className="input"
                min={0}
                max={45}
                value={Math.round((1 - (cropRect.x + cropRect.w)) * 100)}
                onChange={(e) => {
                  const mr = Math.max(0, Math.min(45, Number(e.target.value) || 0)) / 100;
                  setCropRect({ ...cropRect, w: Math.max(0.1, 1 - cropRect.x - mr) });
                }}
              />
            </div>
            <div className="field-row">
              <label>{t.marginTop}</label>
              <input
                type="number"
                className="input"
                min={0}
                max={45}
                value={Math.round(cropRect.y * 100)}
                onChange={(e) => {
                  const bottom = cropRect.y + cropRect.h;
                  const v = Math.max(0, Math.min(bottom - 0.1, (Number(e.target.value) || 0) / 100));
                  setCropRect({ ...cropRect, y: v, h: Math.max(0.1, bottom - v) });
                }}
              />
            </div>
            <div className="field-row">
              <label>{t.marginBottom}</label>
              <input
                type="number"
                className="input"
                min={0}
                max={45}
                value={Math.round((1 - (cropRect.y + cropRect.h)) * 100)}
                onChange={(e) => {
                  const mb = Math.max(0, Math.min(45, Number(e.target.value) || 0)) / 100;
                  setCropRect({ ...cropRect, h: Math.max(0.1, 1 - cropRect.y - mb) });
                }}
              />
            </div>
          </div>
          <div className="field-row">
            <label>{t.applyScope}</label>
            <select
              value={cropScope}
              onChange={(e) => setCropScope(e.target.value as "current" | "all")}
            >
              <option value="current">{t.scopeCurrentPage(currentPage + 1)}</option>
              <option value="all">{t.scopeAllPages(doc.page_count)}</option>
            </select>
          </div>
          <div className="floating-row">
            <button
              type="button"
              className="secondary-btn"
              onClick={() => setCropRect({ x: 0.06, y: 0.06, w: 0.88, h: 0.88 })}
            >
              {t.reset}
            </button>
            <button
              type="button"
              className="primary-btn"
              style={{ flex: 1, justifyContent: "center" }}
              onClick={() =>
                onApplyCrop(
                  cropScope === "all"
                    ? Array.from({ length: doc.page_count }, (_, i) => i)
                    : [currentPage]
                )
              }
            >
              {t.applyCrop}
            </button>
          </div>
        </div>
      )}

      {mode === "annotate" && (
        <>
          <div className="inspector-card">
            <div className="inspector-card-title">
              <Highlighter size={14} />
              <span>{t.annotToolLabel}</span>
            </div>
            <div className="inspector-hint-banner">
              {p.annotTool === "highlight" && t.annotDrawHintHighlight}
              {p.annotTool === "underline" && t.annotDrawHintUnderline}
              {p.annotTool === "note" && t.annotDrawHintNote}
              {p.annotTool === "arrow" && t.annotDrawHintArrow}
              {p.annotTool === "ink" && t.annotDrawHintInk}
              {p.annotTool === "stamp" && t.annotDrawHintStamp}
            </div>

            <div className="field-row">
              <label>{t.annotColorLabel}</label>
              <div className="swatch-row">
                {ANNOT_SWATCHES.map((c) => (
                  <button
                    key={c}
                    type="button"
                    className={`swatch-dot ${p.annotColor.toLowerCase() === c ? "active" : ""}`}
                    style={{ backgroundColor: c }}
                    onClick={() => p.setAnnotColor(c)}
                  />
                ))}
                <input
                  type="color"
                  aria-label={t.annotColorLabel}
                  value={p.annotColor}
                  onChange={(e) => p.setAnnotColor(e.target.value)}
                />
              </div>
            </div>

            {(p.annotTool === "arrow" || p.annotTool === "ink") && (
              <div className="field-row">
                <label>{t.annotStrokeLabel}</label>
                <input
                  type="number"
                  className="input"
                  min={0.5}
                  max={16}
                  step={0.5}
                  value={p.annotStrokeWidth}
                  onChange={(e) =>
                    p.setAnnotStrokeWidth(Math.max(0.5, Number(e.target.value) || 2))
                  }
                />
              </div>
            )}

            {p.annotTool === "stamp" && (
              <>
                <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 12 }}>
                  <input
                    type="checkbox"
                    checked={p.stampRemoveWhiteBg}
                    onChange={(e) => p.setStampRemoveWhiteBg(e.target.checked)}
                  />
                  {t.annotRemoveWhiteBg}
                </label>
                {p.stampRemoveWhiteBg && (
                  <div className="field-row">
                    <label>
                      {t.annotWhiteThreshold}: {p.stampWhiteThreshold}
                    </label>
                    <input
                      type="range"
                      min={150}
                      max={250}
                      value={p.stampWhiteThreshold}
                      onChange={(e) => p.setStampWhiteThreshold(Number(e.target.value))}
                    />
                  </div>
                )}
                <button
                  type="button"
                  className="primary-btn"
                  style={{ width: "100%" }}
                  onClick={p.onPickStampImage}
                >
                  <Stamp size={14} />
                  <span>{t.annotPickStampBtn}</span>
                </button>
              </>
            )}

            {(p.annotTool === "ink" || p.annotTool === "stamp") && (
              <button
                type="button"
                className="secondary-btn"
                style={{ width: "100%" }}
                onClick={p.onOpenSignaturePad}
              >
                <PenTool size={14} />
                <span>{t.annotSignPadBtn}</span>
              </button>
            )}
          </div>

          <div className="inspector-card">
            <div className="inspector-card-title">
              <Layers size={14} />
              <span>{t.annotListHeader(p.pageAnnotations.length)}</span>
            </div>
            {p.pageAnnotations.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--text-muted)" }}>{t.annotListEmpty}</div>
            ) : (
              <div className="inspector-list">
                {p.pageAnnotations.map((a) => (
                  <div
                    key={a.index}
                    className={`inspector-list-item clickable ${
                      p.selectedAnnotIndex === a.index ? "active" : ""
                    }`}
                    onClick={() => p.onSelectAnnot?.(a.index)}
                  >
                    <span
                      className="swatch-mini"
                      style={{ backgroundColor: rgbaToHex(a.color_rgba) }}
                    />
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ fontWeight: 600, fontSize: 12 }}>
                        {formatAnnotType(a.subtype)} #{a.index + 1}
                      </div>
                      {a.contents && (
                        <div className="inspector-list-sub">{a.contents}</div>
                      )}
                    </div>
                    <button
                      type="button"
                      className="sidebar-close-btn"
                      title={t.delete}
                      onClick={(e) => {
                        e.stopPropagation();
                        p.onDeleteAnnotation(a.index);
                      }}
                    >
                      <Trash2 size={13} />
                    </button>
                  </div>
                ))}
              </div>
            )}
            <div className="inspector-btn-grid">
              <button
                type="button"
                className="secondary-btn inspector-action-btn"
                disabled={p.pageAnnotations.length === 0}
                onClick={() => p.onFlattenAnnotations(false)}
              >
                {t.flattenCurrentPage}
              </button>
              <button
                type="button"
                className="secondary-btn inspector-action-btn"
                onClick={() => p.onFlattenAnnotations(true)}
              >
                {t.flattenAllPages}
              </button>
            </div>
          </div>
        </>
      )}

      {mode === "measure" && (
        <>
          <div className="inspector-card">
            <div className="inspector-card-title">
              <Ruler size={14} />
              <span>{t.measureHeader}</span>
            </div>
            <div className="inspector-hint-banner">
              {p.calibratingScale
                ? t.measureCalibratePrompt
                : p.measureTool === "distance"
                ? t.measureHintDistance
                : t.measureHintPoly}
            </div>
            <div className="inspector-grid-2">
              <div className="field-row">
                <label>{t.measureScaleLabel}</label>
                <select
                  value={p.measureScaleRatio}
                  onChange={(e) => p.onChangeScaleRatio(Number(e.target.value))}
                >
                  {PRESET_SCALES.map((s) => (
                    <option key={s} value={s}>
                      1 : {s}
                    </option>
                  ))}
                </select>
              </div>
              <div className="field-row">
                <label>{t.measureUnitLabel}</label>
                <select
                  value={p.measureUnit}
                  onChange={(e) => p.setMeasureUnit(e.target.value as MeasureUnit)}
                >
                  <option value="mm">mm</option>
                  <option value="cm">cm</option>
                  <option value="m">m</option>
                </select>
              </div>
            </div>
            {p.calibratedMmPerPt && (
              <div className="inspector-stat-pill">
                {t.measureCalibrateDone(p.calibratedMmPerPt)}
              </div>
            )}
            <button
              type="button"
              className={p.calibratingScale ? "primary-btn" : "secondary-btn"}
              style={{ width: "100%" }}
              onClick={p.onToggleCalibrate}
            >
              <Compass size={14} />
              <span>{t.measureCalibrate}</span>
            </button>
          </div>

          <div className="inspector-card">
            <div className="inspector-card-title">
              <span>{t.measureResultsHeader(p.measurements.length)}</span>
              {p.measurements.length > 0 && (
                <button
                  type="button"
                  className="icon-btn"
                  style={{ marginLeft: "auto", fontSize: 11, padding: "2px 6px" }}
                  onClick={p.onClearMeasurements}
                >
                  {t.measureClearPage}
                </button>
              )}
            </div>
            {p.measurements.length === 0 ? (
              <div style={{ fontSize: 12, color: "var(--text-muted)" }}>{t.measureEmpty}</div>
            ) : (
              <div className="inspector-list">
                {p.measurements.map((m) => (
                  <div key={m.id} className="inspector-list-item">
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ fontWeight: 700, fontSize: 12 }}>{m.label}</div>
                      <div className="inspector-list-sub">
                        {m.kind === "distance"
                          ? t.measureDistance
                          : m.kind === "perimeter"
                          ? t.measurePerimeter
                          : t.measureArea}
                      </div>
                    </div>
                    <button
                      type="button"
                      className="icon-btn"
                      title={t.measureCopyVal}
                      onClick={() => p.onCopyText(m.label)}
                    >
                      <Copy size={12} />
                    </button>
                    {m.kind === "distance" && (
                      <button
                        type="button"
                        className="icon-btn"
                        title={t.measureBurnPdf}
                        onClick={() => p.onBurnMeasurement(m)}
                      >
                        {t.measureBurnPdf}
                      </button>
                    )}
                    <button
                      type="button"
                      className="sidebar-close-btn"
                      title={t.delete}
                      onClick={() => p.onDeleteMeasurement(m.id)}
                    >
                      <Trash2 size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </div>
        </>
      )}

      {mode !== "crop" && mode !== "redact" && mode !== "annotate" && mode !== "measure" && isMultiSelect && (
        <>
          <div className="inspector-card" data-tool="multi-select-card">
            <div className="inspector-card-title">
              <Layers size={14} />
              <span>{t.multiSelectHeader(selectedObjsList.length)}</span>
            </div>

            {p.onAlignObjects && (
              <>
                <div className="field-label">{t.alignSection}</div>
                <div className="inspector-align-grid">
                  <button
                    type="button"
                    data-tool="inspector-align-left"
                    className="secondary-btn"
                    onClick={() => p.onAlignObjects?.("left")}
                  >
                    {t.alignObjLeft}
                  </button>
                  <button type="button" className="secondary-btn" onClick={() => p.onAlignObjects?.("center_h")}>
                    {t.alignObjCenterH}
                  </button>
                  <button type="button" className="secondary-btn" onClick={() => p.onAlignObjects?.("right")}>
                    {t.alignObjRight}
                  </button>
                  <button type="button" className="secondary-btn" onClick={() => p.onAlignObjects?.("top")}>
                    {t.alignObjTop}
                  </button>
                  <button type="button" className="secondary-btn" onClick={() => p.onAlignObjects?.("center_v")}>
                    {t.alignObjCenterV}
                  </button>
                  <button type="button" className="secondary-btn" onClick={() => p.onAlignObjects?.("bottom")}>
                    {t.alignObjBottom}
                  </button>
                </div>
                {selectedObjsList.length >= 3 && (
                  <div className="inspector-btn-grid" style={{ marginTop: 6 }}>
                    <button
                      type="button"
                      data-tool="inspector-dist-h"
                      className="secondary-btn"
                      onClick={() => p.onAlignObjects?.("distribute_h")}
                    >
                      {t.distHorizBtn}
                    </button>
                    <button
                      type="button"
                      data-tool="inspector-dist-v"
                      className="secondary-btn"
                      onClick={() => p.onAlignObjects?.("distribute_v")}
                    >
                      {t.distVertBtn}
                    </button>
                  </div>
                )}
              </>
            )}

            {p.onTransformBatch && (
              <div className="inspector-btn-grid" style={{ marginTop: 8 }}>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.(
                      selectedObjsList.map((o) => o.index),
                      0,
                      0,
                      1,
                      1,
                      -90,
                      false,
                      false
                    )
                  }
                >
                  <RotateCcw size={13} />
                  <span>{t.rotateCcw90}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.(
                      selectedObjsList.map((o) => o.index),
                      0,
                      0,
                      1,
                      1,
                      90,
                      false,
                      false
                    )
                  }
                >
                  <RotateCw size={13} />
                  <span>{t.rotateCw90}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.(
                      selectedObjsList.map((o) => o.index),
                      0,
                      0,
                      1,
                      1,
                      0,
                      true,
                      false
                    )
                  }
                >
                  <span>{t.flipHBtn}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.(
                      selectedObjsList.map((o) => o.index),
                      0,
                      0,
                      1,
                      1,
                      0,
                      false,
                      true
                    )
                  }
                >
                  <span>{t.flipVBtn}</span>
                </button>
              </div>
            )}

            <div className="inspector-btn-grid" style={{ marginTop: 8 }}>
              {p.onDuplicateObjs && (
                <button type="button" className="secondary-btn" onClick={p.onDuplicateObjs}>
                  <Copy size={13} />
                  <span>{t.duplicateObjBtn}</span>
                </button>
              )}
              <button type="button" className="danger-btn" onClick={onDeleteObj}>
                <Trash2 size={13} />
                <span>{t.deleteSelectedMulti}</span>
              </button>
            </div>
          </div>
        </>
      )}

      {mode !== "crop" && mode !== "redact" && mode !== "annotate" && mode !== "measure" && selectedObj && !isMultiSelect && (
        <>
          <div className="inspector-card">
            <div className="inspector-card-title">
              <span>{t.objectHeader(selectedObj.index, formatObjType(selectedObj.obj_type))}</span>
            </div>
            <div className="field-label">{t.transformSection}</div>
            <div className="inspector-xywh-grid">
              <label className="inspector-xywh-item">
                <span>{t.posXLabel}</span>
                <input
                  type="number"
                  className="input"
                  step={0.5}
                  value={draftXPt}
                  onChange={(e) => setDraftXPt(e.target.value)}
                  onBlur={commitTransformInputs}
                  onKeyDown={(e) => e.key === "Enter" && commitTransformInputs()}
                />
              </label>
              <label className="inspector-xywh-item">
                <span>{t.posYLabel}</span>
                <input
                  type="number"
                  className="input"
                  step={0.5}
                  value={draftYPt}
                  onChange={(e) => setDraftYPt(e.target.value)}
                  onBlur={commitTransformInputs}
                  onKeyDown={(e) => e.key === "Enter" && commitTransformInputs()}
                />
              </label>
              <label className="inspector-xywh-item">
                <span>{t.sizeWLabel}</span>
                <input
                  type="number"
                  className="input"
                  min={1}
                  step={0.5}
                  value={draftWPt}
                  onChange={(e) => setDraftWPt(e.target.value)}
                  onBlur={commitTransformInputs}
                  onKeyDown={(e) => e.key === "Enter" && commitTransformInputs()}
                />
              </label>
              <label className="inspector-xywh-item">
                <span>{t.sizeHLabel}</span>
                <input
                  type="number"
                  className="input"
                  min={1}
                  step={0.5}
                  value={draftHPt}
                  onChange={(e) => setDraftHPt(e.target.value)}
                  onBlur={commitTransformInputs}
                  onKeyDown={(e) => e.key === "Enter" && commitTransformInputs()}
                />
              </label>
              <label className="inspector-xywh-item" style={{ gridColumn: "1 / -1" }}>
                <span>{t.rotationLabel}</span>
                <input
                  type="number"
                  data-tool="inspector-rot-input"
                  className="input"
                  step={1}
                  value={draftRotDeg}
                  onChange={(e) => setDraftRotDeg(e.target.value)}
                  onBlur={commitTransformInputs}
                  onKeyDown={(e) => e.key === "Enter" && commitTransformInputs()}
                />
              </label>
            </div>

            {p.onTransformBatch && (
              <div className="inspector-btn-grid" style={{ marginTop: 8 }}>
                <button
                  type="button"
                  data-tool="inspector-rotate-ccw"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.([selectedObj.index], 0, 0, 1, 1, -90, false, false)
                  }
                >
                  <RotateCcw size={13} />
                  <span>{t.rotateCcw90}</span>
                </button>
                <button
                  type="button"
                  data-tool="inspector-rotate-cw"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.([selectedObj.index], 0, 0, 1, 1, 90, false, false)
                  }
                >
                  <RotateCw size={13} />
                  <span>{t.rotateCw90}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.([selectedObj.index], 0, 0, 1, 1, 0, true, false)
                  }
                >
                  <span>{t.flipHBtn}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() =>
                    p.onTransformBatch?.([selectedObj.index], 0, 0, 1, 1, 0, false, true)
                  }
                >
                  <span>{t.flipVBtn}</span>
                </button>
              </div>
            )}

            {selectedObj.obj_type === "image" && (
              <>
                <div className="inspector-hint-banner" style={{ marginTop: 6 }}>
                  {t.imageMoveResizeHint}
                </div>
                {p.onReplaceImage && (
                  <button
                    type="button"
                    data-tool="replace-image-btn"
                    className="secondary-btn inspector-action-btn"
                    style={{ width: "100%", marginTop: 6 }}
                    onClick={p.onReplaceImage}
                  >
                    <ImagePlus size={14} />
                    <span>{t.replaceImageBtn}</span>
                  </button>
                )}
              </>
            )}

            {selectedObj.obj_type === "form" && (
              <>
                <div className="inspector-hint-banner" style={{ marginTop: 6 }}>
                  {t.formChildCountLabel(selectedObj.form_child_count ?? 0)}
                </div>
                {p.onUngroupForm && (
                  <button
                    type="button"
                    data-tool="ungroup-form-btn"
                    className="secondary-btn inspector-action-btn"
                    style={{ width: "100%", marginTop: 6 }}
                    onClick={p.onUngroupForm}
                  >
                    <Layers size={14} />
                    <span>{t.ungroupFormBtn}</span>
                  </button>
                )}
              </>
            )}
          </div>

          {selectedObj.obj_type !== "path" && p.onStyleObjExt && (
            <div className="inspector-card">
              <div className="field-row">
                <label>
                  {t.opacityLabel}: {draftOpacity}%
                </label>
                <input
                  type="range"
                  min={5}
                  max={100}
                  step={5}
                  value={draftOpacity}
                  onChange={(e) => {
                    const pct = Number(e.target.value);
                    setDraftOpacity(pct);
                    p.onStyleObjExt?.({
                      obj_indices: [selectedObj.index],
                      opacity: pct / 100,
                    });
                  }}
                />
              </div>
            </div>
          )}

          {selectedObj.obj_type === "path" && (
            <>
              <div className="inspector-card">
                <div className="inspector-card-title">
                  <span>{t.appearanceSection}</span>
                </div>
                <div className="inspector-grid-2">
                  <div className="color-col">
                    <label className="color-chip">
                      <span className={`color-swatch-wrap ${draftNoFill ? "is-none" : ""}`}>
                        <input
                          type="color"
                          aria-label={t.fillColor}
                          value={draftFill}
                          onChange={(e) => {
                            noFillRef.current = false;
                            setDraftNoFill(false);
                            setDraftFill(e.target.value);
                            scheduleStyle(hexToRgba(e.target.value), null, null);
                          }}
                          onBlur={(e) => {
                            if (!noFillRef.current) {
                              scheduleStyle(hexToRgba(e.target.value), null, null, true);
                            }
                          }}
                        />
                      </span>
                      <div style={{ minWidth: 0 }}>
                        <div className="color-chip-label">{t.fillColor}</div>
                        <div className="color-chip-hex">
                          {draftNoFill ? t.noColorBadge : draftFill.toUpperCase()}
                        </div>
                      </div>
                    </label>
                    <button
                      type="button"
                      data-tool="toggle-no-fill"
                      className={`no-color-btn ${draftNoFill ? "active" : ""}`}
                      onClick={() => {
                        const nextNone = !noFillRef.current;
                        noFillRef.current = nextNone;
                        setDraftNoFill(nextNone);
                        const [r, g, b] = hexToRgba(draftFill);
                        scheduleStyle([r, g, b, nextNone ? 0 : 255], null, null, true);
                      }}
                    >
                      <Ban size={12} />
                      <span>{t.noColorBtn}</span>
                    </button>
                  </div>

                  <div className="color-col">
                    <label className="color-chip">
                      <span className={`color-swatch-wrap ${draftNoStroke ? "is-none" : ""}`}>
                        <input
                          type="color"
                          aria-label={t.strokeColor}
                          value={draftStroke}
                          onChange={(e) => {
                            noStrokeRef.current = false;
                            setDraftNoStroke(false);
                            setDraftStroke(e.target.value);
                            const sw = draftStrokeWidth > 0 ? draftStrokeWidth : 1.5;
                            if (draftStrokeWidth <= 0) setDraftStrokeWidth(sw);
                            scheduleStyle(null, hexToRgba(e.target.value), sw);
                          }}
                          onBlur={(e) => {
                            if (!noStrokeRef.current) {
                              const sw = draftStrokeWidth > 0 ? draftStrokeWidth : 1.5;
                              scheduleStyle(null, hexToRgba(e.target.value), sw, true);
                            }
                          }}
                        />
                      </span>
                      <div style={{ minWidth: 0 }}>
                        <div className="color-chip-label">{t.strokeColor}</div>
                        <div className="color-chip-hex">
                          {draftNoStroke ? t.noColorBadge : draftStroke.toUpperCase()}
                        </div>
                      </div>
                    </label>
                    <button
                      type="button"
                      data-tool="toggle-no-stroke"
                      className={`no-color-btn ${draftNoStroke ? "active" : ""}`}
                      onClick={() => {
                        const nextNone = !noStrokeRef.current;
                        noStrokeRef.current = nextNone;
                        setDraftNoStroke(nextNone);
                        const [r, g, b] = hexToRgba(draftStroke);
                        if (nextNone) {
                          scheduleStyle(null, [r, g, b, 0], null, true);
                        } else {
                          const sw = draftStrokeWidth > 0 ? draftStrokeWidth : 1.5;
                          if (draftStrokeWidth <= 0) setDraftStrokeWidth(sw);
                          scheduleStyle(null, [r, g, b, 255], sw, true);
                        }
                      }}
                    >
                      <Ban size={12} />
                      <span>{t.noColorBtn}</span>
                    </button>
                  </div>
                </div>

                <div className="field-row">
                  <label>{t.strokeWidth}</label>
                  <input
                    type="number"
                    className="input"
                    min={0}
                    max={32}
                    step={0.5}
                    disabled={draftNoStroke}
                    style={{ opacity: draftNoStroke ? 0.55 : 1 }}
                    value={draftStrokeWidth}
                    onChange={(e) => {
                      const val = Math.max(0, Number(e.target.value) || 0);
                      setDraftStrokeWidth(val);
                      if (val === 0) {
                        noStrokeRef.current = true;
                        setDraftNoStroke(true);
                      }
                      scheduleStyle(null, null, val);
                    }}
                  />
                </div>

                {p.onStyleObjExt && (
                  <>
                    <div className="field-row">
                      <label>
                        {t.opacityLabel}: {draftOpacity}%
                      </label>
                      <input
                        type="range"
                        min={5}
                        max={100}
                        step={5}
                        value={draftOpacity}
                        onChange={(e) => {
                          const pct = Number(e.target.value);
                          setDraftOpacity(pct);
                          p.onStyleObjExt?.({
                            obj_indices: [selectedObj.index],
                            opacity: pct / 100,
                          });
                        }}
                      />
                    </div>
                    <div className="field-row">
                      <label>{t.lineStyleLabel}</label>
                      <select
                        data-tool="inspector-dash-select"
                        value={dashPresetValue(selectedObj.dash_pattern)}
                        onChange={(e) => applyDashPreset(e.target.value)}
                      >
                        <option value="solid">{t.dashSolid}</option>
                        <option value="dashed">{t.dashDashed}</option>
                        <option value="dotted">{t.dashDotted}</option>
                        <option value="dashdot">{t.dashDashDot}</option>
                      </select>
                    </div>
                    <div className="inspector-grid-2">
                      <div className="field-row">
                        <label>{t.lineCapLabel}</label>
                        <select
                          value={selectedObj.line_cap ?? 0}
                          onChange={(e) =>
                            p.onStyleObjExt?.({
                              obj_indices: [selectedObj.index],
                              line_cap: Number(e.target.value),
                            })
                          }
                        >
                          <option value={0}>{t.capButt}</option>
                          <option value={1}>{t.capRound}</option>
                          <option value={2}>{t.capSquare}</option>
                        </select>
                      </div>
                      <div className="field-row">
                        <label>{t.lineJoinLabel}</label>
                        <select
                          value={selectedObj.line_join ?? 0}
                          onChange={(e) =>
                            p.onStyleObjExt?.({
                              obj_indices: [selectedObj.index],
                              line_join: Number(e.target.value),
                            })
                          }
                        >
                          <option value={0}>{t.joinMiter}</option>
                          <option value={1}>{t.joinRound}</option>
                          <option value={2}>{t.joinBevel}</option>
                        </select>
                      </div>
                    </div>
                  </>
                )}
              </div>

              <div className="inspector-card">
                <div className="inspector-card-title">
                  <Type size={14} />
                  <span>{t.shapeTextSection}</span>
                </div>
                <textarea
                  className="input shape-text-input"
                  data-tool="shape-text-input"
                  rows={2}
                  value={stText}
                  placeholder={t.shapeTextPlaceholder}
                  onChange={(e) => setStText(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
                      e.preventDefault();
                      void p.onSetShapeText?.(buildShapeSpec());
                    }
                  }}
                />
                <div className="floating-row" style={{ gap: 6, alignItems: "center" }}>
                  <select
                    data-tool="shape-text-font"
                    style={{ flex: 1, minWidth: 0 }}
                    value={stFont}
                    onChange={(e) => {
                      setStFont(e.target.value);
                      commitShapeTextIfNonEmpty({ font_family: e.target.value });
                    }}
                  >
                    {(p.fonts && p.fonts.length > 0
                      ? p.fonts
                      : [{ family: "Arial", has_bold: true, has_italic: true }]
                    ).map((f) => (
                      <option key={f.family} value={f.family}>
                        {f.family}
                      </option>
                    ))}
                  </select>
                  <input
                    type="number"
                    data-tool="shape-text-size"
                    className="input"
                    style={{ width: 56 }}
                    min={6}
                    max={144}
                    value={stSize}
                    onChange={(e) => {
                      const sz = Math.max(4, Number(e.target.value) || 14);
                      setStSize(sz);
                      commitShapeTextIfNonEmpty({ font_size: sz });
                    }}
                  />
                  <button
                    type="button"
                    data-tool="shape-text-bold"
                    className="icon-btn"
                    style={{
                      fontWeight: 700,
                      borderColor: stBold ? "var(--accent)" : undefined,
                    }}
                    onClick={() => {
                      const next = !stBold;
                      setStBold(next);
                      commitShapeTextIfNonEmpty({ bold: next });
                    }}
                  >
                    B
                  </button>
                  <button
                    type="button"
                    data-tool="shape-text-italic"
                    className="icon-btn"
                    style={{
                      fontStyle: "italic",
                      borderColor: stItalic ? "var(--accent)" : undefined,
                    }}
                    onClick={() => {
                      const next = !stItalic;
                      setStItalic(next);
                      commitShapeTextIfNonEmpty({ italic: next });
                    }}
                  >
                    I
                  </button>
                  <input
                    type="color"
                    data-tool="shape-text-color"
                    aria-label={t.shapeTextSection}
                    value={stColor}
                    onChange={(e) => {
                      setStColor(e.target.value);
                      commitShapeTextIfNonEmpty({ color_rgba: hexToRgba(e.target.value) });
                    }}
                  />
                </div>

                <div className="field-row">
                  <label>{t.alignHorizLabel}</label>
                  <div className="align-seg-group">
                    <button
                      type="button"
                      data-tool="shape-halign-left"
                      className={`align-seg-btn ${stHAlign === "left" ? "active" : ""}`}
                      onClick={() => {
                        setStHAlign("left");
                        commitShapeTextIfNonEmpty({ h_align: "left" });
                      }}
                    >
                      <AlignLeft size={13} />
                      <span>{t.alignLeft}</span>
                    </button>
                    <button
                      type="button"
                      data-tool="shape-halign-center"
                      className={`align-seg-btn ${stHAlign === "center" ? "active" : ""}`}
                      onClick={() => {
                        setStHAlign("center");
                        commitShapeTextIfNonEmpty({ h_align: "center" });
                      }}
                    >
                      <AlignCenter size={13} />
                      <span>{t.alignCenter}</span>
                    </button>
                    <button
                      type="button"
                      data-tool="shape-halign-right"
                      className={`align-seg-btn ${stHAlign === "right" ? "active" : ""}`}
                      onClick={() => {
                        setStHAlign("right");
                        commitShapeTextIfNonEmpty({ h_align: "right" });
                      }}
                    >
                      <AlignRight size={13} />
                      <span>{t.alignRight}</span>
                    </button>
                  </div>
                </div>

                <div className="field-row">
                  <label>{t.alignVertLabel}</label>
                  <div className="align-seg-group">
                    <button
                      type="button"
                      data-tool="shape-valign-top"
                      className={`align-seg-btn ${stVAlign === "top" ? "active" : ""}`}
                      onClick={() => {
                        setStVAlign("top");
                        commitShapeTextIfNonEmpty({ v_align: "top" });
                      }}
                    >
                      <ArrowUpToLine size={13} />
                      <span>{t.alignTop}</span>
                    </button>
                    <button
                      type="button"
                      data-tool="shape-valign-middle"
                      className={`align-seg-btn ${stVAlign === "middle" ? "active" : ""}`}
                      onClick={() => {
                        setStVAlign("middle");
                        commitShapeTextIfNonEmpty({ v_align: "middle" });
                      }}
                    >
                      <FoldVertical size={13} />
                      <span>{t.alignMiddle}</span>
                    </button>
                    <button
                      type="button"
                      data-tool="shape-valign-bottom"
                      className={`align-seg-btn ${stVAlign === "bottom" ? "active" : ""}`}
                      onClick={() => {
                        setStVAlign("bottom");
                        commitShapeTextIfNonEmpty({ v_align: "bottom" });
                      }}
                    >
                      <ArrowDownToLine size={13} />
                      <span>{t.alignBottom}</span>
                    </button>
                  </div>
                </div>

                <div className="inspector-btn-grid">
                  <button
                    type="button"
                    data-tool="shape-text-apply"
                    className="primary-btn inspector-action-btn"
                    onClick={() => void p.onSetShapeText?.(buildShapeSpec())}
                  >
                    <span>{t.applyShapeTextBtn}</span>
                  </button>
                  <button
                    type="button"
                    data-tool="shape-text-clear"
                    className="secondary-btn inspector-action-btn"
                    disabled={!stText.trim() && !selectedObj.shape_text?.text}
                    onClick={() => {
                      setStText("");
                      void p.onSetShapeText?.(buildShapeSpec({ text: "" }));
                    }}
                  >
                    <span>{t.clearShapeTextBtn}</span>
                  </button>
                </div>
              </div>
            </>
          )}

          <div className="inspector-card">
            <div className="inspector-card-title">
              <span>{t.actionsSection}</span>
            </div>
            <div className="inspector-btn-grid">
              <button
                type="button"
                className="secondary-btn inspector-action-btn"
                onClick={() => onReorderZ(true)}
              >
                <ArrowUp size={14} />
                <span>{t.bringFront}</span>
              </button>
              <button
                type="button"
                className="secondary-btn inspector-action-btn"
                onClick={() => onReorderZ(false)}
              >
                <ArrowDown size={14} />
                <span>{t.sendBack}</span>
              </button>
              {p.onReorderZStep && (
                <>
                  <button
                    type="button"
                    data-tool="inspector-z-forward"
                    className="secondary-btn inspector-action-btn"
                    onClick={() => p.onReorderZStep?.("forward")}
                  >
                    <ArrowUp size={13} />
                    <span>{t.bringForward}</span>
                  </button>
                  <button
                    type="button"
                    data-tool="inspector-z-backward"
                    className="secondary-btn inspector-action-btn"
                    onClick={() => p.onReorderZStep?.("backward")}
                  >
                    <ArrowDown size={13} />
                    <span>{t.sendBackward}</span>
                  </button>
                </>
              )}
            </div>
            {p.onDuplicateObjs && (
              <button
                type="button"
                className="secondary-btn inspector-action-btn"
                style={{ width: "100%", marginTop: 6 }}
                onClick={p.onDuplicateObjs}
              >
                <Copy size={14} />
                <span>{t.duplicateObjBtn}</span>
              </button>
            )}
            <button
              type="button"
              className="danger-btn inspector-danger-btn"
              onClick={onDeleteObj}
            >
              <Trash2 size={14} />
              <span>{t.delete}</span>
            </button>
          </div>
        </>
      )}

      {hasSearchPanelContent && (
        <div className="inspector-card search-results-card" data-tool="search-results-card">
          <div className="inspector-card-title">
            <Search size={14} />
            <span>
              {t.searchResultsHeader} (
              {searchScope === "all" ? allScopeTotalMatches : searchMatches.length})
            </span>
          </div>

          {p.onChangeSearchScope && (
            <div className="search-scope-bar" data-tool="inspector-search-scope">
              <button
                type="button"
                className={`search-scope-pill ${searchScope === "current" ? "active" : ""}`}
                data-tool="scope-current"
                onClick={() => p.onChangeSearchScope?.("current")}
              >
                {t.searchScopeCurrent}
              </button>
              <button
                type="button"
                className={`search-scope-pill ${searchScope === "all" ? "active" : ""}`}
                data-tool="scope-all"
                onClick={() => p.onChangeSearchScope?.("all")}
              >
                {t.searchScopeAll} ({openTabCount})
              </button>
            </div>
          )}

          {searchScope === "all" && allScopeDocsWithMatches.length >= 2 && (
            <div className="search-collapse-all-row">
              <button
                type="button"
                className="search-collapse-all-btn"
                onClick={() => {
                  const allCollapsed = allScopeDocsWithMatches.every(
                    (d) => collapsedSearchDocs[d.doc_id]
                  );
                  const next: Record<string, boolean> = {};
                  for (const d of allScopeDocsWithMatches) {
                    next[d.doc_id] = !allCollapsed;
                  }
                  setCollapsedSearchDocs(next);
                }}
              >
                {allScopeDocsWithMatches.every((d) => collapsedSearchDocs[d.doc_id])
                  ? t.expandAllBtn
                  : t.collapseAllBtn}
              </button>
            </div>
          )}

          {searchBusy && <div className="search-busy-row">{t.searchSearching}</div>}

          {searchOcrPages > 0 && (
            <div className="search-ocr-badge" data-tool="search-ocr-badge">
              <ScanText size={13} />
              <span>{t.searchOcrScannedBadge(searchOcrPages)}</span>
            </div>
          )}

          {searchSuggestions.length > 0 && (
            <div className="search-suggestions" data-tool="search-suggestions">
              <div className="search-suggestions-label">
                <Sparkles size={12} />
                <span>{t.searchSuggestionsLabel}</span>
              </div>
              <div className="search-suggestions-chips">
                {searchSuggestions.map((s) => (
                  <button
                    key={s.term}
                    type="button"
                    className="search-suggestion-chip"
                    data-tool="search-suggestion-chip"
                    onClick={() => p.onApplySuggestion?.(s.term)}
                  >
                    <span>{s.term}</span>
                    <span className="search-suggestion-count">{s.count}</span>
                  </button>
                ))}
              </div>
            </div>
          )}

          {searchScope === "all" ? (
            allScopeDocsWithMatches.length > 0 ? (
              <div className="inspector-list">
                {allScopeDocsWithMatches.map((dr) => {
                  const isCollapsed = !!collapsedSearchDocs[dr.doc_id];
                  return (
                    <div key={dr.doc_id} className="search-doc-group" data-tool="search-doc-group">
                      <button
                        type="button"
                        className="search-doc-group-head"
                        data-tool="search-doc-group-toggle"
                        data-doc-id={dr.doc_id}
                        aria-expanded={!isCollapsed}
                        onClick={() =>
                          setCollapsedSearchDocs((prev) => ({
                            ...prev,
                            [dr.doc_id]: !prev[dr.doc_id],
                          }))
                        }
                      >
                        <span className="search-doc-group-left">
                          {isCollapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
                          <span className="search-doc-group-name" title={dr.file_name}>
                            {dr.file_name}
                          </span>
                        </span>
                        <span className="search-doc-group-count">{dr.matches.length}</span>
                      </button>
                      {!isCollapsed &&
                        dr.matches.map((m, idx) => (
                          <div
                            key={`${dr.doc_id}-${idx}`}
                            className="inspector-list-item clickable"
                            data-tool="search-match-item"
                            data-doc-id={dr.doc_id}
                            onClick={() =>
                              p.onJumpToDocMatch
                                ? p.onJumpToDocMatch(dr.doc_id, m.page_index)
                                : onJumpToPage(m.page_index)
                            }
                          >
                            <div style={{ flex: 1, minWidth: 0 }}>
                              <div className="search-match-meta">
                                <span>
                                  {dr.doc_id.startsWith("md-") ? t.mdLineLabel : t.pageWord} {m.page_index + 1}
                                </span>
                                {m.from_ocr && (
                                  <span className="search-ocr-tag">{t.searchOcrTag}</span>
                                )}
                              </div>
                              <div style={{ fontSize: 12 }}>{m.snippet}</div>
                            </div>
                          </div>
                        ))}
                    </div>
                  );
                })}
              </div>
            ) : !searchBusy ? (
              <div className="search-empty-note">{t.searchNoDirectMatches}</div>
            ) : null
          ) : searchMatches.length > 0 ? (
            <div className="inspector-list">
              {searchMatches.map((m, idx) => (
                <div
                  key={idx}
                  className="inspector-list-item clickable"
                  data-tool="search-match-item"
                  onClick={() => onJumpToPage(m.page_index)}
                >
                  <div style={{ flex: 1, minWidth: 0 }}>
                    <div className="search-match-meta">
                      <span>
                        {doc.doc_id.startsWith("md-") ? t.mdLineLabel : t.pageWord} {m.page_index + 1}
                      </span>
                      {m.from_ocr && <span className="search-ocr-tag">{t.searchOcrTag}</span>}
                    </div>
                    <div style={{ fontSize: 12 }}>{m.snippet}</div>
                  </div>
                </div>
              ))}
            </div>
          ) : !searchBusy ? (
            <div className="search-empty-note">{t.searchNoDirectMatches}</div>
          ) : null}
        </div>
      )}

      {mode !== "crop" &&
        mode !== "redact" &&
        mode !== "annotate" &&
        mode !== "measure" &&
        !selectedObj &&
        !isMultiSelect &&
        !selectedAnnot &&
        !hasSearchPanelContent &&
        renderEmptyState()}
    </aside>
  );
});
