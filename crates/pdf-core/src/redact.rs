use crate::objects::mul_fs_matrix;
use crate::pdfium_ffi::{
    FpdfPage, FpdfPageObject, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_BITMAP_BGRA,
    FPDF_FILLMODE_WINDING, FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE, FPDF_PAGEOBJ_PATH, FPDF_PAGEOBJ_TEXT,
};
use crate::types::{NormRect, PdfError, PdfResult};
use std::ffi::{c_int, c_uint, c_ulong, c_void};

fn rects_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1]
}

/// Bounds `[left, bottom, right, top]` of `obj` after applying `m`.
fn transformed_bounds(api: &PdfiumApi, obj: FpdfPageObject, m: &FsMatrix) -> Option<[f32; 4]> {
    let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } == 0 {
        return None;
    }
    let corners = [(l, b), (r, b), (l, t), (r, t)]
        .map(|(x, y)| (m.a * x + m.c * y + m.e, m.b * x + m.d * y + m.f));
    let fold = |f: fn(f32, f32) -> f32, pick: fn((f32, f32)) -> f32| {
        corners.iter().copied().map(pick).reduce(f).unwrap_or(0.0)
    };
    Some([
        fold(f32::min, |c| c.0),
        fold(f32::min, |c| c.1),
        fold(f32::max, |c| c.0),
        fold(f32::max, |c| c.1),
    ])
}

/// Whether anything drawn inside a Form XObject falls under a redaction box. Content that cannot
/// be inspected counts as a hit, so redaction never claims to have removed it.
fn form_content_under_boxes(
    api: &PdfiumApi,
    form: FpdfPageObject,
    parent: &FsMatrix,
    boxes: &[[f32; 4]],
    depth: usize,
) -> bool {
    let (Some(count), Some(get)) = (api.fpdf_form_obj_count_objects, api.fpdf_form_obj_get_object)
    else {
        return true;
    };
    if depth > 8 {
        return true;
    }
    let mut own = FsMatrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
    unsafe { (api.fpdf_page_obj_get_matrix)(form, &mut own) };
    let total = mul_fs_matrix(parent, &own);
    let n = unsafe { count(form) }.max(0) as c_ulong;
    (0..n).any(|i| {
        let child = unsafe { get(form, i) };
        if child.is_null() {
            return true;
        }
        if unsafe { (api.fpdf_page_obj_get_type)(child) } == FPDF_PAGEOBJ_FORM {
            return form_content_under_boxes(api, child, &total, boxes, depth + 1);
        }
        transformed_bounds(api, child, &total)
            .is_none_or(|bounds| boxes.iter().any(|&b| rects_overlap(bounds, b)))
    })
}

fn scrub_image_object(
    api: &PdfiumApi,
    page_ptr: FpdfPage,
    obj: FpdfPageObject,
    obj_bounds: [f32; 4],
    redact_boxes: &[[f32; 4]],
    fill_rgba: [u8; 4],
) {
    let bmp = unsafe { (api.fpdf_image_obj_get_bitmap)(obj) };
    if bmp.is_null() {
        return;
    }
    let fmt = unsafe { (api.fpdf_bitmap_get_format)(bmp) };
    let bw = unsafe { (api.fpdf_bitmap_get_width)(bmp) } as usize;
    let bh = unsafe { (api.fpdf_bitmap_get_height)(bmp) } as usize;
    let stride = unsafe { (api.fpdf_bitmap_get_stride)(bmp) } as usize;
    let buf_ptr = unsafe { (api.fpdf_bitmap_get_buffer)(bmp) } as *const u8;

    if buf_ptr.is_null() || bw == 0 || bh == 0 || (fmt != 1 && fmt != 2 && fmt != 3 && fmt != 4) {
        unsafe { (api.fpdf_bitmap_destroy)(bmp) };
        return;
    }

    let mut bgra = vec![0u8; bw * bh * 4];
    unsafe {
        for y in 0..bh {
            let src_row = std::slice::from_raw_parts(buf_ptr.add(y * stride), stride);
            let dst_row = &mut bgra[y * bw * 4..(y + 1) * bw * 4];
            match fmt {
                1 => {
                    // Grayscale 1 bpp
                    for x in 0..bw {
                        let g = src_row[x];
                        let o = x * 4;
                        dst_row[o] = g;
                        dst_row[o + 1] = g;
                        dst_row[o + 2] = g;
                        dst_row[o + 3] = 255;
                    }
                }
                2 => {
                    // BGR 3 bpp
                    for x in 0..bw {
                        let s = x * 3;
                        let o = x * 4;
                        dst_row[o] = src_row[s];
                        dst_row[o + 1] = src_row[s + 1];
                        dst_row[o + 2] = src_row[s + 2];
                        dst_row[o + 3] = 255;
                    }
                }
                3 => {
                    // BGRx 4 bpp
                    for x in 0..bw {
                        let o = x * 4;
                        dst_row[o] = src_row[o];
                        dst_row[o + 1] = src_row[o + 1];
                        dst_row[o + 2] = src_row[o + 2];
                        dst_row[o + 3] = 255;
                    }
                }
                _ => {
                    // BGRA 4 bpp
                    dst_row.copy_from_slice(&src_row[..bw * 4]);
                }
            }
        }
        (api.fpdf_bitmap_destroy)(bmp);
    }

    let [ol, ob, or_, ot] = obj_bounds;
    let ow = (or_ - ol).abs().max(0.01);
    let oh = (ot - ob).abs().max(0.01);

    let mut scrubbed = false;
    for &rb in redact_boxes {
        if !rects_overlap(obj_bounds, rb) {
            continue;
        }
        let ix0 = ol.max(rb[0]);
        let iy0 = ob.max(rb[1]);
        let ix1 = or_.min(rb[2]);
        let iy1 = ot.min(rb[3]);
        if ix1 <= ix0 || iy1 <= iy0 {
            continue;
        }

        let u0 = ((ix0 - ol) / ow).clamp(0.0, 1.0);
        let u1 = ((ix1 - ol) / ow).clamp(0.0, 1.0);
        let v0 = ((ot - iy1) / oh).clamp(0.0, 1.0);
        let v1 = ((ot - iy0) / oh).clamp(0.0, 1.0);

        let px0 = (u0 * bw as f32).floor().max(0.0) as usize;
        let px1 = (u1 * bw as f32).ceil().min(bw as f32) as usize;
        let py0 = (v0 * bh as f32).floor().max(0.0) as usize;
        let py1 = (v1 * bh as f32).ceil().min(bh as f32) as usize;

        for y in py0..py1 {
            for x in px0..px1 {
                let o = (y * bw + x) * 4;
                bgra[o] = fill_rgba[2];
                bgra[o + 1] = fill_rgba[1];
                bgra[o + 2] = fill_rgba[0];
                bgra[o + 3] = 255;
            }
        }
        scrubbed = true;
    }

    if !scrubbed {
        return;
    }

    let mut mat = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    let has_mat = unsafe { (api.fpdf_page_obj_get_matrix)(obj, &mut mat) } != 0;

    unsafe {
        let new_bmp = (api.fpdf_bitmap_create_ex)(
            bw as c_int,
            bh as c_int,
            FPDF_BITMAP_BGRA,
            bgra.as_mut_ptr() as *mut c_void,
            (bw * 4) as c_int,
        );
        if !new_bmp.is_null() {
            let mut p = page_ptr;
            (api.fpdf_image_obj_set_bitmap)(&mut p, 1, obj, new_bmp);
            if has_mat {
                (api.fpdf_page_obj_set_matrix)(obj, &mat);
            }
            (api.fpdf_bitmap_destroy)(new_bmp);
        }
    }
}

