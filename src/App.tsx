import React, {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CheckCircle2,
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  FilePlus2,
  FileText,
  Files,
  FolderOpen,
  GalleryVertical,
  Grid3x3,
  Magnet,
  Maximize,
  Maximize2,
  Minimize2,
  Minus,
  Moon,
  PanelLeft,
  PanelRight,
  Plus,
  Printer,
  Redo2,
  Ruler,
  Save,
  SaveAll,
  Search,
  ShieldAlert,
  Sun,
  Undo2,
  X,
  XCircle,
} from "lucide-react";
import { isImagePath, pdfApi } from "./api/pdfApi";
import { isMarkdownPath, isSupportedDocPath, mdApi } from "./api/mdApi";
import { evictDocRenderCache } from "./api/renderCache";
import { FileBackstage } from "./components/FileBackstage";
import { AlreadyOpenDialog, CloseTabsDialog, UnsavedDialog } from "./components/CloseDialogs";
import {
  UpdateConfirmModal,
  UpdateNotice,
  UpdatePill,
  useUpdateController,
} from "./components/UpdateUi";
import { useHandoff, type HandoffSnapshot } from "./components/useHandoff";
import { useQuietInstall } from "./components/useQuietInstall";
import { LeftSidebar } from "./components/LeftSidebar";
import { OrganizeStudio } from "./components/OrganizeStudio";
import { CombinePagesStudio } from "./components/CombinePagesStudio";
import { MergeFilesStudio } from "./components/MergeFilesStudio";
import { sortPathsByName } from "./utils/fileOrder";
import { PageCanvas } from "./components/PageCanvas";
import { PrintModal } from "./components/PrintModal";
import { Ribbon } from "./components/Ribbon";
import { RightInspector } from "./components/RightInspector";
import { SignSecurityModal } from "./components/SignSecurityModal";
import { ToolModals } from "./components/ToolModals";
import { ScanCleanModal } from "./components/ScanCleanModal";
import { PhotoScanModal } from "./components/PhotoScanModal";
import { BlankPagesModal } from "./components/BlankPagesModal";
import { strings, type Lang } from "./i18n/vi";
import type { MarkdownEditorHandle, MdFormatKind } from "./markdown/MarkdownEditor";
import type { MdDocStats } from "./markdown/mdParser";
import { MarkdownRibbon } from "./markdown/MarkdownRibbon";
import "./markdown/markdown.css";
import { nextRulerUnit } from "./utils/rulerMath";
import { initUnifiedTooltips } from "./utils/tooltip";

// The Markdown editor is most of the app's script and most sessions only open PDFs.
const MarkdownWorkspace = lazy(() =>
  import("./markdown/MarkdownWorkspace").then((m) => ({ default: m.MarkdownWorkspace }))
);
const MarkdownExportModal = lazy(() =>
  import("./markdown/MarkdownExportModal").then((m) => ({ default: m.MarkdownExportModal }))
);
import type {
  AnnotationInfo,
  AnnotTool,
  BookmarkNode,
  CreateAnnotationReq,
  DefaultPdfAppStatus,
  DocInfo,
  DocKind,
  DocSearchResult,
  FontFamilyInfo,
  ImportedTabPayload,
  InsertShapeReq,
  InteractionMode,
  MdDocInfo,
  MdHeadingItem,
  MdViewMode,
  MeasurementItem,
  MeasureTool,
  MeasureUnit,
  ModalKind,
  NormRect,
  ObjectStyleExtReq,
  PageGuide,
  PageObjectInfo,
  ParagraphInfo,
  PdfSignatureStatus,
  PeerWindowTarget,
  RecentFileEntry,
  ReplaceParagraphReq,
  ResumeTab,
  RibbonTab,
  RulerUnit,
  ScrollMode,
  SearchMatch,
  SearchScope,
  SearchSuggestion,
  ShapeTextSpec,
  ViewportSlice,
  ViewportTracker,
} from "./types";

interface TabState {
  kind: DocKind;
  doc: DocInfo;
  currentPage: number;
  zoom: number;
  bookmarks: BookmarkNode[];
  signatures: PdfSignatureStatus[];
  sigBannerDismissed?: boolean;
  pageRevisions: Record<number, number>;
  globalRenderRev: number;
  searchQuery: string;
  searchMatches: SearchMatch[];
  md?: MdDocInfo;
  mdViewMode?: MdViewMode;
  mdHeadings?: MdHeadingItem[];
  mdStats?: MdDocStats;
  mdMeta?: Record<string, string>;
  mdDiskChanged?: boolean;
  mdActiveHeadingId?: string | null;
  guides?: PageGuide[];
}

function mdInfoToDocShim(info: MdDocInfo, prev?: DocInfo): DocInfo {
  return {
    doc_id: info.doc_id,
    file_path: info.file_path,
    file_name: info.file_name,
    page_count: 1,
    pages: prev?.pages ?? [{ index: 0, width_pt: 595.28, height_pt: 841.89, rotation: 0 }],
    dirty: info.dirty,
    can_undo: false,
    can_redo: false,
    revision: info.revision,
  };
}

/** The left panel starts as narrow as it can be dragged (`min-width` of `.sidebar-left`). */
const LEFT_PANEL_MIN = 200;
/** Narrower than this, the details of a signature no longer read well. */
const SIGNATURES_PANEL_WIDTH = 288;

