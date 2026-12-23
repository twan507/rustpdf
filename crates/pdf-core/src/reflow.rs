use crate::fonts;
use crate::objects;
use crate::pdfium_ffi::{
    to_utf16_null, FpdfDocument, FpdfFont, FsMatrix, OwnedDoc, OwnedPage, PdfiumApi,
    FPDF_FONT_TRUETYPE,
};
use crate::types::{
    NormRect, PageObjectInfo, ParagraphInfo, ParagraphLineInfo, ParagraphRunInfo,
    ParagraphRunInput, PdfError, PdfResult, ReplaceParagraphReq,
};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_int, c_uint};

#[derive(Debug, Clone, Copy)]
struct HSep {
    y: f32,
    x1: f32,
    x2: f32,
}

#[derive(Debug, Clone, Copy)]
struct VSep {
    x: f32,
    y1: f32,
    y2: f32,
}

#[derive(Debug, Clone)]
struct VisualLine {
    obj_indices: Vec<usize>,
    norm_rect: NormRect,
    pdf_bounds: [f32; 4],
    baseline_norm: [f32; 2],
    text: String,
    font_name: String,
    font_size: f32,
    bold: bool,
    italic: bool,
    fill_rgba: [u8; 4],
    angle_deg: f32,
    runs: Vec<ParagraphRunInfo>,
    block: Option<String>,
}

fn union_norm(a: NormRect, b: NormRect) -> NormRect {
    let min_x = a.x.min(b.x);
    let min_y = a.y.min(b.y);
    let max_x = (a.x + a.w).max(b.x + b.w);
    let max_y = (a.y + a.h).max(b.y + b.h);
    NormRect {
        x: min_x,
        y: min_y,
        w: (max_x - min_x).max(0.001),
        h: (max_y - min_y).max(0.001),
    }
}

fn union_bounds(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn angle_diff_deg(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

fn collect_separators(
    all_objs: &[PageObjectInfo],
    disp_w: f32,
    disp_h: f32,
) -> (Vec<HSep>, Vec<VSep>) {
    let mut h_seps = Vec::new();
    let mut v_seps = Vec::new();

    for obj in all_objs {
        if obj.obj_type != "path" {
            continue;
        }
        let mut had_seg = false;
        if let Some(ref segs) = obj.path_hit_segments {
            for &[x1, y1, x2, y2] in segs {
                had_seg = true;
                let dx = (x2 - x1).abs();
                let dy = (y2 - y1).abs();
                if dy <= 0.008 && dx >= 0.04 {
                    h_seps.push(HSep {
                        y: (y1 + y2) * 0.5,
                        x1: x1.min(x2),
                        x2: x1.max(x2),
                    });
                } else if dx <= 0.008 && dy >= 0.03 {
                    v_seps.push(VSep {
                        x: (x1 + x2) * 0.5,
                        y1: y1.min(y2),
                        y2: y1.max(y2),
                    });
                }
            }
        }

        let nr = obj.norm_rect;
        if nr.h * disp_h <= 4.5 && nr.w >= 0.06 {
            h_seps.push(HSep {
                y: nr.y + nr.h * 0.5,
                x1: nr.x,
                x2: nr.x + nr.w,
            });
        } else if nr.w * disp_w <= 4.5 && nr.h >= 0.03 {
            v_seps.push(VSep {
                x: nr.x + nr.w * 0.5,
                y1: nr.y,
                y2: nr.y + nr.h,
            });
        } else if !had_seg && nr.w >= 0.05 && nr.h >= 0.015 {
            h_seps.push(HSep {
                y: nr.y,
                x1: nr.x,
                x2: nr.x + nr.w,
            });
            h_seps.push(HSep {
                y: nr.y + nr.h,
                x1: nr.x,
                x2: nr.x + nr.w,
            });
            v_seps.push(VSep {
                x: nr.x,
                y1: nr.y,
                y2: nr.y + nr.h,
            });
            v_seps.push(VSep {
                x: nr.x + nr.w,
                y1: nr.y,
                y2: nr.y + nr.h,
            });
        }
    }

    (h_seps, v_seps)
}

fn crosses_h_sep(y1: f32, y2: f32, x_min: f32, x_max: f32, h_seps: &[HSep]) -> bool {
    let ya = y1.min(y2);
    let yb = y1.max(y2);
    if yb - ya <= 0.004 {
        return false;
    }
    h_seps.iter().any(|s| {
        s.y > ya + 0.002 && s.y < yb - 0.002 && (s.x2.min(x_max) - s.x1.max(x_min)) > 0.01
    })
}

fn crosses_v_sep(x1: f32, x2: f32, y_min: f32, y_max: f32, v_seps: &[VSep]) -> bool {
    let xa = x1.min(x2);
    let xb = x1.max(x2);
    if xb - xa <= 0.004 {
        return false;
    }
    v_seps.iter().any(|s| {
        s.x > xa + 0.002 && s.x < xb - 0.002 && (s.y2.min(y_max) - s.y1.max(y_min)) > 0.005
    })
}

fn starts_list_item(s: &str) -> bool {
    let t = s.trim_start();
    if t.starts_with("- ") || t.starts_with("• ") || t.starts_with("– ") || t.starts_with("* ") {
        return true;
    }
    let mut chars = t.chars().peekable();
    let mut digits = 0usize;
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            digits += 1;
            chars.next();
        } else {
            break;
        }
    }
    if (1..=3).contains(&digits) {
        if let Some(&sep) = chars.peek() {
            return sep == '.' || sep == ')' || sep == ' ';
        }
    }
    false
}

#[inline]
fn run_styles_match(a: &ParagraphRunInfo, b: &ParagraphRunInfo) -> bool {
    a.font_family.eq_ignore_ascii_case(&b.font_family)
        && (a.font_size - b.font_size).abs() < 0.2
        && a.bold == b.bold
        && a.italic == b.italic
        && a.fill_rgba == b.fill_rgba
}

fn resolve_span_style(s: &PageObjectInfo) -> (String, f32, bool, bool, [u8; 4]) {
    let (family, bold, italic) = fonts::match_system_font(
        s.font_name.as_deref().unwrap_or(""),
        s.font_family.as_deref(),
        s.font_weight,
        s.font_italic,
        None,
    );
    let fs = s.font_size.unwrap_or(12.0).max(4.0);
    (family, fs, bold, italic, s.fill_rgba)
}

/// Style that covers most characters of a line: `(size, bold)`, and whether the line mixes styles.
fn dominant_style(line: &VisualLine) -> (f32, bool, bool) {
    let mut best = (0usize, line.font_size, line.bold);
    for r in &line.runs {
        let n = r.text.chars().filter(|c| !c.is_whitespace()).count();
        if n > best.0 {
            best = (n, r.font_size, r.bold);
        }
    }
    let mixed = line.runs.iter().any(|r| r.bold != best.2);
    (best.1, best.2, mixed)
}

/// `Some(true)` for a line set in capitals, `None` when there are too few letters to tell.
fn is_all_caps(s: &str) -> Option<bool> {
    let (mut upper, mut lower) = (0usize, 0usize);
    for c in s.chars() {
        if c.is_uppercase() {
            upper += 1;
        } else if c.is_lowercase() {
            lower += 1;
        }
    }
    (upper + lower >= 4).then_some(lower == 0)
}

/// Whether `line` continues the running text of `cluster`: the line above must be full, that is,
/// the first word of `line` would not have fitted there. Short lines (letterheads, titles, table
/// cells, signature blocks) end on purpose and stay separate blocks.
fn flows_into(cluster: &[VisualLine], line: &VisualLine, disp_w: f32, disp_h: f32) -> bool {
    let Some(prev) = cluster.last() else {
        return false;
    };
    let ((prev_fs, prev_bold, prev_mixed), (fs, bold, mixed)) = (dominant_style(prev), dominant_style(line));
    if (prev_fs - fs).abs() > 0.6 || (prev_bold != bold && !prev_mixed && !mixed) {
        return false;
    }
    if let (Some(a), Some(b)) = (is_all_caps(&prev.text), is_all_caps(&line.text)) {
        if a != b && !(prev_mixed || mixed) {
            return false;
        }
    }

    let x = |l: &VisualLine| (l.norm_rect.x * disp_w, (l.norm_rect.x + l.norm_rect.w) * disp_w);
    let ((pl, pr), (ll, lr)) = (x(prev), x(line));
    let left = cluster.iter().map(|l| x(l).0).fold(ll, f32::min);
    let right = cluster.iter().map(|l| x(l).1).fold(lr, f32::max);
    let centered = ((pl + pr) - (ll + lr)).abs() * 0.5 <= 4.0 && (pl - ll).abs() > 4.0 && (pr - lr).abs() > 4.0;
    let spare = if centered { (right - left) - (pr - pl) } else { right - pr };
    let chars = line.text.chars().count().max(1) as f32;
    let first_word = line.text.split_whitespace().next().map_or(0, |w| w.chars().count()) as f32;
    let first_word_pt = (lr - ll) * first_word / chars;
    if spare > first_word_pt + fs * 0.6 {
        return false;
    }

    // A new paragraph after a line that happens to be full: first-line indent or a wider gap
    let ends_sentence = prev.text.trim_end().ends_with(['.', ';', ':', '!', '?']);
    let body_left = if cluster.len() > 1 { left } else { pl };
    if ends_sentence && !centered && ll - body_left > fs * 0.9 {
        return false;
    }
    if cluster.len() > 1 {
        let step = (prev.baseline_norm[1] - cluster[0].baseline_norm[1]) * disp_h / (cluster.len() - 1) as f32;
        let gap = (line.baseline_norm[1] - prev.baseline_norm[1]) * disp_h;
        if step > 1.0 && gap > step * if ends_sentence { 1.15 } else { 1.35 } {
            return false;
        }
    }
    true
}

