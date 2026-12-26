use crate::coords::xobject_placement_matrix;
use crate::image_decode::{load_prepared_image_into_obj, prepare_image_for_pdf};
use crate::pdfium_ffi::{OwnedDoc, OwnedPage, PdfiumApi};
use crate::types::{FitMode, NormRect, OrganizeStep, PdfError, PdfResult};
use std::collections::HashMap;
use std::ffi::{c_double, c_int};

pub fn crop_pages(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    crop_norm: NormRect,
) -> PdfResult<()> {
    let total = doc.page_count();
    for &p_idx in pages {
        if p_idx >= total {
            return Err(PdfError::PageOutOfRange(p_idx, total));
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let [l, b, r, t] = geom.norm_ui_rect_to_pdf(crop_norm);
        if (r - l).abs() < 4.0 || (t - b).abs() < 4.0 {
            return Err(PdfError::Other("Crop region is too small".into()));
        }
        unsafe {
            (api.fpdf_page_set_crop_box)(page.page, l, b, r, t);
        }
    }
    Ok(())
}

pub fn rotate_pages(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    delta_steps_90: i32,
) -> PdfResult<()> {
    let total = doc.page_count();
    for &p_idx in pages {
        if p_idx >= total {
            return Err(PdfError::PageOutOfRange(p_idx, total));
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let cur = unsafe { (api.fpdf_page_get_rotation)(page.page) };
        let next = (cur + delta_steps_90).rem_euclid(4);
        unsafe { (api.fpdf_page_set_rotation)(page.page, next) };
    }
    Ok(())
}

/// Delete pages in place via `FPDFPage_Delete`, preserving outlines, forms and metadata.
/// Deduplicates indices, validates all indices before deleting anything, and keeps >= 1 page.
pub fn delete_pages(api: &PdfiumApi, doc: &OwnedDoc, pages: &[usize]) -> PdfResult<()> {
    let total = doc.page_count();
    let mut uniq: Vec<usize> = pages.to_vec();
    uniq.sort_unstable();
    uniq.dedup();
    if uniq.is_empty() {
        return Err(PdfError::Other("No pages specified for deletion".into()));
    }
    for &p_idx in &uniq {
        if p_idx >= total {
            return Err(PdfError::PageOutOfRange(p_idx, total));
        }
    }
    if uniq.len() >= total {
        return Err(PdfError::Other("Document must retain at least 1 page".into()));
    }
    for &p_idx in uniq.iter().rev() {
        unsafe {
            (api.fpdf_page_delete)(doc.doc, p_idx as c_int);
        }
    }
    Ok(())
}

/// Insert a blank page in place at `at` matching the visual display size of page `like`
/// (accounting for `CropBox` and `/Rotate`, with rotation 0 on the new page).
pub fn insert_blank_page(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    at: usize,
    like: usize,
) -> PdfResult<()> {
    let total = doc.page_count();
    if like >= total {
        return Err(PdfError::PageOutOfRange(like, total));
    }
    if at > total {
        return Err(PdfError::PageOutOfRange(at, total));
    }
    let (disp_w, disp_h) = {
        let src = OwnedPage::load(api, doc.doc, like)?;
        src.geometry().display_size()
    };
    let new_page = unsafe {
        (api.fpdf_page_new)(doc.doc, at as c_int, disp_w as c_double, disp_h as c_double)
    };
    if new_page.is_null() {
        return Err(PdfError::Other("FPDFPage_New failed".into()));
    }
    unsafe {
        (api.fpdf_close_page)(new_page);
    }
    Ok(())
}

/// Split selected pages into a `cols x rows` vector grid (e.g. A3 landscape -> 2 x A4 portrait with cols=2, rows=1).
pub fn split_page_grid(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    cols: u32,
    rows: u32,
) -> PdfResult<Vec<u8>> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let total = doc.page_count();
    let target_set: std::collections::HashSet<usize> = pages.iter().copied().collect();

    let out_doc = OwnedDoc::new_empty(api)?;
    let mut out_idx: c_int = 0;

    for p_idx in 0..total {
        if !target_set.contains(&p_idx) {
            let src_idx = p_idx as c_int;
            let ok = unsafe {
                (api.fpdf_import_pages_by_index)(out_doc.doc, doc.doc, &src_idx, 1, out_idx)
            };
            if ok == 0 {
                return Err(PdfError::Other("FPDF_ImportPagesByIndex failed".into()));
            }
            out_idx += 1;
            continue;
        }

        let src_page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = src_page.geometry();
        let src_box = geom.visible_box();
        let src_rot = geom.rotation;
        let (disp_w, disp_h) = geom.display_size();
        drop(src_page);

        let tile_w = disp_w / (cols as f32);
        let tile_h = disp_h / (rows as f32);

        let xobj = unsafe { (api.fpdf_new_xobject_from_page)(out_doc.doc, doc.doc, p_idx as c_int) };
        if xobj.is_null() {
            return Err(PdfError::Other("FPDF_NewXObjectFromPage failed".into()));
        }

        // Row 0 is top row in visual reading order
        for r in 0..rows {
            for c in 0..cols {
                let dst_page = unsafe {
                    (api.fpdf_page_new)(
                        out_doc.doc,
                        out_idx,
                        tile_w as c_double,
                        tile_h as c_double,
                    )
                };
                if dst_page.is_null() {
                    unsafe { (api.fpdf_close_xobject)(xobj) };
                    return Err(PdfError::Other("FPDFPage_New failed".into()));
                }
                let form = unsafe { (api.fpdf_new_form_object_from_xobject)(xobj) };
                if !form.is_null() {
                    // Place full source page shifted so tile (r, c) sits at [0..tile_w, 0..tile_h].
                    // In PDF Y-up coords, row 0 is at the top, so target bottom is -(rows - 1 - r) * tile_h.
                    let tl = -((c as f32) * tile_w);
                    let tb = -(((rows - 1 - r) as f32) * tile_h);
                    let tr = tl + disp_w;
                    let tt = tb + disp_h;
                    let m = xobject_placement_matrix(src_box, src_rot, [tl, tb, tr, tt]);
                    unsafe {
                        (api.fpdf_page_obj_transform)(form, m[0], m[1], m[2], m[3], m[4], m[5]);
                        (api.fpdf_page_insert_object)(dst_page, form);
                        (api.fpdf_page_generate_content)(dst_page);
                    }
                }
                unsafe { (api.fpdf_close_page)(dst_page) };
                out_idx += 1;
            }
        }
        unsafe { (api.fpdf_close_xobject)(xobj) };
    }

    out_doc.save_to_bytes()
}

pub fn resize_pages(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    target_w_pt: f32,
    target_h_pt: f32,
    fit_mode: FitMode,
) -> PdfResult<Vec<u8>> {
    let total = doc.page_count();
    let target_set: std::collections::HashSet<usize> = pages.iter().copied().collect();
    let out_doc = OwnedDoc::new_empty(api)?;
    let mut out_idx: c_int = 0;

    for p_idx in 0..total {
        if !target_set.contains(&p_idx) {
            let src_idx = p_idx as c_int;
            unsafe {
                (api.fpdf_import_pages_by_index)(out_doc.doc, doc.doc, &src_idx, 1, out_idx);
            }
            out_idx += 1;
            continue;
        }

        let src_page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = src_page.geometry();
        let src_box = geom.visible_box();
        let src_rot = geom.rotation;
        let (sw, sh) = geom.display_size();
        drop(src_page);

        let (dw, dh, ox, oy) = match fit_mode {
            FitMode::Stretch => (target_w_pt, target_h_pt, 0.0, 0.0),
            FitMode::Fit => {
                let s = (target_w_pt / sw).min(target_h_pt / sh);
                let nw = sw * s;
                let nh = sh * s;
                (nw, nh, (target_w_pt - nw) * 0.5, (target_h_pt - nh) * 0.5)
            }
            FitMode::Fill => {
                let s = (target_w_pt / sw).max(target_h_pt / sh);
                let nw = sw * s;
                let nh = sh * s;
                (nw, nh, (target_w_pt - nw) * 0.5, (target_h_pt - nh) * 0.5)
            }
        };

        let dst_page = unsafe {
            (api.fpdf_page_new)(
                out_doc.doc,
                out_idx,
                target_w_pt as c_double,
                target_h_pt as c_double,
            )
        };
        if dst_page.is_null() {
            return Err(PdfError::Other("FPDFPage_New failed".into()));
        }
        let xobj = unsafe { (api.fpdf_new_xobject_from_page)(out_doc.doc, doc.doc, p_idx as c_int) };
        if !xobj.is_null() {
            let form = unsafe { (api.fpdf_new_form_object_from_xobject)(xobj) };
            if !form.is_null() {
                let m = xobject_placement_matrix(src_box, src_rot, [ox, oy, ox + dw, oy + dh]);
                unsafe {
                    (api.fpdf_page_obj_transform)(form, m[0], m[1], m[2], m[3], m[4], m[5]);
                    (api.fpdf_page_insert_object)(dst_page, form);
                    (api.fpdf_page_generate_content)(dst_page);
                }
            }
            unsafe { (api.fpdf_close_xobject)(xobj) };
        }
        unsafe { (api.fpdf_close_page)(dst_page) };
        out_idx += 1;
    }

    out_doc.save_to_bytes()
}

pub fn organize_pages(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    steps: &[OrganizeStep],
) -> PdfResult<Vec<u8>> {
    if steps.is_empty() {
        return Err(PdfError::Other("Document must retain at least 1 page".into()));
    }
    let out_doc = OwnedDoc::new_empty(api)?;
    let mut ext_docs: HashMap<String, OwnedDoc> = HashMap::new();
    let mut out_idx: c_int = 0;

    for step in steps {
        match step {
            OrganizeStep::ExistingPage {
                page_index,
                rotate_delta,
            } => {
                let src_idx = *page_index as c_int;
                let ok = unsafe {
                    (api.fpdf_import_pages_by_index)(out_doc.doc, doc.doc, &src_idx, 1, out_idx)
                };
                if ok == 0 {
                    return Err(PdfError::PageOutOfRange(*page_index, doc.page_count()));
                }
                if *rotate_delta != 0 {
                    let p = OwnedPage::load(api, out_doc.doc, out_idx as usize)?;
                    let cur = unsafe { (api.fpdf_page_get_rotation)(p.page) };
                    unsafe {
                        (api.fpdf_page_set_rotation)(p.page, (cur + rotate_delta).rem_euclid(4));
                    }
                }
                out_idx += 1;
            }
            OrganizeStep::BlankPage {
                width_pt,
                height_pt,
            } => {
                let p = unsafe {
                    (api.fpdf_page_new)(
                        out_doc.doc,
                        out_idx,
                        (*width_pt).max(72.0) as c_double,
                        (*height_pt).max(72.0) as c_double,
                    )
                };
                if !p.is_null() {
                    unsafe { (api.fpdf_close_page)(p) };
                }
                out_idx += 1;
            }
            OrganizeStep::ExternalPdfPage {
                path,
                page_index,
                rotate_delta,
            } => {
                if !ext_docs.contains_key(path) {
                    let bytes = std::fs::read(path)?;
                    let ed = OwnedDoc::from_bytes(api, bytes, None)?;
                    ext_docs.insert(path.clone(), ed);
                }
                let ext = ext_docs.get(path).unwrap();
                let src_idx = *page_index as c_int;
                let ok = unsafe {
                    (api.fpdf_import_pages_by_index)(out_doc.doc, ext.doc, &src_idx, 1, out_idx)
                };
                if ok == 0 {
                    return Err(PdfError::PageOutOfRange(*page_index, ext.page_count()));
                }
                if *rotate_delta != 0 {
                    let p = OwnedPage::load(api, out_doc.doc, out_idx as usize)?;
                    let cur = unsafe { (api.fpdf_page_get_rotation)(p.page) };
                    unsafe {
                        (api.fpdf_page_set_rotation)(p.page, (cur + rotate_delta).rem_euclid(4));
                    }
                }
                out_idx += 1;
            }
            OrganizeStep::ExternalImagePage {
                path,
                width_pt,
                height_pt,
                rotate_delta,
            } => {
                let bytes = std::fs::read(path)?;
                append_image_page(api, &out_doc, out_idx, &bytes, *width_pt, *height_pt, false)?;
                if *rotate_delta != 0 {
                    let p = OwnedPage::load(api, out_doc.doc, out_idx as usize)?;
                    let cur = unsafe { (api.fpdf_page_get_rotation)(p.page) };
                    unsafe {
                        (api.fpdf_page_set_rotation)(p.page, (cur + rotate_delta).rem_euclid(4));
                    }
                }
                out_idx += 1;
            }
        }
    }

    out_doc.save_to_bytes()
}

pub fn append_image_page(
    api: &PdfiumApi,
    out_doc: &OwnedDoc,
    out_idx: c_int,
    img_bytes: &[u8],
    page_w: f32,
    page_h: f32,
    turn_to_image: bool,
) -> PdfResult<()> {
    let mut prepared = prepare_image_for_pdf(img_bytes)?;
    let (iw, ih) = (prepared.width, prepared.height);

    let mut pw = page_w.max(72.0);
    let mut ph = page_h.max(72.0);
    if turn_to_image && ((iw > ih && pw < ph) || (iw < ih && pw > ph)) {
        std::mem::swap(&mut pw, &mut ph);
    }
    let margin = 24.0f32.min(pw * 0.05);
    let max_w = (pw - margin * 2.0).max(10.0);
    let max_h = (ph - margin * 2.0).max(10.0);
    let scale = (max_w / (iw as f32)).min(max_h / (ih as f32));
    let draw_w = (iw as f32 * scale) as f64;
    let draw_h = (ih as f32 * scale) as f64;
    let ox = ((pw as f64) - draw_w) * 0.5;
    let oy = ((ph as f64) - draw_h) * 0.5;

    unsafe {
        let page = (api.fpdf_page_new)(out_doc.doc, out_idx, pw as c_double, ph as c_double);
        if page.is_null() {
            return Err(PdfError::Other("FPDFPage_New failed".into()));
        }
        let img_obj = (api.fpdf_page_obj_new_image_obj)(out_doc.doc);
        if img_obj.is_null() {
            (api.fpdf_close_page)(page);
            return Err(PdfError::Other("FPDFPageObj_NewImageObj failed".into()));
        }
        let res = load_prepared_image_into_obj(api, page, img_obj, &mut prepared, img_bytes);
        if let Err(e) = res {
            (api.fpdf_page_obj_destroy)(img_obj);
            (api.fpdf_close_page)(page);
            return Err(e);
        }
        (api.fpdf_image_obj_set_matrix)(img_obj, draw_w, 0.0, 0.0, draw_h, ox, oy);
        (api.fpdf_page_insert_object)(page, img_obj);
        let gen_ok = (api.fpdf_page_generate_content)(page);
        (api.fpdf_close_page)(page);
        if gen_ok == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

/// Detect dominant text orientation on each page and return recommended 90-deg rotation steps.
pub fn detect_smart_auto_rotate(api: &PdfiumApi, doc: &OwnedDoc) -> PdfResult<Vec<(usize, i32)>> {
    let total = doc.page_count();
    let mut recommendations = Vec::new();

    for p_idx in 0..total {
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let page_rot = unsafe { (api.fpdf_page_get_rotation)(page.page) }.rem_euclid(4);
        let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
        if text_page.is_null() {
            recommendations.push((p_idx, 0));
            continue;
        }
        let count = unsafe { (api.fpdf_text_count_chars)(text_page) }.clamp(0, 600);
        let mut buckets = [0usize; 4]; // visual CW 0°, 90°, 180°, 270°
        for ci in 0..count {
            let ch = unsafe { (api.fpdf_text_get_unicode)(text_page, ci) };
            if ch <= 32 {
                continue;
            }
            let rad = unsafe { (api.fpdf_text_get_char_angle)(text_page, ci) };
            if !rad.is_finite() || rad < 0.0 {
                continue;
            }
            let deg = (rad.to_degrees() + (page_rot as f32) * 90.0).rem_euclid(360.0);
            let bucket = (((deg + 45.0) / 90.0).floor() as usize) % 4;
            buckets[bucket] += 1;
        }
        unsafe { (api.fpdf_text_close_page)(text_page) };

        let best = buckets
            .iter()
            .enumerate()
            .max_by_key(|(_, &c)| c)
            .map(|(i, _)| i)
            .unwrap_or(0);
        let delta = match best {
            1 => 3,
            2 => 2,
            3 => 1,
            _ => 0,
        };
        recommendations.push((p_idx, delta));
    }

    Ok(recommendations)
}
