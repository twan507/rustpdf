use crate::fonts;
use crate::pdfium_ffi::{
    to_utf16_null, FsPointF, FsQuadPointsF, FsRectF, OwnedDoc, OwnedPage, PdfiumApi,
    FPDFANNOT_COLORTYPE_COLOR, FPDF_ANNOT_FLAG_PRINT, FPDF_ANNOT_HIGHLIGHT, FPDF_ANNOT_INK,
    FPDF_ANNOT_STAMP, FPDF_ANNOT_TEXT, FPDF_ANNOT_UNDERLINE, FPDF_BITMAP_BGRA,
    FPDF_FILLMODE_NONE, FPDF_FILLMODE_WINDING, FPDF_FONT_TRUETYPE, FPDF_PAGEOBJ_PATH,
    FPDF_PAGEOBJ_TEXT,
};
use crate::types::{AnnotationInfo, CreateAnnotationReq, NormRect, PdfError, PdfResult};
use std::ffi::{c_float, c_int, c_uint, c_ulong, c_void, CString};

fn subtype_name(st: c_int) -> &'static str {
    match st {
        1 => "text",
        5 => "square",
        9 => "highlight",
        10 => "underline",
        13 => "stamp",
        15 => "ink",
        _ => "other",
    }
}

fn norm_rect_to_pdf_rectf(geom: &crate::coords::PageGeometry, nr: NormRect) -> FsRectF {
    let [x0, y0, x1, y1] = geom.norm_ui_rect_to_pdf(nr);
    FsRectF {
        left: x0.min(x1),
        top: y0.max(y1),
        right: x0.max(x1),
        bottom: y0.min(y1),
    }
}

fn read_annot_contents(api: &PdfiumApi, annot: *mut c_void) -> Option<String> {
    let key = CString::new("Contents").ok()?;
    let bytes = unsafe {
        (api.fpdf_annot_get_string_value)(annot, key.as_ptr(), std::ptr::null_mut(), 0)
    };
    if bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize + 1) / 2];
    unsafe {
        (api.fpdf_annot_get_string_value)(annot, key.as_ptr(), buf.as_mut_ptr(), bytes as c_ulong);
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf16_lossy(&buf[..end]);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn list_page_annotations(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<Vec<AnnotationInfo>> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_get_annot_count)(page.page) }.max(0) as usize;
    let mut out = Vec::with_capacity(count);

    for i in 0..count {
        let annot = unsafe { (api.fpdf_page_get_annot)(page.page, i as c_int) };
        if annot.is_null() {
            continue;
        }
        let st = unsafe { (api.fpdf_annot_get_subtype)(annot) };
        let mut r = FsRectF::default();
        let norm_rect = if unsafe { (api.fpdf_annot_get_rect)(annot, &mut r) } != 0 {
            let min_x = r.left.min(r.right);
            let max_x = r.left.max(r.right);
            let min_y = r.bottom.min(r.top);
            let max_y = r.bottom.max(r.top);
            geom.pdf_rect_to_norm_ui([min_x, min_y, max_x, max_y])
        } else {
            NormRect {
                x: 0.0,
                y: 0.0,
                w: 0.0,
                h: 0.0,
            }
        };

        let (mut cr, mut cg, mut cb, mut ca) = (217u32, 74u32, 39u32, 255u32);
        unsafe {
            (api.fpdf_annot_get_color)(
                annot,
                FPDFANNOT_COLORTYPE_COLOR,
                &mut cr,
                &mut cg,
                &mut cb,
                &mut ca,
            );
        }
        let contents = read_annot_contents(api, annot);
        unsafe { (api.fpdf_page_close_annot)(annot) };

        out.push(AnnotationInfo {
            index: i,
            subtype: subtype_name(st).to_string(),
            norm_rect,
            color_rgba: [cr as u8, cg as u8, cb as u8, ca as u8],
            contents,
        });
    }

    Ok(out)
}

