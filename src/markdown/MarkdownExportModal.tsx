import React, { useEffect, useRef, useState } from "react";
import { FileCode2, FileDown, FileOutput, X } from "lucide-react";
import { mdApi } from "../api/mdApi";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type { DocInfo, MdPdfExportConfig, MdPdfTemplate } from "../types";
import { buildPrintHtml } from "./mdPrintTemplate";

interface MarkdownExportModalProps {
  lang: Lang;
  docId: string;
  fileName: string;
  markdown: string;
  appTheme: "light" | "dark";
  onClose: () => void;
  onNotify: (msg: string) => void;
  onOpenPdfPath: (path: string) => Promise<void> | void;
  onOpenPdfTab: (doc: DocInfo, toastMsg: string) => void;
}

export const MarkdownExportModal: React.FC<MarkdownExportModalProps> = ({
  lang,
  docId,
  fileName,
  markdown,
  appTheme,
  onClose,
  onNotify,
  onOpenPdfPath,
  onOpenPdfTab,
}) => {
  const t = strings[lang];
  const baseName = fileName.replace(/\.(md|markdown)$/i, "") || "document";

  const [template, setTemplate] = useState<MdPdfTemplate>("report");
  const [pageSize, setPageSize] = useState<"A4" | "A3" | "Letter" | "A5">("A4");
  const [orientation, setOrientation] = useState<"portrait" | "landscape">("portrait");
  const [marginMm, setMarginMm] = useState<number>(18);
  const [scalePct, setScalePct] = useState<number>(100);
  const [includeToc, setIncludeToc] = useState<boolean>(false);
  const [embedBookmarks, setEmbedBookmarks] = useState<boolean>(true);
  const [printBackgrounds, setPrintBackgrounds] = useState<boolean>(true);
  const [showHeaderFooter, setShowHeaderFooter] = useState<boolean>(false);
  const [openAfterSave, setOpenAfterSave] = useState<boolean>(true);
  const [busy, setBusy] = useState<boolean>(false);
  const modalCardRef = useRef<HTMLDivElement | null>(null);
  const runExportPdfRef = useRef<() => Promise<void>>(async () => {});

  useEffect(() => {
    modalCardRef.current?.focus();
  }, []);

  const buildPayload = async (): Promise<{ html: string; config: MdPdfExportConfig }> => {
    const built = await buildPrintHtml({
      title: baseName,
      author: "",
      markdown,
      docId,
      template,
      includeToc,
      pageSize,
      orientation,
      marginsMm: {
        top: marginMm,
        right: marginMm,
        bottom: marginMm,
        left: marginMm,
      },
      themeForMermaid: appTheme,
    });
    const config: MdPdfExportConfig = {
      page_size: pageSize,
      orientation,
      margin_top_mm: marginMm,
      margin_bottom_mm: marginMm,
      margin_left_mm: marginMm,
      margin_right_mm: marginMm,
      scale: Math.max(0.5, Math.min(1.8, scalePct / 100)),
      print_backgrounds: printBackgrounds,
      show_header_footer: showHeaderFooter,
      header_title: baseName,
      footer_text: "",
      embed_bookmarks: embedBookmarks,
      pdf_title: baseName,
      pdf_author: "",
      headings: built.headings.map((h) => [h.text, h.level]),
    };
    return { html: built.html, config };
  };

  const runExportPdf = async () => {
    if (busy) return;
    const outPath = await pdfApi.pickSavePdf(`${baseName}.pdf`);
    if (!outPath) return;

    setBusy(true);
    try {
      const { html, config } = await buildPayload();
      const saved = await mdApi.exportMarkdownToPdf(html, config, outPath);
      onNotify(t.mdToastExportedPdf(saved));
      onClose();
      if (openAfterSave) {
        await onOpenPdfPath(saved);
      }
    } catch (err) {
      onNotify(t.errExport(String(err)));
    } finally {
      setBusy(false);
    }
  };
  runExportPdfRef.current = runExportPdf;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "p") {
        e.preventDefault();
        return;
      }
      if (
        e.key !== "Enter" ||
        e.isComposing ||
        e.ctrlKey ||
        e.metaKey ||
        e.altKey ||
        e.shiftKey
      ) {
        return;
      }
      const activeEl = document.activeElement as HTMLElement | null;
      const inModal = !!(activeEl && modalCardRef.current?.contains(activeEl));
      if (
        inModal &&
        activeEl?.tagName === "BUTTON" &&
        !activeEl.matches('[data-tool="md-export-submit"]')
      ) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      void runExportPdfRef.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  const runOpenAsPdfTab = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const { html, config } = await buildPayload();
      const doc = await mdApi.convertMarkdownToPdfTab(html, config, `${baseName}.pdf`);
      onOpenPdfTab(doc, t.mdToastConvertedPdfTab);
      onClose();
    } catch (err) {
      onNotify(t.errExport(String(err)));
    } finally {
      setBusy(false);
    }
  };

  const runExportHtml = async () => {
    if (busy) return;
    const outPath = await mdApi.pickSaveHtml(`${baseName}.html`);
    if (!outPath) return;
    setBusy(true);
    try {
      const { html } = await buildPayload();
      const saved = await mdApi.exportMarkdownToHtml(html, outPath);
      onNotify(t.mdToastExportedHtml(saved));
      onClose();
    } catch (err) {
      onNotify(t.errExport(String(err)));
    } finally {
      setBusy(false);
    }
  };

  const templates: { id: MdPdfTemplate; name: string; desc: string }[] = [
    { id: "report", name: t.mdTplReport, desc: t.mdTplReportDesc },
    { id: "github", name: t.mdTplGithub, desc: t.mdTplGithubDesc },
    { id: "academic", name: t.mdTplAcademic, desc: t.mdTplAcademicDesc },
    { id: "dark", name: t.mdTplDark, desc: t.mdTplDarkDesc },
  ];

  return (
    <div className="modal-backdrop" onClick={() => !busy && onClose()}>
      <div
        ref={modalCardRef}
        tabIndex={-1}
        className="modal-card"
        style={{ width: "min(620px, 95vw)" }}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <FileDown size={16} color="var(--accent)" />
            {t.mdExportModalTitle}
          </span>
          <button
            type="button"
            className="icon-btn"
            disabled={busy}
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>

        <div className="modal-body" style={{ gap: 12 }}>
          <div className="inspector-stat-pill">
            <strong>{fileName}</strong>
          </div>

          <div>
            <div className="field-label" style={{ marginBottom: 6 }}>
              {t.mdTplLabel}
            </div>
            <div className="md-tpl-grid">
              {templates.map((tpl) => (
                <button
                  key={tpl.id}
                  type="button"
                  className={`md-tpl-card ${template === tpl.id ? "active" : ""}`}
                  onClick={() => setTemplate(tpl.id)}
                >
                  <div className="md-tpl-title">{tpl.name}</div>
                  <div className="md-tpl-desc">{tpl.desc}</div>
                </button>
              ))}
            </div>
          </div>

          <div className="floating-row">
            <div className="field-row" style={{ flex: 1 }}>
              <label>{t.mdPaperSizeLabel}</label>
              <select
                value={pageSize}
                onChange={(e) =>
                  setPageSize(e.target.value as "A4" | "A3" | "Letter" | "A5")
                }
              >
                <option value="A4">A4 (210 × 297 mm)</option>
                <option value="A3">A3 (297 × 420 mm)</option>
                <option value="Letter">Letter (215.9 × 279.4 mm)</option>
                <option value="A5">A5 (148 × 210 mm)</option>
              </select>
            </div>
            <div className="field-row" style={{ flex: 1 }}>
              <label>{t.mdOrientationLabel}</label>
              <select
                value={orientation}
                onChange={(e) =>
                  setOrientation(e.target.value as "portrait" | "landscape")
                }
              >
                <option value="portrait">{t.mdOrientPortrait}</option>
                <option value="landscape">{t.mdOrientLandscape}</option>
              </select>
            </div>
          </div>

          <div className="floating-row">
            <div className="field-row" style={{ flex: 1 }}>
              <label>{t.mdMarginLabel}</label>
              <select
                value={marginMm}
                onChange={(e) => setMarginMm(Number(e.target.value))}
              >
                <option value={10}>{t.mdMarginNarrow}</option>
                <option value={18}>{t.mdMarginNormal}</option>
                <option value={25}>{t.mdMarginWide}</option>
              </select>
            </div>
            <div className="field-row" style={{ flex: 1 }}>
              <label>{t.mdScaleLabel} ({scalePct}%)</label>
              <input
                type="range"
                min={70}
                max={140}
                step={5}
                value={scalePct}
                onChange={(e) => setScalePct(Number(e.target.value))}
              />
            </div>
          </div>

          <div className="md-export-checks">
            <label className="md-chk-row">
              <input
                type="checkbox"
                checked={includeToc}
                onChange={(e) => setIncludeToc(e.target.checked)}
              />
              <span>{t.mdOptIncludeToc}</span>
            </label>
            <label className="md-chk-row">
              <input
                type="checkbox"
                checked={embedBookmarks}
                onChange={(e) => setEmbedBookmarks(e.target.checked)}
              />
              <span>{t.mdOptEmbedBookmarks}</span>
            </label>
            <label className="md-chk-row">
              <input
                type="checkbox"
                checked={printBackgrounds}
                onChange={(e) => setPrintBackgrounds(e.target.checked)}
              />
              <span>{t.mdOptPrintBg}</span>
            </label>
            <label className="md-chk-row">
              <input
                type="checkbox"
                checked={showHeaderFooter}
                onChange={(e) => setShowHeaderFooter(e.target.checked)}
              />
              <span>{t.mdOptHeaderFooter}</span>
            </label>
            <label className="md-chk-row">
              <input
                type="checkbox"
                checked={openAfterSave}
                onChange={(e) => setOpenAfterSave(e.target.checked)}
              />
              <span>{t.mdOptOpenAfterSave}</span>
            </label>
          </div>
        </div>

        <div className="modal-foot" style={{ justifyContent: "space-between" }}>
          <button
            type="button"
            className="secondary-btn"
            disabled={busy}
            onClick={() => void runExportHtml()}
          >
            <FileCode2 size={14} />
            <span>{t.mdExportHtmlBtn}</span>
          </button>

          <div style={{ display: "flex", gap: 8 }}>
            <button
              type="button"
              className="secondary-btn"
              disabled={busy}
              onClick={onClose}
            >
              {t.cancel}
            </button>
            <button
              type="button"
              className="secondary-btn"
              disabled={busy}
              onClick={() => void runOpenAsPdfTab()}
            >
              <FileOutput size={14} />
              <span>{busy ? t.mdExportBusy : t.mdOpenAsPdfTabBtn}</span>
            </button>
            <button
              type="button"
              className="primary-btn"
              data-tool="md-export-submit"
              disabled={busy}
              onClick={() => void runExportPdf()}
            >
              <FileDown size={14} />
              <span>{busy ? t.mdExportBusy : t.mdExportPdfBtn}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
};
