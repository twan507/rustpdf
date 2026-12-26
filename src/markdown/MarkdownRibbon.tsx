import React, { memo, useState } from "react";
import { Bold, CheckSquare, Code2, Heading1, Heading2, Italic, Link2, MessageSquareQuote, Table2 } from "lucide-react";
import { strings, type Lang } from "../i18n/vi";
import { RibbonBar, RibbonGroup } from "../components/RibbonGroup";
import { RibbonIcon, ToolLabel } from "../components/RibbonIcon";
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
          <RibbonBar>
            {activeTab === "markdown" && (
              <>
                <RibbonGroup label={t.groupView}>
                  <button
                    type="button"
                    className={`tool-btn ${viewMode === "reader" ? "active" : ""}`}
                    onClick={() => onChangeViewMode("reader")}
                    title={t.mdModeReaderTip}
                  >
                    <RibbonIcon name="booklet" />
                    <ToolLabel text={t.mdModeReader} />
                  </button>
                  <button
                    type="button"
                    className={`tool-btn ${viewMode === "source" ? "active" : ""}`}
                    onClick={() => onChangeViewMode("source")}
                    title={t.mdModeSourceTip}
                  >
                    <RibbonIcon name="source" />
                    <ToolLabel text={t.mdModeSource} />
                  </button>
                  <button
                    type="button"
                    className={`tool-btn ${viewMode === "split" ? "active" : ""}`}
                    onClick={() => onChangeViewMode("split")}
                    title={t.mdModeSplitTip}
                  >
                    <RibbonIcon name="sideBySide" />
                    <ToolLabel text={t.mdModeSplit} />
                  </button>
                  <button
                    type="button"
                    className={`tool-btn ${isFullscreen ? "active" : ""}`}
                    onClick={onToggleFullscreen}
                    title={t.presentTip}
                  >
                    <RibbonIcon name="present" />
                    <ToolLabel text={t.presentBtn} />
                  </button>
                </RibbonGroup>

                <RibbonGroup label={t.groupZoom}>
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={() => onZoomChange(Math.max(0.6, +(zoom - 0.1).toFixed(2)))}
                    title={t.zoomOut}
                  >
                    <RibbonIcon name="zoomOut" />
                    <ToolLabel text={t.zoomOut} />
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={() => onZoomChange(Math.min(2.2, +(zoom + 0.1).toFixed(2)))}
                    title={t.zoomIn}
                  >
                    <RibbonIcon name="zoomIn" />
                    <ToolLabel text={t.zoomIn} />
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={() => onZoomChange(1.0)}
                  >
                    <RibbonIcon name="zoom100" />
                    <ToolLabel text={t.zoomActual} />
                  </button>
                </RibbonGroup>

                <RibbonGroup label={t.groupInsert}>
                  <div className="tool-stack">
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
                      <ToolLabel text={t.mdFmtBold} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("italic")}
                      title={t.mdFmtItalic}
                    >
                      <Italic size={17} />
                      <ToolLabel text={t.mdFmtItalic} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("codeblock")}
                      title={t.mdFmtCode}
                    >
                      <Code2 size={17} />
                      <ToolLabel text={t.mdFmtCode} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("task")}
                      title={t.mdFmtTask}
                    >
                      <CheckSquare size={17} />
                      <ToolLabel text={t.mdFmtTask} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("table")}
                      title={t.mdFmtTable}
                    >
                      <Table2 size={17} />
                      <ToolLabel text={t.mdFmtTable} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("callout")}
                      title={t.mdFmtCallout}
                    >
                      <MessageSquareQuote size={17} />
                      <ToolLabel text={t.mdFmtCallout} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("link")}
                      title={t.mdFmtLink}
                    >
                      <Link2 size={17} />
                      <ToolLabel text={t.mdFmtLink} />
                    </button>
                    <button
                      type="button"
                      className="tool-btn"
                      disabled={!canEditFormat}
                      onClick={() => onInsertFormat("image")}
                      title={t.mdFmtImage}
                    >
                      <RibbonIcon name="image" />
                      <ToolLabel text={t.mdFmtImage} />
                    </button>
                  </div>
                </RibbonGroup>

                <RibbonGroup label={t.groupExport}>
                  <button
                    type="button"
                    className="tool-btn"
                    onClick={onOpenExportModal}
                    title={t.mdExportPdfTip}
                  >
                    <RibbonIcon name="savePdf" />
                    <ToolLabel text={t.mdExportPdfBtn} />
                  </button>
                  <button
                    type="button"
                    className="tool-btn"
                    disabled={convertingPdf}
                    onClick={onQuickConvertToPdfTab}
                    title={t.mdOpenAsPdfTabTip}
                  >
                    <RibbonIcon name="export" />
                    <ToolLabel text={t.mdOpenAsPdfTabBtn} />
                  </button>
                </RibbonGroup>
              </>
            )}

            {activeTab === "export" && (
              <RibbonGroup label={t.groupExport}>
                <button
                  type="button"
                  className="tool-btn"
                  onClick={onOpenExportModal}
                >
                  <RibbonIcon name="savePdf" />
                  <ToolLabel text={t.mdExportPdfBtn} />
                </button>
                <button
                  type="button"
                  className="tool-btn"
                  disabled={convertingPdf}
                  onClick={onQuickConvertToPdfTab}
                >
                  <RibbonIcon name="export" />
                  <ToolLabel text={t.mdOpenAsPdfTabBtn} />
                </button>
                <button
                  type="button"
                  className="tool-btn"
                  disabled={!canReloadFromDisk}
                  onClick={onReloadFromDisk}
                >
                  <RibbonIcon name="reload" />
                  <ToolLabel text={t.mdReloadBtn} />
                </button>
                <button
                  type="button"
                  className="tool-btn"
                  onClick={() => onChangeViewMode("reader")}
                >
                  <RibbonIcon name="singlePage" />
                  <ToolLabel text={t.mdModeReader} />
                </button>
              </RibbonGroup>
            )}
          </RibbonBar>
        )}
      </div>
    );
  }
);

MarkdownRibbon.displayName = "MarkdownRibbon";
