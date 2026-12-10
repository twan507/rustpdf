use crate::coords::PageGeometry;
use crate::fonts;
use crate::pdfium_ffi::{
    to_utf16_null, FpdfDocument, FpdfFont, FpdfPageObject, FpdfPageObjectMark, FsMatrix, OwnedDoc,
    OwnedPage, PdfiumApi, FPDF_BITMAP_BGRA, FPDF_FILLMODE_ALTERNATE, FPDF_FILLMODE_NONE,
    FPDF_FONT_TRUETYPE, FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE, FPDF_PAGEOBJ_PATH,
    FPDF_PAGEOBJ_SHADING, FPDF_PAGEOBJ_TEXT, FPDF_TEXTRENDERMODE_CLIP,
    FPDF_TEXTRENDERMODE_INVISIBLE,
};
use crate::types::{NormRect, PageObjectInfo, PdfError, PdfResult, ShapeTextSpec};
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString};

const SHAPE_MARK_NAME: &str = "RustPDFShape";
const SHAPE_MARK_NAME_Z: &[u8] = b"RustPDFShape\0";
const SHAPE_META_KEY_Z: &[u8] = b"Meta\0";
const SHAPE_TEXT_MARK_NAME: &str = "RustPDFShapeText";
const SHAPE_TEXT_MARK_NAME_Z: &[u8] = b"RustPDFShapeText\0";
const SHAPE_SID_KEY_Z: &[u8] = b"Sid\0";

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let hi = (chunk[0] as char).to_digit(16)? as u8;
        let lo = (chunk[1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn serialize_shape_meta(sid: &str, spec: &ShapeTextSpec) -> String {
    let ha = match spec.h_align.as_str() {
        "left" => "left",
        "right" => "right",
        _ => "center",
    };
    let va = match spec.v_align.as_str() {
        "top" => "top",
        "bottom" => "bottom",
        _ => "middle",
    };
    format!(
        "sid={};txt={};fnt={};fs={:.2};b={};i={};col={},{},{},{};ha={};va={}",
        sid,
        encode_hex(spec.text.as_bytes()),
        encode_hex(spec.font_family.as_bytes()),
        spec.font_size.max(4.0),
        if spec.bold { 1 } else { 0 },
        if spec.italic { 1 } else { 0 },
        spec.color_rgba[0],
        spec.color_rgba[1],
        spec.color_rgba[2],
        spec.color_rgba[3],
        ha,
        va,
    )
}

fn parse_shape_meta(raw: &str) -> Option<(String, ShapeTextSpec)> {
    let mut sid = String::new();
    let mut text = String::new();
    let mut font_family = "Arial".to_string();
    let mut font_size = 14.0f32;
    let mut bold = false;
    let mut italic = false;
    let mut color_rgba = [27u8, 31, 39, 255];
    let mut h_align = "center".to_string();
    let mut v_align = "middle".to_string();

    for part in raw.split(';') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k {
            "sid" => sid = v.to_string(),
            "txt" => {
                let bytes = decode_hex(v)?;
                text = String::from_utf8(bytes).ok()?;
            }
            "fnt" => {
                if let Some(bytes) = decode_hex(v) {
                    if let Ok(s) = String::from_utf8(bytes) {
                        if !s.is_empty() {
                            font_family = s;
                        }
                    }
                }
            }
            "fs" => {
                if let Ok(val) = v.parse::<f32>() {
                    font_size = val.clamp(4.0, 200.0);
                }
            }
            "b" => bold = v == "1",
            "i" => italic = v == "1",
            "col" => {
                let nums: Vec<u8> = v.split(',').filter_map(|n| n.parse::<u8>().ok()).collect();
                if nums.len() == 4 {
                    color_rgba = [nums[0], nums[1], nums[2], nums[3]];
                }
            }
            "ha" => {
                h_align = match v {
                    "left" => "left",
                    "right" => "right",
                    _ => "center",
                }
                .to_string();
            }
            "va" => {
                v_align = match v {
                    "top" => "top",
                    "bottom" => "bottom",
                    _ => "middle",
                }
                .to_string();
            }
            _ => {}
        }
    }

    if sid.is_empty() {
        return None;
    }
    Some((
        sid,
        ShapeTextSpec {
            text,
            font_family,
            font_size,
            bold,
            italic,
            color_rgba,
            h_align,
            v_align,
        },
    ))
}

fn read_mark_name(api: &PdfiumApi, mark: FpdfPageObjectMark) -> Option<String> {
    if mark.is_null() {
        return None;
    }
    let mut out_len: c_ulong = 0;
    let mut dummy: u16 = 0;
    let ok = unsafe {
        (api.fpdf_page_obj_mark_get_name)(
            mark,
            &mut dummy as *mut u16 as *mut c_void,
            0,
            &mut out_len,
        )
    };
    if ok == 0 || out_len < 2 {
        return None;
    }
    let mut buf = vec![0u16; (out_len as usize + 1) / 2];
    let mut actual: c_ulong = 0;
    let ok2 = unsafe {
        (api.fpdf_page_obj_mark_get_name)(
            mark,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * 2) as c_ulong,
            &mut actual,
        )
    };
    if ok2 == 0 || actual < 2 {
        return None;
    }
    let chars = ((actual as usize) / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..chars]))
}