/// Running text whose lines all reach the right edge, except maybe the last; the first may be indented.
fn is_justified(lines: &[VisualLine], disp_w: f32) -> bool {
    let left = |l: &VisualLine| l.norm_rect.x * disp_w;
    let right = |l: &VisualLine| (l.norm_rect.x + l.norm_rect.w) * disp_w;
    let edge = lines.iter().map(right).fold(f32::MIN, f32::max);
    let body = left(&lines[lines.len() - 1]);
    let full = lines[..lines.len() - 1].iter().all(|l| edge - right(l) <= 2.5);
    let flush = lines[1..].iter().all(|l| (left(l) - body).abs() <= 2.5);
    let indent = left(&lines[0]) - body;
    // Two lines ending together could also be set flush right; an indent or a short last line tells
    full && flush
        && (-2.5..=72.0).contains(&indent)
        && (lines.len() > 2 || indent > 2.5 || edge - right(&lines[1]) > 2.5)
}

fn detect_paragraph_alignment(lines: &[VisualLine], disp_w: f32) -> String {
    if lines.len() < 2 {
        return "left".to_string();
    }

    let mut min_l = f32::MAX;
    let mut max_l = f32::MIN;
    let mut min_r = f32::MAX;
    let mut max_r = f32::MIN;
    let mut min_c = f32::MAX;
    let mut max_c = f32::MIN;
    let mut max_w_pt = 0.0f32;

    for l in lines {
        let x1 = l.norm_rect.x * disp_w;
        let x2 = (l.norm_rect.x + l.norm_rect.w) * disp_w;
        let xc = (x1 + x2) * 0.5;
        min_l = min_l.min(x1);
        max_l = max_l.max(x1);
        min_r = min_r.min(x2);
        max_r = max_r.max(x2);
        min_c = min_c.min(xc);
        max_c = max_c.max(xc);
        max_w_pt = max_w_pt.max(x2 - x1);
    }

    let left_spread = max_l - min_l;
    let right_spread = max_r - min_r;
    let center_spread = max_c - min_c;

    if lines.len() >= 3 && max_w_pt > 100.0 && left_spread <= 6.0 {
        let mut nl_min_r = f32::MAX;
        let mut nl_max_r = f32::MIN;
        for l in &lines[..lines.len() - 1] {
            let x2 = (l.norm_rect.x + l.norm_rect.w) * disp_w;
            nl_min_r = nl_min_r.min(x2);
            nl_max_r = nl_max_r.max(x2);
        }
        if (nl_max_r - nl_min_r) <= 8.0 {
            return "justify".to_string();
        }
    }

    if right_spread <= 8.0 && left_spread > 14.0 {
        "right".to_string()
    } else if center_spread <= 8.0 && left_spread > 14.0 && right_spread > 14.0 {
        "center".to_string()
    } else {
        "left".to_string()
    }
}

