use crate::fonts;
use crate::objects;
use crate::pdfium_ffi::{
    to_utf16_null, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_FONT_TRUETYPE, FPDF_PAGEOBJ_TEXT,
};
use crate::types::{PdfError, PdfResult};
use std::ffi::{c_char, c_int, c_uint, c_ulong};

fn font_matches_existing(
    pdf_font_name: &str,
    req_family: &str,
    req_bold: bool,
    req_italic: bool,
) -> bool {
    let raw = match pdf_font_name.split_once('+') {
        Some((tag, rest))
            if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            rest
        }
        _ => pdf_font_name,
    };
    let lower = raw.to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    let has_bold = lower.contains("bold")
        || lower.ends_with("bd")
        || lower.contains("-bd")
        || lower.contains("black")
        || lower.contains("heavy")
        || lower.contains("semibold")
        || lower.contains("demi");
    let has_italic = lower.contains("italic")
        || lower.contains("oblique")
        || lower.contains("slanted")
        || lower.ends_with("bi")
        || lower.ends_with("it");
    if has_bold != req_bold || has_italic != req_italic {
        return false;
    }
    let clean = |s: &str| -> String {
        let mut t: String = s
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        for suf in [
            "psmt", "mt", "ps", "bolditalic", "boldoblique", "bold", "italic", "oblique",
            "regular", "roman", "medium", "semibold", "demibold", "bd", "bi",
        ] {
            if let Some(stripped) = t.strip_suffix(suf) {
                if stripped.len() >= 3 {
                    t = stripped.to_string();
                }
            }
        }
        t
    };
    let a = clean(raw);
    let b = clean(req_family);
    !a.is_empty() && !b.is_empty() && (a == b || a.starts_with(&b) || b.starts_with(&a))
}

