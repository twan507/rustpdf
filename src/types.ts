export interface NormRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface PageDimensionInfo {
  index: number;
  width_pt: number;
  height_pt: number;
  rotation: number;
}

export interface DocInfo {
  doc_id: string;
  file_path: string | null;
  file_name: string;
  page_count: number;
  pages: PageDimensionInfo[];
  dirty: boolean;
  can_undo: boolean;
  can_redo: boolean;
  revision: number;
  is_encrypted?: boolean;
}

export interface BookmarkNode {
  title: string;
  page_index: number | null;
  children: BookmarkNode[];
}

export interface SearchMatch {
  page_index: number;
  snippet: string;
  rects: NormRect[];
  from_ocr?: boolean;
}

export type SearchScope = "current" | "all";

export interface DocSearchResult {
  doc_id: string;
  file_name: string;
  matches: SearchMatch[];
  ocr_pages_scanned: number;
}

export interface SearchSuggestion {
  term: string;
  count: number;
  similarity: number;
}

export interface SmartSearchResponse {
  query: string;
  docs: DocSearchResult[];
  total_matches: number;
  total_ocr_pages: number;
  suggestions: SearchSuggestion[];
}

export interface PeerWindowTarget {
  pid: number;
  pipe_name: string;
}

export interface TransferTabInput {
  doc_id: string;
  current_page: number;
  zoom: number;
}

export interface ImportedTabPayload {
  doc: DocInfo;
  current_page: number;
  zoom: number;
}

export type TextHAlign = "left" | "center" | "right";
export type TextVAlign = "top" | "middle" | "bottom";

export interface ShapeTextSpec {
  text: string;
  font_family: string;
  font_size: number;
  bold: boolean;
  italic: boolean;
  color_rgba: [number, number, number, number];
  h_align: TextHAlign;
  v_align: TextVAlign;
}

export interface PageObjectInfo {
  index: number;
  obj_type: "text" | "path" | "image" | "shading" | "form" | string;
  norm_rect: NormRect;
  pdf_bounds: [number, number, number, number];
  fill_rgba: [number, number, number, number];
  stroke_rgba: [number, number, number, number];
  stroke_width: number;
  text: string | null;
  font_name: string | null;
  font_size: number | null;
  matrix: [number, number, number, number, number, number];
  shape_text?: ShapeTextSpec | null;
  quad?: number[] | null;
  rotation_deg?: number;
  font_family?: string | null;
  font_weight?: number | null;
  font_italic?: boolean | null;
  opacity?: number;
  dash_pattern?: number[];
  line_cap?: number;
  line_join?: number;
  is_stroke_only_path?: boolean;
  path_hit_segments?: number[][] | null;
  form_child_count?: number;
}

export interface FontFamilyInfo {
  family: string;
  has_bold: boolean;
  has_italic: boolean;
}

export type OrganizeStep =
  | { kind: "existing_page"; page_index: number; rotate_delta: number }
  | { kind: "blank_page"; width_pt: number; height_pt: number }
  | { kind: "external_pdf_page"; path: string; page_index: number; rotate_delta: number }
  | {
      kind: "external_image_page";
      path: string;
      width_pt: number;
      height_pt: number;
      rotate_delta?: number;
    };

export interface CombinePage {
  doc_id: string;
  page_index: number;
  rotate_delta: number;
}

export type MergeInput =
  | { kind: "pdf"; path: string; password?: string }
  | { kind: "image"; path: string; width_pt: number; height_pt: number }
  | { kind: "doc"; doc_id: string };

export interface MergeProbe {
  page_count: number;
  is_encrypted: boolean;
  needs_password: boolean;
}

export type FitMode = "fit" | "fill" | "stretch";

export interface PageNumberConfig {
  pages: number[];
  position: string;
  start_number: number;
  format: string;
  font_family: string;
  font_size: number;
  color_rgba: [number, number, number, number];
  margin_pt: number;
}

export interface WatermarkConfig {
  pages: number[];
  text: string;
  font_family: string;
  font_size: number;
  color_rgba: [number, number, number, number];
  angle_deg: number;
}

export type InteractionMode =
  | "hand"
  | "view"
  | "edit_object"
  | "edit_text"
  | "split_text"
  | "edit_paragraph"
  | "add_text"
  | "crop"
  | "annotate"
  | "measure"
  | "redact";

export type AnnotTool = "highlight" | "underline" | "note" | "arrow" | "ink" | "stamp";
export type MeasureTool = "distance" | "perimeter" | "area";
export type MeasureUnit = "mm" | "cm" | "m";

export interface MeasurementItem {
  id: string;
  pageIndex: number;
  kind: MeasureTool;
  points: [number, number][];
  label: string;
  value: number;
  unit: string;
}

