use crate::ocr::OcrWordBox;
use crate::text_flow::{build_page_text_map_from_ocr_words, reconstruct_flowing_text};
use crate::types::{NormRect, OcrPagesReq};
use crate::DocumentManager;
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};

/// Normalized character accuracy in `[0.0, 1.0]` computed from Levenshtein edit distance on
/// whitespace-collapsed strings (case-preserving, Vietnamese diacritic-sensitive).
fn char_accuracy(expected: &str, actual: &str) -> f32 {
    let norm = |s: &str| -> Vec<char> {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .collect()
    };
    let a = norm(expected);
    let b = norm(actual);
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let n = a.len();
    let m = b.len();
    let mut prev: Vec<usize> = (0..=m).collect();
    let mut curr = vec![0usize; m + 1];
    for i in 1..=n {
        curr[0] = i;
        for j in 1..=m {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            curr[j] = (prev[j] + 1)
                .min(curr[j - 1] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    let dist = prev[m];
    let denom = n.max(1) as f32;
    (1.0 - (dist as f32 / denom)).clamp(0.0, 1.0)
}

fn temp_png_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("rustpdf-imgtxt-{tag}-{}.png", uuid::Uuid::new_v4()))
}

/// Rotate an RGBA image around its center by `angle_deg` clockwise with bilinear sampling,
/// filling out-of-bounds pixels with `bg`.
fn rotate_rgba_bilinear(src: &RgbaImage, angle_deg: f32, bg: Rgba<u8>) -> RgbaImage {
    let (w, h) = src.dimensions();
    let mut dst = RgbaImage::from_pixel(w, h, bg);
    let cx = (w as f32 - 1.0) * 0.5;
    let cy = (h as f32 - 1.0) * 0.5;
    let rad = angle_deg.to_radians();
    let (sin_a, cos_a) = rad.sin_cos();

    for y in 0..h {
        for x in 0..w {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let sx = dx * cos_a + dy * sin_a + cx;
            let sy = -dx * sin_a + dy * cos_a + cy;
            if sx < 0.0 || sy < 0.0 || sx >= (w - 1) as f32 || sy >= (h - 1) as f32 {
                continue;
            }
            let x0 = sx.floor() as u32;
            let y0 = sy.floor() as u32;
            let fx = sx - x0 as f32;
            let fy = sy - y0 as f32;
            let p00 = src.get_pixel(x0, y0).0;
            let p10 = src.get_pixel(x0 + 1, y0).0;
            let p01 = src.get_pixel(x0, y0 + 1).0;
            let p11 = src.get_pixel(x0 + 1, y0 + 1).0;
            let mut out = [0u8; 4];
            for c in 0..4 {
                let top = p00[c] as f32 * (1.0 - fx) + p10[c] as f32 * fx;
                let bot = p01[c] as f32 * (1.0 - fx) + p11[c] as f32 * fx;
                out[c] = (top * (1.0 - fy) + bot * fy).round().clamp(0.0, 255.0) as u8;
            }
            dst.put_pixel(x, y, Rgba(out));
        }
    }
    dst
}

/// Render a source PDF page to a PNG file on disk (optionally tilted by `skew_deg` clockwise)
/// and return the path.
fn render_doc_to_png_file(
    mgr: &DocumentManager,
    src_doc_id: &str,
    scale: f32,
    skew_deg: f32,
    fill_bg: [u8; 4],
    tag: &str,
) -> PathBuf {
    let png = mgr
        .render_page_png(src_doc_id, 0, scale)
        .expect("render synthetic png");
    let path = temp_png_path(tag);
    if skew_deg.abs() > 0.05 {
        let img = image::load_from_memory(&png)
            .expect("decode synthetic png")
            .to_rgba8();
        let rotated = rotate_rgba_bilinear(&img, skew_deg, Rgba(fill_bg));
        rotated.save(&path).expect("save tilted png");
    } else {
        std::fs::write(&path, &png).expect("write png");
    }
    path
}

fn embed_full_page_image_pdf(
    mgr: &DocumentManager,
    w_pt: f32,
    h_pt: f32,
    png_path: &Path,
) -> String {
    let info = mgr.create_blank_pdf(w_pt, h_pt).expect("blank scan pdf");
    mgr.insert_image_object(
        &info.doc_id,
        0,
        &png_path.to_string_lossy(),
        NormRect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        },
    )
    .expect("insert full-page image");
    // Re-open clean bytes so `dirty == false` and `revision == 1` just like an opened file
    let raw = mgr.get_raw_bytes(&info.doc_id).expect("raw bytes");
    let clean = mgr.open_bytes("scan.pdf", raw).expect("open clean bytes");
    mgr.close_doc(&info.doc_id);
    clean.doc_id
}

#[test]
fn ocr_word_boxes_split_proportionally_per_character_with_spaces_and_newlines() {
    let words = vec![
        OcrWordBox {
            text: "iWi".into(),
            norm_rect: NormRect {
                x: 0.10,
                y: 0.20,
                w: 0.06,
                h: 0.02,
            },
        },
        OcrWordBox {
            text: "Việt".into(),
            norm_rect: NormRect {
                x: 0.18,
                y: 0.20,
                w: 0.07,
                h: 0.02,
            },
        },
        OcrWordBox {
            text: "Nam".into(),
            norm_rect: NormRect {
                x: 0.10,
                y: 0.24,
                w: 0.06,
                h: 0.02,
            },
        },
    ];
    let tm = build_page_text_map_from_ocr_words(&words, 595.28, 841.89);
    let chars: Vec<char> = tm.text.chars().collect();
    assert_eq!(chars.len(), tm.rects.len());
    assert_eq!(chars.len(), tm.angles.len());
    assert_eq!(tm.text, "iWi Việt\nNam");
    assert!(!tm.has_unrecognized_images);

    // 'i', 'W', 'i' must have distinct proportional boxes summing to word width 0.06
    let r_i1 = tm.rects[0];
    let r_w = tm.rects[1];
    let r_i2 = tm.rects[2];
    assert!(
        r_w[2] > r_i1[2] * 2.0,
        "wide 'W' ({:.5}) must be much wider than narrow 'i' ({:.5})",
        r_w[2],
        r_i1[2]
    );
    assert!((r_i1[2] - r_i2[2]).abs() < 1e-5);
    assert!((r_i1[0] + r_i1[2] - r_w[0]).abs() < 1e-5);
    assert!((r_w[0] + r_w[2] - r_i2[0]).abs() < 1e-5);
    assert!((r_i1[2] + r_w[2] + r_i2[2] - 0.06).abs() < 1e-4);

    // Space sits between word 1 and word 2
    assert_eq!(chars[3], ' ');
    let r_sp = tm.rects[3];
    assert!(r_sp[0] >= 0.159 && r_sp[0] + r_sp[2] <= 0.181);
}

