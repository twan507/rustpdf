import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Camera,
  ChevronLeft,
  ChevronRight,
  ImagePlus,
  Maximize2,
  RotateCcw,
  RotateCw,
  Scan,
  Trash2,
  X,
} from "lucide-react";
import { listen } from "@tauri-apps/api/event";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import { sortPathsByName } from "../utils/fileOrder";
import {
  FULL_FRAME_QUAD,
  cloneQuad,
  isNoOpDropSlot,
  magnifierCorner,
  moveItemToSlot,
  moveQuadCorner,
  moveQuadEdge,
  quadsEqual,
} from "../utils/photoQuad";
import type {
  DocInfo,
  PageQuad,
  PhotoPageStyle,
  PhotoScanOptions,
  PhotoScanProgress,
} from "../types";

export interface PhotoScanModalProps {
  lang: Lang;
  incomingDrop: { paths: string[]; seq: number } | null;
  onClose: () => void;
  onCreated: (doc: DocInfo, msg: string) => void;
  onNotify: (msg: string) => void;
}

interface PhotoEntry {
  id: string;
  path: string;
  fileName: string;
  status: "analyzing" | "ready" | "error";
  widthPx: number;
  heightPx: number;
  quad: PageQuad;
  confident: boolean;
  userEditedQuad: boolean;
  rotateQuarter: number;
  thumbUrl: string | null;
  displayUrl: string | null;
  errorMsg: string | null;
}

interface PreviewCacheEntry {
  key: string;
  url: string | null;
  error: boolean;
  natW?: number;
  natH?: number;
}

function baseName(p: string): string {
  const cleaned = p.replace(/[\\/]+$/, "");
  const idx = Math.max(cleaned.lastIndexOf("/"), cleaned.lastIndexOf("\\"));
  return idx >= 0 ? cleaned.slice(idx + 1) : cleaned;
}

function quadKey(quad: PageQuad): string {
  return quad.map(([x, y]) => `${x.toFixed(4)},${y.toFixed(4)}`).join(";");
}