export type ScrollMode = "continuous" | "single";
export type DocKind = "pdf" | "markdown";
export type MdViewMode = "reader" | "split" | "source";
export type MdPdfTemplate = "report" | "github" | "academic" | "dark";

export interface MdDocInfo {
  doc_id: string;
  file_path: string | null;
  file_name: string;
  content: string;
  dirty: boolean;
  revision: number;
  disk_mtime_ms: number | null;
  size_bytes: number;
}

export interface MdHeadingItem {
  id: string;
  level: number;
  text: string;
  line: number;
}

export interface MdDiskChangeInfo {
  changed: boolean;
  disk_mtime_ms: number | null;
}

export interface MdPdfExportConfig {
  page_size: string;
  orientation: string;
  margin_top_mm: number;
  margin_bottom_mm: number;
  margin_left_mm: number;
  margin_right_mm: number;
  scale: number;
  print_backgrounds: boolean;
  show_header_footer: boolean;
  header_title: string;
  footer_text: string;
  embed_bookmarks: boolean;
  pdf_title: string;
  pdf_author: string;
  headings: [string, number][];
}
export interface ViewportSlice {
  startPage: number;
  startFrac: number;
  endPage: number;
  endFrac: number;
}
export interface ViewportTracker {
  getCurrent: () => ViewportSlice;
  emit: (slice: ViewportSlice) => void;
  subscribe: (fn: (slice: ViewportSlice) => void) => () => void;
  scrubTo: (pageIndex: number, fracInPage: number) => void;
  subscribeScrub: (fn: (pageIndex: number, fracInPage: number) => void) => () => void;
}
export type RibbonTab = "home" | "edit" | "review" | "page" | "document" | "protect";
export type ModalKind =
  | null
  | "organize"
  | "combine_pages"
  | "split_file"
  | "merge"
  | "split_page"
  | "resize_page"
  | "nup"
  | "booklet"
  | "page_numbers"
  | "watermark"
  | "print"
  | "export"
  | "doc_info"
  | "compress"
  | "signature_pad"
  | "digital_sign"
  | "verify_sig"
  | "ocr"
  | "scan_clean"
  | "photo_scan"
  | "blank_pages"
  | "md_export";

export interface RecentFileEntry {
  path: string;
  name: string;
  opened_at_ms: number;
  size_bytes: number;
}

export interface PageTextMap {
  text: string;
  rects: [number, number, number, number][];
  /** Optional visual clockwise angle in degrees `[0, 360)` per character, or `-1` if unknown. */
  angles?: number[];
  /** Visual page dimensions in PDF points (used to scale normalized floors on large CAD sheets). */
  page_width_pt?: number;
  page_height_pt?: number;
  /** True when the page has visible image regions (>= 40 pt) without an existing OCR text layer. */
  has_unrecognized_images?: boolean;
}

export interface PrinterInfo {
  name: string;
  is_default: boolean;
}

export interface PrintConfig {
  printer_name: string;
  pages: number[];
  copies: number;
  fit_to_page: boolean;
  output_file: string | null;
  scale_mode?: "fit" | "actual" | "custom";
  custom_scale_pct?: number;
  auto_center?: boolean;
  orientation?: "auto" | "portrait" | "landscape";
  grayscale?: boolean;
  include_annotations?: boolean;
  nup_per_sheet?: number;
  duplex?: "simplex" | "long_edge" | "short_edge";
}

export interface PdfMetadataInfo {
  title: string;
  author: string;
  subject: string;
  keywords: string;
  creator: string;
  producer: string;
  pdf_version: string;
  file_size_bytes: number;
  page_count: number;
  is_encrypted: boolean;
}

export interface PdfMetadataUpdate {
  title: string;
  author: string;
  subject: string;
  keywords: string;
}

export interface AnnotationInfo {
  index: number;
  subtype: "text" | "square" | "highlight" | "underline" | "stamp" | "ink" | string;
  norm_rect: NormRect;
  color_rgba: [number, number, number, number];
  contents: string | null;
}

export type CreateAnnotationReq =
  | { kind: "highlight"; rects: NormRect[]; color_rgba: [number, number, number, number] }
  | { kind: "underline"; rects: NormRect[]; color_rgba: [number, number, number, number] }
  | {
      kind: "note";
      x: number;
      y: number;
      contents: string;
      color_rgba: [number, number, number, number];
    }
  | {
      kind: "arrow";
      start: [number, number];
      end: [number, number];
      color_rgba: [number, number, number, number];
      stroke_width: number;
      label: string | null;
    }
  | {
      kind: "ink";
      strokes: [number, number][][];
      color_rgba: [number, number, number, number];
      stroke_width: number;
    }
  | {
      kind: "stamp";
      image_path: string | null;
      png_bytes: number[] | null;
      rect: NormRect;
      remove_white_bg: boolean;
      white_threshold: number;
    };

export type CompressPreset = "high" | "balanced" | "strong";

