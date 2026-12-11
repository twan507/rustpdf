use crate::fonts;
use crate::objects;
use crate::pdfium_ffi::{
    to_utf16_null, FpdfFont, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi, FPDF_FONT_TRUETYPE,
};
use crate::types::{NormRect, PageObjectInfo, ParagraphInfo, PdfError, PdfResult, ReplaceParagraphReq};
use std::collections::HashSet;
use std::ffi::{c_int, c_uint};

struct VisualLine {
    obj_indices: Vec<usize>,
    norm_rect: NormRect,
    pdf_bounds: [f32; 4],
    text: String,
    font_name: String,
    font_size: f32,
    fill_rgba: [u8; 4],
}

fn union_norm(a: NormRect, b: NormRect) -> NormRect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = (a.x + a.w).max(b.x + b.w);
    let max_y = (a.y + a.h).max(b.y + b.h);
    NormRect {
        x: min_x,
        y: min_y,
        w: (max_x - min_x).max(0.001),
        h: (max_y - min_y).max(0.001),
    }
}

fn union_bounds(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn clean_font_family(raw: &str) -> String {
    let stripped = raw.split('+').last().unwrap_or(raw);
    let base = stripped.split('-').next().unwrap_or(stripped);
    if base.is_empty() {
        "Arial".to_string()
    } else {
        base.to_string()
    }
}

pub fn list_page_paragraphs(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<Vec<ParagraphInfo>> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let (disp_w, disp_h) = page.geometry().display_size();
    drop(page);

    let all_objs = objects::list_page_objects(api, doc, page_index)?;
    let mut text_objs: Vec<PageObjectInfo> = all_objs
        .into_iter()
        .filter(|o| o.obj_type == "text" && !o.text.as_deref().unwrap_or("").trim().is_empty())
        .collect();

    if text_objs.is_empty() {
        return Ok(Vec::new());
    }

    // Sort top-to-bottom, then left-to-right
    text_objs.sort_by(|a, b| {
        a.norm_rect
            .y
            .partial_cmp(&b.norm_rect.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.norm_rect
                    .x
                    .partial_cmp(&b.norm_rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    // Step 1: Group text objects on the same visual line
    let mut raw_lines: Vec<Vec<PageObjectInfo>> = Vec::new();
    for obj in text_objs {
        let obj_cy = obj.norm_rect.y + obj.norm_rect.h * 0.5;
        let obj_fs = obj.font_size.unwrap_or(12.0).max(4.0);
        let tol_y = (obj_fs / disp_h.max(1.0)) * 0.55;

        if let Some(last_line) = raw_lines.last_mut() {
            let ref_obj = &last_line[0];
            let ref_cy = ref_obj.norm_rect.y + ref_obj.norm_rect.h * 0.5;
            if (obj_cy - ref_cy).abs() <= tol_y {
                last_line.push(obj);
                continue;
            }
        }
        raw_lines.push(vec![obj]);
    }

    let mut lines: Vec<VisualLine> = Vec::with_capacity(raw_lines.len());
    for mut spans in raw_lines {
        spans.sort_by(|a, b| {
            a.norm_rect
                .x
                .partial_cmp(&b.norm_rect.x)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Split into horizontal segments only when there is a large column/tab gap (> 4x font size),
        // while joining touching Vietnamese kerning/diacritic shards without spurious spaces.
        let mut segments: Vec<Vec<PageObjectInfo>> = Vec::new();
        for sp in spans {
            if let Some(seg) = segments.last_mut() {
                let prev = seg.last().unwrap();
                let avg_fs = ((prev.font_size.unwrap_or(12.0) + sp.font_size.unwrap_or(12.0)) * 0.5)
                    .max(4.0);
                let gap_pt = (sp.norm_rect.x - (prev.norm_rect.x + prev.norm_rect.w)) * disp_w;
                if gap_pt > avg_fs * 4.0 {
                    segments.push(vec![sp]);
                    continue;
                }
                seg.push(sp);
            } else {
                segments.push(vec![sp]);
            }
        }

        for seg in segments {
            let first = &seg[0];
            let mut nr = first.norm_rect;
            let mut pb = first.pdf_bounds;
            let mut indices = Vec::with_capacity(seg.len());
            let mut joined = String::new();
            let mut prev_right_norm: Option<f32> = None;
            let mut prev_ended_ws = false;

            for s in &seg {
                nr = union_norm(nr, s.norm_rect);
                pb = union_bounds(pb, s.pdf_bounds);
                indices.push(s.index);
                if let Some(ref raw) = s.text {
                    let clean = raw.replace('\u{a0}', " ");
                    let trimmed = clean.trim();
                    if trimmed.is_empty() {
                        prev_ended_ws = true;
                        continue;
                    }
                    let starts_ws = clean.chars().next().map(|c| c.is_whitespace()).unwrap_or(false);
                    let ends_ws = clean.chars().last().map(|c| c.is_whitespace()).unwrap_or(false);
                    if let Some(pr) = prev_right_norm {
                        let fs = s.font_size.unwrap_or(12.0).max(4.0);
                        let gap_pt = (s.norm_rect.x - pr) * disp_w;
                        let need_space = prev_ended_ws || starts_ws || gap_pt > fs * 0.16;
                        if need_space && !joined.is_empty() && !joined.ends_with(' ') {
                            joined.push(' ');
                        }
                    }
                    joined.push_str(trimmed);
                    prev_right_norm = Some(s.norm_rect.x + s.norm_rect.w);
                    prev_ended_ws = ends_ws;
                }
            }

            if !joined.trim().is_empty() {
                lines.push(VisualLine {
                    obj_indices: indices,
                    norm_rect: nr,
                    pdf_bounds: pb,
                    text: joined,
                    font_name: first.font_name.clone().unwrap_or_else(|| "Arial".to_string()),
                    font_size: first.font_size.unwrap_or(12.0).max(4.0),
                    fill_rgba: first.fill_rgba,
                });
            }
        }
    }

    fn starts_list_item(s: &str) -> bool {
        let t = s.trim_start();
        if t.starts_with("- ") || t.starts_with("• ") || t.starts_with("– ") || t.starts_with("* ") {
            return true;
        }
        let mut chars = t.chars().peekable();
        let mut digits = 0usize;
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                digits += 1;
                chars.next();
            } else {
                break;
            }
        }
        if digits >= 1 && digits <= 3 {
            if let Some(&sep) = chars.peek() {
                return sep == '.' || sep == ')' || sep == ' ';
            }
        }
        false
    }

    // Step 2: Cluster consecutive lines into coherent paragraphs while keeping TOC / list items separate
    let mut clusters: Vec<Vec<VisualLine>> = Vec::new();
    for line in lines {
        if let Some(prev_cluster) = clusters.last_mut() {
            let prev = prev_cluster.last().unwrap();
            let avg_fs = (prev.font_size + line.font_size) * 0.5;
            let dy_pt = (line.norm_rect.y - prev.norm_rect.y) * disp_h;
            let fs_similar = (line.font_size - prev.font_size).abs() <= avg_fs * 0.25 + 1.5;
            let close_vert = dy_pt >= -avg_fs * 0.3 && dy_pt <= avg_fs * 1.55;

            let left_diff_pt = (line.norm_rect.x - prev.norm_rect.x).abs() * disp_w;
            let horiz_overlap = (line.norm_rect.x + line.norm_rect.w)
                .min(prev.norm_rect.x + prev.norm_rect.w)
                - line.norm_rect.x.max(prev.norm_rect.x);
            let same_column = left_diff_pt <= 48.0 || (horiz_overlap > 0.0 && left_diff_pt <= 80.0);

            let prev_is_toc = prev.text.contains("....");
            let cur_is_toc = line.text.contains("....");
            let list_break = starts_list_item(&line.text) && (starts_list_item(&prev.text) || prev.norm_rect.w < 0.65);

            if fs_similar && close_vert && same_column && !prev_is_toc && !cur_is_toc && !list_break {
                prev_cluster.push(line);
                continue;
            }
        }
        clusters.push(vec![line]);
    }

    let mut out = Vec::with_capacity(clusters.len());
    for (id, cluster) in clusters.into_iter().enumerate() {
        let first = &cluster[0];
        let mut nr = first.norm_rect;
        let mut pb = first.pdf_bounds;
        let mut obj_indices = Vec::new();
        let mut line_texts = Vec::with_capacity(cluster.len());
        let line_count = cluster.len();
        let raw_font = first.font_name.clone();
        let font_lower = raw_font.to_ascii_lowercase();
        let bold = font_lower.contains("bold") || font_lower.contains("black") || font_lower.contains("heavy");
        let italic = font_lower.contains("italic") || font_lower.contains("oblique");
        let font_size = first.font_size;
        let fill_rgba = first.fill_rgba;

        for l in cluster {
            nr = union_norm(nr, l.norm_rect);
            pb = union_bounds(pb, l.pdf_bounds);
            obj_indices.extend(l.obj_indices);
            line_texts.push(l.text);
        }

        let column_width_pt = (nr.w * disp_w).max(60.0);
        out.push(ParagraphInfo {
            id,
            obj_indices,
            norm_rect: nr,
            pdf_bounds: pb,
            column_width_pt,
            text: line_texts.join(" "),
            font_name: clean_font_family(&raw_font),
            font_size,
            bold,
            italic,
            fill_rgba,
            line_count,
        });
    }

    Ok(out)
}

fn measure_text_width_pt(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    fnt: FpdfFont,
    font_size: f32,
    text: &str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    unsafe {
        let tmp = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, font_size);
        if tmp.is_null() {
            return (text.chars().count() as f32) * font_size * 0.52;
        }
        let u16s = to_utf16_null(text);
        (api.fpdf_text_set_text)(tmp, u16s.as_ptr());
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let ok = (api.fpdf_page_obj_get_bounds)(tmp, &mut l, &mut b, &mut r, &mut t);
        (api.fpdf_page_obj_destroy)(tmp);
        if ok != 0 {
            (r - l).abs()
        } else {
            (text.chars().count() as f32) * font_size * 0.52
        }
    }
}

fn wrap_text_to_width(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    fnt: FpdfFont,
    font_size: f32,
    text: &str,
    max_width_pt: f32,
) -> Vec<String> {
    let max_w = max_width_pt.max(36.0);
    let mut wrapped = Vec::new();

    for raw_para in text.split('\n') {
        let trimmed = raw_para.trim();
        if trimmed.is_empty() {
            wrapped.push(String::new());
            continue;
        }
        let mut cur_line = String::new();
        for word in trimmed.split_whitespace() {
            let candidate = if cur_line.is_empty() {
                word.to_string()
            } else {
                format!("{} {}", cur_line, word)
            };
            let w = measure_text_width_pt(api, doc, fnt, font_size, &candidate);
            if w <= max_w || cur_line.is_empty() {
                cur_line = candidate;
            } else {
                wrapped.push(cur_line);
                cur_line = word.to_string();
            }
        }
        if !cur_line.is_empty() {
            wrapped.push(cur_line);
        }
    }

    wrapped
}

pub fn replace_paragraph_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    req: &ReplaceParagraphReq,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, req.page_index)?;
    let geom = page.geometry();
    let (_disp_w, disp_h) = geom.display_size();

    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let removed_set: HashSet<usize> = req
        .obj_indices
        .iter()
        .copied()
        .filter(|&i| i < count)
        .collect();

    let font_bytes = fonts::load_font_bytes(&req.font_family, req.bold, req.italic)?;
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

    let size = req.font_size.max(4.0);
    let leading = size * 1.26;
    let wrapped_lines = if req.new_text.trim().is_empty() {
        Vec::new()
    } else {
        wrap_text_to_width(api, doc, fnt, size, &req.new_text, req.column_width_pt)
    };

    let orig_bottom_norm = req.orig_norm_rect.y + req.orig_norm_rect.h;
    let orig_h_pt = req.orig_norm_rect.h * disp_h;
    let new_h_pt = (wrapped_lines.len() as f32) * leading;
    let delta_y_pt = new_h_pt - orig_h_pt;

    // 1. Push objects below this paragraph down/up if push_below is enabled
    if req.push_below && delta_y_pt.abs() > 1.0 {
        let dy_norm = delta_y_pt / disp_h.max(1.0);
        let (dx_pdf, dy_pdf) = geom.ui_delta_to_pdf_delta(0.0, dy_norm);
        let col_left = req.orig_norm_rect.x - 0.05;
        let col_right = req.orig_norm_rect.x + req.orig_norm_rect.w + 0.05;

        for oi in 0..count {
            if removed_set.contains(&oi) {
                continue;
            }
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, oi as c_int) };
            if obj.is_null() {
                continue;
            }
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } == 0
            {
                continue;
            }
            let nr = geom.pdf_rect_to_norm_ui([l, b, r, t]);
            let is_below = nr.y >= orig_bottom_norm - 0.005;
            let in_col = nr.x < col_right && (nr.x + nr.w) > col_left;
            if is_below && in_col {
                unsafe {
                    (api.fpdf_page_obj_transform)(
                        obj,
                        1.0,
                        0.0,
                        0.0,
                        1.0,
                        dx_pdf as f64,
                        dy_pdf as f64,
                    );
                }
            }
        }
    }

    // 2. Remove old paragraph objects in descending index order
    let mut desc_indices: Vec<usize> = removed_set.into_iter().collect();
    desc_indices.sort_unstable_by(|a, b| b.cmp(a));
    for idx in desc_indices {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if !obj.is_null() {
            unsafe {
                if (api.fpdf_page_remove_object)(page.page, obj) != 0 {
                    (api.fpdf_page_obj_destroy)(obj);
                }
            }
        }
    }

    // 3. Insert newly wrapped lines
    unsafe {
        for (i, line) in wrapped_lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, size);
            if tobj.is_null() {
                continue;
            }
            let u16s = to_utf16_null(line);
            (api.fpdf_text_set_text)(tobj, u16s.as_ptr());
            (api.fpdf_page_obj_set_fill_color)(
                tobj,
                req.fill_rgba[0] as c_uint,
                req.fill_rgba[1] as c_uint,
                req.fill_rgba[2] as c_uint,
                req.fill_rgba[3] as c_uint,
            );
            let y_offset_pt = -(size * 0.85 + (i as f32) * leading);
            let m = geom.upright_text_matrix(
                req.orig_norm_rect.x,
                req.orig_norm_rect.y,
                0.0,
                y_offset_pt,
                0.0,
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
        }

        let gen_ok = (api.fpdf_page_generate_content)(page.page);
        (api.fpdf_font_close)(fnt);
        if gen_ok == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }

    Ok(())
}