fn read_mark_param_str(api: &PdfiumApi, mark: FpdfPageObjectMark, key_z: &[u8]) -> Option<String> {
    if mark.is_null() {
        return None;
    }
    let mut out_len: c_ulong = 0;
    let mut dummy: u16 = 0;
    let ok = unsafe {
        (api.fpdf_page_obj_mark_get_param_string_value)(
            mark,
            key_z.as_ptr() as *const c_char,
            &mut dummy as *mut u16 as *mut c_void,
            0,
            &mut out_len,
        )
    };
    if ok == 0 || out_len < 2 {
        return None;
    }
    let mut buf = vec![0u16; (out_len as usize + 1) / 2];
    let mut actual: c_ulong = 0;
    let ok2 = unsafe {
        (api.fpdf_page_obj_mark_get_param_string_value)(
            mark,
            key_z.as_ptr() as *const c_char,
            buf.as_mut_ptr() as *mut c_void,
            (buf.len() * 2) as c_ulong,
            &mut actual,
        )
    };
    if ok2 == 0 || actual < 2 {
        return None;
    }
    let chars = ((actual as usize) / 2).saturating_sub(1).min(buf.len());
    Some(String::from_utf16_lossy(&buf[..chars]))
}

fn find_mark_by_name(
    api: &PdfiumApi,
    obj: FpdfPageObject,
    target_name: &str,
) -> Option<FpdfPageObjectMark> {
    let count = unsafe { (api.fpdf_page_obj_count_marks)(obj) };
    if count <= 0 {
        return None;
    }
    for i in 0..(count as c_ulong) {
        let m = unsafe { (api.fpdf_page_obj_get_mark)(obj, i) };
        if !m.is_null() {
            if let Some(name) = read_mark_name(api, m) {
                if name == target_name {
                    return Some(m);
                }
            }
        }
    }
    None
}

pub(crate) fn has_shape_text_child_mark(api: &PdfiumApi, obj: FpdfPageObject) -> Option<String> {
    let mark = find_mark_by_name(api, obj, SHAPE_TEXT_MARK_NAME)?;
    read_mark_param_str(api, mark, SHAPE_SID_KEY_Z)
}

fn get_shape_meta(api: &PdfiumApi, obj: FpdfPageObject) -> Option<(String, ShapeTextSpec)> {
    let mark = find_mark_by_name(api, obj, SHAPE_MARK_NAME)?;
    let raw = read_mark_param_str(api, mark, SHAPE_META_KEY_Z)?;
    parse_shape_meta(&raw)
}

fn set_or_clear_shape_meta(
    api: &PdfiumApi,
    doc: FpdfDocument,
    obj: FpdfPageObject,
    meta: Option<(&str, &ShapeTextSpec)>,
) {
    while let Some(existing) = find_mark_by_name(api, obj, SHAPE_MARK_NAME) {
        unsafe {
            (api.fpdf_page_obj_remove_mark)(obj, existing);
        }
    }
    if let Some((sid, spec)) = meta {
        let encoded = serialize_shape_meta(sid, spec);
        if let Ok(c_val) = CString::new(encoded) {
            unsafe {
                let mark = (api.fpdf_page_obj_add_mark)(obj, SHAPE_MARK_NAME_Z.as_ptr() as *const c_char);
                if !mark.is_null() {
                    (api.fpdf_page_obj_mark_set_string_param)(
                        doc,
                        obj,
                        mark,
                        SHAPE_META_KEY_Z.as_ptr() as *const c_char,
                        c_val.as_ptr(),
                    );
                }
            }
        }
    }
}

