//! Editing, splitting and joining text blocks must never disturb text the user did not touch.
use crate::types::{NormRect, ParagraphInfo, ParagraphRunInput, ReplaceParagraphReq};
use crate::DocumentManager;

const TNR: &str = "Times New Roman";
const W: f32 = 595.28;
const H: f32 = 841.89;

struct Page {
    mgr: DocumentManager,
    id: String,
}

impl Page {
    fn new() -> Self {
        let mgr = DocumentManager::new();
        let id = mgr.create_blank_pdf(W, H).expect("blank A4").doc_id;
        Self { mgr, id }
    }

    fn text(&self, text: &str, x_pt: f32, y_pt: f32, bold: bool) -> &Self {
        self.mgr
            .add_text_object(&self.id, 0, text, x_pt / W, y_pt / H, TNR, bold, false, 13.0, [0, 0, 0, 255])
            .expect("add text");
        self
    }

    fn centered(&self, text: &str, cx_pt: f32, y_pt: f32, bold: bool) -> &Self {
        let w = crate::fonts::measure_text_width_pt(TNR, bold, false, 13.0, text).unwrap();
        self.text(text, cx_pt - w / 2.0, y_pt, bold)
    }

    fn blocks(&self) -> Vec<ParagraphInfo> {
        self.mgr.list_page_paragraphs(&self.id, 0).expect("paragraphs")
    }

    fn block(&self, starts_with: &str) -> ParagraphInfo {
        let all = self.blocks();
        all.iter()
            .find(|p| p.text.starts_with(starts_with))
            .unwrap_or_else(|| panic!("no block starts with {starts_with:?}: {:?}", texts(&all)))
            .clone()
    }

    /// Text drawn on the page with character code 0, which shows as an empty box.
    fn empty_boxes(&self) -> usize {
        use lopdf::{content::Content, Document, Object};
        let doc = Document::load_mem(&self.mgr.get_raw_bytes(&self.id).expect("bytes")).expect("pdf");
        let page = *doc.get_pages().values().next().unwrap();
        let ops = Content::decode(&doc.get_page_content(page)).unwrap().operations;
        ops.iter()
            .filter(|op| op.operator == "Tj" || op.operator == "TJ")
            .flat_map(|op| op.operands.iter())
            .flat_map(|o| match o {
                Object::Array(items) => items.iter().collect(),
                other => vec![other],
            })
            .filter_map(|o| o.as_str().ok())
            .flat_map(|s| s.chunks(2))
            .filter(|code| code.iter().all(|&b| b == 0))
            .count()
    }

    fn reopened(self) -> Self {
        let dir = std::env::temp_dir().join(format!("rustpdf-block-{}", uuid_like()));
        let path = dir.with_extension("pdf");
        let path = path.to_string_lossy().into_owned();
        self.mgr.save_doc(&self.id, Some(&path)).expect("save");
        let mgr = DocumentManager::new();
        let id = mgr.open_pdf(&path, None).expect("reopen").doc_id;
        let _ = std::fs::remove_file(&path);
        Self { mgr, id }
    }
}

fn uuid_like() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}

fn texts(ps: &[ParagraphInfo]) -> Vec<Vec<String>> {
    ps.iter().map(|p| p.lines.iter().map(|l| l.text.clone()).collect()).collect()
}

