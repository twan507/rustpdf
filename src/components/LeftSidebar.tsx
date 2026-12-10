import React, { memo, useCallback, useEffect, useRef, useState } from "react";
import { CheckCircle2, ShieldAlert, X, XCircle } from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import type {
  BookmarkNode,
  DocInfo,
  PageDimensionInfo,
  PdfSignatureStatus,
  ViewportSlice,
  ViewportTracker,
} from "../types";
import { strings, type Lang } from "../i18n/vi";

interface LeftSidebarProps {
  lang: Lang;
  doc: DocInfo;
  globalRenderRev: number;
  pageRevisions: Record<number, number>;
  width: number;
  currentPage: number;
  onSelectPage: (idx: number) => void;
  bookmarks: BookmarkNode[];
  signatures?: PdfSignatureStatus[];
  requestedTab?: { tab: "thumbs" | "bookmarks" | "signatures"; seq: number } | null;
  onInspectSignature?: (sig: PdfSignatureStatus, idx: number) => void;
  viewportTracker: ViewportTracker;
  onClose: () => void;
}

const ThumbItem: React.FC<{
  docId: string;
  revision: number;
  pageMeta: PageDimensionInfo;
  thumbMaxWidth: number;
  active: boolean;
  onSelectPage: (idx: number) => void;
  registerBoxRef: (idx: number, el: HTMLDivElement | null) => void;
}> = memo(({ docId, revision, pageMeta, thumbMaxWidth, active, onSelectPage, registerBoxRef }) => {
  const [url, setUrl] = useState<string | null>(null);
  const urlRef = useRef<string | null>(null);
  const [visible, setVisible] = useState(pageMeta.index < 8);
  const cardRef = useRef<HTMLDivElement>(null);

  const setBoxRef = useCallback(
    (el: HTMLDivElement | null) => {
      registerBoxRef(pageMeta.index, el);
    },
    [pageMeta.index, registerBoxRef]
  );

  useEffect(() => {
    if (visible) return;
    const el = cardRef.current;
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
      { rootMargin: "240px" }
    );
    obs.observe(el);
    return () => obs.disconnect();
  }, [visible]);

  useEffect(() => {
    if (!visible) return;
    let mounted = true;
    pdfApi
      .renderThumbnailUrl(docId, pageMeta.index, thumbMaxWidth)
      .then((u) => {
        if (!mounted) {
          URL.revokeObjectURL(u);
          return;
        }
        const prev = urlRef.current;
        urlRef.current = u;
        setUrl(u);
        if (prev) URL.revokeObjectURL(prev);
      })
      .catch(() => {});
    return () => {
      mounted = false;
    };
  }, [docId, revision, pageMeta.index, thumbMaxWidth, visible]);

  useEffect(() => {
    return () => {
      if (urlRef.current) {
        URL.revokeObjectURL(urlRef.current);
        urlRef.current = null;
      }
    };
  }, []);

  return (
    <div
      ref={cardRef}
      className={`thumb-card ${active ? "active" : ""}`}
      onClick={() => onSelectPage(pageMeta.index)}
    >
      <div
        ref={setBoxRef}
        className="thumb-img-box"
        style={{ aspectRatio: `${pageMeta.width_pt} / ${pageMeta.height_pt}` }}
      >
        {url ? (
          <img src={url} alt={`Page ${pageMeta.index + 1}`} decoding="async" />
        ) : (
          <span style={{ color: "var(--text-muted)", fontSize: 11 }}>...</span>
        )}
      </div>
      <span className="thumb-page-num">{pageMeta.index + 1}</span>
    </div>
  );
});

const BookmarkList: React.FC<{
  nodes: BookmarkNode[];
  depth?: number;
  untitledLabel: string;
  onSelectPage: (idx: number) => void;
}> = ({ nodes, depth = 0, untitledLabel, onSelectPage }) => (
  <>
    {nodes.map((n, i) => (
      <div key={i}>
        <div
          style={{
            padding: "5px 8px",
            paddingLeft: 8 + depth * 12,
            cursor: n.page_index !== null ? "pointer" : "default",
            fontSize: 12,
            borderRadius: 4,
          }}
          onClick={() => {
            if (n.page_index !== null) onSelectPage(n.page_index);
          }}
        >
          {n.title || untitledLabel}
        </div>
        {n.children.length > 0 && (
          <BookmarkList
            nodes={n.children}
            depth={depth + 1}
            untitledLabel={untitledLabel}
            onSelectPage={onSelectPage}
          />
        )}
      </div>
    ))}
  </>
);