export const App: React.FC = () => {
  const [lang, setLang] = useState<Lang>(() => {
    try {
      return localStorage.getItem("rustpdf_lang") === "vi" ? "vi" : "en";
    } catch {
      return "en";
    }
  });
  const [theme, setTheme] = useState<"light" | "dark">(() => {
    try {
      return localStorage.getItem("rustpdf_theme") === "dark" ? "dark" : "light";
    } catch {
      return "light";
    }
  });
  const userTouchedPrefsRef = useRef({ theme: false, lang: false });
  const [tabs, setTabs] = useState<TabState[]>([]);
  const [activeDocId, setActiveDocId] = useState<string | null>(null);
  /** The files the app was started with are still being opened: the start page must not flash up. */
  const [launching, setLaunching] = useState(true);
  const [ribbonTab, setRibbonTab] = useState<RibbonTab>("home");
  const [ribbonCollapsed, setRibbonCollapsed] = useState(false);
  const [isMaximized, setIsMaximized] = useState(false);
  const [fileMenuOpen, setFileMenuOpen] = useState(false);
  const [mode, setMode] = useState<InteractionMode>("view");
  const [modal, setModal] = useState<ModalKind>(null);
  const [combineInitialDocId, setCombineInitialDocId] = useState<string | null>(null);
  const [photoScanDrop, setPhotoScanDrop] = useState<{ paths: string[]; seq: number } | null>(null);
  const photoScanDropSeqRef = useRef(0);
  const [fonts, setFonts] = useState<FontFamilyInfo[]>([]);

  const [objects, setObjects] = useState<PageObjectInfo[]>([]);
  const [paragraphs, setParagraphs] = useState<ParagraphInfo[]>([]);
  const [reflowView, setReflowView] = useState(false);
  const [selectedObjIndex, setSelectedObjIndex] = useState<number | null>(null);
  const [selectedObjIndices, setSelectedObjIndices] = useState<number[]>([]);
  const selectedObjIndexRef = useRef<number | null>(null);
  selectedObjIndexRef.current = selectedObjIndex;
  const selectedObjIndicesRef = useRef<number[]>([]);
  selectedObjIndicesRef.current = selectedObjIndices;
  const pendingObjSelectRef = useRef<"last_path" | "front" | "back" | { slot: number } | null>(null);

  const selectObjects = useCallback((indices: number[]) => {
    const uniq = Array.from(new Set(indices)).sort((a, b) => a - b);
    setSelectedObjIndices(uniq);
    setSelectedObjIndex(uniq.length > 0 ? uniq[uniq.length - 1] : null);
  }, []);

  const selectSingleObj = useCallback(
    (idx: number | null) => {
      selectObjects(idx === null ? [] : [idx]);
    },
    [selectObjects]
  );
  const [cropRect, setCropRect] = useState<NormRect>({ x: 0.06, y: 0.06, w: 0.88, h: 0.88 });
  const [toast, setToast] = useState<string | null>(null);
  const [isDraggingFile, setIsDraggingFile] = useState(false);
  const [mergeDrop, setMergeDrop] = useState<{ paths: string[]; seq: number } | null>(null);
  const mergeDropSeqRef = useRef(0);

  // Recent files
  const [recentFiles, setRecentFiles] = useState<RecentFileEntry[]>(() => {
    try {
      const raw = localStorage.getItem("rustpdf_recent_files");
      return raw ? (JSON.parse(raw) as RecentFileEntry[]) : [];
    } catch {
      return [];
    }
  });

  // Annotations & CAD Measurement
  const [annotTool, setAnnotTool] = useState<AnnotTool>("highlight");
  const [annotColor, setAnnotColor] = useState<string>("#ffea00");
  const [annotStrokeWidth, setAnnotStrokeWidth] = useState<number>(2);
  const [stampRemoveWhiteBg, setStampRemoveWhiteBg] = useState<boolean>(true);
  const [stampWhiteThreshold, setStampWhiteThreshold] = useState<number>(230);
  const [pageAnnotations, setPageAnnotations] = useState<AnnotationInfo[]>([]);
  const [selectedAnnotIndex, setSelectedAnnotIndex] = useState<number | null>(null);
  const [pendingRedactions, setPendingRedactions] = useState<
    { pageIndex: number; rect: NormRect }[]
  >([]);
  const [redactFill, setRedactFill] = useState<"black" | "white">("black");
  const [activeStampSource, setActiveStampSource] = useState<{
    imagePath: string | null;
    pngBytes: number[] | null;
  } | null>(null);

  const [measureTool, setMeasureTool] = useState<MeasureTool>("distance");
  const [measureScaleRatio, setMeasureScaleRatio] = useState<number>(100);
  const [measureUnit, setMeasureUnit] = useState<MeasureUnit>("m");
  const [calibratingScale, setCalibratingScale] = useState<boolean>(false);
  const [calibratedMmPerPt, setCalibratedMmPerPt] = useState<number | null>(null);
  const [measurements, setMeasurements] = useState<MeasurementItem[]>([]);

  const scrollSeqRef = useRef(0);
  const [scrollRequest, setScrollRequest] = useState<{ page: number; seq: number } | null>(null);
  const fitSeqRef = useRef(0);
  const [fitRequest, setFitRequest] = useState<{ kind: "page" | "width"; seq: number } | null>(null);

  const [scrollMode, setScrollMode] = useState<ScrollMode>("continuous");
  const [showRulers, setShowRulers] = useState<boolean>(() => {
    try {
      return localStorage.getItem("rustpdf.showRulers") === "1";
    } catch {
      return false;
    }
  });
  const [showGrid, setShowGrid] = useState<boolean>(() => {
    try {
      return localStorage.getItem("rustpdf.showGrid") === "1";
    } catch {
      return false;
    }
  });
  const [snapToGrid, setSnapToGrid] = useState<boolean>(() => {
    try {
      return localStorage.getItem("rustpdf.snapToGrid") === "1";
    } catch {
      return false;
    }
  });
  const [rulerUnit, setRulerUnit] = useState<RulerUnit>(() => {
    try {
      const saved = localStorage.getItem("rustpdf.rulerUnit");
      if (saved === "mm" || saved === "cm" || saved === "in" || saved === "pt") {
        return saved;
      }
    } catch {}
    return "mm";
  });

  useEffect(() => {
    try {
      localStorage.setItem("rustpdf.showRulers", showRulers ? "1" : "0");
    } catch {}
  }, [showRulers]);

  useEffect(() => {
    try {
      localStorage.setItem("rustpdf.showGrid", showGrid ? "1" : "0");
    } catch {}
  }, [showGrid]);

  useEffect(() => {
    try {
      localStorage.setItem("rustpdf.snapToGrid", snapToGrid ? "1" : "0");
    } catch {}
  }, [snapToGrid]);

  useEffect(() => {
    try {
      localStorage.setItem("rustpdf.rulerUnit", rulerUnit);
    } catch {}
  }, [rulerUnit]);

  const handleAddGuide = useCallback((guide: Omit<PageGuide, "id">) => {
    const docId = activeTabRef.current?.doc.doc_id;
    if (!docId) return;
    const id = `guide-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setTabs((prev) =>
      prev.map((tb) =>
        tb.doc.doc_id === docId
          ? { ...tb, guides: [...(tb.guides ?? []), { ...guide, id }] }
          : tb
      )
    );
  }, []);

  const handleUpdateGuide = useCallback((id: string, posNorm: number) => {
    const docId = activeTabRef.current?.doc.doc_id;
    if (!docId) return;
    setTabs((prev) =>
      prev.map((tb) =>
        tb.doc.doc_id === docId
          ? {
              ...tb,
              guides: (tb.guides ?? []).map((g) => (g.id === id ? { ...g, posNorm } : g)),
            }
          : tb
      )
    );
  }, []);

  const handleDeleteGuide = useCallback((id: string) => {
    const docId = activeTabRef.current?.doc.doc_id;
    if (!docId) return;
    setTabs((prev) =>
      prev.map((tb) =>
        tb.doc.doc_id === docId
          ? { ...tb, guides: (tb.guides ?? []).filter((g) => g.id !== id) }
          : tb
      )
    );
  }, []);

  const handleClearPageGuides = useCallback((pIdx: number) => {
    const docId = activeTabRef.current?.doc.doc_id;
    if (!docId) return;
    setTabs((prev) =>
      prev.map((tb) =>
        tb.doc.doc_id === docId
          ? { ...tb, guides: (tb.guides ?? []).filter((g) => g.pageIndex !== pIdx) }
          : tb
      )
    );
  }, []);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [presentHudVisible, setPresentHudVisible] = useState(true);
  const preFullscreenRef = useRef<{
    scrollMode: ScrollMode;
    zoom: number;
    leftOpen: boolean;
    rightOpen: boolean;
    mode: InteractionMode;
    reflowView: boolean;
  } | null>(null);
  const hudTimerRef = useRef<number | null>(null);
  const fsFitTimersRef = useRef<number[]>([]);
  const [leftOpen, setLeftOpen] = useState(true);
  const [leftWidth, setLeftWidth] = useState(LEFT_PANEL_MIN);
  const leftTabSeqRef = useRef(0);
  const [leftRequestedTab, setLeftRequestedTab] = useState<{
    tab: "thumbs" | "bookmarks" | "signatures";
    seq: number;
  } | null>(null);
  const [focusedSigIndex, setFocusedSigIndex] = useState<number | null>(null);
  const [rightOpen, setRightOpen] = useState(false);
  const [rightWidth, setRightWidth] = useState(312);
  const [pageInput, setPageInput] = useState("1");
  const workspaceRef = useRef<HTMLDivElement | null>(null);
  const mdEditorRef = useRef<MarkdownEditorHandle | null>(null);
  const mdJumpSeqRef = useRef(0);
  const [mdJumpHeading, setMdJumpHeading] = useState<{ id: string; seq: number } | null>(null);
  const [mdJumpLine, setMdJumpLine] = useState<{ line: number; seq: number } | null>(null);
  const [mdConvertingPdf, setMdConvertingPdf] = useState(false);
  const mdSyncTimersRef = useRef<Map<string, number>>(new Map());

  useEffect(() => {
    const el = workspaceRef.current;
    if (!el) return;
    el.style.setProperty("--left-sidebar-w", `${leftWidth}px`);
    el.style.setProperty("--right-sidebar-w", `${rightWidth}px`);
  }, [leftWidth, rightWidth, activeDocId]);

  const viewportStateRef = useRef<ViewportSlice>({
    startPage: 0,
    startFrac: 0,
    endPage: 0,
    endFrac: 1,
  });
  const viewportListenersRef = useRef<Set<(s: ViewportSlice) => void>>(new Set());
  const viewportScrubListenersRef = useRef<
    Set<(pageIndex: number, fracInPage: number) => void>
  >(new Set());
  const viewportTrackerRef = useRef<ViewportTracker>({
    getCurrent: () => viewportStateRef.current,
    emit: (slice) => {
      viewportStateRef.current = slice;
      viewportListenersRef.current.forEach((fn) => fn(slice));
    },
    subscribe: (fn) => {
      viewportListenersRef.current.add(fn);
      return () => {
        viewportListenersRef.current.delete(fn);
      };
    },
    scrubTo: (pageIndex, fracInPage) => {
      viewportScrubListenersRef.current.forEach((fn) => fn(pageIndex, fracInPage));
    },
    subscribeScrub: (fn) => {
      viewportScrubListenersRef.current.add(fn);
      return () => {
        viewportScrubListenersRef.current.delete(fn);
      };
    },
  });

  const [passwordPrompt, setPasswordPrompt] = useState<{
    path: string;
    value: string;
    error?: string;
  } | null>(null);
  const [alwaysCloseAll, setAlwaysCloseAll] = useState<boolean>(() => {
    try {
      return localStorage.getItem("rustpdf_always_close_all") === "1";
    } catch {
      return false;
    }
  });
  const [defaultPdfStatus, setDefaultPdfStatus] = useState<DefaultPdfAppStatus | null>(null);
  const [hideDefaultBanner, setHideDefaultBanner] = useState<boolean>(() => {
    try {
      return localStorage.getItem("rustpdf_hide_default_banner") === "1";
    } catch {
      return false;
    }
  });
  const [closePrompt, setClosePrompt] = useState<{
    kind: "unsaved" | "multi";
    targetDocIds: string[];
    dirtyNames: string[];
    isAppExit: boolean;
  } | null>(null);
  const [dupOpenPrompt, setDupOpenPrompt] = useState<{
    existingDocId: string;
    fileName: string;
    path: string;
  } | null>(null);
  const [tabContextMenu, setTabContextMenu] = useState<{
    docId: string;
    x: number;
    y: number;
  } | null>(null);
  const tabContextMenuRef = useRef<HTMLDivElement | null>(null);
  const docTabsBarRef = useRef<HTMLDivElement | null>(null);
  const docTabsRef = useRef<HTMLDivElement | null>(null);
  const suppressNextClickRef = useRef(false);
  const [tabDrag, setTabDrag] = useState<{
    docId: string;
    fileName: string;
    dirty: boolean;
    sourceIndex: number;
    targetIndex: number;
    clientX: number;
    clientY: number;
    isDetaching: boolean;
    mergeTarget: PeerWindowTarget | null;
  } | null>(null);
  const [dockPreview, setDockPreview] = useState<{ active: boolean; tabCount: number } | null>(null);
  const [windowMergeHover, setWindowMergeHover] = useState<{
    active: boolean;
    tabCount: number;
  } | null>(null);

  // Smart Bilingual Search (Current Document vs All Open Tabs, OCR & Fuzzy Suggestions)
  const [searchScope, setSearchScope] = useState<SearchScope>("current");
  const [globalSearchQuery, setGlobalSearchQuery] = useState<string>("");
  const [searchBusy, setSearchBusy] = useState(false);
  const [searchSuggestions, setSearchSuggestions] = useState<SearchSuggestion[]>([]);
  const [searchOcrPages, setSearchOcrPages] = useState<number>(0);
  const [searchAllResults, setSearchAllResults] = useState<DocSearchResult[]>([]);

  const t = strings[lang];
  const tRef = useRef(t);
  tRef.current = t;

  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  const activeTab = tabs.find((x) => x.doc.doc_id === activeDocId) ?? null;
  const activeTabRef = useRef(activeTab);
  activeTabRef.current = activeTab;
  const activeSearchQuery =
    searchScope === "all" ? globalSearchQuery : activeTab?.searchQuery ?? "";
  const activeSearchMatches = activeTab?.searchMatches ?? [];
  const searchScopeRef = useRef<SearchScope>(searchScope);
  searchScopeRef.current = searchScope;
  const alwaysCloseAllRef = useRef(alwaysCloseAll);
  alwaysCloseAllRef.current = alwaysCloseAll;

  // Keep per-tab search state cleanly isolated when switching tabs in Current File scope
  useEffect(() => {
    if (searchScope !== "current") return;
    if (!activeTab?.searchQuery?.trim()) {
      setSearchSuggestions([]);
      setSearchOcrPages(0);
    }
  }, [activeDocId, searchScope, activeTab?.searchQuery]);

  useEffect(() => {
    try {
      localStorage.setItem("rustpdf_always_close_all", alwaysCloseAll ? "1" : "0");
    } catch {}
  }, [alwaysCloseAll]);

  useEffect(() => {
    if (!tabContextMenu) return;
    const closeMenu = () => setTabContextMenu(null);
    window.addEventListener("click", closeMenu);
    window.addEventListener("blur", closeMenu);
    return () => {
      window.removeEventListener("click", closeMenu);
      window.removeEventListener("blur", closeMenu);
    };
  }, [tabContextMenu]);

  useLayoutEffect(() => {
    if (!tabContextMenu) return;
    const menuEl = tabContextMenuRef.current;
    if (!menuEl) return;
    const rect = menuEl.getBoundingClientRect();
    const clampedX = Math.max(8, Math.min(tabContextMenu.x, window.innerWidth - rect.width - 8));
    const clampedY = Math.max(8, Math.min(tabContextMenu.y, window.innerHeight - rect.height - 8));
    if (Math.abs(clampedX - tabContextMenu.x) >= 1 || Math.abs(clampedY - tabContextMenu.y) >= 1) {
      setTabContextMenu((prev) =>
        prev ? { ...prev, x: Math.round(clampedX), y: Math.round(clampedY) } : null
      );
    }
  }, [tabContextMenu]);

  useEffect(() => {
    if (activeTab) {
      setPageInput(String(activeTab.currentPage + 1));
    }
  }, [activeTab?.currentPage, activeTab?.doc.doc_id]);

  const setVisiblePage = useCallback(
    (idx: number) => {
      if (!activeDocId) return;
      setTabs((prev) =>
        prev.map((tb) => {
          if (tb.doc.doc_id !== activeDocId) return tb;
          const clamped = Math.max(0, Math.min(tb.doc.page_count - 1, idx));
          return tb.currentPage === clamped ? tb : { ...tb, currentPage: clamped };
        })
      );
    },
    [activeDocId]
  );

  const jumpToPage = useCallback(
    (idx: number) => {
      if (!activeDocId) return;
      const cur = activeTabRef.current;
      if (cur?.kind === "markdown") {
        setMdJumpLine({ line: Math.max(1, idx + 1), seq: ++mdJumpSeqRef.current });
        return;
      }
      let clampedTarget = idx;
      setTabs((prev) =>
        prev.map((tb) => {
          if (tb.doc.doc_id !== activeDocId) return tb;
          clampedTarget = Math.max(0, Math.min(tb.doc.page_count - 1, idx));
          return tb.currentPage === clampedTarget ? tb : { ...tb, currentPage: clampedTarget };
        })
      );
      setScrollRequest({ page: Math.max(0, clampedTarget), seq: ++scrollSeqRef.current });
    },
    [activeDocId]
  );

  const triggerFit = useCallback((kind: "page" | "width") => {
    setFitRequest({ kind, seq: ++fitSeqRef.current });
  }, []);

  const refreshTabSignatures = useCallback((docId: string) => {
    pdfApi
      .verifyPdfSignatures(docId)
      .then((sigs) => {
        setTabs((prev) =>
          prev.map((tb) =>
            tb.doc.doc_id === docId ? { ...tb, signatures: sigs } : tb
          )
        );
      })
      .catch(() => {});
  }, []);

  const refreshTabBookmarks = useCallback((docId: string) => {
    pdfApi
      .getBookmarks(docId)
      .then((bookmarks) => {
        setTabs((prev) =>
          prev.map((tb) =>
            tb.doc.doc_id === docId ? { ...tb, bookmarks } : tb
          )
        );
      })
      .catch(() => {});
  }, []);

  const handleInspectSignature = useCallback((_sig: PdfSignatureStatus, idx: number) => {
    setFocusedSigIndex(idx);
    setModal("verify_sig");
  }, []);

  const toastTimerRef = useRef<number | undefined>(undefined);
  const notify = useCallback((msg: string) => {
    window.clearTimeout(toastTimerRef.current);
    setToast(msg);
    toastTimerRef.current = window.setTimeout(() => setToast(null), 3200);
  }, []);

  const bumpPresentHud = useCallback(() => {
    setPresentHudVisible(true);
    if (hudTimerRef.current !== null) {
      window.clearTimeout(hudTimerRef.current);
    }
    hudTimerRef.current = window.setTimeout(() => {
      setPresentHudVisible(false);
    }, 2600);
  }, []);

  const enterFullscreen = useCallback(async () => {
    const curTab = activeTabRef.current;
    if (!curTab) return;
    if (!preFullscreenRef.current) {
      preFullscreenRef.current = {
        scrollMode,
        zoom: curTab.zoom,
        leftOpen,
        rightOpen,
        mode,
        reflowView,
      };
    }
    setFileMenuOpen(false);
    setTabContextMenu(null);
    setModal(null);
    setReflowView(false);
    setMode("view");
    setScrollMode("single");
    setIsFullscreen(true);
    bumpPresentHud();
    notify(tRef.current.presentHintToast);

    const hasTauriInvoke =
      typeof window !== "undefined" &&
      typeof (window as unknown as { __TAURI_INTERNALS__?: { invoke?: unknown } })
        .__TAURI_INTERNALS__?.invoke === "function";
    if (hasTauriInvoke) {
      try {
        await getCurrentWindow().setFullscreen(true);
      } catch {
        // Fallback ignored in mock/browser
      }
    } else if (typeof document !== "undefined" && document.documentElement.requestFullscreen) {
      try {
        await document.documentElement.requestFullscreen();
      } catch {
        // Ignore user-gesture or unsupported restrictions
      }
    }

    fsFitTimersRef.current.forEach((id) => window.clearTimeout(id));
    fsFitTimersRef.current = [
      window.setTimeout(() => triggerFit("page"), 80),
      window.setTimeout(() => triggerFit("page"), 260),
    ];
  }, [scrollMode, leftOpen, rightOpen, mode, reflowView, bumpPresentHud, notify, triggerFit]);

  const exitFullscreen = useCallback(async () => {
    const snap = preFullscreenRef.current;
    preFullscreenRef.current = null;
    fsFitTimersRef.current.forEach((id) => window.clearTimeout(id));
    fsFitTimersRef.current = [];
    if (hudTimerRef.current !== null) {
      window.clearTimeout(hudTimerRef.current);
      hudTimerRef.current = null;
    }
    setIsFullscreen(false);
    setPresentHudVisible(true);

    const hasTauriInvoke =
      typeof window !== "undefined" &&
      typeof (window as unknown as { __TAURI_INTERNALS__?: { invoke?: unknown } })
        .__TAURI_INTERNALS__?.invoke === "function";
    if (hasTauriInvoke) {
      try {
        await getCurrentWindow().setFullscreen(false);
      } catch {
        // Ignore in mock/browser
      }
    } else if (typeof document !== "undefined" && document.fullscreenElement && document.exitFullscreen) {
      try {
        await document.exitFullscreen();
      } catch {
        // Ignore
      }
    }

    if (snap) {
      setScrollMode(snap.scrollMode);
      setLeftOpen(snap.leftOpen);
      setRightOpen(snap.rightOpen);
      setMode(snap.mode);
      setReflowView(snap.reflowView);
      const docId = activeTabRef.current?.doc.doc_id;
      if (docId) {
        setTabs((prev) =>
          prev.map((tb) => (tb.doc.doc_id === docId ? { ...tb, zoom: snap.zoom } : tb))
        );
      }
    }
  }, []);

  const toggleFullscreen = useCallback(async () => {
    if (isFullscreen) {
      await exitFullscreen();
    } else {
      await enterFullscreen();
    }
  }, [isFullscreen, enterFullscreen, exitFullscreen]);

  // Auto-hide Presentation HUD after inactivity; refit slide on window resize; exit if doc closed
  useEffect(() => {
    if (!isFullscreen) return;
    if (!activeTab) {
      void exitFullscreen();
      return;
    }
    const onMove = () => bumpPresentHud();
    const onResize = () => triggerFit("page");
    const onFsChange = () => {
      if (
        typeof document !== "undefined" &&
        !document.fullscreenElement &&
        !(
          typeof window !== "undefined" &&
          typeof (window as unknown as { __TAURI_INTERNALS__?: { invoke?: unknown } })
            .__TAURI_INTERNALS__?.invoke === "function"
        )
      ) {
        void exitFullscreen();
      }
    };
    window.addEventListener("mousemove", onMove, { passive: true });
    window.addEventListener("resize", onResize);
    document.addEventListener("fullscreenchange", onFsChange);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("resize", onResize);
      document.removeEventListener("fullscreenchange", onFsChange);
      if (hudTimerRef.current !== null) {
        window.clearTimeout(hudTimerRef.current);
        hudTimerRef.current = null;
      }
    };
  }, [isFullscreen, activeTab, bumpPresentHud, triggerFit, exitFullscreen]);

  useEffect(() => {
    document.documentElement.lang = lang;
    try {
      localStorage.setItem("rustpdf_lang", lang);
    } catch {}
  }, [lang]);

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
    document.documentElement.style.colorScheme = theme;
    try {
      localStorage.setItem("rustpdf_theme", theme);
    } catch {}
    void pdfApi.setWindowTheme(theme).catch(() => {});
  }, [theme]);

  useEffect(() => {
    let alive = true;
    pdfApi
      .getUserPreferences()
      .then((prefs) => {
        if (!alive) return;
        if (prefs) {
          if (
            !userTouchedPrefsRef.current.theme &&
            (prefs.theme === "dark" || prefs.theme === "light")
          ) {
            setTheme(prefs.theme);
            try {
              localStorage.setItem("rustpdf_theme", prefs.theme);
            } catch {}
          }
          if (
            !userTouchedPrefsRef.current.lang &&
            (prefs.lang === "vi" || prefs.lang === "en")
          ) {
            setLang(prefs.lang);
            try {
              localStorage.setItem("rustpdf_lang", prefs.lang);
            } catch {}
          }
        } else {
          try {
            const lsTheme = localStorage.getItem("rustpdf_theme");
            const lsLang = localStorage.getItem("rustpdf_lang");
            if (lsTheme === "dark" || lsLang === "vi") {
              void pdfApi
                .setUserPreferences({
                  theme: lsTheme === "dark" ? "dark" : "light",
                  lang: lsLang === "vi" ? "vi" : "en",
                })
                .catch(() => {});
            }
          } catch {}
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const updates = useUpdateController();
  const dialogOpenRefs = useRef({
    modal: null as ModalKind,
    fileMenuOpen: false,
    passwordPrompt: false,
    closePrompt: false,
    dupOpenPrompt: false,
    updatesConfirming: false,
  });
  dialogOpenRefs.current = {
    modal,
    fileMenuOpen,
    passwordPrompt: Boolean(passwordPrompt),
    closePrompt: Boolean(closePrompt),
    dupOpenPrompt: Boolean(dupOpenPrompt),
    updatesConfirming: Boolean(updates.confirming),
  };
  const handoffStateRef = useRef<HandoffSnapshot>({
    updateInfo: null,
    tabs: [],
    activeDocId: null,
    hasOpenDialog: false,
    isDraggingTab: false,
  });
  handoffStateRef.current = {
    updateInfo: updates.info,
    tabs: tabsRef.current.map((tb) => ({
      docId: tb.doc.doc_id,
      filePath: tb.doc.file_path,
      dirty: tb.doc.dirty,
      canUndo: tb.doc.can_undo,
      canRedo: tb.doc.can_redo,
      currentPage: tb.currentPage,
      zoom: tb.zoom,
      mdViewMode: tb.kind === "markdown" ? (tb.mdViewMode ?? "reader") : null,
    })),
    activeDocId,
    hasOpenDialog: Boolean(
      modal ||
        fileMenuOpen ||
        passwordPrompt ||
        closePrompt ||
        dupOpenPrompt ||
        tabContextMenu ||
        updates.confirming
    ),
    isDraggingTab: Boolean(tabDrag),
  };
  const getHandoffSnapshot = useCallback((): HandoffSnapshot => handoffStateRef.current, []);
  const handleHandoffFailed = useCallback(
    (version: string) => {
      notify(tRef.current.updateSwitchFailed(version));
    },
    [notify]
  );
  const handoff = useHandoff(getHandoffSnapshot, handleHandoffFailed);
  useQuietInstall(getHandoffSnapshot, updates.info);
  const appShellRef = useRef<HTMLDivElement | null>(null);
  const [showSwitchingOverlay, setShowSwitchingOverlay] = useState(false);

  useEffect(() => initUnifiedTooltips(), []);

  useLayoutEffect(() => {
    const shell = appShellRef.current;
    if (handoff.status !== "switching") {
      if (shell) shell.inert = false;
      setShowSwitchingOverlay(false);
      return;
    }
    const prevFocus =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    if (shell) shell.inert = true;
    const blockEvent = (e: Event) => {
      e.preventDefault();
      e.stopImmediatePropagation();
    };
    window.addEventListener("keydown", blockEvent, { capture: true });
    window.addEventListener("beforeinput", blockEvent, { capture: true });
    window.addEventListener("paste", blockEvent, { capture: true });
    window.addEventListener("drop", blockEvent, { capture: true });
    const overlayTimer = window.setTimeout(() => {
      setShowSwitchingOverlay(true);
    }, 1000);
    return () => {
      window.clearTimeout(overlayTimer);
      setShowSwitchingOverlay(false);
      window.removeEventListener("keydown", blockEvent, { capture: true });
      window.removeEventListener("beforeinput", blockEvent, { capture: true });
      window.removeEventListener("paste", blockEvent, { capture: true });
      window.removeEventListener("drop", blockEvent, { capture: true });
      if (shell) shell.inert = false;
      if (prevFocus && prevFocus.isConnected) {
        prevFocus.focus({ preventScroll: true });
      }
    };
  }, [handoff.status]);

  const startupRanRef = useRef(false);
  const externalListenerReadyRef = useRef<{
    promise: Promise<void>;
    resolve: () => void;
  } | null>(null);
  if (!externalListenerReadyRef.current) {
    let resolve!: () => void;
    const promise = new Promise<void>((r) => {
      resolve = r;
    });
    externalListenerReadyRef.current = { promise, resolve };
  }

  const handleToggleLang = useCallback(() => {
    userTouchedPrefsRef.current.lang = true;
    const next: Lang = lang === "vi" ? "en" : "vi";
    setLang(next);
    try {
      localStorage.setItem("rustpdf_lang", next);
    } catch {}
    void pdfApi.setUserPreferences({ lang: next }).catch(() => {});
  }, [lang]);

  const handleToggleTheme = useCallback(() => {
    userTouchedPrefsRef.current.theme = true;
    const next: "light" | "dark" = theme === "light" ? "dark" : "light";
    setTheme(next);
    try {
      localStorage.setItem("rustpdf_theme", next);
    } catch {}
    void pdfApi.setUserPreferences({ theme: next }).catch(() => {});
  }, [theme]);

  const executeCloseTabs = useCallback((targetDocIds: string[], isAppExit = false) => {
    const idSet = new Set(targetDocIds);
    for (const id of idSet) {
      if (id.startsWith("md-")) {
        const tmr = mdSyncTimersRef.current.get(id);
        if (tmr !== undefined) {
          window.clearTimeout(tmr);
          mdSyncTimersRef.current.delete(id);
        }
        void mdApi.closeMarkdown(id).catch(() => {});
      } else {
        evictDocRenderCache(id);
        void pdfApi.closeDoc(id).catch(() => {});
      }
    }
    setTabs((prev) => {
      const next = prev.filter((x) => !idSet.has(x.doc.doc_id));
      setActiveDocId((cur) => (cur && idSet.has(cur) ? next[0]?.doc.doc_id ?? null : cur));
      return next;
    });
    setClosePrompt(null);
    setTabContextMenu(null);
    if (isAppExit) {
      void pdfApi.forceExitApp().catch(() => {});
    }
  }, []);

  const handleDetachTab = useCallback(
    async (docId: string, screenX?: number, screenY?: number) => {
      if (tabsRef.current.length < 2) return;
      try {
        await pdfApi.detachTabToNewWindow(docId, screenX, screenY);
        executeCloseTabs([docId], false);
      } catch (err) {
        notify(tRef.current.errDetachTab(String(err)));
      }
    },
    [executeCloseTabs, notify]
  );

  const handleTabMouseDown = useCallback(
    (e: React.MouseEvent<HTMLDivElement>, tb: TabState, sourceIndex: number) => {
      if (e.button !== 0) return;
      const target = e.target as HTMLElement | null;
      if (target?.closest(".doc-tab-close")) return;

      const docId = tb.doc.doc_id;
      const isMdTab = tb.kind === "markdown";
      const fileName = tb.doc.file_name;
      const dirty = tb.doc.dirty;
      const currentPage = tb.currentPage;
      const zoom = tb.zoom;
      const startX = e.clientX;
      const startY = e.clientY;
      let started = false;
      let currentTargetIndex = sourceIndex;
      let currentOutsideBar = false;
      let currentMergeTarget: PeerWindowTarget | null = null;
      let lastProbeAt = 0;
      let probeSeq = 0;
      const prevUserSelect = document.body.style.userSelect;

      const onMove = (ev: MouseEvent) => {
        if (!started) {
          if (Math.hypot(ev.clientX - startX, ev.clientY - startY) < 6) {
            return;
          }
          started = true;
          suppressNextClickRef.current = true;
          document.body.style.userSelect = "none";
          setTabContextMenu(null);
        }

        const barRect = docTabsBarRef.current?.getBoundingClientRect();
        const outsideBar =
          !isMdTab &&
          !!barRect &&
          (ev.clientY < barRect.top - 48 ||
            ev.clientY > barRect.bottom + 52 ||
            ev.clientX < barRect.left - 60 ||
            ev.clientX > barRect.right + 60);
        const wasOutside = currentOutsideBar;
        currentOutsideBar = outsideBar;

        if (outsideBar) {
          const now = Date.now();
          if (!wasOutside || now - lastProbeAt >= 70) {
            lastProbeAt = now;
            const mySeq = ++probeSeq;
            void pdfApi
              .probeTabDropTarget(1)
              .then((peer) => {
                if (mySeq !== probeSeq || !currentOutsideBar) return;
                currentMergeTarget = peer;
                setTabDrag((prev) => (prev ? { ...prev, mergeTarget: peer } : null));
              })
              .catch(() => {});
          }
        } else if (wasOutside) {
          probeSeq++;
          currentMergeTarget = null;
          void pdfApi.clearTabDropPreview().catch(() => {});
        }

        const isDetaching = outsideBar;

        let targetIndex = sourceIndex;
        if (!isDetaching && docTabsRef.current) {
          const tabEls = Array.from(
            docTabsRef.current.querySelectorAll<HTMLElement>(".doc-tab")
          );
          let countBefore = 0;
          for (let i = 0; i < tabEls.length; i++) {
            if (i === sourceIndex) continue;
            const rect = tabEls[i].getBoundingClientRect();
            const mid = rect.left + rect.width / 2;
            if (ev.clientX >= mid) {
              countBefore++;
            }
          }
          targetIndex = countBefore;
        }
        currentTargetIndex = targetIndex;

        setTabDrag({
          docId,
          fileName,
          dirty,
          sourceIndex,
          targetIndex,
          clientX: ev.clientX,
          clientY: ev.clientY,
          isDetaching,
          mergeTarget: currentMergeTarget,
        });
      };

      const onUp = (ev: MouseEvent) => {
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
        document.body.style.userSelect = prevUserSelect;
        probeSeq++;
        setTabDrag(null);
        void pdfApi.clearTabDropPreview().catch(() => {});

        if (started) {
          setTimeout(() => {
            suppressNextClickRef.current = false;
          }, 0);
          if (currentOutsideBar) {
            const targetPipe = currentMergeTarget?.pipe_name ?? null;
            const sx = Math.round(ev.screenX);
            const sy = Math.round(ev.screenY);
            void (async () => {
              try {
                const merged = await pdfApi.transferTabsToPeerWindow(targetPipe, [
                  { doc_id: docId, current_page: currentPage, zoom },
                ]);
                if (merged) {
                  executeCloseTabs([docId], tabsRef.current.length <= 1);
                  return;
                }
              } catch (err) {
                if (targetPipe) {
                  notify(tRef.current.errMergeTabs(String(err)));
                  return;
                }
              }
              if (tabsRef.current.length >= 2) {
                await handleDetachTab(docId, sx, sy);
              }
            })();
          } else if (currentTargetIndex !== sourceIndex) {
            setTabs((prev) => {
              const fromIdx = prev.findIndex((x) => x.doc.doc_id === docId);
              if (fromIdx < 0) return prev;
              const toIdx = Math.max(0, Math.min(prev.length - 1, currentTargetIndex));
              if (fromIdx === toIdx) return prev;
              const next = [...prev];
              const [moved] = next.splice(fromIdx, 1);
              next.splice(toIdx, 0, moved);
              return next;
            });
          }
        }
      };

      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [executeCloseTabs, handleDetachTab, notify]
  );

  /**
   * Closing the window first asks what to do with several open tabs, then about unsaved changes.
   * `tabsConfirmed` skips the first question once it has been answered.
   */
  const requestCloseTabs = useCallback(
    (
      targetDocIds: string[],
      opts?: { isAppExit?: boolean; askMultiClean?: boolean; tabsConfirmed?: boolean }
    ) => {
      const isAppExit = !!opts?.isAppExit;
      const targets = tabsRef.current.filter((tb) => targetDocIds.includes(tb.doc.doc_id));
      if (targets.length === 0) {
        if (isAppExit) void pdfApi.forceExitApp().catch(() => {});
        return;
      }
      const ids = targets.map((tb) => tb.doc.doc_id);
      const dirtyNames = targets.filter((tb) => tb.doc.dirty).map((tb) => tb.doc.file_name);
      const askTabs =
        targets.length >= 2 &&
        !opts?.tabsConfirmed &&
        !alwaysCloseAllRef.current &&
        (isAppExit || (!!opts?.askMultiClean && dirtyNames.length === 0));
      if (askTabs || dirtyNames.length > 0) {
        setClosePrompt({
          kind: askTabs ? "multi" : "unsaved",
          targetDocIds: ids,
          dirtyNames,
          isAppExit,
        });
        return;
      }
      executeCloseTabs(ids, isAppExit);
    },
    [executeCloseTabs]
  );

  const handleSaveAndClosePrompt = useCallback(async () => {
    if (!closePrompt) return;
    const targets = tabsRef.current.filter((tb) =>
      closePrompt.targetDocIds.includes(tb.doc.doc_id)
    );
    const dirtyTargets = targets.filter((tb) => tb.doc.dirty);
    try {
      for (const tb of dirtyTargets) {
        if (tb.kind === "markdown") {
          let outPath = tb.doc.file_path;
          if (!outPath) {
            outPath = await mdApi.pickSaveMd(tb.doc.file_name);
            if (!outPath) return;
          }
          const savedMd = await mdApi.saveMarkdown(tb.doc.doc_id, tb.md?.content ?? "", outPath);
          const shim = mdInfoToDocShim(savedMd, tb.doc);
          setTabs((prev) =>
            prev.map((x) =>
              x.doc.doc_id === savedMd.doc_id
                ? { ...x, doc: shim, md: savedMd, mdDiskChanged: false }
                : x
            )
          );
        } else {
          let outPath = tb.doc.file_path;
          if (!outPath) {
            outPath = await pdfApi.pickSavePdf(tb.doc.file_name);
            if (!outPath) return; // user cancelled save dialog -> keep tabs open
          }
          const saved = await pdfApi.saveDoc(tb.doc.doc_id, outPath);
          setTabs((prev) =>
            prev.map((x) => (x.doc.doc_id === saved.doc_id ? { ...x, doc: saved } : x))
          );
        }
      }
      executeCloseTabs(closePrompt.targetDocIds, closePrompt.isAppExit);
    } catch (err) {
      notify(tRef.current.errSave(String(err)));
    }
  }, [closePrompt, executeCloseTabs, notify]);

  // Intercept native Tauri window close + browser E2E custom event
  useEffect(() => {
    const onCloseReq = () => {
      requestCloseTabs(
        tabsRef.current.map((x) => x.doc.doc_id),
        { isAppExit: true }
      );
    };
    window.addEventListener("rustpdf:close-requested", onCloseReq);
    let unlisten: (() => void) | undefined;
    if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
      void listen("app-close-requested", () => {
        onCloseReq();
      })
        .then((fn) => {
          unlisten = fn;
        })
        .catch(() => {});
    }
    return () => {
      window.removeEventListener("rustpdf:close-requested", onCloseReq);
      if (unlisten) unlisten();
    };
  }, [requestCloseTabs]);

  // Cross-window tab merge & whole-window dock-to-merge listeners (Tauri events + browser E2E events)
  useEffect(() => {
    const normPath = (p: string) => p.replace(/\\/g, "/").toLowerCase();

    const applyImportedTabs = async (incoming: ImportedTabPayload[]) => {
      if (!Array.isArray(incoming) || incoming.length === 0) return;
      let lastTargetDocId: string | null = null;
      let lastTargetPage = 0;
      const toAppend: TabState[] = [];
      const dupIdsToClose: string[] = [];

      for (const item of incoming) {
        const fp = item.doc.file_path;
        if (!item.doc.dirty && fp) {
          const existing = tabsRef.current.find(
            (tb) => tb.doc.file_path && normPath(tb.doc.file_path) === normPath(fp)
          );
          if (existing) {
            dupIdsToClose.push(item.doc.doc_id);
            lastTargetDocId = existing.doc.doc_id;
            lastTargetPage = Math.max(
              0,
              Math.min(existing.doc.page_count - 1, item.current_page || 0)
            );
            continue;
          }
        }
        const bookmarks = await pdfApi.getBookmarks(item.doc.doc_id).catch(() => []);
        const safePage = Math.max(0, Math.min(item.doc.page_count - 1, item.current_page || 0));
        const safeZoom = Number.isFinite(item.zoom) && item.zoom >= 0.25 ? item.zoom : 1.0;
        toAppend.push({
          kind: "pdf",
          doc: item.doc,
          currentPage: safePage,
          zoom: safeZoom,
          bookmarks,
          signatures: [],
          pageRevisions: {},
          globalRenderRev: 1,
          searchQuery: "",
          searchMatches: [],
        });
        lastTargetDocId = item.doc.doc_id;
        lastTargetPage = safePage;
      }

      for (const dupId of dupIdsToClose) {
        void pdfApi.closeDoc(dupId).catch(() => {});
      }
      if (toAppend.length > 0) {
        setTabs((prev) => [...prev, ...toAppend]);
        for (const tb of toAppend) {
          refreshTabSignatures(tb.doc.doc_id);
        }
      }
      if (lastTargetDocId) {
        setActiveDocId(lastTargetDocId);
        if (lastTargetPage > 0) {
          setScrollRequest((sr) => ({ page: lastTargetPage, seq: (sr?.seq ?? 0) + 1 }));
        }
      }
      notify(tRef.current.toastMergedTabsIn(incoming.length));
    };

    const handleMergeAllRequest = async (targetPipe: string) => {
      const currentTabs = tabsRef.current;
      if (!targetPipe || currentTabs.length === 0) return;
      try {
        const specs = currentTabs.map((tb) => ({
          doc_id: tb.doc.doc_id,
          current_page: tb.currentPage,
          zoom: tb.zoom,
        }));
        const ok = await pdfApi.transferTabsToPeerWindow(targetPipe, specs);
        if (ok) {
          executeCloseTabs(
            currentTabs.map((tb) => tb.doc.doc_id),
            true
          );
        }
      } catch (err) {
        notify(tRef.current.errMergeTabs(String(err)));
      }
    };

    const onDockCustom = (ev: Event) => {
      const d = (ev as CustomEvent<{ active: boolean; tabCount?: number; tab_count?: number }>)
        .detail;
      if (!d || !d.active) setDockPreview(null);
      else setDockPreview({ active: true, tabCount: d.tabCount ?? d.tab_count ?? 1 });
    };
    const onHoverCustom = (ev: Event) => {
      const d = (ev as CustomEvent<{ active: boolean; tabCount?: number; tab_count?: number }>)
        .detail;
      if (!d || !d.active) setWindowMergeHover(null);
      else setWindowMergeHover({ active: true, tabCount: d.tabCount ?? d.tab_count ?? 1 });
    };
    const onImportCustom = (ev: Event) => {
      const d = (ev as CustomEvent<ImportedTabPayload[]>).detail;
      void applyImportedTabs(d);
    };
    const onMergeAllCustom = (ev: Event) => {
      const d = (ev as CustomEvent<{ targetPipe?: string; target_pipe?: string }>).detail;
      const pipe = d?.targetPipe || d?.target_pipe || "";
      if (pipe) void handleMergeAllRequest(pipe);
    };

    window.addEventListener("rustpdf:dock-preview", onDockCustom);
    window.addEventListener("rustpdf:window-merge-hover", onHoverCustom);
    window.addEventListener("rustpdf:import-transferred-tabs", onImportCustom);
    window.addEventListener("rustpdf:window-merge-all-request", onMergeAllCustom);

    const unlisteners: (() => void)[] = [];
    if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
      void pdfApi
        .takePendingImportedTabs()
        .then((pending) => {
          if (pending && pending.length > 0) void applyImportedTabs(pending);
        })
        .catch(() => {});

      void listen<{ active: boolean; tab_count: number }>("dock-preview", (e) => {
        if (!e.payload.active) setDockPreview(null);
        else setDockPreview({ active: true, tabCount: e.payload.tab_count || 1 });
      })
        .then((fn) => unlisteners.push(fn))
        .catch(() => {});

      void listen<{ active: boolean; tab_count: number }>("window-merge-hover", (e) => {
        if (!e.payload.active) setWindowMergeHover(null);
        else setWindowMergeHover({ active: true, tabCount: e.payload.tab_count || 1 });
      })
        .then((fn) => unlisteners.push(fn))
        .catch(() => {});

      void listen<ImportedTabPayload[]>("import-transferred-tabs", (e) => {
        void applyImportedTabs(e.payload);
      })
        .then((fn) => unlisteners.push(fn))
        .catch(() => {});

      void listen<{ target_pipe: string }>("window-merge-all-request", (e) => {
        if (e.payload?.target_pipe) void handleMergeAllRequest(e.payload.target_pipe);
      })
        .then((fn) => unlisteners.push(fn))
        .catch(() => {});
    }

    return () => {
      window.removeEventListener("rustpdf:dock-preview", onDockCustom);
      window.removeEventListener("rustpdf:window-merge-hover", onHoverCustom);
      window.removeEventListener("rustpdf:import-transferred-tabs", onImportCustom);
      window.removeEventListener("rustpdf:window-merge-all-request", onMergeAllCustom);
      for (const u of unlisteners) {
        try {
          Promise.resolve(u()).catch(() => {});
        } catch {}
      }
    };
  }, [executeCloseTabs, notify, refreshTabSignatures]);

  const openPath = useCallback(
    async (path: string, password?: string, forceReload = false) => {
      const normPath = (p: string) => p.replace(/\\/g, "/").toLowerCase();
      if (!forceReload) {
        const existing = tabsRef.current.find(
          (tb) => tb.doc.file_path && normPath(tb.doc.file_path) === normPath(path)
        );
        if (existing) {
          if (!existing.doc.dirty) {
            setActiveDocId(existing.doc.doc_id);
            notify(tRef.current.toastSwitchedExistingTab(existing.doc.file_name));
            return;
          }
          setDupOpenPrompt({
            existingDocId: existing.doc.doc_id,
            fileName: existing.doc.file_name,
            path,
          });
          return;
        }
      }
      try {
        if (isMarkdownPath(path)) {
          const mdInfo = await mdApi.openMarkdown(path);
          const shim = mdInfoToDocShim(mdInfo);
          setTabs((prev) => [
            ...prev,
            {
              kind: "markdown",
              doc: shim,
              currentPage: 0,
              zoom: 1.0,
              bookmarks: [],
              signatures: [],
              pageRevisions: {},
              globalRenderRev: 1,
              searchQuery: "",
              searchMatches: [],
              md: mdInfo,
              mdViewMode: "reader",
              mdHeadings: [],
              mdDiskChanged: false,
              mdActiveHeadingId: null,
            },
          ]);
          setActiveDocId(mdInfo.doc_id);
          const entry: RecentFileEntry = {
            path: mdInfo.file_path || path,
            name: mdInfo.file_name,
            opened_at_ms: Date.now(),
            size_bytes: mdInfo.size_bytes,
          };
          setRecentFiles((prev) => {
            const next = [entry, ...prev.filter((r) => r.path !== entry.path)].slice(0, 10);
            try {
              localStorage.setItem("rustpdf_recent_files", JSON.stringify(next));
            } catch {}
            return next;
          });
          pdfApi
            .getRecentFiles()
            .then((list) => {
              if (list.length > 0) setRecentFiles(list);
            })
            .catch(() => {});
          return;
        }
        const info = await pdfApi.openPdf(path, password);
        const bookmarks = await pdfApi.getBookmarks(info.doc_id).catch(() => []);
        setTabs((prev) => [
          ...prev,
          {
            kind: "pdf",
            doc: info,
            currentPage: 0,
            zoom: 1.0,
            bookmarks,
            signatures: [],
            pageRevisions: {},
            globalRenderRev: 1,
            searchQuery: "",
            searchMatches: [],
          },
        ]);
        setActiveDocId(info.doc_id);
        setPasswordPrompt(null);
        refreshTabSignatures(info.doc_id);
        // Update recent files list
        const entry: RecentFileEntry = {
          path: info.file_path || path,
          name: info.file_name,
          opened_at_ms: Date.now(),
          size_bytes: 0,
        };
        setRecentFiles((prev) => {
          const next = [entry, ...prev.filter((r) => r.path !== entry.path)].slice(0, 10);
          try {
            localStorage.setItem("rustpdf_recent_files", JSON.stringify(next));
          } catch {}
          return next;
        });
        pdfApi
          .getRecentFiles()
          .then((list) => {
            if (list.length > 0) setRecentFiles(list);
          })
          .catch(() => {});
      } catch (err) {
        const msg = String(err);
        if (msg.includes("(code 4)")) {
          setPasswordPrompt({
            path,
            value: "",
            error: password ? tRef.current.passwordIncorrect : undefined,
          });
        } else {
          notify(tRef.current.errOpen(msg));
        }
      }
    },
    [notify]
  );

  useEffect(() => {
    if (startupRanRef.current) return;
    startupRanRef.current = true;

    const runDeferredStartup = () => {
      pdfApi.listSystemFonts().then(setFonts).catch(() => {});
      pdfApi
        .getRecentFiles()
        .then((list) => {
          if (list.length > 0) {
            setRecentFiles(list);
            try {
              localStorage.setItem("rustpdf_recent_files", JSON.stringify(list));
            } catch {}
          }
        })
        .catch(() => {});
      pdfApi
        .getDefaultPdfStatus()
        .then((st) => setDefaultPdfStatus(st))
        .catch(() => {});
    };

    const openResumeTab = async (item: ResumeTab): Promise<TabState | null> => {
      try {
        if (isMarkdownPath(item.path)) {
          const mdInfo = await mdApi.openMarkdown(item.path);
          const shim = mdInfoToDocShim(mdInfo);
          const safeZoom = Number.isFinite(item.zoom) && item.zoom >= 0.6 ? item.zoom : 1.0;
          const restoredMdView: MdViewMode =
            item.md_view === "split" || item.md_view === "source" || item.md_view === "reader"
              ? item.md_view
              : "reader";
          return {
            kind: "markdown",
            doc: shim,
            currentPage: 0,
            zoom: safeZoom,
            bookmarks: [],
            signatures: [],
            pageRevisions: {},
            globalRenderRev: 1,
            searchQuery: "",
            searchMatches: [],
            md: mdInfo,
            mdViewMode: restoredMdView,
            mdHeadings: [],
            mdDiskChanged: false,
            mdActiveHeadingId: null,
          };
        }
        const info = await pdfApi.openPdf(item.path, item.password ?? undefined);
        const safePage = Math.max(0, Math.min(info.page_count - 1, item.page || 0));
        const safeZoom = Number.isFinite(item.zoom) && item.zoom >= 0.25 ? item.zoom : 1.0;
        return {
          kind: "pdf",
          doc: info,
          currentPage: safePage,
          zoom: safeZoom,
          bookmarks: [],
          signatures: [],
          pageRevisions: {},
          globalRenderRev: 1,
          searchQuery: "",
          searchMatches: [],
        };
      } catch {
        return null;
      }
    };

    void (async () => {
      const showWindow = async () => {
        setLaunching(false);
        // The second frame starts after the first one, with the new content, is painted. Raced against
        // a timer: hidden WebView2 windows may not tick rAF until shown.
        await Promise.race([
          new Promise<void>((r) => requestAnimationFrame(() => requestAnimationFrame(() => r()))),
          new Promise<void>((r) => window.setTimeout(r, 120)),
        ]);
        await pdfApi.windowReady().catch(() => {});
      };
      const drainStartupFiles = async () => {
        await externalListenerReadyRef.current?.promise;
        const files = await pdfApi.getStartupFiles().catch(() => []);
        for (const f of files) {
          await openPath(f);
        }
      };

      const resume = await pdfApi.getResumeTabs().catch(() => null);
      if (resume && Array.isArray(resume.tabs)) {
        const failedNames: string[] = [];
        const baseName = (p: string) => p.split(/[\\/]/).pop() || p;
        const openedPdfIds: string[] = [];
        const total = resume.tabs.length;

        if (total === 0) {
          runDeferredStartup();
          await drainStartupFiles();
          await showWindow();
          return;
        }

        const activeIdx = Math.max(0, Math.min(total - 1, resume.active || 0));
        const resumeDocIds: (string | null)[] = new Array(total).fill(null);
        const normPath = (p: string) => p.replace(/\\/g, "/").toLowerCase();

        const insertResumedTab = (
          prev: TabState[],
          opened: TabState,
          slotIdx: number
        ): TabState[] => {
          if (prev.some((tb) => tb.doc.doc_id === opened.doc.doc_id)) return prev;
          for (let j = slotIdx + 1; j < resumeDocIds.length; j++) {
            const id = resumeDocIds[j];
            if (!id) continue;
            const pos = prev.findIndex((tb) => tb.doc.doc_id === id);
            if (pos >= 0) {
              return [...prev.slice(0, pos), opened, ...prev.slice(pos)];
            }
          }
          for (let j = slotIdx - 1; j >= 0; j--) {
            const id = resumeDocIds[j];
            if (!id) continue;
            const pos = prev.findIndex((tb) => tb.doc.doc_id === id);
            if (pos >= 0) {
              return [...prev.slice(0, pos + 1), opened, ...prev.slice(pos + 1)];
            }
          }
          return [opened, ...prev];
        };

        // Open the active tab first so the window can reveal immediately without waiting for other tabs.
        const activeSpec = resume.tabs[activeIdx];
        const activeOpened = await openResumeTab(activeSpec);
        if (activeOpened) {
          resumeDocIds[activeIdx] = activeOpened.doc.doc_id;
          if (activeOpened.kind === "pdf") openedPdfIds.push(activeOpened.doc.doc_id);
          setTabs((prev) => insertResumedTab(prev, activeOpened, activeIdx));
          setActiveDocId((cur) => cur ?? activeOpened.doc.doc_id);
          if (activeOpened.currentPage > 0) {
            setScrollRequest({ page: activeOpened.currentPage, seq: ++scrollSeqRef.current });
          }
        } else {
          failedNames.push(baseName(activeSpec.path));
        }

        await showWindow();

        // Load remaining tabs sequentially, inserting each into its original slot without touching
        // live tab state (dirty edits, zoom/scroll, closed tabs, or newly opened files).
        for (let i = 0; i < total; i++) {
          if (i === activeIdx) continue;
          const spec = resume.tabs[i];
          const alreadyOpen = tabsRef.current.find(
            (tb) => tb.doc.file_path && normPath(tb.doc.file_path) === normPath(spec.path)
          );
          if (alreadyOpen) {
            resumeDocIds[i] = alreadyOpen.doc.doc_id;
            continue;
          }
          const opened = await openResumeTab(spec);
          if (opened) {
            resumeDocIds[i] = opened.doc.doc_id;
            if (opened.kind === "pdf") openedPdfIds.push(opened.doc.doc_id);
            setTabs((prev) => insertResumedTab(prev, opened, i));
            setActiveDocId((cur) => cur ?? opened.doc.doc_id);
          } else {
            failedNames.push(baseName(spec.path));
          }
        }

        if (failedNames.length > 0) {
          notify(tRef.current.updateResumeReopenFailed(failedNames.join(", ")));
        }

        runDeferredStartup();
        for (const docId of openedPdfIds) {
          pdfApi
            .getBookmarks(docId)
            .then((bm) => {
              setTabs((prev) =>
                prev.map((tb) => (tb.doc.doc_id === docId ? { ...tb, bookmarks: bm } : tb))
              );
            })
            .catch(() => {});
          refreshTabSignatures(docId);
        }
        await drainStartupFiles();
        return;
      }

      runDeferredStartup();
      const openDetached = pdfApi
        .getDetachedStartupDoc()
        .then(async (info) => {
          if (!info) return;
          const bookmarks = await pdfApi.getBookmarks(info.doc_id).catch(() => []);
          setTabs((prev) => {
            if (prev.some((tb) => tb.doc.doc_id === info.doc_id)) return prev;
            return [
              ...prev,
              {
                kind: "pdf",
                doc: info,
                currentPage: 0,
                zoom: 1.0,
                bookmarks,
                signatures: [],
                pageRevisions: {},
                globalRenderRev: 1,
                searchQuery: "",
                searchMatches: [],
              },
            ];
          });
          setActiveDocId(info.doc_id);
          refreshTabSignatures(info.doc_id);
        })
        .catch(() => {});
      await Promise.all([drainStartupFiles(), openDetached]);
      await showWindow();
    })();
  }, [openPath, refreshTabSignatures, notify]);

  useEffect(() => {
    const openExternalBatch = async (paths: string[]) => {
      for (const p of paths) {
        if (typeof p === "string" && p.trim()) {
          await openPath(p);
        }
      }
    };
    const onBrowserExternal = (ev: Event) => {
      const detail = (ev as CustomEvent<string[]>).detail;
      if (Array.isArray(detail) && detail.length > 0) {
        void openExternalBatch(detail);
      }
    };
    window.addEventListener("rustpdf:open-external-files", onBrowserExternal);
    let unlisten: (() => void) | undefined;
    if (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window) {
      void listen<string[]>("open-external-files", (event) => {
        const paths = event.payload;
        if (Array.isArray(paths) && paths.length > 0) {
          void openExternalBatch(paths);
        }
      })
        .then((fn) => {
          unlisten = fn;
          externalListenerReadyRef.current?.resolve();
        })
        .catch(() => {
          externalListenerReadyRef.current?.resolve();
        });
    } else {
      externalListenerReadyRef.current?.resolve();
    }
    return () => {
      window.removeEventListener("rustpdf:open-external-files", onBrowserExternal);
      if (unlisten) unlisten();
    };
  }, [openPath]);

  useEffect(() => {
    if (typeof window === "undefined" || !("__TAURI_INTERNALS__" in window)) {
      return;
    }
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (cancelled) return;
        const payload = event.payload;
        if (payload.type === "enter" || payload.type === "over") {
          setIsDraggingFile(true);
        } else if (payload.type === "leave") {
          setIsDraggingFile(false);
        } else if (payload.type === "drop") {
          setIsDraggingFile(false);
          if (dialogOpenRefs.current.modal === "merge") {
            setMergeDrop({ paths: payload.paths, seq: ++mergeDropSeqRef.current });
            return;
          }
          const docPaths = payload.paths.filter((p) => isSupportedDocPath(p));
          const imgPaths = payload.paths.filter((p) => isImagePath(p));
          if (docPaths.length === 0 && imgPaths.length === 0) {
            notify(tRef.current.toastOnlyPdfDrop);
            return;
          }
          // One after another, so the tabs line up in this order whichever file loads faster.
          void (async () => {
            for (const p of sortPathsByName(docPaths)) await openPath(p);
          })();
          if (imgPaths.length > 0) {
            const dlg = dialogOpenRefs.current;
            const otherDialogOpen =
              (dlg.modal !== null && dlg.modal !== "photo_scan") ||
              dlg.fileMenuOpen ||
              dlg.passwordPrompt ||
              dlg.closePrompt ||
              dlg.dupOpenPrompt ||
              dlg.updatesConfirming;
            if (otherDialogOpen) {
              notify(tRef.current.photoScanCloseDialogFirst);
              return;
            }
            setPhotoScanDrop({ paths: imgPaths, seq: ++photoScanDropSeqRef.current });
            setModal("photo_scan");
          }
        }
      })
      .then((fn) => {
        if (cancelled) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      if (unlisten) unlisten();
    };
  }, [openPath, notify]);

  useEffect(() => {
    setSelectedObjIndex(null);
    setSelectedAnnotIndex(null);
  }, [activeDocId, activeTab?.currentPage, mode]);

  useEffect(() => {
    setPendingRedactions([]);
    if (!activeDocId) setReflowView(false);
  }, [activeDocId]);

  // The right panel opens only when asked for, by its button or by a search. Crop and Redact are
  // applied from it, so they bring it up and put it away again.
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const rightOpenRef = useRef(rightOpen);
  rightOpenRef.current = rightOpen;
  const openedForModeRef = useRef(false);
  const modeNeedsPanel = activeTab?.kind !== "markdown" && (mode === "crop" || mode === "redact");
  useEffect(() => {
    if (modeNeedsPanel) {
      if (!rightOpenRef.current) {
        openedForModeRef.current = true;
        setRightOpen(true);
      }
    } else if (openedForModeRef.current) {
      openedForModeRef.current = false;
      setRightOpen(false);
    }
  }, [modeNeedsPanel]);

  const startResize = useCallback(
    (side: "left" | "right", startX: number, resizerEl: HTMLDivElement | null) => {
      const initWidth = side === "left" ? leftWidth : rightWidth;
      let latestWidth = initWidth;
      let lastAppliedWidth = initWidth;
      const varName = side === "left" ? "--left-sidebar-w" : "--right-sidebar-w";

      document.body.style.cursor = "col-resize";
      workspaceRef.current?.classList.add("is-resizing");
      resizerEl?.classList.add("dragging");

      const onMove = (ev: MouseEvent) => {
        const dx = ev.clientX - startX;
        latestWidth =
          side === "left"
            ? Math.max(LEFT_PANEL_MIN, Math.min(480, Math.round(initWidth + dx)))
            : Math.max(280, Math.min(480, Math.round(initWidth - dx)));
        if (latestWidth !== lastAppliedWidth) {
          lastAppliedWidth = latestWidth;
          workspaceRef.current?.style.setProperty(varName, `${latestWidth}px`);
        }
      };

      const onUp = () => {
        workspaceRef.current?.style.setProperty(varName, `${latestWidth}px`);
        workspaceRef.current?.classList.remove("is-resizing");
        resizerEl?.classList.remove("dragging");
        document.body.style.cursor = "";
        if (side === "left") {
          setLeftWidth(latestWidth);
        } else {
          setRightWidth(latestWidth);
        }
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
      };

      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    },
    [leftWidth, rightWidth]
  );

  const toggleScrollMode = useCallback(() => {
    setScrollMode((prev) => {
      const next = prev === "continuous" ? "single" : "continuous";
      if (next === "single") {
        setTimeout(() => setFitRequest({ kind: "page", seq: ++fitSeqRef.current }), 0);
      }
      return next;
    });
  }, []);

  const pageOpBusyRef = useRef(false);

  const applyPageMutation = useCallback(
    (
      updated: DocInfo,
      opts: {
        kind: "delete" | "insert" | "reorganize";
        deletedPages?: number[];
        insertedAt?: number;
        targetPage?: number;
        msg?: string;
      }
    ) => {
      const docId = updated.doc_id;
      const delSet = new Set(opts.deletedPages ?? []);
      const mapPageIndex = (idx: number): number | null => {
        if (opts.kind === "delete") {
          if (delSet.has(idx)) return null;
          let before = 0;
          for (const d of delSet) {
            if (d < idx) before += 1;
          }
          return idx - before;
        }
        if (opts.kind === "insert" && opts.insertedAt !== undefined) {
          return idx >= opts.insertedAt ? idx + 1 : idx;
        }
        return null;
      };

      const prevTab = tabsRef.current.find((tb) => tb.doc.doc_id === docId);
      const maxPage = Math.max(0, updated.page_count - 1);
      const nextPage =
        opts.targetPage !== undefined
          ? Math.max(0, Math.min(maxPage, opts.targetPage))
          : prevTab
          ? opts.kind === "delete"
            ? (() => {
                let before = 0;
                for (const d of delSet) {
                  if (d < prevTab.currentPage) before += 1;
                }
                return Math.max(0, Math.min(maxPage, prevTab.currentPage - before));
              })()
            : Math.min(prevTab.currentPage, maxPage)
          : 0;

      if (activeTabRef.current?.doc.doc_id === docId) {
        selectObjects([]);
        setSelectedAnnotIndex(null);
        if (opts.kind === "reorganize") {
          setPendingRedactions([]);
          setMeasurements([]);
        } else {
          setPendingRedactions((prev) =>
            prev.flatMap((r) => {
              const mapped = mapPageIndex(r.pageIndex);
              return mapped === null ? [] : [{ ...r, pageIndex: mapped }];
            })
          );
          setMeasurements((prev) =>
            prev.flatMap((m) => {
              const mapped = mapPageIndex(m.pageIndex);
              return mapped === null ? [] : [{ ...m, pageIndex: mapped }];
            })
          );
        }
      }

      setSearchAllResults((prev) => prev.filter((r) => r.doc_id !== docId));
      evictDocRenderCache(docId);

      setTabs((prev) =>
        prev.map((tb) => {
          if (tb.doc.doc_id !== docId) return tb;
          const nextGuides =
            opts.kind === "reorganize"
              ? []
              : (tb.guides ?? []).flatMap((g) => {
                  const mapped = mapPageIndex(g.pageIndex);
                  return mapped === null ? [] : [{ ...g, pageIndex: mapped }];
                });
          return {
            ...tb,
            doc: updated,
            currentPage: nextPage,
            pageRevisions: {},
            globalRenderRev: tb.globalRenderRev + 1,
            searchMatches: [],
            guides: nextGuides,
          };
        })
      );

      if (activeTabRef.current?.doc.doc_id === docId) {
        setScrollRequest({ page: nextPage, seq: ++scrollSeqRef.current });
      }

      refreshTabSignatures(docId);
      refreshTabBookmarks(docId);
      if (opts.msg) notify(opts.msg);
    },
    [selectObjects, refreshTabSignatures, refreshTabBookmarks, notify]
  );

  const handleInsertBlankPage = useCallback(
    async (position: "after" | "before") => {
      const tb = activeTabRef.current;
      if (!tb || tb.kind !== "pdf" || pageOpBusyRef.current) return;
      const docId = tb.doc.doc_id;
      const cur = tb.currentPage;
      const at = position === "after" ? cur + 1 : cur;
      pageOpBusyRef.current = true;
      try {
        const updated = await pdfApi.insertBlankPage(docId, at, cur);
        applyPageMutation(updated, {
          kind: "insert",
          insertedAt: at,
          targetPage: at,
          msg: tRef.current.toastPageAdded(at + 1),
        });
      } catch (err) {
        notify(tRef.current.errAddPage(String(err)));
      } finally {
        pageOpBusyRef.current = false;
      }
    },
    [applyPageMutation, notify]
  );

  const handleDeleteCurrentPage = useCallback(async () => {
    const tb = activeTabRef.current;
    if (!tb || tb.kind !== "pdf" || tb.doc.page_count <= 1 || pageOpBusyRef.current) return;
    const docId = tb.doc.doc_id;
    const cur = tb.currentPage;
    pageOpBusyRef.current = true;
    try {
      const updated = await pdfApi.deletePages(docId, [cur]);
      const nextPage = Math.min(cur, Math.max(0, updated.page_count - 1));
      applyPageMutation(updated, {
        kind: "delete",
        deletedPages: [cur],
        targetPage: nextPage,
        msg: tRef.current.toastPageDeleted(cur + 1),
      });
    } catch (err) {
      notify(tRef.current.errDeletePage(String(err)));
    } finally {
      pageOpBusyRef.current = false;
    }
  }, [applyPageMutation, notify]);

  const updateActiveDoc = useCallback(
    (updated: DocInfo, msg?: string, editedPageIndex?: number) => {
      const prevTab = tabsRef.current.find((tb) => tb.doc.doc_id === updated.doc_id);
      if (prevTab && prevTab.doc.page_count !== updated.page_count) {
        applyPageMutation(updated, { kind: "reorganize", msg });
        return;
      }
      setTabs((prev) =>
        prev.map((tb) => {
          if (tb.doc.doc_id !== updated.doc_id) return tb;
          const nextPageRevs =
            editedPageIndex !== undefined
              ? {
                  ...tb.pageRevisions,
                  [editedPageIndex]: (tb.pageRevisions[editedPageIndex] ?? 0) + 1,
                }
              : tb.pageRevisions;
          const nextGlobalRev =
            editedPageIndex !== undefined ? tb.globalRenderRev : tb.globalRenderRev + 1;
          return {
            ...tb,
            doc: updated,
            currentPage: Math.min(tb.currentPage, Math.max(0, updated.page_count - 1)),
            pageRevisions: nextPageRevs,
            globalRenderRev: nextGlobalRev,
          };
        })
      );
      refreshTabSignatures(updated.doc_id);
      if (msg) notify(msg);
    },
    [applyPageMutation, notify, refreshTabSignatures]
  );

  const activeDocKind = activeTab?.kind ?? null;
  const activeDocRevision = activeTab?.doc.revision;
  const activeCurrentPage = activeTab?.currentPage;

  useEffect(() => {
    let cancelled = false;
    if (!activeDocId || activeCurrentPage === undefined || activeDocKind === "markdown") {
      setObjects([]);
      return;
    }
    if (mode === "edit_object" || mode === "edit_text" || mode === "split_text") {
      pdfApi
        .listPageObjects(activeDocId, activeCurrentPage)
        .then((list) => {
          if (cancelled) return;
          setObjects(list);
          const want = pendingObjSelectRef.current;
          if (want) {
            pendingObjSelectRef.current = null;
            if (want === "last_path") {
              const lastPath = [...list].reverse().find((o) => o.obj_type === "path");
              if (lastPath) selectSingleObj(lastPath.index);
            } else if (want === "front") {
              const last = list[list.length - 1];
              if (last) selectSingleObj(last.index);
            } else if (want === "back") {
              const first = list[0];
              if (first) selectSingleObj(first.index);
            } else if (typeof want === "object" && "slot" in want) {
              const target = list[Math.max(0, Math.min(list.length - 1, want.slot))];
              if (target) selectSingleObj(target.index);
            }
          } else {
            const validSet = new Set(list.map((o) => o.index));
            setSelectedObjIndices((prev) => {
              const filtered = prev.filter((i) => validSet.has(i));
              if (filtered.length !== prev.length) {
                setSelectedObjIndex(filtered.length > 0 ? filtered[filtered.length - 1] : null);
                return filtered;
              }
              return prev;
            });
          }
        })
        .catch(() => {
          if (!cancelled) setObjects([]);
        });
    } else {
      setObjects([]);
      selectObjects([]);
    }
    return () => {
      cancelled = true;
    };
  }, [activeDocId, activeDocKind, activeDocRevision, activeCurrentPage, mode, selectObjects, selectSingleObj]);

  useEffect(() => {
    let cancelled = false;
    if (!activeDocId || activeCurrentPage === undefined || activeDocKind === "markdown") {
      setParagraphs([]);
      return;
    }
    if (mode === "edit_text" || mode === "split_text" || mode === "edit_paragraph" || reflowView) {
      pdfApi
        .listPageParagraphs(activeDocId, activeCurrentPage)
        .then((list) => {
          if (!cancelled) setParagraphs(list);
        })
        .catch(() => {
          if (!cancelled) setParagraphs([]);
        });
    } else {
      setParagraphs([]);
    }
    return () => {
      cancelled = true;
    };
  }, [activeDocId, activeDocKind, activeDocRevision, activeCurrentPage, mode, reflowView]);

  const handleSave = useCallback(async () => {
    if (!activeTab) return;
    if (activeTab.kind === "markdown") {
      const docId = activeTab.doc.doc_id;
      const pending = mdSyncTimersRef.current.get(docId);
      if (pending !== undefined) {
        window.clearTimeout(pending);
        mdSyncTimersRef.current.delete(docId);
      }
      try {
        let target = activeTab.doc.file_path ?? undefined;
        if (!target) {
          const picked = await mdApi.pickSaveMd(activeTab.doc.file_name);
          if (!picked) return;
          target = picked;
        }
        const savedMd = await mdApi.saveMarkdown(docId, activeTab.md?.content ?? "", target);
        const shim = mdInfoToDocShim(savedMd, activeTab.doc);
        setTabs((prev) =>
          prev.map((x) =>
            x.doc.doc_id === docId ? { ...x, doc: shim, md: savedMd, mdDiskChanged: false } : x
          )
        );
        notify(tRef.current.toastSaved);
      } catch (err) {
        notify(tRef.current.errSave(String(err)));
      }
      return;
    }
    try {
      let target = activeTab.doc.file_path ?? undefined;
      if (!target) {
        const picked = await pdfApi.pickSavePdf(activeTab.doc.file_name);
        if (!picked) return;
        target = picked;
      }
      const updated = await pdfApi.saveDoc(activeTab.doc.doc_id, target);
      updateActiveDoc(updated, tRef.current.toastSaved);
    } catch (err) {
      notify(tRef.current.errSave(String(err)));
    }
  }, [activeTab, updateActiveDoc, notify]);

  const handleSaveAs = useCallback(async () => {
    if (!activeTab) return;
    if (activeTab.kind === "markdown") {
      const picked = await mdApi.pickSaveMd(activeTab.doc.file_name);
      if (!picked) return;
      try {
        const savedMd = await mdApi.saveMarkdown(
          activeTab.doc.doc_id,
          activeTab.md?.content ?? "",
          picked
        );
        const shim = mdInfoToDocShim(savedMd, activeTab.doc);
        setTabs((prev) =>
          prev.map((x) =>
            x.doc.doc_id === savedMd.doc_id
              ? { ...x, doc: shim, md: savedMd, mdDiskChanged: false }
              : x
          )
        );
        notify(tRef.current.toastSavedAt(picked));
      } catch (err) {
        notify(tRef.current.errSave(String(err)));
      }
      return;
    }
    const picked = await pdfApi.pickSavePdf(activeTab.doc.file_name);
    if (!picked) return;
    try {
      const updated = await pdfApi.saveDoc(activeTab.doc.doc_id, picked);
      updateActiveDoc(updated, tRef.current.toastSavedAt(picked));
    } catch (err) {
      notify(tRef.current.errSave(String(err)));
    }
  }, [activeTab, updateActiveDoc, notify]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (modal === "combine_pages") {
        if (e.key === "Escape" && passwordPrompt) {
          setPasswordPrompt(null);
        }
        return;
      }
      if (modal === "merge") return;

      const target = e.target as HTMLElement | null;
      const isEditable =
        !!target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable);

      if (e.key === "F11") {
        e.preventDefault();
        void toggleFullscreen();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
        e.preventDefault();
        void handleSave();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "w" && activeTab) {
        e.preventDefault();
        requestCloseTabs([activeTab.doc.doc_id]);
        return;
      }

      if (e.key === "Escape") {
        if (tabContextMenu) {
          setTabContextMenu(null);
        } else if (dupOpenPrompt) {
          setDupOpenPrompt(null);
        } else if (closePrompt) {
          setClosePrompt(null);
        } else if (fileMenuOpen) {
          setFileMenuOpen(false);
        } else if (passwordPrompt) {
          setPasswordPrompt(null);
        } else if (modal) {
          setModal(null);
        } else if (updates.confirming) {
          // Escape must not reach the document behind the update confirmation dialog.
        } else if (isFullscreen) {
          e.preventDefault();
          void exitFullscreen();
        } else if (selectedObjIndices.length > 0 || selectedObjIndex !== null) {
          selectObjects([]);
        } else if (selectedAnnotIndex !== null) {
          setSelectedAnnotIndex(null);
        } else if (!isEditable && mode !== "view") {
          setCalibratingScale(false);
          setMode("view");
        }
        return;
      }

      if (
        isEditable ||
        modal ||
        passwordPrompt ||
        fileMenuOpen ||
        closePrompt ||
        dupOpenPrompt ||
        updates.confirming
      ) {
        return;
      }

      if (isFullscreen && activeTab) {
        if (
          e.key === "ArrowRight" ||
          e.key === "ArrowDown" ||
          e.key === "PageDown" ||
          e.key === "Enter" ||
          e.key === " " ||
          e.code === "Space"
        ) {
          e.preventDefault();
          jumpToPage(activeTab.currentPage + 1);
          return;
        }
        if (
          e.key === "ArrowLeft" ||
          e.key === "ArrowUp" ||
          e.key === "PageUp" ||
          e.key === "Backspace"
        ) {
          e.preventDefault();
          jumpToPage(activeTab.currentPage - 1);
          return;
        }
        if (e.key === "Home") {
          e.preventDefault();
          jumpToPage(0);
          return;
        }
        if (e.key === "End") {
          e.preventDefault();
          jumpToPage(activeTab.doc.page_count - 1);
          return;
        }
      }

      if (!e.ctrlKey && !e.metaKey && !e.altKey && activeTab) {
        const lower = e.key.toLowerCase();
        if (lower === "h") {
          setMode("hand");
          return;
        }
        if (lower === "v") {
          setMode("view");
          return;
        }
      }

      // The search box reads PDFs; a Markdown tab keeps the find bar of the web view.
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f" && activeTab?.kind !== "markdown") {
        e.preventDefault();
        if (!modal) searchInputRef.current?.select();
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "p" && activeTab) {
        e.preventDefault();
        setModal(activeTab.kind === "markdown" ? "md_export" : "print");
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "r" && activeTab?.kind === "pdf") {
        e.preventDefault();
        setShowRulers((v) => !v);
        return;
      }

      if (
        (e.ctrlKey || e.metaKey) &&
        (e.key.toLowerCase() === "u" || e.key === "'") &&
        activeTab?.kind === "pdf"
      ) {
        e.preventDefault();
        setShowGrid((v) => !v);
        return;
      }

      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z" && activeTab) {
        e.preventDefault();
        if (activeTab.kind === "markdown") {
          mdEditorRef.current?.undo();
          return;
        }
        void pdfApi
          .undo(activeTab.doc.doc_id)
          .then((d) => updateActiveDoc(d))
          .catch((err) => notify(tRef.current.errUndo(String(err))));
      } else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "y" && activeTab) {
        e.preventDefault();
        if (activeTab.kind === "markdown") {
          mdEditorRef.current?.redo();
          return;
        }
        void pdfApi
          .redo(activeTab.doc.doc_id)
          .then((d) => updateActiveDoc(d))
          .catch((err) => notify(tRef.current.errRedo(String(err))));
      } else if (
        e.key === "Delete" &&
        selectedAnnotIndex !== null &&
        activeTab
      ) {
        e.preventDefault();
        const pg = activeTab.currentPage;
        const idxToDel = selectedAnnotIndex;
        void pdfApi
          .deletePageAnnotation(activeTab.doc.doc_id, pg, idxToDel)
          .then((d) => {
            setSelectedAnnotIndex(null);
            updateActiveDoc(d, tRef.current.toastAnnotDeleted, pg);
          })
          .catch((err) => notify(tRef.current.errAnnot(String(err))));
      } else if (
        (e.key === "Delete" || e.key === "Backspace") &&
        mode === "edit_object" &&
        selectedObjIndices.length > 0 &&
        activeTab
      ) {
        e.preventDefault();
        const pg = activeTab.currentPage;
        const targets = [...selectedObjIndices];
        const op =
          targets.length === 1
            ? pdfApi.deleteObject(activeTab.doc.doc_id, pg, targets[0])
            : pdfApi.deleteObjectsBatch(activeTab.doc.doc_id, pg, targets);
        void op
          .then((d) => {
            selectObjects([]);
            updateActiveDoc(d, tRef.current.toastObjectDeleted, pg);
          })
          .catch((err) => notify(tRef.current.errDeleteObj(String(err))));
      } else if (
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "d" &&
        mode === "edit_object" &&
        selectedObjIndices.length > 0 &&
        activeTab
      ) {
        e.preventDefault();
        const pg = activeTab.currentPage;
        const targets = [...selectedObjIndices];
        void pdfApi
          .duplicateObjects(activeTab.doc.doc_id, pg, targets, 0.02, 0.02)
          .then(([d, newIdxs]) => {
            selectObjects(newIdxs);
            updateActiveDoc(d, tRef.current.toastDuplicated, pg);
          })
          .catch((err) => notify(tRef.current.errTransformObj(String(err))));
      } else if (
        mode === "edit_object" &&
        selectedObjIndices.length > 0 &&
        activeTab &&
        (e.key === "ArrowLeft" ||
          e.key === "ArrowRight" ||
          e.key === "ArrowUp" ||
          e.key === "ArrowDown")
      ) {
        e.preventDefault();
        const pg = activeTab.currentPage;
        const pMeta = activeTab.doc.pages[pg];
        const stepPt = e.shiftKey ? 10 : 1;
        const stepX = stepPt / Math.max(1, pMeta?.width_pt ?? 595.28);
        const stepY = stepPt / Math.max(1, pMeta?.height_pt ?? 841.89);
        const dx = e.key === "ArrowLeft" ? -stepX : e.key === "ArrowRight" ? stepX : 0;
        const dy = e.key === "ArrowUp" ? -stepY : e.key === "ArrowDown" ? stepY : 0;
        const targets = [...selectedObjIndices];
        const op =
          targets.length === 1
            ? pdfApi.transformObject(activeTab.doc.doc_id, pg, targets[0], dx, dy, 1.0, 1.0, 0)
            : pdfApi.transformObjectsBatch(activeTab.doc.doc_id, pg, targets, dx, dy, 1.0, 1.0, 0, false, false);
        void op
          .then((d) => updateActiveDoc(d, undefined, pg))
          .catch((err) => notify(tRef.current.errTransformObj(String(err))));
      } else if (e.key === "PageDown" && activeTab) {
        e.preventDefault();
        jumpToPage(activeTab.currentPage + 1);
      } else if (e.key === "PageUp" && activeTab) {
        e.preventDefault();
        jumpToPage(activeTab.currentPage - 1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    activeTab,
    mode,
    selectedObjIndex,
    selectedObjIndices,
    selectedAnnotIndex,
    selectObjects,
    modal,
    passwordPrompt,
    fileMenuOpen,
    closePrompt,
    dupOpenPrompt,
    tabContextMenu,
    updates.confirming,
    requestCloseTabs,
    handleSave,
    updateActiveDoc,
    notify,
    jumpToPage,
    isFullscreen,
    toggleFullscreen,
    exitFullscreen,
  ]);

  // Load page annotations when active page or revision changes (PDF only)
  useEffect(() => {
    if (!activeTab || activeTab.kind !== "pdf") {
      setPageAnnotations([]);
      return;
    }
    let alive = true;
    pdfApi
      .listPageAnnotations(activeTab.doc.doc_id, activeTab.currentPage)
      .then((list) => {
        if (alive) setPageAnnotations(list);
      })
      .catch(() => {
        if (alive) setPageAnnotations([]);
      });
    return () => {
      alive = false;
    };
  }, [
    activeTab?.kind,
    activeTab?.doc.doc_id,
    activeTab?.currentPage,
    activeTab?.globalRenderRev,
    activeTab?.pageRevisions,
  ]);

  const handleCopyText = useCallback(
    (txt: string) => {
      navigator.clipboard?.writeText(txt).catch(() => {});
      notify(tRef.current.toastCopiedText(txt.length));
    },
    [notify]
  );

  const handlePickStampImage = useCallback(async () => {
    const picked = await pdfApi.pickImageFile();
    if (!picked || Array.isArray(picked)) return null;
    const src = { imagePath: picked, pngBytes: null };
    setActiveStampSource(src);
    setMode("annotate");
    setAnnotTool("stamp");
    return src;
  }, []);

  const handleAddAnnotation = useCallback(
    async (pageIdx: number, req: CreateAnnotationReq) => {
      if (!activeTab) return;
      try {
        let finalReq = req;
        if (req.kind === "stamp" && !req.image_path && !req.png_bytes) {
          let src = activeStampSource;
          if (!src) {
            src = await handlePickStampImage();
          }
          if (!src) return;
          finalReq = {
            ...req,
            image_path: src.imagePath,
            png_bytes: src.pngBytes,
            remove_white_bg: stampRemoveWhiteBg,
            white_threshold: stampWhiteThreshold,
          };
        }
        const updated = await pdfApi.addPageAnnotation(activeTab.doc.doc_id, pageIdx, finalReq);
        updateActiveDoc(updated, tRef.current.toastAnnotAdded, pageIdx);
      } catch (err) {
        notify(tRef.current.errAnnot(String(err)));
      }
    },
    [
      activeTab,
      activeStampSource,
      handlePickStampImage,
      stampRemoveWhiteBg,
      stampWhiteThreshold,
      updateActiveDoc,
      notify,
    ]
  );

  const handleDeleteAnnotationOnPage = useCallback(
    async (pageIdx: number, annotIdx: number) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.deletePageAnnotation(tb.doc.doc_id, pageIdx, annotIdx);
        setSelectedAnnotIndex((cur) => (cur === annotIdx ? null : cur));
        updateActiveDoc(updated, tRef.current.toastAnnotDeleted, pageIdx);
      } catch (err) {
        notify(tRef.current.errAnnot(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleDeleteAnnotation = useCallback(
    async (annotIdx: number) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      await handleDeleteAnnotationOnPage(tb.currentPage, annotIdx);
    },
    [handleDeleteAnnotationOnPage]
  );

  const handleUpdateAnnotation = useCallback(
    async (
      pageIdx: number,
      annotIdx: number,
      newRect: NormRect | null,
      newColor: [number, number, number, number] | null,
      newContents: string | null
    ) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.updatePageAnnotation(
          tb.doc.doc_id,
          pageIdx,
          annotIdx,
          newRect,
          newColor,
          newContents
        );
        updateActiveDoc(updated, undefined, pageIdx);
      } catch (err) {
        notify(tRef.current.errAnnot(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleApplyRedactions = useCallback(async () => {
    const tb = activeTabRef.current;
    if (!tb || pendingRedactions.length === 0) return;
    const fillRgba: [number, number, number, number] =
      redactFill === "black" ? [0, 0, 0, 255] : [255, 255, 255, 255];
    const byPage = new Map<number, NormRect[]>();
    for (const item of pendingRedactions) {
      const list = byPage.get(item.pageIndex) ?? [];
      list.push(item.rect);
      byPage.set(item.pageIndex, list);
    }
    let lastUpdated: DocInfo | null = null;
    const succeededPages = new Set<number>();
    try {
      for (const [pg, rects] of byPage.entries()) {
        lastUpdated = await pdfApi.applyRedactions(tb.doc.doc_id, pg, rects, fillRgba);
        succeededPages.add(pg);
      }
      setPendingRedactions([]);
      if (lastUpdated) {
        updateActiveDoc(
          lastUpdated,
          tRef.current.toastRedacted,
          byPage.size === 1 ? Array.from(byPage.keys())[0] : undefined
        );
      }
    } catch (err) {
      if (lastUpdated) {
        setPendingRedactions((prev) => prev.filter((item) => !succeededPages.has(item.pageIndex)));
        updateActiveDoc(
          lastUpdated,
          undefined,
          succeededPages.size === 1 ? Array.from(succeededPages)[0] : undefined
        );
      }
      const msg = String(err);
      const nestedPage = msg.match(/REDACT_NESTED: page (\d+)/)?.[1];
      notify(nestedPage ? tRef.current.errRedactNested(Number(nestedPage)) : tRef.current.errGeneric(msg));
    }
  }, [pendingRedactions, redactFill, updateActiveDoc, notify]);

  const handleFlattenAnnotations = useCallback(
    async (allPages = false) => {
      if (!activeTab) return;
      const pages = allPages
        ? activeTab.doc.pages.map((p) => p.index)
        : [activeTab.currentPage];
      try {
        const updated = await pdfApi.flattenPageAnnotations(activeTab.doc.doc_id, pages);
        setSelectedAnnotIndex(null);
        updateActiveDoc(
          updated,
          tRef.current.toastFlattened,
          allPages ? undefined : activeTab.currentPage
        );
      } catch (err) {
        notify(tRef.current.errAnnot(String(err)));
      }
    },
    [activeTab, updateActiveDoc, notify]
  );

  const handlePlaceSignature = useCallback(
    async (pngBytes: number[]) => {
      setActiveStampSource({ imagePath: null, pngBytes });
      if (!activeTab) return;
      await handleAddAnnotation(activeTab.currentPage, {
        kind: "stamp",
        image_path: null,
        png_bytes: pngBytes,
        rect: { x: 0.35, y: 0.72, w: 0.24, h: 0.1 },
        remove_white_bg: true,
        white_threshold: 240,
      });
    },
    [activeTab, handleAddAnnotation]
  );

  const handleAddMeasurement = useCallback((item: Omit<MeasurementItem, "id">) => {
    setMeasurements((prev) => [
      ...prev,
      { ...item, id: `m-${Date.now()}-${Math.random().toString(36).slice(2, 6)}` },
    ]);
  }, []);

  const handleFinishCalibrate = useCallback(
    (distPt: number, realMm: number) => {
      if (distPt > 0 && realMm > 0) {
        const mmPerPt = realMm / distPt;
        setCalibratedMmPerPt(mmPerPt);
        setCalibratingScale(false);
        setMode("view");
        notify(tRef.current.measureCalibrateDone(mmPerPt));
      }
    },
    [notify]
  );

  const handleBurnMeasurement = useCallback(
    async (m: MeasurementItem) => {
      if (!activeTab) return;
      try {
        if (m.kind === "distance" && m.points.length >= 2) {
          const updated = await pdfApi.addPageAnnotation(activeTab.doc.doc_id, m.pageIndex, {
            kind: "arrow",
            start: m.points[0],
            end: m.points[1],
            color_rgba: [229, 77, 46, 255],
            stroke_width: 1.5,
            label: m.label,
          });
          updateActiveDoc(updated, tRef.current.toastAnnotAdded, m.pageIndex);
        } else if (m.points.length >= 2) {
          const pLast = m.points[m.points.length - 1];
          const updated = await pdfApi.addTextObject(
            activeTab.doc.doc_id,
            m.pageIndex,
            m.label,
            Math.max(0.02, Math.min(0.85, pLast[0])),
            Math.max(0.02, Math.min(0.95, pLast[1])),
            "Arial",
            true,
            false,
            11,
            [229, 77, 46, 255]
          );
          updateActiveDoc(updated, tRef.current.toastTextAdded, m.pageIndex);
        }
      } catch (err) {
        notify(tRef.current.errAnnot(String(err)));
      }
    },
    [activeTab, updateActiveDoc, notify]
  );

  const handleZoomChange = useCallback(
    (z: number) => {
      if (!activeDocId) return;
      setTabs((prev) =>
        prev.map((tb) => (tb.doc.doc_id === activeDocId ? { ...tb, zoom: z } : tb))
      );
    },
    [activeDocId]
  );

  const handleCloseLeft = useCallback(() => setLeftOpen(false), []);
  const handleCloseRight = useCallback(() => {
    setRightOpen(false);
  }, []);

  const handleTransformObj = useCallback(
    async (
      targetPage: number,
      objIdx: number,
      dx: number,
      dy: number,
      sx: number,
      sy: number
    ) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.transformObject(
          tb.doc.doc_id,
          targetPage,
          objIdx,
          dx,
          dy,
          sx,
          sy,
          0
        );
        updateActiveDoc(updated, undefined, targetPage);
      } catch (err) {
        notify(tRef.current.errTransformObj(String(err)));
        throw err;
      }
    },
    [updateActiveDoc, notify]
  );

  const handleTransformObjectsBatch = useCallback(
    async (
      targetPage: number,
      objIndices: number[],
      dx: number,
      dy: number,
      sx: number,
      sy: number,
      rotDeg: number,
      flipH: boolean,
      flipV: boolean
    ) => {
      const tb = activeTabRef.current;
      if (!tb || objIndices.length === 0) return;
      try {
        const updated =
          objIndices.length === 1 && !flipH && !flipV
            ? await pdfApi.transformObject(
                tb.doc.doc_id,
                targetPage,
                objIndices[0],
                dx,
                dy,
                sx,
                sy,
                rotDeg
              )
            : await pdfApi.transformObjectsBatch(
                tb.doc.doc_id,
                targetPage,
                objIndices,
                dx,
                dy,
                sx,
                sy,
                rotDeg,
                flipH,
                flipV
              );
        updateActiveDoc(updated, undefined, targetPage);
      } catch (err) {
        notify(tRef.current.errTransformObj(String(err)));
        throw err;
      }
    },
    [updateActiveDoc, notify]
  );

  const handleStyleObjExt = useCallback(
    async (req: ObjectStyleExtReq) => {
      const tb = activeTabRef.current;
      if (!tb || req.obj_indices.length === 0) return;
      const pg = tb.currentPage;
      try {
        const updated = await pdfApi.setObjectStyleExt(tb.doc.doc_id, pg, req);
        updateActiveDoc(updated, undefined, pg);
      } catch (err) {
        notify(tRef.current.errStyleObj(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleReorderZStep = useCallback(
    async (zMode: "front" | "forward" | "backward" | "back") => {
      const tb = activeTabRef.current;
      const curIdx = selectedObjIndexRef.current;
      if (!tb || curIdx === null) return;
      const pg = tb.currentPage;
      try {
        if (zMode === "front" || zMode === "back") {
          const toFront = zMode === "front";
          const optimisticIdx = toFront ? Math.max(0, objects.length - 1) : 0;
          selectedObjIndexRef.current = optimisticIdx;
          pendingObjSelectRef.current = zMode;
          const updated = await pdfApi.reorderObjectZ(tb.doc.doc_id, pg, curIdx, toFront);
          selectSingleObj(optimisticIdx);
          updateActiveDoc(updated, undefined, pg);
        } else {
          const curPos = objects.findIndex((o) => o.index === curIdx);
          const targetSlot =
            curPos >= 0
              ? zMode === "forward"
                ? Math.min(objects.length - 1, curPos + 1)
                : Math.max(0, curPos - 1)
              : 0;
          pendingObjSelectRef.current = { slot: targetSlot };
          const updated = await pdfApi.reorderObjectZStep(tb.doc.doc_id, pg, curIdx, zMode);
          updateActiveDoc(updated, undefined, pg);
        }
      } catch (err) {
        pendingObjSelectRef.current = null;
        notify(tRef.current.errReorderZ(String(err)));
      }
    },
    [objects, selectSingleObj, updateActiveDoc, notify]
  );

  const handleAlignObjects = useCallback(
    async (op: string) => {
      const tb = activeTabRef.current;
      const targets = selectedObjIndicesRef.current;
      if (!tb || targets.length < 2) return;
      const pg = tb.currentPage;
      try {
        const updated = await pdfApi.alignObjects(tb.doc.doc_id, pg, targets, op);
        updateActiveDoc(updated, undefined, pg);
      } catch (err) {
        notify(tRef.current.errTransformObj(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleDuplicateObjects = useCallback(async () => {
    const tb = activeTabRef.current;
    const targets = selectedObjIndicesRef.current;
    if (!tb || targets.length === 0) return;
    const pg = tb.currentPage;
    try {
      const [updated, newIndices] = await pdfApi.duplicateObjects(tb.doc.doc_id, pg, targets, 0.02, 0.02);
      selectObjects(newIndices);
      updateActiveDoc(updated, tRef.current.toastDuplicated, pg);
    } catch (err) {
      notify(tRef.current.errTransformObj(String(err)));
    }
  }, [selectObjects, updateActiveDoc, notify]);

  const handleDeleteSelectedObjs = useCallback(async () => {
    const tb = activeTabRef.current;
    const targets = selectedObjIndicesRef.current;
    if (!tb || targets.length === 0) return;
    const pg = tb.currentPage;
    try {
      const updated =
        targets.length === 1
          ? await pdfApi.deleteObject(tb.doc.doc_id, pg, targets[0])
          : await pdfApi.deleteObjectsBatch(tb.doc.doc_id, pg, targets);
      selectObjects([]);
      updateActiveDoc(updated, tRef.current.toastObjectDeleted, pg);
    } catch (err) {
      notify(tRef.current.errDeleteObj(String(err)));
    }
  }, [selectObjects, updateActiveDoc, notify]);

  const handleInsertShape = useCallback(
    async (kind: "rect" | "round_rect" | "ellipse" | "line" | "arrow") => {
      const tb = activeTabRef.current;
      if (!tb) return;
      const pg = tb.currentPage;
      try {
        pendingObjSelectRef.current = "last_path";
        let updated: DocInfo;
        if (kind === "rect") {
          updated = await pdfApi.insertRectObject(
            tb.doc.doc_id,
            pg,
            { x: 0.2, y: 0.2, w: 0.3, h: 0.15 },
            [255, 255, 255, 0],
            [217, 74, 39, 255],
            2.0
          );
        } else {
          const isSeg = kind === "line" || kind === "arrow";
          const req: InsertShapeReq = {
            kind,
            norm_rect: isSeg
              ? { x: 0.24, y: 0.35, w: 0.34, h: 0.08 }
              : { x: 0.24, y: 0.24, w: 0.28, h: 0.16 },
            fill_rgba: [255, 255, 255, 0],
            stroke_rgba: [37, 99, 235, 255],
            stroke_width: 2.0,
          };
          updated = await pdfApi.insertShapeObject(tb.doc.doc_id, pg, req);
        }
        setMode("edit_object");
        updateActiveDoc(
          updated,
          kind === "rect" ? tRef.current.toastRectInserted : tRef.current.toastShapeInserted,
          pg
        );
      } catch (err) {
        pendingObjSelectRef.current = null;
        notify(tRef.current.errInsertRect(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleReplaceImage = useCallback(async () => {
    const tb = activeTabRef.current;
    const curIdx = selectedObjIndexRef.current;
    if (!tb || curIdx === null) return;
    const img = await pdfApi.pickImageFile();
    if (!img || Array.isArray(img)) return;
    const pg = tb.currentPage;
    try {
      const updated = await pdfApi.replaceImageObject(tb.doc.doc_id, pg, curIdx, img);
      updateActiveDoc(updated, tRef.current.toastImageReplaced, pg);
    } catch (err) {
      notify(tRef.current.errInsertImage(String(err)));
    }
  }, [updateActiveDoc, notify]);

  const handleUngroupForm = useCallback(async () => {
    const tb = activeTabRef.current;
    const curIdx = selectedObjIndexRef.current;
    if (!tb || curIdx === null) return;
    const pg = tb.currentPage;
    try {
      const updated = await pdfApi.ungroupFormObject(tb.doc.doc_id, pg, curIdx);
      selectObjects([]);
      updateActiveDoc(updated, tRef.current.toastFormUngrouped, pg);
    } catch (err) {
      notify(tRef.current.errTransformObj(String(err)));
    }
  }, [selectObjects, updateActiveDoc, notify]);

  const handleJoinParagraphs = useCallback(
    async (pageIdx: number, paras: ParagraphInfo[]) => {
      const tb = activeTabRef.current;
      if (!tb || paras.length < 2) return;
      const objIndices = Array.from(new Set(paras.flatMap((p) => p.obj_indices)));
      try {
        const updated = await pdfApi.joinTextBlocks(tb.doc.doc_id, pageIdx, objIndices);
        updateActiveDoc(updated, tRef.current.toastJoinedText, pageIdx);
      } catch (err) {
        notify(tRef.current.errReplaceText(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleSplitTextBlock = useCallback(
    async (req: ReplaceParagraphReq, charsBefore: number) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.splitTextBlock(tb.doc.doc_id, req, charsBefore);
        updateActiveDoc(updated, tRef.current.toastSplitText, req.page_index);
      } catch (err) {
        notify(tRef.current.errReplaceText(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleReplaceText = useCallback(
    async (
      targetPage: number,
      objIdx: number,
      text: string,
      font: string,
      bold: boolean,
      italic: boolean,
      size: number,
      rgba: [number, number, number, number]
    ) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.replaceTextObject(
          tb.doc.doc_id,
          targetPage,
          objIdx,
          text,
          font,
          bold,
          italic,
          size,
          rgba
        );
        updateActiveDoc(updated, tRef.current.toastTextReplaced, targetPage);
      } catch (err) {
        notify(tRef.current.errReplaceText(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleReplaceParagraph = useCallback(
    async (req: ReplaceParagraphReq) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.replaceParagraphText(tb.doc.doc_id, req);
        updateActiveDoc(updated, tRef.current.toastParagraphUpdated, req.page_index);
      } catch (err) {
        notify(tRef.current.errReplaceText(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleSetShapeText = useCallback(
    async (pageIdx: number, objIdx: number, spec: ShapeTextSpec) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.setShapeText(tb.doc.doc_id, pageIdx, objIdx, spec);
        updateActiveDoc(updated, tRef.current.toastShapeTextUpdated, pageIdx);
      } catch (err) {
        notify(tRef.current.errReplaceText(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const handleAddText = useCallback(
    async (
      targetPage: number,
      text: string,
      nx: number,
      ny: number,
      font: string,
      bold: boolean,
      italic: boolean,
      size: number,
      rgba: [number, number, number, number]
    ) => {
      const tb = activeTabRef.current;
      if (!tb) return;
      try {
        const updated = await pdfApi.addTextObject(
          tb.doc.doc_id,
          targetPage,
          text,
          nx,
          ny,
          font,
          bold,
          italic,
          size,
          rgba
        );
        updateActiveDoc(updated, tRef.current.toastTextAdded, targetPage);
      } catch (err) {
        notify(tRef.current.errAddText(String(err)));
      }
    },
    [updateActiveDoc, notify]
  );

  const selectedObj = objects.find((o) => o.index === selectedObjIndex) ?? null;
  const selectedObjs = objects.filter((o) => selectedObjIndices.includes(o.index));

  const handleOpenFiles = async () => {
    const picked = await mdApi.pickOpenDocuments(true);
    if (!picked) return;
    const arr = Array.isArray(picked) ? picked : [picked];
    for (const p of sortPathsByName(arr)) await openPath(p);
  };

  const handleOpenPdfFilesForCombine = useCallback(async () => {
    const picked = await pdfApi.pickPdfFiles(true);
    if (!picked) return;
    const arr = Array.isArray(picked) ? picked : [picked];
    for (const p of sortPathsByName(arr)) await openPath(p);
  }, [openPath]);

  const handleNewBlank = async () => {
    try {
      const info = await pdfApi.createBlankPdf();
      setTabs((prev) => [
        ...prev,
        {
          kind: "pdf",
          doc: info,
          currentPage: 0,
          zoom: 1.0,
          bookmarks: [],
          signatures: [],
          pageRevisions: {},
          globalRenderRev: 1,
          searchQuery: "",
          searchMatches: [],
        },
      ]);
      setActiveDocId(info.doc_id);
    } catch (err) {
      notify(t.errNewBlank(String(err)));
    }
  };

  const handleNewMarkdown = async () => {
    try {
      const mdInfo = await mdApi.createBlankMarkdown();
      const shim = mdInfoToDocShim(mdInfo);
      setTabs((prev) => [
        ...prev,
        {
          kind: "markdown",
          doc: shim,
          currentPage: 0,
          zoom: 1.0,
          bookmarks: [],
          signatures: [],
          pageRevisions: {},
          globalRenderRev: 1,
          searchQuery: "",
          searchMatches: [],
          md: mdInfo,
          mdViewMode: "split",
          mdHeadings: [],
          mdDiskChanged: false,
          mdActiveHeadingId: null,
        },
      ]);
      setActiveDocId(mdInfo.doc_id);
    } catch (err) {
      notify(t.errGeneric(String(err)));
    }
  };

  const handleUndo = async () => {
    if (!activeTab) return;
    if (activeTab.kind === "markdown") {
      mdEditorRef.current?.undo();
      return;
    }
    try {
      updateActiveDoc(await pdfApi.undo(activeTab.doc.doc_id));
    } catch (err) {
      notify(t.errUndo(String(err)));
    }
  };

  const handleRedo = async () => {
    if (!activeTab) return;
    if (activeTab.kind === "markdown") {
      mdEditorRef.current?.redo();
      return;
    }
    try {
      updateActiveDoc(await pdfApi.redo(activeTab.doc.doc_id));
    } catch (err) {
      notify(t.errRedo(String(err)));
    }
  };

  // Markdown workspace callbacks & external disk-change check
  const handleMdContentChange = useCallback((docId: string, nextContent: string) => {
    setTabs((prev) =>
      prev.map((tb) => {
        if (tb.doc.doc_id !== docId || !tb.md) return tb;
        const nextMd: MdDocInfo = {
          ...tb.md,
          content: nextContent,
          dirty: true,
          revision: tb.md.revision + 1,
        };
        return {
          ...tb,
          md: nextMd,
          doc: mdInfoToDocShim(nextMd, tb.doc),
        };
      })
    );
    const oldTimer = mdSyncTimersRef.current.get(docId);
    if (oldTimer !== undefined) window.clearTimeout(oldTimer);
    const tmr = window.setTimeout(() => {
      mdSyncTimersRef.current.delete(docId);
      void mdApi.updateMarkdownContent(docId, nextContent, true).catch(() => {});
    }, 280);
    mdSyncTimersRef.current.set(docId, tmr);
  }, []);

  const handleMdParsedMeta = useCallback(
    (docId: string, headings: MdHeadingItem[], stats: MdDocStats, meta: Record<string, string>) => {
      setTabs((prev) =>
        prev.map((tb) => {
          if (tb.doc.doc_id !== docId) return tb;
          const prevH = tb.mdHeadings ?? [];
          const sameHeadings =
            prevH.length === headings.length &&
            prevH.every(
              (h, idx) =>
                h.id === headings[idx].id &&
                h.line === headings[idx].line &&
                h.text === headings[idx].text
            );
          const sameStats =
            tb.mdStats?.wordCount === stats.wordCount &&
            tb.mdStats?.lineCount === stats.lineCount;
          if (sameHeadings && sameStats) return tb;
          return {
            ...tb,
            mdHeadings: headings,
            mdStats: stats,
            mdMeta: meta,
          };
        })
      );
    },
    []
  );

  const handleMdActiveHeadingChange = useCallback((docId: string, headingId: string | null) => {
    setTabs((prev) =>
      prev.map((tb) =>
        tb.doc.doc_id === docId && tb.mdActiveHeadingId !== headingId
          ? { ...tb, mdActiveHeadingId: headingId }
          : tb
      )
    );
  }, []);

  const handleMdReload = useCallback(
    async (docId: string) => {
      try {
        const reloaded = await mdApi.reloadMarkdown(docId);
        setTabs((prev) =>
          prev.map((tb) =>
            tb.doc.doc_id === docId
              ? {
                  ...tb,
                  md: reloaded,
                  doc: mdInfoToDocShim(reloaded, tb.doc),
                  mdDiskChanged: false,
                }
              : tb
          )
        );
        notify(tRef.current.mdToastReloaded);
      } catch (err) {
        notify(tRef.current.errGeneric(String(err)));
      }
    },
    [notify]
  );

  const handleMdViewModeChange = useCallback((docId: string, nextMode: MdViewMode) => {
    setTabs((prev) =>
      prev.map((tb) => (tb.doc.doc_id === docId ? { ...tb, mdViewMode: nextMode } : tb))
    );
  }, []);

  const handleMdInsertFormat = useCallback((kind: MdFormatKind) => {
    mdEditorRef.current?.insertFormat(kind);
  }, []);

  const handleOpenGeneratedPdfTab = useCallback(
    (created: DocInfo, toastMsg: string) => {
      void pdfApi
        .getBookmarks(created.doc_id)
        .catch(() => [])
        .then((bookmarks) => {
          setTabs((prev) => [
            ...prev,
            {
              kind: "pdf",
              doc: created,
              currentPage: 0,
              zoom: 1.0,
              bookmarks,
              signatures: [],
              pageRevisions: {},
              globalRenderRev: 1,
              searchQuery: "",
              searchMatches: [],
            },
          ]);
          setActiveDocId(created.doc_id);
          notify(toastMsg);
        });
    },
    [notify]
  );

  const handleQuickConvertMdToPdfTab = useCallback(async () => {
    const tb = activeTabRef.current;
    if (!tb || tb.kind !== "markdown" || !tb.md || mdConvertingPdf) return;
    const baseName = tb.doc.file_name.replace(/\.(md|markdown)$/i, "") || "document";
    setMdConvertingPdf(true);
    try {
      const { buildPrintHtml } = await import("./markdown/mdPrintTemplate");
      const built = await buildPrintHtml({
        title: baseName,
        author: tb.mdMeta?.author || "",
        markdown: tb.md.content,
        docId: tb.doc.doc_id,
        template: "report",
        includeToc: false,
        pageSize: "A4",
        orientation: "portrait",
        marginsMm: { top: 18, right: 18, bottom: 18, left: 18 },
        themeForMermaid: theme,
      });
      const created = await mdApi.convertMarkdownToPdfTab(
        built.html,
        {
          page_size: "A4",
          orientation: "portrait",
          margin_top_mm: 18,
          margin_bottom_mm: 18,
          margin_left_mm: 18,
          margin_right_mm: 18,
          scale: 1.0,
          print_backgrounds: true,
          show_header_footer: false,
          header_title: baseName,
          footer_text: "",
          embed_bookmarks: true,
          pdf_title: tb.mdMeta?.title || baseName,
          pdf_author: tb.mdMeta?.author || "",
          headings: built.headings.map((h) => [h.text, h.level]),
        },
        `${baseName}.pdf`
      );
      handleOpenGeneratedPdfTab(created, tRef.current.mdToastConvertedPdfTab);
    } catch (err) {
      notify(tRef.current.errExport(String(err)));
    } finally {
      setMdConvertingPdf(false);
    }
  }, [mdConvertingPdf, theme, handleOpenGeneratedPdfTab, notify]);

  useEffect(() => {
    const onFocus = () => {
      const tb = activeTabRef.current;
      if (!tb || tb.kind !== "markdown" || !tb.doc.file_path) return;
      const docId = tb.doc.doc_id;
      const isDirty = tb.doc.dirty;
      void mdApi
        .checkMarkdownDiskChanged(docId)
        .then((res) => {
          if (!res.changed) return;
          if (!isDirty) {
            void handleMdReload(docId);
          } else {
            setTabs((prev) =>
              prev.map((x) => (x.doc.doc_id === docId ? { ...x, mdDiskChanged: true } : x))
            );
          }
        })
        .catch(() => {});
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [handleMdReload]);

  useEffect(() => {
    return () => {
      mdSyncTimersRef.current.forEach((tmr) => window.clearTimeout(tmr));
      mdSyncTimersRef.current.clear();
    };
  }, []);

  const handleSearch = async (overrideQuery?: string, overrideScope?: SearchScope) => {
    const scope = overrideScope ?? searchScopeRef.current;
    const tb = activeTabRef.current;
    const allTabs = tabsRef.current;
    if (scope === "current" && !tb) return;
    if (scope === "all" && allTabs.length === 0) return;

    const rawQ =
      overrideQuery !== undefined
        ? overrideQuery
        : scope === "all"
        ? globalSearchQuery
        : tb?.searchQuery ?? "";
    const q = rawQ.trim();

    if (overrideQuery !== undefined) {
      if (scope === "all") {
        setGlobalSearchQuery(overrideQuery);
      } else if (tb) {
        const tid = tb.doc.doc_id;
        setTabs((prev) =>
          prev.map((x) => (x.doc.doc_id === tid ? { ...x, searchQuery: overrideQuery } : x))
        );
      }
    }

    if (!q) {
      setSearchSuggestions([]);
      setSearchOcrPages(0);
      setSearchAllResults([]);
      if (scope === "all") {
        setTabs((prev) => prev.map((x) => ({ ...x, searchMatches: [] })));
      } else if (tb) {
        const targetDocId = tb.doc.doc_id;
        setTabs((prev) =>
          prev.map((x) => (x.doc.doc_id === targetDocId ? { ...x, searchMatches: [] } : x))
        );
      }
      return;
    }

    const docIds =
      scope === "all" ? allTabs.map((x) => x.doc.doc_id) : [tb!.doc.doc_id];

    setSearchBusy(true);
    try {
      const resp = await pdfApi.searchSmart(docIds, q, true);
      setSearchSuggestions(resp.suggestions ?? []);
      setSearchOcrPages(resp.total_ocr_pages ?? 0);

      if (scope === "all") {
        setSearchAllResults(resp.docs ?? []);
        const byDoc = new Map((resp.docs ?? []).map((d) => [d.doc_id, d.matches]));
        setTabs((prev) =>
          prev.map((x) => ({
            ...x,
            searchMatches: byDoc.get(x.doc.doc_id) ?? [],
          }))
        );
        const firstDocWithHit = (resp.docs ?? []).find((d) => d.matches.length > 0);
        if (firstDocWithHit) {
          setRightOpen(true);
          if (activeTabRef.current?.doc.doc_id !== firstDocWithHit.doc_id) {
            setActiveDocId(firstDocWithHit.doc_id);
          }
          const firstPage = firstDocWithHit.matches[0].page_index;
          setScrollRequest((sr) => ({ page: firstPage, seq: (sr?.seq ?? 0) + 1 }));
        } else if ((resp.suggestions ?? []).length > 0 || (resp.total_ocr_pages ?? 0) > 0) {
          setRightOpen(true);
        } else {
          notify(tRef.current.toastSearchEmpty);
        }
      } else {
        const targetDocId = tb!.doc.doc_id;
        const matches =
          (resp.docs ?? []).find((d) => d.doc_id === targetDocId)?.matches ?? [];
        setSearchAllResults([]);
        setTabs((prev) =>
          prev.map((x) => (x.doc.doc_id === targetDocId ? { ...x, searchMatches: matches } : x))
        );
        if (matches.length > 0) {
          if (activeTabRef.current?.doc.doc_id === targetDocId) {
            setRightOpen(true);
            jumpToPage(matches[0].page_index);
          }
        } else if ((resp.suggestions ?? []).length > 0 || (resp.total_ocr_pages ?? 0) > 0) {
          setRightOpen(true);
        } else {
          notify(tRef.current.toastSearchEmpty);
        }
      }
    } catch (err) {
      notify(tRef.current.errSearch(String(err)));
    } finally {
      setSearchBusy(false);
    }
  };

  const handleToggleSearchScope = (nextScope?: SearchScope) => {
    const resolved: SearchScope =
      nextScope ?? (searchScope === "current" ? "all" : "current");
    if (resolved === searchScope) return;
    if (resolved === "all" && !globalSearchQuery && activeTab?.searchQuery) {
      setGlobalSearchQuery(activeTab.searchQuery);
    }
    setSearchScope(resolved);
    searchScopeRef.current = resolved;
    const q = resolved === "all" ? globalSearchQuery || activeTab?.searchQuery || "" : activeTab?.searchQuery || "";
    if (q.trim()) {
      void handleSearch(q, resolved);
    } else {
      setSearchAllResults([]);
      setSearchSuggestions([]);
      setSearchOcrPages(0);
    }
  };

  const handleJumpToDocMatch = useCallback((docId: string, pageIndex: number) => {
    if (activeTabRef.current?.doc.doc_id !== docId) {
      setActiveDocId(docId);
    }
    if (docId.startsWith("md-")) {
      setMdJumpLine({ line: Math.max(1, pageIndex + 1), seq: ++mdJumpSeqRef.current });
      return;
    }
    setScrollRequest((sr) => ({ page: pageIndex, seq: (sr?.seq ?? 0) + 1 }));
    setTabs((prev) =>
      prev.map((tb) => (tb.doc.doc_id === docId ? { ...tb, currentPage: pageIndex } : tb))
    );
  }, []);

  // Sync maximized state for unified Windows 11 frameless titlebar controls
  const hasRealTauriWindow = () =>
    typeof window !== "undefined" &&
    Boolean(
      (window as unknown as { __TAURI_INTERNALS__?: { metadata?: unknown } }).__TAURI_INTERNALS__
        ?.metadata
    );

  useEffect(() => {
    if (!hasRealTauriWindow()) return;
    let disposed = false;
    let unlistenResize: (() => void) | null = null;
    try {
      const win = getCurrentWindow();
      const syncMax = () => {
        void win
          .isMaximized()
          .then((m) => {
            if (!disposed) setIsMaximized(m);
          })
          .catch(() => {});
      };
      syncMax();
      void win
        .onResized(() => {
          syncMax();
        })
        .then((fn) => {
          if (disposed) {
            try {
              Promise.resolve(fn()).catch(() => {});
            } catch {}
          } else {
            unlistenResize = fn;
          }
        })
        .catch(() => {});
    } catch {
      // Ignore in browser/mock environments
    }
    return () => {
      disposed = true;
      if (unlistenResize) {
        try {
          Promise.resolve(unlistenResize()).catch(() => {});
        } catch {}
      }
    };
  }, []);

  const handleWinMinimize = useCallback(() => {
    if (hasRealTauriWindow()) {
      void getCurrentWindow().minimize().catch(() => {});
    }
  }, []);

  const handleWinToggleMaximize = useCallback(() => {
    if (hasRealTauriWindow()) {
      void getCurrentWindow()
        .toggleMaximize()
        .then(() => getCurrentWindow().isMaximized())
        .then((m) => setIsMaximized(m))
        .catch(() => {});
    } else {
      setIsMaximized((v) => !v);
    }
  }, []);

  const handleWinClose = useCallback(() => {
    if (hasRealTauriWindow()) {
      void getCurrentWindow().close().catch(() => {});
    } else {
      window.dispatchEvent(new CustomEvent("rustpdf:close-requested"));
    }
  }, []);

  return (
    <>
    <div ref={appShellRef} className={`app-shell${isFullscreen ? " is-fullscreen" : ""}`}>
      {!isFullscreen && (
        <div className="qat-bar" data-tauri-drag-region>
        <div className="qat-left" data-tauri-drag-region>
          <img
            src="/logo.png"
            alt="RustPDF"
            className="titlebar-brand-icon"
            draggable={false}
            data-tauri-drag-region
          />
          <button
            type="button"
            data-tool="qat-open"
            className="qat-btn"
            title={t.openFile}
            onClick={() => void handleOpenFiles()}
          >
            <FolderOpen size={15} />
          </button>
          <button
            type="button"
            data-tool="qat-save"
            className="qat-btn"
            title={t.save}
            disabled={!activeTab}
            onClick={() => void handleSave()}
          >
            <Save size={15} />
          </button>
          <button
            type="button"
            data-tool="qat-print"
            className="qat-btn"
            title={t.printBtn}
            disabled={!activeTab}
            onClick={() => setModal(activeTab?.kind === "markdown" ? "md_export" : "print")}
          >
            <Printer size={15} />
          </button>
          <button
            type="button"
            data-tool="qat-save-as"
            className="qat-btn"
            title={t.saveAs}
            disabled={!activeTab}
            onClick={() => void handleSaveAs()}
          >
            <SaveAll size={15} />
          </button>
          <button
            type="button"
            data-tool="qat-new"
            className="qat-btn"
            title={t.newBlank}
            onClick={() => void handleNewBlank()}
          >
            <FilePlus2 size={15} />
          </button>

          <span className="qat-sep" />

          <button
            type="button"
            data-tool="qat-undo"
            className="qat-btn"
            title={t.undo}
            disabled={
              activeTab?.kind === "markdown"
                ? (activeTab.mdViewMode ?? "reader") === "reader"
                : !activeTab?.doc.can_undo
            }
            onClick={() => void handleUndo()}
          >
            <Undo2 size={15} />
          </button>
          <button
            type="button"
            data-tool="qat-redo"
            className="qat-btn"
            title={t.redo}
            disabled={
              activeTab?.kind === "markdown"
                ? (activeTab.mdViewMode ?? "reader") === "reader"
                : !activeTab?.doc.can_redo
            }
            onClick={() => void handleRedo()}
          >
            <Redo2 size={15} />
          </button>
        </div>

        <div className="qat-center" data-tauri-drag-region>
          <span
            className="qat-doc-label"
            data-tauri-drag-region
            title={activeTab ? activeTab.doc.file_path || activeTab.doc.file_name : t.appTitle}
          >
            {activeTab
              ? `${activeTab.doc.file_name}${activeTab.doc.dirty ? " *" : ""}`
              : t.appTitle}
          </span>
          <div className="qat-search">
            <Search size={13} />
            <input
              ref={searchInputRef}
              type="text"
              title={t.searchTip}
              placeholder={
                searchScope === "all" ? t.searchPlaceholderAll : t.searchPlaceholder
              }
              disabled={tabs.length === 0}
              value={activeSearchQuery}
              onChange={(e) => {
                const val = e.target.value;
                if (searchScope === "all") {
                  setGlobalSearchQuery(val);
                  if (!val.trim()) {
                    setSearchAllResults([]);
                    setSearchSuggestions([]);
                    setSearchOcrPages(0);
                    setTabs((prev) => prev.map((tb) => ({ ...tb, searchMatches: [] })));
                  }
                  return;
                }
                if (!activeDocId) return;
                if (!val.trim()) {
                  setSearchSuggestions([]);
                  setSearchOcrPages(0);
                }
                setTabs((prev) =>
                  prev.map((tb) =>
                    tb.doc.doc_id === activeDocId
                      ? {
                          ...tb,
                          searchQuery: val,
                          searchMatches: val.trim() ? tb.searchMatches : [],
                        }
                      : tb
                  )
                );
              }}
              onKeyDown={(e) => e.key === "Enter" && void handleSearch()}
            />
            <button
              type="button"
              className={`qat-scope-btn ${searchScope === "all" ? "active" : ""}`}
              data-tool="search-scope-toggle"
              disabled={tabs.length === 0}
              title={searchScope === "all" ? t.searchScopeAllTip : t.searchScopeCurrentTip}
              onClick={() => handleToggleSearchScope()}
            >
              {searchScope === "all" ? <Files size={12} /> : <FileText size={12} />}
              <span>{searchScope === "all" ? t.searchScopeAll : t.searchScopeCurrent}</span>
            </button>
            <button
              type="button"
              className="qat-search-btn"
              title={t.searchBtn}
              disabled={tabs.length === 0 || searchBusy}
              onClick={() => void handleSearch()}
            >
              <Search size={13} />
            </button>
          </div>
        </div>

        <div className="qat-right">
          <div className="header-actions">
            <button
              type="button"
              className={`icon-btn ${leftOpen ? "active" : ""}`}
              title={t.toggleLeftPanel}
              onClick={() => setLeftOpen((v) => !v)}
            >
              <PanelLeft size={14} />
            </button>
            <button
              type="button"
              className={`icon-btn ${rightOpen ? "active" : ""}`}
              title={t.toggleRightPanel}
              onClick={() => setRightOpen((v) => !v)}
            >
              <PanelRight size={14} />
            </button>
            <button
              type="button"
              className="icon-btn"
              data-tool="toggle-lang"
              onClick={handleToggleLang}
            >
              {lang.toUpperCase()}
            </button>
            <button
              type="button"
              className="icon-btn"
              data-tool="toggle-theme"
              onClick={handleToggleTheme}
            >
              {theme === "light" ? <Moon size={14} /> : <Sun size={14} />}
            </button>
          </div>

          <div className="win-controls">
            <button
              type="button"
              className="win-btn"
              data-tool="win-minimize"
              title={t.winMinimize}
              aria-label={t.winMinimize}
              onClick={handleWinMinimize}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                <path d="M1 5.5H9" stroke="currentColor" strokeWidth="1" fill="none" />
              </svg>
            </button>
            <button
              type="button"
              className="win-btn"
              data-tool="win-maximize"
              title={isMaximized ? t.winRestore : t.winMaximize}
              aria-label={isMaximized ? t.winRestore : t.winMaximize}
              onClick={handleWinToggleMaximize}
            >
              {isMaximized ? (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <path
                    d="M3 3V1.5H8.5V7H7M1.5 3H7V8.5H1.5Z"
                    stroke="currentColor"
                    strokeWidth="1"
                    fill="none"
                  />
                </svg>
              ) : (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <rect
                    x="1.5"
                    y="1.5"
                    width="7"
                    height="7"
                    stroke="currentColor"
                    strokeWidth="1"
                    fill="none"
                  />
                </svg>
              )}
            </button>
            <button
              type="button"
              className="win-btn win-btn-close"
              data-tool="win-close"
              title={t.winClose}
              aria-label={t.winClose}
              onClick={handleWinClose}
            >
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                <path
                  d="M1.5 1.5L8.5 8.5M8.5 1.5L1.5 8.5"
                  stroke="currentColor"
                  strokeWidth="1.1"
                  fill="none"
                />
              </svg>
            </button>
          </div>
        </div>
        </div>
      )}

      {!isFullscreen && activeTab?.kind === "markdown" ? (
        <MarkdownRibbon
          lang={lang}
          fileMenuOpen={fileMenuOpen}
          onToggleFileMenu={() => setFileMenuOpen((v) => !v)}
          viewMode={activeTab.mdViewMode ?? "reader"}
          onChangeViewMode={(nextMode) => handleMdViewModeChange(activeTab.doc.doc_id, nextMode)}
          zoom={activeTab.zoom}
          onZoomChange={handleZoomChange}
          isFullscreen={isFullscreen}
          onToggleFullscreen={() => void toggleFullscreen()}
          canReloadFromDisk={Boolean(activeTab.doc.file_path)}
          onReloadFromDisk={() => void handleMdReload(activeTab.doc.doc_id)}
          onInsertFormat={handleMdInsertFormat}
          onOpenExportModal={() => setModal("md_export")}
          onQuickConvertToPdfTab={() => void handleQuickConvertMdToPdfTab()}
          convertingPdf={mdConvertingPdf}
          collapsed={ribbonCollapsed}
        />
      ) : !isFullscreen ? (
        <Ribbon
          lang={lang}
          doc={activeTab?.doc ?? null}
          activeTab={ribbonTab}
          collapsed={ribbonCollapsed}
          setActiveTab={(tab) => {
            setFileMenuOpen(false);
            setRibbonCollapsed(false);
            setRibbonTab(tab);
          }}
          fileMenuOpen={fileMenuOpen}
          onToggleFileMenu={() => setFileMenuOpen((v) => !v)}
          mode={mode}
          setMode={setMode}
          scrollMode={scrollMode}
          onToggleScrollMode={toggleScrollMode}
          isFullscreen={isFullscreen}
          onToggleFullscreen={() => void toggleFullscreen()}
        zoom={activeTab?.zoom ?? 1}
        setZoom={handleZoomChange}
        onFitWidth={() => triggerFit("width")}
        onFitPage={() => triggerFit("page")}
        onOpen={handleOpenFiles}
        onRotateCurrent={async (delta) => {
          if (!activeTab) return;
          try {
            const updated = await pdfApi.rotatePages(
              activeTab.doc.doc_id,
              [activeTab.currentPage],
              delta
            );
            updateActiveDoc(updated);
          } catch (err) {
            notify(t.errRotate(String(err)));
          }
        }}
        onAutoRotate={async () => {
          if (!activeTab) return;
          try {
            const [recs, updated] = await pdfApi.smartAutoRotate(activeTab.doc.doc_id, true);
            const changed = recs.filter(([, d]) => d !== 0).length;
            if (updated) updateActiveDoc(updated, t.toastAutoRotated(changed));
          } catch (err) {
            notify(t.errAutoRotate(String(err)));
          }
        }}
        onInsertBlankPage={(position) => void handleInsertBlankPage(position)}
        onDeleteCurrentPage={() => void handleDeleteCurrentPage()}
        onInsertImage={async () => {
          if (!activeTab) return;
          const img = await pdfApi.pickImageFile();
          if (!img || Array.isArray(img)) return;
          const pg = activeTab.currentPage;
          try {
            pendingObjSelectRef.current = "front";
            const updated = await pdfApi.insertImageObject(
              activeTab.doc.doc_id,
              pg,
              img,
              { x: 0.25, y: 0.25, w: 0.35, h: 0.25 }
            );
            setMode("edit_object");
            updateActiveDoc(updated, t.toastImageInserted, pg);
          } catch (err) {
            pendingObjSelectRef.current = null;
            notify(t.errInsertImage(String(err)));
          }
        }}
        onInsertRect={() => void handleInsertShape("rect")}
        onInsertShape={(kind) => void handleInsertShape(kind)}
        onDeleteSelectedObj={() => void handleDeleteSelectedObjs()}
        onReorderObjZ={(toFront) => void handleReorderZStep(toFront ? "front" : "back")}
        hasSelectedObj={selectedObjIndices.length > 0}
        onOpenModal={setModal}
        annotTool={annotTool}
        onSelectAnnotTool={(tool) => {
          if (mode === "annotate" && annotTool === tool) {
            setMode("view");
          } else {
            setAnnotTool(tool);
            setMode("annotate");
          }
        }}
        measureTool={measureTool}
        onSelectMeasureTool={(tool) => {
          if (mode === "measure" && measureTool === tool && !calibratingScale) {
            setMode("view");
          } else {
            setCalibratingScale(false);
            setMeasureTool(tool);
            setMode("measure");
          }
        }}
        calibratingScale={calibratingScale}
        onStartCalibrate={() => {
          setMode("measure");
          setCalibratingScale((v) => !v);
        }}
        onFlattenCurrent={() => void handleFlattenAnnotations(false)}
        reflowView={reflowView}
        onToggleReflowView={() => setReflowView((v) => !v)}
        showRulers={showRulers}
        onToggleRulers={() => setShowRulers((v) => !v)}
        showGrid={showGrid}
        onToggleGrid={() => setShowGrid((v) => !v)}
        snapToGrid={snapToGrid}
        onToggleSnapGrid={() => setSnapToGrid((v) => !v)}
        guideCount={
          activeTab?.kind === "pdf"
            ? (activeTab.guides ?? []).filter((g) => g.pageIndex === activeTab.currentPage).length
            : 0
        }
        onClearPageGuides={() => {
          if (activeTab?.kind === "pdf") {
            handleClearPageGuides(activeTab.currentPage);
          }
        }}
      />
      ) : null}

      {!isFullscreen && (
        <div
          ref={docTabsBarRef}
          className={`doc-tabs-bar${dockPreview?.active ? " dock-target" : ""}`}
        >
        {dockPreview?.active && (
          <div className="dock-drop-banner" data-tool="dock-drop-banner">
            <Files size={13} />
            <span>{t.dockDropBanner(dockPreview.tabCount)}</span>
          </div>
        )}
        <button
          type="button"
          className={`start-tab-btn ${activeDocId === null && !launching ? "active" : ""}`}
          onClick={() => {
            setLaunching(false);
            setActiveDocId(null);
          }}
        >
          {t.startTab}
        </button>

        <div ref={docTabsRef} className="doc-tabs">
          {tabs.map((tb, tabIdx) => {
            const isDraggingThis = tabDrag?.docId === tb.doc.doc_id;
            const showDropBefore =
              !!tabDrag &&
              !tabDrag.isDetaching &&
              tabDrag.targetIndex !== tabDrag.sourceIndex &&
              tabDrag.targetIndex < tabDrag.sourceIndex &&
              tabIdx === tabDrag.targetIndex;
            const showDropAfter =
              !!tabDrag &&
              !tabDrag.isDetaching &&
              tabDrag.targetIndex !== tabDrag.sourceIndex &&
              tabDrag.targetIndex > tabDrag.sourceIndex &&
              tabIdx === tabDrag.targetIndex;
            return (
              <div
                key={tb.doc.doc_id}
                data-tool="doc-tab"
                data-doc-id={tb.doc.doc_id}
                className={`doc-tab ${tb.doc.doc_id === activeDocId ? "active" : ""}${
                  isDraggingThis ? " dragging" : ""
                }${showDropBefore ? " drop-before" : ""}${showDropAfter ? " drop-after" : ""}`}
                title={tb.doc.file_path || tb.doc.file_name}
                onMouseDown={(e) => handleTabMouseDown(e, tb, tabIdx)}
                onClick={() => {
                  if (suppressNextClickRef.current) {
                    suppressNextClickRef.current = false;
                    return;
                  }
                  setActiveDocId(tb.doc.doc_id);
                }}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setTabContextMenu({
                    docId: tb.doc.doc_id,
                    x: Math.max(8, Math.min(e.clientX, window.innerWidth - 260)),
                    y: Math.max(8, Math.min(e.clientY, window.innerHeight - 260)),
                  });
                }}
              >
                {tb.kind === "markdown" ? (
                  <span className="doc-kind-badge md">MD</span>
                ) : (
                  <span className="doc-kind-badge pdf">PDF</span>
                )}
                <span className="doc-tab-title">
                  {tb.doc.file_name}
                  {tb.doc.dirty ? " *" : ""}
                </span>
                <button
                  type="button"
                  className="doc-tab-close"
                  onClick={(e) => {
                    e.stopPropagation();
                    requestCloseTabs([tb.doc.doc_id]);
                  }}
                >
                  <X size={12} />
                </button>
              </div>
            );
          })}
        </div>

        <button
          type="button"
          className="doc-tab-add"
          title={t.openFile}
          onClick={() => void handleOpenFiles()}
        >
          <Plus size={14} />
        </button>

        <button
          type="button"
          className="doc-tab-collapse"
          data-tool="toggle-ribbon-collapse"
          title={ribbonCollapsed ? t.expandRibbon : t.collapseRibbon}
          aria-label={ribbonCollapsed ? t.expandRibbon : t.collapseRibbon}
          onClick={() => setRibbonCollapsed((v) => !v)}
        >
          {ribbonCollapsed ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
        </button>
        </div>
      )}

      {!isFullscreen && activeTab && activeTab.signatures.length > 0 && !activeTab.sigBannerDismissed && (() => {
        const sigs = activeTab.signatures;
        const anyInvalid = sigs.some((s) => !s.byte_range_valid || !s.crypto_valid);
        const anyContentModified =
          !anyInvalid &&
          sigs.some(
            (s) =>
              s.subsequent_changes === "content_modified" ||
              s.status_detail === "valid_content_modified"
          );
        const anyUntrusted =
          !anyInvalid && !anyContentModified && sigs.some((s) => s.trust_status !== "trusted");
        const anyPartial =
          !anyInvalid &&
          !anyContentModified &&
          sigs.some(
            (s) =>
              s.covers_whole_document === false &&
              s.subsequent_changes !== "subsequent_signatures" &&
              s.status_detail !== "valid_subsequent_signatures"
          );
        const allTrusted = !anyInvalid && !anyContentModified && !anyUntrusted && !anyPartial;
        const bannerKind =
          anyInvalid || anyContentModified ? "invalid" : allTrusted ? "trusted" : "untrusted";
        const bannerText = anyInvalid
          ? t.sigBannerInvalid
          : anyContentModified
          ? t.sigBannerContentModified
          : allTrusted
          ? t.sigBannerValidTrusted
          : anyUntrusted && anyPartial
          ? t.sigBannerUntrustedAndPartial
          : anyPartial
          ? t.sigBannerPartialOnly
          : t.sigBannerUntrustedOnly;
        return (
          <div className={`sig-banner ${bannerKind}`} data-tool="sig-banner">
            <div className="sig-banner-main">
              {bannerKind === "trusted" ? (
                <CheckCircle2 size={15} />
              ) : bannerKind === "untrusted" ? (
                <ShieldAlert size={15} />
              ) : (
                <XCircle size={15} />
              )}
              <span>{bannerText}</span>
            </div>
            <div className="sig-banner-actions">
              <button
                type="button"
                className="sig-banner-btn"
                data-tool="sig-banner-panel"
                onClick={() => {
                  setLeftOpen(true);
                  setLeftWidth((w) => Math.max(w, SIGNATURES_PANEL_WIDTH));
                  setLeftRequestedTab({ tab: "signatures", seq: ++leftTabSeqRef.current });
                }}
              >
                {t.sigBannerPanelBtn}
              </button>
              <button
                type="button"
                className="sig-banner-btn"
                data-tool="sig-banner-details"
                onClick={() => {
                  setFocusedSigIndex(null);
                  setModal("verify_sig");
                }}
              >
                {t.sigBannerDetailsBtn}
              </button>
              <button
                type="button"
                className="sig-banner-close"
                data-tool="sig-banner-close"
                title={t.close}
                aria-label={t.close}
                onClick={() =>
                  setTabs((prev) =>
                    prev.map((tb) =>
                      tb.doc.doc_id === activeTab.doc.doc_id
                        ? { ...tb, sigBannerDismissed: true }
                        : tb
                    )
                  )
                }
              >
                <X size={16} strokeWidth={2.2} />
              </button>
            </div>
          </div>
        );
      })()}

      {activeTab ? (
        <div ref={workspaceRef} className="workspace">
          {!isFullscreen && leftOpen && (
            <>
              <LeftSidebar
                lang={lang}
                doc={activeTab.doc}
                globalRenderRev={activeTab.globalRenderRev}
                pageRevisions={activeTab.pageRevisions}
                width={leftWidth}
                currentPage={activeTab.currentPage}
                bookmarks={activeTab.bookmarks}
                signatures={activeTab.signatures}
                requestedTab={leftRequestedTab}
                onInspectSignature={handleInspectSignature}
                viewportTracker={viewportTrackerRef.current}
                scrollMode={scrollMode}
                mdHeadings={activeTab.kind === "markdown" ? activeTab.mdHeadings ?? [] : undefined}
                activeMdHeadingId={activeTab.mdActiveHeadingId ?? null}
                onSelectMdHeading={(id) =>
                  setMdJumpHeading({ id, seq: ++mdJumpSeqRef.current })
                }
                onSelectPage={jumpToPage}
                onClose={handleCloseLeft}
              />
              <div
                className="sidebar-resizer"
                onMouseDown={(e) => {
                  e.preventDefault();
                  startResize("left", e.clientX, e.currentTarget);
                }}
              />
            </>
          )}

          {activeTab.kind === "markdown" && activeTab.md ? (
            <Suspense fallback={null}>
              <MarkdownWorkspace
                key={activeTab.doc.doc_id}
                lang={lang}
                docId={activeTab.doc.doc_id}
                filePath={activeTab.doc.file_path}
                content={activeTab.md.content}
                viewMode={activeTab.mdViewMode ?? "reader"}
                zoom={activeTab.zoom}
                theme={theme}
                searchQuery={activeSearchQuery}
                diskChanged={!!activeTab.mdDiskChanged}
                jumpHeading={mdJumpHeading}
                jumpLine={mdJumpLine}
                editorHandleRef={mdEditorRef}
                onChangeContent={(nextText) =>
                  handleMdContentChange(activeTab.doc.doc_id, nextText)
                }
                onParsedMeta={(headings, stats, meta) =>
                  handleMdParsedMeta(activeTab.doc.doc_id, headings, stats, meta)
                }
                onActiveHeadingChange={(id) =>
                  handleMdActiveHeadingChange(activeTab.doc.doc_id, id)
                }
                onReloadFromDisk={() => void handleMdReload(activeTab.doc.doc_id)}
                onDismissDiskChange={() =>
                  setTabs((prev) =>
                    prev.map((tb) =>
                      tb.doc.doc_id === activeTab.doc.doc_id
                        ? { ...tb, mdDiskChanged: false }
                        : tb
                    )
                  )
                }
                onOpenRelativePath={(absPath) => void openPath(absPath)}
                onNotify={notify}
              />
            </Suspense>
          ) : (
            <PageCanvas
            lang={lang}
            doc={activeTab.doc}
            globalRenderRev={activeTab.globalRenderRev}
            pageRevisions={activeTab.pageRevisions}
            pageIndex={activeTab.currentPage}
            onPageChange={setVisiblePage}
            onJumpPage={jumpToPage}
            scrollRequest={scrollRequest}
            fitRequest={fitRequest}
            scrollMode={scrollMode}
            viewportTracker={viewportTrackerRef.current}
            zoom={activeTab.zoom}
            onZoomChange={handleZoomChange}
            mode={mode}
            objects={objects}
            selectedObjIndex={selectedObjIndex}
            selectedObjIndices={selectedObjIndices}
            onSelectObj={selectSingleObj}
            onSelectObjs={selectObjects}
            searchHighlights={activeSearchMatches}
            fonts={fonts}
            cropRect={cropRect}
            setCropRect={setCropRect}
            onTransformObj={handleTransformObj}
            onTransformObjectsBatch={handleTransformObjectsBatch}
            onReplaceText={handleReplaceText}
            onAddText={handleAddText}
            onSetShapeText={handleSetShapeText}
            onCopyText={handleCopyText}
            annotTool={annotTool}
            annotColor={annotColor}
            annotStrokeWidth={annotStrokeWidth}
            pageAnnotations={pageAnnotations}
            selectedAnnotIndex={selectedAnnotIndex}
            onSelectAnnot={setSelectedAnnotIndex}
            onAddAnnotation={handleAddAnnotation}
            onUpdateAnnotation={handleUpdateAnnotation}
            onDeleteAnnotation={handleDeleteAnnotationOnPage}
            measureTool={measureTool}
            measureScaleRatio={measureScaleRatio}
            measureUnit={measureUnit}
            calibratingScale={calibratingScale}
            calibratedMmPerPt={calibratedMmPerPt}
            measurements={measurements}
            onAddMeasurement={handleAddMeasurement}
            onDeleteMeasurement={(id) =>
              setMeasurements((prev) => prev.filter((m) => m.id !== id))
            }
            onFinishCalibrate={handleFinishCalibrate}
            onCancelCalibrate={() => setCalibratingScale(false)}
            pendingRedactions={pendingRedactions}
            onAddPendingRedaction={(pageIndex, rect) =>
              setPendingRedactions((prev) => [...prev, { pageIndex, rect }])
            }
            onRemovePendingRedaction={(index) =>
              setPendingRedactions((prev) => prev.filter((_, i) => i !== index))
            }
            paragraphs={paragraphs}
            onReplaceParagraph={handleReplaceParagraph}
            onJoinParagraphs={handleJoinParagraphs}
            onSplitTextBlock={handleSplitTextBlock}
            reflowView={reflowView}
            onExitReflow={() => setReflowView(false)}
            onOpenOcr={() => setModal("ocr")}
            onSwitchToSelect={() => setMode("view")}
            signatures={activeTab.signatures}
            onInspectSignature={handleInspectSignature}
            theme={theme}
            isFullscreen={isFullscreen}
            showRulers={showRulers}
            showGrid={showGrid}
            snapToGrid={snapToGrid}
            rulerUnit={rulerUnit}
            onCycleRulerUnit={() => setRulerUnit((u) => nextRulerUnit(u))}
            guides={activeTab.guides ?? []}
            onAddGuide={handleAddGuide}
            onUpdateGuide={handleUpdateGuide}
            onDeleteGuide={handleDeleteGuide}
            onClearPageGuides={handleClearPageGuides}
          />
          )}

          {!isFullscreen && rightOpen && (
            <>
              <div
                className="sidebar-resizer"
                onMouseDown={(e) => {
                  e.preventDefault();
                  startResize("right", e.clientX, e.currentTarget);
                }}
              />
              <RightInspector
                lang={lang}
                doc={activeTab.doc}
                currentPage={activeTab.currentPage}
                mode={mode}
                selectedObj={selectedObj}
                selectedObjs={selectedObjs}
                cropRect={cropRect}
                setCropRect={setCropRect}
                onApplyCrop={async (pages) => {
                  try {
                    const updated = await pdfApi.cropPages(activeTab.doc.doc_id, pages, cropRect);
                    setMode("view");
                    updateActiveDoc(updated, t.toastCropped);
                  } catch (err) {
                    notify(t.errCrop(String(err)));
                  }
                }}
                onDeleteObj={() => void handleDeleteSelectedObjs()}
                onReorderZ={(toFront) => void handleReorderZStep(toFront ? "front" : "back")}
                onReorderZStep={(zm) => void handleReorderZStep(zm)}
                onTransformBatch={(indices, dx, dy, sx, sy, rot, fh, fv) =>
                  void handleTransformObjectsBatch(activeTab.currentPage, indices, dx, dy, sx, sy, rot, fh, fv)
                }
                onAlignObjects={(op) => void handleAlignObjects(op)}
                onDuplicateObjs={() => void handleDuplicateObjects()}
                onReplaceImage={() => void handleReplaceImage()}
                onUngroupForm={() => void handleUngroupForm()}
                onStyleObj={async (fill, stroke, sw) => {
                  if (selectedObjIndex === null) return;
                  const pg = activeTab.currentPage;
                  try {
                    const updated = await pdfApi.setObjectStyle(
                      activeTab.doc.doc_id,
                      pg,
                      selectedObjIndex,
                      fill,
                      stroke,
                      sw
                    );
                    updateActiveDoc(updated, undefined, pg);
                  } catch (err) {
                    notify(t.errStyleObj(String(err)));
                  }
                }}
                onStyleObjExt={(req) => void handleStyleObjExt(req)}
                fonts={fonts}
                onSetShapeText={(spec) => {
                  if (selectedObjIndex === null) return;
                  return handleSetShapeText(activeTab.currentPage, selectedObjIndex, spec);
                }}
                searchMatches={activeSearchMatches}
                onJumpToPage={jumpToPage}
                searchScope={searchScope}
                onChangeSearchScope={(sc) => handleToggleSearchScope(sc)}
                searchAllResults={searchAllResults}
                searchSuggestions={searchSuggestions}
                searchOcrPages={searchOcrPages}
                searchBusy={searchBusy}
                searchQueryActive={activeSearchQuery}
                openTabCount={tabs.length}
                onApplySuggestion={(term) => void handleSearch(term)}
                onJumpToDocMatch={handleJumpToDocMatch}
                onClose={handleCloseRight}
                annotTool={annotTool}
                setAnnotTool={setAnnotTool}
                annotColor={annotColor}
                setAnnotColor={setAnnotColor}
                annotStrokeWidth={annotStrokeWidth}
                setAnnotStrokeWidth={setAnnotStrokeWidth}
                stampRemoveWhiteBg={stampRemoveWhiteBg}
                setStampRemoveWhiteBg={setStampRemoveWhiteBg}
                stampWhiteThreshold={stampWhiteThreshold}
                setStampWhiteThreshold={setStampWhiteThreshold}
                pageAnnotations={pageAnnotations}
                selectedAnnotIndex={selectedAnnotIndex}
                onSelectAnnot={setSelectedAnnotIndex}
                onUpdateAnnotation={handleUpdateAnnotation}
                onDeleteAnnotation={handleDeleteAnnotation}
                onFlattenAnnotations={(all) => void handleFlattenAnnotations(all)}
                onOpenSignaturePad={() => setModal("signature_pad")}
                onPickStampImage={() => void handlePickStampImage()}
                onCopyText={handleCopyText}
                pendingRedactions={pendingRedactions}
                redactFill={redactFill}
                setRedactFill={setRedactFill}
                onApplyRedactions={handleApplyRedactions}
                onClearPendingRedactions={() => setPendingRedactions([])}
                onOpenModal={setModal}
                measureTool={measureTool}
                setMeasureTool={setMeasureTool}
                measureScaleRatio={measureScaleRatio}
                onChangeScaleRatio={(ratio) => {
                  setMeasureScaleRatio(ratio);
                  setCalibratedMmPerPt(null);
                }}
                measureUnit={measureUnit}
                setMeasureUnit={setMeasureUnit}
                calibratingScale={calibratingScale}
                onToggleCalibrate={() => setCalibratingScale((v) => !v)}
                calibratedMmPerPt={calibratedMmPerPt}
                measurements={measurements}
                onDeleteMeasurement={(id) =>
                  setMeasurements((prev) => prev.filter((m) => m.id !== id))
                }
                onClearMeasurements={() => setMeasurements([])}
                onBurnMeasurement={handleBurnMeasurement}
                editableTextCount={objects.filter((o) => o.obj_type === "text").length}
              />
            </>
          )}
        </div>
      ) : launching ? (
        <div className="launch-blank" data-tool="launch-blank" aria-busy="true" />
      ) : (
        <div className="welcome-screen">
          <div className="welcome-hero">
            <img src="/logo.png" alt="RustPDF" />
            <h2 style={{ margin: 0 }}>{t.dropTitle}</h2>
            <p style={{ maxWidth: 520, color: "var(--text-muted)", margin: 0 }}>{t.dropDesc}</p>
            <div className="welcome-actions">
              <button
                type="button"
                className="primary-btn"
                onClick={() => void handleOpenFiles()}
              >
                {t.openFile}
              </button>
              <button
                type="button"
                className="secondary-btn"
                onClick={() => void handleNewBlank()}
              >
                {t.newBlank}
              </button>
              <button
                type="button"
                className="secondary-btn"
                onClick={() => void handleNewMarkdown()}
              >
                {t.newMarkdownBtn}
              </button>
            </div>
          </div>

          {defaultPdfStatus && !defaultPdfStatus.is_default && !hideDefaultBanner && (
            <div className="default-pdf-banner" data-tool="default-pdf-banner">
              <div className="default-pdf-banner-text">
                <FileText size={16} color="var(--accent)" />
                <span>{t.welcomeDefaultBannerText}</span>
              </div>
              <div className="default-pdf-banner-actions">
                <button
                  type="button"
                  className="primary-btn"
                  data-tool="welcome-set-default-btn"
                  style={{ height: 30, padding: "0 12px", fontSize: 12 }}
                  onClick={async () => {
                    try {
                      const next = await pdfApi.setDefaultPdfApp(true);
                      setDefaultPdfStatus(next);
                      notify(
                        next.is_default
                          ? t.toastDefaultPdfSet
                          : t.toastDefaultPdfSettingsOpened
                      );
                    } catch (err) {
                      notify(t.errGeneric(String(err)));
                    }
                  }}
                >
                  {t.welcomeDefaultBannerBtn}
                </button>
                <button
                  type="button"
                  className="icon-btn"
                  data-tool="welcome-dismiss-default-btn"
                  title={t.cancel}
                  onClick={() => {
                    setHideDefaultBanner(true);
                    try {
                      localStorage.setItem("rustpdf_hide_default_banner", "1");
                    } catch {}
                  }}
                >
                  <X size={13} />
                </button>
              </div>
            </div>
          )}

          <div className="recent-files-card">
            <div className="recent-files-head">
              <span>{t.recentFilesTitle}</span>
              {recentFiles.length > 0 && (
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => {
                    setRecentFiles([]);
                    try {
                      localStorage.removeItem("rustpdf_recent_files");
                    } catch {}
                    void pdfApi.clearRecentFiles().catch(() => {});
                  }}
                >
                  {t.recentFilesClear}
                </button>
              )}
            </div>
            {recentFiles.length > 0 ? (
              <div className="recent-files-list">
                {recentFiles.map((rf) => {
                  const isMd = isMarkdownPath(rf.path);
                  return (
                    <div
                      key={rf.path}
                      className="recent-file-row"
                      title={rf.path}
                      onClick={() => void openPath(rf.path)}
                    >
                      <div className="recent-file-main">
                        <span
                          className="recent-file-name"
                          style={{ display: "inline-flex", alignItems: "center", gap: 6 }}
                        >
                          {isMd ? (
                            <span className="doc-kind-badge md">MD</span>
                          ) : (
                            <span className="doc-kind-badge pdf">PDF</span>
                          )}
                          <span>{rf.name}</span>
                        </span>
                        <span className="recent-file-path">{rf.path}</span>
                      </div>
                      <span className="recent-file-meta">
                        {rf.size_bytes > 0
                          ? `${Math.max(1, Math.round(rf.size_bytes / 1024))} KB`
                          : ""}
                      </span>
                      <button
                        type="button"
                        className="recent-file-remove"
                        title={t.removeRecentTip}
                        onClick={(e) => {
                          e.stopPropagation();
                          setRecentFiles((prev) => {
                            const next = prev.filter((x) => x.path !== rf.path);
                            try {
                              localStorage.setItem("rustpdf_recent_files", JSON.stringify(next));
                            } catch {}
                            return next;
                          });
                          void pdfApi.removeRecentFile(rf.path).catch(() => {});
                        }}
                      >
                        ×
                      </button>
                    </div>
                  );
                })}
              </div>
            ) : (
              <div className="recent-empty">{t.backstageNoRecent}</div>
            )}
          </div>
        </div>
      )}

      {isFullscreen && activeTab && (
        <div
          className={`present-hud${presentHudVisible ? " visible" : ""}`}
          data-tool="present-hud"
          onMouseEnter={() => {
            if (hudTimerRef.current !== null) {
              window.clearTimeout(hudTimerRef.current);
              hudTimerRef.current = null;
            }
            setPresentHudVisible(true);
          }}
          onMouseLeave={() => bumpPresentHud()}
        >
          <button
            type="button"
            className="present-hud-btn"
            data-tool="present-prev"
            title={t.prevPage}
            disabled={activeTab.currentPage <= 0}
            onClick={() => jumpToPage(activeTab.currentPage - 1)}
          >
            <ChevronLeft size={16} />
          </button>
          <span className="present-hud-counter" data-tool="present-counter">
            {activeTab.currentPage + 1} / {activeTab.doc.page_count}
          </span>
          <button
            type="button"
            className="present-hud-btn"
            data-tool="present-next"
            title={t.nextPage}
            disabled={activeTab.currentPage >= activeTab.doc.page_count - 1}
            onClick={() => jumpToPage(activeTab.currentPage + 1)}
          >
            <ChevronRight size={16} />
          </button>
          <span className="present-hud-sep" />
          <button
            type="button"
            className="present-hud-btn"
            data-tool="present-fit"
            title={t.fitPage}
            onClick={() => triggerFit("page")}
          >
            <Maximize2 size={14} />
          </button>
          <button
            type="button"
            className="present-hud-btn"
            title={t.zoomOut}
            onClick={() =>
              handleZoomChange(Math.max(0.25, +(activeTab.zoom - 0.15).toFixed(2)))
            }
          >
            <Minus size={14} />
          </button>
          <span className="present-hud-zoom">{Math.round(activeTab.zoom * 100)}%</span>
          <button
            type="button"
            className="present-hud-btn"
            title={t.zoomIn}
            onClick={() =>
              handleZoomChange(Math.min(8.0, +(activeTab.zoom + 0.15).toFixed(2)))
            }
          >
            <Plus size={14} />
          </button>
          <span className="present-hud-sep" />
          <button
            type="button"
            className="present-hud-exit"
            data-tool="present-exit"
            title={t.presentExit}
            onClick={() => void exitFullscreen()}
          >
            <Minimize2 size={14} />
            <span>{t.presentExit}</span>
          </button>
        </div>
      )}

      {!isFullscreen && (
        <div className="status-bar">
        <div className="status-bar-group">
          <button
            type="button"
            className={`status-pill-btn ${leftOpen ? "active" : ""}`}
            onClick={() => setLeftOpen((v) => !v)}
            title={t.toggleLeftPanel}
          >
            <PanelLeft size={12} />
          </button>
          {activeTab && activeTab.kind === "markdown" ? (
            <div className="status-page-nav">
              <span className="doc-kind-badge md">MD</span>
              <span>{t.mdWordsCount(activeTab.mdStats?.wordCount ?? 0)}</span>
              <span>· {t.mdLinesCount(activeTab.mdStats?.lineCount ?? 0)}</span>
              <span>· {t.mdMinRead(activeTab.mdStats?.readingMinutes ?? 1)}</span>
            </div>
          ) : activeTab ? (
            <div className="status-page-nav">
              <button
                type="button"
                className="status-pill-btn"
                title={t.prevPage}
                disabled={activeTab.currentPage <= 0}
                onClick={() => jumpToPage(activeTab.currentPage - 1)}
              >
                <ChevronLeft size={12} />
              </button>
              <span>{t.pageWord}</span>
              <input
                type="text"
                className="status-page-input"
                value={pageInput}
                onChange={(e) => setPageInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    const n = parseInt(pageInput, 10);
                    if (!Number.isNaN(n)) jumpToPage(n - 1);
                  }
                }}
                onBlur={() => {
                  const n = parseInt(pageInput, 10);
                  if (!Number.isNaN(n)) jumpToPage(n - 1);
                  else setPageInput(String(activeTab.currentPage + 1));
                }}
              />
              <span>
                / {activeTab.doc.page_count} ·{" "}
                {Math.round(activeTab.doc.pages[activeTab.currentPage]?.width_pt ?? 0)} ×{" "}
                {Math.round(activeTab.doc.pages[activeTab.currentPage]?.height_pt ?? 0)} pt
              </span>
              <button
                type="button"
                className="status-pill-btn"
                title={t.nextPage}
                disabled={activeTab.currentPage >= activeTab.doc.page_count - 1}
                onClick={() => jumpToPage(activeTab.currentPage + 1)}
              >
                <ChevronRight size={12} />
              </button>
            </div>
          ) : (
            <span>{t.appSubtitle}</span>
          )}
        </div>
        <div className="status-bar-group">
          <UpdateNotice lang={lang} />
          <UpdatePill lang={lang} updates={updates} handoff={handoff} />
          {activeTab && (
            <>
              {activeTab.kind === "pdf" && (
                <button
                  type="button"
                  className="status-pill-btn active"
                  onClick={toggleScrollMode}
                  title={t.toggleScrollModeTip}
                >
                  {scrollMode === "continuous" ? (
                    <GalleryVertical size={12} />
                  ) : (
                    <FileText size={12} />
                  )}
                  <span>{scrollMode === "continuous" ? t.scrollContinuous : t.scrollSingle}</span>
                </button>
              )}
              {activeTab.kind === "pdf" && (
                <>
                  <button
                    type="button"
                    data-tool="status-rulers"
                    className={`status-pill-btn ${showRulers ? "active" : ""}`}
                    onClick={() => setShowRulers((v) => !v)}
                    title={t.rulersTip}
                  >
                    <Ruler size={12} />
                    <span>{t.rulersBtn}</span>
                  </button>
                  <button
                    type="button"
                    data-tool="status-grid"
                    className={`status-pill-btn ${showGrid ? "active" : ""}`}
                    onClick={() => setShowGrid((v) => !v)}
                    title={t.gridTip}
                  >
                    <Grid3x3 size={12} />
                    <span>{t.gridBtn}</span>
                  </button>
                  {(showGrid || snapToGrid) && (
                    <button
                      type="button"
                      data-tool="status-snap-grid"
                      className={`status-pill-btn ${snapToGrid ? "active" : ""}`}
                      onClick={() => setSnapToGrid((v) => !v)}
                      title={t.snapGridTip}
                    >
                      <Magnet size={12} />
                      <span>{t.snapGridBtn}</span>
                    </button>
                  )}
                </>
              )}
              <div className="status-zoom-group">
                <button
                  type="button"
                  className="status-zoom-btn"
                  title={t.zoomOut}
                  onClick={() =>
                    handleZoomChange(
                      activeTab.kind === "markdown"
                        ? Math.max(0.6, +(activeTab.zoom - 0.1).toFixed(2))
                        : Math.max(0.25, +(activeTab.zoom - 0.15).toFixed(2))
                    )
                  }
                >
                  <Minus size={11} />
                </button>
                <button
                  type="button"
                  className="status-zoom-btn status-zoom-pct"
                  title={t.zoomActual}
                  onClick={() => handleZoomChange(1.0)}
                >
                  {Math.round(activeTab.zoom * 100)}%
                </button>
                <button
                  type="button"
                  className="status-zoom-btn"
                  title={t.zoomIn}
                  onClick={() =>
                    handleZoomChange(
                      activeTab.kind === "markdown"
                        ? Math.min(2.2, +(activeTab.zoom + 0.1).toFixed(2))
                        : Math.min(8.0, +(activeTab.zoom + 0.15).toFixed(2))
                    )
                  }
                >
                  <Plus size={11} />
                </button>
              </div>
              <button
                type="button"
                className="status-pill-btn"
                data-tool="status-fullscreen"
                title={t.presentTip}
                onClick={() => void toggleFullscreen()}
              >
                <Maximize size={12} />
              </button>
            </>
          )}
          <button
            type="button"
            className={`status-pill-btn ${rightOpen ? "active" : ""}`}
            onClick={() => setRightOpen((v) => !v)}
            title={t.toggleRightPanel}
          >
            <PanelRight size={12} />
          </button>
          <span className="status-app-name">{t.engineBadge}</span>
        </div>
      </div>
      )}

      {fileMenuOpen && (
        <FileBackstage
          lang={lang}
          updates={updates}
          doc={activeTab?.doc ?? null}
          docKind={activeTab?.kind ?? "pdf"}
          currentPage={activeTab?.currentPage ?? 0}
          recentFiles={recentFiles}
          onClose={() => setFileMenuOpen(false)}
          onOpenFiles={handleOpenFiles}
          onOpenPath={openPath}
          onNewBlank={handleNewBlank}
          onNewMarkdown={handleNewMarkdown}
          onSave={handleSave}
          onSaveAs={handleSaveAs}
          onOpenModal={setModal}
          onDocUpdated={updateActiveDoc}
          onCloseDoc={() => {
            setFileMenuOpen(false);
            if (!activeTab) return;
            requestCloseTabs([activeTab.doc.doc_id]);
          }}
          onNotify={notify}
        />
      )}

      {updates.confirming && <UpdateConfirmModal lang={lang} updates={updates} />}

      {modal === "md_export" && activeTab?.kind === "markdown" && activeTab.md && (
        <Suspense fallback={null}>
          <MarkdownExportModal
            lang={lang}
            docId={activeTab.doc.doc_id}
            fileName={activeTab.doc.file_name}
            markdown={activeTab.md.content}
            appTheme={theme}
            onClose={() => setModal(null)}
            onNotify={notify}
            onOpenPdfPath={(path) => openPath(path)}
            onOpenPdfTab={(doc, msg) => handleOpenGeneratedPdfTab(doc, msg)}
          />
        </Suspense>
      )}

      {modal === "scan_clean" && activeTab && activeTab.kind !== "markdown" && (
        <ScanCleanModal
          key={activeTab.doc.doc_id}
          lang={lang}
          doc={activeTab.doc}
          signed={activeTab.signatures.length > 0}
          currentPage={activeTab.currentPage}
          onClose={() => setModal(null)}
          onDocUpdated={updateActiveDoc}
          onNotify={notify}
        />
      )}

      {modal === "photo_scan" && (
        <PhotoScanModal
          lang={lang}
          incomingDrop={photoScanDrop}
          onClose={() => {
            setModal(null);
            setPhotoScanDrop(null);
          }}
          onCreated={(created, msg) => handleOpenGeneratedPdfTab(created, msg)}
          onNotify={notify}
        />
      )}

      {modal === "blank_pages" && activeTab && activeTab.kind !== "markdown" && (
        <BlankPagesModal
          key={activeTab.doc.doc_id}
          lang={lang}
          doc={activeTab.doc}
          signed={activeTab.signatures.length > 0}
          globalRenderRev={activeTab.globalRenderRev}
          onClose={() => setModal(null)}
          onDeleted={(updated, deletedPages, msg) => {
            applyPageMutation(updated, { kind: "delete", deletedPages, msg });
          }}
          onNotify={notify}
        />
      )}

      {modal === "print" && activeTab && (
        <PrintModal
          lang={lang}
          doc={activeTab.doc}
          currentPage={activeTab.currentPage}
          onClose={() => setModal(null)}
          onNotify={notify}
        />
      )}

      {(modal === "digital_sign" || modal === "verify_sig") && (
        <SignSecurityModal
          lang={lang}
          modal={modal}
          doc={activeTab?.doc ?? null}
          currentPage={activeTab?.currentPage ?? 0}
          focusedSigIndex={focusedSigIndex}
          onJumpToPage={jumpToPage}
          onOpenRestoredFile={(path) => void openPath(path)}
          onClose={() => {
            setFocusedSigIndex(null);
            setModal(null);
          }}
          onDocUpdated={updateActiveDoc}
          onNotify={notify}
        />
      )}

      {modal === "organize" && activeTab && (
        <OrganizeStudio
          lang={lang}
          doc={activeTab.doc}
          initialPage={activeTab.currentPage}
          onClose={() => setModal(null)}
          onNotify={notify}
          onApply={async (steps) => {
            const updated = await pdfApi.organizePages(activeTab.doc.doc_id, steps);
            applyPageMutation(updated, { kind: "reorganize", msg: t.toastOrganized });
          }}
          onExtractSelected={async (pages) => {
            const created = await pdfApi.extractPagesToDoc(activeTab.doc.doc_id, pages);
            const bookmarks = await pdfApi.getBookmarks(created.doc_id).catch(() => []);
            setTabs((prev) => [
              ...prev,
              {
                kind: "pdf",
                doc: created,
                currentPage: 0,
                zoom: 1.0,
                bookmarks,
                signatures: [],
                pageRevisions: {},
                globalRenderRev: 1,
                searchQuery: "",
                searchMatches: [],
              },
            ]);
            setActiveDocId(created.doc_id);
            notify(t.toastExtractedTab(created.page_count));
          }}
        />
      )}

      {modal === "combine_pages" && (
        <CombinePagesStudio
          lang={lang}
          pdfDocs={tabs.filter((tb) => tb.kind === "pdf").map((tb) => tb.doc)}
          initialDocId={
            combineInitialDocId ??
            (activeTab?.kind === "pdf" ? activeTab.doc.doc_id : null)
          }
          passwordPromptOpen={Boolean(passwordPrompt)}
          onClose={() => {
            setModal(null);
            setCombineInitialDocId(null);
          }}
          onOpenMoreFiles={handleOpenPdfFilesForCombine}
          onCreated={(created, msg) => handleOpenGeneratedPdfTab(created, msg)}
          onNotify={notify}
        />
      )}

      {modal === "merge" && (
        <MergeFilesStudio
          lang={lang}
          pdfDocs={tabs.filter((tb) => tb.kind === "pdf").map((tb) => tb.doc)}
          incomingDrop={mergeDrop}
          onClose={() => {
            setModal(null);
            setMergeDrop(null);
          }}
          onCreated={(created, msg) => handleOpenGeneratedPdfTab(created, msg)}
          onNotify={notify}
        />
      )}

      {modal !== "organize" &&
        modal !== "combine_pages" &&
        modal !== "merge" &&
        modal !== "print" &&
        modal !== "md_export" &&
        modal !== "scan_clean" &&
        modal !== "photo_scan" &&
        modal !== "blank_pages" &&
        modal !== "digital_sign" &&
        modal !== "verify_sig" && (
          <ToolModals
            lang={lang}
            modal={modal}
            doc={activeTab?.doc ?? null}
            currentPage={activeTab?.currentPage ?? 0}
            onClose={() => setModal(null)}
            onDocUpdated={updateActiveDoc}
            onOpenGeneratedDoc={(created, msg) => handleOpenGeneratedPdfTab(created, msg)}
            onNotify={notify}
            onPlaceSignature={handlePlaceSignature}
          />
        )}

      {passwordPrompt && (
        <div
          className="modal-backdrop password-prompt-backdrop"
          data-tool="password-prompt-backdrop"
          onClick={() => setPasswordPrompt(null)}
        >
          <div className="modal-card confirm-dialog" onClick={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <span>{t.passwordTitle}</span>
              <button type="button" className="icon-btn" onClick={() => setPasswordPrompt(null)}>
                ✕
              </button>
            </div>
            <div className="modal-body">
              <div style={{ fontSize: 12, color: "var(--text-muted)", wordBreak: "break-all" }}>
                {passwordPrompt.path}
              </div>
              <div className="field-row">
                <label>{t.passwordLabel}</label>
                <input
                  type="password"
                  className="input"
                  autoFocus
                  value={passwordPrompt.value}
                  onChange={(e) =>
                    setPasswordPrompt({ ...passwordPrompt, value: e.target.value })
                  }
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && passwordPrompt.value) {
                      void openPath(passwordPrompt.path, passwordPrompt.value);
                    }
                  }}
                />
              </div>
              {passwordPrompt.error && (
                <div style={{ color: "var(--danger)", fontSize: 12 }}>
                  {passwordPrompt.error}
                </div>
              )}
            </div>
            <div className="modal-foot">
              <button type="button" className="secondary-btn" onClick={() => setPasswordPrompt(null)}>
                {t.cancel}
              </button>
              <button
                type="button"
                className="primary-btn"
                disabled={!passwordPrompt.value}
                onClick={() => void openPath(passwordPrompt.path, passwordPrompt.value)}
              >
                {t.unlock}
              </button>
            </div>
          </div>
        </div>
      )}

      {tabContextMenu && (() => {
        const idx = tabs.findIndex((x) => x.doc.doc_id === tabContextMenu.docId);
        const ctxTab = idx >= 0 ? tabs[idx] : null;
        const othersIds = tabs.filter((x) => x.doc.doc_id !== tabContextMenu.docId).map((x) => x.doc.doc_id);
        const rightIds = idx >= 0 ? tabs.slice(idx + 1).map((x) => x.doc.doc_id) : [];
        const allIds = tabs.map((x) => x.doc.doc_id);
        return (
          <div
            ref={tabContextMenuRef}
            className="tab-context-menu"
            style={{ left: tabContextMenu.x, top: tabContextMenu.y }}
            onClick={(e) => e.stopPropagation()}
          >
            <button
              type="button"
              className="tab-context-item"
              data-tool="ctx-move-new-window"
              disabled={tabs.length < 2}
              onClick={() => {
                const id = tabContextMenu.docId;
                setTabContextMenu(null);
                void handleDetachTab(id);
              }}
            >
              {t.ctxMoveToNewWindow}
            </button>
            {ctxTab?.kind === "pdf" && (
              <>
                <div className="tab-context-sep" />
                <button
                  type="button"
                  className="tab-context-item"
                  data-tool="ctx-combine-pages"
                  onClick={() => {
                    const id = tabContextMenu.docId;
                    setTabContextMenu(null);
                    setCombineInitialDocId(id);
                    setModal("combine_pages");
                  }}
                >
                  {t.ctxCombinePages}
                </button>
              </>
            )}
            <div className="tab-context-sep" />
            <button
              type="button"
              className="tab-context-item"
              data-tool="ctx-close-tab"
              onClick={() => {
                setTabContextMenu(null);
                requestCloseTabs([tabContextMenu.docId]);
              }}
            >
              {t.ctxCloseTab}
            </button>
            <button
              type="button"
              className="tab-context-item"
              data-tool="ctx-close-others"
              disabled={othersIds.length === 0}
              onClick={() => {
                setTabContextMenu(null);
                requestCloseTabs(othersIds, { askMultiClean: othersIds.length >= 2 });
              }}
            >
              {t.ctxCloseOthers}
            </button>
            <button
              type="button"
              className="tab-context-item"
              data-tool="ctx-close-right"
              disabled={rightIds.length === 0}
              onClick={() => {
                setTabContextMenu(null);
                requestCloseTabs(rightIds, { askMultiClean: rightIds.length >= 2 });
              }}
            >
              {t.ctxCloseRight}
            </button>
            <div className="tab-context-sep" />
            <button
              type="button"
              className="tab-context-item"
              data-tool="ctx-close-all"
              onClick={() => {
                setTabContextMenu(null);
                requestCloseTabs(allIds, { askMultiClean: true });
              }}
            >
              {t.ctxCloseAll}
            </button>
            {alwaysCloseAll && (
              <>
                <div className="tab-context-sep" />
                <button
                  type="button"
                  className="tab-context-item checked"
                  data-tool="ctx-always-close-all"
                  role="menuitemcheckbox"
                  aria-checked="true"
                  onClick={() => {
                    setTabContextMenu(null);
                    setAlwaysCloseAll(false);
                  }}
                >
                  <Check size={13} />
                  {t.alwaysCloseAllLabel}
                </button>
              </>
            )}
          </div>
        );
      })()}

      {closePrompt?.kind === "unsaved" && (
        <UnsavedDialog
          lang={lang}
          names={closePrompt.dirtyNames}
          onSave={() => void handleSaveAndClosePrompt()}
          onDiscard={() => executeCloseTabs(closePrompt.targetDocIds, closePrompt.isAppExit)}
          onCancel={() => setClosePrompt(null)}
        />
      )}

      {closePrompt?.kind === "multi" && (
        <CloseTabsDialog
          lang={lang}
          count={closePrompt.targetDocIds.length}
          onCloseAll={(always) => {
            if (always) setAlwaysCloseAll(true);
            requestCloseTabs(closePrompt.targetDocIds, {
              isAppExit: closePrompt.isAppExit,
              tabsConfirmed: true,
            });
          }}
          onCloseCurrent={
            closePrompt.isAppExit && activeTab
              ? () => requestCloseTabs([activeTab.doc.doc_id])
              : undefined
          }
          onCancel={() => setClosePrompt(null)}
        />
      )}

      {dupOpenPrompt && (
        <AlreadyOpenDialog
          lang={lang}
          name={dupOpenPrompt.fileName}
          onSwitch={() => {
            setActiveDocId(dupOpenPrompt.existingDocId);
            setDupOpenPrompt(null);
          }}
          onReload={() => {
            const p = dupOpenPrompt;
            setDupOpenPrompt(null);
            executeCloseTabs([p.existingDocId], false);
            void openPath(p.path, undefined, true);
          }}
          onCancel={() => setDupOpenPrompt(null)}
        />
      )}

      {tabDrag?.isDetaching && (
        <div
          className={`tab-detach-ghost${tabDrag.mergeTarget ? " merge-mode" : ""}`}
          data-tool="tab-detach-ghost"
          style={{ left: tabDrag.clientX + 14, top: tabDrag.clientY + 14 }}
        >
          {tabDrag.mergeTarget ? <Files size={14} /> : <FileText size={14} />}
          <span className="tab-detach-ghost-name">
            {tabDrag.fileName}
            {tabDrag.dirty ? " *" : ""}
          </span>
          <span className="tab-detach-ghost-hint">
            {tabDrag.mergeTarget
              ? t.tabMergeTargetHint
              : tabs.length >= 2
              ? t.tabDetachHint
              : t.tabDragSingleHint}
          </span>
        </div>
      )}

      {windowMergeHover?.active && (
        <div className="window-merge-banner" data-tool="window-merge-banner">
          <Files size={15} />
          <span>{t.windowMergeHoverBanner(windowMergeHover.tabCount)}</span>
        </div>
      )}

      {isDraggingFile && (
        <div className="drop-zone-overlay">
          <div className="drop-zone-card">{modal === "merge" ? t.mergeDropPrompt : t.dropZonePrompt}</div>
        </div>
      )}

      {toast && <div className="toast">{toast}</div>}
    </div>
    {showSwitchingOverlay && updates.info?.new_version && (
      <div
        className="handoff-switching-overlay"
        data-tool="handoff-switching-overlay"
        role="status"
        aria-live="polite"
      >
        <div className="handoff-switching-card">
          <span>{t.updateSwitching(updates.info.new_version)}</span>
        </div>
      </div>
    )}
    </>
  );
};