#[test]
fn ocr_text_map_keeps_two_columns_prose_column_major_even_when_interleaved() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    // Scale word widths to fit cleanly inside a target column width `col_w_pt` (e.g. 234 pt)
    let mk_line = |txt: &str, x_start: f32, col_w_pt: f32, y: f32, h: f32, out: &mut Vec<OcrWordBox>| {
        let ws: Vec<&str> = txt.split_whitespace().collect();
        let raw_w: Vec<f32> = ws.iter().map(|w| (w.chars().count() as f32 * 4.5).max(10.0)).collect();
        let gap = 3.5f32;
        let total = raw_w.iter().sum::<f32>() + (ws.len().saturating_sub(1) as f32) * gap;
        let scale = if total > col_w_pt { col_w_pt / total } else { 1.0 };
        let mut x = x_start;
        for (w, rw) in ws.into_iter().zip(raw_w) {
            let ww = rw * scale;
            out.push(OcrWordBox {
                text: w.into(),
                norm_rect: NormRect {
                    x: x / page_w,
                    y: y / page_h,
                    w: ww / page_w,
                    h: h / page_h,
                },
            });
            x += ww + gap * scale;
        }
    };
    // Row-interleaved 2-column prose (left x=36..270, right x=320..554, 50 pt gutter, 5 full lines each)
    let left_lines = [
        "Cột trái dòng một trình bày nội dung văn bản đầy đủ",
        "Cột trái dòng hai tiếp nối đoạn văn theo đúng thứ tự",
        "Cột trái dòng ba mô tả quy định kỹ thuật và nghiệm thu",
        "Cột trái dòng bốn nêu rõ trách nhiệm các bên liên quan",
        "Cột trái dòng năm kết thúc phần mở đầu của báo cáo này.",
    ];
    let right_lines = [
        "Cột phải dòng một trình bày nội dung bên phải của trang",
        "Cột phải dòng hai phân tích giải pháp thi công thực tế",
        "Cột phải dòng ba tổng hợp tiến độ và nguồn vốn đầu tư",
        "Cột phải dòng bốn đề xuất phương án kiểm soát chất lượng",
        "Cột phải dòng năm hoàn thiện kết luận chung toàn tài liệu.",
    ];
    let mut words = Vec::new();
    for i in 0..5 {
        let y = 100.0 + i as f32 * 18.0;
        mk_line(left_lines[i], 36.0, 234.0, y, 11.0, &mut words);
        mk_line(right_lines[i], 320.0, 234.0, y, 11.0, &mut words);
    }

    let tm = build_page_text_map_from_ocr_words(&words, page_w, page_h);
    let last_left = tm.text.rfind("Cột trái dòng năm").expect("last left line");
    let first_right = tm.text.find("Cột phải dòng một").expect("first right line");
    assert!(
        last_left < first_right,
        "two-column prose must finish left column before right column: {:?}",
        tm.text
    );
    for line in tm.text.lines() {
        assert!(
            !(line.contains("trái") && line.contains("phải")),
            "two-column prose must NOT mix left & right columns onto one line: {:?}",
            tm.text
        );
    }
    let flowing = reconstruct_flowing_text(&tm, page_h / page_w);
    assert!(
        !flowing.lines().any(|l| l.contains("trái") && l.contains("phải")),
        "flowing text must keep two-column prose separate: {flowing:?}"
    );
}

#[test]
fn table_5x5_borderless_web_list_orders_row_by_row() {
    let page_w = 800.0f32;
    let page_h = 600.0f32;
    let col_x = [32.0f32, 86.0, 188.0, 560.0, 665.0];
    let rows = [
        ["STT", "Mã", "Tên", "Phiên bản", "Ngày"],
        ["1", "PDF-01", "Lõi", "1.0.3", "24/12/2026"],
        ["2", "PDF-02", "Trình xử lý bản vẽ kỹ thuật PDFium", "2.1.0", "25/12/2026"],
        ["3", "OCR-03", "Nhận dạng tiếng Việt", "5.5.0", "26/12/2026"],
        ["4", "CMP-04", "Nén ảnh và luồng PDF theo mục tiêu dung lượng", "0.9.4", "27/12/2026"],
    ];

    let push_cell = |txt: &str, x0: f32, y0: f32, out: &mut Vec<OcrWordBox>| {
        let mut x = x0;
        for w in txt.split_whitespace() {
            let ww = (w.chars().count() as f32 * 6.0).max(12.0);
            out.push(OcrWordBox {
                text: w.into(),
                norm_rect: NormRect {
                    x: x / page_w,
                    y: y0 / page_h,
                    w: ww / page_w,
                    h: 12.0 / page_h,
                },
            });
            x += ww + 4.0;
        }
    };

    // Test BOTH row-by-row OCR input and column-by-column OCR input (Tesseract can emit either)
    for col_major_input in [false, true] {
        let mut words = Vec::new();
        if col_major_input {
            for (c, &cx) in col_x.iter().enumerate() {
                for (r, row) in rows.iter().enumerate() {
                    push_cell(row[c], cx, 80.0 + r as f32 * 28.0, &mut words);
                }
            }
        } else {
            for (r, row) in rows.iter().enumerate() {
                for (c, &cx) in col_x.iter().enumerate() {
                    push_cell(row[c], cx, 80.0 + r as f32 * 28.0, &mut words);
                }
            }
        }

        let tm = build_page_text_map_from_ocr_words(&words, page_w, page_h);
        let out_lines: Vec<&str> = tm.text.lines().collect();
        assert_eq!(
            out_lines.len(),
            5,
            "col_major_input={col_major_input}: expected 5 rows in 5x5 borderless table, got {:?}",
            tm.text
        );
        assert_eq!(out_lines[0], "STT\tMã\tTên\tPhiên bản\tNgày");
        assert_eq!(out_lines[1], "1\tPDF-01\tLõi\t1.0.3\t24/12/2026");
        assert_eq!(
            out_lines[2],
            "2\tPDF-02\tTrình xử lý bản vẽ kỹ thuật PDFium\t2.1.0\t25/12/2026"
        );
        assert_eq!(out_lines[3], "3\tOCR-03\tNhận dạng tiếng Việt\t5.5.0\t26/12/2026");
        assert_eq!(
            out_lines[4],
            "4\tCMP-04\tNén ảnh và luồng PDF theo mục tiêu dung lượng\t0.9.4\t27/12/2026"
        );

        // Selecting from first cell to last cell of Row 2 must NOT contain any other row
        let r2_start = tm.text.find("2\tPDF-02").expect("row 2 start");
        let r2_end = tm.text.find("25/12/2026").expect("row 2 end") + "25/12/2026".len();
        let r2_slice = &tm.text[r2_start..r2_end];
        assert!(r2_slice.contains("Trình xử lý bản vẽ kỹ thuật PDFium") && r2_slice.contains("2.1.0"));
        assert!(!r2_slice.contains("PDF-01") && !r2_slice.contains("OCR-03"));

        // Flowing text keeps each row on its own line with spaces between cells
        let flowing = reconstruct_flowing_text(&tm, page_h / page_w);
        let flines: Vec<&str> = flowing.lines().collect();
        assert_eq!(flines.len(), 5, "flowing text must keep 5 rows separate: {flowing:?}");
        assert_eq!(
            flines[2],
            "2 PDF-02 Trình xử lý bản vẽ kỹ thuật PDFium 2.1.0 25/12/2026"
        );
    }
}