/// The request the editor sends, with `edit` applied to the lines.
fn request(p: &ParagraphInfo, edit: impl Fn(usize, &str) -> String) -> ReplaceParagraphReq {
    let n = p.lines.len();
    let runs: Vec<ParagraphRunInput> = p
        .lines
        .iter()
        .enumerate()
        .flat_map(|(i, l)| {
            let whole = edit(i, &l.text);
            let changed = whole != l.text;
            let k = if changed { 1 } else { l.runs.len() };
            l.runs[..k].iter().enumerate().map(move |(j, r)| ParagraphRunInput {
                text: format!(
                    "{}{}",
                    if changed { whole.clone() } else { r.text.clone() },
                    if i + 1 < n && j + 1 == k { "\n" } else { "" }
                ),
                font_family: r.font_family.clone(),
                font_size: (r.font_size * 10.0).round() / 10.0,
                bold: r.bold,
                italic: r.italic,
                fill_rgba: r.fill_rgba,
            }).collect::<Vec<_>>()
        })
        .collect();
    ReplaceParagraphReq {
        page_index: 0,
        obj_indices: p.obj_indices.clone(),
        column_width_pt: p.column_width_pt,
        orig_norm_rect: p.norm_rect,
        new_text: runs.iter().map(|r| r.text.as_str()).collect(),
        font_family: p.font_name.clone(),
        bold: p.bold,
        italic: p.italic,
        font_size: p.font_size,
        fill_rgba: p.fill_rgba,
        push_below: p.line_count > 1,
        align: Some(p.align.clone()),
        line_spacing_pt: Some(p.line_spacing_pt),
        angle_deg: Some(0.0),
        first_baseline_norm: p.first_baseline_norm,
        runs: Some(runs),
        keep_lines: true,
        wrap: Some(p.flows),
    }
}

fn glyphs(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace()).count()
}

fn close(a: NormRect, b: NormRect) -> bool {
    let d = |x: f32, y: f32, s: f32| (x - y).abs() * s < 0.6;
    d(a.x, b.x, W) && d(a.y, b.y, H) && d(a.w, b.w, W) && d(a.h, b.h, H)
}

const BODY: [&str; 4] = [
    "Căn cứ Nghị định số 29/2025/NĐ-CP ngày 24 tháng 02 năm 2025 của Chính phủ quy",
    "định chức năng, nhiệm vụ, quyền hạn và cơ cấu tổ chức của Bộ Tài chính, được sửa",
    "đổi, bổ sung bởi Nghị định số 166/2025/NĐ-CP ngày 30 tháng 6 năm 2025 của Chính",
    "phủ và các văn bản có liên quan;",
];

fn body(p: &Page, x: f32, y: f32) {
    for (i, t) in BODY.iter().enumerate() {
        p.text(t, x, y + i as f32 * 17.0, false);
    }
}

#[test]
fn applying_an_unchanged_line_changes_nothing() {
    let p = Page::new();
    p.text("Số: 441/QĐ-QLĐT", 105.0, 120.0, false);
    let before = p.block("Số");
    p.mgr.replace_paragraph_text(&p.id, &request(&before, |_, t| t.to_string())).unwrap();
    let after = p.block("Số");
    assert_eq!(texts(std::slice::from_ref(&after)), vec![vec!["Số: 441/QĐ-QLĐT".to_string()]]);
    assert_eq!(after.obj_indices, before.obj_indices);
    assert!(close(after.norm_rect, before.norm_rect));
}

#[test]
fn a_single_line_never_wraps_when_it_grows() {
    let p = Page::new();
    p.text("Số: 441/QĐ-QLĐT", 105.0, 120.0, false);
    let before = p.block("Số");
    p.mgr
        .replace_paragraph_text(&p.id, &request(&before, |_, _| "Số: 1441/QĐ-QLĐT ngày 05 tháng 11".into()))
        .unwrap();
    let after = p.block("Số");
    assert_eq!(after.line_count, 1, "{:?}", texts(std::slice::from_ref(&after)));
    assert_eq!(after.text, "Số: 1441/QĐ-QLĐT ngày 05 tháng 11");
    let (a, b) = (after.lines[0].baseline_norm, before.lines[0].baseline_norm);
    assert!((a[0] - b[0]).abs() * W < 0.6 && (a[1] - b[1]).abs() * H < 0.6, "{a:?} {b:?}");
}

