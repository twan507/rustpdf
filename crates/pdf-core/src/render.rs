use crate::pdfium_ffi::{
    to_utf16_null, FpdfPageObject, FsRectF, OwnedDoc, OwnedPage, PdfiumApi, FPDF_ANNOT,
    FPDF_BITMAP_BGRA, FPDF_FORCEHALFTONE, FPDF_LCD_TEXT, FPDF_PAGEOBJ_TEXT, FpdfBookmark,
};
use crate::types::{BookmarkNode, NormRect, PageTextMap, PdfError, PdfResult, SearchMatch};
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

fn hide_top_level_text_objects<'a>(
    api: &'a PdfiumApi,
    page: &OwnedPage,
) -> RestoreActiveGuard<'a> {
    let mut guard = RestoreActiveGuard {
        api,
        objs: Vec::new(),
    };
    if let Some(set_active) = api.fpdf_page_obj_set_is_active {
        let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
        for i in 0..count {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
            if !obj.is_null() && unsafe { (api.fpdf_page_obj_get_type)(obj) } == FPDF_PAGEOBJ_TEXT {
                unsafe {
                    if set_active(obj, 0) != 0 {
                        guard.objs.push(obj);
                    }
                }
            }
        }
    }
    guard
}

/// Renders a page to BGRA while temporarily deactivating top-level PDF text objects (restored
/// before the page closes) so image-text OCR never reads native PDF text.
pub(crate) fn render_page_bgra_without_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    scale: f32,
    max_dim: u32,
) -> PdfResult<(u32, u32, Vec<u8>)> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let _guard = hide_top_level_text_objects(api, &page);
    let (disp_w, disp_h) = page.geometry().display_size();
    let (target_w, target_h) = compute_render_dims(disp_w, disp_h, scale, max_dim);
    let mut bgra = vec![0u8; (target_w as usize) * (target_h as usize) * 4];
    render_loaded_page_bgra_into(api, doc, &page, target_w, target_h, &mut bgra, false)?;
    Ok((target_w, target_h, bgra))
}

/// Renders a normalized sub-region of a page to BGRA at `target_dpi` (bounded by `max_dim` and
/// 6 MP) while temporarily deactivating top-level native text objects. Returns the exact rendered
/// normalized rectangle `(tile_norm, tw, th, bgra)` for lossless OCR coordinate mapping.
pub(crate) fn render_page_region_bgra_without_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    region: NormRect,
    target_dpi: f32,
    max_dim: u32,
) -> PdfResult<(NormRect, u32, u32, Vec<u8>)> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;
    let (disp_w, disp_h) = page.geometry().display_size();
    let scale = (target_dpi / 72.0).max(0.5);

    let mut svw = (disp_w * scale).round().max(1.0) as u32;
    let mut svh = (disp_h * scale).round().max(1.0) as u32;

    let rx0 = region.x.clamp(0.0, 1.0);
    let ry0 = region.y.clamp(0.0, 1.0);
    let rx1 = (region.x + region.w).clamp(rx0, 1.0);
    let ry1 = (region.y + region.h).clamp(ry0, 1.0);

    let mut sx = ((rx0 * svw as f32).floor().max(0.0) as u32).min(svw - 1);
    let mut sy = ((ry0 * svh as f32).floor().max(0.0) as u32).min(svh - 1);
    let ex = ((rx1 * svw as f32).ceil().max(1.0) as u32).min(svw);
    let ey = ((ry1 * svh as f32).ceil().max(1.0) as u32).min(svh);
    let mut tw = ex.saturating_sub(sx).max(1).min(svw - sx);
    let mut th = ey.saturating_sub(sy).max(1).min(svh - sy);

    let capped_max = max_dim.max(64);
    if tw > capped_max || th > capped_max {
        let ratio = (capped_max as f64 / tw as f64).min(capped_max as f64 / th as f64);
        svw = ((svw as f64) * ratio).round().max(1.0) as u32;
        svh = ((svh as f64) * ratio).round().max(1.0) as u32;
        sx = (((sx as f64) * ratio).floor().max(0.0) as u32).min(svw - 1);
        sy = (((sy as f64) * ratio).floor().max(0.0) as u32).min(svh - 1);
        tw = (((tw as f64) * ratio).floor().max(1.0) as u32).min(svw - sx);
        th = (((th as f64) * ratio).floor().max(1.0) as u32).min(svh - sy);
    }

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

    let _guard = hide_top_level_text_objects(api, &page);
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
            return Err(PdfError::Other(
                "FPDFBitmap_CreateEx (region) returned null".into(),
            ));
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

    let actual_norm = NormRect {
        x: sx as f32 / svw as f32,
        y: sy as f32 / svh as f32,
        w: tw as f32 / svw as f32,
        h: th as f32 / svh as f32,
    };
    Ok((actual_norm, tw, th, bgra))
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

