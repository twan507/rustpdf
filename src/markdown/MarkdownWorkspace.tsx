import React, { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { RefreshCw, X } from "lucide-react";
import { mdApi } from "../api/mdApi";
import { strings, type Lang } from "../i18n/vi";
import type { MdHeadingItem, MdViewMode } from "../types";
import {
  MarkdownEditor,
  type EditorScrollPayload,
  type MarkdownEditorHandle,
} from "./MarkdownEditor";
import {
  hydrateRichBlocks,
  parseMarkdown,
  toggleTaskAtLine,
  type MdDocStats,
} from "./mdParser";

interface ScrollAnchor {
  line: number;
  y: number;
}

interface MarkdownWorkspaceProps {
  lang: Lang;
  docId: string;
  filePath: string | null;
  content: string;
  viewMode: MdViewMode;
  zoom: number;
  theme: "light" | "dark";
  searchQuery: string;
  diskChanged: boolean;
  jumpHeading: { id: string; seq: number } | null;
  jumpLine: { line: number; seq: number } | null;
  editorHandleRef: React.MutableRefObject<MarkdownEditorHandle | null>;
  onChangeContent: (nextContent: string) => void;
  onParsedMeta: (headings: MdHeadingItem[], stats: MdDocStats, meta: Record<string, string>) => void;
  onActiveHeadingChange?: (id: string | null) => void;
  onReloadFromDisk: () => void;
  onDismissDiskChange: () => void;
  onOpenRelativePath: (absPath: string) => void;
  onNotify: (msg: string) => void;
}

function foldForSearch(s: string): string {
  return s
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/\u0111/g, "d");
}

function clearSearchMarks(root: HTMLElement) {
  const marks = root.querySelectorAll("mark.md-search-hit");
  marks.forEach((m) => {
    const parent = m.parentNode;
    if (!parent) return;
    parent.replaceChild(document.createTextNode(m.textContent ?? ""), m);
    parent.normalize();
  });
}

function highlightSearchInDom(root: HTMLElement, query: string): number {
  clearSearchMarks(root);
  const needle = foldForSearch(query.trim());
  if (!needle) return 0;

  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const parent = node.parentElement;
      if (!parent) return NodeFilter.FILTER_REJECT;
      if (parent.closest(".katex, .md-mermaid-box, button, script, style")) {
        return NodeFilter.FILTER_REJECT;
      }
      return NodeFilter.FILTER_ACCEPT;
    },
  });

  const textNodes: Text[] = [];
  let cur: Node | null;
  while ((cur = walker.nextNode())) {
    if (cur.nodeValue && cur.nodeValue.trim().length > 0) {
      textNodes.push(cur as Text);
    }
  }

  let totalHits = 0;
  for (const textNode of textNodes) {
    const orig = textNode.nodeValue ?? "";
    const foldedChars: string[] = [];
    const origIdxMap: number[] = [];
    for (let i = 0; i < orig.length; i++) {
      const ch = orig[i];
      const f = foldForSearch(ch);
      if (!f) continue;
      for (let k = 0; k < f.length; k++) {
        foldedChars.push(f[k]);
        origIdxMap.push(i);
      }
    }
    const folded = foldedChars.join("");
    let pos = folded.indexOf(needle);
    if (pos < 0) continue;

    const frag = document.createDocumentFragment();
    let lastOrig = 0;
    while (pos >= 0 && totalHits < 400) {
      const origStart = origIdxMap[pos];
      const endFoldIdx = pos + needle.length - 1;
      const origEnd = (origIdxMap[endFoldIdx] ?? origStart) + 1;
      if (origStart > lastOrig) {
        frag.appendChild(document.createTextNode(orig.slice(lastOrig, origStart)));
      }
      const mark = document.createElement("mark");
      mark.className = "md-search-hit";
      mark.textContent = orig.slice(origStart, origEnd);
      frag.appendChild(mark);
      lastOrig = origEnd;
      totalHits++;
      pos = folded.indexOf(needle, pos + needle.length);
    }
    if (lastOrig < orig.length) {
      frag.appendChild(document.createTextNode(orig.slice(lastOrig)));
    }
    textNode.parentNode?.replaceChild(frag, textNode);
  }
  return totalHits;
}

