use crate::ocr::OcrWordBox;
use crate::types::PageTextMap;

/// Normalized glyph entry extracted from a `PageTextMap` while keeping its
/// original character index so partial selections and full-page extraction
/// share identical geometry.
#[derive(Debug, Clone)]
struct GlyphChar {
    ch: char,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    /// Visual clockwise orientation in degrees `[0, 360)`, or `-1.0` if unavailable.
    angle_deg: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineDir {
    Horizontal,
    /// 90° CCW (270° CW) text reading bottom-to-top (-Y)
    VerticalUp,
    /// 270° CCW (90° CW) text reading top-to-bottom (+Y)
    VerticalDown,
}

#[inline]
fn dir_from_visual_angle(deg: f32) -> Option<LineDir> {
    if !deg.is_finite() || deg < 0.0 {
        return None;
    }
    let d = deg.rem_euclid(360.0);
    if (45.0..135.0).contains(&d) {
        Some(LineDir::VerticalDown)
    } else if (225.0..315.0).contains(&d) {
        Some(LineDir::VerticalUp)
    } else {
        Some(LineDir::Horizontal)
    }
}

#[derive(Debug, Clone)]
struct VisualLine {
    text: String,
    dir: LineDir,
    left: f32,
    right: f32,
    center_y: f32,
    ref_h: f32,
    first_word_width: f32,
    ends_with_soft_hyphen: bool,
    has_tabular_gap: bool,
}

#[derive(Debug, Clone)]
struct ColumnGroup {
    col_left: f32,
    col_right: f32,
    col_width: f32,
    normal_step: f32,
    has_normal_step: bool,
}

#[inline]
fn is_newline_char(ch: char) -> bool {
    matches!(
        ch,
        '\r' | '\n' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
    )
}

#[inline]
fn is_ignorable_char(ch: char) -> bool {
    matches!(
        ch,
        '\0' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}'
    )
}

#[inline]
fn is_soft_hyphen_char(ch: char) -> bool {
    matches!(ch, '\u{00AD}' | '\u{FFFE}' | '\u{0002}')
}

#[inline]
fn is_horizontal_space(ch: char) -> bool {
    matches!(
        ch,
        ' ' | '\t'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

#[inline]
fn is_combining_mark(ch: char) -> bool {
    let c = ch as u32;
    (0x0300..=0x036F).contains(&c)
        || (0x1AB0..=0x1AFF).contains(&c)
        || (0x1DC0..=0x1DFF).contains(&c)
        || (0x20D0..=0x20FF).contains(&c)
        || (0xFE20..=0xFE2F).contains(&c)
}

#[inline]
fn is_cjk_char(ch: char) -> bool {
    let c = ch as u32;
    (0x3040..=0x30FF).contains(&c)
        || (0x3400..=0x4DBF).contains(&c)
        || (0x4E00..=0x9FFF).contains(&c)
        || (0xF900..=0xFAFF).contains(&c)
        || (0xAC00..=0xD7AF).contains(&c)
}

fn push_expanded_ligature(out: &mut String, ch: char) {
    match ch {
        '\u{FB00}' => out.push_str("ff"),
        '\u{FB01}' => out.push_str("fi"),
        '\u{FB02}' => out.push_str("fl"),
        '\u{FB03}' => out.push_str("ffi"),
        '\u{FB04}' => out.push_str("ffl"),
        '\u{FB05}' | '\u{FB06}' => out.push_str("st"),
        _ => out.push(ch),
    }
}

fn median_f32(vals: &mut [f32]) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = vals.len();
    if n % 2 == 1 {
        vals[n / 2]
    } else {
        0.5 * (vals[n / 2 - 1] + vals[n / 2])
    }
}

fn percentile_f32(vals: &mut [f32], p: f32) -> f32 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = (((vals.len() - 1) as f32) * p.clamp(0.0, 1.0)).floor() as usize;
    vals[idx.min(vals.len() - 1)]
}

#[inline]
fn no_space_after_char(ch: char) -> bool {
    matches!(ch, '(' | '[' | '{' | '“' | '‘' | '/' | '«')
}

#[inline]
fn no_space_before_char(ch: char) -> bool {
    matches!(
        ch,
        ',' | '.' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '”' | '’' | '»' | '%' | '…'
    )
}

#[inline]
fn page_floor_scale(map: &PageTextMap) -> f32 {
    let max_pt = map
        .page_width_pt
        .unwrap_or(0.0)
        .max(map.page_height_pt.unwrap_or(0.0));
    if max_pt > 1200.0 && max_pt.is_finite() {
        (842.0 / max_pt).clamp(0.01, 1.0)
    } else {
        1.0
    }
}

struct LineBuilder {
    dir: LineDir,
    text: String,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
    tail_band_lo: f32,
    tail_band_hi: f32,
    tail_band_c: f32,
    ref_band: f32,
    ref_band_floor: f32,
    geo_space_floor: f32,
    saw_tall_glyph: bool,
    last_adv_start: f32,
    last_adv_end: f32,
    heights: Vec<f32>,
    centers_y: Vec<f32>,
    first_word_left: Option<f32>,
    first_word_right: Option<f32>,
    first_word_done: bool,
    pending_space: bool,
    ends_with_soft_hyphen: bool,
    has_tabular_gap: bool,
    has_visible_glyph: bool,
}

impl LineBuilder {
    /// Project a glyph into `(adv_start, adv_end, band_lo, band_hi, band_size)` along `dir`.
    #[inline]
    fn project(dir: LineDir, g: &GlyphChar) -> (f32, f32, f32, f32, f32) {
        match dir {
            LineDir::Horizontal => (g.x, g.x + g.w, g.y, g.y + g.h, g.h),
            LineDir::VerticalUp => (-(g.y + g.h), -g.y, g.x, g.x + g.w, g.w),
            LineDir::VerticalDown => (g.y, g.y + g.h, g.x, g.x + g.w, g.w),
        }
    }

    #[inline]
    fn em_adv(&self, aspect: f32) -> f32 {
        match self.dir {
            LineDir::Horizontal => self.ref_band * aspect,
            LineDir::VerticalUp | LineDir::VerticalDown => self.ref_band / aspect,
        }
    }

    fn new(g: &GlyphChar, dir: LineDir, floor_scale: f32) -> Self {
        let (adv_start, adv_end, band_lo, band_hi, band_size) = Self::project(dir, g);
        let ref_band_floor = (0.004 * floor_scale).max(1e-5);
        let geo_space_floor = (0.0012 * floor_scale).max(1e-5);
        let mut lb = Self {
            dir,
            text: String::new(),
            left: g.x,
            right: g.x + g.w,
            top: g.y,
            bottom: g.y + g.h,
            tail_band_lo: band_lo,
            tail_band_hi: band_hi,
            tail_band_c: (band_lo + band_hi) * 0.5,
            ref_band: band_size.max(ref_band_floor),
            ref_band_floor,
            geo_space_floor,
            saw_tall_glyph: band_size > ref_band_floor * 1.15,
            last_adv_start: adv_start,
            last_adv_end: adv_end,
            heights: vec![g.h],
            centers_y: vec![g.y + g.h * 0.5],
            first_word_left: Some(g.x),
            first_word_right: Some(g.x + g.w),
            first_word_done: false,
            pending_space: false,
            ends_with_soft_hyphen: false,
            has_tabular_gap: false,
            has_visible_glyph: true,
        };
        if is_soft_hyphen_char(g.ch) {
            lb.text.push('\u{00AD}');
            lb.ends_with_soft_hyphen = true;
        } else {
            push_expanded_ligature(&mut lb.text, g.ch);
        }
        lb
    }

    fn same_visual_line(&self, g: &GlyphChar, aspect: f32) -> bool {
        if let Some(g_dir) = dir_from_visual_angle(g.angle_deg) {
            if g_dir != self.dir {
                return false;
            }
        }
        let (adv_start, _adv_end, band_lo, band_hi, band_size) = Self::project(self.dir, g);
        let band_c = (band_lo + band_hi) * 0.5;
        let max_b = band_size.max(self.ref_band);
        let min_b = band_size.min(self.ref_band);
        let em_adv = self.em_adv(aspect);

        let wrapped = adv_start < self.last_adv_start - (em_adv * 1.2).max(0.012);
        if wrapped {
            return false;
        }

        // For vertical rotated text, guard against jumping far away along the vertical axis
        // (e.g. a separate column or horizontal heading above/below).
        if self.dir != LineDir::Horizontal {
            let gap = adv_start - self.last_adv_end;
            if gap > (em_adv * 4.5).max(0.08) {
                return false;
            }
        }

        let overlap = band_hi.min(self.tail_band_hi) - band_lo.max(self.tail_band_lo);
        if overlap >= min_b * 0.25 && (band_c - self.tail_band_c).abs() <= max_b * 0.65 {
            return true;
        }

        // Superscript / subscript / small punctuation close to previous glyph
        if band_size < self.ref_band * 0.85
            && (adv_start - self.last_adv_end) <= em_adv * 1.5
            && band_hi >= self.tail_band_lo - self.ref_band * 0.25
            && band_lo <= self.tail_band_hi + self.ref_band * 0.25
        {
            return true;
        }

        // Inline larger glyph sharing the same baseline
        let max_em_adv = match self.dir {
            LineDir::Horizontal => max_b * aspect,
            LineDir::VerticalUp | LineDir::VerticalDown => max_b / aspect,
        };
        if self.ref_band < band_size * 0.85
            && (adv_start - self.last_adv_end) <= max_em_adv * 2.0
            && ((band_hi - self.tail_band_hi).abs() <= max_b * 0.45 || overlap >= min_b * 0.4)
        {
            return true;
        }

        false
    }

