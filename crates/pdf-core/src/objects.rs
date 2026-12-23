use crate::coords::PageGeometry;
use crate::fonts;
use crate::pdfium_ffi::{
    to_utf16_null, FpdfDocument, FpdfFont, FpdfPageObject, FpdfPageObjectMark, FpdfTextPage,
    FsMatrix, FsQuadPointsF, OwnedDoc, OwnedPage, PdfiumApi, FPDF_BITMAP_BGRA,
    FPDF_FILLMODE_ALTERNATE, FPDF_FILLMODE_NONE, FPDF_FONT_TRUETYPE, FPDF_LINECAP_BUTT,
    FPDF_LINEJOIN_MITER, FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_IMAGE, FPDF_PAGEOBJ_PATH,
    FPDF_PAGEOBJ_SHADING, FPDF_PAGEOBJ_TEXT, FPDF_SEGMENT_BEZIERTO, FPDF_SEGMENT_LINETO,
    FPDF_SEGMENT_MOVETO, FPDF_TEXTRENDERMODE_CLIP, FPDF_TEXTRENDERMODE_INVISIBLE,
};
use crate::types::{
    InsertShapeReq, NormRect, ObjectStyleExtReq, PageObjectInfo, PdfError, PdfResult, ShapeTextSpec,
};
use std::collections::HashSet;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString};

const SHAPE_MARK_NAME: &str = "RustPDFShape";
const SHAPE_MARK_NAME_Z: &[u8] = b"RustPDFShape\0";
const SHAPE_META_KEY_Z: &[u8] = b"Meta\0";
const SHAPE_TEXT_MARK_NAME: &str = "RustPDFShapeText";
const SHAPE_TEXT_MARK_NAME_Z: &[u8] = b"RustPDFShapeText\0";
const SHAPE_SID_KEY_Z: &[u8] = b"Sid\0";
const TEXT_BLOCK_MARK_NAME: &str = "RustPDFTextBlock";
const TEXT_BLOCK_MARK_NAME_Z: &[u8] = b"RustPDFTextBlock\0";
const TEXT_BLOCK_KEY_Z: &[u8] = b"Id\0";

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

pub(crate) fn text_block_id(api: &PdfiumApi, obj: FpdfPageObject) -> Option<String> {
    let mark = find_mark_by_name(api, obj, TEXT_BLOCK_MARK_NAME)?;
    read_mark_param_str(api, mark, TEXT_BLOCK_KEY_Z)
}

