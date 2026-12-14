import React, { memo, useState } from "react";
import {
  Bold,
  BookOpen,
  CheckSquare,
  Code2,
  Columns2,
  FileCode2,
  FileDown,
  FileOutput,
  FileText,
  Heading1,
  Heading2,
  ImagePlus,
  Italic,
  Link2,
  MessageSquareQuote,
  Presentation,
  RefreshCw,
  Scaling,
  Table2,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { strings, type Lang } from "../i18n/vi";
import type { MdViewMode } from "../types";
import type { MdFormatKind } from "./MarkdownEditor";

type MdRibbonTab = "markdown" | "export";

interface MarkdownRibbonProps {
  lang: Lang;
  fileMenuOpen: boolean;
  onToggleFileMenu: () => void;
  viewMode: MdViewMode;
  onChangeViewMode: (m: MdViewMode) => void;
  zoom: number;
  onZoomChange: (z: number) => void;
  isFullscreen: boolean;
  onToggleFullscreen: () => void;
  canReloadFromDisk: boolean;
  onReloadFromDisk: () => void;
  onInsertFormat: (kind: MdFormatKind) => void;
  onOpenExportModal: () => void;
  onQuickConvertToPdfTab: () => void;
  convertingPdf?: boolean;
  collapsed?: boolean;
}

export const MarkdownRibbon: React.FC<MarkdownRibbonProps> = memo(
  ({
    lang,
    fileMenuOpen,
    onToggleFileMenu,
    viewMode,
    onChangeViewMode,
    zoom,
    onZoomChange,
    isFullscreen,
    onToggleFullscreen,
    canReloadFromDisk,
    onReloadFromDisk,
    onInsertFormat,
    onOpenExportModal,
    onQuickConvertToPdfTab,
    convertingPdf = false,
    collapsed = false,
  }) => {
    const t = strings[lang];
    const [activeTab, setActiveTab] = useState<MdRibbonTab>("markdown");
    const canEditFormat = viewMode === "split" || viewMode === "source";

    return (
      <div className="ribbon">
        <div className="ribbon-tabs">
          <div className="ribbon-tab-list">
            <button
              type="button"
              data-tool="file-tab"
              className={`file-tab-btn ${fileMenuOpen ? "active" : ""}`}
              onClick={onToggleFileMenu}
            >
              {t.fileTab}
            </button>
            <button
              type="button"
              className={`ribbon-tab-btn ${!fileMenuOpen && activeTab === "markdown" ? "active" : ""}`}
              onClick={() => setActiveTab("markdown")}
            >
              {t.mdTabMain}
            </button>
            <button
              type="button"
              className={`ribbon-tab-btn ${!fileMenuOpen && activeTab === "export" ? "active" : ""}`}
              onClick={() => setActiveTab("export")}
            >
              {t.mdTabExport}
            </button>
          </div>
        </div>

        {!collapsed && (
          <div className="ribbon-bar">
            {activeTab === "markdown" && (
              <>
                <div className="ribbon-group">
                  <button
                    type="button"
                    className={`tool-btn ${viewMode === "reader" ? "active" : ""}`}
                    onClick={() => onChangeViewMode("reader")}
                    title={t.mdModeReaderTip}
                  >
                    <BookOpen size={17} />
                    <span>{t.mdModeReader}</span>
                  </button>
                  <button
                    type="button"
                    className={`tool-btn ${viewMode === "source" ? "active" : ""}`}
                    onClick={() => onChangeViewMode("source")}
                    title={t.mdModeSourceTip}
                  >
                    <FileCode2 size={17} />
                    <span>{t.mdModeSource}</span>
                  </button>
                  <button
                    type="button"
                    className={`tool-btn ${viewMode === "split" ? "active" : ""}`}
                    onClick={() => onChangeViewMode("split")}
                    title={t.mdModeSplitTip}
                  >
                    <Columns2 size={17} />
                    <span>{t.mdModeSplit}</span>
                  </button>
                  <button
                    type="button"
                    className={`tool-btn ${isFullscreen ? "active" : ""}`}
                    onClick={onToggleFullscreen}
                    title={t.presentTip}
                  >
                    <Presentation size={17} />
                    <span>{t.presentBtn}</span>
                  </button>
                </div>

                <div className="ribbon-group">
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={() => onZoomChange(Math.max(0.6, +(zoom - 0.1).toFixed(2)))}
                    title={t.zoomOut}
                  >
                    <ZoomOut size={17} />
                    <span>{t.zoomOut}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={() => onZoomChange(Math.min(2.2, +(zoom + 0.1).toFixed(2)))}
                    title={t.zoomIn}
                  >
                    <ZoomIn size={17} />
                    <span>{t.zoomIn}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={() => onZoomChange(1.0)}
                  >
                    <Scaling size={17} />
                    <span>{t.zoomActual}</span>
                  </button>
                </div>

                <div className="ribbon-group">
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("h1")}
                    title="Heading 1"
                  >
                    <Heading1 size={17} />
                    <span>H1</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("h2")}
                    title="Heading 2"
                  >
                    <Heading2 size={17} />
                    <span>H2</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("bold")}
                    title={t.mdFmtBold}
                  >
                    <Bold size={17} />
                    <span>{t.mdFmtBold}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("italic")}
                    title={t.mdFmtItalic}
                  >
                    <Italic size={17} />
                    <span>{t.mdFmtItalic}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("codeblock")}
                    title={t.mdFmtCode}
                  >
                    <Code2 size={17} />
                    <span>{t.mdFmtCode}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("task")}
                    title={t.mdFmtTask}
                  >
                    <CheckSquare size={17} />
                    <span>{t.mdFmtTask}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("table")}
                    title={t.mdFmtTable}
                  >
                    <Table2 size={17} />
                    <span>{t.mdFmtTable}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("callout")}
                    title={t.mdFmtCallout}
                  >
                    <MessageSquareQuote size={17} />
                    <span>{t.mdFmtCallout}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("link")}
                    title={t.mdFmtLink}
                  >
                    <Link2 size={17} />
                    <span>{t.mdFmtLink}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={!canEditFormat}
                    onClick={() => onInsertFormat("image")}
                    title={t.mdFmtImage}
                  >
                    <ImagePlus size={17} />
                    <span>{t.mdFmtImage}</span>
                  </button>
                </div>

                <div className="ribbon-group">
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={onOpenExportModal}
                    title={t.mdExportPdfTip}
                  >
                    <FileDown size={17} />
                    <span>{t.mdExportPdfBtn}</span>
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={convertingPdf}
                    onClick={onQuickConvertToPdfTab}
                    title={t.mdOpenAsPdfTabTip}
                  >
                    <FileOutput size={17} />
                    <span>{t.mdOpenAsPdfTabBtn}</span>
                  </button>
                </div>
              </>
            )}

            {activeTab === "export" && (
              <div className="ribbon-group">
                <button
                  type="button"
                  className="tool-btn"
                  onClick={onOpenExportModal}
                >
                  <FileDown size={17} />
                  <span>{t.mdExportPdfBtn}</span>
                </button>
                <button
                  type="button"
                  className="tool-btn"
                  disabled={convertingPdf}
                  onClick={onQuickConvertToPdfTab}
                >
                  <FileOutput size={17} />
                  <span>{t.mdOpenAsPdfTabBtn}</span>
                </button>
                <button
                  type="button"
                  className="tool-btn"
                  disabled={!canReloadFromDisk}
                  onClick={onReloadFromDisk}
                >
                  <RefreshCw size={17} />
                  <span>{t.mdReloadBtn}</span>
                </button>
                <button
                  type="button"
                  className="tool-btn"
                  onClick={() => onChangeViewMode("reader")}
                >
                  <FileText size={17} />
                  <span>{t.mdModeReader}</span>
                </button>
              </div>
            )}
          </div>
        )}
      </div>
    );
  }
);

MarkdownRibbon.displayName = "MarkdownRibbon";