export interface PdfSpaceAudit {
  total_bytes: number;
  images_bytes: number;
  fonts_bytes: number;
  content_bytes: number;
  metadata_junk_bytes: number;
  other_bytes: number;
  image_count: number;
  unique_image_count: number;
  duplicate_image_bytes: number;
  has_signatures: boolean;
  is_encrypted: boolean;
  estimated_lossless_bytes: number;
  estimated_min_bytes: number;
}

export type CompressMode =
  | { mode: "preset"; preset: CompressPreset }
  | {
      mode: "target_size";
      target_bytes: number;
      allow_grayscale: boolean;
      allow_bilevel_scans: boolean;
      use_zopfli: boolean;
    };

export type CompressPdfReq = CompressMode & {
  strip_metadata_junk?: boolean;
  deduplicate_streams?: boolean;
  output_path?: string | null;
};

export interface CompressProgress {
  stage: string;
  percent: number;
  current_bytes: number;
  target_bytes: number | null;
  iteration: number;
  max_iterations: number;
}

export interface CompressResult {
  doc_info: DocInfo;
  original_bytes: number;
  compressed_bytes: number;
  target_bytes?: number | null;
  target_met?: boolean;
  effective_dpi?: number | null;
  effective_quality?: number | null;
  images_optimized?: number;
  duplicates_removed?: number;
  junk_bytes_removed?: number;
  iterations?: number;
  strategy_note?: string;
  output_path?: string | null;
}

export interface SigningCertInfo {
  thumbprint: string;
  subject_cn: string;
  issuer_cn: string;
  valid_until: string;
}

export type SignCertSource =
  | { kind: "windows_store"; thumbprint: string }
  | { kind: "pfx_file"; pfx_path: string; password: string }
  | { kind: "self_signed"; common_name: string };

export interface SignPdfReq {
  source: SignCertSource;
  page_index: number;
  rect: NormRect;
  signer_label: string;
  reason: string;
  location: string;
  stamp_png_bytes: number[] | null;
}

export interface PdfSignatureStatus {
  field_name: string;
  signer_cn: string;
  reason: string;
  location: string;
  signing_time: string;
  byte_range_valid: boolean;
  crypto_valid: boolean;
  sub_filter: string;
  issuer_cn?: string;
  cert_valid_from?: string;
  cert_valid_to?: string;
  covers_whole_document?: boolean;
  trust_status?: "trusted" | "untrusted" | "invalid" | string;
  status_detail?: string;
  doc_mdp_permission?: number;
  is_timestamp?: boolean;
  page_index?: number | null;
  norm_rect?: NormRect | null;
  signed_revision_end?: number | null;
  subsequent_changes?: "none" | "subsequent_signatures" | "unsigned_updates" | "content_modified" | string;
}

export interface OcrLangInfo {
  tag: string;
  display_name: string;
  is_vietnamese: boolean;
}

export interface OcrPagesReq {
  pages: number[];
  lang_tag: string | null;
  embed_searchable_layer: boolean;
}

export interface OcrPagesResult {
  doc_info: DocInfo;
  recognized_text: string;
  pages_processed: number;
  words_recognized: number;
  used_lang: string;
}

export interface ParagraphRunInfo {
  text: string;
  font_family: string;
  font_size: number;
  bold: boolean;
  italic: boolean;
  fill_rgba: [number, number, number, number];
}

export interface ParagraphRunInput {
  text: string;
  font_family: string;
  font_size: number;
  bold: boolean;
  italic: boolean;
  fill_rgba: [number, number, number, number];
}

export interface ParagraphLineInfo {
  text: string;
  norm_rect: NormRect;
  baseline_norm: [number, number];
  runs: ParagraphRunInfo[];
  obj_indices?: number[];
}

export interface ParagraphInfo {
  id: number;
  obj_indices: number[];
  norm_rect: NormRect;
  pdf_bounds: [number, number, number, number];
  column_width_pt: number;
  text: string;
  font_name: string;
  font_size: number;
  bold: boolean;
  italic: boolean;
  fill_rgba: [number, number, number, number];
  line_count: number;
  line_spacing_pt?: number;
  align?: "left" | "center" | "right" | "justify" | string;
  angle_deg?: number;
  first_baseline_norm?: [number, number] | null;
  lines?: ParagraphLineInfo[];
  has_mixed_styles?: boolean;
  /** Lines of one running paragraph: a longer line may wrap. Otherwise every line stands alone. */
  flows?: boolean;
}

