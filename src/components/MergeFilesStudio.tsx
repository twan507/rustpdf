import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDown,
  ArrowDownAZ,
  ArrowUp,
  ArrowUpZA,
  FilePlus2,
  Files,
  GripVertical,
  Lock,
  X,
} from "lucide-react";
import { isImagePath, pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type { DocInfo, MergeInput } from "../types";
import {
  compareFileNames,
  fileNameOf,
  moveChosenByOne,
  sortPathsByName,
} from "../utils/fileOrder";
import {
  PageDragGhost,
  reorderItemsByUid,
  stepAutoScroll,
  type DragGhostInfo,
  type DropTargetState,
} from "./pageGridShared";

export interface MergeFilesStudioProps {
  lang: Lang;
  pdfDocs: DocInfo[];
  incomingDrop: { paths: string[]; seq: number } | null;
  onClose: () => void;
  onCreated: (doc: DocInfo, msg: string) => void;
  onNotify: (msg: string) => void;
}

interface MergeEntry {
  uid: string;
  input: MergeInput;
  name: string;
  detail: string;
  status: "loading" | "ready" | "password" | "error";
  wrongPassword: boolean;
  isEncrypted: boolean;
  pages: number;
  thumbUrl: string | null;
}

const THUMB_WIDTH = 120;
const DRAG_THRESHOLD_PX = 4;
const A4_W_PT = 595.28;
const A4_H_PT = 841.89;
const PROBES_AT_ONCE = 3;

function mergedFileName(prefix: string): string {
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  return `${prefix} ${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}.pdf`;
}

export const MergeFilesStudio: React.FC<MergeFilesStudioProps> = ({
  lang,
  pdfDocs,
  incomingDrop,
  onClose,
  onCreated,
  onNotify,
}) => {
  const t = strings[lang];
  const [items, setItems] = useState<MergeEntry[]>([]);
  const itemsRef = useRef(items);
  itemsRef.current = items;
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const selectedRef = useRef(selected);
  selectedRef.current = selected;
  const anchorUidRef = useRef<string | null>(null);

  const [flattenDpi, setFlattenDpi] = useState(0);
  const [sortDesc, setSortDesc] = useState(false);
  const [creating, setCreating] = useState(false);
  const creatingRef = useRef(false);
  creatingRef.current = creating;
  const [createError, setCreateError] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState(false);
  const confirmDiscardRef = useRef(false);
  confirmDiscardRef.current = confirmDiscard;

  const [drag, setDrag] = useState<(DragGhostInfo & { uids: Set<string> }) | null>(null);
  const [dropTarget, setDropTarget] = useState<DropTargetState | null>(null);
  const cancelDragRef = useRef<(() => void) | null>(null);
  const suppressClickRef = useRef(false);

  const cardRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);
  const ghostRef = useRef<HTMLDivElement | null>(null);
  const scrollToUidRef = useRef<string | null>(null);
  const mountedRef = useRef(true);
  const uidSeqRef = useRef(0);
  const probeQueueRef = useRef<{ uid: string; input: MergeInput }[]>([]);
  const probesRunningRef = useRef(0);

  const patchItem = useCallback((uid: string, patch: Partial<MergeEntry>) => {
    setItems((prev) => prev.map((it) => (it.uid === uid ? { ...it, ...patch } : it)));
  }, []);

  const pumpProbes = useCallback(() => {
    while (probesRunningRef.current < PROBES_AT_ONCE) {
      const job = probeQueueRef.current.shift();
      if (!job) return;
      if (!itemsRef.current.some((it) => it.uid === job.uid)) continue;
      probesRunningRef.current += 1;
      const run = async () => {
        try {
          const probe = await pdfApi.probeMergeInput(job.input);
          if (!mountedRef.current) return;
          if (probe.needs_password) {
            const tried = job.input.kind === "pdf" && Boolean(job.input.password);
            patchItem(job.uid, { status: "password", wrongPassword: tried, isEncrypted: true });
            return;
          }
          patchItem(job.uid, {
            status: "ready",
            pages: probe.page_count,
            isEncrypted: probe.is_encrypted,
            input: job.input,
          });
          const url = await pdfApi.mergeInputThumbUrl(job.input, THUMB_WIDTH).catch(() => null);
          if (!url) return;
          if (mountedRef.current && itemsRef.current.some((it) => it.uid === job.uid)) {
            patchItem(job.uid, { thumbUrl: url });
          } else {
            URL.revokeObjectURL(url);
          }
        } catch (err) {
          console.error("[RustPDF] probe_merge_input", err);
          if (mountedRef.current) patchItem(job.uid, { status: "error" });
        }
      };
      void run().finally(() => {
        probesRunningRef.current -= 1;
        if (mountedRef.current) pumpProbes();
      });
    }
  }, [patchItem]);

  const addEntries = useCallback(
    (entries: Pick<MergeEntry, "input" | "name" | "detail">[]) => {
      if (entries.length === 0 || creatingRef.current) return;
      const created = entries.map<MergeEntry>((e) => ({
        ...e,
        uid: `merge-${++uidSeqRef.current}`,
        status: "loading",
        wrongPassword: false,
        isEncrypted: false,
        pages: 0,
        thumbUrl: null,
      }));
      const next = [...itemsRef.current, ...created];
      itemsRef.current = next;
      setItems(next);
      setCreateError(null);
      scrollToUidRef.current = created[created.length - 1].uid;
      probeQueueRef.current.push(...created.map(({ uid, input }) => ({ uid, input })));
      pumpProbes();
    },
    [pumpProbes]
  );

  const addPaths = useCallback(
    (paths: string[]) => {
      const usable = paths.filter((p) => /\.pdf$/i.test(p) || isImagePath(p));
      if (usable.length < paths.length) onNotify(t.mergeSkipped(paths.length - usable.length));
      addEntries(
        sortPathsByName(usable).map((path) => {
          const name = fileNameOf(path);
          return {
            name,
            detail: path.slice(0, Math.max(0, path.length - name.length - 1)),
            input: /\.pdf$/i.test(path)
              ? { kind: "pdf", path }
              : { kind: "image", path, width_pt: A4_W_PT, height_pt: A4_H_PT },
          };
        })
      );
    },
    [addEntries, onNotify, t]
  );

  const lastDropSeqRef = useRef(0);
  useEffect(() => {
    if (!incomingDrop || incomingDrop.seq <= lastDropSeqRef.current) return;
    lastDropSeqRef.current = incomingDrop.seq;
    addPaths(incomingDrop.paths);
  }, [incomingDrop, addPaths]);

  const missingTabs = useMemo(() => {
    const listed = new Set(items.map((it) => (it.input.kind === "doc" ? it.input.doc_id : "")));
    return pdfDocs.filter((d) => !listed.has(d.doc_id));
  }, [items, pdfDocs]);

  const addOpenTabs = useCallback(() => {
    addEntries(
      missingTabs.map((d) => ({
        name: d.file_name,
        detail: t.mergeFromTab,
        input: { kind: "doc", doc_id: d.doc_id },
      }))
    );
  }, [addEntries, missingTabs, t]);

  const pickFiles = useCallback(async () => {
    try {
      const picked = await pdfApi.pickPdfOrImageFiles();
      if (!picked || !mountedRef.current) return;
      addPaths(Array.isArray(picked) ? picked : [picked]);
    } catch (err) {
      onNotify(t.errGeneric(String(err)));
    }
  }, [addPaths, onNotify, t]);

  useEffect(() => {
    mountedRef.current = true;
    cardRef.current?.focus({ preventScroll: true });
    return () => {
      mountedRef.current = false;
      cancelDragRef.current?.();
      for (const it of itemsRef.current) if (it.thumbUrl) URL.revokeObjectURL(it.thumbUrl);
    };
  }, []);

  const rowOf = (uid: string) =>
    listRef.current?.querySelector<HTMLElement>(`[data-merge-uid="${uid}"]`) ?? null;

  useLayoutEffect(() => {
    const uid = scrollToUidRef.current;
    if (!uid) return;
    scrollToUidRef.current = null;
    rowOf(uid)?.scrollIntoView({ block: "nearest" });
  }, [items]);

  const reorder = useCallback((next: MergeEntry[], showUid?: string) => {
    if (next === itemsRef.current) return;
    scrollToUidRef.current = showUid ?? null;
    itemsRef.current = next;
    setItems(next);
  }, []);

  const moveByOne = useCallback(
    (uid: string, dir: -1 | 1) => {
      if (creatingRef.current) return;
      const sel = selectedRef.current;
      const chosen = sel.has(uid) ? sel : new Set([uid]);
      reorder(moveChosenByOne(itemsRef.current, chosen, dir), uid);
    },
    [reorder]
  );

  const sortByName = useCallback(() => {
    if (creatingRef.current) return;
    const sign = sortDesc ? -1 : 1;
    reorder([...itemsRef.current].sort((a, b) => sign * compareFileNames(a.name, b.name)));
    setSortDesc(!sortDesc);
  }, [reorder, sortDesc]);

  const removeUids = useCallback((uids: Set<string>) => {
    if (creatingRef.current || uids.size === 0) return;
    for (const it of itemsRef.current) {
      if (uids.has(it.uid) && it.thumbUrl) URL.revokeObjectURL(it.thumbUrl);
    }
    const next = itemsRef.current.filter((it) => !uids.has(it.uid));
    itemsRef.current = next;
    setItems(next);
    setSelected((prev) => new Set([...prev].filter((u) => !uids.has(u))));
    setCreateError(null);
  }, []);

  const unlock = useCallback(
    (item: MergeEntry, password: string) => {
      if (item.input.kind !== "pdf" || !password) return;
      patchItem(item.uid, { status: "loading", wrongPassword: false });
      probeQueueRef.current.push({ uid: item.uid, input: { ...item.input, password } });
      pumpProbes();
    },
    [patchItem, pumpProbes]
  );

  const handleRowClick = useCallback((e: React.MouseEvent, uid: string) => {
    if (suppressClickRef.current) {
      suppressClickRef.current = false;
      return;
    }
    if ((e.target as HTMLElement).closest("button, input")) return;
    const list = itemsRef.current;
    const anchor = list.findIndex((it) => it.uid === anchorUidRef.current);
    if (e.shiftKey && anchor >= 0) {
      const idx = list.findIndex((it) => it.uid === uid);
      const range = list.slice(Math.min(anchor, idx), Math.max(anchor, idx) + 1);
      setSelected(new Set(range.map((it) => it.uid)));
      return;
    }
    anchorUidRef.current = uid;
    if (e.ctrlKey || e.metaKey) {
      setSelected((prev) => {
        const next = new Set(prev);
        if (!next.delete(uid)) next.add(uid);
        return next;
      });
    } else {
      setSelected(new Set([uid]));
    }
  }, []);

  const handleRowPointerDown = useCallback(
    (e: React.PointerEvent, uid: string) => {
      if (e.button !== 0 || creatingRef.current) return;
      if ((e.target as HTMLElement).closest("button, input")) return;
      const { clientX: startX, clientY: startY, pointerId } = e;
      const sel = selectedRef.current;
      const uids = sel.has(uid) ? new Set(sel) : new Set([uid]);
      let pointerY = startY;
      let started = false;
      let hover: DropTargetState | null = null;
      let raf = 0;

      const updateHover = () => {
        const rows = listRef.current?.querySelectorAll<HTMLElement>("[data-merge-uid]") ?? [];
        let hit: DropTargetState | null = null;
        for (let idx = 0; idx < rows.length; idx++) {
          const r = rows[idx].getBoundingClientRect();
          hit = { idx, edge: pointerY < r.top + r.height / 2 ? "before" : "after" };
          if (hit.edge === "before" || pointerY <= r.bottom) break;
        }
        if (hit?.idx !== hover?.idx || hit?.edge !== hover?.edge) {
          hover = hit;
          setDropTarget(hit);
        }
      };
      const tick = () => {
        if (stepAutoScroll(listRef.current, pointerY, 44, 12)) updateHover();
        raf = window.requestAnimationFrame(tick);
      };
      const finish = (commit: boolean) => {
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", onCancel);
        window.cancelAnimationFrame(raf);
        cancelDragRef.current = null;
        if (!started) return;
        document.body.style.userSelect = "";
        window.setTimeout(() => {
          suppressClickRef.current = false;
        }, 0);
        if (commit && hover) {
          reorder(reorderItemsByUid(itemsRef.current, uids, hover.idx, hover.edge));
          setSelected(uids);
          anchorUidRef.current = uid;
        }
        setDrag(null);
        setDropTarget(null);
      };
      const onMove = (ev: PointerEvent) => {
        if (ev.pointerId !== pointerId) return;
        pointerY = ev.clientY;
        if (!started) {
          if (Math.hypot(ev.clientX - startX, ev.clientY - startY) < DRAG_THRESHOLD_PX) return;
          started = true;
          suppressClickRef.current = true;
          document.body.style.userSelect = "none";
          const primary = itemsRef.current.find((it) => it.uid === uid);
          setDrag({
            uids,
            primaryLabel: primary?.name ?? "",
            primaryThumb: primary?.thumbUrl ?? undefined,
            count: uids.size,
            initX: ev.clientX,
            initY: ev.clientY,
          });
          raf = window.requestAnimationFrame(tick);
        }
        if (ghostRef.current) {
          ghostRef.current.style.transform = `translate3d(${ev.clientX + 14}px, ${ev.clientY + 14}px, 0)`;
        }
        updateHover();
      };
      const onUp = (ev: PointerEvent) => {
        if (ev.pointerId === pointerId) finish(true);
      };
      const onCancel = (ev: PointerEvent) => {
        if (ev.pointerId === pointerId) finish(false);
      };
      cancelDragRef.current = () => finish(false);
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", onCancel);
    },
    [reorder]
  );

  const requestClose = useCallback(() => {
    if (creatingRef.current) return;
    if (itemsRef.current.length >= 2) setConfirmDiscard(true);
    else onClose();
  }, [onClose]);

  // Takes the keys before the app's own shortcuts, which would act on the tab behind the dialog.
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const take = () => {
        e.preventDefault();
        e.stopPropagation();
        e.stopImmediatePropagation();
      };
      if (e.key === "Escape") {
        take();
        if (cancelDragRef.current) cancelDragRef.current();
        else if (confirmDiscardRef.current) setConfirmDiscard(false);
        else requestClose();
        return;
      }
      if (confirmDiscardRef.current || creatingRef.current) return;
      const typing = (e.target as HTMLElement | null)?.tagName === "INPUT";
      const ctrl = e.ctrlKey || e.metaKey;
      const sel = selectedRef.current;
      if (typing && !/^F\d{1,2}$/.test(e.key)) return;
      if (ctrl && !e.altKey && e.key.toLowerCase() === "a") {
        take();
        setSelected(new Set(itemsRef.current.map((it) => it.uid)));
      } else if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
        take();
        const dir = e.key === "ArrowUp" ? -1 : 1;
        const lead = itemsRef.current.filter((it) => sel.has(it.uid));
        if (lead.length > 0) moveByOne(lead[dir < 0 ? 0 : lead.length - 1].uid, dir);
      } else if (e.key === "Delete" && sel.size > 0) {
        take();
        removeUids(sel);
      } else if (
        /^F\d{1,2}$/.test(e.key) ? !e.altKey : (ctrl || e.altKey) && e.key.length === 1
      ) {
        take();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [moveByOne, removeUids, requestClose]);

  const totalPages = items.reduce((n, it) => n + it.pages, 0);
  const firstProtected = items.find((it) => it.isEncrypted && it.status === "ready");
  const count = (status: MergeEntry["status"]) => items.filter((it) => it.status === status).length;
  const blocked = count("error")
    ? t.mergeHasErrors(count("error"))
    : count("password")
      ? t.mergeHasLocked(count("password"))
      : null;
  const canCreate = items.length > 0 && !blocked && count("loading") === 0 && !creating;

  const create = useCallback(async () => {
    if (creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    setCreateError(null);
    try {
      const list = itemsRef.current;
      const created = await pdfApi.mergeFilesToDoc(
        list.map((it) => it.input),
        flattenDpi || null,
        mergedFileName(t.mergeFilePrefix)
      );
      onCreated(created, t.toastMergedTab(list.length, created.page_count));
      onClose();
    } catch (err) {
      const msg = t.errMerge(String(err));
      setCreateError(msg);
      onNotify(msg);
      creatingRef.current = false;
      setCreating(false);
    }
  }, [flattenDpi, onClose, onCreated, onNotify, t]);

  const addButtons = (
    <>
      <button
        type="button"
        className={items.length === 0 ? "primary-btn" : "secondary-btn"}
        data-tool="merge-add-files"
        disabled={creating}
        onClick={() => void pickFiles()}
      >
        <FilePlus2 size={15} />
        <span>{t.mergeAddFiles}</span>
      </button>
      {missingTabs.length > 0 && (
        <button
          type="button"
          className="secondary-btn"
          data-tool="merge-add-tabs"
          disabled={creating}
          onClick={addOpenTabs}
        >
          <Files size={15} />
          <span>{t.mergeAddTabs(missingTabs.length)}</span>
        </button>
      )}
    </>
  );

  return (
    <div className="modal-backdrop" data-tool="merge-backdrop">
      <div
        ref={cardRef}
        tabIndex={-1}
        className="modal-card merge-card"
        data-tool="merge-modal"
        role="dialog"
        aria-modal="true"
        aria-label={t.modalMergeTitle}
      >
        <div className="modal-head">
          <span>{t.modalMergeTitle}</span>
          <button
            type="button"
            className="org-icon-btn"
            data-tool="merge-close"
            aria-label={t.close}
            disabled={creating}
            onClick={requestClose}
          >
            <X size={16} />
          </button>
        </div>

        {items.length === 0 ? (
          <div className="merge-empty" data-tool="merge-empty">
            <Files size={34} aria-hidden="true" />
            <p>{t.mergeEmpty}</p>
            <div className="merge-empty-btns">{addButtons}</div>
          </div>
        ) : (
          <>
            <div className="merge-toolbar">
              {addButtons}
              <span className="merge-count" data-tool="merge-count">
                {t.mergeCount(items.length, totalPages)}
              </span>
              <button
                type="button"
                className="secondary-btn"
                data-tool="merge-sort"
                disabled={creating || items.length < 2}
                onClick={sortByName}
              >
                {sortDesc ? <ArrowUpZA size={15} /> : <ArrowDownAZ size={15} />}
                <span>{sortDesc ? t.mergeSortDesc : t.mergeSortAsc}</span>
              </button>
            </div>

            <div
              ref={listRef}
              className={`merge-list${drag ? " is-dragging" : ""}`}
              data-tool="merge-list"
              role="listbox"
              aria-multiselectable="true"
              aria-label={t.modalMergeTitle}
              onClick={(e) => {
                if (e.target === listRef.current) setSelected(new Set());
              }}
            >
              {items.map((it, idx) => (
                <div
                  key={it.uid}
                  data-merge-uid={it.uid}
                  data-tool="merge-row"
                  role="option"
                  aria-selected={selected.has(it.uid)}
                  className={[
                    "merge-row",
                    selected.has(it.uid) ? "selected" : "",
                    drag?.uids.has(it.uid) ? "dragging" : "",
                    dropTarget?.idx === idx ? `drop-${dropTarget.edge}` : "",
                  ]
                    .filter(Boolean)
                    .join(" ")}
                  onPointerDown={(e) => handleRowPointerDown(e, it.uid)}
                  onClick={(e) => handleRowClick(e, it.uid)}
                >
                  <GripVertical size={15} className="merge-grip" aria-hidden="true" />
                  <span className="merge-pos">{idx + 1}</span>
                  <span className="merge-thumb">
                    {it.thumbUrl && <img src={it.thumbUrl} alt="" draggable={false} />}
                  </span>
                  <span className="merge-info">
                    <span className="merge-name" title={it.name}>
                      {it.name}
                    </span>
                    {it.status === "password" ? (
                      <form
                        className="merge-pw"
                        onSubmit={(e) => {
                          e.preventDefault();
                          const field = e.currentTarget.elements.namedItem("pw") as HTMLInputElement;
                          unlock(it, field.value);
                        }}
                      >
                        <Lock size={12} aria-hidden="true" />
                        <input
                          name="pw"
                          type="password"
                          className="input"
                          data-tool="merge-password"
                          autoComplete="off"
                          placeholder={it.wrongPassword ? t.mergeWrongPassword : t.mergePassword}
                          aria-label={t.mergePassword}
                          aria-invalid={it.wrongPassword}
                        />
                        <button type="submit" className="secondary-btn" data-tool="merge-unlock">
                          {t.mergeUnlock}
                        </button>
                      </form>
                    ) : it.status === "error" ? (
                      <span className="merge-detail error">{t.mergeUnreadable}</span>
                    ) : (
                      <span className="merge-detail" title={it.detail}>
                        {it.detail}
                      </span>
                    )}
                  </span>
                  <span className="merge-pages" data-tool="merge-pages">
                    {it.status === "loading"
                      ? "…"
                      : it.input.kind === "image"
                        ? t.mergeImageKind
                        : it.status === "ready"
                          ? t.combinePageCount(it.pages)
                          : ""}
                  </span>
                  <button
                    type="button"
                    className="org-icon-btn"
                    data-tool="merge-up"
                    data-tip={t.mergeMoveUp}
                    aria-label={t.mergeMoveUp}
                    disabled={creating || idx === 0}
                    onClick={() => moveByOne(it.uid, -1)}
                  >
                    <ArrowUp size={15} />
                  </button>
                  <button
                    type="button"
                    className="org-icon-btn"
                    data-tool="merge-down"
                    data-tip={t.mergeMoveDown}
                    aria-label={t.mergeMoveDown}
                    disabled={creating || idx === items.length - 1}
                    onClick={() => moveByOne(it.uid, 1)}
                  >
                    <ArrowDown size={15} />
                  </button>
                  <button
                    type="button"
                    className="org-icon-btn danger"
                    data-tool="merge-remove"
                    data-tip={t.mergeRemove}
                    aria-label={t.mergeRemove}
                    disabled={creating}
                    onClick={() =>
                      removeUids(selected.has(it.uid) ? selected : new Set([it.uid]))
                    }
                  >
                    <X size={15} />
                  </button>
                </div>
              ))}
            </div>
          </>
        )}

        <div className="modal-foot merge-foot">
          <div className="combine-foot-left">
            {items.length > 0 && (
              <label className="merge-flatten">
                <input
                  type="checkbox"
                  data-tool="merge-flatten"
                  checked={flattenDpi > 0}
                  disabled={creating}
                  onChange={(e) => setFlattenDpi(e.target.checked ? 200 : 0)}
                />
                <span>{t.mergeFlatten}</span>
              </label>
            )}
            {firstProtected && (
              <span className="combine-pw-notice" data-tool="merge-password-notice">
                <Lock size={12} />
                <span>{t.combinePasswordNotice(firstProtected.name)}</span>
              </span>
            )}
            {(createError || blocked) && (
              <span className="combine-error-line" data-tool="merge-error">
                {createError || blocked}
              </span>
            )}
          </div>
          <div className="combine-foot-btns">
            <button
              type="button"
              className="secondary-btn"
              data-tool="merge-cancel"
              disabled={creating}
              onClick={requestClose}
            >
              {t.cancel}
            </button>
            <button
              type="button"
              className="primary-btn"
              data-tool="merge-create"
              disabled={!canCreate}
              onClick={() => void create()}
            >
              {creating ? t.mergeCreating : t.mergeCreateBtn(items.length)}
            </button>
          </div>
        </div>
      </div>

      {drag && (
        <PageDragGhost
          ref={ghostRef}
          primaryLabel={drag.primaryLabel}
          primaryThumb={drag.primaryThumb}
          count={drag.count}
          initX={drag.initX}
          initY={drag.initY}
          multiCaption={t.mergeMovingFiles(drag.count)}
        />
      )}

      {confirmDiscard && (
        <div
          className="modal-backdrop photoscan-confirm-backdrop"
          onClick={() => setConfirmDiscard(false)}
        >
          <div
            className="modal-card choice-dialog"
            data-tool="merge-discard-confirm"
            role="alertdialog"
            aria-modal="true"
            onClick={(e) => e.stopPropagation()}
          >
            <div className="choice-main">
              <span className="choice-icon" aria-hidden="true">
                <AlertTriangle size={20} />
              </span>
              <div className="choice-content">
                <div className="choice-question">{t.mergeDiscardQuestion}</div>
              </div>
            </div>
            <div className="choice-foot">
              <button
                type="button"
                className="secondary-btn choice-discard"
                data-tool="merge-discard-yes"
                onClick={onClose}
              >
                {t.photoScanDiscardBtn}
              </button>
              <button
                type="button"
                className="primary-btn"
                data-tool="merge-discard-stay"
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