export const LeftSidebar: React.FC<LeftSidebarProps> = memo(({
  lang,
  doc,
  globalRenderRev,
  pageRevisions,
  width,
  currentPage,
  onSelectPage,
  bookmarks,
  signatures = [],
  requestedTab = null,
  onInspectSignature,
  viewportTracker,
  onClose,
}) => {
  const t = strings[lang];
  const [tab, setTab] = useState<"thumbs" | "bookmarks" | "signatures">("thumbs");

  useEffect(() => {
    if (!requestedTab) return;
    if (requestedTab.tab === "signatures" && signatures.length === 0) return;
    setTab(requestedTab.tab);
  }, [requestedTab, signatures.length]);

  useEffect(() => {
    if (tab === "signatures" && signatures.length === 0) {
      setTab("thumbs");
    }
  }, [tab, signatures.length]);

  const listRef = useRef<HTMLDivElement>(null);
  const indicatorRef = useRef<HTMLDivElement>(null);
  const thumbBoxRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  const isHoveringListRef = useRef(false);

  const registerBoxRef = useCallback((idx: number, el: HTMLDivElement | null) => {
    if (el) {
      thumbBoxRefs.current.set(idx, el);
    } else {
      thumbBoxRefs.current.delete(idx);
    }
  }, []);

  const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
  const thumbMaxWidth =
    width <= 300
      ? Math.min(720, Math.round(280 * Math.max(2.0, dpr * 1.5)))
      : Math.min(1080, Math.round(440 * Math.max(2.0, dpr * 1.5)));

  const positionIndicator = useCallback((slice: ViewportSlice) => {
    const listEl = listRef.current;
    const indEl = indicatorRef.current;
    if (!listEl || !indEl) return;
    const startEl = thumbBoxRefs.current.get(slice.startPage);
    const endEl = thumbBoxRefs.current.get(slice.endPage) ?? startEl;
    if (!startEl || !endEl) {
      indEl.style.opacity = "0";
      return;
    }

    const listRect = listEl.getBoundingClientRect();
    const sRect = startEl.getBoundingClientRect();
    const eRect = endEl.getBoundingClientRect();

    const topPx = sRect.top - listRect.top + listEl.scrollTop + sRect.height * slice.startFrac;
    const bottomPx = eRect.top - listRect.top + listEl.scrollTop + eRect.height * slice.endFrac;
    const leftPx = Math.min(sRect.left, eRect.left) - listRect.left + listEl.scrollLeft;
    const rightPx = Math.max(sRect.right, eRect.right) - listRect.left + listEl.scrollLeft;

    indEl.style.opacity = "1";
    indEl.style.transform = `translate3d(${leftPx - 3}px, ${topPx}px, 0)`;
    indEl.style.width = `${Math.max(16, rightPx - leftPx + 6)}px`;
    indEl.style.height = `${Math.max(14, bottomPx - topPx)}px`;

    if (!isHoveringListRef.current) {
      if (topPx < listEl.scrollTop + 12) {
        listEl.scrollTop = Math.max(0, topPx - 12);
      } else if (bottomPx > listEl.scrollTop + listEl.clientHeight - 12) {
        listEl.scrollTop = Math.max(0, bottomPx - listEl.clientHeight + 12);
      }
    }
  }, []);

  useEffect(() => {
    if (tab !== "thumbs") return;
    positionIndicator(viewportTracker.getCurrent());
    const unsub = viewportTracker.subscribe(positionIndicator);
    const el = listRef.current;
    let rafId: number | null = null;
    const ro =
      el && typeof ResizeObserver !== "undefined"
        ? new ResizeObserver(() => {
            if (rafId !== null) return;
            rafId = requestAnimationFrame(() => {
              rafId = null;
              positionIndicator(viewportTracker.getCurrent());
            });
          })
        : null;
    if (ro && el) ro.observe(el);
    return () => {
      unsub();
      if (ro) ro.disconnect();
      if (rafId !== null) cancelAnimationFrame(rafId);
    };
  }, [tab, viewportTracker, positionIndicator, doc.doc_id, doc.revision, doc.page_count]);

  return (
    <aside className="sidebar-left">
      <div className="sidebar-tabs">
        <button
          type="button"
          className={`sidebar-tab ${tab === "thumbs" ? "active" : ""}`}
          onClick={() => setTab("thumbs")}
        >
          {t.thumbs} ({doc.page_count})
        </button>
        <button
          type="button"
          className={`sidebar-tab ${tab === "bookmarks" ? "active" : ""}`}
          onClick={() => setTab("bookmarks")}
        >
          {t.bookmarks}
        </button>
        {signatures.length > 0 && (
          <button
            type="button"
            className={`sidebar-tab ${tab === "signatures" ? "active" : ""}`}
            data-tool="sidebar-tab-signatures"
            onClick={() => setTab("signatures")}
          >
            {t.signaturesTab} ({signatures.length})
          </button>
        )}
        <button
          type="button"
          className="sidebar-close-btn"
          title={t.closeLeftPanel}
          onClick={onClose}
        >
          <X size={13} />
        </button>
      </div>

      {tab === "thumbs" ? (
        <div
          ref={listRef}
          className="thumb-list"
          onMouseEnter={() => {
            isHoveringListRef.current = true;
          }}
          onMouseLeave={() => {
            isHoveringListRef.current = false;
          }}
        >
          <div ref={indicatorRef} className="thumb-viewport-indicator" />
          {doc.pages.map((p) => (
            <ThumbItem
              key={p.index}
              docId={doc.doc_id}
              revision={globalRenderRev * 100000 + (pageRevisions[p.index] ?? 0)}
              pageMeta={p}
              thumbMaxWidth={thumbMaxWidth}
              active={currentPage === p.index}
              onSelectPage={onSelectPage}
              registerBoxRef={registerBoxRef}
            />
          ))}
        </div>
      ) : tab === "bookmarks" ? (
        <div className="thumb-list">
          {bookmarks.length === 0 ? (
            <div style={{ color: "var(--text-muted)", fontSize: 12, padding: 8 }}>
              {t.noBookmarks}
            </div>
          ) : (
            <BookmarkList
              nodes={bookmarks}
              untitledLabel={t.untitledBookmark}
              onSelectPage={onSelectPage}
            />
          )}
        </div>
      ) : (
        <div className="thumb-list" data-tool="signatures-panel-list">
          {signatures.length === 0 ? (
            <div style={{ color: "var(--text-muted)", fontSize: 12, padding: 8 }}>
              {t.noSignatures}
            </div>
          ) : (
            signatures.map((sig, idx) => {
              const isCryptoOk = sig.byte_range_valid && sig.crypto_valid;
              const statusKey = !isCryptoOk
                ? "invalid"
                : sig.trust_status === "trusted"
                ? "trusted"
                : "untrusted";
              return (
                <div
                  key={`${sig.field_name}-${idx}`}
                  className={`sig-sidebar-item ${statusKey}`}
                  data-tool="sig-sidebar-item"
                  onClick={() => {
                    if (typeof sig.page_index === "number") {
                      onSelectPage(sig.page_index);
                    }
                    onInspectSignature?.(sig, idx);
                  }}
                >
                  <div style={{ display: "flex", alignItems: "center", gap: 6, fontSize: 11.5, fontWeight: 700 }}>
                    {statusKey === "trusted" ? (
                      <CheckCircle2 size={14} color="#16a34a" />
                    ) : statusKey === "untrusted" ? (
                      <ShieldAlert size={14} color="#d97706" />
                    ) : (
                      <XCircle size={14} color="#dc2626" />
                    )}
                    <span style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {sig.signer_cn || sig.field_name}
                    </span>
                  </div>
                  {sig.issuer_cn && (
                    <div style={{ fontSize: 11, color: "var(--text-muted)" }}>
                      {t.verifySigIssuer}: {sig.issuer_cn}
                    </div>
                  )}
                  <div style={{ display: "flex", justifyContent: "space-between", fontSize: 10.5, color: "var(--text-muted)" }}>
                    <span>{sig.signing_time || sig.sub_filter}</span>
                    {typeof sig.page_index === "number" && (
                      <span>{t.verifySigPage(sig.page_index + 1)}</span>
                    )}
                  </div>
                </div>
              );
            })
          )}
        </div>
      )}
    </aside>
  );
});