    fn push_glyph(&mut self, g: &GlyphChar, aspect: f32) {
        let ch = if is_soft_hyphen_char(g.ch) {
            '\u{00AD}'
        } else {
            g.ch
        };

        if is_combining_mark(ch) {
            self.text.push(ch);
            self.ends_with_soft_hyphen = false;
            return;
        }

        let (adv_start, adv_end, band_lo, band_hi, band_size) = Self::project(self.dir, g);
        let em_adv = self.em_adv(aspect);
        let gap = adv_start - self.last_adv_end;

        let last_ch = self.text.chars().last();
        let explicit_space = self.pending_space && gap > -em_adv * 0.12;
        let geometric_space = !self.pending_space
            && gap > (em_adv * 0.16).max(self.geo_space_floor)
            && !last_ch.map(no_space_after_char).unwrap_or(false)
            && !no_space_before_char(ch)
            && !(last_ch.map(is_cjk_char).unwrap_or(false) && is_cjk_char(ch));

        let inserted_space = (explicit_space || geometric_space)
            && !self.text.is_empty()
            && !self.text.ends_with(' ');

        if inserted_space {
            self.text.push(' ');
            if !self.first_word_done && self.first_word_left.is_some() {
                self.first_word_done = true;
            }
        }
        if self.dir == LineDir::Horizontal && gap >= (em_adv * 3.5).max(0.045) {
            self.has_tabular_gap = true;
        }

        if ch == '\u{00AD}' {
            self.text.push('\u{00AD}');
            self.ends_with_soft_hyphen = true;
        } else {
            push_expanded_ligature(&mut self.text, ch);
            self.ends_with_soft_hyphen = false;
        }
        self.pending_space = false;

        if !self.first_word_done {
            self.first_word_left = Some(
                self.first_word_left
                    .map(|l| l.min(g.x))
                    .unwrap_or(g.x),
            );
            self.first_word_right = Some(
                self.first_word_right
                    .map(|r| r.max(g.x + g.w))
                    .unwrap_or(g.x + g.w),
            );
        }

        self.left = self.left.min(g.x);
        self.right = self.right.max(g.x + g.w);
        self.top = self.top.min(g.y);
        self.bottom = self.bottom.max(g.y + g.h);
        self.last_adv_start = adv_start;
        self.last_adv_end = self.last_adv_end.max(adv_end);

        // Smoothly track line cross-band using normal-sized glyphs (ignoring tiny punctuation/superscripts).
        // When a line starts with multiple tight-box punctuation chars ("--note", "__init", "...Hello"),
        // promote `ref_band` cleanly once the first full-height glyph arrives.
        if band_size >= self.ref_band * 0.55 && band_size <= self.ref_band * 1.85 {
            self.tail_band_lo = self.tail_band_lo * 0.65 + band_lo * 0.35;
            self.tail_band_hi = self.tail_band_hi * 0.65 + band_hi * 0.35;
            self.tail_band_c = (self.tail_band_lo + self.tail_band_hi) * 0.5;
            self.ref_band = (self.ref_band * 0.7 + band_size * 0.3).max(self.ref_band_floor);
            if band_size > self.ref_band_floor * 1.15 {
                self.saw_tall_glyph = true;
            }
            self.heights.push(g.h);
            self.centers_y.push(g.y + g.h * 0.5);
        } else if (!self.saw_tall_glyph || self.heights.len() < 2) && band_size > self.ref_band {
            self.tail_band_lo = band_lo;
            self.tail_band_hi = band_hi;
            self.tail_band_c = (band_lo + band_hi) * 0.5;
            self.ref_band = band_size.max(self.ref_band_floor);
            if band_size > self.ref_band_floor * 1.15 {
                self.saw_tall_glyph = true;
            }
            self.heights.push(g.h);
            self.centers_y.push(g.y + g.h * 0.5);
        }
        self.has_visible_glyph = true;
    }

    fn finish(mut self) -> VisualLine {
        let med_h = median_f32(&mut self.heights).max(self.ref_band_floor);
        let med_cy = median_f32(&mut self.centers_y);
        let first_word_width = match (self.first_word_left, self.first_word_right) {
            (Some(l), Some(r)) => (r - l).max(0.0),
            _ => 0.0,
        };
        let trimmed = self.text.trim().to_string();
        VisualLine {
            text: trimmed,
            dir: self.dir,
            left: self.left,
            right: self.right,
            center_y: med_cy,
            ref_h: med_h,
            first_word_width,
            ends_with_soft_hyphen: self.ends_with_soft_hyphen,
            has_tabular_gap: self.has_tabular_gap,
        }
    }
}

fn peek_next_box_glyph(
    chars: &[char],
    rects: &[[f32; 4]],
    angles: &[f32],
    start: usize,
) -> Option<(GlyphChar, usize, bool)> {
    let len = chars.len().min(rects.len());
    let mut saw_space = false;
    for j in start..len {
        let ch = chars[j];
        if is_ignorable_char(ch) || is_newline_char(ch) {
            continue;
        }
        if is_horizontal_space(ch) {
            saw_space = true;
            continue;
        }
        let r = rects[j];
        if r[2] > 1e-6 && r[3] > 1e-6 {
            let angle_deg = angles.get(j).copied().unwrap_or(-1.0);
            return Some((
                GlyphChar { ch, x: r[0], y: r[1], w: r[2], h: r[3], angle_deg },
                j,
                saw_space,
            ));
        }
    }
    None
}

fn detect_line_dir(
    g0: &GlyphChar,
    chars: &[char],
    rects: &[[f32; 4]],
    angles: &[f32],
    next_start: usize,
    aspect: f32,
    floor_scale: f32,
) -> LineDir {
    // Prefer exact character orientation from PDFium (FPDFText_GetCharAngle + /Rotate) when present.
    if let Some(dir) = dir_from_visual_angle(g0.angle_deg) {
        return dir;
    }

    // Geometric fallback only when character angle is unavailable.
    let Some((g1, j1, saw_space)) = peek_next_box_glyph(chars, rects, angles, next_start) else {
        return LineDir::Horizontal;
    };
    // If g0 lacked a reported angle, inherit g1's explicit angle when g0 and g1 align along it.
    if let Some(g1_dir) = dir_from_visual_angle(g1.angle_deg) {
        let probe = LineBuilder::new(g0, g1_dir, floor_scale);
        if probe.same_visual_line(&g1, aspect) {
            return g1_dir;
        }
    }
    let dx_iso = (g1.x + g1.w * 0.5) - (g0.x + g0.w * 0.5);
    let dy_iso = ((g1.y + g1.h * 0.5) - (g0.y + g0.h * 0.5)) * aspect;
    if dy_iso.abs() <= dx_iso.abs() * 1.5 {
        return LineDir::Horizontal;
    }
    let x_overlap = (g0.x + g0.w).min(g1.x + g1.w) - g0.x.max(g1.x);
    let max_w = g0.w.max(g1.w);
    let min_w = g0.w.min(g1.w);
    if x_overlap < min_w * 0.25 || dx_iso.abs() > max_w * 0.65 {
        return LineDir::Horizontal;
    }
    let em_adv = max_w / aspect;
    let rotated_shape = g0.w >= g0.h * aspect * 1.05 || g1.w >= g1.h * aspect * 1.05;
    let near_square_or_rotated = g0.w >= g0.h * aspect * 0.85 || g1.w >= g1.h * aspect * 0.85;
    let g2_opt = peek_next_box_glyph(chars, rects, angles, j1 + 1);
    let (next2_goes_horizontal, next2_continues_up, next2_continues_down) = match g2_opt {
        Some((ref g2, _, _)) => {
            let dx2 = (g2.x + g2.w * 0.5) - (g1.x + g1.w * 0.5);
            let dy2 = ((g2.y + g2.h * 0.5) - (g1.y + g1.h * 0.5)) * aspect;
            let horiz = dx2.abs() > dy2.abs() * 1.5;
            let x_ov2 = (g1.x + g1.w).min(g2.x + g2.w) - g1.x.max(g2.x);
            let max_w2 = g1.w.max(g2.w);
            let min_w2 = g1.w.min(g2.w);
            let aligned_x2 = x_ov2 >= min_w2 * 0.25 && dx2.abs() <= max_w2 * 0.65 && dy2.abs() > dx2.abs() * 1.5;
            (horiz, aligned_x2 && dy2 < 0.0, aligned_x2 && dy2 > 0.0)
        }
        None => (false, false, false),
    };
    if dy_iso < 0.0 {
        let gap_up = g0.y - (g1.y + g1.h);
        let max_gap = if saw_space { em_adv * 1.5 } else { em_adv * 0.85 };
        let shape_ok = rotated_shape || (near_square_or_rotated && (g2_opt.is_none() || next2_continues_up));
        if shape_ok && !next2_goes_horizontal && gap_up >= -em_adv * 0.40 && gap_up <= max_gap {
            return LineDir::VerticalUp;
        }
    } else {
        let gap_down = g1.y - (g0.y + g0.h);
        let tight_down = !saw_space && gap_down >= -em_adv * 0.40 && gap_down <= em_adv * 0.22;
        let spaced_down = saw_space && gap_down >= -em_adv * 0.25 && gap_down <= em_adv * 1.0;
        let shape_ok = rotated_shape
            || (near_square_or_rotated && next2_continues_down && gap_down <= em_adv * 0.18);
        if (tight_down || spaced_down) && shape_ok && !next2_goes_horizontal {
            return LineDir::VerticalDown;
        }
    }
    LineDir::Horizontal
}

fn build_visual_lines(map: &PageTextMap, aspect: f32) -> Vec<VisualLine> {
    let chars: Vec<char> = map.text.chars().collect();
    let len = chars.len().min(map.rects.len());
    let floor_scale = page_floor_scale(map);
    let mut lines: Vec<VisualLine> = Vec::new();
    let mut current: Option<LineBuilder> = None;

    for i in 0..len {
        let raw = chars[i];
        if is_ignorable_char(raw) {
            continue;
        }
        if is_newline_char(raw) {
            // Completely ignore PDFium's synthetic CR/LF; geometry determines visual lines.
            continue;
        }
        if is_horizontal_space(raw) {
            if let Some(ref mut cur) = current {
                cur.pending_space = true;
            }
            continue;
        }

        let r = map.rects[i];
        let has_box = r[2] > 1e-6 && r[3] > 1e-6;
        if !has_box {
            if is_combining_mark(raw) {
                if let Some(ref mut cur) = current {
                    cur.text.push(raw);
                }
            } else if is_soft_hyphen_char(raw) {
                if let Some(ref mut cur) = current {
                    cur.text.push('\u{00AD}');
                    cur.ends_with_soft_hyphen = true;
                }
            }
            continue;
        }

        let angle_deg = map.angles.get(i).copied().unwrap_or(-1.0);
        let g = GlyphChar {
            ch: raw,
            x: r[0],
            y: r[1],
            w: r[2],
            h: r[3],
            angle_deg,
        };

        match current {
            Some(ref mut cur) if cur.same_visual_line(&g, aspect) => {
                cur.push_glyph(&g, aspect);
            }
            Some(cur) => {
                let finished = cur.finish();
                if !finished.text.is_empty() {
                    lines.push(finished);
                }
                let dir = detect_line_dir(&g, &chars, &map.rects, &map.angles, i + 1, aspect, floor_scale);
                current = Some(LineBuilder::new(&g, dir, floor_scale));
            }
            None => {
                let dir = detect_line_dir(&g, &chars, &map.rects, &map.angles, i + 1, aspect, floor_scale);
                current = Some(LineBuilder::new(&g, dir, floor_scale));
            }
        }
    }

    if let Some(cur) = current {
        let finished = cur.finish();
        if !finished.text.is_empty() {
            lines.push(finished);
        }
    }

    lines
}

