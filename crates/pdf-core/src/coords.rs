use crate::types::NormRect;

/// Geometry of a single PDF page in PDF user-space points (origin bottom-left, Y upward).
#[derive(Debug, Clone, Copy)]
pub struct PageGeometry {
    pub media_box: [f32; 4], // [left, bottom, right, top]
    pub crop_box: [f32; 4],  // [left, bottom, right, top]
    pub rotation: i32,       // 0 = 0°, 1 = 90° CW, 2 = 180°, 3 = 270° CW
}

impl PageGeometry {
    pub fn visible_box(&self) -> [f32; 4] {
        let [cl, cb, cr, ct] = self.crop_box;
        if (cr - cl).abs() > 0.5 && (ct - cb).abs() > 0.5 {
            self.crop_box
        } else {
            self.media_box
        }
    }

    pub fn unrotated_size(&self) -> (f32, f32) {
        let [l, b, r, t] = self.visible_box();
        ((r - l).abs().max(1.0), (t - b).abs().max(1.0))
    }

    pub fn display_size(&self) -> (f32, f32) {
        let (w, h) = self.unrotated_size();
        if self.rotation % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// Convert a PDF user-space point (px, py) to UI normalized coords [0..1, 0..1] (origin top-left, Y down).
    pub fn pdf_point_to_norm_ui(&self, px: f32, py: f32) -> (f32, f32) {
        let [l, b, r, t] = self.visible_box();
        let w = (r - l).max(1.0);
        let h = (t - b).max(1.0);
        let ux = (px - l) / w;
        let uy = (t - py) / h; // top=0, bottom=1 in unrotated space
        match self.rotation.rem_euclid(4) {
            0 => (ux, uy),
            1 => (1.0 - uy, ux),
            2 => (1.0 - ux, 1.0 - uy),
            3 => (uy, 1.0 - ux),
            _ => (ux, uy),
        }
    }

    /// Convert UI normalized point [0..1, 0..1] (origin top-left, Y down) to PDF user-space point.
    pub fn norm_ui_to_pdf_point(&self, nx: f32, ny: f32) -> (f32, f32) {
        let [l, b, r, t] = self.visible_box();
        let w = (r - l).max(1.0);
        let h = (t - b).max(1.0);
        let (ux, uy) = match self.rotation.rem_euclid(4) {
            0 => (nx, ny),
            1 => (ny, 1.0 - nx),
            2 => (1.0 - nx, 1.0 - ny),
            3 => (1.0 - ny, nx),
            _ => (nx, ny),
        };
        (l + ux * w, t - uy * h)
    }

    /// Convert PDF bounds [left, bottom, right, top] to UI normalized NormRect.
    pub fn pdf_rect_to_norm_ui(&self, bounds: [f32; 4]) -> NormRect {
        let [l, b, r, t] = bounds;
        let (x1, y1) = self.pdf_point_to_norm_ui(l, b);
        let (x2, y2) = self.pdf_point_to_norm_ui(r, t);
        let min_x = x1.min(x2);
        let max_x = x1.max(x2);
        let min_y = y1.min(y2);
        let max_y = y1.max(y2);
        NormRect {
            x: min_x,
            y: min_y,
            w: (max_x - min_x).max(0.001),
            h: (max_y - min_y).max(0.001),
        }
    }

    /// Convert PDF bounds `[left, bottom, right, top]` to UI normalized `NormRect` without
    /// clamping degenerate zero-width/zero-height boxes. Returns `None` for empty or non-finite boxes.
    pub fn pdf_rect_to_norm_ui_unclamped(&self, bounds: [f32; 4]) -> Option<NormRect> {
        let [l, b, r, t] = bounds;
        if !l.is_finite() || !b.is_finite() || !r.is_finite() || !t.is_finite() {
            return None;
        }
        let min_px = l.min(r);
        let max_px = l.max(r);
        let min_py = b.min(t);
        let max_py = b.max(t);
        if (max_px - min_px) <= 1e-4 || (max_py - min_py) <= 1e-4 {
            return None;
        }
        let (x1, y1) = self.pdf_point_to_norm_ui(min_px, min_py);
        let (x2, y2) = self.pdf_point_to_norm_ui(max_px, max_py);
        let min_x = x1.min(x2);
        let max_x = x1.max(x2);
        let min_y = y1.min(y2);
        let max_y = y1.max(y2);
        let w = max_x - min_x;
        let h = max_y - min_y;
        if !w.is_finite() || !h.is_finite() || w <= 1e-5 || h <= 1e-5 {
            return None;
        }
        Some(NormRect {
            x: min_x,
            y: min_y,
            w,
            h,
        })
    }

    /// Convert UI normalized NormRect to PDF bounds [left, bottom, right, top].
    pub fn norm_ui_rect_to_pdf(&self, rect: NormRect) -> [f32; 4] {
        let (x1, y1) = self.norm_ui_to_pdf_point(rect.x, rect.y);
        let (x2, y2) = self.norm_ui_to_pdf_point(rect.x + rect.w, rect.y + rect.h);
        [x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)]
    }

    /// Convert UI normalized displacement (dx_norm, dy_norm) into PDF delta (dx_pt, dy_pt).
    pub fn ui_delta_to_pdf_delta(&self, dx_norm: f32, dy_norm: f32) -> (f32, f32) {
        let (x0, y0) = self.norm_ui_to_pdf_point(0.0, 0.0);
        let (x1, y1) = self.norm_ui_to_pdf_point(dx_norm, dy_norm);
        (x1 - x0, y1 - y0)
    }

