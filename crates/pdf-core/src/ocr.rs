use crate::fonts;
use crate::pdfium_ffi::{
    to_utf16_null, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_FONT_TRUETYPE,
    FPDF_TEXTRENDERMODE_INVISIBLE,
};
use crate::render::render_page_bgra;
use crate::types::{NormRect, OcrLangInfo, PdfError, PdfResult};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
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
#[cfg(windows)]
mod tess_ocr {
    use super::*;
    use libloading::{Library, Symbol};

    const PSM_AUTO: c_int = 3;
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
        let rt = runtime().ok_or_else(|| {
            PdfError::Other("Bundled Tesseract OCR runtime is not available".into())
        })?;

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
        unsafe {
            (rt.set_image)(
                handle,
                rgb.as_ptr(),
                width as c_int,
                height as c_int,
                3,
                (width * 3) as c_int,
            );
            (rt.set_dpi)(handle, 200);
            let rec_rc = (rt.recognize)(handle, std::ptr::null_mut());
            if rec_rc != 0 {
                return Err(PdfError::Other(format!("TessBaseAPIRecognize failed ({rec_rc})")));
            }
        }

        let fw = width.max(1) as f32;
        let fh = height.max(1) as f32;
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
                                let nx = (x1 as f32 / fw).clamp(0.0, 1.0);
                                let ny = (y1 as f32 / fh).clamp(0.0, 1.0);
                                let nw = (((x2 - x1).max(1)) as f32 / fw).clamp(0.002, 1.0);
                                let nh = (((y2 - y1).max(1)) as f32 / fh).clamp(0.002, 1.0);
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

/// Fit a robust Theil-Sen baseline `vy = intercept + slope * vx` (in top-down visual pt)
/// for words on a single OCR line. Flat lines stay strictly horizontal (`slope = 0.0`).
fn fit_robust_baseline(pts: &[(f32, f32)]) -> (f32, f32) {
    let mut ys: Vec<f32> = pts.iter().map(|p| p.1).collect();
    ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let med_y = ys[ys.len() / 2];
    if pts.len() < 2 {
        return (0.0, med_y);
    }
    let x_min = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let x_max = pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let span_x = x_max - x_min;
    if span_x < 36.0 {
        return (0.0, med_y);
    }
    let min_dx = (span_x * 0.15).max(12.0);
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
        return (0.0, med_y);
    }
    slopes.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let max_slope = 8.0f32.to_radians().tan();
    let slope = slopes[slopes.len() / 2].clamp(-max_slope, max_slope);
    if slope.atan().to_degrees().abs() < 0.25 || (slope * span_x).abs() < 1.2 {
        return (0.0, med_y);
    }
    let mut intercepts: Vec<f32> = pts.iter().map(|&(x, y)| y - slope * x).collect();
    intercepts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let intercept = intercepts[intercepts.len() / 2];
    (slope, intercept)
}

pub(crate) fn embed_ocr_words_layer(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    words: &[OcrWordBox],
    font_bytes: &[u8],
) -> PdfResult<bool> {
    if words.is_empty() {
        return Ok(false);
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let (disp_w, disp_h) = geom.display_size();
    let fnt = unsafe {
        (api.fpdf_text_load_font)(
            doc.doc,
            font_bytes.as_ptr(),
            font_bytes.len() as c_uint,
            FPDF_FONT_TRUETYPE,
            1,
        )
    };
    if fnt.is_null() {
        return Ok(false);
    }

    let mut inserted_any = false;
    // Align baselines (including line slope for skewed scans) & font sizes across words on the
    // same visual OCR line so selection tracks each word accurately without spurious line breaks.
    let ocr_lines = crate::text_flow::group_ocr_words_into_lines(words);
    for line_idxs in &ocr_lines {
        if line_idxs.is_empty() {
            continue;
        }
        let mut line_heights: Vec<f32> = line_idxs
            .iter()
            .map(|&wi| (words[wi].norm_rect.h * disp_h).max(4.0))
            .collect();
        line_heights.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let med_box_h = line_heights[line_heights.len() / 2];
        let line_font_size = (med_box_h * 0.85).clamp(4.0, 96.0);

        let pts: Vec<(f32, f32)> = line_idxs
            .iter()
            .map(|&wi| {
                let nr = words[wi].norm_rect;
                let vx = (nr.x + nr.w * 0.5) * disp_w;
                let vy = (nr.y + nr.h * 0.85).min(0.995) * disp_h;
                (vx, vy)
            })
            .collect();
        let (slope, intercept) = fit_robust_baseline(&pts);
        let angle_rad = -slope.atan();
        let angle_deg = angle_rad.to_degrees();
        let cos_a = angle_rad.cos().max(0.5);

        for (pos, &wi) in line_idxs.iter().enumerate() {
            let wb = &words[wi];
            let box_w = (wb.norm_rect.w * disp_w / cos_a).max(2.0);
            let is_last_on_line = pos + 1 == line_idxs.len();
            let word_baseline_ny =
                ((intercept + slope * (wb.norm_rect.x * disp_w)) / disp_h).clamp(0.005, 0.995);

            unsafe {
                let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, line_font_size);
                if tobj.is_null() {
                    continue;
                }
                let word_txt = if is_last_on_line {
                    wb.text.clone()
                } else {
                    format!("{} ", wb.text)
                };
                let u16s = to_utf16_null(&word_txt);
                if (api.fpdf_text_set_text)(tobj, u16s.as_ptr()) == 0 {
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
                    wb.norm_rect.x,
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
        (api.fpdf_font_close)(fnt);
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
    let font_bytes = if embed_searchable_layer {
        fonts::load_font_bytes("Arial", false, false).ok()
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
            if let Some(ref fbytes) = font_bytes {
                if embed_ocr_words_layer(api, doc, p_idx, &words, fbytes)? {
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