fn build_column_groups(
    lines: &[VisualLine],
    aspect: f32,
    h_ratio_floor: f32,
) -> (Vec<ColumnGroup>, Vec<usize>) {
    let mut groups: Vec<ColumnGroup> = Vec::new();
    let mut line_to_group = vec![0usize; lines.len()];
    if lines.is_empty() {
        return (groups, line_to_group);
    }

    let mut cur_indices: Vec<usize> = vec![0];
    for idx in 1..lines.len() {
        let prev = &lines[idx - 1];
        let cur = &lines[idx];
        let avg_h = (prev.ref_h + cur.ref_h) * 0.5;
        let em_w = avg_h * aspect;
        let dy = cur.center_y - prev.center_y;
        let h_ratio = prev.ref_h.max(cur.ref_h) / prev.ref_h.min(cur.ref_h).max(h_ratio_floor);
        let horiz_overlap = prev.right.min(cur.right) - prev.left.max(cur.left);

        let same_group = prev.dir == LineDir::Horizontal
            && cur.dir == LineDir::Horizontal
            && dy >= -avg_h * 0.3
            && dy <= avg_h * 4.5
            && h_ratio <= 1.45
            && horiz_overlap > -em_w * 0.5;

        if same_group {
            cur_indices.push(idx);
        } else {
            let g_idx = groups.len();
            for &li in &cur_indices {
                line_to_group[li] = g_idx;
            }
            groups.push(finalize_column_group(lines, cur_indices));
            cur_indices = vec![idx];
        }
    }

    let g_idx = groups.len();
    for &li in &cur_indices {
        line_to_group[li] = g_idx;
    }
    groups.push(finalize_column_group(lines, cur_indices));

    (groups, line_to_group)
}

fn finalize_column_group(lines: &[VisualLine], indices: Vec<usize>) -> ColumnGroup {
    let mut lefts: Vec<f32> = indices.iter().map(|&i| lines[i].left).collect();
    let mut rights: Vec<f32> = indices.iter().map(|&i| lines[i].right).collect();
    let col_left = if lefts.len() <= 3 {
        lefts.iter().copied().fold(f32::INFINITY, f32::min)
    } else {
        percentile_f32(&mut lefts, 0.20)
    };
    let col_right = if rights.len() <= 3 {
        rights.iter().copied().fold(f32::NEG_INFINITY, f32::max)
    } else {
        percentile_f32(&mut rights, 0.85)
    };

    let mut steps: Vec<f32> = Vec::new();
    for w in indices.windows(2) {
        let a = &lines[w[0]];
        let b = &lines[w[1]];
        let avg_h = (a.ref_h + b.ref_h) * 0.5;
        let dy = b.center_y - a.center_y;
        if dy >= avg_h * 0.85 && dy <= avg_h * 2.6 {
            steps.push(dy);
        }
    }
    let has_normal_step = steps.len() >= 2;
    let avg_h_group =
        indices.iter().map(|&i| lines[i].ref_h).sum::<f32>() / (indices.len().max(1) as f32);
    let normal_step = if !steps.is_empty() {
        percentile_f32(&mut steps, 0.35)
    } else {
        avg_h_group * 1.25
    };

    ColumnGroup {
        col_left,
        col_right,
        col_width: (col_right - col_left).max(0.0),
        normal_step,
        has_normal_step,
    }
}

fn is_all_caps_heading(s: &str) -> bool {
    let mut letters = 0usize;
    for ch in s.chars() {
        if ch.is_alphabetic() {
            if ch.is_lowercase() {
                return false;
            }
            letters += 1;
        }
    }
    letters >= 4
}

fn has_lowercase(s: &str) -> bool {
    s.chars().any(|c| c.is_lowercase())
}

fn first_letter(s: &str) -> Option<char> {
    s.chars().find(|c| c.is_alphabetic())
}

fn ends_with_terminal_punct(s: &str) -> bool {
    let trimmed = s.trim_end_matches(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | '”' | '’' | ')' | ']' | '»')
    });
    matches!(
        trimmed.chars().last(),
        Some('.' | '!' | '?' | ';' | '\u{037E}' | '…')
    )
}

fn starts_unconditional_bullet(s: &str) -> bool {
    let mut chars = s.trim_start().chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let is_bullet = matches!(
        first,
        '-' | '•'
            | '●'
            | '○'
            | '▪'
            | '▫'
            | '■'
            | '□'
            | '▸'
            | '▹'
            | '►'
            | '◆'
            | '◇'
            | '❖'
            | '✓'
            | '✔'
            | '✗'
            | '✘'
            | '–'
            | '—'
            | '*'
            | '+'
    );
    if !is_bullet {
        return false;
    }
    chars.next().map(|c| c.is_whitespace()).unwrap_or(false)
}

fn starts_numbered_list(s: &str) -> bool {
    let t = s.trim_start();
    let t = t.strip_prefix('(').unwrap_or(t);
    let bytes = t.as_bytes();
    let mut i = 0usize;
    let mut seg_digits = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        seg_digits += 1;
        i += 1;
    }
    if !(1..=3).contains(&seg_digits) {
        return false;
    }
    // Optional hierarchical segments like 1.2.3
    while i < bytes.len() && bytes[i] == b'.' {
        let j = i + 1;
        let mut d = 0usize;
        while j + d < bytes.len() && bytes[j + d].is_ascii_digit() {
            d += 1;
        }
        if (1..=3).contains(&d) {
            i = j + d;
        } else {
            break;
        }
    }
    if i >= bytes.len() {
        return false;
    }
    let sep = bytes[i];
    if sep == b'.' || sep == b')' {
        return bytes
            .get(i + 1)
            .map(|&b| b == b' ' || b == b'\t')
            .unwrap_or(false);
    }
    false
}

fn starts_lettered_list(s: &str, allow_upper_dot: bool) -> bool {
    let t = s.trim_start();
    let has_open = t.starts_with('(');
    let mut chars = if has_open {
        t[1..].chars()
    } else {
        t.chars()
    };
    let Some(letter) = chars.next() else {
        return false;
    };
    let is_single_latin = letter.is_ascii_alphabetic() || letter == 'đ' || letter == 'Đ';
    if !is_single_latin {
        return false;
    }
    let Some(sep) = chars.next() else {
        return false;
    };
    let Some(ws) = chars.next() else {
        return false;
    };
    if !ws.is_whitespace() {
        return false;
    }
    if sep == ')' {
        return true;
    }
    if sep == '.' && !has_open && letter.is_uppercase() && allow_upper_dot {
        return true;
    }
    false
}

fn starts_roman_list(s: &str) -> bool {
    let t = s.trim_start();
    let Some(pos) = t.find(|c: char| c == '.' || c == ')') else {
        return false;
    };
    if pos == 0 || pos > 4 {
        return false;
    }
    let prefix = &t[..pos];
    let rest = &t[pos + 1..];
    if !rest.starts_with(char::is_whitespace) {
        return false;
    }
    matches!(
        prefix,
        "I" | "II" | "III" | "IV" | "V" | "VI" | "VII" | "VIII" | "IX" | "X" | "XI" | "XII"
    )
}

fn starts_structural_heading(s: &str) -> bool {
    let t = s.trim_start();
    let lower = t.to_lowercase();
    const PREFIXES: &[&str] = &[
        "điều ",
        "chương ",
        "mục ",
        "khoản ",
        "phần ",
        "phụ lục ",
        "bảng ",
        "hình ",
        "chapter ",
        "section ",
        "article ",
        "appendix ",
        "table ",
        "figure ",
    ];
    for p in PREFIXES {
        if let Some(rest) = lower.strip_prefix(p) {
            let first = rest.trim_start().chars().next();
            if let Some(c) = first {
                if c.is_ascii_digit() || matches!(c, 'i' | 'v' | 'x' | 'l' | 'c') {
                    return true;
                }
            }
        }
    }
    false
}

fn starts_any_list_marker(s: &str) -> bool {
    starts_unconditional_bullet(s)
        || starts_numbered_list(s)
        || starts_lettered_list(s, true)
        || starts_roman_list(s)
}

