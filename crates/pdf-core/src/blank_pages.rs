//! Blank and nearly-blank page detection.
//!
//! Safety-first classification: pages with real content are never classified as `blank`.
//! Ambiguous pages (faint smudges, bleed-through, a few large spots, page numbers only,
//! or same-color text on background) are reported as `nearly` so the user can review
//! them before deleting.

use crate::pdfium_ffi::{
    with_cached_doc, FpdfPageObject, FpdfTextPage, OwnedDoc, OwnedPage, PdfiumApi, FPDF_ANNOT,
    FPDF_BITMAP_BGRA, FPDF_FORCEHALFTONE, FPDF_PAGEOBJ_FORM, FPDF_PAGEOBJ_PATH,
    FPDF_PAGEOBJ_TEXT, FPDF_TEXTRENDERMODE_CLIP, FPDF_TEXTRENDERMODE_INVISIBLE,
};
use crate::types::{BlankPage, BlankPageKind, BlankPagesProgress, PdfError, PdfResult};
use std::collections::VecDeque;
use std::ffi::{c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const FPDF_ANNOT_LINK: c_int = 2;
const FPDF_ANNOT_POPUP: c_int = 16;

const TARGET_DPI: f32 = 100.0;
const MAX_RENDER_DIM: u32 = 1600;
const VISIBLE_TEXT_FAST_SKIP_CHARS: usize = 20;

const BIT_FAINT: u8 = 1 << 0;
const BIT_STRONG: u8 = 1 << 1;
const BIT_COLOR: u8 = 1 << 2;
const BIT_PEELED: u8 = 1 << 3;

struct TextPageGuard<'a> {
    api: &'a PdfiumApi,
    handle: FpdfTextPage,
}

impl<'a> Drop for TextPageGuard<'a> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { (self.api.fpdf_text_close_page)(self.handle) };
        }
    }
}

enum PageInspection {
    HasContent,
    Rendered {
        w: usize,
        h: usize,
        dpi_eff: f32,
        bgra: Vec<u8>,
        all_non_ocr_text_chars: usize,
    },
}

#[derive(Default)]
struct TextScanStats {
    all_non_ocr_chars: usize,
    clearly_visible_chars: usize,
    full_page_fills: Vec<[u8; 3]>,
}

fn is_meaningful_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(
            c,
            '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{00AD}'
        )
}

fn read_text_obj_non_ws_count(
    api: &PdfiumApi,
    obj: FpdfPageObject,
    text_page: FpdfTextPage,
) -> usize {
    if text_page.is_null() {
        return 0;
    }
    let needed_bytes = unsafe { (api.fpdf_text_obj_get_text)(obj, text_page, std::ptr::null_mut(), 0) };
    if needed_bytes < 2 {
        return 0;
    }
    let mut buf = vec![0u16; (needed_bytes as usize).div_ceil(2)];
    let got = unsafe {
        (api.fpdf_text_obj_get_text)(obj, text_page, buf.as_mut_ptr(), (buf.len() * 2) as _)
    };
    if got < 2 {
        return 0;
    }
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
        .chars()
        .filter(|&c| is_meaningful_char(c))
        .count()
}

fn rgb_close(a: [u8; 3], b: [u8; 3], tol: u8) -> bool {
    a[0].abs_diff(b[0]) <= tol && a[1].abs_diff(b[1]) <= tol && a[2].abs_diff(b[2]) <= tol
}

fn text_obj_color_is_clearly_visible(
    api: &PdfiumApi,
    obj: FpdfPageObject,
    render_mode: c_int,
    full_page_fills: &[[u8; 3]],
) -> bool {
    let check_color = |r: u8, g: u8, b: u8, a: u8| -> bool {
        if a < 80 {
            return false;
        }
        // Near-white or very light text could blend into white/cream paper — let pixel check decide.
        if r.min(g).min(b) > 215 {
            return false;
        }
        // If a full-page background rectangle shares this color, let pixel check decide.
        for &bg in full_page_fills {
            if rgb_close([r, g, b], bg, 28) {
                return false;
            }
        }
        true
    };

    let uses_fill = matches!(render_mode, 0 | 2 | 4 | 6);
    let uses_stroke = matches!(render_mode, 1 | 2 | 5 | 6);
    if uses_fill {
        let (mut r, mut g, mut b, mut a): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 0);
        if unsafe { (api.fpdf_page_obj_get_fill_color)(obj, &mut r, &mut g, &mut b, &mut a) } != 0
            && check_color(r as u8, g as u8, b as u8, a as u8)
        {
            return true;
        }
    }
    if uses_stroke {
        let (mut r, mut g, mut b, mut a): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 0);
        if unsafe { (api.fpdf_page_obj_get_stroke_color)(obj, &mut r, &mut g, &mut b, &mut a) } != 0
            && check_color(r as u8, g as u8, b as u8, a as u8)
        {
            return true;
        }
    }
    false
}

fn bounds_overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    let [al, ab, ar, at] = a;
    let [bl, bb, br, bt] = b;
    let (al, ar) = (al.min(ar), al.max(ar));
    let (ab, at) = (ab.min(at), ab.max(at));
    let (bl, br) = (bl.min(br), bl.max(br));
    let (bb, bt) = (bb.min(bt), bb.max(bt));
    ar >= bl - 2.0 && al <= br + 2.0 && at >= bb - 2.0 && ab <= bt + 2.0
}

struct ObjectScanCtx<'a> {
    api: &'a PdfiumApi,
    text_page: FpdfTextPage,
    vis_box: [f32; 4],
    vis_area: f32,
}

fn collect_object_stats(
    ctx: &ObjectScanCtx<'_>,
    obj: FpdfPageObject,
    top_level: bool,
    depth: usize,
    stats: &mut TextScanStats,
) {
    if obj.is_null() || depth > 8 {
        return;
    }
    let api = ctx.api;
    let obj_type = unsafe { (api.fpdf_page_obj_get_type)(obj) };
    if obj_type == FPDF_PAGEOBJ_PATH && top_level {
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0 {
            let area = (r - l).abs() * (t - b).abs();
            if area >= ctx.vis_area * 0.80 {
                let (mut fr, mut fg, mut fb, mut fa): (c_uint, c_uint, c_uint, c_uint) = (0, 0, 0, 0);
                if unsafe { (api.fpdf_page_obj_get_fill_color)(obj, &mut fr, &mut fg, &mut fb, &mut fa) } != 0
                    && fa >= 128
                {
                    stats.full_page_fills.push([fr as u8, fg as u8, fb as u8]);
                }
            }
        }
        return;
    }

    if obj_type == FPDF_PAGEOBJ_TEXT {
        let render_mode = unsafe { (api.fpdf_text_obj_get_text_render_mode)(obj) };
        if render_mode == FPDF_TEXTRENDERMODE_INVISIBLE || render_mode == FPDF_TEXTRENDERMODE_CLIP {
            return;
        }
        if top_level {
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0
                && !bounds_overlap([l, b, r, t], ctx.vis_box)
            {
                return;
            }
        }
        let non_ws = read_text_obj_non_ws_count(api, obj, ctx.text_page);
        if non_ws == 0 {
            return;
        }
        stats.all_non_ocr_chars += non_ws;
        if text_obj_color_is_clearly_visible(api, obj, render_mode, &stats.full_page_fills) {
            stats.clearly_visible_chars += non_ws;
        }
        return;
    }

    if obj_type == FPDF_PAGEOBJ_FORM {
        if top_level {
            let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } != 0
                && !bounds_overlap([l, b, r, t], ctx.vis_box)
            {
                return;
            }
        }
        if let (Some(count_fn), Some(get_fn)) = (
            api.fpdf_form_obj_count_objects,
            api.fpdf_form_obj_get_object,
        ) {
            let cnt = unsafe { count_fn(obj) }.max(0) as usize;
            for i in 0..cnt {
                let child = unsafe { get_fn(obj, i as _) };
                collect_object_stats(ctx, child, false, depth + 1, stats);
            }
        }
    }
}