pub(crate) fn set_text_block_id(api: &PdfiumApi, doc: FpdfDocument, obj: FpdfPageObject, id: &str) {
    while let Some(existing) = find_mark_by_name(api, obj, TEXT_BLOCK_MARK_NAME) {
        if unsafe { (api.fpdf_page_obj_remove_mark)(obj, existing) } == 0 {
            break;
        }
    }
    let Ok(value) = CString::new(id) else {
        return;
    };
    unsafe {
        let mark = (api.fpdf_page_obj_add_mark)(obj, TEXT_BLOCK_MARK_NAME_Z.as_ptr() as *const c_char);
        if !mark.is_null() {
            (api.fpdf_page_obj_mark_set_string_param)(
                doc,
                obj,
                mark,
                TEXT_BLOCK_KEY_Z.as_ptr() as *const c_char,
                value.as_ptr(),
            );
        }
    }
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
            (api.fpdf_text_set_text)(text_obj, utf16.as_ptr());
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

fn normalize_deg_180(mut deg: f32) -> f32 {
    while deg <= -180.0 {
        deg += 360.0;
    }
    while deg > 180.0 {
        deg -= 360.0;
    }
    if deg.abs() < 0.05 {
        0.0
    } else {
        deg
    }
}

fn compute_visual_text_angle_deg(geom: &PageGeometry, mat: &FsMatrix) -> f32 {
    let ((rx, ry), (ux, uy)) = geom.visual_basis();
    let cos_c = mat.a * rx + mat.b * ry;
    let sin_c = mat.a * ux + mat.b * uy;
    if cos_c.hypot(sin_c) < 1e-6 {
        return 0.0;
    }
    normalize_deg_180(sin_c.atan2(cos_c).to_degrees())
}

fn read_cstr_from_font(
    f: unsafe extern "C" fn(FpdfFont, *mut c_char, usize) -> usize,
    fnt: FpdfFont,
) -> Option<String> {
    let needed = unsafe { f(fnt, std::ptr::null_mut(), 0) };
    if needed == 0 || needed > 4096 {
        return None;
    }
    let mut buf = vec![0u8; needed];
    unsafe { f(fnt, buf.as_mut_ptr() as *mut c_char, buf.len()) };
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let s = String::from_utf8_lossy(&buf[..end]).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn query_font_hints(
    api: &PdfiumApi,
    fnt: FpdfFont,
) -> (
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<bool>,
    Option<i32>,
) {
    if fnt.is_null() {
        return (None, None, None, None, None);
    }
    let base_name = read_cstr_from_font(api.fpdf_font_get_base_font_name, fnt);
    let fam_hint = api
        .fpdf_font_get_family_name
        .and_then(|f| read_cstr_from_font(f, fnt));
    let weight = api
        .fpdf_font_get_weight
        .map(|f| unsafe { f(fnt) })
        .filter(|&w| w > 0);
    let italic_angle = api.fpdf_font_get_italic_angle.and_then(|f| {
        let mut ang: c_int = 0;
        if unsafe { f(fnt, &mut ang) } != 0 {
            Some(ang != 0)
        } else {
            None
        }
    });
    let flags = api
        .fpdf_font_get_flags
        .map(|f| unsafe { f(fnt) })
        .filter(|&fl| fl >= 0);
    (base_name, fam_hint, weight, italic_angle, flags)
}

fn extract_path_hit_segments(
    api: &PdfiumApi,
    obj: FpdfPageObject,
    mat: &FsMatrix,
    geom: &PageGeometry,
) -> Option<Vec<[f32; 4]>> {
    let (Some(count_fn), Some(get_seg), Some(get_pt), Some(get_type), Some(get_close)) = (
        api.fpdf_path_count_segments,
        api.fpdf_path_get_path_segment,
        api.fpdf_path_segment_get_point,
        api.fpdf_path_segment_get_type,
        api.fpdf_path_segment_get_close,
    ) else {
        return None;
    };
    let n = unsafe { count_fn(obj) };
    if n <= 0 {
        return None;
    }
    let n = (n as usize).min(256);
    let to_norm = |px: f32, py: f32| -> (f32, f32) {
        let tx = mat.a * px + mat.c * py + mat.e;
        let ty = mat.b * px + mat.d * py + mat.f;
        geom.pdf_point_to_norm_ui(tx, ty)
    };

    let mut segs: Vec<[f32; 4]> = Vec::new();
    let mut cur: Option<(f32, f32)> = None;
    let mut subpath_start: Option<(f32, f32)> = None;
    let mut i = 0usize;
    while i < n && segs.len() < 128 {
        let s0 = unsafe { get_seg(obj, i as c_int) };
        if s0.is_null() {
            i += 1;
            continue;
        }
        let stype = unsafe { get_type(s0) };
        let (mut x0, mut y0) = (0.0f32, 0.0f32);
        if unsafe { get_pt(s0, &mut x0, &mut y0) } == 0 {
            i += 1;
            continue;
        }
        let p0 = to_norm(x0, y0);

        if stype == FPDF_SEGMENT_MOVETO {
            cur = Some(p0);
            subpath_start = Some(p0);
            i += 1;
        } else if stype == FPDF_SEGMENT_LINETO {
            if let Some(prev) = cur {
                segs.push([prev.0, prev.1, p0.0, p0.1]);
            }
            cur = Some(p0);
            if unsafe { get_close(s0) } != 0 {
                if let Some(st) = subpath_start {
                    segs.push([p0.0, p0.1, st.0, st.1]);
                    cur = Some(st);
                }
            }
            i += 1;
        } else if stype == FPDF_SEGMENT_BEZIERTO && i + 2 < n {
            let s1 = unsafe { get_seg(obj, (i + 1) as c_int) };
            let s2 = unsafe { get_seg(obj, (i + 2) as c_int) };
            let (mut x1, mut y1, mut x2, mut y2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if !s1.is_null()
                && !s2.is_null()
                && unsafe { get_pt(s1, &mut x1, &mut y1) } != 0
                && unsafe { get_pt(s2, &mut x2, &mut y2) } != 0
            {
                let c2 = to_norm(x1, y1);
                let p3 = to_norm(x2, y2);
                if let Some(prev) = cur {
                    let mid = (
                        0.125 * prev.0 + 0.375 * p0.0 + 0.375 * c2.0 + 0.125 * p3.0,
                        0.125 * prev.1 + 0.375 * p0.1 + 0.375 * c2.1 + 0.125 * p3.1,
                    );
                    segs.push([prev.0, prev.1, mid.0, mid.1]);
                    if segs.len() < 128 {
                        segs.push([mid.0, mid.1, p3.0, p3.1]);
                    }
                }
                cur = Some(p3);
                if unsafe { get_close(s2) } != 0 {
                    if let Some(st) = subpath_start {
                        if segs.len() < 128 {
                            segs.push([p3.0, p3.1, st.0, st.1]);
                        }
                        cur = Some(st);
                    }
                }
                i += 3;
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }

    if segs.is_empty() {
        None
    } else {
        Some(segs)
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
        let (min_edge, max_edge) = if otype == FPDF_PAGEOBJ_TEXT {
            (-0.01f32, 1.01f32)
        } else {
            (-0.5f32, 1.5f32)
        };
        if norm_rect.x + norm_rect.w < min_edge
            || norm_rect.x > max_edge
            || norm_rect.y + norm_rect.h < min_edge
            || norm_rect.y > max_edge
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

        let quad = api.fpdf_page_obj_get_rotated_bounds.and_then(|get_rot| {
            let mut qp = FsQuadPointsF::default();
            if unsafe { get_rot(obj, &mut qp) } != 0 {
                let p1 = geom.pdf_point_to_norm_ui(qp.x1, qp.y1);
                let p2 = geom.pdf_point_to_norm_ui(qp.x2, qp.y2);
                let p3 = geom.pdf_point_to_norm_ui(qp.x3, qp.y3);
                let p4 = geom.pdf_point_to_norm_ui(qp.x4, qp.y4);
                Some([p1.0, p1.1, p2.0, p2.1, p3.0, p3.1, p4.0, p4.1])
            } else {
                None
            }
        });

        let mut text = None;
        let mut font_name = None;
        let mut font_size = None;
        let mut shape_text = None;
        let mut font_family = None;
        let mut font_weight = None;
        let mut font_italic = None;
        let mut dash_pattern = Vec::new();
        let mut line_cap = FPDF_LINECAP_BUTT;
        let mut line_join = FPDF_LINEJOIN_MITER;
        let mut is_stroke_only_path = false;
        let mut path_hit_segments = None;
        let mut form_child_count = 0usize;
        let mut opacity = (fa as f32 / 255.0).clamp(0.0, 1.0);
        let mut rotation_deg = if mat.a.hypot(mat.b) > 1e-6 {
            normalize_deg_180(mat.b.atan2(mat.a).to_degrees())
        } else {
            0.0
        };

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
            opacity = if fa == 0 && sa == 0 {
                1.0
            } else {
                (fa.max(sa) as f32 / 255.0).clamp(0.0, 1.0)
            };

            if let (Some(get_dc), Some(get_da)) =
                (api.fpdf_page_obj_get_dash_count, api.fpdf_page_obj_get_dash_array)
            {
                let dc = unsafe { get_dc(obj) };
                if dc > 0 && dc <= 32 {
                    let mut dbuf = vec![0.0f32; dc as usize];
                    if unsafe { get_da(obj, dbuf.as_mut_ptr(), dbuf.len()) } != 0 {
                        dash_pattern = dbuf;
                    }
                }
            }
            if let Some(get_cap) = api.fpdf_page_obj_get_line_cap {
                let cap = unsafe { get_cap(obj) };
                if cap >= 0 {
                    line_cap = cap;
                }
            }
            if let Some(get_join) = api.fpdf_page_obj_get_line_join {
                let join = unsafe { get_join(obj) };
                if join >= 0 {
                    line_join = join;
                }
            }

            if (fill_mode == FPDF_FILLMODE_NONE || fa == 0) && stroke_flag != 0 && sa > 0 {
                is_stroke_only_path = true;
                path_hit_segments = extract_path_hit_segments(api, obj, &mat, &geom);
            }
            shape_text = get_shape_meta(api, obj).map(|(_, spec)| spec);
        } else if otype == FPDF_PAGEOBJ_FORM {
            form_child_count = api
                .fpdf_form_obj_count_objects
                .map(|f| unsafe { f(obj) }.max(0) as usize)
                .unwrap_or(0);
        }

        if otype == FPDF_PAGEOBJ_TEXT && has_shape_text_child_mark(api, obj).is_some() {
            continue;
        }

        if otype == FPDF_PAGEOBJ_TEXT && !text_page.is_null() {
            let render_mode = unsafe { (api.fpdf_text_obj_get_text_render_mode)(obj) };
            if render_mode == FPDF_TEXTRENDERMODE_INVISIBLE
                || render_mode == FPDF_TEXTRENDERMODE_CLIP
                || ((render_mode == 0 || render_mode == 4) && fa <= 3)
                || ((render_mode == 1 || render_mode == 5) && sa <= 3)
                || (fa <= 3 && sa <= 3)
            {
                continue;
            }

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
                text = Some(fonts::normalize_editable_text(&String::from_utf16_lossy(&buf[..chars])));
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

            rotation_deg = compute_visual_text_angle_deg(&geom, &mat);
            let alpha_byte = if render_mode == 1 || render_mode == 5 {
                sa
            } else {
                fa
            };
            opacity = (alpha_byte as f32 / 255.0).clamp(0.0, 1.0);

            let fnt = unsafe { (api.fpdf_text_obj_get_font)(obj) };
            let (base_opt, fam_hint, weight_hint, italic_hint, flags_hint) =
                query_font_hints(api, fnt);
            font_name = base_opt.clone();
            let raw_name = base_opt.as_deref().unwrap_or("");
            let (matched_fam, matched_bold, matched_italic) = fonts::match_system_font(
                raw_name,
                fam_hint.as_deref(),
                weight_hint,
                italic_hint,
                flags_hint,
            );
            font_family = Some(matched_fam);
            font_weight = weight_hint.or(Some(if matched_bold { 700 } else { 400 }));
            font_italic = Some(matched_italic);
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
            quad,
            rotation_deg,
            font_family,
            font_weight,
            font_italic,
            opacity,
            dash_pattern,
            line_cap,
            line_join,
            is_stroke_only_path,
            path_hit_segments,
            form_child_count,
            text_block: (otype == FPDF_PAGEOBJ_TEXT).then(|| text_block_id(api, obj)).flatten(),
        });
    }

    if !text_page.is_null() {
        unsafe { (api.fpdf_text_close_page)(text_page) };
    }
    Ok(out)
}

#[inline]
fn apply_transform_with_clip(
    api: &PdfiumApi,
    obj: FpdfPageObject,
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
) {
    unsafe {
        (api.fpdf_page_obj_transform)(obj, a, b, c, d, e, f);
        if let Some(tf_clip) = api.fpdf_page_obj_transform_clip_path {
            tf_clip(obj, a, b, c, d, e, f);
        }
    }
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
    transform_objects_batch(
        api,
        doc,
        page_index,
        &[obj_index],
        dx_norm,
        dy_norm,
        scale_x,
        scale_y,
        rotate_deg,
        false,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn transform_objects_batch(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_indices: &[usize],
    dx_norm: f32,
    dy_norm: f32,
    scale_x: f32,
    scale_y: f32,
    rotate_deg: f32,
    flip_h: bool,
    flip_v: bool,
) -> PdfResult<()> {
    if obj_indices.is_empty() {
        return Ok(());
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;

    let mut targets: Vec<FpdfPageObject> = Vec::with_capacity(obj_indices.len());
    let mut seen: HashSet<usize> = HashSet::new();
    let (mut min_l, mut min_b, mut max_r, mut max_t) =
        (f32::MAX, f32::MAX, f32::MIN, f32::MIN);

    for &idx in obj_indices {
        if idx >= count {
            return Err(PdfError::ObjectOutOfRange(idx));
        }
        if !seen.insert(idx) {
            continue;
        }
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if obj.is_null() {
            return Err(PdfError::ObjectOutOfRange(idx));
        }
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0 {
            min_l = min_l.min(l.min(r));
            min_b = min_b.min(b.min(t));
            max_r = max_r.max(l.max(r));
            max_t = max_t.max(b.max(t));
        }
        targets.push(obj);
    }

    if min_l > max_r {
        min_l = 0.0;
        max_r = 0.0;
        min_b = 0.0;
        max_t = 0.0;
    }

    let cx = ((min_l + max_r) * 0.5) as f64;
    let cy = ((min_b + max_t) * 0.5) as f64;
    let (dx_pt, dy_pt) = geom.ui_delta_to_pdf_delta(dx_norm, dy_norm);

    let (raw_sx, raw_sy) = if geom.rotation.rem_euclid(4) % 2 == 1 {
        (
            scale_y as f64 * if flip_v { -1.0 } else { 1.0 },
            scale_x as f64 * if flip_h { -1.0 } else { 1.0 },
        )
    } else {
        (
            scale_x as f64 * if flip_h { -1.0 } else { 1.0 },
            scale_y as f64 * if flip_v { -1.0 } else { 1.0 },
        )
    };
    let rad = (-(rotate_deg as f64)).to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();

    // T(cx + dx, cy + dy) * R(rad) * S(sx, sy) * T(-cx, -cy)
    let a = cos_a * raw_sx;
    let b_m = sin_a * raw_sx;
    let c = -sin_a * raw_sy;
    let d = cos_a * raw_sy;
    let e = (cx + dx_pt as f64) - (a * cx + c * cy);
    let f = (cy + dy_pt as f64) - (b_m * cx + d * cy);

    for &obj in &targets {
        apply_transform_with_clip(api, obj, a, b_m, c, d, e, f);
    }
    for &obj in &targets {
        if let Some((sid, spec)) = get_shape_meta(api, obj) {
            layout_shape_text_children(api, doc, &page, &geom, obj, &sid, &spec)?;
        }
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
    set_object_style_ext(
        api,
        doc,
        page_index,
        &ObjectStyleExtReq {
            obj_indices: vec![obj_index],
            fill_rgba,
            stroke_rgba,
            stroke_width,
            opacity: None,
            dash_pattern: None,
            line_cap: None,
            line_join: None,
            blend_mode: None,
        },
    )
}

pub fn set_object_style_ext(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    req: &ObjectStyleExtReq,
) -> PdfResult<()> {
    if req.obj_indices.is_empty() {
        return Ok(());
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let opacity_alpha = req
        .opacity
        .map(|o| (o.clamp(0.0, 1.0) * 255.0).round() as u8);

    let mut seen = HashSet::new();
    for &obj_index in &req.obj_indices {
        if obj_index >= count {
            return Err(PdfError::ObjectOutOfRange(obj_index));
        }
        if !seen.insert(obj_index) {
            continue;
        }
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
        if obj.is_null() {
            return Err(PdfError::ObjectOutOfRange(obj_index));
        }

        unsafe {
            let otype = (api.fpdf_page_obj_get_type)(obj);
            let (mut cur_fr, mut cur_fg, mut cur_fb, mut cur_fa) = (0u32, 0u32, 0u32, 255u32);
            (api.fpdf_page_obj_get_fill_color)(
                obj,
                &mut cur_fr,
                &mut cur_fg,
                &mut cur_fb,
                &mut cur_fa,
            );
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

            let (nfr, nfg, nfb, mut nfa) = if let Some([r, g, b, a]) = req.fill_rgba {
                (r, g, b, a)
            } else {
                let eff_fa = if otype == FPDF_PAGEOBJ_PATH && cur_fill_mode == FPDF_FILLMODE_NONE {
                    0
                } else {
                    cur_fa as u8
                };
                (cur_fr as u8, cur_fg as u8, cur_fb as u8, eff_fa)
            };
            if let Some(op_a) = opacity_alpha {
                if otype != FPDF_PAGEOBJ_PATH || nfa > 0 {
                    nfa = op_a;
                }
            }
            (api.fpdf_page_obj_set_fill_color)(
                obj,
                nfr as c_uint,
                nfg as c_uint,
                nfb as c_uint,
                nfa as c_uint,
            );

            let mut nsw = req.stroke_width.unwrap_or(cur_sw).max(0.0);
            let (nsr, nsg, nsb, mut nsa) = if let Some([r, g, b, a]) = req.stroke_rgba {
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
            if let Some(op_a) = opacity_alpha {
                if nsa > 0 {
                    nsa = op_a;
                }
            }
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
                    FPDF_FILLMODE_ALTERNATE
                } else {
                    FPDF_FILLMODE_NONE
                };
                (api.fpdf_path_set_draw_mode)(obj, fill_mode, stroke_on);

                if let Some(ref dp) = req.dash_pattern {
                    if dp.is_empty() {
                        (api.fpdf_page_obj_set_dash_array)(obj, std::ptr::null(), 0, 0.0);
                    } else {
                        (api.fpdf_page_obj_set_dash_array)(obj, dp.as_ptr(), dp.len(), 0.0);
                    }
                }
                if let (Some(cap), Some(set_cap)) = (req.line_cap, api.fpdf_page_obj_set_line_cap) {
                    set_cap(obj, cap);
                }
                if let (Some(join), Some(set_join)) =
                    (req.line_join, api.fpdf_page_obj_set_line_join)
                {
                    set_join(obj, join);
                }
            }

            if let (Some(ref bm), Some(set_bm)) = (&req.blend_mode, api.fpdf_page_obj_set_blend_mode)
            {
                if let Ok(c_bm) = CString::new(bm.as_str()) {
                    set_bm(obj, c_bm.as_ptr());
                }
            }
        }
    }

    unsafe {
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
    delete_objects_batch(api, doc, page_index, &[obj_index])
}

pub fn delete_objects_batch(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_indices: &[usize],
) -> PdfResult<()> {
    if obj_indices.is_empty() {
        return Ok(());
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;

    let mut desc: Vec<usize> = obj_indices.to_vec();
    desc.sort_unstable_by(|a, b| b.cmp(a));
    desc.dedup();
    for &idx in &desc {
        if idx >= count {
            return Err(PdfError::ObjectOutOfRange(idx));
        }
    }

    let mut sids = Vec::new();
    for idx in desc {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if obj.is_null() {
            continue;
        }
        if let Some((sid, _)) = get_shape_meta(api, obj) {
            sids.push(sid);
        }
        unsafe {
            if (api.fpdf_page_remove_object)(page.page, obj) == 0 {
                return Err(PdfError::Other("FPDFPage_RemoveObject failed".into()));
            }
            (api.fpdf_page_obj_destroy)(obj);
        }
    }
    for sid in sids {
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
    reorder_object_z_step(
        api,
        doc,
        page_index,
        obj_index,
        if to_front { "front" } else { "back" },
    )
}

pub fn coalesce_page_contents_for_zorder(bytes: &[u8], page_index: usize) -> Option<Vec<u8>> {
    let mut ldoc = lopdf::Document::load_mem(bytes).ok()?;
    if ldoc.is_encrypted() {
        return None;
    }
    let page_num = (page_index + 1) as u32;
    let page_id = *ldoc.get_pages().get(&page_num)?;
    if ldoc.get_page_contents(page_id).len() <= 1 {
        return None;
    }
    let merged = ldoc.get_page_content_with_limit(page_id, 64 * 1024 * 1024).ok()?;
    let stream = lopdf::Stream::new(lopdf::Dictionary::new(), merged);
    let new_id = ldoc.add_object(lopdf::Object::Stream(stream));
    let page_dict = ldoc.get_dictionary_mut(page_id).ok()?;
    page_dict.set(b"Contents", lopdf::Object::Reference(new_id));
    let mut out = Vec::with_capacity(bytes.len() + 256);
    ldoc.save_to(&mut out).ok()?;
    Some(out)
}

pub fn reorder_object_z_step(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    mode: &str,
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

    struct ZGroup {
        members: Vec<FpdfPageObject>,
    }

    let mut groups: Vec<ZGroup> = Vec::new();
    let mut sid_to_group: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut target_group_pos: Option<usize> = None;

    for i in 0..count {
        let cur = unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) };
        if cur.is_null() {
            continue;
        }
        if let Some(child_sid) = has_shape_text_child_mark(api, cur) {
            if let Some(&g_idx) = sid_to_group.get(&child_sid) {
                groups[g_idx].members.push(cur);
                continue;
            }
        }
        let g_idx = groups.len();
        if cur == obj {
            target_group_pos = Some(g_idx);
        }
        if let Some((sid, _)) = get_shape_meta(api, cur) {
            sid_to_group.insert(sid, g_idx);
        }
        groups.push(ZGroup {
            members: vec![cur],
        });
    }

    let Some(pos) = target_group_pos else {
        return Ok(());
    };
    if groups.len() <= 1 {
        return Ok(());
    }
    if (mode == "back" || mode == "backward") && pos == 0 {
        return Ok(());
    }
    if (mode == "front" || mode == "forward") && pos + 1 >= groups.len() {
        return Ok(());
    }

    let moved = groups.remove(pos);
    let target_pos = match mode {
        "front" => groups.len(),
        "back" => 0,
        "forward" => (pos + 1).min(groups.len()),
        "backward" => pos.saturating_sub(1),
        _ => groups.len(),
    };
    groups.insert(target_pos, moved);
    let desired: Vec<FpdfPageObject> = groups.into_iter().flat_map(|g| g.members).collect();

    unsafe {
        let mut removed = Vec::with_capacity(desired.len());
        for m in desired {
            if (api.fpdf_page_remove_object)(page.page, m) != 0 {
                removed.push(m);
            }
        }
        for m in removed {
            (api.fpdf_page_insert_object)(page.page, m);
        }
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub fn align_objects(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_indices: &[usize],
    op: &str,
) -> PdfResult<()> {
    if obj_indices.len() < 2 {
        return Ok(());
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;

    struct Item {
        obj: FpdfPageObject,
        nr: NormRect,
    }

    let mut seen = HashSet::new();
    let mut items: Vec<Item> = Vec::new();
    for &idx in obj_indices {
        if idx >= count {
            return Err(PdfError::ObjectOutOfRange(idx));
        }
        if !seen.insert(idx) {
            continue;
        }
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if obj.is_null() {
            continue;
        }
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0 {
            items.push(Item {
                obj,
                nr: geom.pdf_rect_to_norm_ui([l, b, r, t]),
            });
        }
    }
    if items.len() < 2 {
        return Ok(());
    }

    let min_x = items.iter().map(|it| it.nr.x).fold(f32::MAX, f32::min);
    let max_x = items
        .iter()
        .map(|it| it.nr.x + it.nr.w)
        .fold(f32::MIN, f32::max);
    let min_y = items.iter().map(|it| it.nr.y).fold(f32::MAX, f32::min);
    let max_y = items
        .iter()
        .map(|it| it.nr.y + it.nr.h)
        .fold(f32::MIN, f32::max);

    let mut deltas: Vec<(FpdfPageObject, f32, f32)> = Vec::new();
    if op == "distribute_h" || op == "distribute_v" {
        if items.len() < 3 {
            return Ok(());
        }
        let is_h = op == "distribute_h";
        items.sort_by(|a, b| {
            let ca = if is_h {
                a.nr.x + a.nr.w * 0.5
            } else {
                a.nr.y + a.nr.h * 0.5
            };
            let cb = if is_h {
                b.nr.x + b.nr.w * 0.5
            } else {
                b.nr.y + b.nr.h * 0.5
            };
            ca.partial_cmp(&cb).unwrap_or(std::cmp::Ordering::Equal)
        });
        let first_c = if is_h {
            items[0].nr.x + items[0].nr.w * 0.5
        } else {
            items[0].nr.y + items[0].nr.h * 0.5
        };
        let last = items.last().unwrap();
        let last_c = if is_h {
            last.nr.x + last.nr.w * 0.5
        } else {
            last.nr.y + last.nr.h * 0.5
        };
        let span = last_c - first_c;
        let n = (items.len() - 1) as f32;
        for (i, it) in items.iter().enumerate() {
            let target_c = first_c + span * (i as f32) / n;
            let cur_c = if is_h {
                it.nr.x + it.nr.w * 0.5
            } else {
                it.nr.y + it.nr.h * 0.5
            };
            let d = target_c - cur_c;
            deltas.push((it.obj, if is_h { d } else { 0.0 }, if is_h { 0.0 } else { d }));
        }
    } else {
        for it in &items {
            let (dx, dy) = match op {
                "left" => (min_x - it.nr.x, 0.0),
                "center_h" => ((min_x + max_x) * 0.5 - (it.nr.x + it.nr.w * 0.5), 0.0),
                "right" => (max_x - (it.nr.x + it.nr.w), 0.0),
                "top" => (0.0, min_y - it.nr.y),
                "center_v" => (0.0, (min_y + max_y) * 0.5 - (it.nr.y + it.nr.h * 0.5)),
                "bottom" => (0.0, max_y - (it.nr.y + it.nr.h)),
                _ => (0.0, 0.0),
            };
            deltas.push((it.obj, dx, dy));
        }
    }

    for (obj, dx_norm, dy_norm) in deltas {
        if dx_norm.abs() <= 1e-5 && dy_norm.abs() <= 1e-5 {
            continue;
        }
        let (dx_pt, dy_pt) = geom.ui_delta_to_pdf_delta(dx_norm, dy_norm);
        apply_transform_with_clip(api, obj, 1.0, 0.0, 0.0, 1.0, dx_pt as f64, dy_pt as f64);
        if let Some((sid, spec)) = get_shape_meta(api, obj) {
            layout_shape_text_children(api, doc, &page, &geom, obj, &sid, &spec)?;
        }
    }

    unsafe {
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}

pub(crate) fn mul_fs_matrix(p: &FsMatrix, c: &FsMatrix) -> FsMatrix {
    FsMatrix {
        a: p.a * c.a + p.c * c.b,
        b: p.b * c.a + p.d * c.b,
        c: p.a * c.c + p.c * c.d,
        d: p.b * c.c + p.d * c.d,
        e: p.a * c.e + p.c * c.f + p.e,
        f: p.b * c.e + p.d * c.f + p.f,
    }
}

fn clone_single_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page: &OwnedPage,
    text_page: FpdfTextPage,
    src_obj: FpdfPageObject,
    parent_mat: &FsMatrix,
    shift_pdf: (f32, f32),
) -> Option<FpdfPageObject> {
    let otype = unsafe { (api.fpdf_page_obj_get_type)(src_obj) };
    let mut local_mat = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    unsafe {
        (api.fpdf_page_obj_get_matrix)(src_obj, &mut local_mat);
    }
    let mut total_mat = mul_fs_matrix(parent_mat, &local_mat);
    total_mat.e += shift_pdf.0;
    total_mat.f += shift_pdf.1;

    let (mut fr, mut fg, mut fb, mut fa) = (0u32, 0u32, 0u32, 255u32);
    let (mut sr, mut sg, mut sb, mut sa) = (0u32, 0u32, 0u32, 0u32);
    let mut sw = 0.0f32;
    unsafe {
        (api.fpdf_page_obj_get_fill_color)(src_obj, &mut fr, &mut fg, &mut fb, &mut fa);
        (api.fpdf_page_obj_get_stroke_color)(src_obj, &mut sr, &mut sg, &mut sb, &mut sa);
        (api.fpdf_page_obj_get_stroke_width)(src_obj, &mut sw);
    }

    match otype {
        FPDF_PAGEOBJ_PATH => {
            let (Some(count_fn), Some(get_seg), Some(get_pt), Some(get_type), Some(get_close)) = (
                api.fpdf_path_count_segments,
                api.fpdf_path_get_path_segment,
                api.fpdf_path_segment_get_point,
                api.fpdf_path_segment_get_type,
                api.fpdf_path_segment_get_close,
            ) else {
                return None;
            };
            let n = unsafe { count_fn(src_obj) };
            if n <= 0 {
                return None;
            }
            let n = n as usize;
            let mut new_path: FpdfPageObject = std::ptr::null_mut();
            let mut i = 0usize;
            while i < n {
                let s0 = unsafe { get_seg(src_obj, i as c_int) };
                if s0.is_null() {
                    i += 1;
                    continue;
                }
                let stype = unsafe { get_type(s0) };
                let (mut x0, mut y0) = (0.0f32, 0.0f32);
                if unsafe { get_pt(s0, &mut x0, &mut y0) } == 0 {
                    i += 1;
                    continue;
                }
                if new_path.is_null() {
                    new_path = unsafe { (api.fpdf_page_obj_create_new_path)(x0, y0) };
                    if new_path.is_null() {
                        return None;
                    }
                    i += 1;
                    continue;
                }
                if stype == FPDF_SEGMENT_MOVETO {
                    unsafe { (api.fpdf_path_move_to)(new_path, x0, y0) };
                    i += 1;
                } else if stype == FPDF_SEGMENT_LINETO {
                    unsafe { (api.fpdf_path_line_to)(new_path, x0, y0) };
                    if unsafe { get_close(s0) } != 0 {
                        unsafe { (api.fpdf_path_close)(new_path) };
                    }
                    i += 1;
                } else if stype == FPDF_SEGMENT_BEZIERTO && i + 2 < n {
                    let s1 = unsafe { get_seg(src_obj, (i + 1) as c_int) };
                    let s2 = unsafe { get_seg(src_obj, (i + 2) as c_int) };
                    let (mut x1, mut y1, mut x2, mut y2) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
                    if let (Some(bez), false, false) =
                        (api.fpdf_path_bezier_to, s1.is_null(), s2.is_null())
                    {
                        if unsafe { get_pt(s1, &mut x1, &mut y1) } != 0
                            && unsafe { get_pt(s2, &mut x2, &mut y2) } != 0
                        {
                            unsafe { bez(new_path, x0, y0, x1, y1, x2, y2) };
                            if unsafe { get_close(s2) } != 0 {
                                unsafe { (api.fpdf_path_close)(new_path) };
                            }
                            i += 3;
                            continue;
                        }
                    }
                    i += 1;
                } else {
                    i += 1;
                }
            }
            if new_path.is_null() {
                return None;
            }
            unsafe {
                let (mut fill_mode, mut stroke_on) = (FPDF_FILLMODE_NONE, 0);
                (api.fpdf_path_get_draw_mode)(src_obj, &mut fill_mode, &mut stroke_on);
                (api.fpdf_page_obj_set_fill_color)(new_path, fr, fg, fb, fa);
                (api.fpdf_page_obj_set_stroke_color)(new_path, sr, sg, sb, sa);
                (api.fpdf_page_obj_set_stroke_width)(new_path, sw);
                (api.fpdf_path_set_draw_mode)(new_path, fill_mode, stroke_on);
                (api.fpdf_page_obj_set_matrix)(new_path, &total_mat);

                if let (Some(get_dc), Some(get_da)) = (
                    api.fpdf_page_obj_get_dash_count,
                    api.fpdf_page_obj_get_dash_array,
                ) {
                    let dc = get_dc(src_obj);
                    if dc > 0 && dc <= 32 {
                        let mut dp = vec![0.0f32; dc as usize];
                        if get_da(src_obj, dp.as_mut_ptr(), dp.len()) != 0 {
                            (api.fpdf_page_obj_set_dash_array)(new_path, dp.as_ptr(), dp.len(), 0.0);
                        }
                    }
                }
                if let (Some(get_c), Some(set_c)) =
                    (api.fpdf_page_obj_get_line_cap, api.fpdf_page_obj_set_line_cap)
                {
                    let c = get_c(src_obj);
                    if c >= 0 {
                        set_c(new_path, c);
                    }
                }
                if let (Some(get_j), Some(set_j)) = (
                    api.fpdf_page_obj_get_line_join,
                    api.fpdf_page_obj_set_line_join,
                ) {
                    let j = get_j(src_obj);
                    if j >= 0 {
                        set_j(new_path, j);
                    }
                }
            }
            Some(new_path)
        }
        FPDF_PAGEOBJ_IMAGE => {
            let bmp = unsafe { (api.fpdf_image_obj_get_bitmap)(src_obj) };
            if bmp.is_null() {
                return None;
            }
            let img_obj = unsafe { (api.fpdf_page_obj_new_image_obj)(doc.doc) };
            if img_obj.is_null() {
                unsafe { (api.fpdf_bitmap_destroy)(bmp) };
                return None;
            }
            let mut p_handle = page.page;
            let ok = unsafe { (api.fpdf_image_obj_set_bitmap)(&mut p_handle, 1, img_obj, bmp) };
            unsafe { (api.fpdf_bitmap_destroy)(bmp) };
            if ok == 0 {
                unsafe { (api.fpdf_page_obj_destroy)(img_obj) };
                return None;
            }
            unsafe {
                (api.fpdf_image_obj_set_matrix)(
                    img_obj,
                    total_mat.a as f64,
                    total_mat.b as f64,
                    total_mat.c as f64,
                    total_mat.d as f64,
                    total_mat.e as f64,
                    total_mat.f as f64,
                );
                if fa < 255 {
                    (api.fpdf_page_obj_set_fill_color)(img_obj, fr, fg, fb, fa);
                }
            }
            Some(img_obj)
        }
        FPDF_PAGEOBJ_TEXT => {
            if text_page.is_null() {
                return None;
            }
            let bytes_len =
                unsafe { (api.fpdf_text_obj_get_text)(src_obj, text_page, std::ptr::null_mut(), 0) };
            if bytes_len < 2 {
                return None;
            }
            let mut buf = vec![0u16; (bytes_len as usize + 1) / 2];
            let ret = unsafe {
                (api.fpdf_text_obj_get_text)(
                    src_obj,
                    text_page,
                    buf.as_mut_ptr(),
                    (buf.len() * 2) as c_ulong,
                )
            };
            let chars = ((ret as usize) / 2).saturating_sub(1).min(buf.len());
            let txt = String::from_utf16_lossy(&buf[..chars]);
            if txt.trim().is_empty() {
                return None;
            }
            let mut raw_fs = 12.0f32;
            unsafe {
                let _ = (api.fpdf_text_obj_get_font_size)(src_obj, &mut raw_fs);
            }
            let sy = (total_mat.c * total_mat.c + total_mat.d * total_mat.d)
                .sqrt()
                .max(0.001);
            let eff_size = (raw_fs * sy).max(4.0);
            let sx = (total_mat.a * total_mat.a + total_mat.b * total_mat.b)
                .sqrt()
                .max(0.001);
            let norm_mat = FsMatrix {
                a: (total_mat.a / sx) * (sx / sy).clamp(0.4, 2.5),
                b: (total_mat.b / sx) * (sx / sy).clamp(0.4, 2.5),
                c: total_mat.c / sy,
                d: total_mat.d / sy,
                e: total_mat.e,
                f: total_mat.f,
            };

            let src_fnt = unsafe { (api.fpdf_text_obj_get_font)(src_obj) };
            let (base_opt, fam_hint, weight_hint, italic_hint, flags_hint) =
                query_font_hints(api, src_fnt);
            let (fam, bold, italic) = fonts::match_system_font(
                base_opt.as_deref().unwrap_or(""),
                fam_hint.as_deref(),
                weight_hint,
                italic_hint,
                flags_hint,
            );
            let font_bytes = fonts::load_font_bytes(&fam, bold, italic).ok()?;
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
                return None;
            }
            let new_txt = unsafe { (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, eff_size) };
            if new_txt.is_null() {
                unsafe { (api.fpdf_font_close)(fnt) };
                return None;
            }
            let u16s = to_utf16_null(&txt);
            let ok = unsafe { (api.fpdf_text_set_text)(new_txt, u16s.as_ptr()) };
            if ok == 0 {
                unsafe {
                    (api.fpdf_page_obj_destroy)(new_txt);
                    (api.fpdf_font_close)(fnt);
                }
                return None;
            }
            unsafe {
                let rmode = (api.fpdf_text_obj_get_text_render_mode)(src_obj);
                (api.fpdf_page_obj_set_fill_color)(new_txt, fr, fg, fb, fa);
                if rmode == 1 || rmode == 2 {
                    (api.fpdf_text_obj_set_text_render_mode)(new_txt, rmode);
                    (api.fpdf_page_obj_set_stroke_color)(new_txt, sr, sg, sb, sa);
                    (api.fpdf_page_obj_set_stroke_width)(new_txt, sw.max(0.25));
                }
                (api.fpdf_page_obj_set_matrix)(new_txt, &norm_mat);
                (api.fpdf_font_close)(fnt);
            }
            Some(new_txt)
        }
        _ => None,
    }
}

pub fn duplicate_objects(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_indices: &[usize],
    offset_norm_x: f32,
    offset_norm_y: f32,
) -> PdfResult<Vec<usize>> {
    if obj_indices.is_empty() {
        return Ok(Vec::new());
    }
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let shift_pdf = geom.ui_delta_to_pdf_delta(offset_norm_x, offset_norm_y);
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    for &idx in obj_indices {
        if idx >= count {
            return Err(PdfError::ObjectOutOfRange(idx));
        }
    }
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };

    let identity = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };

    let mut seen = HashSet::new();
    let mut created: Vec<FpdfPageObject> = Vec::new();
    let mut shape_specs: Vec<(usize, ShapeTextSpec)> = Vec::new();

    for &idx in obj_indices {
        if !seen.insert(idx) {
            continue;
        }
        let src = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if src.is_null() {
            continue;
        }
        if let Some(cloned) = clone_single_object(api, doc, &page, text_page, src, &identity, shift_pdf)
        {
            if let Some((_, spec)) = get_shape_meta(api, src) {
                let sid = format!("s{}", uuid::Uuid::new_v4().simple());
                set_or_clear_shape_meta(api, doc.doc, cloned, Some((&sid, &spec)));
                shape_specs.push((created.len(), spec));
            }
            created.push(cloned);
        }
    }

    if !text_page.is_null() {
        unsafe { (api.fpdf_text_close_page)(text_page) };
    }

    let mut new_indices = Vec::with_capacity(created.len());
    for obj in &created {
        unsafe { (api.fpdf_page_insert_object)(page.page, *obj) };
        let new_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
        for i in (0..new_count).rev() {
            if unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) } == *obj {
                new_indices.push(i);
                break;
            }
        }
    }

    for (c_pos, spec) in shape_specs {
        let obj = created[c_pos];
        if let Some((sid, _)) = get_shape_meta(api, obj) {
            layout_shape_text_children(api, doc, &page, &geom, obj, &sid, &spec)?;
        }
    }

    // Re-resolve indices after potential shape text child insertions
    let mut final_indices = Vec::with_capacity(created.len());
    let final_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    for obj in &created {
        for i in 0..final_count {
            if unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) } == *obj {
                final_indices.push(i);
                break;
            }
        }
    }
    if final_indices.is_empty() && !new_indices.is_empty() {
        final_indices = new_indices;
    }

    unsafe {
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(final_indices)
}

pub fn ungroup_form_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    form_obj_index: usize,
) -> PdfResult<usize> {
    let (Some(count_fn), Some(get_fn)) =
        (api.fpdf_form_obj_count_objects, api.fpdf_form_obj_get_object)
    else {
        return Err(PdfError::Other(
            "PDFium FormXObject enumeration API unavailable".into(),
        ));
    };

    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if form_obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(form_obj_index));
    }
    let form_obj = unsafe { (api.fpdf_page_get_object)(page.page, form_obj_index as c_int) };
    if form_obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(form_obj_index));
    }
    if unsafe { (api.fpdf_page_obj_get_type)(form_obj) } != FPDF_PAGEOBJ_FORM {
        return Err(PdfError::InvalidObjectType("form".into()));
    }

    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    let mut created: Vec<FpdfPageObject> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn walk_form(
        api: &PdfiumApi,
        doc: &OwnedDoc,
        page: &OwnedPage,
        text_page: FpdfTextPage,
        count_fn: unsafe extern "C" fn(FpdfPageObject) -> c_int,
        get_fn: unsafe extern "C" fn(FpdfPageObject, c_ulong) -> FpdfPageObject,
        container: FpdfPageObject,
        parent_mat: &FsMatrix,
        depth: usize,
        out: &mut Vec<FpdfPageObject>,
    ) {
        if depth > 4 {
            return;
        }
        let mut own_mat = FsMatrix {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        };
        unsafe {
            (api.fpdf_page_obj_get_matrix)(container, &mut own_mat);
        }
        let total = mul_fs_matrix(parent_mat, &own_mat);
        let n = unsafe { count_fn(container) }.max(0) as c_ulong;
        for i in 0..n {
            let child = unsafe { get_fn(container, i) };
            if child.is_null() {
                continue;
            }
            if unsafe { (api.fpdf_page_obj_get_type)(child) } == FPDF_PAGEOBJ_FORM {
                walk_form(
                    api,
                    doc,
                    page,
                    text_page,
                    count_fn,
                    get_fn,
                    child,
                    &total,
                    depth + 1,
                    out,
                );
            } else if let Some(cloned) =
                clone_single_object(api, doc, page, text_page, child, &total, (0.0, 0.0))
            {
                out.push(cloned);
            }
        }
    }

    let identity = FsMatrix {
        a: 1.0,
        b: 0.0,
        c: 0.0,
        d: 1.0,
        e: 0.0,
        f: 0.0,
    };
    walk_form(
        api,
        doc,
        &page,
        text_page,
        count_fn,
        get_fn,
        form_obj,
        &identity,
        0,
        &mut created,
    );
    if !text_page.is_null() {
        unsafe { (api.fpdf_text_close_page)(text_page) };
    }

    if created.is_empty() {
        return Err(PdfError::Other(
            "Form XObject contains no ungroupable objects".into(),
        ));
    }

    let inserted_count = created.len();
    unsafe {
        if (api.fpdf_page_remove_object)(page.page, form_obj) == 0 {
            for obj in created {
                (api.fpdf_page_obj_destroy)(obj);
            }
            return Err(PdfError::Other("FPDFPage_RemoveObject failed".into()));
        }
        (api.fpdf_page_obj_destroy)(form_obj);

        for (ci, obj) in created.into_iter().enumerate() {
            if (api.fpdf_page_insert_object_at_index)(page.page, obj, form_obj_index + ci) == 0 {
                (api.fpdf_page_insert_object)(page.page, obj);
            }
        }
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }

    Ok(inserted_count)
}