fn remove_shape_children_by_sid(api: &PdfiumApi, page: &OwnedPage, sid: &str) {
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    for idx in (0..count).rev() {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if obj.is_null() {
            continue;
        }
        if has_shape_text_child_mark(api, obj).as_deref() == Some(sid) {
            unsafe {
                if (api.fpdf_page_remove_object)(page.page, obj) != 0 {
                    (api.fpdf_page_obj_destroy)(obj);
                }
            }
        }
    }
}

fn measure_line_bounds_pt(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    fnt: FpdfFont,
    font_size: f32,
    text: &str,
) -> (f32, f32, f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0, 0.0, font_size * 0.74);
    }
    unsafe {
        let tmp = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, font_size);
        if tmp.is_null() {
            let w = (text.chars().count() as f32) * font_size * 0.52;
            return (0.0, -font_size * 0.2, w, font_size * 0.74);
        }
        let u16s = to_utf16_null(text);
        (api.fpdf_text_set_text)(tmp, u16s.as_ptr());
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let ok = (api.fpdf_page_obj_get_bounds)(tmp, &mut l, &mut b, &mut r, &mut t);
        (api.fpdf_page_obj_destroy)(tmp);
        if ok != 0 {
            (l, b, r, t)
        } else {
            let w = (text.chars().count() as f32) * font_size * 0.52;
            (0.0, -font_size * 0.2, w, font_size * 0.74)
        }
    }
}

fn wrap_shape_lines(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    fnt: FpdfFont,
    font_size: f32,
    text: &str,
    avail_w: f32,
) -> Vec<String> {
    let max_w = avail_w.max(12.0);
    let mut wrapped = Vec::new();

    for raw_para in text.split('\n') {
        let para = raw_para.trim_end_matches('\r');
        if para.trim().is_empty() {
            wrapped.push(String::new());
            continue;
        }
        let mut cur_line = String::new();
        for word in para.split_whitespace() {
            let candidate = if cur_line.is_empty() {
                word.to_string()
            } else {
                format!("{cur_line} {word}")
            };
            let (l, _, r, _) = measure_line_bounds_pt(api, doc, fnt, font_size, &candidate);
            if (r - l).abs() <= max_w {
                cur_line = candidate;
            } else if cur_line.is_empty() {
                // Break overlong single word by characters
                let mut piece = String::new();
                for ch in word.chars() {
                    let mut next = piece.clone();
                    next.push(ch);
                    let (pl, _, pr, _) = measure_line_bounds_pt(api, doc, fnt, font_size, &next);
                    if !piece.is_empty() && (pr - pl).abs() > max_w {
                        wrapped.push(piece);
                        piece = ch.to_string();
                    } else {
                        piece = next;
                    }
                }
                cur_line = piece;
            } else {
                wrapped.push(cur_line);
                let (wl, _, wr, _) = measure_line_bounds_pt(api, doc, fnt, font_size, word);
                if (wr - wl).abs() <= max_w {
                    cur_line = word.to_string();
                } else {
                    let mut piece = String::new();
                    for ch in word.chars() {
                        let mut next = piece.clone();
                        next.push(ch);
                        let (pl, _, pr, _) = measure_line_bounds_pt(api, doc, fnt, font_size, &next);
                        if !piece.is_empty() && (pr - pl).abs() > max_w {
                            wrapped.push(piece);
                            piece = ch.to_string();
                        } else {
                            piece = next;
                        }
                    }
                    cur_line = piece;
                }
            }
        }
        if !cur_line.is_empty() {
            wrapped.push(cur_line);
        }
    }

    wrapped
}