fn inspect_page_pdfium(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<PageInspection> {
    let page = OwnedPage::load_with_form(api, doc, page_index)?;

    // 1. Any annotation other than /Link and /Popup (including form widgets and signatures)
    //    means the page carries real content.
    let annot_count = unsafe { (api.fpdf_page_get_annot_count)(page.page) }.max(0);
    for i in 0..annot_count {
        let annot = unsafe { (api.fpdf_page_get_annot)(page.page, i) };
        if annot.is_null() {
            continue;
        }
        let subtype = unsafe { (api.fpdf_annot_get_subtype)(annot) };
        unsafe { (api.fpdf_page_close_annot)(annot) };
        if subtype != FPDF_ANNOT_LINK && subtype != FPDF_ANNOT_POPUP {
            return Ok(PageInspection::HasContent);
        }
    }

    // 2. Inspect text objects (ignoring invisible OCR render mode 3 and clip mode 7).
    let geom = page.geometry();
    let vis_box = geom.visible_box();
    let vis_area = ((vis_box[2] - vis_box[0]).abs() * (vis_box[3] - vis_box[1]).abs()).max(1.0);
    let mut text_stats = TextScanStats::default();

    let text_page_handle = unsafe { (api.fpdf_text_load_page)(page.page) };
    let _text_guard = TextPageGuard {
        api,
        handle: text_page_handle,
    };
    let char_count = if text_page_handle.is_null() {
        0
    } else {
        unsafe { (api.fpdf_text_count_chars)(text_page_handle) }.max(0)
    };
    if char_count > 0 {
        let obj_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
        let ctx = ObjectScanCtx {
            api,
            text_page: text_page_handle,
            vis_box,
            vis_area,
        };
        // First collect any full-page background fills so same-color text isn't misclassified as visible.
        for i in 0..obj_count {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
            if !obj.is_null() && unsafe { (api.fpdf_page_obj_get_type)(obj) } == FPDF_PAGEOBJ_PATH {
                collect_object_stats(&ctx, obj, true, 0, &mut text_stats);
            }
        }
        for i in 0..obj_count {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
            if !obj.is_null() && unsafe { (api.fpdf_page_obj_get_type)(obj) } != FPDF_PAGEOBJ_PATH {
                collect_object_stats(&ctx, obj, true, 0, &mut text_stats);
            }
        }
    }
    drop(_text_guard);

    if text_stats.clearly_visible_chars >= VISIBLE_TEXT_FAST_SKIP_CHARS {
        return Ok(PageInspection::HasContent);
    }

    // 3. Render page at ~100 dpi into BGRA buffer.
    let (disp_w, disp_h) = geom.display_size();
    let scale = TARGET_DPI / 72.0;
    let mut target_w = (disp_w * scale).round().max(1.0) as u32;
    let mut target_h = (disp_h * scale).round().max(1.0) as u32;
    if target_w > MAX_RENDER_DIM || target_h > MAX_RENDER_DIM {
        let ratio = (MAX_RENDER_DIM as f32 / target_w as f32).min(MAX_RENDER_DIM as f32 / target_h as f32);
        target_w = ((target_w as f32) * ratio).round().max(1.0) as u32;
        target_h = ((target_h as f32) * ratio).round().max(1.0) as u32;
    }
    let dpi_eff = ((target_w as f32 / (disp_w.max(1.0) / 72.0))
        .min(target_h as f32 / (disp_h.max(1.0) / 72.0)))
    .clamp(25.0, 200.0);

    let stride = (target_w as usize) * 4;
    let mut bgra = vec![0u8; stride * (target_h as usize)];
    let flags = FPDF_ANNOT | FPDF_FORCEHALFTONE;
    unsafe {
        let bmp = (api.fpdf_bitmap_create_ex)(
            target_w as c_int,
            target_h as c_int,
            FPDF_BITMAP_BGRA,
            bgra.as_mut_ptr() as *mut c_void,
            stride as c_int,
        );
        if bmp.is_null() {
            return Err(PdfError::Other("FPDFBitmap_CreateEx failed".into()));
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

    Ok(PageInspection::Rendered {
        w: target_w as usize,
        h: target_h as usize,
        dpi_eff,
        bgra,
        all_non_ocr_text_chars: text_stats.all_non_ocr_chars,
    })
}

#[inline]
fn rgb_luma(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

#[inline]
fn rgb_sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline]
fn read_rgb_f(bgra: &[u8], idx: usize) -> [f32; 3] {
    let o = idx * 4;
    [bgra[o + 2] as f32, bgra[o + 1] as f32, bgra[o] as f32]
}

struct BackgroundGrid {
    gx: usize,
    gy: usize,
    tile: usize,
    cells: Vec<[f32; 3]>,
}

impl BackgroundGrid {
    fn estimate(bgra: &[u8], w: usize, h: usize) -> Option<Self> {
        let tile = 32usize;
        let gx = w.div_ceil(tile);
        let gy = h.div_ceil(tile);
        let mut raw = vec![[255.0f32; 3]; gx * gy];
        let mut samples: Vec<(f32, [f32; 3])> = Vec::with_capacity(256);

        for ty in 0..gy {
            let y0 = ty * tile;
            let y1 = (y0 + tile).min(h);
            for tx in 0..gx {
                let x0 = tx * tile;
                let x1 = (x0 + tile).min(w);
                samples.clear();
                let step_y = if y1 - y0 >= 8 { 2 } else { 1 };
                let step_x = if x1 - x0 >= 8 { 2 } else { 1 };
                let mut y = y0;
                while y < y1 {
                    let row = y * w;
                    let mut x = x0;
                    while x < x1 {
                        let rgb = read_rgb_f(bgra, row + x);
                        samples.push((rgb_luma(rgb), rgb));
                        x += step_x;
                    }
                    y += step_y;
                }
                if samples.is_empty() {
                    continue;
                }
                samples.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                let n = samples.len();
                let lo = (n * 65) / 100;
                let hi = ((n * 85) / 100).max(lo + 1).min(n);
                let mut sum = [0.0f32; 3];
                for &(_, c) in &samples[lo..hi] {
                    sum[0] += c[0];
                    sum[1] += c[1];
                    sum[2] += c[2];
                }
                let cnt = (hi - lo) as f32;
                raw[ty * gx + tx] = [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt];
            }
        }

        // Global paper reference from interior tiles (excluding outer scanner border ring).
        let mx = (gx / 6).min(2);
        let my = (gy / 6).min(2);
        let mut interior: Vec<(f32, [f32; 3])> = Vec::new();
        for ty in my..gy.saturating_sub(my).max(my + 1).min(gy) {
            for tx in mx..gx.saturating_sub(mx).max(mx + 1).min(gx) {
                let c = raw[ty * gx + tx];
                interior.push((rgb_luma(c), c));
            }
        }
        if interior.is_empty() {
            return None;
        }
        interior.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let global_paper = interior[interior.len() / 2].1;
        let g_luma = rgb_luma(global_paper);
        let g_sat = rgb_sat(global_paper);

        // Dark pages or saturated coloured covers are not blank paper.
        if g_luma < 95.0 || (g_sat > 78.0 && g_luma < 200.0) {
            return None;
        }

        // Mark tiles consistent with paper vs dark borders / boxes / photos.
        let mut valid = vec![false; gx * gy];
        let mut interior_total = 0usize;
        let mut interior_valid = 0usize;
        for ty in 0..gy {
            for tx in 0..gx {
                let idx = ty * gx + tx;
                let c = raw[idx];
                let cl = rgb_luma(c);
                let max_ch_diff = (c[0] - global_paper[0])
                    .abs()
                    .max((c[1] - global_paper[1]).abs())
                    .max((c[2] - global_paper[2]).abs());
                let is_ok = cl >= g_luma - 32.0 && cl <= g_luma + 35.0 && max_ch_diff <= 42.0;
                valid[idx] = is_ok;
                if ty >= my && ty + my < gy && tx >= mx && tx + mx < gx {
                    interior_total += 1;
                    if is_ok {
                        interior_valid += 1;
                    }
                }
            }
        }
        if interior_total > 0 && interior_valid * 2 < interior_total {
            return None;
        }

        // Diffuse valid paper estimates into invalid tiles (dark borders, punch holes, photos).
        let mut cells = raw;
        for _ in 0..20 {
            let mut changed = false;
            let prev_cells = cells.clone();
            let prev_valid = valid.clone();
            for ty in 0..gy {
                for tx in 0..gx {
                    let idx = ty * gx + tx;
                    if prev_valid[idx] {
                        continue;
                    }
                    let mut sum = [0.0f32; 3];
                    let mut cnt = 0usize;
                    for (ny, nx) in [
                        (ty.wrapping_sub(1), tx),
                        (ty + 1, tx),
                        (ty, tx.wrapping_sub(1)),
                        (ty, tx + 1),
                    ] {
                        if ny < gy && nx < gx {
                            let nidx = ny * gx + nx;
                            if prev_valid[nidx] {
                                sum[0] += prev_cells[nidx][0];
                                sum[1] += prev_cells[nidx][1];
                                sum[2] += prev_cells[nidx][2];
                                cnt += 1;
                            }
                        }
                    }
                    if cnt > 0 {
                        cells[idx] = [sum[0] / cnt as f32, sum[1] / cnt as f32, sum[2] / cnt as f32];
                        valid[idx] = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for i in 0..cells.len() {
            if !valid[i] {
                cells[i] = global_paper;
            }
        }

        // Smooth 3x3 across tile grid so illumination gradients interpolate seamlessly.
        let mut smoothed = cells.clone();
        for ty in 0..gy {
            for tx in 0..gx {
                let mut sum = [0.0f32; 3];
                let mut cnt = 0.0f32;
                let y0 = ty.saturating_sub(1);
                let y1 = (ty + 1).min(gy - 1);
                let x0 = tx.saturating_sub(1);
                let x1 = (tx + 1).min(gx - 1);
                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        let c = cells[ny * gx + nx];
                        sum[0] += c[0];
                        sum[1] += c[1];
                        sum[2] += c[2];
                        cnt += 1.0;
                    }
                }
                smoothed[ty * gx + tx] = [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt];
            }
        }

        Some(Self {
            gx,
            gy,
            tile,
            cells: smoothed,
        })
    }

    #[inline]
    fn sample(&self, x: usize, y: usize) -> [f32; 3] {
        let fx = ((x as f32 + 0.5) / self.tile as f32 - 0.5).clamp(0.0, (self.gx - 1) as f32);
        let fy = ((y as f32 + 0.5) / self.tile as f32 - 0.5).clamp(0.0, (self.gy - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.gx - 1);
        let y1 = (y0 + 1).min(self.gy - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let c00 = self.cells[y0 * self.gx + x0];
        let c10 = self.cells[y0 * self.gx + x1];
        let c01 = self.cells[y1 * self.gx + x0];
        let c11 = self.cells[y1 * self.gx + x1];
        let mut out = [0.0f32; 3];
        for k in 0..3 {
            let top = c00[k] + (c10[k] - c00[k]) * tx;
            let bot = c01[k] + (c11[k] - c01[k]) * tx;
            out[k] = top + (bot - top) * ty;
        }
        out
    }
}

fn estimate_noise_sigma(bgra: &[u8], w: usize, h: usize) -> (f32, f32) {
    if w < 16 || h < 16 {
        return (0.0, 0.0);
    }
    let x0 = w / 10;
    let x1 = (w - x0).saturating_sub(1).max(x0 + 1);
    let y0 = h / 10;
    let y1 = (h - y0).max(y0 + 1);
    let mut dl_samples: Vec<f32> = Vec::with_capacity(4096);
    let mut dc_samples: Vec<f32> = Vec::with_capacity(4096);
    let step_y = ((y1 - y0) / 64).max(2);
    let step_x = ((x1 - x0) / 64).max(2);
    let mut y = y0;
    while y < y1 {
        let row = y * w;
        let mut x = x0;
        while x + 1 < x1 {
            let a = read_rgb_f(bgra, row + x);
            let b = read_rgb_f(bgra, row + x + 1);
            dl_samples.push((rgb_luma(a) - rgb_luma(b)).abs());
            let d_rg = ((a[0] - a[1]) - (b[0] - b[1])).abs();
            let d_gb = ((a[1] - a[2]) - (b[1] - b[2])).abs();
            dc_samples.push(d_rg.max(d_gb));
            x += step_x;
        }
        y += step_y;
    }
    if dl_samples.is_empty() {
        return (0.0, 0.0);
    }
    dl_samples.sort_unstable_by(|a, b| a.total_cmp(b));
    dc_samples.sort_unstable_by(|a, b| a.total_cmp(b));
    let med_l = dl_samples[dl_samples.len() / 2];
    let med_c = dc_samples[dc_samples.len() / 2];
    ((med_l / 0.954).min(12.0), (med_c / 1.48).min(12.0))
}

#[inline]
fn is_neutral_fg(m: u8) -> bool {
    (m & BIT_FAINT) != 0 && (m & BIT_COLOR) == 0
}

/// Computes peel depths along one edge of length `edge_len`.
/// `read_at(pos, depth)` returns the mask byte at edge position `pos` and inward `depth`.
fn compute_edge_peel_depths<F>(edge_len: usize, max_depth: usize, read_at: F) -> Vec<usize>
where
    F: Fn(usize, usize) -> u8,
{
    const OVERFLOW: usize = usize::MAX;
    let mut run = vec![0usize; edge_len];
    for (pos, slot) in run.iter_mut().enumerate() {
        if !is_neutral_fg(read_at(pos, 0)) {
            continue;
        }
        let mut d = 1usize;
        while d <= max_depth {
            if is_neutral_fg(read_at(pos, d)) {
                d += 1;
            } else if d < max_depth && is_neutral_fg(read_at(pos, d + 1)) {
                // Bridge single-pixel scan noise inside a solid border/shadow band.
                d += 2;
            } else {
                break;
            }
        }
        *slot = if d > max_depth { OVERFLOW } else { d };
    }

    // Bridge isolated 1-px noise dropouts along the edge inside continuous bands.
    let raw_run = run.clone();
    for pos in 1..edge_len.saturating_sub(1) {
        if raw_run[pos] == 0 && raw_run[pos - 1] >= 4 && raw_run[pos + 1] >= 4 {
            let a = raw_run[pos - 1].min(max_depth);
            let b = raw_run[pos + 1].min(max_depth);
            run[pos] = a.min(b);
        }
    }

    let min_strip_len = ((edge_len as f32 * 0.05).round() as usize).clamp(28, 80);
    let mut peel = vec![0usize; edge_len];
    let mut i = 0usize;
    while i < edge_len {
        if run[i] == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < edge_len && run[i] > 0 {
            i += 1;
        }
        let end = i;

        let mut valid_depths: Vec<usize> = Vec::new();
        for &r in &run[start..end] {
            if r > 0 && r != OVERFLOW {
                valid_depths.push(r);
            }
        }
        if valid_depths.is_empty() {
            continue;
        }

        let is_long_strip = valid_depths.len() >= min_strip_len;
        let touches_corner = start == 0 || end == edge_len;
        let avg_depth = valid_depths.iter().sum::<usize>() as f32 / valid_depths.len() as f32;
        let is_corner_wedge = touches_corner && valid_depths.len() >= 14 && avg_depth >= 6.0;

        if !is_long_strip && !is_corner_wedge {
            continue;
        }

        valid_depths.sort_unstable();
        let cap_depth = valid_depths[(valid_depths.len() * 3) / 4];

        for pos in start..end {
            let r = run[pos];
            if r == OVERFLOW {
                // Only cap corner overflow where a perpendicular scanner border meets this strip.
                if pos < max_depth || pos + max_depth >= edge_len {
                    peel[pos] = cap_depth;
                }
            } else {
                peel[pos] = r;
            }
        }
    }
    peel
}

/// Peels continuous neutral scanner borders and edge shadows that literally touch the image edge.
/// Text near the edge is never peeled because characters do not form long unbroken bands on the edge.
fn peel_edge_borders(mask: &mut [u8], w: usize, h: usize) {
    if w < 32 || h < 32 {
        return;
    }
    let max_dx = ((w as f32 * 0.14).round() as usize).clamp(16, 160).min(w / 3);
    let max_dy = ((h as f32 * 0.14).round() as usize).clamp(16, 160).min(h / 3);

    let left = compute_edge_peel_depths(h, max_dx, |y, d| mask[y * w + d]);
    let right = compute_edge_peel_depths(h, max_dx, |y, d| mask[y * w + (w - 1 - d)]);
    let top = compute_edge_peel_depths(w, max_dy, |x, d| mask[d * w + x]);
    let bottom = compute_edge_peel_depths(w, max_dy, |x, d| mask[(h - 1 - d) * w + x]);

    for (y, &d) in left.iter().enumerate() {
        for x in 0..d.min(w) {
            mask[y * w + x] = BIT_PEELED;
        }
        // Clear 2-px faint-only fringe right beyond a peeled shadow gradient (never strong ink).
        for x in d..d.saturating_add(2).min(w) {
            let m = mask[y * w + x];
            if (m & BIT_FAINT) != 0 && (m & (BIT_STRONG | BIT_COLOR)) == 0 {
                mask[y * w + x] = BIT_PEELED;
            }
        }
    }
    for (y, &d) in right.iter().enumerate() {
        for off in 0..d.min(w) {
            let x = w - 1 - off;
            mask[y * w + x] = BIT_PEELED;
        }
        for off in d..d.saturating_add(2).min(w) {
            let x = w - 1 - off;
            let m = mask[y * w + x];
            if (m & BIT_FAINT) != 0 && (m & (BIT_STRONG | BIT_COLOR)) == 0 {
                mask[y * w + x] = BIT_PEELED;
            }
        }
    }
    for (x, &d) in top.iter().enumerate() {
        for y in 0..d.min(h) {
            mask[y * w + x] = BIT_PEELED;
        }
        for y in d..d.saturating_add(2).min(h) {
            let m = mask[y * w + x];
            if (m & BIT_FAINT) != 0 && (m & (BIT_STRONG | BIT_COLOR)) == 0 {
                mask[y * w + x] = BIT_PEELED;
            }
        }
    }
    for (x, &d) in bottom.iter().enumerate() {
        for off in 0..d.min(h) {
            let y = h - 1 - off;
            mask[y * w + x] = BIT_PEELED;
        }
        for off in d..d.saturating_add(2).min(h) {
            let y = h - 1 - off;
            let m = mask[y * w + x];
            if (m & BIT_FAINT) != 0 && (m & (BIT_STRONG | BIT_COLOR)) == 0 {
                mask[y * w + x] = BIT_PEELED;
            }
        }
    }
}

struct Component {
    min_x: usize,
    min_y: usize,
    max_x: usize,
    max_y: usize,
    area: usize,
    strong_px: usize,
    color_px: usize,
}

impl Component {
    #[inline]
    fn width(&self) -> usize {
        self.max_x - self.min_x + 1
    }
    #[inline]
    fn height(&self) -> usize {
        self.max_y - self.min_y + 1
    }
}

fn extract_components(mask: &[u8], w: usize, h: usize) -> Vec<Component> {
    let mut visited = vec![false; w * h];
    let mut queue: VecDeque<usize> = VecDeque::new();
    let mut out = Vec::new();

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let start = row + x;
            if visited[start] || (mask[start] & BIT_FAINT) == 0 {
                continue;
            }
            visited[start] = true;
            queue.push_back(start);
            let mut min_x = x;
            let mut max_x = x;
            let mut min_y = y;
            let mut max_y = y;
            let mut area = 0usize;
            let mut strong_px = 0usize;
            let mut color_px = 0usize;

            while let Some(idx) = queue.pop_front() {
                let cy = idx / w;
                let cx = idx - cy * w;
                let m = mask[idx];
                area += 1;
                if (m & BIT_STRONG) != 0 {
                    strong_px += 1;
                }
                if (m & BIT_COLOR) != 0 {
                    color_px += 1;
                }
                if cx < min_x {
                    min_x = cx;
                }
                if cx > max_x {
                    max_x = cx;
                }
                if cy < min_y {
                    min_y = cy;
                }
                if cy > max_y {
                    max_y = cy;
                }

                let ny0 = cy.saturating_sub(1);
                let ny1 = (cy + 1).min(h - 1);
                let nx0 = cx.saturating_sub(1);
                let nx1 = (cx + 1).min(w - 1);
                for ny in ny0..=ny1 {
                    let nrow = ny * w;
                    for nx in nx0..=nx1 {
                        let nidx = nrow + nx;
                        if !visited[nidx] && (mask[nidx] & BIT_FAINT) != 0 {
                            visited[nidx] = true;
                            queue.push_back(nidx);
                        }
                    }
                }
            }

            // Drop pure 1-2 px faint-only grain noise.
            if area <= 2 && strong_px == 0 {
                continue;
            }
            out.push(Component {
                min_x,
                min_y,
                max_x,
                max_y,
                area,
                strong_px,
                color_px,
            });
        }
    }
    out
}

fn bboxes_near(a: &Component, b: &Component, pad_x: usize, pad_y: usize) -> bool {
    a.min_x <= b.max_x + pad_x
        && b.min_x <= a.max_x + pad_x
        && a.min_y <= b.max_y + pad_y
        && b.min_y <= a.max_y + pad_y
}

fn core_fill_ratio(mask: &[u8], w: usize, c: &Component) -> f32 {
    let cw = c.width();
    let ch = c.height();
    let x0 = c.min_x + cw / 4;
    let x1 = (c.max_x.saturating_sub(cw / 4)).max(x0);
    let y0 = c.min_y + ch / 4;
    let y1 = (c.max_y.saturating_sub(ch / 4)).max(y0);
    let mut total = 0usize;
    let mut fg = 0usize;
    for y in y0..=y1 {
        let row = y * w;
        for x in x0..=x1 {
            total += 1;
            if (mask[row + x] & BIT_FAINT) != 0 {
                fg += 1;
            }
        }
    }
    if total == 0 {
        0.0
    } else {
        fg as f32 / total as f32
    }
}

fn has_soft_smudge_blocks(
    bgra: &[u8],
    bg: &BackgroundGrid,
    mask: &[u8],
    w: usize,
    h: usize,
    sigma_l: f32,
    sigma_c: f32,
) -> bool {
    let bx_cnt = w / 8;
    let by_cnt = h / 8;
    if bx_cnt < 4 || by_cnt < 4 {
        return false;
    }
    let thr_l = 8.0f32.max(sigma_l * 2.0 + 3.0);
    let thr_c = 9.0f32.max(sigma_c * 2.0 + 3.0);
    let mut hot = vec![false; bx_cnt * by_cnt];

    for by in 1..(by_cnt - 1) {
        let y0 = by * 8;
        for bx in 1..(bx_cnt - 1) {
            let x0 = bx * 8;
            let mut sum_dr = 0.0f32;
            let mut sum_dg = 0.0f32;
            let mut sum_db = 0.0f32;
            let mut skipped = false;
            for dy in 0..8 {
                let row = (y0 + dy) * w;
                for dx in 0..8 {
                    let idx = row + x0 + dx;
                    if (mask[idx] & BIT_PEELED) != 0 {
                        skipped = true;
                        break;
                    }
                    let px = read_rgb_f(bgra, idx);
                    let pbg = bg.sample(x0 + dx, y0 + dy);
                    sum_dr += px[0] - pbg[0];
                    sum_dg += px[1] - pbg[1];
                    sum_db += px[2] - pbg[2];
                }
                if skipped {
                    break;
                }
            }
            if skipped {
                continue;
            }
            let mdr = sum_dr / 64.0;
            let mdg = sum_dg / 64.0;
            let mdb = sum_db / 64.0;
            let dl = (0.299 * mdr + 0.587 * mdg + 0.114 * mdb).abs();
            let dc = mdr.max(mdg).max(mdb) - mdr.min(mdg).min(mdb);
            if dl >= thr_l || dc >= thr_c {
                hot[by * bx_cnt + bx] = true;
            }
        }
    }

    let mut coherent = 0usize;
    for by in 1..(by_cnt - 1) {
        for bx in 1..(bx_cnt - 1) {
            let idx = by * bx_cnt + bx;
            if !hot[idx] {
                continue;
            }
            let has_neighbor = hot[idx - 1]
                || hot[idx + 1]
                || hot[idx - bx_cnt]
                || hot[idx + bx_cnt];
            if has_neighbor {
                coherent += 1;
                if coherent >= 3 {
                    return true;
                }
            }
        }
    }
    false
}

fn classify_rendered_page(
    w: usize,
    h: usize,
    dpi_eff: f32,
    bgra: &[u8],
    all_non_ocr_text_chars: usize,
) -> Option<BlankPageKind> {
    if w < 16 || h < 16 {
        return if all_non_ocr_text_chars > 0 {
            Some(BlankPageKind::Nearly)
        } else {
            Some(BlankPageKind::Blank)
        };
    }

    let bg = BackgroundGrid::estimate(bgra, w, h)?;
    let (sigma_l, sigma_c) = estimate_noise_sigma(bgra, w, h);

    let luma_faint_thr = 11.0f32.max(sigma_l * 3.6 + 6.0).min(34.0);
    let luma_strong_thr = 21.0f32.max(sigma_l * 5.2 + 10.0).min(52.0);
    let chroma_faint_thr = 12.0f32.max(sigma_c * 3.6 + 6.0).min(34.0);
    let chroma_strong_thr = 20.0f32.max(sigma_c * 5.0 + 10.0).min(50.0);

    let mut mask = vec![0u8; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let idx = row + x;
            let px = read_rgb_f(bgra, idx);
            let pbg = bg.sample(x, y);
            let dr = px[0] - pbg[0];
            let dg = px[1] - pbg[1];
            let db = px[2] - pbg[2];
            let dl_abs = (0.299 * dr + 0.587 * dg + 0.114 * db).abs();
            let dc = dr.max(dg).max(db) - dr.min(dg).min(db);

            let mut bits = 0u8;
            if dl_abs >= luma_faint_thr || dc >= chroma_faint_thr {
                bits |= BIT_FAINT;
            }
            if dl_abs >= luma_strong_thr || dc >= chroma_strong_thr {
                bits |= BIT_STRONG | BIT_FAINT;
            }
            if dc >= chroma_strong_thr {
                bits |= BIT_COLOR | BIT_STRONG | BIT_FAINT;
            }
            mask[idx] = bits;
        }
    }

    // Peel continuous neutral edge-touching borders and scanner shadows.
    peel_edge_borders(&mut mask, w, h);

    // Extract connected components of remaining foreground pixels.
    let comps = extract_components(&mask, w, h);
    let dpi_scale = (dpi_eff / 100.0).clamp(0.5, 2.0);
    let px_per_mm = dpi_eff / 25.4;

    // 1. Identify isolated small dust specks (never drop dots adjacent to text/lines or coloured dots).
    let max_speck_dim = (4.0 * dpi_scale).round().max(3.0) as usize;
    let max_speck_area = (9.0 * dpi_scale * dpi_scale).round().max(6.0) as usize;
    let line_pad_long = (16.0 * dpi_scale).round().max(10.0) as usize;
    let line_pad_short = (8.0 * dpi_scale).round().max(5.0) as usize;

    let is_tiny: Vec<bool> = comps
        .iter()
        .map(|c| {
            c.color_px < 2
                && c.width() <= max_speck_dim
                && c.height() <= max_speck_dim
                && c.area <= max_speck_area
        })
        .collect();

    let mut is_dust = vec![false; comps.len()];
    let mut dust_count = 0usize;
    let mut dust_area = 0usize;
    for (i, c) in comps.iter().enumerate() {
        if !is_tiny[i] {
            continue;
        }
        let mut near_non_tiny = false;
        let mut near_tiny = 0usize;
        for (j, other) in comps.iter().enumerate() {
            if i == j {
                continue;
            }
            let aligned = bboxes_near(c, other, line_pad_long, line_pad_short)
                || bboxes_near(c, other, line_pad_short, line_pad_long);
            if aligned {
                if !is_tiny[j] {
                    near_non_tiny = true;
                    break;
                } else {
                    near_tiny += 1;
                }
            }
        }
        if !near_non_tiny && near_tiny < 2 {
            is_dust[i] = true;
            dust_count += 1;
            dust_area += c.area;
        }
    }
    let page_area = (w * h).max(1) as f32;
    let heavy_dust = dust_count > 250 || (dust_area as f32) > page_area * 0.0015;

    // 2. Identify neutral binder punch holes along page margins.
    let min_hole = (3.5 * px_per_mm).round().max(10.0) as usize;
    let max_hole = (12.5 * px_per_mm).round().max(32.0) as usize;
    let short_side = w.min(h) as f32;
    let max_far_edge = (short_side * 0.16).max(32.0 * px_per_mm) as usize;
    let max_near_edge = (24.0 * px_per_mm).round() as usize;

    let mut is_hole_candidate = vec![false; comps.len()];
    for (i, c) in comps.iter().enumerate() {
        if is_dust[i] {
            continue;
        }
        let cw = c.width();
        let ch = c.height();
        if cw < min_hole || cw > max_hole || ch < min_hole || ch > max_hole {
            continue;
        }
        let aspect = cw.max(ch) as f32 / cw.min(ch).max(1) as f32;
        let fill = c.area as f32 / (cw * ch).max(1) as f32;
        let color_frac = c.color_px as f32 / c.area.max(1) as f32;
        if aspect > 1.75 || fill < 0.45 || color_frac >= 0.15 {
            continue;
        }
        let near_edge_ok = (c.min_x <= max_near_edge && c.max_x <= max_far_edge)
            || (w - 1 - c.max_x <= max_near_edge && w - 1 - c.min_x <= max_far_edge)
            || (c.min_y <= max_near_edge && c.max_y <= max_far_edge)
            || (h - 1 - c.max_y <= max_near_edge && h - 1 - c.min_y <= max_far_edge);
        if !near_edge_ok {
            continue;
        }
        if core_fill_ratio(&mask, w, c) < 0.65 {
            continue;
        }
        is_hole_candidate[i] = true;
    }

    // Punch holes must be isolated from real content and limited in count (<= 6).
    let mut is_punch_hole = vec![false; comps.len()];
    let mut hole_count = 0usize;
    for (i, c) in comps.iter().enumerate() {
        if !is_hole_candidate[i] {
            continue;
        }
        let pad = (c.width().max(c.height()) * 3) / 2;
        let near_content = comps.iter().enumerate().any(|(j, other)| {
            j != i && !is_dust[j] && !is_hole_candidate[j] && bboxes_near(c, other, pad, pad)
        });
        if !near_content {
            is_punch_hole[i] = true;
            hole_count += 1;
        }
    }
    if hole_count > 6 {
        is_punch_hole.fill(false);
    }

    // Mark punch-hole pixels as peeled so the soft-smudge block check skips them.
    for (i, c) in comps.iter().enumerate() {
        if !is_punch_hole[i] {
            continue;
        }
        for y in c.min_y..=c.max_y {
            let row = y * w;
            for x in c.min_x..=c.max_x {
                mask[row + x] |= BIT_PEELED;
            }
        }
    }

    // 3. Collect all surviving components.
    let surviving: Vec<&Component> = comps
        .iter()
        .enumerate()
        .filter(|(i, _)| !is_dust[*i] && !is_punch_hole[*i])
        .map(|(_, c)| c)
        .collect();

    if surviving.is_empty() {
        if all_non_ocr_text_chars > 0 || heavy_dust {
            return Some(BlankPageKind::Nearly);
        }
        if has_soft_smudge_blocks(bgra, &bg, &mask, w, h, sigma_l, sigma_c) {
            return Some(BlankPageKind::Nearly);
        }
        return Some(BlankPageKind::Blank);
    }

    // Surviving foreground exists -> NEVER classify as Blank. Decide Nearly vs clear Content (None).
    let mut u_min_x = usize::MAX;
    let mut u_min_y = usize::MAX;
    let mut u_max_x = 0usize;
    let mut u_max_y = 0usize;
    let mut total_area = 0usize;
    let mut total_strong = 0usize;
    let mut total_color = 0usize;
    let mut max_comp_span = 0usize;

    for c in &surviving {
        u_min_x = u_min_x.min(c.min_x);
        u_min_y = u_min_y.min(c.min_y);
        u_max_x = u_max_x.max(c.max_x);
        u_max_y = u_max_y.max(c.max_y);
        total_area += c.area;
        total_strong += c.strong_px;
        total_color += c.color_px;
        max_comp_span = max_comp_span.max(c.width()).max(c.height());
    }

    let u_w = u_max_x.saturating_sub(u_min_x) + 1;
    let u_h = u_max_y.saturating_sub(u_min_y) + 1;
    let scale2 = dpi_scale * dpi_scale;

    // Case A: Only a page number in the top or bottom margin.
    let in_header_or_footer =
        (u_max_y as f32) <= (h as f32) * 0.14 || (u_min_y as f32) >= (h as f32) * 0.86;
    if in_header_or_footer
        && (u_w as f32) <= (w as f32) * 0.20
        && (u_h as f32) <= (h as f32) * 0.05
        && total_strong <= (650.0 * scale2) as usize
        && total_color <= (150.0 * scale2) as usize
        && all_non_ocr_text_chars <= 15
    {
        return Some(BlankPageKind::Nearly);
    }

    // Case B: Only very faint marks / ghost bleed-through (almost no strong ink pixels).
    if total_strong < (25.0 * scale2) as usize && total_color < (25.0 * scale2) as usize {
        return Some(BlankPageKind::Nearly);
    }

    // Case C: A few isolated medium ink spots in the interior (no text, no colour, no long strokes).
    if surviving.len() <= 5
        && all_non_ocr_text_chars == 0
        && total_color < (40.0 * scale2) as usize
        && max_comp_span <= (24.0 * dpi_scale).round() as usize
        && total_area <= (600.0 * scale2) as usize
    {
        return Some(BlankPageKind::Nearly);
    }

    // Case D: Only neutral scanner artifacts (scattered small dust dots, achromatic edge-touching
    // borders, or achromatic margin punch holes with tiny ringing specks) and no text/strokes/colour.
    if all_non_ocr_text_chars == 0 {
        let ctx = NearlyArtifactCtx {
            bgra,
            bg: &bg,
            mask: &mask,
            w,
            h,
            dpi_scale,
            px_per_mm,
            existing_holes: hole_count,
        };
        if surviving_is_scanner_artifacts_only(&ctx, &surviving) {
            return Some(BlankPageKind::Nearly);
        }
    }

    // Clear content: text line, signature, pencil strokes, stamp, table, frame, or graphics.
    None
}

struct NearlyArtifactCtx<'a> {
    bgra: &'a [u8],
    bg: &'a BackgroundGrid,
    mask: &'a [u8],
    w: usize,
    h: usize,
    dpi_scale: f32,
    px_per_mm: f32,
    existing_holes: usize,
}

/// Chromatic residual of `px` relative to achromatic blending onto local paper `pbg`.
/// Neutral black/gray marks on tinted/yellowed paper lie on `{ t * tint(pbg) : t in [0, 1] }`
/// and yield ~0; genuinely coloured ink (including brighter tints like yellow highlighter on
/// cream paper, since `t` is clamped to `<= 1.0`) yields a large positive residual.
#[inline]
fn ink_chroma_residual(px: [f32; 3], pbg: [f32; 3]) -> f32 {
    let pm = (px[0] + px[1] + px[2]) / 3.0;
    let bm = (pbg[0] + pbg[1] + pbg[2]) / 3.0;
    let p = [px[0] - pm, px[1] - pm, px[2] - pm];
    let b = [pbg[0] - bm, pbg[1] - bm, pbg[2] - bm];
    let bb = b[0] * b[0] + b[1] * b[1] + b[2] * b[2];
    let t = if bb > 1.0 {
        ((p[0] * b[0] + p[1] * b[1] + p[2] * b[2]) / bb).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let r0 = p[0] - t * b[0];
    let r1 = p[1] - t * b[1];
    let r2 = p[2] - t * b[2];
    (r0 * r0 + r1 * r1 + r2 * r2).sqrt()
}

fn component_is_achromatic(ctx: &NearlyArtifactCtx<'_>, c: &Component) -> bool {
    let want_bit = if c.strong_px > 0 { BIT_STRONG } else { BIT_FAINT };
    let mut sum = 0.0f32;
    let mut count = 0usize;
    let mut high = 0usize;
    for y in c.min_y..=c.max_y {
        let row = y * ctx.w;
        for x in c.min_x..=c.max_x {
            let idx = row + x;
            if (ctx.mask[idx] & want_bit) == 0 {
                continue;
            }
            let res = ink_chroma_residual(read_rgb_f(ctx.bgra, idx), ctx.bg.sample(x, y));
            sum += res;
            count += 1;
            if res > 16.0 {
                high += 1;
            }
        }
    }
    if count == 0 {
        return true;
    }
    let mean = sum / count as f32;
    let high_frac = high as f32 / count as f32;
    mean <= 10.0 && high_frac <= 0.12
}

fn is_achromatic_edge_border(ctx: &NearlyArtifactCtx<'_>, c: &Component) -> bool {
    let cw = c.width();
    let ch = c.height();
    let max_dx = ((ctx.w as f32 * 0.14).round() as usize)
        .clamp(16, 160)
        .min(ctx.w / 3);
    let max_dy = ((ctx.h as f32 * 0.14).round() as usize)
        .clamp(16, 160)
        .min(ctx.h / 3);
    let vert_strip =
        (c.min_x == 0 || c.max_x + 1 == ctx.w) && ch * 2 >= ctx.h && cw <= max_dx;
    let horiz_strip =
        (c.min_y == 0 || c.max_y + 1 == ctx.h) && cw * 2 >= ctx.w && ch <= max_dy;
    if !vert_strip && !horiz_strip {
        return false;
    }
    let fill = c.area as f32 / (cw * ch).max(1) as f32;
    fill >= 0.65 && component_is_achromatic(ctx, c)
}

fn is_achromatic_margin_hole(ctx: &NearlyArtifactCtx<'_>, c: &Component) -> bool {
    let min_hole = (3.5 * ctx.px_per_mm).round().max(10.0) as usize;
    let max_hole = (12.5 * ctx.px_per_mm).round().max(32.0) as usize;
    let cw = c.width();
    let ch = c.height();
    if cw < min_hole || cw > max_hole || ch < min_hole || ch > max_hole {
        return false;
    }
    let aspect = cw.max(ch) as f32 / cw.min(ch).max(1) as f32;
    let fill = c.area as f32 / (cw * ch).max(1) as f32;
    if aspect > 1.75 || fill < 0.45 {
        return false;
    }
    let short_side = ctx.w.min(ctx.h) as f32;
    let max_far_edge = (short_side * 0.16).max(32.0 * ctx.px_per_mm) as usize;
    let max_near_edge = (24.0 * ctx.px_per_mm).round() as usize;
    let near_edge_ok = (c.min_x <= max_near_edge && c.max_x <= max_far_edge)
        || (ctx.w - 1 - c.max_x <= max_near_edge && ctx.w - 1 - c.min_x <= max_far_edge)
        || (c.min_y <= max_near_edge && c.max_y <= max_far_edge)
        || (ctx.h - 1 - c.max_y <= max_near_edge && ctx.h - 1 - c.min_y <= max_far_edge);
    near_edge_ok
        && core_fill_ratio(ctx.mask, ctx.w, c) >= 0.65
        && component_is_achromatic(ctx, c)
}

fn has_aligned_line_or_cluster(dots: &[&Component], dpi_scale: f32) -> bool {
    let n = dots.len();
    if n < 3 {
        return false;
    }
    let align_tol = (7.0 * dpi_scale).round().max(5.0);
    let gap_tol = (22.0 * dpi_scale).round().max(14.0) as usize;
    let tight_triple_span = (45.0 * dpi_scale).round().max(30.0) as usize;

    // Check horizontal chains (normal text / dotted rules) and vertical chains (rotated text).
    for horizontal in [true, false] {
        let mut visited = vec![false; n];
        let mut queue: VecDeque<usize> = VecDeque::new();
        for start in 0..n {
            if visited[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back(start);
            let mut count = 0usize;
            let mut span_min = usize::MAX;
            let mut span_max = 0usize;
            while let Some(u) = queue.pop_front() {
                let a = dots[u];
                count += 1;
                if horizontal {
                    span_min = span_min.min(a.min_x);
                    span_max = span_max.max(a.max_x);
                } else {
                    span_min = span_min.min(a.min_y);
                    span_max = span_max.max(a.max_y);
                }
                let acx = (a.min_x + a.max_x) as f32 * 0.5;
                let acy = (a.min_y + a.max_y) as f32 * 0.5;
                for v in 0..n {
                    if visited[v] {
                        continue;
                    }
                    let b = dots[v];
                    let bcx = (b.min_x + b.max_x) as f32 * 0.5;
                    let bcy = (b.min_y + b.max_y) as f32 * 0.5;
                    let linked = if horizontal {
                        (acy - bcy).abs() <= align_tol
                            && a.min_x <= b.max_x + gap_tol
                            && b.min_x <= a.max_x + gap_tol
                    } else {
                        (acx - bcx).abs() <= align_tol
                            && a.min_y <= b.max_y + gap_tol
                            && b.min_y <= a.max_y + gap_tol
                    };
                    if linked {
                        visited[v] = true;
                        queue.push_back(v);
                    }
                }
            }
            let span = span_max.saturating_sub(span_min) + 1;
            if count >= 4 || (count == 3 && span <= tight_triple_span) {
                return true;
            }
        }
    }

    // Reject tight 2D patches or single-strip bands of >= 4 dots (small word/symbol/rule).
    if n >= 4 {
        let mut min_x = usize::MAX;
        let mut min_y = usize::MAX;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        for d in dots {
            min_x = min_x.min(d.min_x);
            min_y = min_y.min(d.min_y);
            max_x = max_x.max(d.max_x);
            max_y = max_y.max(d.max_y);
        }
        let uw = max_x - min_x + 1;
        let uh = max_y - min_y + 1;
        let strip_h = (24.0 * dpi_scale).round().max(16.0) as usize;
        let strip_w = (260.0 * dpi_scale).round().max(160.0) as usize;
        let patch = (48.0 * dpi_scale).round().max(32.0) as usize;
        if (uh <= strip_h && uw <= strip_w)
            || (uw <= strip_h && uh <= strip_w)
            || (uw <= patch && uh <= patch)
        {
            return true;
        }
    }

    false
}

fn surviving_is_scanner_artifacts_only(
    ctx: &NearlyArtifactCtx<'_>,
    surviving: &[&Component],
) -> bool {
    let scale2 = ctx.dpi_scale * ctx.dpi_scale;
    let mut accounted = vec![false; surviving.len()];

    // 1. Achromatic solid scanner border strips touching the outer image edge.
    let mut border_indices = Vec::new();
    for (i, c) in surviving.iter().enumerate() {
        if is_achromatic_edge_border(ctx, c) {
            accounted[i] = true;
            border_indices.push(i);
        }
    }
    if !border_indices.is_empty() {
        let fringe_pad = (6.0 * ctx.dpi_scale).round().max(4.0) as usize;
        let max_fringe_area = (12.0 * scale2).round().max(9.0) as usize;
        for (i, c) in surviving.iter().enumerate() {
            if accounted[i] {
                continue;
            }
            let near_border = border_indices
                .iter()
                .any(|&bi| bboxes_near(c, surviving[bi], fringe_pad, fringe_pad));
            if near_border
                && (c.strong_px == 0 || c.area <= max_fringe_area)
                && component_is_achromatic(ctx, c)
            {
                accounted[i] = true;
            }
        }
    }

    // 2. Achromatic margin punch holes (including on yellowed paper) and tiny rim ringing specks.
    let mut hole_indices = Vec::new();
    for (i, c) in surviving.iter().enumerate() {
        if !accounted[i] && is_achromatic_margin_hole(ctx, c) {
            hole_indices.push(i);
        }
    }
    if ctx.existing_holes + hole_indices.len() <= 6 {
        for &hi in &hole_indices {
            accounted[hi] = true;
        }
        if !hole_indices.is_empty() {
            let rim_pad = (8.0 * ctx.dpi_scale).round().max(6.0) as usize;
            let max_rim_dim = (5.0 * ctx.dpi_scale).round().max(4.0) as usize;
            let max_rim_area = (12.0 * scale2).round().max(9.0) as usize;
            for (i, c) in surviving.iter().enumerate() {
                if accounted[i] {
                    continue;
                }
                let near_hole = hole_indices
                    .iter()
                    .any(|&hi| bboxes_near(c, surviving[hi], rim_pad, rim_pad));
                if near_hole
                    && c.width() <= max_rim_dim
                    && c.height() <= max_rim_dim
                    && c.area <= max_rim_area
                    && component_is_achromatic(ctx, c)
                {
                    accounted[i] = true;
                }
            }
        }
    }

    // 3. Any remaining components must be scattered, small, neutral dust dots (not a line/stroke).
    let dots: Vec<&Component> = surviving
        .iter()
        .enumerate()
        .filter(|(i, _)| !accounted[*i])
        .map(|(_, c)| *c)
        .collect();
    if dots.is_empty() {
        return true;
    }
    if dots.len() > 80 {
        return false;
    }

    let max_dot_dim = (8.0 * ctx.dpi_scale).round().max(6.0) as usize;
    let max_dot_area = (36.0 * scale2).round().max(24.0) as usize;
    let max_total_dot_area = ((1200.0 * scale2) as usize)
        .min((((ctx.w * ctx.h) as f32) * 0.002) as usize);

    let mut dot_area = 0usize;
    for d in &dots {
        if d.width() > max_dot_dim || d.height() > max_dot_dim || d.area > max_dot_area {
            return false;
        }
        if !component_is_achromatic(ctx, d) {
            return false;
        }
        dot_area += d.area;
        if dot_area > max_total_dot_area {
            return false;
        }
    }

    !has_aligned_line_or_cluster(&dots, ctx.dpi_scale)
}

pub fn detect_blank_pages<F>(
    doc_id: &str,
    rev: u64,
    bytes: Arc<Vec<u8>>,
    password: Option<String>,
    page_count: usize,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> PdfResult<Vec<BlankPage>>
where
    F: FnMut(BlankPagesProgress),
{
    if page_count == 0 {
        return Ok(Vec::new());
    }

    let mut found = Vec::new();
    for page_index in 0..page_count {
        if cancel.load(Ordering::Relaxed) {
            return Err(PdfError::Other("cancelled".into()));
        }
        on_progress(BlankPagesProgress {
            done: page_index,
            total: page_count,
            page_index,
        });

        let inspection = with_cached_doc(
            doc_id,
            rev,
            || Ok((Arc::clone(&bytes), password.clone())),
            |api, doc| inspect_page_pdfium(api, doc, page_index),
        )?;

        if cancel.load(Ordering::Relaxed) {
            return Err(PdfError::Other("cancelled".into()));
        }

        if let PageInspection::Rendered {
            w,
            h,
            dpi_eff,
            bgra,
            all_non_ocr_text_chars,
        } = inspection
        {
            if let Some(kind) =
                classify_rendered_page(w, h, dpi_eff, &bgra, all_non_ocr_text_chars)
            {
                found.push(BlankPage { page_index, kind });
            }
        }
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(PdfError::Other("cancelled".into()));
    }

    on_progress(BlankPagesProgress {
        done: page_count,
        total: page_count,
        page_index: page_count.saturating_sub(1),
    });

    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{BlankPageKind, CreateAnnotationReq};
    use crate::DocumentManager;
    use image::{ImageBuffer, Rgb, RgbImage};
    use lopdf::{dictionary, Document, Object, Stream};
    use std::sync::atomic::Ordering;

    /// Deterministic xorshift64 PRNG so every test variant is reproducible across runs.
    struct Rng(u64);
    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed ^ 0x9E37_79B9_7F4A_7C15)
        }
        fn next_u64(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn range_i32(&mut self, lo: i32, hi: i32) -> i32 {
            let span = (hi - lo + 1).max(1) as u64;
            lo + (self.next_u64() % span) as i32
        }
        fn range_u32(&mut self, lo: u32, hi: u32) -> u32 {
            let span = (hi - lo + 1).max(1) as u64;
            lo + (self.next_u64() % span) as u32
        }
        fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
            let u = (self.next_u64() >> 11) as f32 / ((1u64 << 53) as f32);
            lo + u * (hi - lo)
        }
    }

    /// Build a single-page PDF embedding a raw uncompressed RGB raster covering the whole page.
    fn pdf_from_rgb_image(img: &RgbImage, page_w: f32, page_h: f32, rotate: i64) -> Vec<u8> {
        let (w, h) = img.dimensions();
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let img_stream = Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => w as i64,
                "Height" => h as i64,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8i64,
            },
            img.as_raw().clone(),
        );
        let img_id = doc.add_object(img_stream);
        let content_str = format!("q {page_w:.2} 0 0 {page_h:.2} 0 0 cm /Im0 Do Q\n");
        let content_id = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            content_str.into_bytes(),
        ));
        let mut page_dict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Im0" => img_id },
            },
            "Contents" => content_id,
        };
        if rotate != 0 {
            page_dict.set(b"Rotate", rotate);
        }
        let page_id = doc.add_object(page_dict);
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1i64,
            }),
        );
        let root_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set(b"Root", root_id);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    /// Build a single-page PDF with raw PDF content stream operators and optional extras.
    fn pdf_from_content(
        content: &str,
        page_w: f32,
        page_h: f32,
        rotate: i64,
        with_widget: bool,
        with_link_only: bool,
    ) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let content_id = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            content.as_bytes().to_vec(),
        ));
        let page_id = doc.new_object_id();
        let mut annots: Vec<Object> = Vec::new();
        let mut acroform_id = None;
        if with_widget {
            let wid = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Tx",
                "T" => Object::string_literal("Field1"),
                "Rect" => vec![72.into(), 700.into(), 250.into(), 724.into()],
                "P" => page_id,
            });
            annots.push(wid.into());
            acroform_id = Some(doc.add_object(dictionary! {
                "Fields" => vec![wid.into()],
            }));
        }
        if with_link_only {
            let lid = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Link",
                "Rect" => vec![50.into(), 50.into(), 200.into(), 80.into()],
                "Border" => vec![0.into(), 0.into(), 0.into()],
            });
            let pop = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Popup",
                "Rect" => vec![50.into(), 50.into(), 150.into(), 120.into()],
            });
            annots.push(lid.into());
            annots.push(pop.into());
        }
        let mut page_dict = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), page_w.into(), page_h.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font_id },
            },
            "Contents" => content_id,
        };
        if rotate != 0 {
            page_dict.set(b"Rotate", rotate);
        }
        if !annots.is_empty() {
            page_dict.set(b"Annots", annots);
        }
        doc.objects.insert(page_id, Object::Dictionary(page_dict));
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1i64,
            }),
        );
        let mut catalog = dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        };
        if let Some(af) = acroform_id {
            catalog.set(b"AcroForm", af);
        }
        let root_id = doc.add_object(catalog);
        doc.trailer.set(b"Root", root_id);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn classify_single_pdf(bytes: Vec<u8>) -> Option<BlankPageKind> {
        let mgr = DocumentManager::new();
        let info = mgr.open_bytes("test.pdf", bytes).expect("open test pdf");
        let cancel = AtomicBool::new(false);
        let res = mgr
            .detect_blank_pages(&info.doc_id, &cancel, |_| {})
            .expect("detect_blank_pages");
        res.into_iter().find(|b| b.page_index == 0).map(|b| b.kind)
    }

    fn make_paper_img(
        w: u32,
        h: u32,
        base: [u8; 3],
        grad_x: f32,
        grad_y: f32,
        noise_amp: i32,
        rng: &mut Rng,
    ) -> RgbImage {
        ImageBuffer::from_fn(w, h, |x, y| {
            let fx = x as f32 / w.max(1) as f32 - 0.5;
            let fy = y as f32 / h.max(1) as f32 - 0.5;
            let g = fx * grad_x + fy * grad_y;
            let n = if noise_amp > 0 {
                (rng.range_i32(-noise_amp, noise_amp) + rng.range_i32(-noise_amp, noise_amp)) / 2
            } else {
                0
            };
            let ch = |c: u8| (c as f32 + g + n as f32).round().clamp(0.0, 255.0) as u8;
            Rgb([ch(base[0]), ch(base[1]), ch(base[2])])
        })
    }

    fn draw_disk(img: &mut RgbImage, cx: i32, cy: i32, r: i32, color: [u8; 3]) {
        let (w, h) = (img.width() as i32, img.height() as i32);
        for y in (cy - r).max(0)..=(cy + r).min(h - 1) {
            for x in (cx - r).max(0)..=(cx + r).min(w - 1) {
                let dx = x - cx;
                let dy = y - cy;
                if dx * dx + dy * dy <= r * r {
                    img.put_pixel(x as u32, y as u32, Rgb(color));
                }
            }
        }
    }

    fn draw_ring(img: &mut RgbImage, cx: i32, cy: i32, r: i32, thickness: i32, color: [u8; 3]) {
        let (w, h) = (img.width() as i32, img.height() as i32);
        let r_in = (r - thickness).max(0);
        for y in (cy - r).max(0)..=(cy + r).min(h - 1) {
            for x in (cx - r).max(0)..=(cx + r).min(w - 1) {
                let dx = x - cx;
                let dy = y - cy;
                let d2 = dx * dx + dy * dy;
                if d2 <= r * r && d2 >= r_in * r_in {
                    img.put_pixel(x as u32, y as u32, Rgb(color));
                }
            }
        }
    }

    fn draw_thick_line(
        img: &mut RgbImage,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        radius: i32,
        color: [u8; 3],
    ) {
        let steps = ((x1 - x0).hypot(y1 - y0).ceil() as i32).max(1);
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let x = (x0 + (x1 - x0) * t).round() as i32;
            let y = (y0 + (y1 - y0) * t).round() as i32;
            draw_disk(img, x, y, radius, color);
        }
    }

    #[test]
    fn blank_pure_white_variants() {
        for (w, h) in [(595.28, 841.89), (841.89, 595.28), (612.0, 792.0), (841.89, 1190.55)] {
            let pdf = pdf_from_content("", w, h, 0, false, false);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Blank),
                "pure white {w}x{h} must be Blank"
            );
        }
    }

    #[test]
    fn blank_gray_and_yellow_paper_variants() {
        let mut rng = Rng::new(1001);
        let palettes = [
            [220, 220, 220],
            [188, 190, 192],
            [244, 236, 206],
            [232, 218, 178],
            [208, 204, 196],
        ];
        for (i, base) in palettes.iter().enumerate() {
            let gx = rng.range_f32(-14.0, 14.0);
            let gy = rng.range_f32(-14.0, 14.0);
            let noise = rng.range_i32(2, 6);
            let img = make_paper_img(827, 1169, *base, gx, gy, noise, &mut rng);
            let pdf = pdf_from_rgb_image(&img, 595.28, 841.89, 0);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Blank),
                "gray/yellow paper variant {i} ({base:?}, noise={noise}) must be Blank"
            );
        }
    }

    #[test]
    fn blank_dust_specks_variants() {
        let mut rng = Rng::new(2002);
        for v in 0..4 {
            let base = if v % 2 == 0 { [248, 246, 240] } else { [215, 215, 215] };
            let mut img = make_paper_img(827, 1169, base, 6.0, -5.0, 3, &mut rng);
            let speck_count = rng.range_u32(12, 35);
            for _ in 0..speck_count {
                let sx = rng.range_u32(20, 800);
                let sy = rng.range_u32(20, 1140);
                let sz = rng.range_u32(1, 2);
                let dark = rng.range_u32(20, 90) as u8;
                for dy in 0..sz {
                    for dx in 0..sz {
                        img.put_pixel(sx + dx, sy + dy, Rgb([dark, dark, dark]));
                    }
                }
            }
            let pdf = pdf_from_rgb_image(&img, 595.28, 841.89, 0);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Blank),
                "dust specks variant {v} ({speck_count} specks) must be Blank"
            );
        }
    }

    #[test]
    fn blank_edge_shadows_and_black_borders_variants() {
        let mut rng = Rng::new(3003);
        for v in 0..5 {
            let mut img = make_paper_img(827, 1169, [240, 236, 224], 5.0, 5.0, 3, &mut rng);
            match v {
                0 => {
                    // Solid black left border
                    let bw = rng.range_u32(14, 34);
                    for y in 0..1169 {
                        for x in 0..bw {
                            img.put_pixel(x, y, Rgb([18, 18, 20]));
                        }
                    }
                }
                1 => {
                    // 4-sided scanner border
                    let bw = rng.range_u32(10, 24);
                    for y in 0..1169 {
                        for x in 0..827 {
                            if x < bw || x >= 827 - bw || y < bw || y >= 1169 - bw {
                                img.put_pixel(x, y, Rgb([25, 25, 28]));
                            }
                        }
                    }
                }
                2 => {
                    // Smooth gradient spine shadow on left edge
                    let sw = rng.range_u32(35, 65);
                    for y in 0..1169 {
                        for x in 0..sw {
                            let t = x as f32 / sw as f32;
                            let p = img.get_pixel(x, y);
                            let factor = 0.45 + 0.55 * t;
                            img.put_pixel(
                                x,
                                y,
                                Rgb([
                                    (p[0] as f32 * factor) as u8,
                                    (p[1] as f32 * factor) as u8,
                                    (p[2] as f32 * factor) as u8,
                                ]),
                            );
                        }
                    }
                }
                3 => {
                    // Tapered skewed dark border along right edge
                    for y in 0..1169 {
                        let bw = ((y as f32 / 1169.0) * 28.0) as u32;
                        for x in (827 - bw)..827 {
                            img.put_pixel(x, y, Rgb([30, 30, 32]));
                        }
                    }
                }
                _ => {
                    // Corner dog-ear dark triangle shadow
                    let sz = rng.range_u32(28, 48);
                    for y in 0..sz {
                        for x in 0..(sz - y) {
                            img.put_pixel(x, y, Rgb([45, 45, 48]));
                        }
                    }
                }
            }
            let pdf = pdf_from_rgb_image(&img, 595.28, 841.89, 0);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Blank),
                "edge shadow/border variant {v} must be Blank"
            );
        }
    }

    #[test]
    fn blank_punch_holes_variants() {
        let mut rng = Rng::new(4004);
        for v in 0..4 {
            let mut img = make_paper_img(827, 1169, [238, 235, 228], 4.0, -4.0, 3, &mut rng);
            let r = rng.range_i32(11, 16);
            let shade = rng.range_u32(25, 65) as u8;
            match v {
                0 => {
                    // 2-hole punch along left edge
                    let cx = rng.range_i32(36, 54);
                    draw_disk(&mut img, cx, 420, r, [shade, shade, shade]);
                    draw_disk(&mut img, cx, 740, r, [shade, shade, shade]);
                }
                1 => {
                    // 3-hole punch along left edge
                    let cx = rng.range_i32(38, 52);
                    for cy in [240, 585, 930] {
                        draw_disk(&mut img, cx, cy, r, [shade, shade, shade]);
                    }
                }
                2 => {
                    // 2-hole punch along top edge
                    let cy = rng.range_i32(36, 52);
                    draw_disk(&mut img, 270, cy, r, [shade, shade, shade]);
                    draw_disk(&mut img, 555, cy, r, [shade, shade, shade]);
                }
                _ => {
                    // 2-hole punch along right edge + dust
                    let cx = 827 - rng.range_i32(38, 54);
                    draw_disk(&mut img, cx, 410, r, [shade, shade, shade]);
                    draw_disk(&mut img, cx, 750, r, [shade, shade, shade]);
                    img.put_pixel(400, 500, Rgb([40, 40, 40]));
                    img.put_pixel(401, 500, Rgb([40, 40, 40]));
                }
            }
            let pdf = pdf_from_rgb_image(&img, 595.28, 841.89, 0);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Blank),
                "punch holes variant {v} must be Blank"
            );
        }
    }

    #[test]
    fn nearly_page_number_only_variants() {
        let mut rng = Rng::new(5005);
        let samples = ["1", "12", "- 5 -", "Page 4", "23"];
        for (i, label) in samples.iter().enumerate() {
            let x = if i % 2 == 0 {
                rng.range_f32(270.0, 310.0)
            } else {
                rng.range_f32(510.0, 545.0)
            };
            let y = if i % 3 == 0 {
                rng.range_f32(795.0, 818.0) // top margin
            } else {
                rng.range_f32(24.0, 48.0) // bottom margin
            };
            let content = format!("BT /F1 10 Tf {x:.1} {y:.1} Td ({label}) Tj ET\n");
            let pdf = pdf_from_content(&content, 595.28, 841.89, 0, false, false);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Nearly),
                "page number only variant {i} ('{label}') must be Nearly (never Blank)"
            );
        }
    }

    #[test]
    fn not_blank_single_8pt_text_line_including_near_edge() {
        let mut rng = Rng::new(6006);
        let cases = [
            // Body 8pt lines (< 20 non-ws chars so image path is exercised too!)
            ("Note: see annex.", 72.0, 520.0),
            ("Short 8pt line", 140.0, 310.0),
            // Very close to top edge (chữ sát mép giấy!)
            ("Top edge note", 60.0, 832.0),
            // Very close to left edge
            ("Left edge text", 3.0, 400.0),
            // >= 20 non-ws chars (fast path)
            ("This single 8pt line has more than twenty non-space characters.", 72.0, 700.0),
        ];
        for (i, (txt, x, y)) in cases.iter().enumerate() {
            let dx = rng.range_f32(0.0, 4.0);
            let content = format!("BT /F1 8 Tf {:.1} {:.1} Td ({txt}) Tj ET\n", x + dx, y);
            let pdf = pdf_from_content(&content, 595.28, 841.89, 0, false, false);
            let res = classify_single_pdf(pdf);
            assert_ne!(
                res,
                Some(BlankPageKind::Blank),
                "8pt text line variant {i} ('{txt}') must NEVER be Blank (got {res:?})"
            );
        }
    }

    #[test]
    fn not_blank_faint_signature_and_pencil_variants() {
        let mut rng = Rng::new(7007);
        for v in 0..4 {
            let base = if v % 2 == 0 { [252, 252, 250] } else { [236, 232, 222] };
            let mut img = make_paper_img(827, 1169, base, 4.0, 4.0, 2, &mut rng);
            let color = match v {
                0 => [185, 200, 240], // light blue ballpoint on white
                1 => [165, 180, 215], // light blue ballpoint on cream
                2 => [212, 212, 210], // light pencil on white
                _ => [198, 195, 188], // faint pencil on cream
            };
            let ox = rng.range_f32(250.0, 480.0);
            let oy = rng.range_f32(600.0, 920.0);
            let mut px = ox;
            let mut py = oy;
            for step in 1..=14 {
                let nx = ox + step as f32 * 9.0;
                let ny = oy + ((step as f32 * 1.1).sin() * 14.0);
                draw_thick_line(&mut img, px, py, nx, ny, 1, color);
                px = nx;
                py = ny;
            }
            let pdf = pdf_from_rgb_image(&img, 595.28, 841.89, 0);
            let res = classify_single_pdf(pdf);
            assert_ne!(
                res,
                Some(BlankPageKind::Blank),
                "faint signature/pencil variant {v} must NEVER be Blank (got {res:?})"
            );
        }
    }

    #[test]
    fn not_blank_faint_red_stamp_variants() {
        let mut rng = Rng::new(8008);
        for v in 0..4 {
            let (base, stamp_col) = match v {
                0 => ([255, 255, 255], [248, 210, 210]), // very faint red on white
                1 => ([240, 232, 202], [244, 198, 182]), // faint red on yellow paper
                2 => ([214, 214, 214], [238, 202, 202]), // isoluminant red on gray paper
                _ => ([246, 244, 238], [242, 196, 196]), // faint red near margin
            };
            let mut img = make_paper_img(827, 1169, base, 3.0, -3.0, 2, &mut rng);
            let cx = if v == 3 { 740 } else { rng.range_i32(260, 560) };
            let cy = rng.range_i32(420, 880);
            draw_ring(&mut img, cx, cy, 48, 4, stamp_col);
            draw_ring(&mut img, cx, cy, 34, 2, stamp_col);
            let pdf = pdf_from_rgb_image(&img, 595.28, 841.89, 0);
            let res = classify_single_pdf(pdf);
            assert_ne!(
                res,
                Some(BlankPageKind::Blank),
                "faint red stamp variant {v} must NEVER be Blank (got {res:?})"
            );
        }
    }

    #[test]
    fn not_blank_empty_table_and_frame_variants() {
        let mut rng = Rng::new(9009);
        for v in 0..4 {
            let gray = rng.range_f32(0.0, 0.72);
            let lw = rng.range_f32(0.6, 1.5);
            let content = if v < 2 {
                // Empty 3x4 table grid
                let mut s = format!("q {gray:.2} G {lw:.2} w ");
                for r in 0..=4 {
                    let y = 300.0 + r as f32 * 60.0;
                    s.push_str(&format!("72 {y:.1} m 520 {y:.1} l S "));
                }
                for c in 0..=3 {
                    let x = 72.0 + c as f32 * 149.3;
                    s.push_str(&format!("{x:.1} 300 m {x:.1} 540 l S "));
                }
                s.push_str("Q\n");
                s
            } else {
                // Single empty frame rectangle
                let m = if v == 2 { 40.0 } else { 10.0 };
                format!(
                    "q {gray:.2} G {lw:.2} w {m:.1} {m:.1} {:.1} {:.1} re S Q\n",
                    595.28 - 2.0 * m,
                    841.89 - 2.0 * m
                )
            };
            let pdf = pdf_from_content(&content, 595.28, 841.89, 0, false, false);
            let res = classify_single_pdf(pdf);
            assert_ne!(
                res,
                Some(BlankPageKind::Blank),
                "empty table/frame variant {v} must NEVER be Blank (got {res:?})"
            );
        }
    }

    #[test]
    fn nearly_white_text_on_white_background_variants() {
        let samples = [
            "BT 1 1 1 rg /F1 12 Tf 72 720 Td (Short white) Tj ET\n",
            "BT 1 1 1 rg /F1 12 Tf 72 720 Td (This white text has more than twenty non-whitespace characters on white.) Tj ET\n",
            "q 0.96 0.94 0.86 rg 0 0 595 842 re f Q BT 0.96 0.94 0.86 rg /F1 12 Tf 72 700 Td (Same color as cream paper background text) Tj ET\n",
        ];
        for (i, content) in samples.iter().enumerate() {
            let rot = if i == 2 { 90 } else { 0 };
            let pdf = pdf_from_content(content, 595.28, 841.89, rot, false, false);
            assert_eq!(
                classify_single_pdf(pdf),
                Some(BlankPageKind::Nearly),
                "white/same-color text variant {i} must be Nearly (never Blank)"
            );
        }
    }

    #[test]
    fn blank_hidden_ocr_layer_variants() {
        let ocr_text = "BT 3 Tr /F1 12 Tf 72 720 Td (Hidden OCR text layer with more than thirty non-whitespace characters) Tj ET\n";
        let pdf_white = pdf_from_content(ocr_text, 595.28, 841.89, 0, false, false);
        assert_eq!(
            classify_single_pdf(pdf_white),
            Some(BlankPageKind::Blank),
            "hidden OCR (render mode 3) on pure white page must be Blank"
        );

        let ocr_on_gray = format!("q 0.85 0.85 0.85 rg 0 0 595 842 re f Q\n{ocr_text}");
        let pdf_gray = pdf_from_content(&ocr_on_gray, 595.28, 841.89, 0, false, false);
        assert_eq!(
            classify_single_pdf(pdf_gray),
            Some(BlankPageKind::Blank),
            "hidden OCR (render mode 3) on uniform gray page must be Blank"
        );
    }

    #[test]
    fn annotations_and_form_fields_excluded_while_link_popup_ignored() {
        // Blank page with Widget form field -> NOT in blank/nearly list
        let pdf_widget = pdf_from_content("", 595.28, 841.89, 0, true, false);
        assert_eq!(
            classify_single_pdf(pdf_widget),
            None,
            "page with form widget must not be listed as blank"
        );

        // Blank page with only /Link and /Popup -> still Blank!
        let pdf_link = pdf_from_content("", 595.28, 841.89, 0, false, true);
        assert_eq!(
            classify_single_pdf(pdf_link),
            Some(BlankPageKind::Blank),
            "page with only /Link and /Popup annotations must still be Blank"
        );

        // Blank page with sticky note annotation -> NOT in blank/nearly list
        let mgr = DocumentManager::new();
        let blank = mgr.create_blank_pdf(595.28, 841.89).unwrap();
        mgr.add_page_annotation(
            &blank.doc_id,
            0,
            &CreateAnnotationReq::Note {
                x: 0.3,
                y: 0.3,
                contents: "Check this page".into(),
                color_rgba: [255, 220, 0, 255],
            },
        )
        .expect("add note");
        let cancel = AtomicBool::new(false);
        let res = mgr
            .detect_blank_pages(&blank.doc_id, &cancel, |_| {})
            .unwrap();
        assert!(
            res.is_empty(),
            "page with sticky note annotation must not be listed as blank: {res:?}"
        );
    }

    #[test]
    fn rotated_90_deg_blank_and_content_variants() {
        let mut rng = Rng::new(11011);
        // Rotated 90° blank page with border + punch holes -> Blank
        let mut img = make_paper_img(827, 1169, [232, 228, 218], 5.0, -5.0, 3, &mut rng);
        for y in 0..1169 {
            for x in 0..20 {
                img.put_pixel(x, y, Rgb([22, 22, 24]));
            }
        }
        draw_disk(&mut img, 48, 420, 14, [35, 35, 35]);
        draw_disk(&mut img, 48, 740, 14, [35, 35, 35]);
        let pdf_rot_blank = pdf_from_rgb_image(&img, 595.28, 841.89, 90);
        assert_eq!(
            classify_single_pdf(pdf_rot_blank),
            Some(BlankPageKind::Blank),
            "90° rotated blank scan with border & punch holes must be Blank"
        );

        // Rotated 90° page with 8pt text -> NOT Blank
        let pdf_rot_text = pdf_from_content(
            "BT /F1 8 Tf 80 400 Td (Rotated 90 note) Tj ET\n",
            595.28,
            841.89,
            90,
            false,
            false,
        );
        assert_ne!(
            classify_single_pdf(pdf_rot_text),
            Some(BlankPageKind::Blank),
            "90° rotated page with 8pt text must NEVER be Blank"
        );
    }

    #[test]
    fn nearly_bleed_through_and_large_spots_variants() {
        let mut rng = Rng::new(12012);
        // Variant A: faint ghost bleed-through block
        let mut img_bleed = make_paper_img(827, 1169, [246, 244, 238], 3.0, -3.0, 1, &mut rng);
        for row in 0..6 {
            let y0 = 260 + row * 38;
            for y in y0..(y0 + 10) {
                for x in 180..620 {
                    if (x / 18 + row) % 3 != 0 {
                        let p = img_bleed.get_pixel(x, y);
                        img_bleed.put_pixel(
                            x,
                            y,
                            Rgb([
                                p[0].saturating_sub(16),
                                p[1].saturating_sub(16),
                                p[2].saturating_sub(16),
                            ]),
                        );
                    }
                }
            }
        }
        assert_eq!(
            classify_single_pdf(pdf_from_rgb_image(&img_bleed, 595.28, 841.89, 0)),
            Some(BlankPageKind::Nearly),
            "faint bleed-through must be Nearly"
        );

        // Variant B: a few larger ink spots in interior
        let mut img_spots = make_paper_img(827, 1169, [248, 248, 246], 2.0, 2.0, 2, &mut rng);
        draw_disk(&mut img_spots, 380, 520, 6, [60, 60, 60]);
        draw_disk(&mut img_spots, 510, 680, 5, [70, 70, 70]);
        assert_eq!(
            classify_single_pdf(pdf_from_rgb_image(&img_spots, 595.28, 841.89, 0)),
            Some(BlankPageKind::Nearly),
            "a few larger interior spots must be Nearly"
        );
    }

    #[test]
    fn large_500_page_progress_cancel_and_session_not_locked() {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let text_content_id = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 12 Tf 72 720 Td (This is a normal document page with plenty of visible text.) Tj ET\n"
                .to_vec(),
        ));
        let empty_content_id = doc.add_object(Stream::new(lopdf::Dictionary::new(), Vec::new()));
        let pnum_content_id = doc.add_object(Stream::new(
            lopdf::Dictionary::new(),
            b"BT /F1 10 Tf 290 32 Td (42) Tj ET\n".to_vec(),
        ));

        let blank_indices = [5usize, 120, 250, 399, 499];
        let nearly_indices = [41usize, 300];
        let mut kids = Vec::with_capacity(500);
        for i in 0..500usize {
            let cid = if blank_indices.contains(&i) {
                empty_content_id
            } else if nearly_indices.contains(&i) {
                pnum_content_id
            } else {
                text_content_id
            };
            let pid = doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                "Contents" => cid,
            });
            kids.push(pid.into());
        }
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => kids,
                "Count" => 500i64,
            }),
        );
        let root_id = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        doc.trailer.set(b"Root", root_id);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();

        let mgr = Arc::new(DocumentManager::new());
        let info = mgr.open_bytes("big500.pdf", bytes).expect("open 500-page pdf");
        assert_eq!(info.page_count, 500);

        // Full run: verifies progress, exact detection, and that session lock is free during callback
        let cancel = AtomicBool::new(false);
        let mut progress_count = 0usize;
        let mut last_done = 0usize;
        let found = mgr
            .detect_blank_pages(&info.doc_id, &cancel, |p| {
                assert_eq!(p.total, 500);
                assert!(p.done >= last_done);
                last_done = p.done;
                progress_count += 1;
                if progress_count == 10 {
                    // Must NOT deadlock: session lock is released during scan
                    let check = mgr.get_doc_info(&info.doc_id).expect("session must be unlocked");
                    assert_eq!(check.page_count, 500);
                }
            })
            .expect("detect 500 pages");

        assert!(progress_count >= 500, "expected progress per page, got {progress_count}");
        assert_eq!(last_done, 500);
        let got_blank: Vec<usize> = found
            .iter()
            .filter(|b| b.kind == BlankPageKind::Blank)
            .map(|b| b.page_index)
            .collect();
        let got_nearly: Vec<usize> = found
            .iter()
            .filter(|b| b.kind == BlankPageKind::Nearly)
            .map(|b| b.page_index)
            .collect();
        assert_eq!(got_blank, blank_indices);
        assert_eq!(got_nearly, nearly_indices);

        // Cancellation test: cancel at page 25 -> stops promptly with error
        let cancel2 = AtomicBool::new(false);
        let mut seen = 0usize;
        let cancelled = mgr.detect_blank_pages(&info.doc_id, &cancel2, |p| {
            seen += 1;
            if p.done >= 25 {
                cancel2.store(true, Ordering::Relaxed);
            }
        });
        assert!(cancelled.is_err(), "cancelled scan must return Err");
        assert!(seen < 100, "cancelled scan should stop early, saw {seen} updates");
    }

    #[test]
    fn nearly_heavy_scattered_dust_specks_variants() {
        let mut rng = Rng::new(13013);
        let papers = [
            [252u8, 252, 252],
            [225, 225, 224],
            [246, 238, 214],
            [236, 243, 246],
        ];
        // 12..40 scattered dark round dust dots (radius ~2 px at 100 dpi, matching <= 1.6 px at 150 dpi + blur)
        // must never be dropped as content; they enter `nearly` (and heavier ones stay `nearly`, not `blank`).
        for (v, &base) in papers.iter().enumerate() {
            let mut img = make_paper_img(827, 1169, base, 4.0, -4.0, 2, &mut rng);
            let n_dots = 14 + v * 8; // 14, 22, 30, 38 dots
            for _ in 0..n_dots {
                let cx = rng.range_i32(25, 800);
                let cy = rng.range_i32(25, 1140);
                let r = rng.range_i32(2, 3);
                let g = rng.range_i32(55, 115) as u8;
                draw_disk(&mut img, cx, cy, r, [g, g, g]);
            }
            let res = classify_single_pdf(pdf_from_rgb_image(&img, 595.28, 841.89, 0));
            assert_eq!(
                res,
                Some(BlankPageKind::Nearly),
                "heavy scattered dust variant {v} ({n_dots} dots) must be Nearly (got {res:?})"
            );
        }

        // Negative guard: same-sized dots arranged in a horizontal or vertical line (dotted rule / text)
        // must NOT be classified as Blank or Nearly.
        let mut img_h = make_paper_img(827, 1169, [252, 252, 252], 2.0, 2.0, 1, &mut rng);
        for i in 0..10 {
            draw_disk(&mut img_h, 180 + i * 16, 460, 2, [55, 55, 55]);
        }
        assert_eq!(
            classify_single_pdf(pdf_from_rgb_image(&img_h, 595.28, 841.89, 0)),
            None,
            "horizontally aligned dots (dotted line) must not be Blank or Nearly"
        );

        let mut img_v = make_paper_img(827, 1169, [252, 252, 252], 2.0, 2.0, 1, &mut rng);
        for i in 0..10 {
            draw_disk(&mut img_v, 220, 300 + i * 16, 2, [55, 55, 55]);
        }
        assert_eq!(
            classify_single_pdf(pdf_from_rgb_image(&img_v, 595.28, 841.89, 0)),
            None,
            "vertically aligned dots must not be Blank or Nearly"
        );
    }

    #[test]
    fn nearly_yellow_paper_black_border_and_punch_holes_with_ringing() {
        let mut rng = Rng::new(14014);
        let yellow = [246u8, 238, 214];

        // 1. Yellowed paper with solid black scanner border on left edge -> at least Nearly, never dropped
        let mut img_border = make_paper_img(827, 1169, yellow, 3.0, -3.0, 2, &mut rng);
        for y in 0..1169 {
            for x in 0..18 {
                img_border.put_pixel(x, y, Rgb([26, 26, 26]));
            }
        }
        let res_border = classify_single_pdf(pdf_from_rgb_image(&img_border, 595.28, 841.89, 0));
        assert!(
            matches!(res_border, Some(BlankPageKind::Blank | BlankPageKind::Nearly)),
            "yellowed paper with black edge border must be Blank or Nearly (got {res_border:?})"
        );

        // 2. Yellowed paper with two margin punch holes + tiny rim ringing speck -> at least Nearly
        let mut img_holes = make_paper_img(827, 1169, yellow, 3.0, -3.0, 2, &mut rng);
        draw_disk(&mut img_holes, 47, 428, 12, [60, 60, 60]);
        draw_disk(&mut img_holes, 47, 742, 12, [60, 60, 60]);
        draw_disk(&mut img_holes, 31, 434, 1, [90, 90, 90]);
        let res_holes = classify_single_pdf(pdf_from_rgb_image(&img_holes, 595.28, 841.89, 0));
        assert!(
            matches!(res_holes, Some(BlankPageKind::Blank | BlankPageKind::Nearly)),
            "yellowed paper with punch holes and rim speck must be Blank or Nearly (got {res_holes:?})"
        );

        // 3. Negative guard: yellowed paper with punch holes AND a faint red stamp -> clear content (None)
        let mut img_content = img_holes.clone();
        draw_ring(&mut img_content, 440, 620, 44, 3, [235, 182, 168]);
        assert_eq!(
            classify_single_pdf(pdf_from_rgb_image(&img_content, 595.28, 841.89, 0)),
            None,
            "yellowed paper with punch holes + faint red stamp must stay excluded (None)"
        );
    }
}
