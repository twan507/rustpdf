use crate::pdfium_ffi::{
    to_utf16_null, FpdfPageObject, FsRectF, OwnedDoc, OwnedPage, PdfiumApi, FPDF_ANNOT,
    FPDF_BITMAP_BGRA, FPDF_FORCEHALFTONE, FPDF_LCD_TEXT, FpdfBookmark,
};
use crate::types::{BookmarkNode, PageTextMap, PdfError, PdfResult, SearchMatch};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder};
use std::ffi::{c_int, c_void};

// 54-byte BMP headers + 2 padding bytes = 56 bytes (8-byte aligned for PDFium SIMD)
const BMP_HEADER_LEN: usize = 56;
const FPDF_BITMAP_BGRX: c_int = 3;

/// Writes a 54-byte Windows top-down 32-bit BGRx BMP header (`BI_RGB`, negative `biHeight`,
/// `bfOffBits = 56` for 8-byte scanline alignment) directly matching PDFium's 4-byte pixel layout.
pub fn write_top_down_bgra_bmp_header(buf: &mut [u8], w: u32, h: u32) {
    debug_assert!(buf.len() >= BMP_HEADER_LEN);
    let img_size = w.saturating_mul(h).saturating_mul(4);
    let file_size = (BMP_HEADER_LEN as u32).saturating_add(img_size);
    buf[0..2].copy_from_slice(b"BM");
    buf[2..6].copy_from_slice(&file_size.to_le_bytes());
    buf[6..10].copy_from_slice(&0u32.to_le_bytes());
    buf[10..14].copy_from_slice(&(BMP_HEADER_LEN as u32).to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    buf[14..18].copy_from_slice(&40u32.to_le_bytes());
    buf[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    buf[22..26].copy_from_slice(&(-(h as i32)).to_le_bytes()); // top-down scanline order
    buf[26..28].copy_from_slice(&1u16.to_le_bytes()); // planes
    buf[28..30].copy_from_slice(&32u16.to_le_bytes()); // 32 bpp BGRx
    buf[30..34].copy_from_slice(&0u32.to_le_bytes()); // BI_RGB (uncompressed)
    buf[34..38].copy_from_slice(&img_size.to_le_bytes());
    buf[38..42].copy_from_slice(&0i32.to_le_bytes());
    buf[42..46].copy_from_slice(&0i32.to_le_bytes());
    buf[46..50].copy_from_slice(&0u32.to_le_bytes());
    buf[50..54].copy_from_slice(&0u32.to_le_bytes());
    buf[54..56].copy_from_slice(&[0u8, 0u8]);
}

fn compute_render_dims(disp_w: f32, disp_h: f32, scale: f32, max_dim: u32) -> (u32, u32) {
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

    (target_w, target_h)
}

fn render_loaded_page_bgra_into(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page: &OwnedPage,
    target_w: u32,
    target_h: u32,
    dst: &mut [u8],
    lcd_text: bool,
) -> PdfResult<()> {
    let stride = (target_w * 4) as usize;
    let flags = FPDF_ANNOT | FPDF_FORCEHALFTONE | if lcd_text { FPDF_LCD_TEXT } else { 0 };
    let fmt = if lcd_text { FPDF_BITMAP_BGRX } else { FPDF_BITMAP_BGRA };
    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            target_w as c_int,
            target_h as c_int,
            fmt,
            dst.as_mut_ptr() as *mut c_void,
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
            flags,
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
                flags,
            );
        }
        (api.fpdf_bitmap_destroy)(bmp);
    }
    Ok(())
}

pub fn render_page_bgra(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    scale: f32,
    max_dim: u32,
) -> PdfResult<(u32, u32, Vec<u8>)> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let (disp_w, disp_h) = page.geometry().display_size();
    let (target_w, target_h) = compute_render_dims(disp_w, disp_h, scale, max_dim);
    let mut bgra = vec![0u8; (target_w as usize) * (target_h as usize) * 4];
    render_loaded_page_bgra_into(api, doc, &page, target_w, target_h, &mut bgra, false)?;
    Ok((target_w, target_h, bgra))
}

/// Zero-copy interactive page render: allocates a single buffer with a 54-byte top-down 32-bit BMP
/// header and instructs PDFium to rasterize directly into `&mut buf[54..]` with `FPDF_LCD_TEXT`.
pub fn render_page_bmp(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    scale: f32,
    max_dim: u32,
) -> PdfResult<Vec<u8>> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let (disp_w, disp_h) = page.geometry().display_size();
    let (target_w, target_h) = compute_render_dims(disp_w, disp_h, scale, max_dim);
    let pixel_bytes = (target_w as usize) * (target_h as usize) * 4;
    let mut buf = vec![0u8; BMP_HEADER_LEN + pixel_bytes];
    write_top_down_bgra_bmp_header(&mut buf, target_w, target_h);
    render_loaded_page_bgra_into(api, doc, &page, target_w, target_h, &mut buf[BMP_HEADER_LEN..], true)?;
    Ok(buf)
}

struct RestoreActiveGuard<'a> {
    api: &'a PdfiumApi,
    objs: Vec<FpdfPageObject>,
}