fn layout_shape_text_children(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page: &OwnedPage,
    geom: &PageGeometry,
    shape_obj: FpdfPageObject,
    sid: &str,
    spec: &ShapeTextSpec,
) -> PdfResult<()> {
    remove_shape_children_by_sid(api, page, sid);
    if spec.text.trim().is_empty() {
        return Ok(());
    }

    // Find current index of shape_obj after removing old child text objects
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let mut shape_idx = count;
    for i in 0..count {
        if unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) } == shape_obj {
            shape_idx = i;
            break;
        }
    }

    let (mut sl, mut sb, mut sr_pt, mut st) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    if unsafe { (api.fpdf_page_obj_get_bounds)(shape_obj, &mut sl, &mut sb, &mut sr_pt, &mut st) }
        == 0
    {
        return Err(PdfError::Other("Failed to read shape bounds".into()));
    }
    let sr = geom.pdf_rect_to_norm_ui([sl, sb, sr_pt, st]);
    let (disp_w, disp_h) = geom.display_size();
    let box_w = (sr.w * disp_w).max(4.0);
    let box_h = (sr.h * disp_h).max(4.0);

    let font_bytes = fonts::load_font_bytes(&spec.font_family, spec.bold, spec.italic)?;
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

    let size = spec.font_size.clamp(4.0, 200.0);
    let pad_x = 6.0f32.min(box_w * 0.15);
    let pad_y = 6.0f32.min(box_h * 0.15);
    let avail_w = (box_w - 2.0 * pad_x).max(12.0);
    let wrapped = wrap_shape_lines(api, doc, fnt, size, &spec.text, avail_w);

    let cap_h = size * 0.74;
    let line_step = size * 1.25;
    let n_lines = wrapped.len().max(1);
    let block_h = cap_h + ((n_lines.saturating_sub(1)) as f32) * line_step + size * 0.16;

    let y0_down = match spec.v_align.as_str() {
        "top" => pad_y + cap_h,
        "bottom" => (box_h - pad_y) - block_h + cap_h,
        _ => (box_h - block_h) * 0.5 + cap_h,
    };

    let c_sid = CString::new(sid).unwrap_or_else(|_| CString::new("s0").unwrap());
    let mut inserted = 0usize;

    unsafe {
        for (i, line) in wrapped.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let text_obj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, size);
            if text_obj.is_null() {
                continue;
            }
            let utf16 = to_utf16_null(line);
            if (api.fpdf_text_set_text)(text_obj, utf16.as_ptr()) == 0 {
                (api.fpdf_page_obj_destroy)(text_obj);
                continue;
            }
            (api.fpdf_page_obj_set_fill_color)(
                text_obj,
                spec.color_rgba[0] as c_uint,
                spec.color_rgba[1] as c_uint,
                spec.color_rgba[2] as c_uint,
                spec.color_rgba[3] as c_uint,
            );

            let (mut gl, mut gb, mut gr, mut gt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if (api.fpdf_page_obj_get_bounds)(text_obj, &mut gl, &mut gb, &mut gr, &mut gt) == 0 {
                gl = 0.0;
                gr = (line.chars().count() as f32) * size * 0.52;
            }

            let dx_vis_right = match spec.h_align.as_str() {
                "left" => pad_x - gl,
                "right" => (box_w - pad_x) - gr,
                _ => box_w * 0.5 - (gl + gr) * 0.5,
            };
            let y_down = y0_down + (i as f32) * line_step;
            let m = geom.upright_text_matrix(sr.x, sr.y, dx_vis_right, -y_down, 0.0);
            let mat = FsMatrix {
                a: m[0],
                b: m[1],
                c: m[2],
                d: m[3],
                e: m[4],
                f: m[5],
            };
            (api.fpdf_page_obj_set_matrix)(text_obj, &mat);

            let mark = (api.fpdf_page_obj_add_mark)(
                text_obj,
                SHAPE_TEXT_MARK_NAME_Z.as_ptr() as *const c_char,
            );
            if !mark.is_null() {
                (api.fpdf_page_obj_mark_set_string_param)(
                    doc.doc,
                    text_obj,
                    mark,
                    SHAPE_SID_KEY_Z.as_ptr() as *const c_char,
                    c_sid.as_ptr(),
                );
            }

            let target_idx = shape_idx + 1 + inserted;
            if shape_idx < count
                && (api.fpdf_page_insert_object_at_index)(page.page, text_obj, target_idx) != 0
            {
                inserted += 1;
            } else {
                (api.fpdf_page_insert_object)(page.page, text_obj);
                inserted += 1;
            }
        }
        (api.fpdf_font_close)(fnt);
    }

    Ok(())
}

fn obj_type_name(t: c_int) -> &'static str {
    match t {
        FPDF_PAGEOBJ_TEXT => "text",
        FPDF_PAGEOBJ_PATH => "path",
        FPDF_PAGEOBJ_IMAGE => "image",
        FPDF_PAGEOBJ_SHADING => "shading",
        FPDF_PAGEOBJ_FORM => "form",
        _ => "unknown",
    }
}

