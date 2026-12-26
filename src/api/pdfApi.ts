import { invokeTracked as invoke, trackPromise } from "../utils/busy";
import { open, save } from "@tauri-apps/plugin-dialog";
import type {
  AnnotationInfo,
  BlankPage,
  BookmarkNode,
  CombinePage,
  CompressPdfReq,
  CompressPreset,
  CompressResult,
  CreateAnnotationReq,
  DefaultPdfAppStatus,
  DocInfo,
  FitMode,
  FontFamilyInfo,
  ImportedTabPayload,
  InsertShapeReq,
  MergeInput,
  MergeProbe,
  NormRect,
  ObjectStyleExtReq,
  OcrLangInfo,
  OcrPagesReq,
  OcrPagesResult,
  OrganizeStep,
  PageNumberConfig,
  PageObjectInfo,
  PageTextMap,
  ParagraphInfo,
  PdfMetadataInfo,
  PdfMetadataUpdate,
  PdfSignatureStatus,
  PdfSpaceAudit,
  PeerWindowTarget,
  PhotoScanInfo,
  PhotoScanItem,
  PhotoScanOptions,
  PrintConfig,
  PrinterInfo,
  RecentFileEntry,
  ReplaceParagraphReq,
  ResumeTabsPayload,
  ScanCleanOptions,
  ScanCleanPageReport,
  ScanCleanResult,
  ScanPageInfo,
  SearchMatch,
  ShapeTextSpec,
  ShellPreviewStatus,
  SignPdfReq,
  SigningCertInfo,
  SmartSearchResponse,
  SwitchTabInput,
  TransferTabInput,
  UpdateInfo,
  UserPreferences,
  WatermarkConfig,
} from "../types";

export const IMAGE_FILE_EXTENSIONS = [
  "png",
  "jpg",
  "jpeg",
  "jfif",
  "webp",
  "avif",
  "bmp",
  "gif",
  "tif",
  "tiff",
  "ico",
  "heic",
  "heif",
  "tga",
  "qoi",
] as const;

const IMAGE_EXT_SET = new Set<string>(IMAGE_FILE_EXTENSIONS);

export function isImagePath(path: string): boolean {
  const cleaned = path.trim().replace(/[\\/]+$/, "");
  const dot = cleaned.lastIndexOf(".");
  if (dot < 0) return false;
  return IMAGE_EXT_SET.has(cleaned.slice(dot + 1).toLowerCase());
}

function bytesToImageUrl(buf: ArrayBuffer): string {
  const u8 = new Uint8Array(buf);
  const mime =
    u8.length >= 2 && u8[0] === 0x42 && u8[1] === 0x4d
      ? "image/bmp"
      : u8.length >= 2 && u8[0] === 0xff && u8[1] === 0xd8
        ? "image/jpeg"
        : "image/png";
  return URL.createObjectURL(new Blob([buf], { type: mime }));
}

