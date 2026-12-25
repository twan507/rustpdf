import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  FolderOpen,
  Lock,
  Plus,
  RotateCcw,
  RotateCw,
  Trash2,
  X,
} from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import {
  fetchCachedThumbUrl,
  getCachedThumbUrl,
  makeThumbCacheKey,
  onThumbCacheEvict,
} from "../api/renderCache";
import { strings, type Lang } from "../i18n/vi";
import type { CombinePage, DocInfo } from "../types";
import {
  PageCardShell,
  PageDragGhost,
  computeGridDropHit,
  reorderItemsByUid,
  stepAutoScroll,
  type DragGhostInfo,
  type DropTargetState,
} from "./pageGridShared";

export interface CombinePagesStudioProps {
  lang: Lang;
  pdfDocs: DocInfo[];
  initialDocId: string | null;
  passwordPromptOpen?: boolean;
  onClose: () => void;
  onOpenMoreFiles: () => Promise<void> | void;
  onCreated: (doc: DocInfo, msg: string) => void;
  onNotify: (msg: string) => void;
}

interface PickedPageItem {
  uid: string;
  docId: string;
  pageIndex: number;
  rotateDelta: number;
  fileName: string;
  colorIndex: number;
}

interface SourcePickRef {
  docId: string;
  pageIndex: number;
}

interface ActiveDragState extends DragGhostInfo {
  kind: "from-left" | "reorder-right";
  draggedRightUids?: Set<string>;
}

const COMBINE_THUMB_WIDTH = 240;
const SRC_CARD_MIN_W = 104;
const SRC_GRID_GAP = 10;
const SRC_ROW_H = 166;
const SRC_OVERSCAN_ROWS = 2;
const DRAG_THRESHOLD_PX = 8;
const SRC_COLOR_VARS = [
  "var(--combine-src-0)",
  "var(--combine-src-1)",
  "var(--combine-src-2)",
  "var(--combine-src-3)",
  "var(--combine-src-4)",
  "var(--combine-src-5)",
] as const;

function makeSrcKey(docId: string, pageIndex: number): string {
  return `${docId}\u0000${pageIndex}`;
}

function formatLocalCombineFileName(lang: Lang): string {
  const now = new Date();
  const y = now.getFullYear();
  const m = String(now.getMonth() + 1).padStart(2, "0");
  const d = String(now.getDate()).padStart(2, "0");
  const prefix = lang === "vi" ? "Ghép" : "Combined";
  return `${prefix} ${y}-${m}-${d}.pdf`;
}

interface SourceCardProps {
  docId: string;
  revision: number;
  pageIndex: number;
  thumbUrl: string | undefined;
  isSelected: boolean;
  pickedCount: number;
  addThisPageLabel: string;
  disabled: boolean;
  onSelectClick: (e: React.MouseEvent, docId: string, pageIndex: number) => void;
  onDoubleClickAdd: (e: React.MouseEvent, docId: string, pageIndex: number) => void;
  onPlusClick: (e: React.MouseEvent, docId: string, pageIndex: number) => void;
  onPointerDownCard: (e: React.PointerEvent, docId: string, pageIndex: number) => void;
  onImgError: (docId: string, revision: number, pageIndex: number) => void;
}

const SourceCard = memo<SourceCardProps>(
  ({
    docId,
    revision,
    pageIndex,
    thumbUrl,
    isSelected,
    pickedCount,
    addThisPageLabel,
    disabled,
    onSelectClick,
    onDoubleClickAdd,
    onPlusClick,
    onPointerDownCard,
    onImgError,
  }) => {
    return (
      <div
        className={`combine-src-card${isSelected ? " selected" : ""}${
          pickedCount > 0 ? " picked" : ""
        }`}
        data-tool="combine-src-card"
        data-doc-id={docId}
        data-page-index={pageIndex}
        tabIndex={0}
        onPointerDown={(e) => onPointerDownCard(e, docId, pageIndex)}
        onClick={(e) => onSelectClick(e, docId, pageIndex)}
        onDoubleClick={(e) => onDoubleClickAdd(e, docId, pageIndex)}
      >
        <div className="combine-src-thumb-wrap">
          {pickedCount > 0 && (
            <span
              className="combine-picked-badge"
              data-tool="combine-picked-badge"
              data-picked-count={pickedCount}
              aria-hidden="true"
            >
              {pickedCount === 1 ? <Check size={11} strokeWidth={2.8} /> : pickedCount}
            </span>
          )}
          <button
            type="button"
            className="combine-src-add-btn"
            data-tool="combine-src-add"
            title={addThisPageLabel}
            aria-label={addThisPageLabel}
            disabled={disabled}
            onPointerDown={(e) => e.stopPropagation()}
            onDoubleClick={(e) => e.stopPropagation()}
            onClick={(e) => onPlusClick(e, docId, pageIndex)}
          >
            <Plus size={13} strokeWidth={2.5} />
          </button>
          {thumbUrl ? (
            <img
              src={thumbUrl}
              alt=""
              draggable={false}
              decoding="async"
              onError={() => onImgError(docId, revision, pageIndex)}
            />
          ) : (
            <div className="combine-src-placeholder" />
          )}
        </div>
        <div className="combine-src-page-num">{pageIndex + 1}</div>
      </div>
    );
  }
);

interface VirtualSourceGroupGridProps {
  doc: DocInfo;
  scrollContainerRef: React.RefObject<HTMLDivElement | null>;
  scrollTick: number;
  layoutVersion: number;
  thumbUrls: Record<string, string>;
  leftSelected: Set<string>;
  pickedCounts: Map<string, number>;
  addThisPageLabel: string;
  disabled: boolean;
  onVisiblePagesChange: (docId: string, revision: number, pages: number[]) => void;
  onSelectClick: (e: React.MouseEvent, docId: string, pageIndex: number) => void;
  onDoubleClickAdd: (e: React.MouseEvent, docId: string, pageIndex: number) => void;
  onPlusClick: (e: React.MouseEvent, docId: string, pageIndex: number) => void;
  onPointerDownCard: (e: React.PointerEvent, docId: string, pageIndex: number) => void;
  onImgError: (docId: string, revision: number, pageIndex: number) => void;
}

