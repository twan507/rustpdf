pub mod annotations;
pub mod atomic_io;
pub mod blank_pages;
pub mod compress;
pub mod coords;
pub mod document_ops;
mod draw_font;
pub mod fonts;
pub mod image_decode;
pub mod objects;
pub mod ocr;
pub mod organize;
pub mod pdfium_ffi;
pub mod photo_light;
pub mod photo_rectify;
pub mod photo_scan;
pub mod printing;
pub mod redact;
pub mod reflow;
pub mod render;
pub mod scan_clean;
pub mod search;
pub mod security;
pub mod signing;
pub mod text_edit;
pub mod text_flow;
mod text_spacing;
pub mod types;

pub use atomic_io::atomic_write_file;
pub use security::enrich_pdf_metadata_and_outlines;

#[cfg(test)]
mod image_embed_tests;
#[cfg(test)]
mod image_text_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_block_tests;

use document_ops::MergeSource;
use pdfium_ffi::{evict_cached_doc, with_cached_doc, with_pdfium, OwnedDoc, OwnedPage};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use types::{
    AnnotationInfo, BlankPage, BlankPagesProgress, BookmarkNode, CombinePage, CompressMode,
    CompressPdfReq, CompressPreset, CompressProgress,
    CompressResult, CreateAnnotationReq, DocInfo, DocSearchResult, FitMode, FontFamilyInfo,
    InsertShapeReq, MergeInput, MergeProbe, NormRect, ObjectStyleExtReq, OcrLangInfo, OcrPagesReq,
    OcrPagesResult, OrganizeStep, PageDimensionInfo, PageNumberConfig, PageObjectInfo,
    PageTextMap, ParagraphInfo, PdfError, PdfMetadataInfo, PdfMetadataUpdate, PdfResult,
    PdfSignatureStatus, PdfSpaceAudit, PhotoScanInfo, PhotoScanItem, PhotoScanOptions,
    PhotoScanProgress, PrintConfig, PrinterInfo, ReplaceParagraphReq, ScanCleanOptions,
    ScanCleanPageReport, ScanCleanProgress, ScanCleanResult, ScanPageInfo, SearchMatch,
    ShapeTextSpec, SignPdfReq, SigningCertInfo, SmartSearchResponse, WatermarkConfig,
};
use uuid::Uuid;