fn is_ordinal_index_token(s: &str) -> bool {
    let mut t = s.trim();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return false;
    }
    if (t.starts_with('(') && t.ends_with(')')) || (t.starts_with('[') && t.ends_with(']')) {
        t = &t[1..t.len() - 1];
    } else if let Some(stripped) = t
        .strip_suffix('.')
        .or_else(|| t.strip_suffix(')'))
        .or_else(|| t.strip_suffix(']'))
    {
        t = stripped;
    }
    if t.is_empty() {
        return false;
    }
    // 1. Number or dotted hierarchical number: 1, 12, 1.1, 1.2.3
    if t.split('.')
        .all(|seg| !seg.is_empty() && seg.len() <= 6 && seg.bytes().all(|b| b.is_ascii_digit()))
    {
        return true;
    }
    // 2. Single index letter: A-Z, a-z, đ, Đ
    let mut chars = t.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        if ch.is_ascii_alphabetic() || ch == 'đ' || ch == 'Đ' {
            return true;
        }
    }
    // 3. Canonical Roman numeral (1..89), case-consistent
    fn is_roman_upper(r: &str) -> bool {
        if r.is_empty() || !r.bytes().all(|b| matches!(b, b'I' | b'V' | b'X' | b'L')) {
            return false;
        }
        let mut rem = r;
        if let Some(s) = rem.strip_prefix("XL") {
            rem = s;
        } else {
            if let Some(s) = rem.strip_prefix('L') {
                rem = s;
            }
            let mut xs = 0;
            while let Some(s) = rem.strip_prefix('X') {
                rem = s;
                xs += 1;
            }
            if xs > 3 {
                return false;
            }
        }
        if let Some(s) = rem.strip_prefix("IX").or_else(|| rem.strip_prefix("IV")) {
            rem = s;
        } else {
            if let Some(s) = rem.strip_prefix('V') {
                rem = s;
            }
            let mut is = 0;
            while let Some(s) = rem.strip_prefix('I') {
                rem = s;
                is += 1;
            }
            if is > 3 {
                return false;
            }
        }
        rem.is_empty()
    }
    if is_roman_upper(t) {
        return true;
    }
    if t.bytes().all(|b| b.is_ascii_lowercase()) && is_roman_upper(&t.to_ascii_uppercase()) {
        return true;
    }
    false
}

fn looks_like_key_value_line(s: &str) -> bool {
    let t = s.trim();
    let Some(colon) = t.find(':') else {
        return false;
    };
    if colon < 2 || colon > 38 {
        return false;
    }
    let key = &t[..colon];
    let val = &t[colon + 1..];
    if val.is_empty() || !val.starts_with(char::is_whitespace) || val.trim().is_empty() {
        return false;
    }
    // Key should not contain sentence punctuation
    !key.contains('.') && !key.contains(';') && !key.contains('?') && !key.contains('!')
}

fn should_join_lines(
    a: &VisualLine,
    b: &VisualLine,
    group: &ColumnGroup,
    aspect: f32,
    h_ratio_floor: f32,
) -> bool {
    let avg_h = (a.ref_h + b.ref_h) * 0.5;
    let em_w = avg_h * aspect;
    let dy = b.center_y - a.center_y;

    // 1. Side-by-side segment at same vertical level or non-downward column jump
    if dy <= avg_h * 0.25 {
        return false;
    }

    // 2. Different horizontal columns
    if a.right.min(b.right) <= a.left.max(b.left) - em_w * 0.5 {
        return false;
    }

    // 3. Major font-size shift (heading <-> body, body <-> footnote)
    let h_ratio = a.ref_h.max(b.ref_h) / a.ref_h.min(b.ref_h).max(h_ratio_floor);
    if h_ratio > 1.32 {
        return false;
    }

    // 4. Vertical paragraph gap
    if group.has_normal_step {
        if dy > group.normal_step * 1.32 && (dy - group.normal_step) > avg_h * 0.25 {
            return false;
        }
        if dy > avg_h * 2.8 {
            return false;
        }
    } else if dy > avg_h * 1.95 {
        return false;
    }

    // 5. Table rows / multi-column headers / TOC dotted leaders
    if a.has_tabular_gap && b.has_tabular_gap {
        return false;
    }
    if a.text.contains("....")
        || b.text.contains("....")
        || a.text.contains(". . .")
        || b.text.contains(". . .")
    {
        return false;
    }

    // 5b. Narrow ordinal/index label columns (numbers, single letter, Roman numeral,
    //     optionally with '.', ')', ']', '(...)', '[...]') stay separate lines while
    //     ordinary wrapped prose words ("Đơn"/"vị", "Ghi"/"chú", "Số"/"lượng") still join.
    if group.col_width < em_w * 4.5
        && !a.ends_with_soft_hyphen
        && !a.text.ends_with('-')
        && is_ordinal_index_token(&a.text)
        && is_ordinal_index_token(&b.text)
    {
        return false;
    }

    // 6. List / bullet / numbered / section markers on line B
    if starts_unconditional_bullet(&b.text)
        || starts_numbered_list(&b.text)
        || starts_roman_list(&b.text)
    {
        return false;
    }
    let a_term = ends_with_terminal_punct(&a.text) || a.text.ends_with(':');
    let a_is_list = starts_any_list_marker(&a.text);
    let spare_right = group.col_right - a.right;
    let col_is_wide = group.col_width >= em_w * 10.0;
    let first_word_fits = col_is_wide && spare_right >= b.first_word_width + em_w * 1.2;

    if starts_lettered_list(&b.text, a_term || a_is_list || first_word_fits) {
        return false;
    }
    if starts_structural_heading(&b.text) && (a_term || first_word_fits || b.left > a.left + em_w)
    {
        return false;
    }

    // 7. Colon ending on line A (e.g., "Nơi nhận:", "Bao gồm:")
    if a.text.ends_with(':') {
        let b_starts_lower = first_letter(&b.text).map(|c| c.is_lowercase()).unwrap_or(false);
        if first_word_fits || !b_starts_lower {
            return false;
        }
    }

    // 8. ALL-CAPS heading followed by Mixed-Case line (e.g., "CỘNG HÒA..." / "Độc lập...")
    if is_all_caps_heading(&a.text)
        && has_lowercase(&b.text)
        && first_letter(&b.text).map(|c| c.is_uppercase()).unwrap_or(false)
    {
        return false;
    }

    // 9. Consecutive key-value form lines ("Họ và tên: ..." / "Ngày sinh: ...")
    if looks_like_key_value_line(&a.text) && looks_like_key_value_line(&b.text) {
        return false;
    }

    // 10. First-line paragraph indent on line B (excluding centered text and hanging list indents)
    let indent_delta = b.left - a.left;
    let a_center = (a.left + a.right) * 0.5;
    let b_center = (b.left + b.right) * 0.5;
    let a_width = a.right - a.left;
    let b_width = b.right - b.left;
    let is_centered_pair = (a_center - b_center).abs() <= em_w * 1.2
        && ((b.right < a.right - em_w * 0.6 && b.left > a.left + em_w * 0.6)
            || (a.right < b.right - em_w * 0.6 && a.left > b.left + em_w * 0.6));

    if is_centered_pair && a_width < b_width - b.first_word_width - em_w {
        // Short centered heading above a much wider centered line (e.g., "CHƯƠNG I" / "QUY ĐỊNH CHUNG")
        return false;
    }

    let is_hanging_list_continuation = a_is_list
        && !starts_any_list_marker(&b.text)
        && indent_delta > 0.0
        && indent_delta <= em_w * 4.5;

    if !is_centered_pair
        && !is_hanging_list_continuation
        && indent_delta >= em_w * 1.1
        && b.left > group.col_left + em_w * 0.9
    {
        return false;
    }

    // 11. Short line A ("first-word fit" test for flush-left paragraph endings & headings)
    if first_word_fits {
        if a_term {
            return false;
        }
        let b_starts_lower = first_letter(&b.text).map(|c| c.is_lowercase()).unwrap_or(false);
        let a_ends_mid_clause = matches!(a.text.chars().last(), Some(',' | '(' | '–' | '—' | '-'));
        let much_shorter = spare_right >= b.first_word_width + em_w * 2.5
            && a.right < group.col_right - group.col_width * 0.18;

        if much_shorter && !is_centered_pair && !a_ends_mid_clause {
            if !b_starts_lower || a_width < group.col_width * 0.35 {
                return false;
            }
        }
    }

    true
}

fn finalize_output_text(s: &str) -> String {
    let has_greek = s.chars().any(|c| {
        let u = c as u32;
        ((0x0370..=0x03FF).contains(&u) && u != 0x037E) || (0x1F00..=0x1FFF).contains(&u)
    });
    if !s.contains('\u{00AD}') && (has_greek || !s.contains('\u{037E}')) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch == '\u{00AD}' {
            // Intra-line U+00AD (commonly emitted by PDFium for Arial/Times CID '-' glyphs)
            // is a visible hyphen once line-break de-hyphenation has already run.
            out.push('-');
        } else if ch == '\u{037E}' && !has_greek {
            // Windows Arial/Times CID cmap maps ';' glyph to Greek Question Mark U+037E.
            out.push(';');
        } else {
            out.push(ch);
        }
    }
    out
}

fn join_two_line_texts(acc: &mut String, next_raw: &str, prev_ends_soft_hyphen: bool) {
    let next = next_raw.trim();
    if next.is_empty() {
        return;
    }
    if acc.is_empty() {
        acc.push_str(next);
        return;
    }

    let prev_trimmed = acc.trim_end();
    if prev_trimmed.len() != acc.len() {
        acc.truncate(prev_trimmed.len());
    }

    let next_first = next.chars().next();
    let mut rev_chars = acc.chars().rev();
    let last_ch = rev_chars.next();
    let prev_last_ch = rev_chars.next();

    // 1. Soft hyphen (\u00AD) or literal hyphen ('-' / '\u2010') at end of previous line
    if prev_ends_soft_hyphen || matches!(last_ch, Some('\u{00AD}' | '-' | '\u{2010}')) {
        let is_shy = last_ch == Some('\u{00AD}');
        let is_hyphen = is_shy || matches!(last_ch, Some('-' | '\u{2010}'));
        if is_hyphen {
            let before_is_ws = prev_last_ch.map(|c| c.is_whitespace()).unwrap_or(true);
            if !before_is_ws {
                let before_ascii_lower =
                    prev_last_ch.map(|c| c.is_ascii_lowercase()).unwrap_or(false);
                let next_ascii_lower = next_first.map(|c| c.is_ascii_lowercase()).unwrap_or(false);
                if before_ascii_lower && next_ascii_lower {
                    // English word-wrap hyphenation: "docu-" + "ment" -> "document"
                    acc.pop();
                    acc.push_str(next);
                    return;
                }
                // Compound/code hyphen: "NĐ-" + "CP" -> "NĐ-CP", "UTF-" + "8" -> "UTF-8"
                if is_shy {
                    acc.pop();
                    acc.push('-');
                }
                acc.push_str(next);
                return;
            }
            if is_shy {
                acc.pop();
                acc.push('-');
                acc.push(' ');
                acc.push_str(next);
                return;
            }
        }
    }

    // 2. Trailing slash (URLs or document codes like "30/2020/" + "NĐ-CP")
    if last_ch == Some('/') && !prev_last_ch.map(|c| c.is_whitespace()).unwrap_or(true) {
        acc.push_str(next);
        return;
    }

    // 3. CJK joins without space
    if last_ch.map(is_cjk_char).unwrap_or(false) && next_first.map(is_cjk_char).unwrap_or(false) {
        acc.push_str(next);
        return;
    }

    // 4. Standard continuous prose join
    acc.push(' ');
    acc.push_str(next);
}

