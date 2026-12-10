use crate::pdfium_ffi::{
    to_utf16_null, FsRectF, OwnedDoc, OwnedPage, PdfiumApi, FPDF_ANNOT, FPDF_BITMAP_BGRA,
    FPDF_FORCEHALFTONE, FpdfBookmark,
};
use crate::types::{BookmarkNode, PageTextMap, PdfError, PdfResult, SearchMatch};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder};
use std::ffi::{c_int, c_void};

pub fn render_page_bgra(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    scale: f32,
    max_dim: u32,
) -> PdfResult<(u32, u32, Vec<u8>)> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let geom = page.geometry();
    let (disp_w, disp_h) = geom.display_size();

    let mut target_w = (disp_w * scale).round().max(1.0) as u32;
    let mut target_h = (disp_h * scale).round().max(1.0) as u32;

    if target_w > max_dim || target_h > max_dim {
        let ratio = (max_dim as f32 / target_w as f32).min(max_dim as f32 / target_h as f32);
        target_w = ((target_w as f32) * ratio).round().max(1.0) as u32;
        target_h = ((target_h as f32) * ratio).round().max(1.0) as u32;
    }

    const MAX_PIXELS: u64 = 12_000_000;
    let total_px = (target_w as u64) * (target_h as u64);
    if total_px > MAX_PIXELS {
        let ratio = ((MAX_PIXELS as f64) / (total_px as f64)).sqrt();
        target_w = ((target_w as f64) * ratio).floor().max(1.0) as u32;
        target_h = ((target_h as f64) * ratio).floor().max(1.0) as u32;
    }

    let stride = (target_w * 4) as usize;
    let mut bgra = vec![0u8; stride * target_h as usize];

    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            target_w as c_int,
            target_h as c_int,
            FPDF_BITMAP_BGRA,
            bgra.as_mut_ptr() as *mut c_void,
            stride as c_int,
        );
        if bmp.is_null() {
            return Err(PdfError::Other("FPDFBitmap_CreateEx returned null".into()));
        }
        (api.fpdf_bitmap_fill_rect)(
            bmp,
            0,
            0,
            target_w as c_int,
            target_h as c_int,
            0xFFFF_FFFF,
        );
        (api.fpdf_render_page_bitmap)(
            bmp,
            page.page,
            0,
            0,
            target_w as c_int,
            target_h as c_int,
            0,
            FPDF_ANNOT | FPDF_FORCEHALFTONE,
        );
        if !doc.form_handle.is_null() {
            (api.fpdf_ffl_draw)(
                doc.form_handle,
                bmp,
                page.page,
                0,
                0,
                target_w as c_int,
                target_h as c_int,
                0,
                FPDF_ANNOT | FPDF_FORCEHALFTONE,
            );
        }
        (api.fpdf_bitmap_destroy)(bmp);
    }

    Ok((target_w, target_h, bgra))
}

pub fn encode_bgra_to_rgb_png(w: u32, h: u32, bgra: &[u8]) -> PdfResult<Vec<u8>> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    let mut out = Vec::with_capacity((w * h) as usize);
    let enc = PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::NoFilter);
    enc.write_image(&rgb, w, h, ColorType::Rgb8.into())?;
    Ok(out)
}

pub fn encode_bgra_to_jpeg(w: u32, h: u32, bgra: &[u8], quality: u8) -> PdfResult<Vec<u8>> {
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    let mut out = Vec::with_capacity((w * h / 4).max(16 * 1024) as usize);
    let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
    enc.encode(&rgb, w, h, ColorType::Rgb8.into())?;
    Ok(out)
}

pub fn render_page_png(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    scale: f32,
    max_dim: u32,
) -> PdfResult<Vec<u8>> {
    let (w, h, buf) = render_page_bgra(api, doc, page_index, scale, max_dim)?;
    encode_bgra_to_rgb_png(w, h, &buf)
}