pub fn list_page_objects(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<Vec<PageObjectInfo>> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };

    // First pass: collect valid image bounding boxes to detect OCR text hidden behind scans
    let mut image_rects: Vec<(usize, NormRect)> = Vec::new();
    for idx in 0..count {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if obj.is_null() {
            continue;
        }
        if unsafe { (api.fpdf_page_obj_get_type)(obj) } != FPDF_PAGEOBJ_IMAGE {
            continue;
        }
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0
            && ((r - l).abs() >= 0.25 || (t - b).abs() >= 0.25)
        {
            let nr = geom.pdf_rect_to_norm_ui([l, b, r, t]);
            if nr.x + nr.w >= -0.01 && nr.x <= 1.01 && nr.y + nr.h >= -0.01 && nr.y <= 1.01 {
                image_rects.push((idx, nr));
            }
        }
    }

    let mut out = Vec::with_capacity(count);
    for idx in 0..count {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if obj.is_null() {
            continue;
        }
        let otype = unsafe { (api.fpdf_page_obj_get_type)(obj) };
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let has_bounds =
            unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) };
        if has_bounds == 0 {
            continue;
        }
        if (r - l).abs() < 0.25 && (t - b).abs() < 0.25 {
            continue;
        }
        let norm_rect = geom.pdf_rect_to_norm_ui([l, b, r, t]);
        if norm_rect.x + norm_rect.w < -0.01
            || norm_rect.x > 1.01
            || norm_rect.y + norm_rect.h < -0.01
            || norm_rect.y > 1.01
        {
            continue;
        }

        let (mut fr, mut fg, mut fb, mut fa) = (0u32, 0u32, 0u32, 255u32);
        unsafe {
            (api.fpdf_page_obj_get_fill_color)(obj, &mut fr, &mut fg, &mut fb, &mut fa);
        }
        let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
        unsafe {
            (api.fpdf_page_obj_get_stroke_color)(obj, &mut sr, &mut sg, &mut sb, &mut sa);
        }
        let mut sw = 0.0f32;
        unsafe {
            (api.fpdf_page_obj_get_stroke_width)(obj, &mut sw);
        }
        let mut mat = FsMatrix {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        };
        unsafe {
            (api.fpdf_page_obj_get_matrix)(obj, &mut mat);
        }

        let mut text = None;
        let mut font_name = None;
        let mut font_size = None;
        let mut shape_text = None;

        if otype == FPDF_PAGEOBJ_PATH {
            let mut fill_mode: c_int = FPDF_FILLMODE_NONE;
            let mut stroke_flag: c_int = 0;
            unsafe {
                (api.fpdf_path_get_draw_mode)(obj, &mut fill_mode, &mut stroke_flag);
            }
            if fill_mode == FPDF_FILLMODE_NONE {
                fa = 0;
            }
            if stroke_flag == 0 || sw <= 0.0 {
                sa = 0;
            }
            shape_text = get_shape_meta(api, obj).map(|(_, spec)| spec);
        }

        if otype == FPDF_PAGEOBJ_TEXT && has_shape_text_child_mark(api, obj).is_some() {
            continue;
        }

        if otype == FPDF_PAGEOBJ_TEXT && !text_page.is_null() {
            // Skip invisible / clip-only OCR text layers (3 Tr / 7 Tr) and transparent text
            let render_mode = unsafe { (api.fpdf_text_obj_get_text_render_mode)(obj) };
            if render_mode == FPDF_TEXTRENDERMODE_INVISIBLE
                || render_mode == FPDF_TEXTRENDERMODE_CLIP
                || ((render_mode == 0 || render_mode == 4) && fa <= 3)
                || ((render_mode == 1 || render_mode == 5) && sa <= 3)
                || (fa <= 3 && sa <= 3)
            {
                continue;
            }

            // Skip OCR text occluded behind a higher-z scanned image
            let cx = norm_rect.x + norm_rect.w * 0.5;
            let cy = norm_rect.y + norm_rect.h * 0.5;
            let text_area = (norm_rect.w * norm_rect.h).max(1e-6);
            let occluded_by_image = image_rects.iter().any(|&(img_idx, ir)| {
                if img_idx <= idx {
                    return false;
                }
                if cx < ir.x || cx > ir.x + ir.w || cy < ir.y || cy > ir.y + ir.h {
                    return false;
                }
                let ox = (norm_rect.x + norm_rect.w).min(ir.x + ir.w) - norm_rect.x.max(ir.x);
                let oy = (norm_rect.y + norm_rect.h).min(ir.y + ir.h) - norm_rect.y.max(ir.y);
                ox > 0.0 && oy > 0.0 && (ox * oy) / text_area >= 0.7
            });
            if occluded_by_image {
                continue;
            }

            // FPDFTextObj_GetText takes and returns length in BYTES (including UTF-16 null).
            let bytes_len = unsafe {
                (api.fpdf_text_obj_get_text)(obj, text_page, std::ptr::null_mut(), 0)
            };
            if bytes_len >= 2 {
                let mut buf = vec![0u16; (bytes_len as usize + 1) / 2];
                let ret = unsafe {
                    (api.fpdf_text_obj_get_text)(
                        obj,
                        text_page,
                        buf.as_mut_ptr(),
                        (buf.len() * 2) as c_ulong,
                    )
                };
                let chars = ((ret as usize) / 2).saturating_sub(1).min(buf.len());
                text = Some(String::from_utf16_lossy(&buf[..chars]));
            } else {
                text = Some(String::new());
            }

            if text.as_deref().unwrap_or("").trim().is_empty() {
                continue;
            }

            let mut fs = 0.0f32;
            if unsafe { (api.fpdf_text_obj_get_font_size)(obj, &mut fs) } != 0 {
                let mat_scale = (mat.c * mat.c + mat.d * mat.d).sqrt();
                let effective = if mat_scale > 0.01 { fs * mat_scale } else { fs };
                font_size = Some(effective);
            }

            // Borrowed FPDF_FONT handle — NEVER call FPDFFont_Close on it!
            let fnt = unsafe { (api.fpdf_text_obj_get_font)(obj) };
            if !fnt.is_null() {
                let needed = unsafe {
                    (api.fpdf_font_get_base_font_name)(fnt, std::ptr::null_mut(), 0)
                };
                if needed > 0 {
                    let mut cbuf = vec![0u8; needed];
                    unsafe {
                        (api.fpdf_font_get_base_font_name)(
                            fnt,
                            cbuf.as_mut_ptr() as *mut c_char,
                            cbuf.len(),
                        );
                    }
                    let end = cbuf.iter().position(|&c| c == 0).unwrap_or(cbuf.len());
                    font_name = Some(String::from_utf8_lossy(&cbuf[..end]).to_string());
                }
            }
        }

        out.push(PageObjectInfo {
            index: idx,
            obj_type: obj_type_name(otype).to_string(),
            norm_rect,
            pdf_bounds: [l, b, r, t],
            fill_rgba: [fr as u8, fg as u8, fb as u8, fa as u8],
            stroke_rgba: [sr as u8, sg as u8, sb as u8, sa as u8],
            stroke_width: sw,
            text,
            font_name,
            font_size,
            matrix: [mat.a, mat.b, mat.c, mat.d, mat.e, mat.f],
            shape_text,
        });
    }

    if !text_page.is_null() {
        unsafe { (api.fpdf_text_close_page)(text_page) };
    }
    Ok(out)
}