    /// Returns `(right_vec, up_vec)` in PDF user-space corresponding to visual screen RIGHT and UP.
    pub fn visual_basis(&self) -> ((f32, f32), (f32, f32)) {
        match self.rotation.rem_euclid(4) {
            0 => ((1.0, 0.0), (0.0, 1.0)),
            1 => ((0.0, 1.0), (-1.0, 0.0)),
            2 => ((-1.0, 0.0), (0.0, -1.0)),
            _ => ((0.0, -1.0), (1.0, 0.0)),
        }
    }

    /// Compute an upright PDF text matrix `[a, b, c, d, e, f]` at `(norm_x, norm_y)`
    /// shifted by `(dx_vis_right, dy_vis_up)` in visual points and rotated CCW by `angle_deg`.
    pub fn upright_text_matrix(
        &self,
        norm_x: f32,
        norm_y: f32,
        dx_vis_right: f32,
        dy_vis_up: f32,
        angle_deg: f32,
    ) -> [f32; 6] {
        let (px, py) = self.norm_ui_to_pdf_point(norm_x, norm_y);
        let ((rx, ry), (ux, uy)) = self.visual_basis();
        let rad = angle_deg.to_radians();
        let cos_a = rad.cos();
        let sin_a = rad.sin();
        let a = cos_a * rx + sin_a * ux;
        let b = cos_a * ry + sin_a * uy;
        let c = -sin_a * rx + cos_a * ux;
        let d = -sin_a * ry + cos_a * uy;
        let e = px + dx_vis_right * rx + dy_vis_up * ux;
        let f = py + dx_vis_right * ry + dy_vis_up * uy;
        [a, b, c, d, e, f]
    }
}

/// Compute an affine matrix [a, b, c, d, e, f] to place a source page (via XObject)
/// with its visible box `src_box` and `src_rotation` (0..3) into `target_rect` [l, b, r, t]
/// on a destination page (rotation 0).
pub fn xobject_placement_matrix(
    src_box: [f32; 4],
    src_rotation: i32,
    target_rect: [f32; 4],
) -> [f64; 6] {
    let [sl, sb, sr, st] = src_box;
    let sw = (sr - sl).abs().max(1.0) as f64;
    let sh = (st - sb).abs().max(1.0) as f64;
    let [tl, tb, tr, tt] = target_rect;
    let tw = (tr - tl).abs().max(1.0) as f64;
    let th = (tt - tb).abs().max(1.0) as f64;

    let rot = src_rotation.rem_euclid(4);
    let (disp_w, disp_h) = if rot % 2 == 1 { (sh, sw) } else { (sw, sh) };
    let sx = tw / disp_w;
    let sy = th / disp_h;

    // Matrix M maps source PDF user-space (x, y) inside [sl..sr, sb..st] to [tl..tr, tb..tt].
    match rot {
        0 => {
            // x' = tl + (x - sl)*sx, y' = tb + (y - sb)*sy
            let e = tl as f64 - (sl as f64) * sx;
            let f = tb as f64 - (sb as f64) * sy;
            [sx, 0.0, 0.0, sy, e, f]
        }
        1 => {
            // 90° CW: source top-left (sl, st) -> (tl, tb); source bottom-left (sl, sb) -> (tr, tb)?
            // Actually 90° CW: (sl, sb) -> (tl, tt), (sl, st) -> (tr, tt), (sr, sb) -> (tl, tb)
            // x' = tl + (y - sb)*sx, y' = tt - (x - sl)*sy
            let e = tl as f64 - (sb as f64) * sx;
            let f = tt as f64 + (sl as f64) * sy;
            [0.0, -sy, sx, 0.0, e, f]
        }
        2 => {
            // 180°: x' = tr - (x - sl)*sx, y' = tt - (y - sb)*sy
            let e = tr as f64 + (sl as f64) * sx;
            let f = tt as f64 + (sb as f64) * sy;
            [-sx, 0.0, 0.0, -sy, e, f]
        }
        3 => {
            // 270° CW (90° CCW): (sl, sb) -> (tr, tb), (sr, sb) -> (tr, tt)
            // x' = tr - (y - sb)*sx, y' = tb + (x - sl)*sy
            let e = tr as f64 + (sb as f64) * sx;
            let f = tb as f64 - (sl as f64) * sy;
            [0.0, sy, -sx, 0.0, e, f]
        }
        _ => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_rect_to_norm_ui_unclamped_rejects_degenerate_boxes() {
        let geom = PageGeometry {
            media_box: [0.0, 0.0, 595.28, 841.89],
            crop_box: [0.0, 0.0, 595.28, 841.89],
            rotation: 0,
        };
        assert!(geom.pdf_rect_to_norm_ui_unclamped([0.0, 0.0, 0.0, 0.0]).is_none());
        assert!(geom.pdf_rect_to_norm_ui_unclamped([100.0, 200.0, 100.0, 212.0]).is_none());
        assert!(geom.pdf_rect_to_norm_ui_unclamped([100.0, 200.0, 108.0, 200.0]).is_none());
        let valid = geom
            .pdf_rect_to_norm_ui_unclamped([100.0, 700.0, 110.0, 712.0])
            .expect("valid glyph box");
        assert!(valid.w > 0.01 && valid.h > 0.01);
        assert!(valid.y < 0.2);
    }
}