export interface ReplaceParagraphReq {
  page_index: number;
  obj_indices: number[];
  column_width_pt: number;
  orig_norm_rect: NormRect;
  new_text: string;
  font_family: string;
  bold: boolean;
  italic: boolean;
  font_size: number;
  fill_rgba: [number, number, number, number];
  push_below: boolean;
  align?: "left" | "center" | "right" | "justify" | string | null;
  line_spacing_pt?: number | null;
  angle_deg?: number | null;
  first_baseline_norm?: [number, number] | null;
  runs?: ParagraphRunInput[] | null;
  /** Redraw only the lines that changed. */
  keep_lines?: boolean;
  /** `false`: a line never wraps. */
  wrap?: boolean;
}

export interface InsertShapeReq {
  kind: "rect" | "round_rect" | "ellipse" | "line" | "arrow" | string;
  norm_rect: NormRect;
  fill_rgba: [number, number, number, number];
  stroke_rgba: [number, number, number, number];
  stroke_width: number;
  dash_pattern?: number[];
  line_cap?: number;
  line_join?: number;
}

export interface ObjectStyleExtReq {
  obj_indices: number[];
  fill_rgba?: [number, number, number, number] | null;
  stroke_rgba?: [number, number, number, number] | null;
  stroke_width?: number | null;
  opacity?: number | null;
  dash_pattern?: number[] | null;
  line_cap?: number | null;
  line_join?: number | null;
  blend_mode?: string | null;
}

export interface ShellPreviewStatus {
  registered: boolean;
  dll_path: string;
  dll_exists: boolean;
}

export interface DefaultPdfAppStatus {
  is_default: boolean;
  registered: boolean;
  current_prog_id: string;
  opened_system_settings: boolean;
}

export interface UserPreferences {
  theme: "light" | "dark";
  lang: "en" | "vi";
  auto_update?: boolean;
  update_reminders?: boolean;
}

export interface UpdateInfo {
  /** False in builds made without an update address. */
  enabled: boolean;
  /** "service" uses the SYSTEM update task; "self" uses the 1.0.0 in-app flow. */
  mode?: "service" | "self";
  /** Check in the background after launch and every six hours. */
  auto: boolean;
  /** Show a reminder window when a new version is downloaded (per-user). */
  reminders?: boolean;
  current_version: string;
  state: "idle" | "checking" | "up_to_date" | "ready" | "installing" | "installed" | "error";
  new_version: string | null;
  error: "network" | "service" | "install" | "bad_data" | "disk" | null;
  due?: boolean;
  quiet?: boolean;
}

export interface ResumeTab {
  path: string;
  password: string | null;
  page: number;
  zoom: number;
  md_view?: MdViewMode | null;
}

export interface ResumeTabsPayload {
  tabs: ResumeTab[];
  active: number;
}

export interface SwitchTabInput {
  doc_id?: string;
  path: string;
  password?: string | null;
  page: number;
  zoom: number;
  md_view?: MdViewMode | null;
}

export type HandoffStatus =
  | "idle"
  | "waiting_unsaved"
  | "waiting_busy"
  | "switching"
  | "failed";

export type RulerUnit = "mm" | "cm" | "in" | "pt";

export interface PageGuide {
  id: string;
  axis: "h" | "v";
  pageIndex: number;
  posNorm: number;
}

// ── Scan cleanup ──────────────────────────────────────────────
export interface ScanCleanOptions {
  pages: number[] | null;
  straighten: boolean;
  despeckle: boolean;
  remove_borders: boolean;
  keep_color: boolean;
  text_weight: number;
}

export interface ScanPageInfo {
  page_index: number;
  width_px: number;
  height_px: number;
  dpi: number;
  photo_like?: boolean;
}

export interface ScanCleanPageReport {
  page_index: number;
  skew_deg: number;
  warp_px: number;
  specks_removed: number;
  layers: "text" | "text+gray" | "text+color";
  straighten_skipped?: boolean;
}

export interface ScanCleanProgress {
  done: number;
  total: number;
  page_index: number;
}

export interface ScanCleanResult {
  doc_info: DocInfo;
  pages: ScanCleanPageReport[];
  skipped_pages?: number[];
  original_bytes: number;
  new_bytes: number;
}

// ── Blank page detection ──────────────────────────────────────
export type BlankPageKind = "blank" | "nearly";

export interface BlankPage {
  page_index: number;
  kind: BlankPageKind;
}

export interface BlankPagesProgress {
  done: number;
  total: number;
  page_index: number;
}

// ── Photo to Scan ─────────────────────────────────────────────
export type PageQuad = [
  [number, number],
  [number, number],
  [number, number],
  [number, number],
];

export interface PhotoScanInfo {
  width_px: number;
  height_px: number;
  quad: PageQuad;
  confident: boolean;
}

export type PhotoPageStyle = "scan" | "photo";

export interface PhotoScanItem {
  path: string;
  quad: PageQuad;
  rotate_quarter: number;
}

export interface PhotoScanOptions {
  style: PhotoPageStyle;
  keep_color: boolean;
  text_weight: number;
}

export interface PhotoScanProgress {
  done: number;
  total: number;
  page_index: number;
}