pub fn list_page_paragraphs(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
) -> PdfResult<Vec<ParagraphInfo>> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let (disp_w, disp_h) = geom.display_size();
    drop(page);

    let all_objs = objects::list_page_objects(api, doc, page_index)?;
    let (h_seps, v_seps) = collect_separators(&all_objs, disp_w, disp_h);

    let mut text_objs: Vec<PageObjectInfo> = all_objs
        .into_iter()
        .filter(|o| o.obj_type == "text" && !o.text.as_deref().unwrap_or("").trim().is_empty())
        .collect();

    if text_objs.is_empty() {
        return Ok(Vec::new());
    }

    // Sort top-to-bottom, then left-to-right
    text_objs.sort_by(|a, b| {
        a.norm_rect
            .y
            .partial_cmp(&b.norm_rect.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.norm_rect
                    .x
                    .partial_cmp(&b.norm_rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    // Normalized y of an object's baseline, when its matrix places it where it is drawn
    let baseline_of = |o: &PageObjectInfo| -> Option<f32> {
        let (_, by) = geom.pdf_point_to_norm_ui(o.matrix[4], o.matrix[5]);
        let nr = o.norm_rect;
        (by >= nr.y - 0.02 && by <= nr.y + nr.h + 0.05).then_some(by)
    };

    // Step 1: Group text objects on the same visual line (angle-aware)
    let mut raw_lines: Vec<Vec<PageObjectInfo>> = Vec::new();
    for obj in text_objs {
        let obj_cx = obj.norm_rect.x + obj.norm_rect.w * 0.5;
        let obj_cy = obj.norm_rect.y + obj.norm_rect.h * 0.5;
        let obj_fs = obj.font_size.unwrap_or(12.0).max(4.0);
        let tol_y = (obj_fs / disp_h.max(1.0)) * 0.55;
        let tol_perp_pt = obj_fs * 0.55;

        // Upright text goes to the line with the nearest baseline: cells of one table row often sit
        // half a line apart, so "near enough" is not good enough.
        if obj.rotation_deg.abs() <= 10.0 {
            if let Some(by) = baseline_of(&obj) {
                let nearest = raw_lines
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l[0].rotation_deg.abs() <= 10.0)
                    .filter_map(|(i, l)| {
                        let size = l[0].font_size.unwrap_or(12.0).max(obj_fs);
                        let d = (baseline_of(&l[0])? - by).abs() * disp_h;
                        (d <= size * 0.4).then_some((i, d))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                match nearest {
                    Some((i, _)) => raw_lines[i].push(obj),
                    None => raw_lines.push(vec![obj]),
                }
                continue;
            }
        }

        let mut matched_idx = None;
        for idx in (0..raw_lines.len()).rev() {
            let ref_obj = &raw_lines[idx][0];
            if angle_diff_deg(obj.rotation_deg, ref_obj.rotation_deg) > 8.0 {
                continue;
            }
            let ref_cx = ref_obj.norm_rect.x + ref_obj.norm_rect.w * 0.5;
            let ref_cy = ref_obj.norm_rect.y + ref_obj.norm_rect.h * 0.5;
            if ref_obj.rotation_deg.abs() <= 10.0 && obj.rotation_deg.abs() <= 10.0 {
                if (obj_cy - ref_cy).abs() <= tol_y {
                    matched_idx = Some(idx);
                    break;
                }
            } else {
                let rad = ref_obj.rotation_deg.to_radians();
                let u_down_x = rad.sin();
                let u_down_y = rad.cos();
                let dx_pt = (obj_cx - ref_cx) * disp_w;
                let dy_pt = (obj_cy - ref_cy) * disp_h;
                let perp_pt = (dx_pt * u_down_x + dy_pt * u_down_y).abs();
                if perp_pt <= tol_perp_pt {
                    matched_idx = Some(idx);
                    break;
                }
            }
        }

        if let Some(idx) = matched_idx {
            raw_lines[idx].push(obj);
        } else {
            raw_lines.push(vec![obj]);
        }
    }

    let mut lines: Vec<VisualLine> = Vec::with_capacity(raw_lines.len());
    for mut spans in raw_lines {
        let avg_angle = spans[0].rotation_deg;
        if avg_angle.abs() <= 10.0 {
            spans.sort_by(|a, b| {
                a.norm_rect
                    .x
                    .partial_cmp(&b.norm_rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        } else {
            let rad = avg_angle.to_radians();
            let u_right_x = rad.cos();
            let u_right_y = -rad.sin();
            spans.sort_by(|a, b| {
                let pa = (a.norm_rect.x + a.norm_rect.w * 0.5) * disp_w * u_right_x
                    + (a.norm_rect.y + a.norm_rect.h * 0.5) * disp_h * u_right_y;
                let pb = (b.norm_rect.x + b.norm_rect.w * 0.5) * disp_w * u_right_x
                    + (b.norm_rect.y + b.norm_rect.h * 0.5) * disp_h * u_right_y;
                pa.partial_cmp(&pb).unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        // Split into horizontal segments across column/table gaps (> 4x font size) or vertical separators
        let mut segments: Vec<Vec<PageObjectInfo>> = Vec::new();
        for sp in spans {
            if let Some(seg) = segments.last_mut() {
                let prev = seg.last().unwrap();
                let avg_fs = ((prev.font_size.unwrap_or(12.0) + sp.font_size.unwrap_or(12.0)) * 0.5)
                    .max(4.0);
                let split_gap = if avg_angle.abs() <= 10.0 {
                    let gap_pt = (sp.norm_rect.x - (prev.norm_rect.x + prev.norm_rect.w)) * disp_w;
                    let crosses = crosses_v_sep(
                        prev.norm_rect.x + prev.norm_rect.w * 0.5,
                        sp.norm_rect.x + sp.norm_rect.w * 0.5,
                        prev.norm_rect.y.min(sp.norm_rect.y),
                        (prev.norm_rect.y + prev.norm_rect.h)
                            .max(sp.norm_rect.y + sp.norm_rect.h),
                        &v_seps,
                    );
                    gap_pt > avg_fs * 4.0 || crosses
                } else {
                    let rad = avg_angle.to_radians();
                    let u_rx = rad.cos();
                    let u_ry = -rad.sin();
                    let p_prev = (prev.norm_rect.x + prev.norm_rect.w * 0.5) * disp_w * u_rx
                        + (prev.norm_rect.y + prev.norm_rect.h * 0.5) * disp_h * u_ry;
                    let p_sp = (sp.norm_rect.x + sp.norm_rect.w * 0.5) * disp_w * u_rx
                        + (sp.norm_rect.y + sp.norm_rect.h * 0.5) * disp_h * u_ry;
                    let half_span = ((prev.norm_rect.w * u_rx).abs() * disp_w
                        + (prev.norm_rect.h * u_ry).abs() * disp_h
                        + (sp.norm_rect.w * u_rx).abs() * disp_w
                        + (sp.norm_rect.h * u_ry).abs() * disp_h)
                        * 0.5;
                    (p_sp - p_prev - half_span) > avg_fs * 4.0
                };
                if split_gap || prev.text_block != sp.text_block {
                    segments.push(vec![sp]);
                    continue;
                }
                seg.push(sp);
            } else {
                segments.push(vec![sp]);
            }
        }

        for seg in segments {
            let first = &seg[0];
            let mut nr = first.norm_rect;
            let mut pb = first.pdf_bounds;
            let mut indices = Vec::with_capacity(seg.len());
            let mut joined = String::new();
            let mut runs: Vec<ParagraphRunInfo> = Vec::new();
            let mut prev_right_norm: Option<f32> = None;
            let mut prev_ended_ws = false;
            let mut prev_blank: Option<(char, Option<f32>)> = None;

            for s in &seg {
                nr = union_norm(nr, s.norm_rect);
                pb = union_bounds(pb, s.pdf_bounds);
                indices.push(s.index);
                if let Some(ref raw) = s.text {
                    let clean = raw.replace('\u{a0}', " ");
                    let trimmed = clean.trim();
                    if trimmed.is_empty() {
                        prev_ended_ws = true;
                        continue;
                    }
                    let starts_ws = clean
                        .chars()
                        .next()
                        .map(|c| c.is_whitespace())
                        .unwrap_or(false);
                    let ends_ws = clean
                        .chars()
                        .last()
                        .map(|c| c.is_whitespace())
                        .unwrap_or(false);
                    let (family, fs, bold, italic, fill_rgba) = resolve_span_style(s);
                    let first_ch = trimmed.chars().next().unwrap_or(' ');
                    let last_ch = trimmed.chars().last().unwrap_or(' ');
                    let bearing = |ch: char| fonts::side_bearings_pt(&family, bold, italic, fs, ch);
                    let mut inserted_space = false;
                    if let Some(pr) = prev_right_norm {
                        let gap_pt = (s.norm_rect.x - pr) * disp_w;
                        // Glyph outlines do not touch even inside a word ("11" is a fifth of an em
                        // apart), so compare the space between the advance boxes.
                        let (prev_ch, prev_rsb) = prev_blank.unwrap_or((' ', None));
                        let blank = prev_rsb.zip(bearing(first_ch)).map(|(rsb, (lsb, _))| rsb + lsb);
                        let digits = prev_ch.is_ascii_digit() && first_ch.is_ascii_digit();
                        // PDFium also reports spaces it only guessed, so a reported one still has to
                        // leave some room on the page.
                        let reported = prev_ended_ws || starts_ws;
                        let need_space = match blank {
                            Some(b) => {
                                let limit = if digits { 0.21 } else if reported { 0.08 } else { 0.15 };
                                gap_pt - b > fs * limit
                            }
                            None => reported || gap_pt > fs * if digits { 0.32 } else { 0.16 },
                        };
                        if need_space && !joined.is_empty() && !joined.ends_with(' ') {
                            joined.push(' ');
                            inserted_space = true;
                        }
                    }
                    joined.push_str(trimmed);
                    prev_blank = Some((last_ch, bearing(last_ch).map(|(_, rsb)| rsb)));

                    let span_run = ParagraphRunInfo {
                        text: trimmed.to_string(),
                        font_family: family,
                        font_size: fs,
                        bold,
                        italic,
                        fill_rgba,
                    };
                    if let Some(last_run) = runs.last_mut() {
                        if inserted_space {
                            last_run.text.push(' ');
                        }
                        if run_styles_match(last_run, &span_run) {
                            last_run.text.push_str(&span_run.text);
                        } else {
                            runs.push(span_run);
                        }
                    } else {
                        runs.push(span_run);
                    }

                    prev_right_norm = Some(s.norm_rect.x + s.norm_rect.w);
                    prev_ended_ws = ends_ws;
                }
            }

            if !joined.trim().is_empty() {
                let (dom_family, dom_fs, dom_bold, dom_italic, dom_fill) =
                    if let Some(r0) = runs.first() {
                        (
                            r0.font_family.clone(),
                            r0.font_size,
                            r0.bold,
                            r0.italic,
                            r0.fill_rgba,
                        )
                    } else {
                        resolve_span_style(first)
                    };

                let (bx, by) = geom.pdf_point_to_norm_ui(first.matrix[4] as f32, first.matrix[5] as f32);
                let matrix_valid = bx >= first.norm_rect.x - 0.05
                    && bx <= first.norm_rect.x + first.norm_rect.w + 0.05
                    && by >= first.norm_rect.y - 0.02
                    && by <= first.norm_rect.y + first.norm_rect.h + 0.05;
                let baseline_norm = if matrix_valid {
                    [bx, by]
                } else {
                    let asc = fonts::font_ascent_ratio(&dom_family, dom_bold, dom_italic);
                    [nr.x, nr.y + nr.h * asc]
                };

                lines.push(VisualLine {
                    obj_indices: indices,
                    norm_rect: nr,
                    pdf_bounds: pb,
                    baseline_norm,
                    text: joined,
                    font_name: dom_family,
                    font_size: dom_fs,
                    bold: dom_bold,
                    italic: dom_italic,
                    fill_rgba: dom_fill,
                    angle_deg: first.rotation_deg,
                    runs,
                    block: first.text_block.clone(),
                });
            }
        }
    }

    // Step 2: 2D column- & separator-aware clustering across open paragraphs
    let mut clusters: Vec<Vec<VisualLine>> = Vec::new();
    for line in lines {
        let mut target_cluster: Option<usize> = None;

        // Blocks the user edited, split or joined are explicit: same id together, never anything else.
        if line.block.is_some() {
            match clusters.iter().position(|c| c[0].block == line.block) {
                Some(ci) => clusters[ci].push(line),
                None => clusters.push(vec![line]),
            }
            continue;
        }

        for ci in (0..clusters.len()).rev() {
            if clusters[ci][0].block.is_some() {
                continue;
            }
            let prev = clusters[ci].last().unwrap();
            if angle_diff_deg(line.angle_deg, prev.angle_deg) > 10.0 {
                continue;
            }
            let avg_fs = (prev.font_size + line.font_size) * 0.5;
            let fs_similar = (line.font_size - prev.font_size).abs() <= avg_fs * 0.25 + 1.5;
            if !fs_similar {
                continue;
            }

            let prev_is_toc = prev.text.contains("....");
            let cur_is_toc = line.text.contains("....");
            let list_break = starts_list_item(&line.text)
                && (starts_list_item(&prev.text) || prev.norm_rect.w < 0.65);
            if prev_is_toc || cur_is_toc || list_break {
                continue;
            }

            let compatible = if line.angle_deg.abs() <= 10.0 && prev.angle_deg.abs() <= 10.0 {
                let dy_pt = (line.norm_rect.y - prev.norm_rect.y) * disp_h;
                // Up to double line spacing; `flows_into` below decides whether the text runs on
                let close_vert = dy_pt >= -avg_fs * 0.3 && dy_pt <= avg_fs * 2.6;
                if !close_vert {
                    false
                } else {
                    let left_diff_pt = (line.norm_rect.x - prev.norm_rect.x).abs() * disp_w;
                    let right_diff_pt = ((line.norm_rect.x + line.norm_rect.w)
                        - (prev.norm_rect.x + prev.norm_rect.w))
                        .abs()
                        * disp_w;
                    let center_diff_pt = ((line.norm_rect.x + line.norm_rect.w * 0.5)
                        - (prev.norm_rect.x + prev.norm_rect.w * 0.5))
                        .abs()
                        * disp_w;
                    let horiz_overlap = (line.norm_rect.x + line.norm_rect.w)
                        .min(prev.norm_rect.x + prev.norm_rect.w)
                        - line.norm_rect.x.max(prev.norm_rect.x);
                    let same_column = left_diff_pt <= 48.0
                        || (horiz_overlap > 0.0
                            && (left_diff_pt <= 80.0
                                || right_diff_pt <= 24.0
                                || center_diff_pt <= 24.0));
                    if !same_column {
                        false
                    } else {
                        let x_min = prev.norm_rect.x.min(line.norm_rect.x);
                        let x_max = (prev.norm_rect.x + prev.norm_rect.w)
                            .max(line.norm_rect.x + line.norm_rect.w);
                        let y_min = prev.norm_rect.y.min(line.norm_rect.y);
                        let y_max = (prev.norm_rect.y + prev.norm_rect.h)
                            .max(line.norm_rect.y + line.norm_rect.h);
                        let block_h = crosses_h_sep(
                            prev.norm_rect.y + prev.norm_rect.h * 0.5,
                            line.norm_rect.y + line.norm_rect.h * 0.5,
                            x_min,
                            x_max,
                            &h_seps,
                        );
                        let block_v = crosses_v_sep(
                            prev.norm_rect.x + prev.norm_rect.w * 0.5,
                            line.norm_rect.x + line.norm_rect.w * 0.5,
                            y_min,
                            y_max,
                            &v_seps,
                        );
                        !block_h && !block_v && flows_into(&clusters[ci], &line, disp_w, disp_h)
                    }
                }
            } else {
                let rad = prev.angle_deg.to_radians();
                let u_rx = rad.cos();
                let u_ry = -rad.sin();
                let u_dx = rad.sin();
                let u_dy = rad.cos();
                let dx_pt = (line.baseline_norm[0] - prev.baseline_norm[0]) * disp_w;
                let dy_pt = (line.baseline_norm[1] - prev.baseline_norm[1]) * disp_h;
                let along_pt = (dx_pt * u_rx + dy_pt * u_ry).abs();
                let down_pt = dx_pt * u_dx + dy_pt * u_dy;
                along_pt <= 48.0 && down_pt >= -avg_fs * 0.3 && down_pt <= avg_fs * 1.55
            };

            if compatible {
                target_cluster = Some(ci);
                break;
            }
        }

        if let Some(ci) = target_cluster {
            clusters[ci].push(line);
        } else {
            clusters.push(vec![line]);
        }
    }

    // Sort clusters cleanly top-to-bottom, left-to-right before assigning IDs
    clusters.sort_by(|ca, cb| {
        ca[0]
            .norm_rect
            .y
            .partial_cmp(&cb[0].norm_rect.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                ca[0]
                    .norm_rect
                    .x
                    .partial_cmp(&cb[0].norm_rect.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    let mut out = Vec::with_capacity(clusters.len());
    for (id, cluster) in clusters.into_iter().enumerate() {
        let first = &cluster[0];
        let mut nr = first.norm_rect;
        let mut pb = first.pdf_bounds;
        let mut obj_indices = Vec::new();
        let mut line_texts = Vec::with_capacity(cluster.len());
        let mut para_lines = Vec::with_capacity(cluster.len());
        let line_count = cluster.len();

        let font_name = first.font_name.clone();
        let font_size = first.font_size;
        let bold = first.bold;
        let italic = first.italic;
        let fill_rgba = first.fill_rgba;
        let angle_deg = first.angle_deg;
        let first_baseline_norm = Some(first.baseline_norm);
        let flows = cluster.len() > 1
            && (1..cluster.len()).all(|i| flows_into(&cluster[..i], &cluster[i], disp_w, disp_h));
        let align = if flows && is_justified(&cluster, disp_w) {
            "justify".to_string()
        } else {
            detect_paragraph_alignment(&cluster, disp_w)
        };

        let line_spacing_pt = if cluster.len() >= 2 {
            let mut sum_dy = 0.0f32;
            let mut steps = 0usize;
            for w in cluster.windows(2) {
                let step = if angle_deg.abs() <= 10.0 {
                    (w[1].baseline_norm[1] - w[0].baseline_norm[1]) * disp_h
                } else {
                    let dx_pt = (w[1].baseline_norm[0] - w[0].baseline_norm[0]) * disp_w;
                    let dy_pt = (w[1].baseline_norm[1] - w[0].baseline_norm[1]) * disp_h;
                    (dx_pt * dx_pt + dy_pt * dy_pt).sqrt()
                };
                if step >= font_size * 0.8 && step <= font_size * 2.5 {
                    sum_dy += step;
                    steps += 1;
                }
            }
            if steps > 0 {
                (sum_dy / steps as f32).clamp(font_size * 0.9, font_size * 2.5)
            } else {
                font_size * 1.26
            }
        } else {
            font_size * 1.26
        };

        let mut distinct_styles: HashSet<(String, i32, bool, bool, [u8; 4])> = HashSet::new();
        for l in &cluster {
            for r in &l.runs {
                distinct_styles.insert((
                    r.font_family.to_ascii_lowercase(),
                    (r.font_size * 2.0).round() as i32,
                    r.bold,
                    r.italic,
                    r.fill_rgba,
                ));
            }
        }
        let has_mixed_styles = distinct_styles.len() > 1;

        for l in cluster {
            nr = union_norm(nr, l.norm_rect);
            pb = union_bounds(pb, l.pdf_bounds);
            obj_indices.extend(l.obj_indices.iter().copied());
            line_texts.push(l.text.clone());
            para_lines.push(ParagraphLineInfo {
                text: l.text,
                norm_rect: l.norm_rect,
                baseline_norm: l.baseline_norm,
                runs: l.runs,
                obj_indices: l.obj_indices,
            });
        }

        let column_width_pt = (nr.w * disp_w).max(60.0);
        out.push(ParagraphInfo {
            id,
            obj_indices,
            norm_rect: nr,
            pdf_bounds: pb,
            column_width_pt,
            text: line_texts.join(" "),
            font_name,
            font_size,
            bold,
            italic,
            fill_rgba,
            line_count,
            line_spacing_pt,
            align,
            angle_deg,
            first_baseline_norm,
            lines: para_lines,
            has_mixed_styles,
            flows,
        });
    }

    Ok(out)
}

struct FontHandleCache<'a> {
    api: &'a PdfiumApi,
    doc: FpdfDocument,
    handles: HashMap<(String, bool, bool), FpdfFont>,
}

impl<'a> FontHandleCache<'a> {
    fn new(api: &'a PdfiumApi, doc: FpdfDocument) -> Self {
        Self {
            api,
            doc,
            handles: HashMap::new(),
        }
    }

    fn load(&mut self, family: &str, bold: bool, italic: bool) -> PdfResult<FpdfFont> {
        let key = (family.to_ascii_lowercase(), bold, italic);
        if let Some(&fnt) = self.handles.get(&key) {
            return Ok(fnt);
        }

        let bytes = fonts::load_font_bytes(family, bold, italic)
            .or_else(|_| fonts::load_font_bytes("Arial", bold, italic))
            .or_else(|_| fonts::load_font_bytes("Arial", false, false))?;
        let fnt = unsafe {
            (self.api.fpdf_text_load_font)(
                self.doc,
                bytes.as_ptr(),
                bytes.len() as c_uint,
                FPDF_FONT_TRUETYPE,
                1,
            )
        };
        if fnt.is_null() {
            return Err(PdfError::Font("FPDFText_LoadFont returned null".into()));
        }
        self.handles.insert(key, fnt);
        Ok(fnt)
    }
}

impl Drop for FontHandleCache<'_> {
    fn drop(&mut self) {
        for (_, fnt) in self.handles.drain() {
            if !fnt.is_null() {
                unsafe {
                    (self.api.fpdf_font_close)(fnt);
                }
            }
        }
    }
}

fn measure_text_width_pt_with_fallback(
    font_cache: &mut FontHandleCache<'_>,
    family: &str,
    bold: bool,
    italic: bool,
    font_size: f32,
    text: &str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    if let Some(w) = fonts::measure_text_width_pt(family, bold, italic, font_size, text) {
        return w;
    }
    let Ok(fnt) = font_cache.load(family, bold, italic) else {
        return (text.chars().count() as f32) * font_size * 0.52;
    };
    unsafe {
        let tmp = (font_cache.api.fpdf_page_obj_create_text_obj)(font_cache.doc, fnt, font_size);
        if tmp.is_null() {
            return (text.chars().count() as f32) * font_size * 0.52;
        }
        let u16s = to_utf16_null(text);
        (font_cache.api.fpdf_text_set_text)(tmp, u16s.as_ptr());
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        let ok = (font_cache.api.fpdf_page_obj_get_bounds)(tmp, &mut l, &mut b, &mut r, &mut t);
        (font_cache.api.fpdf_page_obj_destroy)(tmp);
        if ok != 0 {
            (r - l).abs()
        } else {
            (text.chars().count() as f32) * font_size * 0.52
        }
    }
}

#[derive(Debug, Clone)]
struct RunStyle {
    font_family: String,
    font_size: f32,
    bold: bool,
    italic: bool,
    fill_rgba: [u8; 4],
}

impl RunStyle {
    fn same(&self, o: &Self) -> bool {
        self.font_family.eq_ignore_ascii_case(&o.font_family)
            && (self.font_size - o.font_size).abs() < 0.1
            && self.bold == o.bold
            && self.italic == o.italic
            && self.fill_rgba == o.fill_rgba
    }
}

#[derive(Debug, Clone)]
struct StyledFrag {
    text: String,
    style: RunStyle,
    width_pt: f32,
}

#[derive(Debug, Clone)]
struct StyledWord {
    frags: Vec<StyledFrag>,
    total_w: f32,
    space_style: Option<RunStyle>,
    space_w: f32,
}

#[derive(Debug, Clone)]
struct PlacedFrag {
    text: String,
    style: RunStyle,
    x_pt: f32,
    width_pt: f32,
}

#[derive(Debug, Clone)]
struct WrappedStyledLine {
    frags: Vec<PlacedFrag>,
    width_pt: f32,
    max_font_size: f32,
}

fn push_frag(
    frags: &mut Vec<StyledFrag>,
    buf: &mut String,
    style: &RunStyle,
    font_cache: &mut FontHandleCache<'_>,
) {
    if buf.is_empty() {
        return;
    }
    let width_pt = measure_text_width_pt_with_fallback(
        font_cache,
        &style.font_family,
        style.bold,
        style.italic,
        style.font_size,
        buf,
    );
    frags.push(StyledFrag { text: std::mem::take(buf), style: style.clone(), width_pt });
}

fn tokenize_logical_line_words(
    line_runs: &[ParagraphRunInput],
    font_cache: &mut FontHandleCache<'_>,
) -> Vec<StyledWord> {
    let mut words: Vec<StyledWord> = Vec::new();
    let mut cur_frags: Vec<StyledFrag> = Vec::new();

    for run in line_runs {
        let style = RunStyle {
            font_family: run.font_family.clone(),
            font_size: run.font_size.max(4.0),
            bold: run.bold,
            italic: run.italic,
            fill_rgba: run.fill_rgba,
        };
        let metrics = fonts::get_ttf_metrics(&style.font_family, style.bold, style.italic);
        let mut buf = String::new();
        let mut buf_style = style.clone();
        for ch in fonts::normalize_editable_text(&run.text).chars() {
            if ch.is_whitespace() && ch != '\n' {
                push_frag(&mut cur_frags, &mut buf, &buf_style, font_cache);
                if !cur_frags.is_empty() {
                    let sw = measure_text_width_pt_with_fallback(
                        font_cache,
                        &style.font_family,
                        style.bold,
                        style.italic,
                        style.font_size,
                        " ",
                    )
                    .max(style.font_size * 0.25);
                    let total_w = cur_frags.iter().map(|f| f.width_pt).sum();
                    words.push(StyledWord {
                        frags: std::mem::take(&mut cur_frags),
                        total_w,
                        space_style: Some(style.clone()),
                        space_w: sw,
                    });
                }
            } else {
                // A character the font cannot draw goes to a font that can, instead of an empty box
                let family = if metrics.as_ref().is_none_or(|m| m.has_glyph(ch)) {
                    style.font_family.clone()
                } else {
                    fonts::family_with_glyph(&style.font_family, style.bold, style.italic, ch)
                };
                if family != buf_style.font_family {
                    push_frag(&mut cur_frags, &mut buf, &buf_style, font_cache);
                    buf_style.font_family = family;
                }
                buf.push(ch);
            }
        }
        push_frag(&mut cur_frags, &mut buf, &buf_style, font_cache);
    }

    if !cur_frags.is_empty() {
        let total_w = cur_frags.iter().map(|f| f.width_pt).sum();
        words.push(StyledWord {
            frags: cur_frags,
            total_w,
            space_style: None,
            space_w: 0.0,
        });
    }
    words
}

fn split_runs_by_newline(runs: &[ParagraphRunInput]) -> Vec<Vec<ParagraphRunInput>> {
    let mut logical_lines: Vec<Vec<ParagraphRunInput>> = vec![Vec::new()];
    for r in runs {
        let mut first = true;
        for part in r.text.split('\n') {
            if !first {
                logical_lines.push(Vec::new());
            }
            first = false;
            if !part.is_empty() {
                logical_lines.last_mut().unwrap().push(ParagraphRunInput {
                    text: part.to_string(),
                    font_family: r.font_family.clone(),
                    font_size: r.font_size,
                    bold: r.bold,
                    italic: r.italic,
                    fill_rgba: r.fill_rgba,
                });
            }
        }
    }
    logical_lines
}

fn build_line_frags(
    words: &[&StyledWord],
    extra_per_space: f32,
) -> (Vec<PlacedFrag>, f32, f32) {
    let mut raw: Vec<PlacedFrag> = Vec::new();
    let mut cursor = 0.0f32;
    let mut max_fs = 4.0f32;

    for (wi, w) in words.iter().enumerate() {
        for f in &w.frags {
            max_fs = max_fs.max(f.style.font_size);
            raw.push(PlacedFrag {
                text: f.text.clone(),
                style: f.style.clone(),
                x_pt: cursor,
                width_pt: f.width_pt,
            });
            cursor += f.width_pt;
        }
        if wi + 1 < words.len() {
            let sw = if w.space_w > 0.0 {
                w.space_w
            } else {
                w.frags
                    .last()
                    .map(|f| f.style.font_size * 0.28)
                    .unwrap_or(3.0)
            };
            if extra_per_space == 0.0 {
                if let Some(ref sp_style) = w.space_style {
                    if let Some(last) = raw.last_mut() {
                        if last.style.same(sp_style) {
                            last.text.push(' ');
                            last.width_pt += sw;
                        }
                    }
                }
            }
            cursor += sw + extra_per_space;
        }
    }

    // Coalesce contiguous same-style frags when not stretched by justify
    let mut coalesced: Vec<PlacedFrag> = Vec::with_capacity(raw.len());
    for f in raw {
        if let Some(prev) = coalesced.last_mut() {
            if prev.style.same(&f.style) && (prev.x_pt + prev.width_pt - f.x_pt).abs() <= 0.15 {
                prev.text.push_str(&f.text);
                prev.width_pt += f.width_pt;
                continue;
            }
        }
        coalesced.push(f);
    }

    (coalesced, cursor, max_fs)
}

fn wrap_runs_to_width(
    runs: &[ParagraphRunInput],
    max_width_pt: f32,
    align: &str,
    default_size: f32,
    font_cache: &mut FontHandleCache<'_>,
) -> Vec<WrappedStyledLine> {
    let max_w = max_width_pt.max(36.0);
    let logical_lines = split_runs_by_newline(runs);
    let mut out = Vec::new();

    for lruns in logical_lines {
        let words = tokenize_logical_line_words(&lruns, font_cache);
        if words.is_empty() {
            out.push(WrappedStyledLine {
                frags: Vec::new(),
                width_pt: 0.0,
                max_font_size: default_size,
            });
            continue;
        }

        let mut cur_words: Vec<&StyledWord> = Vec::new();
        let mut cur_w = 0.0f32;
        let mut prev_space_w = 0.0f32;

        for w in &words {
            let candidate_w = if cur_words.is_empty() {
                w.total_w
            } else {
                cur_w + prev_space_w + w.total_w
            };

            if candidate_w <= max_w || cur_words.is_empty() {
                cur_words.push(w);
                cur_w = candidate_w;
                prev_space_w = w.space_w;
            } else {
                let extra = if align == "justify" && cur_words.len() >= 2 && max_w > cur_w {
                    let spaces = (cur_words.len() - 1) as f32;
                    let avg_fs = cur_words
                        .iter()
                        .filter_map(|cw| cw.frags.first().map(|f| f.style.font_size))
                        .fold(default_size, f32::max);
                    ((max_w - cur_w) / spaces).min(avg_fs * 1.5)
                } else {
                    0.0
                };
                let (frags, width_pt, max_fs) = build_line_frags(&cur_words, extra);
                out.push(WrappedStyledLine {
                    frags,
                    width_pt,
                    max_font_size: max_fs,
                });
                cur_words.clear();
                cur_words.push(w);
                cur_w = w.total_w;
                prev_space_w = w.space_w;
            }
        }

        if !cur_words.is_empty() {
            let (frags, width_pt, max_fs) = build_line_frags(&cur_words, 0.0);
            out.push(WrappedStyledLine {
                frags,
                width_pt,
                max_font_size: max_fs,
            });
        }
    }

    out
}

/// First unused text-block id on the page.
pub(crate) fn next_block_id(api: &PdfiumApi, page: &OwnedPage) -> u32 {
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0);
    (0..count)
        .filter_map(|i| {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, i) };
            (!obj.is_null()).then(|| objects::text_block_id(api, obj)).flatten()
        })
        .filter_map(|id| id.parse::<u32>().ok())
        .max()
        .unwrap_or(0)
        + 1
}

fn mark_block(api: &PdfiumApi, doc: &OwnedDoc, page: &OwnedPage, indices: &[usize], id: &str) {
    for &i in indices {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) };
        if !obj.is_null() {
            objects::set_text_block_id(api, doc.doc, obj, id);
        }
    }
}

fn block_objects(api: &PdfiumApi, page: &OwnedPage, id: &str) -> Vec<usize> {
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    (0..count)
        .filter(|&i| {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) };
            !obj.is_null() && objects::text_block_id(api, obj).as_deref() == Some(id)
        })
        .collect()
}

struct TextPlacer<'a, 'b> {
    api: &'a PdfiumApi,
    doc: &'b OwnedDoc<'a>,
    page: &'b OwnedPage<'a>,
    geom: crate::coords::PageGeometry,
    angle_deg: f32,
    block: String,
}

impl TextPlacer<'_, '_> {
    /// Draws `frags` as text objects at `insert_at`; `offset` is in points from `anchor` (normalized
    /// UI position), along and up from the baseline.
    fn place(
        &self,
        font_cache: &mut FontHandleCache<'_>,
        frags: &[PlacedFrag],
        anchor: (f32, f32),
        offset: (f32, f32),
        insert_at: &mut usize,
    ) -> PdfResult<()> {
        let (sin_a, cos_a) = self.angle_deg.to_radians().sin_cos();
        for frag in frags.iter().filter(|f| !f.text.is_empty()) {
            let fnt = font_cache.load(&frag.style.font_family, frag.style.bold, frag.style.italic)?;
            let tobj =
                unsafe { (self.api.fpdf_page_obj_create_text_obj)(self.doc.doc, fnt, frag.style.font_size) };
            if tobj.is_null() {
                continue;
            }
            let u16s = to_utf16_null(&frag.text);
            let [r, g, b, a] = frag.style.fill_rgba.map(|v| v as c_uint);
            let dx = offset.0 + frag.x_pt;
            let m = self.geom.upright_text_matrix(
                anchor.0,
                anchor.1,
                dx * cos_a - offset.1 * sin_a,
                dx * sin_a + offset.1 * cos_a,
                self.angle_deg,
            );
            let mat = FsMatrix { a: m[0], b: m[1], c: m[2], d: m[3], e: m[4], f: m[5] };
            unsafe {
                (self.api.fpdf_text_set_text)(tobj, u16s.as_ptr());
                (self.api.fpdf_page_obj_set_fill_color)(tobj, r, g, b, a);
                (self.api.fpdf_page_obj_set_matrix)(tobj, &mat);
                objects::set_text_block_id(self.api, self.doc.doc, tobj, &self.block);
                if (self.api.fpdf_page_insert_object_at_index)(self.page.page, tobj, *insert_at) == 0 {
                    (self.api.fpdf_page_insert_object)(self.page.page, tobj);
                }
            }
            *insert_at += 1;
        }
        Ok(())
    }
}

fn move_object(api: &PdfiumApi, page: &OwnedPage, index: usize, dx_pdf: f32, dy_pdf: f32) {
    let obj = unsafe { (api.fpdf_page_get_object)(page.page, index as c_int) };
    if obj.is_null() {
        return;
    }
    unsafe {
        (api.fpdf_page_obj_transform)(obj, 1.0, 0.0, 0.0, 1.0, dx_pdf as f64, dy_pdf as f64);
        if let Some(f) = api.fpdf_page_obj_transform_clip_path {
            f(obj, 1.0, 0.0, 0.0, 1.0, dx_pdf as f64, dy_pdf as f64);
        }
    }
}

fn same_line(old: &ParagraphLineInfo, new: &[ParagraphRunInput]) -> bool {
    let old_runs = old.runs.iter().map(|r| (&r.text, &r.font_family, r.font_size, r.bold, r.italic, r.fill_rgba));
    let new_runs = new.iter().map(|r| (&r.text, &r.font_family, r.font_size, r.bold, r.italic, r.fill_rgba));
    fn chars<'a>(
        runs: impl Iterator<Item = (&'a String, &'a String, f32, bool, bool, [u8; 4])>,
    ) -> Vec<(char, String, i32, bool, bool, [u8; 4])> {
        let mut out: Vec<_> = runs
            .flat_map(|(t, fam, fs, b, i, c)| {
                let key = (fam.to_ascii_lowercase(), (fs * 10.0).round() as i32);
                t.chars().map(move |ch| (ch, key.0.clone(), key.1, b, i, c)).collect::<Vec<_>>()
            })
            .collect();
        while out.last().is_some_and(|c| c.0.is_whitespace()) {
            out.pop();
        }
        out
    }
    let (a, b) = (chars(old_runs), chars(new_runs));
    // The style of a space is invisible, and the editor rounds sizes to 0.1 pt.
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| {
            x.0 == y.0
                && (x.0.is_whitespace()
                    || (x.1 == y.1 && (x.2 - y.2).abs() <= 1 && (x.3, x.4, x.5) == (y.3, y.4, y.5)))
        })
}

/// Rewrites only the lines of `para` that differ from `runs`. Every other line keeps its original
/// objects, font and spacing, and only moves when the block moves or grows above it.
/// Returns the objects of the block afterwards.
fn replace_changed_lines(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page: &OwnedPage,
    req: &ReplaceParagraphReq,
    para: &ParagraphInfo,
    runs: &[ParagraphRunInput],
) -> PdfResult<Vec<usize>> {
    let geom = page.geometry();
    let (disp_w, disp_h) = geom.display_size();
    let mut new_lines = split_runs_by_newline(runs);
    while new_lines.len() > 1 && new_lines.last().is_some_and(|l| l.iter().all(|r| r.text.trim().is_empty())) {
        new_lines.pop();
    }
    if new_lines.iter().flatten().all(|r| r.text.trim().is_empty()) {
        new_lines.clear();
    }
    let old = &para.lines;
    let max_same = old.len().min(new_lines.len());
    let head = (0..max_same).take_while(|&i| same_line(&old[i], &new_lines[i])).count();
    let tail = (0..max_same - head)
        .take_while(|&i| same_line(&old[old.len() - 1 - i], &new_lines[new_lines.len() - 1 - i]))
        .count();
    let changed_old = &old[head..old.len() - tail];
    let changed_new = &new_lines[head..new_lines.len() - tail];
    let (dx, dy) = (req.orig_norm_rect.x - para.norm_rect.x, req.orig_norm_rect.y - para.norm_rect.y);
    let moved = dx.abs() > 1e-4 || dy.abs() > 1e-4;
    if changed_old.is_empty() && changed_new.is_empty() && !moved {
        return Ok(para.obj_indices.clone());
    }

    let first_obj = unsafe { (api.fpdf_page_get_object)(page.page, para.obj_indices[0] as c_int) };
    let block = objects::text_block_id(api, first_obj).unwrap_or_else(|| next_block_id(api, page).to_string());
    mark_block(api, doc, page, &para.obj_indices, &block);

    // Lay out the changed lines on the baselines of the lines they replace
    let mut font_cache = FontHandleCache::new(api, doc.doc);
    let leading = para.line_spacing_pt.max(para.font_size * 0.9);
    let align = para.align.as_str();
    let col_w = para.column_width_pt;
    let max_w = if req.wrap == Some(false) { f32::INFINITY } else { col_w * 1.015 + para.font_size * 0.12 };
    let baseline_y = |i: usize| -> f32 {
        // Lines past the end of the old block continue at the usual spacing
        match old.get(i) {
            Some(l) => l.baseline_norm[1],
            None => old[old.len() - 1].baseline_norm[1] + (i + 1 - old.len()) as f32 * leading / disp_h,
        }
    };
    let mut placed: Vec<(WrappedStyledLine, f32, f32)> = Vec::new();
    let mut extra = 0usize;
    for (j, runs) in changed_new.iter().enumerate() {
        let ref_line = old.get(head + j).unwrap_or(&old[old.len() - 1]);
        let mut rows = wrap_runs_to_width(runs, max_w, align, para.font_size, &mut font_cache);
        let edge = para.norm_rect.x + para.norm_rect.w;
        let was_full = edge - ref_line.norm_rect.x - ref_line.norm_rect.w <= 2.5 / disp_w;
        if align == "justify" && rows.len() == 1 && was_full && head + j < old.len() {
            let target = (edge - ref_line.baseline_norm[0]) * disp_w;
            justify_row(&mut rows[0], runs, target, &mut font_cache);
        }
        for (k, row) in rows.into_iter().enumerate() {
            let left = if k == 0 { ref_line.baseline_norm[0] } else { para.norm_rect.x };
            let rect = if k == 0 { ref_line.norm_rect } else { para.norm_rect };
            let x = match align {
                "center" => rect.x + (rect.w - row.width_pt / disp_w) * 0.5,
                "right" => rect.x + rect.w - row.width_pt / disp_w,
                _ => left,
            };
            let y = baseline_y(head + j) + (extra + k) as f32 * leading / disp_h;
            placed.push((row, x + dx, y + dy));
        }
        extra = placed.len() - (j + 1);
    }
    let shift_pt = (placed.len() as f32 - changed_old.len() as f32) * leading;

    // Move what stays: the lines after the change, and everything below when asked to
    let bottom = para.norm_rect.y + para.norm_rect.h;
    let own: HashSet<usize> = para.obj_indices.iter().copied().collect();
    let to_pdf = |x: f32, y: f32| geom.ui_delta_to_pdf_delta(x, y);
    for (i, l) in old.iter().enumerate() {
        let kept_below = i >= old.len() - tail;
        if i < head || kept_below {
            let (mx, my) = to_pdf(dx, dy + if kept_below { shift_pt / disp_h } else { 0.0 });
            if mx.abs() > 1e-3 || my.abs() > 1e-3 {
                l.obj_indices.iter().for_each(|&o| move_object(api, page, o, mx, my));
            }
        }
    }
    if req.push_below && shift_pt.abs() > 1.0 {
        push_objects_below(api, page, &own, para.norm_rect, bottom, shift_pt / disp_h);
    }

    let mut removed: Vec<usize> = changed_old.iter().flat_map(|l| l.obj_indices.iter().copied()).collect();
    removed.sort_unstable_by(|a, b| b.cmp(a));
    let after_block = para.obj_indices.iter().max().map_or(0, |i| i + 1);
    let mut insert_at = removed.last().copied().unwrap_or(after_block);
    remove_objects(api, page, &removed);

    let placer = TextPlacer { api, doc, page, geom, angle_deg: 0.0, block: block.clone() };
    for (row, x, y) in &placed {
        placer.place(&mut font_cache, &row.frags, (*x, *y), (0.0, 0.0), &mut insert_at)?;
    }
    drop(font_cache);
    if unsafe { (api.fpdf_page_generate_content)(page.page) } == 0 {
        return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
    }
    Ok(block_objects(api, page, &block))
}

/// Stretches or squeezes the spaces of a full line back to the column width, as the line had been.
fn justify_row(
    row: &mut WrappedStyledLine,
    runs: &[ParagraphRunInput],
    col_w: f32,
    font_cache: &mut FontHandleCache<'_>,
) {
    let words = tokenize_logical_line_words(runs, font_cache);
    if words.len() < 2 {
        return;
    }
    let extra = (col_w - row.width_pt) / (words.len() - 1) as f32;
    if extra < -0.08 * row.max_font_size || extra > 0.6 * row.max_font_size || extra == 0.0 {
        return;
    }
    let refs: Vec<&StyledWord> = words.iter().collect();
    let (frags, width_pt, max_font_size) = build_line_frags(&refs, extra);
    *row = WrappedStyledLine { frags, width_pt, max_font_size };
}

/// Removes page objects; `indices` in descending order.
fn remove_objects(api: &PdfiumApi, page: &OwnedPage, indices: &[usize]) {
    for &idx in indices {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, idx as c_int) };
        if !obj.is_null() {
            unsafe {
                if (api.fpdf_page_remove_object)(page.page, obj) != 0 {
                    (api.fpdf_page_obj_destroy)(obj);
                }
            }
        }
    }
}

/// Shifts every object under `rect` (same column, not in `skip`) by `dy_norm`.
fn push_objects_below(
    api: &PdfiumApi,
    page: &OwnedPage,
    skip: &HashSet<usize>,
    rect: NormRect,
    bottom_norm: f32,
    dy_norm: f32,
) {
    let geom = page.geometry();
    let (dx_pdf, dy_pdf) = geom.ui_delta_to_pdf_delta(0.0, dy_norm);
    let (col_left, col_right) = (rect.x - 0.05, rect.x + rect.w + 0.05);
    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    for oi in (0..count).filter(|i| !skip.contains(i)) {
        let obj = unsafe { (api.fpdf_page_get_object)(page.page, oi as c_int) };
        if obj.is_null() {
            continue;
        }
        let (mut l, mut b, mut r, mut t) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        if unsafe { (api.fpdf_page_obj_get_bounds)(obj, &mut l, &mut b, &mut r, &mut t) } == 0 {
            continue;
        }
        let nr = geom.pdf_rect_to_norm_ui([l, b, r, t]);
        if nr.y >= bottom_norm - 0.005 && nr.x < col_right && (nr.x + nr.w) > col_left {
            move_object(api, page, oi, dx_pdf, dy_pdf);
        }
    }
}

/// Rewrites a paragraph and returns the objects it consists of afterwards.
pub fn replace_paragraph_text(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    req: &ReplaceParagraphReq,
) -> PdfResult<Vec<usize>> {
    let page = OwnedPage::load(api, doc.doc, req.page_index)?;
    let geom = page.geometry();
    let (_disp_w, disp_h) = geom.display_size();

    let count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let removed_set: HashSet<usize> = req
        .obj_indices
        .iter()
        .copied()
        .filter(|&i| i < count)
        .collect();
    let min_insert_idx = removed_set.iter().copied().min();

    let effective_runs: Vec<ParagraphRunInput> = match req.runs {
        Some(ref rs) if !rs.is_empty() => rs.clone(),
        _ => vec![ParagraphRunInput {
            text: req.new_text.clone(),
            font_family: req.font_family.clone(),
            font_size: req.font_size,
            bold: req.bold,
            italic: req.italic,
            fill_rgba: req.fill_rgba,
        }],
    };

    if req.keep_lines && req.angle_deg.unwrap_or(0.0).abs() <= 1.0 {
        let paras = list_page_paragraphs(api, doc, req.page_index)?;
        let same_layout = |p: &ParagraphInfo| {
            p.obj_indices.len() == removed_set.len()
                && p.obj_indices.iter().all(|i| removed_set.contains(i))
                && req.align.as_deref().is_none_or(|a| a == p.align)
                && req.line_spacing_pt.is_none_or(|v| (v - p.line_spacing_pt).abs() < 0.3)
                && (req.column_width_pt - p.column_width_pt).abs() < 0.5
        };
        if let Some(para) = paras.iter().find(|p| same_layout(p)) {
            return replace_changed_lines(api, doc, &page, req, para, &effective_runs);
        }
    }

    let mut font_cache = FontHandleCache::new(api, doc.doc);
    let size = req.font_size.max(4.0);
    let leading = req
        .line_spacing_pt
        .filter(|&v| v > 2.0)
        .unwrap_or_else(|| size * 1.26);
    let align = req
        .align
        .as_deref()
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "left".to_string());
    let col_w = req.column_width_pt.max(36.0);

    let all_empty = effective_runs.iter().all(|r| r.text.trim().is_empty());
    let wrapped_lines = if all_empty {
        Vec::new()
    } else {
        let max_w = if req.wrap == Some(false) { f32::INFINITY } else { col_w };
        wrap_runs_to_width(&effective_runs, max_w, &align, size, &mut font_cache)
    };

    let orig_bottom_norm = req.orig_norm_rect.y + req.orig_norm_rect.h;
    let orig_h_pt = req.orig_norm_rect.h * disp_h;
    let new_h_pt = (wrapped_lines.len() as f32) * leading;
    let delta_y_pt = new_h_pt - orig_h_pt;

    let block = req
        .obj_indices
        .first()
        .filter(|&&i| i < count)
        .and_then(|&i| {
            let obj = unsafe { (api.fpdf_page_get_object)(page.page, i as c_int) };
            (!obj.is_null()).then(|| objects::text_block_id(api, obj)).flatten()
        })
        .unwrap_or_else(|| next_block_id(api, &page).to_string());

    // 1. Push objects below this paragraph down/up if push_below is enabled (keeping ClipPath synced)
    if req.push_below && delta_y_pt.abs() > 1.0 {
        push_objects_below(
            api,
            &page,
            &removed_set,
            req.orig_norm_rect,
            orig_bottom_norm,
            delta_y_pt / disp_h.max(1.0),
        );
    }

    // 2. Remove old paragraph objects in descending index order
    let mut desc_indices: Vec<usize> = removed_set.into_iter().collect();
    desc_indices.sort_unstable_by(|a, b| b.cmp(a));
    remove_objects(api, &page, &desc_indices);

    let remaining_count = unsafe { (api.fpdf_page_count_objects)(page.page) }.max(0) as usize;
    let mut insert_cursor = min_insert_idx
        .map(|i| i.min(remaining_count))
        .unwrap_or(remaining_count);

    let angle_deg = req.angle_deg.unwrap_or(0.0);
    let first_line_fs = wrapped_lines
        .first()
        .map(|l| l.max_font_size)
        .unwrap_or(size);
    let (anchor_x, anchor_y, use_baseline_origin) = match req.first_baseline_norm {
        Some([_bx, by]) if angle_deg.abs() <= 1.0 => (req.orig_norm_rect.x, by, true),
        Some([bx, by]) => (bx, by, true),
        None => (req.orig_norm_rect.x, req.orig_norm_rect.y, false),
    };
    let placer = TextPlacer { api, doc, page: &page, geom, angle_deg, block: block.clone() };

    // 3. Insert newly wrapped styled lines preserving original Z-order slot
    for (i, line) in wrapped_lines.iter().enumerate() {
        if line.frags.is_empty() {
            continue;
        }
        let line_start_dx = match align.as_str() {
            "center" => ((col_w - line.width_pt) * 0.5).max(0.0),
            "right" => (col_w - line.width_pt).max(0.0),
            _ => 0.0,
        };
        let dy_local = if use_baseline_origin {
            -((i as f32) * leading)
        } else {
            -(first_line_fs * 0.85 + (i as f32) * leading)
        };

        placer.place(
            &mut font_cache,
            &line.frags,
            (anchor_x, anchor_y),
            (line_start_dx, dy_local),
            &mut insert_cursor,
        )?;
    }

    let gen_ok = unsafe { (api.fpdf_page_generate_content)(page.page) };
    drop(font_cache);
    if gen_ok == 0 {
        return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
    }

    Ok(block_objects(api, &page, &block))
}

