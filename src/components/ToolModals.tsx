import React, { useEffect, useRef, useState } from "react";
import { pdfApi } from "../api/pdfApi";
import { fetchCachedThumbUrl, getCachedThumbUrl } from "../api/renderCache";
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
  onOpenGeneratedDoc?: (info: DocInfo, msg: string) => void;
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

const SHEET_BASE_PT: Record<"A4" | "A3" | "LETTER", [number, number]> = {
  A4: [595.28, 841.89],
  A3: [841.89, 1190.55],
  LETTER: [612.0, 792.0],
};

const PN_COLOR_SWATCHES = ["#282828", "#000000", "#64748b", "#1e3a8a"] as const;

function hexToRgba(hex: string): [number, number, number, number] {
  const clean = hex.replace("#", "");
  const r = parseInt(clean.slice(0, 2), 16) || 40;
  const g = parseInt(clean.slice(2, 4), 16) || 40;
  const b = parseInt(clean.slice(4, 6), 16) || 40;
  return [r, g, b, 255];
}

function toRomanUpper(n: number): string {
  if (!Number.isFinite(n) || n <= 0 || n >= 4000) return String(n);
  const table: [number, string][] = [
    [1000, "M"],
    [900, "CM"],
    [500, "D"],
    [400, "CD"],
    [100, "C"],
    [90, "XC"],
    [50, "L"],
    [40, "XL"],
    [10, "X"],
    [9, "IX"],
    [5, "V"],
    [4, "IV"],
    [1, "I"],
  ];
  let rem = Math.floor(n);
  let out = "";
  for (const [val, sym] of table) {
    while (rem >= val) {
      out += sym;
      rem -= val;
    }
  }
  return out;
}

function toAlphaUpper(n: number): string {
  if (!Number.isFinite(n) || n <= 0) return String(n);
  let rem = Math.floor(n);
  let out = "";
  while (rem > 0) {
    rem -= 1;
    out = String.fromCharCode(65 + (rem % 26)) + out;
    rem = Math.floor(rem / 26);
  }
  return out;
}

function formatPageNumberPreview(template: string, num: number, total: number): string {
  const safeNum = Math.max(0, Math.floor(num));
  const safeTotal = Math.max(1, Math.floor(total));
  const romanUpper = toRomanUpper(num);
  const alphaUpper = toAlphaUpper(num);
  return template
    .replace(/\{n:03\}/g, String(safeNum).padStart(3, "0"))
    .replace(/\{total:03\}/g, String(safeTotal).padStart(3, "0"))
    .replace(/\{n:02\}/g, String(safeNum).padStart(2, "0"))
    .replace(/\{total:02\}/g, String(safeTotal).padStart(2, "0"))
    .replace(/\{ROMAN\}/g, romanUpper)
    .replace(/\{roman\}/g, romanUpper.toLowerCase())
    .replace(/\{ALPHA\}/g, alphaUpper)
    .replace(/\{alpha\}/g, alphaUpper.toLowerCase())
    .replace(/\{n\}/g, String(num))
    .replace(/\{total\}/g, String(safeTotal));
}

