use crate::coords::xobject_placement_matrix;
use crate::fonts;
use crate::render;
use crate::organize::append_image_page;
use crate::pdfium_ffi::{
    to_utf16_null, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_BITMAP_BGRA,
    FPDF_FONT_TRUETYPE,
};
use crate::render::render_page_bgra;
use crate::types::{MergeInput, PageNumberConfig, PdfError, PdfResult, WatermarkConfig};
use std::ffi::{c_double, c_float, c_int, c_uint, c_ulong, c_void};

pub fn split_pdf_by_ranges(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    ranges: &[Vec<usize>],
) -> PdfResult<Vec<Vec<u8>>> {
    let total = doc.page_count();
    let mut outputs = Vec::with_capacity(ranges.len());
    for group in ranges {
        if group.is_empty() {
            continue;
        }
        let out_doc = OwnedDoc::new_empty(api)?;
        let indices: Vec<c_int> = group
            .iter()
            .filter(|&&p| p < total)
            .map(|&p| p as c_int)
            .collect();
        if indices.is_empty() {
            return Err(PdfError::Other("Split range contains no valid pages".into()));
        }
        let ok = unsafe {
            (api.fpdf_import_pages_by_index)(
                out_doc.doc,
                doc.doc,
                indices.as_ptr(),
                indices.len() as c_ulong,
                0,
            )
        };
        if ok == 0 {
            return Err(PdfError::Other("FPDF_ImportPagesByIndex failed".into()));
        }
        outputs.push(out_doc.save_to_bytes()?);
    }
    Ok(outputs)
}

pub fn extract_pages(api: &PdfiumApi, doc: &OwnedDoc, pages: &[usize]) -> PdfResult<Vec<u8>> {
    let total = doc.page_count();
    let indices: Vec<c_int> = pages
        .iter()
        .filter(|&&p| p < total)
        .map(|&p| p as c_int)
        .collect();
    if indices.is_empty() {
        return Err(PdfError::Other("No valid pages selected for extraction".into()));
    }
    let out_doc = OwnedDoc::new_empty(api)?;
    let ok = unsafe {
        (api.fpdf_import_pages_by_index)(
            out_doc.doc,
            doc.doc,
            indices.as_ptr(),
            indices.len() as c_ulong,
            0,
        )
    };
    if ok == 0 {
        return Err(PdfError::Other("FPDF_ImportPagesByIndex failed".into()));
    }
    out_doc.save_to_bytes()
}

pub fn merge_files(
    api: &PdfiumApi,
    inputs: &[MergeInput],
    flatten_dpi: Option<u32>,
) -> PdfResult<Vec<u8>> {
    if inputs.is_empty() {
        return Err(PdfError::Other("No input files to merge".into()));
    }
    let out_doc = OwnedDoc::new_empty(api)?;
    let mut out_idx: c_int = 0;

    for item in inputs {
        match item {
            MergeInput::Pdf { path } => {
                let bytes = std::fs::read(path)?;
                let src_doc = OwnedDoc::from_bytes(api, bytes, None)?;
                let cnt = src_doc.page_count();
                if let Some(dpi) = flatten_dpi {
                    let scale = (dpi as f32 / 72.0).clamp(1.0, 4.5);
                    for p_idx in 0..cnt {
                        let page = OwnedPage::load(api, src_doc.doc, p_idx)?;
                        let (pw, ph) = page.geometry().display_size();
                        drop(page);
                        let (bw, bh, mut bgra) = render_page_bgra(api, &src_doc, p_idx, scale, 4096)?;
                        unsafe {
                            let mut dst_page = (api.fpdf_page_new)(
                                out_doc.doc,
                                out_idx,
                                pw as c_double,
                                ph as c_double,
                            );
                            let bmp = (api.fpdf_bitmap_create_ex)(
                                bw as c_int,
                                bh as c_int,
                                FPDF_BITMAP_BGRA,
                                bgra.as_mut_ptr() as *mut c_void,
                                (bw * 4) as c_int,
                            );
                            if !bmp.is_null() {
                                let img_obj = (api.fpdf_page_obj_new_image_obj)(out_doc.doc);
                                if !img_obj.is_null() {
                                    if (api.fpdf_image_obj_set_bitmap)(&mut dst_page, 1, img_obj, bmp) != 0 {
                                        (api.fpdf_image_obj_set_matrix)(
                                            img_obj,
                                            pw as f64,
                                            0.0,
                                            0.0,
                                            ph as f64,
                                            0.0,
                                            0.0,
                                        );
                                        (api.fpdf_page_insert_object)(dst_page, img_obj);
                                        (api.fpdf_page_generate_content)(dst_page);
                                    } else {
                                        (api.fpdf_page_obj_destroy)(img_obj);
                                    }
                                }
                                (api.fpdf_bitmap_destroy)(bmp);
                            }
                            (api.fpdf_close_page)(dst_page);
                        }
                        out_idx += 1;
                    }
                } else {
                    let ok = unsafe {
                        (api.fpdf_import_pages_by_index)(
                            out_doc.doc,
                            src_doc.doc,
                            std::ptr::null(),
                            0,
                            out_idx,
                        )
                    };
                    if ok == 0 {
                        return Err(PdfError::Other(format!("Failed to import {}", path)));
                    }
                    out_idx += cnt as c_int;
                }
            }
            MergeInput::Image {
                path,
                width_pt,
                height_pt,
            } => {
                let bytes = std::fs::read(path)?;
                append_image_page(api, &out_doc, out_idx, &bytes, *width_pt, *height_pt)?;
                out_idx += 1;
            }
        }
    }

    out_doc.save_to_bytes()
}