fn assemble_flowing_lines(lines: &[VisualLine], aspect: f32, h_ratio_floor: f32) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let (groups, line_to_group) = build_column_groups(lines, aspect, h_ratio_floor);
    let mut out = String::new();

    for i in 0..lines.len() {
        let cur = &lines[i];
        if i == 0 {
            out.push_str(&cur.text);
            continue;
        }
        let prev = &lines[i - 1];
        let g_prev = line_to_group[i - 1];
        let g_cur = line_to_group[i];

        let both_horizontal = prev.dir == LineDir::Horizontal && cur.dir == LineDir::Horizontal;
        let avg_h = (prev.ref_h + cur.ref_h) * 0.5;
        let same_row_side_by_side = both_horizontal
            && (cur.center_y - prev.center_y).abs() <= avg_h * 0.5
            && cur.left >= prev.right - avg_h * aspect * 0.2;

        if same_row_side_by_side {
            out.push(' ');
            out.push_str(&cur.text);
        } else if both_horizontal
            && g_prev == g_cur
            && should_join_lines(prev, cur, &groups[g_cur], aspect, h_ratio_floor)
        {
            join_two_line_texts(&mut out, &cur.text, prev.ends_with_soft_hyphen);
        } else {
            out.push('\n');
            out.push_str(&cur.text);
        }
    }

    finalize_output_text(out.trim())
}

/// Reconstruct continuous, paragraph-aware flowing text from a `PageTextMap`.
///
/// `aspect` is `page_height_pt / page_width_pt` (e.g. `1.414` for portrait A4).
pub fn reconstruct_flowing_text(map: &PageTextMap, aspect: f32) -> String {
    let safe_aspect = if aspect.is_finite() && aspect > 0.1 && aspect < 10.0 {
        aspect
    } else {
        1.414
    };
    let h_ratio_floor = (0.0005 * page_floor_scale(map)).max(1e-5);
    let lines = build_visual_lines(map, safe_aspect);
    if !lines.is_empty() {
        return assemble_flowing_lines(&lines, safe_aspect, h_ratio_floor);
    }

    // Fallback when a PDF exposes Unicode text without valid character bounding boxes
    let mut fallback = String::with_capacity(map.text.len());
    let mut prev_nl = false;
    for ch in map.text.chars() {
        if is_ignorable_char(ch) {
            continue;
        }
        if ch == '\r' {
            continue;
        }
        if ch == '\n' {
            if !prev_nl && !fallback.is_empty() {
                fallback.push('\n');
                prev_nl = true;
            }
            continue;
        }
        prev_nl = false;
        if is_horizontal_space(ch) {
            if !fallback.ends_with(' ') && !fallback.ends_with('\n') {
                fallback.push(' ');
            }
        } else if is_soft_hyphen_char(ch) {
            fallback.push('\u{00AD}');
        } else {
            push_expanded_ligature(&mut fallback, ch);
        }
    }
    finalize_output_text(fallback.trim())
}

/// Returns true if an OCR word consists purely of baseline leader/rule characters
/// (dots, underscores, dashes, ellipsis) whose bounding boxes sit flat on the baseline
/// rather than spanning full character height.
pub(crate) fn is_ocr_leader_word(text: &str) -> bool {
    let mut has_non_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        has_non_ws = true;
        if !matches!(ch, '.' | '_' | '-' | '…' | '·' | '–' | '—') {
            return false;
        }
    }
    has_non_ws
}

/// Filter out leader-only words and abnormally flat boxes (`h < 0.55 * line_med_h`) before
/// fitting OCR line skew so dot/underscore fill lines never tilt straight administrative forms.
pub(crate) fn filter_ocr_slope_words(words: &[OcrWordBox], idxs: &[usize]) -> Vec<usize> {
    let mut hs: Vec<f32> = idxs
        .iter()
        .filter(|&&wi| !is_ocr_leader_word(&words[wi].text))
        .map(|&wi| words[wi].norm_rect.h)
        .collect();
    if hs.is_empty() {
        return Vec::new();
    }
    let med_h = median_f32(&mut hs);
    let min_h = med_h * 0.55;
    idxs.iter()
        .copied()
        .filter(|&wi| {
            !is_ocr_leader_word(&words[wi].text) && words[wi].norm_rect.h >= min_h
        })
        .collect()
}

/// Fit robust Theil-Sen normalized slope `dy_norm / dx_norm` for a set of word boxes.
fn fit_ocr_segment_slope_norm(words: &[OcrWordBox], idxs: &[usize]) -> Option<f32> {
    if idxs.len() < 4 {
        return None;
    }
    let pts: Vec<(f32, f32)> = idxs
        .iter()
        .map(|&wi| {
            let r = words[wi].norm_rect;
            (r.x + r.w * 0.5, r.y + r.h * 0.5)
        })
        .collect();
    let x_min = pts.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let x_max = pts.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let span_x = x_max - x_min;
    if span_x < 0.05 {
        return None;
    }
    let min_dx = (span_x * 0.15).max(0.02);
    let mut slopes = Vec::new();
    for i in 0..pts.len() {
        for j in (i + 1)..pts.len() {
            let dx = pts[j].0 - pts[i].0;
            if dx.abs() >= min_dx {
                slopes.push((pts[j].1 - pts[i].1) / dx);
            }
        }
    }
    if slopes.is_empty() {
        return None;
    }
    Some(median_f32(&mut slopes).clamp(-0.20, 0.20))
}

