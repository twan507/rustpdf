import React, { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  ArrowDownToLine,
  ArrowUpToLine,
  FileOutput,
  FilePlus2,
  ImagePlus,
  RotateCcw,
  RotateCw,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import { fetchCachedThumbUrl, getCachedThumbUrl } from "../api/renderCache";
import { strings, type Lang } from "../i18n/vi";
import type { DocInfo, OrganizeStep } from "../types";

interface OrganizeStudioProps {
  lang: Lang;
  doc: DocInfo;
  initialPage?: number;
  onClose: () => void;
  onApply: (steps: OrganizeStep[]) => Promise<void>;
  onExtractSelected: (pages: number[]) => Promise<void>;
  onNotify?: (msg: string) => void;
}

interface OrgItem {
  uid: string;
  step: OrganizeStep;
  label: string;
  thumbPageIndex: number | null;
}

interface DragGhostState {
  uids: Set<string>;
  primaryLabel: string;
  primaryThumb: string | undefined;
  count: number;
  initX: number;
  initY: number;
}

interface DropTargetState {
  idx: number;
  edge: "before" | "after";
}

function reorderOrgItems(
  list: OrgItem[],
  draggedUids: Set<string>,
  targetIdx: number,
  edge: "before" | "after"
): OrgItem[] {
  const insertOrigIdx = edge === "after" ? targetIdx + 1 : targetIdx;
  const moving = list.filter((it) => draggedUids.has(it.uid));
  if (moving.length === 0) return list;
  let adjustedInsert = 0;
  for (let i = 0; i < insertOrigIdx && i < list.length; i++) {
    if (!draggedUids.has(list[i].uid)) adjustedInsert++;
  }
  const remaining = list.filter((it) => !draggedUids.has(it.uid));
  const clamped = Math.max(0, Math.min(remaining.length, adjustedInsert));
  const next = [
    ...remaining.slice(0, clamped),
    ...moving,
    ...remaining.slice(clamped),
  ];
  const unchanged = next.every((it, idx) => it.uid === list[idx]?.uid);
  return unchanged ? list : next;
}

interface OrgCardItemProps {
  item: OrgItem;
  idx: number;
  thumbUrl: string | undefined;
  isSelected: boolean;
  isDragging: boolean;
  dropEdge: "before" | "after" | null;
  onCardMouseDown: (e: React.MouseEvent, uid: string, idx: number) => void;
  onCardClick: (e: React.MouseEvent, uid: string, idx: number) => void;
  registerCardEl: (uid: string, pageIdx: number | null, el: HTMLDivElement | null) => void;
}

const OrgCardItem = memo<OrgCardItemProps>(
  ({
    item,
    idx,
    thumbUrl,
    isSelected,
    isDragging,
    dropEdge,
    onCardMouseDown,
    onCardClick,
    registerCardEl,
  }) => {
    const rotDelta =
      item.step.kind === "existing_page" ||
      item.step.kind === "external_pdf_page" ||
      item.step.kind === "external_image_page"
        ? (item.step.rotate_delta ?? 0)
        : 0;
    const isQuarterTurn = rotDelta === 1 || rotDelta === 3;

    const className = [
      "org-card",
      isSelected ? "selected" : "",
      isDragging ? "dragging" : "",
      dropEdge === "before" ? "drop-before" : "",
      dropEdge === "after" ? "drop-after" : "",
    ]
      .filter(Boolean)
      .join(" ");

    return (
      <div
        ref={(el) => registerCardEl(item.uid, item.thumbPageIndex, el)}
        data-org-idx={idx}
        data-org-uid={item.uid}
        data-thumb-page={item.thumbPageIndex ?? ""}
        className={className}
        onMouseDown={(e) => onCardMouseDown(e, item.uid, idx)}
        onClick={(e) => onCardClick(e, item.uid, idx)}
      >
        {dropEdge && (
          <div
            className={`org-drop-line ${dropEdge}`}
            data-tool="org-drop-line"
            aria-hidden="true"
          />
        )}
        <div className="org-card-img-wrap">
          {rotDelta !== 0 && (
            <span className="org-card-rot-badge" data-tool="org-rot-badge">
              {rotDelta * 90}°
            </span>
          )}
          {thumbUrl ? (
            <img
              src={thumbUrl}
              alt=""
              draggable={false}
              decoding="async"
              style={{
                transform: rotDelta
                  ? `rotate(${rotDelta * 90}deg)${isQuarterTurn ? " scale(0.74)" : ""}`
                  : undefined,
                transition: "transform 0.16s ease",
              }}
            />
          ) : item.thumbPageIndex !== null ? (
            <div className="org-card-placeholder" />
          ) : (
            <div className="org-card-synthetic">{item.label}</div>
          )}
        </div>
        <div className="org-card-label">
          #{idx + 1} · {item.label}
          {rotDelta !== 0 ? ` (+${rotDelta * 90}°)` : ""}
        </div>
      </div>
    );
  }
);

export const OrganizeStudio: React.FC<OrganizeStudioProps> = ({
  lang,
  doc,
  initialPage,
  onClose,
  onApply,
  onExtractSelected,
  onNotify,
}) => {
  const t = strings[lang];
  const initialStateRef = useRef<{ items: OrgItem[]; selUid: string | null; selIdx: number | null } | null>(null);
  if (!initialStateRef.current) {
    const built: OrgItem[] = doc.pages.map((p) => ({
      uid: `p-${p.index}-${Math.random()}`,
      step: { kind: "existing_page", page_index: p.index, rotate_delta: 0 },
      label: `${t.pageWord} ${p.index + 1}`,
      thumbPageIndex: p.index,
    }));
    const clampedIdx =
      built.length > 0
        ? Math.max(0, Math.min(built.length - 1, initialPage ?? 0))
        : null;
    initialStateRef.current = {
      items: built,
      selUid: clampedIdx !== null ? built[clampedIdx].uid : null,
      selIdx: clampedIdx,
    };
  }
  const [items, setItems] = useState<OrgItem[]>(() => initialStateRef.current!.items);
  const [selected, setSelected] = useState<Set<string>>(() =>
    initialStateRef.current!.selUid ? new Set([initialStateRef.current!.selUid]) : new Set()
  );
  const [insertMenu, setInsertMenu] = useState<"a4" | "a3" | null>(null);
  const [thumbs, setThumbs] = useState<Record<number, string>>({});
  const [customThumbs, setCustomThumbs] = useState<Record<string, string>>({});
  const customThumbsRef = useRef<Record<string, string>>({});
  customThumbsRef.current = customThumbs;
  const [busy, setBusy] = useState(false);
  const [dragState, setDragState] = useState<DragGhostState | null>(null);
  const [dropTarget, setDropTarget] = useState<DropTargetState | null>(null);

  const toolbarRef = useRef<HTMLDivElement | null>(null);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const gridRef = useRef<HTMLDivElement | null>(null);
  const ghostRef = useRef<HTMLDivElement | null>(null);

  const itemsRef = useRef(items);
  itemsRef.current = items;
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const thumbsRef = useRef(thumbs);
  thumbsRef.current = thumbs;

  const suppressClickRef = useRef(false);
  const lastClickedIdxRef = useRef<number | null>(initialStateRef.current!.selIdx);

  const singleSelectedIdx =
    selected.size === 1 ? items.findIndex((it) => selected.has(it.uid)) : -1;
  const showBlankButtons = selected.size <= 1;

  useEffect(() => {
    if (selected.size !== 1) setInsertMenu(null);
  }, [selected.size]);

  useEffect(() => {
    if (!insertMenu) return;
    const onOutsideMouseDown = (ev: MouseEvent) => {
      if (toolbarRef.current && !toolbarRef.current.contains(ev.target as Node)) {
        setInsertMenu(null);
      }
    };
    const onKeyDown = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") setInsertMenu(null);
    };
    window.addEventListener("mousedown", onOutsideMouseDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onOutsideMouseDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [insertMenu]);

  // Lazy batched IntersectionObserver thumbnail pipeline (concurrency = 2, width = 300)
  const observerRef = useRef<IntersectionObserver | null>(null);
  const cardElsRef = useRef<Map<string, HTMLDivElement>>(new Map());
  const queueRef = useRef<number[]>([]);
  const queuedSetRef = useRef<Set<number>>(new Set());
  const renderedSetRef = useRef<Set<number>>(new Set());
  const activeWorkersRef = useRef(0);
  const pendingBatchRef = useRef<Record<number, string>>({});
  const flushTimerRef = useRef<number | null>(null);
  const mountedRef = useRef(true);

  const flushBatch = useCallback(() => {
    flushTimerRef.current = null;
    if (!mountedRef.current) return;
    const batch = pendingBatchRef.current;
    const keys = Object.keys(batch);
    if (keys.length === 0) return;
    pendingBatchRef.current = {};
    setThumbs((prev) => ({ ...prev, ...batch }));
  }, []);

  const pumpQueue = useCallback(() => {
    const MAX_CONCURRENCY = 2;
    while (mountedRef.current && activeWorkersRef.current < MAX_CONCURRENCY && queueRef.current.length > 0) {
      const pageIdx = queueRef.current.shift()!;
      if (renderedSetRef.current.has(pageIdx)) continue;
      renderedSetRef.current.add(pageIdx);
      const syncHit = getCachedThumbUrl(doc.doc_id, doc.revision, pageIdx, 300);
      if (syncHit) {
        pendingBatchRef.current[pageIdx] = syncHit;
        if (flushTimerRef.current === null) {
          flushTimerRef.current = window.setTimeout(flushBatch, 16);
        }
        continue;
      }
      activeWorkersRef.current += 1;
      void fetchCachedThumbUrl(doc.doc_id, doc.revision, pageIdx, 300, () => !mountedRef.current)
        .then((u) => {
          if (!mountedRef.current) return;
          pendingBatchRef.current[pageIdx] = u;
          if (flushTimerRef.current === null) {
            flushTimerRef.current = window.setTimeout(flushBatch, 45);
          }
        })
        .catch(() => {
          renderedSetRef.current.delete(pageIdx);
          queuedSetRef.current.delete(pageIdx);
        })
        .finally(() => {
          activeWorkersRef.current = Math.max(0, activeWorkersRef.current - 1);
          pumpQueue();
        });
    }
  }, [doc.doc_id, doc.revision, flushBatch]);

  const enqueueThumb = useCallback(
    (pageIdx: number) => {
      if (renderedSetRef.current.has(pageIdx) || queuedSetRef.current.has(pageIdx)) return;
      queuedSetRef.current.add(pageIdx);
      queueRef.current.push(pageIdx);
      pumpQueue();
    },
    [pumpQueue]
  );

  useEffect(() => {
    mountedRef.current = true;
    queueRef.current = [];
    queuedSetRef.current = new Set();
    renderedSetRef.current = new Set();
    pendingBatchRef.current = {};
    const initialCached: Record<number, string> = {};
    for (const p of doc.pages) {
      const hit = getCachedThumbUrl(doc.doc_id, doc.revision, p.index, 300);
      if (hit) {
        initialCached[p.index] = hit;
        renderedSetRef.current.add(p.index);
      }
    }
    setThumbs(initialCached);

    const rootEl = bodyRef.current;
    if (typeof IntersectionObserver !== "undefined" && rootEl) {
      const io = new IntersectionObserver(
        (entries) => {
          for (const entry of entries) {
            if (!entry.isIntersecting) continue;
            const raw = (entry.target as HTMLElement).dataset.thumbPage;
            if (raw !== undefined && raw !== "") {
              const pIdx = Number(raw);
              if (Number.isFinite(pIdx)) enqueueThumb(pIdx);
            }
          }
        },
        { root: rootEl, rootMargin: "360px 0px", threshold: 0.01 }
      );
      observerRef.current = io;
      for (const el of cardElsRef.current.values()) {
        io.observe(el);
      }
    }

    // Pre-enqueue initial viewport pages immediately for snappy first paint
    const initialCount = Math.min(15, doc.pages.length);
    for (let i = 0; i < initialCount; i++) {
      enqueueThumb(doc.pages[i].index);
    }

    return () => {
      mountedRef.current = false;
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
      observerRef.current?.disconnect();
      observerRef.current = null;
      for (const u of Object.values(customThumbsRef.current)) {
        if (u.startsWith("blob:")) URL.revokeObjectURL(u);
      }
    };
  }, [doc.doc_id, doc.revision, doc.pages, enqueueThumb]);

  const registerCardEl = useCallback(
    (uid: string, _pageIdx: number | null, el: HTMLDivElement | null) => {
      const prev = cardElsRef.current.get(uid);
      if (prev && prev !== el) {
        observerRef.current?.unobserve(prev);
        cardElsRef.current.delete(uid);
      }
      if (el) {
        cardElsRef.current.set(uid, el);
        observerRef.current?.observe(el);
      }
    },
    []
  );

  // Sync initial ghost position before first paint
  useLayoutEffect(() => {
    if (dragState && ghostRef.current) {
      ghostRef.current.style.transform = `translate3d(${dragState.initX + 14}px, ${dragState.initY + 14}px, 0)`;
    }
  }, [dragState]);

  const handleCardClick = useCallback((e: React.MouseEvent, uid: string, idx: number) => {
    e.stopPropagation();
    setInsertMenu(null);
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      return;
    }
    if (e.shiftKey && lastClickedIdxRef.current !== null) {
      const lo = Math.min(lastClickedIdxRef.current, idx);
      const hi = Math.max(lastClickedIdxRef.current, idx);
      const rangeUids = itemsRef.current.slice(lo, hi + 1).map((it) => it.uid);
      if (e.ctrlKey || e.metaKey) {
        setSelected((prev) => {
          const next = new Set(prev);
          for (const u of rangeUids) next.add(u);
          return next;
        });
      } else {
        setSelected(new Set(rangeUids));
      }
      return;
    }
    if (e.ctrlKey || e.metaKey) {
      setSelected((prev) => {
        const next = new Set(prev);
        if (next.has(uid)) next.delete(uid);
        else next.add(uid);
        return next;
      });
      lastClickedIdxRef.current = idx;
      return;
    }
    setSelected(new Set([uid]));
    lastClickedIdxRef.current = idx;
  }, []);

  const handleCardMouseDown = useCallback((e: React.MouseEvent, uid: string, _idx: number) => {
    if (e.button !== 0) return;
    const startX = e.clientX;
    const startY = e.clientY;
    let started = false;
    let pointerX = startX;
    let pointerY = startY;
    let rafId: number | null = null;
    let lastHover: DropTargetState | null = null;

    const curSel = selectedRef.current;
    const draggedUids =
      curSel.has(uid) && curSel.size > 1 ? new Set(curSel) : new Set([uid]);

    const computeHit = (cx: number, cy: number): DropTargetState | null => {
      const gridEl = gridRef.current;
      if (!gridEl) return null;
      const cards = gridEl.querySelectorAll<HTMLElement>("[data-org-idx]");
      let bestIdx: number | null = null;
      let bestEdge: "before" | "after" = "before";
      let bestDistSq = Infinity;

      for (let i = 0; i < cards.length; i++) {
        const el = cards[i];
        const r = el.getBoundingClientRect();
        const cardIdx = Number(el.dataset.orgIdx);
        if (!Number.isFinite(cardIdx)) continue;

        if (cx >= r.left && cx <= r.right && cy >= r.top && cy <= r.bottom) {
          return {
            idx: cardIdx,
            edge: cx < r.left + r.width / 2 ? "before" : "after",
          };
        }

        const clampedX = Math.max(r.left, Math.min(cx, r.right));
        const clampedY = Math.max(r.top, Math.min(cy, r.bottom));
        const dx = cx - clampedX;
        const dy = cy - clampedY;
        const distSq = dx * dx + dy * dy;
        if (distSq < bestDistSq) {
          bestDistSq = distSq;
          bestIdx = cardIdx;
          bestEdge = cx < r.left + r.width / 2 ? "before" : "after";
        }
      }

      return bestIdx !== null ? { idx: bestIdx, edge: bestEdge } : null;
    };

    const tickAutoScroll = () => {
      if (!started) {
        rafId = null;
        return;
      }
      const bodyEl = bodyRef.current;
      if (bodyEl) {
        const br = bodyEl.getBoundingClientRect();
        const edgeZone = 56;
        if (pointerY < br.top + edgeZone) {
          const speed = Math.ceil(((br.top + edgeZone - pointerY) / edgeZone) * 14);
          bodyEl.scrollTop = Math.max(0, bodyEl.scrollTop - speed);
        } else if (pointerY > br.bottom - edgeZone) {
          const speed = Math.ceil(((pointerY - (br.bottom - edgeZone)) / edgeZone) * 14);
          bodyEl.scrollTop += speed;
        }
      }
      rafId = window.requestAnimationFrame(tickAutoScroll);
    };

    const onMove = (ev: MouseEvent) => {
      pointerX = ev.clientX;
      pointerY = ev.clientY;

      if (!started) {
        if (Math.hypot(pointerX - startX, pointerY - startY) < 8) return;
        started = true;
        suppressClickRef.current = true;
        document.body.style.userSelect = "none";

        const primaryItem = itemsRef.current.find((it) => it.uid === uid);
        const primaryThumb =
          primaryItem
            ? customThumbsRef.current[primaryItem.uid] ??
              (primaryItem.thumbPageIndex !== null
                ? thumbsRef.current[primaryItem.thumbPageIndex]
                : undefined)
            : undefined;
        setDragState({
          uids: draggedUids,
          primaryLabel: primaryItem?.label ?? "",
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

      const hit = computeHit(pointerX, pointerY);
      if (
        (hit?.idx ?? null) !== (lastHover?.idx ?? null) ||
        (hit?.edge ?? null) !== (lastHover?.edge ?? null)
      ) {
        lastHover = hit;
        setDropTarget(hit);
      }
    };

    const onUp = () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
      if (rafId !== null) {
        window.cancelAnimationFrame(rafId);
        rafId = null;
      }
      document.body.style.userSelect = "";
      if (started) {
        window.setTimeout(() => {
          suppressClickRef.current = false;
        }, 0);
      }
      if (started && lastHover) {
        const commitTarget = lastHover;
        setItems((prev) =>
          reorderOrgItems(prev, draggedUids, commitTarget.idx, commitTarget.edge)
        );
      }
      setDragState(null);
      setDropTarget(null);
    };

    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
  }, []);

  const rotateSelected = (delta: number) => {
    if (selected.size === 0) {
      onNotify?.(t.toastSelectPagesToRotate);
      return;
    }
    setItems((prev) =>
      prev.map((it) => {
        if (!selected.has(it.uid)) return it;
        if (
          it.step.kind === "existing_page" ||
          it.step.kind === "external_pdf_page" ||
          it.step.kind === "external_image_page"
        ) {
          const cur = it.step.rotate_delta ?? 0;
          return {
            ...it,
            step: { ...it.step, rotate_delta: (cur + delta + 4) % 4 },
          };
        }
        return it;
      })
    );
  };

  const handleAutoRotateInStudio = async () => {
    setBusy(true);
    try {
      const [recs] = await pdfApi.smartAutoRotate(doc.doc_id, false);
      const map = new Map<number, number>();
      let changed = 0;
      for (const [pIdx, delta] of recs) {
        if (delta !== 0) {
          map.set(pIdx, delta);
          changed++;
        }
      }
      if (changed > 0) {
        setItems((prev) =>
          prev.map((it) => {
            if (it.step.kind !== "existing_page") return it;
            const d = map.get(it.step.page_index);
            if (!d) return it;
            return {
              ...it,
              step: { ...it.step, rotate_delta: (it.step.rotate_delta + d + 4) % 4 },
            };
          })
        );
      }
      onNotify?.(t.toastAutoRotated(changed));
    } catch (err) {
      onNotify?.(t.errAutoRotate(String(err)));
    } finally {
      setBusy(false);
    }
  };

  const deleteSelected = () => {
    const remaining = items.filter((it) => !selected.has(it.uid));
    if (remaining.length === 0) return;
    setItems(remaining);
    setSelected(new Set());
  };

  const insertBlankAt = (w: number, h: number, label: string, where: "before" | "after") => {
    if (singleSelectedIdx < 0) return;
    const insertPos = where === "before" ? singleSelectedIdx : singleSelectedIdx + 1;
    const uid = `blank-${Date.now()}-${Math.random()}`;
    const newItem: OrgItem = {
      uid,
      step: { kind: "blank_page", width_pt: w, height_pt: h },
      label,
      thumbPageIndex: null,
    };
    setItems((prev) => {
      const clamped = Math.max(0, Math.min(prev.length, insertPos));
      return [...prev.slice(0, clamped), newItem, ...prev.slice(clamped)];
    });
    setSelected(new Set([uid]));
    lastClickedIdxRef.current = insertPos;
    setInsertMenu(null);
  };

  const insertExternalFiles = async () => {
    setInsertMenu(null);
    const picked = await pdfApi.pickPdfOrImageFiles();
    if (!picked) return;
    const paths = Array.isArray(picked) ? picked : [picked];
    const collected: OrgItem[] = [];
    try {
      for (const p of paths) {
        const lower = p.toLowerCase();
        if (lower.endsWith(".pdf")) {
          const ext = await pdfApi.openPdf(p);
          const newItems: OrgItem[] = ext.pages.map((ep) => ({
            uid: `ext-${ep.index}-${Math.random()}`,
            step: { kind: "external_pdf_page", path: p, page_index: ep.index, rotate_delta: 0 },
            label: `${ext.file_name} #${ep.index + 1}`,
            thumbPageIndex: null,
          }));
          const fetchedThumbs: Record<string, string> = {};
          const previewLimit = Math.min(24, newItems.length);
          for (let i = 0; i < previewLimit; i++) {
            try {
              const u = await pdfApi.renderThumbnailUrl(ext.doc_id, ext.pages[i].index, 240);
              fetchedThumbs[newItems[i].uid] = u;
            } catch {}
          }
          await pdfApi.closeDoc(ext.doc_id);
          if (Object.keys(fetchedThumbs).length > 0) {
            setCustomThumbs((prev) => ({ ...prev, ...fetchedThumbs }));
          }
          collected.push(...newItems);
        } else {
          const uid = `img-${Date.now()}-${Math.random()}`;
          try {
            const u = await pdfApi.readImageThumbUrl(p, 240);
            setCustomThumbs((prev) => ({ ...prev, [uid]: u }));
          } catch {}
          collected.push({
            uid,
            step: {
              kind: "external_image_page",
              path: p,
              width_pt: 595.28,
              height_pt: 841.89,
              rotate_delta: 0,
            },
            label: p.split(/[\\/]/).pop() || "Image",
            thumbPageIndex: null,
          });
        }
      }
      if (collected.length > 0) {
        const anchorIdx = singleSelectedIdx;
        setItems((prev) => {
          if (anchorIdx >= 0 && anchorIdx < prev.length) {
            const pos = anchorIdx + 1;
            return [...prev.slice(0, pos), ...collected, ...prev.slice(pos)];
          }
          return [...prev, ...collected];
        });
      }
    } catch (err) {
      onNotify?.(t.errInsertFiles(String(err)));
    }
  };

  return (
    <div className="modal-backdrop">
      <div className="modal-card wide">
        <div className="modal-head">
          <span>{t.organizeTitle(items.length)}</span>
          <button
            type="button"
            className="org-icon-btn"
            aria-label={t.close}
            onClick={onClose}
          >
            <X size={16} />
          </button>
        </div>

        <div ref={toolbarRef} className="org-toolbar">
          <button
            type="button"
            className="org-icon-btn"
            data-tool="org-rotate-left"
            data-tip={t.rotateLeft90}
            aria-label={t.rotateLeft90}
            disabled={selected.size === 0}
            onClick={() => rotateSelected(-1)}
          >
            <RotateCcw size={17} />
          </button>
          <button
            type="button"
            className="org-icon-btn"
            data-tool="org-rotate-right"
            data-tip={t.rotateRight90}
            aria-label={t.rotateRight90}
            disabled={selected.size === 0}
            onClick={() => rotateSelected(1)}
          >
            <RotateCw size={17} />
          </button>
          <button
            type="button"
            className="org-icon-btn"
            data-tool="org-auto-rotate"
            data-tip={t.orgAutoRotateBtn}
            aria-label={t.orgAutoRotateBtn}
            disabled={busy}
            onClick={() => void handleAutoRotateInStudio()}
          >
            <Sparkles size={17} />
          </button>

          <span className="org-tool-sep" aria-hidden="true" />

          {showBlankButtons && (
            <>
              <div className="org-insert-wrap">
                <button
                  type="button"
                  className={`org-icon-btn with-tag${insertMenu === "a4" ? " active popover-open" : ""}`}
                  data-tool="org-blank-a4"
                  data-tip={singleSelectedIdx < 0 ? t.orgSelectOneHint : t.addBlankA4}
                  aria-label={t.addBlankA4}
                  disabled={singleSelectedIdx < 0}
                  onClick={() => setInsertMenu((m) => (m === "a4" ? null : "a4"))}
                >
                  <FilePlus2 size={16} />
                  <span className="org-paper-tag">A4</span>
                </button>
                {insertMenu === "a4" && singleSelectedIdx >= 0 && (
                  <div className="org-insert-popover" data-tool="org-insert-popover">
                    <button
                      type="button"
                      className="org-insert-opt"
                      data-tool="org-insert-before"
                      onClick={() => insertBlankAt(595.28, 841.89, t.blankA4Label, "before")}
                    >
                      <ArrowUpToLine size={14} />
                      <span>{t.orgInsertBeforePage(singleSelectedIdx + 1)}</span>
                    </button>
                    <button
                      type="button"
                      className="org-insert-opt"
                      data-tool="org-insert-after"
                      onClick={() => insertBlankAt(595.28, 841.89, t.blankA4Label, "after")}
                    >
                      <ArrowDownToLine size={14} />
                      <span>{t.orgInsertAfterPage(singleSelectedIdx + 1)}</span>
                    </button>
                  </div>
                )}
              </div>

              <div className="org-insert-wrap">
                <button
                  type="button"
                  className={`org-icon-btn with-tag${insertMenu === "a3" ? " active popover-open" : ""}`}
                  data-tool="org-blank-a3"
                  data-tip={singleSelectedIdx < 0 ? t.orgSelectOneHint : t.addBlankA3}
                  aria-label={t.addBlankA3}
                  disabled={singleSelectedIdx < 0}
                  onClick={() => setInsertMenu((m) => (m === "a3" ? null : "a3"))}
                >
                  <FilePlus2 size={16} />
                  <span className="org-paper-tag">A3</span>
                </button>
                {insertMenu === "a3" && singleSelectedIdx >= 0 && (
                  <div className="org-insert-popover" data-tool="org-insert-popover">
                    <button
                      type="button"
                      className="org-insert-opt"
                      data-tool="org-insert-before"
                      onClick={() => insertBlankAt(841.89, 1190.55, t.blankA3Label, "before")}
                    >
                      <ArrowUpToLine size={14} />
                      <span>{t.orgInsertBeforePage(singleSelectedIdx + 1)}</span>
                    </button>
                    <button
                      type="button"
                      className="org-insert-opt"
                      data-tool="org-insert-after"
                      onClick={() => insertBlankAt(841.89, 1190.55, t.blankA3Label, "after")}
                    >
                      <ArrowDownToLine size={14} />
                      <span>{t.orgInsertAfterPage(singleSelectedIdx + 1)}</span>
                    </button>
                  </div>
                )}
              </div>
            </>
          )}

          <button
            type="button"
            className="org-icon-btn"
            data-tool="org-insert-files"
            data-tip={t.insertFromPdfImg}
            aria-label={t.insertFromPdfImg}
            onClick={insertExternalFiles}
          >
            <ImagePlus size={17} />
          </button>

          <span className="org-tool-sep" aria-hidden="true" />

          <button
            type="button"
            className="org-icon-btn"
            data-tool="org-extract"
            data-tip={t.extractSelected}
            aria-label={t.extractSelected}
            disabled={selected.size === 0}
            onClick={async () => {
              const pages = items
                .filter((it) => selected.has(it.uid) && it.step.kind === "existing_page")
                .map((it) => (it.step as { kind: "existing_page"; page_index: number }).page_index);
              if (pages.length > 0) {
                try {
                  await onExtractSelected(pages);
                  onClose();
                } catch (err) {
                  onNotify?.(t.errExtract(String(err)));
                }
              }
            }}
          >
            <FileOutput size={17} />
          </button>
          <button
            type="button"
            className="org-icon-btn danger"
            data-tool="org-delete"
            data-tip={t.deleteSelectedPages}
            aria-label={t.deleteSelectedPages}
            disabled={selected.size === 0}
            onClick={deleteSelected}
          >
            <Trash2 size={17} />
          </button>

          {selected.size > 0 && (
            <span className="org-selected-pill">{t.orgSelectedCount(selected.size)}</span>
          )}
        </div>

        <div
          ref={bodyRef}
          className="modal-body"
          onClick={(e) => {
            if (e.target === bodyRef.current || e.target === gridRef.current) {
              setSelected(new Set());
              setInsertMenu(null);
            }
          }}
        >
          <div ref={gridRef} className={`org-grid${dragState ? " is-dragging" : ""}`}>
            {items.map((it, idx) => (
              <OrgCardItem
                key={it.uid}
                item={it}
                idx={idx}
                thumbUrl={
                  customThumbs[it.uid] ??
                  (it.thumbPageIndex !== null ? thumbs[it.thumbPageIndex] : undefined)
                }
                isSelected={selected.has(it.uid)}
                isDragging={dragState?.uids.has(it.uid) ?? false}
                dropEdge={dropTarget && dropTarget.idx === idx ? dropTarget.edge : null}
                onCardMouseDown={handleCardMouseDown}
                onCardClick={handleCardClick}
                registerCardEl={registerCardEl}
              />
            ))}
          </div>
        </div>

        <div className="modal-foot">
          <span className="org-footer-hint">{t.organizeDragHint}</span>
          <button type="button" className="secondary-btn" onClick={onClose}>
            {t.cancel}
          </button>
          <button
            type="button"
            className="primary-btn"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              try {
                await onApply(items.map((i) => i.step));
                onClose();
              } catch (err) {
                onNotify?.(t.errOrganize(String(err)));
              } finally {
                setBusy(false);
              }
            }}
          >
            {busy ? t.applying : t.applyChanges}
          </button>
        </div>
      </div>

      {dragState && (
        <div ref={ghostRef} className="org-drag-ghost" data-tool="org-drag-ghost">
          <div className={`org-drag-ghost-card${dragState.count > 1 ? " stacked" : ""}`}>
            <div className="org-drag-ghost-thumb">
              {dragState.primaryThumb ? (
                <img src={dragState.primaryThumb} alt="" draggable={false} />
              ) : (
                <div className="org-drag-ghost-blank" />
              )}
              {dragState.count > 1 && (
                <span className="org-drag-ghost-badge">{dragState.count}</span>
              )}
            </div>
            <div className="org-drag-ghost-caption">
              {dragState.count > 1
                ? t.organizeMovingPages(dragState.count)
                : dragState.primaryLabel || t.organizeMovingPages(1)}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