export const ToolModals: React.FC<ToolModalsProps> = ({
  lang,
  modal,
  doc,
  currentPage,
  onClose,
  onDocUpdated,
  onOpenGeneratedDoc,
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
  const [nupPaper, setNupPaper] = useState<"A4" | "A3" | "LETTER">("A4");
  const [nupMargin, setNupMargin] = useState(18);
  const [nupGap, setNupGap] = useState(8);
  const [nupBorder, setNupBorder] = useState(true);

  const [bkPaper, setBkPaper] = useState<"A4" | "A3" | "LETTER">("A4");
  const [bkGutter, setBkGutter] = useState(12);
  const [bkFold, setBkFold] = useState(true);
  const [bkRtl, setBkRtl] = useState(false);
  const [previewThumbs, setPreviewThumbs] = useState<Record<number, string>>({});

  const [pnFormat, setPnFormat] = useState<string>(t.pageNumFormatDefault);
  const [pnIsCustom, setPnIsCustom] = useState(false);
  const [pnPos, setPnPos] = useState("bottom-center");
  const [pnStart, setPnStart] = useState(1);
  const [pnFontSize, setPnFontSize] = useState(10);
  const [pnMargin, setPnMargin] = useState(20);
  const [pnColor, setPnColor] = useState<string>("#282828");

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

  const docRevision = doc?.revision ?? 0;
  const docPageCount = doc?.page_count ?? 0;

  useEffect(() => {
    if ((modal !== "nup" && modal !== "booklet") || !docId || docPageCount === 0) {
      return;
    }
    let alive = true;
    const visibleSet = new Set<number>();
    const ordered: number[] = [];
    const pushPage = (idx: number) => {
      if (idx >= 0 && idx < docPageCount && !visibleSet.has(idx)) {
        visibleSet.add(idx);
        ordered.push(idx);
      }
    };

    if (modal === "nup") {
      const perSheet = { "2": 2, "4": 4, "6": 6, "9": 9 }[nupMode];
      const maxSheets = Math.min(Math.max(1, Math.ceil(docPageCount / perSheet)), 12);
      for (let i = 0; i < maxSheets * perSheet && i < docPageCount; i++) {
        pushPage(i);
      }
    } else {
      const padded = Math.max(4, Math.ceil(docPageCount / 4) * 4);
      const maxSheets = Math.min(padded / 4, 8);
      for (let s = 0; s < maxSheets; s++) {
        const fl = padded - 1 - 2 * s;
        const fr = 2 * s;
        const bl = 2 * s + 1;
        const br = padded - 2 - 2 * s;
        for (const p of bkRtl ? [fr, fl, br, bl] : [fl, fr, bl, br]) {
          pushPage(p);
        }
      }
    }

    const initial: Record<number, string> = {};
    const missing: number[] = [];
    for (const pIdx of ordered) {
      const hit = getCachedThumbUrl(docId, docRevision, pIdx, 240);
      if (hit) initial[pIdx] = hit;
      else missing.push(pIdx);
    }
    setPreviewThumbs((prev) => ({ ...prev, ...initial }));

    let cursor = 0;
    const pump = async () => {
      while (alive && cursor < missing.length) {
        const pIdx = missing[cursor++];
        try {
          const url = await fetchCachedThumbUrl(docId, docRevision, pIdx, 240, () => !alive);
          if (alive) {
            setPreviewThumbs((prev) => ({ ...prev, [pIdx]: url }));
          }
        } catch {}
      }
    };
    void Promise.all([pump(), pump(), pump()]);
    return () => {
      alive = false;
    };
  }, [modal, docId, docRevision, docPageCount, nupMode, bkRtl]);

  if (!modal || modal === "print" || modal === "digital_sign" || modal === "verify_sig") return null;
  const allPages = doc ? Array.from({ length: doc.page_count }, (_, i) => i) : [];
  const isWidePreviewModal = modal === "nup" || modal === "booklet";
  const isPnModal = modal === "page_numbers";

  const nupGridSpec = {
    "2": { cols: 2, rows: 1, landscape: true },
    "4": { cols: 2, rows: 2, landscape: false },
    "6": { cols: 3, rows: 2, landscape: true },
    "9": { cols: 3, rows: 3, landscape: false },
  }[nupMode];

  const nupPerSheet = nupGridSpec.cols * nupGridSpec.rows;
  const nupTotalSheets = doc ? Math.max(1, Math.ceil(doc.page_count / nupPerSheet)) : 0;
  const nupSheets: (number | null)[][] = [];
  if (modal === "nup" && doc) {
    const maxPreviewSheets = Math.min(nupTotalSheets, 12);
    for (let s = 0; s < maxPreviewSheets; s++) {
      const slots: (number | null)[] = [];
      for (let k = 0; k < nupPerSheet; k++) {
        const pIdx = s * nupPerSheet + k;
        slots.push(pIdx < doc.page_count ? pIdx : null);
      }
      nupSheets.push(slots);
    }
  }

  const bkPadded = doc ? Math.max(4, Math.ceil(doc.page_count / 4) * 4) : 4;
  const bkTotalPhysicalSheets = bkPadded / 4;
  const bkTotalSides = bkTotalPhysicalSheets * 2;
  const bookletSpreads: { sheetNum: number; isFront: boolean; left: number | null; right: number | null }[] = [];
  if (modal === "booklet" && doc) {
    const maxSheets = Math.min(bkTotalPhysicalSheets, 8);
    const pageOrNull = (idx: number) => (idx >= 0 && idx < doc.page_count ? idx : null);
    for (let s = 0; s < maxSheets; s++) {
      const fl = bkPadded - 1 - 2 * s;
      const fr = 2 * s;
      const bl = 2 * s + 1;
      const br = bkPadded - 2 - 2 * s;
      bookletSpreads.push({
        sheetNum: s + 1,
        isFront: true,
        left: pageOrNull(bkRtl ? fr : fl),
        right: pageOrNull(bkRtl ? fl : fr),
      });
      bookletSpreads.push({
        sheetNum: s + 1,
        isFront: false,
        left: pageOrNull(bkRtl ? br : bl),
        right: pageOrNull(bkRtl ? bl : br),
      });
    }
  }

  const pnPresets: { template: string; label: string }[] = [
    { template: "{n}", label: t.pnStylePlain },
    { template: "{n}/{total}", label: t.pnStyleSlash },
    { template: "{n} / {total}", label: t.pnStyleSlashSpaced },
    { template: t.pnTplPageSlash, label: t.pnStylePageSlash },
    { template: t.pnTplPageSlashSpaced, label: t.pnStylePageSlashSpaced },
    { template: t.pnTplPageOf, label: t.pnStylePageOf },
    { template: t.pnTplPageOnly, label: t.pnStylePageOnly },
    { template: "- {n} -", label: t.pnStyleDash },
    { template: "— {n} —", label: t.pnStyleEmDash },
    { template: "[{n}]", label: t.pnStyleBracket },
    { template: "{n:02} / {total:02}", label: t.pnStylePadded },
    { template: "{roman}", label: t.pnStyleRomanLower },
    { template: "{ROMAN}", label: t.pnStyleRomanUpper },
    { template: "{ALPHA}", label: t.pnStyleAlphaUpper },
  ];

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className={`modal-card${isWidePreviewModal ? " wide" : ""}${isPnModal ? " pn-modal" : ""}`}
        onClick={(e) => e.stopPropagation()}
      >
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

        <div className={`modal-body${isWidePreviewModal ? " impose-body" : ""}`}>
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

          {modal === "nup" && doc && (
            <div className="impose-split">
              <div className="impose-controls">
                <div className="field-row">
                  <label>{t.nupPagesPerSheet}</label>
                  <div className="nup-preset-grid">
                    {(
                      [
                        { id: "2", cols: 2, rows: 1, title: t.nupPreset2Title, sub: t.nupPreset2Sub },
                        { id: "4", cols: 2, rows: 2, title: t.nupPreset4Title, sub: t.nupPreset4Sub },
                        { id: "6", cols: 3, rows: 2, title: t.nupPreset6Title, sub: t.nupPreset6Sub },
                        { id: "9", cols: 3, rows: 3, title: t.nupPreset9Title, sub: t.nupPreset9Sub },
                      ] as const
                    ).map((preset) => (
                      <button
                        key={preset.id}
                        type="button"
                        data-tool={`nup-preset-${preset.id}`}
                        className={`nup-preset-card${nupMode === preset.id ? " active" : ""}`}
                        onClick={() => setNupMode(preset.id)}
                      >
                        <div
                          className={`nup-mini-sheet ${preset.cols > preset.rows ? "landscape" : "portrait"}`}
                          style={{
                            gridTemplateColumns: `repeat(${preset.cols}, 1fr)`,
                            gridTemplateRows: `repeat(${preset.rows}, 1fr)`,
                          }}
                        >
                          {Array.from({ length: preset.cols * preset.rows }).map((_, i) => (
                            <span key={i} className="nup-mini-cell" />
                          ))}
                        </div>
                        <span className="nup-preset-title">{preset.title}</span>
                        <span className="nup-preset-sub">{preset.sub}</span>
                      </button>
                    ))}
                  </div>
                </div>

                <div className="field-row">
                  <label>{t.imposePaperLabel}</label>
                  <select
                    value={nupPaper}
                    onChange={(e) => setNupPaper(e.target.value as "A4" | "A3" | "LETTER")}
                  >
                    <option value="A4">{t.imposePaperA4}</option>
                    <option value="A3">{t.imposePaperA3}</option>
                    <option value="LETTER">{t.imposePaperLetter}</option>
                  </select>
                </div>

                <div className="impose-two-col">
                  <div className="field-row">
                    <label>{t.imposeMarginLabel}</label>
                    <input
                      type="number"
                      className="input"
                      min={0}
                      max={72}
                      value={nupMargin}
                      onChange={(e) =>
                        setNupMargin(Math.max(0, Math.min(72, Number(e.target.value) || 0)))
                      }
                    />
                  </div>
                  <div className="field-row">
                    <label>{t.imposeGapLabel}</label>
                    <input
                      type="number"
                      className="input"
                      min={0}
                      max={40}
                      value={nupGap}
                      onChange={(e) =>
                        setNupGap(Math.max(0, Math.min(40, Number(e.target.value) || 0)))
                      }
                    />
                  </div>
                </div>

                <label className="impose-toggle-card">
                  <input
                    type="checkbox"
                    checked={nupBorder}
                    onChange={(e) => setNupBorder(e.target.checked)}
                  />
                  <span>{t.nupDrawBorder}</span>
                </label>

                <div className="impose-summary-card">
                  <div className="impose-summary-title">{t.imposeSummaryTitle}</div>
                  <div className="impose-summary-row">
                    <span>{t.imposeSourcePages}</span>
                    <strong>{doc.page_count}</strong>
                  </div>
                  <div className="impose-summary-row">
                    <span>{t.imposeOutputSheets}</span>
                    <strong>{nupTotalSheets}</strong>
                  </div>
                  <div className="impose-summary-row">
                    <span>{t.imposePaperLabel}</span>
                    <strong>
                      {nupPaper} · {nupGridSpec.cols}×{nupGridSpec.rows}
                    </strong>
                  </div>
                </div>
              </div>

              <div className="impose-preview-pane">
                <div className="impose-preview-head">
                  <span>{t.previewSheetsTitle(nupTotalSheets)}</span>
                  {nupTotalSheets > nupSheets.length && (
                    <span className="impose-more-pill">
                      {t.imposeMoreSheets(nupTotalSheets - nupSheets.length)}
                    </span>
                  )}
                </div>
                <div className="impose-preview-grid" data-tool="impose-preview-grid">
                  {nupSheets.map((slots, sIdx) => (
                    <div key={sIdx} className="impose-preview-sheet" data-tool="impose-preview-sheet">
                      <div
                        className={`impose-sheet-paper ${nupGridSpec.landscape ? "landscape" : "portrait"}`}
                        style={{
                          gridTemplateColumns: `repeat(${nupGridSpec.cols}, 1fr)`,
                          gridTemplateRows: `repeat(${nupGridSpec.rows}, 1fr)`,
                          gap: `${Math.max(2, Math.min(10, Math.round(nupGap * 0.4)))}px`,
                          padding: `${Math.max(4, Math.min(14, Math.round(nupMargin * 0.35)))}px`,
                        }}
                      >
                        {slots.map((pIdx, k) => (
                          <div
                            key={k}
                            className={`impose-cell${nupBorder ? " bordered" : ""}${
                              pIdx === null ? " empty" : ""
                            }`}
                          >
                            {pIdx !== null ? (
                              previewThumbs[pIdx] ? (
                                <img src={previewThumbs[pIdx]} alt="" draggable={false} />
                              ) : (
                                <span className="impose-cell-num">{pIdx + 1}</span>
                              )
                            ) : (
                              <span className="impose-cell-empty">{t.blankSlotLabel}</span>
                            )}
                            {pIdx !== null && <span className="impose-cell-badge">{pIdx + 1}</span>}
                          </div>
                        ))}
                      </div>
                      <div className="impose-sheet-caption">{t.sheetLabel(sIdx + 1)}</div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}

          {modal === "booklet" && doc && (
            <div className="impose-split">
              <div className="impose-controls">
                <div className="field-row">
                  <label>{t.imposePaperLabel}</label>
                  <select
                    value={bkPaper}
                    onChange={(e) => setBkPaper(e.target.value as "A4" | "A3" | "LETTER")}
                  >
                    <option value="A4">{t.imposePaperA4}</option>
                    <option value="A3">{t.imposePaperA3}</option>
                    <option value="LETTER">{t.imposePaperLetter}</option>
                  </select>
                </div>

                <div className="field-row">
                  <label>{t.imposeBindingDir}</label>
                  <div className="impose-seg">
                    <button
                      type="button"
                      data-tool="booklet-ltr"
                      className={`impose-seg-btn${!bkRtl ? " active" : ""}`}
                      onClick={() => setBkRtl(false)}
                    >
                      {t.imposeBindLtr}
                    </button>
                    <button
                      type="button"
                      data-tool="booklet-rtl"
                      className={`impose-seg-btn${bkRtl ? " active" : ""}`}
                      onClick={() => setBkRtl(true)}
                    >
                      {t.imposeBindRtl}
                    </button>
                  </div>
                </div>

                <div className="field-row">
                  <div className="impose-range-head">
                    <label>{t.bookletGutter}</label>
                    <span className="impose-range-val">{bkGutter} pt</span>
                  </div>
                  <input
                    type="range"
                    min={0}
                    max={48}
                    step={2}
                    value={bkGutter}
                    onChange={(e) => setBkGutter(Number(e.target.value) || 0)}
                  />
                </div>

                <label className="impose-toggle-card">
                  <input
                    type="checkbox"
                    checked={bkFold}
                    onChange={(e) => setBkFold(e.target.checked)}
                  />
                  <span>{t.bookletFoldLine}</span>
                </label>

                <div className="impose-summary-card">
                  <div className="impose-summary-title">{t.imposeSummaryTitle}</div>
                  <div className="impose-summary-row">
                    <span>{t.imposeSourcePages}</span>
                    <strong>{doc.page_count}</strong>
                  </div>
                  <div className="impose-summary-row">
                    <span>{t.imposeBlankPadding}</span>
                    <strong>+{Math.max(0, bkPadded - doc.page_count)}</strong>
                  </div>
                  <div className="impose-summary-row">
                    <span>{t.imposeOutputSheets}</span>
                    <strong>
                      {bkTotalPhysicalSheets} ({bkTotalSides} {t.imposeOutputSides.toLowerCase()})
                    </strong>
                  </div>
                </div>

                <div className="impose-tip">{t.imposeDuplexTip}</div>
              </div>

              <div className="impose-preview-pane">
                <div className="impose-preview-head">
                  <span>{t.previewSheetsTitle(bkTotalSides)}</span>
                  {bkTotalSides > bookletSpreads.length && (
                    <span className="impose-more-pill">
                      {t.imposeMoreSheets(bkTotalSides - bookletSpreads.length)}
                    </span>
                  )}
                </div>
                <div className="impose-preview-grid" data-tool="impose-preview-grid">
                  {bookletSpreads.map((sp, idx) => (
                    <div key={idx} className="impose-preview-sheet" data-tool="impose-preview-sheet">
                      <div
                        className="impose-sheet-paper landscape booklet"
                        style={{
                          gridTemplateColumns: "1fr 1fr",
                          gap: `${Math.max(4, Math.min(20, Math.round(bkGutter * 0.5)))}px`,
                        }}
                      >
                        {bkFold && <div className="impose-fold-line" aria-hidden="true" />}
                        {[sp.left, sp.right].map((pIdx, side) => (
                          <div
                            key={side}
                            className={`impose-cell bordered${pIdx === null ? " empty" : ""}`}
                          >
                            {pIdx !== null ? (
                              previewThumbs[pIdx] ? (
                                <img src={previewThumbs[pIdx]} alt="" draggable={false} />
                              ) : (
                                <span className="impose-cell-num">{pIdx + 1}</span>
                              )
                            ) : (
                              <span className="impose-cell-empty">{t.blankSlotLabel}</span>
                            )}
                            {pIdx !== null && <span className="impose-cell-badge">{pIdx + 1}</span>}
                          </div>
                        ))}
                      </div>
                      <div className={`impose-sheet-caption${sp.isFront ? " is-front" : ""}`}>
                        {sp.isFront ? t.sheetFrontLabel(sp.sheetNum) : t.sheetBackLabel(sp.sheetNum)}
                      </div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}

          {modal === "page_numbers" && doc && (
            <div className="pn-split">
              <div className="pn-controls">
                <div className="field-row">
                  <label>{t.pnFormatPresetsLabel}</label>
                  <div className="pn-preset-grid" data-tool="pn-preset-grid">
                    {pnPresets.map((preset) => {
                      const active = !pnIsCustom && pnFormat === preset.template;
                      const example = formatPageNumberPreview(
                        preset.template,
                        pnStart,
                        doc.page_count
                      );
                      return (
                        <button
                          key={preset.template}
                          type="button"
                          data-tool="pn-preset-btn"
                          data-format={preset.template}
                          className={`pn-preset-card${active ? " active" : ""}`}
                          onClick={() => {
                            setPnIsCustom(false);
                            setPnFormat(preset.template);
                          }}
                        >
                          <span className="pn-preset-example">{example}</span>
                          <span className="pn-preset-label">{preset.label}</span>
                        </button>
                      );
                    })}
                    <button
                      type="button"
                      data-tool="pn-preset-custom"
                      className={`pn-preset-card custom${pnIsCustom ? " active" : ""}`}
                      onClick={() => setPnIsCustom(true)}
                    >
                      <span className="pn-preset-example">{t.pnPresetCustom}</span>
                      <span className="pn-preset-label">{"{n} / {total}"}</span>
                    </button>
                  </div>
                </div>

                {pnIsCustom && (
                  <div className="field-row">
                    <label>{t.pnCustomTemplateLabel}</label>
                    <input
                      className="input"
                      data-tool="pn-custom-input"
                      value={pnFormat}
                      onChange={(e) => setPnFormat(e.target.value)}
                    />
                    <div className="pn-token-row">
                      <span className="pn-token-hint">{t.pnInsertTokenHint}</span>
                      {["{n}", "{total}", "{n:02}", "{roman}", "{ROMAN}", "{ALPHA}"].map((tok) => (
                        <button
                          key={tok}
                          type="button"
                          className="pn-token-chip"
                          onClick={() => setPnFormat((prev) => `${prev}${tok}`)}
                        >
                          {tok}
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                <div className="field-row">
                  <label>{t.pageNumPosition}</label>
                  <select
                    data-tool="pn-position-select"
                    value={pnPos}
                    onChange={(e) => setPnPos(e.target.value)}
                  >
                    <option value="top-left">{t.posTopLeft}</option>
                    <option value="top-center">{t.posTopCenter}</option>
                    <option value="top-right">{t.posTopRight}</option>
                    <option value="bottom-left">{t.posBottomLeft}</option>
                    <option value="bottom-center">{t.posBottomCenter}</option>
                    <option value="bottom-right">{t.posBottomRight}</option>
                  </select>
                </div>

                <div className="pn-settings-row">
                  <div className="field-row">
                    <label>{t.pageNumStart}</label>
                    <input
                      type="number"
                      className="input"
                      min={1}
                      value={pnStart}
                      onChange={(e) => setPnStart(Math.max(1, Number(e.target.value) || 1))}
                    />
                  </div>
                  <div className="field-row">
                    <label>{t.pnFontSizeLabel}</label>
                    <input
                      type="number"
                      className="input"
                      min={7}
                      max={24}
                      value={pnFontSize}
                      onChange={(e) =>
                        setPnFontSize(Math.max(7, Math.min(24, Number(e.target.value) || 10)))
                      }
                    />
                  </div>
                  <div className="field-row">
                    <label>{t.pnMarginLabel}</label>
                    <input
                      type="number"
                      className="input"
                      min={8}
                      max={72}
                      value={pnMargin}
                      onChange={(e) =>
                        setPnMargin(Math.max(8, Math.min(72, Number(e.target.value) || 20)))
                      }
                    />
                  </div>
                </div>

                <div className="pn-color-row">
                  <span className="pn-color-label">{t.pnColorLabel}</span>
                  <div className="swatch-row">
                    {PN_COLOR_SWATCHES.map((hex) => (
                      <button
                        key={hex}
                        type="button"
                        className={`swatch-dot${pnColor === hex ? " active" : ""}`}
                        style={{ backgroundColor: hex }}
                        aria-label={hex}
                        onClick={() => setPnColor(hex)}
                      />
                    ))}
                  </div>
                </div>
              </div>

              <div className="pn-preview-col">
                <div className="pn-preview-title">{t.pnPreviewTitle}</div>
                <div className="pn-preview-page">
                  <div className="pn-anchor-row top">
                    {(["top-left", "top-center", "top-right"] as const).map((posId) => {
                      const active = pnPos === posId;
                      return (
                        <button
                          key={posId}
                          type="button"
                          data-tool={`pn-pos-${posId}`}
                          className={`pn-anchor-btn ${posId.split("-")[1]}${active ? " active" : ""}`}
                          onClick={() => setPnPos(posId)}
                        >
                          {active ? (
                            <span
                              className="pn-live-badge"
                              data-tool="pn-live-badge"
                              style={{
                                color: pnColor,
                                fontSize: `${Math.max(9, Math.min(15, pnFontSize))}px`,
                              }}
                            >
                              {formatPageNumberPreview(pnFormat, pnStart, doc.page_count)}
                            </span>
                          ) : (
                            <span className="pn-anchor-dot" />
                          )}
                        </button>
                      );
                    })}
                  </div>

                  <div className="pn-skeleton-lines" aria-hidden="true">
                    <span className="sk-title" />
                    <span className="sk-line" />
                    <span className="sk-line short" />
                    <span className="sk-gap" />
                    <span className="sk-line" />
                    <span className="sk-line" />
                    <span className="sk-line med" />
                    <span className="sk-gap" />
                    <span className="sk-line" />
                    <span className="sk-line short" />
                  </div>

                  <div className="pn-anchor-row bottom">
                    {(["bottom-left", "bottom-center", "bottom-right"] as const).map((posId) => {
                      const active = pnPos === posId;
                      return (
                        <button
                          key={posId}
                          type="button"
                          data-tool={`pn-pos-${posId}`}
                          className={`pn-anchor-btn ${posId.split("-")[1]}${active ? " active" : ""}`}
                          onClick={() => setPnPos(posId)}
                        >
                          {active ? (
                            <span
                              className="pn-live-badge"
                              data-tool="pn-live-badge"
                              style={{
                                color: pnColor,
                                fontSize: `${Math.max(9, Math.min(15, pnFontSize))}px`,
                              }}
                            >
                              {formatPageNumberPreview(pnFormat, pnStart, doc.page_count)}
                            </span>
                          ) : (
                            <span className="pn-anchor-dot" />
                          )}
                        </button>
                      );
                    })}
                  </div>
                </div>

                <div className="pn-preview-hint">{t.pnPreviewHint}</div>
                <div className="pn-seq-bar">
                  <span className="pn-seq-label">{t.pnSequenceLabel}</span>
                  <span className="pn-seq-items">
                    {[0, 1, 2]
                      .filter((offset) => offset < Math.max(1, doc.page_count))
                      .map((offset) =>
                        formatPageNumberPreview(pnFormat, pnStart + offset, doc.page_count)
                      )
                      .join("  →  ")}
                  </span>
                </div>
              </div>
            </div>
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
                  const [bw, bh] = SHEET_BASE_PT[nupPaper];
                  const sw = nupGridSpec.landscape ? bh : bw;
                  const sh = nupGridSpec.landscape ? bw : bh;
                  const created = await pdfApi.buildNupToDoc(
                    doc.doc_id,
                    nupGridSpec.cols,
                    nupGridSpec.rows,
                    sw,
                    sh,
                    nupMargin,
                    nupGap,
                    nupBorder
                  );
                  if (onOpenGeneratedDoc) {
                    onOpenGeneratedDoc(created, t.toastNupTabCreated(created.page_count));
                  } else {
                    onNotify(t.toastNupTabCreated(created.page_count));
                  }
                } else if (modal === "booklet" && doc) {
                  const [bw, bh] = SHEET_BASE_PT[bkPaper];
                  const created = await pdfApi.buildBookletToDoc(
                    doc.doc_id,
                    bh,
                    bw,
                    bkGutter,
                    bkFold,
                    bkRtl
                  );
                  if (onOpenGeneratedDoc) {
                    onOpenGeneratedDoc(created, t.toastBookletTabCreated(created.page_count));
                  } else {
                    onNotify(t.toastBookletTabCreated(created.page_count));
                  }
                } else if (modal === "page_numbers" && doc) {
                  const updated = await pdfApi.applyPageNumbers(doc.doc_id, {
                    pages: allPages,
                    position: pnPos,
                    start_number: pnStart,
                    format: pnFormat,
                    font_family: "Arial",
                    font_size: pnFontSize,
                    color_rgba: hexToRgba(pnColor),
                    margin_pt: pnMargin,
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
            {modal === "nup" || modal === "booklet"
              ? t.createNewTabBtn
              : modal === "export"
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
