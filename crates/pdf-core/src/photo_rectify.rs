//! Document page quadrilateral detection and perspective rectification for camera photos.

use crate::compress::MAX_DECOMPRESS_BYTES;
use crate::types::{PdfError, PdfResult};
use image::RgbImage;
use rayon::prelude::*;
use std::collections::VecDeque;

/// Four corners TL, TR, BR, BL of the document sheet in normalized 0..=1 image coordinates.
pub type PageQuad = [[f32; 2]; 4];

#[derive(Debug, Clone, PartialEq)]
pub struct QuadDetection {
    pub quad: PageQuad,
    /// True only when the detection is genuinely reliable; false prompts the user to review corners.
    pub confident: bool,
}

#[derive(Debug, Clone)]
pub struct RectifiedPage {
    pub image: RgbImage,
    pub dpi: f32,
    pub width_pt: f32,
    pub height_pt: f32,
}

const FULL_FRAME_QUAD: PageQuad = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

// ──────────────────────── Quad Validation & Geometry ────────────────────────

/// Returns true if `quad` is a valid, convex, non-degenerate, clockwise TL->TR->BR->BL quad in `0..=1`.
pub fn is_valid_quad(quad: &PageQuad) -> bool {
    for &[x, y] in quad {
        if !x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y)
        {
            return false;
        }
    }

    let mut edges = [[0.0f32; 2]; 4];
    let mut lens = [0.0f32; 4];
    for i in 0..4 {
        let a = quad[i];
        let b = quad[(i + 1) % 4];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if !len.is_finite() || len < 0.01 {
            return false;
        }
        edges[i] = [dx, dy];
        lens[i] = len;
    }

    // In screen coordinates (x right, y down), clockwise TL->TR->BR->BL requires strictly
    // positive cross products at every vertex.
    for i in 0..4 {
        let prev = edges[(i + 3) % 4];
        let next = edges[i];
        let cross = prev[0] * next[1] - prev[1] * next[0];
        let sin_angle = cross / (lens[(i + 3) % 4] * lens[i]);
        if !sin_angle.is_finite() || sin_angle < 0.05 {
            return false;
        }
    }

    let area = quad_signed_area(quad);
    area.is_finite() && area >= 0.001
}

#[inline]
fn quad_signed_area(quad: &PageQuad) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..4 {
        let a = quad[i];
        let b = quad[(i + 1) % 4];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

/// Orders four convex vertices clockwise starting at TL (minimum `x + y`).
fn order_quad_canonical(mut pts: PageQuad) -> PageQuad {
    let cx = (pts[0][0] + pts[1][0] + pts[2][0] + pts[3][0]) * 0.25;
    let cy = (pts[0][1] + pts[1][1] + pts[2][1] + pts[3][1]) * 0.25;
    pts.sort_by(|a, b| {
        let aa = (a[1] - cy).atan2(a[0] - cx);
        let ba = (b[1] - cy).atan2(b[0] - cx);
        aa.total_cmp(&ba)
    });
    let mut best = 0usize;
    let mut best_key = (f32::INFINITY, f32::INFINITY, f32::INFINITY);
    for (i, p) in pts.iter().enumerate() {
        let key = (p[0] + p[1], p[1], p[0]);
        if key.0 < best_key.0 - 1e-6
            || ((key.0 - best_key.0).abs() <= 1e-6
                && (key.1 < best_key.1 - 1e-6
                    || ((key.1 - best_key.1).abs() <= 1e-6 && key.2 < best_key.2)))
        {
            best_key = key;
            best = i;
        }
    }
    [
        pts[best],
        pts[(best + 1) % 4],
        pts[(best + 2) % 4],
        pts[(best + 3) % 4],
    ]
}

/// Checks whether a quad is convex, clockwise, and projectively plausible for a real document
/// sheet (rejecting near-triangles, narrow ribbons, extreme edge-length ratios, and impossible
/// perspective distortions in isotropic pixel coordinates).
fn is_geometrically_plausible_unclamped(
    quad: &PageQuad,
    wf: f32,
    hf: f32,
    max_cos_abs: f32,
) -> bool {
    let mut in_bounds = 0usize;
    for &[x, y] in quad {
        if !x.is_finite() || !y.is_finite() || x < -0.28 || x > 1.28 || y < -0.28 || y > 1.28 {
            return false;
        }
        if (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y) {
            in_bounds += 1;
        }
    }
    if in_bounds < 2 {
        return false;
    }

    let area = quad_signed_area(quad);
    if !area.is_finite() || !(0.07..=1.35).contains(&area) {
        return false;
    }

    // Evaluate angles, edge length ratios, and diagonal balance in isotropic pixel coordinates.
    let pts = [
        [quad[0][0] * wf, quad[0][1] * hf],
        [quad[1][0] * wf, quad[1][1] * hf],
        [quad[2][0] * wf, quad[2][1] * hf],
        [quad[3][0] * wf, quad[3][1] * hf],
    ];
    let min_dim = wf.min(hf).max(1.0);
    let mut edges = [[0.0f32; 2]; 4];
    let mut lens = [0.0f32; 4];
    for i in 0..4 {
        let dx = pts[(i + 1) % 4][0] - pts[i][0];
        let dy = pts[(i + 1) % 4][1] - pts[i][1];
        let len = dx.hypot(dy);
        if !len.is_finite() || len < min_dim * 0.08 {
            return false;
        }
        edges[i] = [dx, dy];
        lens[i] = len;
    }

    for i in 0..4 {
        let prev = edges[(i + 3) % 4];
        let next = edges[i];
        let cross = prev[0] * next[1] - prev[1] * next[0];
        let denom = lens[(i + 3) % 4] * lens[i];
        if cross <= 0.0 {
            return false;
        }
        let cos_ext = (prev[0] * next[0] + prev[1] * next[1]) / denom;
        if cos_ext.abs() > max_cos_abs {
            return false;
        }
    }

    // Opposite edge lengths of a real perspective-projected rectangle (up to ~40 deg tilt)
    // cannot diverge wildly (kills near-triangles and wedge distortions).
    let opp_w = lens[0].max(lens[2]) / lens[0].min(lens[2]).max(1e-4);
    let opp_h = lens[1].max(lens[3]) / lens[1].min(lens[3]).max(1e-4);
    if opp_w > 2.20 || opp_h > 2.20 {
        return false;
    }
    // Reject absurd thin strips slicing across text while keeping long receipts and ID cards.
    let rough_aspect = (lens[0] + lens[2]) / (lens[1] + lens[3]).max(1e-4);
    if !(0.18..=5.5).contains(&rough_aspect) {
        return false;
    }

    // Diagonal intersection balance: for a real perspective rectangle, the diagonals bisect each
    // other up to depth ratio Z_max / Z_min, so both parameters stay well inside [0.20, 0.80].
    let d1x = pts[2][0] - pts[0][0];
    let d1y = pts[2][1] - pts[0][1];
    let d2x = pts[3][0] - pts[1][0];
    let d2y = pts[3][1] - pts[1][1];
    let det = d1x * d2y - d1y * d2x;
    if det.abs() < 1e-4 {
        return false;
    }
    let rx = pts[1][0] - pts[0][0];
    let ry = pts[1][1] - pts[0][1];
    let t1 = (rx * d2y - ry * d2x) / det;
    let t2 = (rx * d1y - ry * d1x) / det;
    (0.20..=0.80).contains(&t1) && (0.20..=0.80).contains(&t2)
}

/// Clips a convex polygon against `[0, 1] x [0, 1]` using Sutherland-Hodgman.
fn clip_polygon_to_unit_square(poly: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let clip_half_plane = |pts: &[[f32; 2]], inside: &dyn Fn([f32; 2]) -> f32| -> Vec<[f32; 2]> {
        if pts.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(pts.len() + 2);
        let n = pts.len();
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            let da = inside(a);
            let db = inside(b);
            if da >= 0.0 {
                out.push(a);
                if db < 0.0 {
                    let t = da / (da - db);
                    out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
                }
            } else if db >= 0.0 {
                let t = da / (da - db);
                out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
        out
    };
    let mut cur = poly.to_vec();
    cur = clip_half_plane(&cur, &|p| p[0]);
    cur = clip_half_plane(&cur, &|p| 1.0 - p[0]);
    cur = clip_half_plane(&cur, &|p| p[1]);
    cur = clip_half_plane(&cur, &|p| 1.0 - p[1]);
    cur
}

fn reduce_convex_poly_to_quad(poly: &[[f32; 2]]) -> Option<PageQuad> {
    if poly.len() < 4 {
        return None;
    }
    let mut pts = poly.to_vec();
    while pts.len() > 4 {
        let n = pts.len();
        let mut drop_idx = 0usize;
        let mut min_area = f32::INFINITY;
        for i in 0..n {
            let a = pts[(i + n - 1) % n];
            let b = pts[i];
            let c = pts[(i + 1) % n];
            let tri = 0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs();
            if tri < min_area {
                min_area = tri;
                drop_idx = i;
            }
        }
        pts.remove(drop_idx);
    }
    Some(order_quad_canonical([pts[0], pts[1], pts[2], pts[3]]))
}

/// Clamps a detected quad into `0..=1`, returning `(clamped_quad, was_clipped)`.
fn clamp_quad_to_frame(raw: &PageQuad) -> (PageQuad, bool) {
    let was_clipped = raw
        .iter()
        .any(|p| p[0] < -0.002 || p[0] > 1.002 || p[1] < -0.002 || p[1] > 1.002);
    let mut clamped = *raw;
    for p in &mut clamped {
        p[0] = p[0].clamp(0.0, 1.0);
        p[1] = p[1].clamp(0.0, 1.0);
    }
    clamped = order_quad_canonical(clamped);
    if is_valid_quad(&clamped) {
        return (clamped, was_clipped);
    }
    let clipped = clip_polygon_to_unit_square(raw);
    if let Some(q) = reduce_convex_poly_to_quad(&clipped) {
        let mut q2 = q;
        for p in &mut q2 {
            p[0] = p[0].clamp(0.0, 1.0);
            p[1] = p[1].clamp(0.0, 1.0);
        }
        q2 = order_quad_canonical(q2);
        if is_valid_quad(&q2) {
            return (q2, true);
        }
    }
    (FULL_FRAME_QUAD, true)
}

#[derive(Clone, Copy, Debug)]
struct Line2D {
    /// Unit normal `(nx, ny)` with `nx * x + ny * y = rho`, angle in `[0, pi)`.
    nx: f32,
    ny: f32,
    rho: f32,
    theta: f32,
    strength: f32,
}

impl Line2D {
    fn from_points(p0: [f32; 2], p1: [f32; 2], strength: f32) -> Option<Self> {
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = dx.hypot(dy);
        if len < 1e-4 {
            return None;
        }
        let mut nx = -dy / len;
        let mut ny = dx / len;
        if ny < 0.0 || (ny == 0.0 && nx < 0.0) {
            nx = -nx;
            ny = -ny;
        }
        let rho = nx * p0[0] + ny * p0[1];
        let mut theta = ny.atan2(nx);
        if theta < 0.0 {
            theta += std::f32::consts::PI;
        }
        Some(Self {
            nx,
            ny,
            rho,
            theta,
            strength,
        })
    }

    fn from_theta_rho(theta: f32, rho: f32, strength: f32) -> Self {
        let mut t = theta.rem_euclid(std::f32::consts::PI);
        let mut r = rho;
        if t >= std::f32::consts::PI {
            t -= std::f32::consts::PI;
            r = -r;
        }
        Self {
            nx: t.cos(),
            ny: t.sin(),
            rho: r,
            theta: t,
            strength,
        }
    }

    fn intersect(&self, other: &Self) -> Option<[f32; 2]> {
        let det = self.nx * other.ny - self.ny * other.nx;
        if det.abs() < 1e-4 {
            return None;
        }
        let x = (self.rho * other.ny - self.ny * other.rho) / det;
        let y = (self.nx * other.rho - self.rho * other.nx) / det;
        if x.is_finite() && y.is_finite() {
            Some([x, y])
        } else {
            None
        }
    }

    fn signed_dist(&self, x: f32, y: f32) -> f32 {
        self.nx * x + self.ny * y - self.rho
    }
}

#[inline]
fn angle_diff_pi(a: f32, b: f32) -> f32 {
    let d = (a - b).abs() % std::f32::consts::PI;
    d.min(std::f32::consts::PI - d)
}

// ──────────────────────── Working Image & Feature Extraction ────────────────────────

struct WorkImage {
    w: usize,
    h: usize,
    diag: f32,
    /// Smoothed raw luminance (for contact shadows & fine edges).
    luma_raw: Vec<f32>,
    /// Text-suppressed morphologically closed channels (erases printed text & thin tables).
    luma_closed: Vec<f32>,
    o1_closed: Vec<f32>,
    o2_closed: Vec<f32>,
    /// Shadow-invariant chromaticity `(r, g)` scaled to `0..255` from closed RGB.
    rg_r: Vec<f32>,
    rg_g: Vec<f32>,
    /// Raw and text-suppressed multi-channel gradients (per-pixel scale, Sobel/8).
    gx_raw: Vec<f32>,
    gy_raw: Vec<f32>,
    mag_raw: Vec<f32>,
    gx_clean: Vec<f32>,
    gy_clean: Vec<f32>,
    mag_clean: Vec<f32>,
    /// Text/thin-ink indicator (`1` where crisp dark ink stroke sits on lighter paper).
    ink_mask: Vec<u8>,
    /// Local smoothness range on closed image (low on paper, high on plaid/clutter).
    local_range: Vec<f32>,
    noise_floor: f32,
}

impl WorkImage {
    fn from_rgb(img: &RgbImage, max_dim: usize) -> Self {
        let src_w = img.width() as usize;
        let src_h = img.height() as usize;
        let long_side = src_w.max(src_h);
        let (w, h) = if long_side <= max_dim {
            (src_w, src_h)
        } else {
            let scale = max_dim as f64 / long_side as f64;
            (
                ((src_w as f64 * scale).round() as usize).max(16),
                ((src_h as f64 * scale).round() as usize).max(16),
            )
        };

        let raw_buf = img.as_raw();
        let n = w * h;
        let mut r_plane = vec![0.0f32; n];
        let mut g_plane = vec![0.0f32; n];
        let mut b_plane = vec![0.0f32; n];

        if w == src_w && h == src_h {
            for i in 0..n {
                let b = i * 3;
                r_plane[i] = raw_buf[b] as f32;
                g_plane[i] = raw_buf[b + 1] as f32;
                b_plane[i] = raw_buf[b + 2] as f32;
            }
        } else {
            // Fast parallel area-averaging downsample suppresses noise & fine text aliasing.
            let rows: Vec<(Vec<f32>, Vec<f32>, Vec<f32>)> = (0..h)
                .into_par_iter()
                .map(|y| {
                    let sy0 = (y * src_h) / h;
                    let sy1 = ((y + 1) * src_h).div_ceil(h).max(sy0 + 1).min(src_h);
                    let mut rr = vec![0.0f32; w];
                    let mut gg = vec![0.0f32; w];
                    let mut bb = vec![0.0f32; w];
                    for x in 0..w {
                        let sx0 = (x * src_w) / w;
                        let sx1 = ((x + 1) * src_w).div_ceil(w).max(sx0 + 1).min(src_w);
                        let mut sr = 0u32;
                        let mut sg = 0u32;
                        let mut sb = 0u32;
                        let mut cnt = 0u32;
                        for sy in sy0..sy1 {
                            let row_off = sy * src_w * 3;
                            for sx in sx0..sx1 {
                                let p = row_off + sx * 3;
                                sr += raw_buf[p] as u32;
                                sg += raw_buf[p + 1] as u32;
                                sb += raw_buf[p + 2] as u32;
                                cnt += 1;
                            }
                        }
                        let inv = 1.0 / cnt.max(1) as f32;
                        rr[x] = sr as f32 * inv;
                        gg[x] = sg as f32 * inv;
                        bb[x] = sb as f32 * inv;
                    }
                    (rr, gg, bb)
                })
                .collect();
            for (y, (rr, gg, bb)) in rows.into_iter().enumerate() {
                let off = y * w;
                r_plane[off..off + w].copy_from_slice(&rr);
                g_plane[off..off + w].copy_from_slice(&gg);
                b_plane[off..off + w].copy_from_slice(&bb);
            }
        }

        // Light 5-tap binomial smooth on raw planes for clean Sobel gradients.
        let r_sm = binomial_blur_5(&r_plane, w, h);
        let g_sm = binomial_blur_5(&g_plane, w, h);
        let b_sm = binomial_blur_5(&b_plane, w, h);

        let mut luma_raw = vec![0.0f32; n];
        let mut o1_raw = vec![0.0f32; n];
        let mut o2_raw = vec![0.0f32; n];
        for i in 0..n {
            let (r, g, b) = (r_sm[i], g_sm[i], b_sm[i]);
            luma_raw[i] = 0.299 * r + 0.587 * g + 0.114 * b;
            o1_raw[i] = r - g;
            o2_raw[i] = 0.5 * (r + g) - b;
        }

        // Morphological closing (dilate then erode) erases text strokes and thin printed borders.
        // Run all 3 channels in parallel for speed on high-res photos.
        let close_rad = (w.max(h) / 130).clamp(3, 6);
        let closed_rgb: Vec<Vec<f32>> = [&r_plane, &g_plane, &b_plane]
            .into_par_iter()
            .map(|ch| binomial_blur_5(&morph_close_2d(ch, w, h, close_rad), w, h))
            .collect();
        let (r_cl, g_cl, b_cl) = (&closed_rgb[0], &closed_rgb[1], &closed_rgb[2]);

        let mut luma_closed = vec![0.0f32; n];
        let mut o1_closed = vec![0.0f32; n];
        let mut o2_closed = vec![0.0f32; n];
        let mut rg_r = vec![0.0f32; n];
        let mut rg_g = vec![0.0f32; n];
        let mut ink_mask = vec![0u8; n];
        for i in 0..n {
            let (r, g, b) = (r_cl[i], g_cl[i], b_cl[i]);
            luma_closed[i] = 0.299 * r + 0.587 * g + 0.114 * b;
            o1_closed[i] = r - g;
            o2_closed[i] = 0.5 * (r + g) - b;
            let s = r + g + b + 28.0;
            rg_r[i] = r / s * 255.0;
            rg_g[i] = g / s * 255.0;
            // Crisp dark text/table ink OR saturated red stamp / blue signature ink on paper.
            let max_ch_drop = (r - r_sm[i])
                .max(g - g_sm[i])
                .max(b - b_sm[i]);
            if (luma_closed[i] - luma_raw[i] > 22.0 || max_ch_drop > 28.0)
                && luma_closed[i] > 115.0
            {
                ink_mask[i] = 1;
            }
        }

        // Multi-channel max-magnitude Sobel gradients (run raw & clean in parallel).
        let ((gx_raw, gy_raw, mag_raw), (gx_clean, gy_clean, mag_clean)) = rayon::join(
            || multichannel_sobel(&luma_raw, &o1_raw, &o2_raw, None, None, w, h),
            || {
                multichannel_sobel(
                    &luma_closed,
                    &o1_closed,
                    &o2_closed,
                    Some(&rg_r),
                    Some(&rg_g),
                    w,
                    h,
                )
            },
        );

        // Local range on closed image distinguishes smooth paper from plaid/clutter (parallel across channels).
        let range_rad = (w.max(h) / 110).clamp(4, 7);
        let ranges: Vec<Vec<f32>> = [&luma_closed, &o1_closed, &o2_closed]
            .into_par_iter()
            .map(|ch| {
                let mx = dilate_2d(ch, w, h, range_rad);
                let mn = erode_2d(ch, w, h, range_rad);
                mx.into_iter().zip(mn).map(|(a, b)| a - b).collect()
            })
            .collect();
        let mut local_range = vec![0.0f32; n];
        for i in 0..n {
            local_range[i] = ranges[0][i]
                .max(1.2 * ranges[1][i])
                .max(1.2 * ranges[2][i]);
        }

        // Noise floor from median gradient on a coarse grid.
        let mut g_samples = Vec::with_capacity(4096);
        let step = (w.min(h) / 64).max(1);
        for y in (2..h.saturating_sub(2)).step_by(step) {
            for x in (2..w.saturating_sub(2)).step_by(step) {
                g_samples.push(mag_raw[y * w + x]);
            }
        }
        g_samples.sort_by(|a, b| a.total_cmp(b));
        let noise_floor = if g_samples.is_empty() {
            4.0
        } else {
            g_samples[g_samples.len() / 2].clamp(1.5, 18.0)
        };

        Self {
            w,
            h,
            diag: (w as f32).hypot(h as f32),
            luma_raw,
            luma_closed,
            o1_closed,
            o2_closed,
            rg_r,
            rg_g,
            gx_raw,
            gy_raw,
            mag_raw,
            gx_clean,
            gy_clean,
            mag_clean,
            ink_mask,
            local_range,
            noise_floor,
        }
    }

    #[inline]
    fn sample_f32(&self, plane: &[f32], x: f32, y: f32) -> f32 {
        let xi = (x.round() as isize).clamp(0, self.w as isize - 1) as usize;
        let yi = (y.round() as isize).clamp(0, self.h as isize - 1) as usize;
        plane[yi * self.w + xi]
    }

    #[inline]
    fn sample_closed_color(&self, x: f32, y: f32) -> [f32; 3] {
        let xi = (x.round() as isize).clamp(0, self.w as isize - 1) as usize;
        let yi = (y.round() as isize).clamp(0, self.h as isize - 1) as usize;
        let idx = yi * self.w + xi;
        [
            self.luma_closed[idx],
            self.o1_closed[idx],
            self.o2_closed[idx],
        ]
    }

    #[inline]
    fn sample_rg(&self, x: f32, y: f32) -> [f32; 2] {
        let xi = (x.round() as isize).clamp(0, self.w as isize - 1) as usize;
        let yi = (y.round() as isize).clamp(0, self.h as isize - 1) as usize;
        let idx = yi * self.w + xi;
        [self.rg_r[idx], self.rg_g[idx]]
    }
}

fn binomial_blur_5(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    let wm1 = w - 1;
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let x_m2 = x.saturating_sub(2);
            let x_m1 = x.saturating_sub(1);
            let x_p1 = (x + 1).min(wm1);
            let x_p2 = (x + 2).min(wm1);
            tmp[row + x] = (src[row + x_m2]
                + 4.0 * src[row + x_m1]
                + 6.0 * src[row + x]
                + 4.0 * src[row + x_p1]
                + src[row + x_p2])
                * (1.0 / 16.0);
        }
    }
    let mut out = vec![0.0f32; w * h];
    let hm1 = h - 1;
    for y in 0..h {
        let y_m2 = y.saturating_sub(2) * w;
        let y_m1 = y.saturating_sub(1) * w;
        let y_0 = y * w;
        let y_p1 = (y + 1).min(hm1) * w;
        let y_p2 = (y + 2).min(hm1) * w;
        for x in 0..w {
            out[y_0 + x] = (tmp[y_m2 + x]
                + 4.0 * tmp[y_m1 + x]
                + 6.0 * tmp[y_0 + x]
                + 4.0 * tmp[y_p1 + x]
                + tmp[y_p2 + x])
                * (1.0 / 16.0);
        }
    }
    out
}

/// O(N) sliding-window 1D max or min filter using a monotonic deque.
fn filter_1d_extrema(src: &[f32], dst: &mut [f32], len: usize, rad: usize, is_max: bool) {
    let mut dq: VecDeque<(usize, f32)> = VecDeque::with_capacity(2 * rad + 2);
    let win = rad;
    // Pre-fill [0..=rad]
    for (i, &v) in src.iter().enumerate().take(win.min(len - 1) + 1) {
        while let Some(&(_, back)) = dq.back() {
            if (is_max && back <= v) || (!is_max && back >= v) {
                dq.pop_back();
            } else {
                break;
            }
        }
        dq.push_back((i, v));
    }
    for (i, slot) in dst.iter_mut().enumerate().take(len) {
        let right = i + win;
        if right < len && i > 0 {
            let v = src[right];
            while let Some(&(_, back)) = dq.back() {
                if (is_max && back <= v) || (!is_max && back >= v) {
                    dq.pop_back();
                } else {
                    break;
                }
            }
            dq.push_back((right, v));
        }
        while let Some(&(idx, _)) = dq.front() {
            if idx + win < i {
                dq.pop_front();
            } else {
                break;
            }
        }
        *slot = dq.front().unwrap().1;
    }
}

fn dilate_2d(src: &[f32], w: usize, h: usize, rad: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let off = y * w;
        filter_1d_extrema(&src[off..off + w], &mut tmp[off..off + w], w, rad, true);
    }
    let mut out = vec![0.0f32; w * h];
    let mut col_in = vec![0.0f32; h];
    let mut col_out = vec![0.0f32; h];
    for x in 0..w {
        for y in 0..h {
            col_in[y] = tmp[y * w + x];
        }
        filter_1d_extrema(&col_in, &mut col_out, h, rad, true);
        for y in 0..h {
            out[y * w + x] = col_out[y];
        }
    }
    out
}

fn erode_2d(src: &[f32], w: usize, h: usize, rad: usize) -> Vec<f32> {
    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let off = y * w;
        filter_1d_extrema(&src[off..off + w], &mut tmp[off..off + w], w, rad, false);
    }
    let mut out = vec![0.0f32; w * h];
    let mut col_in = vec![0.0f32; h];
    let mut col_out = vec![0.0f32; h];
    for x in 0..w {
        for y in 0..h {
            col_in[y] = tmp[y * w + x];
        }
        filter_1d_extrema(&col_in, &mut col_out, h, rad, false);
        for y in 0..h {
            out[y * w + x] = col_out[y];
        }
    }
    out
}

fn morph_close_2d(src: &[f32], w: usize, h: usize, rad: usize) -> Vec<f32> {
    let d = dilate_2d(src, w, h, rad);
    erode_2d(&d, w, h, rad)
}

fn multichannel_sobel(
    luma: &[f32],
    o1: &[f32],
    o2: &[f32],
    rg_r: Option<&[f32]>,
    rg_g: Option<&[f32]>,
    w: usize,
    h: usize,
) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    let n = w * h;
    let mut gx = vec![0.0f32; n];
    let mut gy = vec![0.0f32; n];
    let mut mag = vec![0.0f32; n];

    #[inline]
    fn sobel_at(p: &[f32], w: usize, x: usize, y: usize) -> (f32, f32) {
        let r0 = (y - 1) * w;
        let r1 = y * w;
        let r2 = (y + 1) * w;
        let dx = (p[r0 + x + 1] + 2.0 * p[r1 + x + 1] + p[r2 + x + 1])
            - (p[r0 + x - 1] + 2.0 * p[r1 + x - 1] + p[r2 + x - 1]);
        let dy = (p[r2 + x - 1] + 2.0 * p[r2 + x] + p[r2 + x + 1])
            - (p[r0 + x - 1] + 2.0 * p[r0 + x] + p[r0 + x + 1]);
        (dx * 0.125, dy * 0.125)
    }

    for y in 1..(h - 1) {
        let row = y * w;
        for x in 1..(w - 1) {
            let (mut bx, mut by) = sobel_at(luma, w, x, y);
            let mut best_sq = bx * bx + by * by;

            let (dx1, dy1) = sobel_at(o1, w, x, y);
            let s1 = 1.21 * (dx1 * dx1 + dy1 * dy1);
            if s1 > best_sq {
                best_sq = s1;
                bx = dx1 * 1.1;
                by = dy1 * 1.1;
            }
            let (dx2, dy2) = sobel_at(o2, w, x, y);
            let s2 = 1.21 * (dx2 * dx2 + dy2 * dy2);
            if s2 > best_sq {
                best_sq = s2;
                bx = dx2 * 1.1;
                by = dy2 * 1.1;
            }
            if let (Some(rr), Some(gg)) = (rg_r, rg_g) {
                let (drx, dry) = sobel_at(rr, w, x, y);
                let sr = 4.0 * (drx * drx + dry * dry);
                if sr > best_sq {
                    best_sq = sr;
                    bx = drx * 2.0;
                    by = dry * 2.0;
                }
                let (dgx, dgy) = sobel_at(gg, w, x, y);
                let sg = 4.0 * (dgx * dgx + dgy * dgy);
                if sg > best_sq {
                    best_sq = sg;
                    bx = dgx * 2.0;
                    by = dgy * 2.0;
                }
            }

            let idx = row + x;
            gx[idx] = bx;
            gy[idx] = by;
            mag[idx] = best_sq.sqrt();
        }
    }
    (gx, gy, mag)
}

#[inline]
fn color_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dl = a[0] - b[0];
    let d1 = a[1] - b[1];
    let d2 = a[2] - b[2];
    (dl * dl + 1.2 * d1 * d1 + 1.2 * d2 * d2).sqrt()
}

#[inline]
fn rg_dist(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

// ──────────────────────── Family A: Multi-Mask Region Proposals ────────────────────────

struct BorderModel {
    clusters: Vec<[f32; 3]>,
    rg_clusters: Vec<[f32; 2]>,
    /// Fitted illumination plane `plane[0]*nx + plane[1]*ny + plane[2]` in normalized `[0,1]` coords.
    plane: [f32; 3],
    border_mad: f32,
    /// Per-side border median colors (Top, Right, Bottom, Left).
    side_medians: [[f32; 3]; 4],
    side_mads: [f32; 4],
    /// True when the outer frame border contains high-contrast multi-color patterns or clutter
    /// (e.g. checkered/gingham tablecloth, cluttered desk) rather than a uniform surface.
    is_patterned: bool,
}

fn build_border_model(work: &WorkImage) -> BorderModel {
    let w = work.w;
    let h = work.h;
    let margin_x = (w / 40).max(2).min(w / 8);
    let margin_y = (h / 40).max(2).min(h / 8);

    let mut samples: Vec<(f32, f32, [f32; 3], [f32; 2])> = Vec::with_capacity(600);
    let mut side_vals: [Vec<(f32, f32, [f32; 3])>; 4] =
        [Vec::new(), Vec::new(), Vec::new(), Vec::new()];

    let step_x = (w / 80).max(1);
    let step_y = (h / 80).max(1);

    // Top & Bottom strips
    for x in (margin_x..(w - margin_x)).step_by(step_x) {
        let yt = margin_y.min(h - 1);
        let yb = h.saturating_sub(1 + margin_y);
        for &(side, y) in &[(0usize, yt), (2usize, yb)] {
            let idx = y * w + x;
            let c = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
            let rg = [work.rg_r[idx], work.rg_g[idx]];
            let nx = x as f32 / w as f32;
            let ny = y as f32 / h as f32;
            samples.push((nx, ny, c, rg));
            side_vals[side].push((nx, ny, c));
        }
    }
    // Left & Right strips
    for y in (margin_y..(h - margin_y)).step_by(step_y) {
        let xl = margin_x.min(w - 1);
        let xr = w.saturating_sub(1 + margin_x);
        for &(side, x) in &[(3usize, xl), (1usize, xr)] {
            let idx = y * w + x;
            let c = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
            let rg = [work.rg_r[idx], work.rg_g[idx]];
            let nx = x as f32 / w as f32;
            let ny = y as f32 / h as f32;
            samples.push((nx, ny, c, rg));
            side_vals[side].push((nx, ny, c));
        }
    }

    // Per-side median and MAD
    let mut side_medians = [[0.0f32; 3]; 4];
    let mut side_mads = [0.0f32; 4];
    for s in 0..4 {
        if side_vals[s].is_empty() {
            continue;
        }
        for ch in 0..3 {
            let mut v: Vec<f32> = side_vals[s].iter().map(|(_, _, c)| c[ch]).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            side_medians[s][ch] = v[v.len() / 2];
        }
        let med = side_medians[s];
        let mut ds: Vec<f32> = side_vals[s]
            .iter()
            .map(|&(_, _, c)| color_dist(c, med))
            .collect();
        ds.sort_by(|a, b| a.total_cmp(b));
        side_mads[s] = ds[ds.len() / 2];
    }

    // Greedy clustering into up to 6 border colors
    let mut clusters: Vec<([f32; 3], usize)> = Vec::new();
    let mut rg_clusters: Vec<([f32; 2], usize)> = Vec::new();
    for &(_, _, c, rg) in &samples {
        if let Some((mean, cnt)) = clusters.iter_mut().find(|(m, _)| color_dist(*m, c) < 28.0) {
            let f = *cnt as f32;
            for k in 0..3 {
                mean[k] = (mean[k] * f + c[k]) / (f + 1.0);
            }
            *cnt += 1;
        } else if clusters.len() < 8 {
            clusters.push((c, 1));
        }
        if let Some((mean, cnt)) = rg_clusters.iter_mut().find(|(m, _)| rg_dist(*m, rg) < 9.0) {
            let f = *cnt as f32;
            mean[0] = (mean[0] * f + rg[0]) / (f + 1.0);
            mean[1] = (mean[1] * f + rg[1]) / (f + 1.0);
            *cnt += 1;
        } else if rg_clusters.len() < 8 {
            rg_clusters.push((rg, 1));
        }
    }
    clusters.sort_by_key(|b| std::cmp::Reverse(b.1));
    rg_clusters.sort_by_key(|b| std::cmp::Reverse(b.1));
    let min_cnt = (samples.len() / 25).max(3);
    let clusters: Vec<[f32; 3]> = clusters
        .into_iter()
        .filter(|(_, c)| *c >= min_cnt)
        .take(5)
        .map(|(m, _)| m)
        .collect();
    let rg_clusters: Vec<[f32; 2]> = rg_clusters
        .into_iter()
        .filter(|(_, c)| *c >= min_cnt)
        .take(5)
        .map(|(m, _)| m)
        .collect();

    // Robust IRLS plane fit to border luminance: L(nx, ny) = a*nx + b*ny + c
    let mut plane = [0.0f32, 0.0, 128.0];
    if !samples.is_empty() {
        let mut ls: Vec<f32> = samples.iter().map(|s| s.2[0]).collect();
        ls.sort_by(|a, b| a.total_cmp(b));
        plane[2] = ls[ls.len() / 2];

        for _ in 0..4 {
            let mut ata = [[0.0f64; 3]; 3];
            let mut atb = [0.0f64; 3];
            for &(nx, ny, c, _) in &samples {
                let pred = plane[0] * nx + plane[1] * ny + plane[2];
                let res = (c[0] - pred).abs();
                let wt = (1.0 / (1.0 + (res / 15.0).powi(2))) as f64;
                let v = [nx as f64, ny as f64, 1.0];
                for r in 0..3 {
                    atb[r] += wt * v[r] * c[0] as f64;
                    for col in 0..3 {
                        ata[r][col] += wt * v[r] * v[col];
                    }
                }
            }
            if let Some(sol) = solve_3x3(ata, atb) {
                plane = [sol[0] as f32, sol[1] as f32, sol[2] as f32];
            }
        }
    }

    let mut res_list: Vec<f32> = samples
        .iter()
        .map(|&(nx, ny, c, _)| (c[0] - (plane[0] * nx + plane[1] * ny + plane[2])).abs())
        .collect();
    res_list.sort_by(|a, b| a.total_cmp(b));
    let border_mad = if res_list.is_empty() {
        5.0
    } else {
        res_list[res_list.len() / 2]
    };

    // Detect patterned/multi-color backgrounds (checkered cloth, cluttered desk) using
    // lighting-invariant chromaticity spread and plane-detrended luminance oscillation reversals,
    // so smooth uneven lighting OR a single crossing hand shadow on a uniform white/wood desk
    // never falsely sets `is_patterned`.
    let mut max_rg_sep = 0.0f32;
    for i in 0..rg_clusters.len() {
        for j in (i + 1)..rg_clusters.len() {
            max_rg_sep = max_rg_sep.max(rg_dist(rg_clusters[i], rg_clusters[j]));
        }
    }
    let mut border_reversals = 0usize;
    for side in &side_vals {
        if side.len() < 4 {
            continue;
        }
        let mut anchor = side[0].2[0] - (plane[0] * side[0].0 + plane[1] * side[0].1 + plane[2]);
        let mut last_dir = 0i8;
        for &(nx, ny, c) in &side[1..] {
            let dl = c[0] - (plane[0] * nx + plane[1] * ny + plane[2]);
            let diff = dl - anchor;
            if diff.abs() >= 18.0 {
                let dir = if diff > 0.0 { 1i8 } else { -1i8 };
                if last_dir != 0 && dir != last_dir {
                    border_reversals += 1;
                }
                last_dir = dir;
                anchor = dl;
            }
        }
    }
    let is_patterned = max_rg_sep > 9.0 || (border_mad >= 11.0 && border_reversals >= 5);

    BorderModel {
        clusters,
        rg_clusters,
        plane,
        border_mad,
        side_medians,
        side_mads,
        is_patterned,
    }
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        for r in (col + 1)..3 {
            if a[r][col].abs() > a[piv][col].abs() {
                piv = r;
            }
        }
        if a[piv][col].abs() < 1e-9 {
            return None;
        }
        a.swap(col, piv);
        b.swap(col, piv);
        let div = a[col][col];
        for cell in &mut a[col][col..3] {
            *cell /= div;
        }
        b[col] /= div;
        for r in 0..3 {
            if r != col {
                let f = a[r][col];
                for c in col..3 {
                    a[r][c] -= f * a[col][c];
                }
                b[r] -= f * b[col];
            }
        }
    }
    Some(b)
}

fn estimate_center_paper_color(work: &WorkImage) -> ([f32; 3], [f32; 2]) {
    // Sample a 7x7 grid across the central [22%..78%] region, favoring smooth patches.
    let mut cands: Vec<([f32; 3], [f32; 2], f32)> = Vec::with_capacity(49);
    for gy in 0..7 {
        let y = (work.h as f32 * (0.22 + 0.56 * gy as f32 / 6.0)) as usize;
        for gx in 0..7 {
            let x = (work.w as f32 * (0.22 + 0.56 * gx as f32 / 6.0)) as usize;
            let idx = y * work.w + x;
            let c = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
            let rg = [work.rg_r[idx], work.rg_g[idx]];
            cands.push((c, rg, work.local_range[idx]));
        }
    }
    // Prefer smooth low-range patches (the paper interior after text closing).
    let mut smooth: Vec<([f32; 3], [f32; 2])> = cands
        .iter()
        .filter(|(_, _, r)| *r < 24.0)
        .map(|&(c, rg, _)| (c, rg))
        .collect();
    if smooth.len() < 5 {
        smooth = cands.iter().map(|&(c, rg, _)| (c, rg)).collect();
    }
    // Find densest cluster (medoid).
    let mut best_idx = 0usize;
    let mut best_score = -1.0f32;
    for (i, &(ci, rgi)) in smooth.iter().enumerate() {
        let mut s = 0.0f32;
        for &(cj, rgj) in &smooth {
            let dc = color_dist(ci, cj);
            let drg = rg_dist(rgi, rgj);
            if dc < 24.0 {
                s += 1.0;
            } else if drg < 6.0 {
                s += 0.5;
            }
        }
        // Slight preference for lighter paper surface over dark graphics.
        s += ci[0] * 0.008;
        if s > best_score {
            best_score = s;
            best_idx = i;
        }
    }
    smooth[best_idx]
}

fn otsu_threshold_f32(vals: &[f32], max_val: f32) -> f32 {
    const BINS: usize = 64;
    let mut hist = [0u32; BINS];
    let scale = (BINS - 1) as f32 / max_val.max(1.0);
    for &v in vals {
        let b = (v.clamp(0.0, max_val) * scale) as usize;
        hist[b] += 1;
    }
    let total = vals.len() as f64;
    if total < 1.0 {
        return max_val * 0.5;
    }
    let mut sum_all = 0.0f64;
    for (i, &c) in hist.iter().enumerate() {
        sum_all += i as f64 * c as f64;
    }
    let mut w_b = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut best_var = -1.0f64;
    let mut best_bin = BINS / 2;
    for (i, &c) in hist.iter().enumerate() {
        w_b += c as f64;
        if w_b < 1.0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f < 1.0 {
            break;
        }
        sum_b += i as f64 * c as f64;
        let m_b = sum_b / w_b;
        let m_f = (sum_all - sum_b) / w_f;
        let var = w_b * w_f * (m_b - m_f) * (m_b - m_f);
        if var > best_var {
            best_var = var;
            best_bin = i;
        }
    }
    (best_bin as f32 + 0.5) / scale
}

fn binary_morph(mask: &[u8], w: usize, h: usize, rad: usize, is_dilate: bool) -> Vec<u8> {
    let mut tmp = vec![0u8; w * h];
    let mut pref = vec![0u32; w.max(h) + 1];
    for y in 0..h {
        let row = y * w;
        pref[0] = 0;
        for x in 0..w {
            pref[x + 1] = pref[x] + u32::from(mask[row + x] != 0);
        }
        for x in 0..w {
            let x0 = x.saturating_sub(rad);
            let x1 = (x + rad + 1).min(w);
            let cnt = pref[x1] - pref[x0];
            let full = (x1 - x0) as u32;
            tmp[row + x] = if is_dilate {
                u8::from(cnt > 0)
            } else {
                u8::from(cnt == full)
            };
        }
    }
    let mut out = vec![0u8; w * h];
    for x in 0..w {
        pref[0] = 0;
        for y in 0..h {
            pref[y + 1] = pref[y] + u32::from(tmp[y * w + x] != 0);
        }
        for y in 0..h {
            let y0 = y.saturating_sub(rad);
            let y1 = (y + rad + 1).min(h);
            let cnt = pref[y1] - pref[y0];
            let full = (y1 - y0) as u32;
            out[y * w + x] = if is_dilate {
                u8::from(cnt > 0)
            } else {
                u8::from(cnt == full)
            };
        }
    }
    out
}

fn clean_mask(mask: &[u8], w: usize, h: usize) -> Vec<u8> {
    // Scale morphological radii to mask size so half-res masks never over-round sharp tilted corners.
    let (r_close, r_open) = if w.max(h) <= 440 { (2, 1) } else { (3, 2) };
    let closed = binary_morph(&binary_morph(mask, w, h, r_close, true), w, h, r_close, false);
    binary_morph(&binary_morph(&closed, w, h, r_open, false), w, h, r_open, true)
}

/// Andrew's monotone chain convex hull on integer/float points (returns CCW in math coords,
/// which is CW in screen coords y-down).
fn convex_hull(mut pts: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    if pts.len() <= 3 {
        return pts;
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    pts.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4);
    if pts.len() <= 3 {
        return pts;
    }
    let cross = |o: [f32; 2], a: [f32; 2], b: [f32; 2]| -> f32 {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut lower = Vec::with_capacity(pts.len());
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper = Vec::with_capacity(pts.len());
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

/// Extracts candidate quads and dominant straight edge lines from a binary mask's largest components.
fn extract_mask_proposals(
    raw_mask: &[u8],
    w: usize,
    h: usize,
    out_quads: &mut Vec<PageQuad>,
    out_lines: &mut Vec<Line2D>,
) {
    let mask = clean_mask(raw_mask, w, h);
    let n = w * h;
    let total_area = n as f32;
    let mut visited = vec![0u8; n];
    let mut queue = VecDeque::new();
    let mut comps: Vec<(usize, Vec<[f32; 2]>, usize)> = Vec::new();

    for sy in 0..h {
        for sx in 0..w {
            let start = sy * w + sx;
            if mask[start] == 0 || visited[start] != 0 {
                continue;
            }
            visited[start] = 1;
            queue.clear();
            queue.push_back((sx, sy));
            let mut area = 0usize;
            let mut border_touches = 0usize;
            let mut boundary = Vec::new();
            while let Some((x, y)) = queue.pop_front() {
                area += 1;
                if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    border_touches += 1;
                }
                let mut is_edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
                let nbrs = [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ];
                for &(nx, ny) in &nbrs {
                    if nx < w && ny < h {
                        let ni = ny * w + nx;
                        if mask[ni] != 0 {
                            if visited[ni] == 0 {
                                visited[ni] = 1;
                                queue.push_back((nx, ny));
                            }
                        } else {
                            is_edge = true;
                        }
                    }
                }
                if is_edge {
                    boundary.push([x as f32 + 0.5, y as f32 + 0.5]);
                }
            }
            let frac = area as f32 / total_area;
            if (0.06..=0.97).contains(&frac) {
                comps.push((area, boundary, border_touches));
            }
        }
    }

    comps.sort_by_key(|b| std::cmp::Reverse(b.0));
    let perim_img = 2 * (w + h);

    for (area, boundary, border_touches) in comps.into_iter().take(2) {
        if border_touches * 100 > perim_img * 82 {
            // Component wraps nearly the entire image perimeter -> background, not the sheet.
            continue;
        }
        let hull = convex_hull(boundary);
        if hull.len() < 4 {
            continue;
        }

        // 1. Reduced 4-gon directly from hull vertices (normalized).
        let hull_norm: Vec<[f32; 2]> = hull
            .iter()
            .map(|p| [p[0] / w as f32, p[1] / h as f32])
            .collect();
        if let Some(q) = reduce_convex_poly_to_quad(&hull_norm) {
            if is_geometrically_plausible_unclamped(&q, w as f32, h as f32, 0.78) {
                out_quads.push(q);
            }
        }

        // 2. Merge near-collinear consecutive hull edges and intersect the 4 longest edges!
        //    This recovers exact corners behind folded dog-ears or occluding fingers.
        let mut segs: Vec<([f32; 2], [f32; 2], f32)> = Vec::new();
        let m = hull.len();
        for i in 0..m {
            let a = hull[i];
            let b = hull[(i + 1) % m];
            let len = (b[0] - a[0]).hypot(b[1] - a[1]);
            if len >= 1.0 {
                segs.push((a, b, len));
            }
        }
        // Merge consecutive segments with small angular difference
        let mut merged: Vec<([f32; 2], [f32; 2], f32)> = Vec::new();
        for (a, b, len) in segs {
            if let Some(last) = merged.last_mut() {
                let d1 = [last.1[0] - last.0[0], last.1[1] - last.0[1]];
                let d2 = [b[0] - a[0], b[1] - a[1]];
                let l1 = d1[0].hypot(d1[1]).max(1e-4);
                let l2 = d2[0].hypot(d2[1]).max(1e-4);
                let cos_a = (d1[0] * d2[0] + d1[1] * d2[1]) / (l1 * l2);
                if cos_a > 0.985 {
                    last.1 = b;
                    last.2 = (last.1[0] - last.0[0]).hypot(last.1[1] - last.0[1]);
                    continue;
                }
            }
            merged.push((a, b, len));
        }
        // Wrap-around merge between last and first segment
        if merged.len() >= 2 {
            let first = merged[0];
            let last = *merged.last().unwrap();
            let d1 = [last.1[0] - last.0[0], last.1[1] - last.0[1]];
            let d2 = [first.1[0] - first.0[0], first.1[1] - first.0[1]];
            let l1 = d1[0].hypot(d1[1]).max(1e-4);
            let l2 = d2[0].hypot(d2[1]).max(1e-4);
            if (d1[0] * d2[0] + d1[1] * d2[1]) / (l1 * l2) > 0.985 {
                merged[0].0 = last.0;
                merged[0].2 = (merged[0].1[0] - merged[0].0[0]).hypot(merged[0].1[1] - merged[0].0[1]);
                merged.pop();
            }
        }

        // Keep top 6 longest merged hull edges (preserving cyclic order for intersection).
        let min_seg = (w.min(h) as f32) * 0.08;
        let mut indexed: Vec<(usize, [f32; 2], [f32; 2], f32)> = merged
            .into_iter()
            .enumerate()
            .filter(|(_, (_, _, len))| *len >= min_seg)
            .map(|(i, (a, b, len))| (i, a, b, len))
            .collect();
        indexed.sort_by(|a, b| b.3.total_cmp(&a.3));
        indexed.truncate(6);

        for &(_, a, b, len) in &indexed {
            if let Some(line) = Line2D::from_points(a, b, len) {
                // Exclude lines hugging the exact image frame boundary
                let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                if mid[0] > 4.0 && mid[0] < w as f32 - 4.0 && mid[1] > 4.0 && mid[1] < h as f32 - 4.0
                {
                    out_lines.push(line);
                }
            }
        }

        if indexed.len() >= 4 {
            let k = indexed.len();
            for i0 in 0..k {
                for i1 in (i0 + 1)..k {
                    for i2 in (i1 + 1)..k {
                        for i3 in (i2 + 1)..k {
                            let mut four = [indexed[i0], indexed[i1], indexed[i2], indexed[i3]];
                            four.sort_by_key(|x| x.0);
                            let lines: Vec<Line2D> = four
                                .iter()
                                .filter_map(|x| Line2D::from_points(x.1, x.2, x.3))
                                .collect();
                            if lines.len() != 4 {
                                continue;
                            }
                            let mut corners = [[0.0f32; 2]; 4];
                            let mut ok = true;
                            for c in 0..4 {
                                if let Some(pt) = lines[c].intersect(&lines[(c + 1) % 4]) {
                                    corners[c] = [pt[0] / w as f32, pt[1] / h as f32];
                                } else {
                                    ok = false;
                                    break;
                                }
                            }
                            if ok {
                                let q = order_quad_canonical(corners);
                                if is_geometrically_plausible_unclamped(&q, w as f32, h as f32, 0.78) {
                                    out_quads.push(q);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. Minimum-area oriented bounding box of the hull (clean backup).
        if let Some(obb) = min_area_bounding_rect(&hull, w as f32, h as f32) {
            if is_geometrically_plausible_unclamped(&obb, w as f32, h as f32, 0.78) {
                let _ = area;
                out_quads.push(obb);
            }
        }
    }
}

fn min_area_bounding_rect(hull: &[[f32; 2]], wf: f32, hf: f32) -> Option<PageQuad> {
    let n = hull.len();
    if n < 3 {
        return None;
    }
    let mut best_area = f32::INFINITY;
    let mut best_quad = None;
    for i in 0..n {
        let a = hull[i];
        let b = hull[(i + 1) % n];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy);
        if len < 1e-4 {
            continue;
        }
        let ux = dx / len;
        let uy = dy / len;
        let vx = -uy;
        let vy = ux;
        let (mut min_u, mut max_u) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_v, mut max_v) = (f32::INFINITY, f32::NEG_INFINITY);
        for &p in hull {
            let pu = p[0] * ux + p[1] * uy;
            let pv = p[0] * vx + p[1] * vy;
            min_u = min_u.min(pu);
            max_u = max_u.max(pu);
            min_v = min_v.min(pv);
            max_v = max_v.max(pv);
        }
        let area = (max_u - min_u) * (max_v - min_v);
        if area < best_area {
            best_area = area;
            let to_norm = |u: f32, v: f32| [(u * ux + v * vx) / wf, (u * uy + v * vy) / hf];
            best_quad = Some(order_quad_canonical([
                to_norm(min_u, min_v),
                to_norm(max_u, min_v),
                to_norm(max_u, max_v),
                to_norm(min_u, max_v),
            ]));
        }
    }
    best_quad
}

/// Downsamples a binary mask by 2x for fast connected-component & hull extraction.
fn downsample_mask_2x(mask: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    if w.max(h) <= 420 {
        return (mask.to_vec(), w, h);
    }
    let nw = (w / 2).max(16);
    let nh = (h / 2).max(16);
    let mut out = vec![0u8; nw * nh];
    for y in 0..nh {
        let sy = (y * 2).min(h - 1);
        let sy1 = (sy + 1).min(h - 1);
        for x in 0..nw {
            let sx = (x * 2).min(w - 1);
            let sx1 = (sx + 1).min(w - 1);
            let sum = mask[sy * w + sx]
                + mask[sy * w + sx1]
                + mask[sy1 * w + sx]
                + mask[sy1 * w + sx1];
            out[y * nw + x] = u8::from(sum >= 2);
        }
    }
    (out, nw, nh)
}

/// Gradient-directed Hough line extractor over a single region's raw boundary pixels.
/// Crucially preserves concave collinear paper edges hidden behind protruding cream tablecloth
/// squares (which `convex_hull` would otherwise bridge across and erase!).
fn extract_boundary_hough_lines(
    work: &WorkImage,
    boundary: &[[f32; 2]],
    max_lines: usize,
) -> Vec<Line2D> {
    if boundary.len() < 32 {
        return Vec::new();
    }
    const THETA_BINS: usize = 360;
    const RHO_STEP: f32 = 2.0;
    let w = work.w;
    let h = work.h;
    let max_rho = work.diag.ceil() as usize + 4;
    let rho_bins = (max_rho as f32 * 2.0 / RHO_STEP).ceil() as usize + 2;
    let rho_offset = max_rho as f32;

    let mut cos_t = [0.0f32; THETA_BINS];
    let mut sin_t = [0.0f32; THETA_BINS];
    for t in 0..THETA_BINS {
        let ang = (t as f32) * std::f32::consts::PI / THETA_BINS as f32;
        cos_t[t] = ang.cos();
        sin_t[t] = ang.sin();
    }

    let mut acc = vec![0.0f32; THETA_BINS * rho_bins];
    let inv_pi = THETA_BINS as f32 / std::f32::consts::PI;
    let min_g = (work.noise_floor * 0.9).max(1.8);

    for &[xf, yf] in boundary {
        if xf < 3.0 || xf > w as f32 - 4.0 || yf < 3.0 || yf > h as f32 - 4.0 {
            continue;
        }
        let ix = (xf as usize).min(w - 1);
        let iy = (yf as usize).min(h - 1);
        let idx = iy * w + ix;
        let (gx, gy, mag) = if work.mag_clean[idx] >= work.mag_raw[idx] {
            (work.gx_clean[idx], work.gy_clean[idx], work.mag_clean[idx])
        } else {
            (work.gx_raw[idx], work.gy_raw[idx], work.mag_raw[idx])
        };
        if mag < min_g {
            continue;
        }
        let wt = mag / (mag + 8.0);
        let mut ang = gy.atan2(gx);
        if ang < 0.0 {
            ang += std::f32::consts::PI;
        }
        let t_center = (ang * inv_pi).round() as isize;
        for dt in -2isize..=2 {
            let tb = (t_center + dt).rem_euclid(THETA_BINS as isize) as usize;
            let rho = xf * cos_t[tb] + yf * sin_t[tb];
            let rb = ((rho + rho_offset) / RHO_STEP).round() as isize;
            if rb >= 0 && (rb as usize) < rho_bins {
                let w_ang = match dt.abs() {
                    0 => wt,
                    1 => wt * 0.65,
                    _ => wt * 0.30,
                };
                acc[tb * rho_bins + rb as usize] += w_ang;
            }
        }
    }

    let min_votes = (w.min(h) as f32 * 0.045).max(12.0);
    let mut peaks: Vec<(f32, usize, usize)> = Vec::new();
    for tb in 0..THETA_BINS {
        let base = tb * rho_bins;
        for rb in 2..(rho_bins - 2) {
            let v = acc[base + rb];
            if v < min_votes {
                continue;
            }
            let mut is_max = true;
            'nbr: for dt in -2isize..=2 {
                let ntb = (tb as isize + dt).rem_euclid(THETA_BINS as isize) as usize;
                let nbase = ntb * rho_bins;
                for dr in -2isize..=2 {
                    if dt == 0 && dr == 0 {
                        continue;
                    }
                    let nrb = (rb as isize + dr) as usize;
                    if acc[nbase + nrb] > v {
                        is_max = false;
                        break 'nbr;
                    }
                }
            }
            if is_max {
                peaks.push((v, tb, rb));
            }
        }
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));

    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let min_rho_sep = (w.min(h) as f32 * 0.018).clamp(7.0, 15.0);
    let min_ang_sep = 4.5f32.to_radians();
    let mut selected: Vec<Line2D> = Vec::with_capacity(max_lines);

    for (v, tb, rb) in peaks {
        let theta = (tb as f32) * std::f32::consts::PI / THETA_BINS as f32;
        let rho = (rb as f32) * RHO_STEP - rho_offset;
        let line = Line2D::from_theta_rho(theta, rho, v);
        let dup = selected.iter().any(|s| {
            if angle_diff_pi(s.theta, line.theta) > min_ang_sep {
                return false;
            }
            let sign = if s.nx * line.nx + s.ny * line.ny >= 0.0 { 1.0 } else { -1.0 };
            (s.signed_dist(cx, cy) - line.signed_dist(cx, cy) * sign).abs() < min_rho_sep
        });
        if dup {
            continue;
        }
        selected.push(line);
        if selected.len() >= max_lines {
            break;
        }
    }
    selected
}

/// Extracts candidate quads and dominant straight edge lines directly from a single pre-segmented
/// connected region's boundary (no gap-welding morphological close, preserving thin contact-shadow
/// boundaries between overlapping sheets or white-on-white surfaces).
fn extract_boundary_proposals(
    work: &WorkImage,
    boundary: Vec<[f32; 2]>,
    w: usize,
    h: usize,
    use_boundary_hough: bool,
    out_quads: &mut Vec<PageQuad>,
    out_lines: &mut Vec<Line2D>,
) {
    // 0. On patterned/checkered backgrounds, extract straight collinear boundary lines BEFORE
    //    convex hull (recovers true paper edges hidden behind protruding cream tablecloth squares!).
    if use_boundary_hough {
        let b_lines = extract_boundary_hough_lines(work, &boundary, 8);
        if b_lines.len() >= 4 {
            assemble_quads_from_lines(work, &b_lines, out_quads);
        }
    }

    let hull = convex_hull(boundary);
    if hull.len() < 4 {
        return;
    }

    let hull_norm: Vec<[f32; 2]> = hull
        .iter()
        .map(|p| [p[0] / w as f32, p[1] / h as f32])
        .collect();
    if let Some(q) = reduce_convex_poly_to_quad(&hull_norm) {
        if is_geometrically_plausible_unclamped(&q, w as f32, h as f32, 0.78) {
            out_quads.push(q);
        }
    }

    let mut segs: Vec<([f32; 2], [f32; 2], f32)> = Vec::new();
    let m = hull.len();
    for i in 0..m {
        let a = hull[i];
        let b = hull[(i + 1) % m];
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len >= 1.0 {
            segs.push((a, b, len));
        }
    }
    let mut merged: Vec<([f32; 2], [f32; 2], f32)> = Vec::new();
    for (a, b, len) in segs {
        if let Some(last) = merged.last_mut() {
            let d1 = [last.1[0] - last.0[0], last.1[1] - last.0[1]];
            let d2 = [b[0] - a[0], b[1] - a[1]];
            let l1 = d1[0].hypot(d1[1]).max(1e-4);
            let l2 = d2[0].hypot(d2[1]).max(1e-4);
            if (d1[0] * d2[0] + d1[1] * d2[1]) / (l1 * l2) > 0.985 {
                last.1 = b;
                last.2 = (last.1[0] - last.0[0]).hypot(last.1[1] - last.0[1]);
                continue;
            }
        }
        merged.push((a, b, len));
    }
    if merged.len() >= 2 {
        let first = merged[0];
        let last = *merged.last().unwrap();
        let d1 = [last.1[0] - last.0[0], last.1[1] - last.0[1]];
        let d2 = [first.1[0] - first.0[0], first.1[1] - first.0[1]];
        let l1 = d1[0].hypot(d1[1]).max(1e-4);
        let l2 = d2[0].hypot(d2[1]).max(1e-4);
        if (d1[0] * d2[0] + d1[1] * d2[1]) / (l1 * l2) > 0.985 {
            merged[0].0 = last.0;
            merged[0].2 =
                (merged[0].1[0] - merged[0].0[0]).hypot(merged[0].1[1] - merged[0].0[1]);
            merged.pop();
        }
    }

    let min_seg = (w.min(h) as f32) * 0.08;
    let mut indexed: Vec<(usize, [f32; 2], [f32; 2], f32)> = merged
        .into_iter()
        .enumerate()
        .filter(|(_, (_, _, len))| *len >= min_seg)
        .map(|(i, (a, b, len))| (i, a, b, len))
        .collect();
    indexed.sort_by(|a, b| b.3.total_cmp(&a.3));
    indexed.truncate(6);

    for &(_, a, b, len) in &indexed {
        if let Some(line) = Line2D::from_points(a, b, len) {
            let mid = [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
            if mid[0] > 4.0 && mid[0] < w as f32 - 4.0 && mid[1] > 4.0 && mid[1] < h as f32 - 4.0 {
                out_lines.push(line);
            }
        }
    }

    if indexed.len() >= 4 {
        let k = indexed.len();
        for i0 in 0..k {
            for i1 in (i0 + 1)..k {
                for i2 in (i1 + 1)..k {
                    for i3 in (i2 + 1)..k {
                        let mut four = [indexed[i0], indexed[i1], indexed[i2], indexed[i3]];
                        four.sort_by_key(|x| x.0);
                        let lines: Vec<Line2D> = four
                            .iter()
                            .filter_map(|x| Line2D::from_points(x.1, x.2, x.3))
                            .collect();
                        if lines.len() != 4 {
                            continue;
                        }
                        let mut corners = [[0.0f32; 2]; 4];
                        let mut ok = true;
                        for c in 0..4 {
                            if let Some(pt) = lines[c].intersect(&lines[(c + 1) % 4]) {
                                corners[c] = [pt[0] / w as f32, pt[1] / h as f32];
                            } else {
                                ok = false;
                                break;
                            }
                        }
                        if ok {
                            let q = order_quad_canonical(corners);
                            if is_geometrically_plausible_unclamped(&q, w as f32, h as f32, 0.78) {
                                out_quads.push(q);
                            }
                        }
                    }
                }
            }
        }
    }

    if let Some(obb) = min_area_bounding_rect(&hull, w as f32, h as f32) {
        if is_geometrically_plausible_unclamped(&obb, w as f32, h as f32, 0.78) {
            out_quads.push(obb);
        }
    }
}

/// Single-seed edge-barrier flood-fill from the central paper seed: crosses printed text & table
/// strokes inside the sheet, while stopping dead at real paper boundaries (white-on-white edges,
/// contact shadows between overlapping sheets, and checkered tablecloth square edges).
fn single_seed_edge_barrier_proposals(
    work: &WorkImage,
    center_c: [f32; 3],
    color_tol: f32,
    grad_barrier: f32,
    use_boundary_hough: bool,
) -> (Vec<PageQuad>, Vec<Line2D>) {
    let w = work.w;
    let h = work.h;
    let n = w * h;

    // Locate the single best smooth paper pixel closest to the image center.
    let cx = (w / 2) as isize;
    let cy = (h / 2) as isize;
    let max_r = (w.min(h) / 6) as isize;
    let mut seed = None;
    let mut best_d2 = isize::MAX;
    for dy in (-max_r..=max_r).step_by(3) {
        let y = (cy + dy) as usize;
        if y >= h {
            continue;
        }
        for dx in (-max_r..=max_r).step_by(3) {
            let x = (cx + dx) as usize;
            if x >= w {
                continue;
            }
            let idx = y * w + x;
            let c = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
            if work.ink_mask[idx] == 0
                && color_dist(c, center_c) < color_tol * 0.65
                && work.mag_raw[idx] < grad_barrier * 0.85
                && work.mag_clean[idx] < grad_barrier * 0.85
            {
                let d2 = dx * dx + dy * dy;
                if d2 < best_d2 {
                    best_d2 = d2;
                    seed = Some((x, y));
                }
            }
        }
    }
    let Some((sx, sy)) = seed else {
        return (Vec::new(), Vec::new());
    };

    let mut visited = vec![0u8; n];
    let mut in_region = vec![0u8; n];
    let mut queue = VecDeque::with_capacity(8192);
    let sidx = sy * w + sx;
    visited[sidx] = 1;
    in_region[sidx] = 1;
    queue.push_back((sx, sy));

    let mut area = 0usize;
    let mut border_touches = 0usize;
    let mut boundary = Vec::with_capacity(4096);

    while let Some((x, y)) = queue.pop_front() {
        area += 1;
        let on_frame = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
        if on_frame {
            border_touches += 1;
        }
        let mut is_edge = on_frame;
        let nbrs = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for &(nx, ny) in &nbrs {
            if nx >= w || ny >= h {
                continue;
            }
            let ni = ny * w + nx;
            if visited[ni] != 0 {
                if in_region[ni] == 0 {
                    is_edge = true;
                }
                continue;
            }
            let mut blocked = false;
            let mr = work.mag_raw[ni];
            let mc = work.mag_clean[ni];
            if mr >= grad_barrier || mc >= grad_barrier {
                // Allow crossing printed text/table strokes inside the sheet, block real paper edges!
                let is_ink = work.ink_mask[ni] != 0
                    || (mr >= grad_barrier
                        && is_thin_printed_ink_pixel(work, nx, ny, work.gx_raw[ni], work.gy_raw[ni], mr));
                if !is_ink {
                    blocked = true;
                }
            }
            if !blocked {
                let c = [work.luma_closed[ni], work.o1_closed[ni], work.o2_closed[ni]];
                if color_dist(c, center_c) <= color_tol {
                    visited[ni] = 1;
                    in_region[ni] = 1;
                    queue.push_back((nx, ny));
                    continue;
                }
            }
            visited[ni] = 1;
            is_edge = true;
        }
        if is_edge {
            boundary.push([x as f32 + 0.5, y as f32 + 0.5]);
        }
    }

    let frac = area as f32 / n as f32;
    let perim_img = 2 * (w + h);
    if !(0.06..=0.96).contains(&frac) || border_touches * 100 > perim_img * 80 {
        return (Vec::new(), Vec::new());
    }

    let mut out_q = Vec::new();
    let mut out_l = Vec::new();
    extract_boundary_proposals(work, boundary, w, h, use_boundary_hough, &mut out_q, &mut out_l);
    (out_q, out_l)
}

fn generate_region_proposals(
    work: &WorkImage,
    border: &BorderModel,
    border_is_patterned: bool,
    out_quads: &mut Vec<PageQuad>,
    out_lines: &mut Vec<Line2D>,
) {
    let w = work.w;
    let h = work.h;
    let n = w * h;

    let mut border_dist = vec![0.0f32; n];
    let mut rg_border_dist = vec![0.0f32; n];
    for i in 0..n {
        let c = [work.luma_closed[i], work.o1_closed[i], work.o2_closed[i]];
        let rg = [work.rg_r[i], work.rg_g[i]];
        let mut bd = f32::INFINITY;
        for &bc in &border.clusters {
            bd = bd.min(color_dist(c, bc));
        }
        border_dist[i] = if bd.is_finite() { bd } else { 0.0 };
        let mut rbd = f32::INFINITY;
        for &brg in &border.rg_clusters {
            rbd = rbd.min(rg_dist(rg, brg));
        }
        rg_border_dist[i] = if rbd.is_finite() { rbd } else { 0.0 };
    }

    let mut detrend_pos = vec![0.0f32; n];
    let mut detrend_neg = vec![0.0f32; n];
    let inv_w = 1.0 / w as f32;
    let inv_h = 1.0 / h as f32;
    for y in 0..h {
        let ny = y as f32 * inv_h;
        let row = y * w;
        for x in 0..w {
            let nx = x as f32 * inv_w;
            let bg_l = border.plane[0] * nx + border.plane[1] * ny + border.plane[2];
            let dl = work.luma_closed[row + x] - bg_l;
            if dl > 0.0 {
                detrend_pos[row + x] = dl;
            } else {
                detrend_neg[row + x] = -dl;
            }
        }
    }

    let t_color = otsu_threshold_f32(&border_dist, 180.0).max(14.0);
    let t_rg = otsu_threshold_f32(&rg_border_dist, 60.0).max(7.5);
    let t_pos_otsu = otsu_threshold_f32(&detrend_pos, 150.0).max(7.0);
    let t_pos_sens = (border.border_mad * 1.4).clamp(3.2, 14.0);
    let t_neg =
        otsu_threshold_f32(&detrend_neg, 150.0).max((border.border_mad * 2.2).clamp(10.0, 26.0));
    let (center_c, center_rg) = estimate_center_paper_color(work);

    // Build all candidate masks, then process half-res masks in parallel with rayon.
    let mut masks: Vec<(Vec<u8>, bool)> = Vec::with_capacity(14);
    for &thresh in &[t_color, (t_color * 0.6).max(10.0), (t_color * 0.34).max(16.0)] {
        masks.push((border_dist.iter().map(|&d| u8::from(d >= thresh)).collect(), true));
    }
    masks.push((rg_border_dist.iter().map(|&d| u8::from(d >= t_rg)).collect(), true));
    for &thresh in &[t_pos_otsu, t_pos_sens] {
        masks.push((detrend_pos.iter().map(|&d| u8::from(d >= thresh)).collect(), true));
    }
    masks.push((detrend_neg.iter().map(|&d| u8::from(d >= t_neg)).collect(), true));

    for &(dc_lim, range_lim) in &[(15.0f32, 22.0f32), (28.0, 28.0), (44.0, 36.0)] {
        let mut m = vec![0u8; n];
        for i in 0..n {
            let c = [work.luma_closed[i], work.o1_closed[i], work.o2_closed[i]];
            if color_dist(c, center_c) < dc_lim && work.local_range[i] < range_lim {
                m[i] = 1;
            }
        }
        masks.push((m, true));
    }

    let mut m_center_rg = vec![0u8; n];
    for i in 0..n {
        let rg = [work.rg_r[i], work.rg_g[i]];
        if rg_dist(rg, center_rg) < 8.5 && work.luma_closed[i] > 40.0 && work.local_range[i] < 48.0 {
            m_center_rg[i] = 1;
        }
    }
    masks.push((m_center_rg, true));

    // Run half-res region masks and full-res single-seed edge-barrier flood-fills in parallel.
    // Only add the tight cream-separator tolerance (11.5) and boundary Hough on patterned/multi-color
    // borders so uniform desks & full-frame scans stay fast and never trap on shaded tables/borders.
    let b0 = (work.noise_floor * 1.40).clamp(2.4, 7.5);
    let b1 = (work.noise_floor * 1.65).clamp(2.8, 9.5);
    let b2 = (work.noise_floor * 2.55).clamp(5.0, 15.0);
    let b3 = (work.noise_floor * 3.80).clamp(8.5, 22.0);
    let mut barrier_specs = vec![(18.0f32, b1), (26.0, b2), (38.0, b3)];
    if border_is_patterned {
        barrier_specs.push((11.5, b0));
    }

    let (mask_results, flood_results) = rayon::join(
        || {
            masks
                .into_par_iter()
                .map(|(m, _)| {
                    let mut lq = Vec::new();
                    let mut ll = Vec::new();
                    let (dm, dw, dh) = downsample_mask_2x(&m, w, h);
                    extract_mask_proposals(&dm, dw, dh, &mut lq, &mut ll);
                    if dw != w || dh != h {
                        let sx = w as f32 / dw as f32;
                        let sy = h as f32 / dh as f32;
                        for line in &mut ll {
                            let nx = line.nx / sx;
                            let ny = line.ny / sy;
                            let norm = nx.hypot(ny).max(1e-6);
                            line.nx = nx / norm;
                            line.ny = ny / norm;
                            line.rho /= norm;
                            if line.ny < 0.0 || (line.ny == 0.0 && line.nx < 0.0) {
                                line.nx = -line.nx;
                                line.ny = -line.ny;
                                line.rho = -line.rho;
                            }
                            line.theta = line.ny.atan2(line.nx);
                            if line.theta < 0.0 {
                                line.theta += std::f32::consts::PI;
                            }
                            line.strength *= sx.max(sy);
                        }
                    }
                    (lq, ll)
                })
                .collect::<Vec<_>>()
        },
        || {
            barrier_specs
                .into_par_iter()
                .map(|(tol, bar)| {
                    single_seed_edge_barrier_proposals(work, center_c, tol, bar, border_is_patterned)
                })
                .collect::<Vec<_>>()
        },
    );

    for (lq, ll) in mask_results.into_iter().chain(flood_results) {
        out_quads.extend(lq);
        out_lines.extend(ll);
    }
}

// ──────────────────────── Family B: Gradient-Directed Hough & Edge Chains ────────────────────────

/// Non-maximum suppression along the gradient direction.
fn gradient_nms(gx: &[f32], gy: &[f32], mag: &[f32], w: usize, h: usize, thresh: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; w * h];
    for y in 1..(h - 1) {
        let row = y * w;
        for x in 1..(w - 1) {
            let idx = row + x;
            let m = mag[idx];
            if m < thresh {
                continue;
            }
            let ax = gx[idx].abs();
            let ay = gy[idx].abs();
            let (m1, m2) = if ax > ay * 2.414 {
                (mag[idx - 1], mag[idx + 1])
            } else if ay > ax * 2.414 {
                (mag[idx - w], mag[idx + w])
            } else if gx[idx] * gy[idx] > 0.0 {
                (mag[idx - w - 1], mag[idx + w + 1])
            } else {
                (mag[idx - w + 1], mag[idx + w - 1])
            };
            if m >= m1 && m >= m2 {
                out[idx] = m;
            }
        }
    }
    out
}

/// Checks whether a pixel in the raw image sits on or next to a thin symmetric dark printed ink line.
#[inline]
fn is_thin_printed_ink_pixel(work: &WorkImage, x: usize, y: usize, gx: f32, gy: f32, mag: f32) -> bool {
    if mag < 1.0 {
        return false;
    }
    let nx = gx / mag;
    let ny = gy / mag;
    let xf = x as f32;
    let yf = y as f32;
    let l0 = work.luma_raw[y * work.w + x];
    // The Sobel peak of a thin dark stroke sits on its flank (luma 120..200), while the stroke
    // center lies +/- 1..2 px along the normal.
    let l_p2 = work.sample_f32(&work.luma_raw, xf + nx * 2.0, yf + ny * 2.0);
    let l_m2 = work.sample_f32(&work.luma_raw, xf - nx * 2.0, yf - ny * 2.0);
    let l_valley = l0.min(l_p2).min(l_m2);
    if l_valley > 175.0 {
        return false;
    }
    let c_pos = work.sample_closed_color(xf + nx * 8.0, yf + ny * 8.0);
    let c_neg = work.sample_closed_color(xf - nx * 8.0, yf - ny * 8.0);
    c_pos[0] > l_valley + 34.0 && c_neg[0] > l_valley + 34.0 && color_dist(c_pos, c_neg) < 9.0
}

/// Scores a candidate Hough line by the longest contiguous run (in pixels) along the line where
/// one side (`+/-8 px` normal to the exact 0.5-deg Hough line) stays smoothly continuous in color
/// step-to-step while the line itself carries genuine edge gradient and cross-edge color contrast.
///
/// Any checkered/gingham/plaid tablecloth grid line breaks continuity every 1 cell (22..61 px),
/// whereas true paper edges stay continuous for 160..480 px even under steep uneven lighting,
/// printed borders, shaded tables, or solid dark header banners.
fn continuous_side_run_score(work: &WorkImage, line: &Line2D) -> f32 {
    let wf = work.w as f32;
    let hf = work.h as f32;
    let nx = line.nx;
    let ny = line.ny;
    let tx = -ny;
    let ty = nx;
    // Closest point on the line to the origin: (nx * rho, ny * rho); shift near image center.
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let d_center = nx * cx + ny * cy - line.rho;
    let x0 = cx - nx * d_center;
    let y0 = cy - ny * d_center;

    // Intersect parametric ray (x0 + s*tx, y0 + s*ty) with [4, wf-5] x [4, hf-5].
    let mut s_min = -work.diag;
    let mut s_max = work.diag;
    if tx.abs() > 1e-5 {
        let a = (4.0 - x0) / tx;
        let b = (wf - 5.0 - x0) / tx;
        s_min = s_min.max(a.min(b));
        s_max = s_max.min(a.max(b));
    } else if x0 < 4.0 || x0 > wf - 5.0 {
        return 0.0;
    }
    if ty.abs() > 1e-5 {
        let a = (4.0 - y0) / ty;
        let b = (hf - 5.0 - y0) / ty;
        s_min = s_min.max(a.min(b));
        s_max = s_max.min(a.max(b));
    } else if y0 < 4.0 || y0 > hf - 5.0 {
        return 0.0;
    }
    if s_max - s_min < 60.0 {
        return 0.0;
    }

    const STEP: f32 = 12.0;
    let thresh = (work.noise_floor * 1.15).max(2.2);
    let mut best_score = 0.0f32;

    for &side in &[1.0f32, -1.0f32] {
        let mut run_steps = 0usize;
        let mut run_grad_hits = 0usize;
        let mut run_step_hits = 0usize;
        let mut prev_c = [0.0f32; 3];
        let mut has_prev = false;

        let flush = |steps: usize, gh: usize, sh: usize, best: &mut f32| {
            if steps >= 6 {
                let gf = gh as f32 / steps as f32;
                let sf = sh as f32 / steps as f32;
                if gf >= 0.34 && sf >= 0.22 {
                    let len_px = steps as f32 * STEP;
                    let sc = len_px * (0.45 + 0.55 * gf);
                    if sc > *best {
                        *best = sc;
                    }
                }
            }
        };

        let mut s = s_min;
        while s <= s_max {
            let lx = x0 + tx * s;
            let ly = y0 + ty * s;
            // Sample at 5.5 px inward so solid dark header banners stay above white header text
            // and outside printed borders, while still clear of the 2-px Sobel transition zone.
            let sx = lx + nx * (side * 5.5);
            let sy = ly + ny * (side * 5.5);
            let ox = lx - nx * (side * 8.0);
            let oy = ly - ny * (side * 8.0);
            if sx < 2.0 || sx > wf - 3.0 || sy < 2.0 || sy > hf - 3.0
                || ox < 2.0 || ox > wf - 3.0 || oy < 2.0 || oy > hf - 3.0
            {
                flush(run_steps, run_grad_hits, run_step_hits, &mut best_score);
                run_steps = 0;
                run_grad_hits = 0;
                run_step_hits = 0;
                has_prev = false;
                s += STEP;
                continue;
            }
            let c_side = work.sample_closed_color(sx, sy);
            let c_opp = work.sample_closed_color(ox, oy);
            let sxi = (sx.round() as usize).min(work.w - 1);
            let syi = (sy.round() as usize).min(work.h - 1);
            let s_idx = syi * work.w + sxi;
            // Do not break a continuous dark header banner run on a single white-text closing blip.
            let is_text_blip = work.ink_mask[s_idx] != 0
                || (work.luma_closed[s_idx] - work.luma_raw[s_idx]).abs() > 24.0;

            if has_prev && !is_text_blip && color_dist(c_side, prev_c) > 24.0 {
                flush(run_steps, run_grad_hits, run_step_hits, &mut best_score);
                run_steps = 1;
                run_grad_hits = 0;
                run_step_hits = 0;
                prev_c = c_side;
            } else {
                run_steps += 1;
                if !is_text_blip {
                    prev_c = c_side;
                    has_prev = true;
                }
            }

            let mut bg = 0.0f32;
            for d_i in -2i32..=2 {
                let gx_x = (lx + nx * d_i as f32).round() as isize;
                let gy_y = (ly + ny * d_i as f32).round() as isize;
                if gx_x >= 1 && gx_x < work.w as isize - 1 && gy_y >= 1 && gy_y < work.h as isize - 1 {
                    let idx = gy_y as usize * work.w + gx_x as usize;
                    bg = bg
                        .max((work.gx_clean[idx] * nx + work.gy_clean[idx] * ny).abs())
                        .max((work.gx_raw[idx] * nx + work.gy_raw[idx] * ny).abs());
                }
            }
            if bg >= thresh {
                run_grad_hits += 1;
            }
            if color_dist(c_side, c_opp) >= 14.0 {
                run_step_hits += 1;
            }
            s += STEP;
        }
        flush(run_steps, run_grad_hits, run_step_hits, &mut best_score);
    }

    best_score
}

/// Paper-edge Hough line extractor: collects broad local maxima from the full NMS Hough
/// accumulator (bypassing per-sector tablecloth crowding) and re-ranks every candidate line by
/// `continuous_side_run_score` along the exact 0.5-deg line normal.
fn paper_boundary_hough_lines(
    work: &WorkImage,
    gx: &[f32],
    gy: &[f32],
    nms: &[f32],
    max_lines: usize,
) -> Vec<Line2D> {
    const THETA_BINS: usize = 360;
    const RHO_STEP: f32 = 2.0;
    let w = work.w;
    let h = work.h;
    let wf = w as f32;
    let hf = h as f32;
    let max_rho = work.diag.ceil() as usize + 4;
    let rho_bins = (max_rho as f32 * 2.0 / RHO_STEP).ceil() as usize + 2;
    let rho_offset = max_rho as f32;

    let mut cos_t = [0.0f32; THETA_BINS];
    let mut sin_t = [0.0f32; THETA_BINS];
    for t in 0..THETA_BINS {
        let ang = (t as f32) * std::f32::consts::PI / THETA_BINS as f32;
        cos_t[t] = ang.cos();
        sin_t[t] = ang.sin();
    }

    let mut acc = vec![0.0f32; THETA_BINS * rho_bins];
    let margin = 3usize;
    let inv_pi = THETA_BINS as f32 / std::f32::consts::PI;
    let cx = wf * 0.5;
    let cy = hf * 0.5;

    for y in margin..(h.saturating_sub(margin)) {
        let row = y * w;
        let yf = y as f32 + 0.5 - cy;
        for x in margin..(w.saturating_sub(margin)) {
            let idx = row + x;
            let m = nms[idx];
            if m <= 0.0 {
                continue;
            }
            let wt = m / (m + 10.0);
            let mut ang = gy[idx].atan2(gx[idx]);
            if ang < 0.0 {
                ang += std::f32::consts::PI;
            }
            let t_center = (ang * inv_pi).round() as isize;
            let xf = x as f32 + 0.5 - cx;
            // Vote across +/-2.5 deg around the Sobel gradient normal using centered coordinates
            // so rotated paper edges (even with Sobel's ~2.1 deg diagonal bias) focus cleanly into
            // a sharp Hough peak without changing Sobel's smoothing on faint white-on-white edges.
            for dt in -5isize..=5 {
                let tb = (t_center + dt).rem_euclid(THETA_BINS as isize) as usize;
                let rho_c = xf * cos_t[tb] + yf * sin_t[tb];
                let rb = ((rho_c + rho_offset) / RHO_STEP).round() as isize;
                if rb >= 0 && (rb as usize) < rho_bins {
                    let w_ang = match dt.abs() {
                        0 => wt,
                        1 => wt * 0.90,
                        2 => wt * 0.78,
                        3 => wt * 0.62,
                        4 => wt * 0.45,
                        _ => wt * 0.28,
                    };
                    acc[tb * rho_bins + rb as usize] += w_ang;
                }
            }
        }
    }

    let min_votes = (w.min(h) as f32 * 0.028).max(11.0);
    let mut peaks: Vec<(f32, usize, usize)> = Vec::new();
    for tb in 0..THETA_BINS {
        let base = tb * rho_bins;
        for rb in 1..(rho_bins - 1) {
            let v = acc[base + rb];
            if v < min_votes {
                continue;
            }
            // Tight +/-1 bin (+/-0.5 deg, +/-2 px) NMS so a strong tablecloth grid line 4-6 px
            // away from a paper edge can never suppress the paper edge peak!
            let mut is_max = true;
            'nbr: for dt in -1isize..=1 {
                let ntb = (tb as isize + dt).rem_euclid(THETA_BINS as isize) as usize;
                let nbase = ntb * rho_bins;
                for dr in -1isize..=1 {
                    if dt == 0 && dr == 0 {
                        continue;
                    }
                    let nrb = (rb as isize + dr) as usize;
                    if acc[nbase + nrb] > v {
                        is_max = false;
                        break 'nbr;
                    }
                }
            }
            if is_max {
                peaks.push((v, tb, rb));
            }
        }
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));

    // Score peaks with `continuous_side_run_score` BEFORE deduplication so nearby tablecloth grid
    // lines (higher raw votes, zero continuous run!) never shadow & delete true paper edges!
    let mut ranked: Vec<Line2D> = Vec::with_capacity(64);
    for (_, tb, rb) in peaks.into_iter().take(1500) {
        let theta = (tb as f32) * std::f32::consts::PI / THETA_BINS as f32;
        let rho_c = (rb as f32) * RHO_STEP - rho_offset;
        // Convert centered rho_c back to image-origin rho: nx*(x-cx) + ny*(y-cy) = rho_c
        let rho = rho_c + cx * cos_t[tb] + cy * sin_t[tb];
        let mut line = Line2D::from_theta_rho(theta, rho, 0.0);
        let run_sc = continuous_side_run_score(work, &line);
        if run_sc >= 65.0 {
            line.strength = run_sc;
            ranked.push(line);
        }
    }
    ranked.sort_by(|a, b| b.strength.total_cmp(&a.strength));

    let min_rho_sep = (w.min(h) as f32 * 0.015).clamp(6.0, 12.0);
    let min_ang_sep = 3.5f32.to_radians();
    let mut selected: Vec<Line2D> = Vec::with_capacity(max_lines);
    // Keep angular diversity so long vertical table/border lines cannot fill all slots and crowd
    // out the shorter top/bottom edges of portrait documents!
    let mut sector_counts = [0usize; 12];

    for line in ranked {
        let duplicate = selected.iter().any(|s| {
            if angle_diff_pi(s.theta, line.theta) > min_ang_sep {
                return false;
            }
            let sign = if s.nx * line.nx + s.ny * line.ny >= 0.0 { 1.0 } else { -1.0 };
            (s.signed_dist(cx, cy) - line.signed_dist(cx, cy) * sign).abs() < min_rho_sep
        });
        if duplicate {
            continue;
        }
        let sector = ((line.theta / std::f32::consts::PI) * 12.0).floor() as usize % 12;
        if sector_counts[sector] >= 7 && selected.len() >= max_lines / 2 {
            continue;
        }
        sector_counts[sector] += 1;
        selected.push(line);
        if selected.len() >= max_lines {
            break;
        }
    }
    selected
}

fn gradient_hough_lines(
    work: &WorkImage,
    gx: &[f32],
    gy: &[f32],
    nms: &[f32],
    suppress_printed_ink: bool,
    max_lines: usize,
) -> Vec<Line2D> {
    const THETA_BINS: usize = 360; // 0.5 degree per bin in [0, 180)
    const RHO_STEP: f32 = 2.0;
    let w = work.w;
    let h = work.h;
    let max_rho = work.diag.ceil() as usize + 4;
    let rho_bins = (max_rho as f32 * 2.0 / RHO_STEP).ceil() as usize + 2;
    let rho_offset = max_rho as f32;

    let mut cos_t = [0.0f32; THETA_BINS];
    let mut sin_t = [0.0f32; THETA_BINS];
    for t in 0..THETA_BINS {
        let ang = (t as f32) * std::f32::consts::PI / THETA_BINS as f32;
        cos_t[t] = ang.cos();
        sin_t[t] = ang.sin();
    }

    let mut acc = vec![0.0f32; THETA_BINS * rho_bins];
    let margin = 3usize;
    let inv_pi = THETA_BINS as f32 / std::f32::consts::PI;

    for y in margin..(h.saturating_sub(margin)) {
        let row = y * w;
        let yf = y as f32 + 0.5;
        for x in margin..(w.saturating_sub(margin)) {
            let idx = row + x;
            let m = nms[idx];
            if m <= 0.0 {
                continue;
            }
            // Soft-clipped voting weight: length & straightness beat raw printed-ink darkness.
            let mut wt = m / (m + 14.0);
            if suppress_printed_ink && is_thin_printed_ink_pixel(work, x, y, gx[idx], gy[idx], m) {
                wt *= 0.12;
            }
            let mut ang = gy[idx].atan2(gx[idx]);
            if ang < 0.0 {
                ang += std::f32::consts::PI;
            }
            let t_center = (ang * inv_pi).round() as isize;
            let xf = x as f32 + 0.5;
            for dt in -1isize..=1 {
                let tb = (t_center + dt).rem_euclid(THETA_BINS as isize) as usize;
                let rho = xf * cos_t[tb] + yf * sin_t[tb];
                let rb = ((rho + rho_offset) / RHO_STEP).round() as isize;
                if rb >= 0 && (rb as usize) < rho_bins {
                    let w_ang = if dt == 0 { wt } else { wt * 0.55 };
                    acc[tb * rho_bins + rb as usize] += w_ang;
                }
            }
        }
    }

    // Collect local maxima with non-maximum suppression and angular diversity.
    let min_votes = (w.min(h) as f32) * 0.06;
    let mut peaks: Vec<(f32, usize, usize)> = Vec::new();
    for tb in 0..THETA_BINS {
        let base = tb * rho_bins;
        for rb in 2..(rho_bins - 2) {
            let v = acc[base + rb];
            if v < min_votes {
                continue;
            }
            let mut is_max = true;
            'nbr: for dt in -2isize..=2 {
                let ntb = (tb as isize + dt).rem_euclid(THETA_BINS as isize) as usize;
                let nbase = ntb * rho_bins;
                for dr in -2isize..=2 {
                    if dt == 0 && dr == 0 {
                        continue;
                    }
                    let nrb = (rb as isize + dr) as usize;
                    if acc[nbase + nrb] > v {
                        is_max = false;
                        break 'nbr;
                    }
                }
            }
            if is_max {
                peaks.push((v, tb, rb));
            }
        }
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));

    let mut selected: Vec<Line2D> = Vec::with_capacity(max_lines);
    let mut sector_counts = [0usize; 12]; // 15-degree sectors
    let min_rho_sep = (w.min(h) as f32 * 0.02).clamp(8.0, 18.0);
    let min_ang_sep = 4.5f32.to_radians();

    for (v, tb, rb) in peaks {
        let theta = (tb as f32) * std::f32::consts::PI / THETA_BINS as f32;
        let rho = (rb as f32) * RHO_STEP - rho_offset;
        let line = Line2D::from_theta_rho(theta, rho, v);
        let duplicate = selected.iter().any(|s| {
            let ad = angle_diff_pi(s.theta, line.theta);
            if ad > min_ang_sep {
                return false;
            }
            // Compare signed distance at image center to handle theta wrap-around near 0/pi.
            let cx = w as f32 * 0.5;
            let cy = h as f32 * 0.5;
            let d1 = s.signed_dist(cx, cy);
            let sign = if s.nx * line.nx + s.ny * line.ny >= 0.0 { 1.0 } else { -1.0 };
            let d2 = line.signed_dist(cx, cy) * sign;
            (d1 - d2).abs() < min_rho_sep
        });
        if duplicate {
            continue;
        }
        let sector = ((line.theta / std::f32::consts::PI) * 12.0).floor() as usize % 12;
        if sector_counts[sector] >= 5 && selected.len() >= max_lines / 2 {
            continue;
        }
        sector_counts[sector] += 1;
        selected.push(line);
        if selected.len() >= max_lines {
            break;
        }
    }
    selected
}

/// Traces connected NMS edge chains with consistent gradient orientation and fits straight lines.
/// Essential for small cards (~15% area) whose edges are shorter than full-image background lines.
fn extract_edge_chain_lines(
    gx: &[f32],
    gy: &[f32],
    nms: &[f32],
    w: usize,
    h: usize,
    max_lines: usize,
) -> Vec<Line2D> {
    let n = w * h;
    let mut visited = vec![0u8; n];
    let min_span = (w.min(h) as f32) * 0.11;
    let cos_tol = 16.0f32.to_radians().cos();
    let mut lines = Vec::new();
    let mut stack = Vec::new();

    for sy in 3..(h.saturating_sub(3)) {
        for sx in 3..(w.saturating_sub(3)) {
            let sidx = sy * w + sx;
            if nms[sidx] <= 0.0 || visited[sidx] != 0 {
                continue;
            }
            let sm = nms[sidx];
            let sdx = gx[sidx] / sm;
            let sdy = gy[sidx] / sm;
            visited[sidx] = 1;
            stack.clear();
            stack.push((sx, sy));
            let mut pts: Vec<(f32, f32, f32)> = Vec::new();
            let (mut min_x, mut max_x) = (sx, sx);
            let (mut min_y, mut max_y) = (sy, sy);

            while let Some((x, y)) = stack.pop() {
                let idx = y * w + x;
                pts.push((x as f32 + 0.5, y as f32 + 0.5, nms[idx]));
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                for dy in -1isize..=1 {
                    let ny = (y as isize + dy) as usize;
                    if ny < 2 || ny + 2 >= h {
                        continue;
                    }
                    for dx in -1isize..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = (x as isize + dx) as usize;
                        if nx < 2 || nx + 2 >= w {
                            continue;
                        }
                        let ni = ny * w + nx;
                        if visited[ni] != 0 || nms[ni] <= 0.0 {
                            continue;
                        }
                        let nm = nms[ni];
                        let dot = (gx[ni] * sdx + gy[ni] * sdy) / nm;
                        if dot.abs() >= cos_tol {
                            visited[ni] = 1;
                            stack.push((nx, ny));
                        }
                    }
                }
            }

            let span = ((max_x - min_x) as f32).hypot((max_y - min_y) as f32);
            if span < min_span || pts.len() < 24 {
                continue;
            }
            // Weighted PCA line fit
            let mut sw = 0.0f64;
            let mut mx = 0.0f64;
            let mut my = 0.0f64;
            for &(x, y, wt) in &pts {
                let w64 = wt.min(40.0) as f64;
                sw += w64;
                mx += w64 * x as f64;
                my += w64 * y as f64;
            }
            mx /= sw;
            my /= sw;
            let (mut sxx, mut sxy, mut syy) = (0.0f64, 0.0f64, 0.0f64);
            for &(x, y, wt) in &pts {
                let w64 = wt.min(40.0) as f64;
                let dx = x as f64 - mx;
                let dy = y as f64 - my;
                sxx += w64 * dx * dx;
                sxy += w64 * dx * dy;
                syy += w64 * dy * dy;
            }
            // Principal axis angle of points -> normal is perpendicular
            let dir_ang = 0.5 * (2.0 * sxy).atan2(sxx - syy);
            let norm_ang = (dir_ang + std::f64::consts::FRAC_PI_2) as f32;
            let nx = norm_ang.cos();
            let ny = norm_ang.sin();
            // Check straightness (RMS distance to fitted line)
            let rho = nx * mx as f32 + ny * my as f32;
            let mut sq_err = 0.0f32;
            for &(x, y, _) in &pts {
                let d = nx * x + ny * y - rho;
                sq_err += d * d;
            }
            let rms = (sq_err / pts.len() as f32).sqrt();
            if rms <= 3.5 {
                let line = Line2D::from_theta_rho(norm_ang, rho, span);
                lines.push(line);
            }
        }
    }

    lines.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    lines.truncate(max_lines);
    lines
}

fn deduplicate_lines(mut lines: Vec<Line2D>, w: usize, h: usize, max_keep: usize) -> Vec<Line2D> {
    lines.sort_by(|a, b| b.strength.total_cmp(&a.strength));
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let min_rho = (w.min(h) as f32 * 0.018).clamp(7.0, 15.0);
    let min_ang = 3.5f32.to_radians();
    let mut out: Vec<Line2D> = Vec::with_capacity(max_keep);
    let mut sectors = [0usize; 12];

    for line in lines {
        let dup = out.iter().any(|s| {
            if angle_diff_pi(s.theta, line.theta) > min_ang {
                return false;
            }
            let sign = if s.nx * line.nx + s.ny * line.ny >= 0.0 { 1.0 } else { -1.0 };
            (s.signed_dist(cx, cy) - line.signed_dist(cx, cy) * sign).abs() < min_rho
        });
        if dup {
            continue;
        }
        let sec = ((line.theta / std::f32::consts::PI) * 12.0).floor() as usize % 12;
        if sectors[sec] >= 6 && out.len() >= max_keep * 2 / 3 {
            continue;
        }
        sectors[sec] += 1;
        out.push(line);
        if out.len() >= max_keep {
            break;
        }
    }
    out
}

/// Ultra-fast coarse edge-support check (8 samples per edge, zero allocations) to reject bogus
/// line-intersection quads before deduplication and full scoring.
#[inline]
fn coarse_quad_has_edge_support(work: &WorkImage, quad: &PageQuad) -> bool {
    let wf = work.w as f32;
    let hf = work.h as f32;
    let thresh = (work.noise_floor * 1.1).max(2.0);
    let mut total_hits = 0usize;
    let mut total_checked = 0usize;
    let mut weak_edges = 0usize;
    for e in 0..4 {
        let p0 = [quad[e][0] * wf, quad[e][1] * hf];
        let p1 = [quad[(e + 1) % 4][0] * wf, quad[(e + 1) % 4][1] * hf];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = dx.hypot(dy).max(1.0);
        let nx = dy / len;
        let ny = -dx / len;
        let mut hits = 0usize;
        let mut checked = 0usize;
        for s in 0..8 {
            let t = 0.10 + 0.80 * (s as f32 / 7.0);
            let px = p0[0] + dx * t;
            let py = p0[1] + dy * t;
            if px < 3.0 || px > wf - 4.0 || py < 3.0 || py > hf - 4.0 {
                continue;
            }
            checked += 1;
            let mut hit = false;
            for d_i in [-2i32, 0, 2] {
                let sx = (px + nx * d_i as f32).round() as isize;
                let sy = (py + ny * d_i as f32).round() as isize;
                if sx >= 1 && sx < work.w as isize - 1 && sy >= 1 && sy < work.h as isize - 1 {
                    let idx = sy as usize * work.w + sx as usize;
                    let g = (work.gx_raw[idx] * nx + work.gy_raw[idx] * ny)
                        .abs()
                        .max((work.gx_clean[idx] * nx + work.gy_clean[idx] * ny).abs());
                    if g >= thresh {
                        hit = true;
                        break;
                    }
                }
            }
            if hit {
                hits += 1;
            }
        }
        total_hits += hits;
        total_checked += checked;
        if checked >= 4 && hits * 4 < checked {
            weak_edges += 1;
        }
    }
    weak_edges <= 1 && total_checked > 0 && total_hits * 100 >= total_checked * 42
}

/// Assembles candidate convex quads by intersecting pairs of roughly opposite lines.
fn assemble_quads_from_lines(work: &WorkImage, lines: &[Line2D], out_quads: &mut Vec<PageQuad>) {
    let wf = work.w as f32;
    let hf = work.h as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.5;
    let min_sep = wf.min(hf) * 0.11;
    // Allow up to 46-degree convergence between opposite edges for steep 35-degree tilt photos.
    let max_opp_angle = 46.0f32.to_radians();
    let min_adj_angle = 38.0f32.to_radians();

    // Build opposite line pairs
    let mut pairs: Vec<(usize, usize, f32)> = Vec::new();
    let m = lines.len();
    for i in 0..m {
        for j in (i + 1)..m {
            let ad = angle_diff_pi(lines[i].theta, lines[j].theta);
            if ad > max_opp_angle {
                continue;
            }
            let sign = if lines[i].nx * lines[j].nx + lines[i].ny * lines[j].ny >= 0.0 {
                1.0
            } else {
                -1.0
            };
            let sep = (lines[i].signed_dist(cx, cy) - lines[j].signed_dist(cx, cy) * sign).abs();
            if sep < min_sep {
                continue;
            }
            let mx = lines[i].nx + lines[j].nx * sign;
            let my = lines[i].ny + lines[j].ny * sign;
            let mut mean_t = my.atan2(mx);
            if mean_t < 0.0 {
                mean_t += std::f32::consts::PI;
            }
            pairs.push((i, j, mean_t));
        }
    }

    if pairs.len() > 160 {
        pairs.sort_by(|a, b| {
            let sa = lines[a.0].strength + lines[a.1].strength;
            let sb = lines[b.0].strength + lines[b.1].strength;
            sb.total_cmp(&sa)
        });
        pairs.truncate(160);
    }

    let p_len = pairs.len();
    for pi in 0..p_len {
        let (a, b, ta) = pairs[pi];
        for &(c, d, tb) in &pairs[(pi + 1)..p_len] {
            if a == c || a == d || b == c || b == d {
                continue;
            }
            if angle_diff_pi(ta, tb) < min_adj_angle {
                continue;
            }
            let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
                lines[a].intersect(&lines[c]),
                lines[a].intersect(&lines[d]),
                lines[b].intersect(&lines[d]),
                lines[b].intersect(&lines[c]),
            ) else {
                continue;
            };
            let raw = [
                [p0[0] / wf, p0[1] / hf],
                [p1[0] / wf, p1[1] / hf],
                [p2[0] / wf, p2[1] / hf],
                [p3[0] / wf, p3[1] / hf],
            ];
            let q = order_quad_canonical(raw);
            if is_geometrically_plausible_unclamped(&q, wf, hf, 0.78)
                && coarse_quad_has_edge_support(work, &q)
            {
                out_quads.push(q);
            }
        }
    }
}

fn deduplicate_quads(quads: Vec<PageQuad>, tol: f32) -> Vec<PageQuad> {
    let mut out: Vec<PageQuad> = Vec::with_capacity(quads.len().min(600));
    for q in quads {
        let dup = out.iter().any(|e| {
            let mut max_d = 0.0f32;
            for i in 0..4 {
                max_d = max_d.max((q[i][0] - e[i][0]).hypot(q[i][1] - e[i][1]));
            }
            max_d < tol
        });
        if !dup {
            out.push(q);
        }
    }
    out
}

// ──────────────────────── Stage 2: Physics-Based Quad Scoring ────────────────────────

#[derive(Clone, Debug)]
struct EdgeMetrics {
    in_frame_frac: f32,
    edge_support: f32,
    contrast_step: f32,
    rg_step: f32,
    printed_frac: f32,
    shadow_cut_frac: f32,
    outside_text_clip: f32,
    /// Distance of outside-edge strip from the image border/background color model.
    bg_mismatch: f32,
    /// True when the background is bright+colored patterned cloth yet the strip outside this edge
    /// is uniform interior paper (proving this edge is an internal cut like a shaded table row).
    internal_paper_cut: bool,
    /// 80th-percentile color variation along the inside strip (high on plaid/clutter/union notches).
    inner_edge_var: f32,
    /// Longest unsupported gap fraction along this edge.
    max_gap_frac: f32,
    /// Fraction of edge showing opposing luminance flips (plaid/checkered grid lines).
    plaid_flip: f32,
    /// Checkered/plaid pattern score (`0..1`) measured along the inner margin strip of this edge.
    inner_checkered: f32,
    /// Majority sign of `(L_in - L_out)` along the edge (`+1` brighter inside, `-1` darker inside, `0` mixed).
    luma_polarity: f32,
    contact_shadow_frac: f32,
}

#[derive(Clone, Debug)]
struct QuadScore {
    quad: PageQuad,
    total: f32,
    edges: [EdgeMetrics; 4],
    min_edge_support: f32,
    mean_edge_support: f32,
    mean_printed_frac: f32,
    max_shadow_cut: f32,
    max_outside_clip: f32,
    max_inner_edge_var: f32,
    max_plaid_flip: f32,
    max_inner_checkered: f32,
    desk_corners: usize,
    max_contact_shadow: f32,
    global_sep: f32,
    interior_dev_rg: f32,
    area: f32,
    clipped: bool,
}

/// Measures whether a strip parallel to `p0 -> p1` shifted by `offset_px` along outward normal
/// `(nx, ny)` exhibits a checkered/gingham/plaid pattern rather than uniform paper.
/// Smooth-only sampling skips printed text strokes and white text inside dark header banners.
/// Returns `(checkered_score_0_1, smooth_transitions, border_cloth_frac)`.
#[allow(clippy::too_many_arguments)]
fn measure_strip_checkered(
    work: &WorkImage,
    border: &BorderModel,
    p0: [f32; 2],
    dx: f32,
    dy: f32,
    nx: f32,
    ny: f32,
    offset_px: f32,
    int_c: [f32; 3],
    int_rg: [f32; 2],
) -> (f32, usize, f32) {
    if !border.is_patterned {
        return (0.0, 0, 0.0);
    }
    const N: usize = 36;
    let wf = work.w as f32;
    let hf = work.h as f32;

    let mut smooth_cnt = 0usize;
    let mut cloth_hits = 0usize;
    let mut any_border_hits = 0usize;
    let mut transitions = 0usize;
    let mut has_anchor = false;
    let mut anchor_c = [0.0f32; 3];
    let mut anchor_rg = [0.0f32; 2];
    let mut has_pending = false;

    for s in 0..N {
        let t = 0.04 + 0.92 * (s as f32 / (N - 1) as f32);
        let sx = p0[0] + dx * t + nx * offset_px;
        let sy = p0[1] + dy * t + ny * offset_px;
        if sx < 2.0 || sx > wf - 3.0 || sy < 2.0 || sy > hf - 3.0 {
            continue;
        }
        let ix = sx.round() as usize;
        let iy = sy.round() as usize;
        let idx = iy * work.w + ix;
        if work.local_range[idx] >= 34.0 || work.ink_mask[idx] != 0 {
            continue;
        }
        smooth_cnt += 1;
        let c = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
        let rg = [work.rg_r[idx], work.rg_g[idx]];

        if !border.clusters.is_empty() {
            let mut d_border = f32::INFINITY;
            for &bc in &border.clusters {
                d_border = d_border.min(color_dist(c, bc));
            }
            if d_border < 26.0 {
                any_border_hits += 1;
                let d_paper = color_dist(c, int_c);
                let drg_paper = rg_dist(rg, int_rg);
                // Neutral light/medium gray shaded table rows are not colored tablecloth squares!
                let is_neutral_shade = c[0] > 130.0 && drg_paper < 5.5;
                if !is_neutral_shade
                    && d_paper > 20.0
                    && (drg_paper > 3.5 || d_paper > 32.0)
                    && d_border * 1.25 < d_paper
                {
                    cloth_hits += 1;
                }
            }
        }

        if !has_anchor {
            anchor_c = c;
            anchor_rg = rg;
            has_anchor = true;
            continue;
        }
        let dc = color_dist(c, anchor_c);
        let dl = (c[0] - anchor_c[0]).abs();
        let drg = rg_dist(rg, anchor_rg);
        if dc > 16.0 && (dl > 10.0 || drg > 3.5) {
            if dc > 26.0 || has_pending {
                transitions += 1;
                anchor_c = c;
                anchor_rg = rg;
                has_pending = false;
            } else {
                has_pending = true;
            }
        } else {
            has_pending = false;
        }
    }

    if smooth_cnt < 6 {
        return (0.0, 0, 0.0);
    }
    let cloth_frac = cloth_hits as f32 / smooth_cnt as f32;
    let border_match_frac = any_border_hits as f32 / smooth_cnt as f32;
    let osc = ((transitions as f32 - 1.5) / 4.5).clamp(0.0, 1.0);
    let score = if transitions >= 3 && cloth_frac >= 0.12 {
        (0.45 + 0.55 * osc).max(cloth_frac).min(1.0)
    } else if transitions >= 2 && cloth_frac >= 0.18 {
        (0.35 + 0.45 * cloth_frac).min(1.0)
    } else if transitions >= 4 && border_match_frac >= 0.55 {
        (0.35 + 0.45 * osc).min(0.85)
    } else {
        0.0
    };
    (score, transitions, cloth_frac)
}

#[inline]
fn nth_f32(slice: &mut [f32], pct_num: usize, pct_den: usize, default: f32) -> f32 {
    if slice.is_empty() {
        return default;
    }
    let k = (slice.len() * pct_num / pct_den).min(slice.len() - 1);
    *slice.select_nth_unstable_by(k, |a, b| a.total_cmp(b)).1
}

/// Checks whether the strip immediately outside edge `p0 -> p1` (`d = +10 px` OR `d = +18 px`,
/// evaluated individually at each depth — NEVER pooled across depths so a horizontal white table
/// row + horizontal gray shaded table row can never mimic a checkered cloth!) sits on a
/// bright-and-colored patterned tablecloth matching `border.clusters`.
#[allow(clippy::too_many_arguments)]
fn outside_strip_is_patterned_cloth(
    work: &WorkImage,
    border: &BorderModel,
    p0: [f32; 2],
    dx: f32,
    dy: f32,
    nx: f32,
    ny: f32,
    int_c: [f32; 3],
    int_rg: [f32; 2],
) -> bool {
    if !border.is_patterned {
        return false;
    }
    let has_bright = border.clusters.iter().any(|&bc| color_dist(bc, int_c) < 28.0);
    let has_colored = border.clusters.iter().any(|&bc| color_dist(bc, int_c) > 45.0);
    if !(has_bright && has_colored) {
        return false;
    }
    let wf = work.w as f32;
    let hf = work.h as f32;
    for &d_off in &[10.0f32, 18.0] {
        let mut checked = 0usize;
        let mut colored_cloth_hits = 0usize;
        let mut bright_cloth_hits = 0usize;
        for s in 0..24 {
            let t = 0.06 + 0.88 * (s as f32 / 23.0);
            let sx = p0[0] + dx * t + nx * d_off;
            let sy = p0[1] + dy * t + ny * d_off;
            if sx < 2.0 || sx > wf - 3.0 || sy < 2.0 || sy > hf - 3.0 {
                continue;
            }
            checked += 1;
            let c = work.sample_closed_color(sx, sy);
            let rg = work.sample_rg(sx, sy);
            let d_int = color_dist(c, int_c);
            let is_neutral_shade = c[0] > 130.0 && rg_dist(rg, int_rg) < 5.5;
            if d_int < 28.0 {
                bright_cloth_hits += 1;
            } else if !is_neutral_shade && d_int > 34.0 {
                let mut d_bc = f32::INFINITY;
                for &bc in &border.clusters {
                    d_bc = d_bc.min(color_dist(c, bc));
                }
                if d_bc < 26.0 {
                    colored_cloth_hits += 1;
                }
            }
        }
        if checked >= 10 {
            let col_f = colored_cloth_hits as f32 / checked as f32;
            let brt_f = bright_cloth_hits as f32 / checked as f32;
            if col_f >= 0.18 && brt_f >= 0.15 {
                return true;
            }
        }
    }
    false
}

fn evaluate_quad(work: &WorkImage, border: &BorderModel, quad: &PageQuad) -> QuadScore {
    let wf = work.w as f32;
    let hf = work.h as f32;

    // 1. Interior paper statistics (8x8 bilinear grid inset from edges, stack-allocated zero-heap!).
    let mut int_l = [0.0f32; 64];
    let mut int_o1 = [0.0f32; 64];
    let mut int_o2 = [0.0f32; 64];
    let mut int_rg_r = [0.0f32; 64];
    let mut int_rg_g = [0.0f32; 64];
    let mut int_len = 0usize;
    for iy in 0..8 {
        let v = 0.10 + 0.80 * (iy as f32 / 7.0);
        for ix in 0..8 {
            let u = 0.10 + 0.80 * (ix as f32 / 7.0);
            let px = (1.0 - v) * ((1.0 - u) * quad[0][0] + u * quad[1][0])
                + v * ((1.0 - u) * quad[3][0] + u * quad[2][0]);
            let py = (1.0 - v) * ((1.0 - u) * quad[0][1] + u * quad[1][1])
                + v * ((1.0 - u) * quad[3][1] + u * quad[2][1]);
            if (0.01..=0.99).contains(&px) && (0.01..=0.99).contains(&py) {
                let x = px * wf;
                let y = py * hf;
                let c = work.sample_closed_color(x, y);
                let rg = work.sample_rg(x, y);
                int_l[int_len] = c[0];
                int_o1[int_len] = c[1];
                int_o2[int_len] = c[2];
                int_rg_r[int_len] = rg[0];
                int_rg_g[int_len] = rg[1];
                int_len += 1;
            }
        }
    }
    let int_c = [
        nth_f32(&mut int_l[..int_len], 1, 2, 128.0),
        nth_f32(&mut int_o1[..int_len], 1, 2, 0.0),
        nth_f32(&mut int_o2[..int_len], 1, 2, 0.0),
    ];
    let mut rg_r_copy = int_rg_r;
    let mut rg_g_copy = int_rg_g;
    let int_rg_med = [
        nth_f32(&mut rg_r_copy[..int_len], 1, 2, 85.0),
        nth_f32(&mut rg_g_copy[..int_len], 1, 2, 85.0),
    ];
    let mut rg_devs = [0.0f32; 64];
    for i in 0..int_len {
        rg_devs[i] = rg_dist([int_rg_r[i], int_rg_g[i]], int_rg_med);
    }
    let interior_dev_rg = nth_f32(&mut rg_devs[..int_len], 55, 100, 20.0);

    // Check whether the 4 interior corners actually contain paper rather than an empty-desk notch
    // (catches union-of-two-overlapping-sheets hulls without EVER firing on dark header banners or
    // shadowed corners, which still have crisp paper edges meeting at the corner!).
    let corner_uvs = [
        (0.055f32, 0.055f32),
        (0.945, 0.055),
        (0.945, 0.945),
        (0.055, 0.945),
    ];
    let corner_thresh = (work.noise_floor * 1.4).max(3.5);
    let corner_edge_hit = |a: [f32; 2], b: [f32; 2], ts: &[f32]| -> f32 {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy).max(1.0);
        let enx = dy / len;
        let eny = -dx / len;
        let mut hits = 0usize;
        let mut chk = 0usize;
        for &t in ts {
            let ex = a[0] + dx * t;
            let ey = a[1] + dy * t;
            if ex < 3.0 || ex > wf - 4.0 || ey < 3.0 || ey > hf - 4.0 {
                continue;
            }
            chk += 1;
            let mut bg = 0.0f32;
            for d_i in -2i32..=2 {
                let sx = (ex + enx * d_i as f32).round() as isize;
                let sy = (ey + eny * d_i as f32).round() as isize;
                if sx >= 1 && sx < work.w as isize - 1 && sy >= 1 && sy < work.h as isize - 1 {
                    let idx = sy as usize * work.w + sx as usize;
                    bg = bg.max((work.gx_raw[idx] * enx + work.gy_raw[idx] * eny).abs());
                    bg = bg.max((work.gx_clean[idx] * enx + work.gy_clean[idx] * eny).abs());
                }
            }
            if bg >= corner_thresh {
                hits += 1;
            }
        }
        if chk == 0 {
            1.0
        } else {
            hits as f32 / chk as f32
        }
    };

    let mut desk_corners = 0usize;
    if !border.clusters.is_empty() {
        for (c_idx, &(u, v)) in corner_uvs.iter().enumerate() {
            let px = (1.0 - v) * ((1.0 - u) * quad[0][0] + u * quad[1][0])
                + v * ((1.0 - u) * quad[3][0] + u * quad[2][0]);
            let py = (1.0 - v) * ((1.0 - u) * quad[0][1] + u * quad[1][1])
                + v * ((1.0 - u) * quad[3][1] + u * quad[2][1]);
            if (0.01..=0.99).contains(&px) && (0.01..=0.99).contains(&py) {
                let cc = work.sample_closed_color(px * wf, py * hf);
                let mut d_border = f32::INFINITY;
                for &bc in &border.clusters {
                    d_border = d_border.min(color_dist(cc, bc));
                }
                let d_paper = color_dist(cc, int_c);
                if d_border < 24.0 && d_paper > 32.0 && d_border * 1.6 < d_paper {
                    // Verify that at least one edge meeting at this corner is actually dead/missing
                    // right at the corner (distinguishes empty-desk union notches from dark headers!).
                    let p_prev = [quad[(c_idx + 3) % 4][0] * wf, quad[(c_idx + 3) % 4][1] * hf];
                    let p_cur = [quad[c_idx][0] * wf, quad[c_idx][1] * hf];
                    let p_next = [quad[(c_idx + 1) % 4][0] * wf, quad[(c_idx + 1) % 4][1] * hf];
                    let h1 = corner_edge_hit(p_prev, p_cur, &[0.90, 0.93, 0.96]);
                    let h2 = corner_edge_hit(p_cur, p_next, &[0.04, 0.07, 0.10]);
                    if h1.min(h2) < 0.40 {
                        desk_corners += 1;
                    }
                }
            }
        }
    }

    // 2. Per-edge profile & gradient evaluation (all stack-allocated for lock-free Rayon speed).
    const SAMPLES: usize = 36;
    let thresh_raw = (work.noise_floor * 1.2).max(2.2);
    let thresh_clean = (work.noise_floor * 1.05).max(2.0);

    let mut out_sep_buf = [0.0f32; SAMPLES * 4];
    let mut out_sep_len = 0usize;
    let mut edges: [EdgeMetrics; 4] = std::array::from_fn(|_| EdgeMetrics {
        in_frame_frac: 0.0,
        edge_support: 0.0,
        contrast_step: 0.0,
        rg_step: 0.0,
        printed_frac: 0.0,
        shadow_cut_frac: 0.0,
        outside_text_clip: 0.0,
        bg_mismatch: 0.0,
        internal_paper_cut: false,
        inner_edge_var: 0.0,
        max_gap_frac: 0.0,
        plaid_flip: 0.0,
        inner_checkered: 0.0,
        luma_polarity: 0.0,
        contact_shadow_frac: 0.0,
    });
    let clipped = quad
        .iter()
        .any(|p| p[0] < -0.002 || p[0] > 1.002 || p[1] < -0.002 || p[1] > 1.002);

    for (e, slot) in edges.iter_mut().enumerate() {
        let p0 = [quad[e][0] * wf, quad[e][1] * hf];
        let p1 = [quad[(e + 1) % 4][0] * wf, quad[(e + 1) % 4][1] * hf];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = dx.hypot(dy).max(1.0);
        let nx = dy / len;
        let ny = -dx / len;

        let mut in_frame = 0usize;
        let mut sup_hits = 0usize;
        let mut printed_hits = 0usize;
        let mut shadow_hits = 0usize;
        let mut contact_hits = 0usize;
        let mut pos_pol = 0usize;
        let mut neg_pol = 0usize;
        let mut strong_pos = 0usize;
        let mut strong_neg = 0usize;
        let mut clip_ink_hits = 0usize;
        let mut clip_checked = 0usize;
        let mut steps = [0.0f32; SAMPLES];
        let mut steps_len = 0usize;
        let mut rg_steps = [0.0f32; SAMPLES];
        let mut bg_mismatches = [0.0f32; SAMPLES];
        let mut bg_len = 0usize;
        let mut in_rg_r = [0.0f32; SAMPLES];
        let mut in_rg_g = [0.0f32; SAMPLES];
        let mut in_rg_len = 0usize;
        let mut in_rg_all_r = [0.0f32; SAMPLES];
        let mut in_rg_all_g = [0.0f32; SAMPLES];
        let mut cur_gap = 0usize;
        let mut max_gap = 0usize;

        // Check whether the strip immediately OUTSIDE this edge is a checkered tablecloth so
        // woven cloth accents outside a real paper edge are never misread as clipped document ink.
        // Keep inner margin probes shallow (-5.5 px, and -10.5 px only on long edges) so small ID
        // cards never probe into interior portrait photos!
        let (out_checkered, _, _) =
            measure_strip_checkered(work, border, p0, dx, dy, nx, ny, 10.0, int_c, int_rg_med);
        let out_is_cloth = out_checkered >= 0.35
            || outside_strip_is_patterned_cloth(
                work,
                border,
                p0,
                dx,
                dy,
                nx,
                ny,
                int_c,
                int_rg_med,
            );
        // On a bright+colored patterned background (like a cream-and-color checkered cloth),
        // `bg_mismatch` alone cannot distinguish white paper from cream cloth squares. If the
        // outside strip at both +14 px and +28 px is almost entirely uniform interior paper with
        // virtually zero colored background, this edge is an internal cut inside the sheet!
        // Strictly require `border.is_patterned` so uneven lighting or a single crossing shadow on
        // a uniform white desk never triggers false internal-cut penalties on the real paper edges!
        let border_has_bright_and_colored = border.is_patterned
            && border.clusters.iter().any(|&bc| color_dist(bc, int_c) < 28.0)
            && border.clusters.iter().any(|&bc| color_dist(bc, int_c) > 45.0);
        let mut internal_paper_cut = false;
        if border_has_bright_and_colored && !out_is_cloth {
            let mut chk = 0usize;
            let mut paper_out = 0usize;
            let mut color_out = 0usize;
            for &d_off in &[14.0f32, 28.0] {
                for s in 0..16 {
                    let t = 0.08 + 0.84 * (s as f32 / 15.0);
                    let ox = p0[0] + dx * t + nx * d_off;
                    let oy = p0[1] + dy * t + ny * d_off;
                    if ox < 3.0 || ox > wf - 4.0 || oy < 3.0 || oy > hf - 4.0 {
                        continue;
                    }
                    chk += 1;
                    let co = work.sample_closed_color(ox, oy);
                    let rgo = work.sample_rg(ox, oy);
                    let d_p = color_dist(co, int_c);
                    // Include neutral light/medium gray shaded table rows as paper-interior too
                    // (same chromaticity as paper and well above dark cloth/desk luminance).
                    let is_neutral_shaded_paper =
                        rg_dist(rgo, int_rg_med) < 5.5 && co[0] > 130.0;
                    if d_p < 22.0 || is_neutral_shaded_paper {
                        paper_out += 1;
                    } else if d_p > 36.0 {
                        color_out += 1;
                    }
                }
            }
            if chk >= 12
                && paper_out as f32 / chk as f32 >= 0.82
                && color_out as f32 / chk as f32 <= 0.05
            {
                internal_paper_cut = true;
            }
        }
        let (in_chk1, _, _) =
            measure_strip_checkered(work, border, p0, dx, dy, nx, ny, -5.5, int_c, int_rg_med);
        let in_chk2 = if len >= 220.0 {
            measure_strip_checkered(work, border, p0, dx, dy, nx, ny, -10.5, int_c, int_rg_med).0
        } else {
            0.0
        };
        let inner_checkered = in_chk1.max(in_chk2);

        for s in 0..SAMPLES {
            let t = 0.06 + 0.88 * (s as f32 / (SAMPLES - 1) as f32);
            let px = p0[0] + dx * t;
            let py = p0[1] + dy * t;

            if px < 3.0 || px > wf - 4.0 || py < 3.0 || py > hf - 4.0 {
                continue;
            }
            in_frame += 1;

            let mut best_raw = 0.0f32;
            let mut best_clean = 0.0f32;
            let mut best_d = 0.0f32;
            for d_i in -2i32..=2 {
                let d = d_i as f32;
                let sx = (px + nx * d).round() as isize;
                let sy = (py + ny * d).round() as isize;
                if sx < 1 || sx >= work.w as isize - 1 || sy < 1 || sy >= work.h as isize - 1 {
                    continue;
                }
                let idx = sy as usize * work.w + sx as usize;
                let gr = (work.gx_raw[idx] * nx + work.gy_raw[idx] * ny).abs();
                let gc = (work.gx_clean[idx] * nx + work.gy_clean[idx] * ny).abs();
                if gr > best_raw {
                    best_raw = gr;
                    best_d = d;
                }
                if gc > best_clean {
                    best_clean = gc;
                }
            }

            let c_in1 = work.sample_closed_color(px - nx * 8.0, py - ny * 8.0);
            let c_in2 = work.sample_closed_color(px - nx * 15.0, py - ny * 15.0);
            let c_in = if color_dist(c_in1, int_c) <= color_dist(c_in2, int_c) {
                c_in1
            } else {
                c_in2
            };

            let mut d_max = 11.0f32;
            if nx > 1e-4 {
                d_max = d_max.min((wf - 1.5 - px) / nx);
            } else if nx < -1e-4 {
                d_max = d_max.min((0.5 - px) / nx);
            }
            if ny > 1e-4 {
                d_max = d_max.min((hf - 1.5 - py) / ny);
            } else if ny < -1e-4 {
                d_max = d_max.min((0.5 - py) / ny);
            }
            let has_out = d_max >= 3.0;
            let out_x = px + nx * d_max.max(0.0);
            let out_y = py + ny * d_max.max(0.0);
            let c_out = if has_out {
                let o1 = work.sample_closed_color(out_x, out_y);
                out_sep_buf[out_sep_len] = color_dist(int_c, o1);
                out_sep_len += 1;
                o1
            } else {
                c_in
            };
            let in_x9 = px - nx * 9.0;
            let in_y9 = py - ny * 9.0;
            let rg_in = work.sample_rg(in_x9, in_y9);
            in_rg_all_r[steps_len] = rg_in[0];
            in_rg_all_g[steps_len] = rg_in[1];
            let ix9 = (in_x9.round() as isize).clamp(0, work.w as isize - 1) as usize;
            let iy9 = (in_y9.round() as isize).clamp(0, work.h as isize - 1) as usize;
            let idx9 = iy9 * work.w + ix9;
            if work.ink_mask[idx9] == 0
                && (work.luma_closed[idx9] - work.luma_raw[idx9]).abs() <= 22.0
            {
                in_rg_r[in_rg_len] = rg_in[0];
                in_rg_g[in_rg_len] = rg_in[1];
                in_rg_len += 1;
            }
            let rg_out = if has_out {
                work.sample_rg(out_x, out_y)
            } else {
                rg_in
            };

            if has_out && !border.clusters.is_empty() {
                let mut d_bc = f32::INFINITY;
                for &bc in &border.clusters {
                    d_bc = d_bc.min(color_dist(c_out, bc));
                }
                let mut d_brg = f32::INFINITY;
                for &brg in &border.rg_clusters {
                    d_brg = d_brg.min(rg_dist(rg_out, brg));
                }
                bg_mismatches[bg_len] = d_bc.min(d_brg * 3.5);
                bg_len += 1;
            }

            let step = color_dist(c_in, c_out);
            let rg_s = rg_dist(rg_in, rg_out);
            steps[steps_len] = step;
            rg_steps[steps_len] = rg_s;
            steps_len += 1;

            if c_in[0] > c_out[0] + 2.5 {
                pos_pol += 1;
                if c_in[0] > c_out[0] + 14.0 {
                    strong_pos += 1;
                }
            } else if c_out[0] > c_in[0] + 2.5 {
                neg_pol += 1;
                if c_out[0] > c_in[0] + 14.0 {
                    strong_neg += 1;
                }
            }

            let l_on = work.sample_f32(&work.luma_raw, px + nx * best_d, py + ny * best_d);
            let l_near_in = work.sample_f32(&work.luma_raw, px - nx * 4.0, py - ny * 4.0);
            let l_near_out = work.sample_f32(&work.luma_raw, px + nx * 4.5, py + ny * 4.5);
            let is_printed = has_out
                && step < 8.5
                && (c_in[0] - c_out[0]).abs() < 6.5
                && l_on < l_near_in.min(l_near_out) - 22.0
                && (l_near_in - l_near_out).abs() < 14.0;
            if is_printed {
                printed_hits += 1;
            }

            // Thin asymmetric contact shadow (1.5..4 px immediately outside the paper edge):
            // inside is bright paper right up to the edge while outside dips subtly darker.
            let l_sh1 = work.sample_f32(&work.luma_raw, px + nx * 1.5, py + ny * 1.5);
            let l_sh2 = work.sample_f32(&work.luma_raw, px + nx * 2.8, py + ny * 2.8);
            let l_sh3 = work.sample_f32(&work.luma_raw, px + nx * 4.0, py + ny * 4.0);
            let l_out_dip = l_sh1.min(l_sh2).min(l_sh3);
            let is_contact_shadow = has_out
                && !is_printed
                && l_near_in > l_out_dip + 3.0
                && l_out_dip > 110.0
                && c_in[0] >= c_out[0] - 6.0;
            if is_contact_shadow {
                contact_hits += 1;
            }

            let dl_wide = (c_in[0] - c_out[0]).abs();
            let is_soft_shadow_cut = has_out
                && dl_wide > 22.0
                && rg_s < 4.5
                && best_raw < dl_wide * 0.22
                && best_clean < dl_wide * 0.24;
            if is_soft_shadow_cut {
                shadow_hits += 1;
            }

            let hit_raw = !is_printed && best_raw >= thresh_raw;
            let hit_clean = !is_printed && best_clean >= thresh_clean;
            if (hit_raw || hit_clean) && !is_soft_shadow_cut {
                sup_hits += 1;
                cur_gap = 0;
            } else {
                cur_gap += 1;
                max_gap = max_gap.max(cur_gap);
            }

            // Multi-depth outside content check (near 14..44 px + mid-far 54..92 px past any gray
            // shaded table row or banner) to prevent clipping text, stamps, signatures, or callouts.
            // Stop once the ray exits onto non-paper desk/tablecloth clusters so distant cloth weave
            // never masquerades as clipped document ink!
            let mut ink_hits_ray = 0usize;
            if !out_is_cloth {
                let mut desk_hits_ray = 0usize;
                for d_probe in [14.0f32, 22.0, 30.0, 40.0, 56.0, 74.0, 92.0] {
                    let ox = px + nx * d_probe;
                    let oy = py + ny * d_probe;
                    if ox < 4.0 || ox > wf - 5.0 || oy < 4.0 || oy > hf - 5.0 {
                        break;
                    }
                    let ix = ox.round() as usize;
                    let iy = oy.round() as usize;
                    let idx = iy * work.w + ix;
                    let c_cur = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
                    let rg_p = [work.rg_r[idx], work.rg_g[idx]];
                    // Never treat neutral white paper, gray shaded table rows, or shadowed same-chroma
                    // paper as desk background!
                    let is_neutral_paper_or_shade =
                        (c_cur[0] > 125.0 && rg_dist(rg_p, [85.0, 85.0]) < 8.5)
                            || rg_dist(rg_p, int_rg_med) < 6.5;
                    if !is_neutral_paper_or_shade
                        && !border.clusters.is_empty()
                        && color_dist(c_cur, int_c) > 28.0
                    {
                        let mut d_bc = f32::INFINITY;
                        for &bc in &border.clusters {
                            d_bc = d_bc.min(color_dist(c_cur, bc));
                        }
                        if d_bc < 22.0 {
                            desk_hits_ray += 1;
                            if desk_hits_ray >= 2 {
                                break;
                            }
                        }
                    }
                    if work.ink_mask[idx] != 0 {
                        let c_l = work.luma_closed[idx];
                        let same_paper = rg_dist(rg_p, int_rg_med) < 6.0 && c_l > 115.0;
                        // Also catch white printed page outside a dark header-only or tinted callout box.
                        let bright_paper = c_l > 175.0 && work.local_range[idx] < 28.0;
                        if same_paper || bright_paper {
                            ink_hits_ray += 1;
                            if ink_hits_ray >= 2 {
                                break;
                            }
                        }
                    }
                }
            }
            if px + nx * 24.0 >= 4.0
                && px + nx * 24.0 <= wf - 5.0
                && py + ny * 24.0 >= 4.0
                && py + ny * 24.0 <= hf - 5.0
            {
                clip_checked += 1;
                if ink_hits_ray >= 1 {
                    clip_ink_hits += 1;
                }
            }
        }

        let inf_f = in_frame.max(1) as f32;
        let contrast_step = nth_f32(&mut steps[..steps_len], 55, 100, 0.0);
        let rg_step = nth_f32(&mut rg_steps[..steps_len], 55, 100, 0.0);
        let bg_mismatch = nth_f32(&mut bg_mismatches[..bg_len], 40, 100, 0.0);

        let inner_edge_var = if in_rg_len >= 6 {
            let mut r_cp = in_rg_r;
            let mut g_cp = in_rg_g;
            let med = [
                nth_f32(&mut r_cp[..in_rg_len], 1, 2, 85.0),
                nth_f32(&mut g_cp[..in_rg_len], 1, 2, 85.0),
            ];
            let mut ds = [0.0f32; SAMPLES];
            for i in 0..in_rg_len {
                ds[i] = rg_dist([in_rg_r[i], in_rg_g[i]], med);
            }
            nth_f32(&mut ds[..in_rg_len], 68, 100, 0.0)
        } else if steps_len >= 6 {
            let mut r_cp = in_rg_all_r;
            let mut g_cp = in_rg_all_g;
            let med = [
                nth_f32(&mut r_cp[..steps_len], 1, 2, 85.0),
                nth_f32(&mut g_cp[..steps_len], 1, 2, 85.0),
            ];
            let mut ds = [0.0f32; SAMPLES];
            for i in 0..steps_len {
                ds[i] = rg_dist([in_rg_all_r[i], in_rg_all_g[i]], med);
            }
            nth_f32(&mut ds[..steps_len], 68, 100, 0.0)
        } else {
            0.0
        };

        // Only count alternating-polarity `plaid_flip` when the INSIDE of the edge also varies
        // (real checkered grid line), never when a uniform solid dark header banner borders a
        // checkered cloth whose outside alternates brighter/darker than the banner!
        let plaid_flip = if in_frame == 0 || (inner_checkered < 0.15 && inner_edge_var < 7.0) {
            0.0
        } else {
            (strong_pos.min(strong_neg) as f32) / inf_f
        };

        let luma_polarity = if pos_pol > neg_pol * 2 && pos_pol * 3 >= in_frame {
            1.0
        } else if neg_pol > pos_pol * 2 && neg_pol * 3 >= in_frame {
            -1.0
        } else {
            0.0
        };

        *slot = EdgeMetrics {
            in_frame_frac: in_frame as f32 / SAMPLES as f32,
            edge_support: if in_frame == 0 { 0.0 } else { sup_hits as f32 / inf_f },
            contrast_step,
            rg_step,
            printed_frac: if in_frame == 0 { 0.0 } else { printed_hits as f32 / inf_f },
            shadow_cut_frac: if in_frame == 0 { 0.0 } else { shadow_hits as f32 / inf_f },
            outside_text_clip: if clip_checked == 0 {
                0.0
            } else {
                clip_ink_hits as f32 / clip_checked as f32
            },
            bg_mismatch,
            internal_paper_cut,
            inner_edge_var,
            max_gap_frac: max_gap as f32 / SAMPLES as f32,
            plaid_flip,
            inner_checkered,
            luma_polarity,
            contact_shadow_frac: if in_frame == 0 {
                0.0
            } else {
                contact_hits as f32 / inf_f
            },
        };
    }

    // T-junction detection: if BOTH adjacent edges continue straight past an edge's corners
    // with genuine strong gradients (well above wood-grain / noise!), that edge is an internal cut.
    let mut edge_t_junction = [0.0f32; 4];
    let ext_thresh = (work.noise_floor * 2.3).max(8.0);
    let check_edge_extension = |a: [f32; 2], b: [f32; 2], ts: &[f32]| -> f32 {
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len = dx.hypot(dy).max(1.0);
        let enx = dy / len;
        let eny = -dx / len;
        let mut hits = 0usize;
        let mut checked = 0usize;
        for &t in ts {
            let ex = a[0] + dx * t;
            let ey = a[1] + dy * t;
            if ex < 3.0 || ex > wf - 4.0 || ey < 3.0 || ey > hf - 4.0 {
                continue;
            }
            checked += 1;
            let mut best_g = 0.0f32;
            for d_i in -2i32..=2 {
                let sx = (ex + enx * d_i as f32).round() as isize;
                let sy = (ey + eny * d_i as f32).round() as isize;
                if sx >= 1 && sx < work.w as isize - 1 && sy >= 1 && sy < work.h as isize - 1 {
                    let idx = sy as usize * work.w + sx as usize;
                    let g = (work.gx_raw[idx] * enx + work.gy_raw[idx] * eny)
                        .abs()
                        .max((work.gx_clean[idx] * enx + work.gy_clean[idx] * eny).abs());
                    best_g = best_g.max(g);
                }
            }
            if best_g >= ext_thresh {
                hits += 1;
            }
        }
        if checked == 0 {
            0.0
        } else {
            hits as f32 / checked as f32
        }
    };
    for e in 0..4 {
        let prev = (e + 3) % 4;
        let next = (e + 1) % 4;
        let p_prev0 = [quad[prev][0] * wf, quad[prev][1] * hf];
        let p_prev1 = [quad[e][0] * wf, quad[e][1] * hf];
        let p_next0 = [quad[next][0] * wf, quad[next][1] * hf];
        let p_next1 = [quad[(next + 1) % 4][0] * wf, quad[(next + 1) % 4][1] * hf];
        let c_left = check_edge_extension(p_prev0, p_prev1, &[1.04, 1.09, 1.15, 1.22, 1.30]);
        let c_right = check_edge_extension(p_next0, p_next1, &[-0.04, -0.09, -0.15, -0.22, -0.30]);
        edge_t_junction[e] = c_left.min(c_right);
    }
    let max_t_junction = edge_t_junction.into_iter().fold(0.0f32, f32::max);

    // Global inside-vs-outside color separation
    let global_sep = nth_f32(&mut out_sep_buf[..out_sep_len], 1, 2, 0.0);

    // Aggregate across in-frame edges
    let mut min_sup = 1.0f32;
    let mut sum_sup = 0.0f32;
    let mut sum_contrast = 0.0f32;
    let mut sum_printed = 0.0f32;
    let mut max_shadow_cut = 0.0f32;
    let mut max_out_clip = 0.0f32;
    let mut max_bg_mismatch = 0.0f32;
    let mut sum_bg_mismatch = 0.0f32;
    let mut internal_paper_cuts = 0usize;
    let mut max_inner_var = 0.0f32;
    let mut sum_inner_var = 0.0f32;
    let mut max_plaid = 0.0f32;
    let mut max_inner_checkered = 0.0f32;
    let mut sum_inner_checkered = 0.0f32;
    let mut max_gap_pen = 0.0f32;
    let mut max_contact = 0.0f32;
    let mut active_edges = 0usize;

    for (e, em) in edges.iter().enumerate() {
        if em.in_frame_frac < 0.12 {
            continue;
        }
        active_edges += 1;
        min_sup = min_sup.min(em.edge_support);
        sum_sup += em.edge_support;
        max_contact = max_contact.max(em.contact_shadow_frac);
        let c_score = (em.contrast_step / (em.contrast_step + 14.0))
            .max(em.rg_step / (em.rg_step + 6.0))
            .max(em.contact_shadow_frac * 0.78);
        sum_contrast += c_score;
        sum_printed += em.printed_frac;
        max_shadow_cut = max_shadow_cut.max(em.shadow_cut_frac);

        // Background mismatch strongly penalizes clipping off colored headers/banners,
        // while being relaxed on genuine contact-shadowed overlapping paper edges with no T-junction.
        let bg_pen = (em.bg_mismatch - 16.0).max(0.0);
        let mut bg_norm = bg_pen / (bg_pen + 26.0);
        if em.contact_shadow_frac >= 0.28 && edge_t_junction[e] < 0.35 && em.printed_frac < 0.12 {
            bg_norm *= 0.25;
        }
        max_bg_mismatch = max_bg_mismatch.max(bg_norm);
        sum_bg_mismatch += bg_norm;
        if em.internal_paper_cut {
            internal_paper_cuts += 1;
        }

        max_inner_var = max_inner_var.max(em.inner_edge_var);
        sum_inner_var += em.inner_edge_var;
        max_plaid = max_plaid.max(em.plaid_flip);
        max_inner_checkered = max_inner_checkered.max(em.inner_checkered);
        sum_inner_checkered += em.inner_checkered;
        max_gap_pen = max_gap_pen.max((em.max_gap_frac - 0.28).max(0.0));

        // Outside ink clip is strong evidence of inward clipping (priority #1: never clip content!).
        let clip_wt = if em.printed_frac > 0.12 || edge_t_junction[e] >= 0.30 || em.bg_mismatch > 22.0 {
            1.15
        } else if em.contact_shadow_frac >= 0.32 && em.contrast_step < 18.0 {
            0.25
        } else {
            0.85
        };
        max_out_clip = max_out_clip.max(em.outside_text_clip * clip_wt);
    }

    let (
        min_edge_support,
        mean_edge_support,
        mean_contrast,
        mean_printed_frac,
        mean_bg_mismatch,
        mean_inner_var,
    ) = if active_edges == 0 {
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    } else {
        let af = active_edges as f32;
        (
            min_sup,
            sum_sup / af,
            sum_contrast / af,
            sum_printed / af,
            sum_bg_mismatch / af,
            sum_inner_var / af,
        )
    };

    let (clamped, _) = clamp_quad_to_frame(quad);
    let area = quad_signed_area(&clamped).clamp(0.0, 1.0);

    let interior_score = 1.0 / (1.0 + (interior_dev_rg / 11.0).powi(2));
    let area_bonus = 0.22 * area.sqrt();

    let mut total = 0.95 * mean_edge_support
        + 0.72 * min_edge_support
        + 0.62 * mean_contrast
        + 0.32 * interior_score
        + area_bonus;

    if active_edges < 4 {
        total -= 0.18 * (4 - active_edges) as f32;
    }
    if clipped {
        total -= 0.10;
    }

    // Physics-based penalties for printed frames, shadow splits, plaid lines, and union over-enclosure:
    total -= 1.60 * mean_printed_frac;
    total -= 0.95 * max_shadow_cut;
    total -= 1.15 * max_out_clip;
    total -= 0.48 * max_bg_mismatch + 0.22 * mean_bg_mismatch;
    if internal_paper_cuts > 0 {
        total -= 0.55 * internal_paper_cuts as f32;
    }
    total -= 0.48 * max_t_junction;
    // Shadow-invariant inner-margin chromaticity variation (catches plaid grid & cluttered boxes!).
    let iv_pen = ((mean_inner_var - 6.5).max(0.0) / 14.0).min(0.85);
    let iv_max_pen = ((max_inner_var - 10.0).max(0.0) / 18.0).min(0.55);
    total -= 0.55 * iv_pen + 0.30 * iv_max_pen;
    // Alternating-polarity plaid edges & checkered inner-margin strips:
    total -= 1.10 * (max_plaid - 0.10).max(0.0);
    let mean_inner_checkered = if active_edges == 0 {
        0.0
    } else {
        sum_inner_checkered / active_edges as f32
    };
    total -= 1.35 * max_inner_checkered + 0.55 * mean_inner_checkered;
    // Long unsupported gaps along an edge:
    total -= 0.85 * max_gap_pen;
    // Empty-desk notch corners inside the quad (1 corner allowed for folded dog-ear; >=2 = union box!).
    if desk_corners >= 2 {
        total -= 0.85 * (desk_corners - 1) as f32;
    }

    if global_sep < 3.0 && max_contact < 0.18 {
        total -= 0.65;
    }

    QuadScore {
        quad: *quad,
        total,
        edges,
        min_edge_support,
        mean_edge_support,
        mean_printed_frac,
        max_shadow_cut,
        max_outside_clip: max_out_clip,
        max_inner_edge_var: max_inner_var,
        max_plaid_flip: max_plaid,
        max_inner_checkered,
        desk_corners,
        max_contact_shadow: max_contact,
        global_sep,
        interior_dev_rg,
        area,
        clipped,
    }
}

/// Checks whether a point is strictly inside a convex clockwise quad.
#[inline]
fn point_in_quad(quad: &PageQuad, x: f32, y: f32) -> bool {
    for i in 0..4 {
        let a = quad[i];
        let b = quad[(i + 1) % 4];
        let cross = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        if cross < 0.0 {
            return false;
        }
    }
    true
}

/// Checks whether a strip along image border `side` (0=Top, 1=Right, 2=Bottom, 3=Left) is a
/// full-span colored document band (consistent color across left/center/right segments, optional
/// contrasting white text strokes inside it).
fn border_is_full_span_band(work: &WorkImage, side: usize) -> bool {
    let w = work.w;
    let h = work.h;
    let mx = (w / 45).max(2).min(w / 10);
    let my = (h / 45).max(2).min(h / 10);
    let mut seg_meds = [[0.0f32; 3]; 3];
    for (seg, slot) in seg_meds.iter_mut().enumerate() {
        let mut ls = [0.0f32; 24];
        let mut o1s = [0.0f32; 24];
        let mut o2s = [0.0f32; 24];
        let mut cnt = 0usize;
        let t0 = 0.06 + 0.30 * seg as f32;
        let t1 = t0 + 0.26;
        for k in 0..20 {
            let t = t0 + (t1 - t0) * (k as f32 / 19.0);
            let (x, y) = match side {
                0 => ((t * w as f32) as usize, my),
                2 => ((t * w as f32) as usize, h.saturating_sub(1 + my)),
                3 => (mx, (t * h as f32) as usize),
                _ => (w.saturating_sub(1 + mx), (t * h as f32) as usize),
            };
            let idx = y.min(h - 1) * w + x.min(w - 1);
            // Use raw smoothed luma + closed chroma so white text on dark band does not skew band median.
            ls[cnt] = work.luma_raw[idx];
            o1s[cnt] = work.o1_closed[idx];
            o2s[cnt] = work.o2_closed[idx];
            cnt += 1;
        }
        *slot = [
            nth_f32(&mut ls[..cnt], 1, 2, 128.0),
            nth_f32(&mut o1s[..cnt], 1, 2, 0.0),
            nth_f32(&mut o2s[..cnt], 1, 2, 0.0),
        ];
    }
    color_dist(seg_meds[0], seg_meds[1]) < 24.0
        && color_dist(seg_meds[1], seg_meds[2]) < 24.0
        && color_dist(seg_meds[0], seg_meds[2]) < 28.0
}

/// Checks whether the entire image already looks like a flat full-frame document scan / screenshot,
/// including pages with dark header/footer bands touching opposite image borders.
/// Returns `(is_uniform_paper_frame, outside_has_printed_content, is_full_frame_banded_page)`.
fn full_frame_evidence(
    work: &WorkImage,
    border: &BorderModel,
    best_quad: &PageQuad,
) -> (bool, bool, bool) {
    let (center_c, _) = estimate_center_paper_color(work);

    // Pick the majority border paper color (the side agreeing with the most other sides,
    // so a dark header banner touching one border cannot hijack `frame_c`).
    let mut best_side = 0usize;
    let mut best_key = (0usize, 0usize, f32::INFINITY);
    for s in 0..4 {
        let mut peers = 0usize;
        for o in 0..4 {
            if color_dist(border.side_medians[s], border.side_medians[o]) < 14.0 {
                peers += 1;
            }
        }
        let matches_center = usize::from(color_dist(border.side_medians[s], center_c) < 18.0);
        let key = (peers, matches_center, -border.side_mads[s]);
        if key.0 > best_key.0
            || (key.0 == best_key.0
                && (key.1 > best_key.1 || (key.1 == best_key.1 && key.2 > best_key.2)))
        {
            best_key = key;
            best_side = s;
        }
    }
    let frame_c = border.side_medians[best_side];

    let mut side_matches_center = [false; 4];
    let mut center_agree = 0usize;
    let mut max_agree_diff = 0.0f32;
    for s in 0..4 {
        let d = color_dist(border.side_medians[s], center_c);
        if d < 14.0 && border.side_mads[s] < 13.0 {
            side_matches_center[s] = true;
            center_agree += 1;
            max_agree_diff = max_agree_diff.max(d);
        }
    }

    // Detect full-frame pages with full-bleed colored header/footer bands at Top & Bottom
    // (or Left & Right): the two opposite non-band borders match the white paper interior AND
    // `best_quad` hugs those exact two opposite image edges while slicing off the band(s).
    let (clamped_q, _) = clamp_quad_to_frame(best_quad);
    let min_x = clamped_q.iter().map(|p| p[0]).fold(1.0f32, f32::min);
    let max_x = clamped_q.iter().map(|p| p[0]).fold(0.0f32, f32::max);
    let min_y = clamped_q.iter().map(|p| p[1]).fold(1.0f32, f32::min);
    let max_y = clamped_q.iter().map(|p| p[1]).fold(0.0f32, f32::max);

    let lr_paper_tb_bands = side_matches_center[1]
        && side_matches_center[3]
        && center_c[0] > 140.0
        && min_x < 0.03
        && max_x > 0.97
        && (border_is_full_span_band(work, 0) || border_is_full_span_band(work, 2));
    let tb_paper_lr_bands = side_matches_center[0]
        && side_matches_center[2]
        && center_c[0] > 140.0
        && min_y < 0.03
        && max_y > 0.97
        && (border_is_full_span_band(work, 1) || border_is_full_span_band(work, 3));
    if lr_paper_tb_bands || tb_paper_lr_bands {
        return (true, true, true);
    }

    let is_uniform_paper_frame = center_agree >= 3 && frame_c[0] > 130.0 && max_agree_diff < 12.0;
    if !is_uniform_paper_frame {
        return (false, false, false);
    }

    // Check if the area OUTSIDE `best_quad` that matches `frame_c` contains printed text/table ink!
    let step = (work.w.min(work.h) / 180).max(2);
    let wf = work.w as f32;
    let hf = work.h as f32;
    let mut outside_paper_pts = 0usize;
    let mut outside_ink_pts = 0usize;
    let mut ink_quadrants = [0usize; 4];

    for y in (step..(work.h - step)).step_by(step) {
        let ny = y as f32 / hf;
        let row = y * work.w;
        for x in (step..(work.w - step)).step_by(step) {
            let nx = x as f32 / wf;
            if point_in_quad(best_quad, nx, ny) {
                continue;
            }
            let idx = row + x;
            let c = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
            if color_dist(c, frame_c) < 22.0 {
                outside_paper_pts += 1;
                if work.ink_mask[idx] != 0 {
                    outside_ink_pts += 1;
                    let qid = usize::from(nx >= 0.5) + 2 * usize::from(ny >= 0.5);
                    ink_quadrants[qid] += 1;
                }
            }
        }
    }

    let ink_density = if outside_paper_pts > 40 {
        outside_ink_pts as f32 / outside_paper_pts as f32
    } else {
        0.0
    };
    let active_ink_quads = ink_quadrants.iter().filter(|&&c| c >= 6).count();
    let has_outside_printed_page_content =
        outside_ink_pts >= 24 && ink_density >= 0.010 && active_ink_quads >= 2;

    (true, has_outside_printed_page_content, false)
}

/// Inspects the region outside each edge of `quad` for genuine printed page content (text, table
/// lines, red stamps, blue signatures on matching/bright paper, OR a non-desk colored header/footer
/// band with contrasting text). Returns per-edge `(clipped_frac, furthest_content_dist_px)`.
fn inspect_outside_content_per_edge(
    work: &WorkImage,
    border: &BorderModel,
    quad: &PageQuad,
) -> ([f32; 4], [f32; 4]) {
    let wf = work.w as f32;
    let hf = work.h as f32;
    let max_scan = (work.diag * 0.24).clamp(48.0, 180.0);

    // Compute interior paper color & chromaticity medoids
    let mut l_buf = [0.0f32; 25];
    let mut o1_buf = [0.0f32; 25];
    let mut o2_buf = [0.0f32; 25];
    let mut r_buf = [0.0f32; 25];
    let mut g_buf = [0.0f32; 25];
    let mut n_int = 0usize;
    for iy in 0..5 {
        let v = 0.15 + 0.70 * (iy as f32 / 4.0);
        for ix in 0..5 {
            let u = 0.15 + 0.70 * (ix as f32 / 4.0);
            let px = (1.0 - v) * ((1.0 - u) * quad[0][0] + u * quad[1][0])
                + v * ((1.0 - u) * quad[3][0] + u * quad[2][0]);
            let py = (1.0 - v) * ((1.0 - u) * quad[0][1] + u * quad[1][1])
                + v * ((1.0 - u) * quad[3][1] + u * quad[2][1]);
            if (0.01..=0.99).contains(&px) && (0.01..=0.99).contains(&py) {
                let c = work.sample_closed_color(px * wf, py * hf);
                let rg = work.sample_rg(px * wf, py * hf);
                l_buf[n_int] = c[0];
                o1_buf[n_int] = c[1];
                o2_buf[n_int] = c[2];
                r_buf[n_int] = rg[0];
                g_buf[n_int] = rg[1];
                n_int += 1;
            }
        }
    }
    let int_c = [
        nth_f32(&mut l_buf[..n_int], 1, 2, 128.0),
        nth_f32(&mut o1_buf[..n_int], 1, 2, 0.0),
        nth_f32(&mut o2_buf[..n_int], 1, 2, 0.0),
    ];
    let int_rg = [
        nth_f32(&mut r_buf[..n_int], 1, 2, 85.0),
        nth_f32(&mut g_buf[..n_int], 1, 2, 85.0),
    ];

    let mut clipped_frac = [0.0f32; 4];
    let mut furthest_d = [0.0f32; 4];

    const COLS: usize = 24;
    for e in 0..4 {
        let p0 = [quad[e][0] * wf, quad[e][1] * hf];
        let p1 = [quad[(e + 1) % 4][0] * wf, quad[(e + 1) % 4][1] * hf];
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let len = dx.hypot(dy).max(1.0);
        let nx = dy / len;
        let ny = -dx / len;

        // If the strip immediately outside this edge (`d = +10 px`) is already a checkered tablecloth
        // matching border clusters, it is background cloth rather than clipped page interior.
        // Do not sample deep (`+24 px`) here so thin clipped header/footer bands are never skipped!
        let (out_chk1, _, _) =
            measure_strip_checkered(work, border, p0, dx, dy, nx, ny, 10.0, int_c, int_rg);
        if out_chk1 >= 0.35
            || outside_strip_is_patterned_cloth(work, border, p0, dx, dy, nx, ny, int_c, int_rg)
        {
            continue;
        }

        let mut checked_cols = 0usize;
        let mut ink_cols = 0usize;
        let mut band_cols = 0usize;
        let mut band_bright_text_cols = 0usize;
        let mut max_ds = [0.0f32; COLS * 2];
        let mut max_ds_len = 0usize;

        for s in 0..COLS {
            let t = 0.08 + 0.84 * (s as f32 / (COLS - 1) as f32);
            let px = p0[0] + dx * t;
            let py = p0[1] + dy * t;
            if px + nx * 12.0 < 4.0
                || px + nx * 12.0 > wf - 5.0
                || py + ny * 12.0 < 4.0
                || py + ny * 12.0 > hf - 5.0
            {
                continue;
            }
            checked_cols += 1;

            // 1. Walk outward looking for printed ink strokes on paper (can bridge across a
            //    20-45 px gray-shaded table row or callout strip, while stopping once the ray
            //    clearly exits onto non-paper desk/tablecloth background!).
            let mut ray_ink_hits = 0usize;
            let mut ray_furthest = 0.0f32;
            let mut desk_hits = 0usize;
            let mut d = 10.0f32;
            while d <= max_scan {
                let ox = px + nx * d;
                let oy = py + ny * d;
                if ox < 4.0 || ox > wf - 5.0 || oy < 4.0 || oy > hf - 5.0 {
                    break;
                }
                let ix = ox.round() as usize;
                let iy = oy.round() as usize;
                let idx = iy * work.w + ix;
                let c_cur = [work.luma_closed[idx], work.o1_closed[idx], work.o2_closed[idx]];
                let rg_p = [work.rg_r[idx], work.rg_g[idx]];
                let is_neutral_paper_or_shade =
                    (c_cur[0] > 125.0 && rg_dist(rg_p, [85.0, 85.0]) < 8.5)
                        || rg_dist(rg_p, int_rg) < 6.5;
                if !is_neutral_paper_or_shade
                    && !border.clusters.is_empty()
                    && color_dist(c_cur, int_c) > 28.0
                {
                    let mut d_bc = f32::INFINITY;
                    for &bc in &border.clusters {
                        d_bc = d_bc.min(color_dist(c_cur, bc));
                    }
                    if d_bc < 22.0 {
                        desk_hits += 1;
                        if desk_hits >= 2 {
                            break;
                        }
                    }
                }
                if work.ink_mask[idx] != 0 {
                    let c_l = work.luma_closed[idx];
                    let same_paper = rg_dist(rg_p, int_rg) < 6.0 && c_l > 115.0;
                    let bright_paper = c_l > 175.0 && work.local_range[idx] < 26.0;
                    if same_paper || bright_paper {
                        ray_ink_hits += 1;
                        ray_furthest = d;
                    }
                }
                d += 4.0;
            }
            if ray_ink_hits >= 2 {
                ink_cols += 1;
                if max_ds_len < max_ds.len() {
                    max_ds[max_ds_len] = ray_furthest;
                    max_ds_len += 1;
                }
            }

            // 2. Check for a non-desk colored header/footer band right outside edge `e` containing
            //    contrasting bright text strokes (using raw luma so morphological closing of white
            //    text inside a thin 4-6% footer band cannot inflate the band's luma estimate!).
            let bx = px + nx * 10.0;
            let by = py + ny * 10.0;
            let bc = work.sample_closed_color(bx, by);
            let b_raw = work.sample_f32(&work.luma_raw, bx, by);
            let d_desk = border
                .clusters
                .iter()
                .map(|&c| color_dist([b_raw, bc[1], bc[2]], c))
                .fold(f32::INFINITY, f32::min);
            if d_desk > 24.0 {
                let mut l_min = f32::INFINITY;
                let mut l_max = f32::NEG_INFINITY;
                let mut band_end = 10.0f32;
                let mut band_px = 0usize;
                let mut bd = 5.0f32;
                while bd <= max_scan.min(110.0) {
                    let ox = px + nx * bd;
                    let oy = py + ny * bd;
                    if ox < 4.0 || ox > wf - 5.0 || oy < 4.0 || oy > hf - 5.0 {
                        break;
                    }
                    let c_cur = work.sample_closed_color(ox, oy);
                    let lr = work.sample_f32(&work.luma_raw, ox, oy);
                    let d_cur_desk = border
                        .clusters
                        .iter()
                        .map(|&c| color_dist([lr, c_cur[1], c_cur[2]], c))
                        .fold(f32::INFINITY, f32::min);
                    if d_cur_desk > 22.0 && color_dist([c_cur[1], c_cur[2], 0.0], [bc[1], bc[2], 0.0]) < 36.0
                    {
                        band_px += 1;
                        band_end = bd;
                        l_min = l_min.min(lr);
                        l_max = l_max.max(lr);
                    } else if bd > 12.0 {
                        break;
                    }
                    bd += 2.5;
                }
                if band_px >= 4 && l_min < 175.0 {
                    band_cols += 1;
                    if l_max - l_min > 48.0 {
                        band_bright_text_cols += 1;
                        if max_ds_len < max_ds.len() {
                            max_ds[max_ds_len] = band_end;
                            max_ds_len += 1;
                        }
                    }
                }
            }
        }

        if checked_cols >= 6 {
            let ink_f = ink_cols as f32 / checked_cols as f32;
            let band_f = if band_cols * 2 >= checked_cols {
                band_bright_text_cols as f32 / checked_cols as f32
            } else {
                0.0
            };
            clipped_frac[e] = ink_f.max(band_f);
            furthest_d[e] = nth_f32(&mut max_ds[..max_ds_len], 85, 100, 0.0);
        }
    }

    (clipped_frac, furthest_d)
}

/// Scans outward along edge `e`'s normal starting past `min_d_px` to locate a genuine outer paper
/// boundary beyond clipped printed content.
fn find_outer_edge_past_content(
    work: &WorkImage,
    quad: &PageQuad,
    edge_idx: usize,
    min_d_px: f32,
) -> Option<Line2D> {
    let wf = work.w as f32;
    let hf = work.h as f32;
    let p0 = [quad[edge_idx][0] * wf, quad[edge_idx][1] * hf];
    let p1 = [quad[(edge_idx + 1) % 4][0] * wf, quad[(edge_idx + 1) % 4][1] * hf];
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy).max(1.0);
    let nx = dy / len;
    let ny = -dx / len;

    let max_d = (work.diag * 0.35).clamp(min_d_px + 20.0, 260.0);
    let thresh = (work.noise_floor * 1.2).max(2.2);
    let mut best_d = None;
    let mut best_sc = 0.42f32;

    let mut d = (min_d_px + 3.0).max(8.0);
    while d <= max_d {
        let mut hits = 0usize;
        let mut chk = 0usize;
        let mut step_sum = 0.0f32;
        let mut printed_cnt = 0usize;
        for s in 0..24 {
            let t = 0.08 + 0.84 * (s as f32 / 23.0);
            let px = p0[0] + dx * t + nx * d;
            let py = p0[1] + dy * t + ny * d;
            if px < 3.0 || px > wf - 4.0 || py < 3.0 || py > hf - 4.0 {
                continue;
            }
            chk += 1;
            let mut g_best = 0.0f32;
            for off in -1i32..=1 {
                let sx = (px + nx * off as f32).round() as isize;
                let sy = (py + ny * off as f32).round() as isize;
                if sx >= 1 && sx < work.w as isize - 1 && sy >= 1 && sy < work.h as isize - 1 {
                    let idx = sy as usize * work.w + sx as usize;
                    g_best = g_best
                        .max((work.gx_raw[idx] * nx + work.gy_raw[idx] * ny).abs())
                        .max((work.gx_clean[idx] * nx + work.gy_clean[idx] * ny).abs());
                }
            }
            let c_in = work.sample_closed_color(px - nx * 7.0, py - ny * 7.0);
            let c_out = work.sample_closed_color(px + nx * 7.0, py + ny * 7.0);
            let st = color_dist(c_in, c_out);
            let l_mid = work.sample_f32(&work.luma_raw, px, py);
            let is_pr = st < 8.0 && l_mid < c_in[0].min(c_out[0]) - 24.0;
            if is_pr {
                printed_cnt += 1;
            }
            if g_best >= thresh && !is_pr {
                hits += 1;
            }
            step_sum += st / (st + 14.0);
        }
        if chk >= 8 {
            let sup = hits as f32 / chk as f32;
            let st_m = step_sum / chk as f32;
            let pr_f = printed_cnt as f32 / chk as f32;
            let sc = sup + 0.65 * st_m - 1.2 * pr_f;
            if sup >= 0.45 && sc > best_sc {
                best_sc = sc;
                best_d = Some(d);
            }
        }
        d += 2.0;
    }

    let d_win = best_d?;
    let q0 = [p0[0] + nx * d_win, p0[1] + ny * d_win];
    let q1 = [p1[0] + nx * d_win, p1[1] + ny * d_win];
    Line2D::from_points(q0, q1, best_sc)
}

/// Scans inward from a checkered-margin edge `edge_idx` (which expanded 1..2 cells onto a
/// checkered/gingham tablecloth) to locate the crisp boundary where the checkered cloth stops and
/// uniform paper begins.
fn find_inner_paper_edge_past_checkered(
    work: &WorkImage,
    border: &BorderModel,
    quad: &PageQuad,
    edge_idx: usize,
) -> Option<Line2D> {
    let wf = work.w as f32;
    let hf = work.h as f32;
    let p0 = [quad[edge_idx][0] * wf, quad[edge_idx][1] * hf];
    let p1 = [quad[(edge_idx + 1) % 4][0] * wf, quad[(edge_idx + 1) % 4][1] * hf];
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy).max(1.0);
    let nx = dy / len;
    let ny = -dx / len;

    let (int_c, int_rg) = estimate_center_paper_color(work);
    let max_d = (work.diag * 0.24).clamp(40.0, 180.0);
    let thresh = (work.noise_floor * 1.15).max(2.2);

    let mut d = 6.0f32;
    while d <= max_d {
        // Check that the strip just inside `d` is clean uniform paper (not checkered cloth).
        let (chk_in1, _, _) =
            measure_strip_checkered(work, border, p0, dx, dy, nx, ny, -(d + 7.0), int_c, int_rg);
        let (chk_in2, _, _) =
            measure_strip_checkered(work, border, p0, dx, dy, nx, ny, -(d + 16.0), int_c, int_rg);
        if chk_in1 < 0.14 && chk_in2 < 0.14 {
            // Verify high paper agreement right inside `d` AND gradient support along `d`.
            let mut paper_ok = 0usize;
            let mut grad_hits = 0usize;
            let mut chk = 0usize;
            for s in 0..24 {
                let t = 0.10 + 0.80 * (s as f32 / 23.0);
                let ex = p0[0] + dx * t - nx * d;
                let ey = p0[1] + dy * t - ny * d;
                if ex < 4.0 || ex > wf - 5.0 || ey < 4.0 || ey > hf - 5.0 {
                    continue;
                }
                chk += 1;
                let c_in = work.sample_closed_color(ex - nx * 8.0, ey - ny * 8.0);
                if color_dist(c_in, int_c) < 26.0 {
                    paper_ok += 1;
                }
                let mut bg = 0.0f32;
                for off in -2i32..=2 {
                    let sx = (ex + nx * off as f32).round() as isize;
                    let sy = (ey + ny * off as f32).round() as isize;
                    if sx >= 1 && sx < work.w as isize - 1 && sy >= 1 && sy < work.h as isize - 1 {
                        let idx = sy as usize * work.w + sx as usize;
                        bg = bg
                            .max((work.gx_raw[idx] * nx + work.gy_raw[idx] * ny).abs())
                            .max((work.gx_clean[idx] * nx + work.gy_clean[idx] * ny).abs());
                    }
                }
                if bg >= thresh {
                    grad_hits += 1;
                }
            }
            if chk >= 8
                && paper_ok as f32 / chk as f32 >= 0.62
                && grad_hits as f32 / chk as f32 >= 0.35
            {
                let q0 = [p0[0] - nx * d, p0[1] - ny * d];
                let q1 = [p1[0] - nx * d, p1[1] - ny * d];
                return Line2D::from_points(q0, q1, grad_hits as f32 / chk as f32);
            }
        }
        d += 3.0;
    }
    None
}

// ──────────────────────── Stage 3: High-Resolution Sub-Pixel Line Refinement ────────────────────────

#[inline]
fn sample_src_box_color(img: &RgbImage, cx: f32, cy: f32, rad: i32) -> [f32; 3] {
    let w = img.width() as i32;
    let h = img.height() as i32;
    let ix = (cx.round() as i32).clamp(0, w - 1);
    let iy = (cy.round() as i32).clamp(0, h - 1);
    let x0 = (ix - rad).max(0);
    let x1 = (ix + rad).min(w - 1);
    let y0 = (iy - rad).max(0);
    let y1 = (iy + rad).min(h - 1);
    let raw = img.as_raw();
    let ws = img.width() as usize;
    let (mut sr, mut sg, mut sb, mut cnt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for y in y0..=y1 {
        let row = y as usize * ws * 3;
        for x in x0..=x1 {
            let p = row + x as usize * 3;
            sr += raw[p] as f32;
            sg += raw[p + 1] as f32;
            sb += raw[p + 2] as f32;
            cnt += 1.0;
        }
    }
    let inv = 1.0 / cnt.max(1.0);
    let r = sr * inv;
    let g = sg * inv;
    let b = sb * inv;
    [0.299 * r + 0.587 * g + 0.114 * b, r - g, 0.5 * (r + g) - b]
}

struct RefinedEdgeInfo {
    line: Line2D,
    inlier_frac: f32,
    t_min_inlier: f32,
    t_max_inlier: f32,
}

fn refine_single_edge(
    img: &RgbImage,
    p0: [f32; 2],
    p1: [f32; 2],
    band_px: f32,
    luma_polarity: f32,
    noise_floor: f32,
) -> Option<RefinedEdgeInfo> {
    let wf = img.width() as f32;
    let hf = img.height() as f32;
    let diag = wf.hypot(hf);
    let dx = p1[0] - p0[0];
    let dy = p1[1] - p0[1];
    let len = dx.hypot(dy);
    if len < diag * 0.08 {
        return None;
    }
    let ux = dx / len;
    let uy = dy / len;
    // Outward normal for CW quad in y-down coords
    let nx = uy;
    let ny = -ux;

    // Scale-adaptive sampling step & box radius (~1600px effective resolution, immune to 12MP noise).
    let step_px = (diag / 1600.0).max(1.0);
    let box_rad = ((diag / 2400.0).floor() as i32).clamp(0, 2);
    let half_steps = (band_px / step_px).ceil().clamp(4.0, 28.0) as i32;
    let prof_len = (2 * half_steps + 5) as usize; // extra +/-2 padding for derivative
    let pad = half_steps + 2;

    const M: usize = 64;
    let mut obs: Vec<(f32, f32, f32)> = Vec::with_capacity(M); // (t, d_px, weight)
    let mut prof = vec![[0.0f32; 3]; prof_len];
    let mut resp = vec![0.0f32; (2 * half_steps + 1) as usize];

    for i in 0..M {
        let t = 0.06 + 0.88 * (i as f32 / (M - 1) as f32);
        let cx = p0[0] + dx * t;
        let cy = p0[1] + dy * t;
        if cx < band_px + 2.0 || cx > wf - band_px - 3.0 || cy < band_px + 2.0 || cy > hf - band_px - 3.0
        {
            // Still allow if inside frame with reduced check
            if cx < 4.0 || cx > wf - 5.0 || cy < 4.0 || cy > hf - 5.0 {
                continue;
            }
        }

        for k in -pad..=pad {
            let off = k as f32 * step_px;
            let sx = cx + nx * off;
            let sy = cy + ny * off;
            prof[(k + pad) as usize] = sample_src_box_color(img, sx, sy, box_rad);
        }

        let mut best_k = 0isize;
        let mut best_r = 0.0f32;
        for k in -half_steps..=half_steps {
            let idx = (k + pad) as usize;
            let c_in1 = prof[idx - 1];
            let c_in2 = prof[idx - 2];
            let c_out1 = prof[idx + 1];
            let c_out2 = prof[idx + 2];
            let c_in = [
                0.5 * (c_in1[0] + c_in2[0]),
                0.5 * (c_in1[1] + c_in2[1]),
                0.5 * (c_in1[2] + c_in2[2]),
            ];
            let c_out = [
                0.5 * (c_out1[0] + c_out2[0]),
                0.5 * (c_out1[1] + c_out2[1]),
                0.5 * (c_out1[2] + c_out2[2]),
            ];
            let c_mid = prof[idx];

            // Skip symmetric thin printed text/table strokes (both dark ink on light paper and
            // bright text on dark header banners!).
            let sym_dark = color_dist(c_in, c_out) < 8.5
                && c_mid[0] < c_in[0].min(c_out[0]) - 22.0
                && (c_in[0] - c_out[0]).abs() < 10.0;
            let sym_bright = color_dist(c_in, c_out) < 12.0
                && c_mid[0] > c_in[0].max(c_out[0]) + 22.0
                && (c_in[0] - c_out[0]).abs() < 12.0;
            if sym_dark || sym_bright {
                resp[(k + half_steps) as usize] = 0.0;
                continue;
            }

            let mut g = color_dist(c_in, c_out);
            // Soft preference for edges matching the expected luminance polarity.
            let dl = c_in[0] - c_out[0];
            if (luma_polarity > 0.5 && dl > 2.0) || (luma_polarity < -0.5 && dl < -2.0) {
                g *= 1.25;
            }
            // Slight outward bias (priority #1: never clip inward onto interior graphics) and proximity weight.
            let dist_frac = (k.abs() as f32) / (half_steps as f32 + 1.0);
            let prox = 1.0 - 0.22 * dist_frac * dist_frac;
            let outward_bias = if k >= 0 { 1.04 } else { 0.98 };
            let r = g * prox * outward_bias;
            resp[(k + half_steps) as usize] = r;
            if r > best_r {
                best_r = r;
                best_k = k as isize;
            }
        }

        if best_r < (noise_floor * 1.4).max(4.0) {
            continue;
        }
        // Parabolic sub-pixel interpolation around peak.
        let pk_idx = (best_k + half_steps as isize) as usize;
        let sub = if pk_idx > 0 && pk_idx + 1 < resp.len() {
            let y_m = resp[pk_idx - 1];
            let y_0 = resp[pk_idx];
            let y_p = resp[pk_idx + 1];
            let denom = y_m - 2.0 * y_0 + y_p;
            if denom.abs() > 1e-4 {
                (0.5 * (y_m - y_p) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            }
        } else {
            0.0
        };
        let d_px = (best_k as f32 + sub) * step_px;
        let wt = best_r / (best_r + 18.0);
        obs.push((t, d_px, wt));
    }

    if obs.len() < 12 {
        return None;
    }

    // Deterministic RANSAC on pairs (i, j) separated by >= 1/5 of samples.
    let tol = (band_px * 0.28).max(step_px * 1.8);
    let mut best_score = -1.0f32;
    let mut best_ab = (0.0f32, 0.0f32);
    let stride = (obs.len() / 16).max(1);
    let min_sep = (obs.len() / 5).max(3);

    for i in (0..obs.len()).step_by(stride) {
        for j in ((i + min_sep)..obs.len()).step_by(stride) {
            let (t1, d1, _) = obs[i];
            let (t2, d2, _) = obs[j];
            if (t2 - t1).abs() < 0.12 {
                continue;
            }
            let b = (d2 - d1) / (t2 - t1);
            // Reject wild angle jumps from the initial line.
            if (b / len).abs() > 0.16 {
                continue;
            }
            let a = d1 - b * t1;
            let mut sc = 0.0f32;
            for &(t, d, wt) in &obs {
                let r = (d - (a + b * t)).abs();
                if r < tol {
                    let u = r / tol;
                    let k = 1.0 - u * u;
                    sc += wt * k * k;
                }
            }
            if sc > best_score {
                best_score = sc;
                best_ab = (a, b);
            }
        }
    }

    // Refine (a, b) with 3 iterations of Tukey-weighted least squares on inliers.
    let (mut a, mut b) = best_ab;
    for _ in 0..3 {
        let mut s0 = 0.0f64;
        let mut st = 0.0f64;
        let mut stt = 0.0f64;
        let mut sd = 0.0f64;
        let mut std_v = 0.0f64;
        for &(t, d, wt) in &obs {
            let r = (d - (a + b * t)).abs();
            if r < tol * 1.4 {
                let u = r / (tol * 1.4);
                let w_eff = (wt * (1.0 - u * u).powi(2)) as f64;
                let tf = t as f64;
                let df = d as f64;
                s0 += w_eff;
                st += w_eff * tf;
                stt += w_eff * tf * tf;
                sd += w_eff * df;
                std_v += w_eff * tf * df;
            }
        }
        let det = s0 * stt - st * st;
        if det.abs() < 1e-9 {
            break;
        }
        let new_a = ((stt * sd - st * std_v) / det) as f32;
        let new_b = ((s0 * std_v - st * sd) / det) as f32;
        if new_a.is_finite() && new_b.is_finite() && (new_b / len).abs() <= 0.18 {
            a = new_a;
            b = new_b;
        }
    }

    // Measure final inlier fraction and endpoint coverage for confidence calibration.
    let mut inliers = 0usize;
    let mut t_min = 1.0f32;
    let mut t_max = 0.0f32;
    for &(t, d, _) in &obs {
        if (d - (a + b * t)).abs() <= tol * 1.25 {
            inliers += 1;
            t_min = t_min.min(t);
            t_max = t_max.max(t);
        }
    }
    let inlier_frac = inliers as f32 / M as f32;

    let q0 = [p0[0] + nx * a, p0[1] + ny * a];
    let q1 = [p1[0] + nx * (a + b), p1[1] + ny * (a + b)];
    let line = Line2D::from_points(q0, q1, inlier_frac)?;
    Some(RefinedEdgeInfo {
        line,
        inlier_frac,
        t_min_inlier: t_min,
        t_max_inlier: t_max,
    })
}

fn refine_quad_high_res(
    img: &RgbImage,
    work: &WorkImage,
    border: &BorderModel,
    cand: &QuadScore,
) -> (QuadScore, f32, f32) {
    let wf = img.width() as f32;
    let hf = img.height() as f32;
    let diag = wf.hypot(hf);

    let mut cur_quad = cand.quad;
    let mut min_inlier = 0.0f32;
    let mut max_corner_gap = 1.0f32;

    for &band_frac in &[0.022f32, 0.0085f32] {
        let band_px = (diag * band_frac).max(4.0);
        let mut lines: [Option<Line2D>; 4] = [None; 4];
        let mut edge_inliers = [0.0f32; 4];
        let mut edge_gap = [0.0f32; 4];

        for e in 0..4 {
            let p0 = [cur_quad[e][0] * wf, cur_quad[e][1] * hf];
            let p1 = [cur_quad[(e + 1) % 4][0] * wf, cur_quad[(e + 1) % 4][1] * hf];
            let fallback = Line2D::from_points(p0, p1, 0.0);
            if cand.edges[e].in_frame_frac < 0.35 {
                lines[e] = fallback;
                edge_inliers[e] = 0.0;
                edge_gap[e] = 0.5;
                continue;
            }
            if let Some(ref_info) = refine_single_edge(
                img,
                p0,
                p1,
                band_px,
                cand.edges[e].luma_polarity,
                work.noise_floor,
            ) {
                if ref_info.inlier_frac >= 0.25 {
                    lines[e] = Some(ref_info.line);
                    edge_inliers[e] = ref_info.inlier_frac;
                    edge_gap[e] = ref_info.t_min_inlier.max(1.0 - ref_info.t_max_inlier);
                } else {
                    lines[e] = fallback;
                    edge_inliers[e] = ref_info.inlier_frac;
                    edge_gap[e] = 0.5;
                }
            } else {
                lines[e] = fallback;
                edge_inliers[e] = 0.0;
                edge_gap[e] = 0.5;
            }
        }

        if let (Some(l0), Some(l1), Some(l2), Some(l3)) = (lines[0], lines[1], lines[2], lines[3]) {
            let ls = [l0, l1, l2, l3];
            let mut next_pts = [[0.0f32; 2]; 4];
            let mut ok = true;
            for i in 0..4 {
                if let Some(pt) = ls[(i + 3) % 4].intersect(&ls[i]) {
                    next_pts[i] = [pt[0] / wf, pt[1] / hf];
                } else {
                    ok = false;
                    break;
                }
            }
            if ok {
                let next_q = order_quad_canonical(next_pts);
                // Guard against large erratic jumps during refinement.
                let mut max_shift = 0.0f32;
                for i in 0..4 {
                    max_shift = max_shift
                        .max((next_q[i][0] - cur_quad[i][0]).hypot(next_q[i][1] - cur_quad[i][1]));
                }
                if is_geometrically_plausible_unclamped(&next_q, wf, hf, 0.78) && max_shift < 0.06 {
                    cur_quad = next_q;
                    min_inlier = edge_inliers.into_iter().fold(1.0f32, f32::min);
                    max_corner_gap = edge_gap.into_iter().fold(0.0f32, f32::max);
                }
            }
        }
    }

    let rescored = evaluate_quad(work, border, &cur_quad);
    let no_printed_snap = rescored.mean_printed_frac <= cand.mean_printed_frac + 0.10
        && rescored
            .edges
            .iter()
            .enumerate()
            .all(|(e, em)| em.printed_frac <= cand.edges[e].printed_frac + 0.22);
    if rescored.total >= cand.total - 0.12
        && rescored.max_inner_checkered <= cand.max_inner_checkered + 0.15
        && no_printed_snap
    {
        (rescored, min_inlier, max_corner_gap)
    } else {
        (cand.clone(), min_inlier * 0.5, max_corner_gap)
    }
}

// ──────────────────────── Public Entry Point: detect_page_quad ────────────────────────

/// Detects the four corners of a document page in an upright RGB photo.
pub fn detect_page_quad(img: &RgbImage) -> QuadDetection {
    let w = img.width();
    let h = img.height();
    if w < 16 || h < 16 {
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: false,
        };
    }
    let aspect = (w.max(h) as f32) / (w.min(h) as f32);
    if aspect > 20.0 {
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: false,
        };
    }

    // Solid / near-solid color guard.
    let work = WorkImage::from_rgb(img, 720);
    let mut l_min = f32::INFINITY;
    let mut l_max = f32::NEG_INFINITY;
    for &v in work.luma_raw.iter().step_by(7) {
        l_min = l_min.min(v);
        l_max = l_max.max(v);
    }
    if l_max - l_min < 3.0 {
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: false,
        };
    }

    let border = build_border_model(&work);
    let border_is_patterned = border.is_patterned;

    // Stage 1: Generate diverse candidate quads and lines from both region & edge families.
    let mut cand_quads: Vec<PageQuad> = Vec::with_capacity(512);
    let mut line_pool: Vec<Line2D> = Vec::with_capacity(128);

    // Family A: Multi-mask region proposals (also contributes clean hull lines to line_pool).
    generate_region_proposals(&work, &border, border_is_patterned, &mut cand_quads, &mut line_pool);

    // Family B: Gradient-directed Hough + edge chains on both clean & raw gradients (parallel).
    let (nms_clean, nms_raw) = rayon::join(
        || {
            gradient_nms(
                &work.gx_clean,
                &work.gy_clean,
                &work.mag_clean,
                work.w,
                work.h,
                (work.noise_floor * 1.05).max(2.0),
            )
        },
        || {
            gradient_nms(
                &work.gx_raw,
                &work.gy_raw,
                &work.mag_raw,
                work.w,
                work.h,
                (work.noise_floor * 1.15).max(2.0),
            )
        },
    );

    // Normalize line strength per cue family so strong plaid/desk lines never crowd out faint
    // white-on-white or overlapping-sheet contact-shadow lines!
    let normalize_strength = |mut ls: Vec<Line2D>, weight: f32| -> Vec<Line2D> {
        let max_s = ls.iter().map(|l| l.strength).fold(1.0f32, f32::max);
        for l in &mut ls {
            l.strength = (l.strength / max_s) * weight;
        }
        ls
    };

    // Only run the specialized continuous-side paper Hough when the image border is patterned or
    // multi-colored (checkered cloth, cluttered desk), so uniform wood/dark/white desks and
    // full-frame scans keep maximum speed and never pick up internal table/border lines.
    let ((hough_clean, hough_raw), hough_paper) = rayon::join(
        || {
            rayon::join(
                || gradient_hough_lines(&work, &work.gx_clean, &work.gy_clean, &nms_clean, false, 28),
                || gradient_hough_lines(&work, &work.gx_raw, &work.gy_raw, &nms_raw, true, 28),
            )
        },
        || {
            if border_is_patterned {
                paper_boundary_hough_lines(&work, &work.gx_clean, &work.gy_clean, &nms_clean, 22)
            } else {
                Vec::new()
            }
        },
    );
    // Directly assemble candidate quads from paper-interior-supported lines FIRST on patterned
    // backgrounds so blurry half-res mask quads cannot shadow crisp full-res Hough quads during
    // deduplication, without polluting `balanced_lines` on low-contrast desks.
    let mut paper_quads: Vec<PageQuad> = Vec::new();
    if hough_paper.len() >= 4 {
        assemble_quads_from_lines(&work, &hough_paper, &mut paper_quads);
    }
    if !paper_quads.is_empty() {
        paper_quads.append(&mut cand_quads);
        cand_quads = paper_quads;
    }
    let (chain_clean, chain_raw) = rayon::join(
        || extract_edge_chain_lines(&work.gx_clean, &work.gy_clean, &nms_clean, work.w, work.h, 16),
        || extract_edge_chain_lines(&work.gx_raw, &work.gy_raw, &nms_raw, work.w, work.h, 14),
    );

    let mut balanced_lines = normalize_strength(line_pool, 1.05);
    if !hough_paper.is_empty() {
        balanced_lines.extend(normalize_strength(hough_paper, 1.06));
    }
    balanced_lines.extend(normalize_strength(hough_clean, 1.0));
    balanced_lines.extend(normalize_strength(hough_raw, 1.0));
    balanced_lines.extend(normalize_strength(chain_clean, 0.92));
    balanced_lines.extend(normalize_strength(chain_raw, 0.92));

    let diverse_lines = deduplicate_lines(balanced_lines, work.w, work.h, 34);
    assemble_quads_from_lines(&work, &diverse_lines, &mut cand_quads);

    let dedup_tol = if border_is_patterned { 0.011 } else { 0.015 };
    let unique_quads = deduplicate_quads(cand_quads, dedup_tol);
    if unique_quads.is_empty() {
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: false,
        };
    }

    // Stage 2: Score all candidates in parallel.
    let mut scored: Vec<QuadScore> = unique_quads
        .par_iter()
        .map(|q| evaluate_quad(&work, &border, q))
        .collect();
    scored.sort_by(|a, b| b.total.total_cmp(&a.total));

    // Pick top 4 *distinct* candidates for high-resolution edge refinement.
    let mut top_distinct: Vec<QuadScore> = Vec::with_capacity(5);
    for s in &scored {
        let too_close = top_distinct.iter().any(|t| {
            let mut md = 0.0f32;
            for i in 0..4 {
                md = md.max((s.quad[i][0] - t.quad[i][0]).hypot(s.quad[i][1] - t.quad[i][1]));
            }
            md < 0.03
        });
        if !too_close {
            top_distinct.push(s.clone());
            if top_distinct.len() >= 5 {
                break;
            }
        }
    }

    // Stage 3: High-resolution RANSAC + IRLS edge refinement on top candidates.
    let mut refined_list: Vec<(QuadScore, f32, f32)> = top_distinct
        .iter()
        .take(4)
        .map(|c| refine_quad_high_res(img, &work, &border, c))
        .collect();
    refined_list.sort_by(|a, b| b.0.total.total_cmp(&a.0.total));

    let (mut best, mut min_inlier, mut max_corner_gap) = refined_list[0].clone();

    // Stage 4C: Checkered-margin trimmer (fixes quads pushed 1..2 cells outward onto a checkered
    // or gingham tablecloth while strictly preserving all page content).
    if best.max_inner_checkered >= 0.22 {
        let mut trimmed = false;
        // 1. Prefer an already-scored clean candidate with no checkered margin and no content clip.
        for cand in scored.iter().take(48) {
            if cand.max_inner_checkered >= 0.15 || cand.mean_edge_support < 0.45 {
                continue;
            }
            let (cf_c, _) = inspect_outside_content_per_edge(&work, &border, &cand.quad);
            if cf_c.into_iter().fold(0.0f32, f32::max) < 0.16 {
                let (ref_c, r_in, r_gap) = refine_quad_high_res(img, &work, &border, cand);
                if ref_c.max_inner_checkered < 0.18 && ref_c.total >= best.total - 0.15 {
                    best = ref_c;
                    min_inlier = r_in;
                    max_corner_gap = r_gap;
                    trimmed = true;
                    break;
                }
            }
        }
        // 2. Otherwise scan inward along each checkered edge to locate the true paper edge.
        if !trimmed {
            let wf_w = work.w as f32;
            let hf_w = work.h as f32;
            let mut edge_lines: [Option<Line2D>; 4] = [None; 4];
            let mut any_moved = false;
            for e in 0..4 {
                let p0 = [best.quad[e][0] * wf_w, best.quad[e][1] * hf_w];
                let p1 = [best.quad[(e + 1) % 4][0] * wf_w, best.quad[(e + 1) % 4][1] * hf_w];
                if best.edges[e].inner_checkered >= 0.22 {
                    if let Some(inner) =
                        find_inner_paper_edge_past_checkered(&work, &border, &best.quad, e)
                    {
                        edge_lines[e] = Some(inner);
                        any_moved = true;
                        continue;
                    }
                }
                edge_lines[e] = Line2D::from_points(p0, p1, 1.0);
            }
            if any_moved {
                if let (Some(l0), Some(l1), Some(l2), Some(l3)) =
                    (edge_lines[0], edge_lines[1], edge_lines[2], edge_lines[3])
                {
                    let ls = [l0, l1, l2, l3];
                    let mut pts = [[0.0f32; 2]; 4];
                    let mut ok = true;
                    for i in 0..4 {
                        if let Some(pt) = ls[(i + 3) % 4].intersect(&ls[i]) {
                            pts[i] = [pt[0] / wf_w, pt[1] / hf_w];
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        let trim_q = order_quad_canonical(pts);
                        if is_geometrically_plausible_unclamped(&trim_q, wf_w, hf_w, 0.78) {
                            let trim_sc = evaluate_quad(&work, &border, &trim_q);
                            let (cf_t, _) =
                                inspect_outside_content_per_edge(&work, &border, &trim_q);
                            if cf_t.into_iter().fold(0.0f32, f32::max) < 0.16 {
                                let (ref_t, r_in, r_gap) =
                                    refine_quad_high_res(img, &work, &border, &trim_sc);
                                if ref_t.max_inner_checkered + 0.10 < best.max_inner_checkered
                                    && ref_t.total >= best.total - 0.10
                                {
                                    best = ref_t;
                                    min_inlier = r_in;
                                    max_corner_gap = r_gap;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Stage 4: Full-frame flat-page guard vs detected sheet arbitration.
    // Crucially allows genuine faint white-on-white desk sheets (which have clean non-printed edges
    // and no printed text on the outside desk) while never clipping flat full-frame scans (including
    // pages with full-bleed dark header and footer bands!).
    let (_, _, is_full_frame_banded) = full_frame_evidence(&work, &border, &best.quad);
    if is_full_frame_banded {
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: true,
        };
    }

    // Stage 4B: Universal post-check against inward content clipping (Priority #1!).
    // If printed text, table rows, stamps, signatures, or a colored header/footer band sit right
    // outside any edge of `best`, try an enclosing candidate or scan outward to the real paper edge;
    // if no clean outer paper edge exists, fall back safely to FULL_FRAME_QUAD (`confident = false`).
    let mut expanded_for_content = false;
    let (clip_fracs, furthest_ds) = inspect_outside_content_per_edge(&work, &border, &best.quad);
    let max_clip_frac = clip_fracs.into_iter().fold(0.0f32, f32::max);
    if max_clip_frac >= 0.18 {
        let mut resolved = false;
        let wf_w = work.w as f32;
        let hf_w = work.h as f32;

        // 1. Check if a larger already-scored candidate encloses `best` without clipping content.
        for cand in scored.iter().take(40) {
            if cand.area <= best.area * 1.03 || cand.mean_edge_support < 0.42 {
                continue;
            }
            let encloses = best
                .quad
                .iter()
                .all(|&p| point_in_quad(&cand.quad, p[0], p[1]));
            if !encloses {
                continue;
            }
            let (cf2, _) = inspect_outside_content_per_edge(&work, &border, &cand.quad);
            if cf2.into_iter().fold(0.0f32, f32::max) < 0.14 {
                let (ref_c, r_in, r_gap) = refine_quad_high_res(img, &work, &border, cand);
                let (cf3, _) = inspect_outside_content_per_edge(&work, &border, &ref_c.quad);
                if cf3.into_iter().fold(0.0f32, f32::max) < 0.14 {
                    best = ref_c;
                    min_inlier = r_in;
                    max_corner_gap = r_gap;
                    expanded_for_content = true;
                    resolved = true;
                    break;
                }
            }
        }

        // 2. Otherwise, scan directly outward past the clipped content on each clipped edge.
        if !resolved {
            let mut edge_lines: [Option<Line2D>; 4] = [None; 4];
            let mut any_moved = false;
            for e in 0..4 {
                let p0 = [best.quad[e][0] * wf_w, best.quad[e][1] * hf_w];
                let p1 = [best.quad[(e + 1) % 4][0] * wf_w, best.quad[(e + 1) % 4][1] * hf_w];
                if clip_fracs[e] >= 0.18 {
                    if let Some(outer) =
                        find_outer_edge_past_content(&work, &best.quad, e, furthest_ds[e])
                    {
                        edge_lines[e] = Some(outer);
                        any_moved = true;
                        continue;
                    }
                }
                edge_lines[e] = Line2D::from_points(p0, p1, 1.0);
            }
            if any_moved {
                if let (Some(l0), Some(l1), Some(l2), Some(l3)) =
                    (edge_lines[0], edge_lines[1], edge_lines[2], edge_lines[3])
                {
                    let ls = [l0, l1, l2, l3];
                    let mut pts = [[0.0f32; 2]; 4];
                    let mut ok = true;
                    for i in 0..4 {
                        if let Some(pt) = ls[(i + 3) % 4].intersect(&ls[i]) {
                            pts[i] = [pt[0] / wf_w, pt[1] / hf_w];
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        let exp_q = order_quad_canonical(pts);
                        if is_geometrically_plausible_unclamped(&exp_q, wf_w, hf_w, 0.78) {
                            let exp_sc = evaluate_quad(&work, &border, &exp_q);
                            let (ref_e, r_in, r_gap) =
                                refine_quad_high_res(img, &work, &border, &exp_sc);
                            let (cf_e, _) =
                                inspect_outside_content_per_edge(&work, &border, &ref_e.quad);
                            if cf_e.into_iter().fold(0.0f32, f32::max) < 0.16 {
                                best = ref_e;
                                min_inlier = r_in;
                                max_corner_gap = r_gap;
                                expanded_for_content = true;
                                resolved = true;
                            }
                        }
                    }
                }
            }
        }

        // 3. Could not locate a clean outer boundary beyond clipped content -> return FULL_FRAME_QUAD!
        if !resolved {
            return QuadDetection {
                quad: FULL_FRAME_QUAD,
                confident: false,
            };
        }
    }

    // Find best *distinct* alternative (> 3% corner difference) to gauge scene ambiguity.
    let runner_up_score = refined_list
        .iter()
        .map(|(s, _, _)| s)
        .chain(top_distinct.iter())
        .filter(|other| {
            let mut md = 0.0f32;
            for i in 0..4 {
                md = md.max((best.quad[i][0] - other.quad[i][0]).hypot(best.quad[i][1] - other.quad[i][1]));
            }
            md > 0.032
        })
        .map(|s| s.total)
        .fold(f32::NEG_INFINITY, f32::max);

    let (is_uniform_frame, outside_has_printed_content, _) =
        full_frame_evidence(&work, &border, &best.quad);
    let best_looks_like_printed_box =
        best.mean_printed_frac > 0.22 || (best.global_sep < 6.5 && best.mean_printed_frac > 0.10);
    let best_lacks_real_paper_boundary =
        best.global_sep < 3.0 && best.max_contact_shadow < 0.18 && best.min_edge_support < 0.65;
    let best_too_weak = best.total < 1.05
        || best.mean_edge_support < 0.42
        || (best.min_edge_support < 0.22 && !best.clipped);

    if (is_uniform_frame
        && (outside_has_printed_content
            || best_looks_like_printed_box
            || best_lacks_real_paper_boundary))
        || best_too_weak
    {
        let full_confident = is_uniform_frame
            && best.global_sep < 6.5
            && (outside_has_printed_content || best_looks_like_printed_box);
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: full_confident,
        };
    }

    // Clamp off-frame corners safely to [0, 1].
    let (final_quad, was_clipped) = clamp_quad_to_frame(&best.quad);
    if !is_valid_quad(&final_quad) {
        return QuadDetection {
            quad: FULL_FRAME_QUAD,
            confident: false,
        };
    }

    // Stage 5: Strictly calibrated confidence decision (false-confident error > 3% must stay <= 1%).
    let score_margin = best.total - runner_up_score;
    let confident = !was_clipped
        && !best.clipped
        && !expanded_for_content
        && best.desk_corners == 0
        && best.max_inner_edge_var < 9.5
        && best.max_plaid_flip < 0.12
        && best.max_inner_checkered < 0.15
        && best.total >= 1.68
        && best.min_edge_support >= 0.60
        && best.mean_edge_support >= 0.74
        && best.mean_printed_frac < 0.08
        && best.edges.iter().all(|e| e.printed_frac < 0.22)
        && best.max_shadow_cut < 0.20
        && best.max_outside_clip < 0.18
        && best.global_sep >= 8.0
        && best.interior_dev_rg < 9.0
        && best.area >= 0.10
        && min_inlier >= 0.50
        && max_corner_gap <= 0.25
        && score_margin >= 0.16;

    QuadDetection {
        quad: final_quad,
        confident,
    }
}

// ──────────────────────── Perspective Rectification (Task 2) ────────────────────────

/// ISO 216 A4 dimensions in PDF points (210 mm x 297 mm, 1 in = 25.4 mm = 72 pt).
const A4_SHORT_PT: f32 = 595.2756;
const A4_LONG_PT: f32 = 841.8898;
const MIN_RECTIFY_DPI: f32 = 150.0;
const MAX_RECTIFY_DPI: f32 = 300.0;

#[inline]
fn det3(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    a[0] * (b[1] * c[2] - b[2] * c[1])
        - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

#[derive(Clone, Copy, Debug)]
struct AspectEstimate {
    /// Point estimate of `width / height` assuming the optical center is at the image center.
    aspect: f32,
    /// Plausible `[min, max]` interval of `long / short` across realistic optical-center shifts
    /// (from pre-cropped photos) and camera focal lengths consistent with 3D rectangle orthogonality.
    long_short_min: f32,
    long_short_max: f32,
}

/// Estimates the true 3D width/height aspect ratio of a perspective-projected rectangle using
/// orthogonal vanishing-point geometry (Zhang & He 2007), together with its uncertainty interval
/// over plausible optical-center shifts (`+/-7.5%` per axis) and smartphone focal lengths.
fn estimate_perspective_aspect_ratio_with_bounds(
    px: &[[f64; 2]; 4],
    src_w: f64,
    src_h: f64,
) -> AspectEstimate {
    let top_len = (px[1][0] - px[0][0]).hypot(px[1][1] - px[0][1]);
    let bot_len = (px[2][0] - px[3][0]).hypot(px[2][1] - px[3][1]);
    let left_len = (px[3][0] - px[0][0]).hypot(px[3][1] - px[0][1]);
    let right_len = (px[2][0] - px[1][0]).hypot(px[2][1] - px[1][1]);
    let euclid_aspect = ((top_len + bot_len) / (left_len + right_len).max(1e-6)).clamp(0.08, 12.5);
    let euclid_f32 = euclid_aspect as f32;
    let euclid_ls = euclid_f32.max(1.0 / euclid_f32);
    let fallback = AspectEstimate {
        aspect: euclid_f32,
        long_short_min: euclid_ls,
        long_short_max: euclid_ls,
    };

    let cx0 = 0.5 * src_w;
    let cy0 = 0.5 * src_h;
    // Order: m1 = TL, m2 = TR, m3 = BL, m4 = BR in principal-point-centered coordinates.
    let m1 = [px[0][0] - cx0, px[0][1] - cy0, 1.0];
    let m2 = [px[1][0] - cx0, px[1][1] - cy0, 1.0];
    let m3 = [px[3][0] - cx0, px[3][1] - cy0, 1.0];
    let m4 = [px[2][0] - cx0, px[2][1] - cy0, 1.0];

    let d2_den = det3(m2, m3, m4);
    let d3_den = det3(m3, m2, m4);
    if d2_den.abs() < 1e-6 || d3_den.abs() < 1e-6 {
        return fallback;
    }
    let k2 = det3(m1, m3, m4) / d2_den;
    let k3 = det3(m1, m2, m4) / d3_den;
    if !k2.is_finite() || !k3.is_finite() || k2 <= 1e-4 || k3 <= 1e-4 {
        return fallback;
    }

    // 3D rectangle edge vectors up to common scale (f / Z_tl):
    // E_w = (ax, ay, az * f), E_h = (bx, by, bz * f).
    // Note `k2`, `k3`, `az`, and `bz` are projectively invariant to the principal point `(cx, cy)`.
    let az = k2 - 1.0;
    let bz = k3 - 1.0;
    let ax_base = k2 * px[1][0] - px[0][0];
    let ay_base = k2 * px[1][1] - px[0][1];
    let bx_base = k3 * px[3][0] - px[0][0];
    let by_base = k3 * px[3][1] - px[0][1];

    let ax0 = ax_base - az * cx0;
    let ay0 = ay_base - az * cy0;
    let bx0 = bx_base - bz * cx0;
    let by0 = by_base - bz * cy0;

    let max_dim = src_w.max(src_h).max(1.0);
    // Typical smartphone main camera (~28-30mm equivalent) used when vanishing points degenerate.
    let f_default_sq = (0.96 * max_dim).powi(2);
    let f_min_sq = (0.38 * max_dim).powi(2);
    let f_max_sq = (4.0 * max_dim).powi(2);

    // Conditioning depends on the denominator `|az * bz|` (product of depth changes along both
    // rectangle axes), not on each axis separately: even when one axis has small tilt (e.g. roll
    // partially cancelling pitch/yaw), a large tilt on the other axis keeps `|az * bz|` well-conditioned.
    let denom = az * bz;
    let denom_abs = denom.abs();
    let f_sq = if denom_abs >= 4e-4 {
        let raw_f_sq = -(ax0 * bx0 + ay0 * by0) / denom;
        if raw_f_sq.is_finite() && raw_f_sq >= f_min_sq && raw_f_sq <= f_max_sq {
            let alpha = ((denom_abs - 4e-4) / 1.6e-3).clamp(0.0, 1.0);
            alpha * raw_f_sq + (1.0 - alpha) * f_default_sq
        } else {
            f_default_sq
        }
    } else {
        f_default_sq
    };

    let w_sq0 = ax0 * ax0 + ay0 * ay0 + az * az * f_sq;
    let h_sq0 = bx0 * bx0 + by0 * by0 + bz * bz * f_sq;
    if !w_sq0.is_finite() || !h_sq0.is_finite() || w_sq0 <= 1e-9 || h_sq0 <= 1e-9 {
        return fallback;
    }
    let ratio0 = (w_sq0 / h_sq0).sqrt();
    if !ratio0.is_finite() {
        return fallback;
    }
    let centered_aspect = ratio0.clamp(0.08, 12.5) as f32;
    let centered_ls = centered_aspect.max(1.0 / centered_aspect);

    // Compute uncertainty interval over plausible principal-point shifts (`+/-7.2%` per axis,
    // covering pre-cropped photos) and smartphone camera focal lengths (`0.58..2.2 * max_dim`).
    // Under weak perspective (`|az|, |bz|` small), this interval stays tightly concentrated around
    // `centered_ls`, preserving US Letter, ID cards, and long receipts untouched.
    let mut ls_min = centered_ls;
    let mut ls_max = centered_ls;
    let f_plaus_lo_sq = (0.58 * max_dim).powi(2);
    let f_plaus_hi_sq = (2.2 * max_dim).powi(2);

    let mut record = |w_sq: f64, h_sq: f64| {
        if w_sq.is_finite() && h_sq.is_finite() && w_sq > 1e-9 && h_sq > 1e-9 {
            let r = (w_sq / h_sq).sqrt();
            if r.is_finite() {
                let r32 = r.clamp(0.08, 12.5) as f32;
                let ls = r32.max(1.0 / r32);
                ls_min = ls_min.min(ls);
                ls_max = ls_max.max(ls);
            }
        }
    };

    const SHIFTS: [f64; 7] = [-0.072, -0.048, -0.024, 0.0, 0.024, 0.048, 0.072];
    const DEG_FMULTS: [f64; 6] = [0.65, 0.78, 0.92, 1.08, 1.26, 1.45];

    for &dy in &SHIFTS {
        let cy = (0.5 + dy) * src_h;
        let ay = ay_base - az * cy;
        let by = by_base - bz * cy;
        for &dx in &SHIFTS {
            let cx = (0.5 + dx) * src_w;
            let ax = ax_base - az * cx;
            let bx = bx_base - bz * cx;
            let dot = ax * bx + ay * by;

            if denom_abs >= 1.5e-4 {
                let raw_f_sq = -dot / denom;
                if raw_f_sq.is_finite()
                    && raw_f_sq >= f_plaus_lo_sq
                    && raw_f_sq <= f_plaus_hi_sq
                {
                    let w_sq = ax * ax + ay * ay + az * az * raw_f_sq;
                    let h_sq = bx * bx + by * by + bz * bz * raw_f_sq;
                    record(w_sq, h_sq);
                }
            }

            if denom_abs < 4e-3 {
                for &fm in &DEG_FMULTS {
                    let f_s = (fm * max_dim).powi(2);
                    let w_sq = ax * ax + ay * ay + az * az * f_s;
                    let h_sq = bx * bx + by * by + bz * bz * f_s;
                    if w_sq > 1e-9 && h_sq > 1e-9 {
                        let cos_ang = (dot + denom * f_s).abs() / (w_sq * h_sq).sqrt();
                        if cos_ang <= 0.022 {
                            record(w_sq, h_sq);
                        }
                    }
                }
            }
        }
    }

    AspectEstimate {
        aspect: centered_aspect,
        long_short_min: ls_min,
        long_short_max: ls_max,
    }
}

/// Computes target PDF page dimensions `(width_pt, height_pt)` fitting inside A4 portrait/landscape.
/// Aspects within 6% of sqrt(2), or whose perspective uncertainty interval covers sqrt(2), snap
/// to exact ISO A4.
fn target_page_size_pt(est: AspectEstimate, allow_a4_snap: bool) -> (f32, f32) {
    let aspect = est.aspect;
    let long_short = aspect.max(1.0 / aspect);
    let sqrt2 = std::f32::consts::SQRT_2;
    let within_direct = (long_short - sqrt2).abs() / sqrt2 <= 0.06;
    let within_uncertainty = sqrt2 >= est.long_short_min * 0.992
        && sqrt2 <= est.long_short_max * 1.008
        && (long_short - sqrt2).abs() / sqrt2 <= 0.30;
    if allow_a4_snap && (within_direct || within_uncertainty) {
        return if aspect <= 1.0 {
            (A4_SHORT_PT, A4_LONG_PT)
        } else {
            (A4_LONG_PT, A4_SHORT_PT)
        };
    }
    let (box_w, box_h) = if aspect <= 1.0 {
        (A4_SHORT_PT, A4_LONG_PT)
    } else {
        (A4_LONG_PT, A4_SHORT_PT)
    };
    if aspect > box_w / box_h {
        (box_w, box_w / aspect)
    } else {
        (box_h * aspect, box_h)
    }
}

/// Solves a 3x3 homography mapping 4 source points to 4 destination points in `f64`.
fn solve_homography(src: [[f64; 2]; 4], dst: [[f64; 2]; 4]) -> Option<[f64; 9]> {
    let mut a = [[0.0f64; 9]; 8];
    for i in 0..4 {
        let (x, y) = (src[i][0], src[i][1]);
        let (u, v) = (dst[i][0], dst[i][1]);
        a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
        a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
    }
    for col in 0..8 {
        let mut pivot = col;
        for r in (col + 1)..8 {
            if a[r][col].abs() > a[pivot][col].abs() {
                pivot = r;
            }
        }
        if a[pivot][col].abs() < 1e-12 {
            return None;
        }
        a.swap(col, pivot);
        let div = a[col][col];
        for cell in &mut a[col][col..9] {
            *cell /= div;
        }
        for r in 0..8 {
            if r != col {
                let f = a[r][col];
                for c in col..9 {
                    a[r][c] -= f * a[col][c];
                }
            }
        }
    }
    let h = [
        a[0][8], a[1][8], a[2][8], a[3][8], a[4][8], a[5][8], a[6][8], a[7][8], 1.0,
    ];
    if h.iter().all(|v| v.is_finite()) {
        Some(h)
    } else {
        None
    }
}

#[inline]
fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t + t2 - 0.5 * t3,
        1.0 - 2.5 * t2 + 1.5 * t3,
        0.5 * t + 2.0 * t2 - 1.5 * t3,
        -0.5 * t2 + 0.5 * t3,
    ]
}

#[inline]
fn sample_catmull_rom(raw: &[u8], src_w: usize, src_h: usize, fx: f32, fy: f32) -> [u8; 3] {
    let ix = fx.floor() as isize;
    let iy = fy.floor() as isize;
    let tx = fx - ix as f32;
    let ty = fy - iy as f32;
    let wx = catmull_rom_weights(tx);
    let wy = catmull_rom_weights(ty);

    let mut r = 0.0f32;
    let mut g = 0.0f32;
    let mut b = 0.0f32;

    if ix >= 1 && ix + 2 < src_w as isize && iy >= 1 && iy + 2 < src_h as isize {
        // Fast branchless interior path (no per-tap coordinate clamping).
        let x0 = (ix - 1) as usize;
        let y0 = (iy - 1) as usize;
        let stride = src_w * 3;
        for (ky, &w_y) in wy.iter().enumerate() {
            let base = (y0 + ky) * stride + x0 * 3;
            let p0 = raw[base] as f32 * wx[0]
                + raw[base + 3] as f32 * wx[1]
                + raw[base + 6] as f32 * wx[2]
                + raw[base + 9] as f32 * wx[3];
            let p1 = raw[base + 1] as f32 * wx[0]
                + raw[base + 4] as f32 * wx[1]
                + raw[base + 7] as f32 * wx[2]
                + raw[base + 10] as f32 * wx[3];
            let p2 = raw[base + 2] as f32 * wx[0]
                + raw[base + 5] as f32 * wx[1]
                + raw[base + 8] as f32 * wx[2]
                + raw[base + 11] as f32 * wx[3];
            r += p0 * w_y;
            g += p1 * w_y;
            b += p2 * w_y;
        }
    } else {
        let max_x = src_w as isize - 1;
        let max_y = src_h as isize - 1;
        let stride = src_w * 3;
        for (ky, &w_y) in wy.iter().enumerate() {
            let sy = (iy - 1 + ky as isize).clamp(0, max_y) as usize;
            let row = sy * stride;
            let mut rr = 0.0f32;
            let mut gg = 0.0f32;
            let mut bb = 0.0f32;
            for (kx, &w_x) in wx.iter().enumerate() {
                let sx = (ix - 1 + kx as isize).clamp(0, max_x) as usize;
                let off = row + sx * 3;
                rr += raw[off] as f32 * w_x;
                gg += raw[off + 1] as f32 * w_x;
                bb += raw[off + 2] as f32 * w_x;
            }
            r += rr * w_y;
            g += gg * w_y;
            b += bb * w_y;
        }
    }

    [
        r.clamp(0.0, 255.0).round() as u8,
        g.clamp(0.0, 255.0).round() as u8,
        b.clamp(0.0, 255.0).round() as u8,
    ]
}

/// Adaptive inverse-Jacobian area-averaging sampler for minified regions (e.g. 48 MP photos):
/// integrates exact pixel-overlap weights across the destination pixel's tilted source footprint
/// in a single pass straight from the original image, preventing aliasing and dropped thin strokes.
#[inline]
#[allow(clippy::too_many_arguments)]
fn sample_area_jacobian(
    raw: &[u8],
    src_w: usize,
    src_h: usize,
    sx: f32,
    sy: f32,
    j00: f32,
    j01: f32,
    j10: f32,
    j11: f32,
    su: f32,
    sv: f32,
) -> [u8; 3] {
    let det = j00 * j11 - j01 * j10;
    if det.abs() < 1e-8 {
        return sample_catmull_rom(raw, src_w, src_h, sx - 0.5, sy - 0.5);
    }
    let inv_det = 1.0 / det;
    let i00 = j11 * inv_det;
    let i01 = -j01 * inv_det;
    let i10 = -j10 * inv_det;
    let i11 = j00 * inv_det;

    let step_u = 1.0 / su;
    let step_v = 1.0 / sv;
    let half_u = if su >= 1.0 { 0.5 + 0.5 * step_u } else { step_u };
    let half_v = if sv >= 1.0 { 0.5 + 0.5 * step_v } else { step_v };

    let rx = half_u * j00.abs() + half_v * j01.abs();
    let ry = half_u * j10.abs() + half_v * j11.abs();

    let max_x = src_w as isize - 1;
    let max_y = src_h as isize - 1;
    let x0 = ((sx - rx - 0.5).floor() as isize).clamp(0, max_x);
    let x1 = ((sx + rx - 0.5).ceil() as isize).clamp(0, max_x);
    let y0 = ((sy - ry - 0.5).floor() as isize).clamp(0, max_y);
    let y1 = ((sy + ry - 0.5).ceil() as isize).clamp(0, max_y);

    // Guard against pathological extreme downscales (> 16x per axis) by striding uniformly.
    let stride_x = ((x1 - x0 + 1) / 16).max(1);
    let stride_y = ((y1 - y0 + 1) / 16).max(1);

    let row_stride = src_w * 3;
    let mut sr = 0.0f32;
    let mut sg = 0.0f32;
    let mut sb = 0.0f32;
    let mut sw = 0.0f32;

    let mut iy = y0;
    while iy <= y1 {
        let dy = (iy as f32 + 0.5) - sy;
        let row = iy as usize * row_stride;
        let mut ix = x0;
        while ix <= x1 {
            let dx = (ix as f32 + 0.5) - sx;
            let du = (i00 * dx + i01 * dy).abs();
            let dv = (i10 * dx + i11 * dy).abs();
            let wu = if su >= 1.0 {
                ((half_u - du) * su).clamp(0.0, 1.0)
            } else {
                (1.0 - du * su).clamp(0.0, 1.0)
            };
            let wv = if sv >= 1.0 {
                ((half_v - dv) * sv).clamp(0.0, 1.0)
            } else {
                (1.0 - dv * sv).clamp(0.0, 1.0)
            };
            let wt = wu * wv;
            if wt > 0.0 {
                let off = row + ix as usize * 3;
                sr += raw[off] as f32 * wt;
                sg += raw[off + 1] as f32 * wt;
                sb += raw[off + 2] as f32 * wt;
                sw += wt;
            }
            ix += stride_x;
        }
        iy += stride_y;
    }

    if sw <= 1e-6 {
        return sample_catmull_rom(raw, src_w, src_h, sx - 0.5, sy - 0.5);
    }
    let inv_w = 1.0 / sw;
    [
        (sr * inv_w).clamp(0.0, 255.0).round() as u8,
        (sg * inv_w).clamp(0.0, 255.0).round() as u8,
        (sb * inv_w).clamp(0.0, 255.0).round() as u8,
    ]
}

/// Perspective-rectifies the document inside `quad` into a flat upright RGB page image.
pub fn rectify_page(img: &RgbImage, quad: &PageQuad) -> PdfResult<RectifiedPage> {
    let src_w = img.width();
    let src_h = img.height();
    if src_w == 0 || src_h == 0 {
        return Err(PdfError::Other("Cannot rectify an empty image".into()));
    }
    if !is_valid_quad(quad) {
        return Err(PdfError::Other(
            "Invalid page quad (must be convex, clockwise TL->TR->BR->BL, in 0..=1)".into(),
        ));
    }

    // Fast path: full-frame quad returns original image verbatim when natural DPI is already in
    // [150, 300] and within MAX_DECOMPRESS_BYTES, avoiding any unnecessary resampling blur.
    let is_full_frame = quad
        .iter()
        .zip(FULL_FRAME_QUAD.iter())
        .all(|(a, b)| (a[0] - b[0]).abs() <= 1e-4 && (a[1] - b[1]).abs() <= 1e-4);

    let src_wf = src_w as f64;
    let src_hf = src_h as f64;
    let src_px = [
        [quad[0][0] as f64 * src_wf, quad[0][1] as f64 * src_hf],
        [quad[1][0] as f64 * src_wf, quad[1][1] as f64 * src_hf],
        [quad[2][0] as f64 * src_wf, quad[2][1] as f64 * src_hf],
        [quad[3][0] as f64 * src_wf, quad[3][1] as f64 * src_hf],
    ];

    let top_len = (src_px[1][0] - src_px[0][0]).hypot(src_px[1][1] - src_px[0][1]);
    let bot_len = (src_px[2][0] - src_px[3][0]).hypot(src_px[2][1] - src_px[3][1]);
    let left_len = (src_px[3][0] - src_px[0][0]).hypot(src_px[3][1] - src_px[0][1]);
    let right_len = (src_px[2][0] - src_px[1][0]).hypot(src_px[2][1] - src_px[1][1]);
    if top_len < 2.0 || bot_len < 2.0 || left_len < 2.0 || right_len < 2.0 {
        return Err(PdfError::Other(
            "Page quad is too small in pixel coordinates".into(),
        ));
    }

    if is_full_frame {
        let exact_aspect = (src_wf / src_hf) as f32;
        let exact_ls = exact_aspect.max(1.0 / exact_aspect);
        let exact_est = AspectEstimate {
            aspect: exact_aspect,
            long_short_min: exact_ls,
            long_short_max: exact_ls,
        };
        let (fit_w, _fit_h) = target_page_size_pt(exact_est, false);
        let nat_dpi = src_w as f32 * 72.0 / fit_w;
        let raw_bytes = (src_w as u64)
            .saturating_mul(src_h as u64)
            .saturating_mul(3);
        if (MIN_RECTIFY_DPI - 0.5..=MAX_RECTIFY_DPI + 0.5).contains(&nat_dpi)
            && raw_bytes <= MAX_DECOMPRESS_BYTES as u64
        {
            let dpi = nat_dpi.clamp(MIN_RECTIFY_DPI, MAX_RECTIFY_DPI);
            let width_pt = src_w as f32 * 72.0 / dpi;
            let height_pt = src_h as f32 * 72.0 / dpi;
            return Ok(RectifiedPage {
                image: img.clone(),
                dpi,
                width_pt,
                height_pt,
            });
        }
    }

    let aspect_est = if is_full_frame {
        let exact_aspect = (src_wf / src_hf) as f32;
        let exact_ls = exact_aspect.max(1.0 / exact_aspect);
        AspectEstimate {
            aspect: exact_aspect,
            long_short_min: exact_ls,
            long_short_max: exact_ls,
        }
    } else {
        estimate_perspective_aspect_ratio_with_bounds(&src_px, src_wf, src_hf)
    };
    let (width_pt, height_pt) = target_page_size_pt(aspect_est, true);

    // Estimate true un-foreshortened source pixel density along the page axes.
    let avg_w_px = 0.5 * (top_len + bot_len) as f32;
    let avg_h_px = 0.5 * (left_len + right_len) as f32;
    let src_dpi = (avg_w_px * 72.0 / width_pt).max(avg_h_px * 72.0 / height_pt);
    let mut dpi = src_dpi.clamp(MIN_RECTIFY_DPI, MAX_RECTIFY_DPI);

    let mut out_w = (width_pt * dpi / 72.0).round().max(1.0) as u32;
    let mut out_h = (height_pt * dpi / 72.0).round().max(1.0) as u32;

    // Enforce MAX_DECOMPRESS_BYTES memory limit while keeping dpi / width_pt / height_pt consistent.
    while (out_w as u64)
        .saturating_mul(out_h as u64)
        .saturating_mul(3)
        > MAX_DECOMPRESS_BYTES as u64
    {
        let cur = (out_w as f64) * (out_h as f64) * 3.0;
        let scale = ((MAX_DECOMPRESS_BYTES as f64 / cur).sqrt() * 0.99) as f32;
        dpi = (dpi * scale).max(1.0);
        out_w = (width_pt * dpi / 72.0).round().max(1.0) as u32;
        out_h = (height_pt * dpi / 72.0).round().max(1.0) as u32;
        if out_w <= 1 && out_h <= 1 {
            break;
        }
    }

    let dst_rect = [
        [0.0, 0.0],
        [out_w as f64, 0.0],
        [out_w as f64, out_h as f64],
        [0.0, out_h as f64],
    ];
    let h = solve_homography(dst_rect, src_px)
        .ok_or_else(|| PdfError::Other("Singular perspective transform for quad".into()))?;

    let h00 = h[0];
    let h01 = h[1];
    let h02 = h[2];
    let h10 = h[3];
    let h11 = h[4];
    let h12 = h[5];
    let h20 = h[6];
    let h21 = h[7];
    let h22 = h[8];

    let raw = img.as_raw();
    let sw = src_w as usize;
    let sh = src_h as usize;
    let ow = out_w as usize;
    let oh = out_h as usize;

    let mut out_buf = vec![0u8; ow * oh * 3];
    out_buf
        .par_chunks_mut(ow * 3)
        .enumerate()
        .for_each(|(v, row)| {
            let vy = v as f64 + 0.5;
            let x_row = h01 * vy + h02;
            let y_row = h11 * vy + h12;
            let w_row = h21 * vy + h22;

            for u in 0..ow {
                let ux = u as f64 + 0.5;
                let w_val = h20 * ux + w_row;
                let inv_w = 1.0 / w_val;
                let sx = (h00 * ux + x_row) * inv_w;
                let sy = (h10 * ux + y_row) * inv_w;

                // Local 2x2 Jacobian d(sx, sy)/d(u, v) for adaptive anti-aliasing.
                let j00 = ((h00 - h20 * sx) * inv_w) as f32;
                let j10 = ((h10 - h20 * sy) * inv_w) as f32;
                let j01 = ((h01 - h21 * sx) * inv_w) as f32;
                let j11 = ((h11 - h21 * sy) * inv_w) as f32;

                let su_sq = j00 * j00 + j10 * j10;
                let sv_sq = j01 * j01 + j11 * j11;

                let rgb = if su_sq <= 1.5625 && sv_sq <= 1.5625 {
                    sample_catmull_rom(raw, sw, sh, sx as f32 - 0.5, sy as f32 - 0.5)
                } else {
                    sample_area_jacobian(
                        raw,
                        sw,
                        sh,
                        sx as f32,
                        sy as f32,
                        j00,
                        j01,
                        j10,
                        j11,
                        su_sq.sqrt().max(1e-4),
                        sv_sq.sqrt().max(1e-4),
                    )
                };
                let off = u * 3;
                row[off] = rgb[0];
                row[off + 1] = rgb[1];
                row[off + 2] = rgb[2];
            }
        });

    let image = RgbImage::from_raw(out_w, out_h, out_buf)
        .ok_or_else(|| PdfError::Other("Failed to construct rectified image buffer".into()))?;

    Ok(RectifiedPage {
        image,
        dpi,
        width_pt,
        height_pt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::jpeg::JpegEncoder;
    use image::{ColorType, Rgb};

    // ──────────────────────── Deterministic PRNG ────────────────────────

    #[derive(Clone)]
    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
        }

        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn f32(&mut self) -> f32 {
            ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32)
        }

        fn range(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * self.f32()
        }

        fn range_u32(&mut self, lo: u32, hi: u32) -> u32 {
            if hi <= lo {
                return lo;
            }
            lo + (self.next_u64() % ((hi - lo) as u64)) as u32
        }

        fn gauss(&mut self) -> f32 {
            let u1 = self.f32().max(1e-6);
            let u2 = self.f32();
            (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
        }
    }

    // ──────────────────────── Synthetic Scene Generator ────────────────────────

    #[derive(Clone, Copy, Debug)]
    enum BgKind {
        WoodDesk,
        DarkDesk,
        CheckeredCloth,
        CheckeredClothCreamLarge,
        ClutteredDesk,
        WhiteDesk,
    }

    #[derive(Clone, Copy, Debug)]
    enum PageStyle {
        StandardDocument,
        BorderAndTable,
        TightPrintedBorder,
        DarkEdgeBanner,
        TopBottomBands,
        ShadedTableAndCallout,
        ColoredPaper,
        IdCard,
    }

    #[derive(Clone, Debug)]
    struct SceneSpec {
        width: u32,
        height: u32,
        bg: BgKind,
        page_style: PageStyle,
        /// Physical aspect ratio W / H of the sheet (e.g. 0.7071 for portrait A4).
        page_aspect: f32,
        /// Approximate linear scale relative to image frame.
        scale: f32,
        /// Camera 3D tilt angles in degrees (pitch X, yaw Y, roll Z).
        pitch_deg: f32,
        yaw_deg: f32,
        roll_deg: f32,
        /// Focal length as a multiple of max(width, height).
        focal_mult: f32,
        /// Center shift in normalized image coordinates.
        shift_x: f32,
        shift_y: f32,
        /// Optional degradations.
        uneven_lighting: bool,
        hand_shadow: bool,
        warm_light: bool,
        finger_edge: bool,
        finger_corner: bool,
        folded_corner: bool,
        curved_edges: bool,
        second_sheet: bool,
        blur_sigma: f32,
        noise_sigma: f32,
        jpeg_quality: Option<u8>,
    }

    impl Default for SceneSpec {
        fn default() -> Self {
            Self {
                width: 800,
                height: 600,
                bg: BgKind::WoodDesk,
                page_style: PageStyle::StandardDocument,
                page_aspect: 210.0 / 297.0,
                scale: 0.72,
                pitch_deg: 0.0,
                yaw_deg: 0.0,
                roll_deg: 0.0,
                focal_mult: 1.0,
                shift_x: 0.0,
                shift_y: 0.0,
                uneven_lighting: false,
                hand_shadow: false,
                warm_light: false,
                finger_edge: false,
                finger_corner: false,
                folded_corner: false,
                curved_edges: false,
                second_sheet: false,
                blur_sigma: 0.0,
                noise_sigma: 2.0,
                jpeg_quality: None,
            }
        }
    }

    /// Computes a 3x3 homography mapping 4 source points to 4 destination points (f64 precision).
    fn compute_homography_f64(src: [[f64; 2]; 4], dst: [[f64; 2]; 4]) -> [f64; 9] {
        let mut a = [[0.0f64; 9]; 8];
        for i in 0..4 {
            let (x, y) = (src[i][0], src[i][1]);
            let (u, v) = (dst[i][0], dst[i][1]);
            a[2 * i] = [x, y, 1.0, 0.0, 0.0, 0.0, -u * x, -u * y, u];
            a[2 * i + 1] = [0.0, 0.0, 0.0, x, y, 1.0, -v * x, -v * y, v];
        }
        // Gaussian elimination with partial pivoting
        for col in 0..8 {
            let mut pivot = col;
            for r in (col + 1)..8 {
                if a[r][col].abs() > a[pivot][col].abs() {
                    pivot = r;
                }
            }
            a.swap(col, pivot);
            let div = a[col][col];
            for cell in &mut a[col][col..9] {
                *cell /= div;
            }
            for r in 0..8 {
                if r != col {
                    let f = a[r][col];
                    for c in col..9 {
                        a[r][c] -= f * a[col][c];
                    }
                }
            }
        }
        [
            a[0][8], a[1][8], a[2][8], a[3][8], a[4][8], a[5][8], a[6][8], a[7][8], 1.0,
        ]
    }

    fn apply_h(h: &[f64; 9], x: f64, y: f64) -> (f64, f64) {
        let w = h[6] * x + h[7] * y + h[8];
        ((h[0] * x + h[1] * y + h[2]) / w, (h[3] * x + h[4] * y + h[5]) / w)
    }

    /// Projects a 3D rectangle with given aspect ratio and camera angles into normalized image coordinates.
    fn project_rect_quad(spec: &SceneSpec) -> PageQuad {
        let w_img = spec.width as f64;
        let h_img = spec.height as f64;
        let max_dim = w_img.max(h_img);
        let f = spec.focal_mult as f64 * max_dim;

        // Sheet half-extents in world units (normalized so longer side is 1.0).
        let (hw, hh) = if spec.page_aspect <= 1.0 {
            (0.5 * spec.page_aspect as f64, 0.5)
        } else {
            (0.5, 0.5 / spec.page_aspect as f64)
        };
        let corners_3d = [
            [-hw, -hh, 0.0],
            [hw, -hh, 0.0],
            [hw, hh, 0.0],
            [-hw, hh, 0.0],
        ];

        let rx = (spec.pitch_deg as f64).to_radians();
        let ry = (spec.yaw_deg as f64).to_radians();
        let rz = (spec.roll_deg as f64).to_radians();
        let (sx, cx) = rx.sin_cos();
        let (sy, cy) = ry.sin_cos();
        let (sz, cz) = rz.sin_cos();

        // Distance Z so the sheet fills roughly `spec.scale` of the smaller image dimension.
        let target_px = spec.scale as f64 * w_img.min(h_img) * 1.15;
        let z0 = f / target_px;

        let mut pts = [[0.0f32; 2]; 4];
        for (i, &[x0, y0, z_local]) in corners_3d.iter().enumerate() {
            // Roll (Z), then Pitch (X), then Yaw (Y).
            let x1 = x0 * cz - y0 * sz;
            let y1 = x0 * sz + y0 * cz;
            let z1 = z_local;

            let y2 = y1 * cx - z1 * sx;
            let z2 = y1 * sx + z1 * cx;
            let x2 = x1;

            let x3 = x2 * cy + z2 * sy;
            let z3 = -x2 * sy + z2 * cy + z0;
            let y3 = y2;

            let u = (f * x3 / z3 + 0.5 * w_img) / w_img + spec.shift_x as f64;
            let v = (f * y3 / z3 + 0.5 * h_img) / h_img + spec.shift_y as f64;
            pts[i] = [u as f32, v as f32];
        }
        pts
    }

    /// Projects a 3D rectangle with optional world-frame offset and shifted optical center
    /// `(pp_dx * W, pp_dy * H)` (simulating pre-cropped images whose principal point is off-center).
    fn project_rect_quad_shifted(
        spec: &SceneSpec,
        world_tx: f64,
        world_ty: f64,
        pp_dx: f64,
        pp_dy: f64,
    ) -> PageQuad {
        let w_img = spec.width as f64;
        let h_img = spec.height as f64;
        let max_dim = w_img.max(h_img);
        let f = spec.focal_mult as f64 * max_dim;

        let (hw, hh) = if spec.page_aspect <= 1.0 {
            (0.5 * spec.page_aspect as f64, 0.5)
        } else {
            (0.5, 0.5 / spec.page_aspect as f64)
        };
        let corners_3d = [
            [-hw, -hh, 0.0],
            [hw, -hh, 0.0],
            [hw, hh, 0.0],
            [-hw, hh, 0.0],
        ];

        let rx = (spec.pitch_deg as f64).to_radians();
        let ry = (spec.yaw_deg as f64).to_radians();
        let rz = (spec.roll_deg as f64).to_radians();
        let (sx, cx) = rx.sin_cos();
        let (sy, cy) = ry.sin_cos();
        let (sz, cz) = rz.sin_cos();

        let target_px = spec.scale as f64 * w_img.min(h_img) * 1.15;
        let z0 = f / target_px;

        let mut pts = [[0.0f32; 2]; 4];
        for (i, &[x0, y0, z_local]) in corners_3d.iter().enumerate() {
            let x1 = x0 * cz - y0 * sz;
            let y1 = x0 * sz + y0 * cz;
            let z1 = z_local;

            let y2 = y1 * cx - z1 * sx;
            let z2 = y1 * sx + z1 * cx;
            let x2 = x1;

            let x3 = x2 * cy + z2 * sy + world_tx;
            let z3 = -x2 * sy + z2 * cy + z0;
            let y3 = y2 + world_ty;

            let u = (f * x3 / z3 + (0.5 + pp_dx) * w_img) / w_img;
            let v = (f * y3 / z3 + (0.5 + pp_dy) * h_img) / h_img;
            pts[i] = [u as f32, v as f32];
        }
        pts
    }

    fn canonicalize_quad_for_test(mut pts: PageQuad) -> PageQuad {
        let cx = (pts[0][0] + pts[1][0] + pts[2][0] + pts[3][0]) * 0.25;
        let cy = (pts[0][1] + pts[1][1] + pts[2][1] + pts[3][1]) * 0.25;
        pts.sort_by(|a, b| {
            let aa = (a[1] - cy).atan2(a[0] - cx);
            let ba = (b[1] - cy).atan2(b[0] - cx);
            aa.total_cmp(&ba)
        });
        let mut best = 0usize;
        let mut best_sum = f32::INFINITY;
        for (i, p) in pts.iter().enumerate() {
            let s = p[0] + p[1];
            if s < best_sum {
                best_sum = s;
                best = i;
            }
        }
        [
            pts[best],
            pts[(best + 1) % 4],
            pts[(best + 2) % 4],
            pts[(best + 3) % 4],
        ]
    }

    /// Renders a rich synthetic document page texture and returns `(image, base_paper_rgb)`.
    fn render_document_texture_with_base(
        w: u32,
        h: u32,
        style: PageStyle,
        rng: &mut Rng,
    ) -> (RgbImage, [f32; 3]) {
        let base_rgb: [f32; 3] = match style {
            PageStyle::ColoredPaper => {
                let palette = [
                    [248.0, 240.0, 182.0], // pale yellow
                    [246.0, 214.0, 222.0], // pastel pink
                    [208.0, 232.0, 248.0], // pastel blue
                    [214.0, 240.0, 212.0], // pastel green
                    [225.0, 202.0, 170.0], // kraft / beige
                ];
                palette[rng.range_u32(0, palette.len() as u32) as usize]
            }
            PageStyle::IdCard => [222.0, 236.0, 242.0],
            _ => {
                let v = rng.range(238.0, 250.0);
                [v, v - rng.range(0.0, 3.0), v - rng.range(0.0, 6.0)]
            }
        };

        let mut img = RgbImage::from_fn(w, h, |x, y| {
            let grain = (((x.wrapping_mul(37) ^ y.wrapping_mul(91)) & 15) as f32 - 7.5) * 0.25;
            Rgb([
                (base_rgb[0] + grain).clamp(0.0, 255.0) as u8,
                (base_rgb[1] + grain).clamp(0.0, 255.0) as u8,
                (base_rgb[2] + grain).clamp(0.0, 255.0) as u8,
            ])
        });

        let draw_rect = |img: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, c: [u8; 3]| {
            for y in y0.min(h)..y1.min(h) {
                for x in x0.min(w)..x1.min(w) {
                    img.put_pixel(x, y, Rgb(c));
                }
            }
        };

        let draw_border = |img: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, t: u32, c: [u8; 3]| {
            draw_rect(img, x0, y0, x1, y0 + t, c);
            draw_rect(img, x0, y1.saturating_sub(t), x1, y1, c);
            draw_rect(img, x0, y0, x0 + t, y1, c);
            draw_rect(img, x1.saturating_sub(t), y0, x1, y1, c);
        };

        // Top & bottom (or side) full-bleed colored bands with contrasting white text (reports, brochures, invoices).
        if matches!(style, PageStyle::TopBottomBands) {
            let top_pal = [
                [24u8, 66, 138],
                [18, 92, 74],
                [132, 30, 38],
                [42, 48, 62],
                [26, 98, 128],
            ];
            let bot_pal = [
                [218u8, 108, 28],
                [28, 72, 132],
                [148, 42, 42],
                [46, 112, 68],
                [64, 68, 78],
            ];
            let top_col = top_pal[rng.range_u32(0, top_pal.len() as u32) as usize];
            let bot_col = bot_pal[rng.range_u32(0, bot_pal.len() as u32) as usize];
            let top_h = (h as f32 * rng.range(0.08, 0.17)) as u32;
            let bot_h = (h as f32 * rng.range(0.045, 0.11)) as u32;
            draw_rect(&mut img, 0, 0, w, top_h, top_col);
            draw_rect(&mut img, 0, h.saturating_sub(bot_h), w, h, bot_col);
            // White text strokes inside both bands
            let ty = top_h / 3;
            let th = (top_h / 4).max(3);
            for cx in (w / 12..w * 8 / 10).step_by((w / 42).max(4) as usize) {
                if rng.f32() < 0.78 {
                    draw_rect(&mut img, cx, ty, cx + (w / 58).max(2), ty + th, [244, 246, 250]);
                }
            }
            let by = h.saturating_sub(bot_h) + bot_h / 3;
            let bh = (bot_h / 3).max(2);
            for cx in (w / 8..w * 7 / 10).step_by((w / 45).max(4) as usize) {
                if rng.f32() < 0.72 {
                    draw_rect(&mut img, cx, by, cx + (w / 62).max(2), by + bh, [246, 246, 248]);
                }
            }
        }

        // Shaded table rows + light-tinted callout box + optional colored header (triggers inward clipping bugs!).
        if matches!(style, PageStyle::ShadedTableAndCallout) {
            if rng.f32() < 0.45 {
                let top_h = (h as f32 * rng.range(0.07, 0.12)) as u32;
                let hc = if rng.f32() < 0.5 { [32, 76, 140] } else { [155, 62, 28] };
                draw_rect(&mut img, 0, 0, w, top_h, hc);
                let ty = top_h / 3;
                let th = (top_h / 4).max(3);
                for cx in (w / 10..w * 7 / 10).step_by((w / 42).max(4) as usize) {
                    if rng.f32() < 0.75 {
                        draw_rect(&mut img, cx, ty, cx + (w / 60).max(2), ty + th, [244, 244, 248]);
                    }
                }
            }
            // Light-tinted callout box in upper/mid page
            let bx0 = (w as f32 * rng.range(0.08, 0.16)) as u32;
            let bx1 = (w as f32 * rng.range(0.84, 0.92)) as u32;
            let by0 = (h as f32 * rng.range(0.18, 0.26)) as u32;
            let by1 = by0 + (h as f32 * rng.range(0.14, 0.22)) as u32;
            let tint_pal = [
                [218u8, 228, 242],
                [238, 232, 214],
                [216, 220, 224],
                [220, 236, 224],
            ];
            let callout_bg = tint_pal[rng.range_u32(0, tint_pal.len() as u32) as usize];
            draw_rect(&mut img, bx0, by0, bx1, by1, callout_bg);
            draw_border(&mut img, bx0, by0, bx1, by1, (w.min(h) / 300).max(1), [120, 130, 145]);

            // Table with prominently gray-shaded header & total rows right in the middle/lower-middle!
            let tx0 = (w as f32 * rng.range(0.06, 0.11)) as u32;
            let tx1 = w - tx0;
            let ty0 = (h as f32 * rng.range(0.42, 0.48)) as u32;
            let ty1 = (h as f32 * rng.range(0.66, 0.73)) as u32;
            let rows = 5u32;
            let shade_g = rng.range_u32(175, 212) as u8;
            // Shaded top row, alternating row, and prominent bottom summary row (classic trap for bottom edge!)
            for &sr in &[0u32, 2, rows - 1] {
                let ry0 = ty0 + (ty1 - ty0) * sr / rows;
                let ry1 = ty0 + (ty1 - ty0) * (sr + 1) / rows;
                draw_rect(&mut img, tx0, ry0, tx1, ry1, [shade_g, shade_g, shade_g.saturating_add(4)]);
            }
            let t = (w.min(h) / 280).max(2);
            draw_border(&mut img, tx0, ty0, tx1, ty1, t, [35, 38, 42]);
            for r in 1..rows {
                let ly = ty0 + (ty1 - ty0) * r / rows;
                draw_rect(&mut img, tx0, ly, tx1, ly + t.max(1), [42, 44, 48]);
            }
            for c in 1..4 {
                let lx = tx0 + (tx1 - tx0) * c / 4;
                draw_rect(&mut img, lx, ty0, lx + t.max(1), ty1, [42, 44, 48]);
            }
        }

        // Optional dark color band flush with top or left edge + dark photo box near edge
        if matches!(style, PageStyle::DarkEdgeBanner) {
            let band_h = (h as f32 * rng.range(0.09, 0.16)) as u32;
            let band_col = if rng.f32() < 0.5 {
                [28, 52, 96]
            } else {
                [115, 28, 32]
            };
            draw_rect(&mut img, 0, 0, w, band_h, band_col);
            // White header text strokes inside dark band
            let ty = band_h / 3;
            let th = (band_h / 5).max(3);
            for cx in (w / 10..w * 7 / 10).step_by((w / 40).max(4) as usize) {
                if rng.f32() < 0.78 {
                    draw_rect(&mut img, cx, ty, cx + (w / 55).max(2), ty + th, [242, 244, 248]);
                }
            }
            // Also add a dark photo rectangle touching close to right edge
            let px0 = w * 62 / 100;
            let py0 = h * 22 / 100;
            let px1 = w * 97 / 100;
            let py1 = h * 46 / 100;
            draw_rect(&mut img, px0, py0, px1, py1, [42, 62, 54]);
            draw_rect(&mut img, px0 + 8, py0 + 8, px1 - 8, py1 - 12, [68, 92, 118]);
        }

        // Optional strong printed border + full table close to edges
        if matches!(style, PageStyle::BorderAndTable) {
            let mx = (w as f32 * rng.range(0.04, 0.08)) as u32;
            let my = (h as f32 * rng.range(0.04, 0.08)) as u32;
            let stroke = (w.min(h) / 260).max(2);
            draw_border(&mut img, mx, my, w - mx, h - my, stroke, [22, 24, 28]);
            // Inner table occupying most of page
            let tx0 = mx + (w / 30).max(4);
            let tx1 = w - mx - (w / 30).max(4);
            let ty0 = my + (h / 8);
            let ty1 = h - my - (h / 7);
            draw_border(&mut img, tx0, ty0, tx1, ty1, stroke, [26, 28, 32]);
            for r in 1..7 {
                let y = ty0 + (ty1 - ty0) * r / 7;
                draw_rect(&mut img, tx0, y, tx1, y + stroke.max(1), [32, 34, 38]);
            }
            for c in 1..4 {
                let x = tx0 + (tx1 - tx0) * c / 4;
                draw_rect(&mut img, x, ty0, x + stroke.max(1), ty1, [32, 34, 38]);
            }
        }

        // Crisp printed border frame very close to paper edge (2.0%..5.5% margin, single or double
        // dark/navy line) that mimics a paper edge on low-contrast white-on-white desks.
        if matches!(style, PageStyle::TightPrintedBorder) {
            let mx = (w as f32 * rng.range(0.022, 0.052)) as u32;
            let my = (h as f32 * rng.range(0.022, 0.052)) as u32;
            let stroke = (w.min(h) / 240).max(2);
            let b_pal = [[18u8, 20, 24], [32, 34, 38], [22, 42, 76], [42, 36, 34]];
            let b_col = b_pal[rng.range_u32(0, b_pal.len() as u32) as usize];
            draw_border(&mut img, mx, my, w - mx, h - my, stroke, b_col);
            if rng.f32() < 0.35 {
                // Formal double-line inner border
                let gap = stroke + (w.min(h) / 140).max(3);
                draw_border(
                    &mut img,
                    mx + gap,
                    my + gap,
                    w.saturating_sub(mx + gap),
                    h.saturating_sub(my + gap),
                    (stroke / 2).max(1),
                    b_col,
                );
            }
        }

        if matches!(style, PageStyle::IdCard) {
            // Top colored header strip
            draw_rect(&mut img, 0, 0, w, h / 5, [34, 96, 152]);
            // Photo rectangle on left
            draw_rect(&mut img, w / 14, h * 28 / 100, w * 32 / 100, h * 84 / 100, [62, 82, 108]);
            draw_rect(&mut img, w / 10, h * 34 / 100, w * 28 / 100, h * 78 / 100, [145, 118, 98]);
            // Text lines on right
            for line in 0..5 {
                let y = h * (30 + line * 11) / 100;
                let lh = (h / 32).max(2);
                let mut x = w * 38 / 100;
                let end = w * (78 + (line * 7) % 15) / 100;
                while x + 6 < end {
                    let gw = rng.range_u32((w / 50).max(3), (w / 18).max(8));
                    draw_rect(&mut img, x, y, (x + gw).min(end), y + lh, [30, 34, 42]);
                    x += gw + (w / 70).max(2);
                }
            }
            return (img, base_rgb);
        }

        // Printed paragraphs of text strokes
        let mx = w / 10;
        let top_start = if matches!(style, PageStyle::DarkEdgeBanner | PageStyle::TopBottomBands) {
            h * 21 / 100
        } else {
            h * 10 / 100
        };
        let bot_limit = if matches!(style, PageStyle::TopBottomBands) {
            h * 74 / 100
        } else {
            h * 76 / 100
        };
        let line_h = (h / 68).max(3);
        let line_step = (h / 28).max(8);
        let mut y = top_start;
        while y + line_h < bot_limit {
            let right_lim = if matches!(style, PageStyle::DarkEdgeBanner) && y < h * 48 / 100 {
                w * 58 / 100
            } else {
                w * rng.range(0.68, 0.90) as u32
            };
            let mut x = mx;
            while x + 5 < right_lim {
                let word_len = rng.range_u32((w / 45).max(4), (w / 14).max(12));
                // Break word into glyph-like mini bars
                let mut gx = x;
                let w_end = (x + word_len).min(right_lim);
                let step = (w / 160).max(2);
                while gx < w_end {
                    let top_off = if rng.f32() < 0.3 { 0 } else { line_h / 4 };
                    draw_rect(
                        &mut img,
                        gx,
                        y + top_off,
                        (gx + (step * 2 / 3).max(1)).min(w_end),
                        y + line_h,
                        [28, 30, 34],
                    );
                    gx += step;
                }
                x += word_len + (w / 65).max(3);
            }
            y += line_step;
            if rng.f32() < 0.22 {
                y += line_step / 2;
            }
        }

        // Standard small table in middle-lower region
        if !matches!(style, PageStyle::BorderAndTable | PageStyle::ShadedTableAndCallout) {
            let tx0 = mx;
            let tx1 = w - mx;
            let ty0 = h * 50 / 100;
            let ty1 = h * 72 / 100;
            let t = (w.min(h) / 320).max(1);
            draw_border(&mut img, tx0, ty0, tx1, ty1, t, [40, 42, 46]);
            for r in 1..4 {
                let ly = ty0 + (ty1 - ty0) * r / 4;
                draw_rect(&mut img, tx0, ly, tx1, ly + t, [45, 47, 50]);
            }
            for c in 1..3 {
                let lx = tx0 + (tx1 - tx0) * c / 3;
                draw_rect(&mut img, lx, ty0, lx + t, ty1, [45, 47, 50]);
            }
        }

        // Red circular official stamp at bottom-right
        let scx = (w as f32 * 0.72) as i32;
        let scy = (h as f32 * 0.84) as i32;
        let sr = (w.min(h) as f32 * 0.065) as i32;
        for dy in -sr..=sr {
            for dx in -sr..=sr {
                let d = ((dx * dx + dy * dy) as f32).sqrt();
                if (d - sr as f32).abs() < 2.2 || (d - sr as f32 * 0.72).abs() < 1.3 {
                    let px = scx + dx;
                    let py = scy + dy;
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        let old = img.get_pixel(px as u32, py as u32).0;
                        img.put_pixel(
                            px as u32,
                            py as u32,
                            Rgb([
                                ((old[0] as u16 + 210 * 2) / 3) as u8,
                                ((old[1] as u16 + 38 * 2) / 3) as u8,
                                ((old[2] as u16 + 38 * 2) / 3) as u8,
                            ]),
                        );
                    }
                }
            }
        }

        // Blue handwritten signature near stamp
        let sig_y0 = h as f32 * 0.84;
        for step in 0..180 {
            let t = step as f32 / 180.0;
            let sx = w as f32 * (0.58 + 0.24 * t) + (t * 22.0).sin() * (w as f32 * 0.015);
            let sy = sig_y0 + (t * 17.0).cos() * (h as f32 * 0.025) - t * (h as f32 * 0.02);
            let ix = sx as i32;
            let iy = sy as i32;
            for oy in -1..=1 {
                for ox in -1..=1 {
                    let px = ix + ox;
                    let py = iy + oy;
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        img.put_pixel(px as u32, py as u32, Rgb([26, 62, 168]));
                    }
                }
            }
        }

        (img, base_rgb)
    }

    fn render_document_texture(w: u32, h: u32, style: PageStyle, rng: &mut Rng) -> RgbImage {
        render_document_texture_with_base(w, h, style, rng).0
    }

    fn render_background(w: u32, h: u32, bg: BgKind, rng: &mut Rng) -> RgbImage {
        match bg {
            BgKind::WoodDesk => {
                let base_r = rng.range(115.0, 168.0);
                let base_g = base_r * rng.range(0.66, 0.78);
                let base_b = base_r * rng.range(0.42, 0.56);
                let freq = rng.range(0.04, 0.12);
                let horiz = rng.f32() < 0.6;
                RgbImage::from_fn(w, h, |x, y| {
                    let (u, v) = if horiz {
                        (y as f32, x as f32)
                    } else {
                        (x as f32, y as f32)
                    };
                    let wave = (u * freq + (v * 0.012).sin() * 2.5).sin() * 14.0
                        + (u * freq * 2.7 + 1.3).sin() * 6.0;
                    Rgb([
                        (base_r + wave).clamp(0.0, 255.0) as u8,
                        (base_g + wave * 0.78).clamp(0.0, 255.0) as u8,
                        (base_b + wave * 0.55).clamp(0.0, 255.0) as u8,
                    ])
                })
            }
            BgKind::DarkDesk => {
                let r = rng.range(24.0, 62.0);
                let g = r + rng.range(-5.0, 8.0);
                let b = r + rng.range(-5.0, 14.0);
                RgbImage::from_fn(w, h, |x, y| {
                    let n = (((x.wrapping_mul(19) ^ y.wrapping_mul(43)) & 15) as f32 - 7.5) * 0.6;
                    Rgb([
                        (r + n).clamp(0.0, 255.0) as u8,
                        (g + n).clamp(0.0, 255.0) as u8,
                        (b + n).clamp(0.0, 255.0) as u8,
                    ])
                })
            }
            BgKind::CheckeredCloth => {
                let cell = rng.range(24.0, 56.0);
                let ang = rng.range(-0.35, 0.35);
                let (sa, ca) = ang.sin_cos();
                let c1 = [rng.range(160.0, 215.0), rng.range(50.0, 95.0), rng.range(48.0, 90.0)];
                let c2 = [rng.range(215.0, 240.0), rng.range(210.0, 236.0), rng.range(198.0, 226.0)];
                let c3 = [rng.range(75.0, 120.0), rng.range(38.0, 68.0), rng.range(42.0, 72.0)];
                RgbImage::from_fn(w, h, |x, y| {
                    let u = x as f32 * ca - y as f32 * sa;
                    let v = x as f32 * sa + y as f32 * ca;
                    let gx = ((u / cell).floor() as i32).rem_euclid(2);
                    let gy = ((v / cell).floor() as i32).rem_euclid(2);
                    let col = match (gx, gy) {
                        (0, 0) => c2,
                        (1, 1) => c3,
                        _ => c1,
                    };
                    Rgb([col[0] as u8, col[1] as u8, col[2] as u8])
                })
            }
            BgKind::CheckeredClothCreamLarge => {
                // Large cells (3.0%..8.5% of image long side = 120..340 px on 12 MP) with cream/off-white
                // squares very close to white paper alternating with varied colored squares / gingham / plaid.
                let cell = rng.range(0.030, 0.085) * w.max(h) as f32;
                let ang = if rng.f32() < 0.55 {
                    rng.range(-0.14, 0.14)
                } else {
                    rng.range(-0.72, 0.72)
                };
                let (sa, ca) = ang.sin_cos();
                let phase_u = rng.range(0.0, cell * 2.0);
                let phase_v = rng.range(0.0, cell * 2.0);
                // Cream very close to white paper (luma ~224..242, slight warm cast)
                let cream_v = rng.range(230.0, 246.0);
                let cream = [
                    cream_v,
                    (cream_v - rng.range(1.0, 7.0)).clamp(0.0, 255.0),
                    (cream_v - rng.range(6.0, 20.0)).clamp(0.0, 255.0),
                ];
                let palettes: [([f32; 3], [f32; 3]); 7] = [
                    ([176.0, 198.0, 224.0], [72.0, 108.0, 162.0]),  // blue gingham
                    ([216.0, 164.0, 162.0], [164.0, 58.0, 58.0]),   // red-cream cloth
                    ([176.0, 206.0, 178.0], [76.0, 126.0, 84.0]),   // sage green
                    ([204.0, 184.0, 158.0], [132.0, 96.0, 68.0]),   // warm brown/tan
                    ([186.0, 194.0, 204.0], [108.0, 120.0, 134.0]), // light slate gray
                    ([222.0, 178.0, 146.0], [174.0, 94.0, 52.0]),   // terracotta/ochre
                    ([168.0, 202.0, 204.0], [56.0, 118.0, 124.0]),  // teal
                ];
                let (mid_base, dark_base) = palettes[rng.range_u32(0, palettes.len() as u32) as usize];
                let jitter = |c: [f32; 3], r: &mut Rng| -> [f32; 3] {
                    [
                        (c[0] + r.range(-12.0, 12.0)).clamp(20.0, 245.0),
                        (c[1] + r.range(-12.0, 12.0)).clamp(20.0, 245.0),
                        (c[2] + r.range(-12.0, 12.0)).clamp(20.0, 245.0),
                    ]
                };
                let mid = jitter(mid_base, rng);
                let dark = jitter(dark_base, rng);
                let variant = rng.range_u32(0, 3);
                RgbImage::from_fn(w, h, |x, y| {
                    let u = x as f32 * ca - y as f32 * sa + phase_u;
                    let v = x as f32 * sa + y as f32 * ca + phase_v;
                    let gx = ((u / cell).floor() as i32).rem_euclid(2);
                    let gy = ((v / cell).floor() as i32).rem_euclid(2);
                    let fu = (u / cell).rem_euclid(1.0);
                    let fv = (v / cell).rem_euclid(1.0);
                    let mut col = match variant {
                        // 0: 50/50 2-color checkerboard (cream + color)
                        0 => {
                            if (gx + gy) % 2 == 0 {
                                cream
                            } else {
                                dark
                            }
                        }
                        // 1: 3-tone gingham (cream + pastel mid + dark intersection)
                        1 => match (gx, gy) {
                            (0, 0) => cream,
                            (1, 1) => dark,
                            _ => mid,
                        },
                        // 2: Plaid with cream, mid, dark + woven accent line
                        _ => {
                            let base = match (gx, gy) {
                                (0, 0) => cream,
                                (1, 1) => dark,
                                _ => mid,
                            };
                            if (fu - 0.5).abs() < 0.05 || (fv - 0.5).abs() < 0.05 {
                                [base[0] * 0.82, base[1] * 0.82, base[2] * 0.82]
                            } else {
                                base
                            }
                        }
                    };
                    // Subtle cloth weave texture
                    let weave = if ((x ^ y) & 1) == 0 { 2.0 } else { -2.0 };
                    col[0] = (col[0] + weave).clamp(0.0, 255.0);
                    col[1] = (col[1] + weave).clamp(0.0, 255.0);
                    col[2] = (col[2] + weave).clamp(0.0, 255.0);
                    Rgb([col[0] as u8, col[1] as u8, col[2] as u8])
                })
            }
            BgKind::ClutteredDesk => {
                let mut img = render_background(w, h, BgKind::WoodDesk, rng);
                // Scatter rectangular and circular desk objects (notebook, pen, phone, coaster)
                for _ in 0..10 {
                    let ox = rng.range_u32(0, w.saturating_sub(20));
                    let oy = rng.range_u32(0, h.saturating_sub(20));
                    let ow = rng.range_u32(w / 14, w / 4);
                    let oh = rng.range_u32(h / 18, h / 4);
                    let col = [
                        rng.range_u32(25, 220) as u8,
                        rng.range_u32(25, 220) as u8,
                        rng.range_u32(25, 220) as u8,
                    ];
                    for y in oy..(oy + oh).min(h) {
                        for x in ox..(ox + ow).min(w) {
                            img.put_pixel(x, y, Rgb(col));
                        }
                    }
                }
                for _ in 0..4 {
                    let cx = rng.range(0.05, 0.95) * w as f32;
                    let cy = rng.range(0.05, 0.95) * h as f32;
                    let rad = rng.range(0.05, 0.12) * w.min(h) as f32;
                    let col = [
                        rng.range_u32(40, 210) as u8,
                        rng.range_u32(40, 210) as u8,
                        rng.range_u32(40, 210) as u8,
                    ];
                    let y0 = (cy - rad).max(0.0) as u32;
                    let y1 = (cy + rad).min(h as f32) as u32;
                    let x0 = (cx - rad).max(0.0) as u32;
                    let x1 = (cx + rad).min(w as f32) as u32;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let dx = x as f32 - cx;
                            let dy = y as f32 - cy;
                            if dx * dx + dy * dy <= rad * rad {
                                img.put_pixel(x, y, Rgb(col));
                            }
                        }
                    }
                }
                img
            }
            BgKind::WhiteDesk => {
                // Light gray or slightly off-white desk, close to white paper!
                let base = rng.range(212.0, 236.0);
                let dr = rng.range(-4.0, 4.0);
                let dg = rng.range(-3.0, 3.0);
                let db = rng.range(-4.0, 6.0);
                RgbImage::from_fn(w, h, |x, y| {
                    let tex = (((x.wrapping_mul(29) ^ y.wrapping_mul(67)) & 15) as f32 - 7.5) * 0.35;
                    Rgb([
                        (base + dr + tex).clamp(0.0, 255.0) as u8,
                        (base + dg + tex).clamp(0.0, 255.0) as u8,
                        (base + db + tex).clamp(0.0, 255.0) as u8,
                    ])
                })
            }
        }
    }

    fn sample_bilinear(img: &RgbImage, x: f32, y: f32) -> [f32; 3] {
        let w = img.width() as i32;
        let h = img.height() as i32;
        let x0 = (x.floor() as i32).clamp(0, w - 1);
        let y0 = (y.floor() as i32).clamp(0, h - 1);
        let x1 = (x0 + 1).clamp(0, w - 1);
        let y1 = (y0 + 1).clamp(0, h - 1);
        let fx = (x - x.floor()).clamp(0.0, 1.0);
        let fy = (y - y.floor()).clamp(0.0, 1.0);
        let p00 = img.get_pixel(x0 as u32, y0 as u32).0;
        let p10 = img.get_pixel(x1 as u32, y0 as u32).0;
        let p01 = img.get_pixel(x0 as u32, y1 as u32).0;
        let p11 = img.get_pixel(x1 as u32, y1 as u32).0;
        let mut out = [0.0f32; 3];
        for c in 0..3 {
            let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
            let bot = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
            out[c] = top * (1.0 - fy) + bot * fy;
        }
        out
    }

    /// Projects `page_tex` onto `canvas` inside `quad` (normalized), with optional contact shadow,
    /// subtle edge curvature, and folded corner.
    fn composite_page(
        canvas: &mut RgbImage,
        page_tex: &RgbImage,
        quad: &PageQuad,
        contact_shadow: bool,
        curved: bool,
        folded_corner: Option<usize>,
        rng: &mut Rng,
    ) {
        let cw = canvas.width();
        let ch = canvas.height();
        let pw = page_tex.width() as f64;
        let ph = page_tex.height() as f64;

        let dst_px = [
            [quad[0][0] as f64 * cw as f64, quad[0][1] as f64 * ch as f64],
            [quad[1][0] as f64 * cw as f64, quad[1][1] as f64 * ch as f64],
            [quad[2][0] as f64 * cw as f64, quad[2][1] as f64 * ch as f64],
            [quad[3][0] as f64 * cw as f64, quad[3][1] as f64 * ch as f64],
        ];
        // Map image pixels -> page unit coords [0, 1] x [0, 1]
        let h_inv = compute_homography_f64(dst_px, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);

        let bow = if curved {
            [
                rng.range(-0.012, 0.012),
                rng.range(-0.012, 0.012),
                rng.range(-0.012, 0.012),
                rng.range(-0.012, 0.012),
            ]
        } else {
            [0.0; 4]
        };

        // Light direction for subtle contact shadow right outside paper edge
        let sh_dx = rng.range(0.004, 0.012) * if rng.f32() < 0.5 { 1.0 } else { -1.0 };
        let sh_dy = rng.range(0.004, 0.012) * if rng.f32() < 0.5 { 1.0 } else { -1.0 };
        let sh_strength = if contact_shadow { rng.range(0.08, 0.17) } else { 0.0 };

        let fold_size = rng.range(0.11, 0.17);

        for y in 0..ch {
            for x in 0..cw {
                let (u_raw, v_raw) = apply_h(&h_inv, x as f64 + 0.5, y as f64 + 0.5);
                let u = u_raw as f32;
                let v = v_raw as f32;

                // Subtle edge curvature in page coordinates
                let u_lo = bow[3] * (std::f32::consts::PI * v.clamp(0.0, 1.0)).sin();
                let u_hi = 1.0 + bow[1] * (std::f32::consts::PI * v.clamp(0.0, 1.0)).sin();
                let v_lo = bow[0] * (std::f32::consts::PI * u.clamp(0.0, 1.0)).sin();
                let v_hi = 1.0 + bow[2] * (std::f32::consts::PI * u.clamp(0.0, 1.0)).sin();

                let mut inside = u >= u_lo && u <= u_hi && v >= v_lo && v <= v_hi;
                let mut is_fold_flap = false;

                if inside {
                    if let Some(fc) = folded_corner {
                        let (du, dv) = match fc {
                            0 => (u, v),
                            1 => (1.0 - u, v),
                            2 => (1.0 - u, 1.0 - v),
                            _ => (u, 1.0 - v),
                        };
                        if du + dv < fold_size {
                            inside = false;
                        } else if du < fold_size && dv < fold_size && du + dv < 2.0 * fold_size {
                            // Reflected folded flap on the page
                            is_fold_flap = true;
                        }
                    }
                }

                if inside {
                    let px = if is_fold_flap {
                        [212.0, 210.0, 206.0]
                    } else {
                        sample_bilinear(page_tex, (u * pw as f32) - 0.5, (v * ph as f32) - 0.5)
                    };
                    // Subtle anti-aliased edge feathering
                    let edge_dist = (u - u_lo).min(u_hi - u).min(v - v_lo).min(v_hi - v);
                    let alpha = (edge_dist * cw.min(ch) as f32 * 0.8).clamp(0.0, 1.0);
                    let bg = canvas.get_pixel(x, y).0;
                    canvas.put_pixel(
                        x,
                        y,
                        Rgb([
                            (px[0] * alpha + bg[0] as f32 * (1.0 - alpha)) as u8,
                            (px[1] * alpha + bg[1] as f32 * (1.0 - alpha)) as u8,
                            (px[2] * alpha + bg[2] as f32 * (1.0 - alpha)) as u8,
                        ]),
                    );
                } else if contact_shadow {
                    // Subtle contact shadow immediately outside paper edge
                    let su = u - sh_dx;
                    let sv = v - sh_dy;
                    let outside_d = (0.0 - su)
                        .max(su - 1.0)
                        .max(0.0 - sv)
                        .max(sv - 1.0);
                    if outside_d <= 0.008 {
                        let falloff = ((0.008 - outside_d.max(0.0)) / 0.008).clamp(0.0, 1.0);
                        let factor = 1.0 - sh_strength * falloff;
                        let bg = canvas.get_pixel(x, y).0;
                        canvas.put_pixel(
                            x,
                            y,
                            Rgb([
                                (bg[0] as f32 * factor) as u8,
                                (bg[1] as f32 * factor) as u8,
                                (bg[2] as f32 * factor) as u8,
                            ]),
                        );
                    }
                }
            }
        }
    }

    fn draw_finger(canvas: &mut RgbImage, start: [f32; 2], tip: [f32; 2], radius_norm: f32) {
        let w = canvas.width() as f32;
        let h = canvas.height() as f32;
        let sx = start[0] * w;
        let sy = start[1] * h;
        let tx = tip[0] * w;
        let ty = tip[1] * h;
        let rad = radius_norm * w.min(h);
        let dx = tx - sx;
        let dy = ty - sy;
        let len_sq = (dx * dx + dy * dy).max(1.0);
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                let px = x as f32;
                let py = y as f32;
                let t = (((px - sx) * dx + (py - sy) * dy) / len_sq).clamp(0.0, 1.0);
                let cx = sx + t * dx;
                let cy = sy + t * dy;
                let d = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                if d < rad {
                    let shade = 1.0 - 0.18 * (d / rad).powi(2);
                    canvas.put_pixel(
                        x,
                        y,
                        Rgb([
                            (196.0 * shade) as u8,
                            (146.0 * shade) as u8,
                            (118.0 * shade) as u8,
                        ]),
                    );
                }
            }
        }
    }

    fn gaussian_blur_rgb(img: &RgbImage, sigma: f32) -> RgbImage {
        if sigma <= 0.15 {
            return img.clone();
        }
        let rad = (sigma * 2.5).ceil() as i32;
        let mut kernel = Vec::with_capacity((2 * rad + 1) as usize);
        let mut sum = 0.0f32;
        for i in -rad..=rad {
            let v = (-(i * i) as f32 / (2.0 * sigma * sigma)).exp();
            kernel.push(v);
            sum += v;
        }
        for v in &mut kernel {
            *v /= sum;
        }
        let w = img.width() as i32;
        let h = img.height() as i32;
        let mut tmp = vec![0.0f32; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f32; 3];
                for k in -rad..=rad {
                    let sx = (x + k).clamp(0, w - 1);
                    let p = img.get_pixel(sx as u32, y as u32).0;
                    let wt = kernel[(k + rad) as usize];
                    acc[0] += p[0] as f32 * wt;
                    acc[1] += p[1] as f32 * wt;
                    acc[2] += p[2] as f32 * wt;
                }
                let idx = ((y * w + x) * 3) as usize;
                tmp[idx..idx + 3].copy_from_slice(&acc);
            }
        }
        let mut out = RgbImage::new(w as u32, h as u32);
        for y in 0..h {
            for x in 0..w {
                let mut acc = [0.0f32; 3];
                for k in -rad..=rad {
                    let sy = (y + k).clamp(0, h - 1);
                    let idx = ((sy * w + x) * 3) as usize;
                    let wt = kernel[(k + rad) as usize];
                    acc[0] += tmp[idx] * wt;
                    acc[1] += tmp[idx + 1] * wt;
                    acc[2] += tmp[idx + 2] * wt;
                }
                out.put_pixel(
                    x as u32,
                    y as u32,
                    Rgb([
                        acc[0].clamp(0.0, 255.0) as u8,
                        acc[1].clamp(0.0, 255.0) as u8,
                        acc[2].clamp(0.0, 255.0) as u8,
                    ]),
                );
            }
        }
        out
    }

    struct SynthesizedScene {
        image: RgbImage,
        gt: PageQuad,
        raw_quad: PageQuad,
        page_tex: RgbImage,
        base_rgb: [f32; 3],
    }

    fn synthesize_scene_ex(spec: &SceneSpec, rng: &mut Rng) -> SynthesizedScene {
        let mut canvas = render_background(spec.width, spec.height, spec.bg, rng);

        // Optional second sheet peeking out underneath / beside the main sheet
        if spec.second_sheet {
            let mut spec2 = spec.clone();
            spec2.shift_x += rng.range(0.08, 0.18) * if rng.f32() < 0.5 { 1.0 } else { -1.0 };
            spec2.shift_y += rng.range(0.06, 0.14) * if rng.f32() < 0.5 { 1.0 } else { -1.0 };
            spec2.roll_deg += rng.range(-15.0, 15.0);
            let q2 = project_rect_quad(&spec2);
            let tex2 = render_document_texture(420, 580, PageStyle::StandardDocument, rng);
            composite_page(&mut canvas, &tex2, &q2, true, false, None, rng);
        }

        let quad_raw = project_rect_quad(spec);
        let tex_w = 500u32;
        let tex_h = ((tex_w as f32 / spec.page_aspect).round() as u32).clamp(240, 800);
        let (page_tex, base_rgb) = render_document_texture_with_base(tex_w, tex_h, spec.page_style, rng);
        let folded = if spec.folded_corner {
            Some(rng.range_u32(0, 4) as usize)
        } else {
            None
        };
        let contact_shadow = matches!(spec.bg, BgKind::WhiteDesk) || spec.second_sheet || rng.f32() < 0.5;
        composite_page(
            &mut canvas,
            &page_tex,
            &quad_raw,
            contact_shadow,
            spec.curved_edges,
            folded,
            rng,
        );

        let gt = canonicalize_quad_for_test(quad_raw);

        // Optional finger occluding edge or corner
        if spec.finger_edge {
            let e = rng.range_u32(0, 4) as usize;
            let p0 = gt[e];
            let p1 = gt[(e + 1) % 4];
            let t = rng.range(0.32, 0.68);
            let mid = [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t];
            let cx = (gt[0][0] + gt[1][0] + gt[2][0] + gt[3][0]) * 0.25;
            let cy = (gt[0][1] + gt[1][1] + gt[2][1] + gt[3][1]) * 0.25;
            let ox = mid[0] - cx;
            let oy = mid[1] - cy;
            let n = (ox * ox + oy * oy).sqrt().max(1e-3);
            let start = [mid[0] + ox / n * 0.35, mid[1] + oy / n * 0.35];
            let tip = [mid[0] - ox / n * 0.055, mid[1] - oy / n * 0.055];
            draw_finger(&mut canvas, start, tip, rng.range(0.032, 0.048));
        }
        if spec.finger_corner {
            let c = rng.range_u32(0, 4) as usize;
            let p = gt[c];
            let cx = (gt[0][0] + gt[1][0] + gt[2][0] + gt[3][0]) * 0.25;
            let cy = (gt[0][1] + gt[1][1] + gt[2][1] + gt[3][1]) * 0.25;
            let ox = p[0] - cx;
            let oy = p[1] - cy;
            let n = (ox * ox + oy * oy).sqrt().max(1e-3);
            let start = [p[0] + ox / n * 0.32, p[1] + oy / n * 0.32];
            let tip = [p[0] - ox / n * 0.04, p[1] - oy / n * 0.04];
            draw_finger(&mut canvas, start, tip, rng.range(0.036, 0.052));
        }

        // Photometric effects: uneven lighting, hand/phone shadow across edge, warm tint, noise
        let gx = if spec.uneven_lighting { rng.range(-0.32, 0.32) } else { 0.0 };
        let gy = if spec.uneven_lighting { rng.range(-0.32, 0.32) } else { 0.0 };
        let sh_ang = rng.range(0.0, std::f32::consts::TAU);
        let (sh_nx, sh_ny) = (sh_ang.cos(), sh_ang.sin());
        let sh_off = rng.range(-0.18, 0.18);
        let sh_mult = rng.range(0.45, 0.65);
        let sh_soft = rng.range(0.025, 0.06);
        let tint = if spec.warm_light {
            [1.06f32, 0.96, 0.76]
        } else {
            [1.0, 1.0, 1.0]
        };

        let cw = canvas.width() as f32;
        let ch = canvas.height() as f32;
        for y in 0..canvas.height() {
            for x in 0..canvas.width() {
                let nx = x as f32 / cw - 0.5;
                let ny = y as f32 / ch - 0.5;
                let mut gain = (1.0 + gx * nx + gy * ny).clamp(0.55, 1.25);
                if spec.hand_shadow {
                    let sd = nx * sh_nx + ny * sh_ny - sh_off;
                    let s = ((sd / sh_soft) + 0.5).clamp(0.0, 1.0);
                    let smooth = s * s * (3.0 - 2.0 * s);
                    gain *= 1.0 - (1.0 - sh_mult) * smooth;
                }
                let p = canvas.get_pixel(x, y).0;
                let n0 = if spec.noise_sigma > 0.0 { rng.gauss() * spec.noise_sigma } else { 0.0 };
                let n1 = if spec.noise_sigma > 0.0 { rng.gauss() * spec.noise_sigma } else { 0.0 };
                let n2 = if spec.noise_sigma > 0.0 { rng.gauss() * spec.noise_sigma } else { 0.0 };
                canvas.put_pixel(
                    x,
                    y,
                    Rgb([
                        (p[0] as f32 * gain * tint[0] + n0).clamp(0.0, 255.0) as u8,
                        (p[1] as f32 * gain * tint[1] + n1).clamp(0.0, 255.0) as u8,
                        (p[2] as f32 * gain * tint[2] + n2).clamp(0.0, 255.0) as u8,
                    ]),
                );
            }
        }

        if spec.blur_sigma > 0.0 {
            canvas = gaussian_blur_rgb(&canvas, spec.blur_sigma);
        }

        if let Some(q) = spec.jpeg_quality {
            let mut buf = Vec::new();
            let mut enc = JpegEncoder::new_with_quality(&mut buf, q);
            enc.encode(canvas.as_raw(), canvas.width(), canvas.height(), ColorType::Rgb8.into())
                .expect("jpeg encode");
            canvas = image::load_from_memory(&buf).expect("jpeg decode").to_rgb8();
        }

        SynthesizedScene {
            image: canvas,
            gt,
            raw_quad: quad_raw,
            page_tex,
            base_rgb,
        }
    }

    fn synthesize_scene(spec: &SceneSpec, rng: &mut Rng) -> (RgbImage, PageQuad) {
        let s = synthesize_scene_ex(spec, rng);
        (s.image, s.gt)
    }

    /// Computes percentage of total page area occupied by printed content (text, tables, bands,
    /// callout boxes, stamps, signatures) that falls strictly outside `det_quad`.
    fn content_clipped_pct_of_page(
        det_quad: &PageQuad,
        raw_page_quad: &PageQuad,
        page_tex: &RgbImage,
        base_rgb: [f32; 3],
    ) -> f32 {
        let dst = [
            [raw_page_quad[0][0] as f64, raw_page_quad[0][1] as f64],
            [raw_page_quad[1][0] as f64, raw_page_quad[1][1] as f64],
            [raw_page_quad[2][0] as f64, raw_page_quad[2][1] as f64],
            [raw_page_quad[3][0] as f64, raw_page_quad[3][1] as f64],
        ];
        let h_fwd = compute_homography_f64([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], dst);
        let pw = page_tex.width();
        let ph = page_tex.height();
        const GRID: usize = 80;
        let mut clipped_pts = 0usize;
        let mut visible_page_pts = 0usize;
        for gy in 0..GRID {
            let v = (gy as f64 + 0.5) / GRID as f64;
            let py = ((v * ph as f64) as u32).min(ph - 1);
            for gx in 0..GRID {
                let u = (gx as f64 + 0.5) / GRID as f64;
                let (nx, ny) = apply_h(&h_fwd, u, v);
                if !(0.0..=1.0).contains(&nx) || !(0.0..=1.0).contains(&ny) {
                    continue;
                }
                visible_page_pts += 1;
                if point_in_quad(det_quad, nx as f32, ny as f32) {
                    continue;
                }
                let px = ((u * pw as f64) as u32).min(pw - 1);
                let p = page_tex.get_pixel(px, py).0;
                let max_diff = (p[0] as f32 - base_rgb[0])
                    .abs()
                    .max((p[1] as f32 - base_rgb[1]).abs())
                    .max((p[2] as f32 - base_rgb[2]).abs());
                if max_diff > 14.0 {
                    clipped_pts += 1;
                }
            }
        }
        if visible_page_pts == 0 {
            0.0
        } else {
            clipped_pts as f32 / visible_page_pts as f32 * 100.0
        }
    }

    /// Computes max corner distance as a percentage of image diagonal (best over cyclic CW shifts
    /// when near 45-degree branch cuts, exact index match otherwise).
    fn max_corner_error_pct(det: &PageQuad, gt: &PageQuad, w: u32, h: u32, allow_cyclic: bool) -> f32 {
        let wf = w as f32;
        let hf = h as f32;
        let diag = wf.hypot(hf).max(1.0);
        let shifts = if allow_cyclic { 4 } else { 1 };
        let mut best = f32::INFINITY;
        for shift in 0..shifts {
            let mut worst = 0.0f32;
            for i in 0..4 {
                let d = det[(i + shift) % 4];
                let g = gt[i];
                let dist = ((d[0] - g[0]) * wf).hypot((d[1] - g[1]) * hf);
                worst = worst.max(dist / diag * 100.0);
            }
            best = best.min(worst);
        }
        best
    }

    // ──────────────────────── Unit Tests: is_valid_quad ────────────────────────

    #[test]
    fn test_is_valid_quad_cases() {
        assert!(is_valid_quad(&FULL_FRAME_QUAD));
        assert!(is_valid_quad(&[[0.1, 0.1], [0.9, 0.15], [0.85, 0.9], [0.15, 0.85]]));
        // Rotated diamond
        assert!(is_valid_quad(&[[0.5, 0.1], [0.9, 0.5], [0.5, 0.9], [0.1, 0.5]]));
        // Counter-clockwise (mirrored) -> invalid
        assert!(!is_valid_quad(&[[0.1, 0.1], [0.1, 0.9], [0.9, 0.9], [0.9, 0.1]]));
        // Self-intersecting bowtie -> invalid
        assert!(!is_valid_quad(&[[0.1, 0.1], [0.9, 0.9], [0.9, 0.1], [0.1, 0.9]]));
        // Concave dart -> invalid
        assert!(!is_valid_quad(&[[0.1, 0.1], [0.9, 0.1], [0.5, 0.3], [0.5, 0.9]]));
        // Too small -> invalid
        assert!(!is_valid_quad(&[[0.5, 0.5], [0.505, 0.5], [0.505, 0.505], [0.5, 0.505]]));
        // Out of 0..=1 bounds -> invalid
        assert!(!is_valid_quad(&[[-0.01, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]));
        assert!(!is_valid_quad(&[[0.1, 0.1], [1.02, 0.1], [0.9, 0.9], [0.1, 0.9]]));
        // NaN / Inf -> invalid
        assert!(!is_valid_quad(&[[f32::NAN, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]));
        assert!(!is_valid_quad(&[[0.1, f32::INFINITY], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]]));
        // Collinear / triangle -> invalid
        assert!(!is_valid_quad(&[[0.1, 0.1], [0.5, 0.1], [0.9, 0.1], [0.5, 0.9]]));
    }

    // ──────────────────────── Unit Tests: Degenerate Inputs ────────────────────────

    #[test]
    fn test_detect_degenerate_images_never_panic() {
        let cases = [
            RgbImage::from_pixel(1, 1, Rgb([255, 255, 255])),
            RgbImage::from_pixel(2, 2, Rgb([0, 0, 0])),
            RgbImage::from_pixel(320, 240, Rgb([128, 128, 128])),
            RgbImage::from_pixel(320, 240, Rgb([255, 255, 255])),
            RgbImage::from_pixel(900, 12, Rgb([200, 180, 160])),
            RgbImage::from_pixel(12, 900, Rgb([60, 70, 80])),
        ];
        for img in &cases {
            let det = detect_page_quad(img);
            assert!(is_valid_quad(&det.quad));
            assert_eq!(det.quad, FULL_FRAME_QUAD);
            assert!(!det.confident);
        }
    }

    // ──────────────────────── Unit Tests: Full-Frame Flat Pages ────────────────────────

    #[test]
    fn test_detect_full_frame_scans_never_clip_borders_or_tables() {
        let mut rng = Rng::new(202_601);
        let styles = [
            PageStyle::StandardDocument,
            PageStyle::BorderAndTable,
            PageStyle::DarkEdgeBanner,
            PageStyle::TopBottomBands,
            PageStyle::ShadedTableAndCallout,
            PageStyle::ColoredPaper,
        ];
        for (i, &style) in styles.iter().enumerate() {
            for (w, h) in [(600u32, 840u32), (840, 600)] {
                let mut page = render_document_texture(w, h, style, &mut rng);
                // Add slight realistic scanner noise and JPEG compression on odd runs
                if i % 2 == 1 {
                    for p in page.pixels_mut() {
                        for ch in &mut p.0 {
                            let v = *ch as f32 + rng.gauss() * 2.5;
                            *ch = v.clamp(0.0, 255.0) as u8;
                        }
                    }
                    let mut buf = Vec::new();
                    let mut enc = JpegEncoder::new_with_quality(&mut buf, 75);
                    enc.encode(page.as_raw(), w, h, ColorType::Rgb8.into()).unwrap();
                    page = image::load_from_memory(&buf).unwrap().to_rgb8();
                }
                let det = detect_page_quad(&page);
                assert!(is_valid_quad(&det.quad), "invalid quad on full-frame style={style:?}");
                let err = max_corner_error_pct(&det.quad, &FULL_FRAME_QUAD, w, h, false);
                assert!(
                    err < 0.5,
                    "full-frame page style={style:?} ({w}x{h}) clipped inward: quad={:?}, err={err:.2}%",
                    det.quad
                );
            }
        }
    }

    // ──────────────────────── Unit Tests: Off-Frame Corner ────────────────────────

    #[test]
    fn test_detect_off_frame_corner_clamps_and_not_confident() {
        let mut rng = Rng::new(202_602);
        let spec = SceneSpec {
            width: 800,
            height: 600,
            bg: BgKind::DarkDesk,
            page_style: PageStyle::StandardDocument,
            scale: 0.92,
            pitch_deg: 12.0,
            yaw_deg: -8.0,
            roll_deg: 10.0,
            shift_x: 0.16,
            shift_y: 0.14,
            ..Default::default()
        };
        let (img, gt_unclamped) = synthesize_scene(&spec, &mut rng);
        assert!(
            gt_unclamped.iter().any(|p| p[0] < 0.0 || p[0] > 1.0 || p[1] < 0.0 || p[1] > 1.0),
            "test setup must push at least one corner outside frame"
        );
        let det = detect_page_quad(&img);
        assert!(is_valid_quad(&det.quad));
        assert!(!det.confident, "clipped off-frame page must have confident=false");
    }

    // ──────────────────────── Smoke Accuracy Tests (fast, runs in cargo test) ────────────────────────

    #[test]
    fn test_detect_smoke_high_contrast_and_challenging_scenes() {
        let mut rng = Rng::new(202_603);

        // 1. High-contrast clean scenes: must be very accurate (< 1% error)
        let high_contrast_specs = [
            SceneSpec {
                bg: BgKind::WoodDesk,
                pitch_deg: 18.0,
                yaw_deg: -12.0,
                roll_deg: 8.0,
                ..Default::default()
            },
            SceneSpec {
                bg: BgKind::DarkDesk,
                page_style: PageStyle::BorderAndTable,
                pitch_deg: -22.0,
                yaw_deg: 14.0,
                roll_deg: -16.0,
                ..Default::default()
            },
            SceneSpec {
                bg: BgKind::WoodDesk,
                page_style: PageStyle::ColoredPaper,
                pitch_deg: 12.0,
                yaw_deg: 18.0,
                roll_deg: 75.0,
                ..Default::default()
            },
            SceneSpec {
                bg: BgKind::DarkDesk,
                page_style: PageStyle::IdCard,
                page_aspect: 85.6 / 54.0,
                scale: 0.44,
                pitch_deg: 15.0,
                yaw_deg: -10.0,
                roll_deg: 22.0,
                ..Default::default()
            },
            SceneSpec {
                bg: BgKind::WoodDesk,
                page_style: PageStyle::DarkEdgeBanner,
                pitch_deg: 20.0,
                yaw_deg: 10.0,
                roll_deg: -5.0,
                warm_light: true,
                uneven_lighting: true,
                ..Default::default()
            },
            SceneSpec {
                width: 960,
                height: 720,
                bg: BgKind::DarkDesk,
                scale: 0.58,
                pitch_deg: 28.0,
                yaw_deg: -18.0,
                roll_deg: 145.0,
                blur_sigma: 0.9,
                noise_sigma: 7.0,
                jpeg_quality: Some(42),
                ..Default::default()
            },
        ];

        for (idx, spec) in high_contrast_specs.iter().enumerate() {
            let (img, gt) = synthesize_scene(spec, &mut rng);
            let det = detect_page_quad(&img);
            assert!(is_valid_quad(&det.quad), "hc[{idx}] invalid quad");
            let err = max_corner_error_pct(&det.quad, &gt, img.width(), img.height(), true);
            assert!(
                err < 1.0,
                "high-contrast case {idx} error {err:.2}% >= 1.0%: det={:?}, gt={:?}",
                det.quad,
                gt
            );
        }

        // 2. Hard scenes: white-on-white, checkered cloth, clutter, shadow, finger, folded corner, second sheet
        let hard_specs = [
            (
                "white_on_white",
                SceneSpec {
                    bg: BgKind::WhiteDesk,
                    pitch_deg: 14.0,
                    yaw_deg: -8.0,
                    roll_deg: 6.0,
                    ..Default::default()
                },
            ),
            (
                "checkered_cloth",
                SceneSpec {
                    bg: BgKind::CheckeredCloth,
                    pitch_deg: 16.0,
                    yaw_deg: 10.0,
                    roll_deg: -12.0,
                    ..Default::default()
                },
            ),
            (
                "cluttered_desk",
                SceneSpec {
                    bg: BgKind::ClutteredDesk,
                    pitch_deg: 12.0,
                    yaw_deg: -14.0,
                    roll_deg: 18.0,
                    ..Default::default()
                },
            ),
            (
                "hand_shadow",
                SceneSpec {
                    bg: BgKind::WoodDesk,
                    pitch_deg: 18.0,
                    yaw_deg: 8.0,
                    roll_deg: -7.0,
                    hand_shadow: true,
                    uneven_lighting: true,
                    ..Default::default()
                },
            ),
            (
                "finger_edge",
                SceneSpec {
                    bg: BgKind::DarkDesk,
                    pitch_deg: 15.0,
                    yaw_deg: -10.0,
                    roll_deg: 9.0,
                    finger_edge: true,
                    ..Default::default()
                },
            ),
            (
                "folded_corner",
                SceneSpec {
                    bg: BgKind::WoodDesk,
                    pitch_deg: 10.0,
                    yaw_deg: 12.0,
                    roll_deg: -8.0,
                    folded_corner: true,
                    ..Default::default()
                },
            ),
            (
                "second_sheet",
                SceneSpec {
                    bg: BgKind::DarkDesk,
                    pitch_deg: 14.0,
                    yaw_deg: -12.0,
                    roll_deg: 5.0,
                    second_sheet: true,
                    ..Default::default()
                },
            ),
        ];

        let mut pass_2pct = 0usize;
        for (name, spec) in &hard_specs {
            let (img, gt) = synthesize_scene(spec, &mut rng);
            let det = detect_page_quad(&img);
            assert!(is_valid_quad(&det.quad), "hard[{name}] invalid quad");
            let err = max_corner_error_pct(&det.quad, &gt, img.width(), img.height(), true);
            if err < 2.0 {
                pass_2pct += 1;
            }
            assert!(
                !(err > 3.0 && det.confident),
                "hard[{name}] false confident! err={err:.2}%, det={:?}, gt={:?}",
                det.quad,
                gt
            );
        }
        assert!(
            pass_2pct >= 6,
            "hard smoke cases under 2%: {pass_2pct}/{} (need >= 6/7)",
            hard_specs.len()
        );
    }

    // ──────────────────────── Bug 1 Tests: Never Clip Into Page Content ────────────────────────

    #[test]
    fn test_detect_bug1_no_inward_clipping_bands_shaded_rows_callouts() {
        let mut rng = Rng::new(202_631);
        // 1. Full-frame flat pages with dark top & bottom bands (varied colors/heights) must return FULL_FRAME_QUAD.
        for i in 0..6 {
            let (w, h) = if i % 2 == 0 { (640u32, 900u32) } else { (900, 640) };
            let (page, base) =
                render_document_texture_with_base(w, h, PageStyle::TopBottomBands, &mut rng);
            let det = detect_page_quad(&page);
            assert!(is_valid_quad(&det.quad));
            let clip = content_clipped_pct_of_page(&det.quad, &FULL_FRAME_QUAD, &page, base);
            let err = max_corner_error_pct(&det.quad, &FULL_FRAME_QUAD, w, h, false);
            assert!(
                err < 0.5 && clip < 0.1,
                "full-frame TopBottomBands[{i}] clipped: quad={:?}, err={err:.2}%, clip={clip:.2}%",
                det.quad
            );
        }

        // 2. Desk scenes with shaded table rows, light-tinted callout boxes, and top/bottom bands
        //    on white desk, wood desk, finger-on-corner, and two overlapping white sheets must NEVER
        //    clip > 1% of page content!
        let cases = [
            (
                "white_desk_shaded_table",
                SceneSpec {
                    bg: BgKind::WhiteDesk,
                    page_style: PageStyle::ShadedTableAndCallout,
                    pitch_deg: 12.0,
                    yaw_deg: -8.0,
                    roll_deg: 5.0,
                    uneven_lighting: true,
                    ..Default::default()
                },
            ),
            (
                "finger_corner_shaded_table",
                SceneSpec {
                    bg: BgKind::WoodDesk,
                    page_style: PageStyle::ShadedTableAndCallout,
                    pitch_deg: 14.0,
                    yaw_deg: 10.0,
                    roll_deg: -7.0,
                    finger_corner: true,
                    ..Default::default()
                },
            ),
            (
                "two_sheets_shaded_table",
                SceneSpec {
                    bg: BgKind::DarkDesk,
                    page_style: PageStyle::ShadedTableAndCallout,
                    pitch_deg: 10.0,
                    yaw_deg: -10.0,
                    roll_deg: 4.0,
                    second_sheet: true,
                    ..Default::default()
                },
            ),
            (
                "white_desk_top_bot_bands",
                SceneSpec {
                    bg: BgKind::WhiteDesk,
                    page_style: PageStyle::TopBottomBands,
                    pitch_deg: 16.0,
                    yaw_deg: 8.0,
                    roll_deg: -6.0,
                    ..Default::default()
                },
            ),
            (
                "wood_desk_top_bot_bands",
                SceneSpec {
                    bg: BgKind::WoodDesk,
                    page_style: PageStyle::TopBottomBands,
                    pitch_deg: 18.0,
                    yaw_deg: -12.0,
                    roll_deg: 9.0,
                    ..Default::default()
                },
            ),
        ];

        for (name, spec) in &cases {
            let scene = synthesize_scene_ex(spec, &mut rng);
            let det = detect_page_quad(&scene.image);
            assert!(is_valid_quad(&det.quad), "{name} invalid quad");
            let clip = content_clipped_pct_of_page(
                &det.quad,
                &scene.raw_quad,
                &scene.page_tex,
                scene.base_rgb,
            );
            assert!(
                clip <= 1.0,
                "{name} clipped {clip:.2}% of page content! det={:?}, gt={:?}",
                det.quad,
                scene.gt
            );
        }
    }

    // ──────────────────────── Bug 2 Tests: Checkered Tablecloth With Large Cream Cells ────────────────────────

    #[test]
    fn test_detect_bug2_checkered_cloth_cream_large() {
        let mut rng = Rng::new(202_632);
        let mut under_2 = 0usize;
        let total = 8usize;
        for i in 0..total {
            let mut spec = SceneSpec {
                width: 1024,
                height: 768,
                bg: BgKind::CheckeredClothCreamLarge,
                page_style: match i % 3 {
                    0 => PageStyle::StandardDocument,
                    1 => PageStyle::BorderAndTable,
                    _ => PageStyle::ShadedTableAndCallout,
                },
                scale: rng.range(0.56, 0.72),
                pitch_deg: rng.range(-18.0, 18.0),
                yaw_deg: rng.range(-15.0, 15.0),
                roll_deg: if i < 4 {
                    rng.range(-8.0, 8.0)
                } else {
                    rng.range(-28.0, 28.0)
                },
                shift_x: rng.range(-0.04, 0.04),
                shift_y: rng.range(-0.04, 0.04),
                uneven_lighting: i % 2 == 1,
                noise_sigma: 2.5,
                ..Default::default()
            };
            let mut gt_try = project_rect_quad(&spec);
            let mut tries = 0;
            while gt_try.iter().any(|p| p[0] < 0.04 || p[0] > 0.96 || p[1] < 0.04 || p[1] > 0.96)
                && tries < 6
            {
                spec.scale *= 0.88;
                gt_try = project_rect_quad(&spec);
                tries += 1;
            }
            let scene = synthesize_scene_ex(&spec, &mut rng);
            let det = detect_page_quad(&scene.image);
            assert!(is_valid_quad(&det.quad), "checkered[{i}] invalid quad");
            let err = max_corner_error_pct(
                &det.quad,
                &scene.gt,
                scene.image.width(),
                scene.image.height(),
                true,
            );
            let clip = content_clipped_pct_of_page(
                &det.quad,
                &scene.raw_quad,
                &scene.page_tex,
                scene.base_rgb,
            );
            if err < 2.0 {
                under_2 += 1;
            }
            assert!(
                !(err > 3.0 && det.confident),
                "checkered[{i}] false confident! err={err:.2}%"
            );
            assert!(
                clip <= 1.0,
                "checkered[{i}] clipped content {clip:.2}% > 1.0%"
            );
        }
        assert!(
            under_2 >= 7,
            "bug2 checkered cream-large under 2%: {under_2}/{total} (need >= 7/{total})"
        );
    }

    // ──────────────────────── Bug 3 Tests: Printed Border Frame on White Desk With Shadow ────────────────────────

    #[test]
    fn test_detect_bug3_printed_border_on_white_desk_with_shadow() {
        let mut rng = Rng::new(202_633);

        // 1. Full-frame flat scans with tight 2-5% printed borders must return FULL_FRAME_QUAD.
        for i in 0..2 {
            let (w, h) = if i == 0 { (640u32, 900u32) } else { (900, 640) };
            let (page, base) =
                render_document_texture_with_base(w, h, PageStyle::TightPrintedBorder, &mut rng);
            let det = detect_page_quad(&page);
            assert!(is_valid_quad(&det.quad));
            let err = max_corner_error_pct(&det.quad, &FULL_FRAME_QUAD, w, h, false);
            let clip = content_clipped_pct_of_page(&det.quad, &FULL_FRAME_QUAD, &page, base);
            assert!(
                err < 0.5 && clip < 0.1,
                "full-frame TightPrintedBorder[{i}] clipped to printed border: err={err:.2}%, clip={clip:.2}%, quad={:?}",
                det.quad
            );
        }

        // 2. White paper with tight 2-5% printed border on white/light-gray desk + crossing shadow:
        //    no accuracy quota here; if it snaps to the printed border it must report
        //    `confident = false`, and no image with error > 3% may report `confident = true`.
        let total = 8usize;
        for i in 0..total {
            let mut spec = SceneSpec {
                width: 1024,
                height: 768,
                bg: BgKind::WhiteDesk,
                page_style: PageStyle::TightPrintedBorder,
                scale: rng.range(0.58, 0.74),
                pitch_deg: rng.range(-18.0, 18.0),
                yaw_deg: rng.range(-14.0, 14.0),
                roll_deg: rng.range(-18.0, 18.0),
                shift_x: rng.range(-0.04, 0.04),
                shift_y: rng.range(-0.04, 0.04),
                hand_shadow: true,
                uneven_lighting: i % 2 == 1,
                noise_sigma: 2.5,
                ..Default::default()
            };
            let mut gt_try = project_rect_quad(&spec);
            let mut tries = 0;
            while gt_try.iter().any(|p| p[0] < 0.04 || p[0] > 0.96 || p[1] < 0.04 || p[1] > 0.96)
                && tries < 6
            {
                spec.scale *= 0.88;
                gt_try = project_rect_quad(&spec);
                tries += 1;
            }
            let scene = synthesize_scene_ex(&spec, &mut rng);
            let det = detect_page_quad(&scene.image);
            assert!(is_valid_quad(&det.quad), "bug3[{i}] invalid quad");
            let err = max_corner_error_pct(
                &det.quad,
                &scene.gt,
                scene.image.width(),
                scene.image.height(),
                true,
            );
            let clip = content_clipped_pct_of_page(
                &det.quad,
                &scene.raw_quad,
                &scene.page_tex,
                scene.base_rgb,
            );
            // If all detected corners lie strictly inside the true sheet (snapped onto printed border),
            // `confident` must be false.
            let snapped_inside_printed_border = err > 1.0
                && det.quad.iter().all(|&p| point_in_quad(&scene.gt, p[0], p[1]));
            assert!(
                !(snapped_inside_printed_border && det.confident),
                "bug3[{i}] snapped to printed border with confident=true! err={err:.2}%"
            );
            assert!(
                !(err > 3.0 && det.confident),
                "bug3[{i}] false confident! err={err:.2}%"
            );
            assert!(
                clip <= 1.0,
                "bug3[{i}] clipped content {clip:.2}% > 1.0%"
            );
        }
    }

    // ──────────────────────── Overlapping White Sheets With Thin Shadow Seam ────────────────────────

    /// Composites a sheet with a realistic soft dark crevice seam right outside its edges
    /// (simulating stacked white paper sheets with a 2..6 px soft shadow seam at 12 MP).
    fn composite_page_with_thin_seam(
        canvas: &mut RgbImage,
        page_tex: &RgbImage,
        quad: &PageQuad,
        seam_width_12mp_px: f32,
        seam_darkness: f32,
    ) {
        let cw = canvas.width();
        let ch = canvas.height();
        let pw = page_tex.width() as f64;
        let ph = page_tex.height() as f64;

        let dst_px = [
            [quad[0][0] as f64 * cw as f64, quad[0][1] as f64 * ch as f64],
            [quad[1][0] as f64 * cw as f64, quad[1][1] as f64 * ch as f64],
            [quad[2][0] as f64 * cw as f64, quad[2][1] as f64 * ch as f64],
            [quad[3][0] as f64 * cw as f64, quad[3][1] as f64 * ch as f64],
        ];
        let h_inv = compute_homography_f64(dst_px, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);

        // Precompute outward edge normals in pixel space for exact pixel distance to the quad boundary.
        let mut edge_p0 = [[0.0f32; 2]; 4];
        let mut edge_n = [[0.0f32; 2]; 4];
        for e in 0..4 {
            let a = [dst_px[e][0] as f32, dst_px[e][1] as f32];
            let b = [dst_px[(e + 1) % 4][0] as f32, dst_px[(e + 1) % 4][1] as f32];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let len = dx.hypot(dy).max(1e-4);
            edge_p0[e] = a;
            edge_n[e] = [dy / len, -dx / len];
        }

        // Scale the 12 MP (4000 px long side) seam width proportionally to canvas resolution.
        let seam_px = (seam_width_12mp_px * (cw.max(ch) as f32 / 4000.0)).max(0.75);
        let max_seam_d = seam_px * 2.4;

        for y in 0..ch {
            let py = y as f32 + 0.5;
            for x in 0..cw {
                let px = x as f32 + 0.5;
                let (u_raw, v_raw) = apply_h(&h_inv, px as f64, py as f64);
                let u = u_raw as f32;
                let v = v_raw as f32;

                if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
                    let col = sample_bilinear(page_tex, (u * pw as f32) - 0.5, (v * ph as f32) - 0.5);
                    let edge_dist = u.min(1.0 - u).min(v).min(1.0 - v);
                    let alpha = (edge_dist * cw.min(ch) as f32 * 0.8).clamp(0.0, 1.0);
                    let bg = canvas.get_pixel(x, y).0;
                    canvas.put_pixel(
                        x,
                        y,
                        Rgb([
                            (col[0] * alpha + bg[0] as f32 * (1.0 - alpha)) as u8,
                            (col[1] * alpha + bg[1] as f32 * (1.0 - alpha)) as u8,
                            (col[2] * alpha + bg[2] as f32 * (1.0 - alpha)) as u8,
                        ]),
                    );
                } else {
                    // Exact positive signed distance outside the convex CW quad.
                    let mut out_d = 0.0f32;
                    for e in 0..4 {
                        let d = (px - edge_p0[e][0]) * edge_n[e][0]
                            + (py - edge_p0[e][1]) * edge_n[e][1];
                        if d > out_d {
                            out_d = d;
                        }
                    }
                    if out_d > 0.0 && out_d <= max_seam_d {
                        let r = out_d / seam_px;
                        let falloff = (-0.5 * r * r).exp();
                        let factor = 1.0 - seam_darkness * falloff;
                        let bg = canvas.get_pixel(x, y).0;
                        canvas.put_pixel(
                            x,
                            y,
                            Rgb([
                                (bg[0] as f32 * factor).clamp(0.0, 255.0) as u8,
                                (bg[1] as f32 * factor).clamp(0.0, 255.0) as u8,
                                (bg[2] as f32 * factor).clamp(0.0, 255.0) as u8,
                            ]),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_detect_two_overlapping_white_sheets_thin_seam() {
        let mut rng = Rng::new(202_641);
        let total = 8usize;
        let mut under_2 = 0usize;

        for i in 0..total {
            let mut spec = SceneSpec {
                width: 1600,
                height: 1200,
                bg: if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::WhiteDesk },
                page_style: match i % 3 {
                    0 => PageStyle::StandardDocument,
                    1 => PageStyle::ShadedTableAndCallout,
                    _ => PageStyle::StandardDocument,
                },
                scale: rng.range(0.56, 0.66),
                pitch_deg: rng.range(-18.0, 18.0),
                yaw_deg: rng.range(-14.0, 14.0),
                roll_deg: rng.range(-18.0, 18.0),
                shift_x: rng.range(-0.03, 0.03),
                shift_y: rng.range(-0.03, 0.03),
                noise_sigma: 2.5,
                ..Default::default()
            };
            let mut gt_try = project_rect_quad(&spec);
            let mut tries = 0;
            while gt_try.iter().any(|p| p[0] < 0.10 || p[0] > 0.90 || p[1] < 0.10 || p[1] > 0.90)
                && tries < 6
            {
                spec.scale *= 0.88;
                gt_try = project_rect_quad(&spec);
                tries += 1;
            }

            let mut canvas = render_background(spec.width, spec.height, spec.bg, &mut rng);

            // Top white sheet texture (underlying sheet is subtly ~5..9 luma dimmer in shade,
            // still matching white paper closely enough that over-aggressive printed-line filters
            // misclassify the shadow seam between the two sheets as printed ink).
            let quad_raw = project_rect_quad(&spec);
            let (tex_top, top_base) =
                render_document_texture_with_base(500, 700, spec.page_style, &mut rng);

            // Bottom white sheet slightly shifted & rotated, peeking out ~6..10% along two sides.
            let mut spec_bot = spec.clone();
            let sx_sign = if i % 2 == 0 { 1.0 } else { -1.0 };
            let sy_sign = if (i / 2) % 2 == 0 { 1.0 } else { -1.0 };
            spec_bot.shift_x += rng.range(0.042, 0.068) * sx_sign;
            spec_bot.shift_y += rng.range(0.052, 0.080) * sy_sign;
            spec_bot.roll_deg += rng.range(3.0, 7.5) * if i % 3 == 0 { 1.0 } else { -1.0 };
            let q_bot = project_rect_quad(&spec_bot);
            let dim = rng.range(7.0, 10.0);
            let tex_bot = RgbImage::from_fn(500, 700, |x, y| {
                let g = (((x.wrapping_mul(31) ^ y.wrapping_mul(73)) & 15) as f32 - 7.5) * 0.25;
                Rgb([
                    (top_base[0] - dim + g).clamp(0.0, 255.0) as u8,
                    (top_base[1] - dim + g).clamp(0.0, 255.0) as u8,
                    (top_base[2] - dim + g).clamp(0.0, 255.0) as u8,
                ])
            });
            composite_page(&mut canvas, &tex_bot, &q_bot, true, false, None, &mut rng);

            // Top white sheet with a realistic soft dark crevice seam (3..6 px on 12 MP).
            let seam_w_12mp = rng.range(3.5, 6.0);
            let seam_dark = rng.range(0.40, 0.55);
            composite_page_with_thin_seam(&mut canvas, &tex_top, &quad_raw, seam_w_12mp, seam_dark);

            // Mild realistic camera noise
            for p in canvas.pixels_mut() {
                for ch in &mut p.0 {
                    let v = *ch as f32 + rng.gauss() * spec.noise_sigma;
                    *ch = v.clamp(0.0, 255.0) as u8;
                }
            }

            let gt = canonicalize_quad_for_test(quad_raw);
            let det = detect_page_quad(&canvas);
            assert!(is_valid_quad(&det.quad), "overlap_seam[{i}] invalid quad");
            let err = max_corner_error_pct(
                &det.quad,
                &gt,
                canvas.width(),
                canvas.height(),
                true,
            );
            if err < 2.0 {
                under_2 += 1;
            }
            assert!(
                !(err > 3.0 && det.confident),
                "overlap_seam[{i}] false confident! err={err:.2}%"
            );
        }
        assert!(
            under_2 >= 6,
            "two overlapping white sheets with thin seam under 2%: {under_2}/{total} (need >= 6/{total})"
        );
    }

    // ──────────────────────── Large Benchmark Suite (600+ images, #[ignore], run in release) ────────────────────────

    #[test]
    #[ignore]
    fn bench_detect_page_quad_large_suite() {
        let mut rng = Rng::new(20_260_909);

        #[derive(Clone, Copy)]
        struct CatSpec {
            name: &'static str,
            count: usize,
            is_high_contrast: bool,
            is_hard_group: bool,
            is_full_frame: bool,
        }

        let categories = [
            CatSpec { name: "wood_desk_clean", count: 50, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "dark_desk_clean", count: 50, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "tilted_35deg_any_rot", count: 50, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "colored_paper", count: 40, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "dark_banner_and_table", count: 40, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "small_id_card_15pct", count: 40, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "compressed_1280_noisy_blur", count: 40, is_high_contrast: true, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "lighting_warm_shadow", count: 40, is_high_contrast: false, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "checkered_cloth", count: 40, is_high_contrast: false, is_hard_group: true, is_full_frame: false },
            CatSpec { name: "cluttered_desk", count: 40, is_high_contrast: false, is_hard_group: true, is_full_frame: false },
            CatSpec { name: "white_on_white_desk", count: 50, is_high_contrast: false, is_hard_group: true, is_full_frame: false },
            CatSpec { name: "finger_occlusion", count: 40, is_high_contrast: false, is_hard_group: true, is_full_frame: false },
            CatSpec { name: "folded_corner_curved", count: 40, is_high_contrast: false, is_hard_group: true, is_full_frame: false },
            CatSpec { name: "second_sheet_overlap", count: 40, is_high_contrast: false, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "shaded_table_and_callout", count: 40, is_high_contrast: false, is_hard_group: false, is_full_frame: false },
            CatSpec { name: "full_frame_scans_tables", count: 40, is_high_contrast: false, is_hard_group: false, is_full_frame: true },
            CatSpec { name: "full_frame_top_bot_bands", count: 40, is_high_contrast: false, is_hard_group: false, is_full_frame: true },
            CatSpec { name: "checkered_cloth_cream_large", count: 40, is_high_contrast: false, is_hard_group: true, is_full_frame: false },
            CatSpec { name: "white_desk_printed_border_shadow", count: 40, is_high_contrast: false, is_hard_group: false, is_full_frame: false },
        ];

        let mut hc_total = 0usize;
        let mut hc_under_1 = 0usize;
        let mut hard_total = 0usize;
        let mut hard_under_2 = 0usize;
        let mut total_imgs = 0usize;
        let mut false_confident = 0usize;
        let mut full_frame_clipped = 0usize;
        let mut total_content_clipped = 0usize;
        let mut total_detect_ms = 0.0f64;

        println!(
            "{:<28} | {:>5} | {:>7} | {:>7} | {:>7} | {:>6} | {:>6} | {:>6}",
            "Category", "N", "<1%", "<2%", "Med%", "Max%", "FConf", "Clip%"
        );
        println!("{}", "-".repeat(92));

        for cat in &categories {
            let mut errs = Vec::with_capacity(cat.count);
            let mut u1 = 0usize;
            let mut u2 = 0usize;
            let mut fc = 0usize;
            let mut clipped_cnt = 0usize;

            for i in 0..cat.count {
                if cat.is_full_frame {
                    let w = if i % 2 == 0 { 900 } else { 1200 };
                    let h = if i % 2 == 0 { 1260 } else { 860 };
                    let style = if cat.name == "full_frame_top_bot_bands" {
                        PageStyle::TopBottomBands
                    } else {
                        match i % 4 {
                            0 => PageStyle::BorderAndTable,
                            1 => PageStyle::StandardDocument,
                            2 => PageStyle::DarkEdgeBanner,
                            _ => PageStyle::ColoredPaper,
                        }
                    };
                    let (mut img, base_rgb) =
                        render_document_texture_with_base(w, h, style, &mut rng);
                    let page_ref = img.clone();
                    if i % 3 == 0 {
                        let mut buf = Vec::new();
                        let mut enc = JpegEncoder::new_with_quality(&mut buf, 72);
                        enc.encode(img.as_raw(), w, h, ColorType::Rgb8.into()).unwrap();
                        img = image::load_from_memory(&buf).unwrap().to_rgb8();
                    }
                    let t0 = std::time::Instant::now();
                    let det = detect_page_quad(&img);
                    total_detect_ms += t0.elapsed().as_secs_f64() * 1000.0;
                    assert!(is_valid_quad(&det.quad));
                    let err = max_corner_error_pct(&det.quad, &FULL_FRAME_QUAD, w, h, false);
                    let clip_pct =
                        content_clipped_pct_of_page(&det.quad, &FULL_FRAME_QUAD, &page_ref, base_rgb);
                    if err >= 0.5 || clip_pct > 1.0 {
                        full_frame_clipped += 1;
                    }
                    if clip_pct > 1.0 {
                        clipped_cnt += 1;
                        total_content_clipped += 1;
                    }
                    if err < 1.0 { u1 += 1; }
                    if err < 2.0 { u2 += 1; }
                    if err > 3.0 && det.confident { fc += 1; }
                    errs.push(err);
                    total_imgs += 1;
                    continue;
                }

                let mut spec = SceneSpec {
                    width: 1024,
                    height: 768,
                    scale: rng.range(0.58, 0.78),
                    pitch_deg: rng.range(-24.0, 24.0),
                    yaw_deg: rng.range(-20.0, 20.0),
                    roll_deg: rng.range(-30.0, 30.0),
                    focal_mult: rng.range(0.85, 1.25),
                    shift_x: rng.range(-0.05, 0.05),
                    shift_y: rng.range(-0.05, 0.05),
                    noise_sigma: rng.range(1.5, 4.0),
                    ..Default::default()
                };

                match cat.name {
                    "wood_desk_clean" => {
                        spec.bg = BgKind::WoodDesk;
                        spec.page_style = if i % 2 == 0 { PageStyle::StandardDocument } else { PageStyle::BorderAndTable };
                    }
                    "dark_desk_clean" => {
                        spec.bg = BgKind::DarkDesk;
                        spec.page_style = if i % 2 == 0 { PageStyle::StandardDocument } else { PageStyle::BorderAndTable };
                    }
                    "tilted_35deg_any_rot" => {
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.pitch_deg = rng.range(20.0, 34.0) * if i % 2 == 0 { 1.0 } else { -1.0 };
                        spec.yaw_deg = rng.range(-24.0, 24.0);
                        spec.roll_deg = rng.range(0.0, 360.0);
                        spec.scale = rng.range(0.54, 0.68);
                    }
                    "colored_paper" => {
                        spec.bg = match i % 3 {
                            0 => BgKind::DarkDesk,
                            1 => BgKind::WoodDesk,
                            _ => BgKind::WhiteDesk,
                        };
                        spec.page_style = PageStyle::ColoredPaper;
                    }
                    "dark_banner_and_table" => {
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.page_style = if i % 2 == 0 { PageStyle::DarkEdgeBanner } else { PageStyle::BorderAndTable };
                    }
                    "small_id_card_15pct" => {
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.page_style = PageStyle::IdCard;
                        spec.page_aspect = 85.6 / 54.0;
                        spec.scale = rng.range(0.41, 0.54); // ~15-24% frame area
                        spec.roll_deg = rng.range(-40.0, 40.0);
                    }
                    "compressed_1280_noisy_blur" => {
                        spec.width = 1280;
                        spec.height = 960;
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.blur_sigma = rng.range(0.6, 1.2);
                        spec.noise_sigma = rng.range(5.0, 9.0);
                        spec.jpeg_quality = Some(rng.range_u32(32, 52) as u8);
                    }
                    "lighting_warm_shadow" => {
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.uneven_lighting = true;
                        spec.warm_light = i % 2 == 0;
                        spec.hand_shadow = true;
                    }
                    "checkered_cloth" => {
                        spec.bg = BgKind::CheckeredCloth;
                    }
                    "checkered_cloth_cream_large" => {
                        spec.bg = BgKind::CheckeredClothCreamLarge;
                        spec.page_style = match i % 3 {
                            0 => PageStyle::StandardDocument,
                            1 => PageStyle::BorderAndTable,
                            _ => PageStyle::ShadedTableAndCallout,
                        };
                        spec.uneven_lighting = i % 3 == 1;
                    }
                    "white_desk_printed_border_shadow" => {
                        spec.bg = BgKind::WhiteDesk;
                        spec.page_style = if i % 4 == 0 {
                            PageStyle::BorderAndTable
                        } else {
                            PageStyle::TightPrintedBorder
                        };
                        spec.hand_shadow = true;
                        spec.uneven_lighting = i % 2 == 0;
                    }
                    "cluttered_desk" => {
                        spec.bg = BgKind::ClutteredDesk;
                    }
                    "white_on_white_desk" => {
                        spec.bg = BgKind::WhiteDesk;
                        spec.page_style = if i % 3 == 0 { PageStyle::BorderAndTable } else { PageStyle::StandardDocument };
                        spec.uneven_lighting = i % 2 == 0;
                    }
                    "finger_occlusion" => {
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.finger_edge = i % 2 == 0;
                        spec.finger_corner = i % 2 == 1;
                    }
                    "folded_corner_curved" => {
                        spec.bg = if i % 2 == 0 { BgKind::WoodDesk } else { BgKind::DarkDesk };
                        spec.folded_corner = i % 3 != 0;
                        spec.curved_edges = i % 2 == 0;
                    }
                    "second_sheet_overlap" => {
                        spec.bg = if i % 2 == 0 { BgKind::DarkDesk } else { BgKind::WoodDesk };
                        spec.page_style = if i % 3 == 0 {
                            PageStyle::ShadedTableAndCallout
                        } else {
                            PageStyle::StandardDocument
                        };
                        spec.second_sheet = true;
                    }
                    "shaded_table_and_callout" => {
                        spec.page_style = if i % 4 == 0 {
                            PageStyle::TopBottomBands
                        } else {
                            PageStyle::ShadedTableAndCallout
                        };
                        spec.bg = match i % 4 {
                            0 => BgKind::WhiteDesk,
                            1 => BgKind::WoodDesk,
                            2 => BgKind::DarkDesk,
                            _ => BgKind::WhiteDesk,
                        };
                        spec.uneven_lighting = i % 2 == 0;
                        spec.finger_corner = i % 5 == 1;
                        spec.hand_shadow = i % 5 == 2;
                    }
                    _ => unreachable!(),
                }

                // Ensure synthetic GT corners stay inside frame for visible-4-corners accuracy evaluation
                let mut gt_try = project_rect_quad(&spec);
                let mut tries = 0;
                while gt_try.iter().any(|p| p[0] < 0.03 || p[0] > 0.97 || p[1] < 0.03 || p[1] > 0.97) && tries < 6 {
                    spec.scale *= 0.88;
                    spec.shift_x *= 0.5;
                    spec.shift_y *= 0.5;
                    gt_try = project_rect_quad(&spec);
                    tries += 1;
                }

                let scene = synthesize_scene_ex(&spec, &mut rng);
                let t0 = std::time::Instant::now();
                let det = detect_page_quad(&scene.image);
                total_detect_ms += t0.elapsed().as_secs_f64() * 1000.0;
                assert!(is_valid_quad(&det.quad));
                let err = max_corner_error_pct(
                    &det.quad,
                    &scene.gt,
                    scene.image.width(),
                    scene.image.height(),
                    true,
                );
                let clip_pct = content_clipped_pct_of_page(
                    &det.quad,
                    &scene.raw_quad,
                    &scene.page_tex,
                    scene.base_rgb,
                );
                if clip_pct > 1.0 {
                    clipped_cnt += 1;
                    total_content_clipped += 1;
                }
                if err < 1.0 { u1 += 1; }
                if err < 2.0 { u2 += 1; }
                if err > 3.0 && det.confident { fc += 1; }
                errs.push(err);
                total_imgs += 1;
            }

            if cat.is_high_contrast {
                hc_total += cat.count;
                hc_under_1 += u1;
            }
            if cat.is_hard_group {
                hard_total += cat.count;
                hard_under_2 += u2;
            }
            false_confident += fc;

            errs.sort_by(|a, b| a.total_cmp(b));
            let med = errs[errs.len() / 2];
            let max_e = *errs.last().unwrap_or(&0.0);
            let u2_pct = u2 as f32 / cat.count as f32 * 100.0;
            println!(
                "{:<28} | {:>5} | {:>6.1}% | {:>6.1}% | {:>6.2}% | {:>5.2}% | {:>6} | {:>5.1}%",
                cat.name,
                cat.count,
                u1 as f32 / cat.count as f32 * 100.0,
                u2_pct,
                med,
                max_e,
                fc,
                clipped_cnt as f32 / cat.count as f32 * 100.0
            );
            if cat.name == "checkered_cloth" || cat.name == "checkered_cloth_cream_large" {
                assert!(
                    u2_pct >= 80.0,
                    "{} under-2% rate {u2_pct:.1}% < 80.0%",
                    cat.name
                );
            }
            if cat.name == "white_desk_printed_border_shadow" {
                assert_eq!(
                    fc, 0,
                    "white_desk_printed_border_shadow must have 0 false-confident detections (>3%)"
                );
            }
        }

        let hc_pct = hc_under_1 as f32 / hc_total as f32 * 100.0;
        let hard_pct = hard_under_2 as f32 / hard_total as f32 * 100.0;
        let fc_pct = false_confident as f32 / total_imgs as f32 * 100.0;
        let clip_total_pct = total_content_clipped as f32 / total_imgs as f32 * 100.0;
        println!("{}", "-".repeat(92));
        println!(
            "SUMMARY: high_contrast <1% = {hc_under_1}/{hc_total} ({hc_pct:.2}%), hard <2% = {hard_under_2}/{hard_total} ({hard_pct:.2}%), false_conf = {false_confident}/{total_imgs} ({fc_pct:.2}%), content_clip = {total_content_clipped}/{total_imgs} ({clip_total_pct:.2}%), full_frame_clipped = {full_frame_clipped}, avg_detect = {:.1} ms/img",
            total_detect_ms / total_imgs.max(1) as f64
        );

        assert_eq!(full_frame_clipped, 0, "full-frame scans must never be clipped");
        assert!(clip_total_pct <= 1.0, "content clipping rate {clip_total_pct:.2}% > 1.0%");
        assert!(hc_pct >= 97.0, "high-contrast <1% rate {hc_pct:.2}% < 97.0%");
        assert!(hard_pct >= 85.0, "hard cases <2% rate {hard_pct:.2}% < 85.0%");
        assert!(fc_pct <= 1.0, "false-confident rate {fc_pct:.2}% > 1.0%");
    }

    #[test]
    #[ignore]
    fn bench_detect_page_quad_12mp_speed() {
        let mut rng = Rng::new(202_612);
        let spec = SceneSpec {
            width: 4000,
            height: 3000,
            bg: BgKind::WoodDesk,
            page_style: PageStyle::BorderAndTable,
            scale: 0.62,
            pitch_deg: 20.0,
            yaw_deg: -14.0,
            roll_deg: 11.0,
            uneven_lighting: true,
            ..Default::default()
        };
        let (img, gt) = synthesize_scene(&spec, &mut rng);
        // Warm up thread pool
        let _ = detect_page_quad(&img);
        let mut times = Vec::new();
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            let det = detect_page_quad(&img);
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            times.push(ms);
            let err = max_corner_error_pct(&det.quad, &gt, img.width(), img.height(), true);
            println!(
                "12MP run: {ms:.1} ms, err={err:.2}%, conf={}, det={:?}, gt={:?}",
                det.confident, det.quad, gt
            );
            assert!(err < 1.0, "12MP accuracy err={err:.2}%");
        }
        times.sort_by(|a, b| a.total_cmp(b));
        let med = times[times.len() / 2];
        println!("12MP (4000x3000) detect_page_quad median = {med:.1} ms (runs={times:.1?})");
        assert!(med < 300.0, "12MP detect_page_quad {med:.1} ms >= 300 ms");
    }

    // ──────────────────────── Unit Tests: rectify_page ────────────────────────

    #[test]
    fn test_rectify_invalid_quads_and_empty_image_return_error() {
        let img = RgbImage::from_pixel(400, 300, Rgb([240, 240, 240]));
        let bad_quads: [PageQuad; 7] = [
            // Self-intersecting bowtie
            [[0.1, 0.1], [0.9, 0.9], [0.9, 0.1], [0.1, 0.9]],
            // Concave dart
            [[0.1, 0.1], [0.9, 0.1], [0.5, 0.3], [0.5, 0.9]],
            // Counter-clockwise
            [[0.1, 0.1], [0.1, 0.9], [0.9, 0.9], [0.9, 0.1]],
            // Too small
            [[0.5, 0.5], [0.503, 0.5], [0.503, 0.503], [0.5, 0.503]],
            // NaN
            [[f32::NAN, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]],
            // Out of bounds
            [[-0.05, 0.1], [0.9, 0.1], [0.9, 0.9], [0.1, 0.9]],
            [[0.1, 0.1], [1.05, 0.1], [0.9, 0.9], [0.1, 0.9]],
        ];
        for (i, q) in bad_quads.iter().enumerate() {
            assert!(
                rectify_page(&img, q).is_err(),
                "bad quad {i} should return Err"
            );
        }
        let empty = RgbImage::new(0, 0);
        assert!(rectify_page(&empty, &FULL_FRAME_QUAD).is_err());
    }

    #[test]
    fn test_rectify_full_frame_preserves_image_without_resampling() {
        // 200-dpi A4 scan (1654 x 2339): inside [150, 300] dpi, full-frame quad must return exact pixels!
        let w = 1654u32;
        let h = 2339u32;
        let img = RgbImage::from_fn(w, h, |x, y| {
            // Sharp 1-px checkerboard pattern that ANY resampling would visibly blur.
            let v = if ((x + y) & 1) == 0 { 250 } else { 30 };
            Rgb([v, (x & 255) as u8, (y & 255) as u8])
        });
        let rect = rectify_page(&img, &FULL_FRAME_QUAD).expect("full frame rectify");
        assert_eq!(rect.image.width(), w);
        assert_eq!(rect.image.height(), h);
        assert_eq!(rect.image.as_raw(), img.as_raw(), "full-frame image must not be blurred");
        assert!((rect.dpi - 200.0).abs() < 1.5, "expected ~200 dpi, got {}", rect.dpi);
        let expect_w = rect.width_pt * rect.dpi / 72.0;
        let expect_h = rect.height_pt * rect.dpi / 72.0;
        assert!((expect_w - rect.image.width() as f32).abs() <= 1.0);
        assert!((expect_h - rect.image.height() as f32).abs() <= 1.0);

        // Low-res full-frame (e.g. 600x848, ~72 dpi) must upscale cleanly to 150 dpi.
        let low = RgbImage::from_pixel(600, 848, Rgb([240, 240, 240]));
        let low_rect = rectify_page(&low, &FULL_FRAME_QUAD).expect("low-res full frame");
        assert!((low_rect.dpi - 150.0).abs() < 0.5);
        assert!((low_rect.image.width() as i32 - 1240).abs() <= 2);
        assert!((low_rect.image.height() as i32 - 1754).abs() <= 2);

        // High-res full-frame (3500x4950, ~423 dpi) must downscale to <= 300 dpi.
        let high = RgbImage::from_pixel(3500, 4950, Rgb([240, 240, 240]));
        let high_rect = rectify_page(&high, &FULL_FRAME_QUAD).expect("high-res full frame");
        assert!((high_rect.dpi - 300.0).abs() < 0.5);
        assert!((high_rect.image.width() as i32 - 2480).abs() <= 2);
        assert!((high_rect.image.height() as i32 - 3508).abs() <= 2);
    }

    #[test]
    fn test_rectify_a4_aspect_from_multi_direction_perspective_and_degenerate_fallbacks() {
        const A4_W: f32 = 595.2756;
        const A4_H: f32 = 841.8898;

        // 1. Portrait A4 under various 3D perspective tilts (both multi-axis & degenerate single-axis/flat)
        let poses = [
            // Multi-axis steep perspective (30 deg pitch + 20 deg yaw + roll)
            (28.0f32, -18.0f32, 12.0f32, 1.0f32),
            (-26.0, 22.0, -15.0, 0.85),
            (32.0, 16.0, 25.0, 1.25),
            // Pure single-axis pitch tilt (degenerate 1 vanishing point!)
            (30.0, 0.0, 0.0, 0.95),
            // Pure single-axis yaw tilt (degenerate 1 vanishing point!)
            (0.0, 28.0, 0.0, 0.95),
            // Fronto-parallel flat + pure 2D rotation (degenerate 0 vanishing points!)
            (0.0, 0.0, 0.0, 1.0),
            (0.0, 0.0, 23.0, 1.0),
        ];

        let dummy = RgbImage::from_pixel(1600, 1200, Rgb([235, 235, 235]));
        for &(pitch, yaw, roll, fmult) in &poses {
            let spec = SceneSpec {
                width: 1600,
                height: 1200,
                page_aspect: 210.0 / 297.0,
                scale: 0.62,
                pitch_deg: pitch,
                yaw_deg: yaw,
                roll_deg: roll,
                focal_mult: fmult,
                ..Default::default()
            };
            let q = canonicalize_quad_for_test(project_rect_quad(&spec));
            let res = rectify_page(&dummy, &q).expect("rectify portrait A4");
            assert!(
                (res.width_pt - A4_W).abs() < 0.2 && (res.height_pt - A4_H).abs() < 0.2,
                "pose=({pitch},{yaw},{roll},f={fmult}) expected portrait A4 ({A4_W}x{A4_H}), got {}x{}",
                res.width_pt,
                res.height_pt
            );
            assert!(res.dpi >= 150.0 && res.dpi <= 300.0);
            assert!((res.width_pt * res.dpi / 72.0 - res.image.width() as f32).abs() <= 1.0);
            assert!((res.height_pt * res.dpi / 72.0 - res.image.height() as f32).abs() <= 1.0);
        }

        // 2. Landscape A4 tilted in 3D -> exact landscape A4 (841.89 x 595.28)
        let land_spec = SceneSpec {
            width: 1600,
            height: 1200,
            page_aspect: 297.0 / 210.0,
            scale: 0.62,
            pitch_deg: 24.0,
            yaw_deg: -16.0,
            roll_deg: 7.0,
            focal_mult: 1.0,
            ..Default::default()
        };
        let q_land = canonicalize_quad_for_test(project_rect_quad(&land_spec));
        let res_land = rectify_page(&dummy, &q_land).expect("rectify landscape A4");
        assert!(
            (res_land.width_pt - A4_H).abs() < 0.2 && (res_land.height_pt - A4_W).abs() < 0.2,
            "expected landscape A4, got {}x{}",
            res_land.width_pt,
            res_land.height_pt
        );

        // 3. Non-A4 formats: US Letter, ID card, long receipt -> keep true aspect & fit inside A4!
        let non_a4 = [
            ("letter", 8.5f32 / 11.0f32, 22.0f32, -14.0f32),
            ("id_card", 85.6 / 54.0, 20.0, 15.0),
            ("receipt", 0.35, 18.0, -12.0),
        ];
        for &(name, true_aspect, pitch, yaw) in &non_a4 {
            let spec = SceneSpec {
                width: 1600,
                height: 1200,
                page_aspect: true_aspect,
                scale: 0.60,
                pitch_deg: pitch,
                yaw_deg: yaw,
                roll_deg: 8.0,
                focal_mult: 1.0,
                ..Default::default()
            };
            let q = canonicalize_quad_for_test(project_rect_quad(&spec));
            let res = rectify_page(&dummy, &q).expect("rectify non-A4");
            let got_aspect = res.width_pt / res.height_pt;
            let rel_err = ((got_aspect - true_aspect) / true_aspect).abs();
            assert!(
                rel_err < 0.03,
                "{name}: expected aspect {true_aspect:.4}, got {got_aspect:.4} (rel_err={rel_err:.4})"
            );
            // Must fit inside A4 portrait or landscape
            let (max_w, max_h) = if true_aspect <= 1.0 {
                (A4_W + 0.2, A4_H + 0.2)
            } else {
                (A4_H + 0.2, A4_W + 0.2)
            };
            assert!(
                res.width_pt <= max_w && res.height_pt <= max_h,
                "{name}: {}x{} exceeds A4 box {max_w}x{max_h}",
                res.width_pt,
                res.height_pt
            );
        }
    }

    #[test]
    fn test_rectify_bug4_shifted_optical_center_a4_and_non_a4() {
        const A4_W: f32 = 595.2756;
        const A4_H: f32 = 841.8898;
        let dummy = RgbImage::from_pixel(1600, 1200, Rgb([235, 235, 235]));
        let mut rng = Rng::new(202_634);

        // 1. 60 varied A4 poses (both landscape 1600x1200 & portrait 1200x1600 photos, portrait &
        //    landscape A4 sheets, tilts up to 34 deg including single-axis tilts, varied focal
        //    lengths, and off-center principal points shifted by +/-4..6.8% per axis): every valid
        //    A4 quad must resolve to exact ISO A4!
        let dummy_port = RgbImage::from_pixel(1200, 1600, Rgb([235, 235, 235]));
        let mut a4_tested = 0usize;
        let mut a4_exact = 0usize;
        let mut worst_a4_err = 0.0f32;
        for i in 0..80 {
            let portrait = i % 2 == 0;
            let photo_port = i % 3 == 0;
            let true_aspect = if portrait { 210.0 / 297.0 } else { 297.0 / 210.0 };
            let mut spec = SceneSpec {
                width: if photo_port { 1200 } else { 1600 },
                height: if photo_port { 1600 } else { 1200 },
                page_aspect: true_aspect,
                scale: rng.range(0.48, 0.68),
                pitch_deg: rng.range(-34.0, 34.0),
                yaw_deg: rng.range(-30.0, 30.0),
                roll_deg: rng.range(-180.0, 180.0),
                focal_mult: rng.range(0.72, 1.38),
                ..Default::default()
            };
            // Ensure strong multi-axis & single-axis tilts (where 6% principal-point shift causes 6-15% drift!)
            if i < 36 {
                spec.pitch_deg = rng.range(18.0, 34.0) * if i % 4 < 2 { 1.0 } else { -1.0 };
                spec.yaw_deg = rng.range(10.0, 28.0) * if i % 3 == 0 { 1.0 } else { -1.0 };
            } else if i < 46 {
                // Pure single-axis pitch or yaw with off-center principal point
                if i % 2 == 0 {
                    spec.pitch_deg = rng.range(24.0, 33.0);
                    spec.yaw_deg = 0.0;
                    spec.roll_deg = rng.range(-4.0, 4.0);
                } else {
                    spec.pitch_deg = 0.0;
                    spec.yaw_deg = rng.range(24.0, 33.0);
                    spec.roll_deg = rng.range(-4.0, 4.0);
                }
            }
            let pp_dx = rng.range(0.04, 0.068) as f64 * if rng.f32() < 0.5 { 1.0 } else { -1.0 };
            let pp_dy = rng.range(0.04, 0.068) as f64 * if rng.f32() < 0.5 { 1.0 } else { -1.0 };
            let w_tx = rng.range(-0.18, 0.18) as f64;
            let w_ty = rng.range(-0.14, 0.14) as f64;

            let mut raw = project_rect_quad_shifted(&spec, w_tx, w_ty, pp_dx, pp_dy);
            let mut tries = 0;
            while raw.iter().any(|p| p[0] < 0.02 || p[0] > 0.98 || p[1] < 0.02 || p[1] > 0.98)
                && tries < 8
            {
                spec.scale *= 0.85;
                raw = project_rect_quad_shifted(&spec, w_tx * 0.5, w_ty * 0.5, pp_dx, pp_dy);
                tries += 1;
            }
            let q = canonicalize_quad_for_test(raw);
            if !is_valid_quad(&q) {
                continue;
            }
            a4_tested += 1;
            let img_ref = if photo_port { &dummy_port } else { &dummy };
            let res = rectify_page(img_ref, &q).expect("rectify shifted-pp A4");
            let got_ls = (res.width_pt / res.height_pt).max(res.height_pt / res.width_pt);
            let rel_err = (got_ls - std::f32::consts::SQRT_2).abs() / std::f32::consts::SQRT_2;
            worst_a4_err = worst_a4_err.max(rel_err * 100.0);
            let is_a4 = ((res.width_pt - A4_W).abs() < 0.2 && (res.height_pt - A4_H).abs() < 0.2)
                || ((res.width_pt - A4_H).abs() < 0.2 && (res.height_pt - A4_W).abs() < 0.2);
            if is_a4 {
                a4_exact += 1;
            }
            if a4_tested >= 60 {
                break;
            }
        }
        assert!(a4_tested >= 50, "expected >= 50 valid shifted-pp A4 cases");
        assert_eq!(
            a4_exact, a4_tested,
            "shifted optical center A4 snapped {a4_exact}/{a4_tested} (worst ratio err = {worst_a4_err:.2}%)"
        );

        // 2. Non-A4 formats (US Letter, ID card, long receipt) under weak/moderate perspective
        //    (both centered and mildly shifted) must NOT falsely snap to A4!
        let non_a4_cases = [
            ("letter_flat", 8.5f32 / 11.0, 0.0f32, 0.0f32, 4.0f32, 0.0f64, 0.0f64),
            ("letter_weak_tilt", 8.5 / 11.0, 10.0, -8.0, 6.0, 0.0, 0.0),
            ("letter_weak_shifted", 8.5 / 11.0, 11.0, 7.0, -5.0, 0.05, -0.04),
            ("letter_moderate", 8.5 / 11.0, 18.0, -12.0, 8.0, 0.0, 0.0),
            ("id_card_flat", 85.6 / 54.0, 0.0, 0.0, -12.0, 0.0, 0.0),
            ("id_card_weak", 85.6 / 54.0, 12.0, 10.0, 15.0, 0.05, 0.05),
            ("id_card_moderate", 85.6 / 54.0, 20.0, 15.0, 8.0, 0.0, 0.0),
            ("receipt_weak", 0.35, 12.0, -8.0, 5.0, -0.06, 0.05),
            ("receipt_steep", 0.35, 26.0, -18.0, 10.0, 0.06, -0.06),
        ];
        for &(name, true_aspect, pitch, yaw, roll, pp_dx, pp_dy) in &non_a4_cases {
            let spec = SceneSpec {
                width: 1600,
                height: 1200,
                page_aspect: true_aspect,
                scale: 0.56,
                pitch_deg: pitch,
                yaw_deg: yaw,
                roll_deg: roll,
                focal_mult: 1.0,
                ..Default::default()
            };
            let q = canonicalize_quad_for_test(project_rect_quad_shifted(&spec, 0.0, 0.0, pp_dx, pp_dy));
            let res = rectify_page(&dummy, &q).expect("rectify non-A4");
            let got_ls = (res.width_pt / res.height_pt).max(res.height_pt / res.width_pt);
            let true_ls = true_aspect.max(1.0 / true_aspect);
            let rel_err = (got_ls - true_ls).abs() / true_ls;
            assert!(
                (got_ls - std::f32::consts::SQRT_2).abs() > 0.015,
                "{name} falsely snapped to A4! got_ls={got_ls:.4} (true={true_ls:.4})"
            );
            assert!(
                rel_err < 0.06,
                "{name} aspect err {:.2}% >= 6% (got={got_ls:.4}, true={true_ls:.4})",
                rel_err * 100.0
            );
        }

        // 3. 30 randomized weak-perspective non-A4 sheets (US Letter, ID card, long receipt) with
        //    varied roll/tilt up to 14 deg and mild optical-center shift: must stay non-A4!
        let formats = [
            ("letter", 8.5f32 / 11.0),
            ("id_card", 85.6 / 54.0),
            ("receipt", 0.35),
        ];
        for i in 0..30 {
            let (name, true_aspect) = formats[i % formats.len()];
            let spec = SceneSpec {
                width: 1600,
                height: 1200,
                page_aspect: true_aspect,
                scale: rng.range(0.48, 0.62),
                pitch_deg: rng.range(-13.0, 13.0),
                yaw_deg: rng.range(-12.0, 12.0),
                roll_deg: rng.range(-25.0, 25.0),
                focal_mult: rng.range(0.85, 1.25),
                ..Default::default()
            };
            let pp_dx = rng.range(-0.04, 0.04) as f64;
            let pp_dy = rng.range(-0.04, 0.04) as f64;
            let q = canonicalize_quad_for_test(project_rect_quad_shifted(&spec, 0.0, 0.0, pp_dx, pp_dy));
            let res = rectify_page(&dummy, &q).expect("rectify weak non-A4");
            let got_ls = (res.width_pt / res.height_pt).max(res.height_pt / res.width_pt);
            let true_ls = true_aspect.max(1.0 / true_aspect);
            let rel_err = (got_ls - true_ls).abs() / true_ls;
            assert!(
                (got_ls - std::f32::consts::SQRT_2).abs() > 0.015 && rel_err < 0.06,
                "weak {name}[{i}] drifted or falsely snapped to A4: got_ls={got_ls:.4}, true={true_ls:.4}"
            );
        }
    }

    #[test]
    fn test_rectify_landmarks_under_1mm_and_straight_lines_stay_straight() {
        // Draw crisp landmarks and straight horizontal/vertical grid lines on a high-res A4 canvas,
        // project with steep 3D perspective onto a 2000x1500 photo, rectify, and measure geometry!
        let pw = 1240u32;
        let ph = 1754u32;
        let mut page = RgbImage::from_pixel(pw, ph, Rgb([248, 248, 248]));

        // Draw thin black straight horizontal line at v=0.35 and vertical line at u=0.50
        let hy = (0.35 * ph as f32).round() as u32;
        for x in 100..(pw - 100) {
            for dy in 0..3 {
                page.put_pixel(x, hy + dy - 1, Rgb([18, 18, 18]));
            }
        }
        let vx = (0.50 * pw as f32).round() as u32;
        for y in 120..(ph - 120) {
            for dx in 0..3 {
                page.put_pixel(vx + dx - 1, y, Rgb([18, 18, 18]));
            }
        }

        // Draw 5 distinct red circular landmarks at known normalized positions (mm on 210x297mm A4)
        let landmarks = [
            (0.15f32, 0.15f32),
            (0.85, 0.15),
            (0.50, 0.55),
            (0.15, 0.85),
            (0.85, 0.85),
        ];
        for &(lu, lv) in &landmarks {
            let cx = lu * pw as f32;
            let cy = lv * ph as f32;
            for y in ((cy - 14.0).max(0.0) as u32)..=((cy + 14.0).min(ph as f32 - 1.0) as u32) {
                for x in ((cx - 14.0).max(0.0) as u32)..=((cx + 14.0).min(pw as f32 - 1.0) as u32) {
                    if (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) <= 10.0 {
                        page.put_pixel(x, y, Rgb([225, 24, 24]));
                    }
                }
            }
        }

        let spec = SceneSpec {
            width: 2000,
            height: 1500,
            page_aspect: 210.0 / 297.0,
            scale: 0.68,
            pitch_deg: 26.0,
            yaw_deg: -18.0,
            roll_deg: 14.0,
            focal_mult: 1.0,
            ..Default::default()
        };
        let quad = canonicalize_quad_for_test(project_rect_quad(&spec));
        let mut photo = RgbImage::from_pixel(spec.width, spec.height, Rgb([45, 50, 60]));
        let mut rng = Rng::new(777);
        composite_page(&mut photo, &page, &quad, false, false, None, &mut rng);

        let rect = rectify_page(&photo, &quad).expect("rectify landmarks");
        let rw = rect.image.width() as f32;
        let rh = rect.image.height() as f32;
        let px_per_mm_x = rw / 210.0;
        let px_per_mm_y = rh / 297.0;

        // 1. Check all 5 landmarks land within < 1.0 mm of true A4 physical position!
        for &(lu, lv) in &landmarks {
            let exp_x = lu * rw;
            let exp_y = lv * rh;
            let rad = (12.0 * px_per_mm_x).ceil() as i32;
            let mut sx = 0.0f64;
            let mut sy = 0.0f64;
            let mut sw = 0.0f64;
            for iy in ((exp_y as i32 - rad).max(0))..=((exp_y as i32 + rad).min(rect.image.height() as i32 - 1)) {
                for ix in ((exp_x as i32 - rad).max(0))..=((exp_x as i32 + rad).min(rect.image.width() as i32 - 1)) {
                    let p = rect.image.get_pixel(ix as u32, iy as u32).0;
                    // Red dot criterion
                    if p[0] > 160 && p[1] < 90 && p[2] < 90 {
                        let w_val = (p[0] as f64 - p[1] as f64).max(0.0);
                        sx += (ix as f64 + 0.5) * w_val;
                        sy += (iy as f64 + 0.5) * w_val;
                        sw += w_val;
                    }
                }
            }
            assert!(sw > 50.0, "landmark ({lu},{lv}) not found in rectified image");
            let gx = (sx / sw) as f32;
            let gy = (sy / sw) as f32;
            let err_mm = ((gx - exp_x) / px_per_mm_x).hypot((gy - exp_y) / px_per_mm_y);
            assert!(
                err_mm < 1.0,
                "landmark ({lu},{lv}) shifted by {err_mm:.3} mm (>= 1.0 mm)"
            );
        }

        // 2. Check straight horizontal line at v=0.35 stays strictly straight (< 0.5 mm deviation)
        let exp_hy = 0.35 * rh;
        let mut ys = Vec::new();
        for x in ((0.15 * rw) as u32..((0.85 * rw) as u32)).step_by(12) {
            let mut best_y = exp_hy;
            let mut darkest = 255u8;
            let y0 = (exp_hy as i32 - 16).max(0) as u32;
            let y1 = (exp_hy as i32 + 16).min(rect.image.height() as i32 - 1) as u32;
            for y in y0..=y1 {
                let p = rect.image.get_pixel(x, y).0;
                let l = p[0].min(p[1]).min(p[2]);
                if l < darkest {
                    darkest = l;
                    best_y = y as f32 + 0.5;
                }
            }
            assert!(darkest < 120, "horizontal line broken at x={x}");
            ys.push(best_y);
        }
        let mean_y = ys.iter().sum::<f32>() / ys.len() as f32;
        let max_dev_mm = ys
            .iter()
            .map(|&y| (y - mean_y).abs() / px_per_mm_y)
            .fold(0.0f32, f32::max);
        assert!(max_dev_mm < 0.5, "rectified horizontal line bowed by {max_dev_mm:.3} mm");
    }

    #[test]
    fn test_rectify_48mp_minification_anti_aliased_preserves_thin_lines() {
        // 48 MP image (8000 x 6000) containing a tilted page with crisp 1-px-wide thin lines.
        // Without area averaging, 1-px lines vanish or break into dashed aliasing artifacts!
        let w = 8000u32;
        let h = 6000u32;
        // Build 48 MP image in parallel with rayon so test runs in < 1s even in debug mode.
        let mut raw = vec![248u8; (w as usize) * (h as usize) * 3];
        raw.par_chunks_mut((w as usize) * 3)
            .enumerate()
            .for_each(|(y, row)| {
                // Draw 1-px thin horizontal lines every 250 px and 1-px thin vertical lines every 250 px,
                // plus a thin 1-px diagonal line (x == y).
                let is_hline = (y % 250) == 125 && (600..5400).contains(&y);
                for x in 0..(w as usize) {
                    let is_vline = (x % 250) == 125 && (1200..6800).contains(&x) && (600..5400).contains(&y);
                    let is_diag = x == y + 1000 && (800..5200).contains(&y);
                    if (is_hline && (1200..6800).contains(&x)) || is_vline || is_diag {
                        let o = x * 3;
                        row[o] = 10;
                        row[o + 1] = 10;
                        row[o + 2] = 10;
                    }
                }
            });
        let img = RgbImage::from_raw(w, h, raw).expect("48MP image");

        // Slightly tilted A4-ish quad occupying ~75% of the 48 MP image (source ~4800 px tall -> >2x minification at 300 dpi!)
        let quad: PageQuad = [
            [0.24, 0.08],
            [0.74, 0.11],
            [0.77, 0.90],
            [0.21, 0.92],
        ];
        let rect = rectify_page(&img, &quad).expect("rectify 48MP");
        assert!(rect.dpi <= 300.0 + 0.1 && rect.dpi >= 150.0 - 0.1);
        assert!(
            (rect.image.width() as usize) * (rect.image.height() as usize) * 3 <= MAX_DECOMPRESS_BYTES,
            "rectified image exceeds MAX_DECOMPRESS_BYTES"
        );

        // Check that EVERY thin 1-px line inside the rectified central region remained visible and
        // unbroken (count continuous dark pixels along a column scanning across the horizontal lines).
        let rw = rect.image.width();
        let rh = rect.image.height();
        let mut dark_row_bands = 0usize;
        let mut in_band = false;
        let sample_x = rw / 2;
        for y in (rh / 10)..(rh * 9 / 10) {
            let p = rect.image.get_pixel(sample_x, y).0;
            // A 1-px black line minified ~2x averages to ~130..200 gray (well below 230!).
            let is_dark = p[0] < 228;
            if is_dark && !in_band {
                dark_row_bands += 1;
                in_band = true;
            } else if !is_dark {
                in_band = false;
            }
        }
        assert!(
            dark_row_bands >= 12,
            "thin 1-px lines dropped during 48MP downsampling! only {dark_row_bands} bands detected"
        );
    }

    #[test]
    #[ignore]
    fn bench_rectify_page_12mp_speed() {
        let mut rng = Rng::new(202_622);
        let spec = SceneSpec {
            width: 4000,
            height: 3000,
            bg: BgKind::WoodDesk,
            page_style: PageStyle::BorderAndTable,
            scale: 0.68,
            pitch_deg: 24.0,
            yaw_deg: -16.0,
            roll_deg: 10.0,
            ..Default::default()
        };
        let (img, gt) = synthesize_scene(&spec, &mut rng);
        // Warm up
        let _ = rectify_page(&img, &gt).expect("warmup");
        let mut times = Vec::new();
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            let res = rectify_page(&img, &gt).expect("rectify 12MP");
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            times.push(ms);
            assert!(res.dpi >= 150.0 && res.dpi <= 300.0);
        }
        times.sort_by(|a, b| a.total_cmp(b));
        let med = times[times.len() / 2];
        println!("12MP (4000x3000) rectify_page median = {med:.1} ms (runs={times:.1?})");
        assert!(med < 500.0, "12MP rectify_page {med:.1} ms >= 500 ms");
    }
}