pub fn render_page_tile_bgra(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    virtual_w: u32,
    virtual_h: u32,
    tile_x: u32,
    tile_y: u32,
    tile_w: u32,
    tile_h: u32,
) -> PdfResult<(u32, u32, Vec<u8>)> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;

    let mut svw = virtual_w.max(1);
    let mut svh = virtual_h.max(1);
    let mut sx = tile_x.min(svw - 1);
    let mut sy = tile_y.min(svh - 1);
    let mut tw = tile_w.max(1).min(svw - sx);
    let mut th = tile_h.max(1).min(svh - sy);

    const MAX_TILE_PIXELS: u64 = 6_000_000;
    let total_px = (tw as u64) * (th as u64);
    if total_px > MAX_TILE_PIXELS {
        let ratio = ((MAX_TILE_PIXELS as f64) / (total_px as f64)).sqrt();
        svw = ((svw as f64) * ratio).round().max(1.0) as u32;
        svh = ((svh as f64) * ratio).round().max(1.0) as u32;
        sx = (((sx as f64) * ratio).floor().max(0.0) as u32).min(svw - 1);
        sy = (((sy as f64) * ratio).floor().max(0.0) as u32).min(svh - 1);
        tw = (((tw as f64) * ratio).floor().max(1.0) as u32).min(svw - sx);
        th = (((th as f64) * ratio).floor().max(1.0) as u32).min(svh - sy);
    }

    let stride = (tw * 4) as usize;
    let mut bgra = vec![0u8; stride * th as usize];

    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            tw as c_int,
            th as c_int,
            FPDF_BITMAP_BGRA,
            bgra.as_mut_ptr() as *mut c_void,
            stride as c_int,
        );
        if bmp.is_null() {
            return Err(PdfError::Other("FPDFBitmap_CreateEx (tile) returned null".into()));
        }
        (api.fpdf_bitmap_fill_rect)(bmp, 0, 0, tw as c_int, th as c_int, 0xFFFF_FFFF);
        (api.fpdf_render_page_bitmap)(
            bmp,
            page.page,
            -(sx as c_int),
            -(sy as c_int),
            svw as c_int,
            svh as c_int,
            0,
            FPDF_ANNOT | FPDF_FORCEHALFTONE,
        );
        if !doc.form_handle.is_null() {
            (api.fpdf_ffl_draw)(
                doc.form_handle,
                bmp,
                page.page,
                -(sx as c_int),
                -(sy as c_int),
                svw as c_int,
                svh as c_int,
                0,
                FPDF_ANNOT | FPDF_FORCEHALFTONE,
            );
        }
        (api.fpdf_bitmap_destroy)(bmp);
    }

    Ok((tw, th, bgra))
}

pub fn render_page_tile_png(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    virtual_w: u32,
    virtual_h: u32,
    tile_x: u32,
    tile_y: u32,
    tile_w: u32,
    tile_h: u32,
) -> PdfResult<Vec<u8>> {
    let (w, h, buf) = render_page_tile_bgra(
        api, doc, page_index, virtual_w, virtual_h, tile_x, tile_y, tile_w, tile_h,
    )?;
    encode_bgra_to_rgb_png(w, h, &buf)
}

pub fn render_thumbnail_jpeg(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    max_width: u32,
) -> PdfResult<Vec<u8>> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let (disp_w, _) = page.geometry().display_size();
    drop(page);
    let scale = (max_width as f32 / disp_w.max(1.0)).clamp(0.05, 2.0);
    let (w, h, bgra) = render_page_bgra(api, doc, page_index, scale, max_width * 2)?;

    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    let mut out = Vec::with_capacity(16 * 1024);
    let mut enc = JpegEncoder::new_with_quality(&mut out, 82);
    enc.encode(&rgb, w, h, ColorType::Rgb8.into())?;
    Ok(out)
}

pub fn render_thumbnail_bgra(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    max_width: u32,
) -> PdfResult<(u32, u32, Vec<u8>)> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let (disp_w, _) = page.geometry().display_size();
    drop(page);
    let scale = (max_width as f32 / disp_w.max(1.0)).clamp(0.05, 8.0);
    render_page_bgra(api, doc, page_index, scale, (max_width * 4).max(1200))
}

pub fn render_thumbnail_png(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    max_width: u32,
) -> PdfResult<Vec<u8>> {
    let (w, h, bgra) = render_thumbnail_bgra(api, doc, page_index, max_width)?;
    encode_bgra_to_rgb_png(w, h, &bgra)
}

pub fn extract_page_text(api: &PdfiumApi, doc: &OwnedDoc, page_index: usize) -> PdfResult<String> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    if text_page.is_null() {
        return Ok(String::new());
    }
    let count = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0);
    let mut units = Vec::with_capacity(count as usize);
    for i in 0..count {
        let u = unsafe { (api.fpdf_text_get_unicode)(text_page, i) };
        if u == 0x00A0 {
            units.push(' ' as u16);
        } else if u != 0 && u <= 0xFFFF {
            units.push(u as u16);
        }
    }
    unsafe { (api.fpdf_text_close_page)(text_page) };
    Ok(String::from_utf16_lossy(&units))
}