fn place_source_page_in_rect(
    api: &PdfiumApi,
    out_doc: &OwnedDoc,
    dst_page: *mut c_void,
    src_doc: &OwnedDoc,
    src_page_index: usize,
    cell_rect: [f32; 4],
    draw_border: bool,
) -> PdfResult<()> {
    let src_page = OwnedPage::load(api, src_doc.doc, src_page_index)?;
    let geom = src_page.geometry();
    let src_box = geom.visible_box();
    let src_rot = geom.rotation;
    let (sw, sh) = geom.display_size();
    drop(src_page);

    let [cl, cb, cr, ct] = cell_rect;
    let cw = (cr - cl).max(1.0);
    let ch = (ct - cb).max(1.0);
    let scale = (cw / sw).min(ch / sh);
    let dw = sw * scale;
    let dh = sh * scale;
    let ox = cl + (cw - dw) * 0.5;
    let oy = cb + (ch - dh) * 0.5;

    let xobj =
        unsafe { (api.fpdf_new_xobject_from_page)(out_doc.doc, src_doc.doc, src_page_index as c_int) };
    if !xobj.is_null() {
        let form = unsafe { (api.fpdf_new_form_object_from_xobject)(xobj) };
        if !form.is_null() {
            let m = xobject_placement_matrix(src_box, src_rot, [ox, oy, ox + dw, oy + dh]);
            unsafe {
                (api.fpdf_page_obj_transform)(form, m[0], m[1], m[2], m[3], m[4], m[5]);
                (api.fpdf_page_insert_object)(dst_page, form);
            }
        }
        unsafe { (api.fpdf_close_xobject)(xobj) };
    }

    if draw_border {
        unsafe {
            let rect_obj = (api.fpdf_page_obj_create_new_rect)(cl, cb, cw, ch);
            if !rect_obj.is_null() {
                (api.fpdf_page_obj_set_stroke_color)(rect_obj, 180, 185, 195, 255);
                (api.fpdf_page_obj_set_stroke_width)(rect_obj, 0.5);
                (api.fpdf_path_set_draw_mode)(rect_obj, 0, 1);
                (api.fpdf_page_insert_object)(dst_page, rect_obj);
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn build_nup_pdf(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    cols: u32,
    rows: u32,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    margin_pt: f32,
    gap_pt: f32,
    draw_border: bool,
) -> PdfResult<Vec<u8>> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let per_sheet = (cols * rows) as usize;
    let total = doc.page_count();
    let out_doc = OwnedDoc::new_empty(api)?;

    let cell_w = ((sheet_w_pt - margin_pt * 2.0 - gap_pt * (cols - 1) as f32) / cols as f32).max(10.0);
    let cell_h = ((sheet_h_pt - margin_pt * 2.0 - gap_pt * (rows - 1) as f32) / rows as f32).max(10.0);

    let mut out_idx: c_int = 0;
    for chunk_start in (0..total).step_by(per_sheet) {
        let dst_page = unsafe {
            (api.fpdf_page_new)(
                out_doc.doc,
                out_idx,
                sheet_w_pt as c_double,
                sheet_h_pt as c_double,
            )
        };
        if dst_page.is_null() {
            return Err(PdfError::Other("FPDFPage_New failed".into()));
        }

        for slot in 0..per_sheet {
            let src_idx = chunk_start + slot;
            if src_idx >= total {
                break;
            }
            let r = (slot as u32) / cols;
            let c = (slot as u32) % cols;
            let x0 = margin_pt + (c as f32) * (cell_w + gap_pt);
            let y0 = sheet_h_pt - margin_pt - ((r + 1) as f32) * cell_h - (r as f32) * gap_pt;
            place_source_page_in_rect(
                api,
                &out_doc,
                dst_page,
                doc,
                src_idx,
                [x0, y0, x0 + cell_w, y0 + cell_h],
                draw_border,
            )?;
        }

        unsafe {
            (api.fpdf_page_generate_content)(dst_page);
            (api.fpdf_close_page)(dst_page);
        }
        out_idx += 1;
    }

    out_doc.save_to_bytes()
}

pub fn build_booklet_pdf(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    sheet_w_pt: f32,
    sheet_h_pt: f32,
    gutter_pt: f32,
    draw_fold_line: bool,
    rtl: bool,
) -> PdfResult<Vec<u8>> {
    let orig_count = doc.page_count();
    if orig_count == 0 {
        return Err(PdfError::Other("Cannot build booklet from empty PDF".into()));
    }
    let padded = ((orig_count + 3) / 4) * 4;
    let sheets = padded / 4;
    let out_doc = OwnedDoc::new_empty(api)?;

    let margin = 12.0f32;
    let half_w = ((sheet_w_pt - margin * 2.0 - gutter_pt) * 0.5).max(20.0);
    let inner_h = (sheet_h_pt - margin * 2.0).max(20.0);
    let left_rect = [margin, margin, margin + half_w, margin + inner_h];
    let right_rect = [
        margin + half_w + gutter_pt,
        margin,
        margin + half_w * 2.0 + gutter_pt,
        margin + inner_h,
    ];

    let mut out_idx: c_int = 0;
    for s in 0..sheets {
        let sides = [
            // Front: [N-1-2s, 2s] (or swapped for RTL)
            if rtl {
                (2 * s, padded - 1 - 2 * s)
            } else {
                (padded - 1 - 2 * s, 2 * s)
            },
            // Back: [2s+1, N-2-2s]
            if rtl {
                (padded - 2 - 2 * s, 2 * s + 1)
            } else {
                (2 * s + 1, padded - 2 - 2 * s)
            },
        ];

        for (left_p, right_p) in sides {
            let dst_page = unsafe {
                (api.fpdf_page_new)(
                    out_doc.doc,
                    out_idx,
                    sheet_w_pt as c_double,
                    sheet_h_pt as c_double,
                )
            };
            if dst_page.is_null() {
                return Err(PdfError::Other("FPDFPage_New failed".into()));
            }
            if left_p < orig_count {
                place_source_page_in_rect(api, &out_doc, dst_page, doc, left_p, left_rect, false)?;
            }
            if right_p < orig_count {
                place_source_page_in_rect(
                    api,
                    &out_doc,
                    dst_page,
                    doc,
                    right_p,
                    right_rect,
                    false,
                )?;
            }
            if draw_fold_line {
                let mid_x = sheet_w_pt * 0.5;
                unsafe {
                    let path = (api.fpdf_page_obj_create_new_path)(mid_x, 8.0);
                    if !path.is_null() {
                        (api.fpdf_path_line_to)(path, mid_x, sheet_h_pt - 8.0);
                        (api.fpdf_page_obj_set_stroke_color)(path, 165, 175, 190, 220);
                        (api.fpdf_page_obj_set_stroke_width)(path, 0.5);
                        let dashes: [c_float; 2] = [4.0, 4.0];
                        (api.fpdf_page_obj_set_dash_array)(path, dashes.as_ptr(), 2, 0.0);
                        (api.fpdf_path_set_draw_mode)(path, 0, 1);
                        (api.fpdf_page_insert_object)(dst_page, path);
                    }
                }
            }
            unsafe {
                (api.fpdf_page_generate_content)(dst_page);
                (api.fpdf_close_page)(dst_page);
            }
            out_idx += 1;
        }
    }

    out_doc.save_to_bytes()
}

fn to_roman_upper(n: i32) -> String {
    if n <= 0 || n >= 4000 {
        return n.to_string();
    }
    const TABLE: &[(i32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut rem = n;
    let mut out = String::new();
    for &(val, sym) in TABLE {
        while rem >= val {
            out.push_str(sym);
            rem -= val;
        }
    }
    out
}

fn to_alpha_upper(n: i32) -> String {
    if n <= 0 {
        return n.to_string();
    }
    let mut rem = n;
    let mut chars = Vec::new();
    while rem > 0 {
        rem -= 1;
        chars.push((b'A' + (rem % 26) as u8) as char);
        rem /= 26;
    }
    chars.into_iter().rev().collect()
}

pub fn format_page_number(template: &str, num: i32, total: usize) -> String {
    let roman_upper = to_roman_upper(num);
    let roman_lower = roman_upper.to_lowercase();
    let alpha_upper = to_alpha_upper(num);
    let alpha_lower = alpha_upper.to_lowercase();
    template
        .replace("{n:03}", &format!("{:03}", num.max(0)))
        .replace("{total:03}", &format!("{:03}", total))
        .replace("{n:02}", &format!("{:02}", num.max(0)))
        .replace("{total:02}", &format!("{:02}", total))
        .replace("{ROMAN}", &roman_upper)
        .replace("{roman}", &roman_lower)
        .replace("{ALPHA}", &alpha_upper)
        .replace("{alpha}", &alpha_lower)
        .replace("{n}", &num.to_string())
        .replace("{total}", &total.to_string())
}

pub fn add_page_numbers(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    cfg: &PageNumberConfig,
) -> PdfResult<()> {
    let total = doc.page_count();
    let font_bytes = fonts::load_font_bytes(&cfg.font_family, false, false)?;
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
        return Err(PdfError::Font("FPDFText_LoadFont failed".into()));
    }

    for (idx_in_sel, &p_idx) in cfg.pages.iter().enumerate() {
        if p_idx >= total {
            continue;
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let (disp_w, disp_h) = geom.display_size();

        let num = cfg.start_number + (idx_in_sel as i32);
        let label = format_page_number(&cfg.format, num, total);
        let approx_w = (label.chars().count() as f32) * cfg.font_size * 0.5;

        let vis_x = match cfg.position.as_str() {
            "top-left" | "bottom-left" => cfg.margin_pt,
            "top-right" | "bottom-right" => (disp_w - cfg.margin_pt - approx_w).max(4.0),
            "top-center" | "bottom-center" | _ => ((disp_w - approx_w) * 0.5).max(4.0),
        };
        let vis_y_from_top = if cfg.position.starts_with("top") {
            cfg.margin_pt + cfg.font_size
        } else {
            (disp_h - cfg.margin_pt).max(cfg.font_size)
        };
        let nx = (vis_x / disp_w.max(1.0)).clamp(0.0, 1.0);
        let ny = (vis_y_from_top / disp_h.max(1.0)).clamp(0.0, 1.0);
        let m = geom.upright_text_matrix(nx, ny, 0.0, 0.0, 0.0);

        unsafe {
            let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, cfg.font_size.max(6.0));
            if !tobj.is_null() {
                let u16s = to_utf16_null(&label);
                (api.fpdf_text_set_text)(tobj, u16s.as_ptr());
                (api.fpdf_page_obj_set_fill_color)(
                    tobj,
                    cfg.color_rgba[0] as c_uint,
                    cfg.color_rgba[1] as c_uint,
                    cfg.color_rgba[2] as c_uint,
                    cfg.color_rgba[3] as c_uint,
                );
                let mat = FsMatrix {
                    a: m[0],
                    b: m[1],
                    c: m[2],
                    d: m[3],
                    e: m[4],
                    f: m[5],
                };
                (api.fpdf_page_obj_set_matrix)(tobj, &mat);
                (api.fpdf_page_insert_object)(page.page, tobj);
                (api.fpdf_page_generate_content)(page.page);
            }
        }
    }

    unsafe { (api.fpdf_font_close)(fnt) };
    Ok(())
}

pub fn add_watermark(api: &PdfiumApi, doc: &OwnedDoc, cfg: &WatermarkConfig) -> PdfResult<()> {
    let total = doc.page_count();
    let font_bytes = fonts::load_font_bytes(&cfg.font_family, true, false)?;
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
        return Err(PdfError::Font("FPDFText_LoadFont failed".into()));
    }

    let rad = cfg.angle_deg.to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let size = cfg.font_size.max(10.0);
    let approx_w = (cfg.text.chars().count() as f32) * size * 0.52;

    for &p_idx in &cfg.pages {
        if p_idx >= total {
            continue;
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let dx_vis = -(approx_w * 0.5) * cos_a + (size * 0.35) * sin_a;
        let dy_vis = -(approx_w * 0.5) * sin_a - (size * 0.35) * cos_a;
        let m = geom.upright_text_matrix(0.5, 0.5, dx_vis, dy_vis, cfg.angle_deg);

        unsafe {
            let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, size);
            if !tobj.is_null() {
                let u16s = to_utf16_null(&cfg.text);
                (api.fpdf_text_set_text)(tobj, u16s.as_ptr());
                (api.fpdf_page_obj_set_fill_color)(
                    tobj,
                    cfg.color_rgba[0] as c_uint,
                    cfg.color_rgba[1] as c_uint,
                    cfg.color_rgba[2] as c_uint,
                    cfg.color_rgba[3] as c_uint,
                );
                let mat = FsMatrix {
                    a: m[0],
                    b: m[1],
                    c: m[2],
                    d: m[3],
                    e: m[4],
                    f: m[5],
                };
                (api.fpdf_page_obj_set_matrix)(tobj, &mat);
                (api.fpdf_page_insert_object)(page.page, tobj);
                (api.fpdf_page_generate_content)(page.page);
            }
        }
    }

    unsafe { (api.fpdf_font_close)(fnt) };
    Ok(())
}

pub fn export_pages_to_images(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    output_dir: &str,
    base_name: &str,
    format: &str,
    dpi: u32,
) -> PdfResult<Vec<String>> {
    let total = doc.page_count();
    let dir = std::path::Path::new(output_dir);
    std::fs::create_dir_all(dir)?;
    let scale = (dpi.clamp(72, 600) as f32) / 72.0;
    let is_jpg = format.eq_ignore_ascii_case("jpg") || format.eq_ignore_ascii_case("jpeg");
    let ext = if is_jpg { "jpg" } else { "png" };
    let mut out_files = Vec::new();

    for &p_idx in pages {
        if p_idx >= total {
            continue;
        }
        let (w, h, bgra) = render::render_page_bgra(api, doc, p_idx, scale, 16384)?;
        let bytes = if is_jpg {
            render::encode_bgra_to_jpeg(w, h, &bgra, 92)?
        } else {
            render::encode_bgra_to_rgb_png(w, h, &bgra)?
        };
        let file_name = format!("{}_page_{:03}.{}", base_name, p_idx + 1, ext);
        let out_path = dir.join(file_name);
        std::fs::write(&out_path, bytes)?;
        out_files.push(out_path.to_string_lossy().to_string());
    }
    Ok(out_files)
}

pub fn export_doc_to_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pages: &[usize],
    output_path: &str,
) -> PdfResult<String> {
    let total = doc.page_count();
    let mut out = String::new();
    for (pos, &p_idx) in pages.iter().enumerate() {
        if p_idx >= total {
            continue;
        }
        if pos > 0 {
            out.push_str("\r\n\r\n");
        }
        out.push_str(&format!("--- Page {} ---\r\n", p_idx + 1));
        let txt = render::extract_page_text(api, doc, p_idx)?;
        out.push_str(&txt);
    }
    if let Some(parent) = std::path::Path::new(output_path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(output_path, out.as_bytes())?;
    Ok(output_path.to_string())
}
