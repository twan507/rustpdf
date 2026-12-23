//! System fonts used to write new text into a page.
use crate::fonts::{self, TtfMetrics};
use crate::pdfium_ffi::{
    to_utf16_null, FpdfDocument, FpdfFont, FpdfPageObject, FsMatrix, PdfiumApi, FPDF_FONT_TRUETYPE,
};
use crate::types::{PdfError, PdfResult};
use std::collections::HashMap;
use std::ffi::{c_uint, CString};
use std::sync::Arc;

/// A system font embedded in the document, closed when dropped.
pub(crate) struct DrawFont<'a> {
    api: &'a PdfiumApi,
    pub handle: FpdfFont,
    /// Set when the text is written with [`TtfMetrics::codes`].
    metrics: Option<Arc<TtfMetrics>>,
}

impl<'a> DrawFont<'a> {
    pub fn load(api: &'a PdfiumApi, doc: FpdfDocument, family: &str, bold: bool, italic: bool) -> PdfResult<Self> {
        let bytes = fonts::load_font_bytes(family, bold, italic)?;
        let metrics = fonts::get_ttf_metrics(family, bold, italic);
        // The character codes and the ToUnicode map are ours. PDFium's own map turns the hyphen of
        // common fonts into a soft hyphen, and then no reader finds "12/QĐ-BTC" in the file.
        let mut handle = std::ptr::null_mut();
        if let Some(m) = metrics.as_ref() {
            let to_unicode = CString::new(m.codes().to_unicode()).unwrap_or_default();
            let glyphs = m.codes().glyph_map();
            handle = unsafe {
                (api.fpdf_text_load_cid_type2_font)(
                    doc,
                    bytes.as_ptr(),
                    bytes.len() as c_uint,
                    to_unicode.as_ptr(),
                    glyphs.as_ptr(),
                    glyphs.len() as c_uint,
                )
            };
        }
        let own_codes = !handle.is_null();
        if handle.is_null() {
            handle = unsafe {
                (api.fpdf_text_load_font)(doc, bytes.as_ptr(), bytes.len() as c_uint, FPDF_FONT_TRUETYPE, 1)
            };
        }
        if handle.is_null() {
            return Err(PdfError::Font("FPDFText_LoadFont returned null".into()));
        }
        Ok(Self { api, handle, metrics: metrics.filter(|_| own_codes) })
    }

    /// `family`, or the first installed font that can draw all of `text` when `family` cannot.
    pub fn load_for(
        api: &'a PdfiumApi,
        doc: FpdfDocument,
        family: &str,
        bold: bool,
        italic: bool,
        text: &str,
    ) -> PdfResult<Self> {
        Self::load(api, doc, &fonts::family_for_text(family, bold, italic, text), bold, italic)
    }

    /// Sets the text of `obj`, which must have been created with this font.
    ///
    /// `FPDFText_SetText` finds each character by searching a ToUnicode map backwards and writes
    /// code 0, an empty box, for some characters that share a glyph with others, such as the hyphen
    /// of Calibri. The codes are known here, so they are written directly.
    pub fn set_text(&self, obj: FpdfPageObject, text: &str) -> bool {
        let codes: Option<Vec<u32>> = self
            .metrics
            .as_ref()
            .map(|m| text.chars().map(|c| m.codes().code(if c.is_whitespace() { ' ' } else { c }).into()).collect());
        unsafe {
            match codes {
                Some(codes) if !codes.is_empty() => {
                    (self.api.fpdf_text_set_charcodes)(obj, codes.as_ptr(), codes.len()) != 0
                }
                _ => (self.api.fpdf_text_set_text)(obj, to_utf16_null(text).as_ptr()) != 0,
            }
        }
    }
}

impl Drop for DrawFont<'_> {
    fn drop(&mut self) {
        unsafe { (self.api.fpdf_font_close)(self.handle) };
    }
}

/// Fonts loaded while editing one document, each embedded only once.
pub(crate) struct FontSet<'a> {
    pub api: &'a PdfiumApi,
    pub doc: FpdfDocument,
    fonts: HashMap<(String, bool, bool), DrawFont<'a>>,
}

impl<'a> FontSet<'a> {
    pub fn new(api: &'a PdfiumApi, doc: FpdfDocument) -> Self {
        Self { api, doc, fonts: HashMap::new() }
    }

    pub fn load(&mut self, family: &str, bold: bool, italic: bool) -> PdfResult<&DrawFont<'a>> {
        let key = (family.to_ascii_lowercase(), bold, italic);
        if self.fonts.contains_key(&key) {
            return Ok(&self.fonts[&key]);
        }
        let font = DrawFont::load(self.api, self.doc, family, bold, italic)
            .or_else(|_| DrawFont::load(self.api, self.doc, "Arial", bold, italic))
            .or_else(|_| DrawFont::load(self.api, self.doc, "Arial", false, false))?;
        Ok(self.fonts.entry(key).or_insert(font))
    }

    /// Text objects that together draw one line of `text`, not yet on a page, each with its distance
    /// from the start of the line in points. Characters `family` cannot draw use another font.
    pub fn line(
        &mut self,
        family: &str,
        bold: bool,
        italic: bool,
        size: f32,
        text: &str,
    ) -> PdfResult<Vec<(FpdfPageObject, f32)>> {
        let mut pieces: Vec<(String, String)> = Vec::new();
        for ch in text.chars() {
            let with = match pieces.last() {
                Some((last, _)) if ch.is_whitespace() => last.clone(),
                _ => fonts::family_with_glyph(family, bold, italic, ch),
            };
            match pieces.last_mut() {
                Some((last, piece)) if *last == with => piece.push(ch),
                _ => pieces.push((with, ch.to_string())),
            }
        }
        let (api, doc) = (self.api, self.doc);
        let mut out = Vec::with_capacity(pieces.len());
        let mut x = 0.0;
        for (family, piece) in pieces {
            let font = self.load(&family, bold, italic)?;
            let obj = unsafe { (api.fpdf_page_obj_create_text_obj)(doc, font.handle, size) };
            if obj.is_null() {
                return Err(PdfError::Other("FPDFPageObj_CreateTextObj returned null".into()));
            }
            font.set_text(obj, &piece);
            out.push((obj, x));
            x += fonts::measure_text_width_pt(&family, bold, italic, size, &piece)
                .unwrap_or(piece.chars().count() as f32 * size * 0.52);
        }
        Ok(out)
    }
}

/// `m` moved `dx` points along the direction of its text.
pub(crate) fn along(m: [f32; 6], dx: f32) -> FsMatrix {
    FsMatrix { a: m[0], b: m[1], c: m[2], d: m[3], e: m[4] + dx * m[0], f: m[5] + dx * m[1] }
}