export const pdfApi = {
  getStartupFiles: () => invoke<string[]>("get_startup_files"),
  getDetachedStartupDoc: () => invoke<DocInfo | null>("get_detached_startup_doc"),
  detachTabToNewWindow: (docId: string, screenX?: number, screenY?: number) =>
    invoke<void>("detach_tab_to_new_window", {
      docId,
      screenX: screenX ?? null,
      screenY: screenY ?? null,
    }),
  probeTabDropTarget: (tabCount = 1) =>
    invoke<PeerWindowTarget | null>("probe_tab_drop_target", { tabCount }),
  clearTabDropPreview: () => invoke<void>("clear_tab_drop_preview"),
  transferTabsToPeerWindow: (targetPipe: string | null, tabs: TransferTabInput[]) =>
    invoke<boolean>("transfer_tabs_to_peer_window", {
      targetPipe,
      tabs,
    }),
  takePendingImportedTabs: () => invoke<ImportedTabPayload[]>("take_pending_imported_tabs"),
  setWindowTheme: (theme: "light" | "dark") => invoke<void>("set_window_theme", { theme }),
  getUserPreferences: () => invoke<UserPreferences | null>("get_user_preferences"),
  setUserPreferences: (prefs: Partial<UserPreferences>) =>
    invoke<UserPreferences>("set_user_preferences", {
      theme: prefs.theme ?? null,
      lang: prefs.lang ?? null,
      autoUpdate: prefs.auto_update ?? null,
      updateReminders: prefs.update_reminders ?? null,
    }),
  getUpdateInfo: () => invoke<UpdateInfo>("get_update_info"),
  checkForUpdate: () => invoke<UpdateInfo>("check_for_update"),
  installUpdate: (auto?: boolean) =>
    invoke<void>("install_update", auto !== undefined ? { auto } : undefined),
  setAutoUpdate: (on: boolean) => invoke<UpdateInfo>("set_auto_update", { on }),
  setUpdateReminders: (on: boolean) => invoke<UpdateInfo>("set_update_reminders", { on }),
  setWindowBusy: (busy: boolean) => invoke<void>("set_window_busy", { busy }),
  getMachineIdle: () => invoke<boolean>("get_machine_idle"),
  getAutoInstallDue: () => invoke<boolean>("get_auto_install_due"),
  takeUpdateNotice: () => invoke<string | null>("take_update_notice"),
  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),
  switchToNewVersion: (tabs: SwitchTabInput[], active: number) =>
    invoke<void>("switch_to_new_version", { tabs, active }),
  getResumeTabs: () => invoke<ResumeTabsPayload | null>("get_resume_tabs"),
  windowReady: () => invoke<void>("window_ready"),
  openPdf: (path: string, password?: string) =>
    invoke<DocInfo>("open_pdf", { path, password: password ?? null }),
  createBlankPdf: (widthPt = 595.28, heightPt = 841.89) =>
    invoke<DocInfo>("create_blank_pdf", { widthPt, heightPt }),
  closeDoc: (docId: string) => invoke<void>("close_doc", { docId }),
  saveDoc: (docId: string, targetPath?: string) =>
    invoke<DocInfo>("save_doc", { docId, targetPath: targetPath ?? null }),
  getDocInfo: (docId: string) => invoke<DocInfo>("get_doc_info", { docId }),
  undo: (docId: string) => invoke<DocInfo>("undo", { docId }),
  redo: (docId: string) => invoke<DocInfo>("redo", { docId }),
  listSystemFonts: () => invoke<FontFamilyInfo[]>("list_system_fonts"),

  renderPageUrl: async (docId: string, pageIndex: number, scale: number): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("render_page", { docId, pageIndex, scale });
    return bytesToImageUrl(buf);
  },

  renderPageMaskedUrl: async (
    docId: string,
    pageIndex: number,
    scale: number,
    hiddenObjIndices: number[]
  ): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("render_page_masked", {
      docId,
      pageIndex,
      scale,
      hiddenObjIndices,
    });
    return bytesToImageUrl(buf);
  },

  renderPageTileUrl: async (
    docId: string,
    pageIndex: number,
    virtualW: number,
    virtualH: number,
    tileX: number,
    tileY: number,
    tileW: number,
    tileH: number
  ): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("render_page_tile", {
      docId,
      pageIndex,
      virtualW,
      virtualH,
      tileX,
      tileY,
      tileW,
      tileH,
    });
    return bytesToImageUrl(buf);
  },

  renderThumbnailUrl: async (
    docId: string,
    pageIndex: number,
    maxWidth = 480
  ): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("render_thumbnail", { docId, pageIndex, maxWidth });
    return bytesToImageUrl(buf);
  },

  extractPageText: (docId: string, pageIndex: number) =>
    invoke<string>("extract_page_text", { docId, pageIndex }),
  searchDoc: (docId: string, query: string) =>
    invoke<SearchMatch[]>("search_doc", { docId, query }),
  searchSmart: (docIds: string[], query: string, enableOcr = true) =>
    invoke<SmartSearchResponse>("search_smart", { docIds, query, enableOcr }),
  getBookmarks: (docId: string) => invoke<BookmarkNode[]>("get_bookmarks", { docId }),

  listPageObjects: (docId: string, pageIndex: number) =>
    invoke<PageObjectInfo[]>("list_page_objects", { docId, pageIndex }),

  transformObject: (
    docId: string,
    pageIndex: number,
    objIndex: number,
    dxNorm: number,
    dyNorm: number,
    scaleX: number,
    scaleY: number,
    rotateDeg: number
  ) =>
    invoke<DocInfo>("transform_object", {
      docId,
      pageIndex,
      objIndex,
      dxNorm,
      dyNorm,
      scaleX,
      scaleY,
      rotateDeg,
    }),

  setObjectStyle: (
    docId: string,
    pageIndex: number,
    objIndex: number,
    fillRgba: [number, number, number, number] | null,
    strokeRgba: [number, number, number, number] | null,
    strokeWidth: number | null
  ) =>
    invoke<DocInfo>("set_object_style", {
      docId,
      pageIndex,
      objIndex,
      fillRgba,
      strokeRgba,
      strokeWidth,
    }),

  transformObjectsBatch: (
    docId: string,
    pageIndex: number,
    objIndices: number[],
    dxNorm: number,
    dyNorm: number,
    scaleX = 1,
    scaleY = 1,
    rotateDeg = 0,
    flipH = false,
    flipV = false
  ) =>
    invoke<DocInfo>("transform_objects_batch", {
      docId,
      pageIndex,
      objIndices,
      dxNorm,
      dyNorm,
      scaleX,
      scaleY,
      rotateDeg,
      flipH,
      flipV,
    }),

  setObjectStyleExt: (docId: string, pageIndex: number, req: ObjectStyleExtReq) =>
    invoke<DocInfo>("set_object_style_ext", { docId, pageIndex, req }),

  setShapeText: (
    docId: string,
    pageIndex: number,
    objIndex: number,
    spec: ShapeTextSpec
  ) =>
    invoke<DocInfo>("set_shape_text", {
      docId,
      pageIndex,
      objIndex,
      spec,
    }),

  deleteObject: (docId: string, pageIndex: number, objIndex: number) =>
    invoke<DocInfo>("delete_object", { docId, pageIndex, objIndex }),

  deleteObjectsBatch: (docId: string, pageIndex: number, objIndices: number[]) =>
    invoke<DocInfo>("delete_objects_batch", { docId, pageIndex, objIndices }),

  reorderObjectZ: (docId: string, pageIndex: number, objIndex: number, toFront: boolean) =>
    invoke<DocInfo>("reorder_object_z", { docId, pageIndex, objIndex, toFront }),

  reorderObjectZStep: (
    docId: string,
    pageIndex: number,
    objIndex: number,
    mode: "front" | "forward" | "backward" | "back"
  ) => invoke<DocInfo>("reorder_object_z_step", { docId, pageIndex, objIndex, mode }),

  alignObjects: (docId: string, pageIndex: number, objIndices: number[], op: string) =>
    invoke<DocInfo>("align_objects", { docId, pageIndex, objIndices, op }),

  duplicateObjects: (
    docId: string,
    pageIndex: number,
    objIndices: number[],
    offsetNormX = 0.02,
    offsetNormY = 0.02
  ) =>
    invoke<[DocInfo, number[]]>("duplicate_objects", {
      docId,
      pageIndex,
      objIndices,
      offsetNormX,
      offsetNormY,
    }),

  ungroupFormObject: (docId: string, pageIndex: number, formObjIndex: number) =>
    invoke<DocInfo>("ungroup_form_object", { docId, pageIndex, formObjIndex }),

  insertImageObject: (docId: string, pageIndex: number, imgPath: string, normRect: NormRect) =>
    invoke<DocInfo>("insert_image_object", { docId, pageIndex, imgPath, normRect }),

  replaceImageObject: (docId: string, pageIndex: number, objIndex: number, imgPath: string) =>
    invoke<DocInfo>("replace_image_object", { docId, pageIndex, objIndex, imgPath }),

  insertRectObject: (
    docId: string,
    pageIndex: number,
    normRect: NormRect,
    fillRgba: [number, number, number, number],
    strokeRgba: [number, number, number, number],
    strokeWidth: number
  ) =>
    invoke<DocInfo>("insert_rect_object", {
      docId,
      pageIndex,
      normRect,
      fillRgba,
      strokeRgba,
      strokeWidth,
    }),

  insertShapeObject: (docId: string, pageIndex: number, req: InsertShapeReq) =>
    invoke<DocInfo>("insert_shape_object", { docId, pageIndex, req }),

  replaceTextObject: (
    docId: string,
    pageIndex: number,
    objIndex: number,
    newText: string,
    fontFamily: string,
    bold: boolean,
    italic: boolean,
    fontSize: number,
    fillRgba: [number, number, number, number]
  ) =>
    invoke<DocInfo>("replace_text_object", {
      docId,
      pageIndex,
      objIndex,
      newText,
      fontFamily,
      bold,
      italic,
      fontSize,
      fillRgba,
    }),

  addTextObject: (
    docId: string,
    pageIndex: number,
    text: string,
    normX: number,
    normY: number,
    fontFamily: string,
    bold: boolean,
    italic: boolean,
    fontSize: number,
    fillRgba: [number, number, number, number]
  ) =>
    invoke<DocInfo>("add_text_object", {
      docId,
      pageIndex,
      text,
      normX,
      normY,
      fontFamily,
      bold,
      italic,
      fontSize,
      fillRgba,
    }),

  cropPages: (docId: string, pages: number[], cropNorm: NormRect) =>
    invoke<DocInfo>("crop_pages", { docId, pages, cropNorm }),
  rotatePages: (docId: string, pages: number[], deltaSteps90: number) =>
    invoke<DocInfo>("rotate_pages", { docId, pages, deltaSteps90 }),
  deletePages: (docId: string, pages: number[]) =>
    invoke<DocInfo>("delete_pages", { docId, pages }),
  insertBlankPage: (docId: string, at: number, like: number) =>
    invoke<DocInfo>("insert_blank_page", { docId, at, like }),
  splitPageGrid: (docId: string, pages: number[], cols: number, rows: number) =>
    invoke<DocInfo>("split_page_grid", { docId, pages, cols, rows }),
  resizePages: (
    docId: string,
    pages: number[],
    targetWPt: number,
    targetHPt: number,
    fitMode: FitMode
  ) => invoke<DocInfo>("resize_pages", { docId, pages, targetWPt, targetHPt, fitMode }),
  organizePages: (docId: string, steps: OrganizeStep[]) =>
    invoke<DocInfo>("organize_pages", { docId, steps }),
  smartAutoRotate: (docId: string, apply: boolean) =>
    invoke<[[number, number][], DocInfo | null]>("smart_auto_rotate", { docId, apply }),

  splitPdfToFolder: (docId: string, ranges: number[][], outputDir: string, baseName: string) =>
    invoke<string[]>("split_pdf_to_folder", { docId, ranges, outputDir, baseName }),
  extractPagesToFile: (docId: string, pages: number[], outputPath: string) =>
    invoke<string>("extract_pages_to_file", { docId, pages, outputPath }),
  extractPagesToDoc: (docId: string, pages: number[]) =>
    invoke<DocInfo>("extract_pages_to_doc", { docId, pages }),
  combinePagesToDoc: (pages: CombinePage[], fileName: string) =>
    invoke<DocInfo>("combine_pages_to_doc", { pages, fileName }),
  readImageThumbUrl: async (path: string, maxWidth = 240): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("read_image_thumb_png", { path, maxWidth });
    return bytesToImageUrl(buf);
  },
  mergeFilesToDoc: (inputs: MergeInput[], flattenDpi: number | null, fileName: string) =>
    invoke<DocInfo>("merge_files_to_doc", { inputs, flattenDpi, fileName }),
  probeMergeInput: (input: MergeInput) => invoke<MergeProbe>("probe_merge_input", { input }),
  mergeInputThumbUrl: async (input: MergeInput, maxWidth: number): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("merge_input_thumb", { input, maxWidth });
    return bytesToImageUrl(buf);
  },
  buildNupToDoc: (
    docId: string,
    cols: number,
    rows: number,
    sheetWPt: number,
    sheetHPt: number,
    marginPt: number,
    gapPt: number,
    drawBorder: boolean
  ) =>
    invoke<DocInfo>("build_nup_to_doc", {
      docId,
      cols,
      rows,
      sheetWPt,
      sheetHPt,
      marginPt,
      gapPt,
      drawBorder,
    }),
  buildBookletToDoc: (
    docId: string,
    sheetWPt: number,
    sheetHPt: number,
    gutterPt: number,
    drawFoldLine: boolean,
    rtl: boolean
  ) =>
    invoke<DocInfo>("build_booklet_to_doc", {
      docId,
      sheetWPt,
      sheetHPt,
      gutterPt,
      drawFoldLine,
      rtl,
    }),
  buildNupToFile: (
    docId: string,
    cols: number,
    rows: number,
    sheetWPt: number,
    sheetHPt: number,
    marginPt: number,
    gapPt: number,
    drawBorder: boolean,
    outputPath: string
  ) =>
    invoke<string>("build_nup_to_file", {
      docId,
      cols,
      rows,
      sheetWPt,
      sheetHPt,
      marginPt,
      gapPt,
      drawBorder,
      outputPath,
    }),
  buildBookletToFile: (
    docId: string,
    sheetWPt: number,
    sheetHPt: number,
    gutterPt: number,
    drawFoldLine: boolean,
    rtl: boolean,
    outputPath: string
  ) =>
    invoke<string>("build_booklet_to_file", {
      docId,
      sheetWPt,
      sheetHPt,
      gutterPt,
      drawFoldLine,
      rtl,
      outputPath,
    }),
  applyPageNumbers: (docId: string, cfg: PageNumberConfig) =>
    invoke<DocInfo>("apply_page_numbers", { docId, cfg }),
  applyWatermark: (docId: string, cfg: WatermarkConfig) =>
    invoke<DocInfo>("apply_watermark", { docId, cfg }),

  // Text Selection, Print, Export, Security & Recent Files
  getRecentFiles: () => invoke<RecentFileEntry[]>("get_recent_files"),
  removeRecentFile: (path: string) => invoke<RecentFileEntry[]>("remove_recent_file", { path }),
  clearRecentFiles: () => invoke<void>("clear_recent_files"),
  getPageTextMap: (docId: string, pageIndex: number) =>
    invoke<PageTextMap>("get_page_text_map", { docId, pageIndex }),
  getPageImageTextMap: (docId: string, pageIndex: number) =>
    invoke<PageTextMap>("get_page_image_text_map", { docId, pageIndex }),
  listPrinters: () => invoke<PrinterInfo[]>("list_printers"),
  printDoc: (docId: string, cfg: PrintConfig) => invoke<void>("print_doc", { docId, cfg }),
  exportPagesToImages: (
    docId: string,
    pages: number[],
    outputDir: string,
    format: "png" | "jpg",
    dpi: number
  ) => invoke<string[]>("export_pages_to_images", { docId, pages, outputDir, format, dpi }),
  exportDocToText: (docId: string, pages: number[], outputPath: string) =>
    invoke<string>("export_doc_to_text", { docId, pages, outputPath }),
  getDocMetadata: (docId: string) => invoke<PdfMetadataInfo>("get_doc_metadata", { docId }),
  setDocMetadata: (docId: string, update: PdfMetadataUpdate) =>
    invoke<DocInfo>("set_doc_metadata", { docId, update }),
  setDocPassword: (docId: string, newPassword: string | null) =>
    invoke<DocInfo>("set_doc_password", { docId, newPassword }),

  // Annotations, Flatten & Compression
  listPageAnnotations: (docId: string, pageIndex: number) =>
    invoke<AnnotationInfo[]>("list_page_annotations", { docId, pageIndex }),
  addPageAnnotation: (docId: string, pageIndex: number, req: CreateAnnotationReq) =>
    invoke<DocInfo>("add_page_annotation", { docId, pageIndex, req }),
  deletePageAnnotation: (docId: string, pageIndex: number, annotIndex: number) =>
    invoke<DocInfo>("delete_page_annotation", { docId, pageIndex, annotIndex }),
  updatePageAnnotation: (
    docId: string,
    pageIndex: number,
    annotIndex: number,
    newRect: NormRect | null,
    newColor: [number, number, number, number] | null,
    newContents: string | null
  ) =>
    invoke<DocInfo>("update_page_annotation", {
      docId,
      pageIndex,
      annotIndex,
      newRect,
      newColor,
      newContents,
    }),
  flattenPageAnnotations: (docId: string, pages: number[]) =>
    invoke<DocInfo>("flatten_page_annotations", { docId, pages }),
  auditPdfSpace: (docId: string) => invoke<PdfSpaceAudit>("audit_pdf_space", { docId }),
  compressPdf: (docId: string, preset: CompressPreset) =>
    invoke<CompressResult>("compress_pdf", { docId, preset }),
  compressPdfAdvanced: (docId: string, req: CompressPdfReq) =>
    invoke<CompressResult>("compress_pdf_advanced", { docId, req }),
  cancelCompressPdf: () => invoke<void>("cancel_compress_pdf"),
  detectScannedPages: (docId: string) =>
    invoke<ScanPageInfo[]>("detect_scanned_pages", { docId }),
  /** Before (JPEG) / after (PNG) object URLs for one page; caller revokes them. */
  previewScanClean: async (
    docId: string,
    pageIndex: number,
    opts: ScanCleanOptions,
  ): Promise<{ report: ScanCleanPageReport; beforeUrl: string; afterUrl: string }> => {
    const buf = await invoke<ArrayBuffer>("preview_scan_clean", { docId, pageIndex, opts });
    const view = new DataView(buf);
    const jsonLen = view.getUint32(0, true);
    const report = JSON.parse(
      new TextDecoder().decode(new Uint8Array(buf, 4, jsonLen)),
    ) as ScanCleanPageReport;
    const beforeLen = view.getUint32(4 + jsonLen, true);
    const beforeStart = 8 + jsonLen;
    const before = new Blob([new Uint8Array(buf, beforeStart, beforeLen)], { type: "image/jpeg" });
    const after = new Blob([new Uint8Array(buf, beforeStart + beforeLen)], { type: "image/png" });
    return { report, beforeUrl: URL.createObjectURL(before), afterUrl: URL.createObjectURL(after) };
  },
  cleanScannedPages: (docId: string, opts: ScanCleanOptions) =>
    invoke<ScanCleanResult>("clean_scanned_pages", { docId, opts }),
  cancelCleanScannedPages: () => invoke<void>("cancel_clean_scanned_pages"),
  analyzePhoto: (path: string) => invoke<PhotoScanInfo>("analyze_photo", { path }),
  photoDisplayJpegUrl: async (path: string, maxSide = 1600): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("photo_display_jpeg", { path, maxSide });
    return bytesToImageUrl(buf);
  },
  previewPhotoScanUrl: async (
    item: PhotoScanItem,
    opts: PhotoScanOptions,
    maxSide = 1200,
  ): Promise<string> => {
    const buf = await invoke<ArrayBuffer>("preview_photo_scan", { item, opts, maxSide });
    return bytesToImageUrl(buf);
  },
  photosToScanPdf: (items: PhotoScanItem[], opts: PhotoScanOptions) =>
    invoke<DocInfo>("photos_to_scan_pdf", { items, opts }),
  cancelPhotosToScanPdf: () => invoke<void>("cancel_photos_to_scan_pdf"),
  clearPhotoScanCache: () => invoke<void>("clear_photo_scan_cache"),
  detectBlankPages: (docId: string) =>
    invoke<BlankPage[]>("detect_blank_pages", { docId }),
  cancelDetectBlankPages: () => invoke<void>("cancel_detect_blank_pages"),

  // Save Variants, Digital Signing & Permanent Redaction
  saveDocVariant: (
    docId: string,
    outputPath: string,
    flattenAll: boolean,
    compressPreset: CompressPreset | null,
    password: string | null
  ) =>
    invoke<DocInfo>("save_doc_variant", {
      docId,
      outputPath,
      flattenAll,
      compressPreset,
      password,
    }),
  listSigningCerts: () => invoke<SigningCertInfo[]>("list_signing_certs"),
  signPdf: (docId: string, req: SignPdfReq) => invoke<DocInfo>("sign_pdf", { docId, req }),
  verifyPdfSignatures: (docId: string) =>
    invoke<PdfSignatureStatus[]>("verify_pdf_signatures", { docId }),
  restoreSignedRevision: (docId: string, signedRevisionEnd: number, outputPath: string) =>
    invoke<void>("restore_signed_revision", { docId, signedRevisionEnd, outputPath }),
  applyRedactions: (
    docId: string,
    pageIndex: number,
    rects: NormRect[],
    fillRgba: [number, number, number, number]
  ) => invoke<DocInfo>("apply_redactions", { docId, pageIndex, rects, fillRgba }),

  // OCR, Reflow Paragraph Editing & Explorer Shell Preview
  listOcrLanguages: () => invoke<OcrLangInfo[]>("list_ocr_languages"),
  ocrPages: (docId: string, req: OcrPagesReq) => invoke<OcrPagesResult>("ocr_pages", { docId, req }),
  listPageParagraphs: (docId: string, pageIndex: number) =>
    invoke<ParagraphInfo[]>("list_page_paragraphs", { docId, pageIndex }),
  replaceParagraphText: (docId: string, req: ReplaceParagraphReq) =>
    invoke<DocInfo>("replace_paragraph_text", { docId, req }),
  /** Splits after `charsBefore` non-blank characters; pending edits in `req` are written first. */
  splitTextBlock: (docId: string, req: ReplaceParagraphReq, charsBefore: number) =>
    invoke<DocInfo>("split_text_block", { docId, req, charsBefore }),
  joinTextBlocks: (docId: string, pageIndex: number, objIndices: number[]) =>
    invoke<DocInfo>("join_text_blocks", { docId, pageIndex, objIndices }),
  getShellPreviewStatus: () => invoke<ShellPreviewStatus>("get_shell_preview_status"),
  setShellPreviewRegistered: (enable: boolean) =>
    invoke<ShellPreviewStatus>("set_shell_preview_registered", { enable }),
  getDefaultPdfStatus: () => invoke<DefaultPdfAppStatus>("get_default_pdf_status"),
  setDefaultPdfApp: (openSettingsIfNeeded = true) =>
    invoke<DefaultPdfAppStatus>("set_default_pdf_app", {
      openSettingsIfNeeded,
    }),
  forceExitApp: () => invoke<void>("force_exit_app"),

  pickPdfFiles: (multiple = false) =>
    trackPromise(
      open({
        multiple,
        filters: [{ name: "PDF Documents", extensions: ["pdf"] }],
      })
    ),
  pickPdfOrImageFiles: () =>
    trackPromise(
      open({
        multiple: true,
        filters: [
          {
            name: "PDF & Images",
            extensions: ["pdf", ...IMAGE_FILE_EXTENSIONS],
          },
          { name: "All Files", extensions: ["*"] },
        ],
      })
    ),
  pickImageFile: () =>
    trackPromise(
      open({
        multiple: false,
        filters: [
          {
            name: "Images",
            extensions: [...IMAGE_FILE_EXTENSIONS],
          },
          { name: "All Files", extensions: ["*"] },
        ],
      })
    ),
  pickImageFiles: () =>
    trackPromise(
      open({
        multiple: true,
        filters: [
          {
            name: "Images",
            extensions: [...IMAGE_FILE_EXTENSIONS],
          },
          { name: "All Files", extensions: ["*"] },
        ],
      })
    ),
  pickSavePdf: (defaultName = "output.pdf") =>
    trackPromise(
      save({
        defaultPath: defaultName,
        filters: [{ name: "PDF Document", extensions: ["pdf"] }],
      })
    ),
  pickSaveTxt: (defaultName = "output.txt") =>
    trackPromise(
      save({
        defaultPath: defaultName,
        filters: [{ name: "Text File", extensions: ["txt"] }],
      })
    ),
  pickFolder: () => trackPromise(open({ directory: true, multiple: false })),
  pickPfxFile: async (): Promise<string | null> => {
    const res = await trackPromise(
      open({
        multiple: false,
        filters: [{ name: "Certificate", extensions: ["pfx", "p12"] }],
      })
    );
    return typeof res === "string" ? res : null;
  },
};