#[test]
fn letterhead_lines_are_separate_blocks_and_running_text_is_one() {
    let p = Page::new();
    p.centered("BỘ TÀI CHÍNH", 160.0, 60.0, false)
        .centered("CỤC QUẢN LÝ ĐẤU THẦU", 160.0, 77.0, true)
        .centered("CỘNG HÒA XÃ HỘI CHỦ NGHĨA VIỆT NAM", 420.0, 60.0, true)
        .centered("Độc lập - Tự do - Hạnh phúc", 420.0, 77.0, true)
        .centered("QUYẾT ĐỊNH", 300.0, 150.0, true)
        .centered("Về việc cho phép Ban Quản lý dự án đầu tư xây dựng", 300.0, 167.0, true);
    body(&p, 70.0, 240.0);
    let got = texts(&p.blocks());
    assert_eq!(got.len(), 7, "{got:#?}");
    let para = p.block("Căn cứ");
    assert_eq!(para.line_count, 4);
    assert!(para.flows);
}

#[test]
fn a_new_paragraph_starts_after_a_short_line_or_an_indent() {
    let p = Page::new();
    body(&p, 70.0, 100.0);
    p.text("Theo đề nghị của Trưởng phòng Tổng hợp và Chánh Văn phòng Cục Quản lý đấu", 98.0, 168.0, false);
    p.text("thầu.", 70.0, 185.0, false);
    let got = texts(&p.blocks());
    assert_eq!(got.iter().map(Vec::len).collect::<Vec<_>>(), vec![4, 2], "{got:#?}");
}

#[test]
fn editing_one_line_leaves_the_others_untouched() {
    let p = Page::new();
    body(&p, 70.0, 100.0);
    let before = p.block("Căn cứ");
    p.mgr
        .replace_paragraph_text(
            &p.id,
            &request(&before, |i, t| if i == 1 { t.replace("nhiệm vụ", "trách nhiệm") } else { t.to_string() }),
        )
        .unwrap();
    let after = p.block("Căn cứ");
    assert_eq!(after.line_count, 4);
    assert!(after.lines[1].text.contains("trách nhiệm"));
    for i in [0, 2, 3] {
        assert_eq!(after.lines[i].text, before.lines[i].text);
        assert!(close(after.lines[i].norm_rect, before.lines[i].norm_rect), "line {i} moved");
    }
}

#[test]
fn a_running_line_that_gets_too_long_wraps_and_pushes_the_rest_down() {
    let p = Page::new();
    body(&p, 70.0, 100.0);
    p.text("Điều 1. Nội dung bên dưới", 70.0, 260.0, false);
    let before = p.block("Căn cứ");
    let below = p.block("Điều 1").norm_rect.y;
    p.mgr
        .replace_paragraph_text(
            &p.id,
            &request(&before, |i, t| if i == 1 { format!("{t} thêm một đoạn khá dài vào cuối dòng này") } else { t.to_string() }),
        )
        .unwrap();
    let after = p.block("Căn cứ");
    assert_eq!(after.line_count, 5, "{:#?}", texts(std::slice::from_ref(&after)));
    let step = before.line_spacing_pt / H;
    assert!((after.lines[4].norm_rect.y - before.lines[3].norm_rect.y - step).abs() * H < 1.0);
    assert!((p.block("Điều 1").norm_rect.y - below - step).abs() * H < 1.0);
}

#[test]
fn text_at_one_and_a_half_line_spacing_is_one_paragraph() {
    let p = Page::new();
    for (i, t) in BODY.iter().chain(&BODY).enumerate() {
        // Second paragraph starts with an indent right after a line that ends a sentence
        let (x, t) = if i % 4 == 0 { (98.0, t.trim_end_matches(" phủ quy")) } else { (70.0, *t) };
        p.text(t, x, 100.0 + i as f32 * 23.4, false);
    }
    let got = texts(&p.blocks());
    assert_eq!(got.iter().map(Vec::len).collect::<Vec<_>>(), vec![4, 4], "{got:#?}");
}