/// Keeps Windows COM loaded for the life of the process; call before using any WinRT class.
///
/// `windows-rs` caches WinRT class factories in statics. When another thread (a printer driver, for
/// example) happens to have COM running at that moment, nothing pins it, and the cached pointers
/// dangle as soon as that thread shuts COM down: the next OCR call dies with 0xC0000005.
#[cfg(windows)]
pub(crate) fn keep_com_alive() {
    static PINNED: std::sync::Once = std::sync::Once::new();
    PINNED.call_once(|| {
        // SAFETY: no preconditions. The returned cookie is dropped on purpose, never released.
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

const MAX_UNDO_BYTES: usize = 150 * 1024 * 1024;
const MAX_UNDO_STEPS: usize = 20;
const MAX_THUMB_CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_OCR_CACHE_BYTES: usize = 16 * 1024 * 1024;
const SEARCH_CHUNK_PAGES: usize = 24;
const SEARCH_MAX_MATCHES: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum OcrCacheKind {
    SearchWords,
    ImageTextMap,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct OcrCacheKey {
    kind: OcrCacheKind,
    doc_id: String,
    revision: u64,
    page_index: usize,
}

#[derive(Clone)]
enum OcrCacheValue {
    SearchWords(Vec<ocr::OcrWordBox>),
    ImageTextMap(PageTextMap),
}

impl OcrCacheValue {
    fn approx_bytes(&self) -> usize {
        match self {
            OcrCacheValue::SearchWords(words) => {
                64 + words
                    .iter()
                    .map(|w| std::mem::size_of::<ocr::OcrWordBox>() + w.text.capacity())
                    .sum::<usize>()
            }
            OcrCacheValue::ImageTextMap(tm) => {
                64 + tm.text.capacity()
                    + tm.rects.capacity() * std::mem::size_of::<[f32; 4]>()
                    + tm.angles.capacity() * std::mem::size_of::<f32>()
            }
        }
    }
}

#[derive(Default)]
struct OcrLruCache {
    entries: Vec<(OcrCacheKey, OcrCacheValue, usize)>,
    total_bytes: usize,
}

impl OcrLruCache {
    fn get_search_words(&mut self, doc_id: &str, revision: u64, page_index: usize) -> Option<Vec<ocr::OcrWordBox>> {
        let key = OcrCacheKey {
            kind: OcrCacheKind::SearchWords,
            doc_id: doc_id.to_string(),
            revision,
            page_index,
        };
        match self.get_raw(&key)? {
            OcrCacheValue::SearchWords(w) => Some(w),
            _ => None,
        }
    }

    fn insert_search_words(&mut self, doc_id: String, revision: u64, page_index: usize, words: Vec<ocr::OcrWordBox>) {
        self.insert_raw(
            OcrCacheKey {
                kind: OcrCacheKind::SearchWords,
                doc_id,
                revision,
                page_index,
            },
            OcrCacheValue::SearchWords(words),
        );
    }

    fn get_image_text_map(&mut self, doc_id: &str, revision: u64, page_index: usize) -> Option<PageTextMap> {
        let key = OcrCacheKey {
            kind: OcrCacheKind::ImageTextMap,
            doc_id: doc_id.to_string(),
            revision,
            page_index,
        };
        match self.get_raw(&key)? {
            OcrCacheValue::ImageTextMap(tm) => Some(tm),
            _ => None,
        }
    }

    fn insert_image_text_map(&mut self, doc_id: String, revision: u64, page_index: usize, tm: PageTextMap) {
        self.insert_raw(
            OcrCacheKey {
                kind: OcrCacheKind::ImageTextMap,
                doc_id,
                revision,
                page_index,
            },
            OcrCacheValue::ImageTextMap(tm),
        );
    }

    fn get_raw(&mut self, key: &OcrCacheKey) -> Option<OcrCacheValue> {
        let pos = self.entries.iter().position(|(k, _, _)| k == key)?;
        let last = self.entries.len() - 1;
        if pos != last {
            let item = self.entries.remove(pos);
            self.entries.push(item);
        }
        Some(self.entries.last().unwrap().1.clone())
    }

    fn insert_raw(&mut self, key: OcrCacheKey, val: OcrCacheValue) {
        if let Some(pos) = self.entries.iter().position(|(k, _, _)| k == &key) {
            let (_, _, old_bytes) = self.entries.remove(pos);
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        }
        let bytes = val.approx_bytes();
        if bytes > MAX_OCR_CACHE_BYTES {
            return;
        }
        while self.total_bytes + bytes > MAX_OCR_CACHE_BYTES && !self.entries.is_empty() {
            let (_, _, old_bytes) = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
        }
        self.total_bytes += bytes;
        self.entries.push((key, val, bytes));
    }

    fn evict_doc(&mut self, doc_id: &str) {
        self.entries.retain(|(k, _, bytes)| {
            if k.doc_id == doc_id {
                self.total_bytes = self.total_bytes.saturating_sub(*bytes);
                false
            } else {
                true
            }
        });
    }

    fn evict_page(&mut self, doc_id: &str, page_index: usize, old_rev: u64, new_rev: u64) {
        self.entries.retain_mut(|(k, _, bytes)| {
            if k.doc_id == doc_id && (k.page_index == page_index || k.revision != old_rev) {
                self.total_bytes = self.total_bytes.saturating_sub(*bytes);
                false
            } else {
                if k.doc_id == doc_id && k.revision == old_rev {
                    k.revision = new_rev;
                }
                true
            }
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ThumbCacheKey {
    doc_id: String,
    revision: u64,
    page_index: usize,
    max_width: u32,
}

#[derive(Default)]
struct ThumbLruCache {
    entries: Vec<(ThumbCacheKey, Vec<u8>)>,
    total_bytes: usize,
}

impl ThumbLruCache {
    fn get(&mut self, key: &ThumbCacheKey) -> Option<Vec<u8>> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let last = self.entries.len() - 1;
        if pos != last {
            let item = self.entries.remove(pos);
            self.entries.push(item);
        }
        Some(self.entries.last().unwrap().1.clone())
    }

    fn insert(&mut self, key: ThumbCacheKey, bytes: Vec<u8>) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            let (_, old) = self.entries.remove(pos);
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
        }
        let len = bytes.len();
        if len > MAX_THUMB_CACHE_BYTES {
            return;
        }
        while self.total_bytes + len > MAX_THUMB_CACHE_BYTES && !self.entries.is_empty() {
            let (_, old) = self.entries.remove(0);
            self.total_bytes = self.total_bytes.saturating_sub(old.len());
        }
        self.total_bytes += len;
        self.entries.push((key, bytes));
    }

    fn evict_doc(&mut self, doc_id: &str) {
        self.entries.retain(|(k, v)| {
            if k.doc_id == doc_id {
                self.total_bytes = self.total_bytes.saturating_sub(v.len());
                false
            } else {
                true
            }
        });
    }

    fn evict_page(&mut self, doc_id: &str, page_index: usize, old_rev: u64, new_rev: u64) {
        self.entries.retain_mut(|(k, v)| {
            if k.doc_id == doc_id && k.page_index == page_index {
                self.total_bytes = self.total_bytes.saturating_sub(v.len());
                false
            } else {
                if k.doc_id == doc_id && k.revision == old_rev {
                    k.revision = new_rev;
                }
                true
            }
        });
    }
}

#[derive(Debug, Clone)]
pub struct DetachedSessionSnapshot {
    pub file_path: Option<String>,
    pub file_name: String,
    pub dirty: bool,
    pub bytes: Vec<u8>,
    pub password: Option<String>,
}

struct UndoEntry {
    bytes: Arc<Vec<u8>>,
    password: Option<String>,
    is_encrypted: bool,
}

struct DocSession {
    doc_id: String,
    file_path: Option<String>,
    file_name: String,
    bytes: Arc<Vec<u8>>,
    password: Option<String>,
    is_encrypted: bool,
    /// Cached raw `/Encrypt /P` value computed once on open / password change / undo / redo
    /// outside `PDFIUM_LOCK` so everyday edits never re-read the original bytes.
    orig_encrypt_p: Option<i32>,
    /// Cached once on open / sign / undo / redo / full-rewrite so everyday edits never re-parse
    /// the document via `lopdf` just to check whether incremental save is needed.
    has_signatures: bool,
    cached_pages: Vec<PageDimensionInfo>,
    dirty: bool,
    revision: u64,
    undo_stack: VecDeque<UndoEntry>,
    redo_stack: VecDeque<UndoEntry>,
    /// Per-document lock serializing all `save_doc` / `save_doc_variant` writes for this doc
    /// without blocking other open documents or in-memory edits.
    save_lock: Arc<Mutex<()>>,
    /// Monotonic counter assigned before acquiring `save_lock` so the last-invoked save call's
    /// target path always wins even if OS mutex wakeup order is non-FIFO.
    save_order_counter: u64,
    last_path_order: u64,
}

impl DocSession {
    fn push_undo(
        &mut self,
        prev_bytes: Arc<Vec<u8>>,
        prev_password: Option<String>,
        prev_encrypted: bool,
    ) {
        self.redo_stack.clear();
        self.undo_stack.push_back(UndoEntry {
            bytes: prev_bytes,
            password: prev_password,
            is_encrypted: prev_encrypted,
        });
        while self.undo_stack.len() > 1 {
            let total_bytes: usize = self.undo_stack.iter().map(|e| e.bytes.len()).sum();
            if self.undo_stack.len() > MAX_UNDO_STEPS || total_bytes > MAX_UNDO_BYTES {
                self.undo_stack.pop_front();
            } else {
                break;
            }
        }
    }
}

/// Output buffers grow by doubling, so up to half of one can be unused. Open documents and their undo
/// history keep their bytes for a long time: give the unused part back first.
fn shared(mut bytes: Vec<u8>) -> Arc<Vec<u8>> {
    bytes.shrink_to_fit();
    Arc::new(bytes)
}

pub struct DocumentManager {
    sessions: Mutex<HashMap<String, DocSession>>,
    thumb_cache: Mutex<ThumbLruCache>,
    ocr_page_cache: Mutex<OcrLruCache>,
    /// Serializes on-demand image-text OCR so at most one page is recognized at a time while
    /// keeping `sessions` and `PDFIUM_LOCK` completely free during recognition.
    ocr_run_lock: Mutex<()>,
    photo_decode_cache: Mutex<photo_scan::PhotoDecodeCache>,
    photo_preview_cancels: Mutex<HashMap<String, (u64, Arc<AtomicBool>)>>,
    photo_preview_seq: std::sync::atomic::AtomicU64,
}

impl Default for DocumentManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DocumentManager {
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            thumb_cache: Mutex::new(ThumbLruCache::default()),
            ocr_page_cache: Mutex::new(OcrLruCache::default()),
            ocr_run_lock: Mutex::new(()),
            photo_decode_cache: Mutex::new(photo_scan::PhotoDecodeCache::default()),
            photo_preview_cancels: Mutex::new(HashMap::new()),
            photo_preview_seq: std::sync::atomic::AtomicU64::new(1),
        }
    }

    #[cfg(test)]
    pub(crate) fn photo_cache_stats(&self) -> (usize, usize) {
        self.photo_decode_cache.lock().unwrap().stats()
    }

    #[cfg(test)]
    pub(crate) fn photo_observer_stats(&self) -> (usize, usize, usize) {
        self.photo_decode_cache.lock().unwrap().observer_stats()
    }

    #[cfg(test)]
    pub(crate) fn thumb_cache_stats(&self) -> (usize, usize) {
        let g = self.thumb_cache.lock().unwrap();
        (g.entries.len(), g.total_bytes)
    }

    #[cfg(test)]
    pub(crate) fn ocr_cache_stats(&self) -> (usize, usize) {
        let g = self.ocr_page_cache.lock().unwrap();
        (g.entries.len(), g.total_bytes)
    }

    #[cfg(test)]
    pub(crate) fn push_corrupt_undo_for_test(
        &self,
        doc_id: &str,
        bytes: Vec<u8>,
        password: Option<String>,
    ) {
        let mut guard = self.sessions.lock().unwrap();
        if let Some(s) = guard.get_mut(doc_id) {
            s.undo_stack.push_back(UndoEntry {
                bytes: Arc::new(bytes),
                password,
                is_encrypted: false,
            });
        }
    }

    fn invalidate_doc_caches(&self, doc_id: &str) {
        evict_cached_doc(doc_id);
        self.thumb_cache.lock().unwrap().evict_doc(doc_id);
        self.ocr_page_cache.lock().unwrap().evict_doc(doc_id);
    }

    fn invalidate_page_caches(
        &self,
        doc_id: &str,
        page_index: usize,
        old_rev: u64,
        new_rev: u64,
    ) {
        evict_cached_doc(doc_id);
        self.thumb_cache
            .lock()
            .unwrap()
            .evict_page(doc_id, page_index, old_rev, new_rev);
        self.ocr_page_cache
            .lock()
            .unwrap()
            .evict_page(doc_id, page_index, old_rev, new_rev);
    }

    fn inspect_doc(
        bytes: &Arc<Vec<u8>>,
        password: Option<&str>,
    ) -> PdfResult<(Vec<PageDimensionInfo>, bool, bool, Option<i32>)> {
        let (pages, is_encrypted, has_signatures) = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(bytes), password)?;
            let is_encrypted = doc.is_encrypted();
            let has_signatures = signing::pdf_has_signatures_with_doc(&doc, bytes, password);
            let count = doc.page_count();
            let mut pages = Vec::with_capacity(count);
            for i in 0..count {
                let p = OwnedPage::load(api, doc.doc, i)?;
                let geom = p.geometry();
                let (w, h) = geom.display_size();
                pages.push(PageDimensionInfo {
                    index: i,
                    width_pt: w,
                    height_pt: h,
                    rotation: geom.rotation,
                });
            }
            Ok((pages, is_encrypted, has_signatures))
        })?;
        // Compute `/Encrypt /P` once OUTSIDE `PDFIUM_LOCK` using O(1) trailing xref lookup.
        let orig_encrypt_p = if is_encrypted {
            security::extract_raw_encrypt_p(bytes)
        } else {
            None
        };
        Ok((pages, is_encrypted, has_signatures, orig_encrypt_p))
    }

    fn compute_pages(bytes: &Arc<Vec<u8>>, password: Option<&str>) -> PdfResult<Vec<PageDimensionInfo>> {
        with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(bytes), password)?;
            let count = doc.page_count();
            let mut pages = Vec::with_capacity(count);
            for i in 0..count {
                let p = OwnedPage::load(api, doc.doc, i)?;
                let geom = p.geometry();
                let (w, h) = geom.display_size();
                pages.push(PageDimensionInfo {
                    index: i,
                    width_pt: w,
                    height_pt: h,
                    rotation: geom.rotation,
                });
            }
            Ok(pages)
        })
    }

    fn build_info_cached(session: &DocSession) -> DocInfo {
        DocInfo {
            doc_id: session.doc_id.clone(),
            file_path: session.file_path.clone(),
            file_name: session.file_name.clone(),
            page_count: session.cached_pages.len(),
            pages: session.cached_pages.clone(),
            dirty: session.dirty,
            can_undo: !session.undo_stack.is_empty(),
            can_redo: !session.redo_stack.is_empty(),
            revision: session.revision,
            is_encrypted: session.is_encrypted,
        }
    }

    pub fn open_pdf(&self, path: &str, password: Option<String>) -> PdfResult<DocInfo> {
        let bytes = Arc::new(std::fs::read(path)?);
        let (cached_pages, is_encrypted, has_signatures, orig_encrypt_p) =
            Self::inspect_doc(&bytes, password.as_deref())?;
        let effective_password = if is_encrypted { password } else { None };
        let doc_id = Uuid::new_v4().to_string();
        let file_name = PathBuf::from(path)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "Document.pdf".to_string());
        let session = DocSession {
            doc_id: doc_id.clone(),
            file_path: Some(path.to_string()),
            file_name,
            bytes,
            password: effective_password,
            is_encrypted,
            orig_encrypt_p,
            has_signatures,
            cached_pages,
            dirty: false,
            revision: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            save_lock: Arc::new(Mutex::new(())),
            save_order_counter: 0,
            last_path_order: 0,
        };
        let info = Self::build_info_cached(&session);
        self.sessions.lock().unwrap().insert(doc_id, session);
        Ok(info)
    }

    pub fn open_bytes(&self, file_name: &str, bytes: Vec<u8>) -> PdfResult<DocInfo> {
        let bytes = shared(bytes);
        let (cached_pages, is_encrypted, has_signatures, orig_encrypt_p) =
            Self::inspect_doc(&bytes, None)?;
        let doc_id = Uuid::new_v4().to_string();
        let session = DocSession {
            doc_id: doc_id.clone(),
            file_path: None,
            file_name: file_name.to_string(),
            bytes,
            password: None,
            is_encrypted,
            orig_encrypt_p,
            has_signatures,
            cached_pages,
            dirty: false,
            revision: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            save_lock: Arc::new(Mutex::new(())),
            save_order_counter: 0,
            last_path_order: 0,
        };
        let info = Self::build_info_cached(&session);
        self.sessions.lock().unwrap().insert(doc_id, session);
        Ok(info)
    }

    pub fn export_session_snapshot(&self, doc_id: &str) -> PdfResult<DetachedSessionSnapshot> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok(DetachedSessionSnapshot {
            file_path: s.file_path.clone(),
            file_name: s.file_name.clone(),
            dirty: s.dirty,
            bytes: (*s.bytes).clone(),
            password: s.password.clone(),
        })
    }

    pub fn get_doc_password(&self, doc_id: &str) -> Option<String> {
        let guard = self.sessions.lock().unwrap();
        guard.get(doc_id).and_then(|s| s.password.clone())
    }

    pub fn open_detached_bytes(
        &self,
        bytes: Vec<u8>,
        file_name: String,
        original_path: Option<String>,
        dirty: bool,
        password: Option<String>,
    ) -> PdfResult<DocInfo> {
        let bytes = shared(bytes);
        let (cached_pages, is_encrypted, has_signatures, orig_encrypt_p) =
            Self::inspect_doc(&bytes, password.as_deref())?;
        let effective_password = if is_encrypted { password } else { None };
        let doc_id = Uuid::new_v4().to_string();
        let session = DocSession {
            doc_id: doc_id.clone(),
            file_path: original_path,
            file_name,
            bytes,
            password: effective_password,
            is_encrypted,
            orig_encrypt_p,
            has_signatures,
            cached_pages,
            dirty,
            revision: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
            save_lock: Arc::new(Mutex::new(())),
            save_order_counter: 0,
            last_path_order: 0,
        };
        let info = Self::build_info_cached(&session);
        self.sessions.lock().unwrap().insert(doc_id, session);
        Ok(info)
    }

    pub fn create_blank_pdf(&self, width_pt: f32, height_pt: f32) -> PdfResult<DocInfo> {
        let bytes = with_pdfium(|api| {
            let doc = OwnedDoc::new_empty(api)?;
            let p = unsafe {
                (api.fpdf_page_new)(doc.doc, 0, width_pt.max(72.0) as f64, height_pt.max(72.0) as f64)
            };
            if !p.is_null() {
                unsafe { (api.fpdf_close_page)(p) };
            }
            doc.save_to_bytes()
        })?;
        self.open_bytes("Untitled.pdf", bytes)
    }

    pub fn close_doc(&self, doc_id: &str) {
        self.sessions.lock().unwrap().remove(doc_id);
        pdfium_ffi::close_cached_doc(doc_id);
        self.thumb_cache.lock().unwrap().evict_doc(doc_id);
        self.ocr_page_cache.lock().unwrap().evict_doc(doc_id);
    }

    pub fn open_summary(&self) -> (usize, bool) {
        let guard = self.sessions.lock().unwrap();
        let count = guard.len();
        let any_dirty = guard.values().any(|s| s.dirty);
        (count, any_dirty)
    }

    pub fn open_doc_ids(&self) -> (std::collections::BTreeSet<String>, bool) {
        let guard = self.sessions.lock().unwrap();
        let ids = guard.keys().cloned().collect();
        let any_dirty = guard.values().any(|s| s.dirty);
        (ids, any_dirty)
    }

    pub fn get_doc_info(&self, doc_id: &str) -> PdfResult<DocInfo> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok(Self::build_info_cached(s))
    }

    pub fn save_doc(&self, doc_id: &str, target_path: Option<&str>) -> PdfResult<DocInfo> {
        self.save_doc_with(doc_id, target_path, |path, bytes| {
            atomic_write_file(path, bytes).map_err(PdfError::Io)
        })
    }

    pub(crate) fn save_doc_with<F>(
        &self,
        doc_id: &str,
        target_path: Option<&str>,
        write_fn: F,
    ) -> PdfResult<DocInfo>
    where
        F: FnOnce(&str, &[u8]) -> PdfResult<()>,
    {
        // 1. Obtain the per-document save lock & assign monotonic call order BEFORE waiting so
        //    concurrent saves for the SAME document run strictly one after another (without
        //    blocking other tabs or in-memory edits) and the last-invoked save's path wins.
        let (save_lock, call_order) = {
            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            s.save_order_counter += 1;
            (Arc::clone(&s.save_lock), s.save_order_counter)
        };
        let _save_guard = save_lock.lock().unwrap_or_else(|e| e.into_inner());

        // 2. Snapshot the LATEST bytes, path, revision, and fallback info AFTER acquiring
        //    `save_lock`, then release `sessions.lock()` before disk I/O.
        let (bytes, path, snap_rev, fallback_info) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            let path = target_path
                .map(|p| p.to_string())
                .or_else(|| s.file_path.clone())
                .ok_or_else(|| PdfError::Other("No target file path specified".into()))?;
            let mut info = Self::build_info_cached(s);
            info.file_path = Some(path.clone());
            info.file_name = PathBuf::from(&path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| info.file_name.clone());
            info.dirty = false;
            (Arc::clone(&s.bytes), path, s.revision, info)
        };

        write_fn(&path, bytes.as_slice())?;

        // 3. Commit path (only if no newer save call already took precedence) and clear `dirty`
        //    only if the document was not modified while the disk write was in flight. If the tab
        //    was closed while I/O was in flight, the file is already safely written -> return Ok.
        let mut guard = self.sessions.lock().unwrap();
        if let Some(s) = guard.get_mut(doc_id) {
            if call_order >= s.last_path_order {
                s.last_path_order = call_order;
                s.file_path = Some(path.clone());
                s.file_name = PathBuf::from(&path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| s.file_name.clone());
            }
            if s.revision == snap_rev {
                s.dirty = false;
            }
            Ok(Self::build_info_cached(s))
        } else {
            Ok(fallback_info)
        }
    }

    fn mutate_in_place<F>(&self, doc_id: &str, op: F) -> PdfResult<DocInfo>
    where
        F: FnOnce(&pdfium_ffi::PdfiumApi, &OwnedDoc) -> PdfResult<()>,
    {
        self.mutate_in_place_ex(doc_id, false, op)
    }

    fn mutate_in_place_ex<F>(&self, doc_id: &str, refresh_pages: bool, op: F) -> PdfResult<DocInfo>
    where
        F: FnOnce(&pdfium_ffi::PdfiumApi, &OwnedDoc) -> PdfResult<()>,
    {
        let (bytes, password, has_signatures, orig_encrypt_p) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                s.bytes.clone(),
                s.password.clone(),
                s.has_signatures,
                s.orig_encrypt_p,
            )
        };

        // PDFium-first path: open directly with the original password and save via PDFium
        // (preserving encryption, permissions, and incremental signatures natively), then
        // verify protection on the output. Uses cached `has_signatures` & `orig_encrypt_p` so
        // everyday edits never parse the full PDF or hold `PDFIUM_LOCK` for `/P` checks.
        let (new_bytes_arc, orig_enc) = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), password.as_deref())?;
            let orig_enc = doc.is_encrypted();
            let orig_needs_pw = orig_enc
                && password.is_some()
                && OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), None).is_err();
            op(api, &doc)?;
            let saved = if has_signatures || doc.has_signatures() {
                doc.save_to_bytes_incremental()?
            } else {
                doc.save_to_bytes_full()?
            };
            let saved_arc = shared(saved);
            security::verify_pdfium_saved_protection(
                api,
                orig_enc,
                orig_needs_pw,
                Arc::clone(&saved_arc),
                password.as_deref(),
            )?;
            Ok((saved_arc, orig_enc))
        })?;
        security::verify_saved_encrypt_p(orig_enc, orig_encrypt_p, &new_bytes_arc)?;
        let updated_pages = if refresh_pages {
            Some(Self::compute_pages(&new_bytes_arc, password.as_deref())?)
        } else {
            None
        };

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, new_bytes_arc);
        let old_pw = s.password.clone();
        let old_enc = s.is_encrypted;
        s.push_undo(old, old_pw, old_enc);
        if let Some(pages) = updated_pages {
            s.cached_pages = pages;
        }
        s.dirty = true;
        s.revision += 1;
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        self.get_doc_info(doc_id)
    }

    fn mutate_page_in_place<F>(&self, doc_id: &str, page_index: usize, op: F) -> PdfResult<DocInfo>
    where
        F: FnOnce(&pdfium_ffi::PdfiumApi, &OwnedDoc) -> PdfResult<()>,
    {
        self.mutate_page_in_place_result(doc_id, page_index, op)
            .map(|(info, ())| info)
    }

    fn mutate_page_in_place_result<F, R>(
        &self,
        doc_id: &str,
        page_index: usize,
        op: F,
    ) -> PdfResult<(DocInfo, R)>
    where
        F: FnOnce(&pdfium_ffi::PdfiumApi, &OwnedDoc) -> PdfResult<R>,
    {
        let (bytes, password, has_signatures, orig_encrypt_p) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                s.bytes.clone(),
                s.password.clone(),
                s.has_signatures,
                s.orig_encrypt_p,
            )
        };

        let (mut saved, orig_enc, orig_needs_pw, incremental, lost_spacing, result) = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), password.as_deref())?;
            let orig_enc = doc.is_encrypted();
            let orig_needs_pw = orig_enc
                && password.is_some()
                && OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), None).is_err();
            let extents = text_spacing::text_extents(api, &doc, page_index);
            let result = op(api, &doc)?;
            let incremental = has_signatures || doc.has_signatures();
            let saved = if incremental {
                doc.save_to_bytes_incremental()?
            } else {
                doc.save_to_bytes_full()?
            };
            let lost = text_spacing::spacing_was_lost(&extents, &text_spacing::text_extents(api, &doc, page_index));
            Ok((saved, orig_enc, orig_needs_pw, incremental, lost, result))
        })?;
        if lost_spacing {
            let restored = if !orig_enc {
                text_spacing::restore_text_spacing(&bytes, &saved, page_index)
            } else if !incremental {
                text_spacing::restore_in_protected(&bytes, &saved, page_index, password.as_deref())
            } else {
                None
            };
            saved = restored.unwrap_or(saved);
        }
        let new_bytes_arc = shared(saved);
        with_pdfium(|api| {
            security::verify_pdfium_saved_protection(
                api,
                orig_enc,
                orig_needs_pw,
                Arc::clone(&new_bytes_arc),
                password.as_deref(),
            )
        })?;
        security::verify_saved_encrypt_p(orig_enc, orig_encrypt_p, &new_bytes_arc)?;

        let (old_rev, new_rev) = {
            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            let old = std::mem::replace(&mut s.bytes, new_bytes_arc);
            let old_pw = s.password.clone();
            let old_enc = s.is_encrypted;
            s.push_undo(old, old_pw, old_enc);
            s.dirty = true;
            let old_rev = s.revision;
            s.revision += 1;
            (old_rev, s.revision)
        };
        self.invalidate_page_caches(doc_id, page_index, old_rev, new_rev);
        let info = self.get_doc_info(doc_id)?;
        Ok((info, result))
    }

    fn replace_doc_bytes<F>(&self, doc_id: &str, op: F) -> PdfResult<DocInfo>
    where
        F: FnOnce(&pdfium_ffi::PdfiumApi, &OwnedDoc) -> PdfResult<Vec<u8>>,
    {
        let (bytes, password, is_encrypted, orig_encrypt_p) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                s.bytes.clone(),
                s.password.clone(),
                s.is_encrypted,
                s.orig_encrypt_p,
            )
        };

        // Derived-document operations (organize/resize/split_page_grid) construct a brand-new
        // PDF via `OwnedDoc::new_empty`, so extract protection metadata up-front (failing early
        // on unsupported schemes like `/EFF`), open the source directly in PDFium with the
        // password (never decrypting via lopdf), and re-apply original protection to the output.
        let prot = if is_encrypted {
            security::extract_protection(&bytes, password.as_deref())?
        } else {
            None
        };

        let (new_plain, orig_needs_pw) = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), password.as_deref())?;
            let orig_needs_pw = is_encrypted
                && password.is_some()
                && OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), None).is_err();
            let out = op(api, &doc)?;
            Ok((out, orig_needs_pw))
        })?;
        let new_bytes_arc = shared(security::maybe_reapply_protection(new_plain, prot.as_ref())?);
        if is_encrypted {
            with_pdfium(|api| {
                security::verify_pdfium_saved_protection(
                    api,
                    true,
                    orig_needs_pw,
                    Arc::clone(&new_bytes_arc),
                    password.as_deref(),
                )
            })?;
            security::verify_saved_encrypt_p(true, orig_encrypt_p, &new_bytes_arc)?;
        }
        let (updated_pages, _, new_signed, new_encrypt_p) =
            Self::inspect_doc(&new_bytes_arc, password.as_deref())?;

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, new_bytes_arc);
        let old_pw = s.password.clone();
        let old_enc = s.is_encrypted;
        s.has_signatures = new_signed;
        s.orig_encrypt_p = new_encrypt_p;
        s.push_undo(old, old_pw, old_enc);
        s.cached_pages = updated_pages;
        s.dirty = true;
        s.revision += 1;
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        self.get_doc_info(doc_id)
    }

    pub fn undo(&self, doc_id: &str) -> PdfResult<DocInfo> {
        for _ in 0..8 {
            let (snap_rev, target_bytes, target_pw) = {
                let guard = self.sessions.lock().unwrap();
                let s = guard
                    .get(doc_id)
                    .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
                let Some(prev) = s.undo_stack.back() else {
                    return Ok(Self::build_info_cached(s));
                };
                (s.revision, Arc::clone(&prev.bytes), prev.password.clone())
            };

            // Run PDFium inspection completely outside `self.sessions.lock()`.
            let (next_pages, _, next_signed, next_encrypt_p) =
                Self::inspect_doc(&target_bytes, target_pw.as_deref())?;

            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            if s.revision != snap_rev {
                continue;
            }
            let Some(prev) = s.undo_stack.pop_back() else {
                return Ok(Self::build_info_cached(s));
            };
            let cur_bytes = std::mem::replace(&mut s.bytes, prev.bytes);
            let cur_pw = std::mem::replace(&mut s.password, prev.password);
            let cur_enc = std::mem::replace(&mut s.is_encrypted, prev.is_encrypted);
            s.has_signatures = next_signed;
            s.orig_encrypt_p = next_encrypt_p;
            s.redo_stack.push_back(UndoEntry {
                bytes: cur_bytes,
                password: cur_pw,
                is_encrypted: cur_enc,
            });
            s.cached_pages = next_pages;
            s.dirty = true;
            s.revision += 1;
            let info = Self::build_info_cached(s);
            drop(guard);
            self.invalidate_doc_caches(doc_id);
            return Ok(info);
        }
        Err(PdfError::Other(
            "Document changed concurrently during undo; please retry".into(),
        ))
    }

    pub fn redo(&self, doc_id: &str) -> PdfResult<DocInfo> {
        for _ in 0..8 {
            let (snap_rev, target_bytes, target_pw) = {
                let guard = self.sessions.lock().unwrap();
                let s = guard
                    .get(doc_id)
                    .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
                let Some(next) = s.redo_stack.back() else {
                    return Ok(Self::build_info_cached(s));
                };
                (s.revision, Arc::clone(&next.bytes), next.password.clone())
            };

            // Run PDFium inspection completely outside `self.sessions.lock()`.
            let (next_pages, _, next_signed, next_encrypt_p) =
                Self::inspect_doc(&target_bytes, target_pw.as_deref())?;

            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            if s.revision != snap_rev {
                continue;
            }
            let Some(next) = s.redo_stack.pop_back() else {
                return Ok(Self::build_info_cached(s));
            };
            let cur_bytes = std::mem::replace(&mut s.bytes, next.bytes);
            let cur_pw = std::mem::replace(&mut s.password, next.password);
            let cur_enc = std::mem::replace(&mut s.is_encrypted, next.is_encrypted);
            s.has_signatures = next_signed;
            s.orig_encrypt_p = next_encrypt_p;
            s.undo_stack.push_back(UndoEntry {
                bytes: cur_bytes,
                password: cur_pw,
                is_encrypted: cur_enc,
            });
            s.cached_pages = next_pages;
            s.dirty = true;
            s.revision += 1;
            let info = Self::build_info_cached(s);
            drop(guard);
            self.invalidate_doc_caches(doc_id);
            return Ok(info);
        }
        Err(PdfError::Other(
            "Document changed concurrently during redo; please retry".into(),
        ))
    }

    pub fn list_system_fonts(&self) -> Vec<FontFamilyInfo> {
        fonts::list_available_fonts()
    }

    fn read_revision(&self, doc_id: &str) -> PdfResult<u64> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok(s.revision)
    }

    fn read_snapshot_arc_with_rev(
        &self,
        doc_id: &str,
    ) -> PdfResult<(u64, Arc<Vec<u8>>, Option<String>)> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok((s.revision, Arc::clone(&s.bytes), s.password.clone()))
    }

    fn read_snapshot_arc(&self, doc_id: &str) -> PdfResult<(Arc<Vec<u8>>, Option<String>)> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok((Arc::clone(&s.bytes), s.password.clone()))
    }

    fn read_snapshot_with_enc(
        &self,
        doc_id: &str,
    ) -> PdfResult<(Arc<Vec<u8>>, Option<String>, bool)> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok((Arc::clone(&s.bytes), s.password.clone(), s.is_encrypted))
    }

    pub fn render_page_bmp(&self, doc_id: &str, page_index: usize, scale: f32) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::render_page_bmp(api, doc, page_index, scale, 16384),
        )
    }

    pub fn render_page_masked_bmp(
        &self,
        doc_id: &str,
        page_index: usize,
        scale: f32,
        hidden_obj_indices: &[usize],
    ) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| {
                render::render_page_masked_bmp(api, doc, page_index, scale, 16384, hidden_obj_indices)
            },
        )
    }

    pub fn render_page_png(&self, doc_id: &str, page_index: usize, scale: f32) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        let (w, h, bgra) = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::render_page_bgra(api, doc, page_index, scale, 16384),
        )?;
        render::encode_bgra_to_rgb_png(w, h, &bgra)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_page_tile_bmp(
        &self,
        doc_id: &str,
        page_index: usize,
        virtual_w: u32,
        virtual_h: u32,
        tile_x: u32,
        tile_y: u32,
        tile_w: u32,
        tile_h: u32,
    ) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| {
                render::render_page_tile_bmp(
                    api, doc, page_index, virtual_w, virtual_h, tile_x, tile_y, tile_w, tile_h,
                )
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_page_tile_png(
        &self,
        doc_id: &str,
        page_index: usize,
        virtual_w: u32,
        virtual_h: u32,
        tile_x: u32,
        tile_y: u32,
        tile_w: u32,
        tile_h: u32,
    ) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        let (w, h, bgra) = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| {
                render::render_page_tile_bgra(
                    api, doc, page_index, virtual_w, virtual_h, tile_x, tile_y, tile_w, tile_h,
                )
            },
        )?;
        render::encode_bgra_to_rgb_png(w, h, &bgra)
    }

    pub fn render_thumbnail_jpeg(
        &self,
        doc_id: &str,
        page_index: usize,
        max_width: u32,
    ) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::render_thumbnail_jpeg(api, doc, page_index, max_width),
        )
    }

    pub fn render_thumbnail_png(
        &self,
        doc_id: &str,
        page_index: usize,
        max_width: u32,
    ) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        let key = ThumbCacheKey {
            doc_id: doc_id.to_string(),
            revision: rev,
            page_index,
            max_width,
        };
        if let Some(hit) = self.thumb_cache.lock().unwrap().get(&key) {
            return Ok(hit);
        }
        let (w, h, bgra) = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::render_thumbnail_bgra(api, doc, page_index, max_width),
        )?;
        let png = render::encode_bgra_to_rgb_png(w, h, &bgra)?;
        self.thumb_cache.lock().unwrap().insert(key, png.clone());
        Ok(png)
    }

    pub fn extract_page_text(&self, doc_id: &str, page_index: usize) -> PdfResult<String> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::extract_page_text(api, doc, page_index),
        )
    }

    pub fn search_documents_smart(
        &self,
        doc_ids: &[String],
        query: &str,
        enable_ocr: bool,
    ) -> PdfResult<SmartSearchResponse> {
        let trimmed = query.trim();
        let folded_q = search::fold_query(trimmed);
        if folded_q.is_empty() || doc_ids.is_empty() {
            return Ok(SmartSearchResponse {
                query: trimmed.to_string(),
                docs: Vec::new(),
                total_matches: 0,
                total_ocr_pages: 0,
                suggestions: Vec::new(),
            });
        }

        const MAX_NEW_OCR_PAGES_PER_SEARCH: usize = 40;
        let q_word_count = folded_q
            .iter()
            .collect::<String>()
            .split_whitespace()
            .count()
            .clamp(1, 4);

        let mut vocab: HashMap<String, (String, usize)> = HashMap::new();
        let mut doc_results: Vec<DocSearchResult> = Vec::with_capacity(doc_ids.len());
        let mut total_matches: usize = 0;
        let mut total_ocr_pages: usize = 0;
        let mut new_ocr_budget = MAX_NEW_OCR_PAGES_PER_SEARCH;

        let per_doc_cap = if doc_ids.len() > 1 {
            (SEARCH_MAX_MATCHES / doc_ids.len()).clamp(500, 1000)
        } else {
            SEARCH_MAX_MATCHES
        };

        for doc_id in doc_ids {
            let meta = {
                let guard = self.sessions.lock().unwrap();
                guard
                    .get(doc_id)
                    .map(|s| (s.revision, s.cached_pages.len(), s.file_name.clone()))
            };
            let Some((rev, page_count, file_name)) = meta else {
                continue;
            };

            let mut doc_matches: Vec<SearchMatch> = Vec::new();
            let mut doc_ocr_pages: usize = 0;
            let mut start = 0usize;

            while start < page_count
                && doc_matches.len() < per_doc_cap
                && total_matches + doc_matches.len() < SEARCH_MAX_MATCHES
            {
                let end = (start + SEARCH_CHUNK_PAGES).min(page_count);
                let remaining = (per_doc_cap.saturating_sub(doc_matches.len()))
                    .min(SEARCH_MAX_MATCHES.saturating_sub(total_matches + doc_matches.len()));
                if remaining == 0 {
                    break;
                }

                enum PageOcrPayload {
                    NotNeeded,
                    Cached(Vec<ocr::OcrWordBox>),
                    PendingBgra { w: u32, h: u32, bgra: Vec<u8> },
                }

                let chunk_data = with_cached_doc(
                    doc_id,
                    rev,
                    || self.read_snapshot_arc(doc_id),
                    |api, doc| {
                        let mut pages_out: Vec<(usize, String, Vec<NormRect>, PageOcrPayload)> =
                            Vec::with_capacity(end - start);
                        let max_dim = ocr::search_ocr_max_dim();
                        let scale_150dpi = 150.0f32 / 72.0f32;
                        for p_idx in start..end {
                            let tm = render::get_page_text_map(api, doc, p_idx)?;
                            let native_rects: Vec<NormRect> = tm
                                .rects
                                .iter()
                                .map(|r| NormRect {
                                    x: r[0],
                                    y: r[1],
                                    w: r[2],
                                    h: r[3],
                                })
                                .collect();
                            let needs_ocr =
                                enable_ocr && search::page_needs_ocr(api, doc, p_idx, &tm.text);
                            let payload = if needs_ocr {
                                let cached_hit = {
                                    self.ocr_page_cache
                                        .lock()
                                        .unwrap()
                                        .get_search_words(doc_id, rev, p_idx)
                                };
                                if let Some(words) = cached_hit {
                                    PageOcrPayload::Cached(words)
                                } else if new_ocr_budget > 0 {
                                    new_ocr_budget -= 1;
                                    match render::render_page_bgra(
                                        api,
                                        doc,
                                        p_idx,
                                        scale_150dpi,
                                        max_dim,
                                    ) {
                                        Ok((w, h, bgra)) => {
                                            PageOcrPayload::PendingBgra { w, h, bgra }
                                        }
                                        Err(_) => PageOcrPayload::NotNeeded,
                                    }
                                } else {
                                    PageOcrPayload::NotNeeded
                                }
                            } else {
                                PageOcrPayload::NotNeeded
                            };
                            pages_out.push((p_idx, tm.text, native_rects, payload));
                        }
                        Ok(pages_out)
                    },
                )?;

                for (p_idx, native_text, native_rects, ocr_payload) in chunk_data {
                    let ocr_words = match ocr_payload {
                        PageOcrPayload::NotNeeded => None,
                        PageOcrPayload::Cached(words) => Some(words),
                        PageOcrPayload::PendingBgra { w, h, bgra } => {
                            match ocr::recognize_bgra_words(&bgra, w, h, None) {
                                Ok(words) => {
                                    self.ocr_page_cache.lock().unwrap().insert_search_words(
                                        doc_id.clone(),
                                        rev,
                                        p_idx,
                                        words.clone(),
                                    );
                                    doc_ocr_pages += 1;
                                    Some(words)
                                }
                                Err(_) => None,
                            }
                        }
                    };
                    let doc_cap_limit = per_doc_cap.min(SEARCH_MAX_MATCHES.saturating_sub(total_matches));
                    if let Some(words) = ocr_words {
                        let (ocr_text, ocr_rects) = search::ocr_words_to_text_and_rects(&words);
                        search::search_page_text_and_collect_vocab(
                            p_idx,
                            &ocr_text,
                            &ocr_rects,
                            true,
                            &folded_q,
                            q_word_count,
                            &mut vocab,
                            &mut doc_matches,
                            doc_cap_limit,
                        );
                    } else {
                        search::search_page_text_and_collect_vocab(
                            p_idx,
                            &native_text,
                            &native_rects,
                            false,
                            &folded_q,
                            q_word_count,
                            &mut vocab,
                            &mut doc_matches,
                            doc_cap_limit,
                        );
                    }
                }
                start = end;
            }

            total_matches += doc_matches.len();
            total_ocr_pages += doc_ocr_pages;
            doc_results.push(DocSearchResult {
                doc_id: doc_id.clone(),
                file_name,
                matches: doc_matches,
                ocr_pages_scanned: doc_ocr_pages,
            });
        }

        let suggestions = search::build_fuzzy_suggestions(&folded_q, &vocab, 6);

        Ok(SmartSearchResponse {
            query: trimmed.to_string(),
            docs: doc_results,
            total_matches,
            total_ocr_pages,
            suggestions,
        })
    }

    pub fn search_doc(&self, doc_id: &str, query: &str) -> PdfResult<Vec<SearchMatch>> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        // Validate doc exists so DocNotFound error semantics remain intact
        let _ = self.read_revision(doc_id)?;
        let resp = self.search_documents_smart(&[doc_id.to_string()], query, true)?;
        Ok(resp
            .docs
            .into_iter()
            .next()
            .map(|d| d.matches)
            .unwrap_or_default())
    }

    pub fn get_bookmarks(&self, doc_id: &str) -> PdfResult<Vec<BookmarkNode>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| Ok(render::extract_bookmarks(api, doc)),
        )
    }

    pub fn list_page_objects(&self, doc_id: &str, page_index: usize) -> PdfResult<Vec<PageObjectInfo>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| objects::list_page_objects(api, doc, page_index),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transform_object(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        dx_norm: f32,
        dy_norm: f32,
        scale_x: f32,
        scale_y: f32,
        rotate_deg: f32,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::transform_object(
                api, doc, page_index, obj_index, dx_norm, dy_norm, scale_x, scale_y, rotate_deg,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn transform_objects_batch(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_indices: &[usize],
        dx_norm: f32,
        dy_norm: f32,
        scale_x: f32,
        scale_y: f32,
        rotate_deg: f32,
        flip_h: bool,
        flip_v: bool,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::transform_objects_batch(
                api,
                doc,
                page_index,
                obj_indices,
                dx_norm,
                dy_norm,
                scale_x,
                scale_y,
                rotate_deg,
                flip_h,
                flip_v,
            )
        })
    }

    pub fn set_object_style(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        fill_rgba: Option<[u8; 4]>,
        stroke_rgba: Option<[u8; 4]>,
        stroke_width: Option<f32>,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::set_object_style(
                api, doc, page_index, obj_index, fill_rgba, stroke_rgba, stroke_width,
            )
        })
    }

    pub fn set_object_style_ext(
        &self,
        doc_id: &str,
        page_index: usize,
        req: &ObjectStyleExtReq,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::set_object_style_ext(api, doc, page_index, req)
        })
    }

    pub fn set_shape_text(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        spec: ShapeTextSpec,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::set_shape_text(api, doc, page_index, obj_index, spec)
        })
    }

    pub fn delete_object(&self, doc_id: &str, page_index: usize, obj_index: usize) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::delete_object(api, doc, page_index, obj_index)
        })
    }

    pub fn delete_objects_batch(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_indices: &[usize],
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::delete_objects_batch(api, doc, page_index, obj_indices)
        })
    }

    pub fn reorder_object_z(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        to_front: bool,
    ) -> PdfResult<DocInfo> {
        self.reorder_object_z_step(
            doc_id,
            page_index,
            obj_index,
            if to_front { "front" } else { "back" },
        )
    }

    pub fn reorder_object_z_step(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        mode: &str,
    ) -> PdfResult<DocInfo> {
        let (bytes, password, is_encrypted, is_signed, orig_encrypt_p) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                s.bytes.clone(),
                s.password.clone(),
                s.is_encrypted,
                s.has_signatures,
                s.orig_encrypt_p,
            )
        };

        let prep_bytes = if !is_encrypted && !is_signed {
            objects::coalesce_page_contents_for_zorder(&bytes, page_index)
                .map(Arc::new)
                .unwrap_or(bytes)
        } else {
            bytes
        };

        let (new_bytes_arc, orig_enc) = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&prep_bytes), password.as_deref())?;
            let orig_enc = doc.is_encrypted();
            let orig_needs_pw = orig_enc
                && password.is_some()
                && OwnedDoc::from_arc_bytes(api, Arc::clone(&prep_bytes), None).is_err();
            objects::reorder_object_z_step(api, &doc, page_index, obj_index, mode)?;
            let saved = if is_signed || doc.has_signatures() {
                doc.save_to_bytes_incremental()?
            } else {
                doc.save_to_bytes_full()?
            };
            let saved_arc = shared(saved);
            security::verify_pdfium_saved_protection(
                api,
                orig_enc,
                orig_needs_pw,
                Arc::clone(&saved_arc),
                password.as_deref(),
            )?;
            Ok((saved_arc, orig_enc))
        })?;
        security::verify_saved_encrypt_p(orig_enc, orig_encrypt_p, &new_bytes_arc)?;

        let (old_rev, new_rev) = {
            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            let old = std::mem::replace(&mut s.bytes, new_bytes_arc);
            let old_pw = s.password.clone();
            let old_enc = s.is_encrypted;
            s.push_undo(old, old_pw, old_enc);
            s.dirty = true;
            let old_rev = s.revision;
            s.revision += 1;
            (old_rev, s.revision)
        };
        self.invalidate_page_caches(doc_id, page_index, old_rev, new_rev);
        self.get_doc_info(doc_id)
    }

    pub fn align_objects(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_indices: &[usize],
        op: &str,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::align_objects(api, doc, page_index, obj_indices, op)
        })
    }

    pub fn duplicate_objects(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_indices: &[usize],
        offset_norm_x: f32,
        offset_norm_y: f32,
    ) -> PdfResult<(DocInfo, Vec<usize>)> {
        self.mutate_page_in_place_result(doc_id, page_index, |api, doc| {
            objects::duplicate_objects(api, doc, page_index, obj_indices, offset_norm_x, offset_norm_y)
        })
    }

    pub fn ungroup_form_object(
        &self,
        doc_id: &str,
        page_index: usize,
        form_obj_index: usize,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::ungroup_form_object(api, doc, page_index, form_obj_index).map(|_| ())
        })
    }

    pub fn insert_image_object(
        &self,
        doc_id: &str,
        page_index: usize,
        img_path: &str,
        norm_rect: NormRect,
    ) -> PdfResult<DocInfo> {
        let img_bytes = std::fs::read(img_path)?;
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::insert_image_object(api, doc, page_index, &img_bytes, norm_rect)
        })
    }

    pub fn replace_image_object(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        img_path: &str,
    ) -> PdfResult<DocInfo> {
        let img_bytes = std::fs::read(img_path)?;
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::replace_image_object(api, doc, page_index, obj_index, &img_bytes)
        })
    }

    pub fn insert_rect_object(
        &self,
        doc_id: &str,
        page_index: usize,
        norm_rect: NormRect,
        fill_rgba: [u8; 4],
        stroke_rgba: [u8; 4],
        stroke_width: f32,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::insert_rect_object(api, doc, page_index, norm_rect, fill_rgba, stroke_rgba, stroke_width)
        })
    }

    pub fn insert_shape_object(
        &self,
        doc_id: &str,
        page_index: usize,
        req: &InsertShapeReq,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            objects::insert_shape_object(api, doc, page_index, req)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn replace_text_object(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        new_text: &str,
        font_family: &str,
        bold: bool,
        italic: bool,
        font_size: f32,
        fill_rgba: [u8; 4],
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            text_edit::replace_text_object(
                api, doc, page_index, obj_index, new_text, font_family, bold, italic, font_size,
                fill_rgba,
            )
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_text_object(
        &self,
        doc_id: &str,
        page_index: usize,
        text: &str,
        norm_x: f32,
        norm_y: f32,
        font_family: &str,
        bold: bool,
        italic: bool,
        font_size: f32,
        fill_rgba: [u8; 4],
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            text_edit::add_text_object(
                api, doc, page_index, text, norm_x, norm_y, font_family, bold, italic, font_size,
                fill_rgba,
            )
        })
    }

    pub fn crop_pages(
        &self,
        doc_id: &str,
        pages: &[usize],
        crop_norm: NormRect,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place_ex(doc_id, true, |api, doc| {
            organize::crop_pages(api, doc, pages, crop_norm)
        })
    }

    pub fn rotate_pages(
        &self,
        doc_id: &str,
        pages: &[usize],
        delta_steps_90: i32,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place_ex(doc_id, true, |api, doc| {
            organize::rotate_pages(api, doc, pages, delta_steps_90)
        })
    }

    pub fn delete_pages(&self, doc_id: &str, pages: &[usize]) -> PdfResult<DocInfo> {
        self.mutate_in_place_ex(doc_id, true, |api, doc| {
            organize::delete_pages(api, doc, pages)
        })
    }

    pub fn insert_blank_page(
        &self,
        doc_id: &str,
        at: usize,
        like: usize,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place_ex(doc_id, true, |api, doc| {
            organize::insert_blank_page(api, doc, at, like)
        })
    }

    pub fn split_page_grid(
        &self,
        doc_id: &str,
        pages: &[usize],
        cols: u32,
        rows: u32,
    ) -> PdfResult<DocInfo> {
        self.replace_doc_bytes(doc_id, |api, doc| {
            organize::split_page_grid(api, doc, pages, cols, rows)
        })
    }

    pub fn resize_pages(
        &self,
        doc_id: &str,
        pages: &[usize],
        target_w_pt: f32,
        target_h_pt: f32,
        fit_mode: FitMode,
    ) -> PdfResult<DocInfo> {
        self.replace_doc_bytes(doc_id, |api, doc| {
            organize::resize_pages(api, doc, pages, target_w_pt, target_h_pt, fit_mode)
        })
    }

    pub fn organize_pages(&self, doc_id: &str, steps: &[OrganizeStep]) -> PdfResult<DocInfo> {
        self.replace_doc_bytes(doc_id, |api, doc| organize::organize_pages(api, doc, steps))
    }

    pub fn smart_auto_rotate(&self, doc_id: &str, apply: bool) -> PdfResult<(Vec<(usize, i32)>, Option<DocInfo>)> {
        let (bytes, pw) = self.read_snapshot_arc(doc_id)?;
        let recs = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            organize::detect_smart_auto_rotate(api, &doc)
        })?;
        if apply {
            let info = self.mutate_in_place_ex(doc_id, true, |api, doc| {
                for &(p_idx, delta) in &recs {
                    if delta != 0 {
                        organize::rotate_pages(api, doc, &[p_idx], delta)?;
                    }
                }
                Ok(())
            })?;
            Ok((recs, Some(info)))
        } else {
            Ok((recs, None))
        }
    }

    pub fn split_pdf_to_folder(
        &self,
        doc_id: &str,
        ranges: &[Vec<usize>],
        output_dir: &str,
        base_name: &str,
    ) -> PdfResult<Vec<String>> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let chunks = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::split_pdf_by_ranges(api, &doc, ranges)
        })?;
        let protected_chunks: Vec<Vec<u8>> = chunks
            .into_iter()
            .map(|data| security::maybe_reapply_protection(data, prot.as_ref()))
            .collect::<PdfResult<Vec<_>>>()?;
        std::fs::create_dir_all(output_dir)?;
        let mut written = Vec::with_capacity(protected_chunks.len());
        for (i, data) in protected_chunks.into_iter().enumerate() {
            let out_path = PathBuf::from(output_dir).join(format!("{}_part{}.pdf", base_name, i + 1));
            atomic_write_file(&out_path, &data)?;
            written.push(out_path.to_string_lossy().to_string());
        }
        Ok(written)
    }

    pub fn extract_pages_to_file(
        &self,
        doc_id: &str,
        pages: &[usize],
        output_path: &str,
    ) -> PdfResult<String> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::extract_pages(api, &doc, pages)
        })?;
        let final_bytes = security::maybe_reapply_protection(out_bytes, prot.as_ref())?;
        atomic_write_file(output_path, &final_bytes)?;
        Ok(output_path.to_string())
    }

    pub fn merge_files_to_pdf(
        &self,
        inputs: &[MergeInput],
        flatten_dpi: Option<u32>,
        output_path: &str,
    ) -> PdfResult<String> {
        let (out_bytes, _) = self.merge_inputs(inputs, flatten_dpi)?;
        atomic_write_file(output_path, &out_bytes)?;
        Ok(output_path.to_string())
    }

    /// Merges into a new unsaved tab.
    pub fn merge_files_to_doc(
        &self,
        inputs: &[MergeInput],
        flatten_dpi: Option<u32>,
        file_name: &str,
    ) -> PdfResult<DocInfo> {
        let (out_bytes, out_pw) = self.merge_inputs(inputs, flatten_dpi)?;
        self.open_detached_bytes(out_bytes, file_name.to_string(), None, true, out_pw)
    }

    /// Reads one entry of the merge list. A missing or wrong password is an answer, not an error.
    pub fn probe_merge_input(&self, input: &MergeInput) -> PdfResult<MergeProbe> {
        let MergeSource::Pdf { bytes, password, .. } = self.load_merge_source(input)? else {
            return Ok(MergeProbe { page_count: 1, is_encrypted: false, needs_password: false });
        };
        let probed = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, password.as_deref())?;
            Ok((doc.page_count(), doc.is_encrypted()))
        });
        match probed {
            Ok((page_count, is_encrypted)) => {
                Ok(MergeProbe { page_count, is_encrypted, needs_password: false })
            }
            Err(PdfError::LoadFailed(4)) => {
                Ok(MergeProbe { page_count: 0, is_encrypted: true, needs_password: true })
            }
            Err(e) => Err(e),
        }
    }

    /// First page of a merge list entry as an image.
    pub fn merge_input_thumb(&self, input: &MergeInput, max_width: u32) -> PdfResult<Vec<u8>> {
        match input {
            MergeInput::Image { path, .. } => self.read_image_thumb_png(path, max_width),
            _ => {
                let MergeSource::Pdf { bytes, password, .. } = self.load_merge_source(input)? else {
                    return Err(PdfError::Other("Not a PDF".into()));
                };
                with_pdfium(|api| {
                    let doc = OwnedDoc::from_arc_bytes(api, bytes, password.as_deref())?;
                    render::render_thumbnail_jpeg(api, &doc, 0, max_width)
                })
            }
        }
    }

    /// A file that is open in a tab is taken from the tab, with its unsaved edits and password.
    fn load_merge_source(&self, input: &MergeInput) -> PdfResult<MergeSource> {
        let from_session = |s: &DocSession| MergeSource::Pdf {
            file_name: s.file_name.clone(),
            bytes: Arc::clone(&s.bytes),
            password: s.password.clone(),
        };
        let base_name = |path: &str| {
            Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string())
        };
        match input {
            MergeInput::Doc { doc_id } => {
                let guard = self.sessions.lock().unwrap();
                guard
                    .get(doc_id)
                    .map(from_session)
                    .ok_or_else(|| PdfError::DocNotFound(doc_id.clone()))
            }
            MergeInput::Pdf { path, password } => {
                let norm = |p: &str| p.replace('\\', "/").to_lowercase();
                let wanted = norm(path);
                let open = {
                    let guard = self.sessions.lock().unwrap();
                    guard
                        .values()
                        .find(|s| s.file_path.as_deref().is_some_and(|p| norm(p) == wanted))
                        .map(from_session)
                };
                match open {
                    Some(src) => Ok(src),
                    None => Ok(MergeSource::Pdf {
                        file_name: base_name(path),
                        bytes: Arc::new(std::fs::read(path)?),
                        password: password.clone().filter(|p| !p.is_empty()),
                    }),
                }
            }
            MergeInput::Image { path, width_pt, height_pt } => Ok(MergeSource::Image {
                file_name: base_name(path),
                bytes: std::fs::read(path)?,
                width_pt: *width_pt,
                height_pt: *height_pt,
            }),
        }
    }

    /// The result is protected like the first protected source, as in `combine_pages_to_doc`.
    fn merge_inputs(
        &self,
        inputs: &[MergeInput],
        flatten_dpi: Option<u32>,
    ) -> PdfResult<(Vec<u8>, Option<String>)> {
        let sources = inputs
            .iter()
            .map(|i| self.load_merge_source(i))
            .collect::<PdfResult<Vec<_>>>()?;
        let mut prot = None;
        let mut out_pw = None;
        for src in &sources {
            if let MergeSource::Pdf { file_name, bytes, password } = src {
                prot = security::extract_protection(bytes, password.as_deref()).map_err(|e| {
                    PdfError::Other(format!("Failed to load {file_name}: {e}"))
                })?;
                if prot.is_some() {
                    out_pw = password.clone();
                    break;
                }
            }
        }
        let plain = document_ops::merge_sources(&sources, flatten_dpi)?;
        Ok((security::maybe_reapply_protection(plain, prot.as_ref())?, out_pw))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_nup_to_file(
        &self,
        doc_id: &str,
        cols: u32,
        rows: u32,
        sheet_w_pt: f32,
        sheet_h_pt: f32,
        margin_pt: f32,
        gap_pt: f32,
        draw_border: bool,
        output_path: &str,
    ) -> PdfResult<String> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::build_nup_pdf(
                api, &doc, cols, rows, sheet_w_pt, sheet_h_pt, margin_pt, gap_pt, draw_border,
            )
        })?;
        let final_bytes = security::maybe_reapply_protection(out_bytes, prot.as_ref())?;
        atomic_write_file(output_path, &final_bytes)?;
        Ok(output_path.to_string())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_booklet_to_file(
        &self,
        doc_id: &str,
        sheet_w_pt: f32,
        sheet_h_pt: f32,
        gutter_pt: f32,
        draw_fold_line: bool,
        rtl: bool,
        output_path: &str,
    ) -> PdfResult<String> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::build_booklet_pdf(
                api, &doc, sheet_w_pt, sheet_h_pt, gutter_pt, draw_fold_line, rtl,
            )
        })?;
        let final_bytes = security::maybe_reapply_protection(out_bytes, prot.as_ref())?;
        atomic_write_file(output_path, &final_bytes)?;
        Ok(output_path.to_string())
    }

    fn derived_doc_name(&self, doc_id: &str, suffix: &str) -> String {
        let guard = self.sessions.lock().unwrap();
        let raw = guard
            .get(doc_id)
            .map(|s| s.file_name.clone())
            .unwrap_or_else(|| "Document.pdf".to_string());
        let stem = raw
            .strip_suffix(".pdf")
            .or_else(|| raw.strip_suffix(".PDF"))
            .unwrap_or(&raw);
        format!("{stem}_{suffix}.pdf")
    }

    pub fn extract_pages_to_doc(&self, doc_id: &str, pages: &[usize]) -> PdfResult<DocInfo> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::extract_pages(api, &doc, pages)
        })?;
        let final_bytes = security::maybe_reapply_protection(out_bytes, prot.as_ref())?;
        let out_pw = if prot.is_some() { pw } else { None };
        let new_name = self.derived_doc_name(doc_id, "extracted");
        self.open_detached_bytes(final_bytes, new_name, None, true, out_pw)
    }

    pub fn combine_pages_to_doc(
        &self,
        pages: &[CombinePage],
        file_name: &str,
    ) -> PdfResult<DocInfo> {
        if pages.is_empty() {
            return Err(PdfError::Other("No pages specified to combine".into()));
        }

        struct SnapSource {
            doc_id: String,
            file_name: String,
            bytes: Arc<Vec<u8>>,
            password: Option<String>,
            is_encrypted: bool,
        }

        let mut unique_sources: Vec<SnapSource> = Vec::new();
        let mut seen: HashMap<String, usize> = HashMap::new();

        for pick in pages {
            if seen.contains_key(&pick.doc_id) {
                continue;
            }
            let (bytes, password, is_encrypted) = self.read_snapshot_with_enc(&pick.doc_id)?;
            let src_name = self
                .get_doc_info(&pick.doc_id)
                .map(|d| d.file_name)
                .unwrap_or_else(|_| pick.doc_id.clone());
            seen.insert(pick.doc_id.clone(), unique_sources.len());
            unique_sources.push(SnapSource {
                doc_id: pick.doc_id.clone(),
                file_name: src_name,
                bytes,
                password,
                is_encrypted,
            });
        }

        let mut prot: Option<security::PdfProtection> = None;
        let mut out_pw: Option<String> = None;
        for src in &unique_sources {
            if src.is_encrypted {
                let extracted = security::extract_protection(&src.bytes, src.password.as_deref())
                    .map_err(|e| {
                        PdfError::Other(format!(
                            "Failed to preserve protection from {}: {}",
                            src.file_name, e
                        ))
                    })?;
                if extracted.is_some() {
                    prot = extracted;
                    out_pw = src.password.clone();
                    break;
                }
            }
        }

        let source_refs: Vec<document_ops::CombineSource<'_>> = unique_sources
            .iter()
            .map(|s| document_ops::CombineSource {
                doc_id: s.doc_id.as_str(),
                file_name: s.file_name.as_str(),
                bytes: Arc::clone(&s.bytes),
                password: s.password.as_deref(),
                is_encrypted: s.is_encrypted,
            })
            .collect();

        let plain_out = document_ops::combine_pages(&source_refs, pages)?;
        let final_bytes = security::maybe_reapply_protection(plain_out, prot.as_ref())?;
        let out_name = if file_name.trim().is_empty() {
            "Combined.pdf".to_string()
        } else {
            file_name.trim().to_string()
        };
        self.open_detached_bytes(final_bytes, out_name, None, true, out_pw)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_nup_to_doc(
        &self,
        doc_id: &str,
        cols: u32,
        rows: u32,
        sheet_w_pt: f32,
        sheet_h_pt: f32,
        margin_pt: f32,
        gap_pt: f32,
        draw_border: bool,
    ) -> PdfResult<DocInfo> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::build_nup_pdf(
                api, &doc, cols, rows, sheet_w_pt, sheet_h_pt, margin_pt, gap_pt, draw_border,
            )
        })?;
        let final_bytes = security::maybe_reapply_protection(out_bytes, prot.as_ref())?;
        let out_pw = if prot.is_some() { pw } else { None };
        let new_name = self.derived_doc_name(doc_id, &format!("{}up", cols * rows));
        self.open_detached_bytes(final_bytes, new_name, None, true, out_pw)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_booklet_to_doc(
        &self,
        doc_id: &str,
        sheet_w_pt: f32,
        sheet_h_pt: f32,
        gutter_pt: f32,
        draw_fold_line: bool,
        rtl: bool,
    ) -> PdfResult<DocInfo> {
        let (bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let prot = if is_enc {
            security::extract_protection(&bytes, pw.as_deref())?
        } else {
            None
        };
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::build_booklet_pdf(
                api, &doc, sheet_w_pt, sheet_h_pt, gutter_pt, draw_fold_line, rtl,
            )
        })?;
        let final_bytes = security::maybe_reapply_protection(out_bytes, prot.as_ref())?;
        let out_pw = if prot.is_some() { pw } else { None };
        let new_name = self.derived_doc_name(doc_id, "booklet");
        self.open_detached_bytes(final_bytes, new_name, None, true, out_pw)
    }

    pub fn read_image_thumb_png(&self, path: &str, max_width: u32) -> PdfResult<Vec<u8>> {
        let rgba = image_decode::decode_image_path_to_rgba(path)?;
        let img = image::DynamicImage::ImageRgba8(rgba);
        let mw = max_width.clamp(64, 800);
        let resized = img.thumbnail(mw, mw * 2);
        let mut out = Vec::new();
        let mut cursor = std::io::Cursor::new(&mut out);
        resized.write_to(&mut cursor, image::ImageFormat::Png)?;
        Ok(out)
    }

    pub fn apply_page_numbers(&self, doc_id: &str, cfg: &PageNumberConfig) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            document_ops::add_page_numbers(api, doc, cfg)
        })
    }

    pub fn apply_watermark(&self, doc_id: &str, cfg: &WatermarkConfig) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| document_ops::add_watermark(api, doc, cfg))
    }

    pub fn get_raw_bytes(&self, doc_id: &str) -> PdfResult<Vec<u8>> {
        let (bytes, _) = self.read_snapshot_arc(doc_id)?;
        Ok(bytes.to_vec())
    }

    pub fn get_page_text_map(&self, doc_id: &str, page_index: usize) -> PdfResult<PageTextMap> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::get_page_text_map(api, doc, page_index),
        )
    }

    /// Returns the page's text map merged with on-demand OCR text from visible image regions
    /// (>= 40 pt, skipping images that already carry an embedded `3 Tr` OCR layer).
    ///
    /// Never modifies the PDF document (`dirty` and `revision` stay unchanged), renders bitmaps
    /// under `PDFIUM_LOCK`, executes OCR strictly outside `sessions` and `PDFIUM_LOCK` one page
    /// at a time, and caches results under the shared `MAX_OCR_CACHE_BYTES` budget.
    pub fn get_page_image_text_map(
        &self,
        doc_id: &str,
        page_index: usize,
    ) -> PdfResult<PageTextMap> {
        self.get_page_image_text_map_inner(doc_id, page_index, ocr::IMAGE_SELECT_DEFAULT_DPI, true)
    }

    #[cfg(test)]
    pub(crate) fn get_page_image_text_map_at_dpi(
        &self,
        doc_id: &str,
        page_index: usize,
        base_dpi: f32,
    ) -> PdfResult<PageTextMap> {
        self.get_page_image_text_map_inner(doc_id, page_index, base_dpi, false)
    }

    fn get_page_image_text_map_inner(
        &self,
        doc_id: &str,
        page_index: usize,
        base_dpi: f32,
        use_cache: bool,
    ) -> PdfResult<PageTextMap> {
        let rev = self.read_revision(doc_id)?;
        if use_cache {
            if let Some(hit) = self
                .ocr_page_cache
                .lock()
                .unwrap()
                .get_image_text_map(doc_id, rev, page_index)
            {
                return Ok(hit);
            }
        }

        // Fast check without waiting on `ocr_run_lock`: if the page has no unrecognized image
        // regions, return native text map immediately.
        let quick_tm = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| render::get_page_text_map(api, doc, page_index),
        )?;
        if !quick_tm.has_unrecognized_images {
            return Ok(quick_tm);
        }

        // Serialize OCR execution one page at a time without holding `sessions` or `PDFIUM_LOCK`.
        let _ocr_guard = self
            .ocr_run_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let rev = self.read_revision(doc_id)?;
        if use_cache {
            if let Some(hit) = self
                .ocr_page_cache
                .lock()
                .unwrap()
                .get_image_text_map(doc_id, rev, page_index)
            {
                return Ok(hit);
            }
        }

        // Phase 1 (under `PDFIUM_LOCK`): inspect & render BGRA image buffer(s) only.
        let prepared = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| ocr::prepare_page_image_ocr_payload(api, doc, page_index, base_dpi),
        )?;

        // Phase 2 (completely outside `sessions` and `PDFIUM_LOCK`): run OCR & build merged map.
        let merged = ocr::run_page_image_ocr_payload(prepared)?;

        if use_cache && self.read_revision(doc_id).ok() == Some(rev) {
            self.ocr_page_cache.lock().unwrap().insert_image_text_map(
                doc_id.to_string(),
                rev,
                page_index,
                merged.clone(),
            );
        }
        Ok(merged)
    }

    pub fn list_printers(&self) -> PdfResult<Vec<PrinterInfo>> {
        printing::list_printers()
    }

    pub fn print_doc(&self, doc_id: &str, cfg: &PrintConfig) -> PdfResult<()> {
        let (bytes, pw, file_name) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (Arc::clone(&s.bytes), s.password.clone(), s.file_name.clone())
        };
        with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            printing::print_document(api, &doc, &file_name, cfg)
        })
    }

    pub fn export_pages_to_images(
        &self,
        doc_id: &str,
        pages: &[usize],
        output_dir: &str,
        format: &str,
        dpi: u32,
    ) -> PdfResult<Vec<String>> {
        let (bytes, pw, base_name) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            let stem = std::path::Path::new(&s.file_name)
                .file_stem()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "document".to_string());
            (Arc::clone(&s.bytes), s.password.clone(), stem)
        };
        with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::export_pages_to_images(
                api, &doc, pages, output_dir, &base_name, format, dpi,
            )
        })
    }

    pub fn export_doc_to_text(
        &self,
        doc_id: &str,
        pages: &[usize],
        output_path: &str,
    ) -> PdfResult<String> {
        let (bytes, pw) = self.read_snapshot_arc(doc_id)?;
        with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, bytes, pw.as_deref())?;
            document_ops::export_doc_to_text(api, &doc, pages, output_path)
        })
    }

    pub fn get_doc_metadata(&self, doc_id: &str) -> PdfResult<PdfMetadataInfo> {
        let (rev, file_size, is_encrypted) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (s.revision, s.bytes.len(), s.is_encrypted)
        };
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| Ok(security::get_doc_metadata(api, doc, file_size, is_encrypted)),
        )
    }

    pub fn set_doc_metadata(
        &self,
        doc_id: &str,
        update: &PdfMetadataUpdate,
    ) -> PdfResult<DocInfo> {
        let (bytes, pw, is_enc, has_signatures) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                (*s.bytes).clone(),
                s.password.clone(),
                s.is_encrypted,
                s.has_signatures,
            )
        };
        let new_bytes = if has_signatures {
            security::update_metadata_incremental(&bytes, pw.as_deref(), update)?
        } else if is_enc {
            let (clean, prot) = security::decrypt_for_edit(&bytes, pw.as_deref())?;
            let updated_plain = security::update_metadata_bytes(&clean, update)?;
            security::maybe_reapply_protection(updated_plain, prot.as_ref())?
        } else {
            security::update_metadata_bytes(&bytes, update)?
        };

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, shared(new_bytes));
        let old_pw = s.password.clone();
        let old_enc = s.is_encrypted;
        s.push_undo(old, old_pw, old_enc);
        s.dirty = true;
        s.revision += 1;
        let info = Self::build_info_cached(s);
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        Ok(info)
    }

    pub fn set_doc_password(&self, doc_id: &str, new_password: Option<String>) -> PdfResult<DocInfo> {
        let (bytes, cur_pw) = self.read_snapshot_arc(doc_id)?;
        let (clean, _) = security::decrypt_for_read(&bytes, cur_pw.as_deref())?;

        let target_pw = new_password.filter(|s| !s.is_empty());
        let new_is_encrypted = target_pw.is_some();
        let final_bytes = if let Some(ref pw) = target_pw {
            let enc = security::encrypt_pdf_bytes(&clean, pw, pw)?;
            // Verify PDFium opens the encrypted file with this password
            with_pdfium(|api| {
                let _ = OwnedDoc::from_bytes(api, enc.clone(), Some(pw.as_str()))?;
                Ok(())
            })?;
            enc
        } else {
            clean
        };
        let new_signed = signing::pdf_has_signatures(&final_bytes, target_pw.as_deref());
        let new_encrypt_p = if new_is_encrypted {
            security::extract_raw_encrypt_p(&final_bytes)
        } else {
            None
        };

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, shared(final_bytes));
        let old_pw = std::mem::replace(&mut s.password, target_pw);
        let old_enc = std::mem::replace(&mut s.is_encrypted, new_is_encrypted);
        s.has_signatures = new_signed;
        s.orig_encrypt_p = new_encrypt_p;
        s.push_undo(old, old_pw, old_enc);
        s.dirty = true;
        s.revision += 1;
        let info = Self::build_info_cached(s);
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        Ok(info)
    }

    pub fn list_page_annotations(
        &self,
        doc_id: &str,
        page_index: usize,
    ) -> PdfResult<Vec<AnnotationInfo>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| annotations::list_page_annotations(api, doc, page_index),
        )
    }

    pub fn add_page_annotation(
        &self,
        doc_id: &str,
        page_index: usize,
        req: &CreateAnnotationReq,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            annotations::add_page_annotation(api, doc, page_index, req)
        })
    }

    pub fn update_page_annotation(
        &self,
        doc_id: &str,
        page_index: usize,
        annot_index: usize,
        new_rect: Option<NormRect>,
        new_color: Option<[u8; 4]>,
        new_contents: Option<String>,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            annotations::update_page_annotation(
                api,
                doc,
                page_index,
                annot_index,
                new_rect,
                new_color,
                new_contents.as_deref(),
            )
        })
    }

    pub fn delete_page_annotation(
        &self,
        doc_id: &str,
        page_index: usize,
        annot_index: usize,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            annotations::delete_page_annotation(api, doc, page_index, annot_index)
        })
    }

    pub fn flatten_page_annotations(
        &self,
        doc_id: &str,
        pages: &[usize],
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            annotations::flatten_annotations(api, doc, pages)
        })
    }

    pub fn audit_pdf_space(&self, doc_id: &str) -> PdfResult<PdfSpaceAudit> {
        let (bytes, pw) = self.read_snapshot_arc(doc_id)?;
        let (clean, was_encrypted) = security::decrypt_for_read(&bytes, pw.as_deref())?;
        compress::audit_pdf_space(&clean, was_encrypted)
    }

    pub fn compress_pdf(&self, doc_id: &str, preset: CompressPreset) -> PdfResult<CompressResult> {
        let req = CompressPdfReq {
            mode: CompressMode::Preset { preset },
            strip_metadata_junk: true,
            deduplicate_streams: true,
            output_path: None,
        };
        let cancel = AtomicBool::new(false);
        self.compress_pdf_advanced(doc_id, &req, &cancel, |_| {})
    }

    pub fn compress_pdf_advanced<F>(
        &self,
        doc_id: &str,
        req: &CompressPdfReq,
        cancel: &AtomicBool,
        on_progress: F,
    ) -> PdfResult<CompressResult>
    where
        F: FnMut(CompressProgress),
    {
        let (bytes, pw, is_enc, had_signatures) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                (*s.bytes).clone(),
                s.password.clone(),
                s.is_encrypted,
                s.has_signatures,
            )
        };
        let original_bytes = bytes.len();

        let (clean, prot) = if is_enc {
            security::decrypt_for_edit(&bytes, pw.as_deref())?
        } else {
            (bytes.clone(), None)
        };

        let out = with_pdfium(|api| {
            compress::compress_pdf_bytes(api, &clean, req, cancel, on_progress)
        })?;

        let final_bytes = security::maybe_reapply_protection(out.bytes, prot.as_ref())?;

        let compressed_bytes = final_bytes.len();
        if let Some(ref path) = req.output_path {
            let bytes_to_write = if compressed_bytes <= original_bytes {
                &final_bytes
            } else {
                &bytes
            };
            atomic_write_file(path, bytes_to_write)?;
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            let doc_info = Self::build_info_cached(s);
            return Ok(CompressResult {
                doc_info,
                original_bytes,
                compressed_bytes: compressed_bytes.min(original_bytes),
                target_bytes: out.target_bytes,
                target_met: out.target_met,
                effective_dpi: out.effective_dpi,
                effective_quality: out.effective_quality,
                images_optimized: out.images_optimized,
                duplicates_removed: out.duplicates_removed,
                junk_bytes_removed: out.junk_bytes_removed,
                iterations: out.iterations,
                strategy_note: out.strategy_note,
                output_path: Some(path.clone()),
            });
        }

        let new_signed = if had_signatures && compressed_bytes < original_bytes {
            signing::pdf_has_signatures(&final_bytes, pw.as_deref())
        } else {
            false
        };

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let mut compressed = false;
        if compressed_bytes < original_bytes {
            let old = std::mem::replace(&mut s.bytes, shared(final_bytes));
            let old_pw = s.password.clone();
            let old_enc = s.is_encrypted;
            s.has_signatures = new_signed;
            s.push_undo(old, old_pw, old_enc);
            s.dirty = true;
            s.revision += 1;
            compressed = true;
        }
        let doc_info = Self::build_info_cached(s);
        drop(guard);
        if compressed {
            self.invalidate_doc_caches(doc_id);
        }
        Ok(CompressResult {
            doc_info,
            original_bytes,
            compressed_bytes: compressed_bytes.min(original_bytes),
            target_bytes: out.target_bytes,
            target_met: out.target_met,
            effective_dpi: out.effective_dpi,
            effective_quality: out.effective_quality,
            images_optimized: out.images_optimized,
            duplicates_removed: out.duplicates_removed,
            junk_bytes_removed: out.junk_bytes_removed,
            iterations: out.iterations,
            strategy_note: out.strategy_note,
            output_path: None,
        })
    }

    pub fn list_signing_certs(&self) -> PdfResult<Vec<SigningCertInfo>> {
        signing::list_signing_certs()
    }

    pub fn sign_pdf(&self, doc_id: &str, req: &SignPdfReq) -> PdfResult<DocInfo> {
        let (bytes, pw, is_enc, has_signatures) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                (*s.bytes).clone(),
                s.password.clone(),
                s.is_encrypted,
                s.has_signatures,
            )
        };
        let (signed_bytes, new_pw) = if has_signatures {
            let signed = with_pdfium(|api| {
                signing::sign_pdf_bytes_incremental(api, &bytes, req, pw.as_deref())
            })?;
            let kept_pw = if security::is_pdf_encrypted(&signed) {
                pw
            } else {
                None
            };
            (signed, kept_pw)
        } else {
            let (clean, prot) = if is_enc {
                security::decrypt_for_edit(&bytes, pw.as_deref())?
            } else {
                (bytes, None)
            };
            let signed = with_pdfium(|api| {
                signing::sign_pdf_bytes_with_protection(
                    api,
                    &clean,
                    req,
                    prot.as_ref(),
                    pw.as_deref(),
                )
            })?;
            let kept_pw = if prot.is_some() { pw } else { None };
            (signed, kept_pw)
        };
        let signed_bytes = shared(signed_bytes);
        let (updated_pages, new_enc, new_signed, new_encrypt_p) =
            Self::inspect_doc(&signed_bytes, new_pw.as_deref())?;

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, signed_bytes);
        let old_pw = std::mem::replace(&mut s.password, new_pw);
        let old_enc = std::mem::replace(&mut s.is_encrypted, new_enc);
        s.has_signatures = new_signed;
        s.orig_encrypt_p = new_encrypt_p;
        s.push_undo(old, old_pw, old_enc);
        s.cached_pages = updated_pages;
        s.dirty = true;
        s.revision += 1;
        let info = Self::build_info_cached(s);
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        Ok(info)
    }

    pub fn verify_pdf_signatures(&self, doc_id: &str) -> PdfResult<Vec<PdfSignatureStatus>> {
        let (rev, bytes, pw) = self.read_snapshot_arc_with_rev(doc_id)?;
        let bytes_for_doc = Arc::clone(&bytes);
        let pw_for_verify = pw.clone();
        with_cached_doc(
            doc_id,
            rev,
            || Ok((bytes_for_doc, pw)),
            |api, doc| {
                signing::verify_pdf_signatures_with_doc_pw(
                    api,
                    doc,
                    &bytes,
                    pw_for_verify.as_deref(),
                )
            },
        )
    }

    pub fn restore_signed_revision(
        &self,
        doc_id: &str,
        signed_revision_end: usize,
        output_path: &str,
    ) -> PdfResult<()> {
        let (bytes, pw) = self.read_snapshot_arc(doc_id)?;
        if signed_revision_end == 0 || signed_revision_end > bytes.len() {
            return Err(PdfError::Other(format!(
                "Invalid signed revision boundary {} for {}-byte document",
                signed_revision_end,
                bytes.len()
            )));
        }
        let rev_bytes = bytes[..signed_revision_end].to_vec();
        with_pdfium(|api| {
            let _doc = OwnedDoc::from_bytes(api, rev_bytes.clone(), pw.as_deref())?;
            Ok(())
        })?;
        atomic_write_file(output_path, &rev_bytes)?;
        Ok(())
    }

    /// Decrypted working bytes for read-only inspection (detect/preview).
    fn plain_read_snapshot(&self, doc_id: &str) -> PdfResult<Vec<u8>> {
        let (bytes, pw) = self.read_snapshot_arc(doc_id)?;
        let (plain, _) = security::decrypt_for_read(&bytes, pw.as_deref())?;
        Ok(plain)
    }

    /// Pages whose visible content is a single scanned image.
    pub fn detect_scanned_pages(&self, doc_id: &str) -> PdfResult<Vec<ScanPageInfo>> {
        let bytes = self.plain_read_snapshot(doc_id)?;
        scan_clean::detect_scanned_pages(&bytes)
    }

    /// Detect blank and nearly-blank pages without holding the session lock while rendering.
    pub fn detect_blank_pages<F>(
        &self,
        doc_id: &str,
        cancel: &AtomicBool,
        on_progress: F,
    ) -> PdfResult<Vec<BlankPage>>
    where
        F: FnMut(BlankPagesProgress),
    {
        let (rev, bytes, password, page_count) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                s.revision,
                Arc::clone(&s.bytes),
                s.password.clone(),
                s.cached_pages.len(),
            )
        };
        blank_pages::detect_blank_pages(doc_id, rev, bytes, password, page_count, cancel, on_progress)
    }

    /// Before/after PNG preview of cleaning one scanned page (document unchanged).
    pub fn preview_scan_clean(
        &self,
        doc_id: &str,
        page_index: usize,
        opts: &ScanCleanOptions,
    ) -> PdfResult<(ScanCleanPageReport, Vec<u8>, Vec<u8>)> {
        let bytes = self.plain_read_snapshot(doc_id)?;
        scan_clean::preview_scan_clean(&bytes, page_index, opts)
    }

    /// Clean scanned pages into crisp print-like pages (undoable).
    pub fn clean_scanned_pages<F>(
        &self,
        doc_id: &str,
        opts: &ScanCleanOptions,
        cancel: &AtomicBool,
        mut on_progress: F,
    ) -> PdfResult<ScanCleanResult>
    where
        F: FnMut(ScanCleanProgress),
    {
        let (raw_bytes, pw, is_enc) = self.read_snapshot_with_enc(doc_id)?;
        let original_bytes = raw_bytes.len();
        let (plain, prot) = if is_enc {
            let (plain, prot) = security::decrypt_for_edit(&raw_bytes, pw.as_deref())?;
            (Arc::new(plain), prot)
        } else {
            (raw_bytes, None)
        };
        let (out, pages, skipped_pages) = scan_clean::clean_scanned_pages(&plain, opts, cancel, |done, total, page_index| {
            on_progress(ScanCleanProgress { done, total, page_index })
        })?;
        let final_bytes = shared(security::maybe_reapply_protection(out, prot.as_ref())?);
        let new_bytes = final_bytes.len();
        let (updated_pages, _, new_signed, new_encrypt_p) =
            Self::inspect_doc(&final_bytes, pw.as_deref())?;
        if cancel.load(Ordering::Relaxed) {
            return Err(PdfError::Other("cancelled".into()));
        }
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, final_bytes);
        let old_pw = s.password.clone();
        let old_enc = s.is_encrypted;
        s.has_signatures = new_signed;
        s.orig_encrypt_p = new_encrypt_p;
        s.push_undo(old, old_pw, old_enc);
        s.cached_pages = updated_pages;
        s.dirty = true;
        s.revision += 1;
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        Ok(ScanCleanResult {
            doc_info: self.get_doc_info(doc_id)?,
            pages,
            skipped_pages,
            original_bytes,
            new_bytes,
        })
    }

    pub fn analyze_photo(&self, path: &str) -> PdfResult<PhotoScanInfo> {
        photo_scan::analyze_photo_cached(&self.photo_decode_cache, path)
    }

    pub fn photo_display_jpeg(&self, path: &str, max_side: u32) -> PdfResult<Vec<u8>> {
        photo_scan::photo_display_jpeg_cached(&self.photo_decode_cache, path, max_side)
    }

    pub fn preview_photo_scan(
        &self,
        item: &PhotoScanItem,
        opts: &PhotoScanOptions,
        max_side: u32,
    ) -> PdfResult<Vec<u8>> {
        let seq = self.photo_preview_seq.fetch_add(1, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut map = self.photo_preview_cancels.lock().unwrap();
            if let Some((_, prev)) = map.insert(item.path.clone(), (seq, Arc::clone(&cancel))) {
                prev.store(true, Ordering::Relaxed);
            }
        }
        let res = photo_scan::preview_photo_scan_cached(
            &self.photo_decode_cache,
            item,
            opts,
            max_side,
            &cancel,
        );
        {
            let mut map = self.photo_preview_cancels.lock().unwrap();
            if map.get(&item.path).is_some_and(|(s, _)| *s == seq) {
                map.remove(&item.path);
            }
        }
        res
    }

    pub fn clear_photo_scan_cache(&self) {
        {
            let mut map = self.photo_preview_cancels.lock().unwrap();
            for (_, (_, cancel)) in map.drain() {
                cancel.store(true, Ordering::Relaxed);
            }
        }
        self.photo_decode_cache.lock().unwrap().clear();
    }

    pub fn photos_to_scan_pdf<F>(
        &self,
        items: &[PhotoScanItem],
        opts: &PhotoScanOptions,
        cancel: &AtomicBool,
        on_progress: F,
    ) -> PdfResult<DocInfo>
    where
        F: FnMut(PhotoScanProgress),
    {
        let bytes = photo_scan::build_photos_scan_pdf(
            &self.photo_decode_cache,
            items,
            opts,
            cancel,
            on_progress,
        )?;
        if cancel.load(Ordering::Relaxed) {
            return Err(PdfError::Other("cancelled".into()));
        }
        let name = photo_scan::local_scan_pdf_name();
        self.open_detached_bytes(bytes, name, None, true, None)
    }

    pub fn apply_redactions(
        &self,
        doc_id: &str,
        page_index: usize,
        rects: &[NormRect],
        fill_rgba: [u8; 4],
    ) -> PdfResult<DocInfo> {
        if rects.is_empty() {
            return Err(PdfError::Other("Redaction rects cannot be empty".into()));
        }
        let (bytes, password, is_encrypted, orig_encrypt_p) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                s.bytes.clone(),
                s.password.clone(),
                s.is_encrypted,
                s.orig_encrypt_p,
            )
        };

        // Step 1 (PDFium): inspect page geometry, overlapping Forms (raw image bytes), and
        // overlapping top-level images directly via PDFium with the original password — no lopdf yet!
        let (pdf_boxes, form_hits, overlapping_imgs, orig_needs_pw) =
            with_pdfium(|api| {
                let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), password.as_deref())?;
                let orig_needs_pw = is_encrypted
                    && password.is_some()
                    && OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), None).is_err();
                let pdf_boxes: Vec<[f32; 4]> = {
                    let page = OwnedPage::load(api, doc.doc, page_index)?;
                    let geom = page.geometry();
                    rects.iter().map(|&nr| geom.norm_ui_rect_to_pdf(nr)).collect()
                };
                let (form_hits, overlapping_imgs) =
                    redact::collect_overlapping_forms_via_pdfium(api, &doc, page_index, &pdf_boxes)?;
                Ok((
                    pdf_boxes,
                    form_hits,
                    overlapping_imgs,
                    orig_needs_pw,
                ))
            })?;

        let needs_shared_img_isolation = overlapping_imgs.has_any;

        let new_bytes_arc = if is_encrypted && form_hits.is_empty() && !needs_shared_img_isolation {
            // PDFium-first path on encrypted PDFs with no overlapping Form XObjects and no
            // potential cross-page shared top-level images:
            // redact directly in PDFium with the password; only fall back to PDFium-decrypt +
            // lopdf-cleanup + lopdf-reencrypt if post-redaction cleanup (e.g. /Thumb, /Annots,
            // /StructTreeRoot, orphan /Pattern /Shading /XObject) actually needs lopdf edits.
            let (saved_enc_arc, plain_for_check, post_info) = with_pdfium(|api| {
                let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), password.as_deref())?;
                let post_info = redact::apply_redactions_with_scrubbed_forms(
                    api,
                    &doc,
                    page_index,
                    rects,
                    fill_rgba,
                    &[],
                )?;
                let saved_enc_arc = Arc::new(doc.save_to_bytes_full()?);
                security::verify_pdfium_saved_protection(
                    api,
                    true,
                    orig_needs_pw,
                    Arc::clone(&saved_enc_arc),
                    password.as_deref(),
                )?;
                let plain_for_check = doc.save_to_bytes_decrypted()?;
                Ok((saved_enc_arc, plain_for_check, post_info))
            })?;
            security::verify_saved_encrypt_p(true, orig_encrypt_p, &saved_enc_arc)?;

            let (cleaned_plain, did_modify) = redact::strip_post_redaction_artifacts_with_pre(
                &plain_for_check,
                page_index,
                &post_info,
                Some((&bytes, password.as_deref())),
            )?;
            if did_modify {
                let prot = security::extract_protection(&bytes, password.as_deref())?;
                let re_enc_arc =
                    Arc::new(security::maybe_reapply_protection(cleaned_plain, prot.as_ref())?);
                with_pdfium(|api| {
                    security::verify_pdfium_saved_protection(
                        api,
                        true,
                        orig_needs_pw,
                        Arc::clone(&re_enc_arc),
                        password.as_deref(),
                    )
                })?;
                security::verify_saved_encrypt_p(true, orig_encrypt_p, &re_enc_arc)?;
                re_enc_arc
            } else {
                saved_enc_arc
            }
        } else {
            // Unencrypted PDF OR encrypted PDF needing lopdf Scan Clean form scrub or cross-page
            // shared image isolation:
            let (mut work_bytes, prot) = if is_encrypted {
                let (plain, prot) = security::decrypt_for_edit(&bytes, password.as_deref())?;
                (Arc::new(plain), prot)
            } else {
                (Arc::clone(&bytes), None)
            };

            if needs_shared_img_isolation {
                if let Some(isolated) = redact::isolate_shared_page_images_in_bytes(
                    &work_bytes,
                    page_index,
                    &overlapping_imgs,
                )? {
                    work_bytes = Arc::new(isolated);
                }
                if let Some(split) = redact::split_same_page_multi_draw_images_byte_level(
                    &work_bytes,
                    page_index,
                    &overlapping_imgs,
                )? {
                    work_bytes = Arc::new(split);
                }
            }

            let (scrubbed_bytes, scrubbed_sigs) = redact::scrub_scan_clean_forms_by_raw_match(
                &work_bytes,
                page_index,
                &pdf_boxes,
                fill_rgba,
                &form_hits,
            )?;

            let (saved_plain, post_info) = with_pdfium(|api| {
                let doc = match scrubbed_bytes {
                    Some(b) => OwnedDoc::from_bytes(api, b, None)?,
                    None => OwnedDoc::from_arc_bytes(api, Arc::clone(&work_bytes), None)?,
                };
                let post_info = redact::apply_redactions_with_scrubbed_forms(
                    api,
                    &doc,
                    page_index,
                    rects,
                    fill_rgba,
                    &scrubbed_sigs,
                )?;
                let saved = doc.save_to_bytes_full()?;
                Ok((saved, post_info))
            })?;

            let (cleaned_plain, _) = redact::strip_post_redaction_artifacts_with_pre(
                &saved_plain,
                page_index,
                &post_info,
                Some((&work_bytes, None)),
            )?;
            let out_arc = shared(security::maybe_reapply_protection(cleaned_plain, prot.as_ref())?);
            if is_encrypted {
                with_pdfium(|api| {
                    security::verify_pdfium_saved_protection(
                        api,
                        true,
                        orig_needs_pw,
                        Arc::clone(&out_arc),
                        password.as_deref(),
                    )
                })?;
                security::verify_saved_encrypt_p(true, orig_encrypt_p, &out_arc)?;
            }
            out_arc
        };

        let (updated_pages, _, new_signed, new_encrypt_p) =
            Self::inspect_doc(&new_bytes_arc, password.as_deref())?;
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, new_bytes_arc);
        let old_pw = s.password.clone();
        let old_enc = s.is_encrypted;
        s.has_signatures = new_signed;
        s.orig_encrypt_p = new_encrypt_p;
        s.push_undo(old, old_pw, old_enc);
        s.cached_pages = updated_pages;
        s.dirty = true;
        s.revision += 1;
        drop(guard);
        self.invalidate_doc_caches(doc_id);
        self.get_doc_info(doc_id)
    }

    pub fn save_doc_variant(
        &self,
        doc_id: &str,
        output_path: &str,
        flatten_all: bool,
        compress_preset: Option<CompressPreset>,
        password: Option<String>,
    ) -> PdfResult<DocInfo> {
        let target_pw = password.filter(|p| !p.is_empty());
        // Plain Save As (no flatten/compress/new password) shares exact serialization, path order,
        // and revision-checked dirty clearing with `save_doc`.
        if !flatten_all && compress_preset.is_none() && target_pw.is_none() {
            return self.save_doc(doc_id, Some(output_path));
        }

        let save_lock = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            Arc::clone(&s.save_lock)
        };
        let _save_guard = save_lock.lock().unwrap_or_else(|e| e.into_inner());

        let (bytes, cur_pw, is_enc, fallback_info) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                (*s.bytes).clone(),
                s.password.clone(),
                s.is_encrypted,
                Self::build_info_cached(s),
            )
        };

        // If setting a new explicit password, we only need decrypted bytes; otherwise preserve
        // the original encryption/permissions verbatim.
        let (plain, orig_prot) = if !is_enc {
            (bytes, None)
        } else if target_pw.is_some() {
            let (p, _) = security::decrypt_for_read(&bytes, cur_pw.as_deref())?;
            (p, None)
        } else {
            security::decrypt_for_edit(&bytes, cur_pw.as_deref())?
        };

        let stage1 = if flatten_all {
            with_pdfium(|api| {
                let doc = OwnedDoc::from_bytes(api, plain, None)?;
                let all_pages: Vec<usize> = (0..doc.page_count()).collect();
                annotations::flatten_annotations(api, &doc, &all_pages)?;
                doc.save_to_bytes()
            })?
        } else {
            plain
        };

        let stage2 = if let Some(preset) = compress_preset {
            let req = CompressPdfReq {
                mode: CompressMode::Preset { preset },
                strip_metadata_junk: true,
                deduplicate_streams: true,
                output_path: None,
            };
            let cancel = AtomicBool::new(false);
            with_pdfium(|api| {
                compress::compress_pdf_bytes(api, &stage1, &req, &cancel, |_| {})
            })?
            .bytes
        } else {
            stage1
        };

        let work_bytes = if let Some(ref pw) = target_pw {
            let enc = security::encrypt_pdf_bytes(&stage2, pw, pw)?;
            // Verify PDFium reopens the newly encrypted variant with the requested password
            // and rejects opening without a password before writing to disk.
            with_pdfium(|api| {
                if OwnedDoc::from_bytes(api, enc.clone(), None).is_ok() {
                    return Err(PdfError::Other(
                        "Encrypted variant opened without password".into(),
                    ));
                }
                let d = OwnedDoc::from_bytes(api, enc.clone(), Some(pw.as_str()))?;
                if !d.is_encrypted() {
                    return Err(PdfError::Other(
                        "Encrypted variant did not retain encryption".into(),
                    ));
                }
                Ok(())
            })?;
            enc
        } else {
            security::maybe_reapply_protection(stage2, orig_prot.as_ref())?
        };

        atomic_write_file(output_path, &work_bytes)?;

        let guard = self.sessions.lock().unwrap();
        if let Some(s) = guard.get(doc_id) {
            Ok(Self::build_info_cached(s))
        } else {
            Ok(fallback_info)
        }
    }

    pub fn list_ocr_languages(&self) -> PdfResult<Vec<OcrLangInfo>> {
        ocr::list_ocr_languages()
    }

    pub fn ocr_pages(&self, doc_id: &str, req: &OcrPagesReq) -> PdfResult<OcrPagesResult> {
        let (bytes, pw, has_signatures, orig_encrypt_p) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (
                Arc::clone(&s.bytes),
                s.password.clone(),
                s.has_signatures,
                s.orig_encrypt_p,
            )
        };

        // PDFium-first path: open directly with the original password and save via PDFium
        // (preserving encryption, permissions, and incremental signatures natively), then
        // verify protection on the output.
        let (run_out, maybe_new_bytes, orig_enc) = with_pdfium(|api| {
            let doc = OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), pw.as_deref())?;
            let orig_enc = doc.is_encrypted();
            let orig_needs_pw = orig_enc
                && pw.is_some()
                && OwnedDoc::from_arc_bytes(api, Arc::clone(&bytes), None).is_err();
            let out = ocr::ocr_pages(
                api,
                &doc,
                &req.pages,
                req.lang_tag.as_deref(),
                req.embed_searchable_layer,
            )?;
            let new_bytes = if out.modified_doc {
                let saved = if has_signatures || doc.has_signatures() {
                    doc.save_to_bytes_incremental()?
                } else {
                    doc.save_to_bytes_full()?
                };
                let saved_arc = shared(saved);
                security::verify_pdfium_saved_protection(
                    api,
                    orig_enc,
                    orig_needs_pw,
                    Arc::clone(&saved_arc),
                    pw.as_deref(),
                )?;
                Some(saved_arc)
            } else {
                None
            };
            Ok((out, new_bytes, orig_enc))
        })?;
        if let Some(ref saved_arc) = maybe_new_bytes {
            security::verify_saved_encrypt_p(orig_enc, orig_encrypt_p, saved_arc)?;
        }

        let mut did_modify = false;
        let doc_info = {
            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            if let Some(new_bytes_arc) = maybe_new_bytes {
                let old = std::mem::replace(&mut s.bytes, new_bytes_arc);
                let old_pw = s.password.clone();
                let old_enc = s.is_encrypted;
                s.push_undo(old, old_pw, old_enc);
                s.dirty = true;
                s.revision += 1;
                did_modify = true;
            }
            Self::build_info_cached(s)
        };
        if did_modify {
            self.invalidate_doc_caches(doc_id);
        }

        Ok(OcrPagesResult {
            doc_info,
            recognized_text: run_out.recognized_text,
            pages_processed: run_out.pages_processed,
            words_recognized: run_out.words_recognized,
            used_lang: run_out.used_lang,
        })
    }

    pub fn list_page_paragraphs(
        &self,
        doc_id: &str,
        page_index: usize,
    ) -> PdfResult<Vec<ParagraphInfo>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot_arc(doc_id),
            |api, doc| reflow::list_page_paragraphs(api, doc, page_index),
        )
    }

    pub fn replace_paragraph_text(
        &self,
        doc_id: &str,
        req: &ReplaceParagraphReq,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, req.page_index, |api, doc| {
            reflow::replace_paragraph_text(api, doc, req).map(|_| ())
        })
    }

    /// Splits a text block after `chars_before` non-blank characters, where it stands.
    pub fn split_text_block(
        &self,
        doc_id: &str,
        req: &ReplaceParagraphReq,
        chars_before: usize,
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, req.page_index, |api, doc| {
            reflow::split_text_block(api, doc, req, chars_before)
        })
    }

    pub fn join_text_blocks(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_indices: &[usize],
    ) -> PdfResult<DocInfo> {
        self.mutate_page_in_place(doc_id, page_index, |api, doc| {
            reflow::join_text_blocks(api, doc, page_index, obj_indices)
        })
    }
}