function interpolateLineToY(anchors: ScrollAnchor[], fracLine: number): number {
  if (anchors.length === 0) return 0;
  if (fracLine <= anchors[0].line) return anchors[0].y;
  const last = anchors[anchors.length - 1];
  if (fracLine >= last.line) return last.y;

  let lo = 0;
  let hi = anchors.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (anchors[mid].line <= fracLine) lo = mid;
    else hi = mid;
  }
  const a = anchors[lo];
  const b = anchors[hi];
  const span = b.line - a.line;
  if (span <= 0) return a.y;
  const ratio = (fracLine - a.line) / span;
  return a.y + ratio * (b.y - a.y);
}

function interpolateYToLine(anchors: ScrollAnchor[], y: number): number {
  if (anchors.length === 0) return 1;
  if (y <= anchors[0].y) return anchors[0].line;
  const last = anchors[anchors.length - 1];
  if (y >= last.y) return last.line;

  let lo = 0;
  let hi = anchors.length - 1;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1;
    if (anchors[mid].y <= y) lo = mid;
    else hi = mid;
  }
  const a = anchors[lo];
  const b = anchors[hi];
  const span = b.y - a.y;
  if (span <= 0) return a.line;
  const ratio = (y - a.y) / span;
  return a.line + ratio * (b.line - a.line);
}

