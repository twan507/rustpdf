//! Print-like restoration of scanned pages.
//!
//! A scanned page (one large raster drawn over the page, no visible text) is rebuilt as
//! two layers drawn into the image's own unit square:
//! * a 600 dpi bilevel text layer (CCITT G4 `/ImageMask`, painted black) so glyph edges
//!   stay crisp at any zoom, and
//! * an optional 300 dpi background (JPEG) holding coloured ink (stamps, signatures) and
//!   light-grey elements; omitted when the page is pure black-on-white.
//!
//! Geometry (text orientation, deskew and a smooth per-region dewarp field) is measured on a
//! 300 dpi working copy and then applied in a single resampling pass straight from the
//! source pixels, so text is resampled only once.
//!
//! The original image XObject is replaced in place by a Form XObject with `/BBox [0 0 1 1]`,
//! so the page content stream, rotation, crop box and any invisible OCR text are untouched.

use crate::compress::{
    collect_page_xobjects, decode_image_stream, has_non_default_decode, resolve_colorspace,
    DecodedPixels, MAX_DECOMPRESS_BYTES,
};
use crate::types::{PdfError, PdfResult, ScanCleanOptions, ScanCleanPageReport, ScanPageInfo};
use image::{GrayImage, ImageBuffer, Luma, Rgb, RgbImage};
use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

const WORK_DPI: f32 = 300.0;
const MIN_SCAN_PIXELS: i64 = 1_000_000;
const MIN_SCAN_DPI: f32 = 100.0;

// ───────────────────────────── detection ─────────────────────────────

/// A page whose visible content is a single raster image.
#[derive(Debug, Clone)]
pub(crate) struct ScanCandidate {
    pub page_index: usize,
    pub image_id: ObjectId,
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
    /// Clockwise quarter turns from image pixel orientation to on-screen orientation.
    pub display_quarter_turns: u32,
    /// True when the page has anything overlaid on the scan image (hidden OCR text, annotations,
    /// form fields, or vector drawings), so geometry must not shift.
    pub has_overlays: bool,
}

fn inherited_attr<'a>(doc: &'a Document, page_id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut cur = doc.get_dictionary(page_id).ok()?;
    for _ in 0..32 {
        if let Ok(v) = cur.get(key) {
            return Some(v);
        }
        let parent = cur.get(b"Parent").ok()?.as_reference().ok()?;
        cur = doc.get_dictionary(parent).ok()?;
    }
    None
}

fn num(o: &Object) -> Option<f32> {
    match o {
        Object::Integer(i) => Some(*i as f32),
        Object::Real(r) => Some(*r),
        _ => None,
    }
}

fn page_box_pt(doc: &Document, page_id: ObjectId) -> (f32, f32) {
    let arr = inherited_attr(doc, page_id, b"MediaBox")
        .and_then(|o| match o {
            Object::Reference(id) => doc.get_object(*id).ok(),
            other => Some(other),
        })
        .and_then(|o| o.as_array().ok())
        .map(|a| a.iter().filter_map(num).collect::<Vec<f32>>())
        .unwrap_or_default();
    if arr.len() == 4 {
        ((arr[2] - arr[0]).abs(), (arr[3] - arr[1]).abs())
    } else {
        (612.0, 792.0)
    }
}

fn page_rotation(doc: &Document, page_id: ObjectId) -> i64 {
    inherited_attr(doc, page_id, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360)
}

fn page_has_visible_text(ops: &Content) -> bool {
    let mut render_mode = 0i64;
    let mut stack = Vec::new();
    for op in &ops.operations {
        match op.operator.as_str() {
            "q" => stack.push(render_mode),
            "Q" => render_mode = stack.pop().unwrap_or(0),
            "Tr" => render_mode = op.operands.first().and_then(|o| o.as_i64().ok()).unwrap_or(0),
            "Tj" | "TJ" | "'" | "\"" if render_mode != 3 => return true,
            _ => {}
        }
    }
    false
}