pub fn search_document(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    query: &str,
) -> PdfResult<Vec<SearchMatch>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let q_utf16 = to_utf16_null(q);
    let page_count = doc.page_count();
    let mut results = Vec::new();

    for p_idx in 0..page_count {
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
        if text_page.is_null() {
            continue;
        }

        let sch = unsafe { (api.fpdf_text_find_start)(text_page, q_utf16.as_ptr(), 0, 0) };
        if !sch.is_null() {
            while unsafe { (api.fpdf_text_find_next)(sch) } != 0 {
                let start = unsafe { (api.fpdf_text_get_sch_result_index)(sch) };
                let count = unsafe { (api.fpdf_text_get_sch_count)(sch) };
                if start >= 0 && count > 0 {
                    let num_rects =
                        unsafe { (api.fpdf_text_count_rects)(text_page, start, count) }.max(0);
                    let mut rects = Vec::with_capacity(num_rects as usize);
                    for r in 0..num_rects {
                        let (mut l, mut t, mut ri, mut b) = (0.0, 0.0, 0.0, 0.0);
                        let ok = unsafe {
                            (api.fpdf_text_get_rect)(
                                text_page, r, &mut l, &mut t, &mut ri, &mut b,
                            )
                        };
                        if ok != 0 {
                            rects.push(geom.pdf_rect_to_norm_ui([
                                l as f32, b as f32, ri as f32, t as f32,
                            ]));
                        }
                    }

                    let total_chars = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0);
                    let snip_start = (start - 20).max(0);
                    let snip_end = (start + count + 30).min(total_chars);
                    let mut snip_u16 = Vec::new();
                    for ci in snip_start..snip_end {
                        let u = unsafe { (api.fpdf_text_get_unicode)(text_page, ci) };
                        if u != 0 && u <= 0xFFFF {
                            snip_u16.push(u as u16);
                        }
                    }
                    let snippet = String::from_utf16_lossy(&snip_u16)
                        .replace('\r', " ")
                        .replace('\n', " ");

                    if !rects.is_empty() {
                        results.push(SearchMatch {
                            page_index: p_idx,
                            snippet,
                            rects,
                        });
                    }
                }
            }
            unsafe { (api.fpdf_text_find_close)(sch) };
        }
        unsafe { (api.fpdf_text_close_page)(text_page) };
    }

    Ok(results)
}

pub fn extract_bookmarks(api: &PdfiumApi, doc: &OwnedDoc) -> Vec<BookmarkNode> {
    fn walk(
        api: &PdfiumApi,
        doc_handle: *mut c_void,
        first: FpdfBookmark,
        depth: usize,
    ) -> Vec<BookmarkNode> {
        if depth > 16 || first.is_null() {
            return Vec::new();
        }
        let mut nodes = Vec::new();
        let mut cur = first;
        while !cur.is_null() {
            let bytes_needed =
                unsafe { (api.fpdf_bookmark_get_title)(cur, std::ptr::null_mut(), 0) };
            let title = if bytes_needed >= 2 {
                let mut buf = vec![0u16; (bytes_needed as usize + 1) / 2];
                unsafe {
                    (api.fpdf_bookmark_get_title)(
                        cur,
                        buf.as_mut_ptr() as *mut c_void,
                        bytes_needed,
                    );
                }
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf16_lossy(&buf[..end])
            } else {
                String::new()
            };

            let dest = unsafe { (api.fpdf_bookmark_get_dest)(doc_handle, cur) };
            let page_index = if !dest.is_null() {
                let idx = unsafe { (api.fpdf_dest_get_dest_page_index)(doc_handle, dest) };
                if idx >= 0 {
                    Some(idx as usize)
                } else {
                    None
                }
            } else {
                None
            };

            let child = unsafe { (api.fpdf_bookmark_get_first_child)(doc_handle, cur) };
            let children = walk(api, doc_handle, child, depth + 1);
            nodes.push(BookmarkNode {
                title,
                page_index,
                children,
            });
            cur = unsafe { (api.fpdf_bookmark_get_next_sibling)(doc_handle, cur) };
        }
        nodes
    }

    let root = unsafe { (api.fpdf_bookmark_get_first_child)(doc.doc, std::ptr::null_mut()) };
    walk(api, doc.doc, root, 0)
}

pub fn get_page_text_map(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<PageTextMap> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    if text_page.is_null() {
        return Ok(PageTextMap {
            text: String::new(),
            rects: Vec::new(),
        });
    }
    let count = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0);
    let mut text = String::with_capacity(count as usize);
    let mut rects = Vec::with_capacity(count as usize);

    for i in 0..count {
        let mut u = unsafe { (api.fpdf_text_get_unicode)(text_page, i) };
        if u == 0x00A0 {
            u = b' ' as u32;
        }
        let ch = char::from_u32(u).unwrap_or(' ');
        if ch == '\0' {
            continue;
        }
        let mut r = FsRectF::default();
        let ok = unsafe { (api.fpdf_text_get_loose_char_box)(text_page, i, &mut r) };
        let norm = if ok != 0 {
            let min_x = r.left.min(r.right);
            let max_x = r.left.max(r.right);
            let min_y = r.bottom.min(r.top);
            let max_y = r.bottom.max(r.top);
            let nr = geom.pdf_rect_to_norm_ui([min_x, min_y, max_x, max_y]);
            [nr.x, nr.y, nr.w, nr.h]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        };
        text.push(ch);
        rects.push(norm);
    }

    unsafe { (api.fpdf_text_close_page)(text_page) };
    Ok(PageTextMap { text, rects })
}