/// Splits a paragraph after its first `chars_before` non-blank characters without moving any text.
/// Pending edits in `req` are written first. Both parts become blocks of their own.
pub fn split_text_block(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    req: &ReplaceParagraphReq,
    chars_before: usize,
) -> PdfResult<()> {
    let objs: HashSet<usize> = replace_paragraph_text(api, doc, req)?.into_iter().collect();
    let paras = list_page_paragraphs(api, doc, req.page_index)?;
    let para = paras
        .iter()
        .find(|p| p.obj_indices.iter().any(|i| objs.contains(i)))
        .ok_or_else(|| PdfError::Other("text block not found".into()))?;
    // Blanks do not count: the editor and the page may disagree on how many there are.
    let mut left = chars_before;
    let mut line = 0;
    while line + 1 < para.lines.len() {
        let n = para.lines[line].text.chars().filter(|c| !c.is_whitespace()).count();
        if left < n {
            break;
        }
        left -= n;
        line += 1;
    }
    let cut = &para.lines[line];
    let chars: Vec<char> = cut.text.chars().collect();
    let offset = chars
        .iter()
        .scan(0usize, |seen, c| {
            let before = *seen;
            *seen += usize::from(!c.is_whitespace());
            Some(before)
        })
        .position(|before| before == left)
        .unwrap_or(chars.len());
    let (before, after): (String, String) = (chars[..offset].iter().collect(), chars[offset..].iter().collect());
    let (starts_line, ends_line) = (before.trim().is_empty(), after.trim().is_empty());
    if (line == 0 && starts_line) || (line + 1 == para.lines.len() && ends_line) {
        return Ok(());
    }

    let page = OwnedPage::load(api, doc.doc, req.page_index)?;
    let first_id = next_block_id(api, &page);
    let (id_a, id_b) = (first_id.to_string(), (first_id + 1).to_string());
    for (i, l) in para.lines.iter().enumerate() {
        let to_first = i < line || (i == line && !starts_line);
        mark_block(api, doc, &page, &l.obj_indices, if to_first { &id_a } else { &id_b });
    }
    if !starts_line && !ends_line {
        split_line_objects(api, doc, &page, cut, offset, &id_a, &id_b)?;
    }
    if unsafe { (api.fpdf_page_generate_content)(page.page) } == 0 {
        return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
    }
    Ok(())
}

