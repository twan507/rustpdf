use crate::coords::PageGeometry;
use crate::draw_font::DrawFont;
use crate::objects::mul_fs_matrix;
use crate::pdfium_ffi::{
    FpdfPageObject, FpdfTextPage, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_PAGEOBJ_FORM,
    FPDF_PAGEOBJ_IMAGE, FPDF_PAGEOBJ_TEXT, FPDF_TEXTRENDERMODE_INVISIBLE,
};
use crate::render::{
    render_page_bgra, render_page_bgra_without_text, render_page_region_bgra_without_text,
};
use crate::types::{NormRect, OcrLangInfo, PageTextMap, PdfError, PdfResult};
use std::ffi::{c_char, c_float, c_int, c_uint, c_ulong, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone)]
pub struct OcrWordBox {
    pub text: String,
    pub norm_rect: NormRect,
}

pub struct OcrRunOutput {
    pub recognized_text: String,
    pub pages_processed: usize,
    pub words_recognized: usize,
    pub used_lang: String,
    pub modified_doc: bool,
}

/// Bundled offline Tesseract 5.5 C API backend (loaded dynamically from `bin/tesseract55.dll`
/// + `bin/leptonica-1.87.0.dll` with `tessdata/vie.traineddata` and `eng.traineddata`).
/// What Tesseract is told about the picture it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// A page or a part of one, in any arrangement.
    Page,
    /// Text scattered anywhere, without looking for columns or paragraphs.
    Scattered,
    /// A single line of text.
    Line,
    /// A single line, taken as it is.
    RawLine,
}

#[cfg(windows)]
mod tess_ocr {
    use super::*;
    use libloading::{Library, Symbol};

    const PSM_AUTO: c_int = 3;
    const PSM_SINGLE_LINE: c_int = 7;
    const PSM_SPARSE_TEXT: c_int = 11;
    const PSM_RAW_LINE: c_int = 13;
    const RIL_WORD: c_int = 3;

    type FnCreate = unsafe extern "C" fn() -> *mut c_void;
    type FnDelete = unsafe extern "C" fn(*mut c_void);
    type FnInit3 = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type FnSetImage =
        unsafe extern "C" fn(*mut c_void, *const u8, c_int, c_int, c_int, c_int);
    type FnSetPageSegMode = unsafe extern "C" fn(*mut c_void, c_int);
    type FnSetSourceResolution = unsafe extern "C" fn(*mut c_void, c_int);
    type FnRecognize = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    type FnGetIterator = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type FnIterGetText = unsafe extern "C" fn(*mut c_void, c_int) -> *mut c_char;
    type FnIterBbox =
        unsafe extern "C" fn(*mut c_void, c_int, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> c_int;
    type FnIterNext = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type FnDeleteText = unsafe extern "C" fn(*mut c_char);
    type FnIterDelete = unsafe extern "C" fn(*mut c_void);

    struct CachedHandle {
        lang: String,
        handle: *mut c_void,
    }
    unsafe impl Send for CachedHandle {}

    struct TessRuntime {
        _lept: Library,
        _tess: Library,
        tessdata_dir: PathBuf,
        create: FnCreate,
        delete: FnDelete,
        init3: FnInit3,
        set_image: FnSetImage,
        set_psm: FnSetPageSegMode,
        set_dpi: FnSetSourceResolution,
        recognize: FnRecognize,
        get_iter: FnGetIterator,
        iter_text: FnIterGetText,
        iter_bbox: FnIterBbox,
        iter_next: FnIterNext,
        delete_text: FnDeleteText,
        iter_delete: FnIterDelete,
        cached: Mutex<Option<CachedHandle>>,
    }

    unsafe impl Send for TessRuntime {}
    unsafe impl Sync for TessRuntime {}

    fn candidate_resource_roots() -> Vec<PathBuf> {
        let mut roots = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                roots.push(dir.to_path_buf());
                roots.push(dir.join("resources"));
            }
        }
        let manifest_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("resources");
        roots.push(manifest_root);
        if let Ok(cwd) = std::env::current_dir() {
            roots.push(cwd.join("resources"));
        }
        roots
    }

    fn locate_bundle() -> Option<(PathBuf, PathBuf, PathBuf)> {
        for root in candidate_resource_roots() {
            let bin = root.join("bin");
            let lept = bin.join("leptonica-1.87.0.dll");
            let tess = bin.join("tesseract55.dll");
            let data = root.join("tessdata");
            if lept.is_file() && tess.is_file() && data.is_dir() {
                return Some((lept, tess, data));
            }
        }
        None
    }

    fn runtime() -> Option<&'static TessRuntime> {
        static RT: OnceLock<Option<TessRuntime>> = OnceLock::new();
        RT.get_or_init(|| {
            let (lept_path, tess_path, tessdata_dir) = locate_bundle()?;
            unsafe {
                let lept = Library::new(&lept_path).ok()?;
                let tess = Library::new(&tess_path).ok()?;

                let create: Symbol<FnCreate> = tess.get(b"TessBaseAPICreate\0").ok()?;
                let delete: Symbol<FnDelete> = tess.get(b"TessBaseAPIDelete\0").ok()?;
                let init3: Symbol<FnInit3> = tess.get(b"TessBaseAPIInit3\0").ok()?;
                let set_image: Symbol<FnSetImage> = tess.get(b"TessBaseAPISetImage\0").ok()?;
                let set_psm: Symbol<FnSetPageSegMode> =
                    tess.get(b"TessBaseAPISetPageSegMode\0").ok()?;
                let set_dpi: Symbol<FnSetSourceResolution> =
                    tess.get(b"TessBaseAPISetSourceResolution\0").ok()?;
                let recognize: Symbol<FnRecognize> = tess.get(b"TessBaseAPIRecognize\0").ok()?;
                let get_iter: Symbol<FnGetIterator> = tess.get(b"TessBaseAPIGetIterator\0").ok()?;
                let iter_text: Symbol<FnIterGetText> =
                    tess.get(b"TessResultIteratorGetUTF8Text\0").ok()?;
                let iter_bbox: Symbol<FnIterBbox> =
                    tess.get(b"TessPageIteratorBoundingBox\0").ok()?;
                let iter_next: Symbol<FnIterNext> = tess.get(b"TessPageIteratorNext\0").ok()?;
                let delete_text: Symbol<FnDeleteText> = tess.get(b"TessDeleteText\0").ok()?;
                let iter_delete: Symbol<FnIterDelete> =
                    tess.get(b"TessResultIteratorDelete\0").ok()?;

                let rt = TessRuntime {
                    create: *create,
                    delete: *delete,
                    init3: *init3,
                    set_image: *set_image,
                    set_psm: *set_psm,
                    set_dpi: *set_dpi,
                    recognize: *recognize,
                    get_iter: *get_iter,
                    iter_text: *iter_text,
                    iter_bbox: *iter_bbox,
                    iter_next: *iter_next,
                    delete_text: *delete_text,
                    iter_delete: *iter_delete,
                    tessdata_dir,
                    _lept: lept,
                    _tess: tess,
                    cached: Mutex::new(None),
                };
                Some(rt)
            }
        })
        .as_ref()
    }

    pub fn list_bundled_languages() -> Vec<OcrLangInfo> {
        let Some(rt) = runtime() else {
            return Vec::new();
        };
        let has_vie = rt.tessdata_dir.join("vie.traineddata").is_file();
        let has_eng = rt.tessdata_dir.join("eng.traineddata").is_file();
        let mut out = Vec::new();
        if has_vie && has_eng {
            out.push(OcrLangInfo {
                tag: "vie+eng".to_string(),
                display_name: "Vietnamese + English (Built-in)".to_string(),
                is_vietnamese: true,
            });
        }
        if has_vie {
            out.push(OcrLangInfo {
                tag: "vie".to_string(),
                display_name: "Vietnamese (Built-in)".to_string(),
                is_vietnamese: true,
            });
        }
        if has_eng {
            out.push(OcrLangInfo {
                tag: "eng".to_string(),
                display_name: "English (Built-in)".to_string(),
                is_vietnamese: false,
            });
        }
        out
    }

    pub fn is_bundled_tag(tag: &str) -> bool {
        matches!(tag, "vie+eng" | "vie" | "eng")
    }

    pub fn default_bundled_tag() -> Option<&'static str> {
        let rt = runtime()?;
        let has_vie = rt.tessdata_dir.join("vie.traineddata").is_file();
        let has_eng = rt.tessdata_dir.join("eng.traineddata").is_file();
        if has_vie && has_eng {
            Some("vie+eng")
        } else if has_vie {
            Some("vie")
        } else if has_eng {
            Some("eng")
        } else {
            None
        }
    }

    pub fn recognize_bgra(
        bgra: &[u8],
        width: u32,
        height: u32,
        lang_tag: &str,
    ) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
        let px_count = (width as usize).saturating_mul(height as usize);
        if px_count == 0 || bgra.len() < px_count * 4 {
            return Ok((String::new(), Vec::new(), lang_tag.to_string()));
        }
        let mut rgb = Vec::with_capacity(px_count * 3);
        for px in bgra[..px_count * 4].chunks_exact(4) {
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
        let page = read_page(&rgb, (width, height, 0), (width, height), 200, lang_tag)?;
        if !page.1.is_empty() {
            return Ok(page);
        }
        // Layout analysis can take a sparse page (a cover, a big number, a coloured band) for a
        // picture and find no text at all.
        let mut scattered = recognize_rgb_with_dpi(
            &rgb, width, height, 0, width, height, 200, lang_tag, Layout::Scattered,
        )?;
        scattered.1.retain(|w| w.text.chars().any(char::is_alphanumeric));
        if scattered.1.is_empty() {
            return Ok(page);
        }
        Ok(scattered)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn recognize_rgb_with_dpi(
        rgb: &[u8],
        width: u32,
        height: u32,
        pad_px: u32,
        orig_w: u32,
        orig_h: u32,
        dpi: u32,
        lang_tag: &str,
        layout: Layout,
    ) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
        let rt = runtime().ok_or_else(|| {
            PdfError::Other("Bundled Tesseract OCR runtime is not available".into())
        })?;

        let px_count = (width as usize).saturating_mul(height as usize);
        if px_count == 0 || rgb.len() < px_count * 3 {
            return Ok((String::new(), Vec::new(), lang_tag.to_string()));
        }

        let mut guard = rt.cached.lock().unwrap();
        let need_reinit = match guard.as_ref() {
            Some(c) => c.lang != lang_tag || c.handle.is_null(),
            None => true,
        };
        if need_reinit {
            if let Some(old) = guard.take() {
                if !old.handle.is_null() {
                    unsafe { (rt.delete)(old.handle) };
                }
            }
            let handle = unsafe { (rt.create)() };
            if handle.is_null() {
                return Err(PdfError::Other("TessBaseAPICreate returned null".into()));
            }
            let data_c = CString::new(rt.tessdata_dir.to_string_lossy().as_bytes())
                .map_err(|_| PdfError::Other("Invalid tessdata path".into()))?;
            let lang_c = CString::new(lang_tag)
                .map_err(|_| PdfError::Other("Invalid OCR language tag".into()))?;
            let rc = unsafe { (rt.init3)(handle, data_c.as_ptr(), lang_c.as_ptr()) };
            if rc != 0 {
                unsafe { (rt.delete)(handle) };
                return Err(PdfError::Other(format!(
                    "TessBaseAPIInit3 failed for language '{lang_tag}' (rc={rc})"
                )));
            }
            unsafe { (rt.set_psm)(handle, PSM_AUTO) };
            *guard = Some(CachedHandle {
                lang: lang_tag.to_string(),
                handle,
            });
        }

        let handle = guard.as_ref().unwrap().handle;
        let clamped_dpi = dpi.clamp(72, 600) as c_int;
        unsafe {
            (rt.set_psm)(
                handle,
                match layout {
                    Layout::Page => PSM_AUTO,
                    Layout::Scattered => PSM_SPARSE_TEXT,
                    Layout::Line => PSM_SINGLE_LINE,
                    Layout::RawLine => PSM_RAW_LINE,
                },
            );
            (rt.set_image)(
                handle,
                rgb.as_ptr(),
                width as c_int,
                height as c_int,
                3,
                (width * 3) as c_int,
            );
            (rt.set_dpi)(handle, clamped_dpi);
            let rec_rc = (rt.recognize)(handle, std::ptr::null_mut());
            // The handle is shared with the other readings, which expect the usual layout analysis.
            (rt.set_psm)(handle, PSM_AUTO);
            if rec_rc != 0 {
                return Err(PdfError::Other(format!("TessBaseAPIRecognize failed ({rec_rc})")));
            }
        }

        let pad_i = pad_px as i32;
        let ow_i = orig_w.max(1) as i32;
        let oh_i = orig_h.max(1) as i32;
        let fw = orig_w.max(1) as f32;
        let fh = orig_h.max(1) as f32;
        let mut words_out: Vec<OcrWordBox> = Vec::new();
        let mut lines: Vec<(f32, Vec<String>)> = Vec::new();

        unsafe {
            let iter = (rt.get_iter)(handle);
            if !iter.is_null() {
                loop {
                    let raw_ptr = (rt.iter_text)(iter, RIL_WORD);
                    if !raw_ptr.is_null() {
                        let txt = CStr::from_ptr(raw_ptr).to_string_lossy().trim().to_string();
                        (rt.delete_text)(raw_ptr);
                        if !txt.is_empty() {
                            let (mut x1, mut y1, mut x2, mut y2) = (0, 0, 0, 0);
                            if (rt.iter_bbox)(iter, RIL_WORD, &mut x1, &mut y1, &mut x2, &mut y2) != 0
                            {
                                let ox1 = (x1 - pad_i).clamp(0, ow_i);
                                let oy1 = (y1 - pad_i).clamp(0, oh_i);
                                let ox2 = (x2 - pad_i).clamp(0, ow_i);
                                let oy2 = (y2 - pad_i).clamp(0, oh_i);
                                if ox2 <= ox1 || oy2 <= oy1 {
                                    if (rt.iter_next)(iter, RIL_WORD) == 0 {
                                        break;
                                    }
                                    continue;
                                }
                                let nx = (ox1 as f32 / fw).clamp(0.0, 1.0);
                                let ny = (oy1 as f32 / fh).clamp(0.0, 1.0);
                                let nw = (((ox2 - ox1).max(1)) as f32 / fw).clamp(0.002, 1.0);
                                let nh = (((oy2 - oy1).max(1)) as f32 / fh).clamp(0.002, 1.0);
                                let cy = ny + nh * 0.5;
                                if let Some(last) = lines.last_mut() {
                                    if (cy - last.0).abs() <= nh.max(0.012) * 0.75 {
                                        last.1.push(txt.clone());
                                    } else {
                                        lines.push((cy, vec![txt.clone()]));
                                    }
                                } else {
                                    lines.push((cy, vec![txt.clone()]));
                                }
                                words_out.push(OcrWordBox {
                                    text: txt,
                                    norm_rect: NormRect {
                                        x: nx,
                                        y: ny,
                                        w: nw,
                                        h: nh,
                                    },
                                });
                            }
                        }
                    }
                    if (rt.iter_next)(iter, RIL_WORD) == 0 {
                        break;
                    }
                }
                (rt.iter_delete)(iter);
            }
        }

        let full_text = lines
            .into_iter()
            .map(|(_, ws)| ws.join(" "))
            .collect::<Vec<_>>()
            .join("\n");

        Ok((full_text, words_out, lang_tag.to_string()))
    }
}

