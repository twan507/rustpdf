import React, { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { ChevronDown } from "lucide-react";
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
import { RibbonBar, RibbonGroup } from "./RibbonGroup";
import { RibbonIcon, ToolLabel } from "./RibbonIcon";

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
              ["document", t.tabDocument],
              ["protect", t.tabProtect],
            ] as [RibbonTab, string][]
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              data-ribbon-tab={id}
              className={`ribbon-tab-btn ${!p.fileMenuOpen && p.activeTab === id ? "active" : ""}`}
              onClick={() => p.setActiveTab(id)}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {!p.collapsed && <RibbonBar>
        {/* Hand and Select stay first on every tab */}
        <RibbonGroup label={t.groupPointer}>
          <button
            type="button"
            data-tool="mode-hand"
            className={`tool-btn ${p.mode === "hand" ? "active" : ""}`}
            disabled={!hasDoc}
            onClick={() => p.setMode("hand")}
            title={t.modeHandTip}
          >
            <RibbonIcon name="hand" />
            <ToolLabel text={t.modeHand} />
          </button>
          <button
            type="button"
            data-tool="mode-view"
            className={`tool-btn ${p.mode === "view" ? "active" : ""}`}
            disabled={!hasDoc}
            onClick={() => p.setMode("view")}
            title={t.modeSelectTip}
          >
            <RibbonIcon name="select" />
            <ToolLabel text={t.modeSelect} />
          </button>
        </RibbonGroup>

        {p.activeTab === "home" && (
          <>
            <RibbonGroup label={t.groupFile}>
              <button type="button" data-tool="open-file" className="tool-btn" onClick={p.onOpen}>
                <RibbonIcon name="open" />
                <ToolLabel text={t.openFile} />
              </button>
              <button
                type="button"
                data-tool="export"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("export")}
              >
                <RibbonIcon name="export" />
                <ToolLabel text={t.exportBtn} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupZoom}>
              <button
                type="button"
                data-tool="zoom-100"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.setZoom(1.0)}
              >
                <RibbonIcon name="zoom100" />
                <ToolLabel text={t.zoomActual} />
              </button>
              <div className="tool-stack">
                <button
                  type="button"
                  data-tool="zoom-out"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.setZoom(Math.max(0.25, +(p.zoom - 0.15).toFixed(2)))}
                  title={t.zoomOut}
                >
                  <RibbonIcon name="zoomOut" />
                  <ToolLabel text={t.zoomOut} />
                </button>
                <button
                  type="button"
                  data-tool="zoom-in"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.setZoom(Math.min(8.0, +(p.zoom + 0.15).toFixed(2)))}
                  title={t.zoomIn}
                >
                  <RibbonIcon name="zoomIn" />
                  <ToolLabel text={t.zoomIn} />
                </button>
                <button
                  type="button"
                  data-tool="fit-width"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={p.onFitWidth}
                >
                  <RibbonIcon name="fitWidth" />
                  <ToolLabel text={t.fitWidth} />
                </button>
                <button
                  type="button"
                  data-tool="fit-page"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={p.onFitPage}
                >
                  <RibbonIcon name="fitPage" />
                  <ToolLabel text={t.fitPage} />
                </button>
              </div>
            </RibbonGroup>
            <RibbonGroup label={t.groupView}>
              <button
                type="button"
                data-tool="scroll-mode"
                className={`tool-btn ${p.scrollMode === "continuous" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleScrollMode}
                title={t.toggleScrollModeTip}
              >
                {p.scrollMode === "continuous" ? (
                  <RibbonIcon name="continuous" />
                ) : (
                  <RibbonIcon name="singlePage" />
                )}
                <ToolLabel
                  text={p.scrollMode === "continuous" ? t.scrollContinuous : t.scrollSingle}
                />
              </button>
              <button
                type="button"
                data-tool="toggle-reflow"
                className={`tool-btn ${p.reflowView ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleReflowView}
              >
                <RibbonIcon name="reflow" />
                <ToolLabel text={t.reflowBtn} />
              </button>
              <button
                type="button"
                data-tool="fullscreen-present"
                className={`tool-btn ${p.isFullscreen ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onToggleFullscreen}
                title={t.presentTip}
              >
                <RibbonIcon name="present" />
                <ToolLabel text={t.presentBtn} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupQuickEdit}>
              <button
                type="button"
                data-tool="home-edit-text"
                className={`tool-btn ${p.mode === "edit_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_text")}
              >
                <RibbonIcon name="editText" />
                <ToolLabel text={t.modeEditText} />
              </button>
              <button
                type="button"
                data-tool="home-add-text"
                className={`tool-btn ${p.mode === "add_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("add_text")}
              >
                <RibbonIcon name="addText" />
                <ToolLabel text={t.modeAddText} />
              </button>
              <button
                type="button"
                data-tool="home-highlight"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "highlight" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("highlight")}
              >
                <RibbonIcon name="highlight" />
                <ToolLabel text={t.annotHighlight} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupScan}>
              <button
                type="button"
                data-tool="open-scan-clean"
                className="tool-btn"
                disabled={!hasDoc}
                title={t.scanCleanTip}
                onClick={() => p.onOpenModal("scan_clean")}
              >
                <RibbonIcon name="scanClean" />
                <ToolLabel text={t.scanCleanBtn} />
              </button>
              <button
                type="button"
                data-tool="page-photo-scan"
                className="tool-btn"
                title={t.photoScanTip}
                onClick={() => p.onOpenModal("photo_scan")}
              >
                <RibbonIcon name="photoScan" />
                <ToolLabel text={t.photoScanBtn} />
              </button>
              <button
                type="button"
                data-tool="open-ocr"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("ocr")}
              >
                <RibbonIcon name="ocr" />
                <ToolLabel text={t.ocrBtn} />
              </button>
            </RibbonGroup>
          </>
        )}

        {p.activeTab === "edit" && (
          <>
            <RibbonGroup label={t.groupText}>
              <button
                type="button"
                data-tool="edit-text"
                className={`tool-btn ${p.mode === "edit_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_text")}
              >
                <RibbonIcon name="editText" />
                <ToolLabel text={t.modeEditText} />
              </button>
              <button
                type="button"
                data-tool="edit-paragraph"
                className={`tool-btn ${p.mode === "edit_paragraph" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_paragraph")}
              >
                <RibbonIcon name="editParagraph" />
                <ToolLabel text={t.modeEditParagraph} />
              </button>
              <button
                type="button"
                data-tool="split-text"
                className={`tool-btn ${p.mode === "split_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("split_text")}
              >
                <RibbonIcon name="splitText" />
                <ToolLabel text={t.modeSplitText} />
              </button>
              <button
                type="button"
                data-tool="add-text"
                className={`tool-btn ${p.mode === "add_text" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("add_text")}
              >
                <RibbonIcon name="addText" />
                <ToolLabel text={t.modeAddText} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupInsert}>
              <button
                type="button"
                data-tool="insert-image"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onInsertImage}
              >
                <RibbonIcon name="image" />
                <ToolLabel text={t.insertImage} />
              </button>
              <div className="tool-stack icons-only">
                <button
                  type="button"
                  data-tool="insert-rect"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={p.onInsertRect}
                >
                  <RibbonIcon name="rect" />
                  <ToolLabel text={t.insertRect} />
                </button>
                <button
                  type="button"
                  data-tool="insert-round-rect"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.onInsertShape?.("round_rect")}
                >
                  <RibbonIcon name="roundRect" />
                  <ToolLabel text={t.insertRoundRect} />
                </button>
                <button
                  type="button"
                  data-tool="insert-ellipse"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.onInsertShape?.("ellipse")}
                >
                  <RibbonIcon name="ellipse" />
                  <ToolLabel text={t.insertEllipse} />
                </button>
                <button
                  type="button"
                  data-tool="insert-line"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.onInsertShape?.("line")}
                >
                  <RibbonIcon name="line" />
                  <ToolLabel text={t.insertLine} />
                </button>
                <button
                  type="button"
                  data-tool="insert-arrow"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.onInsertShape?.("arrow")}
                >
                  <RibbonIcon name="arrow" />
                  <ToolLabel text={t.insertArrow} />
                </button>
              </div>
            </RibbonGroup>
            <RibbonGroup label={t.groupObject}>
              <button
                type="button"
                data-tool="edit-object"
                className={`tool-btn ${p.mode === "edit_object" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("edit_object")}
              >
                <RibbonIcon name="editObject" />
                <ToolLabel text={t.modeEditObject} />
              </button>
              <div className="tool-stack">
                <button
                  type="button"
                  data-tool="bring-front"
                  className="tool-btn"
                  disabled={!p.hasSelectedObj}
                  onClick={() => p.onReorderObjZ(true)}
                >
                  <RibbonIcon name="bringFront" />
                  <ToolLabel text={t.bringFront} />
                </button>
                <button
                  type="button"
                  data-tool="send-back"
                  className="tool-btn"
                  disabled={!p.hasSelectedObj}
                  onClick={() => p.onReorderObjZ(false)}
                >
                  <RibbonIcon name="sendBack" />
                  <ToolLabel text={t.sendBack} />
                </button>
              </div>
              <button
                type="button"
                data-tool="delete-obj"
                className="tool-btn"
                disabled={!p.hasSelectedObj}
                onClick={p.onDeleteSelectedObj}
              >
                <RibbonIcon name="trash" />
                <ToolLabel text={t.deleteObj} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupAlign}>
              <div className="tool-stack">
                <button
                  type="button"
                  data-tool="edit-toggle-rulers"
                  className={`tool-btn ${p.showRulers ? "active" : ""}`}
                  disabled={!hasDoc}
                  onClick={p.onToggleRulers}
                  title={t.rulersTip}
                >
                  <RibbonIcon name="rulers" />
                  <ToolLabel text={t.rulersBtn} />
                </button>
                <button
                  type="button"
                  data-tool="edit-toggle-grid"
                  className={`tool-btn ${p.showGrid ? "active" : ""}`}
                  disabled={!hasDoc}
                  onClick={p.onToggleGrid}
                  title={t.gridTip}
                >
                  <RibbonIcon name="grid" />
                  <ToolLabel text={t.gridBtn} />
                </button>
                <button
                  type="button"
                  data-tool="edit-toggle-snap-grid"
                  className={`tool-btn ${p.snapToGrid ? "active" : ""}`}
                  disabled={!hasDoc}
                  onClick={p.onToggleSnapGrid}
                  title={t.snapGridTip}
                >
                  <RibbonIcon name="snap" />
                  <ToolLabel text={t.snapGridBtn} />
                </button>
                {(p.guideCount ?? 0) > 0 && (
                  <button
                    type="button"
                    data-tool="clear-guides"
                    className="tool-btn"
                    disabled={!hasDoc}
                    onClick={p.onClearPageGuides}
                  >
                    <RibbonIcon name="eraser" />
                    <ToolLabel text={t.clearGuidesBtn} />
                  </button>
                )}
              </div>
            </RibbonGroup>
          </>
        )}

        {p.activeTab === "review" && (
          <>
            <RibbonGroup label={t.groupMarkup}>
              <button
                type="button"
                data-tool="annot-highlight"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "highlight" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("highlight")}
              >
                <RibbonIcon name="highlight" />
                <ToolLabel text={t.annotHighlight} />
              </button>
              <button
                type="button"
                data-tool="annot-underline"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "underline" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("underline")}
              >
                <RibbonIcon name="underline" />
                <ToolLabel text={t.annotUnderline} />
              </button>
              <button
                type="button"
                data-tool="annot-note"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "note" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("note")}
              >
                <RibbonIcon name="note" />
                <ToolLabel text={t.annotNote} />
              </button>
              <button
                type="button"
                data-tool="annot-arrow"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "arrow" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("arrow")}
              >
                <RibbonIcon name="arrow" />
                <ToolLabel text={t.annotArrow} />
              </button>
              <button
                type="button"
                data-tool="annot-stamp"
                className={`tool-btn ${p.mode === "annotate" && p.annotTool === "stamp" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectAnnotTool("stamp")}
              >
                <RibbonIcon name="stamp" />
                <ToolLabel text={t.annotStamp} />
              </button>
              <button
                type="button"
                data-tool="annot-flatten"
                className="tool-btn"
                title={t.annotFlattenTip}
                disabled={!hasDoc}
                onClick={p.onFlattenCurrent}
              >
                <RibbonIcon name="flatten" />
                <ToolLabel text={t.annotFlatten} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupMeasure}>
              <button
                type="button"
                data-tool="measure-distance"
                className={`tool-btn ${p.mode === "measure" && p.measureTool === "distance" && !p.calibratingScale ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectMeasureTool("distance")}
              >
                <RibbonIcon name="distance" />
                <ToolLabel text={t.measureDistance} />
              </button>
              <button
                type="button"
                data-tool="measure-area"
                className={`tool-btn ${p.mode === "measure" && p.measureTool === "area" && !p.calibratingScale ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => p.onSelectMeasureTool("area")}
              >
                <RibbonIcon name="area" />
                <ToolLabel text={t.measureArea} />
              </button>
              <button
                type="button"
                data-tool="measure-calibrate"
                className={`tool-btn ${p.calibratingScale ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={p.onStartCalibrate}
              >
                <RibbonIcon name="calibrate" />
                <ToolLabel text={t.measureCalibrate} />
              </button>
            </RibbonGroup>
          </>
        )}

        {p.activeTab === "page" && (
          <>
            <RibbonGroup label={t.groupPages}>
              <button
                type="button"
                data-tool="organize"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("organize")}
              >
                <RibbonIcon name="organize" />
                <ToolLabel text={t.organizeStudio} />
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
                  <RibbonIcon name="addPage" />
                  <ToolLabel text={t.addPageBtn} />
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
                <RibbonIcon name="deletePage" />
                <ToolLabel text={t.deletePageBtn} />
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
                <RibbonIcon name="blankPages" />
                <ToolLabel text={t.deleteBlankPagesBtn} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupRotate}>
              <div className="tool-stack">
                <button
                  type="button"
                  data-tool="rotate-left"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.onRotateCurrent(-1)}
                >
                  <RibbonIcon name="rotateLeft" />
                  <ToolLabel text={t.rotateLeft} />
                </button>
                <button
                  type="button"
                  data-tool="rotate-right"
                  className="tool-btn"
                  disabled={!hasDoc}
                  onClick={() => p.onRotateCurrent(1)}
                >
                  <RibbonIcon name="rotateRight" />
                  <ToolLabel text={t.rotateRight} />
                </button>
              </div>
              <button
                type="button"
                data-tool="auto-rotate"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={p.onAutoRotate}
              >
                <RibbonIcon name="autoRotate" />
                <ToolLabel text={t.autoRotate} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupPageSize}>
              <button
                type="button"
                data-tool="mode-crop"
                className={`tool-btn ${p.mode === "crop" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("crop")}
              >
                <RibbonIcon name="crop" />
                <ToolLabel text={t.modeCrop} />
              </button>
              <button
                type="button"
                data-tool="resize-page"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("resize_page")}
              >
                <RibbonIcon name="resizePage" />
                <ToolLabel text={t.resizePage} />
              </button>
              <button
                type="button"
                data-tool="split-page"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("split_page")}
              >
                <RibbonIcon name="splitPage" />
                <ToolLabel text={t.splitPage} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupPageMarks}>
              <button
                type="button"
                data-tool="page-numbers"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("page_numbers")}
              >
                <RibbonIcon name="pageNumbers" />
                <ToolLabel text={t.pageNumbers} />
              </button>
              <button
                type="button"
                data-tool="watermark"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("watermark")}
              >
                <RibbonIcon name="watermark" />
                <ToolLabel text={t.watermark} />
              </button>
            </RibbonGroup>
          </>
        )}

        {p.activeTab === "document" && (
          <>
            <RibbonGroup label={t.groupMergeSplit}>
              <button
                type="button"
                data-tool="merge"
                className="tool-btn"
                onClick={() => p.onOpenModal("merge")}
              >
                <RibbonIcon name="merge" />
                <ToolLabel text={t.mergeFiles} />
              </button>
              <button
                type="button"
                data-tool="combine-pages"
                className="tool-btn"
                title={t.combinePagesTip}
                onClick={() => p.onOpenModal("combine_pages")}
              >
                <RibbonIcon name="combinePages" />
                <ToolLabel text={t.combinePagesBtn} />
              </button>
              <button
                type="button"
                data-tool="split-file"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("split_file")}
              >
                <RibbonIcon name="splitFile" />
                <ToolLabel text={t.splitFile} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupImpose}>
              <button
                type="button"
                data-tool="nup"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("nup")}
              >
                <RibbonIcon name="nup" />
                <ToolLabel text={t.nupPages} />
              </button>
              <button
                type="button"
                data-tool="booklet"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("booklet")}
              >
                <RibbonIcon name="booklet" />
                <ToolLabel text={t.booklet} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupFileSize}>
              <button
                type="button"
                data-tool="compress"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("compress")}
              >
                <RibbonIcon name="compress" />
                <ToolLabel text={t.compressPdf} />
              </button>
            </RibbonGroup>
          </>
        )}

        {p.activeTab === "protect" && (
          <>
            <RibbonGroup label={t.groupSign}>
              <button
                type="button"
                data-tool="digital-sign"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("digital_sign")}
              >
                <RibbonIcon name="digitalSign" />
                <ToolLabel text={t.digitalSignBtn} />
              </button>
              <button
                type="button"
                data-tool="quick-sign"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("signature_pad")}
              >
                <RibbonIcon name="quickSign" />
                <ToolLabel text={t.annotInk} />
              </button>
              <button
                type="button"
                data-tool="verify-sig"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("verify_sig")}
              >
                <RibbonIcon name="verify" />
                <ToolLabel text={t.verifySigBtn} />
              </button>
            </RibbonGroup>
            <RibbonGroup label={t.groupProtect}>
              <button
                type="button"
                data-tool="mode-redact"
                className={`tool-btn ${p.mode === "redact" ? "active" : ""}`}
                disabled={!hasDoc}
                onClick={() => toggleMode("redact")}
              >
                <RibbonIcon name="redact" />
                <ToolLabel text={t.modeRedact} />
              </button>
              <button
                type="button"
                data-tool="protect-password"
                className="tool-btn"
                disabled={!hasDoc}
                onClick={() => p.onOpenModal("doc_info")}
              >
                <RibbonIcon name="password" />
                <ToolLabel text={t.docInfoBtn} />
              </button>
            </RibbonGroup>
          </>
        )}
      </RibbonBar>}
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