impl<'a> Drop for RestoreActiveGuard<'a> {
    fn drop(&mut self) {
        if let Some(set_active) = self.api.fpdf_page_obj_set_is_active {
            for &obj in &self.objs {
                unsafe {
                    set_active(obj, 1);
                }
            }
        }
    }
}

/// Renders a page with specific object indices temporarily deactivated (without mutating the PDF)
/// so the WYSIWYG inline text editor sits on a clean background preserving underlying images/gradients.
pub fn render_page_masked_bmp(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    scale: f32,
    max_dim: u32,
    hidden_obj_indices: &[usize],
) -> PdfResult<Vec<u8>> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let mut guard = RestoreActiveGuard {
        api,
        objs: Vec::new(),
    };
    if let Some(set_active) = api.fpdf_page_obj_set_is_active {
        let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
        for &idx in hidden_obj_indices {
            if idx < count {
                let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
                if !obj.is_null() {
                    unsafe {
                        if set_active(obj, 0) != 0 {
                            guard.objs.push(obj);
                        }
                    }
                }
            }
        }
    }
    let (disp_w, disp_h) = page.geometry().display_size();
    let (target_w, target_h) = compute_render_dims(disp_w, disp_h, scale, max_dim);
    let pixel_bytes = (target_w as usize) * (target_h as usize) * 4;
    let mut buf = vec![0u8; BMP_HEADER_LEN + pixel_bytes];
    write_top_down_bgra_bmp_header(&mut buf, target_w, target_h);
    render_loaded_page_bgra_into(
        api,
        doc,
        &page,
        target_w,
        target_h,
        &mut buf[BMP_HEADER_LEN..],
        true,
    )?;
    drop(guard);
    Ok(buf)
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

pub fn render_page_tile_bmp(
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
    let mut buf = vec![0u8; BMP_HEADER_LEN + stride * th as usize];
    write_top_down_bgra_bmp_header(&mut buf, tw, th);
    let flags = FPDF_ANNOT | FPDF_LCD_TEXT | FPDF_FORCEHALFTONE;

    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            tw as c_int,
            th as c_int,
            FPDF_BITMAP_BGRX,
            buf[BMP_HEADER_LEN..].as_mut_ptr() as *mut c_void,
            stride as c_int,
        );
        if bmp.is_null() {
            return Err(PdfError::Other("FPDFBitmap_CreateEx (tile bmp) returned null".into()));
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
            flags,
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
                flags,
            );
        }
        (api.fpdf_bitmap_destroy)(bmp);
    }

    Ok(buf)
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
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let (disp_w, disp_h) = page.geometry().display_size();
    let scale = (max_width as f32 / disp_w.max(1.0)).clamp(0.05, 2.0);
    let (w, h) = compute_render_dims(disp_w, disp_h, scale, max_width * 2);
    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    render_loaded_page_bgra_into(api, doc, &page, w, h, &mut bgra, false)?;
    encode_bgra_to_jpeg(w, h, &bgra, 82)
}

pub fn render_thumbnail_bgra(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    max_width: u32,
) -> PdfResult<(u32, u32, Vec<u8>)> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let (disp_w, disp_h) = page.geometry().display_size();
    let scale = (max_width as f32 / disp_w.max(1.0)).clamp(0.05, 8.0);
    let (w, h) = compute_render_dims(disp_w, disp_h, scale, (max_width * 4).max(1200));
    let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
    render_loaded_page_bgra_into(api, doc, &page, w, h, &mut bgra, false)?;
    Ok((w, h, bgra))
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
    let (disp_w, disp_h) = page.geometry().display_size();
    let aspect = (disp_h / disp_w.max(1.0)).clamp(0.2, 5.0);
    let map = build_page_text_map(api, &page);
    Ok(crate::text_flow::reconstruct_flowing_text(&map, aspect))
}