#[cfg(not(windows))]
mod tess_ocr {
    use super::*;
    pub fn list_bundled_languages() -> Vec<OcrLangInfo> {
        Vec::new()
    }
    pub fn is_bundled_tag(_tag: &str) -> bool {
        false
    }
    pub fn default_bundled_tag() -> Option<&'static str> {
        None
    }
    pub fn recognize_bgra(
        _bgra: &[u8],
        _width: u32,
        _height: u32,
        _lang_tag: &str,
        _layout: Layout,
    ) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
        Err(PdfError::Other("Bundled OCR is only supported on Windows".into()))
    }
    #[allow(clippy::too_many_arguments)]
    pub fn recognize_rgb_with_dpi(
        _rgb: &[u8],
        _width: u32,
        _height: u32,
        _pad_px: u32,
        _orig_w: u32,
        _orig_h: u32,
        _dpi: u32,
        _lang_tag: &str,
        _layout: Layout,
    ) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
        Err(PdfError::Other("Bundled OCR is only supported on Windows".into()))
    }
}

#[cfg(windows)]
mod win_ocr {
    use super::*;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;

    pub fn list_ocr_languages() -> PdfResult<Vec<OcrLangInfo>> {
        crate::keep_com_alive();
        let langs = OcrEngine::AvailableRecognizerLanguages()
            .map_err(|e| PdfError::Other(format!("AvailableRecognizerLanguages failed: {e}")))?;
        let count = langs.Size().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(lang) = langs.GetAt(i) {
                let tag = lang
                    .LanguageTag()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                let display_name = lang
                    .DisplayName()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_else(|_| tag.clone());
                if tag.is_empty() {
                    continue;
                }
                let lower = tag.to_ascii_lowercase();
                let is_vietnamese = lower == "vi" || lower.starts_with("vi-");
                out.push(OcrLangInfo {
                    tag,
                    display_name,
                    is_vietnamese,
                });
            }
        }
        out.sort_by(|a, b| {
            b.is_vietnamese
                .cmp(&a.is_vietnamese)
                .then_with(|| a.display_name.cmp(&b.display_name))
        });
        Ok(out)
    }

    pub fn max_image_dimension() -> u32 {
        crate::keep_com_alive();
        OcrEngine::MaxImageDimension()
            .unwrap_or(2600)
            .clamp(512, 4096)
    }

    fn create_engine(lang_tag: Option<&str>) -> PdfResult<(OcrEngine, String)> {
        crate::keep_com_alive();
        if let Some(tag) = lang_tag.map(str::trim).filter(|s| !s.is_empty()) {
            let h = HSTRING::from(tag);
            if let Ok(lang) = Language::CreateLanguage(&h) {
                if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                    let used = engine
                        .RecognizerLanguage()
                        .and_then(|l| l.LanguageTag())
                        .map(|s| s.to_string_lossy())
                        .unwrap_or_else(|_| tag.to_string());
                    return Ok((engine, used));
                }
            }
        }

        if let Ok(engine) = OcrEngine::TryCreateFromUserProfileLanguages() {
            let used = engine
                .RecognizerLanguage()
                .and_then(|l| l.LanguageTag())
                .map(|s| s.to_string_lossy())
                .unwrap_or_else(|_| "auto".to_string());
            return Ok((engine, used));
        }

        if let Ok(langs) = OcrEngine::AvailableRecognizerLanguages() {
            let count = langs.Size().unwrap_or(0);
            for i in 0..count {
                if let Ok(lang) = langs.GetAt(i) {
                    if let Ok(engine) = OcrEngine::TryCreateFromLanguage(&lang) {
                        let used = lang
                            .LanguageTag()
                            .map(|s| s.to_string_lossy())
                            .unwrap_or_else(|_| "auto".to_string());
                        return Ok((engine, used));
                    }
                }
            }
        }

        Err(PdfError::Other(
            "No Windows OCR language pack is installed on this system".into(),
        ))
    }

    pub fn recognize_bgra(
        bgra: &[u8],
        width: u32,
        height: u32,
        lang_tag: Option<&str>,
    ) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
        let (engine, used_lang) = create_engine(lang_tag)?;

        let ibuf = CryptographicBuffer::CreateFromByteArray(bgra)
            .map_err(|e| PdfError::Other(format!("CryptographicBuffer failed: {e}")))?;
        let soft_bmp = SoftwareBitmap::CreateCopyFromBuffer(
            &ibuf,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
        )
        .map_err(|e| PdfError::Other(format!("SoftwareBitmap::CreateCopyFromBuffer failed: {e}")))?;

        let op = engine
            .RecognizeAsync(&soft_bmp)
            .map_err(|e| PdfError::Other(format!("OcrEngine::RecognizeAsync failed: {e}")))?;
        let res = op
            .join()
            .map_err(|e| PdfError::Other(format!("OcrEngine::RecognizeAsync join failed: {e}")))?;

        let _ = soft_bmp.Close();

        let fw = (width.max(1)) as f32;
        let fh = (height.max(1)) as f32;
        let mut lines_text = Vec::new();
        let mut words_out = Vec::new();

        if let Ok(lines) = res.Lines() {
            let line_count = lines.Size().unwrap_or(0);
            for li in 0..line_count {
                if let Ok(line) = lines.GetAt(li) {
                    if let Ok(lt) = line.Text() {
                        let s = lt.to_string_lossy();
                        if !s.trim().is_empty() {
                            lines_text.push(s);
                        }
                    }
                    if let Ok(words) = line.Words() {
                        let word_count = words.Size().unwrap_or(0);
                        for wi in 0..word_count {
                            if let Ok(word) = words.GetAt(wi) {
                                let wtxt = word
                                    .Text()
                                    .map(|s| s.to_string_lossy())
                                    .unwrap_or_default();
                                if wtxt.trim().is_empty() {
                                    continue;
                                }
                                if let Ok(r) = word.BoundingRect() {
                                    words_out.push(OcrWordBox {
                                        text: wtxt,
                                        norm_rect: NormRect {
                                            x: (r.X / fw).clamp(0.0, 1.0),
                                            y: (r.Y / fh).clamp(0.0, 1.0),
                                            w: (r.Width / fw).clamp(0.002, 1.0),
                                            h: (r.Height / fh).clamp(0.002, 1.0),
                                        },
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        let full_text = if !lines_text.is_empty() {
            lines_text.join("\n")
        } else {
            res.Text()
                .map(|s| s.to_string_lossy())
                .unwrap_or_default()
        };

        Ok((full_text, words_out, used_lang))
    }
}

#[cfg(not(windows))]
mod win_ocr {
    use super::*;

    pub fn list_ocr_languages() -> PdfResult<Vec<OcrLangInfo>> {
        Ok(Vec::new())
    }

    pub fn max_image_dimension() -> u32 {
        2600
    }

    pub fn recognize_bgra(
        _bgra: &[u8],
        _width: u32,
        _height: u32,
        _lang_tag: Option<&str>,
    ) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
        Err(PdfError::Other(
            "Windows OCR is only supported on Windows".into(),
        ))
    }
}

pub fn list_ocr_languages() -> PdfResult<Vec<OcrLangInfo>> {
    let mut out = tess_ocr::list_bundled_languages();
    if let Ok(win_langs) = win_ocr::list_ocr_languages() {
        for wl in win_langs {
            if !out.iter().any(|x| x.tag.eq_ignore_ascii_case(&wl.tag)) {
                out.push(wl);
            }
        }
    }
    Ok(out)
}

fn default_search_ocr_lang() -> Option<&'static str> {
    if let Some(bundled) = tess_ocr::default_bundled_tag() {
        return Some(bundled);
    }
    static CACHED: OnceLock<Option<String>> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            win_ocr::list_ocr_languages()
                .ok()
                .and_then(|langs| langs.into_iter().find(|l| l.is_vietnamese).map(|l| l.tag))
        })
        .as_deref()
}

pub fn search_ocr_max_dim() -> u32 {
    win_ocr::max_image_dimension().min(2200)
}

/// Light to the eye yet dark in one colour channel: highlighter, coloured table cells.
fn is_light_tint(px: &[u8]) -> bool {
    let (max, min) = (px[0].max(px[1]).max(px[2]), px[0].min(px[1]).min(px[2]));
    max - min >= 60 && luma(px) >= 130
}

fn luma(px: &[u8]) -> u8 {
    ((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8
}

/// Reads a page or a part of one, given with its size and padding.
///
/// Tesseract separates ink from paper in each colour channel on its own, so a highlighted line is a
/// solid block to it and its text is lost. When the picture has such places it is read once more in
/// grey, and the words standing on them are taken from that reading. The colour reading stays for
/// everything else because grey loses pale coloured text.
fn read_page(
    rgb: &[u8],
    (width, height, pad): (u32, u32, u32),
    (orig_w, orig_h): (u32, u32),
    dpi: u32,
    lang_tag: &str,
) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
    let read = |rgb: &[u8]| {
        tess_ocr::recognize_rgb_with_dpi(
            rgb, width, height, pad, orig_w, orig_h, dpi, lang_tag, Layout::Page,
        )
    };
    let mut page = read(rgb)?;
    let tinted = rgb.chunks_exact(3).filter(|px| is_light_tint(px)).count();
    if tinted * 3000 < rgb.len() / 3 {
        return Ok(page);
    }
    let grey: Vec<u8> = rgb.chunks_exact(3).flat_map(|px| [luma(px); 3]).collect();
    let (text, grey_words, lang) = read(&grey)?;
    if page.1.is_empty() {
        return Ok((text, grey_words, lang));
    }
    let (w, h) = (width as usize, height as usize);
    let to_px = |v: f32, size: u32, max: usize| ((v * size as f32) as usize + pad as usize).min(max);
    let on_tint = |word: &OcrWordBox| {
        let b = &word.norm_rect;
        let (x0, x1) = (to_px(b.x, orig_w, w), to_px(b.x + b.w, orig_w, w));
        let (y0, y1) = (to_px(b.y, orig_h, h), to_px(b.y + b.h, orig_h, h));
        let tint: usize = (y0..y1)
            .map(|y| {
                let row = &rgb[(y * w + x0) * 3..(y * w + x1.max(x0)) * 3];
                row.chunks_exact(3).filter(|px| is_light_tint(px)).count()
            })
            .sum();
        tint * 5 >= (x1 - x0.min(x1)) * (y1 - y0) * 2
    };
    let same_place = |a: &OcrWordBox, b: &OcrWordBox| overlap_share(&a.norm_rect, &b.norm_rect) >= 0.3;
    let grey_words: Vec<(OcrWordBox, bool)> =
        grey_words.into_iter().map(|word| (word.clone(), on_tint(&word))).collect();
    page.1.retain(|word| !grey_words.iter().any(|(g, tint)| *tint && same_place(word, g)));
    // Words are kept in reading order: each new one follows the word read before it.
    let mut at = 0;
    for (word, tint) in grey_words {
        if tint {
            page.1.insert(at, word);
            at += 1;
        } else if let Some(i) = page.1.iter().position(|w| same_place(w, &word)) {
            at = i + 1;
        }
    }
    Ok(page)
}

fn recognize_bgra_dispatch(
    bgra: &[u8],
    width: u32,
    height: u32,
    lang_tag: Option<&str>,
) -> PdfResult<(String, Vec<OcrWordBox>, String)> {
    let trimmed = lang_tag.map(str::trim).filter(|s| !s.is_empty());
    if let Some(tag) = trimmed {
        if tess_ocr::is_bundled_tag(tag) {
            if let Ok(res) = tess_ocr::recognize_bgra(bgra, width, height, tag) {
                return Ok(res);
            }
        }
    } else if let Some(default_tag) = tess_ocr::default_bundled_tag() {
        if let Ok(res) = tess_ocr::recognize_bgra(bgra, width, height, default_tag) {
            return Ok(res);
        }
    }
    win_ocr::recognize_bgra(bgra, width, height, trimmed)
}

pub fn recognize_bgra_words(
    bgra: &[u8],
    width: u32,
    height: u32,
    lang_tag: Option<&str>,
) -> PdfResult<Vec<OcrWordBox>> {
    let chosen_lang: Option<&str> = match lang_tag {
        Some(t) => Some(t),
        None => default_search_ocr_lang(),
    };
    let (_text, words, _used) = recognize_bgra_dispatch(bgra, width, height, chosen_lang)?;
    Ok(words)
}

pub fn recognize_page_words(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    lang_tag: Option<&str>,
) -> PdfResult<Vec<OcrWordBox>> {
    let max_dim = search_ocr_max_dim();
    let scale_150dpi = 150.0f32 / 72.0f32;
    let (w, h, bgra) = render_page_bgra(api, doc, page_index, scale_150dpi, max_dim)?;
    recognize_bgra_words(&bgra, w, h, lang_tag)
}

/// Default rendering DPI for on-demand image text selection (benchmarked against 150 dpi search).
pub(crate) const IMAGE_SELECT_DEFAULT_DPI: f32 = 200.0;
const IMAGE_SELECT_MAX_DPI: f32 = 360.0;
/// Minimum visible side length in PDF points for an image to be eligible for text recognition
/// (skips tiny icons and logos).
const MIN_IMAGE_OCR_SIDE_PT: f32 = 40.0;

#[derive(Debug, Clone, Copy)]
struct ImageOcrRegion {
    vis_norm: NormRect,
    native_dpi: f32,
}

fn image_select_max_dim() -> u32 {
    if tess_ocr::default_bundled_tag().is_some() {
        3200
    } else {
        win_ocr::max_image_dimension().min(2600)
    }
}

fn apply_fs_matrix(m: &FsMatrix, x: f32, y: f32) -> (f32, f32) {
    (m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f)
}

fn unit_square_pdf_bounds(m: &FsMatrix) -> [f32; 4] {
    let corners = [(0.0f32, 0.0f32), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
        .map(|(u, v)| apply_fs_matrix(m, u, v));
    let min_x = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
    let min_y = corners.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let max_x = corners.iter().map(|c| c.0).fold(f32::NEG_INFINITY, f32::max);
    let max_y = corners.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max);
    [min_x, min_y, max_x, max_y]
}

fn intersect_pdf_boxes(a: [f32; 4], b: [f32; 4]) -> Option<[f32; 4]> {
    let l = a[0].max(b[0]);
    let bot = a[1].max(b[1]);
    let r = a[2].min(b[2]);
    let top = a[3].min(b[3]);
    if r > l + 0.25 && top > bot + 0.25 {
        Some([l, bot, r, top])
    } else {
        None
    }
}

fn intersect_object_clip_path(
    api: &PdfiumApi,
    obj: FpdfPageObject,
    parent_ctm: &FsMatrix,
    mut bounds: [f32; 4],
) -> Option<[f32; 4]> {
    let (Some(get_clip), Some(count_paths), Some(count_segs), Some(get_seg), Some(get_pt)) = (
        api.fpdf_page_obj_get_clip_path,
        api.fpdf_clip_path_count_paths,
        api.fpdf_clip_path_count_path_segments,
        api.fpdf_clip_path_get_path_segment,
        api.fpdf_path_segment_get_point,
    ) else {
        return Some(bounds);
    };
    let cp = unsafe { get_clip(obj) };
    if cp.is_null() {
        return Some(bounds);
    }
    let n_paths = unsafe { count_paths(cp) };
    if n_paths <= 0 {
        return Some(bounds);
    }
    for pi in 0..n_paths {
        let n_segs = unsafe { count_segs(cp, pi) };
        if n_segs <= 0 {
            continue;
        }
        let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
        let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
        for si in 0..n_segs {
            let seg = unsafe { get_seg(cp, pi, si) };
            if seg.is_null() {
                continue;
            }
            let (mut px, mut py): (c_float, c_float) = (0.0, 0.0);
            if unsafe { get_pt(seg, &mut px, &mut py) } != 0 {
                let (tx, ty) = apply_fs_matrix(parent_ctm, px, py);
                min_x = min_x.min(tx);
                min_y = min_y.min(ty);
                max_x = max_x.max(tx);
                max_y = max_y.max(ty);
            }
        }
        if min_x.is_finite() && min_y.is_finite() && max_x > min_x && max_y > min_y {
            bounds = intersect_pdf_boxes(bounds, [min_x, min_y, max_x, max_y])?;
        }
    }
    Some(bounds)
}

struct ImageScanCtx<'a> {
    api: &'a PdfiumApi,
    geom: &'a PageGeometry,
    disp_w: f32,
    disp_h: f32,
}

fn collect_image_regions_recursive(
    ctx: &ImageScanCtx<'_>,
    obj: FpdfPageObject,
    parent_ctm: &FsMatrix,
    clip_box: [f32; 4],
    depth: usize,
    out: &mut Vec<ImageOcrRegion>,
) {
    let api = ctx.api;
    let geom = ctx.geom;
    let disp_w = ctx.disp_w;
    let disp_h = ctx.disp_h;
    if obj.is_null() || depth > 8 {
        return;
    }
    let otype = unsafe { (api.fpdf_page_obj_get_type)(obj) };
    let identity = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    if otype == FPDF_PAGEOBJ_IMAGE {
        let mut own = identity;
        let has_mat = unsafe { (api.fpdf_page_obj_get_matrix)(obj, &mut own) } != 0;
        let eff = if has_mat {
            mul_fs_matrix(parent_ctm, &own)
        } else {
            *parent_ctm
        };

        let raw_bounds = if depth == 0 {
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0 {
                [l.min(r), b.min(t), l.max(r), b.max(t)]
            } else {
                unit_square_pdf_bounds(&eff)
            }
        } else {
            unit_square_pdf_bounds(&eff)
        };

        let Some(clipped) = intersect_pdf_boxes(raw_bounds, clip_box)
            .and_then(|b| intersect_object_clip_path(api, obj, parent_ctm, b))
        else {
            return;
        };

        let Some(nr_raw) = geom.pdf_rect_to_norm_ui_unclamped(clipped) else {
            return;
        };
        let x0 = nr_raw.x.clamp(0.0, 1.0);
        let y0 = nr_raw.y.clamp(0.0, 1.0);
        let x1 = (nr_raw.x + nr_raw.w).clamp(x0, 1.0);
        let y1 = (nr_raw.y + nr_raw.h).clamp(y0, 1.0);
        let vis_norm = NormRect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
        let vis_w_pt = vis_norm.w * disp_w;
        let vis_h_pt = vis_norm.h * disp_h;
        if vis_w_pt < MIN_IMAGE_OCR_SIDE_PT || vis_h_pt < MIN_IMAGE_OCR_SIDE_PT {
            return;
        }

        let (mut px_w, mut px_h): (c_uint, c_uint) = (0, 0);
        let native_dpi = if unsafe { (api.fpdf_image_obj_get_image_pixel_size)(obj, &mut px_w, &mut px_h) }
            != 0
            && px_w > 0
            && px_h > 0
        {
            let u_pt = eff.a.hypot(eff.b).max(1.0);
            let v_pt = eff.c.hypot(eff.d).max(1.0);
            let dpi_u = (px_w as f32) * 72.0 / u_pt;
            let dpi_v = (px_h as f32) * 72.0 / v_pt;
            dpi_u.max(dpi_v)
        } else {
            0.0
        };

        out.push(ImageOcrRegion {
            vis_norm,
            native_dpi,
        });
        return;
    }

    if otype == FPDF_PAGEOBJ_FORM {
        let (Some(count_fn), Some(get_fn)) =
            (api.fpdf_form_obj_count_objects, api.fpdf_form_obj_get_object)
        else {
            return;
        };
        let mut own = identity;
        if unsafe { (api.fpdf_page_obj_get_matrix)(obj, &mut own) } == 0 {
            return;
        }
        let Some(form_clip) = intersect_object_clip_path(api, obj, parent_ctm, clip_box) else {
            return;
        };
        let total = mul_fs_matrix(parent_ctm, &own);
        let n = unsafe { count_fn(obj) }.max(0) as c_ulong;
        for ci in 0..n {
            let child = unsafe { get_fn(obj, ci) };
            collect_image_regions_recursive(ctx, child, &total, form_clip, depth + 1, out);
        }
    }
}

fn merge_overlapping_image_regions(
    mut regions: Vec<ImageOcrRegion>,
    disp_w: f32,
    disp_h: f32,
) -> Vec<ImageOcrRegion> {
    if regions.len() <= 1 {
        return regions;
    }
    let tol_x = (2.0 / disp_w.max(1.0)).min(0.005);
    let tol_y = (2.0 / disp_h.max(1.0)).min(0.005);
    let mut changed = true;
    while changed && regions.len() > 1 {
        changed = false;
        let mut i = 0;
        while i < regions.len() {
            let mut j = i + 1;
            while j < regions.len() {
                let a = regions[i].vis_norm;
                let b = regions[j].vis_norm;
                let overlap_x = a.x <= b.x + b.w + tol_x && b.x <= a.x + a.w + tol_x;
                let overlap_y = a.y <= b.y + b.h + tol_y && b.y <= a.y + a.h + tol_y;
                if overlap_x && overlap_y {
                    let x0 = a.x.min(b.x);
                    let y0 = a.y.min(b.y);
                    let x1 = (a.x + a.w).max(b.x + b.w);
                    let y1 = (a.y + a.h).max(b.y + b.h);
                    regions[i] = ImageOcrRegion {
                        vis_norm: NormRect {
                            x: x0,
                            y: y0,
                            w: x1 - x0,
                            h: y1 - y0,
                        },
                        native_dpi: regions[i].native_dpi.max(regions[j].native_dpi),
                    };
                    regions.remove(j);
                    changed = true;
                } else {
                    j += 1;
                }
            }
            i += 1;
        }
    }
    regions
}

/// Collect normalized boxes of invisible (`render mode 3`) non-whitespace characters already
/// present on the page (e.g. a previously embedded OCR text layer).
fn collect_invisible_text_rects(
    api: &PdfiumApi,
    page: &OwnedPage,
    geom: &PageGeometry,
    text_page: FpdfTextPage,
    native_text: &str,
    native_rects: &[[f32; 4]],
) -> Vec<[f32; 4]> {
    let mut out = Vec::new();
    // Prefer exact character-level check via FPDFText_GetTextObject (handles top-level and Form text)
    if !text_page.is_null() {
        if let Some(get_text_obj) = api.fpdf_text_get_text_object {
            let total = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0) as usize;
            let mut char_idx = 0usize;
            for (ch, &rect) in native_text.chars().zip(native_rects.iter()) {
                if char_idx >= total {
                    break;
                }
                if !ch.is_whitespace() && rect[2] > 1e-6 && rect[3] > 1e-6 {
                    let tobj = unsafe { get_text_obj(text_page, char_idx as c_int) };
                    if !tobj.is_null()
                        && unsafe { (api.fpdf_text_obj_get_text_render_mode)(tobj) }
                            == FPDF_TEXTRENDERMODE_INVISIBLE
                    {
                        out.push(rect);
                    }
                }
                char_idx += if ch as u32 > 0xFFFF { 2 } else { 1 };
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    // Fallback: walk page text objects directly if FPDFText_GetTextObject is unavailable or skipped chars
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
    for i in 0..count {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
        if obj.is_null() || unsafe { (api.fpdf_page_obj_get_type)(obj) } != FPDF_PAGEOBJ_TEXT {
            continue;
        }
        if unsafe { (api.fpdf_text_obj_get_text_render_mode)(obj) } != FPDF_TEXTRENDERMODE_INVISIBLE {
            continue;
        }
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0 {
            if let Some(nr) = geom.pdf_rect_to_norm_ui_unclamped([l, b, r, t]) {
                // Push 3 points inside object bounds so a single multi-char invisible text object
                // counts as an embedded OCR layer for its enclosing image region.
                out.push([nr.x, nr.y, nr.w, nr.h]);
                out.push([nr.x, nr.y, nr.w, nr.h]);
                out.push([nr.x, nr.y, nr.w, nr.h]);
            }
        }
    }
    out
}

fn region_has_embedded_ocr_layer(region: NormRect, invisible_rects: &[[f32; 4]]) -> bool {
    if invisible_rects.is_empty() {
        return false;
    }
    let rx0 = region.x;
    let ry0 = region.y;
    let rx1 = region.x + region.w;
    let ry1 = region.y + region.h;
    let mut hits = 0usize;
    for r in invisible_rects {
        let cx = r[0] + r[2] * 0.5;
        let cy = r[1] + r[3] * 0.5;
        if cx >= rx0 - 0.01 && cx <= rx1 + 0.01 && cy >= ry0 - 0.01 && cy <= ry1 + 0.01 {
            hits += 1;
            if hits >= 3 {
                return true;
            }
        }
    }
    false
}

fn collect_unrecognized_image_regions(
    api: &PdfiumApi,
    page: &OwnedPage,
    geom: &PageGeometry,
    text_page: FpdfTextPage,
    native_text: &str,
    native_rects: &[[f32; 4]],
) -> Vec<ImageOcrRegion> {
    let (disp_w, disp_h) = geom.display_size();
    let [vl, vb, vr, vt] = geom.visible_box();
    let clip_box = [vl.min(vr), vb.min(vt), vl.max(vr), vb.max(vt)];
    let identity = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    let mut raw_regions = Vec::new();
    let scan_ctx = ImageScanCtx {
        api,
        geom,
        disp_w,
        disp_h,
    };
    let obj_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
    for i in 0..obj_count {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
        collect_image_regions_recursive(&scan_ctx, obj, &identity, clip_box, 0, &mut raw_regions);
    }
    if raw_regions.is_empty() {
        return Vec::new();
    }

    let merged = merge_overlapping_image_regions(raw_regions, disp_w, disp_h);
    let invisible_rects =
        collect_invisible_text_rects(api, page, geom, text_page, native_text, native_rects);

    merged
        .into_iter()
        .filter(|reg| !region_has_embedded_ocr_layer(reg.vis_norm, &invisible_rects))
        .collect()
}

/// Fast O(objects) check used by `build_page_text_map` to tell the viewer whether background
/// image-text recognition should be scheduled on this page.
pub(crate) fn page_has_unrecognized_images(
    api: &PdfiumApi,
    page: &OwnedPage,
    geom: &PageGeometry,
    text_page: FpdfTextPage,
    native_text: &str,
    native_rects: &[[f32; 4]],
) -> bool {
    !collect_unrecognized_image_regions(api, page, geom, text_page, native_text, native_rects)
        .is_empty()
}

pub(crate) struct RenderedOcrTile {
    /// Actual normalized sub-region on the visual page represented by `bgra`.
    pub tile_norm: NormRect,
    /// Visible image clipping frame on the visual page; words outside this frame are dropped.
    pub clip_norm: Option<NormRect>,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub pad_border: bool,
    pub bgra: Vec<u8>,
}

pub(crate) struct ImageOcrPrepared {
    pub native_tm: PageTextMap,
    pub disp_w: f32,
    pub disp_h: f32,
    pub tiles: Vec<RenderedOcrTile>,
}

/// Step 1 (runs under `PDFIUM_LOCK`): inspect page for unrecognized image regions (>= 40 pt,
/// excluding regions with an existing `3 Tr` layer) and rasterize only what needs OCR.
pub(crate) fn prepare_page_image_ocr_payload(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    base_dpi: f32,
) -> PdfResult<ImageOcrPrepared> {
    let mut native_tm = crate::render::get_page_text_map(api, doc, page_index)?;
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let (disp_w, disp_h) = geom.display_size();

    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    let regions = collect_unrecognized_image_regions(
        api,
        &page,
        &geom,
        text_page,
        &native_tm.text,
        &native_tm.rects,
    );
    if !text_page.is_null() {
        unsafe { (api.fpdf_text_close_page)(text_page) };
    }
    drop(page);

    native_tm.has_unrecognized_images = false;
    if regions.is_empty() {
        return Ok(ImageOcrPrepared {
            native_tm,
            disp_w,
            disp_h,
            tiles: Vec::new(),
        });
    }

    let max_dim = image_select_max_dim();
    let whole_page = crate::search::page_needs_ocr(api, doc, page_index, &native_tm.text);
    let mut tiles = Vec::new();

    if whole_page {
        // For full-page scanned images, honor base_dpi (and bump moderately if a single
        // small-page screenshot has higher native DPI, still bounded by IMAGE_SELECT_MAX_DPI).
        let eff_dpi = base_dpi.clamp(72.0, IMAGE_SELECT_MAX_DPI);
        let scale = eff_dpi / 72.0;
        let (w, h, bgra) =
            render_page_bgra_without_text(api, doc, page_index, scale, max_dim)?;
        let actual_dpi = ((w as f32 * 72.0 / disp_w.max(1.0))
            .max(h as f32 * 72.0 / disp_h.max(1.0)))
        .round()
        .clamp(72.0, 600.0) as u32;
        tiles.push(RenderedOcrTile {
            tile_norm: NormRect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            clip_norm: None,
            width: w,
            height: h,
            dpi: actual_dpi,
            pad_border: false,
            bgra,
        });
    } else {
        for reg in regions.into_iter().take(12) {
            let desired_dpi = if reg.native_dpi > 1.0 {
                reg.native_dpi.clamp(base_dpi, IMAGE_SELECT_MAX_DPI)
            } else {
                base_dpi.clamp(72.0, IMAGE_SELECT_MAX_DPI)
            };
            let (actual_norm, tw, th, bgra) = render_page_region_bgra_without_text(
                api,
                doc,
                page_index,
                reg.vis_norm,
                desired_dpi,
                max_dim,
            )?;
            let actual_dpi = ((tw as f32 * 72.0 / (actual_norm.w * disp_w).max(1.0))
                .max(th as f32 * 72.0 / (actual_norm.h * disp_h).max(1.0)))
            .round()
            .clamp(72.0, 600.0) as u32;
            tiles.push(RenderedOcrTile {
                tile_norm: actual_norm,
                clip_norm: Some(reg.vis_norm),
                width: tw,
                height: th,
                dpi: actual_dpi,
                pad_border: true,
                bgra,
            });
        }
    }

    Ok(ImageOcrPrepared {
        native_tm,
        disp_w,
        disp_h,
        tiles,
    })
}

/// Convert BGRA to RGB, invert when the background is predominantly dark (white-on-dark text),
/// and optionally add a uniform edge-matched border padding so text touching crop borders is not
/// clipped by Tesseract.
fn prepare_rgb_for_image_text(
    bgra: &[u8],
    width: u32,
    height: u32,
    pad_border: bool,
) -> (Vec<u8>, u32, u32, u32) {
    let w = width as usize;
    let h = height as usize;
    let px_count = w.saturating_mul(h);
    if px_count == 0 || bgra.len() < px_count * 4 {
        return (Vec::new(), 0, 0, 0);
    }

    let mut rgb = Vec::with_capacity(px_count * 3);
    let mut sampled = 0usize;
    let mut dark_cnt = 0usize;
    let mut bright_cnt = 0usize;
    for (idx, px) in bgra[..px_count * 4].as_chunks::<4>().0.iter().enumerate() {
        let r = px[2];
        let g = px[1];
        let b = px[0];
        rgb.push(r);
        rgb.push(g);
        rgb.push(b);
        if idx % 4 == 0 {
            let luma = ((77u32 * r as u32 + 150u32 * g as u32 + 29u32 * b as u32) >> 8) as u8;
            sampled += 1;
            if luma < 110 {
                dark_cnt += 1;
            } else if luma > 155 {
                bright_cnt += 1;
            }
        }
    }

    // White/light text on dark background: invert into crisp dark text on light background.
    if sampled > 0 && dark_cnt * 100 >= sampled * 55 && bright_cnt * 1000 >= sampled * 3 {
        for v in &mut rgb {
            *v = 255 - *v;
        }
    }

    if !pad_border {
        return (rgb, width, height, 0);
    }

    // Sample median border color along top/bottom/left/right edges
    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();
    let step_x = (w / 32).max(1);
    let step_y = (h / 32).max(1);
    for x in (0..w).step_by(step_x) {
        for y in [0, h.saturating_sub(1)] {
            let off = (y * w + x) * 3;
            rs.push(rgb[off]);
            gs.push(rgb[off + 1]);
            bs.push(rgb[off + 2]);
        }
    }
    for y in (0..h).step_by(step_y) {
        for x in [0, w.saturating_sub(1)] {
            let off = (y * w + x) * 3;
            rs.push(rgb[off]);
            gs.push(rgb[off + 1]);
            bs.push(rgb[off + 2]);
        }
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let bg = if !rs.is_empty() {
        [rs[rs.len() / 2], gs[gs.len() / 2], bs[bs.len() / 2]]
    } else {
        [255, 255, 255]
    };

    let pad = 12usize;
    let nw = w + pad * 2;
    let nh = h + pad * 2;
    let mut padded = Vec::with_capacity(nw * nh * 3);
    for _ in 0..(nw * nh) {
        padded.extend_from_slice(&bg);
    }
    for y in 0..h {
        let src_start = y * w * 3;
        let dst_start = ((y + pad) * nw + pad) * 3;
        padded[dst_start..dst_start + w * 3].copy_from_slice(&rgb[src_start..src_start + w * 3]);
    }
    (padded, nw as u32, nh as u32, pad as u32)
}

/// Sliding maximum (`grow`) or minimum along one line, window `2 * r + 1`.
fn slide_extreme(line: &[u8], r: usize, grow: bool, out: &mut [u8]) {
    let n = line.len();
    let beats = |a: u8, b: u8| if grow { a >= b } else { a <= b };
    let mut queue = std::collections::VecDeque::<usize>::with_capacity(2 * r + 2);
    for i in 0..n + r {
        if i < n {
            while queue.back().is_some_and(|&j| beats(line[i], line[j])) {
                queue.pop_back();
            }
            queue.push_back(i);
        }
        if i >= r {
            let at = i - r;
            while queue.front().is_some_and(|&j| j + r < at) {
                queue.pop_front();
            }
            out[at] = queue.front().map_or(line[at], |&j| line[j]);
        }
    }
}

/// Runs `line_op(line, out)` over every row, then over every column.
fn for_rows_and_columns(plane: &mut [u8], w: usize, h: usize, line_op: impl Fn(&[u8], &mut [u8])) {
    let mut line = vec![0u8; h];
    let mut out = vec![0u8; w.max(h)];
    for row in plane.chunks_exact_mut(w) {
        line_op(row, &mut out[..w]);
        row.copy_from_slice(&out[..w]);
    }
    for x in 0..w {
        for y in 0..h {
            line[y] = plane[y * w + x];
        }
        line_op(&line, &mut out[..h]);
        for y in 0..h {
            plane[y * w + x] = out[y];
        }
    }
}

fn box_blur_line(line: &[u8], r: usize, out: &mut [u8]) {
    let n = line.len();
    let mut sum: u32 = line.iter().take(r).map(|&v| u32::from(v)).sum();
    for i in 0..n {
        if i + r < n {
            sum += u32::from(line[i + r]);
        }
        if i > r {
            sum -= u32::from(line[i - r - 1]);
        }
        let count = (i + r).min(n - 1) - i.saturating_sub(r) + 1;
        out[i] = (sum / count as u32) as u8;
    }
}

/// How dark the ink of thin strokes is at each pixel, and whether it is coloured ink.
struct StrokeInk {
    strength: Vec<u8>,
    coloured: Vec<bool>,
}

/// Keeps a page full of coloured lines from taking much longer than the page itself.
const MAX_COLOURED_LINES: usize = 80;

/// Contrast from which a pixel counts as ink.
const INK_MIN: u8 = 60;

/// `None` when the picture has no coloured strokes worth a look.
fn find_coloured_strokes(rgb: &[u8], w: usize, h: usize, dpi: f32) -> Option<StrokeInk> {
    let vivid = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|p| p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) >= 60)
        .count();
    if vivid * 10_000 < w * h {
        return None;
    }
    // Wider than the strokes of ordinary text, narrower than the areas it is printed on.
    let r = ((dpi * 0.05).round() as usize).clamp(4, 18);
    let mut strength = vec![0u8; w * h];
    let drops: Vec<Vec<u8>> = (0..3)
        .map(|c| {
            let channel: Vec<u8> = rgb.iter().skip(c).step_by(3).copied().collect();
            // Closing: grow the light parts over thin dark ones, then shrink them back.
            let mut paper = channel.clone();
            for grow in [true, false] {
                for_rows_and_columns(&mut paper, w, h, |line, out| slide_extreme(line, r, grow, out));
            }
            let mut drop: Vec<u8> = paper.iter().zip(&channel).map(|(p, v)| p.saturating_sub(*v)).collect();
            for (s, d) in strength.iter_mut().zip(&drop) {
                *s = (*s).max(*d);
            }
            // Averaged over a stroke, the colour fringes of screen fonts cancel out.
            for_rows_and_columns(&mut drop, w, h, |line, out| box_blur_line(line, r, out));
            drop
        })
        .collect();
    let mut coloured: Vec<u8> = (0..w * h)
        .map(|i| {
            let (a, b, c) = (drops[0][i], drops[1][i], drops[2][i]);
            let (hi, lo) = (a.max(b).max(c), a.min(b).min(c));
            u8::from(hi >= 12 && u32::from(hi - lo) * 10 >= u32::from(hi) * 3)
        })
        .collect();
    // Picture compression washes the colour out of parts of a stroke.
    for_rows_and_columns(&mut coloured, w, h, |line, out| slide_extreme(line, r / 2 + 1, true, out));
    // Frames and rules would only disturb the layout analysis.
    let longest_stroke = (dpi * 0.35).max(24.0) as usize;
    let mut rules = vec![0u8; w * h];
    for (len, steps, step, line_step) in [(w, h, 1, w), (h, w, w, 1)] {
        for k in 0..steps {
            let mut run = 0usize;
            for i in 0..=len {
                let at = k * line_step + i * step;
                if i < len && strength[at] >= INK_MIN && coloured[at] == 1 {
                    run += 1;
                    continue;
                }
                if run > longest_stroke {
                    for back in 1..=run {
                        rules[at - back * step] = 1;
                    }
                }
                run = 0;
            }
        }
    }
    for_rows_and_columns(&mut rules, w, h, |line, out| slide_extreme(line, 2, true, out));
    let coloured: Vec<bool> = coloured.iter().zip(&rules).map(|(&c, &rule)| c == 1 && rule == 0).collect();
    let found = coloured.iter().zip(&strength).filter(|(&c, &s)| c && s >= INK_MIN).count();
    (found * 20_000 >= w * h).then_some(StrokeInk { strength, coloured })
}

impl StrokeInk {
    /// Boxes (left, top, right, bottom in pixels) around runs of coloured ink that can be a line of text.
    fn lines(&self, w: usize, h: usize, dpi: f32) -> Vec<[usize; 4]> {
        let mut grown: Vec<u8> = (0..w * h)
            .map(|i| u8::from(self.coloured[i] && self.strength[i] >= INK_MIN))
            .collect();
        // Joins the letters of a line, not the cells of a table.
        let (across, down) = ((dpi * 0.06) as usize, (dpi * 0.015) as usize);
        let (mut line, mut out) = (vec![0u8; w.max(h)], vec![0u8; w.max(h)]);
        for row in grown.chunks_exact_mut(w) {
            slide_extreme(row, across, true, &mut out[..w]);
            row.copy_from_slice(&out[..w]);
        }
        for x in 0..w {
            for y in 0..h {
                line[y] = grown[y * w + x];
            }
            slide_extreme(&line[..h], down, true, &mut out[..h]);
            for y in 0..h {
                grown[y * w + x] = out[y];
            }
        }
        let mut boxes = Vec::new();
        let mut stack = Vec::new();
        for start in 0..w * h {
            if grown[start] != 1 {
                continue;
            }
            let mut b = [w, h, 0, 0];
            grown[start] = 2;
            stack.push(start);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                b = [b[0].min(x), b[1].min(y), b[2].max(x + 1), b[3].max(y + 1)];
                let near = [
                    (x > 0).then(|| i - 1),
                    (x + 1 < w).then(|| i + 1),
                    (y > 0).then(|| i - w),
                    (y + 1 < h).then(|| i + w),
                ];
                for n in near.into_iter().flatten() {
                    if grown[n] == 1 {
                        grown[n] = 2;
                        stack.push(n);
                    }
                }
            }
            let (bw, bh) = ((b[2] - b[0]) as f32 / dpi, (b[3] - b[1]) as f32 / dpi);
            // Taller shapes are stamps, signatures and drawings.
            if (0.06..0.5).contains(&bh) && bw >= bh {
                boxes.push(b);
            }
        }
        boxes
    }

    /// Black on white, with nothing but the coloured strokes inside `b` and a white margin.
    fn cut_out(&self, w: usize, b: [usize; 4], margin: usize) -> (Vec<u8>, usize, usize) {
        let (cw, ch) = (b[2] - b[0] + 2 * margin, b[3] - b[1] + 2 * margin);
        let mut rgb = vec![255u8; cw * ch * 3];
        for y in b[1]..b[3] {
            for x in b[0]..b[2] {
                let i = y * w + x;
                if self.coloured[i] {
                    let v = 255 - (u16::from(self.strength[i]) * 3 / 2).min(255) as u8;
                    let at = ((y - b[1] + margin) * cw + x - b[0] + margin) * 3;
                    rgb[at..at + 3].fill(v);
                }
            }
        }
        (rgb, cw, ch)
    }

    /// Whether most of the ink inside a word box (in pixels) is coloured.
    fn mostly_coloured(&self, w: usize, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> bool {
        let (mut ink, mut coloured) = (0usize, 0usize);
        for row in y {
            for i in row * w + x.start..row * w + x.end {
                if self.strength[i] >= INK_MIN {
                    ink += 1;
                    coloured += usize::from(self.coloured[i]);
                }
            }
        }
        ink > 0 && coloured * 10 >= ink * 6
    }
}

fn overlap_share(a: &NormRect, b: &NormRect) -> f32 {
    let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
    let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
    if w <= 0.0 || h <= 0.0 {
        return 0.0;
    }
    w * h / (a.w * a.h).min(b.w * b.h).max(1e-9)
}

/// How much of the width of `line` is covered by words on it.
fn share_of_width_read(line: &NormRect, words: &[OcrWordBox]) -> f32 {
    let mut spans: Vec<(f32, f32)> = words
        .iter()
        .map(|w| &w.norm_rect)
        .filter(|r| {
            let shared = (r.y + r.h).min(line.y + line.h) - r.y.max(line.y);
            shared > 0.3 * r.h.min(line.h)
        })
        .map(|r| (r.x.max(line.x), (r.x + r.w).min(line.x + line.w)))
        .filter(|(from, to)| to > from)
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut covered, mut end) = (0.0, line.x);
    for (from, to) in spans {
        covered += (to - from.max(end)).max(0.0);
        end = end.max(to);
    }
    covered / line.w.max(1e-9)
}

/// Reads coloured text, such as light blue links on white, a second time on its own. The engine
/// thresholds colour channels one by one, so pale coloured strokes break up or vanish next to black
/// text. Only lines the first reading mostly missed are read again, and its other words stay.
fn reread_coloured_words(
    rgb: &[u8],
    (pw, ph, pad): (u32, u32, u32),
    tile: &RenderedOcrTile,
    tag: &str,
    words: &mut Vec<OcrWordBox>,
) -> PdfResult<()> {
    let (w, h) = (pw as usize, ph as usize);
    let Some(ink) = find_coloured_strokes(rgb, w, h, tile.dpi as f32) else {
        return Ok(());
    };
    let margin = (tile.dpi as usize / 16).max(6);
    let (tw, th) = (tile.width.max(1) as f32, tile.height.max(1) as f32);
    let mut missed = ink.lines(w, h, tile.dpi as f32);
    missed.retain(|&[left, top, right, bottom]| {
        let to_tile = |v: usize, size: f32| (v as f32 - pad as f32) / size;
        let line = NormRect {
            x: to_tile(left, tw),
            y: to_tile(top, th),
            w: (right - left) as f32 / tw,
            h: (bottom - top) as f32 / th,
        };
        share_of_width_read(&line, words) < 0.8
    });
    let mut coloured_words = Vec::new();
    for b in missed.into_iter().take(MAX_COLOURED_LINES) {
        let (cut, cw, ch) = ink.cut_out(w, b, margin);
        let (cwu, chu) = (cw as u32, ch as u32);
        let read = |layout| {
            tess_ocr::recognize_rgb_with_dpi(&cut, cwu, chu, 0, cwu, chu, tile.dpi, tag, layout)
                .map(|(_, line, _)| line)
        };
        let mut line = read(Layout::Line)?;
        if line.is_empty() {
            // The engine sometimes takes a lone line of digits for no text at all.
            line = read(Layout::RawLine)?;
        }
        // From the cut-out back to the tile: undo its margin and the padding of the tile.
        let (dx, dy) = (
            b[0] as f32 - margin as f32 - pad as f32,
            b[1] as f32 - margin as f32 - pad as f32,
        );
        coloured_words.extend(line.into_iter().map(|mut word| {
            let n = word.norm_rect;
            word.norm_rect = NormRect {
                x: ((n.x * cw as f32 + dx) / tw).clamp(0.0, 1.0),
                y: ((n.y * ch as f32 + dy) / th).clamp(0.0, 1.0),
                w: n.w * cw as f32 / tw,
                h: n.h * ch as f32 / th,
            };
            word
        }));
    }
    let is_coloured = |b: &NormRect| {
        let to_px = |v: f32, size: u32, max: usize| ((v * size as f32) as usize + pad as usize).min(max);
        ink.mostly_coloured(
            w,
            to_px(b.x, tile.width, w)..to_px(b.x + b.w, tile.width, w),
            to_px(b.y, tile.height, h)..to_px(b.y + b.h, tile.height, h),
        )
    };
    let found: Vec<OcrWordBox> = coloured_words
        .into_iter()
        .filter(|c| c.text.chars().filter(|ch| ch.is_alphanumeric()).count() >= 2)
        .filter(|c| is_coloured(&c.norm_rect))
        .filter(|c| {
            // Black text under a stamp or a signature keeps its first reading.
            words.iter().all(|w| overlap_share(&w.norm_rect, &c.norm_rect) < 0.3 || is_coloured(&w.norm_rect))
        })
        .collect();
    words.retain(|w| found.iter().all(|c| overlap_share(&w.norm_rect, &c.norm_rect) < 0.3));
    words.extend(found);
    Ok(())
}

fn recognize_tile_words_for_image_text(tile: &RenderedOcrTile) -> PdfResult<Vec<OcrWordBox>> {
    let (rgb, pw, ph, pad) =
        prepare_rgb_for_image_text(&tile.bgra, tile.width, tile.height, tile.pad_border);
    if pw == 0 || ph == 0 {
        return Ok(Vec::new());
    }
    if let Some(tag) = tess_ocr::default_bundled_tag() {
        let (_, mut words, _) =
            read_page(&rgb, (pw, ph, pad), (tile.width, tile.height), tile.dpi, tag)?;
        reread_coloured_words(&rgb, (pw, ph, pad), tile, tag, &mut words)?;
        return Ok(words);
    }

    // Fallback to Windows WinRT OCR when bundled Tesseract is absent
    let mut bgra_prep = Vec::with_capacity((pw as usize) * (ph as usize) * 4);
    for px in rgb.as_chunks::<3>().0 {
        bgra_prep.push(px[2]);
        bgra_prep.push(px[1]);
        bgra_prep.push(px[0]);
        bgra_prep.push(255);
    }
    let (_, mut words, _) =
        win_ocr::recognize_bgra(&bgra_prep, pw, ph, default_search_ocr_lang())?;
    if pad > 0 {
        let pad_f = pad as f32;
        let pw_f = pw as f32;
        let ph_f = ph as f32;
        let ow_f = tile.width.max(1) as f32;
        let oh_f = tile.height.max(1) as f32;
        words.retain_mut(|wb| {
            let x1 = (wb.norm_rect.x * pw_f - pad_f).clamp(0.0, ow_f);
            let y1 = (wb.norm_rect.y * ph_f - pad_f).clamp(0.0, oh_f);
            let x2 = ((wb.norm_rect.x + wb.norm_rect.w) * pw_f - pad_f).clamp(0.0, ow_f);
            let y2 = ((wb.norm_rect.y + wb.norm_rect.h) * ph_f - pad_f).clamp(0.0, oh_f);
            if x2 <= x1 + 0.5 || y2 <= y1 + 0.5 {
                return false;
            }
            wb.norm_rect = NormRect {
                x: x1 / ow_f,
                y: y1 / oh_f,
                w: (x2 - x1) / ow_f,
                h: (y2 - y1) / oh_f,
            };
            true
        });
    }
    Ok(words)
}

fn word_overlaps_native_boxes(wr: NormRect, native_boxes: &[[f32; 4]]) -> bool {
    if native_boxes.is_empty() {
        return false;
    }
    let wx0 = wr.x;
    let wy0 = wr.y;
    let wx1 = wr.x + wr.w;
    let wy1 = wr.y + wr.h;
    let w_area = (wr.w * wr.h).max(1e-9);
    let mut covered_area = 0.0f32;

    for nb in native_boxes {
        let nx0 = nb[0];
        let ny0 = nb[1];
        let nx1 = nb[0] + nb[2];
        let ny1 = nb[1] + nb[3];
        let ix = wx1.min(nx1) - wx0.max(nx0);
        let iy = wy1.min(ny1) - wy0.max(ny0);
        if ix <= 0.0 || iy <= 0.0 {
            continue;
        }
        let inter = ix * iy;
        let n_area = (nb[2] * nb[3]).max(1e-9);
        // Any substantial intersection with an existing native character box rejects this OCR word
        if inter >= 0.35 * w_area.min(n_area) {
            return true;
        }
        covered_area += inter;
        if covered_area >= 0.20 * w_area {
            return true;
        }
    }
    false
}

/// Step 2 (runs OUTSIDE `PDFIUM_LOCK` and `sessions` lock): recognize all prepared tiles, map
/// word coordinates back to the visual page, filter overlaps against existing native text, and
/// merge into a single `PageTextMap`.
pub(crate) fn run_page_image_ocr_payload(prepared: ImageOcrPrepared) -> PdfResult<PageTextMap> {
    if prepared.tiles.is_empty() {
        return Ok(prepared.native_tm);
    }

    let native_boxes: Vec<[f32; 4]> = prepared
        .native_tm
        .text
        .chars()
        .zip(prepared.native_tm.rects.iter())
        .filter(|(ch, r)| !ch.is_whitespace() && r[2] > 1e-6 && r[3] > 1e-6)
        .map(|(_, &r)| r)
        .collect();

    let mut page_words: Vec<OcrWordBox> = Vec::new();
    for tile in &prepared.tiles {
        let tile_words = recognize_tile_words_for_image_text(tile)?;
        for wb in tile_words {
            let mapped = NormRect {
                x: (tile.tile_norm.x + wb.norm_rect.x * tile.tile_norm.w).clamp(0.0, 1.0),
                y: (tile.tile_norm.y + wb.norm_rect.y * tile.tile_norm.h).clamp(0.0, 1.0),
                w: (wb.norm_rect.w * tile.tile_norm.w).clamp(1e-4, 1.0),
                h: (wb.norm_rect.h * tile.tile_norm.h).clamp(1e-4, 1.0),
            };
            if let Some(clip) = tile.clip_norm {
                let cx = mapped.x + mapped.w * 0.5;
                let cy = mapped.y + mapped.h * 0.5;
                if cx < clip.x - 0.004
                    || cx > clip.x + clip.w + 0.004
                    || cy < clip.y - 0.004
                    || cy > clip.y + clip.h + 0.004
                {
                    continue;
                }
            }
            if word_overlaps_native_boxes(mapped, &native_boxes) {
                continue;
            }
            page_words.push(OcrWordBox {
                text: wb.text,
                norm_rect: mapped,
            });
        }
    }

    let ocr_tm = crate::text_flow::build_page_text_map_from_ocr_words(
        &page_words,
        prepared.disp_w,
        prepared.disp_h,
    );
    Ok(crate::text_flow::merge_native_and_ocr_text_maps(
        prepared.native_tm,
        ocr_tm,
    ))
}

/// Minimum words and horizontal span (in visual pt) required for an OCR line to fit its own
/// independent skew slope; shorter lines inherit the page-wide consensus slope from long lines.
const LONG_OCR_LINE_MIN_WORDS: usize = 4;
const LONG_OCR_LINE_MIN_SPAN_PT: f32 = 160.0;

/// Fit a robust Theil-Sen slope `dy / dx` (in top-down visual pt) for word centers on a long OCR line.
/// Flat lines return `0.0`.
fn fit_robust_slope(pts: &[(f32, f32)], outer_span_x: f32, min_span_pt: f32) -> f32 {
    if pts.len() < LONG_OCR_LINE_MIN_WORDS || outer_span_x < min_span_pt {
        return 0.0;
    }
    let x_min = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let x_max = pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let center_span = x_max - x_min;
    if center_span < 24.0 {
        return 0.0;
    }
    let min_dx = (center_span * 0.15).max(16.0);
    let mut slopes = Vec::new();
    for i in 0..pts.len() {
        for j in (i + 1)..pts.len() {
            let dx = pts[j].0 - pts[i].0;
            if dx.abs() >= min_dx {
                slopes.push((pts[j].1 - pts[i].1) / dx);
            }
        }
    }
    if slopes.is_empty() {
        return 0.0;
    }
    slopes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let max_slope = 8.0f32.to_radians().tan();
    let n = slopes.len();
    let med = if n % 2 == 1 {
        slopes[n / 2]
    } else {
        0.5 * (slopes[n / 2 - 1] + slopes[n / 2])
    };
    let slope = med.clamp(-max_slope, max_slope);
    if slope.atan().to_degrees().abs() < 0.25 || (slope * outer_span_x).abs() < 1.2 {
        return 0.0;
    }
    slope
}

/// Recover true rotated rectangle `(w_true, h_true)` from an axis-aligned OCR word bounding box
/// `(w_aabb, h_aabb)` tilted by `angle_rad`, eliminating `W * sin(|θ|)` height inflation on long words.
fn deinflate_rotated_word_box(w_aabb: f32, h_aabb: f32, angle_rad: f32) -> (f32, f32) {
    let abs_a = angle_rad.abs();
    if abs_a < 1e-4 {
        return (w_aabb.max(2.0), h_aabb.max(4.0));
    }
    let (s, c) = abs_a.sin_cos();
    let denom = (c * c - s * s).max(0.5);
    let h_floor = (h_aabb * 0.35).max(4.0);
    let h_true = ((h_aabb * c - w_aabb * s) / denom).clamp(h_floor, h_aabb.max(4.0));
    let w_true = ((w_aabb - h_true * s) / c.max(0.5)).clamp(2.0, (w_aabb / c.max(0.5)).max(2.0));
    (w_true, h_true)
}

pub(crate) fn embed_ocr_words_layer(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    words: &[OcrWordBox],
    font: &DrawFont,
) -> PdfResult<bool> {
    if words.is_empty() {
        return Ok(false);
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let (disp_w, disp_h) = geom.display_size();

    let mut inserted_any = false;
    // Align baselines (including line slope for skewed scans) & font sizes across words on the
    // same visual OCR line so selection tracks each word accurately without spurious line breaks.
    let ocr_lines = crate::text_flow::group_ocr_words_into_lines(words);

    // Precompute per-line word centers and estimate a global page-wide skew slope from long lines
    // so short 2-3 word lines never receive spurious tilt from descender/diacritic height variation.
    let line_centers: Vec<Vec<(f32, f32)>> = ocr_lines
        .iter()
        .map(|line_idxs| {
            line_idxs
                .iter()
                .map(|&wi| {
                    let nr = words[wi].norm_rect;
                    (
                        (nr.x + nr.w * 0.5) * disp_w,
                        (nr.y + nr.h * 0.5) * disp_h,
                    )
                })
                .collect()
        })
        .collect();

    let min_span_pt = (disp_w * 0.22).min(LONG_OCR_LINE_MIN_SPAN_PT);
    let mut long_slopes: Vec<f32> = Vec::new();
    let mut is_long_line: Vec<bool> = Vec::with_capacity(ocr_lines.len());
    let mut line_own_slope: Vec<f32> = Vec::with_capacity(ocr_lines.len());
    for line_idxs in &ocr_lines {
        // Ignore baseline leader words (`....`, `____`) and abnormally flat boxes (`h < 0.55 * med_h`)
        // when estimating skew so dot-leader forms at 0° never get tilted.
        let slope_idxs = crate::text_flow::filter_ocr_slope_words(words, line_idxs);
        let slope_centers: Vec<(f32, f32)> = slope_idxs
            .iter()
            .map(|&wi| {
                let nr = words[wi].norm_rect;
                (
                    (nr.x + nr.w * 0.5) * disp_w,
                    (nr.y + nr.h * 0.5) * disp_h,
                )
            })
            .collect();
        let outer_span_x = if slope_idxs.len() >= 2 {
            let x_min = slope_idxs
                .iter()
                .map(|&wi| words[wi].norm_rect.x * disp_w)
                .fold(f32::INFINITY, f32::min);
            let x_max = slope_idxs
                .iter()
                .map(|&wi| (words[wi].norm_rect.x + words[wi].norm_rect.w) * disp_w)
                .fold(f32::NEG_INFINITY, f32::max);
            (x_max - x_min).max(0.0)
        } else {
            0.0
        };
        let long = slope_centers.len() >= LONG_OCR_LINE_MIN_WORDS && outer_span_x >= min_span_pt;
        is_long_line.push(long);
        let s = if long {
            fit_robust_slope(&slope_centers, outer_span_x, min_span_pt)
        } else {
            0.0
        };
        line_own_slope.push(s);
        if long {
            long_slopes.push(s);
        }
    }
    let page_slope = {
        let min_skew_slope = 0.004f32; // ~0.23°
        if long_slopes.len() >= 2 {
            long_slopes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let n = long_slopes.len();
            let med = if n % 2 == 1 {
                long_slopes[n / 2]
            } else {
                0.5 * (long_slopes[n / 2 - 1] + long_slopes[n / 2])
            };
            let same_dir = long_slopes
                .iter()
                .filter(|&&s| s * med > 0.0 && s.abs() >= min_skew_slope)
                .count();
            if med.abs() >= min_skew_slope && same_dir >= 2 {
                med
            } else {
                0.0
            }
        } else if long_slopes.len() == 1 && ocr_lines.len() == 1 {
            if long_slopes[0].abs() >= min_skew_slope {
                long_slopes[0]
            } else {
                0.0
            }
        } else {
            0.0
        }
    };

    for (li, line_idxs) in ocr_lines.iter().enumerate() {
        if line_idxs.is_empty() {
            continue;
        }
        let centers = &line_centers[li];
        let slope = if page_slope == 0.0 {
            0.0
        } else if is_long_line[li] && (line_own_slope[li] - page_slope).abs() <= 0.025 {
            line_own_slope[li]
        } else {
            page_slope
        };
        let angle_rad = -slope.atan();
        let angle_deg = angle_rad.to_degrees();
        let cos_a = angle_rad.cos().max(0.5);

        // De-inflate each word's AABB height & width using the fitted line skew so tilted long words
        // do not inflate font size or push the baseline downward.
        let mut true_dims: Vec<(f32, f32)> = Vec::with_capacity(line_idxs.len());
        let mut true_heights: Vec<f32> = Vec::with_capacity(line_idxs.len());
        for &wi in line_idxs {
            let nr = words[wi].norm_rect;
            let (wt, ht) = deinflate_rotated_word_box(nr.w * disp_w, nr.h * disp_h, angle_rad);
            true_dims.push((wt, ht));
            true_heights.push(ht);
        }
        true_heights.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med_true_h = true_heights[true_heights.len() / 2];
        let line_font_size = (med_true_h * 0.85).clamp(4.0, 96.0);

        // Baseline sits 0.35 * med_true_h below the invariant word center `cy` (= y + 0.85 * h when straight).
        let mut intercepts: Vec<f32> = centers
            .iter()
            .map(|&(cx, cy)| (cy + 0.35 * med_true_h) - slope * cx)
            .collect();
        intercepts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let intercept = intercepts[intercepts.len() / 2];

        for (pos, &wi) in line_idxs.iter().enumerate() {
            let wb = &words[wi];
            let (box_w, _) = true_dims[pos];
            let (cx, _) = centers[pos];
            let is_last_on_line = pos + 1 == line_idxs.len();
            let word_x_pt = (cx - box_w * 0.5 * cos_a).clamp(0.0, disp_w);
            let word_x_norm = (word_x_pt / disp_w).clamp(0.0, 0.995);
            let word_baseline_ny =
                ((intercept + slope * word_x_pt) / disp_h).clamp(0.005, 0.995);

            unsafe {
                let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, font.handle, line_font_size);
                if tobj.is_null() {
                    continue;
                }
                let word_txt = if is_last_on_line {
                    wb.text.clone()
                } else {
                    format!("{} ", wb.text)
                };
                if !font.set_text(tobj, &word_txt) {
                    (api.fpdf_page_obj_destroy)(tobj);
                    continue;
                }

                let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                let sx = if (api.fpdf_page_obj_get_bounds)(tobj, &mut l, &mut b, &mut r, &mut t)
                    != 0
                {
                    let nat_w = (r - l).abs().max(1.0);
                    (box_w / nat_w).clamp(0.4, 2.5)
                } else {
                    1.0
                };

                (api.fpdf_text_obj_set_text_render_mode)(tobj, FPDF_TEXTRENDERMODE_INVISIBLE);
                (api.fpdf_page_obj_set_fill_color)(tobj, 0, 0, 0, 0);

                let m = geom.upright_text_matrix(
                    word_x_norm,
                    word_baseline_ny,
                    0.0,
                    0.0,
                    angle_deg,
                );
                let mat = FsMatrix {
                    a: m[0] * sx,
                    b: m[1] * sx,
                    c: m[2],
                    d: m[3],
                    e: m[4],
                    f: m[5],
                };
                (api.fpdf_page_obj_set_matrix)(tobj, &mat);
                (api.fpdf_page_insert_object)(page.page, tobj);
                inserted_any = true;
            }
        }
    }
    unsafe {
        if inserted_any {
            (api.fpdf_page_generate_content)(page.page);
        }
    }
    Ok(inserted_any)
}

pub fn ocr_pages(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    lang_tag: Option<&str>,
    embed_searchable_layer: bool,
) -> PdfResult<OcrRunOutput> {
    let total = doc.page_count();
    let target_pages: Vec<usize> = if pages.is_empty() {
        (0..total).collect()
    } else {
        pages.iter().copied().filter(|&p| p < total).collect()
    };
    if target_pages.is_empty() {
        return Err(PdfError::Other("No valid pages selected for OCR".into()));
    }

    let max_dim = win_ocr::max_image_dimension();
    let scale_200dpi = 200.0f32 / 72.0f32;
    let font = if embed_searchable_layer {
        DrawFont::load(api, doc.doc, "Arial", false, false).ok()
    } else {
        None
    };

    let mut page_texts: Vec<String> = Vec::with_capacity(target_pages.len());
    let mut total_words: usize = 0;
    let mut used_lang = String::new();
    let mut modified_doc = false;

    for &p_idx in &target_pages {
        let (w, h, bgra) = render_page_bgra(api, doc, p_idx, scale_200dpi, max_dim)?;
        let (page_text, words, lang_used) =
            recognize_bgra_dispatch(&bgra, w, h, lang_tag)?;
        if used_lang.is_empty() {
            used_lang = lang_used;
        }
        total_words += words.len();
        let page_aspect = (h.max(1) as f32 / w.max(1) as f32).clamp(0.2, 5.0);
        let flowing_ocr_text = if !words.is_empty() {
            crate::text_flow::reconstruct_ocr_words_text(&words, page_aspect)
        } else {
            page_text.clone()
        };
        let display_text = if !flowing_ocr_text.trim().is_empty() {
            flowing_ocr_text
        } else {
            page_text
        };
        if !display_text.trim().is_empty() {
            page_texts.push(display_text);
        }

        if embed_searchable_layer && !words.is_empty() {
            if let Some(font) = &font {
                if embed_ocr_words_layer(api, doc, p_idx, &words, font)? {
                    modified_doc = true;
                }
            }
        }
    }

    Ok(OcrRunOutput {
        recognized_text: page_texts.join("\n\n"),
        pages_processed: target_pages.len(),
        words_recognized: total_words,
        used_lang,
        modified_doc,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::NormRect;

    struct EmbeddedTextStats {
        font_size: f32,
        rotation_deg: f32,
    }

    fn embed_and_inspect_text_objects(
        page_w: f32,
        page_h: f32,
        words: &[OcrWordBox],
    ) -> (Vec<EmbeddedTextStats>, crate::types::PageTextMap) {
        let saved = crate::pdfium_ffi::with_pdfium(|api| {
            let doc = OwnedDoc::new_empty(api)?;
            let p = unsafe { (api.fpdf_page_new)(doc.doc, 0, page_w as f64, page_h as f64) };
            unsafe { (api.fpdf_close_page)(p) };
            let font = DrawFont::load(api, doc.doc, "Arial", false, false)?;
            assert!(embed_ocr_words_layer(api, &doc, 0, words, &font)?);
            doc.save_to_bytes_full()
        })
        .expect("embed OCR layer");

        crate::pdfium_ffi::with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, saved, None)?;
            let page = OwnedPage::load(api, doc.doc, 0)?;
            let count = unsafe { (api.fpdf_page_count_objects)(page.page) };
            let mut stats = Vec::new();
            for i in 0..count {
                let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
                if obj.is_null() {
                    continue;
                }
                let mut mat = FsMatrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
                let mut fs = 0.0f32;
                unsafe {
                    (api.fpdf_page_obj_get_matrix)(obj, &mut mat);
                    (api.fpdf_text_obj_get_font_size)(obj, &mut fs);
                }
                let rot_deg = mat.b.atan2(mat.a).to_degrees();
                // Effective font size in pt accounts for vertical scale in matrix (c, d)
                let sy = mat.c.hypot(mat.d).max(1e-4);
                stats.push(EmbeddedTextStats {
                    font_size: fs * sy,
                    rotation_deg: rot_deg,
                });
            }
            drop(page);
            let tm = crate::render::get_page_text_map(api, &doc, 0)?;
            Ok((stats, tm))
        })
        .expect("inspect embedded OCR")
    }

    #[test]
    fn short_straight_line_with_descender_and_vietnamese_diacritics_stays_level() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        // Case 1: 2-word straight line: "ABC" (h=10 pt, no descender) next to "paging" (h=14 pt, descender)
        let words_2 = vec![
            OcrWordBox {
                text: "ABC".into(),
                norm_rect: NormRect {
                    x: 100.0 / page_w,
                    y: 200.0 / page_h,
                    w: 36.0 / page_w,
                    h: 10.0 / page_h,
                },
            },
            OcrWordBox {
                text: "paging".into(),
                norm_rect: NormRect {
                    x: 170.0 / page_w,
                    y: 200.0 / page_h,
                    w: 48.0 / page_w,
                    h: 14.0 / page_h,
                },
            },
        ];
        let (objs2, _) = embed_and_inspect_text_objects(page_w, page_h, &words_2);
        assert_eq!(objs2.len(), 2);
        for (i, o) in objs2.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "short straight 2-word line word {i} got spurious tilt {:.2}°",
                o.rotation_deg
            );
        }

        // Case 2: 3-word straight Vietnamese line: "CỘNG" "HÒA" "gặp"
        let words_3 = vec![
            OcrWordBox {
                text: "CỘNG".into(),
                norm_rect: NormRect {
                    x: 100.0 / page_w,
                    y: 197.0 / page_h,
                    w: 38.0 / page_w,
                    h: 13.0 / page_h,
                },
            },
            OcrWordBox {
                text: "HÒA".into(),
                norm_rect: NormRect {
                    x: 146.0 / page_w,
                    y: 197.0 / page_h,
                    w: 32.0 / page_w,
                    h: 13.0 / page_h,
                },
            },
            OcrWordBox {
                text: "gặp".into(),
                norm_rect: NormRect {
                    x: 186.0 / page_w,
                    y: 201.0 / page_h,
                    w: 28.0 / page_w,
                    h: 13.0 / page_h,
                },
            },
        ];
        let (objs3, _) = embed_and_inspect_text_objects(page_w, page_h, &words_3);
        assert_eq!(objs3.len(), 3);
        for (i, o) in objs3.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "short straight 3-word Vietnamese line word {i} got spurious tilt {:.2}°",
                o.rotation_deg
            );
        }
    }

    #[test]
    fn skewed_long_word_aabb_at_4deg_does_not_inflate_font_size() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        // 4.0° skewed line with realistic axis-aligned bounding boxes (h_aabb = H*cos + W*sin)
        // True text height is 12 pt (expected font size ~10.2 pt), long words 110..145 pt wide!
        let theta = 4.0f32.to_radians();
        let (sin_t, cos_t) = theta.sin_cos();
        let slope = theta.tan();
        let true_h = 12.0f32;
        let specs = [
            ("Implementation", 50.0f32, 115.0f32),
            ("Documentation", 175.0f32, 120.0f32),
            ("Architecture", 305.0f32, 105.0f32),
            ("Specification", 420.0f32, 125.0f32),
        ];
        let words: Vec<OcrWordBox> = specs
            .iter()
            .map(|&(txt, x0, true_w)| {
                let w_aabb = true_w * cos_t + true_h * sin_t;
                let h_aabb = true_h * cos_t + true_w * sin_t;
                let cx = x0 + w_aabb * 0.5;
                let cy = 220.0 + (cx - 50.0) * slope;
                OcrWordBox {
                    text: txt.into(),
                    norm_rect: NormRect {
                        x: (cx - w_aabb * 0.5) / page_w,
                        y: (cy - h_aabb * 0.5) / page_h,
                        w: w_aabb / page_w,
                        h: h_aabb / page_h,
                    },
                }
            })
            .collect();

        let (objs, _) = embed_and_inspect_text_objects(page_w, page_h, &words);
        assert_eq!(objs.len(), 4);
        for (i, o) in objs.iter().enumerate() {
            let fs = o.font_size;
            assert!(
                fs >= 8.0 && fs <= 12.5,
                "skewed 4° long-word AABB inflated font_size to {fs:.2} pt (expected ~10.2 pt) on word {i}"
            );
            assert!(
                (o.rotation_deg.abs() - 4.0).abs() <= 0.6,
                "expected ~4° tilt, got {:.2}° on word {i}",
                o.rotation_deg
            );
        }
    }

    #[test]
    fn short_line_inherits_global_page_skew_from_long_lines() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let slope = 2.0f32.to_radians().tan();
        let mut words = Vec::new();
        // Two long skewed lines (6 words each spanning 340 pt at 2.0°) so global page skew consensus holds
        for (row_y, row_words) in [
            (180.0f32, ["The", "quick", "brown", "fox", "jumps", "high"]),
            (215.0f32, ["Over", "the", "lazy", "dog", "near", "hill"]),
        ] {
            for (i, txt) in row_words.iter().enumerate() {
                let x = 60.0 + i as f32 * 60.0;
                let cy = row_y + (x + 22.0 - 60.0) * slope;
                words.push(OcrWordBox {
                    text: (*txt).into(),
                    norm_rect: NormRect {
                        x: x / page_w,
                        y: (cy - 7.0) / page_h,
                        w: 44.0 / page_w,
                        h: 14.0 / page_h,
                    },
                });
            }
        }
        // Short 2-word line with descender height mismatch ("ABC" 10 pt next to "paging" 14 pt) on the SAME 2.0° skewed page
        let cy_a = 260.0 + (100.0 + 18.0 - 60.0) * slope;
        let cy_b = 260.0 + (170.0 + 24.0 - 60.0) * slope;
        words.push(OcrWordBox {
            text: "ABC".into(),
            norm_rect: NormRect {
                x: 100.0 / page_w,
                y: (cy_a - 5.0) / page_h,
                w: 36.0 / page_w,
                h: 10.0 / page_h,
            },
        });
        words.push(OcrWordBox {
            text: "paging".into(),
            norm_rect: NormRect {
                x: 170.0 / page_w,
                y: (cy_b - 5.0) / page_h,
                w: 48.0 / page_w,
                h: 14.0 / page_h,
            },
        });

        let (objs, _) = embed_and_inspect_text_objects(page_w, page_h, &words);
        assert_eq!(objs.len(), 14);
        // The last two words ("ABC", "paging") must inherit ~-2.0° from the long lines, not ~-4.5° or 0°
        for idx in [12usize, 13] {
            assert!(
                (objs[idx].rotation_deg - (-2.0)).abs() <= 0.35,
                "short line on 2° skewed page did not inherit global skew: got {:.2}°",
                objs[idx].rotation_deg
            );
        }
    }

    #[test]
    fn even_two_long_lines_one_level_one_noisy_keeps_short_lines_strictly_level() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let mk = |txt: &str, x_pt: f32, cy_pt: f32, w_pt: f32, h_pt: f32| OcrWordBox {
            text: txt.into(),
            norm_rect: NormRect {
                x: x_pt / page_w,
                y: (cy_pt - h_pt * 0.5) / page_h,
                w: w_pt / page_w,
                h: h_pt / page_h,
            },
        };
        // Exact A.8 case: 2 long lines on a straight 0° page:
        //   line 1 strictly flat (slope = 0.0)
        //   line 2 (170 pt span) has +1.5 pt descender drift on right half (slope ~ +0.0088 ≈ 0.5°)
        //   line 3 is a short 2-word line -> MUST stay 0.0°, not +0.5°!
        let words = vec![
            mk("CAN", 60.0, 160.0, 40.0, 12.0),
            mk("CU", 115.0, 160.0, 35.0, 12.0),
            mk("LUAT", 165.0, 160.0, 45.0, 12.0),
            mk("DAU", 225.0, 160.0, 45.0, 12.0),
            mk("TU", 285.0, 160.0, 35.0, 12.0),
            // Line 2 (span_x = 186 pt >= 160 pt): left 2 uppercase words at cy=200.0, right 2 descender words at cy=202.0
            mk("CONG", 60.0, 200.0, 42.0, 11.0),
            mk("HOA", 120.0, 200.0, 36.0, 11.0),
            mk("paging", 180.0, 202.0, 44.0, 14.0),
            mk("quyet", 246.0, 202.0, 42.0, 14.0),
            // Line 3: short 2-word line
            mk("CHU", 100.0, 260.0, 36.0, 12.0),
            mk("TICH", 148.0, 260.0, 40.0, 12.0),
        ];
        let (objs, _) = embed_and_inspect_text_objects(page_w, page_h, &words);
        assert_eq!(objs.len(), 11);
        for (idx, o) in objs.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "word {idx} on straight page with 1 flat + 1 noisy long line got spurious tilt {:.2}°",
                o.rotation_deg
            );
        }
    }

    #[test]
    fn narrow_two_col_a4_and_cover_page_with_single_long_skewed_line_align_skew() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let slope = 2.5f32.to_radians().tan();
        let mk_skew = |txt: &str, x_pt: f32, y0_pt: f32, w_pt: f32, h_pt: f32| {
            let cx = x_pt + w_pt * 0.5;
            let cy = y0_pt + (cx - 40.0) * slope;
            OcrWordBox {
                text: txt.into(),
                norm_rect: NormRect {
                    x: x_pt / page_w,
                    y: (cy - h_pt * 0.5) / page_h,
                    w: w_pt / page_w,
                    h: h_pt / page_h,
                },
            }
        };

        // (i) Narrow 2-column A4 page tilted 2.5°: each line spans 185 pt outer edges
        //     (4 words of width 37.5 pt at x=40, 89, 138, 187.5 -> center span 147.5 pt < 160 pt!)
        let mut narrow_words = Vec::new();
        for row in 0..3 {
            let y0 = 180.0 + row as f32 * 24.0;
            for (k, txt) in ["Cộng", "hòa", "xã", "hội"].iter().enumerate() {
                narrow_words.push(mk_skew(txt, 40.0 + k as f32 * 49.17, y0, 37.5, 12.0));
            }
        }
        let (objs_narrow, _) = embed_and_inspect_text_objects(page_w, page_h, &narrow_words);
        assert_eq!(objs_narrow.len(), 12);
        for (i, o) in objs_narrow.iter().enumerate() {
            assert!(
                (o.rotation_deg - (-2.5)).abs() <= 0.4,
                "narrow 2-col A4 skewed line word {i} lost skew: got {:.2}°",
                o.rotation_deg
            );
        }

        // (ii) Multi-line page with ONLY ONE long line + short lines must NOT infer page_slope
        //      (only a single-line page with `ocr_lines.len() == 1` may infer from 1 long line).
        let mut cover_words = Vec::new();
        for (k, txt) in ["QUYET", "DINH", "PHE", "DUYET", "DUAN"].iter().enumerate() {
            cover_words.push(mk_skew(txt, 80.0 + k as f32 * 60.0, 220.0, 50.0, 14.0));
        }
        cover_words.push(mk_skew("SO", 180.0, 280.0, 32.0, 12.0));
        cover_words.push(mk_skew("128/QD", 222.0, 280.0, 52.0, 12.0));
        cover_words.push(mk_skew("CHU", 320.0, 340.0, 36.0, 12.0));
        cover_words.push(mk_skew("TICH", 366.0, 340.0, 40.0, 12.0));
        cover_words.push(mk_skew("2026", 250.0, 400.0, 36.0, 12.0));
        let (objs_cover, _) = embed_and_inspect_text_objects(page_w, page_h, &cover_words);
        assert_eq!(objs_cover.len(), 10);
        for (i, o) in objs_cover.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "multi-line page with only 1 long line must NOT infer page_slope (word {i} got {:.2}°)",
                o.rotation_deg
            );
        }

        // (iii) Straight 0° Vietnamese administrative forms with dot/underscore leaders (Điểm 3):
        //       Sample A (3 narrow 2-col lines with low-box dot leader h=3 pt at baseline)
        let mk_box = |txt: &str, x_pt: f32, y_pt: f32, w_pt: f32, h_pt: f32| OcrWordBox {
            text: txt.into(),
            norm_rect: NormRect {
                x: x_pt / page_w,
                y: y_pt / page_h,
                w: w_pt / page_w,
                h: h_pt / page_h,
            },
        };
        let mut form_a = Vec::new();
        for (row, labels) in [
            ["Họ", "và", "tên:"],
            ["Đơn", "vị:", "số"],
            ["Ghi", "chú", "thêm:"],
        ]
        .iter()
        .enumerate()
        {
            let y0 = 140.0 + row as f32 * 24.0;
            form_a.push(mk_box(labels[0], 50.0, y0, 24.0, 12.0));
            form_a.push(mk_box(labels[1], 78.0, y0, 20.0, 12.0));
            form_a.push(mk_box(labels[2], 102.0, y0, 26.0, 12.0));
            // Dot leader sitting on baseline: y = y0 + 9, h = 3 pt (cy = y0 + 10.5 vs text cy = y0 + 6.0)
            form_a.push(mk_box("..........", 132.0, y0 + 9.0, 78.0, 3.0));
        }
        let (objs_fa, _) = embed_and_inspect_text_objects(page_w, page_h, &form_a);
        for (i, o) in objs_fa.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "straight 0° form Sample A with dot leaders got fake tilt {:.2}° on word {i}",
                o.rotation_deg
            );
        }

        //       Sample B (1 wide dot-leader line + short title & signature)
        let form_b = vec![
            mk_box("PHIẾU", 210.0, 100.0, 50.0, 16.0),
            mk_box("ĐỀ", 268.0, 100.0, 28.0, 16.0),
            mk_box("NGHỊ", 304.0, 100.0, 44.0, 16.0),
            mk_box("Họ", 50.0, 160.0, 24.0, 12.0),
            mk_box("và", 78.0, 160.0, 20.0, 12.0),
            mk_box("tên:", 102.0, 160.0, 26.0, 12.0),
            mk_box("....................................................", 132.0, 169.0, 354.0, 3.0),
            mk_box("Người", 380.0, 260.0, 40.0, 12.0),
            mk_box("ký", 426.0, 260.0, 18.0, 12.0),
        ];
        let (objs_fb, _) = embed_and_inspect_text_objects(page_w, page_h, &form_b);
        for (i, o) in objs_fb.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "straight 0° form Sample B with wide dot leader got fake tilt {:.2}° on word {i}",
                o.rotation_deg
            );
        }

        // Guard: straight 0° cover page with 1 noisy long line (ascender/descender drift +2 pt)
        // + 2 short lines MUST stay strictly 0.0°!
        let mk_flat = |txt: &str, x_pt: f32, cy_pt: f32, w_pt: f32, h_pt: f32| OcrWordBox {
            text: txt.into(),
            norm_rect: NormRect {
                x: x_pt / page_w,
                y: (cy_pt - h_pt * 0.5) / page_h,
                w: w_pt / page_w,
                h: h_pt / page_h,
            },
        };
        let straight_cover = vec![
            mk_flat("CONG", 60.0, 200.0, 42.0, 11.0),
            mk_flat("HOA", 120.0, 200.0, 36.0, 11.0),
            mk_flat("paging", 180.0, 202.0, 44.0, 14.0),
            mk_flat("quyet", 246.0, 202.0, 42.0, 14.0),
            mk_flat("CHU", 120.0, 260.0, 36.0, 12.0),
            mk_flat("TICH", 168.0, 260.0, 40.0, 12.0),
        ];
        let (objs_guard, _) = embed_and_inspect_text_objects(page_w, page_h, &straight_cover);
        for (i, o) in objs_guard.iter().enumerate() {
            assert!(
                o.rotation_deg.abs() < 0.05,
                "straight cover page with 1 noisy long line wrongly tilted word {i} by {:.2}°",
                o.rotation_deg
            );
        }
    }
}