#[test]
fn table_with_two_line_wrapped_cell_keeps_cell_lines_together_within_row() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    let push_cell = |txt: &str, x0: f32, y0: f32, out: &mut Vec<OcrWordBox>| {
        let mut x = x0;
        for w in txt.split_whitespace() {
            let ww = (w.chars().count() as f32 * 5.8).max(12.0);
            out.push(OcrWordBox {
                text: w.into(),
                norm_rect: NormRect {
                    x: x / page_w,
                    y: y0 / page_h,
                    w: ww / page_w,
                    h: 11.0 / page_h,
                },
            });
            x += ww + 4.0;
        }
    };

    // Test both top-aligned and vertically-centered single-line sibling cells next to a 2-line cell
    for sibling_y_offset in [0.0f32, 7.5f32] {
        let mut words = Vec::new();
        // Header row
        push_cell("STT", 40.0, 120.0, &mut words);
        push_cell("Nội dung công việc", 110.0, 120.0, &mut words);
        push_cell("Thành tiền", 460.0, 120.0, &mut words);
        // Row 1: Col 1 wraps across 2 lines (y=152 and y=167)
        push_cell("01", 40.0, 152.0 + sibling_y_offset, &mut words);
        push_cell("Thiết kế bản vẽ", 110.0, 152.0, &mut words);
        push_cell("thi công xây dựng", 110.0, 167.0, &mut words);
        push_cell("150.000", 460.0, 152.0 + sibling_y_offset, &mut words);
        // Row 2
        push_cell("02", 40.0, 202.0, &mut words);
        push_cell("Giám sát công trình", 110.0, 202.0, &mut words);
        push_cell("240.000", 460.0, 202.0, &mut words);

        let tm = build_page_text_map_from_ocr_words(&words, page_w, page_h);
        let p_01 = tm.text.find("01").expect("01");
        let p_l1 = tm.text.find("Thiết kế bản vẽ").expect("cell line 1");
        let p_l2 = tm.text.find("thi công xây dựng").expect("cell line 2");
        let p_150 = tm.text.find("150.000").expect("150.000");
        let p_02 = tm.text.find("02").expect("02");
        assert!(
            p_01 < p_l1 && p_l1 < p_l2 && p_l2 < p_150 && p_150 < p_02,
            "sibling_y_offset={sibling_y_offset}: 2-line cell must stay consecutive inside Row 1 before Row 2, got {:?}",
            tm.text
        );
    }
}

#[test]
fn two_column_key_value_table_orders_row_by_row() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    let push_cell = |txt: &str, x0: f32, y0: f32, out: &mut Vec<OcrWordBox>| {
        let mut x = x0;
        for w in txt.split_whitespace() {
            let ww = (w.chars().count() as f32 * 5.8).max(12.0);
            out.push(OcrWordBox {
                text: w.into(),
                norm_rect: NormRect {
                    x: x / page_w,
                    y: y0 / page_h,
                    w: ww / page_w,
                    h: 11.5 / page_h,
                },
            });
            x += ww + 4.0;
        }
    };

    let rows = [
        ("Họ và tên", "Nguyễn Văn An"),
        ("Chức vụ", "Kỹ sư xây dựng"),
        ("Đơn vị công tác", "Ban Quản lý dự án đầu tư"),
        ("Mã hồ sơ", "HS-2026-0041"),
        ("Ngày ký", "24/12/2026"),
    ];
    let mut words = Vec::new();
    // Feed column-by-column to prove ordering isn't merely preserving input order
    for (r, (k, _)) in rows.iter().enumerate() {
        push_cell(k, 50.0, 140.0 + r as f32 * 24.0, &mut words);
    }
    for (r, (_, v)) in rows.iter().enumerate() {
        push_cell(v, 240.0, 140.0 + r as f32 * 24.0, &mut words);
    }

    let tm = build_page_text_map_from_ocr_words(&words, page_w, page_h);
    let out_lines: Vec<&str> = tm.text.lines().collect();
    assert_eq!(out_lines.len(), 5, "2-column key-value table must have 5 rows: {:?}", tm.text);
    assert_eq!(out_lines[0], "Họ và tên\tNguyễn Văn An");
    assert_eq!(out_lines[1], "Chức vụ\tKỹ sư xây dựng");
    assert_eq!(out_lines[2], "Đơn vị công tác\tBan Quản lý dự án đầu tư");
    assert_eq!(out_lines[3], "Mã hồ sơ\tHS-2026-0041");
    assert_eq!(out_lines[4], "Ngày ký\t24/12/2026");
}