#[test]
fn table_cells_half_a_line_apart_keep_their_own_words() {
    let w = |s: &str| crate::fonts::measure_text_width_pt(TNR, false, false, 13.0, s).unwrap();
    let p = Page::new();
    // Left cell has three lines, right cell two lines centred against it
    p.text("Tổng tài sản chênh ", 70.0, 100.0, false)
        .text("-", 70.0 + w("Tổng tài sản chênh "), 100.0, false)
        .text("23,21", 70.0 + w("Tổng tài sản chênh -"), 100.0, false)
        .text("triệu đồng; nợ phải trả là", 70.0, 115.0, false)
        .text("23,25 triệu đồng", 70.0, 130.0, false)
        .text("Dùng số cuối năm của từng", 330.0, 107.5, false)
        .text("BCTC; ghi rõ", 330.0, 122.5, false);
    let got = texts(&p.blocks());
    assert_eq!(got.len(), 2, "{got:#?}");
    assert_eq!(got[0], ["Tổng tài sản chênh -23,21", "triệu đồng; nợ phải trả là", "23,25 triệu đồng"]);
    assert_eq!(got[1], ["Dùng số cuối năm của từng", "BCTC; ghi rõ"]);
}

#[test]
fn an_edited_justified_line_still_reaches_both_edges() {
    let p = Page::new();
    let full = 470.0f32;
    // Lines stretched word by word to the full width, first one indented, as Word justifies text
    for (i, t) in BODY[..3].iter().enumerate() {
        let (x0, width) = if i == 0 { (98.0, full - 28.0) } else { (70.0, full) };
        let words: Vec<&str> = t.split(' ').collect();
        let w = |s: &str| crate::fonts::measure_text_width_pt(TNR, false, false, 13.0, s).unwrap();
        let gap = (width - words.iter().map(|s| w(s)).sum::<f32>()) / (words.len() - 1) as f32;
        let mut x = x0;
        for s in words {
            p.text(s, x, 100.0 + i as f32 * 23.4, false);
            x += w(s) + gap;
        }
    }
    let before = p.block("Căn cứ");
    assert_eq!((before.line_count, before.align.as_str()), (3, "justify"), "{:#?}", texts(std::slice::from_ref(&before)));
    for (line, from, to) in [(0, "29/2025", "31/2025"), (1, "nhiệm vụ", "trách nhiệm")] {
        let b = p.block("Căn cứ");
        p.mgr
            .replace_paragraph_text(&p.id, &request(&b, |i, t| if i == line { t.replace(from, to) } else { t.to_string() }))
            .unwrap();
    }
    let after = p.block("Căn cứ");
    assert_eq!(after.line_count, 3);
    for (a, b) in after.lines.iter().zip(&before.lines) {
        let (l, r) = (|r: NormRect| r.x * W, |r: NormRect| (r.x + r.w) * W);
        assert!((l(a.norm_rect) - l(b.norm_rect)).abs() < 1.0, "left edge of {:?}", a.text);
        assert!((r(a.norm_rect) - r(b.norm_rect)).abs() < 1.5, "right edge of {:?}", a.text);
    }
}

#[test]
fn line_end_hyphens_stay_hyphens() {
    let p = Page::new();
    p.text("Căn cứ Quyết định số 12/QĐ-", 70.0, 100.0, false).text("BTC ngày 05 tháng 11 năm 2026", 70.0, 117.0, false);
    let all: String = p.blocks().iter().flat_map(|b| b.lines.clone()).map(|l| l.text + "|").collect();
    assert_eq!(all, "Căn cứ Quyết định số 12/QĐ-|BTC ngày 05 tháng 11 năm 2026|");
}