export const PhotoScanModal: React.FC<PhotoScanModalProps> = ({
  lang,
  incomingDrop,
  onClose,
  onCreated,
  onNotify,
}) => {
  const t = strings[lang];
  const [items, setItems] = useState<PhotoEntry[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [style, setStyle] = useState<PhotoPageStyle>("scan");
  const [keepColor, setKeepColor] = useState(true);
  const [textWeight, setTextWeight] = useState(0);
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<PhotoScanProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);

  const [draggingCorner, setDraggingCorner] = useState<number | null>(null);
  const [isDraggingQuad, setIsDraggingQuad] = useState(false);
  const [reorderDrag, setReorderDrag] = useState<{ fromIdx: number; id: string } | null>(null);
  const [reorderDrop, setReorderDrop] = useState<{ idx: number; edge: "before" | "after" } | null>(
    null,
  );

  const [previewBusy, setPreviewBusy] = useState(false);
  const [previewTick, setPreviewTick] = useState(0);
  const [redetecting, setRedetecting] = useState(false);

  const [paneSize, setPaneSize] = useState<{ w: number; h: number }>({ w: 420, h: 520 });
  const [resultPaneSize, setResultPaneSize] = useState<{ w: number; h: number }>({
    w: 420,
    h: 520,
  });
  const listRef = useRef<HTMLDivElement | null>(null);
  const photoPaneBodyRef = useRef<HTMLDivElement | null>(null);
  const resultPaneBodyRef = useRef<HTMLDivElement | null>(null);
  const photoBoxRef = useRef<HTMLDivElement | null>(null);

  const mountedRef = useRef(true);
  const idSeqRef = useRef(0);
  const lastDropSeqRef = useRef(0);
  const itemsRef = useRef<PhotoEntry[]>([]);
  itemsRef.current = items;
  const activeIdRef = useRef<string | null>(null);
  activeIdRef.current = activeId;

  const analyzingInFlightRef = useRef(false);
  const displayLoadingIdsRef = useRef(new Set<string>());
  const previewCacheRef = useRef(new Map<string, PreviewCacheEntry>());
  const previewReqSeqRef = useRef(0);
  const cancelRequestedRef = useRef(false);
  const isDraggingQuadRef = useRef(false);
  const lastQuadDragEndRef = useRef(0);
  const backdropMouseDownRef = useRef(false);
  const reorderDragActiveRef = useRef(false);
  const cancelReorderDragRef = useRef<(() => void) | null>(null);
  const suppressRowClickRef = useRef(false);
  const rowRefs = useRef(new Map<string, HTMLDivElement>());

  const activeEntry = useMemo(
    () => items.find((it) => it.id === activeId) ?? null,
    [items, activeId],
  );
  const activeIndex = useMemo(
    () => (activeId ? items.findIndex((it) => it.id === activeId) : -1),
    [items, activeId],
  );

  // Compute valid page numbers (errors do not count towards page count)
  const { pageNumberMap, readyItems, analyzingCount, unreviewedCount } = useMemo(() => {
    const map = new Map<string, number>();
    const ready: PhotoEntry[] = [];
    let analyzing = 0;
    let unreviewed = 0;
    let pageNo = 0;
    for (const it of items) {
      if (it.status !== "error") {
        pageNo += 1;
        map.set(it.id, pageNo);
      }
      if (it.status === "ready") {
        ready.push(it);
        if (!it.confident && !it.userEditedQuad) {
          unreviewed += 1;
        }
      } else if (it.status === "analyzing") {
        analyzing += 1;
      }
    }
    return {
      pageNumberMap: map,
      readyItems: ready,
      analyzingCount: analyzing,
      unreviewedCount: unreviewed,
    };
  }, [items]);

  const addPaths = useCallback((paths: string[]) => {
    if (!paths.length) return;
    setError(null);
    const created: PhotoEntry[] = sortPathsByName(paths).map((path) => ({
      id: `photo-${++idSeqRef.current}`,
      path,
      fileName: baseName(path),
      status: "analyzing",
      widthPx: 0,
      heightPx: 0,
      quad: cloneQuad(FULL_FRAME_QUAD),
      confident: true,
      userEditedQuad: false,
      rotateQuarter: 0,
      thumbUrl: null,
      displayUrl: null,
      errorMsg: null,
    }));
    setItems((prev) => [...prev, ...created]);
    setActiveId((cur) => cur ?? created[0].id);
  }, []);

  // Ingest initial or subsequent dropped photo batches
  useEffect(() => {
    if (!incomingDrop || incomingDrop.seq <= lastDropSeqRef.current) return;
    lastDropSeqRef.current = incomingDrop.seq;
    addPaths(incomingDrop.paths);
  }, [incomingDrop, addPaths]);

  // Free all object URLs, active pointer listeners, and Rust decoded photo cache on unmount
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      cancelReorderDragRef.current?.();
      for (const it of itemsRef.current) {
        if (it.thumbUrl) URL.revokeObjectURL(it.thumbUrl);
        if (it.displayUrl) URL.revokeObjectURL(it.displayUrl);
      }
      for (const pv of previewCacheRef.current.values()) {
        if (pv.url) URL.revokeObjectURL(pv.url);
      }
      previewCacheRef.current.clear();
      void pdfApi.clearPhotoScanCache().catch(() => {});
    };
  }, []);

  // Measure the Photo and Result panes so both boxes fit cleanly with exact 1:1 aspect ratios
  const activeReady = activeEntry?.status === "ready";
  useEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const photoEl = photoPaneBodyRef.current;
    const resultEl = resultPaneBodyRef.current;
    if (!photoEl && !resultEl) return;
    const update = () => {
      if (photoEl) {
        const w = Math.max(180, Math.floor(photoEl.clientWidth));
        const h = Math.max(200, Math.floor(photoEl.clientHeight));
        setPaneSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
      }
      if (resultEl) {
        const w = Math.max(180, Math.floor(resultEl.clientWidth));
        const h = Math.max(200, Math.floor(resultEl.clientHeight));
        setResultPaneSize((prev) => (prev.w === w && prev.h === h ? prev : { w, h }));
      }
    };
    update();
    const obs = new ResizeObserver(update);
    if (photoEl) obs.observe(photoEl);
    if (resultEl) obs.observe(resultEl);
    return () => obs.disconnect();
  }, [activeReady, activeId]);

  // Analyze queued photos one at a time (avoids decoding many photos concurrently)
  useEffect(() => {
    if (analyzingInFlightRef.current) return;
    const pending =
      items.find((it) => it.id === activeId && it.status === "analyzing") ??
      items.find((it) => it.status === "analyzing");
    if (!pending) return;

    analyzingInFlightRef.current = true;
    const targetId = pending.id;
    const targetPath = pending.path;

    void (async () => {
      try {
        const info = await pdfApi.analyzePhoto(targetPath);
        let thumbUrl: string | null = null;
        try {
          thumbUrl = await pdfApi.photoDisplayJpegUrl(targetPath, 160);
        } catch {
          // Thumbnail failure does not invalidate the analyzed photo
        }
        if (!mountedRef.current || !itemsRef.current.some((it) => it.id === targetId)) {
          if (thumbUrl) URL.revokeObjectURL(thumbUrl);
          return;
        }
        setItems((prev) =>
          prev.map((it) =>
            it.id === targetId
              ? {
                  ...it,
                  status: "ready",
                  widthPx: info.width_px,
                  heightPx: info.height_px,
                  quad: cloneQuad(info.quad),
                  confident: info.confident,
                  userEditedQuad: false,
                  thumbUrl: thumbUrl ?? it.thumbUrl,
                  errorMsg: null,
                }
              : it,
          ),
        );
      } catch {
        if (!mountedRef.current) return;
        setItems((prev) =>
          prev.map((it) =>
            it.id === targetId
              ? {
                  ...it,
                  status: "error",
                  errorMsg: t.photoScanReadError,
                }
              : it,
          ),
        );
      } finally {
        analyzingInFlightRef.current = false;
        if (mountedRef.current) {
          setItems((prev) => (prev.some((it) => it.status === "analyzing") ? [...prev] : prev));
        }
      }
    })();
  }, [items, activeId, t.photoScanReadError]);

  // Fetch higher-res 1600px display JPEG for the selected photo; never cancelled by edits or selection
  // switches, only discarded if the photo is removed or the modal unmounts.
  const activeEntryId = activeEntry?.id ?? null;
  const activeEntryStatus = activeEntry?.status ?? null;
  const activeEntryPath = activeEntry?.path ?? null;
  const activeEntryDisplayUrl = activeEntry?.displayUrl ?? null;
  useEffect(() => {
    if (
      !activeEntryId ||
      activeEntryStatus !== "ready" ||
      activeEntryDisplayUrl ||
      !activeEntryPath
    ) {
      return;
    }
    if (displayLoadingIdsRef.current.has(activeEntryId)) return;
    displayLoadingIdsRef.current.add(activeEntryId);
    const id = activeEntryId;
    const path = activeEntryPath;
    void pdfApi
      .photoDisplayJpegUrl(path, 1600)
      .then((url) => {
        if (!mountedRef.current || !itemsRef.current.some((it) => it.id === id)) {
          URL.revokeObjectURL(url);
          return;
        }
        setItems((prev) =>
          prev.map((it) => {
            if (it.id !== id) return it;
            if (it.displayUrl) URL.revokeObjectURL(it.displayUrl);
            return { ...it, displayUrl: url };
          }),
        );
      })
      .catch(() => {})
      .finally(() => {
        displayLoadingIdsRef.current.delete(id);
      });
  }, [activeEntryId, activeEntryStatus, activeEntryDisplayUrl, activeEntryPath]);

  // Active preview key (triggers debounced ~250 ms refresh after pointer release or option change)
  const activePreviewKey = useMemo(() => {
    if (!activeEntry || activeEntry.status !== "ready") return null;
    return [
      activeEntry.path,
      quadKey(activeEntry.quad),
      activeEntry.rotateQuarter,
      style,
      style === "scan" ? (keepColor ? 1 : 0) : 0,
      style === "scan" ? textWeight : 0,
    ].join("|");
  }, [activeEntry, style, keepColor, textWeight]);

  // Ensure previewTick triggers re-read of previewCacheRef
  void previewTick;
  const cachedPreview = activeEntry ? previewCacheRef.current.get(activeEntry.id) : undefined;
  const previewStale =
    Boolean(activePreviewKey) && (!cachedPreview || cachedPreview.key !== activePreviewKey);
  const previewFailed = Boolean(
    cachedPreview && cachedPreview.key === activePreviewKey && cachedPreview.error,
  );

  useEffect(() => {
    if (!activeEntry || !activePreviewKey || isDraggingQuad || running) return;
    const existing = previewCacheRef.current.get(activeEntry.id);
    if (existing && existing.key === activePreviewKey) {
      setPreviewBusy(false);
      return;
    }

    let cancelled = false;
    const reqSeq = ++previewReqSeqRef.current;
    const itemPayload = {
      path: activeEntry.path,
      quad: cloneQuad(activeEntry.quad),
      rotate_quarter: activeEntry.rotateQuarter,
    };
    const optsPayload: PhotoScanOptions = {
      style,
      keep_color: keepColor,
      text_weight: textWeight,
    };
    const targetId = activeEntry.id;
    const keySnapshot = activePreviewKey;

    const timer = window.setTimeout(() => {
      if (cancelled) return;
      setPreviewBusy(true);
      void pdfApi
        .previewPhotoScanUrl(itemPayload, optsPayload, 1200)
        .then((url) => {
          if (
            cancelled ||
            reqSeq !== previewReqSeqRef.current ||
            !mountedRef.current ||
            !itemsRef.current.some((it) => it.id === targetId)
          ) {
            URL.revokeObjectURL(url);
            return;
          }
          const prev = previewCacheRef.current.get(targetId);
          if (prev?.url) URL.revokeObjectURL(prev.url);
          previewCacheRef.current.set(targetId, {
            key: keySnapshot,
            url,
            error: false,
            natW: prev?.natW,
            natH: prev?.natH,
          });
          setPreviewBusy(false);
          setPreviewTick((v) => v + 1);
        })
        .catch(() => {
          if (
            !cancelled &&
            reqSeq === previewReqSeqRef.current &&
            mountedRef.current &&
            itemsRef.current.some((it) => it.id === targetId)
          ) {
            const prev = previewCacheRef.current.get(targetId);
            if (prev?.url) URL.revokeObjectURL(prev.url);
            previewCacheRef.current.set(targetId, {
              key: keySnapshot,
              url: null,
              error: true,
            });
            setPreviewBusy(false);
            setPreviewTick((v) => v + 1);
          }
        });
    }, 250);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [activeEntry, activePreviewKey, isDraggingQuad, running, style, keepColor, textWeight, previewTick]);

  // Listen to photo-scan-progress while creating the PDF
  useEffect(() => {
    if (!running || typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void listen<PhotoScanProgress>("photo-scan-progress", (ev) => {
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

  const handlePickPhotos = async () => {
    if (running) return;
    try {
      const picked = await pdfApi.pickImageFiles();
      if (!picked) return;
      const list = Array.isArray(picked) ? picked : [picked];
      addPaths(list.filter((p): p is string => typeof p === "string" && p.trim().length > 0));
    } catch (e) {
      onNotify(t.errOpen(String(e)));
    }
  };

  const handleRemoveItem = (id: string) => {
    if (running) return;
    setItems((prev) => {
      const idx = prev.findIndex((it) => it.id === id);
      if (idx < 0) return prev;
      const target = prev[idx];
      if (target.thumbUrl) URL.revokeObjectURL(target.thumbUrl);
      if (target.displayUrl) URL.revokeObjectURL(target.displayUrl);
      const pv = previewCacheRef.current.get(id);
      if (pv) {
        if (pv.url) URL.revokeObjectURL(pv.url);
        previewCacheRef.current.delete(id);
      }
      const next = prev.filter((it) => it.id !== id);
      if (activeIdRef.current === id) {
        const nextActive = next[Math.min(idx, next.length - 1)]?.id ?? null;
        setActiveId(nextActive);
      }
      return next;
    });
  };

  const reorderItems = useCallback((fromIdx: number, toIdx: number) => {
    if (fromIdx === toIdx) return;
    setItems((prev) => {
      if (fromIdx < 0 || fromIdx >= prev.length || toIdx < 0 || toIdx >= prev.length) {
        return prev;
      }
      const next = [...prev];
      const [moved] = next.splice(fromIdx, 1);
      next.splice(toIdx, 0, moved);
      return next;
    });
  }, []);

  const updateActiveQuad = useCallback((updater: (quad: PageQuad) => PageQuad) => {
    const id = activeIdRef.current;
    if (!id) return;
    setItems((prev) =>
      prev.map((it) => {
        if (it.id !== id || it.status !== "ready") return it;
        const nextQuad = updater(it.quad);
        if (quadsEqual(nextQuad, it.quad)) return it;
        return { ...it, quad: nextQuad, userEditedQuad: true };
      }),
    );
  }, []);

  const handleRotateActive = (delta: number) => {
    if (!activeEntry || activeEntry.status !== "ready" || running) return;
    const id = activeEntry.id;
    setItems((prev) =>
      prev.map((it) =>
        it.id === id ? { ...it, rotateQuarter: (((it.rotateQuarter + delta) % 4) + 4) % 4 } : it,
      ),
    );
  };

  const handleRedetectActive = async () => {
    if (!activeEntry || running || redetecting || activeEntry.status === "analyzing") return;
    const id = activeEntry.id;
    const path = activeEntry.path;
    setRedetecting(true);
    try {
      const info = await pdfApi.analyzePhoto(path);
      if (!mountedRef.current) return;
      const pv = previewCacheRef.current.get(id);
      if (pv?.error) {
        previewCacheRef.current.delete(id);
        setPreviewTick((v) => v + 1);
      }
      setItems((prev) =>
        prev.map((it) =>
          it.id === id
            ? {
                ...it,
                status: "ready",
                widthPx: info.width_px,
                heightPx: info.height_px,
                quad: cloneQuad(info.quad),
                confident: info.confident,
                userEditedQuad: false,
                errorMsg: null,
              }
            : it,
        ),
      );
    } catch {
      if (!mountedRef.current) return;
      setItems((prev) =>
        prev.map((it) =>
          it.id === id ? { ...it, status: "error", errorMsg: t.photoScanReadError } : it,
        ),
      );
    } finally {
      if (mountedRef.current) setRedetecting(false);
    }
  };

  const startRowPointerDrag = useCallback(
    (entry: PhotoEntry, fromIdx: number, e: React.PointerEvent<HTMLDivElement>) => {
      if (running || e.button !== 0) return;
      if ((e.target as HTMLElement | null)?.closest("button")) return;

      const startX = e.clientX;
      const startY = e.clientY;
      const pointerId = e.pointerId;
      let started = false;
      let finished = false;
      let pointerY = startY;
      let rafId: number | null = null;
      let lastHover: { idx: number; edge: "before" | "after" } | null = null;

      const computeDropTarget = (cy: number): { idx: number; edge: "before" | "after" } | null => {
        const listEl = listRef.current;
        if (!listEl) return null;
        const rows = Array.from(
          listEl.querySelectorAll<HTMLElement>('[data-tool="photoscan-item"]'),
        );
        if (rows.length === 0) return null;

        let bestIdx: number | null = null;
        let bestEdge: "before" | "after" = "before";
        let bestDist = Infinity;

        for (let i = 0; i < rows.length; i++) {
          const el = rows[i];
          const r = el.getBoundingClientRect();
          const rowIdx = Number(el.dataset.index);
          if (!Number.isFinite(rowIdx)) continue;
          if (cy >= r.top && cy <= r.bottom) {
            bestIdx = rowIdx;
            bestEdge = cy < r.top + r.height / 2 ? "before" : "after";
            break;
          }
          const dist = cy < r.top ? r.top - cy : cy - r.bottom;
          if (dist < bestDist) {
            bestDist = dist;
            bestIdx = rowIdx;
            bestEdge = cy < r.top + r.height / 2 ? "before" : "after";
          }
        }

        if (bestIdx === null || isNoOpDropSlot(fromIdx, bestIdx, bestEdge)) {
          return null;
        }
        return { idx: bestIdx, edge: bestEdge };
      };

      const updateHover = (cy: number) => {
        const hit = computeDropTarget(cy);
        if (
          (hit?.idx ?? null) !== (lastHover?.idx ?? null) ||
          (hit?.edge ?? null) !== (lastHover?.edge ?? null)
        ) {
          lastHover = hit;
          setReorderDrop(hit);
        }
      };

      const tickAutoScroll = () => {
        if (!started || finished) {
          rafId = null;
          return;
        }
        const listEl = listRef.current;
        if (listEl && listEl.scrollHeight > listEl.clientHeight) {
          const br = listEl.getBoundingClientRect();
          const edgeZone = 36;
          if (pointerY < br.top + edgeZone) {
            const speed = Math.ceil(((br.top + edgeZone - pointerY) / edgeZone) * 10);
            const nextTop = Math.max(0, listEl.scrollTop - speed);
            if (nextTop !== listEl.scrollTop) {
              listEl.scrollTop = nextTop;
              updateHover(pointerY);
            }
          } else if (pointerY > br.bottom - edgeZone) {
            const speed = Math.ceil(((pointerY - (br.bottom - edgeZone)) / edgeZone) * 10);
            const maxTop = listEl.scrollHeight - listEl.clientHeight;
            const nextTop = Math.min(maxTop, listEl.scrollTop + speed);
            if (nextTop !== listEl.scrollTop) {
              listEl.scrollTop = nextTop;
              updateHover(pointerY);
            }
          }
        }
        rafId = window.requestAnimationFrame(tickAutoScroll);
      };

      const cleanup = (commit: boolean) => {
        if (finished) return;
        finished = true;
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        if (rafId !== null) {
          window.cancelAnimationFrame(rafId);
          rafId = null;
        }
        document.body.style.userSelect = "";
        reorderDragActiveRef.current = false;
        cancelReorderDragRef.current = null;
        if (started) {
          lastQuadDragEndRef.current = Date.now();
          window.setTimeout(() => {
            suppressRowClickRef.current = false;
          }, 0);
        }
        if (commit && started && lastHover) {
          const target = lastHover;
          setItems((prev) => moveItemToSlot(prev, fromIdx, target.idx, target.edge));
        }
        setReorderDrag(null);
        setReorderDrop(null);
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        pointerY = ev.clientY;
        if (!started) {
          if (Math.hypot(ev.clientX - startX, ev.clientY - startY) <= 5) return;
          started = true;
          reorderDragActiveRef.current = true;
          cancelReorderDragRef.current = () => cleanup(false);
          suppressRowClickRef.current = true;
          backdropMouseDownRef.current = false;
          document.body.style.userSelect = "none";
          setReorderDrag({ fromIdx, id: entry.id });
          rafId = window.requestAnimationFrame(tickAutoScroll);
        }
        updateHover(pointerY);
      };

      const onUp = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        cleanup(true);
      };

      const onCancel = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        cleanup(false);
      };

      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    },
    [running],
  );

  const handleJumpNextUnreviewed = useCallback(() => {
    if (running || items.length === 0) return;
    const needsCheck = (it: PhotoEntry) =>
      it.status === "ready" && !it.confident && !it.userEditedQuad;
    const startIdx = activeIndex >= 0 ? activeIndex : -1;
    let target: PhotoEntry | undefined;
    for (let i = startIdx + 1; i < items.length; i++) {
      if (needsCheck(items[i])) {
        target = items[i];
        break;
      }
    }
    if (!target) {
      for (let i = 0; i <= startIdx && i < items.length; i++) {
        if (needsCheck(items[i])) {
          target = items[i];
          break;
        }
      }
    }
    if (!target) return;
    setActiveId(target.id);
    window.requestAnimationFrame(() => {
      rowRefs.current.get(target.id)?.scrollIntoView({ block: "nearest" });
    });
  }, [running, items, activeIndex]);

  const handleUseWholePhoto = () => {
    if (!activeEntry || activeEntry.status !== "ready" || running) return;
    const id = activeEntry.id;
    setItems((prev) =>
      prev.map((it) =>
        it.id === id
          ? { ...it, quad: cloneQuad(FULL_FRAME_QUAD), userEditedQuad: true }
          : it,
      ),
    );
  };

  const startCornerDrag = (cornerIdx: number, e: React.PointerEvent<HTMLButtonElement>) => {
    if (running || !activeEntry || activeEntry.status !== "ready") return;
    e.preventDefault();
    e.stopPropagation();
    const box = photoBoxRef.current;
    if (!box) return;

    backdropMouseDownRef.current = false;
    isDraggingQuadRef.current = true;
    setIsDraggingQuad(true);
    setDraggingCorner(cornerIdx);

    const onMove = (ev: PointerEvent) => {
      const rect = box.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) return;
      const nx = (ev.clientX - rect.left) / rect.width;
      const ny = (ev.clientY - rect.top) / rect.height;
      updateActiveQuad((q) => moveQuadCorner(q, cornerIdx, nx, ny));
    };

    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      lastQuadDragEndRef.current = Date.now();
      isDraggingQuadRef.current = false;
      setIsDraggingQuad(false);
      setDraggingCorner(null);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

  const startEdgeDrag = (edgeIdx: number, e: React.PointerEvent<SVGLineElement>) => {
    if (running || !activeEntry || activeEntry.status !== "ready") return;
    e.preventDefault();
    e.stopPropagation();
    const box = photoBoxRef.current;
    if (!box) return;
    const rect = box.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;

    const startClientX = e.clientX;
    const startClientY = e.clientY;
    const startQuad = cloneQuad(activeEntry.quad);

    backdropMouseDownRef.current = false;
    isDraggingQuadRef.current = true;
    setIsDraggingQuad(true);

    const onMove = (ev: PointerEvent) => {
      const dx = (ev.clientX - startClientX) / rect.width;
      const dy = (ev.clientY - startClientY) / rect.height;
      updateActiveQuad(() => moveQuadEdge(startQuad, edgeIdx, dx, dy));
    };

    const onUp = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      lastQuadDragEndRef.current = Date.now();
      isDraggingQuadRef.current = false;
      setIsDraggingQuad(false);
    };

    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
  };

  const handleCornerKeyDown = (cornerIdx: number, e: React.KeyboardEvent<HTMLButtonElement>) => {
    if (running || !activeEntry || activeEntry.status !== "ready") return;
    const step = e.shiftKey ? 0.025 : 0.005;
    let dx = 0;
    let dy = 0;
    if (e.key === "ArrowLeft") dx = -step;
    else if (e.key === "ArrowRight") dx = step;
    else if (e.key === "ArrowUp") dy = -step;
    else if (e.key === "ArrowDown") dy = step;
    else return;
    e.preventDefault();
    e.stopPropagation();
    updateActiveQuad((q) => {
      const [cx, cy] = q[cornerIdx];
      return moveQuadCorner(q, cornerIdx, cx + dx, cy + dy);
    });
  };

  const needsDiscardConfirm = useMemo(
    () => items.length >= 2 || items.some((it) => it.userEditedQuad),
    [items],
  );

  const requestClose = useCallback(() => {
    if (running) {
      cancelRequestedRef.current = true;
      void pdfApi.cancelPhotosToScanPdf();
      return;
    }
    if (needsDiscardConfirm) {
      setConfirmDiscard(true);
      return;
    }
    onClose();
  }, [running, needsDiscardConfirm, onClose]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        if (reorderDragActiveRef.current && cancelReorderDragRef.current) {
          cancelReorderDragRef.current();
        } else if (confirmDiscard) {
          setConfirmDiscard(false);
        } else {
          requestClose();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [confirmDiscard, requestClose]);

  const handleCreate = async () => {
    if (running || readyItems.length === 0 || analyzingCount > 0) return;
    cancelRequestedRef.current = false;
    setRunning(true);
    setError(null);
    setProgress({ done: 0, total: readyItems.length, page_index: 0 });
    try {
      const payloadItems = readyItems.map((it) => ({
        path: it.path,
        quad: cloneQuad(it.quad),
        rotate_quarter: it.rotateQuarter,
      }));
      const optsPayload: PhotoScanOptions = {
        style,
        keep_color: keepColor,
        text_weight: textWeight,
      };
      const doc = await pdfApi.photosToScanPdf(payloadItems, optsPayload);
      onCreated(doc, t.photoScanDone(doc.page_count));
      onClose();
    } catch (e) {
      if (!cancelRequestedRef.current) {
        const msg = t.errPhotoScan(String(e));
        setError(msg);
        onNotify(msg);
      }
      setRunning(false);
      setProgress(null);
    }
  };

  const stepActive = (dir: -1 | 1) => {
    if (activeIndex < 0 || !items.length) return;
    const nextIdx = Math.max(0, Math.min(items.length - 1, activeIndex + dir));
    if (nextIdx !== activeIndex) setActiveId(items[nextIdx].id);
  };

  // Compute fitted Photo box dimensions in CSS px
  const photoBoxDims = useMemo(() => {
    const iw = activeEntry && activeEntry.widthPx > 0 ? activeEntry.widthPx : 3;
    const ih = activeEntry && activeEntry.heightPx > 0 ? activeEntry.heightPx : 4;
    const availW = Math.max(160, paneSize.w - 16);
    const availH = Math.max(180, paneSize.h - 32);
    const scale = Math.min(availW / iw, availH / ih);
    return {
      w: Math.max(100, Math.floor(iw * scale)),
      h: Math.max(100, Math.floor(ih * scale)),
    };
  }, [activeEntry, paneSize]);

  const activePhotoSrc = activeEntry?.displayUrl || activeEntry?.thumbUrl || null;
  const activeQuad = activeEntry?.quad ?? FULL_FRAME_QUAD;
  const polyPts = activeQuad.map(([x, y]) => [x * photoBoxDims.w, y * photoBoxDims.h] as const);
  const maskPath =
    `M 0 0 H ${photoBoxDims.w} V ${photoBoxDims.h} H 0 Z ` +
    `M ${polyPts[0][0]} ${polyPts[0][1]} ` +
    `L ${polyPts[1][0]} ${polyPts[1][1]} ` +
    `L ${polyPts[2][0]} ${polyPts[2][1]} ` +
    `L ${polyPts[3][0]} ${polyPts[3][1]} Z`;

  const activeResultUrl = !previewFailed && cachedPreview?.url ? cachedPreview.url : undefined;
  const cachedResultNatW = cachedPreview && !cachedPreview.error ? (cachedPreview.natW ?? 0) : 0;
  const cachedResultNatH = cachedPreview && !cachedPreview.error ? (cachedPreview.natH ?? 0) : 0;
  const resultBoxDims = useMemo(() => {
    let rw: number;
    let rh: number;
    if (cachedResultNatW > 0 && cachedResultNatH > 0) {
      rw = cachedResultNatW;
      rh = cachedResultNatH;
    } else if (activeEntry && activeEntry.widthPx > 0 && activeEntry.heightPx > 0) {
      const odd = Math.abs(activeEntry.rotateQuarter) % 2 === 1;
      rw = odd ? activeEntry.heightPx : activeEntry.widthPx;
      rh = odd ? activeEntry.widthPx : activeEntry.heightPx;
    } else {
      rw = 1;
      rh = 1.414;
    }
    const availW = Math.max(120, resultPaneSize.w - 16);
    const availH = Math.max(120, resultPaneSize.h - 16);
    const scale = Math.min(availW / rw, availH / rh);
    return {
      w: Math.max(60, Math.round(rw * scale)),
      h: Math.max(60, Math.round(rh * scale)),
    };
  }, [activeEntry, cachedResultNatW, cachedResultNatH, resultPaneSize]);

  const loupeSize = 112;
  const loupeZoom = 2.5;
  const draggedPt = draggingCorner !== null ? activeQuad[draggingCorner] : null;
  const loupePos = draggedPt ? magnifierCorner(draggedPt) : null;

  return (
    <div
      className="modal-backdrop"
      data-tool="photoscan-backdrop"
      onPointerDown={(e) => {
        backdropMouseDownRef.current = e.target === e.currentTarget;
      }}
      onClick={(e) => {
        if (
          e.target !== e.currentTarget ||
          !backdropMouseDownRef.current ||
          isDraggingQuadRef.current ||
          Date.now() - lastQuadDragEndRef.current < 250
        ) {
          return;
        }
        requestClose();
      }}
    >
      <div
        className="modal-card scanclean-card"
        data-tool="photoscan-modal"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            <Camera size={16} />
            {t.photoScanBtn}
          </span>
          <button
            type="button"
            className="icon-btn"
            data-tool="photoscan-close"
            title={t.close}
            aria-label={t.close}
            onClick={requestClose}
          >
            <X size={16} />
          </button>
        </div>

        <div className="scanclean-grid">
          <div className="scanclean-settings photoscan-settings">
            {items.length === 0 ? (
              <div className="photoscan-empty-col" data-tool="photoscan-empty">
                <Camera size={28} />
                <div className="scanclean-muted">{t.photoScanEmptyHint}</div>
                <button
                  type="button"
                  className="primary-btn"
                  data-tool="photoscan-pick"
                  onClick={() => void handlePickPhotos()}
                >
                  <ImagePlus size={15} />
                  <span>{t.photoScanPickBtn}</span>
                </button>
              </div>
            ) : (
              <>
                <div className="photoscan-list" ref={listRef} data-tool="photoscan-list">
                  {items.map((entry, idx) => {
                    const isActive = entry.id === activeId;
                    const pageNo = pageNumberMap.get(entry.id);
                    const needsCheck =
                      entry.status === "ready" && !entry.confident && !entry.userEditedQuad;
                    const isDragged = reorderDrag?.id === entry.id;
                    const dropEdge = reorderDrop?.idx === idx ? reorderDrop.edge : null;
                    return (
                      <div
                        key={entry.id}
                        ref={(el) => {
                          if (el) rowRefs.current.set(entry.id, el);
                          else rowRefs.current.delete(entry.id);
                        }}
                        className={`blankpages-row photoscan-row${isActive ? " active" : ""}${
                          entry.status === "error" ? " error" : ""
                        }${isDragged ? " dragging" : ""}${
                          dropEdge === "before"
                            ? " drop-before"
                            : dropEdge === "after"
                              ? " drop-after"
                              : ""
                        }`}
                        data-tool="photoscan-item"
                        data-index={idx}
                        data-status={entry.status}
                        data-drop-edge={dropEdge ?? undefined}
                        tabIndex={0}
                        onPointerDown={(e) => startRowPointerDrag(entry, idx, e)}
                        onClick={() => {
                          if (suppressRowClickRef.current) {
                            suppressRowClickRef.current = false;
                            return;
                          }
                          setActiveId(entry.id);
                        }}
                        onKeyDown={(e) => {
                          if (running) return;
                          if (e.altKey && e.key === "ArrowUp") {
                            e.preventDefault();
                            if (idx > 0) {
                              reorderItems(idx, idx - 1);
                              window.requestAnimationFrame(() =>
                                rowRefs.current.get(entry.id)?.focus(),
                              );
                            }
                          } else if (e.altKey && e.key === "ArrowDown") {
                            e.preventDefault();
                            if (idx < items.length - 1) {
                              reorderItems(idx, idx + 1);
                              window.requestAnimationFrame(() =>
                                rowRefs.current.get(entry.id)?.focus(),
                              );
                            }
                          } else if (!e.altKey && e.key === "ArrowUp" && idx > 0) {
                            e.preventDefault();
                            const prevId = items[idx - 1].id;
                            setActiveId(prevId);
                            rowRefs.current.get(prevId)?.focus();
                          } else if (!e.altKey && e.key === "ArrowDown" && idx < items.length - 1) {
                            e.preventDefault();
                            const nextId = items[idx + 1].id;
                            setActiveId(nextId);
                            rowRefs.current.get(nextId)?.focus();
                          }
                        }}
                      >
                        <div className="blankpages-thumb photoscan-thumb">
                          {entry.thumbUrl ? (
                            <img src={entry.thumbUrl} alt="" />
                          ) : entry.status === "error" ? (
                            <AlertTriangle size={15} className="photoscan-thumb-err" />
                          ) : (
                            <Camera size={14} className="photoscan-thumb-wait" />
                          )}
                        </div>

                        <div className="photoscan-row-meta">
                          <div className="photoscan-row-top">
                            {pageNo !== undefined && (
                              <span className="photoscan-page-badge" data-tool="photoscan-pageno">
                                {pageNo}
                              </span>
                            )}
                            <span className="photoscan-row-name" title={entry.path}>
                              {entry.fileName}
                            </span>
                          </div>
                          {entry.status === "analyzing" && (
                            <span className="scanclean-muted" data-tool="photoscan-analyzing">
                              {t.photoScanAnalyzing}
                            </span>
                          )}
                          {entry.status === "error" && (
                            <span className="scanclean-error" data-tool="photoscan-item-error">
                              {entry.errorMsg ?? t.photoScanReadError}
                            </span>
                          )}
                          {needsCheck && (
                            <span
                              className="blankpages-nearly-tag"
                              data-tool="photoscan-check-badge"
                            >
                              {t.photoScanCheckCorners}
                            </span>
                          )}
                        </div>

                        <button
                          type="button"
                          className="icon-btn photoscan-row-del"
                          data-tool="photoscan-remove"
                          title={t.delete}
                          aria-label={t.delete}
                          disabled={running}
                          onPointerDown={(e) => e.stopPropagation()}
                          onClick={(e) => {
                            e.stopPropagation();
                            handleRemoveItem(entry.id);
                          }}
                        >
                          <Trash2 size={13} />
                        </button>
                      </div>
                    );
                  })}
                </div>

                <button
                  type="button"
                  className="secondary-btn photoscan-add-btn"
                  data-tool="photoscan-add"
                  disabled={running}
                  onClick={() => void handlePickPhotos()}
                >
                  <ImagePlus size={14} />
                  <span>{t.photoScanAddBtn}</span>
                </button>
              </>
            )}

            <div className="photoscan-options">
              <div className="field-row">
                <label>{t.photoScanStyle}</label>
                <div className="scanclean-seg photoscan-style-seg">
                  <button
                    type="button"
                    data-tool="photoscan-style-scan"
                    className={style === "scan" ? "active" : ""}
                    disabled={running}
                    onClick={() => setStyle("scan")}
                  >
                    {t.photoScanStyleScan}
                  </button>
                  <button
                    type="button"
                    data-tool="photoscan-style-photo"
                    className={style === "photo" ? "active" : ""}
                    disabled={running}
                    onClick={() => setStyle("photo")}
                  >
                    {t.photoScanStylePhoto}
                  </button>
                </div>
              </div>

              {style === "scan" && (
                <>
                  <label className="scanclean-check">
                    <input
                      type="checkbox"
                      data-tool="photoscan-keep-color"
                      checked={keepColor}
                      disabled={running}
                      onChange={(e) => setKeepColor(e.target.checked)}
                    />
                    {t.scanCleanKeepColor}
                  </label>

                  <div className="field-row">
                    <label>
                      {t.scanCleanWeight}: <strong>{t.scanCleanWeightLabels[textWeight + 2]}</strong>
                    </label>
                    <input
                      type="range"
                      data-tool="photoscan-weight"
                      min={-2}
                      max={2}
                      step={1}
                      value={textWeight}
                      disabled={running}
                      onChange={(e) => setTextWeight(parseInt(e.target.value, 10))}
                    />
                  </div>
                </>
              )}
            </div>

            {error && (
              <div className="scanclean-error" data-tool="photoscan-error">
                {error}
              </div>
            )}
          </div>

          <div className="scanclean-preview">
            <div className="scanclean-toolbar">
              <button
                type="button"
                className="icon-btn"
                data-tool="photoscan-prev"
                title={t.prevPage}
                aria-label={t.prevPage}
                disabled={activeIndex <= 0 || running}
                onClick={() => stepActive(-1)}
              >
                <ChevronLeft size={16} />
              </button>
              <span data-tool="photoscan-counter">
                {activeIndex >= 0 ? `${activeIndex + 1} / ${items.length}` : "–"}
              </span>
              <button
                type="button"
                className="icon-btn"
                data-tool="photoscan-next"
                title={t.nextPage}
                aria-label={t.nextPage}
                disabled={activeIndex < 0 || activeIndex >= items.length - 1 || running}
                onClick={() => stepActive(1)}
              >
                <ChevronRight size={16} />
              </button>

              <span className="photoscan-toolbar-sep" />

              <button
                type="button"
                className="icon-btn"
                data-tool="photoscan-rotate-left"
                title={t.rotateLeft}
                aria-label={t.rotateLeft}
                disabled={!activeEntry || activeEntry.status !== "ready" || running}
                onClick={() => handleRotateActive(-1)}
              >
                <RotateCcw size={15} />
              </button>
              <button
                type="button"
                className="icon-btn"
                data-tool="photoscan-rotate-right"
                title={t.rotateRight}
                aria-label={t.rotateRight}
                disabled={!activeEntry || activeEntry.status !== "ready" || running}
                onClick={() => handleRotateActive(1)}
              >
                <RotateCw size={15} />
              </button>

              <div style={{ marginLeft: "auto", display: "inline-flex", gap: 6 }}>
                <button
                  type="button"
                  className="secondary-btn photoscan-tb-btn"
                  data-tool="photoscan-redetect"
                  disabled={
                    !activeEntry ||
                    activeEntry.status === "analyzing" ||
                    redetecting ||
                    running
                  }
                  onClick={() => void handleRedetectActive()}
                >
                  <Scan size={14} />
                  <span>{t.photoScanRedetect}</span>
                </button>
                <button
                  type="button"
                  className="secondary-btn photoscan-tb-btn"
                  data-tool="photoscan-whole"
                  disabled={!activeEntry || activeEntry.status !== "ready" || running}
                  onClick={handleUseWholePhoto}
                >
                  <Maximize2 size={14} />
                  <span>{t.photoScanWholePhoto}</span>
                </button>
              </div>
            </div>

            <div className="scanclean-stage-wrap">
              <div className="scanclean-stage photoscan-stage">
                {!activeEntry ? (
                  <div className="blankpages-empty-stage">
                    <Camera size={28} />
                    <span>{t.photoScanEmptyHint}</span>
                  </div>
                ) : activeEntry.status === "analyzing" ? (
                  <div className="blankpages-empty-stage">
                    <Camera size={28} />
                    <span>{t.photoScanAnalyzing}</span>
                  </div>
                ) : activeEntry.status === "error" ? (
                  <div className="blankpages-empty-stage">
                    <AlertTriangle size={28} />
                    <span>{activeEntry.errorMsg ?? t.photoScanReadError}</span>
                  </div>
                ) : (
                  <div className="scanclean-page split photoscan-split">
                    <div className="scanclean-pane photoscan-pane">
                      <div className="scanclean-pane-label">{t.photoScanPanePhoto}</div>
                      <div className="photoscan-pane-body" ref={photoPaneBodyRef}>
                        <div
                          ref={photoBoxRef}
                          className="photoscan-photo-box"
                          data-tool="photoscan-photo-box"
                          style={{ width: photoBoxDims.w, height: photoBoxDims.h }}
                        >
                          {activePhotoSrc && (
                            <img
                              src={activePhotoSrc}
                              alt={t.photoScanPanePhoto}
                            />
                          )}
                          <svg
                            className="photoscan-overlay"
                            viewBox={`0 0 ${photoBoxDims.w} ${photoBoxDims.h}`}
                            width={photoBoxDims.w}
                            height={photoBoxDims.h}
                          >
                            <path
                              d={maskPath}
                              fill="rgba(0, 0, 0, 0.42)"
                              fillRule="evenodd"
                              pointerEvents="none"
                            />
                            {([0, 1, 2, 3] as const).map((edgeIdx) => {
                              const p0 = polyPts[edgeIdx];
                              const p1 = polyPts[(edgeIdx + 1) % 4];
                              return (
                                <g key={edgeIdx}>
                                  <line
                                    x1={p0[0]}
                                    y1={p0[1]}
                                    x2={p1[0]}
                                    y2={p1[1]}
                                    className="photoscan-edge-vis"
                                    pointerEvents="none"
                                  />
                                  <line
                                    x1={p0[0]}
                                    y1={p0[1]}
                                    x2={p1[0]}
                                    y2={p1[1]}
                                    className="photoscan-edge-hit"
                                    data-tool={`photoscan-edge-${edgeIdx}`}
                                    onPointerDown={(e) => startEdgeDrag(edgeIdx, e)}
                                  />
                                </g>
                              );
                            })}
                          </svg>

                          {([0, 1, 2, 3] as const).map((cornerIdx) => {
                            const [nx, ny] = activeQuad[cornerIdx];
                            return (
                              <button
                                key={cornerIdx}
                                type="button"
                                className={`photoscan-handle${
                                  draggingCorner === cornerIdx ? " active" : ""
                                }`}
                                data-tool={`photoscan-corner-${cornerIdx}`}
                                aria-label={`${t.photoScanPanePhoto} ${cornerIdx + 1}`}
                                style={{
                                  left: `${nx * 100}%`,
                                  top: `${ny * 100}%`,
                                }}
                                onPointerDown={(e) => startCornerDrag(cornerIdx, e)}
                                onKeyDown={(e) => handleCornerKeyDown(cornerIdx, e)}
                              >
                                <span className="photoscan-handle-dot" />
                              </button>
                            );
                          })}

                          {draggedPt && loupePos && activePhotoSrc && (
                            <div
                              className={`photoscan-magnifier pos-${loupePos}`}
                              data-tool="photoscan-magnifier"
                              data-pos={loupePos}
                              style={{
                                width: loupeSize,
                                height: loupeSize,
                                backgroundImage: `url(${activePhotoSrc})`,
                                backgroundSize: `${photoBoxDims.w * loupeZoom}px ${
                                  photoBoxDims.h * loupeZoom
                                }px`,
                                backgroundPosition: `${
                                  loupeSize / 2 - draggedPt[0] * photoBoxDims.w * loupeZoom
                                }px ${
                                  loupeSize / 2 - draggedPt[1] * photoBoxDims.h * loupeZoom
                                }px`,
                              }}
                            >
                              <span className="photoscan-magnifier-cross-h" />
                              <span className="photoscan-magnifier-cross-v" />
                            </div>
                          )}
                        </div>
                      </div>
                      <div className="photoscan-drag-hint">{t.photoScanDragHint}</div>
                    </div>

                    <div className="scanclean-pane photoscan-pane">
                      <div className="scanclean-pane-label">{t.photoScanPaneResult}</div>
                      <div className="photoscan-pane-body" ref={resultPaneBodyRef}>
                        {previewFailed ? (
                          <div
                            className="blankpages-empty-stage photoscan-preview-error"
                            data-tool="photoscan-preview-error"
                          >
                            <AlertTriangle size={24} />
                            <span>{t.photoScanReadError}</span>
                          </div>
                        ) : (
                          <div
                            className={`scanclean-sheet photoscan-result-sheet${
                              previewBusy || (!isDraggingQuad && previewStale) ? " stale" : ""
                            }`}
                            data-tool="photoscan-result-sheet"
                            style={{ width: resultBoxDims.w, height: resultBoxDims.h }}
                          >
                            {activeResultUrl && (
                              <img
                                src={activeResultUrl}
                                alt={t.photoScanPaneResult}
                                onLoad={(e) => {
                                  const nw = e.currentTarget.naturalWidth;
                                  const nh = e.currentTarget.naturalHeight;
                                  if (!activeEntry || nw <= 0 || nh <= 0) return;
                                  const cur = previewCacheRef.current.get(activeEntry.id);
                                  if (
                                    cur &&
                                    cur.url === activeResultUrl &&
                                    (cur.natW !== nw || cur.natH !== nh)
                                  ) {
                                    cur.natW = nw;
                                    cur.natH = nh;
                                    setPreviewTick((v) => v + 1);
                                  }
                                }}
                              />
                            )}
                          </div>
                        )}
                      </div>
                    </div>
                  </div>
                )}
              </div>

              {(previewBusy ||
                (!isDraggingQuad && previewStale && activeEntry?.status === "ready")) &&
                !previewFailed && (
                  <div className="scanclean-busy" data-tool="photoscan-preview-busy">
                    {t.scanCleanRendering}
                  </div>
                )}
            </div>
          </div>
        </div>

        <div className="modal-foot photoscan-foot">
          {running && progress && (
            <div className="scanclean-progress" data-tool="photoscan-progress">
              <div className="scanclean-progress-bar">
                <div
                  style={{
                    width: `${(progress.done / Math.max(1, progress.total)) * 100}%`,
                  }}
                />
              </div>
              <span>
                {t.photoScanProgress(
                  Math.min(progress.done + 1, progress.total),
                  progress.total,
                )}
              </span>
            </div>
          )}

          <div className="photoscan-foot-right">
            {!running && unreviewedCount > 0 && (
              <button
                type="button"
                className="photoscan-check-reminder"
                data-tool="photoscan-check-reminder"
                onClick={handleJumpNextUnreviewed}
              >
                {t.photoScanNeedCheck(unreviewedCount)}
              </button>
            )}
            <div className="photoscan-foot-btns">
              <button
                type="button"
                className="secondary-btn"
                data-tool="photoscan-cancel"
                onClick={requestClose}
              >
                {t.cancel}
              </button>
              <button
                type="button"
                className="primary-btn"
                data-tool="photoscan-create"
                disabled={running || readyItems.length === 0 || analyzingCount > 0}
                onClick={() => void handleCreate()}
              >
                {t.photoScanCreateBtn(readyItems.length)}
              </button>
            </div>
          </div>
        </div>
      </div>

      {confirmDiscard && (
        <div
          className="modal-backdrop photoscan-confirm-backdrop"
          onClick={(e) => {
            e.stopPropagation();
            setConfirmDiscard(false);
          }}
        >
          <div
            className="modal-card choice-dialog"
            data-tool="photoscan-discard-confirm"
            role="alertdialog"
            aria-modal="true"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="choice-main">
              <span className="choice-icon" aria-hidden="true">
                <AlertTriangle size={20} />
              </span>
              <div className="choice-content">
                <div className="choice-question">{t.photoScanDiscardQuestion}</div>
              </div>
              <button
                type="button"
                className="choice-close"
                title={t.close}
                aria-label={t.close}
                onClick={() => setConfirmDiscard(false)}
              >
                <X size={16} />
              </button>
            </div>
            <div className="choice-foot">
              <button
                type="button"
                className="secondary-btn choice-discard"
                data-tool="photoscan-discard-yes"
                onClick={() => {
                  setConfirmDiscard(false);
                  onClose();
                }}
              >
                {t.photoScanDiscardBtn}
              </button>
              <button
                type="button"
                className="primary-btn"
                data-tool="photoscan-discard-stay"
                autoFocus
                onClick={() => setConfirmDiscard(false)}
              >
                {t.photoScanStayBtn}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