#[test]
fn vietnamese_official_letterhead_stays_column_major_before_title() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    let push_centered = |txt: &str, cx_pt: f32, y0: f32, out: &mut Vec<OcrWordBox>| {
        let ws: Vec<&str> = txt.split_whitespace().collect();
        let widths: Vec<f32> = ws.iter().map(|w| (w.chars().count() as f32 * 5.8).max(12.0)).collect();
        let total_w: f32 = widths.iter().sum::<f32>() + (ws.len().saturating_sub(1) as f32) * 4.0;
        let mut x = cx_pt - total_w * 0.5;
        for (w, ww) in ws.into_iter().zip(widths) {
            out.push(OcrWordBox {
                text: w.into(),
                norm_rect: NormRect {
                    x: x / page_w,
                    y: y0 / page_h,
                    w: ww / page_w,
                    h: 11.5 / page_h,
                },
            });
            x += ww + 4.0;
        }
    };

    // Row-interleaved input for letterhead (left agency centered at x=140, right motto centered at x=435)
    let mut words = Vec::new();
    push_centered("ỦY BAN NHÂN DÂN TỈNH A", 140.0, 60.0, &mut words);
    push_centered("CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM", 435.0, 60.0, &mut words);
    push_centered("SỞ XÂY DỰNG", 140.0, 78.0, &mut words);
    push_centered("Độc lập - Tự do - Hạnh phúc", 435.0, 78.0, &mut words);
    push_centered("Số: 123/QĐ-SXD", 140.0, 102.0, &mut words);
    push_centered("Hà Nội, ngày 24 tháng 12 năm 2026", 435.0, 102.0, &mut words);
    push_centered("QUYẾT ĐỊNH", 297.5, 138.0, &mut words);

    let tm = build_page_text_map_from_ocr_words(&words, page_w, page_h);
    let p_ubnd = tm.text.find("ỦY BAN NHÂN DÂN TỈNH A").expect("ubnd");
    let p_so = tm.text.find("SỞ XÂY DỰNG").expect("so");
    let p_num = tm.text.find("Số: 123/QĐ-SXD").expect("so hieu");
    let p_ch = tm.text.find("CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM").expect("quoc hieu");
    let p_dl = tm.text.find("Độc lập - Tự do - Hạnh phúc").expect("tieu ngu");
    let p_date = tm.text.find("Hà Nội, ngày 24 tháng 12 năm 2026").expect("ngay");
    let p_title = tm.text.find("QUYẾT ĐỊNH").expect("title");
    assert!(
        p_ubnd < p_so && p_so < p_num && p_num < p_ch && p_ch < p_dl && p_dl < p_date && p_date < p_title,
        "official letterhead must finish left agency block before right motto block, then title: {:?}",
        tm.text
    );
    for line in tm.text.lines() {
        assert!(
            !(line.contains("SỞ XÂY DỰNG") && line.contains("Độc lập")),
            "letterhead must NOT mix left and right columns: {:?}",
            tm.text
        );
    }
}

#[test]
fn ocr_text_map_tracks_2deg_skewed_line_as_one_line() {
    let page_w = 595.28f32;
    let page_h = 841.89f32;
    let slope = 2.0f32.to_radians().tan();
    let labels = ["Nghị", "định", "số", "30/2020/NĐ-CP", "về", "văn", "thư"];
    let mut words = Vec::new();
    for (row, base_y) in [180.0f32, 210.0f32].iter().enumerate() {
        for (i, &w) in labels.iter().enumerate() {
            let x_pt = 50.0 + i as f32 * 64.0;
            let w_pt = 52.0;
            let cx = x_pt + w_pt * 0.5;
            let cy = base_y + (cx - 50.0) * slope;
            let txt = w.to_string();
            let _ = row;
            words.push(OcrWordBox {
                text: txt,
                norm_rect: NormRect {
                    x: x_pt / page_w,
                    y: (cy - 6.0) / page_h,
                    w: w_pt / page_w,
                    h: 12.0 / page_h,
                },
            });
        }
    }
    let tm = build_page_text_map_from_ocr_words(&words, page_w, page_h);
    let lines: Vec<&str> = tm.text.lines().collect();
    assert_eq!(lines.len(), 2, "2° skewed two lines must stay 2 lines, got {lines:?}");
    assert_eq!(lines[0], "Nghị định số 30/2020/NĐ-CP về văn thư");
    // Character centers along line 0 should slope downward to the right
    let first_r = tm.rects[0];
    let last_line0_idx = lines[0].chars().count() - 1;
    let last_r = tm.rects[last_line0_idx];
    assert!(
        last_r[1] > first_r[1] + 0.008,
        "2° skewed char boxes must follow tilted baseline: first={first_r:?}, last={last_r:?}"
    );
}