/// True if the page contains anything overlaid on top of the scan image: any text (including
/// invisible OCR text), vector path painting / shading, annotations, or AcroForm widgets.
fn page_has_overlays(doc: &Document, page_id: ObjectId, ops: &Content) -> bool {
    for op in &ops.operations {
        match op.operator.as_str() {
            "Tj" | "TJ" | "'" | "\"" | "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "sh" => {
                return true;
            }
            _ => {}
        }
    }
    if let Ok(page_dict) = doc.get_dictionary(page_id) {
        if let Ok(annots_obj) = page_dict.get(b"Annots") {
            let arr = match annots_obj {
                Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| o.as_array().ok()),
                other => other.as_array().ok(),
            };
            if let Some(a) = arr {
                if !a.is_empty() {
                    return true;
                }
            }
        }
    }
    // Also check catalog /AcroForm /Fields referencing this page via /P (rare fallback).
    if let Ok(cat) = doc.catalog() {
        if let Ok(af_obj) = cat.get(b"AcroForm") {
            let af_dict = match af_obj {
                Object::Reference(r) => doc.get_dictionary(*r).ok(),
                other => other.as_dict().ok(),
            };
            if let Some(fields_arr) = af_dict.and_then(|d| d.get(b"Fields").ok()).and_then(|f| match f {
                Object::Reference(r) => doc.get_object(*r).ok().and_then(|o| o.as_array().ok()),
                other => other.as_array().ok(),
            }) {
                for f in fields_arr {
                    if let Ok(fid) = f.as_reference() {
                        if let Ok(fdict) = doc.get_dictionary(fid) {
                            if fdict.get(b"P").and_then(|o| o.as_reference()).ok() == Some(page_id) {
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }
    false
}

/// Find every page whose only visible content is one decodable raster image covering it.
pub(crate) fn find_scan_candidates(doc: &Document) -> Vec<ScanCandidate> {
    let mut out = Vec::new();
    // Cleaning overwrites the image object itself, so an image drawn by a second page is off limits.
    let mut pages_drawing: HashMap<ObjectId, usize> = HashMap::new();
    for (pno, page_id) in doc.get_pages() {
        let page_index = (pno - 1) as usize;
        let xobjs = collect_page_xobjects(doc, page_id);
        let ops = doc
            .get_page_content_with_limit(page_id, MAX_DECOMPRESS_BYTES)
            .ok()
            .and_then(|content| Content::decode(&content).ok());
        let mut drawn = HashSet::new();
        match &ops {
            Some(ops) => {
                for op in ops.operations.iter().filter(|op| op.operator == "Do") {
                    let name = op.operands.first().and_then(|o| o.as_name().ok());
                    if let Some(&id) = name.and_then(|n| xobjs.get(n)) {
                        collect_drawn_xobjects(doc, id, &mut drawn);
                    }
                }
            }
            // Unreadable page: assume it draws everything it lists.
            None => xobjs.values().for_each(|&id| collect_drawn_xobjects(doc, id, &mut drawn)),
        }
        for id in drawn {
            *pages_drawing.entry(id).or_default() += 1;
        }
        let Some(ops) = ops else { continue };
        if page_has_visible_text(&ops) {
            continue;
        }
        // collect image Do operations with the CTM in effect (single level, axis-aligned or quarter-turned)
        let mut ctm = [1f32, 0.0, 0.0, 1.0, 0.0, 0.0];
        let mut stack = Vec::new();
        let mut draws: Vec<(ObjectId, [f32; 6])> = Vec::new();
        let mut other_xobject = false;
        for op in &ops.operations {
            match op.operator.as_str() {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap_or(ctm),
                "cm" => {
                    let m: Vec<f32> = op.operands.iter().filter_map(num).collect();
                    if m.len() == 6 {
                        ctm = [
                            m[0] * ctm[0] + m[1] * ctm[2],
                            m[0] * ctm[1] + m[1] * ctm[3],
                            m[2] * ctm[0] + m[3] * ctm[2],
                            m[2] * ctm[1] + m[3] * ctm[3],
                            m[4] * ctm[0] + m[5] * ctm[2] + ctm[4],
                            m[4] * ctm[1] + m[5] * ctm[3] + ctm[5],
                        ];
                    }
                }
                "Do" => {
                    let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else { continue };
                    let Some(&id) = xobjs.get(name) else { continue };
                    match doc.get_object(id) {
                        Ok(Object::Stream(s))
                            if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image".as_slice()) =>
                        {
                            draws.push((id, ctm))
                        }
                        _ => other_xobject = true,
                    }
                }
                "BI" => other_xobject = true,
                _ => {}
            }
        }
        if other_xobject || draws.len() != 1 {
            continue;
        }
        let (image_id, m) = draws[0];
        let Ok(Object::Stream(stream)) = doc.get_object(image_id) else { continue };
        let d = &stream.dict;
        let w = d.get(b"Width").and_then(|o| o.as_i64()).unwrap_or(0);
        let h = d.get(b"Height").and_then(|o| o.as_i64()).unwrap_or(0);
        if w * h < MIN_SCAN_PIXELS
            || d.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false)
            || d.has(b"SMask")
            || d.has(b"Mask")
            || d.get(b"BitsPerComponent").and_then(|o| o.as_i64()).unwrap_or(8) != 8
            || has_non_default_decode(d)
            || resolve_colorspace(doc, d).is_none()
        {
            continue;
        }
        // image must cover most of the page
        let (pw, ph) = page_box_pt(doc, page_id);
        let disp_w = (m[0] * m[0] + m[1] * m[1]).sqrt();
        let disp_h = (m[2] * m[2] + m[3] * m[3]).sqrt();
        let (area_img, area_page) = (disp_w * disp_h, pw * ph);
        if area_page <= 0.0 || area_img < 0.7 * area_page {
            continue;
        }
        let axis_aligned = (m[1].abs() < 1e-3 && m[2].abs() < 1e-3) || (m[0].abs() < 1e-3 && m[3].abs() < 1e-3);
        if !axis_aligned || m[0] * m[3] - m[1] * m[2] <= 0.0 {
            continue; // mirrored or arbitrarily rotated placement
        }
        let dpi = (w as f32 / (disp_w / 72.0)).min(h as f32 / (disp_h / 72.0));
        if dpi < MIN_SCAN_DPI {
            continue;
        }
        // CCW quarter turns of the image x-axis in user space
        let ccw = (m[1].atan2(m[0]).to_degrees() / 90.0).round() as i64;
        let turns = (page_rotation(doc, page_id) / 90 - ccw).rem_euclid(4) as u32;
        let has_overlays = page_has_overlays(doc, page_id, &ops);
        out.push(ScanCandidate {
            page_index,
            image_id,
            width: w as u32,
            height: h as u32,
            dpi,
            display_quarter_turns: turns,
            has_overlays,
        });
    }
    out.retain(|c| pages_drawing.get(&c.image_id) == Some(&1));
    out
}

/// `id` plus everything reachable through the resources of nested Form XObjects.
fn collect_drawn_xobjects(doc: &Document, id: ObjectId, out: &mut HashSet<ObjectId>) {
    if !out.insert(id) {
        return;
    }
    let Ok(Object::Stream(stream)) = doc.get_object(id) else { return };
    let resolve = |o: &Object| -> Option<Dictionary> {
        match o {
            Object::Reference(r) => doc.get_dictionary(*r).ok().cloned(),
            other => other.as_dict().ok().cloned(),
        }
    };
    let nested = stream
        .dict
        .get(b"Resources")
        .ok()
        .and_then(resolve)
        .and_then(|res| res.get(b"XObject").ok().and_then(resolve));
    for (_, child) in nested.iter().flat_map(|d| d.iter()) {
        if let Ok(child_id) = child.as_reference() {
            collect_drawn_xobjects(doc, child_id, out);
        }
    }
}

pub fn detect_scanned_pages(bytes: &[u8]) -> PdfResult<Vec<ScanPageInfo>> {
    let doc = Document::load_mem(bytes).map_err(|e| PdfError::Other(format!("lopdf load failed: {e}")))?;
    let cands = find_scan_candidates(&doc);
    let mut infos: Vec<ScanPageInfo> = cands
        .par_iter()
        .map(|c| {
            let photo_like = decode_candidate(&doc, c).map(|img| is_photo_like(&img)).unwrap_or(false);
            ScanPageInfo {
                page_index: c.page_index,
                width_px: c.width,
                height_px: c.height,
                dpi: c.dpi,
                photo_like,
            }
        })
        .collect();
    infos.sort_by_key(|p| p.page_index);
    Ok(infos)
}

fn decode_candidate(doc: &Document, c: &ScanCandidate) -> PdfResult<RgbImage> {
    let Ok(Object::Stream(stream)) = doc.get_object(c.image_id) else {
        return Err(PdfError::Other("scan image missing".into()));
    };
    let cs = resolve_colorspace(doc, &stream.dict).ok_or_else(|| PdfError::Other("unsupported colour space".into()))?;
    let px = decode_image_stream(doc, stream, c.width, c.height, &cs)
        .ok_or_else(|| PdfError::Other(format!("cannot decode scan image on page {}", c.page_index + 1)))?;
    match px {
        DecodedPixels::Rgb(v) => RgbImage::from_raw(c.width, c.height, v),
        DecodedPixels::Gray(g) => GrayImage::from_raw(c.width, c.height, g).map(|g| image::DynamicImage::ImageLuma8(g).to_rgb8()),
    }
    .ok_or_else(|| PdfError::Other("scan image size mismatch".into()))
}

// ───────────────────────────── pixel helpers ─────────────────────────────

#[derive(Clone, Copy)]
struct Tone {
    white: f32,
    black: f32,
    gamma: f32,
}

const TONE: Tone = Tone { white: 232.0, black: 95.0, gamma: 1.35 };

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn luma(p: &Rgb<u8>) -> u8 {
    ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000) as u8
}

#[inline]
fn luma_f(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

#[inline]
fn sat_of(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

#[inline]
fn looks_like_paper_rgb(c: [f32; 3], min_luma: f32) -> bool {
    let l = luma_f(c);
    if l < min_luma {
        return false;
    }
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let sat = mx - mn;
    if c[0] >= c[1] && c[1] >= c[2] {
        // Warm / aged / ivory paper may have moderate yellow tint.
        sat <= 55.0 && sat <= mx * 0.28
    } else {
        sat <= 35.0
    }
}

#[inline]
fn chroma_diff(c: [f32; 3], paper_ref: [f32; 3]) -> f32 {
    let lc = luma_f(c).max(1.0);
    let lp = luma_f(paper_ref).max(1.0);
    let s = lp / lc;
    (c[0] * s - paper_ref[0])
        .abs()
        .max((c[1] * s - paper_ref[1]).abs())
        .max((c[2] * s - paper_ref[2]).abs())
}

/// Detect full-page photographs or full-bleed coloured covers that are not scanned text pages.
/// Keeps a generous safety margin so a text page containing a half-page photo returns `false`.
pub(crate) fn is_photo_like(img: &RgbImage) -> bool {
    let (w, h) = img.dimensions();
    if w < 16 || h < 16 {
        return false;
    }
    let x0 = w / 20;
    let x1 = (w - x0).max(x0 + 1);
    let y0 = h / 20;
    let y1 = (h - y0).max(y0 + 1);
    let (cw, ch) = (x1 - x0, y1 - y0);
    let sw = cw.min(160) as usize;
    let sh = ch.min(220) as usize;
    let mut grid_l = vec![0u8; sw * sh];
    let mut grid_paper = vec![false; sw * sh];
    let mut paper_px = 0usize;
    let mut photo_tone_px = 0usize;
    let total = sw * sh;
    for sy in 0..sh {
        let y = y0 + ((sy as u32 * ch) / sh as u32).min(ch - 1);
        for sx in 0..sw {
            let x = x0 + ((sx as u32 * cw) / sw as u32).min(cw - 1);
            let p = img.get_pixel(x, y).0;
            let cf = [p[0] as f32, p[1] as f32, p[2] as f32];
            let l = luma_f(cf);
            let is_p = looks_like_paper_rgb(cf, 145.0);
            let is_bright_p = looks_like_paper_rgb(cf, 170.0);
            let sat = sat_of(cf);
            let idx = sy * sw + sx;
            grid_l[idx] = l.round().clamp(0.0, 255.0) as u8;
            grid_paper[idx] = is_p;
            if is_p {
                paper_px += 1;
            }
            if !is_bright_p && (l > 65.0 || sat > 35.0) {
                photo_tone_px += 1;
            }
        }
    }
    let paper_frac = paper_px as f32 / total as f32;
    if paper_frac < 0.22 {
        return true;
    }
    let photo_tone_frac = photo_tone_px as f32 / total as f32;
    if photo_tone_frac > 0.78 {
        let mut bins = [0usize; 16];
        for sy in 0..sh.saturating_sub(1) {
            for sx in 0..sw.saturating_sub(1) {
                let idx = sy * sw + sx;
                if !grid_paper[idx] {
                    continue;
                }
                let l0 = grid_l[idx] as i32;
                let gx = (l0 - grid_l[idx + 1] as i32).abs();
                let gy = (l0 - grid_l[idx + sw] as i32).abs();
                if gx + gy < 18 {
                    bins[(grid_l[idx] as usize) >> 4] += 1;
                }
            }
        }
        let max_3bin = (0usize..16)
            .map(|b| {
                let lo = b.saturating_sub(1);
                let hi = (b + 1).min(15);
                bins[lo..=hi].iter().sum::<usize>()
            })
            .max()
            .unwrap_or(0);
        let paper_mode_frac = max_3bin as f32 / total as f32;
        if paper_mode_frac < 0.18 {
            return true;
        }
    }
    false
}

/// Normalized colour -> cleaned colour: paper white, neutral ink crisp, coloured ink kept.
fn tone_px(c: [f32; 3], t: &Tone, keep_color: bool) -> [u8; 3] {
    let l = luma_f(c);
    let tt = ((l - t.black) / (t.white - t.black)).clamp(0.0, 1.0);
    let mut lt = 255.0 * tt.powf(t.gamma);
    if lt >= 242.0 {
        lt = 255.0;
    }
    let wcol = if keep_color { smoothstep(28.0, 60.0, sat_of(c)) * (1.0 - smoothstep(235.0, 250.0, l)) } else { 0.0 };
    let s = ((255.0 - lt) / (255.0 - l).max(1.0)).clamp(0.0, 2.2);
    let mut o = [0u8; 3];
    for k in 0..3 {
        let col = 255.0 - (255.0 - c[k]) * s;
        o[k] = (wcol * col + (1.0 - wcol) * lt).round().clamp(0.0, 255.0) as u8;
    }
    o
}

/// Colour handling inside large solid/continuous-tone regions (photos, grey/colour fills):
/// white paper border stays pure white, while interior tones keep their paper-normalized values.
fn content_tone_px(c: [f32; 3], keep_color: bool) -> [u8; 3] {
    let l = luma_f(c);
    if l >= 235.0 && sat_of(c) <= 28.0 {
        return [255, 255, 255];
    }
    if keep_color {
        [
            c[0].round().clamp(0.0, 255.0) as u8,
            c[1].round().clamp(0.0, 255.0) as u8,
            c[2].round().clamp(0.0, 255.0) as u8,
        ]
    } else {
        let g = l.round().clamp(0.0, 255.0) as u8;
        [g, g, g]
    }
}

/// Coarse-to-fine harmonic interpolation filling `!known` cells smoothly from surrounding paper cells.
fn interpolate_unknown_cells(vals: &mut [[f32; 3]], known: &[bool], w: usize, h: usize) {
    if known.iter().all(|&k| k) {
        return;
    }
    if w <= 4 && h <= 4 {
        let mut sum = [0f64; 3];
        let mut cnt = 0usize;
        for (v, &k) in vals.iter().zip(known.iter()) {
            if k {
                for c in 0..3 {
                    sum[c] += v[c] as f64;
                }
                cnt += 1;
            }
        }
        let avg = if cnt > 0 {
            [(sum[0] / cnt as f64) as f32, (sum[1] / cnt as f64) as f32, (sum[2] / cnt as f64) as f32]
        } else {
            [255.0; 3]
        };
        for (v, &k) in vals.iter_mut().zip(known.iter()) {
            if !k {
                *v = avg;
            }
        }
    } else {
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        let mut cvals = vec![[255.0f32; 3]; cw * ch];
        let mut cknown = vec![false; cw * ch];
        for cy in 0..ch {
            for cx in 0..cw {
                let mut sum = [0f32; 3];
                let mut cnt = 0usize;
                for dy in 0..2 {
                    let y = cy * 2 + dy;
                    if y >= h {
                        continue;
                    }
                    for dx in 0..2 {
                        let x = cx * 2 + dx;
                        if x >= w {
                            continue;
                        }
                        let i = y * w + x;
                        if known[i] {
                            for c in 0..3 {
                                sum[c] += vals[i][c];
                            }
                            cnt += 1;
                        }
                    }
                }
                if cnt > 0 {
                    let ci = cy * cw + cx;
                    cknown[ci] = true;
                    cvals[ci] = [sum[0] / cnt as f32, sum[1] / cnt as f32, sum[2] / cnt as f32];
                }
            }
        }
        interpolate_unknown_cells(&mut cvals, &cknown, cw, ch);
        // Bilinear upsample into unknown cells
        for y in 0..h {
            let fy = ((y as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (ch - 1) as f32);
            let y0 = fy as usize;
            let y1 = (y0 + 1).min(ch - 1);
            let ty = fy - y0 as f32;
            for x in 0..w {
                let idx = y * w + x;
                if known[idx] {
                    continue;
                }
                let fx = ((x as f32 + 0.5) * 0.5 - 0.5).clamp(0.0, (cw - 1) as f32);
                let x0 = fx as usize;
                let x1 = (x0 + 1).min(cw - 1);
                let tx = fx - x0 as f32;
                let a = cvals[y0 * cw + x0];
                let b = cvals[y0 * cw + x1];
                let c = cvals[y1 * cw + x0];
                let d = cvals[y1 * cw + x1];
                let mut out = [0f32; 3];
                for k in 0..3 {
                    let top = a[k] * (1.0 - tx) + b[k] * tx;
                    let bot = c[k] * (1.0 - tx) + d[k] * tx;
                    out[k] = top * (1.0 - ty) + bot * ty;
                }
                vals[idx] = out;
            }
        }
    }
    // Gauss-Seidel Laplacian relaxation on unknown cells
    let iters = if w <= 4 && h <= 4 { 8 } else { 6 };
    for _ in 0..iters {
        for y in 0..h {
            for x in 0..w {
                let idx = y * w + x;
                if known[idx] {
                    continue;
                }
                let mut sum = [0f32; 3];
                let mut cnt = 0.0f32;
                if x > 0 {
                    let v = vals[idx - 1];
                    for k in 0..3 {
                        sum[k] += v[k];
                    }
                    cnt += 1.0;
                }
                if x + 1 < w {
                    let v = vals[idx + 1];
                    for k in 0..3 {
                        sum[k] += v[k];
                    }
                    cnt += 1.0;
                }
                if y > 0 {
                    let v = vals[idx - w];
                    for k in 0..3 {
                        sum[k] += v[k];
                    }
                    cnt += 1.0;
                }
                if y + 1 < h {
                    let v = vals[idx + w];
                    for k in 0..3 {
                        sum[k] += v[k];
                    }
                    cnt += 1.0;
                }
                if cnt > 0.0 {
                    vals[idx] = [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt];
                }
            }
        }
    }
}

/// Coarse paper/illumination estimate derived from real paper cells and harmonically
/// interpolated across large dark/coloured content regions (photos, fills, covers).
struct Background {
    gw: usize,
    gh: usize,
    block: f32,
    cells: Vec<[f32; 3]>,
    /// True for coarse blocks belonging to large continuous-tone fills/photos (not paper+text).
    content: Vec<bool>,
}

impl Background {
    fn estimate(img: &RgbImage, dpi: f32) -> Self {
        let block = (8.0 * dpi / WORK_DPI).round().max(4.0) as u32;
        let (w, h) = img.dimensions();
        let gw = w.div_ceil(block) as usize;
        let gh = h.div_ceil(block) as usize;
        let n = gw * gh;
        let g: Vec<[f32; 3]> = (0..n)
            .into_par_iter()
            .map(|i| {
                let (gx, gy) = ((i % gw) as u32, (i / gw) as u32);
                let mut m = [0u8; 3];
                for y in gy * block..((gy + 1) * block).min(h) {
                    for x in gx * block..((gx + 1) * block).min(w) {
                        let p = img.get_pixel(x, y).0;
                        for c in 0..3 {
                            m[c] = m[c].max(p[c]);
                        }
                    }
                }
                [m[0] as f32, m[1] as f32, m[2] as f32]
            })
            .collect();

        // Separable max filter of radius r = 2 blocks (~3.4 mm at 300 dpi): crosses text strokes
        // while creating a sharp step at the boundary of any large solid fill or image.
        let r = 2i64;
        let mut mh = vec![[0f32; 3]; n];
        for gy in 0..gh {
            let row = gy * gw;
            for gx in 0..gw {
                let lo = (gx as i64 - r).max(0) as usize;
                let hi = (gx as i64 + r).min(gw as i64 - 1) as usize;
                let mut mv = [0f32; 3];
                for xx in lo..=hi {
                    let v = g[row + xx];
                    for c in 0..3 {
                        mv[c] = mv[c].max(v[c]);
                    }
                }
                mh[row + gx] = mv;
            }
        }
        let mut mx = vec![[0f32; 3]; n];
        for gy in 0..gh {
            let lo = (gy as i64 - r).max(0) as usize;
            let hi = (gy as i64 + r).min(gh as i64 - 1) as usize;
            for gx in 0..gw {
                let mut mv = [0f32; 3];
                for yy in lo..=hi {
                    let v = mh[yy * gw + gx];
                    for c in 0..3 {
                        mv[c] = mv[c].max(v[c]);
                    }
                }
                mx[gy * gw + gx] = mv;
            }
        }

        // Estimate reference paper colour from bright, low-saturation paper-like cells.
        let mut paper_cands: Vec<(f32, [f32; 3])> = mx
            .iter()
            .copied()
            .filter(|&c| looks_like_paper_rgb(c, 135.0))
            .map(|c| (luma_f(c), c))
            .collect();
        if paper_cands.len() < (n / 100).max(1) {
            // No real paper on the page (e.g. full-bleed coloured cover cleaned explicitly).
            return Self {
                gw,
                gh,
                block: block as f32,
                cells: vec![[255.0; 3]; n],
                content: vec![true; n],
            };
        }
        paper_cands.sort_by(|a, b| a.0.total_cmp(&b.0));
        let lo = (paper_cands.len() * 75) / 100;
        let hi = ((paper_cands.len() * 95) / 100).max(lo + 1).min(paper_cands.len());
        let slice = &paper_cands[lo..hi];
        let mut paper_ref = [255.0f32; 3];
        for k in 0..3 {
            let mut ch: Vec<f32> = slice.iter().map(|(_, c)| c[k]).collect();
            ch.sort_by(|a, b| a.total_cmp(b));
            paper_ref[k] = ch[ch.len() / 2];
        }
        let ref_l = luma_f(paper_ref);

        // Seed paper mask at bright cells matching paper chroma, then grow smoothly into
        // gradual illumination shadows (book spine, uneven lighting) while stopping at sharp
        // boundaries of solid grey/colour fills and photographs.
        let mut is_paper = vec![false; n];
        let mut queue = std::collections::VecDeque::new();
        let seed_l_min = (ref_l - 22.0).max(120.0);
        for (i, &c) in mx.iter().enumerate() {
            if luma_f(c) >= seed_l_min && chroma_diff(c, paper_ref) <= 22.0 && looks_like_paper_rgb(c, 120.0) {
                is_paper[i] = true;
                queue.push_back(i);
            }
        }
        if queue.is_empty() {
            return Self {
                gw,
                gh,
                block: block as f32,
                cells: vec![[255.0; 3]; n],
                content: vec![true; n],
            };
        }
        let min_shadow_l = (ref_l * 0.45).max(85.0);
        let max_step = 12.0f32;
        while let Some(u) = queue.pop_front() {
            let lu = luma_f(mx[u]);
            let (ux, uy) = (u % gw, u / gw);
            let nbrs = [
                (ux > 0).then(|| u - 1),
                (ux + 1 < gw).then(|| u + 1),
                (uy > 0).then(|| u - gw),
                (uy + 1 < gh).then(|| u + gw),
            ];
            for v in nbrs.into_iter().flatten() {
                if is_paper[v] {
                    continue;
                }
                let cv = mx[v];
                let lv = luma_f(cv);
                if lv >= min_shadow_l && chroma_diff(cv, paper_ref) <= 26.0 && (lu - lv).abs() <= max_step {
                    is_paper[v] = true;
                    queue.push_back(v);
                }
            }
        }

        let has_non_paper = is_paper.iter().any(|&p| !p);
        if has_non_paper {
            interpolate_unknown_cells(&mut mx, &is_paper, gw, gh);
        }

        // Smooth background with two separable 3-tap box passes.
        let mut tmp = vec![[0f32; 3]; n];
        for _ in 0..2 {
            for gy in 0..gh {
                let row = gy * gw;
                for gx in 0..gw {
                    let a = mx[row + gx.saturating_sub(1)];
                    let b = mx[row + gx];
                    let c = mx[row + (gx + 1).min(gw - 1)];
                    tmp[row + gx] = [
                        (a[0] + b[0] + c[0]) / 3.0,
                        (a[1] + b[1] + c[1]) / 3.0,
                        (a[2] + b[2] + c[2]) / 3.0,
                    ];
                }
            }
            for gy in 0..gh {
                let y0 = gy.saturating_sub(1) * gw;
                let y1 = gy * gw;
                let y2 = (gy + 1).min(gh - 1) * gw;
                for gx in 0..gw {
                    let a = tmp[y0 + gx];
                    let b = tmp[y1 + gx];
                    let c = tmp[y2 + gx];
                    mx[y1 + gx] = [
                        (a[0] + b[0] + c[0]) / 3.0,
                        (a[1] + b[1] + c[1]) / 3.0,
                        (a[2] + b[2] + c[2]) / 3.0,
                    ];
                }
            }
        }

        // Build precise content mask extending from `!is_paper` cores out to the exact boundary
        // of solid fills/photos without swallowing nearby text lines.
        let mut content = vec![false; n];
        if has_non_paper {
            let mut solid = vec![false; n];
            for i in 0..n {
                let b = mx[i];
                let ng = [
                    (g[i][0] * 255.0 / b[0].max(60.0)).min(255.0),
                    (g[i][1] * 255.0 / b[1].max(60.0)).min(255.0),
                    (g[i][2] * 255.0 / b[2].max(60.0)).min(255.0),
                ];
                solid[i] = luma_f(ng) < 228.0 || sat_of(ng) > 28.0;
            }
            let mut core = vec![false; n];
            let mut q = std::collections::VecDeque::new();
            for i in 0..n {
                if !is_paper[i] {
                    core[i] = true;
                    q.push_back((i, 0u8));
                }
            }
            // Walk outward up to r + 2 blocks across solid (non-paper-containing) blocks.
            while let Some((u, dist)) = q.pop_front() {
                if dist >= 4 {
                    continue;
                }
                let (ux, uy) = (u % gw, u / gw);
                let nbrs = [
                    (ux > 0).then(|| u - 1),
                    (ux + 1 < gw).then(|| u + 1),
                    (uy > 0).then(|| u - gw),
                    (uy + 1 < gh).then(|| u + gw),
                ];
                for v in nbrs.into_iter().flatten() {
                    if !core[v] && solid[v] {
                        core[v] = true;
                        q.push_back((v, dist + 1));
                    }
                }
            }
            // Dilate by 1 block to include edge blocks straddling the boundary of the fill.
            for gy in 0..gh {
                for gx in 0..gw {
                    if !core[gy * gw + gx] {
                        continue;
                    }
                    let y0 = gy.saturating_sub(1);
                    let y1 = (gy + 1).min(gh - 1);
                    let x0 = gx.saturating_sub(1);
                    let x1 = (gx + 1).min(gw - 1);
                    for yy in y0..=y1 {
                        for xx in x0..=x1 {
                            content[yy * gw + xx] = true;
                        }
                    }
                }
            }
        }

        Self { gw, gh, block: block as f32, cells: mx, content }
    }

    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let fx = (x / self.block - 0.5).clamp(0.0, (self.gw - 1) as f32);
        let fy = (y / self.block - 0.5).clamp(0.0, (self.gh - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.gw - 1), (y0 + 1).min(self.gh - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let c = |x: usize, y: usize| self.cells[y * self.gw + x];
        let mut o = [0f32; 3];
        for k in 0..3 {
            let a = c(x0, y0)[k] * (1.0 - tx) + c(x1, y0)[k] * tx;
            let b = c(x0, y1)[k] * (1.0 - tx) + c(x1, y1)[k] * tx;
            o[k] = a * (1.0 - ty) + b * ty;
        }
        o
    }

    #[inline]
    fn is_content(&self, x: f32, y: f32) -> bool {
        if x < 0.0 || y < 0.0 {
            return false;
        }
        let gx = ((x / self.block) as usize).min(self.gw - 1);
        let gy = ((y / self.block) as usize).min(self.gh - 1);
        self.content[gy * self.gw + gx]
    }
}

/// Divide out paper colour and uneven illumination (in place), returning the estimated background.
fn normalize(img: &mut RgbImage, dpi: f32) -> Background {
    let bg = Background::estimate(img, dpi);
    let w = img.width() as usize;
    img.par_chunks_mut(3 * w).enumerate().for_each(|(y, row)| {
        for x in 0..w {
            let b = bg.at(x as f32 + 0.5, y as f32 + 0.5);
            for k in 0..3 {
                row[x * 3 + k] = (row[x * 3 + k] as f32 * 255.0 / b[k].max(60.0)).min(255.0) as u8;
            }
        }
    });
    bg
}

fn cubic(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
}

fn bicubic_rgb(img: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = img.dimensions();
    if x < -1.0 || y < -1.0 || x > w as f32 || y > h as f32 {
        return [255.0; 3];
    }
    let (xf, yf) = (x.floor(), y.floor());
    let (wx, wy) = (cubic(x - xf), cubic(y - yf));
    let raw = img.as_raw();
    let mut o = [0f32; 3];
    for (j, wyj) in wy.iter().enumerate() {
        let yy = (yf as i64 + j as i64 - 1).clamp(0, h as i64 - 1) as usize;
        for (i, wxi) in wx.iter().enumerate() {
            let xx = (xf as i64 + i as i64 - 1).clamp(0, w as i64 - 1) as usize;
            let idx = (yy * w as usize + xx) * 3;
            for k in 0..3 {
                o[k] += wxi * wyj * raw[idx + k] as f32;
            }
        }
    }
    [o[0].clamp(0.0, 255.0), o[1].clamp(0.0, 255.0), o[2].clamp(0.0, 255.0)]
}

fn bicubic_lum(lum: &[u8], w: u32, h: u32, x: f32, y: f32) -> f32 {
    if x < -1.0 || y < -1.0 || x > w as f32 || y > h as f32 {
        return 255.0;
    }
    let (xf, yf) = (x.floor(), y.floor());
    let (wx, wy) = (cubic(x - xf), cubic(y - yf));
    let mut o = 0f32;
    for (j, wyj) in wy.iter().enumerate() {
        let yy = (yf as i64 + j as i64 - 1).clamp(0, h as i64 - 1) as usize;
        for (i, wxi) in wx.iter().enumerate() {
            let xx = (xf as i64 + i as i64 - 1).clamp(0, w as i64 - 1) as usize;
            o += wxi * wyj * lum[yy * w as usize + xx] as f32;
        }
    }
    o.clamp(0.0, 255.0)
}

fn bilinear_rgb(img: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = img.dimensions();
    if x < 0.0 || y < 0.0 || x > (w - 1) as f32 || y > (h - 1) as f32 {
        return [255.0; 3];
    }
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let (a, b, c, d) = (img.get_pixel(x0, y0), img.get_pixel(x1, y0), img.get_pixel(x0, y1), img.get_pixel(x1, y1));
    std::array::from_fn(|k| {
        let top = a[k] as f32 * (1.0 - tx) + b[k] as f32 * tx;
        let bot = c[k] as f32 * (1.0 - tx) + d[k] as f32 * tx;
        top * (1.0 - ty) + bot * ty
    })
}

fn rotate_about_centre(img: &RgbImage, deg: f32) -> RgbImage {
    let (w, h) = img.dimensions();
    let (sn, cs) = deg.to_radians().sin_cos();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut out = RgbImage::from_pixel(w, h, Rgb([255, 255, 255]));
    out.par_chunks_mut(3 * w as usize).enumerate().for_each(|(v, row)| {
        for u in 0..w as usize {
            let (du, dv) = (u as f32 - cx, v as f32 - cy);
            let c = bilinear_rgb(img, du * cs - dv * sn + cx, du * sn + dv * cs + cy);
            for k in 0..3 {
                row[u * 3 + k] = c[k] as u8;
            }
        }
    });
    out
}

// ───────────────────────────── geometry ─────────────────────────────

/// Skew angle (degrees) by projection profile; `true` when text lines run vertically.
fn skew_angle(img: &RgbImage) -> (f32, bool) {
    let (w, h) = img.dimensions();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let mut pts = Vec::new();
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            if luma(img.get_pixel(x, y)) < 128 {
                pts.push((x as f32 - cx, y as f32 - cy));
            }
        }
    }
    if pts.len() < 500 {
        return (0.0, false);
    }
    let diag = ((w * w + h * h) as f32).sqrt();
    let nb = (diag / 2.0) as usize + 4;
    let score = |a: f32| -> (f64, f64) {
        let (sn, cs) = a.to_radians().sin_cos();
        let mut hu = vec![0u32; nb];
        let mut hv = vec![0u32; nb];
        for &(x, y) in &pts {
            hu[((x * cs + y * sn + diag / 2.0) / 2.0) as usize] += 1;
            hv[((-x * sn + y * cs + diag / 2.0) / 2.0) as usize] += 1;
        }
        let sq = |h: &[u32]| h.iter().map(|&c| (c as f64) * (c as f64)).sum::<f64>();
        (sq(&hu), sq(&hv))
    };
    let coarse: Vec<(f32, (f64, f64))> = (-40..=40).into_par_iter().map(|i| (i as f32 * 0.1, score(i as f32 * 0.1))).collect();
    let peak = |sel: fn(&(f64, f64)) -> f64| {
        let max = coarse.iter().map(|c| sel(&c.1)).fold(f64::MIN, f64::max);
        let min = coarse.iter().map(|c| sel(&c.1)).fold(f64::MAX, f64::min);
        max / min.max(1.0)
    };
    let (pv, ph) = (peak(|s| s.0), peak(|s| s.1));
    if pv.max(ph) < 1.12 {
        // Projection profile is flat across ±4° (e.g. only a round stamp or sparse handwriting).
        return (0.0, false);
    }
    let vertical = pv > ph;
    let pick = |s: &(f64, f64)| if vertical { s.0 } else { s.1 };
    let zero_score = pick(&coarse[40].1);
    let mut coarse_scores: Vec<f64> = coarse.iter().map(|c| pick(&c.1)).collect();
    coarse_scores.sort_by(|a, b| a.total_cmp(b));
    let med_score = coarse_scores[coarse_scores.len() / 2];
    let best = coarse.iter().max_by(|a, b| pick(&a.1).total_cmp(&pick(&b.1))).map(|c| c.0).unwrap_or(0.0);
    let fine: Vec<(f32, f64)> =
        (-10..=10).into_par_iter().map(|i| best + i as f32 * 0.01).map(|a| (a, pick(&score(a)))).collect();
    let (best_angle, best_score) = fine
        .iter()
        .copied()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap_or((0.0, zero_score));
    // Only rotate when the best angle is clearly stronger than 0° and stands out above the baseline.
    let confident = best_angle.abs() >= 0.15
        && best_score >= zero_score * 1.06
        && best_score >= med_score * 1.08;
    if confident {
        (best_angle, vertical)
    } else {
        (0.0, vertical && pv > ph * 1.12)
    }
}

/// Smooth vertical displacement field: line slope as a quadratic in x, interpolated in y.
struct Field {
    centers: Vec<f32>,
    s0: Vec<f32>,
    s1: Vec<f32>,
    xc: f32,
    maxd: f32,
}

impl Field {
    fn flat(xc: f32) -> Self {
        Self { centers: vec![], s0: vec![], s1: vec![], xc, maxd: 0.0 }
    }

    fn d(&self, u: f32, v: f32) -> f32 {
        let n = self.centers.len();
        if n == 0 {
            return 0.0;
        }
        let (a0, a1) = if v <= self.centers[0] {
            (self.s0[0], self.s1[0])
        } else if v >= self.centers[n - 1] {
            (self.s0[n - 1], self.s1[n - 1])
        } else {
            let i = self.centers.iter().position(|&c| c > v).unwrap_or(n - 1) - 1;
            let t = (v - self.centers[i]) / (self.centers[i + 1] - self.centers[i]);
            (self.s0[i] * (1.0 - t) + self.s0[i + 1] * t, self.s1[i] * (1.0 - t) + self.s1[i + 1] * t)
        };
        let dx = u - self.xc;
        (a0 * dx + 0.5 * a1 * dx * dx).clamp(-self.maxd, self.maxd)
    }

    fn max_abs(&self, w: f32, h: f32) -> f32 {
        let mut m = 0f32;
        for &v in &self.centers {
            for u in [0.0, w] {
                m = m.max(self.d(u, v).abs());
            }
        }
        let _ = h;
        m
    }
}

fn dewarp_field(img: &RgbImage) -> Field {
    let (w, h) = img.dimensions();
    let nc = 10usize;
    let sw = (w as usize / nc).max(1);
    let xc = w as f32 / 2.0;
    if h < 200 || sw < 40 {
        return Field::flat(xc);
    }
    let lum: Vec<u8> = img.pixels().map(luma).collect();
    let prof: Vec<Vec<f32>> = (0..nc)
        .into_par_iter()
        .map(|c| {
            let raw: Vec<f32> = (0..h as usize)
                .map(|y| {
                    let start = y * w as usize + c * sw;
                    let end = y * w as usize + ((c + 1) * sw).min(w as usize);
                    lum[start..end].iter().filter(|&&v| v < 160).count() as f32
                })
                .collect();
            (0..raw.len())
                .map(|y| {
                    let (a, b) = (y.saturating_sub(2), (y + 3).min(raw.len()));
                    raw[a..b].iter().sum::<f32>() / (b - a) as f32
                })
                .collect()
        })
        .collect();
    let nr = 12usize;
    let win = (h as f32 / nr as f32 * 1.6) as usize;
    let rmax = (sw as f32 * 2.0f32.to_radians().tan()).ceil() as i32 + 2;
    let mut centers = Vec::with_capacity(nr);
    let mut fits: Vec<Option<(f32, f32)>> = Vec::with_capacity(nr);
    for r in 0..nr {
        let c0 = ((r as f32 + 0.5) * h as f32 / nr as f32) as usize;
        let (y0, y1) = (c0.saturating_sub(win / 2), (c0 + win / 2).min(h as usize));
        let mut pts: Vec<(f32, f32, f32)> = Vec::new();
        for c in 0..nc - 1 {
            let (a, b) = (&prof[c][y0..y1], &prof[c + 1][y0..y1]);
            let min_ink = 0.004 * sw as f32 * (y1 - y0) as f32;
            if a.iter().sum::<f32>() < min_ink || b.iter().sum::<f32>() < min_ink {
                continue;
            }
            let ncc = |d: i32| -> f32 {
                let lo = (-d).max(0) as usize;
                let hi = (a.len() as i32 - d.max(0)).max(lo as i32 + 1) as usize;
                let n = (hi - lo) as f32;
                let bi = |i: usize| b[(i as i32 + d) as usize];
                let ma = a[lo..hi].iter().sum::<f32>() / n;
                let mb = (lo..hi).map(bi).sum::<f32>() / n;
                let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
                for (i, &ai) in a.iter().enumerate().take(hi).skip(lo) {
                    let (da, db) = (ai - ma, bi(i) - mb);
                    sab += da * db;
                    saa += da * da;
                    sbb += db * db;
                }
                sab / (saa * sbb).sqrt().max(1e-6)
            };
            let scores: Vec<f32> = (-rmax..=rmax).map(ncc).collect();
            let Some((bi, &bs)) = scores.iter().enumerate().max_by(|x, y| x.1.total_cmp(y.1)) else { continue };
            if bs < 0.6 || bi == 0 || bi == scores.len() - 1 {
                continue;
            }
            let (l, m, rr) = (scores[bi - 1], scores[bi], scores[bi + 1]);
            let den = l - 2.0 * m + rr;
            let off = if den.abs() > 1e-6 { 0.5 * (l - rr) / den } else { 0.0 };
            let d = (bi as i32 - rmax) as f32 + off.clamp(-0.5, 0.5);
            pts.push((((c + 1) * sw) as f32, d / sw as f32, bs));
        }
        centers.push(c0 as f32);
        fits.push(match pts.len() {
            0 => None,
            1 | 2 => Some((pts.iter().map(|p| p.1 * p.2).sum::<f32>() / pts.iter().map(|p| p.2).sum::<f32>(), 0.0)),
            _ => {
                let (mut sw_, mut sx, mut sy, mut sxx, mut sxy) = (0f32, 0f32, 0f32, 0f32, 0f32);
                for &(x, s, wt) in &pts {
                    let dx = x - xc;
                    sw_ += wt;
                    sx += wt * dx;
                    sy += wt * s;
                    sxx += wt * dx * dx;
                    sxy += wt * dx * s;
                }
                let det = sw_ * sxx - sx * sx;
                if det.abs() < 1e-3 {
                    Some((sy / sw_, 0.0))
                } else {
                    let s1 = (sw_ * sxy - sx * sy) / det;
                    Some(((sy - s1 * sx) / sw_, s1))
                }
            }
        });
    }
    let known: Vec<usize> = (0..nr).filter(|&i| fits[i].is_some()).collect();
    if known.len() < 2 {
        return Field::flat(xc);
    }
    let (mut s0, mut s1) = (vec![0f32; nr], vec![0f32; nr]);
    for i in 0..nr {
        let (a, b) = match fits[i] {
            Some(f) => f,
            None => {
                let pos = known.partition_point(|&k| k < i);
                let lo = known[pos.saturating_sub(1).min(known.len() - 1)];
                let hi = known[pos.min(known.len() - 1)];
                let (fa, fb) = (fits[lo].unwrap_or((0.0, 0.0)), fits[hi].unwrap_or((0.0, 0.0)));
                if lo == hi {
                    fa
                } else {
                    let t = (i as f32 - lo as f32) / (hi as f32 - lo as f32);
                    (fa.0 * (1.0 - t) + fb.0 * t, fa.1 * (1.0 - t) + fb.1 * t)
                }
            }
        };
        s0[i] = a;
        s1[i] = b.clamp(-0.018 / w as f32, 0.018 / w as f32);
    }
    let smooth = |v: &[f32]| -> Vec<f32> {
        (0..v.len()).map(|i| 0.25 * v[i.saturating_sub(1)] + 0.5 * v[i] + 0.25 * v[(i + 1).min(v.len() - 1)]).collect()
    };
    Field { centers, s0: smooth(&s0), s1: smooth(&s1), xc, maxd: 30.0 }
}

/// Maps corrected 300-dpi work coordinates back to source pixel coordinates.
struct Geo {
    vertical: bool,
    small_h: f32,
    ww: f32,
    wh: f32,
    sn: f32,
    cs: f32,
    scale: f32,
    field: Field,
}

impl Geo {
    fn map(&self, u: f32, v: f32) -> (f32, f32) {
        let v1 = v + self.field.d(u, v);
        let (cx, cy) = (self.ww / 2.0, self.wh / 2.0);
        let (du, dv) = (u - cx, v1 - cy);
        let x = du * self.cs - dv * self.sn + cx;
        let y = du * self.sn + dv * self.cs + cy;
        let (sx, sy) = if self.vertical { (y, self.small_h - 1.0 - x) } else { (x, y) };
        ((sx + 0.5) * self.scale - 0.5, (sy + 0.5) * self.scale - 0.5)
    }
}

/// work(x,y) = small(y, H-1-x): turns vertical text lines horizontal.
fn orient(img: &RgbImage) -> RgbImage {
    let (sw, sh) = img.dimensions();
    RgbImage::from_fn(sh, sw, |x, y| *img.get_pixel(y, sh - 1 - x))
}

/// Inverse of [`orient`]: raw(sx,sy) = work(W-1-sy, sx).
fn unorient<P: image::Pixel>(img: &ImageBuffer<P, Vec<P::Subpixel>>) -> ImageBuffer<P, Vec<P::Subpixel>> {
    let (w, h) = img.dimensions();
    ImageBuffer::from_fn(h, w, |sx, sy| *img.get_pixel(w - 1 - sy, sx))
}

// ───────────────────────────── cleanup ─────────────────────────────

struct Comp {
    area: u32,
    dark: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
}

/// 2D morphological opening by a `kw x kh` rectangle: a pixel stays `1` iff it belongs
/// to at least one solid `kw x kh` block of `1`s inside the `sw x sh` strip.
fn morph_open_rect(src: &[u8], sw: usize, sh: usize, kw: usize, kh: usize) -> Vec<u8> {
    let n = sw * sh;
    if kw == 0 || kh == 0 || kw > sw || kh > sh {
        return vec![0; n];
    }
    // 1. Horizontal erosion (top-left anchored)
    let mut eh = vec![0u8; n];
    for y in 0..sh {
        let row = y * sw;
        let mut run = 0usize;
        for x in (0..sw).rev() {
            if src[row + x] != 0 {
                run += 1;
                if run >= kw {
                    eh[row + x] = 1;
                }
            } else {
                run = 0;
            }
        }
    }
    // 2. Vertical erosion
    let mut e = vec![0u8; n];
    for x in 0..sw {
        let mut run = 0usize;
        for y in (0..sh).rev() {
            let idx = y * sw + x;
            if eh[idx] != 0 {
                run += 1;
                if run >= kh {
                    e[idx] = 1;
                }
            } else {
                run = 0;
            }
        }
    }
    // 3. Horizontal dilation (matches top-left anchor)
    let mut dh = vec![0u8; n];
    for y in 0..sh {
        let row = y * sw;
        let mut rem = 0usize;
        for x in 0..sw {
            if e[row + x] != 0 {
                rem = kw;
            }
            if rem > 0 {
                dh[row + x] = 1;
                rem -= 1;
            }
        }
    }
    // 4. Vertical dilation
    let mut out = vec![0u8; n];
    for x in 0..sw {
        let mut rem = 0usize;
        for y in 0..sh {
            let idx = y * sw + x;
            if dh[idx] != 0 {
                rem = kh;
            }
            if rem > 0 {
                out[idx] = 1;
                rem -= 1;
            }
        }
    }
    out
}

/// Remove solid dark scanner borders hugging the four page edges (up to ~8% of each side)
/// while leaving thin lines, drawing frames, table rules and attached text untouched.
fn strip_solid_edge_borders(lum: &mut [u8], w: u32, h: u32, img: &mut RgbImage) -> usize {
    let (wu, hu) = (w as usize, h as usize);
    if wu < 16 || hu < 16 {
        return 0;
    }
    let max_x = ((wu * 8) / 100).max(16).min(wu);
    let max_y = ((hu * 8) / 100).max(16).min(hu);
    let min_thick_x = 8usize.min(max_x);
    let min_thick_y = 8usize.min(max_y);
    let min_len_y = 40usize.min(hu / 4).max(8).min(hu);
    let min_len_x = 40usize.min(wu / 4).max(8).min(wu);

    // Quick per-edge check: skip sides that have no dark pixel touching the outer 3 px.
    let touch_left = (0..hu).any(|y| (0..3.min(wu)).any(|x| lum[y * wu + x] < 235));
    let touch_right = (0..hu).any(|y| (wu.saturating_sub(3)..wu).any(|x| lum[y * wu + x] < 235));
    let touch_top = (0..3.min(hu)).any(|y| (0..wu).any(|x| lum[y * wu + x] < 235));
    let touch_bottom = (hu.saturating_sub(3)..hu).any(|y| (0..wu).any(|x| lum[y * wu + x] < 235));
    if !(touch_left || touch_right || touch_top || touch_bottom) {
        return 0;
    }

    let mut clear = vec![false; wu * hu];
    let mut edges_cleaned = 0usize;

    // Extract a strip, fill isolated 1-px white specks inside solid ink, open by kw x kh,
    // and flood-fill only opened pixels connected to the page edge.
    let mut process_strip = |x0: usize,
                             y0: usize,
                             sw: usize,
                             sh: usize,
                             kw: usize,
                             kh: usize,
                             is_edge: &dyn Fn(usize, usize) -> bool| {
        let mut mask = vec![0u8; sw * sh];
        for sy in 0..sh {
            let src_row = (y0 + sy) * wu + x0;
            let dst_row = sy * sw;
            for sx in 0..sw {
                if lum[src_row + sx] < 235 {
                    mask[dst_row + sx] = 1;
                }
            }
        }
        // Close 1-px white pinholes inside solid dark regions without thickening thin rules.
        let mut closed = mask.clone();
        for sy in 0..sh {
            let r = sy * sw;
            for sx in 1..sw.saturating_sub(1) {
                if mask[r + sx] == 0 && mask[r + sx - 1] != 0 && mask[r + sx + 1] != 0 {
                    closed[r + sx] = 1;
                }
            }
        }
        for sy in 1..sh.saturating_sub(1) {
            let r = sy * sw;
            for sx in 0..sw {
                if closed[r + sx] == 0 && closed[r - sw + sx] != 0 && closed[r + sw + sx] != 0 {
                    closed[r + sx] = 1;
                }
            }
        }
        let opened = morph_open_rect(&closed, sw, sh, kw, kh);
        let mut visited = vec![false; sw * sh];
        let mut stack = Vec::new();
        for sy in 0..sh {
            for sx in 0..sw {
                let idx = sy * sw + sx;
                if opened[idx] != 0 && is_edge(sx, sy) {
                    visited[idx] = true;
                    stack.push(idx);
                }
            }
        }
        if stack.is_empty() {
            return;
        }
        let mut cleared_any = false;
        while let Some(idx) = stack.pop() {
            let (sx, sy) = (idx % sw, idx / sw);
            if mask[idx] != 0 {
                clear[(y0 + sy) * wu + (x0 + sx)] = true;
                cleared_any = true;
            }
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (sx as i32 + dx, sy as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= sw as i32 || ny >= sh as i32 {
                        continue;
                    }
                    let j = ny as usize * sw + nx as usize;
                    if opened[j] != 0 && !visited[j] {
                        visited[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        if cleared_any {
            edges_cleaned += 1;
        }
    };

    if touch_left {
        process_strip(0, 0, max_x, hu, min_thick_x, min_len_y, &|sx, _| sx <= 2);
    }
    if touch_right {
        let x0 = wu - max_x;
        process_strip(x0, 0, max_x, hu, min_thick_x, min_len_y, &|sx, _| sx + 3 >= max_x);
    }
    if touch_top {
        process_strip(0, 0, wu, max_y, min_len_x, min_thick_y, &|_, sy| sy <= 2);
    }
    if touch_bottom {
        let y0 = hu - max_y;
        process_strip(0, y0, wu, max_y, min_len_x, min_thick_y, &|_, sy| sy + 3 >= max_y);
    }

    if edges_cleaned > 0 {
        for (i, &c) in clear.iter().enumerate() {
            if c {
                lum[i] = 255;
            }
        }
        img.par_chunks_mut(3 * wu).enumerate().for_each(|(y, row)| {
            let base = y * wu;
            for x in 0..wu {
                if clear[base + x] {
                    row[x * 3..x * 3 + 3].copy_from_slice(&[255, 255, 255]);
                }
            }
        });
    }
    edges_cleaned
}

/// Remove specks, faint dirt, isolated dots and scanner-edge residue. Returns #removed.
fn despeckle(img: &mut RgbImage) -> usize {
    let (w, h) = img.dimensions();
    let n = (w * h) as usize;
    let mut lum: Vec<u8> = img.pixels().map(luma).collect();
    let border_strips = strip_solid_edge_borders(&mut lum, w, h, img);
    let mut lab = vec![0u32; n];
    let mut comps = vec![Comp { area: 0, dark: 0, x0: 0, y0: 0, x1: 0, y1: 0 }];
    let mut stack = Vec::new();
    for start in 0..n {
        if lum[start] >= 235 || lab[start] != 0 {
            continue;
        }
        let id = comps.len() as u32;
        let mut c = Comp { area: 0, dark: 0, x0: u32::MAX, y0: u32::MAX, x1: 0, y1: 0 };
        lab[start] = id;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = ((i % w as usize) as u32, (i / w as usize) as u32);
            c.area += 1;
            c.dark += (lum[i] < 160) as u32;
            c.x0 = c.x0.min(x);
            c.y0 = c.y0.min(y);
            c.x1 = c.x1.max(x);
            c.y1 = c.y1.max(y);
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let j = ny as usize * w as usize + nx as usize;
                    if lum[j] < 235 && lab[j] == 0 {
                        lab[j] = id;
                        stack.push(j);
                    }
                }
            }
        }
        comps.push(c);
    }
    let cell = 20u32;
    let gw = w.div_ceil(cell) as usize;
    let gh = h.div_ceil(cell) as usize;
    let mut grid = vec![0u32; gw * gh];
    for (i, &l) in lab.iter().enumerate() {
        if l != 0 {
            grid[(i / w as usize / cell as usize) * gw + (i % w as usize) / cell as usize] += 1;
        }
    }
    let (band_x, band_y) = ((w as f32 * 0.012) as u32, (h as f32 * 0.012) as u32);
    let rad = 40u32;
    let kill: Vec<bool> = comps
        .iter()
        .enumerate()
        .map(|(id, c)| {
            if id == 0 {
                return false;
            }
            let in_band = c.x1 < band_x || c.y1 < band_y || c.x0 + band_x > w || c.y0 + band_y > h;
            let in_wide = c.x1 < 3 * band_x || c.y1 < 3 * band_y || c.x0 + 3 * band_x > w || c.y0 + 3 * band_y > h;
            let (bw, bh) = (c.x1 - c.x0 + 1, c.y1 - c.y0 + 1);
            let thin = bw.min(bh) < 8 && bw.max(bh) > 6 * bw.min(bh);
            let edge_junk = in_wide && (c.dark < 150 || thin);
            let tiny = c.dark < 6;
            let faint = c.dark == 0 && c.area < 400;
            let mut isolated = false;
            if c.area < 80 {
                let (gx0, gy0) = ((c.x0.saturating_sub(rad) / cell) as usize, (c.y0.saturating_sub(rad) / cell) as usize);
                let gx1 = (((c.x1 + rad).min(w - 1)) / cell) as usize;
                let gy1 = (((c.y1 + rad).min(h - 1)) / cell) as usize;
                let mut sum = 0u32;
                for gy in gy0..=gy1.min(gh - 1) {
                    for gx in gx0..=gx1.min(gw - 1) {
                        sum += grid[gy * gw + gx];
                    }
                }
                isolated = sum <= c.area + 60;
            }
            in_band || edge_junk || tiny || faint || isolated
        })
        .collect();
    let removed = kill.iter().filter(|k| **k).count() + border_strips;
    let w_us = w as usize;
    img.par_chunks_mut(3 * w_us).enumerate().for_each(|(y, row)| {
        for x in 0..w_us {
            let l = lab[y * w_us + x];
            if l != 0 && kill[l as usize] {
                row[x * 3..x * 3 + 3].copy_from_slice(&[255, 255, 255]);
            }
        }
    });
    removed
}

/// Width of non-paper border on each side [top, bottom, left, right] (lid texture, paper-edge shadow).
fn paper_border(img: &RgbImage) -> [u32; 4] {
    let (w, h) = img.dimensions();
    let lum: Vec<u8> = img.pixels().map(luma).collect();
    let median = |mut v: Vec<u8>| -> u8 {
        if v.is_empty() {
            return 255;
        }
        v.sort_unstable();
        v[v.len() / 2]
    };
    let row_med = |y: u32| median((0..w).step_by(3).map(|x| lum[(y * w + x) as usize]).collect());
    let col_med = |x: u32| median((0..h).step_by(3).map(|y| lum[(y * w + x) as usize]).collect());
    let paper = median((h / 4..3 * h / 4).step_by(7).map(row_med).collect()) as i32;
    let mm = WORK_DPI / 25.4;
    let walk = |n: u32, f: &dyn Fn(u32) -> u8| -> u32 {
        let lim = n * 8 / 100;
        let mut last_dark: Option<u32> = None;
        let mut dark_count = 0u32;
        for k in 0..lim {
            if (f(k) as i32) < paper - 14 {
                last_dark = Some(k);
                dark_count += 1;
            } else if last_dark.map(|d| k - d > (1.5 * mm) as u32).unwrap_or(k > 4) {
                break;
            }
        }
        // Thin lines (< 8 px, ~0.7 mm at 300 dpi) near the edge are table/frame rules, not scanner borders.
        if dark_count < 8 {
            return 0;
        }
        last_dark.map(|d| d + 1 + mm as u32).unwrap_or(0)
    };
    [
        walk(h, &|k| row_med(k)),
        walk(h, &|k| row_med(h - 1 - k)),
        walk(w, &|k| col_med(k)),
        walk(w, &|k| col_med(w - 1 - k)),
    ]
}

// ───────────────────────────── page pipeline ─────────────────────────────

pub(crate) struct CleanedPage {
    pub report: ScanCleanPageReport,
    /// 600-dpi text mask in source orientation (0 = ink).
    pub mask: GrayImage,
    /// 300-dpi background in source orientation; `None` when pure white.
    pub background: Option<(RgbImage, bool)>,
}

#[cfg(test)]
pub(crate) fn clean_page(src: RgbImage, src_dpi: f32, page_index: usize, opts: &ScanCleanOptions) -> CleanedPage {
    clean_page_with_overlays(src, src_dpi, page_index, opts, false)
}

pub(crate) fn clean_page_with_overlays(
    src: RgbImage,
    src_dpi: f32,
    page_index: usize,
    opts: &ScanCleanOptions,
    has_overlays: bool,
) -> CleanedPage {
    let (ow, oh) = src.dimensions();
    let k = WORK_DPI / src_dpi;
    let (sw, sh) = (((ow as f32 * k).round() as u32).max(1), ((oh as f32 * k).round() as u32).max(1));
    let mut norm = src;

    let straighten_skipped = opts.straighten && has_overlays;
    let do_straighten = opts.straighten && !has_overlays;

    // measurement copy at 300 dpi (only needed for straightening or border detection)
    let small = if do_straighten || opts.remove_borders {
        Some(image::imageops::resize(&norm, sw, sh, image::imageops::FilterType::Triangle))
    } else {
        None
    };
    let (vertical, angle, ww, wh, field) = if do_straighten {
        let mut toned_s = small.as_ref().unwrap().clone();
        normalize(&mut toned_s, WORK_DPI);
        toned_s.par_chunks_mut(3).for_each(|p| {
            let o = tone_px([p[0] as f32, p[1] as f32, p[2] as f32], &TONE, opts.keep_color);
            p.copy_from_slice(&o);
        });
        let (a0, vertical) = skew_angle(&toned_s);
        let work = if vertical { orient(&toned_s) } else { toned_s };
        let angle = if vertical { skew_angle(&work).0 } else { a0 };
        let (ww, wh) = work.dimensions();
        let field = dewarp_field(&rotate_about_centre(&work, angle));
        drop(work);
        (vertical, angle, ww, wh, field)
    } else {
        (false, 0.0, sw, sh, Field::flat(sw as f32 / 2.0))
    };
    let warp_px = field.max_abs(ww as f32, wh as f32);
    let (sn, cs) = angle.to_radians().sin_cos();
    let geo = Geo { vertical, small_h: sh as f32, ww: ww as f32, wh: wh as f32, sn, cs, scale: ow as f32 / sw as f32, field };

    // scanner border on raw pixels (before normalization hides it)
    let border = if opts.remove_borders {
        let small_ref = small.as_ref().unwrap();
        let mut rawr = RgbImage::new(ww, wh);
        rawr.par_chunks_mut(3 * ww as usize).enumerate().for_each(|(v, row)| {
            for u in 0..ww as usize {
                let (x, y) = geo.map(u as f32, v as f32);
                let c = bilinear_rgb(small_ref, x / geo.scale, y / geo.scale);
                for kk in 0..3 {
                    row[u * 3 + kk] = c[kk] as u8;
                }
            }
        });
        paper_border(&rawr)
    } else {
        [0; 4]
    };
    drop(small);

    let bg = normalize(&mut norm, src_dpi);
    let nlum: Vec<u8> = norm.pixels().map(luma).collect();

    // 300-dpi cleaned page in the corrected frame
    let mut clean = RgbImage::new(ww, wh);
    clean.par_chunks_mut(3 * ww as usize).enumerate().for_each(|(v, row)| {
        for u in 0..ww as usize {
            let (x, y) = geo.map(u as f32, v as f32);
            let px = bicubic_rgb(&norm, x, y);
            let out = if bg.is_content(x, y) {
                content_tone_px(px, opts.keep_color)
            } else {
                tone_px(px, &TONE, opts.keep_color)
            };
            row[u * 3..u * 3 + 3].copy_from_slice(&out);
        }
    });
    let specks_removed = if opts.despeckle { despeckle(&mut clean) } else { 0 };
    let [bt, bb, bl, br] = border;
    if border != [0; 4] {
        let w_us = ww as usize;
        clean.par_chunks_mut(3 * w_us).enumerate().for_each(|(v, row)| {
            let v = v as u32;
            for u in 0..w_us {
                let u32_ = u as u32;
                if v < bt || v + bb >= wh || u32_ < bl || u32_ + br >= ww {
                    row[u * 3..u * 3 + 3].copy_from_slice(&[255, 255, 255]);
                }
            }
        });
    }
    let clean_l: Vec<u8> = clean.pixels().map(luma).collect();
    let kept = |u: i64, v: i64| -> bool {
        for dv in -1..=1 {
            for du in -1..=1 {
                let (a, b) = (u + du, v + dv);
                if a >= 0 && b >= 0 && a < ww as i64 && b < wh as i64 && clean_l[(b * ww as i64 + a) as usize] < 235 {
                    return true;
                }
            }
        }
        false
    };

    // 600-dpi text layer
    let thr = (150 + 15 * opts.text_weight.clamp(-2, 2)) as f32;
    let (mw, mh) = (ww * 2, wh * 2);
    let mut mask = GrayImage::from_pixel(mw, mh, Luma([255]));
    mask.par_chunks_mut(mw as usize).enumerate().for_each(|(vv, row)| {
        let v = (vv as f32 + 0.5) / 2.0 - 0.5;
        for (uu, px) in row.iter_mut().enumerate() {
            if !kept((uu / 2) as i64, (vv / 2) as i64) {
                continue;
            }
            let u = (uu as f32 + 0.5) / 2.0 - 0.5;
            let (x, y) = geo.map(u, v);
            if bg.is_content(x, y) {
                continue; // large continuous-tone fills/photos stay in the background layer
            }
            if bicubic_lum(&nlum, ow, oh, x, y) >= thr {
                continue;
            }
            if opts.keep_color && sat_of(bilinear_rgb(&norm, x, y)) > 45.0 {
                continue; // coloured ink stays in the background layer
            }
            *px = 0;
        }
    });
    drop(norm);
    drop(nlum);

    // background: drop neutral pixels the text layer already covers
    let mut cover = vec![false; (ww * wh) as usize];
    for v in 0..wh {
        for u in 0..ww {
            let m = |a: u32, b: u32| mask.get_pixel(a, b)[0] == 0;
            if m(2 * u, 2 * v) || m(2 * u + 1, 2 * v) || m(2 * u, 2 * v + 1) || m(2 * u + 1, 2 * v + 1) {
                for dv in -2i64..=2 {
                    for du in -2i64..=2 {
                        let (a, b) = (u as i64 + du, v as i64 + dv);
                        if a >= 0 && b >= 0 && a < ww as i64 && b < wh as i64 {
                            cover[(b * ww as i64 + a) as usize] = true;
                        }
                    }
                }
            }
        }
    }
    let mut nonwhite = 0usize;
    let mut colour_px = 0usize;
    for (i, px) in clean.pixels_mut().enumerate() {
        let sat = sat_of([px[0] as f32, px[1] as f32, px[2] as f32]);
        if cover[i] && sat < 40.0 {
            *px = Rgb([255, 255, 255]);
        }
        if luma(px) < 245 {
            nonwhite += 1;
        }
        if sat > 50.0 {
            colour_px += 1;
        }
    }
    let has_colour = colour_px > 300;
    let has_bg = nonwhite > 200;
    let (mask, clean) = if vertical { (unorient(&mask), unorient(&clean)) } else { (mask, clean) };
    let layers = match (has_bg, has_colour) {
        (false, _) => "text",
        (true, false) => "text+gray",
        (true, true) => "text+color",
    };
    CleanedPage {
        report: ScanCleanPageReport {
            page_index,
            skew_deg: angle,
            warp_px,
            specks_removed,
            layers: layers.into(),
            straighten_skipped,
        },
        mask,
        background: has_bg.then_some((clean, !has_colour)),
    }
}

// ───────────────────────────── PDF output ─────────────────────────────

fn encode_mask_g4(mask: &GrayImage) -> PdfResult<Vec<u8>> {
    let (w, h) = mask.dimensions();
    if w > u16::MAX as u32 || h == 0 {
        return Err(PdfError::Other("text layer too large for CCITT".into()));
    }
    let mut enc = fax::encoder::Encoder::new(fax::VecWriter::with_capacity((w * h / 64) as usize));
    for row in mask.as_raw().chunks_exact(w as usize) {
        enc.encode_line(row.iter().map(|&p| if p < 128 { fax::Color::Black } else { fax::Color::White }), w as u16)
            .map_err(|_| PdfError::Other("CCITT encode failed".into()))?;
    }
    let writer = enc.finish().map_err(|_| PdfError::Other("CCITT encode failed".into()))?;
    Ok(writer.finish())
}

fn encode_background(img: &RgbImage, gray: bool) -> PdfResult<Vec<u8>> {
    let (w, h) = img.dimensions();
    let mut out = Vec::new();
    let res = if gray {
        let g: GrayImage = ImageBuffer::from_fn(w, h, |x, y| Luma([luma(img.get_pixel(x, y))]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode_image(&g)
    } else {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80).encode_image(img)
    };
    res.map_err(|e| PdfError::Other(format!("background JPEG encode failed: {e}")))?;
    Ok(out)
}

/// Replace the scan image object by a Form XObject drawing background + text layer.
pub(crate) fn write_cleaned_page(doc: &mut Document, image_id: ObjectId, page: &CleanedPage) -> PdfResult<()> {
    let (fw, fh) = page.mask.dimensions();
    let mut d = Dictionary::new();
    d.set("Type", "XObject");
    d.set("Subtype", "Image");
    d.set("Width", fw as i64);
    d.set("Height", fh as i64);
    d.set("ImageMask", true);
    d.set("BitsPerComponent", 1i64);
    d.set("Filter", "CCITTFaxDecode");
    let mut dp = Dictionary::new();
    dp.set("K", -1i64);
    dp.set("Columns", fw as i64);
    dp.set("Rows", fh as i64);
    dp.set("BlackIs1", false);
    d.set("DecodeParms", Object::Dictionary(dp));
    let mut fg = Stream::new(d, encode_mask_g4(&page.mask)?);
    fg.allows_compression = false;
    let fg_id = doc.add_object(Object::Stream(fg));

    let mut xobj = Dictionary::new();
    xobj.set("Fg", Object::Reference(fg_id));
    let mut content = String::new();
    if let Some((ref img, gray)) = page.background {
        let (bw, bh) = img.dimensions();
        let mut d = Dictionary::new();
        d.set("Type", "XObject");
        d.set("Subtype", "Image");
        d.set("Width", bw as i64);
        d.set("Height", bh as i64);
        d.set("ColorSpace", if gray { "DeviceGray" } else { "DeviceRGB" });
        d.set("BitsPerComponent", 8i64);
        d.set("Filter", "DCTDecode");
        let mut bg = Stream::new(d, encode_background(img, gray)?);
        bg.allows_compression = false;
        xobj.set("Bg", Object::Reference(doc.add_object(Object::Stream(bg))));
        content.push_str("q /Bg Do Q ");
    }
    content.push_str("q 0 g /Fg Do Q");
    let mut res = Dictionary::new();
    res.set("XObject", Object::Dictionary(xobj));
    let mut fd = Dictionary::new();
    fd.set("Type", "XObject");
    fd.set("Subtype", "Form");
    fd.set("FormType", 1i64);
    fd.set("BBox", Object::Array(vec![0.into(), 0.into(), 1.into(), 1.into()]));
    fd.set("Resources", Object::Dictionary(res));
    doc.objects.insert(image_id, Object::Stream(Stream::new(fd, content.into_bytes())));
    Ok(())
}

/// Composite of both layers at 300 dpi, rotated to on-screen orientation.
fn composite_for_display(page: &CleanedPage, quarter_turns: u32) -> RgbImage {
    let (mw, mh) = page.mask.dimensions();
    let (w, h) = (mw / 2, mh / 2);
    let mut comp = match &page.background {
        Some((bg, _)) => bg.clone(),
        None => RgbImage::from_pixel(w, h, Rgb([255, 255, 255])),
    };
    comp.par_chunks_mut(3 * w as usize).enumerate().for_each(|(v, row)| {
        for u in 0..w as usize {
            let n = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .iter()
                .filter(|(a, b)| page.mask.get_pixel(2 * u as u32 + a, 2 * v as u32 + b)[0] == 0)
                .count() as u32;
            if n > 0 {
                for kk in 0..3 {
                    row[u * 3 + kk] = ((row[u * 3 + kk] as u32 * (4 - n)) / 4) as u8;
                }
            }
        }
    });
    rotate_quarter(comp, quarter_turns)
}

fn rotate_quarter(img: RgbImage, turns: u32) -> RgbImage {
    match turns % 4 {
        1 => image::imageops::rotate90(&img),
        2 => image::imageops::rotate180(&img),
        3 => image::imageops::rotate270(&img),
        _ => img,
    }
}

fn png_bytes(img: &RgbImage) -> PdfResult<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| PdfError::Other(format!("PNG encode failed: {e}")))?;
    Ok(out.into_inner())
}

/// Before (JPEG) / after (PNG) preview of one page at 300 dpi in on-screen orientation.
pub fn preview_scan_clean(
    bytes: &[u8],
    page_index: usize,
    opts: &ScanCleanOptions,
) -> PdfResult<(ScanCleanPageReport, Vec<u8>, Vec<u8>)> {
    let doc = Document::load_mem(bytes).map_err(|e| PdfError::Other(format!("lopdf load failed: {e}")))?;
    let cand = find_scan_candidates(&doc)
        .into_iter()
        .find(|c| c.page_index == page_index)
        .ok_or_else(|| PdfError::Other(format!("page {} is not a scanned page", page_index + 1)))?;
    let src = decode_candidate(&doc, &cand)?;
    let (sw, sh) = src.dimensions();
    let k = WORK_DPI / cand.dpi;
    let before = image::imageops::resize(
        &src,
        ((sw as f32 * k).round() as u32).max(1),
        ((sh as f32 * k).round() as u32).max(1),
        image::imageops::FilterType::Triangle,
    );
    let page = clean_page_with_overlays(src, cand.dpi, page_index, opts, cand.has_overlays);
    let after = composite_for_display(&page, cand.display_quarter_turns);
    let before = rotate_quarter(before, cand.display_quarter_turns);
    let mut before_jpg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut before_jpg, 85)
        .encode_image(&before)
        .map_err(|e| PdfError::Other(format!("preview JPEG encode failed: {e}")))?;
    Ok((page.report, before_jpg, png_bytes(&after)?))
}

/// Clean every selected scanned page; returns the rewritten PDF, per-page reports and the pages
/// skipped because their image could not be decoded.
pub fn clean_scanned_pages<F>(
    bytes: &[u8],
    opts: &ScanCleanOptions,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> PdfResult<(Vec<u8>, Vec<ScanCleanPageReport>, Vec<usize>)>
where
    F: FnMut(usize, usize, usize),
{
    let mut doc = Document::load_mem(bytes).map_err(|e| PdfError::Other(format!("lopdf load failed: {e}")))?;
    let mut cands = find_scan_candidates(&doc);
    let explicit_selection = opts.pages.is_some();
    if let Some(sel) = &opts.pages {
        let sel: HashSet<usize> = sel.iter().copied().collect();
        cands.retain(|c| sel.contains(&c.page_index));
    }
    if cands.is_empty() {
        return Err(PdfError::Other("no scanned pages to clean".into()));
    }
    // When cleaning "All scanned pages" (pages == None), skip full-page photo / cover pages.
    if !explicit_selection {
        cands.retain(|c| match decode_candidate(&doc, c) {
            Ok(img) => !is_photo_like(&img),
            Err(_) => true, // keep undecodable candidates so they are reported in `skipped`
        });
        if cands.is_empty() {
            return Err(PdfError::Other("no scanned pages to clean".into()));
        }
    }
    let total = cands.len();
    let mut reports = Vec::with_capacity(total);
    let mut skipped = Vec::new();
    // pages run one after another (each page is already parallel inside) to bound memory
    for (i, c) in cands.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(PdfError::Other("cancelled".into()));
        }
        on_progress(i, total, c.page_index);
        let Ok(src) = decode_candidate(&doc, c) else {
            skipped.push(c.page_index);
            continue;
        };
        let page = clean_page_with_overlays(src, c.dpi, c.page_index, opts, c.has_overlays);
        write_cleaned_page(&mut doc, c.image_id, &page)?;
        reports.push(page.report);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(PdfError::Other("cancelled".into()));
    }
    if reports.is_empty() {
        return Err(PdfError::Other("the scan images use a format that cannot be decoded".into()));
    }
    on_progress(total, total, cands.last().map(|c| c.page_index).unwrap_or(0));
    doc.prune_objects();
    let out = crate::compress::serialize_lopdf_doc(&mut doc)?;
    Ok((out, reports, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    /// Synthetic "scan": grey paper, dark text bars tilted by 1°, a speck and a dark border.
    fn synthetic_scan(w: u32, h: u32, tilt_deg: f32) -> RgbImage {
        let mut img = RgbImage::from_pixel(w, h, Rgb([214, 210, 200]));
        let t = tilt_deg.to_radians().tan();
        for line in 0..20 {
            let y0 = 150.0 + line as f32 * 60.0;
            for x in 100..w - 100 {
                if (x / 40) % 4 == 3 {
                    continue; // word gaps
                }
                let yc = y0 + (x as f32 - w as f32 / 2.0) * t;
                for dy in 0..14 {
                    let y = (yc as i32 + dy) as u32;
                    if y < h {
                        img.put_pixel(x, y, Rgb([40, 40, 45]));
                    }
                }
            }
        }
        for y in 0..h {
            for x in 0..12 {
                img.put_pixel(x, y, Rgb([30, 30, 30]));
            }
        }
        img.put_pixel(w / 2, h - 60, Rgb([60, 60, 60]));
        img.put_pixel(w / 2 + 1, h - 60, Rgb([60, 60, 60]));
        img
    }

    #[test]
    fn straightens_and_cleans_synthetic_scan() {
        let src = synthetic_scan(1400, 1500, 1.0);
        let page = clean_page(src, 300.0, 0, &ScanCleanOptions::default());
        assert!((page.report.skew_deg.abs() - 1.0).abs() < 0.15, "skew {}", page.report.skew_deg);
        // text layer exists and paper is white (no grey background layer needed)
        let ink = page.mask.pixels().filter(|p| p[0] == 0).count();
        assert!(ink > 10_000, "ink {ink}");
        assert!(page.background.is_none(), "background should be omitted, got {}", page.report.layers);
        // left scanner border removed from the text layer
        let (mw, mh) = page.mask.dimensions();
        let border_ink = (0..mh).filter(|&y| page.mask.get_pixel(5, y)[0] == 0).count();
        let rows: Vec<u32> = (0..mh).filter(|&y| page.mask.get_pixel(5, y)[0] == 0).collect();
        assert_eq!(border_ink, 0, "rows {rows:?} of {mh}, report {:?}", page.report);
        // lines are level: the first text row starts at the same height left and right
        let first_ink_row = |xc: u32| {
            (xc - 60..xc + 60)
                .filter_map(|x| (0..mh).find(|&y| page.mask.get_pixel(x, y)[0] == 0))
                .min()
                .unwrap_or(0) as i64
        };
        let (l, r) = (first_ink_row(mw / 2 - 700), first_ink_row(mw / 2 + 700));
        assert!((l - r).abs() <= 4, "left {l} right {r}");
    }

    #[test]
    fn colour_ink_goes_to_background() {
        let mut src = synthetic_scan(1200, 1200, 0.0);
        for y in 900..1000 {
            for x in 500..700 {
                src.put_pixel(x, y, Rgb([200, 30, 40]));
            }
        }
        let page = clean_page(src, 300.0, 0, &ScanCleanOptions::default());
        assert_eq!(page.report.layers, "text+color");
        let mono = ScanCleanOptions { keep_color: false, ..Default::default() };
        let mut src2 = synthetic_scan(1200, 1200, 0.0);
        for y in 900..1000 {
            for x in 500..700 {
                src2.put_pixel(x, y, Rgb([120, 20, 30]));
            }
        }
        let page2 = clean_page(src2, 300.0, 0, &mono);
        assert_ne!(page2.report.layers, "text+color");
    }

    /// One page per entry: the image it draws, plus optional typed text on top.
    fn scan_pdf(images: Vec<Stream>, pages: &[(usize, bool)]) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let ids: Vec<ObjectId> = images.into_iter().map(|s| doc.add_object(s)).collect();
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let tree = doc.new_object_id();
        let kids: Vec<Object> = pages
            .iter()
            .map(|&(img, typed)| {
                let mut ops = String::from("q 360 0 0 360 0 0 cm /Im0 Do Q");
                if typed {
                    ops.push_str(" BT /F1 12 Tf 40 300 Td (Typed letter) Tj ET");
                }
                let content = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
                doc.add_object(dictionary! {
                    "Type" => "Page", "Parent" => tree, "Contents" => content,
                    "MediaBox" => vec![0.into(), 0.into(), 360.into(), 360.into()],
                    "Resources" => dictionary! {
                        "XObject" => dictionary! { "Im0" => ids[img] },
                        "Font" => dictionary! { "F1" => font },
                    },
                })
                .into()
            })
            .collect();
        let count = kids.len() as i64;
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", root);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    fn jpeg_scan(tilt: f32) -> Stream {
        let img = synthetic_scan(1200, 1200, tilt);
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 85)
            .encode_image(&img)
            .unwrap();
        image_stream("DCTDecode", data)
    }

    fn image_stream(filter: &str, data: Vec<u8>) -> Stream {
        let mut s = Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 1200, "Height" => 1200,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => filter,
            },
            data,
        );
        s.allows_compression = false;
        s
    }

    fn clean_all(pdf: &[u8]) -> PdfResult<(Vec<u8>, Vec<ScanCleanPageReport>, Vec<usize>)> {
        clean_scanned_pages(pdf, &ScanCleanOptions::default(), &AtomicBool::new(false), |_, _, _| {})
    }

    #[test]
    fn image_shared_with_another_page_is_left_alone() {
        // Page 1 is a bare letterhead, page 2 types text over the same image, page 3 is a real scan.
        let pdf = scan_pdf(vec![jpeg_scan(0.0), jpeg_scan(1.0)], &[(0, false), (0, true), (1, false)]);
        let found: Vec<usize> = detect_scanned_pages(&pdf).unwrap().iter().map(|p| p.page_index).collect();
        assert_eq!(found, vec![2]);
    }

    #[test]
    fn page_that_cannot_be_decoded_is_skipped_and_reported() {
        let broken = image_stream("JPXDecode", vec![0u8; 64]);
        let pdf = scan_pdf(vec![broken, jpeg_scan(0.0)], &[(0, false), (1, false)]);
        let (_, reports, skipped) = clean_all(&pdf).unwrap();
        assert_eq!(reports.iter().map(|r| r.page_index).collect::<Vec<_>>(), vec![1]);
        assert_eq!(skipped, vec![0]);

        let only_broken = scan_pdf(vec![image_stream("JPXDecode", vec![0u8; 64])], &[(0, false)]);
        assert!(clean_all(&only_broken).is_err());
    }

    #[test]
    fn cancel_during_the_last_page_leaves_the_document_unchanged() {
        let pdf = scan_pdf(vec![jpeg_scan(0.0)], &[(0, false)]);
        let cancel = AtomicBool::new(false);
        let res = clean_scanned_pages(&pdf, &ScanCleanOptions::default(), &cancel, |_, _, _| {
            cancel.store(true, Ordering::Relaxed); // the user presses Cancel while page 1 is running
        });
        assert!(res.unwrap_err().to_string().contains("cancelled"));
    }

    /// Manual end-to-end run: SCAN_CLEAN_INPUT=in.pdf SCAN_CLEAN_OUTPUT=out.pdf
    /// cargo test --release --workspace scan_clean_real_file -- --ignored --nocapture
    #[test]
    #[ignore]
    fn scan_clean_real_file() {
        let (Ok(inp), Ok(outp)) = (std::env::var("SCAN_CLEAN_INPUT"), std::env::var("SCAN_CLEAN_OUTPUT")) else {
            return;
        };
        let bytes = std::fs::read(&inp).unwrap();
        let pages = detect_scanned_pages(&bytes).unwrap();
        println!("scanned pages: {:?}", pages.iter().map(|p| p.page_index + 1).collect::<Vec<_>>());
        if let Some(first) = pages.first() {
            let (rep, before, after) = preview_scan_clean(&bytes, first.page_index, &ScanCleanOptions::default()).unwrap();
            println!("preview {rep:?}: before {} KB, after {} KB", before.len() / 1024, after.len() / 1024);
            std::fs::write(format!("{outp}.after.png"), after).unwrap();
        }
        let t = std::time::Instant::now();
        let (out, reports, _) =
            clean_scanned_pages(&bytes, &ScanCleanOptions::default(), &AtomicBool::new(false), |_, _, _| {}).unwrap();
        for r in &reports {
            println!("{r:?}");
        }
        println!("{} -> {} KB in {:.1}s", bytes.len() / 1024, out.len() / 1024, t.elapsed().as_secs_f32());
        std::fs::write(outp, out).unwrap();
    }

    /// Helper: count ink pixels (mask == 0) in a 300-dpi coordinate rectangle `[x0..x1, y0..y1]`.
    fn mask_ink_in(mask: &GrayImage, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
        let mut n = 0usize;
        for y in (y0 * 2)..(y1 * 2).min(mask.height()) {
            for x in (x0 * 2)..(x1 * 2).min(mask.width()) {
                if mask.get_pixel(x, y)[0] == 0 {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn frame_touching_dark_border_preserves_frame_and_text() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([218, 214, 206]));
        // Solid dark scanner border on the left edge (28 px wide)
        for y in 0..h {
            for x in 0..28 {
                src.put_pixel(x, y, Rgb([25, 25, 25]));
            }
        }
        // Drawing frame extending from inside the page right into the dark border (thickness 4 px)
        for x in 0..1080 {
            for dy in 0..4 {
                src.put_pixel(x, 120 + dy, Rgb([35, 35, 35]));
                src.put_pixel(x, 1080 + dy, Rgb([35, 35, 35]));
            }
        }
        for y in 120..=1083 {
            for dx in 0..4 {
                src.put_pixel(1076 + dx, y, Rgb([35, 35, 35]));
                src.put_pixel(120 + dx, y, Rgb([35, 35, 35]));
            }
        }
        // Text strokes inside the frame, including a stroke directly touching the top frame line
        for x in 300..700 {
            if (x / 18) % 3 == 2 {
                continue;
            }
            for y in 123..155 {
                src.put_pixel(x, y, Rgb([35, 35, 40]));
            }
        }
        for line in 0..6 {
            let y0 = 300 + line * 80;
            for x in 200..900 {
                if (x / 24) % 4 == 3 {
                    continue;
                }
                for dy in 0..12 {
                    src.put_pixel(x, y0 + dy, Rgb([35, 35, 40]));
                }
            }
        }

        for remove_borders in [true, false] {
            let opts = ScanCleanOptions {
                straighten: false,
                remove_borders,
                ..Default::default()
            };
            let page = clean_page(src.clone(), 300.0, 0, &opts);
            // Dark scanner border must be gone (away from the horizontal frame lines)
            let border_left = mask_ink_in(&page.mask, 0, 200, 26, 900);
            assert_eq!(border_left, 0, "dark border remained when remove_borders={remove_borders}: {border_left}");
            // Frame lines (top, bottom, right, inner left) must stay intact
            assert!(
                mask_ink_in(&page.mask, 200, 118, 900, 126) > 2000,
                "top frame line lost when remove_borders={remove_borders}"
            );
            assert!(
                mask_ink_in(&page.mask, 200, 1078, 900, 1086) > 2000,
                "bottom frame line lost when remove_borders={remove_borders}"
            );
            assert!(
                mask_ink_in(&page.mask, 1074, 200, 1082, 900) > 2000,
                "right frame line lost when remove_borders={remove_borders}"
            );
            // Text touching the top frame line must survive
            assert!(
                mask_ink_in(&page.mask, 300, 126, 700, 156) > 5000,
                "text touching frame lost when remove_borders={remove_borders}"
            );
        }
    }

    #[test]
    fn table_line_touching_page_edge_without_border_is_preserved() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([218, 214, 206]));
        // Horizontal table rules reaching right to the left page edge (x = 0) with no dark border
        for &y0 in &[200u32, 400, 600, 800] {
            for x in 0..1000 {
                for dy in 0..4 {
                    src.put_pixel(x, y0 + dy, Rgb([35, 35, 35]));
                }
            }
        }
        // Vertical table rules, one right near x = 2..6 and one touching top edge y = 0
        for y in 200..=803 {
            for dx in 0..4 {
                src.put_pixel(2 + dx, y, Rgb([35, 35, 35]));
                src.put_pixel(996 + dx, y, Rgb([35, 35, 35]));
            }
        }
        for y in 0..=803 {
            for dx in 0..4 {
                src.put_pixel(500 + dx, y, Rgb([35, 35, 35]));
            }
        }

        for remove_borders in [true, false] {
            let opts = ScanCleanOptions {
                straighten: false,
                remove_borders,
                ..Default::default()
            };
            let page = clean_page(src.clone(), 300.0, 0, &opts);
            assert!(
                mask_ink_in(&page.mask, 20, 198, 950, 206) > 2000,
                "horizontal table rule lost when remove_borders={remove_borders}"
            );
            assert!(
                mask_ink_in(&page.mask, 0, 250, 8, 750) > 1000,
                "edge-hugging vertical table rule lost when remove_borders={remove_borders}"
            );
            assert!(
                mask_ink_in(&page.mask, 498, 20, 506, 750) > 2000,
                "top-touching vertical table rule lost when remove_borders={remove_borders}"
            );
        }
    }

    #[test]
    fn solid_dark_border_only_is_removed() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([218, 214, 206]));
        // Wide dark border on left (36 px > band_x) and top (32 px > band_y)
        for y in 0..h {
            for x in 0..36 {
                src.put_pixel(x, y, Rgb([25, 25, 25]));
            }
        }
        for y in 0..32 {
            for x in 0..w {
                src.put_pixel(x, y, Rgb([25, 25, 25]));
            }
        }
        // Body text in center
        for line in 0..8 {
            let y0 = 250 + line * 70;
            for x in 200..900 {
                if (x / 24) % 4 == 3 {
                    continue;
                }
                for dy in 0..12 {
                    src.put_pixel(x, y0 + dy, Rgb([35, 35, 40]));
                }
            }
        }

        for remove_borders in [true, false] {
            let opts = ScanCleanOptions {
                straighten: false,
                remove_borders,
                ..Default::default()
            };
            let page = clean_page(src.clone(), 300.0, 0, &opts);
            assert_eq!(
                mask_ink_in(&page.mask, 0, 0, 38, h),
                0,
                "left dark border remained when remove_borders={remove_borders}"
            );
            assert_eq!(
                mask_ink_in(&page.mask, 0, 0, w, 34),
                0,
                "top dark border remained when remove_borders={remove_borders}"
            );
            assert!(
                mask_ink_in(&page.mask, 200, 240, 900, 820) > 10_000,
                "body text lost when remove_borders={remove_borders}"
            );
        }
    }

    #[test]
    fn small_edge_specks_are_removed() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([218, 214, 206]));
        // Small speck clusters near left and right edges (inside band)
        for y in 400..412 {
            for x in 1..9 {
                src.put_pixel(x, y, Rgb([30, 30, 30]));
            }
        }
        for y in 700..710 {
            for x in (w - 8)..(w - 1) {
                src.put_pixel(x, y, Rgb([30, 30, 30]));
            }
        }
        let opts = ScanCleanOptions {
            straighten: false,
            remove_borders: false,
            ..Default::default()
        };
        let page = clean_page(src, 300.0, 0, &opts);
        assert_eq!(mask_ink_in(&page.mask, 0, 390, 16, 420), 0, "left edge speck remained");
        assert_eq!(mask_ink_in(&page.mask, w - 16, 690, w, 720), 0, "right edge speck remained");
    }

    /// Mean RGB inside `[x0..x1, y0..y1]` of a 300-dpi display composite.
    fn mean_rgb_in(img: &RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) -> [f32; 3] {
        let mut s = [0f64; 3];
        let mut n = 0u64;
        for y in y0..y1.min(img.height()) {
            for x in x0..x1.min(img.width()) {
                let p = img.get_pixel(x, y).0;
                for k in 0..3 {
                    s[k] += p[k] as f64;
                }
                n += 1;
            }
        }
        [
            (s[0] / n.max(1) as f64) as f32,
            (s[1] / n.max(1) as f64) as f32,
            (s[2] / n.max(1) as f64) as f32,
        ]
    }

    fn jpeg_stream_from_rgb(img: &RgbImage) -> Stream {
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 88)
            .encode_image(img)
            .unwrap();
        let mut s = Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => img.width() as i64, "Height" => img.height() as i64,
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
            },
            data,
        );
        s.allows_compression = false;
        s
    }

    #[test]
    fn gray_block_20mm_keeps_tone() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([242, 240, 236]));
        // Normal black text lines at top
        for line in 0..4 {
            let y0 = 100 + line * 50;
            for x in 120..1080 {
                if (x / 24) % 4 == 3 {
                    continue;
                }
                for dy in 0..12 {
                    src.put_pixel(x, y0 + dy, Rgb([35, 35, 40]));
                }
            }
        }
        // Solid gray-150 block, 20 mm wide (~236 px at 300 dpi)
        for y in 420..656 {
            for x in 420..656 {
                src.put_pixel(x, y, Rgb([150, 150, 150]));
            }
        }
        let opts = ScanCleanOptions {
            straighten: false,
            ..Default::default()
        };
        let page = clean_page(src, 300.0, 0, &opts);
        let comp = composite_for_display(&page, 0);
        let mean = mean_rgb_in(&comp, 460, 460, 616, 616);
        for k in 0..3 {
            assert!(
                (mean[k] - 150.0).abs() <= 15.0,
                "gray-150 interior channel {k} drifted to {:.1} (mean={mean:?})",
                mean[k]
            );
        }
    }

    #[test]
    fn color_block_20mm_keeps_hue_and_depth() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([242, 240, 236]));
        for line in 0..4 {
            let y0 = 100 + line * 50;
            for x in 120..1080 {
                if (x / 24) % 4 == 3 {
                    continue;
                }
                for dy in 0..12 {
                    src.put_pixel(x, y0 + dy, Rgb([35, 35, 40]));
                }
            }
        }
        // Solid deep blue (30, 60, 160) block, 20 mm wide (~236 px at 300 dpi)
        for y in 420..656 {
            for x in 420..656 {
                src.put_pixel(x, y, Rgb([30, 60, 160]));
            }
        }
        let opts = ScanCleanOptions {
            straighten: false,
            ..Default::default()
        };
        let page = clean_page(src, 300.0, 0, &opts);
        let comp = composite_for_display(&page, 0);
        let mean = mean_rgb_in(&comp, 460, 460, 616, 616);
        let target = [30.0f32, 60.0, 160.0];
        for k in 0..3 {
            assert!(
                (mean[k] - target[k]).abs() <= 30.0,
                "blue block channel {k} drifted: got {:.1}, expected {:.1} (mean={mean:?})",
                mean[k],
                target[k]
            );
        }
        assert!(mean[2] > mean[1] + 50.0 && mean[1] > mean[0] + 10.0, "hue lost: {mean:?}");
    }

    #[test]
    fn gradual_shadow_to_60_percent_still_turns_white() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::new(w, h);
        // Paper darkens gradually from 100% on the right to 60% on the left edge (book spine / uneven light)
        for y in 0..h {
            for x in 0..w {
                let f = 0.60 + 0.40 * (x as f32 / (w - 1) as f32);
                src.put_pixel(
                    x,
                    y,
                    Rgb([(240.0 * f) as u8, (236.0 * f) as u8, (230.0 * f) as u8]),
                );
            }
        }
        // Dark text across both bright and shadowed parts
        for line in 0..10 {
            let y0 = 150 + line * 90;
            for x in 100..1100 {
                if (x / 30) % 4 == 3 {
                    continue;
                }
                for dy in 0..14 {
                    src.put_pixel(x, y0 + dy, Rgb([28, 28, 30]));
                }
            }
        }
        let opts = ScanCleanOptions {
            straighten: false,
            remove_borders: false,
            ..Default::default()
        };
        let page = clean_page(src, 300.0, 0, &opts);
        let comp = composite_for_display(&page, 0);
        // Shadowed paper area near the left margin (between text lines) must turn white
        let left_paper = mean_rgb_in(&comp, 40, 180, 160, 225);
        for k in 0..3 {
            assert!(
                left_paper[k] >= 245.0,
                "shadowed 60% paper did not turn white: channel {k}={:.1} ({left_paper:?})",
                left_paper[k]
            );
        }
        assert!(page.background.is_none(), "shadowed paper left grey background: {}", page.report.layers);
    }

    #[test]
    fn photo_like_detects_cover_and_photo_and_skips_when_all_selected() {
        // Page 0: full-bleed coloured book cover
        let mut cover = RgbImage::from_pixel(1200, 1200, Rgb([30, 60, 160]));
        for y in 400..440 {
            for x in 300..900 {
                cover.put_pixel(x, y, Rgb([245, 245, 245]));
            }
        }
        // Page 1: full-page colourful photograph (smooth natural gradients & varied hues)
        let mut photo = RgbImage::new(1200, 1200);
        for y in 0..1200 {
            for x in 0..1200 {
                let r = (40 + ((x * 170) / 1200) + ((y * 30) / 1200)).min(255) as u8;
                let g = (70 + ((y * 130) / 1200)).min(255) as u8;
                let b = (160u32.saturating_sub((x * 110) / 1200) + ((y * 40) / 1200)).min(255) as u8;
                photo.put_pixel(x, y, Rgb([r, g, b]));
            }
        }
        // Page 2: normal scanned text document
        let doc_img = synthetic_scan(1200, 1200, 0.0);

        let pdf = scan_pdf(
            vec![
                jpeg_stream_from_rgb(&cover),
                jpeg_stream_from_rgb(&photo),
                jpeg_stream_from_rgb(&doc_img),
            ],
            &[(0, false), (1, false), (2, false)],
        );

        let infos = detect_scanned_pages(&pdf).unwrap();
        assert_eq!(infos.len(), 3);
        assert!(infos[0].photo_like, "full-bleed color cover should be photo_like");
        assert!(infos[1].photo_like, "full-page photo should be photo_like");
        assert!(!infos[2].photo_like, "text scan should not be photo_like");

        // Scope = all (pages: None) skips photo_like pages
        let (_, reports, _) = clean_all(&pdf).unwrap();
        assert_eq!(
            reports.iter().map(|r| r.page_index).collect::<Vec<_>>(),
            vec![2],
            "all-pages clean must skip photo_like pages"
        );

        // Explicit page selection (current page) still cleans the photo_like page
        let opts_single = ScanCleanOptions {
            pages: Some(vec![0]),
            straighten: false,
            ..Default::default()
        };
        let (_, reports_single, _) =
            clean_scanned_pages(&pdf, &opts_single, &AtomicBool::new(false), |_, _, _| {}).unwrap();
        assert_eq!(reports_single.len(), 1);
        assert_eq!(reports_single[0].page_index, 0);
    }

    #[test]
    fn document_with_half_page_photo_is_not_photo_like() {
        let (w, h) = (1200u32, 1200u32);
        let mut img = RgbImage::from_pixel(w, h, Rgb([232, 228, 220]));
        // Top half (50% of the page area): colourful photograph
        for y in 40..640 {
            for x in 60..1140 {
                let r = (30 + ((x * 190) / w)).min(255) as u8;
                let g = (60 + ((y * 140) / 640)).min(255) as u8;
                let b = (180u32.saturating_sub((x * 120) / w)) as u8;
                img.put_pixel(x, y, Rgb([r, g, b]));
            }
        }
        // Bottom half: normal text lines on paper
        for line in 0..8 {
            let y0 = 690 + line * 55;
            for x in 100..1100 {
                if (x / 28) % 4 == 3 {
                    continue;
                }
                for dy in 0..12 {
                    img.put_pixel(x, y0 + dy, Rgb([35, 35, 40]));
                }
            }
        }
        let pdf = scan_pdf(vec![jpeg_stream_from_rgb(&img)], &[(0, false)]);
        let infos = detect_scanned_pages(&pdf).unwrap();
        assert_eq!(infos.len(), 1);
        assert!(
            !infos[0].photo_like,
            "document page with a half-page photo must NOT be marked photo_like"
        );
    }

    fn scan_pdf_with_extras(img: Stream, extra_ops: &str, with_annot: bool) -> Vec<u8> {
        let mut doc = Document::with_version("1.5");
        let img_id = doc.add_object(img);
        let font = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        });
        let tree = doc.new_object_id();
        let ops = format!("q 360 0 0 360 0 0 cm /Im0 Do Q {extra_ops}");
        let content = doc.add_object(Stream::new(Dictionary::new(), ops.into_bytes()));
        let mut page_dict = dictionary! {
            "Type" => "Page", "Parent" => tree, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 360.into(), 360.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! { "Im0" => img_id },
                "Font" => dictionary! { "F1" => font },
            },
        };
        if with_annot {
            let annot = doc.add_object(dictionary! {
                "Type" => "Annot",
                "Subtype" => "Text",
                "Rect" => vec![50.into(), 50.into(), 80.into(), 80.into()],
                "Contents" => Object::string_literal("Note"),
            });
            page_dict.set("Annots", vec![Object::Reference(annot)]);
        }
        let page_id = doc.add_object(page_dict);
        doc.objects.insert(
            tree,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page_id)], "Count" => 1 }),
        );
        let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", root);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn skewed_scan_with_invisible_ocr_is_not_straightened() {
        let pdf = scan_pdf_with_extras(
            jpeg_scan(1.5),
            "BT /F1 12 Tf 3 Tr 40 300 Td (Hidden OCR layer) Tj ET",
            false,
        );
        let (rep, _, _) = preview_scan_clean(&pdf, 0, &ScanCleanOptions::default()).unwrap();
        assert!(rep.straighten_skipped, "preview should report straighten_skipped");
        assert_eq!(rep.skew_deg, 0.0, "page with invisible OCR must not be rotated");
        assert_eq!(rep.warp_px, 0.0, "page with invisible OCR must not be dewarped");

        let (_, reports, _) = clean_all(&pdf).unwrap();
        assert_eq!(reports.len(), 1);
        assert!(reports[0].straighten_skipped);
        assert_eq!(reports[0].skew_deg, 0.0);
        assert_eq!(reports[0].warp_px, 0.0);
    }

    #[test]
    fn skewed_scan_without_overlays_is_straightened() {
        let pdf = scan_pdf_with_extras(jpeg_scan(1.5), "", false);
        let (_, reports, _) = clean_all(&pdf).unwrap();
        assert_eq!(reports.len(), 1);
        assert!(!reports[0].straighten_skipped);
        assert!(
            (reports[0].skew_deg.abs() - 1.5).abs() < 0.2,
            "clean skewed scan should still be straightened, got skew={}",
            reports[0].skew_deg
        );
    }

    #[test]
    fn stamp_only_page_is_not_rotated() {
        let (w, h) = (1200u32, 1200u32);
        let mut src = RgbImage::from_pixel(w, h, Rgb([235, 232, 226]));
        // Draw a round stamp (concentric rings + radial ticks) in the middle of the page
        let (cx, cy) = (600.0f32, 600.0f32);
        for y in 400..800 {
            for x in 400..800 {
                let dx = x as f32 - cx;
                let dy = y as f32 - cy;
                let r = (dx * dx + dy * dy).sqrt();
                let on_outer = (r - 170.0).abs() <= 5.0;
                let on_inner = (r - 115.0).abs() <= 3.5;
                let ang = dy.atan2(dx);
                let on_glyph = r > 125.0 && r < 160.0 && ((ang * 18.0).sin() > 0.35);
                if on_outer || on_inner || on_glyph {
                    src.put_pixel(x, y, Rgb([45, 45, 50]));
                }
            }
        }
        let page = clean_page(src, 300.0, 0, &ScanCleanOptions::default());
        assert_eq!(
            page.report.skew_deg, 0.0,
            "page with only a round stamp should not be rotated, got {}",
            page.report.skew_deg
        );
    }

    #[test]
    fn skewed_scan_with_annotation_or_vector_is_not_straightened() {
        let pdf_annot = scan_pdf_with_extras(jpeg_scan(1.5), "", true);
        let (_, rep_annot, _) = clean_all(&pdf_annot).unwrap();
        assert_eq!(rep_annot.len(), 1);
        assert!(rep_annot[0].straighten_skipped, "annotated page must skip straightening");
        assert_eq!(rep_annot[0].skew_deg, 0.0);
        assert_eq!(rep_annot[0].warp_px, 0.0);

        // Vector whiteout rectangle drawn on top of the scan
        let pdf_vec = scan_pdf_with_extras(jpeg_scan(1.5), "q 1 g 50 50 120 30 re f Q", false);
        let (_, rep_vec, _) = clean_all(&pdf_vec).unwrap();
        assert_eq!(rep_vec.len(), 1);
        assert!(rep_vec[0].straighten_skipped, "page with vector drawing must skip straightening");
        assert_eq!(rep_vec[0].skew_deg, 0.0);
        assert_eq!(rep_vec[0].warp_px, 0.0);
    }
}
