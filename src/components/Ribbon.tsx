import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import {
  AlignLeft,
  ArrowDown,
  ArrowUp,
  ArrowUpRight,
  BadgeCheck,
  BookOpen,
  Camera,
  ChevronDown,
  Circle,
  Compass,
  CopyPlus,
  Crop,
  Eraser,
  FileArchive,
  FileMinus2,
  FileOutput,
  FilePlus2,
  FileText,
  FileX2,
  Files,
  FolderOpen,
  GalleryVertical,
  Grid2x2,
  Grid3x3,
  Hand,
  Hash,
  Highlighter,
  ImagePlus,
  Layers,
  LayoutGrid,
  Lock,
  Magnet,
  Maximize2,
  Minus,
  MousePointer2,
  MoveHorizontal,
  PenTool,
  Pilcrow,
  Presentation,
  RotateCcw,
  RotateCw,
  Ruler,
  Scaling,
  ScanLine,
  ScanText,
  Scissors,
  ShieldCheck,
  Sparkles,
  Square,
  SquareDashedMousePointer,
  Stamp,
  StickyNote,
  TextCursorInput,
  Trash2,
  Type,
  Underline,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import type {
  AnnotTool,
  DocInfo,
  InteractionMode,
  MeasureTool,
  ModalKind,
  RibbonTab,
  ScrollMode,
} from "../types";
import { strings, type Lang } from "../i18n/vi";

interface RibbonProps {
  lang: Lang;
  doc: DocInfo | null;
  activeTab: RibbonTab;
  setActiveTab: (t: RibbonTab) => void;
  fileMenuOpen: boolean;
  onToggleFileMenu: () => void;
  mode: InteractionMode;
  setMode: (m: InteractionMode) => void;
  annotTool: AnnotTool;
  onSelectAnnotTool: (tool: AnnotTool) => void;
  measureTool: MeasureTool;
  onSelectMeasureTool: (tool: MeasureTool) => void;
  calibratingScale: boolean;
  onStartCalibrate: () => void;
  onFlattenCurrent: () => void;
  scrollMode: ScrollMode;
  onToggleScrollMode: () => void;
  isFullscreen?: boolean;
  onToggleFullscreen?: () => void;
  zoom: number;
  setZoom: (z: number) => void;
  onFitWidth: () => void;
  onFitPage: () => void;
  onOpen: () => void;
  onRotateCurrent: (delta: number) => void;
  onAutoRotate: () => void;
  onInsertBlankPage: (position: "after" | "before") => void;
  onDeleteCurrentPage: () => void;
  onInsertImage: () => void;
  onInsertRect: () => void;
  onInsertShape?: (kind: "rect" | "round_rect" | "ellipse" | "line" | "arrow") => void;
  onDeleteSelectedObj: () => void;
  onReorderObjZ: (toFront: boolean) => void;
  hasSelectedObj: boolean;
  onOpenModal: (m: ModalKind) => void;
  reflowView?: boolean;
  onToggleReflowView?: () => void;
  showRulers?: boolean;
  onToggleRulers?: () => void;
  showGrid?: boolean;
  onToggleGrid?: () => void;
  snapToGrid?: boolean;
  onToggleSnapGrid?: () => void;
  guideCount?: number;
  onClearPageGuides?: () => void;
  collapsed?: boolean;
}

export const Ribbon: React.FC<RibbonProps> = React.memo((p) => {
  const t = strings[p.lang];
  const hasDoc = !!p.doc;
  const canDeletePage = hasDoc && (p.doc?.page_count ?? 0) > 1;
  const toggleMode = (target: InteractionMode) => p.setMode(p.mode === target ? "view" : target);

  const [addPageMenuOpen, setAddPageMenuOpen] = useState(false);
  const [addPageMenuPos, setAddPageMenuPos] = useState<{ left: number; top: number } | null>(null);
  const addPageSplitRef = useRef<HTMLDivElement | null>(null);
  const addPageMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!hasDoc || p.activeTab !== "page" || p.collapsed || p.fileMenuOpen) {
      setAddPageMenuOpen(false);
    }
  }, [hasDoc, p.activeTab, p.collapsed, p.fileMenuOpen]);

  useEffect(() => {
    if (!addPageMenuOpen) return;
    const close = () => setAddPageMenuOpen(false);
    const onMouseDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (
        (target && addPageSplitRef.current?.contains(target)) ||
        (target && addPageMenuRef.current?.contains(target))
      ) {
        return;
      }
      close();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        close();
      }
    };
    window.addEventListener("mousedown", onMouseDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("mousedown", onMouseDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  }, [addPageMenuOpen]);

  const toggleAddPageMenu = () => {
    if (!hasDoc) return;
    setAddPageMenuOpen((open) => {
      if (open) return false;
      const rect = addPageSplitRef.current?.getBoundingClientRect();
      if (rect) {
        const menuW = 228;
        const left = Math.max(8, Math.min(rect.left, window.innerWidth - menuW - 8));
        setAddPageMenuPos({ left, top: rect.bottom + 4 });
      }
      return true;
    });
  };

  return (
    <div className="ribbon">
      <div className="ribbon-tabs">
        <div className="ribbon-tab-list">
          <button
            type="button"
            data-tool="file-tab"
            className={`file-tab-btn ${p.fileMenuOpen ? "active" : ""}`}
            onClick={p.onToggleFileMenu}
          >
            {t.fileTab}
          </button>

          {(
            [
              ["home", t.tabHome],
              ["edit", t.tabEdit],
              ["review", t.tabReview],
              ["page", t.tabPage],
              ["impose", t.tabImpose],
              ["protect", t.tabProtect],
            ] as [RibbonTab, string][]
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              className={`ribbon-tab-btn ${!p.fileMenuOpen && p.activeTab === id ? "active" : ""}`}
              onClick={() => p.setActiveTab(id)}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {!p.collapsed && <div className="ribbon-bar">
        {/* Persistent Hand & Select viewing modes pinned on every Ribbon tab */}
        <div className="ribbon-group ribbon-group-modes">
          <button
            type="button"
            data-tool="mode-hand"
            className={`tool-btn ${p.mode === "hand" ? "active" : ""}`}
            disabled={!hasDoc}
            onClick={() => p.setMode("hand")}
            title={t.modeHandTip}
          >
            <Hand size={17} />
            <span>{t.modeHand}</span>
          </button>
          <button
            type="button"
            data-tool="mode-view"
            className={`tool-btn ${p.mode === "view" ? "active" : ""}`}
            disabled={!hasDoc}
            onClick={() => p.setMode("view")}
            title={t.modeSelectTip}
          >
            <MousePointer2 size={17} />
            <span>{t.modeSelect}</span>
          </button>
        </div>

        {p.activeTab === "home" && (
          <>
            <div className="ribbon-group">
              <button
                type="button"
                data-tool="zoom-out"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.setZoom(Math.max(0.25, +(p.zoom - 0.15).toFixed(2)))}
                title={t.zoomOut}
              >
                <ZoomOut size={17} />
                <span>{t.zoomOut}</span>
              </button>
              <button
                type="button"
                data-tool="zoom-in"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.setZoom(Math.min(8.0, +(p.zoom + 0.15).toFixed(2)))}
                title={t.zoomIn}
              >
                <ZoomIn size={17} />
                <span>{t.zoomIn}</span>
              </button>
              <button
                type="button"
                data-tool="fit-width"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onFitWidth}
              >
                <MoveHorizontal size={17} />
                <span>{t.fitWidth}</span>
              </button>
              <button
                type="button"
                data-tool="fit-page"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onFitPage}
              >
                <Maximize2 size={17} />
                <span>{t.fitPage}</span>
              </button>
              <button
                type="button"
                data-tool="zoom-100"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.setZoom(1.0)}
              >
                <Scaling size={17} />
                <span>{t.zoomActual}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="scroll-mode"
                className={`tool-btn ${p.scrollMode === "continuous" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleScrollMode}
                title={t.toggleScrollModeTip}
              >
                {p.scrollMode === "continuous" ? (
                  <GalleryVertical size={17} />
                ) : (
                  <FileText size={17} />
                )}
                <span>
                  {p.scrollMode === "continuous" ? t.scrollContinuous : t.scrollSingle}
                </span>
              </button>
              <button
                type="button"
                data-tool="fullscreen-present"
                className={`tool-btn ${p.isFullscreen ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleFullscreen}
                title={t.presentTip}
              >
                <Presentation size={17} />
                <span>{t.presentBtn}</span>
              </button>
              <button
                type="button"
                data-tool="rotate-left"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onRotateCurrent(-1)}
              >
                <RotateCcw size={17} />
                <span>{t.rotateLeft}</span>
              </button>
              <button
                type="button"
                data-tool="rotate-right"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onRotateCurrent(1)}
              >
                <RotateCw size={17} />
                <span>{t.rotateRight}</span>
              </button>
              <button
                type="button"
                data-tool="auto-rotate"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onAutoRotate}
              >
                <Sparkles size={17} />
                <span>{t.autoRotate}</span>
              </button>
              <button
                type="button"
                data-tool="toggle-reflow"
                className={`tool-btn ${p.reflowView ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleReflowView}
              >
                <AlignLeft size={17} />
                <span>{t.reflowBtn}</span>
              </button>
              <button
                type="button"
                data-tool="open-ocr"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("ocr")}
              >
                <ScanText size={17} />
                <span>{t.ocrBtn}</span>
              </button>
              <button
                type="button"
                data-tool="open-scan-clean"
                className="tool-btn"
                disabled={!hasDoc}
                title={t.scanCleanTip}
                onClick={() => p.onOpenModal("scan_clean")}
              >
                <ScanLine size={17} />
                <span>{t.scanCleanBtn}</span>
              </button>
              <button
                type="button"
                data-tool="toggle-rulers"
                className={`tool-btn ${p.showRulers ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleRulers}
                title={t.rulersTip}
              >
                <Ruler size={17} />
                <span>{t.rulersBtn}</span>
              </button>
              <button
                type="button"
                data-tool="toggle-grid"
                className={`tool-btn ${p.showGrid ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleGrid}
                title={t.gridTip}
              >
                <Grid3x3 size={17} />
                <span>{t.gridBtn}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="home-edit-text"
                className={`tool-btn ${p.mode === "edit_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_text")}
              >
                <Type size={17} />
                <span>{t.modeEditText}</span>
              </button>
              <button
                type="button"
                data-tool="home-edit-object"
                className={`tool-btn ${p.mode === "edit_object" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_object")}
              >
                <SquareDashedMousePointer size={17} />
                <span>{t.modeEditObject}</span>
              </button>
              <button
                type="button"
                data-tool="home-add-text"
                className={`tool-btn ${p.mode === "add_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("add_text")}
              >
                <TextCursorInput size={17} />
                <span>{t.modeAddText}</span>
              </button>
              <button
                type="button"
                data-tool="home-highlight"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "highlight" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("highlight")}
              >
                <Highlighter size={17} />
                <span>{t.annotHighlight}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button type="button" data-tool="open-file" className="tool-btn" onClick={p.onOpen}>
                <FolderOpen size={17} />
                <span>{t.openFile}</span>
              </button>
              <button
                type="button"
                data-tool="export"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("export")}
              >
                <FileOutput size={17} />
                <span>{t.exportBtn}</span>
              </button>
              <button
                type="button"
                data-tool="doc-info"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("doc_info")}
              >
                <ShieldCheck size={17} />
                <span>{t.docInfoBtn}</span>
              </button>
            </div>
          </>
        )}

        {p.activeTab === "edit" && (
          <>
            <div className="ribbon-group">
              <button
                type="button"
                data-tool="edit-object"
                className={`tool-btn ${p.mode === "edit_object" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_object")}
              >
                <SquareDashedMousePointer size={17} />
                <span>{t.modeEditObject}</span>
              </button>
              <button
                type="button"
                data-tool="edit-text"
                className={`tool-btn ${p.mode === "edit_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_text")}
              >
                <Type size={17} />
                <span>{t.modeEditText}</span>
              </button>
              <button
                type="button"
                data-tool="split-text"
                className={`tool-btn ${p.mode === "split_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("split_text")}
              >
                <Scissors size={17} />
                <span>{t.modeSplitText}</span>
              </button>
              <button
                type="button"
                data-tool="edit-paragraph"
                className={`tool-btn ${p.mode === "edit_paragraph" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_paragraph")}
              >
                <Pilcrow size={17} />
                <span>{t.modeEditParagraph}</span>
              </button>
              <button
                type="button"
                data-tool="edit-ocr"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("ocr")}
              >
                <ScanText size={17} />
                <span>{t.ocrBtn}</span>
              </button>
              <button
                type="button"
                data-tool="add-text"
                className={`tool-btn ${p.mode === "add_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("add_text")}
              >
                <TextCursorInput size={17} />
                <span>{t.modeAddText}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="insert-image"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onInsertImage}
              >
                <ImagePlus size={17} />
                <span>{t.insertImage}</span>
              </button>
              <button
                type="button"
                data-tool="insert-rect"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onInsertRect}
              >
                <Square size={17} />
                <span>{t.insertRect}</span>
              </button>
              <button
                type="button"
                data-tool="insert-round-rect"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onInsertShape?.("round_rect")}
              >
                <Square size={16} strokeWidth={1.7} />
                <span>{t.insertRoundRect}</span>
              </button>
              <button
                type="button"
                data-tool="insert-ellipse"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onInsertShape?.("ellipse")}
              >
                <Circle size={17} />
                <span>{t.insertEllipse}</span>
              </button>
              <button
                type="button"
                data-tool="insert-line"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onInsertShape?.("line")}
              >
                <Minus size={17} />
                <span>{t.insertLine}</span>
              </button>
              <button
                type="button"
                data-tool="insert-arrow"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onInsertShape?.("arrow")}
              >
                <ArrowUpRight size={17} />
                <span>{t.insertArrow}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="bring-front"
                className="tool-btn"
                disabled={!p.hasSelectedObj}
                onClick={() => p.onReorderObjZ(true)}
              >
                <ArrowUp size={17} />
                <span>{t.bringFront}</span>
              </button>
              <button
                type="button"
                data-tool="send-back"
                className="tool-btn"
                disabled={!p.hasSelectedObj}
                onClick={() => p.onReorderObjZ(false)}
              >
                <ArrowDown size={17} />
                <span>{t.sendBack}</span>
              </button>
              <button
                type="button"
                data-tool="delete-obj"
                className="tool-btn"
                disabled={!p.hasSelectedObj}
                onClick={p.onDeleteSelectedObj}
              >
                <Trash2 size={17} />
                <span>{t.deleteObj}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="edit-toggle-rulers"
                className={`tool-btn ${p.showRulers ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleRulers}
                title={t.rulersTip}
              >
                <Ruler size={17} />
                <span>{t.rulersBtn}</span>
              </button>
              <button
                type="button"
                data-tool="edit-toggle-grid"
                className={`tool-btn ${p.showGrid ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleGrid}
                title={t.gridTip}
              >
                <Grid3x3 size={17} />
                <span>{t.gridBtn}</span>
              </button>
              <button
                type="button"
                data-tool="edit-toggle-snap-grid"
                className={`tool-btn ${p.snapToGrid ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleSnapGrid}
                title={t.snapGridTip}
              >
                <Magnet size={17} />
                <span>{t.snapGridBtn}</span>
              </button>
              {(p.guideCount ?? 0) > 0 && (
                <button
                  type="button"
                  data-tool="clear-guides"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={p.onClearPageGuides}
                >
                  <Eraser size={17} />
                  <span>{t.clearGuidesBtn}</span>
                </button>
              )}
            </div>
          </>
        )}

        {p.activeTab === "review" && (
          <>
            <div className="ribbon-group">
              <button
                type="button"
                data-tool="annot-highlight"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "highlight" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("highlight")}
              >
                <Highlighter size={17} />
                <span>{t.annotHighlight}</span>
              </button>
              <button
                type="button"
                data-tool="annot-underline"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "underline" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("underline")}
              >
                <Underline size={17} />
                <span>{t.annotUnderline}</span>
              </button>
              <button
                type="button"
                data-tool="annot-note"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "note" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("note")}
              >
                <StickyNote size={17} />
                <span>{t.annotNote}</span>
              </button>
              <button
                type="button"
                data-tool="annot-arrow"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "arrow" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("arrow")}
              >
                <ArrowUpRight size={17} />
                <span>{t.annotArrow}</span>
              </button>
              <button
                type="button"
                data-tool="annot-stamp"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "stamp" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("stamp")}
              >
                <Stamp size={17} />
                <span>{t.annotStamp}</span>
              </button>
              <button
                type="button"
                data-tool="annot-flatten"
                className="tool-btn"
                title={t.annotFlattenTip}
                disabled={!hasDoc}
                onClick={p.onFlattenCurrent}
              >
                <Layers size={17} />
                <span>{t.annotFlatten}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="measure-distance"
                className={`tool-btn ${p.mode === "measure" && p.measureTool === "distance" && !p.calibratingScale ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectMeasureTool("distance")}
              >
                <Ruler size={17} />
                <span>{t.measureDistance}</span>
              </button>
              <button
                type="button"
                data-tool="measure-area"
                className={`tool-btn ${p.mode === "measure" && p.measureTool === "area" && !p.calibratingScale ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectMeasureTool("area")}
              >
                <Square size={17} />
                <span>{t.measureArea}</span>
              </button>
              <button
                type="button"
                data-tool="measure-calibrate"
                className={`tool-btn ${p.calibratingScale ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onStartCalibrate}
              >
                <Compass size={17} />
                <span>{t.measureCalibrate}</span>
              </button>
            </div>
          </>
        )}

        {p.activeTab === "page" && (
          <>
            <div className="ribbon-group">
              <button
                type="button"
                data-tool="organize"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("organize")}
              >
                <LayoutGrid size={17} />
                <span>{t.organizeStudio}</span>
              </button>
              <div className="tool-split" ref={addPageSplitRef}>
                <button
                  type="button"
                  data-tool="add-page"
                  className="tool-btn tool-split-main"
                  disabled={!hasDoc}
                  title={t.addPageTip}
                  onClick={() => {
                    setAddPageMenuOpen(false);
                    p.onInsertBlankPage("after");
                  }}
                >
                  <FilePlus2 size={17} />
                  <span>{t.addPageBtn}</span>
                </button>
                <button
                  type="button"
                  data-tool="add-page-menu-btn"
                  className={`tool-btn tool-split-arrow ${addPageMenuOpen ? "active" : ""}`}
                  disabled={!hasDoc}
                  title={t.addPageMenuTip}
                  aria-label={t.addPageMenuTip}
                  aria-haspopup="menu"
                  aria-expanded={addPageMenuOpen}
                  onClick={toggleAddPageMenu}
                >
                  <ChevronDown size={13} />
                </button>
              </div>
              <button
                type="button"
                data-tool="delete-page"
                className="tool-btn"
                disabled={!canDeletePage}
                title={t.deletePageTip}
                onClick={() => {
                  setAddPageMenuOpen(false);
                  p.onDeleteCurrentPage();
                }}
              >
                <FileMinus2 size={17} />
                <span>{t.deletePageBtn}</span>
              </button>
              <button
                type="button"
                data-tool="blank-pages"
                className="tool-btn"
                disabled={!hasDoc}
                title={t.deleteBlankPagesTip}
                onClick={() => {
                  setAddPageMenuOpen(false);
                  p.onOpenModal("blank_pages");
                }}
              >
                <FileX2 size={17} />
                <span>{t.deleteBlankPagesBtn}</span>
              </button>
              <button
                type="button"
                data-tool="mode-crop"
                className={`tool-btn ${p.mode === "crop" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("crop")}
              >
                <Crop size={17} />
                <span>{t.modeCrop}</span>
              </button>
              <button
                type="button"
                data-tool="split-page"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("split_page")}
              >
                <Scissors size={17} />
                <span>{t.splitPage}</span>
              </button>
              <button
                type="button"
                data-tool="resize-page"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("resize_page")}
              >
                <Scaling size={17} />
                <span>{t.resizePage}</span>
              </button>
              <button
                type="button"
                data-tool="page-scan-clean"
                className="tool-btn"
                disabled={!hasDoc}
                title={t.scanCleanTip}
                onClick={() => p.onOpenModal("scan_clean")}
              >
                <ScanLine size={17} />
                <span>{t.scanCleanBtn}</span>
              </button>
              <button
                type="button"
                data-tool="page-photo-scan"
                className="tool-btn"
                title={t.photoScanTip}
                onClick={() => p.onOpenModal("photo_scan")}
              >
                <Camera size={17} />
                <span>{t.photoScanBtn}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="split-file"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("split_file")}
              >
                <Scissors size={17} />
                <span>{t.splitFile}</span>
              </button>
              <button
                type="button"
                data-tool="merge"
                className="tool-btn"
                onClick={() => p.onOpenModal("merge")}
              >
                <Files size={17} />
                <span>{t.mergeFiles}</span>
              </button>
              <button
                type="button"
                data-tool="combine-pages"
                className="tool-btn"
                title={t.combinePagesTip}
                onClick={() => p.onOpenModal("combine_pages")}
              >
                <CopyPlus size={17} />
                <span>{t.combinePagesBtn}</span>
              </button>
              <button
                type="button"
                data-tool="compress"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("compress")}
              >
                <FileArchive size={17} />
                <span>{t.compressPdf}</span>
              </button>
            </div>
          </>
        )}

        {p.activeTab === "impose" && (
          <>
            <div className="ribbon-group">
              <button
                type="button"
                data-tool="nup"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("nup")}
              >
                <Grid2x2 size={17} />
                <span>{t.nupPages}</span>
              </button>
              <button
                type="button"
                data-tool="booklet"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("booklet")}
              >
                <BookOpen size={17} />
                <span>{t.booklet}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="page-numbers"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("page_numbers")}
              >
                <Hash size={17} />
                <span>{t.pageNumbers}</span>
              </button>
              <button
                type="button"
                data-tool="watermark"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("watermark")}
              >
                <Stamp size={17} />
                <span>{t.watermark}</span>
              </button>
            </div>
          </>
        )}

        {p.activeTab === "protect" && (
          <>
            <div className="ribbon-group">
              <button
                type="button"
                data-tool="digital-sign"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("digital_sign")}
              >
                <BadgeCheck size={17} />
                <span>{t.digitalSignBtn}</span>
              </button>
              <button
                type="button"
                data-tool="quick-sign"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("signature_pad")}
              >
                <PenTool size={17} />
                <span>{t.annotInk}</span>
              </button>
              <button
                type="button"
                data-tool="verify-sig"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("verify_sig")}
              >
                <ShieldCheck size={17} />
                <span>{t.verifySigBtn}</span>
              </button>
            </div>

            <div className="ribbon-group">
              <button
                type="button"
                data-tool="mode-redact"
                className={`tool-btn ${p.mode === "redact" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("redact")}
              >
                <Eraser size={17} />
                <span>{t.modeRedact}</span>
              </button>
              <button
                type="button"
                data-tool="protect-password"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("doc_info")}
              >
                <Lock size={17} />
                <span>{t.docInfoBtn}</span>
              </button>
            </div>
          </>
        )}
      </div>}
      {addPageMenuOpen &&
        addPageMenuPos &&
        typeof document !== "undefined" &&
        createPortal(
          <div
            ref={addPageMenuRef}
            className="tab-context-menu ribbon-dropdown-menu"
            data-tool="add-page-menu"
            role="menu"
            style={{ left: addPageMenuPos.left, top: addPageMenuPos.top }}
            onMouseDown={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              className="tab-context-item"
              data-tool="add-page-after"
              role="menuitem"
              onClick={() => {
                setAddPageMenuOpen(false);
                p.onInsertBlankPage("after");
              }}
            >
              {t.addPageAfter}
            </button>
            <button
              type="button"
              className="tab-context-item"
              data-tool="add-page-before"
              role="menuitem"
              onClick={() => {
                setAddPageMenuOpen(false);
                p.onInsertBlankPage("before");
              }}
            >
              {t.addPageBefore}
            </button>
          </div>,
          document.body
        )}
    </div>
  );
});