fn bgra_to_rgb(bgra: &[u8]) -> Vec<u8> {
    let mut rgb = vec![0u8; bgra.len() / 4 * 3];
    for (dst, src) in rgb.chunks_exact_mut(3).zip(bgra.chunks_exact(4)) {
        dst[0] = src[2];
        dst[1] = src[1];
        dst[2] = src[0];
    }
    rgb
}

/// Packs a page bitmap from the `*_bmp` renderers losslessly for the trip to the window. Handing
/// over raw pixels takes far longer than drawing them (about 30 MB for one A4 page on a HiDPI screen).
pub fn pack_page_bitmap(bmp: &[u8]) -> PdfResult<Vec<u8>> {
    let side = |at: usize| {
        bmp.get(at..at + 4)
            .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]).unsigned_abs())
            .ok_or_else(|| PdfError::Other("page bitmap is too short".into()))
    };
    let (w, h) = (side(18)?, side(22)?);
    encode_bgra_to_rgb_png(w, h, &bmp[BMP_HEADER_LEN..])
}

pub fn encode_bgra_to_rgb_png(w: u32, h: u32, bgra: &[u8]) -> PdfResult<Vec<u8>> {
    let rgb = bgra_to_rgb(bgra);
    let mut out = Vec::with_capacity((w * h) as usize);
    let enc = PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Up);
    enc.write_image(&rgb, w, h, ColorType::Rgb8.into())?;
    Ok(out)
}

pub fn encode_bgra_to_jpeg(w: u32, h: u32, bgra: &[u8], quality: u8) -> PdfResult<Vec<u8>> {
    let rgb = bgra_to_rgb(bgra);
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
        geom.pdf_rect_to_norm_ui_unclamped([r.left, r.bottom, r.right, r.top])
            .map(|nr| [nr.x, nr.y, nr.w, nr.h])
            .unwrap_or([0.0, 0.0, 0.0, 0.0])
    } else {
        [0.0, 0.0, 0.0, 0.0]
    };

    // Fall back to tight FPDFText_GetCharBox when loose box is missing or degenerate for visible glyphs
    if (norm[2] <= 1e-6 || norm[3] <= 1e-6) && !is_ws {
        if let Some(get_char_box) = api.fpdf_text_get_char_box {
            let (mut l, mut ri, mut b, mut t) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let ok2 = unsafe { get_char_box(text_page, idx, &mut l, &mut ri, &mut b, &mut t) };
            if ok2 != 0 {
                if let Some(nr) =
                    geom.pdf_rect_to_norm_ui_unclamped([l as f32, b as f32, ri as f32, t as f32])
                {
                    if nr.w > 1e-6 && nr.h > 1e-6 {
                        norm = [nr.x, nr.y, nr.w, nr.h];
                    }
                }
            }
        }
    }
    norm
}

/// Visual clockwise orientation of a character in degrees `[0, 360)` combining PDFium's
/// `FPDFText_GetCharAngle` (clockwise radians in unrotated PDF user space) with `/Rotate`.
/// Returns `-1.0` when PDFium cannot report a valid angle (e.g. generated whitespace).
fn char_visual_angle_deg(
    api: &PdfiumApi,
    text_page: *mut c_void,
    geom: &crate::coords::PageGeometry,
    idx: c_int,
) -> f32 {
    let rad = unsafe { (api.fpdf_text_get_char_angle)(text_page, idx) };
    if !rad.is_finite() || rad < 0.0 {
        return -1.0;
    }
    let rot_deg = (geom.rotation.rem_euclid(4) as f32) * 90.0;
    (rad.to_degrees() + rot_deg).rem_euclid(360.0)
}