const VirtualSourceGroupGrid = memo<VirtualSourceGroupGridProps>(
  ({
    doc,
    scrollContainerRef,
    scrollTick,
    layoutVersion,
    thumbUrls,
    leftSelected,
    pickedCounts,
    addThisPageLabel,
    disabled,
    onVisiblePagesChange,
    onSelectClick,
    onDoubleClickAdd,
    onPlusClick,
    onPointerDownCard,
    onImgError,
  }) => {
    const outerRef = useRef<HTMLDivElement | null>(null);
    const [gridWidth, setGridWidth] = useState(400);
    const [range, setRange] = useState<{ startRow: number; endRow: number }>({
      startRow: 0,
      endRow: 4,
    });

    useEffect(() => {
      const el = outerRef.current;
      if (!el) return;
      const measure = () => {
        const w = el.clientWidth;
        if (w > 40) setGridWidth((prev) => (prev === w ? prev : w));
      };
      measure();
      if (typeof ResizeObserver === "undefined") return;
      const ro = new ResizeObserver(measure);
      ro.observe(el);
      return () => ro.disconnect();
    }, []);

    const cols = Math.max(
      2,
      Math.floor((gridWidth + SRC_GRID_GAP) / (SRC_CARD_MIN_W + SRC_GRID_GAP))
    );
    const totalRows = Math.ceil(doc.page_count / cols);
    const totalHeight = totalRows > 0 ? totalRows * SRC_ROW_H - SRC_GRID_GAP : 0;

    useEffect(() => {
      const outer = outerRef.current;
      const scroller = scrollContainerRef.current;
      if (!outer || !scroller || totalRows === 0) {
        setRange({ startRow: 0, endRow: -1 });
        return;
      }
      const sr = scroller.getBoundingClientRect();
      const or = outer.getBoundingClientRect();
      const groupTopInScroll = or.top - sr.top + scroller.scrollTop;
      const viewTop = scroller.scrollTop;
      const viewBottom = viewTop + Math.max(240, scroller.clientHeight);
      const relTop = viewTop - groupTopInScroll;
      const relBottom = viewBottom - groupTopInScroll;

      const rawStart = Math.floor(relTop / SRC_ROW_H) - SRC_OVERSCAN_ROWS;
      const rawEnd = Math.ceil(relBottom / SRC_ROW_H) + SRC_OVERSCAN_ROWS;

      if (rawEnd < 0 || rawStart >= totalRows) {
        setRange((prev) => (prev.startRow === 0 && prev.endRow === -1 ? prev : { startRow: 0, endRow: -1 }));
        return;
      }
      const startRow = Math.max(0, Math.min(totalRows - 1, rawStart));
      const endRow = Math.max(startRow, Math.min(totalRows - 1, rawEnd));
      setRange((prev) =>
        prev.startRow === startRow && prev.endRow === endRow ? prev : { startRow, endRow }
      );
    }, [scrollContainerRef, scrollTick, layoutVersion, totalRows, cols]);

    const visiblePages = useMemo(() => {
      if (range.endRow < range.startRow || doc.page_count === 0) return [] as number[];
      const startIdx = range.startRow * cols;
      const endIdx = Math.min(doc.page_count, (range.endRow + 1) * cols);
      const out: number[] = [];
      for (let i = startIdx; i < endIdx; i++) out.push(i);
      return out;
    }, [range.startRow, range.endRow, cols, doc.page_count]);

    useEffect(() => {
      onVisiblePagesChange(doc.doc_id, doc.revision, visiblePages);
    }, [doc.doc_id, doc.revision, visiblePages, onVisiblePagesChange]);

    useEffect(() => {
      return () => {
        onVisiblePagesChange(doc.doc_id, doc.revision, []);
      };
    }, [doc.doc_id, doc.revision, onVisiblePagesChange]);

    return (
      <div
        ref={outerRef}
        className="combine-src-grid-outer"
        style={{ height: totalHeight }}
        data-tool="combine-src-grid"
        data-doc-id={doc.doc_id}
      >
        {visiblePages.length > 0 && (
          <div
            className="combine-src-grid-inner"
            style={{
              gridTemplateColumns: `repeat(${cols}, minmax(0, 1fr))`,
              transform: `translateY(${range.startRow * SRC_ROW_H}px)`,
            }}
          >
            {visiblePages.map((pIdx) => {
              const tKey = makeThumbCacheKey(doc.doc_id, doc.revision, pIdx, COMBINE_THUMB_WIDTH);
              const sKey = makeSrcKey(doc.doc_id, pIdx);
              return (
                <SourceCard
                  key={pIdx}
                  docId={doc.doc_id}
                  revision={doc.revision}
                  pageIndex={pIdx}
                  thumbUrl={thumbUrls[tKey]}
                  isSelected={leftSelected.has(sKey)}
                  pickedCount={pickedCounts.get(sKey) ?? 0}
                  addThisPageLabel={addThisPageLabel}
                  disabled={disabled}
                  onSelectClick={onSelectClick}
                  onDoubleClickAdd={onDoubleClickAdd}
                  onPlusClick={onPlusClick}
                  onPointerDownCard={onPointerDownCard}
                  onImgError={onImgError}
                />
              );
            })}
          </div>
        )}
      </div>
    );
  }
);

interface RightPickedCardProps {
  item: PickedPageItem;
  idx: number;
  rev: number;
  tKey: string;
  thumbUrl: string | undefined;
  colorVar: string;
  isSelected: boolean;
  isDragging: boolean;
  dropEdge: "before" | "after" | null;
  registerCardEl: (
    uid: string,
    docId: string,
    rev: number,
    pageIdx: number,
    el: HTMLDivElement | null
  ) => void;
  onPointerDown: (e: React.PointerEvent, uid: string) => void;
  onClick: (e: React.MouseEvent, uid: string, idx: number) => void;
  onImgError: (docId: string, rev: number, pageIdx: number) => void;
}

const RightPickedCard = memo<RightPickedCardProps>(
  ({
    item,
    idx,
    rev,
    tKey,
    thumbUrl,
    colorVar,
    isSelected,
    isDragging,
    dropEdge,
    registerCardEl,
    onPointerDown,
    onClick,
    onImgError,
  }) => {
    const cardRef = useCallback(
      (el: HTMLDivElement | null) => {
        registerCardEl(item.uid, item.docId, rev, item.pageIndex, el);
      },
      [registerCardEl, item.uid, item.docId, rev, item.pageIndex]
    );
    const handlePointerDown = useCallback(
      (e: React.PointerEvent<HTMLDivElement>) => onPointerDown(e, item.uid),
      [onPointerDown, item.uid]
    );
    const handleClick = useCallback(
      (e: React.MouseEvent<HTMLDivElement>) => onClick(e, item.uid, idx),
      [onClick, item.uid, idx]
    );
    const handleImgError = useCallback(
      () => onImgError(item.docId, rev, item.pageIndex),
      [onImgError, item.docId, rev, item.pageIndex]
    );
    const label = useMemo(
      () => (
        <span className="combine-out-label">
          <span
            className="combine-src-dot"
            style={{ backgroundColor: colorVar }}
            aria-hidden="true"
          />
          <span className="combine-out-name" title={item.fileName}>
            {item.fileName}
          </span>
          <span className="combine-out-page">· {item.pageIndex + 1}</span>
        </span>
      ),
      [colorVar, item.fileName, item.pageIndex]
    );

    return (
      <PageCardShell
        idx={idx}
        uid={item.uid}
        dataTool="combine-out-card"
        thumbKeyAttr={tKey}
        thumbUrl={thumbUrl}
        hasThumbPlaceholder
        rotDelta={item.rotateDelta}
        isSelected={isSelected}
        isDragging={isDragging}
        dropEdge={dropEdge}
        tabIndex={0}
        cardRef={cardRef}
        onPointerDown={handlePointerDown}
        onClick={handleClick}
        onImgError={handleImgError}
        label={label}
      />
    );
  }
);