#[test]
fn characters_missing_from_the_font_are_drawn_with_another_font() {
    let p = Page::new();
    p.text("Đồng ý", 70.0, 100.0, false);
    let before = p.block("Đồng ý");
    p.mgr.replace_paragraph_text(&p.id, &request(&before, |_, _| "Đồng ý \u{2714} \u{0002}".into())).unwrap();
    let after = p.block("Đồng ý");
    assert_eq!(after.text, "Đồng ý \u{2714} -");
    assert!(after.lines[0].runs.iter().any(|r| r.text.contains('\u{2714}') && r.font_family != TNR));
}

#[test]
fn typed_characters_never_become_empty_boxes() {
    let typed = "Số: 441/QĐ-QLĐT; (1) 20% + 5.000 = \"a_b\" 'c' – “d” · m² ≥ 3 ✓ ok";
    for font in [TNR, "Arial", "Calibri", "Cambria", "Segoe UI", "Tahoma", "Courier New", ".VnTime", "Symbol"] {
        let p = Page::new();
        let add = |text: &str, y: f32| {
            p.mgr.add_text_object(&p.id, 0, text, 0.1, y, font, false, false, 13.0, [0, 0, 0, 255]).unwrap();
        };
        add("Dong 1", 0.1);
        add(typed, 0.3);
        assert_eq!(p.empty_boxes(), 0, "added with {font}");
        let mut req = request(&p.block("Dong 1"), |_, _| typed.into());
        req.runs.as_mut().unwrap()[0].font_family = font.into();
        p.mgr.replace_paragraph_text(&p.id, &req).unwrap();
        assert_eq!(p.empty_boxes(), 0, "edited with {font}");
        // Read back as typed, so that a second edit starts from the same text and any reader finds it
        for b in p.blocks() {
            assert_eq!(b.text, typed, "{font}");
        }
        let raw = p.mgr.get_page_text_map(&p.id, 0).unwrap().text;
        assert_eq!(raw.matches("441/QĐ-QLĐT; (1)").count(), 2, "{font}: {raw:?}");
        assert_eq!(p.mgr.search_doc(&p.id, "441/qđ-qlđt").unwrap().len(), 2, "{font}");
    }
}

#[test]
fn page_numbers_watermarks_and_shape_text_have_no_empty_boxes() {
    use crate::types::{PageNumberConfig, ShapeTextSpec, WatermarkConfig};
    let p = Page::new();
    let font_family = || "Calibri".to_string();
    let rect = NormRect { x: 0.1, y: 0.1, w: 0.6, h: 0.1 };
    p.mgr.insert_rect_object(&p.id, 0, rect, [255; 4], [0, 0, 0, 255], 1.0).unwrap();
    let shape = ShapeTextSpec {
        text: "Đã duyệt ✓ 05-11".into(),
        font_family: font_family(),
        font_size: 14.0,
        bold: false,
        italic: false,
        color_rgba: [0, 0, 0, 255],
        h_align: "center".into(),
        v_align: "middle".into(),
    };
    p.mgr.set_shape_text(&p.id, 0, 0, shape).unwrap();
    let numbers = PageNumberConfig {
        pages: vec![0],
        position: "bottom-center".into(),
        start_number: 1,
        format: "- {n} - ✓".into(),
        font_family: font_family(),
        font_size: 12.0,
        color_rgba: [0, 0, 0, 255],
        margin_pt: 30.0,
    };
    p.mgr.apply_page_numbers(&p.id, &numbers).unwrap();
    let watermark = WatermarkConfig {
        pages: vec![0],
        text: "BẢN SAO-LƯU ✓ 2".into(),
        font_family: font_family(),
        font_size: 40.0,
        color_rgba: [0, 0, 0, 90],
        angle_deg: 0.0,
    };
    p.mgr.apply_watermark(&p.id, &watermark).unwrap();
    assert_eq!(p.empty_boxes(), 0);
    let drawn = crate::fonts::normalize_editable_text(&p.mgr.get_page_text_map(&p.id, 0).unwrap().text);
    for want in ["Đã duyệt ✓ 05-11", "- 1 - ✓", "BẢN SAO-LƯU ✓ 2"] {
        assert!(drawn.contains(want), "{want:?} not in {drawn:?}");
    }
}

