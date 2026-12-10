use crate::pdfium_ffi::{
    FpdfFileAccess, FpdfPage, OwnedDoc, OwnedPage, PdfiumApi, FPDF_PAGEOBJ_IMAGE,
};
use crate::render::encode_bgra_to_jpeg;
use crate::types::{CompressPreset, PdfError, PdfResult};
use image::{imageops::FilterType, ImageBuffer, Rgb};
use lopdf::{Document, SaveOptions};
use std::ffi::{c_int, c_ulong, c_void};

struct MemAccess<'a> {
    data: &'a [u8],
}

unsafe extern "C" fn mem_get_block(
    param: *mut c_void,
    position: c_ulong,
    p_buf: *mut u8,
    size: c_ulong,
) -> c_int {
    if param.is_null() || p_buf.is_null() {
        return 0;
    }
    let ma = &*(param as *const MemAccess<'_>);
    let pos = position as usize;
    let sz = size as usize;
    if pos.saturating_add(sz) > ma.data.len() {
        return 0;
    }
    std::ptr::copy_nonoverlapping(ma.data.as_ptr().add(pos), p_buf, sz);
    1
}

fn preset_params(preset: CompressPreset) -> (f32, u8) {
    match preset {
        CompressPreset::High => (220.0, 84),
        CompressPreset::Balanced => (150.0, 74),
        CompressPreset::Strong => (100.0, 58),
    }
}

pub fn downsample_images_in_doc(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    preset: CompressPreset,
) -> PdfResult<()> {
    let (target_dpi, jpeg_q) = preset_params(preset);
    let total = doc.page_count();

    for p_idx in 0..total {
        let mut page = OwnedPage::load(api, doc.doc, p_idx)?;
        let obj_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
        let mut modified = false;

        for oi in 0..obj_count {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, oi as c_int) };
            if obj.is_null() {
                continue;
            }
            if unsafe { (api.fpdf_page_obj_get_type)(obj) } != FPDF_PAGEOBJ_IMAGE {
                continue;
            }

            let mut px_w = 0u32;
            let mut px_h = 0u32;
            if unsafe { (api.fpdf_image_obj_get_image_pixel_size)(obj, &mut px_w, &mut px_h) } == 0
                || px_w < 64
                || px_h < 64
            {
                continue;
            }

            let mut l = 0.0f32;
            let mut b = 0.0f32;
            let mut r = 0.0f32;
            let mut t = 0.0f32;
            if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } == 0
            {
                continue;
            }
            let disp_w_in = ((r - l).abs() / 72.0).max(0.05);
            let disp_h_in = ((t - b).abs() / 72.0).max(0.05);
            let eff_dpi = (px_w as f32 / disp_w_in).max(px_h as f32 / disp_h_in);
            if eff_dpi <= target_dpi * 1.15 {
                continue;
            }

            let bmp = unsafe { (api.fpdf_image_obj_get_bitmap)(obj) };
            if bmp.is_null() {
                continue;
            }
            let fmt = unsafe { (api.fpdf_bitmap_get_format)(bmp) };
            let bw = unsafe { (api.fpdf_bitmap_get_width)(bmp) } as u32;
            let bh = unsafe { (api.fpdf_bitmap_get_height)(bmp) } as u32;
            let stride = unsafe { (api.fpdf_bitmap_get_stride)(bmp) } as usize;
            let buf_ptr = unsafe { (api.fpdf_bitmap_get_buffer)(bmp) } as *const u8;

            if buf_ptr.is_null() || bw == 0 || bh == 0 || (fmt != 2 && fmt != 3 && fmt != 4) {
                unsafe { (api.fpdf_bitmap_destroy)(bmp) };
                continue;
            }

            let bpp = if fmt == 3 { 3usize } else { 4usize };
            let mut has_alpha = false;
            let mut rgb = Vec::with_capacity((bw * bh * 3) as usize);

            unsafe {
                for y in 0..bh as usize {
                    let row = std::slice::from_raw_parts(buf_ptr.add(y * stride), bw as usize * bpp);
                    for px in row.chunks_exact(bpp) {
                        if fmt == 4 && px[3] < 250 {
                            has_alpha = true;
                            break;
                        }
                        rgb.push(px[2]);
                        rgb.push(px[1]);
                        rgb.push(px[0]);
                    }
                    if has_alpha {
                        break;
                    }
                }
                (api.fpdf_bitmap_destroy)(bmp);
            }

            if has_alpha {
                continue;
            }

            let scale = (target_dpi / eff_dpi).clamp(0.15, 0.95);
            let nw = ((bw as f32) * scale).round().max(32.0) as u32;
            let nh = ((bh as f32) * scale).round().max(32.0) as u32;

            let Some(img_buf) = ImageBuffer::<Rgb<u8>, Vec<u8>>::from_raw(bw, bh, rgb) else {
                continue;
            };
            let resized = image::imageops::resize(&img_buf, nw, nh, FilterType::Triangle);
            let mut bgra_tmp = Vec::with_capacity((nw * nh * 4) as usize);
            for p in resized.pixels() {
                bgra_tmp.push(p.0[2]);
                bgra_tmp.push(p.0[1]);
                bgra_tmp.push(p.0[0]);
                bgra_tmp.push(255);
            }
            let Ok(jpg_bytes) = encode_bgra_to_jpeg(nw, nh, &bgra_tmp, jpeg_q) else {
                continue;
            };

            let mut mat = crate::pdfium_ffi::FsMatrix {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                e: 0.0,
                f: 0.0,
            };
            let has_mat = unsafe { (api.fpdf_page_obj_get_matrix)(obj, &mut mat) } != 0;

            let mut ma = MemAccess { data: &jpg_bytes };
            let mut fa = FpdfFileAccess {
                file_len: jpg_bytes.len() as c_ulong,
                get_block: mem_get_block,
                param: (&mut ma as *mut MemAccess<'_>) as *mut c_void,
            };
            let mut page_ptr: FpdfPage = page.page;
            let ok = unsafe {
                (api.fpdf_image_obj_load_jpeg_file_inline)(&mut page_ptr, 1, obj, &mut fa)
            };
            if ok != 0 {
                if has_mat {
                    unsafe { (api.fpdf_page_obj_set_matrix)(obj, &mat) };
                }
                modified = true;
            }
        }

        if modified {
            unsafe { (api.fpdf_page_generate_content)(page.page) };
        }
        let _ = &mut page;
    }

    Ok(())
}

pub fn lopdf_structural_compress(clean_pdf_bytes: &[u8]) -> PdfResult<Vec<u8>> {
    let mut doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;
    doc.prune_objects();
    doc.delete_zero_length_streams();
    let _ = doc.compress();
    let opts = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .max_objects_per_stream(200)
        .compression_level(9)
        .build();
    let mut out = Vec::with_capacity(clean_pdf_bytes.len());
    doc.save_with_options(&mut out, opts)
        .map_err(|e| PdfError::Other(format!("lopdf save_with_options failed: {e}")))?;
    Ok(out)
}