pub fn apply_redactions(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    rects: &[NormRect],
    fill_rgba: [u8; 4],
) -> PdfResult<()> {
    if rects.is_empty() {
        return Err(PdfError::Other("Redaction rects cannot be empty".into()));
    }

    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let pdf_boxes: Vec<[f32; 4]> = rects
        .iter()
        .map(|&nr| geom.norm_ui_rect_to_pdf(nr))
        .collect();

    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let mut to_remove: Vec<FpdfPageObject> = Vec::new();
    let mut images_to_scrub: Vec<(FpdfPageObject, [f32; 4])> = Vec::new();

    for oi in 0..count {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, oi as c_int) };
        if obj.is_null() {
            continue;
        }
        let mut l = 0.0f32;
        let mut b = 0.0f32;
        let mut r = 0.0f32;
        let mut t = 0.0f32;
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } == 0 {
            continue;
        }
        let ob = [l.min(r), b.min(t), l.max(r), b.max(t)];
        if !pdf_boxes.iter().any(|&rb| rects_overlap(ob, rb)) {
            continue;
        }

        let otype = unsafe { (api.fpdf_page_obj_get_type)(obj) };
        if otype == FPDF_PAGEOBJ_TEXT || otype == FPDF_PAGEOBJ_PATH {
            to_remove.push(obj);
        } else if otype == FPDF_PAGEOBJ_IMAGE {
            images_to_scrub.push((obj, ob));
        } else if otype == FPDF_PAGEOBJ_FORM {
            let identity = FsMatrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };
            if form_content_under_boxes(api, obj, &identity, &pdf_boxes, 0) {
                return Err(PdfError::Other(format!(
                    "REDACT_NESTED: page {} has content inside a grouped object under the marked area; \
                     it cannot be removed permanently",
                    page_index + 1
                )));
            }
        }
    }

    for (img_obj, ob) in images_to_scrub {
        scrub_image_object(api, page.page, img_obj, ob, &pdf_boxes, fill_rgba);
    }

    for obj in to_remove {
        unsafe {
            if (api.fpdf_page_remove_object)(page.page, obj) != 0 {
                (api.fpdf_page_obj_destroy)(obj);
            }
        }
    }

    for &[rl, rb, rr, rt] in &pdf_boxes {
        let rw = (rr - rl).abs().max(0.5);
        let rh = (rt - rb).abs().max(0.5);
        unsafe {
            let rect_obj = (api.fpdf_page_obj_create_new_rect)(rl, rb, rw, rh);
            if !rect_obj.is_null() {
                (api.fpdf_page_obj_set_fill_color)(
                    rect_obj,
                    fill_rgba[0] as c_uint,
                    fill_rgba[1] as c_uint,
                    fill_rgba[2] as c_uint,
                    fill_rgba[3] as c_uint,
                );
                (api.fpdf_path_set_draw_mode)(rect_obj, FPDF_FILLMODE_WINDING, 0);
                (api.fpdf_page_insert_object)(page.page, rect_obj);
            }
        }
    }

    unsafe {
        (api.fpdf_page_generate_content)(page.page);
    }
    Ok(())
}