/// Replace an existing PDF text object in-place with a brand-new Unicode TrueType text object.
/// Does NOT draw a white rectangle over old text: the old object is permanently removed.
#[allow(clippy::too_many_arguments)]
pub fn replace_text_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    new_text: &str,
    font_family: &str,
    bold: bool,
    italic: bool,
    font_size: f32,
    fill_rgba: [u8; 4],
) -> PdfResult<()> {
    let new_text: &str = &fonts::normalize_editable_text(new_text);
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let old_obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if old_obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let otype = unsafe { (api.fpdf_page_obj_get_type)(old_obj) };
    if otype != FPDF_PAGEOBJ_TEXT {
        return Err(PdfError::InvalidObjectType("text".into()));
    }

    let mut old_mat = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    let has_mat = unsafe { (api.fpdf_page_obj_get_matrix)(old_obj, &mut old_mat) } != 0;
    let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    unsafe {
        (api.fpdf_page_obj_get_bounds)(old_obj, &mut l, &mut b, &mut r, &mut t);
    }
    let old_render_mode = unsafe { (api.fpdf_text_obj_get_text_render_mode)(old_obj) };
    let (mut old_sr, mut old_sg, mut old_sb, mut old_sa) = (0u32, 0u32, 0u32, 0u32);
    unsafe {
        (api.fpdf_page_obj_get_stroke_color)(
            old_obj,
            &mut old_sr,
            &mut old_sg,
            &mut old_sb,
            &mut old_sa,
        );
    }
    let mut old_sw = 0.0f32;
    unsafe {
        (api.fpdf_page_obj_get_stroke_width)(old_obj, &mut old_sw);
    }

    if new_text.trim().is_empty() {
        unsafe {
            if (api.fpdf_page_remove_object)(page.page, old_obj) == 0 {
                return Err(PdfError::Other("FPDFPage_RemoveObject failed".into()));
            }
            (api.fpdf_page_obj_destroy)(old_obj);
            if (api.fpdf_page_generate_content)(page.page) == 0 {
                return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
            }
        }
        return Ok(());
    }

    let size = font_size.max(4.0);
    // Fast path: if only fill color changed (same text, font family/style, and size),
    // mutate fill color IN PLACE without destroying the object or embedding a full Windows TTF!
    if !new_text.contains('\n') {
        let mut old_text = String::new();
        let mut old_font_name = String::new();
        let mut raw_fs: f32 = 0.0;
        unsafe {
            let text_page = (api.fpdf_text_load_page)(page.page);
            if !text_page.is_null() {
                let bytes_len =
                    (api.fpdf_text_obj_get_text)(old_obj, text_page, std::ptr::null_mut(), 0);
                if bytes_len >= 2 {
                    let mut buf = vec![0u16; (bytes_len as usize + 1) / 2];
                    let ret = (api.fpdf_text_obj_get_text)(
                        old_obj,
                        text_page,
                        buf.as_mut_ptr(),
                        (buf.len() * 2) as c_ulong,
                    );
                    let chars = ((ret as usize) / 2).saturating_sub(1).min(buf.len());
                    old_text = String::from_utf16_lossy(&buf[..chars]);
                }
                (api.fpdf_text_close_page)(text_page);
            }
            let _ = (api.fpdf_text_obj_get_font_size)(old_obj, &mut raw_fs);
            let old_fnt = (api.fpdf_text_obj_get_font)(old_obj);
            if !old_fnt.is_null() {
                let needed = (api.fpdf_font_get_base_font_name)(old_fnt, std::ptr::null_mut(), 0);
                if needed > 0 {
                    let mut cbuf = vec![0u8; needed];
                    (api.fpdf_font_get_base_font_name)(
                        old_fnt,
                        cbuf.as_mut_ptr() as *mut c_char,
                        cbuf.len(),
                    );
                    let end = cbuf.iter().position(|&c| c == 0).unwrap_or(cbuf.len());
                    old_font_name = String::from_utf8_lossy(&cbuf[..end]).to_string();
                }
            }
        }
        let mat_sy = if has_mat {
            (old_mat.c * old_mat.c + old_mat.d * old_mat.d).sqrt().max(0.001)
        } else {
            1.0
        };
        let old_eff_size = raw_fs * mat_sy;
        if old_text == new_text
            && (size - old_eff_size).abs() < 0.35
            && font_matches_existing(&old_font_name, font_family, bold, italic)
        {
            unsafe {
                (api.fpdf_page_obj_set_fill_color)(
                    old_obj,
                    fill_rgba[0] as c_uint,
                    fill_rgba[1] as c_uint,
                    fill_rgba[2] as c_uint,
                    fill_rgba[3] as c_uint,
                );
                if (api.fpdf_page_generate_content)(page.page) == 0 {
                    return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
                }
            }
            return Ok(());
        }
    }

    let family = fonts::family_for_text(font_family, bold, italic, new_text);
    let font_bytes = fonts::load_font_bytes(&family, bold, italic)?;
    let fnt = unsafe {
        (api.fpdf_text_load_font)(
            doc.doc,
            font_bytes.as_ptr(),
            font_bytes.len() as c_uint,
            FPDF_FONT_TRUETYPE,
            1, // CID TrueType for full Unicode (Vietnamese)
        )
    };
    if fnt.is_null() {
        return Err(PdfError::Font("FPDFText_LoadFont returned null".into()));
    }
    let block = objects::text_block_id(api, old_obj)
        .unwrap_or_else(|| crate::reflow::next_block_id(api, &page).to_string());

    let line_step = size * 1.25;
    let (ux_a, ux_b, uy_c, uy_d, base_e, base_f, horiz_scale) = if has_mat {
        let sx = (old_mat.a * old_mat.a + old_mat.b * old_mat.b).sqrt().max(0.001);
        let sy = (old_mat.c * old_mat.c + old_mat.d * old_mat.d).sqrt().max(0.001);
        (
            old_mat.a / sx,
            old_mat.b / sx,
            old_mat.c / sy,
            old_mat.d / sy,
            old_mat.e,
            old_mat.f,
            (sx / sy).clamp(0.4, 2.5),
        )
    } else {
        (1.0, 0.0, 0.0, 1.0, l, b + (t - b) * 0.2, 1.0)
    };

    let lines: Vec<&str> = new_text.split('\n').collect();
    unsafe {
        if (api.fpdf_page_remove_object)(page.page, old_obj) == 0 {
            (api.fpdf_font_close)(fnt);
            return Err(PdfError::Other("FPDFPage_RemoveObject failed".into()));
        }
        (api.fpdf_page_obj_destroy)(old_obj);

        let mut inserted = 0usize;
        for (i, line) in lines.iter().enumerate() {
            if line.is_empty() && lines.len() > 1 {
                continue;
            }
            let new_obj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, size);
            if new_obj.is_null() {
                (api.fpdf_font_close)(fnt);
                return Err(PdfError::Other("FPDFPageObj_CreateTextObj returned null".into()));
            }
            let utf16 = to_utf16_null(line);
            if (api.fpdf_text_set_text)(new_obj, utf16.as_ptr()) == 0 {
                (api.fpdf_page_obj_destroy)(new_obj);
                (api.fpdf_font_close)(fnt);
                return Err(PdfError::Other("FPDFText_SetText failed".into()));
            }
            (api.fpdf_page_obj_set_fill_color)(
                new_obj,
                fill_rgba[0] as c_uint,
                fill_rgba[1] as c_uint,
                fill_rgba[2] as c_uint,
                fill_rgba[3] as c_uint,
            );
            if old_render_mode == 1 || old_render_mode == 2 {
                (api.fpdf_text_obj_set_text_render_mode)(new_obj, old_render_mode);
                (api.fpdf_page_obj_set_stroke_color)(new_obj, old_sr, old_sg, old_sb, old_sa);
                (api.fpdf_page_obj_set_stroke_width)(new_obj, old_sw.max(0.25));
            }

            let line_offset = (i as f32) * line_step;
            let target_mat = FsMatrix {
                a: ux_a * horiz_scale,
                b: ux_b * horiz_scale,
                c: uy_c,
                d: uy_d,
                e: base_e - line_offset * uy_c,
                f: base_f - line_offset * uy_d,
            };
            (api.fpdf_page_obj_set_matrix)(new_obj, &target_mat);
            objects::set_text_block_id(api, doc.doc, new_obj, &block);

            if (api.fpdf_page_insert_object_at_index)(page.page, new_obj, obj_index + inserted) == 0
            {
                (api.fpdf_page_insert_object)(page.page, new_obj);
            }
            inserted += 1;
        }

        let gen_ok = (api.fpdf_page_generate_content)(page.page);
        (api.fpdf_font_close)(fnt);
        if gen_ok == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }

    Ok(())
}