pub fn insert_image_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    img_bytes: &[u8],
    norm_rect: NormRect,
) -> PdfResult<()> {
    let rgba = crate::image_decode::decode_image_to_rgba(img_bytes)?;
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

pub fn replace_image_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_index: usize,
    img_bytes: &[u8],
) -> PdfResult<()> {
    let rgba = crate::image_decode::decode_image_to_rgba(img_bytes)?;
    let (iw, ih) = rgba.dimensions();
    let mut bgra = rgba.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2);
    }

    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    if obj_index >= count {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    let img_obj = unsafe { (api.fpdf_page_get_object)(page.page, obj_index as c_int) };
    if img_obj.is_null() {
        return Err(PdfError::ObjectOutOfRange(obj_index));
    }
    if unsafe { (api.fpdf_page_obj_get_type)(img_obj) } != FPDF_PAGEOBJ_IMAGE {
        return Err(PdfError::InvalidObjectType("image".into()));
    }

    let mut mat = FsMatrix {
        a: 100.0,
        b: 0.0,
        c: 0.0,
        d: 100.0,
        e: 0.0,
        f: 0.0,
    };
    unsafe {
        (api.fpdf_page_obj_get_matrix)(img_obj, &mut mat);
    }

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
        let mut p_handle = page.page;
        let ok = (api.fpdf_image_obj_set_bitmap)(&mut p_handle, 1, img_obj, bmp);
        (api.fpdf_bitmap_destroy)(bmp);
        if ok == 0 {
            return Err(PdfError::Other("FPDFImageObj_SetBitmap failed".into()));
        }
        (api.fpdf_image_obj_set_matrix)(
            img_obj,
            mat.a as f64,
            mat.b as f64,
            mat.c as f64,
            mat.d as f64,
            mat.e as f64,
            mat.f as f64,
        );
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
    insert_shape_object(
        api,
        doc,
        page_index,
        &InsertShapeReq {
            kind: "rect".to_string(),
            norm_rect,
            fill_rgba,
            stroke_rgba,
            stroke_width,
            dash_pattern: Vec::new(),
            line_cap: FPDF_LINECAP_BUTT,
            line_join: FPDF_LINEJOIN_MITER,
        },
    )
}