fn union_norm_rects(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let a_ok = a[2] > 1e-6 && a[3] > 1e-6;
    let b_ok = b[2] > 1e-6 && b[3] > 1e-6;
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
    let (disp_w, disp_h) = geom.display_size();
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    if text_page.is_null() {
        let has_unrecognized_images =
            crate::ocr::page_has_unrecognized_images(api, page, &geom, std::ptr::null_mut(), "", &[]);
        return PageTextMap {
            text: String::new(),
            rects: Vec::new(),
            angles: Vec::new(),
            page_width_pt: Some(disp_w),
            page_height_pt: Some(disp_h),
            has_unrecognized_images,
        };
    }
    let count = unsafe { (api.fpdf_text_count_chars)(text_page) }.max(0);
    let mut text = String::with_capacity(count as usize);
    let mut rects = Vec::with_capacity(count as usize);
    let mut angles = Vec::with_capacity(count as usize);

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
                    let a1 = char_visual_angle_deg(api, text_page, &geom, i);
                    let ang = if a1 >= 0.0 {
                        a1
                    } else {
                        char_visual_angle_deg(api, text_page, &geom, i + 1)
                    };
                    text.push(ch);
                    rects.push(union_norm_rects(r1, r2));
                    angles.push(ang);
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
        let is_nl_or_tab = matches!(ch, '\r' | '\n' | '\t');
        let norm = char_norm_rect(api, text_page, &geom, i, is_ws);
        let ang = if is_nl_or_tab || (is_ws && (norm[2] <= 1e-6 || norm[3] <= 1e-6)) {
            -1.0
        } else {
            char_visual_angle_deg(api, text_page, &geom, i)
        };
        text.push(ch);
        rects.push(norm);
        angles.push(ang);
        i += 1;
    }

    let has_unrecognized_images =
        crate::ocr::page_has_unrecognized_images(api, page, &geom, text_page, &text, &rects);
    unsafe { (api.fpdf_text_close_page)(text_page) };
    propagate_missing_angles(&text, &rects, &mut angles);
    PageTextMap {
        text,
        rects,
        angles,
        page_width_pt: Some(disp_w),
        page_height_pt: Some(disp_h),
        has_unrecognized_images,
    }
}

/// Fill missing character angles (`< 0.0`, e.g. spaces or symbols without a reported PDFium angle)
/// from immediately preceding / following characters within the same line (not crossing CR/LF)
/// in strictly linear O(N) time (one forward sweep + one backward sweep).
fn propagate_missing_angles(text: &str, rects: &[[f32; 4]], angles: &mut [f32]) {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len().min(rects.len()).min(angles.len());
    if n == 0 {
        return;
    }
    let dir_bucket = |deg: f32| -> u8 {
        let d = deg.rem_euclid(360.0);
        if (45.0..135.0).contains(&d) {
            1
        } else if (225.0..315.0).contains(&d) {
            2
        } else {
            0
        }
    };
    let is_nl = |c: char| matches!(c, '\r' | '\n' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}');

    // Forward pass: nearest preceding valid angle on the same line
    let mut prev_valid = vec![usize::MAX; n];
    let mut last = usize::MAX;
    for i in 0..n {
        if is_nl(chars[i]) {
            last = usize::MAX;
        } else if angles[i] >= 0.0 {
            last = i;
        } else {
            prev_valid[i] = last;
        }
    }

    // Backward pass: nearest following valid angle on the same line + immediate resolution
    let orig = angles.to_vec();
    let mut next = usize::MAX;
    for i in (0..n).rev() {
        if is_nl(chars[i]) {
            next = usize::MAX;
            continue;
        }
        if orig[i] >= 0.0 {
            next = i;
            continue;
        }
        let pi = prev_valid[i];
        let ni = next;
        angles[i] = match (pi != usize::MAX, ni != usize::MAX) {
            (true, true) => {
                if dir_bucket(orig[pi]) == dir_bucket(orig[ni]) {
                    orig[pi]
                } else {
                    let r = rects[i];
                    if r[2] > 1e-6 && r[3] > 1e-6 {
                        let cx = r[0] + r[2] * 0.5;
                        let cy = r[1] + r[3] * 0.5;
                        let rp = rects[pi];
                        let rn = rects[ni];
                        let dp = ((rp[0] + rp[2] * 0.5) - cx).hypot((rp[1] + rp[3] * 0.5) - cy);
                        let dn = ((rn[0] + rn[2] * 0.5) - cx).hypot((rn[1] + rn[3] * 0.5) - cy);
                        if dp <= dn { orig[pi] } else { orig[ni] }
                    } else {
                        orig[pi]
                    }
                }
            }
            (true, false) => orig[pi],
            (false, true) => orig[ni],
            (false, false) => -1.0,
        };
    }
}