/// Redraws one line as two pieces, each where its text already was.
fn split_line_objects(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page: &OwnedPage,
    line: &ParagraphLineInfo,
    offset: usize,
    id_a: &str,
    id_b: &str,
) -> PdfResult<()> {
    let geom = page.geometry();
    let (disp_w, _) = geom.display_size();
    let runs: Vec<ParagraphRunInput> = line
        .runs
        .iter()
        .map(|r| ParagraphRunInput {
            text: r.text.clone(),
            font_family: r.font_family.clone(),
            font_size: r.font_size,
            bold: r.bold,
            italic: r.italic,
            fill_rgba: r.fill_rgba,
        })
        .collect();
    let (mut left, mut right, mut seen) = (Vec::new(), Vec::new(), 0usize);
    for r in runs {
        let n = r.text.chars().count();
        let k = offset.saturating_sub(seen).min(n);
        let part = |t: String| ParagraphRunInput { text: t, ..r.clone() };
        left.push(part(r.text.chars().take(k).collect()));
        right.push(part(r.text.chars().skip(k).collect()));
        seen += n;
    }
    let mut font_cache = FontHandleCache::new(api, doc.doc);
    let mut row = |runs: &[ParagraphRunInput]| {
        let words = tokenize_logical_line_words(runs, &mut font_cache);
        build_line_frags(&words.iter().collect::<Vec<_>>(), 0.0)
    };
    let ((left_frags, _, _), (right_frags, right_w, _)) = (row(&left), row(&right));

    let mut removed = line.obj_indices.clone();
    removed.sort_unstable_by(|a, b| b.cmp(a));
    let mut insert_at = removed.last().copied().unwrap_or(0);
    remove_objects(api, page, &removed);
    let y = line.baseline_norm[1];
    let blank_end = right
        .iter()
        .rev()
        .find_map(|r| {
            let ch = r.text.trim_end().chars().last()?;
            Some(fonts::side_bearings_pt(&r.font_family, r.bold, r.italic, r.font_size, ch)?.1)
        })
        .unwrap_or(0.0);
    let right_x = line.norm_rect.x + line.norm_rect.w - (right_w - blank_end) / disp_w;
    for (frags, x, id) in [(left_frags, line.baseline_norm[0], id_a), (right_frags, right_x, id_b)] {
        let placer = TextPlacer { api, doc, page, geom, angle_deg: 0.0, block: id.to_string() };
        placer.place(&mut font_cache, &frags, (x, y), (0.0, 0.0), &mut insert_at)?;
    }
    Ok(())
}

/// Makes the given text objects one block. Nothing on the page moves.
pub fn join_text_blocks(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    obj_indices: &[usize],
) -> PdfResult<()> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let id = next_block_id(api, &page).to_string();
    mark_block(api, doc, &page, obj_indices, &id);
    if unsafe { (api.fpdf_page_generate_content)(page.page) } == 0 {
        return Err(PdfError::Other("FPDFPage_GenerateContent failed".into()));
    }
    Ok(())
}