#[test]
fn digits_drawn_apart_are_one_number() {
    let w = |s: &str| crate::fonts::measure_text_width_pt(TNR, false, false, 13.0, s).unwrap();
    let p = Page::new();
    // Kerned a little apart, as document systems stamp the number
    p.text("Số: 44", 100.0, 100.0, false).text("1", 100.0 + w("Số: 44") + 1.8, 100.0, false);
    p.text("tháng 1", 100.0, 140.0, false).text("1", 100.0 + w("tháng 1"), 140.0, false);
    p.text("lớp 9", 100.0, 180.0, false).text("40 em", 100.0 + w("lớp 9 "), 180.0, false);
    let got: Vec<String> = p.blocks().iter().map(|b| b.text.clone()).collect();
    assert_eq!(got, ["Số: 441", "tháng 11", "lớp 9 40 em"]);
}

#[test]
fn a_split_block_stays_split_in_place_and_after_reopening() {
    let p = Page::new();
    body(&p, 70.0, 100.0);
    let before = p.block("Căn cứ");
    p.mgr.split_text_block(&p.id, &request(&before, |_, t| t.to_string()), glyphs(&BODY[..2].concat())).unwrap();
    let check = |p: &Page| {
        let got = p.blocks();
        assert_eq!(texts(&got).iter().map(Vec::len).collect::<Vec<_>>(), vec![2, 2], "{:#?}", texts(&got));
        let lines: Vec<_> = got.iter().flat_map(|b| b.lines.clone()).collect();
        for (a, b) in lines.iter().zip(&before.lines) {
            assert_eq!(a.text, b.text);
            assert!(close(a.norm_rect, b.norm_rect), "{} moved", a.text);
        }
    };
    check(&p);
    p.mgr.undo(&p.id).unwrap();
    assert_eq!(p.blocks().len(), 1, "one undo restores the block");
    p.mgr.redo(&p.id).unwrap();
    check(&p.reopened());
}

#[test]
fn a_line_splits_inside_without_moving() {
    let p = Page::new();
    p.text("Số: 441/QĐ-QLĐT ngày 05", 105.0, 120.0, false);
    let before = p.block("Số");
    p.mgr.split_text_block(&p.id, &request(&before, |_, t| t.to_string()), glyphs("Số: 441/QĐ-QLĐT")).unwrap();
    let got = p.blocks();
    assert_eq!(texts(&got), vec![vec!["Số: 441/QĐ-QLĐT".to_string()], vec!["ngày 05".to_string()]]);
    let right = |r: NormRect| (r.x + r.w) * W;
    let drift = right(got[1].norm_rect) - right(before.norm_rect);
    assert!(drift.abs() < 0.8, "right part drifted {drift} pt");
    assert!((got[0].norm_rect.x - before.norm_rect.x).abs() * W < 0.6);
    assert!((got[1].lines[0].baseline_norm[1] - before.lines[0].baseline_norm[1]).abs() * H < 0.6);
}

#[test]
fn splitting_writes_pending_edits_first() {
    let p = Page::new();
    body(&p, 70.0, 100.0);
    let before = p.block("Căn cứ");
    let req = request(&before, |i, t| if i == 0 { t.replace("29/2025", "31/2025") } else { t.to_string() });
    p.mgr.split_text_block(&p.id, &req, glyphs(BODY[0])).unwrap();
    let got = p.blocks();
    assert_eq!(got.len(), 2);
    assert!(got[0].text.contains("31/2025") && got[0].line_count == 1);
}