pub fn get_page_text_map(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<PageTextMap> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    Ok(build_page_text_map(api, &page))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{dictionary, Dictionary, Document, Object, Stream};

    fn make_text_pdf(w: f32, h: f32, rotate: i64, ops: &str) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let font = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let content = doc.add_object(Stream::new(Dictionary::new(), ops.as_bytes().to_vec()));
        let tree = doc.new_object_id();
        let mut page_dict = dictionary! {
            "Type" => "Page",
            "Parent" => tree,
            "MediaBox" => vec![0.into(), 0.into(), w.into(), h.into()],
            "Contents" => content,
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font },
            },
        };
        if rotate != 0 {
            page_dict.set("Rotate", rotate);
        }
        let page_id = doc.add_object(page_dict);
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![Object::Reference(page_id)],
                "Count" => 1,
            }),
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", root);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn extracts_vertical_single_char_columns_and_rotated_lines_including_rotate_90() {
        // 1. Unrotated page: columns 1..9 and A B C at 1.15x and 1.20x leading, top-down & bottom-up
        let font_size = 12.0f32;
        for &(leading_mul, bottom_up) in &[
            (1.15f32, false),
            (1.20f32, false),
            (1.15f32, true),
            (1.20f32, true),
        ] {
            let step = font_size * leading_mul;
            let mut ops = String::new();
            let digits = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];
            let letters = ["A", "B", "C"];
            if bottom_up {
                for (i, d) in digits.iter().enumerate().rev() {
                    let y = 760.0 - i as f32 * step;
                    ops.push_str(&format!("BT /F1 {font_size} Tf 1 0 0 1 72 {y:.2} Tm ({d}) Tj ET\n"));
                }
                for (i, c) in letters.iter().enumerate().rev() {
                    let y = 500.0 - i as f32 * step;
                    ops.push_str(&format!("BT /F1 {font_size} Tf 1 0 0 1 72 {y:.2} Tm ({c}) Tj ET\n"));
                }
            } else {
                for (i, d) in digits.iter().enumerate() {
                    let y = 760.0 - i as f32 * step;
                    ops.push_str(&format!("BT /F1 {font_size} Tf 1 0 0 1 72 {y:.2} Tm ({d}) Tj ET\n"));
                }
                for (i, c) in letters.iter().enumerate() {
                    let y = 500.0 - i as f32 * step;
                    ops.push_str(&format!("BT /F1 {font_size} Tf 1 0 0 1 72 {y:.2} Tm ({c}) Tj ET\n"));
                }
            }
            let pdf = make_text_pdf(595.28, 841.89, 0, &ops);
            let (tm, extracted) = crate::pdfium_ffi::with_pdfium(|api| {
                let doc = OwnedDoc::from_bytes(api, pdf, None)?;
                let tm = get_page_text_map(api, &doc, 0)?;
                let extracted = extract_page_text(api, &doc, 0)?;
                Ok((tm, extracted))
            })
            .unwrap();
            assert_eq!(tm.angles.len(), tm.rects.len());
            let lines: Vec<&str> = extracted.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
            let expected: Vec<&str> = if bottom_up {
                vec!["9", "8", "7", "6", "5", "4", "3", "2", "1", "C", "B", "A"]
            } else {
                vec!["1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C"]
            };
            assert_eq!(
                lines, expected,
                "unrotated column failed (leading={leading_mul}, bottom_up={bottom_up}): got {extracted:?}"
            );
        }

        // 2. Unrotated page: 90° CCW and 270° CCW rotated lines stay continuous
        let ops_rot = concat!(
            "BT /F1 12 Tf 0 1 -1 0 120 200 Tm (Rotated ninety continuous line) Tj ET\n",
            "BT /F1 12 Tf 0 -1 1 0 480 650 Tm (Rotated two-seventy continuous line) Tj ET\n",
        );
        let pdf_rot = make_text_pdf(595.28, 841.89, 0, ops_rot);
        let (tm_rot, extracted_rot) = crate::pdfium_ffi::with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, pdf_rot, None)?;
            let tm = get_page_text_map(api, &doc, 0)?;
            let extracted = extract_page_text(api, &doc, 0)?;
            Ok((tm, extracted))
        })
        .unwrap();
        let lines_rot: Vec<&str> = extracted_rot.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
        assert!(lines_rot.contains(&"Rotated ninety continuous line"), "90° line broken: {extracted_rot:?}");
        assert!(lines_rot.contains(&"Rotated two-seventy continuous line"), "270° line broken: {extracted_rot:?}");
        assert!(tm_rot.angles.iter().any(|&a| (a - 270.0).abs() < 1.0));
        assert!(tm_rot.angles.iter().any(|&a| (a - 90.0).abs() < 1.0));

        // 3. Page with /Rotate 90: upright columns (1..9 and A B C at 1.15x/1.20x, both orders)
        //    stay separate lines, while visually vertical lines stay continuous.
        for &(leading_mul, bottom_up) in &[(1.15f32, false), (1.20f32, true)] {
            let step = 12.0 * leading_mul;
            let mut ops_r90 = String::new();
            let digits = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];
            let letters = ["A", "B", "C"];
            if bottom_up {
                for (i, d) in digits.iter().enumerate().rev() {
                    let x = 72.0 + i as f32 * step;
                    ops_r90.push_str(&format!("BT /F1 12 Tf 0 1 -1 0 {x:.2} 100 Tm ({d}) Tj ET\n"));
                }
                for (i, c) in letters.iter().enumerate().rev() {
                    let x = 240.0 + i as f32 * step;
                    ops_r90.push_str(&format!("BT /F1 12 Tf 0 1 -1 0 {x:.2} 100 Tm ({c}) Tj ET\n"));
                }
            } else {
                for (i, d) in digits.iter().enumerate() {
                    let x = 72.0 + i as f32 * step;
                    ops_r90.push_str(&format!("BT /F1 12 Tf 0 1 -1 0 {x:.2} 100 Tm ({d}) Tj ET\n"));
                }
                for (i, c) in letters.iter().enumerate() {
                    let x = 240.0 + i as f32 * step;
                    ops_r90.push_str(&format!("BT /F1 12 Tf 0 1 -1 0 {x:.2} 100 Tm ({c}) Tj ET\n"));
                }
            }
            ops_r90.push_str("BT /F1 12 Tf 1 0 0 1 120 500 Tm (Vertical down on rotate90) Tj ET\n");
            ops_r90.push_str("BT /F1 12 Tf -1 0 0 -1 400 700 Tm (Vertical up on rotate90) Tj ET\n");
            let pdf_r90 = make_text_pdf(595.28, 841.89, 90, &ops_r90);
            let extracted_r90 = crate::pdfium_ffi::with_pdfium(|api| {
                let doc = OwnedDoc::from_bytes(api, pdf_r90, None)?;
                extract_page_text(api, &doc, 0)
            })
            .unwrap();
            let lines_r90: Vec<&str> = extracted_r90.lines().map(str::trim).filter(|s| !s.is_empty()).collect();
            for tok in digits.iter().chain(letters.iter()) {
                assert!(
                    lines_r90.contains(tok),
                    "/Rotate 90 token {tok} merged (leading={leading_mul}, bottom_up={bottom_up}): {extracted_r90:?}"
                );
            }
            assert!(
                lines_r90.contains(&"Vertical down on rotate90"),
                "/Rotate 90 vertical-down line shattered: {extracted_r90:?}"
            );
            assert!(
                lines_r90.contains(&"Vertical up on rotate90"),
                "/Rotate 90 vertical-up line shattered: {extracted_r90:?}"
            );
        }
    }

    #[test]
    fn union_norm_rects_ignores_degenerate_unclamped_box() {
        let geom = crate::coords::PageGeometry {
            media_box: [0.0, 0.0, 595.28, 841.89],
            crop_box: [0.0, 0.0, 595.28, 841.89],
            rotation: 0,
        };
        let high = geom
            .pdf_rect_to_norm_ui_unclamped([100.0, 700.0, 110.0, 712.0])
            .map(|nr| [nr.x, nr.y, nr.w, nr.h])
            .unwrap();
        let low_degenerate = geom
            .pdf_rect_to_norm_ui_unclamped([0.0, 0.0, 0.0, 0.0])
            .map(|nr| [nr.x, nr.y, nr.w, nr.h])
            .unwrap_or([0.0, 0.0, 0.0, 0.0]);
        assert_eq!(low_degenerate, [0.0, 0.0, 0.0, 0.0]);
        let merged = union_norm_rects(high, low_degenerate);
        assert_eq!(merged, high, "degenerate low surrogate must not stretch merged box to bottom of page");
        assert!(merged[1] + merged[3] < 0.25, "merged rect stretched downward: {merged:?}");
    }

    #[test]
    fn rotated_spaces_inherit_line_angle_and_cad_6000pt_preserves_tiny_period() {
        // 1. A.5: Real spaces in 90° CCW / 270° CCW rotated lines must inherit their line's visual angle
        let ops_rot = concat!(
            "BT /F1 12 Tf 0 1 -1 0 120 200 Tm (word1 word2) Tj ET\n",
            "BT /F1 12 Tf 0 -1 1 0 320 650 Tm (alpha beta) Tj ET\n",
        );
        let pdf_rot = make_text_pdf(595.28, 841.89, 0, ops_rot);
        let tm_rot = crate::pdfium_ffi::with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, pdf_rot, None)?;
            get_page_text_map(api, &doc, 0)
        })
        .unwrap();
        let chars: Vec<char> = tm_rot.text.chars().collect();
        let space_indices: Vec<usize> = chars
            .iter()
            .enumerate()
            .filter_map(|(i, &c)| if c == ' ' { Some(i) } else { None })
            .collect();
        assert!(
            space_indices.len() >= 2,
            "expected at least 2 spaces in rotated PDF text map, got {:?} (text={:?})",
            space_indices,
            tm_rot.text
        );
        for &si in &space_indices {
            let ang = tm_rot.angles[si];
            assert!(
                (ang - 270.0).abs() < 1.0 || (ang - 90.0).abs() < 1.0,
                "space at idx {si} in rotated line must carry 90°/270° visual angle, got {ang} (text={:?})",
                tm_rot.text
            );
        }

        // 2. B.5: 6000x4000 pt CAD sheet with 2 pt text "(1.2 mm)" must NOT drop '.'
        let ops_cad = "BT /F1 2 Tf 1 0 0 1 100 100 Tm (1.2 mm) Tj ET\n";
        let pdf_cad = make_text_pdf(6000.0, 4000.0, 0, ops_cad);
        let (tm_cad, extracted_cad) = crate::pdfium_ffi::with_pdfium(|api| {
            let doc = OwnedDoc::from_bytes(api, pdf_cad, None)?;
            let tm = get_page_text_map(api, &doc, 0)?;
            let txt = extract_page_text(api, &doc, 0)?;
            Ok((tm, txt))
        })
        .unwrap();
        assert_eq!(
            extracted_cad.trim(),
            "1.2 mm",
            "6000pt CAD 2pt period was dropped (rects={:?})",
            tm_cad.rects
        );
    }

    #[test]
    fn propagate_missing_angles_handles_50000_spaces_in_linear_time() {
        let n = 50_000usize;
        let mut text = String::with_capacity(n + 2);
        text.push('A');
        for _ in 0..n {
            text.push(' ');
        }
        text.push('B');
        let mut rects = vec![[0.0f32; 4]; n + 2];
        rects[0] = [0.10, 0.20, 0.012, 0.015];
        rects[n + 1] = [0.20, 0.20, 0.012, 0.015];
        let mut angles = vec![-1.0f32; n + 2];
        angles[0] = 270.0;
        angles[n + 1] = 270.0;

        let t0 = std::time::Instant::now();
        propagate_missing_angles(&text, &rects, &mut angles);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(angles[1], 270.0);
        assert_eq!(angles[n], 270.0);
        assert!(ms < 1000.0, "propagate_missing_angles took {ms:.1} ms on 50k spaces (O(N^2) regression?)");
    }
}
