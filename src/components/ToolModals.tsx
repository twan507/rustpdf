import React, { useEffect, useRef, useState } from "react";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type {
  CompressPreset,
  DocInfo,
  FitMode,
  MergeInput,
  ModalKind,
  OcrLangInfo,
  PdfMetadataInfo,
} from "../types";

interface ToolModalsProps {
  lang: Lang;
  modal: ModalKind;
  doc: DocInfo | null;
  currentPage: number;
  onClose: () => void;
  onDocUpdated: (info: DocInfo, msg: string) => void;
  onNotify: (msg: string) => void;
  onPlaceSignature?: (pngBytes: number[]) => void;
}

const PAPER_SIZES: Record<string, [number, number]> = {
  A4_P: [595.28, 841.89],
  A4_L: [841.89, 595.28],
  A3_P: [841.89, 1190.55],
  A3_L: [1190.55, 841.89],
  LETTER_P: [612.0, 792.0],
};

export const ToolModals: React.FC<ToolModalsProps> = ({
  lang,
  modal,
  doc,
  currentPage,
  onClose,
  onDocUpdated,
  onNotify,
  onPlaceSignature,
}) => {
  const t = strings[lang];

  const [cols, setCols] = useState(2);
  const [rows, setRows] = useState(1);
  const [scopeAll, setScopeAll] = useState(false);

  const [paperKey, setPaperKey] = useState("A4_P");
  const [fitMode, setFitMode] = useState<FitMode>("fit");

  const [splitEveryN, setSplitEveryN] = useState(1);
  const [mergeList, setMergeList] = useState<MergeInput[]>([]);
  const [flattenDpi, setFlattenDpi] = useState<number>(0);

  const [nupMode, setNupMode] = useState<"2" | "4" | "6" | "9">("2");
  const [nupBorder, setNupBorder] = useState(true);

  const [bkGutter, setBkGutter] = useState(12);
  const [bkFold, setBkFold] = useState(true);
  const [bkRtl, setBkRtl] = useState(false);

  const [pnFormat, setPnFormat] = useState<string>(t.pageNumFormatDefault);
  const [pnPos, setPnPos] = useState("bottom-center");
  const [pnStart, setPnStart] = useState(1);

  const [wmText, setWmText] = useState<string>(t.watermarkDefault);
  const [wmAngle, setWmAngle] = useState(45);
  const [wmSize, setWmSize] = useState(44);

  // Export, document metadata, compression & signature modal states
  const [exportFormat, setExportFormat] = useState<"png" | "jpg" | "txt">("png");
  const [exportDpi, setExportDpi] = useState(200);
  const [exportScopeAll, setExportScopeAll] = useState(true);

  const [metaInfo, setMetaInfo] = useState<PdfMetadataInfo | null>(null);
  const [metaTitle, setMetaTitle] = useState("");
  const [metaAuthor, setMetaAuthor] = useState("");
  const [metaSubject, setMetaSubject] = useState("");
  const [metaKeywords, setMetaKeywords] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");

  const [compressPreset, setCompressPreset] = useState<CompressPreset>("balanced");
  const sigCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const sigDrawingRef = useRef(false);

  // OCR modal states
  const [ocrLangs, setOcrLangs] = useState<OcrLangInfo[]>([]);
  const [ocrLangsLoaded, setOcrLangsLoaded] = useState(false);
  const [ocrLangTag, setOcrLangTag] = useState("");
  const [ocrScopeAll, setOcrScopeAll] = useState(false);
  const [ocrSearchableLayer, setOcrSearchableLayer] = useState(true);
  const [ocrResultText, setOcrResultText] = useState<string | null>(null);
  const [ocrRunning, setOcrRunning] = useState(false);

  useEffect(() => {
    setPnFormat(t.pageNumFormatDefault);
    setWmText(t.watermarkDefault);
  }, [lang, t.pageNumFormatDefault, t.watermarkDefault]);

  const docId = doc?.doc_id ?? null;

  useEffect(() => {
    if (modal === "doc_info" && docId) {
      pdfApi
        .getDocMetadata(docId)
        .then((m) => {
          setMetaInfo(m);
          setMetaTitle(m.title);
          setMetaAuthor(m.author);
          setMetaSubject(m.subject);
          setMetaKeywords(m.keywords);
          setNewPassword("");
          setConfirmPassword("");
        })
        .catch(() => {});
    } else if (modal === "signature_pad") {
      setTimeout(() => {
        const c = sigCanvasRef.current;
        if (!c) return;
        const ctx = c.getContext("2d");
        ctx?.clearRect(0, 0, c.width, c.height);
      }, 0);
    }
  }, [modal, docId]);

  useEffect(() => {
    if (modal !== "ocr") return;
    setOcrResultText(null);
    setOcrLangsLoaded(false);
    setOcrRunning(false);
    let alive = true;
    pdfApi
      .listOcrLanguages()
      .then((list) => {
        if (!alive) return;
        setOcrLangs(list);
        const vi = list.find(
          (l) => l.is_vietnamese || l.tag.toLowerCase().startsWith("vi")
        );
        setOcrLangTag(vi ? vi.tag : list[0]?.tag ?? "");
        setOcrLangsLoaded(true);
      })
      .catch(() => {
        if (!alive) return;
        setOcrLangs([]);
        setOcrLangTag("");
        setOcrLangsLoaded(true);
      });
    return () => {
      alive = false;
    };
  }, [modal, docId]);

  if (!modal || modal === "print" || modal === "digital_sign" || modal === "verify_sig") return null;
  const allPages = doc ? Array.from({ length: doc.page_count }, (_, i) => i) : [];

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span>
            {modal === "split_page" && t.modalSplitPageTitle}
            {modal === "resize_page" && t.modalResizePageTitle}
            {modal === "split_file" && t.modalSplitFileTitle}
            {modal === "merge" && t.modalMergeTitle}
            {modal === "nup" && t.modalNupTitle}
            {modal === "booklet" && t.modalBookletTitle}
            {modal === "page_numbers" && t.modalPageNumbersTitle}
            {modal === "watermark" && t.modalWatermarkTitle}
            {modal === "export" && t.modalExportTitle}
            {modal === "doc_info" && t.modalDocInfoTitle}
            {modal === "compress" && t.modalCompressTitle}
            {modal === "signature_pad" && t.modalSignatureTitle}
            {modal === "ocr" && t.ocrTitle}
          </span>
          <button type="button" className="icon-btn" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="modal-body">
          {modal === "split_page" && doc && (
            <>
              <div className="floating-row">
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => {
                    setCols(2);
                    setRows(1);
                  }}
                >
                  {t.presetSplitA3}
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => {
                    setCols(1);
                    setRows(2);
                  }}
                >
                  {t.presetSplitVert}
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => {
                    setCols(2);
                    setRows(2);
                  }}
                >
                  {t.presetSplit4}
                </button>
              </div>
              <div className="floating-row">
                <div className="field-row">
                  <label>{t.colsLabel}</label>
                  <input
                    type="number"
                    className="input"
                    min={1}
                    max={8}
                    value={cols}
                    onChange={(e) => setCols(Number(e.target.value) || 1)}
                  />
                </div>
                <div className="field-row">
                  <label>{t.rowsLabel}</label>
                  <input
                    type="number"
                    className="input"
                    min={1}
                    max={8}
                    value={rows}
                    onChange={(e) => setRows(Number(e.target.value) || 1)}
                  />
                </div>
              </div>
              <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={scopeAll}
                  onChange={(e) => setScopeAll(e.target.checked)}
                />
                {t.applyAllPagesDefaultCurrent(doc.page_count, currentPage + 1)}
              </label>
            </>
          )}

          {modal === "resize_page" && doc && (
            <>
              <div className="field-row">
                <label>{t.targetPaperLabel}</label>
                <select value={paperKey} onChange={(e) => setPaperKey(e.target.value)}>
                  <option value="A4_P">{t.paperA4P}</option>
                  <option value="A4_L">{t.paperA4L}</option>
                  <option value="A3_P">{t.paperA3P}</option>
                  <option value="A3_L">{t.paperA3L}</option>
                  <option value="LETTER_P">{t.paperLetterP}</option>
                </select>
              </div>
              <div className="field-row">
                <label>{t.fitModeLabel}</label>
                <select value={fitMode} onChange={(e) => setFitMode(e.target.value as FitMode)}>
                  <option value="fit">{t.fitModeFit}</option>
                  <option value="fill">{t.fitModeFill}</option>
                  <option value="stretch">{t.fitModeStretch}</option>
                </select>
              </div>
              <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={scopeAll}
                  onChange={(e) => setScopeAll(e.target.checked)}
                />
                {t.applyAllPages}
              </label>
            </>
          )}

          {modal === "split_file" && doc && (
            <div className="field-row">
              <label>{t.splitEveryNLabel(doc.page_count)}</label>
              <input
                type="number"
                className="input"
                min={1}
                max={doc.page_count}
                value={splitEveryN}
                onChange={(e) => setSplitEveryN(Math.max(1, Number(e.target.value) || 1))}
              />
            </div>
          )}

          {modal === "merge" && (
            <>
              <button
                type="button"
                className="icon-btn"
                onClick={async () => {
                  const picked = await pdfApi.pickPdfOrImageFiles();
                  if (!picked) return;
                  const arr = Array.isArray(picked) ? picked : [picked];
                  const next: MergeInput[] = arr.map((p) =>
                    p.toLowerCase().endsWith(".pdf")
                      ? { kind: "pdf", path: p }
                      : { kind: "image", path: p, width_pt: 595.28, height_pt: 841.89 }
                  );
                  setMergeList((prev) => [...prev, ...next]);
                }}
              >
                {t.addPdfImgBtn}
              </button>
              <div style={{ maxHeight: 180, overflowY: "auto", fontSize: 12 }}>
                {mergeList.map((m, idx) => (
                  <div
                    key={idx}
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      padding: "4px 6px",
                      borderBottom: "1px solid var(--border)",
                    }}
                  >
                    <span>
                      {idx + 1}. {m.path.split(/[\\/]/).pop()}
                    </span>
                    <button
                      type="button"
                      className="icon-btn"
                      onClick={() => setMergeList((prev) => prev.filter((_, i) => i !== idx))}
                    >
                      {t.delete}
                    </button>
                  </div>
                ))}
              </div>
              <div className="field-row">
                <label>{t.mergeModeLabel}</label>
                <select
                  value={flattenDpi}
                  onChange={(e) => setFlattenDpi(Number(e.target.value))}
                >
                  <option value={0}>{t.mergeVector}</option>
                  <option value={200}>{t.mergeFlatten}</option>
                </select>
              </div>
            </>
          )}

          {modal === "nup" && (
            <>
              <div className="field-row">
                <label>{t.nupPagesPerSheet}</label>
                <select
                  value={nupMode}
                  onChange={(e) => setNupMode(e.target.value as "2" | "4" | "6" | "9")}
                >
                  <option value="2">{t.nup2}</option>
                  <option value="4">{t.nup4}</option>
                  <option value="6">{t.nup6}</option>
                  <option value="9">{t.nup9}</option>
                </select>
              </div>
              <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={nupBorder}
                  onChange={(e) => setNupBorder(e.target.checked)}
                />
                {t.nupDrawBorder}
              </label>
            </>
          )}

          {modal === "booklet" && (
            <>
              <div className="field-row">
                <label>{t.bookletGutter}</label>
                <input
                  type="number"
                  className="input"
                  min={0}
                  max={72}
                  value={bkGutter}
                  onChange={(e) => setBkGutter(Number(e.target.value) || 0)}
                />
              </div>
              <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={bkFold}
                  onChange={(e) => setBkFold(e.target.checked)}
                />
                {t.bookletFoldLine}
              </label>
              <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={bkRtl}
                  onChange={(e) => setBkRtl(e.target.checked)}
                />
                {t.bookletRtl}
              </label>
            </>
          )}

          {modal === "page_numbers" && (
            <>
              <div className="field-row">
                <label>{t.pageNumFormat}</label>
                <input
                  className="input"
                  value={pnFormat}
                  onChange={(e) => setPnFormat(e.target.value)}
                />
              </div>
              <div className="field-row">
                <label>{t.pageNumPosition}</label>
                <select value={pnPos} onChange={(e) => setPnPos(e.target.value)}>
                  <option value="bottom-center">{t.posBottomCenter}</option>
                  <option value="bottom-right">{t.posBottomRight}</option>
                  <option value="bottom-left">{t.posBottomLeft}</option>
                  <option value="top-center">{t.posTopCenter}</option>
                  <option value="top-right">{t.posTopRight}</option>
                </select>
              </div>
              <div className="field-row">
                <label>{t.pageNumStart}</label>
                <input
                  type="number"
                  className="input"
                  value={pnStart}
                  onChange={(e) => setPnStart(Number(e.target.value) || 1)}
                />
              </div>
            </>
          )}

          {modal === "watermark" && (
            <>
              <div className="field-row">
                <label>{t.watermarkText}</label>
                <input
                  className="input"
                  value={wmText}
                  onChange={(e) => setWmText(e.target.value)}
                />
              </div>
              <div className="floating-row">
                <div className="field-row">
                  <label>{t.watermarkSize}</label>
                  <input
                    type="number"
                    className="input"
                    value={wmSize}
                    onChange={(e) => setWmSize(Number(e.target.value) || 40)}
                  />
                </div>
                <div className="field-row">
                  <label>{t.watermarkAngle}</label>
                  <input
                    type="number"
                    className="input"
                    value={wmAngle}
                    onChange={(e) => setWmAngle(Number(e.target.value) || 0)}
                  />
                </div>
              </div>
            </>
          )}

          {modal === "export" && doc && (
            <>
              <div className="field-row">
                <label>{t.exportFormatLabel}</label>
                <select
                  value={exportFormat}
                  onChange={(e) => setExportFormat(e.target.value as "png" | "jpg" | "txt")}
                >
                  <option value="png">{t.exportPng}</option>
                  <option value="jpg">{t.exportJpg}</option>
                  <option value="txt">{t.exportTxt}</option>
                </select>
              </div>
              {exportFormat !== "txt" && (
                <div className="field-row">
                  <label>{t.exportDpiLabel}</label>
                  <select value={exportDpi} onChange={(e) => setExportDpi(Number(e.target.value))}>
                    <option value={150}>150 DPI</option>
                    <option value={200}>200 DPI</option>
                    <option value={300}>300 DPI</option>
                  </select>
                </div>
              )}
              <label style={{ display: "flex", gap: 6, alignItems: "center" }}>
                <input
                  type="checkbox"
                  checked={exportScopeAll}
                  onChange={(e) => setExportScopeAll(e.target.checked)}
                />
                {t.scopeAllPages(doc.page_count)}
              </label>
            </>
          )}

          {modal === "doc_info" && doc && (
            <>
              {metaInfo && (
                <div className="inspector-stat-pill">
                  {t.metaVersion}: <strong>{metaInfo.pdf_version}</strong> · {t.metaPages}:{" "}
                  <strong>{metaInfo.page_count}</strong> · {t.metaFileSize}:{" "}
                  <strong>{Math.max(1, Math.round(metaInfo.file_size_bytes / 1024))} KB</strong> ·{" "}
                  <strong>
                    {metaInfo.is_encrypted ? t.securityEncryptedBadge : t.securityUnlockedBadge}
                  </strong>
                </div>
              )}
              <div className="field-row">
                <label>{t.metaTitle}</label>
                <input
                  className="input"
                  value={metaTitle}
                  onChange={(e) => setMetaTitle(e.target.value)}
                />
              </div>
              <div className="field-row">
                <label>{t.metaAuthor}</label>
                <input
                  className="input"
                  value={metaAuthor}
                  onChange={(e) => setMetaAuthor(e.target.value)}
                />
              </div>
              <div className="field-row">
                <label>{t.metaSubject}</label>
                <input
                  className="input"
                  value={metaSubject}
                  onChange={(e) => setMetaSubject(e.target.value)}
                />
              </div>
              <div className="field-row">
                <label>{t.metaKeywords}</label>
                <input
                  className="input"
                  value={metaKeywords}
                  onChange={(e) => setMetaKeywords(e.target.value)}
                />
              </div>
              <div
                style={{
                  borderTop: "1px solid var(--border)",
                  paddingTop: 10,
                  marginTop: 4,
                  display: "flex",
                  flexDirection: "column",
                  gap: 8,
                }}
              >
                <strong style={{ fontSize: 12 }}>{t.securitySection}</strong>
                <div className="floating-row">
                  <div className="field-row" style={{ flex: 1 }}>
                    <label>{t.securityNewPwLabel}</label>
                    <input
                      type="password"
                      className="input"
                      value={newPassword}
                      onChange={(e) => setNewPassword(e.target.value)}
                    />
                  </div>
                  <div className="field-row" style={{ flex: 1 }}>
                    <label>{t.securityConfirmPwLabel}</label>
                    <input
                      type="password"
                      className="input"
                      value={confirmPassword}
                      onChange={(e) => setConfirmPassword(e.target.value)}
                    />
                  </div>
                </div>
                <div className="floating-row">
                  <button
                    type="button"
                    className="secondary-btn"
                    disabled={!newPassword}
                    onClick={async () => {
                      if (newPassword !== confirmPassword) {
                        onNotify(t.securityPwMismatch);
                        return;
                      }
                      try {
                        const updated = await pdfApi.setDocPassword(doc.doc_id, newPassword);
                        onDocUpdated(updated, t.toastPasswordSet);
                        setNewPassword("");
                        setConfirmPassword("");
                        setMetaInfo((prev) => (prev ? { ...prev, is_encrypted: true } : prev));
                      } catch (err) {
                        onNotify(t.errPassword(String(err)));
                      }
                    }}
                  >
                    {t.securitySetPwBtn}
                  </button>
                  {metaInfo?.is_encrypted && (
                    <button
                      type="button"
                      className="danger-btn"
                      onClick={async () => {
                        try {
                          const updated = await pdfApi.setDocPassword(doc.doc_id, null);
                          onDocUpdated(updated, t.toastPasswordRemoved);
                          setMetaInfo((prev) => (prev ? { ...prev, is_encrypted: false } : prev));
                        } catch (err) {
                          onNotify(t.errPassword(String(err)));
                        }
                      }}
                    >
                      {t.securityRemovePwBtn}
                    </button>
                  )}
                </div>
              </div>
            </>
          )}

          {modal === "compress" && doc && (
            <div className="field-row">
              <label>{t.compressPresetLabel}</label>
              <select
                value={compressPreset}
                onChange={(e) => setCompressPreset(e.target.value as CompressPreset)}
              >
                <option value="high">{t.compressHigh}</option>
                <option value="balanced">{t.compressBalanced}</option>
                <option value="strong">{t.compressStrong}</option>
              </select>
            </div>
          )}

          {modal === "signature_pad" && (
            <>
              <div style={{ fontSize: 12, color: "var(--text-muted)" }}>{t.signatureHint}</div>
              <canvas
                ref={sigCanvasRef}
                width={460}
                height={180}
                className="signature-pad-canvas"
                onMouseDown={(e) => {
                  const c = sigCanvasRef.current;
                  const ctx = c?.getContext("2d");
                  if (!c || !ctx) return;
                  const r = c.getBoundingClientRect();
                  sigDrawingRef.current = true;
                  ctx.strokeStyle = "#143c96";
                  ctx.lineWidth = 3;
                  ctx.lineCap = "round";
                  ctx.lineJoin = "round";
                  ctx.beginPath();
                  ctx.moveTo(e.clientX - r.left, e.clientY - r.top);
                }}
                onMouseMove={(e) => {
                  if (!sigDrawingRef.current) return;
                  const c = sigCanvasRef.current;
                  const ctx = c?.getContext("2d");
                  if (!c || !ctx) return;
                  const r = c.getBoundingClientRect();
                  ctx.lineTo(e.clientX - r.left, e.clientY - r.top);
                  ctx.stroke();
                }}
                onMouseUp={() => {
                  sigDrawingRef.current = false;
                }}
                onMouseLeave={() => {
                  sigDrawingRef.current = false;
                }}
              />
              <div>
                <button
                  type="button"
                  className="secondary-btn"
                  onClick={() => {
                    const c = sigCanvasRef.current;
                    c?.getContext("2d")?.clearRect(0, 0, c.width, c.height);
                  }}
                >
                  {t.signatureClearBtn}
                </button>
              </div>
            </>
          )}

          {modal === "ocr" && doc && (
            <>
              <div className="field-row">
                <label>{t.ocrLangLabel}</label>
                <select
                  data-tool="ocr-lang-select"
                  value={ocrLangTag}
                  onChange={(e) => setOcrLangTag(e.target.value)}
                  disabled={ocrLangs.length === 0}
                >
                  {ocrLangs.map((l) => (
                    <option key={l.tag} value={l.tag}>
                      {l.display_name} ({l.tag})
                    </option>
                  ))}
                </select>
              </div>

              {ocrLangsLoaded &&
                !ocrLangs.some(
                  (l) => l.is_vietnamese || l.tag.toLowerCase().startsWith("vi")
                ) && (
                  <div className="inspector-stat-pill" style={{ fontSize: 11.5 }}>
                    {t.ocrViMissingHint}
                  </div>
                )}

              <div className="field-row">
                <label>{t.applyScope}</label>
                <select
                  value={ocrScopeAll ? "all" : "current"}
                  onChange={(e) => setOcrScopeAll(e.target.value === "all")}
                >
                  <option value="current">{t.scopeCurrentPage(currentPage + 1)}</option>
                  <option value="all">{t.scopeAllPages(doc.page_count)}</option>
                </select>
              </div>

              <label style={{ display: "flex", gap: 6, alignItems: "center", fontSize: 12 }}>
                <input
                  type="checkbox"
                  data-tool="ocr-searchable-layer"
                  checked={ocrSearchableLayer}
                  onChange={(e) => setOcrSearchableLayer(e.target.checked)}
                />
                {t.ocrSearchableLayer}
              </label>

              {ocrResultText !== null && (
                <div className="field-row">
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                    }}
                  >
                    <label>{t.ocrResultLabel}</label>
                    <button
                      type="button"
                      className="secondary-btn"
                      data-tool="ocr-copy-btn"
                      onClick={() => {
                        navigator.clipboard?.writeText(ocrResultText).catch(() => {});
                        onNotify(t.toastCopiedText(ocrResultText.length));
                      }}
                    >
                      {t.copyText}
                    </button>
                  </div>
                  <div
                    className="ocr-result-box"
                    style={{ userSelect: "text", whiteSpace: "pre-wrap" }}
                  >
                    {ocrResultText}
                  </div>
                </div>
              )}
            </>
          )}
        </div>

        <div className="modal-foot">
          <button type="button" className="secondary-btn" onClick={onClose}>
            {t.cancel}
          </button>
          <button
            type="button"
            className="primary-btn"
            disabled={modal === "ocr" && ocrRunning}
            onClick={async () => {
              try {
                if (modal === "split_page" && doc) {
                  const pages = scopeAll ? allPages : [currentPage];
                  const updated = await pdfApi.splitPageGrid(doc.doc_id, pages, cols, rows);
                  onDocUpdated(updated, t.toastSplitGrid(cols, rows, updated.page_count));
                } else if (modal === "resize_page" && doc) {
                  const [tw, th] = PAPER_SIZES[paperKey];
                  const pages = scopeAll ? allPages : [currentPage];
                  const updated = await pdfApi.resizePages(doc.doc_id, pages, tw, th, fitMode);
                  onDocUpdated(updated, t.toastResized);
                } else if (modal === "split_file" && doc) {
                  const dir = await pdfApi.pickFolder();
                  if (!dir || Array.isArray(dir)) return;
                  const ranges: number[][] = [];
                  for (let i = 0; i < doc.page_count; i += splitEveryN) {
                    ranges.push(
                      Array.from(
                        { length: Math.min(splitEveryN, doc.page_count - i) },
                        (_, k) => i + k
                      )
                    );
                  }
                  const base = doc.file_name.replace(/\.pdf$/i, "");
                  const files = await pdfApi.splitPdfToFolder(doc.doc_id, ranges, dir, base);
                  onNotify(t.toastSplitFiles(files.length, dir));
                } else if (modal === "merge") {
                  if (mergeList.length === 0) return;
                  const out = await pdfApi.pickSavePdf("merged.pdf");
                  if (!out) return;
                  await pdfApi.mergeFilesToPdf(mergeList, flattenDpi || null, out);
                  onNotify(t.toastMerged(out));
                } else if (modal === "nup" && doc) {
                  const out = await pdfApi.pickSavePdf("nup.pdf");
                  if (!out) return;
                  const map = {
                    "2": [2, 1, 841.89, 595.28],
                    "4": [2, 2, 595.28, 841.89],
                    "6": [3, 2, 841.89, 595.28],
                    "9": [3, 3, 595.28, 841.89],
                  } as const;
                  const [nc, nr, sw, sh] = map[nupMode];
                  await pdfApi.buildNupToFile(
                    doc.doc_id,
                    nc,
                    nr,
                    sw,
                    sh,
                    18,
                    8,
                    nupBorder,
                    out
                  );
                  onNotify(t.toastNupExported(out));
                } else if (modal === "booklet" && doc) {
                  const out = await pdfApi.pickSavePdf("booklet.pdf");
                  if (!out) return;
                  await pdfApi.buildBookletToFile(
                    doc.doc_id,
                    841.89,
                    595.28,
                    bkGutter,
                    bkFold,
                    bkRtl,
                    out
                  );
                  onNotify(t.toastBookletExported(out));
                } else if (modal === "page_numbers" && doc) {
                  const updated = await pdfApi.applyPageNumbers(doc.doc_id, {
                    pages: allPages,
                    position: pnPos,
                    start_number: pnStart,
                    format: pnFormat,
                    font_family: "Arial",
                    font_size: 10,
                    color_rgba: [40, 40, 40, 255],
                    margin_pt: 20,
                  });
                  onDocUpdated(updated, t.toastPageNumbersApplied);
                } else if (modal === "watermark" && doc) {
                  const updated = await pdfApi.applyWatermark(doc.doc_id, {
                    pages: allPages,
                    text: wmText,
                    font_family: "Arial",
                    font_size: wmSize,
                    color_rgba: [217, 74, 39, 95],
                    angle_deg: wmAngle,
                  });
                  onDocUpdated(updated, t.toastWatermarkApplied);
                } else if (modal === "export" && doc) {
                  const pages = exportScopeAll ? allPages : [currentPage];
                  if (exportFormat === "txt") {
                    const out = await pdfApi.pickSaveTxt(
                      `${doc.file_name.replace(/\.pdf$/i, "")}.txt`
                    );
                    if (!out) return;
                    const saved = await pdfApi.exportDocToText(doc.doc_id, pages, out);
                    onNotify(t.toastExportedText(saved));
                  } else {
                    const dir = await pdfApi.pickFolder();
                    if (!dir || Array.isArray(dir)) return;
                    const files = await pdfApi.exportPagesToImages(
                      doc.doc_id,
                      pages,
                      dir,
                      exportFormat,
                      exportDpi
                    );
                    onNotify(t.toastExportedImages(files.length, dir));
                  }
                } else if (modal === "doc_info" && doc) {
                  const updated = await pdfApi.setDocMetadata(doc.doc_id, {
                    title: metaTitle,
                    author: metaAuthor,
                    subject: metaSubject,
                    keywords: metaKeywords,
                  });
                  onDocUpdated(updated, t.toastMetaSaved);
                } else if (modal === "compress" && doc) {
                  const res = await pdfApi.compressPdf(doc.doc_id, compressPreset);
                  const beforeKb = Math.max(1, Math.round(res.original_bytes / 1024));
                  const afterKb = Math.max(1, Math.round(res.compressed_bytes / 1024));
                  const pct = Math.max(
                    0,
                    Math.round((1 - res.compressed_bytes / Math.max(1, res.original_bytes)) * 100)
                  );
                  onDocUpdated(res.doc_info, t.toastCompressed(beforeKb, afterKb, pct));
                } else if (modal === "signature_pad") {
                  const c = sigCanvasRef.current;
                  if (c && onPlaceSignature) {
                    const dataUrl = c.toDataURL("image/png");
                    const b64 = dataUrl.split(",")[1] ?? "";
                    const bin = atob(b64);
                    const arr = new Array<number>(bin.length);
                    for (let i = 0; i < bin.length; i++) {
                      arr[i] = bin.charCodeAt(i);
                    }
                    await onPlaceSignature(arr);
                  }
                } else if (modal === "ocr" && doc) {
                  if (ocrRunning) return;
                  setOcrRunning(true);
                  try {
                    const pages = ocrScopeAll ? allPages : [currentPage];
                    const res = await pdfApi.ocrPages(doc.doc_id, {
                      pages,
                      lang_tag: ocrLangTag || null,
                      embed_searchable_layer: ocrSearchableLayer,
                    });
                    setOcrResultText(res.recognized_text);
                    onDocUpdated(
                      res.doc_info,
                      t.toastOcrDone(res.pages_processed, res.words_recognized)
                    );
                    return;
                  } finally {
                    setOcrRunning(false);
                  }
                }
                onClose();
              } catch (err) {
                onNotify(t.errGeneric(String(err)));
              }
            }}
          >
            {modal === "export"
              ? t.exportNowBtn
              : modal === "doc_info"
              ? t.metaSaveBtn
              : modal === "compress"
              ? t.compressNowBtn
              : modal === "signature_pad"
              ? t.signaturePlaceBtn
              : modal === "ocr"
              ? ocrRunning
                ? t.applying
                : t.ocrRunBtn
              : t.execute}
          </button>
        </div>
      </div>
    </div>
  );
};