pub fn insert_shape_object(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    req: &InsertShapeReq,
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let [pl, pb, pr, pt] = geom.norm_ui_rect_to_pdf(req.norm_rect);
    let w = (pr - pl).max(1.0);
    let h = (pt - pb).max(1.0);
    let kind = req.kind.as_str();

    unsafe {
        let mut open_path = false;
        let obj = match kind {
            "round_rect" => {
                let r = (w.min(h) * 0.16).min(18.0).max(1.0);
                let k = r * 0.55228475;
                let p = (api.fpdf_page_obj_create_new_path)(pl + r, pb);
                if !p.is_null() {
                    (api.fpdf_path_line_to)(p, pr - r, pb);
                    if let Some(bez) = api.fpdf_path_bezier_to {
                        bez(p, pr - r + k, pb, pr, pb + r - k, pr, pb + r);
                        (api.fpdf_path_line_to)(p, pr, pt - r);
                        bez(p, pr, pt - r + k, pr - r + k, pt, pr - r, pt);
                        (api.fpdf_path_line_to)(p, pl + r, pt);
                        bez(p, pl + r - k, pt, pl, pt - r + k, pl, pt - r);
                        (api.fpdf_path_line_to)(p, pl, pb + r);
                        bez(p, pl, pb + r - k, pl + r - k, pb, pl + r, pb);
                    } else {
                        (api.fpdf_path_line_to)(p, pr, pb);
                        (api.fpdf_path_line_to)(p, pr, pt);
                        (api.fpdf_path_line_to)(p, pl, pt);
                    }
                    (api.fpdf_path_close)(p);
                }
                p
            }
            "ellipse" => {
                let cx = (pl + pr) * 0.5;
                let cy = (pb + pt) * 0.5;
                let rx = w * 0.5;
                let ry = h * 0.5;
                let kx = rx * 0.55228475;
                let ky = ry * 0.55228475;
                let p = (api.fpdf_page_obj_create_new_path)(cx + rx, cy);
                if !p.is_null() {
                    if let Some(bez) = api.fpdf_path_bezier_to {
                        bez(p, cx + rx, cy + ky, cx + kx, cy + ry, cx, cy + ry);
                        bez(p, cx - kx, cy + ry, cx - rx, cy + ky, cx - rx, cy);
                        bez(p, cx - rx, cy - ky, cx - kx, cy - ry, cx, cy - ry);
                        bez(p, cx + kx, cy - ry, cx + rx, cy - ky, cx + rx, cy);
                    } else {
                        (api.fpdf_path_line_to)(p, cx, cy + ry);
                        (api.fpdf_path_line_to)(p, cx - rx, cy);
                        (api.fpdf_path_line_to)(p, cx, cy - ry);
                    }
                    (api.fpdf_path_close)(p);
                }
                p
            }
            "line" | "arrow" => {
                open_path = true;
                let (x0, y0) = geom.norm_ui_to_pdf_point(
                    req.norm_rect.x,
                    req.norm_rect.y + req.norm_rect.h * 0.5,
                );
                let (x1, y1) = geom.norm_ui_to_pdf_point(
                    req.norm_rect.x + req.norm_rect.w,
                    req.norm_rect.y + req.norm_rect.h * 0.5,
                );
                let p = (api.fpdf_page_obj_create_new_path)(x0, y0);
                if !p.is_null() {
                    (api.fpdf_path_line_to)(p, x1, y1);
                    if kind == "arrow" {
                        let dx = x1 - x0;
                        let dy = y1 - y0;
                        let len = dx.hypot(dy).max(1.0);
                        let ux = dx / len;
                        let uy = dy / len;
                        let px = -uy;
                        let py = ux;
                        let head_len = (len * 0.24).clamp(6.0, 18.0);
                        let head_hw = head_len * 0.52;
                        let w1x = x1 - ux * head_len + px * head_hw;
                        let w1y = y1 - uy * head_len + py * head_hw;
                        let w2x = x1 - ux * head_len - px * head_hw;
                        let w2y = y1 - uy * head_len - py * head_hw;
                        (api.fpdf_path_move_to)(p, w1x, w1y);
                        (api.fpdf_path_line_to)(p, x1, y1);
                        (api.fpdf_path_line_to)(p, w2x, w2y);
                    }
                }
                p
            }
            _ => (api.fpdf_page_obj_create_new_rect)(pl, pb, w, h),
        };

        if obj.is_null() {
            return Err(PdfError::Other("Failed to create shape object".into()));
        }

        let eff_sw = if open_path {
            req.stroke_width.max(1.5)
        } else {
            req.stroke_width.max(0.0)
        };
        let eff_stroke_rgba = if open_path && req.stroke_rgba[3] == 0 {
            [
                req.fill_rgba[0],
                req.fill_rgba[1],
                req.fill_rgba[2],
                if req.fill_rgba[3] > 0 { req.fill_rgba[3] } else { 255 },
            ]
        } else {
            req.stroke_rgba
        };
        let eff_fill_rgba = if open_path {
            [0, 0, 0, 0]
        } else {
            req.fill_rgba
        };

        (api.fpdf_page_obj_set_fill_color)(
            obj,
            eff_fill_rgba[0] as c_uint,
            eff_fill_rgba[1] as c_uint,
            eff_fill_rgba[2] as c_uint,
            eff_fill_rgba[3] as c_uint,
        );
        (api.fpdf_page_obj_set_stroke_color)(
            obj,
            eff_stroke_rgba[0] as c_uint,
            eff_stroke_rgba[1] as c_uint,
            eff_stroke_rgba[2] as c_uint,
            eff_stroke_rgba[3] as c_uint,
        );
        (api.fpdf_page_obj_set_stroke_width)(obj, eff_sw);
        let stroke = if eff_stroke_rgba[3] > 0 && eff_sw > 0.0 {
            1
        } else {
            0
        };
        let fill_mode = if !open_path && (eff_fill_rgba[3] > 0 || stroke == 0) {
            FPDF_FILLMODE_ALTERNATE
        } else {
            FPDF_FILLMODE_NONE
        };
        (api.fpdf_path_set_draw_mode)(obj, fill_mode, stroke);

        if !req.dash_pattern.is_empty() {
            (api.fpdf_page_obj_set_dash_array)(
                obj,
                req.dash_pattern.as_ptr(),
                req.dash_pattern.len(),
                0.0,
            );
        }
        if let Some(set_cap) = api.fpdf_page_obj_set_line_cap {
            set_cap(obj, req.line_cap);
        }
        if let Some(set_join) = api.fpdf_page_obj_set_line_join {
            set_join(obj, req.line_join);
        }

        (api.fpdf_page_insert_object)(page.page, obj);
        if (api.fpdf_page_generate_content)(page.page) == 0 {
            return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
        }
    }
    Ok(())
}