export const CombinePagesStudio: React.FC<CombinePagesStudioProps> = ({
  lang,
  pdfDocs,
  initialDocId,
  passwordPromptOpen = false,
  onClose,
  onOpenMoreFiles,
  onCreated,
  onNotify,
}) => {
  const t = strings[lang];

  // Stable cycling color assignment per doc_id
  const colorMapRef = useRef<Map<string, number>>(new Map());
  const nextColorRef = useRef(0);
  const getDocColorIndex = useCallback((docId: string): number => {
    const existing = colorMapRef.current.get(docId);
    if (existing !== undefined) return existing;
    const assigned = nextColorRef.current % SRC_COLOR_VARS.length;
    nextColorRef.current += 1;
    colorMapRef.current.set(docId, assigned);
    return assigned;
  }, []);
  for (const d of pdfDocs) {
    getDocColorIndex(d.doc_id);
  }

  const docById = useMemo(() => {
    const m = new Map<string, DocInfo>();
    for (const d of pdfDocs) m.set(d.doc_id, d);
    return m;
  }, [pdfDocs]);
  const docByIdRef = useRef(docById);
  docByIdRef.current = docById;
  const pdfDocsRef = useRef(pdfDocs);
  pdfDocsRef.current = pdfDocs;

  // Initial expanded group: only initialDocId (or active/first PDF tab)
  const [expandedDocIds, setExpandedDocIds] = useState<Set<string>>(() => {
    if (initialDocId && pdfDocs.some((d) => d.doc_id === initialDocId)) {
      return new Set([initialDocId]);
    }
    if (pdfDocs.length > 0) {
      return new Set([pdfDocs[0].doc_id]);
    }
    return new Set();
  });
  const [layoutVersion, setLayoutVersion] = useState(0);
  const [scrollTick, setScrollTick] = useState(0);

  // Auto-expand newly opened PDF tabs (from Open more files or drag-drop)
  const seenDocIdsRef = useRef<Set<string>>(new Set(pdfDocs.map((d) => d.doc_id)));
  const groupHeaderElsRef = useRef<Map<string, HTMLDivElement>>(new Map());
  useEffect(() => {
    const added: string[] = [];
    for (const d of pdfDocs) {
      if (!seenDocIdsRef.current.has(d.doc_id)) {
        seenDocIdsRef.current.add(d.doc_id);
        added.push(d.doc_id);
      }
    }
    if (added.length > 0) {
      setExpandedDocIds((prev) => {
        const next = new Set(prev);
        for (const id of added) next.add(id);
        return next;
      });
      setLayoutVersion((v) => v + 1);
      const lastNewId = added[added.length - 1];
      window.requestAnimationFrame(() => {
        groupHeaderElsRef.current.get(lastNewId)?.scrollIntoView({
          block: "nearest",
          inline: "nearest",
        });
      });
    }
  }, [pdfDocs]);

  // Encryption status lookup (uses doc.is_encrypted, falls back to getDocMetadata if omitted)
  const [metaEncrypted, setMetaEncrypted] = useState<Record<string, boolean>>({});
  const metaFetchedRef = useRef<Set<string>>(new Set());
  useEffect(() => {
    let alive = true;
    for (const d of pdfDocs) {
      if (typeof d.is_encrypted === "boolean") continue;
      if (metaFetchedRef.current.has(d.doc_id)) continue;
      metaFetchedRef.current.add(d.doc_id);
      void pdfApi
        .getDocMetadata(d.doc_id)
        .then((meta) => {
          if (!alive) return;
          setMetaEncrypted((prev) =>
            prev[d.doc_id] === meta.is_encrypted ? prev : { ...prev, [d.doc_id]: meta.is_encrypted }
          );
        })
        .catch(() => {});
    }
    return () => {
      alive = false;
    };
  }, [pdfDocs]);

  const isDocEncrypted = useCallback(
    (docId: string): boolean => {
      const d = docById.get(docId);
      if (d && typeof d.is_encrypted === "boolean") return d.is_encrypted;
      return Boolean(metaEncrypted[docId]);
    },
    [docById, metaEncrypted]
  );

  // Left and Right selection & output state
  const [leftSelected, setLeftSelected] = useState<Set<string>>(() => new Set());
  const leftSelectedRef = useRef(leftSelected);
  leftSelectedRef.current = leftSelected;
  const leftAnchorRef = useRef<{ docId: string; pageIndex: number } | null>(null);
  const activeLeftGroupRef = useRef<string | null>(
    initialDocId && pdfDocs.some((d) => d.doc_id === initialDocId)
      ? initialDocId
      : pdfDocs[0]?.doc_id ?? null
  );

  const [outputItems, setOutputItems] = useState<PickedPageItem[]>([]);
  const outputItemsRef = useRef(outputItems);
  outputItemsRef.current = outputItems;
  const [rightSelected, setRightSelected] = useState<Set<string>>(() => new Set());
  const rightSelectedRef = useRef(rightSelected);
  rightSelectedRef.current = rightSelected;
  const rightAnchorIdxRef = useRef<number | null>(null);
  const uidSeqRef = useRef(1);

  const [activeDrag, setActiveDrag] = useState<ActiveDragState | null>(null);
  const [dropTarget, setDropTarget] = useState<DropTargetState | null>(null);
  const [emptyDropActive, setEmptyDropActive] = useState(false);

  const [creating, setCreating] = useState(false);
  const creatingRef = useRef(false);
  creatingRef.current = creating;
  const [createError, setCreateError] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const confirmDiscardRef = useRef(false);
  confirmDiscardRef.current = confirmDiscard;

  const modalCardRef = useRef<HTMLDivElement | null>(null);
  const leftColRef = useRef<HTMLDivElement | null>(null);
  const rightColRef = useRef<HTMLDivElement | null>(null);
  const leftScrollRef = useRef<HTMLDivElement | null>(null);
  const rightScrollRef = useRef<HTMLDivElement | null>(null);
  const rightGridRef = useRef<HTMLDivElement | null>(null);
  const ghostRef = useRef<HTMLDivElement | null>(null);

  const activePaneRef = useRef<"left" | "right">("left");
  const hoveredPaneRef = useRef<"left" | "right" | null>(null);
  const suppressLeftClickRef = useRef(false);
  const suppressRightClickRef = useRef(false);
  const lastDragEndRef = useRef(0);
  const cancelActiveDragRef = useRef<(() => void) | null>(null);
  const rightCardElsRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const pendingScrollUidRef = useRef<string | null>(null);

  // Picked counts map for left badges
  const pickedCounts = useMemo(() => {
    const map = new Map<string, number>();
    for (const it of outputItems) {
      const k = makeSrcKey(it.docId, it.pageIndex);
      map.set(k, (map.get(k) ?? 0) + 1);
    }
    return map;
  }, [outputItems]);

  // First protected source name in picked-page order
  const firstProtectedSourceName = useMemo(() => {
    for (const it of outputItems) {
      if (isDocEncrypted(it.docId)) {
        return docById.get(it.docId)?.file_name ?? it.fileName;
      }
    }
    return null;
  }, [outputItems, isDocEncrypted, docById]);

  // ── Eviction-safe thumbnail pipeline backed by shared renderCache ─────────
  const [thumbUrls, setThumbUrls] = useState<Record<string, string>>({});
  const thumbUrlsRef = useRef<Record<string, string>>({});
  thumbUrlsRef.current = thumbUrls;

  const mountedRef = useRef(true);
  const leftVisibleByDocRef = useRef<Map<string, Set<string>>>(new Map());
  const rightVisibleKeyByUidRef = useRef<Map<string, string>>(new Map());
  const rightVisibleUidsByKeyRef = useRef<Map<string, Set<string>>>(new Map());
  const keyMetaRef = useRef<Map<string, { docId: string; rev: number; pageIdx: number }>>(new Map());
  const inflightKeysRef = useRef<Set<string>>(new Set());
  const errorRetriesRef = useRef<Map<string, number>>(new Map());
  const pendingAddRef = useRef<Record<string, string>>({});
  const pendingRemoveRef = useRef<Set<string>>(new Set());
  const flushTimerRef = useRef<number | null>(null);

  const markRightCardVisible = useCallback((uid: string, key: string) => {
    const prevKey = rightVisibleKeyByUidRef.current.get(uid);
    if (prevKey === key) return;
    if (prevKey !== undefined) {
      const prevSet = rightVisibleUidsByKeyRef.current.get(prevKey);
      if (prevSet) {
        prevSet.delete(uid);
        if (prevSet.size === 0) rightVisibleUidsByKeyRef.current.delete(prevKey);
      }
    }
    rightVisibleKeyByUidRef.current.set(uid, key);
    let set = rightVisibleUidsByKeyRef.current.get(key);
    if (!set) {
      set = new Set<string>();
      rightVisibleUidsByKeyRef.current.set(key, set);
    }
    set.add(uid);
  }, []);

  const unmarkRightCardVisible = useCallback((uid: string) => {
    const prevKey = rightVisibleKeyByUidRef.current.get(uid);
    if (prevKey === undefined) return;
    rightVisibleKeyByUidRef.current.delete(uid);
    const prevSet = rightVisibleUidsByKeyRef.current.get(prevKey);
    if (prevSet) {
      prevSet.delete(uid);
      if (prevSet.size === 0) rightVisibleUidsByKeyRef.current.delete(prevKey);
    }
  }, []);

  const clearRightCardVisibility = useCallback(() => {
    rightVisibleKeyByUidRef.current.clear();
    rightVisibleUidsByKeyRef.current.clear();
  }, []);

  const isThumbKeyVisible = useCallback((key: string): boolean => {
    const rightSet = rightVisibleUidsByKeyRef.current.get(key);
    if (rightSet && rightSet.size > 0) return true;
    for (const set of leftVisibleByDocRef.current.values()) {
      if (set.has(key)) return true;
    }
    return false;
  }, []);

  const scheduleThumbFlush = useCallback(() => {
    if (flushTimerRef.current !== null) return;
    flushTimerRef.current = window.setTimeout(() => {
      flushTimerRef.current = null;
      if (!mountedRef.current) return;
      const adds = pendingAddRef.current;
      const removes = pendingRemoveRef.current;
      const addKeys = Object.keys(adds);
      if (addKeys.length === 0 && removes.size === 0) return;
      pendingAddRef.current = {};
      pendingRemoveRef.current = new Set();
      setThumbUrls((prev) => {
        let changed = false;
        const next = { ...prev };
        for (const rk of removes) {
          if (rk in next) {
            delete next[rk];
            changed = true;
          }
        }
        for (const ak of addKeys) {
          if (next[ak] !== adds[ak]) {
            next[ak] = adds[ak];
            changed = true;
          }
        }
        return changed ? next : prev;
      });
    }, 24);
  }, []);

  const requestThumb = useCallback(
    (docId: string, rev: number, pageIdx: number) => {
      const key = makeThumbCacheKey(docId, rev, pageIdx, COMBINE_THUMB_WIDTH);
      keyMetaRef.current.set(key, { docId, rev, pageIdx });

      const cached = getCachedThumbUrl(docId, rev, pageIdx, COMBINE_THUMB_WIDTH);
      if (cached) {
        pendingRemoveRef.current.delete(key);
        if (thumbUrlsRef.current[key] !== cached) {
          pendingAddRef.current[key] = cached;
          scheduleThumbFlush();
        }
        return;
      }

      if (inflightKeysRef.current.has(key)) return;
      inflightKeysRef.current.add(key);

      void fetchCachedThumbUrl(
        docId,
        rev,
        pageIdx,
        COMBINE_THUMB_WIDTH,
        () => !mountedRef.current || !isThumbKeyVisible(key)
      )
        .then((url) => {
          inflightKeysRef.current.delete(key);
          if (!mountedRef.current) return;
          // Ensure this entry wasn't evicted immediately after resolving
          const stillLive = getCachedThumbUrl(docId, rev, pageIdx, COMBINE_THUMB_WIDTH);
          if (stillLive !== url) {
            if (isThumbKeyVisible(key)) {
              requestThumb(docId, rev, pageIdx);
            }
            return;
          }
          errorRetriesRef.current.delete(key);
          pendingRemoveRef.current.delete(key);
          pendingAddRef.current[key] = url;
          scheduleThumbFlush();
        })
        .catch(() => {
          inflightKeysRef.current.delete(key);
        });
    },
    [isThumbKeyVisible, scheduleThumbFlush]
  );

  // Subscribe to renderCache evictions so evicted URLs are cleared before revocation & refetched if visible
  useEffect(() => {
    mountedRef.current = true;
    const unsub = onThumbCacheEvict((evictedKey) => {
      if (!mountedRef.current) return;
      delete pendingAddRef.current[evictedKey];
      if (evictedKey in thumbUrlsRef.current) {
        pendingRemoveRef.current.add(evictedKey);
        scheduleThumbFlush();
      }
      if (isThumbKeyVisible(evictedKey)) {
        const meta = keyMetaRef.current.get(evictedKey);
        if (meta) {
          requestThumb(meta.docId, meta.rev, meta.pageIdx);
        }
      }
    });
    return () => {
      mountedRef.current = false;
      cancelActiveDragRef.current?.();
      unsub();
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
    };
  }, [isThumbKeyVisible, requestThumb, scheduleThumbFlush]);

  // Keep visible right-column thumbnails warm in the 160-entry LRU whenever left column scrolls
  const touchVisibleRightThumbs = useCallback(() => {
    for (const key of rightVisibleUidsByKeyRef.current.keys()) {
      const meta = keyMetaRef.current.get(key);
      if (meta) {
        const hit = getCachedThumbUrl(meta.docId, meta.rev, meta.pageIdx, COMBINE_THUMB_WIDTH);
        if (!hit) {
          requestThumb(meta.docId, meta.rev, meta.pageIdx);
        }
      }
    }
  }, [requestThumb]);

  const handleVisibleLeftPagesChange = useCallback(
    (docId: string, revision: number, pages: number[]) => {
      const nextSet = new Set<string>();
      for (const pIdx of pages) {
        const key = makeThumbCacheKey(docId, revision, pIdx, COMBINE_THUMB_WIDTH);
        nextSet.add(key);
        keyMetaRef.current.set(key, { docId, rev: revision, pageIdx: pIdx });
      }
      if (nextSet.size === 0) {
        leftVisibleByDocRef.current.delete(docId);
      } else {
        leftVisibleByDocRef.current.set(docId, nextSet);
        for (const pIdx of pages) {
          requestThumb(docId, revision, pIdx);
        }
        touchVisibleRightThumbs();
      }
    },
    [requestThumb, touchVisibleRightThumbs]
  );

  const handleThumbImgError = useCallback(
    (docId: string, revision: number, pageIdx: number) => {
      const key = makeThumbCacheKey(docId, revision, pageIdx, COMBINE_THUMB_WIDTH);
      delete pendingAddRef.current[key];
      pendingRemoveRef.current.add(key);
      scheduleThumbFlush();
      const retries = errorRetriesRef.current.get(key) ?? 0;
      if (retries < 2 && isThumbKeyVisible(key)) {
        errorRetriesRef.current.set(key, retries + 1);
        requestThumb(docId, revision, pageIdx);
      }
    },
    [isThumbKeyVisible, requestThumb, scheduleThumbFlush]
  );

  // Right-column IntersectionObserver for visible picked cards (tracked per card uid so duplicate pages stay live)
  const rightIoRef = useRef<IntersectionObserver | null>(null);
  useEffect(() => {
    const rootEl = rightScrollRef.current;
    if (typeof IntersectionObserver === "undefined" || !rootEl) return;
    const io = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          const el = entry.target as HTMLElement;
          const uid = el.dataset.orgUid;
          const key = el.dataset.thumbKey;
          if (!uid || !key) continue;
          if (entry.isIntersecting) {
            markRightCardVisible(uid, key);
            const meta = keyMetaRef.current.get(key);
            if (meta) {
              requestThumb(meta.docId, meta.rev, meta.pageIdx);
            }
          } else {
            unmarkRightCardVisible(uid);
          }
        }
      },
      { root: rootEl, rootMargin: "260px 0px", threshold: 0.01 }
    );
    rightIoRef.current = io;
    for (const el of rightCardElsRef.current.values()) {
      io.observe(el);
    }
    return () => {
      io.disconnect();
      rightIoRef.current = null;
      clearRightCardVisibility();
    };
  }, [clearRightCardVisibility, markRightCardVisible, requestThumb, unmarkRightCardVisible]);

  const registerRightCardEl = useCallback(
    (uid: string, docId: string, rev: number, pageIdx: number, el: HTMLDivElement | null) => {
      const prev = rightCardElsRef.current.get(uid);
      if (prev && prev !== el) {
        rightIoRef.current?.unobserve(prev);
        rightCardElsRef.current.delete(uid);
      }
      if (el) {
        const key = makeThumbCacheKey(docId, rev, pageIdx, COMBINE_THUMB_WIDTH);
        keyMetaRef.current.set(key, { docId, rev, pageIdx });
        if (rightVisibleKeyByUidRef.current.has(uid)) {
          markRightCardVisible(uid, key);
        }
        rightCardElsRef.current.set(uid, el);
        rightIoRef.current?.observe(el);
      } else {
        unmarkRightCardVisible(uid);
      }
    },
    [markRightCardVisible, unmarkRightCardVisible]
  );

  // Throttled scroll listener on leftScrollRef to drive virtualized group grids
  const scrollRafRef = useRef<number | null>(null);
  const handleLeftScroll = useCallback(() => {
    if (scrollRafRef.current !== null) return;
    scrollRafRef.current = window.requestAnimationFrame(() => {
      scrollRafRef.current = null;
      setScrollTick((v) => v + 1);
    });
  }, []);
  useEffect(() => {
    return () => {
      if (scrollRafRef.current !== null) {
        window.cancelAnimationFrame(scrollRafRef.current);
        scrollRafRef.current = null;
      }
    };
  }, []);

  // Scroll last-inserted right card into view after state commit
  useEffect(() => {
    const uid = pendingScrollUidRef.current;
    if (!uid) return;
    pendingScrollUidRef.current = null;
    window.requestAnimationFrame(() => {
      rightCardElsRef.current.get(uid)?.scrollIntoView({
        block: "nearest",
        inline: "nearest",
      });
    });
  }, [outputItems]);

  // Helper: collect selected left pages ordered by tab/group order then page order
  const collectSelectedLeftOrdered = useCallback((selSet: Set<string>): SourcePickRef[] => {
    const ordered: SourcePickRef[] = [];
    for (const d of pdfDocsRef.current) {
      for (let p = 0; p < d.page_count; p++) {
        if (selSet.has(makeSrcKey(d.doc_id, p))) {
          ordered.push({ docId: d.doc_id, pageIndex: p });
        }
      }
    }
    return ordered;
  }, []);

  // Core insertion helper (explicit index for drop, or after last selected right item / end)
  const insertPagesIntoOutput = useCallback(
    (picks: SourcePickRef[], explicitInsertAt?: number) => {
      if (picks.length === 0 || creatingRef.current) return;
      setCreateError(null);

      const newItems: PickedPageItem[] = [];
      for (const pk of picks) {
        const d = docByIdRef.current.get(pk.docId);
        if (!d || pk.pageIndex < 0 || pk.pageIndex >= d.page_count) continue;
        const uid = `comb-${uidSeqRef.current++}`;
        newItems.push({
          uid,
          docId: d.doc_id,
          pageIndex: pk.pageIndex,
          rotateDelta: 0,
          fileName: d.file_name,
          colorIndex: getDocColorIndex(d.doc_id),
        });
        const tKey = makeThumbCacheKey(d.doc_id, d.revision, pk.pageIndex, COMBINE_THUMB_WIDTH);
        markRightCardVisible(uid, tKey);
        requestThumb(d.doc_id, d.revision, pk.pageIndex);
      }
      if (newItems.length === 0) return;

      const curList = outputItemsRef.current;
      let insertAt: number;
      if (explicitInsertAt !== undefined) {
        insertAt = Math.max(0, Math.min(curList.length, explicitInsertAt));
      } else {
        const curRightSel = rightSelectedRef.current;
        let lastSelIdx = -1;
        for (let i = 0; i < curList.length; i++) {
          if (curRightSel.has(curList[i].uid)) lastSelIdx = i;
        }
        insertAt = lastSelIdx >= 0 ? lastSelIdx + 1 : curList.length;
      }

      const nextList = [
        ...curList.slice(0, insertAt),
        ...newItems,
        ...curList.slice(insertAt),
      ];
      const nextRightSel = new Set(newItems.map((it) => it.uid));
      outputItemsRef.current = nextList;
      rightSelectedRef.current = nextRightSel;
      leftSelectedRef.current = new Set();
      setOutputItems(nextList);
      setRightSelected(nextRightSel);
      rightAnchorIdxRef.current = insertAt + newItems.length - 1;
      setLeftSelected(new Set());
      pendingScrollUidRef.current = newItems[newItems.length - 1].uid;
    },
    [getDocColorIndex, markRightCardVisible, requestThumb]
  );

  // ── Left column handlers ──────────────────────────────────────────────────
  const toggleGroup = useCallback((docId: string) => {
    activePaneRef.current = "left";
    activeLeftGroupRef.current = docId;
    setExpandedDocIds((prev) => {
      const next = new Set(prev);
      if (next.has(docId)) next.delete(docId);
      else next.add(docId);
      return next;
    });
    setLayoutVersion((v) => v + 1);
  }, []);

  const handleAddWholeFile = useCallback(
    (e: React.MouseEvent, doc: DocInfo) => {
      e.stopPropagation();
      if (creatingRef.current) return;
      const picks: SourcePickRef[] = [];
      for (let i = 0; i < doc.page_count; i++) {
        picks.push({ docId: doc.doc_id, pageIndex: i });
      }
      insertPagesIntoOutput(picks);
    },
    [insertPagesIntoOutput]
  );

  const handleAddSelectedLeft = useCallback(() => {
    if (creatingRef.current) return;
    const ordered = collectSelectedLeftOrdered(leftSelectedRef.current);
    insertPagesIntoOutput(ordered);
  }, [collectSelectedLeftOrdered, insertPagesIntoOutput]);

  const handleSourceCardClick = useCallback(
    (e: React.MouseEvent, docId: string, pageIndex: number) => {
      e.stopPropagation();
      activePaneRef.current = "left";
      activeLeftGroupRef.current = docId;
      if (suppressLeftClickRef.current) {
        suppressLeftClickRef.current = false;
        return;
      }
      const key = makeSrcKey(docId, pageIndex);
      if (e.shiftKey && leftAnchorRef.current && leftAnchorRef.current.docId === docId) {
        const lo = Math.min(leftAnchorRef.current.pageIndex, pageIndex);
        const hi = Math.max(leftAnchorRef.current.pageIndex, pageIndex);
        const rangeKeys: string[] = [];
        for (let p = lo; p <= hi; p++) rangeKeys.push(makeSrcKey(docId, p));
        if (e.ctrlKey || e.metaKey) {
          setLeftSelected((prev) => {
            const next = new Set(prev);
            for (const rk of rangeKeys) next.add(rk);
            return next;
          });
        } else {
          setLeftSelected(new Set(rangeKeys));
        }
        return;
      }
      if (e.ctrlKey || e.metaKey) {
        setLeftSelected((prev) => {
          const next = new Set(prev);
          if (next.has(key)) next.delete(key);
          else next.add(key);
          return next;
        });
        leftAnchorRef.current = { docId, pageIndex };
        return;
      }
      setLeftSelected(new Set([key]));
      leftAnchorRef.current = { docId, pageIndex };
    },
    []
  );

  const handleSourceDoubleClick = useCallback(
    (e: React.MouseEvent, docId: string, pageIndex: number) => {
      e.preventDefault();
      e.stopPropagation();
      if (creatingRef.current || Date.now() - lastDragEndRef.current < 200) return;
      insertPagesIntoOutput([{ docId, pageIndex }]);
    },
    [insertPagesIntoOutput]
  );

  const handleSourcePlusClick = useCallback(
    (e: React.MouseEvent, docId: string, pageIndex: number) => {
      e.stopPropagation();
      if (creatingRef.current) return;
      insertPagesIntoOutput([{ docId, pageIndex }]);
    },
    [insertPagesIntoOutput]
  );

  // Pointer drag from left -> right column
  const handleSourcePointerDown = useCallback(
    (e: React.PointerEvent, docId: string, pageIndex: number) => {
      if (e.button !== 0 || creatingRef.current) return;
      if ((e.target as HTMLElement | null)?.closest("button")) return;

      activePaneRef.current = "left";
      activeLeftGroupRef.current = docId;

      const startX = e.clientX;
      const startY = e.clientY;
      const pointerId = e.pointerId;
      let started = false;
      let finished = false;
      let pointerX = startX;
      let pointerY = startY;
      let rafId: number | null = null;
      let inRightZone = false;
      let lastHover: DropTargetState | null = null;
      let draggedPicks: SourcePickRef[] = [];

      const updateRightHover = (cx: number, cy: number) => {
        const rightEl = rightScrollRef.current;
        if (!rightEl) {
          inRightZone = false;
          if (lastHover !== null) {
            lastHover = null;
            setDropTarget(null);
          }
          setEmptyDropActive(false);
          return;
        }
        const rr = rightEl.getBoundingClientRect();
        inRightZone = cx >= rr.left && cx <= rr.right && cy >= rr.top && cy <= rr.bottom;
        if (!inRightZone) {
          if (lastHover !== null) {
            lastHover = null;
            setDropTarget(null);
          }
          setEmptyDropActive(false);
          return;
        }
        if (outputItemsRef.current.length === 0) {
          if (lastHover !== null) {
            lastHover = null;
            setDropTarget(null);
          }
          setEmptyDropActive(true);
        } else {
          setEmptyDropActive(false);
          const hit = computeGridDropHit(rightGridRef.current, cx, cy);
          if (
            (hit?.idx ?? null) !== (lastHover?.idx ?? null) ||
            (hit?.edge ?? null) !== (lastHover?.edge ?? null)
          ) {
            lastHover = hit;
            setDropTarget(hit);
          }
        }
      };

      const tickAutoScroll = () => {
        if (!started || finished) {
          rafId = null;
          return;
        }
        if (inRightZone && stepAutoScroll(rightScrollRef.current, pointerY, 56, 14)) {
          updateRightHover(pointerX, pointerY);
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
        cancelActiveDragRef.current = null;
        if (started) {
          lastDragEndRef.current = Date.now();
          window.setTimeout(() => {
            suppressLeftClickRef.current = false;
          }, 0);
        }
        if (commit && started && inRightZone && draggedPicks.length > 0) {
          const insertAt =
            outputItemsRef.current.length === 0
              ? 0
              : lastHover
                ? lastHover.edge === "after"
                  ? lastHover.idx + 1
                  : lastHover.idx
                : outputItemsRef.current.length;
          insertPagesIntoOutput(draggedPicks, insertAt);
        }
        setActiveDrag(null);
        setDropTarget(null);
        setEmptyDropActive(false);
      };

      const onMove = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        pointerX = ev.clientX;
        pointerY = ev.clientY;
        if (!started) {
          if (Math.hypot(pointerX - startX, pointerY - startY) < DRAG_THRESHOLD_PX) return;
          started = true;
          suppressLeftClickRef.current = true;
          document.body.style.userSelect = "none";
          cancelActiveDragRef.current = () => cleanup(false);

          const selfKey = makeSrcKey(docId, pageIndex);
          const curSel = leftSelectedRef.current;
          draggedPicks =
            curSel.has(selfKey) && curSel.size > 1
              ? collectSelectedLeftOrdered(curSel)
              : [{ docId, pageIndex }];

          const primaryDoc = docByIdRef.current.get(docId);
          const primaryThumb = primaryDoc
            ? thumbUrlsRef.current[
                makeThumbCacheKey(primaryDoc.doc_id, primaryDoc.revision, pageIndex, COMBINE_THUMB_WIDTH)
              ]
            : undefined;
          setActiveDrag({
            kind: "from-left",
            primaryLabel: primaryDoc ? `${primaryDoc.file_name} · ${pageIndex + 1}` : `${pageIndex + 1}`,
            primaryThumb,
            count: draggedPicks.length,
            initX: pointerX,
            initY: pointerY,
          });
          rafId = window.requestAnimationFrame(tickAutoScroll);
        }

        if (ghostRef.current) {
          ghostRef.current.style.transform = `translate3d(${pointerX + 14}px, ${pointerY + 14}px, 0)`;
        }
        updateRightHover(pointerX, pointerY);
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
    [collectSelectedLeftOrdered, insertPagesIntoOutput]
  );

  // ── Right column handlers ─────────────────────────────────────────────────
  const handleRightCardClick = useCallback((e: React.MouseEvent, uid: string, idx: number) => {
    e.stopPropagation();
    activePaneRef.current = "right";
    if (suppressRightClickRef.current) {
      suppressRightClickRef.current = false;
      return;
    }
    if (e.shiftKey && rightAnchorIdxRef.current !== null) {
      const lo = Math.min(rightAnchorIdxRef.current, idx);
      const hi = Math.max(rightAnchorIdxRef.current, idx);
      const rangeUids = outputItemsRef.current.slice(lo, hi + 1).map((it) => it.uid);
      if (e.ctrlKey || e.metaKey) {
        setRightSelected((prev) => {
          const next = new Set(prev);
          for (const u of rangeUids) next.add(u);
          return next;
        });
      } else {
        setRightSelected(new Set(rangeUids));
      }
      return;
    }
    if (e.ctrlKey || e.metaKey) {
      setRightSelected((prev) => {
        const next = new Set(prev);
        if (next.has(uid)) next.delete(uid);
        else next.add(uid);
        return next;
      });
      rightAnchorIdxRef.current = idx;
      return;
    }
    setRightSelected(new Set([uid]));
    rightAnchorIdxRef.current = idx;
  }, []);

  const handleRightPointerDown = useCallback((e: React.PointerEvent, uid: string) => {
    if (e.button !== 0 || creatingRef.current) return;
    if ((e.target as HTMLElement | null)?.closest("button")) return;

    activePaneRef.current = "right";

    const startX = e.clientX;
    const startY = e.clientY;
    const pointerId = e.pointerId;
    let started = false;
    let finished = false;
    let pointerX = startX;
    let pointerY = startY;
    let rafId: number | null = null;
    let lastHover: DropTargetState | null = null;

    const curSel = rightSelectedRef.current;
    const draggedUids = curSel.has(uid) && curSel.size > 1 ? new Set(curSel) : new Set([uid]);

    const updateHover = (cx: number, cy: number) => {
      const hit = computeGridDropHit(rightGridRef.current, cx, cy);
      if (
        (hit?.idx ?? null) !== (lastHover?.idx ?? null) ||
        (hit?.edge ?? null) !== (lastHover?.edge ?? null)
      ) {
        lastHover = hit;
        setDropTarget(hit);
      }
    };

    const tickAutoScroll = () => {
      if (!started || finished) {
        rafId = null;
        return;
      }
      if (stepAutoScroll(rightScrollRef.current, pointerY, 56, 14)) {
        updateHover(pointerX, pointerY);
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
      cancelActiveDragRef.current = null;
      if (started) {
        lastDragEndRef.current = Date.now();
        window.setTimeout(() => {
          suppressRightClickRef.current = false;
        }, 0);
      }
      if (commit && started && lastHover) {
        const target = lastHover;
        setOutputItems((prev) => reorderItemsByUid(prev, draggedUids, target.idx, target.edge));
      }
      setActiveDrag(null);
      setDropTarget(null);
    };

    const onMove = (ev: PointerEvent) => {
      if (ev.pointerId !== pointerId) return;
      pointerX = ev.clientX;
      pointerY = ev.clientY;
      if (!started) {
        if (Math.hypot(pointerX - startX, pointerY - startY) < DRAG_THRESHOLD_PX) return;
        started = true;
        suppressRightClickRef.current = true;
        document.body.style.userSelect = "none";
        cancelActiveDragRef.current = () => cleanup(false);

        const primaryItem = outputItemsRef.current.find((it) => it.uid === uid);
        const primaryDoc = primaryItem ? docByIdRef.current.get(primaryItem.docId) : undefined;
        const primaryThumb =
          primaryItem && primaryDoc
            ? thumbUrlsRef.current[
                makeThumbCacheKey(
                  primaryDoc.doc_id,
                  primaryDoc.revision,
                  primaryItem.pageIndex,
                  COMBINE_THUMB_WIDTH
                )
              ]
            : undefined;
        setActiveDrag({
          kind: "reorder-right",
          draggedRightUids: draggedUids,
          primaryLabel: primaryItem
            ? `${primaryItem.fileName} · ${primaryItem.pageIndex + 1}`
            : "",
          primaryThumb,
          count: draggedUids.size,
          initX: pointerX,
          initY: pointerY,
        });
        rafId = window.requestAnimationFrame(tickAutoScroll);
      }

      if (ghostRef.current) {
        ghostRef.current.style.transform = `translate3d(${pointerX + 14}px, ${pointerY + 14}px, 0)`;
      }
      updateHover(pointerX, pointerY);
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
  }, []);

  const rotateRightSelected = useCallback((delta: number) => {
    if (creatingRef.current || rightSelectedRef.current.size === 0) return;
    const sel = rightSelectedRef.current;
    const next = outputItemsRef.current.map((it) =>
      sel.has(it.uid) ? { ...it, rotateDelta: (it.rotateDelta + delta + 4) % 4 } : it
    );
    outputItemsRef.current = next;
    setOutputItems(next);
  }, []);

  const removeRightSelected = useCallback(() => {
    if (creatingRef.current || rightSelectedRef.current.size === 0) return;
    const sel = rightSelectedRef.current;
    const next = outputItemsRef.current.filter((it) => !sel.has(it.uid));
    outputItemsRef.current = next;
    rightSelectedRef.current = new Set();
    setOutputItems(next);
    setRightSelected(new Set());
    rightAnchorIdxRef.current = null;
  }, []);

  const requestClose = useCallback(() => {
    if (creatingRef.current) return;
    if (outputItemsRef.current.length >= 2) {
      setConfirmDiscard(true);
      return;
    }
    onClose();
  }, [onClose]);

  // Move focus into Combine dialog on mount / when password prompt closes so background editors don't receive keys
  useEffect(() => {
    if (passwordPromptOpen) return;
    const card = modalCardRef.current;
    if (card && !card.contains(document.activeElement)) {
      card.focus({ preventScroll: true });
    }
  }, [passwordPromptOpen]);

  // Prune picked pages, selections, and anchors if any source tab disappears while Combine modal is open
  useEffect(() => {
    const validDocMap = new Map<string, DocInfo>();
    for (const d of pdfDocs) validDocMap.set(d.doc_id, d);

    for (const seenId of Array.from(seenDocIdsRef.current)) {
      if (!validDocMap.has(seenId)) {
        seenDocIdsRef.current.delete(seenId);
      }
    }

    const curOutput = outputItemsRef.current;
    const filteredOutput = curOutput.filter((it) => {
      const d = validDocMap.get(it.docId);
      return Boolean(d && it.pageIndex >= 0 && it.pageIndex < d.page_count);
    });
    if (filteredOutput.length !== curOutput.length) {
      const keptUids = new Set(filteredOutput.map((it) => it.uid));
      outputItemsRef.current = filteredOutput;
      setOutputItems(filteredOutput);

      const curRightSel = rightSelectedRef.current;
      let rightSelChanged = false;
      const nextRightSel = new Set<string>();
      for (const uid of curRightSel) {
        if (keptUids.has(uid)) nextRightSel.add(uid);
        else rightSelChanged = true;
      }
      if (rightSelChanged) {
        rightSelectedRef.current = nextRightSel;
        setRightSelected(nextRightSel);
      }
      rightAnchorIdxRef.current = null;
      setCreateError(null);
    }

    const curLeftSel = leftSelectedRef.current;
    if (curLeftSel.size > 0) {
      let leftSelChanged = false;
      const nextLeftSel = new Set<string>();
      for (const sKey of curLeftSel) {
        const sep = sKey.indexOf("\u0000");
        const docId = sep >= 0 ? sKey.slice(0, sep) : sKey;
        const pageIdx = sep >= 0 ? Number(sKey.slice(sep + 1)) : -1;
        const d = validDocMap.get(docId);
        if (d && pageIdx >= 0 && pageIdx < d.page_count) {
          nextLeftSel.add(sKey);
        } else {
          leftSelChanged = true;
        }
      }
      if (leftSelChanged) {
        leftSelectedRef.current = nextLeftSel;
        setLeftSelected(nextLeftSel);
      }
    }

    if (leftAnchorRef.current) {
      const d = validDocMap.get(leftAnchorRef.current.docId);
      if (!d || leftAnchorRef.current.pageIndex >= d.page_count) {
        leftAnchorRef.current = null;
      }
    }
    if (activeLeftGroupRef.current && !validDocMap.has(activeLeftGroupRef.current)) {
      activeLeftGroupRef.current = pdfDocs[0]?.doc_id ?? null;
    }

    setExpandedDocIds((prev) => {
      let changed = false;
      const next = new Set<string>();
      for (const id of prev) {
        if (validDocMap.has(id)) next.add(id);
        else changed = true;
      }
      return changed ? next : prev;
    });
    for (const docId of Array.from(leftVisibleByDocRef.current.keys())) {
      if (!validDocMap.has(docId)) {
        leftVisibleByDocRef.current.delete(docId);
      }
    }
  }, [pdfDocs]);

  // Global capture-phase keyboard shortcuts (Escape, Delete, Ctrl+A) and app-shortcut isolation
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (passwordPromptOpen) return;

      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        if (cancelActiveDragRef.current) {
          cancelActiveDragRef.current();
          return;
        }
        if (confirmDiscardRef.current) {
          setConfirmDiscard(false);
          return;
        }
        requestClose();
        return;
      }

      const isBareMod =
        e.key === "Control" || e.key === "Meta" || e.key === "Alt" || e.key === "Shift";
      const isModShortcut =
        !isBareMod && (e.ctrlKey || e.metaKey || e.altKey) && !(e.altKey && e.key === "F4");
      const isFuncKey = /^F\d{1,2}$/.test(e.key);

      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "a") {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        if (confirmDiscardRef.current || creatingRef.current) return;
        const activeEl = document.activeElement as HTMLElement | null;
        let pane: "left" | "right" = hoveredPaneRef.current ?? activePaneRef.current;
        if (activeEl && rightColRef.current?.contains(activeEl)) {
          pane = "right";
        } else if (activeEl && leftColRef.current?.contains(activeEl)) {
          pane = "left";
        }

        if (pane === "right") {
          setRightSelected(new Set(outputItemsRef.current.map((it) => it.uid)));
        } else {
          const docs = pdfDocsRef.current;
          const groupEl = activeEl?.closest<HTMLElement>("[data-doc-id]");
          const focusedDocId = groupEl?.dataset.docId ?? null;
          const targetDocId =
            (focusedDocId && docs.some((d) => d.doc_id === focusedDocId) ? focusedDocId : null) ??
            (activeLeftGroupRef.current && docs.some((d) => d.doc_id === activeLeftGroupRef.current)
              ? activeLeftGroupRef.current
              : null) ??
            docs.find((d) => expandedDocIds.has(d.doc_id))?.doc_id ??
            docs[0]?.doc_id ??
            null;
          const targetDoc = targetDocId ? docByIdRef.current.get(targetDocId) : undefined;
          if (targetDoc) {
            const keys: string[] = [];
            for (let p = 0; p < targetDoc.page_count; p++) {
              keys.push(makeSrcKey(targetDoc.doc_id, p));
            }
            setLeftSelected(new Set(keys));
          }
        }
        return;
      }

      if (isModShortcut || isFuncKey) {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        return;
      }

      if (confirmDiscardRef.current || creatingRef.current) return;

      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.isContentEditable)
      ) {
        return;
      }

      if (e.key === "Delete" || e.key === "Backspace") {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
        if (rightSelectedRef.current.size > 0) {
          removeRightSelected();
        }
        return;
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [passwordPromptOpen, expandedDocIds, removeRightSelected, requestClose]);

  const handleCreate = useCallback(async () => {
    if (creatingRef.current || outputItemsRef.current.length === 0) return;
    setCreating(true);
    setCreateError(null);
    const payload: CombinePage[] = outputItemsRef.current.map((it) => ({
      doc_id: it.docId,
      page_index: it.pageIndex,
      rotate_delta: it.rotateDelta,
    }));
    const outFileName = formatLocalCombineFileName(lang);
    try {
      const created = await pdfApi.combinePagesToDoc(payload, outFileName);
      onCreated(created, t.toastCombinedTab(created.page_count));
      onClose();
    } catch (err) {
      const msg = t.errCombine(String(err));
      setCreateError(msg);
      onNotify(msg);
      setCreating(false);
    }
  }, [lang, onClose, onCreated, onNotify, t]);

  return (
    <div className="modal-backdrop" data-tool="combine-backdrop">
      <div
        ref={modalCardRef}
        tabIndex={-1}
        className="modal-card scanclean-card combine-card"
        data-tool="combine-modal"
        role="dialog"
        aria-modal="true"
        aria-label={t.combinePagesBtn}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-head">
          <span>{t.combinePagesBtn}</span>
          <button
            type="button"
            className="org-icon-btn"
            data-tool="combine-close"
            aria-label={t.close}
            disabled={creating}
            onClick={requestClose}
          >
            <X size={16} />
          </button>
        </div>

        <div className="combine-columns">
          {/* LEFT COLUMN: Open PDF Tabs (40%) */}
          <div
            ref={leftColRef}
            className="combine-left-col"
            data-tool="combine-left-col"
            onPointerEnter={() => {
              hoveredPaneRef.current = "left";
            }}
            onPointerDown={() => {
              activePaneRef.current = "left";
            }}
          >
            <div className="combine-col-head">
              <span className="combine-col-title">{t.combineOpenTabs}</span>
              {leftSelected.size > 0 && (
                <button
                  type="button"
                  className="primary-btn combine-add-sel-btn"
                  data-tool="combine-add-selected"
                  disabled={creating}
                  onClick={handleAddSelectedLeft}
                >
                  {t.combineAddSelected(leftSelected.size)}
                </button>
              )}
            </div>

            <div
              ref={leftScrollRef}
              className="combine-left-scroll"
              data-tool="combine-left-scroll"
              onScroll={handleLeftScroll}
              onClick={(e) => {
                if (e.target === leftScrollRef.current) {
                  setLeftSelected(new Set());
                }
              }}
            >
              {pdfDocs.length === 0 ? (
                <div className="combine-left-empty" data-tool="combine-left-empty">
                  <p>{t.combineLeftEmpty}</p>
                  <button
                    type="button"
                    className="secondary-btn combine-open-btn"
                    data-tool="combine-open-files"
                    disabled={creating}
                    onClick={() => void onOpenMoreFiles()}
                  >
                    <FolderOpen size={15} />
                    <span>{t.combineOpenFile}</span>
                  </button>
                </div>
              ) : (
                pdfDocs.map((doc) => {
                  const isExpanded = expandedDocIds.has(doc.doc_id);
                  const colorVar = SRC_COLOR_VARS[getDocColorIndex(doc.doc_id)];
                  return (
                    <div
                      key={doc.doc_id}
                      className={`combine-group${isExpanded ? " expanded" : ""}`}
                      data-tool="combine-group"
                      data-doc-id={doc.doc_id}
                    >
                      <div
                        ref={(el) => {
                          if (el) groupHeaderElsRef.current.set(doc.doc_id, el);
                          else groupHeaderElsRef.current.delete(doc.doc_id);
                        }}
                        className="combine-group-head"
                      >
                        <button
                          type="button"
                          className="combine-group-toggle"
                          data-tool="combine-group-toggle"
                          aria-expanded={isExpanded}
                          disabled={creating}
                          onClick={() => toggleGroup(doc.doc_id)}
                        >
                          {isExpanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
                          <span
                            className="combine-src-dot"
                            style={{ backgroundColor: colorVar }}
                            aria-hidden="true"
                          />
                          <span className="combine-group-name" title={doc.file_name}>
                            {doc.file_name}
                          </span>
                          <span className="combine-group-count">
                            {t.combinePageCount(doc.page_count)}
                          </span>
                        </button>
                        <button
                          type="button"
                          className="combine-whole-btn"
                          data-tool="combine-add-whole"
                          disabled={creating || doc.page_count === 0}
                          onClick={(e) => handleAddWholeFile(e, doc)}
                        >
                          {t.combineAddWholeFile}
                        </button>
                      </div>

                      {isExpanded && (
                        <div className="combine-group-body">
                          <VirtualSourceGroupGrid
                            doc={doc}
                            scrollContainerRef={leftScrollRef}
                            scrollTick={scrollTick}
                            layoutVersion={layoutVersion}
                            thumbUrls={thumbUrls}
                            leftSelected={leftSelected}
                            pickedCounts={pickedCounts}
                            addThisPageLabel={t.combineAddThisPage}
                            disabled={creating}
                            onVisiblePagesChange={handleVisibleLeftPagesChange}
                            onSelectClick={handleSourceCardClick}
                            onDoubleClickAdd={handleSourceDoubleClick}
                            onPlusClick={handleSourcePlusClick}
                            onPointerDownCard={handleSourcePointerDown}
                            onImgError={handleThumbImgError}
                          />
                        </div>
                      )}
                    </div>
                  );
                })
              )}
            </div>

            {pdfDocs.length > 0 && (
              <div className="combine-left-foot">
                <button
                  type="button"
                  className="secondary-btn combine-open-btn"
                  data-tool="combine-open-files"
                  disabled={creating}
                  onClick={() => void onOpenMoreFiles()}
                >
                  <FolderOpen size={14} />
                  <span>{t.combineOpenMoreFiles}</span>
                </button>
              </div>
            )}
          </div>

          {/* RIGHT COLUMN: New File Grid (60%) */}
          <div
            ref={rightColRef}
            className="combine-right-col"
            data-tool="combine-right-col"
            onPointerEnter={() => {
              hoveredPaneRef.current = "right";
            }}
            onPointerDown={() => {
              activePaneRef.current = "right";
            }}
          >
            <div className="combine-col-head">
              <span className="combine-col-title" data-tool="combine-right-title">
                {t.combineNewFileTitle(outputItems.length)}
              </span>
            </div>

            <div className="org-toolbar combine-right-toolbar">
              <button
                type="button"
                className="org-icon-btn"
                data-tool="combine-rotate-left"
                data-tip={t.rotateLeft90}
                aria-label={t.rotateLeft90}
                disabled={creating || rightSelected.size === 0}
                onClick={() => rotateRightSelected(-1)}
              >
                <RotateCcw size={17} />
              </button>
              <button
                type="button"
                className="org-icon-btn"
                data-tool="combine-rotate-right"
                data-tip={t.rotateRight90}
                aria-label={t.rotateRight90}
                disabled={creating || rightSelected.size === 0}
                onClick={() => rotateRightSelected(1)}
              >
                <RotateCw size={17} />
              </button>

              <span className="org-tool-sep" aria-hidden="true" />

              <button
                type="button"
                className="org-icon-btn danger"
                data-tool="combine-remove"
                data-tip={t.combineRemoveBtn}
                aria-label={t.combineRemoveBtn}
                disabled={creating || rightSelected.size === 0}
                onClick={removeRightSelected}
              >
                <Trash2 size={17} />
              </button>

              {rightSelected.size > 0 && (
                <span className="org-selected-pill" data-tool="combine-right-selected-count">
                  {t.orgSelectedCount(rightSelected.size)}
                </span>
              )}
            </div>

            <div
              ref={rightScrollRef}
              className="combine-right-scroll"
              data-tool="combine-right-zone"
              onClick={(e) => {
                if (e.target === rightScrollRef.current || e.target === rightGridRef.current) {
                  setRightSelected(new Set());
                }
              }}
            >
              {outputItems.length === 0 ? (
                <div
                  className={`combine-right-empty${emptyDropActive ? " drop-active" : ""}`}
                  data-tool="combine-right-empty"
                >
                  <span>{t.combineRightEmpty}</span>
                </div>
              ) : (
                <div
                  ref={rightGridRef}
                  className={`org-grid combine-out-grid${activeDrag ? " is-dragging" : ""}`}
                >
                  {outputItems.map((it, idx) => {
                    const srcDoc = docById.get(it.docId);
                    const rev = srcDoc?.revision ?? 1;
                    const tKey = makeThumbCacheKey(it.docId, rev, it.pageIndex, COMBINE_THUMB_WIDTH);
                    const colorVar = SRC_COLOR_VARS[it.colorIndex % SRC_COLOR_VARS.length];
                    return (
                      <RightPickedCard
                        key={it.uid}
                        item={it}
                        idx={idx}
                        rev={rev}
                        tKey={tKey}
                        thumbUrl={thumbUrls[tKey]}
                        colorVar={colorVar}
                        isSelected={rightSelected.has(it.uid)}
                        isDragging={
                          activeDrag?.kind === "reorder-right" &&
                          Boolean(activeDrag.draggedRightUids?.has(it.uid))
                        }
                        dropEdge={dropTarget && dropTarget.idx === idx ? dropTarget.edge : null}
                        registerCardEl={registerRightCardEl}
                        onPointerDown={handleRightPointerDown}
                        onClick={handleRightCardClick}
                        onImgError={handleThumbImgError}
                      />
                    );
                  })}
                </div>
              )}
            </div>
          </div>
        </div>

        <div className="modal-foot combine-foot">
          <div className="combine-foot-left">
            <span className="org-footer-hint">{t.combineFootHint}</span>
            {firstProtectedSourceName && (
              <span className="combine-pw-notice" data-tool="combine-password-notice">
                <Lock size={12} />
                <span>{t.combinePasswordNotice(firstProtectedSourceName)}</span>
              </span>
            )}
            {createError && (
              <span className="combine-error-line" data-tool="combine-error">
                {createError}
              </span>
            )}
          </div>
          <div className="combine-foot-btns">
            <button
              type="button"
              className="secondary-btn"
              data-tool="combine-cancel"
              disabled={creating}
              onClick={requestClose}
            >
              {t.cancel}
            </button>
            <button
              type="button"
              className="primary-btn"
              data-tool="combine-create"
              disabled={creating || outputItems.length === 0}
              onClick={() => void handleCreate()}
            >
              {creating ? t.combineCreating : t.combineCreateBtn(outputItems.length)}
            </button>
          </div>
        </div>
      </div>

      {activeDrag && (
        <PageDragGhost
          ref={ghostRef}
          primaryLabel={activeDrag.primaryLabel}
          primaryThumb={activeDrag.primaryThumb}
          count={activeDrag.count}
          initX={activeDrag.initX}
          initY={activeDrag.initY}
          multiCaption={t.organizeMovingPages(activeDrag.count)}
        />
      )}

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
            data-tool="combine-discard-confirm"
            role="alertdialog"
            aria-modal="true"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="choice-main">
              <span className="choice-icon" aria-hidden="true">
                <AlertTriangle size={20} />
              </span>
              <div className="choice-content">
                <div className="choice-question">{t.combineDiscardQuestion}</div>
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
                data-tool="combine-discard-yes"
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
                data-tool="combine-discard-stay"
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