pub fn search_document_range(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    query: &str,
    start_page: usize,
    end_page: usize,
    max_results: usize,
) -> PdfResult<Vec<SearchMatch>> {
    let q = query.trim();
    if q.is_empty() || max_results == 0 {
        return Ok(Vec::new());
    }
    let q_utf16 = to_utf16_null(q);
    let page_count = doc.page_count();
    let end = end_page.min(page_count);
    let mut results = Vec::new();

    for p_idx in start_page..end {
        if results.len() >= max_results {
            break;
        }
        let page = OwnedPage::load(api, doc.doc, p_idx)?;
        let geom = page.geometry();
        let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
        if text_page.is_null() {
            continue;
        }

        let total_chars = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0);
        let sch = unsafe { (api.fpdf_text_find_start)(text_page, q_utf16.as_ptr(), 0, 0) };
        if !sch.is_null() {
            while results.len() < max_results && unsafe { (api.fpdf_text_find_next)(sch) } != 0 {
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

                    let snip_start = (start - 20).max(0);
                    let snip_end = (start + count + 30).min(total_chars);
                    let mut snip_u16 = Vec::with_capacity((snip_end - snip_start).max(0) as usize);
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
                            from_ocr: false,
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

pub fn search_document(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    query: &str,
) -> PdfResult<Vec<SearchMatch>> {
    search_document_range(api, doc, query, 0, doc.page_count(), 5000)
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

fn char_norm_rect(
    api: &PdfiumApi,
    text_page: *mut c_void,
    geom: &crate::coords::PageGeometry,
    idx: c_int,
    is_ws: bool,
) -> [f32; 4] {
    let mut r = FsRectF::default();
    let ok = unsafe { (api.fpdf_text_get_loose_char_box)(text_page, idx, &mut r) };
    let mut norm = if ok != 0 {
        let min_x = r.left.min(r.right);
        let max_x = r.left.max(r.right);
        let min_y = r.bottom.min(r.top);
        let max_y = r.bottom.max(r.top);
        let nr = geom.pdf_rect_to_norm_ui([min_x, min_y, max_x, max_y]);
        [nr.x, nr.y, nr.w, nr.h]
    } else {
        [0.0, 0.0, 0.0, 0.0]
    };

    // Fall back to tight FPDFText_GetCharBox when loose box fails for visible glyphs
    if (norm[2] <= 0.0001 || norm[3] <= 0.0001) && !is_ws {
        if let Some(get_char_box) = api.fpdf_text_get_char_box {
            let (mut l, mut ri, mut b, mut t) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let ok2 = unsafe { get_char_box(text_page, idx, &mut l, &mut ri, &mut b, &mut t) };
            if ok2 != 0 {
                let min_x = (l as f32).min(ri as f32);
                let max_x = (l as f32).max(ri as f32);
                let min_y = (b as f32).min(t as f32);
                let max_y = (b as f32).max(t as f32);
                let nr = geom.pdf_rect_to_norm_ui([min_x, min_y, max_x, max_y]);
                if nr.w > 0.0001 && nr.h > 0.0001 {
                    norm = [nr.x, nr.y, nr.w, nr.h];
                }
            }
        }
    }
    norm
}

fn union_norm_rects(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let a_ok = a[2] > 0.0001 && a[3] > 0.0001;
    let b_ok = b[2] > 0.0001 && b[3] > 0.0001;
    match (a_ok, b_ok) {
        (true, true) => {
            let x0 = a[0].min(b[0]);
            let y0 = a[1].min(b[1]);
            let x1 = (a[0] + a[2]).max(b[0] + b[2]);
            let y1 = (a[1] + a[3]).max(b[1] + b[3]);
            [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
        }
        (true, false) => a,
        (false, true) => b,
        (false, false) => [0.0, 0.0, 0.0, 0.0],
    }
}

fn build_page_text_map(api: &PdfiumApi, page: &OwnedPage) -> PageTextMap {
    let geom = page.geometry();
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    if text_page.is_null() {
        return PageTextMap {
            text: String::new(),
            rects: Vec::new(),
        };
    }
    let count = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0);
    let mut text = String::with_capacity(count as usize);
    let mut rects = Vec::with_capacity(count as usize);

    let mut i = 0;
    while i < count {
        let mut u = unsafe { (api.fpdf_text_get_unicode)(text_page, i) };

        // Pair UTF-16 surrogates (e.g. mathematical italic 𝑥 U+1D465, emoji) into one Unicode scalar.
        if (0xD800..=0xDBFF).contains(&u) {
            if i + 1 < count {
                let u2 = unsafe { (api.fpdf_text_get_unicode)(text_page, i + 1) };
                if (0xDC00..=0xDFFF).contains(&u2) {
                    let cp = 0x10000 + ((u - 0xD800) << 10) + (u2 - 0xDC00);
                    let ch = char::from_u32(cp).unwrap_or(' ');
                    let r1 = char_norm_rect(api, text_page, &geom, i, false);
                    let r2 = char_norm_rect(api, text_page, &geom, i + 1, false);
                    text.push(ch);
                    rects.push(union_norm_rects(r1, r2));
                    i += 2;
                    continue;
                }
            }
            i += 1;
            continue;
        }
        if (0xDC00..=0xDFFF).contains(&u) {
            i += 1;
            continue;
        }

        // Normalize non-breaking / typographic spaces to regular space
        if matches!(u, 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000) {
            u = b' ' as u32;
        } else if u == 0xFFFE || u == 0x0002 {
            // PDFium's generated soft-hyphen marker -> standard U+00AD soft hyphen
            u = 0x00AD;
        }
        // Skip NUL and invisible zero-width / BOM markers
        if matches!(u, 0 | 0xFEFF | 0x200B | 0x200C | 0x200D | 0x2060) {
            i += 1;
            continue;
        }
        let ch = char::from_u32(u).unwrap_or(' ');
        if ch == '\0' {
            i += 1;
            continue;
        }

        let is_ws = matches!(ch, '\r' | '\n' | '\t' | ' ');
        let norm = char_norm_rect(api, text_page, &geom, i, is_ws);
        text.push(ch);
        rects.push(norm);
        i += 1;
    }

    unsafe { (api.fpdf_text_close_page)(text_page) };
    PageTextMap { text, rects }
}

pub fn get_page_text_map(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<PageTextMap> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    Ok(build_page_text_map(api, &page))
}