export const MarkdownWorkspace: React.FC<MarkdownWorkspaceProps> = memo(
  ({
    lang,
    docId,
    filePath,
    content,
    viewMode,
    zoom,
    theme,
    searchQuery,
    diskChanged,
    jumpHeading,
    jumpLine,
    editorHandleRef,
    onChangeContent,
    onParsedMeta,
    onActiveHeadingChange,
    onReloadFromDisk,
    onDismissDiskChange,
    onOpenRelativePath,
    onNotify,
  }) => {
    const t = strings[lang];
    const previewScrollRef = useRef<HTMLDivElement | null>(null);
    const previewBodyRef = useRef<HTMLDivElement | null>(null);
    const splitWrapRef = useRef<HTMLDivElement | null>(null);
    const editorPaneRef = useRef<HTMLDivElement | null>(null);
    const [splitRatio, setSplitRatio] = useState(0.5);
    const [lightboxSrc, setLightboxSrc] = useState<{ src: string; alt: string } | null>(null);

    // Debounce preview re-parsing while typing in Split mode so Editor input & scrolling stay 60fps
    const [previewContent, setPreviewContent] = useState(content);
    const prevContextRef = useRef({ docId, viewMode });
    useEffect(() => {
      const ctxChanged =
        prevContextRef.current.docId !== docId || prevContextRef.current.viewMode !== viewMode;
      prevContextRef.current = { docId, viewMode };
      if (ctxChanged || viewMode !== "split") {
        setPreviewContent(content);
        return;
      }
      const timer = window.setTimeout(() => {
        setPreviewContent(content);
      }, 110);
      return () => window.clearTimeout(timer);
    }, [content, docId, viewMode]);

    const onParsedMetaRef = useRef(onParsedMeta);
    onParsedMetaRef.current = onParsedMeta;

    const parsed = useMemo(
      () => parseMarkdown(previewContent, docId),
      [previewContent, docId]
    );

    useEffect(() => {
      onParsedMetaRef.current(parsed.headings, parsed.stats, parsed.meta);
    }, [parsed]);

    const anchorsRef = useRef<ScrollAnchor[]>([]);
    const scrollDriverRef = useRef<"editor" | "preview" | null>(null);
    const driverTimerRef = useRef<number | null>(null);
    const isProgrammaticPreviewScrollRef = useRef(false);
    const previewScrollRafRef = useRef<number | null>(null);

    const claimDriver = useCallback((side: "editor" | "preview") => {
      scrollDriverRef.current = side;
      if (driverTimerRef.current !== null) {
        window.clearTimeout(driverTimerRef.current);
      }
      driverTimerRef.current = window.setTimeout(() => {
        scrollDriverRef.current = null;
        driverTimerRef.current = null;
      }, 140);
    }, []);

    useEffect(() => {
      return () => {
        if (driverTimerRef.current !== null) {
          window.clearTimeout(driverTimerRef.current);
        }
        if (previewScrollRafRef.current !== null) {
          cancelAnimationFrame(previewScrollRafRef.current);
        }
      };
    }, []);

    const previewLineCountRef = useRef(1);
    previewLineCountRef.current = parsed.stats.lineCount;

    const rebuildAnchors = useCallback(() => {
      const scroller = previewScrollRef.current;
      const bodyEl = previewBodyRef.current;
      if (!scroller || !bodyEl) {
        anchorsRef.current = [];
        return;
      }

      const scrollerRect = scroller.getBoundingClientRect();
      const scrollTop = scroller.scrollTop;
      const maxPreviewScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
      const els = Array.from(bodyEl.querySelectorAll<HTMLElement>("[data-source-line]"));

      const anchors: ScrollAnchor[] = [{ line: 1, y: 0 }];
      let lastLine = 1;
      let lastY = 0;

      for (const el of els) {
        const ln = parseInt(el.dataset.sourceLine || "0", 10);
        if (!Number.isFinite(ln) || ln <= 1 || ln <= lastLine) continue;
        const y = Math.max(
          lastY,
          Math.min(maxPreviewScroll, el.getBoundingClientRect().top - scrollerRect.top + scrollTop - 16)
        );
        anchors.push({ line: ln, y });
        lastLine = ln;
        lastY = y;
      }

      const endLine = Math.max(lastLine + 1, previewLineCountRef.current + 1);
      anchors.push({ line: endLine, y: Math.max(lastY, maxPreviewScroll) });
      anchorsRef.current = anchors;
    }, []);

    // Hydrate KaTeX & Mermaid + apply search marks whenever rendered HTML or theme changes
    useEffect(() => {
      const bodyEl = previewBodyRef.current;
      const scroller = previewScrollRef.current;
      if (!bodyEl || viewMode === "source") return;
      let cancelled = false;

      const savedScrollTop = scroller ? scroller.scrollTop : 0;
      bodyEl.innerHTML = parsed.html;
      if (scroller && viewMode === "split") {
        scroller.scrollTop = savedScrollTop;
      }
      rebuildAnchors();

      void (async () => {
        await hydrateRichBlocks(bodyEl, theme);
        if (cancelled) return;
        if (searchQuery.trim()) {
          const count = highlightSearchInDom(bodyEl, searchQuery);
          if (count > 0) {
            const firstHit = bodyEl.querySelector("mark.md-search-hit");
            firstHit?.scrollIntoView({ behavior: "smooth", block: "center" });
          }
        }
        rebuildAnchors();
      })();

      return () => {
        cancelled = true;
      };
    }, [parsed.html, theme, viewMode, searchQuery, rebuildAnchors]);

    // Keep anchor table accurate across split pane resizes, zoom changes, and async image loads
    useEffect(() => {
      if (viewMode === "source") return;
      const bodyEl = previewBodyRef.current;
      const scroller = previewScrollRef.current;
      if (!bodyEl || !scroller || typeof ResizeObserver === "undefined") return;

      let rafId: number | null = null;
      const schedule = () => {
        if (rafId !== null) return;
        rafId = requestAnimationFrame(() => {
          rafId = null;
          rebuildAnchors();
        });
      };

      const ro = new ResizeObserver(schedule);
      ro.observe(bodyEl);
      ro.observe(scroller);
      return () => {
        ro.disconnect();
        if (rafId !== null) cancelAnimationFrame(rafId);
      };
    }, [viewMode, zoom, rebuildAnchors]);

    // Jump to heading from LeftSidebar Outline
    useEffect(() => {
      if (!jumpHeading || viewMode === "source") return;
      const bodyEl = previewBodyRef.current;
      if (!bodyEl) return;
      const target = bodyEl.querySelector<HTMLElement>(`#${CSS.escape(jumpHeading.id)}`);
      if (target) {
        claimDriver("preview");
        target.scrollIntoView({ behavior: "smooth", block: "start" });
        if (viewMode === "split") {
          const lineAttr = parseInt(target.dataset.sourceLine || "0", 10);
          const fallback = parsed.headings.find((h) => h.id === jumpHeading.id)?.line ?? 0;
          const targetLine = lineAttr > 0 ? lineAttr : fallback;
          if (targetLine > 0) {
            editorHandleRef.current?.setScrollToFractionalLine(targetLine);
          }
        }
      }
    }, [jumpHeading, viewMode, parsed.headings, editorHandleRef, claimDriver]);

    // Jump to source line (from search match click or double-click)
    useEffect(() => {
      if (!jumpLine) return;
      if (viewMode !== "reader") {
        editorHandleRef.current?.scrollToLine(jumpLine.line);
      }
      if (viewMode !== "source" && previewBodyRef.current) {
        const blocks = Array.from(
          previewBodyRef.current.querySelectorAll<HTMLElement>("[data-source-line]")
        );
        let best: HTMLElement | null = null;
        for (const el of blocks) {
          const ln = parseInt(el.dataset.sourceLine || "0", 10);
          if (ln <= jumpLine.line) best = el;
          else break;
        }
        best?.scrollIntoView({ behavior: "smooth", block: "center" });
      }
    }, [jumpLine, viewMode, editorHandleRef]);

    // Close lightbox on Escape
    useEffect(() => {
      if (!lightboxSrc) return;
      const onKey = (e: KeyboardEvent) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          setLightboxSrc(null);
        }
      };
      window.addEventListener("keydown", onKey, true);
      return () => window.removeEventListener("keydown", onKey, true);
    }, [lightboxSrc]);

    const handleEditorScroll = useCallback(
      (payload: EditorScrollPayload) => {
        if (viewMode !== "split" || scrollDriverRef.current === "preview") return;
        const scroller = previewScrollRef.current;
        if (!scroller) return;

        claimDriver("editor");
        if (anchorsRef.current.length < 2) {
          rebuildAnchors();
        }
        const maxPreviewScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        let targetY = 0;

        if (payload.scrollTop <= 1) {
          targetY = 0;
        } else if (payload.maxScroll > 0 && payload.scrollTop >= payload.maxScroll - 2) {
          targetY = maxPreviewScroll;
        } else {
          targetY = Math.max(
            0,
            Math.min(maxPreviewScroll, interpolateLineToY(anchorsRef.current, payload.fracLine))
          );
        }

        if (Math.abs(scroller.scrollTop - targetY) < 0.5) return;
        isProgrammaticPreviewScrollRef.current = true;
        scroller.scrollTop = targetY;
        requestAnimationFrame(() => {
          isProgrammaticPreviewScrollRef.current = false;
        });
      },
      [viewMode, claimDriver, rebuildAnchors]
    );

    // Align panes automatically when entering Split mode from Reader or Source
    const prevModeForAlignRef = useRef<MdViewMode>(viewMode);
    useEffect(() => {
      const prevMode = prevModeForAlignRef.current;
      prevModeForAlignRef.current = viewMode;
      if (viewMode !== "split" || prevMode === "split") return;

      const raf = requestAnimationFrame(() => {
        if (prevMode === "reader") {
          const scroller = previewScrollRef.current;
          if (!scroller) return;
          rebuildAnchors();
          const st = scroller.scrollTop;
          const maxP = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
          if (st <= 1) {
            editorHandleRef.current?.setScrollToFractionalLine(1, "top");
          } else if (maxP > 0 && st >= maxP - 2) {
            editorHandleRef.current?.setScrollToFractionalLine(previewLineCountRef.current, "bottom");
          } else {
            editorHandleRef.current?.setScrollToFractionalLine(
              interpolateYToLine(anchorsRef.current, st)
            );
          }
        } else if (prevMode === "source") {
          const payload = editorHandleRef.current?.getScrollPayload();
          if (payload) {
            rebuildAnchors();
            handleEditorScroll(payload);
          }
        }
      });
      return () => cancelAnimationFrame(raf);
    }, [viewMode, rebuildAnchors, handleEditorScroll, editorHandleRef]);

    const handlePreviewScroll = useCallback(() => {
      if (previewScrollRafRef.current !== null) return;
      previewScrollRafRef.current = requestAnimationFrame(() => {
        previewScrollRafRef.current = null;
        const scroller = previewScrollRef.current;
        const bodyEl = previewBodyRef.current;
        if (!scroller || !bodyEl) return;

        // 1. Update scroll-spy active heading in Outline
        if (onActiveHeadingChange) {
          const headings = Array.from(
            bodyEl.querySelectorAll<HTMLElement>("h1[id], h2[id], h3[id], h4[id], h5[id], h6[id]")
          );
          if (headings.length > 0) {
            const topThreshold = scroller.getBoundingClientRect().top + 48;
            let activeId: string | null = headings[0].id;
            for (const h of headings) {
              if (h.getBoundingClientRect().top <= topThreshold) {
                activeId = h.id;
              } else {
                break;
              }
            }
            onActiveHeadingChange(activeId);
          }
        }

        // 2. Preview -> Editor sync in Split mode
        if (
          viewMode !== "split" ||
          isProgrammaticPreviewScrollRef.current ||
          scrollDriverRef.current === "editor"
        ) {
          return;
        }
        claimDriver("preview");
        if (anchorsRef.current.length < 2) {
          rebuildAnchors();
        }
        const scrollTop = scroller.scrollTop;
        const maxPreviewScroll = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        if (scrollTop <= 1) {
          editorHandleRef.current?.setScrollToFractionalLine(1, "top");
        } else if (maxPreviewScroll > 0 && scrollTop >= maxPreviewScroll - 2) {
          editorHandleRef.current?.setScrollToFractionalLine(previewLineCountRef.current, "bottom");
        } else {
          const fracLine = interpolateYToLine(anchorsRef.current, scrollTop);
          editorHandleRef.current?.setScrollToFractionalLine(fracLine);
        }
      });
    }, [viewMode, onActiveHeadingChange, claimDriver, rebuildAnchors, editorHandleRef]);

    const handlePreviewClick = useCallback(
      async (e: React.MouseEvent<HTMLDivElement>) => {
        const target = e.target as HTMLElement | null;
        if (!target) return;

        // 1. Interactive task checkbox
        if (target instanceof HTMLInputElement && target.classList.contains("md-task-cb")) {
          const line = parseInt(target.dataset.taskLine || "0", 10);
          if (line > 0) {
            const next = toggleTaskAtLine(content, line);
            if (next !== content) {
              onChangeContent(next);
            }
          }
          return;
        }

        // 2. Copy code block
        const copyCodeBtn = target.closest<HTMLButtonElement>(".md-code-copy");
        if (copyCodeBtn) {
          const wrap = copyCodeBtn.closest(".md-code-wrap");
          const codeText = wrap?.querySelector("pre code")?.textContent ?? "";
          if (codeText) {
            navigator.clipboard?.writeText(codeText).catch(() => {});
            const prev = copyCodeBtn.textContent;
            copyCodeBtn.textContent = t.mdCopiedBtn;
            window.setTimeout(() => {
              copyCodeBtn.textContent = prev || "Copy";
            }, 1400);
            onNotify(t.toastCopiedText(codeText.length));
          }
          return;
        }

        // 3. Copy table as TSV
        const copyTableBtn = target.closest<HTMLButtonElement>(".md-table-copy");
        if (copyTableBtn) {
          const table = copyTableBtn.closest(".md-table-wrap")?.querySelector("table");
          if (table) {
            const tsv = Array.from(table.querySelectorAll("tr"))
              .map((tr) =>
                Array.from(tr.querySelectorAll("th, td"))
                  .map((cell) => (cell.textContent ?? "").replace(/\s+/g, " ").trim())
                  .join("\t")
              )
              .join("\n");
            navigator.clipboard?.writeText(tsv).catch(() => {});
            const prev = copyTableBtn.textContent;
            copyTableBtn.textContent = t.mdCopiedBtn;
            window.setTimeout(() => {
              copyTableBtn.textContent = prev || "Copy TSV";
            }, 1400);
            onNotify(t.mdToastTableCopied);
          }
          return;
        }

        // 4. Smart links
        const anchor = target.closest<HTMLAnchorElement>("a[href]");
        if (anchor) {
          e.preventDefault();
          const href = (anchor.getAttribute("href") || "").trim();
          if (!href) return;
          if (href.startsWith("#")) {
            const id = decodeURIComponent(href.slice(1));
            const dest = previewBodyRef.current?.querySelector<HTMLElement>(`#${CSS.escape(id)}`);
            dest?.scrollIntoView({ behavior: "smooth", block: "start" });
            return;
          }
          const lower = href.toLowerCase();
          if (
            lower.startsWith("http://") ||
            lower.startsWith("https://") ||
            lower.startsWith("mailto:")
          ) {
            try {
              await mdApi.openExternalUrl(href);
            } catch (err) {
              onNotify(t.errGeneric(String(err)));
            }
            return;
          }
          if (/\.(md|markdown|pdf)(?:[#?].*)?$/i.test(href)) {
            const cleanRel = href.split(/[?#]/)[0];
            try {
              const absPath = await mdApi.resolveRelativeDocPath(docId, cleanRel);
              onOpenRelativePath(absPath);
            } catch (err) {
              onNotify(t.errOpen(String(err)));
            }
          }
          return;
        }

        // 5. Image Lightbox
        if (target instanceof HTMLImageElement) {
          setLightboxSrc({ src: target.src, alt: target.alt || filePath || "" });
        }
      },
      [content, docId, filePath, onChangeContent, onNotify, onOpenRelativePath, t]
    );

    const handlePreviewDoubleClick = useCallback(
      (e: React.MouseEvent<HTMLDivElement>) => {
        if (viewMode !== "split") return;
        const target = e.target as HTMLElement | null;
        const block = target?.closest<HTMLElement>("[data-source-line]");
        const line = parseInt(block?.dataset.sourceLine || "0", 10);
        if (line > 0) {
          editorHandleRef.current?.scrollToLine(line);
          editorHandleRef.current?.focus();
        }
      },
      [viewMode, editorHandleRef]
    );

    const startSplitResize = useCallback(
      (e: React.MouseEvent<HTMLDivElement>) => {
        e.preventDefault();
        const wrap = splitWrapRef.current;
        const edPane = editorPaneRef.current;
        if (!wrap || !edPane) return;
        document.body.style.cursor = "col-resize";
        let latestRatio = splitRatio;
        let rafId: number | null = null;

        const onMove = (ev: MouseEvent) => {
          const rect = wrap.getBoundingClientRect();
          if (rect.width <= 0) return;
          latestRatio = Math.max(0.25, Math.min(0.75, (ev.clientX - rect.left) / rect.width));
          if (rafId !== null) return;
          rafId = requestAnimationFrame(() => {
            rafId = null;
            edPane.style.width = `${latestRatio * 100}%`;
          });
        };
        const onUp = () => {
          if (rafId !== null) cancelAnimationFrame(rafId);
          document.body.style.cursor = "";
          window.removeEventListener("mousemove", onMove);
          window.removeEventListener("mouseup", onUp);
          setSplitRatio(latestRatio);
          requestAnimationFrame(rebuildAnchors);
        };
        window.addEventListener("mousemove", onMove);
        window.addEventListener("mouseup", onUp);
      },
      [splitRatio, rebuildAnchors]
    );

    const fontPx = Math.round(15 * zoom);
    const editorFontPx = Math.max(11, Math.round(14 * Math.min(zoom, 1.5)));

    return (
      <div className="md-workspace-root">
        {diskChanged && (
          <div className="md-disk-banner">
            <div className="md-disk-banner-msg">
              <RefreshCw size={14} />
              <span>{t.mdDiskChangedBanner}</span>
            </div>
            <div className="md-disk-banner-actions">
              <button type="button" className="primary-btn" onClick={onReloadFromDisk}>
                {t.mdReloadBtn}
              </button>
              <button type="button" className="secondary-btn" onClick={onDismissDiskChange}>
                {t.mdIgnoreBtn}
              </button>
            </div>
          </div>
        )}

        <div ref={splitWrapRef} className={`md-split-wrap mode-${viewMode}`}>
          {viewMode !== "reader" && (
            <div
              ref={editorPaneRef}
              className="md-editor-pane"
              style={viewMode === "split" ? { width: `${splitRatio * 100}%` } : { flex: 1 }}
            >
              <MarkdownEditor
                ref={(inst) => {
                  editorHandleRef.current = inst;
                }}
                value={content}
                theme={theme}
                fontSizePx={editorFontPx}
                onChange={onChangeContent}
                onEditorScroll={handleEditorScroll}
                onUserScrollIntent={() => claimDriver("editor")}
              />
            </div>
          )}

          {viewMode === "split" && (
            <div className="sidebar-resizer" onMouseDown={startSplitResize} />
          )}

          {viewMode !== "source" && (
            <div
              ref={previewScrollRef}
              className="md-preview-scroll"
              style={{ flex: 1 }}
              onScroll={handlePreviewScroll}
              onWheel={() => claimDriver("preview")}
              onMouseDown={() => claimDriver("preview")}
              onTouchStart={() => claimDriver("preview")}
            >
              <div
                className="md-preview-sheet"
                style={{ fontSize: `${fontPx}px` }}
                onClick={(e) => void handlePreviewClick(e)}
                onDoubleClick={handlePreviewDoubleClick}
              >
                {Object.keys(parsed.meta).length > 0 && (
                  <div className="md-frontmatter-card">
                    {Object.entries(parsed.meta).map(([k, v]) => (
                      <span key={k} className="md-fm-chip">
                        <strong>{k}:</strong> {v}
                      </span>
                    ))}
                  </div>
                )}
                <div ref={previewBodyRef} className="md-preview-body" />
              </div>
            </div>
          )}
        </div>

        {lightboxSrc && (
          <div className="md-lightbox" onClick={() => setLightboxSrc(null)}>
            <div className="md-lightbox-inner" onClick={(e) => e.stopPropagation()}>
              <button
                type="button"
                className="md-lightbox-close"
                onClick={() => setLightboxSrc(null)}
                title={t.close}
              >
                <X size={18} />
              </button>
              <img src={lightboxSrc.src} alt={lightboxSrc.alt} />
              {lightboxSrc.alt && <div className="md-lightbox-caption">{lightboxSrc.alt}</div>}
            </div>
          </div>
        )}
      </div>
    );
  }
);

MarkdownWorkspace.displayName = "MarkdownWorkspace";
