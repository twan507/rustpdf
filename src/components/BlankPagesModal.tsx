import React, { memo, useEffect, useMemo, useReducer, useRef, useState } from "react";
import { AlertTriangle, ChevronLeft, ChevronRight, FileX2, Trash2 } from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { pdfApi } from "../api/pdfApi";
import { fetchCachedThumbUrl, getCachedThumbUrl } from "../api/renderCache";
import { strings, type Lang } from "../i18n/vi";
import { compactRanges } from "../utils/pageRanges";
import type {
  BlankPage,
  BlankPagesProgress,
  DocInfo,
  PageDimensionInfo,
} from "../types";

export interface BlankPagesModalProps {
  lang: Lang;
  doc: DocInfo;
  signed: boolean;
  globalRenderRev: number;
  onClose: () => void;
  onDeleted: (updated: DocInfo, deletedPages: number[], msg: string) => void;
  onNotify: (msg: string) => void;
}

type Zoom = 1 | 2 | 4;

const MAX_CACHED_PREVIEWS = 40;
const PREVIEW_WINDOW_COUNT = 24;

const BlankPageRowThumb: React.FC<{
  docId: string;
  revision: number;
  pageIndex: number;
  dim?: PageDimensionInfo;
}> = memo(({ docId, revision, pageIndex, dim }) => {
  const thumbWidth = 140;
  const [url, setUrl] = useState<string | null>(() =>
    getCachedThumbUrl(docId, revision, pageIndex, thumbWidth),
  );
  const [visible, setVisible] = useState(false);
  const boxRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (visible) return;
    const el = boxRef.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const obs = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          setVisible(true);
          obs.disconnect();
        }
      },
      { rootMargin: "180px" },
    );
    obs.observe(el);
    return () => obs.disconnect();
  }, [visible]);

  useEffect(() => {
    const syncHit = getCachedThumbUrl(docId, revision, pageIndex, thumbWidth);
    if (syncHit) {
      setUrl(syncHit);
      return;
    }
    if (!visible) return;
    let alive = true;
    fetchCachedThumbUrl(docId, revision, pageIndex, thumbWidth, () => !alive)
      .then((u) => {
        if (alive) setUrl(u);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [docId, revision, pageIndex, visible]);

  const aspect = dim && dim.height_pt > 0 ? `${dim.width_pt} / ${dim.height_pt}` : "1 / 1.414";
  return (
    <div ref={boxRef} className="blankpages-thumb" style={{ aspectRatio: aspect }}>
      {url && <img src={url} alt="" draggable={false} decoding="async" />}
    </div>
  );
});

export const BlankPagesModal: React.FC<BlankPagesModalProps> = ({
  lang,
  doc,
  signed,
  globalRenderRev,
  onClose,
  onDeleted,
  onNotify,
}) => {
  const t = strings[lang];
  const [found, setFound] = useState<BlankPage[] | null>(null);
  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const [previewIdx, setPreviewIdx] = useState<number | null>(null);
  const [zoom, setZoom] = useState<Zoom>(1);
  const [progress, setProgress] = useState<BlankPagesProgress | null>({
    done: 0,
    total: doc.page_count,
    page_index: 0,
  });
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [, bumpPreviews] = useReducer((x: number) => x + 1, 0);

  const cacheRef = useRef(new Map<number, string>());
  const viewRef = useRef<number | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const pageEls = useRef(new Map<number, HTMLDivElement>());
  const selectAllRef = useRef<HTMLInputElement | null>(null);
  const cancelRequested = useRef(false);

  const scanning = found === null && error === null;

  // Detect blank pages automatically on open, listening to progress events.
  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    cancelRequested.current = false;

    const start = async () => {
      if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
        try {
          const fn = await listen<BlankPagesProgress>("blank-pages-progress", (ev) => {
            if (alive && ev.payload) setProgress(ev.payload);
          });
          if (!alive) {
            fn();
            return;
          }
          unlisten = fn;
        } catch {
          // ignore event listener errors in non-Tauri environments
        }
      }

      try {
        const res = await pdfApi.detectBlankPages(doc.doc_id);
        if (!alive) return;
        const sorted = [...res].sort((a, b) => a.page_index - b.page_index);
        setFound(sorted);
        setSelected(new Set(sorted.filter((p) => p.kind === "blank").map((p) => p.page_index)));
        setPreviewIdx(sorted[0]?.page_index ?? null);
        setProgress(null);
      } catch (e) {
        if (!alive || cancelRequested.current) return;
        setError(t.errBlankPagesDetect(String(e)));
        setProgress(null);
      }
    };

    void start();
    return () => {
      alive = false;
      try {
        unlisten?.();
      } catch {
        // ignore
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc.doc_id]);

  const foundPages = useMemo(() => (found ?? []).map((p) => p.page_index), [found]);
  const blankIndices = useMemo(
    () => (found ?? []).filter((p) => p.kind === "blank").map((p) => p.page_index),
    [found],
  );
  const nearlyIndices = useMemo(
    () => (found ?? []).filter((p) => p.kind === "nearly").map((p) => p.page_index),
    [found],
  );

  viewRef.current = previewIdx;

  // Keep indeterminate state on Select all checkbox in sync.
  const allFoundSelected = found !== null && found.length > 0 && selected.size === found.length;
  useEffect(() => {
    if (selectAllRef.current) {
      selectAllRef.current.indeterminate =
        found !== null && selected.size > 0 && selected.size < found.length;
    }
  }, [found, selected]);

  // Free every large preview blob URL when the dialog closes.
  useEffect(
    () => () => {
      for (const url of cacheRef.current.values()) {
        URL.revokeObjectURL(url);
      }
      cacheRef.current.clear();
    },
    [],
  );

  // Lazily render large previews nearest to the current page in view.
  useEffect(() => {
    if (!foundPages.length || deleting) return;
    let alive = true;
    const failed = new Set<number>();

    const run = async () => {
      while (alive) {
        const cur = viewRef.current ?? foundPages[0];
        const curPos = Math.max(0, foundPages.indexOf(cur));
        const dist = (idx: number) => {
          const pos = foundPages.indexOf(idx);
          return pos >= curPos ? pos - curPos : curPos - pos + 0.5;
        };
        const targets = [...foundPages]
          .sort((a, b) => dist(a) - dist(b))
          .slice(0, PREVIEW_WINDOW_COUNT);
        const next = targets.find((p) => !failed.has(p) && !cacheRef.current.has(p));
        if (next === undefined) break;

        try {
          const url = await pdfApi.renderPageUrl(doc.doc_id, next, 1.5);
          if (!alive) {
            URL.revokeObjectURL(url);
            break;
          }
          const prevUrl = cacheRef.current.get(next);
          if (prevUrl) URL.revokeObjectURL(prevUrl);
          cacheRef.current.set(next, url);

          // Cap cached full previews so 500-page documents stay light on memory.
          if (cacheRef.current.size > MAX_CACHED_PREVIEWS) {
            const c = viewRef.current ?? foundPages[0];
            const cPos = Math.max(0, foundPages.indexOf(c));
            let farthestPage: number | null = null;
            let farthestDist = -1;
            for (const p of cacheRef.current.keys()) {
              if (p === next) continue;
              const pPos = foundPages.indexOf(p);
              const d = Math.abs(pPos - cPos);
              if (d > farthestDist) {
                farthestDist = d;
                farthestPage = p;
              }
            }
            if (farthestPage !== null) {
              const evicted = cacheRef.current.get(farthestPage);
              cacheRef.current.delete(farthestPage);
              if (evicted) URL.revokeObjectURL(evicted);
            }
          }
          bumpPreviews();
        } catch {
          if (!alive) break;
          failed.add(next);
        }
      }
    };

    void run();
    return () => {
      alive = false;
    };
  }, [foundPages, previewIdx, deleting, doc.doc_id]);

  const onStageScroll = () => {
    const stage = stageRef.current;
    if (!stage || !foundPages.length) return;
    const mark = stage.getBoundingClientRect().top + stage.clientHeight / 3;
    let best: number | null = null;
    for (const p of foundPages) {
      const el = pageEls.current.get(p);
      if (!el) continue;
      if (el.getBoundingClientRect().top <= mark) best = p;
      else break;
    }
    const next = best ?? foundPages[0] ?? null;
    if (next !== previewIdx) setPreviewIdx(next);
  };

  const jumpToFoundPage = (page: number) => {
    setPreviewIdx(page);
    pageEls.current.get(page)?.scrollIntoView({ block: "start" });
  };

  const stepPreview = (dir: -1 | 1) => {
    if (previewIdx === null || !foundPages.length) return;
    const pos = foundPages.indexOf(previewIdx);
    const next = foundPages[Math.min(foundPages.length - 1, Math.max(0, pos + dir))];
    if (next === undefined) return;
    jumpToFoundPage(next);
  };

  const togglePage = (page: number) => {
    if (deleting) return;
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(page)) next.delete(page);
      else next.add(page);
      return next;
    });
  };

  const toggleSelectAll = () => {
    if (deleting || !found) return;
    if (allFoundSelected) {
      setSelected(new Set());
    } else {
      setSelected(new Set(found.map((p) => p.page_index)));
    }
  };

  const allDocPagesSelected = selected.size >= doc.page_count;

  /** Deletes the ticked pages and closes, or only page `one` and stays for the pages left to review. */
  const handleDelete = async (one?: number) => {
    if (deleting || !found) return;
    const pages = one === undefined ? Array.from(selected).sort((a, b) => a - b) : [one];
    if (pages.length === 0 || pages.length >= doc.page_count) return;
    setDeleting(true);
    setError(null);
    try {
      const updated = await pdfApi.deletePages(doc.doc_id, pages);
      onDeleted(updated, pages, t.toastBlankPagesDeleted(pages.length));
      const left = one === undefined ? [] : found.filter((p) => p.page_index !== one);
      if (one === undefined || left.length === 0) {
        onClose();
        return;
      }
      // The pages after the deleted one moved up by one.
      const moved = (page: number) => (page > one ? page - 1 : page);
      const previews = new Map<number, string>();
      for (const [page, url] of cacheRef.current) {
        if (page === one) URL.revokeObjectURL(url);
        else previews.set(moved(page), url);
      }
      cacheRef.current = previews;
      setFound(left.map((p) => ({ ...p, page_index: moved(p.page_index) })));
      setSelected((prev) => new Set([...prev].filter((p) => p !== one).map(moved)));
      setPreviewIdx(moved((left.find((p) => p.page_index > one) ?? left[left.length - 1]).page_index));
      setDeleting(false);
    } catch (e) {
      const msg = t.errDeletePage(String(e));
      setError(msg);
      onNotify(msg);
      setDeleting(false);
    }
  };

  const cancelOrClose = () => {
    if (deleting) return;
    if (scanning) {
      cancelRequested.current = true;
      void pdfApi.cancelDetectBlankPages();
    }
    onClose();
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

  const viewPos = previewIdx === null ? -1 : foundPages.indexOf(previewIdx);
  const isEmpty = found !== null && found.length === 0;
  const pct =
    progress && progress.total > 0
      ? Math.min(100, (progress.done / Math.max(1, progress.total)) * 100)
      : 0;

  return (
    <div className="modal-backdrop" onClick={cancelOrClose}>
      <div
        className="modal-card scanclean-card"
        data-tool="blankpages-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <FileX2 size={16} />
            {t.blankPagesTitle}
          </span>
          <button type="button" className="icon-btn" onClick={cancelOrClose}>
            ✕
          </button>
        </div>

        <div className="scanclean-grid">
          <div className="scanclean-settings blankpages-settings">
            {signed && found !== null && found.length > 0 && (
              <div className="compress-warn-banner" data-tool="blankpages-sig-warning">
                <AlertTriangle size={14} />
                <span>{t.blankPagesSigWarning}</span>
              </div>
            )}

            {scanning && (
              <div className="scanclean-muted" data-tool="blankpages-detecting">
                {t.blankPagesDetecting}
              </div>
            )}

            {error && (
              <div className="scanclean-error" data-tool="blankpages-error">
                {error}
              </div>
            )}

            {isEmpty && !error && (
              <div className="scanclean-muted" data-tool="blankpages-empty">
                {t.blankPagesNone}
              </div>
            )}

            {found !== null && found.length > 0 && (
              <>
                {blankIndices.length > 0 && (
                  <div className="inspector-stat-pill" data-tool="blankpages-found">
                    {t.blankPagesFound(blankIndices.length, compactRanges(blankIndices))}
                  </div>
                )}
                {nearlyIndices.length > 0 && (
                  <div
                    className={blankIndices.length > 0 ? "scanclean-muted" : "inspector-stat-pill"}
                    data-tool="blankpages-nearly-summary"
                  >
                    {t.blankPagesNearlySummary(compactRanges(nearlyIndices))}
                  </div>
                )}

                <label className="scanclean-check blankpages-select-all">
                  <input
                    ref={selectAllRef}
                    type="checkbox"
                    data-tool="blankpages-select-all"
                    checked={allFoundSelected}
                    disabled={deleting}
                    onChange={toggleSelectAll}
                  />
                  <span>{t.blankPagesSelectAll}</span>
                </label>

                <div className="blankpages-list" data-tool="blankpages-list">
                  {found.map((item) => {
                    const checked = selected.has(item.page_index);
                    const active = previewIdx === item.page_index;
                    return (
                      <div
                        key={item.page_index}
                        className={`blankpages-row${active ? " active" : ""}${checked ? " checked" : ""}`}
                        data-tool={`blankpages-row-${item.page_index + 1}`}
                        data-kind={item.kind}
                        onClick={() => jumpToFoundPage(item.page_index)}
                      >
                        <input
                          type="checkbox"
                          data-tool={`blankpages-check-${item.page_index + 1}`}
                          checked={checked}
                          disabled={deleting}
                          onChange={() => togglePage(item.page_index)}
                          onClick={(e) => e.stopPropagation()}
                        />
                        <BlankPageRowThumb
                          docId={doc.doc_id}
                          revision={globalRenderRev}
                          pageIndex={item.page_index}
                          dim={doc.pages[item.page_index]}
                        />
                        <div className="blankpages-row-meta">
                          <span className="blankpages-row-page">
                            {t.pageWord} {item.page_index + 1}
                          </span>
                          {item.kind === "nearly" && (
                            <span className="blankpages-nearly-tag" data-tool="blankpages-nearly-tag">
                              {t.blankPagesNearlyBadge}
                            </span>
                          )}
                        </div>
                      </div>
                    );
                  })}
                </div>
              </>
            )}
          </div>

          <div className="scanclean-preview">
            <div className="scanclean-toolbar">
              <button
                type="button"
                className="icon-btn"
                data-tool="blankpages-prev"
                title={t.prevPage}
                disabled={previewIdx === null || foundPages.indexOf(previewIdx) <= 0}
                onClick={() => stepPreview(-1)}
              >
                <ChevronLeft size={16} />
              </button>
              <span>
                {t.pageWord}{" "}
                {previewIdx === null || !foundPages.includes(previewIdx) ? "–" : previewIdx + 1}
              </span>
              <button
                type="button"
                className="icon-btn"
                data-tool="blankpages-next"
                title={t.nextPage}
                disabled={
                  previewIdx === null || foundPages.indexOf(previewIdx) >= foundPages.length - 1
                }
                onClick={() => stepPreview(1)}
              >
                <ChevronRight size={16} />
              </button>
              <div className="scanclean-seg" style={{ marginLeft: "auto" }}>
                {([1, 2, 4] as const).map((z) => (
                  <button
                    key={z}
                    type="button"
                    data-tool={`blankpages-zoom-${z}`}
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
                {scanning && (
                  <div className="blankpages-empty-stage">
                    <FileX2 size={28} />
                    <span>{t.blankPagesDetecting}</span>
                  </div>
                )}

                {isEmpty && !error && (
                  <div className="blankpages-empty-stage" data-tool="blankpages-empty-stage">
                    <FileX2 size={28} />
                    <span>{t.blankPagesNone}</span>
                  </div>
                )}

                {found !== null &&
                  found.map((item) => {
                    const page = item.page_index;
                    const dim = doc.pages[page];
                    const aspect =
                      dim && dim.height_pt > 0 ? `${dim.width_pt} / ${dim.height_pt}` : "1 / 1.414";
                    const checked = selected.has(page);
                    const url = cacheRef.current.get(page);
                    return (
                      <div
                        key={page}
                        className="scanclean-page"
                        data-page={page + 1}
                        ref={(el) => {
                          if (el) pageEls.current.set(page, el);
                          else pageEls.current.delete(page);
                        }}
                      >
                        <div className="scanclean-pane">
                          <div className="scanclean-pane-label">
                            {t.pageWord} {page + 1}
                            {item.kind === "nearly" ? ` · ${t.blankPagesNearlyBadge}` : ""}
                          </div>
                          <div
                            className={`scanclean-sheet${checked ? " blankpages-sheet-marked" : ""}`}
                            style={{ width: `${zoom * 100}%`, aspectRatio: aspect }}
                          >
                            {url && <img src={url} alt={`${t.pageWord} ${page + 1}`} draggable={false} />}
                            <span className="scanclean-pageno">{page + 1}</span>
                            <button
                              type="button"
                              className={`blankpages-delete-one${checked ? " marked" : ""}`}
                              data-tool={`blankpages-delete-one-${page + 1}`}
                              aria-label={`${t.delete} · ${t.pageWord} ${page + 1}`}
                              disabled={deleting || doc.page_count <= 1}
                              onClick={(e) => {
                                // The second click of a double click would land on the next page.
                                if (e.detail <= 1) void handleDelete(page);
                              }}
                            >
                              <Trash2 size={13} />
                              <span>{t.delete}</span>
                            </button>
                          </div>
                        </div>
                      </div>
                    );
                  })}
              </div>

              {viewPos >= 0 && (
                <div className="scanclean-counter" data-tool="blankpages-counter">
                  {t.scanCleanPageOf(previewIdx! + 1, viewPos + 1, foundPages.length)}
                </div>
              )}
            </div>
          </div>
        </div>

        <div className="modal-foot">
          {scanning ? (
            <>
              <div className="scanclean-progress" data-tool="blankpages-progress">
                <div className="scanclean-progress-bar">
                  <div style={{ width: `${pct}%` }} />
                </div>
                <span>
                  {t.blankPagesDetecting}
                  {progress && progress.total > 0
                    ? ` (${Math.min(progress.done, progress.total)}/${progress.total})`
                    : ""}
                </span>
              </div>
              <button
                type="button"
                className="secondary-btn"
                data-tool="blankpages-cancel"
                onClick={cancelOrClose}
              >
                {t.cancel}
              </button>
            </>
          ) : isEmpty || found === null ? (
            <button
              type="button"
              className="secondary-btn"
              data-tool="blankpages-close"
              onClick={cancelOrClose}
            >
              {t.close}
            </button>
          ) : (
            <>
              {allDocPagesSelected && (
                <span className="blankpages-keep-one-msg" data-tool="blankpages-keep-one">
                  {t.blankPagesKeepOne}
                </span>
              )}
              <button
                type="button"
                className="secondary-btn"
                data-tool="blankpages-cancel"
                disabled={deleting}
                onClick={cancelOrClose}
              >
                {t.cancel}
              </button>
              <button
                type="button"
                className="primary-btn"
                data-tool="blankpages-delete"
                disabled={deleting || selected.size === 0 || allDocPagesSelected}
                onClick={() => void handleDelete()}
              >
                {t.blankPagesDeleteBtn(selected.size)}
              </button>
            </>
          )}
        </div>
      </div>
    </div>
  );
};
