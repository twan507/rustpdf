import React, { useEffect, useMemo, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Printer } from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type { DocInfo, PrinterInfo } from "../types";

export interface PrintModalProps {
  lang: Lang;
  doc: DocInfo;
  currentPage: number;
  onClose: () => void;
  onNotify: (msg: string) => void;
}

type RangeMode = "all" | "current" | "custom";
type SubsetMode = "all" | "odd" | "even";
type HandlingMode = "scale" | "nup";
type ScaleMode = "fit" | "actual" | "custom";
type OrientMode = "auto" | "portrait" | "landscape";

function parseCustomPages(input: string, totalPages: number): number[] {
  const result: number[] = [];
  const seen = new Set<number>();
  const parts = input.split(/[,;]+/);
  for (const raw of parts) {
    const part = raw.trim();
    if (!part) continue;
    const dashIdx = part.indexOf("-");
    if (dashIdx >= 0) {
      const a = parseInt(part.slice(0, dashIdx).trim(), 10);
      const b = parseInt(part.slice(dashIdx + 1).trim(), 10);
      if (!Number.isNaN(a) && !Number.isNaN(b)) {
        const start = Math.max(1, Math.min(a, b));
        const end = Math.min(totalPages, Math.max(a, b));
        for (let p = start; p <= end; p++) {
          const idx = p - 1;
          if (!seen.has(idx)) {
            seen.add(idx);
            result.push(idx);
          }
        }
      }
    } else {
      const n = parseInt(part, 10);
      if (!Number.isNaN(n) && n >= 1 && n <= totalPages) {
        const idx = n - 1;
        if (!seen.has(idx)) {
          seen.add(idx);
          result.push(idx);
        }
      }
    }
  }
  return result;
}

