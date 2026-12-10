use crate::fonts;
use crate::pdfium_ffi::{
    to_utf16_null, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_FONT_TRUETYPE,
    FPDF_TEXTRENDERMODE_INVISIBLE,
};
use crate::render::render_page_bgra;
use crate::types::{NormRect, OcrLangInfo, PdfError, PdfResult};
use std::ffi::c_uint;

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

#[cfg(windows)]
mod win_ocr {
    use super::*;
    use windows::core::HSTRING;
    use windows::Globalization::Language;
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;

    pub fn list_ocr_languages() -> PdfResult<Vec<OcrLangInfo>> {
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
        OcrEngine::MaxImageDimension()
            .unwrap_or(2600)
            .clamp(512, 4096)
    }

    fn create_engine(lang_tag: Option<&str>) -> PdfResult<(OcrEngine, String)> {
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
    win_ocr::list_ocr_languages()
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
            win_ocr::recognize_bgra(&bgra, w, h, lang_tag)?;
        if used_lang.is_empty() {
            used_lang = lang_used;
        }
        total_words += words.len();
        if !page_text.trim().is_empty() {
            page_texts.push(page_text);
        }

        if embed_searchable_layer && !words.is_empty() {
            if let Some(ref fbytes) = font_bytes {
                let page = OwnedPage::load(api, doc.doc, p_idx)?;
                let geom = page.geometry();
                let fnt = unsafe {
                    (api.fpdf_text_load_font)(
                        doc.doc,
                        fbytes.as_ptr(),
                        fbytes.len() as c_uint,
                        FPDF_FONT_TRUETYPE,
                        1,
                    )
                };
                if !fnt.is_null() {
                    let mut inserted_any = false;
                    for wb in &words {
                        let pdf_box = geom.norm_ui_rect_to_pdf(wb.norm_rect);
                        let box_w = (pdf_box[2] - pdf_box[0]).abs().max(2.0);
                        let box_h = (pdf_box[3] - pdf_box[1]).abs().max(4.0);
                        let font_size = (box_h * 0.85).clamp(4.0, 96.0);

                        unsafe {
                            let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, font_size);
                            if tobj.is_null() {
                                continue;
                            }
                            let word_with_space = format!("{} ", wb.text);
                            let u16s = to_utf16_null(&word_with_space);
                            if (api.fpdf_text_set_text)(tobj, u16s.as_ptr()) == 0 {
                                (api.fpdf_page_obj_destroy)(tobj);
                                continue;
                            }

                            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                            let sx = if (api.fpdf_page_obj_get_bounds)(
                                tobj, &mut l, &mut b, &mut r, &mut t,
                            ) != 0
                            {
                                let nat_w = (r - l).abs().max(1.0);
                                (box_w / nat_w).clamp(0.4, 2.5)
                            } else {
                                1.0
                            };

                            (api.fpdf_text_obj_set_text_render_mode)(
                                tobj,
                                FPDF_TEXTRENDERMODE_INVISIBLE,
                            );
                            (api.fpdf_page_obj_set_fill_color)(tobj, 0, 0, 0, 0);

                            let m = geom.upright_text_matrix(
                                wb.norm_rect.x,
                                (wb.norm_rect.y + wb.norm_rect.h * 0.85).min(0.995),
                                0.0,
                                0.0,
                                0.0,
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
                    unsafe {
                        if inserted_any {
                            (api.fpdf_page_generate_content)(page.page);
                            modified_doc = true;
                        }
                        (api.fpdf_font_close)(fnt);
                    }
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