#[test]
fn image_text_map_vietnamese_suite_accuracy_boxes_rotation_skew_table_dark_mixed_and_cache() {
    let mgr = DocumentManager::new();
    let langs = mgr.list_ocr_languages().expect("list_ocr_languages");
    if langs.is_empty() {
        // Gracefully skip on machines without OCR runtime
        return;
    }

    let mut temp_files: Vec<PathBuf> = Vec::new();

    // 1. White background, 9 pt to 14 pt Vietnamese text
    {
        let src = mgr.create_blank_pdf(595.28, 841.89).expect("src white");
        let lines = [
            (14.0f32, 0.12f32, "CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM"),
            (12.0, 0.18, "Độc lập - Tự do - Hạnh phúc"),
            (11.0, 0.25, "Nghị định số 30/2020/NĐ-CP về công tác văn thư hành chính."),
            (10.0, 0.31, "Dự toán xây dựng công trình dân dụng và hạ tầng kỹ thuật."),
            (9.0, 0.37, "Kiểm tra khối lượng nghiệm thu thanh quyết toán hợp đồng."),
        ];
        for &(sz, ny, txt) in &lines {
            mgr.add_text_object(
                &src.doc_id,
                0,
                txt,
                0.08,
                ny,
                "Arial",
                false,
                false,
                sz,
                [0, 0, 0, 255],
            )
            .expect("add white bg text");
        }
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 0.0, [255, 255, 255, 255], "white");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 595.28, 841.89, &png);

        let native_tm = mgr.get_page_text_map(&scan_id, 0).expect("native tm");
        assert!(native_tm.text.trim().is_empty());
        assert!(
            native_tm.has_unrecognized_images,
            "image-only page must report has_unrecognized_images = true"
        );

        let img_tm = mgr.get_page_image_text_map(&scan_id, 0).expect("img tm white");
        assert!(!img_tm.has_unrecognized_images);
        assert_eq!(img_tm.text.chars().count(), img_tm.rects.len());
        assert_eq!(img_tm.text.chars().count(), img_tm.angles.len());

        // Document must remain clean (not dirty) and revision unchanged
        let info_after = mgr.get_doc_info(&scan_id).expect("info after");
        assert!(!info_after.dirty, "get_page_image_text_map must NOT mark doc dirty");
        assert_eq!(info_after.revision, 1, "get_page_image_text_map must NOT bump revision");

        let expected_all: String = lines.iter().map(|l| l.2).collect::<Vec<_>>().join(" ");
        let acc = char_accuracy(&expected_all, &img_tm.text);
        println!("[IMAGE_TEXT_TEST] white_9_to_14pt accuracy = {:.1}% | got: {:?}", acc * 100.0, img_tm.text);
        assert!(acc >= 0.85, "white 9-14pt Vietnamese accuracy too low: {:.1}% ({:?})", acc * 100.0, img_tm.text);

        // Verify character boxes are distinct per char (not word-wide clones) and positioned near y=0.12..0.40
        let visible_rects: Vec<[f32; 4]> = img_tm
            .text
            .chars()
            .zip(img_tm.rects.iter())
            .filter(|(c, r)| !c.is_whitespace() && r[2] > 1e-6 && r[3] > 1e-6)
            .map(|(_, &r)| r)
            .collect();
        assert!(visible_rects.len() >= 100);
        let all_in_band = visible_rects.iter().all(|r| r[1] >= 0.08 && r[1] <= 0.45);
        assert!(all_in_band, "recognized char boxes drifted outside text band");
        let distinct_xs = visible_rects.windows(2).filter(|w| (w[0][0] - w[1][0]).abs() > 1e-5).count();
        assert!(distinct_xs > visible_rects.len() * 8 / 10, "each char must have its own box");

        // Second call must hit cache (fast and identical)
        let img_tm_cached = mgr.get_page_image_text_map(&scan_id, 0).expect("img tm cached");
        assert_eq!(img_tm.text, img_tm_cached.text);
        assert_eq!(img_tm.rects, img_tm_cached.rects);

        // Existing 3 Tr invisible OCR layer: must NOT re-OCR or duplicate
        let ocr_res = mgr
            .ocr_pages(
                &scan_id,
                &OcrPagesReq {
                    pages: vec![0],
                    lang_tag: None,
                    embed_searchable_layer: true,
                },
            )
            .expect("embed 3 Tr layer");
        assert!(ocr_res.words_recognized > 5);
        let tm_after_embed = mgr.get_page_text_map(&scan_id, 0).expect("tm after 3Tr");
        assert!(
            !tm_after_embed.has_unrecognized_images,
            "page with embedded 3 Tr OCR layer must report has_unrecognized_images = false"
        );
        let img_tm_after_embed = mgr.get_page_image_text_map(&scan_id, 0).expect("img tm after 3Tr");
        assert_eq!(
            img_tm_after_embed.text, tm_after_embed.text,
            "3 Tr embedded OCR text must be returned verbatim without re-OCR or duplication"
        );
        mgr.close_doc(&scan_id);
        mgr.close_doc(&src.doc_id);
    }

    // 2. Colored background (pastel tinted card) with dark Vietnamese text
    {
        let src = mgr.create_blank_pdf(595.28, 300.0).expect("src color");
        mgr.insert_rect_object(
            &src.doc_id,
            0,
            NormRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
            [225, 240, 255, 255],
            [0, 0, 0, 0],
            0.0,
        )
        .expect("tint bg");
        let expected = "Báo cáo đánh giá hiệu quả đầu tư dự án công";
        mgr.add_text_object(&src.doc_id, 0, expected, 0.08, 0.42, "Arial", false, false, 13.0, [20, 35, 60, 255])
            .expect("add tinted text");
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 0.0, [225, 240, 255, 255], "colored");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 595.28, 300.0, &png);
        let img_tm = mgr.get_page_image_text_map(&scan_id, 0).expect("img tm colored");
        let acc = char_accuracy(expected, &img_tm.text);
        println!("[IMAGE_TEXT_TEST] colored_bg accuracy = {:.1}% | got: {:?}", acc * 100.0, img_tm.text);
        assert!(acc >= 0.85, "colored background accuracy too low: {:.1}% ({:?})", acc * 100.0, img_tm.text);
        mgr.close_doc(&scan_id);
        mgr.close_doc(&src.doc_id);
    }

    // 3. White Vietnamese text on dark background
    {
        let src = mgr.create_blank_pdf(595.28, 280.0).expect("src dark");
        mgr.insert_rect_object(
            &src.doc_id,
            0,
            NormRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
            [22, 43, 77, 255],
            [0, 0, 0, 0],
            0.0,
        )
        .expect("dark bg");
        let expected = "Thông báo phê duyệt kế hoạch lựa chọn nhà thầu";
        mgr.add_text_object(&src.doc_id, 0, expected, 0.08, 0.42, "Arial", false, false, 14.0, [255, 255, 255, 255])
            .expect("add white text");
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 0.0, [22, 43, 77, 255], "dark");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 595.28, 280.0, &png);
        let img_tm = mgr.get_page_image_text_map(&scan_id, 0).expect("img tm dark");
        let acc = char_accuracy(expected, &img_tm.text);
        println!("[IMAGE_TEXT_TEST] white_on_dark accuracy = {:.1}% | got: {:?}", acc * 100.0, img_tm.text);
        assert!(acc >= 0.80, "white-on-dark accuracy too low: {:.1}% ({:?})", acc * 100.0, img_tm.text);
        mgr.close_doc(&scan_id);
        mgr.close_doc(&src.doc_id);
    }

    // 4. Bordered table with grid lines (3 columns x 3 rows)
    {
        let src = mgr.create_blank_pdf(595.28, 360.0).expect("src table");
        // Draw outer + inner cell rectangles (stroke only, white fill)
        let col_xs = [0.06f32, 0.18, 0.68, 0.94];
        let row_ys = [0.15f32, 0.35, 0.55, 0.75];
        for r in 0..3 {
            for c in 0..3 {
                mgr.insert_rect_object(
                    &src.doc_id,
                    0,
                    NormRect {
                        x: col_xs[c],
                        y: row_ys[r],
                        w: col_xs[c + 1] - col_xs[c],
                        h: row_ys[r + 1] - row_ys[r],
                    },
                    [255, 255, 255, 255],
                    [40, 40, 40, 255],
                    1.0,
                )
                .expect("cell border");
            }
        }
        let cells = [
            (0, 0, "STT"),
            (0, 1, "Nội dung công việc"),
            (0, 2, "Thành tiền"),
            (1, 0, "01"),
            (1, 1, "Thiết kế bản vẽ thi công"),
            (1, 2, "150.000"),
            (2, 0, "02"),
            (2, 1, "Giám sát thi công xây dựng"),
            (2, 2, "240.000"),
        ];
        for &(r, c, txt) in &cells {
            mgr.add_text_object(
                &src.doc_id,
                0,
                txt,
                col_xs[c] + 0.02,
                row_ys[r] + 0.07,
                "Arial",
                r == 0,
                false,
                11.0,
                [0, 0, 0, 255],
            )
            .expect("cell text");
        }
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 0.0, [255, 255, 255, 255], "table");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 595.28, 360.0, &png);
        let img_tm = mgr.get_page_image_text_map(&scan_id, 0).expect("img tm table");
        println!("[IMAGE_TEXT_TEST] bordered_table text = {:?}", img_tm.text);
        assert!(
            img_tm.text.contains("Thiết kế") && img_tm.text.contains("150.000"),
            "bordered table missing key text: {:?}",
            img_tm.text
        );
        // Bordered 3x3 table must flow row-by-row: Row 0 -> Row 1 -> Row 2, cells separated by '\t'
        let p_stt = img_tm.text.find("STT").expect("STT");
        let p_nd = img_tm.text.find("Nội dung").expect("Noi dung");
        let p_tt = img_tm.text.find("Thành tiền").expect("Thanh tien");
        let p_01 = img_tm.text.find("01").expect("01");
        let p_tk = img_tm.text.find("Thiết kế").expect("Thiet ke");
        let p_150 = img_tm.text.find("150.000").expect("150.000");
        let p_02 = img_tm.text.find("02").expect("02");
        let p_gs = img_tm.text.find("Giám sát").expect("Giam sat");
        let p_240 = img_tm.text.find("240.000").expect("240.000");
        assert!(
            p_stt < p_nd
                && p_nd < p_tt
                && p_tt < p_01
                && p_01 < p_tk
                && p_tk < p_150
                && p_150 < p_02
                && p_02 < p_gs
                && p_gs < p_240,
            "bordered table must be ordered row-by-row left-to-right: {:?}",
            img_tm.text
        );
        // Selecting Row 1 from "01" to "150.000" stays strictly within Row 1
        let row1_slice = &img_tm.text[p_01..p_150 + "150.000".len()];
        assert!(
            row1_slice.contains('\t') && !row1_slice.contains("02") && !row1_slice.contains("Giám sát"),
            "bordered table Row 1 slice must stay on Row 1 with tab cell separators: {row1_slice:?}"
        );
        // Flowing text keeps 3 rows separate with spaces between cells
        let flowing_table = reconstruct_flowing_text(&img_tm, 360.0 / 595.28);
        let tlines: Vec<&str> = flowing_table.lines().collect();
        assert_eq!(tlines.len(), 3, "bordered table flowing text should have 3 rows: {flowing_table:?}");
        assert!(
            tlines[1].contains("01") && tlines[1].contains("Thiết kế") && tlines[1].contains("150.000"),
            "bordered table Row 1 flowing line mismatch: {:?}",
            tlines
        );
        mgr.close_doc(&scan_id);
        mgr.close_doc(&src.doc_id);
    }

    // 5. Mixed page: real native text + embedded screenshot in middle + small 28x28 pt logo
    {
        let shot_src = mgr.create_blank_pdf(360.0, 150.0).expect("shot src");
        mgr.insert_rect_object(
            &shot_src.doc_id,
            0,
            NormRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
            [248, 250, 252, 255],
            [180, 190, 200, 255],
            1.0,
        )
        .expect("shot frame");
        let shot_text = "Ảnh chụp màn hình biên bản nghiệm thu";
        mgr.add_text_object(&shot_src.doc_id, 0, shot_text, 0.06, 0.42, "Arial", false, false, 12.0, [0, 0, 0, 255])
            .expect("shot text");
        let shot_png = render_doc_to_png_file(&mgr, &shot_src.doc_id, 3.0, 0.0, [248, 250, 252, 255], "shot");
        temp_files.push(shot_png.clone());

        let logo_src = mgr.create_blank_pdf(28.0, 28.0).expect("logo src");
        mgr.add_text_object(&logo_src.doc_id, 0, "LOGO", 0.05, 0.35, "Arial", true, false, 9.0, [0, 0, 0, 255])
            .expect("logo text");
        let logo_png = render_doc_to_png_file(&mgr, &logo_src.doc_id, 3.0, 0.0, [255, 255, 255, 255], "logo");
        temp_files.push(logo_png.clone());

        let mixed = mgr.create_blank_pdf(595.28, 841.89).expect("mixed pdf");
        let native_top = "Tiêu đề văn bản gốc ở phía trên";
        let native_bot = "Ghi chú văn bản gốc ở phía dưới";
        mgr.add_text_object(&mixed.doc_id, 0, native_top, 0.10, 0.10, "Arial", true, false, 14.0, [0, 0, 0, 255])
            .expect("native top");
        let shot_rect = NormRect { x: 0.15, y: 0.30, w: 0.65, h: 0.22 };
        mgr.insert_image_object(&mixed.doc_id, 0, &shot_png.to_string_lossy(), shot_rect)
            .expect("insert shot");
        // Small icon < 40 pt (28x28 pt on A4)
        mgr.insert_image_object(
            &mixed.doc_id,
            0,
            &logo_png.to_string_lossy(),
            NormRect { x: 0.88, y: 0.05, w: 28.0 / 595.28, h: 28.0 / 841.89 },
        )
        .expect("insert small logo");
        mgr.add_text_object(&mixed.doc_id, 0, native_bot, 0.10, 0.65, "Arial", false, false, 13.0, [0, 0, 0, 255])
            .expect("native bot");

        let raw = mgr.get_raw_bytes(&mixed.doc_id).expect("mixed raw");
        let clean_mixed = mgr.open_bytes("mixed.pdf", raw).expect("clean mixed");
        mgr.close_doc(&mixed.doc_id);

        let native_tm = mgr.get_page_text_map(&clean_mixed.doc_id, 0).expect("native mixed");
        assert!(native_tm.has_unrecognized_images, "mixed page with screenshot must set has_unrecognized_images");

        let img_tm = mgr.get_page_image_text_map(&clean_mixed.doc_id, 0).expect("img mixed");
        assert!(!img_tm.has_unrecognized_images);
        assert!(
            img_tm.text.starts_with(&native_tm.text),
            "existing native text order & content must stay verbatim at start"
        );
        let added = &img_tm.text[native_tm.text.len()..];
        let acc = char_accuracy(shot_text, added);
        println!("[IMAGE_TEXT_TEST] mixed_screenshot accuracy = {:.1}% | added: {:?}", acc * 100.0, added);
        assert!(acc >= 0.80, "mixed screenshot OCR accuracy too low: {:.1}% ({added:?})", acc * 100.0);
        assert!(!added.contains("LOGO"), "small <40pt logo must be skipped, got {added:?}");

        // Every added character box must fall inside the screenshot frame and never overlap native boxes
        let native_count = native_tm.text.chars().count();
        let native_boxes: Vec<[f32; 4]> = native_tm
            .rects
            .iter()
            .copied()
            .filter(|r| r[2] > 1e-6 && r[3] > 1e-6)
            .collect();
        for (idx, (ch, &r)) in img_tm.text.chars().zip(img_tm.rects.iter()).enumerate().skip(native_count) {
            if ch.is_whitespace() || r[2] <= 1e-6 || r[3] <= 1e-6 {
                continue;
            }
            let cx = r[0] + r[2] * 0.5;
            let cy = r[1] + r[3] * 0.5;
            assert!(
                cx >= shot_rect.x - 0.01
                    && cx <= shot_rect.x + shot_rect.w + 0.01
                    && cy >= shot_rect.y - 0.01
                    && cy <= shot_rect.y + shot_rect.h + 0.01,
                "added char {idx} ({ch:?}) box {r:?} lies outside screenshot rect {shot_rect:?}"
            );
            for nb in &native_boxes {
                let ix = (r[0] + r[2]).min(nb[0] + nb[2]) - r[0].max(nb[0]);
                let iy = (r[1] + r[3]).min(nb[1] + nb[3]) - r[1].max(nb[1]);
                assert!(
                    ix <= 0.0 || iy <= 0.0,
                    "added OCR char {ch:?} box {r:?} overlapped native char box {nb:?}"
                );
            }
        }
        assert!(!mgr.get_doc_info(&clean_mixed.doc_id).unwrap().dirty);

        mgr.close_doc(&clean_mixed.doc_id);
        mgr.close_doc(&shot_src.doc_id);
        mgr.close_doc(&logo_src.doc_id);
    }

    // 6. Rotated page (/Rotate 90) with Vietnamese image
    {
        let src = mgr.create_blank_pdf(595.28, 841.89).expect("src rot90");
        let expected = "Quyết định phê duyệt báo cáo nghiên cứu khả thi";
        mgr.add_text_object(&src.doc_id, 0, expected, 0.10, 0.18, "Arial", false, false, 13.0, [0, 0, 0, 255])
            .expect("rot text");
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 0.0, [255, 255, 255, 255], "rot90_base");
        // Rotate the raw PNG 90° CCW so that when the PDF page has /Rotate 90 CW, it displays upright!
        let img = image::load_from_memory(&std::fs::read(&png).unwrap()).unwrap().rotate270();
        let rot_png = temp_png_path("rot90_img");
        img.save(&rot_png).unwrap();
        temp_files.push(png);
        temp_files.push(rot_png.clone());

        let rot_pdf = mgr.create_blank_pdf(841.89, 595.28).expect("rot pdf");
        mgr.insert_image_object(
            &rot_pdf.doc_id,
            0,
            &rot_png.to_string_lossy(),
            NormRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
        )
        .expect("insert rotated image");
        mgr.rotate_pages(&rot_pdf.doc_id, &[0], 1).expect("rotate +90");
        let raw = mgr.get_raw_bytes(&rot_pdf.doc_id).unwrap();
        let clean_rot = mgr.open_bytes("rot90.pdf", raw).unwrap();
        mgr.close_doc(&rot_pdf.doc_id);

        let img_tm = mgr.get_page_image_text_map(&clean_rot.doc_id, 0).expect("img rot90");
        let acc = char_accuracy(expected, &img_tm.text);
        println!("[IMAGE_TEXT_TEST] rotate_90 accuracy = {:.1}% | got: {:?}", acc * 100.0, img_tm.text);
        assert!(acc >= 0.85, "/Rotate 90 accuracy too low: {:.1}% ({:?})", acc * 100.0, img_tm.text);
        // Upright visual text sits in top quarter (y ~ 0.15..0.25), NOT rotated sideways!
        let vis_ys: Vec<f32> = img_tm
            .text
            .chars()
            .zip(img_tm.rects.iter())
            .filter(|(c, r)| !c.is_whitespace() && r[2] > 1e-6 && r[3] > 1e-6)
            .map(|(_, r)| r[1])
            .collect();
        assert!(!vis_ys.is_empty());
        let avg_y = vis_ys.iter().sum::<f32>() / vis_ys.len() as f32;
        assert!(
            (0.12..=0.28).contains(&avg_y),
            "/Rotate 90 char boxes in wrong position: avg_y={avg_y:.3} (expected ~0.18)"
        );
        mgr.close_doc(&clean_rot.doc_id);
        mgr.close_doc(&src.doc_id);
    }

    // 7. Slightly skewed scan (2° clockwise tilt)
    {
        let src = mgr.create_blank_pdf(595.28, 420.0).expect("src skew");
        let l1 = "Báo cáo tổng hợp kết quả thẩm định hồ sơ thiết kế";
        let l2 = "Chủ đầu tư tổ chức nghiệm thu công trình theo quy định";
        mgr.add_text_object(&src.doc_id, 0, l1, 0.08, 0.30, "Arial", false, false, 12.0, [0, 0, 0, 255])
            .expect("skew l1");
        mgr.add_text_object(&src.doc_id, 0, l2, 0.08, 0.42, "Arial", false, false, 12.0, [0, 0, 0, 255])
            .expect("skew l2");
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 2.0, [255, 255, 255, 255], "skew2");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 595.28, 420.0, &png);

        let img_tm = mgr.get_page_image_text_map(&scan_id, 0).expect("img skew2");
        let acc = char_accuracy(&format!("{l1} {l2}"), &img_tm.text);
        let line_count = img_tm.text.lines().filter(|l| !l.trim().is_empty()).count();
        println!(
            "[IMAGE_TEXT_TEST] skew_2deg accuracy = {:.1}%, lines = {} | got: {:?}",
            acc * 100.0,
            line_count,
            img_tm.text
        );
        assert!(acc >= 0.80, "skew 2° accuracy too low: {:.1}% ({:?})", acc * 100.0, img_tm.text);
        assert_eq!(line_count, 2, "skew 2° two lines should stay 2 selectable lines: {:?}", img_tm.text);
        mgr.close_doc(&scan_id);
        mgr.close_doc(&src.doc_id);
    }

    // 8. Landscape scanned page (841.89 x 595.28 pt)
    {
        let src = mgr.create_blank_pdf(841.89, 595.28).expect("src landscape");
        let expected = "Bảng tổng hợp khối lượng thi công xây lắp công trình giao thông";
        mgr.add_text_object(&src.doc_id, 0, expected, 0.08, 0.22, "Arial", false, false, 13.0, [0, 0, 0, 255])
            .expect("land text");
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 3.0, 0.0, [255, 255, 255, 255], "landscape");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 841.89, 595.28, &png);
        let img_tm = mgr.get_page_image_text_map(&scan_id, 0).expect("img landscape");
        let acc = char_accuracy(expected, &img_tm.text);
        println!("[IMAGE_TEXT_TEST] landscape accuracy = {:.1}% | got: {:?}", acc * 100.0, img_tm.text);
        assert!(acc >= 0.85, "landscape accuracy too low: {:.1}% ({:?})", acc * 100.0, img_tm.text);
        let vis_ys: Vec<f32> = img_tm
            .text
            .chars()
            .zip(img_tm.rects.iter())
            .filter(|(c, r)| !c.is_whitespace() && r[2] > 1e-6 && r[3] > 1e-6)
            .map(|(_, r)| r[1])
            .collect();
        let avg_y = vis_ys.iter().sum::<f32>() / vis_ys.len().max(1) as f32;
        assert!(
            (0.16..=0.30).contains(&avg_y),
            "landscape char boxes misplaced: avg_y={avg_y:.3} (expected ~0.22)"
        );
        mgr.close_doc(&scan_id);
        mgr.close_doc(&src.doc_id);
    }

    // 9. Pure text page returns identical map and has_unrecognized_images == false
    {
        let pure = mgr.create_blank_pdf(595.28, 841.89).expect("pure");
        mgr.add_text_object(&pure.doc_id, 0, "Văn bản thuần không có ảnh", 0.10, 0.20, "Arial", false, false, 12.0, [0, 0, 0, 255])
            .expect("pure text");
        let tm1 = mgr.get_page_text_map(&pure.doc_id, 0).expect("tm1");
        assert!(!tm1.has_unrecognized_images);
        let tm2 = mgr.get_page_image_text_map(&pure.doc_id, 0).expect("tm2");
        assert_eq!(tm1.text, tm2.text);
        assert_eq!(tm1.rects, tm2.rects);
        mgr.close_doc(&pure.doc_id);
    }

    // 10. DPI comparison benchmark (150 vs 200 vs 250 DPI) on small 9–12 pt Vietnamese serif & sans text (straight + 2° skewed)
    {
        let src = mgr.create_blank_pdf(595.28, 841.89).expect("src dpi");
        let dpi_lines = [
            (9.0f32, 0.12f32, "Times New Roman", "Điều 1. Phê duyệt dự toán điều chỉnh gói thầu tư vấn thiết kế bản vẽ thi công."),
            (9.5, 0.16, "Times New Roman", "Điều 2. Tổng mức đầu tư và nguồn vốn ngân sách nhà nước thực hiện dự án."),
            (10.0, 0.20, "Times New Roman", "Nghị định số 30/2020/NĐ-CP ngày 05 tháng 3 năm 2020 về công tác văn thư."),
            (9.0, 0.25, "Arial", "Kiểm soát tạm ứng, thanh toán khối lượng hoàn thành và quyết toán hợp đồng."),
            (11.0, 0.30, "Times New Roman", "Trích lục hồ sơ nghiệm thu bàn giao công trình đưa vào sử dụng đúng tiến độ."),
        ];
        for &(sz, ny, font, txt) in &dpi_lines {
            mgr.add_text_object(&src.doc_id, 0, txt, 0.06, ny, font, false, false, sz, [0, 0, 0, 255])
                .expect("dpi line");
        }
        let png = render_doc_to_png_file(&mgr, &src.doc_id, 4.0, 1.5, [255, 255, 255, 255], "dpi_bench");
        temp_files.push(png.clone());
        let scan_id = embed_full_page_image_pdf(&mgr, 595.28, 841.89, &png);
        let expected_all: String = dpi_lines.iter().map(|l| l.3).collect::<Vec<_>>().join(" ");

        let mut acc_by_dpi = Vec::new();
        for dpi in [150.0f32, 200.0, 250.0] {
            let t0 = std::time::Instant::now();
            let tm = mgr
                .get_page_image_text_map_at_dpi(&scan_id, 0, dpi)
                .expect("dpi bench");
            let ms = t0.elapsed().as_secs_f64() * 1000.0;
            let acc = char_accuracy(&expected_all, &tm.text);
            println!(
                "[DPI_BENCH] dpi={dpi:.0} accuracy={:.2}% time={ms:.0}ms",
                acc * 100.0
            );
            acc_by_dpi.push((dpi, acc, ms));
        }
        // Chosen default DPI (200) must beat or match 150 DPI on small 9-11 pt Vietnamese text
        assert!(
            acc_by_dpi[1].1 >= acc_by_dpi[0].1 - 0.01,
            "200 DPI should not regress vs 150 DPI: {:?}",
            acc_by_dpi
        );
        // Verify cache eviction on close_doc
        let _ = mgr.get_page_image_text_map(&scan_id, 0).expect("populate cache");
        let (cnt_before, bytes_before) = mgr.ocr_cache_stats();
        assert!(cnt_before >= 1 && bytes_before > 0);
        mgr.close_doc(&scan_id);
        let (cnt_after, bytes_after) = mgr.ocr_cache_stats();
        assert_eq!(cnt_after, 0, "close_doc must evict OCR cache entries");
        assert_eq!(bytes_after, 0, "close_doc must reclaim OCR cache bytes");
        mgr.close_doc(&src.doc_id);
    }

    for p in temp_files {
        let _ = std::fs::remove_file(p);
    }
}

