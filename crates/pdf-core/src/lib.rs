pub mod annotations;
pub mod compress;
pub mod coords;
pub mod document_ops;
pub mod fonts;
pub mod objects;
pub mod ocr;
pub mod organize;
pub mod pdfium_ffi;
pub mod printing;
pub mod redact;
pub mod reflow;
pub mod render;
pub mod security;
pub mod signing;
pub mod text_edit;
pub mod types;

#[cfg(test)]
mod tests;

use pdfium_ffi::{evict_cached_doc, with_cached_doc, with_pdfium, OwnedDoc, OwnedPage};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Mutex;
use types::{
    AnnotationInfo, BookmarkNode, CompressPreset, CompressResult, CreateAnnotationReq, DocInfo,
    FitMode, FontFamilyInfo, MergeInput, NormRect, OcrLangInfo, OcrPagesReq, OcrPagesResult,
    OrganizeStep, PageDimensionInfo, PageNumberConfig, PageObjectInfo, PageTextMap, ParagraphInfo,
    PdfError, PdfMetadataInfo, PdfMetadataUpdate, PdfResult, PdfSignatureStatus, PrintConfig,
    PrinterInfo, ReplaceParagraphReq, SearchMatch, ShapeTextSpec, SignPdfReq, SigningCertInfo,
    WatermarkConfig,
};
use uuid::Uuid;

const MAX_UNDO_BYTES: usize = 150 * 1024 * 1024;
const MAX_UNDO_STEPS: usize = 20;

#[derive(Debug, Clone)]
pub struct DetachedSessionSnapshot {
    pub file_path: Option<String>,
    pub file_name: String,
    pub dirty: bool,
    pub bytes: Vec<u8>,
    pub password: Option<String>,
}

struct DocSession {
    doc_id: String,
    file_path: Option<String>,
    file_name: String,
    bytes: Vec<u8>,
    password: Option<String>,
    cached_pages: Vec<PageDimensionInfo>,
    dirty: bool,
    revision: u64,
    undo_stack: VecDeque<Vec<u8>>,
    redo_stack: VecDeque<Vec<u8>>,
}

impl DocSession {
    fn push_undo(&mut self, prev_bytes: Vec<u8>) {
        self.redo_stack.clear();
        self.undo_stack.push_back(prev_bytes);
        while self.undo_stack.len() > 1 {
            let total_bytes: usize = self.undo_stack.iter().map(|v| v.len()).sum();
            if self.undo_stack.len() > MAX_UNDO_STEPS || total_bytes > MAX_UNDO_BYTES {
                self.undo_stack.pop_front();
            } else {
                break;
            }
        }
    }
}