pub fn add_page_annotation(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    req: &CreateAnnotationReq,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();

    match req {
        CreateAnnotationReq::Highlight { rects, color_rgba }
        | CreateAnnotationReq::Underline { rects, color_rgba } => {
            if rects.is_empty() {
                return Err(PdfError::Other("Annotation rects cannot be empty".into()));
            }
            let subtype = if matches!(req, CreateAnnotationReq::Highlight { .. }) {
                FPDF_ANNOT_HIGHLIGHT
            } else {
                FPDF_ANNOT_UNDERLINE
            };
            let annot = unsafe { (api.fpdf_page_create_annot)(page.page, subtype) };
            if annot.is_null() {
                return Err(PdfError::Other("FPDFPage_CreateAnnot failed".into()));
            }
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN;

            for &nr in rects {
                let pr = norm_rect_to_pdf_rectf(&geom, nr);
                min_x = min_x.min(pr.left);
                min_y = min_y.min(pr.bottom);
                max_x = max_x.max(pr.right);
                max_y = max_y.max(pr.top);
                let qp = FsQuadPointsF {
                    x1: pr.left,
                    y1: pr.top,
                    x2: pr.right,
                    y2: pr.top,
                    x3: pr.left,
                    y3: pr.bottom,
                    x4: pr.right,
                    y4: pr.bottom,
                };
                unsafe { (api.fpdf_annot_append_attachment_points)(annot, &qp) };
            }

            let bounds = FsRectF {
                left: min_x,
                top: max_y,
                right: max_x,
                bottom: min_y,
            };
            unsafe {
                (api.fpdf_annot_set_rect)(annot, &bounds);
                (api.fpdf_annot_set_color)(
                    annot,
                    FPDFANNOT_COLORTYPE_COLOR,
                    color_rgba[0] as c_uint,
                    color_rgba[1] as c_uint,
                    color_rgba[2] as c_uint,
                    color_rgba[3] as c_uint,
                );
                (api.fpdf_annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
                (api.fpdf_page_close_annot)(annot);
            }
        }

        CreateAnnotationReq::Note {
            x,
            y,
            contents,
            color_rgba,
        } => {
            let annot = unsafe { (api.fpdf_page_create_annot)(page.page, FPDF_ANNOT_TEXT) };
            if annot.is_null() {
                return Err(PdfError::Other("FPDFPage_CreateAnnot(TEXT) failed".into()));
            }
            let (px, py) = geom.norm_ui_to_pdf_point(*x, *y);
            let half = 11.0f32;
            let rect = FsRectF {
                left: px - half,
                top: py + half,
                right: px + half,
                bottom: py - half,
            };
            let key = CString::new("Contents").unwrap();
            let u16s = to_utf16_null(contents);
            unsafe {
                (api.fpdf_annot_set_rect)(annot, &rect);
                (api.fpdf_annot_set_color)(
                    annot,
                    FPDFANNOT_COLORTYPE_COLOR,
                    color_rgba[0] as c_uint,
                    color_rgba[1] as c_uint,
                    color_rgba[2] as c_uint,
                    color_rgba[3] as c_uint,
                );
                (api.fpdf_annot_set_string_value)(annot, key.as_ptr(), u16s.as_ptr());
                (api.fpdf_annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
                (api.fpdf_page_close_annot)(annot);
            }
        }

        CreateAnnotationReq::Arrow {
            start,
            end,
            color_rgba,
            stroke_width,
            label,
        } => {
            let annot = unsafe { (api.fpdf_page_create_annot)(page.page, FPDF_ANNOT_STAMP) };
            if annot.is_null() {
                return Err(PdfError::Other("FPDFPage_CreateAnnot(STAMP) failed".into()));
            }
            let (x0, y0) = geom.norm_ui_to_pdf_point(start[0], start[1]);
            let (x1, y1) = geom.norm_ui_to_pdf_point(end[0], end[1]);
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len = (dx * dx + dy * dy).sqrt().max(1.0);
            let ux = dx / len;
            let uy = dy / len;
            let px = -uy;
            let py = ux;
            let head_len = (stroke_width * 4.5).clamp(8.0, 20.0).min(len * 0.45);
            let head_half_w = head_len * 0.45;
            let sw = stroke_width.clamp(0.5, 16.0);

            let bx = x1 - ux * head_len;
            let by = y1 - uy * head_len;
            let pad = head_half_w + sw + 18.0;
            let rect = FsRectF {
                left: x0.min(x1) - pad,
                top: y0.max(y1) + pad,
                right: x0.max(x1) + pad,
                bottom: y0.min(y1) - pad,
            };

            unsafe {
                (api.fpdf_annot_set_rect)(annot, &rect);

                // Shaft line
                let shaft = (api.fpdf_page_obj_create_new_path)(x0, y0);
                if !shaft.is_null() {
                    (api.fpdf_path_line_to)(shaft, bx, by);
                    (api.fpdf_page_obj_set_stroke_color)(
                        shaft,
                        color_rgba[0] as c_uint,
                        color_rgba[1] as c_uint,
                        color_rgba[2] as c_uint,
                        color_rgba[3] as c_uint,
                    );
                    (api.fpdf_page_obj_set_stroke_width)(shaft, sw);
                    (api.fpdf_path_set_draw_mode)(shaft, 0, 1);
                    (api.fpdf_annot_append_object)(annot, shaft);
                }

                // Filled triangular arrowhead
                let head = (api.fpdf_page_obj_create_new_path)(x1, y1);
                if !head.is_null() {
                    (api.fpdf_path_line_to)(head, bx + px * head_half_w, by + py * head_half_w);
                    (api.fpdf_path_line_to)(head, bx - px * head_half_w, by - py * head_half_w);
                    (api.fpdf_path_close)(head);
                    (api.fpdf_page_obj_set_fill_color)(
                        head,
                        color_rgba[0] as c_uint,
                        color_rgba[1] as c_uint,
                        color_rgba[2] as c_uint,
                        color_rgba[3] as c_uint,
                    );
                    (api.fpdf_path_set_draw_mode)(head, FPDF_FILLMODE_WINDING, 0);
                    (api.fpdf_annot_append_object)(annot, head);
                }

                // Optional measurement/callout label
                if let Some(txt) = label.as_deref().filter(|s| !s.trim().is_empty()) {
                    if let Ok(font_bytes) = fonts::load_font_bytes("Arial", true, false) {
                        let fnt = (api.fpdf_text_load_font)(
                            doc.doc,
                            font_bytes.as_ptr(),
                            font_bytes.len() as c_uint,
                            FPDF_FONT_TRUETYPE,
                            1,
                        );
                        if !fnt.is_null() {
                            let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, 10.0);
                            if !tobj.is_null() {
                                let u16s = to_utf16_null(txt);
                                (api.fpdf_text_set_text)(tobj, u16s.as_ptr());
                                (api.fpdf_page_obj_set_fill_color)(
                                    tobj,
                                    color_rgba[0] as c_uint,
                                    color_rgba[1] as c_uint,
                                    color_rgba[2] as c_uint,
                                    255,
                                );
                                let m = geom.upright_text_matrix(
                                    (start[0] + end[0]) * 0.5,
                                    (start[1] + end[1]) * 0.5,
                                    4.0,
                                    6.0,
                                    0.0,
                                );
                                let mat = crate::pdfium_ffi::FsMatrix {
                                    a: m[0],
                                    b: m[1],
                                    c: m[2],
                                    d: m[3],
                                    e: m[4],
                                    f: m[5],
                                };
                                (api.fpdf_page_obj_set_matrix)(tobj, &mat);
                                (api.fpdf_annot_append_object)(annot, tobj);
                            }
                            (api.fpdf_font_close)(fnt);
                        }
                    }
                    let key = CString::new("Contents").unwrap();
                    let u16s = to_utf16_null(txt);
                    (api.fpdf_annot_set_string_value)(annot, key.as_ptr(), u16s.as_ptr());
                }

                (api.fpdf_annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
                (api.fpdf_page_close_annot)(annot);
            }
        }

        CreateAnnotationReq::Ink {
            strokes,
            color_rgba,
            stroke_width,
        } => {
            if strokes.is_empty() {
                return Err(PdfError::Other("Ink strokes cannot be empty".into()));
            }
            let annot = unsafe { (api.fpdf_page_create_annot)(page.page, FPDF_ANNOT_INK) };
            if annot.is_null() {
                return Err(PdfError::Other("FPDFPage_CreateAnnot(INK) failed".into()));
            }
            let mut min_x = f32::MAX;
            let mut min_y = f32::MAX;
            let mut max_x = f32::MIN;
            let mut max_y = f32::MIN;

            for stroke in strokes {
                if stroke.is_empty() {
                    continue;
                }
                let mut pts: Vec<FsPointF> = Vec::with_capacity(stroke.len());
                for p in stroke {
                    let (px, py) = geom.norm_ui_to_pdf_point(p[0], p[1]);
                    min_x = min_x.min(px);
                    min_y = min_y.min(py);
                    max_x = max_x.max(px);
                    max_y = max_y.max(py);
                    pts.push(FsPointF { x: px, y: py });
                }
                unsafe {
                    (api.fpdf_annot_add_ink_stroke)(annot, pts.as_ptr(), pts.len());
                }
            }

            let pad = stroke_width.max(2.0);
            let rect = FsRectF {
                left: min_x - pad,
                top: max_y + pad,
                right: max_x + pad,
                bottom: min_y - pad,
            };
            unsafe {
                (api.fpdf_annot_set_rect)(annot, &rect);
                (api.fpdf_annot_set_color)(
                    annot,
                    FPDFANNOT_COLORTYPE_COLOR,
                    color_rgba[0] as c_uint,
                    color_rgba[1] as c_uint,
                    color_rgba[2] as c_uint,
                    color_rgba[3] as c_uint,
                );
                (api.fpdf_annot_set_border)(annot, 0.0, 0.0, *stroke_width as c_float);
                (api.fpdf_annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
                (api.fpdf_page_close_annot)(annot);
            }
        }

        CreateAnnotationReq::Stamp {
            image_path,
            png_bytes,
            rect: nr,
            remove_white_bg,
            white_threshold,
        } => {
            let img_bytes = if let Some(bytes) = png_bytes {
                bytes.clone()
            } else if let Some(path) = image_path {
                std::fs::read(path)?
            } else {
                return Err(PdfError::Other("Stamp requires image_path or png_bytes".into()));
            };

            let dyn_img = image::load_from_memory(&img_bytes)?;
            let rgba = dyn_img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let thr = (*white_threshold).max(30);
            let soft = thr.saturating_sub(24);

            for (i, px) in rgba.pixels().enumerate() {
                let [r, g, b, mut a] = px.0;
                if *remove_white_bg && a > 0 {
                    let min_c = r.min(g).min(b);
                    if min_c >= thr {
                        a = 0;
                    } else if min_c > soft {
                        let ratio = (thr - min_c) as f32 / (thr - soft) as f32;
                        a = ((a as f32) * ratio).round().clamp(0.0, 255.0) as u8;
                    }
                }
                let off = i * 4;
                bgra[off] = b;
                bgra[off + 1] = g;
                bgra[off + 2] = r;
                bgra[off + 3] = a;
            }

            let pdf_rect = norm_rect_to_pdf_rectf(&geom, *nr);
            let rw = (pdf_rect.right - pdf_rect.left).abs().max(1.0);
            let rh = (pdf_rect.top - pdf_rect.bottom).abs().max(1.0);

            let annot = unsafe { (api.fpdf_page_create_annot)(page.page, FPDF_ANNOT_STAMP) };
            if annot.is_null() {
                return Err(PdfError::Other("FPDFPage_CreateAnnot(STAMP) failed".into()));
            }

            unsafe {
                (api.fpdf_annot_set_rect)(annot, &pdf_rect);
                let bmp = (api.fpdf_bitmap_create_ex)(
                    w as c_int,
                    h as c_int,
                    FPDF_BITMAP_BGRA,
                    bgra.as_mut_ptr() as *mut c_void,
                    (w * 4) as c_int,
                );
                if bmp.is_null() {
                    (api.fpdf_page_close_annot)(annot);
                    return Err(PdfError::Other("FPDFBitmap_CreateEx failed for stamp".into()));
                }
                let iobj = (api.fpdf_page_obj_new_image_obj)(doc.doc);
                if iobj.is_null() {
                    (api.fpdf_bitmap_destroy)(bmp);
                    (api.fpdf_page_close_annot)(annot);
                    return Err(PdfError::Other("FPDFPageObj_NewImageObj failed".into()));
                }
                (api.fpdf_image_obj_set_bitmap)(std::ptr::null_mut(), 0, iobj, bmp);
                (api.fpdf_image_obj_set_matrix)(
                    iobj,
                    rw as f64,
                    0.0,
                    0.0,
                    rh as f64,
                    pdf_rect.left as f64,
                    pdf_rect.bottom as f64,
                );
                (api.fpdf_annot_append_object)(annot, iobj);
                (api.fpdf_bitmap_destroy)(bmp);
                (api.fpdf_annot_set_flags)(annot, FPDF_ANNOT_FLAG_PRINT);
                (api.fpdf_page_close_annot)(annot);
            }
        }
    }

    unsafe { (api.fpdf_page_generate_content)(page.page) };
    Ok(())
}

pub fn update_page_annotation(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    annot_index: usize,
    new_rect: Option<NormRect>,
    new_color: Option<[u8; 4]>,
    new_contents: Option<&str>,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_get_annot_count)(page.page) }.max(0) as usize;
    if annot_index >= count {
        return Err(PdfError::Other(format!(
            "Annotation index {} out of range ({})",
            annot_index, count
        )));
    }
    let annot = unsafe { (api.fpdf_page_get_annot)(page.page, annot_index as c_int) };
    if annot.is_null() {
        return Err(PdfError::Other("FPDFPage_GetAnnot returned null".into()));
    }

    let subtype = unsafe { (api.fpdf_annot_get_subtype)(annot) };

    if let Some(nr) = new_rect {
        let mut old_r = FsRectF::default();
        let has_old = unsafe { (api.fpdf_annot_get_rect)(annot, &mut old_r) } != 0;
        let new_r = norm_rect_to_pdf_rectf(&geom, nr);

        unsafe {
            (api.fpdf_annot_set_rect)(annot, &new_r);
        }

        if has_old && (subtype == FPDF_ANNOT_STAMP || subtype == FPDF_ANNOT_INK) {
            let old_l = old_r.left.min(old_r.right);
            let old_right = old_r.left.max(old_r.right);
            let old_b = old_r.bottom.min(old_r.top);
            let old_t = old_r.bottom.max(old_r.top);
            let old_w = (old_right - old_l).abs().max(0.01);
            let old_h = (old_t - old_b).abs().max(0.01);

            let new_l = new_r.left.min(new_r.right);
            let new_right = new_r.left.max(new_r.right);
            let new_b = new_r.bottom.min(new_r.top);
            let new_t = new_r.bottom.max(new_r.top);
            let new_w = (new_right - new_l).abs().max(0.01);
            let new_h = (new_t - new_b).abs().max(0.01);

            let sx = (new_w / old_w) as f64;
            let sy = (new_h / old_h) as f64;
            let e = new_l as f64 - (old_l as f64) * sx;
            let f = new_b as f64 - (old_b as f64) * sy;

            let obj_count = unsafe { (api.fpdf_annot_get_object_count)(annot) }.max(0);
            for oi in 0..obj_count {
                let obj = unsafe { (api.fpdf_annot_get_object)(annot, oi) };
                if !obj.is_null() {
                    unsafe {
                        (api.fpdf_page_obj_transform)(obj, sx, 0.0, 0.0, sy, e, f);
                    }
                }
            }

            if subtype == FPDF_ANNOT_INK {
                if let (Some(get_cnt), Some(get_path), Some(rm_list)) = (
                    api.fpdf_annot_get_ink_list_count,
                    api.fpdf_annot_get_ink_list_path,
                    api.fpdf_annot_remove_ink_list,
                ) {
                    let path_cnt = unsafe { get_cnt(annot) } as usize;
                    if path_cnt > 0 {
                        let mut transformed_strokes: Vec<Vec<FsPointF>> =
                            Vec::with_capacity(path_cnt);
                        for pi in 0..path_cnt {
                            let pt_cnt = unsafe {
                                get_path(annot, pi as c_ulong, std::ptr::null_mut(), 0)
                            };
                            if pt_cnt == 0 {
                                continue;
                            }
                            let mut pts = vec![FsPointF::default(); pt_cnt];
                            let got =
                                unsafe { get_path(annot, pi as c_ulong, pts.as_mut_ptr(), pt_cnt) };
                            pts.truncate(got);
                            for pt in &mut pts {
                                pt.x = (pt.x as f64 * sx + e) as f32;
                                pt.y = (pt.y as f64 * sy + f) as f32;
                            }
                            if !pts.is_empty() {
                                transformed_strokes.push(pts);
                            }
                        }
                        if !transformed_strokes.is_empty() && unsafe { rm_list(annot) } != 0 {
                            for stroke in &transformed_strokes {
                                unsafe {
                                    (api.fpdf_annot_add_ink_stroke)(
                                        annot,
                                        stroke.as_ptr(),
                                        stroke.len(),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(rgba) = new_color {
        unsafe {
            (api.fpdf_annot_set_color)(
                annot,
                FPDFANNOT_COLORTYPE_COLOR,
                rgba[0] as c_uint,
                rgba[1] as c_uint,
                rgba[2] as c_uint,
                rgba[3] as c_uint,
            );
        }
        if subtype == FPDF_ANNOT_STAMP {
            let obj_count = unsafe { (api.fpdf_annot_get_object_count)(annot) }.max(0);
            for oi in 0..obj_count {
                let obj = unsafe { (api.fpdf_annot_get_object)(annot, oi) };
                if obj.is_null() {
                    continue;
                }
                let otype = unsafe { (api.fpdf_page_obj_get_type)(obj) };
                if otype == FPDF_PAGEOBJ_PATH {
                    let mut fill_mode: c_int = 0;
                    let mut stroke: c_int = 0;
                    if unsafe { (api.fpdf_path_get_draw_mode)(obj, &mut fill_mode, &mut stroke) }
                        != 0
                    {
                        if fill_mode != FPDF_FILLMODE_NONE {
                            unsafe {
                                (api.fpdf_page_obj_set_fill_color)(
                                    obj,
                                    rgba[0] as c_uint,
                                    rgba[1] as c_uint,
                                    rgba[2] as c_uint,
                                    rgba[3] as c_uint,
                                );
                            }
                        }
                        if stroke != 0 {
                            unsafe {
                                (api.fpdf_page_obj_set_stroke_color)(
                                    obj,
                                    rgba[0] as c_uint,
                                    rgba[1] as c_uint,
                                    rgba[2] as c_uint,
                                    rgba[3] as c_uint,
                                );
                            }
                        }
                    }
                } else if otype == FPDF_PAGEOBJ_TEXT {
                    unsafe {
                        (api.fpdf_page_obj_set_fill_color)(
                            obj,
                            rgba[0] as c_uint,
                            rgba[1] as c_uint,
                            rgba[2] as c_uint,
                            rgba[3] as c_uint,
                        );
                    }
                }
            }
        }
    }

    if let Some(txt) = new_contents {
        let key = CString::new("Contents").unwrap();
        let u16s = to_utf16_null(txt);
        unsafe {
            (api.fpdf_annot_set_string_value)(annot, key.as_ptr(), u16s.as_ptr());
        }
    }

    unsafe {
        (api.fpdf_page_close_annot)(annot);
        (api.fpdf_page_generate_content)(page.page);
    }
    Ok(())
}

pub fn delete_page_annotation(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    annot_index: usize,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_get_annot_count)(page.page) }.max(0) as usize;
    if annot_index >= count {
        return Err(PdfError::Other(format!(
            "Annotation index {} out of range ({})",
            annot_index, count
        )));
    }
    let ok = unsafe { (api.fpdf_page_remove_annot)(page.page, annot_index as c_int) };
    if ok == 0 {
        return Err(PdfError::Other("FPDFPage_RemoveAnnot failed".into()));
    }
    unsafe { (api.fpdf_page_generate_content)(page.page) };
    Ok(())
}

pub fn flatten_annotations(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
) -> PdfResult<()> {
    let total = doc.page_count();
    for &p_idx in pages {
        if p_idx >= total {
            continue;
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        unsafe {
            (api.fpdf_page_flatten)(page.page, crate::pdfium_ffi::FLAT_NORMALDISPLAY);
        }
    }
    Ok(())
}
