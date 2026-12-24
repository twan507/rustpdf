import React, { useEffect, useMemo, useReducer, useRef, useState } from "react";
import { AlertTriangle, ChevronLeft, ChevronRight, ScanLine } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type {
  DocInfo,
  ScanCleanOptions,
  ScanCleanPageReport,
  ScanCleanProgress,
  ScanPageInfo,
} from "../types";

export interface ScanCleanModalProps {
  lang: Lang;
  doc: DocInfo;
  /** The document carries digital signatures, which cleaning destroys. */
  signed: boolean;
  currentPage: number;
  onClose: () => void;
  onDocUpdated: (info: DocInfo, msg: string) => void;
  onNotify: (msg: string) => void;
}

type Scope = "all" | "current" | "custom";
type View = "split" | "before" | "after";
type Zoom = 1 | 2 | 4;

interface Preview {
  key: string;
  report: ScanCleanPageReport;
  beforeUrl: string;
  afterUrl: string;
}

function formatBytes(n: number): string {
  if (n >= 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${Math.max(1, Math.round(n / 1024))} KB`;
}

/** "102-110, 115" from sorted 0-based indexes (shown 1-based). */
function compactRanges(indexes: number[]): string {
  const parts: string[] = [];
  let i = 0;
  while (i < indexes.length) {
    let j = i;
    while (j + 1 < indexes.length && indexes[j + 1] === indexes[j] + 1) j++;
    parts.push(j > i ? `${indexes[i] + 1}–${indexes[j] + 1}` : `${indexes[i] + 1}`);
    i = j + 1;
  }
  return parts.join(", ");
}

/** Parse "102-110, 115" into 0-based indexes, keeping only allowed pages. */
function parsePages(input: string, allowed: Set<number>): number[] {
  const out = new Set<number>();
  for (const raw of input.split(/[,;\s]+/)) {
    const part = raw.trim();
    if (!part) continue;
    const m = part.match(/^(\d+)\s*[-–]\s*(\d+)$/);
    if (m) {
      const a = parseInt(m[1], 10);
      const b = parseInt(m[2], 10);
      for (let p = Math.min(a, b); p <= Math.max(a, b); p++) {
        if (allowed.has(p - 1)) out.add(p - 1);
      }
    } else if (/^\d+$/.test(part) && allowed.has(parseInt(part, 10) - 1)) {
      out.add(parseInt(part, 10) - 1);
    }
  }
  return [...out].sort((x, y) => x - y);
}

export const ScanCleanModal: React.FC<ScanCleanModalProps> = ({
  lang,
  doc,
  signed,
  currentPage,
  onClose,
  onDocUpdated,
  onNotify,
}) => {
  const t = strings[lang];
  const [scanPages, setScanPages] = useState<ScanPageInfo[] | null>(null);
  const [scope, setScope] = useState<Scope>("all");
  const [custom, setCustom] = useState("");
  const [straighten, setStraighten] = useState(true);
  const [despeckle, setDespeckle] = useState(true);
  const [removeBorders, setRemoveBorders] = useState(true);
  const [keepColor, setKeepColor] = useState(true);
  const [weight, setWeight] = useState(0);
  const [previewIdx, setPreviewIdx] = useState<number | null>(null);
  const [, bumpPreviews] = useReducer((x: number) => x + 1, 0);
  const [busyPage, setBusyPage] = useState<number | null>(null);
  const [view, setView] = useState<View>("split");
  const [zoom, setZoom] = useState<Zoom>(1);
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<ScanCleanProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const cacheRef = useRef(new Map<number, Preview>());
  const viewRef = useRef<number | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const pageEls = useRef(new Map<number, HTMLDivElement>());
  const cancelRequested = useRef(false);

  // detect scanned pages once
  useEffect(() => {
    let alive = true;
    pdfApi
      .detectScannedPages(doc.doc_id)
      .then((pages) => {
        if (!alive) return;
        setScanPages(pages);
        const nonPhotos = pages.filter((p) => !p.photo_like);
        const cur = nonPhotos.find((p) => p.page_index === currentPage);
        setPreviewIdx(cur ? cur.page_index : nonPhotos[0]?.page_index ?? null);
      })
      .catch((e) => alive && setError(t.errScanCleanDetect(String(e))));
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc.doc_id]);

  const allowed = useMemo(() => new Set((scanPages ?? []).map((p) => p.page_index)), [scanPages]);
  const textScanPages = useMemo(
    () => (scanPages ?? []).filter((p) => !p.photo_like).map((p) => p.page_index),
    [scanPages],
  );
  const photoPages = useMemo(
    () => (scanPages ?? []).filter((p) => p.photo_like).map((p) => p.page_index),
    [scanPages],
  );
  const selected = useMemo(() => {
    if (!scanPages) return [];
    if (scope === "all") return textScanPages;
    if (scope === "current") return allowed.has(currentPage) ? [currentPage] : [];
    return parsePages(custom, allowed);
  }, [scanPages, scope, custom, currentPage, allowed, textScanPages]);

  const opts: ScanCleanOptions = useMemo(
    () => ({
      pages: selected,
      straighten,
      despeckle,
      remove_borders: removeBorders,
      keep_color: keepColor,
      text_weight: weight,
    }),
    [selected, straighten, despeckle, removeBorders, keepColor, weight],
  );

  // keep the page in view inside the selection (or clear it when the selection is empty)
  useEffect(() => {
    if (!selected.length) {
      if (previewIdx !== null) setPreviewIdx(null);
    } else if (previewIdx === null || !selected.includes(previewIdx)) {
      setPreviewIdx(selected[0]);
    }
  }, [selected, previewIdx]);
  viewRef.current = previewIdx;

  // free every preview image when the dialog closes
  useEffect(
    () => () => {
      for (const p of cacheRef.current.values()) {
        URL.revokeObjectURL(p.beforeUrl);
        URL.revokeObjectURL(p.afterUrl);
      }
      cacheRef.current.clear();
    },
    [],
  );

  // Render previews for every selected page in the background, one at a time,
  // always picking the page nearest to the one in view first.
  const settingsKey = JSON.stringify([straighten, despeckle, removeBorders, keepColor, weight]);
  useEffect(() => {
    if (running || !selected.length) return;
    let alive = true;
    const failed = new Set<number>();
    const run = async () => {
      await new Promise((r) => window.setTimeout(r, 250));
      while (alive) {
        const need = selected.filter(
          (p) => !failed.has(p) && cacheRef.current.get(p)?.key !== settingsKey,
        );
        if (!need.length) break;
        const cur = viewRef.current ?? selected[0];
        const dist = (p: number) => (p >= cur ? p - cur : cur - p + 0.5);
        need.sort((a, b) => dist(a) - dist(b));
        const page = need[0];
        setBusyPage(page);
        try {
          const res = await pdfApi.previewScanClean(doc.doc_id, page, {
            pages: [page],
            straighten,
            despeckle,
            remove_borders: removeBorders,
            keep_color: keepColor,
            text_weight: weight,
          });
          if (!alive) {
            URL.revokeObjectURL(res.beforeUrl);
            URL.revokeObjectURL(res.afterUrl);
            break;
          }
          const old = cacheRef.current.get(page);
          if (old) {
            URL.revokeObjectURL(old.beforeUrl);
            URL.revokeObjectURL(old.afterUrl);
          }
          cacheRef.current.set(page, {
            key: settingsKey,
            report: res.report,
            beforeUrl: res.beforeUrl,
            afterUrl: res.afterUrl,
          });
          bumpPreviews();
        } catch (e) {
          if (!alive) break;
          failed.add(page);
          setError(t.errScanCleanPreview(String(e)));
        }
      }
      if (alive) setBusyPage(null);
    };
    void run();
    return () => {
      alive = false;
      setBusyPage(null);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [settingsKey, selected, running, doc.doc_id]);

  // open the list at the page being viewed in the document
  const didInitialScroll = useRef(false);
  useEffect(() => {
    if (didInitialScroll.current || previewIdx === null || !scanPages) return;
    didInitialScroll.current = true;
    if (previewIdx !== selected[0]) pageEls.current.get(previewIdx)?.scrollIntoView({ block: "start" });
  }, [previewIdx, scanPages, selected]);

  // track which page is in view while scrolling
  const onStageScroll = () => {
    const stage = stageRef.current;
    if (!stage) return;
    const mark = stage.getBoundingClientRect().top + stage.clientHeight / 3;
    let best: number | null = null;
    for (const p of selected) {
      const el = pageEls.current.get(p);
      if (!el) continue;
      if (el.getBoundingClientRect().top <= mark) best = p;
      else break;
    }
    const next = best ?? selected[0] ?? null;
    if (next !== previewIdx) setPreviewIdx(next);
  };

  // progress events while applying
  useEffect(() => {
    if (!running || typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<ScanCleanProgress>("scan-clean-progress", (ev) => {
      if (!disposed && ev.payload) setProgress(ev.payload);
    })
      .then((fn) => (disposed ? fn() : (unlisten = fn)))
      .catch(() => {});
    return () => {
      disposed = true;
      try {
        unlisten?.();
      } catch {
        // ignore
      }
    };
  }, [running]);

  const apply = async () => {
    if (!selected.length || running) return;
    cancelRequested.current = false;
    setRunning(true);
    setError(null);
    setProgress({ done: 0, total: selected.length, page_index: selected[0] });
    try {
      const res = await pdfApi.cleanScannedPages(doc.doc_id, opts);
      onDocUpdated(
        res.doc_info,
        t.scanCleanDone(res.pages.length, formatBytes(res.original_bytes), formatBytes(res.new_bytes)) +
          (res.skipped_pages?.length ? ` ${t.scanCleanSkipped(compactRanges(res.skipped_pages))}` : ""),
      );
      onClose();
    } catch (e) {
      if (!cancelRequested.current) {
        const msg = t.errScanClean(String(e));
        setError(msg);
        onNotify(msg);
      }
      setRunning(false);
      setProgress(null);
    }
  };

  const cancelOrClose = () => {
    if (running) {
      cancelRequested.current = true;
      void pdfApi.cancelCleanScannedPages();
    } else {
      onClose();
    }
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        cancelOrClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  });

  const stepPreview = (dir: -1 | 1) => {
    if (previewIdx === null || !selected.length) return;
    const pos = selected.indexOf(previewIdx);
    const next = selected[Math.min(selected.length - 1, Math.max(0, pos + dir))];
    if (next === undefined) return;
    setPreviewIdx(next);
    pageEls.current.get(next)?.scrollIntoView({ block: "start" });
  };

  const pane = (page: number, url: string | undefined, label: string, stale: boolean) => {
    const dim = doc.pages[page];
    const aspect = dim && dim.height_pt > 0 ? `${dim.width_pt} / ${dim.height_pt}` : "1 / 1.414";
    return (
      <div className="scanclean-pane">
        <div className="scanclean-pane-label">{label}</div>
        <div
          className={`scanclean-sheet${stale ? " stale" : ""}`}
          style={{ width: `${zoom * 100}%`, aspectRatio: aspect }}
        >
          {url && <img src={url} alt={label} draggable={false} />}
          <span className="scanclean-pageno">{page + 1}</span>
        </div>
      </div>
    );
  };
  const viewPos = previewIdx === null ? -1 : selected.indexOf(previewIdx);

  return (
    <div className="modal-backdrop" onClick={cancelOrClose}>
      <div className="modal-card scanclean-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <ScanLine size={16} />
            {t.scanCleanTitle}
          </span>
          <button type="button" className="icon-btn" onClick={cancelOrClose}>
            ✕
          </button>
        </div>

        <div className="scanclean-grid">
          <div className="scanclean-settings">
            {signed && (
              <div className="compress-warn-banner" data-tool="scanclean-sig-warning">
                <AlertTriangle size={14} />
                <span>{t.scanCleanSigWarning}</span>
              </div>
            )}
            {scanPages === null && !error && <div className="scanclean-muted">{t.scanCleanDetecting}</div>}
            {scanPages !== null && scanPages.length > 0 && (
              <>
                <div className="inspector-stat-pill" data-tool="scanclean-found">
                  {t.scanCleanFound(
                    scanPages.length,
                    compactRanges(scanPages.map((p) => p.page_index)),
                  )}
                </div>

                <div className="field-row">
                  <label>{t.scanCleanScope}</label>
                  <select
                    data-tool="scanclean-scope"
                    value={scope}
                    disabled={running}
                    onChange={(e) => setScope(e.target.value as Scope)}
                  >
                    <option value="all">{t.scanCleanScopeAll(textScanPages.length)}</option>
                    {allowed.has(currentPage) && (
                      <option value="current">
                        {t.scanCleanScopeCurrent} ({currentPage + 1})
                      </option>
                    )}
                    <option value="custom">{t.scanCleanScopeCustom}</option>
                  </select>
                  {scope === "all" && photoPages.length > 0 && (
                    <div className="scanclean-muted" data-tool="scanclean-photo-skipped">
                      {t.scanCleanSkippedPhoto(compactRanges(photoPages))}
                    </div>
                  )}
                  {scope === "custom" && (
                    <input
                      type="text"
                      data-tool="scanclean-custom"
                      value={custom}
                      disabled={running}
                      placeholder={t.scanCleanCustomPlaceholder}
                      onChange={(e) => setCustom(e.target.value)}
                    />
                  )}
                </div>

                {(
                  [
                    [straighten, setStraighten, t.scanCleanStraighten, "straighten"],
                    [despeckle, setDespeckle, t.scanCleanDespeckle, "despeckle"],
                    [removeBorders, setRemoveBorders, t.scanCleanBorders, "borders"],
                    [keepColor, setKeepColor, t.scanCleanKeepColor, "keep-color"],
                  ] as const
                ).map(([val, set, label, id]) => (
                  <label key={id} className="scanclean-check">
                    <input
                      type="checkbox"
                      data-tool={`scanclean-${id}`}
                      checked={val}
                      disabled={running}
                      onChange={(e) => set(e.target.checked)}
                    />
                    {label}
                  </label>
                ))}

                {straighten &&
                  previewIdx !== null &&
                  selected.includes(previewIdx) &&
                  cacheRef.current.get(previewIdx)?.report?.straighten_skipped && (
                    <div className="scanclean-muted" data-tool="scanclean-straighten-skipped">
                      {t.scanCleanStraightenSkipped(previewIdx + 1)}
                    </div>
                  )}

                <div className="field-row">
                  <label>
                    {t.scanCleanWeight}: <strong>{t.scanCleanWeightLabels[weight + 2]}</strong>
                  </label>
                  <input
                    type="range"
                    data-tool="scanclean-weight"
                    min={-2}
                    max={2}
                    step={1}
                    value={weight}
                    disabled={running}
                    onChange={(e) => setWeight(parseInt(e.target.value, 10))}
                  />
                </div>

              </>
            )}
            {error && <div className="scanclean-error">{error}</div>}
          </div>

          <div className="scanclean-preview">
            <div className="scanclean-toolbar">
              <button
                type="button"
                className="icon-btn"
                title={t.prevPage}
                disabled={previewIdx === null || selected.indexOf(previewIdx) <= 0}
                onClick={() => stepPreview(-1)}
              >
                <ChevronLeft size={16} />
              </button>
              <span>
                {t.scanCleanPreviewPage}{" "}
                {previewIdx === null || !selected.includes(previewIdx) ? "–" : previewIdx + 1}
              </span>
              <button
                type="button"
                className="icon-btn"
                title={t.nextPage}
                disabled={previewIdx === null || selected.indexOf(previewIdx) >= selected.length - 1}
                onClick={() => stepPreview(1)}
              >
                <ChevronRight size={16} />
              </button>
              <div className="scanclean-seg" style={{ marginLeft: "auto" }}>
                {(
                  [
                    ["split", t.scanCleanViewSplit],
                    ["before", t.scanCleanViewBefore],
                    ["after", t.scanCleanViewAfter],
                  ] as const
                ).map(([v, label]) => (
                  <button
                    key={v}
                    type="button"
                    className={view === v ? "active" : ""}
                    onClick={() => setView(v)}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <div className="scanclean-seg">
                {([1, 2, 4] as const).map((z) => (
                  <button
                    key={z}
                    type="button"
                    data-tool={`scanclean-zoom-${z}`}
                    className={zoom === z ? "active" : ""}
                    onClick={() => setZoom(z)}
                  >
                    {z === 1 ? t.scanCleanZoomFit : `${z * 100}%`}
                  </button>
                ))}
              </div>
            </div>
            <div className="scanclean-stage-wrap">
              <div className="scanclean-stage" ref={stageRef} onScroll={onStageScroll}>
                {selected.map((page) => {
                  const pv = cacheRef.current.get(page);
                  const stale = !pv || pv.key !== settingsKey;
                  return (
                    <div
                      key={page}
                      className={`scanclean-page ${view === "split" ? "split" : ""}`}
                      data-page={page + 1}
                      ref={(el) => {
                        if (el) pageEls.current.set(page, el);
                        else pageEls.current.delete(page);
                      }}
                    >
                      {view !== "after" && pane(page, pv?.beforeUrl, t.scanCleanViewBefore, false)}
                      {view !== "before" && pane(page, pv?.afterUrl, t.scanCleanViewAfter, stale)}
                    </div>
                  );
                })}
              </div>
              {viewPos >= 0 && (
                <div className="scanclean-counter" data-tool="scanclean-counter">
                  {t.scanCleanPageOf(previewIdx! + 1, viewPos + 1, selected.length)}
                </div>
              )}
              {busyPage !== null && <div className="scanclean-busy">{t.scanCleanRendering}</div>}
            </div>
          </div>
        </div>

        <div className="modal-foot">
          {running && progress && (
            <div className="scanclean-progress">
              <div className="scanclean-progress-bar">
                <div style={{ width: `${(progress.done / Math.max(1, progress.total)) * 100}%` }} />
              </div>
              <span>
                {t.scanCleanProgress(
                  Math.min(progress.done + 1, progress.total),
                  progress.total,
                  progress.page_index + 1,
                )}
              </span>
            </div>
          )}
          <button type="button" className="secondary-btn" onClick={cancelOrClose}>
            {t.cancel}
          </button>
          <button
            type="button"
            className="primary-btn"
            data-tool="scanclean-apply"
            disabled={running || selected.length === 0}
            title={selected.length === 0 ? t.scanCleanNoPages : undefined}
            onClick={() => void apply()}
          >
            {t.scanCleanApply(selected.length)}
          </button>
        </div>
      </div>
    </div>
  );
};
