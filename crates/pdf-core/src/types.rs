use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PdfError {
    #[error("Failed to load pdfium.dll: {0}")]
    PdfiumLoad(String),
    #[error("Document not found: {0}")]
    DocNotFound(String),
    #[error("Invalid PDF or password required (code {0})")]
    LoadFailed(u32),
    #[error("Page index {0} out of range (total {1})")]
    PageOutOfRange(usize, usize),
    #[error("Object index {0} out of range")]
    ObjectOutOfRange(usize),
    #[error("Invalid object type: expected {0}")]
    InvalidObjectType(String),
    #[error("Font error: {0}")]
    Font(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("Operation failed: {0}")]
    Other(String),
}

pub type PdfResult<T> = Result<T, PdfError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageDimensionInfo {
    pub index: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub rotation: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocInfo {
    pub doc_id: String,
    pub file_path: Option<String>,
    pub file_name: String,
    pub page_count: usize,
    pub pages: Vec<PageDimensionInfo>,
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub revision: u64,
    #[serde(default)]
    pub is_encrypted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BookmarkNode {
    pub title: String,
    pub page_index: Option<usize>,
    pub children: Vec<BookmarkNode>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchMatch {
    pub page_index: usize,
    pub snippet: String,
    pub rects: Vec<NormRect>,
    #[serde(default)]
    pub from_ocr: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocSearchResult {
    pub doc_id: String,
    pub file_name: String,
    pub matches: Vec<SearchMatch>,
    pub ocr_pages_scanned: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchSuggestion {
    pub term: String,
    pub count: usize,
    pub similarity: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SmartSearchResponse {
    pub query: String,
    pub docs: Vec<DocSearchResult>,
    pub total_matches: usize,
    pub total_ocr_pages: usize,
    pub suggestions: Vec<SearchSuggestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShapeTextSpec {
    pub text: String,
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color_rgba: [u8; 4],
    /// "left" | "center" | "right"
    pub h_align: String,
    /// "top" | "middle" | "bottom"
    pub v_align: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageObjectInfo {
    pub index: usize,
    pub obj_type: String,
    pub norm_rect: NormRect,
    pub pdf_bounds: [f32; 4],
    pub fill_rgba: [u8; 4],
    pub stroke_rgba: [u8; 4],
    pub stroke_width: f32,
    pub text: Option<String>,
    pub font_name: Option<String>,
    pub font_size: Option<f32>,
    pub matrix: [f32; 6],
    #[serde(default)]
    pub shape_text: Option<ShapeTextSpec>,
    #[serde(default)]
    pub quad: Option<[f32; 8]>,
    #[serde(default)]
    pub rotation_deg: f32,
    #[serde(default)]
    pub font_family: Option<String>,
    #[serde(default)]
    pub font_weight: Option<i32>,
    #[serde(default)]
    pub font_italic: Option<bool>,
    #[serde(default = "default_opacity_one")]
    pub opacity: f32,
    #[serde(default)]
    pub dash_pattern: Vec<f32>,
    #[serde(default)]
    pub line_cap: i32,
    #[serde(default)]
    pub line_join: i32,
    #[serde(default)]
    pub is_stroke_only_path: bool,
    #[serde(default)]
    pub path_hit_segments: Option<Vec<[f32; 4]>>,
    #[serde(default)]
    pub form_child_count: usize,
    /// Id of the text block the user built by editing, splitting or joining.
    #[serde(default)]
    pub text_block: Option<String>,
}

fn default_opacity_one() -> f32 {
    1.0
}

fn default_align_left() -> String {
    "left".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FontFamilyInfo {
    pub family: String,
    pub has_bold: bool,
    pub has_italic: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrganizeStep {
    ExistingPage {
        page_index: usize,
        rotate_delta: i32,
    },
    BlankPage {
        width_pt: f32,
        height_pt: f32,
    },
    ExternalPdfPage {
        path: String,
        page_index: usize,
        rotate_delta: i32,
    },
    ExternalImagePage {
        path: String,
        width_pt: f32,
        height_pt: f32,
        #[serde(default)]
        rotate_delta: i32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CombinePage {
    pub doc_id: String,
    pub page_index: usize,
    #[serde(default)]
    pub rotate_delta: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MergeInput {
    Pdf {
        path: String,
        #[serde(default)]
        password: Option<String>,
    },
    /// The page keeps this size, turned to landscape for images wider than they are tall.
    Image { path: String, width_pt: f32, height_pt: f32 },
    /// An open tab, taken as it is now, unsaved edits included.
    Doc { doc_id: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeProbe {
    pub page_count: usize,
    pub is_encrypted: bool,
    pub needs_password: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    Fit,
    Fill,
    Stretch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageNumberConfig {
    pub pages: Vec<usize>,
    pub position: String, // "bottom-center", "bottom-right", "bottom-left", "top-center", "top-right", "top-left"
    pub start_number: i32,
    pub format: String, // e.g. "Trang {n}/{total}" or "{n}"
    pub font_family: String,
    pub font_size: f32,
    pub color_rgba: [u8; 4],
    pub margin_pt: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatermarkConfig {
    pub pages: Vec<usize>,
    pub text: String,
    pub font_family: String,
    pub font_size: f32,
    pub color_rgba: [u8; 4],
    pub angle_deg: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PageTextMap {
    pub text: String,
    pub rects: Vec<[f32; 4]>,
    /// Visual clockwise orientation in degrees `[0, 360)` for each character (combining PDFium's
    /// `FPDFText_GetCharAngle` with the page `/Rotate`), or `-1.0` when unavailable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub angles: Vec<f32>,
    /// Visual page width/height in PDF points (used to scale normalized floors on large CAD sheets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_width_pt: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_height_pt: Option<f32>,
    /// True when the page has at least one visible image region (>= 40 pt) that has not yet been
    /// recognized into this map, so the viewer can run background OCR on demand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_unrecognized_images: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrinterInfo {
    pub name: String,
    pub is_default: bool,
}

fn default_scale_mode() -> String {
    "fit".to_string()
}

fn default_custom_scale_pct() -> f32 {
    100.0
}

fn default_true() -> bool {
    true
}

fn default_orientation() -> String {
    "auto".to_string()
}

fn default_nup_per_sheet() -> u32 {
    1
}

fn default_duplex() -> String {
    "simplex".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintConfig {
    pub printer_name: String,
    pub pages: Vec<usize>,
    pub copies: u32,
    pub fit_to_page: bool,
    pub output_file: Option<String>,
    #[serde(default = "default_scale_mode")]
    pub scale_mode: String,
    #[serde(default = "default_custom_scale_pct")]
    pub custom_scale_pct: f32,
    #[serde(default = "default_true")]
    pub auto_center: bool,
    #[serde(default = "default_orientation")]
    pub orientation: String,
    #[serde(default)]
    pub grayscale: bool,
    #[serde(default = "default_true")]
    pub include_annotations: bool,
    #[serde(default = "default_nup_per_sheet")]
    pub nup_per_sheet: u32,
    #[serde(default = "default_duplex")]
    pub duplex: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfMetadataInfo {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub creator: String,
    pub producer: String,
    pub pdf_version: String,
    pub file_size_bytes: usize,
    pub page_count: usize,
    pub is_encrypted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfMetadataUpdate {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnotationInfo {
    pub index: usize,
    pub subtype: String,
    pub norm_rect: NormRect,
    pub color_rgba: [u8; 4],
    pub contents: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CreateAnnotationReq {
    Highlight {
        rects: Vec<NormRect>,
        color_rgba: [u8; 4],
    },
    Underline {
        rects: Vec<NormRect>,
        color_rgba: [u8; 4],
    },
    Note {
        x: f32,
        y: f32,
        contents: String,
        color_rgba: [u8; 4],
    },
    Arrow {
        start: [f32; 2],
        end: [f32; 2],
        color_rgba: [u8; 4],
        stroke_width: f32,
        label: Option<String>,
    },
    Ink {
        strokes: Vec<Vec<[f32; 2]>>,
        color_rgba: [u8; 4],
        stroke_width: f32,
    },
    Stamp {
        image_path: Option<String>,
        png_bytes: Option<Vec<u8>>,
        rect: NormRect,
        remove_white_bg: bool,
        white_threshold: u8,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompressPreset {
    High,
    Balanced,
    Strong,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfSpaceAudit {
    pub total_bytes: usize,
    pub images_bytes: usize,
    pub fonts_bytes: usize,
    pub content_bytes: usize,
    pub metadata_junk_bytes: usize,
    pub other_bytes: usize,
    pub image_count: usize,
    pub unique_image_count: usize,
    pub duplicate_image_bytes: usize,
    pub has_signatures: bool,
    pub is_encrypted: bool,
    pub estimated_lossless_bytes: usize,
    pub estimated_min_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum CompressMode {
    Preset {
        preset: CompressPreset,
    },
    TargetSize {
        target_bytes: usize,
        #[serde(default)]
        allow_grayscale: bool,
        #[serde(default)]
        allow_bilevel_scans: bool,
        #[serde(default)]
        use_zopfli: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressPdfReq {
    #[serde(flatten)]
    pub mode: CompressMode,
    #[serde(default = "default_true")]
    pub strip_metadata_junk: bool,
    #[serde(default = "default_true")]
    pub deduplicate_streams: bool,
    #[serde(default)]
    pub output_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressProgress {
    pub stage: String,
    pub percent: u8,
    pub current_bytes: usize,
    pub target_bytes: Option<usize>,
    pub iteration: usize,
    pub max_iterations: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompressResult {
    pub doc_info: DocInfo,
    pub original_bytes: usize,
    pub compressed_bytes: usize,
    #[serde(default)]
    pub target_bytes: Option<usize>,
    #[serde(default)]
    pub target_met: bool,
    #[serde(default)]
    pub effective_dpi: Option<u32>,
    #[serde(default)]
    pub effective_quality: Option<u8>,
    #[serde(default)]
    pub images_optimized: usize,
    #[serde(default)]
    pub duplicates_removed: usize,
    #[serde(default)]
    pub junk_bytes_removed: usize,
    #[serde(default)]
    pub iterations: usize,
    #[serde(default)]
    pub strategy_note: String,
    #[serde(default)]
    pub output_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SigningCertInfo {
    pub thumbprint: String,
    pub subject_cn: String,
    pub issuer_cn: String,
    pub valid_until: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SignCertSource {
    WindowsStore { thumbprint: String },
    PfxFile { pfx_path: String, password: String },
    SelfSigned { common_name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignPdfReq {
    pub source: SignCertSource,
    pub page_index: usize,
    pub rect: NormRect,
    pub signer_label: String,
    pub reason: String,
    pub location: String,
    pub stamp_png_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfSignatureStatus {
    pub field_name: String,
    pub signer_cn: String,
    #[serde(default)]
    pub issuer_cn: String,
    #[serde(default)]
    pub cert_valid_from: String,
    #[serde(default)]
    pub cert_valid_to: String,
    pub reason: String,
    pub location: String,
    pub signing_time: String,
    pub byte_range_valid: bool,
    pub crypto_valid: bool,
    #[serde(default)]
    pub covers_whole_document: bool,
    #[serde(default)]
    pub trust_status: String,
    #[serde(default)]
    pub status_detail: String,
    #[serde(default)]
    pub doc_mdp_permission: u32,
    #[serde(default)]
    pub is_timestamp: bool,
    #[serde(default)]
    pub page_index: Option<usize>,
    #[serde(default)]
    pub norm_rect: Option<NormRect>,
    #[serde(default)]
    pub signed_revision_end: Option<usize>,
    #[serde(default)]
    pub subsequent_changes: String,
    pub sub_filter: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrLangInfo {
    pub tag: String,
    pub display_name: String,
    pub is_vietnamese: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrPagesReq {
    pub pages: Vec<usize>,
    pub lang_tag: Option<String>,
    pub embed_searchable_layer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OcrPagesResult {
    pub doc_info: DocInfo,
    pub recognized_text: String,
    pub pages_processed: usize,
    pub words_recognized: usize,
    pub used_lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParagraphRunInfo {
    pub text: String,
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub fill_rgba: [u8; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParagraphRunInput {
    pub text: String,
    pub font_family: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub fill_rgba: [u8; 4],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParagraphLineInfo {
    pub text: String,
    pub norm_rect: NormRect,
    pub baseline_norm: [f32; 2],
    pub runs: Vec<ParagraphRunInfo>,
    #[serde(default)]
    pub obj_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParagraphInfo {
    pub id: usize,
    pub obj_indices: Vec<usize>,
    pub norm_rect: NormRect,
    pub pdf_bounds: [f32; 4],
    pub column_width_pt: f32,
    pub text: String,
    pub font_name: String,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub fill_rgba: [u8; 4],
    pub line_count: usize,
    #[serde(default)]
    pub line_spacing_pt: f32,
    #[serde(default = "default_align_left")]
    pub align: String,
    #[serde(default)]
    pub angle_deg: f32,
    #[serde(default)]
    pub first_baseline_norm: Option<[f32; 2]>,
    #[serde(default)]
    pub lines: Vec<ParagraphLineInfo>,
    #[serde(default)]
    pub has_mixed_styles: bool,
    /// Lines of one running paragraph: a longer line may wrap. `false`: every line stands alone.
    #[serde(default)]
    pub flows: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplaceParagraphReq {
    pub page_index: usize,
    pub obj_indices: Vec<usize>,
    pub column_width_pt: f32,
    pub orig_norm_rect: NormRect,
    pub new_text: String,
    pub font_family: String,
    pub bold: bool,
    pub italic: bool,
    pub font_size: f32,
    pub fill_rgba: [u8; 4],
    pub push_below: bool,
    #[serde(default)]
    pub align: Option<String>,
    #[serde(default)]
    pub line_spacing_pt: Option<f32>,
    #[serde(default)]
    pub angle_deg: Option<f32>,
    #[serde(default)]
    pub first_baseline_norm: Option<[f32; 2]>,
    #[serde(default)]
    pub runs: Option<Vec<ParagraphRunInput>>,
    /// Redraw only the lines that changed; the others keep their original objects.
    #[serde(default)]
    pub keep_lines: bool,
    /// `false`: a line never wraps, however long it gets. Default `true`.
    #[serde(default)]
    pub wrap: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InsertShapeReq {
    pub kind: String,
    pub norm_rect: NormRect,
    pub fill_rgba: [u8; 4],
    pub stroke_rgba: [u8; 4],
    pub stroke_width: f32,
    #[serde(default)]
    pub dash_pattern: Vec<f32>,
    #[serde(default)]
    pub line_cap: i32,
    #[serde(default)]
    pub line_join: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObjectStyleExtReq {
    pub obj_indices: Vec<usize>,
    pub fill_rgba: Option<[u8; 4]>,
    pub stroke_rgba: Option<[u8; 4]>,
    pub stroke_width: Option<f32>,
    pub opacity: Option<f32>,
    pub dash_pattern: Option<Vec<f32>>,
    pub line_cap: Option<i32>,
    pub line_join: Option<i32>,
    pub blend_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellPreviewStatus {
    pub registered: bool,
    pub dll_path: String,
    pub dll_exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DefaultPdfAppStatus {
    pub is_default: bool,
    pub registered: bool,
    pub current_prog_id: String,
    pub opened_system_settings: bool,
}

// ── Scan cleanup (print-like restoration of scanned pages) ──────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanCleanOptions {
    /// Page indexes to clean; `None` = every detected scanned page.
    #[serde(default)]
    pub pages: Option<Vec<usize>>,
    /// Deskew + per-region dewarp so text lines are perfectly straight.
    #[serde(default = "default_true")]
    pub straighten: bool,
    /// Remove specks, dust and faint dirt.
    #[serde(default = "default_true")]
    pub despeckle: bool,
    /// Remove scanner borders / shadows outside the paper.
    #[serde(default = "default_true")]
    pub remove_borders: bool,
    /// Keep coloured ink (stamps, signatures) in colour; otherwise everything becomes black text.
    #[serde(default = "default_true")]
    pub keep_color: bool,
    /// Text stroke weight, -2 (thin) ..= 2 (bold).
    #[serde(default)]
    pub text_weight: i32,
}

impl Default for ScanCleanOptions {
    fn default() -> Self {
        Self {
            pages: None,
            straighten: true,
            despeckle: true,
            remove_borders: true,
            keep_color: true,
            text_weight: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanPageInfo {
    pub page_index: usize,
    pub width_px: u32,
    pub height_px: u32,
    pub dpi: f32,
    #[serde(default)]
    pub photo_like: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanCleanPageReport {
    pub page_index: usize,
    pub skew_deg: f32,
    /// Largest line correction applied by the dewarp field, in 300-dpi pixels.
    pub warp_px: f32,
    pub specks_removed: usize,
    /// "text", "text+gray" or "text+color".
    pub layers: String,
    /// True when straightening/dewarping was skipped because the page has overlays (text, annotations, forms or vector drawings).
    #[serde(default)]
    pub straighten_skipped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanCleanProgress {
    pub done: usize,
    pub total: usize,
    pub page_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanCleanResult {
    pub doc_info: DocInfo,
    pub pages: Vec<ScanCleanPageReport>,
    /// Pages that look like scans but whose image format could not be decoded; left as they were.
    pub skipped_pages: Vec<usize>,
    pub original_bytes: usize,
    pub new_bytes: usize,
}

// ── Blank page detection ────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BlankPageKind {
    Blank,
    Nearly,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BlankPage {
    pub page_index: usize,
    pub kind: BlankPageKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlankPagesProgress {
    pub done: usize,
    pub total: usize,
    pub page_index: usize,
}

// ── Photo to Scan ───────────────────────────────────────────────────────────
pub use crate::photo_scan::{
    PhotoPageStyle, PhotoScanInfo, PhotoScanItem, PhotoScanOptions, PhotoScanProgress,
};