pub fn transform_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    dx_norm: f32,
    dy_norm: f32,
    scale_x: f32,
    scale_y: f32,
    rotate_deg: f32,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }

    let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    unsafe {
        (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t);
    }
    let cx = ((l + r) * 0.5) as f64;
    let cy = ((b + t) * 0.5) as f64;
    let (dx_pt, dy_pt) = geom.ui_delta_to_pdf_delta(dx_norm, dy_norm);

    let (sx, sy) = if geom.rotation.rem_euclid(4) % 2 == 1 {
        (scale_y as f64, scale_x as f64)
    } else {
        (scale_x as f64, scale_y as f64)
    };
    let rad = (-(rotate_deg as f64)).to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();

    // T(cx + dx, cy + dy) * R(rad) * S(sx, sy) * T(-cx, -cy)
    let a = cos_a * sx;
    let b_m = sin_a * sx;
    let c = -sin_a * sy;
    let d = cos_a * sy;
    let e = (cx + dx_pt as f64) - (a * cx + c * cy);
    let f = (cy + dy_pt as f64) - (b_m * cx + d * cy);

    unsafe {
        (api.fpdf_page_obj_transform)(obj, a, b_m, c, d, e, f);
    }
    if let Some((sid, spec)) = get_shape_meta(api, obj) {
        layout_shape_text_children(api, doc, &page, &geom, obj, &sid, &spec)?;
    }
    unsafe {
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn set_shape_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    spec: ShapeTextSpec,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    if unsafe { (api.fpdf_page_obj_get_type)(obj) } != FPDF_PAGEOBJ_PATH {
        return Err(PdfError::InvalidObjectType("path".into()));
    }

    let existing_sid = get_shape_meta(api, obj).map(|(sid, _)| sid);
    let sid = existing_sid.unwrap_or_else(|| format!("s{}", uuid::Uuid::new_v4().simple()));

    if spec.text.trim().is_empty() {
        remove_shape_children_by_sid(api, &page, &sid);
        set_or_clear_shape_meta(api, doc.doc, obj, None);
    } else {
        set_or_clear_shape_meta(api, doc.doc, obj, Some((&sid, &spec)));
        layout_shape_text_children(api, doc, &page, &geom, obj, &sid, &spec)?;
    }

    unsafe {
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn set_object_style(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    fill_rgba: Option<[u8; 4]>,
    stroke_rgba: Option<[u8; 4]>,
    stroke_width: Option<f32>,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }

    unsafe {
        let otype = (api.fpdf_page_obj_get_type)(obj);
        let (mut cur_fr, mut cur_fg, mut cur_fb, mut cur_fa) = (0u32, 0u32, 0u32, 255u32);
        (api.fpdf_page_obj_get_fill_color)(obj, &mut cur_fr, &mut cur_fg, &mut cur_fb, &mut cur_fa);
        let (mut cur_sr, mut cur_sg, mut cur_sb, mut cur_sa) = (0u32, 0u32, 0u32, 0u32);
        (api.fpdf_page_obj_get_stroke_color)(
            obj,
            &mut cur_sr,
            &mut cur_sg,
            &mut cur_sb,
            &mut cur_sa,
        );
        let mut cur_sw = 0.0f32;
        (api.fpdf_page_obj_get_stroke_width)(obj, &mut cur_sw);

        let (mut cur_fill_mode, mut cur_stroke_flag) = (FPDF_FILLMODE_NONE, 0);
        if otype == FPDF_PAGEOBJ_PATH {
            (api.fpdf_path_get_draw_mode)(obj, &mut cur_fill_mode, &mut cur_stroke_flag);
        }

        let (nfr, nfg, nfb, nfa) = if let Some([r, g, b, a]) = fill_rgba {
            (r, g, b, a)
        } else {
            let eff_fa = if otype == FPDF_PAGEOBJ_PATH && cur_fill_mode == FPDF_FILLMODE_NONE {
                0
            } else {
                cur_fa as u8
            };
            (cur_fr as u8, cur_fg as u8, cur_fb as u8, eff_fa)
        };
        (api.fpdf_page_obj_set_fill_color)(
            obj,
            nfr as c_uint,
            nfg as c_uint,
            nfb as c_uint,
            nfa as c_uint,
        );

        let mut nsw = stroke_width.unwrap_or(cur_sw).max(0.0);
        let (nsr, nsg, nsb, nsa) = if let Some([r, g, b, a]) = stroke_rgba {
            if a > 0 && nsw <= 0.0 {
                nsw = 1.0;
            }
            (r, g, b, if nsw > 0.0 { a } else { 0 })
        } else {
            let was_stroked =
                (otype != FPDF_PAGEOBJ_PATH || cur_stroke_flag != 0) && cur_sa > 0;
            (
                cur_sr as u8,
                cur_sg as u8,
                cur_sb as u8,
                if was_stroked && nsw > 0.0 {
                    cur_sa as u8
                } else {
                    0
                },
            )
        };
        (api.fpdf_page_obj_set_stroke_color)(
            obj,
            nsr as c_uint,
            nsg as c_uint,
            nsb as c_uint,
            nsa as c_uint,
        );
        (api.fpdf_page_obj_set_stroke_width)(obj, nsw);

        if otype == FPDF_PAGEOBJ_PATH {
            let stroke_on: c_int = if nsa > 0 && nsw > 0.0 { 1 } else { 0 };
            let fill_mode: c_int = if nfa > 0 {
                if cur_fill_mode == FPDF_FILLMODE_NONE {
                    FPDF_FILLMODE_ALTERNATE
                } else {
                    cur_fill_mode
                }
            } else if stroke_on == 0 {
                // Keep transparent fill-mode active with alpha=0 so GenerateContent preserves the shape
                FPDF_FILLMODE_ALTERNATE
            } else {
                FPDF_FILLMODE_NONE
            };
            (api.fpdf_path_set_draw_mode)(obj, fill_mode, stroke_on);
        }

        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn delete_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let sid_opt = get_shape_meta(api, obj).map(|(sid, _)| sid);
    unsafe {
        if (api.fpdf_page_remove_object)(page.page, obj) == 0 {
            return Err(PdfError::Other("FPDFPage_RemoveObject failed".into()));
        }
        (api.fpdf_page_obj_destroy)(obj);
    }
    if let Some(sid) = sid_opt {
        remove_shape_children_by_sid(api, &page, &sid);
    }
    unsafe {
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn reorder_object_z(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    to_front: bool,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let sid_opt = get_shape_meta(api, obj).map(|(sid, _)| sid);
    let mut children: Vec<FpdfPageObject> = Vec::new();
    if let Some(ref sid) = sid_opt {
        for i in 0..count {
            let candidate = unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) };
            if !candidate.is_null()
                && candidate != obj
                && has_shape_text_child_mark(api, candidate).as_deref() == Some(sid.as_str())
            {
                children.push(candidate);
            }
        }
    }
    unsafe {
        for &child in &children {
            (api.fpdf_page_remove_object)(page.page, child);
        }
        if (api.fpdf_page_remove_object)(page.page, obj) == 0 {
            return Err(PdfError::Other("FPDFPage_RemoveObject failed".into()));
        }
        if to_front {
            (api.fpdf_page_insert_object)(page.page, obj);
            for child in children {
                (api.fpdf_page_insert_object)(page.page, child);
            }
        } else {
            if (api.fpdf_page_insert_object_at_index)(page.page, obj, 0) == 0 {
                (api.fpdf_page_insert_object)(page.page, obj);
            }
            for (ci, child) in children.into_iter().enumerate() {
                if (api.fpdf_page_insert_object_at_index)(page.page, child, 1 + ci) == 0 {
                    (api.fpdf_page_insert_object)(page.page, child);
                }
            }
        }
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn insert_image_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    img_bytes: &[u8],
    norm_rect: NormRect,
) -> PdfResult<()> {
    let dyn_img = image::load_from_memory(img_bytes)?;
    let rgba = dyn_img.to_rgba8();
    let (iw, ih) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let [pl, pb, pr, pt] = geom.norm_ui_rect_to_pdf(norm_rect);
    let pw = (pr - pl).max(1.0) as f64;
    let ph = (pt - pb).max(1.0) as f64;

    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            iw as c_int,
            ih as c_int,
            FPDF_BITMAP_BGRA,
            bgra.as_mut_ptr() as *mut c_void,
            (iw * 4) as c_int,
        );
        if bmp.is_null() {
            return Err(PdfError::Other("FPDFBitmap_CreateEx failed".into()));
        }
        let img_obj = (api.fpdf_page_obj_new_image_obj)(doc.doc);
        if img_obj.is_null() {
            (api.fpdf_bitmap_destroy)(bmp);
            return Err(PdfError::Other("FPDFPageObj_NewImageObj failed".into()));
        }
        let mut p_handle = page.page;
        let ok = (api.fpdf_image_obj_set_bitmap)(&mut p_handle, 1, img_obj, bmp);
        (api.fpdf_bitmap_destroy)(bmp);
        if ok == 0 {
            (api.fpdf_page_obj_destroy)(img_obj);
            return Err(PdfError::Other("FPDFImageObj_SetBitmap failed".into()));
        }
        (api.fpdf_image_obj_set_matrix)(img_obj, pw, 0.0, 0.0, ph, pl as f64, pb as f64);
        (api.fpdf_page_insert_object)(page.page, img_obj);
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn insert_rect_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    norm_rect: NormRect,
    fill_rgba: [u8; 4],
    stroke_rgba: [u8; 4],
    stroke_width: f32,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let [pl, pb, pr, pt] = geom.norm_ui_rect_to_pdf(norm_rect);
    let w = (pr - pl).max(1.0);
    let h = (pt - pb).max(1.0);

    unsafe {
        let obj = (api.fpdf_page_obj_create_new_rect)(pl, pb, w, h);
        if obj.is_null() {
            return Err(PdfError::Other("FPDFPageObj_CreateNewRect failed".into()));
        }
        (api.fpdf_page_obj_set_fill_color)(
            obj,
            fill_rgba[0] as c_uint,
            fill_rgba[1] as c_uint,
            fill_rgba[2] as c_uint,
            fill_rgba[3] as c_uint,
        );
        (api.fpdf_page_obj_set_stroke_color)(
            obj,
            stroke_rgba[0] as c_uint,
            stroke_rgba[1] as c_uint,
            stroke_rgba[2] as c_uint,
            stroke_rgba[3] as c_uint,
        );
        (api.fpdf_page_obj_set_stroke_width)(obj, stroke_width.max(0.0));
        let stroke = if stroke_rgba[3] > 0 && stroke_width > 0.0 {
            1
        } else {
            0
        };
        let fill_mode = if fill_rgba[3] > 0 || stroke == 0 {
            FPDF_FILLMODE_ALTERNATE
        } else {
            FPDF_FILLMODE_NONE
        };
        (api.fpdf_path_set_draw_mode)(obj, fill_mode, stroke);
        (api.fpdf_page_insert_object)(page.page, obj);
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}