pub struct DocumentManager {
    sessions: Mutex<HashMap<String, DocSession>>,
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
        }
    }

    fn compute_pages(bytes: &[u8], password: Option<&str>) -> PdfResult<Vec<PageDimensionInfo>> {
        with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), password)?;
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
        }
    }

    pub fn open_pdf(&self, path: &str, password: Option<String>) -> PdfResult<DocInfo> {
        let bytes = std::fs::read(path)?;
        let cached_pages = Self::compute_pages(&bytes, password.as_deref())?;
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
            password,
            cached_pages,
            dirty: false,
            revision: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
        };
        let info = Self::build_info_cached(&session);
        self.sessions.lock().unwrap().insert(doc_id, session);
        Ok(info)
    }

    pub fn open_bytes(&self, file_name: &str, bytes: Vec<u8>) -> PdfResult<DocInfo> {
        let cached_pages = Self::compute_pages(&bytes, None)?;
        let doc_id = Uuid::new_v4().to_string();
        let session = DocSession {
            doc_id: doc_id.clone(),
            file_path: None,
            file_name: file_name.to_string(),
            bytes,
            password: None,
            cached_pages,
            dirty: false,
            revision: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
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
            bytes: s.bytes.clone(),
            password: s.password.clone(),
        })
    }

    pub fn open_detached_bytes(
        &self,
        bytes: Vec<u8>,
        file_name: String,
        original_path: Option<String>,
        dirty: bool,
        password: Option<String>,
    ) -> PdfResult<DocInfo> {
        let cached_pages = Self::compute_pages(&bytes, password.as_deref())?;
        let doc_id = Uuid::new_v4().to_string();
        let session = DocSession {
            doc_id: doc_id.clone(),
            file_path: original_path,
            file_name,
            bytes,
            password,
            cached_pages,
            dirty,
            revision: 1,
            undo_stack: VecDeque::new(),
            redo_stack: VecDeque::new(),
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
        evict_cached_doc(doc_id);
    }

    pub fn open_summary(&self) -> (usize, bool) {
        let guard = self.sessions.lock().unwrap();
        let count = guard.len();
        let any_dirty = guard.values().any(|s| s.dirty);
        (count, any_dirty)
    }

    pub fn get_doc_info(&self, doc_id: &str) -> PdfResult<DocInfo> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok(Self::build_info_cached(s))
    }

    pub fn save_doc(&self, doc_id: &str, target_path: Option<&str>) -> PdfResult<DocInfo> {
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let path = target_path
            .map(|p| p.to_string())
            .or_else(|| s.file_path.clone())
            .ok_or_else(|| PdfError::Other("No target file path specified".into()))?;
        std::fs::write(&path, &s.bytes)?;
        s.file_path = Some(path.clone());
        s.file_name = PathBuf::from(&path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| s.file_name.clone());
        s.dirty = false;
        Ok(Self::build_info_cached(s))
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
        let (bytes, password) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (s.bytes.clone(), s.password.clone())
        };

        let new_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes.clone(), password.as_deref())?;
            op(api, &doc)?;
            doc.save_to_bytes()
        })?;
        let updated_pages = if refresh_pages {
            Some(Self::compute_pages(&new_bytes, password.as_deref())?)
        } else {
            None
        };

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, new_bytes);
        s.push_undo(old);
        if let Some(pages) = updated_pages {
            s.cached_pages = pages;
        }
        s.dirty = true;
        s.revision += 1;
        evict_cached_doc(doc_id);
        Ok(Self::build_info_cached(s))
    }

    fn replace_doc_bytes<F>(&self, doc_id: &str, op: F) -> PdfResult<DocInfo>
    where
        F: FnOnce(&pdfium_ffi::PdfiumApi, &OwnedDoc) -> PdfResult<Vec<u8>>,
    {
        let (bytes, password) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (s.bytes.clone(), s.password.clone())
        };

        let new_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes.clone(), password.as_deref())?;
            op(api, &doc)
        })?;
        let updated_pages = Self::compute_pages(&new_bytes, password.as_deref())?;

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, new_bytes);
        s.push_undo(old);
        s.cached_pages = updated_pages;
        s.dirty = true;
        s.revision += 1;
        evict_cached_doc(doc_id);
        Ok(Self::build_info_cached(s))
    }

    pub fn undo(&self, doc_id: &str) -> PdfResult<DocInfo> {
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        if let Some(prev) = s.undo_stack.pop_back() {
            let cur = std::mem::replace(&mut s.bytes, prev);
            s.redo_stack.push_back(cur);
            s.cached_pages = Self::compute_pages(&s.bytes, s.password.as_deref())?;
            s.dirty = true;
            s.revision += 1;
            evict_cached_doc(doc_id);
        }
        Ok(Self::build_info_cached(s))
    }

    pub fn redo(&self, doc_id: &str) -> PdfResult<DocInfo> {
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        if let Some(next) = s.redo_stack.pop_back() {
            let cur = std::mem::replace(&mut s.bytes, next);
            s.undo_stack.push_back(cur);
            s.cached_pages = Self::compute_pages(&s.bytes, s.password.as_deref())?;
            s.dirty = true;
            s.revision += 1;
            evict_cached_doc(doc_id);
        }
        Ok(Self::build_info_cached(s))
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

    fn read_snapshot(&self, doc_id: &str) -> PdfResult<(Vec<u8>, Option<String>)> {
        let guard = self.sessions.lock().unwrap();
        let s = guard
            .get(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        Ok((s.bytes.clone(), s.password.clone()))
    }

    pub fn render_page_png(&self, doc_id: &str, page_index: usize, scale: f32) -> PdfResult<Vec<u8>> {
        let rev = self.read_revision(doc_id)?;
        let (w, h, bgra) = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| render::render_page_bgra(api, doc, page_index, scale, 16384),
        )?;
        render::encode_bgra_to_rgb_png(w, h, &bgra)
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
            || self.read_snapshot(doc_id),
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
            || self.read_snapshot(doc_id),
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
        let (w, h, bgra) = with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| render::render_thumbnail_bgra(api, doc, page_index, max_width),
        )?;
        render::encode_bgra_to_rgb_png(w, h, &bgra)
    }

    pub fn extract_page_text(&self, doc_id: &str, page_index: usize) -> PdfResult<String> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| render::extract_page_text(api, doc, page_index),
        )
    }

    pub fn search_doc(&self, doc_id: &str, query: &str) -> PdfResult<Vec<SearchMatch>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| render::search_document(api, doc, query),
        )
    }

    pub fn get_bookmarks(&self, doc_id: &str) -> PdfResult<Vec<BookmarkNode>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| Ok(render::extract_bookmarks(api, doc)),
        )
    }

    pub fn list_page_objects(&self, doc_id: &str, page_index: usize) -> PdfResult<Vec<PageObjectInfo>> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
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
        self.mutate_in_place(doc_id, |api, doc| {
            objects::transform_object(
                api, doc, page_index, obj_index, dx_norm, dy_norm, scale_x, scale_y, rotate_deg,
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
        self.mutate_in_place(doc_id, |api, doc| {
            objects::set_object_style(
                api, doc, page_index, obj_index, fill_rgba, stroke_rgba, stroke_width,
            )
        })
    }

    pub fn set_shape_text(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        spec: ShapeTextSpec,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            objects::set_shape_text(api, doc, page_index, obj_index, spec)
        })
    }

    pub fn delete_object(&self, doc_id: &str, page_index: usize, obj_index: usize) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            objects::delete_object(api, doc, page_index, obj_index)
        })
    }

    pub fn reorder_object_z(
        &self,
        doc_id: &str,
        page_index: usize,
        obj_index: usize,
        to_front: bool,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| {
            objects::reorder_object_z(api, doc, page_index, obj_index, to_front)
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
        self.mutate_in_place(doc_id, |api, doc| {
            objects::insert_image_object(api, doc, page_index, &img_bytes, norm_rect)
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
        self.mutate_in_place(doc_id, |api, doc| {
            objects::insert_rect_object(api, doc, page_index, norm_rect, fill_rgba, stroke_rgba, stroke_width)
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
        self.mutate_in_place(doc_id, |api, doc| {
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
        self.mutate_in_place(doc_id, |api, doc| {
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
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let recs = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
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
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let chunks = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
            document_ops::split_pdf_by_ranges(api, &doc, ranges)
        })?;
        std::fs::create_dir_all(output_dir)?;
        let mut written = Vec::with_capacity(chunks.len());
        for (i, data) in chunks.into_iter().enumerate() {
            let out_path = PathBuf::from(output_dir).join(format!("{}_part{}.pdf", base_name, i + 1));
            std::fs::write(&out_path, data)?;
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
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
            document_ops::extract_pages(api, &doc, pages)
        })?;
        std::fs::write(output_path, out_bytes)?;
        Ok(output_path.to_string())
    }

    pub fn merge_files_to_pdf(
        &self,
        inputs: &[MergeInput],
        flatten_dpi: Option<u32>,
        output_path: &str,
    ) -> PdfResult<String> {
        let out_bytes = with_pdfium(|api| document_ops::merge_files(api, inputs, flatten_dpi))?;
        std::fs::write(output_path, out_bytes)?;
        Ok(output_path.to_string())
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
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
            document_ops::build_nup_pdf(
                api, &doc, cols, rows, sheet_w_pt, sheet_h_pt, margin_pt, gap_pt, draw_border,
            )
        })?;
        std::fs::write(output_path, out_bytes)?;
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
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let out_bytes = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
            document_ops::build_booklet_pdf(
                api, &doc, sheet_w_pt, sheet_h_pt, gutter_pt, draw_fold_line, rtl,
            )
        })?;
        std::fs::write(output_path, out_bytes)?;
        Ok(output_path.to_string())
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
        let (bytes, _) = self.read_snapshot(doc_id)?;
        Ok(bytes)
    }

    pub fn get_page_text_map(&self, doc_id: &str, page_index: usize) -> PdfResult<PageTextMap> {
        let rev = self.read_revision(doc_id)?;
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| render::get_page_text_map(api, doc, page_index),
        )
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
            (s.bytes.clone(), s.password.clone(), s.file_name.clone())
        };
        with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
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
            (s.bytes.clone(), s.password.clone(), stem)
        };
        with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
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
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes, pw.as_deref())?;
            document_ops::export_doc_to_text(api, &doc, pages, output_path)
        })
    }

    pub fn get_doc_metadata(&self, doc_id: &str) -> PdfResult<PdfMetadataInfo> {
        let (rev, file_size, is_encrypted) = {
            let guard = self.sessions.lock().unwrap();
            let s = guard
                .get(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            (s.revision, s.bytes.len(), s.password.is_some())
        };
        with_cached_doc(
            doc_id,
            rev,
            || self.read_snapshot(doc_id),
            |api, doc| Ok(security::get_doc_metadata(api, doc, file_size, is_encrypted)),
        )
    }

    pub fn set_doc_metadata(
        &self,
        doc_id: &str,
        update: &PdfMetadataUpdate,
    ) -> PdfResult<DocInfo> {
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let clean = if pw.is_some() {
            with_pdfium(|api| {
                let doc = OwnedDoc::from_bytes(api, bytes.clone(), pw.as_deref())?;
                doc.save_to_bytes()
            })?
        } else {
            bytes
        };
        let mut new_bytes = security::update_metadata_bytes(&clean, update)?;
        if let Some(ref p) = pw {
            new_bytes = security::encrypt_pdf_bytes(&new_bytes, p, p)?;
        }

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, new_bytes);
        s.push_undo(old);
        s.dirty = true;
        s.revision += 1;
        evict_cached_doc(doc_id);
        Ok(Self::build_info_cached(s))
    }

    pub fn set_doc_password(&self, doc_id: &str, new_password: Option<String>) -> PdfResult<DocInfo> {
        let (bytes, cur_pw) = self.read_snapshot(doc_id)?;
        let clean = if cur_pw.is_some() {
            with_pdfium(|api| {
                let src = OwnedDoc::from_bytes(api, bytes.clone(), cur_pw.as_deref())?;
                let meta = security::get_doc_metadata(api, &src, bytes.len(), true);
                let dst = OwnedDoc::new_empty(api)?;
                let ok = unsafe {
                    (api.fpdf_import_pages_by_index)(dst.doc, src.doc, std::ptr::null(), 0, 0)
                };
                if ok == 0 {
                    return Err(PdfError::Other("FPDF_ImportPagesByIndex failed".into()));
                }
                let raw_clean = dst.save_to_bytes()?;
                security::update_metadata_bytes(
                    &raw_clean,
                    &PdfMetadataUpdate {
                        title: meta.title,
                        author: meta.author,
                        subject: meta.subject,
                        keywords: meta.keywords,
                    },
                )
            })?
        } else {
            bytes
        };

        let target_pw = new_password.filter(|s| !s.is_empty());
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

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, final_bytes);
        s.push_undo(old);
        s.password = target_pw;
        s.dirty = true;
        s.revision += 1;
        evict_cached_doc(doc_id);
        Ok(Self::build_info_cached(s))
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
            || self.read_snapshot(doc_id),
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

    pub fn compress_pdf(&self, doc_id: &str, preset: CompressPreset) -> PdfResult<CompressResult> {
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let original_bytes = bytes.len();

        let stage1 = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes.clone(), pw.as_deref())?;
            compress::downsample_images_in_doc(api, &doc, preset)?;
            doc.save_to_bytes()
        })?;

        let stage2 = compress::lopdf_structural_compress(&stage1).unwrap_or_else(|_| stage1.clone());
        let chosen_clean = with_pdfium(|api| {
            if OwnedDoc::from_bytes(api, stage2.clone(), None).is_ok() && stage2.len() <= stage1.len() {
                Ok(stage2)
            } else {
                Ok(stage1)
            }
        })?;

        let final_bytes = if let Some(ref p) = pw {
            security::encrypt_pdf_bytes(&chosen_clean, p, p)?
        } else {
            chosen_clean
        };

        let compressed_bytes = final_bytes.len();
        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        if compressed_bytes < original_bytes {
            let old = std::mem::replace(&mut s.bytes, final_bytes);
            s.push_undo(old);
            s.dirty = true;
            s.revision += 1;
            evict_cached_doc(doc_id);
        }
        let doc_info = Self::build_info_cached(s);
        Ok(CompressResult {
            doc_info,
            original_bytes,
            compressed_bytes: compressed_bytes.min(original_bytes),
        })
    }

    pub fn list_signing_certs(&self) -> PdfResult<Vec<SigningCertInfo>> {
        signing::list_signing_certs()
    }

    pub fn sign_pdf(&self, doc_id: &str, req: &SignPdfReq) -> PdfResult<DocInfo> {
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let clean = if pw.is_some() {
            with_pdfium(|api| {
                let doc = OwnedDoc::from_bytes(api, bytes.clone(), pw.as_deref())?;
                doc.save_to_bytes()
            })?
        } else {
            bytes
        };

        let signed_bytes = with_pdfium(|api| signing::sign_pdf_bytes(api, &clean, req))?;
        let updated_pages = Self::compute_pages(&signed_bytes, None)?;

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        let old = std::mem::replace(&mut s.bytes, signed_bytes);
        s.push_undo(old);
        s.password = None;
        s.cached_pages = updated_pages;
        s.dirty = true;
        s.revision += 1;
        evict_cached_doc(doc_id);
        Ok(Self::build_info_cached(s))
    }

    pub fn verify_pdf_signatures(&self, doc_id: &str) -> PdfResult<Vec<PdfSignatureStatus>> {
        let rev = self.read_revision(doc_id)?;
        let (bytes, pw) = self.read_snapshot(doc_id)?;
        let bytes_for_doc = bytes.clone();
        with_cached_doc(
            doc_id,
            rev,
            || Ok((bytes_for_doc, pw)),
            |api, doc| signing::verify_pdf_signatures_with_doc(api, doc, &bytes),
        )
    }

    pub fn restore_signed_revision(
        &self,
        doc_id: &str,
        signed_revision_end: usize,
        output_path: &str,
    ) -> PdfResult<()> {
        let (bytes, pw) = self.read_snapshot(doc_id)?;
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
        std::fs::write(output_path, &rev_bytes)?;
        Ok(())
    }

    pub fn apply_redactions(
        &self,
        doc_id: &str,
        page_index: usize,
        rects: &[NormRect],
        fill_rgba: [u8; 4],
    ) -> PdfResult<DocInfo> {
        self.replace_doc_bytes(doc_id, |api, doc| {
            redact::apply_redactions(api, doc, page_index, rects, fill_rgba)?;
            doc.save_to_bytes_full()
        })
    }

    pub fn save_doc_variant(
        &self,
        doc_id: &str,
        output_path: &str,
        flatten_all: bool,
        compress_preset: Option<CompressPreset>,
        password: Option<String>,
    ) -> PdfResult<DocInfo> {
        let (bytes, cur_pw) = self.read_snapshot(doc_id)?;

        let mut work_bytes = if flatten_all || compress_preset.is_some() || cur_pw.is_some() {
            let stage1 = with_pdfium(|api| {
                let doc = OwnedDoc::from_bytes(api, bytes.clone(), cur_pw.as_deref())?;
                if flatten_all {
                    let all_pages: Vec<usize> = (0..doc.page_count()).collect();
                    annotations::flatten_annotations(api, &doc, &all_pages)?;
                }
                if let Some(preset) = compress_preset {
                    compress::downsample_images_in_doc(api, &doc, preset)?;
                }
                doc.save_to_bytes()
            })?;

            if compress_preset.is_some() {
                let stage2 =
                    compress::lopdf_structural_compress(&stage1).unwrap_or_else(|_| stage1.clone());
                with_pdfium(|api| {
                    if OwnedDoc::from_bytes(api, stage2.clone(), None).is_ok()
                        && stage2.len() <= stage1.len()
                    {
                        Ok(stage2)
                    } else {
                        Ok(stage1)
                    }
                })?
            } else {
                stage1
            }
        } else {
            bytes
        };

        let target_pw = password.filter(|p| !p.is_empty());
        if let Some(ref pw) = target_pw {
            work_bytes = security::encrypt_pdf_bytes(&work_bytes, pw, pw)?;
        }

        std::fs::write(output_path, &work_bytes)?;

        let mut guard = self.sessions.lock().unwrap();
        let s = guard
            .get_mut(doc_id)
            .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
        if !flatten_all && compress_preset.is_none() && target_pw.is_none() {
            s.file_path = Some(output_path.to_string());
            s.file_name = PathBuf::from(output_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| s.file_name.clone());
            s.dirty = false;
        }
        Ok(Self::build_info_cached(s))
    }

    pub fn list_ocr_languages(&self) -> PdfResult<Vec<OcrLangInfo>> {
        ocr::list_ocr_languages()
    }

    pub fn ocr_pages(&self, doc_id: &str, req: &OcrPagesReq) -> PdfResult<OcrPagesResult> {
        let (bytes, pw) = self.read_snapshot(doc_id)?;

        let (run_out, maybe_new_bytes) = with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, bytes.clone(), pw.as_deref())?;
            let out = ocr::ocr_pages(
                api,
                &doc,
                &req.pages,
                req.lang_tag.as_deref(),
                req.embed_searchable_layer,
            )?;
            let new_bytes = if out.modified_doc {
                let saved = doc.save_to_bytes()?;
                if let Some(ref p) = pw {
                    Some(security::encrypt_pdf_bytes(&saved, p, p)?)
                } else {
                    Some(saved)
                }
            } else {
                None
            };
            Ok((out, new_bytes))
        })?;

        let doc_info = {
            let mut guard = self.sessions.lock().unwrap();
            let s = guard
                .get_mut(doc_id)
                .ok_or_else(|| PdfError::DocNotFound(doc_id.to_string()))?;
            if let Some(new_bytes) = maybe_new_bytes {
                let old = std::mem::replace(&mut s.bytes, new_bytes);
                s.push_undo(old);
                s.dirty = true;
                s.revision += 1;
                evict_cached_doc(doc_id);
            }
            Self::build_info_cached(s)
        };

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
            || self.read_snapshot(doc_id),
            |api, doc| reflow::list_page_paragraphs(api, doc, page_index),
        )
    }

    pub fn replace_paragraph_text(
        &self,
        doc_id: &str,
        req: &ReplaceParagraphReq,
    ) -> PdfResult<DocInfo> {
        self.mutate_in_place(doc_id, |api, doc| reflow::replace_paragraph_text(api, doc, req))
    }
}