/// A list as web pages show it, in a slightly blurred screenshot: pale blue codes between black cells.
#[test]
fn pale_coloured_text_is_read_next_to_black_text() {
    let mgr = DocumentManager::new();
    if mgr.list_ocr_languages().expect("list_ocr_languages").is_empty() {
        return;
    }
    let rows = [
        ("1", "PR2600000888", "Cơ sở xử lý chất thải nguy hại", "17/08/2026"),
        ("2", "PR2500000088", "Dự án đầu tư xây dựng sân gôn", "03/06/2025"),
        ("3", "PR2500000388", "Dự án nạo vét sông Tô Lịch", "06/05/2025"),
        ("4", "PR2500000369", "Đầu tư xây dựng trường phổ thông", "26/04/2025"),
    ];
    let src = mgr.create_blank_pdf(595.28, 300.0).expect("src list");
    for (i, (no, code, name, date)) in rows.iter().enumerate() {
        let y = 0.15 + i as f32 * 0.18;
        for (x, text, rgba) in [
            (0.06, no, [40, 40, 40, 255]),
            (0.13, code, [64, 158, 255, 255]),
            (0.36, name, [40, 40, 40, 255]),
            (0.82, date, [40, 40, 40, 255]),
        ] {
            mgr.add_text_object(&src.doc_id, 0, text, x, y, "Arial", false, false, 10.0, rgba)
                .expect("add cell");
        }
    }
    // A red frame around the codes, as in annotated screenshots, must not get in the way.
    let png = render_doc_to_png_file(&mgr, &src.doc_id, 2.4, 0.0, [255, 255, 255, 255], "pale-links");
    let sharp = image::open(&png).expect("open list").to_rgba8();
    let mut picture = image::imageops::blur(&sharp, 1.2);
    let (w, h) = picture.dimensions();
    for x in w / 10..w * 34 / 100 {
        for t in 0..3 {
            picture.put_pixel(x, h / 20 + t, Rgba([200, 20, 30, 255]));
            picture.put_pixel(x, h * 19 / 20 - t, Rgba([200, 20, 30, 255]));
        }
    }
    picture.save(&png).expect("save list");
    let scan = embed_full_page_image_pdf(&mgr, 595.28, 300.0, &png);
    let text = mgr.get_page_image_text_map(&scan, 0).expect("image text").text;
    let _ = std::fs::remove_file(&png);

    for (_, code, name, date) in rows {
        let line = text.lines().find(|l| l.contains(code));
        let line = line.unwrap_or_else(|| panic!("{code} missing in {text:?}"));
        assert!(line.contains(date), "{code} must stay in its row: {line:?}");
        assert!(char_accuracy(name, line.split('\t').nth_back(1).unwrap_or("")) >= 0.85, "{line:?}");
    }
}