/// Insert a new real Unicode TrueType text object (supports multi-line `\n`).
#[allow(clippy::too_many_arguments)]
pub fn add_text_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    text: &str,
    norm_x: f32,
    norm_y: f32,
    font_family: &str,
    bold: bool,
    italic: bool,
    font_size: f32,
    fill_rgba: [u8; 4],
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();

    let font_bytes = fonts::load_font_bytes(font_family, bold, italic)?;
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
        return Err(PdfError::Font("FPDFText_LoadFont returned null".into()));
    }

    let size = font_size.max(4.0);
    let line_step = size * 1.25;
    let lines: Vec<&str> = text.split('\n').collect();

    unsafe {
        for (i, line) in lines.iter().enumerate() {
            if line.is_empty() && lines.len() > 1 {
                continue;
            }
            let text_obj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, size);
            if text_obj.is_null() {
                continue;
            }
            let utf16 = to_utf16_null(line);
            (api.fpdf_text_set_text)(text_obj, utf16.as_ptr());
            (api.fpdf_page_obj_set_fill_color)(
                text_obj,
                fill_rgba[0] as c_uint,
                fill_rgba[1] as c_uint,
                fill_rgba[2] as c_uint,
                fill_rgba[3] as c_uint,
            );
            let offset = (i as f32) * line_step;
            let m = geom.upright_text_matrix(norm_x, norm_y, 0.0, -(size * 0.85 + offset), 0.0);
            let mat = FsMatrix {
                a: m[0],
                b: m[1],
                c: m[2],
                d: m[3],
                e: m[4],
                f: m[5],
            };
            (api.fpdf_page_obj_set_matrix)(text_obj, &mat);
            (api.fpdf_page_insert_object)(page.page, text_obj);
        }
        let gen_ok = (api.fpdf_page_generate_content)(page.page);
        (api.fpdf_font_close)(fnt);
        if gen_ok == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }

    Ok(())
}