/// Group OCR word boxes into reading-order visual lines (returning indices into `words`).
///
/// Used both to align baselines when embedding invisible searchable OCR text layers
/// and to reconstruct continuous flowing paragraphs for OCR text copy.
pub fn group_ocr_words_into_lines(words: &[OcrWordBox]) -> Vec<Vec<usize>> {
    if words.is_empty() {
        return Vec::new();
    }

    struct OcrLineAccum {
        indices: Vec<usize>,
        tail_top: f32,
        tail_bottom: f32,
        tail_cy: f32,
        prev_top: f32,
        prev_bottom: f32,
        prev_cy: f32,
        ref_h: f32,
        last_x: f32,
        last_right: f32,
    }

    // Pass 1: local horizontal grouping of adjacent words.
    let mut groups: Vec<OcrLineAccum> = Vec::new();
    for (idx, wb) in words.iter().enumerate() {
        let r = wb.norm_rect;
        let top = r.y;
        let bottom = r.y + r.h;
        let cy = r.y + r.h * 0.5;
        let h = r.h.max(0.004);

        let mut matched = false;
        if let Some(last) = groups.last_mut() {
            let max_h = h.max(last.ref_h);
            let min_h = h.min(last.ref_h);
            let overlap_tail = bottom.min(last.tail_bottom) - top.max(last.tail_top);
            let overlap_prev = bottom.min(last.prev_bottom) - top.max(last.prev_top);
            let advancing_x = r.x >= last.last_x - max_h * 0.5;
            // Only apply the immediate-previous-word EMA-lag fallback (`prev_*`) between
            // horizontally close adjacent words so a descender at the end of Row 1 cannot pull
            // a distant column in Row 2 (when Row 2 Col 1 is blank) onto Row 1.
            let close_x = r.x - last.last_right <= max_h * 3.5;
            if advancing_x
                && (overlap_tail >= min_h * 0.30
                    || (cy - last.tail_cy).abs() <= max_h * 0.55
                    || (close_x
                        && (overlap_prev >= min_h * 0.35
                            || (cy - last.prev_cy).abs() <= max_h * 0.50)))
            {
                last.indices.push(idx);
                last.tail_top = last.tail_top * 0.65 + top * 0.35;
                last.tail_bottom = last.tail_bottom * 0.65 + bottom * 0.35;
                last.tail_cy = (last.tail_top + last.tail_bottom) * 0.5;
                last.prev_top = top;
                last.prev_bottom = bottom;
                last.prev_cy = cy;
                last.ref_h = (last.ref_h * 0.7 + h * 0.3).max(0.004);
                last.last_x = r.x;
                last.last_right = last.last_right.max(r.x + r.w);
                matched = true;
            }
        }

        if !matched {
            groups.push(OcrLineAccum {
                indices: vec![idx],
                tail_top: top,
                tail_bottom: bottom,
                tail_cy: cy,
                prev_top: top,
                prev_bottom: bottom,
                prev_cy: cy,
                ref_h: h,
                last_x: r.x,
                last_right: r.x + r.w,
            });
        }
    }

    let segs: Vec<Vec<usize>> = groups
        .into_iter()
        .map(|mut g| {
            g.indices.sort_by(|&a, &b| {
                words[a]
                    .norm_rect
                    .x
                    .partial_cmp(&words[b].norm_rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            g.indices
        })
        .collect();

    if segs.len() < 2 {
        return segs;
    }

    // Estimate page-wide normalized skew slope `dy_norm / dx_norm` strictly from trustworthy
    // long segments (>= 4 non-leader full-height words, span >= 0.22 of page width). Require at
    // least 2 long segments leaning in the same direction, unless every segment on the page
    // belongs to a single left-to-right advancing line.
    let mut long_slopes = Vec::new();
    for seg in &segs {
        let slope_idxs = filter_ocr_slope_words(words, seg);
        if slope_idxs.len() < 4 {
            continue;
        }
        let x_min = slope_idxs
            .iter()
            .map(|&wi| words[wi].norm_rect.x)
            .fold(f32::INFINITY, f32::min);
        let x_max = slope_idxs
            .iter()
            .map(|&wi| words[wi].norm_rect.x + words[wi].norm_rect.w)
            .fold(f32::NEG_INFINITY, f32::max);
        let span = x_max - x_min;
        if span >= 0.22 {
            if let Some(s) = fit_ocr_segment_slope_norm(words, &slope_idxs) {
                long_slopes.push(s);
            }
        }
    }

    let is_single_line_page = if segs.len() <= 1 {
        true
    } else {
        let seg_bounds: Vec<(f32, f32, f32, f32)> = segs
            .iter()
            .map(|seg| {
                let mut left = f32::INFINITY;
                let mut right = f32::NEG_INFINITY;
                let mut cys = Vec::with_capacity(seg.len());
                let mut hs = Vec::with_capacity(seg.len());
                for &wi in seg {
                    let r = words[wi].norm_rect;
                    left = left.min(r.x);
                    right = right.max(r.x + r.w);
                    cys.push(r.y + r.h * 0.5);
                    hs.push(r.h.max(0.004));
                }
                (left, right, median_f32(&mut cys), median_f32(&mut hs))
            })
            .collect();
        seg_bounds.windows(2).all(|w| {
            let (l0, r0, cy0, h0) = w[0];
            let (l1, _r1, cy1, h1) = w[1];
            let max_h = h0.max(h1);
            let dx = (l1 - l0).max(0.0);
            l1 >= r0 - max_h * 0.5 && (cy1 - cy0).abs() <= dx * 0.20 + max_h * 1.5
        })
    };

    let min_slope = 0.004f32;
    let page_slope_norm = if long_slopes.len() >= 2 {
        let med = median_f32(&mut long_slopes);
        let same_dir = long_slopes
            .iter()
            .filter(|&&s| s * med > 0.0 && s.abs() >= min_slope)
            .count();
        if med.abs() >= min_slope && same_dir >= 2 {
            med
        } else {
            0.0
        }
    } else if long_slopes.len() == 1 && is_single_line_page {
        if long_slopes[0].abs() >= min_slope {
            long_slopes[0]
        } else {
            0.0
        }
    } else {
        0.0
    };

    if page_slope_norm.abs() < min_slope {
        return segs;
    }

    // Pass 2: strictly reading-order adjacent merge — ONLY reunite two consecutive OCR segments
    // when the second lies to the right of the first and aligns on the same de-rotated baseline.
    // Never merge non-adjacent segments and never re-sort the OCR reading order of the page.
    struct SegMeta {
        indices: Vec<usize>,
        left: f32,
        right: f32,
        y_derot: f32,
        ref_h: f32,
    }

    let build_meta = |indices: Vec<usize>| -> SegMeta {
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut hs = Vec::with_capacity(indices.len());
        let mut yds = Vec::with_capacity(indices.len());
        for &wi in &indices {
            let r = words[wi].norm_rect;
            let cx = r.x + r.w * 0.5;
            let cy = r.y + r.h * 0.5;
            left = left.min(r.x);
            right = right.max(r.x + r.w);
            hs.push(r.h.max(0.004));
            yds.push(cy - page_slope_norm * cx);
        }
        SegMeta {
            indices,
            left,
            right,
            y_derot: median_f32(&mut yds),
            ref_h: median_f32(&mut hs).max(0.004),
        }
    };

    let mut merged: Vec<SegMeta> = Vec::with_capacity(segs.len());
    for seg_idxs in segs {
        let seg = build_meta(seg_idxs);
        let merge_with_prev = merged.last().is_some_and(|cur| {
            let max_h = seg.ref_h.max(cur.ref_h);
            let min_h = seg.ref_h.min(cur.ref_h).max(0.0005);
            max_h / min_h <= 1.55
                && seg.left >= cur.right - max_h * 0.5
                && (seg.y_derot - cur.y_derot).abs() <= max_h * 0.48
        });
        if merge_with_prev {
            let cur = merged.last_mut().unwrap();
            let mut combined = std::mem::take(&mut cur.indices);
            combined.extend(seg.indices);
            combined.sort_by(|&a, &b| {
                words[a]
                    .norm_rect
                    .x
                    .partial_cmp(&words[b].norm_rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            *cur = build_meta(combined);
        } else {
            merged.push(seg);
        }
    }

    merged.into_iter().map(|m| m.indices).collect()
}

/// Reconstruct continuous flowing paragraphs from OCR word boxes.
pub fn reconstruct_ocr_words_text(words: &[OcrWordBox], aspect: f32) -> String {
    let safe_aspect = if aspect.is_finite() && aspect > 0.1 && aspect < 10.0 {
        aspect
    } else {
        1.414
    };
    let line_groups = group_ocr_words_into_lines(words);
    if line_groups.is_empty() {
        return String::new();
    }

    let mut visual_lines = Vec::with_capacity(line_groups.len());
    for idxs in line_groups {
        if idxs.is_empty() {
            continue;
        }
        let mut text = String::new();
        let mut left = f32::INFINITY;
        let mut right = f32::NEG_INFINITY;
        let mut heights = Vec::with_capacity(idxs.len());
        let mut centers_y = Vec::with_capacity(idxs.len());
        let mut has_tabular_gap = false;
        let mut prev_right: Option<f32> = None;

        for (pos, &wi) in idxs.iter().enumerate() {
            let wb = &words[wi];
            let r = wb.norm_rect;
            let trimmed = wb.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(pr) = prev_right {
                let em_w = r.h.max(0.004) * safe_aspect;
                if r.x - pr >= (em_w * 3.5).max(0.045) {
                    has_tabular_gap = true;
                }
            }
            if pos > 0 && !text.is_empty() {
                text.push(' ');
            }
            text.push_str(trimmed);
            left = left.min(r.x);
            right = right.max(r.x + r.w);
            heights.push(r.h.max(0.004));
            centers_y.push(r.y + r.h * 0.5);
            prev_right = Some(r.x + r.w);
        }

        if text.is_empty() {
            continue;
        }
        let ref_h = median_f32(&mut heights).max(0.004);
        let center_y = median_f32(&mut centers_y);
        let first_word_width = words[idxs[0]].norm_rect.w.max(0.0);
        let ends_with_soft_hyphen = text.ends_with('\u{00AD}');

        visual_lines.push(VisualLine {
            text,
            dir: LineDir::Horizontal,
            left,
            right,
            center_y,
            ref_h,
            first_word_width,
            ends_with_soft_hyphen,
            has_tabular_gap,
        });
    }

    assemble_flowing_lines(&visual_lines, safe_aspect, 0.0005)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_synthetic_line(
        map: &mut PageTextMap,
        line_text: &str,
        x_start: f32,
        y: f32,
        char_w: f32,
        char_h: f32,
        append_crlf: bool,
    ) {
        let mut x = x_start;
        for ch in line_text.chars() {
            map.text.push(ch);
            if ch == ' ' {
                map.rects.push([0.0, 0.0, 0.0, 0.0]);
            } else {
                map.rects.push([x, y, char_w, char_h]);
            }
            x += char_w;
        }
        if append_crlf {
            map.text.push('\r');
            map.rects.push([0.0, 0.0, 0.0, 0.0]);
            map.text.push('\n');
            map.rects.push([0.0, 0.0, 0.0, 0.0]);
        }
    }

    #[test]
    fn joins_wrapped_vietnamese_paragraphs_and_preserves_paragraph_breaks() {
        let mut map = PageTextMap::default();
        let cw = 0.011;
        let ch = 0.015;
        // Paragraph 1 (first-line indent 0.18, wraps to 0.12)
        push_synthetic_line(
            &mut map,
            "Căn cứ Luật Tổ chức chính quyền địa phương ngày 19 tháng 6 năm",
            0.18,
            0.200,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "2015; Luật sửa đổi, bổ sung một số điều của Luật Tổ chức Chính phủ",
            0.12,
            0.220,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "và Luật Tổ chức chính quyền địa phương ngày 22 tháng 11 năm 2019;",
            0.12,
            0.240,
            cw,
            ch,
            true,
        );
        // Paragraph 2 (first-line indent 0.18)
        push_synthetic_line(
            &mut map,
            "Căn cứ Nghị định số 30/2020/NĐ-CP ngày 05 tháng 3 năm 2020 của",
            0.18,
            0.260,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "Chính phủ về công tác văn thư;",
            0.12,
            0.280,
            cw,
            ch,
            false,
        );

        let out = reconstruct_flowing_text(&map, 1.414);
        assert_eq!(
            out,
            "Căn cứ Luật Tổ chức chính quyền địa phương ngày 19 tháng 6 năm 2015; Luật sửa đổi, bổ sung một số điều của Luật Tổ chức Chính phủ và Luật Tổ chức chính quyền địa phương ngày 22 tháng 11 năm 2019;\nCăn cứ Nghị định số 30/2020/NĐ-CP ngày 05 tháng 3 năm 2020 của Chính phủ về công tác văn thư;"
        );
    }

    #[test]
    fn eliminates_mid_line_pdfium_crlf_and_ocr_baseline_jitter() {
        let mut map = PageTextMap::default();
        let words = [
            ("Cộng", 0.12, 0.200, 0.018),
            ("hòa", 0.21, 0.203, 0.014),
            ("xã", 0.28, 0.205, 0.012),
            ("hội", 0.34, 0.201, 0.016),
            ("chủ", 0.41, 0.202, 0.015),
            ("nghĩa", 0.48, 0.200, 0.018),
        ];
        for (w, x0, y0, h0) in words {
            push_synthetic_line(&mut map, w, x0, y0, 0.014, h0, true);
        }

        let out = reconstruct_flowing_text(&map, 1.414);
        assert_eq!(out, "Cộng hòa xã hội chủ nghĩa");
    }

    #[test]
    fn preserves_list_items_and_joins_hanging_indent_continuations() {
        let mut map = PageTextMap::default();
        let cw = 0.011;
        let ch = 0.015;
        push_synthetic_line(
            &mut map,
            "1. Các cơ quan, tổ chức có trách nhiệm triển khai thực hiện nghiêm",
            0.12,
            0.200,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "túc quyết định này kể từ ngày ký ban hành.",
            0.155,
            0.220,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "2. Chánh Văn phòng UBND tỉnh chịu trách nhiệm thi hành.",
            0.12,
            0.240,
            cw,
            ch,
            true,
        );
        push_synthetic_line(&mut map, "- Như trên;", 0.12, 0.260, cw, ch, true);
        push_synthetic_line(&mut map, "- Lưu: VT.", 0.12, 0.280, cw, ch, false);

        let out = reconstruct_flowing_text(&map, 1.414);
        assert_eq!(
            out,
            "1. Các cơ quan, tổ chức có trách nhiệm triển khai thực hiện nghiêm túc quyết định này kể từ ngày ký ban hành.\n2. Chánh Văn phòng UBND tỉnh chịu trách nhiệm thi hành.\n- Như trên;\n- Lưu: VT."
        );
    }

    #[test]
    fn dehyphenates_english_words_and_preserves_vietnamese_document_codes() {
        let mut map = PageTextMap::default();
        let cw = 0.012;
        let ch = 0.015;
        push_synthetic_line(
            &mut map,
            "High-performance PDF render-",
            0.12,
            0.200,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "ing per Nghị định 30/2020/NĐ-",
            0.12,
            0.220,
            cw,
            ch,
            true,
        );
        push_synthetic_line(&mut map, "CP and UTF-", 0.12, 0.240, cw, ch, true);
        push_synthetic_line(&mut map, "8 encoding.", 0.12, 0.260, cw, ch, false);

        let out = reconstruct_flowing_text(&map, 1.414);
        assert_eq!(
            out,
            "High-performance PDF rendering per Nghị định 30/2020/NĐ-CP and UTF-8 encoding."
        );
    }

    #[test]
    fn keeps_all_caps_heading_separate_from_mixed_case_motto() {
        let mut map = PageTextMap::default();
        let cw = 0.012;
        let ch = 0.014;
        push_synthetic_line(
            &mut map,
            "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM",
            0.44,
            0.100,
            cw,
            ch,
            true,
        );
        push_synthetic_line(
            &mut map,
            "Độc lập - Tự do - Hạnh phúc",
            0.49,
            0.118,
            cw,
            ch,
            false,
        );

        let out = reconstruct_flowing_text(&map, 1.414);
        assert_eq!(
            out,
            "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM\nĐộc lập - Tự do - Hạnh phúc"
        );
    }

    #[test]
    fn preserves_mid_word_vietnamese_split_without_inserting_space() {
        let mut map = PageTextMap::default();
        // Simulate font fallback splitting "chính" into "ch" + CRLF + "í" + CRLF + "nh" at adjacent x
        push_synthetic_line(&mut map, "ch", 0.120, 0.200, 0.012, 0.015, true);
        push_synthetic_line(&mut map, "í", 0.144, 0.200, 0.008, 0.015, true);
        push_synthetic_line(&mut map, "nh", 0.152, 0.200, 0.012, 0.015, true);
        push_synthetic_line(&mut map, "sách", 0.190, 0.200, 0.012, 0.015, false);

        let out = reconstruct_flowing_text(&map, 1.414);
        assert_eq!(out, "chính sách");
    }

    #[test]
    fn keeps_single_char_vertical_number_column_as_horizontal_lines() {
        let mut map = PageTextMap::default();
        // Normal upright single-digit column "1", "2", "3" stacked vertically must NOT be
        // misclassified as a single 270°-rotated vertical word "123".
        push_synthetic_line(&mut map, "1", 0.10, 0.200, 0.008, 0.015, true);
        push_synthetic_line(&mut map, "2", 0.10, 0.226, 0.008, 0.015, true);
        push_synthetic_line(&mut map, "3", 0.10, 0.252, 0.008, 0.015, false);

        let lines = build_visual_lines(&map, 1.414);
        assert_eq!(lines.len(), 3);
        assert!(lines.iter().all(|l| l.dir == LineDir::Horizontal));
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            vec!["1", "2", "3"]
        );
        assert_eq!(reconstruct_flowing_text(&map, 1.414), "1\n2\n3");
    }

    #[test]
    fn uses_explicit_char_angles_before_shape_fallback() {
        let mut map = PageTextMap::default();
        // Tightly stacked upright digits (1.15x leading, bottom-to-top) with explicit 0° angles
        for (i, ch) in ['3', '2', '1'].iter().enumerate() {
            map.text.push(*ch);
            map.rects.push([0.10, 0.24 - i as f32 * 0.016, 0.013, 0.0155]);
            map.angles.push(0.0);
        }
        assert_eq!(reconstruct_flowing_text(&map, 1.414), "3\n2\n1");

        // Same geometry but with explicit 270° CW (90° CCW) visual angles -> single vertical-up line
        map.angles.fill(270.0);
        let lines = build_visual_lines(&map, 1.414);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].dir, LineDir::VerticalUp);
        assert_eq!(lines[0].text, "321");
    }

    #[test]
    fn groups_skewed_ocr_line_across_wide_300_to_400pt_gap() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        // 2.2° tilted line with 350 pt gap between left 3 words and right 2 words
        let slope = 2.2f32.to_radians().tan();
        let make_word = |txt: &str, x_pt: f32, w_pt: f32, y0_pt: f32| -> OcrWordBox {
            let cx = x_pt + w_pt * 0.5;
            let cy = y0_pt + (cx - 40.0) * slope;
            OcrWordBox {
                text: txt.to_string(),
                norm_rect: crate::types::NormRect {
                    x: x_pt / page_w,
                    y: (cy - 7.0) / page_h,
                    w: w_pt / page_w,
                    h: 14.0 / page_h,
                },
            }
        };
        let words = vec![
            // Left segment of 4 words spanning >= 0.22 of page width, followed by a 310 pt gap
            make_word("Muc", 40.0, 28.0, 200.0),
            make_word("luc", 74.0, 24.0, 200.0),
            make_word("chinh", 104.0, 42.0, 200.0),
            make_word("thuc", 152.0, 36.0, 200.0),
            // 310 pt empty gap: next word starts at x = 498 pt (dy ~ 15.5 pt > 0.55 * 14 pt)
            make_word("Trang", 498.0, 36.0, 200.0),
            make_word("12", 540.0, 18.0, 200.0),
        ];
        let groups = group_ocr_words_into_lines(&words);
        assert_eq!(
            groups.len(),
            1,
            "skewed 2.2° OCR line with 310 pt gap was split into {} groups: {groups:?}",
            groups.len()
        );
        assert_eq!(groups[0], vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn two_column_ocr_pages_straight_and_skewed_preserve_columns_and_reading_order() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        for &tilt_deg in &[0.0f32, 0.5, 1.0, 3.0] {
            let slope = tilt_deg.to_radians().tan();
            let mut words: Vec<OcrWordBox> = Vec::new();
            let mut expected_order: Vec<String> = Vec::new();
            // Column 1 (x = 40..265 pt, 6 lines of 4 words, line step 22 pt)
            for row in 0..6usize {
                let y0 = 140.0 + row as f32 * 22.0;
                for w_i in 0..4usize {
                    let x_pt = 40.0 + w_i as f32 * 56.0;
                    let w_pt = 44.0;
                    let cx = x_pt + w_pt * 0.5;
                    let cy = y0 + (cx - 40.0) * slope;
                    let txt = format!("L{row}w{w_i}");
                    expected_order.push(txt.clone());
                    words.push(OcrWordBox {
                        text: txt,
                        norm_rect: crate::types::NormRect {
                            x: x_pt / page_w,
                            y: (cy - 6.0) / page_h,
                            w: w_pt / page_w,
                            h: 12.0 / page_h,
                        },
                    });
                }
            }
            // Column 2 (x = 320..545 pt, 6 lines of 4 words, DIFFERENT line step 25 pt)
            for row in 0..6usize {
                let y0 = 140.0 + row as f32 * 25.0;
                for w_i in 0..4usize {
                    let x_pt = 320.0 + w_i as f32 * 56.0;
                    let w_pt = 44.0;
                    let cx = x_pt + w_pt * 0.5;
                    let cy = y0 + (cx - 40.0) * slope;
                    let txt = format!("R{row}w{w_i}");
                    expected_order.push(txt.clone());
                    words.push(OcrWordBox {
                        text: txt,
                        norm_rect: crate::types::NormRect {
                            x: x_pt / page_w,
                            y: (cy - 6.0) / page_h,
                            w: w_pt / page_w,
                            h: 12.0 / page_h,
                        },
                    });
                }
            }
            let groups = group_ocr_words_into_lines(&words);
            assert_eq!(
                groups.len(),
                12,
                "tilt={tilt_deg}°: two-column page merged columns (got {} lines instead of 12): {groups:?}",
                groups.len()
            );
            let emitted: Vec<String> = groups
                .iter()
                .flat_map(|g| g.iter().map(|&i| words[i].text.clone()))
                .collect();
            assert_eq!(
                emitted, expected_order,
                "tilt={tilt_deg}°: OCR reading order was scrambled"
            );
        }
    }

    #[test]
    fn straight_table_with_vietnamese_1_2_word_cells_does_not_cross_row_merge() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let mk = |txt: &str, x_pt: f32, y_pt: f32, w_pt: f32, h_pt: f32| OcrWordBox {
            text: txt.into(),
            norm_rect: crate::types::NormRect {
                x: x_pt / page_w,
                y: y_pt / page_h,
                w: w_pt / page_w,
                h: h_pt / page_h,
            },
        };
        // Exact A.1 case (3): straight 0° table read column-by-column by OCR:
        // left column 2-word Vietnamese cells (descender +3 pt on 2nd word -> fake +0.0424 slope),
        // right column 1-word numeric cells ("100", "200").
        let words = vec![
            mk("Mục", 40.0, 200.0, 32.0, 11.0),
            mk("gặp", 88.0, 203.0, 32.0, 11.0),
            mk("CỘNG", 40.0, 218.0, 36.0, 11.0),
            mk("gặp", 88.0, 221.0, 32.0, 11.0),
            mk("100", 450.0, 200.0, 32.0, 12.0),
            mk("200", 450.0, 218.0, 32.0, 12.0),
        ];
        let groups = group_ocr_words_into_lines(&words);
        // Row 1 Col 1 ("Mục", "gặp") must NEVER cross-row merge with Row 2 Col 2 ("200")!
        assert_eq!(
            groups.len(),
            4,
            "straight Vietnamese table cross-row merged into {groups:?}"
        );
        let emitted: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.iter().map(|&i| words[i].text.as_str()))
            .collect();
        assert_eq!(emitted, vec!["Mục", "gặp", "CỘNG", "gặp", "100", "200"]);
    }

    #[test]
    fn narrow_column_joins_prose_words_but_keeps_ordinal_labels_separate() {
        let aspect = 841.89 / 595.28;
        let ch = 12.0 / 841.89; // 12 pt on A4
        let cw = 7.0 / 595.28;  // ~7 pt char width (narrow column ~50-60 pt < 4.5 em)

        // Real words in narrow table header / narrow column MUST join (A.6)
        for (lines_in, expected) in [
            (vec!["Đơn", "vị"], "Đơn vị"),
            (vec!["Ghi", "chú"], "Ghi chú"),
            (vec!["Số", "lượng"], "Số lượng"),
            (vec!["Document", "approval", "status"], "Document approval status"),
        ] {
            let mut map = PageTextMap::default();
            for (i, ln) in lines_in.iter().enumerate() {
                push_synthetic_line(
                    &mut map,
                    ln,
                    0.10,
                    0.20 + i as f32 * (ch * 1.25),
                    cw,
                    ch,
                    i + 1 < lines_in.len(),
                );
            }
            let out = reconstruct_flowing_text(&map, aspect);
            assert_eq!(
                out, expected,
                "narrow column words {lines_in:?} should join like 1.0.1, got {out:?}"
            );
        }

        // Ordinal/index label columns MUST stay split across lines (A.6)
        for (lines_in, expected) in [
            (vec!["1", "2", "3"], "1\n2\n3"),
            (vec!["1.", "2.", "3."], "1.\n2.\n3."),
            (vec!["(1)", "(2)"], "(1)\n(2)"),
            (vec!["[1]", "[2]"], "[1]\n[2]"),
            (vec!["1.1", "1.2"], "1.1\n1.2"),
            (vec!["A", "B", "C"], "A\nB\nC"),
            (vec!["a)", "b)", "đ)"], "a)\nb)\nđ)"),
            (vec!["I", "II", "III", "IV"], "I\nII\nIII\nIV"),
            (vec!["I.", "II."], "I.\nII."),
        ] {
            let mut map = PageTextMap::default();
            for (i, ln) in lines_in.iter().enumerate() {
                push_synthetic_line(
                    &mut map,
                    ln,
                    0.10,
                    0.20 + i as f32 * (ch * 1.25),
                    cw,
                    ch,
                    i + 1 < lines_in.len(),
                );
            }
            let out = reconstruct_flowing_text(&map, aspect);
            assert_eq!(
                out, expected,
                "ordinal column {lines_in:?} should stay separate lines, got {out:?}"
            );
        }
    }

    #[test]
    fn cad_6000pt_tiny_2pt_period_and_multiline_are_preserved() {
        let page_w = 6000.0f32;
        let page_h = 4000.0f32;
        let aspect = page_h / page_w;
        let mut map = PageTextMap {
            page_width_pt: Some(page_w),
            page_height_pt: Some(page_h),
            ..Default::default()
        };
        // 2 pt glyphs on 6000x4000 pt CAD sheet: period width ~ 0.45 pt -> 7.5e-5 < 0.0001
        let glyphs: &[(char, f32, f32)] = &[
            ('1', 100.0, 1.1),
            ('.', 101.1, 0.45),
            ('2', 101.6, 1.1),
            (' ', 102.7, 0.55),
            ('m', 103.3, 1.6),
            ('m', 105.0, 1.6),
        ];
        for &(ch, x_pt, w_pt) in glyphs {
            map.text.push(ch);
            map.rects.push([x_pt / page_w, 100.0 / page_h, w_pt / page_w, 2.0 / page_h]);
            map.angles.push(0.0);
        }
        assert_eq!(reconstruct_flowing_text(&map, aspect), "1.2 mm");
    }

    #[test]
    fn tight_box_punctuation_prefixes_on_a4_do_not_split_characters() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let aspect = page_h / page_w;
        for word in ["-10", "\"Hi\"", "--note", "__init", "...Hello"] {
            let mut map = PageTextMap::default();
            let mut x = 72.0f32;
            for ch in word.chars() {
                let is_low = matches!(ch, '-' | '"' | '_' | '.');
                let gw = if is_low { 3.0 } else { 5.2 };
                let gh = if is_low { 1.0 } else { 7.5 };
                let gy = if is_low { 125.0 } else { 120.0 };
                map.text.push(ch);
                map.rects.push([x / page_w, gy / page_h, gw / page_w, gh / page_h]);
                map.angles.push(0.0);
                x += gw + 0.55;
            }
            let out = reconstruct_flowing_text(&map, aspect);
            assert_eq!(
                out, word,
                "tight-box A4 line {word:?} got mangled into {out:?}"
            );
        }
    }

    #[test]
    fn straight_ocr_table_empty_col1_row2_does_not_merge_into_descender_row1() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let mk = |txt: &str, x_pt: f32, y_pt: f32, w_pt: f32, h_pt: f32| OcrWordBox {
            text: txt.into(),
            norm_rect: crate::types::NormRect {
                x: x_pt / page_w,
                y: y_pt / page_h,
                w: w_pt / page_w,
                h: h_pt / page_h,
            },
        };
        // Straight 0° table: Row 1 starts with normal words (cy ~ 202.5) and ends with a descender
        // word at x=100 (y=200, h=14 -> prev_cy=207, tail_cy~204). Row 2 Col 1 is empty, so Row 2
        // begins in Col 2 at x=250 (y=208, h=12 -> cy=214). Pass 1 must NOT merge Row 2 into Row 1!
        let words = vec![
            mk("STT", 40.0, 197.0, 28.0, 11.0),
            mk("Muc", 72.0, 197.0, 24.0, 11.0),
            mk("quyet", 100.0, 200.0, 40.0, 14.0),
            mk("200", 250.0, 208.0, 32.0, 12.0),
        ];
        let groups = group_ocr_words_into_lines(&words);
        assert_eq!(
            groups.len(),
            2,
            "straight OCR table wrongly merged Row 2 Col 2 into Row 1 across column gap: {groups:?}"
        );
        assert_eq!(groups[0], vec![0, 1, 2]);
        assert_eq!(groups[1], vec![3]);
    }

    #[test]
    fn skewed_single_line_split_into_three_segments_reunites() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let slope = 3.0f32.to_radians().tan();
        let mk = |txt: &str, x_pt: f32, w_pt: f32| {
            let cx = x_pt + w_pt * 0.5;
            let cy = 220.0 + (cx - 40.0) * slope;
            OcrWordBox {
                text: txt.into(),
                norm_rect: crate::types::NormRect {
                    x: x_pt / page_w,
                    y: (cy - 4.5) / page_h,
                    w: w_pt / page_w,
                    h: 9.0 / page_h,
                },
            }
        };
        // 1 long segment (4 words spanning 140 pt >= 0.22*595) + 170 pt gap (dy ~ 9 pt > 0.55*9)
        // + mid 2-word segment + 145 pt gap (dy ~ 8 pt > 0.55*9) + right 2-word segment -> 3 Pass-1 segments!
        let words = vec![
            mk("Muc", 40.0, 28.0),
            mk("luc", 74.0, 24.0),
            mk("chinh", 104.0, 34.0),
            mk("thuc", 144.0, 36.0),
            mk("Phan", 350.0, 28.0),
            mk("II", 382.0, 12.0),
            mk("Trang", 535.0, 30.0),
            mk("12", 569.0, 14.0),
        ];
        let groups = group_ocr_words_into_lines(&words);
        assert_eq!(
            groups.len(),
            1,
            "3-segment skewed 3.0° OCR line failed to reunite: {groups:?}"
        );
        assert_eq!(groups[0], vec![0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn vertical_near_square_glyphs_without_angles_stay_joined() {
        let aspect = 1.414f32;
        // 270° VerticalUp "MWMW" with near-square glyphs (w = 0.020, h*aspect = 0.0198 < w/1.05) and empty angles
        let mut up = PageTextMap::default();
        for (i, ch) in "MWMW".chars().enumerate() {
            up.text.push(ch);
            up.rects.push([0.20, 0.50 - i as f32 * 0.015, 0.020, 0.014]);
        }
        assert_eq!(reconstruct_flowing_text(&up, aspect), "MWMW");

        // 90° VerticalDown "MWMW" with tight gap (0.001) and empty angles
        let mut down = PageTextMap::default();
        for (i, ch) in "MWMW".chars().enumerate() {
            down.text.push(ch);
            down.rects.push([0.20, 0.30 + i as f32 * 0.015, 0.020, 0.014]);
        }
        assert_eq!(reconstruct_flowing_text(&down, aspect), "MWMW");
    }

    #[test]
    fn straight_form_with_dot_leaders_does_not_infer_fake_slope_or_merge_rows() {
        let page_w = 595.28f32;
        let page_h = 841.89f32;
        let mk = |txt: &str, x_pt: f32, y_pt: f32, w_pt: f32, h_pt: f32| OcrWordBox {
            text: txt.into(),
            norm_rect: crate::types::NormRect {
                x: x_pt / page_w,
                y: y_pt / page_h,
                w: w_pt / page_w,
                h: h_pt / page_h,
            },
        };
        // Straight 0° form where Row 1 ends with a low-box dot leader (`h=3 pt` at baseline)
        // and Row 2 starts further right (`x=360`, slightly lower `y=152`). Fake positive slope
        // from the dot leader would wrongly pull Row 2 onto Row 1.
        let words = vec![
            mk("Họ", 50.0, 140.0, 24.0, 12.0),
            mk("và", 78.0, 140.0, 20.0, 12.0),
            mk("tên:", 102.0, 140.0, 26.0, 12.0),
            mk("..........", 132.0, 149.0, 110.0, 3.0),
            mk("Năm", 360.0, 152.0, 30.0, 12.0),
            mk("sinh:", 394.0, 152.0, 30.0, 12.0),
            mk("Đơn", 50.0, 168.0, 24.0, 12.0),
            mk("vị:", 78.0, 168.0, 20.0, 12.0),
            mk("số", 102.0, 168.0, 20.0, 12.0),
            mk("..........", 126.0, 177.0, 116.0, 3.0),
        ];
        let groups = group_ocr_words_into_lines(&words);
        assert_eq!(
            groups.len(),
            3,
            "straight dot-leader form wrongly merged separate row via fake slope: {groups:?}"
        );
    }
}