#[test]
fn joined_blocks_stay_joined_in_place_and_after_reopening() {
    let p = Page::new();
    p.centered("BỘ TÀI CHÍNH", 160.0, 60.0, false).centered("CỤC QUẢN LÝ ĐẤU THẦU", 160.0, 77.0, true);
    let before = p.blocks();
    assert_eq!(before.len(), 2);
    let objs: Vec<usize> = before.iter().flat_map(|b| b.obj_indices.clone()).collect();
    p.mgr.join_text_blocks(&p.id, 0, &objs).unwrap();
    let p = p.reopened();
    let got = p.blocks();
    assert_eq!(texts(&got), vec![vec!["BỘ TÀI CHÍNH".to_string(), "CỤC QUẢN LÝ ĐẤU THẦU".to_string()]]);
    assert!(close(got[0].lines[1].norm_rect, before[1].norm_rect));
    // Editing the first line of a joined block keeps it centred and keeps the block whole
    p.mgr
        .replace_paragraph_text(&p.id, &request(&got[0], |i, t| if i == 0 { "BỘ TÀI CHÍNH VIỆT NAM".into() } else { t.to_string() }))
        .unwrap();
    let after = p.blocks();
    assert_eq!(after.len(), 1);
    let cx = |r: NormRect| (r.x + r.w / 2.0) * W;
    assert!((cx(after[0].lines[0].norm_rect) - 160.0).abs() < 1.5, "{}", cx(after[0].lines[0].norm_rect));
}

/// Office writes kerned `TJ` arrays with character and word spacing. Editing one line regenerates
/// the page content, and the rest of the page must still look the same.
#[test]
fn editing_keeps_the_spacing_of_kerned_text_elsewhere() {
    let content = "BT /F1 14 Tf 1 0 0 1 70 700 Tm [(KH) 180 (O) -420 (NG) -900 (CACH)] TJ ET\n\
                   BT /F1 14 Tf 3 Tc 8 Tw 1 0 0 1 70 660 Tm (WIDE LETTERS HERE) Tj ET\n\
                   BT /F1 14 Tf 0 Tc 0 Tw 1 0 0 1 70 600 Tm (Edit me) Tj ET\n";
    let plain = one_page_pdf(content);
    let locked = crate::security::encrypt_pdf_bytes(&plain, "mo", "chu").unwrap();
    for (pdf, password) in [(plain, None), (locked, Some("mo"))] {
        edit_kerned(pdf, password);
    }
}

fn edit_kerned(pdf: Vec<u8>, password: Option<&str>) {
    let mgr = DocumentManager::new();
    let id = mgr
        .open_detached_bytes(pdf, "kerned.pdf".into(), None, false, password.map(String::from))
        .expect("open")
        .doc_id;
    let before = mgr.render_page_png(&id, 0, 2.0).unwrap();
    let p = Page { mgr, id };
    let block = p.block("Edit me");
    p.mgr.replace_paragraph_text(&p.id, &request(&block, |_, _| "Edited".into())).unwrap();
    let after = p.mgr.render_page_png(&p.id, 0, 2.0).unwrap();
    let (a, b) = (
        image::load_from_memory(&before).unwrap().to_luma8(),
        image::load_from_memory(&after).unwrap().to_luma8(),
    );
    // Everything above the edited line (y < 220 pt from the top)
    let diff = (0..220 * 2)
        .flat_map(|y| (0..a.width()).map(move |x| (x, y)))
        .filter(|&(x, y)| a.get_pixel(x, y)[0].abs_diff(b.get_pixel(x, y)[0]) > 60)
        .count();
    assert_eq!(diff, 0, "{diff} pixels changed outside the edited line, password {password:?}");
    let saved = p.mgr.get_raw_bytes(&p.id).unwrap();
    assert_eq!(crate::security::is_pdf_encrypted(&saved), password.is_some());
}

fn one_page_pdf(content: &str) -> Vec<u8> {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut doc = Document::with_version("1.5");
    let pages = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Times-Roman", "Encoding" => "WinAnsiEncoding",
    });
    let stream = doc.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => stream,
        "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
    });
    doc.objects.insert(
        pages,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1 }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", catalog);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}