export const PrintModal: React.FC<PrintModalProps> = ({
  lang,
  doc,
  currentPage,
  onClose,
  onNotify,
}) => {
  const t = strings[lang];

  const [printers, setPrinters] = useState<PrinterInfo[]>([]);
  const [printerName, setPrinterName] = useState("");
  const [copies, setCopies] = useState(1);
  const [grayscale, setGrayscale] = useState(false);

  const [rangeMode, setRangeMode] = useState<RangeMode>("all");
  const [customRange, setCustomRange] = useState(`1-${doc.page_count}`);
  const [subset, setSubset] = useState<SubsetMode>("all");
  const [reverse, setReverse] = useState(false);

  const [handlingMode, setHandlingMode] = useState<HandlingMode>("scale");
  const [scaleMode, setScaleMode] = useState<ScaleMode>("fit");
  const [customScalePct, setCustomScalePct] = useState(100);
  const [autoCenter, setAutoCenter] = useState(true);
  const [nupPerSheet, setNupPerSheet] = useState<2 | 4>(2);

  const [orientation, setOrientation] = useState<OrientMode>("auto");
  const [includeAnnotations, setIncludeAnnotations] = useState(true);
  const [duplex, setDuplex] = useState<"simplex" | "long_edge" | "short_edge">("simplex");
  const [lastDuplexEdge, setLastDuplexEdge] = useState<"long_edge" | "short_edge">("long_edge");

  const modalCardRef = useRef<HTMLDivElement | null>(null);
  const handleSubmitRef = useRef<() => Promise<void>>(async () => {});

  const [previewCursor, setPreviewCursor] = useState(0);
  const [previewUrl, setPreviewUrl] = useState<string | null>(null);
  const [printing, setPrinting] = useState(false);

  useEffect(() => {
    modalCardRef.current?.focus();
  }, []);

  useEffect(() => {
    let alive = true;
    pdfApi
      .listPrinters()
      .then((list) => {
        if (!alive) return;
        setPrinters(list);
        const def = list.find((p) => p.is_default) ?? list[0];
        setPrinterName(def ? def.name : "");
      })
      .catch(() => {
        if (alive) setPrinters([]);
      });
    return () => {
      alive = false;
    };
  }, []);

  const resolvedPages = useMemo(() => {
    const safeCurrent = Math.min(Math.max(0, currentPage), Math.max(0, doc.page_count - 1));
    let base: number[];
    if (rangeMode === "all") {
      base = Array.from({ length: doc.page_count }, (_, i) => i);
    } else if (rangeMode === "current") {
      base = [safeCurrent];
    } else {
      const parsed = parseCustomPages(customRange, doc.page_count);
      base = parsed.length > 0 ? parsed : [safeCurrent];
    }

    if (subset === "odd") {
      base = base.filter((idx) => (idx + 1) % 2 === 1);
    } else if (subset === "even") {
      base = base.filter((idx) => (idx + 1) % 2 === 0);
    }

    if (reverse) {
      base = [...base].reverse();
    }

    return base.length > 0 ? base : [safeCurrent];
  }, [doc.page_count, currentPage, rangeMode, customRange, subset, reverse]);

  useEffect(() => {
    setPreviewCursor((prev) => Math.min(prev, Math.max(0, resolvedPages.length - 1)));
  }, [resolvedPages.length]);

  const previewPageIdx = resolvedPages[previewCursor] ?? resolvedPages[0] ?? 0;

  useEffect(() => {
    let alive = true;
    let objectUrl: string | null = null;
    pdfApi
      .renderPageUrl(doc.doc_id, previewPageIdx, 1.3)
      .then((url) => {
        if (!alive) {
          URL.revokeObjectURL(url);
          return;
        }
        objectUrl = url;
        setPreviewUrl(url);
      })
      .catch(() => {
        if (alive) setPreviewUrl(null);
      });
    return () => {
      alive = false;
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [doc.doc_id, previewPageIdx, doc.revision]);

  const pageMeta = doc.pages[previewPageIdx];
  const isLandscapePreview = useMemo(() => {
    if (orientation === "landscape") return true;
    if (orientation === "portrait") return false;
    if (!pageMeta) return false;
    return pageMeta.width_pt > pageMeta.height_pt;
  }, [orientation, pageMeta]);

  const previewImgStyle: React.CSSProperties = useMemo(() => {
    const filter = grayscale ? "grayscale(1)" : "none";
    if (handlingMode === "nup") {
      return {
        maxWidth: nupPerSheet === 4 ? "48%" : "86%",
        maxHeight: nupPerSheet === 4 ? "48%" : "48%",
        objectFit: "contain",
        filter,
      };
    }
    if (scaleMode === "custom") {
      const ratio = Math.max(0.1, Math.min(4, customScalePct / 100));
      return {
        maxWidth: "100%",
        maxHeight: "100%",
        objectFit: "contain",
        transform: `scale(${ratio})`,
        transformOrigin: autoCenter ? "center center" : "top left",
        filter,
      };
    }
    if (scaleMode === "actual") {
      return {
        width: "100%",
        height: "auto",
        objectFit: "none",
        objectPosition: autoCenter ? "center center" : "top left",
        filter,
      };
    }
    return {
      maxWidth: "100%",
      maxHeight: "100%",
      objectFit: "contain",
      filter,
    };
  }, [grayscale, handlingMode, nupPerSheet, scaleMode, customScalePct, autoCenter]);

  const handleSubmit = async () => {
    if (!printerName || printing) return;
    setPrinting(true);
    try {
      await pdfApi.printDoc(doc.doc_id, {
        printer_name: printerName,
        pages: resolvedPages,
        copies,
        fit_to_page: scaleMode === "fit",
        output_file: null,
        scale_mode: scaleMode,
        custom_scale_pct: customScalePct,
        auto_center: autoCenter,
        orientation,
        grayscale,
        include_annotations: includeAnnotations,
        nup_per_sheet: handlingMode === "nup" ? nupPerSheet : 1,
        duplex,
      });
      onNotify(t.toastPrinted);
      onClose();
    } catch (err) {
      onNotify(t.errPrint(String(err)));
    } finally {
      setPrinting(false);
    }
  };
  handleSubmitRef.current = handleSubmit;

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
        !activeEl.matches('[data-tool="print-submit"]')
      ) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      void handleSubmitRef.current();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, []);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        ref={modalCardRef}
        tabIndex={-1}
        className="modal-card print-modal-card"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <Printer size={16} />
            {t.modalPrintTitle}
          </span>
          <button type="button" className="icon-btn" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="modal-body" style={{ gap: 14 }}>
          {/* Top Bar: Printer, Copies, Grayscale */}
          <div
            className="floating-row"
            style={{
              paddingBottom: 10,
              borderBottom: "1px solid var(--border)",
              alignItems: "flex-end",
              gap: 12,
            }}
          >
            <div className="field-row" style={{ flex: 1, minWidth: 220 }}>
              <label>{t.printPrinterLabel}</label>
              {printers.length === 0 ? (
                <div style={{ fontSize: 12, color: "var(--text-muted)" }}>{t.printNoPrinters}</div>
              ) : (
                <select value={printerName} onChange={(e) => setPrinterName(e.target.value)}>
                  {printers.map((pr) => (
                    <option key={pr.name} value={pr.name}>
                      {pr.name}
                    </option>
                  ))}
                </select>
              )}
            </div>

            <div className="field-row" style={{ width: 92 }}>
              <label>{t.printCopiesLabel}</label>
              <input
                type="number"
                className="input"
                min={1}
                max={99}
                value={copies}
                onChange={(e) => setCopies(Math.max(1, Math.min(99, Number(e.target.value) || 1)))}
              />
            </div>

            <label
              style={{
                display: "inline-flex",
                alignItems: "center",
                gap: 6,
                fontSize: 12,
                paddingBottom: 6,
                cursor: "pointer",
              }}
            >
              <input
                type="checkbox"
                data-tool="print-grayscale"
                checked={grayscale}
                onChange={(e) => setGrayscale(e.target.checked)}
              />
              {t.printGrayscale}
            </label>
          </div>

          {/* 2-Column Main Grid */}
          <div className="print-modal-grid" style={{ padding: 0 }}>
            {/* Left Column: Settings */}
            <div className="print-settings-col">
              {/* Print Range */}
              <div className="print-section">
                <div className="print-section-title">{t.printRangeGroup}</div>
                <div style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12 }}>
                  <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                    <input
                      type="radio"
                      name="print-range"
                      data-tool="print-range-all"
                      checked={rangeMode === "all"}
                      onChange={() => setRangeMode("all")}
                    />
                    {t.printAllPages} (1–{doc.page_count})
                  </label>
                  <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                    <input
                      type="radio"
                      name="print-range"
                      data-tool="print-range-current"
                      checked={rangeMode === "current"}
                      onChange={() => setRangeMode("current")}
                    />
                    {t.printCurrentPage} ({currentPage + 1})
                  </label>
                  <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                    <label
                      style={{
                        display: "inline-flex",
                        alignItems: "center",
                        gap: 6,
                        cursor: "pointer",
                        whiteSpace: "nowrap",
                      }}
                    >
                      <input
                        type="radio"
                        name="print-range"
                        data-tool="print-range-custom"
                        checked={rangeMode === "custom"}
                        onChange={() => setRangeMode("custom")}
                      />
                      {t.printCustomPages}
                    </label>
                    <input
                      type="text"
                      className="input"
                      data-tool="print-custom-input"
                      style={{ flex: 1 }}
                      placeholder={t.printCustomPlaceholder}
                      value={customRange}
                      onFocus={() => setRangeMode("custom")}
                      onChange={(e) => {
                        setRangeMode("custom");
                        setCustomRange(e.target.value);
                      }}
                    />
                  </div>
                </div>

                <div className="floating-row" style={{ justifyContent: "space-between", marginTop: 2 }}>
                  <div className="field-row" style={{ flex: 1 }}>
                    <label>{t.printSubsetLabel}</label>
                    <select
                      value={subset}
                      onChange={(e) => setSubset(e.target.value as SubsetMode)}
                    >
                      <option value="all">{t.printSubsetAll}</option>
                      <option value="odd">{t.printSubsetOdd}</option>
                      <option value="even">{t.printSubsetEven}</option>
                    </select>
                  </div>
                  <label
                    style={{
                      display: "inline-flex",
                      alignItems: "center",
                      gap: 6,
                      fontSize: 12,
                      paddingTop: 16,
                      cursor: "pointer",
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={reverse}
                      onChange={(e) => setReverse(e.target.checked)}
                    />
                    {t.printReverse}
                  </label>
                </div>
              </div>

              {/* Duplex (1-Sided / 2-Sided Long Edge & Short Edge) */}
              <div className="print-section">
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 8,
                  }}
                >
                  <div className="print-section-title">{t.printDuplexGroup}</div>
                  {duplex === "simplex" && (
                    <span
                      style={{
                        fontSize: 11,
                        color: "var(--text-muted)",
                        fontWeight: 500,
                      }}
                    >
                      {t.printOneSideBadge}
                    </span>
                  )}
                </div>
                <label style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 12, cursor: "pointer" }}>
                  <input
                    type="checkbox"
                    data-tool="print-duplex-toggle"
                    checked={duplex !== "simplex"}
                    onChange={(e) => setDuplex(e.target.checked ? lastDuplexEdge : "simplex")}
                  />
                  {t.printBothSides}
                </label>
                <div
                  style={{
                    display: "flex",
                    flexDirection: "column",
                    gap: 5,
                    paddingLeft: 20,
                    fontSize: 12,
                    opacity: duplex === "simplex" ? 0.65 : 1,
                  }}
                >
                  <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                    <input
                      type="radio"
                      name="print-duplex-edge"
                      data-tool="print-flip-long"
                      checked={duplex === "long_edge"}
                      onChange={() => {
                        setLastDuplexEdge("long_edge");
                        setDuplex("long_edge");
                      }}
                    />
                    {t.printFlipLongEdge}
                  </label>
                  <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                    <input
                      type="radio"
                      name="print-duplex-edge"
                      data-tool="print-flip-short"
                      checked={duplex === "short_edge"}
                      onChange={() => {
                        setLastDuplexEdge("short_edge");
                        setDuplex("short_edge");
                      }}
                    />
                    {t.printFlipShortEdge}
                  </label>
                </div>
              </div>

              {/* Print Handling */}
              <div className="print-section">
                <div className="print-section-title">{t.printHandlingGroup}</div>
                <div className="floating-row">
                  <button
                    type="button"
                    className={handlingMode === "scale" ? "primary-btn" : "secondary-btn"}
                    style={{ flex: 1, justifyContent: "center" }}
                    onClick={() => setHandlingMode("scale")}
                  >
                    {t.printModeScale}
                  </button>
                  <button
                    type="button"
                    className={handlingMode === "nup" ? "primary-btn" : "secondary-btn"}
                    style={{ flex: 1, justifyContent: "center" }}
                    onClick={() => setHandlingMode("nup")}
                  >
                    {t.printModeNup}
                  </button>
                </div>

                {handlingMode === "scale" ? (
                  <div style={{ display: "flex", flexDirection: "column", gap: 6, fontSize: 12 }}>
                    <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                      <input
                        type="radio"
                        name="print-scale"
                        checked={scaleMode === "fit"}
                        onChange={() => setScaleMode("fit")}
                      />
                      {t.printScaleFit}
                    </label>
                    <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                      <input
                        type="radio"
                        name="print-scale"
                        checked={scaleMode === "actual"}
                        onChange={() => setScaleMode("actual")}
                      />
                      {t.printScaleActual}
                    </label>
                    <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                      <label
                        style={{
                          display: "inline-flex",
                          alignItems: "center",
                          gap: 6,
                          cursor: "pointer",
                        }}
                      >
                        <input
                          type="radio"
                          name="print-scale"
                          checked={scaleMode === "custom"}
                          onChange={() => setScaleMode("custom")}
                        />
                        {t.printScaleCustom}
                      </label>
                      <input
                        type="number"
                        className="input"
                        min={10}
                        max={400}
                        style={{ width: 72 }}
                        value={customScalePct}
                        onFocus={() => setScaleMode("custom")}
                        onChange={(e) => {
                          setScaleMode("custom");
                          setCustomScalePct(Math.max(10, Math.min(400, Number(e.target.value) || 100)));
                        }}
                      />
                      <span>%</span>
                    </div>
                    <label style={{ display: "flex", alignItems: "center", gap: 6, cursor: "pointer" }}>
                      <input
                        type="checkbox"
                        checked={autoCenter}
                        onChange={(e) => setAutoCenter(e.target.checked)}
                      />
                      {t.printAutoCenter}
                    </label>
                  </div>
                ) : (
                  <div className="floating-row">
                    <button
                      type="button"
                      className={nupPerSheet === 2 ? "primary-btn" : "secondary-btn"}
                      style={{ flex: 1, justifyContent: "center" }}
                      onClick={() => setNupPerSheet(2)}
                    >
                      {t.nup2}
                    </button>
                    <button
                      type="button"
                      className={nupPerSheet === 4 ? "primary-btn" : "secondary-btn"}
                      style={{ flex: 1, justifyContent: "center" }}
                      onClick={() => setNupPerSheet(4)}
                    >
                      {t.nup4}
                    </button>
                  </div>
                )}
              </div>

              {/* Orientation & Print What */}
              <div className="floating-row" style={{ alignItems: "stretch" }}>
                <div className="field-row" style={{ flex: 1 }}>
                  <label>{t.printOrientGroup}</label>
                  <select
                    value={orientation}
                    onChange={(e) => setOrientation(e.target.value as OrientMode)}
                  >
                    <option value="auto">{t.printOrientAuto}</option>
                    <option value="portrait">{t.printOrientPortrait}</option>
                    <option value="landscape">{t.printOrientLandscape}</option>
                  </select>
                </div>

                <div className="field-row" style={{ flex: 1 }}>
                  <label>{t.printWhatLabel}</label>
                  <select
                    value={includeAnnotations ? "doc_annot" : "doc_only"}
                    onChange={(e) => setIncludeAnnotations(e.target.value === "doc_annot")}
                  >
                    <option value="doc_annot">{t.printWhatDocAnnot}</option>
                    <option value="doc_only">{t.printWhatDocOnly}</option>
                  </select>
                </div>
              </div>
            </div>

            {/* Right Column: Live Paper Preview */}
            <div className="print-preview-pane">
              <div
                style={{
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  width: "100%",
                  fontSize: 12,
                  fontWeight: 600,
                }}
              >
                <span>{t.printPreviewTitle}</span>
                <span style={{ fontSize: 11, color: "var(--text-muted)", fontWeight: 500 }}>
                  {t.printPaperA4}
                </span>
              </div>

              <div
                className={`print-preview-sheet ${isLandscapePreview ? "landscape" : ""}`}
                style={{
                  alignItems: autoCenter ? "center" : "flex-start",
                  justifyContent: autoCenter ? "center" : "flex-start",
                }}
              >
                {previewUrl ? (
                  <img
                    src={previewUrl}
                    alt={`${t.pageWord} ${previewPageIdx + 1}`}
                    data-tool="print-preview-img"
                    style={previewImgStyle}
                  />
                ) : (
                  <span style={{ fontSize: 12, color: "var(--text-muted)" }}>
                    {t.pageWord} {previewPageIdx + 1}
                  </span>
                )}
              </div>

              {/* Preview Stepper */}
              <div className="print-preview-footer" style={{ justifyContent: "center" }}>
                <button
                  type="button"
                  className="icon-btn"
                  title={t.prevPage}
                  disabled={previewCursor <= 0}
                  onClick={() => setPreviewCursor((c) => Math.max(0, c - 1))}
                >
                  <ChevronLeft size={15} />
                </button>
                <span style={{ fontSize: 12, fontWeight: 600 }}>
                  {t.pageWord} {previewCursor + 1} / {resolvedPages.length}
                </span>
                <button
                  type="button"
                  className="icon-btn"
                  title={t.nextPage}
                  disabled={previewCursor >= resolvedPages.length - 1}
                  onClick={() =>
                    setPreviewCursor((c) => Math.min(resolvedPages.length - 1, c + 1))
                  }
                >
                  <ChevronRight size={15} />
                </button>
              </div>
            </div>
          </div>
        </div>

        <div className="modal-foot">
          <button type="button" className="secondary-btn" onClick={onClose}>
            {t.cancel}
          </button>
          <button
            type="button"
            className="primary-btn"
            data-tool="print-submit"
            disabled={printing || !printerName}
            onClick={() => void handleSubmit()}
          >
            {t.printNowBtn}
          </button>
        </div>
      </div>
    </div>
  );
};
